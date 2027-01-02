//! Subagent delegation: the broker side.
//!
//! A parent session asks for a child with [`SubagentOp::Spawn`]. The
//! broker, never the parent, decides everything that bounds it:
//!
//! - **Depth.** A child's session is served with its depth recorded, and
//!   a session at [`MAX_DEPTH`] refuses every spawn. Structural, not a
//!   suggestion: see the threat note in [`hatchling_core::subagent`].
//! - **Narrowing.** The child's grants are exactly the capabilities asked
//!   for, and each must be one the parent holds; a request for anything
//!   else is refused before a cell exists.
//! - **Budget.** Steps are drawn from the parent session's [`Ledger`],
//!   which only fills: an allocation is spent whether the child uses it
//!   or not, so serial children cannot launder budget. The child's own
//!   loop is bounded by its allocation, set by the broker.
//! - **Isolation.** The child runs in its own run cell with its own
//!   socket and a session scoped to its grants, the cell the scheduler's
//!   runs use ([`CellLauncher`]): never the parent's cell, never a bare
//!   process.
//! - **The report.** The parent gets a typed [`ChildReport`], never the
//!   child's tool stream. An answer that would expose a secret the
//!   child's grants reach, or the session's, is withheld whole, and so is
//!   the reason a kill gives: the secrets are read again as the child ends.
//! - **Accountability.** The brief's hash and the result's hash are both
//!   recorded in the activity log, so data a parent smuggles through its
//!   own child leaves a trail.
//! - **Kills and orphans.** A kill records the child's partial result
//!   when there is one. When the parent's session ends, every child
//!   still running is killed and recorded the same way: no child
//!   outlives its parent.
//! - **A held secret ends the tree.** Parent and children share one
//!   [`HeldHit`]: an agent in any of them caught sending a secret out ends
//!   them all, each cell killed as the hit is recorded.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::thread::Scope;
use std::time::{Duration, Instant};

use hatchling_artifact::SecretSet;
use hatchling_artifact::request::sha256_hex;
use hatchling_core::subagent::{
    MAX_BRIEF_BYTES, MAX_CHILD_STEPS, MAX_CHILDREN, MAX_DEPTH, MAX_LEDGER_STEPS, MAX_REASON_BYTES,
    ORPHANED,
};
use hatchling_core::{
    ActivityEvent, ChildEnvelope, ChildFailure, ChildOutcome, ChildReport, ChildVerdict,
    ScheduleGrant, SocketPath, SubagentEvent, SubagentOp, SubagentRefusal, SubagentResult,
    grant_label,
};
use hatchling_scheduler::{RunRequest, Timestamp};
use hatchling_vault::OpensStores;

use crate::cell::ScheduledRun;
use crate::held_check::HeldHit;
use crate::run_launcher::{CellRun, RunEnd, captured};
use crate::{CellLauncher, Config, RunEnv, SchedulerConfig, held_grants};

/// What a child's withheld words read as, or its parent's about it.
pub const WITHHELD: &str = "[withheld: this would expose a secret Hatchling keeps]";

/// What they read as when they can't be checked for one.
const UNCHECKED: &str = "[withheld: Hatchling couldn't check this for secrets]";

/// How often a wait checks on its child.
const WAIT_POLL: Duration = Duration::from_millis(50);

/// How far past a child's own time bound a wait still waits for the
/// bound to be enforced before it kills the child itself.
pub const WAIT_GRACE: Duration = Duration::from_secs(5);

/// A parent session's subagent ledger: steps and children allocated.
/// It only fills. Allocation is spend: nothing is refunded when a child
/// ends early, fails, or is killed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Ledger {
    steps: u32,
    children: u32,
}

impl Ledger {
    /// Spends `budget` steps on one more child, or refuses: a budget of
    /// zero or over [`MAX_CHILD_STEPS`] is bad; one the ledger cannot
    /// cover, or a child past [`MAX_CHILDREN`], finds the ledger spent.
    ///
    /// # Errors
    ///
    /// [`SubagentRefusal::BadBudget`] or [`SubagentRefusal::LedgerSpent`].
    pub fn spend(&mut self, budget: u32) -> Result<(), SubagentRefusal> {
        if budget == 0 || budget > MAX_CHILD_STEPS {
            return Err(SubagentRefusal::BadBudget);
        }
        let steps = self
            .steps
            .checked_add(budget)
            .filter(|steps| *steps <= MAX_LEDGER_STEPS)
            .ok_or(SubagentRefusal::LedgerSpent)?;
        if self.children >= MAX_CHILDREN {
            return Err(SubagentRefusal::LedgerSpent);
        }
        self.steps = steps;
        self.children += 1;
        Ok(())
    }

    /// Steps spent so far.
    #[must_use]
    pub const fn steps(&self) -> u32 {
        self.steps
    }

    /// Children spawned so far.
    #[must_use]
    pub const fn children(&self) -> u32 {
        self.children
    }
}

/// Checks a spawn against the parent's session before anything is
/// spent: the depth bound, the brief, and narrowing.
///
/// # Errors
///
/// [`SubagentRefusal::TooDeep`] in a session at [`MAX_DEPTH`],
/// [`SubagentRefusal::BadTask`] for an empty or oversized brief, and
/// [`SubagentRefusal::ExceedsGrants`] for any capability the parent does
/// not hold.
pub fn check_spawn(
    config: &Config,
    task: &str,
    capabilities: &[ScheduleGrant],
) -> Result<(), SubagentRefusal> {
    if config.scheduler.subagent_depth >= MAX_DEPTH {
        return Err(SubagentRefusal::TooDeep);
    }
    if task.trim().is_empty() || task.len() > MAX_BRIEF_BYTES {
        return Err(SubagentRefusal::BadTask);
    }
    let held = held_grants(config);
    if capabilities.iter().any(|grant| !held.contains(grant)) {
        return Err(SubagentRefusal::ExceedsGrants);
    }
    Ok(())
}

/// The configuration a child's session is served under: `parent`
/// narrowed to `capabilities` by the scheduled-run scoping, with no
/// scheduler surface but its depth, one deeper than its parent's.
#[must_use]
pub fn child_config(
    parent: &Config,
    capabilities: &[ScheduleGrant],
    token: &str,
    socket: SocketPath,
) -> Config {
    let model = crate::model_choice::server(&parent.scheduler);
    child_config_with(parent, capabilities, &model, token, socket)
}

/// [`child_config`], for a child that calls `model`: as its spawn
/// resolved it, once, for its cell and its session both.
fn child_config_with(
    parent: &Config,
    capabilities: &[ScheduleGrant],
    model: &crate::model_choice::Server,
    token: &str,
    socket: SocketPath,
) -> Config {
    let request = RunRequest {
        schedule_id: token.to_owned(),
        task: String::new(),
        grants: capabilities.to_vec(),
        due: Timestamp::UNIX_EPOCH,
        missed: false,
        channel: String::new(),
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
    // What of its chat's its parent has, it has: the parent's own memory
    // comes with `parent`, and isn't worked out again (WO-082).
    let as_parent = (model, &crate::chat_reach::Reach::Shared);
    let mut child =
        crate::run_launcher::scoped_config_with(parent, &request, as_parent, token, socket);
    child.scheduler = SchedulerConfig {
        // The model it calls: its session asks that server for no other.
        model_endpoint: model.endpoint.clone(),
        model_name: model.name.clone(),
        // How hard its model thinks: as its parent's run was told, or, in a
        // session where scheduling is on, as the owner chose (WO-063).
        model_reasoning: model.reasoning,
        // And the API its server speaks, which the server it's on decides
        // (WO-066).
        model_api: model.api,
        subagent_depth: parent.scheduler.subagent_depth.saturating_add(1),
        // What it does is noted with its parent's run, in that run's chat
        // (WO-078).
        side_chat: parent.scheduler.side_chat.clone(),
        // What it asks the owner is asked where its parent asks (#1494).
        asked_in: parent.scheduler.asked_in.clone(),
        asked_apart: parent.scheduler.asked_apart,
        // It reads none of them, and its cards say what its parent reads,
        // which tells it things (#1494).
        uses: parent.scheduler.uses.clone(),
        used_others: parent.scheduler.used_others,
        // A child's model calls are the owner's usage too.
        usage: parent.scheduler.usage.clone(),
        // A child is a run with nobody there (WO-051).
        run_tokens: Some(crate::run_launcher::RUN_TOKENS),
        ..SchedulerConfig::disabled()
    };
    child
}

/// What `read` gives, tried once more when it fails: what failed it can be
/// another session's request.
fn tried_twice<T, E>(read: impl Fn() -> Result<T, E>) -> Result<T, E> {
    read().or_else(|_| read())
}

/// What a child's words, and its parent's about it, are checked against:
/// the secrets its grants reached as it was spawned, then the session's as
/// it ended, read when there's first a text to check.
pub(crate) struct Words<'a> {
    spawned: &'a SecretSet,
    read: &'a dyn Fn() -> Option<SecretSet>,
    now: OnceCell<Option<SecretSet>>,
}

impl<'a> Words<'a> {
    const fn new(spawned: &'a SecretSet, read: &'a dyn Fn() -> Option<SecretSet>) -> Self {
        Self {
            spawned,
            read,
            now: OnceCell::new(),
        }
    }

    /// `text`, or what it reads as if it would expose a secret
    /// ([`WITHHELD`]) or can't be checked for one ([`UNCHECKED`]).
    fn checked(&self, text: String) -> String {
        if text.is_empty() {
            return text;
        }
        if self.spawned.exposed_in(text.as_bytes()) {
            return String::from(WITHHELD);
        }
        match self.now.get_or_init(self.read) {
            None => String::from(UNCHECKED),
            Some(now) if now.exposed_in(text.as_bytes()) => String::from(WITHHELD),
            Some(_) => text,
        }
    }
}

/// The steps a child spent and how it ended, from how its cell ended.
///
/// A clean exit carries the child's envelope: its answer and steps
/// (never more than its budget), or its typed failure. Output that is
/// not an envelope is the answer itself, its steps unknown, so the whole
/// budget counts. Anything else is a failure: a timeout, or a cell that
/// failed or ended without a readable report, again at the whole budget.
#[must_use]
pub(crate) fn outcome_of(end: RunEnd, budget: u32, words: &Words<'_>) -> (u32, ChildOutcome) {
    let failed = |failure: ChildFailure, detail: &str| ChildOutcome::Failed {
        failure,
        detail: detail.to_owned(),
    };
    match end {
        RunEnd::Exited {
            code: 0, output, ..
        } => {
            let result_hash = sha256_hex(&output);
            let Ok(text) = captured(output) else {
                return (
                    budget,
                    failed(ChildFailure::CellFailed, "the child's report is unreadable"),
                );
            };
            match serde_json::from_str::<ChildEnvelope>(&text) {
                Ok(ChildEnvelope::Done {
                    verdict,
                    answer,
                    steps,
                }) => (
                    steps.min(budget),
                    ChildOutcome::Finished {
                        verdict,
                        answer: words.checked(answer),
                        result_hash,
                    },
                ),
                Ok(ChildEnvelope::Failed { failure, steps }) => (
                    steps.min(budget),
                    failed(failure, "the child ended without an answer"),
                ),
                Err(_) => (
                    budget,
                    ChildOutcome::Finished {
                        verdict: ChildVerdict::Ok,
                        answer: words.checked(text),
                        result_hash,
                    },
                ),
            }
        }
        RunEnd::Exited { code, .. } => (
            budget,
            failed(
                ChildFailure::CellFailed,
                &format!("the child's cell exited {code}"),
            ),
        ),
        RunEnd::OutOfMemory => (
            budget,
            failed(
                ChildFailure::CellFailed,
                "the child ran out of memory and was stopped: give it something smaller, or run fewer at once",
            ),
        ),
        RunEnd::TimedOut => (
            budget,
            failed(ChildFailure::Timeout, "the child ran past its time bound"),
        ),
        RunEnd::Stopped(_) => (
            budget,
            failed(
                ChildFailure::CellFailed,
                "the run was stopped: an agent in it tried to send a held secret",
            ),
        ),
        RunEnd::OwnerStopped => (
            budget,
            failed(ChildFailure::CellFailed, "the run was stopped by its owner"),
        ),
        RunEnd::Paused => (
            budget,
            failed(
                ChildFailure::CellFailed,
                "the run was stopped by its owner's pause",
            ),
        ),
        RunEnd::Failed(_) => (
            budget,
            failed(
                ChildFailure::CellFailed,
                "the child's cell could not be waited on",
            ),
        ),
    }
}

/// What a killed child leaves: its partial result (withheld if it would
/// expose a secret, absent if unreadable) and that result's hash, which
/// exists whenever the child wrote anything at all.
#[must_use]
pub(crate) fn partial_of(output: Vec<u8>, words: &Words<'_>) -> (Option<String>, Option<String>) {
    if output.is_empty() {
        return (None, None);
    }
    let hash = sha256_hex(&output);
    let partial = captured(output)
        .ok()
        .filter(|text| !text.is_empty())
        .map(|text| words.checked(text));
    (partial, Some(hash))
}

/// Where a parent session's activity events go: the activity log (one
/// JSON event per line, owner-only) and the broker's log.
#[derive(Debug)]
struct Activity {
    log: Option<PathBuf>,
    run_id: String,
    sequence: u64,
}

impl Activity {
    fn emit(&mut self, kind: SubagentEvent) {
        self.sequence += 1;
        let event = ActivityEvent {
            event_id: format!("{}:{}", self.run_id, self.sequence),
            ts: Timestamp::now().to_string(),
            run_id: self.run_id.clone(),
            kind,
        };
        record(self.log.as_deref(), &event, "subagent");
    }
}

/// Records `event`, of the kind `what`, in the broker's log, and in the
/// activity log `log` when there is one: a JSON event per line,
/// owner-only.
pub(crate) fn record(log: Option<&std::path::Path>, event: &ActivityEvent, what: &str) {
    let Ok(line) = serde_json::to_string(event) else {
        return;
    };
    tracing::info!(target: "activity", event = %line, what, "activity");
    if let Some(log) = log {
        if let Err(error) = crate::audit_log::append(log, &line) {
            tracing::warn!(%error, "cannot append to the activity log");
        }
    }
}

/// One child in flight.
struct Child<'scope> {
    run: CellRun<'scope>,
    budget: u32,
    /// The secrets its grants reached as it was spawned.
    secrets: SecretSet,
}

/// A parent session's children: its launcher, ledger, children in
/// flight, and activity record. Dropping it kills every child still
/// running (the orphan rule).
pub struct Subagents<'scope, 'env> {
    config: &'env Config,
    key: &'env dyn OpensStores,
    launcher: Option<CellLauncher<'scope, 'env>>,
    wait_bound: Duration,
    ledger: Ledger,
    children: BTreeMap<String, Child<'scope>>,
    activity: Activity,
    /// What ends the parent's run, which its children share.
    hit: HeldHit,
}

impl std::fmt::Debug for Subagents<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subagents")
            .field("ledger", &self.ledger)
            .field("children", &self.children.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl<'scope, 'env> Subagents<'scope, 'env> {
    /// The children of the session `run_id`, started on `scope` through
    /// `env` (none: children cannot start), recording activity in the
    /// scheduler's activity log.
    #[must_use]
    pub fn new(
        scope: &'scope Scope<'scope, 'env>,
        config: &'env Config,
        key: &'env dyn OpensStores,
        env: Option<RunEnv>,
        run_id: String,
    ) -> Self {
        Self {
            config,
            key,
            wait_bound: env
                .as_ref()
                .map_or(WAIT_GRACE, |env| env.timeout.saturating_add(WAIT_GRACE)),
            launcher: env.map(|env| CellLauncher::new(scope, config, key, env)),
            ledger: Ledger::default(),
            children: BTreeMap::new(),
            activity: Activity {
                // A run's session too: its own scheduling is off, and its
                // activity goes to the store's log through its follow-up.
                log: crate::run_trail::activity_log(config),
                run_id,
                sequence: 0,
            },
            hit: HeldHit::default(),
        }
    }

    /// These children, in the run `hit` ends.
    #[must_use]
    pub fn in_run(mut self, hit: HeldHit) -> Self {
        self.hit = hit;
        self
    }

    /// The ledger, as it stands.
    #[must_use]
    pub const fn ledger(&self) -> Ledger {
        self.ledger
    }

    /// Handles one op from the parent.
    pub fn handle(&mut self, op: &SubagentOp) -> SubagentResult {
        let result = match op {
            SubagentOp::Spawn {
                task,
                budget,
                capabilities,
            } => self.spawn(task, *budget, capabilities),
            SubagentOp::Wait { child } => self.wait(child),
            SubagentOp::Kill { child, reason } => self.kill(child, reason),
        };
        result.unwrap_or_else(|reason| SubagentResult::Refused { reason })
    }

    fn spawn(
        &mut self,
        task: &str,
        budget: u32,
        capabilities: &[ScheduleGrant],
    ) -> Result<SubagentResult, SubagentRefusal> {
        check_spawn(self.config, task, capabilities)?;
        let Some(launcher) = &self.launcher else {
            return Err(SubagentRefusal::Unavailable);
        };
        // The secrets the child's grants reach, for withholding its
        // answer: known before anything is spent, or nothing starts.
        // Its model, read once, for its cell, its session and this scope.
        let model = crate::run_launcher::run_model(&self.config.scheduler);
        let scope = child_config_with(
            self.config,
            capabilities,
            &model.0,
            "scope",
            self.config.socket.clone(),
        );
        let Ok(secrets) = crate::held_secrets(&scope, self.key) else {
            return Ok(SubagentResult::SubagentError);
        };
        self.ledger.spend(budget)?;
        let depth = self.config.scheduler.subagent_depth.saturating_add(1);
        let server = model.0.clone();
        let run = child_run_with(self.config, task, budget, capabilities, model);
        let config = self.config;
        let started = launcher.launch_cell("subagent", run, self.hit.clone(), |token, socket| {
            child_config_with(config, capabilities, &server, token, socket)
        });
        let run = match started {
            Ok(run) => run,
            Err(error) => {
                tracing::warn!(%error, "a subagent could not start");
                return Ok(SubagentResult::SubagentError);
            }
        };
        let child = run.token().to_owned();
        let brief_hash = sha256_hex(task.as_bytes());
        self.activity.emit(SubagentEvent::Spawned {
            child_id: child.clone(),
            parent_run_id: self.activity.run_id.clone(),
            task_brief_hash: brief_hash.clone(),
            budget_steps: u64::from(budget),
            capabilities: capabilities.iter().map(grant_label).collect(),
            depth,
        });
        self.children.insert(
            child.clone(),
            Child {
                run,
                budget,
                secrets,
            },
        );
        Ok(SubagentResult::Spawned {
            child,
            brief_hash,
            budget,
            capabilities: capabilities.to_vec(),
        })
    }

    /// The session's secrets, read now: a child runs for a while, and one
    /// may have been kept since it was spawned. None: they can't be read.
    fn secrets_now(&self) -> Option<SecretSet> {
        tried_twice(|| crate::held_secrets(self.config, self.key))
            .inspect_err(|error| tracing::warn!(%error, "a subagent's words are withheld"))
            .ok()
    }

    fn wait(&mut self, child: &str) -> Result<SubagentResult, SubagentRefusal> {
        let mut entry = self
            .children
            .remove(child)
            .ok_or(SubagentRefusal::UnknownChild)?;
        // A child's run enforces its own time bound; past it and a grace,
        // the wait enforces it too, so no wait outlasts its child's bound.
        let deadline = Instant::now() + self.wait_bound;
        let end = loop {
            if let Some(end) = entry.run.poll_end() {
                break end;
            }
            if Instant::now() >= deadline {
                let _ = entry.run.kill();
                break RunEnd::TimedOut;
            }
            std::thread::sleep(WAIT_POLL);
        };
        let (steps_spent, outcome) = {
            let read = || self.secrets_now();
            outcome_of(end, entry.budget, &Words::new(&entry.secrets, &read))
        };
        self.record(child, steps_spent, &outcome);
        Ok(SubagentResult::Report(ChildReport {
            child: child.to_owned(),
            steps_spent,
            outcome,
        }))
    }

    fn kill(&mut self, child: &str, reason: &str) -> Result<SubagentResult, SubagentRefusal> {
        if reason.len() > MAX_REASON_BYTES {
            return Err(SubagentRefusal::BadTask);
        }
        let entry = self
            .children
            .remove(child)
            .ok_or(SubagentRefusal::UnknownChild)?;
        Ok(SubagentResult::Report(self.killed(
            child,
            entry,
            Some(reason),
        )))
    }

    /// Kills `entry` and records it: its partial result survives it.
    /// `reason` is the parent's own words for it, or none when the
    /// parent's run ended.
    fn killed(
        &mut self,
        child: &str,
        mut entry: Child<'scope>,
        reason: Option<&str>,
    ) -> ChildReport {
        let output = entry.run.kill();
        // A parent that's gone is given no report, and the log takes a
        // partial result's hash alone: nothing is read for it.
        let read = || reason.and_then(|_| self.secrets_now());
        let words = Words::new(&entry.secrets, &read);
        let (partial, partial_hash) = partial_of(output, &words);
        let outcome = ChildOutcome::Killed {
            reason: reason.map_or_else(
                || ORPHANED.to_owned(),
                |reason| words.checked(reason.to_owned()),
            ),
            partial,
            partial_hash,
        };
        self.record(child, entry.budget, &outcome);
        ChildReport {
            child: child.to_owned(),
            steps_spent: entry.budget,
            outcome,
        }
    }

    /// Records how a child ended in the activity log, next to the brief
    /// hash its spawn recorded.
    fn record(&mut self, child: &str, steps_spent: u32, outcome: &ChildOutcome) {
        let child_id = child.to_owned();
        let steps_spent = u64::from(steps_spent);
        self.activity.emit(match outcome {
            ChildOutcome::Finished {
                verdict,
                result_hash,
                ..
            } => SubagentEvent::Finished {
                child_id,
                result_hash: result_hash.clone(),
                steps_spent,
                verdict: *verdict,
            },
            ChildOutcome::Killed {
                reason,
                partial_hash,
                ..
            } => SubagentEvent::Killed {
                child_id,
                reason: reason.clone(),
                partial_result_hash: partial_hash.clone(),
                steps_spent,
            },
            ChildOutcome::Failed { failure, detail } => SubagentEvent::Failed {
                child_id,
                failure: *failure,
                detail: detail.clone(),
                steps_spent,
            },
        });
    }
}

impl Drop for Subagents<'_, '_> {
    fn drop(&mut self) {
        // The orphan rule: no child outlives its parent.
        let children = std::mem::take(&mut self.children);
        for (child, entry) in children {
            let _ = self.killed(&child, entry, None);
        }
    }
}

/// A subagent's run under `config`, the session that asks for it: its
/// `task`, its step `budget` and its `capabilities`. Its model is the one
/// any run started now calls (`run_launcher::run_model`): the server in
/// use, its model, and how hard the owner chose it to think (WO-063, #921).
#[cfg(test)]
fn child_run(
    config: &Config,
    task: &str,
    budget: u32,
    capabilities: &[ScheduleGrant],
) -> ScheduledRun {
    let model = crate::run_launcher::run_model(&config.scheduler);
    child_run_with(config, task, budget, capabilities, model)
}

/// [`child_run`], calling `model`, as its spawn resolved it.
fn child_run_with(
    config: &Config,
    task: &str,
    budget: u32,
    capabilities: &[ScheduleGrant],
    (model, model_probed): (crate::model_choice::Server, Option<bool>),
) -> ScheduledRun {
    ScheduledRun {
        task: task.to_owned(),
        missed: false,
        due: Timestamp::now().as_second(),
        model_endpoint: model.endpoint,
        model_name: model.name,
        model_reasoning: model.reasoning,
        model_api: model.api,
        model_probed,
        model_context_window: model.context_window,
        depth: 0,
        event: None,
        max_steps: Some(budget),
        deadline: None,
        // Told the budget its session is held to, so that its last
        // turn says where it got to (WO-051).
        token_budget: Some(crate::run_launcher::RUN_TOKENS),
        // Nobody is there: a cached token counts in full (#1583).
        cached_share: hatchling_core::CachedShare::FULL,
        subagent: true,
        chat: false,
        chat_memory: None,
        uses_others: false,
        history: Vec::new(),
        earlier: Vec::new(),
        records: Vec::new(),
        schedules_said: Vec::new(),
        builders: BTreeMap::new(),
        // A subagent has no person there: it gets no computer.
        tools: Some(crate::run_launcher::run_tools(config, capabilities, false)),
        now: hatchling_scheduler::clock::machine_stamp(Timestamp::now()),
        seat: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ArtifactConfig, EgressConfig, GoalsConfig, MemoryConfig, SkillConfig, SpaceConfig,
        VaultConfig, WebConfig,
    };
    use hatchling_core::{LogLevel, PeerUid};
    use hatchling_vault::MasterKey;
    use std::path::PathBuf;

    fn config() -> Config {
        let root = PathBuf::from("/srv/hatchling/vault");
        Config {
            socket: "/run/hatchling/sock/broker.sock".parse().unwrap(),
            agent_uid: PeerUid::from_kernel(1000),
            socket_mode: 0o600,
            max_connections: 16,
            scheduler: SchedulerConfig {
                root: PathBuf::from("/srv/hatchling/schedules"),
                ..SchedulerConfig::disabled()
            },
            log_level: LogLevel::Error,
            vault: VaultConfig {
                key_file: VaultConfig::default_key_file(&root),
                root,
            },
            egress: EgressConfig {
                allowlist: crate::EgressAllowlist::new("api.example.com:443"),
                grants: vec![String::from("api.example.com:443")],
            },
            channels: vec![String::from("local")],
            channel_accounts: Vec::new(),
            channel_ingress: None,
            skills: SkillConfig::disabled(),
            memory: MemoryConfig {
                root: PathBuf::new(),
                grants: Vec::new(),
                own: None,
            },
            artifacts: ArtifactConfig::disabled(),
            spaces: SpaceConfig::disabled(),
            web: WebConfig::off(),
            goals: GoalsConfig::disabled(),
        }
    }

    /// A destination the parent isn't granted.
    fn elsewhere() -> ScheduleGrant {
        ScheduleGrant::Egress {
            destination: String::from("other.example:443"),
        }
    }

    fn egress() -> ScheduleGrant {
        ScheduleGrant::Egress {
            destination: String::from("api.example.com:443"),
        }
    }

    #[test]
    fn the_ledger_only_fills_and_refuses_at_its_exact_bounds() {
        let mut ledger = Ledger::default();
        assert_eq!(ledger.spend(0), Err(SubagentRefusal::BadBudget));
        assert_eq!(
            ledger.spend(MAX_CHILD_STEPS + 1),
            Err(SubagentRefusal::BadBudget)
        );
        assert_eq!((ledger.steps(), ledger.children()), (0, 0));
        assert_eq!(ledger.spend(MAX_CHILD_STEPS), Ok(()));
        assert_eq!(ledger.spend(MAX_CHILD_STEPS), Ok(()));
        assert_eq!(ledger.steps(), MAX_LEDGER_STEPS);
        // Full: even one step is refused, and nothing comes back.
        assert_eq!(ledger.spend(1), Err(SubagentRefusal::LedgerSpent));
        assert_eq!((ledger.steps(), ledger.children()), (64, 2));
    }

    #[test]
    fn the_ledger_caps_children_however_small_their_budgets() {
        let mut ledger = Ledger::default();
        for _ in 0..MAX_CHILDREN {
            assert_eq!(ledger.spend(1), Ok(()));
        }
        assert_eq!(ledger.spend(1), Err(SubagentRefusal::LedgerSpent));
        assert_eq!((ledger.steps(), ledger.children()), (8, 8));
        // A budget that would overflow is spent, not wrapped.
        let mut near = Ledger {
            steps: u32::MAX,
            children: 0,
        };
        assert_eq!(near.spend(1), Err(SubagentRefusal::LedgerSpent));
    }

    #[test]
    fn a_spawn_is_checked_for_depth_brief_and_narrowing() {
        let parent = config();
        assert_eq!(check_spawn(&parent, "do it", &[egress()]), Ok(()));
        assert_eq!(check_spawn(&parent, "do it", &[]), Ok(()));
        // Widening: a capability the parent does not hold.
        assert_eq!(
            check_spawn(&parent, "do it", &[elsewhere()]),
            Err(SubagentRefusal::ExceedsGrants)
        );
        assert_eq!(
            check_spawn(&parent, "do it", &[egress(), elsewhere()]),
            Err(SubagentRefusal::ExceedsGrants)
        );
        // The brief.
        for task in ["", "   "] {
            assert_eq!(
                check_spawn(&parent, task, &[]),
                Err(SubagentRefusal::BadTask)
            );
        }
        let longest = "a".repeat(MAX_BRIEF_BYTES);
        assert_eq!(check_spawn(&parent, &longest, &[]), Ok(()));
        let over = "a".repeat(MAX_BRIEF_BYTES + 1);
        assert_eq!(
            check_spawn(&parent, &over, &[]),
            Err(SubagentRefusal::BadTask)
        );
        // A child cannot spawn: depth is checked first.
        let mut child = config();
        child.scheduler.subagent_depth = 1;
        assert_eq!(
            check_spawn(&child, "", &[elsewhere()]),
            Err(SubagentRefusal::TooDeep)
        );
    }

    /// A subagent calls the model any run started now calls (#921,
    /// WO-063): after a switch, the other server with its own model and
    /// window, thinking as the owner chose; and its session says so too.
    #[test]
    fn a_subagent_calls_the_model_in_use_as_the_owner_chose() {
        use hatchling_core::ModelReasoning::{Disabled, High, ProviderDefault};
        let dir =
            std::env::temp_dir().join(format!("hatchling-subagent-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut parent = config();
        parent.scheduler.root = dir.join("schedules");
        parent.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        parent.scheduler.model_name = Some(String::from("first-model"));
        parent.scheduler.model_reasoning = Disabled;
        parent.scheduler.model_context_window = Some(16384);
        parent.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("http://localhost:11434/v1"),
            name: String::from("other-model"),
            reasoning: ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: Some(65536),
        }];
        assert!(parent.scheduler.enabled());
        crate::model_choice::switch(&parent.scheduler, true, &|_| true).unwrap();
        let shown = crate::model_choice::Shown {
            server: Some("other"),
            endpoint: Some("http://localhost:11434/v1"),
        };
        crate::model_choice::set_reasoning(&parent.scheduler, Some(High), shown).unwrap();
        let run = child_run(&parent, "t", 3, &[]);
        assert_eq!(
            (
                run.model_endpoint.as_deref(),
                run.model_name.as_deref(),
                run.model_reasoning,
                run.model_context_window
            ),
            (
                Some("http://localhost:11434/v1"),
                Some("other-model"),
                High,
                Some(65536)
            )
        );
        assert!(run.subagent);
        assert_eq!(run.max_steps, Some(3));
        let socket: SocketPath = "/tmp/hatchling-child/broker.sock".parse().unwrap();
        let child = child_config(&parent, &[], "run-model", socket.clone());
        assert_eq!(child.scheduler.model_reasoning, High);
        // A spawn that read the first server, before the switch, keeps its
        // child on it, cell and session: the first's host alone.
        let first = crate::model_choice::Server {
            endpoint: Some(String::from("https://models.example/v1")),
            name: Some(String::from("first-model")),
            reasoning: Disabled,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: Some(16384),
            other: false,
        };
        let capabilities = [
            ScheduleGrant::Egress {
                destination: String::from("models.example:443"),
            },
            ScheduleGrant::Egress {
                destination: String::from("localhost:11434"),
            },
        ];
        let child = child_config_with(&parent, &capabilities, &first, "run-first", socket);
        assert_eq!(child.egress.grants, ["models.example:443"]);
        assert_eq!(child.scheduler.model_reasoning, Disabled);
        assert_eq!(child.scheduler.model_endpoint, first.endpoint);
        assert_eq!(child.scheduler.model_name, first.name);
        let run = child_run_with(&parent, "t", 3, &capabilities, (first, None));
        assert_eq!(
            run.model_endpoint.as_deref(),
            Some("https://models.example/v1")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run on a server that speaks Messages carries that in its own
    /// session, as its launch scopes it, so a subagent it asks for speaks
    /// Messages too, and so does that subagent's own child (WO-066).
    #[test]
    fn a_messages_runs_subagents_speak_messages() {
        use hatchling_core::ModelApi::Messages;
        let mut broker = config();
        broker.scheduler.model_endpoint = Some(String::from("https://api.anthropic.com/v1"));
        broker.scheduler.model_name = Some(String::from("claude-opus-5-5"));
        broker.scheduler.model_reasoning = hatchling_core::ModelReasoning::ProviderDefault;
        broker.scheduler.model_api = Messages;
        let request = RunRequest {
            schedule_id: String::from("run-messages"),
            task: String::from("t"),
            grants: Vec::new(),
            due: Timestamp::UNIX_EPOCH,
            missed: false,
            channel: String::new(),
            depth: 0,
            event: None,
            space: None,
            feed: None,
            chat: true,
            side: None,
            keeps_running: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            by: hatchling_scheduler::TaskBy::Another,
            past: hatchling_scheduler::Past::Shared,
        };
        let socket: SocketPath = "/tmp/hatchling-child/broker.sock".parse().unwrap();
        let run = crate::scoped_config(&broker, &request, "run-messages", socket.clone());
        assert_eq!(run.scheduler.model_api, Messages);
        assert_eq!(child_run(&run, "t", 3, &[]).model_api, Messages);
        let child = child_config(&run, &[], "child-messages", socket);
        assert_eq!(child.scheduler.model_api, Messages);
        assert_eq!(child_run(&child, "t", 3, &[]).model_api, Messages);
    }

    /// A run's own session names its model's window, as its launch scopes
    /// it, so a subagent it asks for is told the window of the model it
    /// calls. A child's session names none: it's the last level (#1000).
    #[test]
    fn a_runs_subagent_is_told_its_models_window() {
        let mut broker = config();
        broker.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        broker.scheduler.model_name = Some(String::from("windowed"));
        broker.scheduler.model_reasoning = hatchling_core::ModelReasoning::ProviderDefault;
        broker.scheduler.model_context_window = Some(65536);
        let request = RunRequest {
            schedule_id: String::from("run-window"),
            task: String::from("t"),
            grants: Vec::new(),
            due: Timestamp::UNIX_EPOCH,
            missed: false,
            channel: String::new(),
            depth: 0,
            event: None,
            space: None,
            feed: None,
            chat: true,
            side: None,
            keeps_running: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            by: hatchling_scheduler::TaskBy::Another,
            past: hatchling_scheduler::Past::Shared,
        };
        let socket: SocketPath = "/tmp/hatchling-child/broker.sock".parse().unwrap();
        let run = crate::scoped_config(&broker, &request, "run-window", socket.clone());
        assert_eq!(run.scheduler.model_context_window, Some(65536));
        assert_eq!(
            child_run(&run, "t", 3, &[]).model_context_window,
            Some(65536)
        );
        let child = child_config(&run, &[], "child-window", socket);
        assert_eq!(child.scheduler.model_context_window, None);
    }

    #[test]
    fn a_childs_session_holds_its_capabilities_and_its_depth_only() {
        let mut parent = config();
        parent.scheduler.model_reasoning = hatchling_core::ModelReasoning::Disabled;
        parent.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        parent.scheduler.model_name = Some(String::from("mine:9b"));
        parent.web.profiles = std::path::PathBuf::from("/srv/h/profiles");
        parent.web.credentials = std::path::PathBuf::from("/srv/h/sign-ins");
        parent.scheduler.usage = std::path::PathBuf::from("/srv/h/schedules.usage");
        parent.scheduler.side_chat = Some(String::from("chat-1"));
        parent.scheduler.cached_share = 10.try_into().unwrap();
        parent.scheduler.used_others = true;
        parent.scheduler.asked_in = Some(String::from("chat-1"));
        parent.scheduler.asked_apart = true;
        let socket: SocketPath = "/tmp/hatchling-child/broker.sock".parse().unwrap();
        let child = child_config(&parent, &[egress()], "run-1", socket.clone());
        assert_eq!(held_grants(&child), [egress()].into());
        assert_eq!(child.socket, socket);
        assert_eq!(child.scheduler.subagent_depth, 1);
        // What it does is noted in its parent's chat (WO-078).
        assert_eq!(child.scheduler.side_chat.as_deref(), Some("chat-1"));
        assert!(child.scheduler.used_others);
        // And asks where its parent asks, as separate as that is (#1494).
        assert_eq!(child.scheduler.asked_in.as_deref(), Some("chat-1"));
        assert!(child.scheduler.asked_apart);
        assert_eq!(
            child.scheduler.model_reasoning,
            hatchling_core::ModelReasoning::Disabled
        );
        // Its session holds it to the model it was started with.
        assert_eq!(
            child.scheduler.model_endpoint,
            parent.scheduler.model_endpoint
        );
        assert_eq!(child.scheduler.model_name, parent.scheduler.model_name);
        assert!(child.scheduler.followup.is_none());
        assert!(!child.scheduler.enabled());
        // Its model calls are counted with the owner's.
        assert_eq!(child.scheduler.usage, parent.scheduler.usage);
        // It's held to the budget of a run with nobody there (WO-051).
        assert_eq!(
            child.scheduler.run_tokens,
            Some(crate::run_launcher::RUN_TOKENS)
        );
        // And counts a cached token in full, whatever its parent does (#1583).
        assert!(parent.scheduler.cached_share < hatchling_core::CachedShare::FULL);
        assert_eq!(
            child.scheduler.cached_share,
            hatchling_core::CachedShare::FULL
        );
        assert_eq!(
            child_run(&parent, "t", 3, &[]).cached_share,
            hatchling_core::CachedShare::FULL
        );
        // Its one capability; a child given none holds none (below).
        assert_eq!(child.egress.grants, ["api.example.com:443"]);
        assert!(child.channels.is_empty());
        // Not the owner's signed-in profiles, or their sign-ins: no
        // capability a child is given covers them.
        assert!(child.web.profiles.as_os_str().is_empty());
        assert!(child.web.credentials.as_os_str().is_empty());
        let none = child_config(&parent, &[], "run-2", socket);
        assert!(held_grants(&none).is_empty());
        assert_eq!(
            check_spawn(&child, "grandchild", &[]),
            Err(SubagentRefusal::TooDeep)
        );
    }

    fn secrets() -> SecretSet {
        SecretSet::new([b"s3cr3t-value".to_vec()])
    }

    /// Checked against `secrets()` from the child's start, with none kept
    /// since.
    fn outcome(end: RunEnd, budget: u32) -> (u32, ChildOutcome) {
        let none = || Some(SecretSet::new(Vec::<Vec<u8>>::new()));
        outcome_of(end, budget, &Words::new(&secrets(), &none))
    }

    fn partial(output: &[u8]) -> (Option<String>, Option<String>) {
        let none = || Some(SecretSet::new(Vec::<Vec<u8>>::new()));
        partial_of(output.to_vec(), &Words::new(&secrets(), &none))
    }

    fn exited(code: i32, output: &str) -> RunEnd {
        RunEnd::Exited {
            code,
            output: output.as_bytes().to_vec(),
            errors: b"stderr".to_vec(),
        }
    }

    fn finished(answer: &str, output: &str) -> ChildOutcome {
        ChildOutcome::Finished {
            verdict: ChildVerdict::Ok,
            answer: answer.to_owned(),
            result_hash: sha256_hex(output.as_bytes()),
        }
    }

    #[test]
    fn a_childs_envelope_is_its_report() {
        let done = r#"{"status":"done","verdict":"partial","answer":"half","steps":3}"#;
        assert_eq!(
            outcome(exited(0, done), 8),
            (
                3,
                ChildOutcome::Finished {
                    verdict: ChildVerdict::Partial,
                    answer: String::from("half"),
                    result_hash: sha256_hex(done.as_bytes()),
                }
            )
        );
        // A child cannot claim more steps than it was given.
        let greedy = r#"{"status":"done","verdict":"ok","answer":"a","steps":99}"#;
        assert_eq!(outcome(exited(0, greedy), 8).0, 8);
        let failed = r#"{"status":"failed","failure":"budget_exhausted","steps":8}"#;
        assert_eq!(
            outcome(exited(0, failed), 8),
            (
                8,
                ChildOutcome::Failed {
                    failure: ChildFailure::BudgetExhausted,
                    detail: String::from("the child ended without an answer"),
                }
            )
        );
        let fewer = r#"{"status":"failed","failure":"budget_exhausted","steps":2}"#;
        assert_eq!(outcome(exited(0, fewer), 8).0, 2);
    }

    #[test]
    fn plain_output_is_the_answer_at_the_whole_budget() {
        assert_eq!(
            outcome(exited(0, "  plain answer \n"), 5),
            (5, finished("plain answer", "  plain answer \n"))
        );
    }

    #[test]
    fn an_answer_that_would_expose_a_secret_is_withheld_whole() {
        let leaky =
            r#"{"status":"done","verdict":"ok","answer":"the key is s3cr3t-value","steps":1}"#;
        assert_eq!(outcome(exited(0, leaky), 4), (1, finished(WITHHELD, leaky)));
        assert_eq!(
            outcome(exited(0, "raw s3cr3t-value"), 4),
            (4, finished(WITHHELD, "raw s3cr3t-value"))
        );
        assert_eq!(
            WITHHELD,
            "[withheld: this would expose a secret Hatchling keeps]"
        );
    }

    #[test]
    fn a_failed_read_is_tried_once_more() {
        let left = std::cell::Cell::new(0_u32);
        let tries = std::cell::Cell::new(0_u32);
        let read = || {
            tries.set(tries.get() + 1);
            if left.get() == 0 {
                return Ok("read");
            }
            left.set(left.get() - 1);
            Err("refused")
        };
        for (failures, gives, takes) in [
            (0, Ok("read"), 1),
            (1, Ok("read"), 2),
            (2, Err("refused"), 2),
        ] {
            left.set(failures);
            tries.set(0);
            assert_eq!(tried_twice(read), gives, "{failures}");
            assert_eq!(tries.get(), takes, "{failures}");
        }
    }

    #[test]
    fn a_childs_words_are_held_to_the_secrets_kept_by_its_end() {
        let none = || SecretSet::new(Vec::<Vec<u8>>::new());
        let reads = std::cell::Cell::new(0_u32);
        let checked = |spawned: SecretSet, now: Option<SecretSet>, texts: &[&str]| {
            reads.set(0);
            let now = std::cell::RefCell::new(now);
            let read = || {
                reads.set(reads.get() + 1);
                now.borrow_mut().take()
            };
            let words = Words::new(&spawned, &read);
            texts
                .iter()
                .map(|text| words.checked(String::from(*text)))
                .collect::<Vec<_>>()
        };
        let said = "it said s3cr3t-value";
        // Kept at its start: nothing more is read to know.
        assert_eq!(checked(secrets(), None, &[said]), [WITHHELD]);
        assert_eq!(reads.get(), 0);
        // Kept since, and read once for all its words.
        assert_eq!(
            checked(none(), Some(secrets()), &["plain", said, "plain"]),
            ["plain", WITHHELD, "plain"]
        );
        assert_eq!(reads.get(), 1);
        assert_eq!(checked(none(), Some(none()), &[said]), [said]);
        // Unread, they can't clear any text.
        assert_eq!(
            checked(none(), None, &["plain"]),
            ["[withheld: Hatchling couldn't check this for secrets]"]
        );
        assert_eq!(checked(none(), None, &[""]), [""]);
        assert_eq!(reads.get(), 0, "nothing to check, nothing read");
    }

    #[test]
    fn a_child_that_does_not_end_cleanly_is_a_typed_failure() {
        let failure = |end: RunEnd| outcome(end, 6);
        assert_eq!(
            failure(exited(3, "anything")),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::CellFailed,
                    detail: String::from("the child's cell exited 3"),
                }
            )
        );
        assert_eq!(
            failure(RunEnd::OutOfMemory),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::CellFailed,
                    detail: String::from(
                        "the child ran out of memory and was stopped: give it something smaller, or run fewer at once"
                    ),
                }
            )
        );
        assert_eq!(
            failure(RunEnd::TimedOut),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::Timeout,
                    detail: String::from("the child ran past its time bound"),
                }
            )
        );
        assert_eq!(
            failure(RunEnd::Stopped(hatchling_scheduler::SentTo::Website)),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::CellFailed,
                    detail: String::from(
                        "the run was stopped: an agent in it tried to send a held secret"
                    ),
                }
            )
        );
        assert_eq!(
            failure(RunEnd::Paused),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::CellFailed,
                    detail: String::from("the run was stopped by its owner's pause"),
                }
            )
        );
        assert_eq!(
            failure(RunEnd::Failed(String::from("x"))),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::CellFailed,
                    detail: String::from("the child's cell could not be waited on"),
                }
            )
        );
        let unreadable = RunEnd::Exited {
            code: 0,
            output: vec![0xff, 0xfe],
            errors: Vec::new(),
        };
        assert_eq!(
            failure(unreadable),
            (
                6,
                ChildOutcome::Failed {
                    failure: ChildFailure::CellFailed,
                    detail: String::from("the child's report is unreadable"),
                }
            )
        );
    }

    #[test]
    fn a_killed_childs_last_words_survive_it() {
        assert_eq!(partial(b""), (None, None));
        assert_eq!(
            partial(b"halfway\n"),
            (
                Some(String::from("halfway")),
                Some(sha256_hex(b"halfway\n"))
            )
        );
        // Unreadable or blank, it still leaves its hash.
        assert_eq!(partial(&[0xff]), (None, Some(sha256_hex(&[0xff]))));
        assert_eq!(partial(b"  \n"), (None, Some(sha256_hex(b"  \n"))));
        assert_eq!(
            partial(b"s3cr3t-value"),
            (
                Some(String::from(WITHHELD)),
                Some(sha256_hex(b"s3cr3t-value"))
            )
        );
        assert_eq!(ORPHANED, "the parent's run ended");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-subagent-unit-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_session_without_runs_refuses_to_spawn_and_bounds_its_ops() {
        let parent = config();
        let key = MasterKey::generate().unwrap();
        std::thread::scope(|scope| {
            let mut subagents = Subagents::new(scope, &parent, &key, None, String::from("run"));
            assert_eq!(
                subagents.spawn("do it", 2, &[]),
                Err(SubagentRefusal::Unavailable)
            );
            let spawn = |subagents: &mut Subagents<'_, '_>, capabilities: Vec<ScheduleGrant>| {
                subagents.handle(&SubagentOp::Spawn {
                    task: String::from("do it"),
                    budget: 2,
                    capabilities,
                })
            };
            let refused = |reason| SubagentResult::Refused { reason };
            // Checks come first; then a session with no runs cannot start one.
            assert_eq!(
                spawn(&mut subagents, vec![elsewhere()]),
                refused(SubagentRefusal::ExceedsGrants)
            );
            assert_eq!(
                spawn(&mut subagents, Vec::new()),
                refused(SubagentRefusal::Unavailable)
            );
            assert_eq!(subagents.ledger(), Ledger::default());
            // A kill's reason is bounded, before the child is looked up.
            let kill = |subagents: &mut Subagents<'_, '_>, reason: String| {
                subagents.handle(&SubagentOp::Kill {
                    child: String::from("run-x"),
                    reason,
                })
            };
            assert_eq!(
                kill(&mut subagents, "r".repeat(MAX_REASON_BYTES)),
                refused(SubagentRefusal::UnknownChild)
            );
            assert_eq!(
                kill(&mut subagents, "r".repeat(MAX_REASON_BYTES + 1)),
                refused(SubagentRefusal::BadTask)
            );
            assert_eq!(
                subagents.handle(&SubagentOp::Wait {
                    child: String::from("run-x"),
                }),
                refused(SubagentRefusal::UnknownChild)
            );
            let shown = format!("{subagents:?}");
            assert!(
                shown.starts_with(
                    "Subagents { ledger: Ledger { steps: 0, children: 0 }, children: []"
                )
            );
        });
    }

    /// A run that waits for its subagent isn't held up by it once it's stopped:
    /// the Stop is the subagent's too.
    #[test]
    fn a_wait_for_a_subagent_ends_as_the_run_is_stopped() {
        let base = scratch("stopped");
        let mut parent = config();
        parent.scheduler.root = base.join("schedules");
        let key = MasterKey::generate().unwrap();
        let hit = HeldHit::default();
        std::thread::scope(|scope| {
            let mut subagents =
                Subagents::new(scope, &parent, &key, None, String::from("run")).in_run(hit.clone());
            subagents.wait_bound = Duration::from_secs(20);
            let run = crate::run_launcher::tests::run_that_lingers("child-stopped", &hit);
            let (child, secrets) = (String::from("run-child"), secrets());
            let held = Child {
                run,
                budget: 2,
                secrets,
            };
            subagents.children.insert(child.clone(), held);
            let stopper = scope.spawn(|| {
                assert!(hit.stop());
                Instant::now()
            });
            let answer = subagents.handle(&SubagentOp::Wait { child });
            let took = stopper.join().unwrap().elapsed();
            let reported = matches!(answer, SubagentResult::Report(_));
            assert!(reported, "the wait gave no report");
            assert!(took < Duration::from_secs(10), "waited {took:?}");
        });
    }

    #[test]
    fn a_spawn_whose_cell_cannot_start_has_still_spent_its_budget() {
        let base = scratch("spent");
        let mut parent = config();
        parent.vault.root = base.join("vault");
        parent.vault.key_file = VaultConfig::default_key_file(&parent.vault.root);
        let key = MasterKey::generate().unwrap();
        // The vault opens, so the child's secrets are known; the cell
        // does not start, because the run helper is not there.
        let _ = hatchling_vault::SealedVault::open(&parent.vault.root, &key).unwrap();
        let env = RunEnv {
            spawner: base.join("no-such-broker"),
            agent_bin: base.join("no-such-agent"),
            run_root: base.join("runs"),
            timeout: Duration::from_secs(5),
            chat_timeout: Duration::from_secs(5),
        };
        std::thread::scope(|scope| {
            let mut subagents =
                Subagents::new(scope, &parent, &key, Some(env), String::from("run"));
            assert_eq!(
                subagents.handle(&SubagentOp::Spawn {
                    task: String::from("do it"),
                    budget: 3,
                    capabilities: vec![egress()],
                }),
                SubagentResult::SubagentError
            );
            // Allocation is spend: the failed start is not refunded.
            assert_eq!(
                (subagents.ledger().steps(), subagents.ledger().children()),
                (3, 1)
            );
        });
        // A vault that cannot be opened stops a spawn before any spend.
        let mut locked = config();
        locked.vault.root = base.join("missing").join("vault");
        let env = RunEnv {
            spawner: base.join("no-such-broker"),
            agent_bin: base.join("no-such-agent"),
            run_root: base.join("runs"),
            timeout: Duration::from_secs(5),
            chat_timeout: Duration::from_secs(5),
        };
        let other_key = MasterKey::generate().unwrap();
        std::thread::scope(|scope| {
            let mut subagents =
                Subagents::new(scope, &locked, &other_key, Some(env), String::from("run"));
            let _ = std::fs::write(base.join("missing"), b"not a directory");
            assert_eq!(
                subagents.handle(&SubagentOp::Spawn {
                    task: String::from("do it"),
                    budget: 3,
                    capabilities: Vec::new(),
                }),
                SubagentResult::SubagentError
            );
            assert_eq!(subagents.ledger(), Ledger::default());
        });
        let _ = std::fs::remove_dir_all(&base);
    }
}
