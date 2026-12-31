use hatchling_core::conversation::ChatExchange;
use hatchling_memory::{KeptBy, MemoryId};
use hatchling_vault::MasterKey;
use serde_json::json;

use super::*;
use crate::memory_answered::Made;
use crate::memory_keep::RECALL_TAG;
use crate::memory_loop::{Facts, judge};
use crate::memory_proposal::Asked;

/// A run where the agent has no ideas.
static NO_IDEAS: crate::idea_words::Ideas = crate::idea_words::Ideas::none();

/// A run of which nothing is known that a lasting wish is held to.
static NO_WISHES: crate::memory_wish::Wishes = crate::memory_wish::Wishes::none();

/// The loop's run, as apply records it.
const RUN: &str = "run-loop";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A broker with a memory store, a schedule store and a review queue in a
/// scratch directory.
fn broker(name: &str) -> (Config, std::path::PathBuf, MasterKey) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-apply-{name}-{}",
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

/// Keeps `words` of `kind` automatically, as a chat's run would: its id.
fn kept(config: &Config, words: &str, kind: &str) -> String {
    let reasons = matches!(kind, "guidance" | "work");
    let asked = Asked {
        content: words,
        kind: Some(kind),
        why: reasons.then_some("They said so."),
        how_to_apply: reasons.then_some("When it comes up."),
        description: None,
        check_by: None,
        absence: false,
        supersedes: None,
    };
    let proposal = crate::memory_proposal::check(&asked, now()).unwrap();
    let record = KeptRecord::automatic(
        Some(String::from("run-chat")),
        Some(String::from("local")),
        now(),
    );
    match crate::memory_keep::keep_as(
        config,
        &proposal,
        record,
        i64::try_from(now()).unwrap(),
        None,
    )
    .unwrap()
    {
        Keeping::Kept { id } => id.to_string(),
        // Not kept as new: a test asserting on it fails on the empty id.
        Keeping::Already | Keeping::Replaced { .. } | Keeping::Corrected { .. } => String::new(),
    }
}

/// Keeps `words` as `id`, as a version from before records did.
#[allow(
    clippy::redundant_pub_crate,
    reason = "a test helper read by the night tests too; `pub` would trip `unreachable_pub`"
)]
pub(crate) fn kept_before_records(config: &Config, id: &str, words: &str) {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    let tags = [
        RECALL_TAG.parse().unwrap(),
        hatchling_memory::LEGACY_APPROVED_TAG.parse().unwrap(),
    ];
    let keeps = hatchling_memory::RetentionPolicy::Keep;
    store
        .write(
            &principal,
            &MemoryScope::User,
            &id.parse().unwrap(),
            words,
            &tags,
            keeps,
            5,
        )
        .unwrap();
}

/// The memory `id` as the store holds it now.
fn held(config: &Config, id: &str) -> MemoryItem {
    let (principal, store) = crate::memory_keep::open(config).unwrap();
    store
        .recall(
            &principal,
            &MemoryScope::User,
            &id.parse::<MemoryId>().unwrap(),
            now(),
        )
        .unwrap()
        .unwrap()
}

/// The words the agent recalls now.
fn recalled_words(config: &Config) -> Vec<String> {
    let mut words: Vec<String> = crate::memory_keep::recalled(config, now())
        .unwrap()
        .into_iter()
        .map(|(_, item)| item.content)
        .collect();
    words.sort();
    words
}

/// One exchange in which the owner said `said`.
fn owner_said(said: &str) -> Vec<(u64, ChatExchange)> {
    vec![(
        1,
        ChatExchange {
            user: said.to_owned(),
            assistant: String::from("Noted."),
        },
    )]
}

/// A run's claims, checked and judged on a snapshot taken now.
struct Judging {
    snapshot: Snapshot,
    given: Given,
    judged: Vec<Judged>,
}

fn judging(
    config: &Config,
    exchanges: &[(u64, ChatExchange)],
    claims: &serde_json::Value,
    tainted: bool,
) -> Judging {
    judging_curated(config, exchanges, claims, tainted, None)
}

/// [`judging`], the owner having last curated their memory before
/// exchange `curated_before` (#866).
fn judging_curated(
    config: &Config,
    exchanges: &[(u64, ChatExchange)],
    claims: &serde_json::Value,
    tainted: bool,
    curated_before: Option<u64>,
) -> Judging {
    let memories = crate::memory_keep::recalled(config, now()).unwrap();
    let (snapshot, given) = crate::memory_loop::snapshot(&memories, "chat", exchanges);
    let checked =
        hatchling_core::memory_loop::check(&json!({ "claims": claims }).to_string(), &snapshot)
            .unwrap();
    let judged = {
        let facts = Facts {
            given: &given,
            tainted,
            keeps_left: 20,
            now: now(),
            holds_secret: &|_: &str| false,
            refused: &|_: &crate::memory_proposal::Checked| false,
            curated_before,
            read_before: None,
            described: &[],
            holds_others: false,
            ideas: Some(&NO_IDEAS),
            before: crate::memory_loop::Before::default(),
            wishes: &NO_WISHES,
        };
        judge(checked, &[], &snapshot, &facts)
    };
    Judging {
        snapshot,
        given,
        judged,
    }
}

fn applied(config: &Config, key: &MasterKey, judging: &Judging) -> Applied {
    apply(
        config,
        key,
        &judging.judged,
        &judging.snapshot,
        &judging.given,
        RUN,
        now(),
    )
}

fn handle(id: &str) -> String {
    format!("memory:user/{id}")
}

#[test]
fn a_merge_keeps_one_duplicates_words_and_retires_the_rest_into_it() {
    let (config, dir, key) = broker("merge");
    let first = kept(&config, "Pepper is a cat.", "owner");
    let second = kept(&config, "Pepper is a cat, a tabby.", "owner");
    let claims = json!([{"claim": "merge", "memories": [handle(&first), handle(&second)], "keep": handle(&second),
                         "cites": [{"handle": handle(&first)}, {"handle": handle(&second)}]}]);
    let counts = applied(&config, &key, &judging(&config, &[], &claims, false));
    let words = recalled_words(&config);
    let kept_one = held(&config, &second);
    let retired = held(&config, &first);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            merged: 1,
            ..Applied::default()
        }
    );
    assert_eq!(words, ["Pepper is a cat, a tabby."]);
    assert_eq!(kept_one.content, "Pepper is a cat, a tabby.");
    assert_eq!(
        kept_one.record.unwrap().merged,
        [first.parse::<MemoryId>().unwrap()]
    );
    assert_eq!(
        retired.content, "Pepper is a cat.",
        "retired, never removed"
    );
    assert!(
        retired
            .tags
            .iter()
            .any(|tag| tag.as_str() == SUPERSEDED_TAG)
    );
    assert!(!retired.tags.iter().any(|tag| tag.as_str() == RECALL_TAG));
}

/// One from before records has none to change, however often it's tried: that's
/// no write that failed, or its window would be read again each night (#1539).
#[test]
fn a_memory_from_before_records_is_passed_over_as_stale() {
    let (config, dir, key) = broker("no-record");
    kept_before_records(&config, "first", "Pepper is a cat.");
    kept_before_records(&config, "second", "Pepper is a cat, a tabby.");
    let merge = json!([{"claim": "merge", "memories": [handle("first"), handle("second")], "keep": handle("second"),
                        "cites": [{"handle": handle("first")}, {"handle": handle("second")}]}]);
    let check = json!([{"claim": "check", "memory": handle("second"), "why": "It's old.", "cites": [{"handle": handle("second")}]}]);
    for claims in [merge, check] {
        let counts = applied(&config, &key, &judging(&config, &[], &claims, false));
        assert_eq!((counts.stale, counts.failed), (1, 0));
        assert!(!counts.came_to_nothing());
    }
    assert_eq!(recalled_words(&config).len(), 2, "both stay");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A project's memory isn't the loop's to correct: what the owner said of it is
/// read again, not passed over (#1539). Asking about it is, as no words of
/// theirs go with it.
#[test]
fn a_correction_of_a_projects_memory_leaves_the_words_to_read_again() {
    let (config, dir, key) = broker("project");
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    store
        .write(
            &principal,
            &crate::memory_ops::bind_scope("project", &principal).unwrap(),
            &"note".parse().unwrap(),
            "The project uses npm.",
            &[RECALL_TAG.parse().unwrap()],
            hatchling_memory::RetentionPolicy::Keep,
            5,
        )
        .unwrap();
    let exchanges = owner_said("The project uses pnpm now.");
    let note = "memory:project/note";
    let correct = json!([{"claim": "correct", "memory": note, "words": "The project uses pnpm now.",
                          "cites": [{"handle": "message:chat/1-owner", "quote": "The project uses pnpm now."}]}]);
    let counts = applied(
        &config,
        &key,
        &judging(&config, &exchanges, &correct, false),
    );
    assert_eq!((counts.stale, counts.failed, counts.wrote()), (0, 1, 0));
    assert_eq!(counted_read(Some(1), &counts), None, "read again");
    let check = json!([{"claim": "check", "memory": note, "why": "It's old.", "cites": [{"handle": note}]}]);
    let counts = applied(&config, &key, &judging(&config, &[], &check, false));
    assert_eq!((counts.stale, counts.failed), (1, 0));
    assert_eq!(recalled_words(&config), ["The project uses npm."]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_target_that_changed_since_the_snapshot_is_skipped_as_stale() {
    let (config, dir, key) = broker("stale");
    let first = kept(&config, "Pepper is a cat.", "owner");
    let second = kept(&config, "Pepper is a cat, a tabby.", "owner");
    let merge = json!([{"claim": "merge", "memories": [handle(&first), handle(&second)], "keep": handle(&second),
                        "cites": [{"handle": handle(&first)}]}]);
    let check = json!([{"claim": "check", "memory": handle(&second), "why": "It's old.", "cites": [{"handle": handle(&second)}]}]);
    let merging = judging(&config, &[], &merge, false);
    let checking = judging(&config, &[], &check, false);
    // The owner confirms one meanwhile: its record changes.
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let as_held = held(&config, &second);
    let record = as_held.record.clone().unwrap();
    assert_eq!(
        store
            .rerecord(
                &principal,
                &MemoryScope::User,
                &as_held,
                KeptRecord {
                    confirmed_at_secs: record.confirmed_at_secs + 1,
                    ..record
                },
            )
            .unwrap(),
        Rewrite::Done
    );
    let counts = [
        applied(&config, &key, &merging),
        applied(&config, &key, &checking),
    ];
    let words = recalled_words(&config);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        [Applied {
            stale: 1,
            ..Applied::default()
        }; 2]
    );
    assert_eq!(
        words,
        ["Pepper is a cat, a tabby.", "Pepper is a cat."],
        "nothing changed"
    );
}

#[test]
fn a_correction_or_a_keep_is_kept_by_the_loops_run_and_a_check_is_due_now() {
    let (config, dir, key) = broker("writes");
    let build = kept(&config, "The build runs on the sandbox.", "work");
    let old = kept(&config, "The owner works from Leeds.", "owner");
    let exchanges = owner_said("We moved the build to CI. My dog is called Rook.");
    let quote = |words: &str| json!([{"handle": "message:chat/1-owner", "quote": words}]);
    let claims = json!([
        {"claim": "correct", "memory": handle(&build), "words": "The build runs on CI.", "cites": quote("We moved the build to CI.")},
        {"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner", "cites": quote("My dog is called Rook.")},
        {"claim": "check", "memory": handle(&old), "why": "It's from\u{7}\n  a while ago.", "cites": [{"handle": handle(&old)}]},
    ]);
    let counts = applied(&config, &key, &judging(&config, &exchanges, &claims, false));
    let words = recalled_words(&config);
    let corrected = held(&config, &build);
    let asked = held(&config, &old);
    let new: Vec<MemoryItem> = crate::memory_keep::recalled(&config, now())
        .unwrap()
        .into_iter()
        .map(|(_, item)| item)
        .filter(|item| item.id.as_str() != old)
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            corrected: 1,
            kept: 1,
            asked: 1,
            ..Applied::default()
        }
    );
    assert_eq!(
        words,
        [
            "The build runs on CI.",
            "The owner has a dog called Rook.",
            "The owner works from Leeds."
        ]
    );
    assert!(
        corrected
            .tags
            .iter()
            .any(|tag| tag.as_str() == SUPERSEDED_TAG)
    );
    for item in &new {
        let record = item.record.as_ref().unwrap();
        assert_eq!(record.kept_by, KeptBy::Automatic, "{}", item.content);
        // Marked as the loop's, so the memory map counts it so (WO-062).
        assert_eq!(
            (record.run.clone(), record.chat.as_deref()),
            (Some(crate::memory_keep::by_loop(RUN)), None)
        );
    }
    assert!(
        new.iter()
            .any(|item| item.record.as_ref().unwrap().supersedes == Some(build.parse().unwrap()))
    );
    let record = asked.record.unwrap();
    assert_eq!(
        record.check_by,
        Some(hatchling_memory::utc_day(now() - 86_400))
    );
    // #857: the record says the loop asked, and why, as the page shows it.
    assert_eq!(record.loop_asked.as_deref(), Some("It's from a while ago."));
}

/// #802: the loop's correction to words kept already, as another memory,
/// still retires what it corrects, counted as corrected, and that memory's
/// record names it.
#[test]
fn a_loops_correction_already_kept_still_retires_what_it_corrects() {
    let (config, dir, key) = broker("corrected-already");
    let build = kept(&config, "The build runs on the sandbox.", "work");
    let ci = kept(&config, "The build runs on CI.", "work");
    let exchanges = owner_said("We moved the build to CI.");
    let claims = json!([
        {"claim": "correct", "memory": handle(&build), "words": "The build runs on CI.",
         "cites": [{"handle": "message:chat/1-owner", "quote": "We moved the build to CI."}]},
    ]);
    let counts = applied(&config, &key, &judging(&config, &exchanges, &claims, false));
    let words = recalled_words(&config);
    let corrected = held(&config, &build);
    let kept_already = held(&config, &ci);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            corrected: 1,
            ..Applied::default()
        }
    );
    assert_eq!(words, ["The build runs on CI."]);
    assert!(
        corrected
            .tags
            .iter()
            .any(|tag| tag.as_str() == SUPERSEDED_TAG)
    );
    assert_eq!(
        kept_already.record.unwrap().supersedes,
        Some(build.parse().unwrap())
    );
}

/// #795: the loop's correction retires the memory it corrects only as the
/// loop checked it. One the owner confirmed since stays recalled, whether
/// the correction's words are kept new or were kept already, and the owner
/// is told so; as read now, it's retired.
#[test]
fn a_loops_correction_retires_only_what_it_checked() {
    let (config, dir, _key) = broker("correct-as-read");
    let bath = kept(&config, "They live in Bath.", "owner");
    let checked = held(&config, &bath);
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let record = checked.record.clone().unwrap();
    let confirmed = KeptRecord {
        confirmed_at_secs: record.confirmed_at_secs + 1,
        ..record
    };
    assert_eq!(
        store
            .rerecord(&principal, &MemoryScope::User, &checked, confirmed)
            .unwrap(),
        Rewrite::Done
    );
    let correcting = |words: &str| {
        let asked = Asked {
            content: words,
            kind: Some("owner"),
            why: None,
            how_to_apply: None,
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
        };
        let mut proposal = crate::memory_proposal::check(&asked, now()).unwrap();
        proposal.supersedes = Some(crate::memory_proposal::Replaced {
            id: bath.clone(),
            content: String::from("They live in Bath."),
        });
        proposal
    };
    let at = i64::try_from(now()).unwrap();
    let by_loop = || KeptRecord::automatic(Some(String::from("run-loop")), None, now());
    let keep = |words: &str, as_read: &MemoryItem| {
        crate::memory_keep::keep_as(&config, &correcting(words), by_loop(), at, Some(as_read))
            .unwrap()
    };
    let new = keep("They moved to Leeds.", &checked);
    assert!(
        matches!(
            new,
            Keeping::Replaced {
                retired: Retired::No,
                ..
            }
        ),
        "{new:?}"
    );
    kept(&config, "They moved to York.", "owner");
    let already = keep("They moved to York.", &checked);
    assert_eq!(became(&already), Some(Retired::No));
    assert_eq!(
        crate::memory_keep::said(config.memory.place(), "They moved to York.", &already),
        "Already remembered: “They moved to York.” What it corrects wasn't retired: it had changed or been forgotten meanwhile, or this memory was kept before Hatchling noted what replaces what. If it's still on your Memory page and out of date, forget it there."
    );
    assert!(recalled_words(&config).contains(&String::from("They live in Bath.")));
    let as_read_now = held(&config, &bath);
    let retired = keep("They moved to York.", &as_read_now);
    assert_eq!(became(&retired), Some(Retired::Yes));
    assert!(!recalled_words(&config).contains(&String::from("They live in Bath.")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #795: a merge that couldn't retire some memories takes them out of what
/// its kept memory's record says it merged, as the memory is now: the
/// owner's change since stays, and the record names only those retired.
/// All retired, it merged; one that couldn't be, it failed.
#[test]
fn a_merges_record_names_only_those_retired_though_the_owner_changed_it() {
    let (config, dir, key) = broker("unname");
    let [a, b, c] = ["They cycle to work.", "They ride to work.", "They bike in."]
        .map(|words| kept(&config, words, "owner"));
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let id = |raw: &str| raw.parse::<MemoryId>().unwrap();
    let first = held(&config, &a);
    let record = first.record.clone().unwrap();
    let confirmed_at = record.confirmed_at_secs + 1;
    // As the merge wrote it, then confirmed by the owner.
    let naming_all = KeptRecord {
        merged: vec![id(&b), id(&c)],
        confirmed_at_secs: confirmed_at,
        ..record
    };
    assert_eq!(
        store
            .rerecord(&principal, &MemoryScope::User, &first, naming_all)
            .unwrap(),
        Rewrite::Done
    );
    let writer = Writer {
        config: &config,
        key: &key,
        principal,
        store,
        run: "run-loop",
        now: now(),
        automatic: true,
    };
    let rest = || vec![id(&b), id(&c)];
    assert_eq!(writer.settled(&id(&a), rest(), &rest(), false), Did::Merged);
    assert_eq!(
        held(&config, &a).record.unwrap().merged,
        rest(),
        "as it was"
    );
    assert_eq!(
        writer.settled(&id(&a), rest(), &[id(&b)], false),
        Did::Stale
    );
    let now_record = held(&config, &a).record.unwrap();
    assert_eq!(now_record.merged, [id(&b)]);
    assert_eq!(now_record.confirmed_at_secs, confirmed_at, "the owner's");
    assert_eq!(
        writer.settled(&id(&a), rest(), &[id(&b)], true),
        Did::Failed
    );
    // Gone meanwhile, there's nothing to name it.
    assert!(
        writer
            .store
            .remove(&writer.principal, &MemoryScope::User, &id(&a))
            .unwrap()
    );
    assert!(writer.unname(&id(&a), &[id(&c)]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #802: a correction whose words its own memory says already, naming
/// that memory, retires nothing: it's kept once, and still recalled.
#[test]
fn a_correction_naming_the_memory_that_says_it_retires_nothing() {
    let (config, dir, _key) = broker("corrects-itself");
    let words = "They live in Bath.";
    let bath = kept(&config, words, "owner");
    let asked = Asked {
        content: words,
        kind: Some("owner"),
        why: None,
        how_to_apply: None,
        description: None,
        check_by: None,
        absence: false,
        supersedes: None,
    };
    let mut proposal = crate::memory_proposal::check(&asked, now()).unwrap();
    proposal.supersedes = Some(crate::memory_proposal::Replaced {
        id: bath,
        content: String::from(words),
    });
    let record = KeptRecord::automatic(Some(String::from("run-loop")), None, now());
    let keeping = crate::memory_keep::keep_as(
        &config,
        &proposal,
        record,
        i64::try_from(now()).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(keeping, Keeping::Already);
    assert_eq!(recalled_words(&config), [words]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// #857: the loop's reason, as the owner's page shows it: each run of
/// spaces and control characters one space, cut to a reason's bound at a
/// character's edge.
#[test]
fn the_loops_reason_is_shown_as_a_reason_is_held() {
    assert_eq!(
        reason_shown("  It's\u{1b}[31m old\r\n\tnow. "),
        "It's [31m old now."
    );
    let max = crate::memory_proposal::MAX_REASON_BYTES;
    let at = "y".repeat(max);
    assert_eq!(reason_shown(&at), at);
    assert_eq!(reason_shown(&format!("{at}z")), at);
    // A two-byte character that would cross the bound is left out whole.
    let crossing = format!("{}é", "y".repeat(max - 1));
    assert_eq!(reason_shown(&crossing), "y".repeat(max - 1));
    let fits = format!("{}é", "y".repeat(max - 2));
    assert_eq!(reason_shown(&fits), fits);
}

#[test]
fn what_waits_goes_to_the_owners_page_and_a_drop_writes_nothing() {
    let (config, dir, key) = broker("waits");
    let exchanges = owner_said("My dog is called Rook.");
    let claims = json!([
        {"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner",
         "cites": [{"handle": "message:chat/1-owner", "quote": "My dog is called Rook."}]},
        {"claim": "keep", "words": "The owner likes tea.", "kind": "owner",
         "cites": [{"handle": "message:chat/1-agent", "quote": "Noted."}]},
    ]);
    // The conversation read from outside: the keep waits. The drop says
    // why in the log, and never its words (#834).
    let mut counts = Applied::default();
    let logged = crate::test_log::captured(|| {
        counts = applied(&config, &key, &judging(&config, &exchanges, &claims, true));
    });
    assert!(
        logged.contains("the memory loop dropped a claim")
            && logged.contains("claim=\"keep (Owner)\"")
            && logged.contains("reason=NotTheOwners"),
        "{logged}"
    );
    assert!(
        !logged.contains("likes tea") && !logged.contains("Noted"),
        "{logged}"
    );
    let waiting = crate::review_queue::list(&config.scheduler.owners(), &key).unwrap();
    let words = crate::memory_keep::recalled(&config, now()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            waiting: 1,
            dropped: 1,
            reasons: LoopDropped {
                not_theirs: 1,
                ..LoopDropped::default()
            },
            ..Applied::default()
        }
    );
    assert!(words.is_empty(), "nothing kept");
    let changes: Vec<&str> = waiting.iter().map(|item| item.change.as_str()).collect();
    assert_eq!(changes, ["The owner has a dog called Rook."]);
}

#[test]
fn with_no_store_every_write_fails_and_drops_stay_drops() {
    let (config, dir, key) = broker("no-store");
    let exchanges = owner_said("My dog is called Rook.");
    let claims = json!([
        {"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner",
         "cites": [{"handle": "message:chat/1-owner", "quote": "My dog is called Rook."}]},
        {"claim": "keep", "words": "The owner likes tea.", "kind": "owner",
         "cites": [{"handle": "message:chat/1-agent", "quote": "Noted."}]},
    ]);
    let judging = judging(&config, &exchanges, &claims, false);
    let mut none = config;
    none.memory.root = std::path::PathBuf::new();
    let counts = apply(
        &none,
        &key,
        &judging.judged,
        &judging.snapshot,
        &judging.given,
        RUN,
        now(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            failed: 1,
            dropped: 1,
            reasons: LoopDropped {
                not_theirs: 1,
                ..LoopDropped::default()
            },
            ..Applied::default()
        }
    );
}

#[test]
fn the_loop_reads_only_what_is_new_and_all_when_numbers_start_again() {
    let unread_of = |numbers: &[u64], last: Option<u64>, read_to, waiting: &[u64]| {
        let exchanges: Vec<_> = numbers.iter().map(|n| (*n, ())).collect();
        LoopState {
            read_to,
            waiting: waiting.to_vec(),
            ..LoopState::default()
        }
        .of(last)
        .unread(exchanges)
        .into_iter()
        .map(|(n, ())| n)
        .collect::<Vec<_>>()
    };
    let unread = |numbers: &[u64], read_to, waiting: &[u64]| {
        unread_of(numbers, numbers.last().copied(), read_to, waiting)
    };
    let none = Vec::<u64>::new();
    assert_eq!(unread(&[3, 4, 5], None, &[]), [3, 4, 5]);
    assert_eq!(unread(&[3, 4, 5, 6, 7], Some(5), &[]), [6, 7]);
    assert_eq!(unread(&[3, 4, 5], Some(5), &[]), none);
    assert_eq!(unread(&[0, 1], Some(5), &[]), [0, 1], "a cleared store");
    assert_eq!(unread(&[], Some(5), &[]), none);
    // Those it passed over are still to read (#806).
    assert_eq!(unread(&[3, 4, 5, 6], Some(5), &[2, 4]), [4, 6]);
    assert_eq!(unread(&[3, 4, 5], Some(5), &[3]), [3]);
    assert_eq!(
        unread_of(&[3], Some(5), Some(5), &[3]),
        [3],
        "all that's left"
    );
    assert_eq!(unread_of(&[3, 4], Some(5), Some(5), &[]), none, "deleted");
    let left = LoopState {
        read_to: Some(5),
        waiting: vec![3],
        ..LoopState::default()
    };
    assert_eq!(left.clone().of(Some(5)), left, "not a cleared store");
    assert_eq!(left.clone().of(None), left, "nor one with none yet");
}

/// What two runs of a night did is added up, each count by itself.
#[test]
fn what_two_runs_did_is_added_up() {
    use hatchling_core::ui::LoopDropped;
    let did = |by: usize| {
        let why = u32::try_from(by).unwrap();
        Applied {
            merged: by,
            corrected: 2 * by,
            kept: 3 * by,
            asked: 4 * by,
            waiting: 5 * by,
            held: 6 * by,
            dropped: 7 * by,
            reasons: LoopDropped {
                not_theirs: why,
                unsaid: 2 * why,
                known: 3 * why,
                refused: 4 * why,
                secret: 5 * why,
                unfit: 6 * why,
                tidying: 7 * why,
            },
            answers: LoopAnswers {
                found: why,
                already_kept: 2 * why,
                only_that_day: 3 * why,
                guess: 4 * why,
                not_theirs: 5 * why,
                nothing: 6 * why,
                again: 7 * why,
                unanswered: 8 * why,
                pasted: 9 * why,
            },
            stale: 8 * by,
            failed: 9 * by,
        }
    };
    assert_eq!(did(3).and(did(4)), did(7));
}

/// WO-081: what a run said nothing of waits as left out, until the night is
/// over. Then it's read once more, and after that it's read, whatever came of
/// it.
#[test]
fn what_was_left_out_is_read_again_once() {
    let missed = |numbers: &[u64]| Made {
        missed: numbers.to_vec(),
        ..Made::default()
    };
    let at = 1_000_000;
    let start = LoopState::default().tonight(at);
    assert_eq!(start.night_from, Some(0));
    let unread = [(3, true), (4, true), (5, false)];
    let nothing = Applied::default();
    let first = start.after(Some(4), &unread, &[5], (nothing, &missed(&[3])), at);
    assert_eq!(first.waiting, [3], "it hasn't come as far as the other");
    assert_eq!(first.left_out, [3]);
    assert!(first.more, "the other part is there to read");
    // The night goes on: it's still left out, and from the same night.
    let going = first.clone().tonight(at + 1);
    assert_eq!(going, first);
    let unread = [(3, false), (5, true)];
    let second = going.after(Some(5), &unread, &[], (nothing, &missed(&[])), at + 1);
    assert_eq!(
        (second.waiting.as_slice(), second.left_out.as_slice()),
        (&[3][..], &[3][..])
    );
    assert!(!second.more, "what was left out isn't more to read");
    // The next night.
    let next = second.tonight(at + 90_000);
    assert_eq!((next.again.as_slice(), next.left_out.len()), (&[3][..], 0));
    assert_eq!(next.night_from, Some(6));
    let read = next.after(
        Some(3),
        &[(3, true)],
        &[],
        (nothing, &missed(&[])),
        at + 90_000,
    );
    assert!(read.waiting.is_empty() && read.again.is_empty() && read.left_out.is_empty());
    assert_eq!(read.read_to, Some(5));
    // A run that read nothing passed over nothing.
    let none = next.after(
        None,
        &[(3, true)],
        &[],
        (nothing, &missed(&[3])),
        at + 90_000,
    );
    assert_eq!((none.again.as_slice(), none.left_out.len()), (&[3][..], 0));
}

/// WO-081: the days of what a night left out add up over its runs, the newest
/// at most, and start again with the next.
#[test]
fn what_a_night_left_out_adds_up() {
    let left = |count: u64, from: u64| Made {
        left: (0..count)
            .map(|n| LoopLeft {
                why: hatchling_core::ui::LoopLeftWhy::Guess,
                at: Some(from + n),
                message: None,
            })
            .collect(),
        ..Made::default()
    };
    let nothing = Applied::default();
    let at = 1_000_000;
    let first =
        LoopState::default().after(Some(1), &[(1, true)], &[2], (nothing, &left(30, 100)), at);
    let second = first.after(
        Some(2),
        &[(2, true)],
        &[],
        (nothing, &left(30, 500)),
        at + 1,
    );
    assert_eq!(second.left.len(), crate::memory_answered::MAX_LEFT);
    assert_eq!(second.left.first().and_then(|left| left.at), Some(120));
    let next = second.after(
        Some(3),
        &[(3, true)],
        &[],
        (nothing, &left(1, 900)),
        at + 90_000,
    );
    assert_eq!(next.left.len(), 1);
}

/// WO-081: what 0.13.0 keeps of a night reads here, and what's kept here reads
/// there: it has these fields, takes others without a word, and drops them.
#[test]
fn the_loops_state_reads_across_versions() {
    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Before {
        #[serde(default)]
        read_to: Option<u64>,
        #[serde(default)]
        waiting: Vec<u64>,
        #[serde(default)]
        last_run: Option<u64>,
    }
    let old = r#"{"read_to": 4, "waiting": [2], "last_run": 7, "applied": {"merged": 1,
        "corrected": 0, "kept": 0, "asked": 0, "waiting": 0, "dropped": 0, "stale": 0, "failed": 0}}"#;
    let read: LoopState = serde_json::from_str(old).unwrap();
    assert_eq!((read.read_to, read.waiting.as_slice()), (Some(4), &[2][..]));
    assert!(read.again.is_empty() && read.left.is_empty() && read.night_from.is_none());
    let kept = LoopState {
        left_out: vec![2],
        again: vec![1],
        night_from: Some(3),
        left: vec![LoopLeft {
            why: hatchling_core::ui::LoopLeftWhy::Guess,
            at: None,
            message: None,
        }],
        ..read
    };
    let there: Before = serde_json::from_slice(&serde_json::to_vec(&kept).unwrap()).unwrap();
    assert_eq!(there.waiting, [2], "it reads it again, as one that waits");
}

/// A damaged record of ideas is known by when it was set aside: the newest
/// exchange there was as the loop first saw it stays, until another is set
/// aside, or there's none.
#[test]
fn a_damaged_record_is_seen_once() {
    let seen = |when, to| Some(Lost { when, to });
    let start = LoopState {
        read_to: Some(4),
        ..LoopState::default()
    };
    let first = start.clone().beside(Some((9, 1)), Some(6));
    assert_eq!(first.lost, seen((9, 1), 6));
    let later = first.after(
        Some(5),
        &[(5, true)],
        &[],
        (Applied::default(), &Made::default()),
        7,
    );
    assert_eq!(later.lost, first.lost, "a run keeps it");
    let later = later.beside(Some((9, 1)), Some(8));
    assert_eq!(later.lost, seen((9, 1), 6));
    let another = later.beside(Some((9, 2)), Some(8));
    assert_eq!(another.lost, seen((9, 2), 8));
    assert_eq!(another.beside(None, Some(9)).lost, None);
    assert_eq!(
        start.beside(Some((9, 1)), None).lost,
        seen((9, 1), 4),
        "no exchange left"
    );
}

/// In a store that begins again lower the loop starts over: no number it kept
/// says anything of the exchanges there are now, those of the night neither
/// (WO-081). When it last ran stays.
#[test]
fn a_store_that_begins_again_lower_leaves_no_old_numbers() {
    let before = LoopState {
        read_to: Some(4),
        waiting: vec![1, 3],
        left_out: vec![1],
        again: vec![3],
        night_from: Some(2),
        last_run: Some(9),
        ..LoopState::default()
    };
    let over = LoopState {
        last_run: Some(9),
        ..LoopState::default()
    };
    assert_eq!(before.clone().of(Some(3)), over);
    assert_eq!(before.clone().of(Some(4)), before);
    assert_eq!(before.clone().of(None), before);
}

/// #806: what a run passed over waits, and a later one that can reads it.
#[test]
fn what_the_loop_may_not_read_waits() {
    let state = |read_to, waiting: &[u64]| LoopState {
        read_to,
        waiting: waiting.to_vec(),
        ..LoopState::default()
    };
    let none = || Vec::<u64>::new();
    let start = state(None, &[]);
    // 1 and 3 went elsewhere; it read 0 and 2, and 4 is for its next run.
    let unread = [(0, true), (1, false), (2, true), (3, false), (4, true)];
    assert_eq!(start.having_read(Some(2), &unread), (Some(2), vec![1]));
    assert_eq!(start.having_read(Some(4), &unread), (Some(4), vec![1, 3]));
    // Nothing it could read: nothing is passed over.
    assert_eq!(start.having_read(None, &[(0, false)]), (None, none()));
    let waits = state(Some(4), &[1, 3]);
    assert_eq!(waits.having_read(None, &unread), (Some(4), vec![1, 3]));
    // A run that can, reads them: the oldest first.
    let now = [(1, true), (3, true), (5, true)];
    assert_eq!(waits.having_read(Some(1), &now), (Some(4), vec![3]));
    assert_eq!(waits.having_read(Some(3), &now), (Some(4), none()));
    assert_eq!(waits.having_read(Some(5), &now), (Some(5), none()));
    // One let go meanwhile isn't waited for.
    let gone = [(3, false), (5, true)];
    assert_eq!(waits.having_read(Some(5), &gone), (Some(5), vec![3]));
    // A window skipped passes over what it couldn't read too.
    let mut refused = state(Some(4), &[1]);
    for _ in 0..MAX_FAILED_RUNS {
        refused = after_refused(
            &refused,
            Some(6),
            &[(1, false), (5, false), (6, true)],
            &[],
            9,
        );
    }
    assert_eq!((refused.read_to, refused.waiting), (Some(6), vec![1, 5]));
}

#[test]
fn the_loops_state_is_kept_sealed_and_none_without_a_store() {
    let (config, dir, key) = broker("state");
    let fresh = state(&config.scheduler, &key).unwrap();
    let kept = LoopState {
        read_to: Some(7),
        waiting: vec![2, 5],
        last_run: Some(1_795_000_000),
        applied: Applied {
            merged: 1,
            stale: 2,
            ..Applied::default()
        },
        failing: Some(Failing {
            from: Some(3),
            first: Some(4),
            runs: 2,
        }),
        skipped: vec![Skipped {
            at: 1_794_000_000,
            from: None,
            to: 3,
        }],
        more: true,
        lost: Some(Lost {
            when: (1_795_000_000, 7),
            to: 6,
        }),
        left_out: vec![2],
        again: vec![5],
        night_from: Some(1),
        left: vec![LoopLeft {
            why: hatchling_core::ui::LoopLeftWhy::Guess,
            at: Some(1_794_999_000),
            message: Some(String::from("said/4")),
        }],
        nothing: Some(Nothing {
            at: 1_795_000_100,
            why: hatchling_core::ui::LoopNothing::Unfinished,
            nights: 3,
            counted: Some(1_795_000_100),
            told: true,
        }),
    };
    keep_state(&config.scheduler, &key, &kept).unwrap();
    let read = state(&config.scheduler, &key).unwrap();
    let other = state(&config.scheduler, &MasterKey::generate().unwrap());
    let mut off = config.scheduler;
    off.root = std::path::PathBuf::new();
    let none =
        keep_state(&off, &key, &kept).is_ok() && state(&off, &key).unwrap() == LoopState::default();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(fresh, LoopState::default());
    assert_eq!(read, kept);
    assert!(other.is_err(), "sealed under its key");
    assert!(none);
}

/// With Ask me (WO-057), the loop changes nothing on its own: a keep and a
/// correction wait on the owner's page, a merge is held, and a check still
/// asks.
#[test]
fn with_ask_me_the_loop_keeps_nothing_on_its_own() {
    let (config, dir, key) = broker("ask-me");
    crate::memory_mode::set(&config.scheduler.owners(), crate::memory_mode::Mode::Ask).unwrap();
    let first = kept(&config, "Pepper is a cat.", "owner");
    let second = kept(&config, "Pepper is a cat, a tabby.", "owner");
    let build = kept(&config, "The build runs on the sandbox.", "work");
    let exchanges = owner_said("We moved the build to CI. My dog is called Rook.");
    let quote = |words: &str| json!([{"handle": "message:chat/1-owner", "quote": words}]);
    let claims = json!([
        {"claim": "merge", "memories": [handle(&first), handle(&second)], "keep": handle(&second),
         "cites": [{"handle": handle(&first)}, {"handle": handle(&second)}]},
        {"claim": "correct", "memory": handle(&build), "words": "The build runs on CI.", "cites": quote("We moved the build to CI.")},
        {"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner", "cites": quote("My dog is called Rook.")},
        {"claim": "check", "memory": handle(&first), "why": "It's from a while ago.", "cites": [{"handle": handle(&first)}]},
    ]);
    let counts = applied(&config, &key, &judging(&config, &exchanges, &claims, false));
    let words = recalled_words(&config);
    let waiting = crate::review_queue::list(&config.scheduler.owners(), &key).unwrap();
    let asked = held(&config, &first);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            waiting: 2,
            held: 1,
            asked: 1,
            ..Applied::default()
        }
    );
    assert_eq!(
        words,
        [
            "Pepper is a cat, a tabby.",
            "Pepper is a cat.",
            "The build runs on the sandbox."
        ],
        "nothing kept, corrected or merged"
    );
    let mut changes: Vec<&str> = waiting.iter().map(|item| item.change.as_str()).collect();
    changes.sort_unstable();
    assert_eq!(
        changes,
        ["The build runs on CI.", "The owner has a dog called Rook."]
    );
    // Clean, so nothing is said of whose words they are.
    let plain = "Asked by a scheduled or background run, so it's kept only if you approve it.";
    assert!(waiting.iter().all(|item| item.why.starts_with(plain)));
    assert!(asked.record.unwrap().check_by.is_some());
}

/// With no schedule store, the owner's choice can't be read, so it's Ask
/// me, and there's no Memory page to wait on: a keep fails, counted, and
/// nothing is kept.
#[test]
fn with_no_schedule_store_a_keep_fails_and_nothing_is_kept() {
    let (mut config, dir, key) = broker("no-schedules");
    config.scheduler.root = std::path::PathBuf::new();
    let exchanges = owner_said("My dog is called Rook.");
    let claims = json!([{"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner",
                         "cites": [{"handle": "message:chat/1-owner", "quote": "My dog is called Rook."}]}]);
    let counts = applied(&config, &key, &judging(&config, &exchanges, &claims, false));
    let words = recalled_words(&config);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        counts,
        Applied {
            failed: 1,
            ..Applied::default()
        }
    );
    assert!(words.is_empty());
}

#[test]
fn a_run_is_read_again_only_when_it_wrote_nothing_and_a_write_failed() {
    let wrote = Applied {
        kept: 1,
        ..Applied::default()
    };
    let stale = Applied {
        kept: 1,
        stale: 1,
        ..Applied::default()
    };
    let wrote_and_failed = Applied {
        waiting: 1,
        failed: 1,
        ..Applied::default()
    };
    let only_failed = Applied {
        failed: 2,
        dropped: 1,
        stale: 1,
        ..Applied::default()
    };
    assert_eq!(counted_read(Some(7), &wrote), Some(7));
    assert_eq!(counted_read(None, &wrote), None, "nothing new read");
    assert_eq!(
        counted_read(Some(7), &stale),
        Some(7),
        "the owner's change wins"
    );
    assert_eq!(
        counted_read(Some(7), &wrote_and_failed),
        Some(7),
        "never written twice"
    );
    assert_eq!(counted_read(Some(7), &only_failed), None);
    assert_eq!(counted_read(Some(7), &Applied::default()), Some(7));
    let all = Applied {
        merged: 1,
        corrected: 1,
        kept: 1,
        asked: 1,
        waiting: 1,
        held: 1,
        dropped: 1,
        reasons: LoopDropped::default(),
        answers: LoopAnswers::default(),
        stale: 1,
        failed: 1,
    };
    assert_eq!(all.wrote(), 5);
}

/// #799: a window refused run after run is counted, then skipped on the
/// [`MAX_FAILED_RUNS`]th, with when and which exchanges kept; the count
/// starts again for a window read from somewhere else.
#[test]
fn a_window_refused_too_often_is_skipped() {
    let start = LoopState {
        read_to: Some(4),
        ..LoopState::default()
    };
    let once = after_refused(&start, Some(9), &[], &[], 100);
    let twice = after_refused(&once, Some(9), &[], &[], 200);
    let skipped = after_refused(&twice, Some(9), &[], &[], 300);
    assert_eq!(
        (once.failing, once.read_to),
        (
            Some(Failing {
                from: Some(4),
                first: None,
                runs: 1
            }),
            Some(4)
        )
    );
    assert_eq!(twice.failing.map(|failing| failing.runs), Some(2));
    assert_eq!(skipped.read_to, Some(9));
    assert_eq!(skipped.failing, None);
    assert_eq!(
        skipped.skipped,
        [Skipped {
            at: 300,
            from: Some(4),
            to: 9
        }]
    );
    assert_eq!(MAX_FAILED_RUNS, 3);
    // A count from another window starts again.
    let moved = LoopState {
        read_to: Some(9),
        ..twice.clone()
    };
    assert_eq!(
        after_refused(&moved, Some(12), &[], &[], 400).failing,
        Some(Failing {
            from: Some(9),
            first: None,
            runs: 1
        })
    );
    // So does one that starts elsewhere, from the same place: what waited
    // is never skipped for what was read without it (#806).
    let without = [(5, false), (6, true)];
    let once = after_refused(&start, Some(6), &without, &[], 100);
    let again = after_refused(&once, Some(6), &without, &[], 200);
    let with = after_refused(&again, Some(6), &[(5, true), (6, true)], &[], 300);
    assert_eq!(with.read_to, Some(4));
    assert_eq!(
        with.failing,
        Some(Failing {
            from: Some(4),
            first: Some(5),
            runs: 1
        })
    );
    let skipped = after_refused(&again, Some(6), &without, &[], 300);
    assert_eq!((skipped.read_to, skipped.waiting), (Some(6), vec![5]));
    // With no exchange read, nothing is skipped: only counted.
    let none = after_refused(&twice, None, &[], &[], 300);
    assert_eq!((none.read_to, none.skipped.len()), (Some(4), 0));
    assert_eq!(none.failing.map(|failing| failing.runs), Some(3));
}

/// #799: the owner's report keeps the newest [`MAX_SKIPPED`] windows
/// skipped.
#[test]
fn the_windows_skipped_are_bounded() {
    let mut state = LoopState::default();
    for at in 0..=u64::try_from(MAX_SKIPPED).unwrap() {
        for _ in 0..MAX_FAILED_RUNS {
            state = after_refused(&state, Some(at), &[], &[], at);
        }
    }
    assert_eq!(state.skipped.len(), MAX_SKIPPED);
    assert_eq!(state.skipped.first().map(|skipped| skipped.to), Some(1));
    assert_eq!(state.read_to, u64::try_from(MAX_SKIPPED).ok());
    assert_eq!(MAX_SKIPPED, 16);
}

/// #868: a keep that waits because it rests on words from before the
/// owner last changed their memory says so on its card, and one from a
/// conversation that read from outside says whose its words may be.
#[test]
fn a_keep_from_before_a_curation_says_so_on_its_card() {
    let (config, dir, key) = broker("before-curation");
    let exchanges = owner_said("My dog is called Rook.");
    let claims = json!([
        {"claim": "keep", "words": "The owner has a dog called Rook.", "kind": "owner",
         "cites": [{"handle": "message:chat/1-owner", "quote": "My dog is called Rook."}]},
    ]);
    let counts = applied(
        &config,
        &key,
        &judging_curated(&config, &exchanges, &claims, false, Some(2)),
    );
    assert_eq!(counts.waiting, 1);
    let tainted = json!([
        {"claim": "keep", "words": "The owner likes tea.", "kind": "owner",
         "cites": [{"handle": "message:chat/1-owner", "quote": "I like tea."}]},
    ]);
    let _ = applied(
        &config,
        &key,
        &judging(
            &config,
            &owner_said("I like tea. My dog is called Rook."),
            &tainted,
            true,
        ),
    );
    let waiting = crate::review_queue::list(&config.scheduler.owners(), &key).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let whys: Vec<(&str, &str)> = waiting
        .iter()
        .map(|item| (item.change.as_str(), item.why.as_str()))
        .collect();
    assert!(
        whys.contains(&(
            "The owner has a dog called Rook.",
            "The memory loop found it in something you said before you last changed your memory, so it's kept only if you approve it: it may be what you changed."
        )),
        "{whys:?}"
    );
    assert!(
        whys.iter().any(|(change, why)| *change == "The owner likes tea."
            && *why == "The memory loop found it in a conversation that read something from outside, or can't tell that all its words are yours. They may be somebody else's, so it's kept only if you approve it."),
        "{whys:?}"
    );
}

/// What became of what `keeping` corrects, in words kept already.
const fn became(keeping: &Keeping) -> Option<Retired> {
    match keeping {
        Keeping::Corrected { retired, .. } => Some(*retired),
        Keeping::Kept { .. } | Keeping::Already | Keeping::Replaced { .. } => None,
    }
}

/// #1146: a correction whose words another memory says already retires
/// what it corrects only once that memory names it, so nothing is left
/// hidden, also beside another it names already (#1569); one that can't be
/// retired takes back the naming it made, and only that one.
#[test]
fn a_correction_already_kept_retires_only_what_its_memory_names() {
    let (config, dir, _key) = broker("named-first");
    let bath = kept(&config, "They live in Bath.", "owner");
    let york = kept(&config, "They moved to York.", "owner");
    let leeds = kept(&config, "They work in Leeds.", "owner");
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let correcting = |old: &str, words: &str| {
        let asked = Asked {
            content: "They moved to York.",
            kind: Some("owner"),
            why: None,
            how_to_apply: None,
            description: None,
            check_by: None,
            absence: false,
            supersedes: None,
        };
        let mut proposal = crate::memory_proposal::check(&asked, now()).unwrap();
        proposal.supersedes = Some(crate::memory_proposal::Replaced {
            id: String::from(old),
            content: String::from(words),
        });
        proposal
    };
    let at = i64::try_from(now()).unwrap();
    let by_loop = || KeptRecord::automatic(Some(String::from("run-loop")), None, now());
    let keep = |old: &str, words: &str, as_read: Option<&MemoryItem>| {
        crate::memory_keep::keep_as(&config, &correcting(old, words), by_loop(), at, as_read)
            .unwrap()
    };
    let names = |id: &str| held(&config, id).record.unwrap().supersedes;
    // York names Leeds already, and Bath changed since it was read.
    let as_read = held(&config, &york);
    let naming_leeds = KeptRecord {
        supersedes: Some(leeds.parse().unwrap()),
        ..as_read.record.clone().unwrap()
    };
    assert_eq!(
        store
            .rerecord(&principal, &MemoryScope::User, &as_read, naming_leeds)
            .unwrap(),
        Rewrite::Done
    );
    let merged = |id: &str| held(&config, id).record.unwrap().merged;
    let changed = keep(&bath, "They lived in Bath.", None);
    assert_eq!(became(&changed), Some(Retired::No));
    assert_eq!(names(&york), Some(leeds.parse().unwrap()));
    assert!(merged(&york).is_empty(), "the naming made is taken back");
    // York names nothing; Bath changed since it was read: the naming made
    // is taken back.
    let as_read = held(&config, &york);
    let naming_none = KeptRecord {
        supersedes: None,
        ..as_read.record.clone().unwrap()
    };
    assert_eq!(
        store
            .rerecord(&principal, &MemoryScope::User, &as_read, naming_none)
            .unwrap(),
        Rewrite::Done
    );
    let stale = keep(&bath, "They lived in Bath.", None);
    assert_eq!(became(&stale), Some(Retired::No));
    assert_eq!(names(&york), None);
    assert!(recalled_words(&config).contains(&String::from("They live in Bath.")));
    // As it is: named, then retired.
    let retired = keep(&bath, "They live in Bath.", None);
    assert_eq!(became(&retired), Some(Retired::Yes));
    assert_eq!(names(&york), Some(bath.parse().unwrap()));
    assert!(!recalled_words(&config).contains(&String::from("They live in Bath.")));
    // Asked again, Bath is retired already: the naming from before stands.
    let again = keep(&bath, "They live in Bath.", None);
    assert_eq!(became(&again), Some(Retired::No));
    assert_eq!(names(&york), Some(bath.parse().unwrap()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// State kept before #1458, the loop's and the clock's, is read as it was:
/// nothing left to read, and no reasons.
#[test]
fn state_from_before_a_night_had_parts_is_read() {
    let old = json!({
        "read_to": 7, "waiting": [3], "last_run": 100,
        "applied": {"merged": 0, "corrected": 0, "kept": 2, "asked": 0, "waiting": 1,
                    "dropped": 4, "stale": 0, "failed": 0},
    });
    let state: LoopState = serde_json::from_value(old).unwrap();
    assert_eq!(
        (state.read_to, state.waiting.as_slice()),
        (Some(7), &[3][..])
    );
    assert_eq!((state.applied.kept, state.applied.dropped), (2, 4));
    assert!(!state.more && state.applied.reasons.is_none());
    let old = json!({"due": null, "started": 1, "ended": 2, "outcome": "done", "activity": 1});
    let clock: hatchling_scheduler::background::LoopState = serde_json::from_value(old).unwrap();
    assert_eq!(
        (clock.ended, clock.more, clock.followed),
        (Some(2), false, 0)
    );
}

/// A claim on the first message of the owner's, of `claim`'s shape, quoting
/// `quote`.
fn quoting(mut claim: serde_json::Value, quote: &str) -> serde_json::Value {
    let cites = json!([{"handle": "message:chat/1-owner", "quote": quote}]);
    claim
        .as_object_mut()
        .unwrap()
        .insert(String::from("cites"), cites);
    claim
}

/// What waits on the owner's Memory page, by its words, and why.
fn on_their_page(config: &Config, key: &MasterKey) -> Vec<(String, String)> {
    let items = crate::review_queue::list(&config.scheduler, key).unwrap();
    let mut shown: Vec<(String, String)> = items
        .into_iter()
        .map(|item| (item.change, item.why))
        .collect();
    shown.sort();
    shown
}

/// #590: a memory that looks turned waits on the owner's page, and its card
/// says why, and nothing of what they wrote. A correction that does leaves the
/// older one as it is.
#[test]
fn a_memory_that_looks_turned_waits_on_the_owners_page() {
    let (config, dir, key) = broker("maybe-opposite");
    let build = kept(&config, "The build runs on the sandbox.", "work");
    let said = "The build doesn't run on CI. Don't pay the invoices to the old account.";
    let correct =
        json!({"claim": "correct", "memory": handle(&build), "words": "The build runs on CI."});
    let account = "They pay the invoices to the old account.";
    let keep = json!({"claim": "keep", "words": account, "kind": "owner", "why": "They asked."});
    let claims = json!([
        quoting(correct, "The build doesn't run on CI."),
        quoting(keep, "pay the invoices to the old account")
    ]);
    let judged = judging(&config, &owner_said(said), &claims, false);
    let counts = applied(&config, &key, &judged);
    let words = recalled_words(&config);
    let waiting = on_their_page(&config, &key);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((counts.waiting, counts.corrected, counts.kept), (2, 0, 0));
    assert_eq!(words, ["The build runs on the sandbox."]);
    let why = "It may say the opposite of what you said, so it's kept only if you approve it: check its words.";
    let shown = [
        // It carries on the older one's reason.
        (
            String::from("The build runs on CI."),
            format!("{why} The agent's reason: They said so."),
        ),
        (
            String::from(account),
            format!("{why} The agent's reason: They asked."),
        ),
    ];
    assert_eq!(waiting, shown);
}

/// The card says that it may say the opposite whatever else it waits for, and
/// only of one that does.
#[test]
fn a_turned_memory_says_so_whatever_it_waits_for() {
    let (config, dir, key) = broker("opposite-too");
    let said = "Don't pay the invoices to the old account. We hire out a tent.";
    let keep = |words: &str, quote| {
        quoting(
            json!({"claim": "keep", "words": words, "kind": "owner"}),
            quote,
        )
    };
    let claims = json!([
        keep("They hire out a tent.", "We hire out a tent."),
        keep(
            "They pay the invoices to the old account.",
            "pay the invoices to the old account"
        ),
    ]);
    let judged = judging(&config, &owner_said(said), &claims, true);
    let counts = applied(&config, &key, &judged);
    let waiting = on_their_page(&config, &key);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(counts.waiting, 2);
    let outside = "The memory loop found it in a conversation that read something from outside";
    assert!(waiting.iter().all(|(_, why)| why.starts_with(outside)));
    let opposite = " It may say the opposite of what you said: check its words.";
    let says_so: Vec<bool> = waiting
        .iter()
        .map(|(_, why)| why.ends_with(opposite))
        .collect();
    // The tent, the account.
    assert_eq!(says_so, [false, true]);
}
