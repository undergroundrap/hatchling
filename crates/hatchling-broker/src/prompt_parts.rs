//! What fills a model call's prompt (WO-056), counted by the broker from
//! the request it forwards, never from anything the cell says about it.
//!
//! The model's server reports one exact number for a call, the tokens its
//! prompt read (`prompt_tokens`), and nothing per part. The broker measures
//! each part's bytes in the request body it forwarded, and splits that
//! exact total in proportion:
//!
//! - **System:** what Hatchling tells the model itself: the system (or
//!   developer) messages, `instructions`, and the line that opens a
//!   Messages conversation the agent's turn would have;
//! - **Tools:** the `tools` definitions;
//! - **Memory:** the recalled memory block, in the user's role, known by
//!   the label recall gives it;
//! - **Conversation:** everything else: the owner's words, the agent's and
//!   its thinking, tool calls and their results.
//!
//! Each API a model call speaks has them in its own places: chat
//! completions, Anthropic's Messages and `OpenAI`'s Responses (WO-066). The
//! request's path says which. A body that isn't what that API takes, or
//! holds what this doesn't know, gets no split rather than a wrong one.
//!
//! The split is by size, so each part is about right and their sum is the
//! server's count exactly. The app says so.

use hatchling_core::subagent::ContextParts;
use hatchling_egress::policy::endpoint_path;
use hatchling_model::messages::EARLIER;
use serde_json::{Value, json};

/// The label the recalled memory block begins with, as
/// `hatchling_memory::prompt::render_recalled` writes it.
const MEMORY_LABEL: &str = "[RECALLED-MEMORY ";

/// The blocks a chat-completions user message may hold.
const CHAT_BLOCKS: [&str; 1] = ["text"];

/// The blocks a Messages turn may hold.
const MESSAGES_BLOCKS: [&str; 5] = [
    "text",
    "thinking",
    "redacted_thinking",
    "tool_use",
    "tool_result",
];

/// The blocks a Responses message may hold.
const RESPONSES_BLOCKS: [&str; 2] = ["input_text", "output_text"];

/// A Responses request's items that aren't messages: the model's sealed
/// reasoning, its tool calls and their results.
const RESPONSES_ITEMS: [&str; 3] = ["reasoning", "function_call", "function_call_output"];

/// The bytes of each part of a model call's request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartBytes {
    /// What Hatchling tells the model itself.
    pub system: u64,
    /// The tool definitions.
    pub tools: u64,
    /// The recalled memory block.
    pub memory: u64,
    /// Everything else.
    pub conversation: u64,
}

impl PartBytes {
    /// Adds `value` to the instructions.
    fn add_system(&mut self, value: &Value) {
        self.system = self.system.saturating_add(json_len(value));
    }

    /// Adds `value` to the conversation.
    fn add_said(&mut self, value: &Value) {
        self.conversation = self.conversation.saturating_add(json_len(value));
    }

    /// Adds `turn`, the user's or the agent's, whose content is text or
    /// blocks of `kinds`: the memory block in a user's to the memory, and
    /// the rest to the conversation. `None` for a turn that isn't one.
    fn add_turn(&mut self, turn: &Value, kinds: &[&str]) -> Option<()> {
        let users = match role(turn)? {
            "user" => true,
            "assistant" => false,
            _ => return None,
        };
        let recalled =
            |text: Option<&str>| users && text.is_some_and(|text| text.starts_with(MEMORY_LABEL));
        let whole = json_len(turn);
        let memory = match turn.get("content")? {
            // Its one text is the block, so the message is.
            Value::String(text) if recalled(Some(text)) => whole,
            Value::String(_) => 0,
            Value::Array(blocks) => {
                let mut memory = 0_u64;
                for block in blocks {
                    if !kinds.contains(&kind(block)?) {
                        return None;
                    }
                    if recalled(block.get("text").and_then(Value::as_str)) {
                        memory = memory.saturating_add(json_len(block));
                    }
                }
                memory
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => return None,
        };
        self.memory = self.memory.saturating_add(memory);
        self.conversation = self
            .conversation
            .saturating_add(whole.saturating_sub(memory));
        Some(())
    }
}

/// Whose `turn` is.
fn role(turn: &Value) -> Option<&str> {
    turn.get("role").and_then(Value::as_str)
}

/// The type of `value`, a block or an item.
fn kind(value: &Value) -> Option<&str> {
    value.get("type").and_then(Value::as_str)
}

/// The bytes of each part of `body`, a model call to `path` as the broker
/// forwards it; `None` when it isn't one this knows.
#[must_use]
pub fn measure(path: &str, body: &[u8]) -> Option<PartBytes> {
    let request: Value = serde_json::from_slice(body).ok()?;
    let path = endpoint_path(path);
    let mut bytes = if path.ends_with("/chat/completions") {
        chat_completions(&request)?
    } else if path.ends_with("/messages") {
        messages(&request)?
    } else if path.ends_with("/responses") {
        responses(&request)?
    } else {
        return None;
    };
    if let Some(tools) = request.get("tools") {
        bytes.tools = json_len(tools);
    }
    Some(bytes)
}

/// A chat-completions request's parts, but its tools: each message is one
/// part's.
fn chat_completions(request: &Value) -> Option<PartBytes> {
    let mut bytes = PartBytes::default();
    for message in request.get("messages")?.as_array()? {
        match role(message)? {
            "system" | "developer" => bytes.add_system(message),
            "user" => bytes.add_turn(message, &CHAT_BLOCKS)?,
            "assistant" | "tool" => bytes.add_said(message),
            _ => return None,
        }
    }
    Some(bytes)
}

/// A Messages request's parts, but its tools: the system prompt is apart
/// from the turns, and a user's turn may hold the memory block beside what
/// they said and what the tools gave back.
fn messages(request: &Value) -> Option<PartBytes> {
    let mut bytes = PartBytes::default();
    match request.get("system") {
        None => {}
        Some(system @ (Value::String(_) | Value::Array(_))) => bytes.add_system(system),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) => return None,
    }
    let mut turns = request.get("messages")?.as_array()?.as_slice();
    // The line Hatchling opens a conversation with is before the agent's
    // turn. The same words from the owner, with no answer after, are theirs.
    if let [first, next, rest @ ..] = turns {
        if role(next) == Some("assistant") && *first == opening() {
            bytes.add_system(first);
            bytes.add_turn(next, &MESSAGES_BLOCKS)?;
            turns = rest;
        }
    }
    for turn in turns {
        bytes.add_turn(turn, &MESSAGES_BLOCKS)?;
    }
    Some(bytes)
}

/// The turn that opens a Messages conversation whose first is the agent's,
/// as the provider writes it.
fn opening() -> Value {
    json!({"role": "user", "content": [{"type": "text", "text": EARLIER}]})
}

/// A Responses request's parts, but its tools: the system prompt is
/// `instructions`, the developer's messages, or both, and what the model
/// thought, called and was given back are items of their own.
fn responses(request: &Value) -> Option<PartBytes> {
    let mut bytes = PartBytes::default();
    match request.get("instructions") {
        None => {}
        Some(instructions @ Value::String(_)) => bytes.add_system(instructions),
        Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_),
        ) => return None,
    }
    for item in request.get("input")?.as_array()? {
        match role(item) {
            Some("system" | "developer") => bytes.add_system(item),
            Some(_) => bytes.add_turn(item, &RESPONSES_BLOCKS)?,
            None if RESPONSES_ITEMS.contains(&kind(item)?) => bytes.add_said(item),
            // One that stands for what the server keeps, say.
            None => return None,
        }
    }
    Some(bytes)
}

/// `value`'s size as JSON, in bytes.
fn json_len(value: &Value) -> u64 {
    serde_json::to_vec(value).map_or(0, |json| u64::try_from(json.len()).unwrap_or(u64::MAX))
}

/// `total`, a call's prompt tokens as its server reported them, split in
/// proportion to `bytes`.
///
/// It's by largest remainder: each part is its share rounded down, and
/// what's left goes one at a time to the largest remainders (the earlier
/// part on a tie), so the parts sum to `total` exactly. A request with no
/// bytes at all is all conversation.
#[must_use]
pub fn split(total: u64, bytes: PartBytes) -> ContextParts {
    let sizes = [bytes.system, bytes.tools, bytes.memory, bytes.conversation];
    let sum: u128 = sizes.iter().map(|&size| u128::from(size)).sum();
    if sum == 0 {
        return ContextParts {
            system: 0,
            tools: 0,
            memory: 0,
            conversation: total,
        };
    }
    let shares = sizes.map(|size| {
        let exact = u128::from(total) * u128::from(size);
        (exact / sum, exact % sum)
    });
    let mut parts = shares.map(|(whole, _)| u64::try_from(whole).unwrap_or(u64::MAX));
    let given: u64 = parts.iter().sum();
    let mut order = [0_usize, 1, 2, 3];
    order.sort_by(|a, b| {
        let remainder = |at: usize| shares.get(at).map_or(0, |(_, rest)| *rest);
        remainder(*b).cmp(&remainder(*a)).then(a.cmp(b))
    });
    let left = usize::try_from(total.saturating_sub(given)).unwrap_or(usize::MAX);
    for at in order.into_iter().take(left) {
        if let Some(part) = parts.get_mut(at) {
            *part = part.saturating_add(1);
        }
    }
    let [system, tools, memory, conversation] = parts;
    ContextParts {
        system,
        tools,
        memory,
        conversation,
    }
}

#[cfg(test)]
#[path = "prompt_parts_tests.rs"]
mod tests;
