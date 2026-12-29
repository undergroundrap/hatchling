//! The owner's pause (WO-070): nothing that runs without them starts.
//!
//! No schedule fires, no follow-up starts, and no background loop runs or
//! takes another step. Their own chat still answers: that's the owner
//! looking.
//!
//! The pause is one sealed entry in the schedule store, beside the
//! background clock's, under that store's key: a schedule op can't name
//! it, and no session op reads or writes it. Only the owner's own
//! connection, the app's or the command line's, sets or lifts it.
//!
//! It's read before each tick. One that can't be read is taken as paused,
//! and said as such: Hatchling can't tell that it isn't.

use std::sync::{Mutex, PoisonError};

use hatchling_core::ui::{MissedFire, PauseView, PausedBy};
use hatchling_scheduler::{Pause as Holds, Timestamp};
use hatchling_vault::{OpensStores, SealedVault};
use serde::{Deserialize, Serialize};

use crate::schedule_ops::{HeldFrom, SealedScheduleStore, read_json, write_json};
use crate::{Error, SchedulerConfig};

/// The pause's entry in the schedule store.
pub(crate) const PAUSE: &str = "pause-state";

/// One change to the pause at a time, within this broker.
static UPDATE: Mutex<()> = Mutex::new(());

/// Whether a pause can't begin or be lifted now, as something else is at it.
#[cfg(test)]
pub(crate) fn is_held() -> bool {
    matches!(UPDATE.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

/// The pause as it's kept: none when Hatchling isn't paused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paused: Option<Pause>,
}

/// A pause that's on: since when, in Unix seconds, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Pause {
    since: u64,
    by: PausedBy,
    /// Since when schedules have been held back: before `since`, when the
    /// owner's pause took the place of an away one. None when it isn't
    /// known, as after a pause that couldn't be read, or in one an earlier
    /// version wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held_from: Option<u64>,
}

impl Pause {
    const fn view(self) -> PauseView {
        PauseView {
            since: Some(self.since),
            by: self.by,
        }
    }
}

/// The pause's entry is read from, and written to, the store at `root`.
fn vault<'k>(
    root: &'k std::path::Path,
    key: &'k dyn OpensStores,
) -> Result<SealedVault<'k>, Error> {
    SealedVault::open_in(root, key, hatchling_vault::Store::SCHEDULES)
        .map_err(|source| Error::Vault { source })
}

/// The pause as it's kept, or why it can't be read.
fn read(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Result<Kept, Error> {
    Ok(read_json(&vault(&scheduler.root, key)?, PAUSE)?.unwrap_or_default())
}

/// Whether Hatchling is paused, since when and why.
///
/// None when it isn't, or when the broker has no schedule store, so
/// nothing runs without the owner anyway. A pause that can't be read is
/// one: Hatchling can't tell that it isn't paused.
#[must_use]
pub fn pause_here(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Option<PauseView> {
    if !scheduler.enabled() {
        return None;
    }
    match read(scheduler, key) {
        Ok(kept) => kept.paused.map(Pause::view),
        Err(error) => {
            tracing::warn!(%error, "the pause can't be read: Hatchling holds back as though paused");
            Some(PauseView {
                since: None,
                by: PausedBy::Unreadable,
            })
        }
    }
}

/// Whether nothing that runs without the owner may start now.
#[must_use]
pub fn held(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> bool {
    pause_here(scheduler, key).is_some()
}

/// What the pause holds back from the schedules now: nothing, all but
/// those the owner marked to keep running while they're away, or all.
#[must_use]
pub fn holds(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Holds {
    match pause_here(scheduler, key) {
        None => Holds::Off,
        Some(PauseView {
            by: PausedBy::Away, ..
        }) => Holds::Away,
        Some(_) => Holds::On,
    }
}

/// Does `what`, given what the pause holds back, while no pause begins or
/// is lifted. Neither can `what` begin or lift one: it would wait for
/// itself.
pub(crate) fn while_it_holds<T>(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    what: impl FnOnce(Holds) -> T,
) -> T {
    let _serial = UPDATE.lock().unwrap_or_else(PoisonError::into_inner);
    what(holds(scheduler, key))
}

/// Pauses Hatchling at `now`, `by` the owner or their being away, and the
/// pause as it then stands.
///
/// A pause already on stays as it was, since when it began, except that
/// the owner's own pause takes the place of an away one: being away
/// spares the schedules the owner marked to keep running, and their own
/// pause doesn't. One that couldn't be read is replaced by the owner's,
/// since now, whoever pauses: being away never spares what it held back.
///
/// Once it's written, each run in flight that runs without the owner is
/// stopped, its whole tree, as is each launched until the pause is lifted:
/// a run the owner started in the chat isn't, nor, while it's the away
/// pause, one of a schedule the owner marked to keep running. What each
/// stopped run had asked to do later is held for the owner.
///
/// # Errors
///
/// Returns [`Error`] when the broker has no schedule store, or the pause
/// can't be written whole: then a pause may be on or not, as [`pause_here`] says,
/// and when it's the owner who paused, each run in flight that runs without
/// them is stopped all the same.
pub fn pause(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    now: Timestamp,
    by: PausedBy,
) -> Result<PauseView, Error> {
    pause_due(scheduler, key, now, by, now)
}

/// [`pause`] at `now`, that was to begin at `from`: earlier when Hatchling
/// wasn't running then. What came due since `from` the pause holds back.
///
/// # Errors
///
/// As [`pause`].
pub(crate) fn pause_due(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    now: Timestamp,
    by: PausedBy,
    from: Timestamp,
) -> Result<PauseView, Error> {
    if !scheduler.enabled() {
        return Err(no_store());
    }
    let _serial = UPDATE.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = keep(scheduler, key, now, by, from);
    let stopped = match &kept {
        Ok(pause) => crate::run_launcher::pause_runs(&scheduler.root, pause.by == PausedBy::Away),
        Err(_) if by == PausedBy::Owner => crate::run_launcher::stop_runs(&scheduler.root),
        Err(_) => Vec::new(),
    };
    crate::schedule_ops::hold_asked_by_each(scheduler, key, &stopped);
    let pause = kept?;
    tracing::info!(
        stopped = stopped.len(),
        "paused: the runs in flight without the owner are stopped"
    );
    Ok(pause.view())
}

/// Writes the pause at `now`, `by` whom, that was to begin at `from`, as
/// [`pause_due`] says: the pause as it then stands.
fn keep(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    now: Timestamp,
    by: PausedBy,
    from: Timestamp,
) -> Result<Pause, Error> {
    let vault = vault(&scheduler.root, key)?;
    let since = u64::try_from(now.as_second()).unwrap_or(0);
    // One that can't be read held everything back: it's written afresh as
    // the owner's, never as the away pause, which would let what they
    // marked to keep running run again.
    let kept = read_json::<Kept>(&vault, PAUSE).map_or_else(
        |error| {
            tracing::warn!(%error, "the pause couldn't be read: it's written afresh, as the owner's");
            Some(Pause {
                since,
                by: PausedBy::Owner,
                held_from: None,
            })
        },
        |kept| kept.and_then(|kept| kept.paused),
    );
    let pause = match kept {
        Some(on) if on.by == by || on.by == PausedBy::Owner => on,
        // What was held back while they were away is held back still.
        Some(on) => Pause {
            since,
            by,
            held_from: on.held_from,
        },
        None => Pause {
            since,
            by,
            held_from: u64::try_from(from.min(now).as_second()).ok(),
        },
    };
    write_json(
        &vault,
        PAUSE,
        &Kept {
            paused: Some(pause),
        },
    )?;
    Ok(pause)
}

/// Lifts the pause at `now`, and what the schedules missed.
///
/// Each schedule due by then moves on to its first fire after `now`, and
/// what each missed is answered, none of it run, but for a schedule the
/// owner marked to keep running when it's the away pause that's lifted:
/// that one ran on. One that fires once and was due before Hatchling held it
/// back still runs. Nothing moves when Hatchling wasn't paused, and the
/// answer is empty.
///
/// The schedules move on before the pause is lifted, so a tick between
/// never sees a missed fire due and unpaused.
///
/// # Errors
///
/// Returns [`Error`] when the broker has no schedule store, or the store
/// can't be read or written: then Hatchling is still paused, though some
/// schedules may have moved on.
pub fn resume(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    now: Timestamp,
) -> Result<Vec<MissedFire>, Error> {
    if !scheduler.enabled() {
        return Err(no_store());
    }
    let _serial = UPDATE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(&scheduler.root, key)?;
    // One that can't be read is a pause, and lifting it moves the
    // schedules on as for the owner's.
    let on = read_json::<Kept>(&vault, PAUSE).map_or(Some((PausedBy::Unreadable, None)), |kept| {
        let pause = kept.and_then(|kept| kept.paused)?;
        // One later than now, as after the clock was set back, isn't known
        // either: nothing was due before the first moment there is.
        let known = |from: u64| {
            let from = i64::try_from(from).ok();
            from.filter(|from| *from <= now.as_second())
                .unwrap_or(i64::MIN)
        };
        let began = pause.held_from.map(|from| HeldFrom {
            all: known(from),
            kept_running: known(pause.since),
        });
        Some((pause.by, began))
    });
    let Some((by, began)) = on else {
        crate::run_launcher::resume_runs(&scheduler.root);
        return Ok(Vec::new());
    };
    let missed = SealedScheduleStore::new(&scheduler.root, key).move_on_from(
        now,
        began,
        by == PausedBy::Away,
    )?;
    // The board first: a tick that reads the pause lifted never launches
    // a run the board would stop. Were the write to fail, the store is
    // still paused, and no tick launches anything.
    crate::run_launcher::resume_runs(&scheduler.root);
    write_json(&vault, PAUSE, &Kept::default())?;
    Ok(missed)
}

/// Keeps the pause that `today`'s schedule store holds, on in the one a
/// restore has `staged`, and what the owner is told: nothing when Hatchling
/// isn't paused.
///
/// One that can't be read held everything back, so it comes back as the
/// owner's, since `now`, as in [`pause`]; `today` is `None` when its store
/// can't be opened. The backup's own stays when that's the owner's, or can't
/// be read: it holds back as much.
///
/// # Errors
///
/// Returns [`Error`] when it can't be kept: then nothing is to be restored.
pub(crate) fn stays_on(
    today: Option<&SealedVault<'_>>,
    staged: &std::path::Path,
    key: &dyn OpensStores,
    now: Timestamp,
) -> Result<Option<&'static str>, Error> {
    let kept = today.and_then(|vault| read_json::<Kept>(vault, PAUSE).ok());
    let (on, told) = match kept {
        Some(kept) => match kept.and_then(|kept| kept.paused) {
            Some(on) => (on, "Hatchling was paused, and it still is."),
            None => return Ok(None),
        },
        None => (
            Pause {
                since: u64::try_from(now.as_second()).unwrap_or(0),
                by: PausedBy::Owner,
                held_from: None,
            },
            "Whether Hatchling was paused couldn't be read, so it's paused: resume it when you're ready.",
        ),
    };
    let vault = vault(staged, key)?;
    let holds_as_much = read_json::<Kept>(&vault, PAUSE).map_or(true, |kept| {
        kept.and_then(|kept| kept.paused)
            .is_some_and(|then| then.by == PausedBy::Owner)
    });
    if !holds_as_much {
        write_json(&vault, PAUSE, &Kept { paused: Some(on) })?;
    }
    Ok(Some(told))
}

/// What the owner is told of the pause the schedule store a restore has
/// `staged` brings back, when today's has none: nothing when it has none
/// either. One that can't be read holds everything back.
pub(crate) fn comes_back(staged: &std::path::Path, key: &dyn OpensStores) -> Option<&'static str> {
    let kept = vault(staged, key).map(|vault| read_json::<Kept>(&vault, PAUSE));
    match kept {
        Ok(Ok(kept)) => kept.and_then(|kept| kept.paused).map(|_| {
            "Hatchling was paused when the backup was made, so it's paused again: resume it when you're ready."
        }),
        _ => Some(
            "Whether Hatchling was paused when the backup was made couldn't be read, so it's paused: resume it when you're ready.",
        ),
    }
}

fn no_store() -> Error {
    Error::ScheduleStore {
        reason: String::from("scheduling is off: there's nothing to pause"),
    }
}

#[cfg(test)]
#[allow(clippy::redundant_pub_crate)]
pub(crate) mod tests;
