//! A model's Responses reply, as the provider reads it, streamed or not
//! (`hatchling-model/src/responses.rs`).
//!
//! Checked: no panic; read the same way twice; each tool call in the turn
//! kept to send back is one the loop runs, with an id of its own, and a
//! turn with one is never read as text; and the turn kept reads as the same
//! action and the same turn when it comes back.
#![no_main]

use std::collections::BTreeSet;

use hatchling_loop::ModelAction;
use hatchling_model::responses::{fuzz_parse_reply, fuzz_parse_turn};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|data: &[u8]| {
    let read = fuzz_parse_reply(data);
    assert_eq!(
        format!("{read:?}"),
        format!("{:?}", fuzz_parse_reply(data)),
        "a reply is read the same way twice"
    );
    let Ok((action, turn)) = &read else {
        return;
    };
    let kept: Vec<&Value> = turn
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("function_call"))
        .collect();
    let ids: BTreeSet<&str> = kept
        .iter()
        .filter_map(|call| call.get("call_id").and_then(Value::as_str))
        .collect();
    assert_eq!(ids.len(), kept.len(), "each call has an id of its own");
    let run = match action {
        ModelAction::ToolCalls(calls) => calls.len(),
        ModelAction::Text(_) => 0,
    };
    assert_eq!(run, kept.len(), "the calls kept are the calls run");
    assert_eq!(
        format!("{read:?}"),
        format!("{:?}", fuzz_parse_turn(turn)),
        "the turn kept is read as the reply was"
    );
});
