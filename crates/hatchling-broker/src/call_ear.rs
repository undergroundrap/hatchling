//! When the microphone counts, in a call (WO-049): what of its sound is the
//! owner's turn to speak, and what's never heard at all.
//!
//! The one rule a call rests on is here: nothing the app says can come back as
//! something the owner said. The broker knows when it speaks, as the sound is
//! its own to send, so whatever was recorded until a moment after that is
//! dropped before anything turns it into words. A browser taking its own sound
//! out of the microphone's isn't relied on. Sound that the page plays later than
//! it came is the one thing only the page knows of, so it sends silence while
//! any can still be heard.
//!
//! - **By when it was recorded, not when it came.** A page that was held up
//!   sends what it recorded all at once, later. The sound itself says how long
//!   it took to record, so what's late is known to be. Once it comes steadily
//!   again it's on time, whatever was never recorded in between: a PC that
//!   slept, or a microphone taken out.
//! - **What was begun is dropped too.** A turn the speech cut into isn't one.
//! - **A turn ends with a pause**, found by loudness alone: the part that holds
//!   keys reads nothing in the sound. People pause between sentences too, so a
//!   short one only hands over what there is, to be turned into words meanwhile.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::speech_wire::{MOST, SECOND};

/// What's looked at together: a fiftieth of a second.
const PART: usize = SECOND / 50;

/// How long after the speech nothing is heard yet: the sound has to leave the
/// owner's speakers, and the room.
const AFTER: Duration = Duration::from_millis(600);

/// How long sound has to come steadily for it to be what's recorded now.
const STEADY: Duration = Duration::from_secs(2);

/// The longest between two pieces, and the most that's come beyond the time it
/// took, that's still steady.
const APART: Duration = Duration::from_millis(500);
const AHEAD: Duration = Duration::from_millis(300);

/// How long a pause hands over what was said, in parts.
const PAUSE: usize = 30;

/// How long a pause ends a turn, in parts.
const END: usize = 80;

/// The least that's loud in what was said, in parts. Less is a click or a cough.
const LEAST: usize = 6;

/// What's kept from before a turn was loud, in bytes: a word starts softly.
const BEFORE: usize = PART * 15;

/// The least that's loud, and how many times as strong as the room it is, both
/// as the mean of the samples' squares.
const LOUD: u64 = 40_000;
const ABOVE: u64 = 8;

/// What was said to the microphone. Its sound isn't in what a log would have.
#[derive(Clone, PartialEq, Eq)]
pub enum Turn {
    /// The next of it: 16-bit samples, 16,000 a second, a minute at most.
    Part(Vec<u8>),
    /// The parts since the last of these are a turn. Those of one the app spoke
    /// over never are: this doesn't come, and [`Ear::in_turn`] is false.
    Over,
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Part(sound) => write!(f, "Part({} bytes)", sound.len()),
            Self::Over => write!(f, "Over"),
        }
    }
}

/// A stretch of sound that has come steadily.
#[derive(Clone, Copy)]
struct Steady {
    /// When its first piece came, and its last.
    since: Instant,
    last: Instant,
    /// How much had come before it.
    before: u64,
    /// When the recording began, going by the least held up of it.
    began: Instant,
}

/// The microphone of one call.
#[derive(Default)]
pub struct Ear {
    /// When the first of the sound was recorded, as well as it's known, and how
    /// much has come since.
    began: Option<Instant>,
    came: u64,
    steady: Option<Steady>,
    /// Nothing recorded before this is heard.
    deaf: Option<Instant>,
    /// What isn't a whole part yet.
    rest: Vec<u8>,
    /// The last that wasn't loud.
    before: VecDeque<u8>,
    /// How strong the room's own sound is.
    room: Option<u64>,
    /// What was said and not handed over yet, and how many parts of it were
    /// loud.
    turn: Vec<u8>,
    loud: usize,
    /// How many have gone by since the last that was.
    quiet: usize,
    /// Whether some of a turn was handed over, and not its end.
    open: bool,
}

impl std::fmt::Debug for Ear {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ear")
            .field("turn", &self.turn.len())
            .finish_non_exhaustive()
    }
}

impl Ear {
    /// The app speaks until `until`, as far as is known now. Said again as more
    /// is sent, and never sooner than was said before.
    pub fn speaks(&mut self, until: Instant) {
        self.deafen(until);
    }

    /// The speech was cut off at `now`. What was said over it isn't heard.
    pub fn hushed(&mut self, now: Instant) {
        self.deaf = None;
        self.deafen(now);
    }

    fn deafen(&mut self, until: Instant) {
        let until = until.checked_add(AFTER).unwrap_or(until);
        self.deaf = Some(self.deaf.map_or(until, |deaf| deaf.max(until)));
        self.forget();
    }

    /// Drops what was begun.
    fn forget(&mut self) {
        self.rest.clear();
        self.before.clear();
        self.turn.clear();
        self.loud = 0;
        self.open = false;
    }

    /// Whether the owner is in the middle of a turn: nothing should be said
    /// then.
    #[must_use]
    pub const fn in_turn(&self) -> bool {
        self.open || self.loud >= LEAST
    }

    /// Takes the next `sound` of the microphone, which came at `now`: the turns
    /// that are over with it.
    pub fn hear(&mut self, sound: &[u8], now: Instant) -> Vec<Turn> {
        if self.recorded(sound.len(), now) {
            self.forget();
            return Vec::new();
        }
        let mut sound = [std::mem::take(&mut self.rest).as_slice(), sound].concat();
        self.rest = sound.split_off(sound.len() - sound.len() % PART);
        let parts = sound.chunks_exact(PART);
        parts.filter_map(|part| self.part(part)).collect()
    }

    /// Whether any of the next `length` bytes, which came at `now`, was recorded
    /// while nothing is to be heard.
    fn recorded(&mut self, length: usize, now: Instant) -> bool {
        let start = self.came;
        self.came = start.saturating_add(u64::try_from(length).unwrap_or(u64::MAX));
        // All of it was recorded by now. The least any of it was held up by is
        // the nearest there is to not at all.
        let least = now.checked_sub(lasts(self.came)).unwrap_or(now);
        let began = self.began.map_or(least, |known| known.min(least));
        let began = self.steadily(least, now).unwrap_or(began);
        self.began = Some(began);
        let start = began.checked_add(lasts(start)).unwrap_or(now);
        self.deaf.is_some_and(|deaf| start < deaf)
    }

    /// When the recording began, going by the last of it alone, if that came
    /// steadily for long enough: what's held up comes all at once when it does.
    /// It began at `least` if what came `now` isn't late.
    fn steadily(&mut self, least: Instant, now: Instant) -> Option<Instant> {
        let fresh = Steady {
            since: now,
            last: now,
            before: self.came,
            began: least,
        };
        let Some(so_far) = self.steady else {
            self.steady = Some(fresh);
            return None;
        };
        let took = now.saturating_duration_since(so_far.since);
        let apart = now.saturating_duration_since(so_far.last);
        let came = lasts(self.came.saturating_sub(so_far.before));
        if apart > APART || came > took + AHEAD {
            self.steady = Some(fresh);
            return None;
        }
        let began = so_far.began.min(least);
        if took >= STEADY {
            self.steady = Some(fresh);
            return Some(began);
        }
        self.steady = Some(Steady {
            last: now,
            began,
            ..so_far
        });
        None
    }

    fn part(&mut self, part: &[u8]) -> Option<Turn> {
        let strength = strength(part);
        let room = self.room.unwrap_or(strength).min(strength);
        let is_loud = strength >= LOUD && strength / ABOVE >= room;
        // It's found at once when it gets quieter, and slowly when it doesn't. No
        // sound at all is a microphone that's muted, and says nothing of it: until
        // it's known, the room is taken to be as strong as one can be without
        // drowning what's only just loud.
        if strength > 0 {
            self.room = Some(room + room / 200 + 1);
        } else if self.room.is_none() {
            self.room = Some(LOUD / ABOVE);
        }
        self.quiet = if is_loud { 0 } else { self.quiet + 1 };
        if !is_loud && self.loud == 0 {
            self.before.extend(part);
            let over = self.before.len().saturating_sub(BEFORE);
            self.before.drain(..over);
            let ends = self.open && self.quiet >= END;
            self.open = self.open && !ends;
            return ends.then_some(Turn::Over);
        }
        self.turn.extend(self.before.drain(..));
        self.turn.extend(part);
        self.loud += usize::from(is_loud);
        let paused = self.quiet >= PAUSE;
        if !paused && self.turn.len() + PART <= MOST {
            return None;
        }
        let said = std::mem::take(&mut self.turn);
        let is_speech = std::mem::take(&mut self.loud) >= LEAST;
        self.open = self.open || is_speech;
        is_speech.then_some(Turn::Part(said))
    }
}

/// How long `bytes` of the microphone's sound take to record.
fn lasts(bytes: u64) -> Duration {
    let second = u64::try_from(SECOND).unwrap_or(u64::MAX);
    Duration::from_micros(bytes.saturating_mul(1_000_000) / second)
}

/// How strong `part` is: the mean of its samples' squares.
fn strength(part: &[u8]) -> u64 {
    let mut sum = 0_u64;
    let mut count = 0_u64;
    for sample in part.chunks_exact(2) {
        if let [low, high] = sample {
            let size = u64::from(i16::from_le_bytes([*low, *high]).unsigned_abs());
            sum += size * size;
            count += 1;
        }
    }
    sum.checked_div(count).unwrap_or(0)
}

#[cfg(test)]
#[path = "call_ear_tests.rs"]
mod tests;
