use hatchling_vault::MasterKey;

use super::*;
use crate::conversation_store::tests::running;

/// 2026-11-26T11:31:00Z.
const T0: i64 = 1_795_692_660;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

struct Root(std::path::PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn store(name: &str) -> (Root, SchedulerConfig) {
    let root = std::env::temp_dir().join(format!(
        "hatchling-test-review-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let mut scheduler = SchedulerConfig::disabled();
    scheduler.root = root.clone();
    (Root(root), scheduler)
}

/// A broker's config with `scheduler`: what it has the keys for.
fn with(scheduler: &SchedulerConfig) -> Config {
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler = scheduler.clone();
    config
}

fn evidence() -> Vec<String> {
    vec![String::from("message:c1/m1")]
}

const fn proposal<'a>(change: &'a str, evidence: &'a [String]) -> Proposal<'a> {
    Proposal {
        proposed_by: "memory",
        kind: ReviewKind::Replace,
        target: Some("memory:k1"),
        change,
        why: "the owner said otherwise since",
        evidence,
    }
}

/// The id it was queued under, or none, which no later check accepts.
fn queued(proposed: Proposed) -> String {
    let Proposed::Queued(id) = proposed else {
        return String::new();
    };
    id
}

/// Proposed items wait, the newest first, sealed under the store's key.
#[test]
fn proposals_wait_newest_first_sealed() {
    let (_root, scheduler) = store("wait");
    let key = MasterKey::generate().unwrap();
    let cited = evidence();
    let first = queued(
        propose(
            &scheduler,
            &key,
            &proposal("tea, not coffee", &cited),
            at(T0),
        )
        .unwrap(),
    );
    let second =
        queued(propose(&scheduler, &key, &proposal("mornings", &cited), at(T0 + 60)).unwrap());
    assert_ne!(first, second);
    let items = list(&scheduler, &key).unwrap();
    let ids: Vec<&str> = items.iter().map(|item| item.item_id.as_str()).collect();
    assert_eq!(ids, [second.as_str(), first.as_str()]);
    let newest = items.first().unwrap();
    assert_eq!(newest.state, ReviewState::Waiting);
    assert_eq!(newest.proposed_by, "memory");
    assert_eq!(newest.target.as_deref(), Some("memory:k1"));
    assert_eq!(newest.evidence, cited);
    assert_eq!(newest.proposed_at, at(T0 + 60).to_string());
    assert_eq!(newest.decided_at, None);
    let other = MasterKey::generate().unwrap();
    assert!(list(&scheduler, &other).is_err(), "read under another key");
}

/// The owner approves or rejects a waiting item, once: a decided item
/// isn't decided again, and an id that names none is not found.
#[test]
fn a_waiting_item_is_decided_once() {
    let (_root, scheduler) = store("decide");
    let key = MasterKey::generate().unwrap();
    let cited = evidence();
    let yes = queued(propose(&scheduler, &key, &proposal("one", &cited), at(T0)).unwrap());
    let no = queued(propose(&scheduler, &key, &proposal("two", &cited), at(T0)).unwrap());
    let approved = decide(&scheduler, &key, &yes, true, at(T0 + 5)).unwrap();
    assert!(
        matches!(&approved, ReviewResult::Decided { item }
            if item.state == ReviewState::Approved && item.decided_at.as_deref() == Some(at(T0 + 5).to_string().as_str())),
        "{approved:?}"
    );
    let rejected = decide(&scheduler, &key, &no, false, at(T0 + 6)).unwrap();
    assert!(
        matches!(&rejected, ReviewResult::Decided { item } if item.state == ReviewState::Rejected)
    );
    assert_eq!(
        decide(&scheduler, &key, &yes, false, at(T0 + 7)).unwrap(),
        ReviewResult::NotWaiting {
            state: ReviewState::Approved
        }
    );
    let states: Vec<ReviewState> = list(&scheduler, &key)
        .unwrap()
        .iter()
        .map(|item| item.state)
        .collect();
    assert_eq!(
        states,
        [ReviewState::Rejected, ReviewState::Approved],
        "kept as decided"
    );
    for id in ["", "deadbeef", "../review-index", &"a".repeat(65)] {
        assert_eq!(
            decide(&scheduler, &key, id, true, at(T0)).unwrap(),
            ReviewResult::NotFound,
            "{id:?}"
        );
    }
}

/// What breaks a bound isn't kept.
#[test]
fn what_breaks_a_bound_is_refused() {
    let (_root, scheduler) = store("bounds");
    let key = MasterKey::generate().unwrap();
    let cited = evidence();
    let long = "x".repeat(MAX_CHANGE_BYTES + 1);
    let fits = "x".repeat(MAX_CHANGE_BYTES);
    let many = vec![String::from("memory:k1"); MAX_EVIDENCE + 1];
    let enough = vec![String::from("memory:k1"); MAX_EVIDENCE];
    let none: Vec<String> = Vec::new();
    let why = "y".repeat(MAX_WHY_BYTES + 1);
    for (what, bad) in [
        ("change", proposal(&long, &cited)),
        ("blank", proposal("  ", &cited)),
        ("evidence", proposal("c", &many)),
        ("no evidence", proposal("c", &none)),
        (
            "why",
            Proposal {
                why: &why,
                ..proposal("c", &cited)
            },
        ),
        (
            "loop",
            Proposal {
                proposed_by: "",
                ..proposal("c", &cited)
            },
        ),
        (
            "target",
            Proposal {
                target: Some(""),
                ..proposal("c", &cited)
            },
        ),
    ] {
        assert!(
            matches!(
                propose(&scheduler, &key, &bad, at(T0)).unwrap(),
                Proposed::Refused(_)
            ),
            "{what}"
        );
    }
    assert!(
        list(&scheduler, &key).unwrap_or_default().is_empty(),
        "nothing kept"
    );
    assert!(matches!(
        propose(&scheduler, &key, &proposal(&fits, &enough), at(T0)).unwrap(),
        Proposed::Queued(_)
    ));
    let untargeted = Proposal {
        target: None,
        kind: ReviewKind::Guidance,
        ..proposal("c", &cited)
    };
    assert!(matches!(
        propose(&scheduler, &key, &untargeted, at(T0)).unwrap(),
        Proposed::Queued(_)
    ));
}

/// Full, the oldest decided item gives way; a waiting one never does, and
/// a queue of waiting items alone refuses another.
#[test]
fn a_full_queue_lets_only_a_decided_item_go() {
    let (_root, scheduler) = store("full");
    let key = MasterKey::generate().unwrap();
    let cited = evidence();
    let mut ids = Vec::new();
    for n in 0..MAX_ITEMS {
        let change = format!("change {n}");
        ids.push(queued(
            propose(&scheduler, &key, &proposal(&change, &cited), at(T0)).unwrap(),
        ));
    }
    assert_eq!(
        propose(&scheduler, &key, &proposal("one more", &cited), at(T0)).unwrap(),
        Proposed::Full
    );
    // The same is told before it's proposed.
    let turned = |change: &str| turned_down(&scheduler, &key, &proposal(change, &cited)).unwrap();
    assert_eq!(turned("one more"), Some(Proposed::Full));
    assert!(matches!(turned(""), Some(Proposed::Refused(_))));
    // Decide the second-oldest: it, not the oldest waiting one, gives way.
    let second = ids.get(1).unwrap();
    let _ = decide(&scheduler, &key, second, false, at(T0)).unwrap();
    assert_eq!(turned("one more"), None);
    let newest = queued(propose(&scheduler, &key, &proposal("one more", &cited), at(T0)).unwrap());
    let kept = list(&scheduler, &key).unwrap();
    assert_eq!(kept.len(), MAX_ITEMS);
    assert!(
        kept.iter().all(|item| item.item_id != *second),
        "the decided one went"
    );
    assert!(
        kept.iter()
            .any(|item| item.item_id == *ids.first().unwrap()),
        "the oldest waiting one stays"
    );
    assert_eq!(
        kept.first().map(|item| item.item_id.as_str()),
        Some(newest.as_str())
    );
}

/// The owner's operations, answered: off with no store.
#[test]
fn the_owners_operations_are_answered() {
    let (_root, scheduler) = store("handle");
    let key = MasterKey::generate().unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    assert_eq!(handle(&config, &key, &ReviewOp::List), ReviewResult::Off);
    config.scheduler.root = scheduler.root.clone();
    assert_eq!(
        handle(&config, &key, &ReviewOp::List),
        ReviewResult::Listed { items: Vec::new() }
    );
    let cited = evidence();
    let id = queued(propose(&scheduler, &key, &proposal("one", &cited), at(T0)).unwrap());
    assert!(matches!(
        handle(&config, &key, &ReviewOp::Decide { item_id: id, approve: true }),
        ReviewResult::Decided { item } if item.state == ReviewState::Approved
    ));
    let other = MasterKey::generate().unwrap();
    assert_eq!(
        handle(&config, &other, &ReviewOp::List),
        ReviewResult::Failed
    );
}

/// Within every bound, an item whose text JSON escapes past one sealed
/// entry is refused, never failed on; and a full index fits one.
#[test]
fn what_cant_be_kept_whole_is_refused_and_the_index_fits() {
    let (_root, scheduler) = store("escaped");
    let key = MasterKey::generate().unwrap();
    let control = |bytes: usize| "\u{1}".repeat(bytes);
    let change = control(MAX_CHANGE_BYTES);
    let why = control(MAX_WHY_BYTES);
    let cited = vec![control(MAX_NAME_BYTES); MAX_EVIDENCE];
    let escaped = Proposal {
        why: &why,
        ..proposal(&change, &cited)
    };
    assert_eq!(
        propose(&scheduler, &key, &escaped, at(T0)).unwrap(),
        Proposed::Refused("too long to keep, written out")
    );
    assert!(fits(hatchling_core::MAX_SECRET_BYTES));
    assert!(!fits(hatchling_core::MAX_SECRET_BYTES + 1));
    let ids = vec!["f".repeat(64); MAX_ITEMS];
    assert!(serde_json::to_vec(&ids).unwrap().len() <= hatchling_core::MAX_SECRET_BYTES);
}

/// #863: the list an answer holds is what fits in it: those waiting before
/// those decided, the longest waiting first. In order, the newest first.
#[test]
fn a_long_list_is_what_an_answer_holds_the_waiting_first() {
    let item = |at: usize, state: ReviewState| ReviewItem {
        item_id: at.to_string(),
        proposed_by: String::from("memory"),
        kind: ReviewKind::Replace,
        target: None,
        change: "x".repeat(8 * 1024),
        why: String::new(),
        evidence: Vec::new(),
        proposed_at: String::new(),
        state,
        decided_at: None,
        candidates: Vec::new(),
        fields: Vec::new(),
    };
    // The newest first: even ones wait.
    let items = |count: usize| -> Vec<ReviewItem> {
        (0..count)
            .map(|at| {
                item(
                    at,
                    if at % 2 == 0 {
                        ReviewState::Waiting
                    } else {
                        ReviewState::Rejected
                    },
                )
            })
            .collect()
    };
    let ids = |items: Vec<ReviewItem>| -> Vec<String> {
        page(items).into_iter().map(|item| item.item_id).collect()
    };
    assert_eq!(ids(items(5)), ["0", "1", "2", "3", "4"]);
    // Five fit: three waiting, then the two newest decided.
    assert_eq!(ids(items(6)), ["0", "1", "2", "3", "4"]);
    // Seven wait: the five that have waited longest.
    assert_eq!(ids(items(13)), ["4", "6", "8", "10", "12"]);
    // As many as fit exactly: one byte more, and one fewer.
    let one = crate::memory_keep::sent_bytes(&item(1, ReviewState::Waiting));
    let mut full: Vec<ReviewItem> = (0..5).map(|at| item(at, ReviewState::Waiting)).collect();
    let spare = crate::memory_keep::PAGE_BYTES - 5 * one;
    full.push(item(5, ReviewState::Waiting));
    let last = full.last_mut().unwrap();
    last.change = "x".repeat(spare - (one - 8 * 1024));
    assert_eq!(page(full.clone()).len(), 6);
    full.last_mut().unwrap().change.push('x');
    assert_eq!(page(full).len(), 5);
}

/// Rejected forgets are recorded once each, the latest last, at most
/// [`MAX_FORGETS_REJECTED`]: past it, the earliest gives way (#1144). Each
/// is of a memory and its words: the same words of another memory, or
/// other words of the same one, aren't.
#[test]
fn rejected_forgets_are_recorded_once_and_bounded() {
    let (_root, scheduler) = store("forgets-rejected");
    let key = MasterKey::generate().unwrap();
    let held = vault(&scheduler, &key).unwrap();
    let rejected = |id: &str, words: &str| forget_rejected(&scheduler, &key, id, words).unwrap();
    record_rejected(&held, "k0", "Their cat is Biscuit.").unwrap();
    assert!(
        rejected("k0", "their  cat is BISCUIT."),
        "spacing and case aside"
    );
    assert!(!rejected("k1", "Their cat is Biscuit."), "another memory");
    assert!(!rejected("k0", "Their cat is Pepper."), "other words");
    record_rejected(&held, "k0", "Their cat is Biscuit.").unwrap();
    let all = |vault: &SealedVault<'_>| -> Vec<String> {
        read_json(vault, FORGETS_REJECTED)
            .unwrap()
            .unwrap_or_default()
    };
    assert_eq!(all(&held).len(), 1, "once");
    for n in 1..=MAX_FORGETS_REJECTED {
        record_rejected(&held, &format!("k{n}"), "words").unwrap();
    }
    assert_eq!(all(&held).len(), MAX_FORGETS_REJECTED);
    assert!(
        !rejected("k0", "Their cat is Biscuit."),
        "the earliest gave way"
    );
    assert!(rejected("k1", "words"));
    assert!(rejected(&format!("k{MAX_FORGETS_REJECTED}"), "words"));
    // Recorded again, one moves to the latest, and isn't the next to go.
    record_rejected(&held, "k1", "words").unwrap();
    record_rejected(&held, "k-new", "words").unwrap();
    assert!(rejected("k1", "words"));
    assert!(!rejected("k2", "words"));
}

/// A forget the owner rejected isn't queued (#1144), checked under the
/// lock a rejection is recorded under: one rejected while a run was
/// asking it isn't queued after. Another memory's forget is.
#[test]
fn a_rejected_forget_is_refused_as_it_is_queued() {
    let (_root, scheduler) = store("forget-queued");
    let key = MasterKey::generate().unwrap();
    record_rejected(
        &vault(&scheduler, &key).unwrap(),
        "k0",
        "Their cat is Biscuit.",
    )
    .unwrap();
    let evidence = evidence();
    let forget = |id: &str, words: &str| {
        let detail = serde_json::json!({"id": id, "content": words});
        propose_with(
            &scheduler,
            &key,
            &Proposal {
                proposed_by: "chat",
                kind: ReviewKind::Forget,
                target: Some("memory:k0"),
                change: words,
                why: "asked",
                evidence: &evidence,
            },
            Some(&detail),
            at(T0),
        )
        .unwrap()
    };
    assert!(matches!(
        forget("k0", "Their cat is Biscuit."),
        Proposed::Refused(FORGET_REJECTED)
    ));
    assert!(list(&scheduler, &key).unwrap().is_empty(), "nothing queued");
    assert!(matches!(
        forget("k1", "Their cat is Biscuit."),
        Proposed::Queued(_)
    ));
}

/// Only a rejected forget is recorded (#1144): an approved one, or a
/// rejected item of another kind, isn't.
#[test]
fn only_a_rejected_forget_is_recorded() {
    let (_root, scheduler) = store("forget-decided");
    let key = MasterKey::generate().unwrap();
    let evidence = evidence();
    let queue = |kind: ReviewKind, id: &str| {
        let detail = serde_json::json!({"id": id, "content": "Their cat is Biscuit."});
        let Proposed::Queued(item) = propose_with(
            &scheduler,
            &key,
            &Proposal {
                proposed_by: "chat",
                kind,
                target: Some("memory:k0"),
                change: "Their cat is Biscuit.",
                why: "asked",
                evidence: &evidence,
            },
            Some(&detail),
            at(T0),
        )
        .unwrap() else {
            unreachable!("queued");
        };
        item
    };
    let rejected =
        |id: &str| forget_rejected(&scheduler, &key, id, "Their cat is Biscuit.").unwrap();
    let approved = queue(ReviewKind::Forget, "k-approved");
    decide(&scheduler, &key, &approved, true, at(T0)).unwrap();
    assert!(!rejected("k-approved"), "approved");
    let other = queue(ReviewKind::Replace, "k-other");
    decide(&scheduler, &key, &other, false, at(T0)).unwrap();
    assert!(!rejected("k-other"), "another kind");
    let no = queue(ReviewKind::Forget, "k-no");
    decide(&scheduler, &key, &no, false, at(T0)).unwrap();
    assert!(rejected("k-no"));
}

/// Of a chat that's deleted, what it asked to be remembered or forgotten goes
/// while it waits, and nothing else does: not what the owner decided, nor
/// another chat's, nor a run's, nor another kind that cites the same chat. No
/// entry of what went is left, nor of one a stop had half removed.
#[test]
fn a_deleted_chat_takes_only_what_it_asked_and_still_waits() {
    use ReviewKind::{Forget, Remember, Unresolved};
    let (root, scheduler) = store("chat-goes");
    let key = running(&with(&scheduler), &MasterKey::generate().unwrap());
    let asked_of = std::cell::Cell::new(0);
    let asks = |kind, cited: &[&str]| {
        let cited: Vec<String> = cited.iter().map(|one| (*one).to_owned()).collect();
        let asked = Proposal {
            kind,
            ..proposal("tea", &cited)
        };
        // Each of a memory of its own.
        asked_of.set(asked_of.get() + 1);
        let detail = serde_json::json!({ "id": format!("m{}", asked_of.get()), "content": "tea" });
        queued(propose_with(&scheduler, &key, &asked, Some(&detail), at(T0)).unwrap())
    };
    let in_a = ["run:r", "chat:a"];
    let (kept, forgets) = (asks(Remember, &in_a), asks(Forget, &in_a));
    let half = asks(Remember, &in_a);
    let stays = [
        asks(Unresolved, &in_a),
        asks(Remember, &["run:r", "chat:b"]),
        asks(Forget, &["run:r"]),
        asks(Remember, &["chat:ab"]),
        // It says nothing of who asked.
        asks(Remember, &["message:c1/m1"]),
        asks(Remember, &in_a),
        asks(Forget, &in_a),
    ];
    let [.., yes, no] = &stays;
    for (id, approve) in [(yes, true), (no, false)] {
        let decided = decide(&scheduler, &key, id, approve, at(T0 + 1)).unwrap();
        assert!(matches!(decided, ReviewResult::Decided { .. }));
    }
    let files = || -> Vec<String> {
        std::fs::read_dir(&root.0)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    let half_file = files()
        .into_iter()
        .find(|name| name.contains(&half) && !name.contains("detail"));
    std::fs::remove_file(root.0.join(half_file.unwrap())).unwrap();
    let cites = || -> Vec<(String, Vec<String>)> {
        let mut items = list(&scheduler, &key).unwrap();
        items.retain(|item| stays.contains(&item.item_id));
        items
            .into_iter()
            .map(|item| (item.item_id, item.evidence))
            .collect()
    };
    let before = cites();
    let_go_of_chat(&scheduler, &key, "a").unwrap();
    assert!(cites() == before, "what stays cites something else now");

    let ids: Vec<String> = list(&scheduler, &key)
        .unwrap()
        .into_iter()
        .rev()
        .map(|item| item.item_id)
        .collect();
    assert_eq!(ids, stays);
    for gone in [&kept, &forgets, &half] {
        assert!(files().iter().all(|name| !name.contains(gone.as_str())));
        assert_eq!(detail(&scheduler, &key, gone).unwrap(), None);
    }
    for id in &stays {
        assert!(detail(&scheduler, &key, id).unwrap().is_some());
    }
    let index: Vec<String> = read_json(&vault(&scheduler, &key).unwrap(), INDEX)
        .unwrap()
        .unwrap();
    assert_eq!(index, stays);
    // Once more there's nothing to take, so nothing is written.
    let as_written = || std::fs::read(root.0.join(INDEX)).unwrap();
    let before = as_written();
    let_go_of_chat(&scheduler, &key, "a").unwrap();
    assert!(as_written() == before, "the list was written for nothing");
    // With scheduling off there's no page, and none is made.
    let_go_of_chat(&SchedulerConfig::disabled(), &key, "a").unwrap();
}

/// What says a memory the owner forgot: each ask to remember it goes, waiting
/// or decided, and each forget of it they decided. A forget that waits goes
/// with its memory alone, whatever it says. What a loop asks of another kind
/// and what says something else stay. Only the asks to remember it that waited
/// are counted, and one that can't be read stays and is told of.
#[test]
fn what_says_a_forgotten_memory_goes_from_the_page() {
    use ReviewKind::{Forget, Remember, Unresolved};
    let (root, scheduler) = store("says-goes");
    let key = running(&with(&scheduler), &MasterKey::generate().unwrap());
    let asked_of = std::cell::Cell::new(0_u32);
    let asks = |kind, words: &str| {
        let cited = [String::from("chat:a")];
        asked_of.set(asked_of.get() + 1);
        let id = format!("m{}", asked_of.get());
        let target = format!("memory:{id}");
        let asked = Proposal {
            kind,
            target: Some(&target),
            ..proposal(words, &cited)
        };
        let detail = serde_json::json!({ "id": id, "content": words });
        queued(propose_with(&scheduler, &key, &asked, Some(&detail), at(T0)).unwrap())
    };
    let decides = |id: &str, approve| {
        let decided = decide(&scheduler, &key, id, approve, at(T0 + 1)).unwrap();
        assert!(matches!(decided, ReviewResult::Decided { .. }));
    };
    let goes = [
        asks(Remember, "tea"),
        asks(Remember, "tea"),
        asks(Remember, "tea"),
        asks(Forget, "tea"),
        asks(Forget, "the owner's drink"),
    ];
    let [_, _, yes, forgot, _] = &goes;
    decides(yes, true);
    decides(forgot, true);
    let stays = [
        asks(Forget, "tea"),
        asks(Unresolved, "tea"),
        asks(Remember, "milk"),
    ];
    let is_tea = |text: &str| text == "tea";
    let let_go =
        || let_go_of_what_says(&scheduler, &key, &is_tea, &is_tea, &|id| id == "m5").unwrap();
    let two = LetGo {
        waited: 2,
        ..LetGo::default()
    };
    assert_eq!(let_go(), two);
    let mut left = list(&scheduler, &key).unwrap();
    left.reverse();
    let left: Vec<String> = left.into_iter().map(|item| item.item_id).collect();
    assert!(left == stays, "the wrong items are left");
    for id in &goes {
        assert!(detail(&scheduler, &key, id).unwrap().is_none());
    }
    // Once more there's nothing to take.
    assert_eq!(let_go(), LetGo::default());
    // With one that can't be read, the rest goes, and it says so.
    let last = asks(Remember, "tea");
    let [.., milk] = &stays;
    let file = std::fs::read_dir(&root.0)
        .unwrap()
        .map(|file| file.unwrap().path())
        .find(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.contains(milk.as_str()) && !name.contains("detail")
        });
    std::fs::write(file.unwrap(), b"unread").unwrap();
    let one = LetGo {
        waited: 1,
        unread: true,
        ..LetGo::default()
    };
    assert_eq!(let_go(), one);
    assert!(detail(&scheduler, &key, &last).unwrap().is_none());
    // With scheduling off there's no page.
    let off = SchedulerConfig::disabled();
    let off = let_go_of_what_says(&off, &key, &is_tea, &is_tea, &|_| true).unwrap();
    assert_eq!(off, LetGo::default());
}

/// An item that can't be read holds up nothing else of a deleted chat's: it
/// keeps its place, and the log names it by its id alone.
#[test]
fn an_item_that_cant_be_read_is_left_and_the_rest_goes() {
    let (root, scheduler) = store("chat-goes-damaged");
    let key = running(&with(&scheduler), &MasterKey::generate().unwrap());
    let asks = |words: &str, chat: &str| {
        let cited = [format!("chat:{chat}")];
        let asked = Proposal {
            kind: ReviewKind::Remember,
            ..proposal(words, &cited)
        };
        queued(propose(&scheduler, &key, &asked, at(T0)).unwrap())
    };
    let first = asks("tea", "a");
    let damaged = asks("a private thing", "b");
    let last = asks("milk", "a");
    let files = || -> Vec<String> {
        std::fs::read_dir(&root.0)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    let at_disk = |id: &str| files().into_iter().find(|name| name.contains(id));
    let spoilt = root.0.join(at_disk(&damaged).unwrap());
    std::fs::write(&spoilt, b"unread").unwrap();
    let logged = crate::test_log::captured(|| {
        let_go_of_chat(&scheduler, &key, "a").unwrap();
    });
    assert!(at_disk(&first).is_none() && at_disk(&last).is_none());
    assert_eq!(std::fs::read(&spoilt).unwrap(), b"unread");
    let index: Vec<String> = read_json(&vault(&scheduler, &key).unwrap(), INDEX)
        .unwrap()
        .unwrap();
    assert!(
        index == [damaged.clone()],
        "the damaged item's place is lost"
    );
    assert!(logged.contains(&damaged), "the log doesn't name the item");
    assert!(!logged.contains("private"), "the log has its words");
    // One that can't be looked at for now is tried again.
    std::fs::remove_file(&spoilt).unwrap();
    std::fs::create_dir(&spoilt).unwrap();
    assert!(let_go_of_chat(&scheduler, &key, "a").is_err());
}

/// An index that can't be read holds up no deleted chat, now or later, and
/// nothing's changed by it: once it's whole again, so is the page.
#[test]
fn an_index_that_cant_be_read_holds_up_no_chat_and_loses_nothing() {
    let (root, scheduler) = store("chat-goes-index");
    let key = running(&with(&scheduler), &MasterKey::generate().unwrap());
    for (words, chat) in [("tea", "a"), ("a private thing", "b")] {
        let cited = [format!("chat:{chat}")];
        let asked = Proposal {
            kind: ReviewKind::Remember,
            ..proposal(words, &cited)
        };
        let _item = queued(propose(&scheduler, &key, &asked, at(T0)).unwrap());
    }
    let files = || -> std::collections::BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(&root.0)
            .unwrap()
            .map(|file| file.unwrap())
            .filter(|file| file.file_type().unwrap().is_file())
            .map(|file| {
                let name = file.file_name().into_string().unwrap();
                (name, std::fs::read(file.path()).unwrap())
            })
            .collect()
    };
    let index = root.0.join(INDEX);
    let whole = std::fs::read(&index).unwrap();
    std::fs::write(&index, b"unread").unwrap();
    let before = files();
    let logged = crate::test_log::captured(|| {
        let_go_of_chat(&scheduler, &key, "a").unwrap();
    });
    assert!(files() == before, "something was written or removed");
    assert!(logged.contains("Memory page"), "the log doesn't say so");
    assert!(!logged.contains("private"), "the log has its words");
    // One that can't be looked at for now is tried again.
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    assert!(let_go_of_chat(&scheduler, &key, "a").is_err());
    std::fs::remove_dir(&index).unwrap();
    std::fs::write(&index, whole).unwrap();
    let_go_of_chat(&scheduler, &key, "a").unwrap();
    let left = list(&scheduler, &key).unwrap();
    let left: Vec<&str> = left.iter().map(|item| item.change.as_str()).collect();
    assert!(left == ["a private thing"], "the wrong items are left");
}

/// Who asked is read from an item's handles as they were written: a chat's
/// run is the one right before it, and any other is a background run's own.
/// An item from before there was more than one asker has its one.
#[test]
fn who_asked_is_read_back_from_the_handles() {
    let from = |run: Option<&str>, chat: Option<&str>| ProposedIn {
        run: run.map(str::to_owned),
        chat: chat.map(str::to_owned),
    };
    let old = ["run:r", "chat:a"].map(String::from);
    assert_eq!(askers(&old), [from(Some("r"), Some("a"))]);
    assert_eq!(askers(&evidence()), []);
    let all = [
        from(Some("r"), Some("a")),
        from(Some("s"), None),
        from(Some("t"), Some("local")),
    ];
    let handles = asked_by(&all);
    assert_eq!(
        handles,
        ["run:r", "chat:a", "run:s", "run:t", "chat:local"].map(String::from)
    );
    assert_eq!(askers(&handles), all);
    let chat_alone = [String::from("chat:a"), String::from("chat:b")];
    assert_eq!(
        askers(&chat_alone),
        [from(None, Some("a")), from(None, Some("b"))]
    );
}

/// What several asked goes with the last of them alone, each noted once: a
/// background run's asking stays whichever chats go. One decided, or gone, is
/// joined by no one.
#[test]
fn what_several_asked_goes_with_the_last_of_them() {
    let (_root, scheduler) = store("several");
    let key = running(&with(&scheduler), &MasterKey::generate().unwrap());
    let from = |run: &str, chat: Option<&str>| ProposedIn {
        run: Some(run.to_owned()),
        chat: chat.map(str::to_owned),
    };
    let asks = |change: &str| {
        let cited = asked_by(&[from("r", Some("a"))]);
        let asked = Proposal {
            kind: ReviewKind::Remember,
            ..proposal(change, &cited)
        };
        queued(propose(&scheduler, &key, &asked, at(T0)).unwrap())
    };
    let joins = |id: &str, from: &ProposedIn| also_asked(&scheduler, &key, id, from).unwrap();
    let left = || -> Vec<(String, String)> {
        let items = list(&scheduler, &key).unwrap().into_iter();
        items
            .map(|item| (item.change, item.evidence.join(" ")))
            .collect()
    };
    let (both, run, alone) = (asks("both"), asks("run"), asks("alone"));
    for run in ["s", "again"] {
        assert!(joins(&both, &from(run, Some("b"))));
    }
    for id in ["t", "later"] {
        assert!(joins(&run, &from(id, None)));
    }
    assert!(joins(&alone, &from("r", Some("a"))));
    let is = |change: &str, by: &str| (change.to_owned(), by.to_owned());
    assert_eq!(
        left(),
        [
            is("alone", "run:r chat:a"),
            is("run", "run:r chat:a run:t"),
            is("both", "run:r chat:a run:s chat:b"),
        ]
    );
    let_go_of_chat(&scheduler, &key, "a").unwrap();
    assert_eq!(left(), [is("run", "run:t"), is("both", "run:s chat:b")]);
    let_go_of_chat(&scheduler, &key, "b").unwrap();
    assert_eq!(left(), [is("run", "run:t")]);
    assert!(!joins(&both, &from("u", Some("c"))), "it's gone");
    decide(&scheduler, &key, &run, true, at(T0 + 1)).unwrap();
    assert!(!joins(&run, &from("u", Some("c"))), "it's decided");
    assert_eq!(left(), [is("run", "run:t")]);
}

/// A tidy of the page, waiting or decided, stays when one of the memories it
/// proposes is forgotten, with nothing of that one's words. Those still kept are
/// shown, though they say the same: a press there forgets them. It's no ask to
/// remember it, so none is counted.
#[test]
fn a_tidy_says_nothing_of_a_forgotten_memory() {
    let (_root, scheduler) = store("tidy-goes");
    let key = running(&with(&scheduler), &MasterKey::generate().unwrap());
    let cited = [String::from("memory:x")];
    let proposes = |of: &str| {
        let shown = [("gone", "tea"), ("same", "tea"), ("more", "milk in tea")];
        let candidates = shown.map(|(id, words)| TidyCandidate {
            memory: format!("user/{of}-{id}"),
            words: words.to_owned(),
            why: hatchling_core::ui::TidyWhy::Duplicate,
            choice: None,
        });
        let asked = Proposal {
            kind: ReviewKind::Tidy,
            target: None,
            ..proposal(of, &cited)
        };
        let detail = serde_json::json!({});
        let put = propose_tidy(&scheduler, &key, &asked, candidates.into(), &detail, at(T0));
        queued(put.unwrap())
    };
    let decided = proposes("decided");
    let choices = [TidyChoice::Kept; 3];
    let exist = ["gone", "same", "more"].map(|id| format!("user/decided-{id}"));
    let exist = std::collections::BTreeSet::from(exist);
    let choice = record_tidy(&scheduler, &key, &decided, &choices, &exist, at(T0 + 1));
    assert!(matches!(choice.unwrap(), ReviewResult::Decided { .. }));
    let _waits = proposes("waits");
    let shown = || -> Vec<(bool, Vec<String>)> {
        let items = list(&scheduler, &key).unwrap().into_iter();
        items
            .map(|item| {
                let words = item.candidates.into_iter().map(|one| one.words);
                (item.state == ReviewState::Waiting, words.collect())
            })
            .collect()
    };
    let is_tea = |text: &str| text.contains("tea");
    let never = |_: &str| false;
    let is_gone = |id: &str| id.ends_with("-gone");
    let went = let_go_of_what_says(&scheduler, &key, &never, &is_tea, &is_gone).unwrap();
    assert_eq!(went, LetGo::default());
    let left = [crate::decisions::FORGOTTEN_SINCE, "tea", "milk in tea"];
    let left = left.map(String::from).to_vec();
    let left = [(true, left.clone()), (false, left)];
    assert!(shown() == left, "the wrong words are left");
}
