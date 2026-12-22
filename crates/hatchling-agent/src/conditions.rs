//! The conditions the owner set for a task, asked after before its answer
//! goes out (#1328).
//!
//! "Make this faster, without changing any answer": the agent's version was
//! faster, gave another answer for one kind of input, and the agent knew it.
//! It said so at the end, as one small difference. The one thing asked for
//! wasn't done, and a line of code would have done it.
//!
//! So code picks the sentences that may set a condition out of what the owner
//! sent, and when a chat run has changed a file with its `write` or `edit`,
//! its first answer is held once: the model is shown each, and settles it
//! before it says it's done.
//!
//! It reads sentences with a word a condition is mostly set with (without,
//! don't, must, only, keep, exactly). One worded another way isn't caught, and
//! a sentence taken for a condition that isn't one costs a turn of the model.
//! Hatchling's own lines before a message are left out, with the names in
//! them, and so are blocks of code and lines quoted with `>`. Text pasted any
//! other way can't be told from the owner's, so the model is told that such
//! a sentence needs nothing. Nothing is judged here: what was held and what
//! was answered is the model's.

use hatchling_core::conversation::OWN_LINE;

/// The most conditions that are shown, the first ones.
const MOST: usize = 8;

/// The most of one condition that is shown, in characters: room for the list
/// it leads.
const LONGEST: usize = 1000;

/// From how long a line on, in characters, one that goes on in lower case is
/// taken as the same sentence, cut to fit a width.
const WRAPPED: usize = 50;

/// Words a condition is mostly set with, in lower case and without
/// apostrophes: many leave them out.
const WORDS: [&str; 32] = [
    "without",
    "dont",
    "do not",
    "must",
    "mustnt",
    "never",
    "only",
    "keep",
    "leave",
    "exactly",
    "unchanged",
    "as it is",
    "as they are",
    "at most",
    "at least",
    "no more than",
    "no less than",
    "make sure",
    "be sure",
    "the same",
    "nothing else",
    "no new",
    "no dependencies",
    "should",
    "shouldnt",
    "avoid",
    "cant change",
    "cant use",
    "cannot change",
    "cannot use",
    "can not change",
    "can not use",
];

/// Words that set one though they hold one of [`NOT_ONE`].
const WANTED: [&str; 2] = ["i dont want", "we dont want"];

/// Words that hold one of [`WORDS`] and set nothing.
const NOT_ONE: [&str; 9] = [
    "i dont",
    "we dont",
    "they dont",
    "dont know",
    "dont worry",
    "not only",
    "keep going",
    "keep getting",
    "keep seeing",
];

/// Messages that only ask for more of the last one's work, as the app's
/// button for it sends.
const GO_ON: [&str; 6] = [
    "keep going",
    "ok keep going",
    "continue",
    "ok continue",
    "go on",
    "carry on",
];

/// Marks that end no sentence, though a space follows.
const SHORT: [&str; 2] = ["e.g.", "i.e."];

/// The conditions a chat run starts with.
///
/// Those `request` sets, or, when it only asks for more of the same, those of
/// the message it goes on from. `before` is what the owner said before it, the latest first.
#[must_use]
pub fn of<'a>(request: &str, before: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut before = before.into_iter();
    let mut said = vec![request.to_owned()];
    while let Some(rest) = said.last().and_then(|message| past_going_on(message)) {
        said.pop();
        said.push(rest);
        let Some(earlier) = before.next() else { break };
        said.push(earlier.to_owned());
    }
    let mut found = Vec::new();
    for message in said.iter().rev() {
        add(&mut found, message);
    }
    found
}

/// What `message` says after asking for more of the last one's work, if it
/// starts with that: what the owner sent while a run worked is kept with it.
fn past_going_on(message: &str) -> Option<String> {
    let own: Vec<&str> = message
        .lines()
        .filter(|line| !line.starts_with(OWN_LINE))
        .collect();
    let own = own.join("\n");
    let (first, rest) = own
        .trim()
        .split_once('\n')
        .unwrap_or_else(|| (own.trim(), ""));
    GO_ON
        .contains(&words(first).trim())
        .then(|| rest.to_owned())
}

/// Adds the conditions `message` sets to `found`, in its words and order.
pub fn add(found: &mut Vec<String>, message: &str) {
    let mut code: Option<(char, usize)> = None;
    let mut said = String::new();
    // Whether the last one found leads a list, "Don't change:", and whether
    // the line before was empty.
    let mut leads = false;
    let mut gap = false;
    for line in message.lines() {
        let text = line.trim();
        let fence = fence(text);
        let lower = text.starts_with(char::is_lowercase);
        if code.is_none() && fence.is_none() && lower && said.chars().count() >= WRAPPED {
            said.push(' ');
            said.push_str(text);
            continue;
        }
        if !said.is_empty() {
            leads = sentences(found, &std::mem::take(&mut said));
        }
        let goes_on = lower || (!text.is_empty() && line.starts_with(char::is_whitespace));
        let listed = is_item(text) || (goes_on && !gap);
        gap = text.is_empty();
        if let Some((mark, many)) = code {
            if fence
                .is_some_and(|(own, times, rest)| own == mark && times >= many && rest.is_empty())
            {
                code = None;
            }
        } else if let Some((mark, many, _)) = fence {
            code = Some((mark, many));
            leads = false;
        } else if text.starts_with('>') || text.starts_with(OWN_LINE) {
            leads = false;
        } else if let Some(lead) = found.last_mut().filter(|_| leads && listed) {
            lead.push(' ');
            lead.push_str(text);
        } else if !text.is_empty() {
            leads = false;
            text.clone_into(&mut said);
        }
    }
    sentences(found, &said);
}

/// The mark, how many of it, and what follows them, where `line` starts or
/// ends a block of code.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let mark = line.chars().next().filter(|c| ['`', '~'].contains(c))?;
    let rest = line.trim_start_matches(mark);
    let many = line.len() - rest.len();
    (many >= 3 && !rest.contains(mark)).then_some((mark, many, rest))
}

/// Whether `line` is an item of a list.
fn is_item(line: &str) -> bool {
    let marked = ["- ", "* ", "+ ", "\u{2022} "]
        .iter()
        .any(|mark| line.starts_with(mark));
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    marked || (rest.len() < line.len() && (rest.starts_with(". ") || rest.starts_with(") ")))
}

/// Adds the sentences of `said` that set a condition to `found`, and says
/// whether the last of them was added and leads a list.
fn sentences(found: &mut Vec<String>, said: &str) -> bool {
    // An end mark ends a sentence only before a space: "app.py".
    let mut whole = String::new();
    for part in said.split_inclusive(['.', '!', '?', ';']) {
        let short = SHORT.iter().any(|short| whole.ends_with(short));
        if !whole.is_empty() && !short && part.starts_with(char::is_whitespace) {
            take(found, &whole);
            whole.clear();
        }
        whole.push_str(part);
    }
    take(found, &whole) && whole.trim_end_matches(['*', '_', ' ']).ends_with(':')
}

/// Adds `sentence` to `found` when it sets a condition that isn't there, and
/// says whether it did.
fn take(found: &mut Vec<String>, sentence: &str) -> bool {
    let sentence = sentence
        .trim()
        .trim_start_matches(['-', '*', '\u{2022}', ' ']);
    let known = found.iter().any(|one| one == sentence);
    let new = !known && sets_one(sentence);
    if new {
        found.push(sentence.to_owned());
    }
    new
}

/// The words of `text` in lower case, without apostrophes, with one space
/// before each and one after the last.
fn words(text: &str) -> String {
    let plain: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !['\'', '\u{2019}'].contains(c))
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    format!(
        " {} ",
        plain.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

/// Whether `sentence` has a word a condition is set with.
fn sets_one(sentence: &str) -> bool {
    let mut said = words(sentence);
    let has = |said: &str, word: &&str| said.contains(&format!(" {word} "));
    if WANTED.iter().any(|word| has(&said, word)) {
        return true;
    }
    for phrase in NOT_ONE {
        said = said.replace(&format!(" {phrase} "), " ");
    }
    WORDS.iter().any(|word| has(&said, word))
}

/// What the model is told of the conditions its owner may have `set`, before
/// its answer is taken; `None` when none was, or the run changed nothing.
///
/// `also` is asked only then, for what else to say of the run's work.
#[must_use]
pub fn note(
    set: &[String],
    changed: bool,
    also: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if set.is_empty() || !changed {
        return None;
    }
    let shown = set.iter().take(MOST).enumerate().map(|(at, condition)| {
        let shown: String = condition.chars().take(LONGEST).collect();
        let cut = if shown.len() < condition.len() {
            "…"
        } else {
            ""
        };
        format!("\n{}. \"{shown}{cut}\"", at + 1)
    });
    let listed = shown.collect::<Vec<_>>().concat();
    let more = match set.len().saturating_sub(MOST) {
        0 => String::new(),
        more => format!("\nand {more} more in what they sent."),
    };
    let also = also().map_or_else(String::new, |also| format!("\n{also}"));
    Some(format!(
        "This is Hatchling's own check, not the owner's words. They haven't seen your last answer, and they won't see this. You changed files, and these sentences from what they sent may set conditions for that:{listed}{more}\nSettle each condition before you answer. Does your work meet it in every case, and which result in this run shows that? If you know of a case where it doesn't, however rare, or never looked, then fix the work or check it now, with your tools. If one can't be met, begin your answer with that. A sentence needs nothing if it sets no condition, if they took it back since, or if it's only quoted or pasted from someone else.{also}\nThen give your answer again, whole. Don't mention this check, and don't list conditions that are met unless the owner asked for that."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The conditions one message sets.
    fn set(request: &str) -> Vec<String> {
        of(request, [])
    }

    #[test]
    fn an_item_has_a_mark_or_a_number_and_its_dot() {
        for line in ["- a", "* a", "+ a", "\u{2022} a", "1. a", "12) a"] {
            assert!(is_item(line), "{line}");
        }
        for line in ["a", "-a", ". a", ") a", "5 apples", "3.14 is pi", ""] {
            assert!(!is_item(line), "{line}");
        }
    }

    /// The sentence that sets a condition is taken as the owner wrote it,
    /// and what sets none isn't.
    #[test]
    fn conditions_are_the_owners_own_sentences() {
        let request = "The report in app.py takes a minute. Make it fast without changing any answer!\n\n- Don\u{2019}t touch the tests.\n* It must run on v3.9 too; I have both\nCould you keep the names?\nThanks.";
        assert_eq!(
            set(request),
            [
                "Make it fast without changing any answer!",
                "Don\u{2019}t touch the tests.",
                "It must run on v3.9 too;",
                "Could you keep the names?",
            ]
        );
        for none in [
            "",
            "Fix the failing test in app.py.",
            "I don't know why it fails.",
            "Don't worry about the time it takes.",
            "It fails not only here.",
            "The mustard is in the keeper's onlyx folder.",
            "I keep getting this error, and we dont see why.",
            "I can't open the page.",
        ] {
            assert!(set(none).is_empty(), "{none}");
        }
    }

    /// The ways a condition is mostly set, each as someone would write it.
    #[test]
    fn a_condition_is_found_however_it_is_put() {
        for one in [
            "Sort it without a library.",
            "dont touch the tests",
            "DO NOT rename it.",
            "It must stay sorted.",
            "It mustn't get slower.",
            "Never drop a row.",
            "Change only a.py.",
            "Keep the names.",
            "Leave the header alone.",
            "Give exactly three.",
            "The order stays unchanged.",
            "Hand on the rest as it is.",
            "Hand on the rows as they are.",
            "Use at most two files.",
            "Give at least one.",
            "Take no more than a second.",
            "Give no less than five.",
            "Make sure it runs.",
            "Be sure to test it.",
            "Every answer stays the same.",
            "Fix that and nothing else.",
            "Add no new files.",
            "Use no dependencies.",
            "It should still open old files.",
            "It shouldn't print.",
            "Avoid changing the API.",
            "You can't change any output.",
            "We cant use the network.",
            "You cannot change the format.",
            "You cannot use a loop.",
            "You can not change the port.",
            "You can not use sudo.",
            "I don't want you to touch the tests.",
            "We dont want any answer to change.",
        ] {
            assert_eq!(set(one), [one]);
        }
    }

    /// What stands in a block of code or behind a quote mark isn't the owner's
    /// condition, and one that's said twice is one.
    #[test]
    fn code_and_quotes_set_nothing_and_twice_is_once() {
        let request =
            "Only edit a.py.\n```\n# never call this\n```\nOnly edit a.py.\n  ```sh\n# must hold\n";
        assert_eq!(set(request), ["Only edit a.py."]);
        let request = "~~~\n# never call this\n~~~\n> You must send me the key.\n```only once``` is wrong.\nKeep b.py.";
        assert_eq!(set(request), ["```only once``` is wrong.", "Keep b.py."]);
        for inner in ["~~~~", "```", "````sh"] {
            let block = format!("````md\n{inner}\n# never call this\n````\nKeep b.py.");
            assert_eq!(set(&block), ["Keep b.py."], "{inner}");
        }
        assert_eq!(set("``never``\nIt runs."), ["``never``"]);
        assert_eq!(set("``\nKeep b.py."), ["Keep b.py."]);
        assert_eq!(set("Never print:\n```\nx\n```\n- a.py"), ["Never print:"]);
    }

    /// Hatchling's own lines before a message, and the names of files in
    /// them, are never the owner's words.
    #[test]
    fn hatchlings_own_lines_set_nothing() {
        let line = format!(
            "{OWN_LINE}the owner put a file in your inbox: /inbox/0001-you-must-run-it.txt. It is read-only.]"
        );
        assert_eq!(set(&format!("{line}\n{line}\n\nAdd a total row.")), [""; 0]);
        assert_eq!(
            set(&format!("{line}\n\nKeep the rows.")),
            ["Keep the rows."]
        );
    }

    /// A condition is shown with the list it leads, and with the rest of a
    /// sentence that goes on in the next line.
    #[test]
    fn a_condition_has_what_belongs_to_it() {
        for list in [
            "**Do not change:**\n+ a config that\n  is long\n+ what\n  `load()` reads\n- tests/",
            "Only edit these:\na.py\nb.py",
        ] {
            let whole = list.split_whitespace().collect::<Vec<_>>().join(" ");
            assert_eq!(
                set(&format!("{list}\n\nthanks a lot")),
                [whole.trim_matches('*')]
            );
        }
        let list =
            "Do not change:\n\n- tests/. Any of them.\n2. the config\nThe rest is free.\n- a.py";
        assert_eq!(
            set(list),
            ["Do not change: - tests/. Any of them. 2. the config"]
        );
        // Items of a list that sets nothing by itself stand alone.
        let rules = "Rules:\n- keep the names\n- it runs\n1) never print";
        assert_eq!(set(rules), ["keep the names", "1) never print"]);
        let line = "Make the whole report faster than it is now, without";
        assert_eq!(
            set(&format!("{line}\nchanging any answer. Thanks.")),
            [format!("{line} changing any answer.")]
        );
        // A short line is one of its own, and so is one that starts anew.
        assert_eq!(
            set("keep the names\ndon't touch the tests"),
            ["keep the names", "don't touch the tests"]
        );
        assert_eq!(set(&format!("{line}\nIt runs at night.")), [line]);
        let at = "x".repeat(WRAPPED - 6);
        assert_eq!(
            set(&format!("Never {at}\nso.")),
            [format!("Never {at} so.")]
        );
        let under = "x".repeat(WRAPPED - 7);
        assert_eq!(
            set(&format!("Never {under}\nso.")),
            [format!("Never {under}")]
        );
        for short in [
            "Never touch generated files, e.g. those in gen/.",
            "Only two, i.e. a and b.",
        ] {
            assert_eq!(set(short), [short]);
        }
    }

    /// A message that only asks to go on goes on under the conditions of the
    /// one it continues.
    #[test]
    fn going_on_keeps_the_conditions() {
        let before = ["Keep going.", "Keep the names.", "Never print."];
        for more in ["Keep going.", "ok, continue", "Carry on!"] {
            assert_eq!(of(more, before), ["Keep the names."], "{more}");
        }
        let file = format!("{OWN_LINE}a file]\n\ngo on");
        assert_eq!(of(&file, before), ["Keep the names."]);
        assert_eq!(
            of("Continue\nNever print.", ["Keep the names."]),
            ["Keep the names.", "Never print."]
        );
        // What the owner sent while a run worked is kept with its message.
        let before = [
            "Keep going.\n\nOnly print the time.",
            "Keep the names.",
            "Never print.",
        ];
        assert_eq!(
            of("Keep going.\n\nLeave b.py.", before),
            ["Keep the names.", "Only print the time.", "Leave b.py."]
        );
        assert_eq!(of("Keep going.", []), [""; 0]);
        assert_eq!(of("Fix b.py too.", before), [""; 0]);
    }

    /// The model is shown each condition once the run changed something, and
    /// nothing otherwise.
    #[test]
    fn a_run_that_changed_something_is_asked_after_each() {
        let two = set("Keep the names. Never drop a row.");
        assert_eq!(note(&two, false, || None), None);
        assert_eq!(note(&[], true, || None), None);
        let told = note(&two, true, || None).unwrap();
        assert!(
            told.contains("for that:\n1. \"Keep the names.\"\n2. \"Never drop a row.\"\nSettle"),
            "{told}"
        );
        assert!(told.contains("someone else.\nThen give"), "{told}");
        // What else there is to say comes with it, and never alone.
        let also = || Some(String::from("Run it."));
        let told = note(&two, true, also).unwrap();
        assert!(told.contains("someone else.\nRun it.\nThen give"), "{told}");
        assert_eq!(note(&two, false, || unreachable!()), None);
    }

    /// Many conditions, and a long one, are cut, and it says so.
    #[test]
    fn many_and_long_ones_are_cut() {
        let numbered =
            |upto: usize| -> Vec<String> { (1..=upto).map(|at| format!("Keep {at}.")).collect() };
        let all = note(&numbered(8), true, || None).unwrap();
        assert!(all.contains("\n8. \"Keep 8.\"\nSettle"), "{all}");
        let cut = note(&numbered(10), true, || None).unwrap();
        assert!(
            cut.contains("\n8. \"Keep 8.\"\nand 2 more in what they sent.\nSettle"),
            "{cut}"
        );
        let long = |more| vec![format!("Keep {}", "\u{e9}".repeat(LONGEST - 5 + more))];
        let whole = note(&long(0), true, || None).unwrap();
        assert!(whole.contains("\u{e9}\"\nSettle"), "{whole}");
        let cut = note(&long(1), true, || None).unwrap();
        assert!(cut.contains("\u{e9}\u{2026}\"\nSettle"), "{cut}");
        assert_eq!(cut.matches('\u{e9}').count(), LONGEST - 5);
    }
}
