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

/// An error in place of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Failed {
    /// What it says of the model's server, when it's one of these: nothing of
    /// a limit, the key or the credit, which aren't an error of its own.
    pub said: Option<ServerSaid>,
}

/// The error in `body`, a model's reply that came with success, when it holds
/// one and nothing the model said before it: a stream's, or one JSON reply's.
/// One that can't be read as either isn't known to.
pub(crate) fn failed_unsaid(body: &[u8]) -> Option<Failed> {
    if !is_stream(body) {
        let reply = serde_json::from_slice(body).ok()?;
        return is_error(&reply).then(|| Failed { said: said(&reply) });
    }
    let text = String::from_utf8_lossy(body);
    let mut data = String::new();
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(part) = line.strip_prefix("data:") {
            data.push_str(part);
        } else if line.is_empty() && !data.is_empty() {
            let event = serde_json::from_str(&std::mem::take(&mut data)).unwrap_or_default();
            if is_error(&event) {
                return Some(Failed { said: said(&event) });
            }
            if says_something(&event) {
                return None;
            }
        }
    }
    None
}

/// The codes and types that say a call was turned away for a limit, the key
/// or the credit.
const TURNED_AWAY: [&str; 10] = [
    "401",
    "402",
    "403",
    "429",
    "authentication_error",
    "billing_error",
    "permission_error",
    "rate_limit_error",
    "rate_limit_exceeded",
    "insufficient_quota",
];

/// The code and the type that say there's no such model.
const NOT_FOUND: [&str; 2] = ["404", "not_found_error"];

/// What `event`, an error, says of the model's server (#1276). A relay gives
/// the status its server answered with as the error's `code`, and an API that
/// names an error by its type has one for each status: either means what the
/// status does. Nothing is known of one that turned the call away for a limit,
/// the key or the credit; anything else is an error of the server's own.
fn said(event: &Value) -> Option<ServerSaid> {
    let names = |these: &[&str]| {
        [
            "/error/code",
            "/error/type",
            "/code",
            "/response/error/code",
        ]
        .iter()
        .filter_map(|at| event.pointer(at))
        .any(|name| {
            let number = name.as_u64().map(|code| code.to_string());
            let text = number.as_deref().or_else(|| name.as_str());
            text.is_some_and(|text| these.contains(&text.trim()))
        })
    };
    if names(&TURNED_AWAY) {
        None
    } else if names(&NOT_FOUND) {
        Some(ServerSaid::NoSuchModel)
    } else {
        Some(ServerSaid::Fault)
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
        let failed = |said| Some(Failed { said });
        let fault = failed(Some(ServerSaid::Fault));
        for events in [
            &[TOLD][..],
            &[starts, TOLD],
            &[
                r#"{"type":"message_start","message":{"content":[]}}"#,
                r#"{"type":"ping"}"#,
                r#"{"type":"error","error":{"type":"rate_limit_error"}}"#,
            ],
            &[r#"{"type":"error","code":"rate_limit_exceeded","message":"m"}"#],
        ] {
            assert_eq!(failed_unsaid(&stream(events)), failed(None), "{events:?}");
        }
        let events = [
            r#"{"type":"response.created","response":{"error":null}}"#,
            r#"{"type":"response.failed","response":{"error":{"code":"server_error"}}}"#,
        ];
        assert_eq!(failed_unsaid(&stream(&events)), fault);
        let split = b"data: {\"error\":\r\ndata: {\"code\":429}}\r\n\r\n";
        assert_eq!(failed_unsaid(split), failed(None));
        let last = failed_unsaid(b"data: {\"error\":{}}");
        assert_eq!(last, fault, "its last line");
        assert_eq!(failed_unsaid(br#"{"error":{"code":502}}"#), fault);
    }

    /// Only a 404, by its code or its type, says that the model isn't there,
    /// wherever an API's error has one. One for a limit, the key or the credit
    /// is no answer either, and says nothing of the server; any other, or
    /// none, is a fault (#1276).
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
            (
                r#"{"type":"error","error":{"type":"not_found_error"}}"#,
                gone,
            ),
            (r#"{"error":{"code":429,"message":"limit"}}"#, None),
            (r#"{"error":{"code":"401"}}"#, None),
            (r#"{"error":{"code":402}}"#, None),
            (r#"{"error":{"code":403}}"#, None),
            (r#"{"error":{"type":"authentication_error"}}"#, None),
            (r#"{"error":{"type":"billing_error"}}"#, None),
            (r#"{"error":{"type":"permission_error"}}"#, None),
            (r#"{"error":{"type":"rate_limit_error"}}"#, None),
            (r#"{"type":"error","code":"rate_limit_exceeded"}"#, None),
            (
                r#"{"error":{"type":"insufficient_quota","code":null}}"#,
                None,
            ),
            (r#"{"error":{"type":"overloaded_error"}}"#, fault),
            (r#"{"error":{"code":400}}"#, fault),
            (r#"{"error":{"code":4040}}"#, fault),
            (r#"{"error":{"code":"model_not_found"}}"#, fault),
            (r#"{"error":{"message":"404"}}"#, fault),
            (r#"{"error":"404"}"#, fault),
        ] {
            let says = Some(Failed { said: says });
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
        assert_eq!(failed_unsaid(told.as_bytes()), Some(Failed { said: None }));
    }
}
