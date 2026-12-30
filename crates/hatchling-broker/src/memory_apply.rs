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
//! **What it may not read waits** (#806): an exchange that went to another
//! model server than the loop's own ([`crate::background_reads`]) is passed
//! over, and kept in the state's `waiting` until a run may read it.
//!
//! **What another part of the night reads waits too** (#1458): a run reads
//! the exchanges that were clean, or those of conversations that read from
//! outside, never both, and keeps the rest as `waiting`. While there's
//! something left that it may read, the state says so (`more`), and the run
//! right after it adds its counts to its own ([`LoopState::goes_on`]).
//!
//! **What a run didn't answer for waits a night** (WO-081): an exchange it
//! was given and said nothing of is among `waiting`, and `left_out` until the
//! night is over. Then it's in `again`: read once more, and after that it
//! counts as read, whatever comes of it ([`crate::memory_answered`]).
//!
//! **A try that came to nothing is noted** (#1539), with when and why, until a
//! run applies ([`crate::memory_nothing`]).

use std::sync::{Mutex, PoisonError};

use hatchling_core::memory_loop::LoopClaim;
use hatchling_core::seat::{Handle, Snapshot};
use hatchling_core::ui::{LoopAnswers, LoopDropped, LoopLeft};
use hatchling_memory::{
    KeptRecord, MemoryId, MemoryItem, MemoryPrincipal, MemoryScope, MemoryStore, Rewrite, Tag,
};
use hatchling_vault::{OpensStores, SealedVault};
use serde::{Deserialize, Serialize};

use crate::memory_keep::{Keeping, ProposedIn, Retired, SUPERSEDED_TAG};
use crate::memory_loop::{Dropped, Given, Judged, QUIET_SECS, Verdict, Waits, fingerprint};
use crate::memory_nothing::Nothing;
use crate::schedule_ops::{read_json, write_json};
use crate::{Config, Error, SchedulerConfig};

/// The loop's entry in the schedule store.
pub(crate) const STATE: &str = "memory-loop-state";

/// How many times a merge reads its kept memory again to take out what
/// it couldn't retire, while the owner changes it meanwhile.
const UNNAME_TRIES: usize = 3;

/// What one run's apply did, or a run's and those it followed: counts, never
/// text.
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
    /// Why, for the owner's report (#1458). None of an earlier version's.
    #[serde(default, skip_serializing_if = "LoopDropped::is_none")]
    pub reasons: LoopDropped,
    /// What it made of each message (WO-081). None of an earlier version's.
    #[serde(default, skip_serializing_if = "LoopAnswers::is_none")]
    pub answers: LoopAnswers,
    /// Claims skipped: a target changed since the snapshot.
    pub stale: usize,
    /// Claims that couldn't be written: the store's failure, a full queue,
    /// a target with no record, or one outside the owner's user scope.
    pub failed: usize,
}

/// Runs in a row whose output was refused for the window a run reads
/// first: how many before one is skipped.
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
    /// What that run did, and the runs it followed.
    #[serde(default)]
    pub applied: Applied,
    /// Whether that run left something it may read (#1458): the clock runs
    /// it again right after.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// Runs in a row refused for the window it reads next (#799).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failing: Option<Failing>,
    /// The windows it skipped, oldest first, at most [`MAX_SKIPPED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
    /// The damaged record of the agent's ideas set aside, until it has read
    /// past it (#1458).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost: Option<Lost>,
    /// Those of `waiting` that a run of this night didn't answer for (WO-081):
    /// not read again before the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<u64>,
    /// Those of `waiting` that one of an earlier night didn't: read once more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub again: Vec<u64>,
    /// The first exchange that was new as this night began (WO-081): a wish
    /// from before it was passed over then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub night_from: Option<u64>,
    /// What that run left out, and those it followed (WO-081): when it was
    /// said and why, never what it says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<LoopLeft>,
    /// Its last try, when that came to nothing (#1539): when and why, never
    /// what it read or wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nothing: Option<Nothing>,
}

/// A damaged record of the agent's ideas, set aside (#1458): what only it
/// held can't be told from the owner's own words in what was said before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lost {
    /// When it was set aside: seconds, and nanoseconds past them.
    pub when: (i64, i64),
    /// The newest exchange there was as the loop first saw it: any said
    /// before it was set aside is that one or an older one.
    pub to: u64,
}

/// An exchange the loop hadn't read as a run started: its number, and
/// whether that run could read it: not one for another model server
/// (#806), nor one the night's other part reads (#1458).
pub type Unread = (u64, bool);

impl LoopState {
    /// As it is for a store that gave `last` as its last number: from the
    /// start when that's below the last it read, as in a store that was
    /// cleared. Not the newest there is: one the owner deleted, or that was
    /// let go, isn't there any more (WO-081).
    #[must_use]
    pub fn of(self, last: Option<u64>) -> Self {
        if last.is_some_and(|last| Some(last) < self.read_to) {
            Self {
                read_to: None,
                waiting: Vec::new(),
                left_out: Vec::new(),
                again: Vec::new(),
                night_from: None,
                // Of the numbers there were before.
                failing: None,
                ..self
            }
        } else {
            self
        }
    }

    /// As it is with a damaged record of ideas set aside at `lost`, none when
    /// there's none, and `newest` the last number the store gave: no exchange
    /// there is has a higher one. One it hasn't seen before may be from after
    /// any of those.
    #[must_use]
    pub fn beside(self, lost: Option<(i64, i64)>, newest: Option<u64>) -> Self {
        let lost = lost.map(|when| match self.lost {
            Some(seen) if seen.when == when => seen,
            _ => Lost {
                when,
                to: newest.or(self.read_to).unwrap_or_default(),
            },
        });
        Self { lost, ..self }
    }

    /// The `exchanges` the loop hasn't read: those after the last it did,
    /// and those it passed over.
    #[must_use]
    pub fn unread<T>(&self, exchanges: Vec<(u64, T)>) -> Vec<(u64, T)> {
        exchanges
            .into_iter()
            .filter(|(number, _)| self.hasnt_read(*number))
            .collect()
    }

    /// Whether exchange `number` is one it hasn't read.
    #[must_use]
    pub fn hasnt_read(&self, number: u64) -> bool {
        Some(number) > self.read_to || self.waiting.contains(&number)
    }

    /// As it is for a run that starts at `now`: with a new night, those left
    /// out in the last are read once more (WO-081).
    #[must_use]
    pub fn tonight(mut self, now: u64) -> Self {
        if !self.goes_on(now) {
            self.again.append(&mut self.left_out);
            self.night_from = Some(self.read_to.map_or(0, |to| to.saturating_add(1)));
        }
        self
    }

    /// Whether a run at `now` goes on with its last one's night (#1458): that
    /// one left something, and ended less than [`QUIET_SECS`] ago, when no
    /// chat of the owner's can have come between them and gone quiet.
    #[must_use]
    pub fn goes_on(&self, now: u64) -> bool {
        self.more
            && self.last_run.is_some_and(|last| {
                i64::try_from(now.saturating_sub(last)).is_ok_and(|since| since < QUIET_SECS)
            })
    }

    /// As it is after a run that read those of `unread` it could, up to
    /// `read`, none when it's to be read again, and `applied` as it did at
    /// `now`. `next` are those it may read, but left for the night's other
    /// part (#1458), and `made` what became of each message (WO-081).
    ///
    /// A run that read nothing says there's nothing `more`: right after it,
    /// another would find what it found.
    #[must_use]
    pub fn after(
        &self,
        read: Option<u64>,
        unread: &[Unread],
        next: &[u64],
        (applied, made): (Applied, &crate::memory_answered::Made),
        now: u64,
    ) -> Self {
        // Read again whole when it read nothing: then none was passed over.
        let missed: &[u64] = if read.is_some() { &made.missed } else { &[] };
        let answered: Vec<Unread> = unread
            .iter()
            .map(|(number, could)| (*number, *could && !missed.contains(number)))
            .collect();
        let (read_to, waiting) = self.having_read(read, &answered);
        let still = |numbers: &[u64]| -> Vec<u64> {
            let mut still = numbers.to_vec();
            still.retain(|number| waiting.contains(number));
            still
        };
        let left_out = still(&[self.left_out.as_slice(), missed].concat());
        let again = still(&self.again);
        let goes_on = self.goes_on(now);
        let mut left = if goes_on {
            self.left.clone()
        } else {
            Vec::new()
        };
        left.extend(made.left.iter().cloned());
        let over = left.len().saturating_sub(crate::memory_answered::MAX_LEFT);
        left.drain(..over);
        let mut after = Self {
            read_to,
            waiting,
            last_run: Some(now),
            applied: if goes_on {
                self.applied.and(applied)
            } else {
                applied
            },
            more: false,
            failing: self.failing_beside(unread),
            skipped: self.skipped.clone(),
            lost: self.lost,
            left_out,
            again,
            night_from: self.night_from,
            left,
            nothing: None,
        };
        after.more = read.is_some() && after.leaves(&answered, next);
        after
    }

    /// The runs refused in a row, after one that read those of `unread` it could
    /// and whose output was taken: those for that window are over, and those for
    /// the other part's are still counted (#799).
    #[must_use]
    pub fn failing_beside(&self, unread: &[Unread]) -> Option<Failing> {
        self.failing.filter(|failing| {
            failing
                .first
                .is_some_and(|first| !unread.contains(&(first, true)))
        })
    }

    /// Whether it hasn't read all of `unread` that the run could, and `next`.
    #[must_use]
    pub fn leaves(&self, unread: &[Unread], next: &[u64]) -> bool {
        unread
            .iter()
            .filter(|(_, could)| *could)
            .map(|(number, _)| number)
            .chain(next)
            .any(|number| self.hasnt_read(*number))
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
/// in a row. A window that starts at another exchange starts the count again.
/// One with no exchange is only counted: there's nothing to skip.
///
/// Once skipped, whether there's `more` to read, `next` among it, is said as
/// after any run ([`LoopState::after`]). A window that wasn't isn't followed:
/// it would be read again at once.
#[must_use]
pub fn after_refused(
    state: &LoopState,
    read: Option<u64>,
    unread: &[Unread],
    next: &[u64],
    now: u64,
) -> LoopState {
    let first = unread
        .iter()
        .find(|(_, could)| *could)
        .map(|(number, _)| *number);
    // Its first exchange says which window it is: the other part of a night
    // may have been read past it since (#1458).
    let same = |failing: &Failing| {
        failing.first == first && (first.is_some() || failing.from == state.read_to)
    };
    let runs = match state.failing {
        Some(failing) if same(&failing) => failing.runs.saturating_add(1),
        _ => 1,
    };
    let left = next;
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
            next.again.retain(|number| next.waiting.contains(number));
            next.failing = None;
            next.more = next.leaves(unread, left);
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

/// One change of the loop's state at a time, within this broker: a run's end,
/// and that the owner was told (#1539).
static CHANGES: Mutex<()> = Mutex::new(());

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
    let _one = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
    write_state(scheduler, key, state)
}

fn write_state(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    state: &LoopState,
) -> Result<(), Error> {
    if !scheduler.enabled() {
        return Ok(());
    }
    write_json(&vault(scheduler, key)?, STATE, state)
}

/// Has `change` made to the loop's state as it's kept, and keeps that when it
/// says it changed it, with nothing else written between: the state then. A
/// corrupt entry starts over, as it does for a run.
///
/// # Errors
///
/// Returns [`Error`] on a backend failure: then nothing was changed.
pub(crate) fn change_state(
    scheduler: &SchedulerConfig,
    key: &dyn OpensStores,
    change: impl FnOnce(&mut LoopState) -> bool,
) -> Result<LoopState, Error> {
    let _one = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut kept = match state(scheduler, key) {
        Err(Error::ScheduleStore { reason }) => {
            tracing::warn!(%reason, "the memory loop's state was corrupt: it starts over");
            LoopState::default()
        }
        read => read?,
    };
    if change(&mut kept) {
        write_state(scheduler, key, &kept)?;
    }
    Ok(kept)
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
    if applied.came_to_nothing() {
        return None;
    }
    read
}

impl Applied {
    /// How many claims it wrote, or put to the owner.
    #[must_use]
    pub const fn wrote(&self) -> usize {
        self.merged + self.corrected + self.kept + self.asked + self.waiting
    }

    /// Whether it wrote nothing though it had something to write, as each
    /// write failed.
    #[must_use]
    pub const fn came_to_nothing(&self) -> bool {
        self.failed > 0 && self.wrote() == 0
    }

    /// What it did and what `more` did, together.
    #[must_use]
    pub const fn and(self, more: Self) -> Self {
        let (a, b) = (self.reasons, more.reasons);
        let (c, d) = (self.answers, more.answers);
        Self {
            merged: self.merged + more.merged,
            corrected: self.corrected + more.corrected,
            kept: self.kept + more.kept,
            asked: self.asked + more.asked,
            waiting: self.waiting + more.waiting,
            held: self.held + more.held,
            dropped: self.dropped + more.dropped,
            reasons: LoopDropped {
                not_theirs: a.not_theirs.saturating_add(b.not_theirs),
                unsaid: a.unsaid.saturating_add(b.unsaid),
                known: a.known.saturating_add(b.known),
                refused: a.refused.saturating_add(b.refused),
                secret: a.secret.saturating_add(b.secret),
                unfit: a.unfit.saturating_add(b.unfit),
                tidying: a.tidying.saturating_add(b.tidying),
            },
            answers: LoopAnswers {
                found: c.found.saturating_add(d.found),
                already_kept: c.already_kept.saturating_add(d.already_kept),
                only_that_day: c.only_that_day.saturating_add(d.only_that_day),
                guess: c.guess.saturating_add(d.guess),
                not_theirs: c.not_theirs.saturating_add(d.not_theirs),
                nothing: c.nothing.saturating_add(d.nothing),
                again: c.again.saturating_add(d.again),
                unanswered: c.unanswered.saturating_add(d.unanswered),
                pasted: c.pasted.saturating_add(d.pasted),
            },
            stale: self.stale + more.stale,
            failed: self.failed + more.failed,
        }
    }

    /// Counts `claim`, dropped for `reason`. A merge is a tidying, whatever
    /// it was dropped for.
    const fn drop_for(&mut self, claim: &LoopClaim, reason: Dropped) {
        self.dropped += 1;
        let why = &mut self.reasons;
        let count = match reason {
            _ if matches!(claim, LoopClaim::Merge { .. }) => &mut why.tidying,
            Dropped::OutsideOnly | Dropped::NotTheOwners => &mut why.not_theirs,
            Dropped::Unsupported => &mut why.unsaid,
            Dropped::AlreadyKept | Dropped::SaidTwice => &mut why.known,
            Dropped::Refused => &mut why.refused,
            Dropped::Secret => &mut why.secret,
            Dropped::Unfit => &mut why.unfit,
            // Each is a tidying it may not do, as the page says it.
            Dropped::DifferentKinds
            | Dropped::Unknown
            | Dropped::LosesWords
            | Dropped::TooMany
            | Dropped::LeftForClean => &mut why.tidying,
        };
        *count = count.saturating_add(1);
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
    // Each claim dropped is counted by why, and says it in the log (#834),
    // never its words.
    for each in judged {
        if let Verdict::Drop(reason) = each.verdict {
            applied.drop_for(&each.claim, reason);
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
            if !matches!(each.verdict, Verdict::Drop(_)) {
                applied.failed += 1;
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
            Verdict::Drop(why) => {
                if why == Dropped::AlreadyKept {
                    writer.asked_for(each);
                }
                Did::Nothing
            }
            Verdict::Apply | Verdict::Wait(_) => writer.write(each, snapshot, given),
        };
        match did {
            Did::Merged => applied.merged += 1,
            Did::Corrected => applied.corrected += 1,
            Did::Kept => applied.kept += 1,
            Did::Asked => applied.asked += 1,
            Did::Waiting => applied.waiting += 1,
            Did::Held => applied.held += 1,
            Did::Stale => applied.stale += 1,
            Did::Failed => applied.failed += 1,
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
    Stale,
    Failed,
    /// Its words were kept already, or it was dropped.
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
                    // A project's isn't the loop's to retire, nor would the
                    // owner's yes retire it. What they said is read again:
                    // passed over, it would be kept nowhere.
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
                    // What a wish may take the place of, as the run read it.
                    let older = judged
                        .stead
                        .as_ref()
                        .and_then(|older| given.memories.get(older).map(|(_, item)| item));
                    self.keep(judged, Did::Kept, older)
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
                Target::Unknown => return Did::Failed,
                Target::Unchanged(..) | Target::Changed => return Did::Stale,
            }
        }
        let Some(kept) = kept else {
            return Did::Failed;
        };
        let Some(record) = kept.record.clone() else {
            // From before records: nothing can say what it replaced. It has none
            // however often it's read, so that's no write that failed.
            return Did::Stale;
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

    /// Takes what waits for the owner's yes, and that `judged` says, off their
    /// Memory page: that's kept.
    fn asked_for(&self, judged: &Judged) {
        // What's dropped beside a wish may say more than what's kept.
        let (LoopClaim::Keep { words, .. }, Some(_)) = (&judged.claim, judged.said_at) else {
            return;
        };
        let kept = crate::memory_keep::NowKept {
            content: words,
            guides: true,
            its_run: judged.its_run.as_ref(),
        };
        crate::memory_keep::no_longer_waits(self.config, self.key, &kept);
    }

    /// Keeps `judged`'s words automatically, by the loop's run: `did` when
    /// they're kept, nothing when they were already. What they correct is
    /// retired only as `as_read`, when it's given.
    fn keep(&self, judged: &Judged, did: Did, as_read: Option<&MemoryItem>) -> Did {
        let Some(proposal) = &judged.proposal else {
            return Did::Failed;
        };
        let run = Some(crate::memory_keep::by_loop(self.run));
        let now = i64::try_from(self.now).unwrap_or(i64::MAX);
        let kept = if let Some(said_at) = judged.said_at {
            let Some(shared) = crate::memory_wish::Shared::of(self.config) else {
                tracing::error!("a lasting wish isn't kept in a side chat's own memory");
                return Did::Failed;
            };
            let mut record = KeptRecord::wish(run, said_at, self.now);
            let its_run = judged.its_run.as_ref();
            record.reworded = its_run.and_then(|run| run.reworded.clone());
            record.in_call = judged.in_call;
            crate::memory_wish::keep(shared, proposal, record, now, as_read)
        } else {
            let mut record = KeptRecord::automatic(run, None, self.now);
            record.in_call = judged.in_call;
            crate::memory_keep::keep_as(self.config, proposal, record, now, as_read)
        };
        if kept.is_ok() {
            let kept = crate::memory_keep::NowKept {
                content: &proposal.content,
                guides: proposal.kind == hatchling_memory::MemoryKind::Guidance,
                its_run: judged.its_run.as_ref(),
            };
            crate::memory_keep::no_longer_waits(self.config, self.key, &kept);
        }
        match kept {
            Ok(
                Keeping::Kept { .. }
                | Keeping::Replaced {
                    retired: Retired::Yes,
                    ..
                }
                | Keeping::Corrected {
                    retired: Retired::Yes,
                    ..
                },
            ) => did,
            // Kept, but what it corrects had changed or gone meanwhile, or
            // the memory that says it names another (#1146).
            Ok(
                Keeping::Replaced {
                    retired: Retired::No | Retired::Failed,
                    ..
                }
                | Keeping::Corrected {
                    retired: Retired::No | Retired::Failed,
                    ..
                },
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
        // So does one that waits because the agent's ideas can't be read, or
        // because its words may be somebody else's (WO-081).
        let heard = match judged.verdict {
            Verdict::Wait(Waits::BeforeCuration) => crate::memory_keep::Heard::Earlier,
            Verdict::Wait(Waits::IdeasUnread) => crate::memory_keep::Heard::IdeasUnread,
            Verdict::Wait(Waits::ReadFromOutside) => crate::memory_keep::Heard::MaybeAnothers,
            Verdict::Wait(Waits::Dated) => crate::memory_keep::Heard::Dated,
            Verdict::Wait(Waits::AgainstGuidance) => crate::memory_keep::Heard::Against,
            Verdict::Wait(Waits::MaybeTurned) => crate::memory_keep::Heard::Turned,
            Verdict::Wait(Waits::MaybeOpposite) => crate::memory_keep::Heard::Opposite,
            Verdict::Apply | Verdict::Wait(_) | Verdict::Drop(_) => {
                crate::memory_keep::Heard::Outside
            }
        };
        let said_at = judged.said_at.filter(|at| *at > 0);
        match crate::memory_keep::wait_for_review_said(
            (self.config, self.key),
            proposal,
            &from,
            (heard, said_at, judged.opposite),
            false,
            // The night asked about each before it judged them.
            &|| None,
        ) {
            Some(hatchling_core::MemoryResult::Proposed) => Did::Waiting,
            _ => Did::Failed,
        }
    }

    /// Asks the owner whether the memory `said` names is still so, for
    /// `why`: its day to check it is yesterday, so it's due now, and its
    /// record says the loop asked, and why (#857).
    fn ask(&self, said: &str, why: &str, snapshot: &Snapshot, given: &Given) -> Did {
        let item = match self.unchanged(said, snapshot, given) {
            Target::Unchanged(MemoryScope::User, item) => item,
            Target::Unknown => return Did::Failed,
            Target::Unchanged(..) | Target::Changed => return Did::Stale,
        };
        let Some(record) = item.record.clone() else {
            // From before records, as for a merge.
            return Did::Stale;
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
pub(crate) fn reason_shown(why: &str) -> String {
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
pub(crate) mod tests;
