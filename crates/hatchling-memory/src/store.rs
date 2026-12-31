//! The broker-side memory store: each item kept by a [`Backing`], one JSON
//! file per item under a `0700` root ([`Files`]) or the broker's sealed
//! store (WO-047).
//!
//! Layout, bound to the broker-asserted [`MemoryPrincipal`]:
//!
//! ```text
//! <root>/user/<uid>/<id>.json
//! <root>/project/<uid>/<name>/<id>.json
//! <root>/session/<session-id>/<id>.json
//! ```
//!
//! The uid in the path is the kernel-authenticated peer, never the
//! agent's claimed identity: project A's `(uid, name)` namespace is a
//! different directory from project B's, so naming another project's
//! name cannot reach its items. Session namespaces are broker-minted
//! per connection.
//!
//! File discipline mirrors the vault: the root is created `0700` and
//! re-validated (mode + owner) on every open; item files are `0600`;
//! writes go through temp-write + fsync + rename so a crash never
//! leaves a torn item.
//!
//! There is deliberately no list, dump, or iterate operation. The
//! store answers scoped single-item reads
//! ([`MemoryStore::recall`]) and scoped tag reads
//! ([`MemoryStore::recall_by_tag`]); [`MemoryStore::purge_expired`]
//! walks the tree, but it is broker-side maintenance — like the
//! vault's one-shot migrate/rekey — never an agent-reachable op.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::backing::{Backing, Files, Space};
use crate::item::{
    MAX_CONTENT_BYTES, MAX_ENCODED_ITEM_BYTES, MemoryId, MemoryItem, MemoryPrincipal, MemoryScope,
    Tag, reply_encoded_len,
};
use crate::recall_index::{FoundIn, RecallAsk, RecallEntry, Recalled};
use crate::{Error, KeptRecord, RetentionPolicy, is_expired, owner_dir};

/// Whether `item` has a TTL and `now_secs` is past it: [`is_expired`]'s
/// answer read from the item's own fields through other code. An expired
/// item is hidden by `is_expired` alone, but deleted only when this agrees
/// (WO-024), so one changed operator can't delete a live or kept item.
fn past_its_ttl(item: &MemoryItem, now_secs: u64) -> bool {
    match item.retention {
        RetentionPolicy::Ttl { ttl_secs } => now_secs
            .checked_sub(item.created_at_secs)
            .is_some_and(|age| age >= ttl_secs),
        RetentionPolicy::Keep => false,
    }
}

/// One change to memory at a time, across every store this process opens
/// (#795): a rewrite reads, compares and writes under it, so no other
/// change lands between what it read and what it writes. A forget can't be
/// undone by a rewrite that read the memory before it, and a confirm the
/// owner made can't be overwritten by the memory loop's.
static CHANGING: Mutex<()> = Mutex::new(());

/// Whether the item `id` in `space` is gone though `backing` failed to
/// remove it with `error`: a backing may fail after it's taken out, as one
/// that keeps a list of its ids does when that list can't be written.
/// Read again under [`CHANGING`]; one that can't be read isn't said gone.
fn gone_after(backing: &dyn Backing, space: &Space, id: &MemoryId, error: &Error) -> bool {
    let gone = matches!(backing.get(space, id), Ok(None));
    if gone {
        tracing::error!(%error, memory_id = %id, "a memory was removed, with an error after");
    }
    gone
}

/// The version of the recall index a space keeps. Version 2 gives the
/// words of an entry without the characters the owner wouldn't see, and
/// measures what a run is given of them so; an index of version 1, a bare
/// list, is built again from the items. Version 3 measures them with a
/// marker that carries a code made inert too, so an index kept before is
/// built again. It also cuts titles in characters, not bytes (#1182):
/// no index of version 3 was released before that, so it needed no other.
/// Version 4 measures what a run is told of an item besides its words too,
/// and names the items that couldn't be read (#1538).
const INDEX_VERSION: u32 = 4;

/// A space's recall index as it's kept.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptIndex {
    version: u32,
    entries: Vec<RecallEntry>,
    unread: Vec<MemoryId>,
}

/// What a space's recall index says of its items.
#[derive(Debug, Default)]
struct Indexed {
    /// Each item's entry.
    entries: Vec<RecallEntry>,
    /// Those that couldn't be read, so they have none. A damaged one stays
    /// that way, but one sealed under the next key while a `rekey-vault` is
    /// half done reads again once it's finished, and nothing tells the two
    /// apart. So each is tried again whenever the index is used.
    unread: Vec<MemoryId>,
}

/// What a recall chooses from.
struct Among<'l> {
    entries: Vec<RecallEntry>,
    /// Whose each is, and the space it's in there.
    places: Vec<(Option<&'l Look>, Space)>,
    /// How many items it may have given can't be read.
    unread: usize,
}

/// [`KeptIndex`], to keep.
#[derive(serde::Serialize)]
struct KeepingIndex<'a> {
    version: u32,
    entries: &'a [RecallEntry],
    unread: &'a [MemoryId],
}

/// Holds [`CHANGING`] while a change is made. A change that panicked holding
/// it left no half-written item: each is written whole, so it's taken
/// again.
fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a rewrite of a memory did (#795).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Rewrite {
    /// It was as read, and it's rewritten.
    Done,
    /// It changed since it was read: nothing is written.
    Changed,
    /// It's gone: nothing is written.
    Gone,
}

/// The broker-owned memory store.
///
/// `MemoryStore` is `Sync`: the broker shares one across its
/// per-connection threads. Every method takes `&self`; the backing
/// serializes.
#[derive(Debug)]
pub struct MemoryStore {
    /// The validated `0700` root: the broker's own records beside the
    /// items (`sessions/`, `context/`) live under it.
    root: PathBuf,
    /// The uid the root (and its subdirectories) must be owned by.
    owner: u32,
    /// Where the items are kept.
    backing: Box<dyn Backing>,
}

/// Another chat's memories, for a run of one that may read them (#1494).
///
/// It gives what it's asked for, and has nothing that writes: not even what
/// reading a store of one's own does, which keeps an index it had to build
/// and lets go of what's past its time.
#[derive(Debug)]
pub struct Look {
    store: MemoryStore,
    /// The chat, as the owner is told of it.
    chat: String,
}

/// The other chats' memories a recall reads beside its own store's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Beside<'a> {
    /// Them.
    pub looks: &'a [Look],
    /// Whether its own come first, given just what they'd be without these.
    pub own_first: bool,
    /// Of the index's room, the bytes that these don't take.
    pub kept_back: usize,
}

impl Look {
    /// `store`, only to be read, which is `chat`'s.
    #[must_use]
    pub const fn new(store: MemoryStore, chat: String) -> Self {
        Self { store, chat }
    }

    /// The recall index of each of `spaces` as it is now, kept nowhere.
    fn indexes(&self, spaces: impl Iterator<Item = Space>) -> Result<Vec<(Space, Indexed)>, Error> {
        spaces
            .map(|space| {
                let (index, _) = self.store.index_now(&space)?;
                Ok((space, index))
            })
            .collect()
    }

    /// The items in `scopes` bound to `principal` that carry `tag` and
    /// haven't expired at `now_secs`, and whether that's all of them: one that
    /// can't be read is left out of them, and so is a scope whose can't be
    /// listed.
    #[must_use]
    pub fn items(
        &self,
        asked: (&MemoryPrincipal, &[MemoryScope]),
        tag: &Tag,
        now_secs: u64,
    ) -> (Vec<MemoryItem>, bool) {
        self.store.recall_readable(asked, tag, now_secs)
    }
}

impl MemoryStore {
    /// Opens (creating if absent) the store rooted at `root`, its items
    /// kept as files under it ([`Files`]).
    ///
    /// The root must be a directory with mode `0700` owned by the
    /// current uid — created that way if absent, verified if present.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotADirectory`], [`Error::InsecurePermissions`],
    /// or [`Error::Io`].
    pub fn open(root: &Path) -> Result<Self, Error> {
        Self::open_as(root, rustix::process::getuid().as_raw())
    }

    /// Opens the store rooted at `root`, its items kept by `backing`: the
    /// broker's sealed store (WO-047). The root is validated as
    /// [`open`](Self::open) validates it, for the records beside the items.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open).
    pub fn with_backing(root: &Path, backing: Box<dyn Backing>) -> Result<Self, Error> {
        let owner = rustix::process::getuid().as_raw();
        owner_dir::ensure_owner_only_dir(root, owner)?;
        Ok(Self {
            root: root.to_path_buf(),
            owner,
            backing,
        })
    }

    /// Opens the store, requiring the root to be owned by `owner`.
    /// Split out so tests exercise the ownership check hermetically.
    fn open_as(root: &Path, owner: u32) -> Result<Self, Error> {
        owner_dir::ensure_owner_only_dir(root, owner)?;
        tracing::debug!(store_root = %root.display(), "memory store opened");
        Ok(Self {
            root: root.to_path_buf(),
            owner,
            backing: Box::new(Files::new(root, owner)),
        })
    }

    /// The validated store root.
    pub(crate) fn memory_root(&self) -> &Path {
        &self.root
    }

    /// Ensures `dir` exists as an owner-only (`0700`) directory owned
    /// by the store owner. Used for broker-internal subdirectories
    /// (`sessions/`, `context/`).
    pub(crate) fn ensure_dir(&self, dir: &Path) -> Result<PathBuf, Error> {
        owner_dir::ensure_owner_only_dir(dir, self.owner)?;
        Ok(dir.to_path_buf())
    }

    /// Directory for broker-internal session records, with the same
    /// `0700` discipline as the root. Session records live beside the
    /// memory item tree: they are broker bookkeeping, not
    /// agent-readable memory.
    pub(crate) fn sessions_dir(&self) -> Result<PathBuf, Error> {
        self.ensure_dir(&self.root.join("sessions"))
    }

    /// Atomic raw write of `bytes` to `path`. Used for session
    /// records; memory items go through [`write`](Self::write).
    pub(crate) fn write_raw(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        owner_dir::write_atomic(dir, path, bytes)
    }

    /// Raw read of one record file. `Ok(None)` when absent.
    pub(crate) fn read_raw<T>(path: &Path) -> Result<Option<T>, Error>
    where
        T: for<'de> serde::Deserialize<'de>,
    {
        let Some(bytes) = owner_dir::read_bytes(path)? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Error::Corrupt)
    }

    /// The space for `principal` + `scope`.
    ///
    /// The binding is the authority: `User` → the peer uid,
    /// `Project(name)` → `(peer uid, name)`, `Session` → the
    /// broker-minted session id. The agent's scope request only
    /// selects which binding applies.
    fn space(principal: &MemoryPrincipal, scope: &MemoryScope) -> Space {
        Space::new(match scope {
            MemoryScope::User => vec![String::from("user"), principal.peer_uid.to_string()],
            MemoryScope::Project(name) => vec![
                String::from("project"),
                principal.peer_uid.to_string(),
                String::from(name.as_str()),
            ],
            MemoryScope::Session => vec![
                String::from("session"),
                String::from(principal.session_id.as_str()),
            ],
        })
    }

    /// The directory a scope's items are files in, under [`Files`]: for
    /// the tests that look at the files themselves.
    #[cfg(test)]
    fn scope_dir(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
    ) -> Result<PathBuf, Error> {
        let space = Self::space(principal, scope);
        let segments: Vec<&str> = space.segments().iter().map(String::as_str).collect();
        owner_dir::ensure_chain(&self.root, &segments, self.owner)
    }

    /// The file of `id` in `dir`, under [`Files`].
    #[cfg(test)]
    fn item_path(dir: &Path, id: &MemoryId) -> PathBuf {
        dir.join(format!("{}.json", id.as_str()))
    }

    /// The item kept for `id` in `space`, parsed; `None` when there's
    /// none. An item that isn't the one asked for is corrupt.
    fn read_item(&self, space: &Space, id: &MemoryId) -> Result<Option<MemoryItem>, Error> {
        let Some(bytes) = self.backing.get(space, id)? else {
            return Ok(None);
        };
        let item: MemoryItem = serde_json::from_slice(&bytes).map_err(|_| Error::Corrupt)?;
        if item.id != *id {
            return Err(Error::Corrupt);
        }
        Ok(Some(item))
    }

    /// Writes a memory item, broker-stamping the timestamps.
    ///
    /// `content` is bounded at [`MAX_CONTENT_BYTES`]; `tags` are
    /// validated. On overwrite of a live item, `created_at_secs` is
    /// preserved (TTL runs from creation); overwriting an expired or
    /// absent item starts fresh.
    ///
    /// The written item must fit a session frame when a reply carries
    /// it: its encoded size ([`reply_encoded_len`]) is bounded by
    /// [`MAX_ENCODED_ITEM_BYTES`], so every item the store accepts can
    /// be recalled. A refused write leaves any earlier item
    /// under the id untouched.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidName`] for a bad tag,
    /// [`Error::ContentTooLarge`] for oversize content,
    /// [`Error::EncodedTooLarge`] for an item too large once encoded, or
    /// [`Error::Io`].
    #[allow(clippy::too_many_arguments)]
    pub fn write(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        id: &MemoryId,
        content: &str,
        tags: &[Tag],
        retention: RetentionPolicy,
        now_secs: u64,
    ) -> Result<MemoryItem, Error> {
        self.put_item(
            principal, scope, id, content, tags, retention, now_secs, None,
        )
    }

    /// Keeps `content` under (`scope`, `id`), as the owner approved it,
    /// with `record`, where it came from, at `record`'s keeping time.
    ///
    /// The broker's alone, after the owner's approval: a run's writes go
    /// through [`write`](Self::write), which writes no record.
    ///
    /// # Errors
    ///
    /// As [`write`](Self::write).
    pub fn keep(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        id: &MemoryId,
        content: &str,
        tags: &[Tag],
        record: KeptRecord,
    ) -> Result<MemoryItem, Error> {
        let now_secs = record.kept_at_secs;
        self.put_item(
            principal,
            scope,
            id,
            content,
            tags,
            RetentionPolicy::Keep,
            now_secs,
            Some(record),
        )
    }

    /// Writes an item, with `record` or without one.
    #[allow(
        clippy::too_many_arguments,
        reason = "the item's fields, each its own: a struct would only rename them"
    )]
    fn put_item(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        id: &MemoryId,
        content: &str,
        tags: &[Tag],
        retention: RetentionPolicy,
        now_secs: u64,
        record: Option<KeptRecord>,
    ) -> Result<MemoryItem, Error> {
        if content.len() > MAX_CONTENT_BYTES {
            return Err(Error::ContentTooLarge {
                len: content.len(),
                max: MAX_CONTENT_BYTES,
            });
        }
        let space = Self::space(principal, scope);
        let _changing = changing();
        // Preserve the original creation time across overwrites: TTL
        // is measured from creation, not from the last edit.
        let created_at_secs = self
            .read_item(&space, id)
            .ok()
            .flatten()
            .filter(|existing| !is_expired(existing, now_secs))
            .map_or(now_secs, |existing| existing.created_at_secs);
        let item = MemoryItem {
            id: id.clone(),
            scope: scope.clone(),
            content: content.to_owned(),
            tags: tags.to_vec(),
            created_at_secs,
            updated_at_secs: now_secs,
            retention,
            record,
        };
        let bytes = serde_json::to_vec(&item).map_err(|_| Error::Corrupt)?;
        // The frame invariant: measure the item exactly as a reply will
        // carry it, and refuse what could not travel in one frame.
        let encoded = reply_encoded_len(&bytes)?;
        if encoded > MAX_ENCODED_ITEM_BYTES {
            return Err(Error::EncodedTooLarge {
                len: encoded,
                max: MAX_ENCODED_ITEM_BYTES,
            });
        }
        // The index first: a put that fails after it leaves an entry recall
        // skips or one that names this item's last words.
        self.reindex(&space, id, Some(RecallEntry::of(&item)))?;
        self.backing.put(&space, id, &bytes)?;
        tracing::info!(memory_id = %id, "stored memory item");
        Ok(item)
    }

    /// Recalls one item by id within the principal-bound scope.
    ///
    /// Returns `Ok(None)` when no item is stored under the id — or
    /// when the stored item expired: expired items are removed on
    /// sight and stop being recalled, even before
    /// [`purge_expired`](Self::purge_expired) runs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Corrupt`] for an unreadable item, or
    /// [`Error::Io`].
    pub fn recall(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        id: &MemoryId,
        now_secs: u64,
    ) -> Result<Option<MemoryItem>, Error> {
        let space = Self::space(principal, scope);
        let Some(item) = self.read_item(&space, id)? else {
            return Ok(None);
        };
        if is_expired(&item, now_secs) {
            // Expired on sight: remove so it can never be recalled,
            // then report absence. Best-effort: a racing purge may
            // have taken it first, and a failure here just means the
            // next recall (or purge) filters it again.
            let _ = self.remove_expired(&space, id, now_secs);
            tracing::debug!(memory_id = %id, "expired memory item purged on recall");
            return Ok(None);
        }
        Ok(Some(item))
    }

    /// Recalls all items carrying `tag` within the principal-bound
    /// scope, ordered by id.
    ///
    /// Scoped tag recall is not a bulk export: it cannot cross the
    /// scope boundary, and it returns only items the caller tagged.
    /// Expired items are filtered (and removed) like in
    /// [`recall`](Self::recall).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Corrupt`] for an unreadable item, or
    /// [`Error::Io`].
    pub fn recall_by_tag(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        tag: &Tag,
        now_secs: u64,
    ) -> Result<Vec<MemoryItem>, Error> {
        match self.recall_by_tag_with_unread(principal, scope, tag, now_secs)? {
            (items, unread) if unread.is_empty() => Ok(items),
            (_, _) => Err(Error::Corrupt),
        }
    }

    /// [`recall_by_tag`](Self::recall_by_tag), of what can be read, and the
    /// ids of what can't: a damaged item takes none of the others with it. The
    /// log names each, and it's tried again the next time.
    ///
    /// What an unread one is can't be told: it may carry `tag` or not, and be
    /// past its time. Whoever decides something by what isn't among the items
    /// has to ask whether any is unread first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] when the store fails to be read, and
    /// [`Error::Corrupt`] when the list of its items is damaged: nothing says
    /// then which it has.
    pub fn recall_by_tag_with_unread(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        tag: &Tag,
        now_secs: u64,
    ) -> Result<(Vec<MemoryItem>, Vec<MemoryId>), Error> {
        let space = Self::space(principal, scope);
        let (mut items, mut unread) = (Vec::new(), Vec::new());
        for id in self.backing.ids(&space)? {
            let item = match self.read_item(&space, &id) {
                Ok(Some(item)) => item,
                Ok(None) => continue,
                Err(Error::Corrupt) => {
                    tracing::error!(memory_id = %id, "a memory can't be read: it's left as it is");
                    unread.push(id);
                    continue;
                }
                Err(error) => return Err(error),
            };
            if is_expired(&item, now_secs) {
                let _ = self.remove_expired(&space, &id, now_secs);
                continue;
            }
            if item.tags.iter().any(|t| t == tag) {
                items.push(item);
            }
        }
        items.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        Ok((items, unread))
    }

    /// [`recall_by_tag`](Self::recall_by_tag) in each of `scopes`, of what can
    /// be read, and whether that's all of it. An item that can't be is passed
    /// over, and so is a scope whose can't be listed: the log says so. One
    /// past its time is left out, and nothing is written (#1538).
    #[must_use]
    pub fn recall_readable(
        &self,
        (principal, scopes): (&MemoryPrincipal, &[MemoryScope]),
        tag: &Tag,
        now_secs: u64,
    ) -> (Vec<MemoryItem>, bool) {
        let (mut items, mut is_all) = (Vec::new(), true);
        let mut unread = |error: Error| {
            tracing::warn!(%error, "some of what's remembered can't be looked through");
            is_all = false;
        };
        for scope in scopes {
            let space = Self::space(principal, scope);
            let ids = self.backing.ids(&space);
            for id in ids.map_err(&mut unread).unwrap_or_default() {
                let read = self.read_item(&space, &id).map_err(&mut unread);
                items.extend(read.ok().flatten().filter(|item| {
                    !is_expired(item, now_secs) && item.tags.iter().any(|kept| kept == tag)
                }));
            }
        }
        (items, is_all)
    }

    /// The recall index of `space`: kept, or built from its items when none
    /// is, or what's kept can't be read. Built under [`CHANGING`], so no
    /// change lands between the items it reads and the index it keeps.
    fn index_of(&self, space: &Space) -> Result<Indexed, Error> {
        let kept = self.kept_index(space)?;
        if let Some(index) = kept.filter(|index| index.unread.is_empty()) {
            return Ok(index);
        }
        let _changing = changing();
        self.index_held(space)
    }

    /// The recall index `space` keeps, if it's whole and of this version. One
    /// that's damaged or of another is none: it's built again from the items,
    /// and keeps none of them from being removed.
    fn kept_index(&self, space: &Space) -> Result<Option<Indexed>, Error> {
        let bytes = match self.backing.get_index(space) {
            Err(Error::Corrupt) => {
                tracing::warn!("a recall index is damaged: it's built again from the memories");
                None
            }
            read => read?,
        };
        Ok(bytes
            .and_then(|bytes| serde_json::from_slice::<KeptIndex>(&bytes).ok())
            .filter(|kept| kept.version == INDEX_VERSION)
            .map(|kept| Indexed {
                entries: kept.entries,
                unread: kept.unread,
            }))
    }

    /// [`index_of`](Self::index_of), by a change holding [`CHANGING`].
    fn index_held(&self, space: &Space) -> Result<Indexed, Error> {
        let (mut index, is_new) = self.index_now(space)?;
        if is_new {
            self.put_index(space, &mut index)?;
        }
        Ok(index)
    }

    /// The recall index of `space` as it is now, kept nowhere, and whether
    /// it's another than the one it keeps: built from its items when it keeps
    /// none, or with those in it that couldn't be read and now can.
    fn index_now(&self, space: &Space) -> Result<(Indexed, bool), Error> {
        let Some(mut index) = self.kept_index(space)? else {
            return Ok((self.index_built(space)?, true));
        };
        let unread = std::mem::take(&mut index.unread);
        let before = unread.len();
        for id in unread {
            match self.read_item(space, &id) {
                Ok(Some(item)) => {
                    tracing::info!(memory_id = %id, "a memory that couldn't be read can be again");
                    index.entries.push(RecallEntry::of(&item));
                }
                Ok(None) => {}
                // It was left out before, so whatever stops it now, the
                // others are still given.
                Err(_) => index.unread.push(id),
            }
        }
        let is_new = index.unread.len() != before;
        Ok((index, is_new))
    }

    /// The recall index of `space`, from its items. One that can't be read
    /// takes none of the others with it: it's named as unread, and stays as
    /// it is. A store that fails to be read is an error: nothing says then
    /// which of its items are good.
    fn index_built(&self, space: &Space) -> Result<Indexed, Error> {
        let mut index = Indexed::default();
        for id in self.backing.ids(space)? {
            match self.read_item(space, &id) {
                Ok(item) => index.entries.extend(item.as_ref().map(RecallEntry::of)),
                Err(Error::Corrupt) => {
                    tracing::error!(memory_id = %id, "a memory can't be read: no run is given it until it can be, and it's left as it is");
                    index.unread.push(id);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(index)
    }

    /// Keeps `index`, sorted by id, as `space`'s recall index.
    fn put_index(&self, space: &Space, index: &mut Indexed) -> Result<(), Error> {
        index
            .entries
            .sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        let bytes = serde_json::to_vec(&KeepingIndex {
            version: INDEX_VERSION,
            entries: &index.entries,
            unread: &index.unread,
        })
        .map_err(|_| Error::Corrupt)?;
        self.backing.put_index(space, &bytes)
    }

    /// Removes `id` from `space` when it's past its TTL as read under the
    /// lock (#795): an item written there since it was seen expired is
    /// the new one, read again here, and stays. Whether one was removed.
    fn remove_expired(&self, space: &Space, id: &MemoryId, now_secs: u64) -> Result<bool, Error> {
        let _changing = changing();
        let Some(item) = self.read_item(space, id)? else {
            return Ok(false);
        };
        if !past_its_ttl(&item, now_secs) || !self.backing.remove(space, id)? {
            return Ok(false);
        }
        self.reindex(space, id, None)?;
        Ok(true)
    }

    /// `space`'s recall index with `id`'s entry replaced by `entry`, or
    /// removed when there's none.
    fn reindex(
        &self,
        space: &Space,
        id: &MemoryId,
        entry: Option<RecallEntry>,
    ) -> Result<(), Error> {
        let mut index = self.index_held(space)?;
        index.entries.retain(|kept| kept.id != *id);
        index.unread.retain(|unread| unread != id);
        index.entries.extend(entry);
        self.put_index(space, &mut index)
    }

    /// Names `entry` in the index of `space` again, if it isn't: its item
    /// couldn't be removed after all.
    fn name_again(&self, space: &Space, entry: RecallEntry) {
        let id = entry.id.clone();
        let kept = self.kept_index(space).ok().flatten().unwrap_or_default();
        if kept.entries.iter().any(|kept| kept.id == id) {
            return;
        }
        if let Err(error) = self.reindex(space, &id, Some(entry)) {
            tracing::error!(%error, memory_id = %id, "a memory not removed is out of the recall index");
        }
    }

    /// What a run is given of the items carrying `tag` in `scopes`, at
    /// `now_secs`, as `ask` says (WO-048): the index within its index
    /// budget and the items given whole within its full budget, ranked by
    /// its words, or the one item it names. It reads each scope's recall
    /// index and then only the items it gives whole.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Corrupt`] for an unreadable item, or [`Error::Io`].
    pub fn recall_budgeted(
        &self,
        principal: &MemoryPrincipal,
        scopes: &[MemoryScope],
        tag: &Tag,
        now_secs: u64,
        ask: &RecallAsk<'_>,
    ) -> Result<Recalled, Error> {
        self.recall_beside(&Beside::default(), (principal, scopes), tag, now_secs, ask)
    }

    /// [`recall_budgeted`](Self::recall_budgeted), with what `beside` has
    /// (#1494) under the same budgets, ranked together: nothing is written
    /// there. One that can't be read is left out, and said in the log. A
    /// memory under an id that this store's has, or another's before it, is
    /// left out too, so an id names one alone.
    ///
    /// A memory that can't be read, of this store's or another's, is counted
    /// with those there's no room for, and the others are given (#1538).
    /// What it is can't be told, so one that would never be given, as it was
    /// replaced, is counted too.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] when this store fails to be read, and
    /// [`Error::Corrupt`] when its index must be built and the list of its
    /// items is damaged.
    pub fn recall_beside(
        &self,
        beside: &Beside<'_>,
        (principal, scopes): (&MemoryPrincipal, &[MemoryScope]),
        tag: &Tag,
        now_secs: u64,
        ask: &RecallAsk<'_>,
    ) -> Result<Recalled, Error> {
        let Among {
            entries,
            places,
            mut unread,
        } = self.among(beside, (principal, scopes), (tag, now_secs), ask.only)?;
        let elsewhere = crate::recall_index::Elsewhere {
            chats: places
                .iter()
                .map(|(look, _)| look.map(|look| look.chat.as_str()))
                .collect(),
            own_first: beside.own_first,
            kept_back: beside.kept_back,
        };
        let room = (ask.index_bytes, ask.full_bytes);
        let chosen = crate::recall_index::choose_beside(&entries, &elsewhere, ask.query, room);
        let mut items = Vec::new();
        for &position in &chosen.whole {
            let (Some(entry), Some((look, space))) = (entries.get(position), places.get(position))
            else {
                continue;
            };
            let store = look.map_or(self, |look| &look.store);
            let read = match store.read_item(space, &entry.id) {
                Ok(read) => read,
                Err(error) if look.is_some() || matches!(error, Error::Corrupt) => {
                    tracing::error!(%error, memory_id = %entry.id, "a memory can't be read: it isn't given");
                    unread += 1;
                    None
                }
                Err(error) => return Err(error),
            };
            // An entry whose item is gone, or changed to no longer be
            // recalled, is skipped.
            items.extend(read.filter(|item| {
                crate::recall_index::still_given(item, now_secs)
                    && item.tags.iter().any(|kept| kept == tag)
            }));
        }
        let index: Vec<RecallEntry> = chosen
            .index
            .iter()
            .filter_map(|&position| entries.get(position).cloned())
            .collect();
        let given = |id: &MemoryId| {
            index.iter().any(|entry| entry.id == *id) || items.iter().any(|item| item.id == *id)
        };
        let from = entries
            .iter()
            .zip(&places)
            .filter_map(|(entry, (look, _))| {
                look.filter(|_| given(&entry.id)).map(|look| FoundIn {
                    id: entry.id.clone(),
                    chat: look.chat.clone(),
                })
            });
        Ok(Recalled {
            waiting: Vec::new(),
            from: from.collect(),
            index,
            items,
            left_out: chosen.left_out.saturating_add(unread),
            subjects: chosen.subjects,
        })
    }

    /// What [`recall_beside`](Self::recall_beside) chooses from: the entries of
    /// the items carrying `tag` at `now_secs`, or of the one `only` names.
    fn among<'l>(
        &self,
        beside: &Beside<'l>,
        (principal, scopes): (&MemoryPrincipal, &[MemoryScope]),
        (tag, now_secs): (&Tag, u64),
        only: Option<&MemoryId>,
    ) -> Result<Among<'l>, Error> {
        let mut among = Among {
            entries: Vec::new(),
            places: Vec::new(),
            unread: 0,
        };
        let is_asked = |id: &MemoryId| only.is_none_or(|only| id == only);
        let asked = |entry: &RecallEntry| entry.recalled_by(tag, now_secs) && is_asked(&entry.id);
        for scope in scopes {
            let space = Self::space(principal, scope);
            let index = self.index_of(&space)?;
            among.unread += index.unread.iter().filter(|id| is_asked(id)).count();
            for entry in index.entries.into_iter().filter(asked) {
                among.entries.push(entry);
                among.places.push((None, space.clone()));
            }
        }
        for look in beside.looks {
            let spaces = scopes.iter().map(|scope| Self::space(principal, scope));
            let taken: std::collections::HashSet<MemoryId> =
                among.entries.iter().map(|entry| entry.id.clone()).collect();
            let indexes = look.indexes(spaces).unwrap_or_else(|error| {
                tracing::error!(%error, "the memories of a chat this one may read can't be read: none of them is given");
                Vec::new()
            });
            for (space, index) in indexes {
                among.unread += index.unread.iter().filter(|id| is_asked(id)).count();
                for entry in index.entries.into_iter().filter(asked) {
                    if !taken.contains(&entry.id) {
                        among.entries.push(entry);
                        among.places.push((Some(look), space.clone()));
                    }
                }
            }
        }
        Ok(among)
    }

    /// Rewrites the record of `as_read`, in the principal-bound scope, to
    /// `record`, keeping everything else as it was: only while the item is
    /// still as it was read (#795). The broker's alone, on the owner's word.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Corrupt`] for an unreadable item, or [`Error::Io`].
    pub fn rerecord(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        as_read: &MemoryItem,
        record: KeptRecord,
    ) -> Result<Rewrite, Error> {
        self.rewrite(principal, scope, as_read, |item| item.record = Some(record))
    }

    /// Rewrites the tags of `as_read`, in the principal-bound scope, to
    /// `tags`, keeping everything else as it was: its words, its times, its
    /// retention and its record. Only while the item is still as it was
    /// read (#795).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Corrupt`] for an unreadable item, or [`Error::Io`].
    pub fn retag(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        as_read: &MemoryItem,
        tags: &[Tag],
    ) -> Result<Rewrite, Error> {
        self.rewrite(principal, scope, as_read, |item| item.tags = tags.to_vec())
    }

    /// Changes the item `as_read` names by `change`, if it's still as it
    /// was read: compared and written in one step, under [`CHANGING`].
    fn rewrite(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        as_read: &MemoryItem,
        change: impl FnOnce(&mut MemoryItem),
    ) -> Result<Rewrite, Error> {
        let space = Self::space(principal, scope);
        let id = &as_read.id;
        let _changing = changing();
        let Some(mut item) = self.read_item(&space, id)? else {
            return Ok(Rewrite::Gone);
        };
        if item != *as_read {
            return Ok(Rewrite::Changed);
        }
        change(&mut item);
        let bytes = serde_json::to_vec(&item).map_err(|_| Error::Corrupt)?;
        self.reindex(&space, id, Some(RecallEntry::of(&item)))?;
        self.backing.put(&space, id, &bytes)?;
        Ok(Rewrite::Done)
    }

    /// Puts back `item`, removed earlier, as it was (WO-068): its words,
    /// tags, times, retention and record, in its scope bound to
    /// `principal`. `Ok(false)` when an item is under its id already, which
    /// is left as it is.
    ///
    /// The broker's alone, for a memory the owner restores: a run's writes
    /// go through [`write`](Self::write).
    ///
    /// # Errors
    ///
    /// As [`write`](Self::write).
    pub fn restore(&self, principal: &MemoryPrincipal, item: &MemoryItem) -> Result<bool, Error> {
        if item.content.len() > MAX_CONTENT_BYTES {
            return Err(Error::ContentTooLarge {
                len: item.content.len(),
                max: MAX_CONTENT_BYTES,
            });
        }
        let space = Self::space(principal, &item.scope);
        // The check that nothing is under the id and the writes are one
        // step, so a keep beside it can't be written over (#795).
        let _changing = changing();
        if self.read_item(&space, &item.id)?.is_some() {
            return Ok(false);
        }
        let bytes = serde_json::to_vec(item).map_err(|_| Error::Corrupt)?;
        let encoded = reply_encoded_len(&bytes)?;
        if encoded > MAX_ENCODED_ITEM_BYTES {
            return Err(Error::EncodedTooLarge {
                len: encoded,
                max: MAX_ENCODED_ITEM_BYTES,
            });
        }
        self.reindex(&space, &item.id, Some(RecallEntry::of(item)))?;
        self.backing.put(&space, &item.id, &bytes)?;
        tracing::info!(memory_id = %item.id, "restored memory item");
        Ok(true)
    }

    /// Removes the item under `id` in the principal-bound scope.
    /// Idempotent: removing a missing item reports `Ok(false)`. One the
    /// backing failed on after taking it out is removed all the same, and
    /// out of the index.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on failure: the item is still there then, unless
    /// the store failed at being asked for it again too.
    pub fn remove(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        id: &MemoryId,
    ) -> Result<bool, Error> {
        let space = Self::space(principal, scope);
        let _changing = changing();
        // Out of the index first, as in `remove_as_read`: when it can't be
        // written, the item is still there. No index kept, or a damaged one,
        // there's nothing to take it out of: the next is built from what's
        // there then, and so an item that can't be read is still removed.
        let named = self
            .kept_index(&space)?
            .and_then(|index| index.entries.into_iter().find(|entry| entry.id == *id));
        if let Some(entry) = &named {
            if let Err(error) = self.reindex(&space, id, None) {
                // It may be written all the same.
                self.name_again(&space, entry.clone());
                return Err(error);
            }
        }
        let removed = match self.backing.remove(&space, id) {
            Ok(removed) => removed,
            Err(error) if gone_after(self.backing.as_ref(), &space, id, &error) => true,
            Err(error) => {
                if let Some(entry) = named {
                    self.name_again(&space, entry);
                }
                return Err(error);
            }
        };
        if removed {
            tracing::info!(memory_id = %id, "removed memory item");
        }
        Ok(removed)
    }

    /// Removes `as_read` from its `scope` bound to `principal` if it's
    /// still as read, compared and removed in one step (#795): one
    /// rewritten since, as a correction does, is left as it is. One the
    /// backing failed on after taking it out is removed all the same.
    ///
    /// # Errors
    ///
    /// As [`remove`](Self::remove), and [`Error::Corrupt`] when what's
    /// under its id can't be read.
    pub fn remove_as_read(
        &self,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        as_read: &MemoryItem,
    ) -> Result<Rewrite, Error> {
        let space = Self::space(principal, scope);
        let id = &as_read.id;
        let _changing = changing();
        let Some(item) = self.read_item(&space, id)? else {
            return Ok(Rewrite::Gone);
        };
        if item != *as_read {
            return Ok(Rewrite::Changed);
        }
        // Out of the index first, as a recall's index lines are read from
        // it: removed or not, it's never named there without its item.
        if let Err(error) = self.reindex(&space, id, None) {
            // It may be written all the same.
            self.name_again(&space, RecallEntry::of(&item));
            return Err(error);
        }
        match self.backing.remove(&space, id) {
            Ok(true) => {
                tracing::info!(memory_id = %id, "removed memory item as read");
                Ok(Rewrite::Done)
            }
            Ok(false) => Ok(Rewrite::Gone),
            Err(error) if gone_after(self.backing.as_ref(), &space, id, &error) => {
                Ok(Rewrite::Done)
            }
            Err(error) => {
                self.name_again(&space, RecallEntry::of(&item));
                Err(error)
            }
        }
    }

    /// Removes every expired item in the store, returning the count.
    ///
    /// Broker-side maintenance, like the vault's one-shot
    /// migrate/rekey: it walks every space, but it is never exposed as
    /// an agent-reachable op. Items that cannot be read are left alone
    /// (an operator inspects those); only provably-expired items are
    /// removed. A space that can't be listed, or an item that can't be
    /// removed, is said and passed over: the rest are still purged.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on failure.
    pub fn purge_expired(&self, now_secs: u64) -> Result<usize, Error> {
        let mut purged = 0;
        for space in self.backing.spaces()? {
            let ids = match self.backing.ids(&space) {
                Ok(ids) => ids,
                Err(error) => {
                    tracing::warn!(%error, "a memory space couldn't be listed to purge; the rest are");
                    continue;
                }
            };
            for id in ids {
                match self.read_item(&space, &id) {
                    Ok(Some(item)) if is_expired(&item, now_secs) => {
                        match self.remove_expired(&space, &id, now_secs) {
                            Ok(true) => purged += 1,
                            Ok(false) => {}
                            Err(error) => tracing::warn!(
                                %error,
                                "removing a memory past its time failed partway; the rest are purged"
                            ),
                        }
                    }
                    // Live items stay; unreadable ones are an operator's
                    // problem, not the purger's.
                    Ok(_) | Err(_) => {}
                }
            }
        }
        if purged > 0 {
            tracing::info!(purged, "purged expired memory items");
        }
        Ok(purged)
    }
}

#[cfg(test)]
#[path = "look_tests.rs"]
mod look_tests;

#[cfg(test)]
#[path = "unread_tests.rs"]
mod unread_tests;

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    use std::str::FromStr as _;

    use super::*;
    use crate::item::{ProjectName, SessionId};

    fn test_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "hatchling-memory-store-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    /// A scope directory that can't be read fails a purge: it is never
    /// taken for one holding nothing.
    #[test]
    fn an_unreadable_scope_directory_is_an_error_not_empty() {
        let root = test_root("unreadable-scope");
        let store = MemoryStore::open(&root).unwrap();
        std::fs::write(root.join("user"), b"not a directory").unwrap();
        assert!(matches!(store.purge_expired(0), Err(Error::Io { .. })));
        assert!(Files::of_this_user(&root).spaces().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn principal(uid: u32, session: &str) -> MemoryPrincipal {
        MemoryPrincipal {
            peer_uid: uid,
            session_id: SessionId::from_str(session).unwrap(),
        }
    }

    fn write(
        store: &MemoryStore,
        principal: &MemoryPrincipal,
        scope: &MemoryScope,
        id: &str,
        content: &str,
        now: u64,
    ) -> MemoryItem {
        store
            .write(
                principal,
                scope,
                &MemoryId::from_str(id).unwrap(),
                content,
                &[],
                RetentionPolicy::Keep,
                now,
            )
            .unwrap()
    }

    /// Only `keep` writes a record, and keeps it as given; a run's write
    /// over a kept item replaces it with one that has none, no longer
    /// approved by the owner.
    #[test]
    fn keep_writes_the_record_and_a_runs_write_drops_it() {
        let root = test_root("kept-record");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(7, "sess-kept");
        let id = MemoryId::from_str("kept-1").unwrap();
        let record = KeptRecord::agent_words(Some(String::from("confirm-1")), None, None, 300);
        let kept = store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "Their cat is Biscuit.",
                &[],
                record.clone(),
            )
            .unwrap();
        assert_eq!((kept.created_at_secs, kept.updated_at_secs), (300, 300));
        assert_eq!(kept.retention, RetentionPolicy::Keep);
        let read = store
            .recall(&p, &MemoryScope::User, &id, 400)
            .unwrap()
            .unwrap();
        assert_eq!(read.record, Some(record));
        assert!(read.approved_by_owner());
        let replaced = write(
            &store,
            &p,
            &MemoryScope::User,
            "kept-1",
            "Changed by a run.",
            500,
        );
        assert_eq!(replaced.record, None);
        let read = store
            .recall(&p, &MemoryScope::User, &id, 600)
            .unwrap()
            .unwrap();
        assert!(!read.approved_by_owner());
        assert_eq!(
            read.created_at_secs, 300,
            "an overwrite keeps when it was made"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What a counted backing has done.
    #[derive(Debug, Default)]
    struct Counts {
        item_reads: std::sync::atomic::AtomicUsize,
        index_reads: std::sync::atomic::AtomicUsize,
    }

    /// A backing in memory that keeps a recall index and counts its reads.
    /// Items by their space's segments and their id.
    type Kept = std::collections::BTreeMap<(Vec<String>, String), Vec<u8>>;

    #[derive(Debug, Default)]
    struct Counted {
        items: Mutex<Kept>,
        index: Mutex<std::collections::BTreeMap<Vec<String>, Vec<u8>>>,
        counts: std::sync::Arc<Counts>,
        /// Fails each remove after taking the item out.
        torn: std::sync::atomic::AtomicBool,
        /// Fails each remove before taking anything out.
        refusing: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Fails each write of an index.
        full: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Fails the next write of an index after it's written.
        late: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// The index is damaged, until one is written.
        damaged: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl Backing for Counted {
        fn get(&self, space: &Space, id: &MemoryId) -> Result<Option<Vec<u8>>, Error> {
            self.counts
                .item_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self
                .items
                .lock()
                .unwrap()
                .get(&(space.segments().to_vec(), id.to_string()))
                .cloned())
        }

        fn put(&self, space: &Space, id: &MemoryId, bytes: &[u8]) -> Result<(), Error> {
            self.items
                .lock()
                .unwrap()
                .insert((space.segments().to_vec(), id.to_string()), bytes.to_vec());
            Ok(())
        }

        fn remove(&self, space: &Space, id: &MemoryId) -> Result<bool, Error> {
            if self.refusing.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::Io {
                    source: std::io::Error::other("refused"),
                });
            }
            let removed = self
                .items
                .lock()
                .unwrap()
                .remove(&(space.segments().to_vec(), id.to_string()))
                .is_some();
            if self.torn.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::Io {
                    source: std::io::Error::other("torn"),
                });
            }
            Ok(removed)
        }

        fn ids(&self, space: &Space) -> Result<Vec<MemoryId>, Error> {
            let segments = space.segments().to_vec();
            Ok(self
                .items
                .lock()
                .unwrap()
                .keys()
                .filter(|(kept, _)| *kept == segments)
                .map(|(_, id)| MemoryId::from_str(id).unwrap())
                .collect())
        }

        fn spaces(&self) -> Result<Vec<Space>, Error> {
            Ok(Vec::new())
        }

        fn get_index(&self, space: &Space) -> Result<Option<Vec<u8>>, Error> {
            self.counts
                .index_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.damaged.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::Corrupt);
            }
            Ok(self.index.lock().unwrap().get(space.segments()).cloned())
        }

        fn put_index(&self, space: &Space, bytes: &[u8]) -> Result<(), Error> {
            if self.full.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::Io {
                    source: std::io::Error::other("full"),
                });
            }
            self.index
                .lock()
                .unwrap()
                .insert(space.segments().to_vec(), bytes.to_vec());
            self.damaged
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if self.late.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::Io {
                    source: std::io::Error::other("late"),
                });
            }
            Ok(())
        }
    }

    /// A store over a counted backing, and its counts.
    fn counted(name: &str) -> (MemoryStore, std::sync::Arc<Counts>, PathBuf) {
        let root = test_root(name);
        let backing = Counted::default();
        let counts = std::sync::Arc::clone(&backing.counts);
        (
            MemoryStore::with_backing(&root, Box::new(backing)).unwrap(),
            counts,
            root,
        )
    }

    fn reads(counts: &Counts) -> (usize, usize) {
        use std::sync::atomic::Ordering::SeqCst;
        (
            counts.item_reads.swap(0, SeqCst),
            counts.index_reads.swap(0, SeqCst),
        )
    }

    /// A backing that fails after taking an item out: the item is removed
    /// all the same, by either remove, and the index names it no more.
    #[test]
    fn an_item_the_backing_failed_on_after_taking_it_out_is_removed() {
        let root = test_root("torn");
        let backing = Counted::default();
        backing
            .torn
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let store = MemoryStore::with_backing(&root, Box::new(backing)).unwrap();
        let p = principal(7, "sess-torn");
        let recall = Tag::from_str("recall").unwrap();
        for raw in ["kept-a", "kept-b"] {
            store
                .keep(
                    &p,
                    &MemoryScope::User,
                    &MemoryId::from_str(raw).unwrap(),
                    raw,
                    std::slice::from_ref(&recall),
                    KeptRecord::agent_words(None, None, None, 1),
                )
                .unwrap();
        }
        assert!(
            store
                .remove(
                    &p,
                    &MemoryScope::User,
                    &MemoryId::from_str("kept-a").unwrap()
                )
                .unwrap()
        );
        let b = store
            .recall(
                &p,
                &MemoryScope::User,
                &MemoryId::from_str("kept-b").unwrap(),
                5,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            store.remove_as_read(&p, &MemoryScope::User, &b).unwrap(),
            Rewrite::Done
        );
        let recalled = store
            .recall_budgeted(
                &p,
                &[MemoryScope::User],
                &recall,
                5,
                &RecallAsk {
                    query: &[],
                    only: None,
                    index_bytes: 3 * 1024,
                    full_bytes: 5 * 1024,
                },
            )
            .unwrap();
        assert!(recalled.index.is_empty(), "{:?}", recalled.index);
        assert!(recalled.items.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One that can't be read is named beside those that can, and is given
    /// again once it can be. Asked for all of them, there's an error (#1571).
    #[test]
    fn what_cant_be_read_is_named_beside_what_can() {
        let (store, _, root) = counted("with-unread");
        let p = principal(7, "sess-unread");
        let space = MemoryStore::space(&p, &MemoryScope::User);
        let [a, b, c] = ["kept-a", "kept-b", "kept-c"].map(|raw| MemoryId::from_str(raw).unwrap());
        let [recall, other] = ["recall", "other"].map(|raw| Tag::from_str(raw).unwrap());
        for (id, tag) in [(&a, &recall), (&b, &recall), (&c, &other)] {
            let from = KeptRecord::agent_words(None, None, None, 1);
            let tags = std::slice::from_ref(tag);
            store
                .keep(&p, &MemoryScope::User, id, "x", tags, from)
                .unwrap();
        }
        let read = || {
            let read = store.recall_by_tag_with_unread(&p, &MemoryScope::User, &recall, 5);
            let (items, unread) = read.unwrap();
            let ids: Vec<MemoryId> = items.into_iter().map(|item| item.id).collect();
            (ids, unread)
        };
        let all = || store.recall_by_tag(&p, &MemoryScope::User, &recall, 5);
        let whole = store.backing.get(&space, &b).unwrap().unwrap();
        store.backing.put(&space, &b, b"not an item").unwrap();
        assert_eq!(read(), (vec![a.clone()], vec![b.clone()]));
        assert!(matches!(all(), Err(Error::Corrupt)));
        store.backing.put(&space, &b, &whole).unwrap();
        assert_eq!(read(), (vec![a, b], Vec::new()));
        assert_eq!(all().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An index that can't be written: the remove fails with the item still
    /// there, so whoever is told so can ask again (#803). One that isn't
    /// there keeps no item, readable or not, from being removed.
    #[test]
    fn an_item_stays_when_the_index_cant_be_written() {
        let root = test_root("full");
        let backing = Counted::default();
        let full = std::sync::Arc::clone(&backing.full);
        let store = MemoryStore::with_backing(&root, Box::new(backing)).unwrap();
        let p = principal(7, "sess-full");
        let space = MemoryStore::space(&p, &MemoryScope::User);
        let recall = Tag::from_str("recall").unwrap();
        let [a, b, c] = ["kept-a", "kept-b", "kept-c"].map(|raw| MemoryId::from_str(raw).unwrap());
        for id in [&a, &b] {
            let from = KeptRecord::agent_words(None, None, None, 1);
            let tags = std::slice::from_ref(&recall);
            store
                .keep(&p, &MemoryScope::User, id, "x", tags, from)
                .unwrap();
        }
        let named = || {
            let entries = store.index_of(&space).unwrap();
            entries
                .entries
                .into_iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>()
        };
        full.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(store.remove(&p, &MemoryScope::User, &a).is_err());
        assert!(
            store
                .recall(&p, &MemoryScope::User, &a, 5)
                .unwrap()
                .is_some()
        );
        assert_eq!(named(), [a.clone(), b.clone()]);
        // Nothing of it in the index, there's none to write.
        assert!(!store.remove(&p, &MemoryScope::User, &c).unwrap());
        full.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(store.remove(&p, &MemoryScope::User, &a).unwrap());
        assert_eq!(named(), std::slice::from_ref(&b));
        // An index of no known version, and an item that can't be read.
        store.backing.put_index(&space, b"{}").unwrap();
        store.backing.put(&space, &c, b"not an item").unwrap();
        assert!(store.remove(&p, &MemoryScope::User, &c).unwrap());
        assert_eq!(named(), [b]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A backing that fails before taking an item out: neither remove says
    /// it's removed, and it's kept, and named in the index, as it was.
    #[test]
    fn an_item_the_backing_failed_on_before_taking_it_out_is_kept() {
        let root = test_root("refusing");
        let backing = Counted::default();
        backing
            .refusing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let store = MemoryStore::with_backing(&root, Box::new(backing)).unwrap();
        let p = principal(7, "sess-refusing");
        let recall = Tag::from_str("recall").unwrap();
        let id = MemoryId::from_str("kept-a").unwrap();
        store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "kept-a",
                std::slice::from_ref(&recall),
                KeptRecord::agent_words(None, None, None, 1),
            )
            .unwrap();
        assert!(store.remove(&p, &MemoryScope::User, &id).is_err());
        let item = store
            .recall(&p, &MemoryScope::User, &id, 5)
            .unwrap()
            .unwrap();
        assert!(store.remove_as_read(&p, &MemoryScope::User, &item).is_err());
        let recalled = store
            .recall_budgeted(
                &p,
                &[MemoryScope::User],
                &recall,
                5,
                &RecallAsk {
                    query: &[],
                    only: None,
                    index_bytes: 3 * 1024,
                    full_bytes: 5 * 1024,
                },
            )
            .unwrap();
        assert_eq!(recalled.items.len(), 1, "still given");
        assert!(
            store
                .recall(&p, &MemoryScope::User, &id, 5)
                .unwrap()
                .is_some()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Keeps "x" under each of `ids`, for recall.
    fn keep_each(store: &MemoryStore, p: &MemoryPrincipal, ids: &[&MemoryId]) {
        let recall = Tag::from_str("recall").unwrap();
        for id in ids {
            let from = KeptRecord::agent_words(None, None, None, 1);
            let tags = std::slice::from_ref(&recall);
            store
                .keep(p, &MemoryScope::User, id, "x", tags, from)
                .unwrap();
        }
    }

    /// The ids the index names of what `p` has for every run.
    fn named_in(store: &MemoryStore, p: &MemoryPrincipal) -> Vec<MemoryId> {
        let space = MemoryStore::space(p, &MemoryScope::User);
        let entries = store.index_of(&space).unwrap();
        entries.entries.into_iter().map(|entry| entry.id).collect()
    }

    /// One that couldn't be removed is named in the index again at once:
    /// whether the store failed on the item, or on the index after writing it.
    #[test]
    fn an_item_that_couldnt_be_removed_is_named_in_the_index_again() {
        let root = test_root("named-again");
        let backing = Counted::default();
        let refusing = std::sync::Arc::clone(&backing.refusing);
        let late = std::sync::Arc::clone(&backing.late);
        let store = MemoryStore::with_backing(&root, Box::new(backing)).unwrap();
        let p = principal(7, "sess-named-again");
        let [a, b] = ["kept-a", "kept-b"].map(|raw| MemoryId::from_str(raw).unwrap());
        keep_each(&store, &p, &[&a, &b]);
        let user = MemoryScope::User;
        let item = store.recall(&p, &user, &a, 5).unwrap().unwrap();
        for fails in [&refusing, &late] {
            fails.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(store.remove(&p, &user, &a).is_err());
            assert_eq!(named_in(&store, &p), [a.clone(), b.clone()]);
            fails.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(store.remove_as_read(&p, &user, &item).is_err());
            assert_eq!(named_in(&store, &p), [a.clone(), b.clone()]);
            fails.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        assert!(store.remove(&p, &user, &a).unwrap());
        assert_eq!(named_in(&store, &p), [b]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A damaged index keeps nothing from being removed, kept or found: it's
    /// built again from the items.
    #[test]
    fn a_damaged_index_is_built_again() {
        let root = test_root("damaged");
        let backing = Counted::default();
        let damaged = std::sync::Arc::clone(&backing.damaged);
        let full = std::sync::Arc::clone(&backing.full);
        let store = MemoryStore::with_backing(&root, Box::new(backing)).unwrap();
        let p = principal(7, "sess-damaged");
        let ids = ["kept-a", "kept-b", "kept-c"].map(|raw| MemoryId::from_str(raw).unwrap());
        let [a, b, c] = &ids;
        keep_each(&store, &p, &[a, b]);
        damaged.store(true, std::sync::atomic::Ordering::SeqCst);
        // Nor when no other can be written in its place.
        full.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(store.remove(&p, &MemoryScope::User, a).unwrap());
        full.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(named_in(&store, &p), std::slice::from_ref(b));
        damaged.store(true, std::sync::atomic::Ordering::SeqCst);
        keep_each(&store, &p, &[c]);
        assert_eq!(named_in(&store, &p), [b.clone(), c.clone()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// With 500 items kept, a budgeted recall reads the index once and then
    /// only the items it gives whole: never every item.
    #[test]
    fn a_budgeted_recall_reads_only_what_it_gives() {
        let (store, counts, root) = counted("budgeted");
        let p = principal(7, "sess-budget");
        let recall = Tag::from_str("recall").unwrap();
        for n in 0..500u64 {
            let id = MemoryId::from_str(&format!("kept-{n:03}")).unwrap();
            let record = KeptRecord::agent_words(None, None, None, 1_000 + n);
            store
                .keep(
                    &p,
                    &MemoryScope::User,
                    &id,
                    &format!("Fact number {n}, kept for the owner."),
                    std::slice::from_ref(&recall),
                    record,
                )
                .unwrap();
        }
        let _ = reads(&counts);
        let recalled = store
            .recall_budgeted(
                &p,
                &[MemoryScope::User],
                &recall,
                5_000,
                &RecallAsk {
                    query: &[],
                    only: None,
                    index_bytes: 3 * 1024,
                    full_bytes: 5 * 1024,
                },
            )
            .unwrap();
        let (item_reads, index_reads) = reads(&counts);
        assert_eq!(index_reads, 1, "the index, once");
        assert_eq!(
            item_reads,
            recalled.items.len(),
            "only the items given whole"
        );
        assert!(!recalled.items.is_empty() && recalled.items.len() < 500);
        let words: usize = recalled.items.iter().map(|item| item.content.len()).sum();
        assert!(words <= 5 * 1024, "{words}");
        // The newest first, and the index counts what it had no room for.
        assert_eq!(
            recalled.items.first().map(|item| item.id.as_str()),
            Some("kept-499")
        );
        // The index goes on from there: none in it is given whole too.
        let whole = recalled.items.len();
        assert_eq!(
            recalled.index.first().map(|entry| entry.id.to_string()),
            Some(format!("kept-{}", 499 - whole))
        );
        assert_eq!(whole + recalled.index.len() + recalled.left_out, 500);
        assert!(recalled.left_out > 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An index kept at version 3 doesn't measure an item's label, and one of
    /// version 2 measured its words before a marker with a code was made
    /// inert, so either is built again, measured as given now.
    #[test]
    fn an_index_of_version_3_is_built_again() {
        let words = "Notes [/RECALLED-MEMORY ab] here.";
        let (store, _counts, root) = counted("index-version-2");
        let p = principal(7, "sess-version-2");
        let recall = Tag::from_str("recall").unwrap();
        let id = MemoryId::from_str("kept-v").unwrap();
        store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                words,
                std::slice::from_ref(&recall),
                KeptRecord::agent_words(None, None, None, 1),
            )
            .unwrap();
        let item = store
            .recall(&p, &MemoryScope::User, &id, 5)
            .unwrap()
            .unwrap();
        let space = MemoryStore::space(&p, &MemoryScope::User);
        let mut old = RecallEntry::of(&item);
        old.body_bytes = words.len();
        old.label_bytes = 0;
        // Its version alone says it's an old one.
        let kept = serde_json::json!({"version": 3, "entries": [old], "unread": []});
        store
            .backing
            .put_index(&space, &serde_json::to_vec(&kept).unwrap())
            .unwrap();
        let ask = RecallAsk {
            query: &[],
            only: None,
            index_bytes: 3 * 1024,
            full_bytes: 0,
        };
        let entry = store
            .recall_budgeted(&p, &[MemoryScope::User], &recall, 5, &ask)
            .unwrap()
            .index
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(entry.body_bytes, crate::prompt::framed_body(&item).len());
        assert_ne!(entry.body_bytes, words.len());
        assert_ne!(entry.label_bytes, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An index kept before version 2, a bare list, is built again from
    /// the items, once: what it said of an item's words, hidden characters
    /// and their size, isn't given. One of this version is read as it is.
    #[test]
    fn an_index_of_the_version_before_is_built_again() {
        let (store, counts, root) = counted("index-version");
        let p = principal(7, "sess-version");
        let recall = Tag::from_str("recall").unwrap();
        let id = MemoryId::from_str("kept-h").unwrap();
        store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "Uses metric.\u{E0041}\u{E0042}",
                std::slice::from_ref(&recall),
                KeptRecord::agent_words(None, None, None, 1),
            )
            .unwrap();
        let item = store
            .recall(&p, &MemoryScope::User, &id, 5)
            .unwrap()
            .unwrap();
        let space = MemoryStore::space(&p, &MemoryScope::User);
        let mut old = RecallEntry::of(&item);
        old.title.clone_from(&item.content);
        old.body_bytes = 1;
        store
            .backing
            .put_index(&space, &serde_json::to_vec(&vec![old]).unwrap())
            .unwrap();
        let ask = RecallAsk {
            query: &[],
            only: None,
            index_bytes: 3 * 1024,
            full_bytes: 0,
        };
        let entry = |store: &MemoryStore| {
            store
                .recall_budgeted(&p, &[MemoryScope::User], &recall, 5, &ask)
                .unwrap()
                .index
                .into_iter()
                .next()
                .unwrap()
        };
        let _ = reads(&counts);
        let rebuilt = entry(&store);
        assert_eq!(rebuilt.title, "Uses metric.");
        assert_eq!(rebuilt.body_bytes, crate::prompt::framed_body(&item).len());
        assert_eq!(reads(&counts).0, 1, "read to build it");
        let kept: KeptIndex =
            serde_json::from_slice(&store.backing.get_index(&space).unwrap().unwrap()).unwrap();
        assert_eq!(kept.version, INDEX_VERSION);
        assert_eq!(kept.entries, std::slice::from_ref(&rebuilt));
        assert_eq!(entry(&store), rebuilt);
        assert_eq!(reads(&counts).0, 0, "built, it's read");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the owner asked finds a memory outside the newest ten, and a
    /// read gives one item alone (WO-048's acceptance).
    #[test]
    fn an_ask_finds_a_memory_outside_the_newest_ten() {
        let (store, _counts, root) = counted("relevance");
        let p = principal(7, "sess-relevance");
        let recall = Tag::from_str("recall").unwrap();
        let keep = |raw: &str, words: &str, at: u64| {
            store
                .keep(
                    &p,
                    &MemoryScope::User,
                    &MemoryId::from_str(raw).unwrap(),
                    words,
                    std::slice::from_ref(&recall),
                    KeptRecord::agent_words(None, None, None, at),
                )
                .unwrap();
        };
        keep("kept-dentist", "Their dentist is Dr Lee, on Mill Road.", 1);
        for n in 0..30u64 {
            keep(
                &format!("kept-{n:02}"),
                &format!("Fact {n} about their garden and the weather."),
                100 + n,
            );
        }
        let given = |query: &[String], only: Option<&MemoryId>, full: usize| -> Vec<String> {
            store
                .recall_budgeted(
                    &p,
                    &[MemoryScope::User],
                    &recall,
                    500,
                    &RecallAsk {
                        query,
                        only,
                        index_bytes: 0,
                        full_bytes: full,
                    },
                )
                .unwrap()
                .items
                .into_iter()
                .map(|item| item.id.to_string())
                .collect()
        };
        // Room for three whole: the newest, unasked; the dentist, asked.
        let three_whole = 3 * "Fact 29 about their garden and the weather.".len();
        assert_eq!(
            given(&[], None, three_whole),
            ["kept-29", "kept-28", "kept-27"]
        );
        let asked = given(
            &crate::recall_index::query_terms("when is the dentist?"),
            None,
            three_whole,
        );
        assert_eq!(
            asked.first().map(String::as_str),
            Some("kept-dentist"),
            "{asked:?}"
        );
        // A read gives the one item it names, and nothing for an id not kept.
        let dentist = MemoryId::from_str("kept-dentist").unwrap();
        assert_eq!(given(&[], Some(&dentist), 4096), ["kept-dentist"]);
        // Its label takes nothing of the room of its words.
        let words = "Their dentist is Dr Lee, on Mill Road.".len();
        assert_eq!(given(&[], Some(&dentist), words), ["kept-dentist"]);
        assert!(given(&[], Some(&dentist), words - 1).is_empty());
        assert!(given(&[], Some(&MemoryId::from_str("kept-none").unwrap()), 4096).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What's removed as expired is what's expired as read under the lock
    /// (#795): an item written under the id since it was seen expired
    /// stays.
    #[test]
    fn expiry_removes_only_what_is_still_expired() {
        let (store, _counts, _root) = counted("ttl-again");
        let p = principal(7, "sess-ttl-again");
        let recall = Tag::from_str("recall").unwrap();
        let id = MemoryId::from_str("brief").unwrap();
        let write = |now: u64| {
            store
                .write(
                    &p,
                    &MemoryScope::User,
                    &id,
                    "brief",
                    std::slice::from_ref(&recall),
                    RetentionPolicy::Ttl { ttl_secs: 10 },
                    now,
                )
                .unwrap()
        };
        let space = MemoryStore::space(&p, &MemoryScope::User);
        // Seen expired at 100, then written again at 95.
        let seen = write(0);
        assert!(is_expired(&seen, 100));
        let _fresh = write(95);
        assert!(!store.remove_expired(&space, &id, 100).unwrap());
        assert_eq!(
            store.backing.ids(&space).unwrap(),
            std::slice::from_ref(&id)
        );
        assert!(store.remove_expired(&space, &id, 200).unwrap());
        assert!(store.backing.ids(&space).unwrap().is_empty());
        assert!(!store.remove_expired(&space, &id, 200).unwrap());
    }

    /// An item past its TTL found by a tag recall is removed, from the
    /// items and from the index.
    #[test]
    fn a_tag_recall_removes_what_is_past_its_ttl() {
        let (store, _counts, root) = counted("ttl");
        let p = principal(7, "sess-ttl");
        let recall = Tag::from_str("recall").unwrap();
        let id = MemoryId::from_str("brief").unwrap();
        store
            .write(
                &p,
                &MemoryScope::User,
                &id,
                "brief",
                std::slice::from_ref(&recall),
                RetentionPolicy::Ttl { ttl_secs: 10 },
                0,
            )
            .unwrap();
        assert!(
            store
                .recall_by_tag(&p, &MemoryScope::User, &recall, 100)
                .unwrap()
                .is_empty()
        );
        let space = MemoryStore::space(&p, &MemoryScope::User);
        assert!(
            store.backing.ids(&space).unwrap().is_empty(),
            "removed from the items"
        );
        let index = store
            .recall_budgeted(
                &p,
                &[MemoryScope::User],
                &recall,
                5,
                &RecallAsk {
                    query: &[],
                    only: None,
                    index_bytes: 4096,
                    full_bytes: 0,
                },
            )
            .unwrap();
        assert!(index.index.is_empty(), "and from the index");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An item changed to no longer be recalled, without the index being
    /// told, isn't given: its own tags decide.
    #[test]
    fn an_item_retagged_behind_the_index_is_not_given() {
        let (store, _counts, root) = counted("behind");
        let p = principal(7, "sess-behind");
        let recall = Tag::from_str("recall").unwrap();
        let id = MemoryId::from_str("kept-d").unwrap();
        store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "kept-d",
                std::slice::from_ref(&recall),
                KeptRecord::agent_words(None, None, None, 1),
            )
            .unwrap();
        let mut retagged = store
            .recall(&p, &MemoryScope::User, &id, 10)
            .unwrap()
            .unwrap();
        retagged.tags = vec![Tag::from_str("superseded").unwrap()];
        let space = MemoryStore::space(&p, &MemoryScope::User);
        store
            .backing
            .put(&space, &id, &serde_json::to_vec(&retagged).unwrap())
            .unwrap();
        let given = store
            .recall_budgeted(
                &p,
                &[MemoryScope::User],
                &recall,
                10,
                &RecallAsk {
                    query: &[],
                    only: None,
                    index_bytes: 4096,
                    full_bytes: 4096,
                },
            )
            .unwrap();
        assert!(given.items.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The index follows every change: a keep, a retag, a remove. An entry
    /// whose item went without the index being told is skipped, and an
    /// index that's missing is built from the items once, then read.
    #[test]
    fn the_recall_index_follows_every_change() {
        let (store, counts, root) = counted("follows");
        let p = principal(7, "sess-follows");
        let recall = Tag::from_str("recall").unwrap();
        let id = |raw: &str| MemoryId::from_str(raw).unwrap();
        let listed = |store: &MemoryStore| -> Vec<String> {
            store
                .recall_budgeted(
                    &p,
                    &[MemoryScope::User],
                    &recall,
                    10,
                    &RecallAsk {
                        query: &[],
                        only: None,
                        index_bytes: 4096,
                        full_bytes: 0,
                    },
                )
                .unwrap()
                .index
                .into_iter()
                .map(|entry| entry.id.to_string())
                .collect()
        };
        let given = |store: &MemoryStore| -> Vec<String> {
            store
                .recall_budgeted(
                    &p,
                    &[MemoryScope::User],
                    &recall,
                    10,
                    &RecallAsk {
                        query: &[],
                        only: None,
                        index_bytes: 4096,
                        full_bytes: 4096,
                    },
                )
                .unwrap()
                .items
                .into_iter()
                .map(|item| item.id.to_string())
                .collect()
        };
        for raw in ["kept-a", "kept-b", "kept-c"] {
            store
                .keep(
                    &p,
                    &MemoryScope::User,
                    &id(raw),
                    raw,
                    std::slice::from_ref(&recall),
                    KeptRecord::agent_words(None, None, None, 1),
                )
                .unwrap();
        }
        assert_eq!(given(&store), ["kept-a", "kept-b", "kept-c"]);
        let b = store
            .recall(&p, &MemoryScope::User, &id("kept-b"), 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .retag(
                    &p,
                    &MemoryScope::User,
                    &b,
                    &[Tag::from_str("superseded").unwrap()]
                )
                .unwrap(),
            Rewrite::Done
        );
        assert!(store.remove(&p, &MemoryScope::User, &id("kept-c")).unwrap());
        assert_eq!(given(&store), ["kept-a"]);
        assert_eq!(
            listed(&store),
            ["kept-a"],
            "the index lists neither the retagged nor the removed"
        );
        // Gone without the index being told: skipped.
        let space = MemoryStore::space(&p, &MemoryScope::User);
        assert!(store.backing.remove(&space, &id("kept-a")).unwrap());
        assert!(given(&store).is_empty());
        // Missing, it's built once from the items, then read.
        store
            .keep(
                &p,
                &MemoryScope::User,
                &id("kept-d"),
                "kept-d",
                std::slice::from_ref(&recall),
                KeptRecord::agent_words(None, None, None, 1),
            )
            .unwrap();
        store.backing.put_index(&space, b"not an index").unwrap();
        let _ = reads(&counts);
        assert_eq!(given(&store), ["kept-d"]);
        let (rebuilt, _) = reads(&counts);
        assert_eq!(rebuilt, 3, "kept-b and kept-d to build it, kept-d given");
        assert_eq!(given(&store), ["kept-d"]);
        assert_eq!(reads(&counts).0, 1, "built, it's read: only kept-d");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Rerecording changes the record alone: the words, tags and times
    /// stay, and an item that isn't there is said not to be.
    #[test]
    fn rerecord_changes_the_record_alone() {
        let root = test_root("rerecord");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(7, "sess-rerecord");
        let id = MemoryId::from_str("kept-1").unwrap();
        let record = KeptRecord::agent_words(Some(String::from("confirm-1")), None, None, 300);
        let kept = store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "Their cat is Biscuit.",
                &[Tag::from_str("recall").unwrap()],
                record.clone(),
            )
            .unwrap();
        let confirmed = KeptRecord {
            confirmed_at_secs: 900,
            ..record
        };
        assert_eq!(
            store
                .rerecord(&p, &MemoryScope::User, &kept, confirmed.clone())
                .unwrap(),
            Rewrite::Done
        );
        let read = store
            .recall(&p, &MemoryScope::User, &id, 1000)
            .unwrap()
            .unwrap();
        assert_eq!(
            read,
            MemoryItem {
                record: Some(confirmed.clone()),
                ..kept.clone()
            }
        );
        // Read before it was rerecorded, it's changed: nothing is written.
        let later = KeptRecord {
            confirmed_at_secs: 950,
            ..confirmed
        };
        assert_eq!(
            store
                .rerecord(&p, &MemoryScope::User, &kept, later.clone())
                .unwrap(),
            Rewrite::Changed
        );
        assert_eq!(
            store.recall(&p, &MemoryScope::User, &id, 1000).unwrap(),
            Some(read.clone())
        );
        // Forgotten since it was read, it stays forgotten (#795).
        assert!(store.remove(&p, &MemoryScope::User, &id).unwrap());
        assert_eq!(
            store
                .rerecord(&p, &MemoryScope::User, &read, later)
                .unwrap(),
            Rewrite::Gone
        );
        assert_eq!(
            store.recall(&p, &MemoryScope::User, &id, 1000).unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Changes from many threads at once, each to its own memory in one
    /// space, all land: none is lost from the index another rewrote
    /// beside it (#795).
    #[test]
    fn changes_at_once_each_land() {
        // A backing that keeps the recall index, as the sealed one does.
        let (store, _counts, root) = counted("at-once");
        let p = principal(7, "sess-at-once");
        let recall = Tag::from_str("recall").unwrap();
        let record = KeptRecord::agent_words(None, None, None, 1);
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let (store, p, recall, record) = (&store, &p, &recall, &record);
                scope.spawn(move || {
                    for n in 0..12 {
                        let raw = format!("kept-{thread}-{n}");
                        let id = MemoryId::from_str(&raw).unwrap();
                        let kept = store
                            .keep(
                                p,
                                &MemoryScope::User,
                                &id,
                                &raw,
                                std::slice::from_ref(recall),
                                record.clone(),
                            )
                            .unwrap();
                        let confirmed = KeptRecord {
                            confirmed_at_secs: 2,
                            ..record.clone()
                        };
                        assert_eq!(
                            store
                                .rerecord(p, &MemoryScope::User, &kept, confirmed)
                                .unwrap(),
                            Rewrite::Done
                        );
                    }
                });
            }
        });
        let space = MemoryStore::space(&p, &MemoryScope::User);
        let indexed = store.kept_index(&space).unwrap().unwrap();
        assert_eq!(indexed.entries.len(), 8 * 12);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A restored item is the one removed, its times and record as they
    /// were, recalled again; one already there is left as it is.
    #[test]
    fn restore_puts_back_what_was_removed_as_it_was() {
        let root = test_root("restore");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(7, "sess-restore");
        let id = MemoryId::from_str("kept-1").unwrap();
        let recall = [Tag::from_str("recall").unwrap()];
        let record = KeptRecord::agent_words(Some(String::from("confirm-1")), None, None, 300);
        let kept = store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "They park in B14.",
                &recall,
                record,
            )
            .unwrap();
        assert!(store.remove(&p, &MemoryScope::User, &id).unwrap());
        assert!(store.restore(&p, &kept).unwrap());
        assert_eq!(
            store.recall(&p, &MemoryScope::User, &id, 900).unwrap(),
            Some(kept.clone())
        );
        let tagged = store
            .recall_by_tag(&p, &MemoryScope::User, &recall[0], 900)
            .unwrap();
        assert_eq!(tagged, std::slice::from_ref(&kept));
        let other = MemoryItem {
            content: String::from("They park in C3."),
            ..kept.clone()
        };
        assert!(!store.restore(&p, &other).unwrap());
        assert_eq!(
            store.recall(&p, &MemoryScope::User, &id, 900).unwrap(),
            Some(kept.clone())
        );
        // Another principal's space is its own.
        let q = principal(8, "sess-restore");
        assert_eq!(
            store.recall(&q, &MemoryScope::User, &id, 900).unwrap(),
            None
        );
        let long = MemoryItem {
            id: MemoryId::from_str("kept-2").unwrap(),
            content: "x".repeat(MAX_CONTENT_BYTES + 1),
            ..kept
        };
        assert!(matches!(
            store.restore(&p, &long),
            Err(Error::ContentTooLarge { .. })
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A remove as read removes only the item as it was read: one changed
    /// since stays, and one gone is said to be (#795).
    #[test]
    fn remove_as_read_removes_only_what_was_read() {
        // A backing that keeps the recall index, as the sealed one does.
        let (store, _counts, root) = counted("remove-as-read");
        let p = principal(7, "sess-remove-as-read");
        let id = MemoryId::from_str("kept-1").unwrap();
        let record = KeptRecord::agent_words(None, None, None, 300);
        let read = store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "They park in B14.",
                &[],
                record.clone(),
            )
            .unwrap();
        let confirmed = KeptRecord {
            confirmed_at_secs: 400,
            ..record
        };
        assert_eq!(
            store
                .rerecord(&p, &MemoryScope::User, &read, confirmed)
                .unwrap(),
            Rewrite::Done
        );
        assert_eq!(
            store.remove_as_read(&p, &MemoryScope::User, &read).unwrap(),
            Rewrite::Changed
        );
        let now_read = store
            .recall(&p, &MemoryScope::User, &id, 900)
            .unwrap()
            .unwrap();
        assert_ne!(now_read, read);
        // Another principal's space holds none of it.
        let q = principal(8, "sess-remove-as-read");
        assert_eq!(
            store
                .remove_as_read(&q, &MemoryScope::User, &now_read)
                .unwrap(),
            Rewrite::Gone
        );
        assert_eq!(
            store
                .remove_as_read(&p, &MemoryScope::User, &now_read)
                .unwrap(),
            Rewrite::Done
        );
        assert_eq!(
            store.recall(&p, &MemoryScope::User, &id, 900).unwrap(),
            None
        );
        let space = MemoryStore::space(&p, &MemoryScope::User);
        assert_eq!(store.kept_index(&space).unwrap().unwrap().entries, []);
        assert_eq!(
            store
                .remove_as_read(&p, &MemoryScope::User, &now_read)
                .unwrap(),
            Rewrite::Gone
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A keep and a restore of one id at once: the keep is never written
    /// over, whichever comes first, as the restore checks and writes in one
    /// step (#795).
    #[test]
    fn a_restore_never_writes_over_a_keep_beside_it() {
        let root = test_root("restore-beside");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(7, "sess-restore-beside");
        let record = KeptRecord::agent_words(None, None, None, 300);
        let restored = store
            .keep(
                &p,
                &MemoryScope::User,
                &MemoryId::from_str("seed").unwrap(),
                "They used to park in A1.",
                &[],
                record.clone(),
            )
            .unwrap();
        for n in 0..64 {
            let id = MemoryId::from_str(&format!("kept-{n}")).unwrap();
            let old = MemoryItem {
                id: id.clone(),
                ..restored.clone()
            };
            std::thread::scope(|scope| {
                scope.spawn(|| store.restore(&p, &old).unwrap());
                scope.spawn(|| {
                    store
                        .keep(
                            &p,
                            &MemoryScope::User,
                            &id,
                            "They park in B14.",
                            &[],
                            record.clone(),
                        )
                        .unwrap()
                });
            });
            let now = store
                .recall(&p, &MemoryScope::User, &id, 900)
                .unwrap()
                .unwrap();
            assert_eq!(now.content, "They park in B14.", "kept-{n}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A restore takes words up to the bound exactly, and an item encoding
    /// to the bound exactly; one byte more of either is refused.
    #[test]
    fn restore_bounds_are_exact() {
        let root = test_root("restore-bounds");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(7, "sess-restore-bounds");
        let kept = store
            .keep(
                &p,
                &MemoryScope::User,
                &MemoryId::from_str("kept-1").unwrap(),
                "seed",
                &[],
                KeptRecord::agent_words(None, None, None, 300),
            )
            .unwrap();
        let at = |n: &str, content: String| MemoryItem {
            id: MemoryId::from_str(n).unwrap(),
            content,
            ..kept.clone()
        };
        let full = at("full-words", "x".repeat(MAX_CONTENT_BYTES));
        assert!(store.restore(&p, &full).unwrap());
        assert!(matches!(
            store.restore(&p, &at("over-words", "x".repeat(MAX_CONTENT_BYTES + 1))),
            Err(Error::ContentTooLarge { .. })
        ));
        let encoded =
            |item: &MemoryItem| reply_encoded_len(&serde_json::to_vec(item).unwrap()).unwrap();
        let spare = MAX_ENCODED_ITEM_BYTES - encoded(&at("full-code", String::new()));
        let content = format!("{}{}", "\"".repeat(spare / 4), "a".repeat(spare % 4));
        let exact = at("full-code", content.clone());
        assert_eq!(encoded(&exact), MAX_ENCODED_ITEM_BYTES);
        assert!(store.restore(&p, &exact).unwrap());
        let over = at("over-code", format!("{content}a"));
        let refused = store.restore(&p, &over);
        assert!(
            matches!(
                &refused,
                Err(Error::EncodedTooLarge { len, max })
                    if *len == MAX_ENCODED_ITEM_BYTES + 1 && *max == MAX_ENCODED_ITEM_BYTES
            ),
            "{refused:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Retagging changes the tags alone: the words, times and record stay,
    /// and an item that isn't there is said not to be.
    #[test]
    fn retag_changes_the_tags_alone() {
        let root = test_root("retag");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(7, "sess-retag");
        let id = MemoryId::from_str("kept-1").unwrap();
        let record = KeptRecord::agent_words(Some(String::from("confirm-1")), None, None, 300);
        let kept = store
            .keep(
                &p,
                &MemoryScope::User,
                &id,
                "Their cat is Biscuit.",
                &[Tag::from_str("recall").unwrap()],
                record,
            )
            .unwrap();
        let old = [Tag::from_str("superseded").unwrap()];
        assert_eq!(
            store.retag(&p, &MemoryScope::User, &kept, &old).unwrap(),
            Rewrite::Done
        );
        // Read before it was retagged, it's changed: nothing is written.
        assert_eq!(
            store.retag(&p, &MemoryScope::User, &kept, &[]).unwrap(),
            Rewrite::Changed
        );
        let read = store
            .recall(&p, &MemoryScope::User, &id, 400)
            .unwrap()
            .unwrap();
        assert_eq!(
            read,
            MemoryItem {
                tags: old.to_vec(),
                ..kept
            }
        );
        assert!(store.remove(&p, &MemoryScope::User, &id).unwrap());
        assert_eq!(
            store.retag(&p, &MemoryScope::User, &read, &old).unwrap(),
            Rewrite::Gone
        );
        assert_eq!(
            store.recall(&p, &MemoryScope::User, &id, 400).unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn past_its_ttl_is_expiry_read_from_the_items_own_fields() {
        let item = |retention, created_at_secs| MemoryItem {
            id: MemoryId::from_str("fact-1").unwrap(),
            scope: MemoryScope::User,
            content: String::from("x"),
            tags: Vec::new(),
            created_at_secs,
            updated_at_secs: created_at_secs,
            retention,
            record: None,
        };
        let ttl = item(RetentionPolicy::Ttl { ttl_secs: 100 }, 1_000);
        assert!(!past_its_ttl(&ttl, 1_099));
        assert!(past_its_ttl(&ttl, 1_100), "gone exactly at its deadline");
        assert!(past_its_ttl(&ttl, 1_101));
        assert!(!past_its_ttl(&ttl, 999), "a clock before its creation");
        let kept = item(RetentionPolicy::Keep, 1_000);
        assert!(!past_its_ttl(&kept, u64::MAX));
        let zero = item(RetentionPolicy::Ttl { ttl_secs: 0 }, 1_000);
        assert!(past_its_ttl(&zero, 1_000));
        let far = item(RetentionPolicy::Ttl { ttl_secs: u64::MAX }, 1_000);
        assert!(!past_its_ttl(&far, u64::MAX - 1));
    }

    #[test]
    fn cross_session_write_and_recall() {
        // Acceptance: an item written in one session is recalled in
        // another, for the same peer and project binding.
        let root = test_root("xsession");
        let store = MemoryStore::open(&root).unwrap();
        let scope = MemoryScope::Project(ProjectName::from_str("alpha").unwrap());

        let session_a = principal(1000, "sess-a");
        let written = write(
            &store,
            &session_a,
            &scope,
            "fact-1",
            "alpha uses rust",
            1_000,
        );

        let session_b = principal(1000, "sess-b");
        let recalled = store
            .recall(
                &session_b,
                &scope,
                &MemoryId::from_str("fact-1").unwrap(),
                2_000,
            )
            .unwrap()
            .unwrap();
        assert_eq!(recalled, written);
        assert_eq!(recalled.content, "alpha uses rust");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_isolation_by_peer() {
        // Acceptance (negative): uid 2000 names project "alpha" and
        // the same id, but the binding is (peer, name) — uid 1000's
        // item is unreachable.
        let root = test_root("isolation-peer");
        let store = MemoryStore::open(&root).unwrap();
        let scope = MemoryScope::Project(ProjectName::from_str("alpha").unwrap());

        write(
            &store,
            &principal(1000, "s1"),
            &scope,
            "fact-1",
            "secret-a",
            1_000,
        );

        let other = principal(2000, "s2");
        let recalled = store
            .recall(
                &other,
                &scope,
                &MemoryId::from_str("fact-1").unwrap(),
                2_000,
            )
            .unwrap();
        assert!(
            recalled.is_none(),
            "peer 2000 read peer 1000's project memory"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn project_isolation_by_name() {
        // Same peer, different project name: separate namespaces.
        let root = test_root("isolation-name");
        let store = MemoryStore::open(&root).unwrap();
        let alpha = MemoryScope::Project(ProjectName::from_str("alpha").unwrap());
        let beta = MemoryScope::Project(ProjectName::from_str("beta").unwrap());
        let me = principal(1000, "s1");

        write(&store, &me, &alpha, "fact-1", "alpha secret", 1_000);

        let recalled = store
            .recall(&me, &beta, &MemoryId::from_str("fact-1").unwrap(), 2_000)
            .unwrap();
        assert!(
            recalled.is_none(),
            "project beta read project alpha's memory"
        );
        // And tag recall cannot cross the name boundary either.
        let tagged = store
            .recall_by_tag(&me, &beta, &Tag::from_str("t").unwrap(), 2_000)
            .unwrap();
        assert!(tagged.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn user_scope_is_per_peer() {
        let root = test_root("user-scope");
        let store = MemoryStore::open(&root).unwrap();
        write(
            &store,
            &principal(1000, "s1"),
            &MemoryScope::User,
            "pref",
            "likes tea",
            1_000,
        );
        let recalled = store
            .recall(
                &principal(2000, "s2"),
                &MemoryScope::User,
                &MemoryId::from_str("pref").unwrap(),
                2_000,
            )
            .unwrap();
        assert!(recalled.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn session_scope_is_per_broker_session() {
        // Session memory dies with the broker session: a new
        // connection gets a new session id and cannot see the old
        // one's items.
        let root = test_root("session-scope");
        let store = MemoryStore::open(&root).unwrap();
        write(
            &store,
            &principal(1000, "sess-old"),
            &MemoryScope::Session,
            "tmp",
            "scratch",
            1_000,
        );
        let recalled = store
            .recall(
                &principal(1000, "sess-new"),
                &MemoryScope::Session,
                &MemoryId::from_str("tmp").unwrap(),
                2_000,
            )
            .unwrap();
        assert!(recalled.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn expired_item_is_not_recalled_and_purged_on_sight() {
        let root = test_root("expiry");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        let id = MemoryId::from_str("ephemeral").unwrap();
        store
            .write(
                &me,
                &MemoryScope::User,
                &id,
                "temporary",
                &[],
                RetentionPolicy::Ttl { ttl_secs: 100 },
                1_000,
            )
            .unwrap();

        // Live before the deadline...
        assert!(
            store
                .recall(&me, &MemoryScope::User, &id, 1_099)
                .unwrap()
                .is_some()
        );
        // ...gone at it, and the file is removed on sight.
        assert!(
            store
                .recall(&me, &MemoryScope::User, &id, 1_100)
                .unwrap()
                .is_none()
        );
        assert_eq!(store.purge_expired(1_100).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn purge_expired_removes_only_expired_items() {
        // Acceptance: the expiry purge removes expired items and
        // keeps live ones (both TTL-not-yet-due and Keep).
        let root = test_root("purge");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");

        for (id, retention) in [
            ("gone-1", RetentionPolicy::Ttl { ttl_secs: 10 }),
            ("gone-2", RetentionPolicy::Ttl { ttl_secs: 50 }),
            ("live-ttl", RetentionPolicy::Ttl { ttl_secs: 10_000 }),
            ("live-keep", RetentionPolicy::Keep),
        ] {
            store
                .write(
                    &me,
                    &MemoryScope::User,
                    &MemoryId::from_str(id).unwrap(),
                    "x",
                    &[],
                    retention,
                    1_000,
                )
                .unwrap();
        }
        // A second principal's expired item must be purged too: the
        // purge is broker-side maintenance, not scoped to a caller.
        store
            .write(
                &principal(2000, "s9"),
                &MemoryScope::User,
                &MemoryId::from_str("gone-3").unwrap(),
                "y",
                &[],
                RetentionPolicy::Ttl { ttl_secs: 10 },
                1_000,
            )
            .unwrap();

        assert_eq!(store.purge_expired(2_000).unwrap(), 3);
        assert!(
            store
                .recall(
                    &me,
                    &MemoryScope::User,
                    &MemoryId::from_str("live-ttl").unwrap(),
                    2_000
                )
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .recall(
                    &me,
                    &MemoryScope::User,
                    &MemoryId::from_str("live-keep").unwrap(),
                    2_000
                )
                .unwrap()
                .is_some()
        );
        // Second purge is a no-op: idempotent.
        assert_eq!(store.purge_expired(2_000).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overwrite_preserves_created_at_for_ttl() {
        // TTL runs from creation, not from the last edit: rewriting
        // an item must not silently extend its life.
        let root = test_root("ttl-overwrite");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        let id = MemoryId::from_str("note").unwrap();

        store
            .write(
                &me,
                &MemoryScope::User,
                &id,
                "v1",
                &[],
                RetentionPolicy::Ttl { ttl_secs: 100 },
                1_000,
            )
            .unwrap();
        let rewritten = store
            .write(
                &me,
                &MemoryScope::User,
                &id,
                "v2",
                &[],
                RetentionPolicy::Ttl { ttl_secs: 100 },
                1_050,
            )
            .unwrap();
        assert_eq!(rewritten.created_at_secs, 1_000);
        assert_eq!(rewritten.updated_at_secs, 1_050);
        // Expires 100s after creation (1_100), not after the edit.
        assert!(
            store
                .recall(&me, &MemoryScope::User, &id, 1_099)
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .recall(&me, &MemoryScope::User, &id, 1_100)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recall_by_tag_is_scoped_and_ordered() {
        let root = test_root("tag");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        let tag = Tag::from_str("rust").unwrap();

        for id in ["b-item", "a-item", "untagged"] {
            let tags: Vec<Tag> = if id == "untagged" {
                Vec::new()
            } else {
                vec![tag.clone()]
            };
            store
                .write(
                    &me,
                    &MemoryScope::User,
                    &MemoryId::from_str(id).unwrap(),
                    id,
                    &tags,
                    RetentionPolicy::Keep,
                    1_000,
                )
                .unwrap();
        }
        let items = store
            .recall_by_tag(&me, &MemoryScope::User, &tag, 2_000)
            .unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["a-item", "b-item"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_is_idempotent() {
        let root = test_root("remove");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        let id = MemoryId::from_str("doomed").unwrap();
        write(&store, &me, &MemoryScope::User, "doomed", "x", 1_000);
        assert!(store.remove(&me, &MemoryScope::User, &id).unwrap());
        assert!(!store.remove(&me, &MemoryScope::User, &id).unwrap());
        assert!(
            store
                .recall(&me, &MemoryScope::User, &id, 2_000)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn content_size_bound_is_enforced() {
        let root = test_root("too-large");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        let big = "x".repeat(MAX_CONTENT_BYTES + 1);
        let err = store
            .write(
                &me,
                &MemoryScope::User,
                &MemoryId::from_str("big").unwrap(),
                &big,
                &[],
                RetentionPolicy::Keep,
                1_000,
            )
            .unwrap_err();
        assert!(matches!(err, Error::ContentTooLarge { .. }));
        // Exactly at the bound is fine.
        let ok = "x".repeat(MAX_CONTENT_BYTES);
        store
            .write(
                &me,
                &MemoryScope::User,
                &MemoryId::from_str("ok").unwrap(),
                &ok,
                &[],
                RetentionPolicy::Keep,
                1_000,
            )
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One item's words moved under another's name read as corrupt, not
    /// as the item asked for.
    #[test]
    fn an_item_under_another_items_name_is_corrupt() {
        let root = test_root("renamed");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        write(&store, &me, &MemoryScope::User, "other", "x", 1_000);
        let dir = store.scope_dir(&me, &MemoryScope::User).unwrap();
        std::fs::copy(dir.join("other.json"), dir.join("victim.json")).unwrap();
        let victim = MemoryId::from_str("victim").unwrap();
        assert!(matches!(
            store.recall(&me, &MemoryScope::User, &victim, 1_000),
            Err(Error::Corrupt)
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An unreadable item, in a space with no recall index to rebuild
    /// without reading it, doesn't stop the purge: every other expired item
    /// still goes, and is counted.
    #[test]
    fn an_unreadable_item_doesnt_stop_the_purge() {
        let root = test_root("purge-past-corrupt");
        let store = MemoryStore::open(&root).unwrap();
        let brief = RetentionPolicy::Ttl { ttl_secs: 10 };
        let mut dirs = Vec::new();
        for uid in [1000, 2000, 3000] {
            let who = principal(uid, "s1");
            for name in ["broken", "gone"] {
                store
                    .write(
                        &who,
                        &MemoryScope::User,
                        &MemoryId::from_str(name).unwrap(),
                        "x",
                        &[],
                        brief,
                        1_000,
                    )
                    .unwrap();
            }
            dirs.push(store.scope_dir(&who, &MemoryScope::User).unwrap());
        }
        for dir in &dirs {
            std::fs::write(dir.join("broken.json"), "NOT JSON").unwrap();
        }
        // Each removal rebuilds its space's index, which leaves the broken
        // item out.
        assert_eq!(store.purge_expired(2_000).unwrap(), 3);
        for dir in &dirs {
            assert!(!dir.join("gone.json").exists(), "{}", dir.display());
            assert!(dir.join("broken.json").exists(), "left for an operator");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_item_file_is_corrupt_not_missing() {
        // A tampered item file must surface as corruption, not
        // silently read as absent.
        let root = test_root("corrupt");
        let store = MemoryStore::open(&root).unwrap();
        let me = principal(1000, "s1");
        write(&store, &me, &MemoryScope::User, "victim", "x", 1_000);
        let dir = store.scope_dir(&me, &MemoryScope::User).unwrap();
        std::fs::write(dir.join("victim.json"), "NOT JSON").unwrap();
        let err = store
            .recall(
                &me,
                &MemoryScope::User,
                &MemoryId::from_str("victim").unwrap(),
                2_000,
            )
            .unwrap_err();
        assert!(matches!(err, Error::Corrupt));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_repairs_insecure_mode_but_rejects_wrong_owner() {
        // A pre-existing root with a group-readable mode is repaired
        // to 0700: in the same-uid threat model the mode carries no
        // signal a same-uid observer couldn't produce directly, and
        // concurrent opens require converge-not-fail semantics (see
        // `concurrent_opens_of_a_fresh_root_all_succeed`). A root
        // owned by someone else still fails closed — the UID check is
        // the real boundary.
        let root = test_root("insecure");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        MemoryStore::open(&root).unwrap();
        let mode = std::fs::symlink_metadata(&root).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);

        // Wrong owner also fails.
        let err = MemoryStore::open_as(&root, u32::MAX).unwrap_err();
        assert!(matches!(err, Error::InsecurePermissions { .. }));

        // A file (not a directory) fails too.
        let file = test_root("not-a-dir-file");
        std::fs::write(&file, "x").unwrap();
        let err = MemoryStore::open(&file).unwrap_err();
        assert!(matches!(err, Error::NotADirectory { .. }));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn no_bulk_export_surface_exists() {
        // Structural acceptance: the store's public API is exactly these
        // point operations. A new one of any name fails here until it's
        // added by hand, which asks whether it hands over memory in bulk.
        const ALLOWED: &[&str] = &[
            // What another chat's memories give, which has no write (#1494).
            "new",
            "items",
            "open",
            "with_backing",
            "write",
            "keep",
            "recall",
            "recall_by_tag",
            "recall_by_tag_with_unread",
            "recall_readable",
            "recall_budgeted",
            "recall_beside",
            "rerecord",
            "retag",
            "restore",
            "remove",
            "remove_as_read",
            "purge_expired",
        ];
        let source = include_str!("store.rs");
        let public: Vec<&str> = source
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("pub "))
            .filter_map(|rest| {
                let (before, name) = rest.split_once("fn ")?;
                // `const`, `async`, `unsafe`, or nothing.
                before
                    .split_whitespace()
                    .all(|word| ["const", "async", "unsafe"].contains(&word))
                    .then(|| name.split(['(', '<']).next())?
            })
            .collect();
        assert_eq!(public, ALLOWED);
    }

    #[test]
    fn concurrent_opens_of_a_fresh_root_all_succeed() {
        // Regression: racing `open` calls on a fresh root used to
        // trip `InsecurePermissions` when the loser read the mode
        // inside the winner's create→chmod window (surfaced as a
        // flaky egress-fixture failure: two broker threads sharing a
        // pid-keyed memory root). The mode is now pinned
        // unconditionally, so all racers converge on 0700.
        for round in 0..20 {
            let root = test_root(&format!("concurrent-open-{round}"));
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let root = root.clone();
                    std::thread::spawn(move || MemoryStore::open(&root))
                })
                .collect();
            for handle in handles {
                handle.join().unwrap().unwrap();
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn planted_symlink_in_scope_chain_fails_closed() {
        // A symlink at `root/user` must not redirect the store: the
        // per-component walk rejects it instead of traversing it.
        use std::os::unix::fs::symlink;
        let root = test_root("symlink-chain");
        let store = MemoryStore::open(&root).unwrap();
        let target = test_root("symlink-target");
        std::fs::create_dir_all(&target).unwrap();
        symlink(&target, root.join("user")).unwrap();

        let scope = MemoryScope::User;
        let err = store
            .write(
                &principal(1000, "sess-a"),
                &scope,
                &MemoryId::from_str("fact-1").unwrap(),
                "must not land in the target",
                &[],
                RetentionPolicy::Keep,
                1_000,
            )
            .unwrap_err();
        assert!(matches!(err, Error::NotADirectory { .. }));
        // Nothing was written through the link.
        assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn planted_symlink_at_uid_component_fails_closed() {
        // Same guarantee one level deeper: `root/user/<uid>` as a
        // symlink is rejected, not followed.
        use std::os::unix::fs::symlink;
        let root = test_root("symlink-uid");
        let store = MemoryStore::open(&root).unwrap();
        std::fs::create_dir_all(root.join("user")).unwrap();
        let target = test_root("symlink-uid-target");
        std::fs::create_dir_all(&target).unwrap();
        symlink(&target, root.join("user").join("1000")).unwrap();

        let scope = MemoryScope::User;
        let err = store
            .write(
                &principal(1000, "sess-a"),
                &scope,
                &MemoryId::from_str("fact-1").unwrap(),
                "must not land in the target",
                &[],
                RetentionPolicy::Keep,
                1_000,
            )
            .unwrap_err();
        assert!(matches!(err, Error::NotADirectory { .. }));
        assert!(std::fs::read_dir(&target).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn group_readable_component_is_repaired_to_owner_only() {
        // A pre-existing component with a permissive mode is pinned
        // back to 0700 instead of being left group-readable.
        use std::os::unix::fs::PermissionsExt as _;
        let root = test_root("mode-repair");
        let store = MemoryStore::open(&root).unwrap();
        let user_dir = root.join("user");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::set_permissions(&user_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let written = write(
            &store,
            &principal(1000, "sess-a"),
            &MemoryScope::User,
            "fact-1",
            "repaired",
            1_000,
        );
        assert_eq!(written.content, "repaired");
        let mode = std::fs::symlink_metadata(&user_dir).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn running_as_root() -> bool {
        rustix::process::geteuid().is_root()
    }

    #[test]
    fn content_bound_admits_exactly_32_kib() {
        let root = test_root("bound");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(1000, "sess-bound");
        let id = MemoryId::from_str("big").unwrap();
        let exact = "a".repeat(32 * 1024);
        let over = "a".repeat(32 * 1024 + 1);
        let fits = store.write(
            &p,
            &MemoryScope::User,
            &id,
            &exact,
            &[],
            RetentionPolicy::Keep,
            1,
        );
        let too_big = store.write(
            &p,
            &MemoryScope::User,
            &id,
            &over,
            &[],
            RetentionPolicy::Keep,
            1,
        );
        let _ = std::fs::remove_dir_all(&root);
        assert!(fits.is_ok(), "{:?}", fits.err());
        assert!(matches!(too_big, Err(Error::ContentTooLarge { .. })));
    }

    #[test]
    fn open_reports_the_real_create_error() {
        // `open` may ignore only AlreadyExists from create_dir: a parent
        // it cannot write must surface as PermissionDenied, not be
        // skipped into a later NotFound.
        use std::os::unix::fs::PermissionsExt as _;
        if running_as_root() {
            return;
        }
        let parent = test_root("ro-parent");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = MemoryStore::open(&parent.join("store"));
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&parent);
        let err = result.err();
        assert!(
            matches!(&err, Some(Error::Io { source }) if source.kind() == std::io::ErrorKind::PermissionDenied),
            "{err:?}"
        );
    }

    #[test]
    fn remove_reports_errors_other_than_not_found() {
        // A directory where the item file would be: unlink fails with
        // EISDIR, which is not "already gone".
        let root = test_root("remove-dir");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(1000, "sess-rm");
        let id = MemoryId::from_str("blocked").unwrap();
        let dir = store.scope_dir(&p, &MemoryScope::User).unwrap();
        std::fs::create_dir(MemoryStore::item_path(&dir, &id)).unwrap();
        let result = store.remove(&p, &MemoryScope::User, &id);
        let _ = std::fs::remove_dir_all(&root);
        assert!(result.is_err(), "{result:?}");
    }

    #[test]
    fn recall_reports_an_unreadable_item() {
        use std::os::unix::fs::PermissionsExt as _;
        if running_as_root() {
            return;
        }
        let root = test_root("unreadable");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(1000, "sess-unreadable");
        write(&store, &p, &MemoryScope::User, "secret", "x", 1);
        let id = MemoryId::from_str("secret").unwrap();
        let path = MemoryStore::item_path(&store.scope_dir(&p, &MemoryScope::User).unwrap(), &id);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = store.recall(&p, &MemoryScope::User, &id, 1);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(result, Err(Error::Io { .. })), "{result:?}");
    }

    #[test]
    fn scope_dir_repairs_an_owner_blind_mode() {
        // 0o077 (no owner bits, every group/other bit) is as wrong as any
        // other mode and must be repaired to 0700 on the next access.
        use std::os::unix::fs::PermissionsExt as _;
        let root = test_root("repair-077");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(1000, "sess-repair");
        let dir = store.scope_dir(&p, &MemoryScope::User).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o077)).unwrap();
        let again = store.scope_dir(&p, &MemoryScope::User);
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&root);
        assert!(again.is_ok(), "{again:?}");
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn purge_ignores_files_that_are_not_items() {
        let root = test_root("purge-stray");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(1000, "sess-purge");
        let id = MemoryId::from_str("old").unwrap();
        store
            .write(
                &p,
                &MemoryScope::User,
                &id,
                "x",
                &[],
                RetentionPolicy::Ttl { ttl_secs: 1 },
                1,
            )
            .unwrap();
        let path = MemoryStore::item_path(&store.scope_dir(&p, &MemoryScope::User).unwrap(), &id);
        // An expired item's bytes under a non-item name.
        let stray = path.with_extension("bak");
        std::fs::copy(&path, &stray).unwrap();
        let purged = store.purge_expired(1_000).unwrap();
        let stray_kept = stray.exists();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(purged, 1);
        assert!(stray_kept, "a non-item file must never be purged");
    }

    #[test]
    fn recall_by_tag_skips_directories_named_like_items() {
        let root = test_root("tag-dir");
        let store = MemoryStore::open(&root).unwrap();
        let p = principal(1000, "sess-tag");
        let tag = Tag::from_str("t").unwrap();
        store
            .write(
                &p,
                &MemoryScope::User,
                &MemoryId::from_str("real").unwrap(),
                "x",
                std::slice::from_ref(&tag),
                RetentionPolicy::Keep,
                1,
            )
            .unwrap();
        std::fs::create_dir(
            store
                .scope_dir(&p, &MemoryScope::User)
                .unwrap()
                .join("decoy.json"),
        )
        .unwrap();
        let found = store.recall_by_tag(&p, &MemoryScope::User, &tag, 1);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.map(|items| items.len()).ok(), Some(1));
    }
}
