//! Whether a memory may turn what the owner said (#590).
//!
//! The memory loop writes a memory in words of its own, and one small word
//! decides what it says: "Don't pay the old account any more" isn't "They pay
//! the old account". So before one is kept, or corrects another, the words that
//! say no are counted in it and in the whole sentences of the owner's that it
//! quotes from: "not", "never", "stopped", "without". It looks turned when there
//! are more in one than in the other, and then it waits for the owner. So does
//! one with a reason that does. The card says that it may say the opposite, and
//! shows nothing of what they wrote: that stays where it's kept.
//!
//! It only counts, for English, and leans towards asking. A no that moved to
//! another word, or an opposite in other words ("I sold the car", "They have a
//! car"), leaves the count as it is. A sentence that nothing is quoted from isn't
//! counted either: "Not any more, though", after the one that is.
//!
//! Two memories are looked at more strictly (#1480): they say the opposite when
//! they're the same but for the words that say no, and those don't even out.

use std::collections::BTreeSet;

use hatchling_core::memory_answers::sentences;
use hatchling_core::seat::{Cited, Snapshot};

use crate::memory_loop::{compared_terms, owners_words, supports};
use crate::memory_proposal::Checked;
use crate::suggestions::KEPT_TITLE_AS_STARTED;

/// Words that say no, beside those that end in "n't".
const NOES: &str = "aint arent barely cannot cant couldnt didnt doesnt dont hadnt hardly hasnt \
    havent isnt mustnt neednt neither never no nobody none nor not nothing rarely seldom shouldnt \
    wasnt werent wont wouldnt";

/// Words that turn what's said.
const TURNS: &str = "against avoid avoiding avoids ban banned cancel canceled cancelled cancels \
    closed dislike dislikes doubt drop dropped except exclude forbid forbidden forget gone hate \
    hates ignore instead miss missed misses omit quit refuse refused refuses remove shut skip \
    skips stop stopped stopping stops unable unlikely without";

/// Two words that turn it together.
const TURN_IN_TWO: &str = "done with|gave up|give up|given up|gives up|giving up|leave out|leaves out|leaving out|\
    left out|rather than|used to";

/// Words that go with a no: "no longer", "not any more".
const WITH_A_NO: &str = "any anymore at ever longer more";

/// The words of `text` in small letters, with one kind of apostrophe, and a
/// "nobody's" as "nobody".
fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    let text = text.replace(['\u{2018}', '\u{2019}', '`', '\u{b4}'], "'");
    let words = text.split(|c: char| !c.is_alphanumeric() && c != '\'');
    words
        .map(|word| word.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .map(|word| word.strip_suffix("'s").unwrap_or(word).to_owned())
        .collect()
}

/// Whether `word` says no, or turns what's said.
fn is_no(word: &str) -> bool {
    word.ends_with("n't")
        || [NOES, TURNS]
            .iter()
            .any(|all| all.split(' ').any(|no| no == word))
}

/// How many words of `text` say no.
fn noes(text: &str) -> usize {
    parted(text).0
}

/// How many words of `text` say no, and the others.
fn parted(text: &str) -> (usize, Vec<String>) {
    let (mut noes, mut others) = (0_usize, Vec::new());
    let mut words = words(text).into_iter().peekable();
    while let Some(word) = words.next() {
        let in_two = |next: &String| {
            let mut pairs = TURN_IN_TWO.split('|').filter_map(|two| two.split_once(' '));
            pairs.any(|two| two == (word.as_str(), next.as_str()))
        };
        if is_no(&word) || words.next_if(in_two).is_some() {
            noes = noes.saturating_add(1);
        } else {
            others.push(word);
        }
    }
    (noes, others)
}

/// Whether two memories say the opposite (#1480): "They don't eat nuts." and
/// "They eat nuts." They tell the same but for the words that say no, and those
/// don't even out: "don't forget that" does. It leans towards no: where one
/// tells anything more, they aren't taken for opposites.
pub(crate) fn opposed(one: &str, other: &str) -> bool {
    let ((noes, one), (others_noes, other)) = (parted(one), parted(other));
    let tells = |words: &[String]| {
        let with_a_no = |word: &&String| WITH_A_NO.split(' ').any(|with| with == *word);
        let telling = words.iter().filter(|word| !with_a_no(word));
        telling
            .flat_map(|word| compared_terms(word))
            .collect::<BTreeSet<String>>()
    };
    noes % 2 != others_noes % 2 && tells(&one) == tells(&other)
}

/// Whether `memory` looks turned, beside what the owner `said` in whole
/// sentences of theirs.
fn looks_turned(memory: &str, said: &str) -> bool {
    noes(memory) != noes(said)
}

/// Whether `proposal`, made of what `cites` quotes, looks turned beside what the
/// owner said there, in its words or in a reason. A reason that says something
/// else than they did is held to nothing.
pub(crate) fn turned(proposal: &Checked, cites: &[Cited], snapshot: &Snapshot) -> bool {
    let said = whole(cites, snapshot);
    let reasons = [&proposal.why, &proposal.how_to_apply];
    let mut reasons = reasons.into_iter().flatten();
    looks_turned(&proposal.content, &said)
        || reasons.any(|reason| supports(&said, reason) && looks_turned(reason, &said))
}

/// The owner's whole sentences that `cites` quotes from, each once, without what
/// starting a chat again put before their words.
fn whole(cites: &[Cited], snapshot: &Snapshot) -> String {
    let mut said = Vec::new();
    for (record, quote) in owners_words(cites, snapshot) {
        for (from, quote) in record.text.match_indices(quote) {
            let to = from.saturating_add(quote.len());
            for (at, sentence) in sentences(&record.text) {
                let one = (&record.handle, at, sentence);
                let is_quoted = at < to && from < at.saturating_add(sentence.len());
                if is_quoted && !said.contains(&one) {
                    said.push(one);
                }
            }
        }
    }
    let said: Vec<&str> = said
        .into_iter()
        .map(|(_, _, sentence)| sentence.trim_start_matches(KEPT_TITLE_AS_STARTED))
        .collect();
    said.join(" ")
}

#[cfg(test)]
#[path = "memory_turned_tests.rs"]
mod tests;
