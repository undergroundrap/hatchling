//! Memories past their time are removed, not only hidden.
//!
//! When the broker starts, and every [`EVERY`] after, each item whose time
//! to be kept has passed is removed from every space, not only one a
//! recall reads.
//!
//! Time is the system clock's. One that jumps ahead removes what's past
//! the time it says, for good: before, such an item was only hidden until
//! read.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::memory_sealed::Place;

/// How often memories past their time are removed.
pub const EVERY: Duration = Duration::from_secs(60 * 60);

/// Removes every item of the memory store at `root` past its time at
/// `now_secs`, and says how many. None when memory is off (no root).
///
/// # Errors
///
/// When the store can't be opened, or a space can't be listed.
pub fn purge(root: &Path, now_secs: u64) -> Result<usize, hatchling_memory::Error> {
    if root.as_os_str().is_empty() {
        return Ok(0);
    }
    crate::memory_sealed::open_published(Place::shared(root))?.purge_expired(now_secs)
}

/// Removes the memories at `root` past their time now, then waits
/// [`EVERY`] with `wait`. A purge that fails is said, and tried again
/// after the wait.
pub fn purge_then_wait(root: &Path, now_secs: u64, wait: &mut dyn FnMut(Duration)) {
    if let Err(error) = purge(root, now_secs) {
        tracing::warn!(%error, "memories past their time couldn't be removed; trying again in an hour");
    }
    wait(EVERY);
}

/// Removes the memories at `root` past their time, now and every
/// [`EVERY`], for as long as the broker runs.
pub fn purge_forever(root: &Path) -> ! {
    loop {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        purge_then_wait(root, now_secs, &mut std::thread::sleep);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use hatchling_memory::{MemoryId, MemoryPrincipal, MemoryScope, RetentionPolicy, SessionId};

    use super::*;

    fn me() -> MemoryPrincipal {
        MemoryPrincipal {
            peer_uid: 4242,
            session_id: SessionId::generate().unwrap(),
        }
    }

    fn id(text: &str) -> MemoryId {
        text.parse().unwrap()
    }

    /// A memory root of the test's own, holding a memory that's kept 5
    /// seconds from 100 and one that's kept for good, in two spaces.
    fn kept(name: &str) -> (crate::api_auth::tests::Scratch, PathBuf, MemoryPrincipal) {
        let scratch = crate::api_auth::tests::scratch(&format!("memory-expiry-{name}"));
        let root = scratch.0.join("memory");
        let store = crate::memory_sealed::open_published(Place::shared(&root)).unwrap();
        let owner = me();
        for scope in [MemoryScope::User, MemoryScope::Session] {
            store
                .write(
                    &owner,
                    &scope,
                    &id("brief"),
                    "brief",
                    &[],
                    RetentionPolicy::Ttl { ttl_secs: 5 },
                    100,
                )
                .unwrap();
            store
                .write(
                    &owner,
                    &scope,
                    &id("kept"),
                    "kept",
                    &[],
                    RetentionPolicy::Keep,
                    100,
                )
                .unwrap();
        }
        (scratch, root, owner)
    }

    /// Whether `owner`'s memory `name` in `scope` is still there at `now_secs`.
    fn there(
        root: &Path,
        owner: &MemoryPrincipal,
        scope: &MemoryScope,
        name: &str,
        now_secs: u64,
    ) -> bool {
        crate::memory_sealed::open_published(Place::shared(root))
            .unwrap()
            .recall(owner, scope, &id(name), now_secs)
            .unwrap()
            .is_some()
    }

    #[test]
    fn memories_past_their_time_are_removed_and_the_rest_kept() {
        let (_scratch, root, owner) = kept("purge");
        assert_eq!(purge(&root, 104).unwrap(), 0, "not yet");
        assert_eq!(purge(&root, 105).unwrap(), 2, "one in each space");
        assert_eq!(purge(&root, 105).unwrap(), 0, "gone, not hidden");
        for scope in [MemoryScope::User, MemoryScope::Session] {
            assert!(there(&root, &owner, &scope, "kept", 105));
        }
        assert_eq!(
            purge(&root, u64::MAX).unwrap(),
            0,
            "what's kept for good stays"
        );
        assert!(there(&root, &owner, &MemoryScope::User, "kept", u64::MAX));
    }

    #[test]
    fn with_memory_off_nothing_is_opened() {
        assert_eq!(purge(Path::new(""), u64::MAX).unwrap(), 0);
    }

    #[test]
    fn each_purge_is_followed_by_an_hours_wait_even_one_that_failed() {
        let (scratch, root, owner) = kept("step");
        let mut waits = Vec::new();
        purge_then_wait(&root, 105, &mut |wait| waits.push(wait));
        assert_eq!(waits, [Duration::from_secs(3600)]);
        assert_eq!(purge(&root, 105).unwrap(), 0, "purged before the wait");
        assert!(there(&root, &owner, &MemoryScope::User, "kept", 105));
        // A root that isn't a memory store's: the purge fails, and still
        // waits to try again.
        let file = scratch.0.join("not-a-store");
        std::fs::write(&file, b"x").unwrap();
        assert!(purge(&file, 105).is_err());
        purge_then_wait(&file, 105, &mut |wait| waits.push(wait));
        assert_eq!(waits.len(), 2);
    }
}
