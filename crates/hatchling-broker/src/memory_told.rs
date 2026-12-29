//! Telling the owner of a lasting wish the memory loop kept at night (WO-081):
//! "From now on: “Write prices as 40 euros.” (you said so on 18 December)",
//! with the app's button to forget it.
//!
//! It was kept without asking, maybe from a conversation that read from
//! outside, so it's never kept without the owner being told:
//!
//! - **"Not told yet" is written with the memory,** in one write
//!   ([`KeptRecord::untold`]). A stop between the two leaves it untold, never
//!   unsaid.
//! - **It's told as it's kept, and again whenever the broker starts,** as long
//!   as that stands. What the stream holds is shown to an app that opens later.
//! - **It's told once an app was sent it,** and only then is the mark taken
//!   away ([`told`]).
//! - **What it says is what the store holds then,** never what was meant: one
//!   forgotten meanwhile isn't told.
//!
//! [`KeptRecord::untold`]: hatchling_memory::KeptRecord::untold

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use hatchling_memory::{KeptRecord, MemoryItem, Rewrite};
use hatchling_scheduler::Timestamp;

use crate::Config;

/// Those put on the app's stream since this broker started, by where the
/// memories are and by id: each is put there once.
static SHOWN: Mutex<BTreeSet<(PathBuf, String)>> = Mutex::new(BTreeSet::new());

/// How often [`told`] reads a memory that changes as it writes.
const TRIES: usize = 3;

/// Puts each wish the owner wasn't told of on the app's stream, the first said
/// first.
pub fn tell(config: &Config) {
    let now = Timestamp::now();
    let secs = u64::try_from(now.as_second()).unwrap_or(0);
    let kept = match crate::memory_keep::recalled(config, secs) {
        Ok(kept) => kept,
        Err(reason) => {
            tracing::warn!(%reason, "whether the owner has yet to be told of a wish that was kept can't be read: it's told when Hatchling starts again");
            return;
        }
    };
    let mut untold: Vec<&(String, MemoryItem)> = kept
        .iter()
        .filter(|(_, item)| item.record.as_ref().is_some_and(|record| record.untold))
        .collect();
    untold.sort_by_key(|(_, item)| said_at(item));
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    for (id, item) in untold {
        let which = (config.memory.root.clone(), id.clone());
        if shown.contains(&which) {
            continue;
        }
        let behind = crate::memory_stead::behind_kept(config, item, secs);
        let stands = behind
            .as_ref()
            .map_or_else(|| stands_beside(id, item, &kept), Beside::InPlaceOf);
        let text = text(item, stands, now);
        let back = behind.as_ref().map(|older| format!("user/{}", older.id));
        if crate::approval_board::board(config).tell_owner_until_sent(&text, id, back) {
            shown.insert(which);
        }
    }
}

/// When the owner said `item`, in Unix seconds, of a wish it's known of.
fn said_at(item: &MemoryItem) -> Option<i64> {
    let said = item.record.as_ref()?.said_at_secs.filter(|at| *at > 0)?;
    i64::try_from(said).ok()
}

/// What of `kept` may not go together with the wish `item`, listed as `id`: the
/// memory the run said it's in place of, or the newest guidance code takes for
/// one ([`crate::memory_wish::may_oppose`]).
fn beside<'a>(
    id: &str,
    item: &MemoryItem,
    kept: &'a [(String, MemoryItem)],
) -> Option<&'a MemoryItem> {
    let guides = |item: &MemoryItem| {
        item.record
            .as_ref()
            .is_some_and(|record| record.kind == Some(hatchling_memory::MemoryKind::Guidance))
    };
    let named = item
        .record
        .as_ref()
        .and_then(|record| record.beside.as_ref());
    let others = || {
        kept.iter()
            .filter(|(other, _)| other != id)
            .map(|(_, other)| other)
    };
    others().find(|other| Some(&other.id) == named).or_else(|| {
        others()
            .filter(|other| {
                guides(other) && crate::memory_wish::may_oppose(&item.content, &other.content)
            })
            .max_by_key(|other| other.created_at_secs)
    })
}

/// What the owner is told of beside the wish `item`, listed as `id`, that took
/// no other's place: the memory the run said it's in place of, or its message's
/// own run's words for it (#1511), or another that may go against it.
fn stands_beside<'a>(id: &str, item: &MemoryItem, kept: &'a [(String, MemoryItem)]) -> Beside<'a> {
    let record = item.record.as_ref();
    let there = |named: Option<&hatchling_memory::MemoryId>| {
        let mut others = kept.iter().filter(|(other, _)| other != id);
        others.find_map(|(_, other)| (Some(&other.id) == named).then_some(other))
    };
    let named = there(record.and_then(|record| record.beside.as_ref()));
    let reworded = there(record.and_then(|record| record.reworded.as_ref()));
    match (named, reworded) {
        (named, Some(reworded)) if named.is_none_or(|named| named.id == reworded.id) => {
            Beside::Reworded(reworded)
        }
        _ => beside(id, item, kept).map_or(Beside::Nothing, Beside::Kept),
    }
}

/// What stands beside a wish as the owner is told of it.
#[derive(Clone, Copy)]
enum Beside<'a> {
    /// Nothing.
    Nothing,
    /// It took this one's place, which can be brought back.
    InPlaceOf(&'a MemoryItem),
    /// This one is kept too.
    Kept(&'a MemoryItem),
    /// So is this one: the same wish, in the words of the run they said it to.
    Reworded(&'a MemoryItem),
}

/// What the owner is told of `item` at `now`, kept with `beside` it.
fn text(item: &MemoryItem, beside: Beside<'_>, now: Timestamp) -> String {
    let day = |item| said_at(item).map(|at| hatchling_scheduler::clock::day(at, now));
    let in_call = item.record.as_ref().is_some_and(|record| record.in_call);
    let said = match (day(item), in_call) {
        (Some(day), false) => format!("you said so on {day}"),
        (Some(day), true) => format!("you said so in a call on {day}"),
        (None, false) => String::from("you said so in the chat"),
        (None, true) => String::from("you said so in a call"),
    };
    let mut text = format!("From now on: {} ({said}).", quoted(&item.content));
    let (other, taken) = match beside {
        Beside::Nothing => return text,
        Beside::InPlaceOf(other) => (other, true),
        Beside::Kept(other) => (other, false),
        Beside::Reworded(other) => {
            let _ = write!(
                text,
                " The agent had written it down in its own words when you said it: {}. If yours say it better, forget that one on your Memory page.",
                quoted(&other.content)
            );
            return text;
        }
    };
    let since = day(other).map_or_else(String::new, |day| format!(", which you said on {day}"));
    let other = quoted(&other.content);
    let _ = if taken {
        write!(
            text,
            " It takes the place of {other}{since}. You can bring that one back, here or on your Memory page. If you forget this one, that one can still be restored there for 30 days."
        )
    } else {
        write!(
            text,
            " Kept beside it: {other}{since}. If only one of the two is right, forget the other: this one here, that one on your Memory page."
        )
    };
    text
}

/// `words` in quote marks, with none of their own that would end the quote:
/// what comes after is Hatchling's word.
fn quoted(words: &str) -> String {
    let plain = words.replace(['\u{201c}', '\u{201d}'], "\"");
    format!("\u{201c}{plain}\u{201d}")
}

/// Takes away the mark that the owner has yet to be told of the wish listed as
/// `id`: an app was sent it.
pub fn told(config: &Config, id: &str) {
    if let Err(reason) = unmarked(config, id) {
        tracing::warn!(%reason, "that the owner was told of a wish wasn't noted: they're told again when Hatchling starts again");
    }
}

/// Unmarks the memory listed as `id`, still kept or not.
fn unmarked(config: &Config, id: &str) -> Result<(), String> {
    let (principal, store) = crate::memory_keep::open(config).map_err(|error| error.to_string())?;
    let Some((scope, id)) = crate::memory_keep::parse_kept_id(id, &principal) else {
        return Err(String::from("it's no memory's id"));
    };
    let now = u64::try_from(Timestamp::now().as_second()).unwrap_or(0);
    for _ in 0..TRIES {
        let item = store
            .recall(&principal, &scope, &id, now)
            .map_err(|error| error.to_string())?;
        let marked = item.and_then(|item| {
            let record = item.record.clone().filter(|record| record.untold)?;
            Some((item, record))
        });
        let Some((item, record)) = marked else {
            return Ok(());
        };
        let record = KeptRecord {
            untold: false,
            ..record
        };
        match store.rerecord(&principal, &scope, &item, record) {
            Ok(Rewrite::Done | Rewrite::Gone) => return Ok(()),
            Ok(Rewrite::Changed) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(String::from("it changed each time it was written"))
}

#[cfg(test)]
#[path = "memory_told_tests.rs"]
mod tests;
