//! Integration tests: a local model endpoint, end to end.
//!
//! A scripted OpenAI-dialect server listens on loopback, as ollama or
//! llama.cpp would. The agent runs [`Cell::run_task`] exactly as in
//! production: the real broker mints the surrogate, its egress proxy
//! reaches the server over the pinned, verified loopback connection a
//! `local-keyless:` allowlist entry gives it, and the loop drives tool
//! calls through the broker session. Nothing here touches anything but
//! the loopback interface. A scripted Messages server stands in for
//! Anthropic's API the same way (WO-066).

#![allow(
    clippy::unwrap_used,
    reason = "the scripted server and fixtures are test scaffolding: a failed setup step should fail the test"
)]

pub(crate) mod common;

use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use common::{BrokerBehavior, FixtureBroker, Scratch};
use hatchling_agent::{Cell, Config, Error, LogLevel, PeerUid, Ready};
use hatchling_core::run_failure::RunFailure;
use hatchling_model::ProviderConfig;
use hatchling_prompt::probe::PROBE_TOOL;
use serde_json::{Value, json};

/// One request the local server read.
#[derive(Debug, Clone)]
struct Seen {
    head: String,
    body: Value,
}

/// A scripted OpenAI-dialect server on `127.0.0.1`: answers each
/// connection's request with the next reply in its script, every other
/// reply chunked as a Go or Python server would send a large body, and
/// records what it read.
struct LocalServer {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    handle: Option<JoinHandle<()>>,
}

/// A loopback port nothing listens on, held for as long as the returned
/// socket lives: bound, without `SO_REUSEADDR`, and never listening, so the
/// kernel refuses a connection to it and gives no other socket its port.
fn unreachable_port() -> (rustix::fd::OwnedFd, u16) {
    use rustix::net::{AddressFamily, SocketAddrAny, SocketType};
    let socket = rustix::net::socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
    rustix::net::bind_v4(
        &socket,
        &std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
    )
    .unwrap();
    let SocketAddrAny::V4(bound) = rustix::net::getsockname(&socket).unwrap() else {
        unreachable!("an IPv4 socket's own address is IPv4");
    };
    (socket, bound.port())
}

impl LocalServer {
    fn start(replies: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let handle = std::thread::spawn(move || {
            for (index, reply) in replies.into_iter().enumerate() {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let Some(request) = read_request(&mut stream) else {
                    // The teardown connection: nothing more is coming.
                    return;
                };
                record.lock().unwrap().push(request);
                // A reply that brings its own status line is sent as it is.
                let framed = if reply.starts_with("HTTP/1.1 ") {
                    reply
                } else if index % 2 == 1 {
                    let (first, second) = reply.split_at(reply.len() / 2);
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{first}\r\n{:x}\r\n{second}\r\n0\r\n\r\n",
                        first.len(),
                        second.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
                        reply.len()
                    )
                };
                let _ = stream.write_all(framed.as_bytes());
            }
        });
        Self {
            port,
            seen,
            handle: Some(handle),
        }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        // Unblock an `accept` the script never reached.
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Reads one request: the head, then a `Content-Length` body.
fn read_request(stream: &mut std::net::TcpStream) -> Option<Seen> {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).ok()?;
        head.extend_from_slice(&byte);
    }
    let head = String::from_utf8(head).ok()?;
    let length: usize = head
        .lines()
        .find_map(|line| line.strip_prefix("Content-Length: "))?
        .parse()
        .ok()?;
    let mut body = vec![0; length];
    stream.read_exact(&mut body).ok()?;
    Some(Seen {
        head,
        body: serde_json::from_slice(&body).ok()?,
    })
}

fn tool_call_reply(name: &str, arguments: &Value) -> String {
    json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call-local",
                    "type": "function",
                    "function": {"name": name, "arguments": arguments.to_string()},
                }]
            }
        }]
    })
    .to_string()
}

fn text_reply(text: &str) -> String {
    json!({"choices": [{"message": {"role": "assistant", "content": text}}]}).to_string()
}

/// The model's server answering `status`, with `reason`, and no body to use.
fn status_reply(status: u16, reason: &str) -> String {
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    )
}

/// The model's server refusing a request as it was written.
fn refused_reply() -> String {
    String::from(
        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    )
}

fn probe_reply() -> String {
    tool_call_reply(PROBE_TOOL, &json!({"ready": true}))
}

/// The real broker, with the local endpoint at `port` allowlisted as
/// keyless and granted.
fn local_broker(name: &str, port: u16) -> FixtureBroker {
    budgeted_broker(name, port, None)
}

/// [`local_broker`], its session held to `run_tokens`, as a run's is.
fn budgeted_broker(name: &str, port: u16, run_tokens: Option<u64>) -> FixtureBroker {
    FixtureBroker::spawn(
        name,
        BrokerBehavior::EgressRun {
            allowlist: format!("local-keyless:localhost:{port}"),
            grants: vec![format!("localhost:{port}")],
            run_tokens,
            usage: PathBuf::new(),
            secrets: Vec::new(),
        },
    )
    .unwrap()
}

/// [`local_broker`], counting the run's model calls in `usage`.
fn counting_broker(name: &str, port: u16, usage: &Path) -> FixtureBroker {
    FixtureBroker::spawn(
        name,
        BrokerBehavior::EgressRun {
            allowlist: format!("local-keyless:localhost:{port}"),
            grants: vec![format!("localhost:{port}")],
            run_tokens: None,
            usage: usage.to_path_buf(),
            secrets: Vec::new(),
        },
    )
    .unwrap()
}

fn ready_cell(broker: &FixtureBroker) -> Cell<Ready> {
    ready_cell_with_reasoning(broker, hatchling_core::ModelReasoning::ProviderDefault)
}

fn ready_cell_with_reasoning(
    broker: &FixtureBroker,
    model_reasoning: hatchling_core::ModelReasoning,
) -> Cell<Ready> {
    ready_cell_with(broker, model_reasoning, None)
}

/// A ready cell, its model asked with `model_reasoning`, told by the broker
/// whether its model passed the probe (`model_probed`, WO-061).
fn ready_cell_with(
    broker: &FixtureBroker,
    model_reasoning: hatchling_core::ModelReasoning,
    model_probed: Option<bool>,
) -> Cell<Ready> {
    ready_cell_speaking(
        broker,
        hatchling_core::ModelApi::ChatCompletions,
        model_probed,
        model_reasoning,
    )
}

/// A ready cell whose model's server speaks `model_api` (WO-066), told
/// whether its model passed the probe, asked with `model_reasoning`.
fn ready_cell_speaking(
    broker: &FixtureBroker,
    model_api: hatchling_core::ModelApi,
    model_probed: Option<bool>,
    model_reasoning: hatchling_core::ModelReasoning,
) -> Cell<Ready> {
    ready_cell_as(broker, |config| {
        config.model_api = model_api;
        config.model_probed = model_probed;
        config.model_reasoning = model_reasoning;
    })
}

/// A ready cell, configured as the broker configures a worker's run and
/// then by `set`.
fn ready_cell_as(broker: &FixtureBroker, set: impl FnOnce(&mut Config)) -> Cell<Ready> {
    let uid = rustix::process::getuid().as_raw();
    let mut config = Config {
        cell_id: "cell-local".parse().unwrap(),
        broker: hatchling_agent::BrokerAddress::Socket(broker.socket_path.parse().unwrap()),
        broker_uid: PeerUid::from_kernel(uid),
        log_level: LogLevel::Error,
        model_endpoint: None,
        model_name: None,
        model_max_steps: 10,
        model_context_window: None,
        model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
        model_api: hatchling_core::ModelApi::ChatCompletions,
        model_probed: None,
        run_subagent: false,
        run_chat: false,
        run_apart: hatchling_agent::Apart::default(),
        run_history: Vec::new(),
        run_earlier: Vec::new(),
        run_now: None,
        run_records: Vec::new(),
        run_schedules_said: Vec::new(),
        run_builders: std::collections::BTreeMap::new(),
        run_tools: None,
        run_deadline: None,
        run_token_budget: None,
        run_cached_share: hatchling_core::CachedShare::FULL,
    };
    set(&mut config);
    Cell::new(config)
        .check_preconditions()
        .unwrap()
        .connect_broker()
        .unwrap()
        .authorize()
        .unwrap()
        .handshake()
        .unwrap()
}

/// `cell`'s run of `request`, as a chat's when it's configured as one, on
/// the local model at `port`.
fn run(cell: &Cell<Ready>, request: &str, port: u16) -> hatchling_loop::LoopResult {
    cell.run_task(
        hatchling_agent::model::prompt_for(cell.config()),
        request.to_owned(),
        local_provider(port),
        5,
    )
    .unwrap()
}

/// A Messages reply, streamed as Anthropic's API streams one (WO-066):
/// each of `blocks` opened empty and filled by its deltas, then `stop`.
fn messages_reply(blocks: &[Value], stop: &str) -> String {
    messages_reply_of(
        blocks,
        stop,
        &json!({"input_tokens": 120, "output_tokens": 8}),
    )
}

/// [`messages_reply`], its tokens said by `usage`.
fn messages_reply_of(blocks: &[Value], stop: &str, usage: &Value) -> String {
    use std::fmt::Write as _;
    let mut events = vec![json!({
        "type": "message_start",
        "message": {"id": "msg_local", "type": "message", "role": "assistant",
                    "model": "local-model", "content": [], "stop_reason": null, "usage": usage},
    })];
    for (index, block) in blocks.iter().enumerate() {
        let (start, deltas) = match block.get("type").and_then(Value::as_str) {
            Some("text") => (
                json!({"type": "text", "text": ""}),
                vec![json!({"type": "text_delta", "text": block.get("text")})],
            ),
            Some("thinking") => (
                json!({"type": "thinking", "thinking": "", "signature": ""}),
                vec![
                    json!({"type": "thinking_delta", "thinking": block.get("thinking")}),
                    json!({"type": "signature_delta", "signature": block.get("signature")}),
                ],
            ),
            _ => (
                json!({"type": "tool_use", "id": block.get("id"), "name": block.get("name"), "input": {}}),
                vec![json!({"type": "input_json_delta",
                            "partial_json": block.get("input").map(Value::to_string)})],
            ),
        };
        events.push(json!({"type": "content_block_start", "index": index, "content_block": start}));
        for delta in deltas {
            events.push(json!({"type": "content_block_delta", "index": index, "delta": delta}));
        }
        events.push(json!({"type": "content_block_stop", "index": index}));
    }
    events.push(json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": usage}));
    events.push(json!({"type": "message_stop"}));
    let body = events.iter().fold(String::new(), |mut sent, event| {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let _ = write!(sent, "event: {kind}\ndata: {event}\n\n");
        sent
    });
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// A Messages tool call block.
fn messages_call(id: &str, name: &str, input: &Value) -> Value {
    json!({"type": "tool_use", "id": id, "name": name, "input": input})
}

/// A Messages server's answer to the capability probe.
fn messages_probe_reply() -> String {
    messages_reply(
        &[messages_call(
            "toolu_probe",
            PROBE_TOOL,
            &json!({"ready": true}),
        )],
        "tool_use",
    )
}

/// Sets `key` of the object `value` to `to`.
fn put(value: &mut Value, key: &str, to: Value) {
    if let Some(fields) = value.as_object_mut() {
        fields.insert(key.to_owned(), to);
    }
}

/// A Responses reply, streamed as `OpenAI`'s API streams one (WO-066):
/// each of `items` added, its text or arguments streamed in, and done,
/// then the response `status` (`completed`, or `incomplete` for `why`).
fn responses_reply(items: &[Value], status: &str, why: Option<&str>) -> String {
    let usage = json!({"input_tokens": 120, "input_tokens_details": {"cached_tokens": 0},
                       "output_tokens": 8, "total_tokens": 128});
    responses_reply_of(items, status, why, usage)
}

/// [`responses_reply`], its tokens said by `usage`.
fn responses_reply_of(items: &[Value], status: &str, why: Option<&str>, usage: Value) -> String {
    use std::fmt::Write as _;
    let response = |status: &str| {
        json!({"id": "resp_local", "object": "response", "model": "local-model",
               "status": status, "output": [], "incomplete_details": null, "usage": null})
    };
    let mut events = vec![json!({"type": "response.created", "response": response("in_progress")})];
    for (index, item) in items.iter().enumerate() {
        let id = item.get("id").cloned().unwrap_or_default();
        let mut opened = item.clone();
        let deltas = match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                put(&mut opened, "content", json!([]));
                item.pointer("/content/0/text")
                    .map(|text| {
                        vec![
                            json!({"type": "response.output_text.delta", "output_index": index,
                                    "item_id": id, "content_index": 0, "delta": text}),
                        ]
                    })
                    .unwrap_or_default()
            }
            Some("function_call") => {
                put(&mut opened, "arguments", json!(""));
                vec![json!({"type": "response.function_call_arguments.delta",
                            "output_index": index, "item_id": id,
                            "delta": item.get("arguments")})]
            }
            _ => Vec::new(),
        };
        events.push(
            json!({"type": "response.output_item.added", "output_index": index, "item": opened}),
        );
        events.extend(deltas);
        events.push(
            json!({"type": "response.output_item.done", "output_index": index, "item": item}),
        );
    }
    let mut end = response(status);
    put(&mut end, "usage", usage);
    if let Some(why) = why {
        put(&mut end, "incomplete_details", json!({"reason": why}));
    }
    events.push(json!({"type": format!("response.{status}"), "response": end}));
    let body = events.iter().fold(String::new(), |mut sent, event| {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let _ = write!(sent, "event: {kind}\ndata: {event}\n\n");
        sent
    });
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// A Responses function call item.
fn responses_call(call_id: &str, name: &str, arguments: &Value) -> Value {
    json!({"type": "function_call", "id": format!("fc_{call_id}"), "call_id": call_id,
           "name": name, "arguments": arguments.to_string(), "status": "completed"})
}

/// A Responses message item saying `text`.
fn responses_message(text: &str) -> Value {
    json!({"type": "message", "id": "msg_local", "role": "assistant", "status": "completed",
           "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

/// A Responses server's answer to the capability probe.
fn responses_probe_reply() -> String {
    responses_reply(
        &[responses_call(
            "call_probe",
            PROBE_TOOL,
            &json!({"ready": true}),
        )],
        "completed",
        None,
    )
}

fn local_provider(port: u16) -> ProviderConfig {
    ProviderConfig {
        endpoint: format!("http://localhost:{port}/v1"),
        model: String::from("local-model"),
        bearer: None,
        context_window: Some(32_768),
    }
}

/// Whether `seen` is the capability probe: forced or, asked again, not
/// (#1100).
fn is_probe(seen: &Seen) -> bool {
    seen.body
        .pointer("/tools/0/function/name")
        .and_then(Value::as_str)
        == Some(PROBE_TOOL)
}

/// What a request carried: the bound, and a forced tool call.
fn carried(seen: &Seen) -> (bool, bool) {
    (
        seen.body.get("max_tokens").is_some(),
        seen.body.get("tool_choice") == Some(&json!("required")),
    )
}

/// WO-009's acceptance test: a 512 KiB request and a 512 KiB answer
/// cross the session whole, through the real broker and its egress
/// proxy, though a session frame holds 64 KiB.
#[test]
fn a_512_kib_request_and_answer_cross_the_session_whole() {
    let content = "x".repeat(512 << 10);
    let server = LocalServer::start(vec![text_reply(&content)]);
    let broker = local_broker("egress-large", server.port);
    let cell = ready_cell(&broker);
    let destination = format!("localhost:{}", server.port);
    let surrogate = cell.egress_mint_surrogate(&destination, 60).unwrap();
    let sent = json!({"messages": [{"role": "user", "content": "y".repeat(512 << 10)}]});
    let body = serde_json::to_vec(&sent).unwrap();
    assert!(body.len() > 512 << 10);
    let response = cell
        .egress_request(
            &surrogate,
            "POST",
            &destination,
            "/v1/chat/completions",
            vec![(
                String::from("Content-Type"),
                String::from("application/json"),
            )],
            &body,
        )
        .unwrap();
    assert_eq!(response.status, 200);
    let answer: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(
        answer
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str),
        Some(content.as_str())
    );
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen.first().map(|seen| &seen.body), Some(&sent));
}

/// Every tool a run is offered whose broker leaves no group out and names
/// no builders, by name.
const OFFERED: &[&str] = &[
    "browser_act",
    "browser_allow",
    "browser_ask_code",
    "browser_close",
    "browser_open",
    "browser_read",
    "browser_sign_in",
    "edit",
    "give_file",
    "give_folder",
    "goals_read",
    "idea_suggest",
    "kill_subagent",
    "memory_forget",
    "memory_propose",
    "memory_read",
    "memory_search",
    "read",
    "run",
    "run_check",
    "run_stop",
    "schedule_propose",
    "search",
    "skill_invoke",
    "skill_list",
    "skill_read",
    "spawn_subagent",
    "subagent_result",
    "try_breaks",
    "web_fetch",
    "web_search",
    "write",
];

#[test]
fn a_task_runs_end_to_end_against_a_local_endpoint() {
    let server = LocalServer::start(vec![
        probe_reply(),
        tool_call_reply(
            "skill_invoke",
            &json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""}),
        ),
        text_reply("refused"),
    ]);
    let broker = local_broker("local-e2e", server.port);
    let cell = ready_cell(&broker);

    let result = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("call out"),
            local_provider(server.port),
            5,
        )
        .unwrap();
    assert_eq!(result.answer, "refused");
    assert_eq!(result.steps, 2);

    let seen = server.seen();
    assert_eq!(seen.len(), 3, "the probe, then two model turns");
    // The handshake came first; the task's turns after it.
    assert!(is_probe(seen.first().unwrap()));
    assert!(!is_probe(seen.get(1).unwrap()));
    for request in &seen {
        assert!(
            request.head.starts_with(&format!(
                "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n",
                server.port
            )),
            "{}",
            request.head
        );
        // Keyless: no credential travels, and none was invented.
        assert!(!request.head.to_ascii_lowercase().contains("authorization"));
        assert_eq!(request.body.get("model"), Some(&json!("local-model")));
    }
    // The second turn carried the tool definitions and the broker's
    // refusal.
    let turn_two = seen.get(2).unwrap();
    let tool_message = turn_two
        .body
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| {
            messages
                .iter()
                .find(|message| message.get("role") == Some(&json!("tool")))
        })
        .unwrap();
    let refusal = tool_message.get("content").and_then(Value::as_str).unwrap();
    assert!(
        refusal.starts_with("<tool_result tool=\"skill_invoke\" status=\"error\">"),
        "{refusal}"
    );
    // Every tool the model is offered: none reads a secret, or sends a raw
    // request. A new one is added here by hand.
    let mut tools = seen
        .get(1)
        .unwrap()
        .body
        .get("tools")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .filter_map(|tool| tool.pointer("/function/name").and_then(Value::as_str))
        .collect::<Vec<_>>();
    tools.sort_unstable();
    assert_eq!(tools, OFFERED);
}

#[test]
fn the_budget_holds_against_a_local_endpoint() {
    let fetch = || {
        tool_call_reply(
            "skill_invoke",
            &json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""}),
        )
    };
    let server = LocalServer::start(vec![probe_reply(), fetch(), fetch(), fetch(), fetch()]);
    let broker = local_broker("local-budget", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("loop forever"),
            local_provider(server.port),
            2,
        )
        .unwrap_err();
    assert!(
        matches!(error, Error::LoopBudgetExhausted { steps: 2 }),
        "got {error:?}"
    );
    assert_eq!(
        error.to_string(),
        "agent loop failed: loop budget exhausted after 2 steps"
    );
    assert_eq!(error.run_failure(), Some(RunFailure::OutOfSteps));
    assert_eq!(
        server.seen().len(),
        3,
        "the probe, then exactly the budget's two turns"
    );
}

/// The binary says by its exit status whether its steps ran out as it
/// answered: a status of its own then, and 0 for an answer with a step
/// to spare. Either way the answer is on its standard output.
#[test]
fn the_binary_says_by_its_status_whether_its_steps_ran_out_as_it_answered() {
    let fetch = || {
        tool_call_reply(
            "skill_invoke",
            &json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""}),
        )
    };
    let run = |name: &str, steps: &str, said: &str| {
        let server = LocalServer::start(vec![probe_reply(), fetch(), text_reply(said)]);
        run_binary(
            name,
            server.port,
            &[("HATCHLING_MODEL_MAX_STEPS", String::from(steps))],
        )
    };
    let spent = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_STEPS);
    let (status, answer, errors) = run("local-status-spent", "2", "this far");
    assert_eq!(
        (status, answer.as_str()),
        (Some(spent), "this far"),
        "{errors}"
    );
    let (status, answer, errors) = run("local-status-spare", "3", "all done");
    assert_eq!((status, answer.as_str()), (Some(0), "all done"), "{errors}");
}

/// The agent's binary, run to its end against the local server at
/// `port`, in a window of 32768 tokens, with `extra` in its environment:
/// its status, answer and errors.
fn run_binary(name: &str, port: u16, extra: &[(&str, String)]) -> (Option<i32>, String, String) {
    run_against(&local_broker(name, port), port, extra)
}

/// The agent's binary, run to its end against `broker` and the local
/// server at `port`, as [`run_binary`] runs it: under the filter a cell's agent
/// has, put on as the cell does, so a call it isn't allowed ends it here too.
/// Its status is then 159.
fn run_against(
    broker: &FixtureBroker,
    port: u16,
    extra: &[(&str, String)],
) -> (Option<i32>, String, String) {
    use hatchling_sys::process::{ForkResult, child_exit_code, exit_child, fork, set_no_new_privs};
    use hatchling_sys::seccomp::{SeccompProfile, install};
    use std::os::unix::process::CommandExt as _;

    let said = PathBuf::from(format!("{}.said", broker.socket_path));
    let erred = PathBuf::from(format!("{}.erred", broker.socket_path));
    let uid = rustix::process::getuid().as_raw().to_string();
    let child = match fork().unwrap() {
        ForkResult::Parent { child } => child,
        ForkResult::Child => {
            let (Ok(out), Ok(err)) = (File::create(&said), File::create(&erred)) else {
                exit_child(99);
            };
            let held = rustix::stdio::dup2_stdout(&out).is_ok()
                && rustix::stdio::dup2_stderr(&err).is_ok()
                && set_no_new_privs().is_ok()
                && SeccompProfile::agent().is_ok_and(|profile| install(&profile).is_ok());
            if !held {
                exit_child(98);
            }
            let _error = std::process::Command::new(env!("CARGO_BIN_EXE_hatchling-agent"))
                .args(["run", "count to two"])
                .env("HATCHLING_CELL_ID", "cell-local")
                .env("HATCHLING_BROKER_SOCKET", &broker.socket_path)
                .env("HATCHLING_BROKER_UID", &uid)
                .env("HATCHLING_LOG_LEVEL", "error")
                .env(
                    "HATCHLING_MODEL_ENDPOINT",
                    format!("http://localhost:{port}/v1"),
                )
                .env("HATCHLING_MODEL_NAME", "local-model")
                .env("HATCHLING_MODEL_CONTEXT_WINDOW", "32768")
                .envs(extra.iter().map(|(name, value)| (*name, value.as_str())))
                .exec();
            exit_child(97);
        }
    };
    // A run that hangs is a failure, not a slow test.
    let status = child.wait_deadline(Duration::from_secs(60));
    let read = |path| String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned();
    let (answer, errors) = (read(&said), read(&erred));
    for path in [said, erred] {
        let _ = std::fs::remove_file(path);
    }
    assert!(status.is_ok(), "it didn't end: {errors}");
    (
        status.ok().map(child_exit_code),
        answer.trim().to_owned(),
        errors,
    )
}

/// A run whose context fills answers with no tools, and says so by its
/// status; one with no room for even that sends nothing more, and its
/// status says it ran out of room (WO-051). The server counts the first
/// request as large: in a window of 32768, with 4096 kept for the
/// answer, the next request fits without tools and not with them, or
/// not at all.
#[test]
fn a_run_whose_context_fills_answers_or_sends_nothing() {
    let counted = |tokens: u64| {
        let mut reply: Value = serde_json::from_str(&tool_call_reply(
            "skill_invoke",
            &json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""}),
        ))
        .unwrap();
        if let Some(fields) = reply.as_object_mut() {
            fields.insert(String::from("usage"), json!({"prompt_tokens": tokens}));
        }
        reply.to_string()
    };
    let server = LocalServer::start(vec![
        probe_reply(),
        counted(28_650),
        text_reply("I ran out of room here"),
    ]);
    let (status, answer, errors) = run_binary("local-room-answer", server.port, &[]);
    let room = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_ROOM);
    assert_eq!(
        (status, answer.as_str()),
        (Some(room), "I ran out of room here"),
        "{errors}"
    );
    let seen = server.seen.lock().unwrap().clone();
    let last = seen.last().unwrap();
    assert!(
        last.body
            .get("tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty)),
        "the last request offered no tools"
    );
    let server = LocalServer::start(vec![
        probe_reply(),
        counted(30_000),
        text_reply("never asked"),
    ]);
    let (status, _, errors) = run_binary("local-room-none", server.port, &[]);
    let out_of_room = i32::from(RunFailure::OutOfRoom.code());
    assert_eq!(status, Some(out_of_room), "{errors}");
    assert_eq!(
        server.seen.lock().unwrap().len(),
        2,
        "the probe and the first request; nothing after"
    );
}

/// A run told its deadline is near answers on its first turn, with no
/// tools offered, and says so by its status (WO-051).
#[test]
fn a_run_near_its_deadline_answers_with_no_tools() {
    let server = LocalServer::start(vec![probe_reply(), text_reply("time is nearly up")]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let soon = (now + 30).to_string();
    let (status, answer, errors) = run_binary(
        "local-deadline",
        server.port,
        &[("HATCHLING_RUN_DEADLINE", soon)],
    );
    let time = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_TIME);
    assert_eq!(
        (status, answer.as_str()),
        (Some(time), "time is nearly up"),
        "{errors}"
    );
    let seen = server.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "the probe and the one answer");
    let last = seen.last().unwrap();
    assert!(
        last.body
            .get("tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty)),
        "the answer was asked for with no tools"
    );
}

/// A run whose model's server has too many requests waits and asks again,
/// and answers; one with no time left to wait fails there (#1066), and says
/// the server is busy (#656), whether at the probe or the task.
#[test]
fn a_run_waits_for_a_busy_server_while_it_has_time() {
    let busy = || {
        String::from(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 2\r\n\r\n{}",
        )
    };
    let server = LocalServer::start(vec![busy(), probe_reply(), busy(), text_reply("done")]);
    let began = std::time::Instant::now();
    let (status, answer, errors) = run_binary("local-busy", server.port, &[]);
    assert_eq!((status, answer.as_str()), (Some(0), "done"), "{errors}");
    assert!(began.elapsed() >= Duration::from_secs(4), "it didn't wait");
    assert_eq!(server.seen().len(), 4, "the probe and the task, each twice");
    let server = LocalServer::start(vec![probe_reply(), busy(), text_reply("never asked")]);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let soon = (now + 30).to_string();
    let (status, _, errors) = run_binary(
        "local-busy-late",
        server.port,
        &[("HATCHLING_RUN_DEADLINE", soon)],
    );
    let too_many = i32::from(RunFailure::ModelBusy.code());
    assert_eq!(status, Some(too_many), "{errors}");
    assert_eq!(server.seen().len(), 2, "the probe and the one request");
    let server = LocalServer::start(vec![busy(), probe_reply()]);
    let soon = (now + 30).to_string();
    let (status, _, errors) = run_binary(
        "local-busy-probe",
        server.port,
        &[("HATCHLING_RUN_DEADLINE", soon)],
    );
    assert_eq!(status, Some(too_many), "{errors}");
    assert_eq!(server.seen().len(), 1, "the probe alone");
}

/// A run whose model's calls are used up until tomorrow asks once, and
/// says its server is busy: each more could count against the same limit
/// (#1444).
#[test]
fn a_run_asks_once_when_its_calls_are_used_up() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let millis = (now + 9 * 3600) * 1000;
    let used_up = format!(
        "HTTP/1.1 429 Too Many Requests\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: {millis}\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    let server = LocalServer::start(vec![used_up, probe_reply(), text_reply("asked again")]);
    let (status, _, errors) = run_binary("local-used-up", server.port, &[]);
    let too_many = i32::from(RunFailure::ModelBusy.code());
    assert_eq!(status, Some(too_many), "{errors}");
    assert_eq!(server.seen().len(), 1, "the probe alone");
}

/// A run whose next call would cross its token budget answers with no
/// tools, and says so by its status (WO-051). Its first request, measured
/// by its bytes before any count, is well inside a budget of 100,000. The
/// server counts it as 60,000 tokens, inside a window of 262,144: the next
/// request, as large again, would cross the budget but fit the window.
#[test]
fn a_run_at_its_token_budget_answers_with_no_tools() {
    let mut first: Value = serde_json::from_str(&tool_call_reply(
        "skill_invoke",
        &json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""}),
    ))
    .unwrap();
    if let Some(fields) = first.as_object_mut() {
        fields.insert(String::from("usage"), json!({"prompt_tokens": 60_000}));
    }
    let server = LocalServer::start(vec![
        probe_reply(),
        first.to_string(),
        text_reply("the budget is nearly spent"),
    ]);
    let (status, answer, errors) = run_binary(
        "local-token-budget",
        server.port,
        &[
            ("HATCHLING_RUN_TOKEN_BUDGET", String::from("100000")),
            ("HATCHLING_MODEL_CONTEXT_WINDOW", String::from("262144")),
        ],
    );
    let tokens = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_TOKENS);
    assert_eq!(
        (status, answer.as_str()),
        (Some(tokens), "the budget is nearly spent"),
        "{errors}"
    );
    let seen = server.seen.lock().unwrap().clone();
    let last = seen.last().unwrap();
    assert!(
        last.body
            .get("tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty)),
        "the answer was asked for with no tools"
    );
}

/// The same run goes on with its tools when nearly all its server read came
/// from the cache and its broker says that counts at a tenth (#1583), over
/// each API; told no share, it's at its budget.
#[test]
fn a_run_told_a_cached_tokens_share_goes_on_within_its_budget() {
    let skill = json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""});
    let mut called: Value = serde_json::from_str(&tool_call_reply("skill_invoke", &skill)).unwrap();
    put(
        &mut called,
        "usage",
        json!({"prompt_tokens": 60_000, "prompt_tokens_details": {"cached_tokens": 59_000}}),
    );
    let beside = json!({"input_tokens": 1_000, "cache_read_input_tokens": 59_000,
                        "cache_creation_input_tokens": 0, "output_tokens": 8});
    let within = json!({"input_tokens": 60_000, "input_tokens_details": {"cached_tokens": 59_000},
                        "output_tokens": 8, "total_tokens": 60_008});
    for (api, replies) in [
        (
            "chat-completions",
            [probe_reply(), called.to_string(), text_reply("done")],
        ),
        (
            "messages",
            [
                messages_probe_reply(),
                messages_reply_of(
                    &[messages_call("toolu_a", "skill_invoke", &skill)],
                    "tool_use",
                    &beside,
                ),
                messages_reply(&[json!({"type": "text", "text": "done"})], "end_turn"),
            ],
        ),
        (
            "responses",
            [
                responses_probe_reply(),
                responses_reply_of(
                    &[responses_call("call_a", "skill_invoke", &skill)],
                    "completed",
                    None,
                    within,
                ),
                responses_reply(&[responses_message("done")], "completed", None),
            ],
        ),
    ] {
        for (share, ended) in [
            ("10", 0),
            (
                "100",
                i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_TOKENS),
            ),
        ] {
            let server = LocalServer::start(replies.to_vec());
            let (status, answer, errors) = run_binary(
                &format!("local-share-{api}-{share}"),
                server.port,
                &[
                    ("HATCHLING_MODEL_API", String::from(api)),
                    ("HATCHLING_RUN_TOKEN_BUDGET", String::from("100000")),
                    ("HATCHLING_RUN_CACHED_SHARE", String::from(share)),
                    ("HATCHLING_MODEL_CONTEXT_WINDOW", String::from("262144")),
                ],
            );
            assert_eq!(
                (status, answer.as_str()),
                (Some(ended), "done"),
                "{api} at {share}: {errors}"
            );
        }
    }
}

/// The broker holds a run's session to its token budget whatever the agent
/// does: an agent told no budget is refused the call after its calls reach
/// it, and its run fails, the model unavailable to it (WO-051).
#[test]
fn the_broker_refuses_a_call_past_the_runs_budget() {
    let counted = |tokens: u64| {
        let mut reply: Value = serde_json::from_str(&tool_call_reply(
            "skill_invoke",
            &json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""}),
        ))
        .unwrap();
        if let Some(fields) = reply.as_object_mut() {
            fields.insert(String::from("usage"), json!({"prompt_tokens": tokens}));
        }
        reply.to_string()
    };
    let server = LocalServer::start(vec![
        probe_reply(),
        counted(900),
        counted(200),
        text_reply("never asked"),
    ]);
    let broker = budgeted_broker("local-broker-budget", server.port, Some(1000));
    let (status, _, errors) = run_against(&broker, server.port, &[]);
    let refused = i32::from(RunFailure::ModelUnavailable.code());
    assert_eq!(status, Some(refused), "{errors}");
    assert_eq!(
        server.seen.lock().unwrap().len(),
        3,
        "the probe and two calls; the third, past the budget, never left"
    );
}

#[test]
fn a_model_that_does_not_call_tools_is_refused_before_the_task() {
    // Asked as often as a stray reply is, it answers in text every time.
    let server = LocalServer::start(
        (0..hatchling_model::ATTEMPTS)
            .map(|_| text_reply("I only chat."))
            .collect(),
    );
    let broker = local_broker("local-incapable", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the model endpoint failed its capability handshake: the model cannot do what the loop needs: it answered the capability probe in text: it does not call tools"
    );
    assert!(matches!(error, Error::ModelIncapable(_)), "{error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::ModelIncapable));
    let seen = server.seen();
    assert_eq!(
        seen.len(),
        hatchling_model::ATTEMPTS,
        "probes only: the task never started"
    );
    assert!(seen.iter().all(is_probe));
}

/// A server that refuses the probe as written, even unforced and
/// without its output bound, is said as refusing the request, not as one
/// that can't be reached (WO-063): the task never starts.
#[test]
fn a_server_that_refuses_the_request_is_said_as_refusing_it() {
    let server = LocalServer::start(vec![
        refused_reply(),
        refused_reply(),
        refused_reply(),
        refused_reply(),
    ]);
    let broker = local_broker("local-refused", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert!(matches!(error, Error::RequestRefused(_)), "{error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::RequestRefused));
    let seen = server.seen();
    assert!(seen.iter().all(is_probe));
    // Asked again unforced (#1100), then without its bound, forced
    // again, then both.
    assert_eq!(
        seen.iter().map(carried).collect::<Vec<_>>(),
        [(true, true), (true, false), (false, true), (false, false)]
    );
}

/// A server that passes the probe and then refuses a task's request as
/// written is said as refusing it too (WO-063), not as a failed model.
/// It's asked once more, without the stream the request asked for
/// (WO-064), and refusing that too, isn't asked again.
#[test]
fn a_task_request_refused_mid_run_is_said_as_refused() {
    let server = LocalServer::start(vec![probe_reply(), refused_reply(), refused_reply()]);
    let broker = local_broker("local-refused-task", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert!(matches!(error, Error::RequestRefused(_)), "{error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::RequestRefused));
    let seen = server.seen();
    assert_eq!(seen.len(), 3, "the probe, then the task's request, twice");
    assert!(is_probe(seen.first().unwrap()));
    let streams: Vec<Option<&Value>> = seen.iter().map(|seen| seen.body.get("stream")).collect();
    assert_eq!(streams, [None, Some(&json!(true)), None]);
    assert!(!is_probe(seen.get(1).unwrap()) && !is_probe(seen.get(2).unwrap()));
}

/// A probe whose key the server won't take (401) is said as a refused
/// key (#926), not as a refused setting or a model that can't be reached.
#[test]
fn a_probe_whose_key_is_turned_away_is_said_as_a_refused_key() {
    let server = LocalServer::start(vec![String::from(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
    )]);
    let broker = local_broker("local-unauthorized", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert!(matches!(error, Error::KeyRefused(_)), "{error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::KeyRefused));
}

/// A probe answered 404, a model the server doesn't have, is a model that
/// can't be used: neither a refused key nor a refused setting.
#[test]
fn a_probe_for_a_model_that_is_gone_is_not_said_as_refused() {
    let server = LocalServer::start(vec![status_reply(404, "Not Found")]);
    let broker = local_broker("local-gone", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert!(matches!(error, Error::ModelRefused(_)), "{error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::ModelUnavailable));
}

/// A key turned away mid-run (403, a spending limit reached) is said as
/// a refused key too, and isn't sent again (#926).
#[test]
fn a_key_turned_away_mid_run_is_said_as_refused() {
    let server = LocalServer::start(vec![probe_reply(), status_reply(403, "Forbidden")]);
    let broker = local_broker("local-key-mid-run", server.port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert!(matches!(error, Error::KeyRefused(_)), "{error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::KeyRefused));
    assert_eq!(
        server.seen().len(),
        2,
        "the probe, then the task's one request"
    );
}

#[test]
fn the_handshake_is_rerun_every_session() {
    // The first session's model calls tools; then a model that does not
    // is swapped in behind the same endpoint, and answers each of the
    // probe's tries in text. The next session catches it.
    let mut script = vec![probe_reply(), text_reply("first task done")];
    script
        .extend((0..hatchling_model::ATTEMPTS).map(|_| text_reply("swapped-in model, chat only")));
    let server = LocalServer::start(script);
    let broker = local_broker("local-swap", server.port);
    let cell = ready_cell(&broker);
    let first = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("first"),
            local_provider(server.port),
            5,
        )
        .unwrap();
    assert_eq!(first.answer, "first task done");
    let second = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("second"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert!(matches!(second, Error::ModelIncapable(_)), "{second:?}");
    assert_eq!(second.run_failure(), Some(RunFailure::ModelIncapable));
    let seen = server.seen();
    assert_eq!(seen.len(), 2 + hatchling_model::ATTEMPTS);
    assert!(is_probe(seen.first().unwrap()));
    assert!(!is_probe(seen.get(1).unwrap()));
    assert!(seen.iter().skip(2).all(is_probe), "the task never started");
}

#[test]
fn an_unreachable_local_endpoint_fails_loudly_before_the_task() {
    // A port held by a socket bound and never listening: a connection to
    // it is refused. A port bound and released could be handed to another
    // test's server running in parallel, whose script this test would eat.
    let (_held, port) = unreachable_port();
    let broker = local_broker("local-unreachable", port);
    let cell = ready_cell(&broker);
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("do the task"),
            local_provider(port),
            5,
        )
        .unwrap_err();
    assert!(
        matches!(&error, Error::ModelRefused(reason) if reason.starts_with("transport failed: ")),
        "got {error:?}"
    );
    assert_eq!(error.run_failure(), Some(RunFailure::ModelUnavailable));
}

/// A model whose answer went into its thinking answers when asked again
/// with thinking off; one that only ever thinks is named as that, and not
/// as a model that said nothing.
#[test]
fn a_model_whose_answer_went_into_its_thinking_is_asked_again() {
    // A model whose answer went into its thinking is asked again with
    // thinking off, and its answer then is the run's.
    let thought = json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "", "reasoning": "It is tidy."}}]}).to_string();
    let said = json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "It is tidy."}}]}).to_string();
    let server = LocalServer::start(vec![probe_reply(), thought.clone(), said]);
    let broker = local_broker("local-thought", server.port);
    let outcome = ready_cell(&broker)
        .run_task(
            hatchling_agent::PromptKind::Chat,
            String::from("tidy up"),
            local_provider(server.port),
            10,
        )
        .unwrap();
    assert_eq!(outcome.answer, "It is tidy.");
    // The probe and the first ask went as they were set: only the ask
    // made again went with thinking off.
    let thinking: Vec<_> = server
        .seen()
        .iter()
        .map(|request| request.body.get("reasoning").cloned())
        .collect();
    assert_eq!(
        thinking,
        [
            None,
            None,
            Some(json!({"enabled": false, "effort": "none"}))
        ]
    );

    // One that only thinks with its thinking off too: the person is told
    // that, and not that it said nothing.
    let mut script = vec![probe_reply()];
    script.extend((0..hatchling_model::ATTEMPTS).map(|_| thought.clone()));
    let server = LocalServer::start(script);
    let broker = local_broker("local-thought-only", server.port);
    let error = ready_cell(&broker)
        .run_task(
            hatchling_agent::PromptKind::Chat,
            String::from("tidy up"),
            local_provider(server.port),
            10,
        )
        .unwrap_err();
    assert!(matches!(error, Error::ModelThoughtOnly(_)), "got {error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::ModelThoughtOnly));
}

/// A model whose call isn't JSON is told so, none of it is run, and the run
/// goes on (#1062); one that only sends such calls is stopped.
#[test]
fn a_call_that_isnt_json_is_told_and_the_run_goes_on() {
    let broken = || {
        json!({"choices": [{"message": {"role": "assistant", "content": null, "tool_calls": [
            {"id": "c", "type": "function", "function": {"name": "skill_invoke", "arguments": "{\"a\":"}},
        ]}}]})
        .to_string()
    };
    let server = LocalServer::start(vec![probe_reply(), broken(), text_reply("done")]);
    let (status, answer, errors) = run_binary("local-broken-call", server.port, &[]);
    assert_eq!((status, answer.as_str()), (Some(0), "done"), "{errors}");
    let seen = server.seen();
    let told = seen
        .last()
        .unwrap()
        .body
        .get("messages")
        .unwrap()
        .to_string();
    assert!(told.contains("not valid JSON"), "{told}");
    assert!(told.contains("Nothing in this batch ran"), "{told}");

    let mut script = vec![probe_reply()];
    script.extend((0..=hatchling_loop::CONTRACT_SLIPS).map(|_| broken()));
    let server = LocalServer::start(script);
    let (status, _, errors) = run_binary("local-broken-calls", server.port, &[]);
    let misused = i32::from(RunFailure::ToolsMisused.code());
    assert_eq!(status, Some(misused), "{errors}");
}

/// A model that keeps calling a tool it wasn't offered is stopped, and
/// the run says so by its exit status; one that stops answering midway
/// is a model failure. Neither is a plain loop failure.
#[test]
fn a_model_misusing_tools_or_failing_midway_is_named() {
    let unknown = || tool_call_reply("delete_everything", &json!({}));
    let mut script = vec![probe_reply()];
    script.extend((0..=hatchling_loop::CONTRACT_SLIPS).map(|_| unknown()));
    let server = LocalServer::start(script);
    let broker = local_broker("local-misused", server.port);
    let error = ready_cell(&broker)
        .run_task(
            hatchling_agent::PromptKind::Chat,
            String::from("tidy up"),
            local_provider(server.port),
            10,
        )
        .unwrap_err();
    assert!(matches!(error, Error::ToolsMisused(_)), "got {error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::ToolsMisused));
    assert_eq!(
        error.to_string(),
        "agent loop failed: unknown tool: delete_everything"
    );

    let server = LocalServer::start(vec![probe_reply(), String::from("not a model's answer")]);
    let broker = local_broker("local-midway", server.port);
    let error = ready_cell(&broker)
        .run_task(
            hatchling_agent::PromptKind::Chat,
            String::from("tidy up"),
            local_provider(server.port),
            10,
        )
        .unwrap_err();
    assert!(matches!(error, Error::ModelFailed(_)), "got {error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::ModelUnavailable));

    // A model that says nothing, every time it's asked: the server is
    // there, and the person is told the model, not the server, failed.
    let mut script = vec![probe_reply()];
    script.extend(
        (0..hatchling_model::ATTEMPTS).map(|_| {
            json!({"choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": ""}}]}).to_string()
        }),
    );
    let server = LocalServer::start(script);
    let broker = local_broker("local-silent", server.port);
    let error = ready_cell(&broker)
        .run_task(
            hatchling_agent::PromptKind::Chat,
            String::from("tidy up"),
            local_provider(server.port),
            10,
        )
        .unwrap_err();
    assert!(matches!(error, Error::ModelSilent(_)), "got {error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::ModelSilent));

    // A reply the server stopped at its window: the thinking model's
    // failure with Ollama's default context.
    let cut = json!({"choices": [{"finish_reason": "length", "message": {"role": "assistant", "content": "Let me think"}}]});
    let server = LocalServer::start(vec![probe_reply(), cut.to_string()]);
    let broker = local_broker("local-cut-off", server.port);
    let error = ready_cell(&broker)
        .run_task(
            hatchling_agent::PromptKind::Chat,
            String::from("tidy up"),
            local_provider(server.port),
            10,
        )
        .unwrap_err();
    assert!(matches!(error, Error::ModelCutOff(_)), "got {error:?}");
    assert_eq!(error.run_failure(), Some(RunFailure::OutOfRoom));
}

/// A run told its model passed the probe doesn't ask it again: its first
/// request is the task, with `max_tokens` as the probe that passed carried
/// it (WO-061). A run told nothing asks first.
#[test]
fn a_run_told_its_model_passed_asks_no_probe() {
    for (probed, bounded) in [(Some(true), true), (Some(false), false)] {
        let server = LocalServer::start(vec![text_reply("no probe")]);
        let broker = local_broker("probed", server.port);
        let cell = ready_cell_with(
            &broker,
            hatchling_core::ModelReasoning::ProviderDefault,
            probed,
        );
        let result = cell
            .run_task(
                hatchling_agent::PromptKind::Worker,
                String::from("hello"),
                local_provider(server.port),
                2,
            )
            .unwrap();
        assert_eq!(result.answer, "no probe");
        let seen = server.seen();
        assert_eq!(seen.len(), 1, "{probed:?}");
        let first = seen.first().unwrap();
        assert!(!is_probe(first), "{probed:?}");
        assert_eq!(
            first.body.get("max_tokens").is_some(),
            bounded,
            "{probed:?}"
        );
    }
    let server = LocalServer::start(vec![probe_reply(), text_reply("asked")]);
    let broker = local_broker("unprobed", server.port);
    let cell = ready_cell_with(
        &broker,
        hatchling_core::ModelReasoning::ProviderDefault,
        None,
    );
    cell.run_task(
        hatchling_agent::PromptKind::Worker,
        String::from("hello"),
        local_provider(server.port),
        2,
    )
    .unwrap();
    assert!(
        is_probe(server.seen().first().unwrap()),
        "told nothing, it asks"
    );
}

#[test]
fn run_task_applies_disabled_thinking_to_the_probe_and_task_through_egress() {
    let server = LocalServer::start(vec![probe_reply(), text_reply("thinking disabled")]);
    let broker = local_broker("thinking-disabled", server.port);
    let cell = ready_cell_with_reasoning(&broker, hatchling_core::ModelReasoning::Disabled);
    let result = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("hello"),
            local_provider(server.port),
            2,
        )
        .unwrap();
    assert_eq!(result.answer, "thinking disabled");
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert!(is_probe(seen.first().unwrap()));
    assert!(!is_probe(seen.get(1).unwrap()));
    for request in &seen {
        assert_eq!(
            request.body.get("reasoning"),
            Some(&json!({"enabled": false, "effort": "none"}))
        );
        assert!(
            request
                .head
                .starts_with("POST /v1/chat/completions HTTP/1.1\r\n")
        );
    }
}

/// `request` is a Messages call as the provider makes one to the server on
/// `port`: the reviewed API version, no credential, streamed, bounded and
/// unforced (WO-066).
fn assert_a_messages_request(request: &Seen, port: u16) {
    assert!(
        request.head.starts_with(&format!(
            "POST /v1/messages HTTP/1.1\r\nHost: localhost:{port}\r\n"
        )),
        "{}",
        request.head
    );
    let head = request.head.to_ascii_lowercase();
    assert!(
        head.contains(&format!(
            "\r\nanthropic-version: {}\r\n",
            hatchling_core::messages_stream::ANTHROPIC_VERSION
        )),
        "{head}"
    );
    // Keyless: no credential travels, in either header.
    assert!(!head.contains("authorization") && !head.contains("x-api-key"));
    assert_eq!(request.body.get("model"), Some(&json!("local-model")));
    assert_eq!(request.body.get("stream"), Some(&json!(true)));
    assert!(request.body.get("max_tokens").is_some());
    assert!(request.body.get("tool_choice").is_none(), "nothing forced");
}

/// WO-066's acceptance: a worker's run on the Messages provider, as
/// [`runs_over_the_messages_api`].
#[test]
fn a_task_runs_end_to_end_over_the_messages_api() {
    runs_over_the_messages_api("local-messages", false);
}

/// The same of a chat's run, with a chat's own prompt.
#[test]
fn a_chat_runs_end_to_end_over_the_messages_api() {
    runs_over_the_messages_api("local-messages-chat", true);
}

/// A run on the Messages provider, a chat's when `chat`, end to end through
/// the real broker's egress proxy to a stand-in Messages server. It calls
/// two tools at once, sends its thinking back unchanged with the calls'
/// own ids, answers both calls first in the next message, and answers.
fn runs_over_the_messages_api(name: &str, chat: bool) {
    let skill = json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""});
    let thinking =
        json!({"type": "thinking", "thinking": "Two at once.", "signature": "sig-local-1"});
    let server = LocalServer::start(vec![
        messages_probe_reply(),
        messages_reply(
            &[
                thinking.clone(),
                messages_call("toolu_a", "skill_invoke", &skill),
                messages_call("toolu_b", "skill_invoke", &skill),
            ],
            "tool_use",
        ),
        messages_reply(
            &[json!({"type": "text", "text": "Both refused."})],
            "end_turn",
        ),
    ]);
    let broker = local_broker(name, server.port);
    let cell = ready_cell_as(&broker, |config| {
        config.model_api = hatchling_core::ModelApi::Messages;
        config.run_chat = chat;
    });
    let result = run(&cell, "call out twice", server.port);
    assert_eq!(result.answer, "Both refused.");

    let seen = server.seen();
    assert_eq!(seen.len(), 3, "the probe, then two model turns");
    for request in &seen {
        assert_a_messages_request(request, server.port);
    }
    assert_eq!(
        seen.first()
            .and_then(|probe| probe.body.pointer("/tools/0/name"))
            .and_then(Value::as_str),
        Some(PROBE_TOOL)
    );
    let last = seen.get(2).unwrap();
    assert_eq!(is_a_chats(&last.body, "/system/0/text"), chat);
    let messages = last.body.get("messages").and_then(Value::as_array).unwrap();
    let turn = messages
        .iter()
        .position(|message| message.get("role") == Some(&json!("assistant")))
        .unwrap();
    let content = |at: usize| {
        messages
            .get(at)
            .and_then(|message| message.get("content"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let said = content(turn);
    assert_eq!(
        said.first(),
        Some(&thinking),
        "thinking goes back unchanged"
    );
    let ids = |blocks: &[Value], key: &str| {
        blocks
            .iter()
            .filter_map(|block| block.get(key).and_then(Value::as_str).map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&said, "id"), ["toolu_a", "toolu_b"]);
    let results = content(turn + 1);
    assert_eq!(ids(&results, "tool_use_id"), ["toolu_a", "toolu_b"]);
    for result in &results {
        assert_eq!(result.get("type"), Some(&json!("tool_result")));
        assert_eq!(result.get("is_error"), Some(&json!(true)), "{result}");
    }
}

/// Whether `body`, its system prompt at `system`, is a chat's: only a chat
/// is told its owner can send more while it works.
fn is_a_chats(body: &Value, system: &str) -> bool {
    body.pointer(system)
        .and_then(Value::as_str)
        .is_some_and(|text| text.contains(hatchling_agent::chat::NOTE))
}

/// A chat that carries on a run that stopped, with no exchange before it,
/// has the broker's record of that run first, in the agent's role. Over the
/// Messages API a line comes before it, so the person's turn is the first
/// (WO-066).
#[test]
fn a_chat_after_a_stopped_run_opens_with_the_persons_turn_over_the_messages_api() {
    let server = LocalServer::start(vec![messages_reply(
        &[json!({"type": "text", "text": "Done."})],
        "end_turn",
    )]);
    let broker = local_broker("local-messages-carried", server.port);
    let cell = ready_cell_as(&broker, |config| {
        config.model_api = hatchling_core::ModelApi::Messages;
        config.model_probed = Some(true);
        config.run_chat = true;
        config.run_records = vec![hatchling_core::run_record::RunRecord::new("run-1")];
    });
    assert_eq!(run(&cell, "go on", server.port).answer, "Done.");
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    let messages = seen
        .first()
        .and_then(|task| task.body.get("messages"))
        .and_then(Value::as_array)
        .unwrap();
    let roles: Vec<_> = messages
        .iter()
        .filter_map(|message| message.get("role").and_then(Value::as_str))
        .collect();
    assert_eq!(roles, ["user", "assistant", "user"]);
    assert_eq!(
        messages.first().and_then(|line| line.get("content")),
        Some(&json!([{"type": "text", "text": "[Earlier in this conversation]"}]))
    );
    let text = |at: usize, block: &str| {
        messages
            .get(at)
            .and_then(|message| message.pointer(block))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    assert!(text(1, "/content/0/text").starts_with("<run_record>"));
    assert_eq!(text(2, "/content/0/text"), "go on");
}

/// Tokens read from the prompt cache show on a run's second call and not on
/// its first, as the server's `cache_read_input_tokens` says (WO-066), and
/// the second sends all the first did, unchanged, which is what a cache
/// reads.
#[test]
fn a_runs_second_messages_call_shows_what_it_read_from_the_cache() {
    let skill = json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""});
    let server = LocalServer::start(vec![
        messages_reply_of(
            &[messages_call("toolu_a", "skill_invoke", &skill)],
            "tool_use",
            &json!({"input_tokens": 20, "cache_creation_input_tokens": 4000,
                    "cache_read_input_tokens": 0, "output_tokens": 8}),
        ),
        messages_reply_of(
            &[json!({"type": "text", "text": "Refused."})],
            "end_turn",
            &json!({"input_tokens": 30, "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 3900, "output_tokens": 5}),
        ),
    ]);
    let usage = Scratch::new(
        std::env::temp_dir().join(format!("hatchling-messages-cache-{}", std::process::id())),
    );
    let broker = counting_broker("local-messages-cache", server.port, &usage);
    let cell = ready_cell_as(&broker, |config| {
        config.model_api = hatchling_core::ModelApi::Messages;
        config.model_probed = Some(true);
    });
    assert_eq!(run(&cell, "call out", server.port).answer, "Refused.");
    // The session is over, and all it counted is written.
    drop(cell);
    drop(broker);

    let calls = counted(&usage);
    let said = |key: &str| -> Vec<Option<u64>> {
        calls
            .iter()
            .map(|call| call.get(key).and_then(Value::as_u64))
            .collect()
    };
    assert_eq!(said("cache_read"), [None, Some(3900)], "{calls:?}");
    assert_eq!(said("in"), [Some(4020), Some(3930)], "{calls:?}");

    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    let sent = |at: usize, key: &str| seen.get(at).and_then(|call| call.body.get(key)).unwrap();
    for key in ["system", "tools"] {
        assert_eq!(sent(0, key), sent(1, key), "{key}");
    }
    let turns = |at| sent(at, "messages").as_array().unwrap();
    assert!(turns(1).len() > turns(0).len() && turns(1).starts_with(turns(0)));
}

/// The model calls counted in `usage`, in the order they were answered.
fn counted(usage: &Path) -> Vec<Value> {
    let mut days: Vec<_> = std::fs::read_dir(usage)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "jsonl"))
        .collect();
    days.sort();
    days.iter()
        .flat_map(|day| {
            let lines = std::fs::read_to_string(day).unwrap();
            lines
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect::<Vec<Value>>()
        })
        .collect()
}

/// A run's key goes to its own destination as a bearer token and to no
/// other (WO-066), end to end: the broker puts it in on the way to a
/// stand-in Messages server, and what the run was given in its place is
/// refused for another destination it may reach, which hears nothing.
#[test]
fn a_messages_runs_key_goes_to_its_own_server_and_no_other() {
    let server = LocalServer::start(vec![messages_reply(
        &[json!({"type": "text", "text": "Done."})],
        "end_turn",
    )]);
    // It would answer, so a call that reached it wouldn't wait.
    let other = LocalServer::start(vec![text_reply("reached")]);
    let ports = [server.port, other.port];
    let [own, elsewhere] = ports.map(|port| format!("localhost:{port}"));
    let broker = FixtureBroker::spawn(
        "local-messages-key",
        BrokerBehavior::EgressRun {
            allowlist: format!("local:{own},local:{elsewhere}"),
            grants: vec![own.clone(), elsewhere.clone()],
            run_tokens: None,
            usage: PathBuf::new(),
            secrets: ports
                .iter()
                .zip(["key-own-zq7", "key-other-zq8"])
                .map(|(port, key)| (format!("egress-localhost-{port}"), key))
                .collect(),
        },
    )
    .unwrap();
    let cell = ready_cell_as(&broker, |config| {
        config.model_api = hatchling_core::ModelApi::Messages;
        config.model_probed = Some(true);
    });
    assert_eq!(run(&cell, "say done", server.port).answer, "Done.");
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    let sent = seen.first().unwrap();
    assert!(sent.head.starts_with("POST /v1/messages HTTP/1.1\r\n"));
    let carried: Vec<_> = sent
        .head
        .lines()
        .filter(|line| {
            let line = line.to_ascii_lowercase();
            line.starts_with("authorization:") || line.starts_with("x-api-key:")
        })
        .collect();
    assert_eq!(carried, ["Authorization: Bearer key-own-zq7"]);
    assert!(!sent.body.to_string().contains("key-own-zq7"));

    let surrogate = cell.egress_mint_surrogate(&own, 60).unwrap();
    let refused = cell.egress_request(
        &surrogate,
        "POST",
        &elsewhere,
        "/v1/messages",
        vec![(
            String::from("anthropic-version"),
            String::from(hatchling_core::messages_stream::ANTHROPIC_VERSION),
        )],
        &serde_json::to_vec(&sent.body).unwrap(),
    );
    assert!(
        matches!(refused, Err(Error::EgressDenied { .. })),
        "the key went to another server"
    );
    assert!(other.seen().is_empty(), "the other server was reached");
}

/// A model that declines mid-run is said as declining (WO-066), and isn't
/// asked again.
#[test]
fn a_model_that_declines_over_messages_is_said_as_declining() {
    let server = LocalServer::start(vec![messages_probe_reply(), messages_reply(&[], "refusal")]);
    let broker = local_broker("local-messages-declined", server.port);
    let cell = ready_cell_speaking(
        &broker,
        hatchling_core::ModelApi::Messages,
        None,
        hatchling_core::ModelReasoning::ProviderDefault,
    );
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("call out"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert_eq!(
        error.run_failure(),
        Some(RunFailure::ModelDeclined),
        "{error}"
    );
    assert_eq!(server.seen().len(), 2, "not asked again");
}

/// A Messages run told its model passed the probe asks none (WO-061): its
/// first request is the task's.
#[test]
fn a_messages_run_told_its_model_passed_asks_no_probe() {
    let server = LocalServer::start(vec![messages_reply(
        &[json!({"type": "text", "text": "Done."})],
        "end_turn",
    )]);
    let broker = local_broker("local-messages-probed", server.port);
    let cell = ready_cell_speaking(
        &broker,
        hatchling_core::ModelApi::Messages,
        Some(true),
        hatchling_core::ModelReasoning::ProviderDefault,
    );
    let result = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("say done"),
            local_provider(server.port),
            5,
        )
        .unwrap();
    assert_eq!(result.answer, "Done.");
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    assert_ne!(
        seen.first()
            .and_then(|task| task.body.pointer("/tools/0/name"))
            .and_then(Value::as_str),
        Some(PROBE_TOOL)
    );
}

/// `request` is a Responses call as the provider makes one to the server
/// on `port`: no credential, nothing kept on the server's side, streamed,
/// bounded and unforced (WO-066).
fn assert_a_responses_request(request: &Seen, port: u16) {
    assert!(
        request.head.starts_with(&format!(
            "POST /v1/responses HTTP/1.1\r\nHost: localhost:{port}\r\n"
        )),
        "{}",
        request.head
    );
    let head = request.head.to_ascii_lowercase();
    // Keyless: no credential travels, in either header.
    assert!(!head.contains("authorization") && !head.contains("x-api-key"));
    assert!(!head.contains("anthropic-version"));
    assert_eq!(request.body.get("model"), Some(&json!("local-model")));
    assert_eq!(request.body.get("store"), Some(&json!(false)));
    assert_eq!(request.body.get("stream"), Some(&json!(true)));
    assert_eq!(
        request.body.get("include"),
        Some(&json!(["reasoning.encrypted_content"]))
    );
    assert!(request.body.get("max_output_tokens").is_some());
    for kept in [
        "previous_response_id",
        "conversation",
        "prompt",
        "background",
        "tool_choice",
    ] {
        assert!(request.body.get(kept).is_none(), "{kept}");
    }
}

/// WO-066's acceptance: a worker's run on the Responses provider, as
/// [`runs_over_the_responses_api`].
#[test]
fn a_task_runs_end_to_end_over_the_responses_api() {
    runs_over_the_responses_api("local-responses", false);
}

/// The same of a chat's run, with a chat's own prompt.
#[test]
fn a_chat_runs_end_to_end_over_the_responses_api() {
    runs_over_the_responses_api("local-responses-chat", true);
}

/// A run on the Responses provider, a chat's when `chat`, end to end
/// through the real broker's egress proxy (and its request policy) to a
/// stand-in Responses server. It calls two tools at once with reasoning
/// on, sends its sealed reasoning back unchanged with the calls' own call
/// ids, answers both calls right after them, and answers.
fn runs_over_the_responses_api(name: &str, chat: bool) {
    let skill = json!({"skill": "ghost@1.0.0", "capability": "run", "input": ""});
    let reasoning = json!({"type": "reasoning", "id": "rs_local", "summary": [],
                           "encrypted_content": "gAAAA-sealed-by-the-server"});
    let server = LocalServer::start(vec![
        responses_probe_reply(),
        responses_reply(
            &[
                reasoning.clone(),
                responses_call("call_a", "skill_invoke", &skill),
                responses_call("call_b", "skill_invoke", &skill),
            ],
            "completed",
            None,
        ),
        responses_reply(&[responses_message("Both refused.")], "completed", None),
    ]);
    let broker = local_broker(name, server.port);
    let cell = ready_cell_as(&broker, |config| {
        config.model_api = hatchling_core::ModelApi::Responses;
        config.run_chat = chat;
    });
    let result = run(&cell, "call out twice", server.port);
    assert_eq!(result.answer, "Both refused.");

    let seen = server.seen();
    assert_eq!(seen.len(), 3, "the probe, then two model turns");
    for request in &seen {
        assert_a_responses_request(request, server.port);
        assert_eq!(
            request.body.pointer("/reasoning/effort"),
            Some(&json!("high")),
            "reasoning is on"
        );
    }
    assert_eq!(
        seen.first()
            .and_then(|probe| probe.body.pointer("/tools/0/name"))
            .and_then(Value::as_str),
        Some(PROBE_TOOL)
    );
    let last = seen.get(2).unwrap();
    assert_eq!(is_a_chats(&last.body, "/instructions"), chat);
    let input = last
        .body
        .get("input")
        .and_then(Value::as_array)
        .cloned()
        .unwrap();
    let turn = input
        .iter()
        .position(|item| item.get("type") == Some(&json!("reasoning")))
        .unwrap();
    assert_eq!(
        input.get(turn),
        Some(&reasoning),
        "reasoning goes back unchanged"
    );
    let field = |at: usize, key: &str| {
        input
            .get(at)
            .and_then(|item| item.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    for (at, kind, call_id) in [
        (1, "function_call", "call_a"),
        (2, "function_call", "call_b"),
        (3, "function_call_output", "call_a"),
        (4, "function_call_output", "call_b"),
    ] {
        assert_eq!(field(turn + at, "type").as_deref(), Some(kind), "{at}");
        assert_eq!(
            field(turn + at, "call_id").as_deref(),
            Some(call_id),
            "{at}"
        );
    }
}

/// A model that declines mid-run over Responses is said as declining
/// (WO-066), and isn't asked again.
#[test]
fn a_model_that_declines_over_responses_is_said_as_declining() {
    let refusal = json!({"type": "message", "id": "msg_local", "role": "assistant",
                         "status": "completed",
                         "content": [{"type": "refusal", "refusal": "I can't help with that."}]});
    let server = LocalServer::start(vec![
        responses_probe_reply(),
        responses_reply(&[refusal], "completed", None),
    ]);
    let broker = local_broker("local-responses-declined", server.port);
    let cell = ready_cell_speaking(
        &broker,
        hatchling_core::ModelApi::Responses,
        None,
        hatchling_core::ModelReasoning::ProviderDefault,
    );
    let error = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("call out"),
            local_provider(server.port),
            5,
        )
        .unwrap_err();
    assert_eq!(
        error.run_failure(),
        Some(RunFailure::ModelDeclined),
        "{error}"
    );
    assert_eq!(server.seen().len(), 2, "not asked again");
}

/// A Responses run told its model passed asks no probe (WO-066), with
/// thinking off: its one request is the task's, at effort `none`.
#[test]
fn a_responses_run_told_its_model_passed_asks_no_probe() {
    let server = LocalServer::start(vec![responses_reply(
        &[responses_message("Done.")],
        "completed",
        None,
    )]);
    let broker = local_broker("local-responses-probed", server.port);
    let cell = ready_cell_speaking(
        &broker,
        hatchling_core::ModelApi::Responses,
        Some(true),
        hatchling_core::ModelReasoning::Disabled,
    );
    let result = cell
        .run_task(
            hatchling_agent::PromptKind::Worker,
            String::from("say done"),
            local_provider(server.port),
            5,
        )
        .unwrap();
    assert_eq!(result.answer, "Done.");
    let seen = server.seen();
    assert_eq!(seen.len(), 1);
    let task = seen.first().unwrap();
    assert_a_responses_request(task, server.port);
    assert_ne!(
        task.body.pointer("/tools/0/name").and_then(Value::as_str),
        Some(PROBE_TOOL)
    );
    assert_eq!(task.body.pointer("/reasoning/effort"), Some(&json!("none")));
}
