//! A Responses API reply sent as server-sent events (WO-066 slice 3), put
//! back together into the one JSON reply the same request would have had
//! unstreamed.
//!
//! `OpenAI`'s Responses API streams a reply as typed events, each one's
//! `data` naming its `type`:
//! - `response.created` (and `response.in_progress`, `response.queued`):
//!   the response as it starts;
//! - for each output item, `response.output_item.added`, the deltas of its
//!   parts, and `response.output_item.done` with the item whole;
//! - one of `response.completed`, `response.incomplete` or
//!   `response.failed`, with the response as it ended: its status, its
//!   usage and how it stopped.
//!
//! An `error` event says the provider failed after its `200`.
//!
//! Put back together:
//! - each output item as `response.output_item.done` gave it, in its
//!   place. That's the event `OpenAI` says to take a reasoning item's
//!   `encrypted_content` from: the one in `response.output_item.added`
//!   may be incomplete.
//! - **The deltas must agree with it.** A message's text and refusal, a
//!   call's arguments, a custom tool's input, and a reasoning item's
//!   summary and text, each joined from its deltas, must be what its
//!   finished item says. So the reply the agent reads is the one its
//!   deltas spell out, and an echo split across deltas is in the text
//!   the egress scrub reads.
//! - the rest of the response, its status and usage among them, as the
//!   event that ended it gave it. The status is the one that event's type
//!   says, whatever its response claims.
//!
//! It lives in the contract crate, beside [`crate::chat_stream`] and
//! [`crate::messages_stream`], so the egress authority reads a reply with
//! the same code the agent does.
//!
//! Field and event names are `OpenAI`'s, as its API reference and its
//! Python library's types name them (read 2026-12-04).

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::chat_stream::StreamError;

/// The most output items one streamed reply may carry: more is a
/// malformed stream, not an allocation the server chooses. Each tool call
/// is one, and a model may make hundreds at once (#1057).
pub const MAX_STREAMED_ITEMS: usize = 512;

/// The most parts one item may carry (its content, or its reasoning
/// summary): an index past it is a malformed stream.
pub const MAX_STREAMED_PARTS: u64 = 64;

/// How much of a provider's error, sent mid-stream, is said.
const ERROR_SAID: usize = 300;

/// The JSON reply the Responses stream `body` makes, put back together.
///
/// # Errors
///
/// [`StreamError::Bad`] when the stream isn't one:
/// - an event that isn't a JSON object, or has no `type`;
/// - an item added twice, or more than [`MAX_STREAMED_ITEMS`];
/// - a delta, or a finished item, for an item never added, or one already
///   finished; a delta that names a part past [`MAX_STREAMED_PARTS`], or
///   another item's id;
/// - a finished item that isn't what its deltas joined, or names another
///   item's id;
/// - no event at all, or an end with no `response.completed` or
///   `response.incomplete`;
/// - a completed response with an item left unfinished;
/// - an event after the end other than `[DONE]`, which a reader that kept
///   on would join, and this one wouldn't.
///
/// [`StreamError::FailedMidStream`] for an `error` event or a
/// `response.failed`, said in part.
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
                let event = data.join("\n");
                if ended {
                    // `[DONE]` closes a chat-completions stream; one sent
                    // after the end says nothing more.
                    if event.trim() != "[DONE]" {
                        return Err(bad("the stream went on after it ended"));
                    }
                } else {
                    ended = reply.event(&event)?;
                }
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

/// Why a stream isn't one.
fn bad(reason: impl Into<String>) -> StreamError {
    StreamError::Bad {
        reason: reason.into(),
    }
}

/// A part of an item that deltas spell out, and where in the finished
/// item it is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// A message's `content[i].text`.
    Text,
    /// A message's `content[i].refusal`.
    Refusal,
    /// A function call's `arguments`.
    Arguments,
    /// A custom tool call's `input`.
    Input,
    /// A reasoning item's `summary[i].text`.
    Summary,
    /// A reasoning item's `content[i].text`.
    Reasoning,
}

impl Part {
    /// The part a delta event's `kind` adds to, and the field naming
    /// which of its item's parts, if it's one.
    fn of(kind: &str) -> Option<(Self, Option<&'static str>)> {
        Some(match kind {
            "response.output_text.delta" => (Self::Text, Some("content_index")),
            "response.refusal.delta" => (Self::Refusal, Some("content_index")),
            "response.function_call_arguments.delta" => (Self::Arguments, None),
            "response.custom_tool_call_input.delta" => (Self::Input, None),
            "response.reasoning_summary_text.delta" => (Self::Summary, Some("summary_index")),
            "response.reasoning_text.delta" => (Self::Reasoning, Some("content_index")),
            _ => return None,
        })
    }

    /// What the finished `item` says of the part at `index`.
    fn in_item(self, item: &Map<String, Value>, index: u64) -> Option<&str> {
        let nth = |list: &str| {
            let index = usize::try_from(index).ok()?;
            item.get(list)?.as_array()?.get(index)
        };
        match self {
            Self::Text | Self::Reasoning => nth("content")?.get("text")?.as_str(),
            Self::Refusal => nth("content")?.get("refusal")?.as_str(),
            Self::Arguments => item.get("arguments")?.as_str(),
            Self::Input => item.get("input")?.as_str(),
            Self::Summary => nth("summary")?.get("text")?.as_str(),
        }
    }
}

/// One output item, as far as it has come.
struct Item {
    /// The item as it was added, or once finished, as it finished.
    fields: Map<String, Value>,
    /// Its parts, each joined from its deltas, until it finishes.
    joined: BTreeMap<(Part, u64), String>,
    /// Whether `response.output_item.done` gave it whole.
    done: bool,
}

impl Item {
    /// The item's own id, when it names one.
    fn id(&self) -> Option<&str> {
        self.fields.get("id").and_then(Value::as_str)
    }
}

/// A streamed reply as far as it has come.
#[derive(Default)]
struct Reply {
    events: usize,
    items: BTreeMap<u64, Item>,
    /// The response as the event that ended it gave it, and whether it
    /// completed.
    end: Option<(Map<String, Value>, bool)>,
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
        if let Some((part, index_field)) = Part::of(kind) {
            self.delta(event, part, index_field)?;
            return Ok(false);
        }
        match kind {
            "response.output_item.added" => self.added(event)?,
            "response.output_item.done" => self.finished(event)?,
            "response.completed" | "response.incomplete" => {
                let Some(Value::Object(response)) = event.get("response") else {
                    return Err(bad("a stream ended with no response"));
                };
                let completed = kind == "response.completed";
                self.end = Some((response.clone(), completed));
                return Ok(true);
            }
            "response.failed" => {
                return Err(failed(
                    event
                        .get("response")
                        .and_then(|response| response.get("error")),
                ));
            }
            "error" => return Err(failed(Some(&Value::Object(event.clone())))),
            // The response as it starts, a part's own start and end, a
            // text's end, an annotation (the finished item carries
            // each), and any event a later API adds: none says what the
            // finished items don't.
            _ => {}
        }
        Ok(false)
    }

    /// Takes `response.output_item.added`.
    fn added(&mut self, event: &Map<String, Value>) -> Result<(), StreamError> {
        let index = index_of(event)?;
        let Some(Value::Object(item)) = event.get("item") else {
            return Err(bad("a stream added an item that isn't one"));
        };
        if self.items.contains_key(&index) {
            return Err(bad("a stream added an item twice"));
        }
        if self.items.len() >= MAX_STREAMED_ITEMS {
            return Err(bad("a streamed reply has too many output items"));
        }
        self.items.insert(
            index,
            Item {
                fields: item.clone(),
                joined: BTreeMap::new(),
                done: false,
            },
        );
        Ok(())
    }

    /// The item an event names, still being sent: by its place, and by
    /// its id too when both name one.
    fn open(&mut self, event: &Map<String, Value>) -> Result<&mut Item, StreamError> {
        let index = index_of(event)?;
        let item = self
            .items
            .get_mut(&index)
            .ok_or_else(|| bad("a stream sent to an item it never added"))?;
        if item.done {
            return Err(bad("a stream sent to an item after it finished"));
        }
        if let (Some(named), Some(id)) = (event.get("item_id").and_then(Value::as_str), item.id()) {
            if named != id {
                return Err(bad("a stream sent to an item by another's id"));
            }
        }
        Ok(item)
    }

    /// Takes a delta to `part` of its item.
    fn delta(
        &mut self,
        event: &Map<String, Value>,
        part: Part,
        index_field: Option<&str>,
    ) -> Result<(), StreamError> {
        let index = match index_field {
            Some(field) => event
                .get(field)
                .and_then(Value::as_u64)
                .ok_or_else(|| bad("a stream sent a delta that names no part"))?,
            None => 0,
        };
        if index >= MAX_STREAMED_PARTS {
            return Err(bad("a streamed item has too many parts"));
        }
        let delta = event
            .get("delta")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("a stream sent a delta that isn't text"))?;
        self.open(event)?
            .joined
            .entry((part, index))
            .or_default()
            .push_str(delta);
        Ok(())
    }

    /// Takes `response.output_item.done`: the item whole, which must say
    /// what its deltas joined.
    fn finished(&mut self, event: &Map<String, Value>) -> Result<(), StreamError> {
        let Some(Value::Object(whole)) = event.get("item") else {
            return Err(bad("a stream finished an item that isn't one"));
        };
        let item = self.open(event)?;
        if let (Some(was), Some(is)) = (item.id(), whole.get("id").and_then(Value::as_str)) {
            if was != is {
                return Err(bad("a stream finished an item as another"));
            }
        }
        for ((part, index), joined) in &item.joined {
            if part.in_item(whole, *index) != Some(joined.as_str()) {
                return Err(bad("a stream finished an item other than its deltas said"));
            }
        }
        item.fields.clone_from(whole);
        item.joined.clear();
        item.done = true;
        Ok(())
    }

    /// The JSON reply the stream made.
    fn finish(self) -> Result<Value, StreamError> {
        if self.events == 0 {
            return Err(bad("the stream had no events"));
        }
        // A stream that stops before its end was cut off on its way: half
        // an answer isn't taken for the whole.
        let Some((mut reply, completed)) = self.end else {
            return Err(bad("the stream ended before the response did"));
        };
        if completed && self.items.values().any(|item| !item.done) {
            return Err(bad("a completed response left an item unfinished"));
        }
        // An incomplete response keeps only what finished: half an item,
        // a reasoning item's sealed content among it, isn't one to send
        // back.
        let output = self
            .items
            .into_values()
            .filter(|item| item.done)
            .map(|item| Value::Object(item.fields))
            .collect();
        reply.insert(String::from("output"), Value::Array(output));
        reply.insert(
            String::from("status"),
            Value::from(if completed { "completed" } else { "incomplete" }),
        );
        reply
            .entry("object")
            .or_insert_with(|| Value::from("response"));
        Ok(Value::Object(reply))
    }
}

/// The item an event names by its place.
fn index_of(event: &Map<String, Value>) -> Result<u64, StreamError> {
    event
        .get("output_index")
        .and_then(Value::as_u64)
        .ok_or_else(|| bad("a stream event names no output item"))
}

/// The HTTP status an error's `code` stands for, as the API answers it
/// unstreamed, when it's one of those.
fn status_of(code: &str) -> Option<u16> {
    Some(match code {
        "invalid_prompt" => 400,
        "rate_limit_exceeded" => 429,
        "server_error" => 500,
        _ => return None,
    })
}

/// What an error says, in part, as a failure: an `error` event, or a
/// failed response's `error`, each with a `code` and a `message` at its
/// top or, as a relay may send it, inside an `error` of its own.
fn failed(error: Option<&Value>) -> StreamError {
    let field = |name: &str| {
        error
            .and_then(|error| error.get(name))
            .or_else(|| error?.get("error")?.get(name))
            .and_then(Value::as_str)
    };
    let said = field("message").map_or_else(
        || error.map_or_else(String::new, Value::to_string),
        str::to_owned,
    );
    StreamError::FailedMidStream {
        status: field("code").and_then(status_of),
        said: said.chars().take(ERROR_SAID).collect(),
    }
}

#[cfg(test)]
#[path = "responses_stream_tests.rs"]
mod tests;
