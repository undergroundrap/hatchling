//! The cell that speaks to the owner (WO-049): the agent's answer goes in as
//! it's written, and its sound comes out as it's made.
//!
//! It's a speech cell like the one that listens ([`crate::speech_cell`]), with
//! the same program, filter and walls, and limits of its own. They're two, so
//! that what a crafted sound does to the one that hears can't change what the
//! owner is told, and an answer can't reach what was heard.
//!
//! Its sound is all it gives back, and the owner can always end that: what
//! comes after a stop is dropped here, whether or not anyone asks for more, and
//! a cell that doesn't own up to the stop in time is ended itself, the next time
//! it's asked anything. Another stop doesn't give it longer.

use std::collections::VecDeque;
use std::fs::File;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::speech_cell::{Held, next};
use crate::speech_wire::{END, SAID, SAY, SOUND, SOUNDS, STOP, TEXT, UNSAID, WHY, write};

/// The longest an answer may take to be over once it's stopped, or to go on
/// once it's whole. What the cell said and nobody took yet isn't its silence.
const PATIENCE: Duration = Duration::from_secs(10);

/// The most of answers that may wait to be taken, in bytes: hours of speech. The
/// program takes them at once, whatever it's saying, so one that lets this many
/// wait takes none.
const WAITING: usize = 1_000_000;

/// The pieces of sound that may wait here. The program waits then.
const SOUNDS_WAITING: usize = 64;

/// What comes back of an answer. Its sound is the answer, and isn't in what a
/// log would have.
#[derive(Clone, PartialEq, Eq)]
pub enum Spoken {
    /// Some of its sound: 16-bit samples, 24,000 a second.
    Sound(Vec<u8>),
    /// A sentence of it couldn't be said, and why. The rest goes on.
    Not(String),
    /// All of it has been said.
    Said,
}

impl std::fmt::Debug for Spoken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sound(sound) => write!(f, "Sound({} bytes)", sound.len()),
            Self::Not(why) => write!(f, "Not({why:?})"),
            Self::Said => write!(f, "Said"),
        }
    }
}

/// A running speaker, as the broker holds it. Dropped, it ends, as a
/// [`crate::speech_cell::ListenerCell`] does.
pub struct SpeakerCell {
    // Dropped in this order.
    line: Line,
    held: Held,
}

impl std::fmt::Debug for SpeakerCell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpeakerCell")
            .field("over", &self.line.is_over())
            .finish_non_exhaustive()
    }
}

impl SpeakerCell {
    /// The one whose input is `to` and output `from`, in the cell `held`.
    pub(crate) fn over_in(to: File, from: File, held: Held) -> Self {
        Self {
            line: Line::over(to, from, PATIENCE),
            held,
        }
    }

    /// Whether it's ready to speak, waiting up to `wait` for it to be.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log: it ended first, and says nothing.
    pub fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        if self.line.begun().is_ok() && self.held.has_ended() {
            self.line.close();
        }
        let ready = self.line.ready(wait);
        self.held(ready)
    }

    /// Says `text`, the next of an answer, however it's cut. A sentence of it
    /// is said once it's whole.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log. Unless it only wasn't ready yet, the
    /// cell is over then, and says no more ([`SpeakerCell::over`]).
    pub fn say(&mut self, text: &str) -> Result<(), String> {
        let told = self.line.say(text);
        self.held(told)
    }

    /// The answer is whole: [`Spoken::Said`] comes once all of it has been
    /// said. One that nothing was said of has an end too.
    ///
    /// # Errors
    ///
    /// As [`SpeakerCell::say`].
    pub fn end(&mut self) -> Result<(), String> {
        let told = self.line.end();
        self.held(told)
    }

    /// No more is said of this answer, or of those before it: no sound of them
    /// comes from [`SpeakerCell::next`] after this, nor their
    /// [`Spoken::Said`].
    ///
    /// # Errors
    ///
    /// As [`SpeakerCell::say`].
    pub fn stop(&mut self) -> Result<(), String> {
        let told = self.line.stop();
        self.held(told)
    }

    /// What comes next of what it was given to say, waiting up to `wait` for
    /// it. None, if nothing has.
    ///
    /// # Errors
    ///
    /// As [`SpeakerCell::say`].
    pub fn next(&mut self, wait: Duration) -> Result<Option<Spoken>, String> {
        let spoken = self.line.next(wait);
        self.held(spoken)
    }

    /// Whether some of an answer may still come.
    #[must_use]
    pub fn speaking(&self) -> bool {
        self.line.speaking()
    }

    /// Whether it says no more. It may have ended since it was last asked
    /// anything: its hour was up, or it was stopped. So may one that has had
    /// its time to come to an answer's end.
    #[must_use]
    pub fn over(&self) -> bool {
        self.line.is_done() || self.held.has_ended()
    }

    /// `outcome`, with what the cell said if this ended it.
    fn held<T>(&mut self, outcome: Result<T, String>) -> Result<T, String> {
        match outcome {
            Ok(it) => {
                self.held.lives();
                Ok(it)
            }
            Err(why) if self.line.is_over() => {
                let was_ready = self.line.was_ready();
                Err(self.held.ended(why, was_ready))
            }
            Err(why) => Err(why),
        }
    }
}

/// How an answer ended whose end the cell hasn't come to yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// It was whole.
    Whole,
    /// It was stopped: nothing more of it is taken.
    Stopped,
}

/// An end the cell was given, and when. A later one doesn't give it longer.
#[derive(Debug, Clone, Copy)]
struct End {
    how: Ending,
    at: Instant,
}

/// How the conversation stands, for the broker and for the thread that reads
/// what the cell says.
struct State {
    ready: bool,
    over: bool,
    /// Whether some of an answer was given, and not its end.
    open: bool,
    /// The ends the cell was given and hasn't come to, oldest first.
    ends: VecDeque<End>,
    /// What it said that nobody has taken yet. None of it was stopped.
    came: VecDeque<Spoken>,
    /// Why nothing more comes after that, once nothing does.
    failed: Option<String>,
    /// When it last came to an end.
    ended: Instant,
    /// When it last said something, or something it had said was taken.
    heard: Instant,
}

impl State {
    /// Whether what comes next was stopped.
    fn stopped(&self) -> bool {
        matches!(self.ends.front(), Some(end) if end.how == Ending::Stopped)
    }

    /// Takes the next piece the cell `said`.
    fn take(&mut self, said: &[u8]) -> Result<(), String> {
        // Its first is empty: nothing longer is read then.
        if !self.ready {
            self.ready = true;
            return Ok(());
        }
        let came = spoken(said)?;
        let is_end = came == Spoken::Said;
        if self.ends.is_empty() && (is_end || !self.open) {
            return Err(String::from("the speaker says what it wasn't asked to"));
        }
        if !self.stopped() {
            self.came.push_back(came);
        }
        self.heard = Instant::now();
        if is_end {
            self.ends.pop_front();
            self.ended = self.heard;
        }
        Ok(())
    }

    /// How long it still has to do what it has to, of `patience`: own up to a
    /// stop, or go on with an answer that's whole. None, if it has nothing to
    /// do.
    fn left(&self, patience: Duration) -> Option<Duration> {
        let end = self.ends.front()?;
        let since = match end.how {
            Ending::Stopped => self.ended,
            Ending::Whole => self.heard,
        };
        Some(patience.saturating_sub(end.at.max(since).elapsed()))
    }

    /// Whether it has had its time. What it said and nobody has taken is no
    /// silence of its own.
    fn late(&self, patience: Duration) -> bool {
        self.came.is_empty() && self.left(patience) == Some(Duration::ZERO)
    }

    /// Whether nothing more comes of it: all that came before was taken.
    fn is_silent(&self) -> bool {
        self.failed.is_some() && self.came.is_empty()
    }
}

/// What the broker and its two threads share.
struct Shared {
    state: Mutex<State>,
    /// Something in `state` changed.
    changed: Condvar,
    /// The bytes of answers the cell hasn't taken.
    waiting: AtomicUsize,
    /// How long the cell may take to do what it has to.
    patience: Duration,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes what comes `from` the cell, until it ends or nobody listens. What
    /// was stopped is dropped as it comes, so the cell can always come to its
    /// end, whether or not the broker asks for more. One that goes on past its
    /// time isn't listened to any longer.
    fn hear(&self, mut from: File) {
        let mut most = 0;
        loop {
            let piece = next(&mut from, most, "speaker");
            let mut state = self
                .changed
                .wait_while(self.state(), |state| {
                    !state.over && !state.stopped() && state.came.len() >= SOUNDS_WAITING
                })
                .unwrap_or_else(PoisonError::into_inner);
            if state.over {
                return;
            }
            let taken = piece.and_then(|piece| state.take(&piece));
            let taken = match taken {
                Ok(()) if state.late(self.patience) => Err(self.silent()),
                taken => taken,
            };
            let failed = taken.is_err();
            state.failed = taken.err();
            drop(state);
            self.changed.notify_all();
            if failed {
                return;
            }
            most = SOUNDS + 1;
        }
    }

    fn silent(&self) -> String {
        format!(
            "the speaker hasn't come to an answer's end in {} s",
            self.patience.as_secs()
        )
    }

    /// Gives the cell each piece that's `given`, `to` its input.
    fn tell(&self, mut to: File, given: Receiver<Vec<u8>>) {
        for piece in given {
            if write(&mut to, &piece).is_err() {
                return;
            }
            self.waiting.fetch_sub(piece.len(), Ordering::Relaxed);
        }
    }
}

/// Answers and their sound, over the cell's input and output.
struct Line {
    to: Sender<Vec<u8>>,
    shared: Arc<Shared>,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.close();
    }
}

impl Line {
    /// Over `to` and `from`, each with a thread of its own: either can be
    /// waited on for good, and the broker isn't to be. They end when the cell
    /// does, or once this is dropped.
    fn over(to: File, from: File, patience: Duration) -> Self {
        let now = Instant::now();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                ready: false,
                over: false,
                open: false,
                ends: VecDeque::new(),
                came: VecDeque::new(),
                failed: None,
                ended: now,
                heard: now,
            }),
            changed: Condvar::new(),
            waiting: AtomicUsize::new(0),
            patience,
        });
        let (give, given) = mpsc::channel();
        let teller = Arc::clone(&shared);
        std::thread::spawn(move || teller.tell(to, given));
        let hearer = Arc::clone(&shared);
        std::thread::spawn(move || hearer.hear(from));
        Self { to: give, shared }
    }

    /// It says no more, and nobody listens.
    fn close(&self) {
        self.shared.state().over = true;
        self.shared.changed.notify_all();
    }

    /// As [`SpeakerCell::ready`].
    fn ready(&self, wait: Duration) -> Result<bool, String> {
        let (state, _) = self
            .shared
            .changed
            .wait_timeout_while(self.shared.state(), wait, |state| {
                !state.ready && !state.over && state.failed.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        // Its output can end a moment before it does.
        if state.ready && !state.over && !state.is_silent() {
            return Ok(true);
        }
        failed(state).map(|()| false)
    }

    /// As [`SpeakerCell::say`].
    fn say(&self, text: &str) -> Result<(), String> {
        self.begun()?;
        for some in pieces(text, TEXT - 1) {
            // Before the cell has it: its sound may be here at once.
            self.shared.state().open = true;
            self.give(SAY, some)?;
        }
        Ok(())
    }

    /// As [`SpeakerCell::end`].
    fn end(&self) -> Result<(), String> {
        self.begun()?;
        let mut state = self.shared.state();
        state.open = false;
        state.ends.push_back(End {
            how: Ending::Whole,
            at: Instant::now(),
        });
        drop(state);
        self.give(END, "")
    }

    /// As [`SpeakerCell::stop`].
    fn stop(&self) -> Result<(), String> {
        let stop = End {
            how: Ending::Stopped,
            at: Instant::now(),
        };
        let mut state = self.shared.state();
        // What came of them before, of one that was said to its end too.
        state.came.clear();
        self.shared.changed.notify_all();
        if !state.open && state.ends.is_empty() {
            return Ok(());
        }
        for end in &mut state.ends {
            if end.how == Ending::Whole {
                *end = stop;
            }
        }
        state.ends.push_back(stop);
        state.open = false;
        drop(state);
        self.give(STOP, "")
    }

    /// Whether it was ever ready: it may have been given an answer since.
    fn was_ready(&self) -> bool {
        self.shared.state().ready
    }

    /// Refuses one that isn't ready yet.
    fn begun(&self) -> Result<(), String> {
        let state = self.shared.state();
        if state.ready || state.over {
            Ok(())
        } else {
            Err(String::from("the speaker isn't ready yet"))
        }
    }

    /// Gives the cell a piece that starts with `start` and has `text` after it,
    /// without waiting for it to be taken.
    fn give(&self, start: u8, text: &str) -> Result<(), String> {
        let piece = [&[start], text.as_bytes()].concat();
        let length = piece.len();
        let given = if self.is_over() {
            Err(gone())
        } else if self.shared.state().late(self.shared.patience) {
            Err(self.shared.silent())
        } else if self.shared.waiting.fetch_add(length, Ordering::Relaxed) + length > WAITING {
            Err(String::from("the speaker takes no more"))
        } else {
            self.to.send(piece).map_err(|_| gone())
        };
        if given.is_err() {
            self.close();
        }
        given
    }

    /// As [`SpeakerCell::next`].
    fn next(&self, wait: Duration) -> Result<Option<Spoken>, String> {
        self.begun()?;
        let began = Instant::now();
        let mut state = self.shared.state();
        loop {
            if state.over {
                return Err(gone());
            }
            if let Some(came) = state.came.pop_front() {
                state.heard = Instant::now();
                drop(state);
                self.shared.changed.notify_all();
                return Ok(Some(came));
            }
            if state.failed.is_some() {
                return failed(state).map(|()| None);
            }
            if state.late(self.shared.patience) {
                state.over = true;
                return Err(self.shared.silent());
            }
            let left = wait.saturating_sub(began.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            let left = state
                .left(self.shared.patience)
                .map_or(left, |its| its.min(left));
            (state, _) = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Whether some of an answer may still come.
    fn speaking(&self) -> bool {
        let state = self.shared.state();
        let more = state.open || state.ends.iter().any(|end| end.how == Ending::Whole);
        !state.over && (more || !state.came.is_empty())
    }

    fn is_over(&self) -> bool {
        self.shared.state().over
    }

    /// Whether it's over, or has had its time and is to be ended.
    fn is_done(&self) -> bool {
        let state = self.shared.state();
        state.over || state.is_silent() || state.late(self.shared.patience)
    }
}

/// Why nothing more comes, if nothing does: it's over then.
fn failed(mut state: MutexGuard<'_, State>) -> Result<(), String> {
    let why = if state.over {
        Some(gone())
    } else {
        state.failed.take()
    };
    state.over = why.is_some();
    why.map_or(Ok(()), Err)
}

fn gone() -> String {
    String::from("the speaker has ended")
}

/// `text` in pieces of `most` bytes at most, each of whole characters.
fn pieces(text: &str, most: usize) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let end = (0..=most.min(rest.len()))
            .rev()
            .find(|&end| rest.is_char_boundary(end))?;
        let (some, after) = rest.split_at(end);
        rest = after;
        (!some.is_empty()).then_some(some)
    })
}

/// What the cell `said` of an answer.
fn spoken(said: &[u8]) -> Result<Spoken, String> {
    match said.split_first() {
        Some((&SOUND, sound)) if !sound.is_empty() && sound.len() % 2 == 0 => {
            Ok(Spoken::Sound(sound.to_vec()))
        }
        Some((&UNSAID, why)) if why.len() <= WHY => std::str::from_utf8(why)
            .map_err(|_| String::from("why the speaker said nothing isn't text"))
            .map(|why| Spoken::Not(hatchling_memory::recall_index::one_line(why))),
        Some((&SAID, [])) => Ok(Spoken::Said),
        _ => Err(String::from("what the speaker said is of no kind known")),
    }
}

#[cfg(test)]
#[path = "speaker_cell_tests.rs"]
mod tests;
