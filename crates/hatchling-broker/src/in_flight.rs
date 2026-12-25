//! A chat run in flight, and what it left when Hatchling stopped (WO-044,
//! #1191).
//!
//! The chat writes a [`Note`] as it starts a run: the owner's message, and
//! when it was sent. The run's session adds each Room command to it before
//! the command is started ([`Noting::starting`]), the owner's further
//! messages the run is given ([`Noting::given`]), and what the run did
//! once that changes ([`Noting::noted`]), each string checked against the
//! vault first. A note that can't be written is logged, and the run goes
//! on. The note is cleared once the run's exchange is kept, and as the
//! run ends with the broker still up, unless the spawner's end cut it off:
//! the broker ends then too (#1239). A note whose run's exchange was kept
//! is of a run that was answered, and the start drops it.
//!
//! A note the broker finds at start is of a run that never finished. It's
//! made [`Interrupted`]: the owner is shown their message and that it
//! wasn't answered, and the next run in the conversation is given the
//! run's record, each command still running marked lost. Its conversation
//! is taken to have read from outside, since nobody can tell whether it
//! did (WO-057). Nothing is run again by itself. A run whose conversation
//! the owner left before it stopped ([`Note::moved`]) is shown, and given
//! to no run. Stopped again before the next exchange is kept, the messages
//! of the one before are held beside it, and shown before it (#1270).
//!
//! The note is sealed in the conversation store, under the vault's key. No
//! session op reaches it.
//!
//! The owner's messages waiting their turn are kept beside it, as
//! [`Waited`] (#1193): when Hatchling is back they're shown as not
//! answered, and nothing is run again by itself. A message is let go from
//! there only once its run's note has it, so a stop between the two shows
//! it twice, never not at all; one whose note couldn't be kept isn't let
//! go. Likewise at start, what waited is held before it's let go, so a
//! stop between the two shows it twice at the next start.

use hatchling_core::run_record::{Effect, JobState, MAX_TEXT_BYTES, RunRecord, WITHHELD};
use hatchling_core::{ActivityEvent, SubagentEvent};
use hatchling_scheduler::Timestamp;
use serde::{Deserialize, Serialize};

use crate::conversation_store::ConversationStore;
use crate::run_record::{Asked, Journal};

/// Why a command still running when Hatchling stopped is lost.
pub const STOPPED: &str = "Hatchling stopped while it ran";

/// The most bytes the owner's words in a note take, as the note is
/// written.
///
/// Its message and the further messages it was given count together. With
/// a record's bytes, a note and what it becomes always fit the store.
pub const MAX_SAID_BYTES: usize = 48 * 1024;

/// What one of the owner's messages that was cut to fit ends with, so it
/// says so where it's shown (#1272).
pub const CUT_SHORT: &str = " [cut short here: the rest couldn't be kept]";

/// A chat run in flight: what's kept of it until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// The run's token (`run-…`).
    pub run: String,
    /// The owner's message it answers, within [`MAX_SAID_BYTES`].
    pub said: String,
    /// When it was sent, in seconds since the Unix epoch.
    pub sent_at: i64,
    /// What the run did outside itself so far, checked against the vault.
    #[serde(default)]
    pub record: RunRecord,
    /// A command it asked the Room to start, before the Room answered:
    /// checked, and cut as a record's command is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<String>,
    /// The owner's further messages it was given as it went, within what
    /// [`MAX_SAID_BYTES`] leaves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given: Vec<String>,
    /// How many more it was given, past what's kept (#1193).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ungiven: u32,
    /// Whether the owner started a new conversation while it ran: what it
    /// did isn't the new one's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    /// Whether only its session has noted it, not yet the chat: nobody can
    /// tell which conversation its message was sent in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unplaced: bool,
}

/// What a run that never finished left, once Hatchling is back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interrupted {
    /// The owner's message it was answering: empty if it couldn't be kept.
    pub said: String,
    /// The owner's further messages it was given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given: Vec<String>,
    /// How many more it was given, past what's kept (#1193).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ungiven: u32,
    /// When the message was sent.
    pub sent_at: i64,
    /// When Hatchling came back.
    pub back_at: i64,
    /// The run's record, each command still running marked lost.
    pub record: RunRecord,
    /// How many commands were lost with it.
    pub lost: u32,
    /// Whether the owner had left its conversation, or may have: given to
    /// no run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
}

impl Note {
    /// The note of the run `run`, answering `said`, sent at `sent_at`.
    #[must_use]
    pub fn new(run: &str, said: &str, sent_at: i64) -> Self {
        let mut said = said.to_owned();
        cut_written(&mut said, MAX_SAID_BYTES);
        Self {
            run: run.to_owned(),
            said,
            sent_at,
            record: RunRecord::new(run),
            starting: None,
            given: Vec::new(),
            ungiven: 0,
            moved: false,
            unplaced: false,
        }
    }

    /// The note of the run `run`, made by its session before the chat's.
    #[must_use]
    pub fn unplaced(run: &str) -> Self {
        Self {
            unplaced: true,
            ..Self::new(run, "", 0)
        }
    }

    /// Whether the run may have been given more of the owner's words than
    /// this says: its message isn't noted yet, one was cut to fit, or some
    /// are only counted.
    #[must_use]
    pub fn may_say_more(&self) -> bool {
        self.unplaced
            || self.ungiven > 0
            || std::iter::once(&self.said)
                .chain(&self.given)
                .any(|said| said.ends_with(CUT_SHORT))
    }

    /// Keeps `messages`, the owner's further messages the run was given,
    /// within what [`MAX_SAID_BYTES`] leaves: one past it is cut, and
    /// those after it are counted.
    pub fn give(&mut self, messages: &[String]) {
        let mut left = MAX_SAID_BYTES.saturating_sub(
            std::iter::once(&self.said)
                .chain(&self.given)
                .map(|text| written(text))
                .fold(0_usize, usize::saturating_add),
        );
        let mut kept_all = 0_usize;
        for message in messages {
            let mut kept = message.clone();
            cut_written(&mut kept, left);
            if kept.is_empty() && !message.is_empty() {
                break;
            }
            left = left.saturating_sub(written(&kept));
            self.given.push(kept);
            kept_all = kept_all.saturating_add(1);
        }
        let past = u32::try_from(messages.len().saturating_sub(kept_all)).unwrap_or(u32::MAX);
        self.ungiven = self.ungiven.saturating_add(past);
    }

    /// What it says once Hatchling is back at `back_at`: a command still
    /// running, or not yet answered for, is lost, and one being started
    /// may have been, counted even when the record has no room for it.
    #[must_use]
    pub fn interrupted(self, back_at: i64) -> Interrupted {
        let mut record = self.record;
        let mut unrecorded = 0_u32;
        if let Some(command) = self.starting {
            let before = record.entries.len();
            record.note(
                back_at,
                Effect::RoomJob {
                    job: String::new(),
                    command,
                    state: JobState::Unknown,
                },
            );
            if record.entries.len() == before {
                unrecorded = 1;
            }
        }
        let lost = record.lose_running(STOPPED).saturating_add(unrecorded);
        Interrupted {
            said: self.said,
            given: self.given,
            ungiven: self.ungiven,
            sent_at: self.sent_at,
            back_at,
            record,
            lost,
            moved: self.moved || self.unplaced,
        }
    }
}

impl Interrupted {
    /// How the owner's Activity keeps it (WO-044): its run, when Hatchling
    /// came back, and how many commands were lost. Never what they were,
    /// nor the owner's words.
    #[must_use]
    pub fn activity(&self) -> ActivityEvent {
        ActivityEvent {
            event_id: format!("{}:interrupted", self.record.run),
            ts: Timestamp::from_second(self.back_at)
                .unwrap_or_else(|_| Timestamp::now())
                .to_string(),
            run_id: self.record.run.clone(),
            kind: SubagentEvent::RunInterrupted { lost: self.lost },
        }
    }

    /// The owner's messages it left unanswered, kept as [`Waited::of`]
    /// keeps them, one that couldn't be kept counted (#1270).
    #[must_use]
    pub fn unanswered(&self) -> Waited {
        let unsaid = u32::from(self.said.is_empty());
        let messages: Vec<String> = std::iter::once(&self.said)
            .filter(|said| !said.is_empty())
            .chain(&self.given)
            .cloned()
            .collect();
        let mut left = Waited::of(&messages);
        left.unkept = left
            .unkept
            .saturating_add(self.ungiven)
            .saturating_add(unsaid);
        left
    }
}

/// The owner's messages that waited their turn, kept while they wait and
/// held once Hatchling is back (#1193).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waited {
    /// The messages kept, the oldest first, within [`MAX_SAID_BYTES`].
    pub said: Vec<String>,
    /// How many more waited, past what's kept.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unkept: u32,
}

impl Waited {
    /// `messages`, kept within [`MAX_SAID_BYTES`]: one past it is cut, and
    /// those after it are counted.
    #[must_use]
    pub fn of(messages: &[String]) -> Self {
        let mut left = MAX_SAID_BYTES;
        let mut said = Vec::new();
        for message in messages {
            let mut kept = message.clone();
            cut_written(&mut kept, left);
            if kept.len() < message.len() && kept.is_empty() {
                break;
            }
            left = left.saturating_sub(written(&kept));
            said.push(kept);
        }
        let unkept = u32::try_from(messages.len().saturating_sub(said.len())).unwrap_or(u32::MAX);
        Self { said, unkept }
    }

    /// `self`, then `later`, kept as [`Waited::of`] keeps them.
    #[must_use]
    pub fn then(self, later: Self) -> Self {
        let unkept = self.unkept.saturating_add(later.unkept);
        let mut both = Self::of(&[self.said, later.said].concat());
        both.unkept = both.unkept.saturating_add(unkept);
        both
    }

    /// How many waited, kept or not.
    #[must_use]
    pub fn count(&self) -> u64 {
        u64::try_from(self.said.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::from(self.unkept))
    }
}

#[cfg(test)]
mod unanswered_tests {
    use super::{Note, Waited};

    /// What a run never finished answering: its message, then those it was
    /// given, any not kept counted (#1270).
    #[test]
    fn what_a_run_left_unanswered_is_its_messages_in_order() {
        let mut note = Note::new("run-1", "first", 5);
        note.give(&[String::from("then")]);
        let left = note.clone().interrupted(9).unanswered();
        let both = vec![String::from("first"), String::from("then")];
        assert_eq!(
            left,
            Waited {
                said: both,
                unkept: 0
            }
        );
        note.said = String::new();
        note.ungiven = 2;
        let unsaid = note.interrupted(9).unanswered();
        let then = vec![String::from("then")];
        assert_eq!(
            unsaid,
            Waited {
                said: then,
                unkept: 3
            }
        );
    }
}

#[cfg(test)]
mod waited_tests {
    use super::{CUT_SHORT, MAX_SAID_BYTES, Waited, written};

    /// What waited is kept within its bound: one past it is cut, the rest
    /// counted; held twice, both are, the later after.
    #[test]
    fn what_waited_is_kept_within_its_bound() {
        let half = "x".repeat(MAX_SAID_BYTES / 2);
        let three = [half.clone(), half.clone(), String::from("last")];
        let waited = Waited::of(&three);
        assert_eq!(waited.said.len(), 2);
        assert_eq!(waited.said.first(), Some(&half));
        assert!(
            waited
                .said
                .get(1)
                .is_some_and(|cut| cut.len() < half.len() && !cut.is_empty())
        );
        assert!(waited.said.iter().map(|said| written(said)).sum::<usize>() <= MAX_SAID_BYTES);
        assert_eq!((waited.unkept, waited.count()), (1, 3));
        let small = Waited::of(&[String::from("a"), String::new()]);
        assert_eq!(
            (small.said.len(), small.unkept),
            (2, 0),
            "an empty message is kept"
        );
        let both = Waited::of(&[String::from("a")]).then(Waited::of(&[String::from("b")]));
        assert_eq!(both.said, ["a", "b"]);
        let over = waited.then(Waited::of(&[String::from("b")]));
        assert_eq!((over.said.len(), over.unkept), (2, 2));
        assert_eq!(Waited::of(&[]).count(), 0);
    }

    /// A message cut to fit says so at its end, once, however often it's
    /// kept again; one kept whole doesn't, and one with no room to say so
    /// is counted instead (#1272).
    #[test]
    fn a_message_cut_short_says_so() {
        let ends = |waited: &Waited| -> Vec<bool> {
            let cut = |said: &String| said.ends_with(CUT_SHORT);
            waited.said.iter().map(cut).collect()
        };
        let long = "x".repeat(40 * 1024);
        let held = Waited::of(std::slice::from_ref(&long));
        assert_eq!(held.said, [long.as_str()], "kept whole");
        // Held beside another at the next start, there's less room for it.
        let first = Waited::of(&["y".repeat(20 * 1024)]);
        let again = first.then(held);
        assert_eq!(ends(&again), [false, true]);
        assert!(again.said.iter().map(|said| written(said)).sum::<usize>() <= MAX_SAID_BYTES);
        let twice = Waited::of(&[String::from("before")]).then(again);
        assert_eq!(ends(&twice), [false, false, true]);
        let last = twice.said.last().unwrap();
        assert_eq!(last.matches(CUT_SHORT).count(), 1);
        assert!(last.starts_with("xxx"));
        // Room for a few characters, and not for saying it was cut.
        let filled = MAX_SAID_BYTES - 2 - CUT_SHORT.len();
        let full = Waited::of(&["z".repeat(filled), long]);
        assert_eq!((ends(&full), full.unkept), (vec![false], 1));
    }

    /// Further messages past the note's bound are counted, and said once
    /// Hatchling is back (#1193): an empty one is kept.
    #[test]
    fn further_messages_past_the_bound_are_counted() {
        use super::Note;
        let half = "x".repeat(MAX_SAID_BYTES / 2);
        let mut note = Note::new("run-x", "go", 1);
        note.give(&[String::new(), half.clone(), half.clone(), half]);
        assert_eq!((note.given.len(), note.ungiven), (3, 1));
        note.give(&[String::from("more")]);
        assert_eq!(note.ungiven, 2);
        let interrupted = note.interrupted(5);
        assert_eq!(interrupted.ungiven, 2);
        let told = crate::conversation_store::not_answered(&interrupted);
        assert!(
            told.ends_with(" 2 more messages it was given couldn't be kept to show here."),
            "{told}"
        );
        let one = crate::conversation_store::not_answered(&super::Interrupted {
            ungiven: 1,
            ..interrupted
        });
        assert!(
            one.ends_with(" One more message it was given couldn't be kept to show here."),
            "{one}"
        );
    }

    /// A count of none is left out as it's kept, and any other kept, so
    /// what's read back is what was kept.
    #[test]
    fn what_waited_reads_back_as_it_was_kept() {
        let said = vec![String::from("a")];
        for unkept in [0, 2] {
            let waited = Waited {
                said: said.clone(),
                unkept,
            };
            let json = serde_json::to_string(&waited).unwrap();
            assert_eq!(json.contains("unkept"), unkept > 0, "{json}");
            assert_eq!(serde_json::from_str::<Waited>(&json).unwrap(), waited);
        }
    }
}

/// Whether `count` is none, for a count left out when it is.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
const fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// The bytes `text` takes as the note writes it, quotes and escapes and
/// all.
fn written(text: &str) -> usize {
    serde_json::to_string(text).map_or(usize::MAX, |json| json.len())
}

/// `text` cut, at a character's edge, to what takes at most `max` bytes as
/// the note writes it, [`CUT_SHORT`] at its end included: empty when `max`
/// has no room for any of it and that.
fn cut_written(text: &mut String, max: usize) {
    if written(text) <= max {
        return;
    }
    let room = max.saturating_sub(CUT_SHORT.len());
    // The longest prefix that fits: what fits grows with the prefix.
    let edges: Vec<usize> = text
        .char_indices()
        .map(|(at, _)| at)
        .chain(std::iter::once(text.len()))
        .collect();
    let fits =
        edges.partition_point(|&end| text.get(..end).is_some_and(|head| written(head) <= room));
    let end = fits
        .checked_sub(1)
        .and_then(|at| edges.get(at))
        .copied()
        .unwrap_or(0);
    text.truncate(end);
    if end > 0 {
        text.push_str(CUT_SHORT);
    }
}

/// `text` cut to at most `max` bytes, at a character's edge.
fn cut(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.truncate(end);
}

/// A chat run's session, keeping its note: each Room command before it's
/// started, and what the run did once it changes, checked against the
/// vault first as the run's record is.
pub struct Noting<'k> {
    store: ConversationStore<'k>,
    run: String,
    /// The record last noted.
    noted: RunRecord,
    /// Whether a command being started is noted, not yet answered for.
    starting: bool,
    /// Whether the run is kept apart (WO-082), as the note says from its
    /// first command on, before the run's record does.
    apart: bool,
}

impl std::fmt::Debug for Noting<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Noting")
            .field("run", &self.run)
            .field("starting", &self.starting)
            .finish_non_exhaustive()
    }
}

impl<'k> Noting<'k> {
    /// Keeps the note of the run `run` in `store`.
    #[must_use]
    pub fn new(store: ConversationStore<'k>, run: &str) -> Self {
        Self {
            store,
            run: run.to_owned(),
            noted: RunRecord::new(run),
            starting: false,
            apart: false,
        }
    }

    /// The same, of a run kept `apart` or not: what's left of one that is, no
    /// run that shares is told (WO-082).
    #[must_use]
    pub const fn apart(mut self, apart: bool) -> Self {
        self.apart = apart;
        self
    }

    /// Notes that the run is starting the command `asked` is, if it's one:
    /// its words withheld when `holds` says they hold a secret, or can't
    /// say. Called before the command is started, so one that ran always
    /// has a note.
    pub fn starting(&mut self, asked: &Asked, mut holds: impl FnMut(&str) -> Option<bool>) {
        let Asked::Run { command, words } = asked else {
            return;
        };
        let mut kept = if holds(&words.join(" ")) == Some(false) {
            command.clone()
        } else {
            WITHHELD.to_owned()
        };
        cut(&mut kept, MAX_TEXT_BYTES);
        self.starting = true;
        let apart = self.apart;
        if let Err(error) = self.store.update_in_flight(&self.run, |note| {
            note.starting = Some(kept);
            note.record.apart |= apart;
        }) {
            tracing::warn!(%error, "a command being started can't be noted");
        }
    }

    /// Notes `messages`, the owner's further messages the run was just
    /// given (#1191): they're shown with its message if it never finishes.
    /// Whether they were noted.
    pub fn given(&mut self, messages: &[String]) -> bool {
        messages.is_empty()
            || self
                .store
                .update_in_flight(&self.run, |note| note.give(messages))
                .inspect_err(|error| {
                    tracing::warn!(%error, "the owner's further messages can't be noted");
                })
                .is_ok()
    }

    /// Notes what `journal` holds now, checked with `holds`, if it changed
    /// or a command being started has been answered for: it's in the
    /// record by its name, if the Room started it.
    pub fn noted(&mut self, journal: &Journal, holds: impl FnMut(&str) -> Option<bool>) {
        let so_far = journal.so_far();
        if so_far.record == self.noted && !self.starting {
            return;
        }
        self.noted = so_far.record.clone();
        let record = crate::run_record::checked(so_far, holds);
        // Only what this session was starting is answered for: a subagent
        // notes what it did while its parent's command is being started.
        let answered = std::mem::take(&mut self.starting);
        if let Err(error) = self.store.update_in_flight(&self.run, |note| {
            note.record = record;
            if answered {
                note.starting = None;
            }
        }) {
            tracing::warn!(%error, "what a run did can't be noted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chat run's token.
    const RUN: &str = "run-0000000000000000000000a1";

    fn job(name: &str, state: JobState) -> Effect {
        Effect::RoomJob {
            job: name.to_owned(),
            command: format!("cmd {name}"),
            state,
        }
    }

    fn states(record: &RunRecord) -> Vec<(String, JobState)> {
        record
            .entries
            .iter()
            .filter_map(|entry| {
                if let Effect::RoomJob { job, state, .. } = &entry.effect {
                    Some((job.clone(), state.clone()))
                } else {
                    None
                }
            })
            .collect()
    }

    /// A note keeps the owner's message cut to its bound as the note
    /// writes it, escapes and all, at a character.
    #[test]
    fn a_note_keeps_the_message_cut() {
        let note = Note::new("run-1", &"é".repeat(MAX_SAID_BYTES), 5);
        let room = MAX_SAID_BYTES - 2 - CUT_SHORT.len();
        assert_eq!(note.said, "é".repeat(room / 2) + CUT_SHORT);
        for (one, written_as) in [("\"", 2), ("\u{1}", 6), ("a", 1)] {
            let said = Note::new("run-1", &one.repeat(MAX_SAID_BYTES), 5).said;
            assert_eq!(said, one.repeat(room / written_as) + CUT_SHORT, "{one:?}");
            assert!(written(&said) <= MAX_SAID_BYTES);
        }
        assert_eq!(Note::new("run-1", "short", 5).said, "short");
        assert_eq!((note.run.as_str(), note.sent_at), ("run-1", 5));
        assert_eq!(note.record, RunRecord::new("run-1"));
        assert_eq!(note.starting, None);
    }

    /// The owner's Activity is told of a run Hatchling stopped by its run,
    /// when Hatchling came back and how many commands were lost: never
    /// what they were, nor the owner's words (WO-044).
    #[test]
    fn activity_is_told_a_count_of_lost_commands() {
        let mut note = Note::new(RUN, "deploy with key sk-owner-words", 5);
        note.record.note(6, job("j1-1", JobState::Running));
        note.starting = Some(String::from("make release-secret-step"));
        let interrupted = note.interrupted(1_700_000_000);
        let event = interrupted.activity();
        assert_eq!(
            event,
            ActivityEvent {
                event_id: format!("{RUN}:interrupted"),
                ts: String::from("2023-11-14T22:13:20Z"),
                run_id: String::from(RUN),
                kind: SubagentEvent::RunInterrupted { lost: 2 },
            }
        );
        let line = serde_json::to_string(&event).unwrap();
        for words in ["sk-owner-words", "release-secret-step", "cmd j1-1"] {
            assert!(!line.contains(words), "{line}");
        }
    }

    /// Once Hatchling is back, a command still running or not answered for
    /// is lost, one that ended stays as it ended, and one being started is
    /// noted as lost too: each counted.
    #[test]
    fn an_interrupted_run_loses_what_was_still_running() {
        let mut note = Note::new("run-1", "build it", 5);
        let ended = JobState::Ended {
            exit: Some(0),
            signal: None,
            stopped: None,
        };
        note.record.note(6, job("j1-1", ended.clone()));
        note.record.note(7, job("j1-2", JobState::Running));
        note.record.note(8, job("j1-3", JobState::Unknown));
        note.starting = Some(String::from("make"));
        let interrupted = note.interrupted(50);
        let lost = JobState::Lost {
            why: STOPPED.to_owned(),
        };
        assert_eq!(
            states(&interrupted.record),
            [
                (String::from("j1-1"), ended),
                (String::from("j1-2"), lost.clone()),
                (String::from("j1-3"), lost.clone()),
                (String::new(), lost),
            ]
        );
        assert_eq!(interrupted.lost, 3);
        assert_eq!(
            (
                interrupted.said.as_str(),
                interrupted.sent_at,
                interrupted.back_at
            ),
            ("build it", 5, 50)
        );
        assert_eq!(interrupted.record.run, "run-1");
    }

    /// A store in a scratch directory, and its key.
    fn store_in(
        name: &str,
    ) -> (
        crate::Config,
        crate::api_auth::tests::Scratch,
        hatchling_vault::MasterKey,
    ) {
        let scratch = crate::api_auth::tests::scratch(&format!("in-flight-{name}"));
        let mut config = crate::api_auth::tests::owner_config(None);
        config.scheduler.conversation = scratch.0.join("conversation");
        (
            config,
            scratch,
            hatchling_vault::MasterKey::generate().unwrap(),
        )
    }

    fn asked_run(words: &[&str]) -> Asked {
        crate::run_record::asked(&hatchling_core::SessionRequest::Room(
            hatchling_core::RoomOp::Run {
                argv: words.iter().map(|word| (*word).to_owned()).collect(),
                dir: None,
                stdin: None,
                wait_secs: None,
                limit_secs: None,
            },
        ))
    }

    /// A command is noted before it starts, as the record keeps it, but
    /// withheld when the vault says it holds a secret or can't say; what
    /// isn't a command notes nothing.
    #[test]
    fn a_command_is_noted_before_it_starts() {
        let (config, _scratch, key) = store_in("starting");
        let store = || ConversationStore::of(&config, &key).unwrap();
        let mut noting = Noting::new(store(), RUN);
        noting.starting(&Asked::Other, |_| Some(false));
        assert_eq!(store().in_flight().unwrap(), None);
        let starting = |noting: &mut Noting<'_>, holds: Option<bool>| {
            noting.starting(&asked_run(&["make", "a b"]), |_| holds);
            store().in_flight().unwrap().and_then(|note| note.starting)
        };
        assert_eq!(
            starting(&mut noting, Some(false)),
            Some(String::from("make 'a b'"))
        );
        let mut noting = Noting::new(store(), RUN);
        assert_eq!(starting(&mut noting, Some(true)), Some(WITHHELD.to_owned()));
        let mut noting = Noting::new(store(), RUN);
        assert_eq!(starting(&mut noting, None), Some(WITHHELD.to_owned()));
        // Of a run kept apart (WO-082), what's left says so.
        let apart = || {
            store()
                .in_flight()
                .unwrap()
                .unwrap()
                .interrupted(9)
                .record
                .apart
        };
        assert!(!apart());
        let mut noting = Noting::new(store(), RUN).apart(true);
        assert!(starting(&mut noting, Some(false)).is_some() && apart());
    }

    /// A subagent notes what it did while its parent's command is being
    /// started: the command stays noted as being started, since nobody has
    /// answered for it.
    #[test]
    fn a_subagents_note_leaves_the_command_being_started() {
        let (config, _scratch, key) = store_in("subagent-noted");
        let store = ConversationStore::of(&config, &key).unwrap();
        let holds = |_: &str| Some(false);
        let at = config.scheduler.conversation.as_path();
        let mut own = Noting::new(ConversationStore::at(at, &key), RUN);
        let mut subagents = Noting::new(ConversationStore::at(at, &key), RUN);
        own.starting(&asked_run(&["make"]), holds);
        let mut journal = Journal::new(RUN);
        let refused =
            hatchling_core::SessionResponse::Channel(hatchling_core::ChannelResult::Denied);
        let tool = Some(hatchling_core::ToolUse::MessageSend);
        journal.note_subagents(Asked::Other, tool, &refused, 6);
        subagents.noted(&journal, holds);
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(note.starting.as_deref(), Some("make"));
        assert_eq!(
            note.record
                .entries
                .iter()
                .map(|entry| entry.subagent)
                .collect::<Vec<_>>(),
            [true]
        );
        own.noted(&journal, holds);
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(note.starting, None, "answered for");
    }

    /// What the run did is noted once it changes, or once a command being
    /// started is answered for, checked as the run's record is: unchanged,
    /// nothing is checked.
    #[test]
    fn what_a_run_did_is_noted_as_it_changes() {
        let (config, _scratch, key) = store_in("noted");
        let store = ConversationStore::of(&config, &key).unwrap();
        let mut noting = Noting::new(ConversationStore::of(&config, &key).unwrap(), RUN);
        let checks = std::cell::Cell::new(0_u32);
        let holds = |_: &str| {
            checks.set(checks.get() + 1);
            Some(false)
        };
        let mut journal = Journal::new(RUN);
        noting.noted(&journal, holds);
        assert_eq!(store.in_flight().unwrap(), None, "nothing changed");
        noting.starting(&asked_run(&["make"]), holds);
        let refused = hatchling_core::SessionResponse::Room(hatchling_core::RoomResult::Refused {
            reason: String::from("no"),
        });
        journal.note(asked_run(&["make"]), None, &refused, 6);
        noting.noted(&journal, holds);
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(note.starting, None, "answered for");
        assert!(note.record.entries.is_empty());
        let running = hatchling_core::SessionResponse::Room(hatchling_core::RoomResult::Running {
            job: String::from("j1-1"),
            ran_ms: 1,
        });
        journal.note(asked_run(&["make"]), None, &running, 7);
        noting.noted(&journal, holds);
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(
            states(&note.record),
            [(String::from("j1-1"), JobState::Running)]
        );
        let checked = checks.get();
        noting.noted(&journal, holds);
        assert_eq!(checks.get(), checked, "unchanged, nothing is checked");
        // A command whose words hold a secret is noted withheld.
        let again = hatchling_core::SessionResponse::Room(hatchling_core::RoomResult::Running {
            job: String::from("j1-2"),
            ran_ms: 1,
        });
        journal.note(asked_run(&["make", "sk-held"]), None, &again, 8);
        noting.noted(&journal, |text: &str| Some(text.contains("sk-held")));
        let note = store.in_flight().unwrap().unwrap();
        let commands: Vec<String> = note
            .record
            .entries
            .iter()
            .filter_map(|entry| {
                if let Effect::RoomJob { command, .. } = &entry.effect {
                    Some(command.clone())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(commands, [String::from("make"), WITHHELD.to_owned()]);
    }

    /// A long command is noted cut to a record's text bound, at a
    /// character's edge.
    #[test]
    fn a_long_command_is_noted_cut() {
        let (config, _scratch, key) = store_in("long");
        let store = ConversationStore::of(&config, &key).unwrap();
        let mut noting = Noting::new(ConversationStore::of(&config, &key).unwrap(), RUN);
        let long = format!("a{}", "é".repeat(MAX_TEXT_BYTES));
        noting.starting(&asked_run(&[long.as_str()]), |_| Some(false));
        let kept = store.in_flight().unwrap().unwrap().starting.unwrap();
        assert!(kept.len() <= MAX_TEXT_BYTES, "{} bytes", kept.len());
        assert!(kept.len() + 2 > MAX_TEXT_BYTES, "{} bytes", kept.len());
        assert!(kept.ends_with('é'));
    }

    /// The owner's further messages a run is given are noted with its
    /// message, and a session's noting is shown by its run.
    #[test]
    fn further_messages_given_are_noted() {
        let (config, _scratch, key) = store_in("given");
        let store = ConversationStore::of(&config, &key).unwrap();
        store
            .begin_in_flight(&Note::new(RUN, "q", 5), || false)
            .unwrap();
        let mut noting = Noting::new(ConversationStore::of(&config, &key).unwrap(), RUN);
        noting.given(&[]);
        assert!(store.in_flight().unwrap().unwrap().given.is_empty());
        noting.given(&[String::from("and this")]);
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(
            (note.said.as_str(), note.given.as_slice()),
            ("q", &[String::from("and this")][..])
        );
        let shown = format!("{noting:?}");
        assert!(shown.contains(RUN) && shown.contains("starting"), "{shown}");
    }

    /// A long message is kept whole while it's within the bound.
    #[test]
    fn a_long_message_is_kept_whole() {
        let said = "x".repeat(40 * 1024);
        assert_eq!(Note::new(RUN, &said, 5).said, said);
    }

    /// The owner's further messages are kept within what the message
    /// leaves: one past it is cut, and those after it go.
    #[test]
    fn further_messages_share_the_messages_bound() {
        let mut note = Note::new("run-1", "q", 5);
        note.give(&[String::from("a"), String::from("b")]);
        assert_eq!(note.given, ["a", "b"]);
        note.give(&["x".repeat(MAX_SAID_BYTES), String::from("c")]);
        assert_eq!(note.given.len(), 3);
        let total: usize = std::iter::once(&note.said)
            .chain(&note.given)
            .map(|text| written(text))
            .sum();
        assert_eq!(total, MAX_SAID_BYTES);
        note.give(&[String::from("d")]);
        assert_eq!(note.given.len(), 3, "nothing left for it");
        let interrupted = note.interrupted(9);
        assert_eq!(interrupted.given.len(), 3);
        assert!(!interrupted.moved);
    }

    /// A command being started is counted lost even when the record has no
    /// room left to name it.
    #[test]
    fn a_command_being_started_counts_when_the_record_is_full() {
        let mut note = Note::new("run-1", "q", 5);
        for at in 0..hatchling_core::run_record::MAX_ENTRIES {
            note.record.note(
                1,
                Effect::LibraryItem {
                    name: format!("item-{at}.md"),
                    bytes: 1,
                },
            );
        }
        note.starting = Some(String::from("make"));
        let interrupted = note.interrupted(9);
        assert_eq!(interrupted.lost, 1);
        assert!(states(&interrupted.record).is_empty());
    }

    /// A run that started nothing in the Room lost nothing.
    #[test]
    fn a_run_that_ran_nothing_lost_nothing() {
        let interrupted = Note::new("run-1", "hi", 5).interrupted(9);
        assert_eq!(interrupted.lost, 0);
        assert!(interrupted.record.entries.is_empty());
    }
}
