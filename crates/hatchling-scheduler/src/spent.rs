//! What was spent of a bound a day has (#798, #800): when each was, over
//! the last 24 hours rather than a calendar day, so midnight doesn't give
//! a second day's worth.
//!
//! **A clock set back gives no more** while it stays back. A time later than
//! now counts, and is moved to now ([`Spent::settle`]): it's let go a day
//! from here, not when the clock reaches it again, which could be years.
//!
//! **A clock set forward does.** Each time is only what the clock said then,
//! so a clock set a day or more ahead frees the whole day at once. So does
//! one put right again after it was set back a day or more: what was moved
//! back, or spent meanwhile, is then a day old. What's bounded is what the
//! clock calls a day, not a day by any other measure.

use serde::{Deserialize, Serialize};

/// A day, in seconds.
pub const DAY_SECS: i64 = 86_400;

/// When each thing a day bounds was done, Unix seconds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Spent(Vec<i64>);

impl Spent {
    /// Whether nothing is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many of `most` a day are left at `now`.
    #[must_use]
    pub fn left(&self, most: usize, now: i64) -> usize {
        let spent = self.0.iter().filter(|at| in_day(**at, now)).count();
        most.saturating_sub(spent)
    }

    /// Lets go of what's a day old at `now`, and moves what's later than
    /// it to it.
    pub fn settle(&mut self, now: i64) {
        self.0.retain(|at| in_day(*at, now));
        for at in &mut self.0 {
            *at = now.min(*at);
        }
        self.0.sort_unstable();
    }

    /// Notes `count` spent at `now`.
    pub fn spend(&mut self, now: i64, count: usize) {
        self.settle(now);
        self.0.extend(std::iter::repeat_n(now, count));
    }

    /// When one of `most` a day is free again, once settled: none when one
    /// is now, or a day has none.
    #[must_use]
    pub fn next_at(&self, most: usize, now: i64) -> Option<i64> {
        if self.left(most, now) > 0 {
            return None;
        }
        // The last `most` hold it: the first of them to go frees one.
        let first = self.0.len().checked_sub(most)?;
        self.0
            .get(first)
            .map(|at| now.min(*at).saturating_add(DAY_SECS))
    }
}

/// Whether `at` is within the day before `now`, or after it.
const fn in_day(at: i64, now: i64) -> bool {
    now.saturating_sub(at) < DAY_SECS
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_795_692_660;

    #[test]
    fn a_days_bound_is_held_and_freed_a_day_after_each() {
        let mut spent = Spent::default();
        assert!(spent.is_empty());
        assert_eq!((spent.left(3, T0), spent.next_at(3, T0)), (3, None));
        spent.spend(T0, 2);
        assert!(!spent.is_empty());
        assert_eq!((spent.left(3, T0), spent.next_at(3, T0)), (1, None));
        spent.spend(T0 + 60, 1);
        assert_eq!(spent.left(3, T0 + 60), 0, "at the bound");
        assert_eq!(spent.next_at(3, T0 + 60), Some(T0 + DAY_SECS));
        // The last second of the day, and the one after it.
        assert_eq!(spent.left(3, T0 + DAY_SECS - 1), 0);
        assert_eq!(spent.left(3, T0 + DAY_SECS), 2);
        assert_eq!(spent.left(3, T0 + DAY_SECS + 59), 2);
        assert_eq!(spent.left(3, T0 + DAY_SECS + 60), 3);
        // More than the bound, as one lowered since leaves: none till the
        // last of them that hold it goes.
        assert_eq!(spent.left(1, T0 + 60), 0);
        assert_eq!(spent.next_at(1, T0 + 60), Some(T0 + 60 + DAY_SECS));
        assert_eq!(spent.next_at(0, T0), None, "a day that has none");
        assert_eq!(
            spent.next_at(3, T0 + DAY_SECS),
            None,
            "free now, though not settled yet"
        );
        spent.spend(T0 + DAY_SECS, 0);
        assert_eq!(spent, Spent(vec![T0 + 60]), "what's a day old is let go");
    }

    #[test]
    fn a_clock_set_back_gives_no_more_and_never_holds_for_years() {
        let year = 365 * DAY_SECS;
        let mut spent = Spent::default();
        spent.spend(T0, 3);
        for back in [1, DAY_SECS, year] {
            let now = T0 - back;
            assert_eq!(spent.left(3, now), 0, "{back}");
            assert_eq!(spent.next_at(3, now), Some(now + DAY_SECS), "{back}");
        }
        spent.settle(T0 - year);
        assert_eq!(spent.left(3, T0 - year + DAY_SECS - 1), 0);
        assert_eq!(spent.left(3, T0 - year + DAY_SECS), 3, "a day, not a year");
        // Settled in order, whatever order they were in.
        let mut mixed = Spent(vec![T0 + 5, T0 - 9, T0 - DAY_SECS]);
        mixed.settle(T0);
        assert_eq!(mixed, Spent(vec![T0 - 9, T0]));
        assert_eq!(DAY_SECS, 86_400);
    }
}
