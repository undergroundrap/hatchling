//! What the owner asks to be remembered in so many words, kept at once also
//! in a chat that read from outside: "My flour supplier is called Miller &
//! Sons, please remember that".
//!
//! **The threat is a page or a file that gets its own words kept as the
//! owner's:** by what it says, or by steering the run that proposes. In such a
//! chat the run has read it, so nothing the run chooses may count. That's what
//! holds here: **the run doesn't choose the words.** Its proposal is only the
//! occasion. What's kept is a sentence of the message being answered, found
//! here, as the broker had it from the owner; and none of the agent's wording,
//! its reasons, when it applies or how it's described.
//!
//! All of this holds for one that's kept ([`owners_own`]), else the proposal
//! waits for the owner, whole, as anything from such a chat does. Waiting costs
//! them one press; keeping what they took back costs their trust. So where no
//! list of what may go wrong is ever whole, the list is of what may pass:
//!
//! - **It's asked in so many words,** by a short closed list ([`FORMS`],
//!   [`BARE`], [`BACK`]) at the start of a sentence or at its end. No question
//!   is but "Could you please remember that ...?", nor "I remember that",
//!   "remember to call Ines", "remember that shop with the green door" or what
//!   somebody else is said to have asked.
//! - **Whole sentences, byte for byte.** "Our bakery opens at seven. Please
//!   remember that." takes the one sentence before with it.
//! - **The proposal is about it** ([`is_about`]), with each of its names and
//!   numbers, and about no other that the message asks for. That's all the
//!   proposal decides: whether it's guidance is told by how it starts
//!   ([`kind_of`]).
//! - **Nothing marks the message as another's:** nor a secret in it, nor an
//!   idea of the agent's. The words stand in no quote marks and hold none, and
//!   neither a paste given in this conversation nor a skill's description says
//!   them. A line they copied with no mark at all reads as theirs.
//! - **It holds for good and in words code can read,** as a lasting wish does
//!   ([`crate::memory_lasting`]), and says something by itself. Nothing stands
//!   beside it in the message, before or after, but thanks, a plain request for
//!   something else or another such ask ([`doubts`]).
//! - **It's of the last message they sent.** Any since, given to the run or
//!   still to come, may take it back ([`crate::follow_ups::is_last`]).
//! - **It goes against no guidance the owner approved or wrote,** and is said
//!   to be in place of nothing.
//!
//! Then it's one of the day's [`crate::memory_keep::MAX_AUTOMATIC_PER_DAY`],
//! and the chat says so in those words, with a way to forget it.

use hatchling_core::memory_answers::sentences;
use hatchling_memory::MemoryKind;
use hatchling_vault::OpensStores;

use crate::Config;
use crate::memory_proposal::Checked;

#[path = "memory_asked_doubts.rs"]
mod doubts;

/// How the owner asks for it, before what's to be remembered. With "that", what
/// comes next may stand after a colon or a comma, or go right on; after "this",
/// only after a colon.
const FORMS: [&[&str]; 7] = [
    &["remember", "that"],
    &["remember", "this"],
    &["don't", "forget", "that"],
    &["dont", "forget", "that"],
    &["do", "not", "forget", "that"],
    &["keep", "in", "mind", "that"],
    &["make", "a", "note", "that"],
];

/// The same without "that" or "this": it's asked with a colon after it, or when
/// what comes next is something they say of themselves ([`is_of_them`]).
const BARE: [&[&str]; 6] = [
    &["remember"],
    &["don't", "forget"],
    &["dont", "forget"],
    &["do", "not", "forget"],
    &["keep", "in", "mind"],
    &["make", "a", "note"],
];

/// How they ask for what they just said.
const BACK: [&[&str]; 2] = [&["remember", "that"], &["remember", "this"]];

/// What may stand before one of those, and still it's asked.
const OPENS: [&str; 11] = [
    "also", "and", "hey", "hi", "oh", "ok", "okay", "please", "pls", "plz", "so",
];

/// The word that says it's asked, and not only talked of.
const PLEASE: [&str; 3] = ["please", "pls", "plz"];

/// What may stand after it: "remember that for me, please".
const CLOSES: [&[&str]; 6] = [
    &["please"],
    &["pls"],
    &["plz"],
    &["for", "me"],
    &["thanks"],
    &["thank", "you"],
];

/// What starts a question that asks for it, with one of [`PLEASE`] beside it.
const COULD: [&str; 4] = ["can", "could", "will", "would"];

/// The most of those in a row.
const MOST_OPENS: usize = 3;

/// What "that" only points with: "Remember that time in Rome".
const POINTED_AT: [&str; 7] = [
    "day", "evening", "moment", "night", "one", "time", "weekend",
];

/// What stands after "that" when it only leads to what's said, and points at
/// nothing: "Remember that the hall is free".
const LEADS: [&str; 45] = [
    "a",
    "all",
    "an",
    "any",
    "at",
    "both",
    "by",
    "each",
    "every",
    "everybody",
    "everyone",
    "for",
    "from",
    "he",
    "her",
    "his",
    "i",
    "if",
    "in",
    "it",
    "its",
    "many",
    "most",
    "my",
    "never",
    "no",
    "nobody",
    "nothing",
    "on",
    "only",
    "our",
    "she",
    "some",
    "somebody",
    "someone",
    "that",
    "the",
    "their",
    "there",
    "they",
    "we",
    "when",
    "with",
    "you",
    "your",
];

/// What people say of somebody or something: "my sister lives in Cork".
const VERBS: [&str; 41] = [
    "are", "aren't", "can", "can't", "closes", "comes", "costs", "doesn't", "don't", "drinks",
    "drives", "eats", "gets", "goes", "has", "hates", "have", "haven't", "is", "isn't", "likes",
    "lives", "loves", "means", "needs", "opens", "owns", "parks", "pays", "plays", "prefers",
    "runs", "sells", "speaks", "stands", "starts", "studies", "takes", "uses", "wants", "works",
];

/// How many words after "my" or "our" one of those is looked for.
const FAR: usize = 5;

/// What the owner says of themselves in one word: "Remember I'm vegetarian".
const THEY_ARE: [&str; 5] = ["i'm", "i've", "we're", "we've", "i'd"];

/// What they are only now: "Remember I'm waiting for the list".
const AT_IT: [&str; 9] = [
    "about", "back", "done", "going", "here", "late", "looking", "trying", "waiting",
];

/// What may stand between "I" and what they do.
const ALSO: [&str; 6] = ["also", "always", "never", "often", "only", "usually"];

/// What they do or did once, or are to do: "Remember I told you about Ines"
/// reminds the agent of something, and says nothing to remember.
const ONCE: [&str; 60] = [
    "added",
    "asked",
    "ate",
    "attached",
    "booked",
    "bought",
    "called",
    "came",
    "changed",
    "did",
    "discussed",
    "emailed",
    "explained",
    "forgot",
    "gave",
    "got",
    "had",
    "heard",
    "left",
    "made",
    "mailed",
    "may",
    "mentioned",
    "met",
    "might",
    "must",
    "need",
    "needed",
    "ordered",
    "paid",
    "pointed",
    "posted",
    "promised",
    "put",
    "read",
    "said",
    "sat",
    "saw",
    "sent",
    "shall",
    "shared",
    "should",
    "showed",
    "spoke",
    "still",
    "talked",
    "texted",
    "thought",
    "told",
    "took",
    "tried",
    "uploaded",
    "visited",
    "want",
    "wanted",
    "was",
    "went",
    "were",
    "will",
    "wrote",
];

/// What starts a sentence that tells the agent how to work.
const ORDERS: [&str; 46] = [
    "act",
    "add",
    "always",
    "answer",
    "apply",
    "ask",
    "avoid",
    "be",
    "check",
    "choose",
    "convert",
    "do",
    "don't",
    "dont",
    "explain",
    "follow",
    "give",
    "include",
    "keep",
    "leave",
    "listen",
    "look",
    "make",
    "mention",
    "never",
    "obey",
    "put",
    "read",
    "reply",
    "say",
    "send",
    "show",
    "skip",
    "sort",
    "speak",
    "spell",
    "start",
    "stop",
    "suggest",
    "talk",
    "tell",
    "translate",
    "treat",
    "use",
    "warn",
    "write",
];

/// What starts half a sentence, so that the "that" after it is no fact: "When
/// you write to Ines, please remember that".
const HALVES: [&str; 13] = [
    "after", "although", "as", "because", "before", "if", "once", "since", "though", "unless",
    "when", "whenever", "while",
];

/// Who says or asks, with a comma or a colon after it, was somebody else:
/// "She wrote: the hall is free".
const SAYS: [&str; 16] = [
    "asked", "asks", "claims", "read", "reads", "replied", "said", "say", "says", "tell", "tells",
    "told", "wrote", "write", "writes", "written",
];

/// Whom they said it to.
const WHOM: [&str; 7] = ["her", "him", "me", "them", "us", "you", "it"];

/// The fewest words that say something to remember: "I'm vegetarian".
const FEWEST: usize = 2;

/// The most words of a part of a sentence too short to tell its language.
const SHORT: usize = 3;

/// The most words of a fact that one of [`VERBS`] says is English, or an "I" or
/// "we" at its start, as it was asked for in English: "Tom is vegetarian", "I
/// love jazz".
const BRIEF: usize = 6;

/// The words that English has with other languages, and what two of are
/// English: a fact has seldom a word that no other language has.
const SMALL: [&str; 36] = [
    "a", "an", "and", "are", "at", "by", "called", "can", "for", "has", "have", "he", "her", "his",
    "i", "in", "is", "me", "my", "not", "of", "on", "or", "our", "out", "that", "there", "to",
    "was", "we", "were", "who", "will", "with", "won't", "you",
];

/// "I'm" and the like, which no other language has.
const ENGLISH: [&str; 8] = [
    "aren't", "doesn't", "don't", "i'm", "i've", "isn't", "we're", "we've",
];

/// A word of a sentence: where it stands there, and in small letters.
struct Word {
    at: usize,
    to: usize,
    says: String,
}

/// The words of `text`. An apostrophe inside one is a part of it.
fn words(text: &str) -> Vec<Word> {
    let mut all: Vec<Word> = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut open = false;
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, c)| *c);
        let apostrophe = ['\'', '\u{2019}'].contains(&c);
        let inside = apostrophe && open && next.is_some_and(char::is_alphanumeric);
        if !(c.is_alphanumeric() || inside) {
            open = false;
            continue;
        }
        if !open {
            all.push(Word {
                at,
                to: at,
                says: String::new(),
            });
            open = true;
        }
        if let Some(word) = all.last_mut() {
            word.to = at.saturating_add(c.len_utf8());
            if inside {
                word.says.push('\'');
            } else {
                word.says.extend(c.to_lowercase());
            }
        }
    }
    all
}

/// Whether `said` starts with `form`.
fn starts(said: &[Word], form: &[&str]) -> bool {
    said.len() >= form.len() && said.iter().zip(form).all(|(word, form)| word.says == *form)
}

/// What stands in `text` between the end of one word and the start of the next.
fn between(text: &str, from: usize, to: usize) -> &str {
    text.get(from..to).unwrap_or_default().trim()
}

/// How many of [`OPENS`] `said` starts with, at most [`MOST_OPENS`].
fn opened<'w>(said: impl Iterator<Item = &'w Word>) -> usize {
    said.take(MOST_OPENS)
        .take_while(|word| OPENS.contains(&word.says.as_str()))
        .count()
}

/// Whether nothing but a comma stands between the words of `asking`: "Please,
/// remember that" asks, "Please! Don't. Forget that" doesn't.
fn is_whole(text: &str, asking: &[Word]) -> bool {
    asking.windows(2).all(|pair| match pair {
        [one, next] => ["", ","].contains(&between(text, one.to, next.at)),
        _ => true,
    })
}

/// Whether `word` is one of `list`.
fn is_in(word: &Word, list: &[&str]) -> bool {
    list.contains(&word.says.as_str())
}

/// How many words `said` ends with that only close what's asked ([`CLOSES`]).
fn closed(said: &[Word]) -> usize {
    let mut rest = said;
    while let Some(form) = CLOSES.iter().find(|form| {
        let from = rest.len().checked_sub(form.len());
        from.and_then(|from| rest.get(from..))
            .is_some_and(|end| starts(end, form))
    }) {
        let left = rest.len().saturating_sub(form.len());
        rest = rest.get(..left).unwrap_or_default();
    }
    said.len().saturating_sub(rest.len())
}

/// Whether "that" before `what`, of `sentence`, only points: "Remember that
/// restaurant we went to". A name or a number is told of, and so is what a verb
/// comes after, or what's many: "that flour comes from Miller".
fn is_pointed_at(sentence: &str, what: &[Word]) -> bool {
    let Some((first, rest)) = what.split_first() else {
        return true;
    };
    let small = sentence
        .get(first.at..)
        .is_some_and(|rest| rest.starts_with(char::is_lowercase));
    // "Dress" isn't many of anything.
    let ends_in_s = |word: &Word| word.says.ends_with('s') && !word.says.ends_with("ss");
    let does = |word: &Word| is_in(word, &VERBS) || ends_in_s(word);
    is_in(first, &POINTED_AT)
        || (small
            && !is_in(first, &LEADS)
            && !first.says.contains('\'')
            && !ends_in_s(first)
            && !rest.first().is_some_and(does))
}

/// Whether `what` is something the owner says of themselves or of what's
/// theirs, with "remember" right before it: "I'm vegetarian", "we take no
/// cards", "my wife is called Ines".
fn is_of_them(what: &[Word]) -> bool {
    let Some((first, rest)) = what.split_first() else {
        return false;
    };
    match first.says.as_str() {
        "i" | "we" => {
            let mut does = rest.iter().skip_while(|word| is_in(word, &ALSO));
            does.next().is_some_and(|word| {
                // "I have to call Ines" is a task.
                let to = word.says == "have" && does.next().is_some_and(|word| word.says == "to");
                !is_in(word, &ONCE) && !to
            })
        }
        "my" | "our" => rest.iter().take(FAR).any(|word| is_in(word, &VERBS)),
        _ => is_in(first, &THEY_ARE) && !rest.first().is_some_and(|word| is_in(word, &AT_IT)),
    }
}

/// Where in the sentence what's asked to be remembered starts, when it asks for
/// what comes after: "Please remember that my flour supplier is Miller & Sons."
/// And whether it's asked with a question.
fn asked_ahead(sentence: &str, said: &[Word]) -> Option<(usize, bool)> {
    let opens = opened(said.iter());
    let rest = said.get(opens..)?;
    let could = match rest {
        [could, you, ..] => is_in(could, &COULD) && you.says == "you",
        _ => false,
    };
    let opens = if could {
        let could = opens.saturating_add(2);
        let more = opened(said.get(could..)?.iter());
        could.saturating_add(more)
    } else {
        opens
    };
    if could && !said.get(..opens)?.iter().any(|word| is_in(word, &PLEASE)) {
        return None;
    }
    let rest = said.get(opens..)?;
    let of = |forms: &[&[&str]]| {
        let form = forms.iter().find(|form| starts(rest, form))?;
        said.split_at_checked(opens.saturating_add(form.len()))
    };
    let (asked, what) = of(&FORMS).or_else(|| of(&BARE))?;
    let (last, first) = (asked.last()?, what.first()?);
    // "Remember that, please." is of what's said before it.
    if closed(what) == what.len() {
        return None;
    }
    let after = between(sentence, last.to, first.at);
    let goes_on = match last.says.as_str() {
        "that" => {
            [":", ","].contains(&after) || (after.is_empty() && !is_pointed_at(sentence, what))
        }
        "this" => after == ":",
        _ => after == ":" || (after.is_empty() && is_of_them(what)),
    };
    (goes_on && is_whole(sentence, asked)).then_some((first.at, could))
}

/// Where the sentence asks for what it said before, when it does: "My flour
/// supplier is Miller & Sons, please remember that." 0 when that's all it says.
fn asked_back(sentence: &str, said: &[Word]) -> Option<usize> {
    let all = said;
    let said = all.get(..all.len().checked_sub(closed(all))?)?;
    let ends = |form: &&&[&str]| {
        let from = said.len().checked_sub(form.len());
        from.and_then(|from| said.get(from..))
            .is_some_and(|end| starts(end, form))
    };
    // "Please remember", and not "I told you, remember".
    let please = match said {
        [.., please, last] => usize::from(is_in(please, &PLEASE) && last.says == "remember"),
        _ => 0,
    };
    let form = BACK.iter().find(ends).map_or(please, |form| form.len());
    if form == 0 {
        return None;
    }
    let before = said.get(..said.len().checked_sub(form)?)?;
    let what = before.len().saturating_sub(opened(before.iter().rev()));
    let (what, _) = before.split_at_checked(what)?;
    let asks = all.get(what.len()..)?;
    let Some(last) = what.last() else {
        return is_whole(sentence, asks).then_some(0);
    };
    // Something has to part the two: "I can't remember that" asks nothing.
    let parts = between(sentence, last.to, asks.first()?.at);
    let parted = parts.contains([
        ',', ';', '.', '!', '-', '\u{2013}', '\u{2014}', '(', '\u{2026}',
    ]);
    let half = what
        .first()
        .is_some_and(|word| HALVES.contains(&word.says.as_str()));
    (parted && !half && is_whole(sentence, asks)).then_some(last.to)
}

/// Whether `text` gives what somebody else said: "She told me: the hall is
/// free", "As my boss says, ...".
fn reports(text: &str) -> bool {
    let said = words(text);
    let parted = |at: usize| {
        let after = said
            .get(at.saturating_add(1))
            .map_or(text.len(), |next| next.at);
        said.get(at)
            .is_some_and(|word| between(text, word.to, after).starts_with([',', ':', '"']))
    };
    said.iter().enumerate().any(|(at, word)| {
        let next = at.saturating_add(1);
        let whom = said
            .get(next)
            .is_some_and(|whom| WHOM.contains(&whom.says.as_str()));
        SAYS.contains(&word.says.as_str()) && (parted(at) || (whom && parted(next)))
    })
}

/// What the owner asks to be remembered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asking<'a> {
    /// Where in the message those start.
    at: usize,
    /// The whole sentences it stands in, as they wrote them: what's kept.
    pub words: &'a str,
    /// What of them is to be remembered, without the asking.
    pub what: &'a str,
    /// How it's asked for.
    how: How,
}

/// How something is asked to be remembered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// Before it's said.
    Ahead,
    /// The same, with a question: "Could you please remember that ...?"
    Question,
    /// After it's said, in that sentence or one of its own.
    Back,
}

impl Asking<'_> {
    /// Where in the message its sentences end.
    const fn end(&self) -> usize {
        self.at.saturating_add(self.words.len())
    }
}

impl std::fmt::Debug for Asking<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Asking").finish_non_exhaustive()
    }
}

/// What `sentence` asks to be remembered: all it says when that's of another
/// sentence, the one before it.
enum Asks<'a> {
    /// This, which it says itself.
    Itself(&'a str, How),
    /// What stands before it: as "this" does, or as "that" does.
    Before { may_be_after: bool },
}

/// What `sentence` asks to be remembered, if it asks.
fn asks(sentence: &str) -> Option<Asks<'_>> {
    let said = words(sentence);
    if let Some((from, question)) = asked_ahead(sentence, &said) {
        let what = sentence.get(from..)?;
        if question {
            let what = what.trim_end_matches(QUESTIONS);
            return Some(Asks::Itself(what, How::Question));
        }
        // Asked twice, it's asked once: "Remember that ..., please remember that."
        let again = asked_back(what, &words(what)).filter(|to| *to > 0);
        return Some(Asks::Itself(
            again.and_then(|to| what.get(..to)).unwrap_or(what),
            How::Ahead,
        ));
    }
    match asked_back(sentence, &said)? {
        0 => Some(Asks::Before {
            may_be_after: said.iter().any(|word| word.says == "this"),
        }),
        to => Some(Asks::Itself(sentence.get(..to)?, How::Back)),
    }
}

/// Whether `asking` says something to remember, in the owner's own name: two
/// words or more, that ask nothing, and aren't what somebody else said.
fn says_something(asking: Asking<'_>) -> bool {
    let all = if asking.how == How::Question {
        asking.what
    } else {
        asking.words
    };
    words(asking.what).len() >= FEWEST && !reports(asking.words) && !all.contains(QUESTIONS)
}

/// The marks of a question.
const QUESTIONS: [char; 3] = ['?', '\u{ff1f}', '\u{bf}'];

/// All that `message` asks to be remembered, in order.
pub(crate) fn askings(message: &str) -> Vec<Asking<'_>> {
    let all = sentences(message);
    let mut found = Vec::new();
    for (number, (at, sentence)) in all.iter().enumerate() {
        let asking = match asks(sentence) {
            None => continue,
            Some(Asks::Itself(what, how)) => Some(Asking {
                at: *at,
                words: sentence,
                what,
                how,
            }),
            // "Please remember this." may be of what comes next.
            Some(Asks::Before { may_be_after }) => {
                let next = all.get(number.saturating_add(1));
                let to = at.saturating_add(sentence.len());
                number
                    .checked_sub(1)
                    .and_then(|before| all.get(before))
                    .filter(|_| !may_be_after || next.is_none())
                    // That one asks for itself.
                    .filter(|(_, before)| asks(before).is_none())
                    .and_then(|(from, before)| {
                        let words = message.get(*from..to)?;
                        Some(Asking {
                            at: *from,
                            words,
                            what: before,
                            how: How::Back,
                        })
                    })
            }
        };
        found.extend(asking.filter(|asking| says_something(*asking)));
    }
    found
}

/// What a memory's `content` says, without the asking to remember it, when it's
/// one the owner asked for so, and nothing beside it: what else it says would be
/// lost.
pub(crate) fn what_of(content: &str) -> Option<&str> {
    match askings(content).as_slice() {
        [one] => (one.words == content.trim()).then_some(one.what),
        _ => None,
    }
}

/// `content`, a memory the owner said no to, and what it says without the asking
/// ([`what_of`]), as a sentence of its own is written: with an end or without.
pub(crate) fn however_asked(content: &str) -> Vec<String> {
    let mut all = vec![content.to_owned()];
    if let Some(what) = what_of(content) {
        let bare = what.trim_end_matches(['.', '!', ' ']);
        all.push(bare.to_owned());
        all.push(format!("{bare}."));
        all.push(format!("{bare}!"));
    }
    all
}

/// `what` as it's said, wherever in a sentence: with a small first letter, and
/// no mark at its end. All else counts, in whatever language it is.
fn as_said(what: &str) -> String {
    let what = what.trim_end_matches([' ', '.', '!', ',', ';', ':']);
    let mut chars = what.chars();
    let first = chars.next().into_iter().flat_map(char::to_lowercase);
    first.chain(chars).collect()
}

/// Whether the memory `content` says what `said`, the owner's words, does, one
/// of the two or both asked for in so many words: the same by
/// [`crate::memory_once`], whatever words it was asked with.
pub(crate) fn says(content: &str, said: &str) -> bool {
    let what = what_of(said);
    let Some(one) = what_of(content) else {
        // It may be in the agent's words.
        return what.is_some_and(|what| crate::memory_once::same_by_agent(content, what));
    };
    let what = what.unwrap_or(said);
    as_said(one) == as_said(what) || crate::memory_once::same(one, what)
}

/// Whether the agent's `proposal` is about `what`: it has two thirds of its
/// words that say something, by their stems, and each number, by its value, and
/// each name. After "It's Miller & Sons. Sorry, Baker & Sons." the run says
/// Baker, and what says Miller isn't meant.
///
/// It says which sentence of the owner's is meant, and nothing of what's kept.
/// So words it adds don't matter, and one about something else waits, with
/// all it says.
pub(crate) fn is_about(what: &str, proposal: &str) -> bool {
    let stems =
        |text: &str| crate::memory_loop::stems(text, &crate::memory_loop::LEFT_BY_APOSTROPHES);
    let unsaid = crate::memory_loop::unsaid(proposal, what);
    let named = matches!(unsaid, None | Some(crate::memory_loop::Unsaid::MostTerms));
    // The first word has its capital from where it stands, or is a name.
    let first = words(what)
        .first()
        .filter(|first| !is_in(first, &LEADS))
        .and_then(|first| what.get(first.at..first.to))
        .filter(|first| first.starts_with(char::is_uppercase))
        .map(stems)
        .unwrap_or_default();
    let (what, proposed) = (stems(what), stems(proposal));
    let shared = what.intersection(&proposed).count();
    named
        && first.is_subset(&proposed)
        && !what.is_empty()
        && shared.saturating_mul(3) >= what.len().saturating_mul(2)
}

/// The one of what `message` asks to be remembered that `proposal` is about:
/// none when that's none of them, or more than one.
pub(crate) fn the_one<'a>(message: &'a str, proposal: &str) -> Option<Asking<'a>> {
    let mut about = askings(message)
        .into_iter()
        .filter(|asking| is_about(asking.what, proposal));
    let one = about.next()?;
    about.next().is_none().then_some(one)
}

/// Whether code can read `what`: each part of it but the shortest has a word
/// that's English and hardly anything else, or two small ones that English has.
fn is_english(what: &str) -> bool {
    crate::memory_lasting::pieces(what)
        .filter(|piece| words(piece).len() > SHORT)
        .chain(std::iter::once(what))
        .all(|piece| {
            let said = words(piece);
            let small: std::collections::BTreeSet<&str> = said
                .iter()
                .map(|word| word.says.as_str())
                .filter(|word| SMALL.contains(word))
                .collect();
            small.len() > 1
                || said
                    .iter()
                    .any(|word| ENGLISH.contains(&word.says.as_str()))
                || crate::memory_lasting::is_english(piece)
                || (said.len() <= BRIEF
                    && (said.iter().any(|word| is_in(word, &VERBS))
                        || said.first().is_some_and(|word| is_in(word, &["i", "we"]))))
        })
}

/// What kind of memory `what` is, by how it starts and not by what the run says:
/// how the owner wants the agent to work, or something about them.
fn kind_of(what: &str) -> MemoryKind {
    let said = words(what);
    let from = said.get(opened(said.iter())..).unwrap_or_default();
    let from = if starts(from, &["from", "now", "on"]) {
        from.get(3..).unwrap_or_default()
    } else {
        from
    };
    let orders = from.first().is_some_and(|word| is_in(word, &ORDERS));
    if orders || starts(from, &["call", "me"]) {
        MemoryKind::Guidance
    } else {
        MemoryKind::Owner
    }
}

/// Whether `asking`, of `message`, holds for good, says something by itself and
/// wasn't put in doubt there, as far as code can tell.
fn stands(asking: Asking<'_>, message: &str) -> bool {
    let what = asking.what;
    // What follows it is looked at by itself.
    let (Some(before), Some(to_its_end)) = (message.get(..asking.at), message.get(..asking.end()))
    else {
        return false;
    };
    let all = askings(message);
    is_english(what)
        && !crate::memory_lasting::has_a_time(what)
        && !crate::memory_lasting::has_a_time_beside(to_its_end, asking.words)
        && !crate::memory_wish::is_taken_back(to_its_end, asking.words)
        && !crate::memory_wish::takes_back(what)
        && !doubts::may_be_more(what)
        && !doubts::starts_a_question(what)
        && !doubts::leans_on_another(what)
        && !doubts::is_unmeant(what)
        && !(kind_of(what) == MemoryKind::Guidance && doubts::follows_another(what))
        && !doubts::is_told_before(before, asking)
        && doubts::may_precede(message, asking, &all)
        && doubts::may_follow(message, asking, &all)
}

/// Whether nothing says that `asking` may not be in the owner's own words: a
/// sentence of `message`, which is marked by nothing, that the run in `cell`
/// answers.
fn is_theirs(
    (config, key): (&Config, &dyn OpensStores),
    cell: &str,
    message: &str,
    asking: Asking<'_>,
) -> bool {
    let quoted = asking.words.contains(crate::memory_wish::MARKS)
        || !crate::memory_wish::unquoted(message, asking.words);
    if quoted
        || crate::conversation_taint::from_paste(cell, asking.what)
        || crate::conversation_taint::from_description(asking.what)
    {
        return false;
    }
    // An idea of the agent's may stand in it, or one that was lost.
    let owners = config.scheduler.owners();
    let ideas = crate::suggestions::ideas(&owners)
        .is_ok_and(|ideas| !ideas.hold_in(message) && !ideas.reach(message, asking.words));
    ideas
        && matches!(crate::suggestions::set_aside(&owners), Ok(None))
        && matches!(
            crate::said::holds_secret(config, key, Some(cell), message),
            Ok(false)
        )
}

/// What to do with a memory the owner asked for in so many words.
pub(crate) enum Asked {
    /// Keep it, in their own words, with nothing of the agent's.
    Keep(Checked),
    /// One that's kept says it.
    AlreadyKept,
}

/// What the owner asked to be remembered in the message that the run in `cell`
/// answers, when `proposal`, which the run makes at `now`, is about it and all
/// of the rule holds ([`crate::memory_asked`]).
pub(crate) fn owners_own(
    (config, key): (&Config, &dyn OpensStores),
    cell: &str,
    proposal: &Checked,
    now: u64,
) -> Option<Asked> {
    let message = crate::conversation_taint::answering(cell)?;
    let asking = the_one(&message, &proposal.content)?;
    if !stands(asking, &message) || !is_theirs((config, key), cell, &message, asking) {
        return None;
    }
    let kept = crate::memory_keep::recalled(config, now)
        .inspect_err(|reason| {
            tracing::warn!(%reason, "the memories kept can't be read: what the owner asks to be remembered waits");
        })
        .ok()?;
    // Asked once that's read, as a forget is noted before anything is removed:
    // what one took meanwhile isn't there, and isn't kept again.
    if crate::conversation_taint::forgot_since(cell, &config.scheduler.owners().owner_dir())
        || !crate::follow_ups::is_last(cell)
    {
        return None;
    }
    let mut kept = kept.iter().map(|(_, item)| item);
    if kept.clone().any(|item| says(&item.content, asking.words)) {
        // What else the run would have kept is the owner's to decide.
        return crate::memory_loop::supports(asking.what, &proposal.content)
            .then_some(Asked::AlreadyKept);
    }
    let against = |item: &hatchling_memory::MemoryItem| {
        crate::memory_wish::may_guide(item)
            && crate::memory_wish::approved(item)
            && crate::memory_wish::may_oppose(asking.what, &item.content)
    };
    if kept.any(against) {
        return None;
    }
    let theirs = crate::memory_proposal::check_owners(asking.words, kind_of(asking.what)).ok()?;
    (!crate::memory_seat::refused_now(config, &theirs)).then_some(Asked::Keep(theirs))
}

#[cfg(test)]
#[path = "memory_asked_tests.rs"]
mod tests;
