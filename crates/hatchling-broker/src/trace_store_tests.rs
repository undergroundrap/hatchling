use hatchling_vault::MasterKey;

use super::*;
use crate::Config;

fn store(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("trace-store-{name}"));
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.trace = scratch.0.join("schedules.trace");
    (config, scratch, MasterKey::generate().unwrap())
}

/// A recorder with one call per `(request, reply)`, at times from `at`.
fn recorded(calls: &[(&str, Option<&str>)], at: i64) -> Recorder {
    let mut recorder = Recorder::default();
    for (offset, (request, reply)) in (0_i64..).zip(calls) {
        recorder.call(
            request.as_bytes(),
            reply.map(|reply| (200, reply.as_bytes())),
            at + offset,
            at + offset + 1,
        );
    }
    recorder
}

const DAY: i64 = 24 * 60 * 60;

/// A run is kept whole: listed, its head with each call, and each call's
/// bodies as forwarded. One with no model call isn't kept.
#[test]
fn a_run_is_kept_whole_and_read_back() {
    let (config, _scratch, key) = store("whole");
    let traces = TraceStore::of(&config, &key).unwrap();
    traces
        .keep(
            "run-a",
            Some("local"),
            1000,
            recorded(&[("ask one", Some("answer one")), ("ask two", None)], 1000),
            1100,
        )
        .unwrap();
    traces
        .keep("run-b", None, 1050, Recorder::default(), 1100)
        .unwrap();
    let run = run_name("run-a", 1000);
    assert_eq!(
        traces.list().unwrap(),
        [Listed {
            run: run.clone(),
            chat: Some(String::from("local")),
            started: 1000,
            calls: 2,
            bytes: 24,
        }],
        "a run with no model call isn't kept"
    );
    let head = traces.head(&run).unwrap().unwrap();
    assert_eq!(
        (head.cell.as_str(), head.chat.as_deref(), head.started),
        ("run-a", Some("local"), 1000)
    );
    assert_eq!(
        head.calls
            .iter()
            .map(|call| (call.position, call.status))
            .collect::<Vec<_>>(),
        [(0, Some(200)), (1, None)]
    );
    assert_eq!(
        traces.bodies(&run, 0).unwrap(),
        Some(Bodies {
            position: 0,
            request: b"ask one".to_vec(),
            reply: Some(b"answer one".to_vec()),
        })
    );
    assert_eq!(
        traces
            .bodies(&run, 1)
            .unwrap()
            .and_then(|bodies| bodies.reply),
        None
    );
    assert_eq!(traces.bodies(&run, 2).unwrap(), None, "no such call");
    assert_eq!(traces.head("run-z@1").unwrap(), None, "no such run");
    assert_eq!(traces.bodies("run-z@1", 0).unwrap(), None);
}

/// What's kept is sealed: a phrase from a request isn't in any file under
/// the store's root.
#[test]
fn a_trace_is_sealed_at_rest() {
    let (config, _scratch, key) = store("sealed");
    let traces = TraceStore::of(&config, &key).unwrap();
    let phrase = "the owner's sister is called Priya";
    traces
        .keep(
            "run-a",
            Some("local"),
            1000,
            recorded(&[(phrase, Some(phrase))], 1000),
            1001,
        )
        .unwrap();
    let mut files = 0;
    let mut pending = vec![config.scheduler.trace.clone()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files += 1;
                let bytes = std::fs::read(&path).unwrap();
                assert!(
                    !bytes
                        .windows(phrase.len())
                        .any(|window| window == phrase.as_bytes()),
                    "{} holds the phrase in the clear",
                    path.display()
                );
            }
        }
    }
    assert!(files > 0, "something was written");
    assert_eq!(
        traces
            .bodies(&run_name("run-a", 1000), 0)
            .unwrap()
            .map(|bodies| bodies.request),
        Some(phrase.as_bytes().to_vec())
    );
}

/// Keeping a run prunes the store: runs older than 7 days go, heads and
/// bodies with them, and a run exactly 7 days old stays.
#[test]
fn runs_older_than_seven_days_are_pruned() {
    let (config, _scratch, key) = store("age");
    let traces = TraceStore::of(&config, &key).unwrap();
    let now = 100 * DAY;
    traces
        .keep(
            "run-old",
            None,
            now - MAX_AGE_SECS - 1,
            recorded(&[("old", Some("o"))], 0),
            now - MAX_AGE_SECS,
        )
        .unwrap();
    traces
        .keep(
            "run-edge",
            None,
            now - MAX_AGE_SECS,
            recorded(&[("edge", Some("e"))], 0),
            now - MAX_AGE_SECS,
        )
        .unwrap();
    traces
        .keep(
            "run-new",
            None,
            now,
            recorded(&[("new", Some("n"))], 0),
            now,
        )
        .unwrap();
    let names: Vec<String> = traces
        .list()
        .unwrap()
        .into_iter()
        .map(|listed| listed.run)
        .collect();
    assert_eq!(
        names,
        [
            run_name("run-edge", now - MAX_AGE_SECS),
            run_name("run-new", now)
        ]
    );
    let vault = traces.vault().unwrap();
    let old = run_name("run-old", now - MAX_AGE_SECS - 1);
    assert_eq!(
        sealed_blobs::read(&vault, &head_key(&old)).unwrap(),
        None,
        "its head went"
    );
    assert_eq!(
        sealed_blobs::read(&vault, &body_key(&old, 0, b"request")).unwrap(),
        None,
        "its bodies went"
    );
}

/// Past [`MAX_RUNS`], the oldest go first.
#[test]
fn past_the_most_runs_the_oldest_are_pruned() {
    let (config, _scratch, key) = store("count");
    let traces = TraceStore::of(&config, &key).unwrap();
    let total = i64::try_from(MAX_RUNS).unwrap() + 2;
    for at in 0..total {
        traces
            .keep(
                &format!("run-{at}"),
                None,
                1000 + at,
                recorded(&[("ask", None)], 0),
                1000 + total,
            )
            .unwrap();
    }
    let listed = traces.list().unwrap();
    assert_eq!(listed.len(), MAX_RUNS);
    assert_eq!(
        listed.first().map(|listed| listed.run.clone()),
        Some(run_name("run-2", 1002))
    );
    assert_eq!(traces.head(&run_name("run-0", 1000)).unwrap(), None);
    assert_eq!(traces.head(&run_name("run-1", 1001)).unwrap(), None);
}

/// A new conversation forgets its chat's earlier runs: heads and bodies.
/// Runs since, other chats' runs and background runs stay.
#[test]
fn a_new_conversation_forgets_its_chats_earlier_runs() {
    let (config, _scratch, key) = store("forget");
    let traces = TraceStore::of(&config, &key).unwrap();
    for (cell, chat, started) in [
        ("run-a", Some("local"), 1000),
        ("run-b", Some("local"), 1999),
        ("run-c", Some("side-1"), 1500),
        ("run-d", None, 1500),
        ("run-e", Some("local"), 2000),
    ] {
        traces
            .keep(
                cell,
                chat,
                started,
                recorded(&[("ask", Some("said"))], started),
                2100,
            )
            .unwrap();
    }
    assert_eq!(traces.forget_chat_before("local", 2000).unwrap(), 2);
    let names: Vec<String> = traces
        .list()
        .unwrap()
        .into_iter()
        .map(|listed| listed.run)
        .collect();
    assert_eq!(
        names,
        [
            run_name("run-c", 1500),
            run_name("run-d", 1500),
            run_name("run-e", 2000)
        ]
    );
    let vault = traces.vault().unwrap();
    for gone in [run_name("run-a", 1000), run_name("run-b", 1999)] {
        assert_eq!(sealed_blobs::read(&vault, &head_key(&gone)).unwrap(), None);
        assert_eq!(
            sealed_blobs::read(&vault, &body_key(&gone, 0, b"reply")).unwrap(),
            None
        );
    }
    assert_eq!(
        traces.forget_chat_before("local", 2000).unwrap(),
        0,
        "nothing more to forget"
    );
}

/// A call past the run's bound is in its head, with its sizes, but has no
/// bodies to read.
#[test]
fn a_call_past_the_bound_has_no_bodies() {
    let (config, _scratch, key) = store("bound");
    let traces = TraceStore::of(&config, &key).unwrap();
    let mut recorder = Recorder::default();
    let full = vec![b'x'; crate::run_trace::MAX_BODY_BYTES];
    for at in 0..8 {
        recorder.call(&full, None, at, at);
    }
    recorder.call(b"past it", Some((200, b"no")), 9, 10);
    traces.keep("run-a", None, 1, recorder, 11).unwrap();
    let run = run_name("run-a", 1);
    let head = traces.head(&run).unwrap().unwrap();
    assert_eq!(head.calls.iter().filter(|call| call.kept).count(), 8);
    assert_eq!(head.calls.last().map(|call| call.kept), Some(false));
    assert_eq!(traces.bodies(&run, 8).unwrap(), None);
    assert_eq!(
        traces
            .bodies(&run, 7)
            .unwrap()
            .map(|bodies| bodies.request.len()),
        Some(crate::run_trace::MAX_BODY_BYTES)
    );
}

/// With tracing off, there is no store.
#[test]
fn with_tracing_off_there_is_no_store() {
    let (mut config, _scratch, key) = store("off");
    config.scheduler.trace = std::path::PathBuf::new();
    assert!(TraceStore::of(&config, &key).is_none());
}

/// The trace store is reached from two places alone: the session's end,
/// which only keeps a trace, and the owner's local API. No session op a
/// cell sends can read one (WO-060's threat model). A new caller fails
/// this until it's reviewed and added.
#[test]
fn only_the_sessions_end_and_the_owners_api_reach_the_store() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut reaching = Vec::new();
    let mut pending = vec![source.clone()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains("trace_store::") {
                    let name = path
                        .strip_prefix(&source)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    reaching.push(name);
                }
            }
        }
    }
    reaching.sort();
    assert_eq!(reaching, ["api_ops.rs", "serve.rs", "trace_store_tests.rs"]);
    // In the code that ships, before its tests: the session's end keeps;
    // it never lists or reads.
    let shipped = |file: &str| {
        let text = std::fs::read_to_string(source.join(file)).unwrap();
        text.split("#[cfg(test)]")
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let serve = shipped("serve.rs");
    assert_eq!(serve.matches("trace_store::").count(), 1);
    for read in [".list(", ".head(", ".bodies("] {
        let after = serve
            .split("TraceStore::of(config, key)")
            .nth(1)
            .unwrap_or_default();
        let near = after.get(..400).unwrap_or(after);
        assert!(!near.contains(read), "the session's end calls {read}");
    }
    // The API forgets a conversation's traces, and reads them only for
    // the owner: in `owned`, past its refusal of anyone else.
    let api = shipped("api_ops.rs");
    assert_eq!(api.matches("trace_store::").count(), 2);
    assert!(api.contains(".forget_chat_before(LOCAL_CHAT"));
    assert!(api.contains("UiAction::ManageRuns { op } => self.owned(owns, Owned::Runs(op)),"));
    let owned = api
        .split("fn owned(&self, owner: bool, what: Owned<'_>)")
        .nth(1)
        .unwrap_or_default();
    let refusal = owned.find("if !owner {").unwrap();
    let reads = owned.find("crate::trace_store::handle(").unwrap();
    assert!(
        refusal < reads,
        "the owner's runs are read past the refusal"
    );
}

/// The store's bounds, as the work order and the docs state them.
#[test]
fn the_stores_bounds_are_seven_days_and_200_runs() {
    assert_eq!(MAX_AGE_SECS, 604_800);
    assert_eq!(MAX_RUNS, 200);
}

/// A debug print names the store's root and never its keys.
#[test]
fn the_store_shows_its_root_and_never_its_keys() {
    let (config, _scratch, key) = store("debug");
    let traces = TraceStore::of(&config, &key).unwrap();
    assert_eq!(
        format!("{traces:?}"),
        format!("TraceStore {{ root: {:?}, .. }}", config.scheduler.trace)
    );
}

/// The store's names are hashes, never chosen by what it keeps: its
/// index's apart from every run's head and bodies. A failure says what the
/// store couldn't do.
#[test]
fn its_names_are_hashes_and_its_failures_say_what_failed() {
    assert_eq!(index_key(), sealed_blobs::key_of(&[b"index"]));
    assert_eq!(index_key().len(), 40);
    assert!(index_key().chars().all(|c| c.is_ascii_hexdigit()));
    let run = run_name("run-a", 1);
    for other in [
        head_key(&run),
        body_key(&run, 0, b"request"),
        body_key(&run, 0, b"reply"),
    ] {
        assert_ne!(index_key(), other);
    }
    assert_ne!(head_key(&run), head_key(&run_name("run-a", 2)));
    assert_ne!(body_key(&run, 0, b"request"), body_key(&run, 1, b"request"));
    assert_eq!(
        failed("read its index", &sealed_blobs::Failure::Corrupt),
        "the trace store couldn't read its index: Corrupt"
    );
}
