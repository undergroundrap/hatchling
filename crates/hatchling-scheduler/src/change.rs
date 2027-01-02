//! Changing a schedule in place (WO-076): what becomes of its record when
//! the owner changes when it runs, what it's asked, or where its answers
//! go.
//!
//! Only the owner's own schedules, and never more than they were given: one
//! permission in the record names its place, and a new place exchanges that
//! one and no other. Everything is decided from the record as it's stored,
//! so the broker reads it, asks here and writes the answer under one lock.

use std::collections::BTreeSet;

use hatchling_core::ui::{ScheduleChange, SchedulePlan};
use hatchling_core::{ScheduleGrant, ScheduleRefusal, ScheduleSpec};
use jiff::Timestamp;

use crate::dispatcher::Pause;
use crate::schedule::{Creator, OccurrenceState, Schedule, ScheduledScript, Timing, check_task};

/// What a change is decided by, beside the record.
#[derive(Debug, Clone, Copy)]
pub struct Now<'a> {
    /// What the broker may do now: a new place must be one it may send to.
    pub held: &'a BTreeSet<ScheduleGrant>,
    /// The owner's own pages, which a schedule is written for: none is
    /// moved to one, and one there isn't changed here.
    pub pages: &'a [&'a str],
    /// What the pause holds back.
    pub paused: Pause,
    /// The time.
    pub at: Timestamp,
}

/// `stored` as the owner wants it, `to`, made from the plan the app showed,
/// `was`; and whether a run that was due is still to come first. None when
/// it's so already, and there's nothing to write.
///
/// The record keeps its id, who made it, what it may do and whether it keeps
/// running. Its revision moves on, so a claim made from the old one is
/// refused.
///
/// # Errors
///
/// Why nothing changes: any [`ScheduleChange`] but `Changed`.
pub fn change(
    stored: &Schedule,
    was: &SchedulePlan,
    to: &SchedulePlan,
    now: Now<'_>,
) -> Result<Option<(Schedule, bool)>, ScheduleChange> {
    if !may_change(stored, now.pages) {
        return Err(ScheduleChange::NotChangeable);
    }
    // Before the rest, so a change whose answer was lost is safe to ask
    // for again, whatever happened to the schedule meanwhile.
    if says(stored, to) {
        return Ok(None);
    }
    if !says(stored, was) {
        return Err(ScheduleChange::Stale);
    }
    let retimed = stored.when != to.when;
    // A script that's stopped has no run to come: a new time starts nothing
    // before its owner does (WO-079).
    let stopped = stored.script.as_ref().is_some_and(ScheduledScript::stopped);
    let due = !stopped && (stored.ledger.retried || stored.next_due <= now.at.as_second());
    // One time changed for another moves its one run, which starts nothing:
    // paused too, and there a resume would count that run as missed and let
    // the schedule go.
    let once = matches!(stored.when, ScheduleSpec::Once { .. })
        && matches!(to.when, ScheduleSpec::Once { .. });
    settled(stored)?;
    if retimed && due && !once && held_back(stored, now.paused) {
        return Err(ScheduleChange::DueWhilePaused);
    }
    let refused = |reason| ScheduleChange::Refused { reason };
    check_task(&to.task, &[]).map_err(refused)?;
    let mut changed = stored.clone();
    if stored.channel != to.channel {
        if stored.script.is_some() {
            // What a script prints is for the owner's chat alone (WO-079).
            return Err(refused(ScheduleRefusal::ChannelNotGranted));
        }
        changed.grants = moved(stored, &to.channel, now).map_err(refused)?;
        changed.channel.clone_from(&to.channel);
    }
    let mut owed = false;
    if retimed {
        let first = Timing::parse(&to.when)
            .and_then(|timing| timing.first(now.at))
            .map_err(refused)?;
        // Any other run that's due happens, and the new times follow it.
        owed = due && !once;
        if !owed {
            changed.next_due = first.as_second();
            changed.ledger.retried = false;
        }
        changed.when.clone_from(&to.when);
    }
    changed.call(&to.task);
    changed.ledger.revision = stored.ledger.revision.saturating_add(1);
    Ok(Some((changed, owed)))
}

/// Whether `schedule` is one the owner may change: one they made, by hand
/// or by approving it, whose task they're shown. A feed's, a space's and
/// one on one of their `pages` are written for where they are.
#[must_use]
pub fn may_change(schedule: &Schedule, pages: &[&str]) -> bool {
    schedule.creator == Creator::Owner
        && schedule.task_shown
        && schedule.feed.is_none()
        && schedule.space.is_none()
        && !pages.contains(&schedule.channel.as_str())
}

/// Whether `schedule` is what `plan` says.
fn says(schedule: &Schedule, plan: &SchedulePlan) -> bool {
    schedule.when == plan.when && schedule.called() == plan.task && schedule.channel == plan.channel
}

/// Refuses while a fire of `schedule` isn't settled. Its answer goes to the
/// place the record names, under the words it has: changed now, an old
/// answer would go somewhere its owner hadn't chosen for it.
fn settled(schedule: &Schedule) -> Result<(), ScheduleChange> {
    match schedule.ledger.occurrence.as_ref().map(|fire| &fire.state) {
        // A change is never a way past a stop.
        Some(state) if state.is_held() => Err(ScheduleChange::Held),
        Some(OccurrenceState::Finished { .. }) => Err(ScheduleChange::AnswerWaits),
        Some(_) => Err(ScheduleChange::Running),
        // It ran its one time, and is about to go.
        None if schedule.ledger.exhausted => Err(ScheduleChange::NotFound),
        None => Ok(()),
    }
}

/// Whether the pause keeps `schedule` from running.
const fn held_back(schedule: &Schedule, paused: Pause) -> bool {
    match paused {
        Pause::Off => false,
        Pause::Away => !schedule.keeps_running,
        Pause::On => true,
    }
}

/// What `schedule` may do once its answers go to `place`: the same, but for
/// sending to where they went, which becomes sending there. One that may
/// send there already keeps exactly what it has, so changing straight back
/// always gives what there was.
fn moved(
    schedule: &Schedule,
    place: &str,
    now: Now<'_>,
) -> Result<Vec<ScheduleGrant>, ScheduleRefusal> {
    let send = |channel: &str| ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    };
    let (before, after) = (send(&schedule.channel), send(place));
    if now.pages.contains(&place) || !now.held.contains(&after) {
        return Err(ScheduleRefusal::ChannelNotGranted);
    }
    let mut grants = schedule.grants.clone();
    if !grants.contains(&after) {
        // Each time it's named, were it named twice: one left would be a
        // place more than there was.
        for grant in grants.iter_mut().filter(|grant| **grant == before) {
            *grant = after.clone();
        }
    }
    Ok(grants)
}

#[cfg(test)]
#[path = "change_tests.rs"]
mod tests;
