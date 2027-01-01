//! Component: the dispatcher against a fake clock, an in-memory store,
//! a scripted launcher, and a scripted delivery path.
//!
//! Every test is deterministic: time only moves when a test passes a
//! later `now` to `tick`, and a run finishes only when its test says so.
#![allow(
    clippy::unwrap_used,
    reason = "fixtures: a failed setup must fail the calling test loudly"
)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use hatchling_core::ui::ChatMemory::{Separate, Shared};
use hatchling_core::{HookSource, ScheduleGrant, ScheduleSpec};
use hatchling_scheduler::dispatcher::PAUSED_BEFORE_START;
use hatchling_scheduler::{
    Claim, ComesBack, Creator, Delivery, Dispatcher, Ending, FailureNotice, FollowupParent, Hook,
    InFlight, Launcher, MAX_FOLLOWUP_DEPTH, MISSED_GRACE_SECS, ModelHold, Occurrence,
    OccurrenceState, Parked, Past, Pause, Run, RunRequest, SCRIPT_FAILURES, Schedule,
    ScheduledScript, SentTo, Services, Store, TaskBy, TickReport, Timestamp, WaitNotice, validate,
    validate_followup, validate_space_task,
};

/// An in-memory store.
#[derive(Default)]
struct MemStore {
    schedules: RefCell<BTreeMap<String, Schedule>>,
    hooks: RefCell<Vec<Hook>>,
    parked: RefCell<Vec<Parked>>,
    /// The next write this store fails, by its role (WO-025): `cadence`
    /// for the write that moves a schedule to its next fire, `landed` for
    /// a claim that is written and then fails (its sync did), `record` for
    /// the write that moves a claimed fire on, `recorded` for one of those
    /// that is written and then fails, `park` for the one that
    /// keeps an undelivered result.
    fail_next: RefCell<Option<&'static str>>,
    /// Whether the place for parked results is full: every park fails
    /// while it is.
    full: RefCell<bool>,
    /// Whether every write that lets a fire go fails, until it's unset: a
    /// tick may try more than once.
    stuck: RefCell<bool>,
}

impl MemStore {
    /// Whether the next write of `role` fails, which it does once.
    fn fails(&self, role: &'static str) -> bool {
        let mut fail = self.fail_next.borrow_mut();
        if *fail == Some(role) {
            *fail = None;
            return true;
        }
        false
    }

    /// Whether the store still accounts for a fire of `id`: its
    /// schedule, or a result kept for the user.
    fn accounts_for(&self, id: &str) -> bool {
        self.schedules.borrow().contains_key(id)
            || self
                .parked
                .borrow()
                .iter()
                .any(|parked| parked.schedule_id == id)
    }

    /// Applies `change` to the latest record of `id` when it still holds
    /// the fire due at `due`, moving its revision on.
    fn change_fire(&self, id: &str, due: i64, change: impl FnOnce(&mut Schedule)) -> bool {
        let mut schedules = self.schedules.borrow_mut();
        let Some(stored) = schedules.get_mut(id) else {
            return false;
        };
        if stored.ledger.occurrence.as_ref().map(|fire| fire.due) != Some(due) {
            return false;
        }
        change(stored);
        stored.ledger.revision += 1;
        true
    }
}

impl Store for MemStore {
    type Error = String;

    fn load(&self) -> Result<Vec<Schedule>, String> {
        if self.fails("load") {
            return Err(String::from("a record can't be read"));
        }
        Ok(self.schedules.borrow().values().cloned().collect())
    }

    fn claim_due(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        next_due: Option<i64>,
        missed: bool,
    ) -> Result<Claim, String> {
        if self.fails("cadence") {
            return Err(String::from("the disk is full"));
        }
        let mut schedules = self.schedules.borrow_mut();
        let Some(stored) = schedules.get_mut(id) else {
            return Ok(Claim::NotDue);
        };
        if stored.ledger.revision != revision || stored.next_due != due || stored.ledger.exhausted {
            return Ok(Claim::NotDue);
        }
        if stored.ledger.occurrence.is_some() {
            return Ok(Claim::Full);
        }
        stored.ledger.occurrence = Some(Occurrence {
            due,
            missed,
            state: OccurrenceState::Claimed,
        });
        stored.ledger.retried = false;
        match next_due {
            Some(next) => stored.next_due = next,
            None => stored.ledger.exhausted = true,
        }
        stored.ledger.revision += 1;
        if self.fails("landed") {
            return Err(String::from("the claim was written, but its sync failed"));
        }
        Ok(Claim::Claimed)
    }

    fn skip_due(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        next_due: Option<i64>,
    ) -> Result<bool, String> {
        if self.fails("cadence") {
            return Err(String::from("the disk is full"));
        }
        let mut schedules = self.schedules.borrow_mut();
        let Some(stored) = schedules.get_mut(id) else {
            return Ok(false);
        };
        if stored.ledger.revision != revision || stored.next_due != due {
            return Ok(false);
        }
        match next_due {
            Some(next) => stored.next_due = next,
            None => stored.ledger.exhausted = true,
        }
        stored.ledger.revision += 1;
        Ok(true)
    }

    fn record(&self, id: &str, due: i64, state: OccurrenceState) -> Result<bool, String> {
        if self.fails("record") {
            return Err(String::from("the disk is full"));
        }
        let changed = self.change_fire(id, due, |stored| {
            if let Some(fire) = stored.ledger.occurrence.as_mut() {
                fire.state = state;
            }
        });
        if self.fails("recorded") {
            return Err(String::from("the record was written, but its sync failed"));
        }
        Ok(changed)
    }

    fn resolve(&self, id: &str, due: i64, parked: Option<&Parked>) -> Result<bool, String> {
        if *self.stuck.borrow() {
            return Err(String::from("the disk is full"));
        }
        let holds = self
            .schedules
            .borrow()
            .get(id)
            .and_then(|stored| stored.ledger.occurrence.as_ref())
            .is_some_and(|fire| fire.due == due);
        if !holds {
            return Ok(false);
        }
        if let Some(parked) = parked {
            self.park(parked)?;
        }
        let exhausted = self.change_fire(id, due, |stored| stored.ledger.resolve())
            && self
                .schedules
                .borrow()
                .get(id)
                .is_some_and(|stored| stored.ledger.exhausted);
        if exhausted {
            self.schedules.borrow_mut().remove(id);
        }
        Ok(true)
    }

    fn put_back(&self, id: &str, due: i64, retried: bool) -> Result<bool, String> {
        if self.fails("put_back") {
            return Err(String::from("the disk is full"));
        }
        Ok(self.change_fire(id, due, |stored| {
            stored.ledger.occurrence = None;
            stored.ledger.exhausted = false;
            stored.ledger.retried = retried;
            stored.next_due = due;
        }))
    }

    fn hold_in_flight(&self, _of: Option<&[String]>) -> Result<InFlight, String> {
        let mut held = Vec::new();
        for stored in self.schedules.borrow_mut().values_mut() {
            if let Some(fire) = stored.ledger.occurrence.as_mut() {
                let started = match fire.state {
                    OccurrenceState::Claimed => false,
                    OccurrenceState::Running => true,
                    OccurrenceState::Finished { .. }
                    | OccurrenceState::Unknown { .. }
                    | OccurrenceState::Stopped { .. } => continue,
                };
                fire.state = OccurrenceState::Unknown { started };
                stored.ledger.revision += 1;
                held.push(stored.id.clone());
            }
        }
        Ok(InFlight {
            held,
            left: Vec::new(),
        })
    }

    fn hold_hook(&self, id: &str) -> Result<bool, String> {
        if self.fails("hook") {
            return Err(String::from("the disk is full"));
        }
        let mut hooks = self.hooks.borrow_mut();
        let Some(hook) = hooks.iter_mut().find(|hook| hook.id == id) else {
            return Ok(false);
        };
        hook.held = true;
        Ok(true)
    }

    fn remove(&self, id: &str) -> Result<bool, String> {
        Ok(self.schedules.borrow_mut().remove(id).is_some())
    }

    fn hooks(&self) -> Result<Vec<Hook>, String> {
        if self.fails("hooks") {
            return Err(String::from("the disk failed"));
        }
        Ok(self.hooks.borrow().clone())
    }

    /// Keeps each copy it's given, so a test can count them: it's the sealed
    /// store that keeps the same one once.
    fn park(&self, parked: &Parked) -> Result<(), String> {
        if self.fails("park") || *self.full.borrow() {
            return Err(String::from("the disk is full"));
        }
        let mut kept = self.parked.borrow_mut();
        let same = |old: &Parked| {
            (&old.schedule_id, old.due, &old.text)
                == (&parked.schedule_id, parked.due, &parked.text)
        };
        if !kept.iter().any(same) {
            kept.retain(|earlier| !parked.replaces(earlier));
            kept.push(parked.clone());
        }
        Ok(())
    }
}

/// A run whose outcome the test sets, and how it ended when it failed.
#[derive(Clone, Default)]
struct FakeRun {
    outcome: Rc<RefCell<Option<Result<String, String>>>>,
    ending: Rc<RefCell<Option<Ending>>>,
    /// Whether its model answered it, though it failed after.
    answered: Rc<RefCell<bool>>,
}

impl FakeRun {
    fn finish(&self, outcome: Result<&str, &str>) {
        *self.outcome.borrow_mut() = Some(outcome.map(str::to_owned).map_err(str::to_owned));
    }

    /// Ends it as a run stopped for trying to send a secret to a website.
    fn stop(&self) {
        *self.ending.borrow_mut() = Some(Ending::Stopped(SentTo::Website));
        self.finish(Err("Hatchling stopped this run"));
    }

    /// Ends it as a run its owner stopped.
    fn stop_by_owner(&self) {
        *self.ending.borrow_mut() = Some(Ending::OwnerStopped);
        self.finish(Err("You stopped it."));
    }

    /// Ends it as a run whose model's provider refused the key, once it had
    /// `acted`, or before it did anything.
    fn refuse(&self, acted: bool) {
        *self.ending.borrow_mut() = Some(Ending::KeyRefused { acted });
        self.finish(Err("the model's provider refused Hatchling's key"));
    }

    /// Ends it as a run whose model's calls were used up before one was
    /// answered, `until` then.
    fn use_up(&self, until: &str) {
        let until = ts(until).as_second();
        *self.ending.borrow_mut() = Some(Ending::CallsUsedUp { until });
        self.finish(Err("the model's calls are used up"));
    }
}

impl Run for FakeRun {
    fn poll(&mut self) -> Option<Result<String, String>> {
        self.outcome.borrow_mut().take()
    }

    fn ending(&self) -> Option<Ending> {
        *self.ending.borrow()
    }

    fn answered(&self) -> bool {
        *self.answered.borrow()
    }
}

/// Records every request and hands back a controllable run.
#[derive(Default)]
struct FakeLauncher {
    requests: RefCell<Vec<RunRequest>>,
    runs: RefCell<Vec<FakeRun>>,
    refuse: bool,
    /// The approved scripts it was asked to run, by their hash.
    scripts: RefCell<Vec<String>>,
    /// Whether the computer that runs scripts is in use.
    busy: bool,
    /// The runs that were told it's their last try, by their place.
    last_tries: RefCell<Vec<usize>>,
}

impl Launcher for FakeLauncher {
    type Run = FakeRun;

    fn launch(&self, request: RunRequest) -> Result<FakeRun, String> {
        self.requests.borrow_mut().push(request);
        if self.refuse {
            return Err(String::from("no cell available"));
        }
        let run = FakeRun::default();
        self.runs.borrow_mut().push(run.clone());
        Ok(run)
    }

    fn launch_last(&self, request: RunRequest) -> Result<FakeRun, String> {
        self.last_tries.borrow_mut().push(self.runs.borrow().len());
        self.launch(request)
    }

    fn script_may_start(&self) -> bool {
        !self.busy
    }

    fn launch_script(&self, _: RunRequest, script: &ScheduledScript) -> Result<FakeRun, String> {
        self.scripts.borrow_mut().push(script.sha256.clone());
        let run = FakeRun::default();
        self.runs.borrow_mut().push(run.clone());
        Ok(run)
    }
}

impl FakeLauncher {
    fn run(&self, index: usize) -> FakeRun {
        self.runs.borrow().get(index).cloned().unwrap()
    }
}

/// Delivers into a log, failing the first `fail` attempts.
#[derive(Default)]
struct FakeDelivery {
    delivered: RefCell<Vec<(String, String)>>,
    /// Where each answer it was given was asked for.
    asked_in: RefCell<Vec<Option<hatchling_scheduler::AskedIn>>>,
    /// What it was given as printed by a script.
    printed: RefCell<Vec<String>>,
    attempts: RefCell<usize>,
    fail: usize,
    /// Each wait for memory it told of.
    waits: RefCell<Vec<(String, WaitNotice)>>,
    /// Each failed run it told of.
    failures: RefCell<Vec<FailureNotice>>,
    /// Whether nobody is there to be told: every notice of one fails.
    unheard: bool,
}

impl Delivery for FakeDelivery {
    fn deliver_scheduled(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        asked_in: Option<&hatchling_scheduler::AskedIn>,
    ) -> Result<bool, String> {
        self.asked_in.borrow_mut().push(asked_in.cloned());
        // As the broker's does in the main chat: which chat it's of is said
        // by whoever delivers it.
        let text = asked_in.map_or_else(|| text.to_owned(), |asked| asked.told(text));
        self.deliver_answer(channel, &text, run, false)
    }

    fn deliver_printed(
        &self,
        channel: &str,
        text: &str,
        asked_in: Option<&hatchling_scheduler::AskedIn>,
    ) -> Result<bool, String> {
        self.printed.borrow_mut().push(text.to_owned());
        self.deliver_scheduled(channel, text, None, asked_in)
    }

    fn deliver(&self, channel: &str, text: &str) -> Result<(), String> {
        let attempt = {
            let mut attempts = self.attempts.borrow_mut();
            *attempts += 1;
            *attempts
        };
        if attempt <= self.fail {
            return Err(format!("attempt {attempt} failed"));
        }
        self.delivered
            .borrow_mut()
            .push((channel.to_owned(), text.to_owned()));
        Ok(())
    }

    fn notify_failure(&self, _channel: &str, failure: &FailureNotice) -> Result<(), String> {
        if self.unheard {
            return Err(String::from("no client is attached"));
        }
        self.failures.borrow_mut().push(failure.clone());
        Ok(())
    }

    fn notify_waited(&self, channel: &str, waited: &WaitNotice) -> Result<(), String> {
        self.waits
            .borrow_mut()
            .push((channel.to_owned(), waited.clone()));
        Ok(())
    }
}

fn ts(rfc3339: &str) -> Timestamp {
    rfc3339.parse().unwrap()
}

fn send(channel: &str) -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    }
}

fn egress(destination: &str) -> ScheduleGrant {
    ScheduleGrant::Egress {
        destination: destination.to_owned(),
    }
}

fn held() -> BTreeSet<ScheduleGrant> {
    BTreeSet::from([send("local"), egress("api.example.com:443")])
}

/// Creates and stores a schedule, created at `now`, as the broker does.
fn schedule(store: &MemStore, id: &str, when: ScheduleSpec, now: &str) -> Schedule {
    let created = validate(
        id.to_owned(),
        when,
        String::from("summarize the inbox"),
        vec![send("local"), egress("api.example.com:443")],
        String::from("local"),
        &held(),
        ts(now),
    )
    .unwrap();
    store
        .schedules
        .borrow_mut()
        .insert(id.to_owned(), created.clone());
    created
}

fn cron(expr: &str, tz: &str) -> ScheduleSpec {
    ScheduleSpec::Cron {
        expr: expr.to_owned(),
        tz: tz.to_owned(),
    }
}

struct World {
    store: MemStore,
    launcher: FakeLauncher,
    delivery: FakeDelivery,
    held: BTreeSet<ScheduleGrant>,
    authenticated: BTreeSet<String>,
    dispatcher: Dispatcher<FakeRun>,
    paused: Pause,
    /// How many times the owner has paused.
    pauses: u64,
    memory_low: bool,
    model: ModelHold,
}

impl World {
    fn new() -> Self {
        Self {
            store: MemStore::default(),
            launcher: FakeLauncher::default(),
            delivery: FakeDelivery::default(),
            held: held(),
            authenticated: BTreeSet::from([String::from("local")]),
            dispatcher: Dispatcher::default(),
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        }
    }

    fn tick(&mut self, now: &str) -> TickReport {
        self.tick_with(now, &[])
    }

    /// A tick with these events observed outside the dispatcher.
    fn tick_with(&mut self, now: &str, events: &[HookSource]) -> TickReport {
        self.try_tick_with(now, events).unwrap()
    }

    /// A tick the store may fail.
    fn try_tick_with(&mut self, now: &str, events: &[HookSource]) -> Result<TickReport, String> {
        let services = Services {
            store: &self.store,
            launcher: &self.launcher,
            delivery: &self.delivery,
            held: &self.held,
            events,
            authenticated: &self.authenticated,
            paused: self.paused,
            pauses: self.pauses,
            memory_low: self.memory_low,
            model: self.model,
        };
        self.dispatcher.tick(ts(now), &services)
    }

    /// A look between ticks, as the broker takes it.
    fn gather(&mut self, now: &str) -> TickReport {
        if !self.dispatcher.poll() {
            return TickReport::default();
        }
        let services = Services {
            store: &self.store,
            launcher: &self.launcher,
            delivery: &self.delivery,
            held: &self.held,
            events: &[],
            authenticated: &self.authenticated,
            paused: self.paused,
            pauses: self.pauses,
            memory_low: self.memory_low,
            model: self.model,
        };
        self.dispatcher.gather(ts(now), &services).unwrap()
    }

    fn requests(&self) -> Vec<RunRequest> {
        self.launcher.requests.borrow().clone()
    }

    /// Stores a hook as the broker does after validating it.
    fn hook(&self, id: &str, source: HookSource, grants: Vec<ScheduleGrant>) {
        self.store.hooks.borrow_mut().push(Hook {
            id: id.to_owned(),
            source,
            task: format!("task of {id}"),
            grants,
            channel: String::from("local"),
            held: false,
        });
    }

    fn next_due(&self, id: &str) -> Option<String> {
        self.store
            .schedules
            .borrow()
            .get(id)
            .and_then(Schedule::due)
            .map(|t| t.to_string())
    }
}

#[test]
fn a_cron_schedule_fires_at_its_minute_and_delivers_to_its_channel() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("30 9 * * *", "Europe/Berlin"),
        "2026-09-21T12:00:00Z",
    );
    // 09:30 Berlin is 07:30Z. A minute early: nothing.
    assert_eq!(world.tick("2026-09-22T07:29:00Z"), TickReport::default());
    // At the minute: one run, on time, with the schedule's grants.
    let report = world.tick("2026-09-22T07:30:05Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    let request = world.launcher.requests.borrow().first().cloned().unwrap();
    assert_eq!(request.task, "summarize the inbox");
    assert_eq!(
        request.grants,
        [send("local"), egress("api.example.com:443")]
    );
    assert_eq!(request.due, ts("2026-09-22T07:30:00Z"));
    assert!(!request.missed);
    assert_eq!(request.space, None, "an ordinary schedule has no space");
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-23T07:30:00Z"));
    // The run finishes; the next tick delivers its output.
    world.launcher.run(0).finish(Ok("3 new messages"));
    let report = world.tick("2026-09-22T07:31:00Z");
    assert_eq!(report.delivered, ["s"]);
    assert_eq!(
        *world.delivery.delivered.borrow(),
        [(String::from("local"), String::from("3 new messages"))]
    );
    assert_eq!(world.dispatcher.active(), 0);
}

#[test]
fn a_space_tasks_run_is_bound_to_its_space_and_holds_only_what_is_still_held() {
    let mut world = World::new();
    // The space holds both grants; the creator has since lost egress.
    let space_grants = held();
    let task = validate_space_task(
        String::from("sch-t"),
        "spc-1",
        String::from("water the plants"),
        vec![send("local"), egress("api.example.com:443")],
        String::from("local"),
        &space_grants,
        ts("2026-09-21T12:00:00Z"),
    )
    .unwrap();
    assert_eq!(task.space.as_deref(), Some("spc-1"));
    assert_eq!(task.next_due, ts("2026-09-21T12:00:01Z").as_second());
    world
        .store
        .schedules
        .borrow_mut()
        .insert(String::from("sch-t"), task);
    world.held = BTreeSet::from([send("local")]);
    let report = world.tick("2026-09-21T12:00:01Z");
    assert_eq!(report.launched, [(String::from("sch-t"), false)]);
    assert_eq!(world.next_due("sch-t"), None, "a one-shot");
    let request = world.requests().first().cloned().unwrap();
    assert_eq!(request.space.as_deref(), Some("spc-1"));
    assert_eq!(request.grants, [send("local")]);
    assert_eq!(request.task, "water the plants");
}

#[test]
fn a_space_task_holds_only_what_its_space_holds() {
    let space_grants = BTreeSet::from([send("local")]);
    let refused = validate_space_task(
        String::from("sch-t"),
        "spc-1",
        String::from("t"),
        vec![send("local"), egress("api.example.com:443")],
        String::from("local"),
        &space_grants,
        ts("2026-09-21T12:00:00Z"),
    );
    assert_eq!(
        refused.map(|schedule| schedule.id),
        Err(hatchling_core::ScheduleRefusal::ExceedsGrants)
    );
}

#[test]
fn the_dispatcher_debugs_its_run_count() {
    let mut world = World::new();
    assert_eq!(
        format!("{:?}", world.dispatcher),
        "Dispatcher { active: 0, uncertain: 0, events: 0, pauses: 0, short: Short(None), waiting: 0, told: 0, refused: 0, used_up: 0, too_large: 0, calls: false }"
    );
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    assert_eq!(
        format!("{:?}", world.dispatcher),
        "Dispatcher { active: 1, uncertain: 0, events: 0, pauses: 0, short: Short(None), waiting: 0, told: 0, refused: 0, used_up: 0, too_large: 0, calls: false }"
    );
}

#[test]
fn a_one_shot_fires_once_and_is_removed() {
    let mut world = World::new();
    schedule(
        &world.store,
        "once",
        ScheduleSpec::Once {
            at: String::from("2026-10-01T09:00"),
            tz: String::from("UTC"),
        },
        "2026-09-21T12:00:00Z",
    );
    let report = world.tick("2026-10-01T09:00:00Z");
    assert_eq!(report.launched, [(String::from("once"), false)]);
    // Its fire is claimed, and it is due no more; it stays, with that
    // fire, until the fire's result is resolved (WO-025).
    assert!(report.removed.is_empty());
    assert_eq!(world.next_due("once"), None);
    world.launcher.run(0).finish(Ok("done"));
    let report = world.tick("2026-10-01T09:01:00Z");
    assert_eq!(report.delivered, ["once"]);
    assert_eq!(report.removed, ["once"]);
    assert!(world.store.schedules.borrow().is_empty());
    assert_eq!(world.tick("2026-10-02T09:00:00Z"), TickReport::default());
    assert_eq!(world.launcher.requests.borrow().len(), 1);
}

#[test]
fn a_grant_revoked_before_the_fire_is_withheld_from_the_run() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    // The egress grant is revoked after creation.
    world.held = BTreeSet::from([send("local")]);
    let report = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    assert_eq!(
        report.revoked,
        [(String::from("s"), egress("api.example.com:443"))]
    );
    let request = world.launcher.requests.borrow().first().cloned().unwrap();
    assert_eq!(request.grants, [send("local")], "the run cannot use it");
}

#[test]
fn a_revoked_channel_send_parks_the_output_instead_of_delivering() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.held = BTreeSet::from([egress("api.example.com:443")]);
    world.launcher.run(0).finish(Ok("the report"));
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.parked, ["s"]);
    assert!(world.delivery.delivered.borrow().is_empty());
    let parked = world.store.parked.borrow().first().cloned().unwrap();
    assert_eq!(parked.text, "the report");
    assert_eq!(parked.channel, "local");
    assert_eq!(parked.due, ts("2026-09-21T13:00:00Z").as_second());
    assert!(parked.reason.contains("revoked"), "{}", parked.reason);
}

#[test]
fn an_overlapping_fire_is_skipped_so_runs_never_stack() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("* * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    assert_eq!(world.tick("2026-09-21T12:01:00Z").launched.len(), 1);
    // The run is still going for three more minutes: each fire skips.
    for minute in ["02", "03", "04"] {
        let report = world.tick(&format!("2026-09-21T12:{minute}:00Z"));
        assert_eq!(report.skipped, ["s"], "12:{minute}");
        assert!(report.launched.is_empty(), "12:{minute}");
        assert_eq!(world.dispatcher.active(), 1);
    }
    // It finishes: the next fire launches again, and delivers the first.
    world.launcher.run(0).finish(Ok("slow"));
    let report = world.tick("2026-09-21T12:05:00Z");
    assert_eq!(report.delivered, ["s"]);
    assert_eq!(report.launched, [(String::from("s"), false)]);
    assert_eq!(
        world.launcher.requests.borrow().len(),
        2,
        "never more than one at a time"
    );
}

#[test]
fn missed_fires_fire_once_flagged_then_resume_the_cadence() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    // The broker was down from before 13:00 until 17:20: four missed.
    let report = world.tick("2026-09-21T17:20:00Z");
    assert_eq!(
        report.launched,
        [(String::from("s"), true)],
        "one fire, flagged"
    );
    let request = world.launcher.requests.borrow().first().cloned().unwrap();
    assert!(request.missed);
    assert_eq!(
        request.due,
        ts("2026-09-21T13:00:00Z"),
        "the oldest missed fire"
    );
    // The cadence resumes from now, not from the missed fires.
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-21T18:00:00Z"));
    world.launcher.run(0).finish(Ok("late"));
    world.tick("2026-09-21T17:21:00Z");
    let report = world.tick("2026-09-21T18:00:10Z");
    assert_eq!(
        report.launched,
        [(String::from("s"), false)],
        "on time again"
    );
    assert_eq!(world.launcher.requests.borrow().len(), 2);
}

#[test]
fn lateness_under_the_grace_is_on_time_and_at_it_is_missed() {
    let mut world = World::new();
    schedule(
        &world.store,
        "a",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    let report = world.tick("2026-09-21T13:00:59Z");
    assert_eq!(report.launched, [(String::from("a"), false)]);
    let mut world = World::new();
    schedule(
        &world.store,
        "b",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.launched, [(String::from("b"), true)]);
    assert_eq!(MISSED_GRACE_SECS, 60);
}

#[test]
fn a_failed_delivery_is_retried_once_then_parked() {
    let mut world = World::new();
    world.delivery.fail = 1;
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Ok("first"));
    assert_eq!(
        world.tick("2026-09-21T13:01:00Z").delivered,
        ["s"],
        "the retry landed"
    );
    assert_eq!(*world.delivery.attempts.borrow(), 2);

    let mut world = World::new();
    world.delivery.fail = 2;
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Ok("lost?"));
    assert_eq!(world.tick("2026-09-21T13:01:00Z").parked, ["s"]);
    assert_eq!(*world.delivery.attempts.borrow(), 2, "one retry, no more");
    let parked = world.store.parked.borrow().first().cloned().unwrap();
    assert_eq!(parked.text, "lost?");
    assert!(
        parked.reason.contains("attempt 2 failed"),
        "{}",
        parked.reason
    );
}

#[test]
fn failed_and_unstarted_runs_are_parked_not_dropped() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Err("the model timed out"));
    assert_eq!(world.tick("2026-09-21T13:01:00Z").parked, ["s"]);
    let parked = world.store.parked.borrow().first().cloned().unwrap();
    assert_eq!(parked.text, "the model timed out");
    assert_eq!(parked.reason, "the run failed");

    let mut world = World::new();
    world.launcher.refuse = true;
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    let report = world.tick("2026-09-21T13:00:00Z");
    assert!(report.launched.is_empty());
    assert_eq!(report.parked, ["s"]);
    assert_eq!(world.dispatcher.active(), 0);
    let parked = world.store.parked.borrow().first().cloned().unwrap();
    assert_eq!(parked.reason, "the run did not start");
    assert_eq!(parked.due, ts("2026-09-21T13:00:00Z").as_second());
    // The cadence still moved on.
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-21T14:00:00Z"));
}

#[test]
fn a_schedule_that_cannot_be_evaluated_is_removed_loudly() {
    let mut world = World::new();
    let mut broken = schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    broken.when = cron("0 * * * *", "Mars/Olympus");
    world
        .store
        .schedules
        .borrow_mut()
        .insert(String::from("s"), broken);
    let report = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(report.removed, ["s"]);
    assert!(report.launched.is_empty());
    assert!(world.store.schedules.borrow().is_empty());
}

#[test]
fn only_due_schedules_fire_and_a_cancel_mid_run_is_respected() {
    let mut world = World::new();
    schedule(
        &world.store,
        "hourly",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    schedule(
        &world.store,
        "daily",
        cron("0 9 * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    let report = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(report.launched, [(String::from("hourly"), false)]);
    assert_eq!(
        world.next_due("daily").as_deref(),
        Some("2026-09-22T09:00:00Z")
    );
    // Cancelled while its run is active: the output is still delivered,
    // and the schedule does not come back.
    world.store.remove("hourly").unwrap();
    world.launcher.run(0).finish(Ok("last one"));
    assert_eq!(world.tick("2026-09-21T13:05:00Z").delivered, ["hourly"]);
    assert_eq!(world.tick("2026-09-21T14:00:00Z"), TickReport::default());
    assert!(world.next_due("hourly").is_none());
}

/// Stores `s`, due every hour, which runs a script that has failed
/// `failures` times in a row.
fn scripted(world: &World, failures: u32) {
    let hourly = cron("0 * * * *", "UTC");
    let mut made = schedule(&world.store, "s", hourly, "2026-09-21T12:00:00Z");
    made.task_shown = true;
    made.script = Some(ScheduledScript {
        name: String::from("Rain check"),
        path: String::from("/workspace/rain.py"),
        sha256: String::from("abc"),
        bytes: 3,
        limit_secs: 120,
        failures,
        ..ScheduledScript::default()
    });
    let mut schedules = world.store.schedules.borrow_mut();
    schedules.insert(String::from("s"), made);
}

/// A schedule that's a script's runs that script, and never an agent with
/// its name as a task. What it printed is delivered; nothing is, when it
/// printed nothing (WO-079).
#[test]
fn a_scripts_schedule_runs_the_script_and_no_agent() {
    let mut world = World::new();
    scripted(&world, 0);
    let report = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    assert_eq!(*world.launcher.scripts.borrow(), ["abc"]);
    assert!(world.requests().is_empty(), "an agent was given its name");
    world.launcher.run(0).finish(Ok("dry"));
    assert_eq!(world.tick("2026-09-21T13:01:00Z").delivered, ["s"]);
    assert_eq!(world.delivery.delivered.borrow().len(), 1);
    assert_eq!(*world.delivery.printed.borrow(), ["dry"], "as an agent's");
    // The next one prints nothing: it's over, and the chat hears nothing.
    let _ = world.tick("2026-09-21T14:00:00Z");
    world.launcher.run(1).finish(Ok(""));
    let _ = world.tick("2026-09-21T14:01:00Z");
    assert_eq!(world.delivery.delivered.borrow().len(), 1, "it was told");
    assert_eq!(world.dispatcher.active(), 0);
    assert!(fire_of(&world, "s").is_none(), "its fire isn't over");
    assert!(world.store.parked.borrow().is_empty(), "it was kept");
}

/// Its owner is told of a script by its name, when it had to wait for memory
/// and when its run failed: never by what its record has for a task (WO-079).
#[test]
fn a_script_is_told_of_by_its_name() {
    let mut world = World::new();
    scripted(&world, 0);
    world.memory_low = true;
    let waits = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(waits.waiting, ["s"]);
    for minute in 1..=25 {
        world.memory_low = minute < 25;
        let _ = world.tick(&format!("2026-09-21T13:{minute:02}:00Z"));
    }
    let name = Some(String::from("Rain check"));
    let told: Vec<_> = {
        let waits = world.delivery.waits.borrow();
        waits.iter().map(|(_, told)| told.task.clone()).collect()
    };
    assert_eq!(told, std::slice::from_ref(&name), "its wait");
    *world.launcher.run(0).ending.borrow_mut() = Some(Ending::Paused);
    world.launcher.run(0).finish(Err(PAUSED_BEFORE_START));
    let _ = world.tick("2026-09-21T13:26:00Z");
    let told: Vec<_> = {
        let failures = world.delivery.failures.borrow();
        failures.iter().map(|told| told.task.clone()).collect()
    };
    assert_eq!(told, [name], "its failure");
}

/// An agent's run that ends with nothing to say is delivered as before.
#[test]
fn an_agents_empty_answer_is_still_delivered() {
    let mut world = World::new();
    let hourly = cron("0 * * * *", "UTC");
    schedule(&world.store, "s", hourly, "2026-09-21T12:00:00Z");
    let _ = world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Ok(""));
    let _ = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(world.delivery.delivered.borrow().len(), 1);
}

/// While the computer is in use a due script isn't claimed, and holds
/// nothing else back; then it runs, once, and its run is told it's late.
#[test]
fn a_due_script_waits_unclaimed_for_the_computer() {
    let mut world = World::new();
    scripted(&world, 0);
    let hourly = cron("0 * * * *", "UTC");
    schedule(&world.store, "other", hourly, "2026-09-21T12:00:00Z");
    world.launcher.busy = true;
    let report = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(report.launched, [(String::from("other"), false)]);
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-21T13:00:00Z"));
    assert!(fire_of(&world, "s").is_none(), "it was claimed");
    world.launcher.busy = false;
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.launched, [(String::from("s"), true)]);
    assert_eq!(world.launcher.scripts.borrow().len(), 1);
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-21T14:00:00Z"));
}

/// Three failures in a row, and it's due no more; two, and it is.
#[test]
fn a_script_that_keeps_failing_is_due_no_more() {
    let mut world = World::new();
    scripted(&world, SCRIPT_FAILURES);
    assert_eq!(world.next_due("s"), None);
    assert!(world.tick("2026-09-21T15:00:00Z").launched.is_empty());
    scripted(&world, SCRIPT_FAILURES - 1);
    assert_eq!(world.tick("2026-09-21T15:00:00Z").launched.len(), 1);
}

/// A broker that dies under a script holds it, of unknown outcome: it's never
/// run a second time by itself, at that time or a later one, until its owner
/// says so.
#[test]
fn a_script_left_in_flight_is_held_and_never_run_again_by_itself() {
    let mut world = World::new();
    scripted(&world, 0);
    let _ = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(world.launcher.scripts.borrow().len(), 1, "it never ran");
    world.dispatcher = Dispatcher::default();
    assert_eq!(world.store.hold_in_flight(None).unwrap().held, ["s"]);
    assert_eq!(
        fire_of(&world, "s").map(|fire| fire.state),
        Some(OccurrenceState::Unknown { started: true })
    );
    let early = world.tick("2026-09-21T13:01:00Z");
    assert!(early.launched.is_empty(), "it's run again by itself");
    let report = world.tick("2026-09-21T14:00:00Z");
    assert!(
        report.launched.is_empty(),
        "it's run again at its next time"
    );
    assert_eq!(report.held, ["s"], "that time isn't held");
    assert_eq!(world.launcher.scripts.borrow().len(), 1);
    assert!(world.requests().is_empty(), "an agent was given its name");
}

/// A script that was to run once goes with its run, and a notice that it
/// failed says that. One that's due again says nothing of it, and neither
/// does an agent's work (WO-079).
#[test]
fn a_failed_scripts_notice_says_whether_that_was_its_last() {
    let once = || ScheduleSpec::Once {
        at: String::from("2026-09-21T13:00"),
        tz: String::from("UTC"),
    };
    for (name, is_script, when, last) in [
        ("a script once", true, once(), true),
        ("a script each hour", true, cron("0 * * * *", "UTC"), false),
        ("an agent's once", false, once(), false),
    ] {
        let mut world = World::new();
        let mut made = schedule(&world.store, "s", when, "2026-09-21T12:00:00Z");
        made.script = is_script.then(ScheduledScript::default);
        world
            .store
            .schedules
            .borrow_mut()
            .insert(String::from("s"), made);
        let _ = world.tick("2026-09-21T13:00:00Z");
        *world.launcher.run(0).ending.borrow_mut() = Some(Ending::Paused);
        world.launcher.run(0).finish(Err(PAUSED_BEFORE_START));
        let _ = world.tick("2026-09-21T13:01:00Z");
        let failures = world.delivery.failures.borrow();
        let told: Vec<_> = failures
            .iter()
            .map(|told| (told.started, told.last, told.lost_script))
            .collect();
        assert_eq!(told, [(false, last, false)], "{name}");
    }
}

/// A launcher that knows no scripts refuses one, rather than give an agent
/// its name.
#[test]
fn a_launcher_without_scripts_refuses_one() {
    struct Agents;
    impl Launcher for Agents {
        type Run = FakeRun;
        fn launch(&self, _: RunRequest) -> Result<FakeRun, String> {
            unreachable!("an agent was given its name")
        }
    }
    let mut world = World::new();
    scripted(&world, 0);
    let services = Services {
        store: &world.store,
        launcher: &Agents,
        delivery: &world.delivery,
        held: &world.held,
        events: &[],
        authenticated: &world.authenticated,
        paused: Pause::Off,
        pauses: 0,
        memory_low: false,
        model: ModelHold::Off,
    };
    let report = world.dispatcher.tick(ts("2026-09-21T13:00:00Z"), &services);
    assert!(report.unwrap().launched.is_empty(), "something started");
    assert_eq!(world.delivery.failures.borrow().len(), 1, "it isn't told");
}

fn message(channel: &str) -> HookSource {
    HookSource::ChannelMessage {
        channel: channel.to_owned(),
    }
}

fn finished(id: &str) -> HookSource {
    HookSource::ScheduleRunFinished {
        schedule_id: id.to_owned(),
    }
}

/// `minute` minutes after 08:00.
fn minute(minute: u32) -> String {
    format!("2026-09-05T{:02}:{:02}:00Z", 8 + minute / 60, minute % 60)
}

impl World {
    /// A tick each minute from `from` until `to`: what started, and when.
    fn ticks(&mut self, from: u32, to: u32) -> Vec<(u32, String)> {
        let mut started = Vec::new();
        for at in from..to {
            let report = self.tick(&minute(at));
            started.extend(report.launched.into_iter().map(|(id, _)| (at, id)));
        }
        started
    }

    /// The minutes of each wait the owner was told of.
    fn told(&self) -> Vec<i64> {
        let waits = self.delivery.waits.borrow();
        waits.iter().map(|(_, waited)| waited.minutes).collect()
    }
}

/// Short of memory, a fire due waits and nothing is claimed. Once memory is
/// free it starts, once, and the owner hears how long it waited, in their
/// own words for it (#1335).
#[test]
fn a_fire_due_waits_for_memory_and_says_so() {
    let mut world = World::new();
    let daily = cron("0 9 * * *", "UTC");
    schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
    if let Some(schedule) = world.store.schedules.borrow_mut().get_mut("sch-1") {
        schedule.task_shown = true;
    }
    world.memory_low = true;
    let due = world.next_due("sch-1");
    assert_eq!(world.tick(&minute(60)).waiting, ["sch-1"]);
    assert_eq!(world.ticks(61, 85), []);
    assert_eq!(world.next_due("sch-1"), due, "still due, unclaimed");
    world.memory_low = false;
    let report = world.tick(&minute(85));
    assert_eq!((report.launched.len(), report.waiting.len()), (1, 0));
    let told = WaitNotice {
        task: Some(String::from("summarize the inbox")),
        minutes: 25,
        still_low: false,
        asked_in: None,
    };
    assert_eq!(
        *world.delivery.waits.borrow(),
        [(String::from("local"), told)]
    );
    // The next one is on time: nothing is said of it.
    world.launcher.run(0).finish(Ok("done"));
    assert_eq!(world.tick("2026-09-06T09:00:00Z").launched.len(), 1);
    assert_eq!(world.told(), [25]);
}

/// A computer that's always short still runs its schedules: after an hour a
/// fire starts, the owner is told that memory is still low, and later ones
/// start as they're due.
#[test]
fn after_an_hour_short_of_memory_fires_start_all_the_same() {
    let mut world = World::new();
    let twice = cron("0 9,11 * * *", "UTC");
    schedule(&world.store, "sch-1", twice, "2026-09-05T00:00:00Z");
    // It's told where it was asked (#1494).
    let aside = hatchling_scheduler::AskedIn {
        chat_id: String::from("chat-1"),
        deleted: None,
        apart: None,
        back: None,
    };
    if let Some(schedule) = world.store.schedules.borrow_mut().get_mut("sch-1") {
        schedule.asked_in = Some(aside.clone());
    }
    world.memory_low = true;
    assert_eq!(world.ticks(60, 121), [(120, String::from("sch-1"))]);
    let told = WaitNotice {
        task: None,
        minutes: 60,
        still_low: true,
        asked_in: Some(aside),
    };
    assert_eq!(
        *world.delivery.waits.borrow(),
        [(String::from("local"), told)]
    );
    world.launcher.run(0).finish(Ok("done"));
    assert_eq!(world.ticks(121, 181), [(180, String::from("sch-1"))]);
    assert_eq!(world.told(), [60]);
}

/// A computer asleep isn't waiting: what's due still waits for memory when
/// it wakes, and the owner isn't told of the hours it slept.
#[test]
fn time_asleep_is_not_told_as_a_wait() {
    let mut world = World::new();
    let daily = cron("0 9 * * *", "UTC");
    schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
    world.memory_low = true;
    assert_eq!(world.ticks(60, 66), []);
    assert_eq!(world.tick("2026-09-05T19:00:00Z").waiting, ["sch-1"]);
    world.memory_low = false;
    assert_eq!(world.tick("2026-09-05T19:01:00Z").launched.len(), 1);
    assert_eq!(world.told(), [9], "five, three at most asleep, and one");
}

/// What waited starts one a minute, the longest wait first, so each sees
/// what memory the one before it left. One that's due then is on time.
#[test]
fn fires_that_waited_start_one_at_a_time() {
    let mut world = World::new();
    for (id, at) in [("sch-a", 2), ("sch-b", 0), ("sch-c", 1), ("sch-d", 11)] {
        let daily = cron(&format!("{at} 9 * * *"), "UTC");
        schedule(&world.store, id, daily, "2026-09-05T00:00:00Z");
    }
    world.memory_low = true;
    assert_eq!(world.ticks(60, 70), []);
    world.memory_low = false;
    assert_eq!(world.ticks(70, 71), [(70, String::from("sch-b"))]);
    let mut next = world.ticks(71, 72);
    next.sort();
    let both = ["sch-c", "sch-d"].map(|id| (71, String::from(id)));
    assert_eq!(next, both);
    // Low again, the last one goes on waiting.
    world.memory_low = true;
    assert_eq!(world.ticks(72, 80), []);
    world.memory_low = false;
    assert_eq!(world.ticks(80, 82), [(80, String::from("sch-a"))]);
    assert_eq!(world.told(), [10, 10, 18]);
}

/// The longest waiter, skipped as its last run is still going, gives up its
/// turn: the next one starts a minute later.
#[test]
fn a_waiter_that_cannot_start_holds_no_other_back() {
    let mut world = World::new();
    for (id, when) in [("sch-a", "0 8,9 * * *"), ("sch-b", "1 9 * * *")] {
        schedule(&world.store, id, cron(when, "UTC"), "2026-09-05T00:00:00Z");
    }
    assert_eq!(world.ticks(0, 1), [(0, String::from("sch-a"))]);
    world.memory_low = true;
    assert_eq!(world.ticks(60, 70), []);
    world.memory_low = false;
    assert_eq!(world.tick(&minute(70)).skipped, ["sch-a"]);
    assert_eq!(world.ticks(71, 73), [(71, String::from("sch-b"))]);
}

/// No fire waits longer than its hour, whatever memory does between ticks:
/// free for a look, then taken again by what that look started.
#[test]
fn a_look_between_ticks_gives_no_fire_another_hour() {
    let mut world = World::new();
    for (id, when) in [("sch-0", "58 8 * * *"), ("sch-1", "0 9 * * *")] {
        schedule(&world.store, id, cron(when, "UTC"), "2026-09-05T00:00:00Z");
    }
    assert_eq!(world.ticks(58, 59).len(), 1);
    world.memory_low = true;
    assert_eq!(world.ticks(60, 110), []);
    world.launcher.run(0).finish(Ok("done"));
    world.memory_low = false;
    let _ = world.gather(&minute(110));
    world.memory_low = true;
    assert_eq!(world.ticks(111, 121), [(120, String::from("sch-1"))]);
}

/// How long memory has been short is looked at during a pause too: after it,
/// a shortage that's new holds what's due.
#[test]
fn a_pause_does_not_stop_the_look_at_memory() {
    let mut world = World::new();
    let daily = cron("12 9 * * *", "UTC");
    schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
    world.memory_low = true;
    assert_eq!(world.ticks(0, 70), []);
    world.paused = Pause::On;
    world.memory_low = false;
    assert_eq!(world.ticks(70, 71), []);
    world.paused = Pause::Off;
    world.memory_low = true;
    assert_eq!(world.ticks(71, 80), []);
}

/// A claim whose write failed loses no wait: not its own, nor that of one
/// due behind it, come to or not. Each is told of once it starts.
#[test]
fn a_failed_claim_loses_no_wait() {
    // The longest wait is the last looked at, or the first.
    for (first, role, expected) in [
        ("1 9 * * *", "landed", [26, 25]),
        ("1 9 * * *", "cadence", [26, 26]),
        ("59 8 * * *", "landed", [27, 26]),
        ("59 8 * * *", "cadence", [27, 27]),
    ] {
        let mut world = World::new();
        for (id, when) in [("sch-1", first), ("sch-2", "0 9 * * *")] {
            let daily = cron(when, "UTC");
            schedule(&world.store, id, daily, "2026-09-05T00:00:00Z");
        }
        world.memory_low = true;
        assert_eq!(world.ticks(59, 85), []);
        world.memory_low = false;
        *world.store.fail_next.borrow_mut() = Some(role);
        assert_eq!(world.ticks(85, 86), [], "{role}");
        assert_eq!(world.ticks(86, 90).len(), 2, "{role}");
        assert_eq!(world.told(), expected, "{role}");
    }
}

/// What the owner asked for by itself starts however little memory is free:
/// a run of theirs at a time they chose, or a fire they retried. The
/// agent's, and a space task's, wait.
#[test]
fn what_the_owner_asked_for_does_not_wait() {
    for case in ["the owner's", "retried", "the agent's", "a space task's"] {
        let mut world = World::new();
        let once = ScheduleSpec::Once {
            at: String::from("2026-09-05T09:00"),
            tz: String::from("UTC"),
        };
        let when = match case {
            "retried" => cron("0 9 * * *", "UTC"),
            _ => once,
        };
        schedule(&world.store, "sch-1", when, "2026-09-05T00:00:00Z");
        if let Some(kept) = world.store.schedules.borrow_mut().get_mut("sch-1") {
            kept.ledger.retried = case == "retried";
            kept.space = (case == "a space task's").then(|| String::from("sp-1"));
            if case == "the agent's" {
                kept.creator = Creator::Agent;
            }
        }
        world.memory_low = true;
        let asked = matches!(case, "the owner's" | "retried");
        assert_eq!(world.ticks(60, 61).len(), usize::from(asked), "{case}");
    }
}

/// A wait is told only where its run may write, and only of one that
/// started: not of a short one, nor of one the owner paused in between.
#[test]
fn a_wait_nobody_needs_to_hear_of_goes_untold() {
    for case in ["short", "revoked", "refused", "paused", "paused in between"] {
        let mut world = World::new();
        let daily = cron("0 9 * * *", "UTC");
        schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
        world.memory_low = true;
        let until = if case == "short" { 63 } else { 80 };
        assert_eq!(world.ticks(60, until), []);
        world.memory_low = false;
        match case {
            "revoked" => world.held = BTreeSet::new(),
            "refused" => world.launcher.refuse = true,
            "paused" => {
                world.paused = Pause::On;
                let _ = world.tick(&minute(until));
                world.paused = Pause::Off;
            }
            "paused in between" => world.pauses = 1,
            _ => {}
        }
        let launched = world.tick(&minute(until + 1)).launched.len();
        assert_eq!(launched, usize::from(case != "refused"), "{case}");
        assert!(world.told().is_empty(), "{case}");
    }
}

/// Short of memory, hooks wait too, each with what set it off kept, on a
/// tick and on a look between ticks. They start one at a time once there's
/// room, each told of with its own wait. The owner's pause drops them, as it
/// does any other.
#[test]
fn a_hook_waits_for_memory_with_its_message_kept() {
    for paused in [false, true] {
        let mut world = World::new();
        world.hook("hk-1", message("local"), vec![send("local")]);
        world.hook("hk-2", finished("sch-1"), vec![send("local")]);
        let daily = cron("58 8 * * *", "UTC");
        schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
        assert_eq!(world.ticks(58, 59).len(), 1);
        world.memory_low = true;
        let report = world.tick_with(&minute(60), &[message("local")]);
        assert!(report.launched.is_empty(), "{report:?}");
        assert_eq!(world.ticks(61, 65), []);
        world.launcher.run(0).finish(Ok("done"));
        assert!(world.gather(&minute(65)).launched.is_empty());
        assert_eq!(world.ticks(66, 70), []);
        world.memory_low = false;
        world.pauses = u64::from(paused);
        let started = world.ticks(70, 75);
        if paused {
            assert_eq!((started, world.told()), (vec![], vec![]));
            continue;
        }
        let each = [(70, String::from("hk-1")), (71, String::from("hk-2"))];
        assert_eq!(started, each);
        assert_eq!(world.told(), [10, 6]);
        // That wait is over: the next message's hook starts at once.
        world.launcher.run(1).finish(Ok("done"));
        let _ = world.ticks(75, 76);
        let report = world.tick_with(&minute(76), &[message("local")]);
        assert_eq!(report.launched.len(), 1);
        assert_eq!(world.told(), [10, 6]);
    }
}

/// After an hour short of memory a hook starts all the same. One made while
/// memory is short starts on a message only if another came in since.
#[test]
fn a_hook_waits_an_hour_at_most_and_starts_on_nothing_older() {
    for (first, again) in [(true, false), (true, true), (false, false)] {
        let mut world = World::new();
        if first {
            world.hook("hk-1", message("local"), vec![send("local")]);
        }
        world.memory_low = true;
        let _ = world.tick_with(&minute(0), &[message("local")]);
        world.hook("hk-2", message("local"), vec![send("local")]);
        let _ = world.ticks(1, 30);
        let more = if again {
            vec![message("local")]
        } else {
            vec![]
        };
        let _ = world.tick_with(&minute(30), &more);
        let mut expected = Vec::new();
        if first {
            expected.push((60, String::from("hk-1")));
        }
        if again {
            expected.push((60, String::from("hk-2")));
        }
        assert_eq!(world.ticks(31, 62), expected, "{first} {again}");
    }
}

/// Paused (WO-070), nothing starts: a due schedule doesn't fire, nor does
/// an event's hook or one a run's end would start. What was in flight is
/// still taken as it ends, and its answer waits for the resume (#1267).
#[test]
fn paused_nothing_starts_and_what_ran_waits_for_the_resume() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("30 9 * * *", "Europe/Berlin"),
        "2026-09-21T12:00:00Z",
    );
    world.hook("on-message", message("local"), vec![send("local")]);
    world.hook("after-s", finished("s"), vec![send("local")]);
    assert_eq!(
        world.tick("2026-09-22T07:30:05Z").launched,
        [(String::from("s"), false)]
    );
    world.paused = Pause::On;
    world.launcher.run(0).finish(Ok("done"));
    // A day on, the schedule is due again, a message came, and its run
    // ended: its output waits, and nothing starts.
    let report = world.tick_with("2026-09-23T07:30:05Z", &[message("local")]);
    assert!(report.delivered.is_empty(), "{report:?}");
    assert!(report.parked.is_empty(), "{report:?}");
    assert!(report.launched.is_empty(), "{report:?}");
    assert_eq!(world.requests().len(), 1);
    assert_eq!(world.dispatcher.active(), 0);
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-23T07:30:00Z"));
    // Lifted, the answer goes out, and what's due fires again.
    world.paused = Pause::Off;
    let report = world.tick("2026-09-23T07:31:00Z");
    assert_eq!(report.delivered, ["s"]);
    assert_eq!(report.launched, [(String::from("s"), true)]);
}

/// Paused (WO-070), a follow-up a run asked for doesn't start when it's
/// due, nor later while the pause holds. (The owner's resume moves the
/// store on first, and a one-shot that came due while paused is missed,
/// not started: `pause_ops`' tests.)
#[test]
fn paused_a_due_followup_doesnt_start() {
    let mut world = World::new();
    let grants = vec![send("local")];
    let parent = FollowupParent {
        grants: &grants,
        channel: "local",
        depth: 0,
    };
    let now = ts("2026-09-21T12:00:00Z");
    let followup = validate_followup(
        String::from("sch-f"),
        &parent,
        String::from("again"),
        60,
        grants.clone(),
        now,
    )
    .unwrap();
    assert_eq!(followup.depth, 1);
    world
        .store
        .schedules
        .borrow_mut()
        .insert(followup.id.clone(), followup.clone());
    world.paused = Pause::On;
    let due = Timestamp::from_second(followup.next_due).unwrap();
    let report = world.tick(&due.to_string());
    assert!(report.launched.is_empty(), "{report:?}");
    assert!(world.tick("2026-09-21T12:05:00Z").launched.is_empty());
    assert!(world.requests().is_empty());
    assert!(
        world.store.schedules.borrow().contains_key("sch-f"),
        "it waits"
    );
}

/// Paused for the owner's being away (WO-070), only a schedule they
/// marked to keep running fires, and its run is told so: no other
/// schedule fires, and no hook starts, on an event or on that run's end.
#[test]
fn away_only_what_keeps_running_fires() {
    let mut world = World::new();
    let mut backup = schedule(
        &world.store,
        "backup",
        cron("30 9 * * *", "Europe/Berlin"),
        "2026-09-21T12:00:00Z",
    );
    backup.keeps_running = true;
    world
        .store
        .schedules
        .borrow_mut()
        .insert(String::from("backup"), backup);
    schedule(
        &world.store,
        "s",
        cron("30 9 * * *", "Europe/Berlin"),
        "2026-09-21T12:00:00Z",
    );
    world.hook("on-message", message("local"), vec![send("local")]);
    world.hook("after-backup", finished("backup"), vec![send("local")]);
    world.paused = Pause::Away;
    let report = world.tick_with("2026-09-22T07:30:05Z", &[message("local")]);
    assert_eq!(report.launched, [(String::from("backup"), false)]);
    let requests = world.requests();
    assert!(requests.first().unwrap().keeps_running);
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-22T07:30:00Z"));
    // Its run's end starts no hook while away.
    world.launcher.run(0).finish(Ok("done"));
    let report = world.tick("2026-09-22T07:31:00Z");
    assert_eq!(report.delivered, ["backup"]);
    assert!(report.launched.is_empty(), "{report:?}");
    // The owner's own pause holds it too.
    world.paused = Pause::On;
    assert!(world.tick("2026-09-23T07:30:05Z").launched.is_empty());
    // Lifted, every schedule fires, and only the marked one's run says so.
    world.paused = Pause::Off;
    let report = world.tick("2026-09-23T07:31:00Z");
    assert_eq!(report.launched.len(), 2, "{report:?}");
    let marked: Vec<bool> = world
        .requests()
        .iter()
        .skip(1)
        .map(|request| request.keeps_running)
        .collect();
    assert_eq!(marked.iter().filter(|on| **on).count(), 1, "{marked:?}");
}

#[test]
fn a_hook_fires_on_its_event_and_delivers_to_its_channel() {
    let mut world = World::new();
    world.hook(
        "hk-1",
        message("local"),
        vec![send("local"), egress("api.example.com:443")],
    );
    // No event, no run.
    assert_eq!(world.tick("2026-09-21T12:00:00Z"), TickReport::default());
    let report = world.tick_with("2026-09-21T12:01:00Z", &[message("local")]);
    assert_eq!(report.launched, [(String::from("hk-1"), false)]);
    let request = world.requests().first().cloned().unwrap();
    assert_eq!(
        request,
        RunRequest {
            schedule_id: String::from("hk-1"),
            task: String::from("task of hk-1"),
            grants: vec![send("local"), egress("api.example.com:443")],
            due: ts("2026-09-21T12:01:00Z"),
            missed: false,
            channel: String::from("local"),
            depth: 0,
            // The broker's own assertion of what fired it.
            event: Some(message("local")),
            space: None,
            feed: None,
            chat: false,
            side: None,
            keeps_running: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            by: TaskBy::Another,
            past: Past::Shared,
        }
    );
    world.launcher.run(0).finish(Ok("triaged 2 messages"));
    let report = world.tick("2026-09-21T12:02:00Z");
    assert_eq!(report.delivered, ["hk-1"]);
    assert_eq!(
        *world.delivery.delivered.borrow(),
        [(String::from("local"), String::from("triaged 2 messages"))]
    );
    assert_eq!(world.dispatcher.active(), 0);
    // The hook stays registered: the next event fires it again.
    let report = world.tick_with("2026-09-21T12:03:00Z", &[message("local")]);
    assert_eq!(report.launched, [(String::from("hk-1"), false)]);
}

#[test]
fn an_event_from_an_unauthenticated_or_unknown_source_spawns_no_run() {
    let mut world = World::new();
    // Stored as if validated once; the events below must still be refused.
    world.hook("hk-tg", message("telegram"), vec![send("local")]);
    world.hook("hk-fin", finished("s"), vec![send("local")]);
    let report = world.tick_with(
        "2026-09-21T12:00:00Z",
        &[
            // No authenticated ingress for this channel.
            message("telegram"),
            // A finished run, claimed from outside: only the dispatcher
            // asserts that.
            finished("s"),
        ],
    );
    assert!(report.launched.is_empty(), "{report:?}");
    assert!(world.requests().is_empty());
    assert_eq!(report.refused_events, [message("telegram"), finished("s")]);
    // An authenticated event that no hook names fires nothing, and is
    // not a refusal.
    let report = world.tick_with("2026-09-21T12:01:00Z", &[message("local")]);
    assert_eq!(report, TickReport::default());
}

#[test]
fn a_finished_schedule_run_fires_its_hooks_and_run_output_asserts_nothing() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.hook("hk-on-s", finished("s"), vec![send("local")]);
    world.hook("hk-on-other", finished("other"), vec![send("local")]);
    world.hook("hk-on-msg", message("local"), vec![send("local")]);
    assert_eq!(
        world.tick("2026-09-21T13:00:00Z").launched,
        [(String::from("s"), false)]
    );
    // The run's output names other events: text is never an event.
    world
        .launcher
        .run(0)
        .finish(Ok("schedule-run-finished:other channel-message:local"));
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.delivered, ["s"]);
    assert_eq!(report.launched, [(String::from("hk-on-s"), false)]);
    let fired = world.requests().last().cloned().unwrap();
    assert_eq!(fired.event, Some(finished("s")));
    // The hook's run ends; then a failed schedule run counts as finished
    // too.
    world.launcher.run(1).finish(Ok("noted"));
    world.tick("2026-09-21T13:02:00Z");
    assert_eq!(
        world.tick("2026-09-21T14:00:00Z").launched,
        [(String::from("s"), false)]
    );
    world.launcher.run(2).finish(Err("the model was down"));
    let report = world.tick("2026-09-21T14:01:00Z");
    assert_eq!(report.parked, ["s"]);
    assert_eq!(report.launched, [(String::from("hk-on-s"), false)]);
}

#[test]
fn a_hook_run_finishing_asserts_no_event() {
    let mut world = World::new();
    world.hook("hk-a", message("local"), vec![send("local")]);
    // A hook on the first hook's id, as if it were a schedule.
    world.hook("hk-b", finished("hk-a"), vec![send("local")]);
    world.tick_with("2026-09-21T12:00:00Z", &[message("local")]);
    world.launcher.run(0).finish(Ok("done"));
    let report = world.tick("2026-09-21T12:01:00Z");
    assert_eq!(report.delivered, ["hk-a"]);
    assert!(report.launched.is_empty(), "{report:?}");
}

#[test]
fn a_hook_holds_only_what_its_creator_still_holds() {
    let mut world = World::new();
    world.hook(
        "hk-1",
        message("local"),
        vec![send("local"), egress("api.example.com:443")],
    );
    world.held = BTreeSet::from([send("local")]);
    let report = world.tick_with("2026-09-21T12:00:00Z", &[message("local")]);
    assert_eq!(
        report.revoked,
        [(String::from("hk-1"), egress("api.example.com:443"))]
    );
    assert_eq!(world.requests().first().unwrap().grants, [send("local")]);
}

#[test]
fn overlapping_hook_fires_do_not_stack() {
    let mut world = World::new();
    world.hook("hk-1", message("local"), vec![send("local")]);
    // Two messages in one tick are one event.
    let report = world.tick_with(
        "2026-09-21T12:00:00Z",
        &[message("local"), message("local")],
    );
    assert_eq!(report.launched, [(String::from("hk-1"), false)]);
    assert!(report.skipped.is_empty(), "{report:?}");
    // Another while the run is active: skipped, not stacked.
    let report = world.tick_with("2026-09-21T12:01:00Z", &[message("local")]);
    assert!(report.launched.is_empty());
    assert_eq!(report.skipped, ["hk-1"]);
    assert_eq!(world.dispatcher.active(), 1);
    assert_eq!(world.requests().len(), 1);
    // Once it finishes, the next event fires it again.
    world.launcher.run(0).finish(Ok("ok"));
    let report = world.tick_with("2026-09-21T12:02:00Z", &[message("local")]);
    assert_eq!(report.delivered, ["hk-1"]);
    assert_eq!(report.launched, [(String::from("hk-1"), false)]);
}

#[test]
fn a_hook_run_that_cannot_start_is_parked() {
    let mut world = World::new();
    world.launcher.refuse = true;
    world.hook("hk-1", message("local"), vec![send("local")]);
    let report = world.tick_with("2026-09-21T12:00:00Z", &[message("local")]);
    assert_eq!(report.parked, ["hk-1"]);
    let parked = world.store.parked.borrow().first().cloned().unwrap();
    assert_eq!(parked.reason, "the run did not start");
    assert_eq!(parked.channel, "local");
    assert_eq!(parked.due, ts("2026-09-21T12:00:00Z").as_second());
    let told: Vec<(String, bool)> = world
        .delivery
        .failures
        .borrow()
        .iter()
        .map(|failure| (failure.schedule_id.clone(), failure.started))
        .collect();
    assert_eq!(told, [(String::from("hk-1"), false)]);
}

#[test]
fn a_followup_chain_runs_one_link_at_a_time_and_ends_at_the_bound() {
    let mut world = World::new();
    let grants = vec![send("local")];
    let mut now = ts("2026-09-21T12:00:00Z");
    let mut depth = 0;
    // Each link: the run at `depth` asks for a follow-up; it is a
    // one-shot, fires once, and is removed. Never two at once.
    loop {
        let parent = FollowupParent {
            grants: &grants,
            channel: "local",
            depth,
        };
        let Ok(next) = validate_followup(
            format!("sch-{depth}"),
            &parent,
            String::from("again"),
            60,
            grants.clone(),
            now,
        ) else {
            break;
        };
        world
            .store
            .schedules
            .borrow_mut()
            .insert(next.id.clone(), next.clone());
        now = Timestamp::from_second(next.next_due).unwrap();
        let report = world.tick(&now.to_string());
        assert_eq!(report.launched, [(next.id.clone(), false)]);
        assert_eq!(world.requests().last().unwrap().depth, depth + 1);
        assert_eq!(world.dispatcher.active(), 1);
        let index = world.requests().len() - 1;
        world.launcher.run(index).finish(Ok("link"));
        let report = world.tick(&now.to_string());
        assert_eq!(report.removed, std::slice::from_ref(&next.id));
        assert_eq!(world.dispatcher.active(), 0);
        depth = next.depth;
    }
    assert_eq!(depth, MAX_FOLLOWUP_DEPTH);
    assert_eq!(world.requests().len(), 5);
    assert!(world.store.schedules.borrow().is_empty());
}

/// WO-025, window 1: a one-shot whose run hasn't finished when the
/// dispatcher is rebuilt over the same store (a broker that died) is still
/// accounted for in the store, not forgotten as it started.
#[test]
fn a_one_shot_still_running_when_the_broker_dies_is_accounted_for() {
    let mut world = World::new();
    schedule(
        &world.store,
        "once",
        ScheduleSpec::Once {
            at: String::from("2026-10-01T09:00"),
            tz: String::from("UTC"),
        },
        "2026-09-21T12:00:00Z",
    );
    assert_eq!(
        world.tick("2026-10-01T09:00:00Z").launched,
        [(String::from("once"), false)]
    );
    // The broker dies: its dispatcher and its runs are gone; the store
    // stays.
    world.dispatcher = Dispatcher::default();
    world.launcher = FakeLauncher::default();
    assert!(
        world.store.accounts_for("once"),
        "a started one-shot left no trace in the store"
    );
}

/// WO-025, window 2: a fire whose cadence write fails is launched once, not
/// again once its run has finished and the old due time is still due.
#[test]
fn a_failed_cadence_write_never_launches_an_occurrence_twice() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    *world.store.fail_next.borrow_mut() = Some("cadence");
    world.tick("2026-09-21T13:00:00Z");
    for minute in 1..4 {
        if let Some(run) = world.launcher.runs.borrow().last() {
            run.finish(Ok("done"));
        }
        world.tick(&format!("2026-09-21T13:0{minute}:00Z"));
    }
    assert_eq!(
        world.requests().len(),
        1,
        "the 13:00 occurrence ran more than once"
    );
}

/// WO-025, window 3: an output whose delivery fails twice and whose
/// parking fails too is not lost: a later tick, with delivery and the
/// store healthy, delivers it or keeps it.
#[test]
fn an_output_that_cannot_be_delivered_or_parked_is_kept_for_later() {
    let mut world = World::new();
    world.delivery.fail = 2;
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Ok("the summary"));
    *world.store.fail_next.borrow_mut() = Some("park");
    world.tick("2026-09-21T13:01:00Z");
    world.tick("2026-09-21T13:02:00Z");
    let delivered = world
        .delivery
        .delivered
        .borrow()
        .iter()
        .any(|(_, text)| text == "the summary");
    let kept = world
        .store
        .parked
        .borrow()
        .iter()
        .any(|parked| parked.text == "the summary");
    assert!(delivered || kept, "the output was lost");
}

/// WO-078: a schedule asked for in a chat that was deleted since goes on, and
/// its answer names that chat on a line above it, as it's delivered and as
/// it's kept when it can't be. One of a chat that's there says nothing more,
/// and its run is told where it was asked, as a follow-up of it was too.
#[test]
fn an_answer_names_the_deleted_chat_it_was_asked_in() {
    let named = "Asked in a chat you deleted, “Taxes”.\n\nthe summary";
    // Whether its chat was separate goes with it, also when that isn't known.
    let expected = [
        (None, "the summary", None, None, Past::Unknown),
        (
            Some("Taxes"),
            named,
            Some(false),
            Some(Shared),
            Past::Shared,
        ),
        // It comes back separate (#1494): its runs are given what's shared no
        // more, whatever it was as this was asked.
        (
            Some("Taxes"),
            named,
            Some(false),
            Some(Separate),
            Past::Apart,
        ),
        (Some("Taxes"), named, None, None, Past::Apart),
    ];
    for (deleted, expected, apart, memory, past) in expected {
        // Delivered; kept, as it can't be; or as it no longer may be.
        for (fails, revoked) in [(0, false), (100, false), (0, true)] {
            let mut world = World::new();
            world.delivery.fail = fails;
            let hourly = cron("0 * * * *", "UTC");
            let mut asked = schedule(&world.store, "s", hourly, "2026-09-21T12:00:00Z");
            asked.asked_in = Some(hatchling_scheduler::AskedIn {
                chat_id: String::from("chat-1"),
                deleted: deleted.map(str::to_owned),
                apart,
                back: memory.map(|memory| ComesBack {
                    was: String::from("chat-0"),
                    memory,
                    used_others: false,
                }),
            });
            let expected_in = asked.asked_in.clone();
            let mut stored = world.store.schedules.borrow_mut();
            stored.insert(String::from("s"), asked);
            drop(stored);
            world.tick("2026-09-21T13:00:00Z");
            let [run]: [RunRequest; 1] = world.requests().try_into().unwrap();
            assert_eq!(run.side.as_deref(), Some("chat-1"));
            assert_eq!(run.past, past);
            assert!(!run.chat, "it's the schedule's run still");
            if revoked {
                world.held = BTreeSet::new();
            }
            world.launcher.run(0).finish(Ok("the summary"));
            world.tick("2026-09-21T13:01:00Z");
            let said: Vec<String> = if fails == 0 && !revoked {
                let delivered = world.delivery.delivered.borrow();
                delivered.iter().map(|(_, text)| text.clone()).collect()
            } else {
                let parked = world.store.parked.borrow();
                parked.iter().map(|parked| parked.text.clone()).collect()
            };
            assert_eq!(said, [expected]);
            let asked_in = world.delivery.asked_in.borrow();
            assert_eq!(asked_in.is_empty(), revoked);
            assert!(asked_in.iter().all(|asked| *asked == expected_in));
        }
    }
}

/// #1506: a run is told whether its task is the owner's own, and the delivery
/// that an answer was asked for in no side chat, with its schedule there and
/// once that's gone. A task they approved that a run proposed after it had read
/// from outside isn't.
#[test]
fn an_answer_says_where_it_was_asked_and_its_run_by_whom() {
    for (shown, outside, removed) in [
        (true, false, false),
        (false, false, true),
        (true, true, false),
    ] {
        let theirs = shown && !outside;
        let mut world = World::new();
        let hourly = cron("0 * * * *", "UTC");
        let mut asked = schedule(&world.store, "s", hourly, "2026-09-21T12:00:00Z");
        asked.task_shown = shown;
        asked.from_outside = outside;
        let _ = world.store.schedules.borrow_mut().insert("s".into(), asked);
        world.tick("2026-09-21T13:00:00Z");
        let [run]: [RunRequest; 1] = world.requests().try_into().unwrap();
        let by = if theirs {
            TaskBy::Owner
        } else {
            TaskBy::Another
        };
        assert_eq!(run.by, by);
        if removed {
            let _ = world.store.schedules.borrow_mut().remove("s");
        }
        world.launcher.run(0).finish(Ok("the summary"));
        world.tick("2026-09-21T13:01:00Z");
        assert_eq!(*world.delivery.asked_in.borrow(), [None]);
        assert!(world.delivery.printed.borrow().is_empty(), "as a script's");
    }
}

/// One cancelled while its run went, its chat deleted before, has no record
/// left to say so: what it came to names that chat all the same, delivered,
/// kept while the owner's pause is on, and as its failure is told.
#[test]
fn a_cancelled_schedules_last_answer_names_its_deleted_chat() {
    let named = "Asked in a chat you deleted, “Taxes”.\n\nthe summary";
    // Whether the chat was deleted as the run went, or before it began.
    for (as_it_went, paused, outcome) in [
        (true, Pause::Off, Ok("the summary")),
        (false, Pause::Off, Ok("the summary")),
        (true, Pause::On, Ok("the summary")),
        (true, Pause::Off, Err("it broke")),
    ] {
        let mut world = World::new();
        let hourly = cron("0 * * * *", "UTC");
        let mut asked = schedule(&world.store, "s", hourly, "2026-09-21T12:00:00Z");
        let mut aside = hatchling_scheduler::AskedIn {
            chat_id: String::from("chat-1"),
            deleted: (!as_it_went).then(|| String::from("Taxes")),
            apart: None,
            back: None,
        };
        asked.asked_in = Some(aside.clone());
        let mut stored = world.store.schedules.borrow_mut();
        stored.insert(String::from("s"), asked);
        drop(stored);
        world.tick("2026-09-21T13:00:00Z");
        aside.deleted = Some(String::from("Taxes"));
        if as_it_went {
            if let Some(schedule) = world.store.schedules.borrow_mut().get_mut("s") {
                schedule.asked_in = Some(aside.clone());
            }
            world.tick("2026-09-21T13:01:00Z");
        }
        world.store.remove("s").unwrap();
        world.paused = paused;
        world.launcher.run(0).finish(outcome);
        world.tick("2026-09-21T13:02:00Z");
        let delivered = world.delivery.delivered.borrow();
        let parked = world.store.parked.borrow();
        let failures = world.delivery.failures.borrow();
        let said = delivered.iter().map(|(_, text)| text.as_str());
        let said: Vec<&str> = said
            .chain(parked.iter().map(|parked| parked.text.as_str()))
            .collect();
        if outcome.is_ok() {
            assert_eq!(said, [named]);
            assert_eq!(parked.len(), usize::from(paused == Pause::On));
            assert!(failures.is_empty());
        } else {
            let [told] = &failures[..] else {
                unreachable!("the failure isn't told once")
            };
            assert_eq!(told.asked_in.as_ref(), Some(&aside));
        }
    }
}

/// A failure of one that's still scheduled is told with its chat too.
#[test]
fn a_failure_says_which_chat_it_was_asked_in() {
    for deleted in [None, Some("Taxes")] {
        let mut world = World::new();
        let hourly = cron("0 * * * *", "UTC");
        let mut asked = schedule(&world.store, "s", hourly, "2026-09-21T12:00:00Z");
        asked.asked_in = Some(hatchling_scheduler::AskedIn {
            chat_id: String::from("chat-1"),
            deleted: deleted.map(str::to_owned),
            apart: None,
            back: None,
        });
        let expected = asked.asked_in.clone();
        let mut stored = world.store.schedules.borrow_mut();
        stored.insert(String::from("s"), asked);
        drop(stored);
        world.tick("2026-09-21T13:00:00Z");
        world.launcher.run(0).finish(Err("it broke"));
        world.tick("2026-09-21T13:01:00Z");
        let failures = world.delivery.failures.borrow();
        let told: Vec<_> = failures.iter().map(|told| told.asked_in.clone()).collect();
        assert_eq!(told, [expected]);
    }
}

/// WO-025: a result that can be neither delivered nor parked holds its
/// schedule's next fire, loudly, rather than make room by dropping it; once
/// it is delivered, the schedule fires again.
#[test]
fn a_result_that_waits_holds_its_schedules_next_fire() {
    let mut world = World::new();
    world.delivery.fail = 100;
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Ok("the summary"));
    *world.store.full.borrow_mut() = true;
    world.tick("2026-09-21T13:01:00Z");
    let report = world.tick("2026-09-21T14:00:00Z");
    assert_eq!(report.refused, ["s"]);
    assert!(report.launched.is_empty());
    let waiting = world
        .store
        .schedules
        .borrow()
        .get("s")
        .and_then(|stored| stored.ledger.occurrence.clone());
    assert!(
        matches!(
            waiting,
            Some(Occurrence {
                state: OccurrenceState::Finished { .. },
                ..
            })
        ),
        "{waiting:?}"
    );
    world.delivery.fail = 0;
    *world.store.full.borrow_mut() = false;
    let report = world.tick("2026-09-21T14:01:00Z");
    assert_eq!(report.delivered, ["s"]);
    assert_eq!(report.launched, [(String::from("s"), true)]);
    assert!(
        world
            .delivery
            .delivered
            .borrow()
            .iter()
            .any(|(_, text)| text == "the summary")
    );
}

/// A failure that can't be kept yet, as the results kept are full, is told
/// once however long it waits, and kept once there's room (#1348). The
/// schedule's next failure is told as well, and so is a retry of a run
/// stopped for a secret that's stopped again.
#[test]
fn a_failure_that_cannot_be_kept_yet_is_told_once() {
    for stops in [false, true] {
        let mut world = World::new();
        schedule(
            &world.store,
            "s",
            cron("0 * * * *", "UTC"),
            "2026-09-21T12:00:00Z",
        );
        let end = |world: &World, index: usize| {
            let run = world.launcher.run(index);
            if stops {
                run.stop();
            } else {
                run.finish(Err("it broke"));
            }
        };
        world.tick("2026-09-21T13:00:00Z");
        end(&world, 0);
        *world.store.full.borrow_mut() = true;
        for minute in 1..5 {
            world.tick(&format!("2026-09-21T13:0{minute}:00Z"));
            assert_eq!(
                world.delivery.failures.borrow().len(),
                1,
                "{stops} {minute}"
            );
            assert!(world.store.parked.borrow().is_empty(), "{stops}");
        }
        *world.store.full.borrow_mut() = false;
        world.tick("2026-09-21T13:05:00Z");
        assert_eq!(world.store.parked.borrow().len(), 1, "{stops}");
        assert_eq!(world.delivery.failures.borrow().len(), 1, "{stops}");
        if stops {
            // What the owner's retry does to a held fire.
            let due = ts("2026-09-21T13:06:00Z").as_second();
            let held = fire_of(&world, "s").unwrap().state;
            assert!(matches!(held, OccurrenceState::Stopped { .. }), "{held:?}");
            if let Some(stored) = world.store.schedules.borrow_mut().get_mut("s") {
                stored.ledger.occurrence = None;
                stored.next_due = due;
            }
            world.tick("2026-09-21T13:06:00Z");
            end(&world, 1);
            world.tick("2026-09-21T13:07:00Z");
        } else {
            world.tick("2026-09-21T14:00:00Z");
            end(&world, 1);
            world.tick("2026-09-21T14:01:00Z");
        }
        assert_eq!(world.store.parked.borrow().len(), 2, "{stops}");
        assert_eq!(world.delivery.failures.borrow().len(), 2, "{stops}");
    }
}

/// A failure nobody could be told of yet is told once somebody can be,
/// though it still can't be kept (#1348).
#[test]
fn a_failure_that_reached_nobody_is_told_later() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Err("it broke"));
    *world.store.full.borrow_mut() = true;
    world.delivery.unheard = true;
    world.tick("2026-09-21T13:01:00Z");
    assert!(world.delivery.failures.borrow().is_empty());
    world.delivery.unheard = false;
    world.tick("2026-09-21T13:02:00Z");
    world.tick("2026-09-21T13:03:00Z");
    assert_eq!(world.delivery.failures.borrow().len(), 1);
}

/// A failure told of, then kept on the tick its schedule's next fire fails
/// to start: that one is a failure of its own, and told (#1348).
#[test]
fn the_next_fires_failure_is_told_on_the_tick_the_last_is_kept() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).finish(Err("it broke"));
    *world.store.full.borrow_mut() = true;
    world.tick("2026-09-21T13:01:00Z");
    *world.store.full.borrow_mut() = false;
    world.launcher.refuse = true;
    world.tick("2026-09-21T14:00:00Z");
    let started: Vec<bool> = world
        .delivery
        .failures
        .borrow()
        .iter()
        .map(|failure| failure.started)
        .collect();
    assert_eq!(started, [true, false]);
    assert_eq!(world.store.parked.borrow().len(), 2);
}

/// A result whose write landed, and then failed to sync, is handed over
/// once: when it's known to be written, not before that and then again
/// (#1350).
#[test]
fn a_result_whose_record_landed_but_failed_is_handed_over_once() {
    for outcome in [Ok("the summary"), Err("it broke")] {
        let mut world = World::new();
        schedule(
            &world.store,
            "s",
            cron("0 * * * *", "UTC"),
            "2026-09-21T12:00:00Z",
        );
        world.tick("2026-09-21T13:00:00Z");
        world.launcher.run(0).finish(outcome);
        for minute in 1..4 {
            *world.store.fail_next.borrow_mut() = Some("recorded");
            world.tick(&format!("2026-09-21T13:0{minute}:00Z"));
            assert!(
                world.delivery.delivered.borrow().is_empty(),
                "{outcome:?} {minute}"
            );
            assert!(world.store.parked.borrow().is_empty(), "{outcome:?}");
        }
        world.tick("2026-09-21T13:04:00Z");
        world.tick("2026-09-21T13:05:00Z");
        let failed = usize::from(outcome.is_err());
        assert_eq!(world.delivery.failures.borrow().len(), failed);
        assert_eq!(world.store.parked.borrow().len(), failed);
        assert_eq!(world.delivery.delivered.borrow().len(), 1 - failed);
        assert_eq!(fire_of(&world, "s"), None, "{outcome:?}");
    }
}

/// WO-025, part 2: a fire a broker left claimed or running is of unknown
/// outcome once the next broker holds it: its schedule's later fires are
/// held, and nothing runs, until the owner resolves it.
#[test]
fn a_fire_left_in_flight_holds_its_schedule_as_unknown() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.tick("2026-09-21T13:00:00Z");
    // The broker dies with the run out; the next one holds the fire.
    world.dispatcher = Dispatcher::default();
    assert_eq!(world.store.hold_in_flight(None).unwrap().held, ["s"]);
    assert_eq!(
        world.store.hold_in_flight(None).unwrap().held,
        Vec::<String>::new(),
        "held once"
    );
    let held = world
        .store
        .schedules
        .borrow()
        .get("s")
        .and_then(|stored| stored.ledger.occurrence.clone());
    assert_eq!(
        held.map(|fire| fire.state),
        Some(OccurrenceState::Unknown { started: true })
    );
    let report = world.tick("2026-09-21T14:00:00Z");
    assert_eq!(report.held, ["s"]);
    assert!(report.launched.is_empty());
    assert_eq!(world.requests().len(), 1, "never run again on its own");
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-21T15:00:00Z"));
}

/// The fire of `id`, as the store holds it.
fn fire_of(world: &World, id: &str) -> Option<Occurrence> {
    world
        .store
        .schedules
        .borrow()
        .get(id)
        .and_then(|stored| stored.ledger.occurrence.clone())
}

/// WO-025, part 3: a claim written whose write then failed (its sync did)
/// launches nothing that tick; the next tick writes it again, and launches
/// its run once, as the fire it claimed.
#[test]
fn a_claim_that_landed_but_failed_launches_once_the_next_tick() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    *world.store.fail_next.borrow_mut() = Some("landed");
    let report = world.tick("2026-09-21T13:00:00Z");
    assert!(report.launched.is_empty());
    assert_eq!(world.requests().len(), 0);
    let report = world.tick("2026-09-21T13:00:30Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    let requests = world.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests.first().map(|request| request.due),
        Some(ts("2026-09-21T13:00:00Z"))
    );
    assert_eq!(
        fire_of(&world, "s").map(|fire| fire.state),
        Some(OccurrenceState::Running)
    );
    world.launcher.run(0).finish(Ok("done"));
    for minute in 1..4 {
        world.tick(&format!("2026-09-21T13:0{minute}:00Z"));
    }
    assert_eq!(world.requests().len(), 1, "launched once");
    assert_eq!(world.next_due("s").as_deref(), Some("2026-09-21T14:00:00Z"));
}

/// WO-025, part 3: a claim that landed is launched only once it is
/// written again, and no schedule fires while it is uncertain: while that
/// write fails, nothing is launched.
#[test]
fn a_landed_claim_launches_nothing_until_it_is_written_again() {
    let mut world = World::new();
    for id in ["s", "t"] {
        schedule(
            &world.store,
            id,
            cron("* * * * *", "UTC"),
            "2026-09-21T12:59:30Z",
        );
    }
    *world.store.fail_next.borrow_mut() = Some("landed");
    world.tick("2026-09-21T13:00:00Z");
    *world.store.fail_next.borrow_mut() = Some("record");
    let report = world.tick("2026-09-21T13:00:10Z");
    assert!(report.launched.is_empty());
    assert_eq!(
        world.requests().len(),
        0,
        "a fire while a claim was uncertain"
    );
    assert_eq!(
        fire_of(&world, "s").map(|fire| fire.state),
        Some(OccurrenceState::Claimed)
    );
    assert_eq!(fire_of(&world, "t"), None);
    let report = world.tick("2026-09-21T13:01:05Z");
    assert_eq!(
        report.launched,
        [(String::from("s"), false), (String::from("t"), true)]
    );
    let dues: Vec<(String, Timestamp)> = world
        .requests()
        .into_iter()
        .map(|request| (request.schedule_id, request.due))
        .collect();
    assert_eq!(
        dues,
        [
            (String::from("s"), ts("2026-09-21T13:00:00Z")),
            (String::from("t"), ts("2026-09-21T13:00:00Z")),
        ],
        "the fires they claimed, not later ones"
    );
}

/// WO-025, part 3: a failed claim that didn't land is forgotten, and the
/// fire is claimed afresh the next tick, once.
#[test]
fn a_failed_claim_that_did_not_land_is_claimed_afresh() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    *world.store.fail_next.borrow_mut() = Some("cadence");
    let report = world.tick("2026-09-21T13:00:00Z");
    assert!(report.launched.is_empty());
    let report = world.tick("2026-09-21T13:00:30Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    assert_eq!(world.requests().len(), 1);
}

/// WO-025, part 3: a landed claim whose schedule is cancelled before it
/// settles is forgotten: nothing is launched.
#[test]
fn a_landed_claim_whose_schedule_is_cancelled_launches_nothing() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    *world.store.fail_next.borrow_mut() = Some("landed");
    world.tick("2026-09-21T13:00:00Z");
    world.store.remove("s").unwrap();
    let report = world.tick("2026-09-21T13:00:30Z");
    assert!(report.launched.is_empty());
    assert_eq!(world.requests().len(), 0);
}

/// A run stopped for trying to send a secret: its result is kept and its
/// schedule held, so the next fire, another run of tries, doesn't happen
/// until the owner looks. A run that failed any other way doesn't hold its
/// schedule. Once the owner resolves the held fire, the cadence goes on.
/// A run stopped for a secret didn't finish: a hook waiting on its schedule
/// finishing isn't fired, and waits with it.
#[test]
fn a_stopped_run_fires_no_hook_on_its_finishing() {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.hook("hk-on-s", finished("s"), vec![send("local")]);
    assert_eq!(
        world.tick("2026-09-21T13:00:00Z").launched,
        [(String::from("s"), false)]
    );
    world.launcher.run(0).stop();
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.held, ["s"]);
    assert!(
        report.launched.is_empty(),
        "a hook fired on a stopped run's finishing"
    );
}

#[test]
fn a_stopped_run_holds_its_schedule_until_the_owner_resolves_it() {
    let mut world = World::new();
    for id in ["stopped", "failed"] {
        schedule(
            &world.store,
            id,
            cron("0 * * * *", "UTC"),
            "2026-09-21T12:00:00Z",
        );
    }
    assert_eq!(world.tick("2026-09-21T13:00:00Z").launched.len(), 2);
    let index = |id: &str| {
        world
            .requests()
            .iter()
            .position(|request| request.schedule_id == id)
            .unwrap()
    };
    world.launcher.run(index("stopped")).stop();
    world
        .launcher
        .run(index("failed"))
        .finish(Err("the model was down"));
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.parked, ["failed", "stopped"], "both kept");
    assert_eq!(report.held, ["stopped"], "only the stopped run is held");
    assert_eq!(
        fire_of(&world, "stopped").map(|fire| fire.state),
        Some(OccurrenceState::Stopped { started: true })
    );
    assert_eq!(fire_of(&world, "failed"), None, "a failure resolves");
    let kept = world.store.parked.borrow().clone();
    assert!(
        kept.iter().any(|parked| parked.schedule_id == "stopped"),
        "a stopped run's result is kept for the owner"
    );
    // The next hour: the failed one fires again, the stopped one doesn't,
    // and not the hour after either.
    for hour in ["14", "15"] {
        let report = world.tick(&format!("2026-09-21T{hour}:00:00Z"));
        assert_eq!(report.held, ["stopped"], "fired at {hour}:00");
        assert!(
            report.launched.iter().all(|(id, _)| id != "stopped"),
            "a stopped run's schedule fired on its own"
        );
        if let Some(run) = world.launcher.runs.borrow().last() {
            run.finish(Ok("done"));
        }
        world.tick(&format!("2026-09-21T{hour}:01:00Z"));
    }
    let stopped_runs = world
        .requests()
        .iter()
        .filter(|request| request.schedule_id == "stopped")
        .count();
    assert_eq!(stopped_runs, 1, "never run again on its own");
    // The owner resolves it, as the broker's resolve does: the fire goes,
    // and the schedule goes on.
    if let Some(stored) = world.store.schedules.borrow_mut().get_mut("stopped") {
        stored.ledger.occurrence = None;
    }
    let report = world.tick("2026-09-21T16:00:00Z");
    assert!(
        report.launched.contains(&(String::from("stopped"), false)),
        "resolved, it fires again"
    );
}

/// While a stopped run's result can't be kept, as the place for them is
/// full, its schedule is held all the same: the hours go by, and it isn't
/// said to be refused. Once there's room it's kept, and still held.
#[test]
fn a_stopped_run_holds_its_schedule_while_its_result_waits_to_be_kept() {
    let mut world = World::new();
    schedule(
        &world.store,
        "stopped",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    assert_eq!(world.tick("2026-09-21T13:00:00Z").launched.len(), 1);
    *world.store.full.borrow_mut() = true;
    world.launcher.run(0).stop();
    let report = world.tick("2026-09-21T13:01:00Z");
    assert!(report.parked.is_empty(), "there was no room");
    let state = |world: &World| fire_of(world, "stopped").map(|fire| fire.state);
    let ended = state(&world).unwrap();
    assert!(matches!(ended, OccurrenceState::Finished { .. }));
    assert!(ended.is_held());
    for hour in ["14", "15"] {
        let report = world.tick(&format!("2026-09-21T{hour}:00:00Z"));
        assert_eq!(report.held, ["stopped"], "at {hour}:00");
        assert!(report.refused.is_empty() && report.launched.is_empty());
    }
    *world.store.full.borrow_mut() = false;
    let report = world.tick("2026-09-21T15:01:00Z");
    assert_eq!(report.parked, ["stopped"]);
    let stopped = OccurrenceState::Stopped { started: true };
    assert_eq!(state(&world), Some(stopped));
}

/// A one-shot, a follow-up among them, whose run was stopped isn't removed
/// with its fire: it stays, held, for the owner to see, run again or
/// resolve. Another one-shot's failure is resolved and removed.
#[test]
fn a_stopped_one_shot_stays_held_rather_than_removed() {
    let mut world = World::new();
    let grants = vec![send("local")];
    let parent = FollowupParent {
        grants: &grants,
        channel: "local",
        depth: 0,
    };
    let now = ts("2026-09-21T12:00:00Z");
    let followup = validate_followup(
        String::from("sch-f"),
        &parent,
        String::from("again"),
        60,
        grants.clone(),
        now,
    )
    .unwrap();
    world
        .store
        .schedules
        .borrow_mut()
        .insert(followup.id.clone(), followup.clone());
    let due = Timestamp::from_second(followup.next_due)
        .unwrap()
        .to_string();
    assert_eq!(world.tick(&due).launched, [(String::from("sch-f"), false)]);
    world.launcher.run(0).stop();
    let report = world.tick("2026-09-21T12:02:00Z");
    assert_eq!(report.held, ["sch-f"], "a stopped one-shot isn't held");
    assert!(report.removed.is_empty(), "removed with its fire");
    assert_eq!(
        fire_of(&world, "sch-f").map(|fire| fire.state),
        Some(OccurrenceState::Stopped { started: true })
    );
    assert!(world.tick("2026-09-21T13:00:00Z").launched.is_empty());
}

/// A hook whose run was stopped for a secret is held: its event fires it no
/// more, and that's said. It's held before it's told, and while the store
/// can't hold it, it stays in memory, so it doesn't fire either.
#[test]
fn a_stopped_hook_run_holds_its_hook() {
    let mut world = World::new();
    world.hook("hk-1", message("local"), vec![send("local")]);
    world.hook("hk-2", message("local"), vec![send("local")]);
    let report = world.tick_with("2026-09-21T12:00:00Z", &[message("local")]);
    assert_eq!(report.launched.len(), 2);
    world.launcher.run(0).stop();
    world.launcher.run(1).finish(Err("the model was down"));
    // The store can't hold it this tick: nothing's told, and it's kept.
    *world.store.fail_next.borrow_mut() = Some("hook");
    let report = world.tick_with("2026-09-21T12:01:00Z", &[message("local")]);
    let stopped = world.requests().first().unwrap().schedule_id.clone();
    let other = world.requests().get(1).unwrap().schedule_id.clone();
    assert!(!report.parked.contains(&stopped), "told before it was held");
    let only = std::slice::from_ref(&stopped);
    assert_eq!(report.skipped, only, "fired while unheld");
    assert_eq!(report.launched, [(other, false)]);
    let report = world.tick("2026-09-21T12:02:00Z");
    assert_eq!(report.held, only, "held once the store can");
    assert_eq!(report.parked, only, "told once it's held");
    assert!(
        world
            .store
            .hooks
            .borrow()
            .iter()
            .any(|hook| hook.id == stopped && hook.held),
        "not held in the store"
    );
    let report = world.tick_with("2026-09-21T12:03:00Z", &[message("local")]);
    assert!(
        report.launched.iter().all(|(id, _)| *id != stopped),
        "a held hook fired"
    );
    assert_eq!(report.held, only, "a held hook isn't said held");
    let runs = world
        .requests()
        .iter()
        .filter(|request| request.schedule_id == stopped)
        .count();
    assert_eq!(runs, 1, "a held hook ran again");
}

/// A run its owner stopped (#1584) is no failure and no pause: nothing of it is
/// delivered, told or kept, no hook fires on its finishing, and it isn't put
/// back. Its schedule goes on to its next time, and says that this one was
/// stopped. One the store can't let go of yet is tried again.
#[test]
fn a_run_its_owner_stopped_is_let_go_of_and_its_schedule_goes_on() {
    let mut world = running_s();
    world.launcher.run(0).stop_by_owner();
    *world.store.stuck.borrow_mut() = true;
    let report = world.gather("2026-09-21T13:00:10Z");
    assert!(report.stopped.is_empty(), "said before it was let go of");
    let said_over = report.ended;
    *world.store.stuck.borrow_mut() = false;
    let report = world.tick("2026-09-21T13:01:00Z");
    let only = TickReport {
        stopped: vec![String::from("s")],
        // Again, as only now does its schedule say that it was stopped.
        ended: vec![String::from("s")],
        ..TickReport::default()
    };
    assert_eq!(said_over, ["s"], "it isn't said to be over");
    assert_eq!(report, only, "no more comes of it, and no hook fires");
    assert!(world.delivery.delivered.borrow().is_empty());
    assert!(world.delivery.failures.borrow().is_empty(), "told of");
    assert!(world.store.parked.borrow().is_empty(), "kept");
    let stored = world.store.load().unwrap().remove(0);
    assert_eq!(
        stored.ledger.stopped,
        Some(ts("2026-09-21T13:00:00Z").as_second())
    );
    let report = world.tick("2026-09-21T14:00:00Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    world.launcher.run(1).finish(Ok("as ever"));
    assert_eq!(world.tick("2026-09-21T14:01:00Z").delivered, ["s"]);
}

/// A run is said to be over as it ends, and once: also one whose answer waits
/// for the owner's resume, and one that's put back to run again (#1584).
#[test]
fn a_run_is_said_to_be_over_as_it_ends() {
    let mut world = running_s();
    world.paused = Pause::On;
    world.launcher.run(0).finish(Ok("done"));
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.ended, ["s"]);
    assert!(report.delivered.is_empty(), "{report:?}");
    world.paused = Pause::Off;
    let report = world.tick("2026-09-21T13:02:00Z");
    assert_eq!(report.delivered, ["s"]);
    assert!(report.ended.is_empty(), "said twice");
    let schedule = world.store.load().unwrap().remove(0);
    assert_eq!(schedule.ledger.stopped, None, "it's said to be stopped");
    let mut world = running_s();
    assert!(
        world.tick("2026-09-21T13:00:30Z").ended.is_empty(),
        "it goes on"
    );
    world.launcher.run(0).refuse(false);
    let report = world.gather("2026-09-21T13:01:00Z");
    assert_eq!(
        (report.ended, report.put_back),
        (vec![String::from("s")], vec![String::from("s")])
    );
}

/// So is one of what fires once, which is done then; a hook's, which fires on
/// its next event; and one whose schedule was removed as it ran.
#[test]
fn a_run_its_owner_stopped_is_let_go_of_whatever_it_was_for() {
    let mut world = World::new();
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-21T13:00"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, "once", once, "2026-09-21T12:00:00Z");
    let _ = world.tick("2026-09-21T13:00:00Z");
    world.launcher.run(0).stop_by_owner();
    let report = world.tick("2026-09-21T13:01:00Z");
    assert_eq!(report.stopped, ["once"]);
    assert_eq!(report.removed, ["once"], "it waits for the owner");
    world.hook("hk-1", message("local"), vec![send("local")]);
    let _ = world.tick_with("2026-09-21T13:02:00Z", &[message("local")]);
    world.launcher.run(1).stop_by_owner();
    let report = world.tick_with("2026-09-21T13:03:00Z", &[message("local")]);
    assert_eq!(report.stopped, ["hk-1"]);
    assert_eq!(report.launched, [(String::from("hk-1"), false)], "held");
    world.launcher.run(2).finish(Ok("triaged"));
    let _ = world.tick("2026-09-21T13:04:00Z");
    schedule(
        &world.store,
        "gone",
        cron("0 * * * *", "UTC"),
        "2026-09-21T13:05:00Z",
    );
    let _ = world.tick("2026-09-21T14:00:00Z");
    world.store.remove("gone").unwrap();
    world.launcher.run(3).stop_by_owner();
    assert_eq!(world.tick("2026-09-21T14:01:00Z").stopped, ["gone"]);
    assert_eq!(
        world.delivery.delivered.borrow().len(),
        1,
        "the hook's answer"
    );
    assert!(world.delivery.failures.borrow().is_empty(), "told of");
    assert!(world.store.parked.borrow().is_empty(), "kept");
}

/// The world with an hourly schedule, `s`, a hook on its finishing, and its
/// run started at 13:00.
fn running_s() -> World {
    let mut world = World::new();
    schedule(
        &world.store,
        "s",
        cron("0 * * * *", "UTC"),
        "2026-09-21T12:00:00Z",
    );
    world.hook("hk-on-s", finished("s"), vec![send("local")]);
    assert_eq!(
        world.tick("2026-09-21T13:00:00Z").launched,
        [(String::from("s"), false)]
    );
    world
}

/// A run that ended is stored and delivered, and its hook started, between
/// ticks: a restart before the next one loses and holds nothing, and its
/// schedule still fires (#1281).
#[test]
fn a_run_that_ended_before_a_restart_holds_nothing() {
    let mut world = running_s();
    let hooked = [(String::from("hk-on-s"), false)];
    let none = TickReport::default();
    assert!(!world.dispatcher.poll(), "still running");
    assert_eq!(world.gather("2026-09-21T13:00:09Z"), none);
    world.launcher.run(0).finish(Ok("stretch"));
    let report = world.gather("2026-09-21T13:00:10Z");
    assert_eq!(report.delivered, ["s"]);
    assert_eq!(report.launched, hooked);
    assert_eq!(world.gather("2026-09-21T13:00:11Z"), none, "taken once");
    world.launcher.run(1).finish(Ok("noted"));
    let report = world.tick("2026-09-21T13:01:00Z");
    assert!(report.launched.is_empty(), "started once: {report:?}");

    world.tick("2026-09-21T14:00:00Z");
    world.launcher.run(2).finish(Ok("stretch again"));
    assert_eq!(world.gather("2026-09-21T14:00:10Z").delivered, ["s"]);
    world.dispatcher = Dispatcher::default();
    assert_eq!(
        world.store.hold_in_flight(None).unwrap().held,
        Vec::<String>::new()
    );
    assert_eq!(
        world.tick("2026-09-21T15:00:00Z").launched,
        [(String::from("s"), false)]
    );
}

/// Between ticks too, a run that ended while paused or away starts no hook,
/// then or later. Paused, its answer waits; away, it's delivered.
#[test]
fn a_run_that_ends_while_paused_starts_no_hook_between_ticks() {
    for (paused, delivered) in [(Pause::On, 0), (Pause::Away, 1)] {
        let mut world = running_s();
        world.paused = paused;
        world.launcher.run(0).finish(Ok("done"));
        let report = world.gather("2026-09-21T13:00:10Z");
        assert_eq!(report.delivered.len(), delivered, "{report:?}");
        assert!(report.launched.is_empty(), "{report:?}");
        assert_eq!(world.dispatcher.active(), 0, "stored");
        world.paused = Pause::Off;
        let report = world.tick("2026-09-21T13:01:00Z");
        assert_eq!(report.delivered.len(), 1 - delivered, "{report:?}");
        assert!(report.launched.is_empty(), "{report:?}");
    }
}

/// What the store doesn't take between ticks is done on the tick: the
/// result, and the hook on its finishing. What it did take is reported.
#[test]
fn a_run_that_ends_as_the_store_fails_is_taken_on_the_tick() {
    for (role, delivered) in [("record", 0), ("hooks", 1)] {
        let mut world = running_s();
        world.launcher.run(0).finish(Ok("done"));
        *world.store.fail_next.borrow_mut() = Some(role);
        let between = world.gather("2026-09-21T13:00:10Z");
        assert_eq!(between.delivered.len(), delivered, "{role}");
        let report = world.tick("2026-09-21T13:01:00Z");
        let mut launched = between.launched;
        launched.extend(report.launched);
        assert_eq!(launched, [(String::from("hk-on-s"), false)], "{role}");
        assert_eq!(world.delivery.delivered.borrow().len(), 1, "{role}");
    }
}

/// While the store can't list the hooks, a schedule's finishing waits once,
/// however often it finishes: its hook starts once.
#[test]
fn a_run_that_finishes_again_is_owed_its_hook_once() {
    let mut world = running_s();
    world.launcher.run(0).finish(Ok("one"));
    *world.store.fail_next.borrow_mut() = Some("hooks");
    world.gather("2026-09-21T13:00:10Z");
    *world.store.fail_next.borrow_mut() = Some("hooks");
    let report = world.tick("2026-09-21T14:00:00Z");
    assert_eq!(report.launched, [(String::from("s"), false)], "told of");
    world.launcher.run(1).finish(Ok("two"));
    let report = world.gather("2026-09-21T14:00:10Z");
    assert_eq!(report.launched, [(String::from("hk-on-s"), false)]);
    assert!(report.skipped.is_empty(), "{report:?}");
}

/// A message that comes in as the store fails starts its hook on a later
/// tick, once, however many came (#1293): the caller tells of each once.
#[test]
fn a_message_that_comes_as_the_store_fails_starts_its_hook_later() {
    for role in ["load", "hooks"] {
        let mut world = World::new();
        world.hook("hk-in", message("local"), vec![send("local")]);
        for minute in ["00", "01"] {
            *world.store.fail_next.borrow_mut() = Some(role);
            let at = format!("2026-09-21T13:{minute}:00Z");
            let report = world.try_tick_with(&at, &[message("local")]);
            assert_eq!(report.is_err(), role == "load", "{role}");
            assert!(report.is_ok_and(|report| report.launched.is_empty()) || role == "load");
        }
        let report = world.tick("2026-09-21T13:02:00Z");
        assert_eq!(report.launched, [(String::from("hk-in"), false)], "{role}");
        let report = world.tick("2026-09-21T13:03:00Z");
        assert!(
            report.launched.is_empty() && report.skipped.is_empty(),
            "{role}: {report:?}"
        );
    }
}

/// A message whose hook is still owed as a pause begins starts none, then
/// or after it; nor does one that came during it. A pause over before the
/// next tick is one all the same.
#[test]
fn a_message_before_or_in_a_pause_starts_no_hook_after_it() {
    for seen in [Some(Pause::On), Some(Pause::Away), None] {
        let mut world = World::new();
        world.hook("hk-in", message("local"), vec![send("local")]);
        *world.store.fail_next.borrow_mut() = Some("hooks");
        world.tick_with("2026-09-21T13:00:00Z", &[message("local")]);
        world.pauses = 1;
        if let Some(paused) = seen {
            world.paused = paused;
            let held = world.tick_with("2026-09-21T13:01:00Z", &[message("local")]);
            assert!(held.launched.is_empty(), "{held:?}");
            world.paused = Pause::Off;
        }
        let report = world.tick("2026-09-21T13:02:00Z");
        assert!(report.launched.is_empty(), "{seen:?}: {report:?}");
        let report = world.tick_with("2026-09-21T13:03:00Z", &[message("local")]);
        assert_eq!(report.launched.len(), 1, "{seen:?}: one since starts it");
    }
}

/// A fire left in flight and not held yet keeps only its own schedule from
/// firing: the others' fires run (#1293).
#[test]
fn a_fire_left_in_flight_and_not_held_stops_only_its_own_schedule() {
    let mut world = running_s();
    schedule(
        &world.store,
        "t",
        cron("0 * * * *", "UTC"),
        "2026-09-21T13:30:00Z",
    );
    // The broker dies with the run out, and the next can't hold its fire.
    world.dispatcher = Dispatcher::default();
    let report = world.tick("2026-09-21T14:00:00Z");
    assert_eq!(report.launched, [(String::from("t"), false)]);
    assert_eq!(report.skipped, ["s"]);
    assert!(world.dispatcher.runs("t") && !world.dispatcher.runs("s"));
}

/// While the model's provider refuses the key, what's due waits: unclaimed,
/// however long, and not counted as a try. Once it's taken again each starts
/// once, a one-off among them, and what the owner asked for never waited
/// (#1444).
#[test]
fn what_is_due_waits_for_the_model_and_starts_once_after() {
    let mut world = World::new();
    schedule(
        &world.store,
        "sch-often",
        cron("*/5 9 * * *", "UTC"),
        "2026-09-05T08:59:00Z",
    );
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-05T09:02"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, "sch-once", once, "2026-09-05T08:59:00Z");
    schedule(
        &world.store,
        "sch-asked",
        cron("0 9 * * *", "UTC"),
        "2026-09-05T08:59:00Z",
    );
    if let Some(asked) = world.store.schedules.borrow_mut().get_mut("sch-asked") {
        asked.ledger.retried = true;
    }
    world.model = ModelHold::On;
    let before = world.store.schedules.borrow().clone();
    assert_eq!(
        world.ticks(60, 90),
        [(60, String::from("sch-asked"))],
        "only what they asked for"
    );
    world.launcher.run(0).finish(Ok("done"));
    let report = world.tick(&minute(90));
    assert_eq!(report.model_waits, ["sch-often", "sch-once"]);
    assert_eq!(report.tried, None);
    for id in ["sch-often", "sch-once"] {
        assert_eq!(
            world.store.schedules.borrow().get(id),
            before.get(id),
            "as it was"
        );
    }
    world.model = ModelHold::Off;
    let mut after = world.ticks(91, 92);
    after.sort();
    assert_eq!(
        after,
        ["sch-often", "sch-once"].map(|id| (91, String::from(id)))
    );
    world.launcher.run(1).finish(Ok("done"));
    world.launcher.run(2).finish(Ok("done"));
    assert_eq!(world.ticks(92, 95), [], "once each");
    assert!(!world.store.schedules.borrow().contains_key("sch-once"));
    assert_eq!(*world.delivery.failures.borrow(), []);
}

/// A feed calls no model, so it isn't held back for one.
#[test]
fn a_feed_does_not_wait_for_the_model() {
    let mut world = World::new();
    let daily = cron("0 9 * * *", "UTC");
    schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
    if let Some(feed) = world.store.schedules.borrow_mut().get_mut("sch-1") {
        feed.feed = Some(hatchling_core::FeedSpec {
            goals: None,
            tracking: true,
            tracking_source: None,
            memory_tags: Vec::new(),
            lookback_hours: 24,
            max_items: 20,
        });
    }
    world.model = ModelHold::On;
    assert_eq!(world.ticks(60, 62), [(60, String::from("sch-1"))]);
}

/// An approved script calls no model, so it runs on its time while the model
/// can't be called, and is never the one try (WO-079, #1444).
#[test]
fn a_script_does_not_wait_for_the_model() {
    let mut world = World::new();
    scripted(&world, 0);
    let hourly = cron("0 * * * *", "UTC");
    schedule(&world.store, "other", hourly, "2026-09-21T12:00:00Z");
    world.model = ModelHold::On;
    let report = world.tick("2026-09-21T13:00:00Z");
    assert_eq!(report.launched, [(String::from("s"), false)]);
    assert_eq!(report.model_waits, ["other"]);
    world.launcher.run(0).finish(Ok(""));
    let _ = world.tick("2026-09-21T13:01:00Z");
    world.model = ModelHold::OneTry;
    let report = world.tick("2026-09-21T14:00:00Z");
    assert_eq!(world.launcher.scripts.borrow().len(), 2);
    assert_eq!(
        report.tried.as_deref(),
        Some("other"),
        "a script was the try"
    );
}

/// Time for a try, the one due longest that can start is let through, alone,
/// and named: not one whose last run is still out, nor one kept waiting for
/// memory.
#[test]
fn one_try_is_the_one_due_longest_that_can_start() {
    let mut world = World::new();
    for (id, when) in [
        ("sch-a", "0 8,9 * * *"),
        ("sch-b", "2 9 * * *"),
        ("sch-c", "1 9 * * *"),
    ] {
        schedule(&world.store, id, cron(when, "UTC"), "2026-09-05T00:00:00Z");
    }
    assert_eq!(world.ticks(0, 1), [(0, String::from("sch-a"))]);
    world.model = ModelHold::OneTry;
    world.memory_low = true;
    let low = world.tick(&minute(62));
    assert_eq!(
        (low.launched.len(), low.tried),
        (0, None),
        "short of memory"
    );
    world.memory_low = false;
    let report = world.tick(&minute(63));
    assert_eq!(report.launched, [(String::from("sch-c"), true)]);
    assert_eq!(report.tried.as_deref(), Some("sch-c"));
    assert_eq!(report.model_waits, ["sch-b"], "sch-a's last run is out");
}

/// A run refused before it did anything is put back: due as it was, with
/// nobody told of a failure and nothing fired by its finishing. A one-off
/// isn't lost.
#[test]
fn a_run_refused_before_it_did_anything_is_put_back() {
    let mut world = World::new();
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-05T09:00"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, "sch-once", once, "2026-09-05T00:00:00Z");
    schedule(
        &world.store,
        "sch-b",
        cron("1 9 * * *", "UTC"),
        "2026-09-05T00:00:00Z",
    );
    let finished = HookSource::ScheduleRunFinished {
        schedule_id: String::from("sch-once"),
    };
    world.hook("hook-1", finished, vec![send("local")]);
    assert_eq!(world.ticks(60, 61), [(60, String::from("sch-once"))]);
    world.launcher.run(0).refuse(false);
    world.model = ModelHold::On;
    // The store can't yet: it's kept, and tried again.
    *world.store.fail_next.borrow_mut() = Some("put_back");
    assert_eq!(world.tick(&minute(61)).put_back, Vec::<String>::new());
    let report = world.tick(&minute(62));
    assert_eq!(report.put_back, ["sch-once"]);
    assert_eq!(report.parked, Vec::<String>::new());
    assert_eq!(
        world.next_due("sch-once").as_deref(),
        Some("2026-09-05T09:00:00Z")
    );
    assert_eq!(*world.delivery.failures.borrow(), []);
    assert_eq!(*world.store.parked.borrow(), []);
    // The other, not refused yet, is the next to try, though due after it.
    world.model = ModelHold::OneTry;
    assert_eq!(world.tick(&minute(63)).tried.as_deref(), Some("sch-b"));
    world.launcher.run(1).finish(Ok("done"));
    world.model = ModelHold::Off;
    assert_eq!(world.ticks(64, 66), [(64, String::from("sch-once"))]);
    world.launcher.run(2).finish(Ok("done"));
    assert_eq!(world.ticks(66, 67), [(66, String::from("hook-1"))]);
}

/// So is one whose model's calls were used up before it did anything, and
/// it starts once they aren't (#1444).
#[test]
fn a_run_whose_calls_were_used_up_is_put_back() {
    let mut world = World::new();
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-05T09:00"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, "sch-once", once, "2026-09-05T00:00:00Z");
    assert_eq!(world.ticks(60, 61), [(60, String::from("sch-once"))]);
    world.launcher.run(0).use_up(&minute(62));
    world.model = ModelHold::On;
    assert_eq!(world.tick(&minute(61)).put_back, ["sch-once"]);
    assert_eq!(world.tick(&minute(62)).model_waits, ["sch-once"]);
    assert_eq!(
        world.next_due("sch-once").as_deref(),
        Some("2026-09-05T09:00:00Z")
    );
    assert_eq!(*world.delivery.failures.borrow(), []);
    assert_eq!(*world.store.parked.borrow(), []);
    world.model = ModelHold::Off;
    assert_eq!(world.ticks(63, 65), [(63, String::from("sch-once"))]);
}

impl World {
    /// The run at `place` ends as its model's calls are used up, in the
    /// minute `at`, which hold it, and are over in the next.
    fn used_up(&mut self, place: usize, at: u32) -> TickReport {
        self.used_up_until(place, at, at + 1)
    }

    /// The same, but they're used up until the minute `until`, and a call
    /// that's answered lets go of that at once.
    fn used_up_until(&mut self, place: usize, at: u32, until: u32) -> TickReport {
        self.launcher.run(place).use_up(&minute(until));
        self.model = ModelHold::On;
        let report = self.tick(&minute(at));
        self.model = ModelHold::Off;
        report
    }

    /// The runs started as a last try, by their place.
    fn last_tries(&self) -> Vec<usize> {
        self.launcher.last_tries.borrow().clone()
    }

    /// How many times each failed run the owner was told of was tried, and
    /// whether that was all.
    fn told_tries(&self) -> Vec<(Option<u32>, bool)> {
        let failures = self.delivery.failures.borrow();
        failures
            .iter()
            .map(|told| (told.tries, told.last))
            .collect()
    }
}

/// Stores a schedule of one fire, at 09:00, the minute 60.
fn once(world: &World, id: &str) {
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-05T09:00"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, id, once, "2026-09-05T00:00:00Z");
}

/// The same fire is put back three times in a row at most as its model's
/// calls are used up, and an hour on the fourth is told it's the last: turned
/// away again it failed, its owner is told how often it was tried, and a
/// one-off is over (#1444). So its finishing starts what's on it.
#[test]
fn a_fire_used_up_three_times_in_a_row_has_one_last_try() {
    let mut world = World::new();
    once(&world, "sch-once");
    let finished = HookSource::ScheduleRunFinished {
        schedule_id: String::from("sch-once"),
    };
    world.hook("hook-1", finished, vec![send("local")]);
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        assert_eq!(world.ticks(at, at + 1), [(at, String::from("sch-once"))]);
        let report = world.used_up(time, at + 1);
        assert_eq!(report.put_back, ["sch-once"], "{time}");
    }
    assert_eq!(world.ticks(120, 121).len(), 1, "59 minutes on");
    assert_eq!(world.last_tries(), Vec::<usize>::new());
    assert_eq!(world.used_up(3, 121).put_back, ["sch-once"]);
    // The owner paused and went on: it's due as it was, so it's the same fire.
    world.pauses += 1;
    assert_eq!(world.ticks(130, 131).len(), 1);
    assert_eq!(world.last_tries(), [4]);
    let report = world.used_up(4, 131);
    assert_eq!(report.put_back, Vec::<String>::new());
    assert_eq!(report.removed, ["sch-once"], "{report:?}");
    assert_eq!(world.told_tries(), [(Some(5), true)]);
    let parked = world.store.parked.borrow().clone();
    let kept: Vec<_> = parked.iter().map(|parked| parked.text.as_str()).collect();
    assert_eq!(
        kept,
        [
            "It was tried 5 times, and its calls were turned away each time: a limit on them was used up."
        ]
    );
    assert_eq!(world.ticks(132, 133), [(132, String::from("hook-1"))]);
}

/// How often a fire was put back is kept while its run goes on, over ticks at
/// which the schedule's due time is its next fire's (#1444).
#[test]
fn a_fire_used_up_by_runs_of_some_minutes_has_one_last_try() {
    let mut world = World::new();
    let often = cron("0 */3 * * *", "UTC");
    schedule(&world.store, "s", often, "2026-09-05T08:59:00Z");
    let fire = world.next_due("s");
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        assert_eq!(world.ticks(at, at + 3).len(), 1, "{at}");
        assert_ne!(world.next_due("s"), fire, "{at}");
        assert_eq!(world.used_up(time, at + 3).put_back, ["s"], "{at}");
        assert_eq!(world.next_due("s"), fire, "{at}");
    }
    assert_eq!(world.ticks(143, 146).len(), 1);
    assert_eq!(world.last_tries(), [3]);
    assert_eq!(world.used_up(3, 146).parked, ["s"]);
    assert_eq!(world.told_tries(), [(Some(4), false)]);
}

/// A last try that ends any other way is told of as any that failed, and one
/// that isn't a one-off runs at its next fire, counted anew (#1444).
#[test]
fn a_last_try_that_fails_otherwise_says_what_it_did() {
    let mut world = World::new();
    let often = cron("0 */3 * * *", "UTC");
    schedule(&world.store, "s", often, "2026-09-05T08:59:00Z");
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["s"]);
    }
    assert_eq!(world.ticks(130, 131).len(), 1);
    assert_eq!(world.last_tries(), [3]);
    world.launcher.run(3).finish(Err("the model is busy"));
    assert_eq!(world.tick(&minute(131)).parked, ["s"]);
    assert_eq!(world.told_tries(), [(None, false)]);
    assert_eq!(world.ticks(240, 241).len(), 1, "noon, its next");
    assert_eq!(world.used_up(4, 241).put_back, ["s"]);
    assert_eq!(world.last_tries(), [3]);
}

/// A schedule every three hours, whose fire at 09:00 is put back three times
/// and turned away on its last try too, at 10:10 (#1444).
fn turned_away_on_its_last_try(world: &mut World) {
    let often = cron("0 */3 * * *", "UTC");
    schedule(&world.store, "s", often, "2026-09-05T08:59:00Z");
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["s"]);
    }
    assert_eq!(world.ticks(130, 131).len(), 1);
    assert_eq!(world.used_up(3, 131).parked, ["s"]);
    assert_eq!(world.last_tries(), [3]);
    assert_eq!(world.told_tries(), [(Some(4), false)]);
}

/// Once a schedule's last try was turned away, each of its next fires is a
/// last try as well, which holds nothing back: turned away it failed, and it
/// isn't kept, as its owner heard of it already. A run that fails with no
/// answer says nothing of that, and one that gets an answer ends it, whether
/// it failed after or not (#1444).
#[test]
fn the_fires_after_a_last_try_turned_away_are_last_tries_until_one_is_answered() {
    for failed in [false, true] {
        let mut world = World::new();
        turned_away_on_its_last_try(&mut world);
        assert_eq!(world.ticks(240, 241).len(), 1, "noon");
        assert_eq!(world.last_tries(), [3, 4]);
        let report = world.used_up(4, 241);
        assert_eq!(report.failed_again, ["s"], "{report:?}");
        let other = (report.put_back, report.parked, report.delivered);
        assert_eq!(other, Default::default(), "nothing else");
        assert_eq!(world.told_tries().len(), 1, "less than a day ago");
        assert_eq!(world.store.parked.borrow().len(), 1, "the one told of");
        assert_eq!(world.ticks(420, 421).len(), 1, "15:00");
        world.launcher.run(5).finish(Err("no room"));
        assert_eq!(world.tick(&minute(421)).parked, ["s"]);
        assert_eq!(world.told_tries(), [(Some(4), false), (None, false)]);
        assert_eq!(world.ticks(600, 601).len(), 1, "18:00");
        assert_eq!(world.last_tries(), [3, 4, 5, 6]);
        let run = world.launcher.run(6);
        *run.answered.borrow_mut() = failed;
        run.finish(if failed { Err("no room") } else { Ok("done") });
        let _ = world.tick(&minute(601));
        assert_eq!(world.ticks(780, 781).len(), 1, "21:00");
        assert_eq!(world.last_tries(), [3, 4, 5, 6], "{failed}");
        assert_eq!(world.used_up(7, 781).put_back, ["s"], "{failed}");
    }
}

/// A schedule asked for in a side chat is that chat's as often as it's put
/// back: each run is told where it was asked. Once the chat is deleted, the
/// last try's answer names it, and so does its failure. What's kept of that is
/// known as such the next time, so it isn't kept twice (WO-078, #1444).
#[test]
fn one_put_back_stays_its_chats_and_names_it_once_deleted() {
    for answered in [true, false] {
        let mut world = World::new();
        let often = cron("0 */3 * * *", "UTC");
        let mut asked = schedule(&world.store, "s", often, "2026-09-05T08:59:00Z");
        let mut aside = hatchling_scheduler::AskedIn {
            chat_id: String::from("chat-1"),
            deleted: None,
            apart: None,
            back: None,
        };
        asked.asked_in = Some(aside.clone());
        let _ = world.store.schedules.borrow_mut().insert("s".into(), asked);
        for (time, at) in [(0, 60), (1, 70), (2, 80)] {
            assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
            assert_eq!(world.used_up(time, at + 1).put_back, ["s"]);
        }
        aside.deleted = Some(String::from("Taxes"));
        if let Some(schedule) = world.store.schedules.borrow_mut().get_mut("s") {
            schedule.asked_in = Some(aside.clone());
        }
        assert_eq!(world.ticks(130, 131).len(), 1);
        let sides: Vec<Option<String>> = world.requests().into_iter().map(|run| run.side).collect();
        assert_eq!(sides, vec![Some(String::from("chat-1")); 4]);
        let named = |run: &RunRequest| run.task.contains("Taxes");
        assert!(!world.requests().iter().any(named), "no run is told that");
        assert_eq!(world.last_tries(), [3]);
        if answered {
            world.launcher.run(3).finish(Ok("the summary"));
            let _ = world.tick(&minute(131));
            let named = "Asked in a chat you deleted, “Taxes”.\n\nthe summary";
            let said = world.delivery.delivered.borrow();
            let said: Vec<&str> = said.iter().map(|(_, text)| text.as_str()).collect();
            assert_eq!(said, [named]);
            continue;
        }
        assert_eq!(world.used_up(3, 131).parked, ["s"]);
        assert_eq!(world.ticks(240, 241).len(), 1, "noon");
        assert_eq!(world.used_up(4, 241).failed_again, ["s"]);
        let failures = world.delivery.failures.borrow();
        let told: Vec<_> = failures
            .iter()
            .map(|told| (told.tries, told.asked_in.clone()))
            .collect();
        assert_eq!(told, [(Some(4), Some(aside))]);
        assert_eq!(world.store.parked.borrow().len(), 1);
    }
}

/// A run that doesn't say whether its model answered it.
struct Unsaid(FakeRun);

impl Run for Unsaid {
    fn poll(&mut self) -> Option<Result<String, String>> {
        self.0.poll()
    }

    fn ending(&self) -> Option<Ending> {
        self.0.ending()
    }
}

#[derive(Default)]
struct LaunchesUnsaid(FakeLauncher);

impl Launcher for LaunchesUnsaid {
    type Run = Unsaid;

    fn launch(&self, request: RunRequest) -> Result<Unsaid, String> {
        self.0.launch(request).map(Unsaid)
    }

    fn launch_last(&self, request: RunRequest) -> Result<Unsaid, String> {
        self.0.launch_last(request).map(Unsaid)
    }

    fn launch_script(&self, request: RunRequest, _: &ScheduledScript) -> Result<Unsaid, String> {
        self.launch(request)
    }
}

/// One that failed and doesn't say isn't taken for one that was answered: the
/// next fire is a last try still (#1444).
#[test]
fn a_run_that_does_not_say_leaves_the_next_fire_a_last_try() {
    let store = MemStore::default();
    let often = cron("0 */3 * * *", "UTC");
    schedule(&store, "s", often, "2026-09-05T08:59:00Z");
    let (launcher, delivery) = (LaunchesUnsaid::default(), FakeDelivery::default());
    let (held, authenticated) = (held(), BTreeSet::from([String::from("local")]));
    let mut dispatcher = Dispatcher::default();
    let mut started = |at: u32| {
        let services = Services {
            store: &store,
            launcher: &launcher,
            delivery: &delivery,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let report = dispatcher.tick(ts(&minute(at)), &services).unwrap();
        report.launched.len()
    };
    for (place, at) in [(0, 60), (1, 61), (2, 62), (3, 122)] {
        assert_eq!(started(at), 1, "{at}");
        launcher.0.run(place).use_up(&minute(at + 1));
    }
    assert_eq!(started(123), 0, "its last try was turned away");
    assert_eq!(started(240), 1, "noon");
    launcher.0.run(4).finish(Err("no room"));
    assert_eq!(started(241), 0);
    assert_eq!(started(420), 1, "15:00");
    assert_eq!(*launcher.0.last_tries.borrow(), [3, 4, 5]);
}

/// Its owner hears of it once a day at most: at the first, and at the first
/// fire a day later. What's kept is the last they were told of, and that alone
/// (#1444).
#[test]
fn one_turned_away_at_each_fire_is_told_of_once_a_day() {
    let mut world = World::new();
    turned_away_on_its_last_try(&mut world);
    // 10:11 on the 5th; its fires are at each third hour from noon on.
    let mut told = Vec::new();
    for fire in 0..18_u32 {
        let hour = 12 + 3 * fire;
        let (day, hour) = (5 + hour / 24, hour % 24);
        let time = |minute: u32| format!("2026-09-{day:02}T{hour:02}:{minute:02}:00Z");
        let place = 4 + usize::try_from(fire).unwrap();
        assert_eq!(world.tick(&time(0)).launched.len(), 1, "{day} {hour}");
        let before = world.told_tries().len();
        world.launcher.run(place).use_up(&time(2));
        let report = world.tick(&time(1));
        let is_told = world.told_tries().len() > before;
        if is_told {
            told.push((day, hour));
        }
        let ended = (report.parked.len(), report.failed_again.len());
        assert_eq!(ended, if is_told { (1, 0) } else { (0, 1) }, "{day} {hour}");
        assert_eq!(world.store.parked.borrow().len(), 1, "{day} {hour}");
    }
    assert_eq!(told, [(6, 12), (7, 12)]);
    assert_eq!(world.told_tries().last(), Some(&(Some(1), false)));
    let parked = world.store.parked.borrow().clone();
    let kept: Vec<_> = parked
        .iter()
        .map(|parked| (parked.text.as_str(), parked.due))
        .collect();
    let last = "2026-09-07T12:00:00Z".parse::<Timestamp>().unwrap();
    assert_eq!(
        kept,
        [(
            "It was tried again, and its calls were turned away again: a limit on them was used up.",
            last.as_second()
        )]
    );
}

/// One its owner isn't told of, which can't be let go in the store yet, isn't
/// told of or kept on the next tick either: it goes then (#1444).
#[test]
fn one_turned_away_again_that_cannot_be_let_go_yet_stays_untold() {
    let mut world = World::new();
    turned_away_on_its_last_try(&mut world);
    let kept = world.store.parked.borrow().clone();
    assert_eq!(world.ticks(240, 241).len(), 1, "noon");
    *world.store.stuck.borrow_mut() = true;
    assert_eq!(world.used_up(4, 241).failed_again, [""; 0]);
    let waits = fire_of(&world, "s").unwrap().state;
    assert!(
        matches!(waits, OccurrenceState::Finished { .. }),
        "{waits:?}"
    );
    *world.store.stuck.borrow_mut() = false;
    let report = world.tick(&minute(242));
    assert_eq!(report.failed_again, ["s"], "{report:?}");
    assert_eq!(fire_of(&world, "s"), None);
    assert_eq!(world.told_tries().len(), 1, "the first");
    assert_eq!(*world.store.parked.borrow(), kept);
}

/// One its owner couldn't be told of is kept all the same, in the place of the
/// one before, and they're told at the next. One they were told of that can't
/// be kept yet is kept once it can be, and isn't told of again (#1444).
#[test]
fn one_turned_away_again_that_nobody_was_told_of_is_kept() {
    let mut world = World::new();
    world.delivery.unheard = true;
    let often = cron("0 */3 * * *", "UTC");
    schedule(&world.store, "s", often, "2026-09-05T08:59:00Z");
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["s"]);
    }
    for (place, at) in [(3, 130), (4, 240), (5, 420)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(place, at + 1).parked, ["s"], "{at}");
        assert_eq!(world.store.parked.borrow().len(), 1, "{at}");
    }
    assert_eq!(world.told_tries(), []);
    world.delivery.unheard = false;
    *world.store.full.borrow_mut() = true;
    assert_eq!(world.ticks(600, 601).len(), 1, "18:00");
    let report = world.used_up(6, 601);
    assert_eq!((report.parked.len(), report.failed_again.len()), (0, 0));
    assert_eq!(world.told_tries(), [(Some(1), false)]);
    *world.store.full.borrow_mut() = false;
    assert_eq!(world.tick(&minute(602)).parked, ["s"], "kept now");
    assert_eq!(world.told_tries().len(), 1);
    let kept: Vec<i64> = (world.store.parked.borrow().iter())
        .map(|parked| parked.due)
        .collect();
    let last = "2026-09-05T18:00:00Z".parse::<Timestamp>().unwrap();
    assert_eq!(kept, [last.as_second()]);
}

/// What's kept of a run turned away on its last try takes the place of the
/// same schedule's before it, and of nothing else (#1444).
#[test]
fn only_a_schedules_own_turned_away_one_is_replaced() {
    let mut world = World::new();
    turned_away_on_its_last_try(&mut world);
    let first = world.store.parked.borrow().first().unwrap().clone();
    let again = Parked {
        text: String::from(
            "It was tried again, and its calls were turned away again: a limit on them was used up.",
        ),
        due: first.due + 1,
        ..first.clone()
    };
    assert!(again.replaces(&first) && first.replaces(&again));
    for other in [
        Parked {
            schedule_id: String::from("other"),
            ..first.clone()
        },
        Parked {
            text: String::from("the run exited 1"),
            ..first.clone()
        },
        // An answer that says the same words.
        Parked {
            reason: String::from("delivery failed twice: no client"),
            ..first
        },
    ] {
        assert!(!again.replaces(&other), "{other:?}");
        assert!(!other.replaces(&again), "{other:?}");
    }
}

/// A schedule its owner changed is another, and so is one that was removed: its
/// fires are counted anew, and its owner is told. One nobody changed isn't
/// another as its time moves on (#1444).
#[test]
fn a_schedule_changed_since_its_last_try_is_counted_anew() {
    for change in ["time", "task", "grants", "channel", "removed", "none"] {
        let mut world = World::new();
        turned_away_on_its_last_try(&mut world);
        {
            let mut schedules = world.store.schedules.borrow_mut();
            let kept = schedules.get_mut("s").unwrap();
            match change {
                "time" => kept.when = cron("0 */2 * * *", "UTC"),
                "task" => kept.task = String::from("a smaller one"),
                "grants" => kept.grants = vec![send("local")],
                "channel" => kept.channel = String::from("other"),
                _ => {}
            }
        }
        if change == "removed" {
            let removed = world.store.schedules.borrow_mut().remove("s").unwrap();
            assert_eq!(world.ticks(200, 201), []);
            let mut schedules = world.store.schedules.borrow_mut();
            schedules.insert(String::from("s"), removed);
        }
        assert_eq!(world.ticks(240, 241).len(), 1, "{change}");
        let last = if change == "none" { 2 } else { 1 };
        assert_eq!(world.last_tries().len(), last, "{change}");
    }
}

/// So is each once runs call another model, server or key, and after a
/// restart: that's the count of one that was put back as well (#1444).
#[test]
fn another_model_or_a_restart_ends_the_last_tries() {
    for change in ["model", "restart"] {
        let mut world = World::new();
        world.dispatcher.runs_call("one");
        turned_away_on_its_last_try(&mut world);
        world.dispatcher.runs_call("one");
        assert_eq!(world.ticks(240, 241).len(), 1);
        assert_eq!(world.last_tries(), [3, 4], "the same one");
        assert_eq!(world.used_up(4, 241).failed_again, ["s"]);
        if change == "model" {
            world.dispatcher.runs_call("other");
        } else {
            world.dispatcher = Dispatcher::default();
        }
        for (time, at) in [(5, 420), (6, 430), (7, 440)] {
            assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
            assert_eq!(world.used_up(time, at + 1).put_back, ["s"], "{change}");
        }
        if change == "restart" {
            // Three, and the first was over an hour ago.
            world.dispatcher = Dispatcher::default();
            assert_eq!(world.ticks(500, 501).len(), 1);
            assert_eq!(world.last_tries(), [3, 4], "it begins anew");
            assert_eq!(world.used_up(8, 501).put_back, ["s"]);
        } else {
            assert_eq!(world.ticks(500, 501).len(), 1);
            assert_eq!(world.last_tries(), [3, 4, 8]);
        }
    }
}

/// A last try whose key is refused is put back as any, and nobody is told of a
/// failure. That says nothing of its calls: the count of what was put back
/// begins anew with it, and one whose last try was turned away before has no
/// other kind still (#1444).
#[test]
fn a_last_try_whose_key_is_refused_is_put_back() {
    let mut world = World::new();
    once(&world, "sch-once");
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["sch-once"]);
    }
    let refused = |world: &mut World, place: usize, at: u32| {
        world.launcher.run(place).refuse(false);
        world.model = ModelHold::On;
        let report = world.tick(&minute(at));
        world.model = ModelHold::Off;
        (report.put_back, report.parked.len())
    };
    assert_eq!(world.ticks(130, 131).len(), 1);
    assert_eq!(world.last_tries(), [3]);
    let put_back = (vec![String::from("sch-once")], 0);
    assert_eq!(refused(&mut world, 3, 131), put_back);
    assert_eq!(world.ticks(132, 133).len(), 1);
    assert_eq!(world.last_tries(), [3], "anew");
    assert_eq!(world.told_tries(), []);

    let mut world = World::new();
    turned_away_on_its_last_try(&mut world);
    assert_eq!(world.ticks(240, 241).len(), 1);
    assert_eq!(refused(&mut world, 4, 241), (vec![String::from("s")], 0));
    assert_eq!(world.ticks(242, 243).len(), 1);
    assert_eq!(world.last_tries(), [3, 4, 5], "as before");
    assert_eq!(world.told_tries().len(), 1);
}

/// A hook's next event after a last try that was turned away is a last try as
/// well, told of once a day, until one gets an answer or the hook is gone
/// (#1444).
#[test]
fn the_events_after_a_hooks_last_try_turned_away_are_last_tries() {
    for gone in [false, true] {
        let mut world = World::new();
        let local = || message("local");
        world.hook("hook-1", local(), vec![send("local")]);
        assert_eq!(world.tick_with(&minute(60), &[local()]).launched.len(), 1);
        for (time, at) in [(0, 61), (1, 63), (2, 121)] {
            assert_eq!(world.used_up(time, at).put_back, ["hook-1"]);
            assert_eq!(world.ticks(at + 1, at + 2).len(), 1, "{time}");
        }
        assert_eq!(world.used_up(3, 123).parked, ["hook-1"]);
        assert_eq!(world.told_tries(), [(Some(4), false)]);
        if gone {
            // Another of the same name, once an event found this one gone.
            world.store.hooks.borrow_mut().clear();
            assert_eq!(world.tick_with(&minute(125), &[local()]).launched, []);
            world.hook("hook-1", local(), vec![send("local")]);
        }
        let next = world.tick_with(&minute(130), &[local()]);
        assert_eq!(next.launched.len(), 1);
        if gone {
            assert_eq!(world.last_tries(), [3]);
            continue;
        }
        assert_eq!(world.last_tries(), [3, 4]);
        let report = world.used_up(4, 131);
        assert_eq!(report.failed_again, ["hook-1"], "not put back");
        assert_eq!(report.parked, Vec::<String>::new());
        assert_eq!(world.told_tries().len(), 1, "they know");
        assert_eq!(world.store.parked.borrow().len(), 1);
        let _ = world.tick_with(&minute(140), &[local()]);
        world.launcher.run(5).finish(Ok("done"));
        assert_eq!(world.tick(&minute(141)).delivered, ["hook-1"]);
        let _ = world.tick_with(&minute(150), &[local()]);
        assert_eq!(world.last_tries(), [3, 4, 5]);
        assert_eq!(world.used_up(6, 151).put_back, ["hook-1"]);
    }
}

/// Put back again before the time its provider gave, as a chat message was
/// answered meanwhile, a fire isn't counted once more: only what comes after
/// that time is (#1444).
#[test]
fn a_fire_used_up_again_before_its_time_is_not_counted() {
    let mut world = World::new();
    once(&world, "sch-once");
    for (time, at) in [(0, 60), (1, 100), (2, 125), (3, 200)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        let report = world.used_up_until(time, at + 1, 600);
        assert_eq!(report.put_back, ["sch-once"], "{time}");
    }
    for (time, at) in [(4, 599), (5, 610)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.last_tries(), Vec::<usize>::new(), "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["sch-once"]);
    }
    assert_eq!(world.ticks(620, 621).len(), 1);
    assert_eq!(world.last_tries(), [6]);
    assert_eq!(world.used_up(6, 621).removed, ["sch-once"]);
    assert_eq!(world.told_tries(), [(Some(7), true)]);
}

/// In a row is of one fire, and for that alone: a run that ends any other
/// way begins the count anew, one whose key is refused too, and so does the
/// next fire of a schedule that moved on (#1444).
#[test]
fn how_often_a_fire_was_used_up_is_counted_in_a_row() {
    for between in ["done", "refused", "moved on"] {
        let mut world = World::new();
        let hourly = cron("0 * * * *", "UTC");
        schedule(&world.store, "s", hourly, "2026-09-05T08:59:00Z");
        for (time, at) in [(0, 60), (1, 62)] {
            assert_eq!(world.ticks(at, at + 1).len(), 1, "{between}: {at}");
            assert_eq!(world.used_up(time, at + 1).put_back, ["s"]);
        }
        assert_eq!(world.ticks(64, 65).len(), 1);
        match between {
            "done" => {
                world.launcher.run(2).finish(Ok("done"));
                assert_eq!(world.tick(&minute(65)).delivered, ["s"]);
            }
            "refused" => {
                world.launcher.run(2).refuse(false);
                world.model = ModelHold::On;
                assert_eq!(world.tick(&minute(65)).put_back, ["s"], "still due");
                world.model = ModelHold::Off;
            }
            _ => {
                // Put back three times, and moved on, as a pause does.
                assert_eq!(world.used_up(2, 65).put_back, ["s"]);
                if let Some(moved) = world.store.schedules.borrow_mut().get_mut("s") {
                    moved.next_due = ts(&minute(125)).as_second();
                }
            }
        }
        for (time, at) in [(3, 125), (4, 130)] {
            assert_eq!(world.ticks(at, at + 1).len(), 1, "{between}: {at}");
            assert_eq!(world.last_tries(), Vec::<usize>::new(), "{between}");
            assert_eq!(world.used_up(time, at + 1).put_back, ["s"]);
        }
    }
}

/// Once runs call another model, server or key, how often a run was turned
/// away says nothing: it's counted anew, and one that was running then isn't
/// counted, nor over if it was its last try (#1444).
#[test]
fn another_model_begins_every_used_up_count_anew() {
    let mut world = World::new();
    once(&world, "sch-once");
    world.dispatcher.runs_call("one");
    for (time, at) in [(0, 60), (1, 70), (2, 80)] {
        world.dispatcher.runs_call("one");
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["sch-once"]);
    }
    assert_eq!(world.ticks(130, 131).len(), 1);
    assert_eq!(world.last_tries(), [3]);
    world.dispatcher.runs_call("other");
    assert_eq!(world.used_up(3, 131).put_back, ["sch-once"], "its last");
    assert_eq!(*world.delivery.failures.borrow(), []);
    for (time, at) in [(4, 132), (5, 140)] {
        assert_eq!(world.ticks(at, at + 1).len(), 1, "{at}");
        assert_eq!(world.used_up(time, at + 1).put_back, ["sch-once"]);
    }
    assert_eq!(world.ticks(200, 201).len(), 1, "two that count");
    assert_eq!(world.last_tries(), [3]);
    assert_eq!(world.used_up(6, 201).put_back, ["sch-once"]);
    // Three, and none was running as runs called a third.
    world.dispatcher.runs_call("a third");
    assert_eq!(world.ticks(210, 211).len(), 1);
    assert_eq!(world.last_tries(), [3]);
}

/// An event's run that's turned away as its model's calls are used up is put
/// back: the event waits, for its own hook, and starts it once more after.
/// Three times in a row at most, as a schedule's (#1444).
#[test]
fn an_events_run_used_up_is_put_back_with_its_event() {
    let mut world = World::new();
    let local = || message("local");
    world.hook("hook-1", local(), vec![send("local")]);
    let first = world.tick_with(&minute(60), &[local()]);
    assert_eq!(first.launched.len(), 1);
    world.hook("hook-2", local(), vec![send("local")]);
    for (time, at) in [(0, 61), (1, 63), (2, 121)] {
        let report = world.used_up(time, at);
        assert_eq!(report.put_back, ["hook-1"], "{time}");
        assert_eq!(report.model_waits, ["hook-1"], "{time}");
        assert_eq!(world.ticks(at + 1, at + 2).len(), 1, "{time}");
    }
    assert_eq!(world.last_tries(), [3]);
    let events: Vec<_> = world
        .requests()
        .iter()
        .map(|run| run.event.clone())
        .collect();
    assert_eq!(
        events,
        vec![Some(local()); 4],
        "the event it was started for"
    );
    world.launcher.run(3).use_up(&minute(124));
    // The next message is another event, though it's come as that one ended,
    // and both hooks are on it. For the first it's a last try as well.
    let report = world.tick_with(&minute(124), &[local()]);
    assert_eq!((report.launched.len(), report.parked.len()), (2, 1));
    assert_eq!(world.told_tries(), [(Some(4), false)]);
    let place = |place: usize| world.requests().get(place).unwrap().schedule_id.clone();
    let last: Vec<_> = world.last_tries().into_iter().map(place).collect();
    assert_eq!(last, ["hook-1", "hook-1"]);
}

/// How often a hook's run was put back is of the event it was for: once that
/// one is gone, by a pause or as the hook is held for the owner, the next is
/// counted anew, though it's of the same kind and comes at once (#1444).
#[test]
fn a_hooks_count_goes_with_its_event() {
    for gone in ["paused", "held"] {
        let mut world = World::new();
        let local = || message("local");
        world.hook("hook-1", local(), vec![send("local")]);
        world.hook("hook-2", local(), vec![send("local")]);
        let first = world.tick_with(&minute(60), &[local()]);
        assert_eq!(first.launched.len(), 2);
        let mine = |world: &World, from: usize| {
            let requests = world.requests();
            let mut own = requests.iter().enumerate().skip(from);
            own.find(|(_, run)| run.schedule_id == "hook-1")
                .map(|(place, _)| place)
                .unwrap()
        };
        let mut place = mine(&world, 0);
        for at in [61, 63, 121] {
            assert_eq!(world.used_up(place, at).put_back, ["hook-1"], "{at}");
            if at < 121 {
                assert_eq!(world.ticks(at + 1, at + 2).len(), 1);
                place = mine(&world, place + 1);
            }
        }
        let hold = |world: &World, held: bool| {
            for hook in world.store.hooks.borrow_mut().iter_mut() {
                hook.held = held && hook.id == "hook-1";
            }
        };
        if gone == "paused" {
            world.paused = Pause::On;
            world.pauses += 1;
        } else {
            hold(&world, true);
        }
        assert_eq!(world.tick(&minute(122)).launched, [], "{gone}");
        world.paused = Pause::Off;
        hold(&world, false);
        let next = world.tick_with(&minute(123), &[local()]);
        assert_eq!(next.launched, [(String::from("hook-1"), false)]);
        assert_eq!(world.last_tries(), Vec::<usize>::new(), "{gone}");
    }
}

/// Only what would start now waits for the model: not a schedule whose fire
/// is held for the owner or whose last run is still out, nor a hook that's
/// held, or out as well (#1444).
#[test]
fn what_would_not_start_anyway_does_not_wait_for_the_model() {
    let mut world = World::new();
    for id in ["sch-held", "sch-out", "sch-due"] {
        let often = cron("*/5 * * * *", "UTC");
        schedule(&world.store, id, often, "2026-09-05T08:59:00Z");
    }
    world.hook("hook-held", message("local"), vec![send("local")]);
    world.hook("hook-out", message("local"), vec![send("local")]);
    let first = world.tick_with(&minute(60), &[message("local")]);
    assert_eq!(first.launched.len(), 5);
    for (place, request) in world.requests().iter().enumerate() {
        match request.schedule_id.as_str() {
            "sch-held" | "hook-held" => world.launcher.run(place).stop(),
            "sch-due" => world.launcher.run(place).finish(Ok("done")),
            _ => {}
        }
    }
    let held = world.tick(&minute(61)).held;
    assert_eq!(held.len(), 2, "{held:?}");
    world.model = ModelHold::On;
    let report = world.tick_with(&minute(65), &[message("local")]);
    assert_eq!(report.launched, []);
    assert_eq!(report.model_waits, ["sch-due"]);
    for place in 0..5 {
        world.launcher.run(place).finish(Ok("done"));
    }
    let report = world.tick(&minute(66));
    let mut waits = report.model_waits;
    waits.sort();
    assert_eq!(waits, ["hook-out", "sch-due", "sch-out"]);
}

/// Each that waits has its turn at the try, a hook as well: first those not
/// refused yet, then whichever was refused longest ago. One refused for its
/// own call takes no try from the rest.
#[test]
fn each_that_waits_has_its_turn_at_the_try() {
    let mut world = World::new();
    for (id, when) in [("sch-a", "0 9 * * *"), ("sch-b", "1 9 * * *")] {
        schedule(&world.store, id, cron(when, "UTC"), "2026-09-05T00:00:00Z");
    }
    let local = || HookSource::ChannelMessage {
        channel: String::from("local"),
    };
    world.hook("hook-1", local(), vec![send("local")]);
    world.model = ModelHold::On;
    let _ = world.tick_with(&minute(62), &[local()]);
    let mut tried = Vec::new();
    for turn in 0..7 {
        world.model = ModelHold::OneTry;
        let report = world.tick(&minute(63 + 2 * turn));
        assert_eq!(report.launched.len(), 1, "one alone");
        tried.extend(report.tried);
        world.launcher.run(tried.len() - 1).refuse(false);
        world.model = ModelHold::On;
        assert_eq!(world.tick(&minute(64 + 2 * turn)).put_back.len(), 1);
    }
    assert_eq!(
        tried,
        [
            "sch-a", "sch-b", "hook-1", "sch-a", "sch-b", "hook-1", "sch-a"
        ]
    );
}

/// A try goes to a hook something happened for, in the very tick it did.
#[test]
fn a_hook_nothing_happened_for_takes_no_try() {
    let mut world = World::new();
    world.hook("hook-a", message("other"), vec![send("local")]);
    world.hook("hook-b", message("local"), vec![send("local")]);
    world.model = ModelHold::OneTry;
    let report = world.tick_with(&minute(0), &[message("local")]);
    assert_eq!(report.tried.as_deref(), Some("hook-b"));
    assert_eq!(report.launched, [(String::from("hook-b"), false)]);
}

/// A hook held for the owner takes no try, and keeps none from a schedule.
#[test]
fn a_held_hook_takes_no_turn_at_the_try() {
    let mut world = World::new();
    let daily = cron("0 9 * * *", "UTC");
    schedule(&world.store, "sch-a", daily, "2026-09-05T00:00:00Z");
    let local = || HookSource::ChannelMessage {
        channel: String::from("local"),
    };
    world.hook("hook-1", local(), vec![send("local")]);
    world.model = ModelHold::On;
    let _ = world.tick_with(&minute(59), &[local()]);
    for hook in world.store.hooks.borrow_mut().iter_mut() {
        hook.held = true;
    }
    for (run, start) in [(0, 60), (1, 62)] {
        world.model = ModelHold::OneTry;
        let report = world.tick(&minute(start));
        assert_eq!(report.tried.as_deref(), Some("sch-a"));
        world.launcher.run(run).refuse(false);
        world.model = ModelHold::On;
        assert_eq!(world.tick(&minute(start + 1)).put_back, ["sch-a"]);
    }
}

/// A fire the owner retried, whose claim failed and had landed, is started
/// once that's settled: refused then, it's still theirs.
#[test]
fn a_retried_fire_settled_then_refused_is_still_the_owners() {
    let mut world = World::new();
    let daily = cron("0 9 * * *", "UTC");
    schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
    if let Some(kept) = world.store.schedules.borrow_mut().get_mut("sch-1") {
        kept.ledger.retried = true;
    }
    *world.store.fail_next.borrow_mut() = Some("landed");
    assert_eq!(world.ticks(60, 61), []);
    assert!(world.dispatcher.unsettled());
    assert_eq!(world.ticks(61, 62), [(61, String::from("sch-1"))]);
    let retried = |world: &World| {
        let schedules = world.store.schedules.borrow();
        schedules.get("sch-1").unwrap().ledger.retried
    };
    assert!(!retried(&world), "claimed");
    world.launcher.run(0).refuse(false);
    world.model = ModelHold::On;
    assert_eq!(world.tick(&minute(62)).put_back, ["sch-1"]);
    assert!(retried(&world), "still the owner's");
}

/// A fire the owner retried starts though the key is refused, once: refused
/// in its turn, it's still theirs, and waits with the rest.
#[test]
fn a_fire_the_owner_retried_waits_once_it_was_refused() {
    let mut world = World::new();
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-05T09:00"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, "sch-1", once.clone(), "2026-09-05T00:00:00Z");
    let retried = |world: &World| {
        let schedules = world.store.schedules.borrow();
        schedules.get("sch-1").unwrap().ledger.retried
    };
    if let Some(kept) = world.store.schedules.borrow_mut().get_mut("sch-1") {
        kept.ledger.retried = true;
    }
    world.model = ModelHold::On;
    assert_eq!(world.ticks(60, 61), [(60, String::from("sch-1"))]);
    world.launcher.run(0).refuse(false);
    let report = world.tick(&minute(61));
    assert_eq!(report.put_back, ["sch-1"]);
    assert!(retried(&world), "still the owner's");
    assert_eq!(world.ticks(62, 70), []);
    // Its claim fails, and may have landed: it's theirs all the same.
    world.model = ModelHold::OneTry;
    *world.store.fail_next.borrow_mut() = Some("landed");
    assert_eq!(world.ticks(70, 71), []);
    world.model = ModelHold::On;
    assert_eq!(world.ticks(71, 75), []);
    assert!(retried(&world), "still the owner's");
    // Tried and ended, it's no longer one that waits: retried again, it
    // starts.
    world.model = ModelHold::OneTry;
    assert_eq!(world.ticks(75, 76), [(75, String::from("sch-1"))]);
    world.launcher.run(1).finish(Ok("done"));
    world.model = ModelHold::On;
    assert_eq!(world.ticks(76, 77), []);
    schedule(&world.store, "sch-1", once, "2026-09-05T00:00:00Z");
    if let Some(kept) = world.store.schedules.borrow_mut().get_mut("sch-1") {
        kept.ledger.retried = true;
    }
    assert_eq!(world.ticks(77, 78), [(77, String::from("sch-1"))]);
}

/// A run refused once it had done something isn't put back, as it would do
/// it again: it failed, and the owner is told.
#[test]
fn a_run_refused_after_it_did_something_failed() {
    let mut world = World::new();
    let daily = cron("0 9 * * *", "UTC");
    schedule(&world.store, "sch-1", daily, "2026-09-05T00:00:00Z");
    assert_eq!(world.ticks(60, 61).len(), 1);
    world.launcher.run(0).refuse(true);
    let report = world.tick(&minute(61));
    assert_eq!((report.put_back.len(), report.parked.len()), (0, 1));
    assert_eq!(world.delivery.failures.borrow().len(), 1);
    assert_eq!(
        world.next_due("sch-1").as_deref(),
        Some("2026-09-06T09:00:00Z")
    );
}

/// What starts on an event waits for the model too, whichever hooks were on
/// it, then starts once. One try starts one hook, and one refused is kept
/// for that hook alone.
#[test]
fn a_hook_waits_for_the_model() {
    let mut world = World::new();
    let local = || HookSource::ChannelMessage {
        channel: String::from("local"),
    };
    world.hook("hook-a", local(), vec![send("local")]);
    world.hook("hook-b", local(), vec![send("local")]);
    world.model = ModelHold::On;
    let report = world.tick_with(&minute(0), &[local()]);
    assert_eq!(report.model_waits, ["hook-a", "hook-b"]);
    assert_eq!(world.ticks(1, 5), []);
    world.model = ModelHold::OneTry;
    let report = world.tick(&minute(5));
    assert_eq!(report.tried.as_deref(), Some("hook-a"));
    assert_eq!(report.launched, [(String::from("hook-a"), false)]);
    assert_eq!(report.model_waits, ["hook-b"]);
    // Between ticks none is tried: that's the tick's to give, which sees the
    // schedules that wait too.
    world.launcher.run(0).refuse(false);
    let report = world.gather(&minute(6));
    assert_eq!((report.tried, report.launched), (None, Vec::new()));
    assert_eq!(report.put_back, ["hook-a"]);
    assert_eq!(report.model_waits, ["hook-a", "hook-b"]);
    assert_eq!(*world.delivery.failures.borrow(), []);
    world.model = ModelHold::Off;
    let started: Vec<String> = world.ticks(7, 9).into_iter().map(|(_, id)| id).collect();
    assert_eq!(started, ["hook-a", "hook-b"]);
}

/// A claim that may have landed as the key was refused is taken back, not
/// started: it's due as it was, and waits.
#[test]
fn a_landed_claim_is_taken_back_while_the_model_cannot_be_called() {
    let mut world = World::new();
    let once = ScheduleSpec::Once {
        at: String::from("2026-09-05T09:00"),
        tz: String::from("UTC"),
    };
    schedule(&world.store, "sch-1", once, "2026-09-05T00:00:00Z");
    *world.store.fail_next.borrow_mut() = Some("landed");
    assert_eq!(world.ticks(60, 61), []);
    assert!(world.dispatcher.unsettled());
    world.model = ModelHold::On;
    assert_eq!(world.ticks(61, 64), []);
    assert!(!world.dispatcher.unsettled());
    assert_eq!(
        world.next_due("sch-1").as_deref(),
        Some("2026-09-05T09:00:00Z")
    );
    world.model = ModelHold::Off;
    assert_eq!(world.ticks(64, 66), [(64, String::from("sch-1"))]);
}

/// A delivery that doesn't tell what a script printed from an agent's answer
/// delivers it as one, of no run, and says what came of that.
#[test]
fn what_a_script_printed_is_delivered_as_an_answer_by_default() {
    struct Plain(Result<bool, String>);
    impl Delivery for Plain {
        fn deliver(&self, _: &str, _: &str) -> Result<(), String> {
            Err(String::from("not this way"))
        }

        fn deliver_scheduled(
            &self,
            channel: &str,
            text: &str,
            run: Option<&str>,
            _: Option<&hatchling_scheduler::AskedIn>,
        ) -> Result<bool, String> {
            assert_eq!((channel, text, run), ("local", "Rain at six.", None));
            self.0.clone()
        }
    }
    for came in [Ok(true), Ok(false), Err(String::from("offline"))] {
        let delivery = Plain(came.clone());
        let said = delivery.deliver_printed("local", "Rain at six.", None);
        assert_eq!(said, came);
    }
}
