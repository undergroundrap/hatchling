//! The files that wait for the owner's yes (#1525): each one they gave that
//! holds a secret, or couldn't be checked for one.
//!
//! The threat is a run that reads such a file before the owner allows it. A
//! file in the Room's inbox can be read by any run, so until the yes it isn't
//! there: the broker keeps it here, sealed, where no cell reaches.
//!
//! - **In the Library's sealed store,** under names of its own that the
//!   Library never reads, so a backup, a key change and a reset take these
//!   files as they take the Library's. A file is a head, `waiting-<id>`,
//!   which says what it is, and its bytes in pieces of [`CHUNK_BYTES`],
//!   `waiting-<id>-<n>`. The id is the broker's, random: two files of one
//!   name are two files.
//! - **A stop leaves nothing half done.** The pieces are written first and
//!   the head last, so a file cut short is no file. A removal takes the head
//!   first. Pieces no head names, and a write that never got its name, go
//!   with the next [`WaitingFiles::sweep`].
//! - **An answer counts once.** It's written in the head before anything is
//!   done of it, and a file that has one never waits again. So a yes cut
//!   short is never put in the inbox twice, and a no isn't undone by a power
//!   cut. Only an inbox that refused the file has it wait again
//!   ([`Giving::waits_on`]).
//! - **What's given is what was checked.** A file is read back whole and
//!   only to its hash.
//! - **Bounded, and nothing is evicted.** At most [`WAITING_FILES`] files and
//!   [`WAITING_BYTES`] together, each for [`WAITING_SECS`]. A full store
//!   refuses the new file.
//! - **Only what can't be read is dropped.** A read that fails for a moment
//!   is an error, and leaves every file where it is.
//! - **Quiet.** One line in the log for each file kept or removed, by its id
//!   and size, never its name.
//!
//! One lock for the process holds each operation together, and none while a
//! file is being put in the inbox: that one is held in memory as being given.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::SecretName;
use hatchling_core::ui::{FILE_IN_BYTES, FILE_IN_NAME_BYTES};
use hatchling_sys::room_inbox::is_stem;
use hatchling_vault::{OpensStores, SealedVault, Secret, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::Config;
use crate::library::{Library, chunks_of, hex, is_id, put_run};

#[cfg(doc)]
use crate::library::CHUNK_BYTES;

/// The most files that wait at once.
pub const WAITING_FILES: usize = 20;

/// The most bytes that wait at once, the files together: 64 MiB.
pub const WAITING_BYTES: u64 = 67_108_864;

/// How long a file waits for an answer, in seconds: seven days.
pub const WAITING_SECS: u64 = 604_800;

/// What the entries of these files start with.
const ENTRY: &str = "waiting-";

/// What the broker's id for a file on its way in starts with.
const ID: &str = "file-";

/// The files being given to the agent now, by id: under the lock that holds
/// each operation together.
static GOING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// A file that waits for the owner's yes.
///
/// A later version may add to it: what this one doesn't know is passed over,
/// so going back a version loses no file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WaitingFile {
    /// The broker's id for it, as it was sent: `file-` and 64 hex digits.
    pub id: String,
    /// The owner's name for it. Untrusted text, only ever shown as text.
    pub name: String,
    /// The stem the inbox will name it for.
    pub stem: String,
    /// Its size.
    pub bytes: u64,
    /// The SHA-256 of its bytes, in lowercase hex.
    pub sha256: String,
    /// When it was given, in Unix seconds.
    pub since: u64,
    /// Whether the owner's answer was taken: it never waits again.
    #[serde(default)]
    answered: bool,
}

impl WaitingFile {
    /// Whether nobody answered for it in time.
    const fn is_over(&self, now: u64) -> bool {
        now.saturating_sub(self.since) >= WAITING_SECS
    }

    /// Whether it still waits for an answer.
    const fn waits(&self, now: u64) -> bool {
        !self.answered && !self.is_over(now)
    }

    /// Whether this can be the file whose entries go by `key`.
    fn is_sound(&self, key: &str) -> bool {
        key_of(&self.id) == Some(key)
            && self.name.len() <= FILE_IN_NAME_BYTES
            && is_stem(&self.stem)
            && self.bytes <= FILE_IN_BYTES
            && is_id(&self.sha256)
    }
}

/// A file to keep until the owner answers.
#[derive(Clone, Copy)]
pub struct NewFile<'f> {
    /// The broker's id for it.
    pub id: &'f str,
    /// The owner's name for it, cut to [`FILE_IN_NAME_BYTES`].
    pub name: &'f str,
    /// The stem the inbox will name it for.
    pub stem: &'f str,
    /// The file, as it was checked.
    pub bytes: &'f [u8],
}

impl std::fmt::Debug for NewFile<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewFile")
            .field("id", &self.id)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

/// Why a file isn't kept to wait: there's no more room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Full {
    /// [`WAITING_FILES`] wait already.
    Files,
    /// It would take them past [`WAITING_BYTES`].
    Bytes,
}

impl Full {
    /// It, as the owner is told.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Files => "20 files wait for your yes already: answer for one of them first",
            Self::Bytes => {
                "with this file, more than 64 MiB would wait for your yes: answer for another one first"
            }
        }
    }
}

/// What a yes comes to.
#[derive(Debug)]
pub enum Given<'w, 'k> {
    /// The file, whole, to be put in the inbox.
    Now(Giving<'w, 'k>),
    /// It's being given already.
    Going,
    /// No file by that id waits: it was answered for, or nobody did in time.
    Gone,
    /// It can't be read back as it was checked. It waits still, for a no.
    Damaged,
}

/// What a no comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetGo {
    /// The broker's copy is gone.
    Removed,
    /// It's being given to the agent.
    Going,
    /// No file by that id waits.
    Gone,
}

/// Why a file no longer waits though the owner didn't say no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Nobody answered for it within [`WAITING_SECS`].
    NoAnswer,
    /// Hatchling stopped after an answer was taken: whether the file is in
    /// the inbox isn't known, and it isn't put there again.
    CutShort,
    /// What's kept says no file that could have waited.
    Damaged,
}

/// A file a sweep removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swept {
    /// Its id.
    pub id: String,
    /// Why.
    pub why: Why,
}

/// The file whose entries go by `key`, as the store has it.
enum Head {
    /// There is none.
    None,
    /// What's there is no file's.
    Damaged,
    /// The file.
    Of(WaitingFile),
}

/// The entries of these files, by key.
#[derive(Default)]
struct Found {
    /// Each head's key.
    heads: BTreeSet<String>,
    /// The pieces, by the key of the file they're of.
    pieces: BTreeMap<String, Vec<SecretName>>,
    /// Writes a stop cut short, before they had their entry's name.
    cut: Vec<PathBuf>,
}

/// The key a file's entries go by: the hex digits of its id.
fn key_of(id: &str) -> Option<&str> {
    id.strip_prefix(ID).filter(|key| is_id(key))
}

/// The name of the head of the file `key`.
fn head_name(key: &str) -> String {
    format!("{ENTRY}{key}")
}

/// The name of piece `piece` of the file `key`.
fn piece_name(key: &str, piece: u64) -> String {
    format!("{ENTRY}{key}-{piece}")
}

/// Whether `name` is that of a write of one of these entries that hasn't its
/// entry's name yet: with the lock held nothing is being written, so it's one
/// a stop cut short, and nothing else would ever remove it.
fn is_cut(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.strip_prefix(ENTRY))
        .is_some_and(|rest| rest.strip_suffix(".tmp").is_some())
}

/// `raw` as an entry's name.
fn named(raw: &str) -> Result<SecretName, String> {
    raw.parse()
        .map_err(|_| String::from("the name of a waiting file's entry is invalid"))
}

/// Holds an operation together: the files being given now.
fn hold() -> MutexGuard<'static, BTreeSet<String>> {
    GOING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The files that wait for the owner's yes, in the Library's sealed store.
pub struct WaitingFiles<'k> {
    root: &'k Path,
    keys: &'k dyn OpensStores,
}

impl std::fmt::Debug for WaitingFiles<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaitingFiles")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl<'k> WaitingFiles<'k> {
    /// Those of `config`, whose stores `keys` open: none where the Library
    /// is off, as there is nowhere to keep them.
    #[must_use]
    pub fn of(config: &'k Config, keys: &'k dyn OpensStores) -> Option<Self> {
        let root = config.scheduler.library.as_path();
        (!root.as_os_str().is_empty()).then_some(Self { root, keys })
    }

    fn vault(&self) -> Result<SealedVault<'_>, String> {
        SealedVault::open_in(self.root, self.keys, Store::LIBRARY)
            .map_err(|error| format!("the files that wait can't be opened: {error}"))
    }

    /// What the store has of these files, by the names of its entries.
    fn found(&self) -> Result<Found, String> {
        let unread = |error| format!("the files that wait can't be listed: {error}");
        let mut found = Found::default();
        for entry in std::fs::read_dir(self.root).map_err(unread)? {
            let entry = entry.map_err(unread)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if is_cut(name) {
                found.cut.push(entry.path());
            }
            let Some(rest) = name.strip_prefix(ENTRY) else {
                continue;
            };
            let (key, piece) = rest
                .split_once('-')
                .map_or((rest, None), |(key, piece)| (key, Some(piece)));
            if !is_id(key) {
                continue;
            }
            if piece.is_none() {
                found.heads.insert(key.to_owned());
            } else if let Ok(name) = named(&format!("{ENTRY}{rest}")) {
                found.pieces.entry(key.to_owned()).or_default().push(name);
            }
        }
        Ok(found)
    }

    /// The file `key`.
    ///
    /// # Errors
    ///
    /// When it can't be read now: that says nothing of what's there.
    fn head(vault: &SealedVault<'_>, key: &str) -> Result<Head, String> {
        let secret = match vault.fetch(&named(&head_name(key))?) {
            Ok(secret) => secret,
            Err(hatchling_vault::Error::NotFound { .. }) => return Ok(Head::None),
            Err(error @ hatchling_vault::Error::Io { .. }) => {
                return Err(format!("a file that waits can't be read: {error}"));
            }
            Err(_) => return Ok(Head::Damaged),
        };
        Ok(serde_json::from_slice::<WaitingFile>(secret.as_bytes())
            .ok()
            .filter(|file| file.is_sound(key))
            .map_or(Head::Damaged, Head::Of))
    }

    /// The file `id`, if it still waits at `now`.
    fn waiting(vault: &SealedVault<'_>, id: &str, now: u64) -> Result<Option<WaitingFile>, String> {
        let Some(key) = key_of(id) else {
            return Ok(None);
        };
        Ok(match Self::head(vault, key)? {
            Head::Of(file) if file.waits(now) => Some(file),
            Head::Of(_) | Head::Damaged | Head::None => None,
        })
    }

    fn write_head(vault: &SealedVault<'_>, key: &str, file: &WaitingFile) -> Result<(), String> {
        let bytes = serde_json::to_vec(file)
            .map_err(|error| format!("a file that waits doesn't encode: {error}"))?;
        let head =
            Secret::new(bytes).map_err(|error| format!("a file can't be kept to wait: {error}"))?;
        vault
            .store_quietly(&named(&head_name(key))?, &head)
            .map_err(|error| format!("a file that waits can't be written: {error}"))
    }

    fn remove_entry(vault: &SealedVault<'_>, name: &SecretName) -> Result<(), String> {
        match vault.remove_quietly(name) {
            Ok(()) | Err(hatchling_vault::Error::NotFound { .. }) => Ok(()),
            Err(error) => Err(format!("a file that waited can't be removed: {error}")),
        }
    }

    /// Removes the file `key` of `bytes`: once its head is gone it's no
    /// file, and pieces that couldn't go are left for the next sweep.
    fn remove(vault: &SealedVault<'_>, key: &str, bytes: u64) -> Result<(), String> {
        Self::remove_entry(vault, &named(&head_name(key))?)?;
        for piece in 0..chunks_of(bytes) {
            if let Err(error) = Self::remove_entry(vault, &named(&piece_name(key, piece))?) {
                tracing::warn!(%error, "a piece of a file that waited is left for the next sweep");
            }
        }
        Ok(())
    }

    /// Keeps `given`, handed over at `now`, until the owner answers for it.
    ///
    /// # Errors
    ///
    /// When the store can't be read or written, or `given` can't be a file on
    /// its way in. Nothing of it is kept then.
    pub fn keep(&self, given: &NewFile<'_>, now: u64) -> Result<Result<WaitingFile, Full>, String> {
        let file = WaitingFile {
            id: given.id.to_owned(),
            name: given.name.to_owned(),
            stem: given.stem.to_owned(),
            bytes: u64::try_from(given.bytes.len()).unwrap_or(u64::MAX),
            sha256: hex(&Sha256::digest(given.bytes)),
            since: now,
            answered: false,
        };
        let Some(key) = key_of(&file.id).filter(|key| file.is_sound(key)) else {
            return Err(String::from("a file that can't be one isn't kept to wait"));
        };
        let _held = hold();
        let vault = self.vault()?;
        let heads = self.found()?.heads;
        if heads.contains(key) {
            return Err(String::from("a file by that id is kept already"));
        }
        // One that's damaged, or over its time, counts till a sweep removes
        // it: it's on the disk still.
        if heads.len() >= WAITING_FILES {
            return Ok(Err(Full::Files));
        }
        let mut held = 0_u64;
        for head in &heads {
            if let Head::Of(other) = Self::head(&vault, head)? {
                held = held.saturating_add(other.bytes);
            }
        }
        if held.saturating_add(file.bytes) > WAITING_BYTES {
            return Ok(Err(Full::Bytes));
        }
        put_run(&vault, key, &[given.bytes], piece_name)
            .and_then(|()| Self::write_head(&vault, key, &file))
            .inspect_err(|_| {
                // Even a head that was written: what's said not to be kept
                // isn't. What can't be removed now, the next sweep does, or
                // it waits for an answer like any other.
                let _ = Self::remove(&vault, key, file.bytes);
            })?;
        tracing::info!(file = %file.id, bytes = file.bytes, "a file waits for the owner's yes");
        Ok(Ok(file))
    }

    /// What waits at `now`, the oldest first. One that's being given is
    /// among them till it's in.
    ///
    /// # Errors
    ///
    /// When the store can't be read.
    pub fn list(&self, now: u64) -> Result<Vec<WaitingFile>, String> {
        let going = hold();
        let vault = self.vault()?;
        let mut files = Vec::new();
        for key in self.found()?.heads {
            if let Head::Of(file) = Self::head(&vault, &key)? {
                if file.waits(now) || going.contains(&file.id) {
                    files.push(file);
                }
            }
        }
        drop(going);
        files.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
        Ok(files)
    }

    /// The owner's yes to the file `id`, at `now`: the file, to be put in the
    /// inbox. From here it no longer waits, unless [`Giving::waits_on`] says
    /// so.
    ///
    /// # Errors
    ///
    /// When the store can't be read, or the yes can't be written: the file
    /// waits still.
    pub fn give(&self, id: &str, now: u64) -> Result<Given<'_, 'k>, String> {
        let mut going = hold();
        if going.contains(id) {
            return Ok(Given::Going);
        }
        let vault = self.vault()?;
        let Some(file) = Self::waiting(&vault, id, now)? else {
            return Ok(Given::Gone);
        };
        let key = key_of(id).unwrap_or_default();
        let whole = Library::read_run(&vault, key, 0, file.bytes, piece_name)?
            .filter(|bytes| hex(&Sha256::digest(bytes.as_slice())) == file.sha256);
        let Some(bytes) = whole else {
            return Ok(Given::Damaged);
        };
        if let Err(error) = Self::answer(&vault, key, &file) {
            // It may have been written all the same.
            let _ = Self::write_head(&vault, key, &file);
            return Err(error);
        }
        going.insert(file.id.clone());
        drop(going);
        Ok(Given::Now(Giving {
            of: self,
            file,
            bytes,
        }))
    }

    /// Writes that `file` has its answer.
    fn answer(vault: &SealedVault<'_>, key: &str, file: &WaitingFile) -> Result<(), String> {
        let answered = WaitingFile {
            answered: true,
            ..file.clone()
        };
        Self::write_head(vault, key, &answered)
    }

    /// The owner's no to the file `id`, at `now`: the broker's copy goes.
    ///
    /// # Errors
    ///
    /// When the store can't be read, or the file can't be removed.
    pub fn let_go(&self, id: &str, now: u64) -> Result<LetGo, String> {
        let going = hold();
        if going.contains(id) {
            return Ok(LetGo::Going);
        }
        let vault = self.vault()?;
        let Some(file) = Self::waiting(&vault, id, now)? else {
            return Ok(LetGo::Gone);
        };
        let key = key_of(id).unwrap_or_default();
        // So that a power cut doesn't bring it back. On a disk too full to
        // write it, the removal has to do.
        let _ = Self::answer(&vault, key, &file);
        Self::remove(&vault, key, file.bytes)?;
        drop(going);
        tracing::info!(file = %file.id, bytes = file.bytes, "the owner didn't give a file: it's gone");
        Ok(LetGo::Removed)
    }

    /// Removes, at `now`, what waits no longer: each file nobody answered
    /// for in time, each whose answer was cut short, each that's damaged,
    /// and every piece no file has, one cut short as it was written too. Says
    /// which files went.
    ///
    /// A file given while the clock was ahead of `now` counts from `now`, or
    /// it would wait for as long as the clock was wrong.
    ///
    /// # Errors
    ///
    /// When the store can't be read, or something can't be removed: the next
    /// sweep goes on from there.
    pub fn sweep(&self, now: u64) -> Result<Vec<Swept>, String> {
        let going = hold();
        let vault = self.vault()?;
        let mut found = self.found()?;
        let mut swept = Vec::new();
        for key in &found.heads {
            let id = format!("{ID}{key}");
            let why = match Self::head(&vault, key)? {
                Head::None => continue,
                _ if going.contains(&id) => None,
                Head::Damaged => Some(Why::Damaged),
                Head::Of(file) if file.answered => Some(Why::CutShort),
                Head::Of(file) if file.is_over(now) => Some(Why::NoAnswer),
                Head::Of(file) if file.since > now => {
                    Self::write_head(&vault, key, &WaitingFile { since: now, ..file })?;
                    None
                }
                Head::Of(_) => None,
            };
            let Some(why) = why else {
                found.pieces.remove(key);
                continue;
            };
            Self::remove_entry(&vault, &named(&head_name(key))?)?;
            tracing::info!(file = %id, ?why, "a file no longer waits for the owner's yes");
            swept.push(Swept { id, why });
        }
        for piece in found.pieces.values().flatten() {
            Self::remove_entry(&vault, piece)?;
        }
        for cut in &found.cut {
            std::fs::remove_file(cut)
                .map_err(|error| format!("a write cut short can't be removed: {error}"))?;
        }
        drop(going);
        Ok(swept)
    }
}

/// A file the owner allowed, on its way to the inbox.
///
/// Dropped without a word, as when what puts it fails, it's one whose answer
/// was cut short: it doesn't wait again, and the next sweep removes it.
pub struct Giving<'w, 'k> {
    of: &'w WaitingFiles<'k>,
    file: WaitingFile,
    bytes: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Giving<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Giving")
            .field("id", &self.file.id)
            .field("bytes", &self.file.bytes)
            .finish_non_exhaustive()
    }
}

impl Giving<'_, '_> {
    /// The file it is.
    #[must_use]
    pub const fn file(&self) -> &WaitingFile {
        &self.file
    }

    /// Its bytes, those that were checked.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// It's in the inbox, or nobody can say that it isn't: the broker's copy
    /// goes.
    ///
    /// # Errors
    ///
    /// When it can't be removed. The next sweep does, and it doesn't wait
    /// meanwhile.
    pub fn over(self) -> Result<(), String> {
        let going = hold();
        let key = key_of(&self.file.id).unwrap_or_default();
        let vault = self.of.vault()?;
        WaitingFiles::remove(&vault, key, self.file.bytes)?;
        drop(going);
        tracing::info!(file = %self.file.id, bytes = self.file.bytes, "a file the owner allowed no longer waits");
        Ok(())
    }

    /// The inbox refused it: it waits for another yes, or a no.
    ///
    /// # Errors
    ///
    /// When that can't be written. It may not wait then: the owner looks at
    /// what does, and gives it again.
    pub fn waits_on(self) -> Result<(), String> {
        let going = hold();
        let key = key_of(&self.file.id).unwrap_or_default();
        let vault = self.of.vault()?;
        let written = WaitingFiles::write_head(&vault, key, &self.file);
        drop(going);
        written
    }
}

impl Drop for Giving<'_, '_> {
    fn drop(&mut self) {
        hold().remove(&self.file.id);
    }
}

#[cfg(test)]
#[path = "waiting_files/tests.rs"]
mod tests;
