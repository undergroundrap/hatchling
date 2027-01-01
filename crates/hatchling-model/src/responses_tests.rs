use std::collections::VecDeque;
use std::fmt::Write as _;

use hatchling_loop::tool::ToolOutput;

use hatchling_core::InputTokens;

use super::*;
use crate::transport::TransportError;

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
        endpoint: String::from("https://api.openai.com/v1"),
        model: String::from("gpt-test"),
        bearer: Some(String::from("surrogate-token")),
        context_window: window,
    }
}

fn provider(transport: Scripted) -> ResponsesProvider<Scripted> {
    ResponsesProvider::new(config(None), transport).unwrap()
}

/// A provider for the server at `endpoint`.
fn provider_at(endpoint: &str, transport: Scripted) -> ResponsesProvider<Scripted> {
    let config = ProviderConfig {
        endpoint: String::from(endpoint),
        ..config(None)
    };
    ResponsesProvider::new(config, transport).unwrap()
}

/// The system prompt `text` as `OpenAI` is sent it.
fn developer(text: &str) -> Value {
    json!({"role": "developer", "content": text})
}

/// The item `item` as it's added, before its parts are streamed in.
fn opened(item: &Value) -> Value {
    let mut opened = item.clone();
    if let Value::Object(fields) = &mut opened {
        match kind(item) {
            "message" => {
                fields.insert(String::from("content"), json!([]));
            }
            "function_call" => {
                fields.insert(String::from("arguments"), json!(""));
            }
            _ => {}
        }
        fields.insert(String::from("status"), json!("in_progress"));
    }
    opened
}

/// The deltas that stream `item`'s text and arguments in, at `index`.
fn deltas_of(item: &Value, index: usize) -> Vec<Value> {
    let id = item.get("id").cloned().unwrap_or_default();
    match kind(item) {
        "message" => item
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, part)| kind(part) == "output_text")
            .map(|(part, text)| {
                json!({"type": "response.output_text.delta", "output_index": index,
                       "item_id": id, "content_index": part, "delta": text.get("text")})
            })
            .collect(),
        "function_call" => vec![json!({
            "type": "response.function_call_arguments.delta", "output_index": index,
            "item_id": id, "delta": item.get("arguments"),
        })],
        _ => Vec::new(),
    }
}

/// A Responses stream of `items`, each sent as the API sends it, ending
/// as `status` (with `incomplete` for why, when it's incomplete), its
/// usage `usage`.
fn stream_as(items: &[Value], status: &str, incomplete: Option<&str>, usage: &Value) -> String {
    let response = |status: &str| {
        json!({"id": "resp_1", "object": "response", "model": "gpt-test", "status": status,
               "output": [], "incomplete_details": null, "usage": null})
    };
    let mut events = vec![json!({"type": "response.created", "response": response("in_progress")})];
    for (index, item) in items.iter().enumerate() {
        events.push(
            json!({"type": "response.output_item.added", "output_index": index,
                           "item": opened(item)}),
        );
        events.extend(deltas_of(item, index));
        events.push(
            json!({"type": "response.output_item.done", "output_index": index,
                           "item": item}),
        );
    }
    let mut end = response(status);
    if let Value::Object(fields) = &mut end {
        fields.insert(String::from("usage"), usage.clone());
        if let Some(reason) = incomplete {
            fields.insert(
                String::from("incomplete_details"),
                json!({"reason": reason}),
            );
        }
    }
    let kind = if status == "incomplete" {
        "response.incomplete"
    } else {
        "response.completed"
    };
    events.push(json!({"type": kind, "response": end}));
    events.iter().fold(String::new(), |mut sent, event| {
        let name = event.get("type").and_then(Value::as_str).unwrap_or("");
        let _ = write!(sent, "event: {name}\ndata: {event}\n\n");
        sent
    })
}

/// A finished Responses stream of `items`.
fn stream(items: &[Value]) -> String {
    stream_as(items, "completed", None, &usage())
}

/// The calls `action` made; none when it made none.
fn calls_of(action: Result<ModelAction, LoopError>) -> Vec<ToolCall> {
    match action {
        Ok(ModelAction::ToolCalls(calls)) => calls,
        _ => Vec::new(),
    }
}

/// The answer `action` gave, if it gave one.
fn answer_of(action: Result<ModelAction, LoopError>) -> Option<String> {
    match action {
        Ok(ModelAction::Text(text)) => Some(text),
        _ => None,
    }
}

fn usage() -> Value {
    json!({"input_tokens": 10, "input_tokens_details": {"cached_tokens": 0},
           "output_tokens": 5, "total_tokens": 15})
}

fn reasoned(sealed: &str) -> Value {
    json!({"type": "reasoning", "id": format!("rs_{sealed}"), "summary": [],
           "encrypted_content": format!("gAAAA-{sealed}")})
}

fn message(text: &str) -> Value {
    json!({"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
           "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

fn call(id: &str, name: &str, arguments: &Value) -> Value {
    json!({"type": "function_call", "id": format!("fc_{id}"), "call_id": id, "name": name,
           "arguments": arguments.to_string(), "status": "completed"})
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

/// The output of a tool call the loop recorded, as it goes back.
fn output_of(id: &str, tool: &str, ok: bool, output: &Value) -> Value {
    json!({"type": "function_call_output", "call_id": id,
           "output": hatchling_prompt::wrap_tool_result(tool, ok, output)})
}

/// Another server that speaks the Responses API, `OpenRouter`'s or one on
/// another port, isn't asked for a tier: it may not take the field.
#[test]
fn another_responses_server_is_asked_for_no_tier() {
    for endpoint in [
        "https://openrouter.ai/api/v1",
        "https://api.openai.com:8443/v1",
    ] {
        let other = provider_at(endpoint, Scripted::answering(stream(&[message("Hi.")])));
        other.next_action(&opening(), &[tool("ls")]).unwrap();
        assert_eq!(
            other.transport.last().get("service_tier"),
            None,
            "{endpoint}"
        );
    }
}

/// A request goes to the Responses path with the surrogate as a bearer
/// token, and asks for nothing to be kept on `OpenAI`'s side: `store:
/// false`, the whole conversation in its input, and no key that names
/// kept state. It asks for a stream, the default effort, sealed reasoning
/// and a bound, the standard tier, and forces no tool.
#[test]
fn a_request_is_shaped_as_the_responses_api_takes_it() {
    let asking = provider(Scripted::answering(stream(&[message("Hi.")])));
    asking
        .next_action(&opening(), &[tool("ls"), tool("cat")])
        .unwrap();
    let seen = asking.transport.seen();
    assert_eq!(seen.len(), 1);
    let Some(request) = seen.first() else {
        return;
    };
    assert_eq!(request.destination, "api.openai.com:443");
    assert_eq!(request.path, "/v1/responses");
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        header("authorization").as_deref(),
        Some("Bearer surrogate-token")
    );
    assert_eq!(header("anthropic-version"), None);
    let schema = json!({"type": "object", "properties": {}});
    assert_eq!(
        request.body,
        json!({
            "model": "gpt-test",
            "input": [
                {"role": "developer", "content": "You are Hatchling."},
                {"role": "user", "content": "What's in the folder?"},
            ],
            "tools": [
                {"type": "function", "name": "ls", "description": "The ls tool.",
                 "parameters": schema, "strict": false},
                {"type": "function", "name": "cat", "description": "The cat tool.",
                 "parameters": schema, "strict": false},
            ],
            "reasoning": {"effort": "high"},
            "include": ["reasoning.encrypted_content"],
            "max_output_tokens": RESPONSES_MAX_OUTPUT_TOKENS,
            "service_tier": "default",
            "store": false,
            "stream": true,
        })
    );
}

/// The operator's thinking setting, as the API spells its effort: `none`
/// with thinking off.
#[test]
fn the_effort_is_the_operators() {
    let cases = [
        (ModelReasoning::ProviderDefault, "high"),
        (ModelReasoning::Disabled, "none"),
        (ModelReasoning::Minimal, "low"),
        (ModelReasoning::Low, "low"),
        (ModelReasoning::Medium, "medium"),
        (ModelReasoning::High, "high"),
        (ModelReasoning::Xhigh, "xhigh"),
        (ModelReasoning::Max, "max"),
    ];
    for (reasoning, expected) in cases {
        let asking =
            provider(Scripted::answering(stream(&[message("Hi.")]))).with_reasoning(reasoning);
        asking.next_action(&opening(), &[]).unwrap();
        assert_eq!(
            asking.transport.last().get("reasoning"),
            Some(&json!({"effort": expected})),
            "{reasoning:?}"
        );
    }
}

/// Parallel tool calls come back as one action; the turn goes back as it
/// came, its sealed reasoning unchanged, each call's output right after
/// the calls, by the reply's call ids, in the untrusted-data envelope.
#[test]
fn a_tool_call_turn_goes_back_as_it_came_with_its_outputs_by_id() {
    let first = [
        reasoned("list"),
        message("Looking."),
        call("call_a", "ls", &json!({"path": "."})),
        call("call_b", "cat", &json!({"path": "x"})),
    ];
    let asking = provider(Scripted::new([
        Ok(stream(&first)),
        Ok(stream(&[reasoned("done"), message("Two files.")])),
    ]));
    let mut history = opening();
    let tools = [tool("ls"), tool("cat")];
    let calls = calls_of(asking.next_action(&history, &tools));
    assert_eq!(
        calls
            .iter()
            .map(|call| (call.name.as_str(), call.arguments.clone()))
            .collect::<Vec<_>>(),
        [("ls", json!({"path": "."})), ("cat", json!({"path": "x"}))]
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
        answer_of(asking.next_action(&history, &tools)).as_deref(),
        Some("Two files.")
    );
    let mut expected = vec![
        developer("You are Hatchling."),
        json!({"role": "user", "content": "What's in the folder?"}),
    ];
    expected.extend(first);
    expected.push(output_of("call_a", "ls", true, &json!(["x", "y"])));
    expected.push(output_of("call_b", "cat", false, &json!("no such file")));
    expected.push(json!({"role": "user", "content": "Keep going."}));
    assert_eq!(asking.transport.last().get("input"), Some(&json!(expected)));
}

/// An answer the loop kept, then held, goes back with its reasoning.
#[test]
fn an_answer_goes_back_as_it_came() {
    let asking = provider(Scripted::new([
        Ok(stream(&[reasoned("hmm"), message("Maybe.")])),
        Ok(stream(&[message("Yes.")])),
    ]));
    let mut history = opening();
    let answer = answer_of(asking.next_action(&history, &[]));
    assert_eq!(answer.as_deref(), Some("Maybe."));
    history.push(Message::Assistant(answer.unwrap_or_default()));
    history.push(Message::Note(String::from("Check it first.")));
    asking.next_action(&history, &[]).unwrap();
    let input = asking.transport.last().get("input").cloned();
    assert_eq!(
        input,
        Some(json!([
            developer("You are Hatchling."),
            {"role": "user", "content": "What's in the folder?"},
            reasoned("hmm"),
            message("Maybe."),
            {"role": "user", "content": "Check it first."},
        ]))
    );
}

/// A history this provider didn't answer goes as the loop recorded it:
/// tool calls by call ids of its own, outputs by the same, text as text,
/// and an empty turn not at all. So does a turn kept for other calls than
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
                arguments: json!({"path": "."}),
            }],
            results: vec![ToolOutput::Ok(json!([]))],
        },
    ];
    let asking = provider(Scripted::answering(stream(&[message("Done.")])));
    // A turn kept after this history, for a call the history doesn't have.
    asking.said().insert(
        history_key(history.get(..5).unwrap_or_default()),
        Said {
            made: String::from("calls:cat({})"),
            content: vec![reasoned("x"), call("call_z", "cat", &json!({}))],
        },
    );
    asking.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(
        asking.transport.last().get("input"),
        Some(&json!([
            developer("S"),
            {"role": "user", "content": "Earlier."},
            {"role": "assistant", "content": "Earlier answer."},
            {"role": "user", "content": "Now."},
            {"type": "function_call", "call_id": "call_0_0", "name": "ls",
             "arguments": "{\"path\":\".\"}"},
            output_of("call_0_0", "ls", true, &json!([])),
        ]))
    );
}

/// A system message after the conversation began isn't moved to the top:
/// the request fails closed.
#[test]
fn a_late_system_message_fails_closed() {
    let mut history = opening();
    history.push(Message::System(String::from("Late.")));
    let asking = provider(Scripted::answering(stream(&[message("Hi.")])));
    assert!(matches!(
        asking.next_action(&history, &[]),
        Err(LoopError::ModelFailed(_))
    ));
    assert!(asking.transport.seen().is_empty());
}

/// A model that declines, in a refusal or by its content filter, is said
/// as that, in plain words, and not asked again.
#[test]
fn a_refusal_is_said_as_one() {
    let refusal = json!({"type": "message", "id": "msg_1", "role": "assistant",
                         "status": "completed",
                         "content": [{"type": "refusal", "refusal": "I can't help with that."}]});
    let filtered = stream_as(
        &[message("Par")],
        "incomplete",
        Some("content_filter"),
        &usage(),
    );
    for reply in [stream(&[refusal]), filtered] {
        let asking = provider(Scripted::answering(reply));
        let reason = match asking.next_action(&opening(), &[]) {
            Err(LoopError::ModelDeclined(reason)) => reason,
            _ => String::new(),
        };
        assert!(reason.contains("declined to answer"), "{reason}");
        assert_eq!(asking.transport.seen().len(), 1);
    }
}

/// At its output bound: a reply that said something is cut off, and one
/// that only reasoned is asked again, until the tries run out. One that
/// says nothing is silent; one that says it failed fails closed.
#[test]
fn a_reply_at_its_bound_isnt_an_answer() {
    let bound =
        |items: &[Value]| stream_as(items, "incomplete", Some("max_output_tokens"), &usage());
    for said_something in [
        bound(&[message("Half")]),
        bound(&[reasoned("x"), message("Half")]),
        bound(&[reasoned("x"), call("call_a", "ls", &json!({}))]),
    ] {
        let cut = provider(Scripted::answering(said_something));
        assert!(matches!(
            cut.next_action(&opening(), &[tool("ls")]),
            Err(LoopError::ModelCutOff(_))
        ));
        assert_eq!(cut.transport.seen().len(), 1);
    }
    let only_reasoned = provider(Scripted::answering(bound(&[reasoned("x")])));
    assert!(matches!(
        only_reasoned.next_action(&opening(), &[]),
        Err(LoopError::ModelThoughtOnly(_))
    ));
    assert_eq!(only_reasoned.transport.seen().len(), ATTEMPTS);
    let reasoned_then_said = provider(Scripted::new([
        Ok(bound(&[reasoned("x")])),
        Ok(stream(&[message("Done.")])),
    ]));
    assert_eq!(
        answer_of(reasoned_then_said.next_action(&opening(), &[])).as_deref(),
        Some("Done.")
    );
    let reasoned_only = provider(Scripted::answering(stream(&[reasoned("x")])));
    assert!(matches!(
        reasoned_only.next_action(&opening(), &[]),
        Err(LoopError::ModelThoughtOnly(_))
    ));
    let silent = provider(Scripted::answering(stream(&[])));
    assert!(matches!(
        silent.next_action(&opening(), &[]),
        Err(LoopError::ModelSilent(_))
    ));
    assert_eq!(silent.transport.seen().len(), ATTEMPTS);
    for status in ["failed", "cancelled"] {
        let whole = json!({"status": status, "output": [message("x")], "usage": usage()});
        let asking = provider(Scripted::answering(whole.to_string()));
        assert!(
            matches!(
                asking.next_action(&opening(), &[]),
                Err(LoopError::ModelFailed(_))
            ),
            "{status}"
        );
    }
}

/// A server that failed (at once, or mid-stream) is asked again; one that
/// refused the request, or the key, isn't, and is said as that.
#[test]
fn a_failed_server_is_asked_again_and_a_refusal_isnt() {
    let failing = |code: &str| {
        format!(
            "event: error\ndata: {}\n\n",
            json!({"type": "error", "code": code, "message": "no", "param": null})
        )
    };
    let recovered = provider(Scripted::new([
        Err(500),
        Ok(failing("server_error")),
        Ok(stream(&[message("Hi.")])),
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
    let refused_mid_stream = provider(Scripted::answering(failing("invalid_prompt")));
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
        "event: error\ndata: {\"type\":\"error\",\"code\":\"rate_limit_exceeded\",\"message\":\"busy\"}\n\n",
    );
    let served = provider(Scripted::new([
        Err(429),
        Ok(busy),
        Ok(stream(&[message("Hi.")])),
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

/// A reply sent whole, not streamed, is read too, each field it gives as
/// null left out of what goes back, at any depth.
#[test]
fn a_whole_reply_is_read_too() {
    let mut with_nulls = call("call_a", "ls", &json!({}));
    if let Value::Object(fields) = &mut with_nulls {
        fields.insert(String::from("namespace"), Value::Null);
    }
    let mut said_with_nulls = message("Looking.");
    if let Some(Value::Object(part)) = said_with_nulls.pointer_mut("/content/0") {
        part.insert(String::from("logprobs"), Value::Null);
    }
    let whole = json!({"status": "completed",
                       "output": [reasoned("x"), said_with_nulls, with_nulls],
                       "usage": usage(), "error": null});
    let asking = provider(Scripted::answering(whole.to_string()));
    assert!(matches!(
        asking.next_action(&opening(), &[tool("ls")]),
        Ok(ModelAction::ToolCalls(calls)) if calls.len() == 1
    ));
    let kept = asking
        .said()
        .get(&history_key(&opening()))
        .map(|said| said.content.clone());
    assert_eq!(
        kept,
        Some(vec![
            reasoned("x"),
            message("Looking."),
            call("call_a", "ls", &json!({}))
        ])
    );
}

/// A whole reply is read for how it ended before its items are: one cut
/// off mid-call is cut off, one its filter stopped is declined beside
/// anything, a refusal is a decline beside anything, and reasoning cut
/// before its seal is reasoning only.
#[test]
fn a_whole_reply_is_read_for_how_it_ended_first() {
    let whole = |status: &str, why: Option<&str>, output: Value| {
        json!({"status": status, "output": output, "usage": usage(),
               "incomplete_details": why.map(|why| json!({"reason": why}))})
        .to_string()
    };
    let unknown = json!({"type": "web_search_call", "id": "ws_1"});
    let cut_call = json!({"type": "function_call", "id": "fc_a", "call_id": "call_a",
                          "name": "ls", "arguments": "{\"pa", "status": "in_progress"});
    let refusal = json!({"type": "message", "id": "msg_1", "role": "assistant",
                         "content": [{"type": "refusal", "refusal": "No."}]});
    let bound = Some("max_output_tokens");
    let cut = provider(Scripted::answering(whole(
        "incomplete",
        bound,
        json!([reasoned("x"), cut_call]),
    )));
    assert!(matches!(
        cut.next_action(&opening(), &[tool("ls")]),
        Err(LoopError::ModelCutOff(_))
    ));
    for reply in [
        whole(
            "incomplete",
            Some("content_filter"),
            json!([unknown, cut_call]),
        ),
        whole("completed", None, json!([unknown, refusal])),
        whole("incomplete", bound, json!([refusal])),
    ] {
        let asking = provider(Scripted::answering(reply.clone()));
        assert!(
            matches!(
                asking.next_action(&opening(), &[tool("ls")]),
                Err(LoopError::ModelDeclined(_))
            ),
            "{reply}"
        );
        assert_eq!(asking.transport.seen().len(), 1);
    }
    let unsealed = json!({"type": "reasoning", "id": "rs_1", "summary": []});
    let thought = provider(Scripted::answering(whole(
        "incomplete",
        bound,
        json!([unsealed]),
    )));
    assert!(matches!(
        thought.next_action(&opening(), &[]),
        Err(LoopError::ModelThoughtOnly(_))
    ));
}

/// `OpenRouter`'s own Responses stream, recorded (WO-066): no event names,
/// and its reasoning as text, not sealed. Its two calls are read, and the
/// turn goes back as the loop recorded it, by this provider's call ids,
/// without the reasoning. The second recording is `OpenRouter`'s answer to
/// that very request.
#[test]
fn openrouters_stream_is_read_and_its_unsealed_turn_goes_as_recorded() {
    const CALLS: &str = include_str!("fixtures/openrouter-responses-calls.sse");
    const ANSWER: &str = include_str!("fixtures/openrouter-responses-answer.sse");
    let asking = provider_at(
        "https://openrouter.ai/api/v1",
        Scripted::new([Ok(CALLS.to_owned()), Ok(ANSWER.to_owned())]),
    );
    let tools = [tool("read_file")];
    let mut history = opening();
    let calls = calls_of(asking.next_action(&history, &tools));
    assert_eq!(
        calls
            .iter()
            .map(|call| (call.name.as_str(), call.arguments.clone()))
            .collect::<Vec<_>>(),
        [
            ("read_file", json!({"path": "notes.txt"})),
            ("read_file", json!({"path": "todo.txt"}))
        ]
    );
    assert!(asking.said().is_empty(), "an unsealed turn isn't kept");
    let (notes, todo) = (json!("Buy milk on Tuesday."), json!("1. Fix the gate."));
    history.push(Message::ToolUse {
        calls,
        results: vec![ToolOutput::Ok(notes.clone()), ToolOutput::Ok(todo.clone())],
    });
    let answer = answer_of(asking.next_action(&history, &tools)).unwrap_or_default();
    assert!(
        answer.starts_with("I've read both files.") && answer.contains("Buy milk on Tuesday."),
        "{answer}"
    );
    let recorded = |id: &str, path: &str| {
        json!({"type": "function_call", "call_id": id, "name": "read_file",
               "arguments": json!({"path": path}).to_string()})
    };
    assert_eq!(
        asking.transport.last().get("input"),
        Some(&json!([
            {"role": "user", "content": "What's in the folder?"},
            recorded("call_0_0", "notes.txt"),
            recorded("call_0_1", "todo.txt"),
            output_of("call_0_0", "read_file", true, &notes),
            output_of("call_0_1", "read_file", true, &todo),
        ]))
    );
}

/// A turn with any reasoning that isn't sealed isn't kept, even beside
/// sealed reasoning; a turn whose reasoning is all sealed is.
#[test]
fn a_turn_with_any_unsealed_reasoning_isnt_kept() {
    for unsealed in [
        json!({"type": "reasoning", "id": "rs_u", "summary": []}),
        json!({"type": "reasoning", "id": "rs_u", "summary": [], "encrypted_content": ""}),
        json!({"type": "reasoning", "id": "rs_u", "summary": [], "encrypted_content": null}),
        json!({"type": "reasoning", "id": "rs_u", "summary": [],
               "content": [{"type": "reasoning_text", "text": "Hm."}]}),
    ] {
        let whole = json!({"status": "completed", "usage": usage(),
                           "output": [reasoned("x"), unsealed, call("call_a", "ls", &json!({}))]});
        let asking = provider(Scripted::answering(whole.to_string()));
        assert_eq!(
            calls_of(asking.next_action(&opening(), &[tool("ls")])).len(),
            1
        );
        assert!(asking.said().is_empty(), "{whole}");
    }
    let sealed = provider(Scripted::answering(stream(&[
        reasoned("x"),
        call("call_a", "ls", &json!({})),
    ])));
    sealed.next_action(&opening(), &[tool("ls")]).unwrap();
    assert_eq!(sealed.said().len(), 1);
}

/// The leading system messages are the instructions, joined by a blank
/// line, an empty one left out; without one, there are none. `OpenAI` is
/// sent the first, the system prompt, as the input's first message, where
/// its models cache it.
#[test]
fn the_leading_system_messages_are_the_instructions() {
    let history = [
        Message::System(String::from("A.")),
        Message::System(String::new()),
        Message::System(String::from("B.")),
        Message::User(String::from("Hi?")),
    ];
    let sent = |endpoint: &str, history: &[Message]| {
        let asking = provider_at(endpoint, Scripted::answering(stream(&[message("Hi.")])));
        asking.next_action(history, &[]).unwrap();
        let body = asking.transport.last();
        (
            body.get("instructions").cloned(),
            body.get("input").cloned(),
        )
    };
    let bare = history.get(3..).unwrap_or_default();
    let asked = json!({"role": "user", "content": "Hi?"});
    let alone = Some(json!([asked]));
    for endpoint in ["https://api.openai.com/v1", "https://eu.api.openai.com/v1"] {
        assert_eq!(
            sent(endpoint, &history),
            (Some(json!("B.")), Some(json!([developer("A."), asked]))),
            "{endpoint}"
        );
        assert_eq!(sent(endpoint, bare), (None, alone.clone()), "{endpoint}");
    }
    for endpoint in [
        "https://openrouter.ai/api/v1",
        "https://api.openai.com:8443/v1",
    ] {
        assert_eq!(
            sent(endpoint, &history),
            (Some(json!("A.\n\nB.")), alone.clone()),
            "{endpoint}"
        );
        assert_eq!(sent(endpoint, bare), (None, alone.clone()), "{endpoint}");
    }
}

/// Two runs that differ only in when they started send `OpenAI` the same
/// up to the time, just before the request, so the second reads all of that
/// from the cache (#814).
#[test]
fn when_a_run_started_is_kept_out_of_what_openai_caches() {
    let sent = |now: &str| {
        let asking = provider(Scripted::answering(stream(&[message("Hi.")])));
        let mut history = opening();
        history.push(Message::Assistant(String::from("Two files.")));
        history.push(Message::Note(String::from(now)));
        history.push(Message::User(String::from("Which?")));
        asking.next_action(&history, &[tool("ls")]).unwrap();
        let mut body = asking.transport.last();
        assert_eq!(body.get("instructions"), None);
        let input = body.get_mut("input").and_then(Value::as_array_mut);
        let at = input
            .as_ref()
            .map_or(0, |items| items.len().saturating_sub(2));
        let new: Vec<Value> = input.map(|items| items.split_off(at)).unwrap_or_default();
        (new, body)
    };
    let (early, late) = (sent("06:31"), sent("06:32"));
    assert_eq!(early.1, late.1);
    assert!(early.1.to_string().contains("Two files."), "{}", early.1);
    let told = |new: &[Value]| new.iter().map(Value::to_string).collect::<Vec<_>>();
    let (early, late) = (told(&early.0), told(&late.0));
    assert!(early.first().is_some_and(|note| note.contains("06:31")));
    assert!(early.get(1).is_some_and(|asked| asked.contains("Which?")));
    assert!(late.first().is_some_and(|note| note.contains("06:32")));
    assert_eq!(early.get(1), late.get(1));
}

/// Each call of a run on `OpenAI` starts with the whole of the call before
/// it, the system prompt first, so all of that is read from the cache.
#[test]
fn each_call_to_openai_starts_with_the_one_before_it() {
    let asking = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[message("Done.")])),
    ]));
    let history = after_tool_turn(&asking);
    asking
        .next_action(&history, &[tool("ls"), tool("cat")])
        .unwrap();
    let seen = asking.transport.seen();
    let field = |index: usize, name: &str| {
        seen.get(index)
            .and_then(|request| request.body.get(name))
            .cloned()
    };
    let input = |index| match field(index, "input") {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };
    let (first, second) = (input(0), input(1));
    assert_eq!(first.first(), Some(&developer("You are Hatchling.")));
    assert!(second.len() > first.len() && second.starts_with(&first));
    // What else goes ahead of the conversation is the same each call.
    for name in ["instructions", "tools", "reasoning", "model"] {
        assert_eq!(field(0, name), field(1, name), "{name}");
    }
}

/// A reply that isn't one, isn't finished, or whose items couldn't go back
/// as they came, fails as it's read: one that doesn't say it finished, a
/// call without a call id the API would take back, two with one id, a call
/// with no name or arguments that aren't JSON, and an item Hatchling never
/// asks for.
#[test]
fn a_reply_is_checked_for_what_goes_back() {
    let whole = |output: Value| {
        json!({"status": "completed", "output": output, "usage": usage()}).to_string()
    };
    let mut bad = vec![
        String::from("not json"),
        json!({"status": "completed"}).to_string(),
        json!({"output": [message("Hi.")]}).to_string(),
        json!({"status": null, "output": [message("Hi.")]}).to_string(),
        json!({"status": "in_progress", "output": [message("Hi.")]}).to_string(),
        json!({"status": "queued", "output": [message("Hi.")]}).to_string(),
        json!({"status": "Completed", "output": [message("Hi.")]}).to_string(),
    ];
    let calls = [
        json!([call("", "ls", &json!({}))]),
        json!([call("call a", "ls", &json!({}))]),
        json!([
            call("call_a", "ls", &json!({})),
            call("call_a", "cat", &json!({}))
        ]),
        json!([call("call_a", "", &json!({}))]),
        json!([{"type": "function_call", "call_id": "call_a", "name": "ls", "arguments": "{"}]),
        json!([{"type": "function_call", "call_id": "call_a", "name": "ls"}]),
        json!([{"type": "web_search_call", "id": "ws_1", "status": "completed"}, message("Hi.")]),
        json!([{"id": "x"}, message("Hi.")]),
    ];
    bad.extend(calls.into_iter().map(whole));
    for reply in bad {
        let asking = provider(Scripted::answering(reply.clone()));
        assert!(
            matches!(
                asking.next_action(&opening(), &[tool("ls"), tool("cat")]),
                Err(LoopError::ModelFailed(_))
            ),
            "{reply}"
        );
    }
}

/// The run's spend counts the input tokens its server reported, the
/// cached among them. Its budget and its window are kept by that count.
#[test]
fn the_budget_counts_the_servers_input_tokens() {
    let cached = json!({"input_tokens": 1150, "input_tokens_details": {"cached_tokens": 1024},
                        "output_tokens": 5});
    let asking = ResponsesProvider::new(
        config(Some(16_384)),
        Scripted::answering(stream_as(&[message("Hi.")], "completed", None, &cached)),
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
    assert_eq!(input_tokens(&json!({"usage": {"output_tokens": 1}})), None);
    let unbounded = provider(Scripted::new([]));
    assert!(unbounded.affords(&opening(), &[]));
    // With no window declared, up to what the broker forwards.
    assert!(unbounded.fits(&long, &[]));
    long.push(Message::User("x".repeat(1 << 20)));
    assert!(!unbounded.fits(&long, &[]));
}

/// A run that can't go on has room for its last call, which sends the run's
/// tools again (#1060).
#[test]
fn a_run_with_no_room_to_go_on_has_room_to_answer() {
    let asking = provider(Scripted::new([]));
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
    let asking = provider(Scripted::answering(stream(&[message("Hi.")]))).with_redactor(redactor);
    let mut history = opening();
    history.push(Message::User(String::from("the key is hunter2-secret")));
    asking.next_action(&history, &[]).unwrap();
    let sent = asking.transport.last().to_string();
    assert!(!sent.contains("hunter2-secret"), "{sent}");
}

/// The probe passes a model that calls the probe tool, without forcing
/// it, keeping nothing on `OpenAI`'s side; it refuses one that answers in
/// text or calls another tool, and takes a decline as final.
#[test]
fn the_probe_passes_only_a_model_that_calls_its_tool() {
    let calls = provider(Scripted::answering(stream(&[call(
        "call_p",
        PROBE_TOOL,
        &json!({"ready": true}),
    )])));
    assert!(calls.verify_capabilities().is_ok());
    let body = calls.transport.last();
    assert_eq!(body.get("tool_choice"), None);
    assert_eq!(body.get("store"), Some(&json!(false)));
    assert_eq!(body.get("service_tier"), Some(&json!("default")));
    assert_eq!(
        body.get("input"),
        Some(&json!([{"role": "user", "content": PROBE_INSTRUCTION}]))
    );
    assert_eq!(
        body.pointer("/tools/0/name").and_then(Value::as_str),
        Some(PROBE_TOOL)
    );
    let talks = provider(Scripted::answering(stream(&[message("Ready.")])));
    assert!(matches!(
        talks.verify_capabilities(),
        Err(Error::Incapable { .. })
    ));
    assert_eq!(talks.transport.seen().len(), ATTEMPTS);
    let other = provider(Scripted::answering(stream(&[call(
        "call_p",
        "other",
        &json!({}),
    )])));
    assert!(matches!(
        other.verify_capabilities(),
        Err(Error::Incapable { .. })
    ));
    let busy_then_calls = provider(Scripted::new([
        Err(500),
        Ok(stream(&[call(
            "call_p",
            PROBE_TOOL,
            &json!({"ready": true}),
        )])),
    ]));
    assert!(busy_then_calls.verify_capabilities().is_ok());
    // A server busy on every try is said as busy, not as a model that
    // doesn't call tools.
    let busy = provider(Scripted::new([Err(500)]));
    assert!(matches!(
        busy.verify_capabilities(),
        Err(Error::Transport(TransportError::HttpStatus(500)))
    ));
    assert_eq!(busy.transport.seen().len(), ATTEMPTS);
    let unreachable = provider(Scripted::new([Err(401)]));
    assert!(matches!(
        unreachable.verify_capabilities(),
        Err(Error::Transport(TransportError::HttpStatus(401)))
    ));
    assert_eq!(unreachable.transport.seen().len(), 1);
    let declines = provider(Scripted::answering(stream(&[json!({
        "type": "message", "id": "msg_1", "role": "assistant",
        "content": [{"type": "refusal", "refusal": "No."}]
    })])));
    assert!(matches!(
        declines.verify_capabilities(),
        Err(Error::Declined)
    ));
    assert_eq!(declines.transport.seen().len(), 1);
}

/// A provider for a model with no name, or an endpoint that isn't one,
/// isn't built.
#[test]
fn a_bad_configuration_is_refused() {
    let mut unnamed = config(None);
    unnamed.model = String::new();
    assert!(matches!(
        ResponsesProvider::new(unnamed, Scripted::new([])),
        Err(Error::EmptyModelName)
    ));
    let mut plain = config(None);
    plain.endpoint = String::from("http://api.openai.com/v1");
    assert!(matches!(
        ResponsesProvider::new(plain, Scripted::new([])),
        Err(Error::InvalidEndpoint { .. })
    ));
    assert!(matches!(
        ResponsesProvider::new(config(Some(1024)), Scripted::new([])),
        Err(Error::Incapable { .. })
    ));
}

/// A tool-call turn, as the loop records it, after the provider's first
/// reply.
fn after_tool_turn(asking: &ResponsesProvider<Scripted>) -> Vec<Message> {
    let mut history = opening();
    let calls = calls_of(asking.next_action(&history, &[tool("ls"), tool("cat")]));
    history.push(Message::ToolUse {
        results: calls.iter().map(|_| ToolOutput::Ok(json!("ok"))).collect(),
        calls,
    });
    history
}

fn listing() -> String {
    stream(&[reasoned("list"), call("call_a", "ls", &json!({}))])
}

/// The run's last call, offered no tools, sends the run's tools again,
/// unchanged and unforced. A call it makes anyway, with text beside it, is
/// taken as the text.
#[test]
fn the_last_call_offers_the_runs_tools_again() {
    let asking = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[
            message("It has a."),
            call("call_b", "cat", &json!({})),
        ])),
    ]));
    let mut history = after_tool_turn(&asking);
    history.push(Message::Note(String::from("Answer now.")));
    assert_eq!(
        answer_of(asking.next_action(&history, &[])).as_deref(),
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
    // A call with no text beside it is the loop's to handle.
    let calls_only = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[call("call_b", "cat", &json!({}))])),
    ]));
    let history = after_tool_turn(&calls_only);
    assert_eq!(calls_of(calls_only.next_action(&history, &[])).len(), 1);
    // A run that never offered tools sends none.
    let plain = provider(Scripted::answering(stream(&[message("Hi.")])));
    plain.next_action(&opening(), &[]).unwrap();
    assert_eq!(plain.transport.last().get("tools"), None);
}

/// A turn kept after one history never goes back into another: the same
/// calls, after a different request, go as the loop recorded them. Nor
/// does it go back in place of other calls after its own history.
#[test]
fn a_kept_turn_goes_back_only_after_its_own_history_for_its_own_calls() {
    let recorded = json!({"type": "function_call", "call_id": "call_0_0", "name": "ls",
                          "arguments": "{}"});
    let asking = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[message("Done.")])),
    ]));
    let mut history = after_tool_turn(&asking);
    if let Some(Message::User(text)) = history.get_mut(1) {
        *text = String::from("Another request.");
    }
    asking.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(asking.transport.last().pointer("/input/2"), Some(&recorded));
    let other_calls = provider(Scripted::new([
        Ok(listing()),
        Ok(stream(&[message("Done.")])),
    ]));
    let mut history = opening();
    calls_of(other_calls.next_action(&history, &[tool("ls"), tool("cat")]));
    history.push(Message::ToolUse {
        calls: vec![ToolCall {
            name: String::from("cat"),
            arguments: json!({}),
        }],
        results: vec![ToolOutput::Ok(json!("ok"))],
    });
    other_calls.next_action(&history, &[tool("ls")]).unwrap();
    assert_eq!(
        other_calls.transport.last().pointer("/input/2/name"),
        Some(&json!("cat"))
    );
    assert_eq!(
        other_calls.transport.last().pointer("/input/2/call_id"),
        Some(&json!("call_0_0"))
    );
}

/// A kept turn the session's redaction would change goes as the loop
/// recorded it, redacted, its sealed reasoning left out; a tool's output
/// is redacted too.
#[test]
fn a_kept_turn_with_a_secret_in_it_goes_as_the_loop_recorded_it() {
    let redactor = Redactor::default();
    let asking = provider(Scripted::new([
        Ok(stream(&[
            reasoned("x"),
            message("The key is hunter2-secret."),
            call("call_a", "ls", &json!({})),
        ])),
        Ok(stream(&[message("Done.")])),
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
    assert!(!body.to_string().contains("gAAAA-x"), "{body}");
    assert_eq!(
        body.pointer("/input/2"),
        Some(
            &json!({"type": "function_call", "call_id": "call_0_0", "name": "ls",
                     "arguments": "{}"})
        )
    );
}

/// Two tool-call turns it didn't answer get call ids of their own, each
/// turn's apart.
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
    let asking = provider(Scripted::answering(stream(&[message("Done.")])));
    asking.next_action(&history, &[tool("ls")]).unwrap();
    let body = asking.transport.last();
    let ids: Vec<&str> = body
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("call_id").and_then(Value::as_str))
        .collect();
    assert_eq!(ids, ["call_0_0", "call_0_0", "call_1_0", "call_1_0"]);
}

/// A request is measured as the server counts: before it has said, a
/// token for each three bytes; after, its count and a token for each
/// three bytes added since.
#[test]
fn a_request_is_measured_by_the_servers_count() {
    let asking = provider(Scripted::answering(stream_as(
        &[message("Hi.")],
        "completed",
        None,
        &json!({"input_tokens": 1000, "output_tokens": 1}),
    )));
    assert_eq!(asking.tokens_in(300), 100);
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

/// A kept turn naming another number of calls than the loop recorded
/// isn't sent back, however it came to be kept: its outputs would answer
/// calls it doesn't name.
#[test]
fn a_kept_turn_goes_back_only_for_as_many_calls() {
    let calls = [ToolCall {
        name: String::from("ls"),
        arguments: json!({}),
    }];
    let results = [ToolOutput::Ok(json!([]))];
    let kept = Said {
        made: String::new(),
        content: vec![
            reasoned("x"),
            call("call_a", "ls", &json!({})),
            call("call_b", "ls", &json!({})),
        ],
    };
    assert_eq!(
        tool_turn_items(0, Some(&kept), &calls, &results).unwrap(),
        [
            json!({"type": "function_call", "call_id": "call_0_0", "name": "ls",
                   "arguments": "{}"}),
            output_of("call_0_0", "ls", true, &json!([])),
        ]
    );
}

/// Each reply counts toward the budget as the broker counts it (#1583), sent
/// whole or as a stream, and its window is still kept by all it read.
#[test]
fn a_cached_token_counts_as_the_broker_counts_it() {
    for (case, share, usage, counts) in crate::provider::counted_cases("responses") {
        let whole = json!({"status": "completed", "output": [message("Hi.")],
                           "usage": usage, "error": null});
        for reply in [
            whole.to_string(),
            stream_as(&[message("Hi.")], "completed", None, &usage),
        ] {
            let asked = |share| {
                let asking =
                    ResponsesProvider::new(config(None), Scripted::answering(reply.clone()))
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
    let usage = json!({"input_tokens": 1000, "input_tokens_details": {"cached_tokens": 900}, "output_tokens": 1});
    let asked = |budget: u64| {
        let asking = ResponsesProvider::new(
            config(None),
            Scripted::answering(stream_as(&[message("Hi.")], "completed", None, &usage)),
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
