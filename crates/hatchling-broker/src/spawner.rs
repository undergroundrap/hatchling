//! The spawner (WO-017, step 3): the process that starts every cell's
//! helper, and the one that will keep the privilege to once the broker
//! drops it.
//!
//! [`start`] runs in the broker's start, after the egress authority's,
//! while the broker still has one thread. It starts the broker's own binary
//! again as `spawner`, joined to the broker by a socket pair that carries
//! only connections, as the authority's does: for each helper, the broker
//! makes a socket pair and sends the spawner one end.
//!
//! On a connection the broker asks one thing:
//! - **A helper** (`agent-run`, `skill-cell`, `browser-cell`, `speech-cell`), with its
//!   cell spec, its run's private directory, and its three stdio
//!   descriptors ([`Spawner::helper`]). The spawner holds the spec to its
//!   own policy ([`Policy`]) before anything else, writes it to the run's
//!   directory as the helper's spec file, starts the helper on those
//!   descriptors, and says its pid. It reports how the helper ended, and
//!   kills it when the broker asks, or goes.
//! - **A change to a harness's work trees** (`harness-tree` give or
//!   reclaim): the spawner runs it, its id maps included, and says how it
//!   went ([`Spawner::trees`]).
//! - **The room disk** (0.9): create, open, close, status or wipe, by name
//!   alone ([`crate::room_disk`], [`Spawner::room_disk`]). Where it is, how
//!   large, and what runs are the spawner's own settings. It's there only
//!   when the spawner runs as root with a vault keeper, and the spawner
//!   closes it when the broker goes.
//!
//! **Lifetimes.** A helper watches its parent and ends with it: the
//! spawner, which ends when the broker does (its pair with the broker
//! closes), so a broker that's gone, however it went, takes its helpers
//! and their cells with it, as before. And the broker ends when its
//! spawner does ([`crate::own_processes`], #1239): it can't start
//! another, so the service manager starts both again.
//!
//! **The policy** is the spawner's own: the cell identity, the limits and
//! the group parent it reads from its own configuration, never the
//! broker's word. A spec for another identity, wider limits, a group
//! elsewhere, or a cell with an endpoint (whose socket the spawner would
//! hand to the cell's uid) is refused before any privileged call. Its
//! paths are checked next (slice 1b's second part).
//!
//! The broker still runs as root until slice 3: this slice moves every
//! start behind the spawner first. Served in-process with no spawner
//! running, as with no keeper, the broker starts its helpers itself
//! ([`start_helper`]).

use std::fs::File;
use std::os::fd::{AsFd as _, AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use hatchling_core::framing::{read_frame, read_frame_or_eof, write_frame};
use hatchling_isolation::{
    CellIdentity, Error as IsolationError, Exit, IsolationBackend as _, Mapping, PlatformError,
    Supervised,
};
use serde::{Deserialize, Serialize};

use crate::room_launch::Session;
use crate::room_session::{DiskReply, Kept, Ledger, Limits, Seat, Sessions};

use crate::browser_session::BrowserSettings;
use crate::cell::{CellConfig, CellLimits, Process, SpeechPart, agent_identity};
use crate::harness_tree::TreeOp;
use crate::room_disk::{InboxAnswer, InboxOp, RoomDisk};
use crate::run_launcher::{BROKER_PID_ENV, broker_pid, forget_spec, spec_args};
use crate::speech_cell::speech_program;
use crate::vault_keyring::KeyringConfig;
use crate::{Config, Error, RedactionConfig};

/// The spawner's subcommand: `hatchling-broker spawner`, started only by
/// the broker.
pub const SPAWNER_SUBCOMMAND: &str = "spawner";

/// The spawner's internal command for the trusted room mount helper.
pub const ROOM_MOUNT_SUBCOMMAND: &str = "room-mount-helper";

/// The setting that names the agent's program: one a cell may be given.
const AGENT_BIN: &str = crate::environment::HATCHLING_AGENT_BIN.name;

/// The setting that names the spawner's end of its pair with the broker.
const SPAWNER_FD: &str = crate::environment::HATCHLING_SPAWNER_FD.name;

/// The spawner's end of its pair with the vault keeper (WO-031).
const SPAWNER_KEEPER_FD: &str = crate::environment::HATCHLING_SPAWNER_KEEPER_FD.name;

/// How long a killed helper has to be reaped before its wait gives up.
const REAP_AFTER_KILL: Duration = Duration::from_secs(5);

/// How long the broker waits for the spawner to say a helper started.
const START_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the broker waits for the room disk's op: past the deadlines of
/// the four programs a create runs, one after another.
const ROOM_DISK_TIMEOUT: Duration = Duration::from_secs(1500);

/// How long the broker waits for a change to a harness's trees: past the
/// spawner's own bound on its tree helper.
const TREES_TIMEOUT: Duration =
    Duration::from_secs(crate::harness_tree::HELPER_TIMEOUT.as_secs() + 30);

/// A helper the spawner starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HelperKind {
    /// A scheduled run's, a subagent's or a chat's cell, or the broker's
    /// own agent cell ([`crate::AGENT_RUN_SUBCOMMAND`]).
    AgentRun,
    /// A skill's or a harness's cell
    /// ([`crate::skill_run::SKILL_CELL_SUBCOMMAND`]).
    SkillCell,
    /// A browser's cell ([`crate::browser_cell::BROWSER_CELL_SUBCOMMAND`]).
    BrowserCell,
    /// The cell that hears the owner, or the one that speaks to them
    /// ([`crate::speech_cell::SPEECH_CELL_SUBCOMMAND`]).
    SpeechCell,
}

impl HelperKind {
    /// Its subcommand.
    #[must_use]
    pub const fn subcommand(self) -> &'static str {
        match self {
            Self::AgentRun => crate::AGENT_RUN_SUBCOMMAND,
            Self::SkillCell => crate::skill_run::SKILL_CELL_SUBCOMMAND,
            Self::BrowserCell => crate::browser_cell::BROWSER_CELL_SUBCOMMAND,
            Self::SpeechCell => crate::speech_cell::SPEECH_CELL_SUBCOMMAND,
        }
    }

    /// Whether `config` is a cell this helper starts: what each helper
    /// checks of its own spec, checked first by the spawner.
    pub(crate) const fn starts(self, config: &CellConfig) -> bool {
        // A speech cell is that and nothing else: whatever another kind of
        // cell is given, it isn't.
        if config.is_speech_cell() {
            return matches!(self, Self::SpeechCell)
                && config.skill_code.is_none()
                && config.harness.is_none()
                && config.browser.is_none()
                && config.scheduled.is_none()
                && config.sign_ins_for.is_none()
                && !config.connected;
        }
        match self {
            Self::AgentRun => {
                !config.is_skill_cell()
                    && !config.is_browser_cell()
                    && (config.scheduled.is_some() || config.connected)
            }
            Self::SkillCell => config.skill_code.is_some(),
            Self::BrowserCell => config.browser.is_some(),
            Self::SpeechCell => false,
        }
    }
}

/// Whether anything on the way from `base` down to `path` is a link, as
/// the filesystem has it now. A path not below `base` counts as linked.
fn linked_beneath(base: &Path, path: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(base) else {
        return true;
    };
    let mut walked = base.to_path_buf();
    rest.components().any(|part| {
        walked.push(part);
        std::fs::symlink_metadata(&walked).is_ok_and(|meta| meta.file_type().is_symlink())
    })
}

/// The names the broker's own fresh run directories begin with, in its
/// temp directory: a verified code copy, a harness run's trees, a skill
/// run's directory, and a browser bundle's snapshot.
const RUN_DIRS: [&str; 4] = [
    "hatchling-skill-code-",
    "hatchling-harness-",
    "hatchling-skill-run-",
    "hatchling-staging-",
];

/// The host paths a cell may be given: what the operator configured, and
/// what's inside the broker's own fresh run directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Paths {
    /// Exactly these: the programs, tools and modules the operator
    /// configured.
    exact: std::collections::BTreeSet<PathBuf>,
    /// Anything inside these: directories the operator configured.
    under: Vec<PathBuf>,
    /// The broker's temp directory, where its run directories are made.
    temp: PathBuf,
    /// Who owns the broker's run directories: the broker.
    owner: u32,
    /// The broker's group, which takes a harness's trees back with it.
    group: u32,
}

impl Paths {
    /// Why `path` isn't one a cell may be given, if it isn't.
    ///
    /// Below a configured directory, nothing on the way from it to `path`
    /// is a link. The directory is the operator's, but what's in it may be
    /// the broker's (the scheduler's run root is), and a link the broker
    /// made there would take a cell anywhere it points: the owner's home,
    /// writable. A run directory is a real directory, not a link, owned by
    /// the broker and writable by no one else, and nothing on the way from
    /// it to `path` is a link either. Checked here, before the spawn; a broker that
    /// owns the directory could change it after (the spawner opening
    /// each source itself closes that, when the broker runs as its own
    /// user: WO-017's slice 3).
    fn allow(&self, path: &Path) -> Result<(), String> {
        use std::os::unix::fs::MetadataExt as _;
        let refused = || {
            Err(format!(
                "{} isn't a path a cell may be given",
                path.display()
            ))
        };
        let plain = path.is_absolute()
            && path
                .components()
                .skip(1)
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        if !plain {
            return refused();
        }
        if self.exact.contains(path) {
            return Ok(());
        }
        if let Some(dir) = self.under.iter().find(|dir| path.starts_with(dir)) {
            return if linked_beneath(dir, path) {
                refused()
            } else {
                Ok(())
            };
        }
        let Ok(inside) = path.strip_prefix(&self.temp) else {
            return refused();
        };
        let mut parts = inside.components();
        let Some(std::path::Component::Normal(name)) = parts.next() else {
            return refused();
        };
        let named = name
            .to_str()
            .is_some_and(|name| RUN_DIRS.iter().any(|prefix| name.starts_with(prefix)));
        let run_dir = self.temp.join(name);
        let owned = std::fs::symlink_metadata(&run_dir).is_ok_and(|meta| {
            meta.is_dir() && meta.uid() == self.owner && meta.mode() & 0o022 == 0
        });
        if !named || !owned || linked_beneath(&run_dir, path) {
            return refused();
        }
        Ok(())
    }

    /// `path` beneath the broker's temp directory, when it is in one of
    /// the broker's harness run directories: plain, and in a directory
    /// named as one, owned by the broker and writable by no one else.
    /// What may be under it is checked as the tree is opened
    /// ([`TreeOp::apply`]).
    fn harness_tree(&self, path: &Path) -> Result<PathBuf, String> {
        use std::os::unix::fs::MetadataExt as _;
        let refused = || format!("{} isn't a harness's tree", path.display());
        let inside = path.strip_prefix(&self.temp).map_err(|_| refused())?;
        let mut parts = inside.components();
        let Some(std::path::Component::Normal(name)) = parts.next() else {
            return Err(refused());
        };
        let named = name
            .to_str()
            .is_some_and(|name| name.starts_with("hatchling-harness-"));
        let plain = parts.all(|part| matches!(part, std::path::Component::Normal(_)));
        let owned = std::fs::symlink_metadata(self.temp.join(name)).is_ok_and(|meta| {
            meta.is_dir() && meta.uid() == self.owner && meta.mode() & 0o022 == 0
        });
        if named && plain && owned && inside.components().count() > 1 {
            Ok(inside.to_path_buf())
        } else {
            Err(refused())
        }
    }
}

/// Every host path `config` would give its cell.
fn host_paths(config: &CellConfig) -> Vec<PathBuf> {
    let mut paths = vec![config.agent_bin.clone()];
    paths.extend(config.skill_code.clone());
    paths.extend(config.speech.as_ref().map(|part| part.models.clone()));
    if let Some(harness) = &config.harness {
        paths.extend([harness.work.clone(), harness.scratch.clone()]);
        if let Some(network) = &harness.network {
            paths.push(network.handoff.clone());
            paths.extend(network.tools.iter().map(|(source, _)| source.clone()));
        }
    }
    if let Some(browser) = &config.browser {
        paths.extend([
            browser.browser_dir.clone(),
            browser.browser(),
            browser.handoff.clone(),
        ]);
        paths.extend(browser.fonts.clone());
        paths.extend(browser.nss.iter().cloned());
    }
    paths
}

/// Every host path in `config` a helper binds or runs, to be changed in
/// place: what [`host_paths`] lists.
fn host_paths_mut(config: &mut CellConfig) -> Vec<&mut PathBuf> {
    let mut paths = vec![&mut config.agent_bin];
    paths.extend(config.skill_code.as_mut());
    paths.extend(config.speech.as_mut().map(|part| &mut part.models));
    if let Some(harness) = &mut config.harness {
        paths.extend([&mut harness.work, &mut harness.scratch]);
        if let Some(network) = &mut harness.network {
            paths.push(&mut network.handoff);
            paths.extend(network.tools.iter_mut().map(|(source, _)| source));
        }
    }
    if let Some(browser) = &mut config.browser {
        paths.extend([&mut browser.browser_dir, &mut browser.handoff]);
        paths.extend(browser.fonts.as_mut());
        paths.extend(browser.nss.iter_mut());
    }
    paths
}

/// `path` as it resolves now, links and all; one not made yet, by its
/// directory's resolution and its name.
fn resolved(path: &Path) -> Result<PathBuf, String> {
    match std::fs::canonicalize(path) {
        Ok(found) => Ok(found),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => path
            .parent()
            .zip(path.file_name())
            .and_then(|(dir, name)| std::fs::canonicalize(dir).ok().map(|dir| dir.join(name)))
            .ok_or_else(|| format!("{} can't be resolved: {err}", path.display())),
        Err(err) => Err(format!("{} can't be resolved: {err}", path.display())),
    }
}

/// Rewrites every host path in `config` as it resolves now, and marks it
/// resolved: the policy then checks where each path leads, not what it's
/// called, and the helper makes the cell only if each still leads there
/// ([`hatchling_isolation::CellSpec::resolved`]). A link the broker made,
/// to the owner's home say, is checked as the home it leads to.
fn resolve_paths(config: &mut CellConfig) -> Result<(), String> {
    for path in host_paths_mut(config) {
        *path = resolved(path)?;
    }
    config.resolved = true;
    Ok(())
}

/// What the spawner holds every cell spec to: its own configuration's
/// cell, never the broker's word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Who a skill or browser cell runs as.
    skill: RunsAs,
    /// Who a run cell, or the broker's own agent cell, runs as: the
    /// agent's identity, which the configuration may set apart from a
    /// skill cell's.
    agent: RunsAs,
    /// Every cell's limits, but a browser's and a speech cell's.
    limits: CellLimits,
    /// The delegated group a cell's group is made in, if any.
    cgroup: Option<PathBuf>,
    /// The host paths a cell may be given.
    paths: Paths,
    /// The agent's program (`HATCHLING_AGENT_BIN`, resolved): the only one
    /// a run cell runs: a program of the broker's own choosing in its place
    /// would act with the run's grants. None configured, none runs.
    agent_program: Option<PathBuf>,
    /// The speech program (`HATCHLING_SPEECH`, resolved), the only one a
    /// speech cell runs, and the only models it's given. No other cell may be
    /// given either.
    speech_program: Option<PathBuf>,
    speech_models: PathBuf,
    /// Where approved deliveries are written, if anywhere: the owner's
    /// workspace.
    workspace: Option<PathBuf>,
    /// The broker's owner, who is given every delivery.
    owner: u32,
    /// The room disk, when this spawner keeps one: as root, with a vault
    /// keeper (0.9).
    room: Option<RoomDisk>,
}

/// Who a cell runs as, and the broker's uid as the cell sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunsAs {
    identity: CellIdentity,
    broker_in_cell: u32,
}

impl Policy {
    /// The policy of `reference`, a skill cell built from the
    /// configuration, with run cells as `agent`, giving cells only
    /// `paths`.
    fn of(
        reference: &CellConfig,
        (identity, broker_in_cell): (CellIdentity, u32),
        paths: Paths,
        room: Option<RoomDisk>,
    ) -> Self {
        Self {
            skill: RunsAs {
                identity: reference.identity(),
                broker_in_cell: reference.broker_uid_in_cell,
            },
            agent: RunsAs {
                identity,
                broker_in_cell,
            },
            limits: reference.limits,
            cgroup: reference.cgroup.clone(),
            paths,
            agent_program: None,
            speech_program: None,
            speech_models: crate::speech_cell::models().to_path_buf(),
            workspace: None,
            owner: crate::owner::recorded(),
            room,
        }
    }

    /// The policy the environment configures: its cell, and the paths
    /// its configuration names (the agent binary, the scheduler's run
    /// directories, the browser's controller, fonts and NSS modules). A
    /// harness's tools aren't among them: its cell is given copies, in the
    /// broker's own run directories, of the programs it pinned.
    ///
    /// # Errors
    ///
    /// As [`CellConfig::skill`], [`crate::Config::from_env`] and the
    /// browser's settings.
    fn from_env() -> Result<Self, Error> {
        // Run as root, the broker drops to its own user once it has
        // started this spawner (WO-017): its run directories are that
        // user's.
        let broker = crate::broker_user::broker_user()?
            .unwrap_or_else(|| (hatchling_sys::euid(), hatchling_sys::egid()));
        Self::parse(
            &|key| crate::cell::env_value(std::env::var(key)),
            std::env::temp_dir(),
            broker,
        )
    }

    /// The policy `get` configures, with the broker's run directories in
    /// `temp`, owned by the broker's user and group, `broker`.
    ///
    /// # Errors
    ///
    /// As [`Policy::from_env`].
    fn parse(
        get: &impl Fn(&str) -> Option<String>,
        temp: PathBuf,
        (owner, group): (u32, u32),
    ) -> Result<Self, Error> {
        let reference = CellConfig::skill_with("spawner-policy", get)?;
        let agent = agent_identity(get)?;
        let config = Config::parse(get)?;
        // The room disk's settings are checked wherever it runs. It's kept
        // only by a spawner run as root, and then apart from everything
        // else Hatchling keeps.
        let room = RoomDisk::parse(get)?;
        let room = (hatchling_sys::euid() == 0).then_some(room);
        if let Some(room) = &room {
            let redaction = config
                .channel_ingress
                .as_ref()
                .map(|_| RedactionConfig::parse(&config, get))
                .transpose()?;
            let keyring = KeyringConfig::parse(get)?;
            let apart = crate::room_disk::kept_apart(&config, redaction.as_ref(), &keyring);
            crate::room_disk::check_apart(room.dir(), &apart).map_err(|reason| {
                Error::InvalidConfig {
                    key: "HATCHLING_ROOM_DISK_DIR",
                    reason,
                }
            })?;
        }
        let mut exact = std::collections::BTreeSet::new();
        let mut under = Vec::new();
        let agent_program = get(AGENT_BIN).map(PathBuf::from);
        exact.extend(agent_program.clone());
        if config.scheduler.enabled() {
            under.push(config.scheduler.run_root());
        }
        if let Some(browser) = BrowserSettings::parse(get)? {
            exact.insert(browser.controller().to_path_buf());
            under.extend(browser.fonts().map(Path::to_path_buf));
            exact.extend(crate::browser_session::host_nss_modules());
        }
        // As they resolve: the paths checked against them are resolved
        // too. One that doesn't resolve yet is taken as configured.
        let resolve = |path: PathBuf| resolved(&path).unwrap_or(path);
        let paths = Paths {
            exact: exact.into_iter().map(resolve).collect(),
            under: under.into_iter().map(resolve).collect(),
            temp: resolve(temp),
            owner,
            group,
        };
        Ok(Self {
            agent_program: agent_program.map(resolve),
            speech_program: speech_program(get)?.map(resolve),
            workspace: config.artifacts.workspace,
            owner: crate::owner::owner()?,
            ..Self::of(&reference, agent, paths, room)
        })
    }

    /// Whether `helper` may start `config`: why not, if it may not.
    fn check(&self, helper: HelperKind, config: &CellConfig) -> Result<(), String> {
        if !helper.starts(config) {
            return Err(format!("not a cell {} starts", helper.subcommand()));
        }
        let runs_as = if helper == HelperKind::AgentRun {
            self.agent
        } else {
            self.skill
        };
        if config.identity() != runs_as.identity {
            return Err(String::from("its identity isn't the configured cell's"));
        }
        if config.broker_uid_in_cell != runs_as.broker_in_cell {
            return Err(String::from("its broker isn't the configured cell's"));
        }
        if helper == HelperKind::AgentRun && self.agent_program.as_ref() != Some(&config.agent_bin)
        {
            return Err(String::from("its program isn't the configured agent's"));
        }
        if !config.is_skill_cell() && !config.is_speech_cell() && !config.connected {
            return Err(String::from("a cell with an endpoint"));
        }
        if config.sign_ins_for.is_some() && helper != HelperKind::BrowserCell {
            return Err(String::from("sign-ins for a cell that isn't a browser"));
        }
        let limits = match (helper, &config.speech) {
            (HelperKind::BrowserCell, _) => crate::browser_session::browser_limits(),
            (_, Some(part)) => crate::speech_cell::speech_limits(part),
            _ => self.limits,
        };
        if config.limits != limits {
            return Err(String::from("its limits aren't the configured ones"));
        }
        // The cell's group is the spawner's to make, in the delegated one.
        match (&self.cgroup, &config.cgroup) {
            (Some(parent), Some(group)) if group == parent => {}
            (None, None) if !matches!(helper, HelperKind::BrowserCell | HelperKind::SpeechCell) => {
            }
            _ => return Err(String::from("its group isn't the delegated group")),
        }
        if let Some(part) = &config.speech {
            return self.speech(&config.agent_bin, part);
        }
        host_paths(config)
            .iter()
            .try_for_each(|path| self.paths.allow(path))
    }

    /// Whether a speech cell may run `program` on `part`: why not, if not.
    fn speech(&self, program: &Path, part: &SpeechPart) -> Result<(), String> {
        if self.speech_program.as_deref() != Some(program) {
            return Err(String::from("its program isn't the configured speech one"));
        }
        if resolved(&self.speech_models).as_deref() != Ok(part.models.as_path()) {
            return Err(String::from("its models aren't the ones voice on gets"));
        }
        if let Some(voice) = &part.voice {
            if !crate::speech_files::voices().any(|one| one == voice) {
                return Err(String::from("its voice isn't one voice on gets"));
            }
        }
        Ok(())
    }
}

/// What the broker asks on a connection.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    /// Start `helper` for the spec in the next `size` bytes, sent in
    /// frames: one that holds a long chat is larger than a frame. Its
    /// stdin, stdout and stderr follow, as three descriptors.
    Helper { helper: HelperKind, size: usize },
    /// Kill the helper this connection started.
    Kill,
    /// Write the next `size` bytes, an approved delivery sent in frames,
    /// into the workspace as a new file `name`, for the owner.
    Deliver { name: String, size: usize },
    /// Give a harness's work trees to its cell's identity, take them back,
    /// or empty them: on the owner's subordinate ids, or, `direct`, on the cell's
    /// own.
    Trees {
        op: TreeOp,
        dirs: Vec<PathBuf>,
        principal: u32,
        group: u32,
        direct: bool,
    },
    /// The room disk's `op`, by name alone (0.9).
    RoomDisk { op: crate::room_disk::RoomDiskOp },
    /// Check admission using only the spawner's installed room sources.
    RoomMount,
    /// Run a command as a job in the installed Room, after admission.
    RoomRun { run: RoomRun },
    /// Run the script an owner approved as a job, alone in a Room started
    /// for it (WO-079). The command is the spawner's own
    /// ([`crate::room_job::approved_run`]): the script's bytes are all the
    /// broker says of it.
    RoomScript {
        job: JobId,
        #[serde(with = "hatchling_core::room::b64")]
        script: Vec<u8>,
    },
    /// Say how a Room job is, waiting up to `wait_secs` for it to end.
    RoomJob { job: JobId, wait_secs: u32 },
    /// Stop a Room job, and say how it came out.
    RoomStop { job: JobId },
    /// Hand back a kept piece of what a Room job that is over wrote.
    RoomOutput {
        job: JobId,
        stream: Stream,
        end: End,
    },
    /// Hand back a page of a file in the installed Room: its lines from
    /// line `from`, at most `lines` of them.
    RoomPage { path: String, from: u64, lines: u32 },
    /// Search the files of the installed Room.
    RoomSearch { search: RoomSearch },
    /// Change a file of the installed Room: write it whole, or replace
    /// one exact piece of its text.
    RoomChange { change: RoomChange },
    /// Put the next `size` bytes, sent in frames, in the Room's inbox as a
    /// new file named for `stem` (WO-041).
    RoomInboxPut { stem: String, size: usize },
    /// Say what files the Room's inbox holds (WO-041).
    RoomInboxList,
    /// Take the file `name` out of the Room's inbox (WO-041).
    RoomInboxRemove { name: String },
    /// Do `op` on the Room's skills (WO-046).
    RoomSkills { op: SkillsRequest },
    /// Hand back the whole of the file at `path` in the Room's workspace,
    /// for it to be handed to the owner (WO-041).
    RoomTake { path: String },
    /// Hand back what the folder at `path` in the Room's workspace holds,
    /// for it to be handed to the owner (WO-043).
    RoomList { path: String },
}

/// What is asked of the Room's skills (WO-046).
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
enum SkillsRequest {
    /// Say what skills the Room holds.
    Held,
    /// Put the skill `name`, at `digest`: its files' paths and sizes, in
    /// order; their bytes follow, in frames.
    Put {
        name: String,
        digest: String,
        files: Vec<(String, usize)>,
    },
    /// Take the skill `name` out.
    Remove { name: String },
}

/// What the spawner answers.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case", deny_unknown_fields)]
enum Reply {
    /// The helper started, as `pid`, and its cell is in the cgroup `group`
    /// when it's in one: for the broker to read what the kernel counts there.
    Started { pid: i32, group: Option<PathBuf> },
    /// The helper ended, with this raw wait status.
    Exited { status: i32 },
    /// Refused, or failed, and why.
    Refused { reason: String },
    /// The trees were changed, or the room disk's op done.
    Done,
    /// How the room disk is.
    RoomDisk {
        status: crate::room_disk::RoomDiskStatus,
    },
    /// A Room job, as it is. `started` when this request started it.
    RoomJob { started: bool, job: RoomJob },
    /// A kept piece of what a Room job wrote.
    RoomOutput {
        #[serde(with = "hatchling_core::room::b64")]
        bytes: Vec<u8>,
    },
    /// A page of a file in the Room.
    RoomPage { page: Page },
    /// What a search of the Room's files found.
    RoomFound { found: Found },
    /// What a change to a file of the Room came to.
    RoomChanged { changed: RoomChanged },
    /// A file was put in the Room's inbox, and this is its name.
    RoomPlaced { name: String },
    /// The files the Room's inbox holds, by number.
    RoomInbox {
        files: Vec<crate::room_disk::InboxEntry>,
    },
    /// The skills the Room holds (WO-046).
    RoomSkills {
        held: Vec<crate::room_disk::HeldSkillEntry>,
    },
    /// The file asked for was read whole: its `size` bytes follow, in
    /// frames.
    RoomTook { size: usize },
    /// The folder asked for was listed whole: its listing follows, as
    /// `size` bytes of JSON, in frames.
    RoomListed { size: usize },
}

pub use crate::room_session::{Change as RoomChange, Changed as RoomChanged, Search as RoomSearch};
use hatchling_core::room::{Entry, LIST_FOLDER_NAMES, LIST_PAGE, Listed, Took, check_entries};

/// What a folder in the Room holds, put together from its pages (WO-043).
///
/// It is the Room's word for it, held to its names being names, in the
/// order of their bytes, no more than a folder listed may hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listing {
    /// The folder's inode number.
    pub ino: u64,
    /// When the folder last changed, in nanoseconds since the epoch.
    pub changed: u64,
    /// Its names, each with what it is.
    pub entries: Vec<Entry>,
}

impl Listing {
    /// Whether this can be what a folder holds: no more names than one
    /// listed may hold, each a name, in order, each with an inode or a
    /// length only where one is said.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    pub fn check(&self) -> Result<(), &'static str> {
        let most = usize::try_from(LIST_FOLDER_NAMES).unwrap_or(usize::MAX);
        if self.entries.len() > most {
            return Err("a folder is said to hold more names than one listed may");
        }
        check_entries(&self.entries, b"")
    }
}
pub use hatchling_core::room::{Edited, Found, Page, Wrote};

pub use crate::room_job::{
    Captured, End, Ended, JOB_CEILING_SECS, JOB_DEFAULT_SECS, JobId, RoomJob, RoomJobAnswer,
    RoomJobState, RoomJobStopped, RoomRun, STDIN_BYTES, Stream,
};

/// The broker's end of the spawner.
#[derive(Debug)]
pub struct Spawner {
    /// Carries the connections' ends, one at a time.
    control: Mutex<UnixStream>,
    /// Whether it hands cells' vault channels to the keeper (WO-031).
    vaults: bool,
    /// Set once a connection couldn't be handed over: none is again.
    lost: AtomicBool,
    /// Kept so the spawner isn't left a zombie; it leaves when the
    /// broker does.
    _child: Option<Child>,
    /// The spawner this broker started, watched (#1239).
    ///
    /// None for one a test plays.
    watch: Option<Arc<hatchling_sys::ChildWatch>>,
}

/// The broker's spawner, once started.
static SPAWNER: OnceLock<Spawner> = OnceLock::new();

/// The spawner this broker started, if it started one.
pub(crate) fn spawner() -> Option<&'static Spawner> {
    #[cfg(test)]
    if let Some(stand_in) = tests::STAND_IN.get() {
        return Some(stand_in);
    }
    SPAWNER.get()
}

/// Starts the spawner.
///
/// Call it while the broker has one thread: the spawner's end of its
/// pair is the descriptor its exec keeps.
///
/// # Errors
///
/// As [`Spawner::start_with`], and [`Error::Spawner`] when the broker's
/// binary can't be found or a spawner is already running.
pub fn start(keeper: UnixStream) -> Result<(), Error> {
    let program = std::env::current_exe().map_err(|e| Error::Spawner {
        reason: format!("cannot locate the broker binary: {e}"),
    })?;
    let spawner = Spawner::start_with(Command::new(program), Some(&keeper))?;
    drop(keeper);
    install(spawner)
}

/// How long a spawner that still runs is watched before it's said to.
///
/// One that's killed closes its connections a moment before it reads as
/// ended, so a run can fail of its end first (#1239).
const LAST_MOMENTS: Duration = Duration::from_millis(250);

/// Whether the broker's spawner has ended (#1239), as [`Spawner::ended`].
///
/// No cell starts again until the broker does.
#[must_use]
pub fn ended() -> bool {
    spawner().is_some_and(Spawner::ended)
}

/// Makes `spawner` the one this broker starts its cells through: once, as
/// [`start`] does, and for a test's own process, which has no broker binary
/// to start.
///
/// # Errors
///
/// [`Error::Spawner`] when a spawner is already running.
pub fn install(spawner: Spawner) -> Result<(), Error> {
    SPAWNER.set(spawner).map_err(|_| Error::Spawner {
        reason: String::from("a spawner is already running"),
    })
}

/// [`install`], for a test's own process whose spawner has a Room: whether
/// that can start here is looked at too, as a broker does when it starts.
///
/// # Errors
///
/// As [`install`].
pub fn install_with_a_room(spawner: Spawner) -> Result<&'static Spawner, Error> {
    crate::room_launch::remember_start(crate::room_launch::missing_here(true));
    install(spawner)?;
    SPAWNER.get().ok_or_else(|| Error::Spawner {
        reason: String::from("no spawner is running"),
    })
}

impl Spawner {
    /// Starts the spawner as `program`, the broker's binary with its
    /// environment, given its subcommand and its end of a new pair, and
    /// `keeper`, its end of a pair with the vault keeper, when there is
    /// one: on it, it hands the keeper each cell's vault channel (WO-031).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Spawner`] when it can't be started.
    pub fn start_with(mut program: Command, keeper: Option<&UnixStream>) -> Result<Self, Error> {
        let failed = |reason: String| Error::Spawner { reason };
        // The spawner makes the cells, as this process's ids: recorded,
        // so each cell's identity stays the spawner's whatever this
        // process runs as later (WO-017).
        hatchling_isolation::linux::spawns_as(hatchling_sys::euid(), hatchling_sys::egid())
            .map_err(|e| failed(format!("cannot record who makes the cells: {e}")))?;
        let (ours, theirs) =
            UnixStream::pair().map_err(|e| failed(format!("cannot make the socket pair: {e}")))?;
        hatchling_sys::keep_across_exec(theirs.as_fd())
            .map_err(|e| failed(format!("cannot hand the spawner its socket: {e}")))?;
        if let Some(keeper) = keeper {
            hatchling_sys::keep_across_exec(keeper.as_fd())
                .map_err(|e| failed(format!("cannot hand the spawner the keeper's: {e}")))?;
            program.env(SPAWNER_KEEPER_FD, keeper.as_raw_fd().to_string());
        }
        let child = program
            .arg(SPAWNER_SUBCOMMAND)
            .env(SPAWNER_FD, theirs.as_raw_fd().to_string())
            .spawn()
            .map_err(|e| failed(format!("cannot start: {e}")))?;
        drop(theirs);
        let watch = hatchling_sys::watch_child(child.id())
            .map_err(|e| failed(format!("cannot watch it: {e}")))?;
        Ok(Self {
            vaults: keeper.is_some(),
            _child: Some(child),
            watch: Some(Arc::new(watch)),
            ..Self::over(ours)
        })
    }

    /// Whether this spawner has ended (#1239), or is ending since it
    /// couldn't be reached: one a test plays never ends of itself.
    ///
    /// Asked once a run has failed: it takes [`LAST_MOMENTS`] to say one
    /// still runs.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
            || self
                .watch
                .as_deref()
                .is_some_and(|watch| watch.ended_within(LAST_MOMENTS))
    }

    /// What tells when this spawner ends; none, for one a test plays.
    #[must_use]
    pub const fn watch(&self) -> Option<&Arc<hatchling_sys::ChildWatch>> {
        self.watch.as_ref()
    }

    /// Whether it hands cells' vault channels to the keeper (WO-031): only
    /// then is a cell given one.
    #[must_use]
    pub const fn hands_vaults(&self) -> bool {
        self.vaults
    }

    /// [`Spawner::over`], handing cells' vault channels to a keeper: for
    /// a test's own process, as [`install`] is, which plays the spawner on
    /// `control`'s other end.
    #[must_use]
    pub fn handing_vaults(control: UnixStream) -> Self {
        Self {
            vaults: true,
            ..Self::over(control)
        }
    }

    /// The broker's end, `control`, of a spawner already running.
    #[must_use]
    pub const fn over(control: UnixStream) -> Self {
        Self {
            control: Mutex::new(control),
            vaults: false,
            lost: AtomicBool::new(false),
            _child: None,
            watch: None,
        }
    }

    /// [`Self::connect`], each answer on it waited for at most `wait`:
    /// past it, the spawner is taken to be stuck.
    fn connect_within(&self, wait: Duration) -> Result<UnixStream, String> {
        let stream = self.connect().map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(wait))
            .map_err(|error| format!("cannot bound the spawner's answer: {error}"))?;
        Ok(stream)
    }

    /// A new connection to the spawner, served on a thread of its own.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Spawner`] when it can't be made or handed over.
    fn connect(&self) -> Result<UnixStream, Error> {
        let (ours, theirs) = UnixStream::pair().map_err(gone)?;
        let control = self.control.lock().map_err(|_| Error::Spawner {
            reason: String::from("an earlier connection to it panicked"),
        })?;
        if self.lost.load(Ordering::SeqCst) {
            return Err(Error::Spawner {
                reason: String::from("lost: a connection couldn't be handed over"),
            });
        }
        let sent = hatchling_sys::net::send_fd(control.as_fd(), theirs.as_fd());
        if let Err(error) = sent {
            self.lost.store(true, Ordering::SeqCst);
            // It may still run, but nothing reaches it again: closed, it
            // ends as when the broker goes, and the broker ends with it,
            // to be started again (#1239).
            let _ = control.shutdown(std::net::Shutdown::Both);
            return Err(gone(error));
        }
        drop(control);
        drop(theirs);
        Ok(ours)
    }

    /// Starts `helper` for `spec`, on `stdio` (its stdin, stdout and
    /// stderr): the spawner checks the spec, and the helper it starts, in a
    /// directory of the spawner's own, is supervised over the connection.
    ///
    /// # Errors
    ///
    /// Why it wasn't started: the spawner refused the spec, or can't be
    /// reached.
    pub fn helper(
        &self,
        helper: HelperKind,
        spec: &str,
        stdio: [OwnedFd; 3],
    ) -> Result<SpawnedProcess, String> {
        if spec.len() > MAX_SPEC_BYTES {
            return Err(spec_too_large());
        }
        let stream = self.connect().map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(START_TIMEOUT))
            .and_then(|()| stream.set_write_timeout(Some(START_TIMEOUT)))
            .map_err(|error| format!("cannot bound the spawner's answer: {error}"))?;
        let request = Request::Helper {
            helper,
            size: spec.len(),
        };
        send(&stream, &request).map_err(|error| error.to_string())?;
        for chunk in spec.as_bytes().chunks(DELIVERY_CHUNK) {
            write_frame(&stream, chunk).map_err(|error| gone(error).to_string())?;
        }
        for fd in &stdio {
            hatchling_sys::net::send_fd(stream.as_fd(), fd.as_fd())
                .map_err(|error| gone(error).to_string())?;
        }
        drop(stdio);
        let (pid, group) = match receive(&stream).map_err(|error| error.to_string())? {
            Reply::Started { pid, group } => (pid, group),
            Reply::Refused { reason } => return Err(reason),
            Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => {
                return Err(String::from("the spawner answered out of step"));
            }
        };
        stream
            .set_read_timeout(None)
            .map_err(|error| format!("cannot wait on the spawner: {error}"))?;
        SpawnedProcess::watching(stream, pid, group)
    }

    /// Starts `cell`, the broker's own agent cell: its `agent-run` helper
    /// hands back the cell's connection, which comes back here with the
    /// helper's supervision. The helper writes where the broker does.
    ///
    /// # Errors
    ///
    /// Why it wasn't started, or why its connection didn't come back
    /// within [`START_TIMEOUT`].
    pub fn agent_cell(&self, cell: &CellConfig) -> Result<(SpawnedProcess, UnixStream), String> {
        let spec = serde_json::to_string(cell)
            .map_err(|error| format!("cannot encode the agent cell: {error}"))?;
        let (handoff, helper_end) = UnixStream::pair()
            .map_err(|error| format!("cannot make the agent cell's handoff: {error}"))?;
        let null = File::options()
            .write(true)
            .open("/dev/null")
            .map_err(|error| format!("cannot open /dev/null: {error}"))?;
        let stderr = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|error| format!("cannot share the broker's stderr: {error}"))?;
        let process = self.helper(
            HelperKind::AgentRun,
            &spec,
            [OwnedFd::from(helper_end), OwnedFd::from(null), stderr],
        )?;
        handoff
            .set_read_timeout(Some(START_TIMEOUT))
            .map_err(|error| format!("cannot bound the agent cell's start: {error}"))?;
        let connection = hatchling_sys::net::recv_fd(handoff.as_fd())
            .map_err(|error| format!("the agent cell came without its connection: {error}"))?;
        Ok((process, UnixStream::from(connection)))
    }

    /// Has the spawner write `bytes`, an approved delivery, into the
    /// owner's workspace as a new file `name`, given to the owner.
    ///
    /// # Errors
    ///
    /// Why it wasn't written.
    pub(crate) fn deliver(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let stream = self.connect_within(TREES_TIMEOUT)?;
        if bytes.len() > MAX_DELIVERY_BYTES {
            return Err(too_large());
        }
        let request = Request::Deliver {
            name: name.to_owned(),
            size: bytes.len(),
        };
        send(&stream, &request).map_err(|error| error.to_string())?;
        for chunk in bytes.chunks(DELIVERY_CHUNK) {
            write_frame(&stream, chunk).map_err(|error| gone(error).to_string())?;
        }
        match receive(&stream).map_err(|error| error.to_string())? {
            Reply::Done => Ok(()),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Has the spawner put `bytes` in the Room's inbox as a new file named
    /// for `stem` (WO-041), and says the name it was given: `NNNN-<stem>`.
    ///
    /// # Errors
    ///
    /// Why not: a file past the inbox's bound (refused before anything is
    /// sent), the inbox's refusal, a disk that isn't open, or a spawner
    /// that can't be reached. One that starts as `INBOX_UNHEARD` does says
    /// that the file may be there.
    pub fn room_inbox_put(&self, stem: &str, bytes: &[u8]) -> Result<String, String> {
        if bytes.len() > INBOX_FILE_BYTES {
            return Err(inbox_too_large());
        }
        let stream = self.connect_within(ROOM_DISK_TIMEOUT)?;
        let request = Request::RoomInboxPut {
            stem: stem.to_owned(),
            size: bytes.len(),
        };
        send(&stream, &request).map_err(|error| error.to_string())?;
        for chunk in bytes.chunks(DELIVERY_CHUNK) {
            write_frame(&stream, chunk).map_err(|error| gone(error).to_string())?;
        }
        // Once the whole file is sent, the spawner may have put it: no
        // answer, or one that's none to this, is never taken for no file,
        // and a caller doesn't put it again.
        let unheard = |why: &dyn std::fmt::Display| format!("{INBOX_UNHEARD}: {why}");
        let answer = receive(&stream).map_err(|error| unheard(&error))?;
        match answer {
            Reply::RoomPlaced { name } => Ok(name),
            Reply::Refused { reason } => Err(reason),
            Reply::RoomInbox { .. }
            | Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. } => Err(unheard(&"the spawner answered out of step")),
        }
    }

    /// Has the spawner say what files the Room's inbox holds (WO-041), by
    /// number.
    ///
    /// # Errors
    ///
    /// Why not: a disk that isn't open, an inbox that can't be read, or a
    /// spawner that can't be reached.
    pub fn room_inbox_list(&self) -> Result<Vec<crate::room_disk::InboxEntry>, String> {
        match self.room_inbox_ask(&Request::RoomInboxList)? {
            Reply::RoomInbox { files } => Ok(files),
            Reply::Refused { reason } => Err(reason),
            Reply::Done
            | Reply::RoomPlaced { .. }
            | Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Has the spawner say what skills the Room holds (WO-046), by name,
    /// with their digests.
    ///
    /// # Errors
    ///
    /// Why not: a disk that isn't open, a skills folder that can't be read,
    /// or a spawner that can't be reached.
    pub fn room_skills_held(&self) -> Result<Vec<crate::room_disk::HeldSkillEntry>, String> {
        let request = Request::RoomSkills {
            op: SkillsRequest::Held,
        };
        skills_reply(self.room_inbox_ask(&request)?)?
            .ok_or_else(|| String::from("the spawner answered out of step"))
    }

    /// Has the spawner put the skill `name`, at `digest`, holding `files`
    /// (each one's path and bytes), in the Room (WO-046), in place of any
    /// it holds by that name.
    ///
    /// # Errors
    ///
    /// Why not: the Room's refusal, a disk that isn't open, or a spawner
    /// that can't be reached.
    pub fn room_skill_put(
        &self,
        name: &str,
        digest: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<(), String> {
        let stream = self.connect_within(ROOM_DISK_TIMEOUT)?;
        let request = Request::RoomSkills {
            op: SkillsRequest::Put {
                name: name.to_owned(),
                digest: digest.to_owned(),
                files: files
                    .iter()
                    .map(|(path, bytes)| (path.clone(), bytes.len()))
                    .collect(),
            },
        };
        send(&stream, &request).map_err(|error| error.to_string())?;
        for (_, bytes) in files {
            for chunk in bytes.chunks(DELIVERY_CHUNK) {
                write_frame(&stream, chunk).map_err(|error| gone(error).to_string())?;
            }
        }
        let reply = receive(&stream).map_err(|error| error.to_string())?;
        match skills_reply(reply)? {
            None => Ok(()),
            Some(_) => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Has the spawner take the skill `name` out of the Room (WO-046).
    ///
    /// # Errors
    ///
    /// Why not: a name a skill can't have in the Room, a disk that isn't
    /// open, or a spawner that can't be reached.
    pub fn room_skill_remove(&self, name: &str) -> Result<(), String> {
        let request = Request::RoomSkills {
            op: SkillsRequest::Remove {
                name: name.to_owned(),
            },
        };
        match skills_reply(self.room_inbox_ask(&request)?)? {
            None => Ok(()),
            Some(_) => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Has the spawner take the file `name` out of the Room's inbox
    /// (WO-041).
    ///
    /// # Errors
    ///
    /// Why not: a name the inbox doesn't give, no such file, a disk that
    /// isn't open, or a spawner that can't be reached.
    pub fn room_inbox_remove(&self, name: &str) -> Result<(), String> {
        let request = Request::RoomInboxRemove {
            name: name.to_owned(),
        };
        match self.room_inbox_ask(&request)? {
            Reply::Done => Ok(()),
            Reply::Refused { reason } => Err(reason),
            Reply::RoomInbox { .. }
            | Reply::RoomPlaced { .. }
            | Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Sends `request` about the Room's inbox, and takes its answer.
    fn room_inbox_ask(&self, request: &Request) -> Result<Reply, String> {
        let stream = self.connect_within(ROOM_DISK_TIMEOUT)?;
        send(&stream, request).map_err(|error| error.to_string())?;
        receive(&stream).map_err(|error| error.to_string())
    }

    /// Has the spawner do the room disk's `op` (0.9): its status, for a
    /// status, and nothing for the rest.
    ///
    /// # Errors
    ///
    /// Why not: the spawner keeps no room disk, refused the op, or can't be
    /// reached.
    pub fn room_disk(
        &self,
        op: crate::room_disk::RoomDiskOp,
    ) -> Result<Option<crate::room_disk::RoomDiskStatus>, String> {
        let stream = self.connect_within(ROOM_DISK_TIMEOUT)?;
        send(&stream, &Request::RoomDisk { op }).map_err(|error| error.to_string())?;
        match receive(&stream).map_err(|error| error.to_string())? {
            Reply::Done => Ok(None),
            Reply::RoomDisk { status } => Ok(Some(status)),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Ask the installed spawner to check the room's trusted mount admission.
    ///
    /// # Errors
    ///
    /// Returns the refusal or why the spawner could not be reached.
    pub fn check_room_mount(&self) -> Result<(), String> {
        let stream = self.connect().map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(ROOM_DISK_TIMEOUT))
            .map_err(|error| error.to_string())?;
        send(&stream, &Request::RoomMount).map_err(|error| error.to_string())?;
        match receive(&stream).map_err(|error| error.to_string())? {
            Reply::Done => Ok(()),
            Reply::Refused { reason } => Err(reason),
            Reply::RoomDisk { .. }
            | Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Runs a command in the installed Room as a job, through the
    /// spawner's private channel.
    ///
    /// The program is named plainly or by an absolute path, and no shell
    /// reads its arguments. It starts in the workspace unless a directory
    /// is named, with what it is given on its standard input and a fixed
    /// environment.
    ///
    /// The job is named by the caller. A name the spawner knows starts
    /// nothing: the answer is that job as it is, and says it wasn't
    /// started by this call. So a caller that lost an answer asks again,
    /// by the same name or with [`Self::room_job`], and nothing runs
    /// twice.
    ///
    /// The call waits for the job to end for as long as it says. A job
    /// still running then is answered as running, and runs on to its
    /// limit, where it is stopped: every process in its group is killed.
    /// With as many jobs running as may, it first waits for a place, in
    /// the same time. Without one by then, the job is refused and never
    /// starts.
    ///
    /// The Room is kept for the next job: one session, started by the
    /// first job, lasts until it has been idle for fifteen minutes or
    /// has lived an hour, whichever is first. It runs only so many jobs
    /// at once. A job still running when its session ends is lost with
    /// it, and is said to be. One that hadn't started when the session had
    /// lived its hour goes on to the next one, in the wait it has left.
    /// Closing or wiping the room disk ends the session.
    ///
    /// How a job ended and what it wrote come from the supervisor
    /// confined in the Room, and are untrusted.
    ///
    /// # Errors
    ///
    /// Returns a refusal, or a failure of admission or communication. A
    /// failure that ends the session is returned once the Room is down.
    pub fn room_run(&self, run: &RoomRun) -> Result<RoomJobAnswer, String> {
        self.room_run_for(run, None)
    }

    /// As [`Self::room_run`], for whoever is at the other end of `caller`:
    /// once they hang up, or say more, nothing here waits, and the spawner
    /// sees its own connection close. A job still waiting for a place then
    /// never starts.
    pub(crate) fn room_run_for(
        &self,
        run: &RoomRun,
        caller: Option<&UnixStream>,
    ) -> Result<RoomJobAnswer, String> {
        crate::room_job::check(run)?;
        self.room_job_asked(
            &Request::RoomRun { run: run.clone() },
            run.wait_secs,
            caller,
        )
    }

    /// Runs `script`, which its owner approved, as the job `job`, alone in
    /// a Room started for it (WO-079), and says how it came out once it is
    /// over. For whoever is at the other end of `caller`, as
    /// [`Self::room_run_for`] is.
    ///
    /// # Errors
    ///
    /// Why it wasn't started, a Room in use among the reasons, or that the
    /// spawner can't be asked.
    pub fn room_script(
        &self,
        job: &JobId,
        script: &[u8],
        caller: &UnixStream,
    ) -> Result<RoomJobAnswer, String> {
        let request = Request::RoomScript {
            job: job.clone(),
            script: script.to_vec(),
        };
        self.room_job_asked(&request, JOB_CEILING_SECS, Some(caller))
    }

    /// Says how the Room job `job` is, waiting up to `wait_secs` for it
    /// to end. No Room is started for the asking.
    ///
    /// # Errors
    ///
    /// When there is no job by that name, or the spawner can't be asked.
    pub fn room_job(&self, job: &JobId, wait_secs: u32) -> Result<RoomJobAnswer, String> {
        self.room_job_for(job, wait_secs, None)
    }

    /// As [`Self::room_job`], for whoever is at the other end of `caller`, as
    /// [`Self::room_run_for`] is.
    pub(crate) fn room_job_for(
        &self,
        job: &JobId,
        wait_secs: u32,
        caller: Option<&UnixStream>,
    ) -> Result<RoomJobAnswer, String> {
        let request = Request::RoomJob {
            job: job.clone(),
            wait_secs,
        };
        self.room_job_asked(&request, wait_secs, caller)
    }

    /// Stops the Room job `job`: every process in its group is killed.
    /// Says how it came out; one that was over already is told as it is.
    ///
    /// # Errors
    ///
    /// When there is no job by that name, or the spawner can't be asked.
    pub fn room_stop(&self, job: &JobId) -> Result<RoomJobAnswer, String> {
        self.room_job_asked(&Request::RoomStop { job: job.clone() }, 0, None)
    }

    /// Hands back a kept piece of what the Room job `job`, which is
    /// over, wrote: the head or the tail of one of its streams. The
    /// whole of each stream, up to its cap, is in its file in the Room
    /// for as long as the Room's session lasts.
    ///
    /// # Errors
    ///
    /// When the job isn't over, was lost with its Room, or isn't known.
    pub fn room_output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String> {
        let connection = self.connect().map_err(|error| error.to_string())?;
        connection
            .set_read_timeout(Some(ROOM_DISK_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let request = Request::RoomOutput {
            job: job.clone(),
            stream,
            end,
        };
        send(&connection, &request).map_err(|error| error.to_string())?;
        match receive(&connection).map_err(|error| error.to_string())? {
            Reply::RoomOutput { bytes } => Ok(bytes),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Hands back a page of the file at `path` in the Room: its lines
    /// from line `from` (the first is 1), at most `lines` of them and at
    /// most [`hatchling_core::room::PAGE_BYTES`], whole. A first line
    /// longer than that comes back cut, and is said to be.
    ///
    /// The supervisor confined in the Room reads the file, as the Room's
    /// user: no job is started, and none of those the Room remembers is
    /// forgotten for it. Like a job, a page starts the Room when it isn't
    /// running. What comes back is the Room's own, and untrusted.
    ///
    /// # Errors
    ///
    /// When there is no such file, it isn't a file with lines to read, or
    /// the lines aren't there; and as a job's are, when the Room can't be
    /// started or asked.
    pub fn room_page(&self, path: &str, from: u64, lines: u32) -> Result<Page, String> {
        hatchling_core::room::check_page(path, from, lines)?;
        let connection = self.connect().map_err(|error| error.to_string())?;
        connection
            .set_read_timeout(Some(ROOM_DISK_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let request = Request::RoomPage {
            path: path.to_owned(),
            from,
            lines,
        };
        send(&connection, &request).map_err(|error| error.to_string())?;
        match receive(&connection).map_err(|error| error.to_string())? {
            Reply::RoomPage { page } => Ok(page),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Changes a file in the installed Room: writes it whole, or replaces
    /// one exact piece of its text. The Room is started for it when it
    /// isn't running. The file is written by the Room's supervisor, as
    /// the Room's user, in one step.
    ///
    /// A change that isn't known to have been made is said as that, and is
    /// never made again by itself: read the file before changing it again.
    ///
    /// # Errors
    ///
    /// When the change may not be asked for; when the Room wouldn't make
    /// it, and why; and as a job's are, when the Room can't be started or
    /// asked.
    pub fn room_change(&self, change: &RoomChange) -> Result<RoomChanged, String> {
        change.check()?;
        let connection = self.connect().map_err(|error| error.to_string())?;
        connection
            .set_read_timeout(Some(ROOM_DISK_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let request = Request::RoomChange {
            change: change.clone(),
        };
        send(&connection, &request).map_err(|error| error.to_string())?;
        match receive(&connection).map_err(|error| error.to_string())? {
            Reply::RoomChanged { changed } => Ok(changed),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Hands back the whole of the file at `path` in the installed Room's
    /// workspace, for it to be handed to the owner (WO-041). The Room is
    /// started for it when it isn't running. The file is read by the
    /// Room's supervisor, as the Room's user, beneath the workspace and
    /// through no link, a piece at a time. The spawner holds it to the
    /// inode, length and change time the supervisor said of it staying the
    /// same from its first piece to its last, to
    /// [`TAKE_FILE_BYTES`](hatchling_core::room::TAKE_FILE_BYTES), and to
    /// being read within two minutes.
    ///
    /// # Errors
    ///
    /// When the file may not be asked for; when it isn't a file the Room
    /// hands over, is past the bound, or changed while it was read; and as
    /// a job's are, when the Room can't be started or asked.
    pub fn room_take(&self, path: &str) -> Result<Vec<u8>, String> {
        hatchling_core::room::check_take(path, 0)?;
        let connection = self.connect().map_err(|error| error.to_string())?;
        connection
            .set_read_timeout(Some(TAKE_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let request = Request::RoomTake {
            path: path.to_owned(),
        };
        send(&connection, &request).map_err(|error| error.to_string())?;
        match receive(&connection).map_err(|error| error.to_string())? {
            Reply::RoomTook { size } => read_sized(&connection, size, TAKE_MOST, take_too_large),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomInbox { .. }
            | Reply::RoomSkills { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// What the folder at `path` in the installed Room's workspace holds,
    /// for it to be handed to the owner (WO-043). The Room is started for
    /// it when it isn't running. The folder is read by the Room's
    /// supervisor, as the Room's user, beneath the workspace and through
    /// no link, a page at a time. The spawner holds it to the inode,
    /// change time and count of names the supervisor said of it staying
    /// the same from its first page to its last, every page but the last
    /// whole, and to being read within two minutes; the listing it hands
    /// back is held here again to its names being names, in order.
    ///
    /// What a listing says a name is, is the Room's word: a file in it is
    /// read by [`Self::room_take`], which decides.
    ///
    /// # Errors
    ///
    /// When the folder may not be asked for; when it isn't a folder the
    /// Room lists, holds too many names, or changed while it was read; and
    /// as a job's are, when the Room can't be started or asked.
    pub fn room_list(&self, path: &str) -> Result<Listing, String> {
        hatchling_core::room::check_list(path, b"")?;
        let connection = self.connect().map_err(|error| error.to_string())?;
        connection
            .set_read_timeout(Some(LIST_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let request = Request::RoomList {
            path: path.to_owned(),
        };
        send(&connection, &request).map_err(|error| error.to_string())?;
        match receive(&connection).map_err(|error| error.to_string())? {
            Reply::RoomListed { size } => {
                let bytes = read_sized(&connection, size, LIST_MOST, list_too_large)?;
                let listing: Listing =
                    serde_json::from_slice(&bytes).map_err(|_| String::from(LIST_UNREAD))?;
                listing.check().map_err(String::from)?;
                Ok(listing)
            }
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Searches the files of the installed Room for `search`: the lines
    /// that match its pattern, in the file at its path or the files under
    /// it.
    ///
    /// The supervisor confined in the Room has the Room's own search
    /// program look, as the Room's user, for a few seconds at most. It is
    /// no job: nothing of it is kept, and none of those the Room
    /// remembers is forgotten for it. Like a job, a search starts the
    /// Room when it isn't running. What comes back is the Room's own, and
    /// untrusted.
    ///
    /// # Errors
    ///
    /// When there is nothing at the path, or the search program won't
    /// take the pattern or the glob; and as a job's are, when the Room
    /// can't be started or asked.
    pub fn room_search(&self, search: &RoomSearch) -> Result<Found, String> {
        hatchling_core::room::check_search(&search.pattern, &search.path, search.glob.as_deref())?;
        let connection = self.connect().map_err(|error| error.to_string())?;
        connection
            .set_read_timeout(Some(ROOM_DISK_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let request = Request::RoomSearch {
            search: search.clone(),
        };
        send(&connection, &request).map_err(|error| error.to_string())?;
        match receive(&connection).map_err(|error| error.to_string())? {
            Reply::RoomFound { found } => Ok(found),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Asks the spawner about a Room job, and waits for its answer past
    /// the wait the request itself asks for: for as long as `caller`, when
    /// there is one, is there to hear it.
    fn room_job_asked(
        &self,
        request: &Request,
        wait_secs: u32,
        caller: Option<&UnixStream>,
    ) -> Result<RoomJobAnswer, String> {
        let connection = self.connect().map_err(|error| error.to_string())?;
        let patience = ROOM_DISK_TIMEOUT.saturating_add(Duration::from_secs(u64::from(wait_secs)));
        connection
            .set_read_timeout(Some(patience))
            .map_err(|error| error.to_string())?;
        send(&connection, request).map_err(|error| error.to_string())?;
        let reply = caller
            .map_or(Ok(()), |caller| {
                answered_first(&connection, caller, patience)
            })
            .and_then(|()| receive(&connection).map_err(|error| error.to_string()));
        if reply.is_err() {
            // Ended, and not only closed: a child being forked may hold a
            // copy of it for a moment, and the spawner must see that this
            // ask was let go before it hears anything asked after it.
            let _ = connection.shutdown(std::net::Shutdown::Both);
        }
        match reply? {
            Reply::RoomJob { started, job } => Ok(RoomJobAnswer { started, job }),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::Done
            | Reply::RoomDisk { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }

    /// Gives `dirs` to the cell `cell`, takes them back, or empties them
    /// ([`crate::harness_tree::change_trees`]), in the spawner.
    ///
    /// # Errors
    ///
    /// Why the trees weren't changed.
    pub(crate) fn trees(
        &self,
        op: TreeOp,
        dirs: &[&Path],
        cell: CellIdentity,
    ) -> Result<(), String> {
        let stream = self.connect_within(TREES_TIMEOUT)?;
        let request = Request::Trees {
            op,
            dirs: dirs.iter().map(|dir| dir.to_path_buf()).collect(),
            principal: cell.principal,
            group: cell.group,
            direct: cell.mapping == Mapping::Direct,
        };
        send(&stream, &request).map_err(|error| error.to_string())?;
        match receive(&stream).map_err(|error| error.to_string())? {
            Reply::Done => Ok(()),
            Reply::Refused { reason } => Err(reason),
            Reply::Started { .. }
            | Reply::Exited { .. }
            | Reply::RoomDisk { .. }
            | Reply::RoomJob { .. }
            | Reply::RoomOutput { .. }
            | Reply::RoomPage { .. }
            | Reply::RoomFound { .. }
            | Reply::RoomChanged { .. }
            | Reply::RoomListed { .. }
            | Reply::RoomTook { .. }
            | Reply::RoomSkills { .. }
            | Reply::RoomPlaced { .. }
            | Reply::RoomInbox { .. } => Err(String::from("the spawner answered out of step")),
        }
    }
}

/// How a spawned helper ended, once the spawner says: `Err` when the
/// spawner went first. Its watch fills it, and wakes its waiters.
type HelperEnd = Arc<(Mutex<Option<Result<Exit, String>>>, Condvar)>;

/// A helper the spawner started: supervised over its connection. Dropping
/// it kills the helper.
#[derive(Debug)]
pub struct SpawnedProcess {
    /// The helper's pid, for logs.
    pid: i32,
    /// The cgroup the spawner made for its cell.
    group: Option<PathBuf>,
    /// Where the broker asks for a kill.
    stream: Mutex<UnixStream>,
    /// How the helper ended, once the spawner says.
    ended: HelperEnd,
}

impl SpawnedProcess {
    /// Watches the helper `pid` the spawner started on `stream`: a thread
    /// of its own reads how it ended.
    fn watching(stream: UnixStream, pid: i32, group: Option<PathBuf>) -> Result<Self, String> {
        let reader = stream
            .try_clone()
            .map_err(|error| format!("cannot watch helper {pid}: {error}"))?;
        let ended: HelperEnd = Arc::new((Mutex::new(None), Condvar::new()));
        let told = Arc::clone(&ended);
        std::thread::spawn(move || {
            let outcome = match receive(&reader) {
                Ok(Reply::Exited { status }) => Ok(Exit {
                    code: hatchling_sys::child_exit_code(status),
                    status,
                }),
                Ok(
                    Reply::Started { .. }
                    | Reply::Refused { .. }
                    | Reply::Done
                    | Reply::RoomDisk { .. }
                    | Reply::RoomJob { .. }
                    | Reply::RoomOutput { .. }
                    | Reply::RoomPage { .. }
                    | Reply::RoomFound { .. }
                    | Reply::RoomChanged { .. }
                    | Reply::RoomListed { .. }
                    | Reply::RoomTook { .. }
                    | Reply::RoomSkills { .. }
                    | Reply::RoomPlaced { .. }
                    | Reply::RoomInbox { .. },
                ) => Err(String::from("the spawner answered out of step")),
                Err(error) => Err(error.to_string()),
            };
            let (slot, changed) = &*told;
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(outcome);
            }
            changed.notify_all();
        });
        Ok(Self {
            pid,
            group,
            stream: Mutex::new(stream),
            ended,
        })
    }

    /// The helper's pid, for logs only.
    #[must_use]
    pub const fn pid(&self) -> i32 {
        self.pid
    }

    /// The cgroup its cell is in, when the spawner made it one.
    #[must_use]
    pub fn group(&self) -> Option<&Path> {
        self.group.as_deref()
    }

    /// Waits for how the helper ended, however long it runs.
    ///
    /// # Errors
    ///
    /// [`IsolationError::Wait`] if the spawner went first.
    pub fn wait(&self) -> Result<Exit, IsolationError> {
        let (slot, changed) = &*self.ended;
        let ended = changed
            .wait_while(
                slot.lock().map_err(|_| wait_error("its watch panicked"))?,
                |slot| slot.is_none(),
            )
            .map_err(|_| wait_error("its watch panicked"))?
            .clone();
        match ended {
            Some(Ok(exit)) => Ok(exit),
            Some(Err(reason)) => Err(wait_error(&reason)),
            None => Err(wait_error("its watch ended without saying")),
        }
    }

    /// How the helper ended, once known.
    fn outcome(&self) -> Result<Option<Exit>, IsolationError> {
        let (slot, _) = &*self.ended;
        let slot = slot.lock().map_err(|_| wait_error("its watch panicked"))?;
        match slot.as_ref() {
            None => Ok(None),
            Some(Ok(exit)) => Ok(Some(*exit)),
            Some(Err(reason)) => Err(wait_error(reason)),
        }
    }

    /// Waits up to `timeout` for how the helper ended.
    fn ended_within(&self, timeout: Duration) -> Result<Option<Exit>, IsolationError> {
        let (slot, changed) = &*self.ended;
        let ended = changed
            .wait_timeout_while(
                slot.lock().map_err(|_| wait_error("its watch panicked"))?,
                timeout,
                |slot| slot.is_none(),
            )
            .map_err(|_| wait_error("its watch panicked"))?
            .0
            .clone();
        match ended {
            None => Ok(None),
            Some(Ok(exit)) => Ok(Some(exit)),
            Some(Err(reason)) => Err(wait_error(&reason)),
        }
    }
}

impl Supervised for SpawnedProcess {
    fn try_wait(&self) -> Result<Option<Exit>, IsolationError> {
        self.outcome()
    }

    fn has_ended(&self) -> Result<bool, IsolationError> {
        self.outcome().map(|exit| exit.is_some())
    }

    fn wait_deadline(&self, timeout: Duration) -> Result<Exit, IsolationError> {
        if let Some(exit) = self.ended_within(timeout)? {
            return Ok(exit);
        }
        let _ = self.terminate();
        let _ = self.ended_within(REAP_AFTER_KILL);
        Err(wait_error(
            "the helper ran past its deadline, and was killed",
        ))
    }

    fn terminate(&self) -> Result<(), IsolationError> {
        // Ended: nothing to kill, and the spawner has left this connection.
        if matches!(self.outcome(), Ok(Some(_))) {
            return Ok(());
        }
        let stream = self
            .stream
            .lock()
            .map_err(|_| wait_error("an earlier kill panicked"))?;
        send(&stream, &Request::Kill).map_err(|error| wait_error(&error.to_string()))
    }
}

impl Drop for SpawnedProcess {
    fn drop(&mut self) {
        let _ = self.terminate();
        if let Ok(stream) = self.stream.lock() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

fn wait_error(reason: &str) -> IsolationError {
    IsolationError::Wait(PlatformError::new(std::io::Error::other(reason.to_owned())))
}

/// A helper's stdin, as its launcher wants it.
#[derive(Debug)]
pub(crate) enum Input {
    /// A descriptor of the launcher's own, handed over.
    Fd(OwnedFd),
    /// A pipe the launcher writes.
    Piped,
}

/// A helper started, wherever: its supervision, and the launcher's ends
/// of the pipes it asked for.
#[derive(Debug)]
pub(crate) struct Started {
    pub process: Process,
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: File,
}

/// Starts `helper` for `spec`, in its run's private `run_dir`: through
/// the spawner when one runs, else as `program` (the broker's own binary),
/// here. Its stdin is `input`; its stdout is piped back when `stdout`,
/// else discarded; its stderr is always piped back.
///
/// # Errors
///
/// Why it wasn't started.
pub(crate) fn start_helper(
    program: &Path,
    helper: HelperKind,
    spec: &str,
    run_dir: &Path,
    input: Input,
    stdout: bool,
) -> Result<Started, String> {
    let pipe = || hatchling_sys::pipe().map_err(|error| format!("cannot make a pipe: {error}"));
    let (their_in, our_in) = match input {
        Input::Fd(fd) => (fd, None),
        Input::Piped => {
            let (read, write) = pipe()?;
            (read, Some(File::from(write)))
        }
    };
    let (our_out, their_out) = if stdout {
        let (read, write) = pipe()?;
        (Some(File::from(read)), write)
    } else {
        let null = File::options()
            .write(true)
            .open("/dev/null")
            .map_err(|error| format!("cannot open /dev/null: {error}"))?;
        (None, OwnedFd::from(null))
    };
    let (our_err, their_err) = pipe()?;
    let process = if let Some(spawner) = spawner() {
        Process::Spawned(spawner.helper(helper, spec, [their_in, their_out, their_err])?)
    } else {
        let mut command = Command::new(program);
        command
            .args(spec_args(helper.subcommand(), run_dir, spec)?)
            .env("TMPDIR", run_dir)
            .env(BROKER_PID_ENV, broker_pid())
            .stdin(Stdio::from(their_in))
            .stdout(Stdio::from(their_out))
            .stderr(Stdio::from(their_err));
        let std_child = crate::skill_run::retry_while_busy(|| command.spawn(), std::thread::sleep)
            .map_err(|error| {
                forget_spec(run_dir);
                format!("cannot start {}: {error}", program.display())
            })?;
        // The command holds the helper's ends until it's dropped: then
        // the helper's exit is each pipe's end.
        drop(command);
        let process = hatchling_isolation::platform()
            .supervise(std_child)
            .map_err(|error| format!("cannot supervise the helper: {error}"))?;
        Process::Local(process)
    };
    Ok(Started {
        process,
        stdin: our_in,
        stdout: our_out,
        stderr: File::from(our_err),
    })
}

/// Writes `message` as one frame.
fn send(stream: &UnixStream, message: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(message).map_err(|e| Error::Spawner {
        reason: format!("cannot write a message: {e}"),
    })?;
    write_frame(stream, &bytes).map_err(gone)
}

/// Waits until `answering` has an answer to read, for as long as
/// `patience`. `Err` when it has none by then, or when `caller` hangs up or
/// says more first: a caller says nothing while it waits for its own
/// answer, so what it does then is leave.
fn answered_first(
    answering: &UnixStream,
    caller: &UnixStream,
    patience: Duration,
) -> Result<(), String> {
    let ready = hatchling_sys::wait_readable_for(&[answering.as_fd(), caller.as_fd()], patience)
        .map_err(|error| error.to_string())?;
    match ready.as_slice() {
        [true, ..] => Ok(()),
        [_, true] => Err(String::from(crate::room_session::REQUESTER_GONE)),
        _ => Err(String::from("the spawner gave no answer in time")),
    }
}

/// Reads one reply.
fn receive(stream: &UnixStream) -> Result<Reply, Error> {
    let frame = read_frame(stream).map_err(gone)?;
    serde_json::from_slice(&frame).map_err(|e| Error::Spawner {
        reason: format!("an answer that doesn't parse: {e}"),
    })
}

fn gone(error: impl std::fmt::Display) -> Error {
    Error::Spawner {
        reason: format!("cannot be reached: {error}"),
    }
}

/// The spawner: `hatchling-broker spawner`.
#[must_use]
pub fn spawner_main() -> ExitCode {
    let broker = match std::env::var(SPAWNER_FD)
        .ok()
        .and_then(|fd| fd.parse::<i32>().ok())
        .map(hatchling_sys::net::inherited_unix_stream)
    {
        Some(Ok(broker)) => broker,
        Some(Err(error)) => return refuse_to_run(&error.to_string()),
        None => return refuse_to_run("only the broker starts it"),
    };
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => return refuse_to_run(&format!("cannot locate its own binary: {error}")),
    };
    let policy = match Policy::from_env() {
        Ok(policy) => policy,
        Err(error) => return refuse_to_run(&format!("cannot read its policy: {error}")),
    };
    // The keeper's channel, when the broker made one: without it, no cell
    // gets a vault channel.
    let keeper = match std::env::var(SPAWNER_KEEPER_FD)
        .ok()
        .and_then(|fd| fd.parse::<i32>().ok())
        .map(hatchling_sys::net::inherited_unix_stream)
        .transpose()
    {
        Ok(keeper) => keeper.map(|keeper| Arc::new(Mutex::new(keeper))),
        Err(error) => return refuse_to_run(&error.to_string()),
    };
    let policy = with_keeper(policy, keeper.is_some());
    serve(&broker, &Arc::new((program, policy)), keeper.as_ref());
    ExitCode::SUCCESS
}

/// `policy`, as a spawner with a vault keeper (`keeper`) or without one
/// keeps it: the room disk's key comes from the keeper alone, so without
/// one there's no room disk.
fn with_keeper(policy: Policy, keeper: bool) -> Policy {
    Policy {
        room: policy.room.filter(|_| keeper),
        ..policy
    }
}

fn refuse_to_run(reason: &str) -> ExitCode {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "hatchling-broker spawner: {reason}");
    ExitCode::FAILURE
}

/// Serves each connection the broker hands over on `broker`, on a thread
/// of its own, until the broker goes. `held` is the binary helpers are
/// started as, and the policy every spec is held to.
fn serve(broker: &UnixStream, held: &Arc<(PathBuf, Policy)>, keeper: Option<&Keeper>) {
    let sessions = Arc::new(room_sessions(held, keeper));
    serve_with(broker, held, keeper, &sessions);
}

/// [`serve`], with the Room session its connections reach.
fn serve_with(
    broker: &UnixStream,
    held: &Arc<(PathBuf, Policy)>,
    keeper: Option<&Keeper>,
    sessions: &Arc<Sessions>,
) {
    let serving = (
        Arc::clone(held),
        keeper.map(Arc::clone),
        Arc::clone(sessions),
    );
    crate::own_processes::serve_each(broker, move |stream| {
        let (held, keeper, sessions) = &serving;
        let (program, policy) = &**held;
        let served = serve_connection(&stream, program, policy, keeper.as_ref(), sessions);
        if let Err(error) = served {
            crate::own_processes::connection_ended("the spawner", &error);
        }
    });
    // The broker has gone, however it went: the Room ends, no other
    // starts, and the room disk goes closed.
    sessions.shut("the Room was stopped: the broker has gone");
    if let (Some(room), Some(_)) = (&held.1.room, keeper) {
        crate::room_disk::close_on_leaving(room);
    }
}

/// The spawner's Room session, as its connections reach it: each session
/// is held by a thread of its own, from its launch until it is down.
fn room_sessions(held: &Arc<(PathBuf, Policy)>, keeper: Option<&Keeper>) -> Sessions {
    let held = Arc::clone(held);
    let keeper = keeper.map(Arc::clone);
    let ledger = Arc::<Mutex<Ledger>>::default();
    let kept = Arc::clone(&ledger);
    Sessions::new(ledger, move |seat| {
        let held = Arc::clone(&held);
        let keeper = keeper.clone();
        let ledger = Arc::clone(&kept);
        std::thread::Builder::new()
            .name(String::from("room-session"))
            .spawn(move || {
                let (program, policy) = &*held;
                hold_room_session(program, policy, keeper.as_ref(), seat, ledger);
            })
    })
}

/// Launches a Room for the session at `seat`, holds it until it is down,
/// and answers what it still owes then.
fn hold_room_session(
    program: &Path,
    policy: &Policy,
    keeper: Option<&Keeper>,
    seat: Seat,
    ledger: Arc<Mutex<Ledger>>,
) {
    let mut kept = Kept::new(
        seat,
        Limits::INSTALLED,
        ledger,
        |op| room_disk_done(policy, keeper, op, true),
        |op: &InboxOp| room_inbox_done(policy, keeper, op, true),
    );
    let launched = room_launch(program, policy, keeper, Some(&mut kept));
    kept.finish(launched, |op| room_disk_done(policy, keeper, op, false));
}

/// Answers one connection: one request, then, for a helper, its
/// supervision until it ends or the broker goes.
fn serve_connection(
    stream: &UnixStream,
    program: &Path,
    policy: &Policy,
    keeper: Option<&Keeper>,
    sessions: &Sessions,
) -> Result<(), Error> {
    let Some(frame) = read_frame_or_eof(stream).map_err(gone)? else {
        return Ok(());
    };
    let request: Request = serde_json::from_slice(&frame).map_err(|e| Error::Spawner {
        reason: format!("a request that doesn't parse: {e}"),
    })?;
    match request {
        Request::Helper { helper, size } => {
            let spec = match read_spec(stream, size) {
                Ok(spec) => spec,
                // Nothing that follows can be told apart from the spec.
                Err(reason) => {
                    log_refused_spec(helper, &reason);
                    return send(stream, &Reply::Refused { reason });
                }
            };
            // The descriptors come whatever's decided of the spec, so the
            // stream stays in step.
            let mut stdio = Vec::with_capacity(3);
            for _ in 0..3 {
                stdio.push(hatchling_sys::net::recv_fd(stream.as_fd()).map_err(gone)?);
            }
            serve_helper(stream, program, policy, (helper, &spec), stdio, keeper)
        }
        Request::Trees {
            op,
            dirs,
            principal,
            group,
            direct,
        } => {
            let changed = if direct {
                own_trees(policy, op, &dirs, (principal, group))
            } else {
                subordinate_trees(policy, program, op, &dirs, (principal, group))
            };
            send(stream, &done_or_refused(changed))
        }
        Request::Kill => send(
            stream,
            &Reply::Refused {
                reason: String::from("nothing was started to kill"),
            },
        ),
        Request::Deliver { name, size } => {
            let delivered =
                read_delivery(stream, size).and_then(|bytes| deliver(policy, &name, &bytes));
            send(stream, &done_or_refused(delivered))
        }
        Request::RoomDisk { op } => {
            let done = sessions.disk(op, |op| room_disk_done(policy, keeper, op, false));
            send(stream, &room_disk_reply(done))
        }
        Request::RoomMount => {
            let probed = sessions.probe(|| room_launch(program, policy, keeper, None));
            send(stream, &done_or_refused(probed))
        }
        Request::RoomRun { run } => send(stream, &room_job_reply(sessions.run(&run, stream))),
        Request::RoomScript { job, script } => {
            let ran = sessions.script(&job, &script, stream);
            send(stream, &room_job_reply(ran))
        }
        Request::RoomJob { job, wait_secs } => {
            let wait = Duration::from_secs(u64::from(wait_secs.min(JOB_CEILING_SECS)));
            send(stream, &room_job_reply(sessions.job(&job, wait, stream)))
        }
        Request::RoomStop { job } => send(stream, &room_job_reply(sessions.stop(&job, stream))),
        Request::RoomOutput {
            job,
            stream: which,
            end,
        } => told(stream, sessions.output(&job, which, end), Reply::output),
        Request::RoomPage { path, from, lines } => {
            let page = sessions.page(&path, from, lines, stream);
            told(stream, page, Reply::page)
        }
        Request::RoomSearch { search } => {
            told(stream, sessions.search(&search, stream), Reply::found)
        }
        Request::RoomChange { change } => {
            told(stream, sessions.change(&change, stream), Reply::changed)
        }
        Request::RoomInboxPut { stem, size } => {
            let put = read_sized(stream, size, INBOX_FILE_BYTES, inbox_too_large)
                .map(|bytes| InboxOp::Put { stem, bytes });
            inbox_told(stream, put, policy, keeper, sessions)
        }
        Request::RoomInboxList => inbox_told(stream, Ok(InboxOp::List), policy, keeper, sessions),
        Request::RoomInboxRemove { name } => {
            let remove = Ok(InboxOp::Remove { name });
            inbox_told(stream, remove, policy, keeper, sessions)
        }
        Request::RoomSkills { op } => skills_told(stream, op, policy, keeper, sessions),
        Request::RoomTake { path } => took_told(stream, &path, sessions),
        Request::RoomList { path } => listed_told(stream, &path, sessions, LIST_TIME),
    }
}

/// The most a file handed over may be, as a length in memory:
/// [`TAKE_FILE_BYTES`](hatchling_core::room::TAKE_FILE_BYTES).
const TAKE_MOST: usize = 8 * 1024 * 1024;

/// Why a file isn't handed over for its size.
fn take_too_large() -> String {
    String::from("the file is larger than 8 MiB, the most a file handed over may be")
}

/// Why a file isn't handed over that changed while it was read.
const TAKE_CHANGED: &str = "the file changed while it was read: hand it over once it is done";

/// How long a file may take to be read out of the Room whole, the Room's
/// start among it.
const TAKE_TIME: Duration = Duration::from_secs(120);

/// How long the broker waits for a file to hand over: past the time it may
/// take, and one piece's own wait.
const TAKE_TIMEOUT: Duration = Duration::from_secs(180);

/// Why a file isn't handed over that took too long to read.
const TAKE_LATE: &str = "the file took longer than two minutes to read out of the Room: hand it over again, or a smaller one";

/// The whole of a file in the Room, its pieces asked for one at a time
/// with `piece`, each from where the last one ended. It must be no longer
/// than [`TAKE_FILE_BYTES`](hatchling_core::room::TAKE_FILE_BYTES), and the same file, of the same length, from
/// its first piece to its last.
///
/// `piece` is the session's: each piece it hands back has been held to
/// where it was asked from. The length is held here all the same. Before
/// each piece after the first, `late` says whether the file has taken too
/// long: a supervisor that answers each piece just in time can't hold a
/// caller for the length of every piece's own wait.
fn assembled(
    mut piece: impl FnMut(u64) -> Result<Took, String>,
    mut late: impl FnMut() -> bool,
) -> Result<Vec<u8>, String> {
    let first = piece(0)?;
    let size = usize::try_from(first.size).unwrap_or(usize::MAX);
    if size > TAKE_MOST {
        return Err(take_too_large());
    }
    let same = (first.size, first.ino, first.changed);
    let mut bytes = Vec::with_capacity(size);
    bytes.extend_from_slice(&first.bytes);
    while bytes.len() < size {
        if late() {
            return Err(String::from(TAKE_LATE));
        }
        let next = piece(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
        if (next.size, next.ino, next.changed) != same {
            return Err(String::from(TAKE_CHANGED));
        }
        if next.bytes.is_empty() {
            return Err(String::from("the Room handed back no more of the file"));
        }
        bytes.extend_from_slice(&next.bytes);
    }
    if bytes.len() != size {
        return Err(String::from(
            "the Room handed back more of the file than it holds",
        ));
    }
    Ok(bytes)
}

/// Answers a request for the file at `path` in the Room, put together
/// from the pieces the session hands back: its length, then its bytes in
/// frames, or why there is none.
fn took_told(stream: &UnixStream, path: &str, sessions: &Sessions) -> Result<(), Error> {
    let until = Instant::now() + TAKE_TIME;
    let taken = assembled(
        |at| sessions.take(path, at, stream),
        || until.checked_duration_since(Instant::now()).is_none(),
    );
    let bytes = match taken {
        Ok(bytes) => bytes,
        Err(reason) => return send(stream, &Reply::Refused { reason }),
    };
    send(stream, &Reply::RoomTook { size: bytes.len() })?;
    for chunk in bytes.chunks(DELIVERY_CHUNK) {
        write_frame(stream, chunk).map_err(gone)?;
    }
    Ok(())
}

/// The most a folder's listing may be as JSON, in bytes: past
/// [`LIST_FOLDER_NAMES`] of the longest names, each with the most that is
/// said of it.
const LIST_MOST: usize = 512 * 1024;

/// Why a folder isn't listed for the length of its listing.
fn list_too_large() -> String {
    String::from("the folder's listing is longer than any folder handed over may have")
}

/// Why a folder isn't listed whose listing doesn't read.
const LIST_UNREAD: &str = "the spawner sent a folder's listing that doesn't read";

/// Why a folder isn't listed that changed while it was read.
const LIST_CHANGED: &str = "the folder changed while it was read: hand it over once it is done";

/// Why a folder isn't listed whose pages aren't whole.
const LIST_SHORT: &str = "the Room handed back a page of the folder short of a whole one";

/// How long a folder may take to be listed whole, the Room's start among
/// it. It is looked at before each page after the first, so a listing can
/// run past it by one page's wait: by however long that page waits its
/// turn in the session, behind what else is asked of it.
const LIST_TIME: Duration = Duration::from_secs(120);

/// How long the broker waits for a folder's listing: past the time it
/// may take, and one page's own wait. It is the ceiling a caller waits;
/// a listing still going after it is let go at its next page, its caller
/// gone.
const LIST_TIMEOUT: Duration = Duration::from_secs(180);

/// Why a folder isn't listed that took too long to read.
const LIST_LATE: &str = "the folder took longer than two minutes to read out of the Room: hand it over again, or a smaller one";

/// What a folder holds, its pages asked for one at a time with `page`,
/// each after the last name of the one before. It must be the same folder,
/// of the same count of names, from its first page to its last, and every
/// page whole but the last.
///
/// `page` is the session's: each page it hands back has been held to the
/// name it was asked after, so the names are in order. Before each page
/// after the first, `late` says whether the folder has taken too long.
fn listing(
    mut page: impl FnMut(&[u8]) -> Result<Listed, String>,
    mut late: impl FnMut() -> bool,
) -> Result<Listing, String> {
    let first = page(b"")?;
    let total = usize::try_from(first.total).unwrap_or(usize::MAX);
    let same = (first.ino, first.changed, first.total);
    let mut entries = first.entries;
    if entries.len() != total.min(LIST_PAGE) {
        return Err(String::from(LIST_SHORT));
    }
    while entries.len() < total {
        if late() {
            return Err(String::from(LIST_LATE));
        }
        let after = entries
            .last()
            .map(|entry| entry.name.clone())
            .unwrap_or_default();
        let next = page(&after)?;
        if (next.ino, next.changed, next.total) != same {
            return Err(String::from(LIST_CHANGED));
        }
        // An honest page after the first can be the wrong length only if
        // the folder changed between pages within one tick of its clock.
        if next.entries.len() != (total - entries.len()).min(LIST_PAGE) {
            return Err(String::from(LIST_CHANGED));
        }
        entries.extend(next.entries);
    }
    Ok(Listing {
        ino: same.0,
        changed: same.1,
        entries,
    })
}

/// Answers a request for what the folder at `path` in the Room holds, put
/// together from the pages the session hands back within `time`: its
/// length as JSON, then the JSON in frames, or why there is none.
fn listed_told(
    stream: &UnixStream,
    path: &str,
    sessions: &Sessions,
    time: Duration,
) -> Result<(), Error> {
    let until = Instant::now() + time;
    let listed = listing(
        |after| sessions.list(path, after, stream),
        || until.checked_duration_since(Instant::now()).is_none(),
    );
    let listing = match listed {
        Ok(listing) => listing,
        Err(reason) => return send(stream, &Reply::Refused { reason }),
    };
    let bytes = serde_json::to_vec(&listing).map_err(|error| Error::Spawner {
        reason: format!("cannot write a listing: {error}"),
    })?;
    send(stream, &Reply::RoomListed { size: bytes.len() })?;
    for chunk in bytes.chunks(DELIVERY_CHUNK) {
        write_frame(stream, chunk).map_err(gone)?;
    }
    Ok(())
}

/// Does `op` to the Room's inbox, through the live session or directly,
/// and answers it on `stream`.
fn inbox_told(
    stream: &UnixStream,
    op: Result<InboxOp, String>,
    policy: &Policy,
    keeper: Option<&Keeper>,
    sessions: &Sessions,
) -> Result<(), Error> {
    let done =
        op.and_then(|op| sessions.inbox(&op, |op| room_inbox_done(policy, keeper, op, false)));
    told(stream, done, Reply::inboxed)
}

impl Reply {
    /// A kept piece of what a Room job wrote, as a reply.
    const fn output(bytes: Vec<u8>) -> Self {
        Self::RoomOutput { bytes }
    }

    /// A page of a file in the Room, as a reply.
    const fn page(page: Page) -> Self {
        Self::RoomPage { page }
    }

    /// What a search of the Room's files found, as a reply.
    const fn found(found: Found) -> Self {
        Self::RoomFound { found }
    }

    /// What a change to a file of the Room came to, as a reply.
    const fn changed(changed: RoomChanged) -> Self {
        Self::RoomChanged { changed }
    }

    /// What the Room's inbox did, as a reply: the name a file put in it
    /// was given, the files it holds, or done.
    fn inboxed(answer: InboxAnswer) -> Self {
        match answer {
            InboxAnswer::Placed(name) => Self::RoomPlaced { name },
            InboxAnswer::Listed(files) => Self::RoomInbox { files },
            InboxAnswer::Removed => Self::Done,
            InboxAnswer::SkillsHeld(held) => Self::RoomSkills { held },
        }
    }
}

/// Answers a request about what is in the Room: what was asked for, as
/// `reply` says it, or why there is none.
fn told<T>(
    stream: &UnixStream,
    asked: Result<T, String>,
    reply: fn(T) -> Reply,
) -> Result<(), Error> {
    let reply = match asked {
        Ok(answer) => reply(answer),
        Err(reason) => Reply::Refused { reason },
    };
    send(stream, &reply)
}

/// What the spawner answers about a Room job.
fn room_job_reply(asked: crate::room_session::JobReply) -> Reply {
    match asked {
        Ok(RoomJobAnswer { started, job }) => Reply::RoomJob { started, job },
        Err(reason) => Reply::Refused { reason },
    }
}

/// Launches the installed Room: a check that it works, or, with `session`,
/// a Room that `session` holds until it is down.
fn room_launch(
    program: &Path,
    policy: &Policy,
    keeper: Option<&Keeper>,
    session: Option<&mut (dyn Session + '_)>,
) -> Result<(), String> {
    match (&policy.room, keeper) {
        (Some(room), Some(_)) => HelperDir::make().and_then(|staging| {
            crate::room_launch::check_installed(
                program,
                room,
                staging.0.clone(),
                policy.cgroup.as_deref(),
                || {
                    let read = |path| {
                        std::fs::read_to_string(path)
                            .map_err(|error| format!("cannot read {path}: {error}"))
                    };
                    parse_room_identity(
                        &read("/etc/passwd")?,
                        &read("/etc/group")?,
                        policy.owner,
                        [policy.agent.identity, policy.skill.identity],
                    )
                },
                session,
            )
        }),
        _ => Err(String::from(crate::room_disk::NOT_HERE)),
    }
}

fn parse_room_identity(
    passwd: &str,
    group: &str,
    owner: u32,
    cells: [CellIdentity; 2],
) -> Result<(u32, u32), String> {
    const NAME: &str = "hatchling-room";
    let accounts = passwd.lines().filter_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        let uid = fields.nth(1)?.parse::<u32>().ok()?;
        let gid = fields.next()?.parse::<u32>().ok()?;
        Some((name, uid, gid))
    });
    let (_, uid, gid) = accounts
        .clone()
        .find(|(name, _, _)| *name == NAME)
        .ok_or("the hatchling-room account is missing")?;
    let mut shared = [0, 65_534, u32::MAX].contains(&uid)
        || [0, 65_534, u32::MAX].contains(&gid)
        || uid == owner
        || accounts
            .filter(|(name, other_uid, other_gid)| {
                *name == NAME || *other_uid == uid || *other_gid == gid
            })
            .count()
            != 1;
    for cell in cells {
        shared |= uid
            .checked_sub(cell.principal)
            .is_some_and(|offset| offset < cell.count)
            || gid
                .checked_sub(cell.group)
                .is_some_and(|offset| offset < cell.count);
    }
    let mut groups = group
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let id = fields.nth(1)?.parse::<u32>().ok()?;
            Some((name, id, fields.next()?))
        })
        .filter(|(name, id, _)| *name == NAME || *id == gid);
    shared |= groups.next() != Some((NAME, gid, "")) || groups.next().is_some();
    if shared {
        return Err(String::from(
            "the hatchling-room account must have a dedicated uid and gid",
        ));
    }
    Ok((uid, gid))
}

#[cfg(test)]
#[test]
fn room_identity_requires_its_own_local_account_and_group() {
    let passwd = "hatchling-room:x:982:982::/nonexistent:/usr/sbin/nologin\n";
    let group = "hatchling-room:x:982:\n";
    let cells = [CellIdentity::direct(4000, 8), CellIdentity::direct(5000, 4)];
    let check = |passwd: &str, group: &str| parse_room_identity(passwd, group, 1000, cells);
    assert_eq!(check(passwd, group), Ok((982, 982)));
    let with_other_user = format!("{passwd}other:x:1001:1001::/home/other:/bin/bash\n");
    let with_other_group = format!("{group}other:x:1001:\n");
    assert_eq!(check(&with_other_user, &with_other_group), Ok((982, 982)));
    assert!(check("", group).is_err());
    let duplicate_login = format!("{passwd}other:x:982:1000::/home/other:/bin/bash\n");
    let borrowed_group = format!("{passwd}other:x:1000:982::/home/other:/bin/bash\n");
    let aliased_group = format!("{group}other:x:982:\n");
    assert!(check(&duplicate_login, group).is_err());
    assert!(check(&borrowed_group, group).is_err());
    assert!(check(passwd, &aliased_group).is_err());
    assert!(check(passwd, "hatchling-room:x:982:other\n").is_err());
    assert!(check(&passwd.replace("982:982", "4007:982"), group).is_err());
    assert!(check(&passwd.replace("982:982", "4008:982"), group).is_ok());
    assert!(
        check(
            &passwd.replace("982:982", "982:5003"),
            &group.replace("982", "5003")
        )
        .is_err()
    );
    assert!(
        check(
            &passwd.replace("982:982", "982:5004"),
            &group.replace("982", "5004")
        )
        .is_ok()
    );
    assert!(check(&passwd.replace("982:982", "1000:982"), group).is_err());
    assert!(check(&passwd.replace("982:982", "65534:982"), group).is_err());
}

/// The answer to the broker's room disk `op`: done, its status, or why not.
fn room_disk_reply(done: DiskReply) -> Reply {
    match done {
        Ok(Some(status)) => Reply::RoomDisk { status },
        Ok(None) => Reply::Done,
        Err(reason) => Reply::Refused { reason },
    }
}

/// Does the room disk's `op`: the ordinary way, or, when a Room session
/// asks from inside its own hold on the disk (`held`), without taking the
/// turn and the claim that session already has.
fn room_disk_done(
    policy: &Policy,
    keeper: Option<&Keeper>,
    op: crate::room_disk::RoomDiskOp,
    held: bool,
) -> DiskReply {
    let (Some(room), Some(keeper)) = (&policy.room, keeper) else {
        return Err(String::from(crate::room_disk::NOT_HERE));
    };
    if held {
        crate::room_disk::run_held(room, keeper, op)
    } else {
        crate::room_disk::run(room, keeper, op)
    }
}

/// Does `op` to the room disk's inbox (WO-041): the ordinary way, or,
/// `held`, for a Room session that holds the disk already.
fn room_inbox_done(
    policy: &Policy,
    keeper: Option<&Keeper>,
    op: &InboxOp,
    held: bool,
) -> Result<InboxAnswer, String> {
    let (Some(room), Some(_)) = (&policy.room, keeper) else {
        return Err(String::from(crate::room_disk::NOT_HERE));
    };
    if held {
        crate::room_disk::inbox_held(room, op)
    } else {
        crate::room_disk::inbox(room, op)
    }
}

/// Done, or refused saying why.
fn done_or_refused(result: Result<(), String>) -> Reply {
    match result {
        Ok(()) => Reply::Done,
        Err(reason) => Reply::Refused { reason },
    }
}

/// Does `op` to the Room's skills, through the live session or directly,
/// and answers it on `stream`: a put's files are read from it first.
fn skills_told(
    stream: &UnixStream,
    op: SkillsRequest,
    policy: &Policy,
    keeper: Option<&Keeper>,
    sessions: &Sessions,
) -> Result<(), Error> {
    let op = match op {
        SkillsRequest::Held => Ok(InboxOp::SkillsHeld),
        SkillsRequest::Put {
            name,
            digest,
            files,
        } => read_skill(stream, &files).map(|files| InboxOp::SkillPut {
            name,
            digest,
            files,
        }),
        SkillsRequest::Remove { name } => Ok(InboxOp::SkillRemove { name }),
    };
    inbox_told(stream, op, policy, keeper, sessions)
}

/// What the spawner answered a skills request (WO-046): the skills the
/// Room holds, or done.
///
/// # Errors
///
/// Its refusal, or an answer out of step.
fn skills_reply(reply: Reply) -> Result<Option<Vec<crate::room_disk::HeldSkillEntry>>, String> {
    match reply {
        Reply::RoomSkills { held } => Ok(Some(held)),
        Reply::Done => Ok(None),
        Reply::Refused { reason } => Err(reason),
        Reply::Started { .. }
        | Reply::Exited { .. }
        | Reply::RoomDisk { .. }
        | Reply::RoomJob { .. }
        | Reply::RoomOutput { .. }
        | Reply::RoomPage { .. }
        | Reply::RoomFound { .. }
        | Reply::RoomChanged { .. }
        | Reply::RoomPlaced { .. }
        | Reply::RoomInbox { .. }
        | Reply::RoomTook { .. }
        | Reply::RoomListed { .. } => Err(String::from("the spawner answered out of step")),
    }
}

/// Reads a skill's files, sized as `files` says, in order: at most
/// [`hatchling_sys::room_skills::SKILL_BYTES`] together.
fn read_skill(
    stream: &UnixStream,
    files: &[(String, usize)],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let total = files
        .iter()
        .map(|(_, size)| *size)
        .fold(0usize, usize::saturating_add);
    if total > hatchling_sys::room_skills::SKILL_BYTES
        || files.len() > hatchling_sys::room_skills::SKILL_FILES
    {
        return Err(String::from(
            "a skill holds at most 64 files and 1 MiB in the Room",
        ));
    }
    let mut read = Vec::with_capacity(files.len());
    for (path, size) in files {
        let bytes = read_sized(
            stream,
            *size,
            hatchling_sys::room_skills::SKILL_BYTES,
            || String::from("a skill holds at most 1 MiB in the Room"),
        )?;
        read.push((path.clone(), bytes));
    }
    Ok(read)
}

/// The largest file the Room's inbox takes.
const INBOX_FILE_BYTES: usize = hatchling_sys::room_inbox::FILE_BYTES;

/// What the error of a put starts with whose file may be in the Room's inbox:
/// it was sent and never answered, or it couldn't be taken out again.
pub(crate) const INBOX_UNHEARD: &str =
    "it isn't known whether the file was put in the Room's inbox";

/// Why a file is refused the Room's inbox for its size.
fn inbox_too_large() -> String {
    String::from(hatchling_sys::room_inbox::TOO_LARGE)
}

/// The largest delivery the spawner writes: a harness's patch of a whole
/// work tree, as it was and as it is (twice
/// [`crate::harness::MAX_WORK_BYTES`]), with room for its headers.
pub(crate) const MAX_DELIVERY_BYTES: usize = 24 * 1024 * 1024;

/// How much of a delivery each frame carries: well inside a frame.
const DELIVERY_CHUNK: usize = 32 * 1024;
const _: () = assert!(DELIVERY_CHUNK <= hatchling_core::MAX_FRAME_BYTES);

/// Why a delivery is refused for its size.
fn too_large() -> String {
    format!("a delivery larger than {MAX_DELIVERY_BYTES} bytes")
}

/// The `size` bytes of a delivery, read from the frames that carry them:
/// no more and no fewer, and never more than [`MAX_DELIVERY_BYTES`].
///
/// # Errors
///
/// Why not: too large, frames that don't add up to `size`, or a broker
/// gone.
fn read_delivery(stream: &UnixStream, size: usize) -> Result<Vec<u8>, String> {
    read_sized(stream, size, MAX_DELIVERY_BYTES, too_large)
}

/// The largest cell spec the spawner takes: several times what the longest
/// chat, or a night's records, make of one.
const MAX_SPEC_BYTES: usize = 1024 * 1024;

/// Why a cell's spec is refused for its size.
fn spec_too_large() -> String {
    format!("a cell spec larger than {MAX_SPEC_BYTES} bytes")
}

/// The cell spec of `size` bytes, read from the frames that carry it.
///
/// # Errors
///
/// Why not, as [`read_sized`] says, or that it isn't text.
fn read_spec(stream: &UnixStream, size: usize) -> Result<String, String> {
    let bytes = read_sized(stream, size, MAX_SPEC_BYTES, spec_too_large)?;
    String::from_utf8(bytes).map_err(|_| String::from("a cell spec that isn't text"))
}

/// [`read_delivery`], held to `most` bytes, and refused with what
/// `too_large` says past them.
fn read_sized(
    stream: &UnixStream,
    size: usize,
    most: usize,
    too_large: fn() -> String,
) -> Result<Vec<u8>, String> {
    if size > most {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(size);
    while bytes.len() < size {
        let frame = read_frame(stream).map_err(|error| gone(error).to_string())?;
        if frame.is_empty() || bytes.len() + frame.len() > size {
            return Err(format!("what came isn't the {size} bytes it said"));
        }
        bytes.extend_from_slice(&frame);
    }
    Ok(bytes)
}

/// Writes an approved delivery, `bytes`, into the workspace as a new file
/// `name`, for the owner, who is given it (the owner's choice,
/// 2026-10-24): only into the configured workspace, a directory of the
/// owner's, under a workspace name, never over a file.
///
/// # Errors
///
/// Why not.
fn deliver(policy: &Policy, name: &str, bytes: &[u8]) -> Result<(), String> {
    let workspace = policy
        .workspace
        .as_ref()
        .ok_or_else(|| String::from("no workspace is configured"))?;
    if !crate::artifact_ops::is_workspace_name(name) {
        return Err(format!("{name:?} isn't a workspace name"));
    }
    hatchling_sys::write_new_file_for(workspace, name, bytes, policy.owner)
        .map_err(|error| error.to_string())
}

/// Gives a harness's trees, `dirs`, to its cell on the cell's own ids
/// (`own` mode), takes them back for the broker, or empties them. Only trees in the
/// broker's harness run directories ([`Paths::harness_tree`]), given only
/// to the configured cell's identity, `cell` (uid and gid), or taken back
/// to the broker's; each opened beneath the broker's temp directory
/// without following a link.
///
/// # Errors
///
/// Why not, for the first tree refused or not changed.
fn own_trees(
    policy: &Policy,
    op: TreeOp,
    dirs: &[PathBuf],
    cell: (u32, u32),
) -> Result<(), String> {
    let trees = trees_for(policy, dirs, cell, Mapping::Direct)?;
    let broker = (policy.paths.owner, policy.paths.group);
    for (dir, beneath) in dirs.iter().zip(&trees) {
        op.apply(&policy.paths.temp, beneath, broker, cell)
            .map_err(|error| format!("{} {}: {error}", op.name(), dir.display()))?;
    }
    Ok(())
}

/// Gives the harness trees `dirs` to the cell `cell`, a cell on the
/// owner's subordinate ids, or takes them back, through the tree helper:
/// held to the policy as [`own_trees`] is (#690). A broker that asked for
/// the subordinate path, on a spawner configured for direct ids, is
/// refused; so are any ids but the configured cell's, and any directory
/// but a harness's tree. The helper opens each beneath the broker's temp
/// directory too, without following a link.
///
/// # Errors
///
/// Why not: refused by [`trees_for`], or the helper's failure.
fn subordinate_trees(
    policy: &Policy,
    program: &Path,
    op: TreeOp,
    dirs: &[PathBuf],
    cell: (u32, u32),
) -> Result<(), String> {
    let trees = trees_for(policy, dirs, cell, Mapping::Subordinate)?;
    let trees: Vec<&Path> = trees.iter().map(PathBuf::as_path).collect();
    crate::harness_tree::change_trees(
        program,
        op,
        &policy.paths.temp,
        &trees,
        policy.skill.identity,
    )
}

/// The trees `dirs` a request may change for the cell `cell`, its ids
/// mapped as `mapping`, each beneath the broker's temp directory: every
/// one checked before any is changed. Only the configured cell's
/// identity, and only its configured mapping; only a harness's tree.
///
/// # Errors
///
/// Why not, for the first refused.
fn trees_for(
    policy: &Policy,
    dirs: &[PathBuf],
    cell: (u32, u32),
    mapping: Mapping,
) -> Result<Vec<PathBuf>, String> {
    let configured = policy.skill.identity;
    if cell != (configured.principal, configured.group) || configured.mapping != mapping {
        return Err(String::from(
            "the trees' cell isn't the configured cell's identity",
        ));
    }
    dirs.iter()
        .map(|dir| policy.paths.harness_tree(dir))
        .collect()
}

/// Why `stdio`, a helper's stdin, stdout and stderr, can't be its cell's,
/// if it can't.
///
/// They become the cell's stdio: streams only, never a place the cell
/// could open the host's files under, or a way into another service. Its
/// output may also go to a log, a terminal or the journal.
fn check_stdio(stdio: [&OwnedFd; 3]) -> Result<(), String> {
    for ((name, output), fd) in [("stdin", false), ("stdout", true), ("stderr", true)]
        .into_iter()
        .zip(stdio)
    {
        match hatchling_sys::stdio_kind(fd.as_fd()) {
            Ok(kind) if kind.output_only() && !output => {
                return Err(format!(
                    "the helper's {name}: {kind:?} is for output, and this is the cell's input"
                ));
            }
            Ok(_) => {}
            Err(error) => return Err(format!("the helper's {name}: {error}")),
        }
    }
    Ok(())
}

/// Starts `helper` for `spec` and supervises it on `stream` until it ends
/// (reporting how) or the broker asks for a kill, or goes.
///
/// The helper runs in a directory of the spawner's own ([`HelperDir`]):
/// its spec is written there, and it stages its cell there. Nothing of
/// the broker's is written to, by root, under a name the broker could
/// change meanwhile (WO-017).
fn serve_helper(
    stream: &UnixStream,
    program: &Path,
    policy: &Policy,
    (helper, spec): (HelperKind, &str),
    descriptors: Vec<OwnedFd>,
    keeper: Option<&Keeper>,
) -> Result<(), Error> {
    let refuse = |reason: String| send(stream, &Reply::Refused { reason });
    let checked = serde_json::from_str::<CellConfig>(spec)
        .map_err(|_| String::from("it isn't a cell spec"))
        .and_then(|mut config| {
            resolve_paths(&mut config)?;
            policy.check(helper, &config).map(|()| config)
        });
    let config = match checked {
        Ok(config) => config,
        Err(why) => {
            log_refused_spec(helper, &why);
            return refuse(format!("the spawner refused the spec: {why}"));
        }
    };
    // The cell's group, made here in the delegated one with the configured
    // limits, is held until the helper has ended, then ended with whatever
    // is left in it.
    let (config, group) = match config.supervised_cgroup() {
        Ok(grouped) => grouped,
        Err(error) => return refuse(format!("cannot make the cell's group: {error}")),
    };
    let spec = match serde_json::to_string(&config) {
        Ok(spec) => spec,
        Err(error) => return refuse(format!("cannot write the cell spec: {error}")),
    };
    let [stdin, stdout, stderr]: [OwnedFd; 3] = match descriptors.try_into() {
        Ok(stdio) => stdio,
        Err(_) => return refuse(String::from("a helper takes three descriptors")),
    };
    if let Err(refused) = check_stdio([&stdin, &stdout, &stderr]) {
        tracing::warn!(?helper, %refused, "refused a helper's stdio");
        return refuse(refused);
    }
    // A cell with a vault channel: the helper hands its channels to the
    // spawner, which passes its connection on to the broker and its vault
    // channel to the keeper (WO-031). The broker never holds that end.
    let (stdin, relay) = match (vault_named(&config), keeper) {
        (None, _) => (stdin, None),
        (Some(_), None) => return refuse(String::from("no keeper takes a vault channel")),
        (Some(named), Some(keeper)) => match UnixStream::pair() {
            Ok((ours, theirs)) => {
                let relay = (ours, UnixStream::from(stdin), Arc::clone(keeper), named);
                (OwnedFd::from(theirs), Some(relay))
            }
            Err(error) => return refuse(format!("cannot make the helper's relay: {error}")),
        },
    };
    let helper_dir = match HelperDir::make() {
        Ok(dir) => dir,
        Err(reason) => return refuse(reason),
    };
    let args = match spec_args(helper.subcommand(), &helper_dir.0, &spec) {
        Ok(args) => args,
        Err(reason) => return refuse(reason),
    };
    let spawned = Command::new(program)
        .args(args)
        .env("TMPDIR", &helper_dir.0)
        // A helper watches its parent, and ends with it: here, the
        // spawner, which ends when the broker does.
        .env(BROKER_PID_ENV, std::process::id().to_string())
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn();
    let std_child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return refuse(format!("cannot start {}: {error}", program.display()));
        }
    };
    // Just spawned and unreaped: its pid can't name another process.
    let supervised = i32::try_from(std_child.id())
        .ok()
        .and_then(hatchling_sys::ChildPid::new)
        .ok_or_else(|| String::from("its pid isn't one"))
        .and_then(|pid| {
            hatchling_sys::Child::new(pid)
                .map(|child| (child, pid.get()))
                .map_err(|error| error.to_string())
        });
    let (child, pid) = match supervised {
        Ok(supervised) => supervised,
        Err(reason) => {
            let mut std_child = std_child;
            let _ = std_child.kill();
            let _ = std_child.wait();
            return refuse(format!("cannot supervise the helper: {reason}"));
        }
    };
    drop(std_child);
    let made = group.as_ref().map(|group| group.path().to_path_buf());
    send(stream, &Reply::Started { pid, group: made })?;
    if let Some((relay, handoff, keeper, named)) = relay {
        std::thread::spawn(move || {
            if let Err(reason) = relay_channels(&relay, &handoff, &keeper, &named) {
                tracing::warn!(cell = ?named.cell, ?reason, "a cell's channels weren't passed on");
            }
        });
    }
    // Its group is ended, and its directory removed, before the broker
    // hears the helper has: by then nothing of its cell is left.
    supervise(stream, &child, move || drop((group, helper_dir)))
}

/// The spawner's end of its channel with the vault keeper, shared by its
/// connections' threads.
type Keeper = Arc<Mutex<UnixStream>>;

/// Logs a spec refused for `why`. Escaped: a reason can quote a path the
/// spec named, and the spawner doesn't take the broker's word for anything.
fn log_refused_spec(helper: HelperKind, why: &str) {
    tracing::warn!(?helper, ?why, "refused a cell spec");
}

/// How `config`'s vault channel is named to the keeper, when it has one:
/// with its cell, its uid, and the profile a browser cell is started for,
/// whose sign-ins it may be filled with (WO-031).
fn vault_named(config: &CellConfig) -> Option<crate::keeper::CellChannel> {
    config
        .sign_ins_for
        .clone()
        .filter(|_| config.has_vault_channel())
        .map(|profile| crate::keeper::CellChannel {
            cell: config.cell_id.clone(),
            uid: config.uid_base,
            profile,
        })
}

/// Passes on a helper's channels as it hands them over on `relay`: its
/// cell's connection to `handoff`, the broker's, then its cell's vault
/// channel to `keeper`, named as `named` says. Each is waited for within
/// [`START_TIMEOUT`], and no copy is kept.
///
/// # Errors
///
/// Why one wasn't passed on.
fn relay_channels(
    relay: &UnixStream,
    handoff: &UnixStream,
    keeper: &Mutex<UnixStream>,
    named: &crate::keeper::CellChannel,
) -> Result<(), String> {
    relay
        .set_read_timeout(Some(START_TIMEOUT))
        .map_err(|error| format!("cannot bound the helper's handover: {error}"))?;
    let take = |what: &str| {
        hatchling_sys::net::recv_fd(relay.as_fd())
            .map_err(|error| format!("the helper didn't hand over its cell's {what}: {error}"))
    };
    let connection = take("connection")?;
    hatchling_sys::net::send_fd(handoff.as_fd(), connection.as_fd())
        .map_err(|error| format!("cannot pass the connection to the broker: {error}"))?;
    drop(connection);
    let vault = take("vault channel")?;
    let naming = serde_json::to_vec(named)
        .map_err(|error| format!("cannot name the vault channel: {error}"))?;
    let keeper = keeper
        .lock()
        .map_err(|_| String::from("an earlier handover to the keeper panicked"))?;
    write_frame(&keeper, &naming)
        .map_err(|error| format!("cannot name the vault channel to the keeper: {error}"))?;
    hatchling_sys::net::send_fd(keeper.as_fd(), vault.as_fd())
        .map_err(|error| format!("cannot hand the keeper the vault channel: {error}"))
}

/// A helper's own directory, made by the spawner in its own temp
/// directory, and removed, with what is in it, when dropped.
struct HelperDir(PathBuf);

impl HelperDir {
    /// A new one, private to the spawner's user, named at random.
    ///
    /// # Errors
    ///
    /// Why it can't be made.
    fn make() -> Result<Self, String> {
        let name = crate::approval::random_hex("hatchling-helper-")
            .map_err(|error| format!("cannot name the helper's directory: {error}"))?;
        let dir = std::env::temp_dir().join(name);
        hatchling_sys::create_private_dir(&dir)
            .map_err(|error| format!("cannot make the helper's directory: {error}"))?;
        Ok(Self(dir))
    }
}

impl Drop for HelperDir {
    fn drop(&mut self) {
        let _ = hatchling_sys::remove_dir_tree(&self.0);
    }
}

/// Supervises `child` on `stream`: reports how it ended, once `ended` has
/// run, and kills it when the broker asks, or goes. One thread watches
/// both, since a child's supervision is one thread's.
fn supervise(
    stream: &UnixStream,
    child: &hatchling_sys::Child,
    ended: impl FnOnce(),
) -> Result<(), Error> {
    let mut broker_here = true;
    loop {
        if let Some(status) = child.try_wait().map_err(gone)? {
            ended();
            return if broker_here {
                send(stream, &Reply::Exited { status })
            } else {
                Ok(())
            };
        }
        let fds = if broker_here {
            vec![stream.as_fd(), child.as_fd()]
        } else {
            vec![child.as_fd()]
        };
        let ready = hatchling_sys::wait_readable(&fds).map_err(gone)?;
        if broker_here && ready.first().copied().unwrap_or(false) {
            if let Some(frame) = read_frame_or_eof(stream).map_err(gone)? {
                if matches!(serde_json::from_slice(&frame), Ok(Request::Kill)) {
                    let _ = child.terminate();
                }
            } else {
                // The broker went: so does its helper.
                let _ = child.terminate();
                broker_here = false;
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the artifact operations' tests deliver through it"
)]
pub(crate) mod tests {
    use std::cell::Cell;
    use std::io::Read as _;

    use super::*;
    use crate::own_processes::{ENDED_EXIT, exit_when_one_ends, when_ended};

    thread_local! {
        /// The spawner this thread is given in place of the broker's own.
        pub(super) static STAND_IN: Cell<Option<&'static Spawner>> = const { Cell::new(None) };
    }

    /// Gives this thread, and no other test's, `spawner` as the broker's.
    /// It is kept to the end of the process, as the broker's own is.
    pub(crate) fn stand_in_here(spawner: Spawner) {
        STAND_IN.set(Some(Box::leak(Box::new(spawner))));
    }

    /// Takes the next thing asked of a spawner whose end is `theirs` about
    /// a Room job: the connection it is asked on, what is asked, and the
    /// job's name.
    pub(crate) fn asked_of_a_job(theirs: &UnixStream) -> (UnixStream, &'static str, String) {
        let limit = Duration::from_secs(10);
        let asked = hatchling_sys::wait_readable_for(&[theirs.as_fd()], limit).unwrap();
        assert_eq!(asked, [true], "nothing was asked of the spawner");
        let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
        stream.set_read_timeout(Some(limit)).unwrap();
        let request = serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
        let (what, job) = if let Request::RoomRun { run } = request {
            ("run", run.job)
        } else if let Request::RoomJob { job, .. } = request {
            ("job", job)
        } else if let Request::RoomStop { job } = request {
            ("stop", job)
        } else {
            unreachable!("asked {request:?}")
        };
        (stream, what, job.as_str().to_owned())
    }

    /// Answers on `stream` that there is no such job.
    pub(crate) fn no_such_job(stream: &UnixStream) {
        let none = Err(String::from(crate::room_session::NO_JOB));
        send(stream, &room_job_reply(none)).unwrap();
    }

    /// Answers on `stream` that `job` is still running.
    pub(crate) fn still_running(stream: &UnixStream, job: &str) {
        let job = RoomJob {
            job: job.parse().unwrap(),
            state: RoomJobState::Running { ran_ms: 1 },
        };
        let started = true;
        send(stream, &room_job_reply(Ok(RoomJobAnswer { started, job }))).unwrap();
    }

    /// A spawner, over a pair, writing deliveries into `workspace` for
    /// this process's own user, and the broker's end.
    pub(crate) fn delivering_to(workspace: &Path) -> (Spawner, std::thread::JoinHandle<()>) {
        let policy = Policy {
            workspace: Some(workspace.to_path_buf()),
            owner: hatchling_sys::euid(),
            ..policy()
        };
        serving_with("/bin/sh", policy)
    }

    /// A stand-in for a spawner whose room disk is open: it answers every
    /// ask for how that is, and nothing else.
    pub(crate) fn with_an_open_disk() -> Spawner {
        use crate::room_disk::{RoomDiskOp, RoomDiskState, RoomDiskStatus};
        let (ours, theirs) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            while let Ok(asked) = hatchling_sys::net::recv_fd(theirs.as_fd()) {
                let stream = UnixStream::from(asked);
                let request = serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                let Request::RoomDisk {
                    op: RoomDiskOp::Status,
                } = request
                else {
                    unreachable!("asked {request:?}");
                };
                let status = RoomDiskStatus {
                    state: RoomDiskState::Open,
                    cap: 1,
                    image_bytes: None,
                    on_disk: None,
                    used: None,
                    free: None,
                    host_free: None,
                };
                send(&stream, &Reply::RoomDisk { status }).unwrap();
            }
        });
        Spawner::over(ours)
    }

    /// A stand-in for a spawner that answers each ask for a job's output, or
    /// for a file, with what was asked.
    pub(crate) fn saying_what_is_asked() -> Spawner {
        let (ours, theirs) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            while let Ok(asked) = hatchling_sys::net::recv_fd(theirs.as_fd()) {
                let stream = UnixStream::from(asked);
                let request = serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                if let Request::RoomOutput {
                    job,
                    stream: of,
                    end,
                } = request
                {
                    let bytes = format!("{} {of:?} {end:?}", job.as_str()).into_bytes();
                    send(&stream, &Reply::RoomOutput { bytes }).unwrap();
                } else if let Request::RoomTake { path } = request {
                    let size = path.len();
                    send(&stream, &Reply::RoomTook { size }).unwrap();
                    write_frame(&stream, path.as_bytes()).unwrap();
                } else {
                    unreachable!("asked {request:?}");
                }
            }
        });
        Spawner::over(ours)
    }

    /// A spawner serving `program` as every helper, over a pair, and the
    /// broker's end.
    fn serving(program: &str) -> (Spawner, std::thread::JoinHandle<()>) {
        serving_with(program, policy())
    }

    /// [`serving`], held to `policy`.
    fn serving_with(program: &str, policy: Policy) -> (Spawner, std::thread::JoinHandle<()>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from(program), policy));
        let served = std::thread::spawn(move || serve(&theirs, &held, None));
        (Spawner::over(ours), served)
    }

    /// A delivery is read whole from the frames that carry it, and refused
    /// when they don't add up to the size said, when its size is past the
    /// bound, or when the broker is gone.
    #[test]
    fn a_delivery_is_read_from_its_frames() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        // A read that waits past its frames fails, never hangs.
        theirs
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        for chunk in [&b"ab"[..], b"cd"] {
            write_frame(&ours, chunk).unwrap();
        }
        assert_eq!(read_delivery(&theirs, 4).unwrap(), b"abcd");
        assert_eq!(read_delivery(&theirs, 0).unwrap(), b"");
        write_frame(&ours, b"abc").unwrap();
        assert!(
            read_delivery(&theirs, 2)
                .unwrap_err()
                .contains("isn't the 2 bytes")
        );
        assert!(
            read_delivery(&theirs, MAX_DELIVERY_BYTES + 1)
                .unwrap_err()
                .contains("larger than")
        );
        drop(ours);
        assert!(read_delivery(&theirs, 1).is_err(), "the broker gone");
    }

    /// A file for the Room's inbox past its bound is refused before
    /// anything is sent; one whose frames don't add up to the size said,
    /// or that says a size past the bound, is refused by the spawner, and
    /// nothing reaches the session.
    #[test]
    fn a_file_for_the_inbox_is_held_to_its_bound_and_its_frames() {
        use crate::room_session::tests::stand_ins;
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let large = vec![b'x'; INBOX_FILE_BYTES + 1];
        assert_eq!(
            spawner.room_inbox_put("large", &large),
            Err(String::from(hatchling_sys::room_inbox::TOO_LARGE))
        );
        for (size, frames, refusal) in [
            (3, vec![&b"abcd"[..]], "isn't the 3 bytes"),
            (4, vec![&b"ab"[..], &b""[..]], "isn't the 4 bytes"),
            (
                INBOX_FILE_BYTES + 1,
                Vec::new(),
                hatchling_sys::room_inbox::TOO_LARGE,
            ),
        ] {
            let stream = spawner.connect().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let stem = String::from("lied");
            send(&stream, &Request::RoomInboxPut { stem, size }).unwrap();
            for frame in frames {
                write_frame(&stream, frame).unwrap();
            }
            let reply = receive(&stream).unwrap();
            assert!(
                matches!(&reply, Reply::Refused { reason } if reason.contains(refusal)),
                "{reply:?}"
            );
        }
        // The largest file the inbox takes is sent, and reaches the inbox
        // (no Room disk is here to take it).
        let most = vec![b'x'; INBOX_FILE_BYTES];
        let said = spawner.room_inbox_put("most", &most).unwrap_err();
        assert!(said.contains("no room disk here"), "{said}");
        assert_eq!(started.load(Ordering::SeqCst), 0, "a put started a session");
        drop(spawner);
        served.join().unwrap();
    }

    /// A file for the inbox of many frames, put through `spawner`, reaches
    /// the stand-in session of `generation` whole.
    fn reaches_the_session_whole(spawner: &Spawner, generation: usize) {
        let file: Vec<u8> = (0..100 * 1024_u32)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        assert_eq!(
            spawner.room_inbox_put("notes", &file),
            Err(format!("session {generation} put notes {}", file.len()))
        );
    }

    /// A spawner that doesn't answer about trees or the room disk within
    /// its wait is given up on (#1226). Milliseconds stand for its minutes.
    #[test]
    fn a_spawner_that_doesnt_answer_in_time_is_given_up_on() {
        assert_eq!(TREES_TIMEOUT, Duration::from_secs(150));
        assert_eq!(ROOM_DISK_TIMEOUT, Duration::from_secs(1500));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let quiet = std::thread::spawn(move || {
            let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
            std::thread::sleep(Duration::from_secs(3));
            drop(stream);
        });
        let spawner = Spawner::over(ours);
        let stream = spawner.connect_within(Duration::from_millis(300)).unwrap();
        let started = Instant::now();
        assert!(receive(&stream).is_err());
        // A socket's wait counts in the kernel's ticks, and can end a little early.
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(started.elapsed() < Duration::from_secs(3), "at its wait");
        quiet.join().unwrap();
    }

    /// A file sent whole for the inbox and never answered is said not to
    /// be known either way: the spawner may have put it.
    #[test]
    fn a_put_never_answered_isnt_known_either_way() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let silent = std::thread::spawn(move || {
            let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
            let request: Request = serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
            let Request::RoomInboxPut { stem, size } = request else {
                unreachable!("not a put: {request:?}");
            };
            let bytes = read_sized(&stream, size, INBOX_FILE_BYTES, inbox_too_large).unwrap();
            (stem, bytes)
        });
        let spawner = Spawner::over(ours);
        let said = spawner.room_inbox_put("notes", b"abc").unwrap_err();
        assert!(said.starts_with(INBOX_UNHEARD), "{said}");
        assert_eq!(
            silent.join().unwrap(),
            (String::from("notes"), b"abc".to_vec())
        );
    }

    /// A file sent whole for the inbox, and answered with something that's no
    /// answer to it: it may be there, so that's what is said. A refusal is
    /// passed on as it is.
    #[test]
    fn a_put_answered_out_of_step_isnt_known_either_way() {
        for (reply, is_known) in [
            (Reply::Done, false),
            (Reply::RoomInbox { files: Vec::new() }, false),
            (done_or_refused(Err(String::from("full"))), true),
        ] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let odd = std::thread::spawn(move || {
                let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
                read_frame(&stream).unwrap();
                read_sized(&stream, 3, INBOX_FILE_BYTES, inbox_too_large).unwrap();
                send(&stream, &reply).unwrap();
            });
            let spawner = Spawner::over(ours);
            let said = spawner.room_inbox_put("notes", b"abc").unwrap_err();
            odd.join().unwrap();
            assert_eq!(said.starts_with(INBOX_UNHEARD), !is_known, "{said}");
            assert_eq!(said == "full", is_known, "{said}");
        }
    }

    /// The inbox's list and a removal are asked as one request each, and
    /// answered as the spawner answers: its files, done, or why not.
    #[test]
    fn the_inbox_is_listed_and_a_file_removed_as_the_spawner_answers() {
        use crate::room_disk::InboxEntry;
        let answering = |reply: Reply| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let served = std::thread::spawn(move || {
                let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
                let request: Request =
                    serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                send(&stream, &reply).unwrap();
                format!("{request:?}")
            });
            (Spawner::over(ours), served)
        };
        let file = InboxEntry {
            name: String::from("0001-a"),
            bytes: 3,
        };
        let (spawner, asked) = answering(Reply::RoomInbox {
            files: vec![file.clone()],
        });
        assert_eq!(spawner.room_inbox_list(), Ok(vec![file]));
        // Each was asked: the spawner's end of the connection is let go
        // first, so one never asked can't wait on it.
        drop(spawner);
        assert_eq!(asked.join().unwrap(), "RoomInboxList");
        let (spawner, asked) = answering(Reply::Done);
        assert_eq!(spawner.room_inbox_remove("0001-a"), Ok(()));
        drop(spawner);
        assert_eq!(
            asked.join().unwrap(),
            "RoomInboxRemove { name: \"0001-a\" }"
        );
        for reply in [
            Reply::Refused {
                reason: String::from("no file of that name"),
            },
            Reply::Done,
        ] {
            let (spawner, _asked) = answering(reply);
            assert!(spawner.room_inbox_list().is_err());
        }
        for reply in [
            Reply::Refused {
                reason: String::from("no file of that name"),
            },
            Reply::RoomInbox { files: Vec::new() },
        ] {
            let (spawner, _asked) = answering(reply);
            assert!(spawner.room_inbox_remove("0001-a").is_err());
        }
    }

    /// A spawner that ends is seen to, and what waits on its end runs (#1239).
    ///
    /// One a test plays never ends.
    #[test]
    fn a_spawner_that_ends_is_seen_to() {
        // `sleep spawner` refuses its argument: a spawner that ends at once.
        let spawner = Spawner::start_with(Command::new("sleep"), None).unwrap();
        let (told, ended) = std::sync::mpsc::channel();
        when_ended(spawner.watch(), move || {
            let _ = told.send(());
        });
        ended
            .recv_timeout(Duration::from_secs(10))
            .expect("its end is told");
        assert!(spawner.ended());
        let (control, _theirs) = UnixStream::pair().unwrap();
        let played = Spawner::over(control);
        assert!(!played.ended());
        let (told, never) = std::sync::mpsc::channel();
        when_ended(played.watch(), move || {
            let _ = told.send(());
        });
        assert!(
            never.recv_timeout(Duration::from_millis(200)).is_err(),
            "a played spawner's end is never told"
        );
    }

    /// A spawner that runs is watched a moment before it's said to: one
    /// being killed closes its connections before it reads as ended, and
    /// the run that failed of it asks in between (#1239).
    #[test]
    fn a_spawner_that_runs_is_watched_a_moment_more() {
        let mut running = Command::new("sh");
        running
            .args(["-c", "sleep 5"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let spawner = Spawner::start_with(running, None).unwrap();
        let asked = Instant::now();
        assert!(!spawner.ended(), "it runs");
        assert!(asked.elapsed() >= LAST_MOMENTS, "{:?}", asked.elapsed());
    }

    /// A broker whose spawner ends ends too (#1239).
    ///
    /// With [`ENDED_EXIT`], so the service manager starts it again. In a
    /// process of its own: this test's binary again, as the broker.
    #[test]
    fn the_broker_ends_once_its_spawner_has() {
        const AS_BROKER: &str = "HATCHLING_TEST_SPAWNER_ENDS";
        if std::env::var_os(AS_BROKER).is_some() {
            // `sleep spawner` ends at once; past a bound, this broker
            // didn't end with it.
            assert!(!ended(), "no spawner yet");
            install(Spawner::start_with(Command::new("sleep"), None).unwrap()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !ended() {
                assert!(Instant::now() < deadline, "its end is never seen");
                std::thread::sleep(Duration::from_millis(5));
            }
            exit_when_one_ends();
            std::thread::sleep(Duration::from_secs(30));
            hatchling_sys::exit_child(1);
        }
        let started = Instant::now();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "spawner::tests::the_broker_ends_once_its_spawner_has",
                "--nocapture",
            ])
            .env(AS_BROKER, "1")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(ENDED_EXIT));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// A spawner that can't be reached is lost: it's told the broker is
    /// gone, so it ends, and it counts as ended at once (#1239).
    #[test]
    fn a_spawner_that_cant_be_reached_is_ended() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let spawner = Spawner::over(ours);
        let _held = spawner.connect().unwrap();
        assert!(!spawner.ended(), "it's reached");
        // It takes no more connections, though its end is open: what it
        // sends still goes.
        theirs.shutdown(std::net::Shutdown::Read).unwrap();
        let mut sends = &theirs;
        std::io::Write::write_all(&mut sends, b"x").unwrap();
        assert!(spawner.connect().is_err());
        assert!(spawner.ended());
        assert!(
            std::io::Write::write_all(&mut sends, b"x").is_err(),
            "the broker's end is closed, so the spawner ends"
        );
    }

    /// The Room's skills are asked as one request each, and answered as
    /// the spawner answers: what it holds, done, or why not; an answer out
    /// of step is refused. The broker's refresh reaches it through them.
    #[test]
    fn the_rooms_skills_are_asked_and_answered_as_the_spawner_answers() {
        use crate::room_disk::HeldSkillEntry;
        use crate::skill_room::RoomSkills as _;
        let answering = |reply: Reply| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let served = std::thread::spawn(move || {
                let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
                let request: Request =
                    serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                let mut sent = Vec::new();
                if let Request::RoomSkills {
                    op: SkillsRequest::Put { files, .. },
                } = &request
                {
                    for (_, size) in files {
                        sent.push(read_sized(&stream, *size, 1 << 20, String::new).unwrap());
                    }
                }
                send(&stream, &reply).unwrap();
                (format!("{request:?}"), sent)
            });
            (Spawner::over(ours), served)
        };
        let held = HeldSkillEntry {
            name: String::from("notes"),
            digest: "a".repeat(64),
        };
        let (spawner, asked) = answering(Reply::RoomSkills {
            held: vec![held.clone()],
        });
        assert_eq!(spawner.held(), Ok(vec![held]));
        drop(spawner);
        assert_eq!(asked.join().unwrap().0, "RoomSkills { op: Held }");
        let files = vec![
            (String::from("SKILL.md"), b"# Steps\n".to_vec()),
            (String::from("a.py"), b"print(1)\n".to_vec()),
        ];
        let (spawner, asked) = answering(Reply::Done);
        assert_eq!(spawner.put("notes", "d", &files), Ok(()));
        drop(spawner);
        let (said, sent) = asked.join().unwrap();
        assert_eq!(
            said,
            "RoomSkills { op: Put { name: \"notes\", digest: \"d\", files: [(\"SKILL.md\", 8), (\"a.py\", 9)] } }"
        );
        assert_eq!(sent, [b"# Steps\n".to_vec(), b"print(1)\n".to_vec()]);
        let (spawner, asked) = answering(Reply::Done);
        assert_eq!(spawner.remove("notes"), Ok(()));
        drop(spawner);
        assert_eq!(
            asked.join().unwrap().0,
            "RoomSkills { op: Remove { name: \"notes\" } }"
        );
        // Refusals carry their reason; an answer out of step is refused.
        let refused = || Reply::Refused {
            reason: String::from("the disk isn't open"),
        };
        let (spawner, _asked) = answering(refused());
        assert_eq!(spawner.held(), Err(String::from("the disk isn't open")));
        let (spawner, _asked) = answering(Reply::Done);
        assert!(spawner.held().unwrap_err().contains("out of step"));
        let (spawner, _asked) = answering(Reply::RoomSkills { held: Vec::new() });
        assert!(
            spawner
                .put("notes", "d", &files)
                .unwrap_err()
                .contains("out of step")
        );
        let (spawner, _asked) = answering(Reply::RoomSkills { held: Vec::new() });
        assert!(spawner.remove("notes").unwrap_err().contains("out of step"));
        let (spawner, _asked) = answering(refused());
        assert_eq!(
            spawner.remove("notes"),
            Err(String::from("the disk isn't open"))
        );
        let (spawner, _asked) = answering(Reply::Started {
            pid: 1,
            group: None,
        });
        assert!(spawner.held().unwrap_err().contains("out of step"));
    }

    /// A skill for the Room past its bounds is refused by the spawner, of
    /// files or bytes; one exactly at them is read whole and handed on;
    /// frames that don't add up to the sizes said are refused.
    #[test]
    fn a_skill_for_the_room_is_held_to_its_bounds_and_its_frames() {
        use crate::room_session::tests::stand_ins;
        use hatchling_sys::room_skills::{SKILL_BYTES, SKILL_FILES};
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let ask = |files: Vec<(String, usize)>, frames: Vec<Vec<u8>>| {
            let stream = spawner.connect().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let op = SkillsRequest::Put {
                name: String::from("notes"),
                digest: "a".repeat(64),
                files,
            };
            send(&stream, &Request::RoomSkills { op }).unwrap();
            for frame in frames {
                write_frame(&stream, &frame).unwrap();
            }
            let reply = receive(&stream).unwrap();
            if let Reply::Refused { reason } = reply {
                reason
            } else {
                format!("{reply:?}")
            }
        };
        let many = |count: usize| (0..count).map(|n| (format!("f{n}"), 0)).collect::<Vec<_>>();
        let bound = "a skill holds at most 64 files and 1 MiB in the Room";
        assert_eq!(
            ask(vec![(String::from("big"), SKILL_BYTES + 1)], Vec::new()),
            bound
        );
        assert_eq!(ask(many(SKILL_FILES + 1), Vec::new()), bound);
        assert!(
            ask(vec![(String::from("a"), 3)], vec![b"abcd".to_vec()]).contains("isn't the 3 bytes")
        );
        // Exactly at the bounds: read whole and handed on (no Room disk is
        // here to take it).
        let full = vec![b'x'; SKILL_BYTES];
        let said = ask(
            vec![(String::from("full"), SKILL_BYTES)],
            full.chunks(DELIVERY_CHUNK).map(<[u8]>::to_vec).collect(),
        );
        assert!(said.contains("no room disk here"), "{said}");
        assert!(ask(many(SKILL_FILES), Vec::new()).contains("no room disk here"));
        // A list and a removal reach the disk too.
        for op in [
            SkillsRequest::Held,
            SkillsRequest::Remove {
                name: String::from("notes"),
            },
        ] {
            let stream = spawner.connect().unwrap();
            send(&stream, &Request::RoomSkills { op }).unwrap();
            let said = receive(&stream).unwrap();
            assert!(
                matches!(&said, Reply::Refused { reason } if reason.contains("no room disk here")),
                "{said:?}"
            );
        }
        assert_eq!(
            started.load(Ordering::SeqCst),
            0,
            "a skill started a session"
        );
        drop(spawner);
        served.join().unwrap();
    }

    /// Done or refused, as a result says.
    #[test]
    fn a_result_is_answered_done_or_refused() {
        assert!(matches!(done_or_refused(Ok(())), Reply::Done));
        assert!(matches!(
            done_or_refused(Err(String::from("no"))),
            Reply::Refused { reason } if reason == "no"
        ));
    }

    /// The spawner writes an approved delivery into the workspace, as a
    /// new file of the owner's; a name that isn't a workspace name, a file
    /// already there, a delivery too large, and no workspace configured
    /// are each refused.
    #[test]
    fn a_delivery_is_written_into_the_workspace_for_its_owner() {
        use std::os::unix::fs::MetadataExt as _;
        let workspace = run_dir("workspace");
        let me = hatchling_sys::euid();
        let (spawner, served) = delivering_to(&workspace);
        spawner.deliver("report.md", b"hello").unwrap();
        let written = workspace.join("report.md");
        assert_eq!(std::fs::read(&written).unwrap(), b"hello");
        assert_eq!(std::fs::metadata(&written).unwrap().uid(), me);
        assert!(
            spawner.deliver("report.md", b"again").is_err(),
            "over a file"
        );
        assert_eq!(std::fs::read(&written).unwrap(), b"hello");
        assert!(
            spawner
                .deliver("../escape", b"x")
                .unwrap_err()
                .contains("isn't a workspace name")
        );
        // Carried in many frames, and whole.
        let patch: Vec<u8> = (0..100 * 1024_u32)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        spawner.deliver("harness-1.patch", &patch).unwrap();
        assert_eq!(
            std::fs::read(workspace.join("harness-1.patch")).unwrap(),
            patch
        );
        spawner.deliver("empty", b"").unwrap();
        assert_eq!(std::fs::read(workspace.join("empty")).unwrap(), b"");
        let large = vec![b'x'; MAX_DELIVERY_BYTES + 1];
        assert!(
            spawner
                .deliver("large", &large)
                .unwrap_err()
                .contains("larger than")
        );
        assert!(!workspace.join("large").exists());
        // Frames that don't add up to the size said, or a size past the
        // bound, are refused, and nothing is written.
        for (size, frames, refusal) in [
            (3, vec![&b"abcd"[..]], "isn't the 3 bytes"),
            (4, vec![&b"ab"[..], &b""[..]], "isn't the 4 bytes"),
            (MAX_DELIVERY_BYTES + 1, Vec::new(), "larger than"),
        ] {
            let stream = spawner.connect().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let name = String::from("lied");
            send(&stream, &Request::Deliver { name, size }).unwrap();
            for frame in frames {
                write_frame(&stream, frame).unwrap();
            }
            let reply = receive(&stream).unwrap();
            assert!(
                matches!(&reply, Reply::Refused { reason } if reason.contains(refusal)),
                "{reply:?}"
            );
            assert!(!workspace.join("lied").exists());
        }
        drop(spawner);
        served.join().unwrap();
        let (spawner, served) = serving("/bin/sh");
        assert!(
            spawner
                .deliver("report.md", b"x")
                .unwrap_err()
                .contains("no workspace is configured")
        );
        drop(spawner);
        served.join().unwrap();
        std::fs::remove_dir_all(&workspace).unwrap();
    }

    /// With a delegated group, the spawner makes each cell's group in it,
    /// names it in the spec the helper reads, and ends it once the helper
    /// has ended, before it says so.
    #[test]
    fn the_spawner_makes_each_cells_group_and_ends_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let Some(base) = std::env::var_os("HATCHLING_TEST_CGROUP") else {
            assert!(!std::env::var("HATCHLING_REQUIRE_CGROUP").is_ok_and(|v| v == "1"));
            return;
        };
        let delegated = hatchling_sys::cgroup::CellCgroup::create(
            Path::new(&base),
            hatchling_sys::cgroup::CgroupLimits::default(),
        )
        .unwrap();
        let parent = delegated.path().to_path_buf();
        let dir = run_dir("groups");
        let program = dir.join("helper.sh");
        // The helper keeps a copy of its spec, joins its cell's group, and
        // leaves a sleeper there: ending the group takes killing it.
        let script = format!(
            r#"#!/bin/sh
cp "$2" {spec}
group=$(sed -n 's/.*"cgroup":"\([^"]*\)".*/\1/p' "$2")
echo $$ > "$group/cgroup.procs" || exit 3
sleep 30 </dev/null >/dev/null 2>&1 &
"#,
            spec = dir.join("spec.json").display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let policy = Policy {
            cgroup: Some(parent.clone()),
            ..policy()
        };
        let (spawner, served) = serving_with(program.to_str().unwrap(), policy);
        let mut config: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        config.cgroup = Some(parent.clone());
        let (stdio, _) = stdio();
        let process = spawner
            .helper(
                HelperKind::SkillCell,
                &serde_json::to_string(&config).unwrap(),
                stdio,
            )
            .unwrap();
        let said = process.group().map(Path::to_path_buf);
        let exit = process.wait_deadline(Duration::from_secs(10)).unwrap();
        // At once, as its end is heard: the group, its sleeper killed, is
        // gone already.
        let read: CellConfig =
            serde_json::from_str(&std::fs::read_to_string(dir.join("spec.json")).unwrap()).unwrap();
        let group = read.cgroup.unwrap();
        assert_eq!(said.as_deref(), Some(group.as_path()), "the broker is told");
        assert!(
            !group.exists(),
            "the cell's group outlived its helper's end"
        );
        assert_eq!(exit.code, 0, "the helper didn't join its group");
        assert_eq!(
            group.parent(),
            Some(hatchling_sys::cgroup::together(&parent).as_path()),
            "made in the delegated group"
        );
        drop((process, spawner));
        served.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        drop(delegated);
    }

    /// The policy of the cells the environment configures: what the
    /// tests' specs are built from.
    fn policy() -> Policy {
        let agent = agent_identity(&|key| crate::cell::env_value(std::env::var(key))).unwrap();
        Policy::of(&CellConfig::skill("policy").unwrap(), agent, paths(), None)
    }

    /// A script an owner approved reaches session 1 of `spawner` whole, with
    /// the command the spawner makes for it (WO-079).
    fn a_script_reaches_the_session(spawner: &Spawner) {
        let (_caller, waits) = UnixStream::pair().unwrap();
        let job = crate::room_job::tests::job("s-1");
        assert_eq!(
            spawner.room_script(&job, b"print(1)\n", &waits),
            Err(String::from(
                "session 1 given s-1 of 9 bytes, waited for 10 minutes, for python3 -I -B -u /workspace/skills/.approved/script.py"
            ))
        );
    }

    /// Every request about the Room and its disk reaches the spawner's
    /// one session: done directly while there is none, answered by it once
    /// a command has started it. A command that isn't valid starts
    /// nothing. When the broker goes the session is ended and seen out
    /// before the spawner leaves, and nothing starts after.
    #[test]
    fn room_requests_reach_the_session_and_it_ends_with_the_broker() {
        use crate::room_disk::RoomDiskOp;
        use crate::room_job::tests::{job, run};
        use crate::room_session::tests::{stand_ins, stood_in};
        let (sessions, started, ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let said = spawner.room_disk(RoomDiskOp::Status).unwrap_err();
        assert!(said.contains("no room disk here"), "{said}");
        let said = spawner.check_room_mount().unwrap_err();
        assert!(said.contains("no room disk here"), "{said}");
        let stream = spawner.connect().unwrap();
        let invalid = Request::RoomRun {
            run: run("j", &["./relative"]),
        };
        send(&stream, &invalid).unwrap();
        assert!(matches!(receive(&stream).unwrap(), Reply::Refused { .. }));
        let refused = spawner.room_run(&run("j", &["./relative"])).unwrap_err();
        assert!(refused.contains("interpreter"), "{refused}");
        // With no session, a job that isn't known is said not to be.
        for asked in [spawner.room_job(&job("j"), 0), spawner.room_stop(&job("j"))] {
            assert_eq!(asked.unwrap_err(), "there is no Room job by that name");
        }
        assert_eq!(
            spawner
                .room_output(&job("j"), Stream::Stdout, End::Head)
                .unwrap_err(),
            "there is no Room job by that name"
        );
        // What a session's Room asks through is these same asks.
        {
            use crate::room_ops::Rooms;
            // A check's refusal is said before a run is sent (`room_ops`),
            // so through the Room it is only a failure (#570).
            let refused = Rooms::run(&spawner, &run("j", &["./relative"]), None).unwrap_err();
            assert_eq!(refused, crate::room_session::UNSAID);
            for asked in [
                Rooms::job(&spawner, &job("j"), 0, None),
                Rooms::stop(&spawner, &job("j")),
            ] {
                assert_eq!(asked.unwrap_err(), crate::room_session::NO_JOB);
            }
            assert_eq!(
                Rooms::output(&spawner, &job("j"), Stream::Stdout, End::Head).unwrap_err(),
                crate::room_session::NO_JOB
            );
        }
        assert_eq!(started.load(Ordering::SeqCst), 0, "started for nothing");

        let ran = spawner.room_run(&run("j", &["true"]));
        assert_eq!(ran, Ok(stood_in(1, "j")));
        // What is asked of a job reaches the session, with a wait no
        // longer than a job may run.
        assert_eq!(
            spawner.room_job(&job("j"), 5),
            Err(String::from("session 1 asked of j for 5s"))
        );
        assert_eq!(
            spawner.room_job(&job("j"), JOB_CEILING_SECS + 1),
            Err(String::from("session 1 asked of j for 600s"))
        );
        assert_eq!(
            spawner.room_stop(&job("j")),
            Err(String::from("session 1 stopped j"))
        );
        assert_eq!(
            spawner.room_output(&job("j"), Stream::Stderr, End::Tail),
            Err(String::from("session 1 asked of j for 0ns"))
        );
        assert_eq!(spawner.check_room_mount(), Ok(()));
        a_script_reaches_the_session(&spawner);
        // A file for the inbox reaches the session whole, in its frames.
        reaches_the_session_whole(&spawner, 1);
        assert_eq!(
            spawner.room_disk(RoomDiskOp::Close),
            Err(String::from("session 1 Close"))
        );
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert_eq!(ended.load(Ordering::SeqCst), 0);

        drop((stream, spawner));
        served.join().unwrap();
        assert_eq!(
            ended.load(Ordering::SeqCst),
            1,
            "the spawner left before its session was down"
        );
        let (_broker, requester) = UnixStream::pair().unwrap();
        assert_eq!(
            sessions.run(&run("k", &["true"]), &requester),
            Err(String::from("the spawner is leaving"))
        );
    }

    /// A page of a file reaches the spawner's one session, as it was
    /// asked for, and starts it when there is none. One that may not be
    /// asked for is refused by the spawner, and starts nothing.
    #[test]
    fn a_page_reaches_the_session_and_starts_it() {
        use crate::room_job::tests::run;
        use crate::room_session::tests::{stand_ins, stood_in, stood_page};
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let asked = spawner.connect().unwrap();
        let invalid = Request::RoomPage {
            path: String::from("workspace/a"),
            from: 1,
            lines: 1,
        };
        send(&asked, &invalid).unwrap();
        assert!(matches!(
            receive(&asked).unwrap(),
            Reply::Refused { reason } if reason.contains("absolute")
        ));
        assert_eq!(started.load(Ordering::SeqCst), 0, "started for nothing");
        assert_eq!(
            spawner.room_page("/workspace/a", 3, 7),
            Ok(stood_page(1, "/workspace/a", 3, 7))
        );
        assert_eq!(started.load(Ordering::SeqCst), 1);
        // A job is run in the session a page started, and a page read in
        // it after.
        let ran = spawner.room_run(&run("j", &["true"]));
        assert_eq!(ran, Ok(stood_in(1, "j")));
        assert_eq!(
            spawner.room_page("/etc/os-release", 1, 2000),
            Ok(stood_page(1, "/etc/os-release", 1, 2000))
        );
        // What a session's Room asks through is this same ask.
        assert_eq!(
            crate::room_ops::Rooms::page(&spawner, "/workspace/b", 2, 9),
            Ok(stood_page(1, "/workspace/b", 2, 9))
        );
        assert_eq!(started.load(Ordering::SeqCst), 1);
        drop((asked, spawner));
        served.join().unwrap();
    }

    /// A page that may not be asked for is refused by whoever asks,
    /// before the spawner is asked anything.
    #[test]
    fn a_page_that_may_not_be_asked_for_never_reaches_the_spawner() {
        // Shut, and not only dropped: another test's forked child may hold
        // a copy of the far end for a moment, and it must be seen gone now.
        let (alone, closed) = UnixStream::pair().unwrap();
        closed.shutdown(std::net::Shutdown::Both).unwrap();
        drop(closed);
        let nobody = Spawner::over(alone);
        let refused = nobody.room_page("workspace/a", 1, 1).unwrap_err();
        assert!(refused.contains("absolute"), "{refused}");
        let refused = nobody.room_page("/workspace/a", 0, 1).unwrap_err();
        assert!(refused.contains("counted from 1"), "{refused}");
        let unasked = nobody.room_page("/workspace/a", 1, 1).unwrap_err();
        assert!(!unasked.contains("absolute"), "{unasked}");
    }

    /// A search reaches the spawner's one session, as it was asked for,
    /// and starts it when there is none. One that may not be asked for is
    /// refused by the spawner, and starts nothing.
    #[test]
    fn a_search_reaches_the_session_and_starts_it() {
        use crate::room_job::tests::run;
        use crate::room_session::tests::{stand_ins, stood_found, stood_in};
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let asked = spawner.connect().unwrap();
        let wanted = RoomSearch {
            pattern: String::from("to do"),
            path: String::from("/workspace"),
            glob: Some(String::from("*.md")),
            ignore_case: true,
            literal: true,
        };
        let invalid = Request::RoomSearch {
            search: RoomSearch {
                path: String::from("workspace"),
                ..wanted.clone()
            },
        };
        send(&asked, &invalid).unwrap();
        assert!(matches!(
            receive(&asked).unwrap(),
            Reply::Refused { reason } if reason.contains("absolute")
        ));
        assert_eq!(started.load(Ordering::SeqCst), 0, "started for nothing");
        assert_eq!(spawner.room_search(&wanted), Ok(stood_found(1, &wanted)));
        assert_eq!(started.load(Ordering::SeqCst), 1);
        // A job is run in the session a search started, and another
        // search made in it after.
        let ran = spawner.room_run(&run("j", &["true"]));
        assert_eq!(ran, Ok(stood_in(1, "j")));
        let plain = RoomSearch {
            pattern: String::from("x"),
            path: String::from("/etc"),
            glob: None,
            ignore_case: false,
            literal: false,
        };
        assert_eq!(spawner.room_search(&plain), Ok(stood_found(1, &plain)));
        // What a session's Room asks through is this same ask.
        assert_eq!(
            crate::room_ops::Rooms::search(&spawner, &wanted),
            Ok(stood_found(1, &wanted))
        );
        assert_eq!(started.load(Ordering::SeqCst), 1);
        drop((asked, spawner));
        served.join().unwrap();
    }

    /// A search that may not be asked for is refused by whoever asks,
    /// before the spawner is asked anything; and a search is written to
    /// the spawner as it is here, with no field it doesn't name.
    #[test]
    fn a_search_that_may_not_be_asked_for_never_reaches_the_spawner() {
        // Shut, and not only dropped: another test's forked child may hold
        // a copy of the far end for a moment, and it must be seen gone now.
        let (alone, closed) = UnixStream::pair().unwrap();
        closed.shutdown(std::net::Shutdown::Both).unwrap();
        drop(closed);
        let nobody = Spawner::over(alone);
        let search = |pattern: &str, path: &str, glob: Option<&str>| RoomSearch {
            pattern: pattern.to_owned(),
            path: path.to_owned(),
            glob: glob.map(str::to_owned),
            ignore_case: false,
            literal: false,
        };
        let refused = nobody
            .room_search(&search("x", "workspace", None))
            .unwrap_err();
        assert!(refused.contains("absolute"), "{refused}");
        let refused = nobody
            .room_search(&search("", "/workspace", None))
            .unwrap_err();
        assert!(refused.contains("pattern"), "{refused}");
        let refused = nobody
            .room_search(&search("x", "/workspace", Some("")))
            .unwrap_err();
        assert!(refused.contains("glob"), "{refused}");
        let unasked = nobody
            .room_search(&search("x", "/workspace", None))
            .unwrap_err();
        assert!(!unasked.contains("absolute"), "{unasked}");

        let request = Request::RoomSearch {
            search: search("x", "/workspace", Some("*.rs")),
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            json,
            r#"{"request":"room-search","search":{"pattern":"x","path":"/workspace","glob":"*.rs","ignore_case":false,"literal":false}}"#
        );
        assert!(
            serde_json::from_str::<Request>(
                &json.replace("\"literal\"", "\"shell\":true,\"literal\"")
            )
            .is_err(),
            "a field the search doesn't name was read"
        );
        let reply = Reply::RoomFound {
            found: Found {
                bytes: b"/workspace/a:1:x\n".to_vec(),
                more: true,
            },
        };
        assert_eq!(
            serde_json::to_string(&reply).unwrap(),
            r#"{"reply":"room-found","found":{"bytes":"L3dvcmtzcGFjZS9hOjE6eAo=","more":true}}"#
        );
    }

    /// A change reaches the spawner's one session, as it was asked for,
    /// and starts it when there is none. One that may not be asked for is
    /// refused by the spawner, and starts nothing.
    #[test]
    fn a_change_reaches_the_session_and_starts_it() {
        use crate::room_job::tests::run;
        use crate::room_session::tests::{stand_ins, stood_changed, stood_in};
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let asked = spawner.connect().unwrap();
        let wanted = RoomChange::Write {
            path: String::from("/workspace/notes/a.md"),
            bytes: b"TODO: buy milk\n".to_vec(),
            replace: true,
        };
        let invalid = Request::RoomChange {
            change: RoomChange::Write {
                path: String::from("workspace/notes/a.md"),
                bytes: Vec::new(),
                replace: false,
            },
        };
        send(&asked, &invalid).unwrap();
        assert!(matches!(
            receive(&asked).unwrap(),
            Reply::Refused { reason } if reason.contains("absolute")
        ));
        assert_eq!(started.load(Ordering::SeqCst), 0, "started for nothing");
        assert_eq!(spawner.room_change(&wanted), Ok(stood_changed(1, &wanted)));
        assert_eq!(
            spawner.room_change(&wanted),
            Ok(RoomChanged::Wrote(Wrote {
                size: 15,
                replaced: true
            }))
        );
        assert_eq!(started.load(Ordering::SeqCst), 1);
        // A job is run in the session a change started, and an edit made
        // in it after.
        let ran = spawner.room_run(&run("j", &["true"]));
        assert_eq!(ran, Ok(stood_in(1, "j")));
        let edit = RoomChange::Edit {
            path: String::from("/workspace/notes/a.md"),
            old: b"TODO".to_vec(),
            new: b"DONE".to_vec(),
            all: false,
        };
        assert_eq!(
            spawner.room_change(&edit),
            Ok(RoomChanged::Edited(Edited {
                replaced: 1,
                line: 1,
                size: 4
            }))
        );
        // What a session's Room asks through is this same ask.
        assert_eq!(
            crate::room_ops::Rooms::change(&spawner, &edit),
            Ok(RoomChanged::Edited(Edited {
                replaced: 1,
                line: 1,
                size: 4
            }))
        );
        assert_eq!(started.load(Ordering::SeqCst), 1);
        drop((asked, spawner));
        served.join().unwrap();
    }

    /// A change that may not be asked for is refused by whoever asks,
    /// before the spawner is asked anything; and a change is written to
    /// the spawner as it is here, with no field it doesn't name.
    #[test]
    fn a_change_that_may_not_be_asked_for_never_reaches_the_spawner() {
        // Shut, and not only dropped: another test's forked child may hold
        // a copy of the far end for a moment, and it must be seen gone now.
        let (alone, closed) = UnixStream::pair().unwrap();
        closed.shutdown(std::net::Shutdown::Both).unwrap();
        drop(closed);
        let nobody = Spawner::over(alone);
        let write = |path: &str, bytes: &[u8]| RoomChange::Write {
            path: path.to_owned(),
            bytes: bytes.to_vec(),
            replace: false,
        };
        let edit = |old: &str, new: &str| RoomChange::Edit {
            path: String::from("/workspace/a"),
            old: old.as_bytes().to_vec(),
            new: new.as_bytes().to_vec(),
            all: false,
        };
        let refused = nobody.room_change(&write("workspace/a", b"x")).unwrap_err();
        assert!(refused.contains("absolute"), "{refused}");
        let too_much = vec![0; hatchling_core::room::WRITE_BYTES + 1];
        let refused = nobody
            .room_change(&write("/workspace/a", &too_much))
            .unwrap_err();
        assert!(refused.contains("32768"), "{refused}");
        let refused = nobody.room_change(&edit("", "x")).unwrap_err();
        assert!(refused.contains("replaces 1 to"), "{refused}");
        let refused = nobody.room_change(&edit("x", "x")).unwrap_err();
        assert!(refused.contains("the text it replaces"), "{refused}");
        let unasked = nobody
            .room_change(&write("/workspace/a", b"x"))
            .unwrap_err();
        assert!(!unasked.contains("absolute"), "{unasked}");

        let request = Request::RoomChange {
            change: write("/workspace/a", b"hi\n"),
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            json,
            r#"{"request":"room-change","change":{"change":"write","path":"/workspace/a","bytes":"aGkK","replace":false}}"#
        );
        assert!(
            serde_json::from_str::<Request>(
                &json.replace("\"replace\"", "\"mode\":511,\"replace\"")
            )
            .is_err(),
            "a field the write doesn't name was read"
        );
        let request = Request::RoomChange {
            change: edit("hi", "yo"),
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            json,
            r#"{"request":"room-change","change":{"change":"edit","path":"/workspace/a","old":"aGk=","new":"eW8=","all":false}}"#
        );
        assert!(
            serde_json::from_str::<Request>(&json.replace("\"all\"", "\"regex\":true,\"all\""))
                .is_err(),
            "a field the edit doesn't name was read"
        );
        let reply = Reply::RoomChanged {
            changed: RoomChanged::Wrote(Wrote {
                size: 3,
                replaced: false,
            }),
        };
        assert_eq!(
            serde_json::to_string(&reply).unwrap(),
            r#"{"reply":"room-changed","changed":{"wrote":{"size":3,"replaced":false}}}"#
        );
        let reply = Reply::RoomChanged {
            changed: RoomChanged::Edited(Edited {
                replaced: 2,
                line: 7,
                size: 40,
            }),
        };
        assert_eq!(
            serde_json::to_string(&reply).unwrap(),
            r#"{"reply":"room-changed","changed":{"edited":{"replaced":2,"line":7,"size":40}}}"#
        );
        // The most a change may carry fits one frame of the spawner's.
        let most = Request::RoomChange {
            change: RoomChange::Write {
                path: format!("/{}", "\u{1}".repeat(hatchling_core::room::PATH_BYTES - 1)),
                bytes: vec![0xff; hatchling_core::room::WRITE_BYTES],
                replace: true,
            },
        };
        assert!(hatchling_core::fits_one_frame(&most));
    }

    /// A session asks for the disk it holds from inside its own claim on
    /// it: answered there, where the ordinary way is refused as in use.
    #[test]
    fn a_session_asks_for_its_disk_inside_its_own_claim() {
        use crate::room_disk::{RoomDiskOp, RoomDiskState};
        let bench = crate::room_disk::tests::Bench::new("spawner-held-disk");
        bench.run(RoomDiskOp::Create).unwrap();
        let policy = Policy {
            room: Some(bench.disk.clone()),
            ..policy()
        };
        let keeper = Some(&bench.keeper);
        let _claim = hatchling_sys::claim_dir(&bench.root).unwrap();
        let held = room_disk_done(&policy, keeper, RoomDiskOp::Status, true);
        assert_eq!(
            held.unwrap().map(|status| status.state),
            Some(RoomDiskState::Closed)
        );
        let direct = room_disk_done(&policy, keeper, RoomDiskOp::Status, false).unwrap_err();
        assert!(direct.contains("in use by another process"), "{direct}");
    }

    /// With a room disk and a keeper, a launch is tried, and says what
    /// is in its way: here, a disk that isn't open. A command that starts
    /// a session for it hears the same, from the spawner's own session
    /// thread.
    #[test]
    fn a_launch_with_a_room_disk_is_tried_and_says_what_stops_it() {
        use crate::room_disk::RoomDiskOp;
        let bench = crate::room_disk::tests::Bench::new("spawner-launch");
        bench.run(RoomDiskOp::Create).unwrap();
        let policy = Policy {
            room: Some(bench.disk.clone()),
            ..policy()
        };
        let held = Arc::new((PathBuf::from("/bin/false"), policy));
        let said = room_launch(&held.0, &held.1, Some(&bench.keeper), None).unwrap_err();
        assert!(said.contains("isn't mapped"), "{said}");
        let sessions = room_sessions(&held, Some(&bench.keeper));
        let (_broker, requester) = UnixStream::pair().unwrap();
        let said = sessions
            .run(&crate::room_job::tests::run("j", &["true"]), &requester)
            .unwrap_err();
        assert!(said.contains("isn't mapped"), "{said}");
    }

    /// The spawner's own session thread answers the command it was
    /// started for, here with why no Room can be launched: this spawner
    /// keeps no room disk.
    #[test]
    fn the_spawners_session_thread_answers_what_started_it() {
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let sessions = room_sessions(&held, None);
        let (_broker, requester) = UnixStream::pair().unwrap();
        for _ in 0..2 {
            assert_eq!(
                sessions.run(&crate::room_job::tests::run("j", &["true"]), &requester),
                Err(String::from(crate::room_disk::NOT_HERE))
            );
        }
    }

    /// The room disk is asked for by its op alone: no path, size or name,
    /// and nothing else.
    #[test]
    fn a_room_disk_request_names_its_op_and_nothing_else() {
        use crate::room_disk::RoomDiskOp;
        let open = r#"{"request":"room-disk","op":"open"}"#;
        assert!(matches!(
            serde_json::from_str::<Request>(open),
            Ok(Request::RoomDisk {
                op: RoomDiskOp::Open
            })
        ));
        for refused in [
            r#"{"request":"room-disk","op":"open","image":"/etc/shadow"}"#,
            r#"{"request":"room-disk","op":"open","size":1}"#,
            r#"{"request":"room-disk","op":"format"}"#,
            r#"{"request":"room-disk"}"#,
        ] {
            assert!(
                serde_json::from_str::<Request>(refused).is_err(),
                "{refused}"
            );
        }
        assert!(
            serde_json::from_str::<Reply>(
                r#"{"reply":"room-disk","status":{"state":"absent","cap":1,"image_bytes":null,"on_disk":null,"used":null,"free":null,"host_free":null,"path":"/x"}}"#
            )
            .is_err(),
            "a status took a path"
        );
    }

    /// With no room disk, as a spawner not run as root has, or no keeper to
    /// give its key, every op is refused, and nothing runs. A spawner with
    /// no keeper keeps no room disk.
    #[test]
    fn the_room_disk_is_refused_without_root_or_a_keeper() {
        use crate::room_disk::RoomDiskOp;
        let room = RoomDisk::parse(|_| None).unwrap();
        let kept = Policy {
            room: Some(room),
            ..policy()
        };
        assert!(with_keeper(kept.clone(), true).room.is_some());
        assert!(
            with_keeper(kept, false).room.is_none(),
            "a room disk kept with no keeper to give its key"
        );
        for held in [false, true] {
            assert_eq!(
                room_disk_done(&policy(), None, RoomDiskOp::Status, held),
                Err(String::from(crate::room_disk::NOT_HERE))
            );
        }
        assert_eq!(
            room_launch(Path::new("/bin/sh"), &policy(), None, None),
            Err(String::from(crate::room_disk::NOT_HERE))
        );
        assert!(matches!(
            room_disk_reply(Err(String::from("no"))),
            Reply::Refused { .. }
        ));
        assert!(matches!(room_disk_reply(Ok(None)), Reply::Done));
        let (spawner, _served) = serving("/bin/sh");
        let said = spawner.room_disk(RoomDiskOp::Status).unwrap_err();
        assert!(said.contains("no room disk here"), "{said}");
        let bench = crate::room_disk::tests::Bench::new("spawner-no-keeper");
        let policy = Policy {
            room: Some(bench.disk.clone()),
            ..policy()
        };
        let (spawner, _served) = serving_with("/bin/sh", policy);
        for op in [RoomDiskOp::Create, RoomDiskOp::Open, RoomDiskOp::Close] {
            let said = spawner.room_disk(op).unwrap_err();
            assert!(said.contains("no room disk here"), "{said}");
        }
        assert!(bench.ran().is_empty(), "a program ran without a keeper");
    }

    /// The spawner does the room disk's ops the broker names, and answers a
    /// status with its numbers; when the broker goes, it closes the room
    /// disk, whatever was left open.
    #[test]
    fn the_spawner_does_the_room_disks_ops_and_closes_it_as_the_broker_goes() {
        use crate::room_disk::{RoomDiskOp, RoomDiskState};
        let bench = crate::room_disk::tests::Bench::new("spawner-ops");
        let policy = Policy {
            room: Some(bench.disk.clone()),
            ..policy()
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy));
        let keeper = Arc::clone(&bench.keeper);
        let served = std::thread::spawn(move || serve(&theirs, &held, Some(&keeper)));
        let spawner = Spawner::over(ours);
        let state = |spawner: &Spawner| {
            spawner
                .room_disk(RoomDiskOp::Status)
                .unwrap()
                .unwrap()
                .state
        };
        assert_eq!(state(&spawner), RoomDiskState::Absent);
        assert_eq!(spawner.room_disk(RoomDiskOp::Create).unwrap(), None);
        assert_eq!(state(&spawner), RoomDiskState::Closed);
        let said = spawner.room_disk(RoomDiskOp::Create).unwrap_err();
        assert!(said.contains("is there already"), "{said}");
        let name = bench.list_own_mapping();
        bench.forget_runs();
        drop(spawner);
        served.join().unwrap();
        let commands: Vec<Vec<String>> = bench
            .ran()
            .into_iter()
            .map(|ran| ran.argv.into_iter().skip(1).collect())
            .collect();
        assert_eq!(
            commands,
            [vec![String::from("close"), name]],
            "the room disk wasn't closed as the broker went"
        );
    }

    /// At the broker's start the room disk is made when there's none, then
    /// opened; one there already is opened, never made again. Anything that
    /// stops it turns the room off and says why: here, where nothing can be
    /// mounted, the open; with no spawner, or one that keeps no room disk,
    /// that.
    #[test]
    fn the_room_disk_opens_at_start_or_turns_the_room_off() {
        use crate::room_disk::{AtStart, open_at_start};
        assert_eq!(
            open_at_start(None),
            AtStart::Off(String::from("no spawner keeps one"))
        );
        let (keeping_none, _served) = serving("/bin/sh");
        assert!(matches!(
            open_at_start(Some(&keeping_none)),
            AtStart::Off(why) if why.contains("no room disk here")
        ));
        let bench = crate::room_disk::tests::Bench::new("spawner-at-start");
        let policy = Policy {
            room: Some(bench.disk.clone()),
            ..policy()
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy));
        let keeper = Arc::clone(&bench.keeper);
        let _served = std::thread::spawn(move || serve(&theirs, &held, Some(&keeper)));
        let spawner = Spawner::over(ours);
        let commands = |bench: &crate::room_disk::tests::Bench| -> Vec<String> {
            bench
                .ran()
                .into_iter()
                .filter_map(|ran| ran.argv.get(1).cloned())
                .collect()
        };
        assert!(
            matches!(
                open_at_start(Some(&spawner)),
                AtStart::Off(why) if why.contains("can't be mounted")
            ),
            "a start that couldn't mount the room disk didn't turn the room off, or never opened it"
        );
        assert_eq!(
            commands(&bench),
            ["luksFormat", "open", "-t", "close", "open", "close"],
            "a start with no room disk didn't make one, then open it"
        );
        assert!(bench.disk.image().exists());
        bench.forget_runs();
        assert!(matches!(open_at_start(Some(&spawner)), AtStart::Off(_)));
        assert_eq!(
            commands(&bench),
            ["open", "close"],
            "a start with a room disk made another, or didn't open it"
        );
    }

    #[test]
    fn startup_asks_the_spawner_to_open_even_a_mounted_room_disk() {
        use crate::room_disk::{AtStart, RoomDiskOp, RoomDiskState, RoomDiskStatus, open_at_start};

        let reason = "unsafe room layout";
        for (reply, expected) in [
            (Reply::Done, AtStart::Opened),
            (
                Reply::Refused {
                    reason: reason.into(),
                },
                AtStart::Off(reason.into()),
            ),
        ] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            theirs
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let served = std::thread::spawn(move || {
                for (op, reply) in [
                    (
                        RoomDiskOp::Status,
                        Reply::RoomDisk {
                            status: RoomDiskStatus {
                                state: RoomDiskState::Open,
                                cap: 64 * 1024 * 1024,
                                image_bytes: None,
                                on_disk: None,
                                used: None,
                                free: None,
                                host_free: None,
                            },
                        },
                    ),
                    (RoomDiskOp::Open, reply),
                ] {
                    let peer =
                        UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
                    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let frame = read_frame_or_eof(&peer).unwrap().unwrap();
                    assert!(
                        matches!(serde_json::from_slice(&frame), Ok(Request::RoomDisk { op: actual }) if actual == op)
                    );
                    send(&peer, &reply).unwrap();
                }
            });
            let spawner = Spawner::over(ours);
            let result = open_at_start(Some(&spawner));
            drop(spawner);
            assert_eq!(result, expected);
            served.join().unwrap();
        }
    }

    /// The paths of a broker with nothing configured: only its run
    /// directories.
    fn paths() -> Paths {
        Paths {
            exact: std::collections::BTreeSet::new(),
            under: Vec::new(),
            temp: std::env::temp_dir(),
            owner: hatchling_sys::euid(),
            group: hatchling_sys::egid(),
        }
    }

    /// Every host path is resolved before it's checked: a link the
    /// broker made is checked as where it leads, and the spec is marked
    /// resolved for the helper. A path not made yet resolves by its
    /// directory.
    #[test]
    fn a_specs_host_paths_are_resolved_before_they_are_checked() {
        let base = std::env::temp_dir().join(format!("hatchling-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("runs/run-1")).unwrap();
        std::os::unix::fs::symlink("/etc", base.join("runs/escape")).unwrap();
        let mut config: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        config.skill_code = Some(base.join("runs/escape"));
        config.agent_bin = base.join("runs/run-1/not-yet");
        resolve_paths(&mut config).unwrap();
        assert!(config.resolved);
        assert_eq!(
            config.skill_code,
            Some(std::fs::canonicalize("/etc").unwrap())
        );
        assert_eq!(
            config.agent_bin,
            std::fs::canonicalize(base.join("runs/run-1"))
                .unwrap()
                .join("not-yet")
        );
        // Checked where it leads: /etc is no configured path.
        let paths = Paths {
            under: vec![std::fs::canonicalize(&base).unwrap()],
            ..paths()
        };
        assert!(paths.allow(config.skill_code.as_ref().unwrap()).is_err());
        assert_eq!(paths.allow(&config.agent_bin), Ok(()));
        assert!(resolved(Path::new("/nonexistent/hatchling/x")).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Below a configured directory, a link is refused, wherever it is
    /// on the way: the broker writes in the scheduler's run root, and a
    /// link there to the owner's home would put it in a cell, writable.
    /// What's real below it is allowed, made yet or not.
    #[test]
    fn a_link_below_a_configured_directory_is_refused() {
        let base = std::env::temp_dir().join(format!("hatchling-under-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("runs/run-1")).unwrap();
        std::os::unix::fs::symlink("/etc", base.join("runs/escape")).unwrap();
        std::os::unix::fs::symlink(base.join("runs"), base.join("linked")).unwrap();
        let paths = Paths {
            under: vec![base.clone()],
            ..paths()
        };
        for allowed in [
            base.join("runs/run-1"),
            base.join("runs/run-1/not/yet/made"),
        ] {
            assert_eq!(paths.allow(&allowed), Ok(()), "{}", allowed.display());
        }
        for refused in [
            base.join("runs/escape"),
            base.join("runs/escape/shadow"),
            base.join("linked/run-1"),
        ] {
            assert!(paths.allow(&refused).is_err(), "{}", refused.display());
        }
        assert!(linked_beneath(&base, Path::new("/elsewhere")));
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A harness's tree is one in the broker's harness run directories:
    /// plain, below a directory named as one and the broker's alone. Only
    /// such a tree is changed, given to the configured cell or taken back
    /// to the broker, and opened without a link on the way.
    #[test]
    fn only_a_harness_tree_is_changed_and_only_for_its_cell_or_the_broker() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = std::env::temp_dir();
        let name = format!("hatchling-harness-test-{}", std::process::id());
        let base = temp.join(&name);
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        let work = base.join("work");
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::write(work.join("sub/file"), b"f").unwrap();
        let paths = paths();
        assert_eq!(
            paths.harness_tree(&work).unwrap(),
            PathBuf::from(&name).join("work")
        );
        for refused in [
            base.clone(),
            temp.join("hatchling-skill-run-x/work"),
            PathBuf::from("/etc"),
            work.join("../../etc"),
        ] {
            assert!(
                paths.harness_tree(&refused).is_err(),
                "{}",
                refused.display()
            );
        }
        // A real directory of the broker's, named as another run's.
        let skill_run = temp.join(format!("hatchling-skill-run-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&skill_run);
        std::fs::create_dir_all(skill_run.join("work")).unwrap();
        std::fs::set_permissions(&skill_run, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            paths.harness_tree(&skill_run.join("work")).is_err(),
            "not a harness's run directory"
        );
        std::fs::remove_dir_all(&skill_run).unwrap();
        let elsewhere = Paths {
            owner: hatchling_sys::euid() + 1,
            ..paths
        };
        assert!(elsewhere.harness_tree(&work).is_err(), "another owner's");
        let policy = policy();
        let cell = (policy.skill.identity.principal, policy.skill.identity.group);
        if policy.skill.identity.mapping == Mapping::Direct {
            own_trees(&policy, TreeOp::Give, std::slice::from_ref(&work), cell).unwrap();
            own_trees(&policy, TreeOp::Reclaim, std::slice::from_ref(&work), cell).unwrap();
            // A link on the way is refused when the tree is opened.
            // A relative link, which stays beneath the temp directory.
            std::os::unix::fs::symlink("work", base.join("linked")).unwrap();
            for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
                let linked = own_trees(&policy, op, &[base.join("linked/sub")], cell);
                assert!(linked.unwrap_err().contains(op.name()), "through a link");
            }
            assert!(work.join("sub/file").exists());
            own_trees(&policy, TreeOp::Empty, std::slice::from_ref(&work), cell).unwrap();
            assert!(work.exists() && !work.join("sub").exists());
        }
        let other = own_trees(
            &policy,
            TreeOp::Give,
            std::slice::from_ref(&work),
            (cell.0 + 1, cell.1),
        );
        assert!(other.unwrap_err().contains("configured cell"));
        let etc = own_trees(&policy, TreeOp::Give, &[PathBuf::from("/etc")], cell);
        assert!(
            etc.is_err_and(|why| why.contains("configured cell") || why.contains("harness's tree"))
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// #690: a `Trees` request is held to the policy whichever path it
    /// asks for. The subordinate path is refused on a spawner configured
    /// for direct ids, and on any spawner for ids that aren't the
    /// configured cell's or for a directory that isn't a harness's tree.
    /// Nothing is started for a refused request, whatever it would do.
    #[test]
    fn a_trees_request_is_held_to_the_policy_whichever_path_it_asks_for() {
        for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
            held_to_the_policy(op);
        }
    }

    fn held_to_the_policy(op: TreeOp) {
        let mut subordinate = policy();
        subordinate.skill.identity.mapping = Mapping::Subordinate;
        let ask = |policy: &Policy, direct: bool, dirs: Vec<String>, ids: (u32, u32)| {
            let (broker, theirs) = UnixStream::pair().unwrap();
            let request = serde_json::json!({
                "request": "trees", "op": op, "dirs": dirs,
                "principal": ids.0, "group": ids.1, "direct": direct,
            });
            write_frame(&broker, &serde_json::to_vec(&request).unwrap()).unwrap();
            let sessions = Sessions::new(Arc::default(), |_| {
                Err(std::io::Error::other("no session here"))
            });
            // A helper that would be started fails as no such program,
            // which no refusal below says.
            serve_connection(
                &theirs,
                Path::new("/nonexistent/hatchling-broker"),
                policy,
                None,
                &sessions,
            )
            .unwrap();
            // The spawner's end closed first: a reply that never came is
            // the end of the stream, not a read that waits forever.
            drop(theirs);
            let reply = receive(&broker).unwrap();
            // Anything but a refusal fails every assertion below, shown.
            let shown = format!("not refused: {reply:?}");
            let Reply::Refused { reason } = reply else {
                return shown;
            };
            reason
        };
        let ids = |policy: &Policy| (policy.skill.identity.principal, policy.skill.identity.group);
        let etc = vec![String::from("/etc")];
        // The subordinate path, asked of a direct spawner: refused for its
        // mapping, even with the configured ids.
        let mut configured_direct = policy();
        configured_direct.skill.identity.mapping = Mapping::Direct;
        let refused = ask(
            &configured_direct,
            false,
            etc.clone(),
            ids(&configured_direct),
        );
        assert!(refused.contains("configured cell"), "{refused}");
        // On a subordinate spawner: other ids, and a host directory.
        let other = ask(
            &subordinate,
            false,
            etc.clone(),
            (ids(&subordinate).0 + 1, ids(&subordinate).1),
        );
        assert!(other.contains("configured cell"), "{other}");
        let host = ask(&subordinate, false, etc.clone(), ids(&subordinate));
        assert!(host.contains("harness's tree"), "{host}");
        // The direct path, asked of a subordinate spawner: refused too.
        let refused = ask(&subordinate, true, etc, ids(&subordinate));
        assert!(refused.contains("configured cell"), "{refused}");
    }

    /// A run directory of the broker's own: named as one, owner-only, and
    /// a new one each call (tests run side by side).
    fn broker_run_dir(tag: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hatchling-skill-code-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    fn run_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("hatchling-spawner-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A skill cell's spec: one the skill-cell helper starts.
    fn skill_spec() -> String {
        let code = broker_run_dir("spec");
        let mut config = CellConfig::skill("spawned").unwrap();
        config.agent_bin = code.join("skill");
        config.skill_code = Some(code);
        serde_json::to_string(&config).unwrap()
    }

    /// Stdio for a helper: nothing in, nothing kept out, and stderr's
    /// read end for the test.
    fn stdio() -> ([OwnedFd; 3], File) {
        let null = |write: bool| {
            OwnedFd::from(
                File::options()
                    .read(!write)
                    .write(write)
                    .open("/dev/null")
                    .unwrap(),
            )
        };
        let (read, write) = hatchling_sys::pipe().unwrap();
        ([null(false), null(true), write], File::from(read))
    }

    /// A helper's channels are passed on: its cell's connection to the
    /// broker's handoff, and its vault channel to the keeper, named with
    /// the cell, its uid and its profile. The broker gets nothing more, and
    /// a helper that hands over nothing is said so.
    #[test]
    fn a_helpers_vault_channel_goes_to_the_keeper_and_its_connection_to_the_broker() {
        use std::io::{Read as _, Write as _};
        let (relay, helper) = UnixStream::pair().unwrap();
        let (handoff, broker) = UnixStream::pair().unwrap();
        let (ours, keeper) = UnixStream::pair().unwrap();
        let ours = Mutex::new(ours);
        for end in [&broker, &keeper] {
            end.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        }
        let named = crate::keeper::CellChannel {
            cell: String::from("browser-1"),
            uid: 7,
            profile: String::from("profile-1"),
        };
        let (connection, cells_connection) = UnixStream::pair().unwrap();
        let (vault, cells_vault) = UnixStream::pair().unwrap();
        for channel in [&connection, &vault] {
            hatchling_sys::net::send_fd(helper.as_fd(), channel.as_fd()).unwrap();
        }
        drop((connection, vault));
        relay_channels(&relay, &handoff, &ours, &named).unwrap();
        let said = |to: &UnixStream, from: &UnixStream, word: &[u8]| {
            let mut to = to;
            to.write_all(word).unwrap();
            let mut heard = vec![0u8; word.len()];
            let mut from = from;
            from.read_exact(&mut heard).unwrap();
            heard == word
        };
        let brokers = UnixStream::from(hatchling_sys::net::recv_fd(broker.as_fd()).unwrap());
        assert!(
            said(&cells_connection, &brokers, b"c"),
            "the broker's is the connection"
        );
        let naming: crate::keeper::CellChannel =
            serde_json::from_slice(&read_frame(&keeper).unwrap()).unwrap();
        assert_eq!(naming, named);
        let keepers = UnixStream::from(hatchling_sys::net::recv_fd(keeper.as_fd()).unwrap());
        assert!(
            said(&cells_vault, &keepers, b"v"),
            "the keeper's is the vault channel"
        );
        broker
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(
            hatchling_sys::net::recv_fd(broker.as_fd()).is_err(),
            "the broker got a second channel"
        );
        let (relay, helper) = UnixStream::pair().unwrap();
        drop(helper);
        let silent = relay_channels(&relay, &handoff, &ours, &named).unwrap_err();
        assert!(silent.contains("connection"), "{silent}");
    }

    /// Only a browser cell is given a vault channel, for a profile's
    /// sign-ins, and only by a spawner that hands them to the keeper.
    #[test]
    fn only_a_browser_cell_gets_a_vault_channel() {
        let mut skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        assert!(policy().check(HelperKind::SkillCell, &skill).is_ok());
        skill.sign_ins_for = Some(String::from("profile-1"));
        let refused = policy().check(HelperKind::SkillCell, &skill).unwrap_err();
        assert!(refused.contains("sign-ins for a cell"), "{refused}");
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let mut spawner = Spawner::over(ours);
        assert!(!spawner.hands_vaults());
        spawner.vaults = true;
        assert!(spawner.hands_vaults());
    }

    /// A vault channel is named to the keeper with its cell, its uid and
    /// the profile a browser cell is started for; a cell without one isn't
    /// named.
    #[test]
    fn a_vault_channel_is_named_with_its_profile() {
        let mut cell = CellConfig::skill("named").unwrap();
        cell.sign_ins_for = Some(String::from("profile-1"));
        assert_eq!(vault_named(&cell), None, "not connected");
        cell.connected = true;
        assert_eq!(
            vault_named(&cell),
            Some(crate::keeper::CellChannel {
                cell: String::from("named"),
                uid: cell.uid_base,
                profile: String::from("profile-1"),
            })
        );
        cell.sign_ins_for = None;
        assert_eq!(vault_named(&cell), None, "no profile");
    }

    #[test]
    fn each_helper_starts_its_own_cells() {
        let skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        assert!(HelperKind::SkillCell.starts(&skill));
        assert!(!HelperKind::AgentRun.starts(&skill));
        assert!(!HelperKind::BrowserCell.starts(&skill));
        // The broker's own agent cell: connected, and neither a run, a
        // skill nor a browser.
        let mut agent = skill.clone();
        agent.skill_code = None;
        assert!(!HelperKind::AgentRun.starts(&agent), "with an endpoint");
        agent.connected = true;
        assert!(HelperKind::AgentRun.starts(&agent));
        assert!(!HelperKind::SkillCell.starts(&agent));
        let mut skill_connected = skill;
        skill_connected.connected = true;
        assert!(!HelperKind::AgentRun.starts(&skill_connected));
        let mut browser = agent;
        browser.browser = Some(crate::cell::BrowserDirs {
            browser_dir: PathBuf::from("/opt/browser"),
            browser_name: String::from("chrome"),
            fonts: None,
            nss: Vec::new(),
            ca_keys: Vec::new(),
            relay: 1,
            handoff: PathBuf::from("/tmp/handoff"),
        });
        assert!(!HelperKind::AgentRun.starts(&browser));
        assert_eq!(HelperKind::AgentRun.subcommand(), "agent-run");
        assert_eq!(HelperKind::SkillCell.subcommand(), "skill-cell");
        assert_eq!(HelperKind::BrowserCell.subcommand(), "browser-cell");
        assert_eq!(HelperKind::SpeechCell.subcommand(), "speech-cell");
    }

    /// A helper the spawner starts runs on the broker's descriptors, in a
    /// directory of the spawner's own that holds the spec it wrote and is
    /// gone once the helper is, and its end comes back over the
    /// connection.
    #[test]
    fn a_helper_runs_on_the_brokers_descriptors_in_a_directory_of_its_own() {
        use std::os::unix::fs::PermissionsExt as _;
        // The helper says where it runs, and what its spec says, and
        // leaves enough in its directory that removing it takes a while:
        // removed after its end is reported, it would still be there.
        let dir = run_dir("ends");
        let program = dir.join("helper.sh");
        std::fs::write(
            &program,
            "#!/bin/sh\necho \"dir=$TMPDIR\" >&2\ncat \"$2\" >&2\n\
             i=0; while [ $i -lt 1000 ]; do : > \"$TMPDIR/left-$i\"; i=$((i+1)); done\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (spawner, served) = serving(program.to_str().unwrap());
        let (stdio, mut errors) = stdio();
        let process = spawner
            .helper(HelperKind::SkillCell, &skill_spec(), stdio)
            .unwrap();
        assert!(process.pid() > 0);
        // What it said, to its end: where it ran, before it is reported
        // gone.
        let mut said = String::new();
        errors.read_to_string(&mut said).unwrap();
        assert!(said.contains("spawned"), "the spec it wrote: {said}");
        let helper_dir = said
            .lines()
            .find_map(|line| line.strip_prefix("dir="))
            .map(PathBuf::from)
            .unwrap();
        assert_eq!(helper_dir.parent(), Some(std::env::temp_dir().as_path()));
        assert!(
            helper_dir
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("hatchling-helper-"))
        );
        let exit = process.wait_deadline(Duration::from_secs(10)).unwrap();
        // Gone by the time its end is reported, not some time after.
        assert!(!helper_dir.exists(), "its directory outlived it");
        assert_eq!(exit.code, 0);
        assert_eq!(process.try_wait().unwrap(), Some(exit));
        assert_eq!(process.wait().unwrap(), exit, "and waits say so after");
        drop((process, spawner));
        served.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A run with the longest chat one is given: nearly all quotes, which
    /// are escaped in the spec.
    fn longest_chat() -> crate::cell::ScheduledRun {
        use hatchling_core::conversation::{Bounds, ChatExchange, parse_earlier, parse_history};
        let most = Bounds::MOST;
        let side = "\"".repeat(most.history_bytes / most.exchanges / 4 - 20);
        let mut run = crate::cell::run_cell_tests::run();
        run.chat = true;
        run.history = (0..most.exchanges)
            .map(|n| ChatExchange {
                user: format!("q{n}{side}"),
                assistant: format!("a{n}{side}"),
            })
            .collect();
        let said = "\"".repeat(most.earlier_bytes / most.earlier / 2 - 10);
        run.earlier = (0..most.earlier).map(|n| format!("e{n}{said}")).collect();
        // All of it is what a run may be given.
        let history = serde_json::to_string(&run.history).unwrap();
        assert_eq!(parse_history(&history, &most).unwrap(), run.history);
        let earlier = serde_json::to_string(&run.earlier).unwrap();
        assert_eq!(parse_earlier(&earlier, &most).unwrap(), run.earlier);
        run
    }

    /// A memory run with the most records a night hands one.
    fn longest_night() -> crate::cell::ScheduledRun {
        use hatchling_core::seat::{Origin, Packet, PacketRecord};
        let record = |n: usize| PacketRecord {
            handle: format!("memory:m{n}"),
            fingerprint: String::from("f"),
            origin: Origin::Owner,
            text: "\"".repeat(1_000),
        };
        let mut run = crate::cell::run_cell_tests::run();
        let packet = Packet {
            prompt: String::from("p"),
            assignment: String::from("a"),
            records: (0..crate::memory_loop::MAX_SNAPSHOT_BYTES / 2_200)
                .map(record)
                .collect(),
        };
        let records = serde_json::to_string(&packet.records).unwrap();
        assert!(records.len() > 88_000, "{}", records.len());
        assert!(packet.env().is_ok());
        run.seat = Some(packet);
        run
    }

    /// The longest chat a run is given starts it, whole, and so do the
    /// longest night's records, though the spec is larger than a frame:
    /// every start of a chat that long was refused, so its owner got no
    /// answer from then on.
    #[test]
    fn a_run_given_the_longest_chat_starts_with_all_of_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = run_dir("longest");
        let program = dir.join("helper.sh");
        std::fs::write(&program, "#!/bin/sh\ncat \"$2\" >&2\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cell: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        cell.skill_code = None;
        cell.connected = true;
        let policy = Policy {
            agent_program: Some(cell.agent_bin.clone()),
            ..policy()
        };
        let (spawner, served) = serving_with(program.to_str().unwrap(), policy);
        for run in [longest_chat(), longest_night()] {
            cell.scheduled = Some(run.clone());
            let spec = serde_json::to_string(&cell).unwrap();
            assert!(spec.len() > hatchling_core::framing::MAX_FRAME_BYTES);
            let (stdio, mut errors) = stdio();
            let process = spawner.helper(HelperKind::AgentRun, &spec, stdio).unwrap();
            let mut told = String::new();
            errors.read_to_string(&mut told).unwrap();
            let told: CellConfig = serde_json::from_str(&told).unwrap();
            assert_eq!(told.scheduled, Some(run));
            let exit = process.wait_deadline(Duration::from_secs(10)).unwrap();
            assert_eq!(exit.code, 0);
        }
        drop(spawner);
        served.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A spec past its bound is refused before anything is sent, and by the
    /// spawner whatever it was sent by; and so are frames that don't add up
    /// to it, and bytes that aren't text.
    #[test]
    fn a_spec_past_its_bound_or_not_what_it_said_is_refused() {
        assert_eq!(MAX_SPEC_BYTES, 1_048_576);
        let past = "x".repeat(MAX_SPEC_BYTES + 1);
        let (ours, theirs) = UnixStream::pair().unwrap();
        // Nobody reads the far end: a spec that was sent would wait, and
        // fail in other words.
        let (fds, _) = stdio();
        let refused = Spawner::over(ours)
            .helper(HelperKind::SkillCell, &past, fds)
            .unwrap_err();
        assert_eq!(refused, "a cell spec larger than 1048576 bytes");
        drop(theirs);
        // One of exactly the bound is sent: with nobody there, that fails.
        let most = format!("{{{}}}", " ".repeat(MAX_SPEC_BYTES - 2));
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        let (fds, _) = stdio();
        let gone = Spawner::over(ours)
            .helper(HelperKind::SkillCell, &most, fds)
            .unwrap_err();
        assert!(!gone.contains("larger than"), "{gone}");
        let (ours, theirs) = UnixStream::pair().unwrap();
        for end in [&ours, &theirs] {
            end.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            end.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        assert_eq!(
            read_spec(&theirs, MAX_SPEC_BYTES + 1).unwrap_err(),
            "a cell spec larger than 1048576 bytes"
        );
        // Exactly the bound is taken, put together in order.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for chunk in most.as_bytes().chunks(DELIVERY_CHUNK) {
                    write_frame(&ours, chunk).unwrap();
                }
            });
            assert_eq!(read_spec(&theirs, MAX_SPEC_BYTES).unwrap(), most);
        });
        write_frame(&ours, b"{}").unwrap();
        let refused = read_spec(&theirs, 1).unwrap_err();
        assert!(refused.contains("isn't the 1 bytes"), "{refused}");
        write_frame(&ours, b"\xff").unwrap();
        assert_eq!(
            read_spec(&theirs, 1).unwrap_err(),
            "a cell spec that isn't text"
        );
    }

    /// A helper's directory is the spawner's alone, and goes, with what is
    /// in it, when dropped.
    #[test]
    fn a_helpers_directory_is_private_and_goes_with_it() {
        use std::os::unix::fs::MetadataExt as _;
        let dir = HelperDir::make().unwrap();
        let path = dir.0.clone();
        let made = std::fs::symlink_metadata(&path).unwrap();
        assert!(made.is_dir());
        assert_eq!(made.uid(), hatchling_sys::euid());
        assert_eq!(made.mode() & 0o777, 0o700);
        std::fs::write(path.join("cell-spec.json"), b"{}").unwrap();
        drop(dir);
        assert!(!path.exists());
    }

    /// A helper is killed when the broker asks, when its wait runs past
    /// its deadline, and when the broker drops it.
    #[test]
    fn a_helper_is_killed_on_request_on_its_deadline_and_on_drop() {
        // `yes` runs until it's killed.
        let (spawner, served) = serving("/usr/bin/yes");
        let start = || {
            let (stdio, _) = stdio();
            spawner
                .helper(HelperKind::SkillCell, &skill_spec(), stdio)
                .unwrap()
        };
        let asked = start();
        assert_eq!(asked.try_wait().unwrap(), None, "running");
        asked.terminate().unwrap();
        let exit = asked.wait_deadline(Duration::from_secs(10)).unwrap();
        assert_eq!(exit.code, 128 + 9, "killed: {exit:?}");
        let late = start();
        let started = Instant::now();
        assert!(late.wait_deadline(Duration::from_millis(100)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            late.try_wait().unwrap().is_some(),
            "killed past its deadline"
        );
        let dropped = start();
        let pid = dropped.pid();
        drop(dropped);
        let deadline = Instant::now() + Duration::from_secs(10);
        while hatchling_sys::pid_alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!hatchling_sys::pid_alive(pid), "a dropped helper lived on");
        drop((asked, late, spawner));
        served.join().unwrap();
    }

    /// The spawner starts nothing for a spec its helper doesn't start,
    /// or for a connection that asks for a kill first; a spawner that's
    /// gone starts nothing again.
    #[test]
    fn the_spawner_refuses_a_spec_its_helper_does_not_start() {
        let (spawner, served) = serving("/bin/sh");
        for (helper, spec) in [
            (HelperKind::SkillCell, String::from("{}")),
            (HelperKind::BrowserCell, skill_spec()),
            (HelperKind::AgentRun, skill_spec()),
        ] {
            let (stdio, _) = stdio();
            let refused = spawner.helper(helper, &spec, stdio).unwrap_err();
            assert!(
                refused.contains("the spawner refused the spec"),
                "{refused}"
            );
        }
        let stream = spawner.connect().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        send(&stream, &Request::Kill).unwrap();
        assert!(matches!(receive(&stream).unwrap(), Reply::Refused { .. }));
        drop((stream, spawner));
        served.join().unwrap();
        // Shut, and not only dropped: another test's forked child may hold
        // a copy of the far end for a moment, and it must be seen gone now.
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs.shutdown(std::net::Shutdown::Both).unwrap();
        drop(theirs);
        let gone_spawner = Spawner::over(ours);
        let (stdio, _) = stdio();
        assert!(
            gone_spawner
                .helper(HelperKind::SkillCell, &skill_spec(), stdio)
                .is_err()
        );
        assert!(
            gone_spawner
                .connect()
                .unwrap_err()
                .to_string()
                .contains("lost")
        );
    }

    /// A refused spec's reason can quote a path it named: a newline in one
    /// forges no line in the log.
    #[test]
    fn a_refused_spec_cannot_forge_a_line_in_the_log() {
        let why = "/a\nFORGED spec allowed isn't a path";
        let logged = crate::test_log::captured(|| log_refused_spec(HelperKind::AgentRun, why));
        crate::test_log::assert_no_forged_line(&logged, "FORGED spec allowed");
    }

    /// A helper's stdio is three streams: a directory, as the place to
    /// open the host's files under, is refused for each of them, and
    /// nothing is started; and a log is no cell's input.
    #[test]
    fn a_helpers_stdio_that_isnt_a_stream_is_refused() {
        let (spawner, served) = serving("/bin/sh");
        let log = std::env::temp_dir().join(format!("hatchling-stdio-log-{}", std::process::id()));
        let (mut logged, _) = stdio();
        *logged.first_mut().unwrap() = OwnedFd::from(File::create(&log).unwrap());
        let refused = spawner
            .helper(HelperKind::SkillCell, &skill_spec(), logged)
            .unwrap_err();
        std::fs::remove_file(&log).unwrap();
        assert!(
            refused.starts_with("the helper's stdin: WrittenFile is for output"),
            "{refused}"
        );
        for at in 0..3 {
            let (mut stdio, _) = stdio();
            let place = OwnedFd::from(File::open(std::env::temp_dir()).unwrap());
            let named = ["stdin", "stdout", "stderr"].get(at).unwrap();
            *stdio.get_mut(at).unwrap() = place;
            let refused = spawner
                .helper(HelperKind::SkillCell, &skill_spec(), stdio)
                .unwrap_err();
            assert!(
                refused.starts_with(&format!("the helper's {named}: ")),
                "{refused}"
            );
        }
        drop(spawner);
        served.join().unwrap();
    }

    /// A program the spawner can't start is refused, and leaves no spec;
    /// a malformed request ends its connection.
    #[test]
    fn a_helper_that_cannot_start_leaves_nothing() {
        let (spawner, served) = serving("/nonexistent/hatchling-broker");
        let (stdio, _) = stdio();
        let refused = spawner
            .helper(HelperKind::SkillCell, &skill_spec(), stdio)
            .unwrap_err();
        assert!(
            refused.starts_with("cannot start /nonexistent/hatchling-broker"),
            "{refused}"
        );
        drop(spawner);
        served.join().unwrap();
        let (broker, theirs) = UnixStream::pair().unwrap();
        write_frame(&broker, br#"{"request":"steal"}"#).unwrap();
        let sessions = Sessions::new(Arc::default(), |_| {
            Err(std::io::Error::other("no session here"))
        });
        assert!(
            serve_connection(&theirs, Path::new("/bin/sh"), &policy(), None, &sessions).is_err()
        );
        assert!(gone("x").to_string().contains("cannot be reached: x"));
    }

    /// A Room that can't start, asked through the spawner for anything,
    /// tells the agent it failed, and nothing of the host's paths or OS
    /// errors the failure named (#570).
    #[test]
    fn a_room_that_cannot_start_tells_the_agent_nothing_of_the_host() {
        use crate::room_ops::Rooms;
        const LEAKED: &str = "/var/lib/hatchling/room: Permission denied (os error 13)";
        let sessions = Arc::new(Sessions::new(Arc::default(), |_| {
            Err(std::io::Error::other(LEAKED))
        }));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        // Unfiltered, the spawner says why, as the broker's log does.
        assert!(
            spawner
                .room_page("/workspace/a", 1, 10)
                .unwrap_err()
                .contains(LEAKED)
        );
        let search = RoomSearch {
            pattern: String::from("x"),
            path: String::from("/workspace"),
            glob: None,
            ignore_case: false,
            literal: true,
        };
        let change = RoomChange::Write {
            path: String::from("/workspace/a"),
            bytes: b"a".to_vec(),
            replace: false,
        };
        let told = [
            Rooms::run(&spawner, &crate::room_job::tests::run("a", &["true"]), None).map(|_| ()),
            Rooms::page(&spawner, "/workspace/a", 1, 10).map(|_| ()),
            Rooms::search(&spawner, &search).map(|_| ()),
            Rooms::change(&spawner, &change).map(|_| ()),
            Rooms::take(&spawner, "/workspace/a").map(|_| ()),
            Rooms::list(&spawner, "/workspace").map(|_| ()),
        ];
        for (asked, said) in told.into_iter().enumerate() {
            assert_eq!(
                said,
                Err(String::from(crate::room_session::UNSAID)),
                "ask {asked}"
            );
        }
        drop(spawner);
        served.join().unwrap();
        // A spawner that can't be reached fails every ask with an OS
        // error: the agent is told only that it failed.
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        let gone = Spawner::over(ours);
        let job = crate::room_job::tests::job("a");
        let told = [
            Rooms::run(&gone, &crate::room_job::tests::run("a", &["true"]), None).map(|_| ()),
            Rooms::job(&gone, &job, 0, None).map(|_| ()),
            Rooms::stop(&gone, &job).map(|_| ()),
            Rooms::output(&gone, &job, Stream::Stdout, End::Head).map(|_| ()),
            Rooms::page(&gone, "/workspace/a", 1, 10).map(|_| ()),
            Rooms::search(&gone, &search).map(|_| ()),
            Rooms::change(&gone, &change).map(|_| ()),
            Rooms::take(&gone, "/workspace/a").map(|_| ()),
            Rooms::list(&gone, "/workspace").map(|_| ()),
        ];
        for (asked, said) in told.into_iter().enumerate() {
            assert_eq!(
                said,
                Err(String::from(crate::room_session::UNSAID)),
                "ask {asked} of a spawner gone"
            );
        }
    }

    /// A session that is hung up on while its command waits for a place
    /// waits no longer itself: its ask of the spawner is hung up on in
    /// turn, which is how the spawner knows not to start it. One that is
    /// still there is given its answer.
    #[test]
    fn a_job_is_let_go_when_the_session_that_asked_for_it_is_hung_up_on() {
        use crate::room_ops::Rooms;
        let (ours, theirs) = UnixStream::pair().unwrap();
        let spawner = Spawner::over(ours);
        let wanted = crate::room_job::tests::run("j-1", &["true"]);
        for stays in [true, false] {
            let (agent, session) = UnixStream::pair().unwrap();
            let (told, hung_up) = std::thread::scope(|scope| {
                let asked = scope.spawn(|| Rooms::run(&spawner, &wanted, Some(&session)));
                let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let request: Request =
                    serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                assert!(matches!(request, Request::RoomRun { run } if run == wanted));
                if stays {
                    let answer = crate::room_session::tests::stood_in(1, "j-1");
                    send(&stream, &room_job_reply(Ok(answer))).unwrap();
                } else {
                    // The socket itself is ended: another test's forked
                    // child may hold a copy of this end for a moment.
                    agent.shutdown(std::net::Shutdown::Both).unwrap();
                }
                let hung_up = (&stream).read(&mut [0_u8; 1]).map_err(|error| error.kind());
                // One that still waits is answered by this end closing.
                let _ = stream.shutdown(std::net::Shutdown::Both);
                (asked.join().unwrap(), hung_up)
            });
            assert_eq!(hung_up, Ok(0), "its ask wasn't let go, stays: {stays}");
            let expected = if stays {
                Ok(crate::room_session::tests::stood_in(1, "j-1"))
            } else {
                Err(String::from(crate::room_session::REQUESTER_GONE))
            };
            assert_eq!(told, expected, "stays: {stays}");
        }
    }

    /// An answer that is there is read, though its caller has gone too, and
    /// a spawner that says nothing isn't waited for without end.
    #[test]
    fn an_answer_that_is_there_is_read_whoever_has_gone() {
        for (answers, leaves, expected) in [
            (true, false, Ok(())),
            (true, true, Ok(())),
            (
                false,
                true,
                Err(String::from(crate::room_session::REQUESTER_GONE)),
            ),
            (
                false,
                false,
                Err(String::from("the spawner gave no answer in time")),
            ),
        ] {
            let (spawner, answering) = UnixStream::pair().unwrap();
            let (agent, caller) = UnixStream::pair().unwrap();
            if answers {
                std::io::Write::write_all(&mut &spawner, b"x").unwrap();
            }
            if leaves {
                agent.shutdown(std::net::Shutdown::Both).unwrap();
            }
            assert_eq!(
                answered_first(&answering, &caller, Duration::from_millis(20)),
                expected,
                "answers: {answers}, leaves: {leaves}"
            );
        }
    }

    /// A helper's watch reads how it ended, or that the spawner went
    /// first; a wait past its deadline asks for a kill.
    #[test]
    fn a_watch_reads_the_helpers_end_or_the_spawners() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let process = SpawnedProcess::watching(ours, 7, None).unwrap();
        assert_eq!(process.outcome().unwrap(), None);
        assert!(!process.has_ended().unwrap(), "it runs");
        assert_eq!(
            process.ended_within(Duration::from_millis(10)).unwrap(),
            None
        );
        send(&theirs, &Reply::Exited { status: 3 << 8 }).unwrap();
        let exit = process.ended_within(Duration::from_secs(10)).unwrap();
        assert_eq!(exit.map(|exit| exit.code), Some(3));
        assert_eq!(process.try_wait().unwrap().map(|exit| exit.code), Some(3));
        assert!(process.has_ended().unwrap(), "and is known to have ended");
        let (ours, theirs) = UnixStream::pair().unwrap();
        let gone_first = SpawnedProcess::watching(ours, 8, None).unwrap();
        drop(theirs);
        assert!(gone_first.ended_within(Duration::from_secs(10)).is_err());
        assert!(gone_first.outcome().is_err());
        assert!(gone_first.has_ended().is_err(), "not known either way");
        assert!(wait_error("why").to_string().contains("why"));
        // A wait past its deadline asks the spawner for a kill.
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let late = SpawnedProcess::watching(ours, 9, None).unwrap();
        assert!(late.wait_deadline(Duration::from_millis(10)).is_err());
        let asked = read_frame(&theirs).unwrap();
        assert!(matches!(serde_json::from_slice(&asked), Ok(Request::Kill)));
    }

    /// The group the spawner says it made for a cell is what the cell is known
    /// by, and none when it says none.
    #[test]
    fn a_cell_is_known_by_the_group_the_spawner_made() {
        for made in [Some(PathBuf::from("/cells/one")), None] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let process = SpawnedProcess::watching(ours, 7, made.clone()).unwrap();
            send(&theirs, &Reply::Exited { status: 0 }).unwrap();
            let stderr = File::open("/dev/null").unwrap();
            let helper = crate::browser_cell::Helper::of(Process::Spawned(process), stderr);
            assert_eq!(helper.group(None), made);
        }
    }

    /// `serve_helper` and `trees`, called directly: a spec its helper
    /// doesn't start is refused, and so is a tree change the spawner can't
    /// make.
    #[test]
    fn a_spec_or_a_tree_change_the_spawner_cannot_make_is_refused() {
        let (broker, theirs) = UnixStream::pair().unwrap();
        broker
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (fds, _) = stdio();
        serve_helper(
            &theirs,
            Path::new("/bin/sh"),
            &policy(),
            (HelperKind::SkillCell, "{}"),
            fds.into(),
            None,
        )
        .unwrap();
        assert!(matches!(receive(&broker).unwrap(), Reply::Refused { .. }));
        let (spawner, served) = serving("/bin/sh");
        let cell = CellIdentity {
            principal: 200_000,
            group: 200_000,
            count: 1,
            mapping: Mapping::Subordinate,
        };
        let refused = spawner
            .trees(TreeOp::Give, &[Path::new("/nonexistent/work")], cell)
            .unwrap_err();
        assert!(!refused.is_empty());
        drop(spawner);
        served.join().unwrap();
    }

    /// The policy refuses each field the broker could widen, each on its
    /// own: the identity, the broker's uid in the cell, an endpoint, the
    /// limits and the group; and takes the configured cell as it is.
    #[test]
    fn the_policy_refuses_each_field_it_does_not_configure() {
        let skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        let policy = Policy {
            agent_program: Some(skill.agent_bin.clone()),
            ..policy()
        };
        assert_eq!(policy.check(HelperKind::SkillCell, &skill), Ok(()));
        let refused = |change: &dyn Fn(&mut CellConfig), helper: HelperKind| {
            let mut config = skill.clone();
            change(&mut config);
            policy.check(helper, &config).unwrap_err()
        };
        assert_eq!(
            refused(&|config| config.skill_code = None, HelperKind::SkillCell),
            "not a cell skill-cell starts"
        );
        assert_eq!(
            refused(&|config| config.uid_base += 1, HelperKind::SkillCell),
            "its identity isn't the configured cell's"
        );
        assert_eq!(
            refused(&|config| config.uid_count += 1, HelperKind::SkillCell),
            "its identity isn't the configured cell's"
        );
        assert_eq!(
            refused(&|config| config.gid_base = Some(0), HelperKind::SkillCell),
            "its identity isn't the configured cell's"
        );
        assert_eq!(
            refused(
                &|config| config.broker_uid_in_cell += 1,
                HelperKind::SkillCell
            ),
            "its broker isn't the configured cell's"
        );
        let run = |config: &mut CellConfig| {
            config.skill_code = None;
            config.scheduled = Some(crate::cell::ScheduledRun {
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
            });
        };
        assert_eq!(
            refused(
                &|config| {
                    run(config);
                    config.connected = false;
                },
                HelperKind::AgentRun
            ),
            "a cell with an endpoint"
        );
        let mut connected_run = skill.clone();
        run(&mut connected_run);
        connected_run.connected = true;
        assert_eq!(policy.check(HelperKind::AgentRun, &connected_run), Ok(()));
    }

    /// The speech cell `hatchling-broker voice on` and the settings make, and
    /// the policy that takes it: its models are in `dir`. With a `voice`, it
    /// speaks.
    fn speech_cell(dir: &Path, voice: Option<&str>) -> (CellConfig, Policy) {
        let part = SpeechPart {
            models: dir.to_path_buf(),
            voice: voice.map(String::from),
        };
        let cell = CellConfig::speech(
            "speech",
            crate::CellIds::Own,
            PathBuf::from("/opt/speech"),
            part,
            PathBuf::from("/group"),
        )
        .unwrap();
        let policy = Policy {
            speech_program: Some(cell.agent_bin.clone()),
            speech_models: dir.to_path_buf(),
            cgroup: Some(PathBuf::from("/group")),
            ..policy()
        };
        (cell, policy)
    }

    /// A change to a cell's configuration.
    type Change<'a> = &'a dyn Fn(&mut CellConfig);

    /// WO-049: a speech cell runs the configured program on the models `voice
    /// on` gets, in a group, held to its own limits, and is nothing besides.
    #[test]
    fn a_speech_cell_is_the_configured_one_and_nothing_besides() {
        let (cell, policy) = speech_cell(&std::fs::canonicalize("/usr").unwrap(), None);
        assert_eq!(policy.check(HelperKind::SpeechCell, &cell), Ok(()));
        let refused = |change: &dyn Fn(&mut CellConfig)| {
            let mut changed = cell.clone();
            change(&mut changed);
            policy.check(HelperKind::SpeechCell, &changed).unwrap_err()
        };
        let not_one = "not a cell speech-cell starts";
        let dirs = crate::cell::HarnessDirs {
            work: PathBuf::from("/work"),
            scratch: PathBuf::from("/scratch"),
            args: Vec::new(),
            network: None,
        };
        let browser = crate::cell::BrowserDirs {
            browser_dir: PathBuf::from("/browser"),
            browser_name: String::from("chrome"),
            fonts: None,
            nss: Vec::new(),
            ca_keys: Vec::new(),
            relay: 2,
            handoff: PathBuf::from("/browser.sock"),
        };
        let cases: [(Change<'_>, &str); 11] = [
            (&|cell| cell.speech = None, not_one),
            (&|cell| cell.connected = true, not_one),
            (
                &|cell| cell.skill_code = Some(PathBuf::from("/usr")),
                not_one,
            ),
            (&|cell| cell.harness = Some(dirs.clone()), not_one),
            (&|cell| cell.browser = Some(browser.clone()), not_one),
            (&|cell| cell.sign_ins_for = Some(String::from("p")), not_one),
            (
                &|cell| cell.uid_base += 1,
                "its identity isn't the configured cell's",
            ),
            (
                &|cell| cell.limits.memory = None,
                "its limits aren't the configured ones",
            ),
            (
                &|cell| cell.cgroup = None,
                "its group isn't the delegated group",
            ),
            (
                &|cell| cell.agent_bin = PathBuf::from("/bin/sh"),
                "its program isn't the configured speech one",
            ),
            (
                &|cell| cell.speech.as_mut().unwrap().models = PathBuf::from("/etc"),
                "its models aren't the ones voice on gets",
            ),
        ];
        for (change, why) in cases {
            assert_eq!(refused(change), why);
        }
        // Where there's no group to hold it, none is started.
        let mut free = cell.clone();
        free.cgroup = None;
        let ungrouped = Policy {
            cgroup: None,
            ..policy.clone()
        };
        assert_eq!(
            ungrouped.check(HelperKind::SpeechCell, &free).unwrap_err(),
            "its group isn't the delegated group"
        );
        let unnamed = Policy {
            speech_program: None,
            ..policy
        };
        assert_eq!(
            unnamed.check(HelperKind::SpeechCell, &cell).unwrap_err(),
            "its program isn't the configured speech one"
        );
    }

    /// The one that speaks is held to less, and has a voice that's pinned: its
    /// name is a word its program is started with, and part of a file's name.
    #[test]
    fn a_speech_cell_speaks_in_a_pinned_voice_only() {
        let usr = std::fs::canonicalize("/usr").unwrap();
        for voice in crate::speech_files::voices() {
            let (cell, policy) = speech_cell(&usr, Some(voice));
            assert_eq!(policy.check(HelperKind::SpeechCell, &cell), Ok(()));
        }
        for voice in ["", "Harper", "../harper", "harper ", "nobody"] {
            let (cell, policy) = speech_cell(&usr, Some(voice));
            assert_eq!(
                policy.check(HelperKind::SpeechCell, &cell).unwrap_err(),
                "its voice isn't one voice on gets"
            );
        }
        // Neither has the other's limits.
        let (mut speaks, policy) = speech_cell(&usr, Some("harper"));
        let (mut listens, _) = speech_cell(&usr, None);
        std::mem::swap(&mut speaks.limits, &mut listens.limits);
        for cell in [speaks, listens] {
            assert_eq!(
                policy.check(HelperKind::SpeechCell, &cell).unwrap_err(),
                "its limits aren't the configured ones"
            );
        }
    }

    /// And no other cell is given what it has: its program, its models, or a
    /// speech cell's own part.
    #[test]
    fn no_other_cell_is_given_the_speech_cells_parts() {
        let (cell, policy) = speech_cell(&std::fs::canonicalize("/usr").unwrap(), None);
        let browser = crate::cell::BrowserDirs {
            browser_dir: PathBuf::from("/opt/browser"),
            browser_name: String::from("chrome"),
            fonts: None,
            nss: Vec::new(),
            ca_keys: Vec::new(),
            relay: 1,
            handoff: PathBuf::from("/tmp/handoff"),
        };
        let others: [(HelperKind, Change<'_>); 3] = [
            (HelperKind::AgentRun, &|cell| cell.connected = true),
            (HelperKind::SkillCell, &|cell| {
                cell.skill_code = Some(PathBuf::from("/usr"));
            }),
            (HelperKind::BrowserCell, &|cell| {
                cell.browser = Some(browser.clone());
            }),
        ];
        for (helper, change) in others {
            let mut both = cell.clone();
            change(&mut both);
            let mut without = both.clone();
            without.speech = None;
            assert!(helper.starts(&without), "{helper:?}");
            assert_eq!(
                policy.check(helper, &both).unwrap_err(),
                format!("not a cell {} starts", helper.subcommand())
            );
        }
        // Nor does any of them start one that's a speech cell and nothing else.
        for helper in [
            HelperKind::AgentRun,
            HelperKind::SkillCell,
            HelperKind::BrowserCell,
        ] {
            assert!(!helper.starts(&cell), "{helper:?}");
        }
        for path in [&cell.agent_bin, &cell.speech.as_ref().unwrap().models] {
            assert!(policy.paths.allow(path).is_err(), "{path:?}");
        }
        assert_eq!(
            host_paths(&cell),
            [cell.agent_bin.clone(), PathBuf::from("/usr")]
        );
        let mut renamed = cell;
        for path in host_paths_mut(&mut renamed) {
            path.push("x");
        }
        assert_eq!(
            host_paths(&renamed),
            [PathBuf::from("/opt/speech/x"), PathBuf::from("/usr/x")]
        );
    }

    /// A run cell runs the configured agent's program and nothing else:
    /// it holds the vault channel, and the broker's own program in its
    /// place would have the grants' secrets. With none configured, no run
    /// cell starts.
    #[test]
    fn a_run_cell_runs_only_the_configured_agents_program() {
        let (agent, broker_in_cell) =
            agent_identity(&|key| crate::cell::env_value(std::env::var(key))).unwrap();
        let mut run: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        run.skill_code = None;
        run.connected = true;
        run.uid_base = agent.principal;
        run.uid_count = agent.count;
        run.gid_base = Some(agent.group);
        run.broker_uid_in_cell = broker_in_cell;
        run.scheduled = Some(crate::cell::ScheduledRun {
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
        });
        let configured = Policy {
            agent_program: Some(run.agent_bin.clone()),
            ..policy()
        };
        let checked = |policy: &Policy, run: &CellConfig| policy.check(HelperKind::AgentRun, run);
        assert_eq!(checked(&configured, &run), Ok(()));
        let unconfigured = Policy {
            agent_program: None,
            ..configured.clone()
        };
        let other = Policy {
            agent_program: Some(run.agent_bin.with_file_name("agent")),
            ..configured
        };
        for policy in [&unconfigured, &other] {
            assert_eq!(
                checked(policy, &run).unwrap_err(),
                "its program isn't the configured agent's"
            );
        }
        // A skill cell's program is its own verified code, as before.
        let skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        assert_eq!(unconfigured.check(HelperKind::SkillCell, &skill), Ok(()));
    }

    /// A run cell is held to the agent's identity, which the configuration
    /// may set apart (`HATCHLING_CELL_UID_BASE`); a skill cell to a skill
    /// cell's. Neither passes as the other.
    #[test]
    fn a_run_cell_runs_as_the_agent_and_a_skill_cell_as_a_skill_cell() {
        let agent = CellIdentity::direct(300_000, 1);
        let skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        let policy = Policy {
            agent: RunsAs {
                identity: agent,
                broker_in_cell: 7,
            },
            agent_program: Some(skill.agent_bin.clone()),
            ..policy()
        };
        assert_eq!(policy.check(HelperKind::SkillCell, &skill), Ok(()));
        let as_agent = |config: &mut CellConfig| {
            config.uid_base = agent.principal;
            config.uid_count = agent.count;
            config.gid_base = Some(agent.group);
            config.broker_uid_in_cell = 7;
        };
        let mut run = skill.clone();
        run.skill_code = None;
        run.scheduled = Some(crate::cell::ScheduledRun {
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
        });
        run.connected = true;
        assert_eq!(
            policy.check(HelperKind::AgentRun, &run).unwrap_err(),
            "its identity isn't the configured cell's"
        );
        as_agent(&mut run);
        assert_eq!(policy.check(HelperKind::AgentRun, &run), Ok(()));
        run.broker_uid_in_cell = 8;
        assert_eq!(
            policy.check(HelperKind::AgentRun, &run).unwrap_err(),
            "its broker isn't the configured cell's"
        );
        let mut skill_as_agent = skill;
        as_agent(&mut skill_as_agent);
        assert_eq!(
            policy
                .check(HelperKind::SkillCell, &skill_as_agent)
                .unwrap_err(),
            "its identity isn't the configured cell's"
        );
    }

    /// The policy refuses limits and a group the configuration doesn't
    /// give, each on its own.
    #[test]
    fn the_policy_refuses_limits_and_a_group_it_does_not_configure() {
        let policy = policy();
        let skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        let refused = |change: &dyn Fn(&mut CellConfig)| {
            let mut config = skill.clone();
            change(&mut config);
            policy.check(HelperKind::SkillCell, &config).unwrap_err()
        };
        assert_eq!(
            refused(&|config| config.limits.processes = Some(1 << 20)),
            "its limits aren't the configured ones"
        );
        assert_eq!(
            refused(&|config| config.limits.memory = Some(u64::MAX)),
            "its limits aren't the configured ones"
        );
        assert_eq!(
            refused(&|config| config.cgroup = Some(PathBuf::from("/sys/fs/cgroup/elsewhere"))),
            "its group isn't the delegated group"
        );
        // With a delegated group: that group itself, which the spawner makes
        // the cell's group in, and nothing else.
        let delegated = Policy {
            cgroup: Some(PathBuf::from("/sys/fs/cgroup/hatchling")),
            ..policy.clone()
        };
        let in_group = |group: Option<&str>| {
            let mut config = skill.clone();
            config.cgroup = group.map(PathBuf::from);
            delegated.check(HelperKind::SkillCell, &config)
        };
        assert_eq!(in_group(Some("/sys/fs/cgroup/hatchling")), Ok(()));
        for outside in [
            None,
            Some("/sys/fs/cgroup/hatchling/cell-1"),
            Some("/sys/fs/cgroup/hatchling/cell-1/deeper"),
            Some("/sys/fs/cgroup/hatchling/.."),
            Some("/sys/fs/cgroup/other/cell-1"),
        ] {
            assert!(in_group(outside).is_err(), "{outside:?}");
        }
    }

    /// A browser's cell is held to a browser's limits, which aren't a skill's.
    #[test]
    fn the_policy_holds_a_browser_to_its_own_limits() {
        let mut cell: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        cell.browser = Some(crate::cell::BrowserDirs {
            browser_dir: PathBuf::from("/opt/browser"),
            browser_name: String::from("chrome"),
            fonts: None,
            nss: Vec::new(),
            ca_keys: Vec::new(),
            relay: 1,
            handoff: PathBuf::from("/tmp/handoff"),
        });
        let refused =
            |cell: &CellConfig| policy().check(HelperKind::BrowserCell, cell).unwrap_err();
        assert_eq!(refused(&cell), "its limits aren't the configured ones");
        cell.limits = crate::browser_session::browser_limits();
        // They're right, and what's asked next isn't.
        assert_eq!(refused(&cell), "its group isn't the delegated group");
    }

    /// A path a cell may be given: one the operator configured, exactly
    /// or under a configured directory, or inside a run directory of the
    /// broker's own; nothing else, each refusal on its own.
    #[test]
    fn a_cell_is_given_only_configured_paths_and_the_brokers_own_run_directories() {
        use std::os::unix::fs::PermissionsExt as _;
        let run = broker_run_dir("paths");
        let paths = Paths {
            exact: std::collections::BTreeSet::from([PathBuf::from("/opt/agent/bin/agent")]),
            under: vec![PathBuf::from("/srv/fonts")],
            ..paths()
        };
        for allowed in [
            PathBuf::from("/opt/agent/bin/agent"),
            PathBuf::from("/srv/fonts/a.ttf"),
            run.clone(),
            run.join("skill"),
            run.join("not/yet/made"),
        ] {
            assert_eq!(paths.allow(&allowed), Ok(()), "{}", allowed.display());
        }
        let temp = std::env::temp_dir();
        for refused in [
            PathBuf::from("agent"),
            PathBuf::from("/opt/agent/bin/agent2"),
            PathBuf::from("/opt/agent/bin"),
            PathBuf::from("/srv/fonts/../vault"),
            run.join("../hatchling-vault"),
            temp.join("hatchling-other-1"),
            temp.clone(),
            PathBuf::from("/etc/shadow"),
        ] {
            assert!(paths.allow(&refused).is_err(), "{}", refused.display());
        }
        // The broker's own, owner-only, but not named as a run directory:
        // refused.
        let unnamed = temp.join(format!("hatchling-other-{}", std::process::id()));
        std::fs::create_dir_all(&unnamed).unwrap();
        std::fs::set_permissions(&unnamed, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            paths.allow(&unnamed.join("skill")).is_err(),
            "not a run directory's name"
        );
        std::fs::remove_dir_all(&unnamed).unwrap();
        // Another owner's, or a directory others can write: refused.
        let elsewhere = Paths {
            owner: hatchling_sys::euid() + 1,
            ..paths.clone()
        };
        assert!(
            elsewhere.allow(&run.join("skill")).is_err(),
            "another owner's"
        );
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(
            paths.allow(&run.join("skill")).is_err(),
            "writable by others"
        );
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        // A link, as the run directory or on the way into it: refused.
        let linked = temp.join(format!("hatchling-harness-link-{}", std::process::id()));
        let _ = std::fs::remove_file(&linked);
        std::os::unix::fs::symlink("/etc", &linked).unwrap();
        assert!(
            paths.allow(&linked.join("shadow")).is_err(),
            "a linked run dir"
        );
        std::fs::remove_file(&linked).unwrap();
        std::os::unix::fs::symlink("/etc", run.join("away")).unwrap();
        assert!(
            paths.allow(&run.join("away/shadow")).is_err(),
            "a link inside"
        );
        std::fs::remove_dir_all(&run).unwrap();
    }

    /// Every path a cell spec names is held to the policy: the program,
    /// the skill's code, a harness's trees, tools and handoff, and a
    /// browser's directory, program, handoff, fonts and modules.
    #[test]
    fn every_host_path_a_spec_names_is_checked() {
        let mut config = CellConfig::skill("paths").unwrap();
        config.agent_bin = PathBuf::from("/p/agent");
        config.skill_code = Some(PathBuf::from("/p/code"));
        config.harness = Some(crate::cell::HarnessDirs {
            work: PathBuf::from("/p/work"),
            scratch: PathBuf::from("/p/scratch"),
            args: Vec::new(),
            network: Some(crate::cell::HarnessNetwork {
                relay: 1,
                handoff: PathBuf::from("/p/relay.sock"),
                tools: vec![(PathBuf::from("/p/tool"), String::from("tool"))],
                env: Vec::new(),
            }),
        });
        config.browser = Some(crate::cell::BrowserDirs {
            browser_dir: PathBuf::from("/p/browser"),
            browser_name: String::from("chrome"),
            fonts: Some(PathBuf::from("/p/fonts")),
            nss: vec![PathBuf::from("/p/nss.so")],
            ca_keys: Vec::new(),
            relay: 2,
            handoff: PathBuf::from("/p/browser.sock"),
        });
        let named: std::collections::BTreeSet<String> = host_paths(&config)
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        let expected = [
            "/p/agent",
            "/p/code",
            "/p/work",
            "/p/scratch",
            "/p/relay.sock",
            "/p/tool",
            "/p/browser",
            "/p/browser/chrome",
            "/p/browser.sock",
            "/p/fonts",
            "/p/nss.so",
        ];
        assert_eq!(
            named,
            expected.iter().map(|path| (*path).to_owned()).collect()
        );
        // One path outside the policy, and the spec is refused.
        let policy = policy();
        let skill: CellConfig = serde_json::from_str(&skill_spec()).unwrap();
        let mut outside = skill;
        outside.skill_code = Some(PathBuf::from("/etc"));
        assert!(
            policy
                .check(HelperKind::SkillCell, &outside)
                .unwrap_err()
                .contains("/etc isn't a path a cell may be given")
        );
    }

    /// Deliveries go to the owner the settings name, not to whoever runs
    /// the spawner: the policy's owner is read from them. (In a child run
    /// with `HATCHLING_OWNER_UID`, as the owner is read once a process.)
    #[test]
    fn the_policy_gives_deliveries_to_the_owner_the_settings_name() {
        const CHILD: &str = "HATCHLING_TEST_POLICY_OWNER_CHILD";
        let named = hatchling_sys::euid().wrapping_add(4242);
        if std::env::var_os(CHILD).is_some() {
            let agent = hatchling_sys::euid().max(1);
            let settings = std::collections::HashMap::from([
                (
                    "HATCHLING_BROKER_SOCKET",
                    String::from("/tmp/hatchling-policy-owner/broker.sock"),
                ),
                ("HATCHLING_AGENT_UID", agent.to_string()),
                (
                    "HATCHLING_VAULT_DIR",
                    String::from("/tmp/hatchling-policy-owner/vault"),
                ),
            ]);
            let get = |key: &str| settings.get(key).cloned();
            let read = Policy::parse(
                &get,
                PathBuf::from("/tmp/hatchling-policy-owner-temp"),
                (hatchling_sys::euid(), hatchling_sys::egid()),
            )
            .unwrap();
            assert_eq!(
                read.owner, named,
                "deliveries would go to whoever runs the spawner, not the owner the settings name"
            );
            return;
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "spawner::tests::the_policy_gives_deliveries_to_the_owner_the_settings_name",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("HATCHLING_OWNER_UID", named.to_string())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    /// The policy a broker's settings give: its configured cell, and the
    /// paths they name, beside its run directories.
    #[test]
    fn the_policy_is_read_from_the_brokers_settings() {
        let owner = hatchling_sys::euid();
        // An agent uid a broker here could map, as its cells' base is now
        // that uid: unprivileged, its own; as root, any but root's.
        let agent = if owner == 0 { 1 } else { owner };
        let settings = std::collections::HashMap::from([
            (
                "HATCHLING_BROKER_SOCKET",
                String::from("/tmp/hatchling-policy/broker.sock"),
            ),
            ("HATCHLING_AGENT_UID", agent.to_string()),
            (
                "HATCHLING_VAULT_DIR",
                String::from("/tmp/hatchling-policy/vault"),
            ),
            ("HATCHLING_AGENT_BIN", String::from("/opt/hatchling/agent")),
            ("HATCHLING_HARNESS_TOOLS", String::from("/usr/bin/env")),
            ("HATCHLING_SPEECH", String::from("/opt/hatchling/speech")),
        ]);
        let get = |key: &str| settings.get(key).cloned();
        let temp = PathBuf::from("/tmp/hatchling-policy-temp");
        let read = Policy::parse(&get, temp.clone(), (owner, hatchling_sys::egid())).unwrap();
        assert_eq!(read.paths.temp, temp);
        assert_eq!(read.paths.owner, owner);
        // A harness's tools aren't among them (WO-019): its cell is given
        // copies, in the broker's own run directories.
        assert_eq!(
            read.paths.exact,
            std::collections::BTreeSet::from([PathBuf::from("/opt/hatchling/agent")])
        );
        assert!(read.paths.under.is_empty(), "no scheduler, no fonts");
        // Nor is the speech program: no other cell may be given it.
        let speech = (read.speech_program.as_deref(), read.speech_models.as_path());
        let named = Some(Path::new("/opt/hatchling/speech"));
        assert_eq!(speech, (named, crate::speech_cell::models()));
        let reference = CellConfig::skill_with("policy", get).unwrap();
        assert_eq!(read.skill.identity, reference.identity());
        assert_eq!(read.skill.broker_in_cell, reference.broker_uid_in_cell);
        assert_eq!(
            (read.agent.identity, read.agent.broker_in_cell),
            agent_identity(&get).unwrap()
        );
        assert_eq!(read.limits, reference.limits);
        // No artifacts, no workspace; deliveries are the recorded owner's.
        assert_eq!(read.workspace, None);
        assert_eq!(read.owner, crate::owner::owner().unwrap());
        let delivering = |key: &str| match key {
            "HATCHLING_ARTIFACT_DIR" => Some(String::from("/tmp/hatchling-policy-builds")),
            "HATCHLING_ARTIFACT_WORKSPACE" => Some(String::from("/tmp/hatchling-policy-out")),
            _ => get(key),
        };
        let read =
            Policy::parse(&delivering, temp.clone(), (owner, hatchling_sys::egid())).unwrap();
        assert_eq!(
            read.workspace.as_deref(),
            Some(Path::new("/tmp/hatchling-policy-out"))
        );
        // As root, a run cell's base may be set apart from a skill cell's:
        // then the agent's identity is its own.
        if owner == 0 {
            let base = (reference.uid_base + 1).to_string();
            let apart = |key: &str| {
                if key == "HATCHLING_CELL_UID_BASE" {
                    Some(base.clone())
                } else {
                    get(key)
                }
            };
            let read = Policy::parse(&apart, temp.clone(), (owner, hatchling_sys::egid())).unwrap();
            assert_eq!(read.skill.identity, reference.identity());
            assert_eq!(read.agent.identity.principal, reference.uid_base + 1);
        }
        // The room disk: kept by a spawner run as root alone, as the
        // settings make it, and apart from everything else kept.
        assert_eq!(
            read.room.is_some(),
            owner == 0,
            "a room disk kept by a spawner not run as root, or not by one that is"
        );
        if owner == 0 {
            assert_eq!(read.room, Some(RoomDisk::parse(get).unwrap()));
            let overlapping = |key: &str| {
                (key == "HATCHLING_ROOM_DISK_DIR")
                    .then(|| String::from("/tmp/hatchling-policy/vault/room"))
                    .or_else(|| get(key))
            };
            assert!(
                Policy::parse(&overlapping, temp.clone(), (owner, hatchling_sys::egid())).is_err(),
                "a room disk inside the vault was kept"
            );
        }
        // Settings that don't parse: no policy.
        for (name, value) in [
            ("HATCHLING_SEARCH", "bing"),
            ("HATCHLING_ROOM_DISK_SIZE", "1M"),
            ("HATCHLING_SPEECH", "speech"),
        ] {
            let broken = |key: &str| {
                (key == name)
                    .then(|| String::from(value))
                    .or_else(|| get(key))
            };
            let read = Policy::parse(&broken, temp.clone(), (owner, hatchling_sys::egid()));
            assert!(read.is_err(), "{name} of {value} was taken");
        }
        // This process isn't a broker: without its settings, no policy.
        if std::env::var_os("HATCHLING_BROKER_SOCKET").is_none() {
            assert!(Policy::from_env().is_err());
        }
    }

    #[test]
    fn the_spawner_runs_only_as_the_broker_starts_it() {
        let failure = format!("{:?}", ExitCode::FAILURE);
        assert_eq!(format!("{:?}", spawner_main()), failure);
        assert_eq!(format!("{:?}", refuse_to_run("why")), failure);
        assert!(spawner().is_none());
    }

    /// A file to hand over reaches the spawner's one session a piece at a
    /// time, starts it when there is none, and comes back whole. One that
    /// changes while it is read isn't handed back; one that may not be
    /// asked for is refused by the spawner, and starts nothing.
    #[test]
    fn a_file_is_taken_whole_through_the_session() {
        use crate::room_job::tests::run;
        use crate::room_session::tests::{stand_ins, stood_file, stood_in};
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let asked = spawner.connect().unwrap();
        let invalid = Request::RoomTake {
            path: String::from("/etc/passwd"),
        };
        send(&asked, &invalid).unwrap();
        assert!(matches!(
            receive(&asked).unwrap(),
            Reply::Refused { reason } if reason.contains("from the workspace")
        ));
        assert_eq!(started.load(Ordering::SeqCst), 0, "started for nothing");
        // Many pieces, and a last one short of a whole one.
        let whole = stood_file(1, "/workspace/out.bin");
        assert!(whole.len() > 3 * hatchling_core::room::TAKE_BYTES);
        assert_eq!(spawner.room_take("/workspace/out.bin"), Ok(whole));
        assert_eq!(started.load(Ordering::SeqCst), 1);
        // A job is run in the session a take started, and a file taken in
        // it after.
        assert_eq!(spawner.room_run(&run("j", &["true"])), Ok(stood_in(1, "j")));
        let changed = spawner.room_take("/workspace/changing").unwrap_err();
        assert_eq!(changed, TAKE_CHANGED);
        assert_eq!(started.load(Ordering::SeqCst), 1);
        drop((asked, spawner));
        served.join().unwrap();
    }

    /// A file that may not be asked for is refused by whoever asks, before
    /// the spawner is asked anything.
    #[test]
    fn a_file_that_may_not_be_taken_never_reaches_the_spawner() {
        let (alone, closed) = UnixStream::pair().unwrap();
        closed.shutdown(std::net::Shutdown::Both).unwrap();
        drop(closed);
        let nobody = Spawner::over(alone);
        for (path, why) in [
            ("/etc/passwd", "from the workspace"),
            ("workspace/a", "absolute"),
            ("/workspace/", "a directory"),
        ] {
            let refused = nobody.room_take(path).unwrap_err();
            assert!(refused.contains(why), "{path}: {refused}");
        }
        let unasked = nobody.room_take("/workspace/a").unwrap_err();
        assert!(!unasked.contains("workspace"), "{unasked}");
    }

    /// What the spawner says of a file is held by the broker to what it
    /// asked: the bytes of the length it was told, never past the bound,
    /// and nothing that answers something else.
    #[test]
    fn a_file_taken_is_read_as_the_spawner_says_it_within_the_bound() {
        let answering = |reply: Reply, frames: Vec<Vec<u8>>| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let answered = std::thread::spawn(move || {
                let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
                let request: Request =
                    serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                let Request::RoomTake { path } = request else {
                    unreachable!("asked {request:?}");
                };
                send(&stream, &reply).unwrap();
                for frame in frames {
                    write_frame(&stream, &frame).unwrap();
                }
                path
            });
            (Spawner::over(ours), answered)
        };
        let (spawner, answered) = answering(
            Reply::RoomTook { size: 5 },
            vec![b"ab".to_vec(), b"cde".to_vec()],
        );
        // Asked as a session's Room is: through `Rooms`.
        assert_eq!(
            crate::room_ops::Rooms::take(&spawner, "/workspace/a"),
            Ok(b"abcde".to_vec())
        );
        assert_eq!(answered.join().unwrap(), "/workspace/a");
        let (spawner, answered) = answering(Reply::RoomTook { size: 0 }, Vec::new());
        assert_eq!(spawner.room_take("/workspace/empty"), Ok(Vec::new()));
        answered.join().unwrap();
        let (spawner, answered) = answering(
            Reply::RoomTook {
                size: TAKE_MOST + 1,
            },
            Vec::new(),
        );
        assert_eq!(spawner.room_take("/workspace/big"), Err(take_too_large()));
        answered.join().unwrap();
        let (spawner, answered) = answering(Reply::RoomTook { size: 5 }, vec![b"ab".to_vec()]);
        assert!(
            spawner.room_take("/workspace/a").is_err(),
            "a stream short of its size"
        );
        answered.join().unwrap();
        let (spawner, answered) = answering(Reply::RoomTook { size: 2 }, vec![b"abc".to_vec()]);
        assert!(spawner.room_take("/workspace/a").is_err());
        answered.join().unwrap();
        let refused = Reply::Refused {
            reason: String::from("the Room has no such file"),
        };
        let (spawner, answered) = answering(refused, Vec::new());
        assert_eq!(
            spawner.room_take("/workspace/a"),
            Err(String::from("the Room has no such file"))
        );
        answered.join().unwrap();
        let (spawner, answered) = answering(Reply::Done, Vec::new());
        assert_eq!(
            spawner.room_take("/workspace/a"),
            Err(String::from("the spawner answered out of step"))
        );
        answered.join().unwrap();
    }

    /// From which byte on what is said of a stand-in file is changed, and
    /// how.
    type Swap = Option<(u64, fn(&mut Took))>;

    /// A file put together with no deadline.
    fn together(piece: impl FnMut(u64) -> Result<Took, String>) -> Result<Vec<u8>, String> {
        assembled(piece, || false)
    }

    /// A file that takes too long to read is let go before its next piece:
    /// the deadline is looked at before each piece after the first, and
    /// one in time is put together whole. The broker waits past it.
    #[test]
    fn a_file_that_takes_too_long_is_let_go() {
        assert!(TAKE_TIMEOUT > TAKE_TIME + Duration::from_secs(10));
        assert_eq!(TAKE_TIME, Duration::from_secs(120));
        let whole = whole();
        for (looks, asked) in [(0, 1), (1, 2), (2, 3)] {
            let pieces = file(5 * whole, None);
            let mut asked_for = 0;
            let mut looked = 0;
            let taken = assembled(
                |at| {
                    asked_for += 1;
                    pieces(at)
                },
                || {
                    looked += 1;
                    looked > looks
                },
            );
            assert_eq!(taken, Err(String::from(TAKE_LATE)), "late after {looks}");
            assert_eq!(asked_for, asked, "late after {looks}");
        }
        let mut looked = 0;
        let taken = assembled(file(3 * whole, None), || {
            looked += 1;
            false
        });
        assert_eq!(
            taken.map(|bytes| bytes.len()),
            Ok(3 * usize::try_from(whole).unwrap())
        );
        assert_eq!(looked, 2, "the first piece needs no look, each after does");
        assert_eq!(
            assembled(file(9, None), || true).map(|bytes| bytes.len()),
            Ok(9)
        );
    }

    /// A whole piece of a file, as the Room hands one back.
    fn whole() -> u64 {
        u64::try_from(hatchling_core::room::TAKE_BYTES).unwrap()
    }

    /// A file of `size` bytes, each its byte's place mod 251, its pieces as
    /// a supervisor would read them; `swap` changes what is said of it from
    /// a piece on.
    fn file(size: u64, swap: Swap) -> impl Fn(u64) -> Result<Took, String> {
        move |at: u64| -> Result<Took, String> {
            let to = at.saturating_add(whole()).min(size);
            let mut took = Took {
                bytes: (at..to).map(|at| u8::try_from(at % 251).unwrap()).collect(),
                size,
                ino: 9,
                changed: 7,
            };
            if let Some((from, change)) = swap {
                if at >= from {
                    change(&mut took);
                }
            }
            Ok(took)
        }
    }

    /// A file is put together from its pieces, each asked for from where
    /// the last ended, only while it is the same file, of the same length,
    /// within the bound.
    #[test]
    fn a_file_is_put_together_only_as_the_same_file_within_the_bound() {
        assert_eq!(
            u64::try_from(TAKE_MOST).unwrap(),
            hatchling_core::room::TAKE_FILE_BYTES
        );
        let whole = whole();
        let expected = |size: u64| -> Vec<u8> {
            (0..size)
                .map(|at| u8::try_from(at % 251).unwrap())
                .collect()
        };
        for size in [0, 1, whole - 1, whole, whole + 1, 3 * whole + 5] {
            let mut asked = Vec::new();
            let pieces = file(size, None);
            let taken = together(|at| {
                asked.push(at);
                pieces(at)
            });
            assert_eq!(taken, Ok(expected(size)), "{size}");
            let wanted: Vec<u64> = (0..size.div_ceil(whole).max(1))
                .map(|piece| piece * whole)
                .collect();
            assert_eq!(asked, wanted, "{size}");
        }
        // The most a file may be is handed back; one byte more, after its
        // first piece is read, is not.
        let most = u64::try_from(TAKE_MOST).unwrap();
        assert_eq!(
            together(file(most, None)).map(|bytes| bytes.len()),
            Ok(TAKE_MOST)
        );
        let mut asked = 0;
        let over = file(most + 1, None);
        let taken = together(|at| {
            asked += 1;
            over(at)
        });
        assert_eq!(
            taken,
            Err(String::from(
                "the file is larger than 8 MiB, the most a file handed over may be"
            ))
        );
        assert_eq!(asked, 1, "read on past the bound");
        assert_eq!(together(file(u64::MAX, None)), Err(take_too_large()));
        // A file that is another, or another length, or changed, after
        // its first piece.
        let changes: [fn(&mut Took); 3] = [
            |took| took.ino += 1,
            |took| took.size += 1,
            |took| took.changed += 1,
        ];
        for change in changes {
            let taken = together(file(3 * whole, Some((whole, change))));
            assert_eq!(taken, Err(String::from(TAKE_CHANGED)));
        }
    }

    /// A file put together is never more nor less than its length, whatever
    /// the session let through, and a piece that isn't handed back ends it.
    #[test]
    fn a_file_is_never_put_together_from_what_isnt_its_pieces() {
        let whole = whole();
        // A piece of nothing where the file goes on is the end of it: it
        // isn't asked for again. (Asked again, this stand-in stops it.)
        let mut asked = 0;
        let emptied = file(3 * whole, Some((whole, |took| took.bytes.clear())));
        let taken = together(|at| {
            asked += 1;
            if asked > 3 {
                return Err(String::from("asked again"));
            }
            emptied(at)
        });
        assert_eq!(
            taken,
            Err(String::from("the Room handed back no more of the file"))
        );
        assert_eq!(asked, 2);
        let taken = together(file(whole + 1, Some((whole, |took| took.bytes.push(0)))));
        assert_eq!(
            taken,
            Err(String::from(
                "the Room handed back more of the file than it holds"
            ))
        );
        let taken = together(file(3, Some((0, |took| took.bytes.push(0)))));
        assert_eq!(
            taken,
            Err(String::from(
                "the Room handed back more of the file than it holds"
            ))
        );
        // A piece that isn't handed back ends it, with why.
        let mut first = true;
        let taken = together(|at| {
            if std::mem::take(&mut first) {
                return file(2 * whole, None)(at);
            }
            Err(String::from("the Room session was idle"))
        });
        assert_eq!(taken, Err(String::from("the Room session was idle")));
        assert_eq!(
            together(|_| Err(String::from("no such file"))),
            Err(String::from("no such file"))
        );
    }

    /// A folder is listed whole through the session, page by page, in a
    /// session it starts; one asked for that may not be is refused before
    /// any session, and one that changes between pages is refused.
    #[test]
    fn a_folder_is_listed_whole_through_the_session() {
        use crate::room_job::tests::run;
        use crate::room_session::tests::{stand_ins, stood_in, stood_names};
        let (sessions, started, _ended) = stand_ins();
        let sessions = Arc::new(sessions);
        let (ours, theirs) = UnixStream::pair().unwrap();
        let held = Arc::new((PathBuf::from("/bin/sh"), policy()));
        let served = {
            let sessions = Arc::clone(&sessions);
            std::thread::spawn(move || serve_with(&theirs, &held, None, &sessions))
        };
        let spawner = Spawner::over(ours);
        let asked = spawner.connect().unwrap();
        let invalid = Request::RoomList {
            path: String::from("/etc"),
        };
        send(&asked, &invalid).unwrap();
        assert!(matches!(
            receive(&asked).unwrap(),
            Reply::Refused { reason } if reason.contains("from the workspace")
        ));
        assert_eq!(started.load(Ordering::SeqCst), 0, "started for nothing");
        // Three pages, the last short of a whole one.
        let listing = spawner.room_list("/workspace/site").unwrap();
        let names: Vec<Vec<u8>> = listing
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(names, stood_names("/workspace/site"));
        assert!(names.len() > 2 * LIST_PAGE && names.len() < 3 * LIST_PAGE);
        assert_eq!((listing.ino, listing.changed), (1, 0));
        assert!(listing.entries.iter().all(|entry| entry.ino == 1));
        assert_eq!(started.load(Ordering::SeqCst), 1);
        // A job is run in the session a listing started, and a folder
        // listed in it after.
        assert_eq!(spawner.room_run(&run("j", &["true"])), Ok(stood_in(1, "j")));
        let changed = spawner.room_list("/workspace/changing").unwrap_err();
        assert_eq!(changed, LIST_CHANGED);
        assert_eq!(started.load(Ordering::SeqCst), 1);
        drop((asked, spawner));
        served.join().unwrap();
    }

    /// A folder that may not be asked for is refused by whoever asks,
    /// before the spawner is asked anything.
    #[test]
    fn a_folder_that_may_not_be_listed_never_reaches_the_spawner() {
        let (alone, closed) = UnixStream::pair().unwrap();
        closed.shutdown(std::net::Shutdown::Both).unwrap();
        drop(closed);
        let nobody = Spawner::over(alone);
        for (path, why) in [
            ("/etc", "from the workspace"),
            ("workspace/a", "absolute"),
            ("/workspaces", "from the workspace"),
            ("/workspace/a/../b", "empty, . or .."),
        ] {
            let refused = nobody.room_list(path).unwrap_err();
            assert!(refused.contains(why), "{path}: {refused}");
        }
        let unasked = nobody.room_list("/workspace/a").unwrap_err();
        assert!(unasked.contains("cannot be reached"), "{unasked}");
    }

    /// A file entry of a listing, named `name`.
    fn listed_file(name: &[u8]) -> Entry {
        Entry {
            name: name.to_vec(),
            kind: hatchling_core::room::Kind::File,
            ino: 3,
            size: 4,
        }
    }

    /// A spawner that answers the one listing it is asked for with
    /// `reply`, then `frames`: the broker's end of it, and the path it was
    /// asked for once it has answered.
    fn answering(reply: Reply, frames: Vec<Vec<u8>>) -> (Spawner, std::thread::JoinHandle<String>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let answered = std::thread::spawn(move || {
            let stream = UnixStream::from(hatchling_sys::net::recv_fd(theirs.as_fd()).unwrap());
            let request: Request = serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
            let Request::RoomList { path } = request else {
                unreachable!("asked {request:?}");
            };
            send(&stream, &reply).unwrap();
            for frame in frames {
                write_frame(&stream, &frame).unwrap();
            }
            path
        });
        (Spawner::over(ours), answered)
    }

    /// What the spawner says of a folder is held by the broker to what it
    /// asked: the listing of the length it was told, never past the bound,
    /// a listing that reads, of names in order, and nothing that answers
    /// something else.
    #[test]
    fn a_folder_listed_is_read_as_the_spawner_says_it_within_the_bound() {
        let told = |listing: &Listing| {
            let bytes = serde_json::to_vec(listing).unwrap();
            let (first, rest) = bytes.split_at(bytes.len() / 2);
            (
                Reply::RoomListed { size: bytes.len() },
                vec![first.to_vec(), rest.to_vec()],
            )
        };
        let good = Listing {
            ino: 1,
            changed: 2,
            entries: vec![listed_file(b"a"), listed_file(b"b")],
        };
        let (reply, frames) = told(&good);
        let (spawner, answered) = answering(reply, frames);
        assert_eq!(spawner.room_list("/workspace/site"), Ok(good));
        assert_eq!(answered.join().unwrap(), "/workspace/site");
        // Names out of order, or that can't be names, aren't a listing.
        for entries in [
            vec![listed_file(b"b"), listed_file(b"a")],
            vec![listed_file(b"a"), listed_file(b"a")],
            vec![listed_file(b"..")],
        ] {
            let bad = Listing {
                ino: 1,
                changed: 2,
                entries,
            };
            let (reply, frames) = told(&bad);
            let (spawner, answered) = answering(reply, frames);
            let refused = spawner.room_list("/workspace/site").unwrap_err();
            assert!(refused.contains("a page of a folder"), "{refused}");
            answered.join().unwrap();
        }
        let most = usize::try_from(LIST_FOLDER_NAMES).unwrap();
        let over = Listing {
            ino: 1,
            changed: 2,
            entries: (0..=most)
                .map(|at| listed_file(format!("{at:05}").as_bytes()))
                .collect(),
        };
        let (reply, frames) = told(&over);
        let (spawner, answered) = answering(reply, frames);
        let refused = spawner.room_list("/workspace/site").unwrap_err();
        assert!(refused.contains("more names"), "{refused}");
        answered.join().unwrap();
        let (spawner, answered) = answering(Reply::RoomListed { size: 3 }, vec![b"{]}".to_vec()]);
        assert_eq!(
            spawner.room_list("/workspace/site"),
            Err(String::from(LIST_UNREAD))
        );
        answered.join().unwrap();
        let (spawner, answered) = answering(
            Reply::RoomListed {
                size: LIST_MOST + 1,
            },
            Vec::new(),
        );
        let too_large = spawner.room_list("/workspace/site").unwrap_err();
        assert!(
            too_large.contains("longer than any folder handed over may have"),
            "{too_large}"
        );
        answered.join().unwrap();
        let (spawner, answered) = answering(Reply::RoomListed { size: 5 }, vec![b"ab".to_vec()]);
        assert!(
            spawner.room_list("/workspace/site").is_err(),
            "a stream short of its size"
        );
        answered.join().unwrap();
        let refused = Reply::Refused {
            reason: String::from("the Room has no such folder"),
        };
        let (spawner, answered) = answering(refused, Vec::new());
        assert_eq!(
            spawner.room_list("/workspace/site"),
            Err(String::from("the Room has no such folder"))
        );
        answered.join().unwrap();
        for other in [Reply::Done, Reply::RoomTook { size: 0 }] {
            let (spawner, answered) = answering(other, Vec::new());
            assert_eq!(
                spawner.room_list("/workspace/site"),
                Err(String::from("the spawner answered out of step"))
            );
            answered.join().unwrap();
        }
    }

    /// The longest listing a folder can have, the longest names each with
    /// the most said of it, is within the bound on one.
    #[test]
    fn the_longest_listing_is_within_its_bound() {
        let most = usize::try_from(LIST_FOLDER_NAMES).unwrap();
        let longest = Listing {
            ino: u64::MAX,
            changed: u64::MAX,
            entries: (0..most)
                .map(|_| Entry {
                    name: vec![0xff; hatchling_core::room::NAME_BYTES],
                    kind: hatchling_core::room::Kind::Folder,
                    ino: u64::MAX,
                    size: u64::MAX,
                })
                .collect(),
        };
        let bytes = serde_json::to_vec(&longest).unwrap();
        assert!(bytes.len() <= LIST_MOST, "{}", bytes.len());
        assert!(bytes.len() > LIST_MOST / 2, "the bound is far past it");
    }

    /// A folder of `total` names numbered from 00000, its pages as a
    /// supervisor would read them, after the name each is asked after;
    /// `change` says what is said of it from the second page on.
    fn folder(
        total: u32,
        change: Option<(u64, u64, u32)>,
    ) -> impl Fn(&[u8]) -> Result<Listed, String> {
        // No folder has more pages than the most names over a whole page,
        // and one: a listing that asks for more never ends.
        let asked = Cell::new(0_u32);
        move |after: &[u8]| -> Result<Listed, String> {
            asked.set(asked.get() + 1);
            assert!(asked.get() <= 17, "asked for more pages than a folder has");
            let entries: Vec<Entry> = (0..total)
                .map(|at| listed_file(format!("{at:05}").as_bytes()))
                .filter(|entry| entry.name.as_slice() > after)
                .take(LIST_PAGE)
                .collect();
            let (ino, changed, total) = match change {
                Some(changed) if !after.is_empty() => changed,
                _ => (9, 7, total),
            };
            Ok(Listed {
                ino,
                changed,
                total,
                entries,
            })
        }
    }

    /// A folder is put together from whole pages, each asked after the
    /// last name of the one before, no more asked than it has pages, and
    /// it is what the pages held.
    #[test]
    fn a_folder_is_put_together_from_whole_pages() {
        let page = u32::try_from(LIST_PAGE).unwrap();
        for (total, pages) in [
            (0, 1),
            (1, 1),
            (page, 1),
            (page + 1, 2),
            (2 * page, 2),
            (2 * page + 2, 3),
            (LIST_FOLDER_NAMES, 16),
        ] {
            let pages_of = folder(total, None);
            let mut asked: Vec<Vec<u8>> = Vec::new();
            let listing = listing(
                |after| {
                    asked.push(after.to_vec());
                    pages_of(after)
                },
                || false,
            )
            .unwrap();
            assert_eq!(asked.len(), pages, "{total}");
            assert_eq!(asked.first(), Some(&Vec::new()));
            assert_eq!(listing.entries.len(), usize::try_from(total).unwrap());
            assert_eq!((listing.ino, listing.changed), (9, 7));
            assert!(listing.check().is_ok());
            for (at, after) in asked.iter().enumerate().skip(1) {
                let last = listing.entries.get(at * LIST_PAGE - 1).unwrap();
                assert_eq!(after, &last.name, "{total}: page {at}");
            }
        }
    }

    /// A folder whose inode, change time or count of names differs from
    /// one page to the next has changed, and a page short of a whole one
    /// where the folder goes on, or longer than what is left, isn't one.
    #[test]
    fn a_folder_that_changed_or_came_back_short_is_refused() {
        let page = u32::try_from(LIST_PAGE).unwrap();
        for change in [(10, 7, 2 * page), (9, 8, 2 * page), (9, 7, 2 * page + 1)] {
            let listed = listing(folder(2 * page, Some(change)), || false);
            assert_eq!(listed, Err(String::from(LIST_CHANGED)), "{change:?}");
        }
        // A first page short of a whole one, and one of a folder said to
        // hold more than it hands back.
        let first_short = folder(2 * page, None);
        let short_first = |after: &[u8]| {
            let mut listed = first_short(after)?;
            // Only the first: every page after it is whole.
            if after.is_empty() {
                listed.entries.pop();
            }
            Ok(listed)
        };
        assert_eq!(
            listing(short_first, || false),
            Err(String::from(LIST_SHORT))
        );
        let three = folder(3, None);
        let more_said = |after: &[u8]| {
            let mut listed = three(after)?;
            listed.total = 4;
            Ok(listed)
        };
        assert_eq!(listing(more_said, || false), Err(String::from(LIST_SHORT)));
        // A later page short of a whole one, an empty one, and one longer
        // than what is left: the folder changed between pages.
        for cut in [1, LIST_PAGE] {
            let later_short = folder(3 * page, None);
            let short_later = move |after: &[u8]| {
                let mut listed = later_short(after)?;
                if !after.is_empty() {
                    listed.entries.truncate(LIST_PAGE - cut);
                }
                Ok(listed)
            };
            assert_eq!(
                listing(short_later, || false),
                Err(String::from(LIST_CHANGED)),
                "cut {cut}"
            );
        }
        let last_long = folder(page + 1, None);
        let long_last = |after: &[u8]| {
            let mut listed = last_long(after)?;
            if !after.is_empty() {
                listed.entries.push(listed_file(b"99999"));
            }
            Ok(listed)
        };
        assert_eq!(
            listing(long_last, || false),
            Err(String::from(LIST_CHANGED))
        );
        // Why a page wasn't handed back is why the folder isn't.
        let mut asked = 0;
        let then_none = folder(2 * page, None);
        let failing = |after: &[u8]| {
            asked += 1;
            if after.is_empty() {
                then_none(after)
            } else {
                Err(String::from("the Room has no such folder"))
            }
        };
        assert_eq!(
            listing(failing, || false),
            Err(String::from("the Room has no such folder"))
        );
        assert_eq!(asked, 2);
    }

    /// A folder that takes too long to list is let go before its next
    /// page: the deadline is looked at before each page after the first.
    /// The broker waits past it.
    #[test]
    fn a_folder_that_takes_too_long_is_let_go() {
        assert!(LIST_TIMEOUT > LIST_TIME + Duration::from_secs(10));
        assert_eq!(LIST_TIME, Duration::from_secs(120));
        let page = u32::try_from(LIST_PAGE).unwrap();
        for (looks, pages) in [(0, 1), (1, 2), (2, 3)] {
            let pages_of = folder(5 * page, None);
            let mut asked = 0;
            let mut looked = 0;
            let listed = listing(
                |after| {
                    asked += 1;
                    pages_of(after)
                },
                || {
                    looked += 1;
                    looked > looks
                },
            );
            assert_eq!(listed, Err(String::from(LIST_LATE)), "late after {looks}");
            assert_eq!(asked, pages, "late after {looks}");
        }
        let mut looked = 0;
        let listed = listing(folder(3 * page, None), || {
            looked += 1;
            false
        });
        assert_eq!(
            listed.map(|listing| listing.entries.len()),
            Ok(3 * LIST_PAGE)
        );
        assert_eq!(looked, 2, "the first page needs no look, each after does");
        assert_eq!(
            listing(folder(9, None), || true).map(|listing| listing.entries.len()),
            Ok(9)
        );
    }

    /// The spawner lets go of a folder that takes longer than its time,
    /// before its next page, and lists one within it whole.
    #[test]
    fn a_folder_the_spawner_lists_is_held_to_its_time() {
        use crate::room_session::tests::stand_ins;
        let (sessions, _started, _ended) = stand_ins();
        let told = |time: Duration| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            listed_told(&theirs, "/workspace/site", &sessions, time).unwrap();
            // What was said is there to read; nothing more is coming.
            drop(theirs);
            receive(&ours).unwrap()
        };
        assert!(matches!(
            told(Duration::ZERO),
            Reply::Refused { reason } if reason == LIST_LATE
        ));
        assert!(matches!(told(LIST_TIME), Reply::RoomListed { .. }));
    }
}
