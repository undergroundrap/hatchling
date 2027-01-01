//! End to end: subagents in real cells.
//!
//! Everything below the parent is production code: the session
//! ([`serve_connection_with_runs`]), its subagent ledger and checks, the
//! cell launcher with a per-child socket and grant-scoped session, the
//! `hatchling-broker agent-run` helper, and the real cell (namespaces,
//! id map, seccomp). The child's program is `hatchling-run-fixture`,
//! which reports what its cell can see and do; the last tests put the
//! real agent library in the parent's place, driving the spawn tools.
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

use std::collections::BTreeSet;
use std::hash::{BuildHasher, RandomState};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use common::{guard_cell_available, mapped_agent_uid, run_fixture_binary};
use hatchling_broker::{
    Config, EgressConfig, GoalsAction, GoalsConfig, MemoryConfig, RunEnv, SchedulerConfig, Skills,
    SpaceConfig, VaultConfig, WebConfig, serve_connection_with_runs,
};
use hatchling_core::framing::{read_frame, read_frame_or_eof, write_frame};
use hatchling_core::subagent::{MAX_CHILD_STEPS, ORPHANED};
use hatchling_core::{
    ActivityEvent, AgentMessage, BrokerMessage, ChildFailure, ChildOutcome, ChildReport,
    ChildVerdict, LogLevel, PeerUid, ScheduleGrant, SessionRequest, SessionResponse, SubagentEvent,
    SubagentOp, SubagentRefusal, SubagentResult,
};
use hatchling_vault::{MasterKey, SealedVault, Secret};
use serde_json::{Value, json};

/// How long a test waits for a real child.
const RUN_DEADLINE: Duration = Duration::from_secs(60);

/// What the run fixture's `leak` prints: a secret a child was told.
const TOLD: &str = "the-value-this-run-was-told";

/// Where a parent may reach, with a secret the vault keeps for it in
/// [`an_answer_that_would_expose_a_secret_never_reaches_the_parent`].
const KEYED: &str = "api.example.com:443";

/// Where a parent may reach, with no secret kept for it.
const KEYLESS: &str = "other.example:443";

/// A secret in the vault, which no cell has had.
const HELD: &str = "sk-held-by-the-vault-0123456789";

/// Joins `handle` within `RUN_DEADLINE`, failing the test past it: a
/// thread that never ends must not hang the suite.
fn join_within(handle: JoinHandle<()>) {
    let started = Instant::now();
    while !handle.is_finished() {
        assert!(started.elapsed() < RUN_DEADLINE, "a session never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    handle.join().unwrap();
}

/// Fresh bytes for a master key the test keeps a copy of: random for
/// each run, so no key is written in the source.
fn fresh_key_bytes() -> [u8; 32] {
    let state = RandomState::new();
    std::array::from_fn(|index| u8::try_from(state.hash_one(index) & 0xFF).unwrap_or_default())
}

/// A test's base under `/tmp` (child sockets must fit `sun_path`),
/// removed when the test ends.
fn base(name: &str) -> common::TestDir {
    let base = PathBuf::from(format!("/tmp/hlsa-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    common::TestDir::guard(base)
}

fn config(base: &Path) -> Config {
    let vault_root = base.join("vault");
    Config {
        socket: "/tmp/hatchling-test-subagents-dummy/broker.sock"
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
            grants: vec![String::from(KEYED), String::from(KEYLESS)],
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
            grants: vec![GoalsAction::GoalCreate, GoalsAction::TrackingAppend],
        },
    }
}

/// The vault, holding nothing a test's cells are granted.
fn seed(config: &Config, key: &MasterKey) {
    SealedVault::open(&config.vault.root, key)
        .unwrap()
        .store(
            &"unrelated".parse().unwrap(),
            &Secret::new(b"x".to_vec()).unwrap(),
        )
        .unwrap();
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

fn goals(action: &str) -> ScheduleGrant {
    ScheduleGrant::Goals {
        action: action.to_owned(),
    }
}

fn egress(destination: &str) -> ScheduleGrant {
    ScheduleGrant::Egress {
        destination: destination.to_owned(),
    }
}

fn sha(bytes: &[u8]) -> String {
    hatchling_artifact::request::sha256_hex(bytes)
}

fn run_dirs(config: &Config) -> Vec<PathBuf> {
    std::fs::read_dir(config.scheduler.run_root())
        .map(|dir| {
            dir.filter_map(|entry| entry.ok().map(|e| e.path()))
                .collect()
        })
        .unwrap_or_default()
}

/// A parent session: the real session code over a socket pair, with its
/// children started through the test's run environment.
struct Parent {
    client: UnixStream,
    server: Option<JoinHandle<()>>,
}

impl Parent {
    fn open(config: &Config, key: MasterKey, timeout: Duration) -> Self {
        static OPENED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        // The parent's session socket, connected to as the agent's user:
        // the session's peer gate takes it for an agent cell.
        let socket = config.scheduler.root.with_file_name(format!(
            "parent-{}.sock",
            OPENED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let listener = UnixListener::bind(&socket).unwrap();
        common::hand_to_agent(&socket).unwrap();
        let session_config = config.clone();
        let runs = env(config, timeout);
        let server = std::thread::spawn(move || {
            let (server, _) = listener.accept().unwrap();
            let _ = serve_connection_with_runs(
                &server,
                &session_config,
                &key,
                &Skills::default(),
                None,
                Some(runs),
            );
        });
        let client = common::connect_as_agent(&socket).unwrap();
        client.set_read_timeout(Some(RUN_DEADLINE * 2)).unwrap();
        let hello = AgentMessage::Hello {
            v: hatchling_core::PROTOCOL_VERSION,
            cell_id: String::from("cell-parent"),
        };
        write_frame(&client, &serde_json::to_vec(&hello).unwrap()).unwrap();
        let welcome: BrokerMessage = serde_json::from_slice(&read_frame(&client).unwrap()).unwrap();
        assert!(matches!(welcome, BrokerMessage::Welcome { .. }));
        Self {
            client,
            server: Some(server),
        }
    }

    fn ask(&self, op: SubagentOp) -> SubagentResult {
        let request = SessionRequest::Subagent(op);
        write_frame(&self.client, &serde_json::to_vec(&request).unwrap()).unwrap();
        let response: SessionResponse =
            serde_json::from_slice(&read_frame(&self.client).unwrap()).unwrap();
        let SessionResponse::Subagent(result) = response else {
            unreachable!("not a subagent reply: {response:?}");
        };
        result
    }

    fn spawn(&self, task: &str, budget: u32, capabilities: Vec<ScheduleGrant>) -> SubagentResult {
        self.ask(SubagentOp::Spawn {
            task: task.to_owned(),
            budget,
            capabilities,
        })
    }

    fn spawned(&self, task: &str, budget: u32, capabilities: Vec<ScheduleGrant>) -> String {
        let result = self.spawn(task, budget, capabilities);
        let SubagentResult::Spawned { child, .. } = result else {
            unreachable!("not spawned: {result:?}");
        };
        child
    }

    fn report(&self, op: SubagentOp) -> ChildReport {
        let result = self.ask(op);
        let SubagentResult::Report(report) = result else {
            unreachable!("no report: {result:?}");
        };
        report
    }

    fn wait(&self, child: &str) -> ChildReport {
        self.report(SubagentOp::Wait {
            child: child.to_owned(),
        })
    }

    /// Ends the session, as a parent that goes away does; how long the
    /// session took to end.
    fn close(mut self) -> Duration {
        let started = Instant::now();
        drop(self.client);
        if let Some(server) = self.server.take() {
            join_within(server);
        }
        started.elapsed()
    }
}

/// Waits until a child has kept a goal, as the `hang:goal-create` task
/// does once what it had to say is written.
fn until_a_goal_is_kept(config: &Config) {
    let deadline = Instant::now() + RUN_DEADLINE;
    while std::fs::read_dir(&config.goals.root).map_or(0, Iterator::count) == 0 {
        assert!(Instant::now() < deadline, "the child never wrote");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The answer of a finished child.
fn answer(report: &ChildReport) -> &str {
    let ChildOutcome::Finished { answer, .. } = &report.outcome else {
        unreachable!("not finished: {report:?}");
    };
    answer
}

/// The activity log's subagent lifecycle events, each checked against the
/// contract: its exact field set, and a typed parse. The runs' summaries
/// are checked too, and left out ([`summaries`]).
fn events(config: &Config) -> Vec<ActivityEvent> {
    logged(config)
        .into_iter()
        .filter(|event| !matches!(event.kind, SubagentEvent::RunSummary { .. }))
        .collect()
}

/// The runs' summaries in the activity log, each checked as [`events`]
/// checks the others.
fn summaries(config: &Config) -> Vec<ActivityEvent> {
    logged(config)
        .into_iter()
        .filter(|event| matches!(event.kind, SubagentEvent::RunSummary { .. }))
        .collect()
}

/// Every event in the activity log, checked against the contract.
fn logged(config: &Config) -> Vec<ActivityEvent> {
    let text = std::fs::read_to_string(config.scheduler.activity_log()).unwrap();
    let common = ["event", "event_id", "ts", "run_id"];
    text.lines()
        .map(|line| {
            let value: Value = serde_json::from_str(line).unwrap();
            let fields: &[&str] = match value.get("event").and_then(Value::as_str).unwrap() {
                "run_summary" => &[
                    "cell_id",
                    "chat",
                    "tools",
                    "model_calls",
                    "model_calls_refused",
                    "peak_input_tokens",
                    "output_tokens",
                    "context_window",
                ],
                "subagent_spawned" => &[
                    "child_id",
                    "parent_run_id",
                    "task_brief_hash",
                    "budget_steps",
                    "capabilities",
                    "depth",
                ],
                "subagent_progress" => &["child_id", "note", "steps_spent"],
                "subagent_finished" => &["child_id", "result_hash", "steps_spent", "verdict"],
                "subagent_killed" => &["child_id", "reason", "partial_result_hash", "steps_spent"],
                "subagent_failed" => &["child_id", "failure", "detail", "steps_spent"],
                other => unreachable!("not a contract event: {other}"),
            };
            let expected: BTreeSet<&str> = common.iter().chain(fields).copied().collect();
            // v20 (#834): why uses were refused, when there were any, each a
            // tool and a reason.
            let refusals = value.get("refusals").and_then(Value::as_array);
            assert!(
                refusals.is_none_or(|all| !all.is_empty()
                    && all
                        .iter()
                        .all(|refusal| refusal
                            .as_object()
                            .is_some_and(|fields| fields.len() == 2
                                && fields.get("tool").is_some_and(Value::is_string)
                                && fields.get("reason").is_some_and(Value::is_string)))),
                "{line}"
            );
            let seen: BTreeSet<&str> = value
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .filter(|key| *key != "refusals" || refusals.is_none())
                .collect();
            assert_eq!(seen, expected, "{line}");
            serde_json::from_value(value).unwrap()
        })
        .collect()
}

#[test]
fn a_child_runs_in_its_own_cell_with_only_what_it_was_given() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("narrow");
    let mut config = config(&base);
    config.scheduler.model_reasoning = hatchling_core::ModelReasoning::Disabled;
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    let task = "goal-create tracking subagent model-reasoning";
    let spawned = parent.spawn(task, 4, vec![goals("goal-create")]);
    let SubagentResult::Spawned {
        child,
        brief_hash,
        budget,
        capabilities,
    } = spawned
    else {
        unreachable!("not spawned: {spawned:?}");
    };
    assert_eq!(
        (brief_hash.as_str(), budget),
        (sha(task.as_bytes()).as_str(), 4)
    );
    assert_eq!(capabilities, [goals("goal-create")]);
    assert!(child.starts_with("run-"), "{child}");
    let report = parent.wait(&child);
    assert_eq!(
        (report.child.as_str(), report.steps_spent),
        (child.as_str(), 4)
    );
    let shown = answer(&report);
    for line in [
        // Its own cell: its id is the child's, its connection its own.
        format!("cell={child} steps=4 subagent=1"),
        String::from("fds=0,1,2,c"),
        String::from("sock=absent"),
        String::from("stdin=not-socket"),
        String::from("model-reasoning=disabled"),
        // Narrowed: nothing the parent kept back.
        String::from("tracking=Goals(Denied)"),
        // The depth bound holds from inside the child.
        String::from("subagent=Subagent(Refused { reason: TooDeep })"),
    ] {
        assert!(
            shown.lines().any(|seen| seen == line),
            "{line:?} not in:\n{shown}"
        );
    }
    // And what it was given gets past the grant check.
    assert!(
        shown
            .lines()
            .any(|seen| seen.starts_with("goal-create=Goals(")
                && seen != "goal-create=Goals(Denied)"),
        "{shown}"
    );
    // Its report was taken: the child is gone, and so is its cell's dir.
    assert_eq!(
        parent.ask(SubagentOp::Wait { child }),
        SubagentResult::Refused {
            reason: SubagentRefusal::UnknownChild
        }
    );
    assert!(run_dirs(&config).is_empty());
    parent.close();
}

#[test]
fn siblings_cannot_reach_each_other_and_a_kill_keeps_the_childs_last_words() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("siblings");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    // Goals are opened with the keys a broker publishes as it starts.
    hatchling_broker::held_keys::publish(Box::new(MasterKey::generate().unwrap()));
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    let first = parent.spawned("hang:goal-create", 2, vec![goals("goal-create")]);
    // Where a socket would be, if children had them: they have only their
    // connections (WO-007).
    let sibling_socket = config.scheduler.run_root().join(&first).join("broker.sock");
    assert!(!sibling_socket.exists(), "a child binds no socket");
    // So one is bound here: reached from outside, and not from the sibling's
    // cell.
    let _listener = UnixListener::bind(&sibling_socket).unwrap();
    assert!(UnixStream::connect(&sibling_socket).is_ok());
    let second = parent.spawned(
        &format!("connect:{}", sibling_socket.display()),
        2,
        Vec::new(),
    );
    let report = parent.wait(&second);
    let shown = answer(&report);
    let unreachable_line = format!("connect:{}=NotFound", sibling_socket.display());
    let second_line = format!("cell={second} steps=2 subagent=1");
    assert!(
        shown.lines().any(|line| line == unreachable_line),
        "a sibling's socket must not be reachable:\n{shown}"
    );
    assert!(shown.lines().any(|line| line == second_line));
    // Its goal reaches the goals store once it has written its report, so
    // the kill can't come before there's anything to keep (#1177).
    until_a_goal_is_kept(&config);
    // The parent kills the hung child: what it wrote before hanging
    // survives the kill.
    let killed = parent.report(SubagentOp::Kill {
        child: first.clone(),
        reason: String::from("taking too long"),
    });
    let ChildOutcome::Killed {
        reason,
        partial,
        partial_hash,
    } = &killed.outcome
    else {
        unreachable!("not killed: {killed:?}");
    };
    assert_eq!(reason, "taking too long");
    let partial = partial.as_deref().unwrap();
    let first_line = format!("cell={first} steps=2 subagent=1");
    assert!(partial.lines().any(|line| line == first_line));
    assert!(partial_hash.is_some());
    assert_eq!(killed.steps_spent, 2);
    // A kill is recorded with the partial result's hash.
    let recorded = events(&config);
    assert!(recorded.iter().any(|event| matches!(
        &event.kind,
        SubagentEvent::Killed { child_id, partial_result_hash, steps_spent: 2, .. }
            if *child_id == first && partial_result_hash == partial_hash
    )));
    assert!(run_dirs(&config).is_empty());
    parent.close();
}

#[test]
fn widening_is_refused_before_anything_is_spent_and_budgets_are_never_refunded() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("ledger");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    // A capability the parent does not hold: refused, no cell started.
    assert_eq!(
        parent.spawn("noconnect", MAX_CHILD_STEPS, vec![goals("goal-close")]),
        SubagentResult::Refused {
            reason: SubagentRefusal::ExceedsGrants
        }
    );
    assert!(run_dirs(&config).is_empty());
    assert_eq!(
        parent.spawn("noconnect", MAX_CHILD_STEPS + 1, Vec::new()),
        SubagentResult::Refused {
            reason: SubagentRefusal::BadBudget
        }
    );
    // Two children take the whole ledger, though each ends at once
    // having spent nothing: allocation is spend.
    for _ in 0..2 {
        let child = parent.spawned("noconnect", MAX_CHILD_STEPS, Vec::new());
        assert_eq!(parent.wait(&child).steps_spent, MAX_CHILD_STEPS);
    }
    assert_eq!(
        parent.spawn("noconnect", 1, Vec::new()),
        SubagentResult::Refused {
            reason: SubagentRefusal::LedgerSpent
        }
    );
    parent.close();
}

#[test]
fn a_child_that_times_out_or_fails_is_a_typed_failure_and_the_parent_carries_on() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("failures");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    let parent = Parent::open(&config, key, Duration::from_secs(3));
    let hung = parent.spawned("hang", 3, Vec::new());
    let report = parent.wait(&hung);
    assert_eq!(
        report.outcome,
        ChildOutcome::Failed {
            failure: ChildFailure::Timeout,
            detail: String::from("the child ran past its time bound"),
        }
    );
    // A child whose report breaks the output bound failed its cell.
    let flooded = parent.spawned("flood:20000", 3, Vec::new());
    assert!(matches!(
        parent.wait(&flooded).outcome,
        ChildOutcome::Failed {
            failure: ChildFailure::CellFailed,
            ..
        }
    ));
    // The parent carries on: its next child runs and reports.
    let next = parent.spawned("envelope:still here", 3, Vec::new());
    let finished = parent.wait(&next);
    assert_eq!(finished.steps_spent, 2);
    assert!(matches!(
        &finished.outcome,
        ChildOutcome::Finished { verdict: ChildVerdict::Ok, answer, .. } if answer == "still here"
    ));
    let recorded = events(&config);
    assert!(recorded.iter().any(|event| matches!(
        &event.kind,
        SubagentEvent::Failed { child_id, failure: ChildFailure::Timeout, steps_spent: 3, .. }
            if *child_id == hung
    )));
    parent.close();
}

/// A child's answer holding a secret its grants reach is withheld whole,
/// checked against what's kept as it ends, not as it started (#1294). With
/// no keeper, as here, its gate looks for the names its own grants reach
/// (an egress destination's credential); with one, for the keeper's scan
/// set, which `keeper.rs` tests.
#[test]
fn an_answer_that_would_expose_a_secret_never_reaches_the_parent() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("withheld");
    let config = config(&base);
    // The test keeps the key's bytes to keep the secret itself while
    // children run: no child can store one.
    let bytes = fresh_key_bytes();
    let key = MasterKey::from_bytes(bytes);
    seed(&config, &key);
    // Goals are opened with the keys a broker publishes as it starts.
    hatchling_broker::held_keys::publish(Box::new(MasterKey::generate().unwrap()));
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    // While the vault keeps no such secret, the same words reach the
    // parent: the gate withholds for the secret, not for their shape.
    let told = parent.spawned("leak", 2, vec![egress(KEYED)]);
    let report = parent.wait(&told);
    assert!(
        answer(&report).contains(&format!("leak={TOLD}")),
        "{report:?}"
    );
    // No child can read a secret, but one can be told one kept under a
    // name its grants reach. These two are running before it's kept:
    // what's looked for is read again as each ends.
    let waited = parent.spawned("leak", 2, vec![egress(KEYED)]);
    let early = parent.spawned(
        "leak hang:goal-create",
        2,
        vec![egress(KEYED), goals("goal-create")],
    );
    // It keeps a goal once its words are written.
    until_a_goal_is_kept(&config);
    SealedVault::open(&config.vault.root, &MasterKey::from_bytes(bytes))
        .unwrap()
        .store(
            &"egress-api-example-com-443".parse().unwrap(),
            &Secret::new(TOLD.as_bytes().to_vec()).unwrap(),
        )
        .unwrap();
    // What's looked for as a child ends is the session's: a child granted
    // only where no secret is kept is checked for the parent's too.
    let keyless = parent.spawned("leak", 2, vec![egress(KEYLESS)]);
    let report = parent.wait(&keyless);
    assert_eq!(answer(&report), hatchling_broker::WITHHELD);
    let child = parent.spawned("leak", 2, vec![egress(KEYED)]);
    let report = parent.wait(&child);
    assert_eq!(answer(&report), hatchling_broker::WITHHELD);
    let report = parent.wait(&waited);
    assert_eq!(answer(&report), hatchling_broker::WITHHELD);
    let killed = parent.report(SubagentOp::Kill {
        child: early,
        reason: String::from("it said the-value-this-run-was-told"),
    });
    let ChildOutcome::Killed {
        reason, partial, ..
    } = &killed.outcome
    else {
        unreachable!("not killed: {killed:?}");
    };
    assert_eq!(reason, hatchling_broker::WITHHELD);
    assert_eq!(partial.as_deref(), Some(hatchling_broker::WITHHELD));
    assert!(events(&config).iter().any(|event| matches!(
        &event.kind,
        SubagentEvent::Killed { reason, .. } if reason == hatchling_broker::WITHHELD
    )));
    // The hash of what it really returned is still on the record.
    let ChildOutcome::Finished { result_hash, .. } = &report.outcome else {
        unreachable!();
    };
    assert!(events(&config).iter().any(|event| matches!(
        &event.kind,
        SubagentEvent::Finished { result_hash: recorded, .. } if recorded == result_hash
    )));
    parent.close();
}

/// A child caught sending a held secret ends its whole tree. Its parent,
/// which did nothing, finds its session over, and a sibling, still running,
/// is reaped with it.
#[test]
fn a_child_that_sends_a_held_secret_ends_the_whole_tree() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("held");
    let mut config = config(&base);
    config.web.enabled = true;
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    SealedVault::open(&config.vault.root, &key)
        .unwrap()
        .store(
            &"mail-work".parse().unwrap(),
            &Secret::new(HELD.as_bytes().to_vec()).unwrap(),
        )
        .unwrap();
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    let sibling = parent.spawned("hang", 1, Vec::new());
    let _guessing = parent.spawned(&format!("fetch:https://a.example/?k={HELD}"), 1, Vec::new());
    let deadline = Instant::now() + RUN_DEADLINE;
    while !hatchling_broker::vault_access::read_log(&config.vault.root)
        .unwrap()
        .0
        .iter()
        .any(|access| access.found == Some(true))
    {
        assert!(Instant::now() < deadline, "the child never tried");
        std::thread::sleep(Duration::from_millis(20));
    }
    let wait = SessionRequest::Subagent(SubagentOp::Wait { child: sibling });
    write_frame(&parent.client, &serde_json::to_vec(&wait).unwrap()).unwrap();
    // It's in the log a moment before the run is ended. What's asked in that
    // moment is answered, and it's the last; what's asked later isn't read.
    let mut last = read_frame_or_eof(&parent.client);
    if matches!(last, Ok(Some(_))) {
        last = read_frame_or_eof(&parent.client);
    }
    assert!(
        matches!(last, Ok(None)),
        "the parent's session is over, and answers nothing more"
    );
    let _ = parent.close();
    assert!(run_dirs(&config).is_empty(), "no child outlives the tree");
}

#[test]
fn when_the_parent_goes_away_its_children_are_reaped_and_recorded() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("orphans");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    // Goals are opened with the keys a broker publishes as it starts.
    hatchling_broker::held_keys::publish(Box::new(MasterKey::generate().unwrap()));
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    let first = parent.spawned("hang", 2, Vec::new());
    let second = parent.spawned("hang:goal-create", 2, vec![goals("goal-create")]);
    until_a_goal_is_kept(&config);
    // The session ends with both running, well inside their own bound.
    // (A child killed before it wrote anything leaves no partial result:
    // the siblings test covers a partial result surviving a kill.)
    assert!(parent.close() < RUN_DEADLINE);
    assert!(run_dirs(&config).is_empty(), "no child outlives its parent");
    let recorded = events(&config);
    for child in [&first, &second] {
        assert!(recorded.iter().any(|event| matches!(
            &event.kind,
            SubagentEvent::Killed { child_id, reason, .. }
                if child_id == child && reason == ORPHANED
        )));
    }
    // No one is given what they wrote, so the session's secrets aren't
    // read to check it: the parent's egress grant names one, and no child's
    // does.
    let accesses = hatchling_broker::vault_access::read_log(&config.vault.root)
        .unwrap()
        .0;
    assert!(
        !accesses.iter().any(|access| access
            .names
            .iter()
            .any(|name| name == "egress-api-example-com-443")),
        "{accesses:?}"
    );
}

#[test]
fn every_lifecycle_event_matches_the_contract() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("events");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    let parent = Parent::open(&config, key, RUN_DEADLINE);
    let task = "envelope:done";
    let child = parent.spawned(task, 3, vec![goals("goal-create")]);
    let report = parent.wait(&child);
    parent.close();
    let recorded = events(&config);
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    let run_id = recorded.first().unwrap().run_id.clone();
    assert!(recorded.iter().all(|event| event.run_id == run_id));
    let ids: BTreeSet<&str> = recorded.iter().map(|e| e.event_id.as_str()).collect();
    assert_eq!(ids.len(), 2, "event ids are unique");
    assert!(
        recorded
            .iter()
            .all(|event| event.ts.parse::<hatchling_scheduler::Timestamp>().is_ok())
    );
    let ChildOutcome::Finished { result_hash, .. } = &report.outcome else {
        unreachable!();
    };
    assert_eq!(
        recorded.iter().map(|e| e.kind.clone()).collect::<Vec<_>>(),
        [
            SubagentEvent::Spawned {
                child_id: child.clone(),
                parent_run_id: run_id,
                task_brief_hash: sha(task.as_bytes()),
                budget_steps: 3,
                capabilities: vec![String::from("goals:goal-create")],
                depth: 1,
            },
            SubagentEvent::Finished {
                child_id: child,
                result_hash: result_hash.clone(),
                steps_spent: 2,
                verdict: ChildVerdict::Ok,
            },
        ]
    );
    // When the parent's session ends, its trail says it used the subagent
    // tool, as the broker served it: never failed or refused here.
    let deadline = Instant::now() + Duration::from_secs(10);
    let parents = loop {
        let parents: Vec<ActivityEvent> = summaries(&config)
            .into_iter()
            .filter(|event| event.run_id == recorded.first().unwrap().run_id)
            .collect();
        if !parents.is_empty() || Instant::now() > deadline {
            break parents;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let [parent_summary] = parents.as_slice() else {
        unreachable!("one summary for the parent: {parents:?}");
    };
    let SubagentEvent::RunSummary { tools, .. } = &parent_summary.kind else {
        unreachable!("{parent_summary:?}");
    };
    let [subagent] = tools.as_slice() else {
        unreachable!("only the subagent tool: {tools:?}");
    };
    assert_eq!(subagent.tool, hatchling_core::ToolUse::Subagent);
    assert!(subagent.done >= 1, "{subagent:?}");
    assert_eq!((subagent.refused, subagent.failed), (0, 0), "{subagent:?}");
    // The log is the owner's alone.
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(config.scheduler.activity_log())
            .unwrap()
            .permissions(),
    );
    assert_eq!(mode & 0o777, 0o600);
}

/// A scripted parent model: spawn a child with `task` and `budget`, take
/// its report, then answer with what the child said.
struct Delegating {
    task: String,
    budget: u32,
}

impl hatchling_loop::Model for Delegating {
    fn next_action(
        &self,
        messages: &[hatchling_loop::Message],
        _tools: &[hatchling_loop::ToolDescription],
    ) -> Result<hatchling_loop::ModelAction, hatchling_loop::Error> {
        let results: Vec<&Value> = messages
            .iter()
            .filter_map(|message| {
                if let hatchling_loop::Message::ToolUse { results, .. } = message {
                    results.first()
                } else {
                    None
                }
            })
            .filter_map(|output| match output {
                hatchling_loop::ToolOutput::Ok(value) => Some(value),
                hatchling_loop::ToolOutput::Err(_) => None,
            })
            .collect();
        let call = |name: &str, arguments: Value| {
            hatchling_loop::ModelAction::ToolCalls(vec![hatchling_loop::ToolCall {
                name: name.to_owned(),
                arguments,
            }])
        };
        Ok(match results.as_slice() {
            [] => call(
                "spawn_subagent",
                json!({"task": self.task, "budget": self.budget}),
            ),
            [spawned] => call(
                "subagent_result",
                json!({"child": spawned.get("child").unwrap()}),
            ),
            [.., report] => hatchling_loop::ModelAction::Text(format!(
                "the child said: {}",
                report
                    .pointer("/outcome/answer")
                    .and_then(Value::as_str)
                    .unwrap_or("nothing")
            )),
        })
    }
}

/// A real agent cell's session: the agent library connects over a
/// socket path to the real session code.
fn agent_parent(
    config: &Config,
    key: MasterKey,
    base: &Path,
) -> (
    hatchling_agent::Cell<hatchling_agent::Ready>,
    JoinHandle<()>,
) {
    let socket = base.join("parent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    common::hand_to_agent(&socket).unwrap();
    let session_config = config.clone();
    let runs = env(config, RUN_DEADLINE);
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = serve_connection_with_runs(
            &stream,
            &session_config,
            &key,
            &Skills::default(),
            None,
            Some(runs),
        );
    });
    let agent = hatchling_agent::Config {
        cell_id: "cell-parent".parse().unwrap(),
        // As root, the test's process isn't the agent's user: the agent
        // gets a connection made as that user, as a connected cell does.
        broker: if hatchling_sys::euid() == 0 {
            use std::os::fd::{AsFd as _, IntoRawFd as _};
            // Handed over as a cell's launcher hands it: kept across exec,
            // the only kind a process adopts (#704).
            let connection = common::connect_as_agent(&socket).unwrap();
            hatchling_sys::keep_across_exec(connection.as_fd()).unwrap();
            hatchling_agent::BrokerAddress::Connection(connection.into_raw_fd())
        } else {
            hatchling_agent::BrokerAddress::Socket(socket.to_string_lossy().parse().unwrap())
        },
        broker_uid: PeerUid::from_kernel(hatchling_sys::euid()),
        log_level: LogLevel::Error,
        model_endpoint: None,
        model_name: None,
        model_max_steps: 10,
        model_context_window: None,
        model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
        model_api: hatchling_core::ModelApi::ChatCompletions,
        model_probed: None,
        run_subagent: false,
        run_chat: false,
        run_apart: hatchling_agent::Apart::default(),
        run_history: Vec::new(),
        run_earlier: Vec::new(),
        run_now: None,
        run_records: Vec::new(),
        run_schedules_said: Vec::new(),
        run_builders: std::collections::BTreeMap::new(),
        run_tools: None,
        run_deadline: None,
        run_token_budget: None,
        run_cached_share: hatchling_core::CachedShare::FULL,
    };
    let cell = hatchling_agent::Cell::new(agent)
        .check_preconditions()
        .unwrap()
        .connect_broker()
        .unwrap()
        .authorize()
        .unwrap()
        .handshake()
        .unwrap();
    (cell, server)
}

#[test]
fn a_parent_agent_delegates_through_its_tools_and_gets_the_childs_answer() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("agent");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    let (cell, server) = agent_parent(&config, key, &base);
    let model = Delegating {
        task: String::from("envelope:the build is green"),
        budget: 3,
    };
    let result = cell
        .run_loop(
            hatchling_agent::PromptKind::Chat,
            &model,
            String::from("check the build"),
            hatchling_loop::LoopBudget { max_steps: 10 },
        )
        .unwrap();
    assert_eq!(result.answer, "the child said: the build is green");
    assert_eq!(result.steps, 3);
    drop(cell);
    join_within(server);
    let recorded = events(&config);
    assert!(matches!(
        recorded.as_slice(),
        [
            ActivityEvent {
                kind: SubagentEvent::Spawned {
                    budget_steps: 3,
                    ..
                },
                ..
            },
            ActivityEvent {
                kind: SubagentEvent::Finished { steps_spent: 2, .. },
                ..
            },
        ]
    ));
}

#[test]
fn a_parent_that_spends_its_budget_on_a_child_ends_and_its_child_is_reaped() {
    if !guard_cell_available().unwrap() {
        return;
    }
    let base = base("exhaust");
    let config = config(&base);
    let key = MasterKey::generate().unwrap();
    seed(&config, &key);
    let (cell, server) = agent_parent(&config, key, &base);
    // Four steps: one turn to spawn, three to the child. Nothing is left
    // for a second turn, so the parent ends there, and its child with it.
    let model = Delegating {
        task: String::from("hang"),
        budget: 3,
    };
    let started = Instant::now();
    let error = cell
        .run_loop(
            hatchling_agent::PromptKind::Chat,
            &model,
            String::from("delegate"),
            hatchling_loop::LoopBudget { max_steps: 4 },
        )
        .unwrap_err();
    assert!(
        matches!(error, hatchling_loop::Error::BudgetExhausted { steps: 1 }),
        "{error:?}"
    );
    assert!(
        started.elapsed() < RUN_DEADLINE,
        "the child was killed, not waited for"
    );
    assert!(run_dirs(&config).is_empty(), "no child outlives its parent");
    drop(cell);
    join_within(server);
    assert!(events(&config).iter().any(|event| matches!(
        &event.kind,
        SubagentEvent::Killed { reason, steps_spent: 3, .. } if reason == ORPHANED
    )));
}
