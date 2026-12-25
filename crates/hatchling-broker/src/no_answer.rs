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

use crate::held_check::ServerSaid;

/// What the server said in `body`, a model's reply that came with success,
/// when that holds an error and nothing the model said before it: a stream's,
/// or one JSON reply's. One that can't be read as either isn't known to.
pub(crate) fn failed_unsaid(body: &[u8]) -> Option<ServerSaid> {
    if !is_stream(body) {
        let reply = serde_json::from_slice(body).ok()?;
        return is_error(&reply).then(|| said(&reply));
    }
    let text = String::from_utf8_lossy(body);
    let mut data = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(part) = line.strip_prefix("data:") {
            data.push_str(part);
        } else if line.is_empty() && !data.is_empty() {
            let event = serde_json::from_str(&std::mem::take(&mut data)).unwrap_or_default();
            if is_error(&event) {
                return Some(said(&event));
            }
            if says_something(&event) {
                return None;
            }
        }
    }
    None
}

/// What `event`, an error, says (#1276). A relay gives the status its server
/// answered with as the error's `code`, so a 404 there means what the status
/// does. Whatever else it is, the server answered with an error of its own.
fn said(event: &Value) -> ServerSaid {
    let is_404 = |code: &Value| {
        code.as_u64() == Some(404) || code.as_str().is_some_and(|code| code.trim() == "404")
    };
    if ["/error/code", "/code", "/response/error/code"]
        .iter()
        .filter_map(|at| event.pointer(at))
        .any(is_404)
    {
        ServerSaid::NoSuchModel
    } else {
        ServerSaid::Fault
    }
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
            assert_eq!(
                failed_unsaid(&stream(events)),
                Some(ServerSaid::Fault),
                "{events:?}"
            );
        }
        let split = b"data: {\"error\":\r\ndata: {\"code\":429}}\r\n\r\n";
        assert_eq!(failed_unsaid(split), Some(ServerSaid::Fault));
        assert_eq!(
            failed_unsaid(b"data: {\"error\":{}}"),
            Some(ServerSaid::Fault),
            "its last line"
        );
        assert_eq!(
            failed_unsaid(br#"{"error":{"code":502}}"#),
            Some(ServerSaid::Fault)
        );
    }

    /// Of an error's codes only a 404 says that the model isn't there, wherever
    /// an API's error has its code; any other, or none, is a fault (#1276).
    #[test]
    fn an_error_says_what_its_code_does() {
        let gone = Some(ServerSaid::NoSuchModel);
        let fault = Some(ServerSaid::Fault);
        for (event, says) in [
            (r#"{"error":{"code":404,"message":"no endpoints"}}"#, gone),
            (r#"{"error":{"code":" 404 "}}"#, gone),
            (r#"{"type":"error","code":"404"}"#, gone),
            (
                r#"{"response":{"error":{"code":404}},"type":"response.failed"}"#,
                gone,
            ),
            (r#"{"error":{"code":4040}}"#, fault),
            (r#"{"error":{"code":"model_not_found"}}"#, fault),
            (r#"{"error":{"message":"404"}}"#, fault),
            (r#"{"error":"404"}"#, fault),
        ] {
            assert_eq!(failed_unsaid(&stream(&[event])), says, "{event}");
            assert_eq!(failed_unsaid(event.as_bytes()), says, "{event}");
        }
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
            assert_eq!(failed_unsaid(&stream(&[said, TOLD])), None, "{said}");
        }
        assert_eq!(failed_unsaid(&stream(&["{}", "[DONE]"])), None);
        for whole in [&b"{}"[..], br#"{"error":null,"output":[]}"#, b"busy", b""] {
            assert_eq!(failed_unsaid(whole), None, "{whole:?}");
        }
    }

    /// An event is over at its empty line, and not at another field between
    /// two lines of its data.
    #[test]
    fn an_event_is_read_whole_with_other_fields_within_its_data() {
        let told = "event: error\ndata: {\"error\":\nid: 7\ndata: {\"code\":429}}\n\n";
        assert_eq!(failed_unsaid(told.as_bytes()), Some(ServerSaid::Fault));
    }
}
