//! A model whose calls are used up for now, and until when (#1444).
//!
//! A provider can say, as it turns a call away as one too many (HTTP 429),
//! when to come back: tomorrow, once a day's calls are used up. Until then
//! each run would be turned away again, and a call that is can count
//! against the same limit. So what nobody waits for waits until the time
//! the provider gave, still due.
//!
//! - **The provider's own word, in its answer's headers** ([`until`]), as
//!   the broker's proxy saw it. Nothing is read out of a message's words.
//! - **Only a time worth waiting for:** later than the agent waits out by
//!   itself ([`LONGEST_WAIT`]), and a day away at most ([`MOST_SECS`]). With
//!   none like that a run goes on as any.
//! - **Any of a run's calls may tell it,** as a used-up limit is over for
//!   each. The run itself is put back only when none was answered.
//! - **No run is begun to find out,** as one is for a refused key.
//! - **Let go** at that time, when a call sent since is answered, and by
//!   whatever the owner changes, as a refused key is ([`crate::model_hold`]).
//!   A key that's refused goes first, for what's begun and what's told.
//!   Neither ends the other.
//! - **Told once** ([`Told`]), and only once something waits for it.
//! - **In memory only,** as a refused key's note is.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_egress::EgressResponse;
use hatchling_model::LONGEST_WAIT;
use hatchling_scheduler::Timestamp;

use crate::Config;
use crate::model_hold::{Connection, MAX_NOTES, OVER_SECS, clock};

/// The furthest away a time to come back is believed, in seconds: a day.
const MOST_SECS: u64 = 86_400;

/// The largest body of such an answer that's looked at. One larger tells
/// nothing.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// What Anthropic counts, each with headers of its own.
const COUNTED: [&str; 4] = ["requests", "tokens", "input-tokens", "output-tokens"];

/// Until when `response`, come at `at`, says its server takes no more calls,
/// in Unix seconds. `None` when it says nothing that's worth waiting for: no
/// time, one that can't be read, one that's past or that the agent waits
/// out, and one more than a day away.
///
/// An account out of credit, which `OpenAI` says with a 429 too, isn't over
/// at any time given: that holds nothing.
pub(crate) fn until(response: &EgressResponse, at: i64) -> Option<i64> {
    if response.status != 429 || out_of_credit(&response.body) {
        return None;
    }
    let until = said(&response.headers, at)?;
    let away = u64::try_from(until.checked_sub(at)?).ok()?;
    (away > LONGEST_WAIT.as_secs() && away <= MOST_SECS).then_some(until)
}

/// Whether `body` says the account is out of credit, or is too large to
/// tell.
fn out_of_credit(body: &[u8]) -> bool {
    if body.len() > MAX_BODY_BYTES {
        return true;
    }
    let said = serde_json::from_slice::<serde_json::Value>(body).unwrap_or_default();
    ["/error/code", "/error/type"]
        .iter()
        .filter_map(|at| said.pointer(at))
        .any(|code| code == "insufficient_quota")
}

/// The time `headers` give, for an answer that came at `at`. A `Retry-After`
/// is the word on it, whatever stands beside it.
fn said(headers: &[(String, String)], at: i64) -> Option<i64> {
    named(headers, "retry-after").map_or_else(
        || openrouter_reset(headers).or_else(|| anthropic_reset(headers)),
        |after| retry_after(after, at),
    )
}

/// The first of `headers` called `name`.
fn named<'h>(headers: &'h [(String, String)], name: &str) -> Option<&'h str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// `text` as a whole number: its digits and nothing else.
fn whole(text: &str) -> Option<u64> {
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// The time of a `Retry-After`: so many seconds from `at`, or a date (RFC
/// 9110, 10.2.3).
fn retry_after(text: &str, at: i64) -> Option<i64> {
    whole(text).map_or_else(
        || hatchling_scheduler::http_date(text),
        |secs| at.checked_add(i64::try_from(secs).ok()?),
    )
}

/// When a limit of `OpenRouter`'s own with nothing left starts over: it says
/// so in milliseconds, and sends no `Retry-After` for a day's calls.
fn openrouter_reset(headers: &[(String, String)]) -> Option<i64> {
    if named(headers, "x-ratelimit-remaining")? != "0" {
        return None;
    }
    let millis = whole(named(headers, "x-ratelimit-reset")?)?;
    i64::try_from(millis.div_ceil(1000)).ok()
}

/// When the last of Anthropic's limits with nothing left starts over.
fn anthropic_reset(headers: &[(String, String)]) -> Option<i64> {
    let reset = |counted: &&str| {
        let of = |what: &str| named(headers, &format!("anthropic-ratelimit-{counted}-{what}"));
        if of("remaining")? != "0" {
            return None;
        }
        let at: Timestamp = of("reset")?.parse().ok()?;
        Some(at.as_second())
    };
    COUNTED.iter().filter_map(reset).max()
}

/// What's known of one connection whose calls are used up, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Day {
    /// When its provider says to come back.
    until: i64,
    /// When a call was last turned away for it.
    last: i64,
    /// When the newest of those calls was sent.
    sent: i64,
    /// Whether something that was due has waited for it.
    waited: bool,
    /// When a call was answered all the same, which let it go.
    answered: Option<i64>,
}

impl Day {
    /// Whether it holds at `now`. A clock set far back since doesn't make it
    /// hold for longer than a day.
    fn holds(self, now: i64) -> bool {
        let away = u64::try_from(self.until.saturating_sub(now)).unwrap_or_default();
        self.answered.is_none() && (1..=MOST_SECS).contains(&away)
    }
}

static DAYS: Mutex<BTreeMap<Connection, Day>> = Mutex::new(BTreeMap::new());

fn days() -> MutexGuard<'static, BTreeMap<Connection, Day>> {
    DAYS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes that `connection`'s provider turned a call sent at `sent` away at
/// `at`, and takes none until `until`. Of two calls, the one sent last knows
/// better until when.
pub(crate) fn turned_away(connection: &Connection, until: i64, sent: i64, at: i64) {
    let mut days = days();
    if let Some(day) = days.get_mut(connection).filter(|day| day.holds(at)) {
        day.last = at;
        if sent >= day.sent {
            day.sent = sent;
            day.until = until;
        }
        return;
    }
    if days.len() >= MAX_NOTES && !days.contains_key(connection) {
        let oldest = days.iter().min_by_key(|(_, day)| day.last);
        if let Some(oldest) = oldest.map(|(connection, _)| connection.clone()) {
            days.remove(&oldest);
        }
    }
    tracing::warn!(
        server = %connection.destination(),
        model = %connection.name(),
        until,
        "the model's calls are used up: what nobody waits for waits until its provider takes more"
    );
    days.insert(
        connection.clone(),
        Day {
            until,
            last: at,
            sent,
            waited: false,
            answered: None,
        },
    );
}

/// Lets `connection` go: a call to it sent at `sent` was answered with
/// success at `at`. One that was on its way as another was turned away says
/// nothing about now.
pub(crate) fn answered(connection: &Connection, sent: i64, at: i64) {
    let mut days = days();
    let held = days.get_mut(connection).filter(|day| day.holds(at));
    if let Some(day) = held.filter(|day| sent > day.last || at < day.last) {
        day.answered = Some(at);
        drop(days);
        tracing::info!(
            server = %connection.destination(),
            model = %connection.name(),
            "the model's provider takes calls again: what waited can run"
        );
    }
}

/// Lets `connection` go, whatever was known of it: the owner has looked at
/// it since.
pub(crate) fn let_go(connection: &Connection) {
    days().remove(connection);
}

/// Whether `connection`'s calls are used up at `now`. A key `changed` since
/// the last of them was sent lets it go, as it may be another account's.
pub(crate) fn holds(connection: &Connection, changed: Option<i64>, now: i64) -> bool {
    let mut days = days();
    let Some(day) = days.get(connection).copied() else {
        return false;
    };
    if changed.is_some_and(|changed| changed >= day.sent && changed <= now) {
        days.remove(connection);
        return false;
    }
    drop(days);
    day.holds(now)
}

/// Notes that something due waits for `connection`'s calls: the owner is to
/// hear of it.
pub(crate) fn waits(connection: &Connection) {
    if let Some(day) = days().get_mut(connection) {
        day.waited = true;
    }
}

/// What the owner was told of calls used up, by this broker: which
/// connection's, and until when. They haven't been told that it's over.
#[derive(Debug, Default)]
pub(crate) struct Told(Option<(Connection, i64)>);

impl Told {
    /// Whether they've been told of one, and not yet that it's over.
    pub(crate) const fn waiting(&self) -> bool {
        self.0.is_some()
    }

    /// Looks at `now` at `own`, what runs call: tells the owner once that its
    /// calls are used up, when something waits for that, and once when it's
    /// over. While its key is refused (`key`), only that is told.
    ///
    /// Told until one time, they're told anew only if it still holds then.
    /// Over because a call was answered, it's told of a while later: turned
    /// away again before that, it's what they were told of.
    pub(crate) fn look(
        &mut self,
        config: &Config,
        own: Option<&Connection>,
        key: bool,
        now: Timestamp,
    ) {
        let now = now.as_second();
        let day = own.and_then(|own| days().get(own).copied());
        if let Some(day) = day.filter(|day| day.holds(now)) {
            if let Some(own) = own.filter(|own| !key && day.waited && !self.knows(own, day, now)) {
                self.tell_until(config, own, day.until, now);
            }
            return;
        }
        if key {
            // What waited waits for the key now: its end is what's told.
            self.0 = None;
            return;
        }
        let Some((told, _)) = &self.0 else {
            return;
        };
        let answered = day.filter(|_| own == Some(told));
        let answered = answered.and_then(|day| day.answered);
        if answered.is_some_and(|answered| now.abs_diff(answered) < OVER_SECS) {
            return;
        }
        if crate::held_notice::tell(config, &over_words(told.who(), told.name())) {
            self.0 = None;
        }
    }

    /// Whether the owner was told of `day` on `own`: until about as long as
    /// it holds, or until a time still to come.
    fn knows(&self, own: &Connection, day: Day, now: i64) -> bool {
        self.0.as_ref().is_some_and(|(told, until)| {
            told == own && (now < *until || day.until.abs_diff(*until) < OVER_SECS)
        })
    }

    /// Tells the owner that `own`'s calls are used up `until` then.
    fn tell_until(&mut self, config: &Config, own: &Connection, until: i64, now: i64) {
        let zone = hatchling_scheduler::system_zone();
        let text = used_up_words(own.who(), own.name(), until, now, zone.as_deref());
        if crate::held_notice::tell(config, &text) {
            self.0 = Some((own.clone(), until));
        }
    }
}

/// What the owner is told as the calls to `model` at `who` are used up
/// `until` then, read in `zone`: UTC when the machine's isn't known.
fn used_up_words(who: &str, model: &str, until: i64, now: i64, zone: Option<&str>) -> String {
    // To the minute, and never one before it's over.
    let when = clock(until.saturating_add(59), now, zone);
    let when = when.unwrap_or_else(|| String::from("later"));
    format!(
        "{who} turns Hatchling's calls to {model} away until {when}: a limit on them is used up. What runs on its own waits until then: what you scheduled, what starts on an event, and keeping your memory. A script you approved needs no model, and still runs. If you don't want to wait, you can choose another model in Settings. You can go on trying in the chat: once a call is answered, what waits can run."
    )
}

/// What the owner is told once the calls to `model` at `who` are no longer
/// known to be used up.
fn over_words(who: &str, model: &str) -> String {
    format!("What waited because the calls to {model} at {who} were used up can run again.")
}

#[cfg(test)]
#[path = "used_up_tests.rs"]
mod tests;
