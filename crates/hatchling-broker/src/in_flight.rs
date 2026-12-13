//! A chat run in flight, and what it left when Hatchling stopped (WO-044,
//! #1191).
//!
//! The chat writes a [`Note`] as it starts a run: the owner's message, and
//! when it was sent. The session adds each Room command to it before the
//! command is started ([`starting`]), and its record once the Room answers
//! ([`noted`]), each checked against the vault first. When the run ends
//! with the broker still up, the note is cleared: what the run did is in
//! its record, kept with its answer or carried to the next run.
//!
//! A note the broker finds at start is of a run that never finished. It's
//! made [`Interrupted`]: the owner is shown their message and that it
//! wasn't answered, and the next run in the conversation is given the
//! run's record, each command still running marked lost. Nothing is run
//! again by itself.
//!
//! The note is sealed in the conversation store, under the vault's key. No
//! session op reaches it.

use std::collections::HashMap;

use hatchling_core::run_record::{Effect, JobState, MAX_TEXT_BYTES, RunRecord, WITHHELD};
use serde::{Deserialize, Serialize};

use crate::conversation_store::ConversationStore;
use crate::run_record::{Asked, Journal};

/// Why a command still running when Hatchling stopped is lost.
pub const STOPPED: &str = "Hatchling stopped while it ran";

/// The most bytes of the owner's message a note keeps.
pub const MAX_SAID_BYTES: usize = 48 * 1024;

/// A chat run in flight: what's kept of it until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// The run's token (`run-…`).
    pub run: String,
    /// The owner's message it answers, cut to [`MAX_SAID_BYTES`].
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
}

/// What a run that never finished left, once Hatchling is back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interrupted {
    /// The owner's message it was answering.
    pub said: String,
    /// When that was sent.
    pub sent_at: i64,
    /// When Hatchling came back.
    pub back_at: i64,
    /// The run's record, each command still running marked lost.
    pub record: RunRecord,
    /// How many commands were lost with it.
    pub lost: u32,
}

impl Note {
    /// The note of the run `run`, answering `said`, sent at `sent_at`.
    #[must_use]
    pub fn new(run: &str, said: &str, sent_at: i64) -> Self {
        let mut said = said.to_owned();
        cut(&mut said, MAX_SAID_BYTES);
        Self {
            run: run.to_owned(),
            said,
            sent_at,
            record: RunRecord::new(run),
            starting: None,
        }
    }

    /// What it says once Hatchling is back at `back_at`: a command still
    /// running, or not yet answered for, is lost, and one being started
    /// may have been.
    #[must_use]
    pub fn interrupted(self, back_at: i64) -> Interrupted {
        let mut record = self.record;
        if let Some(command) = self.starting {
            record.note(
                back_at,
                Effect::RoomJob {
                    job: String::new(),
                    command,
                    state: JobState::Unknown,
                },
            );
        }
        let lost = record.lose_running(STOPPED);
        Interrupted {
            said: self.said,
            sent_at: self.sent_at,
            back_at,
            record,
            lost,
        }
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

/// The most answers a [`Noting`] remembers before it forgets them all.
const MAX_KNOWN: usize = 256;

/// A chat run's session, keeping its note: each Room command before it's
/// started, and what the run did once it changes, each string checked
/// against the vault first, and each checked once.
pub struct Noting<'k> {
    store: ConversationStore<'k>,
    run: String,
    /// The record last noted.
    noted: RunRecord,
    /// Whether a command being started is noted, not yet answered for.
    starting: bool,
    /// What the vault said of each string checked: one asked about again
    /// isn't checked again.
    known: HashMap<String, bool>,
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
            known: HashMap::new(),
        }
    }

    /// What `holds` says of `text`, or what it said before.
    fn holds(&mut self, text: &str, holds: &mut impl FnMut(&str) -> Option<bool>) -> Option<bool> {
        if let Some(known) = self.known.get(text) {
            return Some(*known);
        }
        let answer = holds(text);
        if let Some(answer) = answer {
            if self.known.len() >= MAX_KNOWN {
                self.known.clear();
            }
            self.known.insert(text.to_owned(), answer);
        }
        answer
    }

    /// Notes that the run is starting the command `asked` is, if it's one:
    /// its words withheld when `holds` says they hold a secret, or can't
    /// say. Called before the command is started, so one that ran always
    /// has a note.
    pub fn starting(&mut self, asked: &Asked, mut holds: impl FnMut(&str) -> Option<bool>) {
        let Asked::Run { command, words } = asked else {
            return;
        };
        let mut kept = if self.holds(&words.join(" "), &mut holds) == Some(false) {
            command.clone()
        } else {
            WITHHELD.to_owned()
        };
        cut(&mut kept, MAX_TEXT_BYTES);
        self.starting = true;
        if let Err(error) = self
            .store
            .update_in_flight(&self.run, |note| note.starting = Some(kept))
        {
            tracing::warn!(%error, "a command being started can't be noted");
        }
    }

    /// Notes what `journal` holds now, checked with `holds`, if it changed
    /// or a command being started has been answered for: it's in the
    /// record by its name, if the Room started it.
    pub fn noted(&mut self, journal: &Journal, mut holds: impl FnMut(&str) -> Option<bool>) {
        let so_far = journal.so_far();
        if so_far.record == self.noted && !self.starting {
            return;
        }
        self.noted = so_far.record.clone();
        let record = crate::run_record::checked(so_far, |text| self.holds(text, &mut holds));
        self.starting = false;
        if let Err(error) = self.store.update_in_flight(&self.run, |note| {
            note.record = record;
            note.starting = None;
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

    /// A note keeps the owner's message cut to its bound, at a character.
    #[test]
    fn a_note_keeps_the_message_cut() {
        let note = Note::new("run-1", &"é".repeat(MAX_SAID_BYTES), 5);
        assert_eq!(note.said, "é".repeat(MAX_SAID_BYTES / 2));
        assert_eq!((note.run.as_str(), note.sent_at), ("run-1", 5));
        assert_eq!(note.record, RunRecord::new("run-1"));
        assert_eq!(note.starting, None);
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
    }

    /// What the run did is noted once it changes, or once a command being
    /// started is answered for, and each string is checked once.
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
        let again = hatchling_core::SessionResponse::Room(hatchling_core::RoomResult::Running {
            job: String::from("j1-2"),
            ran_ms: 1,
        });
        journal.note(asked_run(&["make"]), None, &again, 8);
        noting.noted(&journal, holds);
        assert_eq!(states(&store.in_flight().unwrap().unwrap().record).len(), 2);
        assert!(
            checks.get() < checked * 2,
            "{checked} then {}: each string checked once",
            checks.get()
        );
    }

    /// A run that started nothing in the Room lost nothing.
    #[test]
    fn a_run_that_ran_nothing_lost_nothing() {
        let interrupted = Note::new("run-1", "hi", 5).interrupted(9);
        assert_eq!(interrupted.lost, 0);
        assert!(interrupted.record.entries.is_empty());
    }
}
