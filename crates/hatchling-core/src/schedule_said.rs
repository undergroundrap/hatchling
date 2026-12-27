//! What the owner's schedules said in the chat, as a chat run is told it
//! (#1506): so the owner can answer one right there.
//!
//! Beside them, what became of a schedule that a run asked for there (#1494),
//! once the owner decided or their time ran out: a note of Hatchling's own.

use serde::{Deserialize, Serialize};

use crate::conversation::escaped;

/// The most a run is told of: the newest.
pub const MOST: usize = 8;

/// How many notes are among them, whatever was said since, the newest no first:
/// it holds for longer than a schedule takes to say eight things more.
pub const NOTES: usize = 2;

/// The most bytes of one, as [`ScheduleSaid::new`] cuts it.
pub const MOST_OF_ONE: usize = 4 * 1024;

/// The most bytes of what a schedule was asked that are told with it.
const MOST_ASKED: usize = 200;

/// The most bytes of all of them, taken out of the history's room: a quarter
/// of the least there is. It's the same at every window, so whoever fits them
/// first knows what the run is given.
pub const MOST_OF_ALL: usize = 6 * 1024;

/// What JSON adds to one: its braces, its names and its quotes, at most.
const AROUND: usize = 40;

/// What it adds to a note.
const NOTED: usize = 12;

/// The most bytes of the [`NOTES`] that are always told, however long what
/// they're of is: a third of them all, so the rest has its room. Who writes one
/// holds it to its share.
pub const MOST_OF_NOTES: usize = MOST_OF_ALL / 3;

/// What ends one that was cut.
const CUT: &str = " [cut here]";

/// One thing a schedule said in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSaid {
    /// When, on the owner's machine, in words.
    pub at: String,
    /// Whether it's Hatchling's own note of what became of a schedule asked
    /// for in the chat. That's said here alone: what a schedule said may claim
    /// anything.
    #[serde(default, skip_serializing_if = "is_no_note")]
    pub note: bool,
    /// Whether it's a note that the owner said no. It's for [`chosen`] alone,
    /// and never sent: the run is told so by its text.
    #[serde(skip)]
    pub no: bool,
    /// What the schedule was asked to do, when that's known: a run's words, of
    /// one asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    /// What it said.
    pub text: String,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde gives a field by reference"
)]
const fn is_no_note(note: &bool) -> bool {
    !*note
}

impl ScheduleSaid {
    /// What a schedule that was `asked` that said as `text`, `at` a time:
    /// each cut to its bound.
    #[must_use]
    pub fn new(at: String, asked: Option<&str>, text: &str) -> Self {
        Self {
            at,
            note: false,
            no: false,
            asked: asked.map(|asked| cut(asked, MOST_ASKED)),
            text: cut(text, MOST_OF_ONE),
        }
    }

    /// The same, as Hatchling's own note if `note`.
    #[must_use]
    pub fn noted(self, note: bool) -> Self {
        Self { note, ..self }
    }

    /// The same, as a note of a no of the owner's if `no`.
    #[must_use]
    pub fn of_a_no(self, no: bool) -> Self {
        Self { no, ..self }
    }

    /// The bytes it takes in JSON, or a few more.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let asked = self.asked.as_deref().map_or(0, escaped);
        [escaped(&self.at), asked, escaped(&self.text)]
            .into_iter()
            .fold(
                if self.note { AROUND + NOTED } else { AROUND },
                usize::saturating_add,
            )
    }
}

/// `text`, cut at a character's edge to at most `most` bytes of JSON, with
/// what says so.
#[must_use]
pub fn cut(text: &str, most: usize) -> String {
    if escaped(text) <= most {
        return text.to_owned();
    }
    let room = most.saturating_sub(CUT.len());
    let mut taken = 0_usize;
    let mut kept: String = text
        .chars()
        .take_while(|letter| {
            taken = taken.saturating_add(escaped(letter.encode_utf8(&mut [0; 4])));
            taken <= room
        })
        .collect();
    kept.push_str(CUT);
    kept
}

/// Which of `said`, oldest first, are told in `budget` bytes, each in its
/// place.
///
/// Whole ones, at most [`MOST`]: [`NOTES`] notes first, the newest no and then
/// the newest of the others, and after them the newest that fit beside. One that
/// doesn't fit ends them there, so past those notes none is left out between
/// two that are told.
#[must_use]
pub fn chosen(said: &[ScheduleSaid], budget: usize) -> Vec<bool> {
    let mut left = budget;
    let mut fits = |one: &ScheduleSaid| {
        let rest = left.checked_sub(one.bytes());
        left = rest.unwrap_or(left);
        rest.is_some()
    };
    let newest = || said.iter().enumerate().rev();
    let notes = newest().filter(|(_, one)| one.note);
    let no = notes.clone().find(|(_, one)| one.no);
    let rest = notes.filter(|(at, _)| no.is_none_or(|(no, _)| no != *at));
    let notes: Vec<usize> = no
        .into_iter()
        .chain(rest)
        .take(NOTES)
        .take_while(|(_, one)| fits(one))
        .map(|(at, _)| at)
        .collect();
    let others = MOST.saturating_sub(notes.len());
    let others: Vec<usize> = newest()
        .filter(|(at, _)| !notes.contains(at))
        .take(others)
        .take_while(|(_, one)| fits(one))
        .map(|(at, _)| at)
        .collect();
    (0..said.len())
        .map(|at| notes.contains(&at) || others.contains(&at))
        .collect()
}

/// Those of `said` that are [`chosen`] for `budget` bytes, oldest first.
#[must_use]
pub fn fitted(said: &[ScheduleSaid], budget: usize) -> Vec<ScheduleSaid> {
    said.iter()
        .zip(chosen(said, budget))
        .filter(|(_, is_told)| *is_told)
        .map(|(one, _)| one.clone())
        .collect()
}

/// The bytes `said` takes, as [`fitted`] counts them.
#[must_use]
pub fn bytes(said: &[ScheduleSaid]) -> usize {
    said.iter()
        .map(ScheduleSaid::bytes)
        .fold(0, usize::saturating_add)
}

/// Reads what a chat run was told, held to the bounds the broker fits it to.
///
/// # Errors
///
/// Why it isn't that: the broker never sends more.
pub fn parse(raw: &str) -> Result<Vec<ScheduleSaid>, String> {
    let said: Vec<ScheduleSaid> = serde_json::from_str(raw)
        .map_err(|error| format!("expected a JSON array of what schedules said: {error}"))?;
    if said.len() > MOST {
        return Err(format!("more than {MOST}"));
    }
    if bytes(&said) > MOST_OF_ALL {
        return Err(format!("past {MOST_OF_ALL} bytes"));
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::Bounds;

    fn one(text: &str) -> ScheduleSaid {
        ScheduleSaid::new(String::from("Friday, 08:00"), Some("Say hello."), text)
    }

    fn texts(said: &[ScheduleSaid]) -> Vec<&str> {
        said.iter().map(|one| one.text.as_str()).collect()
    }

    /// The newest, oldest first, up to the most; and one too big ends them.
    #[test]
    fn the_newest_that_fit_are_told() {
        let many: Vec<ScheduleSaid> = (0..=MOST).map(|n| one(&format!("said {n}"))).collect();
        let given = fitted(&many, MOST_OF_ALL);
        assert_eq!(given.len(), MOST);
        assert_eq!(given.first(), many.get(1), "the oldest goes");
        assert_eq!(given.last(), many.last());

        let three = [one("a"), one(&"b".repeat(500)), one("c")];
        let all = bytes(&three);
        assert_eq!(fitted(&three, all), three, "to the byte");
        assert_eq!(
            texts(&fitted(&three, all - 1)),
            ["b".repeat(500).as_str(), "c"]
        );
        assert_eq!(texts(&fitted(&three, 300)), ["c"], "not a, past a gap");
        assert_eq!(fitted(&three, 10), []);
    }

    /// The newest two notes are told however much was said since, in the same
    /// room and the same number, and what's fitted once is fitted the same
    /// again.
    #[test]
    fn the_newest_two_notes_are_told_all_the_same() {
        let note = |text: &str| one(text).noted(true);
        let mut all = vec![note("no 1"), note("no 2"), one("early"), note("no 3")];
        all.extend((0..MOST).map(|n| one(&format!("said {n}"))));
        let given = fitted(&all, MOST_OF_ALL);
        let last: Vec<String> = (2..MOST).map(|n| format!("said {n}")).collect();
        let mut expected = vec!["no 2", "no 3"];
        expected.extend(last.iter().map(String::as_str));
        assert_eq!(texts(&given), expected);
        assert_eq!(fitted(&given, MOST_OF_ALL), given);

        // Long ones since take what room the notes leave.
        let long = |n: usize| one(&format!("{n}{}", "b".repeat(1500)));
        let mut all = vec![note("no 1"), note("no 2")];
        all.extend((0..6).map(long));
        let given = fitted(&all, MOST_OF_ALL);
        assert_eq!(given.len(), 5);
        assert_eq!(texts(&given).get(..2).unwrap(), ["no 1", "no 2"]);
        assert_eq!(given.last(), all.last());
        assert!(bytes(&given) <= MOST_OF_ALL);
        assert_eq!(fitted(&given, MOST_OF_ALL), given);

        // Two that don't fit together: the newer one, and the newest beside.
        let whole = "c".repeat(MOST_OF_ONE);
        let all = [note(&whole), note(&whole), one("last")];
        let given = fitted(&all, MOST_OF_ALL);
        assert_eq!(given.as_slice(), all.get(1..).unwrap());
        assert_eq!(fitted(&all, 10), []);
    }

    /// A no is told past any number of newer notes, with the newest of those,
    /// and so is the older no of two only when nothing newer takes its place.
    /// What's fitted once is fitted the same again, and nothing of it is sent.
    #[test]
    fn the_newest_no_is_told_past_newer_notes() {
        let note = |text: &str| one(text).noted(true);
        let no = |text: &str| note(text).of_a_no(true);
        let mut all = vec![no("no 1"), no("no 2"), note("yes 1"), note("yes 2")];
        all.push(note("yes 3"));
        let long = |n: usize| one(&format!("{n}{}", "b".repeat(1500)));
        all.extend((0..6).map(long));
        let given = fitted(&all, MOST_OF_ALL);
        assert_eq!(texts(&given).get(..2).unwrap(), ["no 2", "yes 3"]);
        assert!(given.iter().skip(2).all(|one| !one.note));
        assert_eq!(fitted(&given, MOST_OF_ALL), given);

        // Two of them, a no the newest: the other is the newest of the rest.
        all.push(no("no 3"));
        let given = fitted(&all, MOST_OF_ALL);
        let notes: Vec<&ScheduleSaid> = given.iter().filter(|one| one.note).collect();
        assert_eq!(notes.len(), NOTES);
        assert_eq!(notes.first().unwrap().text, "yes 3");
        assert_eq!(notes.last().unwrap().text, "no 3");
        let raw = serde_json::to_string(&no("a")).unwrap();
        assert_eq!(raw, serde_json::to_string(&note("a")).unwrap());
    }

    /// What's told of one takes no more than its bound, whatever it holds,
    /// and says that it was cut.
    #[test]
    fn a_long_one_is_cut_and_says_so() {
        assert_eq!(one("short").text, "short");
        let exact = "x".repeat(MOST_OF_ONE);
        assert_eq!(one(&exact).text, exact);
        for long in ["x".repeat(MOST_OF_ONE + 1), "\u{1}é\"".repeat(MOST_OF_ONE)] {
            let kept = one(&long).text;
            let whole = kept.strip_suffix(CUT).unwrap();
            assert!(long.starts_with(whole));
            let size = escaped(&kept);
            assert!(size <= MOST_OF_ONE, "{size}");
            assert!(size > MOST_OF_ONE - 10, "as much as fits: {size}");
        }
        let asked = ScheduleSaid::new(String::new(), Some(&"y".repeat(900)), "z").asked;
        assert_eq!(asked.map(|asked| asked.len()), Some(MOST_ASKED));
    }

    /// The count is never under what JSON takes, so what's fitted is read.
    #[test]
    fn what_is_fitted_is_read_back() {
        for text in ["plain", "a \"quote\"\nand a line", "\u{1}\u{2}"] {
            let said = [
                one(text),
                ScheduleSaid::new(String::from("now"), None, text),
                one(text).noted(true),
            ];
            let raw = serde_json::to_string(&said).unwrap();
            assert!(raw.len() <= bytes(&said) + said.len() + 1, "{raw}");
            assert_eq!(parse(&raw).unwrap(), said);
        }
    }

    /// Only a note says that it's one, and counts what that takes.
    #[test]
    fn only_a_note_is_marked_as_one() {
        let [said, note] = [false, true].map(|note| one("it's Hatchling's").noted(note));
        let raw = |one: &ScheduleSaid| serde_json::to_string(one).unwrap();
        assert!(!raw(&said).contains("note"));
        assert!(raw(&note).contains(r#""note":true"#));
        assert_eq!(raw(&note).len() - raw(&said).len(), NOTED);
        assert_eq!(note.bytes() - said.bytes(), NOTED);
    }

    /// Never more than the broker sends.
    #[test]
    fn past_the_bounds_is_refused() {
        let raw = |said: &[ScheduleSaid]| serde_json::to_string(said).unwrap();
        let many = vec![one("a"); MOST + 1];
        assert_eq!(parse(&raw(&many)).unwrap_err(), "more than 8");
        let most = vec![one("a"); MOST];
        assert_eq!(parse(&raw(&most)).unwrap(), most);

        let around = one("").bytes() * 2;
        let full = |size: usize| {
            let half = "x".repeat(size / 2);
            [one(&half), one(&half)]
        };
        let all = full(MOST_OF_ALL - around);
        assert_eq!(bytes(&all), MOST_OF_ALL, "to the byte");
        assert_eq!(parse(&raw(&all)).unwrap(), all);
        let refused = parse(&raw(&full(MOST_OF_ALL - around + 2))).unwrap_err();
        assert!(refused.starts_with("past "), "{refused}");
        for bad in ["[1]", "{}", r#"[{"at":"a","text":"b","more":1}]"#] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// The least history has room for the longest one, and keeps most of it.
    #[test]
    fn they_take_a_quarter_of_the_least_history() {
        assert_eq!(MOST_OF_ALL * 4, Bounds::LEAST.history_bytes);
        assert_eq!((MOST_OF_ONE, MOST_OF_ALL), (4_096, 6_144));
        assert_eq!(MOST_OF_NOTES, 2_048);
        let longest = ScheduleSaid::new(
            "x".repeat(100),
            Some(&"y".repeat(MOST_ASKED)),
            &"z".repeat(MOST_OF_ONE),
        );
        assert_eq!(fitted(&[longest], MOST_OF_ALL).len(), 1);
    }
}
