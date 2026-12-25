//! Whether a wish holds for good, as far as its words tell (WO-081).
//!
//! "From now on until Friday, answer briefly" isn't a lasting wish, and kept
//! as one it would be followed for good. Only "from now on" and "from today
//! on" say when a wish starts and leave it lasting ([`with_no_start`]). Any
//! other day, date or hour in one, and any word that bounds it ("for now",
//! "until"), has it wait for the owner: they know whether they meant it for
//! good, and code can't tell. What comes again and again is lasting: "every
//! morning", "after each change", "before you delete anything", "while coding".
//!
//! **In doubt it waits.** So does "Never call me on a Monday", which names a
//! day and is lasting all the same. And so does a wish in a language whose
//! words for days and times aren't in these lists: each piece of it has to have
//! a word that's English and hardly anything else ([`ENGLISH`]). "Do piątku
//! krótko" has none.
//!
//! What isn't seen: a time with no such word in it ("for the exam"), an hour
//! that's only a number ("at 6"), a time told by what somebody does then ("while
//! travelling", "once you're back"), and, in an English sentence, one in a
//! language that [`ELSEWHERE`] doesn't have.

/// What says that a wish holds from when it's said, or for good, though it has
/// a word of the lists below.
const FOR_GOOD: [&[&str]; 9] = [
    &["from", "now", "on"],
    &["from", "now", "onward"],
    &["from", "now", "onwards"],
    &["not", "now", "and", "not", "later"],
    &["not", "now", "and", "not", "ever"],
    &["not", "now", "or", "ever"],
    &["now", "and", "always"],
    &["now", "and", "forever"],
    &["now", "and", "later"],
];

/// Words that bound a wish, or say that it's of one moment or place.
const BOUNDS: [&str; 26] = [
    "coming",
    "currently",
    "during",
    "here",
    "interim",
    "later",
    "meantime",
    "meanwhile",
    "moment",
    "next",
    "now",
    "onward",
    "onwards",
    "present",
    "remaining",
    "rest",
    "soon",
    "temporarily",
    "temporary",
    "these",
    "this",
    "those",
    "til",
    "till",
    "until",
    "upcoming",
];

/// Words that bound a wish too, but for what comes again and again: "after each
/// change", "before you delete anything", "while coding".
const WHEN: [&str; 5] = ["after", "before", "once", "while", "whilst"];

/// What every one of is meant with: "every morning" is lasting.
const EACH: [&str; 3] = ["each", "every", "per"];

/// Days, months and times of the day or the year, and what they're cut to.
/// Each with an s after it too.
const DAYS: [&str; 65] = [
    "afternoon",
    "apr",
    "april",
    "aug",
    "august",
    "autumn",
    "christmas",
    "dawn",
    "dec",
    "december",
    "dusk",
    "easter",
    "evening",
    "fall",
    "feb",
    "february",
    "fri",
    "friday",
    "holiday",
    "jan",
    "january",
    "jul",
    "july",
    "jun",
    "june",
    "lunch",
    "mar",
    "march",
    "midday",
    "midnight",
    "mon",
    "monday",
    "morning",
    "night",
    "noon",
    "nov",
    "november",
    "oct",
    "october",
    "sat",
    "saturday",
    "sep",
    "sept",
    "september",
    "spring",
    "summer",
    "sun",
    "sunday",
    "thu",
    "thur",
    "thursday",
    "today",
    "tomorrow",
    "tonight",
    "tonite",
    "tue",
    "tuesday",
    "vacation",
    "wed",
    "wednesday",
    "weekend",
    "winter",
    "xmas",
    "yesterday",
    "yuletide",
];

/// What a time is measured in. More than one always bounds a wish; one does
/// with a word of [`MEASURES`] or a count before it.
const SPANS: [&str; 16] = [
    "day",
    "decade",
    "fortnight",
    "hour",
    "hr",
    "min",
    "minute",
    "month",
    "quarter",
    "sec",
    "second",
    "semester",
    "week",
    "wk",
    "year",
    "yr",
];

/// Words that make a time of a span that follows: "for the whole week".
const MEASURES: [&str; 15] = [
    "all",
    "another",
    "for",
    "half",
    "in",
    "last",
    "many",
    "most",
    "over",
    "past",
    "some",
    "that",
    "through",
    "throughout",
    "whole",
];

/// Words that say which day or week it is: "the week I'm in Rome".
const WHICH: [&str; 15] = [
    "after", "before", "he", "i", "in", "it", "my", "of", "our", "she", "that", "the", "they",
    "we", "when",
];

/// How many words before a span are looked at.
const NEAR: usize = 4;

/// Words that make a year, an hour, or a number like 1.5 a time, when one of
/// them is among the [`TOLD`] words before it: "by 2027", "from 17:00", "until
/// 1.5".
const TELLS: [&str; 15] = [
    "after", "around", "at", "before", "between", "by", "for", "from", "in", "of", "on", "since",
    "starting", "till", "until",
];

/// How many words before a number are looked at.
const TOLD: usize = 2;

/// Words that English has with other languages: two of them in a message, and
/// it's taken to be English.
const COMMON: [&str; 34] = [
    "a", "an", "are", "at", "can", "could", "did", "do", "does", "for", "has", "have", "i", "if",
    "in", "is", "just", "me", "my", "not", "of", "on", "or", "our", "out", "some", "that", "there",
    "to", "was", "we", "were", "will", "you",
];

/// Fewer words than these say too little to take a wish back unseen.
const FEW: usize = 4;

/// Before these, "may" is no month.
const MAY_DO: [&str; 13] = [
    "and", "answers", "he", "i", "it", "she", "that", "there", "they", "we", "which", "who", "you",
];

/// Words for days and times that a wish which reads as English may have from
/// another language: German, French, Spanish, Portuguese, Italian and Dutch.
const ELSEWHERE: [&str; 98] = [
    "abend",
    "abends",
    "adesso",
    "agora",
    "ahora",
    "amanhã",
    "até",
    "aujourd",
    "bis",
    "demain",
    "desde",
    "dienstag",
    "dimanche",
    "dinsdag",
    "domani",
    "domenica",
    "domingo",
    "donderdag",
    "donnerstag",
    "durante",
    "fino",
    "freitag",
    "giovedi",
    "giovedì",
    "hasta",
    "heute",
    "hoje",
    "hoy",
    "jetzt",
    "jeudi",
    "jours",
    "jueves",
    "jusqu",
    "jusque",
    "lundi",
    "lunedi",
    "lunedì",
    "lunes",
    "maandag",
    "manana",
    "mardi",
    "martedi",
    "martedì",
    "martes",
    "matin",
    "mañana",
    "mercoledi",
    "mercoledì",
    "mercredi",
    "miercoles",
    "mittwoch",
    "miércoles",
    "mois",
    "monat",
    "monate",
    "montag",
    "morgen",
    "noche",
    "noite",
    "oggi",
    "pendant",
    "sabado",
    "sabato",
    "samedi",
    "samstag",
    "semaine",
    "semaines",
    "semana",
    "semanas",
    "settimana",
    "settimane",
    "sexta",
    "soir",
    "sonnabend",
    "sonntag",
    "stasera",
    "sábado",
    "tage",
    "tagen",
    "tegen",
    "terça",
    "totdat",
    "vanaf",
    "vanavond",
    "vandaag",
    "vendredi",
    "venerdi",
    "venerdì",
    "viernes",
    "vorerst",
    "vorläufig",
    "vrijdag",
    "woche",
    "wochen",
    "woensdag",
    "während",
    "zaterdag",
    "zondag",
];

/// Words that are English and hardly anything else, of those a wish has. Not
/// one that's a word in another language too, as "in", "so", "will" and "stop"
/// are. "Use" and "no" are words elsewhere, where [`ELSEWHERE`] has the days.
const ENGLISH: [&str; 134] = [
    "abbreviations",
    "about",
    "always",
    "and",
    "answer",
    "answering",
    "answers",
    "anything",
    "asking",
    "avoid",
    "be",
    "because",
    "both",
    "bother",
    "brief",
    "briefly",
    "bullet",
    "bullets",
    "call",
    "cannot",
    "cant",
    "careful",
    "check",
    "dates",
    "didnt",
    "doesnt",
    "dont",
    "each",
    "english",
    "ever",
    "every",
    "everything",
    "explain",
    "first",
    "forget",
    "from",
    "give",
    "goes",
    "how",
    "instead",
    "isnt",
    "it",
    "its",
    "ive",
    "keep",
    "know",
    "leave",
    "less",
    "letters",
    "like",
    "lines",
    "lists",
    "longer",
    "lowercase",
    "make",
    "making",
    "mention",
    "metres",
    "metric",
    "more",
    "much",
    "names",
    "need",
    "never",
    "no",
    "nothing",
    "now",
    "numbers",
    "one",
    "only",
    "please",
    "prefer",
    "prefers",
    "prices",
    "questions",
    "quote",
    "rather",
    "read",
    "remember",
    "remind",
    "replies",
    "reply",
    "respond",
    "round",
    "saying",
    "sentence",
    "sentences",
    "she",
    "short",
    "shorter",
    "should",
    "shouting",
    "sign",
    "skip",
    "sound",
    "speak",
    "spell",
    "spelling",
    "stay",
    "suggest",
    "summary",
    "talk",
    "tell",
    "than",
    "thank",
    "thanks",
    "the",
    "their",
    "them",
    "they",
    "things",
    "this",
    "too",
    "treat",
    "twice",
    "units",
    "uppercase",
    "use",
    "using",
    "want",
    "what",
    "when",
    "whenever",
    "where",
    "which",
    "who",
    "whole",
    "why",
    "with",
    "words",
    "would",
    "write",
    "writing",
    "your",
];

/// Whether the wish `words` says nothing that bounds it, in words that code can
/// tell.
pub(crate) fn is_lasting(words: &str) -> bool {
    let words = with_no_start(words);
    !is_dated(&words)
        && is_english(&words)
        && pieces(&words).all(|piece| {
            let said = crate::memory_loop::words(piece);
            (said.len() < 2 || is_english(piece)) && !is_bounded(&said)
        })
}

/// Whether code can tell what `said`, any message of the owner's, is about: it
/// reads as English, or is a word or two.
pub(crate) fn is_read(said: &str) -> bool {
    let words = crate::memory_loop::words(said);
    let common = words
        .iter()
        .filter(|word| COMMON.contains(&word.as_str()))
        .collect::<std::collections::BTreeSet<_>>();
    is_english(said) || words.len() < FEW || common.len() > 1
}

/// `words` with each "from today on", in one piece and whole words, said as
/// "from now on".
pub(crate) fn with_no_start(words: &str) -> String {
    const STARTS: &str = "from today on";
    let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
    let mut said = String::with_capacity(words.len());
    let mut rest = words;
    while let Some(c) = rest.chars().next() {
        let head = rest.get(..STARTS.len());
        let after = rest.get(STARTS.len()..).unwrap_or_default();
        if head.is_some_and(|head| head.eq_ignore_ascii_case(STARTS))
            && edge(said.chars().next_back())
            && edge(after.chars().next())
        {
            said.push_str("from now on");
            rest = after;
        } else {
            said.push(c);
            rest = rest.strip_prefix(c).unwrap_or_default();
        }
    }
    said
}

/// `words` cut wherever a sentence of theirs may end, more often than
/// [`hatchling_core::memory_answers::whole_sentences`] says one does.
fn pieces(words: &str) -> impl Iterator<Item = &str> {
    words
        .split(['\n', '!', '?', ';', '\u{2026}'])
        .flat_map(|line| line.split(". "))
        .flat_map(|line| line.split(": "))
}

/// Whether `text` has a word that's English and hardly anything else.
fn is_english(text: &str) -> bool {
    // "Don't" is one word here.
    crate::memory_loop::words(&text.replace(['\'', '\u{2019}'], ""))
        .iter()
        .any(|word| ENGLISH.contains(&word.as_str()))
}

/// Whether the wish `words` names a date, or an hour of the day.
fn is_dated(words: &str) -> bool {
    let words = words.to_lowercase().replace("from now on", " ");
    let said: Vec<&str> = words
        .split(|c: char| c.is_whitespace() || ['-', '\u{2013}', '(', ')', ','].contains(&c))
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect();
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    // "2026-12-31".
    let whole = |word: &str| word.split('-').filter(|part| digits(part)).count() > 2;
    let dated = words
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
        .any(whole);
    dated
        || said.iter().enumerate().any(|(at, word)| {
            let mut before = said.iter().take(at).rev().take(TOLD);
            let told = before.any(|word| TELLS.contains(word));
            is_date(word, told) || (told && is_hour(said.get(at..).unwrap_or_default()))
        })
}

/// Whether `said` starts with an hour of the day, or so many hours: "17:00", "6
/// pm", "5 to 7 pm", "48h".
fn is_hour(said: &[&str]) -> bool {
    const AFTER: [&str; 11] = [
        "am",
        "pm",
        "a.m",
        "p.m",
        "o'clock",
        "o\u{2019}clock",
        "h",
        "hr",
        "hrs",
        "min",
        "mins",
    ];
    let Some((word, after)) = said.split_first() else {
        return false;
    };
    let next = after.first().copied().unwrap_or_default();
    let below = |text: &str, most: u32| text.parse::<u32>().is_ok_and(|number| number < most);
    let clock = |text: &str| {
        text.split_once([':', '.']).is_some_and(|(hour, minutes)| {
            below(hour, 25) && minutes.len() == 2 && below(minutes, 60)
        })
    };
    let ends = word.trim_start_matches(|c: char| c.is_ascii_digit() || [':', '.'].contains(&c));
    let number = crate::memory_proposal::is_count(word) || clock(word);
    clock(word)
        || (ends.len() < word.len() && AFTER.contains(&ends))
        || (number && AFTER.contains(&next))
        || (number && ["and", "to"].contains(&next) && is_hour(after.get(1..).unwrap_or_default()))
}

/// Whether `word` is a date in digits, or a day with its number ("5th"). A year
/// to come, or a number with one point, is one only when it's `told` as a time.
fn is_date(word: &str, told: bool) -> bool {
    let numbers: Vec<Option<u32>> = word.split(['.', '/']).map(|n| n.parse().ok()).collect();
    let day = |n: &u32| (1..=31).contains(n);
    let month = |n: &u32| (1..=12).contains(n);
    let slashed = word.contains('/');
    let written = match numbers.as_slice() {
        [Some(_), Some(_)] if !slashed && !told => false,
        [Some(one), Some(two)] | [Some(one), Some(two), Some(_)] => {
            (day(one) && month(two)) || (slashed && month(one) && day(two))
        }
        // One that's past bounds nothing, and "2000 words" is no year.
        [Some(year)] => told && (2026..=2099).contains(year),
        _ => false,
    };
    let numbered = ["st", "nd", "rd", "th"].iter().any(|end| {
        word.strip_suffix(end)
            .is_some_and(|number| number.parse::<u32>().is_ok())
    });
    written || numbered
}

/// Whether a word of `said`, a sentence's words, bounds it.
fn is_bounded(said: &[String]) -> bool {
    let mut left: Vec<&str> = Vec::with_capacity(said.len());
    let mut rest: Vec<&str> = said.iter().map(String::as_str).collect();
    while let Some((word, after)) = rest.split_first() {
        let whole = FOR_GOOD.iter().find(|phrase| rest.starts_with(phrase));
        if let Some(phrase) = whole {
            rest = rest.get(phrase.len()..).unwrap_or_default().to_vec();
        } else {
            left.push(word);
            rest = after.to_vec();
        }
    }
    // "From the exam on": it starts then.
    let from = left.iter().position(|word| *word == "from");
    let starts = from.is_some_and(|at| {
        at == 0
            || left
                .iter()
                .skip(at)
                .any(|word| ["on", "forward"].contains(word))
    });
    starts
        || left
            .iter()
            .enumerate()
            .any(|(at, word)| bounds(word, left.get(..at).unwrap_or_default(), &left))
}

/// Whether `word` bounds the sentence `all`, with the words `before` it.
fn bounds(word: &str, before: &[&str], all: &[&str]) -> bool {
    let next = all.get(before.len().saturating_add(1)).copied();
    let last = before.last().copied().unwrap_or_default();
    let one = |list: &[&str], word: &str| {
        list.contains(&word)
            || word
                .strip_suffix('s')
                .is_some_and(|word| list.contains(&word))
    };
    let near = || before.iter().rev().take(NEAR);
    if SPANS.contains(&word) {
        // "The week I'm in Rome" is one of them, "the day first" is a format.
        let single = ["day", "month", "week", "year"].contains(&word);
        let the = single && last == "the" && {
            before.len() == 1 || next.is_some_and(|next| WHICH.contains(&next))
        };
        return !EACH.contains(&last)
            && (the
                || near().any(|word| {
                    MEASURES.contains(word) || crate::memory_proposal::is_count(word)
                }));
    }
    match word {
        word if WHEN.contains(&word) => !next.is_some_and(|next| {
            ["any", "each", "every", "you"].contains(&next)
                || (next.len() > 4 && next.ends_with("ing"))
        }),
        // "Within two weeks" has its span. "The current version" is what's
        // current each time, "for the current trip" isn't.
        "within" => !next.is_some_and(crate::memory_proposal::is_count),
        "current" => near().take(2).any(|word| MEASURES.contains(word)),
        "may" => !MAY_DO.contains(&last),
        "long" => next == Some("as"),
        "bit" | "time" => {
            next == Some("being") || near().take(2).any(|word| ["for", "some"].contains(word))
        }
        _ => {
            BOUNDS.contains(&word)
                || ELSEWHERE.contains(&word)
                || (one(&DAYS, word) && !EACH.contains(&last))
                || one(&SPANS, word)
        }
    }
}

#[cfg(test)]
#[path = "memory_lasting_tests.rs"]
mod tests;
