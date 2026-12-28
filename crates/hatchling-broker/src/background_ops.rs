//! The broker's side of the background clock (WO-054): where its state is
//! kept, what holds it back, and the loops it wakes.
//!
//! The clock itself is [`hatchling_scheduler::background`]. Its state is
//! one entry in the sealed schedule store, under that store's key, apart
//! from every schedule's: a schedule op can't name it, and it holds no
//! text, only due times, outcomes and gaps.
//!
//! Its loops ([`loops`]): memory reconciliation (WO-058), an hour after the
//! owner's last chat ([`activity`]). Each tick also records the broker's
//! uptime, so a gap shows when Hatchling was stopped or the machine slept.
//! That's a tick's one write while nothing else changes, and it's logged at
//! debug (#832).

use std::sync::{Mutex, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_core::ui::StoppedView;
use hatchling_scheduler::background::{
    Clock, Gate, Held, Launcher, Loop, Outcome, Report, Run, State, Store,
};
use hatchling_scheduler::{ModelHold, Timestamp};
use hatchling_vault::{OpensStores, SealedVault};

use crate::schedule_ops::{read_json, write_json, write_json_quietly};
use crate::{Error, SchedulerConfig};

/// The clock's entry in the schedule store.
const BACKGROUND: &str = "background-state";

/// One update to the clock's state at a time, within this broker.
static UPDATE: Mutex<()> = Mutex::new(());

/// The clock's state in the sealed schedule store at `root`.
#[derive(Debug)]
pub struct SealedBackgroundStore<'k> {
    root: &'k std::path::Path,
    key: &'k dyn OpensStores,
}

impl<'k> SealedBackgroundStore<'k> {
    /// The state in the store at `root`, sealed under `key`.
    #[must_use]
    pub const fn new(root: &'k std::path::Path, key: &'k dyn OpensStores) -> Self {
        Self { root, key }
    }

    /// The state as it's kept: the default when there is none yet.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on a backend failure, or a corrupt entry.
    pub fn read(&self) -> Result<State, Error> {
        let vault = self.vault()?;
        Ok(read_json(&vault, BACKGROUND)?.unwrap_or_default())
    }

    fn vault(&self) -> Result<SealedVault<'k>, Error> {
        SealedVault::open_in(self.root, self.key, hatchling_vault::Store::SCHEDULES)
            .map_err(|source| Error::Vault { source })
    }
}

impl Store for SealedBackgroundStore<'_> {
    type Error = Error;

    fn update(&self, change: &mut dyn FnMut(&mut State)) -> Result<State, Error> {
        let _serial = UPDATE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let before: Option<State> = read_json(&vault, BACKGROUND)?;
        let mut state = before.clone().unwrap_or_default();
        change(&mut state);
        let Some(mut before) = before else {
            write_json(&vault, BACKGROUND, &state)?;
            return Ok(state);
        };
        if before == state {
            return Ok(state);
        }
        // All that changed is that the broker's still up: every tick does.
        before.seen = state.seen;
        if before == state {
            write_json_quietly(&vault, BACKGROUND, &state)?;
        } else {
            write_json(&vault, BACKGROUND, &state)?;
        }
        Ok(state)
    }
}

/// No run: there's no loop to start yet, and [`NoLoops`] makes none. Were
/// one ever polled, it would say it failed.
#[derive(Debug)]
pub struct NoRun;

impl Run for NoRun {
    fn poll(&mut self) -> Option<Outcome> {
        Some(Outcome::Failed)
    }

    fn stop(&mut self) {}
}

/// Starts no loop: none is registered yet.
#[derive(Debug, Default)]
pub struct NoLoops;

impl Launcher for NoLoops {
    type Run = NoRun;

    fn start(&self, name: &str, _missed: bool) -> Result<NoRun, String> {
        Err(format!("no background loop named {name:?} can run yet"))
    }
}

/// The background loops the clock runs: the memory loop (WO-058).
#[must_use]
pub fn loops() -> Vec<Loop> {
    vec![crate::memory_seat::memory_loop()]
}

/// There was activity at `now` that the loops run on: a chat run ended.
/// Nothing when the broker has no schedule store.
///
/// # Errors
///
/// Returns [`Error`] when the store can't be read or written.
pub fn activity(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    now: Timestamp,
) -> Result<(), Error> {
    if !scheduler.enabled() {
        return Ok(());
    }
    Clock::<NoRun>::new(loops()).activity(now, &SealedBackgroundStore::new(&scheduler.root, key))
}

/// What holds background work back now.
///
/// The owner's pause (WO-070), little memory free, a `model` that can't be
/// called (#1444), and a run in flight for the chat whose messages wait in
/// `hub`. With no hub, there's no chat to wait for.
#[must_use]
pub fn gate(hub: Option<&LocalHub>, paused: bool, memory_low: bool, model: ModelHold) -> Gate {
    Gate {
        paused,
        memory_low,
        model,
        chat_active: hub.is_some_and(crate::follow_ups::in_flight_for),
    }
}

/// One tick of `clock` at `now`, against the broker's store, held back while
/// the chat in `hub` has a run in flight; nothing when the broker has no
/// schedule store.
///
/// # Errors
///
/// Returns [`Error`] when the store can't be read or written.
pub fn tick_once<L: Launcher>(
    clock: &mut Clock<L::Run>,
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    hub: Option<&LocalHub>,
    launcher: &L,
    now: Timestamp,
) -> Result<Report, Error> {
    if !scheduler.enabled() {
        return Ok(Report::default());
    }
    let store = SealedBackgroundStore::new(&scheduler.root, key);
    let model = crate::model_hold::hold(scheduler, now);
    clock.runs_call(&crate::model_hold::runs_call(scheduler));
    let ticked = clock.tick(
        now,
        gate(
            hub,
            crate::pause_ops::held(scheduler, key),
            scheduler.memory_low(),
            model,
        ),
        &store,
        launcher,
    );
    // Every other try is left to it only while it's known to wait: a store
    // that can't be read would keep that one from the schedules.
    let report = ticked.inspect_err(|_| crate::model_hold::background_waits(scheduler, false))?;
    // The clock forgets it as the next run ends: the owner is still to see it.
    if report.interrupted.as_deref() == Some(crate::memory_loop::LOOP) {
        crate::memory_nothing::cut_off(scheduler, key, report.interrupted_from);
    }
    if model == ModelHold::OneTry && report.started.is_some() {
        crate::model_hold::tried(scheduler, now, crate::model_hold::Tries::Background);
    }
    crate::model_hold::background_waits(scheduler, report.held == Some(Held::Model));
    // Not each time it's looked at: only what's due waits.
    if model == ModelHold::On && !report.waiting.is_empty() {
        crate::model_hold::waits(scheduler);
    }
    Ok(report)
}

/// The latest stretch the broker wasn't running, as the clock saw it, for
/// the owner's app: none when there's been none, no schedule store, or the
/// state can't be read.
#[must_use]
pub fn last_stop(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Option<StoppedView> {
    if !scheduler.enabled() {
        return None;
    }
    let state = SealedBackgroundStore::new(&scheduler.root, key)
        .read()
        .map_err(|error| tracing::warn!(%error, "the background clock's state couldn't be read"))
        .ok()?;
    let gap = state.gaps.last()?;
    Some(StoppedView {
        from: u64::try_from(gap.from).ok()?,
        to: u64::try_from(gap.to).ok()?,
    })
}

/// Turns background runs on or off as a whole, as the owner says; the
/// state as written.
///
/// # Errors
///
/// Returns [`Error`] on a backend failure.
pub fn set_on(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    on: bool,
) -> Result<State, Error> {
    SealedBackgroundStore::new(&scheduler.root, key).update(&mut |state| state.off = !on)
}

/// Turns the loop `name` on or off, as the owner says; the state as
/// written.
///
/// # Errors
///
/// Returns [`Error`] on a backend failure.
pub fn set_loop_on(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    name: &str,
    on: bool,
) -> Result<State, Error> {
    SealedBackgroundStore::new(&scheduler.root, key).update(&mut |state| {
        if on {
            state.off_loops.remove(name);
        } else {
            state.off_loops.insert(name.to_owned());
        }
    })
}

/// Makes the loop `name` due at `now`, as the owner asked (#846), and
/// counts their asking as activity it runs on: the clock starts it at its
/// next tick, under its usual rules. The state as written.
///
/// # Errors
///
/// Returns [`Error`] on a backend failure.
pub fn run_now(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    name: &str,
    now: i64,
) -> Result<State, Error> {
    SealedBackgroundStore::new(&scheduler.root, key).update(&mut |state| {
        let kept = state.loops.entry(name.to_owned()).or_default();
        kept.due = Some(now);
        kept.activity = Some(now);
        kept.asked = true;
    })
}

#[cfg(test)]
mod tests {
    use hatchling_scheduler::background::{GAP_SECS, Gap};
    use hatchling_vault::MasterKey;
    use serde::Deserialize;

    use super::*;

    /// 2026-11-26T11:31:00Z.
    const T0: i64 = 1_795_692_660;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn config(root: &std::path::Path) -> SchedulerConfig {
        let mut config = SchedulerConfig::disabled();
        config.root = root.to_path_buf();
        config
    }

    fn root(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "hatchling-test-background-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    /// The clock's state is kept sealed across brokers: a second clock, as
    /// a restarted broker's, finds the first one's last tick and records
    /// the gap.
    #[test]
    fn the_state_is_kept_and_a_restart_shows_the_gap() {
        let root = root("gap");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let mut first = Clock::new(Vec::new());
        let report = tick_once(&mut first, &config, &key, None, &NoLoops, at(T0)).unwrap();
        assert_eq!(report.gap, None);
        let later = T0 + GAP_SECS + 600;
        let mut second = Clock::new(Vec::new());
        let report = tick_once(&mut second, &config, &key, None, &NoLoops, at(later)).unwrap();
        let kept = SealedBackgroundStore::new(&root, &key).read();
        let other = MasterKey::generate().unwrap();
        let sealed = SealedBackgroundStore::new(&root, &other).read();
        let stop = last_stop(&config, &key);
        // Another gap after it: the last stop is the newest.
        let latest = later + GAP_SECS + 60;
        let mut third = Clock::new(Vec::new());
        let _ = tick_once(&mut third, &config, &key, None, &NoLoops, at(latest)).unwrap();
        let newest = last_stop(&config, &key);
        let _ = std::fs::remove_dir_all(&root);
        let gap = Gap {
            from: T0,
            to: later,
        };
        assert_eq!(report.gap, Some(gap));
        assert_eq!(
            stop,
            Some(StoppedView {
                from: u64::try_from(T0).unwrap(),
                to: u64::try_from(later).unwrap(),
            })
        );
        assert_eq!(
            newest,
            Some(StoppedView {
                from: u64::try_from(later).unwrap(),
                to: u64::try_from(latest).unwrap(),
            })
        );
        let kept = kept.unwrap();
        assert_eq!(kept.gaps, vec![gap]);
        assert_eq!(kept.seen, Some(later));
        assert!(sealed.is_err(), "read under another key");
    }

    /// An idle hour writes once a tick, that the broker's still up, and the
    /// log at info says none of it. What changes the state is written and
    /// said, and what changes nothing isn't written (#832).
    #[test]
    fn an_idle_clock_writes_once_a_tick_and_says_nothing() {
        let root = root("idle");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        // Every write of the state, and each said at info.
        let writes = |f: &mut dyn FnMut()| {
            let logged = crate::test_log::captured(f);
            let of = |words: &str| {
                logged
                    .lines()
                    .filter(|line| line.contains(BACKGROUND) && line.contains(words))
                    .count()
            };
            (of("stored sealed entry"), of("stored sealed secret"))
        };
        let mut clock = Clock::new(loops());
        let mut tick = |second: i64| {
            let _ = tick_once(&mut clock, &config, &key, None, &NoLoops, at(second)).unwrap();
        };
        let first = writes(&mut || tick(T0));
        let hour = writes(&mut || (1..=60).for_each(|minute| tick(T0 + minute * 60)));
        let kept = SealedBackgroundStore::new(&root, &key).read().unwrap();
        let changed = writes(&mut || activity(&config, &key, at(T0 + 3700)).unwrap());
        let again = writes(&mut || {
            let _ = set_on(&config, &key, true).unwrap();
        });
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(first, (1, 1));
        assert_eq!(hour, (60, 0));
        assert_eq!(kept.seen, Some(T0 + 3600), "a stop now would lose nothing");
        assert_eq!(changed, (1, 1));
        assert_eq!(again, (0, 0), "on already");
    }

    /// Starts loops by name, and says which it was asked for.
    #[derive(Debug, Default)]
    struct Starts(Mutex<Vec<String>>);

    impl Launcher for Starts {
        type Run = NoRun;

        fn start(&self, name: &str, _missed: bool) -> Result<NoRun, String> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(name.to_owned());
            Ok(NoRun)
        }
    }

    /// Once the clock can't be ticked, the background's work isn't known to
    /// wait: the schedules have each try, and not every other one (#1444).
    #[test]
    fn a_clock_that_cant_be_read_leaves_the_schedules_each_try() {
        use crate::model_hold::{Tries, hold_schedules, tried};
        let root = root("unread-refused");
        let key = MasterKey::generate().unwrap();
        let mut config = config(&root);
        config.model_endpoint = Some(String::from("https://unread.refused.test/v1"));
        config.model_name = Some(String::from("m"));
        let server =
            crate::model_hold::Connection::of("https://unread.refused.test/v1", "m").unwrap();
        crate::model_hold::turned_away(&server, crate::model_hold::Why::Key, T0, T0);
        let mut clock = Clock::new(loops());
        let mut tick = |second| tick_once(&mut clock, &config, &key, None, &NoLoops, at(second));
        assert_eq!(tick(T0 + 60).unwrap().held, Some(Held::Model));
        tried(&config, at(T0 + 60), Tries::Schedules);
        let schedules = |second| hold_schedules(&config, at(second));
        assert_eq!(schedules(T0 + 3660), ModelHold::On, "the background's");
        let vault = SealedBackgroundStore::new(&root, &key).vault().unwrap();
        write_json(&vault, BACKGROUND, &"not a state").unwrap();
        assert!(tick(T0 + 3660).is_err());
        assert_eq!(schedules(T0 + 3660), ModelHold::OneTry);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What's kept of a run whose key was refused (#1444) is read by the
    /// version released before that was known: else it would tick nothing
    /// after a downgrade.
    #[test]
    fn a_refused_run_is_kept_as_the_released_version_reads_it() {
        /// The outcomes that version knows.
        #[derive(Debug, PartialEq, Eq, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Released {
            Done,
            NothingNew,
            Failed,
            Stopped,
            Interrupted,
        }
        #[derive(Deserialize)]
        struct Kept {
            outcome: Option<Released>,
        }
        #[derive(Deserialize)]
        struct Whole {
            loops: std::collections::BTreeMap<String, Kept>,
        }
        struct Refused;
        impl Run for Refused {
            fn poll(&mut self) -> Option<Outcome> {
                Some(Outcome::KeyRefused)
            }
            fn stop(&mut self) {}
        }
        struct Refusing;
        impl Launcher for Refusing {
            type Run = Refused;
            fn start(&self, _: &str, _: bool) -> Result<Refused, String> {
                Ok(Refused)
            }
        }
        let root = root("released");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let mut clock = Clock::new(loops());
        activity(&config, &key, at(T0)).unwrap();
        let mut tick =
            |second| tick_once(&mut clock, &config, &key, None, &Refusing, at(second)).unwrap();
        assert!(tick(T0 + 3600).started.is_some());
        let ended = tick(T0 + 3660).ended;
        assert_eq!(ended, Some((String::from("memory"), Outcome::KeyRefused)));
        let vault = SealedBackgroundStore::new(&root, &key).vault().unwrap();
        let whole: Whole = read_json(&vault, BACKGROUND).unwrap().unwrap();
        let memory = whole.loops.get("memory").unwrap();
        assert_eq!(memory.outcome, Some(Released::Stopped));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A key changed, runs may call another account: how often the memory loop
    /// was turned away as its model's calls are used up is counted anew
    /// (#1444).
    #[test]
    fn a_changed_key_begins_a_used_up_loops_count_anew() {
        struct UsedUp;
        impl Run for UsedUp {
            fn poll(&mut self) -> Option<Outcome> {
                Some(Outcome::CallsUsedUp { until: T0 })
            }
            fn stop(&mut self) {}
        }
        struct TurnedAway(std::cell::Cell<u32>);
        impl Launcher for TurnedAway {
            type Run = UsedUp;
            fn start(&self, _: &str, _: bool) -> Result<UsedUp, String> {
                Ok(UsedUp)
            }
            fn start_last(&self, _: &str, _: bool) -> Result<UsedUp, String> {
                self.0.set(self.0.get() + 1);
                Ok(UsedUp)
            }
        }
        let root = root("used-up-key");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        std::fs::create_dir_all(config.owner_dir()).unwrap();
        let launcher = TurnedAway(std::cell::Cell::default());
        let mut clock = Clock::new(loops());
        activity(&config, &key, at(T0)).unwrap();
        // Each hour the run before is turned away, and one starts again.
        let mut last_tries = |hour: i64| {
            let now = at(T0 + hour * 3_600);
            let report = tick_once(&mut clock, &config, &key, None, &launcher, now).unwrap();
            assert!(report.started.is_some(), "{hour}");
            launcher.0.get()
        };
        let mut seen = Vec::new();
        for hour in 1..4 {
            seen.push(last_tries(hour));
        }
        crate::model_hold::key_changed(&config, None, at(T0 + 3 * 3_600 + 60)).unwrap();
        for hour in 4..8 {
            seen.push(last_tries(hour));
        }
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(seen, [0, 0, 0, 0, 0, 0, 1]);
    }

    /// WO-058: a chat run's end is activity. The memory loop is due an hour
    /// after the last, and the clock starts it then, not a second before.
    #[test]
    fn the_memory_loop_starts_after_an_hour_of_quiet_after_a_chat() {
        let root = root("activity");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let starts = Starts::default();
        let mut clock = Clock::new(loops());
        let _ = tick_once(&mut clock, &config, &key, None, &starts, at(T0)).unwrap();
        activity(&config, &key, at(T0)).unwrap();
        let kept = SealedBackgroundStore::new(&root, &key).read();
        let mut early = Vec::new();
        for second in [T0 + 60, T0 + 3599] {
            let _ = tick_once(&mut clock, &config, &key, None, &starts, at(second)).unwrap();
            early.push(starts.0.lock().unwrap().len());
        }
        let _ = tick_once(&mut clock, &config, &key, None, &starts, at(T0 + 3600)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let names: Vec<&str> = loops().iter().map(|each| each.name).collect();
        assert_eq!(names, ["memory"]);
        let memory = kept.unwrap().loops.get("memory").cloned().unwrap();
        assert_eq!(memory.activity, Some(T0));
        assert_eq!(memory.due, Some(T0 + 3600));
        assert_eq!(early, [0, 0]);
        assert_eq!(*starts.0.lock().unwrap(), ["memory"]);
    }

    /// With no schedule store, a chat tells no clock.
    #[test]
    fn no_store_no_activity() {
        let key = MasterKey::generate().unwrap();
        let mut config = config(&root("no-activity"));
        config.root = std::path::PathBuf::new();
        assert!(activity(&config, &key, at(T0)).is_ok());
        assert!(!config.root.exists());
    }

    /// The owner's switches are kept: off as a whole, and loop by loop.
    #[test]
    fn the_owners_switches_are_kept() {
        let root = root("switches");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let off = set_on(&config, &key, false).unwrap();
        let on = set_on(&config, &key, true).unwrap();
        let memory_off = set_loop_on(&config, &key, "memory", false).unwrap();
        let read = SealedBackgroundStore::new(&root, &key).read().unwrap();
        let memory_on = set_loop_on(&config, &key, "memory", true).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(off.off);
        assert!(!on.off);
        assert!(!memory_off.on("memory"));
        assert!(memory_off.on("ideas"));
        assert_eq!(read, memory_off);
        assert!(memory_on.on("memory"));
    }

    /// With no schedule store, there's no clock: nothing is written.
    #[test]
    fn no_store_no_clock() {
        let key = MasterKey::generate().unwrap();
        let mut config = config(&root("none"));
        config.root = std::path::PathBuf::new();
        let mut clock = Clock::new(Vec::new());
        assert_eq!(
            tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0)).unwrap(),
            Report::default()
        );
        assert_eq!(last_stop(&config, &key), None);
    }

    /// A run in flight for the broker's chat holds background work back;
    /// another chat's doesn't, and with no hub there's no chat to wait for.
    #[test]
    fn a_run_in_flight_for_the_chat_holds_background_work() {
        let fresh = || LocalHub::new(hatchling_channel::OutputGate::disabled());
        let (mine, theirs) = (fresh(), fresh());
        assert_eq!(
            gate(Some(&mine), false, false, ModelHold::Off),
            Gate::default()
        );
        crate::follow_ups::began("cell-holding-background", &mine, mine.conversation());
        let held = gate(Some(&mine), false, false, ModelHold::Off);
        let other = gate(Some(&theirs), false, false, ModelHold::Off);
        let none = gate(None, false, false, ModelHold::Off);
        let _ = crate::follow_ups::ended("cell-holding-background");
        assert!(held.chat_active);
        assert!(!held.paused);
        assert_eq!(other, Gate::default());
        assert_eq!(none, Gate::default());
        assert_eq!(
            gate(Some(&mine), false, false, ModelHold::Off),
            Gate::default()
        );
        // The owner's pause holds it, with a chat or none.
        assert!(
            gate(Some(&mine), true, false, ModelHold::Off).paused
                && gate(None, true, false, ModelHold::Off).paused
        );
        assert!(!gate(None, true, false, ModelHold::Off).chat_active);
    }

    /// The owner's pause, as it's kept, holds the clock on each tick; lifted,
    /// it no longer does (WO-070).
    #[test]
    fn the_owners_pause_holds_the_clock() {
        let root = root("paused");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let mut clock = Clock::new(Vec::new());
        let free = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0)).unwrap();
        assert_eq!(free.held, None);
        let _ = crate::pause_ops::pause(&config, &key, at(T0), hatchling_core::ui::PausedBy::Owner)
            .unwrap();
        let paused = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 60)).unwrap();
        assert_eq!(paused.held, Some(Held::Paused));
        let _ = crate::pause_ops::resume(&config, &key, at(T0 + 120)).unwrap();
        let lifted = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 180)).unwrap();
        assert_eq!(lifted.held, None);
        // Nor does a shortage of memory, until there's some free (#1335).
        let mut config = config;
        config.memory = || Some((99, 1000));
        let low = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 240)).unwrap();
        assert_eq!(low.held, Some(Held::MemoryLow));
        config.memory = || None;
        let unread = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 300)).unwrap();
        assert_eq!(unread.held, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Used-up calls hold a loop that's due until the time given, with no
    /// try before it. The owner hears of it only once one is due and has
    /// something to do (#1444).
    #[test]
    fn used_up_calls_hold_the_clock_until_the_time_given() {
        use crate::model_hold::{Connection, Notice, Why, turned_away};
        let root = root("used-up");
        let key = MasterKey::generate().unwrap();
        let mut whole = crate::api_auth::tests::owner_config(None);
        whole.vault.root = root.join("vault");
        whole.scheduler = config(&root);
        whole.scheduler.model_endpoint = Some(String::from("https://clock.used.test/v1"));
        whole.scheduler.model_name = Some(String::from("m"));
        let bus = std::sync::Arc::new(crate::api_stream::Bus::starting_at(1));
        crate::app_stream::stream(&whole).attach(std::sync::Arc::clone(&bus));
        let server = Connection::of("https://clock.used.test/v1", "m").unwrap();
        let until = T0 + 9 * 3_600;
        turned_away(&server, Why::UsedUp { until }, T0, T0);
        let mut clock = Clock::new(loops());
        let starts = Starts::default();
        let mut notice = Notice::default();
        let mut tick = |second| {
            let now = at(second);
            let ticked = tick_once(&mut clock, &whole.scheduler, &key, None, &starts, now);
            notice.look(&whole, now);
            let ticked = ticked.unwrap();
            (ticked.held, ticked.started.is_some(), bus.after(None).len())
        };
        let model = Some(Held::Model);
        // Nobody has chatted, so nothing is due.
        assert_eq!(tick(T0 + 60), (model, false, 0));
        activity(&whole.scheduler, &key, at(T0 + 61)).unwrap();
        assert_eq!(tick(T0 + 120), (model, false, 0), "not due yet");
        for hour in 2..9 {
            assert_eq!(tick(T0 + hour * 3_600), (model, false, 1), "{hour}");
        }
        assert_eq!(tick(until), (None, true, 1), "it isn't told as it starts");
        assert_eq!(tick(until + 600).2, 2, "but once it has stayed over");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A model whose provider refuses the key holds a loop that's due, for
    /// one try an hour (#1444).
    #[test]
    fn a_refused_key_holds_the_clock() {
        use crate::model_hold::{Tries, hold_schedules, tried};
        let root = root("refused");
        let key = MasterKey::generate().unwrap();
        let mut config = config(&root);
        config.model_endpoint = Some(String::from("https://clock.refused.test/v1"));
        config.model_name = Some(String::from("m"));
        let server =
            crate::model_hold::Connection::of("https://clock.refused.test/v1", "m").unwrap();
        crate::model_hold::turned_away(&server, crate::model_hold::Why::Key, T0, T0);
        let mut clock = Clock::new(loops());
        let starts = Starts::default();
        let mut tick =
            |second| tick_once(&mut clock, &config, &key, None, &starts, at(second)).unwrap();
        assert_eq!(tick(T0 + 60).held, Some(Held::Model));
        // It waits, so every other try is left to it: the schedules' first.
        let schedules = |second| hold_schedules(&config, at(second));
        assert_eq!(schedules(T0 + 3600), ModelHold::OneTry);
        tried(&config, at(T0), Tries::Schedules);
        assert_eq!(schedules(T0 + 3600), ModelHold::On);
        // Nobody has chatted, so its loop has no use for it: they have it.
        let unused = tick(T0 + 3600);
        assert_eq!((unused.held, unused.started), (None, None));
        assert_eq!(schedules(T0 + 3600), ModelHold::OneTry, "not lost");
        activity(&config, &key, at(T0)).unwrap();
        assert!(tick(T0 + 3660).started.is_some(), "one try");
        assert_eq!(tick(T0 + 3720).held, Some(Held::Model), "and one alone");
        assert_eq!(schedules(T0 + 7260), ModelHold::OneTry, "theirs again");
        crate::model_hold::answered(&server, T0 + 3730, T0 + 3731);
        assert_eq!(tick(T0 + 3780).held, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// No loop can start yet, and a run that isn't one says it failed.
    #[test]
    fn no_loop_starts_yet() {
        assert!(NoLoops.start("memory", false).is_err());
        let mut none = NoRun;
        none.stop();
        assert_eq!(none.poll(), Some(Outcome::Failed));
    }
}
