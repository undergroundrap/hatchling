//! `backup`, `restore` and `reset`: Hatchling as something you can copy,
//! bring back, and start over.
//!
//! **A backup** is one sealed file ([`hatchling_vault::archive`]): the
//! agent's state, with the keyring of the day beside it. It opens with what
//! opened the vault that day. The key file isn't in it, so a backup and a
//! stolen disk image aren't one and the same.
//!
//! **Reset** has three levels, each with a backup first:
//!
//! - `conversation`: the main chat and every side chat, and what's told by
//!   the main chat's exchanges' numbers: when the owner last went through
//!   their memory ([`crate::memory_curated`]), and how far the memory loop
//!   read.
//! - `agent`: its mind as well: memory, goals, schedules and what it made.
//!   Your API keys, sign-ins, security keys and codes stay.
//! - `everything`: the lot, your keys in the vault included. Security keys
//!   aren't touched, as nothing's stored on them.
//!
//! Who can open the vault is a separate matter, and only `everything`
//! crosses it. So are the owner's usage limits and what's been counted
//! toward them: only `everything` clears them.
//!
//! **A restore keeps what the owner has decided since** on money, sites and
//! pausing, where today's stores are there ([`carried`]).
//!
//! All three are root's alone, at this machine: no agent reaches them. The
//! service is stopped for them, as a running broker would keep writing.
//!
//! **The agent's room disk** (0.9) is in no backup. `lock`, `restore` and
//! every `reset` close it once the service is stopped, and confirm it's
//! closed. `reset agent` and `reset everything` wipe it, as it's what the
//! agent made; `reset conversation` leaves it. A restore tests the restored
//! vault's key against it: one it opens stays, as today's and not the
//! backup's; one it doesn't is wiped.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use hatchling_isolation::CellIdentity;
use hatchling_sys::{FileKind, Removed, remove_dir_tree, remove_dir_tree_of, remove_file_of};
use hatchling_vault::archive::{ArchiveReader, ArchiveWriter, Entry, archive_keyring, safe_path};
use hatchling_vault::{FileKey, KeySource as _, Keyring, MasterKey};
use zeroize::Zeroizing;

use crate::Error;
use crate::cell::{agent_identity, env_value};
use crate::config::Config;
use crate::redactions::{AUDIT_FILE, OVERRIDES_FILE};
use crate::vault_keyring::{self as ring, Ask, Devices, KeyringConfig};

mod carried;

/// Where backups go unless told otherwise.
pub const BACKUPS: &str = "/var/lib/hatchling-backups";
/// How many of the backups kept there stay.
const KEEP: usize = 5;
/// What a backup's name starts with.
const PREFIX: &str = "hatchling-";
/// What a backup's name ends with.
const SUFFIX: &str = ".backup";
/// What marks when the last backup was made, by its time: wherever that
/// backup went. Root's, like the rest of [`BACKUPS`].
const LAST: &str = "last";

/// When the last backup was made, read while the broker was still root:
/// [`BACKUPS`] is root's alone, and making a backup restarts the broker.
static LAST_BACKUP: OnceLock<Option<u64>> = OnceLock::new();

/// How deep a reset goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The conversations alone: the main chat's and every side chat's.
    Conversation,
    /// The conversation and the agent's mind.
    Agent,
    /// All of it, the keys in the vault included.
    Everything,
}

impl Level {
    /// The level named `name`.
    fn named(name: &str) -> Option<Self> {
        match name {
            "conversation" => Some(Self::Conversation),
            "agent" => Some(Self::Agent),
            "everything" => Some(Self::Everything),
            _ => None,
        }
    }

    /// What it takes, in words.
    const fn takes(self) -> &'static str {
        match self {
            Self::Conversation => {
                "This clears the main chat and every side chat, what a separate chat remembers, and the notes of where your schedules' runs got to. Shared memory, goals, schedules and your keys stay."
            }
            Self::Agent => {
                "This clears the main chat and every side chat, memory, goals, schedules, what the agent made, the list of addresses it opened and any file that waits for your yes, and turns off the skills you turned on. Your API keys, sign-ins, security keys and backup codes stay, and so do your usage limits and what's been counted toward them."
            }
            Self::Everything => {
                "This erases everything: the agent's data, the list of addresses it opened, your API keys and sign-ins in the vault, the sites you allowed or blocked, the output gate's log and your overrides of it, and your usage limits with what's been counted toward them. Security keys aren't changed, and work again once you register them."
            }
        }
    }

    /// What's typed to mean it.
    const fn confirm(self) -> &'static str {
        match self {
            Self::Conversation | Self::Agent => "reset",
            Self::Everything => "erase everything",
        }
    }
}

/// What a level a place belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Cleared at every level.
    Conversation,
    /// Cleared from `agent`.
    Mind,
    /// Cleared only by `everything`.
    Keys,
}

impl Part {
    /// Whether `level` clears this.
    const fn cleared_by(self, level: Level) -> bool {
        matches!(
            (self, level),
            (Self::Conversation, _)
                | (Self::Mind, Level::Agent | Level::Everything)
                | (Self::Keys, Level::Everything)
        )
    }
}

/// One place state lives: a directory, or a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Its name in a backup.
    name: String,
    /// Where it is.
    path: PathBuf,
    /// Which levels clear it.
    part: Part,
}

/// Every place `config` keeps state.
fn places(config: &Config) -> Result<Vec<Place>, Error> {
    let redaction = crate::vault_ops::redaction_config(config)?;
    let state = crate::broker_user::state_dirs(config)
        .into_iter()
        .chain(crate::broker_user::state_files(config))
        .collect();
    let mut found = assemble(crate::sealed_stores(config, redaction.as_ref()), state)?;
    // The owner's limits and what's counted toward them aren't the agent's:
    // the paid model and its key stay past its reset, so these do too.
    for place in &mut found {
        if place.path == config.scheduler.usage {
            place.part = Part::Keys;
        }
    }
    Ok(found)
}

/// The logs that no backup holds: a reset clears them, and a restore leaves
/// today's.
///
/// The addresses that the owner's standing grants covered are what the agent
/// did, so they go with it as its activity log does, though the grants stay.
/// They're kept with the owner's records, one of the [`places`]; these are
/// what's beside the grants, as with no scheduler, or left by an older
/// broker. The output gate's log and its overrides go only with everything;
/// its phrase categories are a setting, and stay.
fn logs(config: &Config) -> Result<Vec<Place>, Error> {
    let covered = crate::covered::beside(config)
        .into_iter()
        .flat_map(|log| [crate::kept_log::next_path(&log), log])
        .map(|path| (Part::Mind, path));
    let gate = crate::vault_ops::redaction_config(config)?
        .into_iter()
        .flat_map(|gate| [AUDIT_FILE, OVERRIDES_FILE].map(|name| gate.dir.join(name)))
        .map(|path| (Part::Keys, path));
    Ok(covered
        .chain(gate)
        .map(|(part, path)| Place {
            name: path.display().to_string(),
            path,
            part,
        })
        .collect())
}

/// The `places` a backup holds: all of them but the runs' traces, which
/// are for looking into a run, not for restoring, and at up to 8 MiB a run
/// would swell every backup (WO-060), and the schedules' notes of where a run
/// got to, which are of days that are over by then. A restore clears both, as
/// it clears every place, and puts none back.
fn backed_up(places: Vec<Place>) -> Vec<Place> {
    use hatchling_vault::Store;
    places
        .into_iter()
        .filter(|place| {
            ![Store::TRACE, Store::NOTES]
                .iter()
                .any(|store| place.name == store.label())
        })
        .collect()
}

/// The places of the sealed `stores` and the broker's other `state`.
///
/// A store inside a state directory, as memory's and goals' are in their
/// roots (WO-047), is that directory's: listed on its own as well, a
/// restore would put it back and then clear it with the directory. Each
/// place's name is its own, or the backup isn't made: a restore puts
/// what's under a name in one place only.
fn assemble(
    stores: Vec<(hatchling_vault::Store, PathBuf)>,
    state: Vec<PathBuf>,
) -> Result<Vec<Place>, Error> {
    let mut found: Vec<Place> = stores
        .into_iter()
        .filter(|(_, path)| !state.iter().any(|dir| path.starts_with(dir)))
        .map(|(store, path)| Place {
            name: store.label().to_owned(),
            part: part_of(store.label()),
            path,
        })
        .collect();
    for path in state {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        found.push(Place {
            name,
            path,
            part: Part::Mind,
        });
    }
    let mut names = BTreeSet::new();
    if let Some(twice) = found
        .iter()
        .find(|place| !names.insert(place.name.as_str()))
    {
        return Err(Error::Usage {
            reason: format!(
                "two places hold Hatchling's {}: nothing was changed",
                twice.name
            ),
        });
    }
    Ok(found)
}

/// Which level clears the sealed store `label`.
fn part_of(label: &str) -> Part {
    match label {
        // Runs' traces hold what the conversation held (WO-060), and a
        // schedule's note is an answer that was given in it.
        "conversation" | "trace" | "notes" => Part::Conversation,
        "secrets" | "sites" | "profiles" | "credentials" => Part::Keys,
        _ => Part::Mind,
    }
}

/// `root`'s files, as `name/relative`, never through a link.
fn files_in(root: &Path, name: &str, found: &mut Vec<(String, PathBuf)>) -> Result<(), Error> {
    let Ok(kind) = fs::symlink_metadata(root) else {
        return Ok(());
    };
    if kind.is_file() {
        found.push((name.to_owned(), root.to_path_buf()));
    }
    if !kind.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root).map_err(ring::io_error)? {
        let entry = entry.map_err(ring::io_error)?;
        let child = format!("{name}/{}", entry.file_name().to_string_lossy());
        files_in(&entry.path(), &child, found)?;
    }
    Ok(())
}

/// Seals `places` into a new file at `to`, with `keyring` beside them.
fn write_backup(
    places: &[Place],
    key: &MasterKey,
    keyring: &[u8],
    to: &Path,
) -> Result<usize, Error> {
    let partial = to.with_extension("partial");
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .map_err(ring::io_error)?;
    let written = (|| {
        let mut writer = ArchiveWriter::new(file, key, keyring).map_err(ring::vault_error)?;
        let mut count = 0;
        for place in places {
            let mut files = Vec::new();
            files_in(&place.path, &place.name, &mut files)?;
            for (path, on_disk) in files {
                let mode = fs::symlink_metadata(&on_disk)
                    .map_err(ring::io_error)?
                    .permissions()
                    .mode()
                    & 0o777;
                let bytes = fs::read(&on_disk).map_err(ring::io_error)?;
                writer
                    .add(&Entry {
                        path,
                        mode,
                        bytes: Zeroizing::new(bytes),
                    })
                    .map_err(ring::vault_error)?;
                count += 1;
            }
        }
        writer
            .finish()
            .map_err(ring::vault_error)?
            .sync_all()
            .map_err(ring::io_error)?;
        Ok(count)
    })();
    match written {
        Ok(count) => {
            fs::rename(&partial, to).map_err(ring::io_error)?;
            Ok(count)
        }
        Err(error) => {
            drop_partial(&partial);
            Err(error)
        }
    }
}

/// What a backup that failed left at `partial`: the file it made, and
/// nothing that took its name since.
fn drop_partial(partial: &Path) {
    let _ = remove_file_of(partial, FileKind::Regular, &[hatchling_sys::euid()]);
}

/// The most of a cell's uid range a clear takes as Hatchling's. Past it,
/// what a cell left stops the clear and is named: the safe way to be wrong.
const MAX_CELL_UIDS: usize = 65_536;

/// Whose a reset or a restore clears under `config`: Hatchling's own users
/// ([`crate::broker_user::own_users`]) and its cells', whose run trees a
/// crash can leave behind.
fn owners(config: &Config) -> Vec<u32> {
    with_cells(
        crate::broker_user::own_users(),
        config.agent_uid.as_u32(),
        agent_identity(&|key| env_value(std::env::var(key)))
            .ok()
            .map(|(cell, _)| cell),
    )
}

/// `own`, with the agent's uid and each of `cell`'s, if it can be told. One
/// that can't be is a setting the broker wouldn't start with, and adds
/// nothing.
fn with_cells(mut own: Vec<u32>, agent: u32, cell: Option<CellIdentity>) -> Vec<u32> {
    own.push(agent);
    if let Some(cell) = cell {
        let last = cell.principal.saturating_add(cell.count);
        own.extend((cell.principal..last).take(MAX_CELL_UIDS));
    }
    own
}

/// Clears `place`, of what `owners` own. A sealed store's dotfiles, its
/// wrapped key among them, stay unless `all`: a store with no key can't
/// take new secrets. Anything else in `place` stops it, and stays: root
/// clearing a store goes no further than its owner could.
fn clear_of(place: &Place, all: bool, owners: &[u32]) -> Result<(), Error> {
    clear_but(place, owners, |name| {
        !all && name.to_string_lossy().starts_with('.')
    })
}

/// Clears `place`, of what `owners` own, but for what's in it by a name that
/// `stays`.
fn clear_but(place: &Place, owners: &[u32], stays: impl Fn(&OsStr) -> bool) -> Result<(), Error> {
    let Ok(kind) = fs::symlink_metadata(&place.path) else {
        return Ok(());
    };
    if !kind.is_dir() {
        return remove_file_of(&place.path, FileKind::Regular, owners)
            .map(drop)
            .map_err(|error| left_at(&place.path, &error));
    }
    for entry in fs::read_dir(&place.path).map_err(ring::io_error)? {
        let entry = entry.map_err(ring::io_error)?;
        if stays(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        let inner = fs::symlink_metadata(&path).map_err(ring::io_error)?;
        if inner.is_dir() {
            clear_tree(&path, inner.uid(), owners)?;
        } else {
            remove_file_of(&path, FileKind::NotDirectory, owners)
                .map_err(|error| left_at(&path, &error))?;
        }
    }
    Ok(())
}

/// What stopped a clear at `path`, by name: the owner has to look at it.
fn left_at(path: &Path, why: &dyn std::fmt::Display) -> Error {
    Error::Usage {
        reason: format!("{} wasn't removed: {why}", path.display()),
    }
}

/// Removes the tree at `path`, `owner`'s when looked at, if that's one of
/// `owners`: all of it, or it's said what wasn't.
///
/// Not [`remove_dir_tree`], which keeps to this process's user: run as
/// root, as a reset is, every store here is a service user's.
fn clear_tree(path: &Path, owner: u32, owners: &[u32]) -> Result<(), Error> {
    if !owners.contains(&owner) {
        return Err(left_at(path, &"it isn't Hatchling's"));
    }
    match remove_dir_tree_of(path, owner).map_err(sys_error)? {
        Removed::Whole => Ok(()),
        Removed::Partly => Err(left_at(
            path,
            &"some of it isn't Hatchling's, or can't be removed",
        )),
    }
}

/// Whether each of the [`logs`] that `level` clears can be cleared: looked at
/// before a reset touches anything, as a link in the place of one stops it.
fn logs_can_go(config: &Config, level: Level) -> Result<(), Error> {
    let owners = owners(config);
    // Never through a link: one to a directory stops it too.
    let is_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|there| there.is_dir());
    let stops = logs(config)?.into_iter().find(|log| {
        log.part.cleared_by(level) && !is_dir(&log.path) && !gives_way(&log.path, &owners)
    });
    stops.map_or(Ok(()), |log| {
        Err(left_at(
            &log.path,
            &"it isn't a file of Hatchling's. Nothing was reset: look at it, move it away, and run the reset again",
        ))
    })
}

/// Clears what `level` clears of `config`'s stores, for the users `config`
/// clears for ([`owners`]). The [`logs`] first: they're single files, where
/// a link in the place of one stops it all while every store is whole.
///
/// What's told by an exchange's number goes with the conversation, at every
/// level, as a new conversation's begin at 0: when the owner last went through
/// their memory, or what they say would wait for them until that was passed,
/// and how far the memory loop read, or it would let go of exchanges it never
/// did. They go last, as they hold for the words that are still there.
fn clear_for(config: &Config, level: Level) -> Result<(), Error> {
    let owners = owners(config);
    let places = places(config)?;
    clear_level(&logs(config)?, level, &owners)?;
    clear_level(&places, level, &owners)?;
    if !config.scheduler.enabled() {
        return Ok(());
    }
    let (curated, read) = (
        crate::memory_curated::CURATED_FILE,
        crate::memory_apply::STATE,
    );
    [
        (config.scheduler.owner_dir(), curated),
        (config.scheduler.root.clone(), read),
    ]
    .into_iter()
    .try_for_each(|(dir, name)| {
        let place = Place {
            name: name.to_owned(),
            path: dir.join(name),
            part: Part::Conversation,
        };
        clear_of(&place, false, &owners)
    })
}

/// Swaps what's staged at `staging` in for `places`, of `config`'s users
/// ([`owners`]).
fn swap_in_for(config: &Config, places: &[Place], staging: &Path) -> Result<(), Error> {
    swap_in(places, staging, &owners(config))
}

/// Clears what `level` clears of `places`, of what `owners` own.
fn clear_level(places: &[Place], level: Level, owners: &[u32]) -> Result<(), Error> {
    places
        .iter()
        .filter(|place| place.part.cleared_by(level))
        .try_for_each(|place| clear_of(place, level == Level::Everything, owners))
}

/// The opened backup's files, each under `staging`, ready to swap in:
/// nothing in place is touched until every one has been read and checked.
fn stage(
    reader: &mut ArchiveReader<fs::File>,
    places: &BTreeMap<&str, &Place>,
    staging: &Path,
) -> Result<usize, Error> {
    let mut count = 0;
    while let Some(entry) = reader.next_entry().map_err(ring::vault_error)? {
        let place = entry.path.split('/').next().unwrap_or_default();
        if !places.contains_key(place) || !safe_path(&entry.path) {
            return Err(Error::Usage {
                reason: format!(
                    "this backup has {place}, which this install doesn't keep: nothing was changed"
                ),
            });
        }
        let path = staging.join(&entry.path);
        if let Some(parent) = path.parent() {
            store_dirs(parent)?;
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(entry.mode & 0o700)
            .open(&path)
            .map_err(ring::io_error)?;
        file.write_all(&entry.bytes).map_err(ring::io_error)?;
        count += 1;
    }
    Ok(count)
}

/// The mode of a directory in a store: its owner's alone.
const STORE_DIR_MODE: u32 = 0o700;

/// Makes `dir`, and whatever above it is missing, as a store's directories
/// are. A restore's directories go into the stores as they are made, and a
/// store's reader refuses one of any other mode: left to the mode a new
/// directory gets, what was restored couldn't be read until something was
/// written to it.
fn store_dirs(dir: &Path) -> Result<(), Error> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(STORE_DIR_MODE)
        .create(dir)
        .map_err(ring::io_error)
}

/// Puts each file at `staged` in `place` by the name it has there, over the
/// one of that name: a restore cut short leaves one or the other, never
/// neither, nor one a power cut has emptied, as the disk has what's staged
/// by then ([`put_back`]). By name, so a store's key goes first: until the rest follows,
/// what it doesn't open is a list that can't be read, not one that's gone.
/// Which names are in place: one that's anything but a file of `owners`'
/// there isn't, and is for the clear to take or refuse.
fn put_over(place: &Path, staged: &Path, owners: &[u32]) -> Result<BTreeSet<OsString>, Error> {
    let mut put = BTreeSet::new();
    if !fs::symlink_metadata(place).is_ok_and(|kind| kind.is_dir()) || !staged.is_dir() {
        return Ok(put);
    }
    for entry in fs::read_dir(staged).map_err(ring::io_error)? {
        let entry = entry.map_err(ring::io_error)?;
        if entry.file_type().map_err(ring::io_error)?.is_file()
            && gives_way(&place.join(entry.file_name()), owners)
        {
            put.insert(entry.file_name());
        }
    }
    for name in &put {
        fs::rename(staged.join(name), place.join(name)).map_err(ring::io_error)?;
    }
    Ok(put)
}

/// Whether a file may be put at `path` by a rename: there's nothing there,
/// or a file of one of `owners`.
fn gives_way(path: &Path, owners: &[u32]) -> bool {
    match fs::symlink_metadata(path) {
        Ok(there) => there.is_file() && owners.contains(&there.uid()),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Puts `staging`'s files in `places`, and clears each of the rest of what
/// `owners` own.
fn swap_in(places: &[Place], staging: &Path, owners: &[u32]) -> Result<(), Error> {
    for place in places {
        let staged = staging.join(&place.name);
        let put = put_over(&place.path, &staged, owners)?;
        if !(staged.is_file() && gives_way(&place.path, owners)) {
            clear_but(place, owners, |name| put.contains(name))?;
        }
        if !staged.exists() {
            continue;
        }
        if let Some(parent) = place.path.parent() {
            fs::create_dir_all(parent).map_err(ring::io_error)?;
        }
        if fs::symlink_metadata(&staged)
            .map_err(ring::io_error)?
            .is_dir()
        {
            store_dirs(&place.path)?;
            for entry in fs::read_dir(&staged).map_err(ring::io_error)? {
                let entry = entry.map_err(ring::io_error)?;
                fs::rename(entry.path(), place.path.join(entry.file_name()))
                    .map_err(ring::io_error)?;
            }
        } else {
            fs::rename(&staged, &place.path).map_err(ring::io_error)?;
        }
    }
    Ok(())
}

/// The backups in `dir` past the newest [`KEEP`] go; nothing else there
/// is touched.
fn prune(dir: &Path) -> Result<(), Error> {
    let mut kept: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(ring::io_error)?
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with(PREFIX) && name.ends_with(SUFFIX)
        })
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect();
    // Their names start with the time, so they sort by it.
    kept.sort();
    let extra = kept.len().saturating_sub(KEEP);
    for old in kept.iter().take(extra) {
        drop_backup(old)?;
    }
    Ok(())
}

/// The backup at `old` goes, if it's still a file of this user's.
fn drop_backup(old: &Path) -> Result<(), Error> {
    remove_file_of(old, FileKind::Regular, &[hatchling_sys::euid()])
        .map(drop)
        .map_err(sys_error)
}

/// A backup's file name for `seconds` after the epoch.
fn backup_name(seconds: u64) -> String {
    format!("{PREFIX}{seconds:012}{SUFFIX}")
}

/// Stops or starts the service, if there is one.
fn service(action: &str) -> Result<(), Error> {
    if !Path::new(crate::doctor::SERVICE_SETTINGS).exists() {
        return Ok(());
    }
    // Quick stops and starts count against systemd's limit, and a limit
    // reached would leave the service down over nothing.
    let _ = Command::new("systemctl")
        .args(["reset-failed", "hatchling"])
        .status();
    let done = Command::new("systemctl")
        .args([action, "hatchling"])
        .status()
        .map_err(ring::io_error)?;
    if done.success() {
        Ok(())
    } else {
        Err(Error::Usage {
            reason: format!("couldn't {action} the service: sudo systemctl {action} hatchling"),
        })
    }
}

/// What a backup, a restore or a reset says when a broker still serves
/// once the service is stopped: one started by hand, not by the service.
const STILL_SERVING: &str = "a broker is still running here, one the service didn't start: stop it (Ctrl-C where it runs), then run this again. Nothing was changed";

/// What `lock` says then: that broker still holds the vault's key.
const STILL_HOLDS_KEY: &str = "a broker is still running here, one the service didn't start, and it still holds the vault's key: stop it (Ctrl-C where it runs), then lock again. Nothing was locked";

/// What a command that re-seals the stores says while a broker serves
/// (#1157): it stops nothing itself, as it isn't the service's to stop.
const RUNNING: &str = "Hatchling is running, or another command is changing its stores: stop it (sudo systemctl stop hatchling, or Ctrl-C where you started it), run this again, then start it. Nothing was changed";

/// What a command that re-seals, restores or resets the stores says while
/// `secret add` holds the vault: it waits at its prompt, and would seal the
/// secret under the key the command is replacing.
const ADDING: &str = "A secret is being added to the vault (hatchling-broker secret add, waiting for it): finish it or press Ctrl-C there, then run this again. Nothing was changed";

/// The locks a command that re-seals the stores holds, until it's dropped.
#[derive(Debug)]
pub(crate) struct Alone {
    _held: Vec<hatchling_sys::HeldLock>,
}

impl Alone {
    /// Holding those of `held` taken.
    pub(crate) fn holding(held: impl IntoIterator<Item = Option<hatchling_sys::HeldLock>>) -> Self {
        Self {
            _held: held.into_iter().flatten().collect(),
        }
    }
}

/// Holds the serving lock for a command that re-seals the stores, and the
/// vault to itself, until the result is dropped (#1157): no broker writes
/// a store meanwhile under a key the command is replacing, none can start,
/// and no `secret add` seals one. One serving, or a secret being added, is
/// refused, before any key or store is read or written.
///
/// # Errors
///
/// A broker serving, a secret being added, or a lock that can't be taken.
pub(crate) fn alone_to_reseal(config: &Config) -> Result<Alone, Error> {
    alone(config, RUNNING, Making::Vault)
}

/// [`alone_to_reseal`] once the service is stopped for a guided setup:
/// one still serving is a broker started by hand (#1157).
///
/// # Errors
///
/// A broker serving, a secret being added, or a lock that can't be taken.
pub(crate) fn alone_once_stopped(config: &Config) -> Result<Alone, Error> {
    alone(config, STILL_SERVING, Making::Vault)
}

/// Whether claiming the vault makes its directory when it isn't there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Making {
    /// Made, as `secret add` makes it: a re-seal and a `secret add`
    /// begun on a host with no vault yet still lock the same directory.
    Vault,
    /// Not: a restore or a reset puts the stores in place itself.
    Nothing,
}

/// The serving lock, refused in the words `said`, then the vault to itself.
fn alone(config: &Config, said: &str, making: Making) -> Result<Alone, Error> {
    let serving = hold_serving(config, said)?;
    let vault = vault_alone(&config.vault.root, making)?;
    Ok(Alone::holding([serving, vault]))
}

/// Claims the vault's directory at `root` until dropped: `secret add` holds
/// it while it adds a secret ([`crate::secret_ops`]), so one adding is
/// refused, and none can start meanwhile. With no vault there, and none
/// made, there's nothing to claim.
fn vault_alone(root: &Path, making: Making) -> Result<Option<hatchling_sys::HeldLock>, Error> {
    let there = match making {
        Making::Vault => crate::secret_ops::vault_dir(root),
        Making::Nothing => fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir()),
    };
    if !there {
        return Ok(None);
    }
    hatchling_sys::claim_dir(root).map(Some).ok_or_else(|| {
        if hatchling_sys::flock_holders(root).is_empty() {
            Error::Usage {
                reason: format!(
                    "the vault's directory {} can't be claimed: check it's a directory this user can open. Nothing was changed",
                    root.display()
                ),
            }
        } else {
            Error::Usage {
                reason: ADDING.to_owned(),
            }
        }
    })
}

/// Holds the serving lock for `config`'s socket until the result is
/// dropped (#508): no broker serves meanwhile, and none can start. One
/// serving is refused, in the words `said`. With no directory for the
/// lock, no broker has ever served there, and there is nothing to hold.
fn hold_serving(config: &Config, said: &str) -> Result<Option<hatchling_sys::HeldLock>, Error> {
    let lock = crate::sweep::lock_path(config.socket.as_path());
    if lock.parent().is_some_and(|dir| !dir.is_dir()) {
        return Ok(None);
    }
    crate::sweep::take_lock(config).map(Some).map_err(|error| {
        if matches!(error, Error::BrokerBusy { .. }) {
            Error::Usage {
                reason: said.to_owned(),
            }
        } else {
            error
        }
    })
}

/// Stops the service with `service`, then holds what `hold` takes: the
/// serving lock, so the stores are copied, cleared or swapped with no
/// broker beside them (#508). Refused, the service is started again, as
/// it was.
fn stopped_alone<T>(
    service: impl Fn(&str) -> Result<(), Error>,
    hold: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    service("stop")?;
    hold().inspect_err(|_| {
        let _ = service("start");
    })
}

fn must_be_root() -> Result<(), Error> {
    if hatchling_sys::euid() == 0 {
        Ok(())
    } else {
        Err(Error::Usage {
            reason: String::from("run it with sudo: only root may do this"),
        })
    }
}

/// The vault's key and keyring, opened as the tier says.
fn opened(
    config: &Config,
    keyring: &KeyringConfig,
    ask: Ask<'_>,
    devices: &mut dyn Devices,
) -> Result<(MasterKey, Vec<u8>), Error> {
    let Some(path) = keyring.keyring.as_deref() else {
        let key = FileKey::new(config.vault.key_file.clone())
            .load()
            .map_err(ring::vault_error)?;
        return Ok((key, Vec::new()));
    };
    let mut loaded = Keyring::load(path).map_err(ring::vault_error)?;
    let unlocked = ring::unlock_current(&mut loaded, &config.vault, keyring, ask, devices)?;
    let bytes = fs::read(path).map_err(ring::io_error)?;
    Ok((unlocked.into_key(), bytes))
}

/// A new backup: at `to`, or among the ones Hatchling keeps.
fn make_backup(
    config: &Config,
    (key, ring_bytes): &(MasterKey, Vec<u8>),
    to: Option<&Path>,
) -> Result<PathBuf, Error> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let path = to.map_or_else(
        || Path::new(BACKUPS).join(backup_name(seconds)),
        Path::to_path_buf,
    );
    if to.is_none() {
        private_dir(Path::new(BACKUPS))?;
    }
    write_backup(&backed_up(places(config)?), key, ring_bytes, &path)?;
    if to.is_none() {
        prune(Path::new(BACKUPS))?;
    }
    if let Err(error) = mark_backup(Path::new(BACKUPS)) {
        // The backup is made: the app's checklist just won't know of it.
        tracing::warn!(error = %error, "the last backup's time couldn't be kept");
    }
    Ok(path)
}

/// Makes `dir`, and what's above it, and makes `dir` root's alone. Done on
/// the directory itself, never through a link: root's own mode change
/// would otherwise land on the link's target.
fn private_dir(dir: &Path) -> Result<(), Error> {
    if let Some(above) = dir.parent() {
        fs::create_dir_all(above).map_err(ring::io_error)?;
    }
    hatchling_sys::ensure_private_dir(dir).map_err(sys_error)
}

fn sys_error(source: hatchling_sys::Error) -> Error {
    ring::io_error(std::io::Error::other(source))
}

/// Marks a backup made now, in `dir`.
fn mark_backup(dir: &Path) -> Result<(), Error> {
    private_dir(dir)?;
    let marked = dir.join(LAST);
    remove_file_of(&marked, FileKind::Regular, &[hatchling_sys::euid()]).map_err(sys_error)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(marked)
        .map_err(ring::io_error)?;
    Ok(())
}

/// When a backup was last marked in `dir`, in Unix seconds.
fn backup_marked(dir: &Path) -> Option<u64> {
    let made = fs::metadata(dir.join(LAST)).ok()?.modified().ok()?;
    made.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|since| since.as_secs())
}

/// Reads when the last backup was made, from `dir`. For the broker to call
/// while it's root, at its start.
pub fn note_last_backup(dir: &Path) {
    let _ = LAST_BACKUP.set(backup_marked(dir));
}

/// When the last backup was made, as of this start of the broker.
#[must_use]
pub fn last_backup() -> Option<u64> {
    LAST_BACKUP.get().copied().flatten()
}

/// What to do once a restart has shut the app out: a vault that needs a
/// person is locked again, and every start makes the app a new address.
const fn after_restart(locked: bool) -> &'static str {
    if locked {
        "Hatchling restarted, and it's locked. Unlock it, and it says how to open the app: sudo hatchling-broker unlock"
    } else {
        "Hatchling restarted, so the app needs its new address. As yourself: hatchling-host url"
    }
}

/// Whether the vault with the keyring `keyring` configures needs a person
/// to open it.
fn needs_a_person(keyring: &KeyringConfig) -> bool {
    keyring
        .keyring
        .as_deref()
        .and_then(|path| Keyring::load(path).ok())
        .is_some_and(|ring| locks_at(ring.tier()))
}

/// `backup [file]`.
///
/// # Errors
///
/// Why not; the service is started again whatever happened.
pub fn run_backup(config: &Config, to: Option<&Path>) -> Result<(), Error> {
    must_be_root()?;
    let keyring = KeyringConfig::from_env()?;
    // The key before the service: stopped at the prompt, nothing's down.
    let (mut ask, mut devices) = ring::terminal_operator();
    let key = opened(config, &keyring, &mut ask, &mut devices)?;
    let alone = stopped_alone(service, || hold_serving(config, STILL_SERVING))?;
    let made = make_backup(config, &key, to);
    drop(alone);
    let started = service("start");
    // Said before a start that fails: the backup is made all the same.
    let _ = writeln!(std::io::stdout().lock(), "{}", backed_up_words(&made?));
    started?;
    let next = crate::windows_setup::here(after_restart(needs_a_person(&keyring)));
    let _ = writeln!(std::io::stdout().lock(), "{next}");
    Ok(())
}

/// What `backup` prints of the file it `made`.
fn backed_up_words(made: &Path) -> String {
    format!(
        "Backed up to {}.\nIt opens with what opens your vault today. To bring it back: sudo hatchling-broker restore <file>",
        made.display()
    )
}

/// `restore <file>`.
///
/// # Errors
///
/// Why not; nothing in place changes until the whole backup has been read.
pub fn run_restore(config: &Config, from: &Path) -> Result<(), Error> {
    must_be_root()?;
    let keyring_config = KeyringConfig::from_env()?;
    let mut file = fs::File::open(from).map_err(ring::io_error)?;
    let ring_bytes = archive_keyring(&mut file).map_err(ring::vault_error)?;
    let places = places(config)?;
    let (mut ask, mut devices) = ring::terminal_operator();
    let (key, staged_ring) =
        open_for_restore(config, &keyring_config, &ring_bytes, &mut ask, &mut devices)?;
    let room = crate::room_disk::here()?;
    let alone = stopped_alone(service, || alone(config, STILL_SERVING, Making::Nothing))?;
    let restored = (|| {
        let staging = config.vault.root.with_extension("restoring");
        let mut reader = ArchiveReader::new(file, &key, &ring_bytes).map_err(ring::vault_error)?;
        let (count, mut said) = put_back(config, &places, &staging, (&mut reader, &key), || {
            close_room(&room)
        })?;
        if let (Some(path), false) = (keyring_config.keyring.as_deref(), ring_bytes.is_empty()) {
            fs::rename(&staged_ring, path).map_err(ring::io_error)?;
        }
        drop_staging(&staging);
        said.extend(room_after_restore(&room, &key));
        Ok::<(usize, Vec<String>), Error>((count, said))
    })();
    drop(alone);
    let started = service("start");
    let (count, said) = restored?;
    started?;
    let next = crate::windows_setup::here(after_restart(needs_a_person(&keyring_config)));
    let done = restored_words(from, count, &said, &next);
    let _ = writeln!(std::io::stdout().lock(), "{done}");
    Ok(())
}

/// What a restore of the `count` files in `from` prints: what's `said` of
/// them, a line each, and what's `next`.
fn restored_words(from: &Path, count: usize, said: &[String], next: &str) -> String {
    let said: String = said.iter().flat_map(|said| [said.as_str(), "\n"]).collect();
    format!(
        "Restored {count} files from {}.\n{said}{next}",
        from.display()
    )
}

/// Puts the opened backup `reader`, whose key is `key`, in place of what
/// `places` hold: all of it staged at `staging`, then its scripts stopped and
/// what holds of today carried over, then what `close` closes closed, and
/// only then swapped in, so no broker ever finds a script that would run, or
/// a site allowed that isn't today. How many files it had, and what the owner
/// is told.
///
/// # Errors
///
/// Why not: until the swap, nothing in place has changed.
fn put_back(
    config: &Config,
    places: &[Place],
    staging: &Path,
    (reader, key): (&mut ArchiveReader<fs::File>, &MasterKey),
    close: impl FnOnce() -> Result<(), Error>,
) -> Result<(usize, Vec<String>), Error> {
    let by_name: BTreeMap<&str, &Place> = places
        .iter()
        .map(|place| (place.name.as_str(), place))
        .collect();
    fresh_staging(staging)?;
    let count = stage(reader, &by_name, staging)?;
    let scripts = stop_scripts(&config.scheduler.root, places, staging, key)?;
    let now = hatchling_scheduler::Timestamp::now();
    let carried = carried::carry(config, places, staging, key, now)?;
    hatchling_sys::sync_filesystem(staging).map_err(ring::io_error)?;
    close()?;
    swap_in_for(config, &carried.places, staging)?;
    Ok((count, carried.said.into_iter().chain(scripts).collect()))
}

/// Where the store kept at `root`, in one of `places`, is in what's `staged`,
/// whether or not the backup has it.
fn staged_at(root: &Path, places: &[Place], staged: &Path) -> Option<PathBuf> {
    places.iter().find_map(|place| {
        let below = root.strip_prefix(&place.path).ok()?;
        // Components, so there's no slash at the end for an empty one.
        let store = staged.join(&place.name);
        Some(store.components().chain(below.components()).collect())
    })
}

/// Stops the scripts on the schedule kept at `root`, one of `places`, whose
/// backup is `staged`, opened by its `key`: what the owner is told of them.
///
/// They may have removed any of them since the backup was made, and one that
/// was due since would run at once. So none runs until they start it
/// (WO-079). It's done before the store is put in place: no broker ever finds
/// one that would run.
///
/// # Errors
///
/// [`Error`] when they can't be stopped: then nothing is to be restored.
fn stop_scripts(
    root: &Path,
    places: &[Place],
    staged: &Path,
    key: &MasterKey,
) -> Result<Option<String>, Error> {
    let Some(store) = staged_at(root, places, staged).filter(|store| store.is_dir()) else {
        return Ok(None);
    };
    let stopped = crate::SealedScheduleStore::new(&store, key).stop_restored()?;
    Ok(match stopped {
        Some(0) => None,
        Some(1) => Some(String::from(
            "One script on your schedule came back stopped, as you may have removed it since the backup. In Schedules, “Run again” starts it, and Remove takes it off.",
        )),
        Some(count) => Some(format!(
            "{count} scripts on your schedule came back stopped, as you may have removed them since the backup. In Schedules, “Run again” starts each, and Remove takes it off."
        )),
        None => Some(String::from(
            "The list of schedules in the backup couldn't be read, so look at Schedules before you count on it.",
        )),
    })
}

/// Closes the room disk, once the service is stopped, and confirms it's
/// closed.
///
/// # Errors
///
/// [`Error::Usage`], saying why it's still open.
fn close_room(room: &crate::room_disk::RoomDisk) -> Result<(), Error> {
    crate::room_disk::close(room).map_err(|reason| Error::Usage {
        reason: format!("the agent's room disk is still open, and nothing was changed: {reason}"),
    })
}

/// What becomes of the room disk after a restore with `master`, the
/// restored vault's key, and what's said of it: none, nothing. Backups
/// don't hold it, so one the restored vault opens stays, today's and not
/// the backup's; one it doesn't is wiped, as nothing could open it again.
/// A test of the key that fails for anything but the key leaves it as it
/// is, and says so.
fn room_after_restore(room: &crate::room_disk::RoomDisk, master: &MasterKey) -> Option<String> {
    match crate::room_disk::opens_with(room, master) {
        Ok(None) => None,
        Ok(Some(true)) => Some(String::from(
            "The agent's room disk is today's, not the backup's: backups don't hold it, and the restored vault still opens it.",
        )),
        Ok(Some(false)) => Some(match crate::room_disk::wipe(room) {
            Ok(()) => String::from(
                "The restored vault doesn't open today's room disk, so it was wiped: the agent's room starts empty.",
            ),
            Err(reason) => format!(
                "The restored vault doesn't open today's room disk, and it couldn't be wiped: {reason}. Wipe it with: sudo hatchling-broker reset agent"
            ),
        }),
        Err(reason) => Some(format!(
            "The room disk's key couldn't be tested, so the room disk was left as it is: {reason}"
        )),
    }
}

/// What a reset at `level` does to the room disk, once the service is
/// stopped: `conversation` closes it, and leaves it; `agent` and
/// `everything` wipe it, as it's what the agent made.
///
/// # Errors
///
/// [`Error::Usage`], saying why it wasn't closed or wiped.
fn room_for_reset(level: Level, room: &crate::room_disk::RoomDisk) -> Result<(), Error> {
    match level {
        Level::Conversation => close_room(room),
        Level::Agent | Level::Everything => {
            crate::room_disk::wipe(room).map_err(|reason| Error::Usage {
                reason: format!("the agent's room disk wasn't wiped: {reason}"),
            })
        }
    }
}

/// A new directory at `staging`, this user's alone. What an earlier restore
/// left there goes. Anything else stands, and stops the restore: a link
/// isn't followed, and the directory is only ever a new one.
fn fresh_staging(staging: &Path) -> Result<(), Error> {
    drop_staging(staging);
    if let Some(above) = staging.parent() {
        fs::create_dir_all(above).map_err(ring::io_error)?;
    }
    hatchling_sys::create_private_dir(staging).map_err(sys_error)
}

/// What a restore staged goes, if it's still this user's tree.
fn drop_staging(staging: &Path) {
    let _ = remove_dir_tree(staging);
}

/// The key that opens a backup with keyring `ring_bytes`: the keyring is
/// put beside the real one to be opened as one, as a backup from another
/// machine brings its own. Its path comes back, for the swap.
fn open_for_restore(
    config: &Config,
    keyring: &KeyringConfig,
    ring_bytes: &[u8],
    ask: Ask<'_>,
    devices: &mut dyn Devices,
) -> Result<(MasterKey, PathBuf), Error> {
    let Some(path) = keyring.keyring.as_deref() else {
        let key = FileKey::new(config.vault.key_file.clone())
            .load()
            .map_err(ring::vault_error)?;
        return Ok((key, PathBuf::new()));
    };
    if ring_bytes.is_empty() {
        return Err(Error::Usage {
            reason: String::from(
                "this backup was made without a keyring, and this install has one: nothing was changed",
            ),
        });
    }
    let staged = path.with_extension("restoring");
    // As root, in a directory the keeper's user owns: a name it can plant.
    hatchling_sys::replace_file(
        &staged,
        ring_bytes,
        crate::keeper::keeper_user().ok().flatten(),
    )
    .map_err(sys_error)?;
    let mut loaded = Keyring::load(&staged).map_err(ring::vault_error)?;
    let unlocked = ring::unlock_current(&mut loaded, &config.vault, keyring, ask, devices)?;
    Ok((unlocked.into_key(), staged))
}

/// `reset <level> [--yes] [--no-backup]`.
///
/// # Errors
///
/// Why not. With no backup, nothing is cleared, unless told not to take
/// one: losing every way into the vault is the reason to.
pub fn run_reset(config: &Config, args: &[String]) -> Result<(), Error> {
    must_be_root()?;
    let usage = || Error::Usage {
        reason: String::from(USAGE),
    };
    let (level, flags) = args.split_first().ok_or_else(usage)?;
    let level = Level::named(level).ok_or_else(usage)?;
    if flags
        .iter()
        .any(|flag| !matches!(flag.as_str(), "--yes" | "--no-backup"))
    {
        return Err(usage());
    }
    let has = |flag: &str| flags.iter().any(|given| given == flag);
    let keyring = KeyringConfig::from_env()?;
    let (mut ask, mut devices) = ring::terminal_operator();
    if !has("--yes") {
        let word = level.confirm();
        let answer = ask(&format!("{} Type {word} to go on:", level.takes()))?;
        if answer.trim() != word {
            return Err(ring::stopped());
        }
    }
    let key = if has("--no-backup") {
        None
    } else {
        Some(opened(config, &keyring, &mut ask, &mut devices)?)
    };
    let room = crate::room_disk::here()?;
    let alone = stopped_alone(service, || alone(config, STILL_SERVING, Making::Nothing))?;
    let done = (|| {
        logs_can_go(config, level)?;
        if let Some(key) = &key {
            let made = make_backup(config, key, None)?;
            let _ = writeln!(
                std::io::stdout().lock(),
                "Backed up first, to {}.",
                made.display()
            );
        }
        room_for_reset(level, &room)?;
        clear_for(config, level)?;
        if level == Level::Everything {
            erase_keys(config, &keyring)?;
        }
        Ok::<(), Error>(())
    })();
    drop(alone);
    let started = service("start");
    done?;
    started?;
    let _ = writeln!(
        std::io::stdout().lock(),
        "Done. {}",
        crate::windows_setup::here(match level {
            Level::Everything => "Your next step is the same as a new install: docs/install.md",
            Level::Conversation | Level::Agent => after_restart(needs_a_person(&keyring)),
        })
    );
    Ok(())
}

/// What opens the vault goes too, for a start from nothing.
///
/// Each file is tried before any failure is told, and none left behind is
/// taken for a new key: a key file still there would be loaded as one.
fn erase_keys(config: &Config, keyring: &KeyringConfig) -> Result<(), Error> {
    let ring = keyring.keyring.as_deref();
    let keys = [
        Some(config.vault.key_file.clone()),
        Some(keyring.kek_file(&config.vault)),
        ring.map(Path::to_path_buf),
    ];
    let notes = ring.into_iter().flat_map(|path| {
        let [seen, off] = crate::key_seen::kept_for(path);
        [crate::key_setup::codes_marker(path), seen, off]
    });
    let keys = still_there(keys.into_iter().flatten());
    let notes = still_there(notes);
    if !keys.is_empty() || !notes.is_empty() {
        let old = if keys.is_empty() {
            ""
        } else {
            ", and the old key is still there"
        };
        return Err(Error::Usage {
            reason: format!(
                "the reset isn't finished{old}: {}. No new key was made. Remove what's named, then run: sudo hatchling-broker reset everything --no-backup",
                [keys, notes].concat().join("; ")
            ),
        });
    }
    // A new key, for stores with nothing in them to seal.
    drop(
        FileKey::new(config.vault.key_file.clone())
            .load_or_create()
            .map_err(ring::vault_error)?,
    );
    if keyring.keyring.is_some() {
        ring::init(&config.vault, keyring)?;
    }
    Ok(())
}

/// Removes each of `files`, and says which wouldn't go and why. One that
/// was never there is gone.
fn still_there(files: impl Iterator<Item = PathBuf>) -> Vec<String> {
    files
        .filter_map(|path| match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Some(left_at(&path, &error).to_string())
            }
            _ => None,
        })
        .collect()
}

/// Whether a restart leaves a vault at `tier` locked: only one that needs
/// its owner does. One opened by its key file comes straight back.
const fn locks_at(tier: hatchling_vault::Tier) -> bool {
    !matches!(tier, hatchling_vault::Tier::File)
}

/// `lock`: the vault's key out of memory, now. For a machine left somewhere
/// it shouldn't be: a restart forgets the key, and it waits for its owner.
///
/// # Errors
///
/// Why not. A vault its key file opens is refused, not pretended locked.
pub fn run_lock(config: &Config) -> Result<(), Error> {
    must_be_root()?;
    let keyring = KeyringConfig::from_env()?;
    let tier = keyring
        .keyring
        .as_deref()
        .map(Keyring::load)
        .transpose()
        .map_err(ring::vault_error)?
        .map(|keyring| keyring.tier());
    if !tier.is_some_and(locks_at) {
        return Err(Error::Usage {
            reason: String::from(
                "this vault opens with its key file, so it would come straight back: a security key is what makes it lockable (docs/security-keys.md)",
            ),
        });
    }
    let room = crate::room_disk::here()?;
    lock_with(
        &mut service,
        &|| hold_serving(config, STILL_HOLDS_KEY).map(drop),
        &|| crate::room_disk::close(&room),
    )?;
    let _ = writeln!(
        std::io::stdout().lock(),
        "{}",
        crate::windows_setup::here(
            "Locked. The agent and its schedules are stopped, and its room disk closed, until you unlock it: sudo hatchling-broker unlock"
        )
    );
    Ok(())
}

/// A lock's steps: the service stopped, which takes the vault's key out of
/// memory, then no broker found still serving (`alone`: one started by
/// hand holds the key still, #508), then the room disk closed and
/// confirmed closed, then the service started again, waiting to be
/// unlocked. Locked only once the room disk is closed: one still open is
/// refused, saying so, and the service is started all the same, as it is
/// when a broker still serves.
///
/// # Errors
///
/// Why the service didn't stop or start, a broker still serves, or the
/// room disk is still open.
fn lock_with(
    service: &mut dyn FnMut(&str) -> Result<(), Error>,
    alone: &dyn Fn() -> Result<(), Error>,
    close: &dyn Fn() -> Result<(), String>,
) -> Result<(), Error> {
    service("stop")?;
    if let Err(error) = alone() {
        let _ = service("start");
        return Err(error);
    }
    let closed = close();
    let started = service("start");
    closed.map_err(|reason| Error::Usage {
        reason: format!(
            "the vault is locked, but the agent's room disk is still open, so a disk taken now could read it: {reason}. Close it with: sudo hatchling-broker room-disk close"
        ),
    })?;
    started
}

/// How `reset` is used.
pub const USAGE: &str =
    "usage: hatchling-broker reset <conversation | agent | everything> [--yes] [--no-backup]";

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: a script's run is tested with a reset"
)]
pub(crate) mod tests {
    use super::*;

    /// Clears `config`'s stores as `reset agent` does once the service has
    /// stopped.
    pub(crate) fn reset_agent(config: &Config) {
        clear_for(config, Level::Agent).unwrap();
    }

    struct Scratch(PathBuf);

    /// Clears `place` as this process's user.
    fn clear(place: &Place, all: bool) -> Result<(), Error> {
        clear_of(place, all, &[hatchling_sys::euid()])
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("hatchling-backup-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn place(&self, name: &str, part: Part) -> Place {
            Place {
                name: name.to_owned(),
                path: self.0.join(name),
                part,
            }
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }

        fn read(&self, relative: &str) -> Option<Vec<u8>> {
            fs::read(self.0.join(relative)).ok()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn three(scratch: &Scratch) -> Vec<Place> {
        scratch.write("conversation/chat", b"hello");
        scratch.write("conversation/.key", b"wrapped");
        scratch.write("memory/deep/note", b"remember");
        scratch.write("secrets/token", b"sealed");
        vec![
            scratch.place("conversation", Part::Conversation),
            scratch.place("memory", Part::Mind),
            scratch.place("secrets", Part::Keys),
        ]
    }

    /// Each level clears what it says, and no more; a store's key stays
    /// short of everything.
    #[test]
    fn each_level_clears_what_it_says() {
        let scratch = Scratch::new("levels");
        let places = three(&scratch);
        clear_level(&places, Level::Conversation, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("conversation/chat"), None);
        assert_eq!(scratch.read("conversation/.key").unwrap(), b"wrapped");
        assert_eq!(scratch.read("memory/deep/note").unwrap(), b"remember");
        let scratch = Scratch::new("levels-agent");
        let places = three(&scratch);
        clear_level(&places, Level::Agent, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("memory/deep/note"), None);
        assert_eq!(scratch.read("secrets/token").unwrap(), b"sealed");
        let scratch = Scratch::new("levels-all");
        let places = three(&scratch);
        clear_level(&places, Level::Everything, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("secrets/token"), None);
        assert_eq!(scratch.read("conversation/.key"), None);
    }

    #[test]
    fn a_backup_is_marked_with_when_and_only_root_reads_that() {
        let scratch = Scratch::new("backup-marked");
        let dir = scratch.0.join("backups");
        assert_eq!(backup_marked(&dir), None, "none yet");
        mark_backup(&dir).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(LAST)), 0o600);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let marked = backup_marked(&dir).unwrap();
        assert!(marked.abs_diff(now) < 60, "{marked} against {now}");
        // Marked again, it's the new one's time, and a prune leaves it be.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        fs::File::options()
            .write(true)
            .open(dir.join(LAST))
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(backup_marked(&dir), Some(1000));
        prune(&dir).unwrap();
        assert_eq!(backup_marked(&dir), Some(1000));
        mark_backup(&dir).unwrap();
        assert!(backup_marked(&dir).unwrap().abs_diff(now) < 60);
        note_last_backup(&dir);
        assert_eq!(last_backup(), backup_marked(&dir));
    }

    /// A link planted where the backups' directory goes isn't followed:
    /// what it points at keeps its mode, and nothing is marked in it.
    #[test]
    fn a_backups_directory_is_never_reached_through_a_link() {
        let scratch = Scratch::new("backup-link");
        let target = scratch.0.join("target");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        let link = scratch.0.join("backups");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(mark_backup(&link).is_err());
        let meta = fs::metadata(&target).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
        assert!(fs::read_dir(&target).unwrap().next().is_none());
    }

    /// A restore stages a backup's keyring beside the real one, as root, in
    /// a directory the keeper's user owns. A link planted there, or a stale
    /// file, is replaced; what the link pointed at isn't written, nor
    /// changed in mode, and the keyring there is what's staged.
    #[test]
    fn a_restores_keyring_never_goes_through_a_planted_link() {
        let scratch = Scratch::new("restore-link");
        let dir = scratch.0.join("ring");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.vault.key_file = dir.join("vault.key");
        drop(
            FileKey::new(config.vault.key_file.clone())
                .load_or_create()
                .unwrap(),
        );
        let keyring = KeyringConfig {
            keyring: Some(dir.join("keyring")),
            kek_file: Some(dir.join("kek")),
            ..KeyringConfig::default()
        };
        ring::init(&config.vault, &keyring).unwrap();
        let ring_bytes = fs::read(dir.join("keyring")).unwrap();
        let target = scratch.0.join("target");
        fs::write(&target, b"untouched").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        let staged = dir.join("keyring.restoring");
        let mut ask = |_: &str| Ok(Zeroizing::default());
        let open = |ask: Ask<'_>| {
            open_for_restore(&config, &keyring, &ring_bytes, ask, &mut ring::NoKeys).unwrap()
        };

        std::os::unix::fs::symlink(&target, &staged).unwrap();
        let (_, path) = open(&mut ask);
        assert_eq!(path, staged);
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "the link's target changed mode");
        let file = fs::symlink_metadata(&staged).unwrap();
        assert!(file.is_file(), "the link is still there");
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&staged).unwrap(), ring_bytes);

        // A stale file of an earlier restore goes the same way.
        fs::write(&staged, b"stale").unwrap();
        open(&mut ask);
        assert_eq!(fs::read(&staged).unwrap(), ring_bytes);
    }

    #[test]
    fn a_restart_says_what_comes_next() {
        assert!(after_restart(true).contains("sudo hatchling-broker unlock"));
        assert!(after_restart(false).contains("hatchling-host url"));
        assert!(!needs_a_person(&KeyringConfig::default()));
    }

    #[test]
    fn only_a_vault_that_needs_its_owner_can_lock() {
        use hatchling_vault::Tier;
        assert!(locks_at(Tier::HardwareKey));
        assert!(locks_at(Tier::Totp));
        assert!(!locks_at(Tier::File));
    }

    #[test]
    fn levels_and_parts_say_which_is_which() {
        for (name, level) in [
            ("conversation", Level::Conversation),
            ("agent", Level::Agent),
            ("everything", Level::Everything),
        ] {
            assert_eq!(Level::named(name), Some(level));
        }
        assert_eq!(Level::named("all"), None);
        assert_eq!(Level::Everything.confirm(), "erase everything");
        assert_eq!(Level::Agent.confirm(), "reset");
        assert!(Level::Agent.takes().contains("stay"));
        for label in ["secrets", "sites", "profiles", "credentials"] {
            assert_eq!(part_of(label), Part::Keys, "{label}");
        }
        assert_eq!(part_of("conversation"), Part::Conversation);
        assert_eq!(part_of("artifacts"), Part::Mind);
        // The files the agent handed over go with what it made.
        assert_eq!(part_of("library"), Part::Mind);
    }

    /// Brings back the backup at `file`, made with `key` and the keyring
    /// `ring`, over what `config` has now, by way of `dir`.
    fn brings_back(config: &Config, dir: &Path, key: &MasterKey, file: &Path) {
        let all = places(config).unwrap();
        let by_name: BTreeMap<&str, &Place> = all
            .iter()
            .map(|place| (place.name.as_str(), place))
            .collect();
        let mut opened = fs::File::open(file).unwrap();
        assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
        let mut reader = ArchiveReader::new(opened, key, b"ring").unwrap();
        let staging = dir.join("staging");
        fresh_staging(&staging).unwrap();
        stage(&mut reader, &by_name, &staging).unwrap();
        swap_in_for(config, &backed_up(places(config).unwrap()), &staging).unwrap();
    }

    /// `reset conversation` clears every chat, and says so (WO-078). A backup
    /// made before brings each back, as it was, for the broker to serve.
    #[test]
    fn a_reset_clears_every_side_chat_and_a_backup_brings_them_back() {
        use crate::conversation_store::side::SideChats;
        use crate::conversation_store::{ConversationStore, Resumed};
        use hatchling_core::conversation::{ChatExchange, Conversation};
        for level in [Level::Conversation, Level::Agent] {
            assert!(
                level
                    .takes()
                    .starts_with("This clears the main chat and every side chat")
            );
        }
        let (mut config, scratch, key) = crate::conversation_store::tests::kept("side-reset");
        let keys = (key, b"ring".to_vec());
        let key = &keys.0;
        config.vault.root = scratch.0.join("vault");
        fs::create_dir_all(&config.vault.root).unwrap();
        let said = |words: &str| Conversation {
            earlier: Vec::new(),
            exchanges: vec![ChatExchange {
                user: words.to_owned(),
                assistant: String::from("yes"),
            }],
        };
        let store = ConversationStore::of(&config, key).unwrap();
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let keep = |chat: Option<&str>, words: &str| {
            let of = ConversationStore::of(&config, key).unwrap();
            let of = of.in_chat(chat.map(str::to_owned));
            assert!(of.keep_if(|| true, &said(words), None, None, None).unwrap());
        };
        let chats = SideChats::at_start(&config, key, &hub);
        let (one, two) = (chats.open("One").unwrap().id, chats.open("Two").unwrap().id);
        keep(None, "in main");
        keep(Some(&one), "in one");
        keep(Some(&two), "in two");
        // What a separate chat remembers goes and comes with it (WO-082).
        let notes = scratch.0.join("notes");
        let own = || {
            let talk = &config.scheduler.conversation;
            let place = crate::memory_sealed::Place::of_chat(&notes, talk, &one);
            crate::memory_sealed::open(place, key).unwrap()
        };
        let me = hatchling_memory::MemoryPrincipal {
            peer_uid: 4242,
            session_id: "session-1".parse().unwrap(),
        };
        let user = hatchling_memory::MemoryScope::User;
        let item = "kept-1".parse().unwrap();
        let always = hatchling_memory::RetentionPolicy::Keep;
        own()
            .write(&me, &user, &item, "Its own.", &[], always, 10)
            .unwrap();
        let remembers = || own().recall(&me, &user, &item, 11).unwrap().is_some();
        let before = store.side_chats().unwrap();
        // Each chat's numbers go and come with it too (WO-081).
        let numbers = || {
            [None, Some(&one), Some(&two)].map(|chat| {
                let name =
                    chat.map_or_else(|| String::from("numbers"), |id| format!("{id}-numbers"));
                config.scheduler.conversation.join(name).exists()
            })
        };
        assert_eq!(numbers(), [true; 3]);
        let file = scratch.0.join("made.backup");
        make_backup(&config, &keys, Some(&file)).unwrap();

        clear_for(&config, Level::Conversation).unwrap();
        let kept = fs::read_dir(&config.scheduler.conversation).unwrap();
        let kept = kept.map(|entry| entry.unwrap().file_name());
        assert!(
            kept.into_iter()
                .all(|name| name.to_string_lossy().starts_with('.')),
            "something of a chat is left"
        );
        assert_eq!(store.side_chats().unwrap(), []);
        assert_eq!(SideChats::at_start(&config, key, &hub).all().len(), 0);
        assert!(!remembers());
        assert_eq!(numbers(), [false; 3]);

        brings_back(&config, &scratch.0, key, &file);
        assert_eq!(numbers(), [true; 3]);
        assert!(store.side_chats().unwrap() == before, "the list isn't back");
        let main = store.resume().unwrap();
        assert!(main == said("in main"), "the main chat isn't back");
        let served = SideChats::at_start(&config, key, &hub).all();
        assert!(remembers(), "what a chat remembers isn't back");
        for (side, (id, words)) in served.iter().zip([(&one, "in one"), (&two, "in two")]) {
            assert_eq!(side.id, *id);
            assert!(
                side.start.resumed == Resumed::Kept(said(words)),
                "a side chat isn't back"
            );
        }
        assert_eq!(served.len(), 2);
    }

    /// A file that waits for the owner's yes (#1525) goes and comes with the
    /// agent's mind, as the Library does: `reset conversation` leaves it,
    /// each reset above it clears it, and a backup brings it back whole.
    #[test]
    fn a_file_that_waits_is_kept_cleared_and_brought_back_as_the_library_is() {
        use crate::waiting_files::{Given, NewFile, Swept, WaitingFiles};
        let (mut config, scratch, key) = crate::conversation_store::tests::kept("file-waits");
        let keys = (key, b"ring".to_vec());
        let key = &keys.0;
        config.vault.root = scratch.0.join("vault");
        fs::create_dir_all(&config.vault.root).unwrap();
        config.scheduler.library = scratch.0.join("library");
        let id = format!("file-{:064x}", 7);
        let bytes = vec![b'x'; 40_000];
        let new = NewFile {
            id: &id,
            name: "key.txt",
            stem: "key.txt",
            bytes: &bytes,
            is_name_clear: true,
        };
        let waiting = || WaitingFiles::of(&config, key).unwrap();
        let never = &mut |_: &Swept| Err(String::new());
        let kept = waiting().keep(&new, 100, never, &mut |_| ());
        kept.unwrap().unwrap();
        let before = waiting().list().unwrap();
        assert_eq!(before.files.len(), 1);
        let file = scratch.0.join("made.backup");
        make_backup(&config, &keys, Some(&file)).unwrap();
        clear_for(&config, Level::Conversation).unwrap();
        assert_eq!(waiting().list().unwrap(), before);
        for level in [Level::Agent, Level::Everything] {
            clear_for(&config, level).unwrap();
            let left = fs::read_dir(&config.scheduler.library).unwrap();
            let left = left.map(|entry| entry.unwrap().file_name());
            assert!(
                left.into_iter()
                    .all(|name| !name.to_string_lossy().contains("waiting")),
                "something of the file is left"
            );
            assert!(waiting().list().unwrap().files.is_empty());
            brings_back(&config, &scratch.0, key, &file);
            assert_eq!(waiting().list().unwrap(), before);
        }
        let waiting = waiting();
        let given = waiting.give(&id).unwrap();
        assert!(matches!(given, Given::Now(giving) if giving.bytes() == bytes));
    }

    /// From where on a run that shares is given a side chat, and which records
    /// are of runs kept apart, come back with a backup (WO-082): no more is
    /// given for it.
    #[test]
    fn a_backup_brings_back_from_where_on_a_chat_is_given() {
        use crate::conversation_store::ConversationStore;
        use hatchling_core::conversation::{ChatExchange, Conversation};
        let (mut config, scratch, key) = crate::conversation_store::tests::kept("side-given-back");
        let keys = (key, b"ring".to_vec());
        let key = &keys.0;
        config.vault.root = scratch.0.join("vault");
        fs::create_dir_all(&config.vault.root).unwrap();
        let hub = hatchling_channel::LocalHub::new(hatchling_channel::OutputGate::disabled());
        let chats = crate::conversation_store::side::SideChats::at_start(&config, key, &hub);
        let id = chats.open("One").unwrap().id;
        let chat = || {
            let of = ConversationStore::of(&config, key).unwrap();
            of.in_chat(Some(id.clone()))
        };
        let says = |words: &str| ChatExchange {
            user: words.to_owned(),
            assistant: String::from("yes"),
        };
        let mut talk = Conversation::default();
        for words in ["while separate", "since"] {
            talk.exchanges.push(says(words));
            let kept = chat().keep_if(|| true, &talk, None, None, None);
            assert!(kept.unwrap());
            if words == "while separate" {
                assert_eq!(chat().start_afresh(), Ok(true));
            }
        }
        let mut record = hatchling_core::run_record::RunRecord::new("run-000000000000000000000001");
        record.apart = true;
        let carried = chat().carry_if(|| true, &[record], false, false);
        assert!(carried.unwrap());
        let given = || {
            let given = chat().given().of(talk.clone()).exchanges;
            let records = chat().carried().unwrap().records;
            let apart: Vec<bool> = records.iter().map(|record| record.apart).collect();
            (given, apart)
        };
        let before = given();
        assert_eq!(before, (vec![says("since")], vec![true]));
        let file = scratch.0.join("made.backup");
        make_backup(&config, &keys, Some(&file)).unwrap();
        clear_for(&config, Level::Conversation).unwrap();
        assert!(given() != before, "nothing was cleared");
        brings_back(&config, &scratch.0, key, &file);
        assert!(given() == before, "it's given something else");
        // So do its numbers: with its index lost, they go on past them, and
        // nothing that was said is given (WO-081).
        let index = config.scheduler.conversation.join(format!("{id}-index"));
        fs::remove_file(index).unwrap();
        assert!(chat().next_number().unwrap() >= 2);
        assert_eq!(given().0, []);
    }

    /// A backup brought back over changes gives the state it was taken of,
    /// and a file added since goes.
    #[test]
    fn a_backup_brings_back_what_it_took() {
        let scratch = Scratch::new("round");
        let places = three(&scratch);
        let key = MasterKey::generate().unwrap();
        let file = scratch.0.join("hatchling.backup");
        assert_eq!(write_backup(&places, &key, b"ring", &file).unwrap(), 4);
        assert!(!scratch.0.join("hatchling.partial").exists());
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        clear_level(&places, Level::Agent, &[hatchling_sys::euid()]).unwrap();
        scratch.write("memory/newer", b"added since");

        let mut opened = fs::File::open(&file).unwrap();
        assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
        let mut reader = ArchiveReader::new(opened, &key, b"ring").unwrap();
        let by_name: BTreeMap<&str, &Place> = places
            .iter()
            .map(|place| (place.name.as_str(), place))
            .collect();
        let staging = scratch.0.join("staging");
        fresh_staging(&staging).unwrap();
        assert_eq!(stage(&mut reader, &by_name, &staging).unwrap(), 4);
        swap_in(&places, &staging, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("conversation/chat").unwrap(), b"hello");
        assert_eq!(scratch.read("conversation/.key").unwrap(), b"wrapped");
        assert_eq!(scratch.read("memory/deep/note").unwrap(), b"remember");
        assert_eq!(scratch.read("memory/newer"), None);
    }

    /// WO-081: a backup brings what the owner said back to a new install,
    /// readable with the key it brings; and each level of reset leaves none
    /// of it.
    #[test]
    fn what_the_owner_said_is_backed_up_and_reset() {
        let owner = crate::said::tests::Owner::new("backup");
        let text = "The car is a Fiat.";
        owner.sends("a", text);
        let place = |path: &Path| Place {
            name: String::from("conversation"),
            path: path.to_owned(),
            part: Part::Conversation,
        };
        let from = [place(&owner.config.scheduler.conversation)];
        let scratch = Scratch::new("said");
        let file = scratch.0.join("hatchling.backup");
        write_backup(&from, &owner.key, b"ring", &file).unwrap();
        let mut opened = fs::File::open(&file).unwrap();
        archive_keyring(&mut opened).unwrap();
        let mut reader = ArchiveReader::new(opened, &owner.key, b"ring").unwrap();
        let anew = crate::said::tests::Owner::new("restored");
        let to = [place(&anew.config.scheduler.conversation)];
        let by_name: BTreeMap<&str, &Place> = to
            .iter()
            .map(|place| (place.name.as_str(), place))
            .collect();
        let staging = scratch.0.join("staging");
        fresh_staging(&staging).unwrap();
        stage(&mut reader, &by_name, &staging).unwrap();
        swap_in(&to, &staging, &[hatchling_sys::euid()]).unwrap();
        let kept = |config: &Config| {
            let said = crate::conversation_store::said::Said::of(config, &owner.key).unwrap();
            said.read().unwrap().messages
        };
        let back = kept(&anew.config);
        assert!(matches!(back.as_slice(), [one] if one.text == text));
        for level in [Level::Conversation, Level::Agent, Level::Everything] {
            owner.sends("b", text);
            assert!(!kept(&owner.config).is_empty());
            clear_level(&from, level, &[hatchling_sys::euid()]).unwrap();
            assert!(kept(&owner.config).is_empty());
        }
    }

    /// The mode of the directory at `relative` in `scratch`.
    fn dir_mode(scratch: &Scratch, relative: &str) -> u32 {
        fs::metadata(scratch.0.join(relative))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    /// WO-060: a backup made of a broker's state holds its conversation,
    /// and leaves its runs' traces and its schedules' notes out. A restore clears
    /// both, and puts none back.
    #[test]
    fn a_backup_made_holds_the_conversation_and_not_the_traces_or_notes() {
        let scratch = Scratch::new("made");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.scheduler.conversation = scratch.0.join("conversation");
        config.scheduler.trace = scratch.0.join("schedules.trace");
        config.scheduler.notes = scratch.0.join("schedules.notes");
        scratch.write("vault/secret", b"sealed");
        scratch.write("conversation/chat", b"hello");
        scratch.write("schedules.trace/run", b"a trace");
        scratch.write("schedules.notes/note", b"a note");
        let keys = (MasterKey::generate().unwrap(), b"ring".to_vec());
        let file = scratch.0.join("made.backup");
        assert_eq!(make_backup(&config, &keys, Some(&file)).unwrap(), file);
        let all = places(&config).unwrap();
        for store in ["trace", "notes"] {
            assert!(all.iter().any(|place| place.name == store), "{store}");
        }
        let by_name: BTreeMap<&str, &Place> = all
            .iter()
            .map(|place| (place.name.as_str(), place))
            .collect();
        let mut opened = fs::File::open(&file).unwrap();
        assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
        let mut reader = ArchiveReader::new(opened, &keys.0, b"ring").unwrap();
        let staging = scratch.0.join("staging");
        fresh_staging(&staging).unwrap();
        stage(&mut reader, &by_name, &staging).unwrap();
        assert_eq!(
            fs::read(staging.join("conversation/chat")).unwrap(),
            b"hello"
        );
        assert!(!staging.join("trace").exists(), "the traces were left out");
        assert!(!staging.join("notes").exists(), "the notes were left out");
        // What came since goes with what was there as it was made.
        scratch.write("schedules.notes/later", b"a note");
        let mut opened = fs::File::open(&file).unwrap();
        archive_keyring(&mut opened).unwrap();
        let mut reader = ArchiveReader::new(opened, &keys.0, b"ring").unwrap();
        let _ = put_back(&config, &all, &staging, (&mut reader, &keys.0), || Ok(())).unwrap();
        assert_eq!(scratch.read("conversation/chat").unwrap(), b"hello");
        for gone in [
            "schedules.trace/run",
            "schedules.notes/note",
            "schedules.notes/later",
        ] {
            assert!(scratch.read(gone).is_none(), "{gone} is still there");
        }
    }

    /// Each reset clears the notes of where schedules' runs got to, and the one
    /// of the conversation leaves the schedules, and says what it takes.
    #[test]
    fn each_reset_clears_the_schedules_notes() {
        for level in [Level::Conversation, Level::Agent, Level::Everything] {
            let scratch = Scratch::new("reset-notes");
            let mut config = crate::api_auth::tests::owner_config(None);
            config.vault.root = scratch.0.join("vault");
            config.scheduler.root = scratch.0.join("schedules");
            config.scheduler.notes = scratch.0.join("schedules.notes");
            scratch.write("schedules/schedule", b"kept");
            scratch.write("schedules.notes/note", b"a note");
            clear_for(&config, level).unwrap();
            assert!(scratch.read("schedules.notes/note").is_none(), "{level:?}");
            let stays = level == Level::Conversation;
            assert_eq!(scratch.read("schedules/schedule").is_some(), stays);
            assert_eq!(level.takes().contains("your schedules' runs got to"), stays);
        }
    }

    /// WO-060: a backup holds every place but the runs' traces, which a
    /// reset at any level clears, as it clears the conversation.
    #[test]
    fn a_backup_leaves_out_the_traces_that_every_reset_clears() {
        let scratch = crate::api_auth::tests::scratch("backup-trace");
        let places = assemble(
            vec![
                (
                    hatchling_vault::Store::CONVERSATION,
                    scratch.0.join("conversation"),
                ),
                (
                    hatchling_vault::Store::TRACE,
                    scratch.0.join("schedules.trace"),
                ),
                (hatchling_vault::Store::SPACES, scratch.0.join("spaces")),
            ],
            Vec::new(),
        )
        .unwrap();
        let names = |places: &[Place]| {
            places
                .iter()
                .map(|place| place.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&places), ["conversation", "trace", "spaces"]);
        assert_eq!(names(&backed_up(places)), ["conversation", "spaces"]);
        assert_eq!(part_of("trace"), Part::Conversation);
        assert_eq!(part_of("conversation"), Part::Conversation);
        assert_eq!(part_of("spaces"), Part::Mind);
    }

    /// Memory's and goals' sealed stores, and the conversation's: as a
    /// broker configured with all three keeps them.
    fn sealed_places(scratch: &Scratch) -> Vec<Place> {
        let stores = vec![
            (
                hatchling_vault::Store::CONVERSATION,
                scratch.0.join("conversation"),
            ),
            (
                hatchling_vault::Store::MEMORY,
                scratch.0.join("memory/sealed"),
            ),
            (
                hatchling_vault::Store::GOALS,
                scratch.0.join("goals/sealed"),
            ),
            (hatchling_vault::Store::SPACES, scratch.0.join("spaces")),
        ];
        let state = vec![scratch.0.join("memory"), scratch.0.join("goals")];
        assemble(stores, state).unwrap()
    }

    /// Memory's and goals' sealed stores, inside their roots, are carried
    /// by their roots: a backup holds them once, and a restore brings them
    /// back where they were (WO-047).
    #[test]
    fn a_store_inside_a_state_directory_comes_back_with_it() {
        let scratch = Scratch::new("store-inside");
        scratch.write("memory/sealed/hitem", b"sealed item");
        scratch.write("memory/sessions/s1", b"context");
        scratch.write("goals/sealed/hgoal", b"sealed goal");
        scratch.write("spaces/hteam", b"sealed space");
        let places = sealed_places(&scratch);
        let names: Vec<&str> = places.iter().map(|place| place.name.as_str()).collect();
        assert_eq!(names, ["conversation", "spaces", "memory", "goals"]);
        back_and_forth(&scratch, &places);
        assert_eq!(scratch.read("memory/sealed/hitem").unwrap(), b"sealed item");
        assert_eq!(scratch.read("memory/sessions/s1").unwrap(), b"context");
        assert_eq!(scratch.read("goals/sealed/hgoal").unwrap(), b"sealed goal");
        assert_eq!(scratch.read("spaces/hteam").unwrap(), b"sealed space");
        assert!(scratch.read("memory/sealed/sealed/hitem").is_none());
    }

    /// `reset conversation` keeps memory and goals, sealed stores and all;
    /// `reset agent` clears them (WO-047).
    #[test]
    fn memory_and_goals_go_with_the_agent_and_stay_with_the_conversation() {
        let scratch = Scratch::new("reset-sealed");
        scratch.write("conversation/hchat", b"hello");
        scratch.write("memory/sealed/hitem", b"sealed item");
        scratch.write("goals/sealed/hgoal", b"sealed goal");
        let places = sealed_places(&scratch);
        clear_level(&places, Level::Conversation, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("conversation/hchat"), None);
        assert_eq!(scratch.read("memory/sealed/hitem").unwrap(), b"sealed item");
        assert_eq!(scratch.read("goals/sealed/hgoal").unwrap(), b"sealed goal");
        clear_level(&places, Level::Agent, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("memory/sealed/hitem"), None);
        assert_eq!(scratch.read("goals/sealed/hgoal"), None);
    }

    /// A 0.9.0 backup holds memory and goals as plaintext, under the names
    /// of their roots: restored, it's in the roots, and the broker's next
    /// start moves it into the sealed stores (WO-047).
    #[test]
    fn a_backup_from_before_the_seal_restores_and_is_sealed_at_the_start() {
        use std::str::FromStr as _;

        let scratch = Scratch::new("restore-0-9");
        let me = hatchling_memory::MemoryPrincipal {
            peer_uid: 4242,
            session_id: hatchling_memory::SessionId::from_str("session-1").unwrap(),
        };
        hatchling_memory::MemoryStore::open(&scratch.0.join("memory"))
            .unwrap()
            .write(
                &me,
                &hatchling_memory::MemoryScope::User,
                &"m-1".parse().unwrap(),
                "a lapis-blue kayak",
                &[],
                hatchling_memory::RetentionPolicy::Keep,
                5,
            )
            .unwrap();
        let goals = hatchling_goals::GoalsStore::open(&scratch.0.join("goals")).unwrap();
        goals
            .create_goal(&me, "paddle the lapis-blue kayak", "", 5)
            .unwrap();
        goals
            .append_tracking(&me, &"user".parse().unwrap(), "paddled 5 km", 6)
            .unwrap();
        // The backup 0.9.0 made: its roots, plaintext, by their names.
        let places = sealed_places(&scratch);
        back_and_forth(&scratch, &places);
        assert!(scratch.0.join("memory/user/4242").is_dir());
        assert!(scratch.0.join("goals/tracking/4242").is_dir());
        let key = MasterKey::generate().unwrap();
        let memory = crate::memory_sealed::migrate(&scratch.0.join("memory"), &key).unwrap();
        let moved = crate::goals_sealed::migrate(&scratch.0.join("goals"), &key).unwrap();
        assert_eq!((memory.moved, moved.goals, moved.entries), (1, 1, 1));
        assert!(!scratch.0.join("memory/user").exists());
        assert!(!scratch.0.join("goals/tracking").exists());
    }

    /// The scripts of a backup are stopped in what's staged, before any of it
    /// is put in place: its owner may have removed one since. Each is a yes
    /// of theirs, so they're told, and an install with none hears nothing.
    #[test]
    fn a_backups_scripts_come_back_stopped() {
        use hatchling_scheduler::Store as _;
        let scratch = Scratch::new("restore-scripts");
        let root = scratch.0.join("schedules");
        let places = [scratch.place("schedules", Part::Mind)];
        let key = MasterKey::generate().unwrap();
        let staged = scratch.0.join("staged");
        let none = stop_scripts(&root, &places, &staged, &key).unwrap();
        assert_eq!(none, None, "a backup with no schedules has something");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.channels = vec![String::from("local")];
        config.scheduler.root.clone_from(&root);
        let when = hatchling_core::ScheduleSpec::Cron {
            expr: String::from("0 * * * *"),
            tz: String::from("UTC"),
        };
        for (n, told) in [(1, "One script"), (2, "2 scripts")] {
            let path = format!("/workspace/{n}.py");
            let script =
                crate::approved_script::ProposedScript::read(&path, b"print(1)\n".to_vec());
            let now = hatchling_scheduler::Timestamp::from_second(1_790_000_000).unwrap();
            let made = crate::schedule_ops::script::create(
                (&config, &key),
                &when,
                ("Rain", None),
                &script.unwrap(),
                now,
            );
            assert!(matches!(
                made,
                hatchling_core::ScheduleResult::Created { .. }
            ));
            // What's staged is a copy, under the name of its place.
            let _ = fs::remove_dir_all(&staged);
            store_dirs(&staged.join("schedules")).unwrap();
            for entry in fs::read_dir(&root).unwrap() {
                let entry = entry.unwrap();
                fs::copy(
                    entry.path(),
                    staged.join("schedules").join(entry.file_name()),
                )
                .unwrap();
            }
            let said = stop_scripts(&root, &places, &staged, &key)
                .unwrap()
                .unwrap();
            assert!(said.starts_with(told), "they aren't told how many");
            let staged_store = staged.join("schedules");
            let back = crate::SealedScheduleStore::new(&staged_store, &key);
            let back = back.load().unwrap();
            let named = back.iter().all(|back| back.called() == "Rain");
            assert!(named, "one came back without its name");
            let due = |root: &Path| {
                let store = crate::SealedScheduleStore::new(root, &key);
                let kept = store.load().unwrap();
                kept.iter().filter(|kept| kept.due().is_some()).count()
            };
            assert_eq!(due(&staged_store), 0, "one of them would run");
            assert_eq!(due(&root), n, "the store in place was changed");
        }
    }

    /// A restore, from the backup's file to the store in place: the script
    /// that the owner took off the schedule since is there again, and it's
    /// stopped by the time it is. What stops the restore before the swap
    /// leaves the store as it was.
    #[test]
    fn a_restore_puts_no_script_in_place_that_would_run() {
        use hatchling_scheduler::Store as _;
        let scratch = Scratch::new("restore-stops");
        let places = [scratch.place("schedules", Part::Mind)];
        let key = MasterKey::generate().unwrap();
        let mut config = crate::api_auth::tests::owner_config(None);
        config.channels = vec![String::from("local")];
        config.scheduler.root = scratch.0.join("schedules");
        let when = hatchling_core::ScheduleSpec::Cron {
            expr: String::from("0 * * * *"),
            tz: String::from("UTC"),
        };
        let script = crate::approved_script::ProposedScript::read(
            "/workspace/rain.py",
            b"print(1)\n".to_vec(),
        );
        let made = crate::schedule_ops::script::create(
            (&config, &key),
            &when,
            ("Rain", None),
            &script.unwrap(),
            hatchling_scheduler::Timestamp::from_second(1_790_000_000).unwrap(),
        );
        let hatchling_core::ScheduleResult::Created { id } = made else {
            unreachable!("the schedule wasn't made")
        };
        let kept = || {
            let store = crate::SealedScheduleStore::new(&config.scheduler.root, &key);
            let kept = store.load().unwrap();
            let due = kept.iter().filter(|kept| kept.due().is_some()).count();
            (kept.len(), due)
        };
        assert_eq!(kept(), (1, 1), "it isn't due before the backup");
        let file = scratch.0.join("hatchling.backup");
        write_backup(&places, &key, b"ring", &file).unwrap();
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, &key);
        assert!(store.remove(&id).unwrap());

        let restore = |close: &dyn Fn() -> Result<(), Error>| {
            let mut opened = fs::File::open(&file).unwrap();
            assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
            let mut reader = ArchiveReader::new(opened, &key, b"ring").unwrap();
            let staging = scratch.0.join("staging");
            put_back(&config, &places, &staging, (&mut reader, &key), close)
        };
        let refused = restore(&|| Err(ring::stopped()));
        assert!(refused.is_err(), "it went on");
        assert_eq!(kept(), (0, 0), "the store in place was changed");
        let (_, told) = restore(&|| {
            assert_eq!(kept(), (0, 0), "it's in place before the room is closed");
            Ok(())
        })
        .unwrap();
        assert_eq!(kept(), (1, 0), "it isn't back, or it would run");
        let told = told.iter().any(|told| told.starts_with("One script"));
        assert!(told, "nobody is told");
    }

    /// One backup with both: a deletion of all the owner said that had stopped
    /// half-way (WO-081), and a script on their schedule (WO-079). Restored,
    /// no run is given what was to go, the script is stopped, and deleting it
    /// all again takes nothing off the schedule.
    #[test]
    fn a_half_way_deletion_and_a_script_come_back_beside_each_other() {
        use hatchling_core::ui::{SaidOp, SaidResult};
        use hatchling_scheduler::Store as _;
        let mut owner = crate::said::tests::Owner::new("beside");
        owner.config.channels = vec![String::from("local")];
        let (config, key) = (&owner.config, &owner.key);
        let place = |name: &str, path: &Path, part: Part| Place {
            name: String::from(name),
            path: path.to_owned(),
            part,
        };
        let places = [
            place(
                "conversation",
                &config.scheduler.conversation,
                Part::Conversation,
            ),
            place("schedules", &config.scheduler.root, Part::Mind),
        ];
        owner.sends("a", "The car is a Fiat.");
        // Every message there is was to go.
        owner.plants("said-going", b"{}");
        let when = hatchling_core::ScheduleSpec::Cron {
            expr: String::from("0 * * * *"),
            tz: String::from("UTC"),
        };
        let script = crate::approved_script::ProposedScript::read(
            "/workspace/rain.py",
            b"print(1)\n".to_vec(),
        );
        let now = hatchling_scheduler::Timestamp::from_second(1_790_000_000).unwrap();
        let script = script.unwrap();
        let made =
            crate::schedule_ops::script::create((config, key), &when, ("Rain", None), &script, now);
        let hatchling_core::ScheduleResult::Created { id } = made else {
            unreachable!("the schedule wasn't made")
        };
        let scratch = Scratch::new("beside");
        let file = scratch.0.join("hatchling.backup");
        write_backup(&places, key, b"ring", &file).unwrap();

        // Since then all of it went, from both.
        let deletes = || crate::said_ops::handle(config, key, &SaidOp::ForgetAll);
        assert!(deletes() == SaidResult::Forgotten, "it isn't deleted");
        let schedules = crate::SealedScheduleStore::new(&config.scheduler.root, key);
        assert!(schedules.remove(&id).unwrap());
        let mut opened = fs::File::open(&file).unwrap();
        archive_keyring(&mut opened).unwrap();
        let mut reader = ArchiveReader::new(opened, key, b"ring").unwrap();
        let staging = scratch.0.join("staging");
        let _ = put_back(config, &places, &staging, (&mut reader, key), || Ok(())).unwrap();

        // How many messages there are, and how many of them a run may be
        // given; and the scripts, and how many of those would run.
        let messages = || {
            let store = crate::conversation_store::said::Said::of(config, key).unwrap();
            let there = store.read().unwrap().messages;
            (there.len(), store.still_wanted(there).unwrap().len())
        };
        let scripts = || {
            let there = schedules.load().unwrap();
            let due = there.iter().filter(|there| there.due().is_some()).count();
            (there.len(), due)
        };
        assert_eq!(messages(), (1, 0), "a run is given what was to go");
        assert_eq!(scripts(), (1, 0), "it isn't back, or it would run");
        assert!(deletes() == SaidResult::Forgotten, "it can't be deleted");
        assert_eq!(messages(), (0, 0), "some is left");
        assert_eq!(scripts(), (1, 0), "the schedule lost something by it");
    }

    /// Two places under one name are refused: a restore would put what's
    /// under it in one of them only.
    #[test]
    fn two_places_with_one_name_are_refused() {
        let scratch = Scratch::new("one-name");
        let stores = vec![(hatchling_vault::Store::MEMORY, scratch.0.join("elsewhere"))];
        let refused = assemble(stores, vec![scratch.0.join("memory")]).unwrap_err();
        assert!(refused.to_string().contains("memory"), "{refused}");
    }

    /// Takes a backup of `places`, clears them, and brings it back.
    fn back_and_forth(scratch: &Scratch, places: &[Place]) {
        let key = MasterKey::generate().unwrap();
        let file = scratch.0.join("hatchling.backup");
        write_backup(places, &key, b"ring", &file).unwrap();
        clear_level(places, Level::Everything, &[hatchling_sys::euid()]).unwrap();
        let mut opened = fs::File::open(&file).unwrap();
        assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
        let mut reader = ArchiveReader::new(opened, &key, b"ring").unwrap();
        let by_name: BTreeMap<&str, &Place> = places
            .iter()
            .map(|place| (place.name.as_str(), place))
            .collect();
        let staging = scratch.0.join("staging");
        fresh_staging(&staging).unwrap();
        stage(&mut reader, &by_name, &staging).unwrap();
        swap_in(places, &staging, &[hatchling_sys::euid()]).unwrap();
    }

    /// A store brought back is one its reader takes: each directory in it
    /// is its owner's alone, as the store made it. A reader refuses any
    /// other mode and repairs nothing, so a restore that left the mode a
    /// new directory gets left what it restored unread.
    #[test]
    fn a_restored_store_is_one_its_reader_takes() {
        let scratch = Scratch::new("restored-modes");
        let me = hatchling_sys::euid();
        let root = scratch.0.join("memory");
        let made =
            hatchling_memory::owner_dir::ensure_chain(&scratch.0, &["memory", "user", "985"], me)
                .unwrap();
        fs::write(made.join("note"), b"remember").unwrap();
        let places = [scratch.place("memory", Part::Mind)];
        let read = || hatchling_memory::owner_dir::existing_chain(&root, &["user", "985"], me);
        assert_eq!(read().unwrap(), Some(made.clone()), "before the backup");

        back_and_forth(&scratch, &places);
        assert_eq!(scratch.read("memory/user/985/note").unwrap(), b"remember");
        assert_eq!(dir_mode(&scratch, "memory/user"), 0o700);
        assert_eq!(dir_mode(&scratch, "memory/user/985"), 0o700);
        assert_eq!(read().unwrap(), Some(made), "after the restore");
    }

    /// A store that isn't there when its backup comes back is made as a
    /// store is, too.
    #[test]
    fn a_restore_makes_a_missing_store_private() {
        let scratch = Scratch::new("restored-missing");
        scratch.write("memory/deep/note", b"remember");
        let places = [scratch.place("memory", Part::Mind)];
        let key = MasterKey::generate().unwrap();
        let file = scratch.0.join("hatchling.backup");
        write_backup(&places, &key, b"ring", &file).unwrap();
        fs::remove_dir_all(scratch.0.join("memory")).unwrap();

        let mut opened = fs::File::open(&file).unwrap();
        assert_eq!(archive_keyring(&mut opened).unwrap(), b"ring");
        let mut reader = ArchiveReader::new(opened, &key, b"ring").unwrap();
        let by_name: BTreeMap<&str, &Place> = places
            .iter()
            .map(|place| (place.name.as_str(), place))
            .collect();
        let staging = scratch.0.join("staging");
        fresh_staging(&staging).unwrap();
        stage(&mut reader, &by_name, &staging).unwrap();
        swap_in(&places, &staging, &[hatchling_sys::euid()]).unwrap();
        assert_eq!(scratch.read("memory/deep/note").unwrap(), b"remember");
        assert_eq!(dir_mode(&scratch, "memory"), 0o700);
        assert_eq!(dir_mode(&scratch, "memory/deep"), 0o700);
    }

    /// A staged file goes over a file of the owner's or where there's none,
    /// and never over anything else: a directory of its name isn't put over,
    /// nor another account's file, and both are left for the clear.
    #[test]
    fn a_file_is_only_put_over_a_file() {
        let scratch = Scratch::new("put-over");
        let me = hatchling_sys::euid();
        for name in ["over", "new", "blocked"] {
            scratch.write(&format!("staged/{name}"), b"back");
        }
        scratch.write("place/over", b"today");
        fs::create_dir(scratch.0.join("place/blocked")).unwrap();

        let put = put_over(&scratch.0.join("place"), &scratch.0.join("staged"), &[me]).unwrap();
        assert_eq!(put, ["new", "over"].map(OsString::from).into());
        assert_eq!(scratch.read("place/over").unwrap(), b"back");
        assert_eq!(scratch.read("place/new").unwrap(), b"back");
        assert!(scratch.0.join("place/blocked").is_dir());
        assert_eq!(scratch.read("staged/blocked").unwrap(), b"back");

        scratch.write("staged/over", b"again");
        let others = [me.wrapping_add(1)];
        let put = put_over(&scratch.0.join("place"), &scratch.0.join("staged"), &others).unwrap();
        assert!(put.is_empty());
        assert_eq!(scratch.read("place/over").unwrap(), b"back");
    }

    /// A store that's one file goes when the backup has none of it, as what's
    /// in a store's directory does.
    #[test]
    fn a_file_the_backup_lacks_is_cleared() {
        let scratch = Scratch::new("one-file");
        scratch.write("limits", b"today");
        let staging = scratch.0.join("staging");
        fs::create_dir(&staging).unwrap();
        let places = [scratch.place("limits", Part::Keys)];
        swap_in(&places, &staging, &[hatchling_sys::euid()]).unwrap();
        assert!(!scratch.0.join("limits").exists());
    }

    /// A backup of something this install doesn't keep changes nothing.
    #[test]
    fn a_backup_from_elsewhere_changes_nothing() {
        let scratch = Scratch::new("elsewhere");
        let places = three(&scratch);
        let key = MasterKey::generate().unwrap();
        let file = scratch.0.join("h.backup");
        write_backup(&places, &key, b"", &file).unwrap();
        let mut opened = fs::File::open(&file).unwrap();
        archive_keyring(&mut opened).unwrap();
        let mut reader = ArchiveReader::new(opened, &key, b"").unwrap();
        let only = places.first().unwrap();
        let by_name: BTreeMap<&str, &Place> = BTreeMap::from([("other", only)]);
        let staging = scratch.0.join("staging");
        let refused = stage(&mut reader, &by_name, &staging).unwrap_err();
        assert!(refused.to_string().contains("doesn't keep"), "{refused}");
        assert_eq!(scratch.read("memory/deep/note").unwrap(), b"remember");
    }

    /// Links aren't followed in, and a file that's a place is taken.
    #[test]
    fn links_are_left_out() {
        let scratch = Scratch::new("links");
        scratch.write("outside/secret", b"not ours");
        scratch.write("memory/note", b"ours");
        scratch.write("activity", b"log");
        std::os::unix::fs::symlink(scratch.0.join("outside"), scratch.0.join("memory/link"))
            .unwrap();
        let mut found = Vec::new();
        files_in(&scratch.0.join("memory"), "memory", &mut found).unwrap();
        files_in(&scratch.0.join("activity"), "activity", &mut found).unwrap();
        files_in(&scratch.0.join("absent"), "absent", &mut found).unwrap();
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["memory/note", "activity"]);
    }

    /// Only the oldest backups of Hatchling's own go.
    #[test]
    fn the_newest_backups_stay() {
        let scratch = Scratch::new("prune");
        for seconds in 1..=7 {
            scratch.write(&backup_name(seconds), b"x");
        }
        scratch.write("my-notes.txt", b"mine");
        prune(&scratch.0).unwrap();
        assert_eq!(scratch.read(&backup_name(1)), None);
        assert_eq!(scratch.read(&backup_name(2)), None);
        assert!(scratch.read(&backup_name(3)).is_some());
        assert!(scratch.read("my-notes.txt").is_some());
        assert_eq!(backup_name(9).len(), backup_name(10_000).len());
    }

    /// Named as the oldest backups, a link and a directory aren't backups:
    /// neither counts, neither goes, and what the link points at stays.
    #[test]
    fn only_files_are_pruned() {
        let scratch = Scratch::new("prune-kind");
        let backups = scratch.0.join("backups");
        fs::create_dir(&backups).unwrap();
        let target = scratch.0.join("mine");
        fs::write(&target, b"mine").unwrap();
        let link = backups.join(backup_name(1));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let sub = backups.join(backup_name(2));
        fs::create_dir(&sub).unwrap();
        let file = |seconds| backups.join(backup_name(seconds));
        for seconds in 3..=8 {
            fs::write(file(seconds), b"x").unwrap();
        }
        prune(&backups).unwrap();
        assert!(fs::symlink_metadata(&link).is_ok(), "the link went");
        assert!(sub.is_dir(), "the directory went");
        assert_eq!(fs::read(&target).unwrap(), b"mine");
        assert!(!file(3).exists(), "six files, so the oldest of them goes");
        assert!(file(4).exists());
        // Past the listing, the delete itself looks again.
        assert!(drop_backup(&link).is_err());
        assert!(fs::symlink_metadata(&link).is_ok(), "the link went");
        assert!(drop_backup(&sub).is_err());
        assert!(sub.is_dir(), "the directory went");
        drop_backup(&file(4)).unwrap();
        assert!(!file(4).exists());
    }

    /// A place that's a link isn't cleared, and neither is what it points
    /// at. One that's a file is, and a link in a place goes itself.
    #[test]
    fn clearing_follows_no_link() {
        let scratch = Scratch::new("clear-link");
        scratch.write("outside/note", b"not ours");
        let outside = scratch.0.join("outside");
        std::os::unix::fs::symlink(&outside, scratch.0.join("linked")).unwrap();
        let place = scratch.place("linked", Part::Mind);
        assert!(clear(&place, true).is_err());
        assert!(fs::symlink_metadata(&place.path).is_ok(), "the link went");
        assert_eq!(scratch.read("outside/note").unwrap(), b"not ours");

        scratch.write("activity", b"log");
        clear(&scratch.place("activity", Part::Mind), true).unwrap();
        assert_eq!(scratch.read("activity"), None);

        scratch.write("memory/note", b"ours");
        std::os::unix::fs::symlink(&outside, scratch.0.join("memory/link")).unwrap();
        clear(&scratch.place("memory", Part::Mind), true).unwrap();
        assert!(fs::symlink_metadata(scratch.0.join("memory/link")).is_err());
        assert_eq!(scratch.read("memory/note"), None);
        assert_eq!(scratch.read("outside/note").unwrap(), b"not ours");
    }

    /// Root clears a store a service user owns, and nobody else's: what
    /// isn't an owner's stops the clear and stays, a file, a directory or
    /// a place that's a file; and a tree named as an owner's that isn't
    /// goes no further for being named.
    #[test]
    fn clearing_takes_only_what_its_owners_own() {
        let me = hatchling_sys::euid();
        let stranger = [me.wrapping_add(1)];
        let scratch = Scratch::new("clear-owner");
        scratch.write("memory/note", b"ours");
        let memory = scratch.place("memory", Part::Mind);
        assert!(clear_of(&memory, true, &stranger).is_err());
        assert_eq!(scratch.read("memory/note").unwrap(), b"ours");
        scratch.write("files/deep/note", b"ours");
        let files = scratch.place("files", Part::Mind);
        let refused = clear_of(&files, true, &stranger).unwrap_err();
        assert!(
            refused.to_string().contains("isn't Hatchling's"),
            "{refused}"
        );
        assert_eq!(scratch.read("files/deep/note").unwrap(), b"ours");
        scratch.write("activity", b"log");
        let activity = scratch.place("activity", Part::Mind);
        assert!(clear_of(&activity, true, &stranger).is_err());
        assert_eq!(scratch.read("activity").unwrap(), b"log");
        // The owners' look isn't the tree's own check, which stands alone.
        let tree = scratch.0.join("files/deep");
        assert!(clear_tree(&tree, stranger[0], &stranger).is_err());
        assert_eq!(scratch.read("files/deep/note").unwrap(), b"ours");
        // With its owner named, all of it goes, whoever else is.
        clear_of(&files, true, &[stranger[0], me]).unwrap();
        clear_of(&memory, true, &[stranger[0], me]).unwrap();
        clear_of(&activity, true, &[stranger[0], me]).unwrap();
        assert_eq!(scratch.read("files/deep/note"), None);
        assert_eq!(scratch.read("memory/note"), None);
        assert_eq!(scratch.read("activity"), None);
    }

    /// A crash leaves a run's tree owned by the cell's user. Taken as this
    /// process's uid, a stranger standing for Hatchling's own users: a clear
    /// takes it for the agent's uid, or anywhere in the cell's range, first
    /// and last. Anything else stops the clear, names what stopped it, and
    /// leaves it, a uid either side of the range included. A cell that can't
    /// be told adds nothing, and an empty range nothing.
    #[test]
    fn a_clear_takes_the_cells_leftovers_and_nothing_else() {
        let me = hatchling_sys::euid();
        let own = vec![me.wrapping_add(1)];
        let other = me.wrapping_add(2);
        let cell = |first: u32, count: u32| Some(CellIdentity::direct(first, count));
        let scratch = Scratch::new("clear-cell");
        let left = |scratch: &Scratch| {
            scratch.write("memory/run-1/spec", b"left by a crash");
            scratch.write("files/note", b"left by a crash");
            [
                scratch.place("memory", Part::Mind),
                scratch.place("files", Part::Mind),
            ]
        };
        let places = left(&scratch);
        for stops in [
            with_cells(own.clone(), other, None),
            with_cells(own.clone(), other, cell(me.wrapping_add(1), 3)),
            with_cells(own.clone(), other, cell(me.wrapping_sub(3), 3)),
            with_cells(own.clone(), other, cell(me, 0)),
        ] {
            for (place, named) in places.iter().zip(["memory/run-1", "files/note"]) {
                let refused = clear_of(place, true, &stops).unwrap_err().to_string();
                assert!(refused.contains(named), "not named: {refused}");
            }
            assert_eq!(
                scratch.read("memory/run-1/spec").unwrap(),
                b"left by a crash"
            );
            assert_eq!(scratch.read("files/note").unwrap(), b"left by a crash");
        }
        let takes = [
            with_cells(own.clone(), me, None),
            with_cells(own.clone(), other, cell(me, 1)),
            with_cells(own, other, cell(me.wrapping_sub(2), 3)),
        ];
        for owners in takes {
            for place in left(&scratch) {
                clear_of(&place, true, &owners).unwrap();
            }
            assert_eq!(scratch.read("memory/run-1/spec"), None);
            assert_eq!(scratch.read("files/note"), None);
        }
    }

    /// Who's cleared for: Hatchling's own, the agent's uid, and the cell's
    /// range, held to its bound.
    #[test]
    fn a_clear_is_for_hatchlings_own_and_its_cells() {
        assert_eq!(with_cells(vec![1], 5, None), [1, 5]);
        assert_eq!(
            with_cells(vec![1], 5, Some(CellIdentity::direct(10, 3))),
            [1, 5, 10, 11, 12]
        );
        let wide = with_cells(Vec::new(), 5, Some(CellIdentity::direct(10, u32::MAX)));
        assert_eq!(wide.len(), 1 + MAX_CELL_UIDS);
        assert_eq!(wide.last(), Some(&(9 + 65_536)));
        let mut config = crate::api_auth::tests::owner_config(None);
        let agent = hatchling_sys::euid().wrapping_add(7);
        config.agent_uid = hatchling_core::PeerUid::from_kernel(agent);
        let owners = owners(&config);
        assert!(owners.contains(&agent), "{owners:?}");
        assert!(owners.contains(&hatchling_sys::euid()), "{owners:?}");
    }

    /// What `reset` and `restore` call clears for the users [`owners`] says,
    /// not for no one: with none of them it would refuse every store, and an
    /// install couldn't be cleared. A store of this process's user's goes, as
    /// it's one of Hatchling's own. The root check and the service stand
    /// before these, and are for a real install to drill.
    #[test]
    fn a_reset_and_a_restore_clear_for_hatchlings_own() {
        let scratch = Scratch::new("clear-for");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.memory.root = scratch.0.join("memory");
        config.agent_uid =
            hatchling_core::PeerUid::from_kernel(hatchling_sys::euid().wrapping_add(7));
        scratch.write("memory/note", b"kept by the agent");
        clear_for(&config, Level::Agent).unwrap();
        assert_eq!(scratch.read("memory/note"), None, "a reset clears it");

        scratch.write("memory/note", b"before the restore");
        scratch.write("staged/memory/note", b"from the backup");
        let places = [scratch.place("memory", Part::Mind)];
        swap_in_for(&config, &places, &scratch.0.join("staged")).unwrap();
        assert_eq!(
            scratch.read("memory/note").as_deref(),
            Some(&b"from the backup"[..]),
            "a restore replaces it"
        );
    }

    /// A key that can't be erased stops the reset and is named, with the
    /// rest gone and no key made: a reset that said "Done" would have gone on
    /// with the old one.
    #[test]
    fn a_key_that_cant_be_erased_stops_the_reset() {
        let scratch = Scratch::new("erase-keys");
        let dir = scratch.0.join("ring");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.vault.key_file = dir.join("key");
        let keyring = KeyringConfig {
            keyring: Some(dir.join("keyring")),
            kek_file: Some(dir.join("kek")),
            ..KeyringConfig::default()
        };
        let keys = ["key", "kek", "keyring"];
        let notes = [
            "keyring.codes-unconfirmed",
            "keyring.seen",
            "keyring.no-reminders",
        ];
        let files = || keys.iter().chain(&notes).copied();
        for stuck in files() {
            for file in files() {
                let _ = fs::remove_file(dir.join(file));
                fs::write(dir.join(file), b"old").unwrap();
            }
            // A directory at the name can't be removed as a file.
            fs::remove_file(dir.join(stuck)).unwrap();
            fs::create_dir(dir.join(stuck)).unwrap();
            let told = erase_keys(&config, &keyring).unwrap_err().to_string();
            let named = format!("{} wasn't removed", dir.join(stuck).display());
            assert!(told.contains(&named), "{told}");
            assert!(told.ends_with(": sudo hatchling-broker reset everything --no-backup"));
            let old_key = told.contains("the old key is still there");
            assert_eq!(old_key, keys.contains(&stuck), "{told}");
            let left: Vec<_> = files().filter(|file| dir.join(file).exists()).collect();
            assert_eq!(left, [stuck], "more was left, or a key was made");
            fs::remove_dir(dir.join(stuck)).unwrap();
        }
        // With nothing in the way, or nothing there, it starts anew.
        erase_keys(&config, &keyring).unwrap();
        assert!(dir.join("keyring").is_file());
        fs::write(dir.join("keyring.seen"), b"old").unwrap();
        erase_keys(&config, &keyring).unwrap();
        assert!(!dir.join("keyring.seen").exists());
    }

    /// The logs no backup holds: the addresses the owner's grants covered go
    /// with the agent, whose doing they are, and with what a cut left beside
    /// them, while the grants stay; the output gate's log and overrides go
    /// with everything, and the owner's own phrases stay.
    #[test]
    fn a_reset_clears_the_logs_no_backup_holds() {
        let scratch = Scratch::new("reset-logs");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.web.grants = scratch.0.join("sites");
        config.channel_ingress = Some("/nowhere/ingress.sock".parse().unwrap());
        let covered = ["sites.covered", "sites.covered.next"];
        let gate = ["vault.redactions/audit.log", "vault.redactions/overrides"];
        let stays = "vault.redactions/categories";
        let written = || {
            for file in covered.iter().chain(&gate).chain(&["sites/grant", stays]) {
                scratch.write(file, b"kept");
            }
        };
        let left = |files: &[&str]| files.iter().filter_map(|file| scratch.read(file)).count();
        written();
        clear_for(&config, Level::Conversation).unwrap();
        assert_eq!((left(&covered), left(&gate)), (2, 2));
        clear_for(&config, Level::Agent).unwrap();
        assert_eq!((left(&covered), left(&gate)), (0, 2));
        assert_eq!(left(&["sites/grant", stays]), 2);
        written();
        clear_for(&config, Level::Everything).unwrap();
        assert_eq!((left(&covered), left(&gate)), (0, 0));
        assert_eq!((left(&["sites/grant"]), left(&[stays])), (0, 1));
        // Nothing there is nothing to clear.
        clear_for(&config, Level::Everything).unwrap();
        // A backup, and a restore, take none of them.
        let logs = logs(&config).unwrap();
        assert_eq!(logs.len(), 4);
        for place in places(&config).unwrap() {
            assert!(logs.iter().all(|log| !log.path.starts_with(&place.path)));
        }
        // A link where one should be stops a reset before any store is
        // cleared, and isn't followed.
        scratch.write("sites/grant", b"kept");
        scratch.write("outside", b"not ours");
        let link = scratch.0.join("sites.covered");
        logs_can_go(&config, Level::Everything).unwrap();
        std::os::unix::fs::symlink(scratch.0.join("outside"), &link).unwrap();
        // It's told before anything is touched, by the levels that clear it.
        logs_can_go(&config, Level::Conversation).unwrap();
        for level in [Level::Agent, Level::Everything] {
            let told = logs_can_go(&config, level).unwrap_err().to_string();
            assert!(told.contains("sites.covered"), "{told}");
            assert!(told.contains("Nothing was reset"), "{told}");
        }
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(scratch.0.join("sites"), &link).unwrap();
        logs_can_go(&config, Level::Agent).unwrap_err();
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(scratch.0.join("outside"), &link).unwrap();
        let refused = clear_for(&config, Level::Everything).unwrap_err();
        assert!(refused.to_string().contains("sites.covered"), "{refused}");
        assert!(fs::symlink_metadata(&link).is_ok(), "the link went");
        assert_eq!(scratch.read("outside").unwrap(), b"not ours");
        assert_eq!(left(&["sites/grant"]), 1, "a store was cleared first");
    }

    /// The addresses the owner's grants covered, kept with the owner's
    /// records, are in a backup, go with the agent and not the conversation,
    /// and are cleared once, with those records. A reset says it takes them,
    /// and what of the output gate's it takes.
    #[test]
    fn the_covered_addresses_go_with_the_owners_records() {
        let scratch = Scratch::new("reset-covered");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = scratch.0.join("vault");
        config.web.grants = scratch.0.join("sites");
        config.scheduler.root = scratch.0.join("schedules");
        config.web.records = config.scheduler.owner_dir();
        let log = crate::covered::log_path(&config).unwrap();
        let held = |place: &Place| log.starts_with(&place.path);
        assert_eq!(
            backed_up(places(&config).unwrap())
                .iter()
                .filter(|place| held(place))
                .count(),
            1
        );
        assert!(!logs(&config).unwrap().iter().any(held));
        for (level, stays) in [
            (Level::Conversation, true),
            (Level::Agent, false),
            (Level::Everything, false),
        ] {
            scratch.write("schedules.owner/covered", b"kept");
            scratch.write("sites.covered", b"left by an older broker");
            clear_for(&config, level).unwrap();
            assert_eq!(log.exists(), stays);
            assert_eq!(scratch.read("sites.covered").is_some(), stays);
            let said = level.takes();
            assert_eq!(said.contains("the list of addresses it opened"), !stays);
            assert_eq!(
                said.contains("the output gate's log and your overrides"),
                matches!(level, Level::Everything)
            );
        }
    }

    /// The conversation's reset takes when the owner last went through their
    /// memory and how far the memory loop read with it, as numbers of the
    /// exchanges that went (WO-081), and leaves the rest of what they chose and
    /// their schedules. Both stay when the conversation can't all go: then they
    /// still hold for its words.
    #[test]
    fn when_memory_was_gone_through_goes_with_the_conversation() {
        use crate::memory_apply::{LoopState, keep_state, state};

        let key = MasterKey::generate().unwrap();
        let scratch = Scratch::new("reset-curated");
        let mut config = crate::api_auth::tests::owner_config(None);
        config.scheduler.root = scratch.0.join("schedules");
        config.scheduler.conversation = scratch.0.join("conversation");
        let before = || crate::memory_curated::before(&config.scheduler);
        clear_for(&config, Level::Conversation).unwrap();
        crate::memory_curated::mark(&config.scheduler, 130).unwrap();
        let read = LoopState {
            read_to: Some(129),
            waiting: vec![7],
            ..LoopState::default()
        };
        keep_state(&config.scheduler, &key, &read).unwrap();
        scratch.write("schedules/another", b"sealed");
        scratch.write("schedules.owner/other", b"chosen");
        // More of a tree than a reset clears whole.
        let deep = (0..=hatchling_sys::MAX_DEPTH + 1)
            .fold(scratch.0.join("conversation/top"), |path, _| path.join("d"));
        fs::create_dir_all(deep).unwrap();
        clear_for(&config, Level::Conversation).unwrap_err();
        assert_eq!(before(), Some(130));
        assert_eq!(state(&config.scheduler, &key).unwrap(), read);
        // The rest of it is less deep now.
        fs::remove_dir_all(scratch.0.join("conversation")).unwrap();
        scratch.write("conversation/numbers", b"sealed");
        clear_for(&config, Level::Conversation).unwrap();
        assert_eq!(before(), None);
        assert_eq!(
            state(&config.scheduler, &key).unwrap(),
            LoopState::default()
        );
        assert_eq!(scratch.read("schedules/another").unwrap(), b"sealed");
        assert_eq!(scratch.read("conversation/numbers"), None);
        assert_eq!(scratch.read("schedules.owner/other").unwrap(), b"chosen");
    }

    /// What a tree too deep to clear whole leaves is said, not passed over.
    #[test]
    fn a_tree_left_partly_is_said() {
        let scratch = Scratch::new("clear-deep");
        let top = scratch.0.join("memory/top");
        let deep = (0..=hatchling_sys::MAX_DEPTH + 1).fold(top, |path, _| path.join("d"));
        fs::create_dir_all(deep).unwrap();
        let refused = clear(&scratch.place("memory", Part::Mind), true).unwrap_err();
        assert!(refused.to_string().contains("wasn't removed"), "{refused}");
    }

    /// A restore's staging starts empty and private. What's left there by
    /// an earlier restore goes; a link stands and stops it, and what it
    /// points at isn't touched; a file stands and stops it.
    #[test]
    fn staging_is_always_new() {
        let scratch = Scratch::new("staging");
        let staging = scratch.0.join("vault.restoring");
        fresh_staging(&staging).unwrap();
        fs::write(staging.join("left"), b"from before").unwrap();
        fresh_staging(&staging).unwrap();
        assert!(!staging.join("left").exists());
        assert_eq!(
            fs::metadata(&staging).unwrap().permissions().mode() & 0o777,
            0o700
        );
        fs::remove_dir(&staging).unwrap();

        scratch.write("outside/note", b"not ours");
        let outside = scratch.0.join("outside");
        std::os::unix::fs::symlink(&outside, &staging).unwrap();
        assert!(fresh_staging(&staging).is_err());
        drop_staging(&staging);
        assert!(fs::symlink_metadata(&staging).is_ok(), "the link went");
        assert_eq!(scratch.read("outside/note").unwrap(), b"not ours");
        fs::remove_file(&staging).unwrap();

        fs::write(&staging, b"a file").unwrap();
        assert!(fresh_staging(&staging).is_err());
        assert_eq!(fs::read(&staging).unwrap(), b"a file");
    }

    /// A backup that fails leaves nothing behind it. Only the file it made
    /// goes: a link or a directory at that name stays.
    #[test]
    fn a_failed_backup_leaves_only_what_was_there() {
        let scratch = Scratch::new("partial");
        let key = MasterKey::generate().unwrap();
        // A file that lists, and can't be read, as root or not.
        let unreadable = Place {
            name: String::from("mem"),
            path: PathBuf::from("/proc/self/mem"),
            part: Part::Mind,
        };
        let file = scratch.0.join("h.backup");
        assert!(write_backup(&[unreadable], &key, b"", &file).is_err());
        assert!(!file.with_extension("partial").exists());

        let partial = scratch.0.join("kept.partial");
        scratch.write("mine", b"mine");
        std::os::unix::fs::symlink(scratch.0.join("mine"), &partial).unwrap();
        drop_partial(&partial);
        assert!(fs::symlink_metadata(&partial).is_ok(), "the link went");
        assert_eq!(scratch.read("mine").unwrap(), b"mine");
        fs::remove_file(&partial).unwrap();
        fs::create_dir(&partial).unwrap();
        drop_partial(&partial);
        assert!(partial.is_dir(), "the directory went");
        fs::remove_dir(&partial).unwrap();
        fs::write(&partial, b"made").unwrap();
        drop_partial(&partial);
        assert!(!partial.exists());
    }

    /// The time of the last backup goes only as a file: a link at its name
    /// stops the marking, and neither it nor its target is touched.
    #[test]
    fn a_mark_replaces_only_a_file() {
        let scratch = Scratch::new("mark-link");
        let dir = scratch.0.join("backups");
        mark_backup(&dir).unwrap();
        scratch.write("mine", b"mine");
        let last = dir.join(LAST);
        fs::remove_file(&last).unwrap();
        std::os::unix::fs::symlink(scratch.0.join("mine"), &last).unwrap();
        assert!(mark_backup(&dir).is_err());
        assert!(fs::symlink_metadata(&last).unwrap().is_symlink());
        assert_eq!(scratch.read("mine").unwrap(), b"mine");
    }

    /// A lock stops the service, closes the room disk, and starts the
    /// service again, in that order. It's locked only once the room disk is
    /// closed: one still open is refused, saying so, and the service is
    /// started all the same.
    #[test]
    fn a_lock_is_said_only_once_the_room_disk_is_closed() {
        use std::cell::RefCell;
        let steps = RefCell::new(Vec::new());
        let alone = || Ok(());
        let mut service = |action: &str| {
            steps.borrow_mut().push(action.to_owned());
            Ok(())
        };
        let closed = || {
            steps.borrow_mut().push(String::from("close"));
            Ok(())
        };
        lock_with(&mut service, &alone, &closed).unwrap();
        assert_eq!(*steps.borrow(), ["stop", "close", "start"]);
        steps.borrow_mut().clear();
        let still_open = || {
            steps.borrow_mut().push(String::from("close"));
            Err(String::from("the room disk is busy"))
        };
        let said = lock_with(&mut service, &alone, &still_open)
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("still open") && said.contains("busy"),
            "a lock with the room disk open wasn't refused: {said}"
        );
        assert_eq!(
            *steps.borrow(),
            ["stop", "close", "start"],
            "the service wasn't started again"
        );
        let mut stuck = |action: &str| {
            if action == "stop" {
                Err(Error::Usage {
                    reason: String::from("stuck"),
                })
            } else {
                Ok(())
            }
        };
        let never = || -> Result<(), String> { Err(String::from("closed while the service ran")) };
        let said = lock_with(&mut stuck, &alone, &never)
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("stuck"),
            "a lock went on past a stop that failed: {said}"
        );
    }

    /// A reset closes the room disk; `agent` and `everything` wipe it, and
    /// `conversation` leaves it.
    #[test]
    fn a_reset_wipes_the_room_disk_from_agent_up() {
        use crate::room_disk::RoomDiskState;
        let state = |bench: &crate::room_disk::tests::Bench| {
            crate::room_disk::status(&bench.disk).unwrap().state
        };
        let bench = crate::room_disk::tests::Bench::new("reset-conversation");
        bench.run(crate::room_disk::RoomDiskOp::Create).unwrap();
        let name = bench.list_own_mapping();
        room_for_reset(Level::Conversation, &bench.disk).unwrap();
        assert_eq!(
            state(&bench),
            RoomDiskState::Closed,
            "a conversation reset wiped the room disk"
        );
        assert!(
            bench.disk.image().exists() && !bench.root.join("sys/dm-7").exists(),
            "a conversation reset didn't close the room disk: {name}"
        );
        for level in [Level::Agent, Level::Everything] {
            let bench = crate::room_disk::tests::Bench::new("reset-agent");
            bench.run(crate::room_disk::RoomDiskOp::Create).unwrap();
            room_for_reset(level, &bench.disk).unwrap();
            assert_eq!(
                state(&bench),
                RoomDiskState::Absent,
                "a reset from agent up left the room disk"
            );
        }
    }

    /// After a restore, the room disk the restored vault's key opens stays,
    /// said to be today's; one it doesn't open is wiped, saying so; one whose
    /// key can't be tested is left, saying why. None, nothing's said.
    #[test]
    fn a_restore_keeps_the_room_disk_its_vault_opens_and_wipes_the_rest() {
        use crate::room_disk::RoomDiskState;
        let master = MasterKey::generate().unwrap();
        let bench = crate::room_disk::tests::Bench::new("restore-room");
        assert_eq!(room_after_restore(&bench.disk, &master), None);
        bench.run(crate::room_disk::RoomDiskOp::Create).unwrap();
        let said = room_after_restore(&bench.disk, &master).unwrap();
        assert!(said.contains("today's, not the backup's"), "{said}");
        assert_eq!(
            crate::room_disk::status(&bench.disk).unwrap().state,
            RoomDiskState::Closed
        );
        bench.switch("fail-open", true);
        let said = room_after_restore(&bench.disk, &master).unwrap();
        assert!(said.contains("left as it is"), "{said}");
        assert!(
            bench.disk.image().exists(),
            "a key that couldn't be tested wiped the room disk"
        );
        bench.switch("fail-open", false);
        bench.switch("no-key", true);
        let said = room_after_restore(&bench.disk, &master).unwrap();
        assert!(said.contains("so it was wiped"), "{said}");
        assert_eq!(
            crate::room_disk::status(&bench.disk).unwrap().state,
            RoomDiskState::Absent,
            "a room disk the restored vault can't open was kept"
        );
        let bench = crate::room_disk::tests::Bench::new("restore-close");
        bench.run(crate::room_disk::RoomDiskOp::Create).unwrap();
        bench.list_own_mapping();
        bench.switch("keep-mapped", true);
        let said = close_room(&bench.disk).unwrap_err().to_string();
        assert!(said.contains("still open"), "{said}");
    }

    #[test]
    fn a_backup_names_its_file_and_the_way_back() {
        assert_eq!(
            backed_up_words(Path::new("/media/usb/a.backup")),
            "Backed up to /media/usb/a.backup.\nIt opens with what opens your vault today. To bring it back: sudo hatchling-broker restore <file>"
        );
    }

    /// Backup, lock, reset and restore are root's: run as anyone else,
    /// each is refused before it touches the service, the room disk or a
    /// store.
    #[test]
    fn backup_lock_reset_and_restore_are_roots_alone() {
        if hatchling_sys::euid() == 0 {
            return;
        }
        let config = crate::api_auth::tests::owner_config(None);
        for refused in [
            run_backup(&config, None),
            run_lock(&config),
            run_reset(&config, &[String::from("agent"), String::from("--yes")]),
            run_restore(&config, Path::new("/nonexistent/hatchling.backup")),
        ] {
            let said = refused.unwrap_err().to_string();
            assert!(said.contains("sudo"), "refused for something else: {said}");
        }
    }

    /// A config whose socket is in `dir`, as a broker serving there has it.
    fn served_in(dir: &Path) -> Config {
        let mut config = crate::api_auth::tests::owner_config(None);
        config.socket = dir.join("broker.sock").to_str().unwrap().parse().unwrap();
        config
    }

    /// A backup, a restore or a reset beside a broker still serving, one
    /// started by hand, changes nothing and says why, and the service is
    /// started again (#508). Once none serves, the serving lock is held
    /// throughout, so none can start meanwhile, and let go after.
    #[test]
    fn nothing_is_changed_beside_a_broker_still_serving() {
        use std::cell::RefCell;
        let dir = crate::api_auth::tests::scratch("backup-serving");
        let config = served_in(&dir.0);
        let steps = RefCell::new(Vec::new());
        let service = |action: &str| {
            steps.borrow_mut().push(action.to_owned());
            Ok(())
        };
        // What the guided setup holds once it stops the service (#1157).
        let serving = crate::sweep::take_lock(&config).unwrap();
        let said = stopped_alone(service, || alone_once_stopped(&config))
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("still running") && said.contains("Nothing was changed"),
            "a broker still serving wasn't said: {said}"
        );
        assert_eq!(
            *steps.borrow(),
            ["stop", "start"],
            "the service was left stopped"
        );
        drop(serving);
        steps.borrow_mut().clear();
        let alone = stopped_alone(service, || alone_once_stopped(&config)).unwrap();
        assert_eq!(*steps.borrow(), ["stop"]);
        assert!(
            matches!(
                crate::sweep::take_lock(&config),
                Err(Error::BrokerBusy { .. })
            ),
            "a broker could start while the stores are changed"
        );
        drop(alone);
        drop(crate::sweep::take_lock(&config).unwrap());
        // A lock that can't be taken is refused too, never passed.
        let lock = crate::sweep::lock_path(config.socket.as_path());
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        steps.borrow_mut().clear();
        assert!(stopped_alone(service, || alone_once_stopped(&config)).is_err());
        assert_eq!(*steps.borrow(), ["stop", "start"]);
    }

    /// With no directory for the serving lock, no broker has served there:
    /// nothing is held, and nothing is made.
    #[test]
    fn no_lock_is_held_where_no_broker_ever_served() {
        let dir = crate::api_auth::tests::scratch("backup-never-served");
        let config = served_in(&dir.0.join("gone"));
        assert!(hold_serving(&config, STILL_SERVING).unwrap().is_none());
        assert!(
            !dir.0.join("gone").exists(),
            "the lock's directory was made"
        );
    }

    /// `lock` beside a broker still serving, which holds the vault's key,
    /// is refused before the room disk is touched, saying so, and the
    /// service is started again (#508).
    #[test]
    fn a_lock_beside_a_broker_still_serving_is_refused() {
        use std::cell::RefCell;
        let dir = crate::api_auth::tests::scratch("lock-serving");
        let config = served_in(&dir.0);
        let steps = RefCell::new(Vec::new());
        let mut service = |action: &str| {
            steps.borrow_mut().push(action.to_owned());
            Ok(())
        };
        let alone = || hold_serving(&config, STILL_HOLDS_KEY).map(drop);
        let closed = || {
            steps.borrow_mut().push(String::from("close"));
            Ok(())
        };
        let serving = crate::sweep::take_lock(&config).unwrap();
        let said = lock_with(&mut service, &alone, &closed)
            .unwrap_err()
            .to_string();
        assert!(
            said.contains("still holds the vault's key") && said.contains("Nothing was locked"),
            "a lock beside a serving broker wasn't refused: {said}"
        );
        assert_eq!(
            *steps.borrow(),
            ["stop", "start"],
            "the room disk was touched"
        );
        drop(serving);
        steps.borrow_mut().clear();
        lock_with(&mut service, &alone, &closed).unwrap();
        assert_eq!(*steps.borrow(), ["stop", "close", "start"]);
        assert!(
            crate::sweep::take_lock(&config).is_ok(),
            "lock kept the serving lock, so the service couldn't start"
        );
    }
}
