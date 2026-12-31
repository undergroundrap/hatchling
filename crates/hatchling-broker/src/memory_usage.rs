//! The memory map (WO-062): how much the owner's memory holds, where it
//! came from, and how much of it a run can be shown.
//!
//! Read for the owner alone, through `manage_memory`'s `usage`. It's
//! measured from what the store holds and from the broker's own record of
//! when each memory was given to a run ([`crate::memory_sealed::Recalls`]),
//! never from anything a run said.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use hatchling_core::ui::{Kept, KeptFrom, KeptResult, MemoryUsage, UsageByScope, UsageBySource};
use hatchling_memory::{MemoryId, MemoryItem, MemoryPrincipal, MemoryStore, Tag};

use crate::Config;

/// A memory not given to a run in this long counts as idle: 90 days.
pub const IDLE_SECS: u64 = 90 * 24 * 60 * 60;

/// The owner's memory, measured, as `manage_memory`'s `usage` answers.
pub fn usage(config: &Config) -> KeptResult {
    if config.memory.root.as_os_str().is_empty() {
        return KeptResult::Off;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let measured = crate::memory_keep::open(config)
        .map_err(|error| error.to_string())
        .and_then(|(principal, store)| measure(config, &store, &principal, now));
    match measured {
        Ok(usage) => KeptResult::Usage {
            usage: Box::new(usage),
        },
        Err(error) => {
            tracing::error!(%error, "the owner's memory couldn't be measured");
            KeptResult::Failed
        }
    }
}

/// The items that can be read, each with its scope, and the ids of the rest.
type Items = (Vec<(&'static str, MemoryItem)>, Vec<MemoryId>);

/// Every item a run recalls, by scope: what the map measures. With them, the
/// ids of those that can't be read, which it doesn't.
fn items(store: &MemoryStore, principal: &MemoryPrincipal, now: u64) -> Result<Items, String> {
    let recall: Tag = crate::memory_keep::RECALL_TAG
        .parse()
        .map_err(|_| String::from("the recall tag is invalid"))?;
    let (mut all, mut unread) = (Vec::new(), Vec::new());
    for name in ["user", "project"] {
        let scope = crate::memory_ops::bind_scope(name, principal)?;
        let (items, left_out) = store
            .recall_by_tag_with_unread(principal, &scope, &recall, now)
            .map_err(|error| error.to_string())?;
        all.extend(items.into_iter().map(|item| (name, item)));
        unread.extend(left_out);
    }
    Ok((all, unread))
}

/// The size of `n`, as the map counts: saturating, never wrapping.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn bytes(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// Where each memory came from, by its listed id, as the Memory page says.
fn sources(
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    now: u64,
) -> BTreeMap<String, KeptFrom> {
    let listed = crate::memory_keep::listed(store, principal, now);
    listed
        .map_or_else(|_| Vec::new(), |(kept, _)| kept)
        .into_iter()
        .map(|Kept { id, from, .. }| (id, from))
        .collect()
}

/// The map of the owner's memory at `now`.
fn measure(
    config: &Config,
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    now: u64,
) -> Result<MemoryUsage, String> {
    let (all, unread) = items(store, principal, now)?;
    // Those that can't be read too: when one was last given to a run is let go
    // of for any that isn't asked about, and one may be read again.
    let ids: BTreeSet<String> = all
        .iter()
        .map(|(_, item)| &item.id)
        .chain(&unread)
        .map(ToString::to_string)
        .collect();
    let recalls = crate::memory_sealed::recalls_of(config.memory.place(), &ids)
        .map_err(|error| error.to_string())?;
    let from = sources(store, principal, now);
    let mut by_source: Vec<UsageBySource> = Vec::new();
    let mut by_scope: BTreeMap<&str, UsageByScope> = BTreeMap::new();
    let mut never_recalled = 0_u32;
    let mut idle = 0_u32;
    for (name, item) in &all {
        let size = bytes(item.content.len());
        let id = item.id.as_str();
        let source = from
            .get(&format!("{name}/{id}"))
            .cloned()
            .unwrap_or(KeptFrom::NotRecorded);
        match by_source.iter_mut().find(|known| known.from == source) {
            Some(known) => {
                known.items = known.items.saturating_add(1);
                known.bytes = known.bytes.saturating_add(size);
            }
            None => by_source.push(UsageBySource {
                from: source,
                items: 1,
                bytes: size,
            }),
        }
        let recalled = recalls.get(id).map(|recalls| recalls.last_secs);
        match recalled {
            None => never_recalled = never_recalled.saturating_add(1),
            Some(last) if now.saturating_sub(last) > IDLE_SECS => idle = idle.saturating_add(1),
            Some(_) => {}
        }
        let scope = by_scope.entry(*name).or_insert_with(|| UsageByScope {
            scope: (*name).to_owned(),
            items: 0,
            bytes: 0,
            last_recalled: None,
            last_changed: None,
        });
        scope.items = scope.items.saturating_add(1);
        scope.bytes = scope.bytes.saturating_add(size);
        scope.last_recalled = scope.last_recalled.max(recalled);
        scope.last_changed = scope.last_changed.max(Some(item.updated_at_secs));
    }
    by_source.sort_by(|a, b| b.items.cmp(&a.items).then_with(|| b.bytes.cmp(&a.bytes)));
    let (shown, shown_whole) = shown(store, principal, now)?;
    let (document_bytes, document_items) = if let KeptResult::Document { text, .. } =
        crate::memory_document::document(store, principal, now)
    {
        (
            bytes(text.len()),
            count(text.lines().filter(|line| line.starts_with("- ")).count()),
        )
    } else {
        (0, 0)
    };
    Ok(MemoryUsage {
        items: count(all.len()),
        bytes: all
            .iter()
            .map(|(_, item)| bytes(item.content.len()))
            .fold(0, u64::saturating_add),
        sources: by_source,
        scopes: by_scope.into_values().collect(),
        shown,
        shown_whole,
        never_recalled,
        idle,
        document_bytes,
        document_max_bytes: bytes(crate::memory_document::MAX_SAVE_BYTES),
        document_items,
        document_max_items: count(crate::memory_document::MAX_BULLETS),
        unread: count(unread.len()),
    })
}

/// How many memories a run is shown at once, asked for nothing in
/// particular, within the broker's own recall budgets: each given whole or
/// as a line of its index (#914); and how many of them are given whole. Read from the store directly, so it isn't counted
/// as a recall.
pub(crate) fn shown(
    store: &MemoryStore,
    principal: &MemoryPrincipal,
    now: u64,
) -> Result<(u32, u32), String> {
    let recall: Tag = crate::memory_keep::RECALL_TAG
        .parse()
        .map_err(|_| String::from("the recall tag is invalid"))?;
    let scopes = ["user", "project"]
        .into_iter()
        .map(|name| crate::memory_ops::bind_scope(name, principal))
        .collect::<Result<Vec<_>, _>>()?;
    let recalled = store
        .recall_budgeted(
            principal,
            &scopes,
            &recall,
            now,
            &hatchling_memory::RecallAsk {
                query: &[],
                only: None,
                index_bytes: usize::try_from(crate::memory_ops::MAX_INDEX_BYTES).unwrap_or(0),
                full_bytes: usize::try_from(crate::memory_ops::MAX_FULL_BYTES).unwrap_or(0),
            },
        )
        .map_err(|error| error.to_string())?;
    let given: BTreeSet<&str> = recalled
        .index
        .iter()
        .map(|entry| entry.id.as_str())
        .chain(recalled.items.iter().map(|item| item.id.as_str()))
        .collect();
    Ok((count(given.len()), count(recalled.items.len())))
}

#[cfg(test)]
#[path = "memory_usage_tests.rs"]
mod tests;
