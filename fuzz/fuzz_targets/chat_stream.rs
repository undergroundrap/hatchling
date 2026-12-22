//! A chat-completions reply sent as events, put back together
//! (`hatchling-core/src/chat_stream.rs`): the agent reads what comes of it,
//! and the egress authority looks in it for a credential.
//!
//! Checked: no panic; put together the same way twice; a comment between
//! events and lines that end in a carriage return change nothing; no more
//! calls than the bound; and the reply, sent as one event, is the same reply.
//! A reply with a decimal number in it is left out of the last: `serde_json`
//! may read one it wrote as its neighbour, one bit away.
#![no_main]

use hatchling_core::chat_stream::{MAX_STREAMED_TOOL_CALLS, assemble};
use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};

/// The whole `reply` as a stream of one event.
fn as_one_event(reply: &Value) -> Vec<u8> {
    let mut chunk = reply.clone();
    let mut delta = reply["choices"][0]["message"].clone();
    if let Some(calls) = delta.get_mut("tool_calls").and_then(Value::as_array_mut) {
        for (index, call) in calls.iter_mut().enumerate() {
            call["index"] = json!(index);
        }
    }
    chunk["choices"] = json!([{
        "index": 0,
        "delta": delta,
        "finish_reason": reply["choices"][0]["finish_reason"],
    }]);
    format!("data: {chunk}\n\ndata: [DONE]\n\n").into_bytes()
}

/// Whether a number in `value` isn't a whole one.
fn has_decimals(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.is_f64(),
        Value::Array(values) => values.iter().any(has_decimals),
        Value::Object(fields) => fields.values().any(has_decimals),
        Value::Null | Value::Bool(_) | Value::String(_) => false,
    }
}

fuzz_target!(|data: &[u8]| {
    let read = assemble(data);
    assert_eq!(read, assemble(data), "it's put together the same way twice");
    let mut commented = b": a comment\n\n".to_vec();
    commented.extend_from_slice(data);
    assert_eq!(read, assemble(&commented), "a comment says nothing");
    if !data.contains(&b'\r') {
        let text = String::from_utf8_lossy(data).replace('\n', "\r\n");
        assert_eq!(read, assemble(text.as_bytes()), "either line end is one");
    }
    let Ok(reply) = &read else {
        return;
    };
    let calls = reply["choices"][0]["message"]["tool_calls"]
        .as_array()
        .map_or(0, Vec::len);
    assert!(calls <= MAX_STREAMED_TOOL_CALLS, "{calls} calls");
    if has_decimals(reply) {
        return;
    }
    assert_eq!(
        read,
        assemble(&as_one_event(reply)),
        "the reply sent whole is the same reply"
    );
});
