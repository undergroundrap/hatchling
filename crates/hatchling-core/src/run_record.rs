//! The run record (WO-053): what a run did outside itself, as the broker
//! saw it happen, never as the agent tells it.
//!
//! Each effect is an [`Entry`]: a message sent, a file written in the
//! Room, a command run there and how it came out (WO-044), an item handed to the owner's Library, an approval asked or used,
//! a use refused. The record also carries the run's spend. It's bounded
//! ([`MAX_ENTRIES`], [`MAX_RECORD_BYTES`]): past either bound, an effect is
//! counted by its kind in [`RunRecord::more`] instead of kept.
//!
//! The broker writes it; no session op does. Its strings came from the
//! cell, so a reader takes them as data, never as instructions.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher as _, RandomState};

use serde::{Deserialize, Serialize};

use crate::RoomStopped;
use crate::subagent::ToolUse;
use crate::unbuilt::Unbuilt;
use crate::unrun::Unrun;

/// The most entries a record keeps.
pub const MAX_ENTRIES: usize = 64;
/// The most bytes a record's entries take, as JSON.
pub const MAX_RECORD_BYTES: usize = 16 * 1024;
/// The most bytes of a message's text an entry keeps.
pub const MAX_TEXT_BYTES: usize = 400;
/// The most bytes of a name, a path or a channel an entry keeps.
pub const MAX_NAME_BYTES: usize = 256;
/// What a string that held a secret is kept as.
pub const WITHHELD: &str = "[withheld: it held a secret]";
/// The most files, and the most commands, a [`Tally`] tells apart.
pub const MAX_COUNTED: usize = 4096;
/// The most records a run is given of the runs it continues: the run it
/// follows, and those that one continued.
pub const MAX_CARRIED: usize = 3;

/// The bytes of records a run may be given beside a history of
/// `history_bytes`: half of it, taken out of the history's room.
#[must_use]
pub const fn carried_budget(history_bytes: usize) -> usize {
    history_bytes / 2
}

/// `records`, oldest first, fitted to `budget` bytes of entries in all.
///
/// At most [`MAX_CARRIED`], the newest first to be given room. The newest
/// is always given, cut to what's left if it must be; an older one only
/// while it keeps an entry, and none once one doesn't.
#[must_use]
pub fn fitted(records: &[RunRecord], budget: usize) -> Vec<RunRecord> {
    let mut left = budget;
    let mut given = Vec::new();
    for record in records.iter().rev().take(MAX_CARRIED) {
        let mut cut = record.clone();
        cut.cut_to(left);
        if !given.is_empty() && cut.entries.is_empty() && !record.entries.is_empty() {
            break;
        }
        left = left.saturating_sub(cut.bytes());
        given.push(cut);
    }
    given.reverse();
    given
}

/// The bytes `records` take, as [`fitted`] counts them.
#[must_use]
pub fn carried_bytes(records: &[RunRecord]) -> usize {
    records
        .iter()
        .map(RunRecord::bytes)
        .fold(0, usize::saturating_add)
}

/// How a message the run sent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Sent {
    /// Sent as written.
    Sent,
    /// Stopped by the output gate: nothing was sent.
    Redacted,
}

/// How a command run in the Room came out, as last known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum JobState {
    /// Still running when it was last asked after. A run's commands still
    /// running when it ends are stopped then, unless they ended first.
    Running,
    /// The Room didn't answer whether it started: it may have run.
    Unknown,
    /// It ended.
    Ended {
        /// The exit code of its first process, when that returned one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit: Option<u8>,
        /// The signal that ended its first process, when one did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<u8>,
        /// Why it was stopped, when it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped: Option<RoomStopped>,
    },
    /// It ended with the Room, or with Hatchling, before it could.
    Lost {
        /// Why, cut to [`MAX_NAME_BYTES`].
        why: String,
    },
}

impl JobState {
    /// Whether it's known to have failed: it ended with an exit code other
    /// than 0, by a signal or past its time, or was lost. One whose stop
    /// was asked for didn't fail, and one still running, or not answered
    /// for, isn't known to have.
    #[must_use]
    pub const fn failed(&self) -> bool {
        match self {
            Self::Running | Self::Unknown => false,
            Self::Lost { .. } => true,
            Self::Ended {
                exit,
                signal,
                stopped,
            } => match stopped {
                Some(RoomStopped::Limit) => true,
                Some(RoomStopped::Asked) => false,
                None => signal.is_some() || !matches!(exit, Some(0)),
            },
        }
    }
}

/// One effect a run had outside itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    /// A message on a channel: its text kept only when it was sent.
    MessageSent {
        /// The broker's id for the channel.
        channel: String,
        /// How it ended.
        outcome: Sent,
        /// The text, as sent, cut to [`MAX_TEXT_BYTES`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// A file written in the Room.
    RoomWrote {
        /// Its path in the Room.
        path: String,
        /// Its length, in bytes.
        bytes: u64,
        /// Whether a file was there before.
        replaced: bool,
    },
    /// A file edited in the Room.
    RoomEdited {
        /// Its path in the Room.
        path: String,
        /// Its length after, in bytes.
        bytes: u64,
        /// How many places were changed.
        replaced: u32,
    },
    /// A command run in the Room (WO-044).
    RoomJob {
        /// The broker's name for it.
        job: String,
        /// The command: its words, each one quoted where it must be, cut
        /// to [`MAX_TEXT_BYTES`].
        command: String,
        /// How it came out, as last known.
        state: JobState,
    },
    /// A file handed to the owner's Library.
    LibraryItem {
        /// The broker's name for it, as the owner is shown it.
        name: String,
        /// Its length, in bytes.
        bytes: u64,
    },
    /// A folder handed to the owner's Library.
    LibraryFolder {
        /// The broker's name for it, as the owner is shown it.
        name: String,
        /// How many files it holds.
        files: u32,
        /// Its files' length together, in bytes.
        bytes: u64,
    },
    /// The owner was asked to approve a use.
    ApprovalAsked {
        /// The use.
        tool: ToolUse,
    },
    /// A use went ahead on an approval the owner gave.
    ApprovalUsed {
        /// The use.
        tool: ToolUse,
    },
    /// A use was refused.
    Refused {
        /// The use.
        tool: ToolUse,
    },
}

impl Effect {
    /// Its kind, as [`RunRecord::more`] counts it.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::MessageSent { .. } => "message_sent",
            Self::RoomWrote { .. } => "room_wrote",
            Self::RoomEdited { .. } => "room_edited",
            Self::RoomJob { .. } => "room_job",
            Self::LibraryItem { .. } => "library_item",
            Self::LibraryFolder { .. } => "library_folder",
            Self::ApprovalAsked { .. } => "approval_asked",
            Self::ApprovalUsed { .. } => "approval_used",
            Self::Refused { .. } => "refused",
        }
    }

    /// Its strings cut to their bounds: a name, path or channel to
    /// [`MAX_NAME_BYTES`], a message's text to [`MAX_TEXT_BYTES`].
    #[must_use]
    pub fn bounded(mut self) -> Self {
        for (text, max) in self.strings() {
            cut(text, max);
        }
        self
    }

    /// Each string it holds, in order.
    #[must_use]
    pub fn texts(&self) -> Vec<&str> {
        match self {
            Self::MessageSent { channel, text, .. } => {
                let mut texts = vec![channel.as_str()];
                texts.extend(text.as_deref());
                texts
            }
            Self::RoomWrote { path, .. } | Self::RoomEdited { path, .. } => vec![path.as_str()],
            Self::RoomJob {
                job,
                command,
                state,
            } => {
                let mut texts = vec![job.as_str(), command.as_str()];
                if let JobState::Lost { why } = state {
                    texts.push(why.as_str());
                }
                texts
            }
            Self::LibraryItem { name, .. } | Self::LibraryFolder { name, .. } => {
                vec![name.as_str()]
            }
            Self::ApprovalAsked { .. } | Self::ApprovalUsed { .. } | Self::Refused { .. } => {
                Vec::new()
            }
        }
    }

    /// Each string it holds, with its bound.
    fn strings(&mut self) -> Vec<(&mut String, usize)> {
        match self {
            Self::MessageSent { channel, text, .. } => {
                let mut strings = vec![(channel, MAX_NAME_BYTES)];
                strings.extend(text.as_mut().map(|text| (text, MAX_TEXT_BYTES)));
                strings
            }
            Self::RoomWrote { path, .. } | Self::RoomEdited { path, .. } => {
                vec![(path, MAX_NAME_BYTES)]
            }
            Self::RoomJob {
                job,
                command,
                state,
            } => {
                let mut strings = vec![(job, MAX_NAME_BYTES), (command, MAX_TEXT_BYTES)];
                if let JobState::Lost { why } = state {
                    strings.push((why, MAX_NAME_BYTES));
                }
                strings
            }
            Self::LibraryItem { name, .. } | Self::LibraryFolder { name, .. } => {
                vec![(name, MAX_NAME_BYTES)]
            }
            Self::ApprovalAsked { .. } | Self::ApprovalUsed { .. } | Self::Refused { .. } => {
                Vec::new()
            }
        }
    }

    /// Each string `holds` says holds a secret, replaced by [`WITHHELD`].
    /// A string is kept only once `holds` has answered that it doesn't.
    pub fn withhold(&mut self, mut holds: impl FnMut(&str) -> bool) {
        for (text, _) in self.strings() {
            if holds(text) {
                WITHHELD.clone_into(text);
            }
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

/// An effect, and when it happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// When, in seconds since the Unix epoch.
    pub at: i64,
    /// Whether one of the run's subagents did it, not the run itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subagent: bool,
    /// What.
    pub effect: Effect,
}

/// What a run spent on its model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Spend {
    /// Model calls made.
    pub model_calls: u32,
    /// Tokens sent, over every call.
    pub input_tokens: u64,
    /// Tokens answered, over every call.
    pub output_tokens: u64,
}

/// What a run did outside itself, counted by the broker as it happened: how
/// many, never which, so it may be said where the run's record may not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Did {
    /// Files it wrote or edited in the Room, each once. One a command wrote
    /// isn't known: the command is counted.
    pub files: u32,
    /// Commands it ran in the Room.
    pub commands: u32,
    /// Of those, the ones known to have failed: they ended with an exit
    /// code other than 0, by a signal or past their time, or were lost.
    pub commands_failed: u32,
    /// Files and folders it handed to the owner's Library.
    pub handed_over: u32,
    /// Scripts it wrote or edited since it last started a command other than
    /// git and simple ones that look at files or move them (WO-073). One a
    /// command changed isn't known. None says nothing, and never that one
    /// was tested.
    #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
    pub unrun: u32,
    /// Whether it did more than is told apart, 4,096 files or commands or
    /// 256 of `unrun`, so that those and `commands_failed` are at least
    /// what's said.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

impl Did {
    /// Whether it's nothing at all.
    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// Counts what a run does, effect by effect, as the broker notes it.
///
/// Apart from the record, whose bounds a run could fill first, so that what
/// it did next went unsaid. Files and commands are told apart by a hash, up
/// to [`MAX_COUNTED`] of each.
#[derive(Debug, Clone, Default)]
pub struct Tally {
    hashes: RandomState,
    files: BTreeSet<u64>,
    /// Each command, and whether it's known to have failed.
    commands: BTreeMap<u64, bool>,
    unrun: Unrun,
    /// What it changed that the Room can't run (#1452).
    unbuilt: Unbuilt,
    did: Did,
}

impl Tally {
    /// Counts `effect`, as it was before any bound cut its path.
    pub fn note(&mut self, effect: &Effect) {
        match effect {
            Effect::RoomWrote { path, .. } | Effect::RoomEdited { path, .. } => {
                self.unrun.changed(path);
                self.unbuilt.changed(path);
                let file = self.hashes.hash_one(plain(path));
                if self.files.len() < MAX_COUNTED {
                    self.files.insert(file);
                } else if !self.files.contains(&file) {
                    self.did.more = true;
                }
            }
            Effect::RoomJob { job, state, .. } => {
                self.did.commands = self.did.commands.saturating_add(1);
                if self.commands.len() < MAX_COUNTED {
                    let command = self.hashes.hash_one(job);
                    self.commands.insert(command, state.failed());
                } else {
                    self.did.more = true;
                }
            }
            Effect::LibraryItem { .. } | Effect::LibraryFolder { .. } => {
                self.did.handed_over = self.did.handed_over.saturating_add(1);
            }
            Effect::MessageSent { .. }
            | Effect::ApprovalAsked { .. }
            | Effect::ApprovalUsed { .. }
            | Effect::Refused { .. } => {}
        }
    }

    /// The command `argv`, its words as they were asked, was started: what
    /// was changed before may have been run by it.
    pub fn started(&mut self, argv: &[String]) {
        self.unrun.started(argv);
    }

    /// What it changed that the Room can't build or run (#1452),
    /// whatever the record had room for, and whatever it ran after.
    #[must_use]
    pub const fn unbuilt(&self) -> &Unbuilt {
        &self.unbuilt
    }

    /// The command `job` is now `state`, if it's one of those counted.
    pub fn settle(&mut self, job: &str, state: &JobState) {
        if let Some(failed) = self.commands.get_mut(&self.hashes.hash_one(job)) {
            *failed = state.failed();
        }
    }

    /// What was counted.
    #[must_use]
    pub fn did(&self) -> Did {
        let count = |many: usize| u32::try_from(many).unwrap_or(u32::MAX);
        Did {
            files: count(self.files.len()),
            commands_failed: count(self.commands.values().filter(|failed| **failed).count()),
            unrun: count(self.unrun.files().len()),
            more: self.did.more || self.unrun.more(),
            ..self.did
        }
    }
}

/// `path` without what names the same file another way: `.`, `..` and a
/// doubled `/`. A link isn't followed: the broker can't see one.
pub(crate) fn plain(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            named => parts.push(named),
        }
    }
    parts.join("/")
}

/// A run's record: its effects, in order, and its spend.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RunRecord {
    /// The run's token (`run-…`).
    pub run: String,
    /// Its effects, the first kept, in the order they happened.
    pub entries: Vec<Entry>,
    /// How many more effects of each kind there were, past the bounds.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub more: BTreeMap<String, u32>,
    /// What it spent.
    pub spend: Spend,
    /// Whether it was a run of a side chat kept separate (WO-082): once that
    /// chat shares, no run of its is given this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

impl RunRecord {
    /// An empty record for the run `run`.
    #[must_use]
    pub fn new(run: &str) -> Self {
        Self {
            run: run.to_owned(),
            ..Self::default()
        }
    }

    /// Notes `effect` at `at`, cut to its bounds: kept while the record has
    /// room, counted in [`Self::more`] once it hasn't.
    pub fn note(&mut self, at: i64, effect: Effect) {
        self.keep(at, false, effect);
    }

    /// As [`Self::note`], for an effect one of the run's subagents had.
    pub fn note_subagents(&mut self, at: i64, effect: Effect) {
        self.keep(at, true, effect);
    }

    /// Leaves in it, of each tool's [`Effect::ApprovalAsked`], the newest,
    /// while `waits` says that something of its kind waits for the owner
    /// (#1507). Those only counted stay while anything does (`None`), since
    /// nothing says which tool asked.
    pub fn leave_open(&mut self, waits: impl Fn(Option<ToolUse>) -> bool) {
        let mut seen = BTreeSet::new();
        let mut entries = std::mem::take(&mut self.entries);
        entries.reverse();
        entries.retain(|entry| {
            let Effect::ApprovalAsked { tool } = entry.effect else {
                return true;
            };
            seen.insert(tool) && waits(Some(tool))
        });
        entries.reverse();
        self.entries = entries;
        if self.more.contains_key("approval_asked") && !waits(None) {
            self.more.remove("approval_asked");
        }
    }

    /// Keeps `effect`, or counts it: see [`Self::note`].
    fn keep(&mut self, at: i64, subagent: bool, effect: Effect) {
        let entry = Entry {
            at,
            subagent,
            effect: effect.bounded(),
        };
        let fits = self.entries.len() < MAX_ENTRIES
            && self.bytes().saturating_add(entry_bytes(&entry)) <= MAX_RECORD_BYTES;
        if fits {
            self.entries.push(entry);
        } else {
            let count = self.more.entry(entry.effect.kind().to_owned()).or_default();
            *count = count.saturating_add(1);
        }
    }

    /// The command `job` it keeps, now `state`. Should that take the record
    /// past its bytes, its last entries are let go as [`Self::cut_to`]
    /// lets them go. One that was counted, not kept, stays counted.
    pub fn settle(&mut self, job: &str, mut state: JobState) {
        if let JobState::Lost { why } = &mut state {
            cut(why, MAX_NAME_BYTES);
        }
        let kept = self.entries.iter_mut().find_map(|entry| {
            if let Effect::RoomJob {
                job: name,
                state: kept,
                ..
            } = &mut entry.effect
            {
                (name == job).then_some(kept)
            } else {
                None
            }
        });
        if let Some(kept) = kept {
            *kept = state;
            self.cut_to(MAX_RECORD_BYTES);
        }
    }

    /// Each command it keeps still running, or not answered for, now lost
    /// for `why`: how many were.
    pub fn lose_running(&mut self, why: &str) -> u32 {
        let mut lost = 0_u32;
        for entry in &mut self.entries {
            if let Effect::RoomJob { state, .. } = &mut entry.effect {
                if matches!(state, JobState::Running | JobState::Unknown) {
                    let mut why = why.to_owned();
                    cut(&mut why, MAX_NAME_BYTES);
                    *state = JobState::Lost { why };
                    lost = lost.saturating_add(1);
                }
            }
        }
        self.cut_to(MAX_RECORD_BYTES);
        lost
    }

    /// The command `job` it keeps, its words withheld.
    pub fn withhold_command(&mut self, job: &str) {
        for entry in &mut self.entries {
            if let Effect::RoomJob {
                job: name, command, ..
            } = &mut entry.effect
            {
                if name == job {
                    WITHHELD.clone_into(command);
                }
            }
        }
    }

    /// The string numbered `text` of the entry numbered `entry`, as
    /// [`Effect::texts`] orders them, withheld, if it's kept.
    pub fn withhold_text(&mut self, entry: usize, text: usize) {
        let kept = self
            .entries
            .get_mut(entry)
            .and_then(|entry| entry.effect.strings().into_iter().nth(text));
        if let Some((kept, _)) = kept {
            WITHHELD.clone_into(kept);
        }
    }

    /// The bytes its entries take, as JSON in the fence it's given in.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(entry_bytes)
            .fold(0, usize::saturating_add)
    }

    /// Cut to at most `bytes` of entries: the first kept, each one let go
    /// counted by its kind in [`Self::more`], as one past the bounds is.
    pub fn cut_to(&mut self, bytes: usize) {
        while self.bytes() > bytes {
            let Some(entry) = self.entries.pop() else {
                break;
            };
            let count = self.more.entry(entry.effect.kind().to_owned()).or_default();
            *count = count.saturating_add(1);
        }
    }

    /// Whether it holds no effect at all, kept or counted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.more.is_empty()
    }

    /// Every string its entries hold, in order, each on a line of its own:
    /// what one check of the whole record reads.
    #[must_use]
    pub fn texts(&self) -> String {
        self.entries
            .iter()
            .flat_map(|entry| entry.effect.texts())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Whether any string of it was withheld.
    #[must_use]
    pub fn withheld(&self) -> bool {
        self.entries
            .iter()
            .flat_map(|entry| entry.effect.texts())
            .any(|text| text == WITHHELD)
    }

    /// Each kept string `holds` says holds a secret, replaced by
    /// [`WITHHELD`].
    pub fn withhold(&mut self, mut holds: impl FnMut(&str) -> bool) {
        for entry in &mut self.entries {
            entry.effect.withhold(&mut holds);
        }
    }
}

/// The bytes `entry` takes as JSON, each `<`, full width too, as the six of
/// the escape a run is given it as. A fence's own tag in it, made inert,
/// takes up to 12 more. Past any bound when it can't be encoded, so it
/// isn't kept.
fn entry_bytes(entry: &Entry) -> usize {
    serde_json::to_string(entry).map_or(usize::MAX, |text| {
        let plain = text.matches('<').count().saturating_mul(5);
        let wide = text.matches('\u{ff1c}').count().saturating_mul(3);
        text.len().saturating_add(plain).saturating_add(wide)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record's bytes are those a run is given it as, where each `<` is an
    /// escape: one full of them takes no more than its share.
    #[test]
    fn a_records_bytes_count_the_escapes_its_fence_makes() {
        let bytes = |text: &str| {
            let mut record = RunRecord::new("run-1");
            record.note(0, sent(text));
            record.bytes()
        };
        assert_eq!(bytes("<a<"), bytes("aaa") + 2 * 5);
        assert_eq!(bytes("\u{ff1c}"), bytes("a") + 5);
    }

    fn sent(text: &str) -> Effect {
        Effect::MessageSent {
            channel: String::from("local"),
            outcome: Sent::Sent,
            text: Some(text.to_owned()),
        }
    }

    fn wrote(path: &str) -> Effect {
        Effect::RoomWrote {
            path: path.to_owned(),
            bytes: 1,
            replaced: false,
        }
    }

    fn job(name: &str, command: &str) -> Effect {
        Effect::RoomJob {
            job: name.to_owned(),
            command: command.to_owned(),
            state: JobState::Running,
        }
    }

    fn state_of(record: &RunRecord, name: &str) -> Option<JobState> {
        record.entries.iter().find_map(|entry| {
            if let Effect::RoomJob { job, state, .. } = &entry.effect {
                (job == name).then(|| state.clone())
            } else {
                None
            }
        })
    }

    /// One string of one entry is withheld by its place, and nothing else
    /// is. A place the record doesn't hold changes nothing.
    #[test]
    fn one_string_is_withheld_by_its_place() {
        let mut record = RunRecord::new("run-1");
        record.note(1, wrote("a.txt"));
        record.note(2, sent("hello"));
        record.withhold_text(0, 1);
        record.withhold_text(2, 0);
        assert!(!record.withheld());
        record.withhold_text(1, 1);
        assert_eq!(record.texts(), format!("a.txt\nlocal\n{WITHHELD}"));
        record.withhold_text(0, 0);
        assert_eq!(record.texts(), format!("{WITHHELD}\nlocal\n{WITHHELD}"));
    }

    /// A command is noted once, as it's started, and then settled in
    /// place: how it came out replaces "running", and nothing is added.
    /// A name the record doesn't keep changes nothing.
    #[test]
    fn a_command_is_settled_in_place() {
        let mut record = RunRecord::new("run-1");
        record.note(1, job("j1-1", "cargo test"));
        record.note(2, wrote("a.txt"));
        record.note(3, job("j1-2", "sleep 60"));
        let ended = JobState::Ended {
            exit: Some(0),
            signal: None,
            stopped: None,
        };
        record.settle("j1-1", ended.clone());
        record.settle(
            "j1-2",
            JobState::Lost {
                why: "gone".to_owned(),
            },
        );
        record.settle("j1-9", ended.clone());
        assert_eq!(record.entries.len(), 3);
        assert_eq!(state_of(&record, "j1-1"), Some(ended));
        assert_eq!(
            state_of(&record, "j1-2"),
            Some(JobState::Lost {
                why: "gone".to_owned()
            })
        );
        assert_eq!(record.entries.first().map(|entry| entry.at), Some(1));
        assert_eq!(
            record.texts(),
            "j1-1\ncargo test\na.txt\nj1-2\nsleep 60\ngone"
        );
        assert!(record.more.is_empty());
    }

    /// Its command is cut as a message's text is, and why it was lost as a
    /// name is: noted or settled. A secret in either is withheld.
    #[test]
    fn a_commands_strings_are_bounded_and_withheld() {
        let mut record = RunRecord::new("run-1");
        record.note(1, job("j1-1", &"é".repeat(MAX_TEXT_BYTES)));
        record.settle(
            "j1-1",
            JobState::Lost {
                why: "w".repeat(MAX_NAME_BYTES + 9),
            },
        );
        let Some(Effect::RoomJob { command, state, .. }) =
            record.entries.first().map(|entry| entry.effect.clone())
        else {
            unreachable!("the command is kept");
        };
        assert_eq!(command, "é".repeat(MAX_TEXT_BYTES / 2));
        assert_eq!(
            state,
            JobState::Lost {
                why: "w".repeat(MAX_NAME_BYTES)
            }
        );
        record.withhold(|text| text.starts_with('w'));
        assert_eq!(
            state_of(&record, "j1-1"),
            Some(JobState::Lost {
                why: WITHHELD.to_owned()
            })
        );
        assert!(record.withheld());
    }

    /// Each command still running or not answered for is lost, counted;
    /// one that ended, or was lost already, stays as it was.
    #[test]
    fn what_was_still_running_is_lost() {
        let mut record = RunRecord::new("run-1");
        let ended = JobState::Ended {
            exit: Some(1),
            signal: None,
            stopped: None,
        };
        let before = JobState::Lost {
            why: String::from("the Room stopped"),
        };
        record.note(1, job("j1-1", "a"));
        record.note(2, wrote("x"));
        record.note(3, job("j1-2", "b"));
        record.settle("j1-2", ended.clone());
        record.note(4, job("j1-3", "c"));
        record.settle("j1-3", JobState::Unknown);
        record.note(5, job("j1-4", "d"));
        record.settle("j1-4", before.clone());
        assert_eq!(record.lose_running(&"w".repeat(MAX_NAME_BYTES + 3)), 2);
        let lost = JobState::Lost {
            why: "w".repeat(MAX_NAME_BYTES),
        };
        assert_eq!(state_of(&record, "j1-1"), Some(lost.clone()));
        assert_eq!(state_of(&record, "j1-2"), Some(ended));
        assert_eq!(state_of(&record, "j1-3"), Some(lost));
        assert_eq!(state_of(&record, "j1-4"), Some(before));
    }

    /// A command's words are withheld by its name alone.
    #[test]
    fn a_commands_words_are_withheld_by_its_name() {
        let mut record = RunRecord::new("run-1");
        record.note(1, job("j1-1", "make"));
        record.note(2, job("j1-2", "make"));
        record.withhold_command("j1-2");
        record.withhold_command("j1-9");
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
        assert_eq!(commands, ["make", WITHHELD]);
    }

    /// A settle that takes the record past its bytes lets its last entries
    /// go, counted by kind, as any cut does.
    #[test]
    fn a_settle_past_the_bytes_lets_the_last_go() {
        let mut record = RunRecord::new("run-1");
        record.note(1, job("j1-1", "make"));
        // Filled to its bytes: large entries, then small ones, till none fits.
        let large = "p".repeat(MAX_NAME_BYTES);
        for path in [large.as_str(), "p"] {
            for _ in 0..MAX_ENTRIES {
                record.note(2, wrote(path));
            }
        }
        record.more.clear();
        let kept = record.entries.len();
        assert!(kept < MAX_ENTRIES);
        record.settle(
            "j1-1",
            JobState::Lost {
                why: "w".repeat(MAX_NAME_BYTES),
            },
        );
        assert!(record.bytes() <= MAX_RECORD_BYTES);
        let gone = kept - record.entries.len();
        assert!(gone > 0);
        assert_eq!(
            record.more.get("room_wrote"),
            Some(&u32::try_from(gone).unwrap())
        );
        assert!(matches!(
            state_of(&record, "j1-1"),
            Some(JobState::Lost { .. })
        ));
    }

    /// The entry, as a run is given it.
    #[test]
    fn a_command_reads_as_its_kind_and_state() {
        let mut record = RunRecord::new("run-1");
        record.note(1, job("j1-1", "make"));
        record.settle(
            "j1-1",
            JobState::Ended {
                exit: None,
                signal: Some(9),
                stopped: Some(RoomStopped::Limit),
            },
        );
        let effect = record
            .entries
            .first()
            .map(|entry| entry.effect.clone())
            .unwrap();
        let json = serde_json::to_string(&effect).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room_job","job":"j1-1","command":"make","state":{"state":"ended","signal":9,"stopped":"limit"}}"#
        );
        let back: Effect = serde_json::from_str(&json).unwrap();
        assert_eq!(back, effect);
        let lost =
            r#"{"kind":"room_job","job":"j","command":"c","state":{"state":"lost","why":"w"}}"#;
        assert!(serde_json::from_str::<Effect>(lost).is_ok());
        let unknown = Effect::RoomJob {
            job: String::from("j"),
            command: String::from("c"),
            state: JobState::Unknown,
        };
        assert_eq!(
            serde_json::to_string(&unknown).unwrap(),
            r#"{"kind":"room_job","job":"j","command":"c","state":{"state":"unknown"}}"#
        );
    }

    fn effects(record: &RunRecord) -> Vec<Effect> {
        record
            .entries
            .iter()
            .map(|entry| entry.effect.clone())
            .collect()
    }

    #[test]
    fn an_effect_is_kept_in_order_with_when() {
        let mut record = RunRecord::new("run-abc");
        record.note(1, sent("hello"));
        record.note(2, wrote("notes/a.md"));
        assert_eq!(
            record.entries,
            [
                Entry {
                    at: 1,
                    subagent: false,
                    effect: sent("hello")
                },
                Entry {
                    at: 2,
                    subagent: false,
                    effect: wrote("notes/a.md")
                },
            ]
        );
        assert!(record.more.is_empty());
        assert!(!record.is_empty());
        assert!(RunRecord::new("run-abc").is_empty());
        assert_eq!(RunRecord::new("run-abc").run, "run-abc");
        let mut counted = RunRecord::new("run-abc");
        counted.more.insert(String::from("refused"), 1);
        assert!(!counted.is_empty());
    }

    /// A command failed when it ended other than well, ran past its time or
    /// was lost; not while it runs, nor when its stop was asked for.
    #[test]
    fn a_command_is_known_to_have_failed_or_not() {
        let ended = |exit, signal, stopped| JobState::Ended {
            exit,
            signal,
            stopped,
        };
        for (state, failed) in [
            (JobState::Running, false),
            (JobState::Unknown, false),
            (
                JobState::Lost {
                    why: String::from("gone"),
                },
                true,
            ),
            (ended(Some(0), None, None), false),
            (ended(Some(1), None, None), true),
            (ended(None, Some(11), None), true),
            (ended(None, None, None), true),
            (ended(None, Some(9), Some(RoomStopped::Asked)), false),
            (ended(None, Some(9), Some(RoomStopped::Limit)), true),
        ] {
            assert_eq!(state.failed(), failed, "{state:?}");
        }
    }

    /// What a run did is counted: each file once, however its path is put,
    /// each command, and those known to have failed (WO-053).
    #[test]
    fn what_a_run_did_is_counted() {
        let mut tally = Tally::default();
        assert!(tally.did().is_none());
        tally.note(&sent("hello"));
        tally.note(&Effect::Refused {
            tool: ToolUse::Vault,
        });
        assert!(tally.did().is_none(), "none of these is counted");
        for n in 0..29 {
            tally.note(&wrote(&format!("/w/notes/{n}.md")));
        }
        for same in [
            "/w/notes/0.md",
            "/w/./notes/0.md",
            "/w//notes/0.md",
            "/w/else/../notes/0.md",
        ] {
            tally.note(&wrote(same));
        }
        tally.note(&Effect::RoomEdited {
            path: String::from("/w/notes/1.md"),
            bytes: 1,
            replaced: 1,
        });
        tally.note(&job("j1-1", "make"));
        tally.note(&job("j1-2", "make test"));
        let ended = |exit| JobState::Ended {
            exit: Some(exit),
            signal: None,
            stopped: None,
        };
        tally.settle("j1-1", &ended(0));
        tally.settle("j1-2", &ended(2));
        tally.settle("j1-3", &ended(2));
        tally.note(&Effect::LibraryItem {
            name: String::from("a.md"),
            bytes: 1,
        });
        tally.note(&Effect::LibraryFolder {
            name: String::from("b"),
            files: 7,
            bytes: 1,
        });
        assert_eq!(
            tally.did(),
            Did {
                files: 29,
                commands: 2,
                commands_failed: 1,
                handed_over: 2,
                unrun: 0,
                more: false,
            }
        );
    }

    /// WO-073: a script changed since the last command that could have used
    /// it is counted, whatever the record had room for, and said on the wire
    /// only when there's one.
    #[test]
    fn a_script_changed_since_the_last_command_is_counted() {
        let words =
            |line: &[&str]| -> Vec<String> { line.iter().map(|word| (*word).to_owned()).collect() };
        let mut tally = Tally::default();
        tally.note(&wrote("/w/a.py"));
        tally.started(&words(&["python3", "a.py"]));
        let ran = serde_json::to_value(tally.did()).unwrap();
        assert!(ran.get("unrun").is_none(), "{ran}");
        tally.note(&wrote("/w/./a.py"));
        tally.note(&Effect::RoomEdited {
            path: String::from("/w/b.sh"),
            bytes: 1,
            replaced: 1,
        });
        tally.started(&words(&["git", "diff"]));
        let did = tally.did();
        assert_eq!((did.unrun, did.more), (2, false));
        let wire = serde_json::to_value(did).unwrap();
        assert_eq!(wire.get("unrun"), Some(&serde_json::json!(2)));
        assert_eq!(serde_json::from_value::<Did>(wire).unwrap(), did);
        for n in 0..crate::unrun::MAX_SCRIPTS {
            tally.note(&wrote(&format!("/w/{n}.py")));
        }
        assert_eq!((tally.did().unrun, tally.did().more), (256, true));
        tally.started(&words(&["make"]));
        assert_eq!((tally.did().unrun, tally.did().more), (0, false));
    }

    /// Two files whose paths part past what a record keeps of one are two,
    /// and what a run does first can't keep the rest from being counted.
    #[test]
    fn the_count_outlasts_the_records_bounds() {
        let mut tally = Tally::default();
        let mut record = RunRecord::new("run-abc");
        let mut note = |effect: Effect| {
            tally.note(&effect);
            record.note(0, effect);
        };
        for n in 0..MAX_ENTRIES {
            note(job(&format!("j1-{n}"), "true"));
        }
        let deep = "d/".repeat(MAX_NAME_BYTES);
        note(wrote(&format!("/w/{deep}a.md")));
        note(wrote(&format!("/w/{deep}b.md")));
        note(job("j2-1", "false"));
        tally.settle("j2-1", &JobState::Lost { why: String::new() });
        assert_eq!(record.more.get("room_wrote"), Some(&2), "none was kept");
        let did = tally.did();
        assert_eq!((did.files, did.commands_failed, did.more), (2, 1, false));
    }

    /// Past what it tells apart, a count says it's at least that.
    #[test]
    fn a_count_past_what_is_told_apart_says_so() {
        let most = u32::try_from(MAX_COUNTED).unwrap();
        let mut files = Tally::default();
        let mut commands = Tally::default();
        for n in 0..MAX_COUNTED {
            files.note(&wrote(&format!("/w/{n}")));
            commands.note(&job(&format!("j1-{n}"), "true"));
        }
        files.note(&wrote("/w/0"));
        assert_eq!((files.did().files, files.did().more), (most, false));
        assert_eq!(
            (commands.did().commands, commands.did().more),
            (most, false)
        );
        files.note(&wrote("/w/one-more"));
        assert_eq!((files.did().files, files.did().more), (most, true));
        commands.note(&job("j2-1", "false"));
        let did = commands.did();
        assert_eq!((did.commands, did.more), (most.saturating_add(1), true));
    }

    /// A subagent's effect is kept beside the run's own, in the order they
    /// happened and within the same bounds, marked as the subagent's. The
    /// run's own say nothing new, so a record kept before is read as it was.
    #[test]
    fn a_subagents_effect_is_marked() {
        let mut record = RunRecord::new("run-abc");
        record.note(1, wrote("a.md"));
        record.note_subagents(2, sent(&"x".repeat(MAX_TEXT_BYTES + 1)));
        record.note(3, wrote("b.md"));
        assert_eq!(
            record
                .entries
                .iter()
                .map(|entry| (entry.at, entry.subagent))
                .collect::<Vec<_>>(),
            [(1, false), (2, true), (3, false)]
        );
        assert_eq!(
            record.entries.get(1).map(|entry| entry.effect.clone()),
            Some(sent(&"x".repeat(MAX_TEXT_BYTES)))
        );
        let json = serde_json::to_string(&record).unwrap();
        assert_eq!(json.matches("\"subagent\":true").count(), 1, "{json}");
        assert_eq!(json.matches("subagent").count(), 1, "{json}");
        assert_eq!(serde_json::from_str::<RunRecord>(&json).unwrap(), record);
        while record.entries.len() < MAX_ENTRIES {
            record.note(4, wrote("c.md"));
        }
        record.note_subagents(5, wrote("past.md"));
        assert_eq!(record.more.get("room_wrote"), Some(&1));
    }

    #[test]
    fn strings_are_cut_to_their_bounds_at_a_character() {
        let long = "é".repeat(MAX_TEXT_BYTES); // two bytes each
        let mut record = RunRecord::new("run-abc");
        record.note(0, sent(&long));
        record.note(0, wrote(&"p".repeat(MAX_NAME_BYTES + 10)));
        record.note(
            0,
            Effect::MessageSent {
                channel: "c".repeat(MAX_NAME_BYTES + 1),
                outcome: Sent::Redacted,
                text: None,
            },
        );
        assert_eq!(
            effects(&record),
            [
                sent(&"é".repeat(MAX_TEXT_BYTES / 2)),
                wrote(&"p".repeat(MAX_NAME_BYTES)),
                Effect::MessageSent {
                    channel: "c".repeat(MAX_NAME_BYTES),
                    outcome: Sent::Redacted,
                    text: None,
                },
            ]
        );
        // A bound inside a character is moved back to its start; one at
        // the end cuts nothing.
        let mut odd = String::from("aé");
        cut(&mut odd, 2);
        assert_eq!(odd, "a");
        let mut exact = String::from("ab");
        cut(&mut exact, 2);
        assert_eq!(exact, "ab");
        let mut at_edge = String::from("abc");
        cut(&mut at_edge, 2);
        assert_eq!(at_edge, "ab");
    }

    #[test]
    fn past_its_entries_an_effect_is_counted_by_kind() {
        let mut record = RunRecord::new("run-abc");
        for at in 0..MAX_ENTRIES {
            record.note(
                i64::try_from(at).unwrap(),
                Effect::Refused {
                    tool: ToolUse::Network,
                },
            );
        }
        assert_eq!(record.entries.len(), MAX_ENTRIES);
        assert!(record.more.is_empty());
        record.note(
            99,
            Effect::Refused {
                tool: ToolUse::Network,
            },
        );
        record.note(
            99,
            Effect::Refused {
                tool: ToolUse::Network,
            },
        );
        record.note(99, sent("past"));
        assert_eq!(record.entries.len(), MAX_ENTRIES);
        assert_eq!(
            record.more,
            BTreeMap::from([
                (String::from("message_sent"), 1),
                (String::from("refused"), 2)
            ])
        );
        // The first kept are the first that happened.
        assert_eq!(record.entries.first().map(|entry| entry.at), Some(0));
        assert_eq!(record.entries.last().map(|entry| entry.at), Some(63));
    }

    #[test]
    fn past_its_bytes_an_effect_is_counted_by_kind() {
        let mut record = RunRecord::new("run-abc");
        let text = "x".repeat(MAX_TEXT_BYTES);
        let one = entry_bytes(&Entry {
            at: 0,
            subagent: false,
            effect: sent(&text),
        });
        let fit = MAX_RECORD_BYTES / one;
        assert!(fit < MAX_ENTRIES, "the byte bound is reached first");
        for _ in 0..fit {
            record.note(0, sent(&text));
        }
        assert_eq!((record.entries.len(), record.more.len()), (fit, 0));
        record.note(0, sent(&text));
        assert_eq!(record.entries.len(), fit);
        assert_eq!(record.more.get("message_sent"), Some(&1));
        assert_eq!(record.bytes(), fit * one);
        // One that still fits is kept after one that didn't.
        let small = Entry {
            at: 0,
            subagent: false,
            effect: Effect::Refused {
                tool: ToolUse::Vault,
            },
        };
        assert!(record.bytes() + entry_bytes(&small) <= MAX_RECORD_BYTES);
        record.note(
            0,
            Effect::Refused {
                tool: ToolUse::Vault,
            },
        );
        assert_eq!(record.entries.len(), fit + 1);
    }

    #[test]
    fn a_string_that_holds_a_secret_is_withheld_and_only_it() {
        let mut record = RunRecord::new("run-abc");
        record.note(0, sent("the key is hunter2"));
        record.note(0, wrote("hunter2.txt"));
        assert!(!record.withheld(), "nothing is until it's checked");
        record.note(
            0,
            Effect::LibraryItem {
                name: String::from("report.md"),
                bytes: 1,
            },
        );
        record.note(
            0,
            Effect::LibraryFolder {
                name: String::from("hunter2-folder"),
                files: 1,
                bytes: 1,
            },
        );
        record.note(
            0,
            Effect::RoomEdited {
                path: String::from("edit.md"),
                bytes: 1,
                replaced: 1,
            },
        );
        record.note(
            0,
            Effect::ApprovalUsed {
                tool: ToolUse::MessageSend,
            },
        );
        let mut asked = Vec::new();
        record.withhold(|text| {
            asked.push(text.to_owned());
            text.contains("hunter2")
        });
        assert!(record.withheld());
        assert_eq!(
            asked,
            [
                "local",
                "the key is hunter2",
                "hunter2.txt",
                "report.md",
                "hunter2-folder",
                "edit.md"
            ]
        );
        assert_eq!(
            effects(&record),
            [
                Effect::MessageSent {
                    channel: String::from("local"),
                    outcome: Sent::Sent,
                    text: Some(WITHHELD.to_owned()),
                },
                wrote(WITHHELD),
                Effect::LibraryItem {
                    name: String::from("report.md"),
                    bytes: 1
                },
                Effect::LibraryFolder {
                    name: WITHHELD.to_owned(),
                    files: 1,
                    bytes: 1
                },
                Effect::RoomEdited {
                    path: String::from("edit.md"),
                    bytes: 1,
                    replaced: 1
                },
                Effect::ApprovalUsed {
                    tool: ToolUse::MessageSend
                },
            ]
        );
    }

    #[test]
    fn it_reads_back_as_it_was_written_and_refuses_what_it_never_holds() {
        let mut record = RunRecord::new("run-abc");
        record.note(7, sent("hi"));
        record.note(
            8,
            Effect::ApprovalAsked {
                tool: ToolUse::MemoryPropose,
            },
        );
        record.note(
            9,
            Effect::ApprovalUsed {
                tool: ToolUse::MessageSend,
            },
        );
        record.spend = Spend {
            model_calls: 3,
            input_tokens: 100,
            output_tokens: 20,
        };
        let json = serde_json::to_string(&record).unwrap();
        assert!(json.contains(r#""kind":"message_sent""#), "{json}");
        assert_eq!(serde_json::from_str::<RunRecord>(&json).unwrap(), record);
        for unknown in [
            json.replace(r#""run":"#, r#""said":"x","run":"#),
            json.replace("message_sent", "money_moved"),
            json.replace(r#""at":7,"#, r#""at":7,"by":"agent","#),
        ] {
            assert!(
                serde_json::from_str::<RunRecord>(&unknown).is_err(),
                "{unknown}"
            );
        }
    }

    #[test]
    fn its_texts_are_every_string_kept_in_order() {
        let mut record = RunRecord::new("run-abc");
        assert_eq!(record.texts(), "");
        record.note(0, sent("hello"));
        record.note(
            0,
            Effect::MessageSent {
                channel: String::from("local"),
                outcome: Sent::Redacted,
                text: None,
            },
        );
        record.note(0, wrote("a.md"));
        record.note(
            0,
            Effect::RoomEdited {
                path: String::from("b.md"),
                bytes: 0,
                replaced: 1,
            },
        );
        record.note(
            0,
            Effect::LibraryItem {
                name: String::from("c.md"),
                bytes: 0,
            },
        );
        record.note(
            0,
            Effect::LibraryFolder {
                name: String::from("d"),
                files: 0,
                bytes: 0,
            },
        );
        record.note(
            0,
            Effect::Refused {
                tool: ToolUse::Network,
            },
        );
        assert_eq!(record.texts(), "local\nhello\nlocal\na.md\nb.md\nc.md\nd");
    }

    #[test]
    fn a_record_is_cut_from_its_end_and_counts_what_went() {
        let mut record = RunRecord::new("run-abc");
        record.note(0, sent("one"));
        record.note(1, wrote("two.md"));
        record.note(2, wrote("three.md"));
        let whole = record.bytes();
        let mut uncut = record.clone();
        uncut.cut_to(whole);
        assert_eq!(uncut, record, "a record within the bytes is left as it is");
        let first = entry_bytes(&Entry {
            at: 0,
            subagent: false,
            effect: sent("one"),
        });
        record.cut_to(first);
        assert_eq!(effects(&record), [sent("one")]);
        assert_eq!(
            record.more,
            BTreeMap::from([(String::from("room_wrote"), 2)])
        );
        record.cut_to(0);
        assert!(record.entries.is_empty());
        assert_eq!(
            record.more,
            BTreeMap::from([
                (String::from("message_sent"), 1),
                (String::from("room_wrote"), 2)
            ])
        );
        assert!(!record.is_empty(), "what went is still counted");
    }

    fn of(run: &str, names: &[&str]) -> RunRecord {
        let mut record = RunRecord::new(run);
        for name in names {
            record.note(0, wrote(name));
        }
        record
    }

    #[test]
    fn a_chain_is_fitted_newest_first_and_at_most_three() {
        let chain = [
            of("run-1", &["a.md"]),
            of("run-2", &["b.md"]),
            of("run-3", &["c.md"]),
            of("run-4", &["d.md"]),
        ];
        let roomy = fitted(&chain, MAX_RECORD_BYTES * 4);
        assert_eq!(
            roomy
                .iter()
                .map(|record| record.run.as_str())
                .collect::<Vec<_>>(),
            ["run-2", "run-3", "run-4"],
            "the three newest, oldest first"
        );
        assert_eq!(roomy.last(), chain.last());
        assert_eq!(
            carried_bytes(&roomy),
            roomy.iter().map(RunRecord::bytes).sum::<usize>()
        );
        // Room for one entry: the newest whole, and no older one.
        let one = of("run-4", &["d.md"]).bytes();
        assert_eq!(fitted(&chain, one), [of("run-4", &["d.md"])]);
        // No room at all: the newest is still given, cut, its effects counted.
        let none = fitted(&chain, 0);
        assert_eq!(none.len(), 1);
        assert_eq!(
            none.first().map(|record| record.run.as_str()),
            Some("run-4")
        );
        assert_eq!(none.first().map(|record| record.entries.len()), Some(0));
        assert_eq!(
            none.first()
                .and_then(|record| record.more.get("room_wrote").copied()),
            Some(1)
        );
        // An older one is given in part while it keeps an entry.
        let big = of("run-3", &["x.md", "y.md", "z.md"]);
        let partly = fitted(&[big, of("run-4", &["d.md"])], one * 3);
        assert_eq!(partly.len(), 2);
        assert_eq!(partly.first().map(|record| record.entries.len()), Some(2));
        assert!(carried_bytes(&partly) <= one * 3);
        // An older empty record, with nothing to cut, is given as it is.
        let empty = fitted(&[RunRecord::new("run-0"), of("run-4", &["d.md"])], one);
        assert_eq!(empty.len(), 2);
        assert_eq!(fitted(&[], 100), []);
    }

    #[test]
    fn the_budget_is_half_the_historys_room() {
        assert_eq!(carried_budget(24 * 1024), 12 * 1024);
        assert_eq!(carried_budget(0), 0);
        assert_eq!(carried_budget(3), 1);
    }

    #[test]
    fn every_kind_is_named() {
        let kinds = [
            sent("a").kind(),
            wrote("a").kind(),
            Effect::RoomEdited {
                path: String::new(),
                bytes: 0,
                replaced: 0,
            }
            .kind(),
            job("", "").kind(),
            Effect::LibraryItem {
                name: String::new(),
                bytes: 0,
            }
            .kind(),
            Effect::LibraryFolder {
                name: String::new(),
                files: 0,
                bytes: 0,
            }
            .kind(),
            Effect::ApprovalAsked {
                tool: ToolUse::Vault,
            }
            .kind(),
            Effect::ApprovalUsed {
                tool: ToolUse::Vault,
            }
            .kind(),
            Effect::Refused {
                tool: ToolUse::Vault,
            }
            .kind(),
        ];
        assert_eq!(
            kinds,
            [
                "message_sent",
                "room_wrote",
                "room_edited",
                "room_job",
                "library_item",
                "library_folder",
                "approval_asked",
                "approval_used",
                "refused"
            ]
        );
    }

    /// #1507: of what a run asked the owner, only what still waits is left,
    /// the newest of each tool, and nothing else goes.
    #[test]
    fn only_what_still_waits_is_told_as_asked() {
        let asked = |tool| Effect::ApprovalAsked { tool };
        let refused = Effect::Refused {
            tool: ToolUse::WebPage,
        };
        let mut record = RunRecord::new("run-1");
        record.note(1, asked(ToolUse::SchedulePropose));
        record.note(2, refused);
        record.note(3, asked(ToolUse::MemoryPropose));
        record.note(4, asked(ToolUse::SchedulePropose));
        record.more = [("approval_asked", 2), ("refused", 1)]
            .map(|(kind, more)| (kind.to_owned(), more))
            .into();
        let mut none = record.clone();
        let mut counted = record.clone();
        record.leave_open(|tool| tool.is_none_or(|tool| tool == ToolUse::SchedulePropose));
        let left = |record: &RunRecord| -> Vec<i64> {
            record.entries.iter().map(|entry| entry.at).collect()
        };
        assert_eq!(left(&record), [2, 4], "the newest of its kind");
        assert_eq!(record.more.len(), 2);
        none.leave_open(|_| false);
        assert_eq!(left(&none), [2]);
        assert_eq!(none.more.keys().collect::<Vec<_>>(), ["refused"]);
        counted.leave_open(|tool| tool.is_none());
        assert_eq!(left(&counted), [2]);
        assert_eq!(counted.more.len(), 2, "one of those counted may wait");
    }
}
