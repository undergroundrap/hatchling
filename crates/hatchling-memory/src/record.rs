//! Where a kept item came from (WO-048): its record, written by the broker
//! alone.
//!
//! The broker writes one when the owner approves keeping an item, or when
//! it keeps one automatically (WO-057), from a conversation that read
//! nothing from outside.
//!
//! Nothing the agent or a cell says sets or changes a record:
//! - [`MemoryStore::write`](crate::MemoryStore::write), the cell's path,
//!   writes none, and replacing a kept item through it drops its record;
//! - [`MemoryStore::keep`](crate::MemoryStore::keep), the broker's path
//!   after the owner's approval or its own rule, is the only way one is
//!   written.
//!
//! An item kept before records were (Hatchling 0.10 and earlier) has none,
//! and says its provenance isn't recorded rather than guessing.
//!
//! The record holds every field the work order's later steps fill (kind,
//! why and how to apply, a date to check again, an absence, what it
//! supersedes), so those steps add behavior without changing the format.

use serde::{Deserialize, Serialize};

use crate::MemoryId;

/// Whose words an item keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Words {
    /// The agent proposed them, and the owner approved them as shown.
    Agent,
    /// The owner wrote them, in their memory file (WO-059).
    Owner,
}

/// Who decided an item is kept (WO-057).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptBy {
    /// The owner, approving its words: what every record before WO-057
    /// says.
    #[default]
    Owner,
    /// The broker, by its rule: the owner chose automatic memory, and the
    /// conversation it came from read nothing from outside.
    Automatic,
}

impl KeptBy {
    /// Whether it's [`KeptBy::Owner`]: what a record leaves unsaid.
    #[must_use]
    pub const fn is_owner(&self) -> bool {
        matches!(self, Self::Owner)
    }
}

/// What kind of thing an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// About the owner.
    Owner,
    /// The owner's guidance on how the agent should work.
    Guidance,
    /// A fact about ongoing work.
    Work,
    /// Where something lives.
    Pointer,
}

/// Where a kept item came from, and when it was true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptRecord {
    /// Whose words they are.
    pub words: Words,
    /// Who decided it's kept: the owner, unless it says (WO-057).
    #[serde(default, skip_serializing_if = "KeptBy::is_owner")]
    pub kept_by: KeptBy,
    /// The approval it was kept by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    /// The run that proposed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The chat that run answered, when it was a chat's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// When it was kept, Unix seconds.
    pub kept_at_secs: u64,
    /// When the owner last confirmed it, Unix seconds: when it was kept,
    /// until they confirm it again.
    pub confirmed_at_secs: u64,
    /// What kind of thing it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MemoryKind>,
    /// Why, as the owner gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// When it matters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how_to_apply: Option<String>,
    /// What it's about, in one line, as the agent described it for recall
    /// (#1107): a run's index shows it in place of the first words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The day after which it's put to the owner to confirm, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_by: Option<String>,
    /// Whether it records a settled negative: something known not to be so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absence: bool,
    /// The item it corrects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<MemoryId>,
    /// The items the memory loop retired into this one as its duplicates
    /// (WO-058), and those it corrects beside `supersedes` (#1569), in the
    /// order they were retired.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merged: Vec<MemoryId>,
    /// Why the memory loop asked the owner whether it's still so (WO-058,
    /// #857), as its model gave it, set with the `check_by` it put to them
    /// and cleared when they answer. The owner's to read: a run is never
    /// given it ([`Self::shareable`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_asked: Option<String>,
    /// When the owner said it, Unix seconds, of a lasting wish kept in their
    /// own words by the memory loop (WO-081): of nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said_at_secs: Option<u64>,
    /// Whether the owner hasn't been told yet that it's kept: written with it,
    /// so no stop in between leaves it untold. A run is never given it
    /// ([`Self::shareable`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untold: bool,
    /// The memory the loop said such a wish is in place of (WO-081): what the
    /// owner is told of beside it, when it stayed kept. A run is never given
    /// it ([`Self::shareable`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<MemoryId>,
    /// The memory a run kept of such a wish as the owner said it, in its own
    /// words (#1511): what they're told of beside it instead, when the loop
    /// named none. A run is never given it ([`Self::shareable`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reworded: Option<MemoryId>,
    /// Whether what the owner said, that it was kept without asking because of,
    /// was said in a call: a speech program heard it, so the words may be
    /// wrong, or somebody else's in the room. Theirs to see: a run is never
    /// given it ([`Self::shareable`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_call: bool,
}

impl KeptRecord {
    /// A record of the owner's own words, written in their memory file
    /// (WO-059) at `now_secs`: theirs, kept by them, from no run.
    #[must_use]
    pub fn owner_words(now_secs: u64) -> Self {
        Self {
            words: Words::Owner,
            ..Self::agent_words(None, None, None, now_secs)
        }
    }

    /// A record of the agent's words, approved in `approval`, proposed by
    /// `run` in `chat`, kept at `now_secs`.
    #[must_use]
    pub const fn agent_words(
        approval: Option<String>,
        run: Option<String>,
        chat: Option<String>,
        now_secs: u64,
    ) -> Self {
        Self {
            words: Words::Agent,
            kept_by: KeptBy::Owner,
            approval,
            run,
            chat,
            kept_at_secs: now_secs,
            confirmed_at_secs: now_secs,
            kind: None,
            why: None,
            how_to_apply: None,
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
            merged: Vec::new(),
            loop_asked: None,
            said_at_secs: None,
            untold: false,
            beside: None,
            reworded: None,
            in_call: false,
        }
    }

    /// A record of the agent's words kept automatically (WO-057), proposed
    /// by `run` in `chat`, at `now_secs`: no approval, since none was asked.
    #[must_use]
    pub const fn automatic(run: Option<String>, chat: Option<String>, now_secs: u64) -> Self {
        let mut record = Self::agent_words(None, run, chat, now_secs);
        record.kept_by = KeptBy::Automatic;
        record
    }

    /// A record of a lasting wish the memory loop found in run `run`, in the
    /// owner's own words said at `said_at_secs` (WO-081), kept automatically
    /// at `now_secs`: they haven't been told of it yet.
    #[must_use]
    pub const fn wish(run: Option<String>, said_at_secs: u64, now_secs: u64) -> Self {
        let mut record = Self::automatic(run, None, now_secs);
        record.said_at_secs = Some(said_at_secs);
        record.untold = true;
        record
    }

    /// The record as a run is given it: without the ids of the run, chat
    /// and approval it came from, which only the owner's list shows, and
    /// without the memory loop's reason for asking about it, its model's
    /// words, which are the owner's to read (#857).
    #[must_use]
    pub fn shareable(&self) -> Self {
        Self {
            approval: None,
            run: None,
            chat: None,
            loop_asked: None,
            untold: false,
            beside: None,
            reworded: None,
            in_call: false,
            ..self.clone()
        }
    }
}

/// The calendar day, `YYYY-MM-DD` in UTC, of `secs` past the Unix epoch.
#[must_use]
pub fn utc_day(secs: u64) -> String {
    // Howard Hinnant's days-to-civil algorithm, for days since 1970-01-01.
    let days = secs / 86_400;
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_calendar_days() {
        for (secs, day) in [
            (0, "1970-01-01"),
            (86_399, "1970-01-01"),
            (86_400, "1970-01-02"),
            (951_782_400, "2000-02-29"),
            (951_868_800, "2000-03-01"),
            (1_709_164_800, "2024-02-29"),
            (1_735_603_200, "2024-12-31"),
            (1_735_689_600, "2025-01-01"),
            (1_796_256_000, "2026-12-03"),
            (1_795_651_200, "2026-11-26"),
            (4_107_542_400, "2100-03-01"),
        ] {
            assert_eq!(utc_day(secs), day, "{secs}");
        }
    }

    #[test]
    fn a_record_reads_back_and_omits_what_it_lacks() {
        let record = KeptRecord::agent_words(
            Some(String::from("confirm-1")),
            Some(String::from("run-1")),
            Some(String::from("local")),
            100,
        );
        let json = serde_json::to_string(&record).unwrap();
        assert_eq!(
            json,
            r#"{"words":"agent","approval":"confirm-1","run":"run-1","chat":"local","kept_at_secs":100,"confirmed_at_secs":100}"#
        );
        assert_eq!(serde_json::from_str::<KeptRecord>(&json).unwrap(), record);
        let full = KeptRecord {
            kind: Some(MemoryKind::Guidance),
            why: Some(String::from("w")),
            how_to_apply: Some(String::from("h")),
            check_by: Some(String::from("2027-01-01")),
            absence: true,
            supersedes: Some("kept-1".parse().unwrap()),
            merged: vec!["kept-2".parse().unwrap(), "kept-3".parse().unwrap()],
            ..record
        };
        let json = serde_json::to_string(&full).unwrap();
        assert!(json.contains(r#""kind":"guidance""#) && json.contains(r#""absence":true"#));
        assert!(json.contains(r#""merged":["kept-2","kept-3"]"#), "{json}");
        assert_eq!(serde_json::from_str::<KeptRecord>(&json).unwrap(), full);
    }

    #[test]
    fn a_record_says_it_was_kept_automatically_and_older_ones_read_as_the_owners() {
        let record = KeptRecord::automatic(Some(String::from("run-1")), None, 100);
        let json = serde_json::to_string(&record).unwrap();
        assert_eq!(
            json,
            r#"{"words":"agent","kept_by":"automatic","run":"run-1","kept_at_secs":100,"confirmed_at_secs":100}"#
        );
        assert_eq!(serde_json::from_str::<KeptRecord>(&json).unwrap(), record);
        // A record from before WO-057 says nothing, and was the owner's.
        let older: KeptRecord =
            serde_json::from_str(r#"{"words":"agent","kept_at_secs":1,"confirmed_at_secs":1}"#)
                .unwrap();
        assert_eq!(older.kept_by, KeptBy::Owner);
        assert_eq!(record.shareable().kept_by, KeptBy::Automatic);
    }

    /// That it was said in a call is written only when it was, reads back, and
    /// is given to no run. A record from before says nothing of it.
    #[test]
    fn that_it_was_said_in_a_call_is_the_owners_to_see() {
        let mut record = KeptRecord::automatic(None, None, 42);
        let before = serde_json::to_string(&record).unwrap();
        assert!(!before.contains("in_call"));
        record.in_call = true;
        let written = serde_json::to_string(&record).unwrap();
        assert_eq!(
            serde_json::from_str::<KeptRecord>(&written).unwrap(),
            record
        );
        assert!(!serde_json::from_str::<KeptRecord>(&before).unwrap().in_call);
        assert!(!record.shareable().in_call);
    }

    /// WO-059: the owner's own words are theirs, kept by them, from no run.
    #[test]
    fn the_owners_own_words_are_recorded_as_theirs() {
        let record = KeptRecord::owner_words(42);
        assert_eq!(record.words, Words::Owner);
        assert_eq!(record.kept_by, KeptBy::Owner);
        assert_eq!(
            (record.approval, record.run, record.chat),
            (None, None, None)
        );
        assert_eq!((record.kept_at_secs, record.confirmed_at_secs), (42, 42));
        let json = serde_json::to_string(&KeptRecord::owner_words(1)).unwrap();
        assert!(json.contains(r#""words":"owner""#), "{json}");
    }

    /// #857: the memory loop's reason for asking is kept with the record,
    /// and never given to a run.
    #[test]
    fn a_run_is_not_given_the_loops_reason_for_asking() {
        let record = KeptRecord {
            check_by: Some(String::from("2026-11-28")),
            loop_asked: Some(String::from("They may move next spring.")),
            ..KeptRecord::automatic(Some(String::from("run-1")), None, 100)
        };
        let json = serde_json::to_string(&record).unwrap();
        assert!(
            json.contains(r#""loop_asked":"They may move next spring.""#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<KeptRecord>(&json).unwrap(), record);
        let shared = record.shareable();
        assert_eq!(shared.loop_asked, None);
        assert_eq!(shared.check_by.as_deref(), Some("2026-11-28"));
    }

    #[test]
    fn a_run_isnt_given_what_the_owner_is_still_to_be_told() {
        let record = KeptRecord {
            beside: Some("kept-2".parse().unwrap()),
            reworded: Some("kept-3".parse().unwrap()),
            ..KeptRecord::wish(Some(String::from("run-1")), 50, 100)
        };
        assert!(record.untold);
        let shared = record.shareable();
        assert!(!shared.untold);
        assert_eq!((shared.beside, shared.reworded), (None, None));
        assert_eq!(shared.said_at_secs, Some(50));
    }

    #[test]
    fn a_run_is_given_no_ids_of_where_it_came_from() {
        let record = KeptRecord {
            why: Some(String::from("w")),
            ..KeptRecord::agent_words(
                Some(String::from("confirm-1")),
                Some(String::from("run-1")),
                Some(String::from("local")),
                100,
            )
        };
        let shared = record.shareable();
        assert_eq!(
            (shared.approval, shared.run, shared.chat),
            (None, None, None)
        );
        assert_eq!(shared.why.as_deref(), Some("w"));
        assert_eq!(shared.kept_at_secs, 100);
    }
}
