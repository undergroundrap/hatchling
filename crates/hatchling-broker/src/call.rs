//! What happens in a call (WO-049), whatever it's carried by: what's said is
//! turned into words and sent as a message, and answers are read out.
//!
//! Nothing is carried out here. Each thing that comes in gives back what's to
//! be done about it, in order, so a call can be gone through without a
//! microphone, a cell or a page.
//!
//! What's said is a message as a whole or not at all: words the app spoke over,
//! or that some are missing from, are shown to the owner as not sent. And nothing is read out while the owner
//! is in the middle of a turn.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::call_ear::{Ear, Turn};

/// The speaker's sound, in bytes a second: 16-bit samples, 24,000 a second.
const SPOKEN: u64 = 48_000;

/// How much sound may wait to be turned into words, in bytes: a minute and a
/// half. With more, the listener isn't keeping up. As much as a page that was
/// held up sends at once may, which is a minute.
const WAITING: usize = 90 * crate::speech_wire::SECOND;

/// The most one message holds, in bytes: what the chat takes. Someone who goes on
/// is heard in the next.
const WORDS: usize = hatchling_channel::MAX_INGRESS_TEXT_BYTES;

/// Who a message said in a call is from, as the local hub has it: the owner, by
/// what a speech program made of what it heard. The broker writes it, for no
/// other message.
pub const SENDER: &str = "call";

/// What ends the call when it's all that was said. It's no message then.
const GOODBYES: [&str; 4] = ["end the call", "end this call", "end call", "hang up"];

/// What's to be done.
#[derive(Clone, PartialEq, Eq)]
pub enum Do {
    /// Turn this sound into words, and tell them to [`Call::words`].
    Hear(Vec<u8>),
    /// Send this as the owner's message.
    Send(String),
    /// Show that this was heard, and wasn't sent: the app spoke over it, or the
    /// rest of it couldn't be made out.
    Show(String),
    /// Say this, all of it, and tell what comes of it to [`Call::sound`] and
    /// [`Call::said`].
    Say(String),
    /// Play this.
    Play(Vec<u8>),
    /// Stop saying, and playing, what's being said.
    Stop,
    /// End the call: the listener isn't keeping up.
    End,
    /// End the call: the owner said so.
    HangUp,
}

impl std::fmt::Debug for Do {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What's said in a call isn't in what a log would have.
        match self {
            Self::Hear(sound) => write!(f, "Hear({} bytes)", sound.len()),
            Self::Send(words) => write!(f, "Send({} bytes)", words.len()),
            Self::Show(words) => write!(f, "Show({} bytes)", words.len()),
            Self::Say(text) => write!(f, "Say({} bytes)", text.len()),
            Self::Play(sound) => write!(f, "Play({} bytes)", sound.len()),
            Self::Stop => write!(f, "Stop"),
            Self::End => write!(f, "End"),
            Self::HangUp => write!(f, "HangUp"),
        }
    }
}

/// What the owner is saying, or said and isn't all words yet.
#[derive(Default)]
struct Said {
    words: String,
    /// How much of it is still being turned into words.
    waiting: usize,
    over: bool,
    /// Whether some of it wasn't heard: the app spoke before it was over, or it
    /// couldn't be turned into words.
    lost: bool,
}

impl Said {
    const fn is_done(&self) -> bool {
        self.over && self.waiting == 0
    }

    /// Adds the next `words`, or as many more messages of it as they need: what's
    /// left over is the next.
    fn add(&mut self, words: &str) -> Option<Self> {
        let words = words.trim();
        if !self.words.is_empty() && self.words.len() + words.len() >= WORDS {
            let rest = Self {
                words: String::from(words),
                ..*self
            };
            self.waiting = 0;
            self.over = true;
            return Some(rest);
        }
        if !self.words.is_empty() && !words.is_empty() {
            self.words.push(' ');
        }
        self.words.push_str(words);
        None
    }

    /// Whether it's the owner ending the call, in so many words.
    fn is_goodbye(&self) -> bool {
        let letters = self.words.split(|c: char| !c.is_alphabetic());
        let words: Vec<&str> = letters.filter(|word| !word.is_empty()).collect();
        let said = words.join(" ");
        GOODBYES.iter().any(|one| said.eq_ignore_ascii_case(one))
    }
}

/// An answer being read out.
struct Reading {
    /// When what there is of its sound is over.
    until: Instant,
    /// Whether that's all of it.
    whole: bool,
}

/// One call.
#[derive(Default)]
pub struct Call {
    ear: Ear,
    said: VecDeque<Said>,
    answers: VecDeque<String>,
    reading: Option<Reading>,
    /// How long each sound is that's being turned into words, in bytes.
    waiting: VecDeque<usize>,
}

impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Call")
            .field("speaking", &self.speaking())
            .finish_non_exhaustive()
    }
}

impl Call {
    /// Whether an answer is being read out.
    #[must_use]
    pub const fn speaking(&self) -> bool {
        self.reading.is_some()
    }

    /// The microphone's next `sound` came at `now`.
    pub fn heard(&mut self, sound: &[u8], now: Instant) -> Vec<Do> {
        let mut to_do = Vec::new();
        for turn in self.ear.hear(sound, now) {
            match turn {
                Turn::Part(part) => {
                    self.waiting.push_back(part.len());
                    if self.waiting.iter().sum::<usize>() > WAITING {
                        return vec![Do::End];
                    }
                    if self.said.back().is_none_or(|said| said.over) {
                        self.said.push_back(Said::default());
                    }
                    if let Some(said) = self.said.back_mut() {
                        said.waiting += 1;
                    }
                    to_do.push(Do::Hear(part));
                }
                Turn::Over => self.turn_over(),
            }
        }
        to_do.extend(self.next(now));
        to_do
    }

    /// The first sound that was to be turned into words, and wasn't yet, is
    /// `words`. None, if there were none in it.
    pub fn words(&mut self, words: &str, now: Instant) -> Vec<Do> {
        self.waiting.pop_front();
        let at = self.said.iter().position(|said| said.waiting > 0);
        if let Some((at, said)) = at.and_then(|at| Some((at, self.said.get_mut(at)?))) {
            said.waiting -= 1;
            if let Some(rest) = said.add(words) {
                self.said.insert(at + 1, rest);
            }
        }
        self.next(now)
    }

    /// The first sound that was to be turned into words can't be. What's left of
    /// the turn could say the opposite without it, so it isn't sent.
    pub fn missed(&mut self, now: Instant) -> Vec<Do> {
        if let Some(said) = self.said.iter_mut().find(|said| said.waiting > 0) {
            said.lost = true;
        }
        self.words("", now)
    }

    /// There's an `answer` to read out, once nothing else is being said.
    pub fn answer(&mut self, answer: String, now: Instant) -> Vec<Do> {
        self.answers.push_back(answer);
        self.next(now)
    }

    /// Some of the answer's `sound` came at `now`.
    pub fn sound(&mut self, sound: Vec<u8>, now: Instant) -> Vec<Do> {
        let Some(reading) = &mut self.reading else {
            return Vec::new();
        };
        let bytes = u64::try_from(sound.len()).unwrap_or(u64::MAX);
        let lasts = Duration::from_micros(bytes.saturating_mul(1_000_000) / SPOKEN);
        let from = reading.until.max(now);
        reading.until = from.checked_add(lasts).unwrap_or(from);
        self.ear.speaks(reading.until);
        self.cut_into();
        let mut to_do = vec![Do::Play(sound)];
        to_do.extend(self.next(now));
        to_do
    }

    /// All of the answer's sound has come.
    pub fn said(&mut self, now: Instant) -> Vec<Do> {
        if let Some(reading) = &mut self.reading {
            reading.whole = true;
        }
        self.next(now)
    }

    /// The owner wants no more of what's being said, nor of what waits to be.
    pub fn stop(&mut self, now: Instant) -> Vec<Do> {
        self.answers.clear();
        if self.reading.take().is_none() {
            return Vec::new();
        }
        self.ear.hushed(now);
        self.cut_into();
        let mut to_do = vec![Do::Stop];
        to_do.extend(self.next(now));
        to_do
    }

    /// Whether nothing is being said, by anyone, or waits to be.
    #[must_use]
    pub fn is_quiet(&self) -> bool {
        self.said.is_empty() && !self.ear.in_turn() && self.reading.is_none()
    }

    /// When there may be something to do though nothing comes in.
    #[must_use]
    pub fn due(&self) -> Option<Instant> {
        let reading = self.reading.as_ref()?;
        reading.whole.then_some(reading.until)
    }

    /// What there is to do at `now`.
    pub fn next(&mut self, now: Instant) -> Vec<Do> {
        let mut to_do = Vec::new();
        while self.said.front().is_some_and(Said::is_done) {
            match self.said.pop_front() {
                Some(said) if said.lost => to_do.push(Do::Show(said.words)),
                Some(said) if said.words.is_empty() => {}
                Some(said) if said.is_goodbye() => to_do.push(Do::HangUp),
                Some(said) => to_do.push(Do::Send(said.words)),
                None => break,
            }
        }
        if self.due().is_some_and(|due| due <= now) {
            self.reading = None;
        }
        let answer = self.is_quiet().then(|| self.answers.pop_front()).flatten();
        if let Some(answer) = answer {
            self.reading = Some(Reading {
                until: now,
                whole: false,
            });
            to_do.push(Do::Say(answer));
        }
        to_do
    }

    /// What the owner was in the middle of saying isn't heard to its end.
    fn cut_into(&mut self) {
        if let Some(said) = self.said.back_mut().filter(|said| !said.over) {
            said.over = true;
            said.lost = true;
        }
    }

    fn turn_over(&mut self) {
        if let Some(said) = self.said.back_mut() {
            said.over = true;
        }
    }
}

#[cfg(test)]
#[path = "call_tests.rs"]
mod tests;
