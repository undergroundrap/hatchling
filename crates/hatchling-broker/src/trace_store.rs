//! The model trace store (WO-060): what each run's model was sent and
//! answered, as the broker forwarded it, sealed.
//!
//! A session's [`crate::run_trace::Recorder`] is kept here when the
//! session ends, as one run: a head (its cell, its chat, when it started,
//! and its calls) and each call's bodies, in `Store::TRACE` under the
//! vault's key, so the files are noise without it.
//!
//! - **Bounded:** a run keeps at most [`crate::run_trace::MAX_RUN_BYTES`]
//!   of bodies, and the store the last [`MAX_RUNS`] runs from the last
//!   [`MAX_AGE_SECS`], the oldest pruned first, each time one is kept.
//! - **The owner's alone:** read only through the local API's owner-only
//!   `manage_runs` ([`handle`]); no session op reaches it.
//! - **Forgotten with its conversation:** a new conversation forgets the
//!   traces of its chat's runs from before it, and a deleted chat's go with it
//!   ([`forget_chat`]).
//! - **None with tracing off:** whatever was kept while it was on is removed
//!   as the broker starts, whole and unopened ([`remove_left`]). It's no store
//!   then, and no key of it is needed, by a start or by a rekey.
//! - **Listed until it's gone:** a run that couldn't all be removed stays in
//!   the list, for the next removal to finish (#1427).
//! - **Not in backups:** a trace is for looking into a run, not for
//!   restoring ([`crate::backup`]).

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use hatchling_core::ui::{
    CallSide, RunsOp, RunsResult, TRACE_CALLS_PAGE, TRACE_PART_BYTES, TracedCall, TracedRun,
};
use hatchling_vault::{OpensStores, SealedVault, Store};
use serde::{Deserialize, Serialize};

use crate::error::damaged_at;
use crate::run_trace::{Bodies, Call, Recorder, WHOLE_EVERY};
use crate::sealed_blobs;

/// The most runs the store keeps.
pub const MAX_RUNS: usize = 200;

/// How long the store keeps a run: 7 days, in seconds.
pub const MAX_AGE_SECS: i64 = 7 * 24 * 60 * 60;

/// Held around each read of the index, and each change of it from its read to
/// its write, so no run kept meanwhile falls out of the list (#1427).
/// Nothing that holds it waits for another lock.
static INDEX: Mutex<()> = Mutex::new(());

/// Holds what one change to the store at a time holds: a test that forks
/// does, or its child could start with it held by a thread it doesn't have.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    INDEX.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run the store keeps, as listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// The run's name in the store: its cell and when it started.
    pub run: String,
    /// The chat it answered in; none for background work.
    pub chat: Option<String>,
    /// When it started, in Unix seconds.
    pub started: i64,
    /// How many model calls it made.
    #[serde(default)]
    pub calls: u32,
    /// The bytes of the bodies kept.
    #[serde(default)]
    pub bytes: u64,
}

/// A run's head: what it is, and its calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    /// The run's cell.
    pub cell: String,
    /// The chat it answered in; none for background work.
    pub chat: Option<String>,
    /// When it started, in Unix seconds.
    pub started: i64,
    /// Its model calls, in order.
    pub calls: Vec<Call>,
}

/// The store's list of runs, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Index {
    runs: Vec<Listed>,
}

/// The trace store, over its sealed vault.
pub struct TraceStore<'k> {
    root: &'k Path,
    keys: &'k dyn OpensStores,
}

impl std::fmt::Debug for TraceStore<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceStore")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// The store's key of the index.
fn index_key() -> String {
    sealed_blobs::key_of(&[b"index"])
}

/// The store's key of `run`'s head.
fn head_key(run: &str) -> String {
    sealed_blobs::key_of(&[b"head", run.as_bytes()])
}

/// The store's key of `run`'s call at `position`, its `side`.
fn body_key(run: &str, position: u32, side: &[u8]) -> String {
    sealed_blobs::key_of(&[b"body", run.as_bytes(), &position.to_be_bytes(), side])
}

/// A run's name in the store: its cell and when it started, so two
/// sessions of one cell are two runs.
#[must_use]
pub fn run_name(cell: &str, started: i64) -> String {
    format!("{cell}@{started}")
}

/// The bytes of the bodies kept of `calls`.
fn kept_bytes(calls: &[Call]) -> u64 {
    calls
        .iter()
        .map(Call::stored_bytes)
        .fold(0, u64::saturating_add)
}

/// The request of the call at `position` in `calls`, rebuilt byte for
/// byte from what `stored` reads of each call's request, through the
/// earlier requests it shares with: at most [`WHOLE_EVERY`]. `None` when
/// it wasn't kept.
///
/// # Errors
///
/// When a request can't be read, or what's stored doesn't rebuild to the
/// size forwarded, as a damaged store's wouldn't.
fn rebuilt_request(
    calls: &[Call],
    position: u32,
    stored: impl Fn(u32) -> Result<Option<Vec<u8>>, String>,
) -> Result<Option<Vec<u8>>, String> {
    let damaged = || String::from("a trace's request doesn't rebuild from what's stored");
    // The chain back to a request stored whole, the newest first.
    let mut chain = Vec::new();
    let mut at = position;
    loop {
        let Some(call) = calls.iter().find(|call| call.position == at && call.kept) else {
            return if chain.is_empty() {
                Ok(None)
            } else {
                Err(damaged())
            };
        };
        chain.push((call.position, call.shared, call.request_bytes));
        match call.shared {
            None => break,
            Some(shared) if shared.base >= at => {
                return Err(String::from(
                    "a trace's request shares with no earlier request",
                ));
            }
            Some(_) if chain.len() >= usize::try_from(WHOLE_EVERY).unwrap_or(usize::MAX) => {
                return Err(String::from(
                    "a trace's request rebuilds through more requests than are ever stored apart",
                ));
            }
            Some(shared) => at = shared.base,
        }
    }
    let mut request: Option<Vec<u8>> = None;
    for (at, shared, size) in chain.into_iter().rev() {
        let Some(middle) = stored(at)? else {
            return Err(damaged());
        };
        let whole = match (shared, request) {
            (None, _) => middle,
            (Some(shared), Some(earlier)) => {
                crate::run_trace::rebuilt(&earlier, shared, &middle).ok_or_else(damaged)?
            }
            (Some(_), None) => return Err(damaged()),
        };
        if u64::try_from(whole.len()).ok() != Some(size) {
            return Err(damaged());
        }
        request = Some(whole);
    }
    Ok(request)
}

/// A kept run, as the owner is shown it.
fn traced_run(listed: Listed) -> TracedRun {
    TracedRun {
        run: listed.run,
        chat: listed.chat,
        started: listed.started,
        calls: listed.calls,
        bytes: listed.bytes,
    }
}

/// A call, as the owner is shown it.
const fn traced_call(call: &Call) -> TracedCall {
    TracedCall {
        position: call.position,
        started: call.started,
        ended: call.ended,
        status: call.status,
        request_bytes: call.request_bytes,
        reply_bytes: call.reply_bytes,
        kept: call.kept,
    }
}

/// Part `part` of `body`, each part [`TRACE_PART_BYTES`] but the last.
/// An empty body is one empty part 0, of 0.
fn part_of(body: &[u8], part: u32) -> RunsResult {
    let size = usize::try_from(TRACE_PART_BYTES).unwrap_or(usize::MAX);
    let parts = body.len().div_ceil(size);
    let at = usize::try_from(part).unwrap_or(usize::MAX);
    // A part starts inside the body; the one empty body has only part 0.
    let chunk = match at.checked_mul(size).and_then(|start| body.get(start..)) {
        Some(rest) if !rest.is_empty() || at == 0 => {
            rest.get(..size.min(rest.len())).unwrap_or_default()
        }
        _ => return RunsResult::NotFound,
    };
    RunsResult::Part {
        part,
        parts: u32::try_from(parts).unwrap_or(u32::MAX),
        bytes: u64::try_from(body.len()).unwrap_or(u64::MAX),
        data: base64::engine::general_purpose::STANDARD.encode(chunk),
    }
}

/// Answers the owner's `op` on their runs (WO-060) from the store
/// `config` gives the broker, opened with `keys`. Only the owner's
/// `manage_runs` calls it.
pub fn handle(config: &crate::Config, keys: &dyn OpensStores, op: &RunsOp) -> RunsResult {
    let Some(traces) = TraceStore::of(config, keys) else {
        return RunsResult::Off;
    };
    traces.answer(op).unwrap_or_else(|error| {
        tracing::warn!(%error, "the owner's runs couldn't be read");
        RunsResult::Failed
    })
}

fn failed(what: &str, error: &sealed_blobs::Failure) -> String {
    format!("the trace store couldn't {what}: {error:?}")
}

/// Forgets the traces of `chat`'s runs that started before `before`, in Unix
/// seconds.
///
/// They're in the store `config` gives, opened with `keys`. With tracing off
/// nothing is kept, so whatever is left from before goes ([`remove_left`]).
///
/// # Errors
///
/// Why some of them are still there.
pub fn forget_chat(
    config: &crate::Config,
    keys: &dyn OpensStores,
    chat: &str,
    before: i64,
) -> Result<(), String> {
    TraceStore::of(config, keys).map_or_else(
        || remove_left(config),
        |traces| traces.forget_chat_before(chat, before).map(drop),
    )
}

/// What a deleted chat leaves where runs' traces are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forgotten {
    /// Nothing that a later try would find.
    Whole,
    /// Tracing is off, and some of what it kept while it was on is still
    /// there. Whose isn't known, as a broker with tracing off has no key of
    /// it. Each start tries again, whatever chats there are, and one with
    /// tracing on lets go of the deleted chats' ([`forget_unlisted_chats`]).
    TracingLeft,
}

/// Forgets the traces of the runs of the side chat `chat`, which was deleted
/// (WO-078), as [`forget_chat`] does.
///
/// What a later try for this chat couldn't help is logged, and holds up
/// nothing: a list of them that's damaged, and what tracing left.
///
/// # Errors
///
/// Why some of them are still there, for a later try.
pub fn forget_deleted_chat(
    config: &crate::Config,
    keys: &dyn OpensStores,
    chat: &str,
) -> Result<Forgotten, String> {
    let Some(traces) = TraceStore::of(config, keys) else {
        return Ok(match remove_left(config) {
            Ok(()) => Forgotten::Whole,
            Err(error) => {
                tracing::error!(%error, "tracing is off, but some of what it had kept is still there");
                Forgotten::TracingLeft
            }
        });
    };
    if let Err(error) = traces.forget_chat_before(chat, i64::MAX) {
        if traces.may_hold(chat) {
            return Err(error);
        }
        tracing::warn!(%error, "a deleted chat isn't held up by the runs' traces that are still there");
    }
    Ok(Forgotten::Whole)
}

/// Forgets, as the broker starts, the traces of the chats `is_gone` names,
/// and says how many runs' went.
///
/// A chat deleted with tracing off may have left them
/// ([`Forgotten::TracingLeft`]), and they're found again once it's on. With
/// tracing off, this does nothing.
///
/// # Errors
///
/// Why some of them are still there: the next start tries again.
pub fn forget_unlisted_chats(
    config: &crate::Config,
    keys: &dyn OpensStores,
    is_gone: impl Fn(&str) -> bool,
) -> Result<usize, String> {
    let Some(traces) = TraceStore::of(config, keys) else {
        return Ok(0);
    };
    traces.change_index(|vault, index| {
        traces.remove_runs(vault, index, |_, listed| {
            listed.chat.as_deref().is_some_and(&is_gone)
        })
    })?
}

/// How long one try at removing what tracing left may take. What's still
/// there after it goes at the next.
const LEFT_LIMIT: Duration = Duration::from_secs(10);

/// The directory `path` when it's one itself, and this user's: none when
/// nothing is there. A link, a file or another user's directory isn't
/// Hatchling's to remove, nor followed: it's logged, and none.
fn own_directory(path: PathBuf) -> Result<Option<PathBuf>, String> {
    let seen = match std::fs::symlink_metadata(&path) {
        Ok(seen) => seen,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("what tracing left can't be looked at: {error}")),
    };
    if seen.is_dir() && seen.uid() == hatchling_sys::euid() {
        return Ok(Some(path));
    }
    tracing::warn!(
        path = %path.display(),
        "left alone what's where runs' traces were kept: it isn't a directory of Hatchling's own"
    );
    Ok(None)
}

/// With tracing off, removes all that was kept while it was on, whole and
/// unopened: no key of it is needed, however old, damaged or lost it is.
///
/// Tried as the broker starts ([`remove_left_at_start`]), then with each new
/// conversation and each deleted chat, until it's gone. With tracing on, it
/// does nothing.
///
/// Only a directory of this user's own is emptied, and no link is followed,
/// there or in it. One with another of Hatchling's directories in it is left
/// whole, and so is one that another broker traces in ([`hold`]). Its own name may stay, empty, where only another user can take it
/// out of the directory it's in.
///
/// # Errors
///
/// Why some of it is still there.
pub fn remove_left(config: &crate::Config) -> Result<(), String> {
    remove_left_within(config, LEFT_LIMIT)
}

/// [`remove_left`], a try taking `limit` at most.
fn remove_left_within(config: &crate::Config, limit: Duration) -> Result<(), String> {
    let Some(left) = config.scheduler.traces_left() else {
        return Ok(());
    };
    // One at a time: what another is removing isn't what couldn't go.
    let _alone = INDEX.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(left) = own_directory(left)? else {
        return Ok(());
    };
    // Claimed until it's gone: a broker that's to trace there waits meanwhile.
    // One this user can't open is no broker's, and is emptied all the same.
    let claim = hatchling_sys::claim_dir(&left);
    if claim.is_none() && std::fs::File::open(&left).is_ok() {
        return Err(String::from(
            "another Hatchling keeps what its runs' models are sent there",
        ));
    }
    if !std::fs::read_dir(&left).is_ok_and(|mut held| held.next().is_none()) {
        if crate::sweep::holds_state(&left, config).map_err(|error| error.to_string())? {
            return Err(String::from(
                "another of Hatchling's directories is in what tracing left",
            ));
        }
        let emptied = hatchling_sys::empty_tree(&left, &[hatchling_sys::euid()], limit)
            .map_err(|error| error.to_string())?;
        if emptied != hatchling_sys::Removed::Whole {
            return Err(String::from(
                "some of what tracing left couldn't be removed",
            ));
        }
        tracing::info!("tracing is off: what it had kept of earlier runs is removed");
    }
    let _emptied = std::fs::remove_dir(&left);
    Ok(())
}

/// With tracing on, holds the directory `config` traces in, made if there's
/// none, for as long as the result is kept: another broker on the same
/// scheduler directory, with tracing off, removes none of it ([`remove_left`]).
/// `None` with tracing off, or when it can't be held, which is logged: the
/// broker serves all the same.
///
/// A removal going on there is waited for, which ends within its own limit.
pub(crate) fn hold(
    config: &crate::Config,
    keys: &dyn OpensStores,
) -> Option<hatchling_sys::HeldLock> {
    let store = TraceStore::of(config, keys)?;
    held(&store)
        .inspect_err(|error| {
            tracing::warn!(%error, "where runs' traces are kept isn't held: another Hatchling with tracing off may remove them");
        })
        .ok()
}

/// The directory of `store`, held. When it was removed while this waited for
/// it, what's held isn't at that path any more, so it's made and held again.
fn held(store: &TraceStore<'_>) -> Result<hatchling_sys::HeldLock, String> {
    for _ in 0..3 {
        drop(store.vault()?);
        let hold = || {
            let dir = std::fs::File::open(store.root)?;
            let held = dir.metadata()?.ino();
            let lock = hatchling_sys::HeldLock::shared(dir)?;
            let there = std::fs::metadata(store.root).is_ok_and(|there| there.ino() == held);
            Ok::<_, std::io::Error>(there.then_some(lock))
        };
        if let Some(dir) = hold().map_err(|error| format!("it can't be held: {error}"))? {
            return Ok(dir);
        }
    }
    Err(String::from("it's removed each time it's made"))
}

/// [`remove_left`], as the broker starts: a start never stops at it. What
/// couldn't go is logged, and tried again while it serves.
pub(crate) fn remove_left_at_start(config: &crate::Config) {
    if let Err(error) = remove_left(config) {
        tracing::error!(%error, "tracing is off, but some of what it had kept is still there");
    }
}

/// What tracing left, when the start couldn't remove it: the broker keeps
/// its reach of it, to try again.
pub(crate) fn still_left(config: &crate::Config) -> Option<PathBuf> {
    own_directory(config.scheduler.traces_left()?)
        .ok()
        .flatten()
}

impl<'k> TraceStore<'k> {
    /// The store `config` gives the broker, opened with `keys`; `None`
    /// when tracing is off or scheduling is.
    #[must_use]
    pub fn of(config: &'k crate::Config, keys: &'k dyn OpensStores) -> Option<Self> {
        let root = config.scheduler.trace.as_path();
        (!root.as_os_str().is_empty()).then_some(Self { root, keys })
    }

    fn vault(&self) -> Result<SealedVault<'_>, String> {
        SealedVault::open_in(self.root, self.keys, Store::TRACE)
            .map_err(|error| format!("the trace store can't be opened: {error}"))
    }

    fn index(vault: &SealedVault<'_>) -> Result<Index, String> {
        match sealed_blobs::read(vault, &index_key()) {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "the trace store's index doesn't read: {}",
                    damaged_at(&error)
                )
            }),
            Ok(None) => Ok(Index::default()),
            Err(error) => Err(failed("read its index", &error)),
        }
    }

    fn write_index(vault: &SealedVault<'_>, index: &Index) -> Result<(), String> {
        let bytes = serde_json::to_vec(index)
            .map_err(|error| format!("the trace store's index doesn't write: {error}"))?;
        sealed_blobs::write(vault, &index_key(), &bytes)
            .map_err(|error| failed("write its index", &error))
    }

    /// Reads the index, lets `change` change it, and writes what it made of
    /// it, with nothing else at it from the read to the write.
    fn change_index<T>(
        &self,
        change: impl FnOnce(&SealedVault<'_>, &mut Index) -> T,
    ) -> Result<T, String> {
        let _alone = INDEX.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let was = Self::index(&vault)?;
        let mut index = was.clone();
        let done = change(&vault, &mut index);
        if index != was {
            Self::write_index(&vault, &index)?;
        }
        Ok(done)
    }

    /// Keeps a session's `recorded` calls as one run of `cell`, in `chat`,
    /// that `started` then, and prunes the store as of `now`. A run with no
    /// model call isn't kept.
    ///
    /// # Errors
    ///
    /// When the store can't be opened, read or written. Bodies written
    /// before a failure are left unlisted, never shown.
    pub fn keep(
        &self,
        cell: &str,
        chat: Option<&str>,
        started: i64,
        recorded: Recorder,
        now: i64,
    ) -> Result<(), String> {
        if recorded.is_empty() {
            return Ok(());
        }
        let vault = self.vault()?;
        let run = run_name(cell, started);
        let (calls, bodies) = recorded.finish();
        let (count, kept) = (
            u32::try_from(calls.len()).unwrap_or(u32::MAX),
            kept_bytes(&calls),
        );
        for Bodies {
            position,
            request,
            reply,
        } in &bodies
        {
            sealed_blobs::write(&vault, &body_key(&run, *position, b"request"), request)
                .map_err(|error| failed("keep a request", &error))?;
            if let Some(reply) = reply {
                sealed_blobs::write(&vault, &body_key(&run, *position, b"reply"), reply)
                    .map_err(|error| failed("keep a reply", &error))?;
            }
        }
        let head = Head {
            cell: cell.to_owned(),
            chat: chat.map(str::to_owned),
            started,
            calls,
        };
        let bytes = serde_json::to_vec(&head)
            .map_err(|error| format!("a trace's head doesn't write: {error}"))?;
        sealed_blobs::write(&vault, &head_key(&run), &bytes)
            .map_err(|error| failed("keep a head", &error))?;
        self.change_index(|vault, index| {
            index.runs.retain(|listed| listed.run != run);
            index.runs.push(Listed {
                run,
                chat: chat.map(str::to_owned),
                started,
                calls: count,
                bytes: kept,
            });
            index.runs.sort_by_key(|listed| listed.started);
            self.prune(vault, index, now);
        })
    }

    /// Drops the runs past [`MAX_AGE_SECS`] as of `now`, then the oldest
    /// past [`MAX_RUNS`]. One that can't be removed is logged, and tried
    /// again the next time.
    fn prune(&self, vault: &SealedVault<'_>, index: &mut Index, now: i64) {
        let too_old = |listed: &Listed| now.saturating_sub(listed.started) > MAX_AGE_SECS;
        let over = index.runs.len().saturating_sub(MAX_RUNS);
        let done = self.remove_runs(vault, index, |at, listed| at < over || too_old(listed));
        if let Err(error) = done {
            tracing::warn!(%error, "the trace store isn't all pruned");
        }
    }

    /// Removes the runs of `index` that `goes` names, each with its place in
    /// the list, and says how many. One that can't all be removed stays in
    /// the list, and the rest go all the same.
    ///
    /// # Errors
    ///
    /// How many couldn't be removed, and why the first of them couldn't.
    fn remove_runs(
        &self,
        vault: &SealedVault<'_>,
        index: &mut Index,
        goes: impl Fn(usize, &Listed) -> bool,
    ) -> Result<usize, String> {
        let (mut gone, mut stay, mut why) = (0_usize, 0_usize, None);
        for (at, listed) in std::mem::take(&mut index.runs).into_iter().enumerate() {
            if goes(at, &listed) {
                match self.remove_run(vault, &listed) {
                    Ok(()) => {
                        gone += 1;
                        continue;
                    }
                    Err(error) => {
                        stay += 1;
                        why.get_or_insert(error);
                    }
                }
            }
            index.runs.push(listed);
        }
        why.map_or(Ok(gone), |why| {
            Err(format!("{stay} runs' traces are still there: {why}"))
        })
    }

    /// Removes every body `listed` kept, then its head, the list of them:
    /// only once they're all gone, so what a failure leaves is found the next
    /// time. When its head doesn't read, the index still says how many calls
    /// it has.
    ///
    /// # Errors
    ///
    /// When a part can't be removed: every other body went.
    fn remove_run(&self, vault: &SealedVault<'_>, listed: &Listed) -> Result<(), String> {
        let run = listed.run.as_str();
        let calls = match sealed_blobs::read(vault, &head_key(run)) {
            Ok(Some(bytes)) => serde_json::from_slice::<Head>(&bytes).map_or(0, |head| {
                u32::try_from(head.calls.len()).unwrap_or(u32::MAX)
            }),
            Ok(None) | Err(_) => 0,
        };
        let mut why = None;
        for position in 0..calls.max(listed.calls) {
            for side in [&b"request"[..], b"reply"] {
                let body = body_key(run, position, side);
                if let Err(error) = sealed_blobs::remove_whole(vault, self.root, &body) {
                    why.get_or_insert_with(|| failed("remove a body", &error));
                }
            }
        }
        if let Some(why) = why {
            return Err(why);
        }
        sealed_blobs::remove_whole(vault, self.root, &head_key(run))
            .map(|_| ())
            .map_err(|error| failed("remove a head", &error))
    }

    /// The runs the store keeps, oldest first.
    ///
    /// # Errors
    ///
    /// When the store can't be opened or read.
    pub fn list(&self) -> Result<Vec<Listed>, String> {
        let _alone = INDEX.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self::index(&self.vault()?)?.runs)
    }

    /// `run`'s head, if the store keeps it.
    ///
    /// # Errors
    ///
    /// When the store can't be opened or read.
    pub fn head(&self, run: &str) -> Result<Option<Head>, String> {
        if !self.list()?.iter().any(|listed| listed.run == run) {
            return Ok(None);
        }
        let vault = self.vault()?;
        match sealed_blobs::read(&vault, &head_key(run)) {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!("a trace's head doesn't read: {}", damaged_at(&error))),
            Ok(None) => Ok(None),
            Err(error) => Err(failed("read a head", &error)),
        }
    }

    /// The bodies of `run`'s call at `position`, when they were kept: its
    /// request rebuilt as it was forwarded.
    ///
    /// # Errors
    ///
    /// When the store can't be opened or read.
    pub fn bodies(&self, run: &str, position: u32) -> Result<Option<Bodies>, String> {
        let Some(head) = self.head(run)? else {
            return Ok(None);
        };
        let Some(call) = head.calls.iter().find(|call| call.position == position) else {
            return Ok(None);
        };
        if !call.kept {
            return Ok(None);
        }
        let vault = self.vault()?;
        let read = |at: u32, side: &[u8]| {
            sealed_blobs::read(&vault, &body_key(run, at, side))
                .map_err(|error| failed("read a body", &error))
        };
        let Some(request) = rebuilt_request(&head.calls, position, |at| read(at, b"request"))?
        else {
            return Ok(None);
        };
        Ok(Some(Bodies {
            position,
            request,
            reply: read(position, b"reply")?,
        }))
    }

    /// The answer to the owner's `op`.
    fn answer(&self, op: &RunsOp) -> Result<RunsResult, String> {
        match op {
            RunsOp::List => Ok(RunsResult::Listed {
                runs: self.list()?.into_iter().rev().map(traced_run).collect(),
            }),
            RunsOp::Trace { run, from } => {
                let Some(head) = self.head(run)? else {
                    return Ok(RunsResult::NotFound);
                };
                let start = usize::try_from(*from).unwrap_or(usize::MAX);
                let page = usize::try_from(TRACE_CALLS_PAGE).unwrap_or(usize::MAX);
                let calls: Vec<_> = head
                    .calls
                    .iter()
                    .skip(start)
                    .take(page)
                    .map(traced_call)
                    .collect();
                let end = start.saturating_add(calls.len());
                let next = if end < head.calls.len() {
                    u32::try_from(end).ok()
                } else {
                    None
                };
                Ok(RunsResult::Trace {
                    run: TracedRun {
                        run: run.clone(),
                        chat: head.chat,
                        started: head.started,
                        calls: u32::try_from(head.calls.len()).unwrap_or(u32::MAX),
                        bytes: kept_bytes(&head.calls),
                    },
                    calls,
                    next,
                })
            }
            RunsOp::Call {
                run,
                position,
                side,
                part,
            } => {
                let Some(head) = self.head(run)? else {
                    return Ok(RunsResult::NotFound);
                };
                if !head.calls.iter().any(|call| call.position == *position) {
                    return Ok(RunsResult::NotFound);
                }
                let body = self.bodies(run, *position)?.and_then(|bodies| match side {
                    CallSide::Request => Some(bodies.request),
                    CallSide::Reply => bodies.reply,
                });
                Ok(body.map_or(RunsResult::NotKept, |body| part_of(&body, *part)))
            }
        }
    }

    /// Whether a later try may find traces of `chat`'s runs here: some are
    /// listed, or the list can't be looked at for now. None are found by a
    /// list that's damaged.
    fn may_hold(&self, chat: &str) -> bool {
        let _alone = INDEX.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(vault) = self.vault() else {
            return true;
        };
        let index = match sealed_blobs::read(&vault, &index_key()) {
            Ok(Some(bytes)) => serde_json::from_slice::<Index>(&bytes).ok(),
            Ok(None) => Some(Index::default()),
            Err(sealed_blobs::Failure::Vault(error))
                if !crate::schedule_ops::damaged_entry(&error) =>
            {
                return true;
            }
            Err(_) => None,
        };
        let Some(index) = index else {
            tracing::error!(
                "the list of runs' traces is damaged: a deleted chat's may still be there, until they're reset"
            );
            return false;
        };
        index
            .runs
            .iter()
            .any(|listed| listed.chat.as_deref() == Some(chat))
    }

    /// Forgets the traces of `chat`'s runs that started before `before`,
    /// as a new conversation in that chat leaves them behind: their heads,
    /// bodies and listing. Background runs, and other chats', stay. Says how
    /// many went.
    ///
    /// # Errors
    ///
    /// When the store can't be opened, read or written, or a run can't all be
    /// removed: the others went, and that one is still listed, for the next
    /// time.
    pub fn forget_chat_before(&self, chat: &str, before: i64) -> Result<usize, String> {
        self.change_index(|vault, index| {
            self.remove_runs(vault, index, |_, listed| {
                listed.chat.as_deref() == Some(chat) && listed.started < before
            })
        })?
    }
}

#[cfg(test)]
#[path = "trace_store_tests.rs"]
#[allow(
    clippy::redundant_pub_crate,
    reason = "a run that can't be removed, for the tests of what is said then"
)]
pub(crate) mod tests;

#[cfg(test)]
#[path = "trace_store_api_tests.rs"]
mod api_tests;
