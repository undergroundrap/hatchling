//! The run record's journal (WO-053).
//!
//! Each effect a run has outside itself is noted by the broker as the
//! session serves it, never by the agent, and handed on when the session
//! ends, for the chat to keep with the exchange the run answered.
//!
//! The session loop notes each request's answer ([`Journal::note`]). What
//! the journal needs of the request is taken before the request is handled
//! ([`asked`]), since handling it uses it up, the way the run trail takes
//! its tool. A record is checked against the vault before it's held: a
//! string that holds a secret is kept as withheld, and one that can't be
//! checked is withheld too ([`publish`]).
//!
//! A run and its subagents keep one journal ([`Shared`]): what a subagent
//! does is in its parent's record as it happens, marked as the subagent's.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use hatchling_core::MAX_SECRET_BYTES;
use hatchling_core::messages::{
    ChannelOp, ChannelResult, RoomOp, RoomResult, SessionRequest, SessionResponse,
};
use hatchling_core::run_record::{
    Did, Effect, JobState, MAX_NAME_BYTES, MAX_TEXT_BYTES, RunRecord, Sent, Spend, Tally,
};
use hatchling_core::subagent::ToolUse;
use hatchling_core::unbuilt::Unbuilt;

use crate::run_trail::{Ending, ending_of};

/// The most records held for the chat to take.
///
/// A chat run's is taken as its exchange is kept, moments after its session
/// ends; one never taken (a run whose answer wasn't kept) is let go once
/// this many came after.
pub const MAX_HELD: usize = 16;

/// The records of sessions that ended, oldest first, until the chat takes
/// them.
static HELD: Mutex<Held> = Mutex::new(Held(VecDeque::new()));

/// Records held for the chat, oldest first, at most [`MAX_HELD`].
#[derive(Debug, Default)]
struct Held(VecDeque<(RunRecord, Unbuilt)>);

impl Held {
    /// Holds `record`, and what its run changed that the Room can't run, in
    /// place of one its run had: the oldest let go to make room.
    fn hold(&mut self, record: RunRecord, unbuilt: Unbuilt) {
        self.0.retain(|(kept, _)| kept.run != record.run);
        // One comes in at a time, so one going is room enough.
        if self.0.len() >= MAX_HELD {
            self.0.pop_front();
        }
        self.0.push_back((record, unbuilt));
    }

    /// What's held of the run `run`, taken: none if nothing is.
    fn take(&mut self, run: &str) -> Option<(RunRecord, Unbuilt)> {
        let at = self.0.iter().position(|(kept, _)| kept.run == run)?;
        self.0.remove(at)
    }
}

/// What the journal needs of a request once it's answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A message to send: where, what, and whether the owner's approval
    /// came with it.
    Send {
        /// The channel.
        channel: String,
        /// The text.
        text: String,
        /// Whether a rail approval was presented.
        approved: bool,
    },
    /// A command to run in the Room.
    Run {
        /// Its words, as the record keeps them.
        command: String,
        /// Its words as asked, for the check against the vault alone.
        words: Vec<String>,
    },
    /// Anything else: its answer says all the journal keeps.
    Other,
}

/// `argv` as one line a person can read: its words apart, each one quoted
/// where a shell would take it apart or read it as something else. The
/// record cuts a long one, perhaps inside a quote.
fn command_of(argv: &[String]) -> String {
    argv.iter()
        .map(|word| {
            let plain = !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_./=:,+@%^".contains(&byte));
            if plain {
                word.clone()
            } else {
                format!("'{}'", word.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How a Room answer says the command it names came out, with its name:
/// none for an answer that names no command.
fn job_state(result: &RoomResult) -> Option<(&str, JobState)> {
    if let RoomResult::Running { job, .. } = result {
        return Some((job, JobState::Running));
    }
    if let RoomResult::Ended {
        job,
        exit,
        signal,
        stopped,
        ..
    } = result
    {
        let state = JobState::Ended {
            exit: *exit,
            signal: *signal,
            stopped: *stopped,
        };
        return Some((job, state));
    }
    if let RoomResult::Lost { job, why } = result {
        return Some((job, JobState::Lost { why: why.clone() }));
    }
    None
}

/// What of `request` the journal will need once it's answered.
#[must_use]
pub fn asked(request: &SessionRequest) -> Asked {
    if let SessionRequest::Room(RoomOp::Run { argv, .. }) = request {
        return Asked::Run {
            command: command_of(argv),
            words: argv.clone(),
        };
    }
    if let SessionRequest::Channel(ChannelOp::Send {
        channel,
        text,
        approval,
        ..
    }) = request
    {
        Asked::Send {
            channel: channel.clone(),
            text: text.clone(),
            approved: approval.is_some(),
        }
    } else {
        Asked::Other
    }
}

/// The effects a request, `asked` of it and used as `tool`, had once
/// answered with `response`.
/// The command a Room answer to a run names, and how it came out: one the
/// Room didn't answer for may have run all the same.
fn started(result: &RoomResult) -> Option<(&str, JobState)> {
    if let RoomResult::Failed { job: Some(job), .. } = result {
        return Some((job, JobState::Unknown));
    }
    job_state(result)
}

fn effects(asked: Asked, tool: Option<ToolUse>, response: &SessionResponse) -> Vec<Effect> {
    if let (Asked::Run { command, .. }, SessionResponse::Room(result)) = (&asked, response) {
        if let Some((job, state)) = started(result) {
            return vec![Effect::RoomJob {
                job: job.to_owned(),
                command: command.clone(),
                state,
            }];
        }
    }
    if let (
        Asked::Send {
            channel,
            text,
            approved,
        },
        SessionResponse::Channel(result),
    ) = (asked, response)
    {
        match result {
            ChannelResult::Sent => {
                let mut sent = vec![Effect::MessageSent {
                    channel,
                    outcome: Sent::Sent,
                    text: Some(text),
                }];
                if approved {
                    sent.push(Effect::ApprovalUsed {
                        tool: ToolUse::MessageSend,
                    });
                }
                return sent;
            }
            ChannelResult::Redacted { .. } => {
                return vec![Effect::MessageSent {
                    channel,
                    outcome: Sent::Redacted,
                    text: None,
                }];
            }
            ChannelResult::Message { .. }
            | ChannelResult::NoMessage
            | ChannelResult::Denied
            | ChannelResult::ChannelError
            | ChannelResult::Accounts { .. }
            | ChannelResult::UnknownAccount => {}
        }
    }
    if let SessionResponse::Room(result) = response {
        if let Some(effect) = room_effect(result) {
            return vec![effect];
        }
    }
    match (tool, ending_of(response)) {
        (Some(tool), Ending::Asked) => vec![Effect::ApprovalAsked { tool }],
        (Some(tool), Ending::Refused) => vec![Effect::Refused { tool }],
        (None, _) | (Some(_), Ending::Done | Ending::Failed) => Vec::new(),
    }
}

/// The effect a Room answer says happened outside the run: a file written
/// or edited in the Room, or handed to the owner's Library.
fn room_effect(result: &RoomResult) -> Option<Effect> {
    if let RoomResult::Wrote {
        path,
        bytes,
        replaced,
    } = result
    {
        return Some(Effect::RoomWrote {
            path: path.clone(),
            bytes: *bytes,
            replaced: *replaced,
        });
    }
    if let RoomResult::Edited {
        path,
        replaced,
        bytes,
        ..
    } = result
    {
        return Some(Effect::RoomEdited {
            path: path.clone(),
            bytes: *bytes,
            replaced: *replaced,
        });
    }
    if let RoomResult::HandedOver { name, bytes } = result {
        return Some(Effect::LibraryItem {
            name: name.clone(),
            bytes: *bytes,
        });
    }
    if let RoomResult::FolderHandedOver {
        name, files, bytes, ..
    } = result
    {
        return Some(Effect::LibraryFolder {
            name: name.clone(),
            files: *files,
            bytes: *bytes,
        });
    }
    None
}

/// A string of a kept effect, longer than the record may keep: which entry's,
/// which of its strings, and as it was, for the check against the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Uncut {
    entry: usize,
    text: usize,
    was: String,
}

/// The most of a string kept for its check: what the record keeps, and
/// room past it for the longest secret there is, in any form the check
/// finds, the largest of which is hex.
const MAX_CHECKED: usize = MAX_TEXT_BYTES + 2 * MAX_SECRET_BYTES;

/// What of `effect`, to be the entry numbered `entry`, is longer than the
/// record may keep. A command's isn't here: its words are kept as asked.
fn uncut(entry: usize, effect: &Effect) -> Vec<Uncut> {
    if matches!(effect, Effect::RoomJob { .. }) {
        return Vec::new();
    }
    effect
        .texts()
        .into_iter()
        .enumerate()
        .filter(|(_, was)| was.len() > MAX_NAME_BYTES)
        .map(|(text, was)| {
            let end = (0..=was.len().min(MAX_CHECKED))
                .rev()
                .find(|end| was.is_char_boundary(*end))
                .unwrap_or(0);
            Uncut {
                entry,
                text,
                was: was.get(..end).unwrap_or_default().to_owned(),
            }
        })
        .collect()
}

/// A session's journal: the record of its run, as it's served.
#[derive(Debug)]
pub struct Journal {
    record: RunRecord,
    /// Each kept command's words as asked, by its name.
    words: BTreeMap<String, Vec<String>>,
    /// Each kept string the record may have cut, as it was.
    uncut: Vec<Uncut>,
    /// What its subagents spent, once each ends.
    subagents: Spend,
    /// What it did, counted whatever the record's bounds.
    tally: Tally,
}

/// A run's record as its session ended, with what checking it needs.
///
/// That's what the record doesn't keep: each command's words as they were
/// asked, unquoted and uncut, and each other string it cut, so a secret
/// quoting or cutting changed is found.
#[derive(Debug)]
pub struct Finished {
    /// The record.
    pub record: RunRecord,
    words: BTreeMap<String, Vec<String>>,
    uncut: Vec<Uncut>,
    /// What the run changed that the Room can't run (#1452). Never kept with
    /// the record: only the owner is told, by its languages.
    unbuilt: Unbuilt,
}

impl From<RunRecord> for Finished {
    fn from(record: RunRecord) -> Self {
        Self {
            record,
            words: BTreeMap::new(),
            uncut: Vec::new(),
            unbuilt: Unbuilt::new(),
        }
    }
}

impl Journal {
    /// A journal for the run `run`.
    #[must_use]
    pub fn new(run: &str) -> Self {
        Self {
            record: RunRecord::new(run),
            words: BTreeMap::new(),
            uncut: Vec::new(),
            subagents: Spend::default(),
            tally: Tally::default(),
        }
    }

    /// Notes what one of the run's subagents did, as [`Self::note`] does
    /// what the run did: marked as the subagent's. A subagent has no
    /// computer, so no command of its is noted or settled.
    pub fn note_subagents(
        &mut self,
        asked: Asked,
        tool: Option<ToolUse>,
        response: &SessionResponse,
        at: i64,
    ) {
        for effect in effects(asked, tool, response) {
            self.keep(effect, |record, effect| record.note_subagents(at, effect));
        }
    }

    /// Counts `effect` and has `note` keep it, with what of it was cut if
    /// the record had room for it.
    fn keep(&mut self, effect: Effect, note: impl FnOnce(&mut RunRecord, Effect)) {
        self.tally.note(&effect);
        let entry = self.record.entries.len();
        let cut = uncut(entry, &effect);
        note(&mut self.record, effect);
        if self.record.entries.len() > entry {
            self.uncut.extend(cut);
        }
    }

    /// Adds what a subagent that ended spent.
    pub const fn subagent_spent(&mut self, spend: Spend) {
        self.subagents = sum(self.subagents, spend);
    }

    /// Notes what a request, `asked` of it and used as `tool`, did once
    /// answered with `response`, at `at`.
    pub fn note(
        &mut self,
        asked: Asked,
        tool: Option<ToolUse>,
        response: &SessionResponse,
        at: i64,
    ) {
        // A command asked after, or stopped: how it came out settles what
        // was noted of it as it started.
        if let (Asked::Other, SessionResponse::Room(result)) = (&asked, response) {
            if let Some((job, state)) = job_state(result) {
                self.settle(job, state);
            }
        }
        let words =
            if let (Asked::Run { words, .. }, SessionResponse::Room(result)) = (&asked, response) {
                started(result).map(|(job, _)| (job.to_owned(), words.clone()))
            } else {
                None
            };
        if let Some((_, words)) = &words {
            self.tally.started(words);
        }
        let before = self.record.entries.len();
        for effect in effects(asked, tool, response) {
            self.keep(effect, |record, effect| record.note(at, effect));
        }
        // Kept only for a command the record keeps.
        if let Some((job, words)) = words {
            if self.record.entries.len() > before {
                self.words.insert(job, words);
            }
        }
    }

    /// Notes that the command `job` is now `state`, if it was noted.
    fn settle(&mut self, job: &str, state: JobState) {
        self.tally.settle(job, &state);
        self.record.settle(job, state);
        // Its last entries may have been let go to make room.
        let kept = self.record.entries.len();
        self.uncut.retain(|cut| cut.entry < kept);
    }

    /// What the run did, counted.
    #[must_use]
    pub fn did(&self) -> Did {
        self.tally.did()
    }

    /// The record so far, with what checking it needs: what a run in
    /// flight has done (WO-044).
    #[must_use]
    pub fn so_far(&self) -> Finished {
        Finished {
            record: self.record.clone(),
            words: self.words.clone(),
            uncut: self.uncut.clone(),
            unbuilt: self.tally.unbuilt().clone(),
        }
    }

    /// The record, with what the run spent: `spend`, its own, and its
    /// subagents'.
    #[must_use]
    pub fn finish(&self, spend: Spend) -> Finished {
        let mut finished = self.so_far();
        finished.record.spend = sum(spend, self.subagents);
        finished
    }
}

/// `one` and `other` together.
const fn sum(one: Spend, other: Spend) -> Spend {
    Spend {
        model_calls: one.model_calls.saturating_add(other.model_calls),
        input_tokens: one.input_tokens.saturating_add(other.input_tokens),
        output_tokens: one.output_tokens.saturating_add(other.output_tokens),
    }
}

/// A run's journal, as its session and its subagents' share it.
///
/// Each notes what it did as it's served, so the run's record is whole
/// while a subagent still works, and however either ends.
#[derive(Debug, Clone)]
pub struct Shared {
    run: Arc<str>,
    /// Where the conversation is kept whose note of the run in flight
    /// follows this journal, for a chat's run ([`crate::in_flight`]).
    noted_in: Option<Arc<Path>>,
    journal: Arc<Mutex<Journal>>,
}

impl Shared {
    /// The journal of the run `run`, its note kept in the conversation at
    /// `noted_in`, if it keeps one.
    #[must_use]
    pub fn new(run: &str, noted_in: Option<PathBuf>) -> Self {
        Self {
            run: Arc::from(run),
            noted_in: noted_in.map(Arc::from),
            journal: Arc::new(Mutex::new(Journal::new(run))),
        }
    }

    /// The same, of a run of a chat kept separate when `apart` (WO-082): so
    /// says its record.
    #[must_use]
    pub fn apart(self, apart: bool) -> Self {
        self.with(|journal| journal.record.apart = apart);
        self
    }

    /// The run's token.
    #[must_use]
    pub fn run(&self) -> &str {
        &self.run
    }

    /// Where the run's note is kept, if it keeps one.
    #[must_use]
    pub fn noted_in(&self) -> Option<&Path> {
        self.noted_in.as_deref()
    }

    /// What `with` gives of the journal, held meanwhile: what one session
    /// writes from it is never older than what another wrote before.
    pub fn with<T>(&self, with: impl FnOnce(&mut Journal) -> T) -> T {
        with(&mut self.journal.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// `record`, each string `holds` says holds a secret, or can't say,
/// replaced by the withheld mark. The whole record is checked once first;
/// only when that finds one, or can't say, is each string checked, so that
/// it alone is withheld. A command is checked by its words as asked, too,
/// and a string that was cut as it was before.
pub(crate) fn checked(
    finished: impl Into<Finished>,
    mut holds: impl FnMut(&str) -> Option<bool>,
) -> RunRecord {
    let Finished {
        mut record,
        words,
        uncut,
        unbuilt: _,
    } = finished.into();
    let asked: Vec<(String, String)> = words
        .into_iter()
        .map(|(job, words)| (job, words.join(" ")))
        .collect();
    let mut texts = record.texts();
    let whole = asked.iter().map(|(_, words)| words);
    for text in whole.chain(uncut.iter().map(|cut| &cut.was)) {
        texts.push('\n');
        texts.push_str(text);
    }
    if !texts.is_empty() && holds(&texts) != Some(false) {
        record.withhold(|text| holds(text) != Some(false));
        for (job, words) in &asked {
            if holds(words) != Some(false) {
                record.withhold_command(job);
            }
        }
        for cut in &uncut {
            if holds(&cut.was) != Some(false) {
                record.withhold_text(cut.entry, cut.text);
            }
        }
    }
    record
}

/// Holds `record` for the chat to take, [`checked`] with `holds` first.
pub fn publish(record: impl Into<Finished>, holds: impl FnMut(&str) -> Option<bool>) {
    let mut finished = record.into();
    let unbuilt = std::mem::take(&mut finished.unbuilt);
    let record = checked(finished, holds);
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .hold(record, unbuilt);
}

/// Leaves what a session that's over has for its run's record.
///
/// A `subagent`'s leaves its `spend`, as the rest is there already. The
/// run's own leaves the record itself, [`publish`]ed with `holds`, when its
/// answer is the chat's to keep (`reply`).
pub fn leave(
    journal: &Shared,
    subagent: bool,
    reply: bool,
    spend: Spend,
    holds: impl FnMut(&str) -> Option<bool>,
) {
    if subagent {
        journal.with(|journal| journal.subagent_spent(spend));
    } else if reply {
        publish(journal.with(|journal| journal.finish(spend)), holds);
    }
}

/// The record of the run `run`, taken: none if it wasn't held.
#[must_use]
pub fn take(run: &str) -> Option<RunRecord> {
    take_all(run).map(|(record, _)| record)
}

/// The record of the run `run`, and what the run changed that the Room can't
/// run (#1452), taken: none if they weren't held.
#[must_use]
pub fn take_all(run: &str) -> Option<(RunRecord, Unbuilt)> {
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take(run)
}

#[cfg(test)]
mod tests {
    use hatchling_core::messages::{LeftOut, MemoryOp, MemoryResult, WebResult};
    use hatchling_core::run_record::WITHHELD;

    use super::*;

    const RUN: &str = "run-0123456789abcdef01234567";

    fn send(text: &str, approval: Option<&str>) -> SessionRequest {
        SessionRequest::Channel(ChannelOp::Send {
            channel: String::from("local"),
            text: text.to_owned(),
            state_changing: false,
            approval: approval.map(str::to_owned),
            account: None,
        })
    }

    /// The effects noted for a request `asked` of, used as `tool`, answered
    /// with `response`: each at the time it was noted.
    fn noted(asked: Asked, tool: Option<ToolUse>, response: &SessionResponse) -> Vec<Effect> {
        let mut journal = Journal::new(RUN);
        journal.note(asked, tool, response, 7);
        let record = journal.finish(Spend::default()).record;
        assert!(record.entries.iter().all(|entry| entry.at == 7));
        record
            .entries
            .into_iter()
            .map(|entry| entry.effect)
            .collect()
    }

    /// As [`noted`], for `request` itself, its tool as the trail names it.
    fn noted_for(request: &SessionRequest, response: &SessionResponse) -> Vec<Effect> {
        noted(asked(request), crate::run_trail::tool_of(request), response)
    }

    fn message(outcome: Sent, text: Option<&str>) -> Effect {
        Effect::MessageSent {
            channel: String::from("local"),
            outcome,
            text: text.map(str::to_owned),
        }
    }

    #[test]
    fn a_send_is_asked_with_its_channel_text_and_approval() {
        assert_eq!(
            asked(&send("hi", Some("rail-v1-x"))),
            Asked::Send {
                channel: String::from("local"),
                text: String::from("hi"),
                approved: true,
            }
        );
        assert_eq!(
            asked(&send("hi", None)),
            Asked::Send {
                channel: String::from("local"),
                text: String::from("hi"),
                approved: false,
            }
        );
        let receive = SessionRequest::Channel(ChannelOp::Receive {
            channel: String::from("local"),
            account: None,
        });
        assert_eq!(asked(&receive), Asked::Other);
    }

    #[test]
    fn a_message_is_noted_as_it_ended() {
        let sent = SessionResponse::Channel(ChannelResult::Sent);
        assert_eq!(
            noted_for(&send("hello", None), &sent),
            [message(Sent::Sent, Some("hello"))]
        );
        assert_eq!(
            noted_for(&send("hello", Some("rail-v1-x")), &sent),
            [
                message(Sent::Sent, Some("hello")),
                Effect::ApprovalUsed {
                    tool: ToolUse::MessageSend
                },
            ]
        );
        let redacted = SessionResponse::Channel(ChannelResult::Redacted {
            category: String::from("secret"),
            event_id: String::from("e1"),
        });
        assert_eq!(
            noted_for(&send("hunter2", None), &redacted),
            [message(Sent::Redacted, None)]
        );
        assert_eq!(
            noted_for(
                &send("hello", None),
                &SessionResponse::Channel(ChannelResult::Denied)
            ),
            [Effect::Refused {
                tool: ToolUse::MessageSend
            }]
        );
        for nothing in [
            ChannelResult::ChannelError,
            ChannelResult::NoMessage,
            ChannelResult::UnknownAccount,
        ] {
            assert_eq!(
                noted_for(&send("hello", None), &SessionResponse::Channel(nothing)),
                []
            );
        }
        // A message is noted only from a send: a send's answer without the
        // send asked of it says nothing was sent.
        assert_eq!(noted(Asked::Other, Some(ToolUse::MessageSend), &sent), []);
    }

    #[test]
    fn a_rooms_writes_and_hand_overs_are_noted() {
        let cases = [
            (
                RoomResult::Wrote {
                    path: String::from("a.md"),
                    bytes: 3,
                    replaced: true,
                },
                Effect::RoomWrote {
                    path: String::from("a.md"),
                    bytes: 3,
                    replaced: true,
                },
            ),
            (
                RoomResult::Edited {
                    path: String::from("b.md"),
                    replaced: 2,
                    line: 9,
                    bytes: 5,
                },
                Effect::RoomEdited {
                    path: String::from("b.md"),
                    bytes: 5,
                    replaced: 2,
                },
            ),
            (
                RoomResult::HandedOver {
                    name: String::from("c.pdf"),
                    bytes: 8,
                },
                Effect::LibraryItem {
                    name: String::from("c.pdf"),
                    bytes: 8,
                },
            ),
            (
                RoomResult::FolderHandedOver {
                    name: String::from("d"),
                    files: 4,
                    bytes: 16,
                    left_out: LeftOut::default(),
                },
                Effect::LibraryFolder {
                    name: String::from("d"),
                    files: 4,
                    bytes: 16,
                },
            ),
        ];
        for (result, effect) in cases {
            assert_eq!(
                noted(
                    Asked::Other,
                    Some(ToolUse::Room),
                    &SessionResponse::Room(result)
                ),
                [effect]
            );
        }
        let refused = SessionResponse::Room(RoomResult::Refused {
            reason: String::from("no"),
        });
        assert_eq!(
            noted(Asked::Other, Some(ToolUse::Room), &refused),
            [Effect::Refused {
                tool: ToolUse::Room
            }]
        );
    }

    fn run(argv: &[&str]) -> SessionRequest {
        SessionRequest::Room(RoomOp::Run {
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
            dir: None,
            stdin: None,
            wait_secs: None,
            limit_secs: None,
        })
    }

    const fn room(result: RoomResult) -> SessionResponse {
        SessionResponse::Room(result)
    }

    fn ended(job: &str, exit: Option<u8>) -> RoomResult {
        let none = hatchling_core::messages::RoomText::default();
        RoomResult::Ended {
            job: job.to_owned(),
            exit,
            signal: None,
            stopped: None,
            ran_ms: 5,
            stdout: none.clone(),
            stderr: none,
        }
    }

    /// A command's words are kept as one line a person can read back: a
    /// word with a space, a quote or anything a shell reads is quoted.
    #[test]
    fn a_command_is_kept_as_its_words_quoted() {
        let asked_of = |argv: &[&str]| {
            if let Asked::Run { command, .. } = asked(&run(argv)) {
                command
            } else {
                String::from("not asked as a run")
            }
        };
        assert_eq!(
            asked_of(&["cargo", "test", "-p", "a_b"]),
            "cargo test -p a_b"
        );
        assert_eq!(
            asked_of(&["sh", "-c", "echo hi; rm x"]),
            "sh -c 'echo hi; rm x'"
        );
        assert_eq!(asked_of(&["echo", "it's", ""]), r"echo 'it'\''s' ''");
        assert_eq!(asked_of(&["a$b", "c*", "~d"]), "'a$b' 'c*' '~d'");
    }

    /// A command is noted as the Room answers its start, running or ended,
    /// and as unknown when the Room didn't answer whether it started; one
    /// the Room refused, or said it never started, isn't.
    #[test]
    fn a_command_is_noted_as_it_starts() {
        let started = noted_for(
            &run(&["make"]),
            &room(RoomResult::Running {
                job: String::from("j1-1"),
                ran_ms: 1,
            }),
        );
        assert_eq!(
            started,
            [Effect::RoomJob {
                job: String::from("j1-1"),
                command: String::from("make"),
                state: JobState::Running,
            }]
        );
        let at_once = noted_for(&run(&["true"]), &room(ended("j1-2", Some(0))));
        assert_eq!(
            at_once,
            [Effect::RoomJob {
                job: String::from("j1-2"),
                command: String::from("true"),
                state: JobState::Ended {
                    exit: Some(0),
                    signal: None,
                    stopped: None,
                },
            }]
        );
        let unanswered = room(RoomResult::Failed {
            reason: String::from("no answer"),
            job: Some(String::from("j1-3")),
        });
        assert_eq!(
            noted_for(&run(&["make"]), &unanswered),
            [Effect::RoomJob {
                job: String::from("j1-3"),
                command: String::from("make"),
                state: JobState::Unknown,
            }]
        );
        let never = room(RoomResult::Failed {
            reason: String::from("no room"),
            job: None,
        });
        assert!(noted_for(&run(&["make"]), &never).is_empty());
        let refused = room(RoomResult::Refused {
            reason: String::from("no"),
        });
        assert!(
            !noted_for(&run(&["make"]), &refused)
                .iter()
                .any(|effect| matches!(effect, Effect::RoomJob { .. }))
        );
    }

    /// Asked after, or stopped, a command settles what was noted of it as
    /// it started: in place, nothing added. One the Room didn't answer for
    /// is settled too, and a name never noted changes nothing.
    #[test]
    fn a_command_asked_after_is_settled_in_place() {
        let mut journal = Journal::new(RUN);
        let running = |job: &str| {
            room(RoomResult::Running {
                job: job.to_owned(),
                ran_ms: 1,
            })
        };
        journal.note(asked(&run(&["make"])), None, &running("j1-1"), 1);
        journal.note(asked(&run(&["sleep", "9"])), None, &running("j1-2"), 2);
        let unanswered = room(RoomResult::Failed {
            reason: String::from("no answer"),
            job: Some(String::from("j1-3")),
        });
        journal.note(asked(&run(&["true"])), None, &unanswered, 3);
        // One the Room didn't answer for, asked after: it's running.
        journal.note(Asked::Other, None, &running("j1-3"), 4);
        let check = SessionRequest::Room(RoomOp::Job {
            job: String::from("j1-1"),
            wait_secs: None,
        });
        journal.note(asked(&check), None, &room(ended("j1-1", Some(2))), 3);
        let stop = SessionRequest::Room(RoomOp::Stop {
            job: String::from("j1-2"),
        });
        let lost = RoomResult::Lost {
            job: String::from("j1-2"),
            why: String::from("the Room stopped"),
        };
        journal.note(asked(&stop), None, &room(lost), 4);
        // A name never noted.
        journal.note(Asked::Other, None, &room(ended("j9-1", Some(0))), 5);
        let did = journal.did();
        assert_eq!((did.commands, did.commands_failed), (3, 2));
        let record = journal.finish(Spend::default()).record;
        let states: Vec<_> = record
            .entries
            .iter()
            .filter_map(|entry| {
                if let Effect::RoomJob { job, state, .. } = &entry.effect {
                    Some((entry.at, job.as_str(), state.clone()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(record.entries.len(), states.len());
        assert_eq!(
            states,
            [
                (
                    1,
                    "j1-1",
                    JobState::Ended {
                        exit: Some(2),
                        signal: None,
                        stopped: None,
                    }
                ),
                (
                    2,
                    "j1-2",
                    JobState::Lost {
                        why: String::from("the Room stopped"),
                    }
                ),
                (3, "j1-3", JobState::Running),
            ]
        );
    }

    /// WO-073: a script changed since the last command that could have used
    /// it is counted. One that may have started is such a command, one that
    /// didn't isn't, and asking after one that was started before the change
    /// is none.
    #[test]
    fn a_script_changed_after_the_last_command_is_counted() {
        let mut journal = Journal::new(RUN);
        let wrote = |path: &str| {
            room(RoomResult::Wrote {
                path: path.to_owned(),
                bytes: 1,
                replaced: false,
            })
        };
        let failed = |job: Option<&str>| {
            room(RoomResult::Failed {
                reason: String::from("no answer"),
                job: job.map(str::to_owned),
            })
        };
        let test = run(&["python3", "-m", "unittest"]);
        journal.note(Asked::Other, None, &wrote("/workspace/a.py"), 1);
        journal.note(asked(&test), None, &room(ended("j1-1", Some(0))), 2);
        assert_eq!(journal.did().unrun, 0);
        journal.note(Asked::Other, None, &wrote("/workspace/a.py"), 3);
        journal.note(Asked::Other, None, &room(ended("j1-1", Some(0))), 4);
        let look = run(&["git", "diff"]);
        journal.note(asked(&look), None, &room(ended("j1-2", Some(0))), 5);
        journal.note(asked(&test), None, &failed(None), 6);
        let did = journal.did();
        assert_eq!((did.files, did.commands, did.unrun), (1, 2, 1));
        let refused = room(RoomResult::Refused {
            reason: String::from("not now"),
        });
        journal.note(asked(&test), None, &refused, 7);
        assert_eq!(journal.did().unrun, 1);
        let job = || String::from("j1-3");
        for started in [
            failed(Some("j1-3")),
            room(RoomResult::Running {
                job: job(),
                ran_ms: 1,
            }),
            room(RoomResult::Lost {
                job: job(),
                why: String::from("the Room ended"),
            }),
        ] {
            journal.note(Asked::Other, None, &wrote("/workspace/a.py"), 8);
            assert_eq!(journal.did().unrun, 1);
            journal.note(asked(&test), None, &started, 9);
            assert_eq!(journal.did().unrun, 0, "{started:?}");
        }
    }

    /// A command past the record's bounds is counted, not kept, and its
    /// words aren't kept to be checked either.
    #[test]
    fn a_command_past_the_bounds_keeps_no_words() {
        let mut journal = Journal::new(RUN);
        let running = |job: String| room(RoomResult::Running { job, ran_ms: 1 });
        for n in 0..hatchling_core::run_record::MAX_ENTRIES {
            journal.note(asked(&run(&["make"])), None, &running(format!("j1-{n}")), 1);
        }
        let past = asked(&run(&["echo", "past-the-bounds"]));
        journal.note(past, None, &running(String::from("j1-x")), 2);
        let mut read = Vec::new();
        let record = checked(journal.finish(Spend::default()), |text| {
            read.push(text.to_owned());
            Some(false)
        });
        assert_eq!(record.more.get("room_job"), Some(&1));
        assert!(!read.is_empty());
        assert!(read.iter().all(|text| !text.contains("past-the-bounds")));
    }

    /// A command that held a secret is withheld when the record is held for
    /// the chat, as a message's text is: found in its words as asked, so a
    /// secret its quoting changed, or one past where it was cut, is found
    /// too. A command without one is kept.
    #[test]
    fn a_command_with_a_secret_is_withheld() {
        let mut journal = Journal::new(RUN);
        let running = |job: &str| {
            room(RoomResult::Running {
                job: job.to_owned(),
                ran_ms: 1,
            })
        };
        let plain = ["curl", "-H", "key: sk'123"];
        let quoted = ["echo", "sk'123"];
        let late = "x".repeat(MAX_TEXT_BYTES);
        let cut = ["echo", late.as_str(), "sk'123"];
        for (n, argv) in [&plain[..], &quoted[..], &cut[..], &["make"][..]]
            .into_iter()
            .enumerate()
        {
            journal.note(asked(&run(argv)), None, &running(&format!("j1-{n}")), 1);
        }
        let record = checked(journal.finish(Spend::default()), |text| {
            Some(text.contains("sk'123"))
        });
        let commands: Vec<_> = record
            .entries
            .iter()
            .filter_map(|entry| {
                if let Effect::RoomJob { command, .. } = &entry.effect {
                    Some(command.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(commands, [WITHHELD, WITHHELD, WITHHELD, "make"]);
    }

    /// A secret that a cut would split is found: in a message or a path, a
    /// run's own or its subagent's, the string is withheld whole, never
    /// kept up to the cut. One as long with no secret is kept, cut.
    #[test]
    fn a_secret_across_the_cut_is_withheld() {
        let secret = "sk-split-in-two";
        let split = |max: usize| format!("{}{secret}", "x".repeat(max - 5));
        let (text, path) = (split(MAX_TEXT_BYTES), split(MAX_NAME_BYTES));
        let plain = "y".repeat(MAX_TEXT_BYTES + 5);
        let sent = SessionResponse::Channel(ChannelResult::Sent);
        let wrote = room(RoomResult::Wrote {
            path,
            bytes: 1,
            replaced: false,
        });
        let mut journal = Journal::new(RUN);
        journal.note(asked(&send(&plain, None)), None, &sent, 1);
        journal.note(asked(&send(&text, None)), None, &sent, 1);
        journal.note(Asked::Other, None, &wrote, 1);
        journal.note_subagents(asked(&send(&text, None)), None, &sent, 1);
        let record = checked(journal.finish(Spend::default()), |text| {
            Some(text.contains(secret))
        });
        let kept: Vec<&str> = record
            .entries
            .iter()
            .filter_map(|entry| entry.effect.texts().last().copied())
            .collect();
        let cut = "y".repeat(MAX_TEXT_BYTES);
        assert_eq!(kept, [cut.as_str(), WITHHELD, WITHHELD, WITHHELD]);
        // Past the record's bounds nothing is kept to check.
        for _ in 0..=hatchling_core::run_record::MAX_ENTRIES {
            journal.note(Asked::Other, None, &wrote, 1);
        }
        assert!(journal.uncut.len() <= hatchling_core::run_record::MAX_ENTRIES);
    }

    /// An entry let go as a command settles takes what's checked of it with
    /// it: the next one, in its place, isn't withheld for it.
    #[test]
    fn what_a_settle_lets_go_withholds_nothing_after_it() {
        let secret = "sk-split-in-two";
        let wrote = |path: String| {
            room(RoomResult::Wrote {
                path,
                bytes: 1,
                replaced: false,
            })
        };
        let mut journal = Journal::new(RUN);
        journal.record.entries = vec![hatchling_core::run_record::Entry {
            at: 1,
            effect: Effect::RoomJob {
                job: String::from("j1-1"),
                command: String::from("make"),
                state: JobState::Running,
            },
            subagent: false,
        }];
        journal.note(
            Asked::Other,
            None,
            &wrote("p".repeat(MAX_NAME_BYTES + 1)),
            1,
        );
        for _ in 0..=hatchling_core::run_record::MAX_ENTRIES {
            if journal.record.more.is_empty() {
                journal.note(Asked::Other, None, &wrote("p".repeat(MAX_NAME_BYTES)), 1);
            }
        }
        assert!(!journal.record.more.is_empty(), "it's full");
        assert_eq!(journal.uncut.len(), 1, "only what's cut is kept to check");
        // The last of it makes way for one whose path the cut splits.
        journal.record.entries.pop();
        let split = format!("{}{secret}", "x".repeat(MAX_NAME_BYTES - 5));
        let at = journal.record.entries.len();
        journal.note(Asked::Other, None, &wrote(split), 1);
        assert!(journal.uncut.iter().any(|cut| cut.entry == at));
        let lost = JobState::Lost {
            why: "w".repeat(MAX_NAME_BYTES),
        };
        journal.settle("j1-1", lost);
        assert!(journal.record.entries.len() <= at, "it was let go");
        let left: Vec<usize> = journal.uncut.iter().map(|cut| cut.entry).collect();
        assert_eq!(left, [1], "what's still there is still checked");
    }

    /// What's kept of a long string for its check has room for the longest
    /// secret, in hex, that the record's cut would split, and no more than
    /// that: never a string as long as whoever wrote it liked.
    #[test]
    fn a_string_kept_for_its_check_has_room_for_one_secret_past_the_cut() {
        let hex = "5e".repeat(MAX_SECRET_BYTES);
        let start = "x".repeat(MAX_TEXT_BYTES - 1);
        let text = format!("{start}{hex}{}", "y".repeat(MAX_TEXT_BYTES));
        let sent = SessionResponse::Channel(ChannelResult::Sent);
        let mut journal = Journal::new(RUN);
        journal.note(asked(&send(&text, None)), None, &sent, 1);
        let kept = journal.uncut.first().unwrap();
        assert!(kept.was.contains(&hex), "the secret's whole");
        assert!(kept.was.len() <= start.len() + hex.len() + 1, "and no more");
    }

    #[test]
    fn an_approval_asked_and_a_refusal_are_noted_by_the_tool() {
        let propose = SessionRequest::Memory(MemoryOp::Propose {
            content: String::from("x"),
            memory_kind: None,
            why: None,
            how_to_apply: None,
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
        });
        assert_eq!(
            noted_for(&propose, &SessionResponse::Memory(MemoryResult::Proposed)),
            [Effect::ApprovalAsked {
                tool: ToolUse::MemoryPropose
            }]
        );
        assert_eq!(
            noted_for(&propose, &SessionResponse::Memory(MemoryResult::Denied)),
            [Effect::Refused {
                tool: ToolUse::MemoryPropose
            }]
        );
        for nothing in [MemoryResult::MemoryError, MemoryResult::Stored] {
            assert_eq!(noted_for(&propose, &SessionResponse::Memory(nothing)), []);
        }
        // A use the trail names no tool for (a model call, the chat's own
        // asking) has no entry, refused or not.
        let denied = SessionResponse::Web(WebResult::Denied {
            site: String::from("example.com"),
        });
        assert_eq!(noted(Asked::Other, None, &denied), []);
        assert_eq!(
            noted(Asked::Other, Some(ToolUse::WebPage), &denied),
            [Effect::Refused {
                tool: ToolUse::WebPage
            }]
        );
    }

    #[test]
    fn a_finished_record_carries_its_run_and_spend() {
        let spend = Spend {
            model_calls: 2,
            input_tokens: 30,
            output_tokens: 4,
        };
        let record = Journal::new(RUN).finish(spend).record;
        assert_eq!((record.run.as_str(), record.spend), (RUN, spend));
        assert!(record.is_empty());
    }

    /// A subagent's session leaves its run what it spent and no record of
    /// its own; only a run whose answer the chat keeps leaves one.
    #[test]
    fn each_session_leaves_what_it_spent() {
        let run = "run-0000000000000000000000ee";
        let journal = Shared::new(run, None);
        let spent = |model_calls| Spend {
            model_calls,
            ..Spend::default()
        };
        leave(&journal, true, true, spent(5), |_| Some(false));
        assert_eq!(take(run), None, "a subagent leaves no record");
        leave(&journal, false, false, spent(7), |_| Some(false));
        assert_eq!(take(run), None, "nor does a run the chat doesn't keep");
        leave(&journal, false, true, spent(7), |_| Some(false));
        assert_eq!(take(run).map(|record| record.spend), Some(spent(12)));
    }

    /// A journal its tree shares is one journal: what any of them notes is
    /// in it, and what a subagent spent is added to what its parent did.
    #[test]
    fn a_shared_journal_holds_its_subagents_effects_and_spend() {
        let one = Shared::new(RUN, Some(PathBuf::from("/kept")));
        let [subagents, shared] = [one.clone(), one];
        assert_eq!(
            (subagents.run(), subagents.noted_in()),
            (RUN, Some(Path::new("/kept")))
        );
        assert_eq!(Shared::new(RUN, None).noted_in(), None);
        let spend = |by: u32| Spend {
            model_calls: by,
            input_tokens: u64::from(by) * 10,
            output_tokens: u64::from(by) * 100,
        };
        let denied = SessionResponse::Channel(ChannelResult::Denied);
        let tool = Some(ToolUse::MessageSend);
        subagents.with(|journal| {
            journal.note_subagents(Asked::Other, tool, &denied, 5);
            journal.subagent_spent(spend(2));
            journal.subagent_spent(spend(3));
        });
        shared.with(|journal| journal.note(Asked::Other, tool, &denied, 6));
        let record = shared.with(|journal| journal.finish(spend(1))).record;
        assert_eq!(record.spend, spend(6));
        assert_eq!(
            record
                .entries
                .iter()
                .map(|entry| (entry.at, entry.subagent))
                .collect::<Vec<_>>(),
            [(5, true), (6, false)]
        );
    }

    fn record(run: &str, names: &[&str]) -> RunRecord {
        let mut record = RunRecord::new(run);
        for name in names {
            record.note(
                0,
                Effect::LibraryItem {
                    name: (*name).to_owned(),
                    bytes: 0,
                },
            );
        }
        record
    }

    #[test]
    fn a_record_is_checked_whole_then_each_string_only_on_a_hit() {
        let mut asked = Vec::new();
        let kept = checked(record(RUN, &["a.md", "b.md"]), |text| {
            asked.push(text.to_owned());
            Some(false)
        });
        assert_eq!(asked, ["a.md\nb.md"]);
        assert_eq!(kept, record(RUN, &["a.md", "b.md"]));

        let mut asked = Vec::new();
        let kept = checked(record(RUN, &["a.md", "hunter2.md"]), |text| {
            asked.push(text.to_owned());
            Some(text.contains("hunter2"))
        });
        assert_eq!(asked, ["a.md\nhunter2.md", "a.md", "hunter2.md"]);
        assert_eq!(kept, record(RUN, &["a.md", WITHHELD]));
    }

    #[test]
    fn a_string_that_cant_be_checked_is_withheld() {
        let kept = checked(record(RUN, &["a.md", "b.md"]), |text| {
            (!text.contains('\n')).then_some(text == "a.md")
        });
        // The whole couldn't be checked; "a.md" held one, and "b.md" was
        // checked and held none.
        assert_eq!(kept, record(RUN, &[WITHHELD, "b.md"]));
        let kept = checked(record(RUN, &["a.md"]), |_| None);
        assert_eq!(kept, record(RUN, &[WITHHELD]));
        // One with nothing to check isn't asked.
        let mut asked = 0;
        let kept = checked(RunRecord::new(RUN), |_| {
            asked += 1;
            None
        });
        assert_eq!((asked, kept), (0, RunRecord::new(RUN)));
    }

    #[test]
    fn a_record_is_taken_once_and_the_oldest_are_let_go() {
        let run = |at: usize| format!("run-bbbbbbbbbbbbbbbbbbbbbb{at:02}");
        let mut held = Held::default();
        for at in 0..=MAX_HELD {
            held.hold(RunRecord::new(&run(at)), Unbuilt::new());
        }
        assert_eq!(held.0.len(), MAX_HELD);
        // The first is gone: as many came after it as are held.
        assert_eq!(held.take(&run(0)), None);
        assert_eq!(held.take(&run(1)).map(|(kept, _)| kept.run), Some(run(1)));
        assert_eq!(held.take(&run(1)), None, "taken once");
        // A run's record held again replaces its last, and frees no other.
        let again = record(&run(2), &["again.md"]);
        let mut rust = Unbuilt::new();
        rust.changed("a.rs");
        held.hold(again.clone(), rust.clone());
        assert_eq!(held.0.len(), MAX_HELD - 1);
        assert_eq!(held.take(&run(2)), Some((again, rust)));
        for at in 3..=MAX_HELD {
            assert!(held.take(&run(at)).is_some(), "{at}");
        }
        assert!(held.0.is_empty());
    }

    #[test]
    fn a_published_record_is_checked_then_taken_by_its_run() {
        let run = "run-cccccccccccccccccccccc01";
        publish(record(run, &["hunter2.md"]), |text| {
            Some(text.contains("hunter2"))
        });
        assert_eq!(take(run), Some(record(run, &[WITHHELD])));
        assert_eq!(take(run), None);
    }

    /// #1452: what a run changed that the Room can't run is held with its
    /// record whatever that had withheld, or couldn't have checked: the owner
    /// is told languages, never a string from the Room.
    #[test]
    fn code_the_room_cant_run_is_held_with_a_record_that_held_a_secret() {
        let run = "run-cccccccccccccccccccccc02";
        for held in [Some(false), Some(true), None] {
            let shared = Shared::new(run, None);
            let wrote = SessionResponse::Room(RoomResult::Wrote {
                path: String::from("/w/hunter2.rs"),
                bytes: 1,
                replaced: false,
            });
            shared.with(|journal| journal.note(Asked::Other, None, &wrote, 1));
            leave(&shared, false, true, Spend::default(), |_| held);
            let taken = take_all(run);
            assert!(
                taken.is_some_and(|(record, unbuilt)| {
                    record.withheld() == (held != Some(false)) && unbuilt.all() == "Rust"
                }),
                "it's held whatever was withheld"
            );
        }
    }
}
