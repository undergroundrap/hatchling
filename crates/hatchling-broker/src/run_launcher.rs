//! The scheduler's real launcher (-2): one scheduled run, one
//! dedicated cell, one dedicated connection.
//!
//! # The connection is the credential
//!
//! A run cell has the same uid mapping as the broker's agent cell, so the
//! kernel peer gate cannot tell them apart. What separates a run is its
//! connection.
//!
//! - **How it's made.** The run's cell is connected
//!   ([`CellConfig::connected`]): its spawn makes a socket pair, and the
//!   cell's program holds one end. The helper that spawned it sends the
//!   other end to the broker over a channel the broker gave it as stdin,
//!   and keeps no copy; the cell inherits `/dev/null` as its stdin, not
//!   that channel.
//! - **Who can reach it.** No one else: no socket is bound for a run, and
//!   no other process holds an end of its connection.
//! - **Where it runs.** Each fire still gets a fresh directory
//!   `run-<random>` (mode `0700`) under the scheduler's run root: the
//!   helper's temporary directory, removed when the run ends.
//! - **What it grants.** The broker serves exactly one session on it,
//!   under the run's own cell id, and under a configuration cut down to
//!   the run's grants
//!   ([`scoped_config`]): the schedule's grants minus any revoked at fire
//!   time, with scheduling, skills, channel accounts, and ingress off, and
//!   the build store too, but for a chat run's ideas.
//!   The session code is the same one the agent speaks to, so every
//!   grant check is the one already tested.
//!
//! # Helper, not fork
//!
//! The broker is threaded, so it never forks a cell itself. It starts its
//! own binary again as `hatchling-broker agent-run <spec-file>`
//! ([`AGENT_RUN_SUBCOMMAND`]) through `Command`, whose fork-to-exec path
//! is async-signal-safe. The fresh single-threaded helper spawns the cell
//! (mounts, id map, seccomp, no-new-privs, every fd above stderr closed:
//! and ), and the cell execs `hatchling-agent run`
//! with the run's task, `missed` flag and due time in its environment. The
//! agent's stdout is the helper's, captured here as the run's output.
//!
//! # Bounds
//!
//! - **Time.** A run gets [`DEFAULT_RUN_TIMEOUT`] of wall-clock time,
//!   spawn included. Past it the helper is killed through its pidfd, the
//!   cell dies with it (the PDEATHSIG chain), and the run fails. That
//!   bounds how long a hung run can pin its session. The dispatcher's
//!   overlap policy already skips fires while a run is still active.
//! - **Output.** At most [`MAX_RUN_OUTPUT_BYTES`] of UTF-8 output. The agent
//!   holds its answer to it, and an answer that's longer all the same is cut
//!   here, with a line that says so (#1599). What must be read whole, as a
//!   seat's ending, fails the run instead.
//! - **Errors.** Up to [`STDERR_KEEP`] bytes of stderr are kept for the
//!   failure report.
//! - **Held secrets.** A run whose agent tried to send one out is over
//!   ([`crate::held_check::HeldHit`]): its helper is killed where the hit
//!   is recorded, and its cell with it, and the next look at it ends it
//!   [`RunEnd::Stopped`], whatever it wrote.

use std::io::Read as _;
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{JoinHandle, Scope, ScopedJoinHandle};
use std::time::{Duration, Instant};

use hatchling_channel::LocalHub;
use hatchling_core::ui::ChatMemory;
use hatchling_core::ui::operator::CellKind;
use hatchling_core::{CachedShare, CellId, LogLevel, ScheduleGrant, SocketPath};
use hatchling_isolation::Supervised;
use hatchling_scheduler::{Dispatcher, InFlight, Launcher, Run, RunRequest, Timestamp};
use hatchling_vault::OpensStores;

use crate::cell::{Process, ScheduledRun};
use crate::chat_reach::{Given, Reach};
use crate::held_check::HeldHit;
use crate::{
    AgentCell, ArtifactConfig, CellConfig, Config, Error, FollowupScope, GoalsAction, MemoryAction,
    MemoryGrant, SchedulerConfig, SkillConfig, SpaceConfig, dispatch_in, gather_in, spawn_cell,
};

/// The broker subcommand the run helper runs as.
pub const AGENT_RUN_SUBCOMMAND: &str = "agent-run";

/// Where a broker tells a helper it spawns (`agent-run`, `skill-cell`)
/// its own pid, for the helper's watch on it (WO-012).
pub const BROKER_PID_ENV: &str = crate::environment::HATCHLING_HELPER_BROKER_PID.name;

/// The file a helper's cell spec is written to, in its run's own
/// directory. A spec never travels in a helper's arguments: any local user
/// can read those (`/proc/<pid>/cmdline`, `ps`), and a run's spec carries
/// its task and its chat's history.
const SPEC_FILE: &str = "cell-spec.json";

/// The longest cell spec a helper reads: 16 MiB.
const MAX_SPEC_BYTES: u64 = 16 << 20;

/// A helper's arguments for `spec`: its `subcommand`, and the spec
/// written, owner-only, to a file of its own in `run_dir`, the run's
/// private directory. The file is new: one already there is refused.
///
/// # Errors
///
/// Why the spec couldn't be written.
pub(crate) fn spec_args(
    subcommand: &str,
    run_dir: &Path,
    spec: &str,
) -> Result<[std::ffi::OsString; 2], String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = run_dir.join(SPEC_FILE);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| file.write_all(spec.as_bytes()))
        .map_err(|err| format!("cannot write the cell spec: {err}"))?;
    Ok([subcommand.into(), path.into_os_string()])
}

/// Removes the spec [`spec_args`] wrote in `run_dir`, for a helper that
/// never started, so it never read it.
pub(crate) fn forget_spec(run_dir: &Path) {
    let _ = std::fs::remove_file(run_dir.join(SPEC_FILE));
}

/// The cell spec a helper's broker wrote for it to `path`
/// ([`spec_args`]), read once: the file is removed as it's read, so the
/// spec never outlives the helper's start.
///
/// The path is the helper's argument, so before anything is removed, two
/// guards: it names a spec ([`SPEC_FILE`]), and what it names is no link
/// but a file this user made owner-only, as [`spec_args`] does. A helper
/// started by hand with any other path refuses it and leaves it as it is.
///
/// # Errors
///
/// [`Error::Usage`] when `path` is missing, not absolute, or not a spec
/// file, or the spec can't be read, is longer than [`MAX_SPEC_BYTES`], or
/// isn't text.
pub(crate) fn take_spec(path: Option<&str>, helper: &str) -> Result<String, Error> {
    use std::os::unix::fs::MetadataExt as _;
    let usage = |reason: String| Error::Usage { reason };
    let path = path.ok_or_else(|| usage(format!("{helper} requires a cell spec")))?;
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(usage(format!(
            "{helper}'s cell spec must be an absolute path to its file"
        )));
    }
    if path.file_name() != Some(std::ffi::OsStr::new(SPEC_FILE)) {
        return Err(usage(format!(
            "{helper}'s cell spec must be a file named {SPEC_FILE}"
        )));
    }
    let file = std::fs::File::open(path)
        .map_err(|err| usage(format!("{helper} cannot open its cell spec: {err}")))?;
    let unreadable =
        |err: std::io::Error| usage(format!("{helper} cannot read its cell spec: {err}"));
    let made = file.metadata().map_err(unreadable)?;
    // The path itself, not a link: the very file opened.
    let named = std::fs::symlink_metadata(path).map_err(unreadable)?;
    if named.file_type().is_symlink() || (named.dev(), named.ino()) != (made.dev(), made.ino()) {
        return Err(usage(format!("{helper}'s cell spec must not be a link")));
    }
    if !made.is_file() || made.uid() != hatchling_sys::euid() || made.mode() & 0o777 != 0o600 {
        return Err(usage(format!(
            "{helper}'s cell spec must be a file of its own user's, owner-only"
        )));
    }
    let _ = std::fs::remove_file(path);
    let mut bytes = Vec::new();
    file.take(MAX_SPEC_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| usage(format!("{helper} cannot read its cell spec: {err}")))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_SPEC_BYTES) {
        return Err(usage(format!(
            "{helper}'s cell spec is longer than {MAX_SPEC_BYTES} bytes"
        )));
    }
    String::from_utf8(bytes).map_err(|_| usage(format!("{helper}'s cell spec isn't text")))
}

/// `spec` written as a broker writes a helper's, in a directory of its
/// own: the path a helper is given.
#[cfg(test)]
pub(crate) fn test_spec(spec: &str) -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hatchling-spec-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let [_, path] = spec_args("test", &dir, spec).unwrap();
    path.into_string().unwrap()
}

/// This broker's pid, as a helper's environment gives it.
#[must_use]
pub fn broker_pid() -> String {
    std::process::id().to_string()
}

/// A helper's watch on the broker that spawned it, whose pid
/// [`BROKER_PID_ENV`] gives.
///
/// A helper whose broker is already gone, or that wasn't told, refuses to
/// start a cell. Taken before the cell is
/// spawned; started ([`hatchling_sys::ParentWatch::exit_with_parent`])
/// once it is, so the helper, and with it the cell, ends with the broker
/// however the broker ends.
///
/// # Errors
///
/// [`Error::CellSpawn`] if the pid is missing or isn't the helper's
/// parent's.
pub fn watch_broker(pid: Option<std::ffi::OsString>) -> Result<hatchling_sys::ParentWatch, Error> {
    let pid = pid
        .and_then(|pid| pid.into_string().ok())
        .and_then(|pid| pid.parse().ok())
        .ok_or_else(|| Error::CellSpawn {
            reason: format!("a helper needs its broker's pid in {BROKER_PID_ENV}"),
        })?;
    hatchling_sys::watch_parent(pid).map_err(|source| Error::CellSpawn {
        reason: format!("cannot watch the broker that started this helper: {source}"),
    })
}

/// Wall-clock bound on one scheduled run, spawn included: ten minutes.
///
/// A scheduled run is one agent task through the loop's own step budget.
/// Ten minutes covers a slow model and several tool calls, and still frees
/// a hung run's socket well inside an hourly cadence.
pub const DEFAULT_RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Wall-clock bound on one chat run, spawn included: thirty minutes
/// (WO-051). Its owner is there, and can stop it; a run with nobody there
/// keeps [`DEFAULT_RUN_TIMEOUT`].
pub const CHAT_RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// A chat run's token budget: the input tokens its model calls may sum to
/// (WO-051), one read from the cache counted at [`cached_share`] (#1583).
///
/// With none of it cached, about $6 at a frontier model's list price, and
/// room for 200 turns at a 10,000-token prompt.
pub const CHAT_RUN_TOKENS: u64 = 2_000_000;

/// The token budget of a run with nobody there: a schedule's, a hook's, a
/// follow-up's or a child's (WO-051).
pub const RUN_TOKENS: u64 = 200_000;

/// The token budget of a run of this kind: a chat's, or one with nobody
/// there.
#[must_use]
pub const fn run_tokens(chat: bool) -> u64 {
    if chat { CHAT_RUN_TOKENS } else { RUN_TOKENS }
}

/// What a token read from its provider's cache counts toward the budget of a
/// run that calls the model `name` at `endpoint` (#1583).
///
/// For a chat's, the share of the input price the price list has for one
/// there ([`crate::prices::cached_share`]). In full for a run with nobody
/// there, and for a model or a server the list doesn't have.
#[must_use]
pub fn cached_share(chat: bool, endpoint: Option<&str>, name: Option<&str>) -> CachedShare {
    if !chat {
        return CachedShare::FULL;
    }
    endpoint
        .and_then(crate::model_choice::destination)
        .and_then(|destination| crate::prices::provider_of(&destination))
        .zip(name)
        .map_or(CachedShare::FULL, |(provider, name)| {
            crate::prices::cached_share(provider, name)
        })
}

/// Most output a run may produce, in bytes, but for the newline it ends with.
pub const MAX_RUN_OUTPUT_BYTES: usize = hatchling_core::answer::MAX_ANSWER_BYTES;

// A seat's ending, as its cell prints it, is read whole (#804).
const _: () = assert!(hatchling_core::seat::MAX_ENDED_BYTES <= MAX_RUN_OUTPUT_BYTES);

/// How much of a failed run's stderr is kept for its report.
pub const STDERR_KEEP: u64 = 4 * 1024;

/// Seconds past each minute boundary the dispatcher ticks. A fire is due
/// at a whole minute, so the tick after it lands one second in.
pub const TICK_OFFSET_SECS: i64 = 1;

/// How often a run in flight is looked at between ticks, to take its end
/// as it comes.
const GATHER_EVERY: Duration = Duration::from_secs(1);

/// How long after a stopped run's follow-ups couldn't be held it's tried
/// again.
const HOLD_AGAIN: Duration = Duration::from_secs(10);

/// Bound on reaping a helper after it was killed.
const REAP_AFTER_KILL: Duration = Duration::from_secs(5);

/// Where and how runs start.
#[derive(Debug, Clone)]
pub struct RunEnv {
    /// The broker's own binary, started as the run helper.
    pub spawner: PathBuf,
    /// The agent binary the run cell executes.
    pub agent_bin: PathBuf,
    /// The directory run directories are made in.
    pub run_root: PathBuf,
    /// The wall-clock bound on each run with nobody there.
    pub timeout: Duration,
    /// The wall-clock bound on each chat run, whose owner is there
    /// (WO-051).
    pub chat_timeout: Duration,
}

impl RunEnv {
    /// The production run environment, if scheduled runs can start: the
    /// scheduler is on, and the agent binary is configured
    /// (`HATCHLING_AGENT_BIN`). The helper is this process's own binary.
    /// `None` means the broker starts no dispatcher.
    #[must_use]
    pub fn from_process(config: &Config) -> Option<Self> {
        if !config.scheduler.enabled() {
            return None;
        }
        Some(Self {
            spawner: std::env::current_exe().ok()?,
            agent_bin: config.scheduler.agent_bin.clone()?,
            run_root: config.scheduler.run_root(),
            timeout: DEFAULT_RUN_TIMEOUT,
            chat_timeout: CHAT_RUN_TIMEOUT,
        })
    }
}

/// `run` with its deadline and its token budget, and its clock: a chat's,
/// whose owner is there, or a run's with nobody there (WO-051). Both are
/// told to its agent so it answers first; the clock, and the budget its
/// session holds it to, are what end it.
fn clocked(env: &RunEnv, run: ScheduledRun) -> (ScheduledRun, Duration) {
    let timeout = if run.chat {
        env.chat_timeout
    } else {
        env.timeout
    };
    let run = ScheduledRun {
        deadline: Some(deadline_after(timeout)),
        token_budget: Some(run_tokens(run.chat)),
        cached_share: cached_share(
            run.chat,
            run.model_endpoint.as_deref(),
            run.model_name.as_deref(),
        ),
        ..run
    };
    (run, timeout)
}

/// `timeout` from now, in Unix seconds: a run's deadline.
fn deadline_after(timeout: Duration) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    i64::try_from(now.saturating_add(timeout.as_secs())).unwrap_or(i64::MAX)
}

/// The configuration a run's session is served under: `config` with
/// every grant replaced by `grants`, and every surface that is not a
/// grant switched off.
///
/// Only grants the vocabulary can name survive (a grant that does not
/// parse is dropped, never widened). Channels are limited to granted,
/// credential-less ones. A run cannot create or cancel schedules or
/// hooks, use channel accounts, run a coding harness, or reach the
/// ingress; it reaches the skills the owner enabled, the broker's, and
/// no others (WO-046). A
/// chat run's build store holds ideas alone ([`run_artifacts`]); any
/// other run has none.
///
/// Its one scheduler surface is the follow-up scope: asking
/// for one follow-up of itself, within `request`'s grants and depth,
/// claimed under the run's `token`.
///
/// Its model is the one a run started now calls ([`crate::model_choice::server`]).
/// A launch resolves it once and calls [`scoped_config_with`], so its cell
/// and its session agree on it, with what the run's chat shares (WO-082):
/// here it's as for a chat that shares, and for the main one.
#[must_use]
pub fn scoped_config(
    config: &Config,
    request: &RunRequest,
    token: &str,
    socket: SocketPath,
) -> Config {
    let model = crate::model_choice::server(&config.scheduler);
    scoped_config_with(config, request, (&model, &Reach::Shared), token, socket)
}

/// [`scoped_config`], for a run that calls `model` and reaches as much
/// outside its chat as `reach` says (WO-082). `request`'s grants are cut to
/// that already ([`Reach::cut`]).
///
/// Of the model servers the operator set up, the run reaches `model`'s
/// alone (WO-066): another's host is taken out of its egress grants,
/// whatever its request holds. Any other host it was granted stays.
#[must_use]
pub(crate) fn scoped_config_with(
    config: &Config,
    request: &RunRequest,
    (model, reach): (&crate::model_choice::Server, &Reach),
    token: &str,
    socket: SocketPath,
) -> Config {
    let grants = request.grants.as_slice();
    let mut run = config.clone();
    run.socket = socket;
    run.max_connections = 1;
    // A chat has its person there to decide on a site (WO-028); a
    // scheduled run asks, and goes on without the page.
    run.web.attended = request.chat;
    // The owner's signed-in profiles, and the sign-ins filled into them,
    // are used only where the owner is there to see it: their agent's own
    // session and a chat (WO-030). A scheduled run, a hook's and a
    // subagent act unattended, under the grants they were given, and none
    // of those is the owner's sign-ins: they browse signed out, a site put
    // to the owner as for any other page.
    if !request.chat {
        unattended(&mut run);
    }
    run.egress.grants = run_egress(&config.scheduler, grants, model);
    run.memory.grants = grants
        .iter()
        .filter_map(|grant| match grant {
            ScheduleGrant::Memory { scope, action } => Some(MemoryGrant {
                scope: scope.clone(),
                action: MemoryAction::from_name(action)?,
            }),
            ScheduleGrant::Vault { .. }
            | ScheduleGrant::Egress { .. }
            | ScheduleGrant::Goals { .. }
            | ScheduleGrant::ChannelSend { .. } => None,
        })
        .collect();
    // Its chat's own memory, when that's kept separate. Never taken back: a
    // subagent's configuration starts from its parent's.
    if let Some(own) = reach.own(config, request) {
        run.memory.own = Some(own);
    }
    run.goals.grants = grants
        .iter()
        .filter_map(|grant| match grant {
            ScheduleGrant::Goals { action } => GoalsAction::from_name(action),
            ScheduleGrant::Vault { .. }
            | ScheduleGrant::Egress { .. }
            | ScheduleGrant::Memory { .. }
            | ScheduleGrant::ChannelSend { .. } => None,
        })
        .collect();
    let credentialed: Vec<&str> = config
        .channel_accounts
        .iter()
        .map(|account| account.channel.as_str())
        .collect();
    run.channels = config
        .channels
        .iter()
        .filter(|channel| {
            !credentialed.contains(&channel.as_str())
                && grants.contains(&ScheduleGrant::ChannelSend {
                    channel: (*channel).clone(),
                })
        })
        .cloned()
        .collect();
    run.channel_accounts = Vec::new();
    run.channel_ingress = None;
    run.skills = SkillConfig::disabled();
    run.artifacts = run_artifacts(config, request);
    run.spaces = run_spaces(config, request);
    run.scheduler = SchedulerConfig {
        // The model the run calls, named so its trail can ask the
        // model's server the window it gives it when the run ends.
        model_endpoint: model.endpoint.clone(),
        model_name: model.name.clone(),
        model_reasoning: model.reasoning,
        model_api: model.api,
        model_context_window: model.context_window,
        followup: Some(FollowupScope {
            root: config.scheduler.root.clone(),
            run: token.to_owned(),
            grants: reach.later(request.grants.clone()),
            channel: request.channel.clone(),
            depth: request.depth,
            ask: request.task.clone(),
        }),
        // A run's model calls are the owner's usage too.
        usage: config.scheduler.usage.clone(),
        // And kept in its trace (WO-060).
        trace: config.scheduler.trace.clone(),
        library: run_library(config, request),
        // A chat run's session notes what it does in its conversation's
        // store as it goes (WO-044); no other run reaches the conversation.
        conversation: if request.chat {
            config.scheduler.conversation.clone()
        } else {
            PathBuf::new()
        },
        // In that of the chat whose message it answers (WO-078).
        side_chat: request.side.clone().filter(|_| request.chat),
        asked_in: request.side.clone(),
        asked_apart: request.side.is_some() && reach.is_separate(),
        uses: reach.uses(request),
        used_others: !reach.uses(request).is_empty(),
        // Its model calls sum to no more than its kind's budget (WO-051).
        run_tokens: Some(run_tokens(request.chat)),
        // And one read from the cache counts toward it as its model's price
        // says (#1583).
        cached_share: cached_share(
            request.chat,
            model.endpoint.as_deref(),
            model.name.as_deref(),
        ),
        ..SchedulerConfig::disabled()
    };
    run
}

/// The most model turns a background loop's seat takes (WO-058): enough to
/// list its records, read them a few at a turn, finish and take its repair.
pub const SEAT_STEPS: u32 = 24;

/// The request a background loop's seat runs as: the loop's name as its
/// task, no grants but its `model`'s server, nothing of the conversation,
/// due now.
#[must_use]
pub fn seat_request(
    config: &Config,
    name: &str,
    missed: bool,
    model: &crate::model_choice::Server,
) -> RunRequest {
    RunRequest {
        schedule_id: format!("background-{name}"),
        task: name.to_owned(),
        grants: seat_grants(config, model),
        due: Timestamp::now(),
        missed,
        channel: hatchling_channel::ChannelId::local().0,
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

/// What a seat's run may do (#831): reach its `model`'s server, and nothing
/// else.
///
/// Only when the operator's egress grants that server. No vault, memory,
/// goals or channel: a seat reads what it's handed and calls its model.
#[must_use]
pub fn seat_grants(config: &Config, model: &crate::model_choice::Server) -> Vec<ScheduleGrant> {
    model
        .endpoint
        .as_deref()
        .and_then(crate::model_choice::destination)
        .filter(|destination| config.egress.grants.contains(destination))
        .map(|destination| vec![ScheduleGrant::Egress { destination }])
        .unwrap_or_default()
}

/// A seat's session: a scheduled run's for `request`, calling `model`, with
/// no follow-up.
#[must_use]
pub fn seat_config(
    config: &Config,
    request: &RunRequest,
    model: &crate::model_choice::Server,
    token: &str,
    socket: SocketPath,
) -> Config {
    let shared = &Reach::Shared;
    let mut run = scoped_config_with(config, request, (model, shared), token, socket);
    run.scheduler.followup = None;
    run
}

/// The spaces a run of `request` may use: a space task's run its own space
/// and no other, and any other run none at all.
fn run_spaces(config: &Config, request: &RunRequest) -> SpaceConfig {
    request
        .space
        .as_ref()
        .map_or_else(SpaceConfig::disabled, |space| SpaceConfig {
            root: config.spaces.root.clone(),
            bound: Some(space.clone()),
            device_socket: None,
        })
}

/// Launches scheduled runs as cells (see the module docs).
///
/// The run sessions are threads on `scope`, the broker's own scope, so
/// they borrow the broker's store keys rather than copying them.
pub struct CellLauncher<'scope, 'env> {
    scope: &'scope Scope<'scope, 'env>,
    config: &'env Config,
    key: &'env dyn OpensStores,
    env: RunEnv,
}

impl std::fmt::Debug for CellLauncher<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CellLauncher")
            .field("env", &self.env)
            .finish_non_exhaustive()
    }
}

impl<'scope, 'env> CellLauncher<'scope, 'env> {
    /// A launcher for `config`'s runs, serving their sessions on `scope`.
    #[must_use]
    pub const fn new(
        scope: &'scope Scope<'scope, 'env>,
        config: &'env Config,
        key: &'env dyn OpensStores,
        env: RunEnv,
    ) -> Self {
        Self {
            scope,
            config,
            key,
            env,
        }
    }
}

/// One run in flight.
pub struct CellRun<'scope> {
    /// Its helper: the hit it ends on holds it too, to kill it at once.
    child: Arc<Process>,
    cgroup: Option<hatchling_sys::cgroup::CellCgroup>,
    started: Instant,
    timeout: Duration,
    output: mpsc::Receiver<Vec<u8>>,
    errors: Option<JoinHandle<Vec<u8>>>,
    session: Option<ScopedJoinHandle<'scope, ()>>,
    stop: Arc<AtomicBool>,
    /// Its session's egress, cut as the run ends: a model call in flight
    /// isn't waited for (#657).
    egress_cut: hatchling_egress::Cut,
    run_dir: PathBuf,
    /// Held while the run is live: a sweep leaves it alone (WO-012).
    held: Option<hatchling_sys::HeldLock>,
    token: String,
    done: bool,
    /// Whether what it ends with is read whole or not at all, as a seat's
    /// ending is: an answer that's too long is given in part.
    ends_whole: bool,
    /// How it ended, once it failed.
    ending: Option<hatchling_scheduler::Ending>,
    /// Its listing for the operator, until it ends.
    running: Option<crate::machine::Running>,
    /// What ends it, a hit in its session or its tree's.
    hit: HeldHit,
    /// Where the follow-ups it asked for are kept, and the key to that
    /// store, for a run that may ask for one: they're held if it's stopped.
    followups: Option<(PathBuf, &'scope dyn OpensStores)>,
    /// How it ended, while what it asked for can't be held yet: it isn't
    /// over until that's done.
    unheld: Option<RunEnd>,
    /// When to try again to hold them: a run is looked at each second, and
    /// each try reads every schedule.
    hold_again: Option<Instant>,
    /// A chat run's place among those its owner can stop, while it runs.
    stoppable: Option<Stoppable>,
    /// A run without its owner's place among those their pause stops,
    /// while it runs (WO-070).
    pausable: Option<Pausable>,
    /// What a chat run was given of what's outside its chat (WO-082).
    given: Option<Given<'scope>>,
    /// What it may leave a note of, when its schedule keeps one.
    note: Option<crate::run_note::Begun>,
    /// Its model's endpoint and name: a run that fails in a way the
    /// capability probe exists to catch forgets the model's pass (WO-061).
    model: Option<(String, String)>,
    /// What says whether it ended for want of memory.
    memory_kills: crate::memory_kills::MemoryKills,
}

/// The hits of the chat's runs in flight, by their cells' tokens: what its
/// owner's Stop ends (WO-051).
static STOPPABLE: Mutex<Vec<(String, HeldHit)>> = Mutex::new(Vec::new());

fn stoppable() -> MutexGuard<'static, Vec<(String, HeldHit)>> {
    STOPPABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A chat run's place in [`STOPPABLE`], given up as its run is dropped.
#[derive(Debug)]
pub(crate) struct Stoppable(String);

impl Stoppable {
    /// `hit`'s run, in `cell`, can be stopped until this is dropped.
    pub(crate) fn new(cell: &str, hit: &HeldHit) -> Self {
        let mut runs = stoppable();
        runs.retain(|(held, _)| held != cell);
        runs.push((cell.to_owned(), hit.clone()));
        drop(runs);
        Self(cell.to_owned())
    }
}

impl Drop for Stoppable {
    fn drop(&mut self) {
        stoppable().retain(|(held, _)| *held != self.0);
    }
}

/// Stops the chat run in `cell`, its whole tree, there and then: whether
/// one was running there to stop (WO-051).
pub(crate) fn stop_chat_run(cell: &str) -> bool {
    let hit = stoppable()
        .iter()
        .find(|(held, _)| held == cell)
        .map(|(_, hit)| hit.clone());
    hit.is_some_and(|hit| {
        hit.stop();
        true
    })
}

/// The runs that run without their owner, and the pauses that hold them,
/// by the schedule store each belongs to: what a pause stops (WO-070).
static PAUSABLE: Mutex<PauseBoard> = Mutex::new(PauseBoard {
    paused: Vec::new(),
    pauses: Vec::new(),
    runs: Vec::new(),
});

/// [`PAUSABLE`]'s state.
#[derive(Debug)]
struct PauseBoard {
    /// The stores whose owner has paused, since this broker started, and
    /// whether each is the pause for their being away.
    paused: Vec<(PathBuf, bool)>,
    /// How many times each store's owner has paused since then.
    pauses: Vec<(PathBuf, u64)>,
    runs: Vec<Unattended>,
}

/// A run without its owner, in [`PAUSABLE`].
#[derive(Debug)]
struct Unattended {
    /// The schedule store it belongs to.
    root: PathBuf,
    /// The schedule it's a run of, or the hook: what ends it if that's removed.
    schedule: String,
    /// Which of its runs it is: its cell's token, and a script's, which has
    /// no cell, a name of its own.
    run: String,
    /// When it started, in Unix seconds.
    since: i64,
    /// What ends it.
    hit: HeldHit,
    /// Whether the away pause spares it: a fire of a schedule its owner
    /// marked to keep running.
    spared: bool,
}

impl PauseBoard {
    /// Whether a run of the store at `root`, `spared` by the away pause or
    /// not, is stopped by the pause that's on there now.
    fn stops(&self, root: &Path, spared: bool) -> bool {
        self.paused
            .iter()
            .any(|(held, away)| held == root && !(*away && spared))
    }

    /// The cell and hit of each run in flight of the store at `root`, but
    /// for those spared, when it's the `away` pause.
    fn runs_of(&self, root: &Path, away: bool) -> Vec<(String, HeldHit)> {
        self.runs
            .iter()
            .filter(|one| one.root == root && !(away && one.spared))
            .map(|one| (one.run.clone(), one.hit.clone()))
            .collect()
    }

    /// Each run in flight of the schedule `id` of the store at `root`, with
    /// its hit.
    fn of_schedule(&self, root: &Path, id: &str) -> Vec<(String, HeldHit)> {
        self.runs
            .iter()
            .filter(|one| one.root == root && one.schedule == id)
            .map(|one| (one.run.clone(), one.hit.clone()))
            .collect()
    }
}

fn pausable() -> MutexGuard<'static, PauseBoard> {
    PAUSABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run's place in [`PAUSABLE`], given up as its run is dropped.
#[derive(Debug)]
pub(crate) struct Pausable(PathBuf, String);

impl Pausable {
    /// `hit`'s run, known as `run`, of `schedule` in the store at `root`, is
    /// stopped by a pause until this is dropped: at once, if one has begun. A
    /// run launched as a pause lands is stopped either way, never left
    /// running. One `spared` is stopped only by the owner's own pause, not the
    /// away one. Until then the owner can stop it alone too, and removing its
    /// schedule ends it (#1584).
    pub(crate) fn of(
        root: &Path,
        (schedule, run): (&str, &str),
        hit: &HeldHit,
        spared: bool,
    ) -> Self {
        let mut board = pausable();
        let paused = board.stops(root, spared);
        board
            .runs
            .retain(|one| !(one.root == root && one.run == run));
        board.runs.push(Unattended {
            root: root.to_path_buf(),
            schedule: schedule.to_owned(),
            run: run.to_owned(),
            since: Timestamp::now().as_second(),
            hit: hit.clone(),
            spared,
        });
        drop(board);
        if paused {
            hit.pause();
        }
        Self(root.to_path_buf(), run.to_owned())
    }

    /// [`Self::of`], for a run whose schedule is known by the same name.
    #[cfg(test)]
    pub(crate) fn new(root: &Path, run: &str, hit: &HeldHit, spared: bool) -> Self {
        Self::of(root, (run, run), hit, spared)
    }
}

impl Drop for Pausable {
    fn drop(&mut self) {
        pausable()
            .runs
            .retain(|one| !(one.root == self.0 && one.run == self.1));
    }
}

/// The owner of the store at `root` paused (WO-070), or Hatchling did
/// for their being `away`: each of its runs in flight is stopped, its
/// whole tree, there and then, as is each launched until [`resume_runs`],
/// but for those the away pause spares. The cells stopped.
pub(crate) fn pause_runs(root: &Path, away: bool) -> Vec<String> {
    let runs = {
        let mut board = pausable();
        match board.paused.iter_mut().find(|(held, _)| held == root) {
            Some((_, was)) => *was = away,
            None => board.paused.push((root.to_path_buf(), away)),
        }
        match board.pauses.iter_mut().find(|(held, _)| held == root) {
            Some((_, count)) => *count = count.saturating_add(1),
            None => board.pauses.push((root.to_path_buf(), 1)),
        }
        board.runs_of(root, away)
    };
    end_paused(runs)
}

/// The owner of the store at `root` paused and it couldn't be kept: each of
/// its runs in flight is stopped all the same, and none launched from now
/// is. The cells stopped.
pub(crate) fn stop_runs(root: &Path) -> Vec<String> {
    let runs = pausable().runs_of(root, false);
    end_paused(runs)
}

/// Ends each of `runs` as its owner's pause does: the cells of those it
/// ended. One that was done already, waiting for its answer to be taken, keeps
/// it.
fn end_paused(runs: Vec<(String, HeldHit)>) -> Vec<String> {
    runs.into_iter()
        .filter(|(_, hit)| hit.pause())
        .map(|(cell, _)| cell)
        .collect()
}

/// The schedule `id` of the store at `root` is gone: its run going on now is
/// ended there and then, an agent's as well as a script's that waits for the
/// computer, or goes on in it (WO-079, #1584).
///
/// A script's run is known here from before it first reads what it's to run.
/// So one that read that before the schedule went is ended by this, and one
/// that reads it after finds nothing. An agent's is known once its cell
/// started: whether its schedule is still there is asked after that. One that
/// was done already keeps its answer, which is delivered or kept as it was.
///
/// The runs this ended.
pub(crate) fn end_removed(root: &Path, id: &str) -> Vec<String> {
    let runs = pausable().of_schedule(root, id);
    runs.into_iter()
        .filter(|(_, hit)| {
            let went_on = hit.can_be_stopped();
            hit.remove() && went_on
        })
        .map(|(run, _)| run)
        .collect()
}

/// The runs of the store at `root` that go on without their owner now and
/// that they can still stop, the longest first (#1584).
pub(crate) fn runs_under_way(root: &Path) -> Vec<hatchling_core::ui::ScheduleRun> {
    pausable()
        .runs
        .iter()
        .filter(|one| one.root == root && one.hit.can_be_stopped())
        .map(|one| hatchling_core::ui::ScheduleRun {
            schedule_id: one.schedule.clone(),
            run: one.run.clone(),
            since: one.since,
        })
        .collect()
}

/// The owner of the store at `root` stops `run`, the one of `schedule` that
/// they saw going on, its whole tree, there and then, and no other (#1584).
/// Whether this ended it: not one that's over, or whose end was taken.
pub(crate) fn stop_scheduled(root: &Path, schedule: &str, run: &str) -> bool {
    let hit = pausable()
        .runs
        .iter()
        .find(|one| one.root == root && one.schedule == schedule && one.run == run)
        .map(|one| one.hit.clone());
    hit.is_some_and(|hit| hit.can_be_stopped() && hit.stop())
}

/// Whether `run` of the store at `root` is done, and waits to be looked at.
#[cfg(test)]
pub(crate) fn is_done(root: &Path, run: &str) -> bool {
    pausable()
        .runs
        .iter()
        .any(|one| one.root == root && one.run == run && one.hit.is_done())
}

/// How many times the owner of the store at `root` has paused since this
/// broker started (WO-070).
pub(crate) fn pauses_of(root: &Path) -> u64 {
    pausable()
        .pauses
        .iter()
        .find(|(held, _)| held == root)
        .map_or(0, |(_, count)| *count)
}

/// Whether the owner of the store at `root` has Hatchling paused now, by
/// their own pause and not for their being away, as far as this broker has
/// seen since it started.
pub(crate) fn owner_paused(root: &Path) -> bool {
    pausable().stops(root, true)
}

/// The owner of the store at `root` lifted their pause (WO-070): runs
/// launched from now run.
pub(crate) fn resume_runs(root: &Path) {
    pausable().paused.retain(|(held, _)| held != root);
}

impl std::fmt::Debug for CellRun<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CellRun")
            .field("run_dir", &self.run_dir)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

/// What makes a run's session configuration, from its token and its socket.
type Scoped<'a> = Box<dyn FnOnce(&str, SocketPath) -> Config + 'a>;

/// A launch's run cell for `request`, and what makes its session's
/// configuration, from one reading of its model ([`run_model`]): a switch
/// the owner makes after it is the next run's, never half of this one's.
pub(crate) fn launch_parts<'a>(
    config: &'a Config,
    request: &RunRequest,
    reach: &Reach,
) -> (ScheduledRun, impl FnOnce(&str, SocketPath) -> Config + 'a) {
    let request = reach.cut(request.clone());
    let (model, probed) = run_model(&config.scheduler);
    let mut run = scheduled_run_with(config, &request, model.clone(), probed);
    // Its agent is told that its chat is separate (WO-082), so it doesn't
    // offer what it can't, and isn't offered a page its session refuses.
    let own = reach.own(config, &request);
    run.chat_memory = own.map(|_| ChatMemory::Separate);
    // And that it may look in others too, not in which: a search says so.
    run.uses_others = !reach.uses(&request).is_empty();
    if let Some(tools) = run.tools.as_mut().filter(|_| request.side.is_some()) {
        tools.remove(&hatchling_core::run_tools::ToolGroup::Suggest);
    }
    let reach = reach.clone();
    let scoped = move |token: &str, socket: SocketPath| {
        scoped_config_with(config, &request, (&model, &reach), token, socket)
    };
    (run, scoped)
}

impl<'scope> Launcher for CellLauncher<'scope, '_> {
    type Run = CellRun<'scope>;

    fn launch(&self, request: RunRequest) -> Result<CellRun<'scope>, String> {
        self.launch_run(&request, &HeldHit::default())
    }

    fn launch_last(&self, request: RunRequest) -> Result<CellRun<'scope>, String> {
        let hit = HeldHit::default();
        hit.last_try();
        self.launch_run(&request, &hit)
    }
}

impl<'scope> CellLauncher<'scope, '_> {
    /// Starts the run `request` asks for, ended by `hit`.
    fn launch_run(&self, request: &RunRequest, hit: &HeldHit) -> Result<CellRun<'scope>, String> {
        self.launch_by(request, hit, |run, hit, scoped| {
            self.launch_cell(&request.schedule_id, run, hit, scoped)
        })
    }

    /// [`Self::launch_run`], its cell started by `start`: given the cell, what
    /// ends it, and what makes its session's configuration.
    fn launch_by<'a>(
        &'a self,
        request: &RunRequest,
        hit: &HeldHit,
        start: impl FnOnce(ScheduledRun, HeldHit, Scoped<'a>) -> Result<CellRun<'scope>, String>,
    ) -> Result<CellRun<'scope>, String> {
        let given = Given::now(self.config, self.key, request);
        let (run, scoped) = launch_parts(self.config, request, given.reach());
        let asks_apart = request.side.is_some() && given.asks_apart();
        let used_others = given.used_others();
        // Known before its session is there, so nothing it reads is missed
        // (#1506). The chat keeps count of its own.
        let known = (!request.chat).then(|| request.clone());
        let scoped = move |token: &str, socket: SocketPath| {
            if let Some(request) = &known {
                crate::outside_reads::began(token, request);
            }
            let mut config = scoped(token, socket);
            config.scheduler.asked_apart |= asks_apart;
            config.scheduler.used_others |= used_others;
            config
        };
        // Its cell runs before the chat can note what it was given.
        if request.chat {
            hit.waits_for_marks();
        }
        // Before it starts: what's cleared or changed once it goes on is
        // later than this.
        let note = crate::run_note::begins(self.config, self.key, request);
        let mut started = start(run, hit.clone(), Box::new(scoped))?;
        // A chat run's owner is there, and can stop it (WO-051); any other
        // runs without them, and their pause stops it (WO-070), as they can
        // from its schedule, or by removing that (#1584).
        if request.chat {
            started.stoppable = Some(Stoppable::new(&started.token, hit));
            started.given = Some(given);
        } else {
            started.pausable = Some(Pausable::of(
                &self.config.scheduler.root,
                (&request.schedule_id, &started.token),
                hit,
                request.keeps_running,
            ));
            started.note = note;
        }
        // Its session may ask for a follow-up, kept in the broker's store.
        if self.config.scheduler.enabled() {
            started.followups = Some((self.config.scheduler.root.clone(), self.key));
        }
        Ok(started)
    }

    /// Starts the seat of the background loop `name` (WO-058) in a fresh
    /// cell, its `packet` in its cell config, ended by `hit`, calling the
    /// model [`run_model`] resolved for it, which sized its packet.
    ///
    /// Its session is a scheduled run's with no grants, and it can't ask
    /// for a follow-up: the seat reads what it's given and hands back one
    /// output.
    pub(crate) fn launch_seat(
        &self,
        name: &str,
        packet: hatchling_core::seat::Packet,
        missed: bool,
        hit: HeldHit,
        (model, probed): (crate::model_choice::Server, Option<bool>),
    ) -> Result<CellRun<'scope>, String> {
        let request = seat_request(self.config, name, missed, &model);
        let mut run = scheduled_run_with(self.config, &request, model.clone(), probed);
        run.seat = Some(packet);
        run.max_steps = Some(SEAT_STEPS);
        self.launch_cell(&request.schedule_id, run, hit, |token, socket| {
            seat_config(self.config, &request, &model, token, socket)
        })
    }

    /// Starts `run` in a fresh cell with a connection of its own, serving
    /// its session under the configuration `scoped` makes from the run's
    /// token and the broker's socket path (which no run binds). Shared by
    /// scheduled runs and subagents, so every run cell is the same proven
    /// one. `hit` is what ends it: its own, or its parent's, for a child.
    pub(crate) fn launch_cell(
        &self,
        label: &str,
        run: ScheduledRun,
        hit: HeldHit,
        scoped: impl FnOnce(&str, SocketPath) -> Config,
    ) -> Result<CellRun<'scope>, String> {
        let token = run_token()?;
        let model = run.model_endpoint.clone().zip(run.model_name.clone());
        let kind = if run.subagent {
            CellKind::Subagent
        } else {
            CellKind::Run
        };
        let (run_dir, held) = make_run_dir(&self.env.run_root, &token)?;
        let cleanup = |error: String| {
            remove_run_dir(&run_dir);
            error
        };
        let ends_whole = run.seat.is_some();
        let cell_id: CellId = token
            .parse()
            .map_err(|err| cleanup(format!("run cell id: {err}")))?;
        let socket = self.config.socket.clone();
        let (run, timeout) = clocked(&self.env, run);
        let mut cell = CellConfig::for_run(
            &self.env.agent_bin,
            &token,
            &socket,
            self.config.agent_uid.as_u32(),
            run,
        )
        .map_err(|err| cleanup(format!("cannot configure the run cell: {err}")))?;
        cell.connected = true;
        // The helper hands the broker its end of the cell's connection on
        // this channel, its stdin.
        let (handoff, helper_end) = UnixStream::pair()
            .map_err(|err| cleanup(format!("cannot make the run's handoff channel: {err}")))?;
        let memory_kills = crate::memory_kills::MemoryKills::now(cell.cgroup.clone());
        let (cell, cgroup) = cell
            .supervised_cgroup()
            .map_err(|err| cleanup(format!("cannot prepare the run cgroup: {err}")))?;
        let run_config = scoped(&token, socket);
        let spec = serde_json::to_string(&cell)
            .map_err(|err| cleanup(format!("cannot encode the run cell: {err}")))?;
        let key = self.key;
        let stop = Arc::new(AtomicBool::new(false));
        let session_stop = Arc::clone(&stop);
        let session_hit = hit.clone();
        // What the run's end cuts its session's egress with (#657).
        let egress_cut = hatchling_egress::Cut::default();
        let session_cut = egress_cut.clone();
        // Counted before the cell starts, so there's no moment it has one
        // that isn't.
        let serving = hit.serving();
        let session = self.scope.spawn(move || {
            let _serving = serving;
            serve_run_session(
                &handoff,
                cell_id,
                &run_config,
                key,
                &session_stop,
                &session_hit,
                &session_cut,
            );
        });
        let started = Instant::now();
        let spawned = start_helper(&self.env.spawner, &spec, &run_dir, helper_end);
        let (child, output, errors) = match spawned {
            Ok(parts) => parts,
            Err(error) => {
                stop.store(true, Ordering::Release);
                egress_cut.cut();
                let _ = session.join();
                return Err(cleanup(error));
            }
        };
        // Held once it exists: a hit that landed first kills it here.
        let child = Arc::new(child);
        hit.hold(&child);
        tracing::info!(label = %label, run = %token, "run cell started");
        let running = Some(crate::machine::Running::start(&token, kind, &cell.limits));
        Ok(CellRun {
            child,
            cgroup,
            started,
            timeout,
            output,
            errors: Some(errors),
            session: Some(session),
            stop,
            egress_cut,
            run_dir,
            held: Some(held),
            token,
            done: false,
            ends_whole,
            ending: None,
            running,
            hit,
            followups: None,
            unheld: None,
            hold_again: None,
            stoppable: None,
            pausable: None,
            given: None,
            note: None,
            model,
            memory_kills,
        })
    }
}

/// Whether a run that exited `code` failed in a way the capability probe
/// exists to catch: its model doesn't call tools, misused them, or said
/// nothing (WO-061); or its server refused a request as it was written,
/// as a thinking setting it doesn't take (WO-063).
fn model_failed(code: i32) -> bool {
    use hatchling_core::run_failure::RunFailure;
    matches!(
        RunFailure::from_code(code),
        Some(
            RunFailure::ModelIncapable
                | RunFailure::ToolsMisused
                | RunFailure::ModelSilent
                | RunFailure::RequestRefused
        )
    )
}

/// The status a run is told to have ended with whose agent exited `code`:
/// that one, or, when the agent got no answer from its model and the broker
/// saw its server give one that says why, what the server `said` (#1276).
/// The two statuses for that are the broker's own: from an agent, either says
/// no more than that it got no answer.
fn explained(code: i32, said: Option<crate::held_check::ServerSaid>) -> i32 {
    use crate::held_check::ServerSaid;
    use hatchling_core::run_failure::RunFailure;
    let unanswered = matches!(
        RunFailure::from_code(code),
        Some(RunFailure::ModelUnavailable | RunFailure::NoSuchModel | RunFailure::ServerFault)
    );
    if !unanswered {
        return code;
    }
    let failure = match said {
        Some(ServerSaid::NoSuchModel) => RunFailure::NoSuchModel,
        Some(ServerSaid::Fault) => RunFailure::ServerFault,
        None => RunFailure::ModelUnavailable,
    };
    i32::from(failure.code())
}

impl CellRun<'_> {
    /// What the run came to, once it's over, its [`Run::ending`] set.
    fn poll_result(&mut self) -> Option<Result<String, String>> {
        let timeout = self.timeout.as_secs();
        let wait = self
            .hold_again
            .map(|again| again.saturating_duration_since(Instant::now()));
        if wait.is_some_and(|wait| !wait.is_zero()) {
            return None;
        }
        let end = match self.unheld.take() {
            Some(end) => end,
            None => self.poll_end()?,
        };
        let stopped = matches!(
            end,
            RunEnd::Stopped(_) | RunEnd::OwnerStopped | RunEnd::Paused
        );
        let used_up = self.put_back_until(matches!(end, RunEnd::Paused));
        if stopped && !self.hold_followups() {
            // Not over until they're held: a follow-up left free would run
            // on its own, another run of tries with nobody asked.
            self.unheld = Some(end);
            self.hold_again = Instant::now().checked_add(HOLD_AGAIN);
            return None;
        }
        Some(match end {
            RunEnd::Exited {
                code: 0, output, ..
            } => self.said(output),
            // An answer all the same: the agent says its steps ran out
            // as it gave it, and whoever asked can be told so.
            RunEnd::Exited { code, output, .. }
                if hatchling_core::run_failure::answered_at_a_limit(code) =>
            {
                self.ending = Some(hatchling_scheduler::Ending::Exited(code));
                self.said(output)
            }
            // Its owner isn't there to be told, and it isn't begun again
            // until the key is taken (#1444). The broker saw the refusal
            // itself: the agent's status isn't asked. One the pause stopped
            // after that keeps its turn too, unless it had done something.
            RunEnd::Exited { .. } | RunEnd::Paused
                if self.pausable.is_some()
                    && self.hit.key_refused()
                    && !(matches!(end, RunEnd::Paused) && self.hit.acted()) =>
            {
                let acted = self.hit.acted();
                tracing::warn!(run = %self.token, acted, "the run ended as its model's provider refused Hatchling's key");
                self.ending = Some(hatchling_scheduler::Ending::KeyRefused { acted });
                Err(String::from(crate::chat_run::KEY_REFUSED))
            }
            // Nor before the time its provider gave.
            RunEnd::Paused | RunEnd::Exited { .. } if used_up.is_some() => {
                tracing::warn!(run = %self.token, "the run ended as its model's calls are used up");
                self.ending = used_up;
                Err(String::from(crate::chat_run::CALLS_USED_UP))
            }
            RunEnd::Exited { code, errors, .. } => {
                let told = explained(code, self.hit.server_said());
                self.ending = Some(hatchling_scheduler::Ending::Exited(told));
                if model_failed(code) {
                    if let Some((endpoint, name)) = &self.model {
                        crate::probe_memory::forget(endpoint, name);
                    }
                }
                Err(format!(
                    "the run exited {code}: {}",
                    String::from_utf8_lossy(&errors).trim()
                ))
            }
            RunEnd::OutOfMemory => {
                self.ending = Some(hatchling_scheduler::Ending::OutOfMemory);
                Err(String::from("the run ran out of memory"))
            }
            RunEnd::TimedOut => {
                self.ending = Some(hatchling_scheduler::Ending::TimedOut);
                Err(format!("the run timed out after {timeout} s"))
            }
            RunEnd::Stopped(to) => {
                self.ending = Some(hatchling_scheduler::Ending::Stopped(to));
                Err(String::from(crate::chat_run::stopped_told(to)))
            }
            RunEnd::OwnerStopped => {
                self.ending = Some(hatchling_scheduler::Ending::OwnerStopped);
                Err(String::from(crate::chat_run::YOU_STOPPED))
            }
            RunEnd::Paused => {
                self.ending = Some(hatchling_scheduler::Ending::Paused);
                Err(String::from(crate::chat_run::YOU_PAUSED))
            }
            RunEnd::Failed(reason) => Err(reason),
        })
    }
}

impl Run for CellRun<'_> {
    fn poll(&mut self) -> Option<Result<String, String>> {
        let result = self.poll_result()?;
        if let Some(note) = self.note.take() {
            let model = self.model.as_ref();
            let model = model.map(|(endpoint, name)| (endpoint.as_str(), name.as_str()));
            note.ended(&self.token, model, &result, self.ending);
        }
        Some(result)
    }

    fn ending(&self) -> Option<hatchling_scheduler::Ending> {
        self.ending
    }

    fn cell_id(&self) -> Option<String> {
        Some(self.token.clone())
    }

    /// First whether its chat still shares what it was started with: once it's
    /// marked its session answers, and one that's over is never marked.
    fn begun(&self) {
        if let Some(given) = &self.given {
            given.look_again(&self.token, &self.hit);
        }
        if !self.hit.over() {
            self.hit.marked();
        }
    }

    fn server(&self) -> Option<String> {
        let (endpoint, _) = self.model.as_ref()?;
        crate::model_choice::destination(endpoint)
    }

    fn apart(&self) -> bool {
        let given = self.given.as_ref();
        given.is_some_and(|given| given.reach().is_separate())
    }

    fn answered(&self) -> bool {
        self.hit.had_answer()
    }
}

/// How a run cell ended, as it ended: for callers that need more than
/// the dispatcher's text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunEnd {
    /// The cell exited with `code`, having written `output` and `errors`.
    Exited {
        /// The exit code.
        code: i32,
        /// Everything it wrote to stdout.
        output: Vec<u8>,
        /// The kept stderr.
        errors: Vec<u8>,
    },
    /// It ran past its time bound and was killed.
    TimedOut,
    /// The kernel stopped it, for want of memory (#1335).
    OutOfMemory,
    /// Its agent tried to send a secret here, or one in its tree did, and
    /// it's over, whatever it wrote.
    Stopped(hatchling_scheduler::SentTo),
    /// Its owner stopped it, from the app, and it's over, whatever it
    /// wrote (WO-051).
    OwnerStopped,
    /// Its owner paused Hatchling as it ran, and it's over, whatever it
    /// wrote (WO-070).
    Paused,
    /// It could not be waited on.
    Failed(String),
}

impl CellRun<'_> {
    /// How a run nobody waits for ends that exited, or was `paused`, when its
    /// model's calls were used up before one was answered. None when it did
    /// something, or was paused on its last try, which wasn't over then: it
    /// ends as any that failed, or that the pause stopped.
    fn put_back_until(&self, paused: bool) -> Option<hatchling_scheduler::Ending> {
        let counts = self.pausable.is_some() && !self.hit.acted();
        let until = self.hit.used_up().filter(|_| counts)?;
        let last = paused && self.hit.is_last_try();
        (!last).then_some(hatchling_scheduler::Ending::CallsUsedUp { until })
    }

    /// Holds, for the owner, each follow-up this run asked for that hasn't
    /// run: it was stopped, for a secret, by them or by their pause. Whether they're all
    /// held: `false` while the store can't, to try again.
    fn hold_followups(&self) -> bool {
        let Some((root, key)) = &self.followups else {
            return true;
        };
        match crate::SealedScheduleStore::new(root, *key).hold_asked_by(&self.token) {
            Ok(held) => {
                for followup in held {
                    tracing::warn!(run = %self.token, %followup, "a stopped run's follow-up is held for the owner");
                }
                true
            }
            Err(error) => {
                tracing::error!(run = %self.token, %error, "a stopped run's follow-ups not held yet: tried again");
                false
            }
        }
    }

    /// What the run says with its `output`: its answer, or what's read whole
    /// or not at all.
    fn said(&self, output: Vec<u8>) -> Result<String, String> {
        if self.ends_whole {
            captured(output)
        } else {
            answer_of(output)
        }
    }

    /// The run's token: its cell id and directory name.
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// How the run ended, once it has; `None` while it runs, and after
    /// its end was taken. Past its timeout it is killed and ends
    /// [`RunEnd::TimedOut`]; after a hit, [`RunEnd::Stopped`], and after
    /// its owner's Stop, [`RunEnd::OwnerStopped`], and after their pause,
    /// [`RunEnd::Paused`].
    pub(crate) fn poll_end(&mut self) -> Option<RunEnd> {
        if self.done {
            return None;
        }
        // Expired once the elapsed time reaches the timeout: `checked_sub`
        // is `Some` exactly then.
        let expired = self.started.elapsed().checked_sub(self.timeout).is_some();
        let waited = self.child.try_wait();
        // Asked after the wait, so a hit or a Stop before the cell's exit
        // is seen here and its cell is reaped. It's not the last word: see
        // `ended`.
        if let Some(stopped) = self.stopped() {
            if !matches!(waited, Ok(Some(_))) {
                let _ = self.child.terminate();
                let _ = self.child.wait_deadline(REAP_AFTER_KILL);
            }
            let _ = self.teardown();
            return Some(stopped);
        }
        let end = match waited {
            Ok(Some(exit)) => {
                let (output, errors) = self.teardown();
                RunEnd::Exited {
                    code: exit.code,
                    output,
                    errors,
                }
            }
            Ok(None) if !expired => return None,
            Ok(None) => {
                let _ = self.child.terminate();
                let _ = self.child.wait_deadline(REAP_AFTER_KILL);
                let _ = self.teardown();
                RunEnd::TimedOut
            }
            Err(err) => {
                let _ = self.teardown();
                RunEnd::Failed(format!("cannot wait on the run: {err}"))
            }
        };
        Some(self.ended(end))
    }

    /// How a run ends that seemed to end as `end` says, its teardown done.
    ///
    /// A hit is only certain now. A cell can send its last frame and exit
    /// at once, so it's seen gone with that frame still in the keeper's
    /// check, and the hit lands only as the session finishes. The teardown
    /// joins the session, so by here nothing is left to land one, and what
    /// the run wrote isn't delivered.
    ///
    /// One that was killed, and not by Hatchling, as the kernel counted one
    /// more program stopped for want of memory, was stopped for that.
    ///
    /// What a run without its owner came to goes on its way from here, so a
    /// Stop that comes later is told that it's over (#1584).
    fn ended(&self, end: RunEnd) -> RunEnd {
        if self.pausable.is_some() {
            self.hit.settle();
        }
        if let Some(stopped) = self.stopped() {
            return stopped;
        }
        if matches!(end, RunEnd::Exited { code, .. } if self.memory_kills.ended(code)) {
            return RunEnd::OutOfMemory;
        }
        end
    }

    /// How the run's tree was stopped, if it was: on a hit, which comes
    /// first, by its owner, or by their pause.
    fn stopped(&self) -> Option<RunEnd> {
        self.hit
            .seen()
            .map(RunEnd::Stopped)
            .or_else(|| self.hit.stopped().then_some(RunEnd::OwnerStopped))
            .or_else(|| self.hit.paused().then_some(RunEnd::Paused))
    }

    /// Kills the run now, and returns what it had written to stdout.
    pub(crate) fn kill(&mut self) -> Vec<u8> {
        if self.done {
            return Vec::new();
        }
        let _ = self.child.terminate();
        let _ = self.child.wait_deadline(REAP_AFTER_KILL);
        self.teardown().0
    }

    /// Ends the run: its session, its output, its directory. Returns
    /// its stdout and kept stderr.
    fn teardown(&mut self) -> (Vec<u8>, Vec<u8>) {
        self.done = true;
        drop(self.running.take());
        drop(self.cgroup.take());
        // A run that never connected leaves its session waiting to
        // accept: the flag ends that wait.
        self.stop.store(true, Ordering::Release);
        // A session forwarding a model call waits for no answer: nobody
        // will read it, and the call is dropped upstream (#657).
        self.egress_cut.cut();
        if let Some(session) = self.session.take() {
            let _ = session.join();
        }
        let output = self
            .output
            .recv_timeout(REAP_AFTER_KILL)
            .unwrap_or_default();
        let errors = self
            .errors
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        remove_run_dir(&self.run_dir);
        drop(self.held.take());
        // Its session is gone, so it can ask for nothing more.
        crate::schedule_ops::release_followup(&self.token);
        (output, errors)
    }
}

impl Drop for CellRun<'_> {
    fn drop(&mut self) {
        // The session must not outlive the run, whatever `finish` did:
        // an unstopped session would pin the dispatcher's scope.
        self.stop.store(true, Ordering::Release);
        let _ = self.kill();
    }
}

/// What a run printed, as far as it's read: the bound, the newline after it,
/// and one byte more, which says there was more.
fn printed(pipe: impl std::io::Read) -> Vec<u8> {
    let most = u64::try_from(MAX_RUN_OUTPUT_BYTES + 2).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    let _ = pipe.take(most).read_to_end(&mut bytes);
    bytes
}

/// Whether `output` is over the bound, the newline it ends with not counted.
fn is_over(output: &[u8]) -> bool {
    let said = output.strip_suffix(b"\n").unwrap_or(output);
    said.len() > MAX_RUN_OUTPUT_BYTES
}

/// A run's output: UTF-8, within the bound, trimmed.
pub(crate) fn captured(output: Vec<u8>) -> Result<String, String> {
    if is_over(&output) {
        return Err(format!(
            "the run's output exceeds {MAX_RUN_OUTPUT_BYTES} bytes"
        ));
    }
    String::from_utf8(output)
        .map(|text| text.trim().to_owned())
        .map_err(|_| String::from(NOT_UTF8))
}

/// Why output that isn't text is refused.
const NOT_UTF8: &str = "the run's output is not UTF-8";

/// A run's answer: its output, and over the bound its beginning with a line
/// that says it was longer (#1599). Only as much was read as shows that, so
/// its last character may be cut through.
fn answer_of(mut output: Vec<u8>) -> Result<String, String> {
    if !is_over(&output) {
        return captured(output);
    }
    if let Err(error) = std::str::from_utf8(&output) {
        if error.error_len().is_none() {
            output.truncate(error.valid_up_to());
        }
    }
    String::from_utf8(output)
        .map(|read| hatchling_core::answer::longer_than_read(&read))
        .map_err(|_| String::from(NOT_UTF8))
}

/// The skills a run reaches in a process that published none (a test's).
static NO_SKILLS: std::sync::LazyLock<crate::Skills> =
    std::sync::LazyLock::new(crate::Skills::default);

/// Bytes of a run's token, its cell id and directory name: `run-` and 24
/// hex digits, which is 96 random bits.
pub const RUN_TOKEN_LEN: usize = 4 + 24;

/// A fresh run directory name.
fn run_token() -> Result<String, String> {
    let token = crate::approval::random_hex("run-")
        .map_err(|err| format!("run entropy unavailable: {err}"))?;
    Ok(token.chars().take(RUN_TOKEN_LEN).collect())
}

/// The model a run started now calls, under `scheduler`, and whether it
/// passed the capability probe as the broker saw it (WO-061), so its agent
/// needn't ask again. Every run's model comes from here, a subagent's too:
/// its server, its name and how hard it thinks, as the owner chose (WO-063,
/// #921).
pub(crate) fn run_model(
    scheduler: &SchedulerConfig,
) -> (crate::model_choice::Server, Option<bool>) {
    let model = crate::model_choice::server(scheduler);
    let probed = crate::probe_memory::launched(
        model.endpoint.as_deref(),
        model.name.as_deref(),
        (model.reasoning, model.api),
        Timestamp::now().as_second(),
    );
    (model, probed)
}

/// The run cell's part of `request`, under the scheduler's model
/// settings in `config`: what its agent is told about the run, a chat
/// turn included.
#[cfg(test)]
fn scheduled_run(config: &Config, request: &RunRequest) -> ScheduledRun {
    let (model, model_probed) = run_model(&config.scheduler);
    scheduled_run_with(config, request, model, model_probed)
}

/// [`scheduled_run`], calling `model`, which passed the capability probe
/// as `model_probed` says: as a launch resolved it, once.
fn scheduled_run_with(
    config: &Config,
    request: &RunRequest,
    model: crate::model_choice::Server,
    model_probed: Option<bool>,
) -> ScheduledRun {
    // What the run is given of the conversation, within the bounds of the
    // window it's told (#595): those its agent reads it by. The records of
    // the runs it continues (WO-053) are fitted first, to their share of
    // the history's room, and the history is given what they leave.
    let bounds = hatchling_core::conversation::Bounds::for_window(model.context_window);
    let records = hatchling_core::run_record::fitted(
        &request.records,
        hatchling_core::run_record::carried_budget(bounds.history_bytes),
    );
    // And what schedules said (#1506), to its own share.
    let schedules_said = hatchling_core::schedule_said::fitted(
        &request.schedules_said,
        hatchling_core::schedule_said::MOST_OF_ALL,
    );
    let given = hatchling_core::conversation::Conversation {
        earlier: request.earlier.clone(),
        exchanges: request.history.clone(),
    }
    .within(&hatchling_core::conversation::Bounds {
        history_bytes: bounds
            .history_bytes
            .saturating_sub(hatchling_core::run_record::carried_bytes(&records))
            .saturating_sub(hatchling_core::schedule_said::bytes(&schedules_said)),
        ..bounds
    });
    ScheduledRun {
        // A run for the owner's Feed page writes a post from their prompt.
        task: if request.channel == crate::feed_page::FEED_PAGE {
            crate::feed_page::task(&request.task)
        } else if request.channel == crate::suggestions::IDEAS_PAGE {
            crate::suggestions::task(&request.task)
        } else {
            request.task.clone()
        },
        missed: request.missed,
        due: request.due.as_second(),
        model_endpoint: model.endpoint,
        model_name: model.name,
        model_reasoning: model.reasoning,
        model_api: model.api,
        model_probed,
        model_context_window: model.context_window,
        depth: request.depth,
        event: request.event.clone(),
        max_steps: None,
        deadline: None,
        token_budget: None,
        cached_share: CachedShare::FULL,
        subagent: false,
        chat: request.chat,
        // As its launch says, which knows what its chat shares.
        chat_memory: None,
        uses_others: false,
        history: given.exchanges,
        earlier: given.earlier,
        records,
        schedules_said,
        builders: run_artifacts(config, request).builders,
        // When it starts, said on this machine, so its agent never guesses
        // the day.
        now: hatchling_scheduler::clock::machine_stamp(Timestamp::now()),
        tools: Some(run_tools(
            config,
            &request.grants,
            crate::room_ops::offered(request.chat, crate::room_ops::open),
        )),
        seat: None,
    }
}

/// The tool groups `config` turns on, for a run holding `grants` to offer
/// its model: the web and search as the operator set them, the browser if
/// one was set up, skills if a skills directory was, reading the owner's
/// goals if there's a goals store and the run may read it, and asking to
/// keep something in their memory if there's a memory store and the run
/// may ask. Its own computer, the Room, if `room` says it is offered one
/// ([`crate::room_ops::offered`]), and with it handing the owner a file,
/// if the operator gave the broker a Library (WO-041).
pub(crate) fn run_tools(
    config: &Config,
    grants: &[ScheduleGrant],
    room: bool,
) -> std::collections::BTreeSet<hatchling_core::run_tools::ToolGroup> {
    use hatchling_core::run_tools::ToolGroup;
    let reads_goals = grants.contains(&ScheduleGrant::Goals {
        action: String::from(GoalsAction::QueryGoals.name()),
    });
    let proposes = grants.contains(&ScheduleGrant::Memory {
        scope: String::from("user"),
        action: String::from(MemoryAction::Propose.name()),
    });
    let posts = grants.contains(&ScheduleGrant::ChannelSend {
        channel: String::from(crate::schedule_proposals::CHANNEL),
    }) && config
        .channels
        .iter()
        .any(|channel| channel == crate::schedule_proposals::CHANNEL);
    [
        (ToolGroup::Web, config.web.enabled),
        (ToolGroup::Search, config.web.search),
        (
            ToolGroup::Browser,
            crate::browser_ops::configured().is_some(),
        ),
        (ToolGroup::Skills, config.skills.is_enabled()),
        (
            ToolGroup::Goals,
            reads_goals && !config.goals.root.as_os_str().is_empty(),
        ),
        (
            ToolGroup::Memory,
            proposes && !config.memory.root.as_os_str().is_empty(),
        ),
        (ToolGroup::Schedule, posts && config.scheduler.enabled()),
        (
            ToolGroup::Suggest,
            (posts || grants.contains(&crate::schedule_ops::ideas_send()))
                && config.scheduler.enabled(),
        ),
        (ToolGroup::Room, room),
        (
            ToolGroup::Files,
            room && !config.scheduler.library.as_os_str().is_empty(),
        ),
    ]
    .into_iter()
    .filter_map(|(group, on)| on.then_some(group))
    .collect()
}

/// What a run with nobody there doesn't have: the owner's signed-in
/// profiles and the sign-ins filled into them (WO-030).
fn unattended(run: &mut Config) {
    run.web.profiles = PathBuf::new();
    run.web.credentials = PathBuf::new();
}

/// A run's Library (WO-041): the broker's, for a chat run, which gives
/// the owner a file with its person there; none for any other run. Nor for
/// a side chat's (WO-078): what it handed over would be counted as the main
/// chat's.
fn run_library(config: &Config, request: &RunRequest) -> PathBuf {
    if request.chat && request.side.is_none() {
        config.scheduler.library.clone()
    } else {
        PathBuf::new()
    }
}

/// The hosts a run calling `model` may reach of its `grants`: of the
/// operator's model servers ([`crate::model_choice::destinations`]),
/// `model`'s alone, and any other host as granted.
fn run_egress(
    scheduler: &SchedulerConfig,
    grants: &[ScheduleGrant],
    model: &crate::model_choice::Server,
) -> Vec<String> {
    let own = model
        .endpoint
        .as_deref()
        .and_then(crate::model_choice::destination);
    let models = crate::model_choice::destinations(scheduler);
    grants
        .iter()
        .filter_map(|grant| match grant {
            ScheduleGrant::Egress { destination } => Some(destination.clone()),
            ScheduleGrant::Vault { .. }
            | ScheduleGrant::Memory { .. }
            | ScheduleGrant::Goals { .. }
            | ScheduleGrant::ChannelSend { .. } => None,
        })
        .filter(|destination| own.as_ref() == Some(destination) || !models.contains(destination))
        .collect()
}

/// A run's build store (WO-032): for a chat run, when the operator named
/// builders, the broker's with ideas alone, and no workspace or review
/// policy to deliver by. Every other run has none, a side chat's among them
/// (WO-078).
fn run_artifacts(config: &Config, request: &RunRequest) -> ArtifactConfig {
    if request.chat
        && request.side.is_none()
        && config.artifacts.enabled()
        && !config.artifacts.builders.is_empty()
    {
        ArtifactConfig {
            workspace: None,
            policy: None,
            ideas_only: true,
            ..config.artifacts.clone()
        }
    } else {
        ArtifactConfig::disabled()
    }
}

/// Removes a run's directory through `remove_tree` (WO-024): it holds
/// the helper's staging, whose mounts it never enters.
fn remove_run_dir(dir: &Path) {
    let _ = hatchling_sys::remove_dir_tree(dir);
}

/// Makes the run's own directory, owner-only, under `root`.
fn make_run_dir(root: &Path, token: &str) -> Result<(PathBuf, hatchling_sys::HeldLock), String> {
    hatchling_sys::ensure_private_dir(root)
        .map_err(|err| format!("cannot prepare the run root {}: {err}", root.display()))?;
    let dir = root.join(token);
    let held = crate::sweep::made_and_held(&dir, hatchling_sys::create_private_dir)?;
    Ok((dir, held))
}

/// How often a run's session checks for its connection or its stop.
const ACCEPT_POLL: Duration = Duration::from_millis(50);

/// How long a chat run's session waits for the chat to note what the run was
/// given, before it answers. The chat does it as soon as the run has started;
/// what it waits for there is the disk, and the key's keeper.
const MARKED_WITHIN: Duration = Duration::from_secs(30);

/// Whether the session of the run in `cell` answers it, once the chat noted
/// what it was given: not when it's stopped before that. When that isn't
/// there `within` the time, it's answered as one of which nothing can be told.
/// In a side chat it isn't then, nor when it was over first, going by its
/// `config`: nothing looked again at whether that chat still shares what the
/// run was started with (WO-082).
fn answers(
    config: &Config,
    hit: &HeldHit,
    stop: &AtomicBool,
    cell: &str,
    within: Duration,
) -> bool {
    if hit.until_marked(stop, within) {
        return true;
    }
    if config.scheduler.side_chat.is_some() {
        tracing::warn!("a side chat's run isn't answered: what it was given isn't noted");
        return false;
    }
    if hit.over() {
        return true;
    }
    if stop.load(Ordering::Acquire) {
        return false;
    }
    tracing::warn!(
        "a run is answered before what it was given is noted: it counts as one that read from outside"
    );
    crate::conversation_taint::unsure(cell);
    true
}

/// Serves the one session a run gets, on the connection its helper sends
/// on `handoff`, as the run's cell `cell_id`. Returns once `stop` is set
/// without a connection, or the helper goes without sending one: a run
/// that never connects must not pin its session thread. A hit in the
/// session is left in `hit`, for what watches the run.
fn serve_run_session(
    handoff: &UnixStream,
    cell_id: CellId,
    config: &Config,
    key: &dyn OpensStores,
    stop: &AtomicBool,
    hit: &HeldHit,
    cut: &hatchling_egress::Cut,
) {
    if let Err(error) = handoff.set_read_timeout(Some(ACCEPT_POLL)) {
        tracing::warn!(%error, "scheduled run handoff setup failed");
        return;
    }
    let connection = loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        match hatchling_sys::net::recv_fd(handoff.as_fd()) {
            Ok(fd) => break UnixStream::from(fd),
            Err(hatchling_sys::Error::Net { source, .. })
                if matches!(
                    source.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => {
                tracing::debug!(%error, "scheduled run ended before its connection");
                return;
            }
        }
    };
    if !answers(config, hit, stop, cell_id.as_str(), MARKED_WITHIN) {
        return;
    }
    // The cell's pid lives in the helper; the audit trail has its id.
    let cell = AgentCell {
        connection,
        cell_id,
        pid: 0,
        hit: hit.clone(),
    };
    if let Err(error) = crate::serve::serve_run_connection(
        &cell,
        config,
        key,
        crate::skills::live().unwrap_or(&NO_SKILLS),
        cut,
    ) {
        session_ended(&error, stop.load(Ordering::Acquire), &cell.cell_id);
    }
}

/// Logs that the session of the run in `cell_id` ended over `error`: as a
/// warning when the broker ended it and nobody had `stopped` the run. The
/// owner usually hears only that something went wrong, or that the model couldn't
/// be reached.
fn session_ended(error: &Error, stopped: bool, cell_id: &CellId) {
    // Escaped: a protocol error can quote what the cell sent.
    tracing::debug!(?error, "scheduled run session ended");
    // The broker stopped waiting for its hello, on a connection still there.
    let silent = matches!(error, Error::HandshakeIo { source } if matches!(
        source.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));
    // Otherwise the connection is gone, as when a run is over.
    let gone = matches!(error, Error::SessionIo { .. } | Error::HandshakeIo { .. }) && !silent;
    if stopped || gone {
        return;
    }
    let why = if silent {
        "it didn't say hello in time"
    } else if matches!(
        error,
        Error::SessionProtocol { .. } | Error::HandshakeProtocol { .. }
    ) {
        "it sent what the protocol doesn't allow"
    } else {
        "something of the broker's own failed"
    };
    // Never the error's own words here: the line above has them.
    tracing::warn!(%cell_id, why, "the broker ended a run's session");
}

type Started = (Process, mpsc::Receiver<Vec<u8>>, JoinHandle<Vec<u8>>);

/// Starts the helper under the backend's supervision, with its output
/// captured and `handoff` as its stdin, for the cell's connection.
fn start_helper(
    spawner: &Path,
    spec: &str,
    run_dir: &Path,
    handoff: UnixStream,
) -> Result<Started, String> {
    let started = crate::spawner::start_helper(
        spawner,
        crate::spawner::HelperKind::AgentRun,
        spec,
        run_dir,
        crate::spawner::Input::Fd(OwnedFd::from(handoff)),
        true,
    )?;
    let child = started.process;
    let stdout = started.stdout;
    let stderr = Some(started.stderr);
    let (sender, output) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(stdout.map_or_else(Vec::new, printed));
    });
    let errors = std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = (&mut pipe).take(STDERR_KEEP).read_to_end(&mut kept);
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        }
        kept
    });
    Ok((child, output, errors))
}

/// The time until the next tick: [`TICK_OFFSET_SECS`] past the next
/// minute boundary after `now`.
#[must_use]
pub fn until_next_tick(now: Timestamp) -> Duration {
    let second = now.as_second();
    let next = (second.div_euclid(60) + 1) * 60 + TICK_OFFSET_SECS;
    let whole = u64::try_from(next - second).unwrap_or(0);
    let nanos = u64::try_from(now.subsec_nanosecond()).unwrap_or(0);
    Duration::from_secs(whole).saturating_sub(Duration::from_nanos(nanos))
}

/// What starts the dispatcher's runs, a launcher in a launcher: a script its
/// owner approved is the broker's to run (WO-079), a feed is answered by the
/// broker, and every other run gets its own cell. What asks a run anything
/// asks through all of them, so each has to pass it on (#1482).
pub(crate) fn dispatchers<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    config: &'env Config,
    key: &'env dyn OpensStores,
    hub: Option<&'env LocalHub>,
    env: RunEnv,
) -> impl Launcher {
    let cells = CellLauncher::new(scope, config, key, env);
    let feeds = crate::feed_run::FeedLauncher::new(config, cells);
    crate::script_run::ScriptLauncher::new(scope, config, key, hub, feeds)
}

/// The dispatcher loop: tick after each minute boundary, forever, with
/// the real launcher, store, and delivery.
pub fn dispatch_forever<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    config: &'env Config,
    key: &'env dyn OpensStores,
    chats: crate::Chats<'env>,
    env: RunEnv,
) -> ! {
    let memory = crate::memory_seat::MemoryLauncher::new(
        CellLauncher::new(scope, config, key, env.clone()),
        config,
        key,
    );
    let launcher = dispatchers(scope, config, key, chats.main, env);
    let mut minutes = Minutes::starting(config, key);
    loop {
        // A run's end is taken as it ends, not at the next tick: a restart
        // between would hold its schedule for the owner (#1281).
        between_ticks(
            until_next_tick(Timestamp::now()),
            GATHER_EVERY,
            || match gather_in(
                &mut minutes.dispatcher,
                config,
                key,
                chats,
                &launcher,
                Timestamp::now(),
            ) {
                Ok(report) => {
                    crate::app_stream::stream(config).tell(&report);
                }
                Err(error) => {
                    tracing::error!(%error, "an ended run's result waits for the next tick");
                }
            },
        );
        minutes.each(config, key, chats, &launcher, &memory, Timestamp::now());
    }
}

/// What the broker keeps from one minute's look at what's due to the next.
struct Minutes<R, B> {
    dispatcher: Dispatcher<R>,
    /// The fires an earlier broker left that aren't held yet.
    left: Option<Vec<String>>,
    /// Hatchling's own background loops (WO-054): the memory loop (WO-058).
    /// The clock also records the broker's uptime.
    background: hatchling_scheduler::background::Clock<B>,
    held: crate::held_notice::HeldNotice,
    refused: crate::model_hold::Notice,
}

impl<R: Run, B: hatchling_scheduler::background::Run> Minutes<R, B> {
    /// As the broker starts. Fires an earlier one left claimed or running are
    /// of unknown outcome now: each holds its schedule until the owner
    /// resolves or retries it, and none is run again on its own (WO-025).
    /// What couldn't be held is tried again before each tick. None runs until
    /// it's known which were left; after that, only those not held yet don't
    /// (#1293).
    fn starting(config: &Config, key: &dyn OpensStores) -> Self {
        Self {
            dispatcher: Dispatcher::default(),
            left: left_held(None, config, key, |_| false),
            background: hatchling_scheduler::background::Clock::new(crate::background_ops::loops()),
            held: crate::held_notice::HeldNotice::default(),
            refused: crate::model_hold::Notice::default(),
        }
    }

    /// The minute at `now`: the owner's schedules and hooks, what they're to
    /// be told, then Hatchling's own loops.
    fn each<L, M>(
        &mut self,
        config: &Config,
        key: &dyn OpensStores,
        chats: crate::Chats<'_>,
        launcher: &L,
        memory: &M,
        now: Timestamp,
    ) where
        L: Launcher<Run = R>,
        M: hatchling_scheduler::background::Launcher<Run = B>,
    {
        // Past the owner's away setting, Hatchling pauses itself, once,
        // before the tick reads the pause (WO-070).
        crate::away::check(&config.scheduler, key, now);
        let Self {
            dispatcher, left, ..
        } = self;
        *left = left_held(left.take(), config, key, |id| dispatcher.runs(id));
        let ticked = left
            .is_some()
            .then(|| dispatch_in(dispatcher, config, key, chats, launcher, now));
        match ticked.transpose() {
            Ok(None) => {}
            Ok(Some(report)) => {
                // The owner's app shows each run start and end.
                crate::app_stream::stream(config).tell(&report);
                tracing::debug!(?report, "scheduler tick");
            }
            Err(error) => tracing::error!(%error, "scheduler tick failed"),
        }
        // Paused or not, the owner hears of what waits for them (#1281).
        self.held.look(
            config,
            key,
            not_held(self.left.as_deref(), self.dispatcher.unsettled()),
            now,
        );
        match crate::background_ops::tick_once(
            &mut self.background,
            &config.scheduler,
            key,
            chats.main,
            memory,
            now,
        ) {
            Ok(report) => tracing::debug!(?report, "background tick"),
            Err(error) => tracing::error!(%error, "background tick failed"),
        }
        // Once a refusal, whatever waits for it (#1444).
        self.refused.look(config, now);
    }
}

/// Waits for `wait`, calling `look` every `every` of it, and as it ends.
fn between_ticks(wait: Duration, every: Duration, mut look: impl FnMut()) {
    let from = Instant::now();
    loop {
        // Looked at once more though the last look went past the end.
        let left = wait.saturating_sub(from.elapsed());
        std::thread::sleep(left.min(every));
        look();
        if left <= every {
            return;
        }
    }
}

/// The fires an earlier broker left in flight that aren't held yet, once
/// they've been tried again: `None` until it's known which were left. After
/// that only those in `left` are looked for, as any other in flight is this
/// broker's own: so is one that `runs`, held all the same and retried since.
pub(crate) fn left_held(
    mut left: Option<Vec<String>>,
    config: &Config,
    key: &dyn OpensStores,
    runs: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    if let Some(left) = left.as_mut() {
        left.retain(|id| !runs(id));
    }
    if left.as_ref().is_some_and(Vec::is_empty) {
        return left;
    }
    hold_in_flight(config, key, left.as_deref()).map_or(left, |done| Some(done.left))
}

/// The schedules in `left` while others can fire: `None` when none can,
/// before it's known what was left in flight, or while a claim's write is
/// `unsettled`.
pub(crate) const fn not_held(left: Option<&[String]>, unsettled: bool) -> Option<&[String]> {
    if unsettled { None } else { left }
}

/// Marks the fires an earlier broker left in flight, or those in `of`, as
/// of unknown outcome: none when it can't be said which were, and it's to be
/// tried again.
pub fn hold_in_flight(
    config: &Config,
    key: &dyn OpensStores,
    of: Option<&[String]>,
) -> Option<InFlight> {
    use hatchling_scheduler::Store as _;
    match crate::SealedScheduleStore::new(&config.scheduler.root, key).hold_in_flight(of) {
        Ok(done) => {
            for id in &done.held {
                tracing::warn!(schedule = %id, "a fire left in flight by an earlier broker: outcome unknown, held for the owner");
            }
            Some(done)
        }
        Err(error) => {
            tracing::error!(%error, "fires left in flight could not be held");
            None
        }
    }
}

/// The `agent-run` helper: spawns one run cell, or the broker's own agent
/// cell, and exits with its code.
#[must_use]
pub fn agent_run_main(spec: Option<&str>) -> ExitCode {
    match run_helper(spec) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), "hatchling-broker agent-run: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_helper(spec: Option<&str>) -> Result<i32, Error> {
    let spec = take_spec(spec, AGENT_RUN_SUBCOMMAND)?;
    let config: CellConfig = serde_json::from_str(&spec).map_err(|err| Error::Usage {
        reason: format!("agent-run spec is not a cell config: {err}"),
    })?;
    if !crate::spawner::HelperKind::AgentRun.starts(&config) {
        return Err(Error::Usage {
            reason: String::from(
                "agent-run spawns run cells and the broker's connected agent cell only",
            ),
        });
    }
    // The broker's channel comes off stdin before the cell is spawned, so
    // the cell inherits `/dev/null` there, never the channel.
    let handoff = if config.connected {
        let taken = hatchling_sys::take_stdin().map_err(|source| Error::CellSpawn {
            reason: format!("cannot take the broker's handoff channel: {source}"),
        })?;
        Some(UnixStream::from(taken))
    } else {
        None
    };
    let watch = watch_broker(std::env::var_os(BROKER_PID_ENV))?;
    let level = agent_log_level(
        &config,
        std::env::var(crate::environment::HATCHLING_LOG_LEVEL.name)
            .ok()
            .as_deref(),
    );
    let mut cell = spawn_cell(&config, level)?;
    watch.exit_with_parent(1);
    if let Some(handoff) = handoff {
        hand_over_connection(&handoff, cell.connection())?;
    }
    Ok(cell.wait_exit()?.code)
}

/// What `config`'s agent logs at: a run's, errors alone (its stderr is
/// kept for its failure); the broker's own agent cell, as the broker does
/// (`raw`, its `HATCHLING_LOG_LEVEL`, or info).
fn agent_log_level(config: &CellConfig, raw: Option<&str>) -> LogLevel {
    if config.scheduled.is_some() {
        return LogLevel::Error;
    }
    raw.and_then(|raw| raw.parse().ok())
        .unwrap_or(LogLevel::Info)
}

/// Sends the broker `connection`, the owner's end of a connected run
/// cell's connection, on `handoff`, and keeps no copy: it is dropped
/// once sent.
///
/// # Errors
///
/// [`Error::CellSpawn`] if the cell came without its connection, or the
/// send fails.
fn hand_over_connection(handoff: &UnixStream, connection: Option<UnixStream>) -> Result<(), Error> {
    let connection = connection.ok_or_else(|| Error::CellSpawn {
        reason: String::from("the run cell came without its connection"),
    })?;
    hatchling_sys::net::send_fd(handoff.as_fd(), connection.as_fd()).map_err(|source| {
        Error::CellSpawn {
            reason: format!("cannot hand the run's connection to the broker: {source}"),
        }
    })
}

#[cfg(test)]
#[path = "late_stop_tests.rs"]
mod late_stop_tests;

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "rustc's `unreachable_pub` asks for the opposite"
)]
pub(crate) mod tests {
    use hatchling_isolation::IsolationBackend as _;

    use super::*;
    use crate::chat_picks::Picks;
    use crate::{
        ChannelAccountSpec, EgressConfig, GoalsConfig, MemoryConfig, VaultConfig, WebConfig,
    };
    use hatchling_core::PeerUid;
    use hatchling_scheduler::Past;
    use hatchling_vault::MasterKey;
    use std::os::unix::fs::PermissionsExt as _;

    fn config() -> Config {
        let root = PathBuf::from("/srv/hatchling/vault");
        Config {
            socket: "/run/hatchling/sock/broker.sock".parse().unwrap(),
            agent_uid: PeerUid::from_kernel(1000),
            socket_mode: 0o600,
            max_connections: 16,
            scheduler: SchedulerConfig {
                root: PathBuf::from("/srv/hatchling/schedules"),
                usage: PathBuf::from("/srv/hatchling/schedules.usage"),
                trace: PathBuf::from("/srv/hatchling/schedules.trace"),
                notes: PathBuf::from("/srv/hatchling/schedules.notes"),
                ..SchedulerConfig::disabled()
            },
            log_level: LogLevel::Error,
            vault: VaultConfig {
                key_file: VaultConfig::default_key_file(&root),
                root,
            },
            egress: EgressConfig {
                allowlist: crate::EgressAllowlist::new("api.example.com:443"),
                grants: vec![
                    String::from("api.example.com:443"),
                    String::from("b.example:1"),
                ],
            },
            channels: vec![String::from("local"), String::from("mail")],
            channel_accounts: vec![ChannelAccountSpec {
                channel: String::from("mail"),
                label: String::from("work"),
                secret: "mail-work".parse().unwrap(),
            }],
            channel_ingress: Some("/run/hatchling/ingress.sock".parse().unwrap()),
            skills: SkillConfig::disabled(),
            memory: MemoryConfig {
                root: PathBuf::from("/srv/hatchling/memory"),
                grants: vec![MemoryGrant {
                    scope: String::from("user"),
                    action: MemoryAction::Recall,
                }],
                own: None,
            },
            artifacts: ArtifactConfig::disabled(),
            spaces: SpaceConfig::disabled(),
            web: WebConfig::off(),
            goals: GoalsConfig {
                root: PathBuf::from("/srv/hatchling/goals"),
                grants: vec![GoalsAction::GoalCreate, GoalsAction::QueryGoals],
            },
        }
    }

    fn run_socket() -> SocketPath {
        "/srv/hatchling/schedules.runs/run-1/broker.sock"
            .parse()
            .unwrap()
    }

    /// A run request as the dispatcher builds one.
    pub(crate) fn request(grants: Vec<ScheduleGrant>) -> RunRequest {
        RunRequest {
            schedule_id: String::from("sch-1"),
            task: String::from("t"),
            grants,
            due: Timestamp::from_second(1_790_000_000).unwrap(),
            missed: false,
            channel: String::from("local"),
            depth: 3,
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
            past: Past::Shared,
        }
    }

    /// A run is told whether its model passed the capability probe, as
    /// the broker remembers it (WO-061).
    #[test]
    fn a_run_is_told_whether_its_model_passed_the_probe() {
        let _held = crate::probe_memory::TESTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut config = config();
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        config.scheduler.model_name = Some(String::from("told-model"));
        assert_eq!(
            scheduled_run(&config, &request(Vec::new())).model_probed,
            None
        );
        let model = crate::probe_memory::Model::of(
            "http://localhost:11434/v1",
            "told-model",
            config.scheduler.model_reasoning,
            config.scheduler.model_api,
        )
        .unwrap();
        crate::probe_memory::remember(&model, Timestamp::now().as_second(), false);
        assert_eq!(
            scheduled_run(&config, &request(Vec::new())).model_probed,
            Some(false)
        );
    }

    #[test]
    fn a_run_cell_is_told_what_its_request_is_a_chat_turn_included() {
        let config = config();
        let mut asked = request(Vec::new());
        let run = scheduled_run(&config, &asked);
        assert_eq!(
            (run.task.as_str(), run.missed, run.due, run.depth),
            ("t", false, 1_790_000_000, 3)
        );
        assert!(!run.chat && !run.subagent && run.max_steps.is_none());
        assert_eq!(run.model_name, config.scheduler.model_name);
        asked.chat = true;
        asked.missed = true;
        let turn = scheduled_run(&config, &asked);
        assert!(turn.chat, "a chat turn speaks with the chat prompt");
        assert!(turn.missed);
        // A run for the owner's Feed page is asked for one post, from
        // their prompt; one for the chat is given its task as it is.
        let mut feed = request(Vec::new());
        feed.channel = String::from(crate::feed_page::FEED_PAGE);
        assert_eq!(
            scheduled_run(&config, &feed).task,
            crate::feed_page::task("t")
        );
        let mut ideas = request(Vec::new());
        ideas.channel = String::from(crate::suggestions::IDEAS_PAGE);
        assert_eq!(
            scheduled_run(&config, &ideas).task,
            crate::suggestions::task("t")
        );
    }

    /// #595: a chat run's cell is given the conversation within the
    /// bounds of the window it's told, the bounds its agent reads it by:
    /// past them, the oldest answers go and what the owner said in them is
    /// given as earlier. With no window told, the least.
    #[test]
    fn a_chat_runs_cell_is_given_the_conversation_its_window_bounds() {
        use hatchling_core::conversation::{Bounds, ChatExchange, parse_earlier, parse_history};
        let mut asked = request(Vec::new());
        asked.chat = true;
        asked.history = (0..30)
            .map(|n| ChatExchange {
                user: format!("q{n}"),
                assistant: format!("a{n}"),
            })
            .collect();
        asked.earlier = vec![String::from("said first")];
        let mut config = config();
        for (window, given) in [
            (None, 8),
            (Some(32_768), 8),
            (Some(65_536), 19),
            (Some(131_072), 24),
        ] {
            config.scheduler.model_context_window = window;
            let run = scheduled_run(&config, &asked);
            assert_eq!(run.model_context_window, window);
            assert_eq!(run.history.len(), given, "{window:?}");
            assert_eq!(run.history.first(), asked.history.get(30 - given));
            assert_eq!(run.earlier.first().map(String::as_str), Some("said first"));
            assert_eq!(
                run.earlier.last().cloned(),
                Some(format!("q{}", 29 - given))
            );
            // Read back as the agent reads it, by the window it's told.
            let bounds = Bounds::for_window(window);
            let history = serde_json::to_string(&run.history).unwrap();
            assert_eq!(parse_history(&history, &bounds).unwrap(), run.history);
            let earlier = serde_json::to_string(&run.earlier).unwrap();
            assert_eq!(parse_earlier(&earlier, &bounds).unwrap(), run.earlier);
        }
    }

    /// A run's cell is told when it starts, said on this machine.
    #[test]
    fn a_run_cell_is_told_when_it_starts_on_this_machine() {
        let config = config();
        let before = hatchling_scheduler::clock::machine_stamp(Timestamp::now());
        let run = scheduled_run(&config, &request(Vec::new()));
        let after = hatchling_scheduler::clock::machine_stamp(Timestamp::now());
        assert!(
            run.now == before || run.now == after,
            "{:?} is neither {before:?} nor {after:?}",
            run.now
        );
        assert!(!run.now.is_empty());
    }

    /// WO-053: a chat run's cell is given the records of the runs it
    /// continues fitted to their share of the window, at most three, and
    /// the history gives up the room they take: fewer exchanges than the
    /// same run without them, within what's left.
    #[test]
    fn a_chat_runs_records_are_fitted_and_taken_out_of_the_historys_room() {
        use hatchling_core::conversation::{Bounds, ChatExchange};
        use hatchling_core::run_record::{
            Effect, MAX_CARRIED, RunRecord, carried_budget, carried_bytes, fitted,
        };
        let mut asked = request(Vec::new());
        asked.chat = true;
        asked.history = (0..30)
            .map(|n| ChatExchange {
                user: format!("q{n} {}", "x".repeat(1400)),
                assistant: format!("a{n} {}", "y".repeat(1400)),
            })
            .collect();
        let record = |n: usize| {
            let mut record = RunRecord::new(&format!("run-{n}"));
            for at in 0..20 {
                record.note(
                    at,
                    Effect::RoomWrote {
                        path: format!("notes/{n}/{at}-{}.md", "p".repeat(150)),
                        bytes: 1,
                        replaced: false,
                    },
                );
            }
            record
        };
        asked.records = (0..5).map(record).collect();
        // Exchanges this large meet the history's bytes before its count.
        let config = config();
        let budget = carried_budget(Bounds::LEAST.history_bytes);
        let run = scheduled_run(&config, &asked);
        assert_eq!(run.records, fitted(&asked.records, budget));
        assert!(run.records.len() <= MAX_CARRIED);
        assert!(!run.records.is_empty());
        assert!(carried_bytes(&run.records) <= budget);
        assert_eq!(
            run.records.last().map(|record| record.run.as_str()),
            Some("run-4"),
            "the newest is given"
        );
        // Without records, more of the history fits.
        let mut plain = asked.clone();
        plain.records.clear();
        let without = scheduled_run(&config, &plain);
        assert!(without.records.is_empty());
        assert!(
            run.history.len() < without.history.len(),
            "{} given beside the records, {} without",
            run.history.len(),
            without.history.len()
        );
        assert_eq!(run.history.last(), asked.history.last(), "the newest kept");
        // What's given beside them fits what they leave.
        let left = Bounds {
            history_bytes: Bounds::LEAST.history_bytes - carried_bytes(&run.records),
            ..Bounds::LEAST
        };
        let history = serde_json::to_string(&run.history).unwrap();
        assert_eq!(
            hatchling_core::conversation::parse_history(&history, &left).unwrap(),
            run.history
        );
    }

    /// What schedules said is fitted to its bound, and taken out
    /// of the history's room as the records are (#1506).
    #[test]
    fn what_schedules_said_is_fitted_and_taken_out_of_the_historys_room() {
        use hatchling_core::conversation::{Bounds, ChatExchange};
        use hatchling_core::schedule_said::{MOST_OF_ALL, ScheduleSaid, bytes, fitted};
        let mut asked = request(Vec::new());
        asked.chat = true;
        // To the byte: with anything beside them, one goes.
        let room = Bounds::LEAST.history_bytes;
        asked.history = vec![
            ChatExchange {
                user: "x".repeat(room / 8),
                assistant: "y".repeat(room / 8),
            };
            4
        ];
        let config = config();
        let without = scheduled_run(&config, &asked);
        assert!(without.schedules_said.is_empty());
        let said = |n: usize| {
            ScheduleSaid::new(
                String::from("now"),
                None,
                &format!("{n} {}", "z".repeat(1500)),
            )
        };
        asked.schedules_said = (0..7).map(said).collect();
        let run = scheduled_run(&config, &asked);
        let fits = fitted(&asked.schedules_said, MOST_OF_ALL);
        assert_eq!(run.schedules_said, fits);
        assert!(!run.schedules_said.is_empty() && run.schedules_said.len() < 7);
        assert_eq!(run.schedules_said.last(), asked.schedules_said.last());
        assert!(run.history.len() < without.history.len());
        let left = Bounds {
            history_bytes: room - bytes(&run.schedules_said),
            ..Bounds::LEAST
        };
        let history = serde_json::to_string(&run.history).unwrap();
        assert!(hatchling_core::conversation::parse_history(&history, &left).is_ok());
    }

    /// A run is told the tool groups the operator turned on, so its
    /// agent offers its model nothing the broker would only refuse.
    #[test]
    fn a_run_is_told_the_tool_groups_that_are_on() {
        use hatchling_core::run_tools::ToolGroup;
        let mut config = config();
        let asked = request(Vec::new());
        // No browser is set up in a test process.
        assert!(crate::browser_ops::configured().is_none());
        for (web, search, skills) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (true, true, true),
        ] {
            config.web.enabled = web;
            config.web.search = search;
            config.skills = if skills {
                SkillConfig {
                    skills_dir: PathBuf::from("/srv/skills"),
                    ..SkillConfig::disabled()
                }
            } else {
                SkillConfig::disabled()
            };
            let on: std::collections::BTreeSet<ToolGroup> = [
                (ToolGroup::Web, web),
                (ToolGroup::Search, search),
                (ToolGroup::Skills, skills),
            ]
            .into_iter()
            .filter_map(|(group, on)| on.then_some(group))
            .collect();
            assert_eq!(scheduled_run(&config, &asked).tools, Some(on.clone()));
            assert_eq!(run_tools(&config, &[], false), on);
            // Its computer is the one group the settings don't decide.
            let mut with_room = on.clone();
            with_room.insert(ToolGroup::Room);
            assert_eq!(run_tools(&config, &[], true), with_room);
            // Giving the owner a file goes with it, where there is a
            // Library, and never without it (WO-041).
            let mut library = config.clone();
            library.scheduler.library = PathBuf::from("/srv/h/library");
            let mut with_files = with_room.clone();
            with_files.insert(ToolGroup::Files);
            assert_eq!(run_tools(&library, &[], true), with_files);
            assert_eq!(run_tools(&library, &[], false), on);
        }
    }

    /// Reading the owner's goals is offered to a run that may, where there
    /// are goals to read.
    #[test]
    fn a_run_reads_goals_only_when_it_may_and_there_are_some() {
        use hatchling_core::run_tools::ToolGroup;
        let mut config = config();
        let reads = [ScheduleGrant::Goals {
            action: String::from("query-goals"),
        }];
        let other = [ScheduleGrant::Goals {
            action: String::from("goal-create"),
        }];
        let offered = |config: &Config, grants: &[ScheduleGrant]| {
            run_tools(config, grants, false).contains(&ToolGroup::Goals)
        };
        config.goals.root = PathBuf::new();
        assert!(!offered(&config, &reads), "no store");
        config.goals.root = PathBuf::from("/srv/hatchling/goals");
        assert!(offered(&config, &reads));
        assert!(!offered(&config, &other), "no read grant");
        assert!(!offered(&config, &[]));
        // Asking to keep something: the same rule, for memory.
        let proposes = [ScheduleGrant::Memory {
            scope: String::from("user"),
            action: String::from("propose"),
        }];
        let writes = [ScheduleGrant::Memory {
            scope: String::from("user"),
            action: String::from("write"),
        }];
        let asks = |config: &Config, grants: &[ScheduleGrant]| {
            run_tools(config, grants, false).contains(&ToolGroup::Memory)
        };
        config.memory.root = PathBuf::new();
        assert!(!asks(&config, &proposes), "no store");
        config.memory.root = PathBuf::from("/srv/hatchling/memory");
        assert!(asks(&config, &proposes));
        assert!(!asks(&config, &writes), "writing isn't asking");
        // Asking to schedule: a run that may post in the chat, where
        // scheduling is on.
        let local = [ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let schedules = |config: &Config, grants: &[ScheduleGrant]| {
            run_tools(config, grants, false).contains(&ToolGroup::Schedule)
        };
        config.channels = vec![String::from("local")];
        assert!(schedules(&config, &local));
        assert!(!schedules(&config, &[]), "can't post");
        config.channels = Vec::new();
        assert!(!schedules(&config, &local), "no chat");
        config.channels = vec![String::from("local")];
        let root = std::mem::take(&mut config.scheduler.root);
        assert!(!schedules(&config, &local), "no scheduling");
        config.scheduler.root = root;
        // Suggesting ideas: a run that speaks to the owner, in the chat or
        // on their Ideas page, where there's a page to keep them.
        let suggests = |config: &Config, grants: &[ScheduleGrant]| {
            run_tools(config, grants, false).contains(&ToolGroup::Suggest)
        };
        assert!(suggests(&config, &local));
        assert!(suggests(&config, &[crate::schedule_ops::ideas_send()]));
        assert!(
            !suggests(&config, &[crate::schedule_ops::feed_send()]),
            "the feed only reads"
        );
        assert!(!suggests(&config, &reads));
        let root = std::mem::take(&mut config.scheduler.root);
        assert!(
            !suggests(&config, &[crate::schedule_ops::ideas_send()]),
            "no page"
        );
        config.scheduler.root = root;
        let mut asked = request(reads.to_vec());
        asked.chat = true;
        assert!(
            scheduled_run(&config, &asked)
                .tools
                .is_some_and(|on| on.contains(&ToolGroup::Goals))
        );
    }

    #[test]
    fn a_helper_watches_only_the_broker_that_started_it() {
        assert_eq!(broker_pid(), std::process::id().to_string());
        for given in [None, Some(""), Some("abc"), Some("0"), Some("-1")] {
            assert!(
                matches!(
                    watch_broker(given.map(std::ffi::OsString::from)),
                    Err(Error::CellSpawn { .. })
                ),
                "{given:?}"
            );
        }
        // This process isn't its own parent; the process that started it is.
        assert!(watch_broker(Some(broker_pid().into())).is_err());
        let parent = std::os::unix::process::parent_id().to_string();
        assert!(watch_broker(Some(parent.into())).is_ok());
    }

    /// How hard the owner chose the model to think reaches a run through
    /// the launch itself (WO-063): its session's settings, and what its
    /// agent is told. None, and it's the operator's again.
    #[test]
    fn a_run_thinks_as_the_owner_chose() {
        use hatchling_core::ModelReasoning::{Disabled, High};
        let dir =
            std::env::temp_dir().join(format!("hatchling-run-reasoning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = config();
        config.scheduler.root = dir.join("schedules");
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        config.scheduler.model_name = Some(String::from("owner-chooses"));
        config.scheduler.model_reasoning = Disabled;
        assert!(config.scheduler.enabled());
        let shown = crate::model_choice::Shown {
            server: None,
            endpoint: Some("http://localhost:11434/v1"),
        };
        crate::model_choice::set_reasoning(&config.scheduler, Some(High), shown).unwrap();
        let run = scoped_config(&config, &request(Vec::new()), "run-chosen", run_socket());
        assert_eq!(run.scheduler.model_reasoning, High);
        assert_eq!(
            scheduled_run(&config, &request(Vec::new())).model_reasoning,
            High
        );
        crate::model_choice::set_reasoning(&config.scheduler, None, shown).unwrap();
        let run = scoped_config(&config, &request(Vec::new()), "run-operator", run_socket());
        assert_eq!(run.scheduler.model_reasoning, Disabled);
        assert_eq!(
            scheduled_run(&config, &request(Vec::new())).model_reasoning,
            Disabled
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_session_holds_exactly_its_grants_and_nothing_else() {
        let mut config = config();
        config.scheduler.model_reasoning = hatchling_core::ModelReasoning::Disabled;
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        config.scheduler.model_name = Some(String::from("m"));
        let grants = vec![
            ScheduleGrant::Vault {
                action: String::from("store"),
                name: String::from("app-token"),
            },
            ScheduleGrant::Egress {
                destination: String::from("api.example.com:443"),
            },
            ScheduleGrant::Memory {
                scope: String::from("user"),
                action: String::from("recall"),
            },
            ScheduleGrant::Goals {
                action: String::from("query-goals"),
            },
            ScheduleGrant::ChannelSend {
                channel: String::from("local"),
            },
            // Credentialed: a run has no accounts, so it gets no such channel.
            ScheduleGrant::ChannelSend {
                channel: String::from("mail"),
            },
        ];
        let run = scoped_config(&config, &request(grants.clone()), "run-1", run_socket());
        assert_eq!(run.socket, run_socket());
        assert_eq!(run.max_connections, 1);
        assert_eq!(
            crate::held_grants(&run),
            grants
                .iter()
                .filter(|grant| !matches!(grant, ScheduleGrant::ChannelSend { channel } if channel == "mail"))
                // A retired vault grant: no run holds one (#1282).
                .filter(|grant| !matches!(grant, ScheduleGrant::Vault { .. }))
                .cloned()
                .collect()
        );
        assert_eq!(run.channels, ["local"]);
        assert!(run.channel_accounts.is_empty());
        assert!(run.channel_ingress.is_none());
        assert!(!run.scheduler.enabled(), "a run cannot schedule");
        assert_eq!(
            run.scheduler.model_reasoning,
            hatchling_core::ModelReasoning::Disabled
        );
        // It names the model it calls, so its trail can ask the model's
        // server the window when it ends.
        assert_eq!(
            (
                run.scheduler.model_endpoint.as_deref(),
                run.scheduler.model_name.as_deref()
            ),
            (Some("http://localhost:11434/v1"), Some("m"))
        );
        // Its one scheduler surface: its own follow-up, within its own
        // grants and depth, recorded in the broker's store.
        assert_eq!(
            run.scheduler.followup,
            Some(FollowupScope {
                root: config.scheduler.root.clone(),
                run: String::from("run-1"),
                grants,
                channel: String::from("local"),
                depth: 3,
                // What the run is for, its recall ranked by (WO-048).
                ask: String::from("t"),
            })
        );
        assert!(
            config.scheduler.followup.is_none(),
            "the broker's own has none"
        );
        // Its model calls are counted with the owner's.
        assert_eq!(run.scheduler.usage, config.scheduler.usage);
        assert!(!run.scheduler.usage.as_os_str().is_empty());
        // And traced in the owner's trace store (WO-060).
        assert_eq!(run.scheduler.trace, config.scheduler.trace);
        assert!(!run.scheduler.trace.as_os_str().is_empty());
        // Nor is it told where the notes of what schedules' runs got to are:
        // they're the owner's to see.
        assert!(run.scheduler.notes.as_os_str().is_empty());
        assert!(
            run.skills.skills_dir.as_os_str().is_empty(),
            "a run invokes no skills"
        );
        // Not grants: kept as the operator set them.
        assert_eq!(run.egress.allowlist.raw(), config.egress.allowlist.raw());
        assert_eq!(run.vault.root, config.vault.root);
        assert_eq!(run.agent_uid, config.agent_uid);
    }

    #[test]
    fn only_a_space_tasks_run_has_a_space_and_only_its_own() {
        let mut broker = config();
        broker.spaces = SpaceConfig {
            root: PathBuf::from("/srv/hatchling/spaces"),
            bound: None,
            device_socket: None,
        };
        // An ordinary run: no spaces at all.
        let plain = scoped_config(&broker, &request(Vec::new()), "run-1", run_socket());
        assert!(!plain.spaces.enabled());
        assert_eq!(plain.spaces.bound, None);
        // A space task's run: the broker's store, bound to its one space.
        let mut task = request(Vec::new());
        task.space = Some(String::from("spc-1"));
        let run = scoped_config(&broker, &task, "run-1", run_socket());
        assert_eq!(run.spaces.root, PathBuf::from("/srv/hatchling/spaces"));
        assert_eq!(run.spaces.bound.as_deref(), Some("spc-1"));
        // With spaces off at the broker, the task's run has none either.
        let off = scoped_config(&config(), &task, "run-1", run_socket());
        assert!(!off.spaces.enabled());
    }

    /// Only a chat run's asks for a site wait for the owner: a scheduled
    /// run's don't (WO-028).
    #[test]
    fn only_a_chat_run_waits_for_the_owner() {
        let mut broker = config();
        broker.web.attended = true;
        let scheduled = scoped_config(&broker, &request(Vec::new()), "run-1", run_socket());
        assert!(!scheduled.web.attended);
        assert!(
            !crate::room_ops::attended(&scheduled),
            "a scheduled run has no person there: it runs no commands"
        );
        let chat = RunRequest {
            chat: true,
            side: None,
            keeps_running: false,
            ..request(Vec::new())
        };
        broker.web.attended = false;
        let chat = scoped_config(&broker, &chat, "run-1", run_socket());
        assert!(chat.web.attended);
        assert!(
            crate::room_ops::attended(&chat),
            "a chat has its person there: it may run commands"
        );
    }

    /// The owner's signed-in profiles and sign-ins go to a chat run, which
    /// the owner is there for, and to no other run: a scheduled run's
    /// grants never include them.
    #[test]
    fn only_a_chat_run_browses_signed_in() {
        let mut broker = config();
        broker.web.profiles = PathBuf::from("/srv/h/profiles");
        broker.web.credentials = PathBuf::from("/srv/h/sign-ins");
        let scheduled = scoped_config(&broker, &request(Vec::new()), "run-1", run_socket());
        assert_eq!(scheduled.web.profiles, PathBuf::new());
        assert_eq!(scheduled.web.credentials, PathBuf::new());
        let chat = RunRequest {
            chat: true,
            side: None,
            keeps_running: false,
            ..request(Vec::new())
        };
        let chat = scoped_config(&broker, &chat, "run-1", run_socket());
        assert_eq!(chat.web.profiles, broker.web.profiles);
        assert_eq!(chat.web.credentials, broker.web.credentials);
    }

    /// A chat run's session reaches its conversation's store, where it
    /// notes what it does (WO-044); a scheduled run's reaches none.
    #[test]
    fn only_a_chat_run_reaches_the_conversation() {
        let mut broker = config();
        broker.scheduler.conversation = PathBuf::from("/srv/h/conversation");
        let scheduled = scoped_config(&broker, &request(Vec::new()), "run-1", run_socket());
        assert_eq!(scheduled.scheduler.conversation, PathBuf::new());
        let chat = RunRequest {
            chat: true,
            side: None,
            keeps_running: false,
            ..request(Vec::new())
        };
        let chat = scoped_config(&broker, &chat, "run-1", run_socket());
        assert_eq!(chat.scheduler.conversation, broker.scheduler.conversation);
    }

    /// A run of a side chat's is told which it is, and gets neither the
    /// Library nor the Ideas page, which are the main chat's yet; the rest
    /// it gets as the main chat's runs do. A scheduled run is in none
    /// (WO-078).
    #[test]
    fn a_side_chats_run_is_told_its_chat() {
        let mut broker = config();
        broker.scheduler.conversation = PathBuf::from("/srv/h/conversation");
        broker.scheduler.library = PathBuf::from("/srv/h/library");
        broker.web.profiles = PathBuf::from("/srv/h/profiles");
        broker.artifacts = ArtifactConfig {
            root: PathBuf::from("/srv/hatchling/artifacts"),
            ..ArtifactConfig::disabled()
        };
        broker
            .artifacts
            .builders
            .insert(String::from("page"), String::from("page-builder@1.0.0"));
        let of = |chat, side: Option<&str>| {
            let asked = RunRequest {
                chat,
                side: side.map(str::to_owned),
                ..request(Vec::new())
            };
            scoped_config(&broker, &asked, "run-1", run_socket())
        };
        let main = of(true, None);
        assert_eq!(main.scheduler.side_chat, None);
        assert_eq!(main.scheduler.library, broker.scheduler.library);
        assert!(main.artifacts.enabled());
        let side = of(true, Some("chat-1"));
        assert_eq!(side.scheduler.side_chat.as_deref(), Some("chat-1"));
        assert_eq!(side.scheduler.conversation, broker.scheduler.conversation);
        assert_eq!(side.web.profiles, broker.web.profiles);
        assert_eq!(side.scheduler.library, PathBuf::new());
        assert!(!side.artifacts.enabled());
        assert_eq!(side.scheduler.asked_in, side.scheduler.side_chat);
        assert_eq!(main.scheduler.asked_in, None);
        // A schedule asked for in a side chat runs in none, and what it asks
        // to do later was asked in that chat too.
        let scheduled = of(false, Some("chat-1"));
        assert_eq!(scheduled.scheduler.side_chat, None);
        assert_eq!(scheduled.scheduler.asked_in.as_deref(), Some("chat-1"));
        // And as separate as the run is (#1494).
        let asked = RunRequest {
            side: Some(String::from("chat-1")),
            ..request(Vec::new())
        };
        for reach in [Reach::Shared, Reach::Separate(Picks::default())] {
            let (_, scoped) = launch_parts(&broker, &asked, &reach);
            let scoped = scoped("run-1", run_socket());
            assert_eq!(scoped.scheduler.asked_apart, reach.is_separate());
            assert_eq!(scoped.is_apart(), reach.is_separate());
        }
        assert!(!main.scheduler.asked_apart);
    }

    /// A separate chat's run has that chat's own memory and none of the goals,
    /// and what the chat asked to be done later has neither memory (WO-082).
    /// What such a run may ask for in turn has neither too. The cell is told
    /// of no more than the session gives. Where a chat shares, all is as the
    /// request says.
    #[test]
    fn a_separate_chats_runs_are_given_nothing_from_outside_it() {
        use hatchling_core::run_tools::ToolGroup;
        let mut broker = config();
        broker.scheduler.conversation = PathBuf::from("/srv/h/conversation");
        let memory = |action: &str| ScheduleGrant::Memory {
            scope: String::from("user"),
            action: action.to_owned(),
        };
        let stays = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let goals = ScheduleGrant::Goals {
            action: String::from("query-goals"),
        };
        let all = vec![memory("recall"), stays.clone(), goals, memory("propose")];
        let of = |chat, reach: &Reach| {
            let asked = RunRequest {
                chat,
                side: Some(String::from("chat-1")),
                ..request(all.clone())
            };
            let (run, scoped) = launch_parts(&broker, &asked, reach);
            // Its agent is told, and isn't offered what a side chat can't do.
            let told = (chat && reach.is_separate()).then_some(ChatMemory::Separate);
            assert_eq!(run.chat_memory, told);
            let tools = run.tools.unwrap();
            assert!(!tools.contains(&ToolGroup::Suggest));
            (tools, scoped("run-1", run_socket()))
        };
        let main = RunRequest {
            chat: true,
            ..request(all.clone())
        };
        let (main, _) = launch_parts(&broker, &main, &Reach::Shared);
        assert!(main.chat_memory.is_none() && main.tools.unwrap().contains(&ToolGroup::Suggest));
        let own = crate::config::OwnMemory {
            conversation: broker.scheduler.conversation.clone(),
            chat: String::from("chat-1"),
        };
        for chat in [true, false] {
            let (tools, shares) = of(chat, &Reach::Shared);
            assert!(tools.contains(&ToolGroup::Goals) && tools.contains(&ToolGroup::Memory));
            assert_eq!(shares.memory.own, None);
            assert_eq!(
                (shares.memory.grants.len(), shares.goals.grants.len()),
                (2, 1)
            );
            assert_eq!(shares.scheduler.followup.unwrap().grants, all);
            let (tools, apart) = of(chat, &Reach::Separate(Picks::default()));
            assert!(!tools.contains(&ToolGroup::Goals));
            assert_eq!(tools.contains(&ToolGroup::Memory), chat);
            assert_eq!(apart.memory.own, chat.then(|| own.clone()));
            assert_eq!(apart.memory.grants.len(), if chat { 2 } else { 0 });
            assert_eq!(apart.goals.grants, []);
            let later = &apart.scheduler.followup.as_ref().unwrap().grants;
            assert_eq!(*later, std::slice::from_ref(&stays));
            assert_eq!(apart.channels, ["local"]);
            // Its subagent has what it has, and no more.
            let caps = [memory("recall")];
            let child = crate::subagent_ops::child_config(&apart, &caps, "run-2", run_socket());
            assert_eq!(child.memory.own, apart.memory.own);
        }
    }

    /// What a chat shares is what its run is launched with, and what the run
    /// says of itself and looks at again (WO-082): each chat's, and one that
    /// answers what was sent there while it was separate.
    #[test]
    fn a_launch_goes_by_what_its_chat_shares() {
        use crate::conversation_store::{side::SideChats, tests::kept_running};
        let (mut config, _scratch, keys) = kept_running("run-launch-shares");
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        let main = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sides = SideChats::at_start(&config, &keys, &main);
        let [shares, apart] = ["a", "b"].map(|title| sides.open(title).unwrap().id);
        // One that read others once, and doesn't now (#1494).
        for uses in [&[String::from("shared")][..], &[]] {
            sides
                .set_memory(&apart, ChatMemory::Separate, uses)
                .unwrap();
        }
        let env = RunEnv {
            spawner: PathBuf::from("/bin/sh"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: std::env::temp_dir(),
            timeout: Duration::from_secs(5),
            chat_timeout: Duration::from_secs(5),
        };
        std::thread::scope(|scope| {
            let launcher = CellLauncher::new(scope, &config, &keys, env);
            for (at, side, past, separate) in [
                (0, None, Past::Shared, false),
                (1, Some(&shares), Past::Shared, false),
                (2, Some(&apart), Past::Shared, true),
                (3, Some(&shares), Past::Apart, true),
            ] {
                let dir = helper_dir(&format!("launch-shares-{at}"));
                let asked = RunRequest {
                    chat: true,
                    side: side.cloned(),
                    past,
                    ..request(Vec::new())
                };
                let run = launcher.launch_by(&asked, &HeldHit::default(), |cell, _, scoped| {
                    let told = separate.then_some(ChatMemory::Separate);
                    assert_eq!(cell.chat_memory, told);
                    let scoped = scoped("run-1", run_socket());
                    assert_eq!(scoped.scheduler.used_others, side == Some(&apart));
                    assert!(scoped.scheduler.uses.is_empty());
                    let own = scoped.memory.own;
                    assert_eq!(own.map(|own| own.chat).as_ref(), side.filter(|_| separate));
                    Ok(helper_run(
                        Path::new("/bin/sh"),
                        &dir,
                        Duration::from_secs(30),
                    ))
                });
                let run = run.unwrap();
                assert_eq!(run.apart(), separate, "{side:?} {past:?}");
                let given = run.given.as_ref();
                assert!(given.is_some(), "it looks again at what it was given");
                drop(run);
                let _ = std::fs::remove_dir_all(&dir);
            }
        });
    }

    /// A separate chat's own run is launched with what the owner picked for it
    /// to read (#1494), told that it may look there, and what it asked to be
    /// done later has neither. It writes in one place all the same.
    #[test]
    fn a_launch_gives_a_chats_own_run_what_it_uses() {
        use crate::conversation_store::{side::SideChats, tests::kept_running};
        let (config, _scratch, keys) = kept_running("run-launch-uses");
        let main = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sides = SideChats::at_start(&config, &keys, &main);
        let id = sides.open("a").unwrap().id;
        let uses = [String::from("shared")];
        for (picks, chat, has) in [
            (&uses[..], true, true),
            (&uses[..], false, false),
            (&[], true, false),
        ] {
            sides.set_memory(&id, ChatMemory::Separate, picks).unwrap();
            let asked = RunRequest {
                chat,
                side: Some(id.clone()),
                ..request(Vec::new())
            };
            let given = Given::now(&config, &keys, &asked);
            let (run, scoped) = launch_parts(&config, &asked, given.reach());
            let scoped = scoped("run-1", run_socket());
            assert_eq!(run.uses_others, has);
            assert_eq!(!scoped.scheduler.uses.is_empty(), has);
            assert_eq!(scoped.memory.place().is_own(), chat);
        }
    }

    /// What a schedule's run asks for later is noted as a separate chat's when
    /// its own may have been one (#1494).
    #[test]
    fn a_launch_notes_what_may_be_a_separate_chats() {
        use crate::conversation_store::tests::kept_running;
        let (config, _scratch, keys) = kept_running("run-launch-unknown");
        let env = RunEnv {
            spawner: PathBuf::from("/bin/sh"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: std::env::temp_dir(),
            timeout: Duration::from_secs(5),
            chat_timeout: Duration::from_secs(5),
        };
        let gone = format!("chat-{}", "ab".repeat(32));
        std::thread::scope(|scope| {
            let launcher = CellLauncher::new(scope, &config, &keys, env);
            for (side, past, apart) in [
                (Some(&gone), Past::Unknown, true),
                (Some(&gone), Past::Shared, false),
                (None, Past::Shared, false),
            ] {
                let asked = RunRequest {
                    side: side.cloned(),
                    past,
                    ..request(Vec::new())
                };
                let mut noted = None;
                let run = launcher.launch_by(&asked, &HeldHit::default(), |_, _, scoped| {
                    noted = Some(scoped("run-1", run_socket()).scheduler.asked_apart);
                    Err(String::from("not started"))
                });
                assert!(run.is_err());
                assert_eq!(noted, Some(apart), "{side:?} {past:?}");
            }
        });
    }

    /// Once the chat knows its run, the run looks again at what its chat
    /// shares, and ends if that changed as it started (WO-082).
    #[test]
    fn a_chat_run_looks_again_once_its_chat_knows_it() {
        use crate::conversation_store::{side::SideChats, tests::kept_running};
        let (config, _scratch, keys) = kept_running("run-looks-again");
        let main = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sides = SideChats::at_start(&config, &keys, &main);
        let asked = RunRequest {
            chat: true,
            side: Some(sides.open("a").unwrap().id),
            ..request(Vec::new())
        };
        let dir = helper_dir("looks-again");
        let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
        let going = AtomicBool::new(false);
        let marked = |hit: &HeldHit| hit.until_marked(&going, Duration::ZERO);
        run.hit.waits_for_marks();
        run.begun();
        assert!(marked(&run.hit));
        run.given = Some(Given::now(&config, &keys, &asked));
        run.hit.waits_for_marks();
        run.begun();
        assert!(marked(&run.hit) && !run.hit.stopped());
        run.hit.waits_for_marks();
        let id = asked.side.as_ref().unwrap();
        let separate = ChatMemory::Separate;
        sides.set_memory(id, separate, &[]).unwrap();
        assert!(!run.hit.stopped(), "it's known to no chat");
        run.begun();
        assert!(run.hit.stopped());
        assert!(!marked(&run.hit), "it may answer what it was stopped for");
        drop(run);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat's run is said to wait for its chat's notes before its cell is
    /// started, whose session would answer at once. Any other never waits:
    /// nobody notes it.
    #[test]
    fn a_chats_run_waits_for_its_notes_from_before_its_cell_starts() {
        let (config, _scratch, keys) =
            crate::conversation_store::tests::kept_running("run-launch-waits");
        let env = RunEnv {
            spawner: PathBuf::from("/bin/sh"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: std::env::temp_dir(),
            timeout: Duration::from_secs(5),
            chat_timeout: Duration::from_secs(5),
        };
        let going = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let launcher = CellLauncher::new(scope, &config, &keys, env);
            for chat in [true, false] {
                let dir = helper_dir(&format!("launch-waits-{chat}"));
                let asked = RunRequest {
                    chat,
                    ..request(Vec::new())
                };
                let run = launcher.launch_by(&asked, &HeldHit::default(), |_, hit, _| {
                    let waits = !hit.until_marked(&going, Duration::ZERO);
                    assert_eq!(waits, chat, "as its cell starts");
                    Ok(helper_run(
                        Path::new("/bin/sh"),
                        &dir,
                        Duration::from_secs(30),
                    ))
                });
                drop(run.unwrap());
                let _ = std::fs::remove_dir_all(&dir);
            }
        });
    }

    /// A run that isn't the chat's is known before its session is there, and
    /// not before its launch, as one that read nothing (#1506). The chat's
    /// own isn't: the chat keeps count of those.
    #[test]
    fn a_background_run_is_known_before_it_can_read() {
        use crate::outside_reads::what;
        let (config, _scratch, keys) =
            crate::conversation_store::tests::kept_running("run-launch-known");
        let env = RunEnv {
            spawner: PathBuf::from("/bin/sh"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: std::env::temp_dir(),
            timeout: Duration::from_secs(5),
            chat_timeout: Duration::from_secs(5),
        };
        std::thread::scope(|scope| {
            let launcher = CellLauncher::new(scope, &config, &keys, env);
            for (chat, cell) in [(true, "run-1506c"), (false, "run-1506b")] {
                let dir = helper_dir(&format!("launch-known-{chat}"));
                let asked = RunRequest {
                    chat,
                    depth: 0,
                    by: hatchling_scheduler::TaskBy::Owner,
                    ..request(Vec::new())
                };
                let run = launcher.launch_by(&asked, &HeldHit::default(), |_, _, scoped| {
                    assert_eq!(what(cell), (true, None));
                    let _ = scoped(cell, run_socket());
                    let task = (!chat).then(|| String::from("t"));
                    assert_eq!(what(cell), (chat, task), "before its session");
                    Ok(helper_run(
                        Path::new("/bin/sh"),
                        &dir,
                        Duration::from_secs(30),
                    ))
                });
                drop(run.unwrap());
                let _ = std::fs::remove_dir_all(&dir);
            }
        });
    }

    /// A side chat's run that its chat didn't note in time isn't served, and
    /// nor is one that was over first: nothing looked again at what that chat
    /// shares (WO-082). The main chat's is, and both are once they're noted.
    #[test]
    fn a_side_chats_run_nobody_noted_isnt_served() {
        use hatchling_core::framing::{read_frame, write_frame};
        let key = MasterKey::generate().unwrap();
        let going = AtomicBool::new(false);
        for (side, name) in [
            (None, "run-unnoted-main"),
            (Some("chat-1"), "run-unnoted-side"),
        ] {
            let mut config = config();
            config.scheduler.side_chat = side.map(str::to_owned);
            let hit = HeldHit::default();
            hit.waits_for_marks();
            let serves = |hit: &HeldHit| answers(&config, hit, &going, name, Duration::ZERO);
            assert_eq!(serves(&hit), side.is_none(), "{name}: not noted in time");
            hit.marked();
            assert!(serves(&hit), "{name}: noted");

            // Over before it was noted: through its own connection.
            hit.waits_for_marks();
            hit.stop();
            let (handoff, helper_end) = UnixStream::pair().unwrap();
            let (agent, cell_end) = UnixStream::pair().unwrap();
            hatchling_sys::net::send_fd(helper_end.as_fd(), cell_end.as_fd()).unwrap();
            drop(cell_end);
            let hello = hatchling_core::AgentMessage::Hello {
                v: hatchling_core::PROTOCOL_VERSION,
                cell_id: name.to_owned(),
            };
            write_frame(&agent, &serde_json::to_vec(&hello).unwrap()).unwrap();
            let cut = hatchling_egress::Cut::default();
            std::thread::scope(|scope| {
                let id = name.parse().unwrap();
                scope.spawn(|| serve_run_session(&handoff, id, &config, &key, &going, &hit, &cut));
                assert_eq!(read_frame(&agent).is_ok(), side.is_none(), "{name}: over");
                let _ = agent.shutdown(std::net::Shutdown::Both);
            });
        }
    }

    /// The Library goes to a chat run, which gives the owner a file with
    /// its person there, and to no other run (WO-041).
    #[test]
    fn only_a_chat_run_has_the_library() {
        let mut broker = config();
        broker.scheduler.library = PathBuf::from("/srv/h/library");
        let scheduled = scoped_config(&broker, &request(Vec::new()), "run-1", run_socket());
        assert_eq!(scheduled.scheduler.library, PathBuf::new());
        let chat = RunRequest {
            chat: true,
            side: None,
            keeps_running: false,
            ..request(Vec::new())
        };
        let chat = scoped_config(&broker, &chat, "run-1", run_socket());
        assert_eq!(chat.scheduler.library, broker.scheduler.library);
    }

    /// WO-032: a chat run gets the build store with ideas alone, when the
    /// operator named builders, and nothing to deliver by; it's told the
    /// builders. No other run gets a store, or is told any.
    #[test]
    fn only_a_chat_run_gets_ideas_and_is_told_the_builders() {
        let builders = std::collections::BTreeMap::from([(
            String::from("page"),
            String::from("page-builder@1.0.0"),
        )]);
        let mut broker = config();
        broker.artifacts = ArtifactConfig {
            root: PathBuf::from("/srv/hatchling/artifacts"),
            workspace: Some(PathBuf::from("/home/user/out")),
            policy: Some(hatchling_artifact::ReviewPolicy {
                max_bytes: 4096,
                deny: Vec::new(),
            }),
            builders: builders.clone(),
            ..ArtifactConfig::disabled()
        };
        let chat = RunRequest {
            chat: true,
            side: None,
            keeps_running: false,
            ..request(Vec::new())
        };
        let run = scoped_config(&broker, &chat, "run-1", run_socket());
        assert!(run.artifacts.enabled());
        assert!(run.artifacts.ideas_only);
        assert_eq!(run.artifacts.root, broker.artifacts.root);
        assert_eq!(run.artifacts.builders, builders);
        assert_eq!(run.artifacts.workspace, None);
        assert_eq!(run.artifacts.policy, None);
        assert_eq!(scheduled_run(&broker, &chat).builders, builders);
        // A scheduled run: no store, and told no builders.
        let scheduled = request(Vec::new());
        assert!(
            !scoped_config(&broker, &scheduled, "run-1", run_socket())
                .artifacts
                .enabled()
        );
        assert!(scheduled_run(&broker, &scheduled).builders.is_empty());
        // No builders named: a chat run has no store either.
        broker.artifacts.builders.clear();
        assert!(
            !scoped_config(&broker, &chat, "run-1", run_socket())
                .artifacts
                .enabled()
        );
        // No store: nothing to propose into, so nothing told.
        broker.artifacts = ArtifactConfig {
            builders,
            ..ArtifactConfig::disabled()
        };
        assert!(scheduled_run(&broker, &chat).builders.is_empty());
        assert!(
            !scoped_config(&broker, &chat, "run-1", run_socket())
                .artifacts
                .ideas_only
        );
        assert!(!run_artifacts(&broker, &chat).enabled());
        assert!(run_artifacts(&config(), &chat).builders.is_empty());
    }

    /// WO-066: of the operator's model servers, a run reaches its own
    /// model's alone, whatever its request was granted, so it can't spend
    /// on a provider the owner didn't choose. Its other hosts stay.
    #[test]
    fn a_run_reaches_its_own_models_server_and_not_the_others() {
        let mut config = config();
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        config.scheduler.model_name = Some(String::from("m"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://api.openai.com/v1"),
            name: String::from("o"),
            reasoning: hatchling_core::ModelReasoning::Disabled,
            api: hatchling_core::ModelApi::Responses,
            context_window: None,
        }];
        let egress = |destination: &str| ScheduleGrant::Egress {
            destination: destination.to_owned(),
        };
        let request = request(vec![
            egress("localhost:11434"),
            egress("api.openai.com:443"),
            egress("api.example.com:443"),
        ]);
        let reached = |run: &Config| run.egress.grants.clone();
        // On the first server, as the owner left it.
        let first = scoped_config(&config, &request, "run-1", run_socket());
        assert_eq!(reached(&first), ["localhost:11434", "api.example.com:443"]);
        assert_eq!(
            crate::held_grants(&first),
            std::collections::BTreeSet::from([
                egress("localhost:11434"),
                egress("api.example.com:443")
            ])
        );
        // Switched to the other.
        let other = crate::model_choice::Server {
            endpoint: Some(String::from("https://api.openai.com/v1")),
            name: Some(String::from("o")),
            reasoning: hatchling_core::ModelReasoning::Disabled,
            api: hatchling_core::ModelApi::Responses,
            context_window: None,
            other: true,
        };
        let switched = scoped_config_with(
            &config,
            &request,
            (&other, &Reach::Shared),
            "run-1",
            run_socket(),
        );
        assert_eq!(
            reached(&switched),
            ["api.openai.com:443", "api.example.com:443"]
        );
        assert_eq!(
            switched.scheduler.model_endpoint.as_deref(),
            Some("https://api.openai.com/v1")
        );
        // With no server, no model's host.
        let none = crate::model_choice::Server {
            endpoint: None,
            ..other
        };
        let bare = scoped_config_with(
            &config,
            &request,
            (&none, &Reach::Shared),
            "run-1",
            run_socket(),
        );
        assert_eq!(reached(&bare), ["api.example.com:443"]);
        // What it may ask a follow-up for is still its request's: that
        // run is narrowed to its own model when it starts.
        assert_eq!(
            switched.scheduler.followup.map(|scope| scope.grants),
            Some(request.grants)
        );
    }

    /// A seat's one grant is the server it was resolved on, so its request
    /// and its session agree.
    #[test]
    fn a_seat_reaches_the_server_it_was_resolved_on() {
        let mut config = config();
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            name: String::from("o"),
            reasoning: hatchling_core::ModelReasoning::Disabled,
            api: hatchling_core::ModelApi::Messages,
            context_window: None,
        }];
        config.egress.grants = vec![
            String::from("localhost:11434"),
            String::from("api.anthropic.com:443"),
        ];
        let other = crate::model_choice::Server {
            endpoint: Some(String::from("https://api.anthropic.com/v1")),
            name: Some(String::from("o")),
            reasoning: hatchling_core::ModelReasoning::Disabled,
            api: hatchling_core::ModelApi::Messages,
            context_window: None,
            other: true,
        };
        let request = seat_request(&config, "memory", false, &other);
        let seat = seat_config(&config, &request, &other, "run-1", run_socket());
        assert_eq!(seat.egress.grants, ["api.anthropic.com:443"]);
        assert_eq!(
            seat.scheduler.model_endpoint.as_deref(),
            Some("https://api.anthropic.com/v1")
        );
    }

    /// A launch reads its model once: the owner switching between its
    /// cell being made and its session leaves both on the model it read.
    #[test]
    fn a_switch_mid_launch_is_the_next_runs() {
        let mut config = config();
        let root =
            std::env::temp_dir().join(format!("hatchling-launch-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        config.scheduler.root = root.join("schedules");
        // Going to a model that costs money sets a limit there.
        config.scheduler.usage = root.join("schedules.usage");
        config.scheduler.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        config.scheduler.model_name = Some(String::from("m"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://api.openai.com/v1"),
            name: String::from("o"),
            reasoning: hatchling_core::ModelReasoning::Disabled,
            api: hatchling_core::ModelApi::Responses,
            context_window: None,
        }];
        assert!(config.scheduler.enabled());
        let request = request(vec![
            ScheduleGrant::Egress {
                destination: String::from("localhost:11434"),
            },
            ScheduleGrant::Egress {
                destination: String::from("api.openai.com:443"),
            },
        ]);
        let (run, scoped) = launch_parts(&config, &request, &Reach::Shared);
        crate::model_choice::switch(&config.scheduler, true, &|_| true).unwrap();
        // The next run's is the other.
        assert!(crate::model_choice::server(&config.scheduler).other);
        let session = scoped("run-1", run_socket());
        assert_eq!(
            run.model_endpoint.as_deref(),
            Some("http://localhost:11434/v1")
        );
        assert_eq!(session.scheduler.model_endpoint, run.model_endpoint);
        assert_eq!(session.scheduler.model_api, run.model_api);
        assert_eq!(session.egress.grants, ["localhost:11434"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a cached token counts toward a run's budget is its model's price
    /// for a chat's run, and the whole for one with nobody there, on the same
    /// model (#1583). Its session is held to what its agent is told.
    #[test]
    fn a_cached_token_counts_at_its_price_in_a_chats_run_alone() {
        let server = |endpoint: Option<&str>, name: Option<&str>| {
            let mut config = config();
            config.scheduler.model_endpoint = endpoint.map(String::from);
            config.scheduler.model_name = name.map(String::from);
            config
        };
        let env = RunEnv {
            spawner: PathBuf::from("/bin/true"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: PathBuf::from("/tmp"),
            timeout: Duration::from_secs(600),
            chat_timeout: Duration::from_secs(1800),
        };
        let claude = "https://api.anthropic.com/v1";
        let routed = "https://openrouter.ai/api/v1";
        for (endpoint, name, percent) in [
            (Some(claude), Some("claude-fable-5-2"), 3),
            (Some(routed), Some("anthropic/claude-haiku-5.5"), 10),
            (
                Some("https://eu.api.openai.com/v1"),
                Some("gpt-6.2-astra"),
                5,
            ),
            (Some(claude), Some("claude-unknown"), 100),
            (Some(routed), Some("z-ai/glm-5"), 100),
            (
                Some("https://api.example.com/v1"),
                Some("claude-opus-5-5"),
                100,
            ),
            (
                Some("http://localhost:11434/v1"),
                Some("claude-opus-5-5"),
                100,
            ),
            (Some("not an address"), Some("claude-opus-5-5"), 100),
            (Some(claude), None, 100),
            (None, Some("claude-opus-5-5"), 100),
        ] {
            let config = server(endpoint, name);
            let hook = Some(hatchling_core::HookSource::ChannelMessage {
                channel: String::from("f"),
            });
            for (chat, depth, event) in [
                (true, 0, None),
                (false, 0, None),
                (false, 1, None),
                (false, 0, hook),
            ] {
                let asked = RunRequest {
                    chat,
                    depth,
                    event,
                    ..request(Vec::new())
                };
                let (run, scoped) = launch_parts(&config, &asked, &Reach::Shared);
                let (run, _) = clocked(&env, run);
                let session = scoped("run-1", run_socket()).scheduler;
                let said = if chat { percent } else { 100 };
                assert_eq!(session.cached_share.percent(), said, "{name:?} {chat}");
                assert_eq!(run.cached_share, session.cached_share, "{name:?} {chat}");
                assert_eq!(session.run_tokens, run.token_budget);
            }
        }
        // The broker's own session has none of its own to say.
        assert_eq!(server(None, None).scheduler.cached_share, CachedShare::FULL);
    }

    #[test]
    fn a_run_with_no_grants_holds_nothing() {
        let run = scoped_config(&config(), &request(Vec::new()), "run-1", run_socket());
        assert!(crate::held_grants(&run).is_empty());
        assert!(run.channels.is_empty());
    }

    #[test]
    fn grants_that_do_not_parse_are_dropped_never_widened() {
        let grants = vec![
            ScheduleGrant::Vault {
                action: String::from("erase"),
                name: String::from("app-token"),
            },
            ScheduleGrant::Vault {
                action: String::from("store"),
                name: String::from("../etc"),
            },
            ScheduleGrant::Memory {
                scope: String::from("user"),
                action: String::from("erase"),
            },
            ScheduleGrant::Goals {
                action: String::from("goal-delete"),
            },
        ];
        let run = scoped_config(&config(), &request(grants), "run-1", run_socket());
        assert!(crate::held_grants(&run).is_empty());
    }

    /// Between ticks, the runs are looked at again and again, the last time
    /// as the wait ends, and the wait is no shorter for it.
    #[test]
    fn the_wait_between_ticks_looks_at_the_runs() {
        let wait = Duration::from_millis(500);
        let from = Instant::now();
        let mut looks = Vec::new();
        between_ticks(wait, Duration::from_millis(10), || {
            looks.push(from.elapsed());
        });
        assert!(from.elapsed() >= wait);
        assert!(looks.len() > 1, "{looks:?}");
        assert!(
            looks
                .first()
                .is_some_and(|first| *first >= Duration::from_millis(10))
        );
        assert!(looks.last().is_some_and(|last| *last >= wait), "{looks:?}");
        let mut none = 0;
        between_ticks(Duration::ZERO, wait, || none += 1);
        assert_eq!(none, 1);
        // One that goes past the end isn't the last.
        let (short, from, mut last) = (Duration::from_millis(20), Instant::now(), Duration::ZERO);
        between_ticks(short, Duration::from_millis(5), || {
            last = from.elapsed();
            std::thread::sleep(Duration::from_millis(30));
        });
        assert!(last >= short, "{last:?}");
    }

    #[test]
    fn ticks_land_one_second_past_each_minute() {
        let at = |s: &str| s.parse::<Timestamp>().unwrap();
        assert_eq!(
            until_next_tick(at("2026-09-21T12:00:00Z")),
            Duration::from_secs(61)
        );
        assert_eq!(
            until_next_tick(at("2026-09-21T12:00:59Z")),
            Duration::from_secs(2)
        );
        assert_eq!(
            until_next_tick(at("2026-09-21T12:00:01Z")),
            Duration::from_secs(60)
        );
        assert_eq!(
            until_next_tick(at("2026-09-21T12:00:30.25Z")),
            Duration::from_millis(30_750)
        );
        assert_eq!(TICK_OFFSET_SECS, 1);
    }

    #[test]
    fn output_is_utf8_bounded_and_trimmed() {
        assert_eq!(captured(b"  done\n".to_vec()), Ok(String::from("done")));
        assert_eq!(
            captured(vec![b'x'; MAX_RUN_OUTPUT_BYTES]).map(|s| s.len()),
            Ok(MAX_RUN_OUTPUT_BYTES)
        );
        assert!(
            captured(vec![b'x'; MAX_RUN_OUTPUT_BYTES + 1])
                .unwrap_err()
                .contains("exceeds")
        );
        assert!(captured(vec![0xff, 0xfe]).unwrap_err().contains("UTF-8"));
        assert_eq!((MAX_RUN_OUTPUT_BYTES, STDERR_KEEP), (16 * 1024, 4 * 1024));
        assert_eq!(DEFAULT_RUN_TIMEOUT, Duration::from_secs(600));
    }

    /// A run that prints without end fills no more than shows it did.
    #[test]
    fn output_is_read_no_further_than_shows_it_is_too_long() {
        let endless = std::io::repeat(b'x').take(1024 * 1024);
        assert_eq!(printed(endless).len(), 16 * 1024 + 2);
        assert_eq!(printed(&b"done\n"[..]), b"done\n");
    }

    /// The newline a run ends with isn't counted, and one more after it is.
    #[test]
    fn output_at_its_bound_may_end_with_a_newline() {
        let mut output = vec![b'x'; MAX_RUN_OUTPUT_BYTES];
        output.push(b'\n');
        let whole = "x".repeat(MAX_RUN_OUTPUT_BYTES);
        // Without the 16 KB of it in what a failure prints.
        assert!(captured(output.clone()).is_ok_and(|said| said == whole));
        assert!(answer_of(output.clone()).is_ok_and(|said| said == whole));
        output.push(b'\n');
        assert!(captured(output.clone()).is_err());
        assert!(answer_of(output).unwrap().contains("longer than 16 KB"));
    }

    /// An answer that wasn't all read is given as far as it was, also when
    /// the last of it is half a character. What isn't text is refused.
    #[test]
    fn an_answer_over_the_bound_is_given_as_far_as_it_was_read() {
        for before in 0..4 {
            let text = format!("{}{}", "a".repeat(before), "\u{1f980}".repeat(5000));
            let read = text.as_bytes().get(..MAX_RUN_OUTPUT_BYTES + 2).unwrap();
            let given = answer_of(read.to_vec()).unwrap();
            let (kept, line) = given.split_once("\n\n").unwrap();
            assert!(text.starts_with(kept), "{before}");
            assert!(kept.len() > MAX_RUN_OUTPUT_BYTES - 200, "{before}");
            assert!(line.starts_with("[Cut here by Hatchling: "), "{line}");
            assert!(given.len() <= MAX_RUN_OUTPUT_BYTES, "{before}");
        }
        // What the cut falls in is a secret, maybe: none of it is given.
        let text = format!("{}{}", "a ".repeat(8000), "k3y".repeat(300));
        let read = text.as_bytes().get(..MAX_RUN_OUTPUT_BYTES + 2).unwrap();
        let given = answer_of(read.to_vec()).unwrap();
        assert!(given.starts_with("a a ") && !given.contains("k3"));
        let mut odd = vec![b'x'; MAX_RUN_OUTPUT_BYTES + 2];
        odd.insert(5, 0xff);
        assert!(answer_of(odd).unwrap_err().contains("UTF-8"));
        assert_eq!(answer_of(b" done\n".to_vec()).as_deref(), Ok("done"));
    }

    /// A run that answers with more than the bound is answered all the same
    /// (#1599), also when a limit had it answer. A seat's ending that long is
    /// refused: it's read whole.
    #[test]
    fn a_run_says_the_beginning_of_what_was_too_long_and_a_seat_nothing() {
        let wait = |mut run: CellRun<'_>| loop {
            if let Some(said) = run.poll() {
                break said;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let words = "xx ".repeat(MAX_RUN_OUTPUT_BYTES);
        let exact = words.get(..MAX_RUN_OUTPUT_BYTES).unwrap();
        let spent = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_STEPS);
        for ends_whole in [false, true] {
            let run = |said: &str| {
                let mut run = run_that_says("says-long", said);
                run.ends_whole = ends_whole;
                run
            };
            assert!(wait(run(exact)).is_ok_and(|said| said == exact));
            let mut at_a_limit = run("");
            at_a_limit.unheld = Some(RunEnd::Exited {
                code: spent,
                output: words.bytes().take(MAX_RUN_OUTPUT_BYTES + 2).collect(),
                errors: Vec::new(),
            });
            for said in [
                wait(run(&format!("{exact}x"))),
                wait(run(&format!("{exact}\nmore"))),
                wait(at_a_limit),
            ] {
                if ends_whole {
                    assert!(said.unwrap_err().contains("exceeds"));
                } else {
                    let said = said.unwrap();
                    assert!(said.starts_with("xx xx") && said.contains("longer than 16 KB"));
                }
            }
        }
    }

    /// A fresh, owner-only directory for one helper test.
    pub(super) fn helper_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-helper-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A run around a helper `start_helper` started, as `launch` builds
    /// it, but with no session.
    fn helper_run<'scope>(spawner: &Path, dir: &Path, timeout: Duration) -> CellRun<'scope> {
        let (_handoff, helper_end) = UnixStream::pair().unwrap();
        helper_holding(spawner, dir, timeout, helper_end)
    }

    /// [`helper_run`], its helper holding `helper_end` for as long as it runs.
    pub(super) fn helper_holding<'scope>(
        spawner: &Path,
        dir: &Path,
        timeout: Duration,
        helper_end: UnixStream,
    ) -> CellRun<'scope> {
        let (child, output, errors) = start_helper(spawner, "{}", dir, helper_end).unwrap();
        CellRun {
            child: Arc::new(child),
            cgroup: None,
            started: Instant::now(),
            timeout,
            output,
            errors: Some(errors),
            session: None,
            stop: Arc::new(AtomicBool::new(false)),
            egress_cut: hatchling_egress::Cut::default(),
            run_dir: dir.to_path_buf(),
            held: None,
            token: String::from("helper-test"),
            done: false,
            ends_whole: false,
            ending: None,
            running: None,
            hit: HeldHit::default(),
            followups: None,
            unheld: None,
            hold_again: None,
            stoppable: None,
            pausable: None,
            given: None,
            note: None,
            model: None,
            memory_kills: crate::memory_kills::MemoryKills::default(),
        }
    }

    /// A run whose helper says `said`, one line, and ends well.
    pub(crate) fn run_that_says<'scope>(tag: &str, said: &str) -> CellRun<'scope> {
        let dir = helper_dir(tag);
        let script = dir.join("says");
        let text = format!("#!/bin/sh\ncat <<'SAID'\n{said}\nSAID\n");
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        helper_run(&script, &dir, Duration::from_secs(30))
    }

    /// A run whose helper goes on till it's killed, in the tree `hit` ends.
    pub(crate) fn run_that_lingers<'scope>(tag: &str, hit: &HeldHit) -> CellRun<'scope> {
        let dir = helper_dir(tag);
        let script = dir.join("lingers");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 600\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(600));
        run.hit = hit.clone();
        hit.hold(&run.child);
        run
    }

    /// A run whose chat never notes what it was given is answered as one of
    /// which nothing can be told, one its owner stopped is told so, and one
    /// whose session is stopped isn't answered.
    #[test]
    fn a_run_nothing_was_noted_of_is_answered_as_one_that_read() {
        use crate::conversation_taint::{began, clean, ended};
        let (on, off) = (AtomicBool::new(false), AtomicBool::new(true));
        let waiting = || {
            let hit = HeldHit::default();
            hit.waits_for_marks();
            hit
        };
        let stopped = waiting();
        stopped.stop();
        let long = Duration::from_secs(60);
        for (cell, hit, stop, within, answered, stays) in [
            ("run-marks-there", HeldHit::default(), &on, long, true, true),
            (
                "run-marks-late",
                waiting(),
                &on,
                Duration::ZERO,
                true,
                false,
            ),
            ("run-marks-stopped", stopped, &on, long, true, true),
            ("run-marks-gone", waiting(), &off, long, false, true),
        ] {
            began(cell, false, false);
            let answers = answers(&config(), &hit, stop, cell, within);
            assert_eq!(answers, answered, "{cell}");
            assert_eq!(clean(cell), stays, "{cell}");
            let _ = ended(cell);
        }
    }

    /// A cell's run told that its chat noted what it was given lets its
    /// session go on. One that was stopped first doesn't.
    #[test]
    fn a_cells_run_goes_on_once_its_told_that_its_noted() {
        let run = run_that_says("noted", "done");
        run.hit.waits_for_marks();
        let waits = |run: &CellRun<'_>| !run.hit.until_marked(&run.stop, Duration::ZERO);
        assert!(waits(&run), "until it's told");
        run.begun();
        assert!(!waits(&run), "and no longer");
        run.hit.waits_for_marks();
        run.hit.stop();
        run.begun();
        assert!(waits(&run), "nor does one that's over go on");
    }

    /// A cell's run that exited with `code`, having written `output`, for the
    /// tests of what waits on one.
    pub(crate) fn exited_run<'scope>(tag: &str, code: i32, output: &str) -> CellRun<'scope> {
        let dir = helper_dir(tag);
        let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
        run.unheld = Some(RunEnd::Exited {
            code,
            output: output.as_bytes().to_vec(),
            errors: Vec::new(),
        });
        run
    }

    /// A helper started under the backend's supervision, polled
    /// to its end: `/bin/sh agent-run {}` finds no script called
    /// `agent-run` and exits non-zero. The end is taken once, and the run's
    /// directory goes with it.
    #[test]
    fn launch_cell_and_teardown_cover_failed_spawn_and_a_completed_helper() {
        let dir = helper_dir("direct-launch");
        let mut config = config();
        config.agent_uid = PeerUid::from_kernel(
            hatchling_isolation::platform()
                .identity(None, 1)
                .unwrap()
                .principal,
        );
        let key = MasterKey::generate().unwrap();
        let request = request(Vec::new());
        let run = ScheduledRun {
            task: String::from("test"),
            missed: false,
            due: 1,
            model_endpoint: None,
            model_name: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            model_context_window: None,
            depth: 0,
            event: None,
            max_steps: None,
            deadline: None,
            token_budget: None,
            cached_share: CachedShare::FULL,
            subagent: false,
            chat: false,
            chat_memory: None,
            uses_others: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            builders: std::collections::BTreeMap::new(),
            tools: None,
            now: String::new(),
            seat: None,
        };
        std::thread::scope(|scope| {
            let env = RunEnv {
                spawner: PathBuf::from("/no-such-hatchling-spawner"),
                agent_bin: PathBuf::from("/bin/true"),
                run_root: dir.clone(),
                timeout: Duration::from_secs(5),
                chat_timeout: Duration::from_secs(5),
            };
            let launcher = CellLauncher::new(scope, &config, &key, env.clone());
            let error = launcher
                .launch_cell(
                    "missing",
                    run.clone(),
                    HeldHit::default(),
                    |token, socket| scoped_config(&config, &request, token, socket),
                )
                .unwrap_err();
            assert!(error.contains("cannot start"), "{error}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
            let launcher = CellLauncher::new(
                scope,
                &config,
                &key,
                RunEnv {
                    spawner: PathBuf::from("/bin/sh"),
                    ..env
                },
            );
            let mut started = launcher
                .launch_cell("direct", run, HeldHit::default(), |token, socket| {
                    scoped_config(&config, &request, token, socket)
                })
                .unwrap();
            let run_dir = started.run_dir.clone();
            let listed = |token: &str| {
                crate::machine::cells()
                    .iter()
                    .any(|cell| cell.cell_id == token && cell.kind == CellKind::Run)
            };
            assert!(listed(&started.token), "listed while it runs");
            started.child.wait_deadline(Duration::from_secs(5)).unwrap();
            let group_path = std::env::var_os("HATCHLING_TEST_CGROUP").map(|base| {
                let group = hatchling_sys::cgroup::CellCgroup::create(
                    Path::new(&base),
                    hatchling_sys::cgroup::CgroupLimits::default(),
                )
                .unwrap();
                let path = group.path().to_path_buf();
                started.cgroup = Some(group);
                path
            });
            let (_, errors) = started.teardown();
            assert!(!listed(&started.token), "gone once it ends");
            assert!(String::from_utf8_lossy(&errors).contains("agent-run"));
            assert!(started.done);
            assert!(!run_dir.exists());
            if let Some(path) = group_path {
                assert!(!path.exists());
            }
        });
        std::fs::remove_dir(dir).unwrap();
    }

    /// A run put back as often as it may be is started as on its last try,
    /// and any other isn't (#1444). Only a seat's has its ending read whole.
    #[test]
    fn a_run_on_its_last_try_is_known_as_one() {
        let dir = helper_dir("last-try");
        let mut config = config();
        config.agent_uid = PeerUid::from_kernel(
            hatchling_isolation::platform()
                .identity(None, 1)
                .unwrap()
                .principal,
        );
        let key = MasterKey::generate().unwrap();
        std::thread::scope(|scope| {
            let env = RunEnv {
                spawner: PathBuf::from("/bin/sh"),
                agent_bin: PathBuf::from("/bin/true"),
                run_root: dir.clone(),
                timeout: Duration::from_secs(5),
                chat_timeout: Duration::from_secs(5),
            };
            let launcher = CellLauncher::new(scope, &config, &key, env);
            for last in [false, true] {
                let request = request(Vec::new());
                let mut started = if last {
                    launcher.launch_last(request).unwrap()
                } else {
                    launcher.launch(request).unwrap()
                };
                assert_eq!(started.hit.is_last_try(), last);
                assert!(started.pausable.is_some(), "as any nobody waits for");
                assert!(!started.ends_whole, "its answer may be cut");
                started.child.wait_deadline(Duration::from_secs(5)).unwrap();
                let _ = started.teardown();
            }
            let packet = hatchling_core::seat::Packet {
                prompt: String::new(),
                assignment: String::new(),
                records: Vec::new(),
            };
            let model = (crate::model_choice::server(&config.scheduler), None);
            let mut seat = launcher
                .launch_seat("memory", packet, false, HeldHit::default(), model)
                .unwrap();
            assert!(seat.ends_whole);
            seat.child.wait_deadline(Duration::from_secs(5)).unwrap();
            let _ = seat.teardown();
        });
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn a_started_helper_is_polled_to_its_exit_code() {
        let dir = helper_dir("exit");
        let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
        let deadline = Instant::now() + Duration::from_secs(10);
        let end = loop {
            if let Some(end) = run.poll_end() {
                break end;
            }
            assert!(Instant::now() < deadline, "the helper never ended");
            std::thread::sleep(Duration::from_millis(10));
        };
        // dash, Ubuntu's `/bin/sh`, exits 2 on a script it cannot open.
        assert!(
            matches!(&end, RunEnd::Exited { code: 2, errors, .. }
                if String::from_utf8_lossy(errors).contains("agent-run")),
            "{end:?}"
        );
        assert_eq!(run.poll_end(), None, "an end is taken once");
        assert!(!dir.exists(), "the run directory goes with the run");
    }

    /// A run that was killed, with one more program stopped for want of
    /// memory since it started, ended for that. One killed with none more,
    /// or that ended by itself, didn't; and its owner's stop comes first.
    #[test]
    fn a_run_the_kernel_stopped_for_want_of_memory_says_so() {
        use hatchling_scheduler::Ending;
        let parent = helper_dir("memory-kills");
        let cells = hatchling_sys::cgroup::together(&parent);
        std::fs::create_dir(&cells).unwrap();
        let count = |kills: u32| {
            let events = format!("oom 9\noom_kill {kills}\noom_group_kill 9\n");
            std::fs::write(cells.join("memory.events"), events).unwrap();
        };
        let ended = |code: i32, kills: u32, stop: bool| {
            count(2);
            let dir = helper_dir("memory-kills-run");
            let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
            run.memory_kills = crate::memory_kills::MemoryKills::now(Some(parent.clone()));
            count(kills);
            if stop {
                run.hit.stop();
            }
            let exited = RunEnd::Exited {
                code,
                output: b"half".to_vec(),
                errors: Vec::new(),
            };
            run.unheld = Some(run.ended(exited));
            let said = run.poll();
            (said, run.ending())
        };
        let failed = |text: &str| Some(Err(String::from(text)));
        assert_eq!(
            ended(137, 3, false),
            (
                failed("the run ran out of memory"),
                Some(Ending::OutOfMemory)
            )
        );
        assert_eq!(
            ended(137, 2, false),
            (failed("the run exited 137: "), Some(Ending::Exited(137)))
        );
        assert_eq!(
            ended(1, 3, false),
            (failed("the run exited 1: "), Some(Ending::Exited(1)))
        );
        assert_eq!(ended(0, 3, false), (Some(Ok(String::from("half"))), None));
        assert_eq!(ended(137, 3, true).1, Some(Ending::OwnerStopped));
        std::fs::remove_dir_all(parent).unwrap();
    }

    /// An agent that answered as its steps or its room ran out exits with
    /// a status of its own: what it wrote is the run's answer all the
    /// same, and the run says how it ended. Any other status but 0 is a
    /// failure.
    #[test]
    fn a_run_that_answered_as_its_steps_ran_out_is_an_answer_that_says_so() {
        use hatchling_scheduler::Ending;
        let spent = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_STEPS);
        let full = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_ROOM);
        let late = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_TIME);
        let spent_out = i32::from(hatchling_core::run_failure::ANSWERED_OUT_OF_TOKENS);
        let stuck = i32::from(hatchling_core::run_failure::ANSWERED_REPEATING);
        for (code, told, ending) in [
            (0, Ok(String::from("this far")), None),
            (
                spent,
                Ok(String::from("this far")),
                Some(Ending::Exited(spent)),
            ),
            (
                full,
                Ok(String::from("this far")),
                Some(Ending::Exited(full)),
            ),
            (
                late,
                Ok(String::from("this far")),
                Some(Ending::Exited(late)),
            ),
            (
                spent_out,
                Ok(String::from("this far")),
                Some(Ending::Exited(spent_out)),
            ),
            (
                stuck,
                Ok(String::from("this far")),
                Some(Ending::Exited(stuck)),
            ),
            // No status of the agent's: a failure.
            (
                99,
                Err(String::from("the run exited 99: why")),
                Some(Ending::Exited(99)),
            ),
        ] {
            let dir = helper_dir(&format!("spent-{code}"));
            let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
            run.unheld = Some(RunEnd::Exited {
                code,
                output: b" this far \n".to_vec(),
                errors: b"why\n".to_vec(),
            });
            assert_eq!(run.poll(), Some(told), "{code}");
            assert_eq!(run.ending(), ending, "{code}");
            drop(run);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A run that failed in a way the capability probe exists to catch
    /// forgets its model's pass; any other ending keeps it (WO-061).
    #[test]
    fn a_run_its_model_failed_forgets_the_models_pass() {
        use hatchling_core::run_failure::RunFailure;
        let _held = crate::probe_memory::TESTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let endpoint = "http://localhost:11434/v1";
        let now = Timestamp::now().as_second();
        for (code, forgets) in [
            (i32::from(RunFailure::ModelIncapable.code()), true),
            (i32::from(RunFailure::ToolsMisused.code()), true),
            (i32::from(RunFailure::ModelSilent.code()), true),
            (i32::from(RunFailure::ModelUnavailable.code()), false),
            (99, false),
            (0, false),
        ] {
            let name = format!("failing-{code}");
            let model = crate::probe_memory::Model::of(
                endpoint,
                &name,
                hatchling_core::ModelReasoning::ProviderDefault,
                hatchling_core::ModelApi::ChatCompletions,
            )
            .unwrap();
            crate::probe_memory::remember(&model, now, true);
            let dir = helper_dir(&format!("probe-{code}"));
            let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
            assert_eq!(Run::server(&run), None, "not known");
            run.model = Some((String::from(endpoint), name));
            assert_eq!(
                Run::server(&run),
                crate::model_choice::destination(endpoint)
            );
            run.unheld = Some(RunEnd::Exited {
                code,
                output: Vec::new(),
                errors: Vec::new(),
            });
            let _ = run.poll();
            assert_eq!(
                crate::probe_memory::passed(&model, now).is_none(),
                forgets,
                "{code}"
            );
            drop(run);
            let _ = std::fs::remove_dir_all(&dir);
        }
        assert!(model_failed(i32::from(RunFailure::ModelSilent.code())));
        assert!(model_failed(i32::from(RunFailure::RequestRefused.code())));
        assert!(!model_failed(i32::from(RunFailure::OutOfSteps.code())));
        assert!(!model_failed(i32::from(
            RunFailure::ModelUnavailable.code()
        )));
    }

    #[test]
    fn dropping_a_helper_signals_stop_and_removes_its_directory() {
        let dir = helper_dir("drop");
        let run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
        let stop = Arc::clone(&run.stop);
        let cut = run.egress_cut.clone();
        drop(run);
        let stopped = stop.load(Ordering::Acquire);
        let removed = !dir.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(stopped, "drop must stop a session that never connected");
        assert!(removed, "drop must remove the run directory");
        assert!(cut.is_cut(), "drop must cut its session's egress");
    }

    #[test]
    fn a_helper_past_its_time_is_killed() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("linger");
        let script = dir.join("linger");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::ZERO);
        assert!(!run.egress_cut.is_cut());
        assert_eq!(run.poll_end(), Some(RunEnd::TimedOut));
        assert!(!dir.exists());
        assert!(
            run.egress_cut.is_cut(),
            "a model call in flight would be waited for"
        );
    }

    /// A run nobody waits for whose key was refused ends as that, whatever
    /// its agent exited with, and says whether it had acted (#1444). A chat's
    /// ends as its agent says; and an agent that says so with no refusal the
    /// broker saw is a run that failed.
    #[test]
    fn a_run_whose_key_was_refused_ends_as_that() {
        use hatchling_scheduler::Ending;
        let root = std::env::temp_dir().join("hatchling-key-refused");
        let says = i32::from(hatchling_core::run_failure::RunFailure::KeyRefused.code());
        let ended = |name: &str, code: i32, alone: bool, refused: bool, acted: bool| {
            let dir = helper_dir(name);
            let mut run = helper_run(Path::new("/bin/sh"), &dir, Duration::from_secs(30));
            if alone {
                run.pausable = Some(Pausable::new(&root, name, &run.hit, false));
            }
            run.hit.key_told(refused);
            if acted {
                run.hit.acts();
            }
            run.unheld = Some(RunEnd::Exited {
                code,
                output: b"this far".to_vec(),
                errors: b"the provider's words".to_vec(),
            });
            let said = run.poll().unwrap();
            (said, run.ending())
        };
        for (name, code, acted) in [("key-says", says, false), ("key-other", 1, true)] {
            let (said, ending) = ended(name, code, true, true, acted);
            assert_eq!(said, Err(String::from(crate::chat_run::KEY_REFUSED)));
            assert_eq!(ending, Some(Ending::KeyRefused { acted }));
        }
        let (_, ending) = ended("key-chat", says, false, true, false);
        assert_eq!(ending, Some(Ending::Exited(says)));
        let (_, ending) = ended("key-claimed", says, true, false, false);
        assert_eq!(ending, Some(Ending::Exited(says)), "the agent's word alone");
        let (said, ending) = ended("key-answered", 0, true, true, false);
        assert_eq!((said, ending), (Ok(String::from("this far")), None));
        // Refused, then stopped by the pause, it keeps its turn: unless it
        // had done something, or its key was never refused.
        let paused = |name: &str, refused: bool, acted: bool| {
            let mut run = exited_run(name, 1, "");
            run.pausable = Some(Pausable::new(&root, name, &run.hit, false));
            run.unheld = Some(RunEnd::Paused);
            run.hit.key_told(refused);
            if acted {
                run.hit.acts();
            }
            let _ = run.poll().unwrap();
            run.ending()
        };
        assert_eq!(
            paused("key-paused", true, false),
            Some(Ending::KeyRefused { acted: false })
        );
        assert_eq!(paused("key-paused-acted", true, true), Some(Ending::Paused));
        assert_eq!(paused("paused-alone", false, false), Some(Ending::Paused));
    }

    /// A run whose agent got no answer from its model ends by what its server
    /// said, when the broker saw that; one that ended for another reason ends
    /// as its agent says (#1276).
    #[test]
    fn a_run_its_server_told_why_ends_with_that() {
        use crate::held_check::ServerSaid;
        use hatchling_core::run_failure::RunFailure;
        let code = |failure: RunFailure| i32::from(failure.code());
        let unavailable = code(RunFailure::ModelUnavailable);
        let steps = code(RunFailure::OutOfSteps);
        for (name, exits, said, ends) in [
            ("said-none", unavailable, None, unavailable),
            (
                "said-no-model",
                unavailable,
                Some(ServerSaid::NoSuchModel),
                code(RunFailure::NoSuchModel),
            ),
            (
                "said-fault",
                unavailable,
                Some(ServerSaid::Fault),
                code(RunFailure::ServerFault),
            ),
            ("said-steps", steps, Some(ServerSaid::Fault), steps),
            ("said-plain", 1, Some(ServerSaid::NoSuchModel), 1),
            // Its agent's word alone makes neither of the broker's two.
            (
                "said-by-itself",
                code(RunFailure::NoSuchModel),
                None,
                unavailable,
            ),
            (
                "said-fault-by-itself",
                code(RunFailure::ServerFault),
                None,
                unavailable,
            ),
            (
                "said-otherwise",
                code(RunFailure::NoSuchModel),
                Some(ServerSaid::Fault),
                code(RunFailure::ServerFault),
            ),
        ] {
            let mut run = exited_run(name, exits, "");
            run.hit.server_told(said);
            // The log keeps the agent's own word.
            let failed = run.poll().unwrap().unwrap_err();
            let logged = format!("the run exited {exits}:");
            assert!(failed.starts_with(&logged), "{failed}");
            let ending = Some(hatchling_scheduler::Ending::Exited(ends));
            assert_eq!(run.ending(), ending, "{name}");
        }
    }

    /// A run says whether its model answered it as the broker saw that,
    /// whatever its agent exited with (#1444).
    #[test]
    fn a_run_whose_model_answered_says_so() {
        for (name, code, answered) in [
            ("answer-none", 0, false),
            ("answer-ok", 0, true),
            ("answer-then-failed", 1, true),
        ] {
            let mut run = exited_run(name, code, "");
            if answered {
                run.hit.model_answered();
            }
            let _ = run.poll().unwrap();
            assert_eq!(run.answered(), answered, "{name}");
        }
    }

    /// A run nobody waits for whose model's calls were used up before one
    /// was answered ends as that, whatever its agent exited with, and one the
    /// pause stopped after that too (#1444). One that had done something ends
    /// as any that failed, and a chat's as its agent says.
    #[test]
    fn a_run_whose_models_calls_were_used_up_ends_as_that() {
        use hatchling_scheduler::Ending;
        let root = std::env::temp_dir().join("hatchling-calls-used-up");
        let busy = i32::from(hatchling_core::run_failure::RunFailure::ModelBusy.code());
        let exited = || RunEnd::Exited {
            code: busy,
            output: Vec::new(),
            errors: b"the provider's words".to_vec(),
        };
        let ends = |name: &str, end: RunEnd, alone: bool, acted: bool| {
            let mut run = exited_run(name, 1, "");
            if alone {
                run.pausable = Some(Pausable::new(&root, name, &run.hit, false));
            }
            if name.ends_with("-last") {
                run.hit.last_try();
            }
            run.hit.used_up_told(77);
            if acted {
                run.hit.acts();
            }
            run.unheld = Some(end);
            let said = run.poll().unwrap();
            (said, run.ending())
        };
        let turned_away = (
            Err(String::from(crate::chat_run::CALLS_USED_UP)),
            Some(Ending::CallsUsedUp { until: 77 }),
        );
        assert_eq!(ends("used-up", exited(), true, false), turned_away);
        assert_eq!(
            ends("used-paused", RunEnd::Paused, true, false),
            turned_away
        );
        for (name, alone, acted) in [("used-acted", true, true), ("used-chat", false, false)] {
            let (_, ending) = ends(name, exited(), alone, acted);
            assert_eq!(ending, Some(Ending::Exited(busy)), "{name}");
        }
        // On its last try it says the same: the dispatcher ends it. Paused,
        // it's the pause that stopped it.
        assert_eq!(ends("used-last", exited(), true, false), turned_away);
        for (name, acted) in [("used-paused-acted", true), ("used-paused-last", false)] {
            let (_, ending) = ends(name, RunEnd::Paused, true, acted);
            assert_eq!(ending, Some(Ending::Paused), "{name}");
        }
    }

    /// The broker's own minute, whole: while the key is refused a schedule
    /// waits and its owner is told, once, and once let go it starts and
    /// they're told that too (#1444).
    #[test]
    fn a_minute_holds_what_is_due_and_tells_the_owner() {
        use hatchling_core::ui::{ChatAuthor, UiEventBody};
        use hatchling_core::{ScheduleGrant, ScheduleSpec};
        /// Starts runs that end at once, and counts them.
        #[derive(Default)]
        struct Starts(std::cell::Cell<u32>);
        struct Done;
        impl Run for Done {
            fn poll(&mut self) -> Option<Result<String, String>> {
                Some(Ok(String::from("done")))
            }
        }
        impl Launcher for Starts {
            type Run = Done;
            fn launch(&self, _: RunRequest) -> Result<Done, String> {
                self.0.set(self.0.get().saturating_add(1));
                Ok(Done)
            }
        }
        let scratch = crate::api_auth::tests::scratch("minute-refused");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.scheduler = SchedulerConfig {
            root: scratch.0.join("schedules"),
            model_endpoint: Some(String::from("https://minute.refused.test/v1")),
            model_name: Some(String::from("m")),
            ..SchedulerConfig::disabled()
        };
        let key = MasterKey::generate().unwrap();
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let at = |second| Timestamp::from_second(second).unwrap();
        let once = hatchling_scheduler::validate(
            String::from("sch-once"),
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &std::collections::BTreeSet::from([send]),
            at(1_790_000_000),
        )
        .unwrap();
        let due = once.next_due;
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, &key);
        assert!(store.insert(&once).unwrap());
        let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
        crate::app_stream::stream(&config).attach(Arc::clone(&bus));
        let told = || {
            bus.after(None)
                .into_iter()
                .filter_map(|event| {
                    let UiEventBody::ChatMessage(message) = event.body else {
                        return None;
                    };
                    (message.author == ChatAuthor::System).then_some(message.text)
                })
                .collect::<Vec<_>>()
        };
        let server =
            crate::model_hold::Connection::of("https://minute.refused.test/v1", "m").unwrap();
        crate::model_hold::turned_away(&server, crate::model_hold::Why::Key, due, due);
        let starts = Starts::default();
        let mut minutes = Minutes::starting(&config, &key);
        let mut each = |second| {
            let loops = crate::background_ops::NoLoops;
            minutes.each(&config, &key, None.into(), &starts, &loops, at(second));
            (starts.0.get(), told())
        };
        let (started, said) = each(due + 60);
        assert_eq!((started, said.len()), (0, 1), "{said:?}");
        assert!(
            said.iter()
                .any(|text| text.contains("has refused Hatchling's key")),
            "{said:?}"
        );
        assert_eq!(each(due + 120), (0, said.clone()));
        // The schedules had the last try, and the background's work waits
        // too: this one is left to it.
        let whose = crate::model_hold::Tries::Schedules;
        crate::model_hold::tried(&config.scheduler, at(due + 121), whose);
        assert_eq!(each(due + 3721), (0, said));
        crate::model_hold::answered(&server, due + 3730, due + 3731);
        let (started, said) = each(due + 3780);
        assert_eq!((started, said.len()), (1, 1), "not yet: {said:?}");
        let (started, said) = each(due + 4380);
        assert_eq!((started, said.len()), (1, 2), "{said:?}");
        assert!(
            said.iter().any(|text| text.ends_with("can run again.")),
            "{said:?}"
        );
    }

    /// The same minute, and the looks between two, for a run whose model's
    /// calls are used up: its end is taken before the next, the owner's told
    /// at that one, it starts at the time its provider gave, and they're told
    /// that it's over once it stays so (#1444).
    #[test]
    fn a_minute_and_the_looks_between_hold_a_run_that_was_used_up() {
        use hatchling_core::{ScheduleGrant, ScheduleSpec};
        use hatchling_scheduler::Ending;
        use hatchling_scheduler::Store as _;
        const SERVER: &str = "https://minute.used.test/v1";
        /// The first run's model calls are used up, until then; the others'
        /// aren't.
        struct Starts(std::cell::Cell<u32>, i64);
        struct Ended(bool);
        impl Run for Ended {
            fn poll(&mut self) -> Option<Result<String, String>> {
                Some(if self.0 {
                    Err(String::from("used up"))
                } else {
                    Ok(String::from("done"))
                })
            }
            fn ending(&self) -> Option<Ending> {
                self.0.then_some(Ending::CallsUsedUp { until: 0 })
            }
        }
        impl Launcher for Starts {
            type Run = Ended;
            fn launch(&self, request: RunRequest) -> Result<Ended, String> {
                self.0.set(self.0.get().saturating_add(1));
                let first = self.0.get() == 1;
                if first {
                    let server = crate::model_hold::Connection::of(SERVER, "m").unwrap();
                    let why = crate::model_hold::Why::UsedUp { until: self.1 };
                    let at = request.due.as_second();
                    crate::model_hold::turned_away(&server, why, at, at);
                }
                Ok(Ended(first))
            }
        }
        let scratch = crate::api_auth::tests::scratch("minute-used-up");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.scheduler = SchedulerConfig {
            root: scratch.0.join("schedules"),
            model_endpoint: Some(String::from(SERVER)),
            model_name: Some(String::from("m")),
            ..SchedulerConfig::disabled()
        };
        let key = MasterKey::generate().unwrap();
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let at = |second| Timestamp::from_second(second).unwrap();
        let once = hatchling_scheduler::validate(
            String::from("sch-once"),
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &std::collections::BTreeSet::from([send]),
            at(1_790_000_000),
        )
        .unwrap();
        let due = once.next_due;
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, &key);
        assert!(store.insert(&once).unwrap());
        let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
        crate::app_stream::stream(&config).attach(Arc::clone(&bus));
        let starts = Starts(std::cell::Cell::new(0), due + 3_600);
        let loops = crate::background_ops::NoLoops;
        let mut minutes = Minutes::starting(&config, &key);
        // The minute, and a look ten seconds on: what's started, what's told
        // in the chat by then, and whether the fire is over.
        let mut each = |second| {
            minutes.each(&config, &key, None.into(), &starts, &loops, at(second));
            let now = at(second + 10);
            let dispatcher = &mut minutes.dispatcher;
            let _ = gather_in(dispatcher, &config, &key, None.into(), &starts, now).unwrap();
            let told = bus.after(None).into_iter().filter(|event| {
                matches!(&event.body, hatchling_core::ui::UiEventBody::ChatMessage(message)
                    if message.text.contains("minute.used.test"))
            });
            let waits = store
                .load()
                .unwrap()
                .iter()
                .any(|kept| kept.due() == Some(at(due)) && kept.ledger.occurrence.is_none());
            (starts.0.get(), told.count(), waits)
        };
        assert_eq!(each(due), (1, 0, true), "taken before the next minute");
        assert_eq!(each(due + 60), (1, 1, true));
        assert_eq!(each(due + 3_540), (1, 1, true));
        assert_eq!(each(due + 3_600), (2, 1, false), "its time has come");
        assert_eq!(each(due + 4_140), (2, 1, false));
        assert_eq!(each(due + 4_200), (2, 2, false), "over");
    }

    /// A hit ends a run the moment it's next looked at, however long it
    /// has left: killed, its directory gone, and told as a stop.
    #[test]
    fn a_run_with_a_hit_is_killed_and_ends_stopped() {
        use std::os::unix::fs::PermissionsExt as _;

        use hatchling_scheduler::SentTo;
        let dir = helper_dir("hit");
        let script = dir.join("linger");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        assert_eq!(run.poll(), None, "no hit: it runs on");
        run.hit.record(SentTo::Website);
        let started = Instant::now();
        assert_eq!(
            run.poll(),
            Some(Err(String::from(crate::chat_run::stopped_told(
                SentTo::Website
            ))))
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "killed, not waited for"
        );
        assert_eq!(
            run.ending(),
            Some(hatchling_scheduler::Ending::Stopped(SentTo::Website))
        );
        assert!(!dir.exists());
    }

    /// A chat run its owner stops ends the moment it's next looked at, as
    /// one with a hit does: killed, its directory gone, and told so. Once
    /// it's dropped it can't be stopped, and nor can a run never started
    /// (WO-051).
    #[test]
    fn a_chat_run_its_owner_stops_is_killed_and_ends_stopped_by_them() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("owner-stop");
        let script = dir.join("linger");
        std::fs::write(
            &script,
            "#!/bin/sh
exec sleep 30
",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        let cell = format!("owner-stop-{}", std::process::id());
        run.stoppable = Some(Stoppable::new(&cell, &run.hit));
        assert_eq!(run.poll(), None, "not stopped: it runs on");
        assert!(!stop_chat_run("never-started"));
        let started = Instant::now();
        assert!(stop_chat_run(&cell));
        assert_eq!(
            run.poll(),
            Some(Err(String::from(crate::chat_run::YOU_STOPPED)))
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "killed, not waited for"
        );
        assert_eq!(
            run.ending(),
            Some(hatchling_scheduler::Ending::OwnerStopped)
        );
        assert!(!dir.exists());
        drop(run);
        assert!(!stop_chat_run(&cell), "its place went with it");
    }

    /// The pause board keeps each store's pause and runs apart: a run
    /// dropped leaves the others on it, another store's pause is its own,
    /// and lifting one leaves the other's on (WO-070).
    #[test]
    fn the_pause_board_keeps_each_stores_pause_and_runs_apart() {
        let root = |name: &str| {
            std::env::temp_dir().join(format!("hatchling-board-{name}-{}", std::process::id()))
        };
        let (first, second) = (root("first"), root("second"));
        let (kept, dropped, twin) = (HeldHit::default(), HeldHit::default(), HeldHit::default());
        let _kept = Pausable::new(&first, "kept", &kept, false);
        drop(Pausable::new(&first, "dropped", &dropped, false));
        let _twin = Pausable::new(&second, "kept", &twin, false);
        drop(Pausable::new(&second, "gone", &HeldHit::default(), false));
        assert_eq!(pauses_of(&second), 0);
        assert_eq!(
            pause_runs(&second, false),
            ["kept"],
            "the other store's own run"
        );
        assert_eq!((pauses_of(&first), pauses_of(&second)), (0, 1));
        assert!(owner_paused(&second) && !owner_paused(&first));
        assert!(twin.paused() && !kept.over());
        assert_eq!(
            pause_runs(&first, false),
            ["kept"],
            "a run dropped leaves the other"
        );
        assert!(kept.paused() && !dropped.over());
        let late = HeldHit::default();
        let _late = Pausable::new(&first, "late", &late, false);
        assert!(late.paused(), "both paused: a run launched is stopped");
        resume_runs(&first);
        let (on_first, on_second) = (HeldHit::default(), HeldHit::default());
        let _on_first = Pausable::new(&first, "after", &on_first, false);
        let _on_second = Pausable::new(&second, "after", &on_second, false);
        assert!(!on_first.over(), "lifted");
        assert!(on_second.paused(), "the other store's pause stays");
        resume_runs(&second);
        pause_runs(&second, true);
        assert!(!owner_paused(&second), "for their being away");
        resume_runs(&second);
        pause_runs(&second, false);
        assert_eq!(
            (pauses_of(&first), pauses_of(&second)),
            (1, 3),
            "counted, lifted or not"
        );
        resume_runs(&second);
    }

    /// A run without its owner, in flight as they pause, ends the moment
    /// it's next looked at: killed, its directory gone, and kept as the
    /// pause's. Once it's dropped the pause has nothing of it to stop
    /// (WO-070).
    #[test]
    fn a_run_in_flight_as_the_owner_pauses_is_killed_and_ends_paused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("paused");
        let script = dir.join("linger");
        std::fs::write(
            &script,
            "#!/bin/sh
exec sleep 30
",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        let root =
            std::env::temp_dir().join(format!("hatchling-paused-root-{}", std::process::id()));
        run.pausable = Some(Pausable::new(&root, "paused-run", &run.hit, false));
        assert_eq!(run.poll(), None, "not paused: it runs on");
        let started = Instant::now();
        assert_eq!(pause_runs(&root, false), ["paused-run"]);
        assert_eq!(
            run.poll(),
            Some(Err(String::from(crate::chat_run::YOU_PAUSED)))
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "killed, not waited for"
        );
        assert_eq!(run.ending(), Some(hatchling_scheduler::Ending::Paused));
        assert!(!dir.exists());
        drop(run);
        assert!(
            pause_runs(&root, false).is_empty(),
            "its place went with it"
        );
        resume_runs(&root);
    }

    /// A run that ended before it was looked at, its owner having stopped
    /// it, is stopped too: what it wrote is never delivered (WO-051).
    #[test]
    fn a_run_that_exited_after_its_owners_stop_is_stopped_and_its_output_dropped() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("owner-stop-exit");
        let script = dir.join("answers");
        std::fs::write(
            &script,
            "#!/bin/sh
echo the answer
",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        run.child.wait_deadline(Duration::from_secs(10)).unwrap();
        run.hit.stop();
        assert_eq!(run.poll_end(), Some(RunEnd::OwnerStopped));
        assert!(!dir.exists());
        assert!(run.egress_cut.is_cut());
    }

    /// A run that had ended as the pause landed, and only waited to be
    /// looked at, isn't the pause's: it isn't among those stopped, and what
    /// it wrote is its answer (#1267).
    #[test]
    fn a_run_done_before_the_pause_keeps_its_answer() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("done-before-pause");
        let script = dir.join("answers");
        std::fs::write(&script, "#!/bin/sh\necho the answer\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        run.hit.hold(&run.child);
        let root = std::env::temp_dir().join(format!("hatchling-done-root-{}", std::process::id()));
        run.pausable = Some(Pausable::new(&root, "done-run", &run.hit, false));
        let started = Instant::now();
        while !run.child.has_ended().unwrap() {
            assert!(started.elapsed() < Duration::from_secs(10), "never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(pause_runs(&root, false).is_empty(), "nothing was stopped");
        assert_eq!(run.poll(), Some(Ok(String::from("the answer"))));
        assert_eq!(run.ending(), None);
        resume_runs(&root);
    }

    /// A launched run counts its session from before its cell starts until
    /// the session is over: with the cell gone, a pause still ends the run
    /// while its session is being served, and not once that's over (#1267).
    #[test]
    fn a_launched_run_is_done_only_once_its_session_is_over() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("session-over");
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = config();
        config.agent_uid = PeerUid::from_kernel(
            hatchling_isolation::platform()
                .identity(None, 1)
                .unwrap()
                .principal,
        );
        let key = MasterKey::generate().unwrap();
        // What the helper leaves behind holds the session's channel open,
        // or nothing does.
        for (name, script, over) in [
            (
                "open",
                "#!/bin/sh\nexec 3<&0\nsleep 20 <&3 >/dev/null 2>&1 &\n",
                false,
            ),
            ("over", "#!/bin/sh\nexit 0\n", true),
        ] {
            let spawner = dir.join(format!("spawner-{name}"));
            std::fs::write(&spawner, script).unwrap();
            std::fs::set_permissions(&spawner, std::fs::Permissions::from_mode(0o755)).unwrap();
            let env = RunEnv {
                spawner,
                agent_bin: PathBuf::from("/bin/true"),
                run_root: dir.clone(),
                timeout: Duration::from_secs(30),
                chat_timeout: Duration::from_secs(30),
            };
            std::thread::scope(|scope| {
                let launcher = CellLauncher::new(scope, &config, &key, env);
                let mut run = launcher.launch(request(Vec::new())).unwrap();
                let started = Instant::now();
                let ready = |run: &CellRun<'_>| {
                    run.child.has_ended().unwrap()
                        && (!over
                            || run
                                .session
                                .as_ref()
                                .is_some_and(ScopedJoinHandle::is_finished))
                };
                while !ready(&run) {
                    assert!(started.elapsed() < Duration::from_secs(10), "{name}");
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(run.hit.pause(), !over, "{name}");
                assert_eq!(run.hit.paused(), !over, "{name}");
                let _ = run.teardown();
            });
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A run the pause stopped holds each follow-up it asked for that
    /// hasn't run, for the owner, as a stopped run does: it doesn't fire on
    /// its own once the pause is lifted (WO-070).
    #[test]
    fn a_run_the_pause_stopped_holds_its_followups() {
        use std::os::unix::fs::PermissionsExt as _;

        use hatchling_scheduler::{FollowupParent, OccurrenceState, Store as _};
        let dir = helper_dir("paused-followups");
        let script = dir.join("linger");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let key = MasterKey::generate().unwrap();
        let root = dir.with_extension("schedules");
        let _ = std::fs::remove_dir_all(&root);
        let store = crate::SealedScheduleStore::new(&root, &key);
        let grants = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let parent = FollowupParent {
            grants: &grants,
            channel: "local",
            depth: 0,
        };
        let mut followup = hatchling_scheduler::validate_followup(
            String::from("sch-mine"),
            &parent,
            String::from("again"),
            600,
            grants.clone(),
            Timestamp::now(),
        )
        .unwrap();
        followup.asked_by = Some(String::from("helper-test"));
        assert!(store.insert(&followup).unwrap());
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        run.followups = Some((root.clone(), &key));
        run.hit.pause();
        assert_eq!(
            run.poll(),
            Some(Err(String::from(crate::chat_run::YOU_PAUSED)))
        );
        let held = store
            .load()
            .unwrap()
            .into_iter()
            .find(|schedule| schedule.id == "sch-mine")
            .and_then(|schedule| schedule.ledger.occurrence)
            .map(|fire| fire.state);
        assert_eq!(held, Some(OccurrenceState::Stopped { started: false }));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A stopped run is over only once each follow-up it asked for that
    /// hasn't run is held for the owner: while the store can't hold them,
    /// it's tried again, after a while however often it's looked at, and no
    /// end is given. Another run's follow-up is left alone.
    #[test]
    fn a_stopped_run_is_over_only_once_its_followups_are_held() {
        use std::os::unix::fs::PermissionsExt as _;

        use hatchling_scheduler::{FollowupParent, OccurrenceState, SentTo, Store as _};
        let dir = helper_dir("hit-followups");
        let script = dir.join("linger");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let key = MasterKey::generate().unwrap();
        let root = dir.with_extension("schedules");
        let _ = std::fs::remove_dir_all(&root);
        let store = crate::SealedScheduleStore::new(&root, &key);
        let grants = vec![ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }];
        let parent = FollowupParent {
            grants: &grants,
            channel: "local",
            depth: 0,
        };
        for (id, run) in [("sch-mine", "helper-test"), ("sch-other", "another-run")] {
            let mut followup = hatchling_scheduler::validate_followup(
                id.to_owned(),
                &parent,
                String::from("again"),
                600,
                grants.clone(),
                Timestamp::now(),
            )
            .unwrap();
            followup.asked_by = Some(run.to_owned());
            assert!(store.insert(&followup).unwrap());
        }
        let broken = dir.with_extension("not-a-store");
        std::fs::write(&broken, "a file where the store should be").unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        run.followups = Some((broken.clone(), &key));
        run.hit.record(SentTo::Website);
        let from = Instant::now();
        assert_eq!(run.poll(), None, "over with its follow-ups free");
        let again = run.hold_again.unwrap();
        assert!(again >= from + Duration::from_secs(5), "each look is often");
        assert_eq!(run.poll(), None, "over with its follow-ups free");
        assert_eq!(run.ending(), None);
        run.followups = Some((root.clone(), &key));
        assert_eq!(run.poll(), None, "tried again at once");
        assert_eq!(run.hold_again, Some(again));
        run.hold_again = Some(from);
        assert_eq!(
            run.poll(),
            Some(Err(String::from(crate::chat_run::stopped_told(
                SentTo::Website
            ))))
        );
        let state = |id: &str| {
            store
                .load()
                .unwrap()
                .into_iter()
                .find(|schedule| schedule.id == id)
                .and_then(|schedule| schedule.ledger.occurrence)
                .map(|fire| fire.state)
        };
        assert_eq!(
            state("sch-mine"),
            Some(OccurrenceState::Stopped { started: false })
        );
        assert_eq!(state("sch-other"), None, "another run's follow-up held");
        let _ = std::fs::remove_file(&broken);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A run that ended before it was looked at, however it ended, is
    /// stopped too: what it wrote after the hit is never delivered.
    #[test]
    fn a_run_that_exited_after_a_hit_is_stopped_and_its_output_dropped() {
        use std::os::unix::fs::PermissionsExt as _;

        use hatchling_scheduler::SentTo;
        let dir = helper_dir("hit-exit");
        let script = dir.join("answers");
        std::fs::write(&script, "#!/bin/sh\necho the answer\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut run = helper_run(&script, &dir, Duration::from_secs(30));
        run.child.wait_deadline(Duration::from_secs(10)).unwrap();
        run.hit.record(SentTo::Page);
        assert_eq!(run.poll_end(), Some(RunEnd::Stopped(SentTo::Page)));
        assert_eq!(run.poll_end(), None, "an end is taken once");
        assert!(!dir.exists());
    }

    /// A cell can exit with its last frame still in the keeper's check, so
    /// it's seen gone before the hit lands. Here that's certain: the session
    /// records the hit only when the teardown stops it, which is after
    /// every look at the hit before it. The run is stopped however it
    /// seemed to end, and what it wrote is dropped.
    #[test]
    fn a_hit_that_lands_as_the_session_is_joined_stops_the_run() {
        use std::os::unix::fs::PermissionsExt as _;

        use hatchling_scheduler::SentTo;
        let seemed = [
            ("exits", "echo the answer", Duration::from_secs(30)),
            ("times-out", "exec sleep 30", Duration::ZERO),
            ("fails", "exit 3", Duration::from_secs(30)),
        ];
        for (name, script, timeout) in seemed {
            let dir = helper_dir(&format!("join-{name}"));
            let path = dir.join("cell");
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::thread::scope(|scope| {
                let mut run = helper_run(&path, &dir, timeout);
                let (stop, hit) = (Arc::clone(&run.stop), run.hit.clone());
                run.session = Some(scope.spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        std::thread::yield_now();
                    }
                    hit.record(SentTo::Website);
                }));
                let started = Instant::now();
                let end = loop {
                    if let Some(end) = run.poll_end() {
                        break end;
                    }
                    assert!(started.elapsed() < Duration::from_secs(20), "{name}");
                    std::thread::sleep(Duration::from_millis(5));
                };
                assert_eq!(end, RunEnd::Stopped(SentTo::Website), "{name}");
            });
            assert!(!dir.exists(), "{name}");
        }
    }

    /// A run's cell chooses what a session error quotes: its log line is
    /// escaped, so a newline in a frame forges nothing.
    #[test]
    fn a_runs_frame_cannot_forge_a_line_in_the_brokers_log() {
        use hatchling_core::framing::write_frame;
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (agent, broker) = UnixStream::pair().unwrap();
        hatchling_sys::net::send_fd(theirs.as_fd(), broker.as_fd()).unwrap();
        drop(broker);
        let cell_id: CellId = "run-forger".parse().unwrap();
        let hello = hatchling_core::AgentMessage::Hello {
            v: hatchling_core::PROTOCOL_VERSION,
            cell_id: cell_id.to_string(),
        };
        write_frame(&agent, &serde_json::to_vec(&hello).unwrap()).unwrap();
        write_frame(&agent, br#"{"kind":"x\nFORGED run admitted"}"#).unwrap();
        let config = crate::api_auth::tests::owner_config(None);
        let key = MasterKey::generate().unwrap();
        let logged = crate::test_log::captured(|| {
            let (stop, hit) = (AtomicBool::new(false), HeldHit::default());
            serve_run_session(
                &ours,
                cell_id,
                &config,
                &key,
                &stop,
                &hit,
                &hatchling_egress::Cut::default(),
            );
        });
        crate::test_log::assert_no_forged_line(&logged, "FORGED run admitted");
        let told: Vec<&str> = logged.lines().filter(|l| l.contains("WARN")).collect();
        assert!(
            told.len() == 1
                && told.iter().all(|line| {
                    line.contains("the broker ended a run's session")
                        && line.contains("run-forger")
                        && !line.contains("FORGED")
                }),
            "one warning says that the broker ended it, and quotes nothing"
        );
    }

    #[test]
    fn a_session_the_broker_ended_is_warned_of_and_one_that_is_over_isnt() {
        use std::io::ErrorKind::{TimedOut, WouldBlock};

        let cell_id: CellId = "run-ended".parse().unwrap();
        let io = || std::io::Error::other("gone");
        let late = std::io::Error::from;
        let silent = Some("it didn't say hello in time");
        let reason = || String::from("the cell's words");
        let sent = Some("it sent what the protocol doesn't allow");
        let own = Some("something of the broker's own failed");
        for (case, error, why) in [
            ("over", Error::SessionIo { source: io() }, None),
            ("never begun", Error::HandshakeIo { source: io() }, None),
            (
                "no hello",
                Error::HandshakeIo {
                    source: late(WouldBlock),
                },
                silent,
            ),
            (
                "none in time",
                Error::HandshakeIo {
                    source: late(TimedOut),
                },
                silent,
            ),
            (
                "late later on",
                Error::SessionIo {
                    source: late(TimedOut),
                },
                None,
            ),
            ("a frame", Error::SessionProtocol { reason: reason() }, sent),
            (
                "a hello",
                Error::HandshakeProtocol { reason: reason() },
                sent,
            ),
            ("a store", Error::ScheduleStore { reason: reason() }, own),
        ] {
            for stopped in [false, true] {
                let logged = crate::test_log::captured(|| session_ended(&error, stopped, &cell_id));
                let warned: Vec<&str> = logged.lines().filter(|l| l.contains("WARN")).collect();
                let why = why.filter(|_| !stopped);
                assert!(
                    warned.len() == usize::from(why.is_some())
                        && warned.iter().all(|line| {
                            line.contains(why.unwrap_or_default())
                                && line.contains("run-ended")
                                && !line.contains("the cell's words")
                        }),
                    "{case}, stopped {stopped}: warned of when it should be, in fixed words"
                );
            }
        }
    }

    #[test]
    fn a_helper_that_cannot_start_is_reported() {
        let dir = helper_dir("unstarted");
        let (_handoff, helper_end) = UnixStream::pair().unwrap();
        let error = start_helper(Path::new("/nonexistent/spawner"), "{}", &dir, helper_end)
            .err()
            .unwrap();
        assert!(
            error.starts_with("cannot start /nonexistent/spawner"),
            "{error}"
        );
        assert!(
            !dir.join(SPEC_FILE).exists(),
            "an unstarted helper's spec was left behind"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_helper_spawns_run_cells_and_the_connected_agent_cell_only() {
        const ONLY: &str = "agent-run spawns run cells and the broker's connected agent cell only";
        assert!(matches!(run_helper(None), Err(Error::Usage { .. })));
        assert!(matches!(
            run_helper(Some(&test_spec("not json"))),
            Err(Error::Usage { .. })
        ));
        // An agent cell with an endpoint.
        let agent = serde_json::to_string(&CellConfig::skill("cell-x").unwrap()).unwrap();
        let err = run_helper(Some(&test_spec(&agent))).unwrap_err();
        assert!(format!("{err}").contains(ONLY), "{err}");
        let mut browser = CellConfig::skill("cell-x").unwrap();
        browser.connected = true;
        browser.browser = Some(crate::cell::BrowserDirs {
            browser_dir: PathBuf::from("/opt/browser"),
            browser_name: String::from("chrome"),
            fonts: None,
            nss: Vec::new(),
            ca_keys: Vec::new(),
            relay: 1,
            handoff: PathBuf::from("/tmp/handoff"),
        });
        let err =
            run_helper(Some(&test_spec(&serde_json::to_string(&browser).unwrap()))).unwrap_err();
        assert!(format!("{err}").contains(ONLY), "{err}");
        let mut skill = CellConfig::skill("cell-x").unwrap();
        skill.skill_code = Some(PathBuf::from("/tmp/code"));
        skill.scheduled = Some(ScheduledRun {
            task: String::from("t"),
            missed: false,
            due: 0,
            model_endpoint: None,
            model_name: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            model_context_window: None,
            depth: 0,
            event: None,
            max_steps: None,
            deadline: None,
            token_budget: None,
            cached_share: CachedShare::FULL,
            subagent: false,
            chat: false,
            chat_memory: None,
            uses_others: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            builders: std::collections::BTreeMap::new(),
            tools: None,
            now: String::new(),
            seat: None,
        });
        let err =
            run_helper(Some(&test_spec(&serde_json::to_string(&skill).unwrap()))).unwrap_err();
        assert!(format!("{err}").contains(ONLY), "{err}");
        let mut speech = CellConfig::skill("cell-x").unwrap();
        speech.connected = true;
        speech.speech = Some(crate::SpeechPart {
            models: PathBuf::from("/opt/models"),
            voice: None,
        });
        let err =
            run_helper(Some(&test_spec(&serde_json::to_string(&speech).unwrap()))).unwrap_err();
        assert!(format!("{err}").contains(ONLY), "{err}");
        assert_eq!(AGENT_RUN_SUBCOMMAND, "agent-run");
    }

    /// A run's agent logs errors alone, whatever the broker's level; the
    /// broker's own agent cell logs at the broker's, or info.
    #[test]
    fn a_runs_agent_logs_errors_and_the_brokers_own_logs_as_the_broker() {
        let mut agent = CellConfig::skill("cell-x").unwrap();
        agent.connected = true;
        assert_eq!(agent_log_level(&agent, Some("debug")), LogLevel::Debug);
        assert_eq!(agent_log_level(&agent, Some("warn")), LogLevel::Warn);
        assert_eq!(agent_log_level(&agent, None), LogLevel::Info);
        assert_eq!(agent_log_level(&agent, Some("loud")), LogLevel::Info);
        agent.scheduled = Some(ScheduledRun {
            task: String::from("t"),
            missed: false,
            due: 0,
            model_endpoint: None,
            model_name: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            model_context_window: None,
            depth: 0,
            event: None,
            max_steps: None,
            deadline: None,
            token_budget: None,
            cached_share: CachedShare::FULL,
            subagent: false,
            chat: false,
            chat_memory: None,
            uses_others: false,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            builders: std::collections::BTreeMap::new(),
            tools: None,
            now: String::new(),
            seat: None,
        });
        assert_eq!(agent_log_level(&agent, Some("debug")), LogLevel::Error);
    }

    #[test]
    fn run_tokens_are_short_distinct_and_cell_ids() {
        let a = run_token().unwrap();
        let b = run_token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), RUN_TOKEN_LEN);
        assert!(a.starts_with("run-"));
        assert!(a.parse::<CellId>().is_ok(), "{a}");
        assert_eq!(RUN_TOKEN_LEN, 28);
        // A run's cell id is the reply the Library groups what it hands
        // over by (WO-043): one it would refuse would give nothing.
        assert!(crate::library::is_reply(&a), "{a}");
    }

    #[test]
    fn a_run_directory_is_fresh_and_owner_only() {
        let root =
            std::env::temp_dir().join(format!("hatchling-test-runroot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, held) = make_run_dir(&root, "run-abc").unwrap();
        assert_eq!(dir, root.join("run-abc"));
        assert!(hatchling_sys::in_use(&dir), "held while the run lives");
        drop(held);
        assert!(!hatchling_sys::in_use(&dir));
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&dir), 0o700);
        assert!(make_run_dir(&root, "run-abc").is_err(), "never reused");
        remove_run_dir(&dir);
        assert!(
            !dir.exists() && root.exists(),
            "the run's directory, and only it"
        );
        // Through the bounded walk: a tree deeper than it is only partly
        // removed, where remove_dir_all would take it all.
        let (deep, _held) = make_run_dir(&root, "run-def").unwrap();
        std::fs::create_dir_all(
            (0..hatchling_sys::tree::MAX_DEPTH + 2).fold(deep.clone(), |path, _| path.join("d")),
        )
        .unwrap();
        remove_run_dir(&deep);
        assert!(deep.exists(), "removed by the walk, not remove_dir_all");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_helper_gone_without_a_connection_ends_the_session_without_waiting_for_stop() {
        // The helper's end closes with nothing sent: the receive sees no
        // fd, not a timeout, so the session ends at once instead of
        // retrying until its run stops it.
        let (handoff, helper_end) = UnixStream::pair().unwrap();
        drop(helper_end);
        let config = config();
        let key = MasterKey::generate().unwrap();
        let stop = AtomicBool::new(false);
        let (ended, done) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                serve_run_session(
                    &handoff,
                    "run-1".parse().unwrap(),
                    &config,
                    &key,
                    &stop,
                    &HeldHit::default(),
                    &hatchling_egress::Cut::default(),
                );
                let _ = ended.send(());
            });
            let returned = done.recv_timeout(Duration::from_secs(2));
            stop.store(true, Ordering::Release);
            assert!(
                returned.is_ok(),
                "the session kept waiting on a helper that was gone"
            );
        });
    }

    #[test]
    fn a_run_session_is_served_on_the_connection_its_helper_sends() {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{AgentMessage, BrokerMessage, PROTOCOL_VERSION};
        let config = config();
        let key = MasterKey::generate().unwrap();
        // The second helper is slow: its connection comes after the
        // session's first wait for it ran out, and is still served.
        for (named, welcomed, late) in [("run-1", true, false), ("run-2", false, true)] {
            let (handoff, helper_end) = UnixStream::pair().unwrap();
            let (cell_end, agent) = UnixStream::pair().unwrap();
            agent
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let stop = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let session = scope.spawn(|| {
                    serve_run_session(
                        &handoff,
                        "run-1".parse().unwrap(),
                        &config,
                        &key,
                        &stop,
                        &HeldHit::default(),
                        &hatchling_egress::Cut::default(),
                    );
                });
                if late {
                    std::thread::sleep(ACCEPT_POLL * 4);
                }
                // The helper's part: send the owner's end, keep no copy.
                let mut cell = Some(cell_end);
                hatchling_sys::net::send_fd(helper_end.as_fd(), cell.as_ref().unwrap().as_fd())
                    .unwrap();
                drop(cell.take());
                let hello = AgentMessage::Hello {
                    v: PROTOCOL_VERSION,
                    cell_id: String::from(named),
                };
                write_frame(&agent, &serde_json::to_vec(&hello).unwrap()).unwrap();
                let reply: BrokerMessage =
                    serde_json::from_slice(&read_frame(&agent).unwrap()).unwrap();
                assert_eq!(
                    matches!(reply, BrokerMessage::Welcome { .. }),
                    welcomed,
                    "{named}: {reply:?}"
                );
                drop(agent);
                session.join().unwrap();
            });
        }
    }

    #[test]
    fn a_connected_run_cells_helper_hands_over_its_connection_alone() {
        use std::io::{Read as _, Write as _};
        let (handoff, broker) = UnixStream::pair().unwrap();
        // Nothing sent must fail this test, not hang it.
        broker
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (cell_end, mut program) = UnixStream::pair().unwrap();
        hand_over_connection(&handoff, Some(cell_end)).unwrap();
        let mut received = UnixStream::from(hatchling_sys::net::recv_fd(broker.as_fd()).unwrap());
        program.write_all(b"hi").unwrap();
        let mut got = [0u8; 2];
        received.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hi");
        // The helper kept no copy: once the broker's goes, the program
        // sees the connection end.
        drop(received);
        let mut rest = Vec::new();
        program
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!(program.read_to_end(&mut rest).unwrap(), 0);
        // No connection to hand over, or nowhere to send it: refused.
        assert!(matches!(
            hand_over_connection(&handoff, None),
            Err(Error::CellSpawn { reason }) if reason == "the run cell came without its connection"
        ));
        // Shut the helper's own sending side rather than dropping the
        // broker's end: a test elsewhere forking a cell at that moment holds
        // a copy of every descriptor until its exec, so the broker's end
        // could still be open and the send succeed.
        handoff.shutdown(std::net::Shutdown::Write).unwrap();
        let (cell_end, _program) = UnixStream::pair().unwrap();
        assert!(matches!(
            hand_over_connection(&handoff, Some(cell_end)),
            Err(Error::CellSpawn { reason }) if reason.starts_with("cannot hand the run's connection")
        ));
    }

    #[test]
    fn a_run_environment_needs_a_scheduler_and_an_agent_binary() {
        let mut off = config();
        off.scheduler = SchedulerConfig::disabled();
        off.scheduler.agent_bin = Some(PathBuf::from("/usr/lib/hatchling/hatchling-agent"));
        assert!(
            RunEnv::from_process(&off).is_none(),
            "no scheduler, no runs"
        );
        let no_agent = config();
        assert!(
            RunEnv::from_process(&no_agent).is_none(),
            "no agent binary, no runs"
        );
        let mut on = config();
        on.scheduler.agent_bin = Some(PathBuf::from("/usr/lib/hatchling/hatchling-agent"));
        let env = RunEnv::from_process(&on).unwrap();
        assert_eq!(
            env.agent_bin,
            PathBuf::from("/usr/lib/hatchling/hatchling-agent")
        );
        assert_eq!(env.run_root, PathBuf::from("/srv/hatchling/schedules.runs"));
        assert_eq!(env.timeout, DEFAULT_RUN_TIMEOUT);
        assert_eq!(env.spawner, std::env::current_exe().unwrap());
    }

    /// A helper's spec never travels in its arguments, which any local
    /// user can read: it's a file of its own in the run's private
    /// directory, owner-only, made new, and read once, from an absolute
    /// path, as text within its bound.
    #[test]
    fn a_helpers_spec_is_a_private_file_read_once_never_an_argument() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = helper_dir("spec");
        let spec = r#"{"history":"what the owner told the agent"}"#;
        let [subcommand, path] = spec_args(AGENT_RUN_SUBCOMMAND, &dir, spec).unwrap();
        assert_eq!(subcommand, AGENT_RUN_SUBCOMMAND);
        let path = path.into_string().unwrap();
        assert!(!path.contains("owner told"), "the spec is in an argument");
        assert_eq!(Path::new(&path), dir.join(SPEC_FILE));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(
            spec_args(AGENT_RUN_SUBCOMMAND, &dir, spec).is_err(),
            "a spec already there was written over"
        );
        assert_eq!(take_spec(Some(&path), "agent-run").unwrap(), spec);
        assert!(!Path::new(&path).exists(), "the spec outlived its read");
        let reason = |taken: Result<String, Error>| match taken {
            Err(Error::Usage { reason }) => reason,
            other => format!("not refused: {other:?}"),
        };
        assert!(reason(take_spec(Some(&path), "agent-run")).contains("cannot open"));
        assert_eq!(
            reason(take_spec(None, "agent-run")),
            "agent-run requires a cell spec"
        );
        assert!(reason(take_spec(Some("cell-spec.json"), "agent-run")).contains("absolute path"));
        let owner_only = |at: &Path| {
            use std::os::unix::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(at)
                .unwrap()
        };
        std::io::Write::write_all(&mut owner_only(Path::new(&path)), &[0xff, 0xfe]).unwrap();
        assert!(reason(take_spec(Some(&path), "agent-run")).contains("isn't text"));
        owner_only(Path::new(&path))
            .set_len(MAX_SPEC_BYTES + 1)
            .unwrap();
        assert!(reason(take_spec(Some(&path), "agent-run")).contains("longer than"));
        // A path a helper was started with by hand is never removed unless
        // it's a spec: named one, and a file of the helper's user's,
        // owner-only, not a link.
        let elsewhere = dir.join("notes.json");
        owner_only(&elsewhere);
        let elsewhere = elsewhere.to_str().unwrap();
        assert!(reason(take_spec(Some(elsewhere), "agent-run")).contains("named cell-spec.json"));
        assert!(
            Path::new(elsewhere).exists(),
            "a file not named a spec was removed"
        );
        std::os::unix::fs::symlink(elsewhere, &path).unwrap();
        assert!(reason(take_spec(Some(&path), "agent-run")).contains("not be a link"));
        assert!(Path::new(elsewhere).exists(), "a link's target was removed");
        assert!(
            std::fs::symlink_metadata(&path).is_ok(),
            "a link named a spec was removed"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, spec).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(reason(take_spec(Some(&path), "agent-run")).contains("owner-only"));
        assert!(
            Path::new(&path).exists(),
            "a file others can read was removed"
        );
        std::fs::remove_file(&path).unwrap();
        // One no helper read, forgotten.
        spec_args(AGENT_RUN_SUBCOMMAND, &dir, spec).unwrap();
        forget_spec(&dir);
        assert!(!Path::new(&path).exists(), "a forgotten spec stayed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A chat run gets the chat's clock and a run with nobody there its
    /// own, each told to its agent as a deadline that far from now; the
    /// shipped clocks are thirty minutes and ten (WO-051).
    #[test]
    fn a_run_is_clocked_by_its_kind_and_told_its_deadline() {
        assert_eq!(CHAT_RUN_TIMEOUT, Duration::from_secs(30 * 60));
        assert_eq!(DEFAULT_RUN_TIMEOUT, Duration::from_secs(10 * 60));
        let env = RunEnv {
            spawner: PathBuf::from("/bin/sh"),
            agent_bin: PathBuf::from("/bin/true"),
            run_root: PathBuf::from("/tmp"),
            timeout: Duration::from_secs(600),
            chat_timeout: Duration::from_secs(1800),
        };
        let config = crate::api_auth::tests::owner_config(None);
        let now = || {
            i64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            )
            .unwrap()
        };
        for (chat, clock) in [(true, 1800), (false, 600)] {
            let asked = RunRequest {
                chat,
                side: None,
                keeps_running: false,
                ..request(Vec::new())
            };
            let before = now();
            let (run, timeout) = clocked(&env, scheduled_run(&config, &asked));
            let after = now();
            assert_eq!(timeout, Duration::from_secs(clock), "{chat}");
            assert_eq!(run.token_budget, Some(run_tokens(chat)), "{chat}");
            let deadline = run.deadline.unwrap();
            assert!(
                (before + i64::try_from(clock).unwrap()..=after + i64::try_from(clock).unwrap())
                    .contains(&deadline),
                "{chat}: {deadline}"
            );
        }
        assert_eq!(deadline_after(Duration::MAX), i64::MAX);
    }

    /// A chat run's budget is two million input tokens and a run's with
    /// nobody there two hundred thousand, and a run's session is held to
    /// its kind's (WO-051).
    #[test]
    fn a_runs_session_is_held_to_its_kinds_token_budget() {
        assert_eq!((CHAT_RUN_TOKENS, RUN_TOKENS), (2_000_000, 200_000));
        assert_eq!(
            (run_tokens(true), run_tokens(false)),
            (CHAT_RUN_TOKENS, RUN_TOKENS)
        );
        let config = crate::api_auth::tests::owner_config(None);
        assert_eq!(
            config.scheduler.run_tokens, None,
            "the broker's own session has none"
        );
        let socket: SocketPath = "/tmp/hatchling-budget.sock".parse().unwrap();
        for chat in [true, false] {
            let asked = RunRequest {
                chat,
                side: None,
                keeps_running: false,
                ..request(Vec::new())
            };
            let scoped = scoped_config(&config, &asked, "run-1", socket.clone());
            assert_eq!(
                scoped.scheduler.run_tokens,
                Some(run_tokens(chat)),
                "{chat}"
            );
        }
    }
}
