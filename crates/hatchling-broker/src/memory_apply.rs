//! The memory loop's apply (WO-058 slice 2): what its judged claims do to
//! the owner's memory, in one serial pass, and what the loop keeps of it.
//!
//! In the order the rule judged them (merges, corrections, keeps, checks):
//! - **Each target is rechecked first.** Its fingerprint must still be the
//!   snapshot's: a memory that changed since, or was retired, is skipped
//!   and counted `stale`.
//! - **A merge** keeps one duplicate's own words: the others are retired
//!   (tagged `superseded`, never removed), and the kept one's record names
//!   them (`merged`).
//! - **A correction** is kept automatically, by the loop's run, and the
//!   memory it corrects is retired.
//! - **A keep** is kept automatically, by the loop's run.
//! - **What waits** goes to the owner's Memory page, as a run's own
//!   proposal that read from outside does (WO-057).
//! - **A check** only sets the day to ask, so the owner is asked "Is this
//!   still so?" (WO-048): nothing else changes.
//!
//! Nothing is removed, and nothing outside the owner's user scope is
//! written: a project's memory is the project's.
//!
//! **When the owner chose Ask me** (WO-057), the loop changes nothing on
//! its own: each correction and keep waits on their Memory page, and a
//! merge is held, counted. A check still applies: it only asks.
//!
//! The loop's state ([`LoopState`]) is one entry in the schedule store:
//! the last exchange it read, so the next run reads only what's new, and
//! its last run's counts for the owner's report. Never text.
//!
//! **A window that keeps failing is skipped** (#799): after
//! [`MAX_FAILED_RUNS`] runs in a row whose output was refused for what the
//! same window held, the loop marks it read, and keeps when, and which
//! exchanges, for the owner's report ([`after_refused`]). A run that handed
//! nothing back, or whose cell failed, never counts: a model that's down
//! isn't the window's doing, and skipping would lose what the owner said.
//!
//! **What the state counts besides**, and never says in words: which rules
//! refused what the seat handed back, how often (#792); when it asked the
//! owner about a memory in the last day (#800); and how far through the
//! older memories it got (#798).
//!
//! **What it may not read waits** (#806): an exchange that went to another
//! model server than the loop's own ([`crate::background_reads`]) is passed
//! over, and kept in the state's `waiting` until a run may read it.

use hatchling_core::memory_loop::LoopClaim;
use hatchling_core::seat::{Handle, Refusals, Snapshot};
use hatchling_memory::{
    KeptRecord, MemoryId, MemoryItem, MemoryPrincipal, MemoryScope, MemoryStore, Rewrite, Tag,
};
use hatchling_scheduler::spent::Spent;
use hatchling_vault::{OpensStores, SealedVault};
use serde::{Deserialize, Serialize};

use crate::memory_keep::{Keeping, ProposedIn, SUPERSEDED_TAG};
use crate::memory_loop::{Given, Judged, MAX_CHECKS_PER_DAY, Verdict, Waits, fingerprint};
use crate::memory_turns::Turn;
use crate::schedule_ops::{read_json, write_json};
use crate::{Config, Error, SchedulerConfig};

/// The loop's entry in the schedule store.
const STATE: &str = "memory-loop-state";

/// How many times a merge reads its kept memory again to take out what
/// it couldn't retire, while the owner changes it meanwhile.
const UNNAME_TRIES: usize = 3;

/// What one run's apply did: counts, never text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    /// Merges applied.
    pub merged: usize,
    /// Corrections kept.
    pub corrected: usize,
    /// New memories kept.
    pub kept: usize,
    /// Memories put to the owner to confirm.
    pub asked: usize,
    /// Claims waiting for the owner on their Memory page.
    pub waiting: usize,
    /// Merges held: the owner chose to be asked, and a merge can't be.
    #[serde(default)]
    pub held: usize,
    /// Claims the rule dropped.
    pub dropped: usize,
    /// Claims skipped: a target changed since the snapshot.
    pub stale: usize,
    /// Claims that couldn't be written: the store's failure, a full queue,
    /// a target with no record, or one outside the owner's user scope.
    pub failed: usize,
    /// Those of `failed` that had no place among what waits for the owner.
    #[serde(default, skip_serializing_if = "none_of")]
    pub no_place: usize,
}

/// Whether `count` is 0, as an older state has it.
#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde gives a reference")]
const fn none_of(count: &usize) -> bool {
    *count == 0
}

/// Runs in a row whose output was refused for the window a run reads
/// first, or found no place with the owner: how many before one is skipped.
pub const MAX_FAILED_RUNS: u32 = 3;

/// The most windows skipped kept for the owner's report: the newest.
pub const MAX_SKIPPED: usize = 16;

/// Runs in a row whose output was refused for the window read after
/// `from`, the last exchange read before it, starting at `first`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failing {
    /// The last exchange read before the window: none for the first.
    pub from: Option<u64>,
    /// The window's own first exchange: none when it has none. Those the
    /// run couldn't read (#806) aren't its.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<u64>,
    /// How many runs in a row.
    pub runs: u32,
}

/// A window the loop skipped: when, and which exchanges, never what.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    /// When, Unix seconds.
    pub at: u64,
    /// The last exchange read before it: none for the first.
    pub from: Option<u64>,
    /// Its last exchange.
    pub to: u64,
}

/// What the loop keeps between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopState {
    /// The number of the last exchange it read.
    #[serde(default)]
    pub read_to: Option<u64>,
    /// The exchanges up to there it passed over, and hasn't read (#806).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<u64>,
    /// When its last run that applied ended, Unix seconds.
    #[serde(default)]
    pub last_run: Option<u64>,
    /// What that run did.
    #[serde(default)]
    pub applied: Applied,
    /// Runs in a row refused for the window it reads next (#799).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<Failing>,
    /// The windows it skipped, oldest first, at most [`MAX_SKIPPED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
    /// How far through the memories their turns got (#798): none when a run
    /// is shown all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked_to: Option<Turn>,
    /// When it put each memory to the owner, in the last day (#800).
    #[serde(default, skip_serializing_if = "Spent::is_empty")]
    pub asked: Spent,
    /// How often each rule was broken, over all its runs (#792).
    #[serde(default, skip_serializing_if = "Refusals::is_empty")]
    pub refusals: Refusals,
}

/// An exchange the loop hadn't read as a run started: its number, and
/// whether that run could read it (#806).
pub type Unread = (u64, bool);

/// `now` as [`Spent`] counts it.
fn spent_at(now: u64) -> i64 {
    i64::try_from(now).unwrap_or(i64::MAX)
}

impl LoopState {
    /// How many more memories it may put to the owner at `now` (#800).
    #[must_use]
    pub fn checks_left(&self, now: u64) -> usize {
        self.asked.left(MAX_CHECKS_PER_DAY, spent_at(now))
    }

    /// It, having put `count` memories to the owner at `now`.
    #[must_use]
    pub fn having_asked(&self, count: usize, now: u64) -> Self {
        let mut next = self.clone();
        next.asked.spend(spent_at(now), count);
        next
    }

    /// As it is for `exchanges`, all there are: from the start when their
    /// numbers start again below the last it read, as a store that was
    /// cleared does, and the newest isn't one it passed over.
    #[must_use]
    pub fn of<T>(self, exchanges: &[(u64, T)]) -> Self {
        let again = exchanges.last().is_some_and(|(newest, _)| {
            Some(*newest) < self.read_to && !self.waiting.contains(newest)
        });
        if again {
            Self {
                read_to: None,
                waiting: Vec::new(),
                ..self
            }
        } else {
            self
        }
    }

    /// The `exchanges` the loop hasn't read: those after the last it did,
    /// and those it passed over.
    #[must_use]
    pub fn unread<T>(&self, exchanges: Vec<(u64, T)>) -> Vec<(u64, T)> {
        let unread = |number| Some(number) > self.read_to || self.waiting.contains(&number);
        exchanges
            .into_iter()
            .filter(|(number, _)| unread(*number))
            .collect()
    }

    /// Its last exchange read and those passed over, after a run that read
    /// those of `unread` it could, up to `read`: none when it read none.
    #[must_use]
    pub fn having_read(&self, read: Option<u64>, unread: &[Unread]) -> (Option<u64>, Vec<u64>) {
        let Some(read) = read else {
            return (self.read_to, self.waiting.clone());
        };
        // One passed over before is older than the last read.
        let read_to = Some(read).max(self.read_to);
        let waiting = unread
            .iter()
            .filter(|(number, could)| Some(*number) <= read_to && !(*could && *number <= read))
            .map(|(number, _)| *number)
            .collect();
        (read_to, waiting)
    }
}

/// The loop's state after a refused run (#799).
///
/// The run started from `state` and read those of `unread` it could to
/// `read`, none when it read no exchange, and ended at `now`. It's counted,
/// and the window is skipped once it's been refused [`MAX_FAILED_RUNS`] runs
/// in a row. A window read from somewhere else starts the count again. One
/// with no exchange is only counted: there's nothing to skip.
#[must_use]
pub fn after_refused(
    state: &LoopState,
    read: Option<u64>,
    unread: &[Unread],
    now: u64,
) -> LoopState {
    let first = unread
        .iter()
        .find(|(_, could)| *could)
        .map(|(number, _)| *number);
    let window = (state.read_to, first);
    let runs = match state.failing {
        Some(failing) if (failing.from, failing.first) == window => failing.runs.saturating_add(1),
        _ => 1,
    };
    let mut next = state.clone();
    match read.filter(|_| runs >= MAX_FAILED_RUNS) {
        Some(to) => {
            next.skipped.push(Skipped {
                at: now,
                from: state.read_to,
                to,
            });
            let over = next.skipped.len().saturating_sub(MAX_SKIPPED);
            next.skipped.drain(..over);
            (next.read_to, next.waiting) = state.having_read(Some(to), unread);
            next.failing = None;
        }
        None => {
            next.failing = Some(Failing {
                from: state.read_to,
                first,
                runs,
            });
        }
    }
    next
}

/// The loop's state in `scheduler`'s store: the default when there's none,
/// or no store.
///
/// # Errors
///
/// Returns [`Error`] on a backend failure, or a corrupt entry.
pub fn state(scheduler: &SchedulerConfig, key: &dyn OpensStores) -> Result<LoopState, Error> {
    if !scheduler.enabled() {
        return Ok(LoopState::default());
    }
    Ok(read_json(&vault(scheduler, key)?, STATE)?.unwrap_or_default())
}

/// Keeps `state` as the loop's.
///
/// # Errors
///
/// Returns [`Error`] on a backend failure.
pub fn keep_state(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    state: &LoopState,
) -> Result<(), Error> {
    if !scheduler.enabled() {
        return Ok(());
    }
    write_json(&vault(scheduler, key)?, STATE, state)
}

fn vault<'k>(
    scheduler: &'k SchedulerConfig,
    key: &'k dyn OpensStores,
) -> Result<SealedVault<'k>, Error> {
    SealedVault::open_in(&scheduler.root, key, hatchling_vault::Store::SCHEDULES)
        .map_err(|source| Error::Vault { source })
}

/// What a run that `applied` as it did, having read to `read`, counts as
/// having read to: none when nothing.
///
/// A run that wrote nothing and had a write fail (the store or the review
/// queue couldn't be reached) is read again next run. A run that wrote
/// anything isn't: read again, it would write it twice. A stale claim
/// isn't either: what changed its target meanwhile was the owner's or a
/// chat's, which wins.
#[must_use]
pub const fn counted_read(read: Option<u64>, applied: &Applied) -> Option<u64> {
    if applied.counts() { read } else { None }
}

impl Applied {
    /// Whether what the run was given counts as looked at.
    #[must_use]
    pub const fn counts(&self) -> bool {
        self.failed == 0 || self.wrote() > 0
    }

    /// Whether nothing came of the run only because what waits for the
    /// owner has no place for more.
    #[must_use]
    pub const fn crowded_out(&self) -> bool {
        self.no_place > 0 && self.no_place == self.failed && self.wrote() == 0
    }

    /// How many claims it wrote, or put to the owner.
    #[must_use]
    pub const fn wrote(&self) -> usize {
        self.merged + self.corrected + self.kept + self.asked + self.waiting
    }
}

/// What apply writes with: the owner's store, the review queue's key, the
/// loop's run, and the time.
struct Writer<'a> {
    config: &'a Config,
    key: &'a dyn OpensStores,
    principal: MemoryPrincipal,
    store: MemoryStore,
    run: &'a str,
    now: u64,
    /// Whether the owner lets memory be kept without asking.
    automatic: bool,
}

/// Applies `judged`, what the rule made of a run's claims on `snapshot`
/// (made of `given`), as the loop's run `run` at `now`: what it did.
#[must_use]
pub fn apply(
    config: &Config,
    key: &dyn OpensStores,
    judged: &[Judged],
    snapshot: &Snapshot,
    given: &Given,
    run: &str,
    now: u64,
) -> Applied {
    let mut applied = Applied::default();
    // Each claim dropped says why in the log (#834), never its words.
    for each in judged {
        if let Verdict::Drop(reason) = each.verdict {
            tracing::info!(
                claim = claim_said(&each.claim),
                ?reason,
                "the memory loop dropped a claim"
            );
        }
    }
    let Ok((principal, store)) = crate::memory_keep::open(config) else {
        // Nothing can be written: each claim that would be is a failure.
        for each in judged {
            match each.verdict {
                Verdict::Drop(_) => applied.dropped += 1,
                Verdict::Apply | Verdict::Wait(_) => applied.failed += 1,
            }
        }
        return applied;
    };
    let writer = Writer {
        config,
        key,
        principal,
        store,
        run,
        now,
        automatic: crate::memory_mode::mode(&config.scheduler.owners())
            == crate::memory_mode::Mode::Automatic,
    };
    for each in judged {
        let did = match each.verdict {
            Verdict::Drop(_) => Did::Dropped,
            Verdict::Apply | Verdict::Wait(_) => writer.write(each, snapshot, given),
        };
        match did {
            Did::Merged => applied.merged += 1,
            Did::Corrected => applied.corrected += 1,
            Did::Kept => applied.kept += 1,
            Did::Asked => applied.asked += 1,
            Did::Waiting => applied.waiting += 1,
            Did::Held => applied.held += 1,
            Did::Dropped => applied.dropped += 1,
            Did::Stale => applied.stale += 1,
            Did::Failed => applied.failed += 1,
            Did::NoPlace => {
                applied.failed += 1;
                applied.no_place += 1;
            }
            Did::Nothing => {}
        }
    }
    applied
}

/// What one claim came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Did {
    Merged,
    Corrected,
    Kept,
    Asked,
    Waiting,
    Held,
    Dropped,
    Stale,
    Failed,
    /// Too many things already wait for the owner.
    NoPlace,
    /// Its words were kept already.
    Nothing,
}

impl Writer<'_> {
    fn write(&self, judged: &Judged, snapshot: &Snapshot, given: &Given) -> Did {
        // With Ask me, what would be kept waits for the owner too.
        let waits = matches!(judged.verdict, Verdict::Wait(_)) || !self.automatic;
        match &judged.claim {
            LoopClaim::Merge { .. } if !self.automatic => Did::Held,
            LoopClaim::Merge { memories, keep, .. } => self.merge(memories, keep, snapshot, given),
            LoopClaim::Correct { memory, .. } => {
                let target = match self.unchanged(memory, snapshot, given) {
                    Target::Unchanged(MemoryScope::User, item) => item,
                    Target::Unchanged(..) | Target::Unknown => return Did::Failed,
                    Target::Changed => return Did::Stale,
                };
                if waits {
                    self.wait(judged)
                } else {
                    // Retired only as checked here (#795).
                    self.keep(judged, Did::Corrected, Some(&target))
                }
            }
            LoopClaim::Keep { .. } => {
                if waits {
                    self.wait(judged)
                } else {
                    self.keep(judged, Did::Kept, None)
                }
            }
            LoopClaim::Check { memory, why, .. } => self.ask(memory, why, snapshot, given),
        }
    }

    /// Whether the memory `said` names is as the snapshot took it, and if
    /// so, its scope and what it holds now.
    fn unchanged(&self, said: &str, snapshot: &Snapshot, given: &Given) -> Target {
        let Ok(handle) = said.parse::<Handle>() else {
            return Target::Unknown;
        };
        let (Some((listed, _)), Some(record)) =
            (given.memories.get(&handle), snapshot.get(&handle))
        else {
            return Target::Unknown;
        };
        let Some((scope, id)) = crate::memory_keep::parse_kept_id(listed, &self.principal) else {
            return Target::Unknown;
        };
        match self.store.recall(&self.principal, &scope, &id, self.now) {
            Ok(Some(item)) if fingerprint(&item) == record.fingerprint => {
                Target::Unchanged(scope, Box::new(item))
            }
            Ok(_) => Target::Changed,
            Err(error) => {
                tracing::error!(%error, "a memory the loop would change couldn't be read");
                Target::Unknown
            }
        }
    }

    /// A merge of `memories` into `keep`: each must be unchanged and the
    /// owner's own, `keep`'s record names the rest, and they're retired.
    fn merge(&self, memories: &[String], keep: &str, snapshot: &Snapshot, given: &Given) -> Did {
        // Named and retired as one, as a correction is.
        let _correcting = crate::memory_keep::correcting();
        let mut kept = None;
        let mut rest = Vec::new();
        for said in memories {
            match self.unchanged(said, snapshot, given) {
                Target::Unchanged(MemoryScope::User, item) if said == keep => kept = Some(*item),
                Target::Unchanged(MemoryScope::User, item) => rest.push(*item),
                Target::Unchanged(..) | Target::Unknown => return Did::Failed,
                Target::Changed => return Did::Stale,
            }
        }
        let Some(kept) = kept else {
            return Did::Failed;
        };
        let Some(record) = kept.record.clone() else {
            // From before records: nothing can say what it replaced.
            return Did::Failed;
        };
        let mut merged = record.merged.clone();
        merged.extend(rest.iter().map(|item| item.id.clone()));
        let naming_all = KeptRecord { merged, ..record };
        // Each rewritten only as the snapshot took it (#795): one the owner
        // changed meanwhile is theirs, and the merge stops there.
        match self
            .store
            .rerecord(&self.principal, &MemoryScope::User, &kept, naming_all)
        {
            Ok(Rewrite::Done) => {}
            Ok(Rewrite::Changed | Rewrite::Gone) => return Did::Stale,
            Err(error) => {
                tracing::error!(%error, "a memory the loop would merge into wasn't changed");
                return Did::Failed;
            }
        }
        let mut retired = Vec::new();
        let mut failed = false;
        for item in &rest {
            match self.retire(item) {
                Ok(Rewrite::Done) => retired.push(item.id.clone()),
                Ok(Rewrite::Changed | Rewrite::Gone) => {}
                Err(error) => {
                    tracing::error!(%error, "a memory the loop merged is still recalled");
                    failed = true;
                }
            }
        }
        let rest = rest.into_iter().map(|item| item.id).collect();
        self.settled(&kept.id, rest, &retired, failed)
    }

    /// What a merge into `kept` did once `retired` of the `rest` it merged
    /// stopped being recalled, `failed` when one couldn't be: one changed or
    /// gone meanwhile stays recalled, and `kept`'s record names only those
    /// retired.
    fn settled(
        &self,
        kept: &MemoryId,
        rest: Vec<MemoryId>,
        retired: &[MemoryId],
        failed: bool,
    ) -> Did {
        if retired.len() == rest.len() {
            return Did::Merged;
        }
        let still: Vec<MemoryId> = rest
            .into_iter()
            .filter(|id| !retired.contains(id))
            .collect();
        if !self.unname(kept, &still) || failed {
            return Did::Failed;
        }
        Did::Stale
    }

    /// Takes `still`, memories still recalled, out of what `kept`'s record
    /// says it merged: as it's read now, and read again when it changed
    /// meanwhile (the owner's confirm, say), up to [`UNNAME_TRIES`] times
    /// (#795). Whether its record names none of them now, or it's gone.
    fn unname(&self, kept: &MemoryId, still: &[MemoryId]) -> bool {
        for _ in 0..UNNAME_TRIES {
            let item = match self
                .store
                .recall(&self.principal, &MemoryScope::User, kept, self.now)
            {
                Ok(Some(item)) => item,
                Ok(None) => return true,
                Err(error) => {
                    tracing::error!(%error, "a merge's record names a memory still recalled");
                    return false;
                }
            };
            let Some(record) = item.record.clone() else {
                return true;
            };
            let merged = record
                .merged
                .iter()
                .filter(|id| !still.contains(id))
                .cloned()
                .collect();
            match self.store.rerecord(
                &self.principal,
                &MemoryScope::User,
                &item,
                KeptRecord { merged, ..record },
            ) {
                Ok(Rewrite::Done | Rewrite::Gone) => return true,
                Ok(Rewrite::Changed) => {}
                Err(error) => {
                    tracing::error!(%error, "a merge's record names a memory still recalled");
                    return false;
                }
            }
        }
        tracing::error!(memory_id = %kept, "a merge's record names a memory still recalled: it kept changing");
        false
    }

    /// Stops `item` being recalled, while it's as read: it's tagged
    /// `superseded`, and the tag that says the owner approved it, from
    /// before records, stays.
    fn retire(&self, item: &MemoryItem) -> Result<Rewrite, hatchling_memory::Error> {
        let superseded = SUPERSEDED_TAG.parse::<Tag>()?;
        let tags: Vec<Tag> = std::iter::once(superseded)
            .chain(
                item.tags
                    .iter()
                    .filter(|tag| tag.as_str() == hatchling_memory::LEGACY_APPROVED_TAG)
                    .cloned(),
            )
            .collect();
        self.store
            .retag(&self.principal, &MemoryScope::User, item, &tags)
    }

    /// Keeps `judged`'s words automatically, by the loop's run: `did` when
    /// they're kept, nothing when they were already. What they correct is
    /// retired only as `as_read`, when it's given.
    fn keep(&self, judged: &Judged, did: Did, as_read: Option<&MemoryItem>) -> Did {
        let Some(proposal) = &judged.proposal else {
            return Did::Failed;
        };
        let record =
            KeptRecord::automatic(Some(crate::memory_keep::by_loop(self.run)), None, self.now);
        let now = i64::try_from(self.now).unwrap_or(i64::MAX);
        match crate::memory_keep::keep_as(self.config, proposal, record, now, as_read) {
            Ok(
                Keeping::Kept { .. }
                | Keeping::Replaced { retired: true, .. }
                | Keeping::Corrected { retired: true, .. },
            ) => did,
            // Kept, but what it corrects had changed or gone meanwhile, or
            // the memory that says it names another (#1146).
            Ok(
                Keeping::Replaced { retired: false, .. }
                | Keeping::Corrected { retired: false, .. },
            ) => Did::Stale,
            Ok(Keeping::Already) => Did::Nothing,
            Err(error) => {
                tracing::error!(%error, "a memory the loop would keep wasn't kept");
                Did::Failed
            }
        }
    }

    /// Puts `judged` to the owner on their Memory page, asked by the loop's
    /// run.
    fn wait(&self, judged: &Judged) -> Did {
        let Some(proposal) = &judged.proposal else {
            return Did::Failed;
        };
        let from = ProposedIn {
            run: Some(crate::memory_keep::by_loop(self.run)),
            chat: None,
        };
        // One citing words from before the owner's last curation, or
        // resting only on ones read late (#806), says so on its card (#868).
        let heard = if judged.verdict == Verdict::Wait(Waits::BeforeCuration) {
            crate::memory_keep::Heard::Earlier
        } else {
            crate::memory_keep::Heard::Outside
        };
        match crate::memory_keep::wait_for_review(
            self.config,
            self.key,
            proposal,
            &from,
            heard,
            false,
        ) {
            Some(hatchling_core::MemoryResult::Proposed) => Did::Waiting,
            // Said of nothing but a page with no place left.
            Some(_) => Did::NoPlace,
            None => Did::Failed,
        }
    }

    /// Asks the owner whether the memory `said` names is still so, for
    /// `why`: its day to check it is yesterday, so it's due now, and its
    /// record says the loop asked, and why (#857).
    fn ask(&self, said: &str, why: &str, snapshot: &Snapshot, given: &Given) -> Did {
        let item = match self.unchanged(said, snapshot, given) {
            Target::Unchanged(MemoryScope::User, item) => item,
            Target::Unchanged(..) | Target::Unknown => return Did::Failed,
            Target::Changed => return Did::Stale,
        };
        let Some(record) = item.record.clone() else {
            return Did::Failed;
        };
        let record = KeptRecord {
            check_by: Some(hatchling_memory::utc_day(
                self.now.saturating_sub(crate::memory_keep::DAY_SECS),
            )),
            loop_asked: Some(reason_shown(why)),
            ..record
        };
        match self
            .store
            .rerecord(&self.principal, &MemoryScope::User, &item, record)
        {
            Ok(Rewrite::Done) => Did::Asked,
            Ok(Rewrite::Changed | Rewrite::Gone) => Did::Stale,
            Err(error) => {
                tracing::error!(%error, "a memory the loop would ask about wasn't changed");
                Did::Failed
            }
        }
    }
}

/// The memory loop's reason for asking, as the owner's page shows it
/// (#857): its model's words, each run of spaces and control characters one
/// space, cut to [`crate::memory_proposal::MAX_REASON_BYTES`] at a
/// character's edge, as a reason the agent gives is held to.
fn reason_shown(why: &str) -> String {
    let said = why
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    said.char_indices()
        .take_while(|(at, c)| at + c.len_utf8() <= crate::memory_proposal::MAX_REASON_BYTES)
        .map(|(_, c)| c)
        .collect()
}

/// A claim's target, rechecked.
enum Target {
    /// As the snapshot took it, in its scope, as it is now.
    Unchanged(MemoryScope, Box<MemoryItem>),
    /// Changed or retired since.
    Changed,
    /// Not one the snapshot was made of, or it can't be read.
    Unknown,
}

/// What a claim is, as the log says it: what it does, and a keep's kind.
fn claim_said(claim: &LoopClaim) -> String {
    match claim {
        LoopClaim::Merge { .. } => String::from("merge"),
        LoopClaim::Correct { .. } => String::from("correct"),
        LoopClaim::Check { .. } => String::from("check"),
        LoopClaim::Keep { kind, .. } => format!("keep ({kind:?})"),
    }
}

#[cfg(test)]
#[path = "memory_apply_tests.rs"]
mod tests;
