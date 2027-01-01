//! The broker's leftovers, and their safe removal (WO-012).
//!
//! Three kinds of directories are disposable:
//!
//! - a cell's staging directory, `$TMPDIR/hatchling-staging-<pid>-<random>/`,
//!   named for the broker process that made it;
//! - a scheduled run's directory, `<scheduler dir>.runs/run-<token>/`;
//! - a coding harness's run directory, `$TMPDIR/hatchling-harness-<token>/`.
//!
//! The broker removes them when a cell or run ends; one killed mid-run
//! leaves them behind. So before it serves, a broker sweeps its own
//! leftovers: staging directories whose broker is gone, and every scheduled
//! run's directory no live run holds. Once it serves it sweeps harnesses'
//! too, whose cells choose how much they hold: the start never waits on
//! that. It sweeps again every [`SWEEP_EVERY`] while it serves, since an
//! always-on broker may not start again for months (#1213). `hatchling-broker clean` does the same on demand, and refuses
//! while a broker serves. What only a cell's user can remove, it may have to
//! leave, and says so: the serving broker's sweep takes that.
//!
//! Never your data. Only entries named as above, owned by this user, are
//! swept, each through `hatchling_sys::remove_tree`: no symlink is
//! followed, no mount is entered, and every configured state directory
//! is kept whole, wherever it is. A harness's run directory goes through
//! [`crate::harness_dirs::remove`], which holds to the same, and is left
//! alone if a state directory is in it.
//!
//! A serving broker holds a lock beside its socket (`<socket>.lock`) for
//! its life; the kernel lets it go however the broker ends.

use std::ffi::OsString;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use hatchling_sys::{DirId, HeldLock, Removed};

use crate::cell::CellConfig;
use crate::environment as env;
use crate::harness_dirs::CellUser;
use crate::output_gate::RedactionConfig;
use crate::{Config, Error};

/// What a staging directory's name starts with.
const STAGING_PREFIX: &str = "hatchling-staging-";

/// The random part of a staging directory's name: 16 bytes, as hex.
const STAGING_RANDOM_LEN: usize = 32;

/// What a run directory's name starts with.
const RUN_PREFIX: &str = "run-";

/// The random part of a run directory's name.
const RUN_RANDOM_LEN: usize = 24;

/// The random part of a harness's run directory's name.
const HARNESS_RANDOM_LEN: usize = 64;

/// How often a serving broker sweeps. What a run leaves is removed as it
/// ends, so this is for what that missed.
pub const SWEEP_EVERY: Duration = Duration::from_secs(3600);

/// Held while a run's directory is made and held, and while the sweep
/// looks for a holder: between the two, a new run's isn't held yet, and
/// looking takes the hold for a moment. It covers this process: a second
/// broker sharing this one's temp directory could still claim a new run's in
/// that moment, and that run is then refused.
static MAKING: Mutex<()> = Mutex::new(());

/// Whether `text` is `len` lower-case hex digits.
fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The broker pid a staging directory's name carries, if it is one.
fn staging_pid(name: &str) -> Option<i32> {
    let (pid, random) = name.strip_prefix(STAGING_PREFIX)?.split_once('-')?;
    if !lower_hex(random, STAGING_RANDOM_LEN) || !pid.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    pid.parse().ok().filter(|pid| *pid > 0)
}

/// Whether `name` is a run directory's.
fn is_run(name: &str) -> bool {
    name.strip_prefix(RUN_PREFIX)
        .is_some_and(|random| lower_hex(random, RUN_RANDOM_LEN))
}

/// Whether `name` is a harness's run directory's.
fn is_harness(name: &str) -> bool {
    name.strip_prefix(crate::harness_dirs::PREFIX)
        .is_some_and(|random| lower_hex(random, HARNESS_RANDOM_LEN))
}

/// Makes a run's directory at `path` with `make`, held for as long as the
/// result is: no sweep takes it for a leftover, even before it's held.
///
/// # Errors
///
/// `make`'s error, or why it can't be held.
pub(crate) fn made_and_held<E: std::fmt::Display>(
    path: &Path,
    make: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<HeldLock, String> {
    let _making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    make(path).map_err(|err| format!("cannot make the run directory: {err}"))?;
    hatchling_sys::hold_dir(path).map_err(|err| {
        let _ = std::fs::remove_dir(path);
        format!("cannot hold the run directory: {err}")
    })
}

/// The directory at `path`, claimed for its removal, unless a process
/// holds it.
fn claimed(path: &Path) -> Option<HeldLock> {
    let _making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    hatchling_sys::claim_dir(path)
}

/// The lock a serving broker holds, beside its socket.
#[must_use]
pub fn lock_path(socket: &Path) -> PathBuf {
    let mut name = socket.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// Takes the serving lock for `config`'s socket, held for as long as the
/// result is.
///
/// # Errors
///
/// Returns [`Error::BrokerBusy`] while another process holds it, and
/// [`Error::Sweep`] if it can't be taken.
pub fn take_lock(config: &Config) -> Result<HeldLock, Error> {
    let path = lock_path(config.socket.as_path());
    match hatchling_sys::try_lock(&path) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(Error::BrokerBusy { lock: path }),
        Err(source) => Err(Error::Sweep {
            reason: format!("{}: {source}", path.display()),
        }),
    }
}

/// A leftover: its root and its name there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leftover {
    /// The directory it is in: the staging root or the run root.
    pub root: PathBuf,
    /// Its name there.
    pub name: OsString,
}

impl Leftover {
    /// Its path.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.name)
    }

    /// Whether it's a harness's run directory.
    fn is_harness(&self) -> bool {
        self.name.to_str().is_some_and(is_harness)
    }
}

/// What to log when `root` couldn't be listed: nothing when it isn't there,
/// which leaves nothing to sweep.
fn unread(root: &Path, error: &std::io::Error) -> Option<String> {
    (error.kind() != std::io::ErrorKind::NotFound)
        .then(|| format!("can't look for leftovers in {}: {error}", root.display()))
}

/// Every entry of `root` that `disposable` names, a directory itself
/// owned by this user. No root has none, nor one that can't be read, which
/// is logged.
fn entries(root: &Path, disposable: impl Fn(&str) -> bool) -> Vec<Leftover> {
    let read = match std::fs::read_dir(root) {
        Ok(read) => read,
        Err(error) => {
            if let Some(why) = unread(root, &error) {
                tracing::warn!("{why}");
            }
            return Vec::new();
        }
    };
    let euid = hatchling_sys::euid();
    let mut found: Vec<Leftover> = read
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(&disposable))
        .filter(|entry| {
            std::fs::symlink_metadata(entry.path())
                .is_ok_and(|meta| meta.file_type().is_dir() && meta.uid() == euid)
        })
        .map(|entry| Leftover {
            root: root.to_path_buf(),
            name: entry.file_name(),
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Whether the directory at `path` holds only cells' staging, as a
/// staging root does: `cell-*` directories, or nothing.
fn only_cells(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|entries| {
        entries.into_iter().all(|entry| {
            entry.is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("cell-"))
                    && std::fs::symlink_metadata(entry.path()).is_ok_and(|meta| meta.is_dir())
            })
        })
    })
}

/// The leftovers in `staging_root` (staging directories whose broker is
/// gone, never this process's own, then harnesses' run directories) and in
/// `run_root` (every run directory), in that order.
///
/// A staging directory is one by its name, its broker's pid gone, its
/// contents (cells' staging only), and no process holding it: each of
/// these alone keeps whatever else is in a shared temp dir from the
/// sweep.
#[must_use]
pub fn leftovers(staging_root: &Path, run_root: Option<&Path>) -> Vec<Leftover> {
    let own = i32::try_from(std::process::id()).unwrap_or(0);
    let mut found = entries(staging_root, |name| {
        staging_pid(name).is_some_and(|pid| pid != own && !hatchling_sys::pid_alive(pid))
    });
    found.retain(|leftover| {
        let path = leftover.path();
        only_cells(&path) && !hatchling_sys::in_use(&path)
    });
    let mut runs = entries(staging_root, is_harness);
    runs.extend(run_root.map_or_else(Vec::new, |root| entries(root, is_run)));
    runs.retain(|leftover| claimed(&leftover.path()).is_some());
    found.extend(runs);
    found
}

/// Every state directory `config` (and `redaction`, when the output gate
/// is configured) names: the sweep keeps each whole.
#[must_use]
pub fn state_dirs(config: &Config, redaction: Option<&RedactionConfig>) -> Vec<PathBuf> {
    let mut dirs = vec![
        config.vault.root.clone(),
        config.skills.skills_dir.clone(),
        config.memory.root.clone(),
        config.goals.root.clone(),
        config.scheduler.root.clone(),
        config.artifacts.root.clone(),
        config.spaces.root.clone(),
        config.scheduler.conversation.clone(),
        config.scheduler.library.clone(),
        config.scheduler.usage.clone(),
        config.scheduler.owner_dir(),
        config.web.grants.clone(),
        config.web.profiles.clone(),
        config.web.credentials.clone(),
    ];
    dirs.extend(config.artifacts.workspace.clone());
    dirs.extend(config.vault.key_file.parent().map(Path::to_path_buf));
    // The approved-tools list's, beside the vault's (WO-019).
    if !config.vault.root.as_os_str().is_empty() {
        dirs.push(crate::approved_tools::dir(config));
    }
    dirs.extend(redaction.map(|redaction| redaction.dir.clone()));
    dirs.retain(|dir| !dir.as_os_str().is_empty());
    dirs
}

/// The project roots `raw`, the operator's `HATCHLING_HARNESS_ROOTS`,
/// names: every absolute path after a `=`. Read loosely, unchecked, since
/// keeping more is safe and the sweep never fails: a setting the harness
/// would refuse still keeps what it names.
fn harness_roots(raw: Option<&str>) -> Vec<PathBuf> {
    raw.unwrap_or_default()
        .split(',')
        .filter_map(|entry| entry.split_once('='))
        .map(|(_, dir)| PathBuf::from(dir.trim()))
        .filter(|dir| dir.is_absolute())
        .collect()
}

/// What the sweep keeps whole: every state directory, and the project
/// roots `harness` (`HATCHLING_HARNESS_ROOTS`) names.
fn kept_dirs(
    config: &Config,
    redaction: Option<&RedactionConfig>,
    harness: Option<&str>,
) -> Vec<PathBuf> {
    let mut dirs = state_dirs(config, redaction);
    dirs.extend(harness_roots(harness));
    dirs
}

/// [`kept_dirs`], with the project roots this process was given.
fn kept(config: &Config, redaction: Option<&RedactionConfig>) -> Vec<PathBuf> {
    let harness = std::env::var(env::HATCHLING_HARNESS_ROOTS.name).ok();
    kept_dirs(config, redaction, harness.as_deref())
}

/// `config`'s run root, when scheduling is on.
fn run_root(config: &Config) -> Option<PathBuf> {
    config
        .scheduler
        .enabled()
        .then(|| config.scheduler.run_root())
}

/// The user a harness's cell writes as, on this install's configuration,
/// for what one left that the broker can't remove itself. `None` if cells
/// can't run here.
fn harness_user() -> Option<CellUser> {
    let cell = CellConfig::skill("harness").ok()?;
    Some(CellUser {
        identity: cell.identity(),
        program: std::env::current_exe().ok()?,
    })
}

/// Whether one of `kept` is the directory at `path`, or in it, each as it
/// resolves now.
///
/// # Errors
///
/// When `path` doesn't resolve.
fn holds(path: &Path, kept: &[PathBuf]) -> std::io::Result<bool> {
    let real = std::fs::canonicalize(path)?;
    Ok(kept.iter().any(|dir| {
        std::fs::canonicalize(dir)
            .map_or_else(|_| dir.starts_with(path), |dir| dir.starts_with(&real))
    }))
}

/// Whether the directory at `path` holds a state directory or a store of
/// `config`'s, or a project a harness works in.
///
/// # Errors
///
/// When `path` doesn't resolve.
pub(crate) fn holds_state(path: &Path, config: &Config) -> std::io::Result<bool> {
    let mut dirs = kept(config, None);
    dirs.extend(
        crate::sealed_stores(config, None)
            .into_iter()
            .map(|it| it.1),
    );
    holds(path, &dirs)
}

/// Removes the harness's run directory at `path`, claimed by the caller,
/// unless one of `kept` is in it.
///
/// # Errors
///
/// Why it, or some of it, stays.
fn remove_harness(path: &Path, kept: &[PathBuf]) -> Result<(), String> {
    if holds(path, kept).map_err(|error| error.to_string())? {
        return Err(String::from("a state directory is in it"));
    }
    crate::harness_dirs::remove(path, harness_user)
}

/// Removes `found`, keeping every directory in `kept`; what became of
/// each, as lines, with a count last. Each is logged.
fn remove(found: &[Leftover], kept: &[PathBuf]) -> Vec<String> {
    let keep: Vec<DirId> = kept.iter().filter_map(|dir| DirId::of(dir)).collect();
    let mut lines = Vec::with_capacity(found.len() + 1);
    let mut removed = 0;
    for leftover in found {
        let path = leftover.path();
        let shown = path.display();
        // Claimed for the whole removal: no process takes it meanwhile.
        let Some(_claim) = claimed(&path) else {
            tracing::warn!(path = %shown, "left a leftover: it is in use");
            lines.push(format!("left {shown}: in use"));
            continue;
        };
        let went = if leftover.is_harness() {
            remove_harness(&path, kept).map(|()| Removed::Whole)
        } else {
            hatchling_sys::remove_tree(&leftover.root, &leftover.name, &keep)
                .map_err(|error| error.to_string())
        };
        match went {
            Ok(Removed::Whole) => {
                removed += 1;
                tracing::info!(path = %shown, "removed a leftover");
                lines.push(format!("removed {shown}"));
            }
            Ok(Removed::Partly) => {
                removed += 1;
                tracing::warn!(
                    path = %shown,
                    "removed a leftover in part: kept a state directory, a mount, or what couldn't go"
                );
                lines.push(format!(
                    "removed {shown} in part (kept a state directory, a mount, or what couldn't go)"
                ));
            }
            Err(error) => {
                tracing::warn!(path = %shown, %error, "left a leftover");
                lines.push(format!("left {shown}: {error}"));
            }
        }
    }
    tracing::info!(
        removed,
        found = found.len(),
        "swept the leftovers of earlier runs"
    );
    lines.push(format!("{removed} of {} leftover(s) removed", found.len()));
    lines
}

/// The startup sweep: a serving broker, holding its lock, removes the
/// leftovers of earlier brokers; what became of each, as it logged them.
///
/// A failure is logged, never fatal. Harnesses' wait for
/// [`sweep_forever`]: a cell chose how much is in them, and the broker
/// doesn't serve until this is done.
#[must_use]
pub fn sweep_at_start(config: &Config, redaction: Option<&RedactionConfig>) -> Vec<String> {
    start_in(config, redaction, &std::env::temp_dir())
}

/// What to log of `count` harness directories of root's, from a broker that
/// stayed root: as `root`, this one is about to become a user that can't
/// remove them.
fn left_to_root(count: usize, root: bool) -> Option<String> {
    (root && count > 0).then(|| {
        format!(
            "left {count} of root's harness directories: stop the broker and run \
             `hatchling-broker clean` as root"
        )
    })
}

/// [`sweep_at_start`], with staging directories in `staging_root`.
fn start_in(
    config: &Config,
    redaction: Option<&RedactionConfig>,
    staging_root: &Path,
) -> Vec<String> {
    let (harnesses, found): (Vec<_>, Vec<_>) = leftovers(staging_root, run_root(config).as_deref())
        .into_iter()
        .partition(Leftover::is_harness);
    let root = matches!(crate::broker_user::broker_user(), Ok(Some(_)));
    if let Some(why) = left_to_root(harnesses.len(), root) {
        tracing::warn!("{why}");
    }
    remove(&found, &kept(config, redaction))
}

/// Sweeps everything left behind, at once and then every [`SWEEP_EVERY`],
/// for as long as the broker serves. On a thread of its own, so a long
/// removal never holds up the owner's schedules.
///
/// In between it looks each minute whether a sweep of the files that wait for
/// the owner's yes is due, in the store `keys` open ([`crate::waiting_ops`]);
/// what goes is told on `bus`. With each sweep go the notes of where
/// schedules' runs got to that are past their time ([`crate::run_note`]).
pub fn sweep_forever(
    config: &Config,
    redaction: Option<&RedactionConfig>,
    keys: &dyn hatchling_vault::OpensStores,
    bus: Option<&crate::api_stream::Bus>,
) -> ! {
    use crate::waiting_ops::{LOOK_EVERY, Rounds, unix_now};
    let mut waiting = Rounds::after_start(Instant::now(), unix_now());
    loop {
        let _swept = round_in(config, redaction, keys, &std::env::temp_dir());
        let swept = Instant::now();
        while is_recent(swept.elapsed()) {
            std::thread::sleep(LOOK_EVERY);
            waiting.look((config, keys), bus, Instant::now(), unix_now());
        }
    }
}

/// Whether the last sweep, `ran` ago, is recent enough that only what waits
/// is looked at.
fn is_recent(ran: Duration) -> bool {
    ran < SWEEP_EVERY
}

/// What [`sweep_forever`] does at once and then each [`SWEEP_EVERY`], with
/// staging directories in `staging_root`.
pub(crate) fn round_in(
    config: &Config,
    redaction: Option<&RedactionConfig>,
    keys: &dyn hatchling_vault::OpensStores,
    staging_root: &Path,
) -> Vec<String> {
    crate::run_note::tidy(config, keys);
    sweep_in(config, redaction, staging_root)
}

/// One of [`sweep_forever`]'s sweeps, with staging directories in
/// `staging_root`.
fn sweep_in(
    config: &Config,
    redaction: Option<&RedactionConfig>,
    staging_root: &Path,
) -> Vec<String> {
    let found = leftovers(staging_root, run_root(config).as_deref());
    remove(&found, &kept(config, redaction))
}

/// `hatchling-broker clean [--dry-run]`: the startup sweep on demand,
/// refused while a broker serves; with `dry_run`, what it would remove,
/// removing nothing.
///
/// # Errors
///
/// Returns [`Error::BrokerBusy`] while a broker serves `config`'s
/// socket, and the lock's or the redaction settings' errors.
pub fn clean(config: &Config, dry_run: bool) -> Result<String, Error> {
    clean_in(config, &std::env::temp_dir(), dry_run)
}

/// [`clean`], with staging directories in `staging_root`.
fn clean_in(config: &Config, staging_root: &Path, dry_run: bool) -> Result<String, Error> {
    let _lock = take_lock(config)?;
    clean_locked(config, staging_root, dry_run)
}

/// [`clean_in`], with the serving lock already held.
fn clean_locked(config: &Config, staging_root: &Path, dry_run: bool) -> Result<String, Error> {
    let found = leftovers(staging_root, run_root(config).as_deref());
    if dry_run {
        let mut lines: Vec<String> = found
            .iter()
            .map(|leftover| format!("would remove {}", leftover.path().display()))
            .collect();
        lines.push(format!("{} leftover(s); nothing removed", found.len()));
        return Ok(lines.join("\n"));
    }
    let redaction = config
        .channel_ingress
        .as_ref()
        .map(|_| RedactionConfig::from_env(config))
        .transpose()?;
    Ok(remove(&found, &kept(config, redaction.as_ref())).join("\n"))
}

/// Runs `hatchling-broker clean`, printing what it did.
///
/// # Errors
///
/// As [`clean`], and [`Error::Usage`] for another argument.
pub fn run_clean(config: &Config, args: &[String]) -> Result<(), Error> {
    use std::io::Write as _;
    let dry_run = match args {
        [] => false,
        [flag] if flag == "--dry-run" => true,
        _ => {
            return Err(Error::Usage {
                reason: String::from("usage: hatchling-broker clean [--dry-run]"),
            });
        }
    };
    let _lock = take_lock(config)?;
    let mut report = clean_locked(config, &std::env::temp_dir(), dry_run)?;
    // Run as root, the command then becomes the broker's own user, and
    // cleans what that user left, which root may not remove (WO-017).
    if crate::broker_user::drop_to_broker()? {
        let theirs = clean_locked(config, &std::env::temp_dir(), dry_run)?;
        report = format!("{report}\n{theirs}");
    }
    writeln!(std::io::stdout().lock(), "{report}").map_err(|e| Error::Sweep {
        reason: format!("cannot write the report: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    use super::*;
    use crate::api_auth::tests::{owner_config, scratch};

    /// What waits for the owner's yes is looked at only between two sweeps:
    /// with none between, no file that waits would ever go by itself.
    #[test]
    fn what_waits_is_looked_at_till_an_hour_after_the_last_sweep() {
        let moment = Duration::from_nanos(1);
        for ran in [Duration::ZERO, SWEEP_EVERY.checked_sub(moment).unwrap()] {
            assert!(is_recent(ran), "{ran:?}");
        }
        for ran in [SWEEP_EVERY, SWEEP_EVERY + moment] {
            assert!(!is_recent(ran), "{ran:?}");
        }
    }

    /// `len` lower-case hex digits, from the two given.
    fn hex(pair: &str, len: usize) -> String {
        pair.repeat(len / 2)
    }

    /// A staging directory's name for `pid`.
    fn staging(pid: i32, pair: &str) -> String {
        format!("hatchling-staging-{pid}-{}", hex(pair, STAGING_RANDOM_LEN))
    }

    /// A run directory's name.
    fn run(pair: &str) -> String {
        format!("run-{}", hex(pair, RUN_RANDOM_LEN))
    }

    /// A config whose socket, vault and scheduler are all in `dir`, with
    /// the staging root `dir/tmp` made.
    fn config_in(dir: &Path) -> Config {
        let mut config = owner_config(Some(&dir.join("schedules").to_string_lossy()));
        config.socket = dir.join("broker.sock").to_str().unwrap().parse().unwrap();
        config.vault.root = dir.join("vault");
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        std::fs::create_dir_all(config.scheduler.run_root()).unwrap();
        config
    }

    /// A pid no process has: a child's, once it is reaped.
    fn dead_pid() -> i32 {
        let mut child = Command::new("true").spawn().unwrap();
        child.wait().unwrap();
        i32::try_from(child.id()).unwrap()
    }

    /// Every path under `dir`, symlinks not followed, sorted.
    fn snapshot(dir: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(next) = pending.pop() {
            for entry in std::fs::read_dir(&next).unwrap() {
                let path = entry.unwrap().path();
                if std::fs::symlink_metadata(&path).unwrap().is_dir() {
                    pending.push(path.clone());
                }
                paths.push(path);
            }
        }
        paths.sort();
        paths
    }

    #[test]
    fn the_storage_guide_lists_every_path_the_broker_is_told() {
        let guide = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/storage.md"),
        )
        .unwrap();
        let paths = crate::environment::ENVIRONMENT.iter().filter(|variable| {
            [
                "_DIR",
                "_FILE",
                "_KEYRING",
                "_SOCKET",
                "_WORKSPACE",
                "_ROOTS",
            ]
            .iter()
            .any(|suffix| variable.name.ends_with(suffix))
                || variable.name == "HATCHLING_CHANNEL_INGRESS"
        });
        let mut listed = 0;
        for variable in paths {
            listed += 1;
            assert!(
                guide.contains(&format!("`{}`", variable.name)),
                "docs/storage.md must say whether {} is your data or disposable",
                variable.name
            );
        }
        assert!(listed >= 19, "{listed}");
        for disposable in [STAGING_PREFIX, RUN_PREFIX, ".lock`", "clean --dry-run"] {
            assert!(guide.contains(disposable), "{disposable}");
        }
    }

    #[test]
    fn only_a_real_directory_is_listed_before_any_other_check() {
        // The listing's own guard, without `in_use` behind it (which
        // also refuses anything that won't open as a directory): a file
        // or a symlink to a directory, under any name, is never listed.
        let dir = scratch("sweep-entries");
        let outside = dir.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let root = dir.0.join("root");
        std::fs::create_dir_all(root.join("b-dir")).unwrap();
        std::fs::write(root.join("a-file"), b"file").unwrap();
        symlink(&outside, root.join("c-link")).unwrap();
        let names: Vec<OsString> = entries(&root, |_| true)
            .into_iter()
            .map(|leftover| leftover.name)
            .collect();
        assert_eq!(names, [OsString::from("b-dir")]);
    }

    #[test]
    fn the_log_says_what_a_sweep_could_not_reach() {
        let root = Path::new("/somewhere");
        let absent = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(unread(root, &absent), None);
        let shut = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let why = unread(root, &shut).unwrap();
        assert!(why.contains("leftovers in /somewhere: "), "{why}");
        // Root's harness directories: named only where there are some, and
        // only by a broker that is about to stop being root.
        assert_eq!(left_to_root(0, true), None);
        assert_eq!(left_to_root(2, false), None);
        let left = left_to_root(2, true).unwrap();
        assert!(left.contains("left 2 of root's"), "{left}");
        assert!(left.contains("`hatchling-broker clean` as root"), "{left}");
    }

    #[test]
    fn runs_are_swept_only_where_scheduling_is_on() {
        let dir = scratch("sweep-root");
        let config = config_in(&dir.0);
        assert_eq!(run_root(&config), Some(dir.0.join("schedules.runs")));
        assert_eq!(run_root(&owner_config(None)), None);
    }

    #[test]
    fn only_a_disposable_name_is_one() {
        assert_eq!(staging_pid(&staging(123, "a1")), Some(123));
        let random = hex("a1", STAGING_RANDOM_LEN);
        for name in [
            format!("hatchling-staging-123-{}", random.get(1..).unwrap()),
            format!("hatchling-staging-123-{random}0"),
            format!("hatchling-staging-123-{}", random.to_ascii_uppercase()),
            format!("hatchling-staging-0-{random}"),
            format!("hatchling-staging-+5-{random}"),
            format!("hatchling-staging-12a-{random}"),
            format!("hatchling-staging--{random}"),
            format!("hatchling-staging-99999999999-{random}"),
            String::from("hatchling-staging-123"),
            format!("hatchling-stage-123-{random}"),
        ] {
            assert_eq!(staging_pid(&name), None, "{name}");
        }
        assert!(is_run(&run("b2")));
        let token = hex("b2", HARNESS_RANDOM_LEN);
        let named = format!("hatchling-harness-{token}");
        assert!(is_harness(&named));
        for name in [
            format!("hatchling-harness-{token}0"),
            format!("hatchling-harness-{}", token.to_ascii_uppercase()),
            format!("hatchling-harnes-{token}"),
        ] {
            assert!(!is_harness(&name), "{name}");
        }
        for name in [
            format!("run-{}", hex("b2", 22)),
            format!("run-{}0", hex("b2", 24)),
            format!("run-{}", hex("B2", 24)),
            format!("runs{}", hex("b2", 24)),
        ] {
            assert!(!is_run(&name), "{name}");
        }
        assert!(lower_hex("0123456789abcdef", 16));
        assert!(!lower_hex("0123456789abcdeg", 16) && !lower_hex("ab", 3));
        assert_eq!(
            lock_path(Path::new("/srv/broker.sock")),
            PathBuf::from("/srv/broker.sock.lock")
        );
        let leftover = Leftover {
            root: PathBuf::from("/srv/runs"),
            name: OsString::from("run-1"),
        };
        assert_eq!(leftover.path(), PathBuf::from("/srv/runs/run-1"));
    }

    #[test]
    fn a_live_brokers_staging_and_anything_not_disposable_is_left_alone() {
        let dir = scratch("sweep-list");
        let config = config_in(&dir.0);
        let (tmp, runs) = (dir.0.join("tmp"), config.scheduler.run_root());
        let outside = dir.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let mut sleeper = Command::new("sleep").arg("30").spawn().unwrap();
        let live = i32::try_from(sleeper.id()).unwrap();
        let own = i32::try_from(std::process::id()).unwrap();
        let dead = dead_pid();
        // A harness's run directory, held by its run or not, and one that
        // only looks like it.
        let harness = |pair: &str| {
            let name = format!("hatchling-harness-{}", hex(pair, HARNESS_RANDOM_LEN));
            std::fs::create_dir(tmp.join(&name)).unwrap();
            tmp.join(name)
        };
        let (left, working) = (harness("a1"), harness("b2"));
        let at_work = hatchling_sys::hold_dir(&working).unwrap();
        std::fs::create_dir(tmp.join("hatchling-harness-mine")).unwrap();
        assert_eq!(
            leftovers(&tmp, None)
                .iter()
                .map(Leftover::path)
                .collect::<Vec<_>>(),
            std::slice::from_ref(&left)
        );
        drop(at_work);
        assert_eq!(leftovers(&tmp, None).len(), 2, "its run ended, it is one");
        std::fs::remove_dir(left).unwrap();
        std::fs::remove_dir(working).unwrap();
        for pid in [dead, live, own] {
            std::fs::create_dir(tmp.join(staging(pid, "a1"))).unwrap();
        }
        // Named as a dead broker's, but a file, or a symlink: not swept.
        std::fs::write(tmp.join(staging(dead, "c3")), b"file").unwrap();
        symlink(&outside, tmp.join(staging(dead, "d4"))).unwrap();
        std::fs::create_dir(tmp.join("hatchling-staging-junk")).unwrap();
        std::fs::create_dir(runs.join(run("b2"))).unwrap();
        std::fs::create_dir(runs.join("not-a-run")).unwrap();
        // A live run's directory is held: not a leftover.
        let live_run = runs.join(run("c3"));
        std::fs::create_dir(&live_run).unwrap();
        let running = hatchling_sys::hold_dir(&live_run).unwrap();
        symlink(&outside, runs.join(run("e5"))).unwrap();
        let found: Vec<PathBuf> = leftovers(&tmp, Some(&runs))
            .iter()
            .map(Leftover::path)
            .collect();
        assert_eq!(found, [tmp.join(staging(dead, "a1")), runs.join(run("b2"))]);
        assert_eq!(leftovers(&tmp, None).len(), 1, "no run root, no runs");
        drop(running);
        assert_eq!(
            leftovers(&tmp, Some(&runs)).len(),
            3,
            "its run ended, it is one"
        );
        assert!(leftovers(&dir.0.join("missing"), None).is_empty());
        sleeper.kill().unwrap();
        sleeper.wait().unwrap();
        assert_eq!(
            leftovers(&tmp, None).len(),
            2,
            "its broker gone, its staging is a leftover"
        );
        // Named as a dead broker's, but holding more than cells, or held
        // by a process: not swept.
        let crowded = tmp.join(staging(dead, "f6"));
        std::fs::create_dir_all(crowded.join(format!("cell-{}", hex("a1", 32)))).unwrap();
        std::fs::write(crowded.join("Cargo.toml"), b"").unwrap();
        let held = tmp.join(staging(dead, "e5"));
        std::fs::create_dir(&held).unwrap();
        let holding = hatchling_sys::hold_dir(&held).unwrap();
        assert_eq!(leftovers(&tmp, None).len(), 2, "neither is one");
        assert!(!only_cells(&crowded) && only_cells(&held));
        assert!(!only_cells(&dir.0.join("missing")));
        drop(holding);
        assert_eq!(leftovers(&tmp, None).len(), 3, "let go, it is");
    }

    /// #1213: what a killed run left goes on a sweep with no restart, a
    /// harness's nested tree included, and a live run's stays. One a state
    /// directory is in is left whole, and that's said.
    #[test]
    fn a_sweep_while_serving_takes_the_dead_and_leaves_the_living() {
        let dir = scratch("sweep-serving");
        let config = config_in(&dir.0);
        let (tmp, runs) = (dir.0.join("tmp"), config.scheduler.run_root());
        let harness = |pair: &str| {
            tmp.join(format!(
                "hatchling-harness-{}",
                hex(pair, HARNESS_RANDOM_LEN)
            ))
        };
        // Only a harness's cell writes in its run's directory, as deep as it
        // likes.
        let make = |path: &Path| {
            let levels = if path.starts_with(&tmp) {
                hatchling_sys::MAX_DEPTH
            } else {
                1
            };
            std::fs::create_dir_all((0..levels).fold(path.join("work"), |at, _| at.join("d")))
        };
        make(&harness("a1")).unwrap();
        make(&runs.join(run("b2"))).unwrap();
        let living = [harness("c3"), runs.join(run("d4"))];
        let held: Vec<HeldLock> = living
            .iter()
            .map(|path| made_and_held(path, make).unwrap())
            .collect();
        assert!(made_and_held(&harness("a1"), |path| std::fs::create_dir(path)).is_err());
        let mut keeping = config_in(&dir.0);
        keeping.memory.root = harness("e5").join("work/memory");
        make(&harness("e5")).unwrap();
        // The start leaves harnesses' to the sweep that holds nothing up.
        let started = start_in(&keeping, None, &tmp);
        assert_eq!(started.last().unwrap(), "1 of 1 leftover(s) removed");
        assert!(harness("a1").exists() && !runs.join(run("b2")).exists());
        make(&runs.join(run("b2"))).unwrap();
        let report = sweep_in(&keeping, None, &tmp);
        assert!(
            !harness("a1").exists() && !runs.join(run("b2")).exists(),
            "{report:?}"
        );
        assert!(
            living.iter().all(|path| path.join("work/d").exists()),
            "{report:?}"
        );
        assert!(harness("e5").join("work/d").exists());
        assert!(
            report
                .iter()
                .any(|line| line.contains("a state directory is in it")),
            "{report:?}"
        );
        drop(held);
        let report = sweep_in(&config, None, &tmp);
        assert_eq!(report.last().unwrap(), "3 of 3 leftover(s) removed");
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
        assert_eq!(SWEEP_EVERY, Duration::from_secs(3600));
    }

    /// A run's directory can't be claimed between being made and being
    /// held: a sweep that looks then waits, and finds it held.
    #[test]
    fn a_sweep_waits_for_a_run_directory_being_made() {
        let dir = scratch("sweep-making");
        let path = dir.0.join("made");
        let (say, hear) = std::sync::mpsc::channel();
        let looked = path.clone();
        let mut looking = None;
        let held = made_and_held(&path, |made| {
            std::fs::create_dir(made)?;
            looking = Some(std::thread::spawn(move || {
                let _ = say.send(claimed(&looked).is_some());
            }));
            // Long enough for one that didn't wait to answer.
            assert!(hear.recv_timeout(Duration::from_millis(300)).is_err());
            Ok::<(), std::io::Error>(())
        })
        .unwrap();
        looking.unwrap().join().unwrap();
        assert_eq!(hear.recv(), Ok(false), "held by the time it looked");
        drop(held);
        assert!(claimed(&path).is_some());
    }

    #[test]
    fn clean_dry_run_lists_exactly_what_clean_removes_and_changes_nothing() {
        let dir = scratch("sweep-clean");
        let config = config_in(&dir.0);
        let (tmp, runs) = (dir.0.join("tmp"), config.scheduler.run_root());
        let outside = dir.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("file"), b"keep").unwrap();
        let dead = tmp.join(staging(dead_pid(), "a1"));
        let cell = dead.join(format!("cell-{}", hex("f6", 32))).join("root");
        std::fs::create_dir_all(&cell).unwrap();
        std::fs::write(cell.join("task"), b"t").unwrap();
        symlink(outside.join("file"), cell.join("link")).unwrap();
        let ran = runs.join(run("b2"));
        std::fs::create_dir_all(ran.join("tmp")).unwrap();
        std::fs::write(ran.join("tmp").join("out"), b"o").unwrap();
        // The lock file is made the first time it is taken.
        drop(take_lock(&config).unwrap());
        let before = snapshot(&dir.0);
        let listed = clean_in(&config, &tmp, true).unwrap();
        assert_eq!(
            listed,
            [
                format!("would remove {}", dead.display()),
                format!("would remove {}", ran.display()),
                String::from("2 leftover(s); nothing removed"),
            ]
            .join("\n")
        );
        assert_eq!(snapshot(&dir.0), before, "a dry run changes nothing");
        // With the lock held already, the same.
        let held = take_lock(&config).unwrap();
        assert_eq!(clean_locked(&config, &tmp, true).unwrap(), listed);
        drop(held);
        let done = clean_in(&config, &tmp, false).unwrap();
        assert_eq!(
            done,
            [
                format!("removed {}", dead.display()),
                format!("removed {}", ran.display()),
                String::from("2 of 2 leftover(s) removed"),
            ]
            .join("\n")
        );
        assert!(!dead.exists() && !ran.exists());
        assert_eq!(std::fs::read(outside.join("file")).unwrap(), b"keep");
        assert_eq!(
            clean_in(&config, &tmp, true).unwrap(),
            "0 leftover(s); nothing removed"
        );
        // `clean`, `run_clean` and `sweep_at_start` sweep the process's
        // own `TMPDIR`: `tests/sweep.rs` runs them in a child whose
        // `TMPDIR` is its own. A sweep here must never touch a shared one.
    }

    #[test]
    fn clean_and_a_second_broker_are_refused_while_one_serves() {
        let dir = scratch("sweep-busy");
        let config = config_in(&dir.0);
        let (tmp, ran) = (
            dir.0.join("tmp"),
            config.scheduler.run_root().join(run("b2")),
        );
        std::fs::create_dir(&ran).unwrap();
        let serving = take_lock(&config).unwrap();
        let lock = lock_path(config.socket.as_path());
        for dry_run in [true, false] {
            assert!(matches!(
                clean_in(&config, &tmp, dry_run),
                Err(Error::BrokerBusy { lock: held }) if held == lock
            ));
        }
        assert!(matches!(take_lock(&config), Err(Error::BrokerBusy { .. })));
        assert!(ran.exists(), "nothing removed while one serves");
        drop(serving);
        assert!(clean_in(&config, &tmp, false).is_ok());
        assert!(!ran.exists());
        // A lock that can't be taken is an error, not a pass.
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(matches!(take_lock(&config), Err(Error::Sweep { .. })));
    }

    #[test]
    fn a_state_directory_inside_a_leftover_or_behind_a_symlink_survives() {
        let dir = scratch("sweep-state");
        let mut config = config_in(&dir.0);
        let (tmp, runs) = (dir.0.join("tmp"), config.scheduler.run_root());
        // Memory configured inside a run's directory: kept, with the run
        // directory above it; the rest of the run goes.
        let ran = runs.join(run("b2"));
        let memory = ran.join("memory");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join("item"), b"m").unwrap();
        std::fs::write(ran.join("scratch"), b"s").unwrap();
        config.memory.root = memory.clone();
        // A symlink to the vault, planted in another run's directory.
        std::fs::create_dir_all(&config.vault.root).unwrap();
        std::fs::write(config.vault.root.join("secret"), b"v").unwrap();
        let other = runs.join(run("c3"));
        std::fs::create_dir(&other).unwrap();
        symlink(&config.vault.root, other.join("vault")).unwrap();
        let lines = sweep_in(&config, None, &tmp);
        assert_eq!(std::fs::read(memory.join("item")).unwrap(), b"m");
        assert!(!ran.join("scratch").exists());
        assert_eq!(
            std::fs::read(config.vault.root.join("secret")).unwrap(),
            b"v"
        );
        assert!(!other.exists());
        assert_eq!(
            lines,
            [
                format!(
                    "removed {} in part (kept a state directory, a mount, or what couldn't go)",
                    ran.display()
                ),
                format!("removed {}", other.display()),
                String::from("2 of 2 leftover(s) removed"),
            ]
        );
        // Every configured state directory is kept, the redaction one too.
        let redaction = RedactionConfig {
            enabled: true,
            dir: dir.0.join("red"),
            keep_raw: false,
            timeout: Duration::from_secs(1),
            builtins: crate::output_gate::Builtins::ALL,
        };
        config.artifacts.workspace = Some(dir.0.join("workspace"));
        config.scheduler.conversation = dir.0.join("conversation");
        config.scheduler.library = dir.0.join("library");
        config.scheduler.usage = dir.0.join("usage");
        config.web.grants = dir.0.join("sites");
        config.web.profiles = dir.0.join("profiles");
        config.web.credentials = dir.0.join("sign-ins");
        let kept = state_dirs(&config, Some(&redaction));
        for expected in [
            &config.vault.root,
            &crate::approved_tools::dir(&config),
            &memory,
            &config.scheduler.root,
            &redaction.dir,
            &dir.0.join("workspace"),
            &dir.0.join("conversation"),
            &dir.0.join("library"),
            &dir.0.join("usage"),
            &dir.0.join("sites"),
            &dir.0.join("profiles"),
            &dir.0.join("sign-ins"),
        ] {
            assert!(kept.contains(expected), "{expected:?} in {kept:?}");
        }
        assert!(kept.iter().all(|dir| !dir.as_os_str().is_empty()));
        // One gone before it could be removed is left, and said so.
        let vanished = Leftover {
            root: runs,
            name: OsString::from(run("d4")),
        };
        let lines = remove(&[vanished], &[]);
        assert!(lines.first().is_some_and(|line| line.ends_with(": in use")));
        assert_eq!(lines.last().unwrap(), "0 of 1 leftover(s) removed");
    }

    /// The always-allowed sites, or a project root, set inside a leftover
    /// run's directory survive the sweep, and the rest of the run goes.
    #[test]
    fn a_web_store_or_a_project_root_inside_a_leftover_survives() {
        let dir = scratch("sweep-web");
        let mut config = config_in(&dir.0);
        let (tmp, runs) = (dir.0.join("tmp"), config.scheduler.run_root());
        let ran = runs.join(run("e5"));
        let (sites, project) = (ran.join("sites"), ran.join("project"));
        for kept in [&sites, &project] {
            std::fs::create_dir_all(kept).unwrap();
            std::fs::write(kept.join("item"), b"k").unwrap();
        }
        std::fs::write(ran.join("scratch"), b"s").unwrap();
        config.web.grants = sites.clone();
        let roots = format!("app={}", project.display());
        let found = leftovers(&tmp, Some(&runs));
        let lines = remove(&found, &kept_dirs(&config, None, Some(&roots)));
        for kept in [&sites, &project] {
            assert_eq!(std::fs::read(kept.join("item")).unwrap(), b"k", "{kept:?}");
        }
        assert!(!ran.join("scratch").exists());
        assert_eq!(lines.last().unwrap(), "1 of 1 leftover(s) removed");
    }

    /// The project roots a harness may work in are kept whole too, as the
    /// operator named them: every absolute path after a `=`.
    #[test]
    fn the_project_roots_a_harness_names_are_kept_too() {
        let dir = scratch("sweep-roots");
        let config = config_in(&dir.0);
        let state = state_dirs(&config, None);
        let roots = "app=/srv/projects/app, bad, site = /srv/projects/site ,x=relative";
        let kept = kept_dirs(&config, None, Some(roots));
        assert_eq!(kept.get(..state.len()).unwrap(), state);
        assert_eq!(
            kept.get(state.len()..).unwrap(),
            [
                PathBuf::from("/srv/projects/app"),
                PathBuf::from("/srv/projects/site")
            ]
        );
        assert_eq!(kept_dirs(&config, None, None), state);
        assert!(harness_roots(Some("")).is_empty());
        // Without HATCHLING_HARNESS_ROOTS set, as in this test's process,
        // the sweep keeps the state directories.
        if std::env::var_os("HATCHLING_HARNESS_ROOTS").is_none() {
            assert_eq!(super::kept(&config, None), state);
        }
    }

    /// The user a swept harness's cell wrote as is the one its cells run
    /// as now, with this program's own tree helper to act as it.
    #[test]
    fn a_swept_harness_is_removed_as_its_cells_user() {
        let Ok(cell) = CellConfig::skill("harness") else {
            assert!(harness_user().is_none(), "no cell can run here");
            return;
        };
        let user = harness_user().unwrap();
        assert_eq!(user.identity.principal, cell.identity().principal);
        assert_eq!(user.program, std::env::current_exe().unwrap());
    }
}
