//! Failures injected into the vault's atomic write, for tests only (WO-025).
//!
//! A store writes a temp file, syncs it, renames it over the entry, and
//! syncs the directory. Whatever stores through the vault has to hold up
//! when any one of those fails: before the rename, nothing changed; after
//! it, the new state is visible but may not be durable. A test chooses the
//! step at which the next store on its thread fails ([`fail_next`]), or a
//! later one does ([`fail_nth`]).
//!
//! Test-only by construction: the switch exists in the vault's own tests and
//! behind the off-by-default `fault-injection` feature, which only test
//! builds of other crates enable. In any other build every step goes ahead,
//! and no build that ships carries the switch.
//!
//! Reading an entry and removing one can fail too, and a disk that fails for a
//! moment fails several times in a row ([`fail_from`]). And a store can stop
//! for good before one of its changes, whichever kind it is, as when Hatchling
//! is killed ([`stop_at`]).

/// A step of the vault's atomic write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Writing the temp file.
    TempWrite,
    /// Syncing the temp file.
    TempSync,
    /// Renaming it over the entry.
    Rename,
    /// Syncing the directory, after the rename: the new state is visible,
    /// but may not be durable.
    DirSync,
    /// Opening an entry to read it.
    Read,
    /// Removing an entry.
    Remove,
}

#[cfg(any(test, feature = "fault-injection"))]
std::thread_local! {
    /// The step to fail at, how many times it goes ahead first, and how many
    /// times it fails then.
    static NEXT: std::cell::Cell<Option<(Step, usize, usize)>> = const { std::cell::Cell::new(None) };
    /// How many changes go ahead before the store stops for good.
    static STOPS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Whether it failed since it was chosen.
    static FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next store on this thread fail at `step`, once.
#[cfg(any(test, feature = "fault-injection"))]
pub fn fail_next(step: Step) {
    fail_nth(step, 0);
}

/// Makes the store on this thread that reaches `step` for the `skipped`th
/// time after this, counted from 0, fail there, once: those before it go
/// ahead.
#[cfg(any(test, feature = "fault-injection"))]
pub fn fail_nth(step: Step, skipped: usize) {
    fail_from(step, skipped, 1);
}

/// [`fail_nth`], failing `times` times in a row from there on.
#[cfg(any(test, feature = "fault-injection"))]
pub fn fail_from(step: Step, skipped: usize, times: usize) {
    FAILED.with(|failed| failed.set(false));
    NEXT.with(|next| next.set(Some((step, skipped, times))));
}

/// Stops the store on this thread before the `skipped`th change it makes to
/// the disk after this, counted from 0, as when Hatchling is killed there.
///
/// From there on nothing is written, removed or read. What it reads before
/// doesn't count.
#[cfg(any(test, feature = "fault-injection"))]
pub fn stop_at(skipped: usize) {
    FAILED.with(|failed| failed.set(false));
    STOPS.with(|stops| stops.set(Some(skipped)));
}

/// Fails no more on this thread. Whether the failure last chosen came: when
/// it didn't, what ran had fewer such steps.
#[cfg(any(test, feature = "fault-injection"))]
#[must_use]
pub fn fail_no_more() -> bool {
    NEXT.with(|next| next.set(None));
    STOPS.with(|stops| stops.set(None));
    FAILED.with(|failed| failed.replace(false))
}

/// Fails here when a test asked for a failure at `step`; goes ahead
/// otherwise.
///
/// # Errors
///
/// Returns [`crate::Error::Io`] at the step a test chose.
#[cfg(any(test, feature = "fault-injection"))]
pub(crate) fn at(step: Step) -> Result<(), crate::Error> {
    if let Some(left) = STOPS.with(std::cell::Cell::get) {
        let stopped = FAILED.with(std::cell::Cell::get);
        if stopped || (left == 0 && step != Step::Read) {
            FAILED.with(|failed| failed.set(true));
            return Err(injected(step));
        }
        if step != Step::Read {
            STOPS.with(|stops| stops.set(Some(left - 1)));
        }
        return Ok(());
    }
    match NEXT.with(std::cell::Cell::get) {
        Some((at, 0, times)) if at == step => {
            FAILED.with(|failed| failed.set(true));
            NEXT.with(|next| next.set((times > 1).then(|| (at, 0, times - 1))));
            Err(injected(step))
        }
        Some((at, left, times)) if at == step => {
            NEXT.with(|next| next.set(Some((at, left - 1, times))));
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The failure a test asked for, at `step`.
#[cfg(any(test, feature = "fault-injection"))]
fn injected(step: Step) -> crate::Error {
    crate::Error::Io {
        source: std::io::Error::other(format!("a failure injected at {step:?}")),
    }
}

/// Every step goes ahead: no failure can be injected in this build.
#[cfg(not(any(test, feature = "fault-injection")))]
#[allow(
    clippy::unnecessary_wraps,
    reason = "the same signature as the injecting build's, so the write path reads alike in both"
)]
pub(crate) const fn at(_step: Step) -> Result<(), crate::Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failure is injected once, at its step alone.
    #[test]
    fn a_failure_fires_once_at_its_step() {
        fail_next(Step::Rename);
        assert!(at(Step::TempWrite).is_ok());
        assert!(at(Step::Rename).is_err());
        assert!(at(Step::Rename).is_ok(), "once");
    }

    /// A later failure lets the step go ahead as many times as it was
    /// told, then fires once, and no other step counts towards it.
    #[test]
    fn a_later_failure_fires_after_its_step_goes_ahead() {
        fail_nth(Step::DirSync, 2);
        assert!(at(Step::TempWrite).is_ok());
        assert!(at(Step::DirSync).is_ok());
        assert!(at(Step::Rename).is_ok());
        assert!(at(Step::DirSync).is_ok());
        assert!(at(Step::DirSync).is_err());
        assert!(at(Step::DirSync).is_ok(), "once");
    }

    /// One that lasts fails as many times in a row as it was told, and what
    /// was chosen can be taken back; either way it's told whether it came.
    #[test]
    fn a_failure_that_lasts_fires_as_often_as_it_was_told() {
        fail_from(Step::Read, 1, 2);
        assert!(at(Step::Read).is_ok());
        assert!(at(Step::Remove).is_ok());
        assert!(at(Step::Read).is_err());
        assert!(at(Step::Read).is_err());
        assert!(at(Step::Read).is_ok(), "twice");
        assert!(fail_no_more());
        fail_from(Step::Read, 1, 1);
        assert!(at(Step::Read).is_ok());
        assert!(!fail_no_more(), "it hadn't come");
        assert!(at(Step::Read).is_ok(), "nor does it now");
    }

    /// A stop comes before a change of any kind, reads don't count towards
    /// it, and nothing goes ahead after it, a read neither.
    #[test]
    fn nothing_goes_ahead_after_a_stop() {
        stop_at(2);
        for step in [Step::Read, Step::TempWrite, Step::Read, Step::Remove] {
            assert!(at(step).is_ok(), "{step:?}");
        }
        assert!(at(Step::Read).is_ok(), "what's there is still read");
        for step in [Step::Rename, Step::Read, Step::TempWrite, Step::Remove] {
            assert!(at(step).is_err(), "{step:?}");
        }
        assert!(fail_no_more());
        assert!(at(Step::Rename).is_ok(), "it's over");
        stop_at(1);
        assert!(at(Step::DirSync).is_ok());
        assert!(!fail_no_more(), "it hadn't come");
    }
}
