//! The Responses provider (WO-066): [`Model`] ↔ `OpenAI`'s Responses API.
//!
//! The same rules hold as for the other providers: every request is
//! redacted by the session's [`Redactor`] before it reaches the
//! transport, the endpoint is the operator's and parsed once,
//! [`ResponsesProvider::verify_capabilities`] refuses a model that doesn't
//! call tools, and every reply this can't read fails closed. The key is
//! the egress proxy's to add, as `Authorization: Bearer`.
//!
//! `OpenAI`'s current models think while they call tools only through this
//! API. What it needs that chat completions doesn't:
//! - **No conversation state is kept on `OpenAI`'s side.** Every request says
//!   `store: false` and carries the whole conversation itself; none names
//!   an earlier response, a conversation, a stored prompt or a background
//!   job. The egress policy refuses one that would.
//! - **The model's own turns go back as they came.** A reply's reasoning
//!   items come sealed by `OpenAI` (`encrypted_content`, asked for by
//!   `include`), and go back with the turn's calls and text, in place of
//!   the loop's record of it, by the same rule as the Messages provider's
//!   thinking: only after the same history, and only where the loop
//!   recorded the same text or tool calls. A reasoning item that isn't
//!   sealed could go back only to be looked up where nothing is kept, so a
//!   turn with one goes as the loop recorded it, reasoning left out.
//!   `OpenRouter` sends its reasoning that way, as text.
//! - **The tools are offered on every call of a run**, as for Messages:
//!   the run's tools are the start of every request, read from the cache
//!   on each call after the first.
//! - **The system prompt is the input's first message**, the developer's,
//!   on `OpenAI`'s own API, so it's read from the cache too. Its models
//!   from GPT-6.2 on put `instructions` after the conversation, at the
//!   full price on every call. Another server is sent it as
//!   `instructions`: it may not know the role.
//! - **Tool calls carry the API's call ids**, and each call's output goes
//!   back by its id, right after the calls.
//! - **Reasoning is at the effort the operator chose** ([`effort`]), and a
//!   tool call is never forced.
//! - **A model that declines** (a refusal, or a reply its content filter
//!   stopped) is said as that, not as a reply this can't read.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::chat_stream::is_stream;
use hatchling_core::responses_stream;
use hatchling_core::{CachedShare, ModelReasoning};
use hatchling_loop::tool::{ToolCall, ToolDescription, ToolOutput};
use hatchling_loop::{Error as LoopError, Message, Model, ModelAction, ToolResultView};
use hatchling_prompt::probe::{PROBE_INSTRUCTION, PROBE_TOOL, PROBE_TOOL_DESCRIPTION};
use serde_json::{Map, Value, json};

use crate::endpoint::Endpoint;
use crate::error::Error;
use crate::messages::{
    DEFAULT_EFFORT, Said, Seen, add_to_key, history_key, is_tool_id, made, made_by, retried,
    to_wire,
};
use crate::provider::{
    ATTEMPTS, ProviderConfig, check_context_window, fits_in, loop_error, spend, when_ready,
};
use crate::redact::Redactor;
use crate::transport::Transport;

/// The most one Responses call may write, reasoning and answer together.
///
/// Half of the 128,000 tokens `OpenAI`'s current models may write, as for
/// Messages: room for reasoning at a high effort and a long answer, and a
/// streamed reply of this many is within what the egress proxy keeps of a
/// hosted stream.
pub const RESPONSES_MAX_OUTPUT_TOKENS: u32 = 64_000;

/// What each request asks to be sent back: the reasoning items sealed, so
/// they can go back without `OpenAI` keeping them.
const INCLUDE: &str = "reasoning.encrypted_content";

/// The effort `reasoning` asks for: the operator's, [`DEFAULT_EFFORT`]
/// when it's the provider's choice, and `none` with thinking off (a model
/// that can't turn it off refuses the request).
///
/// `OpenAI`'s current models take `low` to `max` (WO-066's notes), so the
/// least, `minimal`, is `low`.
#[must_use]
pub const fn effort(reasoning: ModelReasoning) -> &'static str {
    match reasoning {
        ModelReasoning::ProviderDefault => DEFAULT_EFFORT,
        ModelReasoning::Disabled => "none",
        ModelReasoning::Minimal | ModelReasoning::Low => "low",
        ModelReasoning::Medium => "medium",
        ModelReasoning::High => "high",
        ModelReasoning::Xhigh => "xhigh",
        ModelReasoning::Max => "max",
    }
}

/// The input tokens a Responses reply's usage counts. Its `input_tokens`
/// counts the cached ones in, as chat completions' `prompt_tokens` does.
fn input_tokens(reply: &Value) -> Option<u64> {
    reply.pointer("/usage/input_tokens").and_then(Value::as_u64)
}

/// A message item of `role` saying `text`, or none for empty text.
fn said(role: &str, text: &str) -> Option<Value> {
    (!text.is_empty()).then(|| json!({"role": role, "content": text}))
}

/// The type of `item`, or `""`.
fn kind(item: &Value) -> &str {
    item.get("type").and_then(Value::as_str).unwrap_or_default()
}

/// A [`Model`] for `OpenAI`'s Responses API (WO-066), kept stateless.
///
/// `T` is the transport, as for the other providers. One provider serves
/// one run: the turns it keeps to send back are that run's, and go when
/// it does.
pub struct ResponsesProvider<T: Transport> {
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
    /// was answered after ([`history_key`]): its output items, as they came.
    said: Mutex<BTreeMap<u64, Said>>,
    /// The tools the run offered last: offered again on a call with none.
    offered: Mutex<Vec<ToolDescription>>,
}

impl<T: Transport> ResponsesProvider<T> {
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
    /// calls as its server reports them.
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

    /// Reasons as `reasoning` says ([`effort`]).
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

    /// Whether the session's redaction leaves `items` as they are: a kept
    /// turn it would change goes back as the loop recorded it instead, so
    /// a sealed reasoning item never goes back beside text it was not
    /// given with.
    fn unredacted(&self, items: &[Value]) -> bool {
        let mut redacted = Value::Array(items.to_vec());
        self.redactor.redact_value(&mut redacted);
        redacted
            .as_array()
            .is_some_and(|redacted| redacted == items)
    }

    /// A request of `bytes`, in tokens, as the Messages provider counts it.
    fn tokens_in(&self, bytes: usize) -> u64 {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        (*self.seen()).map_or(bytes / hatchling_loop::BYTES_PER_TOKEN, |seen| {
            seen.prompt_tokens
                .saturating_add(bytes.saturating_sub(seen.bytes) / hatchling_loop::BYTES_PER_TOKEN)
        })
    }

    /// The capability handshake: one short request offering the probe
    /// tool. A model that calls it can drive the loop. No tool call is
    /// forced: the instruction asks for it.
    ///
    /// # Errors
    ///
    /// [`Error::Incapable`] for a model that doesn't call the probe tool,
    /// [`Error::Declined`] for one that declines, and the request's errors
    /// when it fails every try.
    pub fn verify_capabilities(&self) -> Result<(), Error> {
        let probe = vec![json!({"role": "user", "content": PROBE_INSTRUCTION})];
        let tool = ToolDescription {
            name: String::from(PROBE_TOOL),
            description: String::from(PROBE_TOOL_DESCRIPTION),
            parameters_schema: json!({
                "type": "object",
                "properties": {"ready": {"type": "boolean"}},
                "required": ["ready"],
            }),
        };
        let wire = to_wire(&self.body(&[], probe, &[tool]))?;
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

    /// A request: the `system` prompt and what's told after it, the
    /// conversation `input` and `tools`, with the bound, the effort,
    /// nothing stored, and a stream. `OpenAI` is sent the prompt as the
    /// input's first message, which its models cache, and the rest as
    /// `instructions`; another server, all of it as `instructions`.
    fn body(&self, system: &[&str], mut input: Vec<Value>, tools: &[ToolDescription]) -> Value {
        let mut fields = Map::new();
        fields.insert(String::from("model"), Value::from(self.model.clone()));
        let instructions = match system.split_first() {
            Some((prompt, rest)) if self.endpoint.is_openai() => {
                input.insert(0, json!({"role": "developer", "content": prompt}));
                rest
            }
            _ => system,
        };
        if !instructions.is_empty() {
            let instructions = instructions.join("\n\n");
            fields.insert(String::from("instructions"), Value::from(instructions));
        }
        fields.insert(String::from("input"), Value::Array(input));
        if !tools.is_empty() {
            let defs = tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters_schema,
                        "strict": false,
                    })
                })
                .collect();
            fields.insert(String::from("tools"), Value::Array(defs));
        }
        fields.insert(
            String::from("reasoning"),
            json!({"effort": effort(self.reasoning)}),
        );
        fields.insert(String::from("include"), json!([INCLUDE]));
        fields.insert(
            String::from("max_output_tokens"),
            Value::from(RESPONSES_MAX_OUTPUT_TOKENS),
        );
        // The standard tier, by name, not the account's (WO-066).
        if let Some(tier) = self.endpoint.standard_tier() {
            fields.insert(String::from("service_tier"), Value::from(tier));
        }
        // Nothing of the call is kept on OpenAI's side (WO-066).
        fields.insert(String::from("store"), Value::Bool(false));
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
        let (system, input) = self.conversation(messages)?;
        let mut body = self.body(&system, input, &tools);
        self.redactor.redact_value(&mut body);
        Ok(body)
    }

    /// The history as the API takes it: the leading system messages as
    /// the instructions, and the rest as the input's items.
    fn conversation<'m>(
        &self,
        messages: &'m [Message],
    ) -> Result<(Vec<&'m str>, Vec<Value>), Error> {
        let said = self.said();
        let mut system: Vec<&str> = Vec::new();
        let mut input = Vec::new();
        let mut history = DefaultHasher::new();
        let mut tool_turn = 0;
        for message in messages {
            let kept = made(message).and_then(|made| {
                said.get(&history.finish())
                    .filter(|said| said.made == made && self.unredacted(&said.content))
            });
            add_to_key(&mut history, message);
            match message {
                Message::System(text) if input.is_empty() => {
                    if !text.is_empty() {
                        system.push(text);
                    }
                }
                Message::System(_) => {
                    return Err(Error::BadResponse {
                        reason: String::from(
                            "internal error: a system message after the conversation began",
                        ),
                    });
                }
                // Recalled memory, gathered sources and the loop's own
                // notes are data and the harness's word, never
                // instructions: user-role, as for the other providers.
                Message::User(text)
                | Message::RecalledMemory(text)
                | Message::Evidence(text)
                | Message::Note(text) => input.extend(said_by_user(text)),
                Message::Assistant(text) => match kept {
                    Some(said) => input.extend(said.content.iter().cloned()),
                    None => input.extend(said_assistant(text)),
                },
                Message::ToolUse { calls, results } => {
                    input.extend(tool_turn_items(tool_turn, kept, calls, results)?);
                    tool_turn += 1;
                }
            }
        }
        Ok((system, input))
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
                // isn't kept: its calls would go back with no outputs.
                Ok((ModelAction::ToolCalls(calls), items)) if tools.is_empty() => {
                    let text = text_of(&items);
                    return Ok(if text.is_empty() {
                        ModelAction::ToolCalls(calls)
                    } else {
                        ModelAction::Text(text)
                    });
                }
                Ok((action, items)) => {
                    // A turn goes back as it came only when all its
                    // reasoning can: sealed.
                    if sealed(&items) {
                        self.said().insert(
                            history_key(messages),
                            Said {
                                made: made_by(&action),
                                content: items,
                            },
                        );
                    }
                    return Ok(action);
                }
                // A model that said nothing, or only reasoned, is asked
                // again: most often one try's luck.
                Err(error @ (Error::EmptyReply | Error::ThoughtOnly)) => failed = error,
                Err(error) => return Err(error),
            }
        }
        Err(failed)
    }

    /// Sends `wire` and returns the reply: a stream put back together
    /// ([`responses_stream::assemble`]), or the JSON reply as sent.
    fn post(&self, wire: &[u8]) -> Result<Value, Error> {
        let mut headers: Vec<(&str, &str)> = vec![("content-type", "application/json")];
        if let Some(auth) = &self.auth_header {
            headers.push(("authorization", auth.as_str()));
        }
        let reply = when_ready(&self.transport, || {
            let reply = self.transport.post(
                self.endpoint.destination(),
                &self.endpoint.responses_path(),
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

/// The user's `text` as an input item, or none for empty text.
fn said_by_user(text: &str) -> Option<Value> {
    said("user", text)
}

/// An assistant turn's `text`, as the loop recorded it, or none for empty
/// text.
fn said_assistant(text: &str) -> Option<Value> {
    said("assistant", text)
}

/// A tool-call turn's items: the calls, as the reply gave them when it's
/// `kept` and names as many, and otherwise as the loop recorded them, by
/// call ids of this provider's; then each call's output by the same id, in
/// order, in the untrusted-data envelope.
fn tool_turn_items(
    turn: usize,
    kept: Option<&Said>,
    calls: &[ToolCall],
    results: &[ToolOutput],
) -> Result<Vec<Value>, Error> {
    if calls.len() != results.len() {
        return Err(Error::BadResponse {
            reason: String::from("internal error: tool calls and results misaligned"),
        });
    }
    let kept = kept.and_then(|said| {
        let ids: Vec<String> = said
            .content
            .iter()
            .filter(|item| kind(item) == "function_call")
            .filter_map(|item| {
                item.get("call_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        (ids.len() == calls.len()).then(|| (said.content.clone(), ids))
    });
    let (mut items, ids) = kept.unwrap_or_else(|| {
        let ids: Vec<String> = (0..calls.len())
            .map(|index| format!("call_{turn}_{index}"))
            .collect();
        let items = calls
            .iter()
            .zip(&ids)
            .map(|(call, id)| {
                json!({
                    "type": "function_call",
                    "call_id": id,
                    "name": call.name,
                    "arguments": call.arguments.to_string(),
                })
            })
            .collect();
        (items, ids)
    });
    items.extend(
        calls
            .iter()
            .zip(results)
            .zip(&ids)
            .map(|((call, result), id)| {
                let view = ToolResultView::from((call, result));
                // Tool output reaches the model inside the untrusted-data
                // envelope, never raw.
                let output = hatchling_prompt::wrap_tool_result(&view.tool, view.ok, &view.output);
                json!({"type": "function_call_output", "call_id": id, "output": output})
            }),
    );
    Ok(items)
}

/// `value` without the fields it gives as `null`, at every depth: the API
/// takes back an item without them.
fn without_nulls(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(field, value)| (field.clone(), without_nulls(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(without_nulls).collect()),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            other.clone()
        }
    }
}

/// Whether every reasoning item in `items` is sealed, so the turn can go
/// back as it came: an unsealed one would be looked up on the server's
/// side, where nothing is kept.
fn sealed(items: &[Value]) -> bool {
    items
        .iter()
        .filter(|item| kind(item) == "reasoning")
        .all(|item| {
            item.get("encrypted_content")
                .and_then(Value::as_str)
                .is_some_and(|sealed| !sealed.is_empty())
        })
}

/// The reply's output items, as they'd go back: only the kinds Hatchling
/// asks for.
fn items_of(output: &[Value]) -> Result<Vec<Value>, Error> {
    let bad = |reason: String| Error::BadResponse { reason };
    output
        .iter()
        .map(|item| match kind(item) {
            "message" | "function_call" | "reasoning" => Ok(without_nulls(item)),
            other => Err(bad(format!(
                "the reply has an item Hatchling never asks for: {}",
                other
                    .chars()
                    .filter(char::is_ascii_graphic)
                    .take(64)
                    .collect::<String>()
            ))),
        })
        .collect()
}

/// Each content part of the reply's messages.
fn parts(items: &[Value]) -> impl Iterator<Item = &Value> {
    items
        .iter()
        .filter(|item| kind(item) == "message")
        .filter_map(|item| item.get("content").and_then(Value::as_array))
        .flatten()
}

/// The text the reply's messages say, joined.
fn text_of(items: &[Value]) -> String {
    parts(items)
        .filter(|part| kind(part) == "output_text")
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect()
}

/// The reply's tool calls, each checked for a call id of its own, a name,
/// and arguments that are JSON.
fn tool_calls(items: &[Value]) -> Result<Vec<ToolCall>, Error> {
    let bad = |reason: &str| Error::BadResponse {
        reason: reason.to_owned(),
    };
    let mut ids = std::collections::BTreeSet::new();
    items
        .iter()
        .filter(|item| kind(item) == "function_call")
        .map(|item| {
            let id = item
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|id| is_tool_id(id))
                .ok_or_else(|| {
                    bad("tool call has no call id, or one the API wouldn't take back")
                })?;
            if !ids.insert(id) {
                return Err(bad("two tool calls have the same call id"));
            }
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| bad("tool call has no name"))?;
            let arguments = item
                .get("arguments")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("tool call has no arguments"))
                .and_then(|arguments| {
                    serde_json::from_str(arguments)
                        .map_err(|_| bad("tool call's arguments aren't JSON"))
                })?;
            Ok(ToolCall {
                name: name.to_owned(),
                arguments,
            })
        })
        .collect()
}

/// The reply `body` holds: a stream put back together, or its JSON.
fn read(body: &[u8]) -> Result<Value, Error> {
    if is_stream(body) {
        return Ok(responses_stream::assemble(body)?);
    }
    serde_json::from_slice(body).map_err(|error| Error::BadResponse {
        reason: format!("response is not JSON: {error}"),
    })
}

/// A Responses reply read as the provider reads it, streamed or not, for the
/// fuzz targets (WO-050): the action, and the turn kept to send back.
///
/// # Errors
///
/// As the provider's own reading.
#[cfg(feature = "fuzzing")]
pub fn fuzz_parse_reply(body: &[u8]) -> Result<(ModelAction, Vec<Value>), Error> {
    parse(&read(body)?)
}

/// A finished Responses reply holding `turn`, read again, for the fuzz targets
/// (WO-050).
///
/// # Errors
///
/// As the provider's own reading.
#[cfg(feature = "fuzzing")]
pub fn fuzz_parse_turn(turn: &[Value]) -> Result<(ModelAction, Vec<Value>), Error> {
    parse(&json!({"status": "completed", "output": turn}))
}

/// Reads a Responses reply into the loop's next action, and the items to
/// send back for it.
///
/// Tool calls win over text, as for the other providers. A reply the model
/// declined, or its content filter stopped, is [`Error::Declined`]; one
/// stopped at its output bound is cut off, or all reasoning when it said
/// nothing. Both are read before the items are, whatever state its last
/// item was left in. Anything else that isn't a finished answer fails
/// closed: a reply that says it failed, or doesn't say it finished.
fn parse(reply: &Value) -> Result<(ModelAction, Vec<Value>), Error> {
    let bad = |reason: &str| Error::BadResponse {
        reason: reason.to_owned(),
    };
    let status = reply.get("status").and_then(Value::as_str);
    let incomplete = match status {
        Some("completed") => false,
        Some("incomplete") => true,
        _ => return Err(bad("the reply doesn't say it finished")),
    };
    let output = reply
        .get("output")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("response has no output"))?;
    if parts(output).any(|part| kind(part) == "refusal") {
        return Err(Error::Declined);
    }
    if incomplete {
        let said =
            output.iter().any(|item| kind(item) == "function_call") || !text_of(output).is_empty();
        let thought = output.iter().any(|item| kind(item) == "reasoning");
        return Err(
            match reply
                .pointer("/incomplete_details/reason")
                .and_then(Value::as_str)
            {
                Some("content_filter") => Error::Declined,
                _ if !said && thought => Error::ThoughtOnly,
                _ => Error::CutOff,
            },
        );
    }
    let items = items_of(output)?;
    let calls = tool_calls(&items)?;
    let text = text_of(&items);
    let thought = items.iter().any(|item| kind(item) == "reasoning");
    if !calls.is_empty() {
        return Ok((ModelAction::ToolCalls(calls), items));
    }
    if !text.is_empty() {
        return Ok((ModelAction::Text(text), items));
    }
    Err(if thought {
        Error::ThoughtOnly
    } else {
        Error::EmptyReply
    })
}

impl<T: Transport> Model for ResponsesProvider<T> {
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
#[path = "responses_tests.rs"]
mod tests;
