//! The owner's Review page (WO-054): what a background loop may not apply
//! itself, kept for the owner to approve or reject when they want.
//!
//! What lands here:
//! - replacing or removing one of the owner's preferences, boundaries or
//!   commitments;
//! - a fact about who the owner is;
//! - anything a loop's checks couldn't resolve;
//! - installing new guidance;
//! - a memory asked for in a conversation that read from outside, or by a
//!   background run (WO-057). Its whole proposal is sealed beside it
//!   ([`propose_with`]), and approving it keeps it at once
//!   ([`crate::memory_keep::reviewed`]).
//!
//! The queue never blocks a loop: [`propose`] queues and returns.
//!
//! **Append-only.** A waiting item is never removed, and a decided one is
//! kept as it was decided. Only when the queue is full does the oldest
//! decided item give way. A queue of waiting items alone refuses a new one,
//! and the loop goes on without it. Two exceptions:
//! - What a chat asked to be remembered or forgotten, and still waits, goes
//!   when the owner deletes that chat ([`let_go_of_chat`]). They agreed to none
//!   of it. What another chat or run asked too ([`also_asked`]) waits on, and
//!   goes with the last of them.
//! - What says a memory the owner asks to forget goes with it, waiting or
//!   decided ([`let_go_of_what_says`]): the page would show them its words
//!   again, or offer to keep them. So does a forget that waits, of a memory
//!   that's gone. A tidy that shows its words stays, without them.
//!   Choosing one in a tidy isn't asking that: its words may stay.
//!
//! **A decision is recorded, not applied here.** An approved item is
//! applied by its loop's own apply step, which rechecks its target's
//! fingerprint and marks it stale when the target changed. A rejected one
//! changes nothing.
//!
//! The items are sealed in the schedule store, under its key, one entry
//! each and an index, apart from every schedule's: a schedule op can't
//! name one.

use std::sync::{Mutex, PoisonError};

use hatchling_core::ui::{
    ReviewItem, ReviewKind, ReviewOp, ReviewResult, ReviewState, TidyCandidate, TidyChoice,
};
use hatchling_scheduler::Timestamp;
use hatchling_vault::{OpensStores, SealedVault};

use crate::memory_keep::ProposedIn;
use crate::schedule_ops::{read_json, write_json};
use crate::{Config, Error, SchedulerConfig};

/// The index of the items, oldest first.
const INDEX: &str = "review-index";

/// The memories the owner kept from a tidy, by listed id (WO-062): never
/// proposed again.
const TIDY_KEPT: &str = "review-tidy-kept";

/// The most memories [`TIDY_KEPT`] holds, the latest kept last: their ids
/// fit one sealed entry. Past it, the earliest kept may be proposed again.
pub const MAX_TIDY_KEPT: usize = 256;

/// The forgets the owner rejected (#1144), each kept as a digest of the
/// memory's id and its words ([`rejected_as`]): never asked again while
/// its words are those.
const FORGETS_REJECTED: &str = "review-forgets-rejected";

/// Why a forget isn't queued: the owner rejected it (#1144).
pub const FORGET_REJECTED: &str = "the owner rejected forgetting it";

/// The most rejected forgets [`FORGETS_REJECTED`] holds, the latest last.
/// Past it, the earliest may be asked again.
pub const MAX_FORGETS_REJECTED: usize = 256;

// Their digests, 64 hex digits each, quoted, fit one sealed entry.
const _: () = assert!(MAX_FORGETS_REJECTED * 67 + 2 <= hatchling_core::MAX_SECRET_BYTES);

/// The most items kept: their index, one id each, fits one sealed entry.
pub const MAX_ITEMS: usize = 256;

/// The longest a change is said.
pub const MAX_CHANGE_BYTES: usize = 2048;

/// The longest its reason is.
pub const MAX_WHY_BYTES: usize = 1024;

/// The most handles an item cites.
pub const MAX_EVIDENCE: usize = 8;

/// The longest a handle or a loop's name is.
const MAX_NAME_BYTES: usize = 512;

/// One change to the items at a time, within this broker.
static STORE: Mutex<()> = Mutex::new(());

/// What a loop proposes.
#[derive(Debug, Clone, Copy)]
pub struct Proposal<'a> {
    /// The loop, such as `memory`.
    pub proposed_by: &'a str,
    /// What kind of change.
    pub kind: ReviewKind,
    /// The record it would change, by its handle.
    pub target: Option<&'a str>,
    /// What would change.
    pub change: &'a str,
    /// Why.
    pub why: &'a str,
    /// The handles it cites.
    pub evidence: &'a [String],
}

/// What came of a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proposed {
    /// It waits for the owner, under this id.
    Queued(String),
    /// The queue holds waiting items alone, as many as it keeps.
    Full,
    /// It breaks a bound.
    Refused(&'static str),
}

/// The entry an item is kept in.
fn entry(id: &str) -> String {
    format!("review-{id}")
}

/// The entry what applying an item needs is kept in, when it needs more
/// than the item says.
fn detail_entry(id: &str) -> String {
    format!("review-detail-{id}")
}

/// Whether an item written out as `bytes` fits one sealed entry.
const fn fits(bytes: usize) -> bool {
    bytes <= hatchling_core::MAX_SECRET_BYTES
}

/// Why `proposal` can't be kept, if it can't.
fn refusal(proposal: &Proposal<'_>) -> Option<&'static str> {
    let name = |text: &str| !text.is_empty() && text.len() <= MAX_NAME_BYTES;
    if !name(proposal.proposed_by) {
        return Some("the loop's name is empty or too long");
    }
    if proposal.change.trim().is_empty() || proposal.change.len() > MAX_CHANGE_BYTES {
        return Some("the change is empty or too long");
    }
    if proposal.why.len() > MAX_WHY_BYTES {
        return Some("the reason is too long");
    }
    if proposal.evidence.is_empty() || proposal.evidence.len() > MAX_EVIDENCE {
        return Some("it cites no handle, or too many");
    }
    if !proposal.evidence.iter().all(|handle| name(handle)) || !proposal.target.is_none_or(name) {
        return Some("a handle is empty or too long");
    }
    None
}

/// The schedule store's vault, where the items are kept.
fn vault<'k>(
    scheduler: &'k SchedulerConfig,
    key: &'k dyn OpensStores,
) -> Result<SealedVault<'k>, Error> {
    SealedVault::open_in(&scheduler.root, key, hatchling_vault::Store::SCHEDULES)
        .map_err(|source| Error::Vault { source })
}

/// Queues `proposal` for the owner at `now`.
///
/// # Errors
///
/// [`Error`] on a backend failure: then nothing is queued.
pub fn propose(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    proposal: &Proposal<'_>,
    now: Timestamp,
) -> Result<Proposed, Error> {
    propose_with(scheduler, key, proposal, None, now)
}

/// [`propose`], with `detail`, what applying it needs, sealed beside it:
/// read back by [`detail`].
///
/// # Errors
///
/// [`Error`] on a backend failure, or a detail past what one sealed entry
/// holds: then nothing is queued.
pub fn propose_with(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    proposal: &Proposal<'_>,
    detail: Option<&serde_json::Value>,
    now: Timestamp,
) -> Result<Proposed, Error> {
    propose_item(scheduler, key, proposal, Vec::new(), detail, now)
}

/// A tidy (WO-062): `proposal` of kind [`ReviewKind::Tidy`], its
/// `candidates` for the owner to keep or forget each, and `detail`, what
/// applying it needs.
///
/// # Errors
///
/// As [`propose_with`].
pub fn propose_tidy(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    proposal: &Proposal<'_>,
    candidates: Vec<TidyCandidate>,
    detail: &serde_json::Value,
    now: Timestamp,
) -> Result<Proposed, Error> {
    if proposal.kind != ReviewKind::Tidy || candidates.is_empty() {
        return Ok(Proposed::Refused("a tidy proposes memories, as a tidy"));
    }
    propose_item(scheduler, key, proposal, candidates, Some(detail), now)
}

/// The place in `index` of the item that gives way to a new one: the oldest
/// decided one. A waiting one never does.
fn gives_way(vault: &SealedVault<'_>, index: &[String]) -> Result<Option<usize>, Error> {
    for (at, id) in index.iter().enumerate() {
        let kept: Option<ReviewItem> = read_json(vault, &entry(id))?;
        if kept.is_none_or(|item| item.state != ReviewState::Waiting) {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

/// Why `proposal`, no forget, wouldn't wait, before it's proposed: it breaks a
/// bound, or nothing more can wait. None when it would.
///
/// # Errors
///
/// [`Error`] when the store can't be opened or read.
pub fn turned_down(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    proposal: &Proposal<'_>,
) -> Result<Option<Proposed>, Error> {
    if let Some(why) = refusal(proposal) {
        return Ok(Some(Proposed::Refused(why)));
    }
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
    let full = index.len() >= MAX_ITEMS && gives_way(&vault, &index)?.is_none();
    Ok(full.then_some(Proposed::Full))
}

fn propose_item(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    proposal: &Proposal<'_>,
    candidates: Vec<TidyCandidate>,
    detail: Option<&serde_json::Value>,
    now: Timestamp,
) -> Result<Proposed, Error> {
    if let Some(why) = refusal(proposal) {
        return Ok(Proposed::Refused(why));
    }
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    // A forget the owner rejected isn't queued again (#1144): checked here
    // too, under the lock a rejection is recorded under, so one rejected
    // while it was being asked isn't.
    if proposal.kind == ReviewKind::Forget {
        let asked = detail.and_then(|detail| {
            serde_json::from_value::<crate::memory_forget::Asked>(detail.clone()).ok()
        });
        if let Some(asked) = asked {
            let all: Vec<String> = read_json(&vault, FORGETS_REJECTED)?.unwrap_or_default();
            if all.contains(&rejected_as(&asked.id, &asked.content)) {
                return Ok(Proposed::Refused(FORGET_REJECTED));
            }
        }
    }
    let mut index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
    if index.len() >= MAX_ITEMS {
        let Some(at) = gives_way(&vault, &index)? else {
            return Ok(Proposed::Full);
        };
        let id = index.remove(at);
        for gone in [entry(&id), detail_entry(&id)] {
            if let Ok(name) = gone.parse() {
                let _ = vault.remove(&name);
            }
        }
    }
    let id = crate::approval::random_hex("").map_err(|error| Error::ScheduleStore {
        reason: format!("no id for a review item: {error}"),
    })?;
    let item = ReviewItem {
        item_id: id.clone(),
        proposed_by: proposal.proposed_by.to_owned(),
        kind: proposal.kind,
        target: proposal.target.map(str::to_owned),
        change: proposal.change.to_owned(),
        why: proposal.why.to_owned(),
        evidence: proposal.evidence.to_vec(),
        proposed_at: now.to_string(),
        state: ReviewState::Waiting,
        decided_at: None,
        candidates,
        fields: Vec::new(),
    };
    // Within its bounds, its text may still be escaped past what one
    // sealed entry holds: refused, never failed on.
    if !serde_json::to_vec(&item).is_ok_and(|bytes| fits(bytes.len())) {
        return Ok(Proposed::Refused("too long to keep, written out"));
    }
    // The detail first: an item is never listed without it.
    if let Some(detail) = detail {
        write_json(&vault, &detail_entry(&id), detail)?;
    }
    write_json(&vault, &entry(&id), &item)?;
    index.push(id.clone());
    write_json(&vault, INDEX, &index)?;
    Ok(Proposed::Queued(id))
}

/// What applying item `id` needs, as [`propose_with`] sealed it: none for
/// an item queued without.
///
/// # Errors
///
/// [`Error`] on a backend failure, or a detail that doesn't read.
pub fn detail(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    id: &str,
) -> Result<Option<serde_json::Value>, Error> {
    read_json(&vault(scheduler, key)?, &detail_entry(id))
}

/// The items, the newest first.
///
/// # Errors
///
/// [`Error`] on a backend failure.
pub fn list(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Result<Vec<ReviewItem>, Error> {
    let vault = vault(scheduler, key)?;
    let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
    let mut items = Vec::with_capacity(index.len());
    for id in index.iter().rev() {
        if let Some(item) = read_json::<ReviewItem>(&vault, &entry(id))? {
            items.push(item);
        }
    }
    Ok(items)
}

/// Approves the waiting item `id`, or rejects it, at `now`.
///
/// # Errors
///
/// [`Error`] on a backend failure: then nothing is decided.
pub fn decide(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    id: &str,
    approve: bool,
    now: Timestamp,
) -> Result<ReviewResult, Error> {
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
    if !index.iter().any(|kept| kept == id) {
        return Ok(ReviewResult::NotFound);
    }
    let Some(mut item) = read_json::<ReviewItem>(&vault, &entry(id))? else {
        return Ok(ReviewResult::NotFound);
    };
    if item.state != ReviewState::Waiting {
        return Ok(ReviewResult::NotWaiting { state: item.state });
    }
    // A tidy is decided memory by memory ([`record_tidy`]), never at once.
    if item.kind == ReviewKind::Tidy {
        return Ok(ReviewResult::BadChoice);
    }
    item.state = if approve {
        ReviewState::Approved
    } else {
        ReviewState::Rejected
    };
    item.decided_at = Some(now.to_string());
    // A forget the owner rejects isn't asked again (#1144): recorded
    // before the item, so a decided rejection is always recorded.
    if item.kind == ReviewKind::Forget && !approve {
        let asked: Option<crate::memory_forget::Asked> = read_json(&vault, &detail_entry(id))?;
        if let Some(asked) = asked {
            record_rejected(&vault, &asked.id, &asked.content)?;
        } else {
            tracing::error!(
                item = id,
                "a forget the owner rejected has no memory to record: it may be asked again"
            );
        }
    }
    write_json(&vault, &entry(id), &item)?;
    Ok(ReviewResult::Decided {
        item: Box::new(item),
    })
}

/// Records the owner's `choices` on the waiting tidy `id`, one for each of
/// its memories, in order, at `now` (WO-062).
///
/// What they kept joins the
/// memories never proposed again, which keeps only those that still
/// `exist`, and at most [`MAX_TIDY_KEPT`]; it's written before the item,
/// so a decided card's keeps are always recorded.
///
/// # Errors
///
/// [`Error`] on a backend failure: then the card isn't decided.
pub fn record_tidy(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    id: &str,
    choices: &[TidyChoice],
    exist: &std::collections::BTreeSet<String>,
    now: Timestamp,
) -> Result<ReviewResult, Error> {
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let index: Vec<String> = read_json(&vault, INDEX)?.unwrap_or_default();
    if !index.iter().any(|kept| kept == id) {
        return Ok(ReviewResult::NotFound);
    }
    let Some(mut item) = read_json::<ReviewItem>(&vault, &entry(id))? else {
        return Ok(ReviewResult::NotFound);
    };
    if item.state != ReviewState::Waiting {
        return Ok(ReviewResult::NotWaiting { state: item.state });
    }
    if item.kind != ReviewKind::Tidy || item.candidates.len() != choices.len() {
        return Ok(ReviewResult::BadChoice);
    }
    for (candidate, choice) in item.candidates.iter_mut().zip(choices) {
        candidate.choice = Some(*choice);
    }
    item.state = ReviewState::Approved;
    item.decided_at = Some(now.to_string());
    let mut all: Vec<String> = read_json(&vault, TIDY_KEPT)?.unwrap_or_default();
    all.retain(|memory| exist.contains(memory));
    for candidate in &item.candidates {
        if candidate.choice == Some(TidyChoice::Kept) && !all.contains(&candidate.memory) {
            all.push(candidate.memory.clone());
        }
    }
    let over = all.len().saturating_sub(MAX_TIDY_KEPT);
    all.drain(..over);
    write_json(&vault, TIDY_KEPT, &all)?;
    write_json(&vault, &entry(id), &item)?;
    Ok(ReviewResult::Decided {
        item: Box::new(item),
    })
}

/// What a rejected forget of the memory `id`, whose words are `content`,
/// is kept as (#1144): a digest of the id and of the words, spacing and
/// case aside, as hex.
fn rejected_as(id: &str, content: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let mut hash = Sha256::new();
    hash.update(u64::try_from(id.len()).unwrap_or(u64::MAX).to_be_bytes());
    hash.update(id.as_bytes());
    hash.update(crate::memory_refused::digest(content).as_bytes());
    crate::approval::hex_token("", &hash.finalize())
}

/// Records that the owner rejected forgetting the memory `id`, whose words
/// are `content`, in `vault` (#1144): once, the latest last, at most
/// [`MAX_FORGETS_REJECTED`].
fn record_rejected(vault: &SealedVault<'_>, id: &str, content: &str) -> Result<(), Error> {
    let rejected = rejected_as(id, content);
    let mut all: Vec<String> = read_json(vault, FORGETS_REJECTED)?.unwrap_or_default();
    all.retain(|kept| *kept != rejected);
    all.push(rejected);
    let over = all.len().saturating_sub(MAX_FORGETS_REJECTED);
    all.drain(..over);
    write_json(vault, FORGETS_REJECTED, &all)
}

/// Marks the item `id` stale when it waits (#1147): what it would change
/// changed since it was proposed, so approving it does nothing. One
/// decided already, or gone, is left as it is.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn mark_stale(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    id: &str,
) -> Result<(), Error> {
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let Some(mut item) = read_json::<ReviewItem>(&vault, &entry(id))? else {
        return Ok(());
    };
    if item.state != ReviewState::Waiting {
        return Ok(());
    }
    item.state = ReviewState::Stale;
    write_json(&vault, &entry(id), &item)
}

/// What an item's evidence says when it was asked in the chat `chat`, by the
/// broker's id for it.
#[must_use]
pub fn asked_in(chat: &str) -> String {
    format!("chat:{chat}")
}

/// Who asked for an item to be remembered or forgotten, as its `evidence`
/// says, the first who asked first.
///
/// A chat's run is the handle right before its chat's. A run with no chat's
/// after it is a background run's own.
#[must_use]
pub fn askers(evidence: &[String]) -> Vec<ProposedIn> {
    let mut all: Vec<ProposedIn> = Vec::new();
    for handle in evidence {
        if let Some(run) = handle.strip_prefix("run:") {
            all.push(ProposedIn {
                run: Some(run.to_owned()),
                chat: None,
            });
        } else if let Some(chat) = handle.strip_prefix("chat:") {
            let chat = Some(chat.to_owned());
            match all.last_mut().filter(|last| last.chat.is_none()) {
                Some(last) => last.chat = chat,
                None => all.push(ProposedIn { run: None, chat }),
            }
        }
    }
    all
}

/// The handles that say who asked: [`askers`] reads them back.
#[must_use]
pub fn asked_by(askers: &[ProposedIn]) -> Vec<String> {
    askers
        .iter()
        .flat_map(|from| {
            [
                from.run.as_ref().map(|run| format!("run:{run}")),
                from.chat.as_deref().map(asked_in),
            ]
        })
        .flatten()
        .collect()
}

/// Notes that `from` asked, too, for what the item `id` waits to do (WO-078).
/// Whether it still waits.
///
/// The item goes only once the chats of all who asked are deleted. Each chat
/// is noted once, and one background run stands for all of them: no chat takes
/// what it asked along.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn also_asked(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    id: &str,
    from: &ProposedIn,
) -> Result<bool, Error> {
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let Some(mut item) = read_json::<ReviewItem>(&vault, &entry(id))? else {
        return Ok(false);
    };
    if item.state != ReviewState::Waiting {
        return Ok(false);
    }
    if askers(&item.evidence)
        .iter()
        .any(|asked| asked.chat == from.chat)
    {
        return Ok(true);
    }
    item.evidence.extend(asked_by(std::slice::from_ref(from)));
    write_json(&vault, &entry(id), &item)?;
    Ok(true)
}

/// Removes what the chat `chat`, which is being deleted, asked to remember or
/// forget and still waits for the owner (WO-078).
///
/// Nothing was agreed to, and where it was asked is gone. What they decided
/// stays, as it does of every chat. So does what another chat or a background
/// run asked too: only this chat's asking goes from it.
///
/// Each item goes before what it needs to be applied, and its place in the
/// index last: what a stop in between leaves is removed the next time. One
/// that can't be read is logged and stays, and holds up nothing else: whose it
/// was isn't known, and the next try would read no more of it. Nor would it of
/// an index that's damaged: that's logged too, and nothing is changed.
///
/// # Errors
///
/// When the store can't be opened, read or written.
pub fn let_go_of_chat(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    chat: &str,
) -> Result<(), Error> {
    if !scheduler.enabled() {
        return Ok(());
    }
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let asked_here = asked_in(chat);
    let_go(&vault, |id, mut item| {
        let asked = item.state == ReviewState::Waiting
            && matches!(item.kind, ReviewKind::Remember | ReviewKind::Forget)
            && item.evidence.contains(&asked_here);
        let mut others = askers(&item.evidence);
        others.retain(|from| from.chat.as_deref() != Some(chat));
        let goes = asked && others.is_empty();
        if asked && !goes {
            // What else it cites stays, as the messages that asked do.
            let is_asker = |cites: &str| cites.starts_with("run:") || cites.starts_with("chat:");
            item.evidence.retain(|cites| !is_asker(cites));
            item.evidence.splice(..0, asked_by(&others));
            write_json(&vault, &entry(id), &item)?;
        }
        Ok(goes)
    })
    .map(|_| ())
}

/// What went of the owner's Memory page with a memory they forgot.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LetGo {
    /// How many of them waited for the owner.
    pub waited: u32,
    /// Whether one couldn't be read, so one that says it may still be there.
    pub unread: bool,
    /// Whether what's kept of the cards they decided couldn't be changed
    /// ([`crate::decisions::forget_memory`]), so one may still say it.
    pub cards: bool,
}

/// Removes what `says` a memory the owner forgets, and the forgets that wait
/// of one that `is_gone`, given its id.
///
/// Of the first, each that asks to remember it goes, waiting or decided, and
/// each forget of it they decided. The second go whatever they say.
///
/// Waiting, one press would have it kept again, and either way the page would
/// go on showing its words. A forget that waits of a memory that's still kept
/// stays: they're still to say whether that goes.
///
/// A tidy proposes several memories, so it stays, waiting or decided: in it,
/// [`crate::decisions::FORGOTTEN_SINCE`] stands for the words of each that
/// `shows` one of those forgotten and that `is_gone` itself. One that's still
/// kept is shown, whatever it says: a press there would forget it.
///
/// # Errors
///
/// When the store can't be opened, read or written: some may have gone.
pub fn let_go_of_what_says(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    says: &dyn Fn(&str) -> bool,
    shows: &dyn Fn(&str) -> bool,
    is_gone: &dyn Fn(&str) -> bool,
) -> Result<LetGo, Error> {
    if !scheduler.enabled() {
        return Ok(LetGo::default());
    }
    let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let vault = vault(scheduler, key)?;
    let mut waited = 0_u32;
    let unread = let_go(&vault, |id, mut item| {
        let waits = item.state == ReviewState::Waiting;
        let mut blanks = false;
        for candidate in &mut item.candidates {
            let its = candidate.memory.strip_prefix("user/");
            if shows(&candidate.words) && its.is_some_and(is_gone) {
                candidate.words = String::from(crate::decisions::FORGOTTEN_SINCE);
                blanks = true;
            }
        }
        if blanks {
            write_json(&vault, &entry(id), &item)?;
            return Ok(false);
        }
        let forgets = matches!(item.kind, ReviewKind::Forget);
        if forgets && waits {
            let target = item.target.as_deref();
            let id = target.and_then(|target| target.strip_prefix("memory:"));
            return Ok(id.is_some_and(is_gone));
        }
        let of_it = forgets || matches!(item.kind, ReviewKind::Remember);
        let goes = of_it && says(&item.change);
        if goes && waits {
            waited = waited.saturating_add(1);
        }
        Ok(goes)
    })?;
    Ok(LetGo {
        waited,
        unread,
        cards: false,
    })
}

/// Removes each item `goes` says does, given its id, and those that are in the
/// index alone: whether some couldn't be read, so they stay.
///
/// Each item goes before what it needs to be applied, and its place in the
/// index last: what a stop in between leaves is removed the next time.
fn let_go(
    vault: &SealedVault<'_>,
    mut goes: impl FnMut(&str, ReviewItem) -> Result<bool, Error>,
) -> Result<bool, Error> {
    let index: Vec<String> = match read_json(vault, INDEX) {
        Err(error) if crate::schedule_ops::damaged(&error) => {
            tracing::error!(
                "the list of what waits on the Memory page is damaged: what was to go from it may still be there"
            );
            return Ok(true);
        }
        index => index?.unwrap_or_default(),
    };
    let mut unread = false;
    let mut stay = Vec::with_capacity(index.len());
    for id in &index {
        let read = match read_json::<ReviewItem>(vault, &entry(id)) {
            // Not why: that may have its words.
            Err(error) if crate::schedule_ops::damaged(&error) => {
                tracing::error!(item = %id, "an item on the Memory page can't be read, so it stays there");
                unread = true;
                stay.push(id.as_str());
                continue;
            }
            read => read?,
        };
        let gone = match read {
            Some(item) => goes(id, item)?,
            None => true,
        };
        if gone {
            for part in [entry(id), detail_entry(id)] {
                remove(vault, &part)?;
            }
        } else {
            stay.push(id.as_str());
        }
    }
    if stay.len() < index.len() {
        write_json(vault, INDEX, &stay)?;
    }
    Ok(unread)
}

/// Removes the entry `name`: one already gone is fine.
fn remove(vault: &SealedVault<'_>, name: &str) -> Result<(), Error> {
    let name = name.parse().map_err(|error| Error::ScheduleStore {
        reason: format!("no name for a review item: {error}"),
    })?;
    match vault.remove(&name) {
        Ok(()) | Err(hatchling_vault::Error::NotFound { .. }) => Ok(()),
        Err(source) => Err(Error::Vault { source }),
    }
}

/// Whether the owner rejected forgetting the memory `id` while its words
/// were `content` (#1144).
///
/// # Errors
///
/// [`Error`] on a backend failure.
pub fn forget_rejected(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    id: &str,
    content: &str,
) -> Result<bool, Error> {
    let all: Vec<String> =
        read_json(&vault(scheduler, key)?, FORGETS_REJECTED)?.unwrap_or_default();
    Ok(all.contains(&rejected_as(id, content)))
}

/// The memories the owner kept from a tidy, by listed id: never proposed
/// again (WO-062).
///
/// # Errors
///
/// [`Error`] on a backend failure.
pub fn tidy_kept(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
) -> Result<std::collections::BTreeSet<String>, Error> {
    let kept: Vec<String> = read_json(&vault(scheduler, key)?, TIDY_KEPT)?.unwrap_or_default();
    Ok(kept.into_iter().collect())
}

/// `item` as the owner is shown it: a memory that waits, with all that
/// approving it would keep or retire.
fn shown(scheduler: &SchedulerConfig, key: &dyn OpensStores, mut item: ReviewItem) -> ReviewItem {
    if item.kind == ReviewKind::Remember && item.state == ReviewState::Waiting {
        item.fields = crate::memory_keep::waiting_fields(scheduler, key, &item);
    }
    item
}

/// Those of `items`, the newest first, one answer holds (#863): the
/// waiting ones first, the longest waiting before the rest, then the
/// newest decided. What's left out is listed once there's room.
fn page(items: Vec<ReviewItem>) -> Vec<ReviewItem> {
    let waits = |item: &ReviewItem| item.state == ReviewState::Waiting;
    let mut left = crate::memory_keep::PAGE_BYTES;
    let mut fits: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    let waiting = items
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, item)| waits(item));
    let decided = items.iter().enumerate().filter(|(_, item)| !waits(item));
    for (at, item) in waiting.chain(decided) {
        let Some(rest) = left.checked_sub(crate::memory_keep::sent_bytes(item)) else {
            break;
        };
        left = rest;
        fits.insert(at);
    }
    items
        .into_iter()
        .enumerate()
        .filter(|(at, _)| fits.contains(at))
        .map(|(_, item)| item)
        .collect()
}

/// Answers the owner's `op` on their Review page.
#[must_use]
pub fn handle(config: &Config, key: &dyn OpensStores, op: &ReviewOp) -> ReviewResult {
    if !config.scheduler.enabled() {
        return ReviewResult::Off;
    }
    let done = match op {
        ReviewOp::List => list(&config.scheduler, key).map(|items| ReviewResult::Listed {
            items: page(
                crate::memory_forget::with_messages(config, key, items)
                    .into_iter()
                    .map(|item| shown(&config.scheduler, key, item))
                    .collect(),
            ),
        }),
        // A memory that can't be checked isn't approved yet: it waits.
        ReviewOp::Decide { item_id, approve }
            if *approve && crate::memory_keep::yes_must_wait(config, key, item_id) =>
        {
            return ReviewResult::Failed;
        }
        ReviewOp::Decide { item_id, approve } => {
            decide(&config.scheduler, key, item_id, *approve, Timestamp::now()).inspect(|decided| {
                // A memory is applied as it's decided: kept, or its words
                // refused from then on (WO-057).
                if let ReviewResult::Decided { item } = decided {
                    if item.kind == ReviewKind::Remember {
                        crate::memory_keep::reviewed(config, key, item);
                    }
                    // A forget, too, as it's approved (WO-068).
                    if item.kind == ReviewKind::Forget {
                        crate::memory_forget::reviewed(config, key, item);
                    }
                }
            })
        }
        // A tidy forgets only what the owner chose, each as the Memory
        // page's Forget does (WO-062).
        ReviewOp::Tidy { item_id, forget } => Ok(crate::memory_tidy::decide(
            config,
            key,
            item_id,
            forget,
            Timestamp::now(),
        )),
    };
    done.unwrap_or_else(|error| {
        tracing::warn!(%error, "the Review page couldn't be read or changed");
        ReviewResult::Failed
    })
}

#[cfg(test)]
#[path = "review_queue_tests.rs"]
mod tests;
