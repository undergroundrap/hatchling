//! What the owner's Memory page says of the memory loop (WO-058 slice 3):
//! what its last run that applied did, and the owner's switch for it.
//!
//! Both are kept in the sealed schedule store, so answering needs its key:
//! the loop's state ([`crate::memory_apply::state`]) and the background
//! clock's ([`crate::background_ops`]). Never what the loop read or wrote,
//! only its counts.

use hatchling_core::ui::{KeptOp, KeptResult, LoopReport};
use hatchling_vault::OpensStores;

use crate::Config;
use crate::memory_loop::LOOP;

/// What the owner asked of the memory loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// What it last did.
    Report,
    /// Turn it on or off.
    Switch(bool),
    /// Run it now (#846).
    Now,
}

/// Answers the owner's `op` on their memory, with `key` to the schedule
/// store: `loop`, `set_loop` and `run_loop` here, every other op as
/// [`crate::memory_keep::handle_kept_op`] answers it.
#[must_use]
pub fn handle(config: &Config, key: &dyn OpensStores, op: &KeptOp) -> KeptResult {
    let asked = match op {
        KeptOp::Loop => Asked::Report,
        KeptOp::SetLoop { on } => Asked::Switch(*on),
        KeptOp::RunLoop => Asked::Now,
        KeptOp::List { .. }
        | KeptOp::Confirm { .. }
        | KeptOp::Mode
        | KeptOp::SetMode { .. }
        | KeptOp::Usage
        | KeptOp::Document => return crate::memory_keep::handle_kept_op(config, op),
        // A forget and a save are the owner curating their memory (#866):
        // what's kept without them must rest on words said after.
        KeptOp::Forget { .. } => {
            let forgot = crate::memory_keep::handle_kept_op(config, op);
            if forgot == KeptResult::Forgotten {
                crate::memory_curated::mark_now(config, key);
            }
            return forgot;
        }
        KeptOp::SaveDocument {
            text,
            version,
            confirm,
        } => {
            let saved = crate::memory_document::save(config, key, text, version, *confirm);
            if matches!(saved, KeptResult::Saved { .. }) {
                crate::memory_curated::mark_now(config, key);
            }
            return saved;
        }
    };
    if config.memory.root.as_os_str().is_empty() {
        return KeptResult::Off;
    }
    // With no schedule store there's no clock: the loop never runs.
    if !config.scheduler.enabled() {
        if asked != Asked::Report {
            tracing::error!("the memory loop can't be switched or run: there's no schedule store");
            return KeptResult::Failed;
        }
        return KeptResult::Loop {
            report: LoopReport::default(),
        };
    }
    let store = crate::background_ops::SealedBackgroundStore::new(&config.scheduler.root, key);
    let clock = match asked {
        Asked::Report => store.read(),
        Asked::Switch(on) => crate::background_ops::set_loop_on(&config.scheduler, key, LOOP, on),
        // Off, it isn't made due: the answer says it's off.
        Asked::Now => store.read().and_then(|clock| {
            if clock.on(LOOP) {
                let now = hatchling_scheduler::Timestamp::now().as_second();
                crate::background_ops::run_now(&config.scheduler, key, LOOP, now)
            } else {
                Ok(clock)
            }
        }),
    };
    let clock = match clock {
        Ok(clock) => clock,
        Err(error) => {
            tracing::error!(%error, "the memory loop's switch couldn't be read or set");
            return KeptResult::Failed;
        }
    };
    let ran = match crate::memory_apply::state(&config.scheduler, key) {
        Ok(ran) => ran,
        Err(error) => {
            tracing::error!(%error, "the memory loop's last run couldn't be read");
            return KeptResult::Failed;
        }
    };
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    KeptResult::Loop {
        report: LoopReport {
            on: clock.on(LOOP),
            last_run: ran.last_run,
            merged: count(ran.applied.merged),
            corrected: count(ran.applied.corrected),
            kept: count(ran.applied.kept),
            asked: count(ran.applied.asked),
            waiting: count(ran.applied.waiting),
        },
    }
}

#[cfg(test)]
#[path = "memory_loop_report_tests.rs"]
mod tests;
