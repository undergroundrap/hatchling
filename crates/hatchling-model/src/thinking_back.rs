//! A run's own thinking, sent back with the tool calls it came with (#996).
//!
//! A model that thinks before it calls a tool has to start over after each
//! result when its thinking isn't there. `OpenRouter` gives a reply's
//! thinking in parts (`reasoning_details`) and takes them back on the same
//! message, unchanged and in order. So the chat-completions provider keeps
//! each tool-call turn's parts for its run, and sends them back by the rules
//! the Messages provider has for its own ([`crate::messages`]):
//!
//! - **Only after the same history:** the same tools, the same messages, and
//!   the same earlier turns with their thinking or without it. A turn the
//!   loop recorded otherwise, or shortened, goes as the loop recorded it.
//! - **Whole, or none of it.** A turn with a part that isn't of a kind known
//!   here, one that isn't signed where its maker signs them, or one that
//!   would have to be changed first (by the session's redaction, or as it
//!   holds a tag of Hatchling's own note) goes without its thinking.
//! - **A call that offers no tools**, a run's last, sends none: tools that
//!   changed would fail the check of what a signed part came after.
//! - **Bounded** ([`most_kept`]). Past it all of it is let go, and the turns
//!   after that start anew.
//!
//! It's the model's own turn, in a field of its own of the agent's message:
//! never the owner's words, an instruction or a source. It's held here, in
//! the run's provider, and goes when that does. The loop's record of the
//! conversation never has it.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::chat_stream::THINKING_PARTS;
use hatchling_loop::tool::{ToolCall, ToolDescription};
use hatchling_loop::{Message, ModelAction};
use serde_json::Value;

use crate::messages::{add_to_key, made, made_by};
use crate::redact::Redactor;

/// The most bytes of thinking a run sends back: a quarter of the most a
/// request may be.
const MOST_KEPT: usize = 256 << 10;

/// The fields a part of thinking may have, each text, a number or none. A
/// part with another isn't sent back: the egress policy reads a request
/// whole, and refuses what it doesn't take anywhere in it.
const PART_FIELDS: [&str; 8] = [
    "type",
    "text",
    "summary",
    "data",
    "signature",
    "id",
    "format",
    "index",
];

/// What sealed thinking reads as in a stream that leaves it out.
const LEFT_OUT: &str = "[REDACTED]";

/// The most bytes of thinking kept for a model with `window`: no more than
/// a quarter of it, at three bytes a token
/// ([`hatchling_loop::BYTES_PER_TOKEN`]), so thinking alone never fills it.
fn most_kept(window: Option<u32>) -> usize {
    window
        .and_then(|window| usize::try_from(window / 4).ok())
        .map_or(MOST_KEPT, |tokens| tokens.saturating_mul(3).min(MOST_KEPT))
}

/// One tool-call turn's thinking, as its reply gave it.
struct Kept {
    /// What the loop will record of the turn ([`made`]).
    made: String,
    /// Its parts, in order.
    parts: Vec<Value>,
    /// Its calls' ids, when they can go back too: some makers' sealed
    /// thinking names the call it came before.
    ids: Option<Vec<String>>,
    /// The size of its parts, in bytes.
    bytes: usize,
}

/// The thinking of one run's tool-call turns.
pub(super) struct ThinkingBack {
    /// By the history each was answered after ([`walk`]).
    turns: Mutex<BTreeMap<u64, Kept>>,
    /// The most bytes of it kept ([`most_kept`]).
    most: usize,
}

impl ThinkingBack {
    /// None yet, for a model with `window`.
    pub(super) fn new(window: Option<u32>) -> Self {
        Self {
            turns: Mutex::new(BTreeMap::new()),
            most: most_kept(window),
        }
    }

    fn turns(&self) -> MutexGuard<'_, BTreeMap<u64, Kept>> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts each turn's thinking back in `sent`, what the history `messages`
    /// is sent as, with its calls' own ids.
    pub(super) fn put_in(
        &self,
        sent: &mut [Value],
        messages: &[Message],
        tools: &[ToolDescription],
        redactor: &Redactor,
    ) {
        let turns = self.turns();
        let (back, _) = walk(&turns, messages, tools, redactor);
        let mut back = back.into_iter();
        let mut ids: Option<&[String]> = None;
        let mut results = 0;
        for message in sent {
            let Some(fields) = message.as_object_mut() else {
                continue;
            };
            if let Some(calls) = fields.get_mut("tool_calls").and_then(Value::as_array_mut) {
                let kept = back.next().flatten();
                ids = kept.and_then(|kept| kept.ids.as_deref());
                results = 0;
                for (call, id) in calls.iter_mut().zip(ids.unwrap_or_default()) {
                    if let Some(own) = call.get_mut("id") {
                        *own = Value::from(id.as_str());
                    }
                }
                if let Some(kept) = kept {
                    let parts = Value::Array(kept.parts.clone());
                    fields.insert(String::from(THINKING_PARTS), parts);
                }
            } else if let Some(own) = fields.get_mut("tool_call_id") {
                if let Some(id) = ids.and_then(|ids| ids.get(results)) {
                    *own = Value::from(id.as_str());
                }
                results += 1;
            }
        }
    }

    /// Keeps the thinking the `reply` to `messages` and `tools` came with,
    /// when it made `calls` and its thinking can go back as it is.
    pub(super) fn keep(
        &self,
        reply: &[u8],
        calls: &[ToolCall],
        messages: &[Message],
        tools: &[ToolDescription],
        redactor: &Redactor,
    ) {
        let Some((parts, ids)) = thinking_of(reply) else {
            return;
        };
        let bytes = parts.iter().map(|part| part.to_string().len()).sum();
        if bytes > self.most || !parts.iter().all(goes_back) {
            return;
        }
        let mut turns = self.turns();
        let held: usize = turns.values().map(|kept| kept.bytes).sum();
        if held.saturating_add(bytes) > self.most {
            // This turn came after them, so it goes without its own too.
            turns.clear();
            return;
        }
        let (_, key) = walk(&turns, messages, tools, redactor);
        let ids = usable(ids, calls.len(), &turns);
        let made = made_by(&ModelAction::ToolCalls(calls.to_vec()));
        turns.insert(
            key,
            Kept {
                made,
                parts,
                ids,
                bytes,
            },
        );
    }
}

/// For each of the history's tool-call turns, in order, the thinking that
/// goes back with it; and the history's key, which a turn answered after it
/// is kept by: of the tools, the messages, and which turns had theirs.
fn walk<'k>(
    turns: &'k BTreeMap<u64, Kept>,
    messages: &[Message],
    tools: &[ToolDescription],
    redactor: &Redactor,
) -> (Vec<Option<&'k Kept>>, u64) {
    let mut history = DefaultHasher::new();
    format!("{tools:?}").hash(&mut history);
    let mut back = Vec::new();
    for message in messages {
        if matches!(message, Message::ToolUse { .. }) {
            let kept = turns.get(&history.finish()).filter(|kept| {
                made(message).as_ref() == Some(&kept.made) && as_it_is(&kept.parts, redactor)
            });
            kept.is_some().hash(&mut history);
            back.push(kept);
        }
        add_to_key(&mut history, message);
    }
    (back, history.finish())
}

/// A reply's thinking in parts, and its calls' ids; `None` when it came with
/// no such field.
fn thinking_of(reply: &[u8]) -> Option<(Vec<Value>, Vec<String>)> {
    let mut reply: Value = serde_json::from_slice(reply).ok()?;
    let message = reply.pointer_mut("/choices/0/message")?;
    let Some(Value::Array(parts)) = message.get_mut(THINKING_PARTS).map(Value::take) else {
        return None;
    };
    let calls = message.get("tool_calls")?.as_array()?;
    let ids = calls
        .iter()
        .filter_map(|call| call.get("id")?.as_str().map(str::to_owned))
        .collect();
    Some((parts, ids))
}

/// Whether `part` is one of the three kinds `OpenRouter` names, holding
/// what it says, with no field but [`PART_FIELDS`].
fn goes_back(part: &Value) -> bool {
    let Some(fields) = part.as_object() else {
        return false;
    };
    let said = |field: &str| {
        fields
            .get(field)
            .and_then(Value::as_str)
            .filter(|said| !said.is_empty())
    };
    let known = match said("type") {
        Some("reasoning.text") => said("signature").is_some() || !signs(said("format")),
        Some("reasoning.summary") => fields.get("summary").is_some_and(Value::is_string),
        Some("reasoning.encrypted") => said("data").is_some_and(|data| data != LEFT_OUT),
        Some(_) | None => false,
    };
    known
        && fields.iter().all(|(field, value)| {
            PART_FIELDS.contains(&field.as_str()) && !value.is_object() && !value.is_array()
        })
}

/// Whether the maker of thinking in `format` signs its text, and refuses it
/// back unsigned: Anthropic and Google. So is one that doesn't say its
/// format taken to, as `OpenRouter`'s own client takes it.
fn signs(format: Option<&str>) -> bool {
    format.is_none_or(|format| format.starts_with("anthropic") || format.starts_with("google"))
}

/// Whether `parts` can go as they are: neither the session's redaction nor
/// what keeps Hatchling's note its own ([`hatchling_prompt::neutralize_note_tags`])
/// would change a word of them.
fn as_it_is(parts: &[Value], redactor: &Redactor) -> bool {
    parts
        .iter()
        .filter_map(Value::as_object)
        .flat_map(serde_json::Map::values)
        .filter_map(Value::as_str)
        .all(|said| {
            redactor.redact(said) == said && hatchling_prompt::neutralize_note_tags(said) == said
        })
}

/// A turn's own call `ids`, when its `calls` can go back by them: one each,
/// no two alike, none another kept turn's, and none as this provider writes
/// its own for a turn that goes as recorded.
fn usable(ids: Vec<String>, calls: usize, turns: &BTreeMap<u64, Kept>) -> Option<Vec<String>> {
    let taken = |id: &String| {
        id.starts_with("call-")
            || turns
                .values()
                .filter_map(|kept| kept.ids.as_ref())
                .any(|ids| ids.contains(id))
    };
    let alike = ids
        .iter()
        .enumerate()
        .any(|(at, id)| ids.iter().skip(at + 1).any(|other| other == id));
    (ids.len() == calls && !alike && !ids.iter().any(taken)).then_some(ids)
}

#[cfg(test)]
#[path = "thinking_back_tests.rs"]
mod tests;
