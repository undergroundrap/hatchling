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
//! [`check`] holds an output to [`seat::check`] and then to the claims'
//! own shape: every memory a claim targets must be one the seat was
//! given, and a merge must name at least two, the one kept among them.
//! A claim's words are bounded and never empty. A target it wasn't given
//! refuses the whole output, as an invented citation does; any other
//! mistake drops its claim, and the rest go on (#792).
//!
//! What applies is the broker's rule, not this module's: this only says
//! an output is well formed and grounded in the snapshot.

use serde::Deserialize;

use crate::seat::{self, Checked, Cited, Claim, Fault, Handle, Origin, Refused, Snapshot};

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
    /// A quote is its record's own words, spacing and the form of quotes
    /// and dashes aside, at most [`seat::MAX_QUOTE_BYTES`].
    QuoteVerbatim,
    /// A merge names 2 to [`MAX_MERGED`] distinct memories, the one kept
    /// among them.
    MergeShape,
    /// What a merge, a correct or a check names is a memory the seat was
    /// given.
    TargetsMemories,
    /// Words and reasons are not empty, and at most [`MAX_WORDS_BYTES`].
    WordsFit,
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
        }
    }

    /// Every rule, in the order the assignment says them.
    pub const ALL: [Self; 10] = [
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
    ];

    /// The rule as the seat is told it.
    #[must_use]
    pub fn said(self) -> String {
        match self {
            Self::Shape => String::from(
                "Hand back exactly the shapes above: a field or a kind of claim they don't have is refused.",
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
                "A quote is its record's own words, as written, at most {} bytes. Only spacing, and curly or plain quotes and dashes, may differ.",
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
        }
    }
}

/// What a memory seat is told to do: its task, the claims' shapes, and
/// every rule its output is held to.
#[must_use]
pub fn assignment() -> String {
    Rule::ALL
        .iter()
        .fold(format!("{TASK}\nThe rules, each checked: an output that breaks one is refused, and you're told which. A mistake in one claim drops only that claim when others are good, but a handle you weren't given, a quote its record doesn't say, or a handle where its shape doesn't have it, refuses them all.\n"), |mut said, rule| {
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

/// What a merge, a correct or a check names, by its rule.
const TARGET: &str = Rule::TargetsMemories.name();

/// `said`, a memory `snapshot` holds.
fn memory_in<'s>(said: &str, snapshot: &'s Snapshot) -> Result<&'s Handle, Fault> {
    let handle = &snapshot.named(said, TARGET)?.handle;
    if matches!(handle, Handle::Memory(_)) {
        Ok(handle)
    } else {
        Err(Fault::mistake(TARGET, format!("{handle} isn't a memory")))
    }
}

/// Whether `words` are words a claim may carry: `what` names them.
fn words_fit(words: &str, what: &str) -> Result<(), Fault> {
    let broken = |how: String| Fault::mistake(Rule::WordsFit.name(), how);
    if words.trim().is_empty() {
        return Err(broken(format!("its {what} are empty")));
    }
    if words.len() > MAX_WORDS_BYTES {
        return Err(broken(format!(
            "its {what} are over {MAX_WORDS_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Whether a merge of `memories` into `keep` is one.
fn merge_fits(memories: &[String], keep: &str, snapshot: &Snapshot) -> Result<(), Fault> {
    let broken = |how: String| Fault::mistake(Rule::MergeShape.name(), how);
    // An invented one first: it refuses more than this claim, whatever
    // else is wrong with it.
    for said in memories.iter().map(String::as_str).chain([keep]) {
        snapshot.named(said, TARGET)?;
    }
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

impl Claim for LoopClaim {
    const TARGETS: &'static [(&'static str, &'static str)] =
        &[("memories", TARGET), ("keep", TARGET), ("memory", TARGET)];

    /// All but one that's plainly a keep: it says so, and names no memory.
    fn contests(said: &serde_json::Value) -> bool {
        said.get("claim").and_then(serde_json::Value::as_str) != Some("keep")
            || Self::TARGETS
                .iter()
                .any(|(field, _)| said.get(*field).is_some())
    }

    fn cites(&self) -> &[Cited] {
        match self {
            Self::Merge { cites, .. }
            | Self::Correct { cites, .. }
            | Self::Check { cites, .. }
            | Self::Keep { cites, .. } => cites,
        }
    }

    fn shaped(&self, snapshot: &Snapshot) -> Result<(), Fault> {
        match self {
            Self::Merge { memories, keep, .. } => merge_fits(memories, keep, snapshot),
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

/// Checks `output`, the memory seat's `finish` JSON, against `snapshot`:
/// [`seat::check`], each claim's own shape with it.
///
/// # Errors
///
/// [`Refused`], with every reason.
pub fn check(output: &str, snapshot: &Snapshot) -> Result<Checked<LoopClaim>, Refused> {
    seat::check(output, snapshot)
}

#[cfg(test)]
#[path = "memory_loop_tests.rs"]
mod tests;
