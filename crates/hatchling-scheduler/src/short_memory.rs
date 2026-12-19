//! Runs nobody is waiting for, held back while the computer is short of
//! memory (#1335).

use crate::background::GAP_SECS;

/// The longest such a run waits, in seconds: an hour.
///
/// A computer may always be short, one with a big model loaded, say, and its
/// schedules run all the same. What they may take is limited either way.
pub const LONGEST_WAIT_SECS: i64 = 60 * 60;

/// The shortest wait the owner is told of, in seconds: five minutes.
pub const TOLD_SECS: i64 = 5 * 60;

/// How long something has waited for memory, counted from look to look.
///
/// Time the computer slept, or its clock jumped over, isn't a wait: one look
/// adds [`GAP_SECS`] at most.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Waited {
    secs: i64,
    seen: Option<i64>,
}

impl Waited {
    /// It's still waiting at `now`, in Unix seconds.
    #[must_use]
    pub fn at(self, now: i64) -> Self {
        let since = now.saturating_sub(self.seen.unwrap_or(now));
        Self {
            secs: self.secs.saturating_add(since.clamp(0, GAP_SECS)),
            seen: Some(now),
        }
    }

    /// How long that is, in seconds.
    #[must_use]
    pub const fn secs(self) -> i64 {
        self.secs
    }

    /// Whether it has waited as long as anything does.
    #[must_use]
    pub const fn over(self) -> bool {
        self.secs >= LONGEST_WAIT_SECS
    }

    /// The whole minutes of it, when it's long enough to tell the owner of.
    #[must_use]
    pub const fn told_minutes(self) -> Option<i64> {
        if self.secs < TOLD_SECS {
            None
        } else {
            Some(self.secs / 60)
        }
    }
}

/// How long the computer has been short of memory, if it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Short(Option<Waited>);

impl Short {
    /// Not short of memory, as far as is known.
    #[must_use]
    pub const fn new() -> Self {
        Self(None)
    }

    /// Takes whether memory is `low` at `now`, in Unix seconds, and says
    /// whether what's due waits: while it's low, for an hour at most.
    pub fn holds(&mut self, low: bool, now: i64) -> bool {
        self.0 = low.then(|| self.0.unwrap_or_default().at(now));
        self.0.is_some_and(|waited| !waited.over())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_790_000_000;

    /// Short of memory, what's due waits, for an hour from when it began.
    /// Then it starts all the same, and so does what's due after it, until
    /// memory has been free.
    #[test]
    fn a_wait_ends_when_memory_is_free_or_after_an_hour() {
        let mut short = Short::new();
        assert!(!short.holds(false, T0));
        for minute in 1..=60 {
            assert!(short.holds(true, T0 + minute * 60), "{minute}");
            assert!(short.holds(true, T0 + minute * 60), "asked twice at once");
        }
        assert!(!short.holds(true, T0 + 61 * 60));
        assert!(!short.holds(true, T0 + 62 * 60));
        assert!(!short.holds(false, T0 + 63 * 60));
        assert!(
            short.holds(true, T0 + 64 * 60),
            "short again, it's a new hour"
        );
    }

    /// Asleep, or with its clock set forward or back, the computer hasn't
    /// waited: a look adds three minutes at most, and never takes any away.
    #[test]
    fn time_asleep_is_no_wait() {
        let waited = Waited::default().at(T0).at(T0 + 100);
        assert_eq!(waited.secs(), 100);
        assert_eq!(waited.at(T0 + 100 + GAP_SECS).secs(), 100 + GAP_SECS);
        let woke = waited.at(T0 + 10 * 60 * 60);
        assert_eq!(woke.secs(), 100 + GAP_SECS);
        let back = woke.at(T0);
        assert_eq!(back.secs(), 100 + GAP_SECS, "set back");
        assert_eq!(back.at(T0 + 60).secs(), 160 + GAP_SECS);
        let extremes = Waited::default().at(i64::MIN).at(i64::MAX);
        assert_eq!(extremes.secs(), GAP_SECS);
    }

    /// The owner is told of a wait from five minutes on, in whole minutes.
    #[test]
    fn a_short_wait_goes_untold() {
        let waited = |secs| Waited { secs, seen: None };
        assert_eq!(waited(TOLD_SECS - 1).told_minutes(), None);
        assert_eq!(waited(TOLD_SECS).told_minutes(), Some(5));
        assert_eq!(waited(25 * 60 + 59).told_minutes(), Some(25));
        assert!(!waited(LONGEST_WAIT_SECS - 1).over());
        assert!(waited(LONGEST_WAIT_SECS).over());
    }
}
