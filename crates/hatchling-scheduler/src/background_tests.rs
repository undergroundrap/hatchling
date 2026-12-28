use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;

/// 2026-11-26T11:31:00Z.
const T0: i64 = 1_795_692_660;
const HOUR: i64 = 3600;

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

#[derive(Default)]
struct Mem {
    state: RefCell<State>,
    broken: Cell<bool>,
}

impl Store for Mem {
    type Error = String;

    fn update(&self, change: &mut dyn FnMut(&mut State)) -> Result<State, String> {
        if self.broken.get() {
            return Err(String::from("the store is down"));
        }
        let mut state = self.state.borrow().clone();
        change(&mut state);
        *self.state.borrow_mut() = state.clone();
        Ok(state)
    }
}

/// A run's controls, shared with the test.
#[derive(Default)]
struct Controls {
    outcome: Cell<Option<Outcome>>,
    stops: Cell<u32>,
    more: Cell<bool>,
    answered: Cell<bool>,
}

struct Fake(Rc<Controls>);

impl Run for Fake {
    fn poll(&mut self) -> Option<Outcome> {
        self.0.outcome.get()
    }

    fn stop(&mut self) {
        self.0.stops.set(self.0.stops.get() + 1);
    }

    fn more(&self) -> bool {
        self.0.more.get()
    }

    fn answered(&self) -> bool {
        self.0.answered.get()
    }
}

/// Starts fake runs, and keeps what the store said as each started.
struct Starts {
    store: Rc<Mem>,
    started: RefCell<Vec<(String, bool)>>,
    claimed_first: RefCell<Vec<bool>>,
    controls: RefCell<Vec<Rc<Controls>>>,
    refuse: Cell<bool>,
    /// Those started for the last time in a row, by how many had been.
    last_tries: RefCell<Vec<usize>>,
}

impl Starts {
    fn new(store: &Rc<Mem>) -> Self {
        Self {
            store: Rc::clone(store),
            started: RefCell::new(Vec::new()),
            claimed_first: RefCell::new(Vec::new()),
            controls: RefCell::new(Vec::new()),
            refuse: Cell::new(false),
            last_tries: RefCell::default(),
        }
    }

    fn count(&self) -> usize {
        self.started.borrow().len()
    }

    fn last(&self) -> Rc<Controls> {
        Rc::clone(self.controls.borrow().last().unwrap())
    }
}

impl Launcher for Starts {
    type Run = Fake;

    fn start(&self, name: &str, missed: bool) -> Result<Fake, String> {
        let state = self.store.state.borrow();
        let claimed = state.running.as_deref() == Some(name)
            && state
                .loops
                .get(name)
                .and_then(|kept| kept.due)
                .is_some_and(|due| due > state.seen.unwrap_or(0));
        self.claimed_first.borrow_mut().push(claimed);
        if self.refuse.get() {
            return Err(String::from("no cell"));
        }
        self.started.borrow_mut().push((name.to_owned(), missed));
        let controls = Rc::new(Controls::default());
        self.controls.borrow_mut().push(Rc::clone(&controls));
        Ok(Fake(controls))
    }

    fn start_last(&self, name: &str, missed: bool) -> Result<Fake, String> {
        self.last_tries.borrow_mut().push(self.count());
        self.start(name, missed)
    }
}

const fn hourly(name: &'static str) -> Loop {
    Loop {
        name,
        cadence: Cadence::Every { secs: HOUR },
        needs_activity: false,
    }
}

const fn open() -> Gate {
    Gate {
        paused: false,
        chat_active: false,
        memory_low: false,
        model: ModelHold::Off,
    }
}

struct Rig {
    store: Rc<Mem>,
    starts: Starts,
    clock: Clock<Fake>,
}

impl Rig {
    fn new(loops: Vec<Loop>) -> Self {
        let store = Rc::new(Mem::default());
        let starts = Starts::new(&store);
        Self {
            store,
            starts,
            clock: Clock::new(loops),
        }
    }

    fn tick(&mut self, second: i64, gate: Gate) -> Report {
        self.clock
            .tick(at(second), gate, &*self.store, &self.starts)
            .unwrap()
    }

    fn state(&self) -> State {
        self.store.state.borrow().clone()
    }

    fn kept(&self, name: &str) -> LoopState {
        self.state().loops.get(name).cloned().unwrap()
    }

    fn finish(&self, outcome: Outcome) {
        self.starts.last().outcome.set(Some(outcome));
    }

    /// The run in flight ends, having left something to read.
    fn leaves_more(&self, outcome: Outcome) {
        self.starts.last().more.set(true);
        self.finish(outcome);
    }
}

/// The design's test: the machine sleeps through ten periods, and wakes to
/// one run, flagged as missed, with the gap recorded; its next is an hour
/// from the wake, not ten piled up.
#[test]
fn a_suspend_shows_up_as_one_catch_up_run() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    assert_eq!(rig.tick(T0, open()), Report::default());
    assert_eq!(rig.kept("memory").due, Some(T0 + HOUR));
    assert_eq!(rig.tick(T0 + 60, open()).started, None);
    // Asleep from T0 + 60 for ten hours.
    let wake = T0 + 10 * HOUR + 120;
    assert_eq!(rig.clock.running(), None);
    let report = rig.tick(wake, open());
    assert_eq!(report.started, Some((String::from("memory"), true)));
    assert_eq!(rig.clock.running(), Some("memory"));
    let said = format!("{:?}", rig.clock);
    assert!(
        said.starts_with("Clock { loops: [")
            && said.ends_with("running: Some(\"memory\"), short: Short(None), calls: false }"),
        "{said}"
    );
    assert_eq!(
        report.gap,
        Some(Gap {
            from: T0 + 60,
            to: wake
        })
    );
    assert_eq!(
        rig.state().gaps,
        vec![Gap {
            from: T0 + 60,
            to: wake
        }]
    );
    assert_eq!(rig.kept("memory").due, Some(wake + HOUR));
    rig.finish(Outcome::Done);
    let ended = rig.tick(wake + 60, open());
    assert_eq!(ended.ended, Some((String::from("memory"), Outcome::Done)));
    assert_eq!(ended.started, None, "nothing piled up behind it");
    for minute in 2..60 {
        assert_eq!(rig.tick(wake + minute * 60, open()), Report::default());
    }
    assert_eq!(rig.starts.count(), 1);
    assert_eq!(
        rig.tick(wake + HOUR, open()).started,
        Some((String::from("memory"), false))
    );
}

/// A run is missed once it's more than the grace late, and not before.
#[test]
fn a_run_is_missed_past_the_grace_and_not_before() {
    for (late, missed) in [
        (0, false),
        (MISSED_GRACE_SECS, false),
        (MISSED_GRACE_SECS + 1, true),
    ] {
        let mut rig = Rig::new(vec![hourly("memory")]);
        let _ = rig.tick(T0, open());
        let report = rig.tick(T0 + HOUR + late, open());
        assert_eq!(
            report.started,
            Some((String::from("memory"), missed)),
            "{late}"
        );
    }
}

/// The claim is written before the run starts: the launcher sees the loop
/// running and its due time moved on. A store that's down starts nothing.
#[test]
fn the_claim_is_written_before_the_run_starts() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 + HOUR, open());
    assert_eq!(*rig.starts.claimed_first.borrow(), vec![true]);

    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    rig.store.broken.set(true);
    assert!(
        rig.clock
            .tick(at(T0 + HOUR), open(), &*rig.store, &rig.starts)
            .is_err()
    );
    assert_eq!(rig.starts.count(), 0);
    assert_eq!(rig.clock.running(), None);
}

/// Nothing starts while a chat run is active; once it ends, the loop due
/// starts.
#[test]
fn nothing_starts_while_a_chat_run_is_active() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let chatting = Gate {
        chat_active: true,
        ..Gate::default()
    };
    for minute in 0..5 {
        let report = rig.tick(T0 + HOUR + minute * 60, chatting);
        assert_eq!(report.held, Some(Held::ChatActive));
        assert_eq!(report.started, None);
    }
    assert_eq!(
        rig.tick(T0 + HOUR + 300, open()).started,
        Some((String::from("memory"), true))
    );
}

/// Short of memory, the loop due waits, for an hour at most, and one that's
/// running goes on (#1335).
#[test]
fn a_loop_due_waits_for_memory_and_one_running_goes_on() {
    let low = Gate {
        memory_low: true,
        ..Gate::default()
    };
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let due = T0 + HOUR;
    for at in 0..60 {
        let report = rig.tick(due + at * 60, low);
        assert_eq!((report.held, report.started), (Some(Held::MemoryLow), None));
    }
    let late = rig.tick(due + HOUR, low);
    assert_eq!(late.started, Some((String::from("memory"), true)));
    assert_eq!(late.held, None, "after an hour");
    let running = rig.tick(due + HOUR + 60, low);
    assert_eq!((running.held, running.stopping), (Some(Held::Busy), None));
    rig.finish(Outcome::Done);
    // Free for a look, it waits anew, until memory is free.
    let _ = rig.tick(due + HOUR + 120, open());
    assert_eq!(rig.tick(due + 2 * HOUR, low).held, Some(Held::MemoryLow));
    assert!(rig.tick(due + 2 * HOUR + 60, open()).started.is_some());
}

/// A loop the owner asked for starts however little memory is free, once:
/// its next run waits as any other.
#[test]
fn a_loop_the_owner_asked_for_does_not_wait_for_memory() {
    let low = Gate {
        memory_low: true,
        ..Gate::default()
    };
    let mut rig = Rig::new(vec![hourly("feed"), hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.store.update(&mut |state| {
        for each in state.loops.values_mut() {
            each.due = Some(T0);
        }
        if let Some(kept) = state.loops.get_mut("memory") {
            kept.asked = true;
        }
    });
    let report = rig.tick(T0 + 60, low);
    assert_eq!(report.started, Some((String::from("memory"), false)));
    assert!(!rig.kept("memory").asked, "started");
    // Stopped for a chat, it's still what they asked for.
    rig.finish(Outcome::Stopped);
    let again = rig.tick(T0 + 120, low);
    assert_eq!(again.started, Some((String::from("memory"), false)));
    rig.finish(Outcome::Done);
    assert_eq!(rig.tick(T0 + 180, low).held, Some(Held::MemoryLow));
}

/// Turned off before it started, a loop the owner asked for isn't asked for
/// any more: turned back on, it waits as any other.
#[test]
fn a_loop_turned_off_is_no_longer_asked_for() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.store.update(&mut |state| {
        state.off = true;
        if let Some(kept) = state.loops.get_mut("memory") {
            kept.due = Some(T0);
            kept.asked = true;
        }
    });
    let _ = rig.tick(T0 + 60, open());
    assert!(!rig.kept("memory").asked);
}

/// A chat run starting tells the run in flight to stop, once. Stopped, it
/// runs again as soon as the chat is idle, not a period later.
#[test]
fn a_chat_run_stops_the_run_in_flight_once_and_it_runs_again_after() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 + HOUR, open());
    let chatting = Gate {
        chat_active: true,
        ..Gate::default()
    };
    let report = rig.tick(T0 + HOUR + 60, chatting);
    assert_eq!(report.stopping, Some(String::from("memory")));
    assert_eq!(report.held, Some(Held::ChatActive));
    let again = rig.tick(T0 + HOUR + 120, chatting);
    assert_eq!(again.stopping, None, "told once");
    assert_eq!(rig.starts.last().stops.get(), 1);
    rig.finish(Outcome::Stopped);
    let ended = rig.tick(T0 + HOUR + 180, chatting);
    assert_eq!(
        ended.ended,
        Some((String::from("memory"), Outcome::Stopped))
    );
    assert_eq!(ended.started, None, "not while the chat runs");
    assert_eq!(
        rig.tick(T0 + HOUR + 240, open()).started,
        Some((String::from("memory"), false))
    );
}

/// The pause tells the run in flight to stop and starts nothing; on
/// resume, a loop that came due many times over runs once.
#[test]
fn the_pause_holds_every_loop_and_each_catches_up_once() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 + HOUR, open());
    let paused = Gate {
        paused: true,
        ..Gate::default()
    };
    let report = rig.tick(T0 + HOUR + 60, paused);
    assert_eq!(report.stopping, Some(String::from("memory")));
    assert_eq!(report.held, Some(Held::Paused));
    rig.finish(Outcome::Stopped);
    let _ = rig.tick(T0 + HOUR + 120, paused);
    for minute in 3..(5 * 60) {
        let report = rig.tick(T0 + HOUR + minute * 60, paused);
        assert_eq!(report.started, None);
        assert_eq!(report.held, Some(Held::Paused));
    }
    let resumed = rig.tick(T0 + 6 * HOUR, open());
    assert_eq!(resumed.started, Some((String::from("memory"), true)));
    rig.finish(Outcome::Done);
    for minute in 1..59 {
        assert_eq!(rig.tick(T0 + 6 * HOUR + minute * 60, open()).started, None);
    }
    assert_eq!(rig.starts.count(), 2);
}

/// A run the pause stopped had read nothing to the end, so what's new is
/// still new: it runs again once resumed, with no more activity (#1457). One
/// that finished waits for some.
#[test]
fn a_run_the_pause_stopped_runs_again_with_nothing_newer() {
    let mut rig = Rig::new(vec![Loop {
        name: "memory",
        cadence: Cadence::AfterActivity { quiet_secs: HOUR },
        needs_activity: true,
    }]);
    rig.clock.activity(at(T0), &*rig.store).unwrap();
    assert!(rig.tick(T0 + HOUR, open()).started.is_some());
    let paused = Gate {
        paused: true,
        ..Gate::default()
    };
    let stopping = rig.tick(T0 + HOUR + 60, paused).stopping;
    assert_eq!(stopping, Some(String::from("memory")));
    rig.finish(Outcome::Stopped);
    let _ = rig.tick(T0 + HOUR + 120, paused);
    let resumed = rig.tick(T0 + 2 * HOUR, open());
    assert!(resumed.started.is_some(), "{resumed:?}");
    rig.finish(Outcome::Done);
    for hour in 3..6 {
        assert_eq!(rig.tick(T0 + hour * HOUR, open()).started, None);
    }
}

/// A loop turned off doesn't run and its cadence moves on: turned back
/// on, it waits for its next due time.
#[test]
fn a_loop_turned_off_moves_on_and_doesnt_start_when_turned_on() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    rig.store
        .state
        .borrow_mut()
        .off_loops
        .insert(String::from("memory"));
    let report = rig.tick(T0 + HOUR, open());
    assert_eq!(report.started, None);
    assert_eq!(report.held, None);
    assert_eq!(rig.kept("memory").due, Some(T0 + 2 * HOUR));
    rig.store.state.borrow_mut().off_loops.clear();
    let on = rig.tick(T0 + HOUR + 120, open());
    assert_eq!(on.started, None, "not there and then");
    assert_eq!(
        rig.tick(T0 + 2 * HOUR, open()).started,
        Some((String::from("memory"), false))
    );
}

/// Background runs turned off as a whole stop the run in flight and start
/// nothing.
#[test]
fn background_off_stops_the_run_in_flight_and_starts_nothing() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 + HOUR, open());
    rig.store.state.borrow_mut().off = true;
    let report = rig.tick(T0 + HOUR + 60, open());
    assert_eq!(report.stopping, Some(String::from("memory")));
    assert_eq!(report.held, Some(Held::Off));
    rig.finish(Outcome::Stopped);
    let _ = rig.tick(T0 + HOUR + 120, open());
    for hour in 2..10 {
        assert_eq!(rig.tick(T0 + hour * HOUR, open()).started, None);
    }
    assert_eq!(rig.starts.count(), 1);
}

/// Two loops due: one at a time, the most overdue first, the other once
/// the first has ended.
#[test]
fn one_loop_at_a_time_the_most_overdue_first() {
    let mut rig = Rig::new(vec![
        hourly("memory"),
        Loop {
            name: "ideas",
            cadence: Cadence::Every { secs: HOUR / 2 },
            needs_activity: false,
        },
    ]);
    let _ = rig.tick(T0, open());
    let first = rig.tick(T0 + 2 * HOUR, open());
    assert_eq!(first.started, Some((String::from("ideas"), true)));
    let busy = rig.tick(T0 + 2 * HOUR + 60, open());
    assert_eq!(busy.held, Some(Held::Busy));
    assert_eq!(busy.started, None);
    rig.finish(Outcome::Done);
    let ended = rig.tick(T0 + 2 * HOUR + 120, open());
    assert_eq!(ended.ended, Some((String::from("ideas"), Outcome::Done)));
    assert_eq!(ended.started, Some((String::from("memory"), true)));
}

/// A loop that needs activity, due with none since it last started, is
/// moved on without a run; with some, it runs.
#[test]
fn a_loop_with_nothing_new_moves_on_without_a_run() {
    let mut rig = Rig::new(vec![Loop {
        name: "memory",
        cadence: Cadence::Every { secs: HOUR },
        needs_activity: true,
    }]);
    let _ = rig.tick(T0, open());
    let quiet = rig.tick(T0 + HOUR, open());
    assert_eq!(quiet.nothing_new, vec![String::from("memory")]);
    assert_eq!(quiet.started, None);
    let kept = &rig.kept("memory");
    assert_eq!(kept.outcome, Some(Outcome::NothingNew));
    assert_eq!(kept.due, Some(T0 + 2 * HOUR));
    // In the very second the run starts.
    rig.clock.activity(at(T0 + 2 * HOUR), &*rig.store).unwrap();
    let report = rig.tick(T0 + 2 * HOUR, open());
    assert_eq!(report.started, Some((String::from("memory"), false)));
    rig.finish(Outcome::Done);
    let _ = rig.tick(T0 + 2 * HOUR + 60, open());
    assert_eq!(
        rig.tick(T0 + 3 * HOUR, open()).nothing_new,
        vec![String::from("memory")],
        "the activity it ran on isn't new again"
    );
}

/// A loop that waits for activity runs once things have been quiet long
/// enough; each new activity pushes it back, and it runs once.
#[test]
fn a_loop_after_activity_waits_for_quiet_and_runs_once() {
    let quiet_secs = 600;
    let mut rig = Rig::new(vec![Loop {
        name: "goals",
        cadence: Cadence::AfterActivity { quiet_secs },
        needs_activity: false,
    }]);
    let _ = rig.tick(T0, open());
    assert_eq!(rig.kept("goals").due, None);
    assert_eq!(rig.tick(T0 + 10 * HOUR, open()).started, None);
    rig.clock.activity(at(T0), &*rig.store).unwrap();
    rig.clock.activity(at(T0 + 300), &*rig.store).unwrap();
    assert_eq!(
        rig.tick(T0 + quiet_secs, open()).started,
        None,
        "pushed back"
    );
    let report = rig.tick(T0 + 300 + quiet_secs, open());
    assert_eq!(report.started, Some((String::from("goals"), false)));
    rig.finish(Outcome::Done);
    for minute in 1..100 {
        assert_eq!(
            rig.tick(T0 + 300 + quiet_secs + minute * 60, open())
                .started,
            None
        );
    }
    assert_eq!(rig.kept("goals").due, None);
}

/// A loop an earlier broker left running is of unknown outcome: noted as
/// interrupted, and not run again before it's due.
#[test]
fn a_run_an_earlier_broker_left_is_noted_and_not_rerun_early() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 + HOUR, open());
    // The broker stops; a new one starts with the same store.
    let mut fresh = Clock::new(vec![hourly("memory")]);
    let report = fresh
        .tick(at(T0 + HOUR + 60), open(), &*rig.store, &rig.starts)
        .unwrap();
    assert_eq!(report.interrupted, Some(String::from("memory")));
    assert_eq!(report.interrupted_from, Some(T0 + HOUR));
    assert_eq!(report.started, None);
    let kept = &rig.kept("memory");
    assert_eq!(kept.outcome, Some(Outcome::Interrupted));
    assert_eq!(rig.state().running, None);
    assert_eq!(rig.starts.count(), 1);
}

/// The memory loop, as the broker registers it.
const fn after_chats() -> Loop {
    Loop {
        name: "memory",
        cadence: Cadence::AfterActivity { quiet_secs: HOUR },
        needs_activity: true,
    }
}

/// A rig whose memory loop started, an hour after a chat at [`T0`].
fn started_after_a_chat() -> Rig {
    let mut rig = Rig::new(vec![after_chats()]);
    let _ = rig.tick(T0, open());
    rig.clock.activity(at(T0), &*rig.store).unwrap();
    assert!(rig.tick(T0 + HOUR, open()).started.is_some());
    rig
}

/// The memory loop, started on time.
fn memory_starts() -> (String, bool) {
    (String::from("memory"), false)
}

/// A run that can't say it left something left nothing.
#[test]
fn a_run_that_says_nothing_more_left_nothing() {
    struct Quiet;
    impl Run for Quiet {
        fn poll(&mut self) -> Option<Outcome> {
            Some(Outcome::Done)
        }
        fn stop(&mut self) {}
    }
    assert!(!Quiet.more());
}

/// A run that left something to read is followed by another at once, though
/// nothing new was said (#1458). One that left nothing isn't, whichever way
/// either ended.
#[test]
fn what_a_run_left_is_read_by_one_right_after_it() {
    for outcome in [Outcome::Done, Outcome::NothingNew, Outcome::Failed] {
        let mut rig = started_after_a_chat();
        rig.leaves_more(outcome);
        let next = rig.tick(T0 + HOUR + 60, open());
        assert_eq!(next.ended, Some((String::from("memory"), outcome)));
        assert_eq!(next.started, Some(memory_starts()), "in the same tick");
        assert!(rig.kept("memory").more);
        rig.finish(outcome);
        let after = rig.tick(T0 + HOUR + 120, open());
        assert_eq!((after.started, after.nothing_new), (None, Vec::new()));
        let kept = rig.kept("memory");
        assert_eq!((kept.due, kept.more, kept.followed), (None, false, 1));
        assert_eq!(kept.outcome, Some(outcome));
        assert_eq!(rig.starts.count(), 2);
    }
}

/// A chat run that ends while the loop's run is finishing puts the next one an
/// hour off, though this one left something to read: it's read then.
#[test]
fn what_a_run_left_waits_for_quiet_after_a_chat_that_ended_meanwhile() {
    let mut rig = started_after_a_chat();
    let chat = T0 + HOUR + 30;
    rig.clock.activity(at(chat), &*rig.store).unwrap();
    rig.leaves_more(Outcome::Done);
    let ended = rig.tick(chat + 30, open());
    assert_eq!(ended.ended, Some((String::from("memory"), Outcome::Done)));
    assert_eq!(ended.started, None, "not quiet yet");
    let kept = rig.kept("memory");
    assert_eq!((kept.due, kept.more), (Some(chat + HOUR), true));
    assert_eq!(rig.tick(chat + HOUR - 1, open()).started, None);
    assert_eq!(rig.tick(chat + HOUR, open()).started, Some(memory_starts()));
    assert_eq!(rig.kept("memory").followed, 0);
}

/// Runs follow each other only so often without new activity: what's left
/// then waits for it, and it's followed anew.
#[test]
fn runs_follow_each_other_only_so_often() {
    let mut rig = started_after_a_chat();
    let mut now = T0 + HOUR;
    for _ in 0..MAX_FOLLOWED {
        rig.leaves_more(Outcome::Done);
        now += 60;
        assert_eq!(rig.tick(now, open()).started, Some(memory_starts()));
    }
    rig.leaves_more(Outcome::Done);
    now += 60;
    assert_eq!(rig.tick(now, open()).started, None);
    let kept = rig.kept("memory");
    assert_eq!(
        (kept.due, kept.more, kept.followed),
        (None, false, MAX_FOLLOWED)
    );
    rig.clock.activity(at(now), &*rig.store).unwrap();
    now += HOUR;
    assert_eq!(rig.tick(now, open()).started, Some(memory_starts()));
    assert_eq!(rig.kept("memory").followed, 0);
    rig.leaves_more(Outcome::Done);
    assert_eq!(rig.tick(now + 60, open()).started, Some(memory_starts()));
}

/// The owner pauses, or writes, while a run that follows another is in
/// flight: it's stopped, and runs again after, with nothing new said or with
/// something.
#[test]
fn a_run_that_follows_another_runs_again_once_stopped() {
    let paused = Gate {
        paused: true,
        ..open()
    };
    let chatting = Gate {
        chat_active: true,
        ..open()
    };
    for (gate, writes) in [(paused, false), (chatting, true)] {
        let mut rig = started_after_a_chat();
        rig.leaves_more(Outcome::Done);
        let mut now = T0 + HOUR + 60;
        assert_eq!(rig.tick(now, open()).started, Some(memory_starts()));
        now += 60;
        assert!(rig.tick(now, gate).stopping.is_some());
        rig.finish(Outcome::Stopped);
        now += 60;
        assert_eq!(rig.tick(now, gate).started, None);
        assert!(rig.kept("memory").more, "still to read");
        if writes {
            rig.clock.activity(at(now), &*rig.store).unwrap();
            now += 60;
            assert_eq!(rig.tick(now, open()).started, None, "not quiet yet");
            now += HOUR;
        }
        now += 60;
        assert!(rig.tick(now, open()).started.is_some());
        assert_eq!(rig.starts.count(), 3);
        // Run again, it counts once; with something new said, not at all.
        assert_eq!(rig.kept("memory").followed, u32::from(!writes));
    }
}

/// WO-081: a run may end as stopped when nobody stopped it, as when the owner
/// deleted what it was given, or as refused for the key (#1444). It's as if it
/// hadn't started: what it follows still left something, it isn't counted
/// among the runs that followed, and the next is due at once. Only the first
/// is still one that the owner asked for.
#[test]
fn a_run_that_stops_by_itself_is_as_if_it_hadnt_started() {
    let chatting = Gate {
        chat_active: true,
        ..open()
    };
    for (outcome, asked) in [(Outcome::Stopped, true), (Outcome::KeyRefused, false)] {
        let mut rig = started_after_a_chat();
        let first = rig.kept("memory").started;
        let _ = rig.store.update(&mut |state| {
            if let Some(kept) = state.loops.get_mut("memory") {
                kept.asked = true;
            }
        });
        rig.leaves_more(Outcome::Done);
        let mut now = T0 + HOUR + 60;
        for _ in 0..3 {
            assert_eq!(rig.tick(now, open()).started, Some(memory_starts()));
            assert_eq!(rig.kept("memory").followed, 1);
            // It says that it left nothing, which isn't so.
            rig.finish(outcome);
            now += 60;
            let ended = rig.tick(now, chatting).ended;
            assert_eq!(ended, Some((String::from("memory"), outcome)));
            let kept = rig.kept("memory");
            assert!(kept.more, "{outcome:?}");
            assert_eq!((kept.followed, kept.asked), (0, asked), "{outcome:?}");
            assert_eq!((kept.started, kept.due), (first, Some(now)));
            now += 60;
        }
    }
}

/// A restart between the two runs: the one that follows still does. A
/// restart during it: what it had to read waits for the next chat, as a run
/// an earlier broker left always has, and isn't forgotten.
#[test]
fn a_restart_keeps_what_a_run_left() {
    let mut rig = started_after_a_chat();
    let paused = Gate {
        paused: true,
        ..open()
    };
    rig.leaves_more(Outcome::Done);
    assert_eq!(rig.tick(T0 + HOUR + 60, paused).started, None);
    let restarted = |rig: &mut Rig| rig.clock = Clock::new(vec![after_chats()]);
    restarted(&mut rig);
    let mut now = T0 + HOUR + 120;
    let report = rig.tick(now, open());
    assert_eq!(
        (report.interrupted, report.started),
        (None, Some(memory_starts()))
    );
    restarted(&mut rig);
    now += 60;
    let report = rig.tick(now, open());
    assert_eq!(report.interrupted, Some(String::from("memory")));
    assert_eq!(report.started, None);
    assert!(rig.kept("memory").more);
    rig.clock.activity(at(now), &*rig.store).unwrap();
    assert_eq!(rig.tick(now + HOUR, open()).started, Some(memory_starts()));
}

/// The owner asked for the run: the one that follows is theirs too, and
/// doesn't wait for memory either.
#[test]
fn a_run_that_follows_one_the_owner_asked_for_doesnt_wait_for_memory() {
    for asked in [true, false] {
        let mut rig = Rig::new(vec![after_chats()]);
        let _ = rig.tick(T0, open());
        rig.clock.activity(at(T0), &*rig.store).unwrap();
        let _ = rig.store.update(&mut |state| {
            state.loops.entry(String::from("memory")).or_default().asked = asked;
        });
        assert!(rig.tick(T0 + HOUR, open()).started.is_some());
        rig.leaves_more(Outcome::Done);
        let short = Gate {
            memory_low: true,
            ..open()
        };
        let next = rig.tick(T0 + HOUR + 60, short);
        assert_eq!(next.started.is_some(), asked);
    }
}

/// A run that can't start is recorded as failed, and nothing is left
/// claimed.
#[test]
fn a_run_that_cant_start_is_failed_and_unclaimed() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    rig.starts.refuse.set(true);
    let report = rig.tick(T0 + HOUR, open());
    assert_eq!(
        report.ended,
        Some((String::from("memory"), Outcome::Failed))
    );
    assert_eq!(report.started, None);
    assert_eq!(rig.clock.running(), None);
    let state = rig.state();
    assert_eq!(state.running, None);
    assert_eq!(
        state.loops.get("memory").unwrap().outcome,
        Some(Outcome::Failed)
    );
    assert_eq!(state.loops.get("memory").unwrap().due, Some(T0 + 2 * HOUR));
}

/// A nightly loop is due at its local time in the machine's zone.
#[test]
fn a_nightly_loop_is_due_at_its_local_time() {
    let zone = jiff::tz::db().get("America/New_York").unwrap();
    let mut rig = Rig::new(vec![Loop {
        name: "alignment",
        cadence: Cadence::At {
            cron: CronExpr::parse("0 3 * * *").unwrap(),
            zone,
        },
        needs_activity: false,
    }]);
    // 06:31 in New York on 26 November: next 03:00 is the 27th, 08:00Z.
    let _ = rig.tick(T0, open());
    let due = rig.kept("alignment").due.unwrap();
    assert_eq!(at(due).to_string(), "2026-11-27T08:00:00Z");
}

/// Gaps shorter than the bound aren't gaps, and only the newest are kept.
#[test]
fn only_real_gaps_are_kept_and_only_the_newest() {
    let mut rig = Rig::new(Vec::new());
    let _ = rig.tick(T0, open());
    assert_eq!(rig.tick(T0 + GAP_SECS, open()).gap, None);
    let mut now = T0 + GAP_SECS;
    for _ in 0..(MAX_GAPS + 3) {
        now += GAP_SECS + 1;
        assert!(rig.tick(now, open()).gap.is_some());
    }
    let gaps = rig.state().gaps;
    assert_eq!(gaps.len(), MAX_GAPS);
    assert_eq!(gaps.last().unwrap().to, now);
}

/// While the model can't be called a loop due waits, all but one the owner
/// asked for; time for a try, it starts (#1444).
#[test]
fn a_loop_due_waits_for_the_model() {
    let gate = |model| Gate {
        model,
        ..Gate::default()
    };
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let due = T0 + HOUR;
    for at in 0..90 {
        let report = rig.tick(due + at * 60, gate(ModelHold::On));
        assert_eq!((report.held, report.started), (Some(Held::Model), None));
    }
    assert_eq!(rig.kept("memory").due, Some(due), "still due");
    let tried = rig.tick(due + 90 * 60, gate(ModelHold::OneTry));
    assert_eq!(tried.started, Some((String::from("memory"), true)));
    rig.finish(Outcome::Done);
    let _ = rig.tick(due + 91 * 60, gate(ModelHold::On));
    let _ = rig.store.update(&mut |state| {
        if let Some(kept) = state.loops.get_mut("memory") {
            kept.due = Some(T0);
            kept.asked = true;
        }
    });
    let asked = rig.tick(due + 92 * 60, gate(ModelHold::On));
    assert!(asked.started.is_some(), "the owner asked for it");
}

/// A loop's run whose key was refused is due again at once, and what it
/// would have read is still new: it runs once the hold is over.
#[test]
fn a_run_whose_key_was_refused_runs_again_after() {
    a_run_turned_away_runs_again_after(Outcome::KeyRefused);
}

/// The same for one whose model's calls were used up (#1444).
#[test]
fn a_run_whose_calls_were_used_up_runs_again_after() {
    a_run_turned_away_runs_again_after(Outcome::CallsUsedUp { until: T0 });
}

/// A loop's run whose model's calls were used up, until long ago.
const USED_UP: Outcome = Outcome::CallsUsedUp { until: T0 };

impl Rig {
    /// Starts the loop that's due in the minute `at`, and ends its run as
    /// `outcome` in the next, while the model is held: how it ended.
    fn runs(&mut self, at: i64, outcome: Outcome) -> Option<Outcome> {
        let begun = self.tick(T0 + at * 60, open());
        assert!(begun.started.is_some(), "{at}: {begun:?}");
        self.finish(outcome);
        let held = Gate {
            model: ModelHold::On,
            ..Gate::default()
        };
        let report = self.tick(T0 + (at + 1) * 60, held);
        report.ended.map(|(_, outcome)| outcome)
    }

    /// Which of the runs, counted from none, were started as a last try.
    fn last_tries(&self) -> Vec<usize> {
        self.starts.last_tries.borrow().clone()
    }
}

/// A loop's run is put back three times in a row at most as its model's calls
/// are used up, an hour on: the next is told that it's the last, and as it's
/// turned away the loop moves on, and its next is a last try too (#1444). One
/// that did its work, or whose key was refused, begins the count anew, and one
/// that was stopped doesn't.
#[test]
fn a_run_used_up_three_times_in_a_row_has_one_last_try() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let mut minute = 61;
    for (outcome, last_tries) in [
        (USED_UP, 0),
        (USED_UP, 0),
        (Outcome::Done, 0),
        (USED_UP, 0),
        (USED_UP, 0),
        (Outcome::KeyRefused, 0),
        (USED_UP, 0),
        (USED_UP, 0),
        (Outcome::Stopped, 0),
        (USED_UP, 0),
    ] {
        assert_eq!(rig.runs(minute, outcome), Some(outcome));
        minute += if outcome == USED_UP { 2 } else { 62 };
        assert_eq!(rig.last_tries().len(), last_tries, "{outcome:?}");
    }
    assert_eq!(rig.runs(minute, USED_UP), Some(Outcome::Failed));
    assert_eq!(rig.last_tries(), [10], "the eleventh");
    let next = rig.tick(T0 + (minute + 2) * 60, open());
    assert_eq!(next.started, None, "a period later");
    assert_eq!(rig.runs(minute + 62, USED_UP), Some(Outcome::Failed));
    assert_eq!(rig.last_tries(), [10, 11]);
}

/// Each run of a loop whose last try was turned away is a last try, until one
/// did its work or got an answer and came to nothing: not one that failed
/// without, or whose key was refused (#1444). A restart begins anew, though
/// it was put back often enough before.
#[test]
fn a_loop_turned_away_on_its_last_try_has_last_tries_until_an_answer() {
    for (ends, answered) in [(Outcome::Done, false), (Outcome::Failed, true)] {
        let mut rig = Rig::new(vec![hourly("memory")]);
        rig.clock.runs_call("one");
        let _ = rig.tick(T0, open());
        for minute in [61, 63, 122] {
            assert_eq!(rig.runs(minute, USED_UP), Some(USED_UP));
        }
        for (minute, ends) in [
            (124, USED_UP),
            (185, Outcome::Failed),
            (246, Outcome::KeyRefused),
            (248, Outcome::Stopped),
            (310, USED_UP),
        ] {
            rig.clock.runs_call("one");
            let ended = rig.runs(minute, ends);
            let ended = ended.is_some_and(|ended| ended == Outcome::Failed || ended == ends);
            assert!(ended, "{minute}");
        }
        assert_eq!(rig.last_tries(), [3, 4, 5, 6, 7]);
        let begun = rig.tick(T0 + 371 * 60, open());
        assert!(begun.started.is_some());
        assert_eq!(rig.last_tries(), [3, 4, 5, 6, 7, 8]);
        rig.starts.last().answered.set(answered);
        rig.finish(ends);
        let _ = rig.tick(T0 + 372 * 60, open());
        for minute in [433, 435, 494] {
            assert_eq!(rig.runs(minute, USED_UP), Some(USED_UP), "{ends:?}");
        }
        assert_eq!(rig.last_tries(), [3, 4, 5, 6, 7, 8]);
        rig.clock = Clock::new(vec![hourly("memory")]);
        assert_eq!(rig.runs(496, USED_UP), Some(USED_UP), "after a restart");
        assert_eq!(rig.last_tries(), [3, 4, 5, 6, 7, 8]);
    }
}

/// A run that doesn't say whether its model answered it.
struct Unsaid(Fake);

impl Run for Unsaid {
    fn poll(&mut self) -> Option<Outcome> {
        self.0.poll()
    }

    fn stop(&mut self) {
        self.0.stop();
    }
}

struct StartsUnsaid<'a>(&'a Starts);

impl Launcher for StartsUnsaid<'_> {
    type Run = Unsaid;

    fn start(&self, name: &str, missed: bool) -> Result<Unsaid, String> {
        self.0.start(name, missed).map(Unsaid)
    }

    fn start_last(&self, name: &str, missed: bool) -> Result<Unsaid, String> {
        self.0.start_last(name, missed).map(Unsaid)
    }
}

/// One that failed and doesn't say isn't taken for one that was answered: the
/// next is a last try still (#1444).
#[test]
fn a_run_that_does_not_say_leaves_a_loop_its_last_tries() {
    let store = Rc::new(Mem::default());
    let starts = Starts::new(&store);
    let mut clock = Clock::new(vec![hourly("memory")]);
    let mut tick = |minute: i64| {
        let now = at(T0 + minute * 60);
        let report = clock.tick(now, open(), &*store, &StartsUnsaid(&starts));
        report.unwrap().started.is_some()
    };
    assert!(!tick(0));
    for (minute, outcome) in [
        (61, USED_UP),
        (62, USED_UP),
        (63, USED_UP),
        (123, USED_UP),
        (183, Outcome::Failed),
        (243, USED_UP),
    ] {
        assert!(tick(minute), "{minute}");
        starts.last().outcome.set(Some(outcome));
    }
    assert_eq!(*starts.last_tries.borrow(), [3, 4, 5]);
}

/// Nor once runs call another model, server or key (#1444).
#[test]
fn another_model_ends_a_loops_last_tries() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    rig.clock.runs_call("one");
    let _ = rig.tick(T0, open());
    for minute in [61, 63, 122, 124] {
        let _ = rig.runs(minute, USED_UP);
    }
    assert_eq!(rig.last_tries(), [3]);
    rig.clock.runs_call("other");
    assert_eq!(rig.runs(186, USED_UP), Some(USED_UP));
    assert_eq!(rig.last_tries(), [3]);
}

/// Put back again before the time its provider gave, as a chat message was
/// answered meanwhile, it isn't counted once more (#1444).
#[test]
fn a_run_used_up_again_before_its_time_is_not_counted() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let away = Outcome::CallsUsedUp {
        until: T0 + 9 * HOUR,
    };
    for minute in [61, 90, 122, 180, 540] {
        assert_eq!(rig.runs(minute, away), Some(away), "{minute}");
    }
    assert_eq!(rig.runs(560, USED_UP), Some(USED_UP), "the third counted");
    assert_eq!(rig.last_tries(), Vec::<usize>::new());
    assert_eq!(rig.runs(562, USED_UP), Some(Outcome::Failed));
    assert_eq!(rig.last_tries(), [6]);
}

/// A last try that can't be started is no longer waited for: the count goes
/// with it, as with one that failed (#1444).
#[test]
fn a_last_try_that_cannot_start_ends_the_count() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    for minute in [61, 63, 122] {
        assert_eq!(rig.runs(minute, USED_UP), Some(USED_UP));
    }
    rig.starts.refuse.set(true);
    let refused = rig.tick(T0 + 124 * 60, open());
    let failed = (String::from("memory"), Outcome::Failed);
    assert_eq!((refused.started, refused.ended), (None, Some(failed)));
    assert_eq!(rig.last_tries(), [3]);
    rig.starts.refuse.set(false);
    assert_eq!(rig.runs(190, USED_UP), Some(USED_UP));
    assert_eq!(rig.last_tries(), [3], "it's counted anew");
}

/// Once runs call another model, server or key, how often a run was turned
/// away says nothing: it's counted anew, and one that was running then isn't
/// counted, nor over if it was its last try (#1444).
#[test]
fn another_model_begins_a_loops_count_anew() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    rig.clock.runs_call("one");
    let _ = rig.tick(T0, open());
    for minute in [61, 63, 122] {
        rig.clock.runs_call("one");
        assert_eq!(rig.runs(minute, USED_UP), Some(USED_UP));
    }
    let last = rig.tick(T0 + 124 * 60, open());
    assert!(last.started.is_some());
    assert_eq!(rig.last_tries(), [3]);
    rig.clock.runs_call("other");
    rig.finish(USED_UP);
    let ended = rig.tick(T0 + 125 * 60, open());
    assert_eq!(ended.ended.map(|(_, how)| how), Some(USED_UP), "put back");
    assert!(ended.started.is_some());
    rig.finish(USED_UP);
    let _ = rig.tick(T0 + 126 * 60, open());
    rig.finish(USED_UP);
    let _ = rig.tick(T0 + 127 * 60, open());
    rig.finish(Outcome::Stopped);
    let _ = rig.tick(T0 + 187 * 60, open());
    assert_eq!(rig.last_tries(), [3], "two that count");
    rig.finish(USED_UP);
    let _ = rig.tick(T0 + 188 * 60, open());
    assert_eq!(rig.last_tries(), [3, 8], "three");
    // The count alone goes, with nothing in flight.
    rig.finish(Outcome::Stopped);
    let _ = rig.tick(
        T0 + 189 * 60,
        Gate {
            paused: true,
            ..open()
        },
    );
    rig.clock.runs_call("a third");
    assert!(rig.tick(T0 + 190 * 60, open()).started.is_some());
    assert_eq!(rig.last_tries(), [3, 8]);
}

/// A loop waits for the model only when it's due and has something to do,
/// and is on (#1444).
#[test]
fn only_a_loop_with_something_to_do_waits() {
    let held = Gate {
        model: ModelHold::On,
        ..Gate::default()
    };
    let quiet = |name| Loop {
        name,
        cadence: Cadence::Every { secs: HOUR },
        needs_activity: true,
    };
    let mut rig = Rig::new(vec![quiet("memory"), hourly("other"), hourly("off")]);
    let _ = rig.tick(T0, open());
    let _ = rig.store.update(&mut |state| {
        state.off_loops.insert(String::from("off"));
    });
    assert_eq!(rig.tick(T0 + 60, held).waiting, Vec::<String>::new());
    assert_eq!(rig.tick(T0 + HOUR, held).waiting, ["other"]);
    rig.clock.activity(at(T0 + HOUR + 1), &*rig.store).unwrap();
    assert_eq!(rig.tick(T0 + HOUR + 60, held).waiting, ["memory", "other"]);
    let started = rig.tick(T0 + HOUR + 120, open());
    assert_eq!(
        (started.started.is_some(), started.waiting.len()),
        (true, 0)
    );
    // Turned off within a tick, before its due time is moved on.
    let mut state = rig.store.state.borrow().clone();
    let due = |state: &State| rig.clock.due_with_work(state, T0 + 9 * HOUR);
    assert!(due(&state).contains(&String::from("other")));
    state.off_loops.insert(String::from("other"));
    assert!(!due(&state).contains(&String::from("other")));
}

/// What was seen in the very second a loop started is what it ran on, not
/// something it waits for the model with (#1444).
#[test]
fn a_loop_does_not_wait_with_what_it_ran_on() {
    let mut rig = Rig::new(vec![Loop {
        name: "memory",
        cadence: Cadence::Every { secs: HOUR },
        needs_activity: true,
    }]);
    let _ = rig.tick(T0, open());
    rig.clock.activity(at(T0 + HOUR), &*rig.store).unwrap();
    assert!(rig.tick(T0 + HOUR, open()).started.is_some());
    rig.finish(Outcome::Done);
    let held = Gate {
        model: ModelHold::On,
        ..Gate::default()
    };
    let _ = rig.tick(T0 + HOUR + 60, held);
    assert_eq!(rig.tick(T0 + 2 * HOUR, held).waiting, Vec::<String>::new());
    let mut state = rig.state();
    let due = |state: &State| rig.clock.due_with_work(state, T0 + 9 * HOUR);
    assert_eq!(due(&state), Vec::<String>::new());
    let kept = state.loops.get_mut("memory").unwrap();
    kept.activity = Some(T0 + HOUR + 1);
    assert_eq!(due(&state), ["memory"], "a second later");
}

fn a_run_turned_away_runs_again_after(outcome: Outcome) {
    let mut rig = Rig::new(vec![Loop {
        name: "memory",
        cadence: Cadence::AfterActivity { quiet_secs: HOUR },
        needs_activity: true,
    }]);
    rig.clock.activity(at(T0), &*rig.store).unwrap();
    let ran = rig.tick(T0 + HOUR, open());
    assert!(ran.started.is_some());
    rig.finish(outcome);
    let held = Gate {
        model: ModelHold::On,
        ..Gate::default()
    };
    let ended = rig.tick(T0 + HOUR + 60, held);
    assert_eq!(ended.ended, Some((String::from("memory"), outcome)));
    assert_eq!(ended.waiting, ["memory"]);
    assert_eq!((ended.started, ended.held), (None, Some(Held::Model)));
    assert_eq!(rig.kept("memory").started, None, "as if it hadn't");
    assert_eq!(rig.kept("memory").outcome, Some(Outcome::Stopped));
    let again = rig.tick(T0 + 5 * HOUR, open());
    assert_eq!(again.started, Some((String::from("memory"), true)));
}
