//! The cell that speaks to the owner (WO-049): the agent's answer goes in as
//! it's written, and its sound comes out as it's made.
//!
//! It's a speech cell like the one that listens ([`crate::speech_cell`]), with
//! the same program, filter and walls, and limits of its own. They're two, so
//! that what a crafted sound does to the one that hears can't change what the
//! owner is told, and an answer can't reach what was heard.
//!
//! Its sound is all it gives back, and the owner can always end that: what
//! comes after a stop is dropped here, and a cell that doesn't own up to the
//! stop in time is ended itself.

use std::collections::VecDeque;
use std::fs::File;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use crate::speech_cell::{Held, next};
use crate::speech_wire::{END, SAID, SAY, SOUND, SOUNDS, STOP, TEXT, UNSAID, WHY, write};

/// The longest an answer may take to be over once it's stopped, or to go on
/// once it's whole.
const PATIENCE: Duration = Duration::from_secs(10);

/// The pieces of an answer that may wait to be taken. The program takes them at
/// once, whatever it's saying.
const PIECES: usize = 1024;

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
            .field("ready", &self.line.ready)
            .field("over", &self.line.over)
            .finish_non_exhaustive()
    }
}

impl SpeakerCell {
    /// The one whose input is `to` and output `from`, in the cell `held`.
    pub(crate) fn over_in(to: File, from: File, held: Held) -> Self {
        Self {
            line: Line::over(to, from),
            held,
        }
    }

    /// Whether it's ready to speak, waiting up to `wait` for it to be.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log: it ended first, and says nothing.
    pub fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        if self.line.ready && self.held.has_ended() {
            self.line.over = true;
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
        let spoken = self.line.next(wait, PATIENCE);
        self.held(spoken)
    }

    /// Whether some of an answer may still come.
    #[must_use]
    pub fn speaking(&self) -> bool {
        !self.line.over && (self.line.open || self.line.ends.contains(&Ending::Whole))
    }

    /// Whether it says no more. It may have ended since it was last asked
    /// anything: its hour was up, or it was stopped.
    #[must_use]
    pub fn over(&self) -> bool {
        self.line.over || self.held.has_ended()
    }

    /// `outcome`, with what the cell said if this ended it.
    fn held<T>(&mut self, outcome: Result<T, String>) -> Result<T, String> {
        match outcome {
            Ok(it) => {
                self.held.lives();
                Ok(it)
            }
            Err(why) if self.line.over => Err(self.held.ended(why)),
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

/// Answers and their sound, over the cell's input and output.
struct Line {
    to: SyncSender<Vec<u8>>,
    from: Receiver<Result<Vec<u8>, String>>,
    ready: bool,
    over: bool,
    /// Whether some of an answer was given, and not its end.
    open: bool,
    /// The ends the cell was given and hasn't come to, oldest first.
    ends: VecDeque<Ending>,
    /// When it last did what it should, or was last given an end.
    since: Instant,
}

impl Line {
    /// Over `to` and `from`, each with a thread of its own: either can be
    /// waited on for good, and the broker isn't to be. They end when the cell
    /// does, or once this is dropped.
    fn over(mut to: File, mut from: File) -> Self {
        let (give, given) = mpsc::sync_channel::<Vec<u8>>(PIECES);
        std::thread::spawn(move || {
            for piece in given {
                if write(&mut to, &piece).is_err() {
                    return;
                }
            }
        });
        let (came, comes) = mpsc::sync_channel(SOUNDS_WAITING);
        std::thread::spawn(move || {
            let mut most = 0;
            loop {
                let piece = next(&mut from, most, "speaker");
                let over = piece.is_err();
                if came.send(piece).is_err() || over {
                    return;
                }
                most = SOUNDS + 1;
            }
        });
        Self {
            to: give,
            from: comes,
            ready: false,
            over: false,
            open: false,
            ends: VecDeque::new(),
            since: Instant::now(),
        }
    }

    /// As [`SpeakerCell::ready`].
    fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        if self.ready && !self.over {
            return Ok(true);
        }
        self.ready = self.piece(wait)?.is_some();
        Ok(self.ready)
    }

    /// As [`SpeakerCell::say`].
    fn say(&mut self, text: &str) -> Result<(), String> {
        for some in pieces(text, TEXT - 1) {
            self.give(SAY, some)?;
            self.open = true;
        }
        Ok(())
    }

    /// As [`SpeakerCell::end`].
    fn end(&mut self) -> Result<(), String> {
        self.give(END, "")?;
        self.ending(Ending::Whole);
        Ok(())
    }

    /// As [`SpeakerCell::stop`].
    fn stop(&mut self) -> Result<(), String> {
        if !self.open && self.ends.is_empty() {
            return Ok(());
        }
        self.give(STOP, "")?;
        self.ends.iter_mut().for_each(|end| *end = Ending::Stopped);
        self.ending(Ending::Stopped);
        Ok(())
    }

    fn ending(&mut self, how: Ending) {
        self.ends.push_back(how);
        self.open = false;
        self.since = Instant::now();
    }

    /// Refuses one that isn't ready yet.
    fn begun(&self) -> Result<(), String> {
        if self.ready || self.over {
            Ok(())
        } else {
            Err(String::from("the speaker isn't ready yet"))
        }
    }

    /// Gives the cell a piece that starts with `start` and has `text` after it,
    /// without waiting for it to be taken.
    fn give(&mut self, start: u8, text: &str) -> Result<(), String> {
        self.begun()?;
        let given = if self.over {
            Err(gone())
        } else {
            self.to
                .try_send([&[start], text.as_bytes()].concat())
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => String::from("the speaker takes no more"),
                    mpsc::TrySendError::Disconnected(_) => gone(),
                })
        };
        self.over = given.is_err();
        given
    }

    /// As [`SpeakerCell::next`], with `patience` for a cell that's to come to
    /// an end.
    fn next(&mut self, wait: Duration, patience: Duration) -> Result<Option<Spoken>, String> {
        self.begun()?;
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let came = self.piece(left)?.map(|said| spoken(&said)).transpose();
            let came = came.and_then(|came| self.meant(came, patience));
            self.over = came.is_err();
            let came = came?;
            if came.is_some() || Instant::now() >= until {
                return Ok(came);
            }
        }
    }

    /// `came`, unless it's of an answer that was stopped.
    fn meant(
        &mut self,
        came: Option<Spoken>,
        patience: Duration,
    ) -> Result<Option<Spoken>, String> {
        let end = self.ends.front().copied();
        match (came, end) {
            (Some(Spoken::Said), Some(end)) => {
                self.ends.pop_front();
                self.since = Instant::now();
                Ok((end == Ending::Whole).then_some(Spoken::Said))
            }
            (Some(came), Some(Ending::Whole)) => {
                self.since = Instant::now();
                Ok(Some(came))
            }
            (Some(came), None) if self.open && came != Spoken::Said => Ok(Some(came)),
            (Some(_), None) => Err(String::from("the speaker says what it wasn't asked to")),
            (_, Some(_)) if self.since.elapsed() > patience => Err(format!(
                "the speaker hasn't come to an answer's end in {} s",
                patience.as_secs()
            )),
            (_, _) => Ok(None),
        }
    }

    /// The next piece that comes, waiting up to `wait` for it. None, if none
    /// has.
    fn piece(&mut self, wait: Duration) -> Result<Option<Vec<u8>>, String> {
        let piece = if self.over {
            Err(gone())
        } else {
            match self.from.recv_timeout(wait) {
                Ok(piece) => piece.map(Some),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(gone()),
            }
        };
        self.over = piece.is_err();
        piece
    }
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
