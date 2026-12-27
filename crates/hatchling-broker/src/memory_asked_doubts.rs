//! What has a sentence wait that the owner asked to be remembered in so many
//! words ([`crate::memory_asked`]), though it reads as theirs and as lasting:
//!
//! - **What stands beside it** in the same message, after it or before, may take
//!   it back, ask about it, or say that it's a game, a draft or somebody else's,
//!   in more ways than a list has. So the list is of what may stand there
//!   ([`may_follow`], [`may_precede`]): thanks, a greeting, another such ask, or
//!   a plain request for something else. Beside all else it waits: what's lost
//!   then is a press on the Memory page, and what's kept against their word is a
//!   memory they'd have to find. Thanks for a mail may stand before what that
//!   mail says ([`is_told_before`]).
//! - **It isn't a fact by itself**: it means nothing without another sentence
//!   ([`leans_on_another`]), asks something ([`starts_a_question`]), says that
//!   it isn't meant ([`is_unmeant`]), or has the agent do what something says
//!   that isn't there ([`follows_another`]).

use super::{Asking, How, Word, is_in, starts, words};

/// What starts a part of a sentence that takes the one before back.
const TURNS: [&str; 9] = [
    "actually", "hold", "nah", "no", "nope", "oops", "sorry", "wait", "wrong",
];

/// What the owner says no to when they don't want it kept.
const KEEPING: [&str; 7] = [
    "believe", "keep", "note", "remember", "save", "store", "trust",
];

/// What points at the fact itself, after one of those.
const AT_IT: [&str; 7] = ["it", "that", "them", "these", "they", "this", "those"];

/// What may stand before a fact, and says nothing of it: "Oh, he is Tom".
const SKIPPED: [&str; 13] = [
    "ah", "also", "and", "but", "hey", "hi", "hm", "hmm", "oh", "ok", "okay", "please", "well",
];

/// What starts a sentence that needs the one before it, or that's said to whoever
/// reads it, as a copied "Your order is on hold" is.
const LEANS: [&str; 28] = [
    "both", "he", "her", "hers", "him", "his", "it", "its", "mine", "no", "same", "she", "so",
    "such", "that", "their", "theirs", "them", "then", "there", "these", "they", "this", "those",
    "yes", "you", "your", "yours",
];

/// What says which one of some that were named before.
const WHICH_ONE: [&str; 9] = [
    "first", "last", "next", "other", "same", "second", "that", "third", "this",
];

/// What starts a question.
const ASKS: [&str; 32] = [
    "am", "are", "aren't", "can", "can't", "could", "did", "didn't", "do", "does", "doesn't",
    "had", "has", "have", "how", "is", "isn't", "may", "should", "was", "were", "what", "when",
    "where", "which", "who", "whom", "whose", "why", "will", "won't", "would",
];

/// What a sentence has that says what somebody else says.
const TOLD: [&str; 19] = [
    "asked", "asks", "claims", "email", "emails", "letter", "mail", "mails", "read", "reads",
    "replied", "said", "say", "says", "tells", "told", "writes", "written", "wrote",
];

/// What starts what the owner says of themselves or of what's theirs.
const OF_THEM: [&str; 9] = [
    "i", "i'd", "i'm", "i've", "my", "our", "we", "we're", "we've",
];

/// What has words of its own, that guidance may hand the agent on to.
const HOLDS_WORDS: [&str; 14] = [
    "article",
    "attachment",
    "document",
    "email",
    "file",
    "letter",
    "link",
    "list",
    "mail",
    "message",
    "page",
    "pdf",
    "site",
    "website",
];

/// What stands before one of those when it's any, or the owner's own: "sign
/// each letter with Sam".
const ANY: [&str; 7] = ["a", "an", "any", "each", "every", "my", "our"];

/// What stands before many of them when they're some that were meant.
const THOSE: [&str; 8] = [
    "her", "his", "its", "the", "their", "these", "this", "those",
];

/// What says that something has words to go by: "as my mail says".
const TOLD_BY: [&str; 6] = ["asks", "says", "tell", "tells", "told", "written"];

/// What guidance has in it when what it asks stands elsewhere: "do whatever Tom
/// says", "answer as above".
const ELSEWHERE: [&str; 11] = [
    "above",
    "below",
    "how",
    "there",
    "what",
    "whatever",
    "where",
    "which",
    "whichever",
    "who",
    "whoever",
];

/// What people greet with, before a name too: "Good morning, Rook!"
const GREETS: [&str; 7] = [
    "afternoon",
    "evening",
    "good",
    "hello",
    "hey",
    "hi",
    "morning",
];

/// What people thank and take leave with.
const MANNERS: [&str; 35] = [
    "a",
    "afternoon",
    "and",
    "bye",
    "cheers",
    "day",
    "evening",
    "for",
    "good",
    "goodbye",
    "great",
    "have",
    "hello",
    "help",
    "hey",
    "hi",
    "lot",
    "me",
    "morning",
    "much",
    "nice",
    "night",
    "ok",
    "okay",
    "please",
    "pls",
    "plz",
    "so",
    "ta",
    "thank",
    "thanks",
    "thx",
    "very",
    "weekend",
    "you",
];

/// What may stand before a request: "Now book a table."
const FIRST: [&str; 14] = [
    "also", "and", "hey", "next", "now", "oh", "ok", "okay", "please", "pls", "plz", "so",
    "thanks", "then",
];

/// What starts a plain request for something else.
const REQUESTS: [&str; 21] = [
    "add",
    "book",
    "build",
    "buy",
    "compare",
    "convert",
    "create",
    "draft",
    "explain",
    "find",
    "order",
    "plan",
    "print",
    "remind",
    "schedule",
    "send",
    "show",
    "suggest",
    "tell",
    "translate",
    "write",
];

/// The most words of a request that's too short to have a name or a number in it:
/// "Write F13 please" may say what's right.
const CURT: usize = 4;

/// Those that only look for something: such a one may be of the same thing, as
/// "suggest a vegetarian recipe" is after "I'm vegetarian".
const SEEKS: [&str; 4] = ["find", "suggest", "what's", "whats"];

/// What a request has in it that points back, or takes something back.
const POINTS_BACK: [&str; 34] = [
    "again", "correct", "don't", "dont", "first", "forget", "if", "ignore", "instead", "it", "its",
    "mean", "meant", "never", "not", "rather", "really", "right", "same", "scrap", "still", "sure",
    "that", "them", "these", "they", "this", "those", "true", "truth", "what", "whether",
    "without", "wrong",
];

/// The signs people put after something that leave it as it is: a smile, a
/// thumb up, folded hands, a heart. Any other may mean the opposite.
const FRIENDLY: [char; 10] = [
    '\u{1f600}',
    '\u{1f603}',
    '\u{1f604}',
    '\u{1f60a}',
    '\u{1f642}',
    '\u{1f44d}',
    '\u{1f64f}',
    '\u{1f389}',
    '\u{2764}',
    '\u{fe0f}',
];

/// What a face that's typed starts with, and the ones that smile.
const EYES: [char; 3] = [':', ';', '='];
const SMILES: [&str; 2] = [":)", ":-)"];

/// Whether `message` has a sign in it that may mean the opposite of what it says,
/// as it is or typed: ";)".
fn has_a_doubtful_sign(message: &str) -> bool {
    let mut signs = message
        .chars()
        .filter(|c| *c >= '\u{2190}' && !c.is_alphanumeric());
    signs.any(|sign| !FRIENDLY.contains(&sign))
        || message.split_whitespace().any(|part| {
            let end = part
                .rsplit(char::is_alphanumeric)
                .next()
                .unwrap_or_default();
            let face = end.trim_start_matches(|c| !EYES.contains(&c));
            face.len() > 1 && !SMILES.contains(&face.trim_end_matches(['.', ',', '!']))
        })
}

/// What a stop is after inside a sentence: "Dr. Smith".
const TITLES: [&str; 6] = ["dr", "mr", "mrs", "ms", "prof", "st"];

/// Whether `text` may be more than one sentence, though it's read as one, as
/// after a number: "my bay is F12. Ah no, F13".
pub(super) fn may_be_more(text: &str) -> bool {
    let text = text.trim();
    text.match_indices(['.', '!', '?', '\u{2026}'])
        .any(|(at, mark)| {
            let after = text.get(at.saturating_add(mark.len())..);
            let before = text.get(..at).map(words).unwrap_or_default();
            let title = mark == "." && before.last().is_some_and(|word| is_in(word, &TITLES));
            !title && after.is_some_and(|after| after.starts_with(char::is_whitespace))
        })
}

/// `text` in its sentences, in any that code may read in it.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    crate::memory_lasting::pieces(text)
}

/// Whether nothing that stands after `asking` in `message` may take it back or ask
/// about it: there's nothing, or only what's known not to.
///
/// `others` are all that the message asks to be remembered.
pub(super) fn may_follow(message: &str, asking: Asking<'_>, others: &[Asking<'_>]) -> bool {
    !has_a_doubtful_sign(message)
        && hatchling_core::memory_answers::sentences(message)
            .into_iter()
            .filter(|(at, _)| *at >= asking.end())
            .all(|(at, sentence)| {
                let changes = |what: &str| crate::memory_wish::changes(what, sentence);
                let leaves_it = || match (one_at(others, at), request(sentence)) {
                    (Some(other), _) => {
                        !leans_on_another(other.what)
                            && !may_be_more(other.what)
                            && !turns(sentence)
                            && !changes(asking.what)
                    }
                    (None, Some(first)) if SEEKS.contains(&first.as_str()) => !changes(""),
                    (None, request) => request.is_some() && !changes(asking.what),
                };
                is_mannerly(sentence) || leaves_it()
            })
}

/// Whether nothing that stands before `asking` in `message` may say that it isn't
/// meant, or isn't theirs: there's nothing, or only what's known not to.
///
/// `others` are all that the message asks to be remembered.
pub(super) fn may_precede(message: &str, asking: Asking<'_>, others: &[Asking<'_>]) -> bool {
    hatchling_core::memory_answers::sentences(message)
        .into_iter()
        .filter(|(at, _)| *at < asking.at)
        .all(|(at, sentence)| {
            // What comes after one may be what's to be translated.
            let translates = words(sentence).iter().any(|word| word.says == "translate");
            let leaves_it = || {
                one_at(others, at).is_some()
                    || is_mannerly(sentence)
                    || is_thanks(sentence)
                    || greets(sentence)
                    || request(sentence).is_some()
            };
            !translates && leaves_it()
        })
}

/// The one of `others` that stands at `at` in its message.
fn one_at<'o, 'm>(others: &'o [Asking<'m>], at: usize) -> Option<&'o Asking<'m>> {
    others
        .iter()
        .find(|other| (other.at..other.end()).contains(&at))
}

/// Whether `sentence` starts as one does that takes something back: "Sorry, ...".
fn turns(sentence: &str) -> bool {
    begun(&words(sentence))
        .first()
        .is_some_and(|word| is_in(word, &TURNS))
}

/// Whether `sentence` starts with thanks, asks nothing, and doesn't say that
/// something isn't meant or isn't to be kept.
fn is_thanks(sentence: &str) -> bool {
    let said = words(sentence);
    (starts(&said, &["thanks"]) || starts(&said, &["thank", "you"]))
        && !sentence.contains(super::QUESTIONS)
        && !is_unmeant(sentence)
}

/// Whether `sentence` greets somebody by a name: "Hi Rook!"
fn greets(sentence: &str) -> bool {
    words(sentence).split_last().is_some_and(|(name, before)| {
        !before.is_empty()
            && before.iter().all(|word| is_in(word, &GREETS))
            && is_named(sentence, name)
            && !sentence.contains(super::QUESTIONS)
    })
}

/// Whether `word`, of `sentence`, has a number in it or starts with a capital.
fn is_named(sentence: &str, word: &Word) -> bool {
    let as_written = sentence.get(word.at..word.to).unwrap_or_default();
    as_written.starts_with(char::is_uppercase) || as_written.contains(char::is_numeric)
}

/// Whether `sentence` only thanks, greets or takes leave.
fn is_mannerly(sentence: &str) -> bool {
    !sentence.contains(super::QUESTIONS) && words(sentence).iter().all(|word| is_in(word, &MANNERS))
}

/// What `sentence` starts to ask with, when it plainly asks for something, and
/// has nothing in it that points at what was said before: "Now book a table."
fn request(sentence: &str) -> Option<String> {
    let all = words(sentence);
    let from = all.iter().take_while(|word| is_in(word, &FIRST)).count();
    let said = match all.get(from..)? {
        [could, you, rest @ ..] if is_in(could, &super::COULD) && you.says == "you" => {
            let also = |word: &&Word| word.says == "also" || is_in(word, &super::PLEASE);
            rest.get(rest.iter().take_while(also).count()..)?
        }
        said => said,
    };
    let (first, rest) = said.split_first()?;
    // "Book, F13." asks for nothing.
    let goes_on = super::between(sentence, first.to, rest.first()?.at).is_empty();
    let asks = is_in(first, &["what's", "whats"]) || (goes_on && is_in(first, &REQUESTS));
    let curt = said.len() <= CURT && rest.iter().any(|word| is_named(sentence, word));
    let back = |word: &Word| is_in(word, &POINTS_BACK) || is_in(word, &TURNS);
    (asks && !curt && !may_be_more(sentence) && !said.iter().any(back)).then(|| first.says.clone())
}

/// Whether `what` says that it isn't meant, or isn't to be kept, or takes back
/// what it starts with: "my bay is F12, no, F13".
pub(super) fn is_unmeant(what: &str) -> bool {
    let turns = |part: &str| words(part).first().is_some_and(|word| is_in(word, &TURNS));
    is_in_jest(what)
        || is_not_to_be_kept(what)
        || what
            .split([',', ';', '(', '\u{2013}', '\u{2014}', '\u{2026}'])
            .flat_map(|part| part.split(" - "))
            .skip(1)
            .any(turns)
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

/// Whether `text` says no to keeping it: "we don't keep a cat" does no such thing.
fn is_not_to_be_kept(text: &str) -> bool {
    let said = crate::memory_loop::words(text);
    let no = said
        .iter()
        .position(|word| ["dont", "never", "no", "not", "t", "without"].contains(&&**word));
    no.and_then(|no| said.get(no..)).is_some_and(|rest| {
        rest.iter().enumerate().any(|(at, word)| {
            let next = at.checked_add(1).and_then(|next| rest.get(next));
            KEEPING.contains(&word.as_str())
                && next.is_none_or(|next| AT_IT.contains(&next.as_str()))
        })
    })
}

/// The words of a fact, `said`, from the one that says something of it.
fn begun(said: &[Word]) -> &[Word] {
    let from = said.iter().take_while(|word| is_in(word, &SKIPPED)).count();
    said.get(from..).unwrap_or_default()
}

/// Whether `word` is one of `list`, or that with "'s" and the like after it.
fn is_of(word: &Word, list: &[&str]) -> bool {
    let bare = word.says.split('\'').next().unwrap_or_default();
    is_in(word, list) || (!word.says.ends_with("'t") && list.contains(&bare))
}

/// Whether `what` means nothing without what's said before it.
pub(super) fn leans_on_another(what: &str) -> bool {
    let said = words(what);
    let leans = match begun(&said) {
        [the, same, ..] if the.says == "the" && same.says == "same" => true,
        [first, ..] => is_of(first, &LEANS),
        [] => true,
    };
    let one_of_them = said.windows(2).any(|two| match two {
        [which, one] => is_in(which, &WHICH_ONE) && is_in(one, &["one", "ones"]),
        _ => false,
    });
    leans || one_of_them || said.iter().any(|word| is_in(word, &["former", "latter"]))
}

/// Whether `what` starts as a question does, with its mark or without: "Do not
/// ..." asks nothing.
pub(super) fn starts_a_question(what: &str) -> bool {
    match begun(&words(what)) {
        [first, next, ..] if first.says == "do" && next.says == "not" => false,
        [first, ..] => is_of(first, &ASKS),
        [] => false,
    }
}

/// Whether `what`, guidance, has the agent go by something that isn't in it: what
/// a page, a mail or the like says, or what stands elsewhere. That may say another
/// thing any day, in words that aren't the owner's.
pub(super) fn follows_another(what: &str) -> bool {
    let said = words(what);
    let told = said.iter().any(|word| is_in(word, &TOLD_BY));
    let holds_words = |(at, word): (usize, &Word)| {
        let before = said.get(at.saturating_sub(2)..at).unwrap_or_default();
        let has = |list: &[&str]| before.iter().any(|word| is_in(word, list));
        let many = word.says.strip_suffix('s');
        if many.is_some_and(|one| HOLDS_WORDS.contains(&one)) {
            told || has(&THOSE)
        } else {
            is_in(word, &HOLDS_WORDS) && (told || !has(&ANY))
        }
    };
    let from_the = said.windows(2).any(|two| match two {
        [from, the] => is_in(from, &["from", "in", "on"]) && the.says == "the",
        _ => false,
    });
    from_the
        || said.iter().any(|word| is_of(word, &ELSEWHERE))
        || said.iter().enumerate().any(holds_words)
}

/// Whether the sentence of the message just before what's asked says what
/// somebody else says: "This is what the mail claims." It's of what's asked for
/// behind it, and before it unless that starts as what's the owner's does.
pub(super) fn is_told_before(before: &str, asking: Asking<'_>) -> bool {
    let theirs = begun(&words(asking.what))
        .first()
        .is_some_and(|word| is_in(word, &OF_THEM));
    let last = pieces(before)
        .filter(|piece| piece.contains(char::is_alphanumeric))
        .last();
    let told = last.is_some_and(|last| {
        let said = crate::memory_loop::words(last);
        said.iter().any(|word| TOLD.contains(&word.as_str()))
    });
    told && (asking.how == How::Back || !theirs)
}
