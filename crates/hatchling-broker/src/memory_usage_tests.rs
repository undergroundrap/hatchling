use hatchling_core::MemoryOp;
use hatchling_core::ui::{KeptFrom, KeptOp, KeptResult, MemoryUsage};
use hatchling_memory::KeptRecord;

use super::*;
use crate::config::{MemoryAction, MemoryGrant};
use crate::memory_keep::Keeping;
use crate::memory_proposal::Asked;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn broker(name: &str) -> (Config, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "hatchling-memory-usage-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = crate::api_auth::tests::owner_config(None);
    config.vault.root = dir.join("vault");
    config.memory.root = dir.join("memory");
    config.scheduler.root = dir.join("schedules");
    config.memory.grants.push(MemoryGrant {
        scope: String::from("user"),
        action: MemoryAction::Recall,
    });
    (config, dir)
}

/// Keeps `words` as the owner's, recorded as `record`: its bare id.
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
        Keeping::Kept { id } => id.to_string(),
        Keeping::Already | Keeping::Replaced { .. } | Keeping::Corrected { .. } => String::new(),
    }
}

fn measured(config: &Config) -> MemoryUsage {
    let KeptResult::Usage { usage } = crate::memory_keep::handle_kept_op(config, &KeptOp::Usage)
    else {
        unreachable!("not measured");
    };
    *usage
}

/// A run's recall, as the broker serves a session's: what it's given is
/// noted.
fn recall(config: &Config, query: Option<&str>) {
    let (principal, _) = crate::memory_keep::open(config).unwrap();
    let op = MemoryOp::RecallBudgeted {
        tag: String::from(crate::memory_keep::RECALL_TAG),
        index_bytes: 4096,
        full_bytes: 0,
        query: query.map(str::to_owned),
        id: None,
    };
    crate::memory_ops::recall_budgeted(&config.memory, &principal, &op, None, &[]).unwrap();
}

/// The map counts what's kept by where it came from, the loop's apart from
/// a scheduled run's, by scope, and against the memory file's limits; a
/// store with nothing kept is all zeros.
#[test]
fn the_map_counts_whats_kept_by_where_it_came_from() {
    let (config, dir) = broker("sources");
    let empty = measured(&config);
    assert_eq!((empty.items, empty.bytes, empty.shown), (0, 0, 0));
    assert!(empty.sources.is_empty() && empty.scopes.is_empty());
    assert_eq!(
        (empty.document_max_bytes, empty.document_max_items),
        (48 * 1024, 500)
    );
    let at = now();
    kept_as(
        &config,
        "They live in York.",
        KeptRecord::automatic(None, Some(String::from("local")), at),
    );
    kept_as(
        &config,
        "They prefer trains.",
        KeptRecord::automatic(None, Some(String::from("local")), at),
    );
    kept_as(
        &config,
        "They have a cat named Pepper.",
        KeptRecord::automatic(Some(crate::memory_keep::by_loop("run-1")), None, at),
    );
    kept_as(
        &config,
        "They work Fridays.",
        KeptRecord::automatic(Some(String::from("run-2")), None, at),
    );
    let map = measured(&config);
    assert_eq!(map.items, 4);
    assert_eq!(
        map.bytes,
        u64::try_from(
            "They live in York.They prefer trains.They have a cat named Pepper.They work Fridays."
                .len()
        )
        .unwrap()
    );
    assert_eq!(map.sources.len(), 3);
    assert_eq!(
        map.sources
            .first()
            .map(|source| (source.from.clone(), source.items)),
        Some((
            KeptFrom::Chat {
                chat: String::from("local")
            },
            2
        )),
        "the most first"
    );
    assert!(
        map.sources
            .iter()
            .any(|source| source.from == KeptFrom::Loop && source.items == 1)
    );
    assert!(
        map.sources
            .iter()
            .any(|source| source.from == KeptFrom::Run && source.items == 1)
    );
    assert_eq!(map.scopes.iter().map(|scope| scope.items).sum::<u32>(), 4);
    assert_eq!(map.shown, 4, "a small store is shown whole in the index");
    assert_eq!(map.document_items, 4);
    assert!(map.document_bytes > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run is shown a memory whole or as a line of its index, and the map
/// counts both: here more than the index has room for, all of them
/// given whole (#914).
#[test]
fn what_a_run_is_shown_counts_the_memories_given_whole() {
    let (config, dir) = broker("shown");
    for at in 0..120 {
        kept_as(
            &config,
            &format!("Their locker is number {at}."),
            KeptRecord::automatic(None, Some(String::from("local")), now()),
        );
    }
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let index = {
        let recall: Tag = crate::memory_keep::RECALL_TAG.parse().unwrap();
        let scopes = [crate::memory_ops::bind_scope("user", &principal).unwrap()];
        let recalled = store
            .recall_budgeted(
                &principal,
                &scopes,
                &recall,
                now(),
                &hatchling_memory::RecallAsk {
                    query: &[],
                    only: None,
                    index_bytes: usize::try_from(crate::memory_ops::MAX_INDEX_BYTES).unwrap(),
                    full_bytes: 0,
                },
            )
            .unwrap();
        recalled.index.len()
    };
    assert!(
        index < 120,
        "the index has room for fewer than all: {index}"
    );
    let map = measured(&config);
    assert_eq!((map.items, map.shown, map.shown_whole), (120, 120, 120));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a run is given is noted by the broker: a memory never given counts
/// as never recalled, one given has its scope's last time; one given long
/// ago is idle. A forgotten memory drops out of the record.
#[test]
fn what_a_run_is_given_is_noted_and_ages() {
    let (config, dir) = broker("recalls");
    let york = kept_as(
        &config,
        "They live in York.",
        KeptRecord::automatic(None, Some(String::from("local")), now()),
    );
    kept_as(
        &config,
        "They prefer trains.",
        KeptRecord::automatic(None, Some(String::from("local")), now()),
    );
    let before = measured(&config);
    assert_eq!((before.never_recalled, before.idle), (2, 0));
    assert!(
        before
            .scopes
            .iter()
            .all(|scope| scope.last_recalled.is_none())
    );
    let ids = BTreeSet::from([york.clone()]);
    crate::memory_sealed::note_recalled(config.memory.place(), &ids, 1_000_000).unwrap();
    // Idle past 90 days to the second, not at it.
    let (principal, store) = crate::memory_keep::open(&config).unwrap();
    let idle_at = |at| measure(&config, &store, &principal, at).unwrap().idle;
    assert_eq!(idle_at(1_000_000 + IDLE_SECS), 0);
    assert_eq!(idle_at(1_000_000 + IDLE_SECS + 1), 1);
    crate::memory_sealed::note_recalled(config.memory.place(), &ids, now() - IDLE_SECS - 10)
        .unwrap();
    assert_eq!(measured(&config).idle, 1, "given long ago");
    recall(&config, None);
    let after = measured(&config);
    assert_eq!(
        (after.never_recalled, after.idle),
        (0, 0),
        "a run was given both"
    );
    assert!(
        after
            .scopes
            .iter()
            .any(|scope| scope.last_recalled.is_some_and(|last| now() - last < 60))
    );
    let all: BTreeSet<String> = BTreeSet::new();
    assert_eq!(
        crate::memory_sealed::recalls_of(config.memory.place(), &all)
            .unwrap()
            .len(),
        0,
        "what's no longer kept drops out"
    );
    assert_eq!(
        crate::memory_sealed::recalls_of(config.memory.place(), &BTreeSet::from([york]))
            .unwrap()
            .len(),
        0,
        "and is gone from the record, not only from what's returned"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The map measures the memories that can be read. When the one that can't be
/// was last given to a run is still known, for when it can be (#1571).
#[test]
fn a_damaged_memory_stops_no_map_and_its_use_stays_known() {
    let (config, dir) = broker("beside-damaged");
    let at = now();
    let from = || KeptRecord::automatic(None, Some(String::from("local")), at);
    let york = kept_as(&config, "They live in York.", from());
    let cat = kept_as(&config, "They have a cat.", from());
    recall(&config, None);
    assert_eq!(measured(&config).unread, 0);
    crate::memory_sealed::damage(config.memory.place(), &cat.parse().unwrap()).unwrap();
    let map = measured(&config);
    assert_eq!((map.items, map.never_recalled, map.shown), (1, 0, 1));
    assert_eq!(map.unread, 1);
    let sources: Vec<u32> = map.sources.iter().map(|source| source.items).collect();
    assert_eq!(sources, [1]);
    assert_eq!(map.document_items, 1);
    let ids = BTreeSet::from([york, cat]);
    let recalls = crate::memory_sealed::recalls_of(config.memory.place(), &ids).unwrap();
    assert_eq!(recalls.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The map is the owner's alone, as all of `manage_memory` is, and is off
/// where memory is.
#[test]
fn with_no_memory_the_map_is_off() {
    let (mut config, dir) = broker("off");
    config.memory.root = std::path::PathBuf::new();
    assert_eq!(usage(&config), KeptResult::Off);
    assert_eq!(IDLE_SECS, 7_776_000);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The record counts each time a memory is given, keeps its latest time,
/// and drops what's no longer kept.
#[test]
fn the_record_counts_each_time_and_keeps_the_latest() {
    let (config, dir) = broker("counts");
    let york = kept_as(
        &config,
        "They live in York.",
        KeptRecord::automatic(None, Some(String::from("local")), now()),
    );
    let ids = BTreeSet::from([york.clone()]);
    let since = || crate::memory_sealed::recording_since(config.memory.place()).unwrap();
    assert_eq!(since(), None, "nothing given yet: no record");
    crate::memory_sealed::note_recalled(config.memory.place(), &BTreeSet::new(), 500).unwrap();
    assert_eq!(since(), None, "a run given nothing starts nothing");
    crate::memory_sealed::note_recalled(config.memory.place(), &ids, 2000).unwrap();
    crate::memory_sealed::note_recalled(config.memory.place(), &ids, 1000).unwrap();
    crate::memory_sealed::note_recalled(config.memory.place(), &BTreeSet::new(), 3000).unwrap();
    assert_eq!(
        since(),
        Some(2000),
        "the record began with the first run given something"
    );
    let recalls = crate::memory_sealed::recalls_of(config.memory.place(), &ids).unwrap();
    assert_eq!(
        recalls.get(&york),
        Some(&crate::memory_sealed::Recalls {
            last_secs: 2000,
            times: 2
        })
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// No run reads the record: only the owner's `usage` reads it, and recall
/// only writes it. A session's memory replies carry index entries and
/// shareable items, which hold no recall times.
#[test]
fn only_the_owners_map_reads_the_record() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let shipped = |path: &std::path::Path| {
        crate::test_source::shipped(&std::fs::read_to_string(path).unwrap())
    };
    let mut reading = Vec::new();
    let mut pending = vec![source.clone()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && !name.ends_with("tests.rs")
                && shipped(&path).contains("recalls_of")
            {
                reading.push(name);
            }
        }
    }
    reading.sort();
    // Where it's kept, the map, and the tidy, which shows its card to the
    // owner alone.
    assert_eq!(
        reading,
        ["memory_sealed.rs", "memory_tidy.rs", "memory_usage.rs"]
    );
    let ops = shipped(&source.join("memory_ops.rs"));
    assert_eq!(ops.matches("memory_sealed::note_recalled").count(), 1);
    assert!(!ops.contains("Recalls"));
}
