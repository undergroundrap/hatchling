//! The words of the agent's ideas, as the memory loop looks for them in what
//! the owner said (#1458).
//!
//! Starting an idea from the Ideas page puts its title and its summary in the
//! owner's chat box, and they're sent as theirs. A message that holds either
//! holds the agent's words ([`Ideas::hold_in`]). The owner may change an idea
//! before they send it, so the whole message is looked through for what it
//! still shares with one, and a claim is asked whether what it quotes touches
//! any of that ([`Ideas::reach`]): by [`RUN`] words in a row, which people
//! seldom share by chance, never by how many words the two have in common.
//! Among the ideas of a year there's one with most words of any short
//! sentence. What a claim gives as its reasons is looked through the same way
//! ([`Ideas::say`]).
//!
//! A word is what stands between spaces and punctuation. An idea in a script
//! that writes no spaces is told only when it's sent as it was.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

/// How many words in a row a message shares with an idea that it says.
const RUN: usize = 4;

/// Words that tell nothing by themselves, however many stand in a row: "the
/// owner wants to" is in some idea, and in what's said of anything.
const LITTLE: [&str; 57] = [
    "a", "an", "and", "are", "as", "asked", "asks", "at", "be", "by", "can", "for", "from", "has",
    "have", "he", "her", "his", "i", "if", "in", "is", "it", "its", "likes", "me", "my", "of",
    "on", "or", "owner", "owners", "said", "says", "she", "so", "that", "the", "their", "them",
    "they", "this", "to", "user", "users", "want", "wants", "was", "we", "what", "when", "which",
    "who", "will", "with", "you", "your",
];

/// The words of the agent's ideas: those on the Ideas page, and those it let
/// go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ideas {
    /// Each title, with the colon it's sent with, and each summary, as
    /// [`plain`] writes them.
    phrases: Vec<String>,
    /// Every run of one to [`RUN`] words in each idea, its summary read on
    /// from its title, but those of [`LITTLE`] words alone: their hashes, in
    /// order. Two runs of one hash only make a claim wait.
    runs: Vec<u64>,
    /// Each title and each summary, whole, but those of [`LITTLE`] words
    /// alone: their hashes, in order.
    whole: Vec<u64>,
}

impl Ideas {
    /// No idea at all.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            phrases: Vec::new(),
            runs: Vec::new(),
            whole: Vec::new(),
        }
    }

    /// The words of `told`: for each idea, what it puts in the owner's chat
    /// box, as [`plain`] writes it.
    pub(crate) fn of(told: impl IntoIterator<Item = Vec<String>>) -> Self {
        let mut ideas = Self::none();
        for idea in told {
            let words = words_of(&idea.join(" "));
            for long in 1..=RUN {
                let telling = words.windows(long).filter(|run| tells(run));
                ideas.runs.extend(telling.map(hashed));
            }
            let texts = idea.iter().map(|text| words_of(text));
            let telling = texts.filter(|words| tells(words));
            ideas.whole.extend(telling.map(|words| hashed(&words)));
            ideas.phrases.extend(idea);
        }
        for kept in [&mut ideas.runs, &mut ideas.whole] {
            kept.sort_unstable();
            kept.dedup();
        }
        ideas
    }

    /// Whether `text`, a message of the owner's, holds an idea's title or
    /// summary as it's sent, whatever its case and spaces.
    pub(crate) fn hold_in(&self, text: &str) -> bool {
        if self.phrases.is_empty() {
            return false;
        }
        let text = plain(text);
        self.phrases.iter().any(|phrase| text.contains(phrase))
    }

    /// Which of `words`, a text's, an idea says: every [`RUN`] in a row the
    /// two share, or all of them when they're fewer; and every shorter title
    /// or summary that stands there whole.
    fn told(&self, words: &[String]) -> Vec<bool> {
        let mut told = vec![false; words.len()];
        // None at a time isn't a window.
        let run = words.len().clamp(1, RUN);
        // Those shorter than a run, but one word alone: that says no idea.
        let shorts = (2..RUN).map(|long| (long, &self.whole));
        for (long, kept) in shorts.chain([(run, &self.runs)]) {
            for (at, each) in words.windows(long).enumerate() {
                if kept.binary_search(&hashed(each)).is_ok() {
                    let said = told.iter_mut().skip(at).take(long);
                    said.for_each(|word| *word = true);
                }
            }
        }
        told
    }

    /// Whether `text` says anything an idea does, whatever the case and the
    /// punctuation.
    pub(crate) fn say(&self, text: &str) -> bool {
        self.told(&words_of(text)).contains(&true)
    }

    /// Whether `quote`, of `message`, touches what the whole of `message`
    /// says that an idea does: wherever it stands there, the words it begins
    /// and ends within among them. One that can't be found there may.
    pub(crate) fn reach(&self, message: &str, quote: &str) -> bool {
        let words = words_of(message);
        let told = self.told(&words);
        if !told.contains(&true) {
            return false;
        }
        let quoted = words_of(quote);
        let mut found = false;
        for (at, each) in words.windows(quoted.len().max(1)).enumerate() {
            if stands(&quoted, each) {
                found = true;
                if told.iter().skip(at).take(each.len()).any(|word| *word) {
                    return true;
                }
            }
        }
        !found
    }
}

/// Whether `quote` stands in `words`, as many of a message: it may begin
/// within the first, and end within the last.
fn stands(quote: &[String], words: &[String]) -> bool {
    match (quote, words) {
        ([said], [word]) => word.contains(said.as_str()),
        ([begins, said @ .., ends], [first, between @ .., last]) => {
            first.ends_with(begins.as_str()) && said == between && last.starts_with(ends.as_str())
        }
        _ => false,
    }
}

/// Whether `words` tell anything: one of them isn't [`LITTLE`].
fn tells(words: &[String]) -> bool {
    words.iter().any(|word| !LITTLE.contains(&word.as_str()))
}

/// `text` in lowercase, each run of whitespace one space, as what an idea
/// says is looked for in a message.
pub(crate) fn plain(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The words of `text`, in lowercase and without punctuation: "owner's" is
/// one, "owners".
fn words_of(text: &str) -> Vec<String> {
    let whole: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '\u{2019}' | '\u{2bc}'))
        .collect();
    whole
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// One hash for the words of `run`.
fn hashed(run: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    run.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
#[path = "idea_words_tests.rs"]
mod tests;
