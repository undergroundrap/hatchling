//! What has a sentence wait that the owner asked to be remembered in so many
//! words ([`crate::memory_asked`]), though it reads as theirs and as lasting:
//!
//! - **They may have taken it back**, in the same message ([`is_doubted`]) or
//!   since ([`puts_in_doubt`]). Any no in a message since counts: what's lost then is
//!   a press on the Memory page, and what's kept against their word is a
//!   memory they'd have to find.
//! - **They may not know it themselves**: a question in the same message that
//!   points at it, as "Should I trust it?" does.
//! - **It means nothing by itself**, or says what somebody else did
//!   ([`leans_on_another`]): "He is allergic to nuts."

use super::words;

/// What says no in a message by itself, beside [`crate::memory_wish::SAYS_NO`],
/// where what an apostrophe leaves of "don't" is.
const NOT_SO: [&str; 18] = [
    "didnt", "doesnt", "dont", "false", "isnt", "joke", "joking", "kidding", "meant", "mistake",
    "nah", "nope", "oops", "sorry", "typo", "untrue", "wasnt", "wont",
];

/// What starts a sentence that takes the one before back.
const TURNS: [&str; 9] = [
    "actually", "hold", "nah", "no", "nope", "oops", "sorry", "wait", "wrong",
];

/// What the owner says no to when they don't want it kept.
const KEEPING: [&str; 7] = [
    "believe", "keep", "note", "remember", "save", "store", "trust",
];

/// What a question about something beside it points with, or asks.
const ASKS_OF_IT: [&str; 11] = [
    "correct", "it", "real", "right", "that", "them", "these", "they", "this", "those", "true",
];

/// What starts a sentence that needs the one before it.
const LEANS: [&str; 17] = [
    "he", "her", "hers", "him", "his", "it", "its", "she", "such", "that", "their", "theirs",
    "them", "these", "they", "this", "those",
];

/// What says which one of some that were named before.
const WHICH_ONE: [&str; 9] = [
    "first", "last", "next", "other", "same", "second", "that", "third", "this",
];

/// What a sentence has that says what somebody else says.
const TOLD: [&str; 19] = [
    "asked", "asks", "claims", "email", "emails", "letter", "mail", "mails", "read", "reads",
    "replied", "said", "say", "says", "tells", "told", "writes", "written", "wrote",
];

/// Whether `said`, a message the owner sent since, says no to anything, or asks
/// about something it points at.
pub(super) fn puts_in_doubt(said: &str) -> bool {
    let no = |word: &String| {
        let word = word.as_str();
        crate::memory_wish::SAYS_NO.contains(&word) || NOT_SO.contains(&word)
    };
    crate::memory_loop::words(said).iter().any(no)
        || pieces(said).any(turns)
        || questions(said).into_iter().any(asks_of_it)
}

/// `text` in its sentences, in any that code may read in it.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    crate::memory_lasting::pieces(text)
}

/// Whether `sentence` starts with a word that takes back.
fn turns(sentence: &str) -> bool {
    let said = words(sentence);
    let first = said.get(super::opened(said.iter()));
    first.is_some_and(|word| TURNS.contains(&word.says.as_str()))
}

/// Whether `text` says that something isn't meant.
fn is_in_jest(text: &str) -> bool {
    let said = crate::memory_loop::words(text);
    let is = |word: &String| ["false", "joke", "joking", "kidding", "untrue"].contains(&&**word);
    said.iter().any(is)
        || said.windows(2).any(|two| match two {
            [no, so] => ["not", "t"].contains(&&**no) && ["true", "right"].contains(&&**so),
            _ => false,
        })
}

/// Whether `text` says no to keeping something: to `it` alone, when that's
/// asked, as "we don't keep a cat" does no such thing.
fn is_not_to_be_kept(text: &str, it: bool) -> bool {
    let said = crate::memory_loop::words(text);
    let no = said
        .iter()
        .position(|word| ["dont", "never", "no", "not", "t", "without"].contains(&&**word));
    no.and_then(|no| said.get(no..)).is_some_and(|rest| {
        rest.iter().enumerate().any(|(at, word)| {
            let next = at.checked_add(1).and_then(|next| rest.get(next));
            let points = next.is_none_or(|next| ASKS_OF_IT.contains(&next.as_str()));
            KEEPING.contains(&word.as_str()) && (!it || points)
        })
    })
}

/// Whether something in `message` has the sentences `asked` in doubt: they ask
/// about it, say not to keep it, or take it back after it.
pub(super) fn is_doubted(message: &str, asked: &str) -> bool {
    let Some((before, after)) = message.split_once(asked) else {
        return true;
    };
    is_in_jest(asked)
        || is_not_to_be_kept(asked, true)
        || [before, after].into_iter().any(|beside| {
            questions(beside).into_iter().any(asks_of_it)
                || pieces(beside).any(|piece| is_not_to_be_kept(piece, false))
        })
        || is_in_jest(after)
        || pieces(after).any(turns)
}

/// Whether `question` points at something, or asks whether it's so.
fn asks_of_it(question: &str) -> bool {
    let of_it = |word: &String| ASKS_OF_IT.contains(&word.as_str());
    crate::memory_loop::words(question).iter().any(of_it)
}

/// The questions in `text`.
fn questions(text: &str) -> Vec<&str> {
    const MARKS: [char; 2] = ['?', '\u{ff1f}'];
    let mut parts: Vec<&str> = text.split(MARKS).collect();
    // What's after the last mark asks nothing.
    parts.pop();
    parts
        .into_iter()
        .filter_map(|part| pieces(part).last())
        .collect()
}

/// Whether `what` means nothing without what's said before it.
pub(super) fn leans_on_another(what: &str) -> bool {
    let said = crate::memory_loop::words(what);
    let leans = said
        .first()
        .is_some_and(|word| LEANS.contains(&word.as_str()));
    let one_of_them = said.windows(2).any(|two| match two {
        [which, one] => WHICH_ONE.contains(&which.as_str()) && ["one", "ones"].contains(&&**one),
        _ => false,
    });
    let of_two = |word: &String| ["former", "latter"].contains(&&**word);
    leans || one_of_them || said.iter().any(of_two)
}

/// Whether the sentence of `message` just before `asked` says what somebody
/// else says: "This is what the mail claims." "Tell me ..." asks the agent.
pub(super) fn is_told_before(message: &str, asked: &str) -> bool {
    let before = message.split_once(asked).map(|(before, _)| before);
    let last = before.and_then(|before| {
        pieces(before)
            .filter(|piece| piece.contains(char::is_alphanumeric))
            .last()
    });
    last.is_some_and(|last| {
        let said = crate::memory_loop::words(last);
        said.iter().any(|word| TOLD.contains(&word.as_str()))
    })
}
