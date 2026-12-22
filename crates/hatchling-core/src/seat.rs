//! A background run's seat (WO-054): what a model step is given, how what it
//! hands back is checked, and what the gate records of it.
//!
//! A seat only proposes. It's given a [`Snapshot`] of the records the step
//! may read, each under a [`Handle`] with a fingerprint and an [`Origin`],
//! and it ends with one `finish` call whose JSON is the step's output:
//! [`Finish`], holding claims of the step's own type. Code does the rest:
//!
//! - **The schema.** The output must be exactly the step's type: an unknown
//!   field, a missing one or a wrong type is refused.
//! - **Every handle resolves.** Each claim cites where it came from, and each
//!   citation must name a record in the snapshot, its quoted words, if any,
//!   in that record's text. One that doesn't refuses the whole output: an
//!   invented id is a confused or steered model, and nothing of that output
//!   is applied (the threat model's rule). A step's other output stands by
//!   itself, a good first one when its repair is refused.
//! - **A mistake costs its own claim** (#792). A claim of the wrong shape is
//!   dropped, and the rest go on. With no grounded one left, the output is
//!   refused. What a dropped claim rests on is kept ([`Contested`]), so a
//!   claim beside it doesn't pass for what it contradicts.
//! - **One repair.** A refused output is answered once with every reason
//!   ([`Step`]); a second refusal ends the step with nothing more.
//! - **No change is a result**, said as such, never as an empty list.
//! - **Outside content applies nothing.** A claim whose every source is
//!   outside content (a page, tool output, someone else's words) is kept
//!   apart ([`Checked::outside_only`]): the loop's apply step queues it, or
//!   drops it, and never applies it.
//!
//! [`GateRecord`] is what the gate keeps of a step: counts and outcomes,
//! never text.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The longest a handle is.
pub const MAX_HANDLE_BYTES: usize = 512;

/// The most claims one output may make.
pub const MAX_CLAIMS: usize = 64;

/// The most citations one claim may make.
pub const MAX_CITATIONS: usize = 8;

/// The longest a quoted span is.
pub const MAX_QUOTE_BYTES: usize = 1024;

/// The most reasons a refusal says, so the repair turn stays small.
pub const MAX_REASONS: usize = 16;

/// The most records a seat is given.
pub const MAX_RECORDS: usize = 256;

/// The longest a record's text is.
pub const MAX_RECORD_BYTES: usize = 16_384;

/// The longest a seat's prompt or assignment is.
pub const MAX_BRIEF_BYTES: usize = 32_768;

/// The most a seat's ending is once its cell prints it, its newline
/// included (#804): within a run's output bound, which the broker holds
/// to at least this.
pub const MAX_ENDED_BYTES: usize = 16 * 1024;

/// The most an [`Ended::Finished`] line adds to its output: its tag, its
/// fields' names and values, and its newline.
const FINISHED_WRAPPING_BYTES: usize = 256;

/// The longest an output is (#804).
///
/// An output that passes [`check`] is a JSON text, and printed inside its
/// ending it at most doubles: only `"`,
/// `\` and the whitespace between tokens are escaped there, each in two
/// bytes. So any output this long fits [`MAX_ENDED_BYTES`] printed.
pub const MAX_OUTPUT_BYTES: usize = (MAX_ENDED_BYTES - FINISHED_WRAPPING_BYTES) / 2;

/// The longest one reason of a refused step is, as its ending prints it.
pub const MAX_REASON_BYTES: usize = 512;

/// Where a claim came from: a record the step was given.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Handle {
    /// A message, in a conversation: `message:<conversation>/<id>`.
    Message {
        /// The conversation.
        conversation: String,
        /// The message.
        id: String,
    },
    /// A memory item: `memory:<id>`.
    Memory(String),
    /// A goal: `goal:<id>`.
    Goal(String),
    /// A run: `run:<id>`.
    Run(String),
    /// A file: `file:<path>`.
    File(String),
}

/// Why a handle isn't one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum HandleError {
    /// Over [`MAX_HANDLE_BYTES`].
    #[error("longer than {MAX_HANDLE_BYTES} bytes")]
    TooLong,
    /// Not `kind:id` with a kind this knows.
    #[error("not message:, memory:, goal:, run: or file: and an id")]
    UnknownKind,
    /// An empty id, or one with whitespace or a control character.
    #[error("an empty id, or one with a space or a control character")]
    BadId,
}

/// Whether `id` can be an id: not empty, and no whitespace or control
/// character, so a handle reads back as itself.
fn plain(id: &str) -> bool {
    !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl FromStr for Handle {
    type Err = HandleError;

    fn from_str(said: &str) -> Result<Self, HandleError> {
        if said.len() > MAX_HANDLE_BYTES {
            return Err(HandleError::TooLong);
        }
        let (kind, rest) = said.split_once(':').ok_or(HandleError::UnknownKind)?;
        let id = |id: &str| {
            if plain(id) {
                Ok(id.to_owned())
            } else {
                Err(HandleError::BadId)
            }
        };
        match kind {
            "message" => {
                let (conversation, message) = rest.split_once('/').ok_or(HandleError::BadId)?;
                Ok(Self::Message {
                    conversation: id(conversation)?,
                    id: id(message)?,
                })
            }
            "memory" => Ok(Self::Memory(id(rest)?)),
            "goal" => Ok(Self::Goal(id(rest)?)),
            "run" => Ok(Self::Run(id(rest)?)),
            "file" => Ok(Self::File(id(rest)?)),
            _ => Err(HandleError::UnknownKind),
        }
    }
}

impl fmt::Display for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message { conversation, id } => write!(f, "message:{conversation}/{id}"),
            Self::Memory(id) => write!(f, "memory:{id}"),
            Self::Goal(id) => write!(f, "goal:{id}"),
            Self::Run(id) => write!(f, "run:{id}"),
            Self::File(path) => write!(f, "file:{path}"),
        }
    }
}

/// Whose words a record is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// The owner's own words.
    Owner,
    /// The agent's.
    Agent,
    /// Outside content: a page, tool output, someone else's message.
    Outside,
}

/// One record a step may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Where it is.
    pub handle: Handle,
    /// Its fingerprint as the snapshot took it, which apply rechecks.
    pub fingerprint: String,
    /// Whose words it is.
    pub origin: Origin,
    /// What it says.
    pub text: String,
}

/// The records a step may read, taken at the run's start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    records: BTreeMap<Handle, Record>,
}

/// A snapshot with two records under one handle.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("two records under {0}")]
pub struct Duplicate(pub Handle);

impl Snapshot {
    /// The snapshot of `records`.
    ///
    /// # Errors
    ///
    /// [`Duplicate`] when two share a handle.
    pub fn new(records: impl IntoIterator<Item = Record>) -> Result<Self, Duplicate> {
        let mut kept = BTreeMap::new();
        for record in records {
            let handle = record.handle.clone();
            if kept.insert(handle.clone(), record).is_some() {
                return Err(Duplicate(handle));
            }
        }
        Ok(Self { records: kept })
    }

    /// Every record, by handle.
    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.records.values()
    }

    /// The record under `handle`, if the step was given it.
    #[must_use]
    pub fn get(&self, handle: &Handle) -> Option<&Record> {
        self.records.get(handle)
    }

    /// Whether `said` names a message of the owner's own words: not one
    /// that's outside content, nor a memory they approved, which isn't
    /// something they said since.
    #[must_use]
    pub fn is_owners_message(&self, said: &str) -> bool {
        said.parse::<Handle>()
            .ok()
            .filter(|handle| matches!(handle, Handle::Message { .. }))
            .and_then(|handle| self.get(&handle))
            .is_some_and(|record| record.origin == Origin::Owner)
    }

    /// The record `said` names.
    ///
    /// # Errors
    ///
    /// A [`Fault`] of `rule` that refuses the whole output: it isn't a
    /// handle, or the step wasn't given it.
    pub fn named(&self, said: &str, rule: &'static str) -> Result<&Record, Fault> {
        let handle: Handle = said
            .parse()
            .map_err(|error| Fault::forged(rule, format!("{said:?} isn't a handle: {error}")))?;
        self.get(&handle).ok_or_else(|| {
            Fault::forged(
                rule,
                format!("{handle} isn't among the records you were given"),
            )
        })
    }

    /// Where `cited` came from, or why it can't be said to.
    fn origin_of(&self, cited: &Cited) -> Result<Origin, Fault> {
        let record = self.named(&cited.handle, CITES_RESOLVE)?;
        if let Some(quote) = &cited.quote {
            let handle = &record.handle;
            if quote.trim().is_empty() || !plain_text(&record.text).contains(&plain_text(quote)) {
                return Err(Fault::forged(
                    QUOTE_VERBATIM,
                    format!("{handle} doesn't say what's quoted from it"),
                ));
            }
            if quote.len() > MAX_QUOTE_BYTES {
                return Err(Fault::mistake(
                    QUOTE_VERBATIM,
                    format!("the quote from {handle} is over {MAX_QUOTE_BYTES} bytes"),
                ));
            }
        }
        Ok(record.origin)
    }
}

/// `text` as a quote is compared with its record (#792): each run of
/// whitespace one space, and curly quotes, apostrophes and dashes plain.
/// Small models change these as they copy, and never a word by it.
fn plain_text(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            c if c.is_whitespace() => {
                if !plain.ends_with(' ') {
                    plain.push(' ');
                }
            }
            '\u{2018}'..='\u{201B}' => plain.push('\''),
            '\u{201C}'..='\u{201F}' => plain.push('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => plain.push('-'),
            c => plain.push(c),
        }
    }
    plain
}

/// What the broker hands a seat's cell: its prompt, its assignment, and
/// the records it may read. Nothing else reaches it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Packet {
    /// The step's system prompt: the seat's rules and its loop's sections.
    pub prompt: String,
    /// What this step is to do, and the shape of its claims.
    pub assignment: String,
    /// The records it may read.
    pub records: Vec<PacketRecord>,
}

/// One record as a packet carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PacketRecord {
    /// Its handle, as text.
    pub handle: String,
    /// Its fingerprint.
    pub fingerprint: String,
    /// Whose words it is.
    pub origin: Origin,
    /// What it says.
    pub text: String,
}

/// Why a packet can't be a seat's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PacketError {
    /// Over a bound.
    #[error("over a bound: {0}")]
    TooBig(&'static str),
    /// A record's handle isn't one.
    #[error("{handle:?} isn't a handle: {error}")]
    Handle {
        /// What it said.
        handle: String,
        /// Why.
        error: HandleError,
    },
    /// Two records under one handle.
    #[error(transparent)]
    Duplicate(#[from] Duplicate),
    /// One of its environment variables isn't set.
    #[error("{0} isn't set")]
    Missing(&'static str),
    /// Its records aren't records.
    #[error("its records can't be read: {0}")]
    Malformed(String),
    /// A string holds a NUL, which no environment string can.
    #[error("{0} holds a NUL")]
    Nul(&'static str),
}

/// The environment variable a seat's cell reads its prompt from.
pub const ENV_PROMPT: &str = "HATCHLING_SEAT_PROMPT";
/// Its assignment's.
pub const ENV_ASSIGNMENT: &str = "HATCHLING_SEAT_ASSIGNMENT";
/// Its records', as a JSON array.
pub const ENV_RECORDS: &str = "HATCHLING_SEAT_RECORDS";

/// The most one environment string holds on Linux: 32 pages, its name,
/// `=`, its value and the NUL that ends it.
pub const MAX_ENV_STRING_BYTES: usize = 131_072;

impl Packet {
    /// The snapshot its records make.
    ///
    /// # Errors
    ///
    /// [`PacketError`] when it breaks a bound, a handle isn't one, or two
    /// records share one.
    pub fn snapshot(&self) -> Result<Snapshot, PacketError> {
        if self.prompt.len() > MAX_BRIEF_BYTES || self.assignment.len() > MAX_BRIEF_BYTES {
            return Err(PacketError::TooBig("the prompt or the assignment"));
        }
        if self.records.len() > MAX_RECORDS {
            return Err(PacketError::TooBig("the records"));
        }
        let mut records = Vec::with_capacity(self.records.len());
        for record in &self.records {
            if record.text.len() > MAX_RECORD_BYTES {
                return Err(PacketError::TooBig("a record's text"));
            }
            let handle = record.handle.parse().map_err(|error| PacketError::Handle {
                handle: record.handle.clone(),
                error,
            })?;
            records.push(Record {
                handle,
                fingerprint: record.fingerprint.clone(),
                origin: record.origin,
                text: record.text.clone(),
            });
        }
        Ok(Snapshot::new(records)?)
    }

    /// The packet as its cell's environment: the prompt, the assignment
    /// and the records as JSON, one string each.
    ///
    /// # Errors
    ///
    /// [`PacketError::TooBig`] naming the variable that wouldn't fit in one
    /// environment string, or [`PacketError::Nul`] naming one that holds a
    /// NUL. Either would fail the cell's start.
    pub fn env(&self) -> Result<[(&'static str, String); 3], PacketError> {
        let records = serde_json::to_string(&self.records)
            .map_err(|error| PacketError::Malformed(error.to_string()))?;
        let env = [
            (ENV_PROMPT, self.prompt.clone()),
            (ENV_ASSIGNMENT, self.assignment.clone()),
            (ENV_RECORDS, records),
        ];
        for (name, value) in &env {
            if name.len() + value.len() + 2 > MAX_ENV_STRING_BYTES {
                return Err(PacketError::TooBig(name));
            }
            if value.contains('\0') {
                return Err(PacketError::Nul(name));
            }
        }
        Ok(env)
    }

    /// The packet in a cell's environment, each variable read with `get`.
    ///
    /// # Errors
    ///
    /// [`PacketError::Missing`] for a variable that isn't set,
    /// [`PacketError::Malformed`] for records that aren't, and whatever
    /// [`Packet::snapshot`] refuses.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Self, PacketError> {
        let read = |name: &'static str| get(name).ok_or(PacketError::Missing(name));
        let records = serde_json::from_str(&read(ENV_RECORDS)?)
            .map_err(|error| PacketError::Malformed(error.to_string()))?;
        let packet = Self {
            prompt: read(ENV_PROMPT)?,
            assignment: read(ENV_ASSIGNMENT)?,
            records,
        };
        packet.snapshot()?;
        Ok(packet)
    }
}

/// What a step did before it ended, as its cell says: a count and rules'
/// names, never text. For the broker's record only: nothing is decided on it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trail {
    /// How many of its records it read, each counted once (#801).
    #[serde(default)]
    pub read: usize,
    /// The rules broken by the one output it handed back that isn't in how
    /// it ended, by name (#792).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
}

impl Trail {
    /// Those rules, only ones known here.
    #[must_use]
    pub fn broke(&self) -> Broke {
        Broke::named(self.refused.iter().map(String::as_str))
    }
}

/// How a seat's step ended, as its cell prints it on stdout: the broker
/// checks a finished output again before anything is applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ending", rename_all = "snake_case", deny_unknown_fields)]
pub enum Ended {
    /// It handed back an output its cell's check passed.
    Finished {
        /// The output, as `finish` was given it.
        output: String,
        /// Whether it took its one repair.
        repaired: bool,
        /// What it did before: none when its cell doesn't say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trail: Option<Trail>,
    },
    /// Refused twice, with the second refusal's reasons: nothing.
    Failed {
        /// Why.
        reasons: Vec<String>,
        /// What it did before: none when its cell doesn't say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trail: Option<Trail>,
    },
    /// It never handed anything back that passed its check.
    Unfinished {
        /// What it did before: none when its cell doesn't say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trail: Option<Trail>,
    },
}

impl Ended {
    /// What the step did before it ended, when its cell says.
    #[must_use]
    pub const fn trail(&self) -> Option<&Trail> {
        match self {
            Self::Finished { trail, .. }
            | Self::Failed { trail, .. }
            | Self::Unfinished { trail } => trail.as_ref(),
        }
    }

    /// A step refused twice, for `reasons`, having left `trail`, fitted to
    /// [`MAX_ENDED_BYTES`] printed (#804): each reason cut to
    /// [`MAX_REASON_BYTES`], at a character, and the last let go until the
    /// line fits. A reason may quote what it was given, and a control
    /// character there prints in six bytes, so the line is measured, not
    /// guessed.
    #[must_use]
    pub fn failed(reasons: Vec<String>, trail: Option<Trail>) -> Self {
        let mut reasons: Vec<String> = reasons
            .into_iter()
            .take(MAX_REASONS)
            .map(|mut reason| {
                // The last character boundary within the bound: 0 is one.
                let at = (0..=reason.len().min(MAX_REASON_BYTES))
                    .rev()
                    .find(|&at| reason.is_char_boundary(at))
                    .unwrap_or(0);
                reason.truncate(at);
                reason
            })
            .collect();
        // A trail too long by itself goes first: it's for the record alone,
        // and no reason let go would make room for it.
        let trail = trail.filter(|trail| Self::failed_bytes(&[], Some(trail)) <= MAX_ENDED_BYTES);
        while Self::failed_bytes(&reasons, trail.as_ref()) > MAX_ENDED_BYTES {
            if reasons.pop().is_none() {
                break;
            }
        }
        Self::Failed { reasons, trail }
    }

    /// How many bytes a step refused for `reasons`, with `trail`, is printed.
    fn failed_bytes(reasons: &[String], trail: Option<&Trail>) -> usize {
        Self::Failed {
            reasons: reasons.to_vec(),
            trail: trail.cloned(),
        }
        .printed_bytes()
    }

    /// How many bytes this is printed, its newline included: what its
    /// cell writes on stdout.
    #[must_use]
    pub fn printed_bytes(&self) -> usize {
        serde_json::to_string(self).map_or(usize::MAX, |line| line.len().saturating_add(1))
    }
}

/// A citation: a handle, and the words quoted from its record, if any.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cited {
    /// The record's handle.
    pub handle: String,
    /// Words its text holds: compared with it but for spacing, and curly
    /// or plain quotes and dashes.
    #[serde(default)]
    pub quote: Option<String>,
}

/// What's wrong with one claim: the rule it breaks, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// The rule, one of [`RULES`].
    pub rule: &'static str,
    /// How, as the repair turn is told.
    pub how: String,
    /// It names a record the step wasn't given, or words a record doesn't
    /// say, or is so misshapen that what it names can't be read: the whole
    /// output is refused, not this claim alone.
    pub forged: bool,
}

impl Fault {
    /// A mistake in one claim, which costs that claim.
    #[must_use]
    pub const fn mistake(rule: &'static str, how: String) -> Self {
        Self {
            rule,
            how,
            forged: false,
        }
    }

    /// An invented record or quote, which costs the whole output.
    #[must_use]
    pub const fn forged(rule: &'static str, how: String) -> Self {
        Self {
            rule,
            how,
            forged: true,
        }
    }
}

/// A step's own kind of claim: what it proposes, and where it came from.
pub trait Claim: DeserializeOwned {
    /// Its fields that name records by handle, one or a list, beside what
    /// it cites. They're looked at even in a claim that doesn't read, so
    /// a mistake beside an invented id doesn't hide it.
    const TARGETS: &'static [(&'static str, &'static str)] = &[];

    /// Whether `said`, a claim let go for a mistake, may have meant to
    /// change what's kept already: a claim beside it that rests on the same
    /// records may contradict what it left as it was (#852).
    #[must_use]
    fn contests(said: &serde_json::Value) -> bool {
        let _ = said;
        true
    }

    /// Whether `said`, a claim let go that [`Self::contests`], may say that
    /// what's kept is no longer so.
    #[must_use]
    fn corrects(said: &serde_json::Value) -> bool {
        let _ = said;
        true
    }

    /// What it cites.
    fn cites(&self) -> &[Cited];

    /// What its own kind needs of it, past its citations.
    ///
    /// # Errors
    ///
    /// The [`Fault`] in it.
    fn shaped(&self, snapshot: &Snapshot) -> Result<(), Fault> {
        let _ = snapshot;
        Ok(())
    }
}

/// What a step's `finish` hands back: its claims, or that there's nothing
/// to change.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish<C> {
    /// What it proposes.
    #[serde(default = "Vec::new")]
    pub claims: Vec<C>,
    /// Nothing to change: said, not left as an empty list.
    #[serde(default)]
    pub no_change: bool,
}

/// An output as checked: its claims by how they're sourced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked<C> {
    /// Claims with a source in the owner's or the agent's own words.
    pub grounded: Vec<C>,
    /// Claims whose every source is outside content: never applied.
    pub outside_only: Vec<C>,
    /// The step said there's nothing to change.
    pub no_change: bool,
    /// The rules each claim let go for a mistake broke (#792).
    pub dropped: Vec<Broke>,
    /// Why each was let go, as the repair turn is told. It may quote the
    /// output, so it's never logged.
    pub mistakes: Vec<String>,
    /// What those that may have changed something cited.
    pub contested: Contested,
}

/// What the claims let go for a mistake cited, those that may have meant to
/// change what's kept ([`Claim::contests`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contested {
    /// The handles they cited.
    pub handles: BTreeSet<String>,
    /// One of them doesn't say which of the owner's messages it rests on:
    /// it may be any.
    pub unsaid: bool,
}

impl Contested {
    /// Notes the `handles` a claim let go cited, of `snapshot`'s records.
    ///
    /// One that `corrects` what's kept is about something the owner said.
    /// Citing none of their messages, as one that names only the memory it
    /// corrects, it doesn't say which.
    pub fn note(&mut self, handles: BTreeSet<String>, corrects: bool, snapshot: &Snapshot) {
        let owners = handles
            .iter()
            .any(|handle| snapshot.is_owners_message(handle));
        self.unsaid |= handles.is_empty() || (corrects && !owners);
        self.handles.extend(handles);
    }
}

/// The handles `said`, a claim that may not read as one, cites. One cited in
/// another shape has refused the whole output already.
fn cited_in(said: &serde_json::Value) -> BTreeSet<String> {
    let cites = said.get("cites").and_then(serde_json::Value::as_array);
    cites
        .into_iter()
        .flatten()
        .filter_map(|cited| cited.get("handle")?.as_str())
        .map(str::to_owned)
        .collect()
}

/// Why an output was refused: every reason, as the repair turn says them,
/// each starting with the name of the rule it breaks ([`named`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub Vec<String>);

/// The rule that the whole output is at most [`MAX_OUTPUT_BYTES`].
pub const OUTPUT_FITS: &str = "output_fits";
/// The rule that the output is the step's schema.
pub const SCHEMA: &str = "schema";
/// The rule of claims, or no change: one of the two.
pub const CLAIMS_OR_NO_CHANGE: &str = "claims_or_no_change";
/// The rule of at most [`MAX_CLAIMS`] claims.
pub const MOST_CLAIMS: &str = "most_claims";
/// The rule that each claim cites at least one record, at most
/// [`MAX_CITATIONS`].
pub const CITES: &str = "cites";
/// The rule that each cited handle is a record the seat was given.
pub const CITES_RESOLVE: &str = "cites_resolve";
/// The rule that a quote is its record's own words, spacing and the form
/// of quotes and dashes aside.
pub const QUOTE_VERBATIM: &str = "quote_verbatim";

/// Every rule a seat's output is checked against, by name (#845).
///
/// These, and the step's own claims' ([`crate::memory_loop::Rule::name`]).
/// A refusal says which it broke by these alone, never its reasons' text,
/// which can quote what the model wrote.
pub const RULES: [&str; 10] = [
    OUTPUT_FITS,
    SCHEMA,
    CLAIMS_OR_NO_CHANGE,
    MOST_CLAIMS,
    CITES,
    CITES_RESOLVE,
    QUOTE_VERBATIM,
    "merge_shape",
    "targets_memories",
    "words_fit",
];

/// `reason`, as breaking the rule named `rule`: what the repair turn is
/// told, and what [`Broke::of`] reads the rule from.
#[must_use]
pub fn named(rule: &str, reason: &str) -> String {
    format!("{rule}: {reason}")
}

/// Which of [`RULES`] a refusal's reasons broke, and whether any named
/// none of them: what's said of a refused output, without its text (#845).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Broke {
    rules: u16,
    unknown: bool,
}

impl Broke {
    /// The rules `reasons` name, each by the name it starts with.
    #[must_use]
    pub fn of(reasons: &[String]) -> Self {
        Self::named(
            reasons
                .iter()
                .map(|reason| reason.split_once(": ").map_or("", |(name, _)| name)),
        )
    }

    /// The rules in `names`, one that isn't a rule's as unknown.
    #[must_use]
    pub fn named<'n>(names: impl IntoIterator<Item = &'n str>) -> Self {
        names.into_iter().fold(Self::default(), |mut broke, name| {
            match RULES.iter().position(|rule| *rule == name) {
                Some(at) => broke.rules |= 1_u16 << at,
                None => broke.unknown = true,
            }
            broke
        })
    }

    /// Its rules' names, in [`RULES`]' order, then `unknown` when a reason
    /// named none of them.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        RULES
            .iter()
            .enumerate()
            .filter(move |(at, _)| self.rules & (1_u16 << at) != 0)
            .map(|(_, name)| *name)
            .chain(self.unknown.then_some("unknown"))
    }
}

impl fmt::Display for Broke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.names().collect();
        f.write_str(&names.join(", "))
    }
}

/// How often each rule was broken, by name, across a loop's runs (#792).
///
/// One is added for each rule a refused output broke, and each rule a
/// dropped claim did, so a rule that costs more than it saves shows as a
/// number. Never text: the names are [`RULES`]' alone, and `unknown`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Refusals(BTreeMap<String, u64>);

impl Refusals {
    /// Whether none was counted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Counts one of each rule in `broke`.
    pub fn add(&mut self, broke: Broke) {
        for name in broke.names() {
            let count = self.0.entry(name.to_owned()).or_default();
            *count = count.saturating_add(1);
        }
    }

    /// Adds what `other` counted.
    pub fn add_all(&mut self, other: &Self) {
        for (name, more) in &other.0 {
            let count = self.0.entry(name.clone()).or_default();
            *count = count.saturating_add(*more);
        }
    }

    /// How often the rule named `name` was broken.
    #[must_use]
    pub fn of(&self, name: &str) -> u64 {
        self.0.get(name).copied().unwrap_or_default()
    }
}

impl fmt::Display for Refusals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Only names known here: a kept file is read, not believed.
        let said: Vec<String> = RULES
            .iter()
            .chain(&["unknown"])
            .map(|name| (name, self.of(name)))
            .filter(|(_, count)| *count > 0)
            .map(|(name, count)| format!("{name} {count}"))
            .collect();
        f.write_str(&said.join(", "))
    }
}

/// Every fault of a claim that doesn't read as one: `error`, each record it
/// invents all the same, and each place it names one in that isn't in its
/// shape, where an invented one could go unseen.
fn unread<C: Claim>(
    said: &serde_json::Value,
    error: &serde_json::Error,
    snapshot: &Snapshot,
) -> Vec<Fault> {
    let misshapen = |field: &str| {
        Fault::forged(
            SCHEMA,
            format!("{field} isn't in its shape, so what it names can't be checked"),
        )
    };
    let mut faults = vec![Fault::mistake(
        SCHEMA,
        format!("isn't the step's schema: {error}"),
    )];
    if let Some(cites) = said.get("cites") {
        match Vec::<Cited>::deserialize(cites) {
            Ok(cites) => faults.extend(
                cites
                    .iter()
                    .filter_map(|cited| snapshot.origin_of(cited).err()),
            ),
            Err(_) => faults.push(misshapen("cites")),
        }
    }
    for (field, rule) in C::TARGETS {
        let named: Option<Vec<&str>> = match said.get(*field) {
            None => continue,
            Some(serde_json::Value::Array(many)) => {
                many.iter().map(serde_json::Value::as_str).collect()
            }
            Some(one) => one.as_str().map(|one| vec![one]),
        };
        match named {
            Some(named) => faults.extend(
                named
                    .into_iter()
                    .filter_map(|said| snapshot.named(said, rule).err()),
            ),
            None => faults.push(misshapen(field)),
        }
    }
    faults
}

/// `said` as a claim, and whether its every source is outside content.
///
/// # Errors
///
/// Every [`Fault`] in it.
fn read_claim<C: Claim>(
    said: &serde_json::Value,
    snapshot: &Snapshot,
) -> Result<(C, bool), Vec<Fault>> {
    let claim = C::deserialize(said).map_err(|error| unread::<C>(said, &error, snapshot))?;
    let cites = claim.cites();
    let mut faults = Vec::new();
    if cites.is_empty() {
        faults.push(Fault::mistake(CITES, String::from("cites nothing")));
    }
    if cites.len() > MAX_CITATIONS {
        faults.push(Fault::mistake(
            CITES,
            format!("cites more than {MAX_CITATIONS}"),
        ));
    }
    let mut outside_only = true;
    for cited in cites {
        match snapshot.origin_of(cited) {
            Ok(origin) => outside_only &= origin == Origin::Outside,
            Err(fault) => faults.push(fault),
        }
    }
    faults.extend(claim.shaped(snapshot).err());
    if faults.is_empty() {
        Ok((claim, outside_only))
    } else {
        Err(faults)
    }
}

/// Checks `output`, a `finish` call's JSON, against the step's claim type
/// and `snapshot`.
///
/// A claim with only a mistake in it is dropped, and the rest pass (#792)
/// when one of them has a source in the owner's or the agent's words.
///
/// # Errors
///
/// [`Refused`], with every reason, what refuses the whole first: when it
/// isn't the step's schema, breaks a bound, says both or neither of claims
/// and no change, cites or names anything that doesn't resolve or can't be
/// read, or has mistakes and no good claim beside them.
pub fn check<C: Claim>(output: &str, snapshot: &Snapshot) -> Result<Checked<C>, Refused> {
    let mut reasons = Vec::new();
    // Past it, its cell couldn't print it whole (#804): said with the rest.
    if output.len() > MAX_OUTPUT_BYTES {
        reasons.push(named(
            OUTPUT_FITS,
            &format!(
                "the output is {} bytes, more than {MAX_OUTPUT_BYTES}: hand back fewer claims, or shorter ones",
                output.len()
            ),
        ));
    }
    // Strictly: a claim is read apart, and then its repeated keys are gone.
    let read = crate::strict_json::check(output.as_bytes())
        .and_then(|()| serde_json::from_str::<Finish<serde_json::Value>>(output));
    let finish = match read {
        Ok(finish) => finish,
        Err(error) => {
            reasons.push(named(
                SCHEMA,
                &format!("the output isn't the step's schema: {error}"),
            ));
            return Err(Refused(reasons));
        }
    };
    if finish.no_change && !finish.claims.is_empty() {
        reasons.push(named(
            CLAIMS_OR_NO_CHANGE,
            "no_change says there's nothing, yet there are claims",
        ));
    }
    if !finish.no_change && finish.claims.is_empty() {
        reasons.push(named(
            CLAIMS_OR_NO_CHANGE,
            "no claims: say no_change when there's nothing to change",
        ));
    }
    if finish.claims.len() > MAX_CLAIMS {
        reasons.push(named(
            MOST_CLAIMS,
            &format!("more than {MAX_CLAIMS} claims"),
        ));
    }
    let mut checked = Checked {
        grounded: Vec::new(),
        outside_only: Vec::new(),
        no_change: finish.no_change,
        dropped: Vec::new(),
        mistakes: Vec::new(),
        contested: Contested::default(),
    };
    for (at, said) in finish.claims.into_iter().enumerate() {
        match read_claim::<C>(&said, snapshot) {
            Ok((claim, true)) => checked.outside_only.push(claim),
            Ok((claim, false)) => checked.grounded.push(claim),
            Err(faults) => {
                for fault in &faults {
                    let reason = named(fault.rule, &format!("claim {at}: {}", fault.how));
                    if fault.forged {
                        reasons.push(reason);
                    } else {
                        checked.mistakes.push(reason);
                    }
                }
                if C::contests(&said) {
                    let corrects = C::corrects(&said);
                    checked.contested.note(cited_in(&said), corrects, snapshot);
                }
                checked
                    .dropped
                    .push(Broke::named(faults.iter().map(|fault| fault.rule)));
            }
        }
    }
    // Beside a mistake, one that would never be applied isn't a good one.
    let none_left = !checked.dropped.is_empty() && checked.grounded.is_empty();
    if reasons.is_empty() && !none_left {
        checked.mistakes.truncate(MAX_REASONS);
        return Ok(checked);
    }
    reasons.append(&mut checked.mistakes);
    reasons.truncate(MAX_REASONS);
    Err(Refused(reasons))
}

/// Where a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Attempt {
    /// Its first output.
    #[default]
    First,
    /// Its one repair.
    Repair,
}

/// What comes of an output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict<C> {
    /// Checked: the step is done.
    Done(Checked<C>),
    /// Refused the first time: the seat is answered with these reasons,
    /// once.
    Repair(Vec<String>),
    /// Refused again: the step ends with nothing.
    Failed(Vec<String>),
}

/// One seat step: its first output, and at most one repair.
///
/// An output with a good claim is done here. The cell's own step first
/// tells the model of the claims let go, when its repair is unused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Step {
    attempt: Attempt,
}

impl Step {
    /// A step that has had no output yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            attempt: Attempt::First,
        }
    }

    /// Where it is.
    #[must_use]
    pub const fn attempt(&self) -> Attempt {
        self.attempt
    }

    /// What comes of `output`, checked against `snapshot`.
    pub fn take<C: Claim>(&mut self, output: &str, snapshot: &Snapshot) -> Verdict<C> {
        match (check(output, snapshot), self.attempt) {
            (Ok(checked), _) => Verdict::Done(checked),
            (Err(Refused(reasons)), Attempt::First) => {
                self.attempt = Attempt::Repair;
                Verdict::Repair(reasons)
            }
            (Err(Refused(reasons)), Attempt::Repair) => Verdict::Failed(reasons),
        }
    }
}

/// How a step ended, as the gate keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateOutcome {
    /// It proposed claims.
    Proposed,
    /// Nothing to change.
    NoChange,
    /// Refused twice: nothing.
    Failed,
}

/// What the gate keeps of one step: counts and outcomes, never text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRecord {
    /// How it ended.
    pub outcome: GateOutcome,
    /// Whether it took its repair.
    pub repaired: bool,
    /// Its claims with a source in the owner's or the agent's words.
    pub grounded: usize,
    /// Its claims sourced only from outside content.
    pub outside_only: usize,
    /// Its claims dropped for a mistake in them.
    pub dropped: usize,
    /// The rules its last refusal named, and its dropped claims broke.
    pub refusals: Refusals,
}

impl GateRecord {
    /// The record of a step that ended in `verdict`, after `attempt`.
    /// `None` while it's still owed its repair.
    #[must_use]
    pub fn of<C>(verdict: &Verdict<C>, attempt: Attempt) -> Option<Self> {
        let repaired = attempt == Attempt::Repair;
        let mut refusals = Refusals::default();
        match verdict {
            Verdict::Repair(_) => None,
            Verdict::Failed(reasons) => {
                refusals.add(Broke::of(reasons));
                Some(Self {
                    outcome: GateOutcome::Failed,
                    repaired,
                    grounded: 0,
                    outside_only: 0,
                    dropped: 0,
                    refusals,
                })
            }
            Verdict::Done(checked) => {
                for broke in &checked.dropped {
                    refusals.add(*broke);
                }
                Some(Self {
                    outcome: if checked.no_change {
                        GateOutcome::NoChange
                    } else {
                        GateOutcome::Proposed
                    },
                    repaired,
                    grounded: checked.grounded.len(),
                    outside_only: checked.outside_only.len(),
                    dropped: checked.dropped.len(),
                    refusals,
                })
            }
        }
    }
}

#[cfg(test)]
#[path = "seat_tests.rs"]
mod tests;
