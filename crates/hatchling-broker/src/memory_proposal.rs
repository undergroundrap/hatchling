//! What the agent asks to keep, checked before the owner is asked
//! (WO-048, v35).
//!
//! A proposal says what kind of thing it is. Guidance and facts about
//! ongoing work also say why and when they apply, so a kept rule can be
//! weighed at its edges and not only followed. A proposal may name a day
//! after which the owner is asked to confirm it.
//!
//! **Dates are dates** (the maintainer's decision of 2026-11-26). A kept
//! memory is read in later weeks: "next Thursday" would mean a different
//! day each week. So:
//! - a day the proposal names is `YYYY-MM-DD`, a real one, after today;
//! - its words, reason and when-it-applies may not use a relative date
//!   ("tomorrow", "next Thursday", "in two weeks").
//!
//! The agent is told which, and to name the calendar date instead.

use hatchling_memory::MemoryKind;
use hatchling_memory::recall_index::unseen;

use crate::memory_keep::MAX_PROPOSAL_BYTES;

/// The longest a reason, or when one applies, is, in bytes.
pub const MAX_REASON_BYTES: usize = 500;

pub use hatchling_memory::recall_index::MAX_DESCRIPTION_BYTES;

/// Seconds in a day.
const DAY_SECS: u64 = 86_400;

/// What the agent asks to keep, as it said it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked<'a> {
    /// The words to keep.
    pub content: &'a str,
    /// What kind of thing it is.
    pub kind: Option<&'a str>,
    /// Why.
    pub why: Option<&'a str>,
    /// When it applies.
    pub how_to_apply: Option<&'a str>,
    /// What it's about, in one line, for recall (#1107).
    pub description: Option<&'a str>,
    /// The day after which the owner is asked to confirm it.
    pub check_by: Option<&'a str>,
    /// Whether it records something known not to be so.
    pub absence: bool,
    /// The id of a recalled memory it corrects.
    pub supersedes: Option<&'a str>,
}

impl<'a> Asked<'a> {
    /// A fact about the owner, in `content`, with nothing else said.
    #[must_use]
    pub const fn about_owner(content: &'a str) -> Self {
        Self {
            content,
            kind: Some("owner"),
            why: None,
            how_to_apply: None,
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
        }
    }
}

/// A recalled memory a proposal would replace, as the owner approved it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replaced {
    /// Its id.
    pub id: String,
    /// Its words.
    pub content: String,
}

/// A proposal the broker checked: what's put to the owner, and what's kept
/// once they approve. Sealed whole beside a review item that waits for them
/// (WO-057).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checked {
    /// The words, trimmed.
    pub content: String,
    /// What kind of thing it is.
    pub kind: MemoryKind,
    /// Why, when given.
    pub why: Option<String>,
    /// When it applies, when given.
    pub how_to_apply: Option<String>,
    /// What it's about, in one line, when given (#1107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The day to check it again, `YYYY-MM-DD`, when given.
    pub check_by: Option<String>,
    /// Whether it records something known not to be so.
    pub absence: bool,
    /// The recalled memory it replaces, which [`check`] leaves for the
    /// store to say ([`crate::memory_keep::propose`]).
    pub supersedes: Option<Replaced>,
}

impl Checked {
    /// All that's kept of it that somebody wrote: its words, why, when it
    /// applies and what it's about.
    pub(crate) fn said(&self) -> Vec<&str> {
        [&self.why, &self.how_to_apply, &self.description]
            .into_iter()
            .flatten()
            .chain(std::iter::once(&self.content))
            .map(String::as_str)
            .collect()
    }

    /// A fact about the owner, in `content`, with nothing else said.
    #[cfg(test)]
    pub(crate) fn owner(content: &str) -> Self {
        Self {
            content: content.to_owned(),
            kind: MemoryKind::Owner,
            why: None,
            how_to_apply: None,
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
        }
    }
}

/// Why a proposal isn't put to the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfit {
    /// Its words are empty, too long, or hold control characters.
    Words,
    /// What the agent is told to change. Never the proposal's own words:
    /// the log says it too (#834).
    Said(String),
    /// It names a day relative to today: the phrase, from its own words.
    Dated(String),
}

/// What [`Unfit::Dated`] is said as where the agent's words aren't: the
/// log, and the run's trail (#834).
pub const DATED: &str = "it names a day relative to today";

/// What [`Unfit::Words`] is said as.
const UNFIT_WORDS: &str = "its words are empty, too long, or hold control characters";

impl Unfit {
    /// What the agent is told: what to change.
    #[must_use]
    pub fn told(&self) -> String {
        match self {
            Self::Words => String::from(UNFIT_WORDS),
            Self::Said(said) => said.clone(),
            Self::Dated(phrase) => format!(
                "“{phrase}” means a different day next week: name the calendar date instead, as YYYY-MM-DD"
            ),
        }
    }

    /// What the log says of it (#834): never the proposal's own words.
    #[must_use]
    pub fn logged(&self) -> &str {
        match self {
            Self::Words => UNFIT_WORDS,
            Self::Said(said) => said,
            Self::Dated(_) => DATED,
        }
    }
}

/// Checks `asked`, today being the day of `now_secs`.
///
/// # Errors
///
/// [`Unfit`] when it isn't to be put to the owner.
pub fn check(asked: &Asked<'_>, now_secs: u64) -> Result<Checked, Unfit> {
    let checked = check_as_kept(asked, now_secs)?;
    if matches!(checked.kind, MemoryKind::Guidance | MemoryKind::Work)
        && (checked.why.is_none() || checked.how_to_apply.is_none())
    {
        return Err(Unfit::Said(String::from(
            "guidance and facts about work say why and how_to_apply, in the owner's terms",
        )));
    }
    Ok(checked)
}

/// [`check`], but for the reasons that guidance and facts about work say.
///
/// One that's kept already may have none, the owner's own or one kept without
/// what they didn't say (#1514), and is corrected as it is.
///
/// # Errors
///
/// As [`check`]'s.
pub fn check_as_kept(asked: &Asked<'_>, now_secs: u64) -> Result<Checked, Unfit> {
    let content = asked.content.trim();
    if let Some(unseen) = [
        Some(content),
        asked.why,
        asked.how_to_apply,
        asked.description,
    ]
    .into_iter()
    .flatten()
    .find_map(|text| unseen_in(text, ASK_AGAIN))
    {
        return Err(Unfit::Said(unseen));
    }
    if let Some(note) = note_in(content, ASK_AGAIN) {
        return Err(Unfit::Said(note));
    }
    if !fit_text(content, MAX_PROPOSAL_BYTES) {
        return Err(Unfit::Words);
    }
    let kind = match asked.kind.map(str::trim) {
        Some("owner") => MemoryKind::Owner,
        Some("guidance") => MemoryKind::Guidance,
        Some("work") => MemoryKind::Work,
        Some("pointer") => MemoryKind::Pointer,
        _ => {
            return Err(said(
                "say what kind of thing it is: owner, guidance, work or pointer",
            ));
        }
    };
    let why = reason(asked.why, "why")?;
    let how_to_apply = reason(asked.how_to_apply, "how_to_apply")?;
    let description = described(asked.description)?;
    for text in [
        Some(content),
        why.as_deref(),
        how_to_apply.as_deref(),
        description.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(phrase) = relative_date(text) {
            return Err(Unfit::Dated(phrase));
        }
    }
    let check_by = match asked.check_by.map(str::trim) {
        None | Some("") => None,
        Some(raw) => match calendar_day(raw) {
            Some(day) if day > now_secs / DAY_SECS => Some(raw.to_owned()),
            _ => {
                return Err(said(
                    "check_by is a calendar day after today, as YYYY-MM-DD",
                ));
            }
        },
    };
    Ok(Checked {
        content: content.to_owned(),
        kind,
        why,
        how_to_apply,
        description,
        check_by,
        absence: asked.absence,
        supersedes: None,
    })
}

/// The owner's own words, of `kind`, as their memory file saves them
/// (WO-059): checked as the agent's are, not empty, within their bound,
/// with no control characters but line breaks, and naming no day relative
/// to today. Unlike the agent's, they needn't say why: the owner decides.
///
/// # Errors
///
/// Why they can't be kept, in the owner's terms.
pub(crate) fn check_owners(content: &str, kind: MemoryKind) -> Result<Checked, Unfit> {
    let content = content.trim();
    if let Some(unseen) = unseen_in(content, TAKE_OUT) {
        return Err(Unfit::Said(unseen));
    }
    if let Some(note) = note_in(content, TAKE_OUT) {
        return Err(Unfit::Said(note));
    }
    if !fit_text(content, MAX_PROPOSAL_BYTES) {
        return Err(Unfit::Words);
    }
    if let Some(phrase) = relative_date(content) {
        return Err(Unfit::Dated(phrase));
    }
    Ok(Checked {
        content: content.to_owned(),
        ..checked_as(kind)
    })
}

/// A proposal of `kind`, with nothing said yet.
const fn checked_as(kind: MemoryKind) -> Checked {
    Checked {
        content: String::new(),
        kind,
        why: None,
        how_to_apply: None,
        description: None,
        check_by: None,
        absence: false,
        supersedes: None,
    }
}

/// A lasting wish the memory loop found, in the owner's own words (WO-081):
/// guidance, held to what [`check_owners`] holds theirs to.
///
/// "From today on" says when a wish starts, as "from now on" does, and names
/// no day: a wish may say it, but no other.
///
/// It comes with whether it may hold only for a time, or from a day on
/// ([`crate::memory_lasting`]): then it's for the owner to decide.
///
/// # Errors
///
/// Why it can't be kept.
pub(crate) fn check_wish(words: &str) -> Result<(Checked, bool), Unfit> {
    let wish = |words: &str| check_owners(words, MemoryKind::Guidance);
    let words = words.trim();
    // Checked with that phrase as it's meant, and kept as it was said.
    let (checked, dated) = match wish(&crate::memory_lasting::with_no_start(words)) {
        Ok(checked) => (checked, !crate::memory_lasting::is_lasting(words)),
        Err(Unfit::Dated(_)) => (checked_as(MemoryKind::Guidance), true),
        Err(unfit) => return Err(unfit),
    };
    let checked = Checked {
        content: words.to_owned(),
        ..checked
    };
    Ok((checked, dated))
}

/// What the agent is told.
fn said(why: &str) -> Unfit {
    Unfit::Said(why.to_owned())
}

/// What a run is told to do about a character that isn't seen.
const ASK_AGAIN: &str = "ask again without it";

/// What the owner is told to do about one in their document.
const TAKE_OUT: &str = "take it out to save";

/// What's said of `text` when it holds a character the owner wouldn't see
/// ([`unseen`]): which one, and `then`, what to do.
fn unseen_in(text: &str, then: &str) -> Option<String> {
    unseen(text).map(|c| {
        format!(
            "the words hold a character that isn't seen (U+{:04X}): {then}",
            u32::from(c)
        )
    })
}

/// What's said of `text` when it holds a note like the one that ends each
/// memory in the owner's file (WO-059), and `then`, what to do: the file would
/// hide it from them, or couldn't be read where the memory ends.
fn note_in(text: &str, then: &str) -> Option<String> {
    text.split("<!--")
        .skip(1)
        .any(|note| note.trim_start().starts_with("m:"))
        .then(|| {
            format!(
                "the words hold the note <!-- m:, which marks where a memory ends in the MEMORY file: {then}"
            )
        })
}

/// Whether `text` is something to keep: not empty, at most `max` bytes,
/// and no control characters but line breaks.
fn fit_text(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.chars().all(|c| c == '\n' || !c.is_control())
}

/// A reason given as `name`, trimmed, or none when it's empty.
fn reason(given: Option<&str>, name: &str) -> Result<Option<String>, Unfit> {
    let Some(text) = given.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if fit_text(text, MAX_REASON_BYTES) {
        Ok(Some(text.to_owned()))
    } else {
        Err(Unfit::Said(format!(
            "{name} is at most {MAX_REASON_BYTES} bytes, without control characters"
        )))
    }
}

/// A description given, trimmed, or none when it's empty: one line, with
/// no control characters, line separators or invisible formatting, within
/// its bound (#1107). Formatting such as a right-to-left override would
/// show the owner its words in another order than a run reads them.
fn described(given: Option<&str>) -> Result<Option<String>, Unfit> {
    let Some(text) = given.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    if text.len() <= MAX_DESCRIPTION_BYTES
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        && unseen(text).is_none()
    {
        Ok(Some(text.to_owned()))
    } else {
        Err(Unfit::Said(format!(
            "description is one line of at most {MAX_DESCRIPTION_BYTES} bytes"
        )))
    }
}

/// The day number since 1970-01-01 of `raw`, when it's a real calendar
/// day written `YYYY-MM-DD`.
fn calendar_day(raw: &str) -> Option<u64> {
    let midnight = format!("{raw}T00:00:00Z");
    let at: hatchling_scheduler::Timestamp = midnight.parse().ok()?;
    // Written back exactly as given: no other shape the parser also takes.
    if at.to_string() != midnight {
        return None;
    }
    u64::try_from(at.as_second())
        .ok()
        .map(|secs| secs / DAY_SECS)
}

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// Words that name a day only relative to when they're read.
const ALONE: [&str; 4] = ["today", "tonight", "tomorrow", "yesterday"];

/// Words that, before a weekday or a span, make it relative.
const LEADS: [&str; 4] = ["next", "last", "this", "coming"];

/// The spans a count is of.
const SPANS: [&str; 8] = [
    "day", "days", "week", "weeks", "month", "months", "year", "years",
];

/// Counts, as words.
const COUNTS: [&str; 15] = [
    "a", "an", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "few", "couple", "several",
];

/// Whether `word` is a count: a number or a word for one.
pub(crate) fn is_count(word: &str) -> bool {
    // `word` is never empty: the words are split and the empty dropped.
    COUNTS.contains(&word) || word.bytes().all(|byte| byte.is_ascii_digit())
}

/// The first relative date `text` uses, as it says it.
fn relative_date(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let at = |index: usize| words.get(index).copied().unwrap_or_default();
    for index in 0..words.len() {
        let word = at(index);
        if ALONE.contains(&word) {
            return Some(word.to_owned());
        }
        let next = at(index + 1);
        if LEADS.contains(&word)
            && (WEEKDAYS.contains(&next) || SPANS.contains(&next) || next == "weekend")
        {
            return Some(format!("{word} {next}"));
        }
        // "in two weeks", "in 3 days".
        if word == "in" && is_count(next) && SPANS.contains(&at(index + 2)) {
            return Some(format!("in {next} {}", at(index + 2)));
        }
        // "two weeks ago", "3 days from now".
        if is_count(word) && SPANS.contains(&next) {
            let after = at(index + 2);
            if after == "ago" || (after == "from" && at(index + 3) == "now") {
                let tail = if after == "ago" { "ago" } else { "from now" };
                return Some(format!("{word} {next} {tail}"));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noon on 2026-11-26, UTC.
    const NOW: u64 = 1_795_694_400;

    const fn asked<'a>(content: &'a str, kind: &'a str) -> Asked<'a> {
        Asked {
            kind: Some(kind),
            ..Asked::about_owner(content)
        }
    }

    #[test]
    fn each_kind_is_checked_and_guidance_and_work_say_why_and_when() {
        let owner = check(&Asked::about_owner("  Their cat is Biscuit.  "), NOW).unwrap();
        assert_eq!(
            owner,
            Checked {
                content: String::from("Their cat is Biscuit."),
                kind: MemoryKind::Owner,
                why: None,
                how_to_apply: None,
                description: None,
                check_by: None,
                absence: false,
                supersedes: None,
            }
        );
        let absent = check(
            &Asked {
                absence: true,
                ..Asked::about_owner("They have no car.")
            },
            NOW,
        )
        .unwrap();
        assert!(absent.absence, "a settled negative is kept as one");
        assert_eq!(
            check(&asked("The plan is in docs/.", "pointer"), NOW)
                .unwrap()
                .kind,
            MemoryKind::Pointer
        );
        for kind in [None, Some(""), Some("fact"), Some("Owner")] {
            assert_eq!(
                check(
                    &Asked {
                        kind,
                        ..Asked::about_owner("x")
                    },
                    NOW
                ),
                Err(said(
                    "say what kind of thing it is: owner, guidance, work or pointer"
                )),
                "{kind:?}"
            );
        }
        for kind in ["guidance", "work"] {
            let bare = asked("Use metric units.", kind);
            let missing = Err(said(
                "guidance and facts about work say why and how_to_apply, in the owner's terms",
            ));
            assert_eq!(check(&bare, NOW), missing);
            assert_eq!(
                check(
                    &Asked {
                        why: Some("They're in Europe."),
                        ..bare
                    },
                    NOW
                ),
                missing
            );
            assert_eq!(
                check(
                    &Asked {
                        how_to_apply: Some("Any measurement."),
                        ..bare
                    },
                    NOW
                ),
                missing
            );
            assert_eq!(
                check(
                    &Asked {
                        why: Some(" "),
                        how_to_apply: Some("Any measurement."),
                        ..bare
                    },
                    NOW
                ),
                missing
            );
            let whole = check(
                &Asked {
                    why: Some(" They're in Europe. "),
                    how_to_apply: Some("Any measurement."),
                    ..bare
                },
                NOW,
            )
            .unwrap();
            assert_eq!(whole.why.as_deref(), Some("They're in Europe."));
            assert_eq!(whole.how_to_apply.as_deref(), Some("Any measurement."));
        }
    }

    #[test]
    fn words_and_reasons_are_bounded() {
        for bad in ["", "   ", "a\u{7}b"] {
            assert_eq!(
                check(&Asked::about_owner(bad), NOW),
                Err(Unfit::Words),
                "{bad:?}"
            );
        }
        let at_bound = "x".repeat(MAX_PROPOSAL_BYTES);
        assert!(check(&Asked::about_owner(&at_bound), NOW).is_ok());
        let over = "x".repeat(MAX_PROPOSAL_BYTES + 1);
        assert_eq!(check(&Asked::about_owner(&over), NOW), Err(Unfit::Words));
        assert!(check(&Asked::about_owner("two\nlines"), NOW).is_ok());
        let reason_at = "y".repeat(MAX_REASON_BYTES);
        let reason_over = "y".repeat(MAX_REASON_BYTES + 1);
        assert!(
            check(
                &Asked {
                    why: Some(&reason_at),
                    ..Asked::about_owner("x")
                },
                NOW
            )
            .is_ok()
        );
        assert_eq!(
            check(
                &Asked {
                    why: Some(&reason_over),
                    ..Asked::about_owner("x")
                },
                NOW
            ),
            Err(Unfit::Said(String::from(
                "why is at most 500 bytes, without control characters"
            )))
        );
        assert_eq!(
            check(
                &Asked {
                    how_to_apply: Some("a\u{1}b"),
                    ..Asked::about_owner("x")
                },
                NOW
            ),
            Err(Unfit::Said(String::from(
                "how_to_apply is at most 500 bytes, without control characters"
            )))
        );
    }

    /// A character the owner wouldn't see, in a memory's words, why, when
    /// it applies or its description, is refused and named, so the run can
    /// ask again without it: words hidden in it would pass the check of
    /// what the owner said and reach every later run. One kept in the
    /// owner's own document is refused too.
    #[test]
    fn a_hidden_character_is_refused_wherever_it_is() {
        for c in [
            '\u{E0041}',
            '\u{E0001}',
            '\u{E007F}',
            '\u{E0100}',
            '\u{E01EF}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{034F}',
            '\u{115F}',
            '\u{3164}',
            '\u{FFA0}',
            '\u{FFF9}',
            '\u{180B}',
            '\u{200B}',
            '\u{202E}',
            '\u{2066}',
            '\u{00AD}',
            '\u{FEFF}',
            '\u{061C}',
        ] {
            let words = format!("The owner uses metric.{c}");
            let said = |then: &str| {
                Err(Unfit::Said(format!(
                    "the words hold a character that isn't seen (U+{:04X}): {then}",
                    u32::from(c)
                )))
            };
            let plain = Asked::about_owner("The owner uses metric.");
            for asked in [
                Asked::about_owner(&words),
                Asked {
                    why: Some(&words),
                    ..plain
                },
                Asked {
                    how_to_apply: Some(&words),
                    ..plain
                },
                Asked {
                    description: Some(&words),
                    ..plain
                },
            ] {
                assert_eq!(
                    check(&asked, NOW),
                    said("ask again without it"),
                    "{c:?} in {asked:?}"
                );
            }
            assert_eq!(
                check_owners(&words, MemoryKind::Owner),
                said("take it out to save"),
                "{c:?} in the owner's document"
            );
        }
        // What's seen passes: accents, other scripts, symbols, dashes, and
        // a mark where it's part of how the text is written, in its
        // description too.
        for seen in [
            "Café in Zürich",
            "東京の住所",
            "Coffee ☕ at 9",
            "en – em — dash",
            "حساب",
            "They \u{2764}\u{FE0F} sushi",
            "Works as a \u{1F469}\u{200D}\u{1F4BB}",
            "\u{06A9}\u{062A}\u{0627}\u{0628}\u{200C}\u{0647}\u{0627}",
        ] {
            assert!(check(&Asked::about_owner(seen), NOW).is_ok(), "{seen}");
            assert!(
                check(
                    &Asked {
                        description: Some(seen),
                        ..Asked::about_owner("They like sushi.")
                    },
                    NOW
                )
                .is_ok(),
                "{seen} described"
            );
            assert!(check_owners(seen, MemoryKind::Owner).is_ok(), "{seen}");
        }
    }

    /// Words that hold a note as the owner's file has it would be hidden there,
    /// or end the memory early: they're refused, and other notes aren't.
    #[test]
    fn words_holding_the_files_own_note_arent_kept() {
        for words in [
            "They like tea. <!-- m:user/kept-1 -->",
            "They like tea. <!-- m:user/kept-1 -->\n\nAnd cake.",
            "They like <!--m:tea--> and cake",
            "They like <!-- a --> tea <!--\n m: -->",
        ] {
            let said = |then: &str| {
                Err(Unfit::Said(format!(
                    "the words hold the note <!-- m:, which marks where a memory ends in the MEMORY file: {then}"
                )))
            };
            assert_eq!(
                check(&Asked::about_owner(words), NOW),
                said("ask again without it"),
                "{words}"
            );
            assert_eq!(
                check_owners(words, MemoryKind::Owner),
                said("take it out to save"),
                "{words}"
            );
        }
        // The run's trail says it as it is: it holds none of the words.
        let told = check_owners("<!-- m:", MemoryKind::Owner)
            .unwrap_err()
            .told();
        let refused = hatchling_core::MemoryResult::Unasked {
            reason: told.clone(),
        };
        assert_eq!(crate::memory_keep::said_of(&refused), Some(told));
        for words in [
            "Their pages start with <!-- a menu: -->",
            "They write m: for metres",
            "Comments look like <!-- this -->, m: isn't one",
        ] {
            assert!(check(&Asked::about_owner(words), NOW).is_ok(), "{words}");
            assert!(check_owners(words, MemoryKind::Owner).is_ok(), "{words}");
        }
    }

    /// A description is kept trimmed, as one line within its bound, and
    /// none is kept when it's empty (#1107).
    #[test]
    fn a_description_is_one_line_within_its_bound() {
        let with = |description: &str| {
            check(
                &Asked {
                    description: Some(description),
                    ..Asked::about_owner("They back up the NAS on Fridays.")
                },
                NOW,
            )
        };
        assert_eq!(
            with("  NAS backups  ").unwrap().description.as_deref(),
            Some("NAS backups")
        );
        assert_eq!(with("   ").unwrap().description, None);
        assert_eq!(
            check(&Asked::about_owner("x"), NOW).unwrap().description,
            None
        );
        let longest = "d".repeat(MAX_DESCRIPTION_BYTES);
        assert_eq!(
            with(&longest).unwrap().description.as_deref(),
            Some(longest.as_str())
        );
        let refused = Err(Unfit::Said(String::from(
            "description is one line of at most 160 bytes",
        )));
        for unfit in [
            format!("{longest}d"),
            String::from("NAS\nbackups"),
            String::from("NAS\u{2028}backups"),
            String::from("NAS\u{2029}backups"),
            String::from("NAS\tbackups"),
        ] {
            assert_eq!(with(&unfit), refused, "{unfit:?}");
        }
        // Words in any script are its words.
        assert!(with("النسخ الاحتياطي").is_ok());
        assert_eq!(
            with("Dentist next Thursday"),
            Err(Unfit::Dated(String::from("next thursday")))
        );
    }

    #[test]
    fn a_relative_date_is_refused_wherever_it_is_said() {
        for (text, phrase) in [
            ("Their dentist is next Thursday.", "next thursday"),
            ("Call them TOMORROW.", "tomorrow"),
            ("Today they moved.", "today"),
            ("The review is in two weeks.", "in two weeks"),
            ("It ships in 3 days.", "in 3 days"),
            ("They started 2 months ago.", "2 months ago"),
            ("Due a week from now.", "a week from now"),
            ("Free this weekend.", "this weekend"),
            ("Busy last month.", "last month"),
            ("Back the coming Monday.", "coming monday"),
        ] {
            let message = Unfit::Dated(String::from(phrase));
            assert_eq!(
                check(&Asked::about_owner(text), NOW),
                Err(message.clone()),
                "{text}"
            );
            // The agent is told the phrase; the log never says it (#834).
            assert_eq!(
                message.told(),
                format!(
                    "“{phrase}” means a different day next week: name the calendar date instead, as YYYY-MM-DD"
                )
            );
            assert_eq!(message.logged(), "it names a day relative to today");
            let guidance = Asked {
                kind: Some("guidance"),
                why: Some(text),
                how_to_apply: Some("Always."),
                ..Asked::about_owner("Remind them.")
            };
            assert_eq!(check(&guidance, NOW), Err(message.clone()), "why: {text}");
            let applied = Asked {
                why: Some("They asked."),
                how_to_apply: Some(text),
                ..guidance
            };
            assert_eq!(check(&applied, NOW), Err(message), "how: {text}");
        }
        for fine in [
            "Their dentist is on 2026-12-03.",
            "They write weekly notes.",
            "The next step is review.",
            "In Europe they use metric.",
            "They have two cats.",
            "A day off matters to them.",
            "The days are long in June.",
            "Several years of Rust.",
            "This is their monthly plan.",
            "They travel in summer months.",
            "Long years ago they lived in Rome.",
            "It takes two weeks from the start.",
            "They moved two houses ago.",
        ] {
            assert!(check(&Asked::about_owner(fine), NOW).is_ok(), "{fine}");
        }
    }

    #[test]
    fn a_day_to_check_again_is_a_real_day_after_today() {
        let on = |day: &'static str| Asked {
            check_by: Some(day),
            ..Asked::about_owner("x")
        };
        assert_eq!(
            check(&on("2026-11-27"), NOW).unwrap().check_by.as_deref(),
            Some("2026-11-27")
        );
        assert_eq!(check(&on(" "), NOW).unwrap().check_by, None);
        let refused = Err(said(
            "check_by is a calendar day after today, as YYYY-MM-DD",
        ));
        for bad in [
            "2026-11-26",
            "2026-11-25",
            "2026-02-30",
            "2026-13-01",
            "26-11-27",
            "2026/11/27",
            "2026-11-2x",
            "next week",
            "2026-11-270",
            "20261127",
            "2026-11-27T00:00:00Z",
            "+2026-11-27",
            "2026-1-27",
        ] {
            assert_eq!(check(&on(bad), NOW), refused, "{bad}");
        }
    }

    #[test]
    fn days_are_counted_from_the_epoch() {
        assert_eq!(calendar_day("1970-01-01"), Some(0));
        assert_eq!(calendar_day("1970-01-02"), Some(1));
        assert_eq!(calendar_day("2026-11-27"), Some(NOW / DAY_SECS + 1));
        assert_eq!(calendar_day("2024-02-29"), Some(19_782));
        assert_eq!(calendar_day("2023-02-29"), None);
    }
}
