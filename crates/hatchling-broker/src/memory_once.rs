//! Whether two wishes say the same (#1511).
//!
//! The owner says "From today on, always give me temperatures in Celsius.", and
//! the agent keeps "Always give temperatures in Celsius." at once: one wish.
//!
//! What's taken for the same isn't kept twice, so a mistake here would lose
//! something the owner said. Two rules, and when either can't tell, it says no:
//!
//! - **The same words in the same order** ([`same`]), but for how it begins,
//!   "please", and "the" where no name follows. Of any two. "With the sign, not
//!   the word" and "with the word, not the sign" are two wishes, and so are any
//!   two that differ in a sign ("€", "20:30"), in a capital or in how a name
//!   ends: one of them may correct the other. "Never" and "don't" are one word.
//!   Names are typed in small letters too, so beside a word that may tell of one
//!   ("call", "name", "spell") no ending is let go.
//! - **All that one says is in the other** ([`is_in_its_words`], [`is_all_in`]),
//!   by its words' stems in any order, and the same things are turned in both
//!   ("not", "without", "off", "only", "when"). That's too little for any two:
//!   "convert euros to dollars". So it's asked only of what a run kept, or
//!   asked to keep, of the very messages it answered, and it must be nearer to
//!   the wish than to every other sentence there. What a run kept may add nothing
//!   to the wish: "Never use emojis in mails." holds for less than "Never use
//!   emojis."
//!
//! A word that seems to say nothing may be what a wish is about: "Never say
//! always.", "Say thanks in my mails.", "Sign them with 'cheers'." So how a wish
//! begins is let go only where it isn't named, and manners only where a mark
//! sets them off.

use std::collections::BTreeSet;

use crate::memory_lasting::is_english;
use crate::memory_loop::Stems;

/// Marks that end a sentence, or part it.
const PARTS: [char; 8] = ['.', ',', ';', ':', '!', '?', '\u{2026}', ')'];

/// Words that say no to what comes next, beside those that end in "n't".
const NO: [&str; 14] = [
    "avoid", "cannot", "dislike", "dont", "except", "hate", "neither", "never", "no", "none",
    "nor", "not", "stop", "without",
];

/// Words that take something away, whatever side of them it stands on.
const AWAY: [&str; 23] = [
    "ban", "disable", "drop", "dropping", "drops", "exclude", "forbid", "forget", "hidden", "hide",
    "hides", "hiding", "ignore", "mute", "off", "omit", "omits", "omitting", "out", "remove",
    "skip", "skips", "strip",
];

/// Words that bound what comes next, or turn it some other way.
const BOUND: [&str; 20] = [
    "after", "before", "but", "during", "fewer", "if", "instead", "just", "less", "more", "only",
    "rather", "than", "unless", "until", "when", "whenever", "where", "while", "whilst",
];

/// Words that name the one after them, or tell what's to be written: what comes
/// next is what the wish is about.
const NAMES: [&str; 18] = [
    "and", "as", "call", "mention", "or", "phrase", "say", "saying", "says", "sign", "spell",
    "type", "use", "with", "word", "words", "write", "writing",
];

/// Words that say nothing of what's wished, wherever they stand, beside what
/// every memory shares ([`crate::memory_loop::terms`]).
const SAY_NOTHING: [&str; 34] = [
    "all",
    "also",
    "answer",
    "any",
    "anything",
    "can",
    "could",
    "do",
    "ever",
    "every",
    "everything",
    "give",
    "here",
    "keep",
    "like",
    "make",
    "must",
    "prefer",
    "prefers",
    "put",
    "reply",
    "respond",
    "say",
    "should",
    "so",
    "speak",
    "talk",
    "then",
    "want",
    "wants",
    "will",
    "would",
    "write",
    "yours",
];

/// Words every memory shares that may be what a wish is about all the same.
const WHO: [&str; 8] = ["he", "her", "his", "she", "their", "they", "user", "we"];

/// Words a run may add to a wish that say nothing more, beside [`SAY_NOTHING`].
const ADD_NOTHING: [&str; 5] = ["default", "show", "shown", "use", "written"];

/// Who the owner is once the agent has named them.
const THEY: [&str; 2] = ["their", "they"];

/// Words beside which any word may be a name, or what's to be written: "my name
/// is roberts".
const MAY_NAME: [&str; 32] = [
    "address", "call", "called", "calling", "calls", "mention", "mentions", "name", "named",
    "names", "phrase", "phrases", "refer", "say", "saying", "says", "sign", "signed", "signs",
    "spell", "spelled", "spelling", "spells", "spelt", "title", "type", "typed", "types", "typing",
    "word", "wording", "words",
];

/// Manners, which say nothing where a sentence begins and a mark follows.
const MANNERS: [&str; 14] = [
    "actually",
    "agent",
    "hatchling",
    "hello",
    "hey",
    "hi",
    "ok",
    "okay",
    "really",
    "sorry",
    "sure",
    "thanks",
    "well",
    "yes",
];

/// How a wish begins, or what it says beside what's wished.
const BEGINS: [&[&str]; 17] = [
    &["please"],
    &["always"],
    &["from", "now", "on"],
    &["from", "now", "onward"],
    &["from", "now", "onwards"],
    &["from", "today", "on"],
    &["from", "today", "onward"],
    &["from", "today", "onwards"],
    &["from", "here", "on"],
    &["going", "forward"],
    &["i", "want", "you", "to"],
    &["i", "would", "like", "you", "to"],
    &["i'd", "like", "you", "to"],
    &["you", "should"],
    &["make", "sure", "to"],
    &["make", "sure", "you"],
    &["remember", "to"],
];

/// The same in what the agent writes of the owner.
const AGENT_BEGINS: [&[&str]; 3] = [
    &["the", "owner", "wants", "you", "to"],
    &["the", "owner", "wants", "the", "agent", "to"],
    &["the", "owner", "would", "like", "you", "to"],
];

/// `word`, a word in small letters, says no to what comes next.
fn says_no(word: &str) -> bool {
    NO.contains(&word) || word.ends_with("n't")
}

/// What `word`, in small letters, turns something by, when it does: one that
/// says no or takes away is as good as any other.
fn turns(word: &str) -> Option<&str> {
    if says_no(word) || AWAY.contains(&word) {
        return Some("not");
    }
    BOUND.contains(&word).then_some(word)
}

/// Whether `c` stands at the ends of a quote.
fn quotes(c: char) -> bool {
    c == '\'' || crate::memory_wish::MARKS.contains(&c)
}

/// Where a word stands in its sentence.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// It begins one.
    First,
    /// A colon tells of it: it may have a capital, and be what's named.
    Told,
    Inside,
}

/// A word of a text, as it stands in it.
struct Word {
    /// As it's written, with one kind of apostrophe and without the marks that
    /// part sentences. A mark that stands alone is a word: "Use ; and not ,".
    text: String,
    /// The same in small letters.
    small: String,
    place: Place,
    /// Whether a mark that parts sentences follows it, or nothing does.
    parted: bool,
    /// Whether it stands in quote marks: then it's named, not said.
    quoted: bool,
}

impl Word {
    /// Whether it has a capital that isn't for where it stands: it may be a name.
    fn is_name(&self) -> bool {
        self.place == Place::Inside
            && self.text.starts_with(char::is_uppercase)
            && !["i", "i'd", "i'll", "i'm", "i've"].contains(&self.small.as_str())
    }

    /// Whether it's letters alone, none a capital but the first.
    fn is_plain(&self) -> bool {
        is_plain(&self.text)
    }
}

/// Whether `word` is letters alone, none a capital but the first.
fn is_plain(word: &str) -> bool {
    word.chars().all(|c| c.is_alphabetic() || c == '\'')
        && !word.chars().skip(1).any(char::is_uppercase)
}

/// The words of `text`, in order.
fn written(text: &str) -> Vec<Word> {
    let text = text.replace(['\u{2018}', '\u{2019}'], "'");
    let (mut place, mut open) = (Place::First, false);
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        let bare = word.trim_start_matches('(').trim_end_matches(PARTS);
        let has_more = bare.chars().any(char::is_alphanumeric);
        // "No, lists please" isn't "No lists please".
        let answers = says_no(&bare.to_lowercase()) && word.ends_with(PARTS);
        let kept = if has_more && !answers { bare } else { word };
        let quoted = open || bare.starts_with(quotes);
        open = if !bare.is_empty() && bare.chars().all(quotes) {
            !open
        } else {
            quoted && !bare.ends_with(quotes)
        };
        let end = word.trim_end_matches(quotes);
        words.push(Word {
            text: kept.to_owned(),
            small: kept.to_lowercase(),
            place,
            parted: end.ends_with(PARTS),
            quoted,
        });
        place = if end.ends_with(['.', '!', '?', '\u{2026}']) {
            Place::First
        } else if end.ends_with(':') {
            Place::Told
        } else {
            Place::Inside
        };
    }
    if let Some(last) = words.last_mut() {
        last.parted = true;
    }
    words
}

/// The words of `text` without what [`BEGINS`] has, wherever it stands but after
/// a word that turns it or names it: "not always", "say always". `by_agent`: in
/// what the agent writes of the owner.
fn wished(text: &str, by_agent: bool) -> Vec<Word> {
    let mut left: Vec<Word> = Vec::new();
    let mut words = std::collections::VecDeque::from(written(text));
    while !words.is_empty() {
        let last = left.last().map(|last| last.small.as_str());
        let is_said = last.is_some_and(|last| turns(last).is_some() || NAMES.contains(&last));
        let agents = AGENT_BEGINS.iter().filter(|_| by_agent);
        let begins = BEGINS
            .iter()
            .chain(agents)
            .filter(|_| !is_said)
            .find(|phrase| begins_with(&words, phrase));
        if let Some(phrase) = begins {
            words.drain(..phrase.len());
        } else {
            left.extend(words.pop_front());
        }
    }
    left
}

/// Whether `words` begin with `phrase`, said and not named.
fn begins_with(words: &std::collections::VecDeque<Word>, phrase: &[&str]) -> bool {
    let is_said =
        |(word, of): (&Word, &&str)| word.small == **of && !word.quoted && !word.is_name();
    words.len() >= phrase.len() && words.iter().zip(phrase).all(is_said)
}

/// How the words of some texts are to be compared.
#[derive(Default)]
struct Forms {
    /// Those, in small letters, that have a capital in one of the texts, and not
    /// for where they stand.
    names: BTreeSet<String>,
    /// Those a sentence starts with: that may hide a name's capital.
    first: BTreeSet<String>,
    /// Whether any word may be a name: then none has its ending cut.
    may_name: bool,
}

impl Forms {
    fn of<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut forms = Self::default();
        for word in texts.into_iter().flat_map(written) {
            let before = word.small.trim_matches(quotes).split('\'').next();
            forms.may_name |= before.is_some_and(|word| MAY_NAME.contains(&word));
            if word.is_name() {
                forms.names.insert(word.small);
            } else if word.place != Place::Inside {
                forms.first.insert(word.small);
            }
        }
        forms
    }
}

/// What `word` is compared by in [`same`]. A name, one in quote marks and one
/// with a sign or a digit in it are themselves, and a number said as a word its
/// digits. After a word that tells what's to be written (`is_named`), "six" isn't
/// "6", nor "tables" "table".
fn compared(word: &Word, forms: &Forms, (by_agent, is_named): (bool, bool)) -> String {
    let small = word.small.as_str();
    if word.quoted || !word.is_plain() || forms.names.contains(small) {
        return word.text.clone();
    }
    match small {
        "never" | "don't" | "dont" => return String::from("not"),
        "i" => return String::from("me"),
        "owner" if by_agent => return String::from("me"),
        "owner's" if by_agent => return String::from("my"),
        _ => {}
    }
    if is_named {
        return small.to_owned();
    }
    if let Some(value) = crate::memory_loop::number(small) {
        return value.to_string();
    }
    let one = small
        .strip_suffix('s')
        .filter(|one| one.chars().count() >= 3 && !one.ends_with(['s', '\'']))
        .filter(|_| !forms.may_name && !forms.first.contains(small));
    one.unwrap_or(small).to_owned()
}

/// What `text` wishes, word by word: none when it has one word written in two
/// ways, as "one table, not two tables" has. Then how it's written may be what
/// it's about.
fn in_order(text: &str, forms: &Forms, by_agent: bool) -> Option<Vec<String>> {
    let left = wished(text, by_agent);
    let mut words: Vec<String> = Vec::new();
    let mut seen = std::collections::BTreeMap::new();
    let mut rest = left.iter().peekable();
    while let Some(word) = rest.next() {
        // "The Hague" is a name.
        let names = word.quoted || word.is_name() || rest.peek().is_some_and(|next| next.is_name());
        if ["a", "an", "the"].contains(&word.small.as_str()) && !names {
            continue;
        }
        let last = words.last().map(String::as_str);
        let is_named = last.is_some_and(|last| {
            NAMES.contains(&last) && !["and", "or", "use", "with"].contains(&last)
        });
        let as_compared = compared(word, forms, (by_agent, is_named));
        // "Give me prices" is "Give prices", and "Call me Ana" isn't "Call Ana".
        if as_compared == "me" && last.is_some_and(|last| ["give", "show", "tell"].contains(&last))
        {
            continue;
        }
        if as_compared == "not" && last == Some("do") {
            words.pop();
        }
        if !["me", "my", "not"].contains(&as_compared.as_str()) {
            let form = &word.small;
            if *seen.entry(as_compared.clone()).or_insert(form) != form {
                return None;
            }
        }
        words.push(as_compared);
    }
    if words.ends_with(&[String::from("for"), String::from("me")]) {
        words.truncate(words.len().saturating_sub(2));
    }
    Some(words)
}

/// Whether `one` and `other`, each the owner's own words or not, are one wish by
/// the first rule: the same words, in the same order. The owner may write of
/// another owner, or of a user, so who speaks is part of it.
#[must_use]
pub(crate) fn same(one: &str, other: &str) -> bool {
    are_same(one, other, false)
}

/// The same of what the agent `wrote`, where "the owner" is who says `wish`.
#[must_use]
pub(crate) fn same_by_agent(wrote: &str, wish: &str) -> bool {
    are_same(wrote, wish, true)
}

fn are_same(one: &str, other: &str, by_agent: bool) -> bool {
    if one.trim() == other.trim() {
        return true;
    }
    // In another language the words left out here may say something. With the
    // same words, one that's English tells it of both.
    if ![one, other].into_iter().any(is_english) {
        return false;
    }
    let forms = Forms::of([one, other]);
    match (
        in_order(one, &forms, by_agent),
        in_order(other, &forms, false),
    ) {
        (Some(one), Some(other)) => !one.is_empty() && one == other,
        _ => false,
    }
}

/// What a text says, in no order.
struct Says {
    /// Its words that say something, by their stems, and those with a sign or a
    /// digit in them as they're written.
    words: Stems,
    /// Each word that turns something, those that say no as one, with the word
    /// it turns: the next that says something.
    turned: BTreeSet<(String, String)>,
}

impl Says {
    fn of(text: &str, forms: &Forms) -> Self {
        let mut words = Stems::new();
        let mut turned = BTreeSet::new();
        let mut turning: Vec<String> = Vec::new();
        for word in without_manners(wished(text, true)) {
            // A "No," that answers something turns nothing here: it has its
            // comma still, and is a word both have to have.
            let bare = word.small.trim_matches(quotes);
            if let Some(turns) = turns(bare) {
                turning.push(turns.to_owned());
                if !word.quoted {
                    continue;
                }
            }
            let said = said_by(&word, forms);
            let Some(first) = said.first() else {
                continue;
            };
            let turns = std::mem::take(&mut turning);
            turned.extend(turns.into_iter().map(|turns| (turns, first.clone())));
            words.extend(said);
        }
        turned.extend(turning.into_iter().map(|turns| (turns, String::new())));
        Self { words, turned }
    }
}

/// `words` without the manners a mark sets off: "Hey, write it in German,
/// thanks." Elsewhere such a word is what the wish is about.
fn without_manners(words: Vec<Word>) -> Vec<Word> {
    let mut left: Vec<Word> = Vec::new();
    let mut begins = true;
    for word in words {
        begins |= word.place == Place::First;
        let small = word.small.as_str();
        // "Say hey, thanks." may name both.
        let is_named = |at: usize| {
            let before = left.iter().rev().nth(at);
            before.is_none_or(|before| NAMES.contains(&before.small.as_str()))
        };
        let closes = small == "thanks"
            && left.last().is_some_and(|last| last.parted)
            && !is_named(0)
            && !is_named(1);
        let opens = begins && MANNERS.contains(&small);
        if word.parted && !word.quoted && (opens || closes) {
            continue;
        }
        begins = false;
        left.push(word);
    }
    left
}

/// What `word` says, by its stems: nothing when every wish has it.
fn said_by(word: &Word, forms: &Forms) -> Stems {
    // The marks around a word that's named are no part of it.
    let bare = if word.quoted {
        word.text.trim_matches(quotes)
    } else {
        word.text.as_str()
    };
    let small = bare.to_lowercase();
    // "Weights in t": a letter alone may be a unit or a name.
    let letter = small.chars().count() == 1 && !["a", "i"].contains(&small.as_str());
    if letter || !is_plain(bare) {
        return Stems::from([bare.to_owned()]);
    }
    // "Roberts" is another name than "Robert".
    if forms.names.contains(&small) || WHO.contains(&small.as_str()) {
        return Stems::from([small]);
    }
    // What an apostrophe leaves says nothing: "I'd", "let's".
    let before = small.split('\'').next().unwrap_or_default();
    let said = crate::memory_loop::stems(before, &SAY_NOTHING);
    if said.is_empty() && word.quoted {
        return Stems::from([small]);
    }
    // "alexis" may be another name than "Alexi".
    if !said.is_empty() && forms.may_name && before.ends_with('s') {
        return Stems::from([before.to_owned()]);
    }
    said
}

/// Whether all that `wish` says is in `whole`, and be it nothing. One that may hold only for a time
/// never says all of another.
fn has_all(whole: &str, wish: &str) -> bool {
    let forms = Forms::of([whole, wish]);
    let (says, wished) = (Says::of(whole, &forms), Says::of(wish, &forms));
    // In what may be another language no word is known to turn anything: then
    // it says nothing more than the wish.
    (is_english(whole) || says.words == wished.words)
        && wished.words.is_subset(&says.words)
        && wished.turned == says.turned
        && !crate::memory_lasting::has_a_time(whole)
}

/// Whether `text` writes of an owner.
fn names_an_owner(text: &str) -> bool {
    written(text)
        .iter()
        .any(|word| word.small.starts_with("owner"))
}

/// Whether `kept`, a run's own words, says nothing that `wish` doesn't: a word more
/// may have it hold for less.
fn adds_nothing(kept: &str, wish: &str) -> bool {
    let forms = Forms::of([kept, wish]);
    let (says, wished) = (Says::of(kept, &forms), Says::of(wish, &forms));
    let nothing = crate::memory_loop::stems(&ADD_NOTHING.join(" "), &[]);
    let is_them = |word: &str| THEY.contains(&word) && names_an_owner(kept);
    let mut added = says.words.difference(&wished.words);
    added.all(|word| nothing.contains(word) || is_them(word))
}

/// Whether what a run kept, `kept`, says all of `wish` and nothing more, by the
/// second rule: `sent` is all the owner said to that run. No when they write of an
/// owner: the run may have taken that for them.
#[must_use]
pub(crate) fn is_in_its_words(kept: &str, wish: &str, sent: &[String]) -> bool {
    !names_an_owner(wish)
        && has_all(kept, wish)
        && adds_nothing(kept, wish)
        && rewords(kept, wish, sent)
}

/// The same of what a run `asked` to keep: whether it asks for nothing but what's
/// in `wish`, which is kept.
#[must_use]
pub(crate) fn is_all_in(wish: &str, asked: &str, sent: &[String]) -> bool {
    has_all(wish, asked) && rewords(asked, wish, sent)
}

/// Whether `memory`, a run's own words, is `wish` in other words, and not
/// something else the owner said to that run in what they `sent` it: it shares at
/// least one word that says something with it, and more of them than with any other
/// sentence there. No when `wish` doesn't stand there: then that isn't known.
#[must_use]
pub(crate) fn rewords(memory: &str, wish: &str, sent: &[String]) -> bool {
    let texts = sent.iter().map(String::as_str);
    let forms = Forms::of(texts.chain([memory, wish]));
    let says = Says::of(memory, &forms).words;
    let shares = |text: &str| Says::of(text, &forms).words.intersection(&says).count();
    let with_it = shares(wish);
    let is_other = |message: &String| {
        // Of a message with nothing else in it an empty one is left: it shares
        // nothing, so the wish has to share something.
        crate::memory_lasting::pieces(&message.replace(wish, "\n"))
            .filter(|sentence| !same(sentence, wish))
            .all(|sentence| shares(sentence) < with_it)
    };
    sent.iter().any(|message| message.contains(wish)) && sent.iter().all(is_other)
}

#[cfg(test)]
#[path = "memory_once_tests.rs"]
mod tests;
