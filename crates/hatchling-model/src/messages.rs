//! The Messages provider (WO-066): [`Model`] ↔ Anthropic's Messages API.
//!
//! The same rules hold as for [`ChatCompletionsProvider`][crate::ChatCompletionsProvider]:
//! every request is redacted by the session's [`Redactor`] before it
//! reaches the transport, the endpoint is the operator's and parsed once,
//! [`MessagesProvider::verify_capabilities`] refuses a model that doesn't
//! call tools, and every reply this can't read fails closed. The key is
//! the egress proxy's to add, as `Authorization: Bearer`: no request of
//! this provider's sets `x-api-key`.
//!
//! What the Messages API needs that chat completions doesn't:
//! - **The model's own turns go back as they came.** A reply's thinking
//!   blocks are signed, and the API checks them, and the history before
//!   them, on every later request. So each turn's content is kept, and
//!   sent back in place of the loop's record of it only after the same
//!   history it was answered after, and only where the loop recorded the
//!   same text or tool calls: one run's turns never go back into another
//!   history. A turn the run didn't get from this provider (an earlier
//!   chat's, or one it can't match), or one the session's redaction would
//!   change, is sent as the loop recorded it, with no thinking.
//! - **The tools are offered on every call of a run.** A call the loop
//!   makes with none, its last, sends the run's tools again: a request
//!   whose tools changed would fail the API's check of the history its
//!   thinking came with. A tool call on that turn, with text beside it, is
//!   taken as the text.
//! - **Tool calls carry the API's ids**, and their results go back in the
//!   next message, all of them, first, by those ids.
//! - **The person speaks first.** A chat that carries on a run that
//!   stopped, with no exchange before it, opens with the broker's record
//!   of that run, in the agent's role. Anthropic's docs don't say whether
//!   a conversation may start there, so a line saying what follows goes
//!   before it.
//! - **The system prompt and the tools are cached**, and so are the
//!   earlier exchanges, for the chat's next message to read, and the
//!   conversation as it grows: the request marks them, four places at the
//!   most, and the reply's usage says what was read from the cache.
//! - **Thinking is adaptive**, at the effort the operator chose, and a
//!   tool call is never forced: current models refuse a forced one.
//! - **A model that declines** (`refusal`) is said as that, not as a
//!   reply this can't read.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::chat_stream::is_stream;
use hatchling_core::messages_stream::{self, ANTHROPIC_VERSION};
use hatchling_core::{CachedShare, ModelReasoning};
use hatchling_loop::tool::{ToolCall, ToolDescription};
use hatchling_loop::{
    BYTES_PER_TOKEN, Error as LoopError, Message, Model, ModelAction, ToolResultView,
};
use hatchling_prompt::probe::{PROBE_INSTRUCTION, PROBE_TOOL, PROBE_TOOL_DESCRIPTION};
use serde_json::{Map, Value, json};

use crate::endpoint::Endpoint;
use crate::error::Error;
use crate::last_answer::last_answer;
use crate::provider::{
    ATTEMPTS, ProviderConfig, check_context_window, fits_in, loop_error, refused, server_failed,
    spend, when_ready,
};
use crate::redact::Redactor;
use crate::transport::{Transport, TransportError};

/// The most one Messages call may write, thinking and answer together.
///
/// The API needs a bound on every call. Half of the 128,000 tokens the
/// current models may write: room for adaptive thinking at a high effort
/// and a long answer. A streamed reply of this many tokens is about 8 MiB
/// at 128 bytes a token, inside what the egress proxy keeps of a hosted
/// stream (16 MiB).
pub const MESSAGES_MAX_TOKENS: u32 = 64_000;

/// The effort a request asks for when the operator leaves it to the
/// provider.
///
/// The API's own default is `medium` on some models, and agentic work
/// wants `high` (the maintainer's direction on #534, 2026-11-25).
pub const DEFAULT_EFFORT: &str = "high";

/// What a conversation opens with when its first turn is the agent's.
///
/// It's a line of Hatchling's own, saying what follows, and nothing the
/// person said. It's the same each time, so what follows it is still read
/// from the prompt cache. The broker knows it by its words, to count it as
/// Hatchling's.
pub const EARLIER: &str = "[Earlier in this conversation]";

/// The effort `reasoning` asks for: the operator's, as the API spells it
/// (it has no `minimal`, so that is `low`), [`DEFAULT_EFFORT`] when it's
/// the provider's choice, and none with thinking off.
#[must_use]
pub const fn effort(reasoning: ModelReasoning) -> Option<&'static str> {
    match reasoning {
        ModelReasoning::ProviderDefault => Some(DEFAULT_EFFORT),
        ModelReasoning::Disabled => None,
        ModelReasoning::Minimal | ModelReasoning::Low => Some("low"),
        ModelReasoning::Medium => Some("medium"),
        ModelReasoning::High => Some("high"),
        ModelReasoning::Xhigh => Some("xhigh"),
        ModelReasoning::Max => Some("max"),
    }
}

/// The `thinking` field `reasoning` sends: adaptive, or off as the
/// operator set it (a model that can't turn it off refuses the request).
fn thinking(reasoning: ModelReasoning) -> Value {
    if reasoning == ModelReasoning::Disabled {
        json!({"type": "disabled"})
    } else {
        json!({"type": "adaptive"})
    }
}

/// A cache breakpoint.
fn cached() -> Value {
    json!({"type": "ephemeral"})
}

/// What one of the history's assistant turns said, as the loop recorded
/// it: its text, or the calls it made. A turn's kept content goes back
/// only in place of the turn that says the same.
pub(crate) fn made(message: &Message) -> Option<String> {
    match message {
        Message::Assistant(text) => Some(format!("text:{text}")),
        Message::ToolUse { calls, .. } => Some(format!(
            "calls:{}",
            calls
                .iter()
                .map(|call| format!("{}({})", call.name, call.arguments))
                .collect::<Vec<_>>()
                .join(";")
        )),
        Message::System(_)
        | Message::User(_)
        | Message::RecalledMemory(_)
        | Message::Evidence(_)
        | Message::Note(_) => None,
    }
}

/// What the model's reply did, as `made` says it of the turn the loop
/// will record.
pub(crate) fn made_by(action: &ModelAction) -> String {
    match action {
        ModelAction::Text(text) => made(&Message::Assistant(text.clone())),
        ModelAction::ToolCalls(calls) => made(&Message::ToolUse {
            calls: calls.clone(),
            results: Vec::new(),
        }),
    }
    .unwrap_or_default()
}

/// The history `messages`, as one number: a turn kept after it goes back
/// only after the same history.
pub(crate) fn history_key(messages: &[Message]) -> u64 {
    let mut history = DefaultHasher::new();
    for message in messages {
        add_to_key(&mut history, message);
    }
    history.finish()
}

/// Adds `message` to a history's key.
pub(crate) fn add_to_key(history: &mut DefaultHasher, message: &Message) {
    format!("{message:?}").hash(history);
}

/// One of the run's assistant turns, as its reply gave it.
pub(crate) struct Said {
    /// What the loop will record of it ([`made`]).
    pub(crate) made: String,
    /// Its content blocks, as they came.
    pub(crate) content: Vec<Value>,
}

/// The input tokens a Messages reply's usage counts: those it read
/// uncached, from the cache, and into it: how large its request was. None
/// when it counts none. What they count toward the run's budget is
/// [`spend`]'s to say.
fn input_tokens(reply: &Value) -> Option<u64> {
    let usage = reply.get("usage")?;
    let count = |field: &str| usage.get(field).and_then(Value::as_u64);
    let uncached = count("input_tokens")?;
    Some(
        uncached
            .saturating_add(count("cache_read_input_tokens").unwrap_or(0))
            .saturating_add(count("cache_creation_input_tokens").unwrap_or(0)),
    )
}

/// What the model's server said the last request it answered came to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seen {
    pub(crate) prompt_tokens: u64,
    pub(crate) bytes: u64,
}

/// The conversation as the API takes it: turns of one role each, a
/// turn's blocks joined to the one before it when both are the same
/// role's.
#[derive(Default)]
struct Turns(Vec<(&'static str, Vec<Value>)>);

impl Turns {
    fn push(&mut self, role: &'static str, blocks: Vec<Value>) {
        if blocks.is_empty() {
            return;
        }
        match self.0.last_mut() {
            Some((last, kept)) if *last == role => kept.extend(blocks),
            _ => self.0.push((role, blocks)),
        }
    }

    /// The turns as the request's messages, the first of them the
    /// person's ([`EARLIER`]).
    fn into_messages(mut self) -> Vec<Value> {
        if self.0.first().is_some_and(|(role, _)| *role != "user") {
            self.0.insert(0, ("user", text_block(EARLIER)));
        }
        self.0
            .into_iter()
            .map(|(role, content)| json!({"role": role, "content": content}))
            .collect()
    }
}

/// A text block, or none for empty text: the API refuses an empty one.
fn text_block(text: &str) -> Vec<Value> {
    if text.is_empty() {
        Vec::new()
    } else {
        vec![json!({"type": "text", "text": text})]
    }
}

/// Marks the last of a turn's `blocks` to be cached through, when it's
/// text with a word in it: a thinking block can't be marked, nor an empty
/// one.
fn mark_text(blocks: &mut [Value]) {
    if let Some(Value::Object(last)) = blocks.last_mut() {
        let text = last.get("text").and_then(Value::as_str);
        if text.is_some_and(|text| !text.trim().is_empty()) {
            last.insert(String::from("cache_control"), cached());
        }
    }
}

/// A [`Model`] for Anthropic's Messages API (WO-066).
///
/// `T` is the transport, as for the chat-completions provider. One
/// provider serves one run: the turns it keeps to send back are that
/// run's, and go when it does.
pub struct MessagesProvider<T: Transport> {
    endpoint: Endpoint,
    model: String,
    auth_header: Option<String>,
    redactor: Redactor,
    reasoning: ModelReasoning,
    transport: T,
    /// The model's context window, when it was declared.
    window: Option<u32>,
    /// What its server reported of the last request it answered.
    seen: Mutex<Option<Seen>>,
    /// The run's token budget, in input tokens summed over its calls.
    budget: Option<u64>,
    /// What a token read from the cache counts toward it (#1583).
    share: CachedShare,
    /// The input tokens its server reported, summed as they count toward it.
    spent: AtomicU64,
    /// Each assistant turn this provider was answered, by the history it
    /// was answered after ([`history_key`]).
    said: Mutex<BTreeMap<u64, Said>>,
    /// The tools the run offered last: offered again on a call with none.
    offered: Mutex<Vec<ToolDescription>>,
}

impl<T: Transport> MessagesProvider<T> {
    /// Builds the provider, validating the endpoint and model name.
    ///
    /// # Errors
    ///
    /// As [`ChatCompletionsProvider::new`][crate::ChatCompletionsProvider::new].
    pub fn new(config: ProviderConfig, transport: T) -> Result<Self, Error> {
        if config.model.is_empty() {
            return Err(Error::EmptyModelName);
        }
        let endpoint = Endpoint::parse(&config.endpoint)?;
        check_context_window(config.context_window)?;
        Ok(Self {
            endpoint,
            model: config.model,
            auth_header: config.bearer.map(|bearer| format!("Bearer {bearer}")),
            redactor: Redactor::default(),
            reasoning: ModelReasoning::ProviderDefault,
            transport,
            window: config.context_window,
            seen: Mutex::new(None),
            budget: None,
            share: CachedShare::FULL,
            spent: AtomicU64::new(0),
            said: Mutex::new(BTreeMap::new()),
            offered: Mutex::new(Vec::new()),
        })
    }

    /// Keeps requests within `budget` input tokens, summed over the run's
    /// calls as its server reports them, cache reads and writes included.
    #[must_use]
    pub const fn with_token_budget(mut self, budget: u64) -> Self {
        self.budget = Some(budget);
        self
    }

    /// Redacts with `redactor`: the session's secrets, which no request
    /// this provider sends will carry.
    #[must_use]
    pub fn with_redactor(mut self, redactor: Redactor) -> Self {
        self.redactor = redactor;
        self
    }

    /// Thinks as `reasoning` says ([`effort`]).
    #[must_use]
    pub const fn with_reasoning(mut self, reasoning: ModelReasoning) -> Self {
        self.reasoning = reasoning;
        self
    }

    /// Counts a token its server read from the cache as `share` of one toward
    /// that budget (#1583), as the broker counts it.
    #[must_use]
    pub const fn with_cached_share(mut self, share: CachedShare) -> Self {
        self.share = share;
        self
    }

    /// The input tokens its server has reported, summed as they count toward
    /// the budget.
    fn spent(&self) -> u64 {
        self.spent.load(Ordering::Relaxed)
    }

    fn seen(&self) -> MutexGuard<'_, Option<Seen>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn said(&self) -> MutexGuard<'_, BTreeMap<u64, Said>> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn offered(&self) -> MutexGuard<'_, Vec<ToolDescription>> {
        self.offered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the session's redaction leaves `content` as it is: a kept
    /// turn it would change is signed, and the API would refuse it.
    fn unredacted(&self, content: &[Value]) -> bool {
        let mut redacted = Value::Array(content.to_vec());
        self.redactor.redact_value(&mut redacted);
        redacted
            .as_array()
            .is_some_and(|redacted| redacted == content)
    }

    /// A request of `bytes`, in tokens: what the server counted for the
    /// last one and a token for each [`BYTES_PER_TOKEN`] bytes added since,
    /// or, before it has said, a token for each of the whole.
    fn tokens_in(&self, bytes: usize) -> u64 {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        (*self.seen()).map_or(bytes / BYTES_PER_TOKEN, |seen| {
            seen.prompt_tokens
                .saturating_add(bytes.saturating_sub(seen.bytes) / BYTES_PER_TOKEN)
        })
    }

    /// The capability handshake: one short request offering the probe
    /// tool. A model that calls it can drive the loop. No tool call is
    /// forced: current models refuse a forced one, so the instruction
    /// asks for it.
    ///
    /// # Errors
    ///
    /// [`Error::Incapable`] for a model that doesn't call the probe tool,
    /// and the request's errors when it fails every try.
    pub fn verify_capabilities(&self) -> Result<(), Error> {
        let probe = vec![json!({"role": "user", "content": text_block(PROBE_INSTRUCTION)})];
        let tool = ToolDescription {
            name: String::from(PROBE_TOOL),
            description: String::from(PROBE_TOOL_DESCRIPTION),
            parameters_schema: json!({
                "type": "object",
                "properties": {"ready": {"type": "boolean"}},
                "required": ["ready"],
            }),
        };
        let wire = to_wire(&self.body(Vec::new(), probe, &[tool]))?;
        let mut refusal = String::new();
        for attempt in 1..=ATTEMPTS {
            let reply = match self.post(&wire) {
                Err(error) if retried(&error) && attempt < ATTEMPTS => continue,
                reply => reply?,
            };
            refusal = match parse(&reply) {
                Ok((ModelAction::ToolCalls(calls), _))
                    if calls.iter().any(|call| call.name == PROBE_TOOL) =>
                {
                    return Ok(());
                }
                // Asking again won't change a model that declined.
                Err(Error::Declined) => return Err(Error::Declined),
                Ok((ModelAction::ToolCalls(_), _)) => {
                    String::from("it answered the capability probe by calling another tool")
                }
                Ok((ModelAction::Text(_), _)) => {
                    String::from("it answered the capability probe in text: it does not call tools")
                }
                Err(error) => {
                    format!("it answered the capability probe without a usable tool call ({error})")
                }
            };
        }
        Err(Error::Incapable { reason: refusal })
    }

    /// A request: `system`, the conversation `messages` and `tools`, with
    /// the bound, thinking, its effort, the cache marks and a stream.
    fn body(&self, system: Vec<Value>, messages: Vec<Value>, tools: &[ToolDescription]) -> Value {
        let mut fields = Map::new();
        fields.insert(String::from("model"), Value::from(self.model.clone()));
        fields.insert(String::from("max_tokens"), Value::from(MESSAGES_MAX_TOKENS));
        if !system.is_empty() {
            fields.insert(String::from("system"), Value::Array(system));
        }
        fields.insert(String::from("messages"), Value::Array(messages));
        if !tools.is_empty() {
            let mut defs: Vec<Value> = tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "input_schema": tool.parameters_schema,
                    })
                })
                .collect();
            // The tools are the start of every request: cached through
            // the last of them.
            if let Some(Value::Object(last)) = defs.last_mut() {
                last.insert(String::from("cache_control"), cached());
            }
            fields.insert(String::from("tools"), Value::Array(defs));
        }
        fields.insert(String::from("thinking"), thinking(self.reasoning));
        if let Some(effort) = effort(self.reasoning) {
            fields.insert(String::from("output_config"), json!({"effort": effort}));
        }
        // The conversation so far, cached through its last block: each
        // call of a run reads the one before it from the cache.
        fields.insert(String::from("cache_control"), cached());
        // The standard tier, by name, not the account's (WO-066).
        if let Some(tier) = self.endpoint.standard_tier() {
            fields.insert(String::from("service_tier"), Value::from(tier));
        }
        fields.insert(String::from("stream"), Value::Bool(true));
        Value::Object(fields)
    }

    /// Builds the request from the loop's history, redacted. A call
    /// offered no tools sends the run's last ones again.
    fn request(&self, messages: &[Message], tools: &[ToolDescription]) -> Result<Value, Error> {
        let tools = {
            let mut offered = self.offered();
            if !tools.is_empty() {
                *offered = tools.to_vec();
            }
            offered.clone()
        };
        let (system, conversation) = self.conversation(messages)?;
        let mut body = self.body(system, conversation, &tools);
        self.redactor.redact_value(&mut body);
        Ok(body)
    }

    /// The history as the API takes it: the leading system messages as
    /// the system prompt, cached, and the rest as the conversation.
    fn conversation(&self, messages: &[Message]) -> Result<(Vec<Value>, Vec<Value>), Error> {
        let said = self.said();
        let mut system = Vec::new();
        let mut turns = Turns::default();
        let mut history = DefaultHasher::new();
        let mut tool_turn = 0;
        let answered = last_answer(messages);
        for (place, message) in messages.iter().enumerate() {
            let kept = made(message).and_then(|made| {
                said.get(&history.finish())
                    .filter(|said| said.made == made && self.unredacted(&said.content))
            });
            add_to_key(&mut history, message);
            match message {
                Message::System(text) if turns.0.is_empty() => system.extend(text_block(text)),
                Message::System(_) => {
                    return Err(Error::BadResponse {
                        reason: String::from(
                            "internal error: a system message after the conversation began",
                        ),
                    });
                }
                // Recalled memory, gathered sources and the loop's own
                // notes are data and the harness's word, never
                // instructions: user-role, as for chat completions.
                Message::User(text)
                | Message::RecalledMemory(text)
                | Message::Evidence(text)
                | Message::Note(text) => turns.push("user", text_block(text)),
                Message::Assistant(text) => {
                    let mut said =
                        kept.map_or_else(|| text_block(text), |said| said.content.clone());
                    // The exchanges are the same in the chat's next
                    // message: cached through the last of them.
                    if answered == Some(place) {
                        mark_text(&mut said);
                    }
                    turns.push("assistant", said);
                }
                Message::ToolUse { calls, results } => {
                    let (call_blocks, result_blocks) =
                        tool_turn_blocks(tool_turn, kept, calls, results)?;
                    turns.push("assistant", call_blocks);
                    turns.push("user", result_blocks);
                    tool_turn += 1;
                }
            }
        }
        // The system prompt is the same from run to run: cached. Anything
        // that follows it may not be, and is cached with the conversation.
        if let Some(Value::Object(prompt)) = system.first_mut() {
            prompt.insert(String::from("cache_control"), cached());
        }
        Ok((system, turns.into_messages()))
    }

    fn next_action_inner(
        &self,
        messages: &[Message],
        tools: &[ToolDescription],
    ) -> Result<ModelAction, Error> {
        let wire = to_wire(&self.request(messages, tools)?)?;
        // A try that failed as asking again may fix is asked again, up to
        // ATTEMPTS tries; the last one's failure is the answer.
        let mut failed = Error::EmptyReply;
        for _ in 0..ATTEMPTS {
            let reply = match self.post(&wire) {
                Err(error) if retried(&error) => {
                    failed = error;
                    continue;
                }
                reply => reply?,
            };
            match parse(&reply) {
                // Offered no tools, it called one anyway, and said
                // something beside: what it said is its answer. Its turn
                // isn't kept: its calls would go back with no results.
                Ok((ModelAction::ToolCalls(calls), content)) if tools.is_empty() => {
                    let text = text_of(&content);
                    return Ok(if text.is_empty() {
                        ModelAction::ToolCalls(calls)
                    } else {
                        ModelAction::Text(text)
                    });
                }
                Ok((action, content)) => {
                    self.said().insert(
                        history_key(messages),
                        Said {
                            made: made_by(&action),
                            content,
                        },
                    );
                    return Ok(action);
                }
                // A model that said nothing, or only thought, is asked
                // again: most often one try's luck.
                Err(error @ (Error::EmptyReply | Error::ThoughtOnly)) => failed = error,
                Err(error) => return Err(error),
            }
        }
        Err(failed)
    }

    /// Sends `wire` and returns the reply: a stream put back together
    /// ([`messages_stream::assemble`]), or the JSON reply as sent.
    fn post(&self, wire: &[u8]) -> Result<Value, Error> {
        let mut headers: Vec<(&str, &str)> = vec![
            ("content-type", "application/json"),
            ("anthropic-version", ANTHROPIC_VERSION),
        ];
        if let Some(auth) = &self.auth_header {
            headers.push(("authorization", auth.as_str()));
        }
        let reply = when_ready(&self.transport, || {
            let reply = self.transport.post(
                self.endpoint.destination(),
                &self.endpoint.messages_path(),
                &headers,
                wire,
            )?;
            read(&reply)
        })?;
        spend(&self.spent, self.share, reply.get("usage"));
        if let Some(prompt_tokens) = input_tokens(&reply) {
            *self.seen() = Some(Seen {
                prompt_tokens,
                bytes: u64::try_from(wire.len()).unwrap_or(u64::MAX),
            });
        }
        Ok(reply)
    }
}

/// `body` as it goes to the server.
pub(crate) fn to_wire(body: &Value) -> Result<Vec<u8>, Error> {
    serde_json::to_vec(body).map_err(|error| Error::BadResponse {
        reason: format!("failed to serialize request: {error}"),
    })
}

/// Whether a request that failed with `error` is asked again: its server
/// failed on it (5xx, as `overloaded` is), at once or mid-stream, and
/// didn't refuse it.
pub(crate) fn retried(error: &Error) -> bool {
    match error {
        Error::Transport(TransportError::HttpStatus(status)) => server_failed(*status),
        Error::FailedMidStream { status, .. } => !status.is_some_and(refused),
        Error::InvalidEndpoint { .. }
        | Error::EmptyModelName
        | Error::Transport(_)
        | Error::Incapable { .. }
        | Error::CutOff
        | Error::BadResponse { .. }
        | Error::EmptyReply
        | Error::ThoughtOnly
        | Error::Declined => false,
    }
}

/// A tool-call turn's blocks: the calls, as the reply gave them when it's
/// `kept` and names as many, and otherwise as the loop recorded them, by
/// ids of this provider's; and the results, by the same ids, in order,
/// each in the untrusted-data envelope.
fn tool_turn_blocks(
    turn: usize,
    kept: Option<&Said>,
    calls: &[ToolCall],
    results: &[hatchling_loop::tool::ToolOutput],
) -> Result<(Vec<Value>, Vec<Value>), Error> {
    if calls.len() != results.len() {
        return Err(Error::BadResponse {
            reason: String::from("internal error: tool calls and results misaligned"),
        });
    }
    let kept = kept.and_then(|said| {
        let ids: Vec<String> = said
            .content
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
            .filter_map(|block| block.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();
        (ids.len() == calls.len()).then(|| (said.content.clone(), ids))
    });
    let (call_blocks, ids) = kept.unwrap_or_else(|| {
        let ids: Vec<String> = (0..calls.len())
            .map(|index| format!("call-{turn}-{index}"))
            .collect();
        let blocks = calls
            .iter()
            .zip(&ids)
            .map(|(call, id)| {
                json!({"type": "tool_use", "id": id, "name": call.name, "input": call.arguments})
            })
            .collect();
        (blocks, ids)
    });
    let result_blocks = calls
        .iter()
        .zip(results)
        .zip(&ids)
        .map(|((call, result), id)| {
            let view = ToolResultView::from((call, result));
            // Tool output reaches the model inside the untrusted-data
            // envelope, never raw.
            let content = hatchling_prompt::wrap_tool_result(&view.tool, view.ok, &view.output);
            let mut block = json!({"type": "tool_result", "tool_use_id": id, "content": content});
            if !view.ok {
                if let Value::Object(fields) = &mut block {
                    fields.insert(String::from("is_error"), Value::Bool(true));
                }
            }
            block
        })
        .collect();
    Ok((call_blocks, result_blocks))
}

/// The reply's content blocks, each without the fields it gives as
/// `null`, and without an empty text block: the API takes back neither.
fn content_of(reply: &Value) -> Result<Vec<Value>, Error> {
    let content = reply
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::BadResponse {
            reason: String::from("response has no content"),
        })?;
    Ok(content
        .iter()
        .filter(|block| {
            block.get("type").and_then(Value::as_str) != Some("text")
                || block
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty())
        })
        .map(|block| {
            block.as_object().map_or_else(
                || block.clone(),
                |fields| {
                    Value::Object(
                        fields
                            .iter()
                            .filter(|(_, value)| !value.is_null())
                            .map(|(field, value)| (field.clone(), value.clone()))
                            .collect(),
                    )
                },
            )
        })
        .collect())
}

/// Whether `id` is a tool call's id as the API writes one, and takes
/// back: letters, digits, `_` and `-`.
pub(crate) fn is_tool_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// The reply's tool calls, each checked for an id of its own and a name.
fn tool_calls(content: &[Value]) -> Result<Vec<ToolCall>, Error> {
    let bad = |reason: &str| Error::BadResponse {
        reason: reason.to_owned(),
    };
    let mut ids = std::collections::BTreeSet::new();
    content
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
        .map(|block| {
            let id = block
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| is_tool_id(id))
                .ok_or_else(|| bad("tool call has no id, or one the API wouldn't take back"))?;
            if !ids.insert(id) {
                return Err(bad("two tool calls have the same id"));
            }
            let name = block
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| bad("tool call has no name"))?;
            let arguments = block
                .get("input")
                .cloned()
                .ok_or_else(|| bad("tool call has no input"))?;
            Ok(ToolCall {
                name: name.to_owned(),
                arguments,
            })
        })
        .collect()
}

/// The text `content` says, its text blocks joined.
fn text_of(content: &[Value]) -> String {
    content
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect()
}

/// Whether `content` holds thinking, each block of it signed as the API
/// signs it: one that isn't would be refused when it goes back.
fn thought(content: &[Value]) -> Result<bool, Error> {
    let mut thought = false;
    for block in content {
        let signed = match block.get("type").and_then(Value::as_str) {
            Some("thinking") => "signature",
            Some("redacted_thinking") => "data",
            Some(_) | None => continue,
        };
        if block
            .get(signed)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            return Err(Error::BadResponse {
                reason: format!("a thinking block has no {signed}"),
            });
        }
        thought = true;
    }
    Ok(thought)
}

/// The reply `body` holds: a stream put back together, or its JSON.
fn read(body: &[u8]) -> Result<Value, Error> {
    if is_stream(body) {
        return Ok(messages_stream::assemble(body)?);
    }
    serde_json::from_slice(body).map_err(|error| Error::BadResponse {
        reason: format!("response is not JSON: {error}"),
    })
}

/// A Messages reply read as the provider reads it, streamed or not, for the
/// fuzz targets (WO-050): the action, and the turn kept to send back.
///
/// # Errors
///
/// As the provider's own reading.
#[cfg(feature = "fuzzing")]
pub fn fuzz_parse_reply(body: &[u8]) -> Result<(ModelAction, Vec<Value>), Error> {
    parse(&read(body)?)
}

/// A finished Messages reply holding `turn`, read again, for the fuzz targets
/// (WO-050).
///
/// # Errors
///
/// As the provider's own reading.
#[cfg(feature = "fuzzing")]
pub fn fuzz_parse_turn(turn: &[Value]) -> Result<(ModelAction, Vec<Value>), Error> {
    parse(&json!({"stop_reason": "end_turn", "content": turn}))
}

/// Reads a Messages reply into the loop's next action, and the content
/// to send back for it.
///
/// Tool calls win over text, as for chat completions. A reply the
/// model declined is [`Error::Declined`]; one stopped at its bound is cut
/// off, or all thinking when it said nothing; anything else that isn't
/// an answer fails closed.
fn parse(reply: &Value) -> Result<(ModelAction, Vec<Value>), Error> {
    let stop = reply.get("stop_reason").and_then(Value::as_str);
    match stop {
        Some("refusal") => return Err(Error::Declined),
        // Only a server tool pauses a turn, and none is ever offered.
        Some("pause_turn") => {
            return Err(Error::BadResponse {
                reason: String::from(
                    "the reply paused its turn for a server tool, which Hatchling never offers",
                ),
            });
        }
        _ => {}
    }
    let content = content_of(reply)?;
    let calls = tool_calls(&content)?;
    let text = text_of(&content);
    let thought = thought(&content)?;
    // The window is full: asked again, it would be full again.
    if stop == Some("model_context_window_exceeded") {
        return Err(Error::CutOff);
    }
    if stop == Some("max_tokens") {
        return Err(if calls.is_empty() && text.is_empty() && thought {
            Error::ThoughtOnly
        } else {
            Error::CutOff
        });
    }
    if !calls.is_empty() {
        return Ok((ModelAction::ToolCalls(calls), content));
    }
    if !text.is_empty() {
        return Ok((ModelAction::Text(text), content));
    }
    Err(if thought {
        Error::ThoughtOnly
    } else {
        Error::EmptyReply
    })
}

impl<T: Transport> Model for MessagesProvider<T> {
    /// Whether the request fits ([`fits_in`]), measured as sent. One this
    /// can't build does.
    ///
    /// A call offered no tools is a run's last, and sends the run's tools
    /// again, so it's no smaller than the one before: one that's offered
    /// them leaves room for it (#1060).
    fn fits(&self, messages: &[Message], tools: &[ToolDescription]) -> bool {
        let Ok(wire) = self
            .request(messages, tools)
            .and_then(|body| to_wire(&body))
        else {
            return true;
        };
        let goes_on = !tools.is_empty();
        fits_in(wire.len(), self.tokens_in(wire.len()), self.window, goes_on)
    }

    /// Whether the request keeps what's spent within the budget. Without
    /// a budget, or a request this can't build, it does.
    fn affords(&self, messages: &[Message], tools: &[ToolDescription]) -> bool {
        let Some(budget) = self.budget else {
            return true;
        };
        let Ok(wire) = self
            .request(messages, tools)
            .and_then(|body| to_wire(&body))
        else {
            return true;
        };
        self.spent().saturating_add(self.tokens_in(wire.len())) <= budget
    }

    fn next_action(
        &self,
        messages: &[Message],
        tools: &[ToolDescription],
    ) -> Result<ModelAction, LoopError> {
        self.next_action_inner(messages, tools)
            .map_err(|error| loop_error(&error))
    }
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
