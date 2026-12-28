//! Agent side of the memory protocol.
//!
//! The framing and message vocabulary live in [`hatchling_core`]; this
//! module is the agent's behavior: validate the scope client-side,
//! send one op per frame, and require a well-formed [`MemoryResult`]
//! in reply. Must only be called on a [`Ready`](crate::Ready) cell —
//! the typestate enforces this.
//!
//! Scope discipline: the agent says `user`, `project`, or `session`.
//! The `project` spelling carries no name — the broker resolves its
//! configured project identity. Anything else is rejected before any
//! I/O (the broker re-validates regardless: the agent's bytes are
//! never trusted).

use std::os::unix::net::UnixStream;

use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::{MemoryOp, MemoryResult, SessionRequest, SessionResponse};

use crate::Error;

/// The scope spellings the agent may send. `Project` carries no name:
/// the broker asserts the project identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryScope {
    /// The user's own memory.
    User,
    /// Project memory (broker-asserted identity).
    Project,
    /// Ephemeral session memory (broker-minted session id).
    Session,
}

impl MemoryScope {
    const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
            Self::Session => "session",
        }
    }
}

/// Stores one memory item under (`scope`, `id`).
///
/// `retention` is `keep` or `ttl-secs:<n>`: there is no default, the
/// caller names it explicitly.
///
/// # Errors
///
/// Returns [`Error::MemoryDenied`] if the broker holds no grant,
/// [`Error::MemoryFailed`] on a broker-side backend failure,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn store(
    stream: &UnixStream,
    scope: MemoryScope,
    id: &str,
    content: &str,
    tags: &[&str],
    retention: &str,
) -> Result<(), Error> {
    let op = MemoryOp::Write {
        scope: scope.as_str().to_owned(),
        id: id.to_owned(),
        content: content.to_owned(),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        retention: retention.to_owned(),
    };
    match request(stream, &op)? {
        MemoryResult::Stored => Ok(()),
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        // Every other variant is a protocol violation here. Each is
        // named so a future `MemoryResult` variant breaks compilation
        // instead of being silently accepted.
        other @ (MemoryResult::Item { .. }
        | MemoryResult::Recalled { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Proposed
        | MemoryResult::Kept { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Unasked { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// Recalls one memory item by (`scope`, `id`), as its JSON form.
///
/// Returns `Ok(None)` when no item is stored (or it expired —
///
/// deliberately the same signal).
///
/// # Errors
///
/// Returns [`Error::MemoryDenied`] if the broker holds no grant,
/// [`Error::MemoryFailed`] on a broker-side backend failure,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn recall(stream: &UnixStream, scope: MemoryScope, id: &str) -> Result<Option<String>, Error> {
    let op = MemoryOp::Recall {
        scope: scope.as_str().to_owned(),
        id: id.to_owned(),
    };
    match request(stream, &op)? {
        MemoryResult::Item { item_json } => Ok(Some(item_json)),
        MemoryResult::NotFound => Ok(None),
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        other @ (MemoryResult::Stored
        | MemoryResult::Recalled { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Proposed
        | MemoryResult::Kept { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Unasked { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// Recalls all items carrying `tag` in `scope`, each as JSON, ordered
/// by id. Scoped tag recall is not a bulk export: it cannot cross the
/// scope boundary.
///
/// The broker answers one page per op ; this follows the pages
/// to the end, so the caller gets every item. Each cursor must move
/// forward (ids ascend), so a broker that stalls is a protocol violation,
/// never an endless loop.
///
/// # Errors
///
/// Returns [`Error::MemoryDenied`] if the broker holds no grant,
/// [`Error::MemoryFailed`] on a broker-side backend failure,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn recall_by_tag(
    stream: &UnixStream,
    scope: MemoryScope,
    tag: &str,
) -> Result<Vec<String>, Error> {
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let op = MemoryOp::RecallByTag {
            scope: scope.as_str().to_owned(),
            tag: tag.to_owned(),
            after: after.clone(),
        };
        match request(stream, &op)? {
            MemoryResult::Items { items_json, next } => {
                let advanced = next_cursor(
                    &op,
                    items_json.is_empty(),
                    after.as_deref(),
                    next,
                    |a, b| a < b,
                )?;
                all.extend(items_json);
                let Some(next) = advanced else {
                    return Ok(all);
                };
                after = Some(next);
            }
            MemoryResult::Denied => return Err(denied(&op)),
            MemoryResult::MemoryError => return Err(Error::MemoryFailed),
            other @ (MemoryResult::Stored
            | MemoryResult::Recalled { .. }
            | MemoryResult::Item { .. }
            | MemoryResult::NotFound
            | MemoryResult::Removed { .. }
            | MemoryResult::ContextAppended
            | MemoryResult::ContextEntries { .. }
            | MemoryResult::Proposed
            | MemoryResult::Kept { .. }
            | MemoryResult::Forgotten
            | MemoryResult::ForgottenHere { .. }
            | MemoryResult::Unasked { .. }) => return Err(unexpected_reply(&op, &other)),
        }
    }
}

/// Removes one memory item. Idempotent: removing a missing item
/// succeeds. Returns whether an item was actually removed.
///
/// # Errors
///
/// Returns [`Error::MemoryDenied`] if the broker holds no grant,
/// [`Error::MemoryFailed`] on a broker-side backend failure,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn remove(stream: &UnixStream, scope: MemoryScope, id: &str) -> Result<bool, Error> {
    let op = MemoryOp::Remove {
        scope: scope.as_str().to_owned(),
        id: id.to_owned(),
    };
    match request(stream, &op)? {
        MemoryResult::Removed { removed } => Ok(removed),
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        other @ (MemoryResult::Stored
        | MemoryResult::Recalled { .. }
        | MemoryResult::Item { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Proposed
        | MemoryResult::Kept { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Unasked { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// Appends a note to this session's append-only context log.
///
/// # Errors
///
/// Returns [`Error::MemoryFailed`] on a broker-side backend failure,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn context_append(stream: &UnixStream, text: &str) -> Result<(), Error> {
    let op = MemoryOp::ContextAppend {
        text: text.to_owned(),
    };
    match request(stream, &op)? {
        MemoryResult::ContextAppended => Ok(()),
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        other @ (MemoryResult::Stored
        | MemoryResult::Recalled { .. }
        | MemoryResult::Item { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Proposed
        | MemoryResult::Kept { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Unasked { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// What became of a memory proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proposal {
    /// Put to the owner: kept only if they approve.
    Asked,
    /// Kept at once, as the memory with this id (v40, WO-057).
    Kept(String),
    /// The owner's own sentence was kept, and none of what was proposed (v47):
    /// its id and its words.
    KeptTheirs(String, String),
    /// Not put to them, and why.
    Unasked(String),
}

/// A recall narrowed (v39): ranked by `query`'s words, or one item by `id`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Narrowed<'a> {
    /// The words to rank by.
    pub query: Option<&'a str>,
    /// The item to read.
    pub id: Option<&'a str>,
}

/// What a run is given of the items tagged `tag` (v38): the index within
/// `index_bytes` and the items given whole within `full_bytes`.
///
/// # Errors
///
/// [`Error`] when it's denied, fails, or the broker answers anything else.
pub fn recall_budgeted(
    stream: &UnixStream,
    tag: &str,
    index_bytes: u32,
    full_bytes: u32,
    narrowed: Narrowed<'_>,
) -> Result<hatchling_memory::Recalled, Error> {
    recalled(stream, tag, index_bytes, full_bytes, narrowed).map(|(recalled, _)| recalled)
}

/// What `query` finds of the items tagged `tag`, their index lines within
/// `index_bytes`, and of the owner's earlier messages (WO-081): none of
/// those when they aren't kept.
///
/// # Errors
///
/// [`Error`] when it's denied, fails, or the broker answers anything else.
pub fn search(
    stream: &UnixStream,
    tag: &str,
    index_bytes: u32,
    query: &str,
) -> Result<
    (
        hatchling_memory::Recalled,
        Option<hatchling_core::SaidFound>,
    ),
    Error,
> {
    let narrowed = Narrowed {
        query: Some(query),
        id: None,
    };
    recalled(stream, tag, index_bytes, 0, narrowed)
}

fn recalled(
    stream: &UnixStream,
    tag: &str,
    index_bytes: u32,
    full_bytes: u32,
    narrowed: Narrowed<'_>,
) -> Result<
    (
        hatchling_memory::Recalled,
        Option<hatchling_core::SaidFound>,
    ),
    Error,
> {
    let op = MemoryOp::RecallBudgeted {
        tag: tag.to_owned(),
        index_bytes,
        full_bytes,
        query: narrowed.query.map(str::to_owned),
        id: narrowed.id.map(str::to_owned),
    };
    match request(stream, &op)? {
        MemoryResult::Recalled {
            index_json,
            items_json,
            left_out,
            waiting_json,
            subjects_json,
            said,
            from,
        } => {
            let malformed = |_| Error::MemoryFailed;
            let recalled = hatchling_memory::Recalled {
                index: index_json
                    .iter()
                    .map(|json| serde_json::from_str(json).map_err(malformed))
                    .collect::<Result<_, _>>()?,
                items: items_json
                    .iter()
                    .map(|json| serde_json::from_str(json).map_err(malformed))
                    .collect::<Result<_, _>>()?,
                left_out: usize::try_from(left_out).unwrap_or(usize::MAX),
                waiting: waiting_json
                    .iter()
                    .map(|json| serde_json::from_str(json).map_err(malformed))
                    .collect::<Result<_, _>>()?,
                subjects: subjects_json
                    .iter()
                    .map(|json| serde_json::from_str(json).map_err(malformed))
                    .collect::<Result<_, _>>()?,
                from: from
                    .into_iter()
                    .map(|found| {
                        let id = found.id.parse().map_err(|_| Error::MemoryFailed)?;
                        let chat = found.chat;
                        Ok(hatchling_memory::FoundIn { id, chat })
                    })
                    .collect::<Result<_, Error>>()?,
            };
            Ok((recalled, said))
        }
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        other @ (MemoryResult::Stored
        | MemoryResult::Item { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Proposed
        | MemoryResult::Kept { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Unasked { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// What the agent asks the owner to keep (v35).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proposing<'a> {
    /// The words.
    pub content: &'a str,
    /// `owner`, `guidance`, `work` or `pointer`.
    pub kind: &'a str,
    /// Why, as the owner gave it.
    pub why: Option<&'a str>,
    /// When it applies.
    pub how_to_apply: Option<&'a str>,
    /// What it's about, in one line, for recall (#1107).
    pub description: Option<&'a str>,
    /// The day after which the owner is asked to confirm it, `YYYY-MM-DD`.
    pub check_by: Option<&'a str>,
    /// Whether it records something known not to be so.
    pub absence: bool,
    /// The id of a recalled memory it corrects.
    pub supersedes: Option<&'a str>,
}

/// Asks the owner to keep `content` about them (v18): kept when they
/// approve, in the app, or at once when the broker's rule holds (v40).
///
/// # Errors
///
/// Returns [`Error::MemoryDenied`] without the grant to propose,
/// [`Error::MemoryFailed`] for words the broker won't put to the owner,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn propose(stream: &UnixStream, asked: &Proposing<'_>) -> Result<Proposal, Error> {
    let owned = |text: Option<&str>| text.map(str::to_owned);
    let op = MemoryOp::Propose {
        content: asked.content.to_owned(),
        memory_kind: Some(asked.kind.to_owned()),
        why: owned(asked.why),
        how_to_apply: owned(asked.how_to_apply),
        description: owned(asked.description),
        check_by: owned(asked.check_by),
        absence: asked.absence,
        supersedes: owned(asked.supersedes),
    };
    match request(stream, &op)? {
        MemoryResult::Proposed => Ok(Proposal::Asked),
        MemoryResult::Kept { id, words: None } => Ok(Proposal::Kept(id)),
        MemoryResult::Kept {
            id,
            words: Some(words),
        } => Ok(Proposal::KeptTheirs(id, words)),
        MemoryResult::Unasked { reason } => Ok(Proposal::Unasked(reason)),
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        other @ (MemoryResult::Stored
        | MemoryResult::Item { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Recalled { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// What became of a forget (v42, WO-068).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forgetting {
    /// Forgotten at once, at the owner's word.
    Forgotten,
    /// The same, in this chat alone, which may read others (#1494).
    ForgottenHere {
        /// Those that still have it, or something near it.
        also_in: Vec<String>,
        /// Those that couldn't all be looked through.
        unread: Vec<String>,
    },
    /// Put to the owner: forgotten only if they approve.
    Asked,
    /// Refused, and why.
    Refused(String),
}

/// Asks to forget the owner's memory `id`, one this run was given (v42,
/// WO-068): forgotten at once at the owner's word, or put to them.
///
/// # Errors
///
/// Returns [`Error::MemoryDenied`] without the grant to propose,
/// [`Error::MemoryFailed`] when the broker couldn't do it,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn forget(stream: &UnixStream, id: &str) -> Result<Forgetting, Error> {
    let op = MemoryOp::Forget { id: id.to_owned() };
    match request(stream, &op)? {
        MemoryResult::Forgotten => Ok(Forgetting::Forgotten),
        MemoryResult::ForgottenHere { also_in, unread } => {
            Ok(Forgetting::ForgottenHere { also_in, unread })
        }
        MemoryResult::Proposed => Ok(Forgetting::Asked),
        MemoryResult::Unasked { reason } => Ok(Forgetting::Refused(reason)),
        MemoryResult::Denied => Err(denied(&op)),
        MemoryResult::MemoryError => Err(Error::MemoryFailed),
        other @ (MemoryResult::Stored
        | MemoryResult::Item { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Kept { .. }
        | MemoryResult::Recalled { .. }) => Err(unexpected_reply(&op, &other)),
    }
}

/// Reads this session's context entries, each as JSON, in sequence
/// order.
///
/// Follows the broker's pages to the end of the log ; each
/// cursor must be a sequence number past the last.
///
/// # Errors
///
/// Returns [`Error::MemoryFailed`] on a broker-side backend failure,
/// [`Error::MemoryIo`] on transport failure, or
/// [`Error::MemoryProtocol`] on a malformed broker reply.
pub fn context_read(stream: &UnixStream) -> Result<Vec<String>, Error> {
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let op = MemoryOp::ContextRead {
            after: after.clone(),
        };
        match request(stream, &op)? {
            MemoryResult::ContextEntries { entries_json, next } => {
                let advanced = next_cursor(
                    &op,
                    entries_json.is_empty(),
                    after.as_deref(),
                    next,
                    |a, b| matches!((a.parse::<u64>(), b.parse::<u64>()), (Ok(a), Ok(b)) if a < b),
                )?;
                all.extend(entries_json);
                let Some(next) = advanced else {
                    return Ok(all);
                };
                after = Some(next);
            }
            MemoryResult::Denied => return Err(denied(&op)),
            MemoryResult::MemoryError => return Err(Error::MemoryFailed),
            other @ (MemoryResult::Stored
            | MemoryResult::Recalled { .. }
            | MemoryResult::Item { .. }
            | MemoryResult::Items { .. }
            | MemoryResult::NotFound
            | MemoryResult::Removed { .. }
            | MemoryResult::ContextAppended
            | MemoryResult::Proposed
            | MemoryResult::Kept { .. }
            | MemoryResult::Forgotten
            | MemoryResult::ForgottenHere { .. }
            | MemoryResult::Unasked { .. }) => return Err(unexpected_reply(&op, &other)),
        }
    }
}

/// Checks a page's `next` cursor before following it: a page that
/// continues must have carried something, and its cursor must lie past
/// the one this page resumed from (`before(previous, next)`). Anything
/// else would re-request the same page forever.
fn next_cursor(
    op: &MemoryOp,
    page_empty: bool,
    previous: Option<&str>,
    next: Option<String>,
    before: impl Fn(&str, &str) -> bool,
) -> Result<Option<String>, Error> {
    let Some(next) = next else {
        return Ok(None);
    };
    let advanced = !page_empty && previous.is_none_or(|previous| before(previous, &next));
    if !advanced {
        return Err(Error::MemoryProtocol {
            reason: format!(
                "broker's {} cursor {next:?} does not advance past {previous:?}",
                action_name(op)
            ),
        });
    }
    Ok(Some(next))
}

/// The wire action name of an op, for denial errors.
const fn action_name(op: &MemoryOp) -> &'static str {
    match op {
        MemoryOp::Write { .. } => "write",
        MemoryOp::Recall { .. } => "recall",
        MemoryOp::RecallByTag { .. } => "recall-by-tag",
        MemoryOp::Remove { .. } => "remove",
        MemoryOp::ContextAppend { .. } => "context-append",
        MemoryOp::ContextRead { .. } => "context-read",
        MemoryOp::Propose { .. } => "propose",
        MemoryOp::RecallBudgeted { .. } => "recall-budgeted",
        MemoryOp::Forget { .. } => "forget",
    }
}

/// The scope string of an op, for denial errors.
fn scope_name(op: &MemoryOp) -> &str {
    match op {
        MemoryOp::Write { scope, .. }
        | MemoryOp::Recall { scope, .. }
        | MemoryOp::RecallByTag { scope, .. }
        | MemoryOp::Remove { scope, .. } => scope,
        MemoryOp::ContextAppend { .. } | MemoryOp::ContextRead { .. } => "session",
        MemoryOp::Propose { .. } | MemoryOp::RecallBudgeted { .. } | MemoryOp::Forget { .. } => {
            "user"
        }
    }
}

/// Maps a frame-layer failure onto the memory vocabulary: transport
/// failures are [`MemoryIo`](Error::MemoryIo), everything else is a
/// protocol violation. Used for both directions of a request.
fn frame_error(error: hatchling_core::Error) -> Error {
    if let hatchling_core::Error::FrameIo { source } = error {
        return Error::MemoryIo { source };
    }
    // Refused before sending: a typed per-op error, and the
    // session is untouched.
    if let hatchling_core::Error::FrameTooLarge { len, max } = error {
        return Error::MemoryRequestTooLarge { len, max };
    }
    Error::MemoryProtocol {
        reason: error.to_string(),
    }
}

/// Sends one op and reads the broker's reply.
///
/// The session speaks [`SessionRequest`]/[`SessionResponse`]
/// envelopes. Every op gets exactly one reply. EOF mid-op is a
/// transport failure; a reply that is not a well-formed
/// `SessionResponse` or that carries the wrong kind is a protocol
/// violation. Fail-closed throughout.
fn request(stream: &UnixStream, op: &MemoryOp) -> Result<MemoryResult, Error> {
    let request = SessionRequest::Memory(op.clone());
    let payload = serde_json::to_vec(&request).map_err(|e| Error::MemoryProtocol {
        reason: format!("failed to encode memory op: {e}"),
    })?;
    write_frame(stream, &payload).map_err(frame_error)?;
    let reply = read_frame(stream).map_err(frame_error)?;
    let response: SessionResponse =
        serde_json::from_slice(&reply).map_err(|e| Error::MemoryProtocol {
            reason: format!("broker reply is not a valid session response: {e}"),
        })?;
    match response {
        SessionResponse::Memory(result) => Ok(result),
        SessionResponse::Egress(_) => Err(Error::MemoryProtocol {
            reason: String::from("broker gave an egress reply to a memory op"),
        }),
        SessionResponse::Channel(_) => Err(Error::MemoryProtocol {
            reason: String::from("broker gave a channel reply to a memory op"),
        }),
        SessionResponse::Skill(_) => Err(Error::MemoryProtocol {
            reason: String::from("broker gave a skill reply to a memory op"),
        }),
        SessionResponse::Goals(_)
        | SessionResponse::Query(_)
        | SessionResponse::Schedule(_)
        | SessionResponse::Hook(_)
        | SessionResponse::Artifact(_)
        | SessionResponse::Space(_)
        | SessionResponse::Subagent(_)
        | SessionResponse::Web(_)
        | SessionResponse::Browser(_)
        | SessionResponse::Suggest(_)
        | SessionResponse::Room(_)
        | SessionResponse::Chat(_) => Err(Error::MemoryProtocol {
            reason: String::from("broker gave a goals or query reply to a memory op"),
        }),
    }
}

/// Builds the denial error for an op the broker holds no grant for.
fn denied(op: &MemoryOp) -> Error {
    Error::MemoryDenied {
        action: action_name(op).to_owned(),
        scope: scope_name(op).to_owned(),
    }
}

/// Builds the protocol-violation error for a reply that does not match
/// the op that was sent (e.g. an `Item` answer to a `Write`).
fn unexpected_reply(op: &MemoryOp, result: &MemoryResult) -> Error {
    Error::MemoryProtocol {
        reason: format!(
            "broker gave an unexpected reply to {}: {result:?}",
            action_name(op),
        ),
    }
}

#[cfg(test)]
mod paging_tests {
    use std::time::Duration;

    use super::*;

    /// A fake broker that answers each request with the next scripted
    /// reply, records the requests, and closes when the script ends.
    /// Both ends bounded: a stalled exchange fails instead of hanging.
    fn scripted(
        replies: Vec<MemoryResult>,
    ) -> (UnixStream, std::thread::JoinHandle<Vec<SessionRequest>>) {
        let (agent, broker) = UnixStream::pair().unwrap();
        for end in [&agent, &broker] {
            end.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        }
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let Ok(frame) = read_frame(&broker) else {
                    break;
                };
                if let Ok(request) = serde_json::from_slice::<SessionRequest>(&frame) {
                    seen.push(request);
                }
                let payload = serde_json::to_vec(&SessionResponse::Memory(reply)).unwrap();
                if write_frame(&broker, &payload).is_err() {
                    break;
                }
            }
            seen
        });
        (agent, handle)
    }

    fn afters(seen: &[SessionRequest]) -> Vec<Option<String>> {
        seen.iter()
            .filter_map(|request| match request {
                SessionRequest::Memory(
                    MemoryOp::RecallByTag { after, .. } | MemoryOp::ContextRead { after },
                ) => Some(after.clone()),
                SessionRequest::Memory(_)
                | SessionRequest::Egress(_)
                | SessionRequest::Channel(_)
                | SessionRequest::Skill(_)
                | SessionRequest::Goals(_)
                | SessionRequest::Query(_)
                | SessionRequest::Schedule(_)
                | SessionRequest::Hook(_)
                | SessionRequest::Artifact(_)
                | SessionRequest::Space(_)
                | SessionRequest::Subagent(_)
                | SessionRequest::Web(_)
                | SessionRequest::Browser(_)
                | SessionRequest::Suggest(_)
                | SessionRequest::Room(_)
                | SessionRequest::Chat(_) => None,
            })
            .collect()
    }

    fn items(json: &[&str], next: Option<&str>) -> MemoryResult {
        MemoryResult::Items {
            items_json: json.iter().map(|j| (*j).to_owned()).collect(),
            next: next.map(str::to_owned),
        }
    }

    fn entries(json: &[&str], next: Option<&str>) -> MemoryResult {
        MemoryResult::ContextEntries {
            entries_json: json.iter().map(|j| (*j).to_owned()).collect(),
            next: next.map(str::to_owned),
        }
    }

    #[test]
    fn recall_by_tag_follows_the_cursors_to_the_end() {
        let (agent, broker) = scripted(vec![
            items(&["a", "b"], Some("b")),
            items(&["c"], Some("c")),
            items(&["d"], None),
        ]);
        let all = recall_by_tag(&agent, MemoryScope::User, "t").unwrap();
        assert_eq!(all, vec!["a", "b", "c", "d"]);
        let seen = broker.join().unwrap();
        assert_eq!(
            afters(&seen),
            vec![None, Some(String::from("b")), Some(String::from("c"))]
        );
    }

    #[test]
    fn context_read_follows_the_cursors_to_the_end() {
        let (agent, broker) = scripted(vec![
            entries(&["e0"], Some("0")),
            entries(&["e1", "e2"], None),
        ]);
        assert_eq!(context_read(&agent).unwrap(), vec!["e0", "e1", "e2"]);
        let seen = broker.join().unwrap();
        assert_eq!(afters(&seen), vec![None, Some(String::from("0"))]);
    }

    #[test]
    fn a_stalled_cursor_is_a_protocol_violation_not_a_loop() {
        // The same cursor twice, a cursor that goes backwards, and a
        // "more to come" page that carried nothing: each would loop.
        for script in [
            vec![items(&["a"], Some("a")), items(&["b"], Some("a"))],
            vec![items(&["b"], Some("b")), items(&["a"], Some("a"))],
            vec![items(&[], Some("a"))],
        ] {
            let (agent, broker) = scripted(script);
            let result = recall_by_tag(&agent, MemoryScope::User, "t");
            assert!(
                matches!(&result, Err(Error::MemoryProtocol { reason }) if reason.contains("does not advance")),
                "{result:?}"
            );
            drop(agent);
            let _ = broker.join();
        }
        for script in [
            vec![entries(&["x"], Some("5")), entries(&["y"], Some("5"))],
            vec![entries(&["x"], Some("5")), entries(&["y"], Some("4"))],
            vec![entries(&["x"], Some("5")), entries(&["y"], Some("six"))],
            vec![entries(&[], Some("0"))],
        ] {
            let (agent, broker) = scripted(script);
            let result = context_read(&agent);
            assert!(
                matches!(&result, Err(Error::MemoryProtocol { reason }) if reason.contains("does not advance")),
                "{result:?}"
            );
            drop(agent);
            let _ = broker.join();
        }
    }

    #[test]
    fn a_numeric_cursor_compares_as_a_number() {
        // "10" sorts before "9" as a string; as a sequence it comes after.
        let (agent, broker) = scripted(vec![
            entries(&["x"], Some("9")),
            entries(&["y"], Some("10")),
            entries(&["z"], None),
        ]);
        assert_eq!(context_read(&agent).unwrap(), vec!["x", "y", "z"]);
        let _ = broker.join();
    }

    #[test]
    fn denial_and_backend_failure_mid_walk_surface() {
        let (agent, broker) = scripted(vec![items(&["a"], Some("a")), MemoryResult::MemoryError]);
        assert!(matches!(
            recall_by_tag(&agent, MemoryScope::User, "t"),
            Err(Error::MemoryFailed)
        ));
        let _ = broker.join();
        let (agent, broker) = scripted(vec![MemoryResult::Denied]);
        assert!(matches!(
            context_read(&agent),
            Err(Error::MemoryDenied { .. })
        ));
        let _ = broker.join();
    }
}
