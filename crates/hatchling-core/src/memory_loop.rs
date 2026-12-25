//! The memory loop's claims (WO-058), and the checks they pass.
//!
//! What the loop's seat may propose about the owner's memory, checked
//! before the broker decides what's applied, what waits for the owner,
//! and what's dropped.
//!
//! Four claims, each citing the records it came from:
//! - **merge:** memories saying the same thing become one. It names the
//!   memory whose words stay, never new words, so a merge can't reword.
//! - **correct:** a memory the owner's later words contradict, and what's
//!   true now.
//! - **check:** a memory that may no longer be so, put to the owner.
//! - **keep:** something durable the owner said that no memory holds.
//!
//! Beside them, an answer for each of the owner's messages
//! ([`crate::memory_answers`], WO-081).
//!
//! [`check`] holds an output to [`seat::check`] and then to the claims'
//! own shape: every memory a claim targets must be one the seat was
//! given, and a merge must name at least two, the one kept among them.
//! A claim's words are bounded and never empty. [`check_first`] holds a
//! first output to its answers too: a fault there alone is sent back once,
//! and costs no claim after.
//!
//! What applies is the broker's rule, not this module's: this only says
//! an output is well formed and grounded in the snapshot.

use serde::Deserialize;

use crate::memory_answers::{MAX_WISHES, account};
use crate::seat::{self, Checked, Cited, Claim, Finish, Handle, Origin, Refused, Snapshot};

/// The longest a claim's words, or a check's reason, is.
pub const MAX_WORDS_BYTES: usize = 2048;

/// The most memories one merge may name.
pub const MAX_MERGED: usize = 8;

/// What a memory seat is told to do, and the shape of each claim: the head
/// of its [`assignment`], before the rules.
const TASK: &str = include_str!("memory_loop_assignment.txt");

/// A rule a memory seat's output is held to (#792). Every refusal is one of
/// these, and the seat's assignment says each: no check refuses what the
/// seat wasn't told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Exactly the claims' shapes: no unknown field or claim.
    Shape,
    /// Claims, or no change: one of the two.
    ClaimsOrNoChange,
    /// At most [`seat::MAX_CLAIMS`] claims.
    MostClaims,
    /// The whole output is at most [`seat::MAX_OUTPUT_BYTES`] (#804).
    OutputFits,
    /// Each claim cites at least one record, and at most
    /// [`seat::MAX_CITATIONS`].
    Cites,
    /// Each cited handle is a record the seat was given.
    CitesResolve,
    /// A quote is its record's own words, exactly, at most
    /// [`seat::MAX_QUOTE_BYTES`].
    QuoteVerbatim,
    /// A merge names 2 to [`MAX_MERGED`] distinct memories, the one kept
    /// among them.
    MergeShape,
    /// What a merge, a correct or a check names is a memory the seat was
    /// given.
    TargetsMemories,
    /// Words and reasons are not empty, and at most [`MAX_WORDS_BYTES`].
    WordsFit,
    /// Each of the owner's messages is answered for, once (WO-081).
    AnswersEach,
    /// What's kept already names the memory that says it.
    KnownExists,
    /// A lasting wish is whole sentences of its message, exactly.
    WishVerbatim,
}

impl Rule {
    /// Its name, as a refusal names the rule it broke (#845): one of
    /// [`seat::RULES`].
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shape => seat::SCHEMA,
            Self::ClaimsOrNoChange => seat::CLAIMS_OR_NO_CHANGE,
            Self::MostClaims => seat::MOST_CLAIMS,
            Self::OutputFits => seat::OUTPUT_FITS,
            Self::Cites => seat::CITES,
            Self::CitesResolve => seat::CITES_RESOLVE,
            Self::QuoteVerbatim => seat::QUOTE_VERBATIM,
            Self::MergeShape => "merge_shape",
            Self::TargetsMemories => "targets_memories",
            Self::WordsFit => "words_fit",
            Self::AnswersEach => "answers_each",
            Self::KnownExists => "known_exists",
            Self::WishVerbatim => "wish_verbatim",
        }
    }

    /// Every rule, in the order the assignment says them.
    pub const ALL: [Self; 13] = [
        Self::Shape,
        Self::ClaimsOrNoChange,
        Self::MostClaims,
        Self::OutputFits,
        Self::Cites,
        Self::CitesResolve,
        Self::QuoteVerbatim,
        Self::MergeShape,
        Self::TargetsMemories,
        Self::WordsFit,
        Self::AnswersEach,
        Self::KnownExists,
        Self::WishVerbatim,
    ];

    /// The rule as the seat is told it.
    #[must_use]
    pub fn said(self) -> String {
        match self {
            Self::Shape => String::from(
                "Hand back exactly the shapes above: a field or a claim they don't have is refused.",
            ),
            Self::ClaimsOrNoChange => String::from(
                "Hand back claims, or no_change: true when nothing needs changing, never both or neither.",
            ),
            Self::MostClaims => format!("At most {} claims.", seat::MAX_CLAIMS),
            Self::OutputFits => format!(
                "The whole output is at most {} bytes as JSON: when it's more, hand back fewer claims, or shorter ones, never the same.",
                seat::MAX_OUTPUT_BYTES
            ),
            Self::Cites => format!(
                "Each claim cites at least one record, and at most {}.",
                seat::MAX_CITATIONS
            ),
            Self::CitesResolve => {
                String::from("Each handle you cite is one of the records you were given.")
            }
            Self::QuoteVerbatim => format!(
                "A quote is its record's own words, exactly as written, at most {} bytes.",
                seat::MAX_QUOTE_BYTES
            ),
            Self::MergeShape => format!(
                "A merge names 2 to {MAX_MERGED} different memories, and the one kept is among them."
            ),
            Self::TargetsMemories => String::from(
                "What a merge, a correct or a check names is a memory you were given, by its handle.",
            ),
            Self::WordsFit => {
                format!("Words and reasons are not empty, and at most {MAX_WORDS_BYTES} bytes.")
            }
            Self::AnswersEach => String::from(
                "messages has one entry for each message of the owner's you were given (origin owner), also when a claim cites it. It says why, unless a claim cites the message or from_now_on holds a wish.",
            ),
            Self::KnownExists => String::from(
                "already_kept comes with memory, the handle of a memory you were given that says it.",
            ),
            Self::WishVerbatim => format!(
                "What's in from_now_on is one or more whole sentences of that message, copied exactly, with nothing left out or added: at most {MAX_WISHES} for each message.",
            ),
        }
    }
}

/// What a memory seat is told to do: its task, the claims' shapes, and
/// every rule its output is held to.
#[must_use]
pub fn assignment() -> String {
    Rule::ALL
        .iter()
        .fold(format!("{TASK}\nThe rules, each checked: an output that breaks one is refused, and you're told which.\n"), |mut said, rule| {
            said.push_str("- ");
            said.push_str(&rule.said());
            said.push('\n');
            said
        })
}

/// The JSON schema of a memory seat's `finish` (#792): what its tool tells
/// the model, from the same claims [`check`] reads.
#[must_use]
pub fn finish_schema() -> serde_json::Value {
    use serde_json::json;
    let handle = json!({"type": "string", "maxLength": seat::MAX_HANDLE_BYTES});
    let words = json!({"type": "string", "minLength": 1, "maxLength": MAX_WORDS_BYTES});
    let cites = json!({
        "type": "array",
        "minItems": 1,
        "maxItems": seat::MAX_CITATIONS,
        "items": {
            "type": "object",
            "properties": {
                "handle": handle,
                "quote": {"type": "string", "minLength": 1, "maxLength": seat::MAX_QUOTE_BYTES},
            },
            "required": ["handle"],
            "additionalProperties": false,
        },
    });
    let claim = |name: &str, properties: serde_json::Value, required: &[&str]| {
        let mut properties = properties;
        if let Some(map) = properties.as_object_mut() {
            map.insert(String::from("claim"), json!({"const": name}));
            map.insert(String::from("cites"), cites.clone());
        }
        let mut required: Vec<&str> = required.to_vec();
        required.extend(["claim", "cites"]);
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    };
    let claims = [
        claim(
            "merge",
            json!({
                "memories": {"type": "array", "minItems": 2, "maxItems": MAX_MERGED, "uniqueItems": true, "items": handle},
                "keep": handle,
            }),
            &["memories", "keep"],
        ),
        claim(
            "correct",
            json!({"memory": handle, "words": words}),
            &["memory", "words"],
        ),
        claim(
            "check",
            json!({"memory": handle, "why": words}),
            &["memory", "why"],
        ),
        claim(
            "keep",
            json!({
                "words": words,
                "kind": {"enum": ["owner", "guidance", "work", "pointer"]},
                "why": words,
                "how_to_apply": words,
            }),
            &["words", "kind"],
        ),
    ];
    json!({
        "type": "object",
        "description": format!(
            "At most {} bytes in all, as JSON: fewer claims, or shorter ones, when it's more.",
            seat::MAX_OUTPUT_BYTES
        ),
        "properties": {
            "claims": {"type": "array", "maxItems": seat::MAX_CLAIMS, "items": {"anyOf": claims}},
            "no_change": {"type": "boolean"},
            "messages": {"type": "array", "maxItems": seat::MAX_RECORDS, "items": {
                "type": "object",
                "properties": {
                    "message": handle,
                    "from_now_on": {"type": "array", "maxItems": MAX_WISHES, "items": words},
                    "why": {"enum": ["already_kept", "only_that_day", "guess", "not_theirs", "nothing"]},
                    "memory": handle,
                    "replaces": handle,
                },
                "required": ["message", "from_now_on"],
                "additionalProperties": false,
            }},
        },
        "additionalProperties": false,
    })
}

/// What a memory kept by the loop is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The owner.
    Owner,
    /// How the owner wants the agent to work.
    Guidance,
    /// Ongoing work.
    Work,
    /// Where something lives.
    Pointer,
}

/// One of the memory loop's claims.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "claim", rename_all = "snake_case", deny_unknown_fields)]
pub enum LoopClaim {
    /// `memories` say the same thing: `keep`'s words stay, and the others
    /// are retired into it.
    Merge {
        /// The duplicates, `keep` among them.
        memories: Vec<String>,
        /// The one whose words stay.
        keep: String,
        /// Where it came from.
        cites: Vec<Cited>,
    },
    /// `memory` is contradicted by the owner's later words: `words` is
    /// what's true now.
    Correct {
        /// The memory corrected.
        memory: String,
        /// What's true now.
        words: String,
        /// Where it came from.
        cites: Vec<Cited>,
    },
    /// `memory` may no longer be so: ask the owner, for `why`.
    Check {
        /// The memory to ask about.
        memory: String,
        /// What makes it doubtful.
        why: String,
        /// Where it came from.
        cites: Vec<Cited>,
    },
    /// The owner said `words`, and no memory holds it.
    Keep {
        /// What to keep.
        words: String,
        /// What it's about.
        kind: Kind,
        /// Why, in the owner's terms: guidance and work say it.
        #[serde(default)]
        why: Option<String>,
        /// When it applies: guidance and work say it.
        #[serde(default)]
        how_to_apply: Option<String>,
        /// Where it came from.
        cites: Vec<Cited>,
    },
}

impl Claim for LoopClaim {
    const ANSWERS: bool = true;

    fn cites(&self) -> &[Cited] {
        match self {
            Self::Merge { cites, .. }
            | Self::Correct { cites, .. }
            | Self::Check { cites, .. }
            | Self::Keep { cites, .. } => cites,
        }
    }
}

/// Why a claim's shape is refused: the rule it breaks, and how.
type Broken = (Rule, String);

/// Whether `said` is a memory `snapshot` holds.
fn memory_in(said: &str, snapshot: &Snapshot) -> Result<Handle, Broken> {
    let broken = |how: String| (Rule::TargetsMemories, how);
    let handle: Handle = said
        .parse()
        .map_err(|error| broken(format!("{said:?} isn't a handle: {error}")))?;
    if !matches!(handle, Handle::Memory(_)) {
        return Err(broken(format!("{handle} isn't a memory")));
    }
    if snapshot.get(&handle).is_none() {
        return Err(broken(format!(
            "{handle} isn't among the records you were given"
        )));
    }
    Ok(handle)
}

/// Whether `words` are words a claim may carry: `what` names them.
fn words_fit(words: &str, what: &str) -> Result<(), Broken> {
    if words.trim().is_empty() {
        return Err((Rule::WordsFit, format!("its {what} are empty")));
    }
    if words.len() > MAX_WORDS_BYTES {
        return Err((
            Rule::WordsFit,
            format!("its {what} are over {MAX_WORDS_BYTES} bytes"),
        ));
    }
    Ok(())
}

impl LoopClaim {
    /// Why its targets and words aren't what its kind needs, if they
    /// aren't.
    fn shape(&self, snapshot: &Snapshot) -> Result<(), Broken> {
        match self {
            Self::Merge { memories, keep, .. } => {
                let broken = |how: String| (Rule::MergeShape, how);
                if memories.len() < 2 {
                    return Err(broken(String::from("a merge names at least two memories")));
                }
                if memories.len() > MAX_MERGED {
                    return Err(broken(format!(
                        "a merge names at most {MAX_MERGED} memories"
                    )));
                }
                let mut seen = Vec::with_capacity(memories.len());
                for said in memories {
                    let handle = memory_in(said, snapshot)?;
                    if seen.contains(&handle) {
                        return Err(broken(format!("{handle} is named twice")));
                    }
                    seen.push(handle);
                }
                let kept = memory_in(keep, snapshot)?;
                if !seen.contains(&kept) {
                    return Err(broken(format!(
                        "{kept}, the one kept, isn't among its memories"
                    )));
                }
                Ok(())
            }
            Self::Correct { memory, words, .. } => {
                memory_in(memory, snapshot)?;
                words_fit(words, "words")
            }
            Self::Check { memory, why, .. } => {
                memory_in(memory, snapshot)?;
                words_fit(why, "reasons")
            }
            Self::Keep { words, .. } => words_fit(words, "words"),
        }
    }
}

/// Whether one of `cites` is the owner's own record, quoted.
#[must_use]
pub fn quotes_the_owner(cites: &[Cited], snapshot: &Snapshot) -> bool {
    cites.iter().any(|cited| {
        cited.quote.is_some()
            && cited
                .handle
                .parse::<Handle>()
                .ok()
                // A message: a memory the owner approved is theirs, but it
                // isn't something they said since.
                .filter(|handle| matches!(handle, Handle::Message { .. }))
                .and_then(|handle| snapshot.get(&handle))
                .is_some_and(|record| record.origin == Origin::Owner)
    })
}

/// Checks `output`, the memory seat's `finish` JSON, against `snapshot`.
///
/// It's [`seat::check`], then each claim's own shape. What it says of the
/// messages isn't held against it: [`account`] says what of that holds.
///
/// # Errors
///
/// [`Refused`], with every reason from both, when either refuses it.
pub fn check(output: &str, snapshot: &Snapshot) -> Result<Checked<LoopClaim>, Refused> {
    let checked = seat::check::<LoopClaim>(output, snapshot);
    let mut reasons = match &checked {
        Ok(_) => Vec::new(),
        Err(Refused(reasons)) => reasons.clone(),
    };
    if let Ok(finish) = serde_json::from_str::<Finish<LoopClaim>>(output) {
        for (at, claim) in finish.claims.iter().enumerate().take(seat::MAX_CLAIMS) {
            if let Err((rule, reason)) = claim.shape(snapshot) {
                reasons.push(seat::named(rule.name(), &format!("claim {at}: {reason}")));
            }
        }
    }
    if reasons.is_empty() {
        checked
    } else {
        reasons.truncate(seat::MAX_REASONS);
        Err(Refused(reasons))
    }
}

/// [`check`] of a first output, which has to answer for every message too: one
/// that doesn't is sent back once.
///
/// # Errors
///
/// [`Refused`], with every reason of both.
pub fn check_first(output: &str, snapshot: &Snapshot) -> Result<Checked<LoopClaim>, Refused> {
    let faults = account(output, snapshot).faults;
    match check(output, snapshot) {
        checked if faults.is_empty() => checked,
        Ok(_) => Err(Refused(faults)),
        Err(Refused(mut reasons)) => {
            reasons.extend(faults);
            reasons.truncate(seat::MAX_REASONS);
            Err(Refused(reasons))
        }
    }
}

#[cfg(test)]
#[path = "memory_loop_tests.rs"]
mod tests;
