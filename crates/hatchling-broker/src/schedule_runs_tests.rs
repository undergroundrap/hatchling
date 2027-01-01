//! The owner's Stop of one schedule's run (#1584), with the broker's real
//! store, dispatcher and launcher. Only the cell is a stand-in: a program that
//! answers once it's let go.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hatchling_channel::{Cleared, LocalHub, OutputGate};
use hatchling_core::PeerUid;
use hatchling_core::messages::{ScheduleGrant, ScheduleOp, ScheduleResult, ScheduleSpec};
use hatchling_core::ui::ScheduleRun;
use hatchling_isolation::IsolationBackend as _;
use hatchling_scheduler::{Creator, Dispatcher, Launcher, OccurrenceState, Schedule, TickReport};
use hatchling_vault::MasterKey;

use super::*;
use crate::run_launcher::{RunEnv, dispatchers};
use crate::schedule_ops::{dispatch_once, gather_once, handle_schedule_op};

/// What a run that's let go answers.
const ANSWER: &str = "the answer";

/// The first time the schedules here are due, and the next.
const DUE: &str = "2026-09-21T12:01:00Z";
const NEXT: &str = "2026-09-21T12:02:00Z";

fn ts(rfc3339: &str) -> Timestamp {
    rfc3339.parse().unwrap()
}

/// A broker, and what its owner's chat is given.
struct World {
    config: Config,
    key: MasterKey,
    hub: LocalHub,
    posts: Arc<Mutex<Vec<String>>>,
    dir: crate::api_auth::tests::Scratch,
}

impl World {
    fn new(name: &str) -> Self {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch(&format!("one-run-{name}"));
        config.vault.root = dir.0.join("vault");
        config.channels = vec![String::from("local")];
        config.scheduler = crate::SchedulerConfig {
            root: dir.0.join("schedules"),
            ..crate::SchedulerConfig::disabled()
        };
        config.agent_uid = PeerUid::from_kernel(
            hatchling_isolation::platform()
                .identity(None, 1)
                .unwrap()
                .principal,
        );
        let hub = LocalHub::new(OutputGate::disabled());
        let posts = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&posts);
        let _ = hub.attach(Box::new(move |cleared: &Cleared| {
            sink.lock().unwrap().push(cleared.message().text.clone());
            Ok(())
        }));
        let cell = dir.0.join("cell");
        let go = dir.0.join("go");
        let waits = format!("while [ ! -e '{}' ]; do sleep 0.05; done", go.display());
        std::fs::write(&cell, format!("#!/bin/sh\n{waits}\necho {ANSWER}\n")).unwrap();
        std::fs::set_permissions(&cell, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            config,
            key: MasterKey::generate().unwrap(),
            hub,
            posts,
            dir,
        }
    }

    fn env(&self) -> RunEnv {
        RunEnv {
            spawner: self.dir.0.join("cell"),
            agent_bin: std::path::PathBuf::from("/bin/true"),
            run_root: self.dir.0.join("runs"),
            timeout: Duration::from_secs(60),
            chat_timeout: Duration::from_secs(60),
        }
    }

    /// Each run that goes on, and each that starts after this, answers.
    fn let_go(&self) {
        std::fs::write(self.dir.0.join("go"), "").unwrap();
    }

    /// Runs that start after this wait again.
    fn hold(&self) {
        std::fs::remove_file(self.dir.0.join("go")).unwrap();
    }

    fn store(&self) -> SealedScheduleStore<'_> {
        SealedScheduleStore::new(&self.config.scheduler.root, &self.key)
    }

    /// Removes the schedule `id`, as `by` asks for it.
    fn remove(&self, id: &str, by: Creator) {
        let op = ScheduleOp::Cancel { id: id.to_owned() };
        let said = handle_schedule_op(&self.config, &self.key, &op, ts(DUE), by);
        assert_eq!(said, ScheduleResult::Cancelled);
    }

    /// Keeps the schedule `id`, due as `when` says, asked for by `asked_by`.
    fn schedule(&self, id: &str, when: ScheduleSpec, asked_by: Option<&str>) {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let mut schedule = hatchling_scheduler::validate(
            id.to_owned(),
            when,
            String::from("look at the news"),
            vec![send.clone()],
            String::from("local"),
            &std::collections::BTreeSet::from([send]),
            ts("2026-09-21T12:00:30Z"),
        )
        .unwrap();
        schedule.asked_by = asked_by.map(str::to_owned);
        if id.starts_with("sch-agents") {
            schedule.creator = Creator::Agent;
        }
        assert!(self.store().insert(&schedule).unwrap());
    }

    fn stored(&self, id: &str) -> Option<Schedule> {
        let all = self.store().load().unwrap();
        all.into_iter().find(|schedule| schedule.id == id)
    }

    /// What goes on, as the owner's app lists it, and the schedules whose
    /// last run they stopped.
    fn listed(&self) -> (Vec<ScheduleRun>, Vec<StoppedRun>) {
        let answer = list(&self.config, &self.key);
        let UiActionResult::ScheduleRuns { running, stopped } = answer else {
            unreachable!("another answer");
        };
        (running, stopped)
    }

    /// The schedules with a run that goes on.
    fn at_work(&self) -> Vec<String> {
        let (running, _) = self.listed();
        let mut ids: Vec<String> = running.into_iter().map(|one| one.schedule_id).collect();
        ids.sort_unstable();
        ids
    }

    /// The name of the run of `id` that goes on.
    fn run_of(&self, id: &str) -> String {
        let (running, _) = self.listed();
        let mut of_it = running.into_iter().filter(|one| one.schedule_id == id);
        of_it.next().unwrap().run
    }

    /// Whether a Stop of `run`, of `id`, ended it.
    fn stop(&self, id: &str, run: &str) -> bool {
        let (schedule_id, run) = (id.to_owned(), run.to_owned());
        let said = stop(&self.config, &self.key, id, &run);
        let over = UiActionResult::ScheduleRunOver {
            schedule_id: schedule_id.clone(),
            run: run.clone(),
        };
        if said == over {
            return false;
        }
        assert_eq!(
            said,
            UiActionResult::ScheduleRunStopped { schedule_id, run }
        );
        true
    }

    fn tick<L: Launcher>(&self, runs: &mut Dispatcher<L::Run>, by: &L, now: &str) -> TickReport {
        let (config, key) = (&self.config, &self.key);
        dispatch_once(runs, config, key, Some(&self.hub), by, ts(now)).unwrap()
    }

    /// Takes each run's end as it comes, until none goes on.
    fn take_ends<L: Launcher>(&self, runs: &mut Dispatcher<L::Run>, by: &L) -> TickReport {
        let (config, key) = (&self.config, &self.key);
        let from = Instant::now();
        let mut all = TickReport::default();
        while runs.active() > 0 {
            assert!(from.elapsed() < Duration::from_secs(30), "a run goes on");
            let one = gather_once(runs, config, key, Some(&self.hub), by, ts(DUE)).unwrap();
            all.delivered.extend(one.delivered);
            all.parked.extend(one.parked);
            all.put_back.extend(one.put_back);
            all.stopped.extend(one.stopped);
            all.removed.extend(one.removed);
            std::thread::sleep(Duration::from_millis(10));
        }
        all
    }

    fn posts(&self) -> Vec<String> {
        self.posts.lock().unwrap().clone()
    }

    /// Waits until the run of `id` is done, its answer written, and nobody has
    /// looked at it.
    fn until_done(&self, id: &str) {
        let (from, run) = (Instant::now(), self.run_of(id));
        while !crate::run_launcher::is_done(&self.config.scheduler.root, &run) {
            assert!(from.elapsed() < Duration::from_secs(30), "it goes on");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The stops Activity has: of which schedule, and which run.
    fn stops(&self) -> Vec<(String, String)> {
        self.noted(false)
    }

    /// The runs Activity says ended as their schedule was `removed`, or that
    /// their owner stopped.
    fn noted(&self, removed: bool) -> Vec<(String, String)> {
        let log = crate::run_trail::activity_log(&self.config).unwrap();
        let lines = std::fs::read_to_string(log).unwrap_or_default();
        let events = lines
            .lines()
            .map(|line| serde_json::from_str::<ActivityEvent>(line).unwrap());
        let mut stops = Vec::new();
        for event in events {
            if let SubagentEvent::RunStopped {
                schedule_id,
                removed: was,
            } = event.kind
            {
                if was == removed {
                    stops.push((schedule_id, event.run_id));
                }
            }
        }
        stops
    }

    /// Runs `body` with the broker's own launcher, and its first tick, at
    /// [`DUE`], done.
    fn at_due(&self, body: impl FnOnce(&mut dyn Broker)) {
        std::thread::scope(|scope| {
            let (config, key) = (&self.config, &self.key);
            let by = dispatchers(scope, config, key, Some(&self.hub), self.env());
            let mut broker = Ticks {
                world: self,
                runs: Dispatcher::default(),
                by,
            };
            let _ = broker.tick(DUE);
            body(&mut broker);
        });
    }
}

/// A broker at work, as a test moves it on.
trait Broker {
    /// A tick at `now`.
    fn tick(&mut self, now: &str) -> TickReport;
    /// Takes each run's end as it comes, until none goes on.
    fn take_ends(&mut self) -> TickReport;
    /// Looks at the runs until one has ended, and does nothing more with it.
    fn see_one_end(&mut self);
}

struct Ticks<'w, L: Launcher> {
    world: &'w World,
    runs: Dispatcher<L::Run>,
    by: L,
}

impl<L: Launcher> Broker for Ticks<'_, L> {
    fn tick(&mut self, now: &str) -> TickReport {
        self.world.tick(&mut self.runs, &self.by, now)
    }

    fn take_ends(&mut self) -> TickReport {
        self.world.take_ends(&mut self.runs, &self.by)
    }

    fn see_one_end(&mut self) {
        let from = Instant::now();
        while !self.runs.poll() {
            assert!(from.elapsed() < Duration::from_secs(30), "it goes on");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn each_minute() -> ScheduleSpec {
    ScheduleSpec::Cron {
        expr: String::from("* * * * *"),
        tz: String::from("UTC"),
    }
}

fn once() -> ScheduleSpec {
    ScheduleSpec::Once {
        at: String::from("2026-09-21T12:01"),
        tz: String::from("UTC"),
    }
}

/// The owner stops one of two runs: that one is over, and nothing of it is
/// delivered, told or kept. The other answers. The schedule stays, says that
/// its last run was stopped until its next begins, and runs at its next time.
#[test]
fn one_of_two_runs_stopped_leaves_the_other() {
    let world = World::new("two");
    for id in ["sch-a", "sch-b"] {
        world.schedule(id, each_minute(), None);
    }
    let before = Timestamp::now().as_second();
    world.at_due(|broker| {
        assert_eq!(world.at_work(), ["sch-a", "sch-b"]);
        let (running, stopped) = world.listed();
        assert!(running.iter().all(|one| one.since >= before), "{running:?}");
        assert!(stopped.is_empty(), "{stopped:?}");
        let run = world.run_of("sch-a");
        assert!(world.stop("sch-a", &run), "it goes on");
        assert_eq!(world.at_work(), ["sch-b"]);
        assert!(!world.stop("sch-a", &run), "stopped once");
        world.let_go();
        let ends = broker.take_ends();
        assert_eq!(ends.stopped, ["sch-a"], "{ends:?}");
        assert_eq!(ends.delivered, ["sch-b"], "{ends:?}");
        assert!(ends.parked.is_empty(), "{ends:?}");
        assert!(ends.put_back.is_empty(), "{ends:?}");
        assert_eq!(world.posts(), [ANSWER], "something is said of it");
        assert!(world.store().parked().unwrap().is_empty(), "it's kept");
        assert_eq!(world.stops(), [(String::from("sch-a"), run)]);
        let of_it = StoppedRun {
            schedule_id: String::from("sch-a"),
            due: ts(DUE).as_second(),
        };
        assert_eq!(world.listed(), (Vec::new(), vec![of_it]));
        let due = world.stored("sch-a").unwrap().due();
        assert_eq!(due, Some(ts(NEXT)), "it's tried again, or held");
        let next = broker.tick(NEXT);
        assert_eq!(next.launched.len(), 2, "{next:?}");
        assert!(world.listed().1.is_empty(), "the one before still counts");
        assert_eq!(broker.take_ends().delivered.len(), 2);
    });
}

/// A Stop that names a run that's over ends neither the next one of its
/// schedule, nor another schedule's.
#[test]
fn a_late_stop_leaves_the_next_run_alone() {
    let world = World::new("late");
    world.schedule("sch-a", each_minute(), None);
    world.at_due(|broker| {
        let first = world.run_of("sch-a");
        world.let_go();
        assert_eq!(broker.take_ends().delivered, ["sch-a"]);
        assert!(!world.stop("sch-a", &first), "nothing goes on");
        world.hold();
        let _ = broker.tick(NEXT);
        let second = world.run_of("sch-a");
        assert_ne!(first, second);
        assert!(!world.stop("sch-a", &first), "the next one is stopped");
        assert!(!world.stop("sch-b", &second), "another schedule's is");
        assert_eq!(world.run_of("sch-a"), second, "it goes on");
        world.let_go();
        assert_eq!(broker.take_ends().delivered, ["sch-a"]);
    });
    assert!(world.stops().is_empty(), "one that did nothing is noted");
    assert_eq!(world.posts(), [ANSWER, ANSWER]);
}

/// An answer that came as the owner pressed Stop isn't delivered. Once its end
/// is taken the Stop is too late: it says so, and the answer is delivered.
#[test]
fn a_run_is_stopped_or_its_answer_delivered_and_never_both() {
    for (name, taken) in [("before", false), ("after", true)] {
        let world = World::new(&format!("answer-{name}"));
        world.schedule("sch-a", each_minute(), None);
        world.at_due(|broker| {
            let run = world.run_of("sch-a");
            world.let_go();
            if taken {
                broker.see_one_end();
                assert!(world.at_work().is_empty(), "offered as one to stop");
            } else {
                world.until_done("sch-a");
            }
            assert_eq!(world.stop("sch-a", &run), !taken, "{name}");
            let report = broker.tick(DUE);
            let (answers, stops) = (usize::from(taken), usize::from(!taken));
            assert_eq!(report.delivered.len(), answers, "{name}: {report:?}");
            assert_eq!(report.stopped.len(), stops, "{name}: {report:?}");
            assert_eq!(world.posts().len(), answers, "{name}");
            assert_eq!(world.stops().len(), stops, "{name}");
        });
    }
}

/// Removing a schedule ends its agent's run there and then, as it does a
/// script's, and nothing of it is delivered or kept. Activity says why it
/// ended. Another's goes on.
#[test]
fn removing_a_schedule_ends_its_agents_run() {
    let world = World::new("removed");
    for id in ["sch-gone", "sch-stays"] {
        world.schedule(id, each_minute(), None);
    }
    world.at_due(|broker| {
        let other = World::new("removed-elsewhere");
        other.schedule("sch-stays", each_minute(), None);
        other.remove("sch-stays", Creator::Owner);
        let run = world.run_of("sch-gone");
        world.remove("sch-gone", Creator::Owner);
        assert_eq!(world.at_work(), ["sch-stays"]);
        assert_eq!(world.noted(true), [(String::from("sch-gone"), run)]);
        assert!(world.stops().is_empty(), "its owner didn't stop it");
        world.let_go();
        let ends = broker.take_ends();
        assert_eq!(ends.stopped, ["sch-gone"], "{ends:?}");
        assert_eq!(ends.delivered, ["sch-stays"], "{ends:?}");
    });
    assert_eq!(world.posts(), [ANSWER]);
    assert!(world.store().parked().unwrap().is_empty(), "it's kept");
    assert!(world.stored("sch-gone").is_none());
}

/// An answer that was written as its schedule was removed, and that nobody had
/// looked at yet, is delivered all the same: that run was over by itself.
#[test]
fn a_removal_leaves_an_answer_that_was_written() {
    let world = World::new("removed-done");
    world.schedule("sch-a", each_minute(), None);
    world.at_due(|broker| {
        world.let_go();
        world.until_done("sch-a");
        world.remove("sch-a", Creator::Owner);
        let ends = broker.take_ends();
        assert_eq!(ends.delivered, ["sch-a"], "{ends:?}");
        assert!(ends.stopped.is_empty(), "{ends:?}");
    });
    assert_eq!(world.posts(), [ANSWER]);
    assert!(
        world.noted(true).is_empty(),
        "it's said to have been stopped"
    );
}

/// Another session may remove what an agent scheduled, which ends its run as
/// the owner's removal does, and Activity says so. What the run had asked to do
/// later is held for the owner at once: a restart would let it go.
#[test]
fn a_removal_holds_what_the_run_had_asked_for() {
    let world = World::new("removed-later");
    world.schedule("sch-agents", each_minute(), None);
    world.at_due(|broker| {
        let run = world.run_of("sch-agents");
        world.schedule("sch-later", once(), Some(&run));
        world.remove("sch-agents", Creator::Agent);
        let fire = world.stored("sch-later").unwrap().ledger.occurrence;
        let held = Some(OccurrenceState::Stopped { started: false });
        assert_eq!(fire.map(|fire| fire.state), held);
        assert_eq!(world.noted(true), [(String::from("sch-agents"), run)]);
        let _ = broker.take_ends();
    });
    assert!(world.posts().is_empty());
}

/// What fires once is done once its run is stopped: it's gone, and isn't held
/// for the owner.
#[test]
fn a_stopped_run_of_what_fires_once_is_its_last() {
    let world = World::new("once");
    world.schedule("sch-once", once(), None);
    world.at_due(|broker| {
        assert!(world.stop("sch-once", &world.run_of("sch-once")));
        let ends = broker.take_ends();
        assert_eq!(ends.stopped, ["sch-once"], "{ends:?}");
        assert_eq!(ends.removed, ["sch-once"], "{ends:?}");
    });
    assert!(world.stored("sch-once").is_none());
    assert!(world.posts().is_empty());
}

/// What the run had asked to do later is held for the owner as they stop it,
/// before its end is taken: a restart between would let it go.
#[test]
fn a_stop_holds_what_the_run_had_asked_for() {
    let world = World::new("later");
    world.schedule("sch-a", each_minute(), None);
    world.at_due(|broker| {
        let run = world.run_of("sch-a");
        world.schedule("sch-later", once(), Some(&run));
        assert!(world.stop("sch-a", &run));
        let fire = world.stored("sch-later").unwrap().ledger.occurrence;
        let held = Some(OccurrenceState::Stopped { started: false });
        assert_eq!(fire.map(|fire| fire.state), held);
        let _ = broker.take_ends();
    });
}
