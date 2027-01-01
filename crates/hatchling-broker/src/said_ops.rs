//! What the owner does with their own earlier messages in the app (WO-081):
//! list them, find some, delete one or all, turn keeping them off.
//!
//! Each needs the owner's own grants, which [`crate::api_ops::Ops`] checks
//! first: no cell reaches any of this. A download of them is the list, one
//! page after the other, put in a file by the app: nothing is written in
//! clear here.

use hatchling_core::ui::{SaidKept, SaidOp, SaidResult};
use hatchling_vault::OpensStores;

use crate::Config;
use crate::conversation_store::said::{Message, Said};
use crate::conversation_store::unseen::ToldIn;
use crate::memory_keep::{PAGE_BYTES, sent_bytes};
use crate::said_search::{ID, number};

/// Does `op` on the owner's messages, as `config` keeps them and `keys`
/// opens them.
#[must_use]
pub fn handle(config: &Config, keys: &dyn OpensStores, op: &SaidOp) -> SaidResult {
    let Some(store) = Said::of(config, keys).filter(|_| config.scheduler.enabled()) else {
        return SaidResult::Off;
    };
    let done = match op {
        SaidOp::List { find, after } => list(config, &store, find.as_deref(), after.as_deref()),
        SaidOp::Forget { id } => forget(&store, id),
        SaidOp::ForgetAll => forget_all(config, keys, &store),
        SaidOp::Keep { on } => keep(config, keys, &store, *on),
    };
    crate::said::tell_healed(config, &store);
    done.unwrap_or_else(|error| {
        tracing::error!(%error, "what the owner asked of their earlier messages wasn't all done");
        SaidResult::Failed
    })
}

/// Deletes them all, and with them what schedules told the owner that a
/// restart would show again (#1505), and the notes of where their runs got to:
/// each can repeat what they wrote. The messages go first: a run that begins
/// meanwhile is given none of them, so a note it leaves holds none either.
fn forget_all(
    config: &Config,
    keys: &dyn OpensStores,
    store: &Said<'_>,
) -> Result<SaidResult, String> {
    let cleared = store.clear();
    let told = crate::conversation_store::ConversationStore::of_main(config, keys)
        .map_or(Ok(false), |chat| chat.forget_told(ToldIn::Every, |_| true));
    let noted = crate::run_note::forget(config, keys, |_| true);
    cleared.and(told).and(noted).map(|()| SaidResult::Forgotten)
}

/// Those of `messages`, the first ones, that fit `room` bytes of an answer,
/// as the app is shown them.
#[must_use]
pub fn that_fit(messages: &[Message], room: usize) -> Vec<SaidKept> {
    let mut left = room;
    messages
        .iter()
        .map(shown)
        .map_while(|kept| {
            left = left.checked_sub(sent_bytes(&kept))?;
            Some(kept)
        })
        .collect()
}

/// Turns keeping them on or off. Off, the choice is kept first, so none
/// comes after those there are went; and they go again each time it's said.
/// The notes of where schedules' runs got to go with them, as each can repeat
/// what they wrote.
fn keep(
    config: &Config,
    keys: &dyn OpensStores,
    store: &Said<'_>,
    on: bool,
) -> Result<SaidResult, String> {
    crate::said::choose(&config.scheduler, on)
        .map_err(|error| format!("the owner's choice wasn't kept: {error}"))?;
    if !on {
        let cleared = store.clear();
        let noted = crate::run_note::forget(config, keys, |_| true);
        cleared.and(noted)?;
    }
    tracing::info!(on, "the owner chose whether their messages are kept");
    Ok(SaidResult::Kept { on })
}

fn forget(store: &Said<'_>, id: &str) -> Result<SaidResult, String> {
    let Some(id) = number(id) else {
        return Ok(SaidResult::NotFound);
    };
    let gone = store.forget(|message| message.id == id)?;
    Ok(match (gone.messages, gone.unread) {
        (0, false) => SaidResult::NotFound,
        (0, true) => SaidResult::Failed,
        _ => SaidResult::Forgotten,
    })
}

/// A page of the messages that have each word of `find`, the newest first,
/// from the one after `after` on.
fn list(
    config: &Config,
    store: &Said<'_>,
    find: Option<&str>,
    after: Option<&str>,
) -> Result<SaidResult, String> {
    let before = match after.map(number) {
        Some(None) => return Err(String::from("a page was asked for after no message")),
        Some(before) => before,
        None => None,
    };
    let words: Vec<String> = find
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let has = |message: &Message| {
        let text = message.text.to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    };
    // The first page counts them all. Those after it, of the whole list,
    // read no more than they give: a download is all of them.
    let read = match before {
        Some(before) if words.is_empty() => store.read_before(before, PAGE_BYTES)?,
        _ => store.read()?,
    };
    let since = read.messages.first().map(|message| message.at);
    let found = read.messages.iter().rev().filter(|message| has(message));
    let first = before.is_none();
    let count = first.then(|| u32::try_from(found.clone().count()).unwrap_or(u32::MAX));
    let mut messages: Vec<SaidKept> = Vec::new();
    let mut next = None;
    let mut bytes = 0;
    for message in found.filter(|message| before.is_none_or(|before| message.id < before)) {
        let kept = shown(message);
        bytes += sent_bytes(&kept);
        if bytes > PAGE_BYTES {
            next = messages.last().map(|last| last.id.clone());
            break;
        }
        messages.push(kept);
    }
    Ok(SaidResult::Listed {
        on: crate::said::keeps(&config.scheduler),
        count,
        messages,
        next,
        since: since.filter(|_| first),
        full: first && store.full()?,
        // What an earlier conversation left can't be listed either, and
        // deleting them all takes it too.
        unread: read.unread || (first && store.leaves_some()),
    })
}

fn shown(message: &Message) -> SaidKept {
    SaidKept {
        id: format!("{ID}{}", message.id),
        at: message.at,
        chat_id: if message.chat.is_empty() {
            String::from(crate::api_ops::LOCAL_CHAT)
        } else {
            message.chat.clone()
        },
        pasted: message.marked,
        cut: message.cut.is_some(),
        text: message.text.clone(),
    }
}

#[cfg(test)]
#[path = "said_ops_tests.rs"]
mod tests;
