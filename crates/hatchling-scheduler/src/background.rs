//! The background clock (WO-054): when Hatchling's own background loops
//! run, apart from the owner's schedules.
//!
//! Each loop has a [`Cadence`]. The clock keeps its rules the way the
//! [`Dispatcher`](crate::Dispatcher) keeps a schedule's:
//!
//! - **Claim, then start.** The store write that moves a loop's next due
//!   time, and says it's running, happens before the run starts.
//! - **Catch up, never pile up.** A loop that came due while Hatchling was
//!   down, or the machine slept, runs once when it's next up, flagged as
//!   missed, and its next due time is reckoned from then: never once per
//!   period it missed. Due times are wall-clock instants, so a suspend shows
//!   up as a late start.
//! - **One at a time, chat first.** No loop starts while any other runs,
//!   or while a chat run is active. A run in flight is told to stop when a
//!   chat run starts, or the owner pauses; it stops at its next step.
//! - **A model that can't be called holds them** (#1444), but one the owner
//!   asked for. A run its provider refused is due again, as if it hadn't
//!   started.
//! - **Off as a whole, or loop by loop.** A loop that's off doesn't run,
//!   and its cadence moves on, so turning it back on doesn't start it there
//!   and then. The pause holds every loop where it is, so each catches up
//!   once on resume.
//! - **What a run left is read right after it** (#1458). A run that says
//!   there's [`more`](Run::more) is followed by another, without new
//!   activity, at most [`MAX_FOLLOWED`] times. That's kept, so it outlasts a
//!   restart.
//!
//! The clock also notes when the broker was last up: a tick that finds the
//! last one long gone records the gap ([`Gap`]), so the owner can be told
//! Hatchling was stopped while background work came due.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use crate::CronExpr;
use crate::dispatcher::MISSED_GRACE_SECS;
use crate::model_hold::{Attempt, ModelHold, PutBack};
use crate::short_memory::Short;

/// A tick that finds the last one more than this long ago records a gap:
/// three of the broker's minute ticks.
pub const GAP_SECS: i64 = 180;

/// The most gaps kept, the newest last.
pub const MAX_GAPS: usize = 16;

/// The most runs that may follow one, each because the one before it left
/// something to read (#1458). What's left after them waits for new activity.
pub const MAX_FOLLOWED: u32 = 8;

/// When a loop is due.
#[derive(Debug, Clone)]
pub enum Cadence {
    /// Every `secs`, reckoned from its last start.
    Every {
        /// The period, in seconds.
        secs: i64,
    },
    /// At each time `cron` gives in `zone`: nightly or daily, in the
    /// machine's own local time.
    At {
        /// When.
        cron: CronExpr,
        /// The timezone it's read in.
        zone: TimeZone,
    },
    /// Once, `quiet_secs` after the latest activity: each new activity
    /// pushes it back.
    AfterActivity {
        /// How long things have been quiet before it runs.
        quiet_secs: i64,
    },
}

impl Cadence {
    /// The first due time after `now`; `None` for one that waits for
    /// activity.
    fn next_after(&self, now: Timestamp) -> Option<i64> {
        match self {
            Self::Every { secs } => Some(now.as_second().saturating_add(*secs)),
            Self::At { cron, zone } => cron.next_after(now, zone).map(Timestamp::as_second),
            Self::AfterActivity { .. } => None,
        }
    }
}

/// One background loop, as the broker registers it.
#[derive(Debug, Clone)]
pub struct Loop {
    /// Its name: what its state is kept under, and how the owner turns it
    /// off.
    pub name: &'static str,
    /// When it's due.
    pub cadence: Cadence,
    /// Whether it runs only when there's been activity since it last
    /// started. When there's been none, it's due and doesn't run: that's
    /// its evidence probe, and it spends nothing.
    pub needs_activity: bool,
}

/// How a background run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It finished, with changes or with an honest nothing to do.
    Done,
    /// It was due with nothing new since it last ran, so it didn't start.
    NothingNew,
    /// It failed, or couldn't start.
    Failed,
    /// It was stopped: a chat run started, or the owner paused.
    Stopped,
    /// An earlier broker left it running: how it ended is unknown.
    Interrupted,
    /// Its model's provider refused Hatchling's key (#1444): it runs again
    /// once that's over. Said in [`Report::ended`], and kept as
    /// [`Stopped`](Self::Stopped): a version from before this can't read a
    /// state that holds it, and would start nothing after a downgrade.
    KeyRefused,
    /// Its model's calls were used up before one was answered (#1444). As
    /// [`KeyRefused`](Self::KeyRefused) in all else, but on its last try
    /// ([`Launcher::start_last`]).
    CallsUsedUp {
        /// Until when, in Unix seconds, as the provider said.
        until: i64,
    },
}

/// What the clock keeps of one loop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopState {
    /// When it's next due (Unix seconds); `None` while it waits for
    /// activity.
    pub due: Option<i64>,
    /// When it last started.
    pub started: Option<i64>,
    /// When it last ended, or was found with nothing new.
    pub ended: Option<i64>,
    /// How it last ended.
    pub outcome: Option<Outcome>,
    /// When there was last activity it runs on.
    pub activity: Option<i64>,
    /// The owner asked for it, and it hasn't started since: it doesn't wait
    /// for memory (#1335).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// Its last run that ended by itself left something to read (#1458): it
    /// runs without new activity. Kept while a run that follows is stopped,
    /// so that one runs again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// How many of its runs have followed the last that new activity
    /// started (#1458).
    #[serde(default)]
    pub followed: u32,
}

impl LoopState {
    /// Its run, which was `asked` for or not, ended by itself at `at`, and
    /// says whether it left `more` to read: if so, and it hasn't been
    /// followed too often, it's due again at once. Not when there was new
    /// activity while it ran: that says when it's due, and it's read then.
    fn ended_with(&mut self, more: bool, asked: bool, at: i64) {
        self.more = more && self.followed < MAX_FOLLOWED;
        if self.more && self.activity <= self.started {
            self.due = Some(at);
            self.asked |= asked;
        }
    }

    /// Keeps how its run, which was `asked` for or not, ended at `at`. One
    /// that didn't finish runs again as soon as nothing holds it, not a
    /// period later. It's as if it hadn't started: its last start is the one
    /// `before` it, and what it would have read is new to the next (#1457).
    fn how_it_ended(&mut self, outcome: Outcome, asked: bool, before: Option<i64>, at: i64) {
        let turned_away = matches!(outcome, Outcome::KeyRefused | Outcome::CallsUsedUp { .. });
        self.outcome = Some(if turned_away {
            Outcome::Stopped
        } else {
            outcome
        });
        if turned_away || outcome == Outcome::Stopped {
            self.due = Some(at);
            self.started = before;
        }
        if outcome == Outcome::Stopped {
            self.asked |= asked;
        }
    }
}

/// A stretch the broker wasn't ticking: stopped, or the machine asleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// The last tick before it (Unix seconds).
    pub from: i64,
    /// The first tick after it.
    pub to: i64,
}

/// The clock's durable state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Background runs are off as a whole.
    #[serde(default)]
    pub off: bool,
    /// The loops turned off one by one.
    #[serde(default)]
    pub off_loops: BTreeSet<String>,
    /// Each loop's state, by name.
    #[serde(default)]
    pub loops: BTreeMap<String, LoopState>,
    /// The loop claimed and running, if any.
    #[serde(default)]
    pub running: Option<String>,
    /// The last tick (Unix seconds).
    #[serde(default)]
    pub seen: Option<i64>,
    /// The gaps in the broker's ticking, the newest last.
    #[serde(default)]
    pub gaps: Vec<Gap>,
}

impl State {
    /// Whether `name` may run: background runs on, and it on too.
    #[must_use]
    pub fn on(&self, name: &str) -> bool {
        !self.off && !self.off_loops.contains(name)
    }
}

/// Where the clock's state is kept.
pub trait Store {
    /// A backend failure.
    type Error: std::fmt::Display;

    /// Reads the state, applies `change` to it, and writes it back, as
    /// one step no other update interleaves with; the state as it's then
    /// kept. A `change` that leaves it as it was needs no write.
    ///
    /// # Errors
    ///
    /// Returns the backend's error: then nothing was written.
    fn update(&self, change: &mut dyn FnMut(&mut State)) -> Result<State, Self::Error>;
}

/// A background run in flight.
pub trait Run {
    /// `None` while it runs; how it ended, once it has.
    fn poll(&mut self) -> Option<Outcome>;

    /// Asks it to stop at its next step.
    fn stop(&mut self);

    /// Whether, now that it has ended, it left something to read that
    /// another run right after it would (#1458).
    fn more(&self) -> bool {
        false
    }

    /// Whether, now that it has ended, its model answered one of its calls,
    /// whatever became of it after: one that did its work needn't say. Until
    /// one of its runs got an answer, a loop that was turned away on its last
    /// try has no other kind (#1444).
    fn answered(&self) -> bool {
        false
    }
}

/// Starts background runs.
pub trait Launcher {
    /// The run handle.
    type Run: Run;

    /// Starts `name`'s run; `missed` when it came due while Hatchling was
    /// down.
    ///
    /// # Errors
    ///
    /// Returns why it couldn't start.
    fn start(&self, name: &str, missed: bool) -> Result<Self::Run, String>;

    /// Starts `name`'s run for the last time in a row: its model's calls were
    /// used up each time before (#1444).
    ///
    /// Turned away once more, it's to hold nothing else, and its
    /// [`Outcome::CallsUsedUp`] is taken as [`Outcome::Failed`].
    ///
    /// # Errors
    ///
    /// Returns why it couldn't start.
    fn start_last(&self, name: &str, missed: bool) -> Result<Self::Run, String> {
        self.start(name, missed)
    }
}

/// What, outside the clock, holds background work back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    /// The owner paused everything that runs without them.
    pub paused: bool,
    /// A chat run is active.
    pub chat_active: bool,
    /// The computer is short of memory: nothing starts until it isn't, or
    /// has been for an hour (#1335). What runs goes on.
    pub memory_low: bool,
    /// Whether the model can be called (#1444). What runs goes on.
    pub model: ModelHold,
}

/// Why no loop started on a tick, though one may have been due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The owner paused.
    Paused,
    /// The owner turned the running loop off, or background runs.
    Off,
    /// A chat run is active.
    ChatActive,
    /// Another loop is running.
    Busy,
    /// The computer is short of memory.
    MemoryLow,
    /// The model's provider turns Hatchling away.
    Model,
}

/// What one tick did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The loop started, and whether it came due while Hatchling was down.
    pub started: Option<(String, bool)>,
    /// A run that ended, and how.
    pub ended: Option<(String, Outcome)>,
    /// A run told to stop on this tick.
    pub stopping: Option<String>,
    /// Loops due with nothing new, moved on without a run.
    pub nothing_new: Vec<String>,
    /// Why nothing could start, when something held it.
    pub held: Option<Held>,
    /// The loops due with something to do that wait for memory, or for the
    /// model.
    pub waiting: Vec<String>,
    /// A gap this tick found before it.
    pub gap: Option<Gap>,
    /// A loop an earlier broker left running.
    pub interrupted: Option<String>,
    /// When that run had started: another may start on the same tick.
    pub interrupted_from: Option<i64>,
}

/// The run in flight.
struct Flight<R> {
    name: String,
    run: R,
    stopping: bool,
    /// The owner asked for it.
    asked: bool,
    /// When its loop had started before it.
    before: Option<i64>,
    /// What it is for it to be turned away as its model's calls are used up.
    attempt: Attempt,
}

impl<R: Run> Flight<R> {
    /// How it ended, once it has, and what its loop's next try is by that:
    /// turned away on its last try, it failed. Not once runs call another
    /// model than it did.
    fn poll(&mut self) -> Option<(Outcome, Next)> {
        let outcome = self.run.poll()?;
        let over = self.attempt == Attempt::Last && matches!(outcome, Outcome::CallsUsedUp { .. });
        Some(if over {
            (Outcome::Failed, Next::Last)
        } else if outcome == Outcome::Done || self.run.answered() {
            (outcome, Next::Any)
        } else {
            (outcome, Next::AsBefore)
        })
    }
}

/// What a run that ended says of its loop's next one (#1444).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It was turned away on its last try: the next is a last try too.
    Last,
    /// Its model answered it: the next is as any.
    Any,
    /// Nothing.
    AsBefore,
}

/// The background clock: the loops it wakes, and the one in flight.
pub struct Clock<R> {
    loops: Vec<Loop>,
    flight: Option<Flight<R>>,
    /// Since when the computer has been short of memory.
    short: Short,
    /// How often in a row each loop's run ended as its model's calls were
    /// used up. Not stored: a restart counts anew.
    used_up: BTreeMap<String, PutBack>,
    /// The loops whose last try was turned away too: each run of theirs is a
    /// last try until one gets an answer (#1444). Not stored either.
    too_large: BTreeSet<String>,
    /// What a run started now would call, as last said
    /// ([`Self::runs_call`]).
    calls: Option<String>,
}

impl<R> std::fmt::Debug for Clock<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clock")
            .field("loops", &self.loops)
            .field("used_up", &self.used_up)
            .field("too_large", &self.too_large)
            .field("running", &self.flight.as_ref().map(|flight| &flight.name))
            .field("short", &self.short)
            .field("calls", &self.calls.is_some())
            .finish()
    }
}

impl<R: Run> Clock<R> {
    /// The clock for `loops`, none in flight.
    #[must_use]
    pub const fn new(loops: Vec<Loop>) -> Self {
        Self {
            loops,
            flight: None,
            short: Short::new(),
            used_up: BTreeMap::new(),
            too_large: BTreeSet::new(),
            calls: None,
        }
    }

    /// Notes what a run started now would call: `what` names the model, its
    /// server and the key there is, however the caller writes them, and is
    /// only compared.
    ///
    /// To be said before each look, as
    /// [`Dispatcher::runs_call`](crate::Dispatcher::runs_call) is: how often a
    /// run was put back says nothing of another.
    pub fn runs_call(&mut self, what: &str) {
        if self.calls.as_deref() == Some(what) {
            return;
        }
        self.calls = Some(what.to_owned());
        self.used_up.clear();
        self.too_large.clear();
        if let Some(flight) = &mut self.flight {
            flight.attempt = Attempt::Superseded;
        }
    }

    /// The loop in flight, if any.
    #[must_use]
    pub fn running(&self) -> Option<&str> {
        self.flight.as_ref().map(|flight| flight.name.as_str())
    }

    /// There was activity at `now` that loops run on: each loop that
    /// waits for activity is due once things have been quiet long enough,
    /// and each that needs it has something new.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub fn activity<S: Store>(&self, now: Timestamp, store: &S) -> Result<(), S::Error> {
        let at = now.as_second();
        store.update(&mut |state| {
            for each in &self.loops {
                let kept = state.loops.entry(each.name.to_owned()).or_default();
                kept.activity = Some(at);
                if let Cadence::AfterActivity { quiet_secs } = each.cadence {
                    kept.due = Some(at.saturating_add(quiet_secs));
                }
            }
        })?;
        Ok(())
    }

    /// One tick at `now`: notes a gap, ends or stops the run in flight, or
    /// starts the loop most overdue.
    ///
    /// # Errors
    ///
    /// Returns the store's error. A claim that failed starts nothing.
    pub fn tick<S, L>(
        &mut self,
        now: Timestamp,
        gate: Gate,
        store: &S,
        launcher: &L,
    ) -> Result<Report, S::Error>
    where
        S: Store,
        L: Launcher<Run = R>,
    {
        let at = now.as_second();
        let mut report = Report::default();
        let short = self.short.holds(gate.memory_low, at);
        let in_flight = self.flight.is_some();
        let state = store.update(&mut |state| {
            report.gap = None;
            report.interrupted = None;
            report.interrupted_from = None;
            if let Some(seen) = state
                .seen
                .filter(|seen| at.saturating_sub(*seen) > GAP_SECS)
            {
                let gap = Gap { from: seen, to: at };
                state.gaps.push(gap);
                let over = state.gaps.len().saturating_sub(MAX_GAPS);
                state.gaps.drain(..over);
                report.gap = Some(gap);
            }
            state.seen = Some(at);
            if let Some(name) = state.running.take_if(|_| !in_flight) {
                let kept = state.loops.entry(name.clone()).or_default();
                kept.ended = Some(at);
                kept.outcome = Some(Outcome::Interrupted);
                report.interrupted_from = kept.started;
                report.interrupted = Some(name);
            }
            for each in &self.loops {
                let on = state.on(each.name);
                let kept = state.loops.entry(each.name.to_owned()).or_default();
                if kept.due.is_none() {
                    kept.due = each.cadence.next_after(now);
                } else if !on && kept.due.is_some_and(|due| due <= at) {
                    // Off, its cadence moves on: turned back on, it doesn't
                    // start there and then.
                    kept.due = each.cadence.next_after(now);
                    kept.asked = false;
                }
            }
        })?;
        if let Some(flight) = &mut self.flight {
            if let Some((outcome, next)) = flight.poll() {
                // Stopped, it left what it was given: `more` stays as it was.
                let left = matches!(
                    outcome,
                    Outcome::Done | Outcome::NothingNew | Outcome::Failed
                )
                .then(|| flight.run.more());
                let (name, asked, before) = (flight.name.clone(), flight.asked, flight.before);
                self.count_used_up(&name, outcome, at);
                self.next_is(&name, next);
                self.flight = None;
                store.update(&mut |state| {
                    if state.running.as_deref() == Some(name.as_str()) {
                        state.running = None;
                    }
                    let kept = state.loops.entry(name.clone()).or_default();
                    match left {
                        Some(more) => kept.ended_with(more, asked, at),
                        // Run again, it follows no more than it did.
                        None => kept.followed = kept.followed.saturating_sub(1),
                    }
                    kept.ended = Some(at);
                    kept.how_it_ended(outcome, asked, before, at);
                })?;
                report.ended = Some((name, outcome));
            } else {
                let hold = if gate.paused {
                    Some(Held::Paused)
                } else if !state.on(&flight.name) {
                    Some(Held::Off)
                } else if gate.chat_active {
                    Some(Held::ChatActive)
                } else {
                    None
                };
                if hold.is_some() && !flight.stopping {
                    flight.run.stop();
                    flight.stopping = true;
                    report.stopping = Some(flight.name.clone());
                }
                report.held = Some(hold.unwrap_or(Held::Busy));
                return Ok(report);
            }
        }
        if gate.paused {
            report.held = Some(Held::Paused);
            return Ok(report);
        }
        if gate.chat_active {
            report.held = Some(Held::ChatActive);
            return Ok(report);
        }
        let refused = gate.model == ModelHold::On;
        self.start_due(now, short || refused, store, launcher, &mut report)?;
        if report.started.is_none() {
            report.held = if refused {
                Some(Held::Model)
            } else {
                short.then_some(Held::MemoryLow)
            };
        }
        Ok(report)
    }

    /// Notes what kind of run `name`'s next one is.
    fn next_is(&mut self, name: &str, next: Next) {
        match next {
            Next::Last => {
                self.too_large.insert(name.to_owned());
            }
            Next::Any => {
                self.too_large.remove(name);
            }
            Next::AsBefore => {}
        }
    }

    /// Counts how often in a row the run of `name` was put back as its model's
    /// calls were used up, now that the one in flight ended as `outcome` at
    /// `at`. One that called another model than runs do now says nothing of
    /// this one.
    fn count_used_up(&mut self, name: &str, outcome: Outcome, at: i64) {
        match outcome {
            Outcome::CallsUsedUp { until } => {
                if self
                    .flight
                    .as_ref()
                    .is_some_and(|run| run.attempt == Attempt::Superseded)
                {
                    return;
                }
                let before = self.used_up.get(name);
                let put_back = before.map_or_else(
                    || PutBack::first(until, at),
                    |before| before.again(until, at),
                );
                self.used_up.insert(name.to_owned(), put_back);
            }
            // Stopped, it says nothing of its calls.
            Outcome::Stopped => {}
            Outcome::Done
            | Outcome::NothingNew
            | Outcome::Failed
            | Outcome::Interrupted
            | Outcome::KeyRefused => {
                self.used_up.remove(name);
            }
        }
    }

    /// The loops due at `at` in `state` that have something to do.
    fn due_with_work(&self, state: &State, at: i64) -> Vec<String> {
        let has_work = |each: &&Loop| {
            state.loops.get(each.name).is_some_and(|kept| {
                let active = kept.activity.is_some_and(|seen| Some(seen) > kept.started);
                kept.due.is_some_and(|due| due <= at)
                    && (active || kept.more || !each.needs_activity)
            })
        };
        self.loops
            .iter()
            .filter(|each| state.on(each.name))
            .filter(has_work)
            .map(|each| each.name.to_owned())
            .collect()
    }

    /// Starts the loop most overdue that has something to do, moving on
    /// each due with nothing new. While the rest `waits`, for memory or for
    /// the model, only one the owner asked for is looked at.
    fn start_due<S, L>(
        &mut self,
        now: Timestamp,
        waits: bool,
        store: &S,
        launcher: &L,
        report: &mut Report,
    ) -> Result<(), S::Error>
    where
        S: Store,
        L: Launcher<Run = R>,
    {
        let at = now.as_second();
        let mut claimed: Option<(String, bool)> = None;
        let mut asked = false;
        let mut before = None;
        let mut quiet = Vec::new();
        let kept = store.update(&mut |state| {
            claimed = None;
            quiet.clear();
            if state.running.is_some() {
                return;
            }
            let mut due: Vec<(i64, &Loop)> = self
                .loops
                .iter()
                .filter(|each| state.on(each.name))
                .filter_map(|each| {
                    let kept = state.loops.get(each.name)?;
                    let when = kept.due?;
                    (when <= at && (kept.asked || !waits)).then_some((when, each))
                })
                .collect();
            due.sort_by_key(|(when, each)| (*when, each.name));
            for (when, each) in due {
                let kept = state.loops.entry(each.name.to_owned()).or_default();
                let next = each.cadence.next_after(now);
                asked = std::mem::take(&mut kept.asked);
                let active = kept.activity.is_some_and(|seen| Some(seen) > kept.started);
                if each.needs_activity && !active && !kept.more {
                    kept.due = next;
                    kept.ended = Some(at);
                    kept.outcome = Some(Outcome::NothingNew);
                    quiet.push(each.name.to_owned());
                    continue;
                }
                kept.followed = if kept.more && !active {
                    kept.followed.saturating_add(1)
                } else {
                    0
                };
                kept.due = next;
                before = kept.started.replace(at);
                state.running = Some(each.name.to_owned());
                claimed = Some((each.name.to_owned(), when + MISSED_GRACE_SECS < at));
                break;
            }
        })?;
        if waits {
            report.waiting = self.due_with_work(&kept, at);
        }
        report.nothing_new = quiet;
        let Some((name, missed)) = claimed else {
            return Ok(());
        };
        let put_back = self.used_up.get(&name);
        let last_try = self.too_large.contains(&name)
            || put_back.is_some_and(|put_back| put_back.is_spent(at));
        let started = if last_try {
            launcher.start_last(&name, missed)
        } else {
            launcher.start(&name, missed)
        };
        match started {
            Ok(run) => {
                self.flight = Some(Flight {
                    name: name.clone(),
                    run,
                    stopping: false,
                    asked,
                    before,
                    attempt: Attempt::started(last_try),
                });
                report.started = Some((name, missed));
            }
            Err(reason) => {
                tracing::warn!(loop_name = %name, %reason, "a background run could not start");
                self.used_up.remove(&name);
                store.update(&mut |state| {
                    state.running = None;
                    let kept = state.loops.entry(name.clone()).or_default();
                    kept.ended = Some(at);
                    kept.outcome = Some(Outcome::Failed);
                })?;
                report.ended = Some((name, Outcome::Failed));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
