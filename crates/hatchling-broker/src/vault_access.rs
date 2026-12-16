//! The vault's access log, and the owner's view of every credential
//! .
//!
//! Every credential access is one JSON [`Access`] line in
//! `<vault root>/.access.log`, mode `0600`, inside the owner-only vault
//! root: when, which caller (an agent session, by its kernel uid and the
//! cell id it gave, the broker or the egress authority reading for its own
//! purpose, or the spawner asking for a room disk's key), the action, the
//! names, and the outcome. Names only, never a value. The
//! leading dot keeps the log out of the store: no secret name can collide
//! with it, and migration and rekeying skip it.
//!
//! A check of a text ([`crate::held_check`]) touches every secret and names
//! none: its line says who asked, what for, in which cell's run when there
//! was one, when, how many bytes, and what came of it ([`record_check`]).
//! It's what shows repeated guesses at a secret, and whose they were.
//!
//! The log keeps its newest lines, so nobody may fill it: past
//! [`EACH_OF_A_KIND`] accesses alike in a minute, only their total is
//! written, as it doubles. A check that finds a secret always has its line.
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
        /// browser to fill (WO-031), or a check of whether a text holds a
        /// secret ([`crate::held_check::CheckFor::purpose`]). Lines from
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
    /// `fetch`, `store`, `remove`, `read` for the broker's own reads, or
    /// [`CHECK_ACTION`].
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
    /// How many alike there were by this one, within a minute: from here on
    /// only the total has a line, each time it doubles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alike: Option<u64>,
}

/// How many accesses of one kind in a minute have a line each.
pub const EACH_OF_A_KIND: u64 = 64;

/// How long accesses alike are counted together.
const ALIKE_WITHIN: Duration = Duration::from_secs(60);

/// The most kinds counted at once. One past that has a line each time.
const MAX_KINDS: usize = 4096;

/// What this process wrote lately, by kind.
static LATELY: Mutex<Lately> = Mutex::new(Lately(BTreeMap::new()));

/// Accesses of one kind: since when they're counted, and how many.
#[derive(Debug, Clone, Copy)]
struct Alike {
    since: Instant,
    count: u64,
}

/// Accesses counted by kind.
#[derive(Debug, Default)]
struct Lately(BTreeMap<String, Alike>);

/// Whether an access has a line of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// It has.
    Own,
    /// It has, and says it's this many alike.
    Total(u64),
    /// It hasn't: the line before said there may be more.
    Skipped,
}

impl Lately {
    /// Counts one more access of `kind`, at `now`.
    fn count(&mut self, kind: &str, now: Instant) -> Line {
        let over = |alike: &Alike| now.duration_since(alike.since) >= ALIKE_WITHIN;
        if !self.0.contains_key(kind) && self.0.len() >= MAX_KINDS {
            self.0.retain(|_, alike| !over(alike));
            if self.0.len() >= MAX_KINDS {
                return Line::Own;
            }
        }
        let alike = self.0.entry(kind.to_owned()).or_insert(Alike {
            since: now,
            count: 0,
        });
        if over(alike) {
            *alike = Alike {
                since: now,
                count: 0,
            };
        }
        alike.count = alike.count.saturating_add(1);
        if alike.count < EACH_OF_A_KIND {
            Line::Own
        } else if alike.count.is_power_of_two() {
            Line::Total(alike.count)
        } else {
            Line::Skipped
        }
    }
}

/// What accesses like `access`, in the log under `root`, have in common:
/// everything but when, and how large a check's text was. The names of one
/// that gave nothing are whatever was asked for, so they don't tell kinds
/// apart. None for a check that found a secret: each of those has its line.
fn kind(root: &Path, access: &Access) -> Option<String> {
    if access.found == Some(true) {
        return None;
    }
    let names = match access.outcome {
        Outcome::Denied | Outcome::Failed | Outcome::NotFound => &[],
        Outcome::Allowed => access.names.as_slice(),
    };
    Some(format!(
        "{root:?} {:?} {:?} {names:?} {:?} {:?} {:?}",
        access.caller, access.action, access.outcome, access.found, access.run
    ))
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
        Access {
            at: now(),
            caller,
            action: action.to_owned(),
            names,
            outcome,
            size: None,
            found: None,
            run: None,
            alike: None,
        },
    )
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
        Access {
            at: now(),
            caller,
            action: CHECK_ACTION.to_owned(),
            names: Vec::new(),
            outcome,
            size: Some(size),
            found,
            run: cell.map(|cell| cell.as_str().to_owned()),
            alike: None,
        },
    )
}

/// Appends `access` to the log under `root`, as one write: another
/// thread's line can't land inside it. The log is kept within a bound,
/// its older lines in its older copy ([`crate::audit_log`]), and one of
/// many alike may have no line of its own ([`Lately`]).
fn write(root: &Path, access: Access) -> Result<(), Error> {
    write_counting(root, access, &LATELY, Instant::now())
}

/// [`write`], counted in `lately` as of `now`.
fn write_counting(
    root: &Path,
    mut access: Access,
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
    let counts = || lately.lock().unwrap_or_else(PoisonError::into_inner);
    let counted = kind(root, &access);
    if let Some(alike) = &counted {
        match counts().count(alike, now) {
            Line::Own => {}
            Line::Total(count) => access.alike = Some(count),
            Line::Skipped => return Ok(()),
        }
    }
    let written = append(root, &access);
    // One that couldn't be written counts for nothing: the next is tried
    // too, so nothing goes ahead on lines that aren't there.
    if let (Err(_), Some(alike)) = (&written, &counted) {
        counts().0.remove(alike);
    }
    written
}

/// Appends `access` to the log under `root`.
fn append(root: &Path, access: &Access) -> Result<(), Error> {
    let line = serde_json::to_string(access).map_err(|e| Error::VaultAccessLog {
        reason: format!("cannot encode an access record: {e}"),
    })?;
    let path = root.join(ACCESS_LOG);
    crate::audit_log::append(&path, &line).map_err(|e| Error::VaultAccessLog {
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

/// Who may reach each name `config` mentions: the agent's grants, the
/// channel accounts the broker holds, the egress credentials it swaps in.
fn reach(config: &Config) -> BTreeMap<String, Vec<String>> {
    let mut reach: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut add = |name: String, who: String| reach.entry(name).or_default().push(who);
    for grant in &config.vault.grants {
        add(
            grant.name.as_str().to_owned(),
            format!(
                "agent sessions may {} it (scheduled runs and subagents only within that)",
                grant.action
            ),
        );
    }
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
    let mut last = BTreeMap::new();
    for access in accesses {
        for name in &access.names {
            last.insert(name.as_str(), access);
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
    if let Some(alike) = access.alike {
        let _ = write!(
            said,
            ", {alike} alike within a minute: past {EACH_OF_A_KIND}, only their total has a line"
        );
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
            None => lines.push(String::from(
                "  nothing may reach it: no grant, account or egress names it",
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

/// The last `count` accesses, oldest first.
///
/// # Errors
///
/// As [`read_log`].
pub fn recent(config: &Config, count: usize) -> Result<String, Error> {
    let (accesses, unreadable) = read_log(&config.vault.root)?;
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

    use hatchling_core::VaultAction;

    use super::*;
    use crate::api_auth::tests::{owner_config, scratch};

    fn session() -> Caller {
        Caller::Session {
            uid: 1000,
            cell: String::from("cell-a"),
        }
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
            std::thread::sleep(std::time::Duration::from_millis(200));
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

    /// An access by `cell`, refused, of `name`.
    fn refused(cell: &str, name: &str) -> Access {
        Access {
            at: 1,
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
        }
    }

    /// Nobody can push what came before out of the log by asking for the
    /// same thing over and over, whatever names they ask for: past the
    /// first few in a minute only the total has a line, as it doubles.
    /// Another's accesses have their own, and so do the same one's later.
    #[test]
    fn many_accesses_alike_have_a_line_for_their_total() {
        let dir = scratch("access-alike");
        let lately = Mutex::new(Lately::default());
        let start = Instant::now();
        let write = |access: Access, now| write_counting(&dir.0, access, &lately, now).unwrap();
        for n in 0..1000 {
            write(refused("cell-a", &format!("name-{n}")), start);
        }
        write(refused("cell-b", "name"), start);
        let (lines, _) = read_log(&dir.0).unwrap();
        let totals: Vec<u64> = lines.iter().filter_map(|line| line.alike).collect();
        assert_eq!(totals, [64, 128, 256, 512]);
        assert_eq!(
            lines.len(),
            63 + totals.len() + 1,
            "the other's has its own"
        );
        let later = start.checked_add(ALIKE_WITHIN).unwrap();
        write(refused("cell-a", "name"), later);
        let (again, _) = read_log(&dir.0).unwrap();
        assert_eq!(
            again.len(),
            lines.len() + 1,
            "a minute later it has its own"
        );
        assert_eq!(again.last().unwrap().alike, None);
    }

    /// A check that found a secret always has its line, however many there
    /// were: it's what shows a guess that was right.
    #[test]
    fn every_check_that_found_a_secret_has_its_line() {
        let dir = scratch("access-found");
        let lately = Mutex::new(Lately::default());
        let now = Instant::now();
        let check = |found| Access {
            action: CHECK_ACTION.to_owned(),
            names: Vec::new(),
            outcome: Outcome::Allowed,
            found: Some(found),
            ..refused("cell-a", "")
        };
        for _ in 0..200 {
            write_counting(&dir.0, check(true), &lately, now).unwrap();
            write_counting(&dir.0, check(false), &lately, now).unwrap();
        }
        let (lines, _) = read_log(&dir.0).unwrap();
        let of = |found| {
            lines
                .iter()
                .filter(|line| line.found == Some(found))
                .count()
        };
        assert_eq!((of(true), of(false)), (200, 65));
    }

    /// Reads of different secrets are different kinds: each has its line.
    /// A read that can't be recorded fails, however many came before it.
    #[test]
    fn reads_of_different_secrets_are_told_apart_and_none_goes_unwritten() {
        let dir = scratch("access-apart");
        let lately = Mutex::new(Lately::default());
        let now = Instant::now();
        let read = |name: &str| Access {
            outcome: Outcome::Allowed,
            ..refused("cell-a", name)
        };
        for n in 0..100 {
            write_counting(&dir.0, read(&format!("name-{n}")), &lately, now).unwrap();
        }
        assert_eq!(read_log(&dir.0).unwrap().0.len(), 100);
        let path = dir.0.join(ACCESS_LOG);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        for _ in 0..200 {
            assert!(write_counting(&dir.0, read("name"), &lately, now).is_err());
        }
    }

    /// The kinds counted are bounded: past that an access has its line, and
    /// those a minute old make room.
    #[test]
    fn the_kinds_counted_are_bounded() {
        let mut lately = Lately::default();
        let start = Instant::now();
        for n in 0..MAX_KINDS {
            assert_eq!(lately.count(&n.to_string(), start), Line::Own);
        }
        for _ in 0..200 {
            assert_eq!(lately.count("one more", start), Line::Own);
        }
        assert_eq!(lately.0.len(), MAX_KINDS);
        let later = start.checked_add(ALIKE_WITHIN).unwrap();
        assert_eq!(lately.count("one more", later), Line::Own);
        assert_eq!(lately.0.len(), 1);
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
        config.vault.grants = vec![crate::VaultGrant {
            action: VaultAction::Store,
            name: "token".parse().unwrap(),
        }];
        config.channel_accounts = vec![crate::ChannelAccountSpec {
            channel: String::from("mail"),
            label: String::from("work"),
            secret: "mail-work".parse().unwrap(),
        }];
        config.egress.grants = vec![String::from("api.example.com:443")];
        let key = MasterKey::generate().unwrap();
        let vault = SealedVault::open(&config.vault.root, &key).unwrap();
        for name in ["token", "orphan"] {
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
            shown.contains(": 2 stored, 3 configured; values are never shown"),
            "{shown}"
        );
        assert!(
            shown.contains("token (stored)\n  agent sessions may store it"),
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
        assert!(
            shown.contains("orphan (stored)\n  nothing may reach it"),
            "{shown}"
        );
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

    #[test]
    fn each_part_of_the_view_says_one_thing() {
        assert_eq!(when(0), "1970-01-01T00:00:00Z");
        assert_eq!(when(u64::MAX), u64::MAX.to_string());
        let access = |name: &str, outcome| Access {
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
        };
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
            ..check(Some(false))
        };
        assert_eq!(
            describe(&in_a_run),
            "1970-01-01T00:00:00Z broker (typed-check) check allowed, 12 bytes, held none, run of run-1"
        );
        let mut config = owner_config(None);
        config.vault.grants = vec![crate::VaultGrant {
            action: VaultAction::Store,
            name: "t".parse().unwrap(),
        }];
        assert_eq!(
            reach(&config).get("t").map(Vec::as_slice),
            Some(
                &[String::from(
                    "agent sessions may store it (scheduled runs and subagents only within that)"
                )][..]
            )
        );
        assert_eq!(DEFAULT_LOG_LINES, 50);
    }
}
