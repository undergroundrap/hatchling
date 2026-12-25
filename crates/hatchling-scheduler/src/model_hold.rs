//! What waits while the model's provider turns Hatchling away (#1444).
//!
//! A run on a model that can't be called makes one call, is refused, and
//! has done nothing: begun again and again, it only fills the log. So what
//! nobody waits for isn't begun until the broker says the model can be
//! called, or that it's time for one try to find out. Why it's turned away
//! is the broker's to know: here a refused key and a used-up day would hold
//! the same.

/// How many times that count a run is put back as its model's calls are used
/// up. A run whose own call is larger than all its provider allows would be
/// turned away each time, and hold the rest each time: the next is its last.
const MOST_PUT_BACK: u32 = 3;

/// How long after the first of them that next one is the last at the
/// earliest, in seconds: an hour. Some limits start over every few minutes,
/// and may be met by others' calls each time.
const LAST_AFTER_SECS: i64 = 3600;

/// How often in a row the same run was put back as its model's calls were
/// used up, by one model, on one server, with one key.
///
/// Any call that's answered lets what waits start before the time the
/// provider gave: turned away again before that, the run was turned away for
/// the same, so it's put back and doesn't count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PutBack {
    /// How many times counted.
    counted: u32,
    /// How many there were in all.
    all: u32,
    /// Until when the calls were used up, the last time that counted, or a
    /// shorter time given since, in Unix seconds.
    until: i64,
    /// When the first was.
    first: i64,
}

impl PutBack {
    /// Put back for the first time, at `now`: its calls are used up `until`
    /// then.
    pub(crate) const fn first(until: i64, now: i64) -> Self {
        Self {
            counted: 1,
            all: 1,
            until,
            first: now,
        }
    }

    /// Put back once more, at `now`. That counts once the time of the last
    /// that did has passed, or a shorter one given since. By a clock put back
    /// to before the first, this is the first.
    pub(crate) const fn again(self, until: i64, now: i64) -> Self {
        if now < self.first {
            return Self::first(until, now);
        }
        let all = self.all.saturating_add(1);
        if now < self.until {
            // The time given may be shorter now: a limit that was raised, or
            // one by a clock that was ahead then and is right by now.
            let until = if until < self.until {
                until
            } else {
                self.until
            };
            return Self { all, until, ..self };
        }
        Self {
            counted: self.counted.saturating_add(1),
            all,
            until,
            first: self.first,
        }
    }

    /// Whether a start at `now` is its last try.
    pub(crate) const fn is_spent(self, now: i64) -> bool {
        self.counted >= MOST_PUT_BACK
            && now >= self.until
            && now.saturating_sub(self.first) >= LAST_AFTER_SECS
    }

    /// How many times it was put back, counted or not.
    pub(crate) const fn times(self) -> u32 {
        self.all
    }
}

/// How long after its owner was told that a run is turned away each time
/// they're told again, in seconds: a day, but for ten minutes. A daily one is
/// told of each day, though it took a little longer the day before.
const TOLD_AGAIN_SECS: i64 = 86_400 - 600;

/// When its owner was last told that a run is turned away each time it's
/// tried, in Unix seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Heard(Option<i64>);

impl Heard {
    /// Whether they needn't be told again at `now`. Told by a clock that was
    /// ahead then, they are.
    pub(crate) const fn lately(self, now: i64) -> bool {
        match self.0 {
            Some(told) => now >= told && now.saturating_sub(told) < TOLD_AGAIN_SECS,
            None => false,
        }
    }

    /// They were told at `now`.
    pub(crate) const fn told(&mut self, now: i64) {
        self.0 = Some(now);
    }
}

/// What it means for a run that's out that its model's calls are used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// It's put back, which counts.
    Counted,
    /// It was its last try, and is over.
    Last,
    /// Runs call another model, server or key since it started: it's put
    /// back, which doesn't count.
    Superseded,
}

impl Attempt {
    /// A run that starts now, on its `last` try or not.
    pub(crate) const fn started(last: bool) -> Self {
        if last { Self::Last } else { Self::Counted }
    }
}

/// Whether what runs on its own may start on its model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModelHold {
    /// It may: nothing is known against it.
    #[default]
    Off,
    /// Its provider turns Hatchling away: what nobody asked for waits.
    On,
    /// As [`Self::On`], but one that waits may start, to find out whether
    /// it still does.
    OneTry,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hours of a day, written out: a wrong constant fails here.
    const HOUR: i64 = 3600;

    /// Which start of a run is its last try, and when: it starts at 0, and is
    /// turned away as it starts each time, until so long after. It starts
    /// again then, or as soon as `lifted` says a call of another's was
    /// answered.
    fn last_start(wait: i64, lifted: impl Fn(i64) -> Option<i64>) -> Option<(u32, i64)> {
        let (mut now, mut put_back) = (0, None::<PutBack>);
        for start in 1..10_000 {
            if put_back.is_some_and(|put_back| put_back.is_spent(now)) {
                return Some((start, now));
            }
            let until = now + wait;
            put_back = Some(put_back.map_or_else(
                || PutBack::first(until, now),
                |put_back| put_back.again(until, now),
            ));
            now = lifted(now).map_or(until, |at| at.min(until));
        }
        None
    }

    /// Turned away for a day each time, the fourth start is the last, and so
    /// it is for an hour each time. For minutes each time it goes on until an
    /// hour after the first.
    #[test]
    fn the_last_try_is_the_fourth_and_an_hour_after_the_first() {
        assert_eq!(last_start(24 * HOUR, |_| None), Some((4, 72 * HOUR)));
        assert_eq!(last_start(HOUR, |_| None), Some((4, 3 * HOUR)));
        assert_eq!(last_start(20 * 60, |_| None), Some((4, HOUR)));
        assert_eq!(last_start(20 * 60 - 1, |_| None), Some((5, 4 * 1199)));
        assert_eq!(last_start(61, |_| None), Some((61, 60 * 61)), "not at 3599");
        assert_eq!(last_start(130, |_| None), Some((29, 28 * 130)));
        assert_eq!(last_start(300, |_| None), Some((13, HOUR)));
    }

    /// Turned away again before the time it was given, it's put back and
    /// doesn't count, however often. The time passed, it counts again: a
    /// small call that's answered every ten minutes doesn't keep one that's
    /// too large going for ever.
    #[test]
    fn only_one_after_the_time_of_the_last_counts() {
        let kept = PutBack::first(9 * HOUR, 0)
            .again(9 * HOUR, 60)
            .again(9 * HOUR, HOUR)
            .again(9 * HOUR, 9 * HOUR - 1);
        assert!(!kept.is_spent(9 * HOUR), "each before its time");
        assert_eq!(kept.times(), 4);
        let often = last_start(24 * HOUR, |now| Some(now + 600));
        assert_eq!(often, Some((3 * 144 + 1, 72 * HOUR)));
    }

    /// Three that count, and their time not over yet: a start before that
    /// isn't the last.
    #[test]
    fn a_start_before_the_time_is_not_the_last() {
        let three = PutBack::first(HOUR, 0)
            .again(2 * HOUR, HOUR)
            .again(9 * HOUR, 2 * HOUR);
        assert!(!three.is_spent(3 * HOUR));
        assert!(!three.is_spent(9 * HOUR - 1));
        assert!(three.is_spent(9 * HOUR));
        assert_eq!(three.times(), 3);
    }

    /// A shorter time given at a start before the one of the last is the one
    /// that counts from then on, as after a limit was raised; a longer one
    /// isn't (#1444).
    #[test]
    fn a_shorter_time_given_before_the_time_takes_its_place() {
        let raised = PutBack::first(24 * HOUR, 0).again(2 * HOUR, HOUR);
        assert_eq!(
            raised.again(4 * HOUR, 2 * HOUR),
            PutBack {
                counted: 2,
                all: 3,
                until: 4 * HOUR,
                first: 0,
            }
        );
        let longer = PutBack::first(2 * HOUR, 0).again(9 * HOUR, HOUR);
        assert!(!longer.again(9 * HOUR, 2 * HOUR).is_spent(9 * HOUR - 1));
        assert_eq!(longer.until, 2 * HOUR);
    }

    /// A clock that was far ahead as it was put back, and is set right after,
    /// doesn't leave it waiting for that clock's time: it has its last try
    /// (#1444).
    #[test]
    fn a_clock_that_was_far_ahead_does_not_keep_the_last_try_away() {
        let year = 365 * 24 * HOUR;
        let ahead = PutBack::first(HOUR, 0).again(year + HOUR, year);
        let right = ahead.again(3 * HOUR, 2 * HOUR).again(4 * HOUR, 3 * HOUR);
        assert!(!right.is_spent(4 * HOUR - 1));
        assert!(right.is_spent(4 * HOUR));
        assert_eq!(right.times(), 4);
    }

    /// Told once, they aren't told again for a day, but for the ten minutes
    /// one run may take longer than another: nor for good by a clock that was
    /// ahead (#1444).
    #[test]
    fn what_was_heard_is_told_again_a_day_later() {
        let mut heard = Heard::default();
        assert!(!heard.lately(0), "never told");
        heard.told(HOUR);
        assert!(heard.lately(HOUR));
        assert!(heard.lately(25 * HOUR - 601));
        assert!(!heard.lately(25 * HOUR - 600));
        assert!(!heard.lately(HOUR - 1), "a clock set back");
    }

    /// The clock put back to before the first, it's counted anew by the
    /// clock there is.
    #[test]
    fn a_clock_put_back_begins_the_count_anew() {
        let three = PutBack::first(9 * HOUR, 8 * HOUR)
            .again(10 * HOUR, 9 * HOUR)
            .again(11 * HOUR, 10 * HOUR);
        assert_eq!(three.again(2 * HOUR, HOUR), PutBack::first(2 * HOUR, HOUR));
        assert_eq!(three.again(12 * HOUR, 8 * HOUR).times(), 4, "not before it");
    }
}
