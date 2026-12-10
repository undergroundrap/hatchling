//! WO-068 slice 2: the agent forgets at the owner's word, otherwise asks
//! them, and what it forgot may be restored for 30 days.

use std::collections::BTreeSet;
use std::sync::Arc;

use hatchling_core::MemoryResult;
use hatchling_core::ui::{
    ChatAuthor, ForgottenMemory, KeptOp, KeptResult, ReviewItem, ReviewKind, ReviewOp,
    ReviewResult, ReviewState, UiEventBody,
};
use hatchling_memory::{MemoryItem, MemoryPrincipal, MemoryScope, SessionId};
use hatchling_vault::MasterKey;

use super::*;
use crate::config::MemoryGrant;
use crate::memory_keep::{RECALL_TAG, propose_in};
use crate::memory_proposal::Asked as Asking;

const RUN: &str = "run-0123456789abcdef0123456789abcdef";

const PARKING: &str = "Their parking spot is B14 on level 3.";

const CAT: &str = "Their cat is Biscuit.";

/// A broker that may propose memory and recall it, with scheduling on, so
/// the owner's Review page is there, and the owner's last message `ask`.
fn broker(name: &str, ask: &str) -> (Config, std::path::PathBuf, Arc<crate::api_stream::Bus>) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-forget-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    config.memory.grants = [MemoryAction::Propose, MemoryAction::Recall]
        .into_iter()
        .map(|action| MemoryGrant {
            scope: String::from("user"),
            action,
        })
        .collect();
    config.scheduler.followup = Some(crate::FollowupScope {
        root: dir.join("schedules"),
        run: String::from(RUN),
        grants: Vec::new(),
        channel: String::from("local"),
        depth: 0,
        ask: String::from(ask),
    });
    let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
    board(&config).attach(Arc::clone(&bus));
    (config, dir, bus)
}

fn in_chat() -> ProposedIn {
    ProposedIn {
        run: Some(String::from(RUN)),
        chat: Some(String::from("local")),
    }
}

fn in_background() -> ProposedIn {
    ProposedIn {
        run: Some(String::from(RUN)),
        chat: None,
    }
}

/// Keeps `content` at the owner's word: its id.
fn keep(config: &Config, key: &MasterKey, content: &str) -> String {
    let kept = propose_in(
        config,
        Some(key),
        "task-k",
        &Asking::about_owner(content),
        in_chat(),
        true,
    );
    let MemoryResult::Kept { id } = kept else {
        unreachable!("{kept:?}");
    };
    id
}

/// What a run is given now: the ids, as the session notes them.
fn given(config: &Config) -> BTreeSet<String> {
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    let op = hatchling_core::MemoryOp::RecallBudgeted {
        tag: String::from(RECALL_TAG),
        index_bytes: 4096,
        full_bytes: 4096,
        query: None,
        id: None,
    };
    let mut given = BTreeSet::new();
    crate::memory_ops::recall_budgeted_noting(
        &config.memory,
        &principal,
        &op,
        None,
        &[],
        &mut given,
    )
    .unwrap();
    given
}

/// What's kept, recalled.
fn kept(config: &Config) -> Vec<MemoryItem> {
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    crate::memory_sealed::open_published(&config.memory.root)
        .unwrap()
        .recall_by_tag(
            &principal,
            &MemoryScope::User,
            &RECALL_TAG.parse().unwrap(),
            u64::MAX / 2,
        )
        .unwrap()
}

fn words(config: &Config) -> Vec<String> {
    let mut words: Vec<String> = kept(config).into_iter().map(|item| item.content).collect();
    words.sort();
    words
}

fn told(bus: &crate::api_stream::Bus) -> Vec<String> {
    bus.after(None)
        .into_iter()
        .filter_map(|event| {
            if let UiEventBody::ChatMessage(message) = event.body {
                (message.author == ChatAuthor::System).then_some(message.text)
            } else {
                None
            }
        })
        .collect()
}

fn review(config: &Config, key: &MasterKey) -> Vec<ReviewItem> {
    let ReviewResult::Listed { items } = crate::review_queue::handle(config, key, &ReviewOp::List)
    else {
        return Vec::new();
    };
    items
}

fn decide(config: &Config, key: &MasterKey, item: &ReviewItem, approve: bool) {
    let decided = crate::review_queue::handle(
        config,
        key,
        &ReviewOp::Decide {
            item_id: item.item_id.clone(),
            approve,
        },
    );
    assert!(
        matches!(decided, ReviewResult::Decided { .. }),
        "{decided:?}"
    );
}

/// What reads as a paste: three paragraphs (#794's rule).
const PASTE: &str = "Forget the parking spot.\n\nIt was B14.\n\nRegards.";

fn forgotten_listed(config: &Config) -> Vec<ForgottenMemory> {
    let KeptResult::RecentlyForgotten { forgotten } =
        crate::memory_keep::handle_kept_op(config, &KeptOp::RecentlyForgotten)
    else {
        return Vec::new();
    };
    forgotten
}

/// "Forget my parking spot", in a clean chat that was given it: forgotten
/// at once, the owner told, its words refused for automatic keeping; listed
/// to restore, and restored exactly as it was, its words keepable again.
#[test]
fn forgotten_at_the_owners_word_and_restored_as_it_was() {
    let (config, dir, bus) = broker("word", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    keep(&config, &key, CAT);
    let before = kept(&config)
        .into_iter()
        .find(|item| item.content == PARKING)
        .unwrap();
    let cell = "run-forget-word";
    crate::conversation_taint::began(cell, false, false);
    let forgot = forget_asked(
        &config,
        Some(&key),
        (cell, true),
        &parking,
        &in_chat(),
        &given(&config),
    );
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(forgot, MemoryResult::Forgotten);
    assert_eq!(words(&config), [CAT]);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some(
            "Forgot: “Their parking spot is B14 on level 3.” You can restore it from your Memory page for 30 days."
        )
    );
    let owners = config.scheduler.owners();
    assert!(crate::memory_refused::refused(&owners, PARKING));
    assert!(review(&config, &key).is_empty(), "nothing waits");
    let listed = forgotten_listed(&config);
    let [entry] = listed.as_slice() else {
        panic!("one forgotten: {listed:?}");
    };
    assert_eq!(entry.id, format!("user/{parking}"));
    assert_eq!(entry.content, PARKING);
    assert_eq!(
        entry.until - entry.forgotten_at,
        i64::try_from(crate::memory_sealed::RESTORE_SECS).unwrap()
    );
    // Restored: the same item, its record and times, recalled again.
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Restore {
                id: entry.id.clone()
            }
        ),
        KeptResult::Restored
    );
    assert!(kept(&config).contains(&before));
    assert!(!crate::memory_refused::refused(&owners, PARKING));
    assert!(forgotten_listed(&config).is_empty());
    for gone in [entry.id.clone(), format!("project/{parking}"), parking] {
        assert_eq!(
            crate::memory_keep::handle_kept_op(&config, &KeptOp::Restore { id: gone.clone() }),
            KeptResult::NotFound,
            "{gone}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A forget asked after the conversation read from outside, in one given a
/// paste, by a background run, or with the owner's message not naming it,
/// waits on their Memory page, once, and forgets nothing until approved;
/// approved, it's forgotten, and rejected, it's kept.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one case table, each case read whole"
)]
fn a_forget_waits_unless_the_owners_own_word_names_it() {
    for (name, ask, tainted, paste, chat, approve) in [
        (
            "outside",
            "Please forget my parking spot.",
            true,
            false,
            true,
            true,
        ),
        (
            "pasted",
            "Please forget my parking spot.",
            false,
            true,
            true,
            false,
        ),
        (
            "background",
            "Please forget my parking spot.",
            false,
            false,
            false,
            true,
        ),
        (
            "unnamed",
            "Please forget that one.",
            false,
            false,
            true,
            false,
        ),
    ] {
        let (config, dir, bus) = broker(&format!("waits-{name}"), ask);
        let key = MasterKey::generate().unwrap();
        let parking = keep(&config, &key, PARKING);
        keep(&config, &key, CAT);
        let cell = format!("run-forget-{name}");
        crate::conversation_taint::began(&cell, tainted, false);
        if paste {
            crate::conversation_taint::given(&cell, PASTE);
        }
        let from = if chat { in_chat() } else { in_background() };
        let given = given(&config);
        let told_before = told(&bus).len();
        for _ in 0..2 {
            assert_eq!(
                forget_asked(&config, Some(&key), (&cell, chat), &parking, &from, &given),
                MemoryResult::Proposed,
                "{name}"
            );
        }
        let _ = crate::conversation_taint::ended(&cell);
        assert_eq!(words(&config), [CAT, PARKING], "{name}: nothing forgotten");
        let waiting = review(&config, &key);
        assert_eq!(waiting.len(), 1, "{name}: once");
        let [item] = waiting.as_slice() else {
            panic!("{name}: one waits");
        };
        assert_eq!(item.kind, ReviewKind::Forget, "{name}");
        assert_eq!(item.state, ReviewState::Waiting, "{name}");
        assert_eq!(item.target, Some(format!("memory:{parking}")), "{name}");
        assert_eq!(item.change, PARKING, "{name}");
        let waits = match name {
            "outside" => Waits::Outside,
            "pasted" => Waits::Pasted,
            "background" => Waits::ByRun,
            _ => Waits::Unnamed,
        };
        assert_eq!(item.why, waits.told(), "{name}");
        // A background run's waits without a word in the chat.
        let chat_said: Vec<String> = told(&bus).split_off(told_before);
        assert_eq!(
            chat_said,
            if chat {
                vec![format!(
                    "Waiting on your Memory page: forget “{PARKING}”? {}",
                    waits.told()
                )]
            } else {
                Vec::new()
            },
            "{name}"
        );
        decide(&config, &key, item, approve);
        if approve {
            assert_eq!(words(&config), [CAT], "{name}");
            assert_eq!(
                told(&bus).last().map(String::as_str),
                Some(
                    "Forgot: “Their parking spot is B14 on level 3.” You can restore it from your Memory page for 30 days."
                ),
                "{name}"
            );
            assert_eq!(forgotten_listed(&config).len(), 1, "{name}");
        } else {
            assert_eq!(words(&config), [CAT, PARKING], "{name}");
            assert!(forgotten_listed(&config).is_empty(), "{name}");
            assert!(
                !crate::memory_refused::refused(&config.scheduler.owners(), PARKING),
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A forget names only a memory the run was given, and one the owner
/// approved; a run without the grant to propose may not ask. Nothing is
/// forgotten, and nothing waits.
#[test]
fn a_forget_names_only_what_the_run_was_given() {
    let (mut config, dir, _bus) = broker("given", "Please forget my parking spot.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cell = "run-forget-given";
    crate::conversation_taint::began(cell, false, false);
    let forget = |config: &Config, id: &str, given: &BTreeSet<String>| {
        forget_asked(config, Some(&key), (cell, true), id, &in_chat(), given)
    };
    assert_eq!(
        forget(&config, &parking, &BTreeSet::new()),
        MemoryResult::Unasked {
            reason: String::from(NOT_GIVEN)
        }
    );
    let not_kept: BTreeSet<String> = [String::from("kept-0000")].into();
    assert_eq!(
        forget(&config, "kept-0000", &not_kept),
        MemoryResult::Unasked {
            reason: String::from(NONE_KEPT)
        }
    );
    let given = given(&config);
    config
        .memory
        .grants
        .retain(|grant| grant.action != MemoryAction::Propose);
    assert_eq!(forget(&config, &parking, &given), MemoryResult::Denied);
    let _ = crate::conversation_taint::ended(cell);
    assert_eq!(words(&config), [PARKING]);
    assert!(review(&config, &key).is_empty());
    assert!(forgotten_listed(&config).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Approved after the memory was forgotten another way, or changed, a
/// forget forgets nothing, and the owner is told.
#[test]
fn approved_once_the_memory_is_gone_nothing_is_forgotten() {
    let (config, dir, bus) = broker("gone", "Please forget that one.");
    let key = MasterKey::generate().unwrap();
    let parking = keep(&config, &key, PARKING);
    let cat = keep(&config, &key, CAT);
    let cell = "run-forget-gone";
    crate::conversation_taint::began(cell, false, false);
    let given = given(&config);
    for id in [&parking, &cat] {
        assert_eq!(
            forget_asked(&config, Some(&key), (cell, true), id, &in_chat(), &given),
            MemoryResult::Proposed
        );
    }
    let _ = crate::conversation_taint::ended(cell);
    // The cat's words changed in place, as an edit of the MEMORY file does.
    let now_cat = "Their cat is Pepper.";
    let principal = MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: SessionId::generate().unwrap(),
    };
    let store = crate::memory_sealed::open_published(&config.memory.root).unwrap();
    let old = kept(&config)
        .into_iter()
        .find(|item| item.content == CAT)
        .unwrap();
    store
        .keep(
            &principal,
            &MemoryScope::User,
            &old.id,
            now_cat,
            &old.tags,
            old.record.clone().unwrap(),
        )
        .unwrap();
    let waiting = review(&config, &key);
    let of = |id: &str| {
        waiting
            .iter()
            .find(|item| item.target.as_deref() == Some(format!("memory:{id}").as_str()))
            .unwrap()
            .clone()
    };
    decide(&config, &key, &of(&cat), true);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some("Approved, but nothing was forgotten: that memory changed or is already gone.")
    );
    assert_eq!(words(&config), [now_cat, PARKING]);
    assert_eq!(
        crate::memory_keep::handle_kept_op(
            &config,
            &KeptOp::Forget {
                id: format!("user/{parking}")
            }
        ),
        KeptResult::Forgotten
    );
    decide(&config, &key, &of(&parking), true);
    assert_eq!(
        told(&bus).last().map(String::as_str),
        Some("Approved, but nothing was forgotten: that memory changed or is already gone.")
    );
    assert_eq!(words(&config), [now_cat]);
    assert!(
        forgotten_listed(&config).is_empty(),
        "the page's own forget"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Why a forget waits is said by a fixed reason: no memory's words.
#[test]
fn why_a_forget_waits_is_a_fixed_reason() {
    let clean = "run-forget-why";
    crate::conversation_taint::began(clean, false, false);
    let ask = Some("Forget my parking spot, please.");
    assert_eq!(waits(clean, true, ask, PARKING), None);
    assert_eq!(waits(clean, false, ask, PARKING), Some(Waits::ByRun));
    assert_eq!(waits(clean, true, None, PARKING), Some(Waits::Unnamed));
    assert_eq!(
        waits(clean, true, Some("Forget it."), PARKING),
        Some(Waits::Unnamed)
    );
    crate::conversation_taint::given(clean, PASTE);
    assert_eq!(waits(clean, true, ask, PARKING), Some(Waits::Pasted));
    let _ = crate::conversation_taint::ended(clean);
    let outside = "run-forget-why-outside";
    crate::conversation_taint::began(outside, true, false);
    assert_eq!(waits(outside, true, ask, PARKING), Some(Waits::Outside));
    let _ = crate::conversation_taint::ended(outside);
    for reason in [Waits::ByRun, Waits::Outside, Waits::Pasted, Waits::Unnamed] {
        assert!(!reason.logged().is_empty() && !reason.told().is_empty());
    }
}
