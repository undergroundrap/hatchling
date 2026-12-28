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
//! - **An answer counts once.** The head says which it was, before anything
//!   is done of it, and a file that has one never waits again. So a yes cut
//!   short is never put in the inbox twice, and a no isn't undone by a power
//!   cut, nor told as a yes. Only an inbox that refused the file has it wait
//!   again ([`Giving::waits_on`]).
//! - **What's given is what was checked.** A file is read back whole and
//!   only to its hash.
//! - **Bounded, and nothing is evicted.** At most [`WAITING_FILES`] files and
//!   [`WAITING_BYTES`] together. A full store refuses the new file.
//! - **Seven days are seven days, whatever the clock says.** When a file was
//!   given is never written over, and how long it waited isn't told by it: a
//!   clock that was wrong for a moment would end every wait at once. Each
//!   sweep counts what passed since the last one twice, and apart: by
//!   Hatchling's own running time, and by the clock, of whose word at most
//!   [`GAP_SECS`] count at a time, and only past the latest time it ever said.
//!   A file goes once either comes to [`WAITING_SECS`] and one such gap more.
//!   The first is never more than what passed, and the second only by how far
//!   the clock was ahead, a gap at most: so one that's ahead, once or by the
//!   same at every start, cuts no wait short of seven days. One that gets
//!   further ahead from start to start, by more than a day in all, can. When in
//!   doubt it waits longer: with a clock that's right, at most till Hatchling has
//!   started on eight more days, and with any clock, till it has run for eight
//!   days in all, by the hours between its sweeps.
//! - **Only what can't be a file is dropped.** A read that fails for a moment
//!   is an error, and leaves every file where it is; and one file that can't
//!   be read keeps none of the others. While a key change is unfinished
//!   nothing is taken for damaged: it may be under the next key.
//! - **What goes is told first,** and by its name: a stop in between has it
//!   told twice, never not at all.
//! - **Quiet.** One line in the log for each file kept or removed, by its id
//!   and size, never its name.
//!
//! One lock for the process holds each operation together, and none while a
//! file is being put in the inbox: that one is held in memory as being given.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use hatchling_core::SecretName;
use hatchling_core::ui::{FILE_IN_BYTES, FILE_IN_NAME_BYTES};
use hatchling_sys::room_inbox::is_stem;
use hatchling_vault::{OpensStores, STORE_KEY_NEXT, SealedVault, Secret, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::Config;
use crate::library::{chunks_of, hex, is_id, put_run};

#[cfg(doc)]
use crate::library::CHUNK_BYTES;

/// The most files that wait at once.
pub const WAITING_FILES: usize = 20;

/// The most bytes that wait at once, the files together: 64 MiB.
pub const WAITING_BYTES: u64 = 67_108_864;

/// How long a file waits for an answer, in seconds: seven days at least.
pub const WAITING_SECS: u64 = 604_800;

/// The most that passed since the last sweep, by the clock's word alone, that
/// counts, in seconds: a day. Hatchling was off longer than that, or the clock
/// was wrong, and nothing here can say which.
pub const GAP_SECS: u64 = 86_400;

/// What's said of a file whose entries may be under the next key.
const MID_REKEY: &str = "a file that waits can't be read until the key change is finished";

/// What the entries of these files start with.
const ENTRY: &str = "waiting-";

/// What the broker's id for a file on its way in starts with.
const ID: &str = "file-";

/// What's known of a file in memory alone, whatever its head says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// It's being given to the agent now.
    Giving,
    /// It's not in the inbox and waits on, but the disk didn't take that: the
    /// next sweep writes it.
    Back,
}

/// Those files, by id: under the lock that holds each operation together.
static HELD: Mutex<BTreeMap<String, Held>> = Mutex::new(BTreeMap::new());

/// A file that waits for the owner's yes, or did.
#[derive(Clone, PartialEq, Eq)]
pub struct WaitingFile {
    /// The broker's id for it, as it was sent: `file-` and 64 hex digits.
    pub id: String,
    /// The owner's name for it. Untrusted text, only ever shown as text.
    pub name: String,
    /// The stem the inbox will name it for.
    pub stem: String,
    /// Its size.
    pub bytes: u64,
    /// When it was given, in Unix seconds, as the clock said then.
    pub since: u64,
}

impl std::fmt::Debug for WaitingFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaitingFile")
            .field("id", &self.id)
            .field("bytes", &self.bytes)
            .field("since", &self.since)
            .finish_non_exhaustive()
    }
}

/// Why a file waits no longer, as its head says it.
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Answer {
    /// The owner said no.
    No,
    /// They said yes, and what came of it isn't known.
    Yes,
    /// They said yes, and what came of it was told.
    Told,
    /// Nobody answered in time.
    Late,
}

/// A file's head, as the store keeps it.
///
/// A later version may add a field to it: what this one doesn't know is
/// passed over, so going back a version loses no file. An `answer` it doesn't
/// know is damage, so that one may only be added where losing the file is right.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Kept {
    id: String,
    name: String,
    stem: String,
    bytes: u64,
    /// The SHA-256 of its bytes, in lowercase hex. It never leaves here: a
    /// short secret can be guessed from it.
    sha256: String,
    /// When it was given. Never written over.
    since: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<Answer>,
    /// How long Hatchling ran while it waited, in seconds, between sweeps.
    #[serde(default)]
    ran_for: u64,
    /// How long it waited by the clock, in seconds, a gap at most at a time.
    #[serde(default)]
    by_clock: u64,
    /// The latest time the clock said at a sweep since it was given, once
    /// there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seen: Option<u64>,
}

impl Kept {
    /// It, as anyone else may have it.
    fn shown(&self) -> WaitingFile {
        WaitingFile {
            id: self.id.clone(),
            name: self.name.clone(),
            stem: self.stem.clone(),
            bytes: self.bytes,
            since: self.since,
        }
    }

    fn answered(&self, answer: Answer) -> Self {
        Self {
            answer: Some(answer),
            ..self.clone()
        }
    }

    /// It, with what passed since the last sweep counted. The first one only
    /// begins: how long the file was there before isn't known. The two are
    /// kept apart: hours run while the clock is behind `seen` are in its next
    /// jump past that too, and in one sum they'd be counted twice.
    fn counted(&self, passed: Passed) -> Self {
        let Passed { now, ran } = passed;
        let (ran, gap) = self
            .seen
            .map_or((0, 0), |seen| (ran, now.saturating_sub(seen).min(GAP_SECS)));
        Self {
            ran_for: self.ran_for.saturating_add(ran),
            by_clock: self.by_clock.saturating_add(gap),
            seen: Some(self.seen.map_or(now, |seen| seen.max(now))),
            ..self.clone()
        }
    }

    /// Whether nobody answered for it in time: a gap the clock may have made
    /// up is allowed for.
    fn is_over(&self) -> bool {
        self.ran_for.max(self.by_clock) >= WAITING_SECS + GAP_SECS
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

/// When the last sweep was, by a clock nobody can set: none before the first
/// since Hatchling started. There's one for as long as it runs.
#[derive(Debug, Default)]
pub struct LastSweep(Option<Instant>);

impl LastSweep {
    /// The seconds since the last sweep, now that there's one at `at`. However
    /// that one ends: what it counted for the files it could write would
    /// otherwise be counted for them again by the next.
    fn ran(&mut self, at: Instant) -> u64 {
        let last = self.0.replace(at).unwrap_or(at);
        at.saturating_duration_since(last).as_secs()
    }
}

/// What a sweep counts.
#[derive(Clone, Copy)]
struct Passed {
    /// What the clock says, in Unix seconds.
    now: u64,
    /// How long Hatchling ran since its last sweep, in seconds.
    ran: u64,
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

/// What waits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// The files, the oldest first.
    pub files: Vec<WaitingFile>,
    /// How many more there are that can't be read now.
    pub unread: usize,
}

/// Why a sweep removes a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Nobody answered for it in time.
    NoAnswer,
    /// The owner said no, and Hatchling stopped before all of it was gone. It
    /// was never in the inbox.
    LetGo,
    /// Hatchling stopped after a yes was taken: whether the file is in the
    /// inbox isn't known, and it isn't put there again.
    CutShort,
    /// The owner was told what came of their yes: only Hatchling's copy was
    /// left.
    Told,
    /// What's kept says no file that could have waited.
    Damaged,
}

/// A file a sweep removes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swept {
    /// Its id.
    pub id: String,
    /// The file, with the owner's name for it: none when it's damaged.
    pub file: Option<WaitingFile>,
    /// Why.
    pub why: Why,
}

/// What's told of each file a sweep removes, before anything of it goes.
///
/// A file stays where this fails, and is told again by the next sweep. The
/// lock is held meanwhile, so nothing in it may ask the store anything.
pub type Tell<'t> = &'t mut dyn FnMut(&Swept) -> Result<(), String>;

/// The file whose entries go by `key`, as the store has it.
enum Head {
    /// There is none.
    None,
    /// What's there is no file's.
    Damaged,
    /// The file.
    Of(Kept),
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

/// Keeps the first thing that failed, and goes on.
fn note(first: &mut Result<(), String>, done: Result<(), String>) {
    if first.is_ok() {
        *first = done;
    }
}

/// Holds an operation together: what's known of files in memory alone.
fn hold() -> MutexGuard<'static, BTreeMap<String, Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Whether a key change was cut short: some entries may be under the next
    /// key, and look damaged till it's finished.
    fn is_rekeying(&self) -> Result<bool, String> {
        self.root
            .join(STORE_KEY_NEXT)
            .try_exists()
            .map_err(|error| format!("the files that wait can't be listed: {error}"))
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
        Ok(serde_json::from_slice::<Kept>(secret.as_bytes())
            .ok()
            .filter(|file| file.is_sound(key))
            .map_or(Head::Damaged, Head::Of))
    }

    /// The file `id`, if it still waits.
    ///
    /// # Errors
    ///
    /// When it can't be read now, or not before a key change is finished: it
    /// may wait still.
    fn waiting(
        &self,
        held: &BTreeMap<String, Held>,
        vault: &SealedVault<'_>,
        id: &str,
    ) -> Result<Option<Kept>, String> {
        let Some(key) = key_of(id) else {
            return Ok(None);
        };
        Ok(match Self::head(vault, key)? {
            Head::Of(file) if file.answer.is_none() || held.contains_key(id) => Some(Kept {
                answer: None,
                ..file
            }),
            Head::Damaged if self.is_rekeying()? => return Err(String::from(MID_REKEY)),
            Head::Of(_) | Head::Damaged | Head::None => None,
        })
    }

    /// The bytes of `file`, those that were checked: `None` when what's kept
    /// is others.
    ///
    /// # Errors
    ///
    /// When a piece can't be read now: that says nothing of what's there.
    fn read(vault: &SealedVault<'_>, file: &Kept) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let key = key_of(&file.id).unwrap_or_default();
        let whole = usize::try_from(file.bytes).unwrap_or(usize::MAX);
        // Made at its full size and never grown: a copy would be left.
        let mut bytes = Zeroizing::new(vec![0; whole]);
        let mut rest = bytes.as_mut_slice();
        for piece in 0..chunks_of(file.bytes) {
            let secret = match vault.fetch(&named(&piece_name(key, piece))?) {
                Ok(secret) => secret,
                Err(error @ hatchling_vault::Error::Io { .. }) => {
                    return Err(format!("a file that waits can't be read: {error}"));
                }
                Err(_) => return Ok(None),
            };
            let Some((place, after)) = rest.split_at_mut_checked(secret.as_bytes().len()) else {
                return Ok(None);
            };
            place.copy_from_slice(secret.as_bytes());
            rest = after;
        }
        Ok((hex(&Sha256::digest(bytes.as_slice())) == file.sha256).then_some(bytes))
    }

    fn write_head(vault: &SealedVault<'_>, file: &Kept) -> Result<(), String> {
        let bytes = serde_json::to_vec(file)
            .map_err(|error| format!("a file that waits doesn't encode: {error}"))?;
        let head =
            Secret::new(bytes).map_err(|error| format!("a file can't be kept to wait: {error}"))?;
        let key = key_of(&file.id).unwrap_or_default();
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

    /// What keeps a file of `bytes` from being kept, if something does. One
    /// that can't be read counts as the largest there can be.
    fn full(&self, vault: &SealedVault<'_>, bytes: u64) -> Result<Option<Full>, String> {
        let heads = self.found()?.heads;
        if heads.len() >= WAITING_FILES {
            return Ok(Some(Full::Files));
        }
        let held = heads
            .iter()
            .map(|head| match Self::head(vault, head) {
                Ok(Head::Of(file)) => file.bytes,
                Ok(Head::None) => 0,
                Ok(Head::Damaged) | Err(_) => FILE_IN_BYTES,
            })
            .fold(bytes, u64::saturating_add);
        Ok((held > WAITING_BYTES).then_some(Full::Bytes))
    }

    /// Keeps `given`, handed over at `now`, until the owner answers for it.
    /// Where there's no room, what waits no longer goes first, each told to
    /// `tell`.
    ///
    /// # Errors
    ///
    /// When the store can't be read or written, or `given` can't be a file on
    /// its way in. Nothing of it is kept then, but where the disk takes no
    /// removal either: then it may wait like any other.
    pub fn keep(
        &self,
        given: &NewFile<'_>,
        now: u64,
        tell: Tell<'_>,
    ) -> Result<Result<WaitingFile, Full>, String> {
        let file = Kept {
            id: given.id.to_owned(),
            name: given.name.to_owned(),
            stem: given.stem.to_owned(),
            bytes: u64::try_from(given.bytes.len()).unwrap_or(u64::MAX),
            sha256: hex(&Sha256::digest(given.bytes)),
            since: now,
            answer: None,
            ran_for: 0,
            by_clock: 0,
            seen: None,
        };
        let Some(key) = key_of(&file.id).filter(|key| file.is_sound(key)) else {
            return Err(String::from("a file that can't be one isn't kept to wait"));
        };
        let mut held = hold();
        let vault = self.vault()?;
        if self.found()?.heads.contains(key) {
            return Err(String::from("a file by that id is kept already"));
        }
        let mut full = self.full(&vault, file.bytes)?;
        if full.is_some() {
            if let Err(error) = self.clear(&mut held, &vault, None, tell) {
                tracing::warn!(%error, "not all that waits no longer could go");
            }
            full = self.full(&vault, file.bytes)?;
        }
        if let Some(full) = full {
            return Ok(Err(full));
        }
        put_run(&vault, key, &[given.bytes], piece_name)
            .and_then(|()| Self::write_head(&vault, &file))
            .inspect_err(|_| {
                // Even a head that was written: what's said not to be kept
                // isn't. What can't be removed now, the next sweep does, or
                // it waits for an answer like any other.
                let _ = Self::remove(&vault, key, file.bytes);
            })?;
        drop(held);
        tracing::info!(file = %file.id, bytes = file.bytes, "a file waits for the owner's yes");
        Ok(Ok(file.shown()))
    }

    /// What waits, the oldest first. One that's being given is among them
    /// till it's in. One that can't be read is counted, and hides no other.
    ///
    /// # Errors
    ///
    /// When the store can't be read.
    pub fn list(&self) -> Result<Listed, String> {
        let held = hold();
        let vault = self.vault()?;
        let is_rekeying = self.is_rekeying()?;
        let mut files = Vec::new();
        let mut unread = 0_usize;
        for key in self.found()?.heads {
            match Self::head(&vault, &key) {
                Ok(Head::Of(file)) if file.answer.is_none() || held.contains_key(&file.id) => {
                    files.push(file.shown());
                }
                Ok(Head::Damaged) if is_rekeying => unread += 1,
                Ok(Head::Of(_) | Head::Damaged | Head::None) => {}
                Err(_) => unread += 1,
            }
        }
        drop(held);
        files.sort_by(|a, b| (a.since, &a.id).cmp(&(b.since, &b.id)));
        Ok(Listed { files, unread })
    }

    /// The owner's yes to the file `id`: the file, to be put in the inbox.
    /// From here it no longer waits, unless [`Giving::waits_on`] says so.
    ///
    /// # Errors
    ///
    /// When the store can't be read, or the yes can't be written: the file
    /// waits still.
    pub fn give(&self, id: &str) -> Result<Given<'_, 'k>, String> {
        let mut held = hold();
        if held.get(id) == Some(&Held::Giving) {
            return Ok(Given::Going);
        }
        let vault = self.vault()?;
        let Some(file) = self.waiting(&held, &vault, id)? else {
            return Ok(Given::Gone);
        };
        let Some(bytes) = Self::read(&vault, &file)? else {
            if self.is_rekeying()? {
                return Err(String::from(MID_REKEY));
            }
            return Ok(Given::Damaged);
        };
        if let Err(error) = Self::write_head(&vault, &file.answered(Answer::Yes)) {
            // It may have been written all the same.
            if Self::write_head(&vault, &file).is_err() {
                held.insert(file.id, Held::Back);
            }
            return Err(error);
        }
        held.insert(file.id.clone(), Held::Giving);
        drop(held);
        Ok(Given::Now(Giving {
            of: self,
            file,
            bytes,
        }))
    }

    /// The owner's no to the file `id`: the broker's copy goes.
    ///
    /// # Errors
    ///
    /// When the store can't be read, or the file can't be removed. The next
    /// sweep does, where the no was written; it waits still where the disk
    /// took neither.
    pub fn let_go(&self, id: &str) -> Result<LetGo, String> {
        let mut held = hold();
        if held.get(id) == Some(&Held::Giving) {
            return Ok(LetGo::Going);
        }
        let vault = self.vault()?;
        let Some(file) = self.waiting(&held, &vault, id)? else {
            return Ok(LetGo::Gone);
        };
        let key = key_of(id).unwrap_or_default();
        // So that a power cut doesn't bring it back. On a disk too full to
        // write it, the removal has to do.
        let written = Self::write_head(&vault, &file.answered(Answer::No));
        let removed = Self::remove(&vault, key, file.bytes);
        if written.is_ok() || removed.is_ok() {
            held.remove(id);
        }
        removed?;
        drop(held);
        tracing::info!(file = %file.id, bytes = file.bytes, "the owner didn't give a file: it's gone");
        Ok(LetGo::Removed)
    }

    /// Counts what passed since the `last` sweep for each file that waits, up
    /// to `at` and by the clock `now`, in Unix seconds, and removes what waits
    /// no longer: each file nobody answered for in time, each whose answer
    /// was cut short, each that's damaged, and every piece no file has, one
    /// cut short as it was written too. Each file is told to `tell` first.
    ///
    /// # Errors
    ///
    /// When the store can't be read, or, once it has gone through all of it,
    /// the first thing that couldn't be read, told, counted or removed: the
    /// next sweep goes on from there.
    pub fn sweep(
        &self,
        last: &mut LastSweep,
        now: u64,
        at: Instant,
        tell: Tell<'_>,
    ) -> Result<(), String> {
        let ran = last.ran(at);
        let passed = Passed { now, ran };
        let mut held = hold();
        let vault = self.vault()?;
        self.clear(&mut held, &vault, Some(passed), tell)
    }

    /// [`sweep`](Self::sweep), under a lock that's held. With nothing that
    /// `passed`, as when a file needs room, no wait is counted.
    fn clear(
        &self,
        held: &mut BTreeMap<String, Held>,
        vault: &SealedVault<'_>,
        passed: Option<Passed>,
        tell: Tell<'_>,
    ) -> Result<(), String> {
        let mut found = self.found()?;
        let is_rekeying = self.is_rekeying()?;
        let mut first = Ok(());
        for key in &found.heads {
            let id = format!("{ID}{key}");
            let done = Self::settled(held, vault, &id, passed)
                .map(|swept| swept.filter(|of| of.why != Why::Damaged || !is_rekeying))
                .and_then(|swept| {
                    let Some(swept) = swept else {
                        return Ok(false);
                    };
                    tell(&swept)?;
                    Self::remove_entry(vault, &named(&head_name(key))?)?;
                    tracing::info!(file = %id, why = ?swept.why, "a file no longer waits for the owner's yes");
                    Ok(true)
                });
            // The pieces of one that stays do too.
            if done != Ok(true) {
                found.pieces.remove(key);
            }
            note(&mut first, done.map(|_| ()));
        }
        for piece in found.pieces.values().flatten() {
            note(&mut first, Self::remove_entry(vault, piece));
        }
        for cut in &found.cut {
            let removed = std::fs::remove_file(cut)
                .map_err(|error| format!("a write cut short can't be removed: {error}"));
            note(&mut first, removed);
        }
        first
    }

    /// Whether the file `id` goes, and why, with what `passed` counted for
    /// it. One nobody answered for in time is written as such before it's
    /// told, so it never waits again.
    fn settled(
        held: &mut BTreeMap<String, Held>,
        vault: &SealedVault<'_>,
        id: &str,
        passed: Option<Passed>,
    ) -> Result<Option<Swept>, String> {
        let known = held.get(id).copied();
        if known == Some(Held::Giving) {
            return Ok(None);
        }
        let mut file = match Self::head(vault, key_of(id).unwrap_or_default())? {
            Head::None => return Ok(None),
            Head::Damaged => {
                return Ok(Some(Swept {
                    id: id.to_owned(),
                    file: None,
                    why: Why::Damaged,
                }));
            }
            Head::Of(file) => file,
        };
        if known == Some(Held::Back) {
            file.answer = None;
            Self::write_head(vault, &file)?;
            held.remove(id);
        }
        let why = match file.answer {
            Some(Answer::No) => Why::LetGo,
            Some(Answer::Yes) => Why::CutShort,
            Some(Answer::Told) => Why::Told,
            Some(Answer::Late) => Why::NoAnswer,
            None => {
                let counted = passed.map_or_else(|| file.clone(), |passed| file.counted(passed));
                if !counted.is_over() {
                    if counted != file {
                        Self::write_head(vault, &counted)?;
                    }
                    return Ok(None);
                }
                // On a disk too full to write it, the removal has to do.
                let _ = Self::write_head(vault, &counted.answered(Answer::Late));
                Why::NoAnswer
            }
        };
        Ok(Some(Swept {
            id: id.to_owned(),
            file: Some(file.shown()),
            why,
        }))
    }
}

/// A file the owner allowed, on its way to the inbox.
///
/// Dropped without a word, as when what puts it fails, it's one whose answer
/// was cut short: it doesn't wait again, and the next sweep removes it.
pub struct Giving<'w, 'k> {
    of: &'w WaitingFiles<'k>,
    /// It, as it was kept before the yes.
    file: Kept,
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
    pub fn file(&self) -> WaitingFile {
        self.file.shown()
    }

    /// Its bytes, those that were checked.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// It's in the inbox, or nobody can say that it isn't, and the owner was
    /// told which: the broker's copy goes. Said before they're told, a stop in
    /// between would leave them never told.
    ///
    /// # Errors
    ///
    /// When it can't be removed. The next sweep does, and it doesn't wait
    /// meanwhile.
    pub fn over(self) -> Result<(), String> {
        let held = hold();
        let key = key_of(&self.file.id).unwrap_or_default();
        let vault = self.of.vault()?;
        // So that a copy that can't go now isn't told as a yes cut short.
        let _ = WaitingFiles::write_head(&vault, &self.file.answered(Answer::Told));
        WaitingFiles::remove(&vault, key, self.file.bytes)?;
        drop(held);
        tracing::info!(file = %self.file.id, bytes = self.file.bytes, "a file the owner allowed no longer waits");
        Ok(())
    }

    /// The inbox refused it: it waits for another yes, or a no.
    ///
    /// # Errors
    ///
    /// When the disk doesn't take that, as when it's full. It waits all the
    /// same, and the next sweep writes it. Only a Hatchling that stops before
    /// then no longer knows that the file isn't in the inbox: the sweep after
    /// tells it as a yes that was cut short.
    pub fn waits_on(self) -> Result<(), String> {
        let mut held = hold();
        let written = self
            .of
            .vault()
            .and_then(|vault| WaitingFiles::write_head(&vault, &self.file));
        if written.is_err() {
            held.insert(self.file.id.clone(), Held::Back);
        }
        drop(held);
        written
    }
}

impl Drop for Giving<'_, '_> {
    fn drop(&mut self) {
        let mut held = hold();
        if held.get(&self.file.id) == Some(&Held::Giving) {
            held.remove(&self.file.id);
        }
    }
}

#[cfg(test)]
#[path = "waiting_files/tests.rs"]
mod tests;
