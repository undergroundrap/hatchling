//! Memory sealed where it lives (WO-047).
//!
//! The items the owner approved the agent to remember are kept in
//! [`Store::MEMORY`], under the vault's key, in the `sealed` directory of
//! the memory root: a copy of the disk reads none of them without what
//! opens the vault. [`hatchling_memory::MemoryStore`] decides everything
//! about an item; this keeps its bytes ([`Backing`]), as values that are
//! whole or not at all ([`crate::sealed_blobs`]):
//!
//! - each item, under the key of its space and id;
//! - each space's index, the ids it holds;
//! - the registry, every space that holds items, for maintenance and the
//!   migration.
//!
//! **A place.** All of it is kept once for what every chat shares, and once
//! more for each side chat kept separate (WO-082), whose own is among its
//! conversation's entries in [`Store::CONVERSATION`], under names with the
//! chat's id in front ([`Place`]): deleted with the chat, and read for no
//! other. One place never reads another's.
//!
//! **Order.** An item's value is written before its space's index, and
//! removed before it: a crash can leave an index naming an item that's
//! gone (recall skips it) or an item no index names yet (recalled by id,
//! listed once it's written again), never an item read half-written, or a
//! removed item still recalled by its id. One lock serializes it all.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hatchling_memory::{Backing, MemoryId, Space};
use hatchling_vault::{OpensStores, SealedVault, Store, StoreKeys};

use crate::sealed_blobs::{self, Failure};

/// The directory the sealed store is, under the memory root.
pub const SEALED_DIR: &str = "sealed";

/// One writer at a time, across every connection's store.
static LOCK: Mutex<()> = Mutex::new(());

/// The sealed store's root for the memory root `root`.
#[must_use]
pub fn sealed_root(root: &Path) -> PathBuf {
    root.join(SEALED_DIR)
}

/// Where memory is kept: what every chat shares, or one side chat's own
/// (WO-082).
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    /// The memory root.
    root: &'a Path,
    /// The conversation store's directory and the side chat's id, for its own.
    own: Option<(&'a Path, &'a str)>,
}

impl<'a> Place<'a> {
    /// What every chat shares, at the memory root `root`.
    #[must_use]
    pub const fn shared(root: &'a Path) -> Self {
        Self { root, own: None }
    }

    /// What the side chat `chat` keeps for itself, with its conversation in
    /// the store at `conversation`. `root` is the memory root all the same:
    /// a session's own records are there, whichever chat it's for.
    #[must_use]
    pub const fn of_chat(root: &'a Path, conversation: &'a Path, chat: &'a str) -> Self {
        Self {
            root,
            own: Some((conversation, chat)),
        }
    }

    /// Whether it's a side chat's own, not what every chat shares.
    #[must_use]
    pub const fn is_own(self) -> bool {
        self.own.is_some()
    }
}

/// How many of a key's 40 hex digits a side chat's own entry has in its name,
/// after the chat's id: with all of them it's longer than a name may be.
const OWN_KEY_DIGITS: usize = 32;

/// What the names of the side chat `chat`'s own memory entries start with,
/// after the letter that says a head from a chunk.
pub(crate) fn own_prefix(chat: &str) -> String {
    format!("{chat}-m")
}

/// Removes what the side chats `is_gone` says are gone kept for themselves
/// (WO-082) from `vault`, the conversation store at `dir`: how many entries.
///
/// They're found by their names on the disk, as a write cut short can leave
/// some that no other entry names. What it had written of one, not in place
/// yet, goes as well ([`piece_of`]).
///
/// # Errors
///
/// Why `dir` can't be read or an entry can't be removed: the others are tried
/// all the same.
pub(crate) fn remove_own(
    vault: &SealedVault<'_>,
    dir: &Path,
    is_gone: impl Fn(&str) -> bool,
) -> Result<usize, String> {
    let _held = lock();
    let mut removed = 0;
    let mut first = None;
    let listed = std::fs::read_dir(dir).map_err(|error| error.to_string())?;
    for entry in listed {
        let file = entry.map_err(|error| error.to_string())?.file_name();
        let Some(name) = file.to_str() else {
            continue;
        };
        if piece_of(name).and_then(whose_own).is_some_and(&is_gone) {
            match remove_piece(dir, name) {
                Ok(()) => removed += 1,
                Err(error) => first = first.or(Some(error)),
            }
            continue;
        }
        if !whose_own(name).is_some_and(&is_gone) {
            continue;
        }
        let gone = name
            .parse()
            .map_err(|_| String::from("a side chat's own memory has a name that isn't one"))
            .and_then(|name| match vault.remove_quietly(&name) {
                Ok(()) | Err(hatchling_vault::Error::NotFound { .. }) => Ok(()),
                Err(error) => Err(error.to_string()),
            });
        match gone {
            Ok(()) => removed += 1,
            Err(error) => first = first.or(Some(error)),
        }
    }
    first.map_or(Ok(removed), Err)
}

/// The entry whose write, cut short, left the file `file`: the vault writes
/// `.<name>.<pid>.<n>.tmp`, and then puts it in place. None for any other.
pub(crate) fn piece_of(file: &str) -> Option<&str> {
    let mut parts = file
        .strip_prefix('.')?
        .strip_suffix(".tmp")?
        .rsplitn(3, '.');
    let numbered = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let both = parts.next().is_some_and(numbered) && parts.next().is_some_and(numbered);
    parts.next().filter(|_| both)
}

/// Removes the file `piece` ([`piece_of`]) from `dir`: one already gone is
/// fine.
///
/// # Errors
///
/// Why it can't be removed.
pub(crate) fn remove_piece(dir: &Path, piece: &str) -> Result<(), String> {
    match std::fs::remove_file(dir.join(piece)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// The side chats with entries of a memory of their own (WO-082) in the
/// conversation store at `dir`, by id: what's in them isn't looked at.
///
/// # Errors
///
/// Why `dir` can't be read. One that isn't there has none.
pub(crate) fn with_own(dir: &Path) -> std::io::Result<BTreeSet<String>> {
    let mut chats = BTreeSet::new();
    let listed = match std::fs::read_dir(dir) {
        Ok(listed) => listed,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(chats),
        Err(error) => return Err(error),
    };
    for entry in listed {
        if let Some(chat) = entry?.file_name().to_str().and_then(whose_own) {
            chats.insert(chat.to_owned());
        }
    }
    Ok(chats)
}

/// The side chat whose own memory the entry `name` is, when it's one's.
pub(crate) fn whose_own(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(['h', 'd'])?;
    let (chat, _) = rest.split_once("-m")?;
    crate::conversation_store::side::is_id(chat).then_some(chat)
}

/// The memory items' [`Backing`] in [`Store::MEMORY`], or, for a side chat's
/// own, in [`Store::CONVERSATION`].
#[derive(Debug)]
pub struct SealedMemory {
    root: PathBuf,
    store: Store,
    keys: StoreKeys,
    /// What its names start with, when it's a side chat's own.
    own: Option<String>,
}

/// The entries of one place, opened: each by its key there.
struct Kept<'k> {
    vault: SealedVault<'k>,
    dir: &'k Path,
    own: Option<&'k str>,
}

impl Kept<'_> {
    /// The key `key` as this place's entries are named by.
    fn named(&self, key: &str) -> String {
        self.own.map_or_else(
            || key.to_owned(),
            |own| {
                let digits = key.get(..OWN_KEY_DIGITS).unwrap_or(key);
                format!("{own}{digits}")
            },
        )
    }

    fn read(&self, key: &str) -> Result<Option<Vec<u8>>, Failure> {
        sealed_blobs::read(&self.vault, &self.named(key))
    }

    fn write(&self, key: &str, value: &[u8]) -> Result<(), Failure> {
        sealed_blobs::write(&self.vault, &self.named(key), value)
    }

    fn remove(&self, key: &str) -> Result<bool, Failure> {
        sealed_blobs::remove(&self.vault, &self.named(key))
    }

    fn discard(&self, key: &str) -> Result<bool, Failure> {
        sealed_blobs::discard(&self.vault, self.dir, &self.named(key))
    }
}

impl SealedMemory {
    /// The backing of the memory kept at `place`, its key taken from `keys`.
    ///
    /// # Errors
    ///
    /// When `keys` doesn't hold that place's store at its root, or the place
    /// names what isn't a side chat.
    pub fn new(place: Place<'_>, keys: &dyn OpensStores) -> Result<Self, hatchling_vault::Error> {
        let (store, root, own) = match place.own {
            None => (Store::MEMORY, sealed_root(place.root), None),
            Some((_, chat)) if !crate::conversation_store::side::is_id(chat) => {
                return Err(hatchling_vault::Error::Io {
                    source: std::io::Error::other("no side chat's memory"),
                });
            }
            Some((root, chat)) => (
                Store::CONVERSATION,
                root.to_path_buf(),
                Some(own_prefix(chat)),
            ),
        };
        let keys = keys.keys_of(&[(store, &root)])?;
        Ok(Self {
            root,
            store,
            keys,
            own,
        })
    }

    fn vault(&self) -> Result<Kept<'_>, Failure> {
        Ok(Kept {
            vault: SealedVault::open_in(&self.root, &self.keys, self.store)?,
            dir: &self.root,
            own: self.own.as_deref(),
        })
    }
}

/// The key of `space`'s item `id`.
fn item_key(space: &Space, id: &MemoryId) -> String {
    let mut parts: Vec<&[u8]> = vec![b"item"];
    parts.extend(space.segments().iter().map(String::as_bytes));
    parts.push(id.as_str().as_bytes());
    sealed_blobs::key_of(&parts)
}

/// The key of `space`'s index.
fn index_key(space: &Space) -> String {
    let mut parts: Vec<&[u8]> = vec![b"index"];
    parts.extend(space.segments().iter().map(String::as_bytes));
    sealed_blobs::key_of(&parts)
}

/// The key of `space`'s recall index (WO-048).
fn recall_index_key(space: &Space) -> String {
    let mut parts: Vec<&[u8]> = vec![b"recall-index"];
    parts.extend(space.segments().iter().map(String::as_bytes));
    sealed_blobs::key_of(&parts)
}

/// The registry's key.
fn registry_key() -> String {
    sealed_blobs::key_of(&[b"spaces"])
}

/// The key of the record of when each item was given to a run (WO-062).
fn recalls_key() -> String {
    sealed_blobs::key_of(&[b"recalls"])
}

/// The key of when the record of recalls began: before it, nothing is
/// known of whether an item was given to a run.
fn recalls_since_key() -> String {
    sealed_blobs::key_of(&[b"recalls-since"])
}

/// When an item was last given to a run, and how many times (WO-062):
/// in its run's index, whole, or found by search or read. The broker's
/// own count, sealed beside the items, and never given to a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Recalls {
    /// When it last was, in Unix seconds.
    pub last_secs: u64,
    /// How many times.
    pub times: u64,
}

/// The record, by item id, empty when none is kept.
fn read_recalls(vault: &Kept<'_>) -> Result<BTreeMap<String, Recalls>, Failure> {
    vault.read(&recalls_key())?.map_or_else(
        || Ok(BTreeMap::new()),
        |bytes| serde_json::from_slice(&bytes).map_err(|_| Failure::Corrupt),
    )
}

fn write_recalls(vault: &Kept<'_>, recalls: &BTreeMap<String, Recalls>) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(recalls).map_err(|_| Failure::Corrupt)?;
    vault.write(&recalls_key(), &bytes)
}

/// What a backing's caller is told of a failure.
fn told(failure: Failure) -> hatchling_memory::Error {
    match failure {
        Failure::Corrupt => hatchling_memory::Error::Corrupt,
        Failure::TooLarge { len } => hatchling_memory::Error::EncodedTooLarge {
            len,
            max: sealed_blobs::MAX_CHUNKS * hatchling_vault::MAX_SECRET_BYTES,
        },
        Failure::Vault(hatchling_vault::Error::DecryptFailed { .. }) => {
            hatchling_memory::Error::Corrupt
        }
        Failure::Vault(error) => hatchling_memory::Error::Io {
            source: std::io::Error::other(error.to_string()),
        },
    }
}

/// [`told`] of one value that was read: damage to it is said as that, so what
/// else the store keeps is still read (#1538).
fn told_of_one(failure: Failure) -> hatchling_memory::Error {
    if is_damaged(&failure) {
        hatchling_memory::Error::Corrupt
    } else {
        told(failure)
    }
}

/// Whether `failure` says that what's kept can't be read as it is now: it
/// doesn't parse, its seal doesn't open, is cut short or was grown, or it has
/// none. A seal of an older kind isn't damage. A seal that doesn't open may
/// yet: a `rekey-vault` cut short leaves some under the next key, and run
/// again it finishes.
const fn is_damaged(failure: &Failure) -> bool {
    use hatchling_vault::Error::{DecryptFailed, Malformed, NotSealed, TooLarge};
    matches!(
        failure,
        Failure::Corrupt
            | Failure::Vault(
                DecryptFailed { .. } | Malformed { .. } | NotSealed { .. } | TooLarge { .. }
            )
    )
}

/// The set kept under `key`, empty when none is.
fn read_set<T: Ord + serde::de::DeserializeOwned>(
    vault: &Kept<'_>,
    key: &str,
) -> Result<BTreeSet<T>, Failure> {
    vault.read(key)?.map_or_else(
        || Ok(BTreeSet::new()),
        |bytes| serde_json::from_slice(&bytes).map_err(|_| Failure::Corrupt),
    )
}

fn write_set<T: serde::Serialize>(
    vault: &Kept<'_>,
    key: &str,
    set: &BTreeSet<T>,
) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(set).map_err(|_| Failure::Corrupt)?;
    vault.write(key, &bytes)
}

impl SealedMemory {
    fn put_locked(&self, space: &Space, id: &MemoryId, bytes: &[u8]) -> Result<(), Failure> {
        let vault = self.vault()?;
        vault.write(&item_key(space, id), bytes)?;
        let mut ids: BTreeSet<String> = read_set(&vault, &index_key(space))?;
        if ids.insert(id.as_str().to_owned()) {
            write_set(&vault, &index_key(space), &ids)?;
        }
        let mut spaces: BTreeSet<Space> = read_set(&vault, &registry_key())?;
        if spaces.insert(space.clone()) {
            write_set(&vault, &registry_key(), &spaces)?;
        }
        Ok(())
    }

    fn remove_locked(&self, space: &Space, id: &MemoryId) -> Result<bool, Failure> {
        let vault = self.vault()?;
        let removed = vault.remove(&item_key(space, id))?;
        let mut ids: BTreeSet<String> = read_set(&vault, &index_key(space))?;
        if ids.remove(id.as_str()) {
            write_set(&vault, &index_key(space), &ids)?;
        }
        Ok(removed)
    }
}

/// The lock, held even if a holder panicked: what it guards is the store,
/// whose every write is whole or not at all.
fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Backing for SealedMemory {
    fn get(
        &self,
        space: &Space,
        id: &MemoryId,
    ) -> Result<Option<Vec<u8>>, hatchling_memory::Error> {
        let _held = lock();
        let vault = self.vault().map_err(told)?;
        vault.read(&item_key(space, id)).map_err(told_of_one)
    }

    fn put(
        &self,
        space: &Space,
        id: &MemoryId,
        bytes: &[u8],
    ) -> Result<(), hatchling_memory::Error> {
        let _held = lock();
        self.put_locked(space, id, bytes).map_err(told)
    }

    fn remove(&self, space: &Space, id: &MemoryId) -> Result<bool, hatchling_memory::Error> {
        let _held = lock();
        self.remove_locked(space, id).map_err(told)
    }

    fn ids(&self, space: &Space) -> Result<Vec<MemoryId>, hatchling_memory::Error> {
        let _held = lock();
        let vault = self.vault().map_err(told)?;
        let ids: BTreeSet<String> = read_set(&vault, &index_key(space)).map_err(told)?;
        ids.iter()
            .map(|id| id.parse().map_err(|_| hatchling_memory::Error::Corrupt))
            .collect()
    }

    fn spaces(&self) -> Result<Vec<Space>, hatchling_memory::Error> {
        let _held = lock();
        let vault = self.vault().map_err(told)?;
        let spaces: BTreeSet<Space> = read_set(&vault, &registry_key()).map_err(told)?;
        Ok(spaces.into_iter().collect())
    }

    fn get_index(&self, space: &Space) -> Result<Option<Vec<u8>>, hatchling_memory::Error> {
        let _held = lock();
        let vault = self.vault().map_err(told)?;
        vault.read(&recall_index_key(space)).map_err(told_of_one)
    }

    fn put_index(&self, space: &Space, bytes: &[u8]) -> Result<(), hatchling_memory::Error> {
        let _held = lock();
        let vault = self.vault().map_err(told)?;
        let key = recall_index_key(space);
        match vault.write(&key, bytes) {
            // What's there is damaged, so nothing is written over it. It's
            // only a list made from the items, and `bytes` is the new one.
            Err(failure) if is_damaged(&failure) => {
                vault.discard(&key).map_err(told)?;
                vault.write(&key, bytes)
            }
            written => written,
        }
        .map_err(told)
    }
}

/// The memory store at `place`, its items sealed.
///
/// # Errors
///
/// When the root isn't the store's to open, or `keys` doesn't hold the
/// memory store.
pub fn open(
    place: Place<'_>,
    keys: &dyn OpensStores,
) -> Result<hatchling_memory::MemoryStore, hatchling_memory::Error> {
    let backing = SealedMemory::new(place, keys).map_err(|error| hatchling_memory::Error::Io {
        source: std::io::Error::other(error.to_string()),
    })?;
    hatchling_memory::MemoryStore::with_backing(place.root, Box::new(backing))
}

/// The memory store at `place`, its items sealed under the
/// published keys.
///
/// # Errors
///
/// When no keys were published, or as [`open`].
pub fn open_published(
    place: Place<'_>,
) -> Result<hatchling_memory::MemoryStore, hatchling_memory::Error> {
    let keys = crate::held_keys::published().ok_or_else(|| hatchling_memory::Error::Io {
        source: std::io::Error::other("the memory store's keys weren't handed to this process"),
    })?;
    open(place, keys)
}

/// The sealed store at `place`, under the published keys.
fn published(place: Place<'_>) -> Result<SealedMemory, hatchling_memory::Error> {
    let keys = crate::held_keys::published().ok_or_else(|| hatchling_memory::Error::Io {
        source: std::io::Error::other("the memory store's keys weren't handed to this process"),
    })?;
    SealedMemory::new(place, keys).map_err(|error| hatchling_memory::Error::Io {
        source: std::io::Error::other(error.to_string()),
    })
}

/// Notes that the items `ids` of `place` were given to a
/// run at `now` (WO-062): each one's last time, and once more.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn note_recalled(
    place: Place<'_>,
    ids: &BTreeSet<String>,
    now: u64,
) -> Result<(), hatchling_memory::Error> {
    if ids.is_empty() {
        return Ok(());
    }
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    if vault.read(&recalls_since_key()).map_err(told)?.is_none() {
        let since = serde_json::to_vec(&now).map_err(|_| told(Failure::Corrupt))?;
        vault.write(&recalls_since_key(), &since).map_err(told)?;
    }
    let mut recalls = read_recalls(&vault).map_err(told)?;
    for id in ids {
        let entry = recalls.entry(id.clone()).or_default();
        entry.last_secs = entry.last_secs.max(now);
        entry.times = entry.times.saturating_add(1);
    }
    write_recalls(&vault, &recalls).map_err(told)
}

/// When `place` began recording what runs are given, in Unix
/// seconds: none before any run was given anything.
///
/// An item with no record can't be said to have gone unused for longer than this (WO-062).
///
/// # Errors
///
/// When the store can't be opened or read.
pub fn recording_since(place: Place<'_>) -> Result<Option<u64>, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    vault
        .read(&recalls_since_key())
        .map_err(told)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| told(Failure::Corrupt)))
        .transpose()
}

/// When each item of `place` was last given to a run, and
/// how many times, keeping only the items in `ids`: an item forgotten
/// drops out (WO-062).
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn recalls_of(
    place: Place<'_>,
    ids: &BTreeSet<String>,
) -> Result<BTreeMap<String, Recalls>, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    let mut recalls = read_recalls(&vault).map_err(told)?;
    let before = recalls.len();
    recalls.retain(|id, _| ids.contains(id));
    if recalls.len() != before {
        write_recalls(&vault, &recalls).map_err(told)?;
    }
    Ok(recalls)
}

/// The key of the words the owner refused to have kept in a side chat's own
/// place (WO-082), each by its digest.
fn refused_key() -> String {
    sealed_blobs::key_of(&[b"refused"])
}

fn read_refused(vault: &Kept<'_>) -> Result<Vec<String>, Failure> {
    vault.read(&refused_key())?.map_or_else(
        || Ok(Vec::new()),
        |bytes| serde_json::from_slice(&bytes).map_err(|_| Failure::Corrupt),
    )
}

/// The digests of the words the owner refused at `place`, a side chat's own
/// (WO-082), the oldest first. Those of what every chat shares are a file of
/// the owner's: [`crate::memory_refused`] asks for each where it is.
///
/// # Errors
///
/// When the store can't be opened or read.
pub(crate) fn refused(place: Place<'_>) -> Result<Vec<String>, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    read_refused(&vault).map_err(told)
}

/// Changes the digests [`refused`] gives by `change`, written when it says it
/// did: what it said. A list that doesn't read is `change`d as an empty one
/// when `anew`.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub(crate) fn change_refused(
    place: Place<'_>,
    anew: bool,
    change: impl FnOnce(&mut Vec<String>) -> bool,
) -> Result<bool, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    let mut digests = match read_refused(&vault) {
        Err(Failure::Corrupt) if anew => Vec::new(),
        read => read.map_err(told)?,
    };
    if !change(&mut digests) {
        return Ok(false);
    }
    let bytes = serde_json::to_vec(&digests).map_err(|_| told(Failure::Corrupt))?;
    vault.write(&refused_key(), &bytes).map_err(told)?;
    Ok(true)
}

/// The key of what the agent forgot, kept to be restored (WO-068).
fn forgotten_key() -> String {
    sealed_blobs::key_of(&[b"forgotten"])
}

/// How long a memory the agent forgot may be restored: 30 days.
pub const RESTORE_SECS: u64 = 30 * 86_400;

/// The most forgotten memories kept to be restored; past it, the agent
/// forgets no more until one's 30 days pass:
/// all of them, each at its largest, fit one sealed value.
pub const MAX_FORGOTTEN: usize = 48;

const _: () = assert!(
    MAX_FORGOTTEN * (hatchling_memory::MAX_ENCODED_ITEM_BYTES + 64)
        < sealed_blobs::MAX_CHUNKS * hatchling_vault::MAX_SECRET_BYTES
);

/// A memory the agent forgot (WO-068), sealed beside the items until it's
/// restored or 30 days pass, and never given to a run.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Forgotten {
    /// It, as it was kept.
    pub item: hatchling_memory::MemoryItem,
    /// When it was forgotten, in Unix seconds.
    pub at_secs: u64,
}

/// Those kept, oldest first, without any past [`RESTORE_SECS`] at `now`:
/// whether any were.
///
/// A list that doesn't decode (#1143), as one from a newer build can't
/// after a downgrade, or one with a chunk missing or its head unreadable,
/// is discarded whole and a new one started: the restores it held are
/// lost, but not the owner's say over what they keep, as every forget,
/// the agent's or their own on the Memory page, goes through this list.
/// Nothing of it is kept: a memory the owner forgets is forgotten for
/// good, and its words may be in it. Only what no key explains is
/// discarded: a piece whose seal doesn't open, or a store that fails, is
/// still an error, and the forget refused, as a piece sealed under
/// another key, during a `rekey-vault`, would open once it finishes.
fn forgotten_now(vault: &Kept<'_>, now: u64) -> Result<(Vec<Forgotten>, bool), Failure> {
    let decoded = match vault.read(&forgotten_key()) {
        Ok(None) => Some(Vec::new()),
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).ok(),
        Err(Failure::Corrupt) => None,
        Err(failure) => return Err(failure),
    };
    let mut all: Vec<Forgotten> = if let Some(all) = decoded {
        all
    } else {
        vault.discard(&forgotten_key())?;
        tracing::error!(
            "the list of memories the agent forgot couldn't be read: it's discarded and a new one started, so those it held can't be restored"
        );
        Vec::new()
    };
    let before = all.len();
    all.retain(|forgotten| now < forgotten.at_secs.saturating_add(RESTORE_SECS));
    let dropped = all.len() != before;
    Ok((all, dropped))
}

fn write_forgotten(vault: &Kept<'_>, all: &[Forgotten]) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(all).map_err(|_| Failure::Corrupt)?;
    vault.write(&forgotten_key(), &bytes)
}

/// Keeps `item`, which the agent forgets at `now`, to be restored (WO-068):
/// whether it's kept.
///
/// It's kept before it's removed, so a forget cut short loses nothing.
/// Those past [`RESTORE_SECS`] are dropped. With [`MAX_FORGOTTEN`] kept
/// already, it isn't, and none is let go before its 30 days: the owner was
/// told each may be restored for that long.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn note_forgotten(
    place: Place<'_>,
    item: &hatchling_memory::MemoryItem,
    now: u64,
) -> Result<bool, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    let (mut all, _) = forgotten_now(&vault, now).map_err(told)?;
    all.retain(|forgotten| forgotten.item.id != item.id);
    if all.len() >= MAX_FORGOTTEN {
        return Ok(false);
    }
    all.push(Forgotten {
        item: item.clone(),
        at_secs: now,
    });
    write_forgotten(&vault, &all).map_err(told)?;
    Ok(true)
}

/// What the agent forgot that may still be restored at `now`, oldest
/// first (WO-068). Those past [`RESTORE_SECS`] are dropped for good.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn forgotten(place: Place<'_>, now: u64) -> Result<Vec<Forgotten>, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    let (all, dropped) = forgotten_now(&vault, now).map_err(told)?;
    if dropped {
        write_forgotten(&vault, &all).map_err(told)?;
    }
    Ok(all)
}

/// Takes the memory `id` the agent forgot out of what may be restored at
/// `now` (WO-068): it, when it's there.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn take_forgotten(
    place: Place<'_>,
    id: &MemoryId,
    now: u64,
) -> Result<Option<Forgotten>, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    let (mut all, dropped) = forgotten_now(&vault, now).map_err(told)?;
    let taken = all
        .iter()
        .position(|forgotten| forgotten.item.id == *id)
        .map(|at| all.remove(at));
    if dropped || taken.is_some() {
        write_forgotten(&vault, &all).map_err(told)?;
    }
    Ok(taken)
}

/// The key of when each memory was last forgotten or restored (#1147).
fn turned_key() -> String {
    sealed_blobs::key_of(&[b"forgets-turned"])
}

/// The most memories whose last forget or restore is kept (#1147), the
/// longest ago let go first: all of them, each id at its largest (128
/// bytes), fit one sealed value.
pub const MAX_TURNED: usize = 256;

const _: () = assert!(
    MAX_TURNED * (128 + 32) + 64 < sealed_blobs::MAX_CHUNKS * hatchling_vault::MAX_SECRET_BYTES
);

/// When each memory was last forgotten or restored (#1147), in Unix
/// milliseconds.
///
/// Its floor is the latest of them let go of the record, or when the
/// record was discarded. A memory it doesn't hold counts as turned at the
/// floor, so letting one go can only stale a forget that waited, never let
/// one through.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Turned {
    floor: Option<i64>,
    at: BTreeMap<String, i64>,
}

impl Turned {
    /// When the memory `id` was last forgotten or restored, at the
    /// earliest: the floor when the record doesn't hold it, and none when
    /// nothing it knows of could have.
    #[must_use]
    pub fn at(&self, id: &str) -> Option<i64> {
        match (self.at.get(id).copied(), self.floor) {
            (Some(at), Some(floor)) => Some(at.max(floor)),
            (at, floor) => at.or(floor),
        }
    }
}

/// When each memory was last forgotten or restored. A record that doesn't
/// decode is discarded whole, as the forgotten list is (#1143), so every
/// forget doesn't stop on it, and a new one started whose floor is now:
/// every memory counts as turned then.
fn turned_now(vault: &Kept<'_>) -> Result<Turned, Failure> {
    let decoded = match vault.read(&turned_key()) {
        Ok(None) => Some(Turned::default()),
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).ok(),
        Err(Failure::Corrupt) => None,
        Err(failure) => return Err(failure),
    };
    if let Some(all) = decoded {
        return Ok(all);
    }
    vault.discard(&turned_key())?;
    tracing::error!(
        "when memories were last forgotten or restored couldn't be read: it's discarded, and every forget that waited counts as stale"
    );
    let all = Turned {
        floor: Some(hatchling_scheduler::Timestamp::now().as_millisecond()),
        at: BTreeMap::new(),
    };
    let bytes = serde_json::to_vec(&all).map_err(|_| Failure::Corrupt)?;
    vault.write(&turned_key(), &bytes)?;
    Ok(all)
}

/// Notes that the memory `id` was forgotten, restored or forgotten for good
/// at `at_ms`, Unix milliseconds (#1147): a forget of it that waited from
/// before then forgets nothing when it's approved.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn note_turned(
    place: Place<'_>,
    id: &MemoryId,
    at_ms: i64,
) -> Result<(), hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    let mut all = turned_now(&vault).map_err(told)?;
    let at = all.at.entry(id.as_str().to_owned()).or_insert(at_ms);
    *at = (*at).max(at_ms);
    while all.at.len() > MAX_TURNED {
        let Some((oldest, at)) = all
            .at
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(id, at)| (id.clone(), *at))
        else {
            break;
        };
        all.at.remove(&oldest);
        all.floor = Some(all.floor.map_or(at, |floor| floor.max(at)));
    }
    let bytes = serde_json::to_vec(&all).map_err(|_| told(Failure::Corrupt))?;
    vault.write(&turned_key(), &bytes).map_err(told)
}

/// When each memory was last forgotten or restored, in Unix milliseconds
/// (#1147).
///
/// # Errors
///
/// When the store can't be opened, read, or written after a record that
/// doesn't decode.
pub fn turned(place: Place<'_>) -> Result<Turned, hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    turned_now(&vault).map_err(told)
}

/// What a migration did: items moved into the sealed store, and plaintext
/// files left where they were because they weren't an item.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Migrated {
    /// Items sealed, their plaintext removed.
    pub moved: usize,
    /// Files that weren't an item, left alone and logged.
    pub left: usize,
}

/// Moves the memory root `root`'s plaintext items (0.9 and before) into its
/// sealed store, under `keys` (WO-047).
///
/// Each item is read from its file, checked to be the item its name says,
/// written sealed, and only then its file removed: a migration cut short
/// at any point loses nothing, and run again finishes it. A file that
/// isn't an item is left where it is, and logged. Empty directories are
/// removed after.
///
/// # Errors
///
/// When the sealed store can't be opened or written, or a plaintext file
/// can't be read or removed; nothing is then lost.
pub fn migrate(root: &Path, keys: &dyn OpensStores) -> Result<Migrated, hatchling_memory::Error> {
    let files = hatchling_memory::Files::of_this_user(root);
    let sealed = SealedMemory::new(Place::shared(root), keys).map_err(|error| {
        hatchling_memory::Error::Io {
            source: std::io::Error::other(error.to_string()),
        }
    })?;
    let mut done = Migrated::default();
    for space in files.spaces()? {
        for id in files.ids(&space)? {
            let Some(bytes) = files.get(&space, &id)? else {
                continue;
            };
            let is_item = serde_json::from_slice::<hatchling_memory::MemoryItem>(&bytes)
                .is_ok_and(|item| item.id == id);
            if !is_item {
                tracing::error!(memory_id = %id, "a memory file isn't the item it's named for: left as it is");
                done.left += 1;
                continue;
            }
            sealed.put(&space, &id, &bytes)?;
            files.remove(&space, &id)?;
            done.moved += 1;
        }
    }
    for top in ["user", "project", "session"] {
        remove_empty(&root.join(top));
    }
    if done.moved > 0 || done.left > 0 {
        tracing::info!(
            moved = done.moved,
            left = done.left,
            "memory moved into its sealed store"
        );
    }
    Ok(done)
}

/// Removes `dir` and the directories under it that hold nothing,
/// best-effort: one left is harmless.
pub(crate) fn remove_empty(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty(&entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// Damages the memory `id` where it stands: for a test of one that can't be
/// read.
///
/// # Errors
///
/// When the store can't be opened, read or written.
#[cfg(test)]
pub fn damage(place: Place<'_>, id: &MemoryId) -> Result<(), hatchling_memory::Error> {
    let sealed = published(place)?;
    for space in sealed.spaces()? {
        if sealed.ids(&space)?.contains(id) {
            sealed.put(&space, id, b"{")?;
        }
    }
    Ok(())
}

/// Writes `bytes` as the list of what the agent forgot: for a test of one
/// that can't be read (#1143).
///
/// # Errors
///
/// When the store can't be opened or written.
#[cfg(test)]
pub fn write_forgotten_bytes(
    place: Place<'_>,
    bytes: &[u8],
) -> Result<(), hatchling_memory::Error> {
    let sealed = published(place)?;
    let _held = lock();
    let vault = sealed.vault().map_err(told)?;
    vault.write(&forgotten_key(), bytes).map_err(told)
}

#[cfg(test)]
mod tests;
