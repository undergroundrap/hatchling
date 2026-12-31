//! A newer lasting wish in the place of an older one (WO-081): "Answer in
//! German", and a week later "Answer in English". Both were kept in the
//! owner's own words, and they can't both be meant.
//!
//! **The older one is set aside without asking,** only when all of this holds
//! ([`may_replace`]); else both stay, and the notice names the other:
//!
//! - both were kept as wishes by the memory loop, in the owner's exact words
//!   ([`crate::memory_wish`]). Guidance they approved, wrote, confirmed or
//!   brought back is never replaced;
//! - the newer was said later, and in a message that isn't marked;
//! - the run named the older one as what it replaces, and code sees that the
//!   two may not go together ([`crate::memory_wish::may_oppose`]);
//! - the owner was told of the older one: so of a chain in one night, each
//!   step is one they saw;
//! - the newer is lasting, as far as code can tell
//!   ([`crate::memory_lasting`]): not of one moment ("here", "for now").
//!
//! **Nothing is lost by it.** The older one is retired as a correction retires
//! what it corrects: tagged, given to no run, and named by the newer one. The
//! owner brings it back with one press ([`bring_back`]), from the notice or
//! their Memory page, for as long as the newer one is kept. Then both stay, and
//! as it's their own choice now, no wish takes its place again. When the newer
//! one is forgotten, the older is put with what can be restored, for 30 days
//! ([`keep_restorable`]): it doesn't come back by itself, and doesn't go with
//! the other.

use std::collections::BTreeSet;

use hatchling_memory::{
    KeptBy, KeptRecord, MemoryId, MemoryItem, MemoryKind, MemoryPrincipal, MemoryScope,
    MemoryStore, Rewrite, Tag, Words,
};

use crate::Config;
use crate::memory_keep::{RECALL_TAG, SUPERSEDED_TAG, correcting};
use crate::memory_sealed::Place;

/// How often one that changes as it's written is read again.
const TRIES: usize = 3;

/// When the owner said `item`, a wish kept in their own words: none for
/// anything else, or when that isn't known.
fn said(item: &MemoryItem) -> Option<u64> {
    item.record.as_ref()?.said_at_secs.filter(|at| *at > 0)
}

/// Whether `item` is given to runs.
fn is_recalled(item: &MemoryItem) -> bool {
    item.tags.iter().any(|tag| tag.as_str() == RECALL_TAG)
}

/// Whether `item` was retired by another.
fn is_retired(item: &MemoryItem) -> bool {
    item.tags.iter().any(|tag| tag.as_str() == SUPERSEDED_TAG)
}

/// Whether the wish `words`, said at `said_at` and kept without asking, may
/// take the place of `older`, as the run was given it.
#[must_use]
pub fn may_replace(older: &MemoryItem, words: &str, said_at: u64) -> bool {
    let by_this_rule = older.record.as_ref().is_some_and(|record| {
        record.kind == Some(MemoryKind::Guidance)
            && record.kept_by == KeptBy::Automatic
            && record.words == Words::Agent
            && record.confirmed_at_secs <= record.kept_at_secs
            && !record.untold
    });
    by_this_rule
        && said(older).is_some_and(|older| older < said_at)
        && crate::memory_wish::may_oppose(words, &older.content)
        && crate::memory_lasting::is_lasting(words)
}

/// Sets `older` aside, as the run was given it, for the wish kept as `newer`:
/// whether it's set aside. One the owner changed meanwhile stays as it is, and
/// then the newer one names nothing.
pub(crate) fn set_aside(config: &Config, older: &MemoryItem, newer: &MemoryId, now: u64) -> bool {
    let Ok((principal, store)) = crate::memory_keep::open(config)
        .inspect_err(|error| tracing::error!(%error, "a wish a newer one replaces stays kept"))
    else {
        return false;
    };
    let _correcting = correcting();
    // Named first (#1146): one retired and named by none is let go.
    let names = |to: Option<&MemoryId>| {
        renamed(&store, &principal, newer, now, |record| KeptRecord {
            supersedes: to.cloned(),
            ..record
        })
    };
    if !names(Some(&older.id)) {
        return false;
    }
    let retired = tagged(&store, &principal, older, SUPERSEDED_TAG);
    if !retired {
        names(None);
    }
    retired
}

/// Rewrites the record of the memory `id` as `with` makes it, read again when
/// it changed meanwhile: whether it's written.
fn renamed(
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    id: &MemoryId,
    now: u64,
    with: impl Fn(KeptRecord) -> KeptRecord,
) -> bool {
    for _ in 0..TRIES {
        let item = match store.recall(principal, &MemoryScope::User, id, now) {
            Ok(Some(item)) => item,
            Ok(None) => return false,
            Err(error) => {
                tracing::error!(%error, memory_id = %id, "a wish's record couldn't be read to be written");
                return false;
            }
        };
        let Some(record) = item.record.clone() else {
            return false;
        };
        match store.rerecord(principal, &MemoryScope::User, &item, with(record)) {
            Ok(Rewrite::Done) => return true,
            Ok(Rewrite::Changed) => {}
            Ok(Rewrite::Gone) => return false,
            Err(error) => {
                tracing::error!(%error, memory_id = %id, "a wish's record couldn't be written");
                return false;
            }
        }
    }
    false
}

/// Tags `item`, as it was read, with `tag` alone: whether it is.
fn tagged(store: &MemoryStore, principal: &MemoryPrincipal, item: &MemoryItem, tag: &str) -> bool {
    let Ok(tag) = tag.parse::<Tag>() else {
        return false;
    };
    match store.retag(principal, &MemoryScope::User, item, &[tag]) {
        Ok(rewrite) => rewrite == Rewrite::Done,
        Err(error) => {
            tracing::error!(%error, memory_id = %item.id, "a wish couldn't be set aside, or brought back");
            false
        }
    }
}

/// Whether `item` is a wish set aside for another.
pub(crate) fn is_set_aside(item: &MemoryItem) -> bool {
    is_retired(item) && said(item).is_some()
}

/// The wish that `newer` took the place of, and that can be brought back: none
/// when `newer` isn't a wish that's kept, or what it names isn't one set aside.
pub(crate) fn behind(
    newer: &MemoryItem,
    read: impl FnOnce(&MemoryId) -> Option<MemoryItem>,
) -> Option<MemoryItem> {
    said(newer)?;
    let older = newer.record.as_ref()?.supersedes.as_ref()?;
    read(older).filter(is_set_aside)
}

/// [`behind`], read from where `config` keeps the owner's memory.
pub(crate) fn behind_kept(config: &Config, newer: &MemoryItem, now: u64) -> Option<MemoryItem> {
    let (principal, store) = crate::memory_keep::open(config).ok()?;
    behind(newer, |id| {
        store
            .recall(&principal, &MemoryScope::User, id, now)
            .ok()
            .flatten()
    })
}

/// The wishes set aside for `newer`, or for one it corrected or merged since,
/// and for those in turn: the nearest first. What a correction or a merge
/// retired isn't among them, nor is one that can't be read: the log names it.
///
/// # Errors
///
/// When the store can't be read.
pub(crate) fn all_behind(
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    newer: &MemoryItem,
    now: u64,
) -> Result<Vec<MemoryItem>, hatchling_memory::Error> {
    let history = crate::memory_keep::readable_history_of(store, principal, newer, now)?;
    for unread in &history.unread {
        tracing::warn!(memory_id = %unread, "a memory replaced by another can't be read: it can't be brought back, nor what it took the place of");
    }
    let retired = history.retired;
    // Only a wish that took another's place names it so.
    let named: BTreeSet<String> = std::iter::once(newer)
        .chain(&retired)
        .filter(|by| said(by).is_some())
        .filter_map(|by| by.record.as_ref()?.supersedes.as_ref())
        .map(ToString::to_string)
        .collect();
    let behind = |old: &&MemoryItem| is_set_aside(old) && named.contains(old.id.as_str());
    Ok(retired.iter().filter(behind).cloned().collect())
}

/// `item` as the owner keeps it from now on: given to runs, by their own
/// choice, so no wish takes its place without asking.
fn chosen(item: &MemoryItem) -> Option<MemoryItem> {
    let mut chosen = item.clone();
    chosen.tags = vec![RECALL_TAG.parse().ok()?];
    let record = chosen.record.as_mut()?;
    record.kept_by = KeptBy::Owner;
    record.supersedes = None;
    Some(chosen)
}

/// Puts the wishes `newer` took the place of with what the owner can restore,
/// before `newer` is forgotten: they don't go with it. Those there's no more
/// room for go, and the log says so. When they can't be read, there's nothing
/// to keep, and `newer` is forgotten all the same: the owner's word to forget
/// it can't wait on a damaged one. The caller holds the forget lock.
///
/// # Errors
///
/// When what can be restored can't be read or written.
pub(crate) fn keep_restorable(
    place: Place<'_>,
    (store, principal): (&MemoryStore, &MemoryPrincipal),
    newer: &MemoryItem,
    now: u64,
) -> Result<Vec<MemoryItem>, hatchling_memory::Error> {
    let all = all_behind(store, principal, newer, now).unwrap_or_else(|error| {
        tracing::warn!(%error, memory_id = %newer.id, "what a forgotten memory took the place of can't be read, and can't be restored");
        Vec::new()
    });
    for older in &all {
        let Some(kept) = chosen(older) else {
            continue;
        };
        match crate::memory_sealed::note_forgotten(place, &kept, now) {
            Ok(true) => {}
            Ok(false) => {
                tracing::warn!(memory_id = %older.id, "a wish set aside goes with the one that took its place: no more can be kept to be restored");
            }
            Err(error) => {
                not_forgotten(place, &all, now);
                return Err(error);
            }
        }
    }
    Ok(all)
}

/// Takes `set_aside` out of what can be restored again, when what took their
/// place wasn't forgotten after all: nor were they. The caller holds the
/// forget lock.
pub(crate) fn not_forgotten(place: Place<'_>, set_aside: &[MemoryItem], now: u64) {
    for older in set_aside {
        if let Err(error) = crate::memory_sealed::take_forgotten(place, &older.id, now) {
            tracing::error!(%error, "a wish set aside is listed as forgotten, and isn't");
        }
    }
}

/// Removes `set_aside` from the store, once [`keep_restorable`] kept them and
/// what took their place is gone.
pub(crate) fn let_go(
    (store, principal): (&MemoryStore, &MemoryPrincipal),
    set_aside: &[MemoryItem],
) {
    for older in set_aside {
        if let Err(error) = store.remove_as_read(principal, &MemoryScope::User, older) {
            tracing::warn!(%error, memory_id = %older.id, "a wish set aside is still beside what can be restored");
        }
    }
}

/// Brings back the wish `id`, set aside for another that's still kept: it's
/// given to runs again and stays the owner's choice, and the other stays too.
/// None when `id` isn't one. The caller holds the forget lock.
///
/// # Errors
///
/// When the store can't be read, or `id` is set aside for one that may be
/// among those that can't be: it isn't said not to be one then.
pub(crate) fn bring_back(
    (store, principal): (&MemoryStore, &MemoryPrincipal),
    id: &MemoryId,
    now: u64,
) -> Result<Option<bool>, hatchling_memory::Error> {
    let _correcting = correcting();
    let recall = RECALL_TAG.parse::<Tag>()?;
    let names = |item: &MemoryItem| {
        let named = item
            .record
            .as_ref()
            .and_then(|record| record.supersedes.as_ref());
        named == Some(id) && said(item).is_some()
    };
    let user = MemoryScope::User;
    let (kept, unread) = store.recall_by_tag_with_unread(principal, &user, &recall, now)?;
    let newer = kept.into_iter().find(names);
    if newer.is_none() && unread.is_empty() {
        return Ok(None);
    }
    let Some(older) = store.recall(principal, &user, id, now)? else {
        return Ok(None);
    };
    let Some(newer) = newer else {
        return if is_set_aside(&older) {
            Err(hatchling_memory::Error::Corrupt)
        } else {
            Ok(None)
        };
    };
    // One that's given to runs already was cut short as it was brought back.
    if said(&older).is_none() || !(is_retired(&older) || is_recalled(&older)) {
        return Ok(None);
    }
    // The older one first: named by none and still set aside, it'd be let go.
    let back = is_recalled(&older) || recalled_again(store, principal, &older, now);
    if back {
        renamed(store, principal, &newer.id, now, |record| KeptRecord {
            supersedes: record.supersedes.filter(|named| named != id),
            ..record
        });
    }
    Ok(Some(back))
}

/// Gives `older` to runs again, as the owner's own choice.
fn recalled_again(
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    older: &MemoryItem,
    now: u64,
) -> bool {
    // Theirs first: stopped here, it's set aside still, and can be asked for
    // again.
    let theirs = renamed(store, principal, &older.id, now, |record| KeptRecord {
        kept_by: KeptBy::Owner,
        ..record
    });
    theirs
        && matches!(
            store.recall(principal, &MemoryScope::User, &older.id, now),
            Ok(Some(item)) if tagged(store, principal, &item, RECALL_TAG)
        )
}

#[cfg(test)]
#[path = "memory_stead_tests.rs"]
mod tests;
