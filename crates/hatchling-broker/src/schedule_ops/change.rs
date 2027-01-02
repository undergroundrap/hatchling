//! The owner's change of a schedule in place (WO-076).
//!
//! What may change, and what becomes of the record, is
//! [`hatchling_scheduler::change`]'s to say. Here it's read, decided and
//! written under one hold of the store, the one the clock claims a run
//! under: a stop leaves the old schedule or the new one, whole, and a tick
//! that read the old one has its claim refused.

use std::sync::PoisonError;

use hatchling_core::ui::{ScheduleChange, SchedulePlan};
use hatchling_scheduler::Timestamp;
use hatchling_scheduler::change::{Now, change};
use hatchling_vault::OpensStores;

use super::{STORE, SealedScheduleStore, entry_name, held_grants, write_json};
use crate::{Config, Error};

/// The owner's own pages: what goes to one is written for it.
pub(super) const PAGES: [&str; 2] = [crate::feed_page::FEED_PAGE, crate::suggestions::IDEAS_PAGE];

/// Changes the schedule `id` from `was`, the plan the owner's app showed, to
/// `to`, at `now`.
///
/// The owner's alone: whoever calls it has checked that. The log says
/// which schedule, and which of its three parts changed, never what they
/// say.
#[must_use]
pub fn change_schedule(
    config: &Config,
    key: &dyn OpensStores,
    id: &str,
    was: &SchedulePlan,
    to: &SchedulePlan,
    now: Timestamp,
) -> ScheduleChange {
    if !config.scheduler.enabled() {
        return ScheduleChange::Off;
    }
    let store = SealedScheduleStore::new(&config.scheduler.root, key);
    let held = held_grants(config);
    // No pause begins or ends in between, so whether a run that's due
    // counts as missed is never settled by the wrong times.
    let changed = crate::pause_ops::while_it_holds(&config.scheduler, key, |paused| {
        let now = Now {
            held: &held,
            pages: &PAGES,
            paused,
            at: now,
        };
        store.change(id, was, to, now).unwrap_or_else(|error| {
            tracing::error!(schedule = %id, %error, "schedule store failed on a change");
            ScheduleChange::Failed
        })
    });
    // Where a run of what it was got to says nothing of what it is now. Saved
    // as it was, it's the same schedule. A pause doesn't wait for this: it
    // would for the notes' disk.
    if was != to && matches!(changed, ScheduleChange::Changed { .. }) {
        crate::run_note::schedule_changed(config, key, id);
    }
    changed
}

impl SealedScheduleStore<'_> {
    /// Changes the schedule `id` from `was` to `to`: one record, written
    /// whole, or nothing.
    fn change(
        &self,
        id: &str,
        was: &SchedulePlan,
        to: &SchedulePlan,
        now: Now<'_>,
    ) -> Result<ScheduleChange, Error> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(stored) = Self::latest(&vault, id)? else {
            return Ok(ScheduleChange::NotFound);
        };
        let (changed, owed) = match change(&stored, was, to, now) {
            Ok(Some(changed)) => changed,
            Ok(None) => return Ok(ScheduleChange::Changed { owed: false }),
            Err(kept) => return Ok(kept),
        };
        write_json(&vault, &entry_name(id), &changed)?;
        tracing::info!(
            schedule = %id,
            time = stored.when != changed.when,
            words = stored.called() != changed.called(),
            place = stored.channel != changed.channel,
            owed,
            "the owner changed a schedule"
        );
        Ok(ScheduleChange::Changed { owed })
    }
}

#[cfg(test)]
mod tests;
