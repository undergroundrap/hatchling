//! The words of the agent's ideas, as the memory loop looks for them in what
//! the owner said (#1458).
//!
//! Starting an idea from the Ideas page puts its title and its summary in the
//! owner's chat box, and they're sent as theirs. A message that holds either
//! holds the agent's words ([`Ideas::hold_in`]). The owner may change an idea
//! before they send it, so what a claim quotes from them is looked for too
//! ([`Ideas::say`]): by [`RUN`] words in a row, which people seldom share by
//! chance, never by how many words the two have in common. Among the ideas of
//! a year there's one with most words of any short sentence.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

/// How many words in a row a quote shares with an idea that says it.
const RUN: usize = 4;

/// The words of the agent's ideas: those on the Ideas page, and those it let
/// go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ideas {
    /// Each title, with the colon it's sent with, and each summary, as
    /// [`plain`] writes them.
    phrases: Vec<String>,
    /// Every run of one to [`RUN`] words in each idea, its summary read on
    /// from its title: their hashes, in order. Two runs of one hash only make
    /// a claim wait.
    runs: Vec<u64>,
}

impl Ideas {
    /// No idea at all.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            phrases: Vec::new(),
            runs: Vec::new(),
        }
    }

    /// The words of `told`: for each idea, what it puts in the owner's chat
    /// box, as [`plain`] writes it.
    pub(crate) fn of(told: impl IntoIterator<Item = Vec<String>>) -> Self {
        let mut ideas = Self::none();
        for idea in told {
            let words = words_of(&idea.join(" "));
            for long in 1..=RUN {
                ideas.runs.extend(words.windows(long).map(hashed));
            }
            ideas.phrases.extend(idea);
        }
        ideas.runs.sort_unstable();
        ideas.runs.dedup();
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

    /// Whether an idea says `quote`: the two share [`RUN`] words in a row, or
    /// all of a shorter quote stands in it, whatever the case and the
    /// punctuation.
    pub(crate) fn say(&self, quote: &str) -> bool {
        let words = words_of(quote);
        // None at a time isn't a window.
        let long = words.len().clamp(1, RUN);
        words
            .windows(long)
            .any(|run| self.runs.binary_search(&hashed(run)).is_ok())
    }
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
