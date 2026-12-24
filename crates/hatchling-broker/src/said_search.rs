//! What a memory search finds of the owner's earlier messages (WO-081).
//!
//! It comes with what `memory_search` finds among what's kept, only when the
//! agent searches, never at a run's start. The broker decides who's given
//! any, what and how much; the agent's cell only asks.
//!
//! - **Only a run answering the owner in their chat** ([`Asks::own`]), that
//!   the chat registered. A schedule's, a hook's, a subagent's and the
//!   memory loop's are told they weren't searched.
//! - **Not what the run has already,** and not what went to another model
//!   server, unless this run's is on this computer or the owner allowed it
//!   ([`Reader::may_read`]). The run is told how many there are like that,
//!   whatever it asked: a count by its words would say what's in them.
//! - **None that holds a secret saved since:** it's deleted instead.
//! - **At most [`MOST_HITS`] and [`MOST_A_SEARCH`]** a search, and
//!   [`crate::said::MOST_A_RUN`] a run.
//! - **A marked one is held as a paste given now is** ([`crate::said::hold`]),
//!   by its mark. The owner's own words mark nothing.
//! - **Read with the store locked, ranked after:** the chat doesn't wait on
//!   a search.
//!
//! **No word of a message or of a search is in a log line here.**

use hatchling_core::{
    MAX_FRAME_BYTES, MemoryOp, MemoryResult, SaidFound, SaidHit, SaidState, SessionResponse,
};
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;

use crate::Config;
use crate::background_reads::Reader;
use crate::conversation_store::said::{Message, Said};
use crate::said_rank::{self, BEST, FOLLOWED, Hit};

/// The most messages a search gives.
pub const MOST_HITS: usize = 8;
const _: () = assert!(MOST_HITS == BEST + FOLLOWED);

/// The most bytes of them a search gives.
pub const MOST_A_SEARCH: usize = 3072;

/// The most bytes of one message a search gives.
pub const MOST_OF_ONE: usize = 400;

/// What a hit's id starts with, before its message's number.
pub const ID: &str = "said/";

/// Who searches.
#[derive(Debug, Clone, Copy)]
pub struct Asks<'a> {
    /// The run's cell.
    pub cell: &'a str,
    /// Whether it's a run of the chat's own, answering the owner.
    pub own: bool,
}

/// The number in `id`, one of a hit.
#[must_use]
pub fn number(id: &str) -> Option<u64> {
    id.strip_prefix(ID)?.parse().ok()
}

/// `recalled`, what `op` recalled for the run `asks`, with what it finds of
/// the owner's earlier messages when it's a search.
#[must_use]
pub fn with_said(
    config: &Config,
    keys: &dyn OpensStores,
    asks: Asks<'_>,
    op: &MemoryOp,
    mut recalled: MemoryResult,
) -> MemoryResult {
    let MemoryOp::RecallBudgeted {
        query: Some(query),
        id: None,
        ..
    } = op
    else {
        return recalled;
    };
    if let MemoryResult::Recalled { said, .. } = &mut recalled {
        *said = search(config, keys, asks, query, Timestamp::now());
    }
    in_a_frame(recalled)
}

/// `recalled`, fit for one frame: the memories given whole make room, the
/// last first. The agent asks for none with a search; a cell can.
fn in_a_frame(mut recalled: MemoryResult) -> MemoryResult {
    loop {
        let reply = SessionResponse::Memory(recalled.clone());
        let fits = serde_json::to_vec(&reply).is_ok_and(|frame| frame.len() <= MAX_FRAME_BYTES);
        let MemoryResult::Recalled { items_json, .. } = &mut recalled else {
            return recalled;
        };
        if fits || items_json.pop().is_none() {
            return recalled;
        }
    }
}

/// What `query` finds of the owner's earlier messages for the run `asks`:
/// none when they aren't kept.
#[must_use]
pub fn search(
    config: &Config,
    keys: &dyn OpensStores,
    asks: Asks<'_>,
    query: &str,
    now: Timestamp,
) -> Option<SaidFound> {
    let store = Said::of(config, keys)?;
    if !crate::said::keeps(&config.scheduler.owners()) {
        return None;
    }
    let only = |state| {
        Some(SaidFound {
            state,
            ..SaidFound::default()
        })
    };
    if !asks.own || crate::conversation_taint::said(asks.cell, |_| ()).is_none() {
        return only(SaidState::NotThisRun);
    }
    let read = match store.read() {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(%error, "the owner's earlier messages couldn't be searched");
            return only(SaidState::Unreadable);
        }
    };
    let (messages, held_back) = may_have(config, asks.cell, read.messages);
    let said: Vec<said_rank::Said<'_>> = messages
        .iter()
        .map(|message| said_rank::Said {
            text: &message.text,
            own: !message.marked,
        })
        .collect();
    let hits = said_rank::find(&said, query);
    let (hits, unchecked) = without_secrets(config, keys, &store, asks.cell, &messages, hits);
    let mut found = SaidFound {
        state: SaidState::Searched,
        held_back,
        unread: read.unread || unchecked,
        ..SaidFound::default()
    };
    let (given, spent) = within_bounds(asks.cell, &messages, &hits, query);
    found.spent = spent;
    let here = crate::said::chat_of(config);
    for (message, text) in given {
        let hit = SaidHit {
            id: format!("{ID}{}", message.id),
            day: day_of(message.at, now),
            elsewhere: message.chat != here,
            text,
        };
        if message.marked {
            crate::said::hold(config, keys, asks.cell, &message.text);
            found.pasted.push(hit);
        } else {
            found.own.push(hit);
        }
    }
    tracing::info!(
        own = found.own.len(),
        pasted = found.pasted.len(),
        "a search was given messages of the owner's"
    );
    Some(found)
}

/// Of `messages`, those the run in `cell` may be given and hasn't got, and
/// how many it may not be given for the server they went to.
fn may_have(config: &Config, cell: &str, messages: Vec<Message>) -> (Vec<Message>, u32) {
    let endpoint = config.scheduler.model_endpoint.as_deref();
    let reader = Reader::at(&config.scheduler.owners(), endpoint);
    let mut held_back = 0_u32;
    let allowed: Vec<Message> = messages
        .into_iter()
        .filter(|message| {
            let may = reader.may_read(&message.to);
            held_back = held_back.saturating_add(u32::from(!may));
            may
        })
        .collect();
    // Looked through apart from the run's record, which others wait for.
    let had = crate::conversation_taint::said(cell, |run| run.clone())
        .map(|run| run.has(&allowed))
        .unwrap_or_default();
    let messages = allowed
        .into_iter()
        .zip(had)
        .filter_map(|(message, had)| (!had).then_some(message))
        .collect();
    (messages, held_back)
}

/// Of `hits`, those whose messages hold no secret the vault has now. One
/// that does is deleted: the owner saved the secret after they sent it.
/// Whether some couldn't be checked, and so aren't given.
fn without_secrets(
    config: &Config,
    keys: &dyn OpensStores,
    store: &Said<'_>,
    cell: &str,
    messages: &[Message],
    hits: Vec<Hit>,
) -> (Vec<Hit>, bool) {
    let mut unchecked = false;
    let mut secret = Vec::new();
    let clean = hits
        .into_iter()
        .filter(|hit| {
            let Some(message) = messages.get(hit.at) else {
                return false;
            };
            match crate::said::holds_secret(config, keys, Some(cell), &message.text) {
                Ok(false) => true,
                Ok(true) => {
                    secret.push(message.id);
                    false
                }
                Err(error) => {
                    tracing::warn!(%error, "a message couldn't be checked for a secret, so it isn't given");
                    unchecked = true;
                    false
                }
            }
        })
        .collect();
    if !secret.is_empty() {
        match store.forget(|message| secret.contains(&message.id)) {
            Ok(gone) => tracing::info!(
                messages = gone.messages,
                "messages that hold a secret saved since were deleted"
            ),
            Err(error) => {
                tracing::error!(%error, "a message that holds a secret saved since wasn't deleted");
            }
        }
    }
    (clean, unchecked)
}

/// The passages of `hits` that fit a search and the run in `cell`, the best
/// first, then the newest first: and whether the run has no room for more.
fn within_bounds<'m>(
    cell: &str,
    messages: &'m [Message],
    hits: &[Hit],
    query: &str,
) -> (Vec<(&'m Message, String)>, bool) {
    let mut left = MOST_A_SEARCH;
    let mut spent = false;
    let mut given = Vec::new();
    for hit in hits.iter().take(MOST_HITS) {
        let Some(message) = messages.get(hit.at) else {
            continue;
        };
        let text = said_rank::excerpt(&message.text, &hit.passage, query, MOST_OF_ONE);
        let Some(rest) = left.checked_sub(text.len()) else {
            continue;
        };
        if crate::conversation_taint::said(cell, |run| run.give(message.id, &text)) != Some(true) {
            spent = true;
            continue;
        }
        left = rest;
        given.push((message, text));
    }
    given.sort_by_key(|(message, _)| std::cmp::Reverse((message.at, message.id)));
    (given, spent)
}

/// The day `at`, in Unix seconds, on this machine's calendar, and how long
/// before `now` it was, as someone would say it: `18 December, 6 days ago`.
pub(crate) fn day_of(at: i64, now: Timestamp) -> String {
    hatchling_scheduler::clock::day_and_age(at, now)
}

#[cfg(test)]
#[path = "said_search_tests.rs"]
mod tests;
