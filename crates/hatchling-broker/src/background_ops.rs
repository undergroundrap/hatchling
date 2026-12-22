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
use hatchling_scheduler::Timestamp;
use hatchling_scheduler::background::{
    Clock, Gate, Launcher, Loop, Outcome, Report, Run, State, Store,
};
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

/// What holds background work back now: the owner's pause (WO-070), and a
/// run in flight for the chat whose messages wait in `hub`. With no hub,
/// there's no chat to wait for.
#[must_use]
pub fn gate(hub: Option<&LocalHub>, paused: bool, memory_low: bool) -> Gate {
    Gate {
        paused,
        memory_low,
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
    clock.tick(
        now,
        gate(
            hub,
            crate::pause_ops::held(scheduler, key),
            scheduler.memory_low(),
        ),
        &store,
        launcher,
    )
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
        kept.active_at(now);
        kept.due = Some(now);
        kept.asked = true;
    })
}

#[cfg(test)]
mod tests {
    use hatchling_scheduler::background::{GAP_SECS, Gap};
    use hatchling_vault::MasterKey;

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

    /// #798: what the clock counts of a backlog is kept, and an older
    /// broker's state, without it, is read as it was.
    #[test]
    fn a_backlogs_runs_are_kept_and_an_older_state_is_read() {
        let root = root("backlog");
        let key = MasterKey::generate().unwrap();
        let store = SealedBackgroundStore::new(&root, &key);
        let older = serde_json::json!({
            "off": false, "off_loops": [], "running": null, "seen": T0, "gaps": [],
            "loops": {"memory": {"due": null, "started": T0, "ended": T0, "outcome": "done", "activity": T0}},
        });
        write_json(&store.vault().unwrap(), BACKGROUND, &older).unwrap();
        let read = store.read().unwrap();
        let written = store
            .update(&mut |state| {
                let kept = state.loops.entry(String::from("memory")).or_default();
                kept.more = true;
                kept.carried.spend(T0, 2);
                kept.cut_off = 1;
            })
            .unwrap();
        let after = store.read().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let kept = read.loops.get("memory").unwrap();
        assert!(!kept.more && kept.carried.is_empty() && kept.cut_off == 0);
        assert_eq!(serde_json::to_value(&read).unwrap(), older);
        assert_eq!(after, written);
        let kept = after.loops.get("memory").unwrap();
        assert!(kept.more && kept.cut_off == 1);
        assert_eq!(
            serde_json::to_value(&kept.carried).unwrap(),
            serde_json::json!([T0, T0])
        );
    }

    /// #846, #798: the owner's asking is new activity, also when the clock
    /// was set back to before the last start. Asked for and found nothing
    /// new, the loop would forget they had asked.
    #[test]
    fn what_the_owner_asks_for_is_new_once_the_clock_is_set_back() {
        let root = root("run-now-back");
        let key = MasterKey::generate().unwrap();
        let config = config(&root);
        let _ = SealedBackgroundStore::new(&root, &key)
            .update(&mut |state| {
                let kept = state.loops.entry(String::from("memory")).or_default();
                kept.activity = Some(T0 - 60);
                kept.started = Some(T0);
            })
            .unwrap();
        let asked = run_now(&config, &key, "memory", T0 - 3600).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let kept = asked.loops.get("memory").unwrap();
        assert!(kept.asked);
        assert_eq!(
            (kept.due, kept.activity),
            (Some(T0 - 3600), Some(T0 - 3600))
        );
        assert!(kept.activity > kept.started);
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
        assert_eq!(gate(Some(&mine), false, false), Gate::default());
        crate::follow_ups::began("cell-holding-background", &mine, mine.conversation());
        let held = gate(Some(&mine), false, false);
        let other = gate(Some(&theirs), false, false);
        let none = gate(None, false, false);
        let _ = crate::follow_ups::ended("cell-holding-background");
        assert!(held.chat_active);
        assert!(!held.paused);
        assert_eq!(other, Gate::default());
        assert_eq!(none, Gate::default());
        assert_eq!(gate(Some(&mine), false, false), Gate::default());
        // The owner's pause holds it, with a chat or none.
        assert!(gate(Some(&mine), true, false).paused && gate(None, true, false).paused);
        assert!(!gate(None, true, false).chat_active);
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
        assert_eq!(
            paused.held,
            Some(hatchling_scheduler::background::Held::Paused)
        );
        let _ = crate::pause_ops::resume(&config, &key, at(T0 + 120)).unwrap();
        let lifted = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 180)).unwrap();
        assert_eq!(lifted.held, None);
        // Nor does a shortage of memory, until there's some free (#1335).
        let mut config = config;
        config.memory = || Some((99, 1000));
        let low = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 240)).unwrap();
        assert_eq!(
            low.held,
            Some(hatchling_scheduler::background::Held::MemoryLow)
        );
        config.memory = || None;
        let unread = tick_once(&mut clock, &config, &key, None, &NoLoops, at(T0 + 300)).unwrap();
        assert_eq!(unread.held, None);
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
