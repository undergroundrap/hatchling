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
//!   traces of its chat's runs from before it ([`TraceStore::forget_chat_before`]).
//! - **Not in backups:** a trace is for looking into a run, not for
//!   restoring ([`crate::backup`]).

use std::path::Path;

use base64::Engine as _;
use hatchling_core::ui::{
    CallSide, RunsOp, RunsResult, TRACE_CALLS_PAGE, TRACE_PART_BYTES, TracedCall, TracedRun,
};
use hatchling_vault::{OpensStores, SealedVault, Store};
use serde::{Deserialize, Serialize};

use crate::run_trace::{Bodies, Call, Recorder, WHOLE_EVERY};
use crate::sealed_blobs;

/// The most runs the store keeps.
pub const MAX_RUNS: usize = 200;

/// How long the store keeps a run: 7 days, in seconds.
pub const MAX_AGE_SECS: i64 = 7 * 24 * 60 * 60;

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
#[derive(Debug, Default, Serialize, Deserialize)]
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
            Ok(Some(bytes)) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("the trace store's index doesn't read: {error}")),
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
        let mut index = Self::index(&vault)?;
        index.runs.retain(|listed| listed.run != run);
        index.runs.push(Listed {
            run,
            chat: chat.map(str::to_owned),
            started,
            calls: count,
            bytes: kept,
        });
        index.runs.sort_by_key(|listed| listed.started);
        Self::prune(&vault, &mut index, now);
        Self::write_index(&vault, &index)
    }

    /// Drops the runs past [`MAX_AGE_SECS`] as of `now`, then the oldest
    /// past [`MAX_RUNS`]: their heads and bodies, then their listing.
    fn prune(vault: &SealedVault<'_>, index: &mut Index, now: i64) {
        let too_old = |listed: &Listed| now.saturating_sub(listed.started) > MAX_AGE_SECS;
        let over = index.runs.len().saturating_sub(MAX_RUNS);
        let (dropped, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut index.runs)
            .into_iter()
            .enumerate()
            .partition(|(at, listed)| *at < over || too_old(listed));
        index.runs = kept.into_iter().map(|(_, listed)| listed).collect();
        for (_, listed) in dropped {
            Self::remove_run(vault, &listed.run);
        }
    }

    /// Removes `run`'s head and every body it kept. A part that's already
    /// gone, or can't be removed, is logged: pruning carries on.
    fn remove_run(vault: &SealedVault<'_>, run: &str) {
        let head = match sealed_blobs::read(vault, &head_key(run)) {
            Ok(Some(bytes)) => serde_json::from_slice::<Head>(&bytes).ok(),
            _ => None,
        };
        for call in head.map(|head| head.calls).unwrap_or_default() {
            for side in [&b"request"[..], b"reply"] {
                if let Err(error) = sealed_blobs::remove(vault, &body_key(run, call.position, side))
                {
                    tracing::warn!(?error, "a trace's body couldn't be removed");
                }
            }
        }
        if let Err(error) = sealed_blobs::remove(vault, &head_key(run)) {
            tracing::warn!(?error, "a trace's head couldn't be removed");
        }
    }

    /// The runs the store keeps, oldest first.
    ///
    /// # Errors
    ///
    /// When the store can't be opened or read.
    pub fn list(&self) -> Result<Vec<Listed>, String> {
        Ok(Self::index(&self.vault()?)?.runs)
    }

    /// `run`'s head, if the store keeps it.
    ///
    /// # Errors
    ///
    /// When the store can't be opened or read.
    pub fn head(&self, run: &str) -> Result<Option<Head>, String> {
        let vault = self.vault()?;
        if !Self::index(&vault)?
            .runs
            .iter()
            .any(|listed| listed.run == run)
        {
            return Ok(None);
        }
        match sealed_blobs::read(&vault, &head_key(run)) {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| format!("a trace's head doesn't read: {error}")),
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

    /// Forgets the traces of `chat`'s runs that started before `before`,
    /// as a new conversation in that chat leaves them behind: their heads,
    /// bodies and listing. Background runs, and other chats', stay.
    ///
    /// # Errors
    ///
    /// When the store can't be opened, read or written.
    pub fn forget_chat_before(&self, chat: &str, before: i64) -> Result<usize, String> {
        let vault = self.vault()?;
        let mut index = Self::index(&vault)?;
        let (forgotten, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut index.runs)
            .into_iter()
            .partition(|listed| listed.chat.as_deref() == Some(chat) && listed.started < before);
        index.runs = kept;
        for listed in &forgotten {
            Self::remove_run(&vault, &listed.run);
        }
        Self::write_index(&vault, &index)?;
        Ok(forgotten.len())
    }
}

#[cfg(test)]
#[path = "trace_store_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "trace_store_api_tests.rs"]
mod api_tests;
