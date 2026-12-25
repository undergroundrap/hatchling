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
//!   itself ([`LONGEST_WAIT`]), and a day away at most, or a few minutes more
//!   ([`MOST_SECS`]). With none like that a run goes on as any. Of two times
//!   given meanwhile, the later holds: they may be two limits.
//! - **Any of a run's calls may tell it,** as a used-up limit is over for
//!   each. That's accepted of a call a compromised cell shaped too: it can
//!   hold only its own model on its own server, for a day at most, and one
//!   answered chat message lifts it.
//! - **The run itself is put back** only when none of its calls was answered,
//!   and three times in a row at most: one call may be larger than all the
//!   provider allows, and would be turned away each time. The fourth time it
//!   ends as any run that failed, and nothing is held for it
//!   ([`crate::held_check::HeldHit::last_try`]).
//! - **No run is begun to find out,** as one is for a refused key.
//! - **Let go** at that time, when a call sent since is answered, when the
//!   clock is put back, and by whatever the owner changes, as a refused key
//!   is ([`crate::model_hold`]). A key that's refused later goes first, for
//!   what's begun and what's told. One refused before was taken, as the
//!   provider counts its calls: that note goes.
//! - **Told once** ([`Told`]), and only once something waits for it. It's over
//!   for the owner once nothing has been turned away for a while
//!   ([`OVER_SECS`]), or a limit that starts over every few minutes would be
//!   told of twice each time.
//! - **In memory only,** as a refused key's note is.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_egress::EgressResponse;
use hatchling_model::{ComeBack, LONGEST_WAIT};
use hatchling_scheduler::Timestamp;

use crate::Config;
use crate::model_hold::{Connection, MAX_NOTES, OVER_SECS, clock};

/// The furthest away a time to come back is believed, in seconds: a day, and
/// ten minutes for a clock that's behind the provider's. At its midnight, the
/// next is a little more than a day away by such a clock.
const MOST_SECS: u64 = 86_400 + 600;

/// How far behind a note's last call the clock may be, in seconds, before it
/// was put back since. Two calls that end at once may be noted out of order,
/// and a clock is set right by seconds now and then.
const PUT_BACK_SECS: i64 = 120;

/// Until when `response`, come at `at`, says its server takes no more calls,
/// in Unix seconds, as the agent reads it too ([`ComeBack`]). `None` when it
/// says nothing that's worth waiting for: no time, one that's past or that
/// the agent waits out, and one too far away ([`MOST_SECS`]).
///
/// An account out of credit, which `OpenAI` says with a 429 too, isn't over
/// at any time given: that holds nothing.
pub(crate) fn until(response: &EgressResponse, at: i64) -> Option<i64> {
    let said = ComeBack::read(response.status, &response.headers, &response.body, at)?;
    let ComeBack::At(until) = said else {
        return None;
    };
    let away = said.away(at);
    (away > LONGEST_WAIT && away.as_secs() <= MOST_SECS).then_some(until)
}

/// Whether `response`, come at `at`, turns its call away for the limits on
/// how many there may be, and not as the account is out of credit: no time
/// passing brings that back.
pub(crate) fn too_many(response: &EgressResponse, at: i64) -> bool {
    let said = ComeBack::read(response.status, &response.headers, &response.body, at);
    response.status == 429 && said != Some(ComeBack::Never)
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
    /// When this began.
    began: i64,
    /// When the first of those that came one after another began: each less
    /// than [`OVER_SECS`] after the one before it was over.
    first: i64,
    /// Whether something that was due has waited for it.
    waited: bool,
    /// When a call was answered all the same, which let it go.
    answered: Option<i64>,
}

impl Day {
    /// Whether it holds at `now`.
    const fn holds(self, now: i64) -> bool {
        self.answered.is_none() && now < self.until && !self.put_back(now)
    }

    /// Whether the clock, at `now`, was put back since its last call: its
    /// time to come back isn't one by this clock.
    const fn put_back(self, now: i64) -> bool {
        now < self.last.saturating_sub(PUT_BACK_SECS)
    }

    /// Since when it's over, however it went, once it is.
    fn over(self) -> i64 {
        self.answered.unwrap_or(self.until).min(self.until)
    }
}

static DAYS: Mutex<BTreeMap<Connection, Day>> = Mutex::new(BTreeMap::new());

fn days() -> MutexGuard<'static, BTreeMap<Connection, Day>> {
    DAYS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes that `connection`'s provider turned a call sent at `sent` away at
/// `at`, and takes none until `until`. Of two times the later holds: a limit
/// on a minute's calls, met while a day's are used up, ends nothing.
pub(crate) fn turned_away(connection: &Connection, until: i64, sent: i64, at: i64) {
    let mut days = days();
    if let Some(day) = days.get_mut(connection).filter(|day| day.holds(at)) {
        day.last = at;
        day.sent = day.sent.max(sent);
        day.until = day.until.max(until);
        return;
    }
    let before = days.get(connection);
    let first = before
        .filter(|day| at.abs_diff(day.over()) < OVER_SECS)
        .map_or(at, |day| day.first);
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
            began: at,
            first,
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
/// the last of them was sent lets it go, as it may be another account's. So
/// does a clock put back.
pub(crate) fn holds(connection: &Connection, changed: Option<i64>, now: i64) -> bool {
    let mut days = days();
    let Some(day) = days.get(connection).copied() else {
        return false;
    };
    let changed = changed.is_some_and(|changed| changed >= day.sent && changed <= now);
    if changed || day.put_back(now) {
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

/// What the owner was told of calls used up, by this broker. They haven't
/// been told that it's over.
#[derive(Debug, Default)]
pub(crate) struct Told(Option<Known>);

/// The used-up calls the owner knows of.
#[derive(Debug)]
struct Known {
    /// Whose.
    own: Connection,
    /// Until when: as they were told, or as it's been since, when it was over
    /// and came again before they were told that ([`Day::first`]).
    until: i64,
    /// When what they know of began ([`Day::began`]).
    began: i64,
    /// When the first of those that came one after another did.
    first: i64,
}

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
    /// Over, by its time or a call answered, it's told of a while later
    /// ([`OVER_SECS`]): turned away again before that, it's what they were
    /// told of, until the new time. What they changed is told at once.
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
            if let Some(own) = own.filter(|own| !self.knows(own, day, now) && !key && day.waited) {
                self.tell_until(config, own, day, now);
            }
            return;
        }
        if key {
            // What waited waits for the key now: its end is what's told.
            self.0 = None;
            return;
        }
        let Some(Known { own: told, .. }) = &self.0 else {
            return;
        };
        let over = day.filter(|_| own == Some(told)).map(Day::over);
        if over.is_some_and(|over| now.abs_diff(over) < OVER_SECS) {
            return;
        }
        if crate::held_notice::tell(config, &over_words(told.who(), told.name())) {
            self.0 = None;
        }
    }

    /// Whether the owner knows of `day` on `own`: they were told until about
    /// as long as it holds, or until a time still to come. One that came right
    /// after what they know of is that, until its own time.
    fn knows(&mut self, own: &Connection, day: Day, now: i64) -> bool {
        let Some(known) = self.0.as_mut().filter(|known| known.own == *own) else {
            return false;
        };
        if known.first == day.first && known.began != day.began {
            known.began = day.began;
            known.until = day.until;
        }
        now < known.until || day.until.abs_diff(known.until) < OVER_SECS
    }

    /// Tells the owner that `own`'s calls are used up, as `day` says.
    fn tell_until(&mut self, config: &Config, own: &Connection, day: Day, now: i64) {
        let zone = hatchling_scheduler::system_zone();
        let text = used_up_words(own.who(), own.name(), day.until, now, zone.as_deref());
        if crate::held_notice::tell(config, &text) {
            self.0 = Some(Known {
                own: own.clone(),
                until: day.until,
                began: day.began,
                first: day.first,
            });
        }
    }
}

/// What the owner is told of a chat message that got no answer, `own`'s
/// calls being used up at `now`: until when, and what they can do. `None`
/// when that isn't known of them.
pub(crate) fn chat_told(own: &Connection, now: Timestamp) -> Option<String> {
    let now = now.as_second();
    let day = days().get(own).copied().filter(|day| day.holds(now))?;
    let zone = hatchling_scheduler::system_zone();
    let away = away_words(own.who(), own.name(), day.until, now, zone.as_deref());
    Some(format!(
        "{away} Try again then, or choose another model in Settings if you don't want to wait."
    ))
}

/// That the calls to `model` at `who` are used up `until` then, read in
/// `zone`: UTC when the machine's isn't known.
fn away_words(who: &str, model: &str, until: i64, now: i64, zone: Option<&str>) -> String {
    // To the minute, and never one before it's over.
    let when = clock(until.saturating_add(59), now, zone);
    let when = when.unwrap_or_else(|| String::from("later"));
    format!(
        "{who} turns Hatchling's calls to {model} away until {when}: a limit on them is used up."
    )
}

/// What the owner is told, once something waits for it, as the calls to
/// `model` at `who` are used up `until` then.
fn used_up_words(who: &str, model: &str, until: i64, now: i64, zone: Option<&str>) -> String {
    let away = away_words(who, model, until, now, zone);
    format!(
        "{away} What runs on its own waits until then: what you scheduled, what starts on an event, and keeping your memory. A script you approved needs no model, and still runs. If you don't want to wait, you can choose another model in Settings. You can go on trying in the chat: once a call is answered, what waits can run."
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
