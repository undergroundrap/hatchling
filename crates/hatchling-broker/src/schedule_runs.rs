//! The runs of schedules going on now, and the owner's Stop of one (#1584).
//!
//! A chat's run has its Stop (WO-051), and a pause stops every run there is
//! without the owner (WO-070). This stops one of those, by the same list and
//! the same hit: its whole tree ends, its schedule stays.
//!
//! Only the owner's own connection reaches it ([`crate::api_ops`]): no session
//! op does, so nothing in a cell can. What's stopped is a run, and not
//! whatever its schedule runs as the request comes in: the app says which one
//! it was showing, and once that's over there's nothing to stop.

use hatchling_core::subagent::{ActivityEvent, SubagentEvent};
use hatchling_core::ui::{StoppedRun, UiActionResult};
use hatchling_scheduler::{Store as _, Timestamp};
use hatchling_vault::OpensStores;

use crate::Config;
use crate::schedule_ops::SealedScheduleStore;

/// The runs going on now that can still be stopped, and the schedules whose
/// last run the owner stopped.
pub(crate) fn list(config: &Config, key: &dyn OpensStores) -> UiActionResult {
    let mut stopped = Vec::new();
    if config.scheduler.enabled() {
        match SealedScheduleStore::new(&config.scheduler.root, key).load() {
            Ok(schedules) => stopped.extend(schedules.into_iter().filter_map(|schedule| {
                let due = schedule.ledger.stopped?;
                Some(StoppedRun {
                    schedule_id: schedule.id,
                    due,
                })
            })),
            // What goes on now can be stopped all the same.
            Err(error) => {
                tracing::error!(%error, "which schedules' last run was stopped can't be read");
            }
        }
    }
    UiActionResult::ScheduleRuns {
        running: crate::run_launcher::runs_under_way(&config.scheduler.root),
        stopped,
    }
}

/// The owner's Stop of `run`, one of `schedule`'s. What it had asked to do
/// later is held for them, as at a chat's Stop.
pub(crate) fn stop(
    config: &Config,
    key: &dyn OpensStores,
    schedule: &str,
    run: &str,
) -> UiActionResult {
    let (schedule_id, run) = (schedule.to_owned(), run.to_owned());
    if !crate::run_launcher::stop_scheduled(&config.scheduler.root, schedule, &run) {
        return UiActionResult::ScheduleRunOver { schedule_id, run };
    }
    tracing::info!(%schedule_id, %run, "the owner stopped a schedule's run");
    note(config, schedule, &run, false);
    crate::schedule_ops::hold_asked_by_each(&config.scheduler, key, std::slice::from_ref(&run));
    UiActionResult::ScheduleRunStopped { schedule_id, run }
}

/// Notes in Activity each of `runs`, which ended as their `schedule` was
/// removed: by its owner, or by a session that may remove an agent's.
pub(crate) fn note_removed(config: &Config, schedule: &str, runs: &[String]) {
    for run in runs {
        tracing::info!(%schedule, %run, "a schedule was removed: its run is stopped");
        note(config, schedule, run, true);
    }
}

/// Activity's one line for `run` of `schedule`, stopped by its owner or, when
/// it was `removed`, with its schedule.
fn note(config: &Config, schedule: &str, run: &str, removed: bool) {
    crate::subagent_ops::record(
        crate::run_trail::activity_log(config).as_deref(),
        &ActivityEvent {
            event_id: format!("{run}:stopped"),
            ts: Timestamp::now().to_string(),
            run_id: run.to_owned(),
            kind: SubagentEvent::RunStopped {
                schedule_id: schedule.to_owned(),
                removed,
            },
        },
        "the stop of a schedule's run",
    );
}

#[cfg(test)]
#[path = "schedule_runs_tests.rs"]
mod tests;
