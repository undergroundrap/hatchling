//! What's kept, and said, of a night of the memory loop that came to nothing
//! (#1539): when, and why as one word of a closed list, never what it read or
//! wrote.
//!
//! - **Kept in the loop's own state** ([`LoopState::nothing`]), so it outlasts
//!   a restart. A run that applied takes it away, in the write that says so,
//!   and one that found nothing to read does too.
//! - **Not every end is one.** A run stopped for a chat or a pause, and one
//!   whose words the owner deleted, run again as if they hadn't started: nothing
//!   is noted of them.
//! - **The Memory page says it** ([`said`]), with when the loop tries again, as
//!   far as the background clock's state tells. A run cut off as Hatchling stopped
//!   is noted as it starts again ([`cut_off`]). A failure that couldn't be noted
//!   is told from that clock alone, until the next run.
//! - **After [`TOLD_AFTER`] nights without one that worked the owner is told** in
//!   the main chat, once: not again until a night has worked in between. The
//!   stream holds that until an app was sent it, and it's put there again after
//!   a restart before that. A night that works first takes it back. A refused
//!   key and used-up calls don't count: they're told of as such
//!   ([`crate::model_hold`], [`crate::used_up`]).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use hatchling_core::ui::{LoopAgain, LoopFailed, LoopNothing};
use hatchling_scheduler::background::{self, Outcome};
use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use crate::memory_apply::LoopState;
use crate::memory_loop::LOOP;
use crate::{Config, Error, SchedulerConfig};

/// How many nights come to nothing, with none that worked between them, before
/// the owner is told.
pub const TOLD_AFTER: u32 = 3;

/// How long after a night that counted another is one of its own, in seconds:
/// 20 hours. A run the owner asks for again and again is one night's.
const NIGHT_SECS: u64 = 72_000;

/// How far apart, in seconds, what the loop and the clock say of one run's end
/// may be.
const ONE_END_SECS: u64 = 300;

/// How long after a run started, in seconds, another's end is its own: one is
/// looked at a minute after it starts at the earliest, and one that follows
/// starts as the first ends.
const NEXT_STARTS_SECS: u64 = 30;

/// What the stream knows the notice by, until an app was sent it: no memory is
/// listed as this.
pub(crate) const NOTICE: &str = "memory-loop-nights";

/// What the owner is told.
const TOLD: &str = "The last three times Hatchling tried to tidy your memory, nothing came of it. Your Memory page says what happened the last time, and you can press Tidy now there to try again.";

/// The installs whose notice is on the stream, by where their schedules are,
/// and no app was sent it yet.
static SHOWN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// What the loop keeps of its last try, when that came to nothing, and of the
/// nights in a row that did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nothing {
    /// When it ended, Unix seconds.
    pub at: u64,
    /// Why.
    pub why: LoopNothing,
    /// How many nights in a row came to nothing, but for those that don't
    /// count.
    #[serde(default)]
    pub nights: u32,
    /// When the last of those was, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counted: Option<u64>,
    /// Whether the owner was told that so many did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

impl Nothing {
    /// What's kept after a try that ended at `now` for `why`, with what was
    /// kept `before` it. It's one more night when it `counts`, and the last
    /// that did was [`NIGHT_SECS`] ago. By a clock put back since, that one was
    /// just now: or none would count until it has caught up.
    #[must_use]
    pub fn after(before: Option<Self>, (why, counts): (LoopNothing, bool), now: u64) -> Self {
        let (nights, counted, told) = before.map_or((0, None, false), |before| {
            (before.nights, before.counted, before.told)
        });
        let (nights, counted) = match counted {
            _ if !counts => (nights, counted),
            Some(at) if now.saturating_sub(at) < NIGHT_SECS => (nights, Some(at.min(now))),
            _ => (nights.saturating_add(1), Some(now)),
        };
        Self {
            at: now,
            why,
            nights,
            counted,
            told,
        }
    }

    /// Whether the owner is yet to be told of the nights in a row.
    #[must_use]
    pub const fn is_owed(&self) -> bool {
        self.nights >= TOLD_AFTER && !self.told
    }
}

/// Keeps that the loop's try came to nothing at `now`, for `why`, and whether
/// that `counts`, with whatever else `change` makes of its state, in one write.
/// Then the owner is told, when it's time to ([`look`]). The state as it's kept.
///
/// # Errors
///
/// Returns [`Error`] when the state can't be read or written: it's as it was.
pub(crate) fn keep(
    config: &Config,
    key: &dyn OpensStores,
    (why, counts): (LoopNothing, bool),
    now: u64,
    change: impl FnOnce(&mut LoopState),
) -> Result<LoopState, Error> {
    let kept = crate::memory_apply::change_state(&config.scheduler, key, |state| {
        let before = state.nothing;
        change(state);
        state.nothing = Some(Nothing::after(before, (why, counts), now));
        true
    })?;
    look(config, key);
    Ok(kept)
}

/// [`keep`], with nothing else changed: logged when it can't be, as the run it's
/// of came to nothing all the same.
pub(crate) fn note(config: &Config, key: &dyn OpensStores, came: (LoopNothing, bool), now: u64) {
    if let Err(error) = keep(config, key, came, now, |_| {}) {
        tracing::warn!(%error, "why the memory loop's run came to nothing wasn't kept: the Memory page says only that it did");
    }
}

/// Keeps that the run that began at `started` was cut off as Hatchling stopped,
/// which counts as no night: not when it had applied by then, or something later
/// is noted. Logged when it can't be: the page says it until the next run.
pub(crate) fn cut_off(scheduler: &SchedulerConfig, key: &dyn OpensStores, started: Option<i64>) {
    let Some(at) = started.and_then(|at| u64::try_from(at).ok()) else {
        return;
    };
    let kept = crate::memory_apply::change_state(scheduler, key, |state| {
        let later = state.nothing.is_some_and(|nothing| nothing.at >= at);
        if later || has_applied(state, at) {
            return false;
        }
        let why = (LoopNothing::Interrupted, false);
        state.nothing = Some(Nothing::after(state.nothing, why, at));
        true
    });
    if let Err(error) = kept {
        tracing::warn!(%error, "that the memory loop's run was cut off wasn't kept");
    }
}

/// Whether the run that began at `started` had applied, by the loop's `state`:
/// the one it follows ended as it began.
fn has_applied(state: &LoopState, started: u64) -> bool {
    state
        .last_run
        .is_some_and(|last| last > started.saturating_add(NEXT_STARTS_SECS))
}

/// Takes away what's kept of a try that came to nothing, as there's `nothing`
/// left to try: logged when it can't be.
pub(crate) fn clear(config: &Config, key: &dyn OpensStores) {
    let cleared = crate::memory_apply::change_state(&config.scheduler, key, |state| {
        state.nothing.take().is_some()
    });
    match cleared {
        Ok(_) => look(config, key),
        Err(error) => {
            tracing::warn!(%error, "that the memory loop has nothing left to try wasn't kept: the Memory page goes on saying that it came to nothing");
        }
    }
}

/// Puts the notice of the nights on the app's stream when the owner is owed it
/// and it isn't there, and takes it back when they aren't any more, if no app
/// was sent it. By the loop's state as it's read here: an app may have been sent
/// it, or a night have worked, since the caller's was.
pub(crate) fn look(config: &Config, key: &dyn OpensStores) {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let which = &config.scheduler.root;
    let owed = match crate::memory_apply::state(&config.scheduler, key) {
        Ok(state) => state.nothing.is_some_and(|nothing| nothing.is_owed()),
        Err(error) => {
            tracing::warn!(%error, "whether the owner has yet to be told of nights that came to nothing can't be read");
            return;
        }
    };
    let board = crate::approval_board::board(config);
    if owed == shown.contains(which) {
        return;
    }
    if !owed {
        board.take_back(NOTICE);
        shown.remove(which);
    } else if board.tell_owner_once_sent(TOLD, NOTICE) {
        shown.insert(which.clone());
    }
}

/// Tells the owner, as the broker starts and its stream is new, what no app was
/// sent before it stopped.
pub fn tell_at_start(config: &Config, key: &dyn OpensStores) {
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    shown.remove(&config.scheduler.root);
    drop(shown);
    look(config, key);
}

/// Keeps that an app was sent the notice. While that can't be, it isn't put on
/// this stream again.
pub fn told(config: &Config, key: &dyn OpensStores) {
    let kept = crate::memory_apply::change_state(&config.scheduler, key, |state| {
        let owed = state.nothing.as_mut().filter(|nothing| nothing.is_owed());
        owed.map(|nothing| nothing.told = true).is_some()
    });
    match kept {
        Ok(_) => {
            let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
            shown.remove(&config.scheduler.root);
        }
        Err(error) => {
            tracing::warn!(%error, "that the owner was told of nights that came to nothing wasn't noted: they're told again when Hatchling starts again");
        }
    }
}

/// What the owner's Memory page is told of the loop's last try, when that came
/// to nothing: when, why, and when it's tried again. By the loop's `state` and
/// the background `clock`'s.
pub(crate) fn said(
    config: &Config,
    key: &dyn OpensStores,
    state: &LoopState,
    clock: &background::State,
) -> Option<LoopFailed> {
    let (at, why) = last_try(state, clock)?;
    let now = hatchling_scheduler::Timestamp::now().as_second();
    // Paused, nothing says when it's lifted.
    let again = again(clock, now).filter(|_| !crate::pause_ops::held(&config.scheduler, key));
    Some(LoopFailed { at, why, again })
}

/// When the loop's last try ended for nothing, and why: none when it didn't.
fn last_try(state: &LoopState, clock: &background::State) -> Option<(u64, LoopNothing)> {
    let noted = state.nothing.map(|nothing| (nothing.at, nothing.why));
    let ran = clock.loops.get(LOOP);
    let seconds = |at: Option<i64>| at.and_then(|at| u64::try_from(at).ok());
    let started = seconds(ran.and_then(|ran| ran.started));
    let ended = seconds(ran.and_then(|ran| ran.ended));
    match ran.and_then(|ran| ran.outcome) {
        // What the clock says is of the run before the one that's going.
        _ if clock.running.as_deref() == Some(LOOP) => noted,
        // It worked, though that couldn't be kept.
        Some(Outcome::Done) => None,
        // It may have applied, and been cut off right after. A try since that
        // had no run, the window too small, say, is noted and not the clock's.
        Some(Outcome::Interrupted) => {
            let since = |(at, _): &(u64, LoopNothing)| {
                started.is_some_and(|began| *at > began.saturating_add(NEXT_STARTS_SECS))
            };
            noted.filter(since).or_else(|| {
                started
                    .filter(|started| !has_applied(state, *started))
                    .map(|started| (started, LoopNothing::Interrupted))
            })
        }
        Some(Outcome::Failed) => {
            let same = |(at, _): &(u64, LoopNothing)| {
                ended.is_none_or(|ended| at.abs_diff(ended) <= ONE_END_SECS)
            };
            noted
                .filter(same)
                .or_else(|| ended.map(|ended| (ended, LoopNothing::Unknown)))
        }
        _ => noted,
    }
}

/// When the loop is tried again, at `now`, as the `clock` has it: none while a
/// run is going, and with the loop off.
fn again(clock: &background::State, now: i64) -> Option<LoopAgain> {
    if !clock.on(LOOP) || clock.running.as_deref() == Some(LOOP) {
        return None;
    }
    Some(match clock.loops.get(LOOP)?.due {
        None => LoopAgain::AfterNextChat,
        Some(due) if due > now => LoopAgain::AfterLastChat,
        Some(_) => LoopAgain::Soon,
    })
}

#[cfg(test)]
#[path = "memory_nothing_tests.rs"]
mod tests;
