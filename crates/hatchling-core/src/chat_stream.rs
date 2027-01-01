//! A chat-completions reply sent as server-sent events (WO-064), put back
//! together into the one JSON reply the same request would have had
//! unstreamed.
//!
//! A streamed reply is a run of `data:` events, each a chunk with a
//! `delta` of the message, ended by `data: [DONE]`. Put back together:
//! the text and the thinking joined in order, the thinking's parts too, each tool call's arguments
//! joined by its index, the last finish reason, and the usage and the
//! service tier the last chunk that says each carries. Everything that reads a reply (the agent's provider, the
//! broker's usage count and its trace) reads that one JSON reply, so none
//! of them changes with streaming.
//!
//! It lives in the contract crate so the egress authority puts a reply
//! back together with the same code the agent does: an echo of a
//! credential split across events is looked for in what the agent would
//! join, never in a second reading of it (WO-064 slice 3).

use serde_json::{Map, Value, json};
use thiserror::Error;

/// The fields a server may send a model's thinking in.
pub const THINKING_FIELDS: [&str; 2] = ["reasoning", "reasoning_content"];

/// The field `OpenRouter` sends a model's thinking in as parts beside that,
/// some signed or sealed: the one to send back with a turn's tool calls
/// (#996).
pub const THINKING_PARTS: &str = "reasoning_details";

/// Why a streamed reply couldn't be put back together.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum StreamError {
    /// The stream isn't one.
    #[error("{reason}")]
    Bad {
        /// Why.
        reason: String,
    },
    /// The provider sent an error as an event, after its `200` and part
    /// of the stream. `status` is the HTTP status its `code` stands for,
    /// when it gives one.
    #[error("the provider sent an error mid-stream: {said}")]
    FailedMidStream {
        /// The status its `code` gives, if it gives one.
        status: Option<u16>,
        /// What it said, in part.
        said: String,
    },
}

/// The most tool calls one streamed reply may carry: more is a malformed
/// stream, not an allocation the server chooses. A model asked for
/// hundreds of things may ask for them all at once (#1057).
pub const MAX_STREAMED_TOOL_CALLS: usize = 512;

/// How much of a provider's error, sent mid-stream, is said.
const ERROR_SAID: usize = 300;

/// Whether `body` is a reply sent as server-sent events rather than one
/// JSON object: it starts, past any blank space, with an event's field
/// or a comment line, never with `{`.
#[must_use]
pub fn is_stream(body: &[u8]) -> bool {
    let start = body.trim_ascii_start();
    [&b"data:"[..], b":", b"event:", b"id:", b"retry:"]
        .iter()
        .any(|field| start.starts_with(field))
}

/// The JSON reply the stream `body` makes, put back together.
///
/// # Errors
///
/// [`StreamError::Bad`] when the stream isn't one: an event that isn't
/// JSON, a chunk that isn't an object, more than
/// [`MAX_STREAMED_TOOL_CALLS`] tool calls, no chunk at all, an end with
/// neither `[DONE]` nor a finish reason. [`StreamError::FailedMidStream`] for an
/// error the provider sent mid-stream, said in part.
pub fn assemble(body: &[u8]) -> Result<Value, StreamError> {
    let text = String::from_utf8_lossy(body);
    let mut reply = Reply::default();
    let mut data: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            if !data.is_empty() && reply.event(&data.join("\n"))? {
                return reply.finish();
            }
            data.clear();
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value));
        }
        // A comment (`:`), `event:`, `id:` and `retry:` say nothing of
        // the reply.
    }
    if !data.is_empty() {
        reply.event(&data.join("\n"))?;
    }
    reply.finish()
}

/// A streamed reply as far as it has come.
#[derive(Default)]
struct Reply {
    chunks: usize,
    id: Option<Value>,
    model: Option<Value>,
    created: Option<Value>,
    role: Option<String>,
    content: Option<String>,
    /// Thinking, under the field its server sent it in.
    thinking: Vec<(String, String)>,
    /// The same in parts ([`THINKING_PARTS`]), when it sent any list of them.
    parts: Option<Vec<Value>>,
    calls: Vec<(Key, Call)>,
    finish: Option<Value>,
    usage: Option<Value>,
    /// The tier it ran at, which its count is priced by.
    service_tier: Option<Value>,
    /// Who served it, as a relay that passes calls on to others names them
    /// (`OpenRouter`).
    provider: Option<String>,
    /// Whether it said `[DONE]`.
    done: bool,
}

/// Which tool call a streamed part belongs to.
#[derive(Clone, PartialEq, Eq)]
enum Key {
    /// The index its server gave it.
    Index(u64),
    /// No index: the id it came with.
    Id(String),
    /// Neither, and no call before it: its place in its chunk.
    Place(usize),
}

/// One tool call, as far as it has come.
#[derive(Default)]
struct Call {
    id: Option<String>,
    kind: Option<String>,
    name: Option<String>,
    arguments: String,
}

/// The HTTP status an error sent mid-stream stands for: its `code`, a
/// number or the text of one, from 100 to 599. A relay such as
/// `OpenRouter` says the status its upstream gave this way.
fn status_of(error: &Value) -> Option<u16> {
    let code = error.get("code")?;
    let number = code
        .as_u64()
        .or_else(|| code.as_str().and_then(|text| text.trim().parse().ok()))?;
    u16::try_from(number)
        .ok()
        .filter(|status| (100..=599).contains(status))
}

/// Why a stream isn't one.
fn bad(reason: impl Into<String>) -> StreamError {
    StreamError::Bad {
        reason: reason.into(),
    }
}

/// The field a part of thinking says its piece in, when a stream sends such
/// a part piece by piece. A sealed one comes whole.
fn pieced(part: &Value) -> Option<&'static str> {
    match part.get("type").and_then(Value::as_str) {
        Some("reasoning.text") => Some("text"),
        Some("reasoning.summary") => Some("summary"),
        Some(_) | None => None,
    }
}

/// Takes `part` of a streamed reply's thinking after those `kept`.
///
/// `OpenRouter`'s docs say that the whole is the chunks in order, and not how
/// the pieces of one part join. So they join as its own client joins them
/// (`ai-sdk-provider`, read 2026-12-31): text or a summary goes on the part
/// just before it of the same type, unless that one is signed already, as a
/// signature ends its part. Any other field is kept as it first came. What
/// came twice is kept twice: that client leaves a repeat out as it sends the
/// parts back, and so does `hatchling-model`.
fn thinking_part(kept: &mut Vec<Value>, part: &Value) {
    let signed = |part: &Value| {
        part.get("signature")
            .and_then(Value::as_str)
            .is_some_and(|signature| !signature.is_empty())
    };
    let piece = pieced(part);
    let before = kept
        .last_mut()
        .filter(|last| piece.is_some() && pieced(last) == piece && !signed(last))
        .and_then(Value::as_object_mut);
    let (Some(before), Some(piece), Some(fields)) = (before, piece, part.as_object()) else {
        kept.push(part.clone());
        return;
    };
    for (field, value) in fields {
        match before.get_mut(field) {
            Some(Value::String(said)) if field == piece => {
                said.push_str(value.as_str().unwrap_or_default());
            }
            Some(known) if !known.is_null() && known.as_str() != Some("") => {}
            _ => {
                before.insert(field.clone(), value.clone());
            }
        }
    }
}

impl Reply {
    /// Takes one event's `data`: true once the stream says it's done.
    fn event(&mut self, data: &str) -> Result<bool, StreamError> {
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(true);
        }
        let chunk: Value = serde_json::from_str(data)
            .map_err(|error| bad(format!("a stream event is not JSON: {error}")))?;
        let chunk = chunk
            .as_object()
            .ok_or_else(|| bad("a stream event is not a JSON object"))?;
        if let Some(error) = chunk.get("error").filter(|error| !error.is_null()) {
            let said = error
                .get("message")
                .and_then(Value::as_str)
                .map_or_else(|| error.to_string(), str::to_owned);
            let said: String = said.chars().take(ERROR_SAID).collect();
            return Err(StreamError::FailedMidStream {
                status: status_of(error),
                said,
            });
        }
        self.chunks += 1;
        for (field, kept) in [
            ("id", &mut self.id),
            ("model", &mut self.model),
            ("created", &mut self.created),
        ] {
            if kept.is_none() {
                *kept = chunk.get(field).filter(|value| !value.is_null()).cloned();
            }
        }
        if let Some(usage) = chunk.get("usage").filter(|usage| usage.is_object()) {
            self.usage = Some(usage.clone());
        }
        if let Some(tier) = chunk.get("service_tier").filter(|tier| !tier.is_null()) {
            self.service_tier = Some(tier.clone());
        }
        if self.provider.is_none() {
            self.provider = chunk
                .get("provider")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
        }
        let first = chunk
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| {
                choices
                    .iter()
                    .find(|choice| choice.get("index").and_then(Value::as_u64).unwrap_or(0) == 0)
            });
        if let Some(choice) = first {
            self.choice(choice)?;
        }
        Ok(false)
    }

    /// Takes the first choice's part of one chunk.
    fn choice(&mut self, choice: &Value) -> Result<(), StreamError> {
        if let Some(finish) = choice
            .get("finish_reason")
            .filter(|reason| !reason.is_null())
        {
            self.finish = Some(finish.clone());
        }
        let Some(delta) = choice.get("delta") else {
            return Ok(());
        };
        if let Some(role) = delta.get("role").and_then(Value::as_str) {
            self.role.get_or_insert_with(|| role.to_owned());
        }
        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            self.content.get_or_insert_with(String::new).push_str(text);
        }
        for field in THINKING_FIELDS {
            if let Some(text) = delta.get(field).and_then(Value::as_str) {
                match self.thinking.iter_mut().find(|(name, _)| name == field) {
                    Some((_, kept)) => kept.push_str(text),
                    None => self.thinking.push((field.to_owned(), text.to_owned())),
                }
            }
        }
        if let Some(parts) = delta.get(THINKING_PARTS).and_then(Value::as_array) {
            let kept = self.parts.get_or_insert_with(Vec::new);
            for part in parts {
                thinking_part(kept, part);
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (at, part) in calls.iter().enumerate() {
                self.call(at, part)?;
            }
        }
        Ok(())
    }

    /// Takes part of a tool call, the `at`-th in its chunk.
    ///
    /// Its `index` says which call it is, whatever number a server starts
    /// from; without one, a new `id` starts a call, and a part with
    /// neither goes on the last. Calls keep the order they first came in,
    /// at most [`MAX_STREAMED_TOOL_CALLS`].
    fn call(&mut self, at: usize, part: &Value) -> Result<(), StreamError> {
        let id = part
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let key = match (part.get("index").and_then(Value::as_u64), id) {
            (Some(index), _) => Key::Index(index),
            // The call that id began, however it was keyed then.
            (None, Some(id)) => self
                .calls
                .iter()
                .find(|(_, call)| call.id.as_deref() == Some(id))
                .map_or_else(|| Key::Id(id.to_owned()), |(key, _)| key.clone()),
            (None, None) => self
                .calls
                .last()
                .map_or(Key::Place(at), |(key, _)| key.clone()),
        };
        let place = match self.calls.iter().position(|(kept, _)| *kept == key) {
            Some(place) => place,
            None if self.calls.len() < MAX_STREAMED_TOOL_CALLS => {
                self.calls.push((key, Call::default()));
                self.calls.len() - 1
            }
            None => return Err(bad("a streamed reply has too many tool calls")),
        };
        let (_, call) = self
            .calls
            .get_mut(place)
            .ok_or_else(|| bad("a streamed reply lost its place"))?;
        if let Some(id) = id {
            call.id.get_or_insert_with(|| id.to_owned());
        }
        if let Some(kind) = part.get("type").and_then(Value::as_str) {
            call.kind.get_or_insert_with(|| kind.to_owned());
        }
        if let Some(function) = part.get("function") {
            if let Some(name) = function
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
            {
                call.name.get_or_insert_with(|| name.to_owned());
            }
            if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                call.arguments.push_str(arguments);
            }
        }
        Ok(())
    }

    /// The JSON reply the stream made.
    fn finish(self) -> Result<Value, StreamError> {
        if self.chunks == 0 {
            return Err(bad("the stream had no chunks"));
        }
        // A stream that stops with neither said was cut off on its way:
        // half an answer isn't taken for the whole.
        if !self.done && self.finish.is_none() {
            return Err(bad("the stream ended before the reply did"));
        }
        let mut message = Map::new();
        message.insert(
            String::from("role"),
            Value::from(self.role.unwrap_or_else(|| String::from("assistant"))),
        );
        message.insert(
            String::from("content"),
            self.content.map_or(Value::Null, Value::from),
        );
        for (field, text) in self.thinking {
            message.insert(field, Value::from(text));
        }
        if let Some(parts) = self.parts {
            message.insert(String::from(THINKING_PARTS), Value::Array(parts));
        }
        if !self.calls.is_empty() {
            let calls: Vec<Value> = self
                .calls
                .into_iter()
                .map(|(_, call)| {
                    json!({
                        "id": call.id,
                        "type": call.kind.unwrap_or_else(|| String::from("function")),
                        "function": {"name": call.name, "arguments": call.arguments},
                    })
                })
                .collect();
            message.insert(String::from("tool_calls"), Value::Array(calls));
        }
        let mut reply = Map::new();
        for (field, value) in [
            ("id", self.id),
            ("model", self.model),
            ("created", self.created),
        ] {
            if let Some(value) = value {
                reply.insert(String::from(field), value);
            }
        }
        reply.insert(String::from("object"), Value::from("chat.completion"));
        reply.insert(
            String::from("choices"),
            json!([{
                "index": 0,
                "message": Value::Object(message),
                "finish_reason": self.finish.unwrap_or(Value::Null),
            }]),
        );
        if let Some(usage) = self.usage {
            reply.insert(String::from("usage"), usage);
        }
        if let Some(tier) = self.service_tier {
            reply.insert(String::from("service_tier"), tier);
        }
        if let Some(provider) = self.provider {
            reply.insert(String::from("provider"), Value::from(provider));
        }
        Ok(Value::Object(reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `events` as a server sends them: each a `data:` line and a blank
    /// line, then `[DONE]`.
    fn sent(events: &[Value]) -> Vec<u8> {
        let mut body = String::new();
        for event in events {
            body.push_str("data: ");
            body.push_str(&event.to_string());
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        body.into_bytes()
    }

    /// The first choice's field at `path`, in a reply put back together.
    fn first(reply: &Value, path: &str) -> Value {
        reply
            .pointer(&format!("/choices/0/{path}"))
            .cloned()
            .unwrap_or_default()
    }

    fn delta(delta: &Value) -> Value {
        json!({"id": "c1", "model": "m", "choices": [{"index": 0, "delta": delta, "finish_reason": null}]})
    }

    #[test]
    fn a_stream_is_told_from_one_json_reply() {
        for stream in [
            &b"data: {}"[..],
            b"\n\ndata: {}",
            b": OPENROUTER PROCESSING\n\n",
            b"event: x",
            b"id: 7\n",
            b"retry: 3000\n",
        ] {
            assert!(is_stream(stream), "{}", String::from_utf8_lossy(stream));
        }
        for whole in [&b"{\"choices\":[]}"[..], b"  {}", b"", b"[]", b"dat"] {
            assert!(!is_stream(whole), "{}", String::from_utf8_lossy(whole));
        }
    }

    #[test]
    fn text_and_thinking_are_joined_in_order_with_the_last_usage() {
        let body = sent(&[
            delta(&json!({"role": "assistant", "content": ""})),
            delta(&json!({"reasoning": "Let me "})),
            delta(&json!({"reasoning": "think."})),
            delta(&json!({"content": "Hello"})),
            delta(&json!({"content": ", world"})),
            json!({"id": "c1", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
            json!({"id": "c1", "choices": [], "usage": {"prompt_tokens": 9, "completion_tokens": 7}}),
        ]);
        let reply = assemble(&body).unwrap();
        assert_eq!(
            reply,
            json!({
                "id": "c1", "model": "m", "object": "chat.completion",
                "choices": [{"index": 0, "finish_reason": "stop", "message": {
                    "role": "assistant", "content": "Hello, world", "reasoning": "Let me think.",
                }}],
                "usage": {"prompt_tokens": 9, "completion_tokens": 7},
            })
        );
    }

    #[test]
    fn tool_calls_are_joined_by_index() {
        let body = sent(&[
            delta(
                &json!({"tool_calls": [{"index": 0, "id": "call_a", "type": "function", "function": {"name": "read", "arguments": ""}}]}),
            ),
            delta(
                &json!({"tool_calls": [{"index": 1, "id": "call_b", "function": {"name": "list", "arguments": "{}"}}]}),
            ),
            delta(&json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"path\":"}}]})),
            delta(&json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"a.txt\"}"}}]})),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
        ]);
        let reply = assemble(&body).unwrap();
        assert_eq!(
            first(&reply, "message/tool_calls"),
            json!([
                {"id": "call_a", "type": "function", "function": {"name": "read", "arguments": "{\"path\":\"a.txt\"}"}},
                {"id": "call_b", "type": "function", "function": {"name": "list", "arguments": "{}"}},
            ])
        );
        assert_eq!(
            first(&reply, "message/content"),
            Value::Null,
            "no text said"
        );
        assert_eq!(first(&reply, "finish_reason"), "tool_calls");
    }

    /// A reply's thinking in parts is put back together as `OpenRouter`'s own
    /// client does: pieces of text or of a summary go on the one before, a
    /// signature ends its part, and a sealed one is kept as it came (#996).
    /// Each here has an id of its own: one that came before is left out when
    /// they're sent back, and not here.
    #[test]
    fn thinking_in_parts_is_joined_piece_by_piece() {
        let parts = |parts: Value| delta(&json!({"reasoning_details": parts}));
        let text = |text: Value| json!({"type": "reasoning.text", "text": text, "index": 0, "format": "anthropic-claude-v1"});
        let sealed = |data: &str| json!({"type": "reasoning.encrypted", "data": data, "id": format!("rs_{data}"), "index": 0});
        let body = sent(&[
            parts(json!([text(json!("Let me "))])),
            parts(
                json!([{"type": "reasoning.text", "text": "think.", "signature": "", "id": null, "index": 1}]),
            ),
            parts(json!([{"type": "reasoning.text", "signature": "sig-1", "id": "t1"}])),
            parts(json!([text(json!("And more."))])),
            parts(json!([sealed("AAAA"), sealed("BBBB")])),
            parts(json!([{"type": "reasoning.summary", "summary": "First, "}])),
            parts(
                json!([{"type": "reasoning.summary", "summary": "then.", "format": "openai-responses-v1"}]),
            ),
            parts(json!([text(json!("Last."))])),
            parts(json!([{"type": "other", "text": "a"}, {"type": "other", "text": "b"}, 7])),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
        ]);
        let reply = assemble(&body).unwrap();
        assert_eq!(
            first(&reply, "message/reasoning_details"),
            json!([
                {"type": "reasoning.text", "text": "Let me think.", "index": 0, "id": "t1",
                 "format": "anthropic-claude-v1", "signature": "sig-1"},
                text(json!("And more.")),
                sealed("AAAA"),
                sealed("BBBB"),
                {"type": "reasoning.summary", "summary": "First, then.", "format": "openai-responses-v1"},
                text(json!("Last.")),
                {"type": "other", "text": "a"},
                {"type": "other", "text": "b"},
                7,
            ])
        );
    }

    /// An empty list is kept as one, and a field that isn't a list is none:
    /// nothing is made up of either.
    #[test]
    fn a_reply_has_parts_only_when_it_sent_a_list() {
        let parts = |parts: &Value| {
            let end = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
            let chunk = delta(&json!({"reasoning_details": parts, "content": "Hi"}));
            let reply = assemble(&sent(&[chunk, end])).unwrap();
            reply
                .pointer("/choices/0/message/reasoning_details")
                .cloned()
        };
        assert_eq!(parts(&json!([])), Some(json!([])));
        for none in [json!(null), json!("x"), json!({"type": "reasoning.text"})] {
            assert_eq!(parts(&none), None, "{none}");
        }
    }

    /// Ollama sends `reasoning_content`'s other name, comments and CRLF
    /// line ends are ignored, and one event may span `data:` lines.
    #[test]
    fn what_servers_differ_in_reads_the_same() {
        let body = b": keep-alive\r\n\r\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\r\n\r\nevent: message\r\ndata: {\"choices\":[{\"delta\":\r\ndata: {\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\r\n\r\ndata: [DONE]\r\n\r\n";
        let reply = assemble(body).unwrap();
        assert_eq!(first(&reply, "message/reasoning_content"), "hm");
        assert_eq!(first(&reply, "message/content"), "ok");
        assert_eq!(first(&reply, "finish_reason"), "stop");
        assert!(reply.get("usage").is_none(), "no usage sent, none made up");
        assert!(
            reply.get("service_tier").is_none(),
            "no tier sent, none made up"
        );
    }

    /// The tier a stream ran at is kept, as the last chunk that says one
    /// says it, so its count is priced at it.
    #[test]
    fn the_tier_a_stream_ran_at_is_kept() {
        let body = sent(&[
            json!({"service_tier": "default", "choices": [{"index": 0, "delta": {"content": "Hi"}}]}),
            json!({"service_tier": null, "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
            json!({"service_tier": "fast", "choices": [], "usage": {"prompt_tokens": 9, "completion_tokens": 7}}),
        ]);
        let reply = assemble(&body).unwrap();
        assert_eq!(reply.get("service_tier"), Some(&json!("fast")));
        assert_eq!(first(&reply, "message/content"), "Hi");
    }

    /// Who a relay says served the stream is kept, as the first chunk that
    /// names them does; none is made up, and only a name counts.
    #[test]
    fn who_served_a_stream_is_kept() {
        let chunk = |provider: Value| json!({"provider": provider, "choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": "stop"}]});
        for (said, kept) in [
            (vec![json!("A host"), json!("Another")], Some("A host")),
            (
                vec![Value::Null, json!(""), json!("A host")],
                Some("A host"),
            ),
            (vec![json!({"name": "x"}), json!(7)], None),
            (vec![Value::Null], None),
        ] {
            let chunks: Vec<Value> = said.iter().cloned().map(chunk).collect();
            let reply = assemble(&sent(&chunks)).unwrap();
            assert_eq!(
                reply.get("provider"),
                kept.map(Value::from).as_ref(),
                "{said:?}"
            );
        }
        let unnamed =
            json!({"choices": [{"index": 0, "delta": {"content": "Hi"}, "finish_reason": "stop"}]});
        assert!(
            assemble(&sent(&[unnamed]))
                .unwrap()
                .get("provider")
                .is_none()
        );
    }

    /// A choice other than the first, and anything after `[DONE]`, are
    /// left out; a stream that said why it finished but not `[DONE]`
    /// keeps what came.
    #[test]
    fn only_the_first_choice_up_to_done_is_the_reply() {
        let mut body = sent(&[
            json!({"choices": [{"index": 1, "delta": {"content": "other"}}, {"index": 0, "delta": {"content": "first"}}]}),
        ]);
        body.extend_from_slice(b"data: {\"choices\":[{\"delta\":{\"content\":\" after\"}}]}\n\n");
        assert_eq!(first(&assemble(&body).unwrap(), "message/content"), "first");
        let cut = b"data: {\"choices\":[{\"delta\":{\"content\":\"so far\"},\"finish_reason\":\"length\"}]}";
        let reply = assemble(cut).unwrap();
        assert_eq!(first(&reply, "message/content"), "so far");
        assert_eq!(first(&reply, "finish_reason"), "length");
    }

    #[test]
    fn hundreds_of_tool_calls_at_once_are_read_in_order() {
        // As a model asked for 300 files sends them (#1057).
        let events: Vec<Value> = (0..300)
            .map(|at| {
                delta(&json!({"tool_calls": [
                    {"index": at, "id": format!("c{at}"), "function": {"name": "f", "arguments": "{}"}}
                ]}))
            })
            .chain([json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]})])
            .collect();
        let calls = first(&assemble(&sent(&events)).unwrap(), "message/tool_calls");
        let ids: Vec<&Value> = calls
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|call| call.get("id"))
            .collect();
        let want: Vec<Value> = (0..300).map(|at| json!(format!("c{at}"))).collect();
        assert_eq!(ids, want.iter().collect::<Vec<_>>());
        assert_eq!(MAX_STREAMED_TOOL_CALLS, 512);
    }

    #[test]
    fn a_stream_that_isnt_one_is_a_bad_response() {
        // Any other result reads as no reason, which every check below fails.
        // What it says, a bad stream or an error sent mid-stream.
        let error = |body: &[u8]| {
            assemble(body)
                .err()
                .map(|error| error.to_string())
                .unwrap_or_default()
        };
        assert!(error(b"data: {not json\n\n").contains("not JSON"));
        assert!(error(b"data: [1]\n\n").contains("not a JSON object"));
        assert!(error(b": only a comment\n\n").contains("no chunks"));
        assert!(error(b"data: [DONE]\n\n").contains("no chunks"));
        // No more tool calls than the most, whatever their indexes.
        let calls = |count: u64| {
            let parts: Vec<Value> = (0..count)
                .map(|at| json!({"index": at * 1000, "id": format!("c{at}"), "function": {"name": "f", "arguments": "{}"}}))
                .collect();
            sent(&[delta(&json!({"tool_calls": parts}))])
        };
        let most = u64::try_from(MAX_STREAMED_TOOL_CALLS).unwrap();
        assert_eq!(
            first(&assemble(&calls(most)).unwrap(), "message/tool_calls")
                .as_array()
                .map(Vec::len),
            Some(MAX_STREAMED_TOOL_CALLS)
        );
        assert!(error(&calls(most + 1)).contains("too many tool calls"));
        // One that stops with neither [DONE] nor a finish reason was cut
        // off on its way.
        let cut = b"data: {\"choices\":[{\"delta\":{\"content\":\"half an ans\"}}]}\n\n";
        assert!(error(cut).contains("ended before the reply did"));
        let long = "x".repeat(1000);
        let said = error(format!("data: {}\n\n", json!({"error": {"message": long}})).as_bytes());
        assert!(said.contains("error mid-stream"), "{said}");
        assert!(said.len() < 400, "said in part: {}", said.len());
        let plain = error(b"data: {\"error\":\"rate limited\"}\n\n");
        assert!(plain.contains("rate limited"), "{plain}");
        // The status it stands for: its code, a number or the text of one,
        // from 100 to 599 (WO-064 slice 3).
        // Some(status) for an error sent mid-stream, None for anything else.
        let status = |error: Value| match assemble(
            format!("data: {}\n\n", json!({"error": error})).as_bytes(),
        ) {
            Err(StreamError::FailedMidStream { status, .. }) => Some(status),
            _ => None,
        };
        assert_eq!(status(json!({"code": 502})), Some(Some(502)));
        assert_eq!(status(json!({"code": " 429 "})), Some(Some(429)));
        assert_eq!(status(json!({"code": 100})), Some(Some(100)));
        assert_eq!(status(json!({"code": "599"})), Some(Some(599)));
        for code in [
            json!(99),
            json!(600),
            json!(-1),
            json!("abc"),
            json!(70_000),
            Value::Null,
        ] {
            assert_eq!(status(json!({"code": code})), Some(None), "{code}");
        }
        assert_eq!(status(json!("plain")), Some(None));
        // An `error` that is null is no error.
        let body = sent(&[json!({"error": null, "choices": [{"delta": {"content": "fine"}}]})]);
        assert_eq!(first(&assemble(&body).unwrap(), "message/content"), "fine");
    }

    /// A call's index is a name, not a place: one server starts at 1 and
    /// skips. Without an index, a new id starts a call and a part with
    /// neither goes on the last; an empty id or name is no id or name.
    #[test]
    fn tool_calls_are_told_apart_however_a_server_numbers_them() {
        let body = sent(&[
            delta(
                &json!({"tool_calls": [{"index": 1, "id": "", "function": {"name": "", "arguments": ""}}]}),
            ),
            delta(
                &json!({"tool_calls": [{"index": 1, "id": "a", "function": {"name": "read", "arguments": "{\"pa"}}]}),
            ),
            delta(
                &json!({"tool_calls": [{"index": 3, "id": "b", "function": {"name": "list", "arguments": "{}"}}]}),
            ),
            delta(&json!({"tool_calls": [{"index": 1, "function": {"arguments": "th\""}}]})),
            // Its index dropped, its id kept: the same call still.
            delta(&json!({"tool_calls": [{"id": "a", "function": {"arguments": ":1}"}}]})),
            json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        ]);
        assert_eq!(
            first(&assemble(&body).unwrap(), "message/tool_calls"),
            json!([
                {"id": "a", "type": "function", "function": {"name": "read", "arguments": "{\"path\":1}"}},
                {"id": "b", "type": "function", "function": {"name": "list", "arguments": "{}"}},
            ])
        );
        let unnumbered = sent(&[
            delta(
                &json!({"tool_calls": [{"id": "a", "function": {"name": "read", "arguments": "{"}}]}),
            ),
            delta(&json!({"tool_calls": [{"function": {"arguments": "}"}}]})),
            delta(
                &json!({"tool_calls": [{"id": "b", "function": {"name": "list", "arguments": "{}"}}]}),
            ),
            delta(&json!({"tool_calls": [{"id": "a", "function": {"arguments": ""}}]})),
        ]);
        assert_eq!(
            first(&assemble(&unnumbered).unwrap(), "message/tool_calls"),
            json!([
                {"id": "a", "type": "function", "function": {"name": "read", "arguments": "{}"}},
                {"id": "b", "type": "function", "function": {"name": "list", "arguments": "{}"}},
            ])
        );
    }
}
