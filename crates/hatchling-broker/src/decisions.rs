//! The owner's decisions, kept: each approval they gave or refused, as they
//! were shown it, so the app's history survives a restart.
//!
//! A line per decision in one file beside the schedule store
//! (`<scheduler dir>.owner/decisions`): when, the card's summary and fields, and
//! the decision. Only what the owner was shown, which the broker already
//! held; nothing an approval ran. Bounded as every [`crate::kept_log`] is:
//! past [`MAX_LINES`] it keeps the newest [`MAX_KEPT`].

use std::path::Path;

use hatchling_core::ui::{ConfirmationField, DecisionRecord, FieldSource};

pub use crate::kept_log::{MAX_KEPT, MAX_LINES};

/// Keeps `record` in the log at `path`. A decision that can't be kept is
/// logged; the decision itself stands.
pub fn record(path: &Path, record: &DecisionRecord) {
    if let Err(error) = crate::kept_log::append(path, record) {
        tracing::warn!(%error, "a decision wasn't kept in the history");
    }
}

/// The decisions kept at `path`, the newest first; none when there's no
/// file or it can't be read. A line that doesn't read is skipped.
#[must_use]
pub fn list(path: &Path) -> Vec<DecisionRecord> {
    crate::kept_log::list(path)
}

/// What's kept of a decision whose words went with the separate chat it was
/// asked in.
pub const ASKED_APART: &str = "Asked in a separate chat you deleted";

/// Lets go of what the decisions at `path` say of the side chat `chat`, which
/// is being deleted (WO-082).
///
/// That's of each asked while it was kept separate, and of all of them when it
/// `is_apart` now. That there was one, what was decided, and when, stay. What was asked while it shared stays whole, as it does for any
/// other chat.
///
/// # Errors
///
/// Returns the error if they can't be read or written: the words may still be
/// there.
pub fn forget_words(path: &Path, chat: &str, is_apart: bool) -> std::io::Result<()> {
    crate::kept_log::change(path, |record: &DecisionRecord| {
        let of_chat = record.chat_id.as_deref() == Some(chat);
        (of_chat && (is_apart || record.apart)).then(|| without_words(record))
    })
}

/// What's kept of `record` once the separate chat it's of is deleted.
pub(crate) fn without_words(record: &DecisionRecord) -> DecisionRecord {
    DecisionRecord {
        summary: String::from(ASKED_APART),
        fields: Vec::new(),
        ..record.clone()
    }
}

/// The field of a memory's card that has its words. In a card of several, each
/// one's fields are named by its place first.
pub(crate) const REMEMBERS: &str = "What it would remember";

/// What stands in place of a memory's words once the owner forgot it.
pub const FORGOTTEN_SINCE: &str = "Forgotten since";

/// Lets go of what the memory cards at `path` that are `reached` say of a
/// memory the owner forgot, as `says` tells it.
///
/// The memory's words go, and what the agent said of it beside them. So does
/// any other field of such a card that says it: what a correction replaces.
/// That there was a card, what was decided, and when, stay.
///
/// # Errors
///
/// Returns the error if they can't be read or written: the words may still be
/// there.
pub fn forget_memory(
    path: &Path,
    reached: impl Fn(&DecisionRecord) -> bool,
    says: impl Fn(&str) -> bool,
) -> std::io::Result<()> {
    crate::kept_log::change(path, |record: &DecisionRecord| {
        let fields = reached(record).then(|| without_memory(&record.fields, &says))??;
        Some(DecisionRecord {
            fields,
            ..record.clone()
        })
    })
}

/// `fields` without what they say of a memory `says` tells of: none when none
/// of them does, or they aren't a memory card's.
fn without_memory(
    fields: &[ConfirmationField],
    says: impl Fn(&str) -> bool,
) -> Option<Vec<ConfirmationField>> {
    // How the labels of each memory's fields begin, and whether it's that one.
    let memories: Vec<(&str, bool)> = fields
        .iter()
        .filter_map(|field| Some((field.label.strip_suffix(REMEMBERS)?, says(&field.value))))
        .collect();
    let mut any = false;
    let fields = fields.iter().map(|field| {
        let of = memories
            .iter()
            .find(|(begins, _)| field.label.starts_with(begins));
        let of_it = of.is_some_and(|(_, is_it)| *is_it) && field.source == FieldSource::Agent;
        if of.is_none() || !(of_it || says(&field.value)) {
            return field.clone();
        }
        any = true;
        ConfirmationField {
            value: String::from(FORGOTTEN_SINCE),
            source: FieldSource::Broker,
            ..field.clone()
        }
    });
    let fields = fields.collect();
    any.then_some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatchling_core::ui::Decision;

    fn decided(id: usize, decision: Decision) -> DecisionRecord {
        DecisionRecord {
            confirmation_id: format!("req-{id}"),
            chat_id: None,
            summary: String::from("Remember this about you?"),
            fields: vec![ConfirmationField {
                label: String::from("What it would remember"),
                value: format!("fact {id}"),
                source: FieldSource::Agent,
                code: false,
            }],
            decision,
            decided_at: String::from("2026-11-03T12:00:00Z"),
            apart: false,
        }
    }

    /// A separate chat's words go with it (WO-082), and those asked while a
    /// chat was separate though it shares now. Nobody else's do, and that
    /// something was decided, and when, stays.
    #[test]
    fn the_words_asked_in_a_separate_chat_go_with_it() {
        let dir = scratch("apart");
        let path = dir.join("schedules.decisions");
        forget_words(&path, "chat-1", true).unwrap();
        let asked = |id, chat: Option<&str>, apart| DecisionRecord {
            chat_id: chat.map(str::to_owned),
            apart,
            ..decided(id, Decision::Deny)
        };
        let of = |chat| [asked(1, chat, false), asked(2, chat, true)];
        let all = [of(None), of(Some("chat-1")), of(Some("chat-2"))].concat();
        for one in &all {
            record(&path, one);
        }
        let words = || -> Vec<bool> {
            let listed = list(&path).into_iter().rev();
            listed.map(|one| one.summary != ASKED_APART).collect()
        };
        assert_eq!(words(), [true; 6]);
        forget_words(&path, "chat-1", false).unwrap();
        assert_eq!(words(), [true, true, true, false, true, true]);
        forget_words(&path, "chat-1", true).unwrap();
        assert_eq!(words(), [true, true, false, false, true, true]);
        let gone = list(&path).into_iter().nth(2).unwrap();
        let kept = DecisionRecord {
            summary: String::from(ASKED_APART),
            fields: Vec::new(),
            ..asked(2, Some("chat-1"), true)
        };
        assert_eq!(gone, kept);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-decisions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decisions_are_kept_and_listed_newest_first() {
        let dir = scratch("kept");
        let path = dir.join("schedules.decisions");
        assert!(list(&path).is_empty(), "no file: none");
        record(&path, &decided(1, Decision::Approve));
        record(&path, &decided(2, Decision::Deny));
        assert_eq!(
            list(&path),
            [decided(2, Decision::Deny), decided(1, Decision::Approve)]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_history_is_bounded_to_the_newest() {
        let dir = scratch("bounded");
        let path = dir.join("schedules.decisions");
        for id in 0..=MAX_LINES {
            record(&path, &decided(id, Decision::Approve));
        }
        let listed = list(&path);
        assert_eq!(listed.len(), MAX_KEPT);
        assert_eq!(
            listed.first().map(|kept| kept.confirmation_id.as_str()),
            Some(format!("req-{MAX_LINES}").as_str())
        );
        assert!(
            !path.with_extension("decisions.next").exists(),
            "nothing left over"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_decision_that_cant_be_kept_still_stands() {
        let dir = scratch("broken");
        std::fs::write(dir.join("missing"), "").unwrap();
        let path = dir.join("missing").join("schedules.decisions");
        record(&path, &decided(1, Decision::Approve));
        assert!(list(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What stands on a card in a forgotten memory's place is the broker's to
    /// say, so it isn't shown as the agent's words. The rest of the card stays
    /// whose it was.
    #[test]
    fn what_stands_in_a_forgotten_ones_place_is_the_brokers() {
        let field = |label: String, value: &str| ConfirmationField {
            label,
            value: String::from(value),
            source: FieldSource::Agent,
            code: false,
        };
        let fields = [
            field(format!("First {REMEMBERS}"), "Parks at the station."),
            field(format!("Second {REMEMBERS}"), "Rides a bike."),
        ];
        let left = without_memory(&fields, |text| text.contains("station")).unwrap();
        let left: Vec<_> = left
            .iter()
            .map(|field| (field.value.as_str(), field.source))
            .collect();
        assert_eq!(
            left,
            [
                (FORGOTTEN_SINCE, FieldSource::Broker),
                ("Rides a bike.", FieldSource::Agent),
            ]
        );
    }
}
