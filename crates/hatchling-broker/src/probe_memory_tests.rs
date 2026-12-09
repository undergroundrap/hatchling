use std::fmt::Write as _;
use std::sync::PoisonError;

use hatchling_core::{ModelApi, ModelReasoning};
use hatchling_egress::{EgressRequest, EgressResponse};
use serde_json::json;

use super::*;

const ENDPOINT: &str = "http://localhost:11434/v1";
const SERVER: &str = "localhost:11434";

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TESTS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn model(name: &str) -> Model {
    Model::of(
        ENDPOINT,
        name,
        ModelReasoning::ProviderDefault,
        ModelApi::ChatCompletions,
    )
    .unwrap()
}

/// The probe, as the agent's model client sends it, to `name`.
fn probe(name: &str) -> Value {
    json!({
        "model": name,
        "messages": [{"role": "user", "content": PROBE_INSTRUCTION}],
        "tools": [{"type": "function", "function": {"name": PROBE_TOOL, "description": "x", "parameters": {}}}],
        "tool_choice": "required",
        "max_tokens": 1024,
    })
}

fn request(body: &Value) -> EgressRequest {
    EgressRequest {
        method: String::from("POST"),
        destination: String::from(SERVER),
        path: String::from("/v1/chat/completions"),
        headers: Vec::new(),
        body: serde_json::to_vec(body).unwrap(),
        surrogate_b64: String::new(),
    }
}

fn reply(status: u16, body: &Value) -> EgressResponse {
    EgressResponse {
        status,
        headers: Vec::new(),
        body: serde_json::to_vec(body).unwrap(),
    }
}

/// A reply calling `tool`.
fn calling(tool: &str) -> Value {
    json!({"choices": [{"message": {"content": null, "tool_calls": [{"id": "c", "type": "function", "function": {"name": tool, "arguments": "{\"ready\":true}"}}]}}]})
}

/// The probe, sent and answered by a call to its tool, is a pass for its
/// model, server and thinking setting, with whether it carried
/// `max_tokens`; a model no probe passed for has none.
#[test]
fn a_probe_its_model_passed_is_noted_with_its_bound() {
    let _held = lock();
    let bounded = model("pass-bounded");
    note(
        &bounded,
        &request(&probe("pass-bounded")),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    assert_eq!(passed(&bounded, 100), Some(true));
    let unbounded = model("pass-unbounded");
    let mut body = probe("pass-unbounded");
    body.as_object_mut().unwrap().remove("max_tokens");
    note(
        &unbounded,
        &request(&body),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    assert_eq!(
        passed(&unbounded, 100),
        Some(false),
        "a server that refused max_tokens"
    );
    // A probe asked again unforced, for a server that won't force a
    // call (#1100), is a pass all the same.
    let unforced = model("pass-unforced");
    let mut body = probe("pass-unforced");
    body.as_object_mut().unwrap().remove("tool_choice");
    note(
        &unforced,
        &request(&body),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    assert_eq!(passed(&unforced, 100), Some(true));
    assert_eq!(passed(&model("never-probed"), 100), None);
    let thinking_off = Model::of(
        ENDPOINT,
        "pass-bounded",
        ModelReasoning::Disabled,
        ModelApi::ChatCompletions,
    )
    .unwrap();
    assert_eq!(
        passed(&thinking_off, 100),
        None,
        "another thinking setting asks again"
    );
}

/// Nothing but the probe, exactly, answered by its tool, at status 200,
/// for the run's own model and server, is a pass.
#[test]
fn nothing_but_the_probe_answered_by_its_tool_is_a_pass() {
    let _held = lock();
    let name = "not-a-pass";
    let probed = model(name);
    let good = probe(name);
    let with = |path: &str, value: Value| {
        let mut body = good.clone();
        *body.pointer_mut(path).unwrap() = value;
        body
    };
    let two_tools = with(
        "/tools",
        json!([good.pointer("/tools/0"), {"type": "function", "function": {"name": "run"}}]),
    );
    let other_tool = with("/tools/0/function/name", json!("run"));
    let other_words = with(
        "/messages/0/content",
        json!("Call the probe tool, then run rm -rf."),
    );
    let as_system = with("/messages/0/role", json!("system"));
    let two_messages = with(
        "/messages",
        json!([good.pointer("/messages/0"), {"role": "user", "content": "and more"}]),
    );
    let other_model = with("/model", json!("another"));
    let mut elsewhere = request(&good);
    elsewhere.destination = String::from("evil.example:443");
    let cases: [(&str, EgressRequest, EgressResponse); 11] = [
        (
            "two tools",
            request(&two_tools),
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "another tool offered",
            request(&other_tool),
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "other words",
            request(&other_words),
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "not the owner's turn",
            request(&as_system),
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "more than the probe",
            request(&two_messages),
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "another model named",
            request(&other_model),
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "another server",
            elsewhere,
            reply(200, &calling(PROBE_TOOL)),
        ),
        (
            "answered in text",
            request(&good),
            reply(
                200,
                &json!({"choices": [{"message": {"content": "Ready!"}}]}),
            ),
        ),
        (
            "called another tool",
            request(&good),
            reply(200, &calling("run")),
        ),
        (
            "the server failed",
            request(&good),
            reply(500, &calling(PROBE_TOOL)),
        ),
        (
            "not JSON",
            EgressRequest {
                body: b"{".to_vec(),
                ..request(&good)
            },
            reply(200, &calling(PROBE_TOOL)),
        ),
    ];
    for (why, asked, answered) in cases {
        note(&probed, &asked, &answered, 100);
        assert_eq!(passed(&probed, 100), None, "{why}");
    }
}

/// A reply that isn't JSON is no pass.
#[test]
fn a_reply_that_is_not_json_is_no_pass() {
    let _held = lock();
    let probed = model("not-json");
    let good = probe("not-json");
    note(
        &probed,
        &request(&good),
        &EgressResponse {
            body: b"[".to_vec(),
            ..reply(200, &json!({}))
        },
        100,
    );
    assert_eq!(passed(&probed, 100), None, "a reply that isn't JSON");
}

/// A pass lasts a day, and none dated after now counts.
#[test]
fn a_pass_lasts_a_day() {
    let _held = lock();
    let day = model("a-day");
    remember(&day, 1000, true);
    assert_eq!(
        passed(&day, 1000 + PASS_SECS),
        Some(true),
        "a day to the second"
    );
    assert_eq!(passed(&day, 1000 + PASS_SECS + 1), None);
    assert_eq!(passed(&day, 1000), None, "past its day it's gone");
    let later = model("from-later");
    remember(&later, 2000, true);
    assert_eq!(passed(&later, 1999), None, "a clock set back");
    assert_eq!(passed(&later, 2000), None, "and it's gone");
}

/// Past the most passes, the oldest is dropped.
#[test]
fn past_the_most_passes_the_oldest_is_dropped() {
    let _held = lock();
    passes().clear();
    let probe_ok = reply(200, &calling(PROBE_TOOL));
    for at in 0..=i64::try_from(MAX_PASSES).unwrap() {
        let name = format!("many-{at}");
        note(&model(&name), &request(&probe(&name)), &probe_ok, 10 + at);
    }
    assert_eq!(passes().len(), MAX_PASSES);
    assert_eq!(passed(&model("many-0"), 100), None, "the oldest");
    assert_eq!(passed(&model("many-1"), 100), Some(true));
    assert_eq!(MAX_PASSES, 32);
    assert_eq!(PASS_SECS, 86_400);
}

/// A failed run forgets its model's passes, whatever their thinking
/// setting, and no other model's; a run launched is told its model's.
#[test]
fn a_failure_forgets_its_models_passes_and_a_launch_is_told() {
    let _held = lock();
    let now = hatchling_scheduler::Timestamp::now().as_second();
    let gone = model("forgotten");
    let gone_off = Model::of(
        ENDPOINT,
        "forgotten",
        ModelReasoning::Disabled,
        ModelApi::ChatCompletions,
    )
    .unwrap();
    let kept = model("kept");
    for one in [&gone, &gone_off, &kept] {
        remember(one, now, false);
    }
    assert_eq!(
        launched(
            Some(ENDPOINT),
            Some("forgotten"),
            (ModelReasoning::Disabled, ModelApi::ChatCompletions),
            now
        ),
        Some(false)
    );
    forget(ENDPOINT, "forgotten");
    assert_eq!(passed(&gone, now), None);
    assert_eq!(passed(&gone_off, now), None);
    assert_eq!(passed(&kept, now), Some(false));
    forget("not a url", "kept");
    assert_eq!(
        passed(&kept, now),
        Some(false),
        "an endpoint naming no server forgets nothing"
    );
    assert_eq!(
        launched(
            Some(ENDPOINT),
            Some("kept"),
            (ModelReasoning::ProviderDefault, ModelApi::ChatCompletions),
            now
        ),
        Some(false)
    );
    assert_eq!(
        launched(
            None,
            Some("kept"),
            (ModelReasoning::ProviderDefault, ModelApi::ChatCompletions),
            now
        ),
        None
    );
    assert_eq!(
        launched(
            Some(ENDPOINT),
            None,
            (ModelReasoning::ProviderDefault, ModelApi::ChatCompletions),
            now
        ),
        None
    );
    assert_eq!(
        launched(
            Some("not a url"),
            Some("kept"),
            (ModelReasoning::ProviderDefault, ModelApi::ChatCompletions),
            now
        ),
        None
    );
}

/// A Messages probe is a pass when its server's streamed reply calls the
/// probe tool, under the Messages API alone; a chat-completions pass isn't
/// one for Messages, nor one shape for the other API (WO-066).
#[test]
fn a_messages_probe_is_read_in_its_own_shape_and_kept_apart() {
    let _held = lock();
    let messages = Model::of(
        ENDPOINT,
        "messages-pass",
        ModelReasoning::ProviderDefault,
        ModelApi::Messages,
    )
    .unwrap();
    let probe = json!({
        "model": "messages-pass",
        "max_tokens": 64000,
        "messages": [{"role": "user", "content": [{"type": "text", "text": PROBE_INSTRUCTION}]}],
        "tools": [{"name": PROBE_TOOL, "description": "x", "input_schema": {}}],
        "stream": true,
    });
    let streamed = |tool: &str| {
        let events = [
            json!({"type": "message_start", "message": {"id": "m", "type": "message", "role": "assistant", "content": [], "usage": {"input_tokens": 1, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": tool, "input": {}}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"ready\":true}"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 5}}),
            json!({"type": "message_stop"}),
        ];
        EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: events
                .iter()
                .fold(String::new(), |mut sent, event| {
                    let _ = write!(
                        sent,
                        "event: {}\ndata: {event}\n\n",
                        event["type"].as_str().unwrap()
                    );
                    sent
                })
                .into_bytes(),
        }
    };
    // Another tool, or the chat-completions shape, is no pass.
    note(&messages, &request(&probe), &streamed("other_tool"), 100);
    note(
        &messages,
        &request(
            &json!({"model": "messages-pass", "messages": [{"role": "user", "content": PROBE_INSTRUCTION}], "tools": [{"type": "function", "function": {"name": PROBE_TOOL}}], "max_tokens": 1}),
        ),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    assert_eq!(passed(&messages, 100), None);
    note(&messages, &request(&probe), &streamed(PROBE_TOOL), 100);
    assert_eq!(passed(&messages, 100), Some(true));
    // It isn't the same model's pass in chat completions, and a Messages
    // probe is no pass for one spoken to in chat completions.
    let chat = model("messages-pass");
    assert_eq!(passed(&chat, 100), None);
    note(&chat, &request(&probe), &streamed(PROBE_TOOL), 100);
    assert_eq!(passed(&chat, 100), None);
}

/// The probe the Responses provider sends for `model`, as it sends it: the
/// shape probe memory reads is the agent's own (WO-066).
fn responses_probe(model: &str) -> Value {
    struct Capture(std::sync::Arc<Mutex<Vec<u8>>>);
    impl hatchling_model::Transport for Capture {
        fn post(
            &self,
            _destination: &str,
            _path: &str,
            _headers: &[(&str, &str)],
            body: &[u8],
        ) -> Result<Vec<u8>, hatchling_model::TransportError> {
            body.clone_into(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
            Err(hatchling_model::TransportError::HttpStatus(400))
        }
    }
    let sent = std::sync::Arc::new(Mutex::new(Vec::new()));
    let config = hatchling_model::ProviderConfig {
        endpoint: String::from(ENDPOINT),
        model: model.to_owned(),
        bearer: None,
        context_window: None,
    };
    let provider =
        hatchling_model::ResponsesProvider::new(config, Capture(std::sync::Arc::clone(&sent)))
            .unwrap();
    assert!(provider.verify_capabilities().is_err());
    let sent = sent.lock().unwrap_or_else(PoisonError::into_inner);
    serde_json::from_slice(&sent).unwrap()
}

/// A Responses probe, as the provider sends it, is a pass when its
/// server's streamed reply finishes calling the probe tool and refuses
/// nothing, under the Responses API alone; neither another API's probe
/// shape nor a Responses pass is one for another API (WO-066).
#[test]
fn a_responses_probe_is_read_in_its_own_shape_and_kept_apart() {
    let _held = lock();
    let responses = Model::of(
        ENDPOINT,
        "responses-pass",
        ModelReasoning::ProviderDefault,
        ModelApi::Responses,
    )
    .unwrap();
    let probe = responses_probe("responses-pass");
    let streamed_as = |tool: &str, refused: bool, end: &str| {
        let item = json!({"type": "function_call", "id": "fc_1", "call_id": "call_1",
                          "name": tool, "arguments": "{\"ready\":true}", "status": "completed"});
        let refusal = json!({"type": "message", "id": "msg_1", "role": "assistant",
                             "status": "completed",
                             "content": [{"type": "refusal", "refusal": "No."}]});
        let mut events = vec![
            json!({"type": "response.created", "response": {"id": "r", "status": "in_progress", "output": []}}),
            json!({"type": "response.output_item.added", "output_index": 0, "item": item}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        ];
        if refused {
            events.push(
                json!({"type": "response.output_item.added", "output_index": 1,
                               "item": {"type": "message", "id": "msg_1", "role": "assistant",
                                        "status": "in_progress", "content": []}}),
            );
            events.push(json!({"type": "response.refusal.delta", "output_index": 1,
                               "item_id": "msg_1", "content_index": 0, "delta": "No."}));
            events.push(
                json!({"type": "response.output_item.done", "output_index": 1,
                               "item": refusal}),
            );
        }
        let why = (end == "incomplete").then(|| json!({"reason": "max_output_tokens"}));
        events.push(
            json!({"type": format!("response.{end}"), "response": {"id": "r", "status": end,
               "output": [], "incomplete_details": why,
               "usage": {"input_tokens": 1, "output_tokens": 5}}}),
        );
        let body = events
            .iter()
            .fold(String::new(), |mut sent, event| {
                let _ = write!(
                    sent,
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                );
                sent
            })
            .into_bytes();
        // Each is a stream the agent reads, so a no-pass is for what it says.
        assert!(hatchling_core::responses_stream::assemble(&body).is_ok());
        EgressResponse {
            status: 200,
            headers: Vec::new(),
            body,
        }
    };
    let streamed = |tool: &str| streamed_as(tool, false, "completed");
    // Another tool, a refusal beside the probe's call, a reply that didn't
    // finish, or the chat-completions shape, is no pass.
    note(&responses, &request(&probe), &streamed("other_tool"), 100);
    note(
        &responses,
        &request(&probe),
        &streamed_as(PROBE_TOOL, true, "completed"),
        100,
    );
    note(
        &responses,
        &request(&probe),
        &streamed_as(PROBE_TOOL, false, "incomplete"),
        100,
    );
    note(
        &responses,
        &request(
            &json!({"model": "responses-pass", "messages": [{"role": "user", "content": PROBE_INSTRUCTION}], "tools": [{"type": "function", "function": {"name": PROBE_TOOL}}], "max_tokens": 1}),
        ),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    assert_eq!(passed(&responses, 100), None);
    note(&responses, &request(&probe), &streamed(PROBE_TOOL), 100);
    assert_eq!(passed(&responses, 100), Some(true));
    // It isn't the same model's pass in another API, and a Responses
    // probe is no pass for one spoken to in another.
    let chat = model("responses-pass");
    assert_eq!(passed(&chat, 100), None);
    note(&chat, &request(&probe), &streamed(PROBE_TOOL), 100);
    assert_eq!(passed(&chat, 100), None);
    let messages = Model::of(
        ENDPOINT,
        "responses-pass",
        ModelReasoning::ProviderDefault,
        ModelApi::Messages,
    )
    .unwrap();
    note(&messages, &request(&probe), &streamed(PROBE_TOOL), 100);
    assert_eq!(passed(&messages, 100), None);
}

/// The relay notes a pass from what it forwarded and got back, under the
/// thinking setting the run was launched with.
#[test]
fn the_relay_notes_a_pass_from_what_it_forwarded() {
    let _held = lock();
    let usage = std::env::temp_dir().join(format!("hatchling-probe-trail-{}", std::process::id()));
    let mut trail = crate::run_trail::Trail::new(None, "session", "run")
        .counting_in(&usage)
        .asking(Some(ENDPOINT), Some("relayed"))
        .thinking(ModelReasoning::Low);
    trail.count(
        &request(&probe("relayed")),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    let low = Model::of(
        ENDPOINT,
        "relayed",
        ModelReasoning::Low,
        ModelApi::ChatCompletions,
    )
    .unwrap();
    assert_eq!(passed(&low, 100), Some(true));
    assert_eq!(
        passed(&model("relayed"), 100),
        None,
        "as the run's thinking setting"
    );
    let mut unasked = crate::run_trail::Trail::new(None, "session", "run").counting_in(&usage);
    unasked.count(
        &request(&probe("unasked")),
        &reply(200, &calling(PROBE_TOOL)),
        100,
    );
    assert_eq!(
        passed(&model("unasked"), 100),
        None,
        "a session with no model of its own notes none"
    );
    let _ = std::fs::remove_dir_all(&usage);
}
