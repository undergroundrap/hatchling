//! The note, from a schedule's time to its answer: the broker's own
//! dispatcher, launcher and output gate. Only the cell is a stand-in: a
//! program that answers, and exits as an agent does at a limit.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::Instant;

use hatchling_channel::{
    Category, Classifier, Cleared, LocalHub, NoAudit, NoOverrides, OutputGate, Request, Verdict,
};
use hatchling_core::PeerUid;
use hatchling_isolation::IsolationBackend as _;
use hatchling_scheduler::{Dispatcher, TickReport};

use super::*;
use crate::run_launcher::{RunEnv, dispatchers};
use crate::schedule_ops::{dispatch_once, gather_once};

/// Takes out what says "forbidden".
struct Forbids;

impl Classifier for Forbids {
    fn id(&self) -> &'static str {
        "forbids@test"
    }

    fn classify(&self, request: &Request<'_>) -> Result<Verdict, String> {
        Ok(if request.text.contains("forbidden") {
            Verdict::Redact {
                category: Category::new("codename").unwrap(),
                flagged: Some(String::from("forbidden")),
            }
        } else {
            Verdict::Allow
        })
    }
}

/// What the owner's chat was given.
type Posts = Arc<Mutex<Vec<String>>>;

/// The owner's chat, behind a gate, with an app there to show it.
fn chat() -> (LocalHub, Posts) {
    let hub = LocalHub::new(OutputGate::new(
        Arc::new(Forbids),
        Arc::new(NoAudit),
        Arc::new(NoOverrides),
        Duration::from_secs(2),
    ));
    let posts = Posts::default();
    let sink = Arc::clone(&posts);
    let _ = hub.attach(Box::new(move |cleared: &Cleared| {
        sink.lock().unwrap().push(cleared.message().text.clone());
        Ok(())
    }));
    (hub, posts)
}

impl World {
    /// A broker whose cells answer `text` and exit `code`.
    fn answering(name: &str, text: &str, code: u8) -> Self {
        let mut world = Self::hourly(name);
        world.config.agent_uid = PeerUid::from_kernel(
            hatchling_isolation::platform()
                .identity(None, 1)
                .unwrap()
                .principal,
        );
        let cell = world.dir.0.join("cell");
        std::fs::write(&cell, format!("#!/bin/sh\necho '{text}'\nexit {code}\n")).unwrap();
        std::fs::set_permissions(&cell, std::fs::Permissions::from_mode(0o755)).unwrap();
        world
    }

    /// Where and how its cells run.
    fn env(&self) -> RunEnv {
        RunEnv {
            spawner: self.dir.0.join("cell"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: self.dir.0.join("runs"),
            timeout: Duration::from_secs(60),
            chat_timeout: Duration::from_secs(60),
        }
    }

    /// Runs what's due in an hour, and takes each end.
    fn an_hour_later(&self, hub: Option<&LocalHub>) -> TickReport {
        let env = self.env();
        let all = self.store().load().unwrap();
        let due = Timestamp::from_second(all.first().unwrap().next_due).unwrap();
        std::thread::scope(|scope| {
            let (config, key) = (&self.config, &self.key);
            let by = dispatchers(scope, config, key, hub, env);
            let mut runs = Dispatcher::default();
            let mut report = dispatch_once(&mut runs, config, key, hub, &by, due).unwrap();
            assert_eq!(report.launched.len(), 1, "{report:?}");
            let from = Instant::now();
            while runs.active() > 0 {
                assert!(from.elapsed() < Duration::from_secs(30), "it goes on");
                let one = gather_once(&mut runs, config, key, hub, &by, due).unwrap();
                report.delivered.extend(one.delivered);
                report.parked.extend(one.parked);
                std::thread::sleep(Duration::from_millis(10));
            }
            report
        })
    }
}

/// A run that answers as its steps run out is delivered, and its note kept: the
/// next that ends by itself drops it.
#[test]
fn a_scheduled_runs_answer_at_a_limit_is_delivered_and_noted() {
    let world = World::answering("dispatched", SAID, status::ANSWERED_OUT_OF_STEPS);
    let (hub, posts) = chat();
    let report = world.an_hour_later(Some(&hub));
    assert_eq!(report.delivered, ["sch-1"], "{report:?}");
    let posted = posts.lock().unwrap().clone();
    assert!(posted.iter().any(|post| post.contains(SAID)), "{posted:?}");
    assert_eq!(world.shown(), said("sch-1"));
    let cell = world.dir.0.join("cell");
    std::fs::write(&cell, "#!/bin/sh\necho 'All done.'\n").unwrap();
    let report = world.an_hour_later(Some(&hub));
    assert_eq!(report.delivered, ["sch-1"], "{report:?}");
    assert!(world.shown().is_empty());
}

/// The same for a run whose end is only seen at the next time something's due:
/// the answer goes first then too, and the note after it.
#[test]
fn an_answer_sent_as_something_is_due_is_noted_too() {
    let world = World::answering("ticked", SAID, status::ANSWERED_OUT_OF_STEPS);
    let (hub, _) = chat();
    let hub = Some(&hub);
    let all = world.store().load().unwrap();
    let due = Timestamp::from_second(all.first().unwrap().next_due).unwrap();
    std::thread::scope(|scope| {
        let (config, key) = (&world.config, &world.key);
        let by = dispatchers(scope, config, key, hub, world.env());
        let mut runs = Dispatcher::default();
        let report = dispatch_once(&mut runs, config, key, hub, &by, due).unwrap();
        assert_eq!(report.launched.len(), 1, "{report:?}");
        let from = Instant::now();
        while runs.active() > 0 {
            assert!(from.elapsed() < Duration::from_secs(30), "it goes on");
            assert!(world.shown().is_empty(), "before it's sent");
            let report = dispatch_once(&mut runs, config, key, hub, &by, due).unwrap();
            assert!(report.launched.is_empty(), "{report:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    assert_eq!(world.shown(), said("sch-1"));
    assert!(!world.waits());
}

/// The gate took the answer out: no note holds it. With no app that could be
/// shown it, it's kept for the owner as ever, and there's no note either.
#[test]
fn an_answer_that_wasnt_shown_leaves_no_note() {
    let text = "Done: the forbidden page.";
    let world = World::answering("redacted", text, status::ANSWERED_OUT_OF_TIME);
    let (hub, posts) = chat();
    let report = world.an_hour_later(Some(&hub));
    assert_eq!(report.delivered, ["sch-1"], "{report:?}");
    let posted = posts.lock().unwrap().clone();
    assert!(!posted.iter().any(|post| post.contains("forbidden")));
    assert!(world.shown().is_empty(), "{:?}", world.shown());
    let world = World::answering("nobody", SAID, status::ANSWERED_OUT_OF_TIME);
    let report = world.an_hour_later(None);
    assert_eq!(report.parked, ["sch-1"], "{report:?}");
    assert!(world.shown().is_empty());
    assert!(!world.waits(), "it's taken to be sent still");
}

/// A notes' store that can't be used at all holds up no answer, and loses none.
#[test]
fn an_answer_is_delivered_though_its_note_cant_be_kept() {
    let world = World::answering("no-store", SAID, status::ANSWERED_OUT_OF_TOKENS);
    std::fs::write(&world.config.scheduler.notes, b"in the way").unwrap();
    let (hub, posts) = chat();
    let report = world.an_hour_later(Some(&hub));
    assert_eq!(report.delivered, ["sch-1"], "{report:?}");
    assert!(report.parked.is_empty(), "{report:?}");
    let posted = posts.lock().unwrap().clone();
    assert!(posted.iter().any(|post| post.contains(SAID)), "{posted:?}");
    assert_eq!(world.listed(), None);
}
