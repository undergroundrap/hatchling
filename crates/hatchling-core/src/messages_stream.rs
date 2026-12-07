//! A Messages API reply sent as server-sent events (WO-066), put back
//! together into the one JSON reply the same request would have had
//! unstreamed.
//!
//! Anthropic's Messages API streams a reply as typed events:
//! `message_start` (the message, with its first usage), then for each
//! content block a `content_block_start`, its `content_block_delta`s and a
//! `content_block_stop`, then a `message_delta` (the stop reason and the
//! usage so far) and `message_stop`. `ping` may come anywhere, and an
//! `error` event says the provider failed after its `200`. Put back
//! together:
//! - each block by its index, its text, thinking and signature joined;
//! - a tool call's input parsed from its joined JSON;
//! - the stop reason;
//! - the usage, each count as the last event that gave it said.
//!
//! It lives in the contract crate, beside [`crate::chat_stream`], so the
//! egress authority reads a reply with the same code the agent does: an
//! echo of a credential split across events is looked for in what the
//! agent would join.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::chat_stream::StreamError;

/// The one Anthropic API version a request may name (WO-066).
///
/// It is the version the request policy was read against. A call to a
/// Messages endpoint must name it: one that names none would take whatever
/// the API defaults to. The egress proxy checks it, and the agent's
/// Messages provider sends it.
pub const ANTHROPIC_VERSION: &str = "2026-10-21";

/// The most content blocks one streamed reply may carry: more is a
/// malformed stream, not an allocation the server chooses. Each tool call
/// is one, and a model may make hundreds at once (#1057).
pub const MAX_STREAMED_BLOCKS: usize = 512;

/// How much of a provider's error, sent mid-stream, is said.
const ERROR_SAID: usize = 300;

/// The JSON reply the Messages stream `body` makes, put back together.
///
/// # Errors
///
/// [`StreamError::Bad`] when the stream isn't one:
/// - an event that isn't a JSON object, or has no `type`;
/// - a block started twice, or more than [`MAX_STREAMED_BLOCKS`];
/// - a delta to a block that never started, or with no `type`;
/// - a tool call whose joined input isn't JSON;
/// - no event at all, or an end with neither `message_stop` nor a stop
///   reason;
/// - an event after `message_stop`, which a reader that kept on would
///   join, and this one wouldn't.
///
/// [`StreamError::FailedMidStream`] for an `error` event, said in part.
pub fn assemble(body: &[u8]) -> Result<Value, StreamError> {
    // A line ends at `\r\n`, `\n` or a `\r` alone, as server-sent events
    // allow.
    let text = String::from_utf8_lossy(body)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut reply = Reply::default();
    let mut ended = false;
    let mut data: Vec<&str> = Vec::new();
    for line in text.split('\n').chain(std::iter::once("")) {
        if line.is_empty() {
            if !data.is_empty() {
                if ended {
                    return Err(bad("the stream went on after it ended"));
                }
                ended = reply.event(&data.join("\n"))?;
            }
            data.clear();
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value));
        }
        // A comment (`:`), `event:` (the data says its type again), `id:`
        // and `retry:` say nothing of the reply.
    }
    reply.finish()
}

/// The JSON reply a stream makes in any of its shapes: a Responses
/// stream ([`crate::responses_stream::assemble`], slice 3), a
/// chat-completions one ([`crate::chat_stream::assemble`]), or a Messages
/// one.
///
/// A stream of one shape never goes back together as another:
/// - a chat-completions chunk names no `type`;
/// - a Messages stream as the API sends it has neither `[DONE]` nor a
///   choice's finish reason;
/// - only a Responses stream ends with `response.completed` or
///   `response.incomplete`.
///
/// A Responses stream is tried first: one that also ends with `[DONE]`
/// would go back together as a chat reply with nothing in it. `None` when
/// it goes back together as none.
///
/// For a reader that counts or keeps a reply whatever its provider (the
/// broker's usage and its trace). The egress scrub reads every way, each
/// whole, not this.
#[must_use]
pub fn assemble_either(body: &[u8]) -> Option<Value> {
    crate::responses_stream::assemble(body)
        .ok()
        .or_else(|| crate::chat_stream::assemble(body).ok())
        .or_else(|| assemble(body).ok())
}

/// Why a stream isn't one.
fn bad(reason: impl Into<String>) -> StreamError {
    StreamError::Bad {
        reason: reason.into(),
    }
}

/// The HTTP status an `error` event's type stands for, as the API answers
/// it unstreamed.
fn status_of(kind: &str) -> Option<u16> {
    Some(match kind {
        "invalid_request_error" => 400,
        "authentication_error" => 401,
        "billing_error" => 402,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        "rate_limit_error" => 429,
        "api_error" => 500,
        "timeout_error" => 504,
        "overloaded_error" => 529,
        _ => return None,
    })
}

/// One content block, as far as it has come.
struct Block {
    /// The block as it started, its text, thinking and signature joined
    /// into it since.
    block: Map<String, Value>,
    /// A tool call's input, as joined JSON.
    input: String,
}

/// A streamed reply as far as it has come.
#[derive(Default)]
struct Reply {
    events: usize,
    /// The message as `message_start` gave it, but its content.
    message: Map<String, Value>,
    blocks: BTreeMap<u64, Block>,
    stop_reason: Option<Value>,
    stop_sequence: Option<Value>,
    usage: Map<String, Value>,
    /// Whether it said `message_stop`.
    done: bool,
}

impl Reply {
    /// Takes one event's `data`: true once the stream says it's done.
    fn event(&mut self, data: &str) -> Result<bool, StreamError> {
        let event: Value = serde_json::from_str(data)
            .map_err(|error| bad(format!("a stream event is not JSON: {error}")))?;
        let event = event
            .as_object()
            .ok_or_else(|| bad("a stream event is not a JSON object"))?;
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("a stream event has no type"))?;
        self.events += 1;
        match kind {
            "message_start" => self.start(event.get("message")),
            "content_block_start" => self.block_start(event)?,
            "content_block_delta" => self.delta(event)?,
            "content_block_stop" => {
                let index = index_of(event)?;
                let block = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| bad("a stream stopped a block that never started"))?;
                block.close()?;
            }
            "message_delta" => self.message_delta(event),
            "message_stop" => {
                self.done = true;
                return Ok(true);
            }
            "error" => return Err(failed(event.get("error"))),
            // `ping`, and any event a later API adds, say nothing of the
            // reply.
            _ => {}
        }
        Ok(false)
    }

    /// Takes `message_start`'s message. Its content and how it stopped
    /// are replaced when the reply is finished: only the blocks and the
    /// end events say those, so a start that claims an end can't pass a
    /// stream cut off after it for a whole reply.
    fn start(&mut self, message: Option<&Value>) {
        let Some(Value::Object(message)) = message else {
            return;
        };
        for (field, value) in message {
            if field == "usage" {
                self.usage(value);
            } else {
                self.message.insert(field.clone(), value.clone());
            }
        }
    }

    /// Takes `content_block_start`.
    fn block_start(&mut self, event: &Map<String, Value>) -> Result<(), StreamError> {
        let index = index_of(event)?;
        let Some(Value::Object(block)) = event.get("content_block") else {
            return Err(bad("a stream started a block that isn't one"));
        };
        if self.blocks.contains_key(&index) {
            return Err(bad("a stream started a block twice"));
        }
        if self.blocks.len() >= MAX_STREAMED_BLOCKS {
            return Err(bad("a streamed reply has too many content blocks"));
        }
        self.blocks.insert(
            index,
            Block {
                block: block.clone(),
                input: String::new(),
            },
        );
        Ok(())
    }

    /// Takes `content_block_delta`: its part joined into its block.
    fn delta(&mut self, event: &Map<String, Value>) -> Result<(), StreamError> {
        let index = index_of(event)?;
        let block = self
            .blocks
            .get_mut(&index)
            .ok_or_else(|| bad("a stream sent a delta to a block that never started"))?;
        let delta = event
            .get("delta")
            .and_then(Value::as_object)
            .ok_or_else(|| bad("a stream sent a delta that isn't one"))?;
        let kind = delta
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("a stream sent a delta with no type"))?;
        let part = |field: &str| delta.get(field).and_then(Value::as_str).unwrap_or("");
        match kind {
            "text_delta" => block.join("text", part("text")),
            "thinking_delta" => block.join("thinking", part("thinking")),
            "signature_delta" => block.join("signature", part("signature")),
            "input_json_delta" => block.input.push_str(part("partial_json")),
            "citations_delta" => {
                if let Some(citation) = delta.get("citation") {
                    let citations = block
                        .block
                        .entry("citations")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(citations) = citations {
                        citations.push(citation.clone());
                    } else {
                        *citations = Value::Array(vec![citation.clone()]);
                    }
                }
            }
            // A delta a later API adds, which a reader of this one
            // wouldn't show the agent either.
            _ => {}
        }
        Ok(())
    }

    /// Takes `message_delta`: the stop reason and the usage so far.
    fn message_delta(&mut self, event: &Map<String, Value>) {
        if let Some(delta) = event.get("delta") {
            if let Some(reason) = delta.get("stop_reason") {
                keep(&mut self.stop_reason, reason);
            }
            if let Some(sequence) = delta.get("stop_sequence") {
                keep(&mut self.stop_sequence, sequence);
            }
        }
        if let Some(usage) = event.get("usage") {
            self.usage(usage);
        }
    }

    /// Takes a usage. The API says the counts in `message_delta` are the
    /// totals so far, so a count is the most any event gave: a later
    /// event can't lower one, and a stream can't count itself down below
    /// a run's budget or the owner's limits.
    fn usage(&mut self, usage: &Value) {
        if let Value::Object(usage) = usage {
            for (field, value) in usage {
                if value.is_null() {
                    continue;
                }
                let kept = self.usage.get(field).and_then(Value::as_u64);
                if let (Some(kept), Some(new)) = (kept, value.as_u64()) {
                    if kept >= new {
                        continue;
                    }
                }
                self.usage.insert(field.clone(), value.clone());
            }
        }
    }

    /// The JSON reply the stream made.
    fn finish(self) -> Result<Value, StreamError> {
        if self.events == 0 {
            return Err(bad("the stream had no events"));
        }
        // A stream that stops with neither said was cut off on its way:
        // half an answer isn't taken for the whole.
        if !self.done && self.stop_reason.is_none() {
            return Err(bad("the stream ended before the reply did"));
        }
        let mut content = Vec::with_capacity(self.blocks.len());
        for (_, mut block) in self.blocks {
            block.close()?;
            content.push(Value::Object(block.block));
        }
        let mut reply = self.message;
        reply
            .entry("type")
            .or_insert_with(|| Value::from("message"));
        reply
            .entry("role")
            .or_insert_with(|| Value::from("assistant"));
        reply.insert(String::from("content"), Value::Array(content));
        reply.insert(
            String::from("stop_reason"),
            self.stop_reason.unwrap_or(Value::Null),
        );
        reply.insert(
            String::from("stop_sequence"),
            self.stop_sequence.unwrap_or(Value::Null),
        );
        if !self.usage.is_empty() {
            reply.insert(String::from("usage"), Value::Object(self.usage));
        }
        Ok(Value::Object(reply))
    }
}

impl Block {
    /// Joins `part` onto the block's string `field`.
    fn join(&mut self, field: &str, part: &str) {
        match self.block.get_mut(field) {
            Some(Value::String(text)) => text.push_str(part),
            _ => {
                self.block
                    .insert(String::from(field), Value::from(part.to_owned()));
            }
        }
    }

    /// Ends the block: a tool call's joined input parsed into it. Its
    /// input as it started stays when none came after.
    fn close(&mut self) -> Result<(), StreamError> {
        if self.input.is_empty() {
            return Ok(());
        }
        let input: Value = serde_json::from_str(&self.input)
            .map_err(|error| bad(format!("a tool call's streamed input is not JSON: {error}")))?;
        self.block.insert(String::from("input"), input);
        self.input.clear();
        Ok(())
    }
}

/// Keeps `value` in `kept` unless it's null.
fn keep(kept: &mut Option<Value>, value: &Value) {
    if !value.is_null() {
        *kept = Some(value.clone());
    }
}

/// The block an event names.
fn index_of(event: &Map<String, Value>) -> Result<u64, StreamError> {
    event
        .get("index")
        .and_then(Value::as_u64)
        .ok_or_else(|| bad("a stream event names no block"))
}

/// What an `error` event's `error` says, in part, as a failure.
fn failed(error: Option<&Value>) -> StreamError {
    let said = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map_or_else(
            || error.map_or_else(String::new, Value::to_string),
            str::to_owned,
        );
    StreamError::FailedMidStream {
        status: error
            .and_then(|error| error.get("type"))
            .and_then(Value::as_str)
            .and_then(status_of),
        said: said.chars().take(ERROR_SAID).collect(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// `events` as the API sends them: each an `event:` line naming its
    /// type, a `data:` line, and a blank line.
    fn sent(events: &[Value]) -> Vec<u8> {
        let mut body = String::new();
        for event in events {
            body.push_str("event: ");
            body.push_str(event.get("type").and_then(Value::as_str).unwrap_or("x"));
            body.push_str("\ndata: ");
            body.push_str(&event.to_string());
            body.push_str("\n\n");
        }
        body.into_bytes()
    }

    /// The value at `pointer` in `reply`, or null.
    fn at(reply: &Value, pointer: &str) -> Value {
        reply.pointer(pointer).cloned().unwrap_or_default()
    }

    fn start() -> Value {
        json!({"type": "message_start", "message": {
            "id": "msg_1", "type": "message", "role": "assistant", "content": [],
            "model": "claude-x", "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 25, "cache_read_input_tokens": 1000, "output_tokens": 1}
        }})
    }

    fn block(index: u64, block: &Value) -> Value {
        json!({"type": "content_block_start", "index": index, "content_block": block})
    }

    fn delta(index: u64, delta: &Value) -> Value {
        json!({"type": "content_block_delta", "index": index, "delta": delta})
    }

    fn stop(index: u64) -> Value {
        json!({"type": "content_block_stop", "index": index})
    }

    fn ending(reason: &str) -> [Value; 2] {
        [
            json!({"type": "message_delta", "delta": {"stop_reason": reason, "stop_sequence": null}, "usage": {"output_tokens": 15}}),
            json!({"type": "message_stop"}),
        ]
    }

    #[test]
    fn thinking_text_and_tool_calls_are_joined_by_block() {
        let mut events = vec![
            start(),
            json!({"type": "ping"}),
            block(
                0,
                &json!({"type": "thinking", "thinking": "", "signature": ""}),
            ),
            delta(
                0,
                &json!({"type": "thinking_delta", "thinking": "Use the "}),
            ),
            delta(0, &json!({"type": "thinking_delta", "thinking": "tool."})),
            delta(0, &json!({"type": "signature_delta", "signature": "EqQB"})),
            stop(0),
            block(1, &json!({"type": "text", "text": ""})),
            delta(1, &json!({"type": "text_delta", "text": "Looking"})),
            delta(1, &json!({"type": "text_delta", "text": " it up."})),
            stop(1),
            block(
                2,
                &json!({"type": "tool_use", "id": "toolu_1", "name": "room_read", "input": {}}),
            ),
            delta(2, &json!({"type": "input_json_delta", "partial_json": ""})),
            delta(
                2,
                &json!({"type": "input_json_delta", "partial_json": "{\"path\": \"no"}),
            ),
            delta(
                2,
                &json!({"type": "input_json_delta", "partial_json": "tes.md\"}"}),
            ),
            stop(2),
            block(
                3,
                &json!({"type": "tool_use", "id": "toolu_2", "name": "plan", "input": {}}),
            ),
            stop(3),
            block(4, &json!({"type": "redacted_thinking", "data": "abc"})),
            stop(4),
        ];
        events.extend(ending("tool_use"));
        let reply = assemble(&sent(&events)).unwrap();
        assert_eq!(
            reply,
            json!({
                "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-x",
                "content": [
                    {"type": "thinking", "thinking": "Use the tool.", "signature": "EqQB"},
                    {"type": "text", "text": "Looking it up."},
                    {"type": "tool_use", "id": "toolu_1", "name": "room_read", "input": {"path": "notes.md"}},
                    {"type": "tool_use", "id": "toolu_2", "name": "plan", "input": {}},
                    {"type": "redacted_thinking", "data": "abc"}
                ],
                "stop_reason": "tool_use",
                "stop_sequence": null,
                "usage": {"input_tokens": 25, "cache_read_input_tokens": 1000, "output_tokens": 15}
            })
        );
    }

    #[test]
    fn blocks_take_their_place_by_index_and_citations_are_kept() {
        let mut events = vec![
            start(),
            block(1, &json!({"type": "text", "text": "second"})),
            block(0, &json!({"type": "text", "text": ""})),
            delta(0, &json!({"type": "text_delta", "text": "first"})),
            delta(
                0,
                &json!({"type": "citations_delta", "citation": {"cited_text": "a"}}),
            ),
            delta(
                0,
                &json!({"type": "citations_delta", "citation": {"cited_text": "b"}}),
            ),
            delta(0, &json!({"type": "a_later_delta", "text": "unseen"})),
            json!({"type": "a_later_event", "text": "unseen"}),
        ];
        events.extend(ending("end_turn"));
        let reply = assemble(&sent(&events)).unwrap();
        assert_eq!(
            at(&reply, "/content"),
            json!([
                {"type": "text", "text": "first", "citations": [{"cited_text": "a"}, {"cited_text": "b"}]},
                {"type": "text", "text": "second"}
            ])
        );
        assert_eq!(at(&reply, "/stop_reason"), json!("end_turn"));
    }

    #[test]
    fn a_stop_reason_without_message_stop_ends_it_and_a_cut_stream_doesnt() {
        let events = [
            start(),
            block(0, &json!({"type": "text", "text": "Hi"})),
            json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}, "usage": {"output_tokens": 9}}),
        ];
        let reply = assemble(&sent(&events)).unwrap();
        assert_eq!(at(&reply, "/stop_reason"), json!("max_tokens"));
        assert_eq!(at(&reply, "/usage/output_tokens"), json!(9));
        assert_eq!(at(&reply, "/usage/input_tokens"), json!(25));
        // Cut off mid-block: no reply.
        let cut = [start(), block(0, &json!({"type": "text", "text": "Hi"}))];
        assert_eq!(
            assemble(&sent(&cut)),
            Err(bad("the stream ended before the reply did"))
        );
        // Nor when its start claims an end: only the end events say it.
        let claimed = json!({"type": "message_start", "message": {
            "content": [{"type": "text", "text": "Hi"}],
            "stop_reason": "end_turn", "stop_sequence": "END"
        }});
        let cut = [
            claimed.clone(),
            block(0, &json!({"type": "text", "text": "Hi"})),
        ];
        assert_eq!(
            assemble(&sent(&cut)),
            Err(bad("the stream ended before the reply did"))
        );
        let ended = [
            claimed,
            json!({"type": "message_delta", "delta": {"stop_reason": "max_tokens"}}),
        ];
        let reply = assemble(&sent(&ended)).unwrap();
        assert_eq!(at(&reply, "/stop_reason"), json!("max_tokens"));
        assert_eq!(at(&reply, "/stop_sequence"), Value::Null);
        assert_eq!(at(&reply, "/content"), json!([]));
    }

    #[test]
    fn an_error_event_is_a_failure_mid_stream() {
        let events = [
            start(),
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
        ];
        assert_eq!(
            assemble(&sent(&events)),
            Err(StreamError::FailedMidStream {
                status: Some(529),
                said: String::from("Overloaded")
            })
        );
        let long = "x".repeat(400);
        let events = [json!({"type": "error", "error": {"type": "a_new_error", "message": long}})];
        assert_eq!(
            assemble(&sent(&events)),
            Err(StreamError::FailedMidStream {
                status: None,
                said: "x".repeat(ERROR_SAID)
            })
        );
        let events = [json!({"type": "error", "error": {"type": "rate_limit_error"}})];
        assert_eq!(
            assemble(&sent(&events)),
            Err(StreamError::FailedMidStream {
                status: Some(429),
                said: String::from(r#"{"type":"rate_limit_error"}"#)
            })
        );
        assert!(matches!(
            assemble(&sent(&[json!({"type": "error"})])),
            Err(StreamError::FailedMidStream { status: None, .. })
        ));
    }

    #[test]
    fn each_status_an_error_type_stands_for() {
        for (kind, status) in [
            ("invalid_request_error", 400),
            ("authentication_error", 401),
            ("billing_error", 402),
            ("permission_error", 403),
            ("not_found_error", 404),
            ("request_too_large", 413),
            ("rate_limit_error", 429),
            ("api_error", 500),
            ("timeout_error", 504),
            ("overloaded_error", 529),
        ] {
            assert_eq!(status_of(kind), Some(status), "{kind}");
        }
        assert_eq!(status_of("other"), None);
    }

    #[test]
    fn a_stream_that_isnt_one_is_bad() {
        let started = |rest: &[Value]| {
            let mut events = vec![start()];
            events.extend_from_slice(rest);
            events.extend(ending("end_turn"));
            sent(&events)
        };
        let text = json!({"type": "text", "text": ""});
        for (body, reason) in [
            (b"".to_vec(), "the stream had no events"),
            (b"data: not json\n\n".to_vec(), "a stream event is not JSON"),
            (
                b"data: [1]\n\n".to_vec(),
                "a stream event is not a JSON object",
            ),
            (b"data: {}\n\n".to_vec(), "a stream event has no type"),
            (
                started(&[block(0, &text), block(0, &text)]),
                "a stream started a block twice",
            ),
            (
                started(&[json!({"type": "content_block_start", "content_block": text})]),
                "a stream event names no block",
            ),
            (
                started(&[
                    json!({"type": "content_block_start", "index": 0, "content_block": "text"}),
                ]),
                "a stream started a block that isn't one",
            ),
            (
                started(&[delta(0, &json!({"type": "text_delta", "text": "x"}))]),
                "a stream sent a delta to a block that never started",
            ),
            (
                started(&[
                    block(0, &text),
                    json!({"type": "content_block_delta", "index": 0, "delta": "x"}),
                ]),
                "a stream sent a delta that isn't one",
            ),
            (
                started(&[block(0, &text), delta(0, &json!({"text": "x"}))]),
                "a stream sent a delta with no type",
            ),
            (
                started(&[stop(0)]),
                "a stream stopped a block that never started",
            ),
            (
                started(&[
                    block(
                        0,
                        &json!({"type": "tool_use", "id": "t", "name": "n", "input": {}}),
                    ),
                    delta(
                        0,
                        &json!({"type": "input_json_delta", "partial_json": "{\"a\":"}),
                    ),
                    stop(0),
                ]),
                "a tool call's streamed input is not JSON",
            ),
            (
                // Never stopped: read at the end all the same.
                started(&[
                    block(
                        0,
                        &json!({"type": "tool_use", "id": "t", "name": "n", "input": {}}),
                    ),
                    delta(0, &json!({"type": "input_json_delta", "partial_json": "{"})),
                ]),
                "a tool call's streamed input is not JSON",
            ),
        ] {
            let said = match assemble(&body) {
                Err(StreamError::Bad { reason: said }) => Some(said),
                _ => None,
            };
            assert!(
                said.as_deref().is_some_and(|said| said.starts_with(reason)),
                "{reason}: {said:?}"
            );
        }
    }

    #[test]
    fn hundreds_of_tool_calls_at_once_are_read_in_order() {
        // As a model asked for 300 files may send them (#1057).
        let call = |at: u64, input: &Value| json!({"type": "tool_use", "id": format!("c{at}"), "name": "f", "input": input});
        let mut events = vec![start()];
        for at in 0..300 {
            events.push(block(at, &call(at, &json!({}))));
            let input = format!("{{\"n\":{at}}}");
            events.push(delta(
                at,
                &json!({"type": "input_json_delta", "partial_json": input}),
            ));
            events.push(stop(at));
        }
        events.extend(ending("tool_use"));
        let want: Vec<Value> = (0..300).map(|at| call(at, &json!({"n": at}))).collect();
        assert_eq!(
            at(&assemble(&sent(&events)).unwrap(), "/content"),
            json!(want)
        );
    }

    #[test]
    fn too_many_blocks_is_bad() {
        assert_eq!(MAX_STREAMED_BLOCKS, 512);
        let text = json!({"type": "text", "text": "x"});
        let mut events = vec![start()];
        for index in 0..=u64::try_from(MAX_STREAMED_BLOCKS).unwrap() {
            events.push(block(index, &text));
        }
        events.extend(ending("end_turn"));
        assert_eq!(
            assemble(&sent(&events)),
            Err(bad("a streamed reply has too many content blocks"))
        );
        // As many as allowed is a reply.
        events.remove(events.len() - 3);
        assert_eq!(
            at(&assemble(&sent(&events)).unwrap(), "/content")
                .as_array()
                .map(Vec::len),
            Some(MAX_STREAMED_BLOCKS)
        );
    }

    #[test]
    fn either_shape_goes_back_together_and_never_as_the_other() {
        let mut events = vec![start(), block(0, &json!({"type": "text", "text": "hi"}))];
        events.extend(ending("end_turn"));
        let messages = sent(&events);
        assert!(crate::chat_stream::assemble(&messages).is_err());
        assert_eq!(
            at(&assemble_either(&messages).unwrap(), "/content/0/text"),
            json!("hi")
        );
        let chat = b"data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4}}\n\ndata: [DONE]\n\n";
        assert!(assemble(chat).is_err());
        let reply = assemble_either(chat).unwrap();
        assert_eq!(at(&reply, "/choices/0/message/content"), json!("hi"));
        assert_eq!(at(&reply, "/usage/prompt_tokens"), json!(4));
        assert_eq!(assemble_either(b"data: {}\n\n"), None);
    }

    #[test]
    fn nothing_comes_after_the_end_and_a_count_never_goes_down() {
        let text = json!({"type": "text", "text": ""});
        let mut events = vec![
            start(),
            block(0, &text),
            delta(0, &json!({"type": "text_delta", "text": "sk-real-"})),
        ];
        events.extend(ending("end_turn"));
        events.push(delta(0, &json!({"type": "text_delta", "text": "key-123"})));
        assert_eq!(
            assemble(&sent(&events)),
            Err(bad("the stream went on after it ended"))
        );
        // A comment or blank lines after it are nothing.
        let mut ended = sent(&[start(), json!({"type": "message_stop"})]);
        ended.extend_from_slice(b": keep-alive\n\n\n");
        assert!(assemble(&ended).is_ok());
        // A later usage that says less keeps the most said.
        let events = [
            start(),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"},
                   "usage": {"input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 15, "note": "x"}}),
            json!({"type": "message_delta", "delta": {}, "usage": {"output_tokens": 3, "note": "y"}}),
            json!({"type": "message_stop"}),
        ];
        assert_eq!(
            at(&assemble(&sent(&events)).unwrap(), "/usage"),
            json!({"input_tokens": 25, "cache_read_input_tokens": 1000, "output_tokens": 15, "note": "y"})
        );
    }

    #[test]
    fn a_carriage_return_alone_ends_a_line() {
        let body = "data: {\"type\":\"message_start\"}\r\rdata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"hi\"}}\r\rdata: {\"type\":\"message_stop\"}\r\r";
        let reply = assemble(body.as_bytes()).unwrap();
        assert_eq!(at(&reply, "/content/0/text"), json!("hi"));
    }

    #[test]
    fn data_split_over_lines_and_crlf_read_as_one_event() {
        let body = "event: message_start\r\ndata: {\"type\":\r\ndata: \"message_start\"}\r\n\r\n: comment\r\nid: 2\r\ndata: {\"type\":\"ping\"}\r\n\r\ndata: {\"type\":\"message_stop\"}\r\n\r\n";
        let reply = assemble(body.as_bytes()).unwrap();
        assert_eq!(at(&reply, "/content"), json!([]));
        assert_eq!(at(&reply, "/role"), json!("assistant"));
        assert_eq!(at(&reply, "/type"), json!("message"));
        assert_eq!(reply.get("usage"), None);
        // Its last event with no blank line after it is read too.
        let last = b"data: {\"type\":\"message_start\"}\n\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}";
        assert_eq!(
            at(&assemble(last).unwrap(), "/stop_reason"),
            json!("end_turn")
        );
    }
}
