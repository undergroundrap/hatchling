//! What a memory search finds of the owner's earlier messages (WO-081).
//!
//! It comes with what `memory_search` finds among what's kept, only when the
//! agent searches, never at a run's start. The broker decides who's given
//! any, what and how much; the agent's cell only asks.
//!
//! - **Only a run answering the owner in their chat** ([`Asks::own`]), that
//!   the chat registered. A schedule's, a hook's and a subagent's are told
//!   they weren't searched. The memory loop's run is told nothing: it may
//!   recall nothing at all, so its search is refused before this.
//! - **Not what was written in a chat kept apart from the run's** (WO-082,
//!   [`crate::said_finds`]): it's told nothing of there being any. A separate
//!   chat's run finds what's in the chats its owner picked for it (#1494,
//!   [`crate::chat_picks`]), each named with its chat, ranked and bounded with
//!   its own. One there that holds a secret isn't given, and isn't deleted
//!   from here.
//! - **Not what the run has already,** and not what went to another model
//!   server, unless this run's is on this computer or the owner allowed it
//!   ([`Reader::may_read`]). The run is told how many there are like that,
//!   whatever it asked: a count by its words would say what's in them.
//! - **None that holds a secret saved since:** it's deleted instead.
//! - **At most [`MOST_HITS`] and [`MOST_A_SEARCH`]** a search, and
//!   [`crate::said::MOST_A_RUN`] a run. The run is told of what doesn't
//!   fit, and an older message is never given without the newer one on the
//!   same thing.
//! - **At most [`crate::said::MOST_SEARCHES`] searches a run,** counted
//!   before anything is read: each opens every page.
//! - **With one that was sent in another chat comes a piece of what was
//!   answered there** (#1494), by rules of its own ([`crate::said_answers`]):
//!   apart from what the owner wrote, and never among it.
//! - **A marked one is held as a paste given now is** ([`crate::said::hold`]),
//!   by its mark: the passage given, no more of it. The owner's own words
//!   mark nothing.
//! - **Ranked with the store unlocked,** and read a page at a time: the chat
//!   doesn't wait on a search. So all of it is looked at once more right before
//!   it's given ([`crate::said_given`]).
//!
//! **No word of a message or of a search is in a log line here.**

use hatchling_core::{
    MAX_FRAME_BYTES, MemoryOp, MemoryResult, SaidAnswer, SaidFound, SaidHit, SaidState,
    SessionResponse,
};
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;

use crate::Config;
use crate::background_reads::Reader;
use crate::chat_picks::Reads;
use crate::conversation_store::said::{Message, Said};
use crate::said::InRun;
use crate::said_answers::{self, Run};
use crate::said_finds::Finds;
use crate::said_given::{self, Chosen};
use crate::said_rank::{self, BEST, FOLLOWED, Hit};

/// The most messages a search gives.
pub const MOST_HITS: usize = 8;
const _: () = assert!(MOST_HITS == BEST + FOLLOWED);

/// The most bytes of them a search gives.
pub const MOST_A_SEARCH: usize = 3072;

/// The most bytes of one message a search gives.
pub const MOST_OF_ONE: usize = 400;

/// What a hit's id starts with, before its message's number.
pub const ID: &str = hatchling_memory::SAID_ID;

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
    reads: &mut Reads,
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
        *said = search(config, keys, asks, (query, Timestamp::now()), reads);
    }
    in_a_frame(recalled)
}

/// `recalled`, fit for one frame: the memories given whole make room, the
/// last first, and are counted with those left out. The agent asks for none
/// with a search; a cell can.
fn in_a_frame(mut recalled: MemoryResult) -> MemoryResult {
    let MemoryResult::Recalled { items_json, .. } = &recalled else {
        return recalled;
    };
    for _ in 0..items_json.len() {
        let reply = SessionResponse::Memory(recalled.clone());
        if serde_json::to_vec(&reply).is_ok_and(|frame| frame.len() <= MAX_FRAME_BYTES) {
            break;
        }
        if let MemoryResult::Recalled {
            items_json,
            left_out,
            ..
        } = &mut recalled
        {
            items_json.pop();
            *left_out = left_out.saturating_add(1);
        }
    }
    recalled
}

/// What `query` finds of the owner's earlier messages for the run `asks`: none
/// when they aren't kept.
///
/// Those in the chats it `reads` are among them. A run that isn't given any is
/// told that they weren't searched, never that nothing matches.
#[must_use]
pub fn search(
    config: &Config,
    keys: &dyn OpensStores,
    asks: Asks<'_>,
    (query, now): (&str, Timestamp),
    reads: &mut Reads,
) -> Option<SaidFound> {
    let only = |state| {
        Some(SaidFound {
            state,
            ..SaidFound::default()
        })
    };
    // Before the store is looked for: no other run's settings name it.
    if !asks.own || crate::conversation_taint::said(asks.cell, |_| ()).is_none() {
        return may_be_kept(&config.scheduler)
            .then(|| only(SaidState::NotThisRun))
            .flatten();
    }
    let store = Said::of(config, keys)?;
    if !crate::said::keeps(&config.scheduler.owners()) {
        return None;
    }
    if !said_rank::askable(query) {
        return only(SaidState::NoWords);
    }
    if crate::conversation_taint::said(asks.cell, InRun::searches) != Some(true) {
        tracing::info!("a run searched the owner's messages as often as one may");
        return Some(SaidFound {
            spent: true,
            ..SaidFound::default()
        });
    }
    let run = Run {
        config,
        keys,
        cell: asks.cell,
    };
    let read = store.read().and_then(|read| {
        let talks = run.talks(&read);
        let finds = Finds::to_give(config, keys);
        let messages = store.still_wanted(those(&finds, reads, read.messages))?;
        let unread = read.unread || finds.is_unread() || reads.is_unread();
        Ok((messages, talks, unread))
    });
    let (messages, talks, unread) = match read {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(%error, "the owner's earlier messages couldn't be searched");
            return only(SaidState::Unreadable);
        }
    };
    let (messages, held_back) = may_have(config, asks.cell, messages);
    let said: Vec<said_rank::Said<'_>> = messages
        .iter()
        .map(|message| said_rank::Said {
            text: &message.text,
            own: !message.marked,
        })
        .collect();
    let hits = said_rank::find(&said, query);
    let (hits, unchecked) = without_secrets(config, keys, &store, asks.cell, &messages, hits);
    let ranked = hits.iter().filter_map(|hit| messages.get(hit.at));
    let answers = said_answers::look_up(run, &talks, ranked);
    let _step = said_given::one_at_a_time();
    // What's chosen counts in the run's own only once it's given.
    let mut room =
        crate::conversation_taint::said(asks.cell, |run| run.clone()).unwrap_or_default();
    let mut chosen = within_bounds(&mut room, &messages, &hits, query);
    // The messages have had room first.
    answers.choose(&mut room, &mut chosen, query);
    let hold = |words: &str| crate::said::hold(config, keys, asks.cell, words);
    if let Err(error) = said_given::give(run, &talks, &mut chosen, hold) {
        tracing::warn!(%error, "the owner's earlier messages couldn't be read again");
        return only(SaidState::Unreadable);
    }
    let mut found = shown(run, now, &chosen, reads);
    found.held_back = held_back;
    found.unread = unread || unchecked || chosen.unread;
    tracing::info!(
        own = found.own.len(),
        pasted = found.pasted.len(),
        answered = found.answered.len(),
        "a search was given messages of the owner's"
    );
    Some(found)
}

/// `chosen` as `run` is given it: the messages that may be somebody else's
/// words apart, and the answers apart from them all. What it's of is noted in
/// `reads`.
fn shown(run: Run<'_>, now: Timestamp, chosen: &Chosen<'_>, reads: &mut Reads) -> SaidFound {
    let mut found = SaidFound {
        spent: chosen.spent,
        more: chosen.more,
        ..SaidFound::default()
    };
    let here = crate::said::chat_of(run.config);
    for (message, text) in &chosen.passages {
        let hit = SaidHit {
            id: format!("{ID}{}", message.id),
            day: day_of(message.at, now),
            elsewhere: message.chat != here,
            from: reads.chat_of(message).map(str::to_owned),
            text: text.clone(),
        };
        reads.gave(message);
        if message.marked {
            found.pasted.push(hit);
        } else {
            found.own.push(hit);
        }
    }
    for piece in &chosen.pieces {
        reads.gave_answer(piece.message);
        found.answered.push(SaidAnswer {
            to: format!("{ID}{}", piece.message.id),
            text: piece.text.clone(),
        });
    }
    found
}

/// Whether the owner's messages may be kept, as far as a run that isn't given
/// any can tell. A subagent's settings don't say where the owner's choice is.
fn may_be_kept(scheduler: &crate::SchedulerConfig) -> bool {
    scheduler.subagent_depth > 0 || crate::said::keeps(&scheduler.owners())
}

/// Of `messages`, those a run `finds`, by their chat (WO-082), and those of the
/// chats it `reads`: the others are left out before anything is made of them.
pub(crate) fn those(finds: &Finds, reads: &Reads, mut messages: Vec<Message>) -> Vec<Message> {
    messages.retain(|message| finds.has(message) || reads.chat_of(message).is_some());
    messages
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
/// that does is deleted: the owner saved the secret after they sent it. One of
/// a chat this one only reads stays for that chat's own search to delete.
/// Whether some couldn't be checked, and so aren't given ([`checked`]).
fn without_secrets(
    config: &Config,
    keys: &dyn OpensStores,
    store: &Said<'_>,
    cell: &str,
    messages: &[Message],
    hits: Vec<Hit>,
) -> (Vec<Hit>, bool) {
    let checked = checked(messages, hits, |text| {
        crate::said::holds_secret(config, keys, Some(cell), text)
    });
    if !checked.secret.is_empty() {
        let finds = Finds::of(config, keys);
        let goes = |message: &Message| checked.secret.contains(&message.id) && finds.has(message);
        match store.forget(goes) {
            Ok(gone) => tracing::info!(
                messages = gone.messages,
                "messages that hold a secret saved since were deleted"
            ),
            Err(error) => {
                tracing::error!(%error, "a message that holds a secret saved since wasn't deleted");
            }
        }
    }
    (checked.clean, checked.some_not)
}

/// What was made of hits checked for a secret.
struct Checked {
    /// Those with none, and none that's older than one not given for want
    /// of a check: the newer may say it no longer holds.
    clean: Vec<Hit>,
    /// The numbers of the messages that hold one.
    secret: Vec<u64>,
    /// Whether some couldn't be checked.
    some_not: bool,
}

/// Of each of `texts`, whether it holds no secret, as `holds` says of one that
/// it does.
///
/// They're checked as one text first, so that's one line in the vault's
/// access log: each by itself only when that holds one. A secret too short to
/// be looked for inside a text is only found as all of one, so a text as short
/// is checked by itself.
pub(crate) fn hold_none(
    texts: &[&str],
    holds: impl Fn(&str) -> Result<bool, String>,
) -> Vec<Result<bool, String>> {
    let short = |text: &str| text.len() < crate::held_check::MIN_SCAN_BYTES;
    let long = texts.iter().copied().filter(|text| !short(text));
    let together: Vec<&str> = long.collect();
    let none = together.is_empty() || matches!(holds(&together.join("\n\n")), Ok(false));
    let one = |text: &&str| {
        if none && !short(text) {
            return Ok(true);
        }
        holds(text).map(|holds| !holds)
    };
    texts.iter().map(one).collect()
}

/// `hits`, checked with `holds`, which says whether a text holds a secret
/// ([`hold_none`]).
fn checked(
    messages: &[Message],
    hits: Vec<Hit>,
    holds: impl Fn(&str) -> Result<bool, String>,
) -> Checked {
    let of: Vec<(Hit, &Message)> = hits
        .into_iter()
        .filter_map(|hit| messages.get(hit.at).map(|message| (hit, message)))
        .collect();
    let texts: Vec<&str> = of
        .iter()
        .map(|(_, message)| message.text.as_str())
        .collect();
    let mut unchecked = Vec::new();
    let mut secret = Vec::new();
    let mut clean = Vec::new();
    for ((hit, message), holds_none) in of.into_iter().zip(hold_none(&texts, holds)) {
        match holds_none {
            Ok(true) => clean.push(hit),
            Ok(false) => secret.push(message.id),
            Err(error) => {
                tracing::warn!(%error, "a message couldn't be checked for a secret, so it isn't given");
                unchecked.push(hit.at);
            }
        }
    }
    clean.retain(|hit: &Hit| hit.newer.is_none_or(|newer| !unchecked.contains(&newer)));
    Checked {
        clean,
        secret,
        some_not: !unchecked.is_empty(),
    }
}

/// The passages of `hits` that fit a search and the run's `room`, the best
/// first. One that has a newer is given with it, or not at all.
fn within_bounds<'m>(
    room: &mut InRun,
    messages: &'m [Message],
    hits: &[Hit],
    query: &str,
) -> Chosen<'m> {
    let mut left = MOST_A_SEARCH;
    let mut given = Chosen::default();
    let mut had: Vec<usize> = Vec::new();
    for hit in hits.iter().take(MOST_HITS) {
        // It, the one newer, and the one newer than that: a search follows
        // no more of them.
        let newer = |hit: &&Hit| hits.iter().find(|newer| Some(newer.at) == hit.newer);
        let together: Vec<(&Message, String, usize)> = std::iter::successors(Some(hit), newer)
            .take(1 + FOLLOWED)
            .take_while(|hit| !had.contains(&hit.at))
            .filter_map(|hit| {
                let message = messages.get(hit.at)?;
                let text = said_rank::excerpt(&message.text, &hit.passage, query, MOST_OF_ONE);
                Some((message, text, hit.at))
            })
            .collect();
        let bytes = together.iter().map(|(_, text, _)| text.len()).sum();
        let Some(rest) = left.checked_sub(bytes) else {
            given.more = true;
            continue;
        };
        let passages: Vec<(u64, &str)> = together
            .iter()
            .map(|(message, text, _)| (message.id, text.as_str()))
            .collect();
        if !room.give(&passages) {
            given.spent = true;
            continue;
        }
        left = rest;
        for (message, text, at) in together {
            had.push(at);
            given.passages.push((message, text));
        }
    }
    given
        .passages
        .sort_by_key(|(message, _)| std::cmp::Reverse((message.at, message.id)));
    given
}

/// The day `at`, in Unix seconds, on this machine's calendar, and how long
/// before `now` it was, as someone would say it: `18 December, 6 days ago`.
pub(crate) fn day_of(at: i64, now: Timestamp) -> String {
    hatchling_scheduler::clock::day_and_age(at, now)
}

#[cfg(test)]
#[path = "said_search_tests.rs"]
mod tests;
