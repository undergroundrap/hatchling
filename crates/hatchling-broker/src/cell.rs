//! Cell policy: what the broker's cells are, and the one call that
//! starts one.
//!
//! The broker owns every decision about a cell: its identity
//! (the configured uid base, which must equal the broker's
//! `HATCHLING_AGENT_UID`), which host directories it sees and whether it
//! may write them, its filter class, and its program, arguments and
//! environment. [`spawn_cell`] writes those decisions into a
//! [`CellSpec`] and hands it to the platform's isolation backend
//! (`hatchling-isolation`), which builds exactly that cell and
//! supervises it. Nothing here names a platform primitive.
//!
//! [`spawn_cell`] must be called before the broker starts its
//! connection threads: the backend forks, and forking a multi-threaded
//! process is unsound. In `main` the spawn happens between binding the
//! listener and `serve_forever`.
//!
//! The peer-credential story: `SO_PEERCRED` on the broker socket
//! reports the agent's uid as seen in the *broker's* namespace — the
//! shifted host uid, i.e. the id map's base. The operator therefore
//! sets `HATCHLING_AGENT_UID` to the cell's uid base
//! (`HATCHLING_CELL_UID_BASE`); the existing exact-equality peer gate
//! needs no change. In the other direction, the agent sees the broker
//! as the backend says it will (on Linux, the kernel overflow uid), and
//! the spawner hands that to the agent as `HATCHLING_BROKER_UID`.
//!
//! This module contains no `unsafe`, and every isolation mechanism goes
//! through the backend.

use std::path::{Path, PathBuf};

use hatchling_core::{LogLevel, SocketPath};
use hatchling_isolation::{
    Cell as _, CellIdentity, CellSpec, ENDPOINT_DIR, Endpoint, Exit, Exposure, Filter,
    IsolationBackend, Limits, Mapping, PROGRAM, Tool,
};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::environment as env;

/// Where a harness cell sees its work tree: its working
/// directory.
const IN_CELL_WORK: &str = "/work";

/// Where a harness cell sees its scratch directory: its `HOME`
/// and `TMPDIR`.
const IN_CELL_SCRATCH: &str = "/scratch";

/// Validated cell-spawner configuration.
///
/// Serializable so the broker can hand a prepared skill-cell config to
/// the spawner helper (see [`crate::skill_run`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellConfig {
    /// Host uid that in-cell uid 0 maps to. Always equals the broker's
    /// configured `HATCHLING_AGENT_UID`: [`CellConfig::from_env`]
    /// refuses to build a config where they differ, because
    /// `SO_PEERCRED` reports exactly this uid and the broker's peer
    /// gate would reject the agent.
    pub uid_base: u32,
    /// How many uids the map covers (in-cell `0..uid_count`).
    pub uid_count: u32,
    /// Host gid that in-cell gid 0 maps to, when it isn't `uid_base`'s
    /// number: a cell on the owner's subordinate ids.
    #[serde(default)]
    pub gid_base: Option<u32>,
    /// Where the cell's ids come from (`HATCHLING_CELL_IDS`).
    #[serde(default)]
    pub ids: CellIds,
    /// Absolute host path of the agent binary to run in the cell.
    pub agent_bin: PathBuf,
    /// Cell identity handed to the agent via `HATCHLING_CELL_ID`.
    pub cell_id: String,
    /// Absolute host path of the broker socket directory (bind-mounted
    /// at `/sock` in the cell).
    pub socket_dir: PathBuf,
    /// Absolute host path of the broker listen socket. [`spawn_cell`]
    /// gives the socket to [`CellConfig::uid_base`] before forking, and
    /// lets that uid traverse the directory, which stays the broker's, so
    /// the mapped agent can connect.
    pub socket_path: PathBuf,
    /// In-cell broker socket path handed to the agent
    /// (`/sock/<basename>`).
    pub in_cell_socket: String,
    /// The uid the agent sees for the broker: the broker's host uid
    /// translated through the cell's uid map (`uid - base` when mapped),
    /// or the kernel overflow uid when the broker is unmapped. Handed
    /// to the agent as `HATCHLING_BROKER_UID`; the agent's peer gate
    /// compares it against `SO_PEERCRED` with exact equality.
    pub broker_uid_in_cell: u32,
    /// Optional skill code directory for skill cells. When set, the
    /// directory is bind-mounted read-only at `/skill` in the cell, and
    /// the cell is a skill cell: no broker socket is mounted, and the
    /// program learns neither the socket's path nor the broker's uid.
    /// `None` for agent cells (no skill code). Set by
    /// [`crate::skill_cell::SkillCellConfig::new`], never by the agent
    /// path.
    pub skill_code: Option<PathBuf>,
    /// The scheduled run this cell executes (-2), if it is a run
    /// cell. The agent is started as `hatchling-agent run`, and its
    /// environment gains exactly the run's own variables, the task among them
    /// ([`ScheduledRun::env`]); nothing else about the cell changes.
    /// `None` for the broker's agent cell and for skill cells.
    #[serde(default)]
    pub scheduled: Option<ScheduledRun>,
    /// A harness cell's own part: its writable work tree and
    /// scratch directory, and the arguments the harness runs with. `None`
    /// for every other cell. A harness cell is a skill cell (no broker
    /// socket, nothing about the broker in its environment) that may
    /// write in exactly those two directories.
    #[serde(default)]
    pub harness: Option<HarnessDirs>,
    /// A browser cell's own part (WO-029). `None` for every other cell.
    /// A browser cell learns nothing about the broker but its own
    /// connection: no socket, no broker uid.
    #[serde(default)]
    pub browser: Option<BrowserDirs>,
    /// A speech cell's own part (WO-049). `None` for every other cell. A speech
    /// cell learns nothing about the broker, and has no way to it but its input
    /// and output.
    #[serde(default)]
    pub speech: Option<SpeechPart>,
    /// What the cell's program, and everything it starts, is held to.
    #[serde(default)]
    pub limits: CellLimits,
    /// Operator-delegated cgroup v2 parent. Unset uses the rlimit fallback.
    #[serde(default)]
    pub cgroup: Option<PathBuf>,
    /// Whether the agent reaches the broker over a connection made for
    /// this cell alone ([`CellHandle::connection`]) rather than the
    /// broker's socket. A connected cell sees no socket, and learns
    /// nothing about one. Set for the broker's own agent cell.
    #[serde(default)]
    pub connected: bool,
    /// The signed-in profile a browser cell is started for (WO-030), when
    /// its sign-ins may be filled into it: it then gets a vault channel,
    /// which the spawner hands the vault keeper named with the profile, and
    /// on which the keeper sends it a fill (WO-031). `None` otherwise.
    #[serde(default)]
    pub sign_ins_for: Option<String>,
    /// Whether its host paths were resolved when they were checked (by
    /// the spawner, which sets it): the cell is made only if each still
    /// resolves to itself ([`hatchling_isolation::CellSpec::resolved`]).
    #[serde(default)]
    pub resolved: bool,
}

/// Where cells get their uid and gid: `HATCHLING_CELL_IDS`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CellIds {
    /// The broker's own map (`own`, the default): any uid for a root
    /// broker, `HATCHLING_CELL_UID_BASE` or nobody's; an unprivileged
    /// broker's own uid, which its cells then share.
    #[default]
    Own,
    /// The owner's subordinate ids (`subordinate`, WO-014): the first of
    /// its `/etc/subuid` and `/etc/subgid` ranges, mapped by
    /// `newuidmap` and `newgidmap`, so an unprivileged broker's cells
    /// get a uid of their own.
    Subordinate,
}

impl CellIds {
    /// Its value in `HATCHLING_CELL_IDS`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Subordinate => "subordinate",
        }
    }

    /// Reads `HATCHLING_CELL_IDS` through `get`.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for anything but `own` or `subordinate`.
    pub fn parse(get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        match get(env::HATCHLING_CELL_IDS.name).as_deref() {
            None | Some("own") => Ok(Self::Own),
            Some("subordinate") => Ok(Self::Subordinate),
            Some(_) => Err(Error::InvalidConfig {
                key: "HATCHLING_CELL_IDS",
                reason: String::from("expected own or subordinate"),
            }),
        }
    }
}

/// How to give cells a uid other than the broker's: the end of every
/// refusal to serve a socket the agent's uid could reach.
pub(crate) const OWN_UID_HINT: &str = "give cells a uid of their own: run the broker as root, \
     or set HATCHLING_CELL_IDS=subordinate, with a range for this user in /etc/subuid and \
     /etc/subgid (the agent's uid is then the first id of the /etc/subuid range)";

/// The identity a cell gets from `backend`: the owner's subordinate ids
/// when `ids` says so, otherwise `count` uids from `principal` (or the
/// backend's default).
///
/// # Errors
///
/// [`Error::InvalidConfig`] if a subordinate cell is also given a base
/// or a count (its ranges decide them), or the backend's refusal.
fn cell_identity(
    backend: &impl IsolationBackend,
    ids: CellIds,
    principal: Option<u32>,
    count: Option<u32>,
) -> Result<CellIdentity, Error> {
    match ids {
        CellIds::Own => Ok(backend.identity(principal, count.unwrap_or(1))?),
        CellIds::Subordinate if principal.is_some() || count.is_some() => {
            Err(Error::InvalidConfig {
                key: "HATCHLING_CELL_IDS",
                reason: String::from(
                    "subordinate cells take their uid and gid from /etc/subuid and /etc/subgid: \
                     leave HATCHLING_CELL_UID_BASE and HATCHLING_CELL_UID_COUNT unset",
                ),
            })
        }
        CellIds::Subordinate => Ok(backend.subordinate_identity()?),
    }
}

/// The ids an agent cell takes, and the identity `backend` gives it, as
/// `get` configures them: `HATCHLING_CELL_IDS`, `HATCHLING_CELL_UID_BASE`
/// and `HATCHLING_CELL_UID_COUNT`.
///
/// # Errors
///
/// [`Error::InvalidConfig`] for a value that doesn't parse, and as
/// [`cell_identity`].
fn agent_ids(
    backend: &impl IsolationBackend,
    get: &impl Fn(&str) -> Option<String>,
) -> Result<(CellIds, CellIdentity), Error> {
    let ids = CellIds::parse(get)?;
    let principal = match get(env::HATCHLING_CELL_UID_BASE.name) {
        Some(raw) => Some(raw.parse::<u32>().map_err(|_| Error::InvalidConfig {
            key: "HATCHLING_CELL_UID_BASE",
            reason: String::from("expected a kernel uid as a base-10 u32"),
        })?),
        // Unset, a cell on the broker's own map takes the agent's uid: the
        // one base its peer gate admits, so it needn't be said twice.
        None if ids == CellIds::Own => get(env::HATCHLING_AGENT_UID.name)
            .map(|raw| crate::config::agent_uid_value(&raw))
            .transpose()?,
        None => None,
    };
    let count = match get(env::HATCHLING_CELL_UID_COUNT.name) {
        Some(raw) => Some(raw.parse::<u32>().map_err(|_| Error::InvalidConfig {
            key: "HATCHLING_CELL_UID_COUNT",
            reason: String::from("expected a count as a base-10 u32"),
        })?),
        None => None,
    };
    Ok((ids, cell_identity(backend, ids, principal, count)?))
}

/// The identity an agent cell runs as, as `get` configures it, and the
/// broker's uid as that cell sees it: what [`CellConfig::from_env`] gives
/// a run cell, read without one.
///
/// # Errors
///
/// As [`CellConfig::from_env`]'s identity.
pub(crate) fn agent_identity(
    get: &impl Fn(&str) -> Option<String>,
) -> Result<(CellIdentity, u32), Error> {
    let backend = hatchling_isolation::platform();
    let (_, identity) = agent_ids(&backend, get)?;
    Ok((identity, backend.broker_in_cell(&identity)?))
}

/// What every cell's program, and everything it starts, is held to.
///
/// The limits come from `HATCHLING_CELL_MAX_PROCESSES`, `HATCHLING_CELL_MAX_ADDRESS_SPACE`,
/// `HATCHLING_CELL_MAX_FILE_SIZE` and `HATCHLING_CELL_MAX_OPEN_FILES`:
/// each a positive count or number of bytes, or `unlimited` to leave the
/// broker's own. Each is both the cell's soft and its hard limit, so the
/// cell can't lift it; a value above the broker's own hard limit is held
/// at the broker's. With `HATCHLING_CELL_CGROUP`, processes count the whole
/// cell, and `HATCHLING_CELL_MAX_MEMORY` and `HATCHLING_CELL_MAX_CPUS` set its
/// aggregate memory and CPU limits. Without a group those two have no effect.
/// `HATCHLING_ALL_CELLS_MAX_MEMORY` holds every cell together ([`cells_group`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellLimits {
    /// How many processes, threads included, a cell may hold at once:
    /// 4096 unless configured.
    pub processes: Option<u64>,
    /// A program's address space, in bytes: unlimited unless configured.
    /// It isn't a memory bound: a runtime such as V8 reserves far more
    /// address space than it uses.
    pub address_space: Option<u64>,
    /// The largest file a program may write, in bytes: 8 GiB unless
    /// configured.
    pub file_size: Option<u64>,
    /// How many files a program may hold open at once: 8192 unless
    /// configured.
    pub open_files: Option<u64>,
    /// Whole-cell memory in bytes; only effective with a cgroup.
    #[serde(default)]
    pub memory: Option<u64>,
    /// CPU allowance in thousandths of a core; only effective with a cgroup.
    #[serde(default)]
    pub cpu_millis: Option<u64>,
}

impl Default for CellLimits {
    fn default() -> Self {
        Self {
            processes: Some(4096),
            address_space: None,
            file_size: Some(8 << 30),
            open_files: Some(8192),
            memory: None,
            cpu_millis: None,
        }
    }
}

impl CellLimits {
    /// The limits `get` sets; an unset one is its default.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidConfig`] for a value that is neither a
    /// positive base-10 number nor `unlimited`.
    fn parse(get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let defaults = Self::default();
        Ok(Self {
            processes: limit(
                &get,
                env::HATCHLING_CELL_MAX_PROCESSES.name,
                defaults.processes,
            )?,
            address_space: limit(
                &get,
                env::HATCHLING_CELL_MAX_ADDRESS_SPACE.name,
                defaults.address_space,
            )?,
            file_size: limit(
                &get,
                env::HATCHLING_CELL_MAX_FILE_SIZE.name,
                defaults.file_size,
            )?,
            open_files: limit(
                &get,
                env::HATCHLING_CELL_MAX_OPEN_FILES.name,
                defaults.open_files,
            )?,
            memory: limit(
                &get,
                env::HATCHLING_CELL_MAX_MEMORY.name,
                if get(env::HATCHLING_CELL_CGROUP.name).is_some() {
                    Some(half_the_memory(env::HATCHLING_CELL_MAX_MEMORY.name)?)
                } else {
                    None
                },
            )?,
            cpu_millis: cpu_limit(get(env::HATCHLING_CELL_MAX_CPUS.name).as_deref())?,
        })
    }
}

impl From<CellLimits> for Limits {
    fn from(limits: CellLimits) -> Self {
        Self {
            processes: limits.processes,
            address_space: limits.address_space,
            file_size: limits.file_size,
            open_files: limits.open_files,
            memory: limits.memory,
            cpu_millis: limits.cpu_millis,
        }
    }
}

/// One limit: `key`'s value, a positive base-10 number or `unlimited`
/// for none, or `default` when it's unset.
fn limit(
    get: &impl Fn(&str) -> Option<String>,
    key: &'static str,
    default: Option<u64>,
) -> Result<Option<u64>, Error> {
    match get(key).as_deref() {
        None => Ok(default),
        Some("unlimited") => Ok(None),
        Some(raw) => match raw.parse::<u64>() {
            Ok(0) | Err(_) => Err(Error::InvalidConfig {
                key,
                reason: String::from("expected a positive base-10 number, or `unlimited`"),
            }),
            Ok(value) => Ok(Some(value)),
        },
    }
}

/// Keeps malformed settings present, so validation cannot select a default.
/// Every cell setting read here rejects an empty value.
pub(crate) fn env_value(raw: Result<String, std::env::VarError>) -> Option<String> {
    match raw {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => Some(String::new()),
    }
}

/// Half the machine's memory, what one cell is held to, and all of them
/// together, unless `key` sets it.
fn half_the_memory(key: &'static str) -> Result<u64, Error> {
    hatchling_sys::cgroup::default_memory().map_err(|source| Error::InvalidConfig {
        key,
        reason: source.to_string(),
    })
}

/// The group every cell's own is made in, in the delegated `parent`, with
/// the memory for them all: half the machine's, so the owner's own programs
/// keep room, unless it's set (#1335).
fn group_for_all(parent: &Path, get: &impl Fn(&str) -> Option<String>) -> Result<PathBuf, Error> {
    let key = env::HATCHLING_ALL_CELLS_MAX_MEMORY.name;
    let memory = limit(get, key, Some(half_the_memory(key)?))?;
    hatchling_sys::cgroup::hold_together(parent, memory).map_err(|source| Error::InvalidConfig {
        key: env::HATCHLING_CELL_CGROUP.name,
        reason: source.to_string(),
    })
}

/// [`group_for_all`], by this process's own settings.
pub(crate) fn cells_group(parent: &Path) -> Result<PathBuf, Error> {
    group_for_all(parent, &|key| env_value(std::env::var(key)))
}

/// Validates an operator-provided cgroup parent; unset uses rlimits alone.
pub(crate) fn cgroup_parent(
    get: &impl Fn(&str) -> Option<String>,
) -> Result<Option<PathBuf>, Error> {
    get(env::HATCHLING_CELL_CGROUP.name)
        .map(|raw| {
            let parent = PathBuf::from(raw);
            // With a spawner running, it makes the cells' groups, and its
            // policy holds each to this one (WO-017): a broker that isn't
            // root may not write it. The serving broker checked it once,
            // at its start, before it dropped.
            if crate::spawner::spawner().is_none() {
                group_for_all(&parent, get)?;
            }
            Ok(parent)
        })
        .transpose()
}

/// A fractional core count, represented exactly in thousandths of a core.
fn cpu_limit(raw: Option<&str>) -> Result<Option<u64>, Error> {
    let refused = || Error::InvalidConfig {
        key: "HATCHLING_CELL_MAX_CPUS",
        reason: String::from(
            "expected a positive core count (at least 0.01, up to three decimal places), or `unlimited`",
        ),
    };
    let raw = match raw {
        None | Some("unlimited") => return Ok(None),
        Some(raw) => raw,
    };
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.len() > 3
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(refused());
    }
    let whole = whole.parse::<u64>().map_err(|_| refused())?;
    let fractional = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<u64>().map_err(|_| refused())? * 100,
        2 => fraction.parse::<u64>().map_err(|_| refused())? * 10,
        3 => fraction.parse::<u64>().map_err(|_| refused())?,
        _ => return Err(refused()),
    };
    whole
        .checked_mul(1000)
        .and_then(|millis| millis.checked_add(fractional))
        .filter(|millis| *millis >= 10 && millis.checked_mul(100).is_some())
        .map(Some)
        .ok_or_else(refused)
}

/// A harness cell's writable directories and arguments.
///
/// In the cell the work tree is `/work` (the harness's working
/// directory) and the scratch directory `/scratch` (its home and temp).
/// Both are bound writable, `nosuid,nodev`; everything else stays
/// read-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessDirs {
    /// The host directory bound at `/work`.
    pub work: PathBuf,
    /// The host directory bound at `/scratch`.
    pub scratch: PathBuf,
    /// The harness's arguments, after its program path.
    pub args: Vec<String>,
    /// A real CLI's network: `None` for a harness that runs
    /// offline, under the work-tree filter.
    pub network: Option<HarnessNetwork>,
}

/// What a real CLI's cell adds: its relay, the tools it may run,
/// and the environment that points it at the relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessNetwork {
    /// The relay's port on the cell's own loopback.
    pub relay: u16,
    /// The unix socket, in the broker's private run directory, where the
    /// spawner hands the cell's relay listener to the broker.
    pub handoff: PathBuf,
    /// The programs the cell may run, and the name it sees each at: the
    /// broker's copies of the pinned tools (WO-019), and the Codex host's.
    pub tools: Vec<(PathBuf, String)>,
    /// The CLI's own environment: its relay URL, its surrogate key, its
    /// `PATH`, and its quiet settings.
    pub env: Vec<(String, String)>,
}

/// A speech cell's own part (WO-049): what it sees, and whether it listens or
/// speaks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechPart {
    /// The host directory of the models. The cell sees its own files in it, and
    /// neither the other's nor another voice's, read-only in `/models`.
    pub models: PathBuf,
    /// The voice it speaks in, by name. One without listens.
    pub voice: Option<String>,
}

/// A browser cell's own part (WO-029): where its browser, fonts and
/// scratch directory are, and its relay.
///
/// In the cell the browser's directory is `/browser` and its fonts
/// `/fonts`, both read-only. `/scratch` (the profile, the font cache, its
/// home and temp) is the cell's private `tmpfs`, of
/// [`crate::browser_session::BROWSER_SCRATCH`]: no host path backs it, and
/// it is gone with the cell, however the cell ends. The cell's program is
/// the controller, which drives the browser over a pipe and the broker
/// over the cell's connection; its only network is the relay, which the
/// broker serves as a `CONNECT` proxy ([`crate::browser_proxy`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDirs {
    /// The host directory holding the browser, bound at `/browser`.
    pub browser_dir: PathBuf,
    /// The browser's file name in that directory.
    pub browser_name: String,
    /// The host directory of fonts bound at `/fonts`, if any. Without
    /// fonts the browser's renderer can't lay out text.
    pub fonts: Option<PathBuf>,
    /// The libraries NSS opens when the browser starts TLS, not when it's
    /// linked, so they aren't among the libraries it links: each bound at
    /// its own host path, with what it links.
    pub nss: Vec<PathBuf>,
    /// The operator's certificate authorities the browser trusts beside its
    /// own, by their keys' SHA-256 in standard base64.
    pub ca_keys: Vec<String>,
    /// The relay's port on the cell's own loopback.
    pub relay: u16,
    /// The unix socket, in the broker's private run directory, where the
    /// spawner hands the cell's relay listener to the broker.
    pub handoff: PathBuf,
}

impl BrowserDirs {
    /// The browser binary's host path.
    #[must_use]
    pub fn browser(&self) -> PathBuf {
        self.browser_dir.join(&self.browser_name)
    }
}

/// One scheduled run, as its cell receives it (-2).
///
/// Typed rather than free-form: a run cell can receive only these
/// values, under these names. The `missed` flag and the due time are
/// the broker's assertion, not the agent's.
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is a word of its own in the cell's environment"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledRun {
    /// The task text, given in the agent's environment ([`Self::env`]).
    pub task: String,
    /// Whether this fire is late because the broker missed it.
    pub missed: bool,
    /// When the fire was due, in Unix seconds.
    pub due: i64,
    /// The model endpoint the run uses, if the operator configured one.
    pub model_endpoint: Option<String>,
    /// The model name, likewise.
    pub model_name: Option<String>,
    /// Thinking mode for the ordinary model client; older specs retain the default.
    #[serde(default)]
    pub model_reasoning: hatchling_core::ModelReasoning,
    /// The API its model's server speaks (WO-066); a run kept from before
    /// speaks chat completions, as every run did.
    #[serde(default)]
    pub model_api: hatchling_core::ModelApi,
    /// Whether its model passed the capability probe within the day, as
    /// the broker saw (WO-061), with whether that probe carried
    /// `max_tokens`: its agent needn't ask again. None: it asks.
    #[serde(default)]
    pub model_probed: Option<bool>,
    /// The model's declared context window, in tokens, if the operator
    /// declared one.
    #[serde(default)]
    pub model_context_window: Option<u32>,
    /// The run's depth in its follow-up chain: 0 unless it is a
    /// follow-up.
    #[serde(default)]
    pub depth: u32,
    /// For a hook run, the event that fired it: the broker's
    /// own value, never text the agent wrote.
    #[serde(default)]
    pub event: Option<hatchling_core::HookSource>,
    /// For a subagent's run, its step budget: the agent's own
    /// loop bound, set by the broker.
    #[serde(default)]
    pub max_steps: Option<u32>,
    /// When the broker ends the run, in Unix seconds: its agent answers
    /// before it (WO-051). Set as the run is launched; the broker's own
    /// clock is what ends it.
    #[serde(default)]
    pub deadline: Option<i64>,
    /// The run's token budget, in input tokens summed over its model calls
    /// (WO-051): its agent answers before its next call would cross it. The
    /// broker's session holds the run to it.
    #[serde(default)]
    pub token_budget: Option<u64>,
    /// What a token read from the provider's cache counts toward that budget
    /// (#1583), which its agent is told when it's less than the whole. The
    /// broker's session counts by its own.
    #[serde(default)]
    pub cached_share: hatchling_core::CachedShare,
    /// Whether the run is a subagent: its agent then reports how
    /// it ended in a typed envelope.
    #[serde(default)]
    pub subagent: bool,
    /// Whether the run answers the user's message on the local channel:
    /// its agent then speaks with the chat prompt.
    #[serde(default)]
    pub chat: bool,
    /// For a side chat's own run, that its chat is kept separate (WO-082),
    /// which its agent is told. None for any other: it shares.
    #[serde(default)]
    pub chat_memory: Option<hatchling_core::ui::ChatMemory>,
    /// For a separate chat's own run, that the owner picked other chats for it
    /// to read (#1494), which its agent is told. Not which: that's the
    /// broker's to say, with what's found there.
    #[serde(default)]
    pub uses_others: bool,
    /// For a chat run, the conversation's last exchanges, oldest first
    /// (WO-026): the broker's record, never a cell's.
    #[serde(default)]
    pub history: Vec<hatchling_core::conversation::ChatExchange>,
    /// For a chat run, what the owner said earlier, in exchanges past the
    /// history's bounds, oldest first (WO-026): the broker's record too.
    #[serde(default)]
    pub earlier: Vec<String>,
    /// For a chat run, the broker's records of the runs it continues,
    /// oldest first, fitted to the window it's told (WO-053).
    #[serde(default)]
    pub records: Vec<hatchling_core::run_record::RunRecord>,
    /// For a chat run, what the owner's schedules said in its chat, oldest
    /// first, fitted to the window it's told (#1506).
    #[serde(default)]
    pub schedules_said: Vec<hatchling_core::schedule_said::ScheduleSaid>,
    /// For a chat run, the builder the operator names for each kind
    /// (WO-032): what its agent may propose with. Empty for every other
    /// run.
    #[serde(default)]
    pub builders: std::collections::BTreeMap<String, String>,
    /// The tool groups the operator turned on: what its agent offers
    /// the model of them. `None`, from an older spec, offers every one.
    #[serde(default)]
    pub tools: Option<std::collections::BTreeSet<hatchling_core::run_tools::ToolGroup>>,
    /// When the run started, as this machine says it: the weekday, the date,
    /// the time and the timezone (`hatchling_scheduler::clock`). Empty, from
    /// an older spec, says nothing.
    #[serde(default)]
    pub now: String,
    /// For a background loop's seat (WO-058), its packet: the cell runs
    /// `seat <task>` on it, the task naming the loop, and prints how the
    /// step ended. `None` for every other run.
    #[serde(default)]
    pub seat: Option<hatchling_core::seat::Packet>,
}

impl ScheduledRun {
    /// The variables a run cell adds to the agent environment, in a
    /// fixed order.
    #[must_use]
    pub fn env(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![
            (
                "HATCHLING_RUN_MISSED",
                String::from(if self.missed { "1" } else { "0" }),
            ),
            ("HATCHLING_RUN_DUE", self.due.to_string()),
            ("HATCHLING_RUN_DEPTH", self.depth.to_string()),
        ];
        if self.seat.is_none() {
            env.push(("HATCHLING_RUN_TASK", self.task.clone()));
        }
        if !self.now.is_empty() {
            env.push(("HATCHLING_RUN_NOW", self.now.clone()));
        }
        if let Some(event) = &self.event {
            env.push(("HATCHLING_RUN_EVENT", event.to_string()));
        }
        if let Some(steps) = self.max_steps {
            env.push(("HATCHLING_MODEL_MAX_STEPS", steps.to_string()));
        }
        if let Some(deadline) = self.deadline {
            env.push(("HATCHLING_RUN_DEADLINE", deadline.to_string()));
        }
        if let Some(budget) = self.token_budget {
            env.push(("HATCHLING_RUN_TOKEN_BUDGET", budget.to_string()));
        }
        if self.cached_share < hatchling_core::CachedShare::FULL {
            env.push((
                "HATCHLING_RUN_CACHED_SHARE",
                self.cached_share.percent().to_string(),
            ));
        }
        if self.subagent {
            env.push(("HATCHLING_RUN_SUBAGENT", String::from("1")));
        }
        env.extend(self.chat_env());
        if let Some(tools) = &self.tools {
            env.push((
                "HATCHLING_RUN_TOOLS",
                hatchling_core::run_tools::format(tools),
            ));
        }
        if let Some(endpoint) = &self.model_endpoint {
            env.push(("HATCHLING_MODEL_ENDPOINT", endpoint.clone()));
        }
        if let Some(name) = &self.model_name {
            env.push(("HATCHLING_MODEL_NAME", name.clone()));
        }
        if self.model_reasoning != hatchling_core::ModelReasoning::ProviderDefault {
            env.push((
                "HATCHLING_MODEL_REASONING",
                self.model_reasoning.as_setting().to_owned(),
            ));
        }
        if self.model_api != hatchling_core::ModelApi::ChatCompletions {
            env.push((
                "HATCHLING_MODEL_API",
                self.model_api.as_setting().to_owned(),
            ));
        }
        if let Some(bounded) = self.model_probed {
            env.push((
                "HATCHLING_MODEL_PROBED",
                String::from(if bounded { "bounded" } else { "unbounded" }),
            ));
        }
        if let Some(window) = self.model_context_window {
            env.push(("HATCHLING_MODEL_CONTEXT_WINDOW", window.to_string()));
        }
        // A packet that wouldn't fit leaves its variables unset, and the
        // seat fails for want of them: its launcher checks it first.
        if let Some(seat) = self.seat.as_ref().and_then(|seat| seat.env().ok()) {
            env.extend(seat);
        }
        env
    }

    /// The variables only a chat's run has: none for any other.
    fn chat_env(&self) -> Vec<(&'static str, String)> {
        if !self.chat {
            return Vec::new();
        }
        let mut env = Vec::new();
        env.push(("HATCHLING_RUN_CHAT", String::from("1")));
        if self.chat_memory == Some(hatchling_core::ui::ChatMemory::Separate) {
            env.push(("HATCHLING_RUN_APART", String::from("1")));
            if self.uses_others {
                env.push(("HATCHLING_RUN_USES", String::from("1")));
            }
        }
        // Typed, and bounded by the chat that recorded it. Strings
        // always encode, so nothing is ever dropped here.
        if !self.history.is_empty() {
            if let Ok(history) = serde_json::to_string(&self.history) {
                env.push(("HATCHLING_RUN_HISTORY", history));
            }
        }
        if !self.earlier.is_empty() {
            if let Ok(earlier) = serde_json::to_string(&self.earlier) {
                env.push(("HATCHLING_RUN_EARLIER", earlier));
            }
        }
        if !self.records.is_empty() {
            if let Ok(records) = serde_json::to_string(&self.records) {
                env.push(("HATCHLING_RUN_RECORD", records));
            }
        }
        if !self.schedules_said.is_empty() {
            if let Ok(said) = serde_json::to_string(&self.schedules_said) {
                env.push(("HATCHLING_RUN_SCHEDULES_SAID", said));
            }
        }
        if !self.builders.is_empty() {
            env.push((
                "HATCHLING_RUN_BUILDERS",
                hatchling_core::builders::format(&self.builders),
            ));
        }
        env
    }

    /// The agent's argv: `run`, or for a seat, `seat` and its loop. Never
    /// the task, which is in [`Self::env`]: any account on the machine can
    /// read a process's arguments (`ps`), and only its own user and root its
    /// environment.
    #[must_use]
    pub fn argv(&self) -> Vec<&str> {
        if self.seat.is_some() {
            vec![PROGRAM, "seat", self.task.as_str()]
        } else {
            vec![PROGRAM, "run"]
        }
    }
}

impl CellConfig {
    /// Holds cleanup ownership in the broker while a helper builds its cell.
    /// The helper gets a private parent; killing it cannot strand its leaves.
    /// With a spawner running, the spawner does ([`CellConfig::grouped`]).
    pub(crate) fn supervised_cgroup(
        &self,
    ) -> Result<(Self, Option<hatchling_sys::cgroup::CellCgroup>), Error> {
        self.grouped(crate::spawner::spawner().is_some())
    }

    /// The cell in a group of its own, held here, unless the spawner makes
    /// it (`by_spawner`): then the group is the spawner's to make and to
    /// end, around its helper (WO-017), the cell is left naming the
    /// delegated group, and nothing is held here. A broker holding the
    /// group could lift its cell's limits.
    ///
    /// A speech cell's has no swap (WO-049): what was said is held in memory
    /// alone, and never goes to the disk. Where that can't be set, there's no
    /// group, and so no cell.
    fn grouped(
        &self,
        by_spawner: bool,
    ) -> Result<(Self, Option<hatchling_sys::cgroup::CellCgroup>), Error> {
        if by_spawner {
            return Ok((self.clone(), None));
        }
        let create = if self.is_speech_cell() {
            hatchling_sys::cgroup::CellCgroup::create_without_swap
        } else {
            hatchling_sys::cgroup::CellCgroup::create
        };
        let group = self
            .cgroup
            .as_ref()
            .map(|parent| {
                create(
                    &cells_group(parent)?,
                    hatchling_sys::cgroup::CgroupLimits::default(),
                )
                .map_err(|source| Error::InvalidConfig {
                    key: "HATCHLING_CELL_CGROUP",
                    reason: source.to_string(),
                })
            })
            .transpose()?;
        let mut cell = self.clone();
        if let Some(group) = &group {
            cell.cgroup = Some(group.path().to_path_buf());
        }
        Ok((cell, group))
    }
    /// Refuses a vault the agent cell could see: the cell
    /// bind-mounts the broker socket's directory at `/sock`, so neither the
    /// vault root nor its key file may lie inside it. With an unprivileged
    /// broker the cell's uid owns the vault, so a vault there would be
    /// readable from inside.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidConfig`] naming the setting that put the
    /// vault or its key in the cell's view.
    pub fn refuse_vault_in_view(&self, vault: &crate::VaultConfig) -> Result<(), Error> {
        for (key, path) in [
            ("HATCHLING_VAULT_DIR", &vault.root),
            ("HATCHLING_VAULT_KEY_FILE", &vault.key_file),
        ] {
            if path.starts_with(&self.socket_dir) {
                return Err(Error::InvalidConfig {
                    key,
                    reason: format!(
                        "{} is inside the broker socket directory {}, which the agent cell mounts",
                        path.display(),
                        self.socket_dir.display()
                    ),
                });
            }
        }
        Ok(())
    }

    /// The base config for a skill cell: the default uid map (as
    /// [`CellConfig::from_env`] would choose it), the limits the
    /// environment sets ([`CellLimits`]), no program yet, and no
    /// broker socket. [`prepare_skill_cell`](crate::skill_cell::prepare_skill_cell)
    /// sets the verified program and code dir, which makes it a skill
    /// cell.
    ///
    /// # Errors
    ///
    /// Returns [`Error::CellMap`] if the default map fails policy
    /// validation for this broker's privilege level, or
    /// [`Error::InvalidConfig`] for a limit that doesn't parse.
    pub fn skill(cell_id: &str) -> Result<Self, Error> {
        Self::skill_with(cell_id, |key| env_value(std::env::var(key)))
    }

    /// [`CellConfig::skill`], on the ids `ids` whatever
    /// `HATCHLING_CELL_IDS` says: a choice made once, when the broker read
    /// its configuration.
    ///
    /// # Errors
    ///
    /// As [`CellConfig::skill`].
    pub(crate) fn skill_on(cell_id: &str, ids: CellIds) -> Result<Self, Error> {
        Self::skill_with(cell_id, |key| {
            if key == env::HATCHLING_CELL_IDS.name {
                Some(ids.name().to_owned())
            } else {
                env_value(std::env::var(key))
            }
        })
    }

    /// [`CellConfig::skill`], reading its configuration through `get`.
    pub(crate) fn skill_with(
        cell_id: &str,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, Error> {
        let backend = hatchling_isolation::platform();
        let ids = CellIds::parse(&get)?;
        let identity = cell_identity(&backend, ids, None, None)?;
        let broker_uid_in_cell = backend.broker_in_cell(&identity)?;
        Ok(Self {
            uid_base: identity.principal,
            uid_count: identity.count,
            gid_base: Some(identity.group),
            ids,
            agent_bin: PathBuf::new(),
            cell_id: cell_id.to_owned(),
            socket_dir: PathBuf::new(),
            socket_path: PathBuf::new(),
            in_cell_socket: String::new(),
            broker_uid_in_cell,
            skill_code: None,
            scheduled: None,
            harness: None,
            browser: None,
            speech: None,
            limits: CellLimits::parse(&get)?,
            cgroup: cgroup_parent(&get)?,
            connected: false,
            sign_ins_for: None,
            resolved: false,
        })
    }

    /// Whether the cell gets a vault channel (WO-031): a connected browser
    /// cell started for a profile's sign-ins. No other cell has one
    /// (#1282).
    #[must_use]
    pub const fn has_vault_channel(&self) -> bool {
        self.connected && self.sign_ins_for.is_some()
    }

    /// The identity the cell runs as.
    #[must_use]
    pub const fn identity(&self) -> CellIdentity {
        CellIdentity {
            principal: self.uid_base,
            group: match self.gid_base {
                Some(gid) => gid,
                None => self.uid_base,
            },
            count: self.uid_count,
            mapping: match self.ids {
                CellIds::Own => Mapping::Direct,
                CellIds::Subordinate => Mapping::Subordinate,
            },
        }
    }

    /// A run cell for one scheduled run (-2): the agent binary at
    /// `agent_bin`, reaching the broker only through the run's own
    /// socket at `socket` (whose directory is the only host path it
    /// mounts besides the binary and its libraries), with the uid map
    /// [`CellConfig::from_env`] would choose for `agent_uid`.
    ///
    /// # Errors
    ///
    /// As [`CellConfig::from_env`], and [`Error::InvalidConfig`] for a
    /// task containing a NUL byte (it could not be passed to `exec`).
    pub fn for_run(
        agent_bin: &Path,
        cell_id: &str,
        socket: &SocketPath,
        agent_uid: u32,
        run: ScheduledRun,
    ) -> Result<Self, Error> {
        if run.task.contains('\0') {
            return Err(Error::InvalidConfig {
                key: "scheduled run",
                reason: String::from("the task contains a NUL byte"),
            });
        }
        let agent_bin = agent_bin.to_string_lossy().into_owned();
        let mut config = Self::parse(
            |key| match key {
                "HATCHLING_AGENT_BIN" => Some(agent_bin.clone()),
                "HATCHLING_CELL_ID" => Some(cell_id.to_owned()),
                other => env_value(std::env::var(other)),
            },
            socket,
            agent_uid,
        )?;
        config.scheduled = Some(run);
        Ok(config)
    }

    /// Whether this is a skill cell (see [`CellConfig::skill_code`]).
    #[must_use]
    pub const fn is_skill_cell(&self) -> bool {
        self.skill_code.is_some()
    }

    /// Whether this is a harness cell: a skill cell with a
    /// writable work tree and scratch directory.
    #[must_use]
    pub const fn is_harness_cell(&self) -> bool {
        self.harness.is_some()
    }

    /// Whether this is a browser cell (WO-029).
    #[must_use]
    pub const fn is_browser_cell(&self) -> bool {
        self.browser.is_some()
    }

    /// Whether this is a speech cell (WO-049).
    #[must_use]
    pub const fn is_speech_cell(&self) -> bool {
        self.speech.is_some()
    }

    /// Whether the cell's program may speak to the broker: an agent cell's, or
    /// a browser's controller. A skill's and the speech program may not.
    const fn speaks_to_the_broker(&self) -> bool {
        !self.is_skill_cell() && !self.is_speech_cell()
    }

    /// A speech cell (WO-049), `cell_id`, on the ids `ids`: `program` on its
    /// `part`, held to [`crate::speech_cell::speech_limits`] in the delegated
    /// group under `cgroup`, without which it isn't started.
    ///
    /// # Errors
    ///
    /// As [`CellConfig::skill`].
    pub fn speech(
        cell_id: &str,
        ids: CellIds,
        program: PathBuf,
        part: SpeechPart,
        cgroup: PathBuf,
    ) -> Result<Self, Error> {
        let mut cell = Self::skill_on(cell_id, ids)?;
        cell.agent_bin = program;
        cell.limits = crate::speech_cell::speech_limits(&part);
        cell.speech = Some(part);
        cell.cgroup = Some(cgroup);
        Ok(cell)
    }

    /// A browser cell (WO-029), `cell_id`, on the ids `ids`: `controller`
    /// is its program, `dirs` its browser, fonts and relay, held
    /// to `limits` in the delegated group under `cgroup`. A browser cell
    /// is bounded as a whole or not started, so the group is required, and
    /// so are a memory and a process limit (the isolation refuses it
    /// without them).
    ///
    /// # Errors
    ///
    /// As [`CellConfig::skill`].
    pub fn browser(
        cell_id: &str,
        ids: CellIds,
        controller: PathBuf,
        dirs: BrowserDirs,
        limits: CellLimits,
        cgroup: PathBuf,
    ) -> Result<Self, Error> {
        let mut cell = Self::skill_on(cell_id, ids)?;
        cell.agent_bin = controller;
        cell.browser = Some(dirs);
        cell.connected = true;
        cell.limits = limits;
        cell.cgroup = Some(cgroup);
        Ok(cell)
    }

    /// Reads and validates cell configuration from the environment.
    ///
    /// `HATCHLING_AGENT_BIN` and `HATCHLING_CELL_ID` are required.
    /// `HATCHLING_CELL_UID_BASE` defaults to the nobody uid (65534) for
    /// a root broker and to the broker's own uid otherwise — the only
    /// map an unprivileged broker can install. `HATCHLING_CELL_UID_COUNT`
    /// defaults to 1. The `HATCHLING_CELL_MAX_*` limits are
    /// [`CellLimits`]'s.
    ///
    /// `agent_uid` is the broker's configured `HATCHLING_AGENT_UID`
    /// (what its peer gate expects `SO_PEERCRED` to report). It must
    /// equal the id-map base: a cell whose agent the broker would
    /// reject is never spawned.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if required values are missing, paths are not
    /// absolute, the id map fails policy validation, or `agent_uid`
    /// differs from the map base.
    pub fn from_env(socket: &SocketPath, agent_uid: u32) -> Result<Self, Error> {
        Self::parse(|key| env_value(std::env::var(key)), socket, agent_uid)
    }

    /// Builds a cell config for tests without touching process
    /// environment: the agent binary, cell id, and socket directory
    /// are given directly, and the uid base is `agent_uid`, as a
    /// deployment sets `HATCHLING_CELL_UID_BASE` to its
    /// `HATCHLING_AGENT_UID` (the README's root setup; unprivileged, the
    /// only base there is). It must be a map the backend accepts.
    ///
    /// This is `pub` so integration tests can construct the exact
    /// config `spawn_cell` needs. Production code uses `from_env`.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the constructed config fails validation
    /// (e.g. `agent_uid` differs from the default uid base).
    pub fn parse_test(
        agent_bin: &Path,
        cell_id: &str,
        socket_dir: &Path,
        agent_uid: u32,
    ) -> Result<Self, Error> {
        let get = |key: &str| match key {
            "HATCHLING_AGENT_BIN" => Some(agent_bin.to_string_lossy().into_owned()),
            "HATCHLING_CELL_ID" => Some(cell_id.to_owned()),
            "HATCHLING_CELL_UID_BASE" => Some(agent_uid.to_string()),
            _ => None,
        };
        let socket_path = socket_dir.join("broker.sock");
        let socket: SocketPath = socket_path
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::InvalidConfig {
                key: "test socket path",
                reason: String::from("not valid UTF-8 or does not parse"),
            })?;
        Self::parse(get, &socket, agent_uid)
    }

    /// Variant of [`CellConfig::parse_test`] that returns the parse
    /// error instead of panicking: used to assert fail-closed config
    /// mismatches without forking.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if the config parses successfully (the test
    /// expects failure), or the parse error itself on mismatch.
    pub fn parse_test_err(
        agent_bin: &Path,
        cell_id: &str,
        socket_dir: &Path,
        uid_base: u32,
        agent_uid: u32,
    ) -> Result<Error, Error> {
        let get = |key: &str| match key {
            "HATCHLING_AGENT_BIN" => Some(agent_bin.to_string_lossy().into_owned()),
            "HATCHLING_CELL_ID" => Some(cell_id.to_owned()),
            "HATCHLING_CELL_UID_BASE" => Some(uid_base.to_string()),
            _ => None,
        };
        let socket_path = socket_dir.join("broker.sock");
        let socket: SocketPath = socket_path
            .to_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::InvalidConfig {
                key: "test socket path",
                reason: String::from("not valid UTF-8 or does not parse"),
            })?;
        match Self::parse(get, &socket, agent_uid) {
            Ok(_) => Err(Error::InvalidConfig {
                key: "test",
                reason: String::from("expected parse to fail"),
            }),
            Err(e) => Ok(e),
        }
    }

    /// Parses configuration using a key lookup function.
    ///
    /// Split out so tests can inject values without touching process
    /// environment.
    fn parse(
        get: impl Fn(&str) -> Option<String>,
        socket: &SocketPath,
        agent_uid: u32,
    ) -> Result<Self, Error> {
        let agent_bin = get(env::HATCHLING_AGENT_BIN.name)
            .ok_or(Error::MissingConfig("HATCHLING_AGENT_BIN"))?;
        let agent_bin = PathBuf::from(agent_bin);
        if !agent_bin.is_absolute() {
            return Err(Error::InvalidConfig {
                key: "HATCHLING_AGENT_BIN",
                reason: format!(
                    "agent binary path must be absolute: {}",
                    agent_bin.display()
                ),
            });
        }
        if !agent_bin.is_file() {
            return Err(Error::InvalidConfig {
                key: "HATCHLING_AGENT_BIN",
                reason: format!("agent binary not found: {}", agent_bin.display()),
            });
        }
        let cell_id =
            get(env::HATCHLING_CELL_ID.name).ok_or(Error::MissingConfig("HATCHLING_CELL_ID"))?;
        if cell_id.trim().is_empty() {
            return Err(Error::InvalidConfig {
                key: "HATCHLING_CELL_ID",
                reason: String::from("cell id must not be blank"),
            });
        }
        let backend = hatchling_isolation::platform();
        let (ids, identity) = agent_ids(&backend, &get)?;
        let (uid_base, uid_count) = (identity.principal, identity.count);
        // The peer gate compares SO_PEERCRED against HATCHLING_AGENT_UID
        // with exact equality: if the map base drifted from it, the
        // spawned agent could never authenticate. Fail closed here,
        // before any host state changes.
        if agent_uid != uid_base {
            return Err(Error::InvalidConfig {
                key: "HATCHLING_CELL_UID_BASE",
                reason: format!(
                    "id-map base {uid_base} does not match the broker's HATCHLING_AGENT_UID \
                     {agent_uid}: SO_PEERCRED would report {uid_base} and the peer gate would \
                     reject the agent"
                ),
            });
        }
        let socket_path = socket.as_path().to_path_buf();
        let socket_dir = socket
            .as_path()
            .parent()
            .ok_or_else(|| Error::InvalidConfig {
                key: "HATCHLING_BROKER_SOCKET",
                reason: String::from("broker socket path has no parent directory"),
            })?
            .to_path_buf();
        let socket_name = socket
            .as_path()
            .file_name()
            .ok_or_else(|| Error::InvalidConfig {
                key: "HATCHLING_BROKER_SOCKET",
                reason: String::from("broker socket path has no file name"),
            })?;
        let broker_uid_in_cell = backend.broker_in_cell(&identity)?;
        Ok(Self {
            uid_base,
            uid_count,
            gid_base: Some(identity.group),
            ids,
            agent_bin,
            cell_id,
            socket_dir,
            socket_path,
            in_cell_socket: format!("{ENDPOINT_DIR}/{}", socket_name.to_string_lossy()),
            broker_uid_in_cell,
            // Agent cells never carry skill code; skill cells set this
            // via `SkillCellConfig::new`.
            skill_code: None,
            scheduled: None,
            harness: None,
            browser: None,
            speech: None,
            limits: CellLimits::parse(&get)?,
            cgroup: cgroup_parent(&get)?,
            connected: false,
            sign_ins_for: None,
            resolved: false,
        })
    }
}

/// Spawns the cell `config` describes and runs its program inside.
///
/// The broker's decisions become a [`CellSpec`] ([`cell_spec`]); the
/// platform's isolation backend builds exactly that cell and runs the
/// program as PID 2 under Hatchling's init, confined (on Linux) by its namespaces, a
/// read-only bind-mounted root, the seccomp allowlist, and
/// `NoNewPrivs`. The returned handle must be [`CellHandle::wait`]ed
/// (directly, or by a reaper thread) to avoid a zombie and to clean up
/// the staging directory.
///
/// # Errors
///
/// Returns [`Error`] if the endpoint handover, the identity, the view,
/// or any spawn step fails. Failures before the program runs are
/// fail-closed: nothing runs in a half-built cell.
pub fn spawn_cell(config: &CellConfig, log_level: LogLevel) -> Result<CellHandle, Error> {
    let cell = hatchling_isolation::platform().isolate(&cell_spec(config, log_level))?;
    Ok(CellHandle { cell })
}

/// A spawned cell under the backend's supervision: bounded waits, and
/// kill-on-drop. Dropping the handle without [`CellHandle::wait`]ing
/// ends the cell — no orphans — and removes its staging directory.
#[derive(Debug)]
pub struct CellHandle {
    cell: <hatchling_isolation::Platform as IsolationBackend>::Cell,
}

impl CellHandle {
    /// The cell's pid, for diagnostics and logging only. Never a signal
    /// target: the backend signals through its own supervision.
    #[must_use]
    pub fn child_pid(&self) -> i32 {
        self.cell.pid()
    }

    /// The cell's relay listener, once: `None` for a cell
    /// without a network, or once taken.
    pub fn relay(&mut self) -> Option<std::net::TcpListener> {
        self.cell.relay()
    }

    /// The broker's end of a connected cell's connection, once: `None`
    /// for a cell that isn't connected, or once taken.
    pub fn connection(&mut self) -> Option<std::os::unix::net::UnixStream> {
        self.cell.connection()
    }

    /// The owner's end of the cell's vault channel, once: `None` for a
    /// cell without one, or once taken.
    pub fn vault_channel(&mut self) -> Option<std::os::unix::net::UnixStream> {
        self.cell.vault_channel()
    }

    /// Waits for the cell to end, returning the platform's raw status
    /// (on Linux the reaper's `waitpid` status: the agent's exit code,
    /// or `124` if the agent exceeded the maximum runtime). The exit
    /// code itself is [`CellHandle::wait_exit`]'s.
    ///
    /// # Errors
    ///
    /// As [`CellHandle::wait_exit`].
    pub fn wait(self) -> Result<i32, Error> {
        self.wait_exit().map(|exit| exit.status)
    }

    /// Waits for the cell to end, within the backend's bound on a
    /// cell's runtime, and reports how it ended.
    ///
    /// # Errors
    ///
    /// Returns [`Error::CellSpawn`] if the cell reported a setup
    /// failure, or [`Error::CellWait`] if waiting fails or the maximum
    /// runtime is exceeded.
    pub fn wait_exit(self) -> Result<Exit, Error> {
        Ok(self.cell.wait()?)
    }
}

/// A helper process under supervision: the spawner's, over its
/// connection ([`crate::spawner`]), or, in-process with no spawner
/// running, the platform backend's, here.
#[derive(Debug)]
pub(crate) enum Process {
    /// One the broker started and supervises itself.
    Local(<hatchling_isolation::Platform as IsolationBackend>::Process),
    /// One the spawner started and supervises for it.
    Spawned(crate::spawner::SpawnedProcess),
}

impl Process {
    /// The cgroup the spawner made for its cell. None for one the broker
    /// started itself, which holds that group.
    pub(crate) fn group(&self) -> Option<&Path> {
        match self {
            Self::Local(_) => None,
            Self::Spawned(process) => process.group(),
        }
    }
}

impl hatchling_isolation::Supervised for Process {
    fn try_wait(&self) -> Result<Option<Exit>, hatchling_isolation::Error> {
        match self {
            Self::Local(process) => process.try_wait(),
            Self::Spawned(process) => process.try_wait(),
        }
    }

    fn has_ended(&self) -> Result<bool, hatchling_isolation::Error> {
        match self {
            Self::Local(process) => process.has_ended(),
            Self::Spawned(process) => process.has_ended(),
        }
    }

    fn wait_deadline(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Exit, hatchling_isolation::Error> {
        match self {
            Self::Local(process) => process.wait_deadline(timeout),
            Self::Spawned(process) => process.wait_deadline(timeout),
        }
    }

    fn terminate(&self) -> Result<(), hatchling_isolation::Error> {
        match self {
            Self::Local(process) => process.terminate(),
            Self::Spawned(process) => process.terminate(),
        }
    }
}

/// Where the cell program starts, when not at `/`: a harness cell
/// works in its work tree, `/work`.
fn cell_workdir(config: &CellConfig) -> Option<&'static str> {
    config.is_harness_cell().then_some(IN_CELL_WORK)
}

/// The filter class the cell program runs under: a real CLI's is the CLI
/// class, another harness cell's adds the file calls it needs to
/// edit its work tree, and every other cell gets the agent's.
const fn cell_filter(config: &CellConfig) -> Filter {
    if config.is_speech_cell() {
        return Filter::Speech;
    }
    if config.browser.is_some() {
        return Filter::Browser;
    }
    match &config.harness {
        Some(HarnessDirs {
            network: Some(_), ..
        }) => Filter::Cli,
        Some(_) => Filter::WorkTree,
        None => Filter::Program,
    }
}

/// A harness cell's network, if it has one.
fn harness_network(config: &CellConfig) -> Option<&HarnessNetwork> {
    config
        .harness
        .as_ref()
        .and_then(|harness| harness.network.as_ref())
}

/// A browser cell's controller's environment: its cell id and log level,
/// the scratch directory as its home and temp, and where its browser, its
/// relay and its fonts are in the cell. Nothing about the broker but the
/// connection the spawn names ([`hatchling_isolation::CONNECTION_FD_VAR`]).
fn browser_env(
    config: &CellConfig,
    browser: &BrowserDirs,
    log_level: LogLevel,
) -> Vec<(String, String)> {
    let mut env = vec![
        (String::from("HATCHLING_CELL_ID"), config.cell_id.clone()),
        (
            String::from("HATCHLING_LOG_LEVEL"),
            String::from(log_level_name(log_level)),
        ),
        (String::from("HOME"), String::from(IN_CELL_SCRATCH)),
        (String::from("TMPDIR"), String::from(IN_CELL_SCRATCH)),
        (
            String::from("HATCHLING_BROWSER"),
            format!("{IN_CELL_BROWSER}/{}", browser.browser_name),
        ),
        (
            String::from("HATCHLING_BROWSER_PROXY_PORT"),
            browser.relay.to_string(),
        ),
    ];
    if browser.fonts.is_some() {
        env.push((
            String::from("HATCHLING_BROWSER_FONTS"),
            String::from(IN_CELL_FONTS),
        ));
    }
    if !browser.ca_keys.is_empty() {
        env.push((
            String::from("HATCHLING_BROWSER_CA_KEYS"),
            browser.ca_keys.join(","),
        ));
    }
    env
}

/// Where a speech cell sees its models.
const IN_CELL_MODELS: &str = "/models";

/// Where a browser cell sees its browser's directory.
const IN_CELL_BROWSER: &str = "/browser";

/// Where a browser cell sees its fonts.
const IN_CELL_FONTS: &str = "/fonts";

/// The tool name a browser cell's browser binary is bound under, so the
/// libraries it links are bound too.
const BROWSER_LIBS: &str = "browser-libs";

/// The cell program's environment and argv, exactly as it runs with
/// them.
///
/// - **An agent cell** gets its cell id, the in-cell broker socket, the
///   broker's in-cell uid, and the log level. A connected one gets no
///   socket: the spawn tells it where its connection is
///   ([`hatchling_isolation::CONNECTION_FD_VAR`]).
/// - **A skill cell** learns nothing about the broker: it has no socket
///   to reach, and gets no address or uid to try.
/// - **A speech cell** learns nothing at all: it's told what to do, where its
///   models are, and how many processors it has. It can't see the last for
///   itself, and works slower on more threads than that.
/// - **A run cell** is an agent cell that adds exactly its run's
///   variables ([`ScheduledRun::env`]) and runs the agent's `run`
///   subcommand on its task.
/// - **A harness cell** is a skill cell whose `HOME` and `TMPDIR` are its
///   scratch directory, and whose program runs with the harness's
///   arguments. Nothing else: no vault, no broker, no host
///   variable.
fn program_env(config: &CellConfig, log_level: LogLevel) -> (Vec<String>, Vec<(String, String)>) {
    if let Some(browser) = &config.browser {
        return (
            vec![String::from(PROGRAM)],
            browser_env(config, browser, log_level),
        );
    }
    if let Some(part) = &config.speech {
        let threads = config.limits.cpu_millis.map_or(1, |millis| millis / 1000);
        let mut argv = vec![String::from(PROGRAM)];
        match &part.voice {
            None => argv.extend(["listen", IN_CELL_MODELS].map(String::from)),
            Some(voice) => argv.extend(["speak", IN_CELL_MODELS, voice].map(String::from)),
        }
        argv.push(threads.to_string());
        return (argv, Vec::new());
    }
    let mut env = vec![(String::from("HATCHLING_CELL_ID"), config.cell_id.clone())];
    if !config.is_skill_cell() {
        if !config.connected {
            env.push((
                String::from("HATCHLING_BROKER_SOCKET"),
                config.in_cell_socket.clone(),
            ));
        }
        env.push((
            String::from("HATCHLING_BROKER_UID"),
            config.broker_uid_in_cell.to_string(),
        ));
    }
    env.push((
        String::from("HATCHLING_LOG_LEVEL"),
        String::from(log_level_name(log_level)),
    ));
    if config.is_harness_cell() {
        for key in ["HOME", "TMPDIR"] {
            env.push((String::from(key), String::from(IN_CELL_SCRATCH)));
        }
    }
    if let Some(network) = harness_network(config) {
        env.extend(network.env.iter().cloned());
    }
    let harness_args = config.harness.as_ref().map(|harness| harness.args.clone());
    let argv = config.scheduled.as_ref().map_or_else(
        || {
            let mut argv = vec![String::from(PROGRAM)];
            argv.extend(harness_args.unwrap_or_default());
            argv
        },
        |run| {
            env.extend(
                run.env()
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value)),
            );
            run.argv().iter().map(|arg| (*arg).to_owned()).collect()
        },
    );
    (argv, env)
}

/// Canonical log-level name for the cell environment.
const fn log_level_name(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Error => "error",
        LogLevel::Warn => "warn",
        LogLevel::Info => "info",
        LogLevel::Debug => "debug",
        LogLevel::Trace => "trace",
    }
}

/// The broker's decisions for one cell, as the isolation backend takes
/// them.
///
/// - **Identity:** the configured uid base and count.
/// - **Endpoint:** agent cells that aren't connected only. A skill or speech
///   cell runs under the same uid mapping as the agent, so a reachable socket
///   would pass the broker's peer gate and let its program speak as the
///   agent.
/// - **Connection:** connected agent cells only: their one way to the
///   broker, which no other process holds an end of.
/// - **Exposures:** [`cell_exposures`].
/// - **Program:** the configured binary, with [`program_env`]'s argv and
///   environment, starting in [`cell_workdir`], under [`cell_filter`].
fn cell_spec(config: &CellConfig, log_level: LogLevel) -> CellSpec {
    let (argv, env) = program_env(config, log_level);
    CellSpec {
        identity: config.identity(),
        program: config.agent_bin.clone(),
        argv,
        env,
        workdir: cell_workdir(config).map(String::from),
        endpoint: (config.speaks_to_the_broker() && !config.connected).then(|| Endpoint {
            socket: config.socket_path.clone(),
            dir: config.socket_dir.clone(),
        }),
        connection: config.speaks_to_the_broker() && config.connected,
        vault_channel: config.has_vault_channel(),
        exposures: cell_exposures(config),
        tools: config.browser.as_ref().map_or_else(
            || {
                harness_network(config).map_or_else(Vec::new, |network| {
                    network
                        .tools
                        .iter()
                        .map(|(source, name)| Tool {
                            source: source.clone(),
                            name: name.clone(),
                        })
                        .collect()
                })
            },
            |browser| {
                let modules = browser.nss.iter().map(|module| Tool {
                    source: module.clone(),
                    name: module.to_string_lossy().trim_start_matches('/').to_owned(),
                });
                std::iter::once(Tool {
                    source: browser.browser(),
                    name: String::from(BROWSER_LIBS),
                })
                .chain(modules)
                .collect()
            },
        ),
        relay: config
            .browser
            .as_ref()
            .map(|browser| browser.relay)
            .or_else(|| harness_network(config).map(|network| network.relay)),
        filter: cell_filter(config),
        limits: config.limits.into(),
        cgroup: config.cgroup.clone(),
        scratch: config
            .browser
            .as_ref()
            .map(|_| crate::browser_session::BROWSER_SCRATCH),
        resolved: config.resolved,
    }
}

/// The host directories a cell sees besides its program and endpoint:
/// a skill cell's code read-only at `/skill`, and a harness cell's work
/// tree and scratch directory, the only writable directories any cell
/// gets. Each is the broker's own path, never one a skill
/// supplied.
fn cell_exposures(config: &CellConfig) -> Vec<Exposure> {
    let mut exposures = Vec::new();
    if let Some(skill_code) = &config.skill_code {
        exposures.push(Exposure {
            source: skill_code.clone(),
            name: String::from("skill"),
            writable: false,
            file: false,
            label: "skill code dir",
        });
    }
    if let Some(part) = &config.speech {
        for file in crate::speech_files::worked_with(part.voice.as_deref()) {
            exposures.push(Exposure {
                source: part.models.join(file),
                name: format!("models/{file}"),
                writable: false,
                file: true,
                label: "speech model",
            });
        }
    }
    if let Some(harness) = &config.harness {
        for (dir, name) in [(&harness.work, "work"), (&harness.scratch, "scratch")] {
            exposures.push(Exposure {
                source: dir.clone(),
                name: String::from(name),
                writable: true,
                file: false,
                label: "harness directory",
            });
        }
    }
    if let Some(browser) = &config.browser {
        exposures.push(Exposure {
            source: browser.browser_dir.clone(),
            name: String::from("browser"),
            writable: false,
            file: false,
            label: "browser dir",
        });
        if let Some(fonts) = &browser.fonts {
            exposures.push(Exposure {
                source: fonts.clone(),
                name: String::from("fonts"),
                writable: false,
                file: false,
                label: "fonts dir",
            });
        }
    }
    exposures
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A browser cell under `base`: its browser (a copy of `/bin/true`)
    /// and fonts directories made there.
    fn browser_cell_at(base: &Path) -> CellConfig {
        let (browser_dir, fonts) = (base.join("browser"), base.join("fonts"));
        for dir in [&browser_dir, &fonts] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::copy("/bin/true", browser_dir.join("chrome")).unwrap();
        let dirs = BrowserDirs {
            browser_dir,
            browser_name: String::from("chrome"),
            fonts: Some(fonts),
            nss: Vec::new(),
            ca_keys: vec![String::from("j5vFg5J9HEaJMQfN82FoLOYU6/odDW9zY6eNDAkYxGE=")],
            relay: crate::browser_proxy::RELAY_PORT,
            handoff: base.join("relay.sock"),
        };
        let cell = CellConfig::browser(
            "browser-view",
            CellIds::Own,
            PathBuf::from("/bin/true"),
            dirs,
            crate::browser_session::browser_limits(),
            base.join("group"),
        )
        .unwrap();
        assert!(cell.is_browser_cell() && !cell.is_skill_cell() && !cell.is_harness_cell());
        cell
    }

    /// The cell that listens, or that speaks in `voice`.
    fn speech_view(voice: Option<&str>) -> CellConfig {
        let part = SpeechPart {
            models: PathBuf::from("/opt/models"),
            voice: voice.map(String::from),
        };
        CellConfig::speech(
            "speech-view",
            CellIds::Own,
            PathBuf::from("/opt/speech"),
            part,
            PathBuf::from("/group"),
        )
        .unwrap()
    }

    /// WO-049: the one that speaks differs from the one that listens in what
    /// it's told, what it's held to and which models it sees, and in nothing
    /// else.
    #[test]
    fn a_speech_cell_that_speaks_is_told_its_voice() {
        let cell = speech_view(Some("harper"));
        let mut spec = cell_spec(&cell, LogLevel::Error);
        let limits = crate::speech_cell::speech_limits(cell.speech.as_ref().unwrap());
        let processors = limits.cpu_millis.unwrap() / 1000;
        assert_eq!(
            spec.argv,
            [
                PROGRAM,
                "speak",
                "/models",
                "harper",
                &processors.to_string()
            ]
        );
        assert_eq!(spec.limits, limits.into());
        let listens = cell_spec(&speech_view(None), LogLevel::Error);
        let seen: Vec<_> = spec.exposures.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(
            seen,
            [
                "models/speaker.gguf",
                "models/speaker-config.json",
                "models/speaker-words.json",
                "models/voice-harper.safetensors"
            ]
        );
        spec.argv.clone_from(&listens.argv);
        spec.limits = listens.limits;
        spec.exposures.clone_from(&listens.exposures);
        assert_eq!(format!("{spec:?}"), format!("{listens:?}"));
    }

    /// WO-049: its program, told to listen, with its models and nothing else.
    #[test]
    fn a_speech_cell_has_its_models_and_no_way_to_the_broker() {
        let cell = speech_view(None);
        assert!(cell.is_speech_cell() && !cell.is_skill_cell() && !cell.is_browser_cell());
        let spec = cell_spec(&cell, LogLevel::Error);
        assert_eq!(spec.filter, Filter::Speech);
        assert_eq!(spec.program, Path::new("/opt/speech"));
        let limits = crate::speech_cell::speech_limits(cell.speech.as_ref().unwrap());
        let processors = limits.cpu_millis.unwrap() / 1000;
        assert_eq!(
            spec.argv,
            [PROGRAM, "listen", "/models", &processors.to_string()]
        );
        let mut slower = cell.clone();
        slower.limits.cpu_millis = Some(3000);
        assert_eq!(
            cell_spec(&slower, LogLevel::Error).argv.last().unwrap(),
            "3"
        );
        assert_eq!(spec.env, []);
        assert!(spec.endpoint.is_none() && !spec.connection && !spec.vault_channel);
        assert!(spec.relay.is_none() && spec.scratch.is_none() && spec.workdir.is_none());
        assert!(spec.tools.is_empty());
        assert_eq!(spec.cgroup.as_deref(), Some(Path::new("/group")));
        assert_eq!(spec.limits, limits.into());
        let seen: Vec<_> = spec
            .exposures
            .iter()
            .map(|seen| {
                let only_read = seen.file && !seen.writable;
                (seen.source.as_path(), seen.name.as_str(), only_read)
            })
            .collect();
        let models = [
            (
                Path::new("/opt/models/listener-encoder.onnx"),
                "models/listener-encoder.onnx",
                true,
            ),
            (
                Path::new("/opt/models/listener-decoder.onnx"),
                "models/listener-decoder.onnx",
                true,
            ),
            (
                Path::new("/opt/models/listener-words.txt"),
                "models/listener-words.txt",
                true,
            ),
        ];
        assert_eq!(seen, models);
        // It has none if it's asked for, either.
        let connected = CellConfig {
            connected: true,
            ..cell
        };
        assert!(!cell_spec(&connected, LogLevel::Error).connection);
    }

    #[test]
    fn a_browser_cell_runs_its_controller_connected_and_bounded() {
        let base =
            std::env::temp_dir().join(format!("hatchling-browser-spec-{}", std::process::id()));
        let cell = browser_cell_at(&base);
        let spec = cell_spec(&cell, LogLevel::Error);
        assert_eq!(spec.filter, Filter::Browser);
        assert!(spec.connection, "its own connection");
        assert!(!spec.vault_channel, "no vault channel");
        assert!(spec.endpoint.is_none(), "no socket");
        assert_eq!(spec.relay, Some(crate::browser_proxy::RELAY_PORT));
        assert_eq!(spec.cgroup, Some(base.join("group")));
        assert_eq!(spec.scratch, Some(crate::browser_session::BROWSER_SCRATCH));
        assert_eq!(
            spec.tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            [BROWSER_LIBS],
            "the browser, and no NSS module the dirs don't name"
        );
        let mut with_nss = cell.clone();
        if let Some(browser) = with_nss.browser.as_mut() {
            browser.nss = vec![PathBuf::from("/usr/lib/libsoftokn3.so")];
        }
        let tools = cell_spec(&with_nss, LogLevel::Error).tools;
        assert_eq!(
            tools
                .iter()
                .map(|tool| (tool.source.as_path(), tool.name.as_str()))
                .collect::<Vec<_>>(),
            [
                (base.join("browser").join("chrome").as_path(), BROWSER_LIBS),
                (
                    Path::new("/usr/lib/libsoftokn3.so"),
                    "usr/lib/libsoftokn3.so"
                )
            ],
            "each module bound at its own path"
        );
        assert_eq!(
            spec.limits.memory,
            Some(crate::browser_session::BROWSER_MEMORY)
        );
        assert_eq!(
            spec.limits.processes,
            Some(crate::browser_session::BROWSER_PROCESSES)
        );
        assert_eq!(spec.argv, [String::from(PROGRAM)]);
        assert_eq!(spec.workdir, None);
        let browser = cell.browser.as_ref().unwrap();
        assert_eq!(browser_env(&cell, browser, LogLevel::Error), spec.env);
        let env: Vec<(&str, &str)> = spec
            .env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            env,
            [
                ("HATCHLING_CELL_ID", "browser-view"),
                ("HATCHLING_LOG_LEVEL", "error"),
                ("HOME", "/scratch"),
                ("TMPDIR", "/scratch"),
                ("HATCHLING_BROWSER", "/browser/chrome"),
                ("HATCHLING_BROWSER_PROXY_PORT", "8118"),
                ("HATCHLING_BROWSER_FONTS", "/fonts"),
                (
                    "HATCHLING_BROWSER_CA_KEYS",
                    "j5vFg5J9HEaJMQfN82FoLOYU6/odDW9zY6eNDAkYxGE="
                ),
            ]
        );
        // Only a connected cell started for a profile's sign-ins gets one.
        let mut browser = cell;
        assert!(browser.connected);
        assert!(!browser.has_vault_channel());
        assert!(!cell_spec(&browser, LogLevel::Error).vault_channel);
        browser.sign_ins_for = Some(String::from("profile-1"));
        assert!(browser.has_vault_channel());
        assert!(cell_spec(&browser, LogLevel::Error).vault_channel);
        browser.connected = false;
        assert!(!cell_spec(&browser, LogLevel::Error).vault_channel);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// WO-029: what a browser cell sees, from its spec, as the backend
    /// would build it: its controller, its browser and fonts read-only, the
    /// browser's libraries, the devices a process-running cell writes, and
    /// its private scratch `tmpfs`, and nothing else: no host path it can
    /// write. No broker socket, no vault, nothing of a home; and its
    /// controller learns nothing of the broker but its connection.
    #[test]
    fn a_browser_cell_sees_its_browser_fonts_and_scratch_and_nothing_else() {
        let base =
            std::env::temp_dir().join(format!("hatchling-browser-view-{}", std::process::id()));
        let cell = browser_cell_at(&base);
        let spec = cell_spec(&cell, LogLevel::Error);
        let view = hatchling_isolation::platform().view(&spec).unwrap();
        let system = |entry: &hatchling_isolation::ViewEntry| {
            matches!(
                entry.origin,
                hatchling_isolation::Origin::Runtime | hatchling_isolation::Origin::Device
            )
        };
        let seen: Vec<_> = view
            .entries
            .iter()
            .filter(|entry| !system(entry))
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.source.clone(),
                    entry.origin,
                    entry.writable,
                )
            })
            .collect();
        // Each by the path it was given, not by where that is: this test's
        // own folder may be in a home, and no other folder there is seen
        // (#1298).
        let given = |path: &Path| std::fs::canonicalize(path).unwrap();
        assert_eq!(
            seen,
            [
                (
                    PROGRAM.trim_start_matches('/'),
                    given(Path::new("/bin/true")),
                    hatchling_isolation::Origin::Program,
                    false
                ),
                (
                    "browser",
                    given(&base.join("browser")),
                    hatchling_isolation::Origin::Granted,
                    false
                ),
                (
                    "fonts",
                    given(&base.join("fonts")),
                    hatchling_isolation::Origin::Granted,
                    false
                ),
                (
                    BROWSER_LIBS,
                    given(&base.join("browser").join("chrome")),
                    hatchling_isolation::Origin::Tool,
                    false
                ),
            ]
        );
        for entry in &view.entries {
            let writable_ok =
                !entry.writable || entry.origin == hatchling_isolation::Origin::Device;
            assert!(writable_ok, "only the devices are writable: {entry:?}");
            assert!(
                entry.origin != hatchling_isolation::Origin::Endpoint,
                "no broker socket: {entry:?}"
            );
            // What the system gives it, to start, is never in a home.
            let homes = ["/home", "/root"];
            assert!(
                !system(entry) || !homes.iter().any(|home| entry.source.starts_with(home)),
                "nothing of a home: {entry:?}"
            );
        }
        assert_eq!(view.relay, Some(crate::browser_proxy::RELAY_PORT));
        assert_eq!(view.scratch, Some(crate::browser_session::BROWSER_SCRATCH));
        assert!(view.processes, "it sees its own processes");
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn socket(path: &str) -> SocketPath {
        path.parse().unwrap()
    }

    fn lookup<'a>(vars: &'a HashMap<&'a str, &'a str>) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| vars.get(key).map(|value| (*value).to_owned())
    }

    fn valid_vars() -> HashMap<&'static str, &'static str> {
        HashMap::from([
            ("HATCHLING_AGENT_BIN", "/bin/true"),
            ("HATCHLING_CELL_ID", "cell-01"),
        ])
    }

    /// The principal the platform backend runs a default cell as.
    fn default_base() -> u32 {
        hatchling_isolation::platform()
            .identity(None, 1)
            .unwrap()
            .principal
    }

    /// The broker's own principal.
    fn owner() -> u32 {
        hatchling_isolation::platform().owner()
    }

    #[test]
    fn parses_valid_cell_config_with_defaults() {
        let vars = valid_vars();
        let config = CellConfig::parse(
            lookup(&vars),
            &socket("/tmp/hatchling-test/broker.sock"),
            default_base(),
        )
        .unwrap();
        assert_eq!(config.agent_bin, Path::new("/bin/true"));
        assert_eq!(config.cell_id, "cell-01");
        assert_eq!(config.uid_count, 1);
        assert_eq!(config.limits, CellLimits::default());
        assert_eq!(config.socket_dir, Path::new("/tmp/hatchling-test"));
        assert_eq!(config.in_cell_socket, "/sock/broker.sock");
        // Defaults depend on privilege (the backend's choice): root gets
        // nobody, unprivileged gets its own uid.
        assert_eq!(config.uid_base, default_base());
        // The broker's in-cell uid is the backend's answer for the map:
        // an unprivileged broker maps its own uid to in-cell 0.
        let backend = hatchling_isolation::platform();
        let identity = backend.identity(None, 1).unwrap();
        assert_eq!(
            config.broker_uid_in_cell,
            backend.broker_in_cell(&identity).unwrap()
        );
        if owner() != 0 {
            assert_eq!(config.broker_uid_in_cell, 0);
        }
    }

    #[test]
    fn cell_limits_default_to_bounded_processes_files_and_file_sizes() {
        assert_eq!(
            CellLimits::default(),
            CellLimits {
                processes: Some(4096),
                address_space: None,
                file_size: Some(8 << 30),
                open_files: Some(8192),
                memory: None,
                cpu_millis: None,
            }
        );
    }

    #[test]
    fn from_env_validates_real_process_settings_without_changing_the_parent_env() {
        use std::os::unix::ffi::OsStringExt as _;
        const MARKER: &str = "HATCHLING_TEST_CELL_ENV_CASE";
        if let Ok(case) = std::env::var(MARKER) {
            let parsed = CellConfig::from_env(&socket("/tmp/cell-env/broker.sock"), default_base());
            if case == "valid" {
                let parsed = parsed.unwrap();
                assert_eq!(parsed.agent_bin, PathBuf::from("/bin/true"));
                assert_eq!(parsed.cell_id, "cell-environment");
                assert_eq!(parsed.cgroup, None);
                assert_eq!(parsed.limits.memory, Some(123_456));
                assert_eq!(parsed.limits.cpu_millis, Some(1500));
            } else {
                assert!(matches!(parsed, Err(Error::InvalidConfig { key, .. }) if key == case));
            }
            return;
        }
        for case in [
            "valid",
            "HATCHLING_CELL_CGROUP",
            "HATCHLING_CELL_MAX_MEMORY",
            "HATCHLING_CELL_MAX_CPUS",
        ] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "cell::tests::from_env_validates_real_process_settings_without_changing_the_parent_env", "--nocapture"])
                .env_clear().env(MARKER, case)
                .env("HATCHLING_AGENT_BIN", "/bin/true")
                .env("HATCHLING_CELL_ID", "cell-environment")
                .env("HATCHLING_CELL_MAX_MEMORY", "123456")
                .env("HATCHLING_CELL_MAX_CPUS", "1.5");
            if case != "valid" {
                command.env(case, std::ffi::OsString::from_vec(vec![0xff]));
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{case}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "the exact child case must run"
            );
        }
    }

    #[test]
    fn malformed_process_settings_never_select_missing_value_defaults() {
        use std::os::unix::ffi::OsStringExt as _;
        let invalid = || {
            env_value(Err(std::env::VarError::NotUnicode(
                std::ffi::OsString::from_vec(vec![0xff]),
            )))
        };
        assert_eq!(
            env_value(Ok(String::from("1.5"))),
            Some(String::from("1.5"))
        );
        assert_eq!(env_value(Err(std::env::VarError::NotPresent)), None);
        assert_eq!(
            CellLimits::parse(|_| env_value(Err(std::env::VarError::NotPresent))).unwrap(),
            CellLimits::default()
        );
        assert_eq!(
            cgroup_parent(&|_| env_value(Err(std::env::VarError::NotPresent))).unwrap(),
            None
        );
        let parent_invalid = |key: &str| (key == "HATCHLING_CELL_CGROUP").then(invalid).flatten();
        assert!(matches!(
            cgroup_parent(&parent_invalid),
            Err(Error::InvalidConfig {
                key: "HATCHLING_CELL_CGROUP",
                ..
            })
        ));
        for bad_key in ["HATCHLING_CELL_MAX_MEMORY", "HATCHLING_CELL_MAX_CPUS"] {
            let parsed = CellLimits::parse(|key| if key == bad_key { invalid() } else { None });
            assert!(matches!(parsed, Err(Error::InvalidConfig { key, .. }) if key == bad_key));
        }
        let parsed = CellLimits::parse(|key| match key {
            "HATCHLING_CELL_MAX_MEMORY" => env_value(Ok(String::from("1048576"))),
            "HATCHLING_CELL_MAX_CPUS" => env_value(Ok(String::from("1.5"))),
            _ => env_value(Err(std::env::VarError::NotPresent)),
        })
        .unwrap();
        assert_eq!(parsed.memory, Some(1_048_576));
        assert_eq!(parsed.cpu_millis, Some(1500));
    }

    #[test]
    fn cpu_limits_are_exact_fractional_cores_with_checked_bounds() {
        assert_eq!(cpu_limit(None).unwrap(), None);
        assert_eq!(cpu_limit(Some("unlimited")).unwrap(), None);
        for (raw, expected) in [("1", 1000), ("1.5", 1500), ("0.01", 10), ("2.125", 2125)] {
            assert_eq!(cpu_limit(Some(raw)).unwrap(), Some(expected));
        }
        for raw in [
            "",
            "-1",
            "+1",
            "1.+1",
            "0",
            "0.009",
            "1.0001",
            "NaN",
            "inf",
            " 1",
            "1.x",
            "18446744073709551615",
            ".5",
        ] {
            assert!(cpu_limit(Some(raw)).is_err(), "{raw}");
        }
        let vars = HashMap::from([
            ("HATCHLING_CELL_MAX_CPUS", "1.5"),
            ("HATCHLING_CELL_MAX_MEMORY", "123456"),
        ]);
        let parsed = CellLimits::parse(lookup(&vars)).unwrap();
        assert_eq!(parsed.memory, Some(123_456));
        assert_eq!(parsed.cpu_millis, Some(1500));
        let limits = Limits::from(parsed);
        assert_eq!(limits.memory, parsed.memory);
        assert_eq!(limits.cpu_millis, parsed.cpu_millis);
        let vars = HashMap::from([("HATCHLING_CELL_CGROUP", "/a-delegation")]);
        assert_eq!(
            CellLimits::parse(lookup(&vars)).unwrap().memory,
            Some(hatchling_sys::cgroup::default_memory().unwrap())
        );
    }

    /// A speech cell's group has no swap, so what was said never goes to the
    /// disk; another's is as the machine has it.
    #[test]
    fn a_speech_cell_has_no_swap() {
        let Some(base) = std::env::var_os("HATCHLING_TEST_CGROUP") else {
            assert!(!std::env::var("HATCHLING_REQUIRE_CGROUP").is_ok_and(|v| v == "1"));
            return;
        };
        let base = Path::new(&base);
        let limits = hatchling_sys::cgroup::CgroupLimits::default();
        let mut root = hatchling_sys::cgroup::CellCgroup::create(base, limits).unwrap();
        let mut other = CellConfig::skill("cgroup-other").unwrap();
        for (cell, none) in [
            (&mut speech_view(None), true),
            (&mut speech_view(Some("harper")), true),
            (&mut other, false),
        ] {
            cell.cgroup = Some(root.path().to_path_buf());
            let (_, group) = cell.supervised_cgroup().unwrap();
            let mut group = group.unwrap();
            let held = std::fs::read_to_string(group.path().join("memory.swap.max")).unwrap();
            assert_eq!(held.trim() == "0", none, "{held}");
            group.finish().unwrap();
        }
        root.finish().unwrap();
    }

    #[test]
    #[allow(
        clippy::mem_forget,
        reason = "simulates SIGKILL of a helper, which cannot run its cgroup destructor"
    )]
    fn helper_cgroups_are_owned_by_the_broker_and_reach_the_cell_spec() {
        use hatchling_sys::cgroup::Together;
        let mut cell = CellConfig::skill("cgroup-helper").unwrap();
        let (fallback, group) = cell.supervised_cgroup().unwrap();
        assert!(group.is_none());
        assert!(fallback.cgroup.is_none());
        let Some(base) = std::env::var_os("HATCHLING_TEST_CGROUP") else {
            assert!(!std::env::var("HATCHLING_REQUIRE_CGROUP").is_ok_and(|v| v == "1"));
            return;
        };
        let mut root = hatchling_sys::cgroup::CellCgroup::create(
            Path::new(&base),
            hatchling_sys::cgroup::CgroupLimits::default(),
        )
        .unwrap();
        cell.cgroup = Some(root.path().to_path_buf());
        // Left to a spawner, the cell names the delegated group, and no
        // group is held here.
        let (left, none) = cell.grouped(true).unwrap();
        assert!(none.is_none());
        assert_eq!(left.cgroup, cell.cgroup);
        let (scoped, mut group) = cell.supervised_cgroup().unwrap();
        let group = group.as_mut().unwrap();
        let path = group.path().to_path_buf();
        let all = hatchling_sys::cgroup::together(root.path());
        assert_eq!(path.parent(), Some(all.as_path()));
        // Half the machine's memory, as the kernel keeps it: whole pages.
        let half = hatchling_sys::cgroup::default_memory().unwrap();
        let held = hatchling_sys::cgroup::held_together(root.path());
        assert!(
            matches!(held, Together::Held(bytes) if bytes <= half && half - bytes < 1 << 16),
            "{held:?} of {half}"
        );
        for (set, held) in [
            ("1048576", Together::Held(1_048_576)),
            ("unlimited", Together::Unlimited),
        ] {
            let get =
                |key: &str| (key == "HATCHLING_ALL_CELLS_MAX_MEMORY").then(|| String::from(set));
            assert_eq!(group_for_all(root.path(), &get).unwrap(), all);
            assert_eq!(hatchling_sys::cgroup::held_together(root.path()), held);
        }
        assert_ne!(scoped.cgroup, cell.cgroup);
        assert_eq!(scoped.cgroup.as_deref(), Some(group.path()));
        assert_eq!(cell_spec(&scoped, LogLevel::Error).cgroup, scoped.cgroup);
        let nested = hatchling_sys::cgroup::CellCgroup::create(
            group.path(),
            hatchling_sys::cgroup::CgroupLimits::default(),
        )
        .unwrap();
        let nested_path = nested.path().to_path_buf();
        std::mem::forget(nested);
        group.finish().unwrap();
        assert!(!nested_path.exists());
        assert!(!path.exists());
        root.finish().unwrap();
    }

    #[test]
    fn configured_cgroups_fail_closed_and_unset_uses_the_fallback() {
        assert_eq!(cgroup_parent(&|_| None).unwrap(), None);
        for raw in ["", "relative", "/tmp", "/no-such-hatchling-cgroup"] {
            let vars = HashMap::from([("HATCHLING_CELL_CGROUP", raw)]);
            assert!(matches!(
                cgroup_parent(&lookup(&vars)),
                Err(Error::InvalidConfig {
                    key: "HATCHLING_CELL_CGROUP",
                    ..
                })
            ));
        }
        // A limit for them all that isn't one stops the start too.
        for raw in ["", "0", "8G"] {
            let vars = HashMap::from([
                ("HATCHLING_CELL_CGROUP", "/tmp"),
                ("HATCHLING_ALL_CELLS_MAX_MEMORY", raw),
            ]);
            assert!(matches!(
                cgroup_parent(&lookup(&vars)),
                Err(Error::InvalidConfig {
                    key: "HATCHLING_ALL_CELLS_MAX_MEMORY",
                    ..
                })
            ));
        }
    }

    #[test]
    fn a_cell_limit_is_a_positive_number_or_unlimited() {
        let vars = HashMap::from([
            ("HATCHLING_AGENT_BIN", "/bin/true"),
            ("HATCHLING_CELL_ID", "cell-01"),
            ("HATCHLING_CELL_MAX_PROCESSES", "64"),
            ("HATCHLING_CELL_MAX_ADDRESS_SPACE", "4294967296"),
            ("HATCHLING_CELL_MAX_FILE_SIZE", "unlimited"),
        ]);
        let expected = CellLimits {
            processes: Some(64),
            address_space: Some(1 << 32),
            file_size: None,
            open_files: Some(8192),
            memory: None,
            cpu_millis: None,
        };
        assert_eq!(CellLimits::parse(lookup(&vars)).unwrap(), expected);
        let config =
            CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), default_base())
                .unwrap();
        assert_eq!(config.limits, expected);
        for bad in [
            "0",
            "-1",
            "lots",
            " 64",
            "18446744073709551616",
            "Unlimited",
            "",
        ] {
            let vars = HashMap::from([("HATCHLING_CELL_MAX_OPEN_FILES", bad)]);
            assert!(
                matches!(
                    CellLimits::parse(lookup(&vars)),
                    Err(Error::InvalidConfig {
                        key: "HATCHLING_CELL_MAX_OPEN_FILES",
                        ..
                    })
                ),
                "{bad:?}"
            );
        }
        let vars = HashMap::from([("HATCHLING_CELL_MAX_OPEN_FILES", "1")]);
        let key = "HATCHLING_CELL_MAX_OPEN_FILES";
        assert_eq!(limit(&lookup(&vars), key, Some(7)).unwrap(), Some(1));
        assert_eq!(limit(&lookup(&vars), "unset", Some(7)).unwrap(), Some(7));
        assert_eq!(limit(&lookup(&vars), "unset", None).unwrap(), None);
    }

    #[test]
    fn missing_agent_bin_is_an_error() {
        let mut vars = valid_vars();
        vars.remove("HATCHLING_AGENT_BIN");
        let err = CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), default_base())
            .unwrap_err();
        assert!(matches!(err, Error::MissingConfig("HATCHLING_AGENT_BIN")));
    }

    #[test]
    fn missing_cell_id_is_an_error() {
        let mut vars = valid_vars();
        vars.remove("HATCHLING_CELL_ID");
        let err = CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), default_base())
            .unwrap_err();
        assert!(matches!(err, Error::MissingConfig("HATCHLING_CELL_ID")));
    }

    #[test]
    fn relative_agent_bin_is_an_error() {
        let mut vars = valid_vars();
        vars.insert("HATCHLING_AGENT_BIN", "relative/agent");
        let err = CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), default_base())
            .unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { key, .. } if key == "HATCHLING_AGENT_BIN"));
    }

    #[test]
    fn missing_agent_binary_is_an_error() {
        let mut vars = valid_vars();
        vars.insert("HATCHLING_AGENT_BIN", "/nonexistent/agent-binary");
        let err = CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), default_base())
            .unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { key, .. } if key == "HATCHLING_AGENT_BIN"));
    }

    /// An agent's identity is read from its own settings, each refused
    /// when it doesn't parse; with none, it is the backend's default.
    #[test]
    fn an_agents_identity_is_read_from_its_settings() {
        let backend = hatchling_isolation::platform();
        let none = |_: &str| None;
        let (ids, identity) = agent_ids(&backend, &none).unwrap();
        assert_eq!(ids, CellIds::Own);
        assert_eq!(identity, backend.identity(None, 1).unwrap());
        assert_eq!(
            agent_identity(&none).unwrap(),
            (identity, backend.broker_in_cell(&identity).unwrap())
        );
        for (key, value) in [
            ("HATCHLING_CELL_UID_BASE", "x"),
            ("HATCHLING_CELL_UID_COUNT", "-1"),
            ("HATCHLING_CELL_IDS", "both"),
        ] {
            let get = |asked: &str| (asked == key).then(|| value.to_owned());
            assert!(agent_identity(&get).is_err(), "{key}={value}");
        }
        let base = identity.principal.to_string();
        let get = |asked: &str| (asked == "HATCHLING_CELL_UID_BASE").then(|| base.clone());
        assert_eq!(agent_ids(&backend, &get).unwrap().1, identity);
        // With no base, the agent's uid is the base: given as that uid, the
        // same identity; given as an account no one has, refused, never the
        // backend's default in its place.
        let get = |asked: &str| (asked == "HATCHLING_AGENT_UID").then(|| base.clone());
        assert_eq!(agent_ids(&backend, &get).unwrap().1, identity);
        let get = |asked: &str| {
            (asked == "HATCHLING_AGENT_UID").then(|| String::from("hatchling-no-such-account"))
        };
        assert!(agent_ids(&backend, &get).is_err());
    }

    #[test]
    fn invalid_uid_base_is_an_error() {
        for raw in ["not-a-uid", "-1", ""] {
            let mut vars = valid_vars();
            vars.insert("HATCHLING_CELL_UID_BASE", raw);
            let err =
                CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), default_base())
                    .unwrap_err();
            assert!(
                matches!(err, Error::InvalidConfig { key, .. } if key == "HATCHLING_CELL_UID_BASE"),
                "raw value {raw:?} should be rejected"
            );
        }
    }

    #[test]
    fn root_mapping_cell_root_to_host_root_is_an_error() {
        // Only meaningful when running as root; unprivileged the map
        // validation rejects base 0 for a different reason.
        if owner() != 0 {
            return;
        }
        let mut vars = valid_vars();
        vars.insert("HATCHLING_CELL_UID_BASE", "0");
        // Pass agent_uid 0 explicitly: the uid-base/agent-uid
        // consistency check must not mask the map-policy rejection.
        let err = CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), 0).unwrap_err();
        assert!(matches!(err, Error::CellMap { .. }));
    }

    #[test]
    fn agent_uid_mismatch_with_uid_base_is_an_error() {
        // SO_PEERCRED reports the map base; the broker's peer gate
        // expects HATCHLING_AGENT_UID. If they differ the agent could
        // never authenticate, so config parsing fails closed.
        let vars = valid_vars();
        let base = default_base();
        let err =
            CellConfig::parse(lookup(&vars), &socket("/tmp/x/broker.sock"), base + 1).unwrap_err();
        assert!(
            matches!(err, Error::InvalidConfig { key, .. } if key == "HATCHLING_CELL_UID_BASE")
        );
    }

    /// `HATCHLING_CELL_IDS` as `value`, nothing else.
    fn cell_ids_set(value: &'static str) -> impl Fn(&str) -> Option<String> {
        move |key| (key == "HATCHLING_CELL_IDS").then(|| value.to_owned())
    }

    #[test]
    fn where_cells_get_their_ids_is_own_or_subordinate() {
        assert_eq!(CellIds::parse(|_| None).unwrap(), CellIds::Own);
        assert_eq!(CellIds::parse(cell_ids_set("own")).unwrap(), CellIds::Own);
        assert_eq!(
            CellIds::parse(cell_ids_set("subordinate")).unwrap(),
            CellIds::Subordinate
        );
        for wrong in ["Subordinate", "", "subid"] {
            assert!(
                matches!(
                    CellIds::parse(cell_ids_set(wrong)),
                    Err(Error::InvalidConfig {
                        key: "HATCHLING_CELL_IDS",
                        ..
                    })
                ),
                "{wrong:?}"
            );
        }
    }

    /// Every kind of cell takes the owner's subordinate ids when told
    /// to, and a base or count beside them is refused; where the owner
    /// has none, the choice is refused, not quietly swapped for the
    /// broker's own map.
    #[test]
    fn a_subordinate_cell_takes_the_owners_ids_and_no_base() {
        let backend = hatchling_isolation::platform();
        assert_eq!(
            cell_identity(&backend, CellIds::Own, None, None).unwrap(),
            backend.identity(None, 1).unwrap()
        );
        assert_eq!(
            cell_identity(&backend, CellIds::Own, Some(default_base()), Some(1)).unwrap(),
            backend.identity(Some(default_base()), 1).unwrap()
        );
        for (principal, count) in [(Some(100_000), None), (None, Some(1))] {
            assert!(matches!(
                cell_identity(&backend, CellIds::Subordinate, principal, count),
                Err(Error::InvalidConfig {
                    key: "HATCHLING_CELL_IDS",
                    ..
                })
            ));
        }
        let mut vars = valid_vars();
        vars.insert("HATCHLING_CELL_IDS", "subordinate");
        let Ok(owners) = backend.subordinate_identity() else {
            assert!(matches!(
                cell_identity(&backend, CellIds::Subordinate, None, None),
                Err(Error::CellMap { .. })
            ));
            assert!(CellConfig::skill_with("skill-sub", cell_ids_set("subordinate")).is_err());
            return;
        };
        assert_eq!(owners.mapping, Mapping::Subordinate);
        assert_eq!(
            cell_identity(&backend, CellIds::Subordinate, None, None).unwrap(),
            owners
        );
        // A skill or harness cell.
        let skill = CellConfig::skill_with("skill-sub", cell_ids_set("subordinate")).unwrap();
        assert_eq!(skill.identity(), owners);
        assert_eq!(
            skill.broker_uid_in_cell,
            backend.broker_in_cell(&owners).unwrap()
        );
        // The agent's cell and a run's, whose agent uid must be the
        // subordinate one.
        let socket = socket("/tmp/x/broker.sock");
        let agent = CellConfig::parse(lookup(&vars), &socket, owners.principal).unwrap();
        assert_eq!(agent.identity(), owners);
        let err = CellConfig::parse(lookup(&vars), &socket, default_base()).unwrap_err();
        assert!(
            matches!(err, Error::InvalidConfig { key, .. } if key == "HATCHLING_CELL_UID_BASE"),
            "{err:?}"
        );
        vars.insert("HATCHLING_CELL_UID_BASE", "100000");
        assert!(matches!(
            CellConfig::parse(lookup(&vars), &socket, owners.principal),
            Err(Error::InvalidConfig {
                key: "HATCHLING_CELL_IDS",
                ..
            })
        ));
    }

    #[test]
    fn a_skill_cell_on_given_ids_ignores_the_environment() {
        let backend = hatchling_isolation::platform();
        let own = CellConfig::skill_on("on-own", CellIds::Own).unwrap();
        assert_eq!(own.ids, CellIds::Own);
        assert_eq!(own.identity(), backend.identity(None, 1).unwrap());
        match (
            CellConfig::skill_on("on-sub", CellIds::Subordinate),
            backend.subordinate_identity(),
        ) {
            (Ok(sub), Ok(owners)) => assert_eq!(sub.identity(), owners),
            (Err(_), Err(_)) => {}
            (got, owners) => unreachable!(
                "skill_on and the backend disagree: config {}, backend {}",
                got.is_ok(),
                owners.is_ok()
            ),
        }
        assert_eq!(CellIds::Own.name(), "own");
        assert_eq!(CellIds::Subordinate.name(), "subordinate");
    }

    #[test]
    fn a_configs_identity_is_its_map_and_where_its_ids_come_from() {
        let mut config = CellConfig::skill("ids").unwrap();
        assert_eq!(config.ids, CellIds::Own);
        // The broker's own map, with the group it grants: the owner's gid
        // for an unprivileged broker, which needn't be its uid's number.
        assert_eq!(
            config.identity(),
            hatchling_isolation::platform().identity(None, 1).unwrap()
        );
        config.ids = CellIds::Subordinate;
        config.uid_base = 100_000;
        config.gid_base = Some(200_000);
        let subordinate = CellIdentity {
            principal: 100_000,
            group: 200_000,
            count: config.uid_count,
            mapping: Mapping::Subordinate,
        };
        assert_eq!(config.identity(), subordinate);
        assert_eq!(cell_spec(&config, LogLevel::Error).identity, subordinate);
        // The spawner helpers get it whole, through serde.
        let carried: CellConfig =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(carried.identity(), subordinate);
        // A config written before the ids were carried is its own map.
        let mut value = serde_json::to_value(&config).unwrap();
        let fields = value.as_object_mut().unwrap();
        fields.remove("ids");
        fields.remove("gid_base");
        let older: CellConfig = serde_json::from_value(value).unwrap();
        assert_eq!(
            older.identity(),
            CellIdentity::direct(100_000, config.uid_count)
        );
    }

    /// WO-014, end to end through the broker's own spawn: a skill cell on
    /// the owner's subordinate ids runs as them, with no groups, as the
    /// host sees it. Skips where no cell can run on them (an owner with
    /// root, `no_new_privs`, no range), unless
    /// `HATCHLING_REQUIRE_SUBID=1`.
    #[test]
    fn a_skill_cell_on_subordinate_ids_runs_as_them() {
        let required = std::env::var("HATCHLING_REQUIRE_SUBID").is_ok_and(|v| v == "1");
        let new_privs = std::fs::read_to_string("/proc/self/status").is_ok_and(|status| {
            status
                .lines()
                .any(|line| line.split_whitespace().eq(["NoNewPrivs:", "0"]))
        });
        let config = new_privs
            .then(|| CellConfig::skill_with("sub-x", cell_ids_set("subordinate")).ok())
            .flatten();
        let Some(mut config) = config else {
            assert!(
                !required,
                "HATCHLING_REQUIRE_SUBID=1, but no subordinate cell here"
            );
            return;
        };
        let code = std::env::temp_dir().join(format!("hatchling-sub-{}", std::process::id()));
        std::fs::create_dir_all(&code).unwrap();
        config.agent_bin = ["/usr/bin/gnusleep", "/bin/sleep"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.exists())
            .unwrap();
        config.skill_code = Some(code.clone());
        let spawned = spawn_cell(&config, LogLevel::Error);
        let _ = std::fs::remove_dir_all(&code);
        let handle = match spawned {
            Ok(handle) => handle,
            Err(error) => {
                assert!(!required, "HATCHLING_REQUIRE_SUBID=1 but no cell: {error}");
                return;
            }
        };
        let status = |field: &str| -> Vec<String> {
            std::fs::read_to_string(format!("/proc/{}/status", handle.child_pid()))
                .unwrap_or_default()
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{field}:")))
                .map(|value| value.split_whitespace().map(String::from).collect())
                .unwrap_or_default()
        };
        let (uid, gid) = (
            config.uid_base.to_string(),
            config.identity().group.to_string(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while status("Uid") != vec![uid.clone(); 4] && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let seen = (status("Uid"), status("Gid"), status("Groups"));
        drop(handle);
        assert_eq!(
            seen,
            (vec![uid; 4], vec![gid; 4], Vec::<String>::new()),
            "the cell's uid, gid and groups, from the host"
        );
    }

    #[test]
    fn log_level_names_cover_every_variant() {
        // Pins the match exhaustiveness: a new LogLevel variant fails
        // compilation here, forcing a conscious env spelling.
        assert_eq!(log_level_name(LogLevel::Error), "error");
        assert_eq!(log_level_name(LogLevel::Warn), "warn");
        assert_eq!(log_level_name(LogLevel::Info), "info");
        assert_eq!(log_level_name(LogLevel::Debug), "debug");
        assert_eq!(log_level_name(LogLevel::Trace), "trace");
    }

    #[test]
    fn parse_test_wires_agent_bin_and_cell_id() {
        // Mutants: delete match arm "HATCHLING_AGENT_BIN" /
        // "HATCHLING_CELL_ID" in parse_test. Each arm must actually
        // feed its value into the config.
        let dir = std::env::temp_dir().join(format!("hatchling-parse-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let base = default_base();
        let config =
            CellConfig::parse_test(Path::new("/bin/true"), "cell-parse-01", &dir, base).unwrap();
        assert_eq!(config.agent_bin, Path::new("/bin/true"));
        assert_eq!(config.cell_id, "cell-parse-01");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_test_err_wires_uid_base() {
        // Mutant: delete match arm "HATCHLING_CELL_UID_BASE" in
        // parse_test_err. The arm must inject the uid_base arg into
        // the parse; without it, the parse uses the default base.
        //
        // Root strategy: pass a uid_base that differs from the
        // default but matches agent_uid, so parse SUCCEEDS with the
        // arm present (parse_test_err returns Err("expected parse to
        // fail")) but FAILS with the arm deleted (default base
        // mismatches agent_uid, parse_test_err returns Ok).
        //
        // Unprivileged strategy: the only valid base is the euid
        // itself, which equals the default — so instead pass an
        // INVALID base with agent_uid = euid. With the arm present,
        // the idmap validator rejects it (parse fails, parse_test_err
        // returns Ok); with the arm deleted, the default base matches
        // agent_uid, parse succeeds, parse_test_err returns Err.
        let euid = owner();
        let dir = std::env::temp_dir().join(format!("hatchling-parse-err-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let result = if euid == 0 {
            // 50000 differs from the root default (65534) and is
            // valid for a root broker.
            let base = 50000u32;
            CellConfig::parse_test_err(
                Path::new("/bin/true"),
                "cell-parse-02",
                &dir,
                base,
                base, // matches: parse must succeed with the arm present
            )
        } else {
            CellConfig::parse_test_err(
                Path::new("/bin/true"),
                "cell-parse-02",
                &dir,
                50000, // invalid for an unprivileged broker
                euid,  // matches the default base if the arm is deleted
            )
        };
        let _ = std::fs::remove_dir_all(&dir);
        if euid == 0 {
            assert!(
                result.is_err(),
                "parse with matching uid_base/agent_uid must succeed (arm must inject the base), got {result:?}"
            );
        } else {
            assert!(
                result.is_ok(),
                "parse with an invalid uid_base must fail (arm must inject the base), got {result:?}"
            );
        }
    }

    #[test]
    fn parse_test_err_wires_agent_bin_and_cell_id() {
        // Mutants: delete match arm "HATCHLING_AGENT_BIN" or
        // "HATCHLING_CELL_ID" in parse_test_err. Each arm must feed
        // its value into the parse: with both present and valid, parse
        // SUCCEEDS (parse_test_err returns Err("expected parse to
        // fail")); with either deleted, the key is missing and parse
        // fails (parse_test_err returns Ok). Needs no privilege: the
        // base matches agent_uid in both privilege modes.
        let euid = owner();
        // A root broker must not map base 0; 50000 is valid there.
        // Unprivileged, the euid is the only valid base.
        let (base, agent) = if euid == 0 {
            (50000u32, 50000u32)
        } else {
            (euid, euid)
        };
        let dir = std::env::temp_dir().join(format!("hatchling-parse-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let result =
            CellConfig::parse_test_err(Path::new("/bin/true"), "cell-parse-03", &dir, base, agent);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            result.is_err(),
            "parse with all keys wired must succeed, got {result:?}"
        );
    }

    #[test]
    fn a_skill_base_config_has_the_default_map_and_no_socket() {
        let config = CellConfig::skill("skill-x").unwrap();
        assert_eq!(config.uid_base, default_base());
        assert_eq!(config.uid_count, 1);
        assert_eq!(config.cell_id, "skill-x");
        assert_eq!(config.socket_dir, PathBuf::new());
        assert_eq!(config.socket_path, PathBuf::new());
        assert!(config.in_cell_socket.is_empty());
        // The broker's in-cell uid is computed exactly as for the agent.
        let agent = CellConfig::parse_test(
            Path::new("/bin/true"),
            "agent-x",
            Path::new("/tmp"),
            default_base(),
        )
        .unwrap();
        assert_eq!(config.broker_uid_in_cell, agent.broker_uid_in_cell);
        // Not a skill cell until the verified code is set.
        assert!(!config.is_skill_cell());
        let mut skill = config;
        skill.skill_code = Some(PathBuf::from("/tmp/code"));
        assert!(skill.is_skill_cell());
    }

    #[test]
    fn a_cell_config_round_trips_through_its_spec() {
        let mut config = CellConfig::skill("skill-y").unwrap();
        config.agent_bin = PathBuf::from("/tmp/code/skill");
        config.skill_code = Some(PathBuf::from("/tmp/code"));
        let spec = serde_json::to_string(&config).unwrap();
        let back: CellConfig = serde_json::from_str(&spec).unwrap();
        assert_eq!(format!("{back:?}"), format!("{config:?}"));
    }

    #[test]
    fn an_agent_cells_spec_is_the_brokers_decisions() {
        let dir = std::env::temp_dir().join(format!("hatchling-spec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config =
            CellConfig::parse_test(Path::new("/bin/true"), "cell-spec-01", &dir, default_base())
                .unwrap();
        let spec = cell_spec(&config, LogLevel::Info);
        let _ = std::fs::remove_dir_all(&dir);
        // The broker's own map, with its group: the owner's gid for an
        // unprivileged broker, which needn't be the uid's number.
        assert_eq!(
            spec.identity,
            hatchling_isolation::platform()
                .identity(Some(config.uid_base), config.uid_count)
                .unwrap()
        );
        assert_eq!(spec.program, Path::new("/bin/true"));
        assert_eq!(
            (spec.argv.clone(), spec.env.clone()),
            program_env(&config, LogLevel::Info)
        );
        assert_eq!(
            spec.endpoint,
            Some(Endpoint {
                socket: dir.join("broker.sock"),
                dir: dir.clone(),
            })
        );
        assert!(spec.exposures.is_empty());
        assert_eq!(spec.workdir, None);
        assert_eq!(spec.filter, Filter::Program);
        assert_eq!(
            spec.limits,
            Limits {
                processes: Some(4096),
                address_space: None,
                file_size: Some(8 << 30),
                open_files: Some(8192),
                memory: None,
                cpu_millis: None,
            }
        );
    }

    #[test]
    fn a_skill_cells_spec_has_its_code_and_no_endpoint() {
        let mut config = CellConfig::skill("skill-spec").unwrap();
        config.agent_bin = PathBuf::from("/tmp/code/skill");
        config.skill_code = Some(PathBuf::from("/tmp/code"));
        let spec = cell_spec(&config, LogLevel::Error);
        assert_eq!(spec.endpoint, None);
        assert_eq!(spec.program, Path::new("/tmp/code/skill"));
        assert_eq!(
            spec.exposures,
            [Exposure {
                source: PathBuf::from("/tmp/code"),
                name: String::from("skill"),
                writable: false,
                file: false,
                label: "skill code dir",
            }]
        );
    }

    /// A real cell through the broker's own call: the program runs, and
    /// both waits report how it ended. On a box that cannot build a cell
    /// the spawn fails: an honest skip, unless `HATCHLING_REQUIRE_CELL=1`.
    #[test]
    fn a_spawned_cell_reports_its_exit_both_ways() {
        let code = std::env::temp_dir().join(format!("hatchling-spawn-{}", std::process::id()));
        std::fs::create_dir_all(&code).unwrap();
        let mut config = CellConfig::skill("spawn-x").unwrap();
        config.agent_bin = PathBuf::from("/bin/true");
        config.skill_code = Some(code.clone());
        let mut handle = match spawn_cell(&config, LogLevel::Error) {
            Ok(handle) => handle,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&code);
                let required = std::env::var("HATCHLING_REQUIRE_CELL").is_ok_and(|v| v == "1");
                assert!(!required, "HATCHLING_REQUIRE_CELL=1 but no cell: {error}");
                return;
            }
        };
        assert!(handle.child_pid() > 1);
        assert!(handle.relay().is_none(), "a cell without a network");
        let exit = handle.wait_exit().unwrap();
        assert_eq!(exit.code, 0);
        let handle = spawn_cell(&config, LogLevel::Error).unwrap();
        assert_eq!(handle.wait().unwrap(), exit.status);
        let _ = std::fs::remove_dir_all(&code);
    }

    #[test]
    fn a_failed_spawn_is_the_brokers_error() {
        // An agent cell whose broker socket is missing is refused before
        // anything is built.
        let dir = std::env::temp_dir().join(format!("hatchling-nosock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = CellConfig::parse_test(
            Path::new("/bin/true"),
            "spawn-missing",
            &dir,
            default_base(),
        )
        .unwrap();
        let error = spawn_cell(&config, LogLevel::Error).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(&error, Error::CellSpawn { reason } if reason.starts_with("cannot hand the broker socket ")),
            "{error:?}"
        );
    }
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the spawner's tests start a run like it"
)]
pub(crate) mod run_cell_tests {
    use super::*;

    pub(crate) fn run() -> ScheduledRun {
        ScheduledRun {
            task: String::from("check the build"),
            missed: true,
            due: 1_790_000_000,
            model_endpoint: Some(String::from("https://models.example.com/v1")),
            model_name: Some(String::from("m-1")),
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            model_context_window: None,
            depth: 2,
            event: Some(hatchling_core::HookSource::ChannelMessage {
                channel: String::from("local"),
            }),
            max_steps: None,
            deadline: None,
            token_budget: None,
            cached_share: hatchling_core::CachedShare::FULL,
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
        }
    }

    fn agent_cell() -> CellConfig {
        let mut config = CellConfig::skill("cell-a").unwrap();
        config.in_cell_socket = String::from("/sock/broker.sock");
        config
    }

    fn keys(env: &[(String, String)]) -> Vec<&str> {
        env.iter().map(|(key, _)| key.as_str()).collect()
    }

    #[test]
    fn an_agent_cell_gets_the_broker_address_and_no_run() {
        let (argv, env) = program_env(&agent_cell(), LogLevel::Warn);
        assert_eq!(argv, [PROGRAM]);
        assert_eq!(
            keys(&env),
            [
                "HATCHLING_CELL_ID",
                "HATCHLING_BROKER_SOCKET",
                "HATCHLING_BROKER_UID",
                "HATCHLING_LOG_LEVEL"
            ]
        );
        assert!(env.contains(&(String::from("HATCHLING_LOG_LEVEL"), String::from("warn"))));
        assert!(env.contains(&(
            String::from("HATCHLING_BROKER_SOCKET"),
            String::from("/sock/broker.sock")
        )));
    }

    #[test]
    fn a_connected_cell_gets_its_connection_and_no_socket() {
        let mut cell = agent_cell();
        cell.connected = true;
        let (_, env) = program_env(&cell, LogLevel::Warn);
        assert_eq!(
            keys(&env),
            [
                "HATCHLING_CELL_ID",
                "HATCHLING_BROKER_UID",
                "HATCHLING_LOG_LEVEL"
            ]
        );
        let spec = cell_spec(&cell, LogLevel::Warn);
        assert!(spec.connection, "a connected agent cell has its connection");
        assert_eq!(spec.endpoint, None, "and no socket");
        // An agent cell that isn't connected reaches the socket instead.
        let plain = cell_spec(&agent_cell(), LogLevel::Warn);
        assert!(!plain.connection);
        assert!(plain.endpoint.is_some());
        assert_eq!(
            plain.scratch, None,
            "only a browser cell has a scratch tmpfs"
        );
        // A skill cell reaches neither, whatever it says.
        cell.skill_code = Some(PathBuf::from("/tmp/code"));
        let skill = cell_spec(&cell, LogLevel::Warn);
        assert!(!skill.connection);
        assert_eq!(skill.endpoint, None);
    }

    #[test]
    fn a_skill_cell_learns_nothing_about_the_broker() {
        let mut skill = agent_cell();
        skill.skill_code = Some(PathBuf::from("/tmp/code"));
        let (argv, env) = program_env(&skill, LogLevel::Error);
        assert_eq!(argv, [PROGRAM]);
        assert_eq!(keys(&env), ["HATCHLING_CELL_ID", "HATCHLING_LOG_LEVEL"]);
    }

    #[test]
    fn a_run_cell_runs_its_task_with_exactly_its_run_variables() {
        let mut cell = agent_cell();
        cell.scheduled = Some(run());
        let (argv, env) = program_env(&cell, LogLevel::Error);
        assert_eq!(argv, [PROGRAM, "run"]);
        assert_eq!(
            keys(&env),
            [
                "HATCHLING_CELL_ID",
                "HATCHLING_BROKER_SOCKET",
                "HATCHLING_BROKER_UID",
                "HATCHLING_LOG_LEVEL",
                "HATCHLING_RUN_MISSED",
                "HATCHLING_RUN_DUE",
                "HATCHLING_RUN_DEPTH",
                "HATCHLING_RUN_TASK",
                "HATCHLING_RUN_EVENT",
                "HATCHLING_MODEL_ENDPOINT",
                "HATCHLING_MODEL_NAME"
            ]
        );
        assert!(env.contains(&(String::from("HATCHLING_RUN_DEPTH"), String::from("2"))));
        assert!(env.contains(&(
            String::from("HATCHLING_RUN_EVENT"),
            String::from("channel-message:local")
        )));
        assert!(env.contains(&(String::from("HATCHLING_RUN_MISSED"), String::from("1"))));
        assert!(env.contains(&(
            String::from("HATCHLING_RUN_DUE"),
            String::from("1790000000")
        )));
        let on_time = ScheduledRun {
            missed: false,
            model_endpoint: None,
            model_name: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            model_context_window: None,
            depth: 0,
            event: None,
            ..run()
        };
        assert_eq!(
            on_time.env(),
            [
                ("HATCHLING_RUN_MISSED", String::from("0")),
                ("HATCHLING_RUN_DUE", String::from("1790000000")),
                ("HATCHLING_RUN_DEPTH", String::from("0")),
                ("HATCHLING_RUN_TASK", String::from("check the build"))
            ]
        );
    }

    #[test]
    fn a_runs_task_is_in_its_environment_and_never_its_argv() {
        assert_eq!(run().argv(), [PROGRAM, "run"]);
        let task = ("HATCHLING_RUN_TASK", String::from("check the build"));
        assert!(run().env().contains(&task));
    }

    #[test]
    fn a_seats_run_is_the_agents_seat_subcommand_with_its_packet() {
        use hatchling_core::seat::{MAX_ENV_STRING_BYTES, Origin, Packet, PacketRecord};
        let seated = |name: &str| name.starts_with("HATCHLING_SEAT_");
        let packet = Packet {
            prompt: String::from("rules"),
            assignment: String::from("do this"),
            records: vec![PacketRecord {
                handle: String::from("memory:user/k1"),
                fingerprint: String::from("fp"),
                origin: Origin::Owner,
                text: String::from("one"),
            }],
        };
        let seat = ScheduledRun {
            task: String::from("memory"),
            seat: Some(packet.clone()),
            ..run()
        };
        assert_eq!(seat.argv(), [PROGRAM, "seat", "memory"]);
        let env = seat.env();
        assert!(env.iter().all(|(name, _)| *name != "HATCHLING_RUN_TASK"));
        let given = packet.env().unwrap();
        assert!(given.iter().all(|var| env.contains(var)), "{env:?}");
        assert_eq!(env.iter().filter(|(name, _)| seated(name)).count(), 3);
        assert!(run().env().iter().all(|(name, _)| !seated(name)));
        // Too big for its strings: none of them, and the seat fails for
        // want of them.
        let big = ScheduledRun {
            seat: Some(Packet {
                prompt: "x".repeat(MAX_ENV_STRING_BYTES),
                ..packet
            }),
            ..seat
        };
        assert!(big.env().iter().all(|(name, _)| !seated(name)));
    }

    #[test]
    fn a_subagents_run_carries_its_budget_and_its_mode() {
        let child = ScheduledRun {
            missed: false,
            model_endpoint: None,
            model_name: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            model_context_window: None,
            depth: 0,
            event: None,
            max_steps: Some(4),
            deadline: None,
            token_budget: None,
            cached_share: hatchling_core::CachedShare::FULL,
            subagent: true,
            ..run()
        };
        assert_eq!(
            child.env(),
            [
                ("HATCHLING_RUN_MISSED", String::from("0")),
                ("HATCHLING_RUN_DUE", String::from("1790000000")),
                ("HATCHLING_RUN_DEPTH", String::from("0")),
                ("HATCHLING_RUN_TASK", String::from("check the build")),
                ("HATCHLING_MODEL_MAX_STEPS", String::from("4")),
                ("HATCHLING_RUN_SUBAGENT", String::from("1")),
            ]
        );
    }

    /// A run's agent is told when the run started, as the broker said it on
    /// this machine; a spec that says nothing tells nothing.
    #[test]
    fn a_run_is_told_when_it_started() {
        let said = |run: &ScheduledRun| {
            run.env()
                .into_iter()
                .find(|(name, _)| *name == "HATCHLING_RUN_NOW")
                .map(|(_, value)| value)
        };
        let stamped = ScheduledRun {
            now: String::from("Thursday 26 November 2026, 06:31 (UTC, UTC+00:00)"),
            ..run()
        };
        assert_eq!(
            said(&stamped).as_deref(),
            Some("Thursday 26 November 2026, 06:31 (UTC, UTC+00:00)")
        );
        assert_eq!(said(&run()), None);
    }

    /// WO-053: a chat run's records of the runs it continues reach its
    /// agent typed, as sent; none are sent when there are none, and a run
    /// that isn't a chat turn carries none.
    #[test]
    fn only_a_chat_turn_carries_the_records_it_continues() {
        let mut record = hatchling_core::run_record::RunRecord::new("run-1");
        record.note(
            3,
            hatchling_core::run_record::Effect::LibraryItem {
                name: String::from("a.md"),
                bytes: 1,
            },
        );
        let named = |run: &ScheduledRun| {
            run.env()
                .into_iter()
                .find(|(name, _)| *name == "HATCHLING_RUN_RECORD")
                .map(|(_, value)| value)
        };
        let turn = ScheduledRun {
            chat: true,
            records: vec![record.clone()],
            ..run()
        };
        let raw = named(&turn).unwrap();
        let read: Vec<hatchling_core::run_record::RunRecord> = serde_json::from_str(&raw).unwrap();
        assert_eq!(read, [record.clone()]);
        let none = ScheduledRun {
            chat: true,
            ..run()
        };
        assert_eq!(named(&none), None);
        let worker = ScheduledRun {
            records: vec![record],
            ..run()
        };
        assert_eq!(named(&worker), None, "only a chat turn is given them");
    }

    /// #1506: what schedules said reaches a chat run's agent typed, and no
    /// other run's.
    #[test]
    fn only_a_chat_turn_is_told_what_schedules_said() {
        use hatchling_core::schedule_said::ScheduleSaid;
        let said = vec![ScheduleSaid::new(
            String::from("now"),
            Some("Look at the sky."),
            "It rained.",
        )];
        let told = |chat, schedules_said: &[ScheduleSaid]| {
            let run = ScheduledRun {
                chat,
                schedules_said: schedules_said.to_vec(),
                ..run()
            };
            let mut env = run.env().into_iter();
            env.find(|(name, _)| *name == "HATCHLING_RUN_SCHEDULES_SAID")
                .map(|(_, value)| value)
        };
        let raw = told(true, &said).unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<ScheduleSaid>>(&raw).unwrap(),
            said
        );
        assert_eq!(told(true, &[]), None);
        assert_eq!(told(false, &said), None);
    }

    /// WO-026: a chat run's history, and what the owner said earlier,
    /// reach its agent typed, as sent, and no other run carries them.
    #[test]
    fn only_a_chat_turn_carries_its_history() {
        let earlier = vec![String::from("Call me Sam.")];
        let history = vec![hatchling_core::conversation::ChatExchange {
            user: String::from("Pick a number from 1 to 10."),
            assistant: String::from("7."),
        }];
        let named = |run: &ScheduledRun, wanted: &str| {
            run.env()
                .into_iter()
                .find(|(name, _)| *name == wanted)
                .map(|(_, value)| value)
        };
        let given = |run: &ScheduledRun| named(run, "HATCHLING_RUN_HISTORY");
        let said = |run: &ScheduledRun| named(run, "HATCHLING_RUN_EARLIER");
        let turn = ScheduledRun {
            chat: true,
            history: history.clone(),
            earlier: earlier.clone(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            builders: std::collections::BTreeMap::new(),
            tools: None,
            ..run()
        };
        let raw = given(&turn).unwrap();
        assert_eq!(
            hatchling_core::conversation::parse_history(
                &raw,
                &hatchling_core::conversation::Bounds::LEAST
            )
            .unwrap(),
            history
        );
        let raw = said(&turn).unwrap();
        assert_eq!(
            hatchling_core::conversation::parse_earlier(
                &raw,
                &hatchling_core::conversation::Bounds::LEAST
            )
            .unwrap(),
            earlier
        );
        let first = ScheduledRun {
            chat: true,
            ..run()
        };
        assert_eq!(given(&first), None, "nothing said yet, nothing given");
        assert_eq!(said(&first), None, "nothing said earlier, nothing given");
        let worker = ScheduledRun {
            history,
            earlier,
            ..run()
        };
        assert_eq!(given(&worker), None, "only a chat turn is given one");
        assert_eq!(said(&worker), None, "only a chat turn is given it");
    }

    /// Only a separate chat's own run is told that its chat is one (WO-082).
    #[test]
    fn only_a_separate_chats_run_is_told_it_is_one() {
        use hatchling_core::ui::ChatMemory::{Separate, Shared};
        let told = |chat, chat_memory| {
            let run = ScheduledRun {
                chat,
                chat_memory,
                ..run()
            };
            let mut env = run.env().into_iter();
            env.find(|(name, _)| *name == "HATCHLING_RUN_APART")
                .map(|(_, value)| value)
        };
        assert_eq!(told(true, Some(Separate)).as_deref(), Some("1"));
        for (chat, memory) in [(true, Some(Shared)), (true, None), (false, Some(Separate))] {
            assert_eq!(told(chat, memory), None);
        }
    }

    /// Only a separate chat's own run is told that it may look in others
    /// (#1494), and only when the owner picked some.
    #[test]
    fn only_a_separate_chats_run_is_told_it_uses_others() {
        use hatchling_core::ui::ChatMemory::{Separate, Shared};
        let told = |chat, memory, uses_others| {
            let run = ScheduledRun {
                chat,
                chat_memory: Some(memory),
                uses_others,
                ..run()
            };
            let mut env = run.env().into_iter();
            env.find(|(name, _)| *name == "HATCHLING_RUN_USES")
                .map(|(_, value)| value)
        };
        assert_eq!(told(true, Separate, true).as_deref(), Some("1"));
        for (chat, memory, uses) in [
            (true, Separate, false),
            (true, Shared, true),
            (false, Separate, true),
        ] {
            assert_eq!(told(chat, memory, uses), None);
        }
    }

    /// WO-032: a chat run is told the operator's builders, as the list
    /// reads back; no other run is, even holding some.
    #[test]
    fn only_a_chat_turn_is_told_the_builders() {
        let builders = std::collections::BTreeMap::from([
            (String::from("page"), String::from("page-builder@1.0.0")),
            (String::from("document"), String::from("doc-builder@2.0.0")),
        ]);
        let told = |run: &ScheduledRun| {
            run.env()
                .into_iter()
                .find(|(name, _)| *name == "HATCHLING_RUN_BUILDERS")
                .map(|(_, value)| value)
        };
        let turn = ScheduledRun {
            chat: true,
            builders: builders.clone(),
            ..run()
        };
        // Any run is told its tool groups, when the broker says.
        let groups = |run: &ScheduledRun| {
            run.env()
                .into_iter()
                .find(|(name, _)| *name == "HATCHLING_RUN_TOOLS")
                .map(|(_, value)| value)
        };
        assert_eq!(groups(&run()), None, "an older spec says nothing");
        for on in [
            std::collections::BTreeSet::new(),
            std::collections::BTreeSet::from([hatchling_core::run_tools::ToolGroup::Search]),
        ] {
            let told = ScheduledRun {
                tools: Some(on.clone()),
                ..run()
            };
            let raw = groups(&told).unwrap();
            assert_eq!(hatchling_core::run_tools::parse(&raw).unwrap(), on);
        }
        let raw = told(&turn).unwrap();
        assert_eq!(hatchling_core::builders::parse(&raw).unwrap(), builders);
        let none = ScheduledRun {
            chat: true,
            ..run()
        };
        assert_eq!(told(&none), None, "no builders, nothing told");
        let worker = ScheduledRun { builders, ..run() };
        assert_eq!(told(&worker), None, "only a chat turn is told");
    }

    #[test]
    fn a_chat_turns_run_says_so_and_nothing_else_does() {
        let turn = ScheduledRun {
            chat: true,
            ..run()
        };
        assert!(
            turn.env()
                .contains(&("HATCHLING_RUN_CHAT", String::from("1")))
        );
        assert!(
            !run()
                .env()
                .iter()
                .any(|(name, _)| *name == "HATCHLING_RUN_CHAT"),
            "background work speaks with the worker's prompt"
        );
    }

    #[test]
    fn a_run_cell_is_configured_for_its_own_socket_only() {
        let dir =
            std::env::temp_dir().join(format!("hatchling-test-runcell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent");
        std::fs::write(&bin, b"#!").unwrap();
        let socket: SocketPath = dir
            .join("run-1")
            .join("broker.sock")
            .to_string_lossy()
            .parse()
            .unwrap();
        let uid = hatchling_isolation::platform()
            .identity(None, 1)
            .unwrap()
            .principal;
        let cell = CellConfig::for_run(&bin, "run-1", &socket, uid, run()).unwrap();
        assert_eq!(cell.socket_dir, dir.join("run-1"));
        assert_eq!(cell.socket_path, dir.join("run-1").join("broker.sock"));
        assert_eq!(cell.in_cell_socket, "/sock/broker.sock");
        assert_eq!(cell.cell_id, "run-1");
        assert_eq!(cell.scheduled, Some(run()));
        assert!(!cell.is_skill_cell());
        let nul = ScheduledRun {
            task: String::from("a\0b"),
            ..run()
        };
        assert!(matches!(
            CellConfig::for_run(&bin, "run-1", &socket, uid, nul),
            Err(Error::InvalidConfig {
                key: "scheduled run",
                ..
            })
        ));
        // The spec round-trips, run included.
        let back: CellConfig =
            serde_json::from_str(&serde_json::to_string(&cell).unwrap()).unwrap();
        assert_eq!(back.scheduled, Some(run()));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn serialized_runs_default_only_when_mode_is_absent_and_emit_disabled() {
        use hatchling_core::ModelReasoning;
        let mut value = serde_json::to_value(run()).unwrap();
        value.as_object_mut().unwrap().remove("model_reasoning");
        let old: ScheduledRun = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(old.model_reasoning, ModelReasoning::ProviderDefault);
        assert!(
            !old.env()
                .iter()
                .any(|(key, _)| *key == "HATCHLING_MODEL_REASONING")
        );
        value.as_object_mut().unwrap().insert(
            String::from("model_reasoning"),
            serde_json::json!("disabled"),
        );
        let disabled: ScheduledRun = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(disabled.model_reasoning, ModelReasoning::Disabled);
        let mut expected = old.env();
        expected.push(("HATCHLING_MODEL_REASONING", String::from("disabled")));
        assert_eq!(disabled.env(), expected);
        for invalid in [
            serde_json::json!("off"),
            serde_json::json!(""),
            serde_json::json!(null),
            serde_json::json!(false),
        ] {
            value
                .as_object_mut()
                .unwrap()
                .insert(String::from("model_reasoning"), invalid);
            assert!(serde_json::from_value::<ScheduledRun>(value.clone()).is_err());
        }
        let cell = CellConfig {
            scheduled: Some(disabled),
            ..agent_cell()
        };
        let (_, actual) = program_env(&cell, LogLevel::Error);
        assert_eq!(
            actual
                .iter()
                .filter(|(key, _)| key == "HATCHLING_MODEL_REASONING")
                .collect::<Vec<_>>(),
            [&(
                String::from("HATCHLING_MODEL_REASONING"),
                String::from("disabled")
            )]
        );
    }
    /// A run is told the API its model's server speaks only when that isn't
    /// chat completions, and a run kept from before reads as chat
    /// completions, as every run spoke (WO-066).
    #[test]
    fn a_run_is_told_its_api_only_when_it_is_messages() {
        use hatchling_core::ModelApi;
        let mut value = serde_json::to_value(run()).unwrap();
        value.as_object_mut().unwrap().remove("model_api");
        let old: ScheduledRun = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(old.model_api, ModelApi::ChatCompletions);
        assert!(
            !old.env()
                .iter()
                .any(|(key, _)| *key == "HATCHLING_MODEL_API")
        );
        value
            .as_object_mut()
            .unwrap()
            .insert(String::from("model_api"), serde_json::json!("messages"));
        let messages: ScheduledRun = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(messages.model_api, ModelApi::Messages);
        let mut told = messages.env();
        let at = told
            .iter()
            .position(|(key, _)| *key == "HATCHLING_MODEL_API")
            .unwrap();
        assert_eq!(told.remove(at).1, "messages");
        assert_eq!(told, old.env(), "nothing else changes");
        for invalid in [
            serde_json::json!("anthropic"),
            serde_json::json!(""),
            serde_json::json!(null),
        ] {
            value
                .as_object_mut()
                .unwrap()
                .insert(String::from("model_api"), invalid);
            assert!(serde_json::from_value::<ScheduledRun>(value.clone()).is_err());
        }
        let cell = CellConfig {
            scheduled: Some(messages),
            ..agent_cell()
        };
        let (_, actual) = program_env(&cell, LogLevel::Error);
        assert_eq!(
            actual
                .iter()
                .filter(|(key, _)| key == "HATCHLING_MODEL_API")
                .collect::<Vec<_>>(),
            [&(
                String::from("HATCHLING_MODEL_API"),
                String::from("messages")
            )]
        );
    }
    /// A run whose model passed the probe is told so, with whether that
    /// probe carried `max_tokens`; one whose model didn't is told nothing,
    /// and asks (WO-061). A run kept from before reads as not told.
    #[test]
    fn a_run_is_told_its_model_passed_the_probe() {
        let probed = |model_probed| {
            ScheduledRun {
                model_probed,
                ..run()
            }
            .env()
            .into_iter()
            .filter(|(name, _)| *name == "HATCHLING_MODEL_PROBED")
            .map(|(_, value)| value)
            .collect::<Vec<_>>()
        };
        assert_eq!(probed(Some(true)), ["bounded"]);
        assert_eq!(probed(Some(false)), ["unbounded"]);
        assert!(probed(None).is_empty());
        let mut value = serde_json::to_value(run()).unwrap();
        value.as_object_mut().unwrap().remove("model_probed");
        let old: ScheduledRun = serde_json::from_value(value).unwrap();
        assert_eq!(old.model_probed, None);
    }

    /// A run's deadline reaches its agent's environment, and a run with
    /// none sets nothing (WO-051).
    #[test]
    fn a_runs_deadline_is_in_its_agents_environment() {
        let run = |deadline| ScheduledRun { deadline, ..run() };
        let named = |env: &[(&str, String)]| {
            env.iter()
                .find(|(name, _)| *name == "HATCHLING_RUN_DEADLINE")
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            named(&run(Some(1_800_000_000)).env()),
            Some(String::from("1800000000"))
        );
        assert_eq!(named(&run(None).env()), None);
        let budget = |token_budget| ScheduledRun {
            token_budget,
            ..run(None)
        };
        let told = |env: &[(&str, String)]| {
            env.iter()
                .find(|(name, _)| *name == "HATCHLING_RUN_TOKEN_BUDGET")
                .map(|(_, value)| value.clone())
        };
        assert_eq!(
            told(&budget(Some(200_000)).env()),
            Some(String::from("200000"))
        );
        assert_eq!(told(&budget(None).env()), None);
    }

    /// What a cached token counts reaches the agent's environment when it's
    /// less than the whole, and a run from before that was said counts it in
    /// full (#1583).
    #[test]
    fn a_cached_tokens_share_is_in_its_agents_environment() {
        let told = |percent: u64| {
            ScheduledRun {
                cached_share: percent.try_into().unwrap(),
                ..run()
            }
            .env()
            .into_iter()
            .filter(|(name, _)| *name == "HATCHLING_RUN_CACHED_SHARE")
            .map(|(_, value)| value)
            .collect::<Vec<_>>()
        };
        assert_eq!(told(3), ["3"]);
        assert_eq!(told(99), ["99"]);
        assert!(told(100).is_empty());
        let mut kept = serde_json::to_value(ScheduledRun {
            cached_share: 3.try_into().unwrap(),
            ..run()
        })
        .unwrap();
        assert_eq!(kept.get("cached_share"), Some(&serde_json::json!(3)));
        let fields = kept.as_object_mut().unwrap();
        fields.remove("cached_share");
        let old: ScheduledRun = serde_json::from_value(kept.clone()).unwrap();
        assert_eq!(old.cached_share, hatchling_core::CachedShare::FULL);
        for wrong in [0, 101] {
            let fields = kept.as_object_mut().unwrap();
            fields.insert(String::from("cached_share"), wrong.into());
            assert!(
                serde_json::from_value::<ScheduledRun>(kept.clone()).is_err(),
                "{wrong}"
            );
        }
    }
}

#[cfg(test)]
mod harness_cell_tests {
    use super::*;

    /// A scratch directory, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "hatchling-harness-cell-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            for sub in ["code", "work", "scratch", "root"] {
                std::fs::create_dir_all(dir.join(sub)).unwrap();
            }
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A skill cell running this test binary, and its harness twin.
    fn cells(scratch: &Scratch) -> (CellConfig, CellConfig) {
        let mut skill = CellConfig::skill("harness").unwrap();
        skill.agent_bin = std::env::current_exe().unwrap();
        skill.skill_code = Some(scratch.0.join("code"));
        let mut harness = skill.clone();
        harness.harness = Some(HarnessDirs {
            work: scratch.0.join("work"),
            scratch: scratch.0.join("scratch"),
            args: vec![String::from("-p"), String::from("Go.")],
            network: None,
        });
        (skill, harness)
    }

    /// The harness twin with a network.
    fn networked(harness: &CellConfig) -> CellConfig {
        let mut networked = harness.clone();
        if let Some(dirs) = networked.harness.as_mut() {
            dirs.network = Some(HarnessNetwork {
                relay: 8787,
                handoff: PathBuf::from("/run/handoff"),
                tools: vec![(PathBuf::from("/bin/sh"), String::from("bin/sh"))],
                env: vec![(String::from("CLI_KEY"), String::from("surrogate"))],
            });
        }
        networked
    }

    #[test]
    fn only_a_networked_harness_cell_has_the_cli_filter_its_relay_and_its_tools() {
        let scratch = Scratch::new("network");
        let (skill, harness) = cells(&scratch);
        let networked = networked(&harness);
        assert_eq!(cell_filter(&networked), Filter::Cli);
        assert!(harness_network(&skill).is_none());
        assert!(harness_network(&harness).is_none());
        assert_eq!(
            harness_network(&networked).map(|network| network.relay),
            Some(8787)
        );
        let spec = cell_spec(&networked, LogLevel::Error);
        assert_eq!(spec.relay, Some(8787));
        assert_eq!(
            spec.tools,
            [Tool {
                source: PathBuf::from("/bin/sh"),
                name: String::from("bin/sh"),
            }]
        );
        assert!(
            spec.env
                .contains(&(String::from("CLI_KEY"), String::from("surrogate")))
        );
        let plain = cell_spec(&harness, LogLevel::Error);
        assert_eq!(plain.relay, None);
        assert!(plain.tools.is_empty());
        assert!(!plain.env.iter().any(|(key, _)| key == "CLI_KEY"));
    }

    #[test]
    fn a_harness_cell_starts_in_its_work_tree_and_every_other_cell_at_the_root() {
        let scratch = Scratch::new("workdir");
        let (skill, harness) = cells(&scratch);
        assert_eq!(cell_workdir(&harness), Some("/work"));
        assert_eq!(cell_workdir(&skill), None);
        assert_eq!(cell_workdir(&CellConfig::skill("agent").unwrap()), None);
    }

    #[test]
    fn only_a_harness_cell_runs_under_the_work_tree_filter() {
        let scratch = Scratch::new("profile");
        let (skill, harness) = cells(&scratch);
        assert_eq!(cell_filter(&harness), Filter::WorkTree);
        assert_eq!(cell_filter(&skill), Filter::Program);
        assert_eq!(
            cell_filter(&CellConfig::skill("agent").unwrap()),
            Filter::Program
        );
    }

    #[test]
    fn a_harness_cell_writes_only_its_work_tree_and_scratch() {
        let scratch = Scratch::new("plan");
        let (skill, harness) = cells(&scratch);
        let writable = |config: &CellConfig| -> Vec<(String, PathBuf)> {
            cell_exposures(config)
                .into_iter()
                .filter(|exposure| exposure.writable)
                .map(|exposure| (exposure.name, exposure.source))
                .collect()
        };
        assert_eq!(
            writable(&harness),
            [
                (String::from("work"), scratch.0.join("work")),
                (String::from("scratch"), scratch.0.join("scratch"))
            ]
        );
        assert!(writable(&skill).is_empty(), "no other cell writes anywhere");
        let names = |config: &CellConfig| -> Vec<String> {
            cell_exposures(config)
                .into_iter()
                .map(|exposure| exposure.name)
                .collect()
        };
        assert_eq!(names(&skill), ["skill"]);
        assert_eq!(names(&harness), ["skill", "work", "scratch"]);
        assert!(cell_exposures(&CellConfig::skill("agent").unwrap()).is_empty());
        let spec = cell_spec(&harness, LogLevel::Error);
        assert_eq!(spec.workdir.as_deref(), Some("/work"));
        assert_eq!(spec.filter, Filter::WorkTree);
        assert_eq!(spec.endpoint, None, "a harness cell has no socket");
    }

    #[test]
    fn a_harness_cell_lives_in_scratch_and_runs_with_its_arguments() {
        let scratch = Scratch::new("env");
        let (_, harness) = cells(&scratch);
        let (argv, env) = program_env(&harness, LogLevel::Error);
        assert_eq!(argv, ["/agent", "-p", "Go."]);
        let keys: Vec<&str> = env.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(
            keys,
            ["HATCHLING_CELL_ID", "HATCHLING_LOG_LEVEL", "HOME", "TMPDIR"]
        );
        assert!(
            env.iter()
                .filter(|(key, _)| key == "HOME" || key == "TMPDIR")
                .all(|(_, value)| value == "/scratch")
        );
    }

    /// the vault and its key are never where the agent cell can
    /// see them; a directory beside the socket's is not inside it.
    #[test]
    fn the_vault_is_refused_inside_the_directory_the_cell_mounts() {
        let mut cell = CellConfig::skill("cell-a").unwrap();
        cell.socket_dir = PathBuf::from("/run/hatchling");
        let vault = |root: &str, key: &str| crate::VaultConfig {
            root: PathBuf::from(root),
            key_file: PathBuf::from(key),
        };
        let refused = |result: Result<(), Error>| match result {
            Err(Error::InvalidConfig { key, reason }) if reason.contains("/run/hatchling") => key,
            other => unreachable!("not refused: {other:?}"),
        };
        assert_eq!(
            refused(cell.refuse_vault_in_view(&vault("/run/hatchling/vault", "/srv/key/key"))),
            "HATCHLING_VAULT_DIR"
        );
        assert_eq!(
            refused(cell.refuse_vault_in_view(&vault("/srv/vault", "/run/hatchling/key"))),
            "HATCHLING_VAULT_KEY_FILE"
        );
        cell.refuse_vault_in_view(&vault("/srv/vault", "/srv/vault.key/key"))
            .unwrap();
        cell.refuse_vault_in_view(&vault("/run/hatchling-vault", "/run/hatchling-key/key"))
            .unwrap();
    }
}
