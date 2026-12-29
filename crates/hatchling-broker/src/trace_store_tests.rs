use std::path::PathBuf;

use hatchling_vault::MasterKey;

use super::*;
use crate::Config;
use crate::conversation_store::tests::running;

fn store(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("trace-store-{name}"));
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.trace = scratch.0.join("schedules.trace");
    (config, scratch, MasterKey::generate().unwrap())
}

/// A recorder with one call per `(request, reply)`, at times from `at`.
pub(crate) fn recorded(calls: &[(&str, Option<&str>)], at: i64) -> Recorder {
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

/// A body of a run's that can't be removed: a directory is in its place.
pub(crate) struct Stuck {
    body: PathBuf,
    aside: PathBuf,
}

impl Stuck {
    /// The first request of `run`, in the store `config` gives.
    pub(crate) fn request_of(config: &Config, run: &str) -> Self {
        Self::part(config, &body_key(run, 0, b"request"))
    }

    /// The list of `run`'s bodies, in the store `config` gives.
    fn head_of(config: &Config, run: &str) -> Self {
        Self::part(config, &head_key(run))
    }

    /// What `key` names, in the store `config` gives.
    fn part(config: &Config, key: &str) -> Self {
        let root = &config.scheduler.trace;
        let name = format!("d{key}");
        let body = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&name)
            })
            .unwrap();
        let aside = root.with_extension("aside");
        std::fs::rename(&body, &aside).unwrap();
        std::fs::create_dir(&body).unwrap();
        Self { body, aside }
    }

    /// It can be removed again.
    pub(crate) fn frees(self) {
        std::fs::remove_dir(&self.body).unwrap();
        std::fs::rename(&self.aside, &self.body).unwrap();
    }
}

/// Damages the index of the store `config` gives: it's there, and doesn't
/// read.
pub(crate) fn spoil_the_index(config: &Config) {
    let index = index_key();
    let parts = std::fs::read_dir(&config.scheduler.trace).unwrap();
    let mut spoilt = 0;
    for part in parts.map(|entry| entry.unwrap().path()) {
        if part.to_string_lossy().contains(&index) {
            std::fs::write(part, b"unread").unwrap();
            spoilt += 1;
        }
    }
    assert_eq!(spoilt, 2, "its head and its one part");
}

/// The names of the runs `traces` lists.
pub(crate) fn names(traces: &TraceStore<'_>) -> Vec<String> {
    let runs = traces.list().unwrap();
    runs.into_iter().map(|listed| listed.run).collect()
}

/// How many of the runs' parts are in the store `config` gives: the files
/// but the store's own key and the index's two.
fn parts(config: &Config) -> usize {
    let index = index_key();
    std::fs::read_dir(&config.scheduler.trace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.') && !name.contains(&index))
        .count()
}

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
            // "ask two" is kept as what it doesn't share with "ask one".
            bytes: 7 + 10 + 3,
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
        traces.bodies(&run, 1).unwrap(),
        Some(Bodies {
            position: 1,
            request: b"ask two".to_vec(),
            reply: None,
        }),
        "rebuilt as it was forwarded"
    );
    assert_eq!(traces.bodies(&run, 2).unwrap(), None, "no such call");
    assert_eq!(traces.head("run-z@1").unwrap(), None, "no such run");
    assert_eq!(traces.bodies("run-z@1", 0).unwrap(), None);
}

/// A damaged entry's error says which and where, never what it holds.
#[test]
fn a_damaged_traces_error_says_nothing_it_holds() {
    use crate::error::marked;
    let (config, _scratch, key) = store("damaged-unsaid");
    let traces = TraceStore::of(&config, &key).unwrap();
    let calls = recorded(&[("ask", Some("answer"))], 1000);
    traces.keep("run-a", None, 1000, calls, 1001).unwrap();
    let run = run_name("run-a", 1000);
    let vault = traces.vault().unwrap();
    let spoil = |key: &str| {
        sealed_blobs::write(&vault, key, marked::record().as_bytes()).unwrap();
    };
    spoil(&head_key(&run));
    let error = traces.head(&run).map(drop).unwrap_err();
    marked::is_unsaid_in(&error, "a trace's head doesn't read");
    spoil(&index_key());
    let error = traces.list().map(drop).unwrap_err();
    marked::is_unsaid_in(&error, "the trace store's index doesn't read");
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

/// A run that can't all be removed is said, and stays listed, the last to go
/// its head; the others go. The next time finishes it (#1427).
#[test]
fn a_run_that_cant_all_be_forgotten_is_said_and_goes_the_next_time() {
    let (config, _scratch, key) = store("stuck");
    let traces = TraceStore::of(&config, &key).unwrap();
    for (cell, chat, started) in [
        ("run-a", Some("local"), 1000),
        ("run-b", Some("local"), 1001),
        ("run-c", Some("side-1"), 1002),
        ("run-d", None, 1003),
    ] {
        let calls = recorded(&[("ask", Some("said")), ("another", Some("more"))], 1);
        traces.keep(cell, chat, started, calls, 1100).unwrap();
    }
    let (a, c, d) = (
        run_name("run-a", 1000),
        run_name("run-c", 1002),
        run_name("run-d", 1003),
    );
    let stuck = Stuck::request_of(&config, &a);
    for _ in 0..2 {
        let said = traces.forget_chat_before("local", 2000).unwrap_err();
        assert!(
            said.starts_with(
                "1 runs' traces are still there: the trace store couldn't remove a body"
            ),
            "{said}"
        );
        assert_eq!(names(&traces), [a.clone(), c.clone(), d.clone()]);
        assert!(traces.head(&a).unwrap().is_some(), "its head is last to go");
        assert!(traces.bodies(&a, 1).is_err(), "its other bodies went");
    }
    stuck.frees();
    assert_eq!(traces.forget_chat_before("local", 2000).unwrap(), 1);
    assert_eq!(names(&traces), [c.clone(), d]);
    // Two runs' parts are left, each a head and four bodies, two files each.
    assert_eq!(parts(&config), 2 * 5 * 2);
    // One whose head doesn't read goes by the index's count of its calls.
    let vault = traces.vault().unwrap();
    sealed_blobs::write(&vault, &head_key(&c), b"no head").unwrap();
    assert_eq!(traces.forget_chat_before("side-1", 2000).unwrap(), 1);
    assert_eq!(parts(&config), 5 * 2);
}

/// A run whose own list of bodies can't be removed stays too, though its
/// bodies all went (#1427).
#[test]
fn a_run_stays_listed_while_its_head_does() {
    let (config, _scratch, key) = store("stuck-head");
    let traces = TraceStore::of(&config, &key).unwrap();
    let calls = recorded(&[("ask", Some("said"))], 1);
    traces
        .keep("run-a", Some("local"), 1000, calls, 1100)
        .unwrap();
    let run = run_name("run-a", 1000);
    let stuck = Stuck::head_of(&config, &run);
    // The second time its head doesn't read, and its bodies are gone.
    for _ in 0..2 {
        let said = traces.forget_chat_before("local", 2000).unwrap_err();
        assert!(said.contains("couldn't remove a head"), "{said}");
        assert_eq!(names(&traces), std::slice::from_ref(&run));
        let vault = traces.vault().unwrap();
        let body = body_key(&run, 0, b"request");
        assert_eq!(sealed_blobs::read(&vault, &body).unwrap(), None);
    }
    stuck.frees();
    assert_eq!(traces.forget_chat_before("local", 2000).unwrap(), 1);
    assert_eq!(names(&traces), [""; 0]);
    assert_eq!(parts(&config), 0);
}

/// Pruning keeps the run it can't remove in the list, and tries it again
/// each time a run is kept, which is kept all the same (#1427).
#[test]
fn a_run_that_cant_be_pruned_is_tried_again() {
    let (config, _scratch, key) = store("stuck-prune");
    let traces = TraceStore::of(&config, &key).unwrap();
    let keep = |cell: &str, started: i64| {
        let calls = recorded(&[("ask", Some("said"))], started);
        traces.keep(cell, None, started, calls, started).unwrap();
    };
    keep("run-old", 0);
    let stuck = Stuck::request_of(&config, &run_name("run-old", 0));
    let late = MAX_AGE_SECS + 1;
    keep("run-a", late);
    assert_eq!(
        names(&traces),
        [run_name("run-old", 0), run_name("run-a", late)]
    );
    stuck.frees();
    keep("run-b", late);
    assert_eq!(
        names(&traces),
        [run_name("run-a", late), run_name("run-b", late)]
    );
}

/// A key that looks, each time the store is opened with it, whether whoever
/// else reads or changes the list has to wait.
#[derive(Debug)]
struct Looking<'k> {
    key: &'k MasterKey,
    waits: Mutex<Vec<bool>>,
}

impl OpensStores for Looking<'_> {
    fn key_for(
        &self,
        vault: &hatchling_vault::Vault,
        root: &Path,
        store: Store,
    ) -> Result<hatchling_vault::OpenedKey<'_>, hatchling_vault::Error> {
        let held = matches!(INDEX.try_lock(), Err(std::sync::TryLockError::WouldBlock));
        self.waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(held);
        self.key.key_for(vault, root, store)
    }

    fn keys_of(
        &self,
        stores: &[(Store, &Path)],
    ) -> Result<hatchling_vault::StoreKeys, hatchling_vault::Error> {
        self.key.keys_of(stores)
    }
}

/// From the list read to the list written nothing else is at it, so a run
/// kept while another is kept or forgotten stays in it (#1427). Another test
/// may hold the lock just then, so each is looked at often: each time has to
/// say so.
#[test]
fn nobody_changes_the_list_in_the_middle_of_a_change() {
    let (config, _scratch, key) = store("alone");
    for turn in 0..40 {
        let key = Looking {
            key: &key,
            waits: Mutex::default(),
        };
        let held = || {
            let mut waits = key.waits.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *waits).last().copied()
        };
        let traces = TraceStore::of(&config, &key).unwrap();
        let calls = recorded(&[("ask", Some("said"))], turn);
        traces
            .keep("run-a", Some("local"), turn, calls, turn)
            .unwrap();
        assert_eq!(held(), Some(true), "as a run is kept, turn {turn}");
        assert_eq!(traces.list().unwrap().len(), 1);
        assert_eq!(held(), Some(true), "as it's listed, turn {turn}");
        assert_eq!(traces.forget_chat_before("local", 100).unwrap(), 1);
        assert_eq!(held(), Some(true), "as it's forgotten, turn {turn}");
    }
}

/// Runs kept at once are all listed (#1427).
#[test]
fn runs_kept_at_once_are_all_listed() {
    let (config, _scratch, key) = store("at-once");
    let (config, key) = (&config, &key);
    std::thread::scope(|scope| {
        for thread in 0..6 {
            scope.spawn(move || {
                let traces = TraceStore::of(config, key).unwrap();
                for turn in 0..6 {
                    let calls = recorded(&[("ask", Some("said"))], turn);
                    let cell = format!("run-{thread}");
                    traces.keep(&cell, None, turn, calls, turn).unwrap();
                }
            });
        }
    });
    let traces = TraceStore::of(config, key).unwrap();
    assert_eq!(names(&traces).len(), 36);
}

/// A call past the run's bound is in its head, with its sizes, but has no
/// bodies to read.
#[test]
fn a_call_past_the_bound_has_no_bodies() {
    let (config, _scratch, key) = store("bound");
    let traces = TraceStore::of(&config, &key).unwrap();
    let mut recorder = Recorder::default();
    // Each full and sharing nothing with the one before, so each is kept
    // whole.
    for at in 0..8_u8 {
        let full = vec![b'a' + at; crate::run_trace::MAX_BODY_BYTES];
        recorder.call(&full, None, i64::from(at), i64::from(at));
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

/// A broker with tracing off since, and a folder with a run in it from when
/// it was on.
fn turned_off(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey, PathBuf) {
    let (mut config, scratch, key) = store(&format!("left-{name}"));
    config.scheduler.root = scratch.0.join("schedules");
    let left = scratch.0.join("schedules.trace");
    config.scheduler.trace.clone_from(&left);
    let on = TraceStore::of(&config, &key).unwrap();
    on.keep("run-a", Some("local"), 1, recorded(&[("ask", None)], 1), 1)
        .unwrap();
    config.scheduler.trace = PathBuf::new();
    (config, scratch, key, left)
}

/// With tracing off, there is no store to keep a run in or to read, and what
/// was kept before it was turned off goes: as the broker starts, and with a
/// chat's own if any is still there. With tracing on, it stays.
#[test]
fn with_tracing_off_there_is_no_store_and_none_is_left() {
    let (mut config, _scratch, key, left) = turned_off("off");
    assert!(TraceStore::of(&config, &key).is_none());
    let was = std::mem::replace(&mut config.scheduler.trace, left.clone());
    assert_eq!(remove_left(&config), Ok(()));
    remove_left_at_start(&config);
    assert_eq!(still_left(&config), None);
    assert_eq!(names(&TraceStore::of(&config, &key).unwrap()).len(), 1);
    config.scheduler.trace = was;
    assert_eq!(still_left(&config), Some(left.clone()));
    remove_left_at_start(&config);
    assert!(!left.exists());
    assert_eq!(still_left(&config), None);
    // Nothing there is nothing to do.
    assert_eq!(remove_left(&config), Ok(()));
    let (config, _scratch, key, left) = turned_off("off-chat");
    let keys = running(&config, &key);
    assert_eq!(forget_chat(&config, &keys, "chat-other", 0), Ok(()));
    assert!(!left.exists());
}

/// It goes whole whatever became of its key or its mode, as it's never
/// opened: a key it's no longer sealed under, one cut short, none, and a
/// folder others may read or its own user may not write in.
#[test]
fn what_tracing_left_goes_whatever_became_of_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    for case in ["another key", "a short key", "no key", "0755", "0500"] {
        let (config, _scratch, _key, left) = turned_off("damaged");
        let key_file = left.join(".store-key");
        assert!(key_file.is_file());
        match case {
            "another key" => {
                let other = MasterKey::generate().unwrap();
                std::fs::remove_dir_all(&left).unwrap();
                SealedVault::open_in(&left, &other, Store::TRACE).unwrap();
            }
            "a short key" => std::fs::write(&key_file, b"short").unwrap(),
            "no key" => std::fs::remove_file(&key_file).unwrap(),
            "0755" => mode(&left, 0o755),
            _ => mode(&left, 0o500),
        }
        assert_eq!(remove_left(&config), Ok(()), "{case}");
        assert!(!left.exists(), "{case}");
    }
}

/// Only what isn't there counts as nothing to remove: what can't be looked at
/// is said, for the next try.
#[test]
fn what_cant_be_looked_at_isnt_taken_for_gone() {
    let scratch = crate::api_auth::tests::scratch("trace-look");
    assert_eq!(own_directory(scratch.0.join("none")), Ok(None));
    let file = scratch.0.join("file");
    std::fs::write(&file, b"a file").unwrap();
    assert!(own_directory(file.join("traces")).is_err());
}

/// What's where traces were and isn't a folder of Hatchling's own is left as
/// it is, and stops nothing: a link, whose target is untouched, and a file. A
/// link in the folder goes, and not what it names.
#[test]
fn no_link_is_followed_where_traces_were() {
    let (config, scratch, _key, left) = turned_off("link");
    let theirs = scratch.0.join("theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("letter"), b"theirs").unwrap();
    let untouched = || {
        assert_eq!(std::fs::read(theirs.join("letter")).unwrap(), b"theirs");
    };
    std::os::unix::fs::symlink(&theirs, left.join("inside")).unwrap();
    assert_eq!(remove_left(&config), Ok(()));
    assert!(std::fs::symlink_metadata(&left).is_err());
    untouched();
    std::os::unix::fs::symlink(&theirs, &left).unwrap();
    assert_eq!(remove_left(&config), Ok(()));
    assert_eq!(still_left(&config), None);
    assert!(std::fs::symlink_metadata(&left).unwrap().is_symlink());
    untouched();
    std::fs::remove_file(&left).unwrap();
    std::fs::write(&left, b"a file").unwrap();
    assert_eq!(remove_left(&config), Ok(()));
    assert_eq!(std::fs::read(&left).unwrap(), b"a file");
}

/// With another of Hatchling's directories in it, reached through a link or
/// not, nothing of the folder goes: why is said, the start goes on, and once
/// it's elsewhere the next try removes the rest.
#[test]
fn a_directory_of_hatchlings_in_it_is_kept_and_the_next_try_removes_the_rest() {
    let (mut config, scratch, _key, left) = turned_off("held");
    let within = left.join("artifacts");
    std::fs::create_dir(&within).unwrap();
    std::fs::write(within.join("build"), b"b").unwrap();
    let link = scratch.0.join("link");
    std::os::unix::fs::symlink(&within, &link).unwrap();
    let held = std::fs::read_dir(&left).unwrap().count();
    for root in [&within, &link] {
        config.artifacts.root.clone_from(root);
        assert!(remove_left(&config).is_err());
        remove_left_at_start(&config);
        assert_eq!(std::fs::read_dir(&left).unwrap().count(), held);
        assert_eq!(std::fs::read(within.join("build")).unwrap(), b"b");
        assert_eq!(still_left(&config), Some(left.clone()));
    }
    config.artifacts.root = PathBuf::new();
    assert_eq!(remove_left(&config), Ok(()));
    assert!(!left.exists());
}

/// A try that runs out of time says some is still there, and each gets on:
/// the next goes on from there, until it's all gone.
#[test]
fn a_try_out_of_time_goes_on_at_the_next() {
    let (config, _scratch, _key, left) = turned_off("time");
    let files = std::fs::read_dir(&left).unwrap().count();
    assert!(files > 2);
    for gone in 1..files {
        let tried = remove_left_within(&config, Duration::ZERO);
        assert!(tried.is_err(), "it says it's done with some left");
        assert_eq!(std::fs::read_dir(&left).unwrap().count(), files - gone);
    }
    assert_eq!(remove_left(&config), Ok(()));
    assert!(!left.exists());
}

/// While another broker traces on the same scheduler directory, one with
/// tracing off removes nothing of it and says it's still there: at its start,
/// and with a chat. Once that one has ended it goes. With tracing off nothing
/// is held, and with it on what's held is made first.
#[test]
fn what_another_broker_traces_is_left_while_it_serves() {
    let (off, _scratch, key, left) = turned_off("two");
    let mut on = off.clone();
    on.scheduler.trace.clone_from(&left);
    assert!(hold(&off, &key).is_none());
    let serving = [hold(&on, &key).unwrap(), hold(&on, &key).unwrap()];
    for one in serving {
        assert!(remove_left(&off).is_err());
        remove_left_at_start(&off);
        let keys = running(&off, &key);
        assert!(forget_chat(&off, &keys, "chat-a", i64::MAX).is_err());
        assert_eq!(names(&TraceStore::of(&on, &key).unwrap()).len(), 1);
        drop(one);
    }
    assert_eq!(remove_left(&off), Ok(()));
    assert!(!left.exists());
    let _serving = hold(&on, &key).unwrap();
    assert!(left.is_dir());
    assert!(remove_left(&off).is_err());
}

/// A broker that starts as another removes what tracing left waits for it,
/// and holds the folder there's then, not the one that went.
#[test]
fn a_broker_that_waited_for_a_removal_holds_what_is_there_after() {
    let (mut on, _scratch, key, left) = turned_off("waits");
    on.scheduler.trace.clone_from(&left);
    let removing = hatchling_sys::claim_dir(&left).unwrap();
    // Those of this process that have the folder open.
    let opened = || {
        let fds = std::fs::read_dir("/proc/self/fd").unwrap();
        fds.filter(|fd| std::fs::read_link(fd.as_ref().unwrap().path()).is_ok_and(|to| to == left))
            .count()
    };
    std::thread::scope(|scope| {
        let starting = scope.spawn(|| hold(&on, &key));
        let begun = std::time::Instant::now();
        while opened() < 2 && begun.elapsed() < Duration::from_secs(20) {
            std::thread::yield_now();
        }
        std::fs::remove_dir_all(&left).unwrap();
        drop(removing);
        let held = starting.join().unwrap();
        assert!(held.is_some());
        assert!(left.is_dir());
        assert!(hatchling_sys::in_use(&left));
        drop(held);
        assert!(!hatchling_sys::in_use(&left));
    });
}

/// A deleted chat waits for a later start only while one may find traces of
/// its: a list that can't be looked at for now may have some, and one that's
/// damaged, or names none of its runs, doesn't. With tracing off none waits:
/// what's left is said to be tracing's.
#[test]
fn a_deleted_chat_waits_only_for_traces_a_later_start_may_find() {
    let scratch = crate::api_auth::tests::scratch("trace-may-hold");
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.root = scratch.0.join("schedules");
    config.scheduler.trace = scratch.0.join("schedules.trace");
    let master = MasterKey::generate().unwrap();
    let key = running(&config, &master);
    let traces = TraceStore::of(&config, &key).unwrap();
    assert!(!traces.may_hold("chat-1"), "an empty store");
    let calls = recorded(&[("ask", Some("said"))], 10);
    traces.keep("run-1", Some("chat-1"), 10, calls, 20).unwrap();
    assert!(traces.may_hold("chat-1"));
    assert!(!traces.may_hold("chat-2"), "another chat's");
    let aside = scratch.0.join("aside");
    std::fs::rename(&config.scheduler.trace, &aside).unwrap();
    std::fs::write(&config.scheduler.trace, b"a file").unwrap();
    assert!(traces.may_hold("chat-2"), "it can't be looked at now");
    assert!(forget_deleted_chat(&config, &key, "chat-2").is_err());
    std::fs::remove_file(&config.scheduler.trace).unwrap();
    std::fs::rename(&aside, &config.scheduler.trace).unwrap();
    // Nor while a folder stands where the list's own file was.
    let index = index_key();
    let mut parts = std::fs::read_dir(&config.scheduler.trace).unwrap();
    let head = parts
        .find_map(|part| {
            let part = part.unwrap().path();
            part.to_string_lossy()
                .contains(&format!("h{index}"))
                .then_some(part)
        })
        .unwrap();
    std::fs::rename(&head, &aside).unwrap();
    std::fs::create_dir(&head).unwrap();
    assert!(traces.may_hold("chat-2"), "the list can't be read now");
    std::fs::remove_dir(&head).unwrap();
    std::fs::rename(&aside, &head).unwrap();
    assert!(!traces.may_hold("chat-2"), "another chat's again");
    spoil_the_index(&config);
    assert!(!traces.may_hold("chat-1"), "a damaged list");
    assert_eq!(
        forget_deleted_chat(&config, &key, "chat-1"),
        Ok(Forgotten::Whole)
    );
    // Tracing off since, that broker has no key to look with, and doesn't.
    let left = std::mem::take(&mut config.scheduler.trace);
    let key = running(&config, &master);
    let serving = hatchling_sys::claim_dir(&left).unwrap();
    for chat in ["chat-1", "chat-2"] {
        assert_eq!(
            forget_deleted_chat(&config, &key, chat),
            Ok(Forgotten::TracingLeft)
        );
    }
    drop(serving);
    assert_eq!(
        forget_deleted_chat(&config, &key, "chat-2"),
        Ok(Forgotten::Whole)
    );
    assert!(!left.exists());
}

/// The trace store is reached from four places alone: the session's end,
/// which never reads one, the owner's local API, a side chat's end, which
/// lets go of its runs' (WO-078), as the start does of what one left there
/// with tracing off, and the broker's start, which removes what's
/// left with tracing off, unopened, and keeps its reach of what it couldn't,
/// and holds the store's directory with tracing on.
/// No session op a cell sends can read one (WO-060's threat model). A new
/// caller fails this until it's reviewed and added.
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
    assert_eq!(
        reaching,
        [
            "api_ops.rs",
            "chat_ops_tests.rs",
            "confine.rs",
            "serve.rs",
            "side_chats.rs",
            "trace_store_tests.rs",
            "vault_ops.rs"
        ]
    );
    // In the code that ships, its tests left out: what tracing left goes once
    // the broker is its own user, and before it's held to its paths, which
    // then have what couldn't go.
    let shipped = |file: &str| {
        crate::test_source::shipped(&std::fs::read_to_string(source.join(file)).unwrap())
    };
    let serve = shipped("serve.rs");
    let after = |start: &str| serve.find(start).unwrap();
    let goes = after("crate::trace_store::remove_left_at_start(config);");
    assert!(after("crate::broker_user::drop_to_broker()?") < goes);
    assert!(goes < after("crate::confine::confine_broker(config"));
    let confine = shipped("confine.rs");
    assert_eq!(confine.matches("trace_store::").count(), 1);
    assert!(confine.contains("trace_store::still_left(config)"));
    assert!(!shipped("vault_ops.rs").contains("trace_store::"));
    // The session's end keeps; it never lists or reads.
    assert_eq!(serve.matches("trace_store::").count(), 3);
    let held = after("let _traces = crate::trace_store::hold(config, &key);");
    assert!(after("crate::held_keys::start(config, &key)?;") < held);
    assert!(held < after("crate::confine::confine_broker(config"));
    for read in [".list(", ".head(", ".bodies("] {
        let after = serve
            .split("TraceStore::of(config, key)")
            .nth(1)
            .unwrap_or_default();
        let near = after.get(..400).unwrap_or(after);
        assert!(!near.contains(read), "the session's end calls {read}");
    }
    let sides = shipped("side_chats.rs");
    assert_eq!(sides.matches("trace_store::").count(), 1);
    assert!(
        sides.contains("trace_store::{Forgotten, forget_deleted_chat, forget_unlisted_chats};")
    );
    // The API forgets a conversation's traces, and reads them only for
    // the owner: in `owned`, past its refusal of anyone else. Whose are
    // forgotten is tested by what's left of them (`chat_ops_tests.rs`).
    let api = shipped("api_ops.rs");
    assert_eq!(api.matches("trace_store::").count(), 2);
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

/// A run of growing requests, as a real chat's are, is kept as what each
/// adds, and each reads back byte for byte (slice 3).
#[test]
fn a_runs_requests_read_back_as_forwarded_from_what_each_adds() {
    let (config, _scratch, key) = store("shared");
    let traces = TraceStore::of(&config, &key).unwrap();
    let tools = "tool;".repeat(800);
    let mut history = String::from("system: be kind;");
    let mut sent = Vec::new();
    let mut recorder = Recorder::default();
    for turn in 0..40_u32 {
        history.push_str("turn ");
        history.push_str(&turn.to_string());
        history.push_str(" said and answered;");
        let request = format!("model;{history}{tools}");
        recorder.call(request.as_bytes(), Some((200, b"ok")), 0, 0);
        sent.push(request);
    }
    traces.keep("run-a", None, 1, recorder, 1).unwrap();
    let run = run_name("run-a", 1);
    for (position, request) in (0_u32..).zip(&sent) {
        assert_eq!(
            traces
                .bodies(&run, position)
                .unwrap()
                .map(|bodies| bodies.request),
            Some(request.clone().into_bytes()),
            "call {position}"
        );
    }
    let forwarded: usize = sent.iter().map(String::len).sum();
    let kept = traces.list().unwrap().first().map(|listed| listed.bytes);
    let kept = kept.unwrap();
    assert!(
        kept.saturating_mul(5) < u64::try_from(forwarded).unwrap(),
        "{kept} kept of {forwarded} forwarded"
    );
}

/// What a damaged store holds is refused, never rebuilt into a request
/// that wasn't forwarded: a request naming itself or a later one, sharing
/// past the earlier one's end, rebuilding to another size, or rebuilt
/// through more than [`WHOLE_EVERY`] requests.
#[test]
fn a_damaged_request_chain_is_refused() {
    let (config, _scratch, key) = store("damaged");
    let traces = TraceStore::of(&config, &key).unwrap();
    let asks = vec![("ask", None); 17];
    traces
        .keep("run-a", None, 1, recorded(&asks, 1), 1)
        .unwrap();
    let run = run_name("run-a", 1);
    assert!(
        traces.bodies(&run, 15).unwrap().is_some(),
        "undamaged, it reads"
    );
    let head = traces.head(&run).unwrap().unwrap();
    let vault = traces.vault().unwrap();
    let shared = |base, prefix, suffix| crate::run_trace::Shared {
        base,
        prefix,
        suffix,
    };
    let earlier = "a trace's request shares with no earlier request";
    let misfit = "a trace's request doesn't rebuild from what's stored";
    let too_long = "a trace's request rebuilds through more requests than are ever stored apart";
    for (position, damage, refused, why) in [
        (1, shared(1, 3, 0), earlier, "it names itself"),
        (1, shared(2, 3, 0), earlier, "it names a later one"),
        // 16 is kept whole, and would rebuild 1 to its size.
        (
            1,
            shared(16, 3, 0),
            earlier,
            "it names a later one kept whole",
        ),
        (1, shared(0, 9, 0), misfit, "past the earlier one's end"),
        (1, shared(0, 2, 0), misfit, "it rebuilds to another size"),
        (
            16,
            shared(15, 0, 0),
            too_long,
            "through more than WHOLE_EVERY",
        ),
    ] {
        let mut damaged = head.clone();
        if let Some(call) = damaged
            .calls
            .iter_mut()
            .find(|call| call.position == position)
        {
            call.shared = Some(damage);
        }
        sealed_blobs::write(
            &vault,
            &head_key(&run),
            &serde_json::to_vec(&damaged).unwrap(),
        )
        .unwrap();
        assert_eq!(
            traces.bodies(&run, position),
            Err(String::from(refused)),
            "{why}"
        );
    }
}

/// A run's trace matches its summary: a traced call for each model call it
/// counts, and a traced request asking for thinking off for each call it
/// counts as sent with thinking turned off (#876).
#[test]
fn a_runs_trace_matches_its_summarys_calls_and_thinking_off() {
    let (config, scratch, key) = store("summary");
    let traces = TraceStore::of(&config, &key).unwrap();
    let now = 1000;
    let request = |body: &str| hatchling_egress::EgressRequest {
        method: String::from("POST"),
        destination: String::from("localhost:11434"),
        path: String::from("/v1/chat/completions"),
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
        surrogate_b64: String::new(),
    };
    let reply = hatchling_egress::EgressResponse {
        status: 200,
        headers: Vec::new(),
        body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":2}}"#.to_vec(),
    };
    let thought = r#"{"model":"m","messages":[{"role":"user","content":"hi"}]}"#;
    let off = r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"reasoning":{"enabled":false,"effort":"none"}}"#;
    let mut trail = crate::run_trail::Trail::new(None, "session", "run-a")
        .counting_in(&scratch.0.join("usage"))
        .tracing(true, now);
    for body in [thought, off, thought, off] {
        let asked = request(body);
        trail.traced(&asked, Some(&reply), now, now);
        trail.count(&asked, &reply, now);
    }
    let Some(hatchling_core::subagent::SubagentEvent::RunSummary {
        model_calls,
        thinking_off,
        ..
    }) = trail.summary()
    else {
        unreachable!("no summary");
    };
    let (cell, chat, started, recorded) = trail.take_trace().unwrap();
    traces
        .keep(&cell, chat.as_deref(), started, recorded, now)
        .unwrap();
    let run = run_name(&cell, started);
    let head = traces.head(&run).unwrap().unwrap();
    assert_eq!(head.calls.len(), usize::try_from(model_calls).unwrap());
    let asked_off = head
        .calls
        .iter()
        .filter_map(|call| traces.bodies(&run, call.position).unwrap())
        .filter(|bodies| {
            serde_json::from_slice::<serde_json::Value>(&bodies.request)
                .ok()
                .and_then(|body| body.get("reasoning").cloned())
                .is_some()
        })
        .count();
    assert_eq!((thinking_off, asked_off), (2, 2));
}

/// The store's directory is the broker's alone: made `0700`, and a store
/// another user could read is refused, never used (the vault's own check).
#[test]
fn the_stores_directory_is_the_brokers_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    let (config, _scratch, key) = store("mode");
    let traces = TraceStore::of(&config, &key).unwrap();
    traces
        .keep("run-a", None, 1, recorded(&[("ask", None)], 1), 1)
        .unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&config.scheduler.trace), 0o700);
    std::fs::set_permissions(
        &config.scheduler.trace,
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert!(
        traces.list().is_err(),
        "a store others could read isn't used"
    );
}
