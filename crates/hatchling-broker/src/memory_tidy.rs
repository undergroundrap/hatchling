//! The memory tidy (WO-062 slice 3): when the owner's memory outgrows what
//! a run can be shown, the memory loop proposes one card of memories they
//! might forget, each kept or forgotten by them alone.
//!
//! - **Proposed, never done.** The loop only puts the card on the Memory
//!   page's review. A memory is forgotten only by the owner's choice on it, applied
//!   as the Memory page's Forget is: removed, and its words refused after.
//! - **From the broker's own record.** "Unused" is from when the broker
//!   gave a memory to a run ([`crate::memory_sealed::Recalls`]), never what
//!   a run said, and never older than that record; "out of date" is a
//!   memory past its check day; a duplicate is one the loop found and had no
//!   room left to merge, the memory it would keep left off the card.
//! - **Only what the card named, as it was.** A memory that changed after
//!   the card was made, or is already gone, isn't forgotten.
//! - **One card at a time,** at most [`MAX_CANDIDATES`] memories, and one
//!   the owner kept is never proposed again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use hatchling_core::ui::{
    KeptOp, KeptResult, ReviewKind, ReviewResult, ReviewState, TidyCandidate, TidyChoice, TidyWhy,
};
use hatchling_memory::MemoryItem;
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use crate::Config;

/// The most memories one card proposes.
pub const MAX_CANDIDATES: usize = 20;

/// A card is proposed only once the memory holds more than this many times
/// what a run is shown at once.
pub const OUTGROWN: u32 = 3;

/// The most of a memory's words a card shows.
const MAX_WORDS_BYTES: usize = 280;

/// Held across a whole decision, so two at once can't both pass the
/// waiting check: the second finds the card decided.
static DECIDING: Mutex<()> = Mutex::new(());

/// The duplicates a loop's run found and had no room to merge, by listed
/// id.
///
/// The `copies` a card may propose, and the memories each merge would keep,
/// which a card never does, so ticking all of it can't lose the fact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Duplicates {
    /// The memories merged away.
    pub copies: Vec<String>,
    /// The memories the merges would keep.
    pub kept: Vec<String>,
}

/// What deciding a card needs beyond what it shows: each memory as it was
/// when the card was made.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct Detail {
    fingerprints: Vec<String>,
}

/// `words`, cut at a character's end past [`MAX_WORDS_BYTES`].
fn shown_words(words: &str) -> String {
    if words.len() <= MAX_WORDS_BYTES {
        return words.to_owned();
    }
    let mut end = MAX_WORDS_BYTES;
    while !words.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", words.get(..end).unwrap_or_default())
}

/// Why `item` might be forgotten at `now`, if it might: past its check day;
/// or not given to a run in 90 days, `last_used` the last time it was. One
/// never given counts from when it was kept, or from `since`, when the
/// broker began its record, if later: before that, nothing is known.
fn why(item: &MemoryItem, last_used: Option<u64>, since: Option<u64>, now: u64) -> Option<TidyWhy> {
    if let Some(check_by) = item
        .record
        .as_ref()
        .and_then(|record| record.check_by.clone())
    {
        if crate::memory_keep::is_due(&check_by, now) {
            return Some(TidyWhy::Due { check_by });
        }
    }
    let unused_from = last_used.or_else(|| since.map(|since| since.max(item.created_at_secs)))?;
    (now.saturating_sub(unused_from) > crate::memory_usage::IDLE_SECS)
        .then_some(TidyWhy::Unused { last_used })
}

/// What the broker knows of how memories were used: each one's `recalls`,
/// and `since`, when it began recording them.
struct Used<'a> {
    recalls: &'a BTreeMap<String, crate::memory_sealed::Recalls>,
    since: Option<u64>,
}

/// The memories a card would propose at `now`, from `recalled` (each by its
/// listed id), `duplicates` the loop found, what the broker knows of their
/// `used`, and leaving out what the owner `kept`: duplicates first, then
/// those past their check day, then the longest unused, at most
/// [`MAX_CANDIDATES`]. A memory a merge would keep is never on it.
fn candidates(
    recalled: &[(String, MemoryItem)],
    duplicates: &Duplicates,
    used: &Used<'_>,
    kept: &BTreeSet<String>,
    now: u64,
) -> Vec<(TidyCandidate, String)> {
    let mut chosen: Vec<(u8, u64, TidyCandidate, String)> = Vec::new();
    for (listed, item) in recalled {
        if kept.contains(listed) || duplicates.kept.contains(listed) {
            continue;
        }
        let last_used = used
            .recalls
            .get(item.id.as_str())
            .map(|recalls| recalls.last_secs);
        let (rank, why) = if duplicates.copies.contains(listed) {
            (0, TidyWhy::Duplicate)
        } else {
            match why(item, last_used, used.since, now) {
                Some(why @ TidyWhy::Due { .. }) => (1, why),
                Some(why) => (2, why),
                None => continue,
            }
        };
        chosen.push((
            rank,
            last_used.unwrap_or(item.created_at_secs),
            TidyCandidate {
                memory: listed.clone(),
                words: shown_words(&item.content),
                why,
                choice: None,
            },
            crate::memory_loop::fingerprint(item),
        ));
    }
    chosen.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then_with(|| a.2.memory.cmp(&b.2.memory))
    });
    chosen
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|(_, _, candidate, fingerprint)| (candidate, fingerprint))
        .collect()
}

/// The memories a loop's run found to be duplicates and had no room left
/// to merge, by listed id.
///
/// Of each merge it dropped as one too many: all but the one it would keep,
/// and that one apart. A memory one merge keeps is never a copy, even if
/// another would merge it away.
#[must_use]
pub fn duplicates(
    judged: &[crate::memory_loop::Judged],
    given: &crate::memory_loop::Given,
) -> Duplicates {
    let listed = |memory: &String| {
        memory
            .parse::<hatchling_core::seat::Handle>()
            .ok()
            .and_then(|handle| given.memories.get(&handle))
            .map(|(listed, _)| listed.clone())
    };
    let mut found = Duplicates::default();
    for judged in judged {
        let too_many = matches!(
            judged.verdict,
            crate::memory_loop::Verdict::Drop(crate::memory_loop::Dropped::TooMany)
        );
        if let (true, hatchling_core::memory_loop::LoopClaim::Merge { memories, keep, .. }) =
            (too_many, &judged.claim)
        {
            // The one it keeps is set apart below, never a copy.
            for memory in memories {
                found.copies.extend(listed(memory));
            }
            found.kept.extend(listed(keep));
        }
    }
    let kept = found.kept.clone();
    found.copies.retain(|copy| !kept.contains(copy));
    found
}

/// Proposes a card of memories the owner might forget: its id, if queued.
///
/// After the memory loop's run at `now`, which found `duplicates` it had no
/// room to merge: only once the memory has outgrown what a run is shown,
/// only when no card waits already and the loop's own still have a place
/// (#800), and only with something to propose.
pub fn propose(
    config: &Config,
    key: &dyn OpensStores,
    duplicates: &Duplicates,
    now: u64,
) -> Option<String> {
    match proposed(config, key, duplicates, now) {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(%error, "the memory tidy wasn't proposed");
            None
        }
    }
}

fn proposed(
    config: &Config,
    key: &dyn OpensStores,
    duplicates: &Duplicates,
    now: u64,
) -> Result<Option<String>, String> {
    let owners = config.scheduler.owners();
    let items = crate::review_queue::list(&owners, key).map_err(|error| error.to_string())?;
    let waiting = items
        .iter()
        .any(|item| item.kind == ReviewKind::Tidy && item.state == ReviewState::Waiting);
    if waiting || !crate::memory_keep::loop_has_a_place(&items) {
        return Ok(None);
    }
    let (principal, store) = crate::memory_keep::open(config).map_err(|error| error.to_string())?;
    let recalled = crate::memory_keep::recalled(config, now)?;
    let (shown, _) = crate::memory_usage::shown(&store, &principal, now)?;
    let items = u32::try_from(recalled.len()).unwrap_or(u32::MAX);
    if !outgrown(items, shown) {
        return Ok(None);
    }
    card(config, key, &recalled, (items, shown), duplicates, now)
}

/// Whether a memory of `items` has outgrown what a run is shown, `shown`.
const fn outgrown(items: u32, shown: u32) -> bool {
    items > shown.saturating_mul(OUTGROWN)
}

/// Proposes the card of what in `recalled` might be forgotten at `now`,
/// saying the memory holds `items` and a run is shown `shown`: its id, if
/// queued; none with nothing to propose.
fn card(
    config: &Config,
    key: &dyn OpensStores,
    recalled: &[(String, MemoryItem)],
    (items, shown): (u32, u32),
    duplicates: &Duplicates,
    now: u64,
) -> Result<Option<String>, String> {
    let owners = config.scheduler.owners();
    let ids: BTreeSet<String> = recalled
        .iter()
        .map(|(_, item)| item.id.as_str().to_owned())
        .collect();
    let recalls = crate::memory_sealed::recalls_of(&config.memory.root, &ids)
        .map_err(|error| error.to_string())?;
    let since = crate::memory_sealed::recording_since(&config.memory.root)
        .map_err(|error| error.to_string())?;
    let kept = crate::review_queue::tidy_kept(&owners, key).map_err(|error| error.to_string())?;
    let used = Used {
        recalls: &recalls,
        since,
    };
    let mut chosen = candidates(recalled, duplicates, &used, &kept, now);
    // A card whose words escape past what one sealed entry holds is made
    // again with one memory fewer, so one odd memory can't stop every tidy.
    while !chosen.is_empty() {
        match queued(config, key, (items, shown), chosen.clone(), now)? {
            crate::review_queue::Proposed::Queued(id) => return Ok(Some(id)),
            crate::review_queue::Proposed::Full => return Ok(None),
            crate::review_queue::Proposed::Refused(_) => {
                chosen.pop();
            }
        }
    }
    Ok(None)
}

/// Queues the card of `chosen` at `now`, saying the memory holds `items`
/// and a run is shown `shown`: as the queue answers.
fn queued(
    config: &Config,
    key: &dyn OpensStores,
    (items, shown): (u32, u32),
    chosen: Vec<(TidyCandidate, String)>,
    now: u64,
) -> Result<crate::review_queue::Proposed, String> {
    let owners = config.scheduler.owners();
    let (candidates, fingerprints): (Vec<_>, Vec<_>) = chosen.into_iter().unzip();
    let change = format!(
        "Forget {} {} you may not need",
        candidates.len(),
        if candidates.len() == 1 {
            "memory"
        } else {
            "memories"
        }
    );
    let why = format!(
        "Your memory holds {items}, and a run is shown {shown} at once, so a memory that matters can be crowded out. These look unused, out of date, or duplicated."
    );
    let evidence: Vec<String> = candidates
        .iter()
        .take(crate::review_queue::MAX_EVIDENCE)
        .map(|candidate| format!("memory:{}", candidate.memory))
        .collect();
    let detail =
        serde_json::to_value(Detail { fingerprints }).map_err(|error| error.to_string())?;
    let at = Timestamp::from_second(i64::try_from(now).unwrap_or(i64::MAX))
        .map_err(|error| error.to_string())?;
    let proposal = crate::review_queue::Proposal {
        proposed_by: "memory",
        kind: ReviewKind::Tidy,
        target: None,
        change: &change,
        why: &why,
        evidence: &evidence,
    };
    crate::review_queue::propose_tidy(&owners, key, &proposal, candidates, &detail, at)
        .map_err(|error| error.to_string())
}

/// Decides the waiting tidy `id` at `now`: forgets the memories at the
/// places in `forget`, each only if it's as the card showed it, and keeps
/// the rest, never to be proposed again.
pub fn decide(
    config: &Config,
    key: &dyn OpensStores,
    id: &str,
    forget: &[u32],
    now: Timestamp,
) -> ReviewResult {
    decided(config, key, id, forget, now).unwrap_or_else(|error| {
        tracing::warn!(%error, "a memory tidy couldn't be decided");
        ReviewResult::Failed
    })
}

fn decided(
    config: &Config,
    key: &dyn OpensStores,
    id: &str,
    forget: &[u32],
    now: Timestamp,
) -> Result<ReviewResult, String> {
    let _deciding = DECIDING.lock().unwrap_or_else(PoisonError::into_inner);
    let owners = config.scheduler.owners();
    let items = crate::review_queue::list(&owners, key).map_err(|error| error.to_string())?;
    let Some(item) = items.into_iter().find(|item| item.item_id == id) else {
        return Ok(ReviewResult::NotFound);
    };
    if item.state != ReviewState::Waiting {
        return Ok(ReviewResult::NotWaiting { state: item.state });
    }
    let places: BTreeSet<u32> = forget.iter().copied().collect();
    let fits = places.len() == forget.len()
        && places
            .iter()
            .all(|place| usize::try_from(*place).is_ok_and(|at| at < item.candidates.len()));
    if item.kind != ReviewKind::Tidy || !fits {
        return Ok(ReviewResult::BadChoice);
    }
    let detail: Detail = crate::review_queue::detail(&owners, key, id)
        .map_err(|error| error.to_string())?
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let unix = u64::try_from(now.as_second()).unwrap_or(0);
    let current: BTreeMap<String, String> = crate::memory_keep::recalled(config, unix)?
        .into_iter()
        .map(|(listed, item)| (listed, crate::memory_loop::fingerprint(&item)))
        .collect();
    let mut choices = Vec::with_capacity(item.candidates.len());
    for (at, candidate) in item.candidates.iter().enumerate() {
        let place = u32::try_from(at).unwrap_or(u32::MAX);
        if !places.contains(&place) {
            choices.push(TidyChoice::Kept);
            continue;
        }
        let as_shown = detail.fingerprints.get(at);
        let unchanged = as_shown.is_some() && current.get(&candidate.memory) == as_shown;
        let forgotten = unchanged
            && crate::memory_loop_report::handle(
                config,
                key,
                &KeptOp::Forget {
                    id: candidate.memory.clone(),
                },
            ) == KeptResult::Forgotten;
        choices.push(if forgotten {
            TidyChoice::Forgotten
        } else {
            TidyChoice::Changed
        });
    }
    let exists: BTreeSet<String> = current.into_keys().collect();
    crate::review_queue::record_tidy(&owners, key, id, &choices, &exists, now)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "memory_tidy_tests.rs"]
mod tests;
