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
}

/// Starts fake runs, and keeps what the store said as each started.
struct Starts {
    store: Rc<Mem>,
    started: RefCell<Vec<(String, bool)>>,
    claimed_first: RefCell<Vec<bool>>,
    controls: RefCell<Vec<Rc<Controls>>>,
    refuse: Cell<bool>,
}

impl Starts {
    fn new(store: &Rc<Mem>) -> Self {
        Self {
            store: Rc::clone(store),
            started: RefCell::new(Vec::new()),
            claimed_first: RefCell::new(Vec::new()),
            controls: RefCell::new(Vec::new()),
            refuse: Cell::new(false),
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
            && said.ends_with("running: Some(\"memory\"), short: Short(None) }"),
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
    rig.clock
        .activity(at(T0 + HOUR + 600), &*rig.store)
        .unwrap();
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

const QUIET: i64 = 3600;

/// The memory loop, as the broker has it: an hour after activity, and only
/// with some.
fn quiet_loop() -> Vec<Loop> {
    vec![Loop {
        name: "memory",
        cadence: Cadence::AfterActivity { quiet_secs: QUIET },
        needs_activity: true,
    }]
}

/// [`quiet_loop`]'s first run, started an hour after activity at [`T0`]:
/// the rig, and when.
fn after_a_chat() -> (Rig, i64) {
    let mut rig = Rig::new(quiet_loop());
    rig.clock.activity(at(T0), &*rig.store).unwrap();
    let start = T0 + QUIET;
    assert!(rig.tick(start, open()).started.is_some());
    (rig, start)
}

impl Rig {
    /// Ends the run in flight at `second`, leaving `more` or not.
    fn end(&mut self, second: i64, outcome: Outcome, more: bool) {
        self.starts.last().more.set(more);
        self.finish(outcome);
        let report = self.tick(second, open());
        assert_eq!(report.ended, Some((String::from("memory"), outcome)));
    }

    /// Ticks each minute from `from` until `to`: when a run started, each
    /// ended at once with `more` left.
    fn minutes(&mut self, from: i64, to: i64, more: bool) -> Vec<i64> {
        let mut starts = Vec::new();
        let mut now = from;
        while now < to {
            if self.tick(now, open()).started.is_some() {
                starts.push(now);
                self.starts.last().more.set(more);
                self.finish(Outcome::Done);
            }
            now += 60;
        }
        starts
    }
}

/// #798: a run that left more is carried on without new activity, a pause
/// after it ended, until one leaves none.
#[test]
fn a_run_that_left_more_is_carried_on_until_none_is_left() {
    let (mut rig, start) = after_a_chat();
    let ended = start + 60;
    rig.end(ended, Outcome::Done, true);
    let next = ended + 60 + CARRY_ON_SECS;
    assert!(rig.kept("memory").more);
    assert_eq!(rig.tick(ended + 60, open()).started, None);
    assert_eq!(rig.kept("memory").due, Some(next));
    assert_eq!(rig.tick(next - 1, open()).started, None, "a pause first");
    let report = rig.tick(next, open());
    assert!(report.started.is_some());
    let kept = rig.kept("memory");
    assert!(!kept.more, "until this one says so too");
    assert_eq!(kept.carried.left(MAX_CARRIED_A_DAY, next), 7);
    // This one leaves none: the loop waits for activity again.
    rig.end(next + 60, Outcome::Done, false);
    assert!(
        rig.minutes(next + 120, next + 3 * HOUR, false).is_empty(),
        "nothing left"
    );
    assert_eq!(rig.kept("memory").due, None);
    assert_eq!(CARRY_ON_SECS, 600);
}

/// #798: runs without new activity are so many a day, the next once a day
/// has passed since the first of them; ones activity starts aren't counted.
#[test]
fn a_backlog_is_carried_on_only_so_many_times_a_day() {
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, true);
    let day = crate::spent::DAY_SECS;
    let starts = rig.minutes(start + 120, start + day - 3 * HOUR, true);
    assert_eq!(starts.len(), MAX_CARRIED_A_DAY);
    assert_eq!(MAX_CARRIED_A_DAY, 8);
    let first = starts.first().copied().unwrap();
    let kept = rig.kept("memory");
    assert_eq!((kept.due, kept.more), (Some(first + day), true));
    assert_eq!(kept.outcome, Some(Outcome::Done), "not nothing new");
    // A chat meanwhile still has its run, an hour after it.
    let chat = start + day - 2 * HOUR;
    rig.clock.activity(at(chat), &*rig.store).unwrap();
    assert!(rig.tick(chat + QUIET, open()).started.is_some());
    assert_eq!(rig.kept("memory").carried, kept.carried, "not one of them");
    rig.end(chat + QUIET + 60, Outcome::Done, true);
    // And none past the bound till the first is a day old.
    let again = rig.minutes(chat + QUIET + 120, first + day + 60, true);
    assert_eq!(again, [first + day]);
}

/// #798: a clock set back gives no more runs without activity.
#[test]
fn a_clock_set_back_gives_no_more_runs_on_a_backlog() {
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, true);
    let starts = rig.minutes(start + 120, start + 6 * HOUR, true);
    assert_eq!(starts.len(), MAX_CARRIED_A_DAY);
    let day = crate::spent::DAY_SECS;
    let back = start - 10 * day;
    if let Some(kept) = rig.store.state.borrow_mut().loops.get_mut("memory") {
        kept.due = Some(back);
        kept.activity = Some(back - 1);
        kept.started = Some(back);
    }
    assert_eq!(rig.tick(back, open()).started, None);
    assert_eq!(rig.kept("memory").due, Some(back + day));
}

/// #798: a clock set back while a run goes on: the chat it ran for isn't new
/// again at each start after it, so what's carried on is still counted.
#[test]
fn a_clock_set_back_as_a_run_goes_on_gives_no_more_runs() {
    let (mut rig, start) = after_a_chat();
    let back = start - 10 * crate::spent::DAY_SECS;
    rig.end(back, Outcome::Done, true);
    let starts = rig.minutes(back + 60, back + 12 * HOUR, true);
    assert_eq!(starts.len(), MAX_CARRIED_A_DAY);
    // Set back between a chat and the run for it, the same.
    let mut rig = Rig::new(quiet_loop());
    rig.clock.activity(at(T0), &*rig.store).unwrap();
    let back = T0 - 10 * crate::spent::DAY_SECS;
    let _ = rig.tick(back, open());
    let start = back + crate::spent::DAY_SECS;
    assert!(rig.tick(start, open()).started.is_some());
    rig.end(start + 60, Outcome::Done, true);
    let starts = rig.minutes(start + 120, start + 12 * HOUR, true);
    assert_eq!(starts.len(), MAX_CARRIED_A_DAY);
}

/// #798: once the clock is set back, a later chat is new, though the last
/// run started at a time still to come: in the same second as the tick that
/// finds it, before that tick, or while the run goes on. What that run was
/// for isn't new again.
#[test]
fn activity_in_the_second_a_run_started_is_what_it_ran_for() {
    let mut kept = LoopState {
        started: Some(T0),
        ..LoopState::default()
    };
    kept.active_at(T0);
    assert_eq!((kept.activity, kept.started), (Some(T0), Some(T0)));
    assert_eq!(kept.due_now(true, T0), Due::NothingNew);
}

/// What a run started for, in that very second, isn't new once the clock is
/// set back.
#[test]
fn what_a_run_started_for_stays_old_as_the_clock_goes_back() {
    let mut kept = LoopState {
        started: Some(T0 + 10),
        activity: Some(T0 + 10),
        ..LoopState::default()
    };
    kept.set_back(T0);
    assert_eq!((kept.activity, kept.started), (Some(T0 - 1), Some(T0 - 1)));
    assert_eq!(kept.due_now(true, T0), Due::NothingNew);
}

/// A due that's no later than any wait stands, and so does what was carried.
#[test]
fn a_due_at_its_latest_stands() {
    let mut kept = LoopState {
        due: Some(T0 + HOUR),
        ..LoopState::default()
    };
    kept.carried.spend(T0 + 60, 1);
    let was = kept.clone();
    kept.within(T0 + HOUR, T0);
    assert_eq!(kept, was);
}

/// A run that says nothing of more has none: it isn't started again for
/// nothing.
#[test]
fn a_run_says_of_itself_that_it_left_more() {
    struct Plain;
    impl Run for Plain {
        fn poll(&mut self) -> Option<Outcome> {
            None
        }
        fn stop(&mut self) {}
    }
    assert!(!Plain.more());
}

/// The state file holds how often a loop was cut off only once it was, and
/// one written before that was kept still reads.
#[test]
fn how_often_a_loop_was_cut_off_is_kept_once_it_was() {
    let never = serde_json::to_value(LoopState::default()).unwrap();
    assert_eq!(never.get("cut_off"), None);
    let once = LoopState {
        cut_off: 1,
        ..LoopState::default()
    };
    let kept = serde_json::to_value(&once).unwrap();
    assert_eq!(kept.get("cut_off"), Some(&serde_json::json!(1)));
    assert_eq!(serde_json::from_value::<LoopState>(kept).unwrap(), once);
    assert_eq!(
        serde_json::from_value::<LoopState>(never).unwrap(),
        LoopState::default()
    );
}

#[test]
fn a_chat_after_the_clock_is_set_back_is_new() {
    let day = crate::spent::DAY_SECS;
    // Set back past the chat it ran for, or not.
    for by in [10 * day, HOUR / 2] {
        let (mut rig, start) = after_a_chat();
        let back = start - by;
        rig.end(back, Outcome::Done, false);
        assert_eq!(rig.kept("memory").started, Some(back - 1));
        assert!(rig.minutes(back + 60, back + 3 * HOUR, false).is_empty());
        let chat = back + 3 * HOUR;
        rig.clock.activity(at(chat), &*rig.store).unwrap();
        assert_eq!(rig.tick(chat + QUIET - 1, open()).started, None);
        assert!(rig.tick(chat + QUIET, open()).started.is_some());
    }
    for (chat, tick, ended) in [(0, 0, true), (0, 40, true), (0, 0, false)] {
        let (mut rig, start) = after_a_chat();
        if ended {
            rig.end(start + 60, Outcome::Done, false);
        }
        let back = start - 10 * day;
        rig.clock.activity(at(back + chat), &*rig.store).unwrap();
        if ended {
            let _ = rig.tick(back + tick, open());
        } else {
            rig.end(back + tick, Outcome::Done, false);
        }
        let starts = rig.minutes(back + 60, back + 6 * HOUR, false);
        assert_eq!(starts.len(), 1, "{chat} {tick} {ended}");
    }
    // At the start itself the clock wasn't set back.
    let (mut rig, start) = after_a_chat();
    rig.end(start, Outcome::Done, false);
    assert_eq!(rig.kept("memory").started, Some(start));
}

/// A clock set back leaves no loop waiting for a time that's now far off:
/// it's due within the longest wait it's ever given.
#[test]
fn a_due_far_ahead_comes_back_with_the_clock() {
    let day = crate::spent::DAY_SECS;
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, false);
    rig.clock.activity(at(start + 120), &*rig.store).unwrap();
    let back = start - 30 * day;
    let _ = rig.tick(back, open());
    assert_eq!(rig.kept("memory").due, Some(back + day));
    assert!(rig.tick(back + day, open()).started.is_some());
    // At the longest it's given, and a second past.
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, false);
    for (due, kept) in [
        (start + 60 + day, start + 60 + day),
        (start + 61 + day, start + 60 + day),
    ] {
        if let Some(memory) = rig.store.state.borrow_mut().loops.get_mut("memory") {
            memory.due = Some(due);
        }
        let _ = rig.tick(start + 60, open());
        assert_eq!(rig.kept("memory").due, Some(kept));
    }
    // One that waits for a day's runs to be free waits a day from there.
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, true);
    let starts = rig.minutes(start + 120, start + 12 * HOUR, true);
    assert_eq!(starts.len(), MAX_CARRIED_A_DAY);
    let _ = rig.tick(back, open());
    assert_eq!(rig.tick(back + day - 1, open()).started, None);
    assert!(rig.tick(back + day, open()).started.is_some());
    // One with its own cadence, within that.
    let mut rig = Rig::new(vec![hourly("ideas")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 - 10 * day, open());
    assert_eq!(rig.kept("ideas").due, Some(T0 - 10 * day + HOUR));
}

/// #798: a run the broker keeps stopping under is carried on twice in a
/// row, and then waits for activity: it may be what stops the broker. One
/// that ends by itself starts the count over, and one that's stopped doesn't.
#[test]
fn a_run_cut_off_too_often_waits_for_activity() {
    let cut_off = |rig: &mut Rig, now: i64| {
        rig.clock = Clock::new(quiet_loop());
        let report = rig.tick(now, open());
        assert_eq!(report.interrupted, Some(String::from("memory")));
        assert_eq!(report.started, None);
    };
    let (mut rig, mut now) = after_a_chat();
    for _ in 0..MAX_CUT_OFF {
        now += 60;
        cut_off(&mut rig, now);
        now += CARRY_ON_SECS;
        assert!(rig.tick(now, open()).started.is_some());
    }
    assert_eq!(MAX_CUT_OFF, 2);
    now += 60;
    cut_off(&mut rig, now);
    assert!(rig.minutes(now + 60, now + 6 * HOUR, false).is_empty());
    now += 6 * HOUR;
    rig.clock.activity(at(now), &*rig.store).unwrap();
    now += QUIET;
    assert!(rig.tick(now, open()).started.is_some());
    rig.end(now + 60, Outcome::Failed, false);
    assert_eq!(rig.kept("memory").cut_off, 0);

    let (mut rig, start) = after_a_chat();
    cut_off(&mut rig, start + 60);
    let next = start + 60 + CARRY_ON_SECS;
    assert!(rig.tick(next, open()).started.is_some());
    rig.end(next + 60, Outcome::Stopped, false);
    assert_eq!(rig.kept("memory").cut_off, 1);
}

/// #798: what's left waits while the owner chats or has paused, and new
/// activity pushes it back to an hour after.
#[test]
fn a_backlog_waits_for_the_owner() {
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, true);
    let _ = rig.tick(start + 120, open());
    let due = rig.kept("memory").due.unwrap();
    let paused = Gate {
        paused: true,
        ..Gate::default()
    };
    let chatting = Gate {
        chat_active: true,
        ..Gate::default()
    };
    for held in [paused, chatting] {
        assert_eq!(rig.tick(due, held).started, None);
        assert_eq!(rig.tick(due + HOUR, held).started, None);
    }
    let chat = due + HOUR;
    rig.clock.activity(at(chat), &*rig.store).unwrap();
    let starts = rig.minutes(chat, chat + QUIET + 60, false);
    assert_eq!(starts, [chat + QUIET]);
    assert!(rig.kept("memory").carried.is_empty(), "the chat's own run");
}

/// #798: a run cut short left what it was reading. Stopped by the pause,
/// it runs again as soon as that ends; left by an earlier broker, after a
/// pause. Each is one of the day's.
#[test]
fn a_run_cut_short_is_carried_on() {
    let (mut rig, start) = after_a_chat();
    let paused = Gate {
        paused: true,
        ..Gate::default()
    };
    let _ = rig.tick(start + 60, paused);
    rig.finish(Outcome::Stopped);
    let _ = rig.tick(start + 120, paused);
    assert_eq!(rig.tick(start + HOUR, paused).started, None);
    let resumed = start + HOUR + 60;
    assert!(rig.tick(resumed, open()).started.is_some());
    let left = rig.kept("memory").carried.left(MAX_CARRIED_A_DAY, resumed);
    assert_eq!(left, 7);
    // The broker stops, and a new one starts with the same store.
    let restart = resumed + 60;
    rig.clock = Clock::new(quiet_loop());
    let report = rig.tick(restart, open());
    assert_eq!(report.interrupted, Some(String::from("memory")));
    assert_eq!(report.started, None);
    let starts = rig.minutes(restart + 60, restart + 2 * HOUR, false);
    assert_eq!(starts, [restart + CARRY_ON_SECS]);
}

/// #798: a run that failed is carried on only when it says it got
/// somewhere; one that couldn't start isn't. Both wait for activity.
#[test]
fn a_run_that_got_nowhere_waits_for_activity() {
    for more in [false, true] {
        let (mut rig, start) = after_a_chat();
        rig.end(start + 60, Outcome::Failed, more);
        let later = rig.minutes(start + 120, start + 6 * HOUR, false);
        assert_eq!(later.len(), usize::from(more), "{more}");
    }
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, true);
    let _ = rig.tick(start + 120, open());
    let due = rig.kept("memory").due.unwrap();
    rig.starts.refuse.set(true);
    assert_eq!(
        rig.tick(due, open()).ended,
        Some((String::from("memory"), Outcome::Failed))
    );
    rig.starts.refuse.set(false);
    assert!(rig.minutes(due + 60, due + 6 * HOUR, false).is_empty());
}

/// #798: turned off, a backlog isn't carried on; turned back on, it is,
/// and not there and then.
#[test]
fn a_backlog_isnt_carried_on_while_the_loop_is_off() {
    let (mut rig, start) = after_a_chat();
    rig.end(start + 60, Outcome::Done, true);
    rig.store.state.borrow_mut().off = true;
    let on = start + 3 * HOUR;
    assert!(rig.minutes(start + 120, on, false).is_empty());
    rig.store.state.borrow_mut().off = false;
    assert_eq!(rig.minutes(on, on + HOUR, false), [on + CARRY_ON_SECS]);
}

/// #798: a loop that doesn't need activity keeps its own cadence, whatever
/// its run says it left.
#[test]
fn a_loop_on_its_own_cadence_isnt_carried_on() {
    let mut rig = Rig::new(vec![hourly("memory")]);
    let _ = rig.tick(T0, open());
    let _ = rig.tick(T0 + HOUR, open());
    rig.end(T0 + HOUR + 60, Outcome::Done, true);
    let starts = rig.minutes(T0 + HOUR + 120, T0 + 2 * HOUR + 60, true);
    assert_eq!(starts, [T0 + 2 * HOUR]);
    assert!(rig.kept("memory").carried.is_empty());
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
    assert_eq!(report.started, None);
    let kept = &rig.kept("memory");
    assert_eq!(kept.outcome, Some(Outcome::Interrupted));
    assert_eq!(rig.state().running, None);
    assert_eq!(rig.starts.count(), 1);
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
