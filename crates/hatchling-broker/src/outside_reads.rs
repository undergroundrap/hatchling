//! What a run that wasn't the chat's read (#1506): whether what it says may
//! hold words from outside the owner's own.
//!
//! A chat run is given what schedules said in the chat. One whose run read a
//! page may hold that page's words, so the conversation then counts as one
//! that read from outside, as if the chat run had read it itself
//! ([`crate::conversation_taint`]).
//!
//! Only a run known from before it could ask for anything, and seen to read
//! nothing since, is one that didn't. Every other counts as one that did: one
//! let go for newer ones, one from before a restart. What a script prints is
//! given to no run at all.
//!
//! This is apart from the chat's own runs on purpose: those kept there may
//! have a memory kept without the owner's word, and none of these may.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_scheduler::{RunRequest, TaskBy};

/// The most runs known at once.
const MOST: usize = 256;

/// The most characters kept of what one was asked.
const MOST_ASKED: usize = 512;

/// One run.
#[derive(Debug, Clone)]
struct Known {
    cell: String,
    /// What the owner approved it to do: nothing of one asked otherwise.
    asked: Option<String>,
    from_outside: bool,
}

/// The runs known, oldest first.
#[derive(Debug)]
struct Runs(VecDeque<Known>);

impl Runs {
    fn began(&mut self, cell: &str, request: &RunRequest) {
        // One cell is one run: known already, it isn't made clean again.
        if self.0.iter().any(|run| run.cell == cell) {
            return;
        }
        if self.0.len() >= MOST {
            self.0.pop_front();
        }
        let from_outside = given_from_outside(request);
        let asked = || request.task.chars().take(MOST_ASKED).collect();
        self.0.push_back(Known {
            cell: cell.to_owned(),
            asked: (!from_outside).then(asked),
            from_outside,
        });
    }

    fn read(&mut self, cell: &str) {
        if let Some(run) = self.0.iter_mut().find(|run| run.cell == cell) {
            run.from_outside = true;
        }
    }

    fn is_known(&self, cell: &str) -> bool {
        self.0.iter().any(|run| run.cell == cell)
    }

    fn what(&self, cell: &str) -> (bool, Option<String>) {
        self.0
            .iter()
            .find(|run| run.cell == cell)
            .map_or((true, None), |run| (run.from_outside, run.asked.clone()))
    }
}

/// Whether `request` itself may hold words from outside: anything but the
/// task of a schedule the owner approved, which no run proposed after it had
/// read from there.
const fn given_from_outside(request: &RunRequest) -> bool {
    // An event's text is whoever caused it, a follow-up's task its run's, a
    // space's tasks any of its members', and a schedule's may be an agent's, or
    // approved as one a run wrote after it had read from outside.
    matches!(request.by, TaskBy::Another)
        || request.event.is_some()
        || request.depth > 0
        || request.space.is_some()
        || request.feed.is_some()
}

/// The broker's own.
static RUNS: Mutex<Runs> = Mutex::new(Runs(VecDeque::new()));

fn runs() -> MutexGuard<'static, Runs> {
    RUNS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run in `cell` is about to start for `request`: noted before its session
/// can ask for anything, so nothing it reads is missed.
pub fn began(cell: &str, request: &RunRequest) {
    runs().began(cell, request);
}

/// The run in `cell` is about to read from outside. Nothing for one that
/// isn't known here: it counts as one that did.
pub fn read(cell: &str) {
    runs().read(cell);
}

/// Whether `cell`'s is a run that's known here.
#[must_use]
pub fn is_known(cell: &str) -> bool {
    runs().is_known(cell)
}

/// Whether what the run in `cell` says may hold words from outside, and what
/// it was asked, when that's known.
#[must_use]
pub fn what(cell: &str) -> (bool, Option<String>) {
    runs().what(cell)
}

#[cfg(test)]
#[path = "outside_reads_tests.rs"]
mod tests;
