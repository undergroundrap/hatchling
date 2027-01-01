use std::collections::VecDeque;
use std::fmt::Write as _;

use hatchling_loop::tool::ToolOutput;

use hatchling_core::InputTokens;

use super::*;

/// A transport that answers with its replies in turn, the last one again
/// once they run out, and records every request it saw.
struct Scripted {
    replies: Mutex<VecDeque<Result<Vec<u8>, u16>>>,
    seen: Mutex<Vec<Request>>,
}

/// One request a [`Scripted`] transport saw.
#[derive(Clone)]
struct Request {
    destination: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

/// The most requests one scripted transport answers: past it, it fails, so
/// a loop that never stops asking ends as a failed test.
const ASKS: usize = 4 * ATTEMPTS;

impl Scripted {
    fn new(replies: impl IntoIterator<Item = Result<String, u16>>) -> Self {
        Self {
            replies: Mutex::new(
                replies
                    .into_iter()
                    .map(|reply| reply.map(String::into_bytes))
                    .collect(),
            ),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn answering(reply: String) -> Self {
        Self::new([Ok(reply)])
    }

    fn seen(&self) -> Vec<Request> {
        self.seen
            .lock()
            .map(|seen| seen.clone())
            .unwrap_or_default()
    }

    /// The body of the request it saw last.
    fn last(&self) -> Value {
        self.seen()
            .last()
            .map(|request| request.body.clone())
            .unwrap_or_default()
    }
}

impl Transport for Scripted {
    fn post(
        &self,
        destination: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() >= ASKS {
            return Err(TransportError::Failed(String::from("asked without end")));
        }
        seen.push(Request {
            destination: destination.to_owned(),
            path: path.to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: serde_json::from_slice(body).unwrap_or_default(),
        });
        drop(seen);
        let mut replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        let reply = if replies.len() > 1 {
            replies.pop_front()
        } else {
            replies.front().cloned()
        };
        drop(replies);
        match reply {
            Some(Ok(bytes)) => Ok(bytes),
            Some(Err(status)) => Err(TransportError::HttpStatus(status)),
            None => Err(TransportError::Failed(String::from("no reply"))),
        }
    }

    /// It waits twice for a request turned away as too many.
    fn wait(&self, turn: u32) -> bool {
        turn < 2
    }
}

fn config(window: Option<u32>) -> ProviderConfig {
    ProviderConfig {
        endpoint: String::from("https://api.anthropic.com/v1"),
        model: String::from("claude-test"),
        bearer: Some(String::from("surrogate-token")),
        context_window: window,
    }
}

fn provider(transport: Scripted) -> MessagesProvider<Scripted> {
    MessagesProvider::new(config(None), transport).unwrap()
}

/// A Messages stream of `blocks`, each sent as the API sends it, ending
/// with `stop`, its usage `usage`.
fn stream(blocks: &[Value], stop: &str, usage: &Value) -> String {
    let mut events = vec![json!({
        "type": "message_start",
        "message": {"id": "msg_1", "type": "message", "role": "assistant", "model": "claude-test",
                    "content": [], "stop_reason": null, "usage": usage},
    })];
    for (index, block) in blocks.iter().enumerate() {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        let (start, deltas) = match kind {
            "text" => (
                json!({"type": "text", "text": ""}),
                vec![json!({"type": "text_delta", "text": block.get("text")})],
            ),
            "thinking" => (
                json!({"type": "thinking", "thinking": "", "signature": ""}),
                vec![
                    json!({"type": "thinking_delta", "thinking": block.get("thinking")}),
                    json!({"type": "signature_delta", "signature": block.get("signature")}),
                ],
            ),
            "tool_use" => (
                json!({"type": "tool_use", "id": block.get("id"), "name": block.get("name"), "input": {}}),
                vec![json!({"type": "input_json_delta",
                            "partial_json": block.get("input").map(Value::to_string)})],
            ),
            _ => (block.clone(), Vec::new()),
        };
        events.push(json!({"type": "content_block_start", "index": index, "content_block": start}));
        for delta in deltas {
            events.push(json!({"type": "content_block_delta", "index": index, "delta": delta}));
        }
        events.push(json!({"type": "content_block_stop", "index": index}));
    }
    events.push(json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": usage}));
    events.push(json!({"type": "message_stop"}));
    events.iter().fold(String::new(), |mut sent, event| {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let _ = write!(sent, "event: {kind}\ndata: {event}\n\n");
        sent
    })
}

/// The calls `action` made; none when it made none.
fn calls_of(action: Result<ModelAction, LoopError>) -> Vec<ToolCall> {
    match action {
        Ok(ModelAction::ToolCalls(calls)) => calls,
        _ => Vec::new(),
    }
}

/// The answer `action` gave, if it gave one.
fn text_of(action: Result<ModelAction, LoopError>) -> Option<String> {
    match action {
        Ok(ModelAction::Text(text)) => Some(text),
        _ => None,
    }
}

fn usage() -> Value {
    json!({"input_tokens": 10, "output_tokens": 5})
}

fn thought(text: &str) -> Value {
    json!({"type": "thinking", "thinking": text, "signature": format!("sig-{text}")})
}

fn said(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn call(id: &str, name: &str, input: &Value) -> Value {
    json!({"type": "tool_use", "id": id, "name": name, "input": input})
}

fn tool(name: &str) -> ToolDescription {
    ToolDescription {
        name: name.to_owned(),
        description: format!("The {name} tool."),
        parameters_schema: json!({"type": "object", "properties": {}}),
    }
}

fn opening() -> Vec<Message> {
    vec![
        Message::System(String::from("You are Hatchling.")),
        Message::User(String::from("What's in the folder?")),
    ]
}

/// A request goes to the Messages path with the reviewed API version and
/// the surrogate as a bearer token, never `x-api-key`. Its body asks for
/// a stream, adaptive thinking at the default effort and the cache, and
/// sends none of what the API version refuses or current models refuse.
#[test]
fn a_request_is_shaped_as_the_messages_api_takes_it() {
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    asking
        .next_action(&opening(), &[tool("ls"), tool("cat")])
        .unwrap();
    let seen = asking.transport.seen();
    assert_eq!(seen.len(), 1);
    let Some(request) = seen.first() else {
        return;
    };
    assert_eq!(request.destination, "api.anthropic.com:443");
    assert_eq!(request.path, "/v1/messages");
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        header("anthropic-version").as_deref(),
        Some(ANTHROPIC_VERSION)
    );
    assert_eq!(
        header("authorization").as_deref(),
        Some("Bearer surrogate-token")
    );
    assert_eq!(header("x-api-key"), None);
    let body = &request.body;
    assert_eq!(body.get("model"), Some(&json!("claude-test")));
    assert_eq!(body.get("max_tokens"), Some(&json!(MESSAGES_MAX_TOKENS)));
    assert_eq!(body.get("stream"), Some(&json!(true)));
    assert_eq!(body.get("thinking"), Some(&json!({"type": "adaptive"})));
    assert_eq!(body.get("output_config"), Some(&json!({"effort": "high"})));
    assert_eq!(
        body.get("cache_control"),
        Some(&json!({"type": "ephemeral"}))
    );
    assert_eq!(
        body.get("system"),
        Some(
            &json!([{"type": "text", "text": "You are Hatchling.", "cache_control": {"type": "ephemeral"}}])
        )
    );
    assert_eq!(
        body.get("messages"),
        Some(
            &json!([{"role": "user", "content": [{"type": "text", "text": "What's in the folder?"}]}])
        )
    );
    assert_eq!(
        body.get("tools"),
        Some(&json!([
            {"name": "ls", "description": "The ls tool.", "input_schema": {"type": "object", "properties": {}}},
            {"name": "cat", "description": "The cat tool.", "input_schema": {"type": "object", "properties": {}},
             "cache_control": {"type": "ephemeral"}},
        ]))
    );
    for refused in ["temperature", "top_p", "top_k", "tool_choice", "reasoning"] {
        assert_eq!(body.get(refused), None, "{refused}");
    }
    // The standard tier, by name, so the account's default doesn't
    // choose a dearer one.
    assert_eq!(body.get("service_tier"), Some(&json!("standard_only")));
}

/// Another server that speaks the Messages API isn't asked for a tier:
/// it may not take the field.
#[test]
fn another_messages_server_is_asked_for_no_tier() {
    let other = MessagesProvider::new(
        ProviderConfig {
            endpoint: String::from("https://models.example.com/v1"),
            ..config(None)
        },
        Scripted::answering(stream(&[said("Hi.")], "end_turn", &usage())),
    )
    .unwrap();
    other.next_action(&opening(), &[tool("ls")]).unwrap();
    assert_eq!(other.transport.last().get("service_tier"), None);
}

/// The operator's thinking setting, as the API spells its effort.
#[test]
fn the_effort_is_the_operators() {
    let cases = [
        (ModelReasoning::ProviderDefault, Some("high")),
        (ModelReasoning::Minimal, Some("low")),
        (ModelReasoning::Low, Some("low")),
        (ModelReasoning::Medium, Some("medium")),
        (ModelReasoning::High, Some("high")),
        (ModelReasoning::Xhigh, Some("xhigh")),
        (ModelReasoning::Max, Some("max")),
    ];
    for (reasoning, expected) in cases {
        let asking = provider(Scripted::answering(stream(
            &[said("Hi.")],
            "end_turn",
            &usage(),
        )))
        .with_reasoning(reasoning);
        asking.next_action(&opening(), &[]).unwrap();
        let body = asking.transport.last();
        assert_eq!(
            body.pointer("/output_config/effort")
                .and_then(Value::as_str),
            expected,
            "{reasoning:?}"
        );
        assert_eq!(body.get("thinking"), Some(&json!({"type": "adaptive"})));
    }
    let off = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )))
    .with_reasoning(ModelReasoning::Disabled);
    off.next_action(&opening(), &[]).unwrap();
    let body = off.transport.last();
    assert_eq!(body.get("thinking"), Some(&json!({"type": "disabled"})));
    assert_eq!(body.get("output_config"), None);
}

/// Parallel tool calls come back as one action; the turn goes back as it
/// came, thinking and signature unchanged, and the results follow in one
/// message, first, by the reply's ids, a failed one marked.
#[test]
fn a_tool_call_turn_goes_back_as_it_came_with_its_results_by_id() {
    let first = stream(
        &[
            thought("List, then read."),
            said("Looking."),
            call("toolu_a", "ls", &json!({"path": "."})),
            call("toolu_b", "cat", &json!({"path": "x"})),
        ],
        "tool_use",
        &usage(),
    );
    let asking = provider(Scripted::new([
        Ok(first),
        Ok(stream(
            &[thought("Done."), said("Two files.")],
            "end_turn",
            &usage(),
        )),
    ]));
    let mut history = opening();
    let tools = [tool("ls"), tool("cat")];
    let calls = calls_of(asking.next_action(&history, &tools));
    assert_eq!(
        calls
            .iter()
            .map(|call| call.name.as_str())
            .collect::<Vec<_>>(),
        ["ls", "cat"]
    );
    history.push(Message::ToolUse {
        calls,
        results: vec![
            ToolOutput::Ok(json!(["x", "y"])),
            ToolOutput::Err(String::from("no such file")),
        ],
    });
    history.push(Message::Note(String::from("Keep going.")));
    assert_eq!(
        text_of(asking.next_action(&history, &tools)).as_deref(),
        Some("Two files.")
    );
    let body = asking.transport.last();
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(messages.len(), 3);
    assert_eq!(
        messages.get(1),
        Some(&json!({"role": "assistant", "content": [
            {"type": "thinking", "thinking": "List, then read.", "signature": "sig-List, then read."},
            {"type": "text", "text": "Looking."},
            {"type": "tool_use", "id": "toolu_a", "name": "ls", "input": {"path": "."}},
            {"type": "tool_use", "id": "toolu_b", "name": "cat", "input": {"path": "x"}},
        ]}))
    );
    let results = messages
        .get(2)
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let field = |index: usize, name: &str| {
        results
            .get(index)
            .and_then(|block| block.get(name))
            .cloned()
    };
    assert_eq!(field(0, "type"), Some(json!("tool_result")));
    assert_eq!(field(0, "tool_use_id"), Some(json!("toolu_a")));
    assert_eq!(field(0, "is_error"), None);
    assert_eq!(field(1, "tool_use_id"), Some(json!("toolu_b")));
    assert_eq!(field(1, "is_error"), Some(json!(true)));
    assert_eq!(
        results.get(2),
        Some(&json!({"type": "text", "text": "Keep going."}))
    );
    // The output goes inside the untrusted-data envelope.
    let wrapped = field(0, "content").and_then(|content| content.as_str().map(str::to_owned));
    assert_eq!(
        wrapped,
        Some(hatchling_prompt::wrap_tool_result(
            "ls",
            true,
            &json!(["x", "y"])
        ))
    );
}

/// An answer the loop kept, then held, goes back with its thinking.
#[test]
fn an_answer_goes_back_as_it_came() {
    let asking = provider(Scripted::new([
        Ok(stream(
            &[thought("Hmm."), said("Maybe.")],
            "end_turn",
            &usage(),
        )),
        Ok(stream(&[said("Yes.")], "end_turn", &usage())),
    ]));
    let mut history = opening();
    let answer = text_of(asking.next_action(&history, &[]));
    assert_eq!(answer.as_deref(), Some("Maybe."));
    history.push(Message::Assistant(answer.unwrap_or_default()));
    history.push(Message::Note(String::from("Check it first.")));
    asking.next_action(&history, &[]).unwrap();
    assert_eq!(
        asking.transport.last().pointer("/messages/1"),
        Some(&json!({"role": "assistant", "content": [
            {"type": "thinking", "thinking": "Hmm.", "signature": "sig-Hmm."},
            {"type": "text", "text": "Maybe."},
        ]}))
    );
}

/// A history this provider didn't answer goes as the loop recorded it:
/// tool calls by ids of its own, results by the same, text as text, and
/// an empty turn not at all. So does a turn kept for other calls than
/// the history's.
#[test]
fn a_turn_it_did_not_answer_goes_as_the_loop_recorded_it() {
    let history = vec![
        Message::System(String::from("S")),
        Message::User(String::from("Earlier.")),
        Message::Assistant(String::new()),
        Message::Assistant(String::from("Earlier answer.")),
        Message::User(String::from("Now.")),
        Message::ToolUse {
            calls: vec![ToolCall {
                name: String::from("ls"),
                arguments: json!({}),
            }],
            results: vec![ToolOutput::Ok(json!([]))],
        },
    ];
    let asking = provider(Scripted::answering(stream(
        &[said("Done.")],
        "end_turn",
        &usage(),
    )));
    // A turn kept after this history, for a call the history doesn't have.
    asking.said().insert(
        history_key(history.get(..5).unwrap_or_default()),
        Said {
            made: String::from("calls:cat({})"),
            content: vec![thought("x"), call("toolu_z", "cat", &json!({}))],
        },
    );
    asking.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(
        asking.transport.last().get("messages"),
        Some(&json!([
            {"role": "user", "content": [{"type": "text", "text": "Earlier."}]},
            {"role": "assistant", "content": [{"type": "text", "text": "Earlier answer."}]},
            {"role": "user", "content": [{"type": "text", "text": "Now."}]},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "call-0-0", "name": "ls", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "call-0-0",
              "content": hatchling_prompt::wrap_tool_result("ls", true, &json!([]))}]},
        ]))
    );
}

/// A system message after the conversation began isn't moved to the top:
/// the request fails closed.
#[test]
fn a_late_system_message_fails_closed() {
    let mut history = opening();
    history.push(Message::System(String::from("Late.")));
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    assert!(matches!(
        asking.next_action(&history, &[]),
        Err(LoopError::ModelFailed(_))
    ));
    assert!(asking.transport.seen().is_empty());
}

/// A model that declines is said as that, in plain words, and not asked
/// again.
#[test]
fn a_refusal_is_said_as_one() {
    let asking = provider(Scripted::answering(stream(&[], "refusal", &usage())));
    let reason = match asking.next_action(&opening(), &[]) {
        Err(LoopError::ModelDeclined(reason)) => reason,
        _ => String::new(),
    };
    assert!(reason.contains("declined to answer"), "{reason}");
    assert_eq!(asking.transport.seen().len(), 1);
}

/// At its bound: a reply that said something is cut off, and one that
/// only thought is asked again, until the tries run out. A paused turn,
/// which only a server tool makes, fails closed.
#[test]
fn a_reply_at_its_bound_or_paused_isnt_an_answer() {
    let cut = provider(Scripted::answering(stream(
        &[said("Half")],
        "max_tokens",
        &usage(),
    )));
    assert!(matches!(
        cut.next_action(&opening(), &[]),
        Err(LoopError::ModelCutOff(_))
    ));
    assert_eq!(cut.transport.seen().len(), 1);
    // It thought and began to say something: cut off, not all thinking.
    let thought_and_said = provider(Scripted::answering(stream(
        &[thought("..."), said("Half")],
        "max_tokens",
        &usage(),
    )));
    assert!(matches!(
        thought_and_said.next_action(&opening(), &[]),
        Err(LoopError::ModelCutOff(_))
    ));
    assert_eq!(thought_and_said.transport.seen().len(), 1);
    // A full window is full again if asked again: cut off at once.
    let full = provider(Scripted::answering(stream(
        &[thought("...")],
        "model_context_window_exceeded",
        &usage(),
    )));
    assert!(matches!(
        full.next_action(&opening(), &[]),
        Err(LoopError::ModelCutOff(_))
    ));
    assert_eq!(full.transport.seen().len(), 1);
    let only_thought = provider(Scripted::answering(stream(
        &[thought("...")],
        "max_tokens",
        &usage(),
    )));
    assert!(matches!(
        only_thought.next_action(&opening(), &[]),
        Err(LoopError::ModelThoughtOnly(_))
    ));
    assert_eq!(only_thought.transport.seen().len(), ATTEMPTS);
    let thought_then_said = provider(Scripted::new([
        Ok(stream(&[thought("...")], "max_tokens", &usage())),
        Ok(stream(&[said("Done.")], "end_turn", &usage())),
    ]));
    assert!(matches!(
        thought_then_said.next_action(&opening(), &[]),
        Ok(ModelAction::Text(text)) if text == "Done."
    ));
    let silent = provider(Scripted::answering(stream(&[], "end_turn", &usage())));
    assert!(matches!(
        silent.next_action(&opening(), &[]),
        Err(LoopError::ModelSilent(_))
    ));
    assert_eq!(silent.transport.seen().len(), ATTEMPTS);
    let paused = provider(Scripted::answering(stream(
        &[said("x")],
        "pause_turn",
        &usage(),
    )));
    assert!(matches!(
        paused.next_action(&opening(), &[]),
        Err(LoopError::ModelFailed(_))
    ));
}

/// A server that failed (an overload, at once or mid-stream) is asked
/// again; one that refused the request, or the key, isn't, and is said as
/// that.
#[test]
fn a_failed_server_is_asked_again_and_a_refusal_isnt() {
    let overloaded = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"busy\"}}\n\n";
    let recovered = provider(Scripted::new([
        Err(529),
        Ok(overloaded.to_owned()),
        Ok(stream(&[said("Hi.")], "end_turn", &usage())),
    ]));
    assert!(matches!(
        recovered.next_action(&opening(), &[]),
        Ok(ModelAction::Text(_))
    ));
    assert_eq!(recovered.transport.seen().len(), 3);
    let down = provider(Scripted::new([Err(500)]));
    assert!(matches!(
        down.next_action(&opening(), &[]),
        Err(LoopError::ModelFailed(_))
    ));
    assert_eq!(down.transport.seen().len(), ATTEMPTS);
    for (status, refused) in [(400, "request"), (401, "key")] {
        let asking = provider(Scripted::new([Err(status)]));
        let outcome = asking.next_action(&opening(), &[]);
        assert_eq!(asking.transport.seen().len(), 1, "{status}");
        let as_said = matches!(
            (refused, outcome),
            ("request", Err(LoopError::RequestRefused(_))) | ("key", Err(LoopError::KeyRefused(_)))
        );
        assert!(as_said, "{status}");
    }
    let invalid = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"no\"}}\n\n";
    let refused_mid_stream = provider(Scripted::answering(invalid.to_owned()));
    assert!(matches!(
        refused_mid_stream.next_action(&opening(), &[]),
        Err(LoopError::RequestRefused(_))
    ));
    assert_eq!(refused_mid_stream.transport.seen().len(), 1);
}

/// A server with too many requests, at once or mid-stream, is waited for
/// and asked again, for as long as the transport waits (#1066).
#[test]
fn a_busy_server_is_waited_for() {
    let busy = String::from(
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"busy\"}}\n\n",
    );
    let served = provider(Scripted::new([
        Err(429),
        Ok(busy),
        Ok(stream(&[said("Hi.")], "end_turn", &usage())),
    ]));
    let action = served.next_action(&opening(), &[]);
    assert!(matches!(action, Ok(ModelAction::Text(_))));
    let asked = served.transport.seen();
    assert_eq!(asked.len(), 3);
    let mut bodies: Vec<_> = asked.into_iter().map(|request| request.body).collect();
    bodies.dedup();
    assert_eq!(bodies.len(), 1, "asked as it was");
    let still = provider(Scripted::new([Err(429)]));
    let failed = still.next_action(&opening(), &[]);
    assert!(matches!(failed, Err(LoopError::ModelBusy(_))));
    assert_eq!(still.transport.seen().len(), 3);
}

/// A reply sent whole, not streamed, is read too; one that isn't JSON, or
/// has no content, fails closed.
#[test]
fn a_whole_reply_is_read_too() {
    let whole = json!({"type": "message", "role": "assistant", "stop_reason": "tool_use",
                       "content": [{"type": "text", "text": "x", "citations": null},
                                   call("toolu_a", "ls", &json!({}))],
                       "usage": usage()});
    let asking = provider(Scripted::answering(whole.to_string()));
    assert!(matches!(
        asking.next_action(&opening(), &[tool("ls")]),
        Ok(ModelAction::ToolCalls(calls)) if calls.len() == 1
    ));
    // A field given as null isn't sent back.
    let kept = asking
        .said()
        .get(&history_key(&opening()))
        .map(|said| said.content.clone());
    assert_eq!(
        kept,
        Some(vec![said("x"), call("toolu_a", "ls", &json!({}))])
    );
    for bad in [
        String::from("not json"),
        json!({"stop_reason": "end_turn"}).to_string(),
    ] {
        let asking = provider(Scripted::answering(bad));
        assert!(matches!(
            asking.next_action(&opening(), &[]),
            Err(LoopError::ModelFailed(_))
        ));
    }
    let no_id = json!({"stop_reason": "tool_use", "content": [call("", "ls", &json!({}))]});
    let no_name = json!({"stop_reason": "tool_use", "content": [call("toolu_a", "", &json!({}))]});
    let no_input = json!({"stop_reason": "tool_use", "content": [{"type": "tool_use", "id": "t", "name": "ls"}]});
    for bad in [no_id, no_name, no_input] {
        let asking = provider(Scripted::answering(bad.to_string()));
        assert!(matches!(
            asking.next_action(&opening(), &[tool("ls")]),
            Err(LoopError::ModelFailed(_))
        ));
    }
}

/// The run's spend counts every input token billed: read uncached, from
/// the cache and into it. Its budget and its window are kept by the
/// server's count.
#[test]
fn the_budget_counts_cache_reads_and_writes() {
    let cached = json!({"input_tokens": 100, "cache_read_input_tokens": 1000,
                        "cache_creation_input_tokens": 50, "output_tokens": 5});
    let asking = MessagesProvider::new(
        config(Some(16_384)),
        Scripted::answering(stream(&[said("Hi.")], "end_turn", &cached)),
    )
    .unwrap()
    .with_token_budget(2000);
    asking.next_action(&opening(), &[]).unwrap();
    assert_eq!(asking.spent(), 1150);
    // A second call of about the same size would pass 2,000.
    assert!(!asking.affords(&opening(), &[]));
    assert!(asking.fits(&opening(), &[]));
    let mut long = opening();
    long.push(Message::User("x".repeat(3 * 16_384)));
    assert!(!asking.fits(&long, &[]));
    // With no window declared, up to what the broker forwards.
    let asking = provider(Scripted::answering(stream(&[], "end_turn", &usage())));
    assert!(asking.fits(&long, &[]));
    long.push(Message::User("x".repeat(1 << 20)));
    assert!(!asking.fits(&long, &[]));
    assert_eq!(input_tokens(&json!({"usage": {"output_tokens": 1}})), None);
}

/// A run that can't go on has room for its last call, which sends the run's
/// tools again (#1060).
#[test]
fn a_run_with_no_room_to_go_on_has_room_to_answer() {
    let asking = provider(Scripted::answering(stream(&[], "end_turn", &usage())));
    let mut history = opening();
    history.push(Message::User("x".repeat((1 << 20) - 60_000)));
    assert!(!asking.fits(&history, &[tool("look")]));
    history.push(Message::Note(String::from("say where you got to")));
    assert!(asking.fits(&history, &[]));
    history.push(Message::User("x".repeat(60_000)));
    assert!(!asking.fits(&history, &[]));
}

/// No secret the session registered leaves in a request.
#[test]
fn a_secret_is_redacted_before_it_leaves() {
    let redactor = Redactor::default();
    redactor.register("hunter2-secret");
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )))
    .with_redactor(redactor);
    let mut history = opening();
    history.push(Message::User(String::from("the key is hunter2-secret")));
    asking.next_action(&history, &[]).unwrap();
    let sent = asking.transport.last().to_string();
    assert!(!sent.contains("hunter2-secret"), "{sent}");
}

/// The probe passes a model that calls the probe tool, without forcing
/// it, and refuses one that answers in text or calls another tool.
#[test]
fn the_probe_passes_only_a_model_that_calls_its_tool() {
    let calls = provider(Scripted::answering(stream(
        &[call("toolu_p", PROBE_TOOL, &json!({"ready": true}))],
        "tool_use",
        &usage(),
    )));
    assert!(calls.verify_capabilities().is_ok());
    let body = calls.transport.last();
    assert_eq!(body.get("tool_choice"), None);
    assert_eq!(body.get("service_tier"), Some(&json!("standard_only")));
    assert_eq!(
        body.pointer("/tools/0/name").and_then(Value::as_str),
        Some(PROBE_TOOL)
    );
    let talks = provider(Scripted::answering(stream(
        &[said("Ready.")],
        "end_turn",
        &usage(),
    )));
    assert!(matches!(
        talks.verify_capabilities(),
        Err(Error::Incapable { .. })
    ));
    assert_eq!(talks.transport.seen().len(), ATTEMPTS);
    let other = provider(Scripted::answering(stream(
        &[call("toolu_p", "other", &json!({}))],
        "tool_use",
        &usage(),
    )));
    assert!(matches!(
        other.verify_capabilities(),
        Err(Error::Incapable { .. })
    ));
    let busy_then_calls = provider(Scripted::new([
        Err(529),
        Ok(stream(
            &[call("toolu_p", PROBE_TOOL, &json!({"ready": true}))],
            "tool_use",
            &usage(),
        )),
    ]));
    assert!(busy_then_calls.verify_capabilities().is_ok());
    let unreachable = provider(Scripted::new([Err(401)]));
    assert!(matches!(
        unreachable.verify_capabilities(),
        Err(Error::Transport(TransportError::HttpStatus(401)))
    ));
    assert_eq!(unreachable.transport.seen().len(), 1);
    let busy = provider(Scripted::new([Err(529)]));
    assert!(matches!(
        busy.verify_capabilities(),
        Err(Error::Transport(TransportError::HttpStatus(529)))
    ));
    assert_eq!(busy.transport.seen().len(), ATTEMPTS);
}

/// A provider for a model with no name, or an endpoint that isn't one,
/// isn't built.
#[test]
fn a_bad_configuration_is_refused() {
    let mut unnamed = config(None);
    unnamed.model = String::new();
    assert!(matches!(
        MessagesProvider::new(unnamed, Scripted::new([])),
        Err(Error::EmptyModelName)
    ));
    let mut plain = config(None);
    plain.endpoint = String::from("http://api.anthropic.com/v1");
    assert!(matches!(
        MessagesProvider::new(plain, Scripted::new([])),
        Err(Error::InvalidEndpoint { .. })
    ));
    assert!(matches!(
        MessagesProvider::new(config(Some(1024)), Scripted::new([])),
        Err(Error::Incapable { .. })
    ));
}

/// A tool-call turn, as the loop records it, after the reply `first`.
fn after_tool_turn(asking: &MessagesProvider<Scripted>) -> Vec<Message> {
    let mut history = opening();
    let calls = calls_of(asking.next_action(&history, &[tool("ls"), tool("cat")]));
    history.push(Message::ToolUse {
        results: calls.iter().map(|_| ToolOutput::Ok(json!("ok"))).collect(),
        calls,
    });
    history
}

fn listing() -> String {
    stream(
        &[thought("List."), call("toolu_a", "ls", &json!({}))],
        "tool_use",
        &usage(),
    )
}

/// The run's last call, offered no tools, sends the run's tools again,
/// unchanged and unforced: a request whose tools changed fails the API's
/// check of the history its thinking came with. A call it makes anyway,
/// with text beside it, is taken as the text.
#[test]
fn the_last_call_offers_the_runs_tools_again() {
    let asking = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(
            &[said("It has a."), call("toolu_b", "cat", &json!({}))],
            "tool_use",
            &usage(),
        )),
    ]));
    let mut history = after_tool_turn(&asking);
    history.push(Message::Note(String::from("Answer now.")));
    assert_eq!(
        text_of(asking.next_action(&history, &[])).as_deref(),
        Some("It has a.")
    );
    let seen = asking.transport.seen();
    let tools_sent = |index: usize| {
        seen.get(index)
            .and_then(|request| request.body.get("tools"))
            .cloned()
    };
    assert!(tools_sent(1).is_some());
    assert_eq!(tools_sent(1), tools_sent(0));
    assert_eq!(
        seen.get(1)
            .and_then(|request| request.body.get("tool_choice")),
        None
    );
    // A call with no text beside it is the loop's to handle.
    let calls_only = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(
            &[call("toolu_b", "cat", &json!({}))],
            "tool_use",
            &usage(),
        )),
    ]));
    let history = after_tool_turn(&calls_only);
    assert_eq!(calls_of(calls_only.next_action(&history, &[])).len(), 1);
    // A run that never offered tools sends none.
    let plain = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    plain.next_action(&opening(), &[]).unwrap();
    assert_eq!(plain.transport.last().get("tools"), None);
}

/// A turn kept after one history never goes back into another: the same
/// calls, after a different request, go as the loop recorded them.
#[test]
fn a_kept_turn_goes_back_only_after_its_own_history() {
    let asking = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[said("Done.")], "end_turn", &usage())),
    ]));
    let mut history = after_tool_turn(&asking);
    if let Some(Message::User(text)) = history.get_mut(1) {
        *text = String::from("Another request.");
    }
    asking.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(
        asking.transport.last().pointer("/messages/1"),
        Some(&json!({"role": "assistant", "content": [
            {"type": "tool_use", "id": "call-0-0", "name": "ls", "input": {}},
        ]}))
    );
}

/// A kept turn the session's redaction would change goes as the loop
/// recorded it, redacted; a tool's result is redacted too.
#[test]
fn a_kept_turn_with_a_secret_in_it_goes_as_the_loop_recorded_it() {
    let redactor = Redactor::default();
    let asking = provider(Scripted::new([
        Ok(stream(
            &[
                thought("The key is hunter2-secret."),
                call("toolu_a", "ls", &json!({})),
            ],
            "tool_use",
            &usage(),
        )),
        Ok(stream(&[said("Done.")], "end_turn", &usage())),
    ]))
    .with_redactor(redactor.clone());
    let mut history = opening();
    let calls = calls_of(asking.next_action(&history, &[tool("ls")]));
    history.push(Message::ToolUse {
        calls,
        results: vec![ToolOutput::Ok(json!("found hunter2-secret"))],
    });
    // Fetched during the run: no request after carries it.
    redactor.register("hunter2-secret");
    asking.next_action(&history, &[tool("ls")]).unwrap();
    let body = asking.transport.last();
    assert!(!body.to_string().contains("hunter2-secret"), "{body}");
    assert_eq!(
        body.pointer("/messages/1"),
        Some(&json!({"role": "assistant", "content": [
            {"type": "tool_use", "id": "call-0-0", "name": "ls", "input": {}},
        ]}))
    );
}

/// An empty text block isn't sent back; a reply whose tool ids the API
/// wouldn't take back, or whose thinking isn't signed, fails as it's read.
#[test]
fn a_reply_is_checked_for_what_goes_back() {
    let whole = |content: Value| {
        json!({"stop_reason": "tool_use", "content": content, "usage": usage()}).to_string()
    };
    let empty_text = provider(Scripted::answering(whole(json!([
        thought("x"),
        said(""),
        call("toolu_a", "ls", &json!({})),
    ]))));
    empty_text.next_action(&opening(), &[tool("ls")]).unwrap();
    assert_eq!(
        empty_text
            .said()
            .get(&history_key(&opening()))
            .map(|said| said.content.clone()),
        Some(vec![thought("x"), call("toolu_a", "ls", &json!({}))])
    );
    let bad = [
        json!([call("toolu a", "ls", &json!({}))]),
        json!([
            call("toolu_a", "ls", &json!({})),
            call("toolu_a", "cat", &json!({}))
        ]),
        json!([{"type": "thinking", "thinking": "x"}, call("toolu_a", "ls", &json!({}))]),
        json!([{"type": "thinking", "thinking": "x", "signature": ""}, said("Hi.")]),
        json!([{"type": "redacted_thinking"}, said("Hi.")]),
    ];
    for content in bad {
        let asking = provider(Scripted::answering(whole(content.clone())));
        assert!(
            matches!(
                asking.next_action(&opening(), &[tool("ls"), tool("cat")]),
                Err(LoopError::ModelFailed(_))
            ),
            "{content}"
        );
    }
    let redacted = provider(Scripted::answering(whole(json!([
        {"type": "redacted_thinking", "data": "opaque"},
        said("Hi."),
    ]))));
    assert!(text_of(redacted.next_action(&opening(), &[])).is_some());
}

/// A request marks at most the four places the API caches through: here
/// the tools, the system prompt and the conversation.
#[test]
fn a_request_marks_three_cache_breakpoints() {
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    asking
        .next_action(&opening(), &[tool("ls"), tool("cat")])
        .unwrap();
    assert_eq!(
        asking
            .transport
            .last()
            .to_string()
            .matches("cache_control")
            .count(),
        3
    );
}

/// What a chat's run is sent: two exchanges, what schedules said, the runs'
/// records, the time and `request`.
fn chatting(said_by_schedules: &str, now: &str, request: &str) -> Vec<Message> {
    vec![
        Message::System(String::from("You are Hatchling.")),
        Message::User(String::from("What's in the folder?")),
        Message::Assistant(String::from("Two files.")),
        Message::User(String::from("Which?")),
        Message::Assistant(String::from("A list and a letter.")),
        Message::Assistant(String::from(said_by_schedules)),
        Message::Assistant(String::from("The record.")),
        Message::Note(String::from(now)),
        Message::User(String::from(request)),
    ]
}

/// The text of each block of `body`'s conversation that's marked.
fn marked(body: &Value) -> Vec<String> {
    let turns = body.get("messages").and_then(Value::as_array).unwrap();
    turns
        .iter()
        .filter_map(|turn| turn.get("content").and_then(Value::as_array))
        .flatten()
        .filter(|block| block.get("cache_control").is_some())
        .map(|block| {
            let text = block.get("text").and_then(Value::as_str);
            String::from(text.unwrap_or_default())
        })
        .collect()
}

/// The last whole exchange is marked, so a chat's next message reads all
/// before it from the cache (#1594): what comes after differs in each. The
/// mark stays there through the run's calls, and makes the fourth, the most
/// the API takes.
#[test]
fn a_chats_earlier_exchanges_are_marked_for_its_next_message() {
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    let sent = |history: &[Message]| {
        asking.next_action(history, &[tool("ls")]).unwrap();
        asking.transport.last()
    };
    let first = chatting("It's raining.", "It's 06:31.", "Read the letter.");
    let body = sent(&first);
    assert_eq!(marked(&body), ["A list and a letter."]);
    assert_eq!(body.to_string().matches("cache_control").count(), 4);
    let mut later = first;
    later.push(Message::ToolUse {
        calls: vec![ToolCall {
            name: String::from("ls"),
            arguments: json!({}),
        }],
        results: vec![ToolOutput::Ok(json!("letter.txt"))],
    });
    assert_eq!(marked(&sent(&later)), ["A list and a letter."]);
    // Nor does an answer that was held move it, or what the owner adds.
    later.extend([
        Message::Assistant(String::from("Maybe.")),
        Message::Note(String::from("Check it.")),
        Message::User(String::from("And the list.")),
        Message::Assistant(String::from("Hm.")),
        Message::Note(String::from("Check that too.")),
    ]);
    assert_eq!(marked(&sent(&later)), ["A list and a letter."]);
    // The next message carries this exchange as well, and marks that. Up to
    // where this one's mark was, it's the same to the byte.
    let mut next = chatting("It's dry.", "It's 07:45.", "And the list?");
    next.splice(
        5..5,
        [
            Message::User(String::from("Read the letter.")),
            Message::Assistant(String::from("Dear Sam.")),
        ],
    );
    let next = sent(&next);
    assert_eq!(marked(&next), ["Dear Sam."]);
    let upto = |body: &Value| {
        let whole: Vec<String> = ["tools", "system", "messages"]
            .iter()
            .map(|part| body.get(part).map(Value::to_string).unwrap())
            .collect();
        // The marks aside, which aren't of what's said.
        let whole = whole
            .concat()
            .replace(r#""cache_control":{"type":"ephemeral"},"#, "");
        let end = whole.find("A list and a letter.\"").unwrap();
        whole.get(..end).map(String::from).unwrap()
    };
    assert_eq!(upto(&body), upto(&next));
    // An answer with no word in it can't be marked.
    let mut blank = chatting("It's dry.", "It's 07:45.", "And the list?");
    *blank.get_mut(4).unwrap() = Message::Assistant(String::from(" "));
    assert!(marked(&sent(&blank)).is_empty());
    // With no exchange there's nothing to mark.
    assert!(marked(&sent(&opening())).is_empty());
}

/// As the loop itself opens a chat's run: the mark is on the last exchange,
/// whatever the chat carries besides.
#[test]
fn a_chats_run_is_sent_with_its_last_exchange_marked() {
    let registry = hatchling_loop::tool::ToolRegistry::new();
    let sent = |before: &[(&str, &str)]| {
        let asking = provider(Scripted::answering(stream(
            &[said("Hi.")],
            "end_turn",
            &usage(),
        )));
        let turns = before
            .iter()
            .map(|(user, agent)| (String::from(*user), String::from(*agent)))
            .collect();
        hatchling_loop::Loop::new(&registry, hatchling_prompt::PromptKind::Chat)
            .with_now(Some("Thursday 26 November 2026, 06:31"))
            .with_earlier(Some(String::from("Earlier: call me Sam.")))
            .with_prior_turns(turns)
            .with_schedules_said(Some("[\"It's raining.\"]"))
            .with_records(Some("[\"The record.\"]"))
            .run(&asking, String::from("And now?"))
            .unwrap();
        marked(&asking.transport.last())
    };
    assert_eq!(sent(&[("One?", "1."), ("Two?", "2.")]), ["2."]);
}

/// The system prompt is marked, and anything told after it isn't.
#[test]
fn only_the_first_of_the_system_prompt_is_marked() {
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    let mut history = opening();
    history.insert(1, Message::System(String::from("More.")));
    asking.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(
        asking.transport.last().get("system"),
        Some(&json!([
            {"type": "text", "text": "You are Hatchling.", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "More."},
        ]))
    );
}

/// Two runs that differ only in when they started send the same tools,
/// system prompt and earlier turns: the time is in the last message alone,
/// ahead of the request (#814).
#[test]
fn when_a_run_started_is_kept_out_of_what_comes_before_it() {
    let sent = |now: &str| {
        let asking = provider(Scripted::answering(stream(
            &[said("Hi.")],
            "end_turn",
            &usage(),
        )));
        let mut history = opening();
        history.push(Message::Assistant(String::from("Two files.")));
        history.push(Message::Note(String::from(now)));
        history.push(Message::User(String::from("Which?")));
        asking.next_action(&history, &[tool("ls")]).unwrap();
        let mut body = asking.transport.last();
        let last = body
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .and_then(Vec::pop);
        (last.unwrap_or_default().to_string(), body)
    };
    let (early, late) = (sent("06:31"), sent("07:45"));
    assert_eq!(early.1, late.1);
    assert!(early.1.to_string().contains("Two files."), "{}", early.1);
    let place = |text: &str| early.0.find(text);
    assert!(place("06:31").is_some() && place("06:31") < place("Which?"));
    assert_eq!(early.0.replace("06:31", "07:45"), late.0);
}

/// A conversation whose first turn is the agent's, as a chat's is that
/// carries on a run that stopped, opens with a line saying what follows.
/// The rest is as it was: the system prompt, the tools and the conversation
/// are marked for the cache, and nothing else.
#[test]
fn a_conversation_that_opens_with_the_agents_turn_is_opened_by_a_line() {
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &usage(),
    )));
    let history = [
        Message::System(String::from("You are Hatchling.")),
        Message::Assistant(String::from("The record.")),
        Message::Note(String::from("It's 06:31.")),
        Message::User(String::from("Go on.")),
    ];
    asking.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(
        asking.transport.last(),
        json!({
            "model": "claude-test",
            "max_tokens": MESSAGES_MAX_TOKENS,
            "system": [{"type": "text", "text": "You are Hatchling.",
                        "cache_control": {"type": "ephemeral"}}],
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "[Earlier in this conversation]"},
                ]},
                {"role": "assistant", "content": [{"type": "text", "text": "The record."}]},
                {"role": "user", "content": [
                    {"type": "text", "text": "It's 06:31."},
                    {"type": "text", "text": "Go on."},
                ]},
            ],
            "tools": [{"name": "ls", "description": "The ls tool.",
                       "input_schema": {"type": "object", "properties": {}},
                       "cache_control": {"type": "ephemeral"}}],
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "high"},
            "cache_control": {"type": "ephemeral"},
            "service_tier": "standard_only",
            "stream": true,
        })
    );
}

/// The line is there on each call of the run, so the model's own turn still
/// goes back as it came. One the person opened has none.
#[test]
fn the_opening_line_stays_through_a_run_and_only_where_its_needed() {
    let opens = |history: Vec<Message>| {
        let asking = provider(Scripted::new([
            Ok(stream(
                &[thought("Look."), call("toolu_a", "ls", &json!({}))],
                "tool_use",
                &usage(),
            )),
            Ok(stream(&[said("Done.")], "end_turn", &usage())),
        ]));
        let mut history = history;
        let calls = calls_of(asking.next_action(&history, &[tool("ls")]));
        history.push(Message::ToolUse {
            calls,
            results: vec![ToolOutput::Ok(json!([]))],
        });
        asking.next_action(&history, &[tool("ls")]).unwrap();
        let bodies: Vec<String> = asking
            .transport
            .seen()
            .iter()
            .map(|request| request.body.to_string())
            .collect();
        let lines: Vec<usize> = bodies
            .iter()
            .map(|body| body.matches("[Earlier in this conversation]").count())
            .collect();
        (lines, asking.transport.last())
    };
    let mut carried = opening();
    carried.insert(1, Message::Assistant(String::from("The record.")));
    let (lines, last) = opens(carried);
    assert_eq!(lines, [1, 1]);
    assert_eq!(
        last.pointer("/messages/3/content"),
        Some(&json!([
            {"type": "thinking", "thinking": "Look.", "signature": "sig-Look."},
            {"type": "tool_use", "id": "toolu_a", "name": "ls", "input": {}},
        ]))
    );
    assert_eq!(opens(opening()).0, [0, 0]);
}

/// The probe doesn't ask a model that declined again.
#[test]
fn the_probe_takes_a_decline_as_final() {
    let declines = provider(Scripted::answering(stream(&[], "refusal", &usage())));
    assert!(matches!(
        declines.verify_capabilities(),
        Err(Error::Declined)
    ));
    assert_eq!(declines.transport.seen().len(), 1);
}

/// Two tool-call turns it didn't answer get ids of their own, each turn's
/// apart.
#[test]
fn each_unanswered_tool_turn_has_ids_of_its_own() {
    let ls = || ToolCall {
        name: String::from("ls"),
        arguments: json!({}),
    };
    let mut history = opening();
    for _ in 0..2 {
        history.push(Message::ToolUse {
            calls: vec![ls()],
            results: vec![ToolOutput::Ok(json!([]))],
        });
    }
    let asking = provider(Scripted::answering(stream(
        &[said("Done.")],
        "end_turn",
        &usage(),
    )));
    asking.next_action(&history, &[tool("ls")]).unwrap();
    let body = asking.transport.last();
    assert_eq!(
        body.pointer("/messages/1/content/0/id"),
        Some(&json!("call-0-0"))
    );
    assert_eq!(
        body.pointer("/messages/3/content/0/id"),
        Some(&json!("call-1-0"))
    );
    assert_eq!(
        body.pointer("/messages/4/content/0/tool_use_id"),
        Some(&json!("call-1-0"))
    );
}

/// A turn it answered goes back only in place of the turn the loop
/// recorded for it: after the same history, other calls go as recorded.
#[test]
fn a_kept_turn_goes_back_only_for_the_calls_it_made() {
    let asking = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[said("Done.")], "end_turn", &usage())),
    ]));
    let mut history = opening();
    calls_of(asking.next_action(&history, &[tool("ls"), tool("cat")]));
    history.push(Message::ToolUse {
        calls: vec![ToolCall {
            name: String::from("cat"),
            arguments: json!({}),
        }],
        results: vec![ToolOutput::Ok(json!("ok"))],
    });
    asking
        .next_action(&history, &[tool("ls"), tool("cat")])
        .unwrap();
    assert_eq!(
        asking.transport.last().pointer("/messages/1"),
        Some(&json!({"role": "assistant", "content": [
            {"type": "tool_use", "id": "call-0-0", "name": "cat", "input": {}},
        ]}))
    );
}

/// A request is measured as the server counts: before it has said, a
/// token for each three bytes; after, its count and a token for each
/// three bytes added since.
#[test]
fn a_request_is_measured_by_the_servers_count() {
    let asking = provider(Scripted::answering(stream(
        &[said("Hi.")],
        "end_turn",
        &json!({"input_tokens": 1000, "output_tokens": 1}),
    )));
    assert_eq!(asking.tokens_in(300), 100);
    assert_eq!(asking.tokens_in(301), 100);
    asking.next_action(&opening(), &[]).unwrap();
    let sent = asking
        .transport
        .seen()
        .first()
        .map(|request| request.body.to_string().len())
        .unwrap_or_default();
    assert_eq!(asking.tokens_in(sent), 1000);
    assert_eq!(asking.tokens_in(sent + 30), 1010);
}

/// Within its budget, a request is afforded; without one, always.
#[test]
fn a_request_within_the_budget_is_afforded() {
    let unbounded = provider(Scripted::new([]));
    assert!(unbounded.affords(&opening(), &[]));
    let bounded = MessagesProvider::new(config(None), Scripted::new([]))
        .unwrap()
        .with_token_budget(10_000);
    assert!(bounded.affords(&opening(), &[]));
    let tight = MessagesProvider::new(config(None), Scripted::new([]))
        .unwrap()
        .with_token_budget(1);
    assert!(!tight.affords(&opening(), &[]));
}

/// Each reply counts toward the budget as the broker counts it (#1583), sent
/// whole or as a stream, and its window is still kept by all it read.
#[test]
fn a_cached_token_counts_as_the_broker_counts_it() {
    for (case, share, usage, counts) in crate::provider::counted_cases("messages") {
        let whole = json!({"type": "message", "role": "assistant", "stop_reason": "end_turn",
                           "content": [said("Hi.")], "usage": usage});
        for reply in [
            whole.to_string(),
            stream(&[said("Hi.")], "end_turn", &usage),
        ] {
            let asked = |share| {
                let asking =
                    MessagesProvider::new(config(None), Scripted::answering(reply.clone()))
                        .unwrap()
                        .with_cached_share(share);
                asking.next_action(&opening(), &[]).unwrap();
                let seen = (*asking.seen()).map(|seen| seen.prompt_tokens);
                (asking.spent(), seen)
            };
            let (spent, seen) = asked(share);
            assert_eq!(spent, counts, "{case}");
            let read = InputTokens::read(&usage).map(|read| read.all);
            let in_full = asked(CachedShare::FULL);
            assert_eq!(Some(in_full.0), read, "{case}");
            assert_eq!(seen, in_full.1, "{case}");
        }
    }
}

/// A run reading mostly from the cache goes on past its budget in tokens sent,
/// and the next request is still measured in full.
#[test]
fn a_mostly_cached_run_goes_on_past_its_budget_in_tokens() {
    let usage = json!({"input_tokens": 100, "cache_read_input_tokens": 900, "output_tokens": 1});
    let asked = |budget: u64| {
        let asking = MessagesProvider::new(
            config(None),
            Scripted::answering(stream(&[said("Hi.")], "end_turn", &usage)),
        )
        .unwrap()
        .with_token_budget(budget)
        .with_cached_share(10.try_into().unwrap());
        asking.next_action(&opening(), &[]).unwrap();
        asking.affords(&opening(), &[])
    };
    // 190 spent of it, and 1,000 for the next.
    assert!(asked(1_190));
    assert!(!asked(1_189));
}
