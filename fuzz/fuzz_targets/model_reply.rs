//! A model's chat-completions reply, as the provider reads it
//! (`hatchling-model/src/provider.rs`).
//!
//! Checked: no panic; read the same way twice; tool calls and content are
//! one reading, never both: a reply whose message has tool calls is never
//! read as its text.
#![no_main]

use hatchling_model::provider::fuzz_parse_reply;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let read = fuzz_parse_reply(data);
    assert_eq!(
        format!("{read:?}"),
        format!("{:?}", fuzz_parse_reply(data)),
        "a reply is read the same way twice"
    );
    let calls = serde_json::from_slice::<serde_json::Value>(data)
        .ok()
        .and_then(|reply| {
            reply
                .pointer("/choices/0/message/tool_calls")
                .and_then(serde_json::Value::as_array)
                .map(|calls| !calls.is_empty())
        })
        .unwrap_or(false);
    if calls {
        assert!(
            !matches!(read, Ok(hatchling_loop::ModelAction::Text(_))),
            "tool calls read as the reply's text"
        );
    }
});
