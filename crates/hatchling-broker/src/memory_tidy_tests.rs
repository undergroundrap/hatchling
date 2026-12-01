use std::time::{SystemTime, UNIX_EPOCH};

use hatchling_core::ui::{
    KeptOp, KeptResult, ReviewItem, ReviewOp, ReviewResult, ReviewState, TidyChoice, TidyWhy,
};
use hatchling_memory::KeptRecord;
use hatchling_vault::MasterKey;

use super::*;
use crate::memory_keep::Keeping;
use crate::memory_proposal::Asked;
use crate::memory_usage::IDLE_SECS;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Days in seconds.
const DAY: u64 = 24 * 60 * 60;

fn broker(name: &str) -> (Config, std::path::PathBuf, MasterKey) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-tidy-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    (config, dir, MasterKey::generate().unwrap())
}

/// Keeps `words` as the owner's: its listed id.
fn kept_as(config: &Config, words: &str, record: KeptRecord) -> String {
    let proposal = crate::memory_proposal::check(&Asked::about_owner(words), now()).unwrap();
    match crate::memory_keep::keep_as(config, &proposal, record, i64::try_from(now()).unwrap())
        .unwrap()
    {
        Keeping::Kept { id } => format!("user/{id}"),
        Keeping::Already | Keeping::Replaced { .. } => String::new(),
    }
}

/// Keeps `words` as the owner's, to be checked again on a day long past.
fn kept_due(config: &Config, words: &str) -> String {
    let proposal = crate::memory_proposal::Checked {
        check_by: Some(String::from("2000-01-01")),
        ..crate::memory_proposal::Checked::owner(words)
    };
    let record = KeptRecord::automatic(None, Some(String::from("local")), now());
    match crate::memory_keep::keep_as(config, &proposal, record, i64::try_from(now()).unwrap())
        .unwrap()
    {
        Keeping::Kept { id } => format!("user/{id}"),
        Keeping::Already | Keeping::Replaced { .. } => String::new(),
    }
}

fn kept(config: &Config, words: &str) -> String {
    kept_as(
        config,
        words,
        KeptRecord::automatic(None, Some(String::from("local")), now()),
    )
}

fn waiting(config: &Config, key: &MasterKey) -> Vec<ReviewItem> {
    crate::review_queue::list(&config.scheduler.owners(), key)
        .unwrap()
        .into_iter()
        .filter(|item| item.state == ReviewState::Waiting)
        .collect()
}

/// A card at `at`, as the loop would propose it past the threshold.
fn card_at(config: &Config, key: &MasterKey, duplicates: &[String], at: u64) -> Option<String> {
    let recalled = crate::memory_keep::recalled(config, at).unwrap();
    card(config, key, &recalled, (40, 10), duplicates, at).unwrap()
}

/// A card is proposed only once the memory holds more than three times what
/// a run is shown.
#[test]
fn a_card_waits_for_the_memory_to_outgrow_what_a_run_is_shown() {
    assert!(!outgrown(30, 10));
    assert!(outgrown(31, 10));
    assert!(outgrown(1, 0));
    assert!(!outgrown(0, 0));
    assert_eq!((OUTGROWN, MAX_CANDIDATES), (3, 20));
    let (config, dir, key) = broker("small");
    kept(&config, "They live in York.");
    assert_eq!(
        propose(&config, &key, &[], now() + 200 * DAY),
        None,
        "a small memory is shown whole"
    );
    assert!(waiting(&config, &key).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The card lists duplicates first, then what's past its check day, then
/// the longest unused; never what's recent, or what the owner kept; each
/// with its words, cut, and why. One card waits at a time.
#[test]
fn the_card_lists_what_may_not_be_needed_and_waits_alone() {
    let (config, dir, key) = broker("card");
    let york = kept(&config, "They live in York.");
    let dup = kept(&config, "They have a cat named Pepper.");
    let long = kept(&config, &"They like trains. ".repeat(30));
    let at = now() + IDLE_SECS + 10 * DAY;
    let id = card_at(&config, &key, std::slice::from_ref(&dup), at).unwrap();
    let card = waiting(&config, &key);
    assert_eq!(card.len(), 1);
    let item = card.first().unwrap();
    assert_eq!(
        (item.item_id.as_str(), item.kind),
        (id.as_str(), ReviewKind::Tidy)
    );
    assert_eq!(item.change, "Forget 3 memories you may not need");
    assert!(item.why.contains("holds 40, and a run is shown 10"));
    assert_eq!(
        item.candidates
            .first()
            .map(|c| (c.memory.clone(), c.why.clone())),
        Some((dup, TidyWhy::Duplicate))
    );
    assert!(
        item.candidates
            .iter()
            .skip(1)
            .all(|c| matches!(c.why, TidyWhy::Unused { last_used: None }))
    );
    let cut = item.candidates.iter().find(|c| c.memory == long).unwrap();
    assert!(cut.words.ends_with('…') && cut.words.len() <= MAX_WORDS_BYTES + '…'.len_utf8());
    assert!(item.candidates.iter().any(|c| c.memory == york));
    // One waits: no second card while it does.
    assert_eq!(propose(&config, &key, &[], at), None);
    assert_eq!(waiting(&config, &key).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What's past its check day comes before what's unused; what was given to
/// a run lately isn't proposed; nothing to propose, no card.
#[test]
fn what_is_due_comes_first_and_what_is_used_is_left() {
    let (config, dir, key) = broker("due");
    let due = kept_due(&config, "Their passport expires soon.");
    let used = kept(&config, "They take the bus.");
    let at = now() + IDLE_SECS + 10 * DAY;
    let bare = used.trim_start_matches("user/").to_owned();
    crate::memory_sealed::note_recalled(&config.memory.root, &BTreeSet::from([bare]), at - DAY)
        .unwrap();
    card_at(&config, &key, &[], at).unwrap();
    let item = waiting(&config, &key).into_iter().next().unwrap();
    assert_eq!(
        item.candidates
            .iter()
            .map(|c| (c.memory.clone(), c.why.clone()))
            .collect::<Vec<_>>(),
        [(
            due,
            TidyWhy::Due {
                check_by: String::from("2000-01-01")
            }
        )],
        "the used one is left"
    );
    let (fresh, fresh_dir, fresh_key) = broker("fresh");
    kept(&fresh, "They live in York.");
    assert_eq!(
        card_at(&fresh, &fresh_key, &[], now()),
        None,
        "nothing old, no card"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&fresh_dir);
}

/// The owner forgets some and keeps the rest: only what they chose is
/// forgotten, as the Memory page's Forget does; what changed since the
/// card isn't; what they kept is never proposed again.
#[test]
fn only_what_the_owner_chose_is_forgotten() {
    let (config, dir, key) = broker("decide");
    let york = kept(&config, "They live in York.");
    let cat = kept(&config, "They have a cat named Pepper.");
    let bus = kept(&config, "They take the bus.");
    let at = now() + IDLE_SECS + 10 * DAY;
    let id = card_at(&config, &key, &[], at).unwrap();
    let item = waiting(&config, &key).into_iter().next().unwrap();
    let place = |memory: &str| {
        u32::try_from(
            item.candidates
                .iter()
                .position(|c| c.memory == memory)
                .unwrap(),
        )
        .unwrap()
    };
    let handle = |op: &ReviewOp| crate::review_queue::handle(&config, &key, op);
    // Choices that don't fit decide nothing.
    // A place given twice, or the first past the list.
    let past = u32::try_from(item.candidates.len()).unwrap();
    for forget in [vec![place(&york), place(&york)], vec![past]] {
        assert_eq!(
            handle(&ReviewOp::Tidy {
                item_id: id.clone(),
                forget
            }),
            ReviewResult::BadChoice
        );
    }
    assert_eq!(
        handle(&ReviewOp::Decide {
            item_id: id.clone(),
            approve: true
        }),
        ReviewResult::BadChoice,
        "a tidy isn't approved whole"
    );
    assert_eq!(
        handle(&ReviewOp::Tidy {
            item_id: String::from("nope"),
            forget: vec![]
        }),
        ReviewResult::NotFound
    );
    let ReviewResult::Decided { item: decided } = handle(&ReviewOp::Tidy {
        item_id: id.clone(),
        forget: vec![place(&york), place(&bus)],
    }) else {
        unreachable!("not decided");
    };
    assert_eq!(decided.state, ReviewState::Approved);
    let choice = |memory: &str| {
        decided
            .candidates
            .iter()
            .find(|c| c.memory == memory)
            .and_then(|c| c.choice)
    };
    assert_eq!(choice(&york), Some(TidyChoice::Forgotten));
    assert_eq!(choice(&bus), Some(TidyChoice::Forgotten));
    assert_eq!(choice(&cat), Some(TidyChoice::Kept));
    let listed = |config: &Config| {
        if let KeptResult::Listed { kept } =
            crate::memory_keep::handle_kept_op(config, &KeptOp::List)
        {
            kept.into_iter().map(|kept| kept.id).collect::<Vec<_>>()
        } else {
            Vec::new()
        }
    };
    let now_kept = listed(&config);
    assert!(!now_kept.contains(&york), "forgotten");
    assert!(now_kept.contains(&cat), "kept");
    assert_eq!(
        handle(&ReviewOp::Tidy {
            item_id: id,
            forget: vec![]
        }),
        ReviewResult::NotWaiting {
            state: ReviewState::Approved
        }
    );
    // What the owner kept isn't proposed again.
    assert!(
        crate::review_queue::tidy_kept(&config.scheduler.owners(), &key)
            .unwrap()
            .contains(&cat)
    );
    card_at(&config, &key, &[], at);
    let again = waiting(&config, &key);
    assert!(
        again
            .iter()
            .all(|item| item.candidates.iter().all(|c| c.memory != cat))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A memory changed after the card was made, here confirmed as still so,
/// is not forgotten: the card is as it was, the memory isn't.
#[test]
fn a_memory_changed_since_the_card_is_not_forgotten() {
    let (config, dir, key) = broker("changed");
    let due = kept_due(&config, "Their passport expires soon.");
    let id = card_at(&config, &key, &[], now()).unwrap();
    assert_eq!(
        crate::memory_keep::handle_kept_op(&config, &KeptOp::Confirm { id: due.clone() }),
        KeptResult::Confirmed
    );
    let ReviewResult::Decided { item } = crate::review_queue::handle(
        &config,
        &key,
        &ReviewOp::Tidy {
            item_id: id,
            forget: vec![0],
        },
    ) else {
        unreachable!("not decided");
    };
    assert_eq!(
        item.candidates.first().and_then(|c| c.choice),
        Some(TidyChoice::Changed)
    );
    let KeptResult::Listed { kept } = crate::memory_keep::handle_kept_op(&config, &KeptOp::List)
    else {
        unreachable!("not listed");
    };
    assert!(kept.iter().any(|kept| kept.id == due), "still kept");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The duplicates a loop's run had no room to merge are the ones it would
/// have retired, by listed id; a merge it applied, or a merge it only held,
/// isn't one.
#[test]
fn the_duplicates_are_the_merges_past_the_runs_cap() {
    use crate::memory_loop::{Dropped, Given, Judged, Verdict};
    use hatchling_core::memory_loop::LoopClaim;
    let (config, dir, _key) = broker("duplicates");
    let a = kept(&config, "They have a cat named Pepper.");
    let b = kept(&config, "Their cat is Pepper.");
    let c = kept(&config, "Pepper is their cat.");
    let recalled = crate::memory_keep::recalled(&config, now()).unwrap();
    let given = Given {
        memories: recalled
            .into_iter()
            .map(|(listed, item)| {
                let handle = format!("memory:{}", item.id).parse().unwrap();
                (handle, (listed, item))
            })
            .collect(),
        read_to: None,
    };
    let handle = |listed: &str| format!("memory:{}", listed.trim_start_matches("user/"));
    let merge = |verdict| Judged {
        claim: LoopClaim::Merge {
            memories: vec![handle(&a), handle(&b), handle(&c)],
            keep: handle(&a),
            cites: Vec::new(),
        },
        verdict,
        proposal: None,
    };
    let mut found = duplicates(&[merge(Verdict::Drop(Dropped::TooMany))], &given);
    found.sort();
    let mut expected = vec![b.clone(), c.clone()];
    expected.sort();
    assert_eq!(found, expected);
    assert!(duplicates(&[merge(Verdict::Apply)], &given).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
