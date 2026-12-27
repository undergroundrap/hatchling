//! What the memory loop's seat says of each of the owner's messages
//! (WO-081), and how that's checked.
//!
//! The seat answers for every message of the owner's it was given, so one is
//! never passed over unseen. An answer names the message, the lasting wishes
//! that stand in it ("From now on ..."), and why nothing was kept of it when
//! nothing was.
//!
//! - **A wish is the owner's own words:** whole sentences of the message, byte
//!   for byte ([`whole_sentences`]). Kept without asking, a sentence with its
//!   "never" cut off would say the opposite.
//! - **[`account`] works it out from the output and the snapshot:** what was
//!   made of each message, and what's missing. The cell uses it to send an
//!   output back once, and the broker again for what it tells the owner. It
//!   never takes the cell's word for it.
//! - **A fault here costs no claim:** it refuses only a first output. On the
//!   second try the claims stand, and what wasn't answered is counted.

use serde::Deserialize;
use serde_json::Value;

use crate::memory_loop::Rule;
use crate::seat::{self, Cited, Handle, Origin, Snapshot};

/// The most sentences, or runs of them, one answer may hold as lasting wishes.
pub const MAX_WISHES: usize = 3;

/// The most messages one reason names.
const MAX_NAMED: usize = 40;

/// Why nothing was kept of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// A memory says it already: the answer names which.
    AlreadyKept,
    /// It mattered then, not later.
    OnlyThatDay,
    /// Keeping it would be a guess at what the owner meant.
    Guess,
    /// It isn't the owner's own: something they quoted or passed on.
    NotTheirs,
    /// It says nothing to keep.
    Nothing,
}

/// One entry of an output's `messages`, as the seat writes it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// The message, by its handle.
    message: String,
    /// The lasting wishes that stand in it, word for word: empty for none.
    /// It's asked of every message, so a wish beside another request is
    /// looked for.
    from_now_on: Vec<String>,
    /// Why nothing was kept.
    #[serde(default)]
    why: Option<Why>,
    /// The memory that says it already.
    #[serde(default)]
    memory: Option<String>,
    /// The memory the wish takes the place of, when both can't be meant.
    #[serde(default)]
    replaces: Option<String>,
}

/// What was made of one of the owner's messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    /// The message.
    pub message: Handle,
    /// The lasting wishes in it, each whole sentences of it as it was given.
    pub wishes: Vec<String>,
    /// How many wishes weren't its own words, or were past the most.
    pub reworded: usize,
    /// A claim cites it.
    pub cited: bool,
    /// Why nothing was kept, when that was said and holds.
    pub why: Option<Why>,
    /// The memory its wish takes the place of, of one with a single wish.
    pub replaces: Option<Handle>,
}

impl Answered {
    /// Whether it was answered for: a claim or a wish was made of it, or it's
    /// said why not.
    #[must_use]
    pub fn is_answered(&self) -> bool {
        self.cited || self.why.is_some() || !self.wishes.is_empty() || self.reworded > 0
    }
}

/// What an output says of the owner's messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    /// Each message, in the snapshot's order.
    pub messages: Vec<Answered>,
    /// What's wrong with it, as the seat is told: each starts with its rule.
    pub faults: Vec<String>,
}

/// The owner's own messages in `snapshot`: those an output answers for.
fn owners(snapshot: &Snapshot) -> impl Iterator<Item = &Handle> {
    snapshot
        .records()
        .filter(|record| {
            record.origin == Origin::Owner && matches!(record.handle, Handle::Message { .. })
        })
        .map(|record| &record.handle)
}

/// The names of `handles`, as one reason lists them.
fn listed(handles: &[&Handle]) -> String {
    let mut names: Vec<String> = handles
        .iter()
        .take(MAX_NAMED)
        .map(ToString::to_string)
        .collect();
    let more = handles.len().saturating_sub(MAX_NAMED);
    if more > 0 {
        names.push(format!("and {more} more"));
    }
    names.join(", ")
}

/// What `output`, a `finish` call's JSON, says of the owner's messages in
/// `snapshot`.
///
/// Whatever is wrong with the rest of it, and nothing said when it's no JSON
/// object: [`crate::memory_loop::check`] refuses that.
#[must_use]
pub fn account(output: &str, snapshot: &Snapshot) -> Account {
    let output: Value = serde_json::from_str(output).unwrap_or_default();
    let cited: Vec<Handle> = output
        .get("claims")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|claim| Vec::<Cited>::deserialize(claim.get("cites")?).ok())
        .flatten()
        .filter_map(|cited| cited.handle.parse().ok())
        .collect();
    let mut messages: Vec<Answered> = owners(snapshot)
        .map(|handle| Answered {
            message: handle.clone(),
            wishes: Vec::new(),
            reworded: 0,
            cited: cited.contains(handle),
            why: None,
            replaces: None,
        })
        .collect();
    let mut faults = Vec::new();
    let mut fault = |rule: Rule, how: &str| faults.push(seat::named(rule.name(), how));
    let mut entered: Vec<Handle> = Vec::new();
    let entries = output.get("messages").cloned().unwrap_or(Value::Null);
    let entries = match entries {
        Value::Array(entries) => entries,
        Value::Null => Vec::new(),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            fault(Rule::Shape, "messages isn't a list");
            Vec::new()
        }
    };
    for (at, entry) in entries.iter().enumerate() {
        let entry = match Entry::deserialize(entry) {
            Ok(entry) => entry,
            Err(error) => {
                fault(Rule::Shape, &format!("messages {at}: {error}"));
                continue;
            }
        };
        let handle = entry.message.parse::<Handle>().ok();
        let Some(message) = handle.and_then(|handle| {
            messages
                .iter_mut()
                .find(|message| message.message == handle)
        }) else {
            fault(
                Rule::AnswersEach,
                &format!("messages {at} names none of the owner's messages you were given"),
            );
            continue;
        };
        if entered.contains(&message.message) {
            fault(
                Rule::AnswersEach,
                &format!("{} is answered for twice", message.message),
            );
            continue;
        }
        entered.push(message.message.clone());
        for (rule, how) in take(message, &entry, snapshot) {
            fault(rule, &format!("{}: {how}", message.message));
        }
    }
    let missing: Vec<&Handle> = messages
        .iter()
        .map(|message| &message.message)
        .filter(|message| !entered.contains(message))
        .collect();
    if !missing.is_empty() {
        fault(
            Rule::AnswersEach,
            &format!("no entry in messages for {}", listed(&missing)),
        );
    }
    faults.truncate(seat::MAX_REASONS);
    Account { messages, faults }
}

/// Takes `entry` as what's said of `message`, and gives what of it doesn't
/// hold.
fn take(message: &mut Answered, entry: &Entry, snapshot: &Snapshot) -> Vec<(Rule, String)> {
    let mut faults = Vec::new();
    let text = snapshot
        .get(&message.message)
        .map_or("", |record| record.text.as_str());
    for wish in entry.from_now_on.iter().take(MAX_WISHES) {
        let wish = wish.trim();
        if whole_sentences(text, wish) {
            message.wishes.push(wish.to_owned());
        } else {
            message.reworded += 1;
            faults.push((
                Rule::WishVerbatim,
                format!("{wish:?} isn't whole sentences of it, exactly as written"),
            ));
        }
    }
    let past = entry.from_now_on.len().saturating_sub(MAX_WISHES);
    if past > 0 {
        message.reworded += past;
        faults.push((
            Rule::WishVerbatim,
            format!("more than {MAX_WISHES} in from_now_on"),
        ));
    }
    let given = |said: &Option<String>| {
        said.as_deref()
            .and_then(|said| said.parse::<Handle>().ok())
            .filter(|handle| matches!(handle, Handle::Memory(_)) && snapshot.get(handle).is_some())
    };
    if entry.replaces.is_some() {
        message.replaces = given(&entry.replaces).filter(|_| message.wishes.len() == 1);
        if message.replaces.is_none() {
            faults.push((
                Rule::KnownExists,
                String::from("replaces goes with one wish, and names a memory you were given"),
            ));
        }
    }
    if entry.why == Some(Why::AlreadyKept) && given(&entry.memory).is_none() {
        faults.push((
            Rule::KnownExists,
            String::from("already_kept names no memory you were given"),
        ));
    } else {
        message.why = entry.why;
    }
    if entry.why.is_none() && !message.is_answered() {
        faults.push((
            Rule::AnswersEach,
            String::from("nothing was kept of it, and it doesn't say why"),
        ));
    }
    faults
}

/// The marks that end a sentence with a space after them.
const ENDS: [char; 3] = ['.', '!', '?'];

/// Those that end one whatever follows: Chinese and Japanese put no space
/// there.
const ENDS_ALONE: [char; 3] = ['\u{3002}', '\u{ff01}', '\u{ff1f}'];

/// The marks that close what a sentence stands in, after its end.
const CLOSES: [char; 9] = [
    '"', '\'', ')', ']', '\u{201c}', '\u{201d}', '\u{2019}', '\u{bb}', '\u{300d}',
];

/// Words usually cut short: a full stop after one ends no sentence, before a
/// capital letter too.
const CUT_SHORT: [&str; 31] = [
    "abt", "al", "approx", "bzw", "ca", "co", "dr", "eg", "esp", "etc", "evtl", "fr", "ggf", "hr",
    "ie", "inc", "incl", "inkl", "jr", "ltd", "max", "min", "mr", "mrs", "ms", "nr", "prof", "sr",
    "st", "usw", "vs",
];

/// Whether `words` are one or more neighbouring whole sentences of `message`,
/// byte for byte.
///
/// A sentence ends at the message's end, before an empty line, and at `.`,
/// `!` or `?` with a space after. Not at a colon or a line's end, which often
/// stand inside one ("Never:\n- write prices with the sign"). Nor at a mark
/// that a small letter or a digit follows, or a stop after a number, a single
/// letter ("e.g.", "z. B."), a word usually cut short ("Dr.") or another stop
/// ("Never... write"). So an end that isn't sure is taken for none: the seat
/// then has to quote more of the message, and what's kept never says less
/// than the owner did.
///
/// In a message with no capital at all a small letter may start a sentence.
#[must_use]
pub fn whole_sentences(message: &str, words: &str) -> bool {
    if words.is_empty() || words.trim() != words {
        return false;
    }
    let (starts, ends) = edges(message);
    message
        .match_indices(words)
        .any(|(at, _)| starts.contains(&at) && ends.contains(&at.saturating_add(words.len())))
}

/// The whole sentences of `message`, in order, each with where it starts.
#[must_use]
pub fn sentences(message: &str) -> Vec<(usize, &str)> {
    let (starts, ends) = edges(message);
    let starts: std::collections::BTreeSet<usize> = starts.into_iter().collect();
    starts
        .into_iter()
        .filter_map(|start| {
            let end = ends.iter().filter(|end| **end > start).min()?;
            Some((start, message.get(start..*end)?))
        })
        .collect()
}

/// The neighbouring whole sentences of `message` that `quote` stands in, each
/// time it does.
#[must_use]
pub fn sentences_around<'a>(message: &'a str, quote: &str) -> Vec<&'a str> {
    let (starts, ends) = edges(message);
    let around = message.match_indices(quote).map(|(at, quote)| {
        let to = at.saturating_add(quote.len());
        let start = starts.iter().filter(|start| **start <= at).max();
        let end = ends.iter().filter(|end| **end >= to).min();
        let end = end.copied().unwrap_or(message.len());
        message
            .get(start.copied().unwrap_or_default()..end)
            .unwrap_or(message)
    });
    around.collect()
}

/// Where the sentences of `message` start, and where they end, in bytes.
fn edges(message: &str) -> (Vec<usize>, Vec<usize>) {
    let small = !message.chars().any(char::is_uppercase);
    // Where `text`, the end of the message, starts, and past its spaces.
    let at = |text: &str| message.len().saturating_sub(text.len());
    let mut starts = vec![at(message.trim_start())];
    let mut ends = vec![message.trim_end().len()];
    for (here, c) in message.char_indices() {
        let Some((before, rest)) = message.split_at_checked(here) else {
            continue;
        };
        let after = rest.strip_prefix(c).unwrap_or_default();
        if c == '\n' {
            // The line after is empty.
            let next = after.trim_start_matches([' ', '\t', '\r']);
            if next.starts_with('\n') {
                ends.push(before.trim_end().len());
                starts.push(at(after.trim_start()));
            }
            continue;
        }
        let closed = after.trim_start_matches(CLOSES);
        if ENDS_ALONE.contains(&c) || (ENDS.contains(&c) && ends_there(before, c, closed, small)) {
            ends.push(at(closed));
            starts.push(at(closed.trim_start()));
        }
    }
    (starts, ends)
}

/// Whether the mark `c` ends a sentence, between `before` and `after`. In a
/// `small` message, one with no capital, a small letter may start the next.
fn ends_there(before: &str, c: char, after: &str, small: bool) -> bool {
    if !after.chars().next().is_none_or(char::is_whitespace) {
        return false;
    }
    let next = after.chars().find(|c| c.is_alphanumeric());
    if next.is_some_and(|next| next.is_numeric() || (next.is_lowercase() && !small)) {
        return false;
    }
    if c != '.' {
        return true;
    }
    if before.ends_with(['.', '\u{2026}']) {
        return false;
    }
    let word = before
        .rsplit(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default();
    let cut_short = word.chars().count() == 1
        || word.chars().next_back().is_some_and(char::is_numeric)
        || CUT_SHORT.contains(&word.to_lowercase().as_str());
    // The last one ends the message, whatever it's after.
    !cut_short || after.trim().is_empty()
}

#[cfg(test)]
#[path = "memory_answers_tests.rs"]
mod tests;
