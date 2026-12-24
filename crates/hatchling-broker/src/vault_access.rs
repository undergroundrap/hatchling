//! The vault's access log, and the owner's view of every credential
//! .
//!
//! Every credential access is one JSON [`Access`] line in
//! `<vault root>/.access.log`, mode `0600`, inside the owner-only vault
//! root: when, which caller (an agent session, by its kernel uid and the
//! cell id it gave, the broker or the egress authority reading for its own
//! purpose, or the spawner asking for a room disk's key), the action, the
//! names, and the outcome. Names only, never a value. A secret the operator
//! adds or replaces at a terminal has its line too ([`record_added`]). The
//! leading dot keeps the log out of the store: no secret name can collide
//! with it, and migration and rekeying skip it.
//!
//! A check of a text ([`crate::held_check`]) touches every secret and names
//! none: its line says who asked, what for, in which cell's run when there
//! was one, when, how many bytes, and what came of it ([`record_check`]).
//! It's what shows repeated guesses at a secret, and whose they were.
//!
//! The log keeps its newest lines, so what one caller repeats mustn't push
//! out the rest: past [`EACH_OF_A_KIND`] accesses alike in an hour, one line
//! stands for all the others, its count written over each time. So every
//! access is written before it's answered, with a line or in that count, and
//! the count is exact.
//!
//! The log never creates the vault root. A denial before the vault exists
//! is traced instead, so a denied op still touches no file.
//!
//! `hatchling-broker vault-audit` shows the owner every credential, stored
//! or configured, with exactly who may reach it and its last access;
//! `vault-audit log [n]` the last `n` accesses. Isolation keeps workloads
//! from each other's secrets, never the owner from theirs.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use hatchling_core::SecretName;
use serde::{Deserialize, Serialize};

use crate::{Config, Error};

/// The access log, in the vault root.
pub const ACCESS_LOG: &str = ".access.log";

/// How many accesses `vault-audit log` shows by default.
pub const DEFAULT_LOG_LINES: usize = 50;

/// Who touched a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "caller", rename_all = "kebab-case")]
pub enum Caller {
    /// An agent session, by its kernel peer uid and the cell id it gave
    /// (its own label, not proof).
    Session {
        /// The peer's uid, from `SO_PEERCRED`.
        uid: u32,
        /// The cell id the session named itself with.
        cell: String,
    },
    /// The broker itself, reading for its own purpose.
    Broker {
        /// What for: `egress`, `channel-account`, `artifact-gate`,
        /// `output-gate`, `browser-fill`, a sign-in's secrets for the
        /// browser to fill (WO-031), a check of whether a text holds a
        /// secret ([`crate::held_check::CheckFor::purpose`]), or
        /// [`ADDING`], the operator's own command. Lines from
        /// before those purposes say `harness-check` for every check.
        purpose: String,
    },
    /// The egress authority (WO-017), reading for the request it makes.
    Authority {
        /// What for: `search`.
        purpose: String,
    },
    /// The spawner, on its own channel to the keeper: a room disk's key,
    /// which goes to cryptsetup and never to the spawner or the broker.
    Spawner {
        /// What for: `room disk create` or `room disk open`.
        purpose: String,
    },
}

/// What came of an access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// It went ahead.
    Allowed,
    /// No grant allowed it.
    Denied,
    /// Allowed, but nothing is stored under the name.
    NotFound,
    /// Allowed, but the vault failed.
    Failed,
}

/// One line of the access log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    /// When, in Unix seconds.
    pub at: u64,
    /// Who.
    #[serde(flatten)]
    pub caller: Caller,
    /// `fetch`, `store`, `remove`, `read` for the broker's own reads, `add`
    /// or `replace` for [`ADDING`], or [`CHECK_ACTION`].
    pub action: String,
    /// The secret names touched.
    pub names: Vec<String>,
    /// What came of it.
    pub outcome: Outcome,
    /// A check's size: how many bytes it was asked about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// A check's answer: whether the text held a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<bool>,
    /// A check's run: the cell the broker started it for, by the broker's
    /// word and never the cell's. A session on the agent socket names
    /// itself, so it has none here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// On a line that stands for more accesses than one ([`EACH_OF_A_KIND`]):
    /// how many, the first as the line says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alike: Option<u64>,
    /// When the last of those was, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<u64>,
}

impl Access {
    /// When the last access the line stands for was.
    fn latest(&self) -> u64 {
        self.last.unwrap_or(self.at)
    }

    /// When the last access of the names it gives is known to have been.
    /// Where nothing was given, the others on its line may have asked for
    /// other names.
    fn of_its_names(&self) -> u64 {
        if self.outcome == Outcome::Allowed {
            self.latest()
        } else {
            self.at
        }
    }
}

/// How many accesses of one kind in an hour have a line each. The rest of
/// that hour's share one, which counts them.
pub const EACH_OF_A_KIND: u64 = 64;

/// How long accesses alike are counted together.
const ALIKE_WITHIN: Duration = Duration::from_secs(3_600);

/// The most kinds counted at once. One past that has a line each time.
const MAX_KINDS: usize = 4096;

/// What this process wrote lately, by kind.
static LATELY: Mutex<Lately> = Mutex::new(Lately(BTreeMap::new()));

/// Accesses counted by [`kind`].
#[derive(Debug, Default)]
struct Lately(BTreeMap<String, Alike>);

/// Accesses of one kind, all of them written.
#[derive(Debug)]
struct Alike {
    /// Since when they're counted.
    since: Instant,
    /// How many have a line each.
    own: u64,
    /// The line that stands for those past [`EACH_OF_A_KIND`].
    shared: Option<Shared>,
}

/// A line that stands for many accesses.
#[derive(Debug)]
struct Shared {
    /// Where in the log it begins.
    at: u64,
    /// As it's written.
    line: String,
    /// What comes before its count.
    start: String,
    /// How many it stands for.
    count: u64,
}

/// The line that begins with `start` and stands for `count` accesses, the
/// last at `last`. As long for any count and time a log can hold, so that
/// the next is written over it.
fn shared_line(start: &str, count: u64, last: u64) -> String {
    format!("{start},\"alike\":{count:>12},\"last\":{last:>12}}}")
}

impl Lately {
    /// The accesses of `kind` counted together at `now`. None when no more
    /// kinds can be.
    fn of(&mut self, kind: String, now: Instant) -> Option<&mut Alike> {
        let afresh = || Alike {
            since: now,
            own: 0,
            shared: None,
        };
        let over = |alike: &Alike| now.duration_since(alike.since) >= ALIKE_WITHIN;
        if !self.0.contains_key(&kind) && self.0.len() >= MAX_KINDS {
            self.0.retain(|_, alike| !over(alike));
            if self.0.len() >= MAX_KINDS {
                return None;
            }
        }
        let alike = self.0.entry(kind).or_insert_with(afresh);
        if over(alike) {
            *alike = afresh();
        }
        Some(alike)
    }
}

impl Alike {
    /// Writes one more, `line` at `at`, to the log at `path`. It counts only
    /// once it's written.
    fn write(&mut self, path: &Path, line: &str, at: u64) -> std::io::Result<()> {
        if self.own < EACH_OF_A_KIND {
            crate::audit_log::append(path, line)?;
            self.own = self.own.saturating_add(1);
            return Ok(());
        }
        if let Some(shared) = &mut self.shared {
            let count = shared.count.saturating_add(1);
            let next = shared_line(&shared.start, count, at);
            if crate::audit_log::rewrite(path, shared.at, &shared.line, &next)? {
                shared.line = next;
                shared.count = count;
                return Ok(());
            }
        }
        // The first, or the log has moved to its older copy since, with the
        // line before in it.
        let start = line.strip_suffix('}').unwrap_or(line).to_owned();
        let first = shared_line(&start, 1, at);
        self.shared = Some(Shared {
            at: crate::audit_log::append_at(path, &first)?,
            line: first,
            start,
            count: 1,
        });
        Ok(())
    }
}

/// What accesses like `access`, in the log under `root`, have in common:
/// everything but when, and how large a check's text was. What one that gave
/// nothing named, and what the broker or the authority said it was for, are
/// whatever was asked, so they don't tell kinds apart.
fn kind(root: &Path, access: &Access) -> String {
    let root = root.display();
    let what = format!("{:?} {:?}", access.action, access.outcome);
    let check = format!("{:?} {:?}", access.found, access.run);
    if access.outcome == Outcome::Allowed {
        return format!(
            "{root} {what} {check} {:?} {:?}",
            access.caller, access.names
        );
    }
    let who = match &access.caller {
        Caller::Session { uid, cell } => format!("{uid} {cell}"),
        Caller::Broker { .. } => String::from("broker"),
        Caller::Authority { .. } => String::from("authority"),
        Caller::Spawner { .. } => String::from("spawner"),
    };
    format!("{root} {what} {check} {who}")
}

/// The action a check of a text is recorded as.
pub const CHECK_ACTION: &str = "check";

/// Unix seconds now.
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Records one access in the log under `root`.
///
/// # Errors
///
/// Returns [`Error::VaultAccessLog`] when the record cannot be written.
/// Without a vault root there is nothing to write to and nothing is
/// created: the access is traced, and this returns `Ok`.
pub fn record(
    root: &Path,
    caller: Caller,
    action: &str,
    names: Vec<String>,
    outcome: Outcome,
) -> Result<(), Error> {
    write(
        root,
        &Access {
            at: now(),
            caller,
            action: action.to_owned(),
            names,
            outcome,
            size: None,
            found: None,
            run: None,
            alike: None,
            last: None,
        },
    )
}

/// What the operator's `secret add` is recorded as.
///
/// It's a purpose of the broker's program, not a [`Caller`] of its own, so a
/// release from before it (0.13.0) reads the line as any other, rather than
/// counting it among those it can't read.
pub const ADDING: &str = "secret add";

/// How long the vault's user is given to write one line.
const ADDING_WITHIN: Duration = Duration::from_secs(30);

/// Records that the operator added the secret `name` to the vault under
/// `root`, or `replaced` the one there: its name, and what came of it,
/// nothing of what it holds.
///
/// The log is the vault's user's, and the keeper answers no read it can't
/// record. So root writes the line as that user ([`hatchling_sys::as_user`]):
/// a log it makes is the keeper's to write, and a link planted at its name
/// reaches only what that user may. Call it while this process has one
/// thread.
///
/// # Errors
///
/// As [`record`], or when it can't be written as that user.
pub fn record_added(
    root: &Path,
    name: &SecretName,
    replaced: bool,
    outcome: Outcome,
) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt as _;
    let write = || {
        let action = if replaced { "replace" } else { "add" };
        let caller = Caller::Broker {
            purpose: ADDING.to_owned(),
        };
        record(
            root,
            caller,
            action,
            vec![name.as_str().to_owned()],
            outcome,
        )
    };
    let theirs = std::fs::symlink_metadata(root)
        .ok()
        .filter(|vault| for_another(vault.uid(), hatchling_sys::euid()));
    let Some(vault) = theirs else {
        return write();
    };
    let done = hatchling_sys::as_user(vault.uid(), vault.gid(), ADDING_WITHIN, || {
        u8::from(write().is_err())
    });
    written_by_another(done, &root.join(ACCESS_LOG))
}

/// Whether a process run as `me` writes a log in `owner`'s vault for them:
/// root does, in a vault that isn't its own.
const fn for_another(owner: u32, me: u32) -> bool {
    owner != 0 && me == 0
}

/// What the vault's user `done` with a line for `log` comes to: 0 is written.
fn written_by_another(done: Result<u8, hatchling_sys::Error>, log: &Path) -> Result<(), Error> {
    let reason = match done {
        Ok(0) => return Ok(()),
        Ok(_) => format!("{} couldn't be written as the vault's user", log.display()),
        Err(error) => error.to_string(),
    };
    Err(Error::VaultAccessLog { reason })
}

/// Records one check of a text of `size` bytes in the log under `root`:
/// who asked, what for, in `cell`'s run if it was one, and what came of it.
/// It names no secret, and `found` says nothing of which.
///
/// # Errors
///
/// As [`record`].
pub fn record_check(
    root: &Path,
    caller: Caller,
    cell: Option<&hatchling_core::CellId>,
    size: u64,
    found: Option<bool>,
    outcome: Outcome,
) -> Result<(), Error> {
    write(
        root,
        &Access {
            at: now(),
            caller,
            action: CHECK_ACTION.to_owned(),
            names: Vec::new(),
            outcome,
            size: Some(size),
            found,
            run: cell.map(|cell| cell.as_str().to_owned()),
            alike: None,
            last: None,
        },
    )
}

/// Writes `access` to the log under `root`, as one write: another thread's
/// line can't land inside it. The log is kept within a bound, its older
/// lines in its older copy ([`crate::audit_log`]), and many alike share a
/// line ([`EACH_OF_A_KIND`]).
fn write(root: &Path, access: &Access) -> Result<(), Error> {
    write_counting(root, access, &LATELY, Instant::now())
}

/// [`write`], counted in `lately` as of `now`.
fn write_counting(
    root: &Path,
    access: &Access,
    lately: &Mutex<Lately>,
    now: Instant,
) -> Result<(), Error> {
    if !root.is_dir() {
        tracing::warn!(
            ?access,
            "vault access traced only: the vault root does not exist yet"
        );
        return Ok(());
    }
    let line = serde_json::to_string(access).map_err(|e| Error::VaultAccessLog {
        reason: format!("cannot encode an access record: {e}"),
    })?;
    let path = root.join(ACCESS_LOG);
    let kind = kind(root, access);
    // Held until it's written, so no count is ahead of the log.
    let mut counted = lately.lock().unwrap_or_else(PoisonError::into_inner);
    let written = counted.of(kind, now).map_or_else(
        || crate::audit_log::append(&path, &line),
        |alike| alike.write(&path, &line, access.at),
    );
    drop(counted);
    written.map_err(|e| Error::VaultAccessLog {
        reason: format!("{}: {e}", path.display()),
    })
}

/// Every access the log under `root` holds, its older copy's first, and
/// how many lines did not parse. No log is no accesses.
///
/// # Errors
///
/// Returns [`Error::VaultAccessLog`] when the log exists but cannot be
/// read.
pub fn read_log(root: &Path) -> Result<(Vec<Access>, usize), Error> {
    let path = root.join(ACCESS_LOG);
    let unread = |at: &Path, error: std::io::Error| Error::VaultAccessLog {
        reason: format!("{}: {error}", at.display()),
    };
    let log = match std::fs::File::open(&path) {
        Ok(log) => Some(log),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(unread(&path, error)),
    };
    // Held as its writer holds it, so it can't move between the reads.
    if let Some(log) = &log {
        hatchling_sys::flock_shared(log).map_err(|error| unread(&path, error))?;
    }
    let older = crate::audit_log::older(&path);
    let mut text = match std::fs::read_to_string(&older) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(unread(&older, error)),
    };
    // Its last line was cut short: what the log begins with isn't its rest.
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if let Some(mut log) = log {
        std::io::Read::read_to_string(&mut log, &mut text).map_err(|error| unread(&path, error))?;
    }
    let mut accesses = Vec::new();
    let mut unreadable = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match serde_json::from_str(line) {
            Ok(access) => accesses.push(access),
            Err(_) => unreadable += 1,
        }
    }
    Ok((accesses, unreadable))
}

/// The names stored under `root`: every entry that is a secret name.
/// Dotfiles (the log) and anything else are not secrets.
///
/// # Errors
///
/// Returns [`Error::VaultAccessLog`] when the root exists but cannot be
/// listed.
pub fn stored_names(root: &Path) -> Result<Vec<String>, Error> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::VaultAccessLog {
                reason: format!("{}: {error}", root.display()),
            });
        }
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && name.parse::<SecretName>().is_ok())
        .collect();
    names.sort();
    Ok(names)
}

/// Who may reach each name `config` mentions: the channel accounts the
/// broker holds, the egress credentials it swaps in.
fn reach(config: &Config) -> BTreeMap<String, Vec<String>> {
    let mut reach: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |name: String, who: String| reach.entry(name).or_default().push(who);
    for account in &config.channel_accounts {
        add(
            account.secret.as_str().to_owned(),
            format!(
                "the broker holds it for channel account {}:{}",
                account.channel, account.label
            ),
        );
    }
    for destination in &config.egress.grants {
        add(
            crate::serve::destination_to_secret_name(destination),
            format!("the broker swaps it into egress to {destination}"),
        );
    }
    reach
}

/// The last access of each name in `accesses`.
fn last_access(accesses: &[Access]) -> BTreeMap<&str, &Access> {
    let mut last: BTreeMap<&str, &Access> = BTreeMap::new();
    for access in accesses {
        for name in &access.names {
            let known = last.entry(name.as_str()).or_insert(access);
            if known.of_its_names() <= access.of_its_names() {
                *known = access;
            }
        }
    }
    last
}

/// One access as the owner reads it.
fn describe(access: &Access) -> String {
    let who = match &access.caller {
        Caller::Session { uid, cell } => format!("session uid {uid} ({cell})"),
        Caller::Broker { purpose } => format!("broker ({purpose})"),
        Caller::Authority { purpose } => format!("egress authority ({purpose})"),
        Caller::Spawner { purpose } => format!("spawner ({purpose})"),
    };
    let outcome = match access.outcome {
        Outcome::Allowed => "allowed",
        Outcome::Denied => "denied",
        Outcome::NotFound => "not found",
        Outcome::Failed => "failed",
    };
    let mut said = format!("{} {who} {} {outcome}", when(access.at), access.action);
    if let Some(size) = access.size {
        let _ = write!(said, ", {size} bytes");
    }
    if let Some(found) = access.found {
        said.push_str(if found {
            ", held a secret"
        } else {
            ", held none"
        });
    }
    if let Some(run) = &access.run {
        let _ = write!(said, ", run of {run}");
    }
    if let Some(more) = access.alike.map(|alike| alike.saturating_sub(1)) {
        if more > 0 {
            let _ = write!(
                said,
                ", and {more} more like it{} up to {}",
                if access.outcome == Outcome::Allowed {
                    ""
                } else {
                    ", whatever the name,"
                },
                when(access.latest())
            );
        }
    }
    said
}

/// A time as a UTC timestamp.
fn when(at: u64) -> String {
    i64::try_from(at)
        .ok()
        .and_then(|at| hatchling_scheduler::Timestamp::from_second(at).ok())
        .map_or_else(|| at.to_string(), |at| at.to_string())
}

/// The owner's view: every credential stored or configured, who may
/// reach it, and its last access. Values are never shown.
///
/// # Errors
///
/// As [`stored_names`] and [`read_log`].
pub fn report(config: &Config) -> Result<String, Error> {
    let root = &config.vault.root;
    let stored = stored_names(root)?;
    let reach = reach(config);
    let (accesses, unreadable) = read_log(root)?;
    let last = last_access(&accesses);
    let mut names: Vec<&str> = stored.iter().map(String::as_str).collect();
    names.extend(reach.keys().map(String::as_str));
    names.sort_unstable();
    names.dedup();
    let mut lines = vec![format!(
        "vault {}: {} stored, {} configured; values are never shown",
        root.display(),
        stored.len(),
        reach.len()
    )];
    for name in names {
        let state = if stored.iter().any(|stored| stored == name) {
            "stored"
        } else {
            "not stored"
        };
        lines.push(format!("{name} ({state})"));
        match reach.get(name) {
            Some(who) => lines.extend(who.iter().map(|who| format!("  {who}"))),
            None if name == crate::keeper::RELEASED_RECORD => lines.push(String::from(
                "  the keeper's own list of the secrets agents have stored, which it checks \
                 replies and files for: keep it",
            )),
            None if crate::keeper::authoritys(name) => lines.push(String::from(
                "  kept for a key only the egress authority reads, while what it's for is set up",
            )),
            None => lines.push(String::from(
                "  nothing uses it: no account or egress names it. If an agent stored it, replies \
                 to a channel and files it gives you may still be checked for it",
            )),
        }
        if let Some(access) = last.get(name) {
            lines.push(format!("  last access: {}", describe(access)));
        }
    }
    if unreadable > 0 {
        lines.push(format!(
            "warning: {unreadable} unreadable line(s) in the access log"
        ));
    }
    Ok(lines.join("\n"))
}

/// The last `count` lines, the least recent first: one that stands for many
/// accesses is as recent as the last of them.
///
/// # Errors
///
/// As [`read_log`].
pub fn recent(config: &Config, count: usize) -> Result<String, Error> {
    let (mut accesses, unreadable) = read_log(&config.vault.root)?;
    // A line that stands for many is as recent as the last of them.
    accesses.sort_by_key(Access::latest);
    let skip = accesses.len().saturating_sub(count);
    let mut lines: Vec<String> = accesses
        .iter()
        .skip(skip)
        .map(|access| format!("{}: {}", describe(access), access.names.join(", ")))
        .collect();
    if lines.is_empty() {
        lines.push(String::from("no vault accesses recorded"));
    }
    if unreadable > 0 {
        lines.push(format!(
            "warning: {unreadable} unreadable line(s) in the access log"
        ));
    }
    Ok(lines.join("\n"))
}

/// The actions `vault-audit` takes.
pub const USAGE: &str = "usage: hatchling-broker vault-audit [log [count]]";

/// `vault-audit` with `args`: the owner's view, or the recent accesses.
///
/// # Errors
///
/// Returns [`Error::Usage`] for anything else, and the errors of
/// [`report`] and [`recent`].
pub fn command(config: &Config, args: &[&str]) -> Result<String, Error> {
    let usage = || Error::Usage {
        reason: String::from(USAGE),
    };
    match args {
        [] => report(config),
        ["log"] => recent(config, DEFAULT_LOG_LINES),
        ["log", count] => recent(config, count.parse().map_err(|_| usage())?),
        _ => Err(usage()),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use hatchling_vault::{MasterKey, SealedVault, Secret};

    use super::*;
    use crate::api_auth::tests::{owner_config, scratch};

    fn session() -> Caller {
        Caller::Session {
            uid: 1000,
            cell: String::from("cell-a"),
        }
    }

    /// Root writes a line for the vault's user, when that's another; and
    /// anything but that user's line written is an error that says so.
    #[test]
    fn a_line_written_for_the_vaults_user_is_written_or_said() {
        assert!(for_another(4343, 0));
        assert!(!for_another(0, 0), "root's own vault");
        assert!(!for_another(4343, 4343), "the vault's user");
        assert!(!for_another(0, 4343));
        let log = Path::new("/srv/vault/.access.log");
        written_by_another(Ok(0), log).unwrap();
        assert!(
            written_by_another(Ok(1), log)
                .unwrap_err()
                .to_string()
                .contains("/srv/vault/.access.log couldn't be written as the vault's user")
        );
        let timed_out = hatchling_sys::Error::Process {
            operation: "act as another user",
            source: std::io::Error::other("no answer"),
        };
        assert!(written_by_another(Err(timed_out), log).is_err());
    }

    /// Accesses that moved to the log's older copy are read, before the
    /// log's own (#1217).
    #[test]
    fn the_older_copy_is_read_first() {
        let dir = scratch("access-older");
        let path = dir.0.join(ACCESS_LOG);
        for name in ["moved", "newest"] {
            record(
                &dir.0,
                session(),
                "fetch",
                vec![String::from(name)],
                Outcome::Allowed,
            )
            .unwrap();
            if name == "moved" {
                std::fs::rename(&path, crate::audit_log::older(&path)).unwrap();
            }
        }
        let (accesses, unreadable) = read_log(&dir.0).unwrap();
        let names: Vec<&[String]> = accesses
            .iter()
            .map(|access| access.names.as_slice())
            .collect();
        assert_eq!(
            (names, unreadable),
            (
                vec![
                    ["moved".to_owned()].as_slice(),
                    ["newest".to_owned()].as_slice()
                ],
                0
            )
        );
    }

    /// A log or older copy there but not openable is an error, not no
    /// accesses.
    #[test]
    fn a_log_or_older_copy_that_cant_be_opened_is_an_error_not_none() {
        let dir = scratch("access-unopened");
        let path = dir.0.join(ACCESS_LOG);
        let older = crate::audit_log::older(&path);
        // A link to itself can't be opened, by root either.
        std::os::unix::fs::symlink(&path, &path).unwrap();
        assert!(read_log(&dir.0).is_err(), "the log");
        std::fs::remove_file(&path).unwrap();
        record(
            &dir.0,
            session(),
            "fetch",
            vec![String::from("t")],
            Outcome::Allowed,
        )
        .unwrap();
        std::os::unix::fs::symlink(&older, &older).unwrap();
        assert!(read_log(&dir.0).is_err(), "its older copy");
    }

    /// The log is read while held, as its writer holds it, so it can't
    /// move between reading its older copy and itself.
    #[test]
    fn the_log_is_read_held() {
        let dir = scratch("access-held");
        let path = dir.0.join(ACCESS_LOG);
        record(
            &dir.0,
            session(),
            "fetch",
            vec![String::from("t")],
            Outcome::Allowed,
        )
        .unwrap();
        let held = std::fs::File::open(&path).unwrap();
        hatchling_sys::flock_exclusive(&held).unwrap();
        std::thread::scope(|scope| {
            let reading = scope.spawn(|| read_log(&dir.0).unwrap().0.len());
            std::thread::sleep(Duration::from_millis(200));
            assert!(!reading.is_finished(), "it waits while the log is held");
            drop(held);
            assert_eq!(reading.join().unwrap(), 1);
        });
    }

    #[test]
    fn an_access_is_one_owner_only_line_and_no_root_is_made_for_it() {
        let dir = scratch("access-record");
        let missing = dir.0.join("missing");
        record(
            &missing,
            session(),
            "fetch",
            vec![String::from("t")],
            Outcome::Denied,
        )
        .unwrap();
        assert!(!missing.exists(), "the log never creates the vault root");
        assert_eq!(read_log(&missing).unwrap(), (Vec::new(), 0));
        record(
            &dir.0,
            session(),
            "fetch",
            vec![String::from("token")],
            Outcome::Allowed,
        )
        .unwrap();
        record(
            &dir.0,
            Caller::Broker {
                purpose: String::from("egress"),
            },
            "read",
            vec![String::from("egress-x-1")],
            Outcome::NotFound,
        )
        .unwrap();
        let path = dir.0.join(ACCESS_LOG);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let (accesses, unreadable) = read_log(&dir.0).unwrap();
        assert_eq!(unreadable, 0);
        let [first, second] = accesses.as_slice() else {
            unreachable!("{accesses:?}");
        };
        assert_eq!(
            (
                first.caller.clone(),
                first.action.as_str(),
                first.names.clone(),
                first.outcome
            ),
            (
                session(),
                "fetch",
                vec![String::from("token")],
                Outcome::Allowed
            )
        );
        assert!(first.at > 1_700_000_000);
        assert_eq!(
            (
                second.caller.clone(),
                second.action.as_str(),
                second.outcome
            ),
            (
                Caller::Broker {
                    purpose: String::from("egress")
                },
                "read",
                Outcome::NotFound
            )
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"caller\":\"session\""), "{text}");
        std::fs::write(&path, format!("{text}not json\n\n")).unwrap();
        assert_eq!(read_log(&dir.0).unwrap().1, 1);
        // A log that cannot be written or read is an error, never a silence.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(
            record(&dir.0, session(), "fetch", Vec::new(), Outcome::Allowed),
            Err(Error::VaultAccessLog { .. })
        ));
        assert!(matches!(
            read_log(&dir.0),
            Err(Error::VaultAccessLog { .. })
        ));
        assert!(matches!(
            record(
                &dir.0,
                Caller::Broker {
                    purpose: String::from("egress"),
                },
                "read",
                Vec::new(),
                Outcome::Allowed,
            ),
            Err(Error::VaultAccessLog { .. })
        ));
        assert!(now() > 1_700_000_000);
    }

    /// An access by `cell` at `at`, refused, of `name`.
    fn refused(cell: &str, name: &str, at: u64) -> Access {
        Access {
            at,
            caller: Caller::Session {
                uid: 7,
                cell: cell.to_owned(),
            },
            action: String::from("store"),
            names: vec![name.to_owned()],
            outcome: Outcome::Denied,
            size: None,
            found: None,
            run: None,
            alike: None,
            last: None,
        }
    }

    /// How many accesses `lines` stand for.
    fn stands_for(lines: &[Access]) -> u64 {
        lines.iter().map(|line| line.alike.unwrap_or(1)).sum()
    }

    /// Asking for the same thing over and over, whatever names are asked
    /// for, takes one line past the first few in an hour, which counts them
    /// all and says when the last was. Another's accesses have their own
    /// lines, and so do the same one's an hour later.
    #[test]
    fn many_accesses_alike_share_a_line_that_counts_them() {
        let dir = scratch("access-alike");
        let lately = Mutex::new(Lately::default());
        let start = Instant::now();
        let write = |access: &Access, now| write_counting(&dir.0, access, &lately, now).unwrap();
        for n in 0..999 {
            write(&refused("cell-a", &format!("name-{n}"), 10 + n), start);
        }
        write(&refused("cell-b", "name", 5000), start);
        write(&refused("cell-a", "name", 6000), start);
        let (lines, unreadable) = read_log(&dir.0).unwrap();
        assert_eq!((lines.len(), unreadable), (64 + 1 + 1, 0));
        assert_eq!(stands_for(&lines), 1001, "each is written");
        let shared = lines.get(64).unwrap();
        assert_eq!((shared.alike, shared.last), (Some(936), Some(6000)));
        assert_eq!((shared.at, shared.latest()), (10 + 64, 6000));
        let said = describe(shared);
        assert!(
            said.ends_with(
                "store denied, and 935 more like it, whatever the name, up to 1970-01-01T01:40:00Z"
            ),
            "it doesn't say how many it stands for"
        );
        assert_eq!(lines.last().unwrap().alike, None, "another's has its own");
        let later = start.checked_add(ALIKE_WITHIN).unwrap();
        write(&refused("cell-a", "name", 9000), later);
        let (again, _) = read_log(&dir.0).unwrap();
        assert_eq!(again.len(), lines.len() + 1);
        assert_eq!(again.last().unwrap().alike, None, "an hour later too");
    }

    /// What the broker says a refused read was for is whatever it was asked
    /// with, so it doesn't make a kind of its own. What it was given is told
    /// apart by what for, and by name.
    #[test]
    fn what_a_refused_read_was_for_makes_no_kind_of_its_own() {
        let root = Path::new("/vault");
        let by = |purpose: &str, outcome| Access {
            caller: Caller::Broker {
                purpose: purpose.to_owned(),
            },
            outcome,
            ..refused("", "name", 1)
        };
        let denied = |purpose| kind(root, &by(purpose, Outcome::Denied));
        let allowed = |purpose| kind(root, &by(purpose, Outcome::Allowed));
        assert_eq!(denied("one"), denied("two"));
        assert_ne!(allowed("one"), allowed("two"));
        let another = Access {
            names: vec![String::from("another")],
            ..by("one", Outcome::Allowed)
        };
        assert_ne!(kind(root, &another), allowed("one"), "by name");
        let authority = Access {
            caller: Caller::Authority {
                purpose: String::from("one"),
            },
            ..by("one", Outcome::Denied)
        };
        assert_ne!(kind(root, &authority), denied("one"));
        assert_ne!(
            kind(Path::new("/other"), &authority),
            kind(root, &authority)
        );
    }

    /// Checks that found a secret are counted apart from those that found
    /// none, so one right guess among many wrong ones has its own line.
    #[test]
    fn a_check_that_found_a_secret_is_told_from_those_that_didnt() {
        let dir = scratch("access-found");
        let lately = Mutex::new(Lately::default());
        let now = Instant::now();
        let check = |found| Access {
            action: CHECK_ACTION.to_owned(),
            names: Vec::new(),
            outcome: Outcome::Allowed,
            found: Some(found),
            ..refused("cell-a", "", 1)
        };
        for _ in 0..200 {
            write_counting(&dir.0, &check(false), &lately, now).unwrap();
        }
        write_counting(&dir.0, &check(true), &lately, now).unwrap();
        let (lines, _) = read_log(&dir.0).unwrap();
        let (right, wrong): (Vec<Access>, Vec<Access>) =
            lines.into_iter().partition(|line| line.found == Some(true));
        assert_eq!((right.len(), stands_for(&wrong)), (1, 200));
    }

    /// No access goes ahead unwritten, however many were like it: while the
    /// log can't be written each one fails, and once it can the count goes on
    /// from what was written.
    #[test]
    fn an_access_that_cant_be_written_fails_however_many_were_like_it() {
        let dir = scratch("access-unwritten");
        let lately = Mutex::new(Lately::default());
        let now = Instant::now();
        let read = Access {
            outcome: Outcome::Allowed,
            ..refused("cell-a", "name", 1)
        };
        let write = || write_counting(&dir.0, &read, &lately, now);
        let (path, aside) = (dir.0.join(ACCESS_LOG), dir.0.join("aside"));
        let mut counted = 0;
        for written in [10, 60, 30] {
            for _ in 0..written {
                write().unwrap();
            }
            counted += written;
            std::fs::rename(&path, &aside).unwrap();
            std::fs::create_dir(&path).unwrap();
            for _ in 0..100 {
                assert!(write().is_err(), "{counted} written before");
            }
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(&aside, &path).unwrap();
            assert_eq!(stands_for(&read_log(&dir.0).unwrap().0), counted);
        }
    }

    /// A line cut short before the log moved is lost alone: the first line
    /// after it reads.
    #[test]
    fn a_line_cut_short_before_the_log_moved_is_lost_alone() {
        let dir = scratch("access-torn-moved");
        let path = dir.0.join(ACCESS_LOG);
        std::fs::write(crate::audit_log::older(&path), "{\"at\":1,\"cal").unwrap();
        let lately = Mutex::new(Lately::default());
        write_counting(&dir.0, &refused("cell-a", "n", 5), &lately, Instant::now()).unwrap();
        let (lines, unreadable) = read_log(&dir.0).unwrap();
        assert_eq!((lines.len(), unreadable), (1, 1));
    }

    /// Two processes counting the same kind in one log each keep their own
    /// line, and neither writes over the other's.
    #[test]
    fn two_that_count_in_one_log_keep_their_own_lines() {
        let dir = scratch("access-two");
        let now = Instant::now();
        let both = [Mutex::new(Lately::default()), Mutex::new(Lately::default())];
        for _ in 0..100 {
            for lately in &both {
                write_counting(&dir.0, &refused("cell-a", "n", 1), lately, now).unwrap();
            }
        }
        let (lines, unreadable) = read_log(&dir.0).unwrap();
        assert_eq!((lines.len(), unreadable), (2 * 65, 0));
        assert_eq!(stands_for(&lines), 200);
    }

    /// The last lines are the last by when, so a line still counting is
    /// among them however many began after it.
    #[test]
    fn a_line_still_counting_is_among_the_last() {
        let dir = scratch("access-recent");
        let mut config = owner_config(None);
        config.vault.root.clone_from(&dir.0);
        let lately = Mutex::new(Lately::default());
        let write = |cell: &str, at| {
            write_counting(&dir.0, &refused(cell, "n", at), &lately, Instant::now()).unwrap();
        };
        for at in 1..=65 {
            write("cell-a", at);
        }
        write("cell-b", 100);
        write("cell-a", 200);
        let last = recent(&config, 1).unwrap();
        assert!(last.contains("cell-a") && last.contains("1 more"), "{last}");
    }

    /// Once the log has moved, with the line that counted in its older copy,
    /// the count starts again on a line in the log.
    #[test]
    fn a_count_starts_again_once_its_line_has_moved() {
        let dir = scratch("access-moved");
        let lately = Mutex::new(Lately::default());
        let now = Instant::now();
        let write = || write_counting(&dir.0, &refused("cell-a", "n", 1), &lately, now).unwrap();
        for _ in 0..70 {
            write();
        }
        let path = dir.0.join(ACCESS_LOG);
        std::fs::rename(&path, crate::audit_log::older(&path)).unwrap();
        std::fs::write(&path, "").unwrap();
        for _ in 0..5 {
            write();
        }
        let (lines, _) = read_log(&dir.0).unwrap();
        assert_eq!((lines.len(), stands_for(&lines)), (64 + 2, 75));
        assert_eq!(lines.last().unwrap().alike, Some(5));
    }

    /// The kinds counted are bounded: past that an access has its line, and
    /// those an hour old make room.
    #[test]
    fn the_kinds_counted_are_bounded() {
        let mut lately = Lately::default();
        let start = Instant::now();
        for n in 0..MAX_KINDS {
            assert!(lately.of(n.to_string(), start).is_some());
        }
        assert!(lately.of(String::from("one more"), start).is_none());
        assert!(lately.of(String::from("0"), start).is_some(), "one it has");
        assert_eq!(lately.0.len(), MAX_KINDS);
        let later = start.checked_add(ALIKE_WITHIN).unwrap();
        assert!(lately.of(String::from("one more"), later).is_some());
        assert_eq!(lately.0.len(), 1);
        // Past that, each has its line.
        let dir = scratch("access-kinds");
        let full = Mutex::new(Lately(
            (0..MAX_KINDS)
                .map(|n| {
                    let alike = Alike {
                        since: start,
                        own: 0,
                        shared: None,
                    };
                    (n.to_string(), alike)
                })
                .collect(),
        ));
        for _ in 0..100 {
            write_counting(&dir.0, &refused("cell-a", "n", 1), &full, start).unwrap();
        }
        assert_eq!(read_log(&dir.0).unwrap().0.len(), 100);
    }

    #[test]
    fn only_secret_names_are_listed_as_stored() {
        let dir = scratch("access-stored");
        assert!(stored_names(&dir.0.join("missing")).unwrap().is_empty());
        for name in ["token", "a-key", ".access.log", "not.a.name"] {
            std::fs::write(dir.0.join(name), b"x").unwrap();
        }
        std::fs::create_dir(dir.0.join("subdir")).unwrap();
        assert_eq!(stored_names(&dir.0).unwrap(), ["a-key", "token"]);
        let file = dir.0.join("token");
        assert!(matches!(
            stored_names(&file),
            Err(Error::VaultAccessLog { .. })
        ));
    }

    #[test]
    fn the_owner_sees_every_credential_and_who_may_reach_it() {
        let dir = scratch("access-report");
        let mut config = owner_config(None);
        config.vault.root = dir.0.join("vault");
        config.channel_accounts = vec![crate::ChannelAccountSpec {
            channel: String::from("mail"),
            label: String::from("work"),
            secret: "mail-work".parse().unwrap(),
        }];
        config.egress.grants = vec![String::from("api.example.com:443")];
        let key = MasterKey::generate().unwrap();
        let vault = SealedVault::open(&config.vault.root, &key).unwrap();
        for name in ["token", "orphan", "search-brave", "keeper-released"] {
            vault
                .store(
                    &name.parse().unwrap(),
                    &Secret::new(b"hidden-value".to_vec()).unwrap(),
                )
                .unwrap();
        }
        record(
            &config.vault.root,
            session(),
            "store",
            vec![String::from("token")],
            Outcome::Allowed,
        )
        .unwrap();
        let shown = command(&config, &[]).unwrap();
        assert!(
            !shown.contains("warning"),
            "a clean log brings no warning: {shown}"
        );
        assert!(
            shown.contains(": 4 stored, 2 configured; values are never shown"),
            "{shown}"
        );
        assert!(shown.contains("  last access: "), "{shown}");
        assert!(
            shown.contains("session uid 1000 (cell-a) store allowed"),
            "{shown}"
        );
        assert!(
            shown.contains(
                "mail-work (not stored)\n  the broker holds it for channel account mail:work"
            ),
            "{shown}"
        );
        assert!(
            shown.contains("egress-api-example-com-443 (not stored)\n  the broker swaps it into egress to api.example.com:443"),
            "{shown}"
        );
        for said in [
            "orphan (stored)\n  nothing uses it: no account or egress names it. If an agent stored it, replies to a channel and files it gives you may still be checked for it",
            "token (stored)\n  nothing uses it",
            "keeper-released (stored)\n  the keeper's own list",
            "search-brave (stored)\n  kept for a key only the egress authority reads",
        ] {
            assert!(shown.contains(said), "{shown}");
        }
        assert!(!shown.contains("hidden-value"), "values are never shown");
        let log = command(&config, &["log"]).unwrap();
        assert!(
            !log.contains("warning"),
            "a clean log brings no warning: {log}"
        );
        assert!(log.ends_with("store allowed: token"), "{log}");
        assert_eq!(
            command(&config, &["log", "0"]).unwrap(),
            "no vault accesses recorded"
        );
        for bad in [&["nope"][..], &["log", "x"], &["log", "1", "2"]] {
            assert!(
                matches!(command(&config, bad), Err(Error::Usage { .. })),
                "{bad:?}"
            );
        }
        std::fs::write(config.vault.root.join(ACCESS_LOG), b"garbage\n").unwrap();
        assert!(
            report(&config)
                .unwrap()
                .ends_with("warning: 1 unreadable line(s) in the access log")
        );
        assert!(
            recent(&config, 5)
                .unwrap()
                .ends_with("warning: 1 unreadable line(s) in the access log")
        );
    }

    /// A check's line says who asked, how long the text was and what came
    /// of it, reads back, names nothing, and a line without those fields,
    /// from before checks, still reads.
    #[test]
    fn a_check_is_one_line_with_its_size_and_answer() {
        let dir = scratch("access-check");
        let broker = Caller::Broker {
            purpose: String::from("harness-check"),
        };
        let cell: hatchling_core::CellId = "run-1".parse().unwrap();
        record_check(
            &dir.0,
            broker.clone(),
            Some(&cell),
            7,
            Some(true),
            Outcome::Allowed,
        )
        .unwrap();
        record(&dir.0, broker, "read", Vec::new(), Outcome::Allowed).unwrap();
        let (accesses, unreadable) = read_log(&dir.0).unwrap();
        assert_eq!(unreadable, 0);
        let [check, read] = accesses.as_slice() else {
            unreachable!("{accesses:?}");
        };
        assert_eq!(check.action, CHECK_ACTION);
        assert_eq!((check.size, check.found), (Some(7), Some(true)));
        assert_eq!(check.run.as_deref(), Some("run-1"));
        assert!(check.names.is_empty());
        assert_eq!((read.size, read.found), (None, None));
        let text = std::fs::read_to_string(dir.0.join(ACCESS_LOG)).unwrap();
        let (first, second) = text.split_once('\n').unwrap();
        assert!(first.contains(r#""size":7"#), "{text}");
        assert!(first.contains(r#""found":true"#), "{text}");
        assert!(!second.contains("size"), "{text}");
        assert!(!second.contains("run"), "{text}");
        assert!(text.ends_with('\n'), "{text}");
    }

    /// The spawner's ask for a room disk's key is its own line: said as
    /// the spawner's, and read back as written.
    #[test]
    fn a_spawners_line_is_the_spawners() {
        let by_spawner = Access {
            at: 0,
            caller: Caller::Spawner {
                purpose: String::from("room disk open"),
            },
            action: String::from("room-key"),
            names: vec![String::from("room disk image")],
            outcome: Outcome::Allowed,
            size: None,
            found: None,
            run: None,
            alike: None,
            last: None,
        };
        assert_eq!(
            describe(&by_spawner),
            "1970-01-01T00:00:00Z spawner (room disk open) room-key allowed"
        );
        let line = serde_json::to_string(&by_spawner).unwrap();
        assert!(line.contains(r#""caller":"spawner""#), "{line}");
        assert_eq!(
            serde_json::from_str::<Access>(&line).unwrap(),
            by_spawner,
            "a spawner's line doesn't read back"
        );
    }

    /// The broker's read of `name` at 0, which came to `outcome`.
    fn access(name: &str, outcome: Outcome) -> Access {
        Access {
            at: 0,
            caller: Caller::Broker {
                purpose: String::from("output-gate"),
            },
            action: String::from("read"),
            names: vec![name.to_owned()],
            outcome,
            size: None,
            found: None,
            run: None,
            alike: None,
            last: None,
        }
    }

    #[test]
    fn a_line_for_many_is_dated_by_its_last() {
        // A line that stands for many may come before one that's older than
        // the last of them.
        let shared = Access {
            at: 5,
            alike: Some(3),
            last: Some(9),
            ..access("a", Outcome::Allowed)
        };
        let older = Access {
            at: 7,
            ..access("a", Outcome::Denied)
        };
        assert!(describe(&shared).contains(", and 2 more like it up to "));
        // One that stands only for itself doesn't count any more.
        let alone = Access {
            alike: Some(1),
            ..access("a", Outcome::Allowed)
        };
        assert!(!describe(&alone).contains("more like it"));
        let both = [shared.clone(), older.clone()];
        assert_eq!(last_access(&both).get("a").map(|line| line.at), Some(5));
        // Refused, the others may have asked for any name: they don't say
        // when this one was last asked for.
        let refused = Access {
            outcome: Outcome::Denied,
            ..shared
        };
        let both = [older, refused];
        assert_eq!(last_access(&both).get("a").map(|line| line.at), Some(7));
    }

    #[test]
    fn each_part_of_the_view_says_one_thing() {
        assert_eq!(when(0), "1970-01-01T00:00:00Z");
        assert_eq!(when(u64::MAX), u64::MAX.to_string());
        let accesses = [
            access("a", Outcome::Denied),
            access("b", Outcome::NotFound),
            access("a", Outcome::Failed),
        ];
        let last = last_access(&accesses);
        assert_eq!(
            last.get("a").map(|access| access.outcome),
            Some(Outcome::Failed)
        );
        assert_eq!(
            last.get("b").map(|access| access.outcome),
            Some(Outcome::NotFound)
        );
        assert_eq!(
            describe(&accesses[0]),
            "1970-01-01T00:00:00Z broker (output-gate) read denied"
        );
        assert!(describe(&accesses[1]).ends_with("read not found"));
        assert!(describe(&accesses[2]).ends_with("read failed"));
        let by_authority = Access {
            caller: Caller::Authority {
                purpose: String::from("search"),
            },
            ..access("k", Outcome::Allowed)
        };
        assert_eq!(
            describe(&by_authority),
            "1970-01-01T00:00:00Z egress authority (search) read allowed"
        );
        let check = |found| Access {
            caller: Caller::Broker {
                purpose: String::from("harness-check"),
            },
            action: String::from(CHECK_ACTION),
            names: Vec::new(),
            size: Some(12),
            found,
            ..access("", Outcome::Allowed)
        };
        assert_eq!(
            describe(&check(Some(true))),
            "1970-01-01T00:00:00Z broker (harness-check) check allowed, 12 bytes, held a secret"
        );
        assert!(describe(&check(Some(false))).ends_with(", 12 bytes, held none"));
        assert!(describe(&check(None)).ends_with("check allowed, 12 bytes"));
        let in_a_run = Access {
            caller: Caller::Broker {
                purpose: String::from("typed-check"),
            },
            run: Some(String::from("run-1")),
            alike: None,
            last: None,
            ..check(Some(false))
        };
        assert_eq!(
            describe(&in_a_run),
            "1970-01-01T00:00:00Z broker (typed-check) check allowed, 12 bytes, held none, run of run-1"
        );
        assert_eq!(DEFAULT_LOG_LINES, 50);
    }
}
