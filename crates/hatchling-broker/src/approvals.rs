//! The owner's approvals (WO-027): frozen actions waiting for the owner's
//! decision, and the record of what became of each.
//!
//! A cell can propose an action that needs the owner's yes. The broker
//! freezes it first ([`hatchling_core::action`]): the record of everything
//! its effect depends on, and that record's digest. The ledger holds the
//! request to approve it, and moves it through these states only:
//!
//! ```text
//! pending -> approved -> started -> succeeded | failed | outcome_unknown
//!    \-> denied | expired | withdrawn (before it starts)
//! ```
//!
//! - **Only the owner decides** ([`Approvals::decide`]), by the request's
//!   id, its revision and the action's digest, all as shown. No session op
//!   reaches it.
//! - **Only the broker runs the action** ([`Approvals::claim`]): the claim
//!   from approved to started is atomic, so two clicks or two workers give
//!   one execution, and it is the stored action that runs. A claim dropped
//!   before its outcome is recorded leaves the request `outcome_unknown`,
//!   never to be run again: whether its effect happened isn't known.
//! - **Asking is bounded.** At most [`MAX_PENDING`] requests wait, one per
//!   task, each for as long as its proposal says ([`DECIDE_SECS`] while a
//!   session waits on the answer, [`UNWAITED_DECIDE_SECS`] when nothing
//!   does), and at most [`MAX_REQUESTS_PER_HOUR`] are made in an hour. An
//!   identical pending proposal gets the request that's already waiting. A
//!   task's waiting requests, and each yes it didn't use, are withdrawn when
//!   its session ends ([`Approvals::let_go_task`]), so one that's gone holds
//!   no place, and its yes isn't kept for a run that can't use it.
//! - **A waiting request can grow, never quietly** (WO-055). Its task may
//!   revise it ([`Approvals::revise`]) with a new action, such as one more
//!   memory on the card: a new revision and digest, so a decision on what
//!   the owner was shown before is refused. A revision keeps the request's
//!   scopes, grant and deadline, so it can't widen what a yes allows or
//!   ask for longer, and it counts against the hourly limit as a new
//!   request would.
//! - **A request that stops waiting says so.** One that lapses or is
//!   withdrawn while it waited for the owner is kept for whoever shows
//!   requests to the owner ([`Approvals::take_closed`]): the owner is never
//!   left looking at a request nothing can be decided on.
//! - **A denial sticks.** Its fingerprint (the effect, without request ids,
//!   timestamps or a rationale) is refused while the broker runs, the
//!   newest [`MAX_DENIED`] of them, however
//!   it's worded and from whichever cell, and the task it denied waits out
//!   [`DENIAL_COOLDOWN_SECS`] before asking again. Other tasks don't: one
//!   that's denied can't keep the owner's own from asking. A request made
//!   of items (WO-055) has each item's fingerprint too, and a denial
//!   refuses every one of them, alone or on another card.
//!
//! The ledger lives in the broker's memory: a restart withdraws every
//! request, which fails safe, and forgets denials, which a cell can't
//! cause (WO-027's notes).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_core::action::{self, CanonicalError};
use hatchling_core::ui::{ConfirmationClosure, Decision, DecisionRejection, GrantScope};
use serde_json::Value;

/// Most requests waiting for the owner at once.
pub const MAX_PENDING: usize = 5;
/// Most requests one task has waiting at once.
pub const MAX_PENDING_PER_TASK: usize = 1;
/// How long the owner has to decide while a session waits on the answer,
/// in seconds.
pub const DECIDE_SECS: i64 = 15 * 60;
/// How long the owner has to decide on what nothing waits for, in seconds:
/// something the broker's worker does once it's approved, whenever that is.
pub const UNWAITED_DECIDE_SECS: i64 = 24 * 60 * 60;
/// Most requests made in any hour.
pub const MAX_REQUESTS_PER_HOUR: usize = 20;
/// How long a task waits after a denial of its own, in seconds.
pub const DENIAL_COOLDOWN_SECS: i64 = 10 * 60;
/// Most decided requests kept, to answer a late decision with what
/// became of them.
pub const MAX_KEPT: usize = 256;
/// Most denied effects remembered while the broker runs: past it, the
/// oldest is forgotten, and asked about again.
pub const MAX_DENIED: usize = 4096;
/// Every request id starts with this.
pub const REQUEST_PREFIX: &str = "approval-";

/// A frozen action, proposed for the owner's approval.
#[derive(Debug, Clone)]
pub struct Proposal<A> {
    /// The action as it will run: the broker's own record.
    pub run: A,
    /// The record the digest binds: everything the effect depends on.
    pub action: Value,
    /// The effect without ids, timestamps or rationale: what a denial
    /// refuses.
    pub fingerprint: Value,
    /// The task that proposed it, as the broker knows it.
    pub task: String,
    /// How long the owner has to decide, in seconds.
    pub decide_secs: i64,
    /// The scopes the owner may approve it for (WO-036): the one list the
    /// card shows and a decision is checked against.
    pub scopes: Vec<GrantScope>,
    /// The grant a standing yes would make, the broker's name for it.
    pub grant_key: Option<String>,
}

/// A request that stopped waiting for the owner without their decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    /// The request's id.
    pub id: String,
    /// The revision that was waiting.
    pub revision: u64,
    /// Why it stopped waiting.
    pub why: ConfirmationClosure,
}

/// Where a request is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Waiting for the owner.
    Pending,
    /// Approved, waiting for a worker.
    Approved,
    /// A worker is running it.
    Started,
    /// It ran.
    Succeeded,
    /// It ran and failed, or couldn't run.
    Failed,
    /// It started, and whether its effect happened isn't known.
    OutcomeUnknown,
    /// The owner said no.
    Denied,
    /// The owner didn't decide in time.
    Expired,
    /// The broker took it back: what it would act on changed.
    Withdrawn,
}

/// A request to approve one frozen action.
#[derive(Debug, Clone)]
pub struct Request<A> {
    /// Its id.
    pub id: String,
    /// Its revision: a decision names the one it was shown.
    pub revision: u64,
    /// The digest of the action it would run.
    pub digest: String,
    /// The task that proposed it.
    pub task: String,
    /// When it lapses, in Unix seconds.
    pub expires_at: i64,
    /// Where it is.
    pub state: State,
    /// The owner's decision, once there is one.
    pub decision: Option<Decision>,
    run: A,
    fingerprint: String,
    /// Each item's fingerprint, for a request made of items (WO-055).
    parts: Vec<String>,
    /// The items the owner kept, by place, when they kept some (WO-055).
    kept: Option<Vec<usize>>,
    scopes: Vec<GrantScope>,
    grant_key: Option<String>,
}

impl<A> Request<A> {
    /// The scopes it may be approved for.
    #[must_use]
    pub fn scopes(&self) -> &[GrantScope] {
        &self.scopes
    }

    /// The action it would run.
    #[must_use]
    pub const fn run(&self) -> &A {
        &self.run
    }

    /// The items the owner kept, by place, when they kept some of a
    /// request made of items (WO-055); `None` when they kept them all, or
    /// it has none.
    #[must_use]
    pub fn kept(&self) -> Option<&[usize]> {
        self.kept.as_deref()
    }
}

/// What a proposal got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requested {
    /// The request's id.
    pub id: String,
    /// Its revision.
    pub revision: u64,
    /// The action's digest.
    pub digest: String,
    /// When it lapses.
    pub expires_at: i64,
    /// Whether it's new, so the owner is asked; an identical waiting
    /// request isn't asked twice.
    pub new: bool,
    /// The scopes it may be approved for, as the ledger keeps them: what
    /// the card offers.
    pub scopes: Vec<GrantScope>,
    /// The grant a standing yes would make, as the ledger keeps it.
    pub grant_key: Option<String>,
}

/// Why a proposal wasn't put to the owner.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The owner denied this effect.
    #[error("the owner denied this action")]
    Denied,
    /// Requests are paused: a denial's cooldown, or the hourly limit.
    #[error("approval requests are paused")]
    Paused,
    /// Too many requests are waiting, for the owner or for this task.
    #[error("too many approval requests are waiting")]
    QueueFull,
    /// The action has no canonical form.
    #[error("the action can't be frozen: {0}")]
    Unfrozen(#[from] CanonicalError),
    /// No id could be made.
    #[error("no request id could be made")]
    Entropy,
    /// The request to revise isn't one of the task's that waits for the
    /// owner: it was decided, lapsed or withdrawn, or isn't the task's.
    #[error("the request isn't waiting")]
    NotWaiting,
}

/// The ledger: one per broker, shared by the owner's sockets and the
/// workers.
#[derive(Debug)]
pub struct Approvals<A> {
    inner: Mutex<Ledger<A>>,
}

#[derive(Debug)]
struct Ledger<A> {
    requests: BTreeMap<String, Request<A>>,
    /// Decided requests, oldest first, for pruning.
    decided: VecDeque<String>,
    denied: Denied,
    /// Until when each task denied is paused.
    paused: BTreeMap<String, i64>,
    /// Which of those pauses a block made (WO-077), each with the block's
    /// name and until when: lifting it ends them.
    paused_by: BTreeMap<String, (String, i64)>,
    made: VecDeque<i64>,
    /// Requests that stopped waiting without a decision, not yet told.
    closed: Vec<Closed>,
}

/// The effects the owner denied, by digest, the newest [`MAX_DENIED`].
#[derive(Debug)]
struct Denied {
    digests: BTreeSet<String>,
    /// The same digests, oldest first, for forgetting.
    order: VecDeque<String>,
}

impl Denied {
    const fn new() -> Self {
        Self {
            digests: BTreeSet::new(),
            order: VecDeque::new(),
        }
    }

    fn contains(&self, digest: &str) -> bool {
        self.digests.contains(digest)
    }

    /// Denies `digest`, forgetting the oldest past [`MAX_DENIED`].
    fn insert(&mut self, digest: String) {
        if self.digests.contains(&digest) {
            return;
        }
        self.digests.insert(digest.clone());
        self.order.push_back(digest);
        // One bounded drain, never a loop on the length.
        let over = self.order.len().saturating_sub(MAX_DENIED);
        for oldest in self.order.drain(..over) {
            self.digests.remove(&oldest);
        }
    }
}

impl Extend<String> for Denied {
    fn extend<I: IntoIterator<Item = String>>(&mut self, digests: I) {
        for digest in digests {
            self.insert(digest);
        }
    }
}

impl<A: Clone> Default for Approvals<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: Clone> Approvals<A> {
    /// An empty ledger.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(Ledger {
                requests: BTreeMap::new(),
                decided: VecDeque::new(),
                denied: Denied::new(),
                paused: BTreeMap::new(),
                paused_by: BTreeMap::new(),
                made: VecDeque::new(),
                closed: Vec::new(),
            }),
        }
    }

    fn ledger(&self) -> MutexGuard<'_, Ledger<A>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `proposal` to the owner at `now`, or says why not.
    ///
    /// # Errors
    ///
    /// [`Refusal`], before anything is recorded.
    pub fn propose(&self, proposal: Proposal<A>, now: i64) -> Result<Requested, Refusal> {
        self.propose_items(proposal, &[], now)
    }

    /// Denies the effect `fingerprint` from now on, as a denied request's
    /// is (WO-057): the owner said no to it somewhere a request wasn't.
    /// One that can't be digested is denied by nothing, and logged.
    pub fn deny(&self, fingerprint: &Value) {
        match action::digest(fingerprint) {
            Ok(digest) => {
                self.ledger().denied.insert(digest);
            }
            Err(error) => tracing::error!(%error, "a denial couldn't be recorded"),
        }
    }

    /// Whether the owner denied the effect `fingerprint`, on a request of
    /// its own or as an item of one (WO-057): what's done without a request
    /// checks first, so a denial or a skip still holds. One that can't be
    /// digested is refused.
    #[must_use]
    pub fn refuses(&self, fingerprint: &Value) -> bool {
        action::digest(fingerprint).map_or(true, |digest| self.ledger().refuses(&digest, &[]))
    }

    /// [`Approvals::propose`] for a request made of items (WO-055), each
    /// with its fingerprint in `items`: refused if any was denied, and a
    /// denial refuses each.
    ///
    /// # Errors
    ///
    /// [`Refusal`], before anything is recorded.
    pub fn propose_items(
        &self,
        proposal: Proposal<A>,
        items: &[Value],
        now: i64,
    ) -> Result<Requested, Refusal> {
        let digest = action::digest(&proposal.action)?;
        let fingerprint = action::digest(&proposal.fingerprint)?;
        let parts = digests(items)?;
        self.ledger()
            .propose(proposal, digest, fingerprint, parts, now)
    }

    /// Revises request `id`, which `proposal`'s task has waiting, to
    /// `proposal` with its `items`, at `now` (WO-055): a new revision,
    /// digest and fingerprints, and the run replaced. The request's scopes,
    /// grant and deadline stay as they were. The same action again changes
    /// nothing and isn't new.
    ///
    /// # Errors
    ///
    /// [`Refusal`], and the request stays as it was: not one of the task's
    /// waiting ([`Refusal::NotWaiting`]), a denied item or effect, the task
    /// paused or the hour's requests made.
    pub fn revise(
        &self,
        id: &str,
        proposal: Proposal<A>,
        items: &[Value],
        now: i64,
    ) -> Result<Requested, Refusal> {
        let digest = action::digest(&proposal.action)?;
        let fingerprint = action::digest(&proposal.fingerprint)?;
        let parts = digests(items)?;
        self.ledger()
            .revise(id, proposal, digest, fingerprint, parts, now)
    }

    /// Why a request of `task`'s with this `fingerprint` and `items` would be
    /// refused at `now`, before it's made: a new one, or a changed one it
    /// `revises`. None when it wouldn't be.
    #[must_use]
    pub fn would_refuse(
        &self,
        (task, revises): (&str, bool),
        fingerprint: &Value,
        items: &[Value],
        now: i64,
    ) -> Option<Refusal> {
        let whole = action::digest(fingerprint).map_err(Refusal::from);
        let (fingerprint, parts) = match whole.and_then(|whole| Ok((whole, digests(items)?))) {
            Ok(digested) => digested,
            Err(refusal) => return Some(refusal),
        };
        let mut ledger = self.ledger();
        ledger.expire(now);
        if ledger.refuses(&fingerprint, &parts) {
            Some(Refusal::Denied)
        } else if !revises && ledger.is_full(task) {
            Some(Refusal::QueueFull)
        } else {
            ledger.paused_at(task, now).then_some(Refusal::Paused)
        }
    }

    /// The owner's `decision` on request `id`, at the `revision` and with
    /// the action `digest` they were shown, at `now`.
    ///
    /// # Errors
    ///
    /// [`DecisionRejection`], and nothing changes: no such request, a
    /// revision or digest other than the request's, a request that lapsed,
    /// or one already decided (the earlier decision stands).
    pub fn decide(
        &self,
        id: &str,
        revision: u64,
        digest: &str,
        decision: Decision,
        now: i64,
    ) -> Result<State, DecisionRejection> {
        self.decide_items(id, revision, digest, decision, None, now)
    }

    /// [`Approvals::decide`], keeping only the items at the places in
    /// `keep` of a request made of items (WO-055): the rest are refused
    /// from then on, as a denial's are, without pausing the task that asked.
    ///
    /// # Errors
    ///
    /// As [`Approvals::decide`], and [`DecisionRejection::InvalidKeep`] for
    /// a `keep` with a denial, on a request without items, or empty, out of
    /// range or repeated. Nothing changes.
    pub fn decide_items(
        &self,
        id: &str,
        revision: u64,
        digest: &str,
        decision: Decision,
        keep: Option<&[u32]>,
        now: i64,
    ) -> Result<State, DecisionRejection> {
        self.ledger()
            .decide(id, revision, digest, decision, keep, now)
    }

    /// Lapses every waiting request whose time is up at `now`. Proposing
    /// and deciding do it too; this is for when nothing else is asked.
    pub fn lapse(&self, now: i64) {
        self.ledger().expire(now);
    }

    /// The requests that stopped waiting for the owner without a decision
    /// since this was last asked, each given once.
    #[must_use]
    pub fn take_closed(&self) -> Vec<Closed> {
        std::mem::take(&mut self.ledger().closed)
    }

    /// Claims approved request `id` for its one run: the action to run,
    /// and the claim that records how it went. `None` unless it is
    /// approved and unclaimed, so a second claim gets nothing.
    #[must_use]
    pub fn claim(&self, id: &str) -> Option<(A, Claim<'_, A>)> {
        let run = self.ledger().start(id)?;
        Some((
            run,
            Claim {
                approvals: self,
                id: id.to_owned(),
                done: false,
            },
        ))
    }

    /// Takes back request `id` while it waits or is approved and unclaimed:
    /// what it would act on changed. Whether it was taken back.
    pub fn withdraw(&self, id: &str) -> bool {
        self.ledger().withdraw(id)
    }

    /// Takes back each request `task` has waiting whose run `ends_with_it`:
    /// its session ended, and nothing is left to act on the owner's answer.
    /// (A run the worker makes, such as a build, outlives the session.) How
    /// many it took back.
    pub fn withdraw_task(&self, task: &str, ends_with_it: impl Fn(&A) -> bool) -> usize {
        self.take_back(|request| {
            request.state == State::Pending && request.task == task && ends_with_it(&request.run)
        })
    }

    /// [`Approvals::withdraw_task`], and each request of `task`'s the
    /// owner approved that nothing claimed (WO-053): its session ended, so
    /// nothing will. A yes belongs to the run that asked for it, and is
    /// never carried to another. How many it took back.
    pub fn let_go_task(&self, task: &str, ends_with_it: impl Fn(&A) -> bool) -> usize {
        self.take_back(|request| {
            matches!(request.state, State::Pending | State::Approved)
                && request.task == task
                && ends_with_it(&request.run)
        })
    }

    /// Takes back each request that `goes`. How many it took back.
    fn take_back(&self, goes: impl Fn(&Request<A>) -> bool) -> usize {
        let mut ledger = self.ledger();
        let ids: Vec<String> = ledger
            .requests
            .values()
            .filter(|request| goes(request))
            .map(|request| request.id.clone())
            .collect();
        let count = ids.iter().filter(|id| ledger.withdraw(id)).count();
        drop(ledger);
        count
    }

    /// Takes back every request approved and not yet claimed, of any task,
    /// whose run `lapsed`: what the owner allowed they took back since, so
    /// no session may use it. How many it took back.
    pub fn withdraw_approved(&self, lapsed: impl Fn(&A) -> bool) -> usize {
        self.take_back(|request| request.state == State::Approved && lapsed(&request.run))
    }

    /// [`Approvals::withdraw_approved`], and every request still waiting for
    /// the owner too, of any task (WO-077): what each would allow holds no
    /// longer.
    pub fn withdraw_unused(&self, lapsed: impl Fn(&A) -> bool) -> usize {
        self.take_back(|request| {
            matches!(request.state, State::Pending | State::Approved) && lapsed(&request.run)
        })
    }

    /// Decides no, at `now`, every request waiting for the owner, of any
    /// task, whose run is `covered` by the block they made, named `by`
    /// (WO-077): each one's id and revision.
    ///
    /// The task that asked pauses, as after any no. The block itself refuses
    /// the effect while it stands, so the no isn't also kept as a denial:
    /// [`Approvals::lifted`] has nothing to forget there, and a no the owner
    /// gave on a card still holds.
    pub fn block(&self, by: &str, covered: impl Fn(&A) -> bool, now: i64) -> Vec<(String, u64)> {
        let mut ledger = self.ledger();
        ledger.expire(now);
        let waiting: Vec<String> = ledger
            .requests
            .values()
            .filter(|request| request.state == State::Pending && covered(&request.run))
            .map(|request| request.id.clone())
            .collect();
        let decided = waiting
            .iter()
            .filter_map(|id| Some((id.clone(), ledger.blocked(id, by, now)?)))
            .collect();
        drop(ledger);
        decided
    }

    /// The block named `by` was lifted (WO-077): the pauses it made end, so
    /// the next visit can ask. One the owner's own no made since stands.
    pub fn lifted(&self, by: &str) {
        let mut ledger = self.ledger();
        let Ledger {
            paused, paused_by, ..
        } = &mut *ledger;
        paused_by.retain(|task, (block, until)| {
            if block != by {
                return true;
            }
            if paused.get(task) == Some(until) {
                paused.remove(task);
            }
            false
        });
        drop(ledger);
    }

    /// Request `id`, as it stands.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Request<A>> {
        self.ledger().requests.get(id).cloned()
    }

    /// The id of a request task `task` made for `action` that is in
    /// `state`: say, one the owner approved while its task wasn't waiting,
    /// and nothing has claimed yet.
    #[must_use]
    pub fn find(&self, task: &str, action: &Value, state: State) -> Option<String> {
        let digest = action::digest(action).ok()?;
        self.ledger()
            .requests
            .values()
            .find(|request| {
                request.state == state && request.digest == digest && request.task == task
            })
            .map(|request| request.id.clone())
    }

    /// The request `task` has waiting for the owner whose run `matches`, as
    /// it stands at `now` (lapsed ones aren't waiting): what a revision of
    /// it builds on (WO-055).
    #[must_use]
    pub fn waiting(
        &self,
        task: &str,
        now: i64,
        matches: impl Fn(&A) -> bool,
    ) -> Option<Request<A>> {
        let mut ledger = self.ledger();
        ledger.expire(now);
        ledger
            .requests
            .values()
            .find(|request| {
                request.state == State::Pending && request.task == task && matches(&request.run)
            })
            .cloned()
    }

    /// Whether a request whose id and run `matches` waits for the owner at
    /// `now`.
    #[must_use]
    pub fn any_waits(&self, now: i64, matches: impl Fn(&str, &A) -> bool) -> bool {
        let mut ledger = self.ledger();
        ledger.expire(now);
        ledger
            .requests
            .iter()
            .any(|(id, request)| request.state == State::Pending && matches(id, &request.run))
    }

    /// The id of a request of `task`'s in `state` whose run `matches`: for
    /// tests, which find a request by what it runs rather than its record.
    #[cfg(test)]
    pub(crate) fn find_run(
        &self,
        task: &str,
        state: State,
        matches: impl Fn(&A) -> bool,
    ) -> Option<String> {
        self.ledger()
            .requests
            .values()
            .find(|request| request.state == state && request.task == task && matches(&request.run))
            .map(|request| request.id.clone())
    }

    /// Records the end of request `id`'s run.
    fn finish(&self, id: &str, end: State) {
        self.ledger().finish(id, end);
    }
}

impl<A: Clone> Ledger<A> {
    /// [`Approvals::propose`], with the action's and the fingerprint's
    /// digests.
    fn propose(
        &mut self,
        proposal: Proposal<A>,
        digest: String,
        fingerprint: String,
        parts: Vec<String>,
        now: i64,
    ) -> Result<Requested, Refusal> {
        let ledger = self;
        ledger.expire(now);
        if ledger.refuses(&fingerprint, &parts) {
            return Err(Refusal::Denied);
        }
        if let Some(waiting) = ledger.requests.values().find(|request| {
            request.state == State::Pending
                && request.digest == digest
                && request.task == proposal.task
        }) {
            return Ok(Requested {
                id: waiting.id.clone(),
                revision: waiting.revision,
                digest,
                expires_at: waiting.expires_at,
                new: false,
                scopes: waiting.scopes.clone(),
                grant_key: waiting.grant_key.clone(),
            });
        }
        if ledger.is_full(&proposal.task) {
            return Err(Refusal::QueueFull);
        }
        while ledger
            .made
            .front()
            .is_some_and(|made| now.saturating_sub(*made) >= 3600)
        {
            ledger.made.pop_front();
        }
        if ledger.paused_at(&proposal.task, now) {
            return Err(Refusal::Paused);
        }
        let id = crate::approval::random_hex(REQUEST_PREFIX).map_err(|_| Refusal::Entropy)?;
        let expires_at = now.saturating_add(proposal.decide_secs);
        ledger.made.push_back(now);
        ledger.requests.insert(
            id.clone(),
            Request {
                id: id.clone(),
                revision: 1,
                digest: digest.clone(),
                task: proposal.task,
                expires_at,
                state: State::Pending,
                decision: None,
                run: proposal.run,
                fingerprint,
                parts,
                kept: None,
                scopes: proposal.scopes.clone(),
                grant_key: proposal.grant_key.clone(),
            },
        );
        Ok(Requested {
            id,
            revision: 1,
            digest,
            expires_at,
            new: true,
            scopes: proposal.scopes,
            grant_key: proposal.grant_key,
        })
    }

    /// Whether as many requests wait as may, of all or of `task`'s.
    fn is_full(&self, task: &str) -> bool {
        let pending: Vec<&Request<A>> = self
            .requests
            .values()
            .filter(|request| request.state == State::Pending)
            .collect();
        let of_task = pending.iter().filter(|request| request.task == task);
        pending.len() >= MAX_PENDING || of_task.count() >= MAX_PENDING_PER_TASK
    }

    /// Whether `task` may not ask at `now`: paused by a denial of its own,
    /// or the hour's requests made. Forgets what's past first.
    fn paused_at(&mut self, task: &str, now: i64) -> bool {
        while self
            .made
            .front()
            .is_some_and(|made| now.saturating_sub(*made) >= 3600)
        {
            self.made.pop_front();
        }
        self.paused.retain(|_, until| now < *until);
        let paused = &self.paused;
        self.paused_by
            .retain(|task, (_, until)| paused.get(task) == Some(until));
        self.paused.contains_key(task) || self.made.len() >= MAX_REQUESTS_PER_HOUR
    }

    /// Whether the owner denied the effect `fingerprint`, or any of `parts`.
    fn refuses(&self, fingerprint: &str, parts: &[String]) -> bool {
        self.denied.contains(fingerprint) || parts.iter().any(|part| self.denied.contains(part))
    }

    /// [`Approvals::revise`].
    fn revise(
        &mut self,
        id: &str,
        proposal: Proposal<A>,
        digest: String,
        fingerprint: String,
        parts: Vec<String>,
        now: i64,
    ) -> Result<Requested, Refusal> {
        self.expire(now);
        let waiting = self.requests.get(id).is_some_and(|request| {
            request.state == State::Pending && request.task == proposal.task
        });
        if !waiting {
            return Err(Refusal::NotWaiting);
        }
        if self.refuses(&fingerprint, &parts) {
            return Err(Refusal::Denied);
        }
        let unchanged = self
            .requests
            .get(id)
            .is_some_and(|request| request.digest == digest);
        if !unchanged && self.paused_at(&proposal.task, now) {
            return Err(Refusal::Paused);
        }
        let request = self.requests.get_mut(id).ok_or(Refusal::NotWaiting)?;
        if !unchanged {
            request.revision = request.revision.saturating_add(1);
            request.digest = digest;
            request.run = proposal.run;
            request.fingerprint = fingerprint;
            request.parts = parts;
            self.made.push_back(now);
        }
        let request = self.requests.get(id).ok_or(Refusal::NotWaiting)?;
        Ok(Requested {
            id: request.id.clone(),
            revision: request.revision,
            digest: request.digest.clone(),
            expires_at: request.expires_at,
            new: !unchanged,
            scopes: request.scopes.clone(),
            grant_key: request.grant_key.clone(),
        })
    }

    /// [`Approvals::decide`].
    fn decide(
        &mut self,
        id: &str,
        revision: u64,
        digest: &str,
        decision: Decision,
        keep: Option<&[u32]>,
        now: i64,
    ) -> Result<State, DecisionRejection> {
        let ledger = self;
        ledger.expire(now);
        let request = ledger
            .requests
            .get_mut(id)
            .ok_or(DecisionRejection::Unknown)?;
        match request.state {
            State::Pending => {}
            State::Expired => return Err(DecisionRejection::Expired),
            State::Approved
            | State::Started
            | State::Succeeded
            | State::Failed
            | State::OutcomeUnknown
            | State::Denied
            | State::Withdrawn => return Err(DecisionRejection::AlreadyDecided),
        }
        if request.revision != revision || request.digest != digest {
            return Err(DecisionRejection::StaleRevision);
        }
        // A denial is always the owner's; every yes only for a scope the
        // request offered.
        let offered = decision
            .scope()
            .is_none_or(|scope| request.scopes.contains(&scope));
        if !offered {
            return Err(DecisionRejection::NotOffered);
        }
        let kept = match keep {
            None => None,
            Some(keep) => Some(
                kept_places(keep, request.parts.len(), decision)
                    .ok_or(DecisionRejection::InvalidKeep)?,
            ),
        };
        let fingerprint = request.fingerprint.clone();
        let parts = request.parts.clone();
        let decided = match decision {
            Decision::Approve
            | Decision::ApproveSession
            | Decision::ApproveDay
            | Decision::ApproveAlways => State::Approved,
            Decision::Deny => State::Denied,
        };
        request.state = decided;
        request.decision = Some(decision);
        request.kept.clone_from(&kept);
        // What the owner skipped is their no to those items, from then on;
        // the task isn't paused, as they said yes to it.
        if let Some(kept) = &kept {
            let skipped = parts
                .iter()
                .enumerate()
                .filter(|(place, _)| !kept.contains(place))
                .map(|(_, part)| part.clone());
            ledger.denied.extend(skipped);
        }
        if decided == State::Denied {
            ledger.denied.insert(fingerprint);
            ledger.denied.extend(parts);
            let task = request.task.clone();
            ledger
                .paused
                .insert(task, now.saturating_add(DENIAL_COOLDOWN_SECS));
        }
        ledger.keep_decided(id);
        Ok(decided)
    }

    /// Decides no request `id`, which waits, for the block named `by`: its
    /// revision ([`Approvals::block`]).
    fn blocked(&mut self, id: &str, by: &str, now: i64) -> Option<u64> {
        let request = self.requests.get_mut(id)?;
        request.state = State::Denied;
        request.decision = Some(Decision::Deny);
        let (task, revision) = (request.task.clone(), request.revision);
        let until = now.saturating_add(DENIAL_COOLDOWN_SECS);
        self.paused.insert(task.clone(), until);
        self.paused_by.insert(task, (by.to_owned(), until));
        self.keep_decided(id);
        Some(revision)
    }

    /// Moves approved request `id` to started: its action, if it was
    /// approved and unclaimed.
    fn start(&mut self, id: &str) -> Option<A> {
        let request = self.requests.get_mut(id)?;
        if request.state != State::Approved {
            return None;
        }
        request.state = State::Started;
        Some(request.run.clone())
    }

    /// Moves started request `id` to `end`.
    fn finish(&mut self, id: &str, end: State) {
        if let Some(request) = self.requests.get_mut(id) {
            if request.state == State::Started {
                request.state = end;
            }
        }
    }

    /// [`Approvals::withdraw`].
    fn withdraw(&mut self, id: &str) -> bool {
        let Some(request) = self.requests.get_mut(id) else {
            return false;
        };
        if !matches!(request.state, State::Pending | State::Approved) {
            return false;
        }
        // Only a request the owner was still being asked about is one
        // they need telling of: an approved one already has its answer.
        if request.state == State::Pending {
            self.closed.push(Closed {
                id: request.id.clone(),
                revision: request.revision,
                why: ConfirmationClosure::Withdrawn,
            });
        }
        request.state = State::Withdrawn;
        self.keep_decided(id);
        true
    }

    /// Lapses every pending request past its time.
    fn expire(&mut self, now: i64) {
        let lapsed: Vec<String> = self
            .requests
            .values()
            .filter(|request| request.state == State::Pending && now >= request.expires_at)
            .map(|request| request.id.clone())
            .collect();
        for id in lapsed {
            if let Some(request) = self.requests.get_mut(&id) {
                request.state = State::Expired;
                self.closed.push(Closed {
                    id: request.id.clone(),
                    revision: request.revision,
                    why: ConfirmationClosure::Expired,
                });
            }
            self.keep_decided(&id);
        }
    }

    /// Remembers `id` as decided, forgetting the oldest past [`MAX_KEPT`].
    fn keep_decided(&mut self, id: &str) {
        self.decided.push_back(id.to_owned());
        // One bounded drain, never a loop on the length: nothing here can
        // spin.
        let over = self.decided.len().saturating_sub(MAX_KEPT);
        let oldest: Vec<String> = self.decided.drain(..over).collect();
        for id in oldest {
            let running = self
                .requests
                .get(&id)
                .is_some_and(|request| matches!(request.state, State::Approved | State::Started));
            if !running {
                self.requests.remove(&id);
            }
        }
    }
}

/// The places in `keep`, of a request with `items` items, that `decision`
/// keeps: `None` unless it approves, the request is a batch (two items or
/// more), and the places are some, each in range and named once.
fn kept_places(keep: &[u32], items: usize, decision: Decision) -> Option<Vec<usize>> {
    if decision.scope().is_none() || items < 2 || keep.is_empty() {
        return None;
    }
    let mut places = Vec::with_capacity(keep.len());
    for &place in keep {
        let place = usize::try_from(place).ok().filter(|place| *place < items)?;
        if places.contains(&place) {
            return None;
        }
        places.push(place);
    }
    places.sort_unstable();
    Some(places)
}

/// Each of `items`' digests: their fingerprints as the ledger keeps them.
fn digests(items: &[Value]) -> Result<Vec<String>, Refusal> {
    items
        .iter()
        .map(|item| action::digest(item).map_err(Refusal::from))
        .collect()
}

/// One claimed run. [`Claim::succeeded`] or [`Claim::failed`] records how
/// it went; dropped unrecorded, it leaves the request `outcome_unknown`.
#[derive(Debug)]
pub struct Claim<'a, A: Clone> {
    approvals: &'a Approvals<A>,
    id: String,
    done: bool,
}

impl<A: Clone> Claim<'_, A> {
    /// The run's effect happened.
    pub fn succeeded(mut self) {
        self.done = true;
        self.approvals.finish(&self.id, State::Succeeded);
    }

    /// The run failed, and its effect is known not to have happened.
    pub fn failed(mut self) {
        self.done = true;
        self.approvals.finish(&self.id, State::Failed);
    }
}

impl<A: Clone> Drop for Claim<'_, A> {
    fn drop(&mut self) {
        if !self.done {
            self.approvals.finish(&self.id, State::OutcomeUnknown);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn proposal(effect: &str, task: &str) -> Proposal<String> {
        Proposal {
            run: format!("run {effect}"),
            action: json!({ "op": "activate", "effect": effect, "task": task }),
            fingerprint: json!({ "op": "activate", "effect": effect }),
            task: task.to_owned(),
            decide_secs: DECIDE_SECS,
            scopes: vec![GrantScope::Once],
            grant_key: None,
        }
    }

    fn approve(
        ledger: &Approvals<String>,
        requested: &Requested,
        now: i64,
    ) -> Result<State, DecisionRejection> {
        ledger.decide(
            &requested.id,
            requested.revision,
            &requested.digest,
            Decision::Approve,
            now,
        )
    }

    /// A block decides no what waits and it covers, of any task, and pauses
    /// each task as a no does; the effect isn't kept as denied, so once it's
    /// lifted the task may ask at once. A yes given before stays for
    /// [`Approvals::withdraw_approved`], and what lapsed isn't decided.
    #[test]
    fn a_block_decides_no_what_waits_until_its_lifted() {
        let ledger = Approvals::new();
        let one = ledger.propose(proposal("shop one", "t1"), 1000).unwrap();
        let two = ledger.propose(proposal("shop two", "t2"), 1000).unwrap();
        let yes = ledger.propose(proposal("shop yes", "t3"), 1000).unwrap();
        approve(&ledger, &yes, 1001).unwrap();
        let news = ledger.propose(proposal("news", "t4"), 1000).unwrap();
        let shops = |run: &String| run.starts_with("run shop");
        let mut decided = ledger.block("shop.example", shops, 1002);
        decided.sort();
        let mut expected = vec![(one.id.clone(), 1), (two.id.clone(), 1)];
        expected.sort();
        assert_eq!(decided, expected);
        for id in [&one.id, &two.id] {
            let request = ledger.get(id).unwrap();
            assert_eq!(
                (request.state, request.decision),
                (State::Denied, Some(Decision::Deny))
            );
        }
        assert_eq!(ledger.get(&yes.id).unwrap().state, State::Approved);
        assert_eq!(ledger.get(&news.id).unwrap().state, State::Pending);
        assert_eq!(
            approve(&ledger, &one, 1003),
            Err(DecisionRejection::AlreadyDecided)
        );
        assert_eq!(ledger.block("shop.example", shops, 1003), []);
        assert_eq!(
            ledger.propose(proposal("else", "t1"), 1003).unwrap_err(),
            Refusal::Paused,
            "its task pauses"
        );
        ledger.lifted("other.example");
        assert_eq!(
            ledger.propose(proposal("else", "t1"), 1003).unwrap_err(),
            Refusal::Paused,
            "another block's"
        );
        ledger.lifted("shop.example");
        assert!(
            ledger
                .propose(proposal("shop one", "t1"), 1004)
                .unwrap()
                .new
        );
        let late = 1000 + DECIDE_SECS;
        assert_eq!(
            ledger.block("news", |run| run == "run news", late),
            [],
            "lapsed, not decided"
        );
        assert_eq!(ledger.get(&news.id).unwrap().state, State::Expired);
    }

    /// What waits and what was allowed and not used are taken back together,
    /// of any task: each card still open closes, no task pauses, and what
    /// was used, or isn't covered, stays.
    #[test]
    fn what_waits_and_what_isnt_used_are_taken_back_together() {
        let ledger = Approvals::new();
        let waits = ledger.propose(proposal("shop waits", "t1"), 1000).unwrap();
        let yes = ledger.propose(proposal("shop yes", "t2"), 1000).unwrap();
        approve(&ledger, &yes, 1001).unwrap();
        let used = ledger.propose(proposal("shop used", "t3"), 1000).unwrap();
        approve(&ledger, &used, 1001).unwrap();
        let (_, claim) = ledger.claim(&used.id).unwrap();
        let news = ledger.propose(proposal("news", "t4"), 1000).unwrap();
        assert_eq!(ledger.withdraw_unused(|run| run.starts_with("run shop")), 2);
        let state = |id: &str| ledger.get(id).unwrap().state;
        assert_eq!(state(&waits.id), State::Withdrawn);
        assert_eq!(state(&yes.id), State::Withdrawn);
        assert_eq!(state(&used.id), State::Started);
        assert_eq!(state(&news.id), State::Pending);
        let closed: Vec<String> = ledger
            .take_closed()
            .into_iter()
            .map(|closed| closed.id)
            .collect();
        assert_eq!(closed, [waits.id], "the one with a card open");
        assert!(ledger.propose(proposal("else", "t1"), 1002).is_ok());
        claim.succeeded();
    }

    /// A pause a block made is still the block's to end after another task
    /// has asked for something.
    #[test]
    fn lifting_a_block_ends_its_pause_though_others_asked_meanwhile() {
        let ledger = Approvals::new();
        ledger.propose(proposal("shop", "t1"), 1000).unwrap();
        ledger.block("shop.example", |_| true, 1000);
        ledger.propose(proposal("news", "t2"), 1001).unwrap();
        assert_eq!(
            ledger.propose(proposal("else", "t1"), 1002).unwrap_err(),
            Refusal::Paused
        );
        ledger.lifted("shop.example");
        assert!(ledger.propose(proposal("else", "t1"), 1003).is_ok());
    }

    /// Lifting a block ends its own pauses alone: one the owner's no on a
    /// card made since stands.
    #[test]
    fn lifting_a_block_leaves_a_pause_the_owners_own_no_made() {
        let ledger = Approvals::new();
        ledger.propose(proposal("shop", "t1"), 1000).unwrap();
        ledger.block("shop.example", |_| true, 1000);
        let after = 1000 + DENIAL_COOLDOWN_SECS;
        let asked = ledger.propose(proposal("news", "t1"), after).unwrap();
        ledger
            .decide(&asked.id, 1, &asked.digest, Decision::Deny, after)
            .unwrap();
        ledger.lifted("shop.example");
        assert_eq!(
            ledger
                .propose(proposal("else", "t1"), after + 1)
                .unwrap_err(),
            Refusal::Paused
        );
        assert_eq!(
            ledger.propose(proposal("news", "t2"), after).unwrap_err(),
            Refusal::Denied,
            "the owner's own no"
        );
    }

    #[test]
    fn a_request_moves_from_pending_to_approved_to_started_to_its_end() {
        let ledger = Approvals::new();
        let requested = ledger.propose(proposal("one", "t1"), 1000).unwrap();
        assert!(requested.new && requested.id.starts_with(REQUEST_PREFIX));
        assert_eq!(requested.revision, 1);
        assert_eq!(requested.expires_at, 1000 + DECIDE_SECS);
        assert_eq!(
            requested.digest,
            action::digest(&json!({ "op": "activate", "effect": "one", "task": "t1" })).unwrap()
        );
        assert_eq!(ledger.get(&requested.id).unwrap().state, State::Pending);
        assert!(
            ledger.claim(&requested.id).is_none(),
            "nothing runs unapproved"
        );
        assert_eq!(approve(&ledger, &requested, 1001), Ok(State::Approved));
        let (run, claim) = ledger.claim(&requested.id).unwrap();
        assert_eq!(run, "run one", "the stored action runs");
        assert_eq!(ledger.get(&requested.id).unwrap().state, State::Started);
        assert!(ledger.claim(&requested.id).is_none(), "one claim");
        claim.succeeded();
        assert_eq!(ledger.get(&requested.id).unwrap().state, State::Succeeded);

        let other = ledger.propose(proposal("two", "t2"), 1000).unwrap();
        approve(&ledger, &other, 1001).unwrap();
        let (_, claim) = ledger.claim(&other.id).unwrap();
        claim.failed();
        assert_eq!(ledger.get(&other.id).unwrap().state, State::Failed);
    }

    /// A claim dropped before its outcome is recorded (a worker that
    /// panicked) leaves the request `outcome_unknown`, never run again.
    #[test]
    fn a_claim_dropped_unrecorded_is_outcome_unknown_and_never_runs_again() {
        let ledger = Approvals::new();
        let requested = ledger.propose(proposal("one", "t1"), 0).unwrap();
        approve(&ledger, &requested, 1).unwrap();
        let claimed = ledger.claim(&requested.id);
        assert!(claimed.is_some());
        drop(claimed);
        assert_eq!(
            ledger.get(&requested.id).unwrap().state,
            State::OutcomeUnknown
        );
        assert!(ledger.claim(&requested.id).is_none());
        assert_eq!(
            approve(&ledger, &requested, 2),
            Err(DecisionRejection::AlreadyDecided)
        );
    }

    /// Two approvals racing, and two workers racing: one decision, one run.
    #[test]
    #[expect(
        clippy::needless_collect,
        reason = "both threads start before either is joined: that is the race"
    )]
    fn two_approvals_and_two_workers_give_one_run() {
        let ledger = std::sync::Arc::new(Approvals::new());
        let requested = ledger.propose(proposal("one", "t1"), 0).unwrap();
        let decisions: Vec<_> = (0..2)
            .map(|_| {
                let (ledger, requested) = (std::sync::Arc::clone(&ledger), requested.clone());
                std::thread::spawn(move || approve(&ledger, &requested, 1))
            })
            .collect();
        let decided: Vec<_> = decisions.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            decided.iter().filter(|d| d.is_ok()).count(),
            1,
            "{decided:?}"
        );
        assert!(decided.contains(&Err(DecisionRejection::AlreadyDecided)));
        let runs: Vec<_> = (0..2)
            .map(|_| {
                let (ledger, id) = (std::sync::Arc::clone(&ledger), requested.id.clone());
                std::thread::spawn(move || {
                    ledger.claim(&id).map(|(run, claim)| {
                        claim.succeeded();
                        run
                    })
                })
            })
            .collect();
        let ran: Vec<_> = runs.into_iter().filter_map(|t| t.join().unwrap()).collect();
        assert_eq!(ran, ["run one"]);
    }

    #[test]
    fn a_decision_names_the_request_revision_and_digest_it_was_shown() {
        let ledger = Approvals::new();
        let requested = ledger.propose(proposal("one", "t1"), 0).unwrap();
        let decide = |id: &str, revision, digest: &str| {
            ledger.decide(id, revision, digest, Decision::Approve, 1)
        };
        assert_eq!(
            decide("approval-none", 1, &requested.digest),
            Err(DecisionRejection::Unknown)
        );
        assert_eq!(
            decide(&requested.id, 2, &requested.digest),
            Err(DecisionRejection::StaleRevision)
        );
        assert_eq!(
            decide(&requested.id, 1, "00"),
            Err(DecisionRejection::StaleRevision)
        );
        assert_eq!(
            ledger.get(&requested.id).unwrap().state,
            State::Pending,
            "nothing changed"
        );
        assert_eq!(
            decide(&requested.id, 1, &requested.digest),
            Ok(State::Approved)
        );
        assert_eq!(
            decide(&requested.id, 1, &requested.digest),
            Err(DecisionRejection::AlreadyDecided)
        );
    }

    #[test]
    fn an_undecided_request_lapses_and_can_no_longer_be_approved() {
        let ledger = Approvals::new();
        let requested = ledger.propose(proposal("one", "t1"), 0).unwrap();
        assert_eq!(
            approve(&ledger, &requested, DECIDE_SECS),
            Err(DecisionRejection::Expired)
        );
        assert_eq!(ledger.get(&requested.id).unwrap().state, State::Expired);
        assert!(ledger.claim(&requested.id).is_none());
        // Lapsed, it no longer holds the task's place.
        assert!(
            ledger
                .propose(proposal("two", "t1"), DECIDE_SECS)
                .unwrap()
                .new
        );
    }

    #[test]
    fn asking_is_bounded_and_an_identical_proposal_gets_the_waiting_request() {
        let ledger = Approvals::new();
        let first = ledger.propose(proposal("one", "t1"), 0).unwrap();
        let again = ledger.propose(proposal("one", "t1"), 5).unwrap();
        assert_eq!((again.id.as_str(), again.new), (first.id.as_str(), false));
        assert_eq!(again.digest, first.digest);
        assert_eq!(
            ledger.propose(proposal("two", "t1"), 5),
            Err(Refusal::QueueFull),
            "one per task"
        );
        for n in 2..=MAX_PENDING {
            ledger.propose(proposal("x", &format!("t{n}")), 5).unwrap();
        }
        assert_eq!(
            ledger.propose(proposal("x", "t-last"), 5),
            Err(Refusal::QueueFull),
            "five in all"
        );
        // Decided ones free their places; the hour's limit still holds.
        let ledger = Approvals::new();
        for n in 0..MAX_REQUESTS_PER_HOUR {
            let requested = ledger.propose(proposal(&format!("e{n}"), "t"), 10).unwrap();
            approve(&ledger, &requested, 11).unwrap();
        }
        assert_eq!(
            ledger.propose(proposal("late", "t"), 3000),
            Err(Refusal::Paused)
        );
        assert!(
            ledger.propose(proposal("late", "t"), 3610).unwrap().new,
            "an hour on"
        );
    }

    /// A denied effect stays denied, reworded or from another task or a
    /// fresh cell, and the task denied waits out the cooldown. Another task
    /// doesn't: one denied can't keep the owner's own from asking.
    #[test]
    fn a_denial_sticks_and_pauses_the_task_it_denied() {
        let ledger = Approvals::new();
        let requested = ledger.propose(proposal("one", "t1"), 0).unwrap();
        assert_eq!(
            ledger.decide(&requested.id, 1, &requested.digest, Decision::Deny, 10),
            Ok(State::Denied)
        );
        assert!(ledger.claim(&requested.id).is_none());
        let reworded = Proposal {
            action: json!({ "op": "activate", "effect": "one", "task": "t9", "why": "please" }),
            ..proposal("one", "t9")
        };
        assert_eq!(
            ledger.propose(reworded, 10 + DENIAL_COOLDOWN_SECS + 1),
            Err(Refusal::Denied)
        );
        assert_eq!(
            ledger.propose(proposal("two", "t1"), 20),
            Err(Refusal::Paused)
        );
        assert!(
            ledger.propose(proposal("three", "t2"), 20).unwrap().new,
            "another task waited out the denied one's pause"
        );
        assert!(
            ledger
                .propose(proposal("two", "t1"), 10 + DENIAL_COOLDOWN_SECS)
                .unwrap()
                .new
        );
    }

    /// A request that stops waiting for the owner without their decision,
    /// by lapsing or by being withdrawn, is told once to whoever shows the
    /// owner requests. One the owner decided isn't, and neither is one
    /// withdrawn after they approved it: they have their answer.
    #[test]
    fn a_request_that_lapses_or_is_withdrawn_is_told_once() {
        let ledger = Approvals::new();
        assert!(ledger.take_closed().is_empty());
        let lapsing = ledger.propose(proposal("one", "t1"), 0).unwrap();
        let withdrawn = ledger.propose(proposal("two", "t2"), 0).unwrap();
        let approved = ledger.propose(proposal("three", "t3"), 0).unwrap();
        let denied = ledger.propose(proposal("four", "t4"), 0).unwrap();
        assert_eq!(approve(&ledger, &approved, 1), Ok(State::Approved));
        assert_eq!(
            ledger.decide(&denied.id, 1, &denied.digest, Decision::Deny, 1),
            Ok(State::Denied)
        );
        assert!(ledger.withdraw(&approved.id), "approved but unclaimed");
        assert!(
            ledger.take_closed().is_empty(),
            "a decided request was told as closed"
        );
        assert!(ledger.withdraw(&withdrawn.id));
        ledger.lapse(DECIDE_SECS - 1);
        assert_eq!(
            ledger.take_closed(),
            [Closed {
                id: withdrawn.id,
                revision: 1,
                why: ConfirmationClosure::Withdrawn,
            }]
        );
        ledger.lapse(DECIDE_SECS);
        assert_eq!(ledger.get(&lapsing.id).unwrap().state, State::Expired);
        assert_eq!(
            ledger.take_closed(),
            [Closed {
                id: lapsing.id,
                revision: 1,
                why: ConfirmationClosure::Expired,
            }]
        );
        ledger.lapse(DECIDE_SECS + 1);
        assert!(ledger.take_closed().is_empty(), "told twice");
    }

    /// The owner has as long as the proposal says: a quarter of an hour
    /// while a session waits on the answer, a day when nothing does. A
    /// decision that comes later is refused as expired, and its request is
    /// told as closed.
    #[test]
    fn a_request_waits_for_as_long_as_its_proposal_says() {
        assert_eq!(DECIDE_SECS, 15 * 60);
        assert_eq!(UNWAITED_DECIDE_SECS, 24 * 60 * 60);
        let unwaited = |effect: &str, task: &str| Proposal {
            decide_secs: UNWAITED_DECIDE_SECS,
            ..proposal(effect, task)
        };
        let ledger = Approvals::new();
        let waited = ledger.propose(proposal("one", "t1"), 100).unwrap();
        let kept = ledger.propose(unwaited("two", "t2"), 100).unwrap();
        let late = ledger.propose(unwaited("three", "t3"), 100).unwrap();
        assert_eq!(waited.expires_at, 100 + DECIDE_SECS);
        assert_eq!(kept.expires_at, 100 + UNWAITED_DECIDE_SECS);
        assert_eq!(
            approve(&ledger, &waited, 100 + DECIDE_SECS),
            Err(DecisionRejection::Expired)
        );
        assert_eq!(
            ledger.take_closed(),
            [Closed {
                id: waited.id,
                revision: 1,
                why: ConfirmationClosure::Expired,
            }],
            "a decision that came too late left its request untold"
        );
        assert_eq!(
            ledger.decide(
                &kept.id,
                1,
                &kept.digest,
                Decision::Deny,
                100 + UNWAITED_DECIDE_SECS - 1
            ),
            Ok(State::Denied),
            "a day wasn't given"
        );
        assert_eq!(
            approve(&ledger, &late, 100 + UNWAITED_DECIDE_SECS),
            Err(DecisionRejection::Expired)
        );
    }

    /// A session that ended takes back what it had waiting: it holds no
    /// place, and the owner's answer reaches nothing. Another task's stay.
    #[test]
    fn a_tasks_waiting_requests_are_withdrawn_when_it_ends() {
        let ledger = Approvals::new();
        let mine = ledger.propose(proposal("one", "gone"), 0).unwrap();
        let theirs = ledger.propose(proposal("two", "stays"), 0).unwrap();
        assert_eq!(ledger.withdraw_task("gone", |_| true), 1);
        assert_eq!(ledger.get(&mine.id).unwrap().state, State::Withdrawn);
        assert_eq!(ledger.get(&theirs.id).unwrap().state, State::Pending);
        assert!(
            ledger.propose(proposal("three", "gone"), 1).unwrap().new,
            "its place is free"
        );
        assert_eq!(ledger.withdraw_task("nobody", |_| true), 0);
        // A run that outlives the session stays.
        assert_eq!(ledger.withdraw_task("gone", |_| false), 0);
    }

    /// WO-053: a session that ended lets go of what it had waiting and of
    /// each yes it didn't use. The owner isn't told again of a yes they
    /// gave. One that started, another task's, and a run that outlives the
    /// session stay.
    #[test]
    fn a_task_that_ended_lets_go_of_the_yes_it_didnt_use() {
        let ledger = Approvals::new();
        let unused = ledger.propose(proposal("unused", "gone"), 0).unwrap();
        assert_eq!(approve(&ledger, &unused, 1), Ok(State::Approved));
        let waiting = ledger.propose(proposal("waiting", "gone"), 2).unwrap();
        let theirs = ledger.propose(proposal("theirs", "stays"), 2).unwrap();
        assert_eq!(approve(&ledger, &theirs, 3), Ok(State::Approved));
        assert_eq!(
            ledger.withdraw_task("gone", |_| true),
            1,
            "only the waiting one"
        );
        assert_eq!(ledger.get(&unused.id).unwrap().state, State::Approved);
        let _ = ledger.take_closed();
        let again = ledger.propose(proposal("again", "gone"), 4).unwrap();
        assert_eq!(
            ledger.let_go_task("gone", |_| false),
            0,
            "a run that outlives it stays"
        );
        assert_eq!(
            ledger.let_go_task("gone", |_| true),
            2,
            "the yes and the waiting one"
        );
        assert_eq!(ledger.get(&unused.id).unwrap().state, State::Withdrawn);
        assert_eq!(ledger.get(&waiting.id).unwrap().state, State::Withdrawn);
        assert_eq!(ledger.get(&again.id).unwrap().state, State::Withdrawn);
        assert_eq!(ledger.get(&theirs.id).unwrap().state, State::Approved);
        assert!(ledger.claim(&unused.id).is_none(), "nothing can use it");
        let closed: Vec<String> = ledger
            .take_closed()
            .into_iter()
            .map(|ended| ended.id)
            .collect();
        assert_eq!(
            closed,
            vec![again.id],
            "the owner is told of the waiting one only"
        );
        let started = ledger.propose(proposal("started", "later"), 4).unwrap();
        assert_eq!(approve(&ledger, &started, 5), Ok(State::Approved));
        let (_, claim) = ledger.claim(&started.id).unwrap();
        assert_eq!(ledger.let_go_task("later", |_| true), 0, "it started");
        claim.succeeded();
    }

    #[test]
    fn a_withdrawn_request_neither_decides_nor_runs() {
        let ledger = Approvals::new();
        let waiting = ledger.propose(proposal("one", "t1"), 0).unwrap();
        assert!(ledger.withdraw(&waiting.id));
        assert_eq!(
            approve(&ledger, &waiting, 1),
            Err(DecisionRejection::AlreadyDecided)
        );
        let approved = ledger.propose(proposal("two", "t2"), 0).unwrap();
        approve(&ledger, &approved, 1).unwrap();
        assert!(ledger.withdraw(&approved.id), "approved but unclaimed");
        assert!(ledger.claim(&approved.id).is_none());
        let running = ledger.propose(proposal("three", "t3"), 0).unwrap();
        approve(&ledger, &running, 1).unwrap();
        let (_, claim) = ledger.claim(&running.id).unwrap();
        assert!(
            !ledger.withdraw(&running.id),
            "a started run isn't taken back"
        );
        claim.succeeded();
        assert!(!ledger.withdraw("approval-none"));
        assert_eq!(ledger.get(&running.id).unwrap().state, State::Succeeded);
    }

    /// The ledger's own steps: lapsing what is due, and keeping decided
    /// requests to their bound, oldest forgotten first.
    #[test]
    fn the_ledger_lapses_what_is_due_and_forgets_the_oldest_decided() {
        let approvals = Approvals::new();
        let first = approvals.propose(proposal("one", "t1"), 0).unwrap();
        let second = approvals.propose(proposal("two", "t2"), 100).unwrap();
        approvals.ledger().expire(DECIDE_SECS - 1);
        assert_eq!(approvals.get(&first.id).unwrap().state, State::Pending);
        approvals.ledger().expire(DECIDE_SECS);
        assert_eq!(approvals.get(&first.id).unwrap().state, State::Expired);
        assert_eq!(approvals.get(&second.id).unwrap().state, State::Pending);
        let mut ledger = approvals.ledger();
        assert_eq!(ledger.decided.len(), 1);
        for n in 0..MAX_KEPT {
            ledger.keep_decided(&format!("approval-x{n}"));
        }
        let (kept, forgot_first, kept_second) = (
            ledger.decided.len(),
            !ledger.requests.contains_key(&first.id),
            ledger.requests.contains_key(&second.id),
        );
        drop(ledger);
        assert_eq!(kept, MAX_KEPT);
        assert!(forgot_first, "the oldest decided is forgotten");
        assert!(kept_second, "a pending one isn't decided");
        assert_eq!(approvals.get(&second.id).unwrap().state, State::Pending);
    }

    /// #1214: the denials kept while the broker runs are bounded. Past the
    /// bound the oldest is forgotten, a recent one still holds, and one
    /// denied twice is kept once.
    #[test]
    fn denials_are_kept_to_a_bound_and_the_oldest_go_first() {
        let ledger: Approvals<String> = Approvals::new();
        let effect = |n: usize| json!({ "effect": n });
        for n in 0..MAX_DENIED {
            ledger.deny(&effect(n));
        }
        ledger.deny(&effect(0));
        assert_eq!(ledger.ledger().denied.order.len(), MAX_DENIED);
        assert!(
            ledger.refuses(&effect(0)),
            "nothing is forgotten at the bound"
        );
        ledger.deny(&effect(MAX_DENIED));
        let (kept, ordered) = {
            let inner = ledger.ledger();
            (inner.denied.digests.len(), inner.denied.order.len())
        };
        assert_eq!((kept, ordered), (MAX_DENIED, MAX_DENIED));
        assert!(!ledger.refuses(&effect(0)), "the oldest is forgotten");
        assert!(ledger.refuses(&effect(1)));
        assert!(ledger.refuses(&effect(MAX_DENIED)), "the newest holds");
        // A denied card's effect and each of its items count the same way:
        // three, so three more of the oldest go.
        let (late, parts) = card(&["x", "y"], "t");
        let asked = ledger.propose_items(late, &parts, 0).unwrap();
        ledger
            .decide(&asked.id, asked.revision, &asked.digest, Decision::Deny, 1)
            .unwrap();
        for pushed in 1..=3 {
            assert!(!ledger.refuses(&effect(pushed)), "{pushed} pushed out");
        }
        assert!(ledger.refuses(&effect(4)));
        assert!(parts.iter().all(|part| ledger.refuses(part)));
    }

    #[test]
    fn an_action_with_no_canonical_form_is_refused() {
        let ledger: Approvals<String> = Approvals::default();
        let unfrozen = Proposal {
            action: json!({ "amount": 1.5 }),
            ..proposal("one", "t1")
        };
        assert!(matches!(
            ledger.propose(unfrozen, 0),
            Err(Refusal::Unfrozen(_))
        ));
        let no_fingerprint = Proposal {
            fingerprint: json!(null),
            ..proposal("one", "t1")
        };
        assert!(matches!(
            ledger.propose(no_fingerprint, 0),
            Err(Refusal::Unfrozen(_))
        ));
    }

    /// Decided requests are kept to a bound; a running one never goes.
    #[test]
    fn decided_requests_are_kept_to_a_bound_and_a_running_one_never_goes() {
        let ledger = Approvals::new();
        let running = ledger.propose(proposal("keep", "t-run"), 0).unwrap();
        approve(&ledger, &running, 1).unwrap();
        let mut ids = Vec::new();
        for n in 0..=MAX_KEPT {
            let mut ledger_time = i64::try_from(n).unwrap() * 3600;
            ledger_time += 1;
            let requested = ledger
                .propose(proposal(&format!("e{n}"), "t"), ledger_time)
                .unwrap();
            ledger
                .decide(
                    &requested.id,
                    1,
                    &requested.digest,
                    Decision::Approve,
                    ledger_time,
                )
                .unwrap();
            let (_, claim) = ledger.claim(&requested.id).unwrap();
            claim.succeeded();
            ids.push(requested.id);
        }
        assert!(
            ledger.get(ids.first().unwrap()).is_none(),
            "the oldest decided is forgotten"
        );
        assert!(ledger.get(ids.last().unwrap()).is_some());
        assert_eq!(
            ledger.get(&running.id).unwrap().state,
            State::Approved,
            "kept while unclaimed"
        );
    }

    /// A request approves for the session only where it offers that; the
    /// decision is kept on it; a request is found by its task, its action
    /// and its state, so one approved while its task wasn't waiting is
    /// found until it is claimed (WO-028).
    #[test]
    fn a_session_approval_is_offered_kept_and_found_until_claimed() {
        let ledger = Approvals::new();
        let once = ledger.propose(proposal("once", "t1"), 0).unwrap();
        assert_eq!(
            ledger.decide(&once.id, 1, &once.digest, Decision::ApproveSession, 1),
            Err(DecisionRejection::NotOffered)
        );
        assert_eq!(ledger.get(&once.id).unwrap().state, State::Pending);
        let offered = Proposal {
            scopes: vec![GrantScope::Once, GrantScope::Task],
            ..proposal("site", "t2")
        };
        let action = offered.action.clone();
        let site = ledger.propose(offered, 0).unwrap();
        assert_eq!(
            ledger.find("t2", &action, State::Approved),
            None,
            "not approved yet"
        );
        assert_eq!(
            ledger.find("t2", &action, State::Pending),
            Some(site.id.clone())
        );
        assert_eq!(
            ledger.decide(&site.id, 1, &site.digest, Decision::ApproveSession, 1),
            Ok(State::Approved)
        );
        let request = ledger.get(&site.id).unwrap();
        assert_eq!(request.decision, Some(Decision::ApproveSession));
        assert_eq!(request.run(), "run site");
        assert_eq!(
            ledger.find("t2", &action, State::Approved),
            Some(site.id.clone())
        );
        assert_eq!(
            ledger.find("t9", &action, State::Approved),
            None,
            "another task's"
        );
        assert_eq!(
            ledger.find("t2", &json!({ "op": "other" }), State::Approved),
            None
        );
        assert_eq!(
            ledger.find("t2", &json!({ "n": 1.5 }), State::Approved),
            None
        );
        let (_, claim) = ledger.claim(&site.id).unwrap();
        claim.succeeded();
        assert_eq!(ledger.find("t2", &action, State::Approved), None, "claimed");
        assert_eq!(
            ledger.decide(&once.id, 1, &once.digest, Decision::Approve, 2),
            Ok(State::Approved)
        );
        assert_eq!(
            ledger.get(&once.id).unwrap().decision,
            Some(Decision::Approve)
        );
    }

    /// Every scope is offered only where the request says so, and recorded
    /// as the owner's decision (WO-036); a denial always is. A request that
    /// offers no once can't be approved once.
    #[test]
    fn a_scope_is_offered_only_where_the_request_says_so() {
        let ledger = Approvals::new();
        let task_only = Proposal {
            scopes: vec![GrantScope::Once, GrantScope::Task],
            ..proposal("site", "t1")
        };
        let asked = ledger.propose(task_only, 0).unwrap();
        assert_eq!(asked.scopes, [GrantScope::Once, GrantScope::Task]);
        for standing in [Decision::ApproveDay, Decision::ApproveAlways] {
            assert_eq!(
                ledger.decide(&asked.id, 1, &asked.digest, standing, 1),
                Err(DecisionRejection::NotOffered),
                "{standing:?}"
            );
        }
        for (task, decision) in [
            ("t2", Decision::ApproveDay),
            ("t3", Decision::ApproveAlways),
        ] {
            let all = Proposal {
                scopes: vec![
                    GrantScope::Once,
                    GrantScope::Task,
                    GrantScope::Day,
                    GrantScope::Always,
                ],
                grant_key: Some(String::from("web.visit:https://kept.example")),
                ..proposal("kept", task)
            };
            let asked = ledger.propose(all, 0).unwrap();
            assert_eq!(
                asked.grant_key.as_deref(),
                Some("web.visit:https://kept.example")
            );
            assert_eq!(
                ledger.decide(&asked.id, 1, &asked.digest, decision, 1),
                Ok(State::Approved)
            );
            assert_eq!(ledger.get(&asked.id).unwrap().decision, Some(decision));
        }
        let no_once = Proposal {
            scopes: vec![GrantScope::Task],
            ..proposal("profile", "t4")
        };
        let asked = ledger.propose(no_once.clone(), 0).unwrap();
        let again = ledger.propose(no_once, 0).unwrap();
        assert!(!again.new);
        assert_eq!(again.scopes, [GrantScope::Task], "as the ledger keeps it");
        assert_eq!(
            ledger.decide(&asked.id, 1, &asked.digest, Decision::Approve, 1),
            Err(DecisionRejection::NotOffered),
            "no once offered"
        );
        assert_eq!(
            ledger.decide(&asked.id, 1, &asked.digest, Decision::Deny, 1),
            Ok(State::Denied),
            "a denial always is the owner's"
        );
    }

    /// A card of `items` (WO-055): its action and fingerprint name them all,
    /// and each is a part of its own.
    fn card(items: &[&str], task: &str) -> (Proposal<String>, Vec<Value>) {
        let proposal = Proposal {
            run: format!("keep {}", items.join(", ")),
            action: json!({ "op": "keep", "items": items, "task": task }),
            fingerprint: json!({ "op": "keep", "items": items }),
            task: task.to_owned(),
            decide_secs: UNWAITED_DECIDE_SECS,
            scopes: vec![GrantScope::Once],
            grant_key: None,
        };
        let parts = items
            .iter()
            .map(|item| json!({ "op": "keep", "item": item }))
            .collect();
        (proposal, parts)
    }

    /// An item added is a new revision with its own digest: a decision on
    /// the card the owner saw before is refused, and the run is the new
    /// one. The deadline, scopes and grant stay the first's, whatever the
    /// revision asks.
    #[test]
    fn a_waiting_card_grows_by_revision_and_never_quietly() {
        let ledger = Approvals::new();
        let (one, parts) = card(&["a"], "t1");
        let first = ledger.propose_items(one, &parts, 1000).unwrap();
        assert!(first.new);
        let (mut two, parts) = card(&["a", "b"], "t1");
        // A revision that asks for more scope, a grant and longer gets none.
        two.scopes = vec![GrantScope::Once, GrantScope::Always];
        two.grant_key = Some(String::from("memory:any"));
        two.decide_secs = UNWAITED_DECIDE_SECS * 10;
        let second = ledger.revise(&first.id, two, &parts, 2000).unwrap();
        assert!(second.new, "put to the owner again");
        assert_eq!(second.id, first.id, "the same card");
        assert_eq!(second.revision, 2);
        assert_ne!(second.digest, first.digest);
        assert_eq!(
            second.digest,
            action::digest(&json!({ "op": "keep", "items": ["a", "b"], "task": "t1" })).unwrap()
        );
        assert_eq!(second.expires_at, first.expires_at, "no longer to decide");
        assert_eq!(second.scopes, vec![GrantScope::Once]);
        assert_eq!(second.grant_key, None);
        let held = ledger.get(&first.id).unwrap();
        assert_eq!(held.scopes(), [GrantScope::Once]);
        assert_eq!(held.run(), "keep a, b");
        // What the owner was shown first is refused; what's shown now isn't.
        assert_eq!(
            approve(&ledger, &first, 2001),
            Err(DecisionRejection::StaleRevision)
        );
        assert_eq!(approve(&ledger, &second, 2002), Ok(State::Approved));
        let (run, claim) = ledger.claim(&first.id).unwrap();
        assert_eq!(run, "keep a, b");
        claim.succeeded();
        // The deadline is the first proposal's: revised late, it still lapses then.
        let (late, parts) = card(&["c"], "t2");
        let late = ledger.propose_items(late, &parts, 0).unwrap();
        let (more, parts) = card(&["c", "d"], "t2");
        ledger
            .revise(&late.id, more, &parts, UNWAITED_DECIDE_SECS - 1)
            .unwrap();
        ledger.lapse(UNWAITED_DECIDE_SECS);
        assert_eq!(ledger.get(&late.id).unwrap().state, State::Expired);
    }

    /// The same card again changes nothing: no new revision, nothing asked.
    #[test]
    fn revising_a_card_to_what_it_is_changes_nothing() {
        let ledger = Approvals::new();
        let (one, parts) = card(&["a"], "t1");
        let first = ledger.propose_items(one.clone(), &parts, 0).unwrap();
        let again = ledger.revise(&first.id, one, &parts, 1).unwrap();
        assert!(!again.new);
        assert_eq!(again.revision, 1);
        assert_eq!(again.digest, first.digest);
        assert_eq!(approve(&ledger, &first, 2), Ok(State::Approved));
    }

    /// Only the task's own waiting card is revised: another task's, one
    /// decided, lapsed or unknown is refused, and stays as it was.
    #[test]
    fn only_a_tasks_own_waiting_card_is_revised() {
        let ledger = Approvals::new();
        let (one, parts) = card(&["a"], "t1");
        let first = ledger.propose_items(one, &parts, 0).unwrap();
        let (theirs, parts) = card(&["a", "x"], "t2");
        assert_eq!(
            ledger.revise(&first.id, theirs, &parts, 1),
            Err(Refusal::NotWaiting)
        );
        let (unknown, parts) = card(&["a"], "t1");
        assert_eq!(
            ledger.revise("approval-none", unknown, &parts, 1),
            Err(Refusal::NotWaiting)
        );
        assert_eq!(ledger.get(&first.id).unwrap().revision, 1, "unchanged");
        approve(&ledger, &first, 2).unwrap();
        let (decided, parts) = card(&["a", "b"], "t1");
        assert_eq!(
            ledger.revise(&first.id, decided, &parts, 3),
            Err(Refusal::NotWaiting)
        );
        let (lapsing, parts) = card(&["c"], "t3");
        let lapsing = ledger.propose_items(lapsing, &parts, 0).unwrap();
        let (late, parts) = card(&["c", "d"], "t3");
        assert_eq!(
            ledger.revise(&lapsing.id, late, &parts, UNWAITED_DECIDE_SECS),
            Err(Refusal::NotWaiting)
        );
    }

    /// A denied card refuses each of its items, alone or on another card,
    /// from any task: a revision that adds one too, leaving the card as it
    /// was.
    #[test]
    fn a_denied_card_refuses_each_item_on_any_card() {
        let ledger = Approvals::new();
        let (two, parts) = card(&["a", "b"], "t1");
        let denied = ledger.propose_items(two, &parts, 0).unwrap();
        assert_eq!(
            ledger.decide(&denied.id, 1, &denied.digest, Decision::Deny, 1),
            Ok(State::Denied)
        );
        let (with_b, parts) = card(&["b", "c"], "t2");
        assert_eq!(
            ledger.propose_items(with_b, &parts, 2),
            Err(Refusal::Denied)
        );
        let (fresh, parts) = card(&["c"], "t2");
        let fresh = ledger.propose_items(fresh, &parts, 2).unwrap();
        let (adds_a, parts) = card(&["c", "a"], "t2");
        assert_eq!(
            ledger.revise(&fresh.id, adds_a, &parts, 3),
            Err(Refusal::Denied)
        );
        let held = ledger.get(&fresh.id).unwrap();
        assert_eq!((held.revision, held.run().as_str()), (1, "keep c"));
        // A card without items is as it was: its effect alone is refused.
        let plain = ledger.propose(proposal("one", "t4"), 4).unwrap();
        ledger
            .decide(&plain.id, 1, &plain.digest, Decision::Deny, 5)
            .unwrap();
        assert_eq!(
            ledger.propose(proposal("one", "t5"), 6),
            Err(Refusal::Denied)
        );
        assert!(ledger.propose(proposal("two", "t5"), 6).is_ok());
    }

    /// Each item added counts against the hour as a new request would: the
    /// card can't be grown past the limit.
    #[test]
    fn each_revision_counts_against_the_hour() {
        let ledger = Approvals::new();
        let (one, parts) = card(&["0"], "t1");
        let first = ledger.propose_items(one, &parts, 0).unwrap();
        let mut items = vec![String::from("0")];
        for n in 1..MAX_REQUESTS_PER_HOUR {
            items.push(n.to_string());
            let named: Vec<&str> = items.iter().map(String::as_str).collect();
            let (more, parts) = card(&named, "t1");
            ledger.revise(&first.id, more, &parts, 1).unwrap();
        }
        items.push(String::from("over"));
        let named: Vec<&str> = items.iter().map(String::as_str).collect();
        let (over, parts) = card(&named, "t1");
        assert_eq!(
            ledger.revise(&first.id, over.clone(), &parts, 2),
            Err(Refusal::Paused)
        );
        assert_eq!(
            ledger.get(&first.id).unwrap().revision,
            u64::try_from(MAX_REQUESTS_PER_HOUR).unwrap()
        );
        // An hour after the first, its place in the hour is free again.
        assert!(ledger.revise(&first.id, over, &parts, 3600).unwrap().new);
    }

    /// The owner keeps some of a card's items: those are kept, by place,
    /// and each one skipped is refused from then on, on any card, without
    /// pausing the task they said yes to.
    #[test]
    fn keeping_some_items_refuses_the_rest_and_pauses_nothing() {
        let ledger = Approvals::new();
        let (three, parts) = card(&["a", "b", "c"], "t1");
        let asked = ledger.propose_items(three, &parts, 0).unwrap();
        assert_eq!(
            ledger.decide_items(
                &asked.id,
                1,
                &asked.digest,
                Decision::Approve,
                Some(&[2, 0]),
                1
            ),
            Ok(State::Approved)
        );
        assert_eq!(ledger.get(&asked.id).unwrap().kept(), Some(&[0, 2][..]));
        let (with_b, parts) = card(&["b"], "t2");
        assert_eq!(
            ledger.propose_items(with_b, &parts, 2),
            Err(Refusal::Denied)
        );
        let (with_a, parts) = card(&["a"], "t2");
        assert!(
            ledger.propose_items(with_a, &parts, 2).is_ok(),
            "a kept item isn't refused"
        );
        let (again, parts) = card(&["d"], "t1");
        assert!(
            ledger.propose_items(again, &parts, 2).is_ok(),
            "the task isn't paused"
        );
        // Kept whole, nothing's refused, and nothing's said kept by place.
        let (two, parts) = card(&["e", "f"], "t3");
        let whole = ledger.propose_items(two, &parts, 3).unwrap();
        ledger
            .decide_items(
                &whole.id,
                1,
                &whole.digest,
                Decision::Approve,
                Some(&[1, 0]),
                4,
            )
            .unwrap();
        let (with_f, parts) = card(&["f"], "t4");
        assert!(ledger.propose_items(with_f, &parts, 5).is_ok());
        let plain = ledger.propose(proposal("one", "t5"), 5).unwrap();
        approve(&ledger, &plain, 6).unwrap();
        assert_eq!(ledger.get(&plain.id).unwrap().kept(), None);
    }

    /// A keep that can't be kept is refused, and nothing changes: with a
    /// denial, on a request of one item or none, empty, out of range or
    /// repeated.
    #[test]
    fn a_keep_that_cant_be_kept_is_refused_and_changes_nothing() {
        let ledger = Approvals::new();
        let (two, parts) = card(&["a", "b"], "t1");
        let asked = ledger.propose_items(two, &parts, 0).unwrap();
        let (one, parts) = card(&["c"], "t2");
        let single = ledger.propose_items(one, &parts, 0).unwrap();
        let plain = ledger.propose(proposal("x", "t3"), 0).unwrap();
        for (request, decision, keep) in [
            (&asked, Decision::Deny, &[0_u32][..]),
            (&asked, Decision::Approve, &[][..]),
            (&asked, Decision::Approve, &[2][..]),
            (&asked, Decision::Approve, &[u32::MAX][..]),
            (&asked, Decision::Approve, &[1, 1][..]),
            (&single, Decision::Approve, &[0][..]),
            (&plain, Decision::Approve, &[0][..]),
        ] {
            assert_eq!(
                ledger.decide_items(&request.id, 1, &request.digest, decision, Some(keep), 1),
                Err(DecisionRejection::InvalidKeep),
                "{decision:?} {keep:?}"
            );
            assert_eq!(ledger.get(&request.id).unwrap().state, State::Pending);
        }
        // Nothing was refused by them.
        let (with_b, parts) = card(&["b"], "t4");
        assert!(ledger.propose_items(with_b, &parts, 2).is_ok());
        // A stale revision is still told as stale, keep or not.
        assert_eq!(
            ledger.decide_items(
                &asked.id,
                2,
                &asked.digest,
                Decision::Approve,
                Some(&[0]),
                3
            ),
            Err(DecisionRejection::StaleRevision)
        );
        // And the card can still be decided.
        assert_eq!(
            ledger.decide_items(
                &asked.id,
                1,
                &asked.digest,
                Decision::Approve,
                Some(&[1]),
                4
            ),
            Ok(State::Approved)
        );
    }
}
