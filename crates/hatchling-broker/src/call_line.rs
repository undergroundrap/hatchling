//! One call, carried (WO-049): the page's sound in, and what the page is told
//! out, with a cell that listens and one that speaks in between.
//!
//! The page sends sound all through a call, about ten times a second, and each
//! piece is also when the call moves on ([`Line::sound`]). So a call needs no
//! thread of its own but the listener's, which waits while words are made out.
//!
//! What's said goes nowhere but to the listener's cell, and its words to
//! whoever holds the line: none of it is in a log, or written down here.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hatchling_core::ui::{CallOver, CallState, CallUpdate, HeardWords};

use crate::call::{Call, Do};
use crate::speaker_cell::{SpeakerCell, Spoken};
use crate::speech_cell::{Heard, ListenerCell};

/// How long the cells may take to be ready, both loading their models.
const READY_WITHIN: Duration = Duration::from_secs(120);

/// How often the listener's thread looks whether the call is over, while its
/// cell isn't ready.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// How long nobody says anything before the call is over.
const SILENCE: Duration = Duration::from_secs(600);

/// How long a call may be: its cells end after an hour. From the first of these
/// it's over as soon as nobody is in the middle of anything, and at the second
/// whatever is going on.
const LONG: Duration = Duration::from_secs(3_300);
const LONGEST: Duration = Duration::from_secs(3_480);

/// The most of one piece of sound the page is sent, in bytes: whole samples.
const PIECE: usize = 32_768;

/// The most pieces of speech taken from the speaker at a time. It speaks far
/// faster than it's played, and the page has the connection to itself but for
/// this.
const AT_A_TIME: usize = 8;

/// What turns recordings into words: a listening cell, or a test's.
pub trait Listens: Send {
    /// Whether it's ready, waiting up to `wait` for it to be.
    ///
    /// # Errors
    ///
    /// Why it never will be.
    fn ready(&mut self, wait: Duration) -> Result<bool, String>;

    /// What's heard in `sound`. None, once the call is `over`.
    ///
    /// # Errors
    ///
    /// Why it hears no more.
    fn hear(&mut self, sound: &[u8], over: &AtomicBool) -> Result<Option<Heard>, String>;
}

impl Listens for ListenerCell {
    fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        Self::ready(self, wait)
    }

    fn hear(&mut self, sound: &[u8], over: &AtomicBool) -> Result<Option<Heard>, String> {
        self.hear_until(sound, over)
    }
}

/// What reads answers out: a speaking cell, or a test's.
pub trait Speaks {
    /// As [`Listens::ready`].
    ///
    /// # Errors
    ///
    /// Why it never will be.
    fn ready(&mut self, wait: Duration) -> Result<bool, String>;

    /// Says the whole of `answer`.
    ///
    /// # Errors
    ///
    /// Why it says no more.
    fn say(&mut self, answer: &str) -> Result<(), String>;

    /// No more is said of what it was given.
    ///
    /// # Errors
    ///
    /// Why it says no more.
    fn stop(&mut self) -> Result<(), String>;

    /// What has come of what it was given to say, if anything has.
    ///
    /// # Errors
    ///
    /// Why it says no more.
    fn next(&mut self) -> Result<Option<Spoken>, String>;
}

impl Speaks for SpeakerCell {
    fn ready(&mut self, wait: Duration) -> Result<bool, String> {
        Self::ready(self, wait)
    }

    fn say(&mut self, answer: &str) -> Result<(), String> {
        Self::say(self, answer)?;
        self.end()
    }

    fn stop(&mut self) -> Result<(), String> {
        Self::stop(self)
    }

    fn next(&mut self) -> Result<Option<Spoken>, String> {
        Self::next(self, Duration::ZERO)
    }
}

/// A message that came in the call's chat and isn't the owner's.
#[derive(Clone, PartialEq, Eq)]
pub enum Came {
    /// An answer of the agent's, to be read out.
    Answer(String),
    /// A notice of Hatchling's: shown, and not read out. The run may have
    /// ended without an answer.
    Notice,
}

impl std::fmt::Debug for Came {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Answer(text) => write!(f, "Answer({} bytes)", text.len()),
            Self::Notice => write!(f, "Notice"),
        }
    }
}

/// What the listener's thread tells the call.
enum Told {
    /// Its cell is ready.
    Ready,
    /// What was heard in the next recording.
    Heard(Heard),
    /// It hears no more, and why.
    Over(String),
}

/// The listener's thread. Dropped, it has ended, and its cell with it, whatever
/// it was in the middle of.
struct Listening {
    /// Recordings for it. It's the call that bounds how many wait.
    recordings: Option<Sender<Vec<u8>>>,
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listening {
    /// Gives it a recording. Nothing, if it has ended.
    fn give(&self, recording: Vec<u8>) -> Option<()> {
        self.recordings.as_ref()?.send(recording).ok()
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        self.recordings = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A call that's on. Dropped, its cells have ended.
pub struct Line<S> {
    call: Call,
    speaker: S,
    listening: Listening,
    told: Receiver<Told>,
    /// Answers that came before the cells were ready.
    early: Vec<String>,
    began: Instant,
    /// When somebody last said something, or the agent was last at work.
    said: Instant,
    /// Whether the listener and the speaker are ready.
    ready: (bool, bool),
    /// When they have to be.
    ready_by: Instant,
    /// Whether a message was sent that nothing has come of yet.
    working: bool,
    /// What the page was last told the call is doing.
    state: Option<CallState>,
    /// The place of the next sound the page is sent.
    seq: u32,
}

impl<S> std::fmt::Debug for Line<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Line")
            .field("ready", &self.ready)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl<S: Speaks> Line<S> {
    /// A call over `listener` and `speaker`, neither of which need be ready.
    ///
    /// # Errors
    ///
    /// A sentence for the broker's log: no thread could be started for it.
    pub fn new(listener: impl Listens + 'static, speaker: S, now: Instant) -> Result<Self, String> {
        let (recordings, given) = channel();
        let (tells, told) = channel();
        let over = Arc::new(AtomicBool::new(false));
        let is_over = Arc::clone(&over);
        let thread = std::thread::Builder::new()
            .name(String::from("call-listener"))
            .spawn(move || listen(listener, &given, &tells, &is_over))
            .map_err(|error| format!("a call's thread couldn't be started: {error}"))?;
        Ok(Self {
            call: Call::default(),
            speaker,
            listening: Listening {
                recordings: Some(recordings),
                over,
                thread: Some(thread),
            },
            told,
            early: Vec::new(),
            began: now,
            said: now,
            ready: (false, false),
            ready_by: now.checked_add(READY_WITHIN).unwrap_or(now),
            working: false,
            state: None,
            seq: 0,
        })
    }

    /// Whether the call is over: nothing more comes of it.
    #[must_use]
    pub const fn over(&self) -> bool {
        matches!(self.state, Some(CallState::Over { .. }))
    }

    /// The microphone's next `sound`, with what `came` in the chat since the
    /// last: moves the call on, and gives back what the page is told. Each
    /// whole turn of the owner's goes to `send`, which says whether the chat
    /// took it.
    pub fn sound(
        &mut self,
        sound: &[u8],
        came: Vec<Came>,
        now: Instant,
        send: &mut dyn FnMut(&str) -> bool,
    ) -> Vec<CallUpdate> {
        let mut updates = Vec::new();
        if self.over() {
            return updates;
        }
        if let Err(why) = self.moved(sound, came, now, send, &mut updates) {
            self.end(why, &mut updates);
            return updates;
        }
        let state = if !(self.ready.0 && self.ready.1) {
            CallState::GettingReady
        } else if self.call.speaking() {
            CallState::Speaking
        } else if self.working {
            CallState::Working
        } else {
            CallState::Listening
        };
        match self.ends_by_itself(state, now) {
            Some(why) => self.end(why, &mut updates),
            None => self.tell(state, &mut updates),
        }
        updates
    }

    /// Why the call is over though nobody ended it, if it is: in `state`, at
    /// `now`.
    fn ends_by_itself(&mut self, state: CallState, now: Instant) -> Option<CallOver> {
        let is_idle = state == CallState::Listening && self.call.is_quiet();
        if !is_idle {
            self.said = now;
        }
        let long = now.saturating_duration_since(self.began);
        if long >= LONGEST || (is_idle && long >= LONG) {
            return Some(CallOver::TooLong);
        }
        let silent = now.saturating_duration_since(self.said) >= SILENCE;
        silent.then_some(CallOver::LongSilence)
    }

    /// Reads no more of any answer out.
    pub fn hush(&mut self, now: Instant) -> Vec<CallUpdate> {
        let mut updates = Vec::new();
        if self.over() {
            return updates;
        }
        self.early.clear();
        let to_do = self.call.stop(now);
        if let Err(why) = self.carry_out(to_do, &mut |_| false, &mut updates) {
            self.end(why, &mut updates);
        }
        updates
    }

    /// Ends the call, for `why`.
    pub fn end_for(&mut self, why: CallOver) -> Vec<CallUpdate> {
        let mut updates = Vec::new();
        if !self.over() {
            self.end(why, &mut updates);
        }
        updates
    }

    fn end(&mut self, why: CallOver, updates: &mut Vec<CallUpdate>) {
        self.tell(CallState::Over { why }, updates);
    }

    /// Tells the page what the call is doing, if that's news.
    fn tell(&mut self, state: CallState, updates: &mut Vec<CallUpdate>) {
        if self.state != Some(state) {
            self.state = Some(state);
            updates.push(CallUpdate::State { now: state });
        }
    }

    /// [`Line::sound`], which ends the call for the error.
    fn moved(
        &mut self,
        sound: &[u8],
        came: Vec<Came>,
        now: Instant,
        send: &mut dyn FnMut(&str) -> bool,
        updates: &mut Vec<CallUpdate>,
    ) -> Result<(), CallOver> {
        loop {
            let to_do = match self.told.try_recv() {
                Ok(Told::Ready) => {
                    self.ready.0 = true;
                    continue;
                }
                Ok(Told::Heard(Heard::Words(words))) => self.call.words(&words, now),
                Ok(Told::Heard(Heard::Not(_))) => {
                    // Why is in the cell's own words, which could be the owner's.
                    tracing::warn!("a part of what was said in a call couldn't be heard");
                    self.call.missed(now)
                }
                Ok(Told::Over(why)) => {
                    tracing::warn!(%why, "a call's listener stopped");
                    return Err(CallOver::ListenerStopped);
                }
                Err(TryRecvError::Disconnected) => return Err(CallOver::ListenerStopped),
                Err(TryRecvError::Empty) => break,
            };
            self.carry_out(to_do, send, updates)?;
        }
        if !self.ready.1 {
            self.ready.1 = self
                .speaker
                .ready(Duration::ZERO)
                .map_err(|why| stopped(&why))?;
        }
        for came in came {
            self.working = false;
            if let Came::Answer(answer) = came {
                self.early.push(answer);
            }
        }
        if !(self.ready.0 && self.ready.1) {
            if now < self.ready_by {
                // What's said meanwhile waits for the listener, so the owner
                // needn't.
                let to_do = self.call.heard(sound, now);
                return self.carry_out(to_do, send, updates);
            }
            if self.ready.0 {
                return Err(stopped("it wasn't ready in time"));
            }
            tracing::warn!("a call's listener wasn't ready in time");
            return Err(CallOver::ListenerStopped);
        }
        for answer in std::mem::take(&mut self.early) {
            let to_do = self.call.answer(answer, now);
            self.carry_out(to_do, send, updates)?;
        }
        for _ in 0..AT_A_TIME {
            let to_do = match self.speaker.next().map_err(|why| stopped(&why))? {
                Some(Spoken::Sound(sound)) => self.call.sound(sound, now),
                Some(Spoken::Said) => self.call.said(now),
                Some(Spoken::Not(_)) => {
                    // As above: these could be the agent's.
                    tracing::warn!("a sentence of an answer couldn't be read out");
                    continue;
                }
                None => break,
            };
            self.carry_out(to_do, send, updates)?;
        }
        let to_do = self.call.heard(sound, now);
        self.carry_out(to_do, send, updates)
    }

    /// Does what's `to_do`, in order.
    fn carry_out(
        &mut self,
        to_do: Vec<Do>,
        send: &mut dyn FnMut(&str) -> bool,
        updates: &mut Vec<CallUpdate>,
    ) -> Result<(), CallOver> {
        for one in to_do {
            match one {
                Do::Hear(part) => self.listening.give(part).ok_or(CallOver::ListenerStopped)?,
                Do::Send(words) => {
                    let became = if send(&words) {
                        self.working = true;
                        HeardWords::Sent
                    } else {
                        HeardWords::NotTaken
                    };
                    updates.push(CallUpdate::Heard { words, became });
                }
                Do::Show(words) => updates.push(CallUpdate::Heard {
                    words,
                    became: HeardWords::SpokenOver,
                }),
                Do::Say(answer) => self.speaker.say(&answer).map_err(|why| stopped(&why))?,
                Do::Play(sound) => {
                    for piece in sound.chunks(PIECE) {
                        updates.push(CallUpdate::Speech {
                            seq: self.seq,
                            data: base64(piece),
                        });
                        self.seq = self.seq.saturating_add(1);
                    }
                }
                Do::Stop => {
                    updates.push(CallUpdate::Hush);
                    self.speaker.stop().map_err(|why| stopped(&why))?;
                }
                Do::End => return Err(CallOver::TooFarBehind),
                Do::HangUp => return Err(CallOver::Ended),
            }
        }
        Ok(())
    }
}

/// The speaker says no more, for `why`: logged, and the call is over.
fn stopped(why: &str) -> CallOver {
    tracing::warn!(%why, "a call's speaker stopped");
    CallOver::SpeakerStopped
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The listener's thread: `listener` is made ready, then hears each recording
/// it's `given` and `tells` what was in it, until the call is `over`.
fn listen(
    mut listener: impl Listens,
    given: &Receiver<Vec<u8>>,
    tells: &Sender<Told>,
    over: &AtomicBool,
) {
    while !over.load(Ordering::Relaxed) {
        match listener.ready(LOOK_EVERY) {
            Ok(true) => break,
            Ok(false) => {}
            Err(why) => {
                let _ = tells.send(Told::Over(why));
                return;
            }
        }
    }
    // Nobody is told, once it's over.
    let _ = tells.send(Told::Ready);
    while let Ok(recording) = given.recv() {
        let told = match listener.hear(&recording, over) {
            Ok(Some(heard)) => Told::Heard(heard),
            Ok(None) => return,
            Err(why) => Told::Over(why),
        };
        let is_last = matches!(told, Told::Over(_));
        if tells.send(told).is_err() || is_last {
            return;
        }
    }
}

#[cfg(test)]
#[path = "call_line_tests.rs"]
mod tests;
