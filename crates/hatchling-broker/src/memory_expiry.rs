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

/// Where memories are kept: what every chat shares, and beside the
/// conversations what each side chat kept separate has of its own (WO-082).
#[derive(Debug, Clone, Copy)]
pub struct Stores<'a> {
    /// The memory root: empty when memory is off.
    pub root: &'a Path,
    /// The conversation store: empty when no conversation is kept.
    pub conversation: &'a Path,
}

/// Removes every item of `stores` past its time at `now_secs`, and says how
/// many. None when memory is off (no root).
///
/// Which side chats have memories is read off the store's own entries, so
/// each one's go though the list of chats can't be read. Each place is
/// purged, whatever became of the others.
///
/// # Errors
///
/// When a place can't be opened, or a space can't be listed: the first.
pub fn purge(stores: Stores<'_>, now_secs: u64) -> Result<usize, hatchling_memory::Error> {
    let Stores { root, conversation } = stores;
    if root.as_os_str().is_empty() {
        return Ok(0);
    }
    let of = |place| crate::memory_sealed::open_published(place)?.purge_expired(now_secs);
    let mut removed = of(Place::shared(root));
    let chats = if conversation.as_os_str().is_empty() {
        Ok(std::collections::BTreeSet::new())
    } else {
        crate::memory_sealed::with_own(conversation)
    };
    let chats = chats.unwrap_or_else(|error| {
        tracing::warn!(%error, "which side chats have memories of their own can't be read: those past their time stay for now");
        std::collections::BTreeSet::new()
    });
    for chat in &chats {
        let gone = of(Place::of_chat(root, conversation, chat));
        removed = match (removed, gone) {
            (Ok(all), Ok(gone)) => Ok(all + gone),
            (Err(first), _) | (Ok(_), Err(first)) => Err(first),
        };
    }
    removed
}

/// Removes the memories in `stores` past their time now, then waits
/// [`EVERY`] with `wait`. A purge that fails is said, and tried again
/// after the wait.
pub fn purge_then_wait(stores: Stores<'_>, now_secs: u64, wait: &mut dyn FnMut(Duration)) {
    if let Err(error) = purge(stores, now_secs) {
        tracing::warn!(%error, "memories past their time couldn't be removed; trying again in an hour");
    }
    wait(EVERY);
}

/// Removes the memories in `stores` past their time, now and every
/// [`EVERY`], for as long as the broker runs.
pub fn purge_forever(stores: Stores<'_>) -> ! {
    loop {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        purge_then_wait(stores, now_secs, &mut std::thread::sleep);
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

    /// The memory root `root`, where no conversation is kept.
    fn alone(root: &Path) -> Stores<'_> {
        Stores {
            root,
            conversation: Path::new(""),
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
        assert_eq!(purge(alone(&root), 104).unwrap(), 0, "not yet");
        assert_eq!(purge(alone(&root), 105).unwrap(), 2, "one in each space");
        assert_eq!(purge(alone(&root), 105).unwrap(), 0, "gone, not hidden");
        for scope in [MemoryScope::User, MemoryScope::Session] {
            assert!(there(&root, &owner, &scope, "kept", 105));
        }
        assert_eq!(
            purge(alone(&root), u64::MAX).unwrap(),
            0,
            "what's kept for good stays"
        );
        assert!(there(&root, &owner, &MemoryScope::User, "kept", u64::MAX));
    }

    /// What a chat kept separate has of its own goes when its time has passed
    /// too (WO-082), whether or not the shared place could be purged.
    #[test]
    fn a_separate_chats_go_past_their_time_too() {
        let (scratch, root, owner) = kept("chats");
        let conversation = scratch.0.join("conversation");
        let chat = format!("chat-{:064x}", 1);
        let place = Place::of_chat(&root, &conversation, &chat);
        let writes = |name: &str, always| {
            crate::memory_sealed::open_published(place)
                .unwrap()
                .write(
                    &owner,
                    &MemoryScope::User,
                    &id(name),
                    name,
                    &[],
                    always,
                    100,
                )
                .unwrap();
        };
        writes("brief", RetentionPolicy::Ttl { ttl_secs: 5 });
        writes("kept", RetentionPolicy::Keep);
        let stores = Stores {
            root: &root,
            conversation: &conversation,
        };
        assert_eq!(purge(alone(&root), 105).unwrap(), 2);
        assert_eq!(purge(stores, 105).unwrap(), 1);
        assert_eq!(purge(stores, 105).unwrap(), 0);
        let store = crate::memory_sealed::open_published(place).unwrap();
        let kept = store.recall(&owner, &MemoryScope::User, &id("kept"), 105);
        assert!(kept.unwrap().is_some());
        writes("again", RetentionPolicy::Ttl { ttl_secs: 5 });
        // The shared place isn't one now.
        let sealed = crate::memory_sealed::sealed_root(&root);
        let aside = scratch.0.join("aside");
        std::fs::rename(&sealed, &aside).unwrap();
        std::fs::write(&sealed, b"x").unwrap();
        assert!(purge(stores, 105).is_err());
        std::fs::remove_file(&sealed).unwrap();
        std::fs::rename(&aside, &sealed).unwrap();
        assert_eq!(purge(stores, 105).unwrap(), 0, "it went all the same");
    }

    #[test]
    fn with_memory_off_nothing_is_opened() {
        assert_eq!(purge(alone(Path::new("")), u64::MAX).unwrap(), 0);
    }

    #[test]
    fn each_purge_is_followed_by_an_hours_wait_even_one_that_failed() {
        let (scratch, root, owner) = kept("step");
        let mut waits = Vec::new();
        purge_then_wait(alone(&root), 105, &mut |wait| waits.push(wait));
        assert_eq!(waits, [Duration::from_secs(3600)]);
        assert_eq!(
            purge(alone(&root), 105).unwrap(),
            0,
            "purged before the wait"
        );
        assert!(there(&root, &owner, &MemoryScope::User, "kept", 105));
        // A root that isn't a memory store's: the purge fails, and still
        // waits to try again.
        let file = scratch.0.join("not-a-store");
        std::fs::write(&file, b"x").unwrap();
        assert!(purge(alone(&file), 105).is_err());
        purge_then_wait(alone(&file), 105, &mut |wait| waits.push(wait));
        assert_eq!(waits.len(), 2);
    }
}
