//! The chat's run at work, as this broker knows it (WO-081).
//!
//! **The threat is a run a deletion doesn't know of:** the owner deletes a
//! message, or all of them, and is told that it's done, and then the run that
//! was given it ends, and its exchange is read for their memory. The run's
//! note on the disk ([`crate::in_flight`]) says what it was given, but it may
//! never have been written, or may have become unreadable.
//!
//! So that a run is at work is held here too, from before its note is
//! written until its exchange is kept or it ended. In memory alone: a run
//! never outlives the broker that started it, so nothing here is needed
//! after a restart, and an exchange it never made is never waited for.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The run at work of each conversation store, by where that is: like the
/// note, one, since the chat answers one message at a time.
static AT_WORK: Mutex<BTreeMap<PathBuf, Run>> = Mutex::new(BTreeMap::new());

/// A run at work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Run {
    /// Its token (`run-…`).
    pub(super) id: String,
    /// Whether something it was given isn't in its note, which couldn't be
    /// written.
    pub(super) untold: bool,
    /// Whether all the owner wrote was to go since it began.
    pub(super) deleted: bool,
}

impl Run {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            untold: false,
            deleted: false,
        }
    }
}

fn runs() -> MutexGuard<'static, BTreeMap<PathBuf, Run>> {
    AT_WORK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The run at work in the store at `root`.
pub(super) fn of(root: &Path) -> Option<Run> {
    runs().get(root).cloned()
}

/// The chat starts the run `run`: any before it is done.
pub(super) fn begins(root: &Path, run: &str) {
    let mut runs = runs();
    if runs.get(root).is_none_or(|at_work| at_work.id != run) {
        runs.insert(root.to_owned(), Run::new(run));
    }
}

/// The session of the run `run` is heard, which may come before the chat
/// says that it started it. It takes no other's place.
pub(super) fn heard(root: &Path, run: &str) {
    runs()
        .entry(root.to_owned())
        .or_insert_with(|| Run::new(run));
}

/// What the run `run` was given couldn't be noted.
pub(super) fn untold(root: &Path, run: &str) {
    if let Some(at_work) = runs().get_mut(root).filter(|at_work| at_work.id == run) {
        at_work.untold = true;
    }
}

/// All the owner wrote is to go, what the run at work was given too.
pub(super) fn all_deleted(root: &Path) {
    if let Some(at_work) = runs().get_mut(root) {
        at_work.deleted = true;
    }
}

/// The run `run` is done: its exchange is kept, or never will be.
pub(super) fn ended(root: &Path, run: &str) {
    let mut runs = runs();
    if runs.get(root).is_some_and(|at_work| at_work.id == run) {
        runs.remove(root);
    }
}

/// The broker starts: no run is at work in the store at `root`.
pub(super) fn starts(root: &Path) {
    runs().remove(root);
}
