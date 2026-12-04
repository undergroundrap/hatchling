//! What the broker remembers of a model that passed the agent's capability
//! probe (WO-061), so a run of the same model needn't ask it again.
//!
//! Before a task, the agent asks its model one short question offering a
//! single tool ([`hatchling_prompt::probe`]): a model that calls it can drive
//! the loop. Asked before every run, for the same model on the same server,
//! it cost about 3 s a run (WO-060's traces). So the broker notes a pass, and
//! tells the next run of that model at launch that it needn't ask.
//!
//! - **The broker's own record, never the cell's word.** A pass is noted only
//!   from the probe request the broker forwarded, matching the probe's fixed
//!   instruction and tool exactly, and the model's server's reply calling the
//!   probe tool, status 200. A reply in text, calling another tool, or failing
//!   is no pass.
//! - **Keyed by server, model, thinking setting and API**, as the run was
//!   launched with them: switching any of them asks again. A probe is read
//!   in its API's own shape, chat completions, Messages or Responses
//!   (WO-066), and only that one.
//! - **Remembered in the broker's memory for at most [`PASS_SECS`]**, never on
//!   disk: a restart asks again. At most [`MAX_PASSES`], the oldest dropped.
//! - **Forgotten when a model fails** to call tools, misuses them or says
//!   nothing ([`forget`]): its next run asks again.
//!
//! Skipping the probe spares a run a check; it never lets a run do more. The
//! broker checks every tool call as before.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use hatchling_core::{ModelApi, ModelReasoning};
use hatchling_prompt::probe::{PROBE_INSTRUCTION, PROBE_TOOL};
use serde_json::Value;

/// How long a pass is remembered: a day.
pub const PASS_SECS: i64 = 24 * 60 * 60;

/// The most passes remembered: the oldest is dropped past it.
pub const MAX_PASSES: usize = 32;

/// A model, as a run is launched with it: its server (the egress
/// destination), its name, its thinking setting and the API it's spoken to
/// in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Model {
    destination: String,
    name: String,
    thinking: &'static str,
    api: &'static str,
}

impl Model {
    /// The model at `endpoint` named `name`, asked with `reasoning` in
    /// `api`; none when the endpoint names no server.
    #[must_use]
    pub fn of(
        endpoint: &str,
        name: &str,
        reasoning: ModelReasoning,
        api: ModelApi,
    ) -> Option<Self> {
        Some(Self {
            destination: crate::model_choice::destination(endpoint)?,
            name: name.to_owned(),
            thinking: reasoning.as_setting(),
            api: api.as_setting(),
        })
    }

    /// The API it's spoken to in.
    fn api(&self) -> Option<ModelApi> {
        ModelApi::parse(self.api)
    }
}

/// A pass: when it was noted, and whether the probe that passed carried
/// `max_tokens`, so a run that skips the probe asks as it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pass {
    at: i64,
    bounded: bool,
}

static PASSES: Mutex<BTreeMap<Model, Pass>> = Mutex::new(BTreeMap::new());

fn passes() -> std::sync::MutexGuard<'static, BTreeMap<Model, Pass>> {
    PASSES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `body` is the probe, exactly, as `api` asks it: its one
/// message the probe's instruction, its one tool the probe's. With whether
/// it carried `max_tokens`, and the model it named.
fn probe_of(body: &[u8], api: ModelApi) -> Option<(String, bool)> {
    let body: Value = serde_json::from_slice(body).ok()?;
    // A Responses request carries its conversation as `input`, and its
    // bound as `max_output_tokens` (WO-066).
    let (conversation, bound) = match api {
        ModelApi::Responses => ("input", "max_output_tokens"),
        ModelApi::ChatCompletions | ModelApi::Messages => ("messages", "max_tokens"),
    };
    let [message] = body.get(conversation)?.as_array()?.as_slice() else {
        return None;
    };
    let [tool] = body.get("tools")?.as_array()?.as_slice() else {
        return None;
    };
    let (instruction, tool) = match api {
        ModelApi::ChatCompletions => (
            message.get("content")?.as_str()?,
            tool.pointer("/function/name")?.as_str()?,
        ),
        // The instruction as one text block, and the tool by its name
        // (WO-066).
        ModelApi::Messages => {
            let [block] = message.get("content")?.as_array()?.as_slice() else {
                return None;
            };
            if block.get("type")?.as_str()? != "text" {
                return None;
            }
            (block.get("text")?.as_str()?, tool.get("name")?.as_str()?)
        }
        // The instruction as the message's text, and a function tool by
        // its name.
        ModelApi::Responses => {
            if tool.get("type")?.as_str()? != "function" {
                return None;
            }
            (
                message.get("content")?.as_str()?,
                tool.get("name")?.as_str()?,
            )
        }
    };
    let asked = message.get("role")?.as_str()? == "user"
        && instruction == PROBE_INSTRUCTION
        && tool == PROBE_TOOL;
    asked.then(|| {
        (
            body.get("model")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            body.get(bound).is_some(),
        )
    })
}

/// Whether `body`, a model's reply in `api`, calls the probe tool.
fn calls_probe(body: &[u8], api: ModelApi) -> bool {
    match api {
        ModelApi::ChatCompletions => serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|body| body.pointer("/choices/0/message/tool_calls").cloned())
            .and_then(|calls| calls.as_array().cloned())
            .is_some_and(|calls| {
                calls.iter().any(|call| {
                    call.pointer("/function/name").and_then(Value::as_str) == Some(PROBE_TOOL)
                })
            }),
        // A Messages reply, streamed or whole: a `tool_use` block of the
        // probe's tool (WO-066).
        ModelApi::Messages => hatchling_core::messages_stream::assemble(body)
            .ok()
            .or_else(|| serde_json::from_slice::<Value>(body).ok())
            .and_then(|reply| reply.get("content").and_then(Value::as_array).cloned())
            .is_some_and(|blocks| {
                blocks.iter().any(|block| {
                    block.get("type").and_then(Value::as_str) == Some("tool_use")
                        && block.get("name").and_then(Value::as_str) == Some(PROBE_TOOL)
                })
            }),
        // A Responses reply, streamed or whole, that finished: a
        // `function_call` item of the probe's tool, and no refusal, which
        // the agent reads as a decline, never as a pass (WO-066).
        ModelApi::Responses => hatchling_core::responses_stream::assemble(body)
            .ok()
            .or_else(|| serde_json::from_slice::<Value>(body).ok())
            .filter(|reply| reply.get("status").and_then(Value::as_str) == Some("completed"))
            .and_then(|reply| reply.get("output").and_then(Value::as_array).cloned())
            .is_some_and(|items| {
                let refused = items
                    .iter()
                    .filter_map(|item| item.get("content").and_then(Value::as_array))
                    .flatten()
                    .any(|part| part.get("type").and_then(Value::as_str) == Some("refusal"));
                !refused
                    && items.iter().any(|item| {
                        item.get("type").and_then(Value::as_str) == Some("function_call")
                            && item.get("name").and_then(Value::as_str) == Some(PROBE_TOOL)
                    })
            }),
    }
}

/// Notes a pass for `model` from the probe the broker forwarded.
///
/// `request`, forwarded at `at`, must be the probe to that model's server
/// naming that model, and `response` its server calling the probe tool.
pub fn note(
    model: &Model,
    request: &hatchling_egress::EgressRequest,
    response: &hatchling_egress::EgressResponse,
    at: i64,
) {
    let Some(api) = model.api() else {
        return;
    };
    let Some((named, bounded)) = probe_of(&request.body, api) else {
        return;
    };
    if request.destination == model.destination
        && named == model.name
        && response.status == 200
        && calls_probe(&response.body, api)
    {
        keep(model, Pass { at, bounded });
    }
}

/// Keeps `pass` for `model`, dropping the oldest past [`MAX_PASSES`].
fn keep(model: &Model, pass: Pass) {
    let mut passes = passes();
    passes.insert(model.clone(), pass);
    while passes.len() > MAX_PASSES {
        let Some(oldest) = passes
            .iter()
            .min_by_key(|(_, kept)| kept.at)
            .map(|(model, _)| model.clone())
        else {
            break;
        };
        passes.remove(&oldest);
    }
    drop(passes);
}

/// Whether `model` passed the probe within [`PASS_SECS`] of `now`: with
/// whether the probe that passed carried `max_tokens`.
#[must_use]
pub fn passed(model: &Model, now: i64) -> Option<bool> {
    let pass = passes().get(model).copied()?;
    if now.saturating_sub(pass.at) > PASS_SECS || pass.at > now {
        passes().remove(model);
        return None;
    }
    Some(pass.bounded)
}

/// Whether the model a run is launched with passed the probe ([`passed`]).
///
/// The model is at `endpoint`, named `name`, asked with `reasoning` in
/// `api`. None without an endpoint and a name.
#[must_use]
pub fn launched(
    endpoint: Option<&str>,
    name: Option<&str>,
    (reasoning, api): (ModelReasoning, ModelApi),
    now: i64,
) -> Option<bool> {
    let model = Model::of(endpoint?, name?, reasoning, api)?;
    passed(&model, now)
}

/// Forgets every pass of the model `name` on the server at `endpoint`,
/// whatever its thinking setting: a run of it failed in a way the probe
/// exists to catch.
pub fn forget(endpoint: &str, name: &str) {
    let Some(destination) = crate::model_choice::destination(endpoint) else {
        return;
    };
    passes().retain(|model, _| model.destination != destination || model.name != name);
}

/// Notes a pass for `model` at `at` as a probe would: for other modules'
/// tests.
#[cfg(test)]
pub(crate) fn remember(model: &Model, at: i64, bounded: bool) {
    passes().insert(model.clone(), Pass { at, bounded });
}

/// Held by every test that reads or changes the passes: they're one map
/// for the whole process.
#[cfg(test)]
pub(crate) static TESTS: Mutex<()> = Mutex::new(());

#[cfg(test)]
#[path = "probe_memory_tests.rs"]
mod tests;
