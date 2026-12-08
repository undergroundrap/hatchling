//! Which of the owner's messages a background run may be given (#806).
//!
//! A message goes to the model server its run called, as the owner had
//! chosen it. A background run starts later, on whichever server is chosen
//! by then, and nobody is there to ask. So it's given only:
//! - messages that went to the server it calls;
//! - any, when that server is on this machine: they don't leave it;
//! - any, when the owner said so for that server ([`set`]).
//!
//! One whose server isn't known, as from before this was kept, is treated
//! as having gone to none. The owner's own chat isn't held to this:
//! switching it to another model is their act.
//!
//! What the owner allows is kept in the broker-owned owner directory, as
//! the memory mode is: written whole beside and put in place. No file, or
//! one that doesn't read, allows nothing.

use std::collections::BTreeSet;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::config::SchedulerConfig;

/// The file in the owner directory that names the servers allowed.
pub const READS_FILE: &str = "background-reads.json";

/// The largest such file read.
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// One write at a time.
static WRITES: Mutex<()> = Mutex::new(());

/// The servers background runs may give any message, each a `host:port`.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Allowed {
    servers: BTreeSet<String>,
}

/// What's allowed in `owner_dir`: nothing when there's no file, or it
/// doesn't read (logged).
fn allowed_in(owner_dir: &Path) -> Allowed {
    let file = match std::fs::File::open(owner_dir.join(READS_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Allowed::default(),
        Err(error) => {
            tracing::error!(%error, "what background work may read can't be read: it's only what went to its own server");
            return Allowed::default();
        }
    };
    let mut text = Vec::new();
    let read = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut text);
    let whole = u64::try_from(text.len()).is_ok_and(|len| len <= MAX_FILE_BYTES);
    match serde_json::from_slice(&text) {
        Ok(allowed) if read.is_ok() && whole => allowed,
        _ => {
            tracing::error!(
                "what background work may read doesn't read: it's only what went to its own server"
            );
            Allowed::default()
        }
    }
}

/// Keeps whether background runs may give `server` any message: `allow`
/// for one of the operator's model servers.
///
/// # Errors
///
/// Why it couldn't be kept: scheduling keeps nothing
/// ([`std::io::ErrorKind::Unsupported`]), `server` to allow isn't one of the
/// operator's ([`std::io::ErrorKind::InvalidInput`]), or the write failed.
pub fn set(scheduler: &SchedulerConfig, server: &str, allow: bool) -> std::io::Result<()> {
    let refused = |kind, why| Err(std::io::Error::new(kind, why));
    if !scheduler.enabled() {
        return refused(
            std::io::ErrorKind::Unsupported,
            "scheduling is off: there's no place to keep what background work may read",
        );
    }
    if allow && !crate::model_choice::destinations(scheduler).contains(server) {
        return refused(
            std::io::ErrorKind::InvalidInput,
            "that isn't one of this install's model servers",
        );
    }
    let dir = scheduler.owner_dir();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut allowed = allowed_in(&dir);
    if allow {
        allowed.servers.insert(server.to_owned());
    } else {
        allowed.servers.remove(server);
    }
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let next = dir.join(format!("{READS_FILE}.next"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?
        .write_all(&serde_json::to_vec(&allowed)?)?;
    std::fs::rename(&next, dir.join(READS_FILE))
}

/// A background run, by the model server it calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    /// The server's `host:port`: none when there's no server to call.
    server: Option<String>,
    /// Whether it's on this machine.
    here: bool,
    /// Whether the owner lets it be given any message.
    allowed: bool,
}

impl Reader {
    /// One calling the server at `endpoint`, with what the owner allows
    /// where `scheduler` keeps it.
    #[must_use]
    pub fn at(scheduler: &SchedulerConfig, endpoint: Option<&str>) -> Self {
        let server = endpoint.and_then(crate::model_choice::destination);
        let allowed = scheduler.enabled()
            && server
                .as_ref()
                .is_some_and(|server| allowed_in(&scheduler.owner_dir()).servers.contains(server));
        // Plain HTTP has a destination only on this machine.
        let here = server.is_some() && endpoint.is_some_and(|at| at.starts_with("http://"));
        Self {
            server,
            here,
            allowed,
        }
    }

    /// Whether it may be given a message that went to the server `went_to`,
    /// empty when that isn't known.
    #[must_use]
    pub fn may_read(&self, went_to: &str) -> bool {
        self.server
            .as_deref()
            .is_some_and(|server| self.here || self.allowed || server == went_to)
    }

    /// The server's `host:port`, when it's elsewhere: the one the owner may
    /// allow, or not.
    #[must_use]
    pub fn elsewhere(&self) -> Option<&str> {
        self.server.as_deref().filter(|_| !self.here)
    }

    /// Whether the owner lets it be given any message.
    #[must_use]
    pub const fn allowed(&self) -> bool {
        self.allowed
    }
}

#[cfg(test)]
#[path = "background_reads_tests.rs"]
mod tests;
