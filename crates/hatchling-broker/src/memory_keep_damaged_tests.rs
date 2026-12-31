//! One memory that can't be read takes none of the others with it, and is never
//! taken for one that isn't there (#1571).

use hatchling_core::MemoryResult;
use hatchling_core::ui::{KeptOp, KeptResult};
use hatchling_memory::{KeptRecord, MemoryItem, MemoryScope};
use hatchling_vault::fault::{Step, fail_from, fail_no_more};

use super::{
    MAX_AUTOMATIC_PER_DAY, ProposedIn, RECALL_TAG, SUPERSEDED_TAG, handle_kept_op, keeps_left,
    let_go_of_retired, open, propose_in,
};
use crate::Config;
use crate::config::{MemoryAction, MemoryGrant};
use crate::memory_proposal::Asked;

/// 2027-01-15T08:00:00Z.
const NOW: u64 = 1_800_000_000;

fn broker(name: &str) -> (Config, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-damaged-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    config.memory.grants = vec![MemoryGrant {
        scope: String::from("user"),
        action: MemoryAction::Propose,
    }];
    (config, dir)
}

/// Keeps `words` as the memory `id`, tagged `tag`, in place of `older`.
fn kept(config: &Config, (id, words): (&str, &str), tag: &str, older: Option<&str>, at: u64) {
    let (principal, store) = open(config).unwrap();
    let record = KeptRecord {
        supersedes: older.map(|older| older.parse().unwrap()),
        ..KeptRecord::automatic(None, Some(String::from("local")), at)
    };
    let (id, tags) = (id.parse().unwrap(), [tag.parse().unwrap()]);
    let user = MemoryScope::User;
    store
        .keep(&principal, &user, &id, words, &tags, record)
        .unwrap();
}

fn damage(config: &Config, id: &str) {
    crate::memory_sealed::damage(config.memory.place(), &id.parse().unwrap()).unwrap();
}

/// Whether the store has `id`, readable or not.
fn is_there(config: &Config, id: &str) -> bool {
    !super::is_gone(config, id)
}

/// The ids of a page of the list, and how many it says can't be read.
fn page(config: &Config, after: Option<&str>) -> Option<(Vec<String>, u32)> {
    let list = KeptOp::List {
        after: after.map(String::from),
        chat_id: None,
    };
    if let KeptResult::Listed { kept, unread, .. } = handle_kept_op(config, &list) {
        Some((kept.into_iter().map(|kept| kept.id).collect(), unread))
    } else {
        None
    }
}

/// The Memory page lists the others, and its first page says how many can't be
/// read, with none left too: never that nothing is kept. The log names the one,
/// and says no memory's words.
#[test]
fn the_list_gives_the_others_and_says_how_many_cant_be_read() {
    let (config, dir) = broker("list");
    kept(&config, ("cat", "Their cat is Pip."), RECALL_TAG, None, 10);
    kept(
        &config,
        ("bath", "They live in Bath."),
        RECALL_TAG,
        None,
        20,
    );
    let both = vec![String::from("user/bath"), String::from("user/cat")];
    assert_eq!(page(&config, None), Some((both, 0)));
    damage(&config, "cat");
    let left = vec![String::from("user/bath")];
    let logged = crate::test_log::captured(|| {
        assert_eq!(page(&config, None), Some((left.clone(), 1)));
    });
    assert!(logged.contains("can't be read") && logged.contains("cat"));
    assert!(!logged.contains("Pip") && !logged.contains("Bath."));
    assert_eq!(page(&config, Some("30/user/z")), Some((left, 0)));
    damage(&config, "bath");
    assert_eq!(page(&config, None), Some((Vec::new(), 2)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// One that can't be read may have been kept without asking today, so it counts
/// as one of the day's, once, and no more: others are still kept.
#[test]
fn one_that_cant_be_read_counts_as_one_of_the_days() {
    let (config, dir) = broker("day");
    let now = crate::memory_forget::now_secs();
    let mut cards = 0;
    let mut asks = |words: &str| {
        cards += 1;
        let asked = Asked::about_owner(words);
        let task = format!("task-{cards}");
        propose_in(&config, None, &task, &asked, ProposedIn::default(), true)
    };
    // Kept long ago, or by the owner's yes: which it was can't be told now.
    kept(&config, ("cat", "Their cat is Pip."), RECALL_TAG, None, 10);
    assert_eq!(keeps_left(&config, now), MAX_AUTOMATIC_PER_DAY);
    damage(&config, "cat");
    assert_eq!(keeps_left(&config, now), MAX_AUTOMATIC_PER_DAY - 1);
    let answer = asks("They live in Bath.");
    assert!(matches!(answer, MemoryResult::Kept { .. }), "{answer:?}");
    assert_eq!(keeps_left(&config, now), MAX_AUTOMATIC_PER_DAY - 2);
    for at in 2..MAX_AUTOMATIC_PER_DAY {
        let (id, tag) = (format!("before-{at}"), SUPERSEDED_TAG);
        kept(&config, (&id, "Said before."), tag, None, now - 60);
    }
    assert_eq!(keeps_left(&config, now), 0);
    assert_eq!(asks("They like tea."), MemoryResult::Proposed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store that can't be read has the day's all kept: nothing more is unasked.
#[test]
fn a_store_that_cant_be_read_keeps_nothing_unasked() {
    let (config, dir) = broker("day-shut");
    kept(&config, ("cat", "Their cat is Pip."), RECALL_TAG, None, 10);
    let (principal, store) = open(&config).unwrap();
    let counted = || super::kept_automatically_since(&store, &principal, 0, NOW);
    assert_eq!(counted(), 1);
    fail_from(Step::Read, 0, 1);
    let failing = counted();
    assert!(fail_no_more(), "nothing failed");
    assert_eq!(failing, MAX_AUTOMATIC_PER_DAY);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Beside one that can't be read, forgetting a memory for good still takes what
/// it had replaced with it, back to the first.
#[test]
fn a_forget_for_good_takes_its_history_beside_a_damaged_one() {
    let (config, dir) = broker("history");
    kept(&config, ("cat", "Their cat is Pip."), RECALL_TAG, None, 10);
    let leeds = ("leeds", "They live in Leeds.");
    kept(&config, leeds, SUPERSEDED_TAG, None, 10);
    let york = ("york", "They live in York.");
    kept(&config, york, SUPERSEDED_TAG, Some("leeds"), 20);
    let bath = ("bath", "They live in Bath.");
    kept(&config, bath, RECALL_TAG, Some("york"), 30);
    // Another's history, which nothing here forgets.
    kept(&config, ("tea", "They like tea."), SUPERSEDED_TAG, None, 10);
    let coffee = ("coffee", "They like coffee.");
    kept(&config, coffee, RECALL_TAG, Some("tea"), 20);
    damage(&config, "cat");
    let id = String::from("user/bath");
    let forgot = handle_kept_op(&config, &KeptOp::Forget { id });
    assert_eq!(forgot, KeptResult::FORGOTTEN);
    let left = ["bath", "york", "leeds", "cat", "coffee", "tea"];
    let left = left.map(|id| is_there(&config, id));
    assert_eq!(left, [false, false, false, true, true, true]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two corrections of one memory both name it. The owner forgets one for good
/// while the other can't be read: the words both replaced go, as asked, and the
/// damaged one stays (#1571).
#[test]
fn words_forgotten_for_good_go_though_a_damaged_one_names_them_too() {
    let (config, dir) = broker("both-name");
    let leeds = ("leeds", "They live in Leeds.");
    kept(&config, leeds, SUPERSEDED_TAG, None, 10);
    let york = ("york", "They live in York.");
    kept(&config, york, RECALL_TAG, Some("leeds"), 20);
    let bath = ("bath", "They live in Bath.");
    kept(&config, bath, RECALL_TAG, Some("leeds"), 30);
    damage(&config, "bath");
    let id = String::from("user/york");
    let forgot = handle_kept_op(&config, &KeptOp::Forget { id });
    assert_eq!(forgot, KeptResult::FORGOTTEN);
    let left = ["york", "leeds", "bath"].map(|id| is_there(&config, id));
    assert_eq!(left, [false, false, true]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// One that may still be restored names what it replaced: that stays beside a
/// damaged one, though another that named it too is forgotten for good (#1571).
#[test]
fn what_a_restorable_one_names_stays_beside_a_damaged_one() {
    let (config, dir) = broker("restorable-names");
    kept(&config, ("cat", "Their cat is Pip."), RECALL_TAG, None, 10);
    let leeds = ("leeds", "They live in Leeds.");
    kept(&config, leeds, SUPERSEDED_TAG, None, 10);
    let york = ("york", "They live in York.");
    kept(&config, york, RECALL_TAG, Some("leeds"), 20);
    let bath = ("bath", "They live in Bath.");
    kept(&config, bath, RECALL_TAG, Some("leeds"), 30);
    let (principal, store) = open(&config).unwrap();
    let user = MemoryScope::User;
    let id = "bath".parse().unwrap();
    let bath = store.recall(&principal, &user, &id, NOW).unwrap().unwrap();
    let place = config.memory.place();
    let now = crate::memory_forget::now_secs();
    assert!(crate::memory_sealed::note_forgotten(place, &bath, now).unwrap());
    assert!(store.remove(&principal, &user, &id).unwrap());
    damage(&config, "cat");
    let id = String::from("user/york");
    let forgot = handle_kept_op(&config, &KeptOp::Forget { id });
    assert_eq!(forgot, KeptResult::FORGOTTEN);
    let left = ["york", "leeds", "cat"].map(|id| is_there(&config, id));
    assert_eq!(left, [false, true, true]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What nothing readable names stays while one that can't be read may name it,
/// and goes once all can be: whether that one is kept, is itself retired or is
/// in the history of another.
#[test]
fn a_retired_one_stays_while_a_damaged_one_may_name_it() {
    for (name, tag, by) in [
        ("orphan-kept", RECALL_TAG, None),
        ("orphan-retired", SUPERSEDED_TAG, None),
        ("orphan-behind", SUPERSEDED_TAG, Some("bath")),
    ] {
        let (config, dir) = broker(name);
        let leeds = ("leeds", "They live in Leeds.");
        kept(&config, leeds, SUPERSEDED_TAG, None, 10);
        let york = ("york", "They live in York.");
        kept(&config, york, tag, Some("leeds"), 20);
        if let Some(by) = by {
            let words = "They live in Bath.";
            kept(&config, (by, words), RECALL_TAG, Some("york"), 30);
        }
        damage(&config, "york");
        let (principal, store) = open(&config).unwrap();
        let held = (&store, &principal);
        let let_go = || let_go_of_retired(config.memory.place(), held, &[], NOW).unwrap();
        assert_eq!(let_go(), Vec::<MemoryItem>::new(), "{name}");
        assert!(is_there(&config, "leeds"), "{name}");
        let york = "york".parse().unwrap();
        assert!(store.remove(&principal, &MemoryScope::User, &york).unwrap());
        let ids: Vec<String> = let_go().iter().map(|item| item.id.to_string()).collect();
        assert_eq!(ids, ["leeds"], "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Beside a damaged older version, a memory isn't forgotten for good, and
/// nothing goes: what that one says can't be refused, nor found in what the
/// owner wrote.
#[test]
fn one_whose_own_history_is_damaged_stays_whole() {
    let (config, dir) = broker("own-history");
    let leeds = ("leeds", "They live in Leeds.");
    kept(&config, leeds, SUPERSEDED_TAG, None, 10);
    let york = ("york", "They live in York.");
    kept(&config, york, SUPERSEDED_TAG, Some("leeds"), 20);
    let bath = ("bath", "They live in Bath.");
    kept(&config, bath, RECALL_TAG, Some("york"), 30);
    damage(&config, "york");
    let id = String::from("user/bath");
    assert!(super::words_of(&config, &id).is_none());
    let forgot = handle_kept_op(&config, &KeptOp::Forget { id });
    assert_eq!(forgot, KeptResult::Failed);
    for id in ["bath", "york", "leeds"] {
        assert!(is_there(&config, id), "{id}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
