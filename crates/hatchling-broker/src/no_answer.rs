//! A model's reply that came with success and holds an error in place of an
//! answer (#1444).
//!
//! A provider that streams its reply has said 200 before it knows whether
//! there will be one, and a relay such as `OpenRouter` says 200 before the
//! server it passes the call on to has answered. What goes wrong then comes as
//! an event, a limit on calls and a refused key among it. Such a reply doesn't
//! show that the provider takes calls, or the key.

use hatchling_core::chat_stream::THINKING_FIELDS;
use hatchling_model::stream::is_stream;
use serde_json::Value;

/// Whether `body`, a model's reply that came with success, holds an error and
/// nothing the model said before it: a stream's, or one JSON reply's. One that
/// can't be read as either isn't known to.
pub(crate) fn failed_unsaid(body: &[u8]) -> bool {
    if !is_stream(body) {
        return serde_json::from_slice(body).is_ok_and(|reply| is_error(&reply));
    }
    let text = String::from_utf8_lossy(body);
    let mut data = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(part) = line.strip_prefix("data:") {
            data.push_str(part);
        } else if line.is_empty() && !data.is_empty() {
            let event = serde_json::from_str(&std::mem::take(&mut data)).unwrap_or_default();
            if is_error(&event) {
                return true;
            }
            if says_something(&event) {
                return false;
            }
        }
    }
    false
}

/// The type a Messages or a Responses event names; empty for a chat
/// completion's, which names none.
fn kind(event: &Value) -> &str {
    let kind = event.get("type").and_then(Value::as_str);
    kind.unwrap_or_default()
}

/// Whether `event`, or a whole reply, is an error, in any of the three APIs.
fn is_error(event: &Value) -> bool {
    event.get("error").is_some_and(|error| !error.is_null())
        || matches!(kind(event), "error" | "response.failed")
}

/// Whether `event` holds some of what the model said: text, thinking or a
/// tool call. A reply's start, with no text in it yet, doesn't.
fn says_something(event: &Value) -> bool {
    let kind = kind(event);
    if kind.starts_with("content_block_")
        || kind.starts_with("response.output_item.")
        || kind.strip_suffix(".delta").is_some()
    {
        return true;
    }
    let choices = event.get("choices").and_then(Value::as_array);
    choices.into_iter().flatten().any(|choice| {
        let Some(delta) = choice.get("delta") else {
            return false;
        };
        let text = |field: &str| {
            let text = delta.get(field).and_then(Value::as_str);
            text.is_some_and(|text| !text.is_empty())
        };
        let calls = delta.get("tool_calls").and_then(Value::as_array);
        text("content")
            || THINKING_FIELDS.into_iter().any(text)
            || calls.is_some_and(|calls| !calls.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream of these events, as a server sends them.
    fn stream(events: &[&str]) -> Vec<u8> {
        let events = events.iter().map(|event| format!("data: {event}\n\n"));
        format!(": processing\n\n{}", events.collect::<String>()).into_bytes()
    }

    const TOLD: &str = r#"{"id":"1","error":{"code":429,"message":"limit"},"choices":[{"delta":{"content":""},"finish_reason":"error"}]}"#;

    /// An error before anything the model said is no answer, in each API's
    /// stream and in one JSON reply.
    #[test]
    fn an_error_in_place_of_an_answer_is_none() {
        let starts = r#"{"choices":[{"delta":{"role":"assistant","content":"","tool_calls":[]}}]}"#;
        for events in [
            &[TOLD][..],
            &[starts, TOLD],
            &[
                r#"{"type":"message_start","message":{"content":[]}}"#,
                r#"{"type":"ping"}"#,
                r#"{"type":"error","error":{"type":"rate_limit_error"}}"#,
            ],
            &[r#"{"type":"error","code":"rate_limit_exceeded","message":"m"}"#],
            &[
                r#"{"type":"response.created","response":{"error":null}}"#,
                r#"{"type":"response.failed","response":{"error":{"code":"server_error"}}}"#,
            ],
        ] {
            assert!(failed_unsaid(&stream(events)), "{events:?}");
        }
        let split = b"data: {\"error\":\r\ndata: {\"code\":429}}\r\n\r\n";
        assert!(failed_unsaid(split));
        assert!(failed_unsaid(b"data: {\"error\":{}}"), "its last line");
        assert!(failed_unsaid(br#"{"error":{"code":502}}"#));
    }

    /// An error after the model began to answer came of a call that was
    /// taken, and a reply with none is an answer.
    #[test]
    fn an_answer_cut_short_by_an_error_is_one() {
        for said in [
            r#"{"choices":[{"delta":{"content":"He"}}]}"#,
            r#"{"choices":[{"delta":{"reasoning":"Hm"}}]}"#,
            r#"{"choices":[{"delta":{"reasoning_content":"Hm"}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0}]}}]}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use"}}"#,
            r#"{"type":"response.output_item.added","item":{}}"#,
            r#"{"type":"response.output_text.delta","delta":"He"}"#,
        ] {
            assert!(!failed_unsaid(&stream(&[said, TOLD])), "{said}");
        }
        assert!(!failed_unsaid(&stream(&["{}", "[DONE]"])));
        for whole in [&b"{}"[..], br#"{"error":null,"output":[]}"#, b"busy", b""] {
            assert!(!failed_unsaid(whole), "{whole:?}");
        }
    }

    /// An event is over at its empty line, and not at another field between
    /// two lines of its data.
    #[test]
    fn an_event_is_read_whole_with_other_fields_within_its_data() {
        let told = "event: error\ndata: {\"error\":\nid: 7\ndata: {\"code\":429}}\n\n";
        assert!(failed_unsaid(told.as_bytes()));
    }
}
