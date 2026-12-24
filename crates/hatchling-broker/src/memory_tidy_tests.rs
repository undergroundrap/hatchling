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
    match crate::memory_keep::keep_as(
        config,
        &proposal,
        record,
        i64::try_from(now()).unwrap(),
        None,
    )
    .unwrap()
    {
        Keeping::Kept { id } => format!("user/{id}"),
        Keeping::Already | Keeping::Replaced { .. } | Keeping::Corrected { .. } => String::new(),
    }
}

/// Keeps `words` as the owner's, to be checked again on a day long past.
fn kept_due(config: &Config, words: &str) -> String {
    let proposal = crate::memory_proposal::Checked {
        check_by: Some(String::from("2000-01-01")),
        ..crate::memory_proposal::Checked::owner(words)
    };
    let record = KeptRecord::automatic(None, Some(String::from("local")), now());
    match crate::memory_keep::keep_as(
        config,
        &proposal,
        record,
        i64::try_from(now()).unwrap(),
        None,
    )
    .unwrap()
    {
        Keeping::Kept { id } => format!("user/{id}"),
        Keeping::Already | Keeping::Replaced { .. } | Keeping::Corrected { .. } => String::new(),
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

/// A card at `at`, as the loop would propose it past the threshold, with
/// `copies` the loop found, the broker's record of recalls begun now.
fn card_at(config: &Config, key: &MasterKey, copies: &[String], at: u64) -> Option<String> {
    crate::memory_sealed::note_recalled(
        &config.memory.root,
        &BTreeSet::from([String::from("record-start")]),
        now(),
    )
    .unwrap();
    let recalled = crate::memory_keep::recalled(config, at).unwrap();
    let duplicates = Duplicates {
        copies: copies.to_vec(),
        kept: Vec::new(),
    };
    card(config, key, &recalled, (40, 10), &duplicates, at).unwrap()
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
        propose(&config, &key, &Duplicates::default(), now() + 200 * DAY),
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
    assert_eq!(propose(&config, &key, &Duplicates::default(), at), None);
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
        if let KeptResult::Listed { kept, .. } =
            crate::memory_keep::handle_kept_op(config, &KeptOp::List { after: None })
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
    let KeptResult::Listed { kept, .. } =
        crate::memory_keep::handle_kept_op(&config, &KeptOp::List { after: None })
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
        looked_to: None,
    };
    let handle = |listed: &str| format!("memory:{}", listed.trim_start_matches("user/"));
    let merge = |verdict, keep: &str| Judged {
        claim: LoopClaim::Merge {
            memories: vec![handle(&a), handle(&b), handle(&c)],
            keep: handle(keep),
            cites: Vec::new(),
        },
        verdict,
        proposal: None,
    };
    let mut found = duplicates(&[merge(Verdict::Drop(Dropped::TooMany), &a)], &given);
    found.copies.sort();
    let mut expected = vec![b.clone(), c.clone()];
    expected.sort();
    assert_eq!(found.copies, expected);
    assert_eq!(
        found.kept,
        std::slice::from_ref(&a),
        "the memory the merge keeps, apart"
    );
    assert_eq!(
        duplicates(&[merge(Verdict::Apply, &a)], &given),
        Duplicates::default()
    );
    assert_eq!(
        duplicates(&[merge(Verdict::Drop(Dropped::Unfit), &a)], &given),
        Duplicates::default(),
        "a merge dropped for another reason isn't a duplicate"
    );
    // Two merges keeping different memories: neither kept one is a copy.
    let both = duplicates(
        &[
            merge(Verdict::Drop(Dropped::TooMany), &a),
            merge(Verdict::Drop(Dropped::TooMany), &b),
        ],
        &given,
    );
    assert!(both.copies.iter().all(|copy| *copy == c), "{both:?}");
    // And the kept one is never on the card, so ticking it all keeps the fact.
    let recalled = crate::memory_keep::recalled(&config, now()).unwrap();
    let used = Used {
        recalls: &BTreeMap::new(),
        since: Some(now()),
    };
    let chosen = candidates(
        &recalled,
        &found,
        &used,
        &BTreeSet::new(),
        now() + IDLE_SECS + DAY,
    );
    assert!(!chosen.is_empty());
    assert!(chosen.iter().all(|(candidate, _)| candidate.memory != a));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #800: the loop's card is one of its own proposals, so it isn't added when
/// they have no place, and is once one is free.
#[test]
fn a_card_waits_for_a_place_of_the_loops() {
    let (config, dir, key) = broker("place");
    outgrow(&config);
    let owners = config.scheduler.owners();
    let mut last = None;
    for at in 0..crate::memory_keep::LOOP_WAITING_ROOM {
        let proposal = crate::review_queue::Proposal {
            proposed_by: "a test",
            kind: ReviewKind::Guidance,
            target: None,
            change: &format!("change {at}"),
            why: "Asked.",
            evidence: &[String::from("run:run-1")],
        };
        let queued =
            crate::review_queue::propose(&owners, &key, &proposal, Timestamp::now()).unwrap();
        if let crate::review_queue::Proposed::Queued(id) = queued {
            last = Some(id);
        }
    }
    let full = propose(&config, &key, &Duplicates::default(), now());
    let _ = crate::review_queue::decide(&owners, &key, &last.unwrap(), false, Timestamp::now())
        .unwrap();
    let free = propose(&config, &key, &Duplicates::default(), now());
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(full, None);
    assert!(free.is_some());
}

/// Keeps more than a run is shown three times over, as [`kept_due`] does,
/// but straight into the store: keeping one looks through all there are for
/// the same words, and 400 of them took a minute.
fn outgrow(config: &Config) {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    let record = KeptRecord {
        kind: Some(crate::memory_proposal::Checked::owner("").kind),
        check_by: Some(String::from("2000-01-01")),
        ..KeptRecord::automatic(None, Some(String::from("local")), now())
    };
    for at in 0..400 {
        // Long enough that few fit whole: the memory outgrows what a run is given.
        let words = format!(
            "Their locker at the gym is number {at}. {}",
            "They keep a spare towel, a padlock and running shoes in it. ".repeat(4)
        );
        store
            .keep(
                &principal,
                &hatchling_memory::MemoryScope::User,
                &format!("kept-{at:032x}").parse().unwrap(),
                &words,
                &[crate::memory_keep::RECALL_TAG.parse().unwrap()],
                record.clone(),
            )
            .unwrap();
    }
}

/// The loop proposes a card only once the memory outgrows what a run is
/// shown, then no second while one waits; a decided card, or something else
/// waiting, doesn't hold the next back, and what the owner kept isn't on it.
#[test]
fn the_loops_card_waits_alone_and_only_for_itself() {
    let (config, dir, key) = broker("loop");
    outgrow(&config);
    let at = now();
    let first =
        propose(&config, &key, &Duplicates::default(), at).expect("a card past the threshold");
    assert_eq!(
        propose(&config, &key, &Duplicates::default(), at),
        None,
        "one waits"
    );
    let card = waiting(&config, &key);
    assert_eq!(card.len(), 1);
    let shown: Vec<String> = card
        .iter()
        .flat_map(|item| item.candidates.iter().map(|c| c.memory.clone()))
        .collect();
    assert_eq!(shown.len(), MAX_CANDIDATES);
    let handle = |op: &ReviewOp| crate::review_queue::handle(&config, &key, op);
    assert!(matches!(
        handle(&ReviewOp::Tidy {
            item_id: first,
            forget: vec![]
        }),
        ReviewResult::Decided { .. }
    ));
    // Something else waiting for the owner doesn't hold a card back.
    let evidence = [String::from("memory:x")];
    let other = crate::review_queue::Proposal {
        proposed_by: "memory",
        kind: ReviewKind::Guidance,
        target: None,
        change: "Prefer short answers",
        why: "They said so.",
        evidence: &evidence,
    };
    let at_time = Timestamp::from_second(i64::try_from(at).unwrap()).unwrap();
    assert!(matches!(
        crate::review_queue::propose(&config.scheduler.owners(), &key, &other, at_time).unwrap(),
        crate::review_queue::Proposed::Queued(_)
    ));
    let second = propose(&config, &key, &Duplicates::default(), at)
        .expect("a decided card doesn't hold the next");
    let next = waiting(&config, &key)
        .into_iter()
        .find(|item| item.item_id == second)
        .unwrap();
    assert_eq!(next.candidates.len(), MAX_CANDIDATES);
    assert!(
        next.candidates.iter().all(|c| !shown.contains(&c.memory)),
        "what the owner kept isn't proposed again"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Duplicates, then what's past its check day, then the unused, the oldest
/// first, whatever their age.
#[test]
fn the_card_is_in_order() {
    let (config, dir, _key) = broker("order");
    let pepper = kept(&config, "Their cat is Pepper.");
    let due = kept_due(&config, "They live in York.");
    let bus = kept(&config, "They take the bus.");
    let trains = kept(&config, "They like trains.");
    let at = now() + IDLE_SECS + 10 * DAY;
    let recalled: Vec<(String, MemoryItem)> = crate::memory_keep::recalled(&config, at)
        .unwrap()
        .into_iter()
        .map(|(listed, mut item)| {
            if listed == bus {
                item.created_at_secs = now() - 400 * DAY;
            }
            if listed == trains {
                item.created_at_secs = now() - 500 * DAY;
            }
            (listed, item)
        })
        .collect();
    // The broker's record began before any of them was kept.
    let long_ago = Used {
        recalls: &BTreeMap::new(),
        since: Some(now() - 1000 * DAY),
    };
    let copies = Duplicates {
        copies: vec![pepper.clone()],
        kept: Vec::new(),
    };
    let chosen = candidates(&recalled, &copies, &long_ago, &BTreeSet::new(), at);
    let order: Vec<&str> = chosen.iter().map(|(c, _)| c.memory.as_str()).collect();
    assert_eq!(
        order,
        [pepper.as_str(), due.as_str(), trains.as_str(), bus.as_str()]
    );
    // When a run was last given one counts, not when it was kept.
    let mut recalls = BTreeMap::new();
    let older_id = recalled
        .iter()
        .find(|(listed, _)| *listed == trains)
        .unwrap()
        .1
        .id
        .as_str()
        .to_owned();
    recalls.insert(
        older_id,
        crate::memory_sealed::Recalls {
            last_secs: now() - 300 * DAY,
            times: 1,
        },
    );
    let used = Used {
        recalls: &recalls,
        since: Some(now() - 1000 * DAY),
    };
    let chosen = candidates(
        &recalled,
        &Duplicates::default(),
        &used,
        &BTreeSet::new(),
        at,
    );
    let order: Vec<&str> = chosen.iter().map(|(c, _)| c.memory.as_str()).collect();
    assert_eq!(
        order,
        [due.as_str(), bus.as_str(), trains.as_str(), pepper.as_str()]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A memory is unused only past 90 days to the second, counted from the
/// later of when it was kept and when the broker's record began: never
/// before the record began, whatever its age.
#[test]
fn unused_is_past_ninety_days() {
    let (config, dir, _key) = broker("idle");
    kept(&config, "They take the bus.");
    let (_, item) = crate::memory_keep::recalled(&config, now())
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let kept_at = item.created_at_secs;
    let since = Some(kept_at);
    assert_eq!(why(&item, None, since, kept_at + IDLE_SECS), None);
    assert_eq!(
        why(&item, None, since, kept_at + IDLE_SECS + 1),
        Some(TidyWhy::Unused { last_used: None })
    );
    assert_eq!(
        why(&item, Some(kept_at + 10), since, kept_at + IDLE_SECS + 1),
        None
    );
    // No record yet: nothing is known to be unused.
    assert_eq!(why(&item, None, None, kept_at + 1000 * DAY), None);
    // Kept long before the record began (an upgrade): from the record.
    let began = Some(kept_at + 50 * DAY);
    assert_eq!(why(&item, None, began, kept_at + IDLE_SECS + 1), None);
    assert_eq!(
        why(&item, None, began, kept_at + 50 * DAY + IDLE_SECS + 1),
        Some(TidyWhy::Unused { last_used: None })
    );
    // The record began before it was kept: from when it was kept.
    assert_eq!(
        why(&item, None, Some(kept_at - DAY), kept_at + IDLE_SECS + 1),
        Some(TidyWhy::Unused { last_used: None })
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Long words are cut at a character's end, never inside one.
#[test]
fn words_are_cut_between_characters() {
    let words = format!("a{}", "é".repeat(200));
    assert_eq!(shown_words(&words), format!("a{}…", "é".repeat(139)));
    let fits = "x".repeat(MAX_WORDS_BYTES);
    assert_eq!(shown_words(&fits), fits);
}

/// The queue keeps a tidy only as a tidy with memories, and records only a
/// choice for each of them.
#[test]
fn the_queue_keeps_and_records_a_tidy_only_whole() {
    let (config, dir, key) = broker("queue");
    let owners = config.scheduler.owners();
    let at = Timestamp::from_second(i64::try_from(now()).unwrap()).unwrap();
    let evidence = [String::from("memory:x")];
    let proposal = |kind| crate::review_queue::Proposal {
        proposed_by: "memory",
        kind,
        target: None,
        change: "Forget 1 memory you may not need",
        why: "",
        evidence: &evidence,
    };
    let candidate = TidyCandidate {
        memory: String::from("user/x"),
        words: String::from("They take the bus."),
        why: TidyWhy::Duplicate,
        choice: None,
    };
    let detail = serde_json::json!({});
    let refused = |kind, candidates| {
        crate::review_queue::propose_tidy(&owners, &key, &proposal(kind), candidates, &detail, at)
            .unwrap()
    };
    assert!(matches!(
        refused(ReviewKind::Tidy, Vec::new()),
        crate::review_queue::Proposed::Refused(_)
    ));
    assert!(matches!(
        refused(ReviewKind::Guidance, vec![candidate.clone()]),
        crate::review_queue::Proposed::Refused(_)
    ));
    let crate::review_queue::Proposed::Queued(id) = refused(ReviewKind::Tidy, vec![candidate])
    else {
        unreachable!("not queued");
    };
    let exist = BTreeSet::from([String::from("user/x")]);
    for choices in [Vec::new(), vec![TidyChoice::Kept, TidyChoice::Kept]] {
        assert_eq!(
            crate::review_queue::record_tidy(&owners, &key, &id, &choices, &exist, at).unwrap(),
            ReviewResult::BadChoice
        );
    }
    assert!(matches!(
        crate::review_queue::record_tidy(&owners, &key, &id, &[TidyChoice::Kept], &exist, at)
            .unwrap(),
        ReviewResult::Decided { .. }
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A card of `memories` queued and decided at once with `choices`, those
/// in `exist` still kept.
fn decided_card(
    config: &Config,
    key: &MasterKey,
    memories: &[String],
    choices: &[TidyChoice],
    exist: &BTreeSet<String>,
) {
    let owners = config.scheduler.owners();
    let at = Timestamp::from_second(i64::try_from(now()).unwrap()).unwrap();
    let evidence = [String::from("memory:x")];
    let proposal = crate::review_queue::Proposal {
        proposed_by: "memory",
        kind: ReviewKind::Tidy,
        target: None,
        change: "Forget memories you may not need",
        why: "",
        evidence: &evidence,
    };
    let candidates = memories
        .iter()
        .map(|memory| TidyCandidate {
            memory: memory.clone(),
            words: String::from("They take the bus."),
            why: TidyWhy::Duplicate,
            choice: None,
        })
        .collect();
    let crate::review_queue::Proposed::Queued(id) = crate::review_queue::propose_tidy(
        &owners,
        key,
        &proposal,
        candidates,
        &serde_json::json!({}),
        at,
    )
    .unwrap() else {
        unreachable!("not queued");
    };
    assert!(matches!(
        crate::review_queue::record_tidy(&owners, key, &id, choices, exist, at).unwrap(),
        ReviewResult::Decided { .. }
    ));
}

/// What the owner kept is recorded before the card is decided, keeps only
/// memories that still exist, and holds at most `MAX_TIDY_KEPT`, the latest
/// kept last. A memory kept again isn't listed twice; one forgotten isn't.
#[test]
fn what_the_owner_kept_is_pruned_and_bounded() {
    use crate::review_queue::MAX_TIDY_KEPT;
    let (config, dir, key) = broker("kept");
    let mut exist = BTreeSet::new();
    let mut all = Vec::new();
    for card in 0..14 {
        let memories: Vec<String> = (0..MAX_CANDIDATES)
            .map(|at| format!("user/kept-{card:02}-{at:02}"))
            .collect();
        exist.extend(memories.iter().cloned());
        all.extend(memories.iter().cloned());
        decided_card(
            &config,
            &key,
            &memories,
            &[TidyChoice::Kept; MAX_CANDIDATES],
            &exist,
        );
        if card == 12 {
            // Forgotten since: dropped when the next card is decided.
            exist.remove("user/kept-12-00");
        }
    }
    let again = [
        String::from("user/kept-13-19"),
        String::from("user/forgotten"),
    ];
    exist.insert(String::from("user/forgotten"));
    decided_card(
        &config,
        &key,
        &again,
        &[TidyChoice::Kept, TidyChoice::Forgotten],
        &exist,
    );
    let kept = crate::review_queue::tidy_kept(&config.scheduler.owners(), &key).unwrap();
    assert!(
        !kept.contains("user/forgotten"),
        "what's forgotten isn't kept"
    );
    assert_eq!(kept.len(), MAX_TIDY_KEPT, "none listed twice");
    assert!(!kept.contains("user/kept-12-00"), "what's gone is pruned");
    let latest: BTreeSet<String> = all
        .iter()
        .filter(|memory| *memory != "user/kept-12-00")
        .rev()
        .take(MAX_TIDY_KEPT)
        .cloned()
        .collect();
    assert_eq!(kept, latest, "the latest kept stay");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Decisions on one card at once: one decides it, the others find it
/// decided, and what's forgotten is exactly what the card says. Twenty
/// rounds of four, since a race shows only when they overlap.
#[test]
fn two_decisions_at_once_decide_once() {
    let (config, dir, key) = broker("race");
    let at = now() + IDLE_SECS + 10 * DAY;
    for round in 0..20 {
        // Fresh memories each round, so there's always a card to race on.
        for words in ["take the bus", "like trains", "live in York"] {
            kept(&config, &format!("In round {round} they {words}."));
        }
        let id = card_at(&config, &key, &[], at).expect("a card each round");
        let tidy = |forget: Vec<u32>| ReviewOp::Tidy {
            item_id: id.clone(),
            forget,
        };
        let ops = [tidy(vec![0]), tidy(vec![]), tidy(vec![0, 1]), tidy(vec![])];
        let barrier = std::sync::Barrier::new(ops.len());
        let answers: Vec<ReviewResult> = std::thread::scope(|scope| {
            // Every racer starts before any is joined: they meet at the barrier.
            let mut racers = Vec::new();
            for op in &ops {
                let (config, key, barrier) = (&config, &key, &barrier);
                racers.push(scope.spawn(move || {
                    barrier.wait();
                    crate::review_queue::handle(config, key, op)
                }));
            }
            let mut answers = Vec::new();
            for racer in racers {
                answers.push(racer.join().unwrap());
            }
            answers
        });
        let decided: Vec<&ReviewItem> = answers
            .iter()
            .filter_map(|answer| {
                if let ReviewResult::Decided { item } = answer {
                    Some(item.as_ref())
                } else {
                    None
                }
            })
            .collect();
        let [item] = decided.as_slice() else {
            unreachable!("not decided once: {answers:?}");
        };
        let listed: BTreeSet<String> = crate::memory_keep::recalled(&config, now())
            .unwrap()
            .into_iter()
            .map(|(listed, _)| listed)
            .collect();
        for candidate in &item.candidates {
            assert_eq!(
                candidate.choice == Some(TidyChoice::Forgotten),
                !listed.contains(&candidate.memory),
                "the card says what became of {}",
                candidate.memory
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A card whose words escape past what one entry holds is made with fewer
/// memories, never refused outright. Kept words can't hold control
/// characters, which escape to six bytes each; the memories here are made
/// so, to reach the bound.
#[test]
fn a_card_too_large_to_keep_is_made_smaller() {
    let (config, dir, key) = broker("large");
    for at in 0..MAX_CANDIDATES {
        kept(&config, &format!("Note {at:02}."));
    }
    crate::memory_sealed::note_recalled(
        &config.memory.root,
        &BTreeSet::from([String::from("record-start")]),
        now(),
    )
    .unwrap();
    let at = now() + IDLE_SECS + 10 * DAY;
    let odd: String = std::iter::repeat_n(char::from(1_u8), MAX_WORDS_BYTES).collect();
    let recalled: Vec<(String, MemoryItem)> = crate::memory_keep::recalled(&config, at)
        .unwrap()
        .into_iter()
        .map(|(listed, mut item)| {
            item.content = odd.clone();
            (listed, item)
        })
        .collect();
    card(
        &config,
        &key,
        &recalled,
        (40, 10),
        &Duplicates::default(),
        at,
    )
    .unwrap()
    .expect("a smaller card");
    let card = waiting(&config, &key);
    let item = card.first().unwrap();
    assert!(!item.candidates.is_empty());
    assert!(
        item.candidates.len() < MAX_CANDIDATES,
        "{}",
        item.candidates.len()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
