//! Words the owner refused to have kept (#803, #824), kept across restarts.
//!
//! The owner refuses a memory's words when they:
//! - say no to keeping them on a card, or skip them on one;
//! - reject them on their Review page;
//! - forget a memory already kept.
//!
//! From then on, nothing keeps those words without the owner. A chat's
//! automatic keep and the memory loop both check here first. A card may
//! still ask: the owner can change their mind.
//!
//! - **The words, not the proposal.** A refusal is keyed by the words
//!   alone, spacing and case aside, so a new kind or reason can't make a
//!   refused memory new.
//! - **A digest, never the words.** The owner said no to them, and some
//!   were forgotten. What's kept is SHA-256 of the words, in the owner's
//!   directory, where no run can reach.
//! - **Where the memory is kept** (WO-082). The words refused in a side chat
//!   kept separate are among that chat's own entries, sealed, and go with it:
//!   no other chat can learn from a refusal what was said there, nor it what
//!   was refused elsewhere.
//! - **Bounded.** At most [`MAX_REFUSED`] in each place, the oldest let go.
//! - **Strict when unreadable.** A file that can't be read refuses every
//!   memory, and the broker's log says why.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use sha2::{Digest as _, Sha256};

use crate::SchedulerConfig;
use crate::memory_sealed::Place;

/// The file the refusals are kept in, in the owner's directory.
const REFUSED_FILE: &str = "memory-refused.json";

/// The most refusals kept: past it, the oldest is let go.
pub const MAX_REFUSED: usize = 1024;

/// The most bytes the file is read to: every digest, and room.
const MAX_FILE_BYTES: u64 = 96 * 1024;

/// One change to the file at a time, within this broker.
static WRITES: Mutex<()> = Mutex::new(());

/// The refusals, as they're kept: digests, oldest first.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    digests: Vec<String>,
}

/// What `words` are refused as: SHA-256 of them, spacing and case aside, as
/// hex.
#[must_use]
pub fn digest(words: &str) -> String {
    let normal = words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    crate::approval::hex_token("", &Sha256::digest(normal.as_bytes()))
}

/// The refusals kept in `dir`: none when there's no file yet, `None` when
/// what's there doesn't read.
fn read(dir: &Path) -> Option<Kept> {
    let file = match std::fs::File::open(dir.join(REFUSED_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Kept::default()),
        Err(error) => {
            tracing::error!(%error, "the owner's refused memories can't be read: every memory is refused");
            return None;
        }
    };
    let mut text = Vec::new();
    let read = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut text);
    let whole = u64::try_from(text.len()).is_ok_and(|len| len <= MAX_FILE_BYTES);
    match serde_json::from_slice::<Kept>(&text) {
        Ok(kept) if read.is_ok() && whole => Some(kept),
        _ => {
            tracing::error!("the owner's refused memories don't read: every memory is refused");
            None
        }
    }
}

/// Whether the owner refused to have `words` kept at `place`, where
/// `scheduler` keeps their choices. Nothing is refused here when scheduling
/// keeps nothing, and everything is when the refusals don't read.
#[must_use]
pub fn refused(scheduler: &SchedulerConfig, place: Place<'_>, words: &str) -> bool {
    let digest = digest(words);
    if place.is_own() {
        return match crate::memory_sealed::refused(place) {
            Ok(digests) => digests.contains(&digest),
            Err(error) => {
                tracing::error!(%error, "what the owner refused in a side chat can't be read: every memory is refused there");
                true
            }
        };
    }
    if !scheduler.enabled() {
        return false;
    }
    read(&scheduler.owner_dir()).is_none_or(|kept| kept.digests.contains(&digest))
}

/// Adds `digest` to those refused, the oldest let go past [`MAX_REFUSED`]:
/// whether it wasn't there.
fn add(digests: &mut Vec<String>, digest: String) -> bool {
    if digests.contains(&digest) {
        return false;
    }
    digests.push(digest);
    let over = digests.len().saturating_sub(MAX_REFUSED);
    digests.drain(..over);
    true
}

/// Takes `digest` from those refused: whether it was there.
fn take(digests: &mut Vec<String>, digest: &str) -> bool {
    let before = digests.len();
    digests.retain(|kept| *kept != digest);
    digests.len() != before
}

/// What `words` are refused as, and what they say without the asking to
/// remember it ([`crate::memory_asked::however_asked`]).
fn digests(words: &str) -> Vec<String> {
    let all = crate::memory_asked::however_asked(words);
    all.iter().map(|words| digest(words)).collect()
}

/// Keeps that the owner refused to have `words` kept at `place`, from now
/// on, written whole beside and put in place.
///
/// No run's message has anything kept from here on by asking for it
/// ([`crate::conversation_taint::forgot`]).
///
/// Refusals that didn't read are started over: they were already unreadable, and this one is kept.
///
/// # Errors
///
/// Why it couldn't be kept: scheduling keeps nothing
/// ([`std::io::ErrorKind::Unsupported`]), or the write failed.
pub fn refuse(scheduler: &SchedulerConfig, place: Place<'_>, words: &str) -> std::io::Result<()> {
    crate::conversation_taint::forgot(scheduler.owner_dir());
    let digests = digests(words);
    let add_all = |kept: &mut Vec<String>| {
        let mut added = false;
        for digest in digests {
            added |= add(kept, digest);
        }
        added
    };
    if place.is_own() {
        return crate::memory_sealed::change_refused(place, true, add_all)
            .map(|_| ())
            .map_err(std::io::Error::other);
    }
    if !scheduler.enabled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "scheduling is off: there's no place to keep a refusal",
        ));
    }
    let dir = scheduler.owner_dir();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut kept = read(&dir).unwrap_or_default();
    if add_all(&mut kept.digests) {
        write(&dir, &kept)?;
    }
    Ok(())
}

/// Lifts the owner's refusal of `words` at `place` (WO-068): a memory they
/// restored may be kept automatically again. Whether one was lifted.
///
/// Refusals that don't read are left as they are: every memory stays refused.
///
/// # Errors
///
/// Why it couldn't be lifted: scheduling keeps nothing
/// ([`std::io::ErrorKind::Unsupported`]), the file doesn't read, or the
/// write failed.
pub fn lift(scheduler: &SchedulerConfig, place: Place<'_>, words: &str) -> std::io::Result<bool> {
    let digests = digests(words);
    let take_all = |kept: &mut Vec<String>| {
        let mut taken = false;
        for digest in &digests {
            taken |= take(kept, digest);
        }
        taken
    };
    if place.is_own() {
        return crate::memory_sealed::change_refused(place, false, take_all)
            .map_err(std::io::Error::other);
    }
    if !scheduler.enabled() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "scheduling is off: there's no refusal to lift",
        ));
    }
    let dir = scheduler.owner_dir();
    let _held = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut kept = read(&dir).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the owner's refused memories don't read",
        )
    })?;
    if !take_all(&mut kept.digests) {
        return Ok(false);
    }
    write(&dir, &kept).map(|()| true)
}

/// Writes `kept` in `dir`, whole beside and put in place.
fn write(dir: &Path, kept: &Kept) -> std::io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let next = dir.join(format!("{REFUSED_FILE}.next"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&next)?
        .write_all(&serde_json::to_vec(kept)?)?;
    std::fs::rename(&next, dir.join(REFUSED_FILE))
}

/// [`refuse`], logged when it fails: the owner's no is still held for this
/// broker's life, by the approvals ledger.
pub fn refuse_logged(scheduler: &SchedulerConfig, place: Place<'_>, words: &str) {
    if let Err(error) = refuse(scheduler, place, words) {
        tracing::error!(%error, "the owner's refusal of a memory wasn't kept past this broker's life");
    }
}

#[cfg(test)]
#[path = "memory_refused_tests.rs"]
mod tests;
