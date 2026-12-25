//! When the owner last curated their memory (#865, #866): forgot a
//! memory, or saved their MEMORY file (WO-059).
//!
//! The threat is the owner's own words, said before, undoing what they
//! did since. The agent and the memory loop read the conversation: a fact
//! the owner forgot, or changed in their file, is still in its older
//! messages, and a keep from them, in the same words or others, would
//! bring it back or undo the change. So what's kept without the owner must
//! rest on words they said after their last curation: the loop's keeps
//! and corrections that cite only older messages wait for them.
//!
//! It's kept as the number the main chat's next exchange will have when
//! they curated, whichever chat they did it in: every exchange said there
//! before has a lower one, across new conversations. Each side chat numbers
//! its own (WO-078), and the loop reads the main chat alone. Kept beside the
//! owner's refusals, in their own directory.

use std::fs::{DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::sync::{Mutex, PoisonError};

use crate::config::SchedulerConfig;

/// The file it's kept in, in the owner's directory.
pub const CURATED_FILE: &str = "memory-curated.json";

/// Writes are one at a time.
static WRITES: Mutex<()> = Mutex::new(());

/// What the file holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Curated {
    /// Every exchange numbered below it was said before the last curation.
    before: u64,
}

/// The number below which every exchange was said before the owner last
/// curated their memory.
///
/// It's read where `scheduler` keeps their choices: none when they never
/// have, or scheduling keeps nothing. A file that doesn't read says every
/// exchange was: the strictest, so keeps wait.
#[must_use]
pub fn before(scheduler: &SchedulerConfig) -> Option<u64> {
    if !scheduler.enabled() {
        return None;
    }
    match std::fs::read(scheduler.owner_dir().join(CURATED_FILE)) {
        Ok(bytes) => Some(
            serde_json::from_slice::<Curated>(&bytes).map_or(u64::MAX, |curated| curated.before),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(u64::MAX),
    }
}

/// Keeps that the owner curated their memory when the conversation's next
/// exchange was to be `next`: never moved back.
///
/// # Errors
///
/// Why it couldn't be kept: scheduling keeps nothing
/// ([`std::io::ErrorKind::Unsupported`]), or the write failed.
pub fn mark(scheduler: &SchedulerConfig, next: u64) -> std::io::Result<()> {
    if !scheduler.enabled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "scheduling is off: there's no place to keep when memory was curated",
        ));
    }
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = scheduler.owner_dir();
    let kept = std::fs::read(dir.join(CURATED_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Curated>(&bytes).ok())
        .unwrap_or_default();
    if kept.before >= next {
        return Ok(());
    }
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let staged = dir.join(format!("{CURATED_FILE}.next"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&staged)?
        .write_all(&serde_json::to_vec(&Curated { before: next })?)?;
    std::fs::rename(&staged, dir.join(CURATED_FILE))
}

/// Keeps that the owner curated their memory now, as the main chat, in the
/// store `key` opens, numbers its next exchange, whichever chat's `config`
/// this is. Logged when it can't be.
pub fn mark_now(config: &crate::Config, key: &dyn hatchling_vault::OpensStores) {
    let Some(store) = crate::conversation_store::ConversationStore::of_main(config, key) else {
        return;
    };
    match store.next_number() {
        Ok(next) => {
            if let Err(error) = mark(&config.scheduler.owners(), next) {
                tracing::warn!(%error, "when the owner curated their memory wasn't kept: older words may be kept again without them");
            }
        }
        Err(error) => {
            tracing::warn!(%error, "the conversation couldn't be read to keep when the owner curated their memory");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheduling(name: &str) -> (SchedulerConfig, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-memory-curated-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut scheduler = crate::api_auth::tests::owner_config(None).scheduler;
        scheduler.root = dir.join("schedules");
        (scheduler, dir)
    }

    /// Never curated: none. Curated, the number kept; never moved back.
    /// A file that doesn't read: every exchange is before it.
    #[test]
    fn the_last_curation_is_kept_and_never_moves_back() {
        let (scheduler, dir) = scheduling("kept");
        assert_eq!(before(&scheduler), None);
        mark(&scheduler, 7).unwrap();
        assert_eq!(before(&scheduler), Some(7));
        mark(&scheduler, 3).unwrap();
        assert_eq!(before(&scheduler), Some(7), "never moved back");
        mark(&scheduler, 9).unwrap();
        assert_eq!(before(&scheduler), Some(9));
        std::fs::write(scheduler.owner_dir().join(CURATED_FILE), b"not json").unwrap();
        assert_eq!(before(&scheduler), Some(u64::MAX));
        mark(&scheduler, 2).unwrap();
        assert_eq!(before(&scheduler), Some(2), "started over");
        // One that can't be read at all is every exchange too.
        std::fs::remove_file(scheduler.owner_dir().join(CURATED_FILE)).unwrap();
        std::fs::create_dir(scheduler.owner_dir().join(CURATED_FILE)).unwrap();
        assert_eq!(before(&scheduler), Some(u64::MAX));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With scheduling off there's nowhere to keep it, and nothing is said.
    #[test]
    fn with_scheduling_off_nothing_is_kept() {
        let scheduler = crate::api_auth::tests::owner_config(None).scheduler;
        assert_eq!(before(&scheduler), None);
        assert_eq!(
            mark(&scheduler, 1).unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
    }
}
