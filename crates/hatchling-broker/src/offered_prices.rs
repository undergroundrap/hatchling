//! What `OpenRouter` lists a model at, for the broker's count (#1054).
//!
//! A call in flight is held against the owner's spend limit at the most it
//! may cost, and one cut off is counted at that when its cost can't be
//! asked ([`crate::usage`]). Hatchling's own list has no price for most of
//! `OpenRouter`'s models, so they were held at the dearest on it, hundreds
//! of times over. `OpenRouter` lists each model's hosts and their prices to
//! anyone ([`crate::prices::offered`]), so it's asked, before a paid call
//! to a model of its goes:
//! - **Only of a model Hatchling's list doesn't price,** and that isn't
//!   free, as the call names it.
//! - **Only for a call written as Hatchling's own are** ([`plain`]). What
//!   the agent writes itself may ask for what's charged otherwise: a file,
//!   read a page at a time at a price for each.
//! - **Kept for [`FRESH`],** so a run asks once, and a price that rises is
//!   soon known; one that couldn't be had, for [`RETRY`].
//! - **Never in the way.** With no price, a call is counted and held at
//!   the dearest, as it was.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use hatchling_egress::EgressRequest;
use serde_json::Value;

use crate::egress_path::{EgressPath, RefusalKind};
use crate::prices::{self, Offered, Provider};

/// How long a price learned is taken as it was.
pub const FRESH: Duration = Duration::from_secs(600);

/// How long it's taken that there's no price.
pub const RETRY: Duration = Duration::from_secs(60);

/// The keys of Hatchling's own calls to `OpenRouter`.
const OWN_KEYS: [&str; 10] = [
    "cache_control",
    "max_tokens",
    "messages",
    "model",
    "reasoning",
    "session_id",
    "stream",
    "stream_options",
    "tool_choice",
    "tools",
];

/// The most models whose price is kept: past it, another's is let go. A
/// call names its model.
const MAX_MODELS: usize = 64;

/// The prices learned, each with when: none for one that couldn't be.
type Learned = BTreeMap<String, (Instant, Option<Offered>)>;

/// Those this broker's sessions learned.
static LEARNED: Mutex<Learned> = Mutex::new(Learned::new());

/// The most the model `request` calls costs, when it goes to `OpenRouter`
/// and Hatchling's own list doesn't price it: as last asked of it through
/// `path`. `None` when it isn't known.
#[must_use]
pub fn of(path: &dyn EgressPath, request: &EgressRequest) -> Option<Offered> {
    let model = unpriced(request)?;
    price(&LEARNED, path, &model, Instant::now())
}

/// The model the paid call `request` asks `OpenRouter` for, when Hatchling's
/// own list doesn't price it.
fn unpriced(request: &EgressRequest) -> Option<String> {
    let at = Provider::OpenRouter;
    if prices::provider_of(&request.destination) != Some(at) {
        return None;
    }
    let sent = crate::usage::Sent::of(
        &request.destination,
        &request.method,
        &request.path,
        &request.body,
    )?;
    let model = sent.model()?;
    let priced = prices::is_free(at, model) || prices::most_written(at, model).is_some();
    (!priced && plain(request)).then(|| model.to_owned())
}

/// Whether `part` is text and nothing else, marked to be cached or not.
fn text_part(part: &Value) -> bool {
    let keys = ["type", "text", "cache_control"];
    part.get("type").and_then(Value::as_str) == Some("text")
        && part.get("text").is_some_and(Value::is_string)
        && part
            .as_object()
            .is_some_and(|part| part.keys().all(|key| keys.contains(&key.as_str())))
}

/// Whether `request` is a chat completion written as Hatchling's own are:
/// with their keys and no other, each message's content text, whole or in
/// parts.
fn plain(request: &EgressRequest) -> bool {
    let path = hatchling_egress::policy::endpoint_path(&request.path);
    let body = serde_json::from_slice::<Value>(&request.body);
    let Ok(Value::Object(body)) = body else {
        return false;
    };
    let text = |message: &Value| match message.get("content") {
        None | Some(Value::Null | Value::String(_)) => true,
        Some(Value::Array(parts)) => parts.iter().all(text_part),
        Some(_) => false,
    };
    path.ends_with("/chat/completions")
        && body.keys().all(|key| OWN_KEYS.contains(&key.as_str()))
        && body
            .get("messages")
            .and_then(Value::as_array)
            .is_some_and(|messages| messages.iter().all(text))
}

/// `model`'s price at `now`, from `learned`, or asked through `path` and
/// kept there.
fn price(
    learned: &Mutex<Learned>,
    path: &dyn EgressPath,
    model: &str,
    now: Instant,
) -> Option<Offered> {
    let held = || learned.lock().unwrap_or_else(PoisonError::into_inner);
    let fresh = |(at, price): &(Instant, Option<Offered>)| {
        let lasts = if price.is_some() { FRESH } else { RETRY };
        now.saturating_duration_since(*at) < lasts
    };
    let known = held().get(model).copied();
    if let Some((_, price)) = known.filter(fresh) {
        return price;
    }
    // Asked with nothing held: another session's call doesn't wait for it.
    let price = match path.price_of(model) {
        Ok(price) => price,
        // Its run ended: that says nothing of the model.
        Err(refusal) if refusal.kind == RefusalKind::Ended => return None,
        Err(refusal) => {
            tracing::warn!(reason = %refusal.reason, "what a model costs couldn't be asked: a call to it is held at the dearest price");
            None
        }
    };
    let mut held = held();
    held.retain(|_, known| fresh(known));
    if held.len() >= MAX_MODELS {
        held.pop_first();
    }
    held.insert(model.to_owned(), (now, price));
    price
}

#[cfg(test)]
#[path = "offered_prices_tests.rs"]
mod tests;
