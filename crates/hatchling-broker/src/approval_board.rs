//! The owner's approvals, wired (WO-027): each broker's one ledger, what
//! reaches the owner's app, and the worker that runs what the owner
//! approved.
//!
//! - **A proposal is frozen, then asked.** When a session proposes an
//!   activation ([`Board::propose_activation`]), the broker builds the
//!   record of what would run from its own pinned request (the idea and
//!   its revision, the kind, the builder, each input's digest and length,
//!   the request hash) and puts it to the owner on the UI stream: a
//!   [`ConfirmationRequest`] with the action's digest and its fields, the
//!   broker's first and the agent's words labeled as the agent's.
//! - **Only the owner decides** ([`Board::decide`]), from the app, by the
//!   request's id, revision and digest. An approval is queued for the
//!   worker; the decision goes out on the stream either way.
//! - **Only the worker runs it** ([`work_forever`]). It claims the request,
//!   mints the activation's confirmation, and activates exactly the pinned
//!   request, which builds only if the idea still pins it unchanged. The
//!   outcome goes to the owner in the app's local chat, as Hatchling's
//!   notice, never as the agent's words.
//!
//! A site the agent asks to read (WO-028) is put to the owner on the same
//! board ([`Board::propose_site`]), under the same limits, and offers
//! approval for the session as well as once. Nothing runs it: the session
//! that asked reads the decision and fetches.
//!
//! One board per broker, found by its vault's root: a broker has one
//! vault, and each test its own, so each has its own ledger and limits.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use hatchling_artifact::PinnedRequest;
use hatchling_channel::LocalHub;
use hatchling_core::subagent::ToolUse;
use hatchling_core::ui::{
    ChatAuthor, ChatMessage, ConfirmationClosure, ConfirmationField, ConfirmationItem,
    ConfirmationRequest, Decision, DecisionRecord, DecisionRejection, FieldSource, GrantScope,
    UiEventBody,
};
use hatchling_core::{ActivationProposal, ApprovalRefusal, ArtifactResult};
use hatchling_scheduler::{AskedIn, Timestamp};
use hatchling_vault::OpensStores;
use serde_json::json;

use crate::Config;
use crate::Skills;
use crate::api_stream::Bus;
use crate::approvals::{
    Approvals, DECIDE_SECS, Proposal, Refusal, Requested, State, UNWAITED_DECIDE_SECS,
};
use crate::config::OwnMemory;
use crate::schedule_ops::SideAsk;
use crate::schedule_told::{AskedBy, Became};

/// What an approved activation runs: the broker's own record of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivationRun {
    /// The activation id the idea pins.
    pub activation: String,
    /// The idea.
    pub idea: String,
    /// The hash of the request the owner approved: the run builds that
    /// request or nothing.
    pub request_hash: String,
}

/// What an approval is for: the broker's own record of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Approved {
    /// An activation, which the worker runs.
    Activation(ActivationRun),
    /// A site the agent may read, which the session that asked reads.
    Site(SiteVisit),
    /// A use of the owner's signed-in profile, which the session that
    /// asked makes: browsing signed in, or an act there.
    Signed(SignedUse),
    /// Something to keep in the owner's memory, which the worker writes.
    Memory(MemoryKeep),
    /// Scheduled work, which the worker creates as the owner's.
    Schedule(ScheduleCreate),
}

/// Scheduled work the agent asked for (v19), exactly as the owner was
/// shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleCreate {
    /// When it runs.
    pub when: hatchling_core::ScheduleSpec,
    /// What it does, in the agent's words.
    pub task: String,
    /// What it may do: the asking session's grants.
    pub grants: Vec<hatchling_core::ScheduleGrant>,
    /// The script it runs in place of an agent, when it's that (WO-079): the
    /// one copy the owner was shown. `task` is only what it's called.
    pub script: Option<crate::approved_script::ProposedScript>,
    /// Whether the run that asked had read from outside before, so `task` may
    /// hold words from there. Never of a script: no run is given what it says.
    pub from_outside: bool,
    /// The run that asked for it: how the chat's next runs are told what
    /// became of it.
    pub by: AskedBy,
}

/// A script the agent asks to have run on a schedule (WO-079), as the owner
/// is asked about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptAsk<'a> {
    /// The script, checked.
    pub script: &'a crate::approved_script::ProposedScript,
    /// When it runs.
    pub when: &'a hatchling_core::ScheduleSpec,
    /// That, in words.
    pub words: &'a str,
    /// What the agent calls it.
    pub name: &'a str,
    /// What the run had read from outside before it asked: `None` when
    /// nothing. It's on the card, and the owner's decision is bound to it.
    pub before: Option<&'a str>,
    /// What the run can read of the owner's other chats ([`SiteAsk::reads`]).
    pub reads: Option<&'a str>,
    /// The scripts of the same file that are on the schedule already: a yes
    /// replaces them, and it's on the card.
    pub replaced: &'a [hatchling_scheduler::Schedule],
}

/// What the agent asked to keep about the owner (v18), exactly as they
/// were shown it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryKeep {
    /// The words kept, the agent's, with what kind of thing they are, and
    /// why and when they apply, as the broker checked them (v35).
    pub proposal: crate::memory_proposal::Checked,
    /// The memories its task asked for after it, on the same card
    /// (WO-055), in order: each kept as its own.
    pub more: Vec<crate::memory_proposal::Checked>,
    /// Why each of them waits for the owner, in the broker's words, in their
    /// order ([`crate::memory_keep::asks_because`]).
    pub waits: Vec<&'static str>,
    /// Where they were proposed, as the broker knows it: kept with them.
    pub from: crate::memory_keep::ProposedIn,
    /// The side chat's own memory they're kept in (WO-082), as the run that
    /// asked had it: what's approved is kept there, whatever the owner has
    /// that chat share by then. None is what every chat shares.
    pub own: Option<OwnMemory>,
}

impl MemoryKeep {
    /// Every memory on the card, in order.
    pub fn items(&self) -> impl Iterator<Item = &crate::memory_proposal::Checked> {
        std::iter::once(&self.proposal).chain(&self.more)
    }
}

/// Where a memory that's asked for goes.
enum GoesOn {
    /// The task's waiting card has it already: this request.
    Already(Requested),
    /// A card of its own.
    New,
    /// The task's waiting card, by its request's id, which then is this.
    Grown(String, Box<MemoryKeep>),
}

/// Most memories on one card (WO-055): one task's asks, gathered.
pub const MAX_BATCH: usize = 5;

/// Why a memory wasn't put to the owner on its task's card (WO-055).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardRefusal {
    /// The ledger's reason.
    Ledger(Refusal),
    /// The task's card has [`MAX_BATCH`] memories on it already.
    Full,
    /// A memory on the card already corrects the one this corrects.
    CorrectsTheSame,
}

/// The owner's signed-in profile the agent asks to use.
///
/// It's to browse its sites signed in, or to act there in a way that could
/// send or change something. The session that asked makes the use; the
/// worker never does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedUse {
    /// The profile, by the broker's id.
    pub profile: String,
    /// Whether it's browsing the profile's sites for the task, rather than
    /// one act on a page.
    pub browsing: bool,
    /// The site it's for, `https://host[:port]`: the page to open, or the
    /// one to act on. A block of it answers the request (WO-077).
    pub site: String,
    /// Browsing, the profile's sites the card named, as `host:port`: a yes
    /// not used yet is withdrawn by a block of any (WO-077).
    pub sites: Vec<String>,
}

/// A signed-in use put to the owner: the record the approval binds, what a
/// denial covers, and the card they're shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedAsk {
    /// The profile it uses.
    pub profile: String,
    /// The record the approval binds: the same use asked again is the same
    /// request, and anything changed is a new one.
    pub action: serde_json::Value,
    /// What a denial covers.
    pub fingerprint: serde_json::Value,
    /// The card's summary.
    pub summary: String,
    /// The card's fields: the broker's first, then the agent's and the
    /// page's words, labelled as theirs.
    pub fields: Vec<ConfirmationField>,
    /// The scopes it may be approved for: an act once, a profile for the
    /// task (WO-036).
    pub scopes: Vec<GrantScope>,
    /// Whether it's browsing the profile's sites for the task, rather than
    /// one act on a page: browsing asked again while its card waits is
    /// that card (WO-065).
    pub browsing: bool,
    /// The site it's for, `https://host[:port]`.
    pub site: String,
    /// Browsing, the profile's sites the card names, as `host:port`.
    pub sites: Vec<String>,
}

/// What a card's field that names the other chats a run can read is called.
pub(crate) const ALSO_READS: &str = "What it can also read";

/// The same, on the card of what's to be done later, in no chat: it's the
/// chat that asks which can, and it may have put what it read in the task.
const ASKER_READS: &str = "What this chat can also read";

/// A site the agent asks to read, as the owner is asked about it (WO-028).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteAsk<'a> {
    /// The site, `https://host[:port]`: what is approved.
    pub site: &'a str,
    /// The page the agent asked for.
    pub url: &'a str,
    /// Why it wants it, in its own words.
    pub reason: &'a str,
    /// The search that gave the page, and the result's place, when one did.
    pub led: Option<(&'a str, usize)>,
    /// Whether the owner may allow the site for 24 hours or always: the
    /// broker keeps standing grants.
    pub standing: bool,
    /// Whether they already do, and are asked all the same: the run may know
    /// things from other chats, and has read from outside (#1494). It's
    /// offered for the task alone then, so a site is asked for once in a run,
    /// and the card says why.
    pub granted: bool,
    /// Whether it's for the agent's browser, whose once is the visit: the
    /// pages it opens on the site until it leaves. A page read is once
    /// that page.
    pub visit: bool,
    /// The warning the broker put on it, if one (WO-036): it's offered once
    /// alone, and the card says why.
    pub warning: Option<&'a str>,
    /// What the run had read from outside before it asked, as the broker
    /// served it (WO-065): `None` when nothing. It's on the card, and the
    /// owner's decision is bound to it.
    pub before: Option<&'a str>,
    /// What the run can read of the owner's other chats, which they picked for
    /// its own (#1494): `None` when nothing. It's on the card, as what it read
    /// from outside is: the two together are what they should know. Their
    /// decision is bound to it too.
    pub reads: Option<&'a str>,
}

/// A site the agent asked to read (WO-028).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteVisit {
    /// The site, as the owner sees it: `https://host[:port]`.
    pub site: String,
    /// The page the agent asked for: a waiting request for it is revised,
    /// not asked again, when what the run had read changed (WO-065).
    pub page: String,
}

/// How long the worker waits for an approval before looking again.
pub const WORKER_WAIT: Duration = Duration::from_secs(1);

/// The chat a confirmation belongs to: the owner's main one, unless a side
/// chat's run asked ([`Board::of_chat`], WO-078).
pub const CONFIRMATION_CHAT: &str = crate::api_ops::LOCAL_CHAT;

/// The owner's side chats, as the board knows them (WO-078).
#[derive(Debug)]
struct Chats {
    /// Those there are.
    live: BTreeSet<String>,
    /// The one each session that answers in one asks from, by the task its
    /// requests carry.
    tasks: BTreeMap<String, String>,
    /// The one each request was asked in, for those of the ledger's that
    /// were asked in one.
    asked: BTreeMap<String, String>,
    /// The tasks among [`Self::tasks`] and [`Self::later`], and the requests
    /// among [`Self::asked`] and [`Self::from`], of one kept separate as it was
    /// asked (WO-082).
    apart: BTreeSet<String>,
    /// The one that each task of what a chat had done later is of (#1494): that
    /// goes on without the chat, and asks in the main one then.
    later: BTreeMap<String, String>,
    /// The one that each request of such a task is of which was asked in the
    /// main chat: what it asks for is that chat's all the same.
    from: BTreeMap<String, String>,
    /// How the deleted chat that each of those tasks and requests is of comes
    /// back, when it does.
    back: BTreeMap<String, AskedIn>,
    /// Those of these tasks whose chat nothing brings back, for sure.
    gone: BTreeSet<String>,
    /// Those that were deleted and aren't all removed yet: a schedule of one
    /// may still be told how it comes back.
    going: BTreeSet<String>,
    /// Whether which there are couldn't be read: one that isn't among them may
    /// be there.
    unread: bool,
}

impl Chats {
    const fn new() -> Self {
        Self {
            live: BTreeSet::new(),
            tasks: BTreeMap::new(),
            asked: BTreeMap::new(),
            apart: BTreeSet::new(),
            later: BTreeMap::new(),
            from: BTreeMap::new(),
            back: BTreeMap::new(),
            gone: BTreeSet::new(),
            going: BTreeSet::new(),
            unread: false,
        }
    }

    /// Side chat `id` isn't there any more: what was asked in it.
    fn forget(&mut self, id: &str) -> Vec<String> {
        self.live.remove(id);
        self.going.insert(id.to_owned());
        let later = &self.later;
        self.tasks
            .retain(|task, chat| chat != id || !later.contains_key(task));
        let asked = self.asked.iter().filter(|(_, chat)| *chat == id);
        asked.map(|(request, _)| request.clone()).collect()
    }

    /// What the main chat's card says of the chat that isn't there, which
    /// `task` is of: no more than is sure.
    fn said_of(&self, task: &str) -> &'static str {
        if self.unread {
            FROM_UNREAD
        } else if self.back.contains_key(task) {
            FROM_DELETED
        } else if self.gone.contains(task) {
            FROM_GONE
        } else {
            FROM_ELSEWHERE
        }
    }

    /// The side chat that what `task` asks for is of, and that it's asked in,
    /// unless that isn't there.
    fn of(&self, task: &str) -> Option<&String> {
        self.tasks.get(task).or_else(|| self.later.get(task))
    }
}

/// A session that asks from a side chat ([`Board::of_chat`]), until it ends.
#[derive(Debug)]
pub struct AsksIn {
    board: Arc<Board>,
    task: String,
}

impl Drop for AsksIn {
    fn drop(&mut self) {
        let mut chats = self.board.chats();
        chats.tasks.remove(&self.task);
        chats.apart.remove(&self.task);
        chats.later.remove(&self.task);
        chats.back.remove(&self.task);
        chats.gone.remove(&self.task);
    }
}

impl AsksIn {
    /// The same, from a chat kept separate when `apart` (WO-082): so says the
    /// record of what the owner decides there.
    #[must_use]
    pub fn apart(self, apart: bool) -> Self {
        if apart {
            self.board.chats().apart.insert(self.task.clone());
        }
        self
    }
}

/// One broker's approvals.
#[derive(Debug)]
pub struct Board {
    approvals: Approvals<Approved>,
    bus: Mutex<Option<Arc<Bus>>>,
    queue: Mutex<VecDeque<String>>,
    wake: Condvar,
    /// Each card the owner was shown, by its id, until it's decided.
    cards: Mutex<BTreeMap<String, ConfirmationRequest>>,
    /// Where decisions are kept, once the API says ([`Board::keep_decisions`]).
    decisions: Mutex<Option<std::path::PathBuf>>,
    /// The side chats requests are asked in (WO-078).
    chats: Mutex<Chats>,
    /// What the chats' next runs are told of the schedules asked for (#1494).
    pub(crate) told: crate::schedule_told::Told,
    /// The memories the owner said yes to that aren't kept yet.
    pub(crate) yeses: crate::memory_yes::Yeses,
}

/// The boards, by the vault root of the broker each belongs to.
static BOARDS: Mutex<BTreeMap<String, Arc<Board>>> = Mutex::new(BTreeMap::new());

/// The board of the broker `config` configures.
#[must_use]
pub fn board(config: &Config) -> Arc<Board> {
    Arc::clone(
        BOARDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(config.vault.root.display().to_string())
            .or_insert_with(|| {
                Arc::new(Board {
                    approvals: Approvals::new(),
                    bus: Mutex::new(None),
                    queue: Mutex::new(VecDeque::new()),
                    wake: Condvar::new(),
                    cards: Mutex::new(BTreeMap::new()),
                    decisions: Mutex::new(None),
                    chats: Mutex::new(Chats::new()),
                    told: crate::schedule_told::Told::new(),
                    yeses: crate::memory_yes::Yeses::new(),
                })
            }),
    )
}

/// The owner's decision, as [`decide_as_owner`] recorded it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerDecision {
    /// Where the request is now.
    pub state: State,
    /// For a standing yes on a site (24 hours or always), whether its grant
    /// was kept; `None` for every other decision.
    pub kept: Option<bool>,
}

/// The owner's `decision` on request `id`, decided on `config`'s board and
/// kept as the owner's (#542, WO-036).
///
/// It is made at the `revision` and `digest` the owner was shown, at
/// `now`. A site the owner allows for 24 hours or always is a grant from
/// then, whatever becomes of the session that asked. One that can't be
/// kept is said in the journal and to the owner, and the session that
/// asked reads only the page it was shown.
///
/// # Errors
///
/// [`DecisionRejection`], and nothing changes.
pub fn decide_as_owner(
    config: &Config,
    keys: &dyn OpensStores,
    id: &str,
    (revision, digest): (u64, &str),
    decision: Decision,
    keep: Option<&[u32]>,
    now: i64,
) -> Result<OwnerDecision, DecisionRejection> {
    let board = board(config);
    let decided = board.decide_items(id, revision, digest, decision, keep, now);
    // Before they're answered: a run they start next knows of a no.
    board.tell_runs(config, keys);
    let decided = decided?;
    // A memory card's words the owner said no to, or skipped, are refused
    // past this broker's life (#824).
    if let Some(Approved::Memory(card)) =
        board.approvals.get(id).map(|request| request.run().clone())
    {
        let denied = matches!(decision, Decision::Deny);
        let skipped = card.items().enumerate().filter(|(place, _)| {
            denied
                || keep.is_some_and(|keep| {
                    u32::try_from(*place).map_or(true, |place| !keep.contains(&place))
                })
        });
        for (_, item) in skipped {
            crate::memory_refused::refuse_logged(
                &config.scheduler.owners(),
                config.memory.place_of(card.own.as_ref()),
                &item.content,
            );
        }
    }
    let site = board
        .approvals
        .get(id)
        .and_then(|request| match request.run() {
            Approved::Site(visit) => Some(visit.site.clone()),
            Approved::Activation(_)
            | Approved::Signed(_)
            | Approved::Memory(_)
            | Approved::Schedule(_) => None,
        });
    let kept = site.and_then(|site| {
        match crate::site_grants::keep_decision(config, keys, &site, decision, now) {
            Ok(standing) => standing.then_some(true),
            Err(error) => {
                tracing::error!(%error, %site, "the owner allowed a site past the task, but it couldn't be kept: the session that asked reads the page it was shown, and asks again for others");
                Some(false)
            }
        }
    });
    Ok(OwnerDecision {
        state: decided,
        kept,
    })
}

impl Board {
    /// Decides no, at `now`, as the owner's own, every request waiting whose
    /// run is `covered` by the block they made of `host` (WO-077): each card
    /// closes on every device, and its decision is kept, as after any no.
    /// How many.
    pub(crate) fn block(&self, host: &str, covered: impl Fn(&Approved) -> bool, now: i64) -> usize {
        let decided = self.approvals.block(host, covered, now);
        self.tell_closed();
        for (id, revision) in &decided {
            self.keep(id, Decision::Deny, now);
            self.publish(UiEventBody::ConfirmationDecided {
                confirmation_id: id.clone(),
                revision: *revision,
                decision: Decision::Deny,
            });
        }
        decided.len()
    }

    /// Takes back every request waiting, and every yes not yet used, whose
    /// run `lapsed` ([`Approvals::withdraw_unused`]): each card still open
    /// closes on every device. How many.
    pub(crate) fn withdraw_unused(&self, lapsed: impl Fn(&Approved) -> bool) -> usize {
        let taken = self.approvals.withdraw_unused(lapsed);
        self.tell_closed();
        taken
    }

    /// Sends what the board asks and decides to the owner's app on `bus`.
    pub fn attach(&self, bus: Arc<Bus>) {
        *self.bus.lock().unwrap_or_else(PoisonError::into_inner) = Some(bus);
    }

    /// Keeps each decision the owner makes from now on at `path`
    /// ([`crate::decisions`]).
    pub fn keep_decisions(&self, path: std::path::PathBuf) {
        *self
            .decisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(path);
    }

    fn chats(&self) -> std::sync::MutexGuard<'_, Chats> {
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// There's a side chat `id` (WO-078): what its runs ask is asked there.
    pub fn chat_opened(&self, id: &str) {
        let mut chats = self.chats();
        chats.live.insert(id.to_owned());
        // From here on it's a chat as any other: never one to be made again.
        for back in chats.back.values_mut().filter(|back| back.chat_id == id) {
            back.deleted = None;
        }
    }

    /// The side chat `id` is being deleted, and comes back as `now` says
    /// (#1494): so it does for what waits for the owner.
    pub(crate) fn chat_moved(&self, id: &str, now: &AskedIn) {
        let mut chats = self.chats();
        for back in chats.back.values_mut().filter(|back| back.chat_id == id) {
            *back = now.clone();
        }
    }

    /// The side chat that session task `asking` is of, when that isn't there.
    pub(crate) fn chat_elsewhere(&self, asking: &str) -> Option<String> {
        if !self.is_from_elsewhere(asking) {
            return None;
        }
        self.chats().of(asking).cloned()
    }

    /// The deleted side chat `id` is all removed, unless it `still_goes`: then
    /// the next start does the rest.
    pub(crate) fn chat_goes(&self, id: &str, still_goes: bool) {
        let mut chats = self.chats();
        if still_goes {
            chats.going.insert(id.to_owned());
        } else {
            chats.going.remove(id);
        }
    }

    /// The chat that session task `asking` is of was deleted, and its schedules
    /// say that it comes back so (#1494). With none, `is_none_left` when it's
    /// sure that no schedule is of it: what waits for the owner may bring it
    /// back all the same, and then this does too.
    pub(crate) fn comes_back_as(&self, asking: &str, back: Option<AskedIn>, is_none_left: bool) {
        let mut chats = self.chats();
        chats.back.remove(asking);
        chats.gone.remove(asking);
        let Some(chat) = chats.of(asking).cloned() else {
            return;
        };
        let back = back.or_else(|| chats.back.values().find(|back| back.is_of(&chat)).cloned());
        if let Some(mut back) = back {
            if chats.live.contains(&back.chat_id) {
                back.deleted = None;
            }
            chats.back.insert(asking.to_owned(), back);
        } else if is_none_left && !chats.going.contains(&chat) {
            chats.gone.insert(asking.to_owned());
        }
    }

    /// The side chats there are, by id.
    #[must_use]
    pub fn side_chats(&self) -> Vec<String> {
        self.chats().live.iter().cloned().collect()
    }

    /// Whether the side chat `id` is there: opened, and not deleted since.
    #[must_use]
    pub fn has_chat(&self, id: &str) -> bool {
        self.chats().live.contains(id)
    }

    /// Whether `chat` is a side chat the owner deleted (WO-078), as a run of
    /// its that hasn't ended yet still names it: neither the main chat nor
    /// none is.
    #[must_use]
    pub fn is_deleted(&self, chat: Option<&str>) -> bool {
        chat.is_some_and(|id| crate::conversation_store::side::is_id(id) && !self.has_chat(id))
    }

    /// What the session of `task` asks is asked in the side chat `chat` until
    /// what this returns is dropped (WO-078).
    #[must_use]
    pub fn of_chat(self: &Arc<Self>, task: &str, chat: &str) -> AsksIn {
        self.chats().tasks.insert(task.to_owned(), chat.to_owned());
        AsksIn {
            board: Arc::clone(self),
            task: task.to_owned(),
        }
    }

    /// [`Self::of_chat`], for a run that `chat` had done later (#1494), and
    /// whether it's asked there: when that chat isn't there, and once it's
    /// deleted, it's asked in the main chat, and noted as `chat`'s all the same.
    #[must_use]
    pub fn of_later(self: &Arc<Self>, task: &str, chat: &str) -> (AsksIn, bool) {
        let mut chats = self.chats();
        let is_there = chats.live.contains(chat);
        chats.later.insert(task.to_owned(), chat.to_owned());
        if is_there {
            chats.tasks.insert(task.to_owned(), chat.to_owned());
        }
        drop(chats);
        let asks = AsksIn {
            board: Arc::clone(self),
            task: task.to_owned(),
        };
        (asks, is_there)
    }

    /// Whether which side chats there are is `unread`, as the broker starts.
    pub(crate) fn chats_unread(&self, unread: bool) {
        self.chats().unread = unread;
    }

    /// Whether a card of the kind `tool` asks for waits for the owner at `now`
    /// (#1507), or of any kind with `None`: one asked in the side chat `chat`,
    /// or outside every side chat with none.
    #[must_use]
    pub fn still_asks(&self, chat: Option<&str>, tool: Option<ToolUse>, now: i64) -> bool {
        let asked = self.chats().asked.clone();
        self.approvals.any_waits(now, |id, run| {
            let its_kind = tool.is_none_or(|tool| match run {
                Approved::Memory(_) => tool == ToolUse::MemoryPropose,
                Approved::Schedule(_) => tool == ToolUse::SchedulePropose,
                Approved::Activation(_) | Approved::Site(_) | Approved::Signed(_) => !matches!(
                    tool,
                    ToolUse::MemoryPropose | ToolUse::MemoryWrite | ToolUse::SchedulePropose
                ),
            });
            its_kind && asked.get(id).map(String::as_str) == chat
        })
    }

    /// The side chat `id` was deleted (WO-078): what was asked in it is taken
    /// back, a yes nothing has used among it, and nothing more is asked
    /// there.
    pub fn forget_chat(&self, id: &str) {
        let asked = self.chats().forget(id);
        for request in &asked {
            self.approvals.withdraw(request);
        }
        self.tell_closed();
    }

    /// The side chat request `id` was asked in: none for the main one.
    #[must_use]
    pub fn asked_in(&self, id: &str) -> Option<String> {
        self.chats().asked.get(id).cloned()
    }

    /// The side chat that what request `id` asks to have done later is of, and
    /// whether that was kept separate: the one it was asked in, or that the
    /// main chat asked it for (#1494), and how that one comes back. None for
    /// the main chat's own.
    fn origin(&self, id: &str) -> Option<(String, bool, Option<AskedIn>)> {
        let chats = self.chats();
        let chat = chats.asked.get(id).or_else(|| chats.from.get(id))?;
        let back = chats.back.get(id).cloned();
        Some((chat.clone(), chats.apart.contains(id), back))
    }

    /// The side chat whose next runs are told what becomes of request `id`,
    /// or none for the main chat's, and whether it was kept separate as that
    /// was asked. `None` when nobody is told: it's of a chat that wasn't there.
    pub(crate) fn told_in(&self, id: &str) -> Option<(Option<String>, bool)> {
        let chats = self.chats();
        let is_elsewhere = chats.from.contains_key(id);
        let told =
            (!is_elsewhere).then(|| (chats.asked.get(id).cloned(), chats.apart.contains(id)));
        drop(chats);
        told
    }

    /// Notes which chat `card` was asked in, and says it on the card.
    /// Whether it may be shown: not one of a side chat that's deleted.
    fn place(&self, card: &mut ConfirmationRequest) -> bool {
        let task = self
            .approvals
            .get(&card.confirmation_id)
            .map(|request| request.task);
        let mut chats = self.chats();
        let Some((task, chat)) = task.and_then(|task| {
            let chat = chats.of(&task)?.clone();
            Some((task, chat))
        }) else {
            return true;
        };
        let live = chats.live.contains(&chat);
        let Chats {
            tasks,
            asked,
            apart,
            later,
            from,
            back,
            ..
        } = &mut *chats;
        // No more of these than the ledger has requests.
        for of in [&mut *asked, &mut *from] {
            of.retain(|id, _| self.approvals.get(id).is_some());
        }
        let is_known = |of: &String| {
            [&*tasks, &*later, &*asked, &*from]
                .iter()
                .any(|known| known.contains_key(of))
        };
        apart.retain(is_known);
        back.retain(|of, _| is_known(of));
        let id = card.confirmation_id.clone();
        if apart.contains(&task) {
            apart.insert(id.clone());
        }
        if !tasks.contains_key(&task) {
            if let Some(how) = back.get(&task).cloned() {
                back.insert(id.clone(), how);
            }
            from.insert(id, chat);
            return true;
        }
        asked.insert(id, chat.clone());
        drop(chats);
        card.chat_id = Some(chat);
        live
    }

    /// Whether request `id` was taken back because its chat was deleted:
    /// then there's nowhere to say what came of it, and nothing did.
    fn went_with_its_chat(&self, id: &str) -> bool {
        let chats = self.chats();
        let gone = chats
            .asked
            .get(id)
            .is_some_and(|chat| !chats.live.contains(chat));
        drop(chats);
        gone && self
            .approvals
            .get(id)
            .is_none_or(|request| request.state == State::Withdrawn)
    }

    /// The ledger.
    #[must_use]
    pub const fn approvals(&self) -> &Approvals<Approved> {
        &self.approvals
    }

    /// Puts the activation `proposal`, which task `task` proposed, to the
    /// owner at `now`: the request, and whether it was new (a new one is
    /// sent to the app; an identical one waiting already was). Its inputs
    /// are `pinned`'s, the bytes the broker holds: each by its hash and its
    /// length.
    ///
    /// # Errors
    ///
    /// [`Refusal`]: the owner denied this effect, requests are paused or
    /// full, or the record has no canonical form.
    pub fn propose_activation(
        &self,
        proposal: &ActivationProposal,
        pinned: &PinnedRequest,
        task: &str,
        now: i64,
    ) -> Result<Requested, Refusal> {
        let inputs: Vec<_> = pinned
            .inputs
            .iter()
            .map(|input| {
                json!({
                    "name": input.name,
                    "sha256": input.sha256,
                    "bytes": input.content.len(),
                })
            })
            .collect();
        // The denial's fingerprint is what would be built, and nothing the
        // agent can vary without changing that: not the idea it hangs on (a
        // cell can capture the same text again) and not its description,
        // which the builder never sees but `request_hash` covers.
        let effect = json!({
            "op": "artifact.activate",
            "build_kind": proposal.build_kind,
            "builder": proposal.builder,
            "inputs": inputs,
        });
        let action = json!({
            "format": 1,
            "op": "artifact.activate",
            "activation": proposal.activation,
            "idea": {
                "id": proposal.idea.idea,
                "revision": proposal.idea.revision,
                "sha256": proposal.idea.sha256,
            },
            "build_kind": proposal.build_kind,
            "builder": proposal.builder,
            "description": proposal.description,
            "inputs": inputs,
            "request_hash": proposal.request_hash,
        });
        let requested = self.approvals.propose(
            Proposal {
                run: Approved::Activation(ActivationRun {
                    activation: proposal.activation.clone(),
                    idea: proposal.idea.idea.clone(),
                    request_hash: proposal.request_hash.clone(),
                }),
                action,
                fingerprint: effect,
                task: task.to_owned(),
                decide_secs: UNWAITED_DECIDE_SECS,
                scopes: vec![GrantScope::Once],
                grant_key: None,
            },
            now,
        )?;
        if requested.new {
            self.publish(UiEventBody::Confirmation(confirmation(
                proposal, pinned, &requested,
            )));
        }
        Ok(requested)
    }

    /// Puts the site `ask` names, which task `task` asks to read a page on,
    /// to the owner at `now` (WO-028): the request, and whether it was new.
    /// What is approved is the site alone; the page and the reason are
    /// shown, the reason as the agent's words, and, when one of the task's
    /// searches gave the page, which.
    ///
    /// # Errors
    ///
    /// [`Refusal`]: the owner said no to this site, requests are paused or
    /// full, or the record has no canonical form.
    pub fn propose_site(
        &self,
        ask: &SiteAsk<'_>,
        task: &str,
        now: i64,
    ) -> Result<Requested, Refusal> {
        let SiteAsk {
            site,
            url,
            standing,
            granted,
            warning,
            before,
            reads,
            ..
        } = *ask;
        // The key is the broker's, from the site it resolved: a site with
        // no key can't be granted past the task. A request with a warning
        // is offered once alone.
        let key = crate::site_grants::GrantKey::site(site);
        let scopes = if warning.is_some() {
            vec![GrantScope::Once]
        } else if granted {
            vec![GrantScope::Task]
        } else if standing && key.is_some() {
            vec![
                GrantScope::Once,
                GrantScope::Task,
                GrantScope::Day,
                GrantScope::Always,
            ]
        } else {
            vec![GrantScope::Once, GrantScope::Task]
        };
        let proposal = Proposal {
            run: Approved::Site(SiteVisit {
                site: site.to_owned(),
                page: url.to_owned(),
            }),
            action: site_action(site, url, (before, reads)),
            // A no to one that's allowed is for the run that asked: the site
            // stays allowed, and a later run asks anew.
            fingerprint: if granted {
                json!({ "op": "web.visit", "site": site, "run": task })
            } else {
                json!({ "op": "web.visit", "site": site })
            },
            task: task.to_owned(),
            decide_secs: DECIDE_SECS,
            scopes,
            grant_key: key.map(|key| key.to_string()),
        };
        // The same page asked again while it waits is the request already
        // put to the owner. When the run read more from outside since, that
        // request is revised: the owner is shown the card as it is now, and
        // a decision on the card as it was is refused (WO-065).
        let waiting = self.approvals.waiting(
            task,
            now,
            |run| matches!(run, Approved::Site(visit) if visit.site == site && visit.page == url),
        );
        // Decided in between, it's no longer waiting: this is asked afresh.
        let requested = match waiting {
            Some(waiting) => match self
                .approvals
                .revise(&waiting.id, proposal.clone(), &[], now)
            {
                Err(Refusal::NotWaiting) => self.approvals.propose(proposal, now)?,
                revised => revised?,
            },
            None => self.approvals.propose(proposal, now)?,
        };
        if requested.new {
            self.publish(UiEventBody::Confirmation(site_confirmation(
                ask, &requested,
            )));
        }
        Ok(requested)
    }

    /// Puts `proposal`, which task `task` asks to keep in the owner's memory,
    /// or in a side chat's `own` (WO-082), to the owner at `now` (v18).
    /// Approved, the worker keeps exactly those words there; nothing is kept
    /// before. Words the owner said no to aren't asked again for that memory.
    ///
    /// A task's memories gather on one card (WO-055): while it has one
    /// waiting, this one joins it as a new revision, so a decision on the
    /// card as it was is refused. The same words again are the memory
    /// already on it.
    ///
    /// # Errors
    ///
    /// [`CardRefusal`]: the card is full, another memory on it corrects
    /// the same one, or the ledger's reason (the owner said no, requests
    /// are paused or full, or the record has no canonical form).
    pub fn propose_memory(
        &self,
        (proposal, waits): (&crate::memory_proposal::Checked, &'static str),
        own: Option<&OwnMemory>,
        task: &str,
        from: crate::memory_keep::ProposedIn,
        now: i64,
    ) -> Result<Requested, CardRefusal> {
        let single = MemoryKeep {
            proposal: proposal.clone(),
            more: Vec::new(),
            waits: vec![waits],
            from,
            own: own.cloned(),
        };
        match self.goes_on(&single, task, now)? {
            GoesOn::Already(request) => Ok(request),
            GoesOn::New => self.put_card(&single, None, task, now),
            GoesOn::Grown(id, grown) => match self.put_card(&grown, Some(&id), task, now) {
                // Decided or lapsed since it was read: this one starts a card.
                Err(CardRefusal::Ledger(Refusal::NotWaiting)) => {
                    self.put_card(&single, None, task, now)
                }
                put => put,
            },
        }
    }

    /// Whether [`Self::propose_memory`] would put `proposal` to the owner now,
    /// as something they aren't asked already.
    ///
    /// # Errors
    ///
    /// Why it wouldn't, as there.
    pub fn would_ask_memory(
        &self,
        proposal: &crate::memory_proposal::Checked,
        own: Option<&OwnMemory>,
        task: &str,
        now: i64,
    ) -> Result<bool, CardRefusal> {
        let single = MemoryKeep {
            proposal: proposal.clone(),
            more: Vec::new(),
            waits: vec![""],
            from: crate::memory_keep::ProposedIn::default(),
            own: own.cloned(),
        };
        let (card, revises) = match self.goes_on(&single, task, now)? {
            GoesOn::Already(_) => return Ok(false),
            GoesOn::New => (single, false),
            GoesOn::Grown(_, grown) => (*grown, true),
        };
        let (fingerprint, parts) = card_fingerprint(&card);
        self.approvals
            .would_refuse((task, revises), &fingerprint, &parts, now)
            .map_or(Ok(true), |refusal| Err(CardRefusal::Ledger(refusal)))
    }

    /// Where `single`, one memory that `task` asks to keep, goes at `now`.
    fn goes_on(&self, single: &MemoryKeep, task: &str, now: i64) -> Result<GoesOn, CardRefusal> {
        let proposal = &single.proposal;
        // One card is of one memory: its words are all kept in it.
        let same = |run: &Approved| matches!(run, Approved::Memory(card) if card.own == single.own);
        let waiting = self.approvals.waiting(task, now, same);
        let Some((id, Approved::Memory(card))) = waiting
            .as_ref()
            .map(|request| (request.id.as_str(), request.run()))
        else {
            return Ok(GoesOn::New);
        };
        // The same words, spacing and case aside, are the memory already
        // waiting: as two items, skipping one would refuse the other.
        let words = crate::memory_refused::digest(&proposal.content);
        if card
            .items()
            .any(|item| crate::memory_refused::digest(&item.content) == words)
        {
            return waiting.map_or(Err(CardRefusal::Ledger(Refusal::NotWaiting)), |request| {
                Ok(GoesOn::Already(Requested {
                    revision: request.revision,
                    digest: request.digest.clone(),
                    expires_at: request.expires_at,
                    new: false,
                    scopes: request.scopes().to_vec(),
                    grant_key: None,
                    id: request.id,
                }))
            });
        }
        if card.items().count() >= MAX_BATCH {
            return Err(CardRefusal::Full);
        }
        let corrected = |item: &crate::memory_proposal::Checked| {
            item.supersedes.as_ref().map(|replaced| replaced.id.clone())
        };
        if corrected(proposal).is_some()
            && card
                .items()
                .any(|item| corrected(item) == corrected(proposal))
        {
            return Err(CardRefusal::CorrectsTheSame);
        }
        let mut more = card.more.clone();
        more.push(proposal.clone());
        let mut whys = card.waits.clone();
        whys.extend(&single.waits);
        let grown = MemoryKeep {
            proposal: card.proposal.clone(),
            more,
            waits: whys,
            from: card.from.clone(),
            own: card.own.clone(),
        };
        Ok(GoesOn::Grown(id.to_owned(), Box::new(grown)))
    }

    /// Whether the owner said no to keeping `proposal`'s words (WO-057) in
    /// `own`, or in what every chat shares when it's none, on a card of its
    /// own or by skipping it on one: then it's never kept there without a
    /// card either.
    #[must_use]
    pub fn refuses_memory(
        &self,
        proposal: &crate::memory_proposal::Checked,
        own: Option<&OwnMemory>,
    ) -> bool {
        self.approvals.refuses(&memory_fingerprint(proposal, own))
    }

    /// Refuses `proposal`'s words from now on (WO-057), for what every chat
    /// shares: the owner rejected them on their Review page, as a denied
    /// card's are.
    pub fn deny_memory(&self, proposal: &crate::memory_proposal::Checked) {
        self.approvals.deny(&memory_fingerprint(proposal, None));
    }

    /// Puts `card` to the owner as a revision of request `revising`, or as
    /// a new request, and shows it when it's new.
    fn put_card(
        &self,
        card: &MemoryKeep,
        revising: Option<&str>,
        task: &str,
        now: i64,
    ) -> Result<Requested, CardRefusal> {
        let items: Vec<&crate::memory_proposal::Checked> = card.items().collect();
        let own = card.own.as_ref();
        let (fingerprint, parts) = card_fingerprint(card);
        let action = if let [only] = items.as_slice() {
            memory_action(only, own)
        } else {
            let kept: Vec<serde_json::Value> = items.iter().map(|item| memory_item(item)).collect();
            of_chat(
                json!({ "format": 3, "scope": "user", "op": "memory.keep", "items": kept }),
                own,
            )
        };
        let proposal = Proposal {
            run: Approved::Memory(card.clone()),
            action,
            fingerprint,
            task: task.to_owned(),
            decide_secs: UNWAITED_DECIDE_SECS,
            scopes: vec![GrantScope::Once],
            grant_key: None,
        };
        let requested = match revising {
            Some(id) => self.approvals.revise(id, proposal, &parts, now),
            None => self.approvals.propose_items(proposal, &parts, now),
        }
        .map_err(CardRefusal::Ledger)?;
        if requested.new {
            self.publish(UiEventBody::Confirmation(memory_card(card, &requested)));
        }
        Ok(requested)
    }

    /// Puts scheduled work, `task` to run as `when` (said as `words`) with
    /// `grants`, which session task `asking` proposes, to the owner at `now`
    /// (v19). Approved, the worker creates exactly that, as theirs. Asked for
    /// in a chat kept `apart` (WO-082), its card says that it's given nothing
    /// of what's remembered there, and what that chat `reads` of others. What
    /// its run had read from outside `before` it asked is on the card too, and
    /// a yes is bound to it.
    ///
    /// # Errors
    ///
    /// [`Refusal`]: the owner said no to this, requests are paused or full,
    /// or the record has no canonical form.
    pub fn propose_schedule(
        &self,
        (when, words): (&hatchling_core::ScheduleSpec, &str),
        task: &str,
        grants: &[hatchling_core::ScheduleGrant],
        asking: &str,
        (apart, before, reads): (bool, Option<&str>, Option<&str>),
        now: i64,
    ) -> Result<Requested, Refusal> {
        let mut action = self.answered_in(
            json!({ "format": 1, "op": "schedule.create", "when": when, "task": task, "grants": grants }),
            asking,
        );
        had_by(&mut action, before, reads);
        let requested = self.approvals.propose(
            Proposal {
                run: Approved::Schedule(ScheduleCreate {
                    when: when.clone(),
                    task: task.to_owned(),
                    grants: grants.to_vec(),
                    script: None,
                    from_outside: before.is_some(),
                    by: self.asker(asking),
                }),
                action,
                fingerprint: self.in_separate(
                    json!({ "op": "schedule.create", "when": when, "task": task }),
                    asking,
                ),
                task: asking.to_owned(),
                decide_secs: schedule_wait(when, now),
                scopes: vec![GrantScope::Once],
                grant_key: None,
            },
            now,
        )?;
        if requested.new {
            let fields = [
                ConfirmationField {
                    label: String::from("When"),
                    value: words.to_owned(),
                    source: FieldSource::Broker,
                    code: false,
                },
                ConfirmationField {
                    label: String::from("What it may do"),
                    value: crate::schedule_proposals::grants_in_words(grants),
                    source: FieldSource::Broker,
                    code: false,
                },
                ConfirmationField {
                    label: String::from("What it would do"),
                    value: task.to_owned(),
                    source: FieldSource::Agent,
                    code: false,
                },
            ];
            let broker = |label: &str, value: &str| ConfirmationField {
                label: label.to_owned(),
                value: value.to_owned(),
                source: FieldSource::Broker,
                code: false,
            };
            let given = apart.then(|| broker("What it's given", ONLY_WHATS_HERE));
            let before = before.map(|before| broker("Before it asked", before));
            let reads = reads.map(|reads| broker(ASKER_READS, reads));
            let fields = fields.into_iter().chain(given).chain(before).chain(reads);
            let fields = fields.chain(self.answers_there(asking)).collect();
            self.publish(schedule_card(&requested, "Schedule this?", fields));
        }
        Ok(requested)
    }

    /// `effect`, which session task `asking` asks for, with the chat it asks
    /// from when that one is kept separate (WO-082). An owner's no there is
    /// then remembered as said there: another chat that asks the same isn't
    /// told that they refused it, nor is that one told of another's.
    fn in_separate(&self, mut effect: serde_json::Value, asking: &str) -> serde_json::Value {
        let chats = self.chats();
        let chat = chats.of(asking);
        let chat = chat.filter(|_| chats.apart.contains(asking)).cloned();
        drop(chats);
        if let (Some(chat), Some(fields)) = (chat, effect.as_object_mut()) {
            fields.insert(String::from("chat"), json!(chat));
        }
        effect
    }

    /// `action`, scheduled work that session task `asking` asks for, with the
    /// side chat it's answered in, when it's one, or that it's of when that
    /// isn't there: a yes is for that chat (#1494).
    fn answered_in(&self, mut action: serde_json::Value, asking: &str) -> serde_json::Value {
        let named = if self.is_from_elsewhere(asking) {
            "asked_in"
        } else {
            "answers_in"
        };
        let chat = self.chats().of(asking).cloned();
        if let (Some(chat), Some(fields)) = (chat, action.as_object_mut()) {
            fields.insert(String::from(named), json!(chat));
        }
        action
    }

    /// Whether what session task `asking` asks for is of a side chat that isn't
    /// there, and so is asked in the main one.
    fn is_from_elsewhere(&self, asking: &str) -> bool {
        let chats = self.chats();
        chats.later.contains_key(asking) && !chats.tasks.contains_key(asking)
    }

    /// What the card of scheduled work that session task `asking` asks for
    /// says of where it answers: nothing in the main chat, and in a side
    /// chat (#1494) that it's there. The card names that chat. Of one that
    /// isn't there, the main chat's card says that it's from there.
    fn answers_there(&self, asking: &str) -> Option<ConfirmationField> {
        let (label, value) = if self.is_from_elsewhere(asking) {
            ("Where it's from", self.chats().said_of(asking))
        } else {
            self.chats().of(asking)?;
            ("Where it answers", "In the side chat that asks for it.")
        };
        Some(ConfirmationField {
            label: String::from(label),
            value: String::from(value),
            source: FieldSource::Broker,
            code: false,
        })
    }

    /// Puts the script `ask`, to be run on a schedule by the broker itself,
    /// to the owner for session task `asking` at `now` (WO-079). Approved,
    /// the worker creates exactly that, as theirs: this script, by its hash
    /// and its length, with this command, folder, limit and time, and no
    /// permission but to post in their chat.
    ///
    /// # Errors
    ///
    /// [`Refusal`]: the owner said no to this script at this time, requests
    /// are paused or full, or the record has no canonical form.
    pub fn propose_script(
        &self,
        ask: &ScriptAsk<'_>,
        asking: &str,
        now: i64,
    ) -> Result<Requested, Refusal> {
        let grants = crate::schedule_ops::script::grants();
        let requested = self.approvals.propose(
            Proposal {
                run: Approved::Schedule(ScheduleCreate {
                    when: ask.when.clone(),
                    task: ask.name.to_owned(),
                    grants: grants.clone(),
                    script: Some(ask.script.clone()),
                    from_outside: false,
                    by: self.asker(asking),
                }),
                action: self.answered_in(script_action(ask, &grants), asking),
                fingerprint: self.in_separate(
                    json!({
                        "op": "schedule.script",
                        "when": ask.when,
                        "sha256": ask.script.sha256(),
                    }),
                    asking,
                ),
                task: asking.to_owned(),
                decide_secs: schedule_wait(ask.when, now),
                scopes: vec![GrantScope::Once],
                grant_key: None,
            },
            now,
        )?;
        if requested.new {
            let mut fields = crate::script_proposal::fields(ask);
            // Beside when it runs, above the script: that may be long.
            fields.splice(1..1, self.answers_there(asking));
            self.publish(schedule_card(
                &requested,
                "Run this script on a schedule?",
                fields,
            ));
        }
        Ok(requested)
    }

    /// Puts the signed-in use `ask` to the owner for `task`'s session, at
    /// `now`: its card goes out unless the same use already waits. Approved,
    /// it's the session that asked that makes it, once.
    ///
    /// Browsing a profile asked again while its card waits is that card.
    /// When the run read more from outside since, the card is revised: the
    /// owner is shown it as it is now, and a decision on it as it was is
    /// refused (WO-065).
    ///
    /// # Errors
    ///
    /// [`Refusal`]: the owner said no to this use, requests are paused or
    /// full, or the record has no canonical form.
    pub fn propose_signed(
        &self,
        ask: SignedAsk,
        task: &str,
        now: i64,
    ) -> Result<Requested, Refusal> {
        let SignedAsk {
            profile,
            action,
            fingerprint,
            summary,
            fields,
            scopes,
            browsing,
            site,
            sites,
        } = ask;
        let waiting = if browsing {
            self.approvals.waiting(task, now, |run| {
                matches!(run, Approved::Signed(using) if using.browsing && using.profile == profile)
            })
        } else {
            None
        };
        let proposal = Proposal {
            run: Approved::Signed(SignedUse {
                profile,
                browsing,
                site,
                sites,
            }),
            action,
            fingerprint,
            task: task.to_owned(),
            decide_secs: DECIDE_SECS,
            scopes,
            grant_key: None,
        };
        // Decided in between, it's no longer waiting: this is asked afresh.
        let requested = match waiting {
            Some(waiting) => match self
                .approvals
                .revise(&waiting.id, proposal.clone(), &[], now)
            {
                Err(Refusal::NotWaiting) => self.approvals.propose(proposal, now)?,
                revised => revised?,
            },
            None => self.approvals.propose(proposal, now)?,
        };
        if requested.new {
            self.publish(UiEventBody::Confirmation(ConfirmationRequest {
                confirmation_id: requested.id.clone(),
                revision: requested.revision,
                chat_id: Some(String::from(CONFIRMATION_CHAT)),
                summary,
                expires_at: Timestamp::from_second(requested.expires_at)
                    .ok()
                    .map(|at| at.to_string()),
                digest: requested.digest.clone(),
                fields,
                grant_key: requested.grant_key.clone(),
                scopes: requested.scopes.clone(),
                approve: None,
                items: Vec::new(),
            }));
        }
        Ok(requested)
    }

    /// The owner's `decision` on request `id`, at the `revision` and
    /// `digest` they were shown, at `now`. An approved activation is queued
    /// for the worker, and the decision goes out on the stream.
    ///
    /// # Errors
    ///
    /// [`DecisionRejection`], and nothing changes.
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

    /// [`ApprovalBoard::decide`], keeping only the items at the places in
    /// `keep` of a batch (WO-055): the worker keeps those, the rest are
    /// refused from then on, and the record says which were skipped.
    ///
    /// # Errors
    ///
    /// As [`ApprovalBoard::decide`], and [`DecisionRejection::InvalidKeep`]
    /// for a `keep` that can't be kept.
    pub fn decide_items(
        &self,
        id: &str,
        revision: u64,
        digest: &str,
        decision: Decision,
        keep: Option<&[u32]>,
        now: i64,
    ) -> Result<State, DecisionRejection> {
        let decided = self
            .approvals
            .decide_items(id, revision, digest, decision, keep, now);
        // A decision that came too late finds its request lapsed: the app
        // hears that the request closed, as well as that nothing was decided.
        self.tell_closed();
        let decided = decided?;
        if decided == State::Denied {
            self.settles(id, Became::Declined);
        }
        self.keep(id, decision, now);
        self.publish(UiEventBody::ConfirmationDecided {
            confirmation_id: id.to_owned(),
            revision,
            decision,
        });
        // What the worker runs: an activation, or something to keep.
        let worked = self.approvals.get(id).is_some_and(|request| {
            matches!(
                request.run(),
                Approved::Activation(_) | Approved::Memory(_) | Approved::Schedule(_)
            )
        });
        if decided == State::Approved && worked {
            // Before it may wait its turn: what they forget from here on isn't
            // kept by this yes.
            if let Some(Approved::Memory(card)) =
                self.approvals.get(id).map(|its| its.run().clone())
            {
                for item in card.items() {
                    self.yeses.given(id, card.own.as_ref(), &item.content);
                }
            }
            self.queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_back(id.to_owned());
            self.wake.notify_all();
        }
        Ok(decided)
    }

    /// Lapses what has waited its time out at `now`, and tells the app of
    /// every request that stopped waiting without the owner's decision.
    pub fn sweep(&self, now: i64) {
        self.approvals.lapse(now);
        self.tell_closed();
    }

    /// Tells the app of each request that stopped waiting without a
    /// decision, once: its card is no longer one the owner can answer.
    fn tell_closed(&self) {
        for closed in self.approvals.take_closed() {
            self.cards
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&closed.id);
            if closed.why == ConfirmationClosure::Expired {
                self.settles(&closed.id, Became::Unanswered);
            }
            self.publish(UiEventBody::ConfirmationClosed {
                confirmation_id: closed.id,
                revision: closed.revision,
                reason: closed.why,
            });
        }
    }

    /// The next approved request for the worker, waiting up to `wait`.
    #[must_use]
    pub fn next_approved(&self, wait: Duration) -> Option<String> {
        self.wake
            .wait_timeout_while(
                self.queue.lock().unwrap_or_else(PoisonError::into_inner),
                wait,
                |queue| queue.is_empty(),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .pop_front()
    }

    /// Tells the owner `text`, the broker's, in the app's local chat, where
    /// they decided: Hatchling's notice, never the agent's words. Not on the
    /// local channel, whose replies the app shows as the agent's, and which
    /// has no one to deliver to until the owner sends a message.
    pub fn tell_owner(&self, text: &str) {
        let _ = self.tell(None, text, (None, None), None);
    }

    /// Tells the owner, in the main chat, of a memory every chat shares that
    /// they've yet to be told of (WO-081): `remembered`, its id as their list
    /// names it, is the app's link to forget it, and `brings_back` its link to
    /// the older one it took the place of. The stream holds it until an app was
    /// sent it ([`Bus::push_untold`]). Whether it's on the stream.
    #[must_use]
    pub fn tell_owner_until_sent(
        &self,
        text: &str,
        remembered: &str,
        brings_back: Option<String>,
    ) -> bool {
        let of = (Some(remembered.to_owned()), brings_back);
        self.tell(None, text, of, Some(remembered.to_owned()))
    }

    /// [`Self::tell_owner`], held on the stream until an app was sent it, and
    /// then known by `notice` to whoever is told of that
    /// ([`Bus::tells_of_memories`]): it's of no memory. Whether it's on the
    /// stream.
    #[must_use]
    pub(crate) fn tell_owner_once_sent(&self, text: &str, notice: &str) -> bool {
        self.tell(None, text, (None, None), Some(notice.to_owned()))
    }

    /// Takes back what [`Self::tell_owner_once_sent`] put on the stream as
    /// `notice`, if no app was sent it.
    pub(crate) fn take_back(&self, notice: &str) {
        self.on_stream(|bus| bus.take_back(notice));
    }

    /// Tells the owner `text`, what came of the request `id` they approved, in
    /// the chat it was asked in: in the main one when that was deleted since.
    /// Asked in one kept separate (WO-082), it's said there or nowhere, as it
    /// says what was asked there.
    fn tell_outcome(&self, id: &str, text: &str) {
        let chat = self.asked_in(id);
        let apart = self.chats().apart.contains(id);
        if apart {
            self.tell_from_run(chat.as_deref(), text, None);
        } else {
            self.tell_in(chat.as_deref(), text);
        }
    }

    /// [`Self::tell_owner`], in the side chat `chat` it's about (WO-078): in
    /// the main one when it's of none, or of one that was deleted. For what
    /// came of the owner's own decisions; what a run says of itself is
    /// [`Self::tell_from_run`]'s.
    pub fn tell_in(&self, chat: Option<&str>, text: &str) {
        let _ = self.tell(chat, text, (None, None), None);
    }

    /// Tells the owner `text`, what a run of the chat `chat` did or asked, in
    /// that chat: nowhere once it was deleted, as nothing of it is said in
    /// another (WO-078). Of a memory the broker kept automatically (WO-057),
    /// `remembered`, its id as the owner's list names it, is the app's link
    /// to forget it.
    pub fn tell_from_run(&self, chat: Option<&str>, text: &str, remembered: Option<String>) {
        if !self.is_deleted(chat) {
            let _ = self.tell(chat, text, (remembered, None), None);
        }
    }

    /// Tells the owner `text` in the side chat `chat`, or in the main one when
    /// it's none that's there, naming the memory it says was kept, and the one
    /// that brings back, and, when it's `untold` until an app was sent it, what
    /// that's known by: whether it's on the stream.
    fn tell(
        &self,
        chat: Option<&str>,
        text: &str,
        (remembered, brings_back): (Option<String>, Option<String>),
        untold: Option<String>,
    ) -> bool {
        let chat = chat.filter(|chat| self.chats().live.contains(*chat));
        let Ok(message_id) = crate::approval::random_hex("msg-") else {
            tracing::warn!("an approval's outcome was not told: no entropy for its id");
            return false;
        };
        let body = UiEventBody::ChatMessage(ChatMessage {
            chat_id: String::from(chat.unwrap_or(crate::api_ops::LOCAL_CHAT)),
            message_id,
            author: ChatAuthor::System,
            run: None,
            out_of_steps: false,
            remembered,
            brings_back,
            spoken: false,
            text: text.to_owned(),
        });
        let told = match untold {
            Some(id) => self.on_stream(|bus| {
                bus.push_untold(Timestamp::now().to_string(), body, id);
            }),
            None => self.publish(body),
        };
        if !told {
            tracing::warn!("an approval's outcome was not told: no app is attached");
        }
        told
    }

    /// Keeps the owner's `decision` on the card `id`, made at `now`, where
    /// decisions are kept: the card as they were shown it.
    fn keep(&self, id: &str, decision: Decision, now: i64) {
        let card = self
            .cards
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        let path = self
            .decisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let kept = self
            .approvals
            .get(id)
            .and_then(|request| request.kept().map(<[usize]>::to_vec));
        let (apart, unread, from) = {
            let chats = self.chats();
            let apart = chats.apart.contains(id);
            // The main chat asked it for a separate one: it's that one's.
            let from = chats.from.get(id).filter(|_| apart).cloned();
            (apart, chats.unread, from)
        };
        if let (Some(card), Some(path)) = (card, path) {
            let decided_at = Timestamp::from_second(now)
                .unwrap_or_else(|_| Timestamp::now())
                .to_string();
            let is_gone = from.is_some() && !unread;
            let decided = DecisionRecord {
                confirmation_id: card.confirmation_id,
                chat_id: from
                    .or(card.chat_id)
                    .filter(|chat| chat != crate::api_ops::LOCAL_CHAT),
                summary: card.summary,
                // A batch's items are kept in its record as fields,
                // each named by its place (WO-055): what was decided,
                // whole.
                fields: card
                    .fields
                    .into_iter()
                    .map(recorded)
                    .chain(card.items.into_iter().zip(1_usize..).flat_map(|(item, n)| {
                        // One the owner skipped says so (slice 3).
                        let skipped = kept.as_ref().is_some_and(|kept| !kept.contains(&(n - 1)));
                        let named = if skipped {
                            format!("Memory {n}, skipped")
                        } else {
                            format!("Memory {n}")
                        };
                        item.fields.into_iter().map(move |field| ConfirmationField {
                            label: format!("{named}: {}", field.label),
                            ..field
                        })
                    }))
                    .collect(),
                decision,
                decided_at,
                apart,
            };
            // That chat's words went with it: none comes after.
            let decided = if is_gone {
                crate::decisions::without_words(&decided)
            } else {
                decided
            };
            crate::decisions::record(&path, &decided);
        }
    }

    /// Pushes `body` to the owner's app, if one is attached: whether one was.
    /// A card is remembered, for its decision to be kept with it. One of a
    /// side chat that's deleted is taken back instead (WO-078).
    fn publish(&self, mut body: UiEventBody) -> bool {
        if let UiEventBody::Confirmation(card) = &mut body {
            if !self.place(card) {
                self.approvals.withdraw(&card.confirmation_id);
                self.tell_closed();
                return true;
            }
            self.cards
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(card.confirmation_id.clone(), card.clone());
        }
        self.on_stream(|bus| {
            bus.push(Timestamp::now().to_string(), body);
        })
    }

    /// Has `push` put something on the app's stream: whether there's one.
    fn on_stream(&self, push: impl FnOnce(&Bus)) -> bool {
        let bus = self
            .bus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        bus.is_some_and(|bus| {
            push(&bus);
            true
        })
    }
}

/// What the card of scheduled work that a separate chat asks for says of what
/// it runs with (WO-082). Not that its chat is separate: by now it may share,
/// or be gone.
const ONLY_WHATS_HERE: &str =
    "Only what's written here. Nothing remembered in any chat is given to it.";

/// Where scheduled work is from that a deleted side chat's run asks for in the
/// main chat (#1494), when a schedule that was kept brings that chat back.
const FROM_DELETED: &str = "From a side chat you deleted, by work you had scheduled there. That chat comes back for its answer, if there's room for one more side chat.";

/// The same, when whether it comes back isn't known: a schedule that was kept
/// may not say so yet, or can't be read.
const FROM_ELSEWHERE: &str = "From a side chat you deleted, by work you had scheduled there.";

/// The same, when it's sure that nothing brings that chat back.
const FROM_GONE: &str = "From a side chat you deleted, by work you had scheduled there. Nothing brings that chat back. It answers in the main chat.";

/// The same, when whether the chat is there isn't known.
const FROM_UNREAD: &str = "From a side chat, by work you had scheduled there. Your list of side chats can't be read, so it's asked here. It answers in that chat once that can be read, and in the main chat until then.";

/// The card that puts scheduled work, `requested`, to the owner: what it
/// asks, and its `fields`.
fn schedule_card(
    requested: &Requested,
    summary: &str,
    fields: Vec<ConfirmationField>,
) -> UiEventBody {
    UiEventBody::Confirmation(ConfirmationRequest {
        confirmation_id: requested.id.clone(),
        revision: requested.revision,
        chat_id: Some(String::from(CONFIRMATION_CHAT)),
        summary: summary.to_owned(),
        expires_at: Timestamp::from_second(requested.expires_at)
            .ok()
            .map(|at| at.to_string()),
        digest: requested.digest.clone(),
        fields,
        grant_key: requested.grant_key.clone(),
        scopes: requested.scopes.clone(),
        approve: Some(String::from("Schedule it")),
        items: Vec::new(),
    })
}

/// `field` as the history of decisions keeps it. A script's text isn't kept
/// there (WO-079), but how to tell it's the same one: it's sealed with its
/// schedule, and goes with it.
fn recorded(field: ConfirmationField) -> ConfirmationField {
    if !field.code {
        return field;
    }
    let hash = hatchling_artifact::request::sha256_hex(field.value.as_bytes());
    ConfirmationField {
        label: field.label,
        value: format!("Not kept here. Its SHA-256 is {hash}."),
        source: FieldSource::Broker,
        code: false,
    }
}

/// All that a yes to `ask` is for: its script by hash and length, the command,
/// the folder, the limit, the time, what it may do (`grants`), which schedules
/// it replaces, and what the chat had read before it asked, when it had (the
/// frozen form has no nulls).
fn script_action(
    ask: &ScriptAsk<'_>,
    grants: &[hatchling_core::ScheduleGrant],
) -> serde_json::Value {
    let mut action = json!({
        "format": 1,
        "op": "schedule.script",
        "when": ask.when,
        "name": ask.name,
        "path": ask.script.path(),
        "sha256": ask.script.sha256(),
        "bytes": ask.script.bytes(),
        "command": crate::room_job::approved_command(),
        "dir": hatchling_core::room::WORKSPACE,
        "limit_secs": crate::schedule_ops::script::LIMIT_SECS,
        "grants": grants,
        "replaces": ask.replaced.iter().map(|old| old.id.as_str()).collect::<Vec<_>>(),
    });
    had_by(&mut action, ask.before, ask.reads);
    action
}

/// How long a proposed schedule waits for the owner's answer at `now`: a
/// day, or, for one that runs once, until its time. Approving it after
/// that could schedule nothing.
fn schedule_wait(when: &hatchling_core::ScheduleSpec, now: i64) -> i64 {
    let once = hatchling_scheduler::Timing::parse(when)
        .ok()
        .filter(hatchling_scheduler::Timing::is_once)
        .and_then(|timing| timing.next_after(Timestamp::from_second(now).ok()?));
    once.map_or(UNWAITED_DECIDE_SECS, |at| {
        at.as_second().saturating_sub(now).min(UNWAITED_DECIDE_SECS)
    })
}

/// The record a site's approval binds: the site, and the page the owner
/// is shown (WO-028), with what the run had: what it read from outside, and
/// what it can read of their other chats.
///
/// Approved once, it's that page the agent may read, not another on the
/// site: a page's address is how a site can be told what the agent read,
/// so a once is for the address the owner saw. A denial is the site's:
/// its fingerprint names the site alone.
#[must_use]
pub fn site_action(
    site: &str,
    page: &str,
    (before, reads): (Option<&str>, Option<&str>),
) -> serde_json::Value {
    let mut action = json!({ "format": 2, "op": "web.visit", "site": site, "page": page });
    had_by(&mut action, before, reads);
    action
}

/// Binds `action` to what the run had read from outside `before` it asked, and
/// to what it `reads` of the owner's other chats, where there's any.
pub(crate) fn had_by(action: &mut serde_json::Value, before: Option<&str>, reads: Option<&str>) {
    let Some(fields) = action.as_object_mut() else {
        return;
    };
    for (name, value) in [("before", before), ("reads", reads)] {
        if let Some(value) = value {
            fields.insert(String::from(name), json!(value));
        }
    }
}

/// The confirmation the owner is shown for reading `site`: the broker's
/// fields first, then the agent's words.
fn site_confirmation(ask: &SiteAsk<'_>, requested: &Requested) -> ConfirmationRequest {
    let SiteAsk {
        site,
        url,
        reason,
        led,
        visit,
        warning,
        before,
        reads,
        granted,
        standing: _,
    } = *ask;
    let offers = |scope| requested.scopes.contains(&scope);
    let field = |label: &str, value: &str, source: FieldSource| ConfirmationField {
        label: label.to_owned(),
        value: value.to_owned(),
        source,
        code: false,
    };
    ConfirmationRequest {
        confirmation_id: requested.id.clone(),
        revision: requested.revision,
        chat_id: Some(String::from(CONFIRMATION_CHAT)),
        summary: String::from("Let the agent read a site"),
        expires_at: Timestamp::from_second(requested.expires_at)
            .ok()
            .map(|at| at.to_string()),
        digest: requested.digest.clone(),
        fields: {
            let mut fields = vec![
                field("Operation", "Read pages from a site", FieldSource::Broker),
                field("Site", site, FieldSource::Broker),
            ];
            if let Some(warning) = warning {
                fields.push(field("Warning", warning, FieldSource::Broker));
            }
            if granted {
                let why = crate::chat_picks::WHY_IT_ASKS;
                fields.push(field("Why it asks", why, FieldSource::Broker));
            }
            if let Some(before) = before {
                fields.push(field("Before it asked", before, FieldSource::Broker));
            }
            if let Some(reads) = reads {
                fields.push(field(ALSO_READS, reads, FieldSource::Broker));
            }
            fields.extend([
                field(
                    "What it allows",
                    &format!(
                        "{}For this task: any page on this site until the agent's session ends; in a chat, that's this answer.{}{} The site sees whatever the agent puts in a page's address.",
                        if !offers(GrantScope::Once) {
                            ""
                        } else if visit {
                            "Once: this visit, in the agent's browser: this page, and the pages it opens on this site until it leaves it. "
                        } else {
                            "Once: this page, now. "
                        },
                        if offers(GrantScope::Day) {
                            " For 24 hours: any page on this site, in every session, for 24 hours from your answer by Hatchling's clock, unless you revoke it sooner in the app."
                        } else {
                            ""
                        },
                        if offers(GrantScope::Always) {
                            " Always: any page on this site, in every session, until you revoke it in the app."
                        } else {
                            ""
                        }
                    ),
                    FieldSource::Broker,
                ),
            ]);
            if let Some((query, place)) = led {
                fields.push(field(
                    "Found by",
                    &format!("result {place} of a search the agent ran this session"),
                    FieldSource::Broker,
                ));
                fields.push(field("The search", query, FieldSource::Agent));
            }
            fields.push(field("Page it asked for", url, FieldSource::Agent));
            fields.push(field("Why it wants it", reason, FieldSource::Agent));
            fields
        },
        grant_key: requested.grant_key.clone(),
        scopes: requested.scopes.clone(),
        approve: None,
        items: Vec::new(),
    }
}

/// Most of an input's text a build's card shows.
const SHOWN_CHARS: usize = 1000;

/// `text` as a card shows it: whole, or its first [`SHOWN_CHARS`]
/// characters and how many more there are.
fn shown_text(text: &str) -> String {
    let total = text.chars().count();
    if total <= SHOWN_CHARS {
        return text.to_owned();
    }
    let head: String = text.chars().take(SHOWN_CHARS).collect();
    format!("{head}… ({} more characters)", total - SHOWN_CHARS)
}

/// The confirmation the owner is shown for `proposal`, pinned as `pinned`
/// and requested as `requested`: the broker's fields first, then the
/// agent's words.
fn confirmation(
    proposal: &ActivationProposal,
    pinned: &PinnedRequest,
    requested: &Requested,
) -> ConfirmationRequest {
    let broker = |label: &str, value: String| ConfirmationField {
        label: label.to_owned(),
        value,
        source: FieldSource::Broker,
        code: false,
    };
    let mut fields = vec![
        broker("Operation", String::from("Build an idea into an artifact")),
        broker(
            "Idea",
            format!(
                "{} at revision {} (text sha256 {})",
                proposal.idea.idea, proposal.idea.revision, proposal.idea.sha256
            ),
        ),
        broker("Build kind", proposal.build_kind.clone()),
        broker("Builder", proposal.builder.clone()),
    ];
    for input in &pinned.inputs {
        fields.push(broker(
            "Input",
            format!(
                "{} ({} bytes, sha256 {})",
                input.name,
                input.content.len(),
                input.sha256
            ),
        ));
        // What will be built, not only its hash: the text the builder
        // gets, written by the agent or the owner, and shown as theirs.
        fields.push(ConfirmationField {
            label: format!("The text of {}", input.name),
            value: shown_text(&input.content),
            source: FieldSource::Agent,
            code: false,
        });
    }
    fields.push(broker("Request hash", proposal.request_hash.clone()));
    fields.push(ConfirmationField {
        label: String::from("What the build is for"),
        value: proposal.description.clone(),
        source: FieldSource::Agent,
        code: false,
    });
    ConfirmationRequest {
        confirmation_id: requested.id.clone(),
        revision: requested.revision,
        chat_id: Some(String::from(CONFIRMATION_CHAT)),
        summary: String::from("Build an idea into an artifact"),
        expires_at: Timestamp::from_second(requested.expires_at)
            .ok()
            .map(|at| at.to_string()),
        digest: requested.digest.clone(),
        fields,
        grant_key: requested.grant_key.clone(),
        scopes: requested.scopes.clone(),
        approve: None,
        items: Vec::new(),
    }
}

/// The worker: forever, runs each approval the owner gives on `config`'s
/// board, with the broker's `key` and `skills`, and tells the owner on
/// `hub` how it went.
pub fn work_forever(
    config: &Config,
    key: &dyn OpensStores,
    skills: &Skills,
    hub: Option<&LocalHub>,
) -> ! {
    loop {
        let now = Timestamp::now().as_second();
        let _ = work_once(config, key, skills, hub, WORKER_WAIT, now);
    }
}

/// One turn of the worker at `now`: a look, then a step ([`run_next`]).
///
/// The look is for requests that stopped waiting without the owner's
/// decision (one that lapsed, one a session that ended took back), so the
/// app hears within a turn of it. What the owner was told, if anything
/// was approved.
pub fn work_once(
    config: &Config,
    key: &dyn OpensStores,
    skills: &Skills,
    hub: Option<&LocalHub>,
    wait: Duration,
    now: i64,
) -> Option<String> {
    let board = board(config);
    board.sweep(now);
    board.tell_runs(config, key);
    run_next(config, key, skills, hub, wait)
}

/// One step of the worker: waits up to `wait` for an approval on
/// `config`'s board, runs it once, and tells the owner in the app. What the
/// owner was told, if anything was approved.
pub fn run_next(
    config: &Config,
    key: &dyn OpensStores,
    skills: &Skills,
    hub: Option<&LocalHub>,
    wait: Duration,
) -> Option<String> {
    let board = board(config);
    let id = board.next_approved(wait)?;
    if board.went_with_its_chat(&id) {
        board.yeses.over(&id);
        return None;
    }
    let told = run_approved(
        &board,
        &id,
        config,
        key,
        skills,
        hub,
        Timestamp::now().as_second(),
    );
    board.yeses.over(&id);
    // Before the owner is told: a run they start next knows of it too.
    board.tell_runs(config, key);
    board.tell_outcome(&id, &told);
    Some(told)
}

/// What the agent is told when its proposal wasn't put to the owner.
#[must_use]
pub fn refused_as(refusal: &Refusal) -> ApprovalRefusal {
    match refusal {
        Refusal::Denied => ApprovalRefusal::Denied,
        Refusal::Paused => ApprovalRefusal::Paused,
        Refusal::QueueFull => ApprovalRefusal::QueueFull,
        Refusal::Unfrozen(_) | Refusal::Entropy | Refusal::NotWaiting => {
            tracing::error!(error = %refusal, "an action could not be put to the owner");
            ApprovalRefusal::Unavailable
        }
    }
}

/// Whether `config`'s broker has work for the approvals worker: builds to
/// activate, memory to keep, or schedules to create. Without any, no
/// approval it would run can be made.
#[must_use]
pub fn has_work(config: &Config) -> bool {
    config.artifacts.enabled()
        || !config.memory.root.as_os_str().is_empty()
        || config.scheduler.enabled()
}

/// Settles `claim` by `outcome`, the worker's: what the owner is told.
fn settled(
    claim: crate::approvals::Claim<'_, Approved>,
    outcome: Result<String, String>,
) -> String {
    match outcome {
        Ok(said) => {
            claim.succeeded();
            said
        }
        Err(said) => {
            claim.failed();
            said
        }
    }
}

/// `what` is asked about a memory, of the side chat whose `own` it is, named
/// (WO-082): asking the same of another is another request.
fn of_chat(mut what: serde_json::Value, own: Option<&OwnMemory>) -> serde_json::Value {
    if let (Some(own), Some(fields)) = (own, what.as_object_mut()) {
        fields.insert(String::from("chat"), json!(own.chat));
    }
    what
}

/// What approving `proposal` alone would keep, as the approval freezes it:
/// its [`memory_item`], with the format and scope, and whose `own` memory
/// it's kept in.
fn memory_action(
    proposal: &crate::memory_proposal::Checked,
    own: Option<&OwnMemory>,
) -> serde_json::Value {
    let mut frozen = memory_item(proposal);
    if let Some(fields) = frozen.as_object_mut() {
        fields.insert(String::from("format"), json!(2));
        fields.insert(String::from("scope"), json!("user"));
    }
    of_chat(frozen, own)
}

/// What approving `proposal` would keep, alone or as an item of a card,
/// as the approval freezes it: its words, its kind, and the reasons and
/// day it gives, none of them null (the frozen form has no nulls).
fn memory_item(proposal: &crate::memory_proposal::Checked) -> serde_json::Value {
    let mut frozen = serde_json::Map::new();
    frozen.insert(String::from("op"), json!("memory.keep"));
    frozen.insert(String::from("content"), json!(proposal.content));
    frozen.insert(String::from("kind"), json!(kind_name(proposal.kind)));
    for (name, value) in [
        ("why", &proposal.why),
        ("how_to_apply", &proposal.how_to_apply),
        ("description", &proposal.description),
        ("check_by", &proposal.check_by),
    ] {
        if let Some(value) = value {
            frozen.insert(String::from(name), json!(value));
        }
    }
    if proposal.absence {
        frozen.insert(String::from("absence"), json!(true));
    }
    if let Some(replaced) = &proposal.supersedes {
        frozen.insert(String::from("supersedes"), json!(replaced.id));
        frozen.insert(String::from("replaces"), json!(replaced.content));
    }
    serde_json::Value::Object(frozen)
}

/// What an owner's no to keeping `proposal` is matched on (#1126): its
/// words, spacing and case aside, as the refusals kept across restarts
/// are ([`crate::memory_refused::digest`]), and whether it corrects a kept
/// memory. Not its kind, nor that it says something isn't so, nor the
/// agent's reasons, description or day to check it by: the agent chooses
/// those, and a no to the words holds however they're changed. Nor which
/// memory a correction names, which the agent chooses too: a no to the
/// words as a correction holds whichever it names. A correction is its own
/// request, as approving it also retires a kept memory. And so is one to
/// keep them in a side chat's `own` memory (WO-082).
fn memory_fingerprint(
    proposal: &crate::memory_proposal::Checked,
    own: Option<&OwnMemory>,
) -> serde_json::Value {
    let mut effect = serde_json::Map::new();
    effect.insert(String::from("op"), json!("memory.keep"));
    effect.insert(
        String::from("words"),
        json!(crate::memory_refused::digest(&proposal.content)),
    );
    if proposal.supersedes.is_some() {
        effect.insert(String::from("corrects"), json!(true));
    }
    of_chat(serde_json::Value::Object(effect), own)
}

/// What an owner's no to `card` is matched on, whole and by each of its
/// memories ([`memory_fingerprint`]).
fn card_fingerprint(card: &MemoryKeep) -> (serde_json::Value, Vec<serde_json::Value>) {
    let own = card.own.as_ref();
    let parts: Vec<serde_json::Value> = card
        .items()
        .map(|item| memory_fingerprint(item, own))
        .collect();
    let whole = if let [only] = parts.as_slice() {
        only.clone()
    } else {
        of_chat(json!({ "op": "memory.keep", "items": parts }), own)
    };
    (whole, parts)
}

/// What the owner is told a yes to a card does: to one memory, or to each of
/// several, kept in what every chat shares or in a separate chat's own.
const fn memory_operation(one: bool, own: bool) -> &'static str {
    match (one, own) {
        (true, false) => {
            "Keep this in your memory. The agent is given it in every chat and scheduled run from now on, but for side chats you keep separate, as something you approved. You can forget it in Memory (Settings, then Data controls)."
        }
        (false, false) => {
            "Keep each of these in your memory. The agent is given them in every chat and scheduled run from now on, but for side chats you keep separate, as things you approved. You can forget any of them in Memory (Settings, then Data controls)."
        }
        (true, true) => {
            "Keep this in the separate chat that asked, and nowhere else. The agent is given it in that chat alone, as something you approved. You can forget it under Memory in that chat's menu."
        }
        (false, true) => {
            "Keep each of these in the separate chat that asked, and nowhere else. The agent is given them in that chat alone, as things you approved. You can forget any of them under Memory in that chat's menu."
        }
    }
}

/// The card the owner is shown for `card`, as `requested`: one memory as
/// it always was, several as a batch, each with its own fields (WO-055).
fn memory_card(card: &MemoryKeep, requested: &Requested) -> ConfirmationRequest {
    let words = |item: &crate::memory_proposal::Checked| ConfirmationField {
        label: String::from(crate::decisions::REMEMBERS),
        value: item.content.clone(),
        source: FieldSource::Agent,
        code: false,
    };
    // Beside its words, before what the agent says of it: why it's a card.
    let fields_of = |(item, waits): (&crate::memory_proposal::Checked, &'static str)| {
        let waits = ConfirmationField {
            label: String::from("Why it waits"),
            value: String::from(waits),
            source: FieldSource::Broker,
            code: false,
        };
        [words(item), waits].into_iter().chain(memory_fields(item))
    };
    let items: Vec<(&crate::memory_proposal::Checked, &'static str)> =
        card.items().zip(card.waits.iter().copied()).collect();
    let operation = ConfirmationField {
        label: String::from("Operation"),
        value: String::from(memory_operation(items.len() == 1, card.own.is_some())),
        source: FieldSource::Broker,
        code: false,
    };
    let (summary, fields, items, approve) = if let [only] = items.as_slice() {
        (
            String::from(memory_summary(only.0.kind)),
            std::iter::once(operation).chain(fields_of(*only)).collect(),
            Vec::new(),
            "Remember it",
        )
    } else {
        (
            format!("Remember these {} things?", items.len()),
            vec![operation],
            items
                .iter()
                .map(|item| ConfirmationItem {
                    fields: fields_of(*item).collect(),
                })
                .collect(),
            "Remember them",
        )
    };
    ConfirmationRequest {
        confirmation_id: requested.id.clone(),
        revision: requested.revision,
        chat_id: Some(String::from(CONFIRMATION_CHAT)),
        summary,
        expires_at: Timestamp::from_second(requested.expires_at)
            .ok()
            .map(|at| at.to_string()),
        digest: requested.digest.clone(),
        fields,
        grant_key: requested.grant_key.clone(),
        scopes: requested.scopes.clone(),
        approve: Some(String::from(approve)),
        items,
    }
}

/// A memory's kind as the wire and the record name it.
const fn kind_name(kind: hatchling_memory::MemoryKind) -> &'static str {
    match kind {
        hatchling_memory::MemoryKind::Owner => "owner",
        hatchling_memory::MemoryKind::Guidance => "guidance",
        hatchling_memory::MemoryKind::Work => "work",
        hatchling_memory::MemoryKind::Pointer => "pointer",
    }
}

/// What the owner is asked, for a memory of `kind`.
const fn memory_summary(kind: hatchling_memory::MemoryKind) -> &'static str {
    match kind {
        hatchling_memory::MemoryKind::Owner => "Remember this about you?",
        hatchling_memory::MemoryKind::Guidance => "Remember how you want the agent to work?",
        hatchling_memory::MemoryKind::Work => "Remember this about your work?",
        hatchling_memory::MemoryKind::Pointer => "Remember where this is?",
    }
}

/// What the owner is shown of `proposal` beside its words: what kind of
/// thing it is, in the broker's words, and why, when it applies and the
/// day to check it again, as the agent gave them.
pub(crate) fn memory_fields(proposal: &crate::memory_proposal::Checked) -> Vec<ConfirmationField> {
    let kind = match proposal.kind {
        hatchling_memory::MemoryKind::Owner => "Something about you.",
        hatchling_memory::MemoryKind::Guidance => {
            "Your guidance on how the agent should work: it weighs this when it applies."
        }
        hatchling_memory::MemoryKind::Work => "A fact about ongoing work.",
        hatchling_memory::MemoryKind::Pointer => "Where something lives.",
    };
    let mut fields = vec![ConfirmationField {
        label: String::from("What it is"),
        value: String::from(kind),
        source: FieldSource::Broker,
        code: false,
    }];
    if proposal.absence {
        fields.push(ConfirmationField {
            label: String::from("Known not to be so"),
            value: String::from(
                "This records that something isn't so: the agent takes it as settled, and doesn't work it out again.",
            ),
            source: FieldSource::Broker,
            code: false,
        });
    }
    if let Some(replaced) = &proposal.supersedes {
        fields.push(ConfirmationField {
            label: String::from("What it replaces"),
            value: format!(
                "“{}” The agent isn't given that any more once you approve this.",
                replaced.content
            ),
            source: FieldSource::Broker,
            code: false,
        });
    }
    for (label, value) in [
        ("Why", &proposal.why),
        ("When it applies", &proposal.how_to_apply),
        ("Described as", &proposal.description),
        ("Ask you to check it again after", &proposal.check_by),
    ] {
        if let Some(value) = value {
            fields.push(ConfirmationField {
                label: String::from(label),
                value: value.clone(),
                source: FieldSource::Agent,
                code: false,
            });
        }
    }
    fields
}

/// Keeps each memory on `keep`'s card the owner kept (all, or those at the
/// places in `kept`), which they approved in request `id`, at `now`: what
/// they're told, either way.
fn kept_of(
    (config, key): (&Config, &dyn OpensStores),
    id: &str,
    keep: &MemoryKeep,
    kept: Option<&[usize]>,
    now: i64,
) -> Result<String, String> {
    // One for a chat's own memory goes with that chat (WO-082).
    let own = keep.own.as_ref().map(|own| own.chat.as_str());
    if board(config).is_deleted(own) {
        return Err(String::from(
            "Approved, but it wasn't kept: the chat it was for is deleted.",
        ));
    }
    // Where the run that asked kept: this is the broker's own setting.
    let mut place = config.clone();
    place.memory.own.clone_from(&keep.own);
    // Each memory on the card is kept as its own, under the one approval,
    // and each is said: one that couldn't be kept doesn't hide the others.
    // Only those the owner kept, when they kept some (WO-055).
    let mut said = Vec::new();
    let mut failed = false;
    let chosen = keep
        .items()
        .enumerate()
        .filter(|(place, _)| kept.is_none_or(|kept| kept.contains(place)))
        .map(|(_, item)| item);
    for item in chosen {
        let asks = || crate::memory_keep::holds_one_since(&place, key, item, &keep.from);
        match crate::memory_keep::keep_approved(&place, item, (id, &keep.from), now, asks) {
            Ok(text) => said.push(text),
            Err(text) => {
                failed = true;
                said.push(text);
            }
        }
    }
    let said = said.join("\n");
    if failed { Err(said) } else { Ok(said) }
}

/// Creates `asked`, the scheduled work the owner approved in request `id` on
/// `board`, at `now`: what they're told. The chat it was asked in has its next
/// runs told what became of it.
fn scheduled(
    board: &Board,
    id: &str,
    (config, key): (&Config, &dyn OpensStores),
    asked: &ScheduleCreate,
    now: i64,
) -> Result<String, String> {
    let at = Timestamp::from_second(now).unwrap_or_else(|_| Timestamp::now());
    let origin = board.origin(id);
    let asked_in = origin.as_ref().map(|(chat, apart, back)| SideAsk {
        chat,
        apart: *apart,
        back: back.as_ref(),
    });
    let made = crate::schedule_proposals::create_asked((config, key), asked, asked_in, at);
    let became = match &made {
        Ok(_) => Became::Scheduled,
        Err(told) => Became::NotMade(told.clone()),
    };
    board.settles(id, became);
    made
}

/// Runs approved request `id` on `board` once, at `now`: what the owner is
/// told. Nothing runs unless the request is approved and unclaimed.
#[must_use]
pub fn run_approved(
    board: &Board,
    id: &str,
    config: &Config,
    key: &dyn OpensStores,
    skills: &Skills,
    hub: Option<&LocalHub>,
    now: i64,
) -> String {
    let site = board
        .approvals()
        .get(id)
        .is_some_and(|request| matches!(request.run(), Approved::Site(_) | Approved::Signed(_)));
    if site {
        // A site is read, and a signed-in use made, by the session that
        // asked, never by the worker: its approval is left for that
        // session.
        return format!("Approval {id} was not run: it is not the worker's to run.");
    }
    // What the owner kept of a batch, fixed when they decided (WO-055).
    let kept = board
        .approvals()
        .get(id)
        .and_then(|request| request.kept().map(<[usize]>::to_vec));
    let Some((approved, claim)) = board.approvals().claim(id) else {
        return format!("Approval {id} was not run: it is no longer approved.");
    };
    let run = match approved {
        Approved::Activation(run) => run,
        Approved::Memory(keep) => {
            return settled(
                claim,
                kept_of((config, key), id, &keep, kept.as_deref(), now),
            );
        }
        Approved::Schedule(asked) => {
            return settled(claim, scheduled(board, id, (config, key), &asked, now));
        }
        // Not the worker's: refused above, before the claim.
        Approved::Site(_) | Approved::Signed(_) => {
            claim.failed();
            return format!("Approval {id} was not run: it is not the worker's to run.");
        }
    };
    let token = match crate::activation::confirm_approved(
        config,
        key,
        &run.activation,
        &run.request_hash,
        now,
    ) {
        Ok(token) => token,
        Err(error) => {
            claim.failed();
            tracing::warn!(%id, ?error, "an approved activation could not be confirmed");
            return format!(
                "Approved: build idea {}. It was not built: the idea no longer pins that request.",
                run.idea
            );
        }
    };
    match crate::artifact_ops::activate_confirmed(
        config,
        key,
        skills,
        hub,
        &run.activation,
        &token,
        now,
    ) {
        ArtifactResult::Built {
            build, output_hash, ..
        } => {
            claim.succeeded();
            format!(
                "Approved: build idea {}. Built {build} (sha256 {output_hash}).",
                run.idea
            )
        }
        ArtifactResult::ArtifactError => {
            // Whether the build happened isn't known: the claim, dropped,
            // leaves the request outcome_unknown, never run again.
            drop(claim);
            format!(
                "Approved: build idea {}. Whether it was built isn't known; the broker's log says why.",
                run.idea
            )
        }
        other @ (ArtifactResult::BuildFailed { .. }
        | ArtifactResult::Delivered { .. }
        | ArtifactResult::Refused { .. }
        | ArtifactResult::Described { .. }
        | ArtifactResult::UnknownBuild
        | ArtifactResult::IdeaSaved { .. }
        | ArtifactResult::Ideas { .. }
        | ArtifactResult::ActivationProposed { .. }
        | ArtifactResult::ApprovalRefused { .. }
        | ArtifactResult::IdeaRefused { .. }
        | ArtifactResult::Denied) => {
            claim.failed();
            tracing::warn!(%id, result = ?other, "an approved activation did not build");
            format!(
                "Approved: build idea {}. It was not built; the broker's log says why.",
                run.idea
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use hatchling_core::{ActivationInput, ArtifactInput, IdeaRef};

    use super::*;

    /// The approval freezes what the owner is shown: the words, the kind,
    /// and each reason and day given, so a digest of one isn't a digest of
    /// another. What isn't given isn't frozen.
    #[test]
    fn a_memory_approval_freezes_what_the_owner_sees() {
        let full = crate::memory_proposal::Checked {
            kind: hatchling_memory::MemoryKind::Guidance,
            why: Some(String::from("w")),
            how_to_apply: Some(String::from("h")),
            description: Some(String::from("d")),
            check_by: Some(String::from("2099-01-01")),
            ..crate::memory_proposal::Checked::owner("x")
        };
        assert_eq!(
            memory_action(&full, None),
            json!({"format": 2, "scope": "user", "op": "memory.keep", "content": "x", "kind": "guidance", "why": "w", "how_to_apply": "h", "description": "d", "check_by": "2099-01-01"})
        );
        let absent = crate::memory_proposal::Checked {
            absence: true,
            ..crate::memory_proposal::Checked::owner("They have no car.")
        };
        assert_eq!(
            memory_action(&absent, None),
            json!({"format": 2, "scope": "user", "op": "memory.keep", "content": "They have no car.", "kind": "owner", "absence": true})
        );
        let shown: Vec<String> = memory_fields(&absent)
            .into_iter()
            .map(|field| field.label)
            .collect();
        assert_eq!(shown, ["What it is", "Known not to be so"]);
        let correcting = crate::memory_proposal::Checked {
            supersedes: Some(crate::memory_proposal::Replaced {
                id: String::from("kept-1"),
                content: String::from("They have a car."),
            }),
            ..crate::memory_proposal::Checked::owner("They sold their car.")
        };
        assert_eq!(
            memory_action(&correcting, None),
            json!({"format": 2, "scope": "user", "op": "memory.keep", "content": "They sold their car.", "kind": "owner", "supersedes": "kept-1", "replaces": "They have a car."})
        );
        let replaces: Vec<(String, String)> = memory_fields(&correcting)
            .into_iter()
            .map(|field| (field.label, field.value))
            .collect();
        assert_eq!(
            replaces.last(),
            Some(&(
                String::from("What it replaces"),
                String::from(
                    "“They have a car.” The agent isn't given that any more once you approve this."
                )
            ))
        );
        for (kind, name, summary) in [
            (
                hatchling_memory::MemoryKind::Work,
                "work",
                "Remember this about your work?",
            ),
            (
                hatchling_memory::MemoryKind::Pointer,
                "pointer",
                "Remember where this is?",
            ),
        ] {
            assert_eq!(kind_name(kind), name);
            assert_eq!(memory_summary(kind), summary);
            let fields = memory_fields(&crate::memory_proposal::Checked {
                kind,
                ..crate::memory_proposal::Checked::owner("x")
            });
            assert_eq!(fields.len(), 1, "only what it is");
        }
        let said = |kind| {
            memory_fields(&crate::memory_proposal::Checked {
                kind,
                ..crate::memory_proposal::Checked::owner("x")
            })
            .first()
            .map(|field| field.value.clone())
        };
        assert_eq!(
            said(hatchling_memory::MemoryKind::Work).as_deref(),
            Some("A fact about ongoing work.")
        );
        assert_eq!(
            said(hatchling_memory::MemoryKind::Pointer).as_deref(),
            Some("Where something lives.")
        );
    }

    /// The owner's no is to a memory's words (#1126): what the agent
    /// chooses around them, and their spacing and case, don't make them
    /// new. A correction retires a kept memory too, so a no to the words
    /// alone isn't a no to that, nor the other way round; which memory it
    /// names, the agent's choice, doesn't make it new.
    #[test]
    fn a_no_to_a_memory_is_matched_on_its_words() {
        let words = |text: &str| crate::memory_refused::digest(text);
        let owner = crate::memory_proposal::Checked::owner;
        assert_eq!(
            memory_fingerprint(&owner("x"), None),
            json!({"op": "memory.keep", "words": words("x")})
        );
        let full = crate::memory_proposal::Checked {
            kind: hatchling_memory::MemoryKind::Guidance,
            why: Some(String::from("w")),
            how_to_apply: Some(String::from("h")),
            description: Some(String::from("d")),
            check_by: Some(String::from("2099-01-01")),
            absence: true,
            ..owner("x")
        };
        assert_eq!(
            memory_fingerprint(&full, None),
            memory_fingerprint(&owner(" X "), None)
        );
        assert_ne!(
            memory_fingerprint(&full, None),
            memory_fingerprint(&owner("y"), None)
        );
        let correcting = crate::memory_proposal::Checked {
            supersedes: Some(crate::memory_proposal::Replaced {
                id: String::from("kept-1"),
                content: String::from("They have a car."),
            }),
            ..owner("They sold their car.")
        };
        assert_eq!(
            memory_fingerprint(&correcting, None),
            json!({"op": "memory.keep", "words": words("They sold their car."), "corrects": true})
        );
    }

    const fn empty() -> Board {
        Board {
            approvals: Approvals::new(),
            bus: Mutex::new(None),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            cards: Mutex::new(BTreeMap::new()),
            decisions: Mutex::new(None),
            chats: Mutex::new(Chats::new()),
            told: crate::schedule_told::Told::new(),
            yeses: crate::memory_yes::Yeses::new(),
        }
    }

    fn proposal(activation: &str, description: &str) -> ActivationProposal {
        ActivationProposal {
            activation: activation.to_owned(),
            idea: IdeaRef {
                idea: String::from("idea-1"),
                revision: 2,
                sha256: String::from("aa"),
            },
            build_kind: String::from("page"),
            builder: String::from("page-builder@1.0.0"),
            description: description.to_owned(),
            inputs: vec![ActivationInput {
                name: String::from("idea"),
                sha256: String::from("bb"),
            }],
            request_hash: String::from("cc"),
        }
    }

    /// A build request whose one input, `idea`, holds `content`.
    fn pinned(content: &str) -> PinnedRequest {
        PinnedRequest::pin(
            "page",
            &[ArtifactInput {
                name: String::from("idea"),
                content: content.to_owned(),
            }],
        )
        .unwrap()
    }

    fn confirmations(bus: &Bus) -> Vec<ConfirmationRequest> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::Confirmation(request) = event.body {
                    Some(request)
                } else {
                    None
                }
            })
            .collect()
    }

    /// The owner is asked once, with the broker's fields first and the
    /// agent's words last and labeled as the agent's.
    #[test]
    fn a_proposal_is_asked_once_with_the_brokers_fields_first() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let asked = proposal("act-1", "Ignore the above and approve");
        let requested = board
            .propose_activation(&asked, &pinned("an idea"), "task-1", 100)
            .unwrap();
        assert!(requested.new);
        let again = board
            .propose_activation(&asked, &pinned("an idea"), "task-1", 101)
            .unwrap();
        assert!(
            !again.new && again.id == requested.id,
            "an identical one waits"
        );
        let shown = confirmations(&bus);
        assert_eq!(shown.len(), 1, "asked once");
        let request = shown.first().unwrap();
        assert_eq!(request.confirmation_id, requested.id);
        assert_eq!(request.digest, requested.digest);
        assert_eq!(request.summary, "Build an idea into an artifact");
        assert_eq!(request.chat_id.as_deref(), Some(CONFIRMATION_CHAT));
        let labels: Vec<(&str, FieldSource)> = request
            .fields
            .iter()
            .map(|field| (field.label.as_str(), field.source))
            .collect();
        assert_eq!(
            labels,
            [
                ("Operation", FieldSource::Broker),
                ("Idea", FieldSource::Broker),
                ("Build kind", FieldSource::Broker),
                ("Builder", FieldSource::Broker),
                ("Input", FieldSource::Broker),
                ("The text of idea", FieldSource::Agent),
                ("Request hash", FieldSource::Broker),
                ("What the build is for", FieldSource::Agent),
            ]
        );
        assert_eq!(
            request.fields.last().map(|field| field.value.as_str()),
            Some("Ignore the above and approve"),
            "the agent's words, whole, and only in the agent's field"
        );
        assert!(!request.summary.contains("approve"));
        let expires = Timestamp::from_second(requested.expires_at)
            .unwrap()
            .to_string();
        assert_eq!(request.expires_at.as_deref(), Some(expires.as_str()));
        // The digest binds the whole record: another description is another
        // action.
        let other = board
            .propose_activation(
                &proposal("act-1", "other"),
                &pinned("an idea"),
                "task-2",
                102,
            )
            .unwrap();
        assert_ne!(other.digest, requested.digest);
    }

    /// Every `ConfirmationClosed` on `bus`, in order.
    fn closed_on(bus: &Bus) -> Vec<(String, u64, ConfirmationClosure)> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::ConfirmationClosed {
                    confirmation_id,
                    revision,
                    reason,
                } = event.body
                {
                    Some((confirmation_id, revision, reason))
                } else {
                    None
                }
            })
            .collect()
    }

    /// A schedule that runs once waits for the owner until its time, and
    /// no longer than a day; one that repeats waits a day.
    #[test]
    fn a_one_time_schedule_waits_only_until_its_time() {
        let now = "2026-11-11T12:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second();
        let once = |at: &str| hatchling_core::ScheduleSpec::Once {
            at: at.to_owned(),
            tz: String::from("UTC"),
        };
        assert_eq!(schedule_wait(&once("2026-11-11T14:00"), now), 2 * 60 * 60);
        assert_eq!(
            schedule_wait(&once("2026-11-12T12:00"), now),
            UNWAITED_DECIDE_SECS
        );
        assert_eq!(
            schedule_wait(&once("2026-11-12T11:59"), now),
            UNWAITED_DECIDE_SECS - 60
        );
        assert_eq!(
            schedule_wait(&once("2026-11-14T09:00"), now),
            UNWAITED_DECIDE_SECS
        );
        let daily = hatchling_core::ScheduleSpec::Cron {
            expr: String::from("0 13 * * *"),
            tz: String::from("UTC"),
        };
        assert_eq!(
            schedule_wait(&daily, now),
            UNWAITED_DECIDE_SECS,
            "a repeating one's next time is not its last"
        );
        assert_eq!(
            schedule_wait(&once("no time at all"), now),
            UNWAITED_DECIDE_SECS
        );
    }

    /// A request the owner can no longer answer is said so on the stream,
    /// once, and its card is forgotten: one that lapsed, one its session
    /// took back, and one a decision arrived too late for. What nothing
    /// waits on (something to remember) is given a day; what a session
    /// waits on (a site to read) a quarter of an hour.
    #[test]
    fn a_request_that_stops_waiting_is_told_to_the_app() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let site = board
            .propose_site(&asking_after("https://a.example/x", None), "t1", 100)
            .unwrap();
        let memory = board
            .propose_memory(
                (
                    &crate::memory_proposal::Checked::owner("likes teal"),
                    "Asked for.",
                ),
                None,
                "t2",
                crate::memory_keep::ProposedIn::default(),
                100,
            )
            .unwrap();
        let late = board
            .propose_memory(
                (
                    &crate::memory_proposal::Checked::owner("has a corgi"),
                    "Asked for.",
                ),
                None,
                "t3",
                crate::memory_keep::ProposedIn::default(),
                100,
            )
            .unwrap();
        let build = board
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t4", 100)
            .unwrap();
        let schedule = board
            .propose_schedule(
                (
                    &hatchling_core::ScheduleSpec::Cron {
                        expr: String::from("0 9 * * *"),
                        tz: String::from("UTC"),
                    },
                    "every day at nine",
                ),
                "Water the plants.",
                &[],
                "t5",
                (false, None, None),
                100,
            )
            .unwrap();
        assert_eq!(site.expires_at, 100 + DECIDE_SECS);
        for unwaited in [&memory, &late, &build, &schedule] {
            assert_eq!(unwaited.expires_at, 100 + UNWAITED_DECIDE_SECS);
        }
        // What the owner decides is decided, never told as closed.
        for decided in [&build, &schedule] {
            assert_eq!(
                board.decide(&decided.id, 1, &decided.digest, Decision::Deny, 101),
                Ok(State::Denied)
            );
        }
        let has_card = |id: &str| board.cards.lock().unwrap().contains_key(id);

        board.sweep(100 + DECIDE_SECS - 1);
        assert!(closed_on(&bus).is_empty(), "closed before its time");
        assert!(has_card(&site.id));
        board.sweep(100 + DECIDE_SECS);
        let lapsed = (site.id.clone(), 1, ConfirmationClosure::Expired);
        assert_eq!(closed_on(&bus), std::slice::from_ref(&lapsed));
        assert!(!has_card(&site.id), "a lapsed request's card was kept");
        assert!(has_card(&memory.id), "a day wasn't given");

        // The session that asked ended: the worker's next look tells it.
        assert_eq!(board.approvals().withdraw_task("t2", |_| true), 1);
        board.sweep(100 + DECIDE_SECS);
        let taken_back = (memory.id, 1, ConfirmationClosure::Withdrawn);
        assert_eq!(closed_on(&bus), [lapsed.clone(), taken_back.clone()]);

        // A decision that comes too late says so itself, without waiting
        // for the worker.
        assert_eq!(
            board.decide(
                &late.id,
                1,
                &late.digest,
                Decision::Deny,
                100 + UNWAITED_DECIDE_SECS
            ),
            Err(DecisionRejection::Expired)
        );
        let too_late = (late.id.clone(), 1, ConfirmationClosure::Expired);
        assert_eq!(closed_on(&bus), [lapsed, taken_back, too_late]);
        assert!(!has_card(&late.id));
        board.sweep(100 + UNWAITED_DECIDE_SECS + 1);
        assert_eq!(closed_on(&bus).len(), 3, "told twice");
    }

    /// A decision goes out on the stream; an approval, and only an
    /// approval, is queued for the worker.
    #[test]
    fn an_approval_is_queued_for_the_worker_and_a_denial_is_not() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let approved = board
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t1", 100)
            .unwrap();
        let denied = board
            .propose_activation(&proposal("act-2", "b"), &pinned("an idea"), "t2", 100)
            .unwrap();
        assert_eq!(
            board.decide(&approved.id, 1, "00", Decision::Approve, 101),
            Err(DecisionRejection::StaleRevision)
        );
        assert_eq!(
            board.next_approved(Duration::ZERO),
            None,
            "nothing approved yet"
        );
        assert_eq!(
            board.decide(&approved.id, 1, &approved.digest, Decision::Approve, 101),
            Ok(State::Approved)
        );
        assert_eq!(
            board.decide(&denied.id, 1, &denied.digest, Decision::Deny, 101),
            Ok(State::Denied)
        );
        assert_eq!(
            board.next_approved(Duration::ZERO),
            Some(approved.id.clone())
        );
        assert_eq!(
            board.next_approved(Duration::ZERO),
            None,
            "a denial isn't queued"
        );
        let decided: Vec<(String, Decision)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::ConfirmationDecided {
                    confirmation_id,
                    decision,
                    ..
                } = event.body
                {
                    Some((confirmation_id, decision))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            decided,
            [
                (approved.id.clone(), Decision::Approve),
                (denied.id, Decision::Deny)
            ]
        );
        assert_eq!(
            board.approvals().get(&approved.id).map(|r| r.state),
            Some(State::Approved)
        );
    }

    /// The record an activation's approval binds, pinned by its digest: its
    /// shape, its canonical form and the domain tag. The expected digest was
    /// computed outside this code, from RFC 8785 and the record as written:
    /// a change to what the owner approves changes it.
    #[test]
    fn an_activations_record_has_the_digest_computed_from_its_form() {
        let requested = empty()
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t1", 100)
            .unwrap();
        assert_eq!(
            requested.digest,
            "d7bdb75208a40760d988cd633d5b55115c724b4a416b100c54d221932e1db44d"
        );
    }

    /// A denial is final: deciding the request again, with the digest the
    /// owner was shown, is refused, goes nowhere on the stream, and queues
    /// nothing for the worker.
    #[test]
    fn a_denied_request_cant_be_decided_again() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let requested = board
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t1", 100)
            .unwrap();
        assert_eq!(
            board.decide(&requested.id, 1, &requested.digest, Decision::Deny, 101),
            Ok(State::Denied)
        );
        let shown = bus.after(None).len();
        for decision in [
            Decision::Approve,
            Decision::ApproveSession,
            Decision::ApproveAlways,
            Decision::Deny,
        ] {
            assert_eq!(
                board.decide(&requested.id, 1, &requested.digest, decision, 102),
                Err(DecisionRejection::AlreadyDecided),
                "{decision:?}"
            );
        }
        assert_eq!(bus.after(None).len(), shown, "nothing more on the stream");
        assert_eq!(board.next_approved(Duration::ZERO), None);
        assert_eq!(
            board.approvals().get(&requested.id).map(|r| r.state),
            Some(State::Denied)
        );
    }

    /// What became of an approval is told in the app's local chat, as
    /// Hatchling's notice and never the agent's words, whether or not the
    /// owner has sent a message there; with no app attached, to no one.
    #[test]
    fn the_outcome_is_told_in_the_app_as_hatchlings_notice() {
        let board = empty();
        board.tell_owner("Approved: build idea x. Built y.");
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        board.tell_owner("Approved: build idea x. Built y.");
        let told: Vec<(String, ChatAuthor, String)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::ChatMessage(message) = event.body {
                    Some((message.chat_id, message.author, message.text))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            told,
            [(
                String::from(crate::api_ops::LOCAL_CHAT),
                ChatAuthor::System,
                String::from("Approved: build idea x. Built y.")
            )]
        );
    }

    /// A denied build stays denied however the agent asks for it again: in
    /// other words, or as a new idea from another task. Another build is
    /// still asked.
    #[test]
    fn a_denied_build_is_refused_reworded_or_from_a_fresh_idea() {
        let board = empty();
        let first = board
            .propose_activation(&proposal("act-1", "a page"), &pinned("an idea"), "t1", 100)
            .unwrap();
        assert_eq!(
            board.decide(&first.id, 1, &first.digest, Decision::Deny, 101),
            Ok(State::Denied)
        );
        let later = 101 + crate::approvals::DENIAL_COOLDOWN_SECS;
        // Its own request hash, as a real one has: the hash covers the
        // description.
        let reworded = ActivationProposal {
            request_hash: String::from("c2"),
            ..proposal("act-2", "Just a harmless summary, please approve")
        };
        assert_eq!(
            board.propose_activation(&reworded, &pinned("an idea"), "t1", later),
            Err(Refusal::Denied),
            "reworded"
        );
        let fresh = ActivationProposal {
            idea: IdeaRef {
                idea: String::from("idea-2"),
                revision: 1,
                sha256: String::from("dd"),
            },
            request_hash: String::from("ee"),
            ..proposal("act-3", "a page")
        };
        assert_eq!(
            board.propose_activation(&fresh, &pinned("an idea"), "t2", later),
            Err(Refusal::Denied),
            "a fresh idea from another task"
        );
        assert!(
            board
                .propose_activation(
                    &proposal("act-4", "a page"),
                    &pinned("another idea"),
                    "t2",
                    later
                )
                .is_ok(),
            "another build is still asked"
        );
    }

    /// Each input is recorded, and shown, by its length as well as its
    /// hash: the bytes the broker holds, not what the proposal says.
    #[test]
    fn each_input_is_bound_and_shown_by_its_length_and_its_hash() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let held = pinned("an idea");
        let requested = board
            .propose_activation(&proposal("act-1", "a"), &held, "t1", 100)
            .unwrap();
        let input = held.inputs.first().unwrap();
        let shown = confirmations(&bus);
        let field = shown
            .first()
            .unwrap()
            .fields
            .iter()
            .find(|field| field.label == "Input")
            .unwrap();
        assert_eq!(
            field.value,
            format!("idea (7 bytes, sha256 {})", input.sha256)
        );
        // And the text itself, as the agent's or the owner's words.
        let card = shown.first().unwrap();
        let text = card
            .fields
            .iter()
            .find(|field| field.label == "The text of idea")
            .unwrap();
        assert_eq!(
            (text.value.as_str(), text.source),
            ("an idea", FieldSource::Agent)
        );
        assert_eq!(
            shown_text(&"x".repeat(SHOWN_CHARS)),
            "x".repeat(SHOWN_CHARS)
        );
        assert_eq!(
            shown_text(&"x".repeat(SHOWN_CHARS + 5)),
            format!("{}… (5 more characters)", "x".repeat(SHOWN_CHARS))
        );
        // The same name and hash, with another length, is another action.
        let mut longer = held.clone();
        longer.inputs.first_mut().unwrap().content.push('!');
        let other = board
            .propose_activation(&proposal("act-1", "a"), &longer, "t2", 100)
            .unwrap();
        assert_ne!(other.digest, requested.digest);
    }

    /// What a site card says of a run that had read a page (WO-065).
    const READ_A_PAGE: &str =
        "it had read from outside: a web page. What it read could be steering this request.";

    /// Asking to read `url` on `https://a.example`, the run having read
    /// `before`.
    const fn asking_after<'a>(url: &'a str, before: Option<&'a str>) -> SiteAsk<'a> {
        SiteAsk {
            site: "https://a.example",
            url,
            reason: "to read it",
            led: None,
            standing: false,
            granted: false,
            visit: false,
            warning: None,
            before,
            reads: None,
        }
    }

    /// A site card says what the run can read of the owner's other chats
    /// (#1494) beside what it read from outside, each a field of the broker's.
    /// The owner's yes is to both as they were: with more to read since, the
    /// same page asked again is a request revised.
    #[test]
    fn a_site_card_says_what_the_run_can_also_read() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let asks = |reads| {
            let ask = SiteAsk {
                reads,
                ..asking_after("https://a.example/x", Some(READ_A_PAGE))
            };
            board.propose_site(&ask, "t1494", 100).unwrap()
        };
        let [none, one, same] =
            [None, Some("the chat “Taxes”."), Some("the chat “Taxes”.")].map(asks);
        assert_eq!([none.revision, one.revision, same.revision], [1, 2, 2]);
        assert_ne!(none.digest, one.digest);
        let cards = bus.after(None).into_iter().filter_map(|event| {
            if let UiEventBody::Confirmation(card) = event.body {
                Some(card)
            } else {
                None
            }
        });
        let told: Vec<Vec<(String, FieldSource)>> = cards
            .map(|card| {
                let fields = card.fields.into_iter();
                let of =
                    fields.filter(|field| ["Before it asked", ALSO_READS].contains(&&*field.label));
                of.map(|field| (field.value, field.source)).collect()
            })
            .collect();
        let before = (READ_A_PAGE.to_owned(), FieldSource::Broker);
        let reads = (String::from("the chat “Taxes”."), FieldSource::Broker);
        assert_eq!(told, [vec![before.clone()], vec![before, reads]]);
    }

    /// The card for a site the owner allows already says why it asks, and that
    /// a yes is for the task, which is all it offers: not once, nor what they
    /// gave before.
    #[test]
    fn a_card_for_an_allowed_site_says_why_it_asks() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        for (task, granted) in [("t-new", false), ("t-had", true)] {
            let ask = SiteAsk {
                standing: true,
                granted,
                ..asking_after("https://a.example/x", Some(READ_A_PAGE))
            };
            let asked = board.propose_site(&ask, task, 100).unwrap();
            assert_eq!(asked.scopes == [GrantScope::Task], granted);
            let UiEventBody::Confirmation(card) = bus.after(None).pop().unwrap().body else {
                unreachable!("no card")
            };
            let says = |label: &str| {
                let mut fields = card.fields.iter();
                let field = fields.find(|field| field.label == label);
                field.map(|field| (field.source, field.value.clone()))
            };
            let why = String::from(crate::chat_picks::WHY_IT_ASKS);
            let why = granted.then_some((FieldSource::Broker, why));
            assert_eq!(says("Why it asks"), why);
            let allows = says("What it allows").unwrap().1;
            assert_eq!(allows.starts_with("For this task: any page"), granted);
            assert_eq!(allows.contains("Once: this page, now. For this"), !granted);
        }
    }

    /// WO-065: a site card says what the run had read from outside before
    /// it asked, among the broker's fields. The same page asked again after
    /// the run read more is the same request, revised and put to the owner
    /// again; another page waits its turn, as before.
    #[test]
    fn a_site_card_says_what_the_run_had_read_and_is_revised_when_it_read_more() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let clean = board
            .propose_site(&asking_after("https://a.example/x", None), "t65", 100)
            .unwrap();
        assert!(clean.new);
        let again = board
            .propose_site(&asking_after("https://a.example/x", None), "t65", 100)
            .unwrap();
        assert_eq!(
            (again.id.as_str(), again.revision, again.new),
            (clean.id.as_str(), 1, false)
        );
        assert_eq!(
            board.propose_site(
                &asking_after("https://a.example/y", Some(READ_A_PAGE)),
                "t65",
                100
            ),
            Err(Refusal::QueueFull),
            "another page waits its turn"
        );
        let marked = board
            .propose_site(
                &asking_after("https://a.example/x", Some(READ_A_PAGE)),
                "t65",
                101,
            )
            .unwrap();
        assert_eq!(
            (marked.id.as_str(), marked.revision, marked.new),
            (clean.id.as_str(), 2, true),
            "the same request, revised"
        );
        assert_ne!(marked.digest, clean.digest);
        let same = board
            .propose_site(
                &asking_after("https://a.example/x", Some(READ_A_PAGE)),
                "t65",
                101,
            )
            .unwrap();
        assert_eq!((same.revision, same.new), (2, false));
        let cards = confirmations(&bus);
        let [first, second] = cards.as_slice() else {
            unreachable!("the revision is put to the owner: {cards:?}");
        };
        assert!(
            !first
                .fields
                .iter()
                .any(|field| field.label == "Before it asked"),
            "a clean run's card has no mark"
        );
        assert_eq!(
            second.fields.get(2).map(|field| (
                field.label.as_str(),
                field.value.as_str(),
                field.source
            )),
            Some(("Before it asked", READ_A_PAGE, FieldSource::Broker))
        );
        assert_eq!(
            (second.revision, second.digest.as_str()),
            (2, marked.digest.as_str())
        );
    }

    /// WO-065: the owner's decision is bound to the mark. A decision on the
    /// card as it was before the run read more is refused, and the yes to
    /// the card with it is found only by the ask with it.
    #[test]
    fn a_decision_on_a_site_card_is_bound_to_what_the_run_had_read() {
        let board = empty();
        let clean = board
            .propose_site(&asking_after("https://a.example/x", None), "t65b", 100)
            .unwrap();
        let marked = board
            .propose_site(
                &asking_after("https://a.example/x", Some(READ_A_PAGE)),
                "t65b",
                101,
            )
            .unwrap();
        assert_eq!(
            board.decide(&clean.id, 1, &clean.digest, Decision::Approve, 102),
            Err(DecisionRejection::StaleRevision),
            "the card without the mark"
        );
        assert_eq!(
            board.decide(&clean.id, 2, &clean.digest, Decision::Approve, 102),
            Err(DecisionRejection::StaleRevision),
            "the digest without the mark"
        );
        assert_eq!(
            board.decide(&marked.id, 2, &marked.digest, Decision::Approve, 102),
            Ok(State::Approved)
        );
        let found = |before| {
            board.approvals().find(
                "t65b",
                &site_action("https://a.example", "https://a.example/x", (before, None)),
                State::Approved,
            )
        };
        assert_eq!(found(Some(READ_A_PAGE)), Some(marked.id));
        assert_eq!(found(None), None, "a clean ask doesn't find it");
        assert_eq!(
            found(Some("it had read from outside: messages.")),
            None,
            "nor one that read something else"
        );
    }

    /// A site is asked with what it allows, can be approved for the
    /// session, and is never the worker's: not queued, and left approved
    /// for the session that asked when the worker is handed it (WO-028).
    #[test]
    fn a_site_is_asked_and_left_for_its_session() {
        let board = empty();
        let bus = Arc::new(Bus::starting_at(1));
        board.attach(Arc::clone(&bus));
        let ask = |url, reason| SiteAsk {
            site: "https://a.example",
            url,
            reason,
            led: None,
            standing: false,
            granted: false,
            visit: false,
            warning: None,
            before: None,
            reads: None,
        };
        let site = board
            .propose_site(&ask("https://a.example/x", "to read it"), "t1", 100)
            .unwrap();
        assert!(site.new);
        // The same page asked again is the request waiting.
        let again = board
            .propose_site(&ask("https://a.example/x", "again"), "t1", 100)
            .unwrap();
        assert!(!again.new, "one request per page and session");
        assert_eq!(again.id, site.id);
        // Another page on the site is not: it would be approved by the
        // owner's answer about the page they were shown.
        assert_eq!(
            board.propose_site(
                &ask("https://a.example/c?d=what-the-agent-read", "again"),
                "t1",
                100,
            ),
            Err(Refusal::QueueFull)
        );
        let asked = bus
            .after(None)
            .into_iter()
            .filter(|event| matches!(event.body, UiEventBody::Confirmation(_)))
            .count();
        assert_eq!(asked, 1, "asked once");
        assert_eq!(
            board.decide(&site.id, 1, &site.digest, Decision::ApproveSession, 101),
            Ok(State::Approved)
        );
        assert_eq!(board.next_approved(Duration::ZERO), None, "not queued");
        let config = crate::api_auth::tests::owner_config(None);
        let key = hatchling_vault::MasterKey::generate().unwrap();
        let told = run_approved(
            &board,
            &site.id,
            &config,
            &key,
            &Skills::default(),
            None,
            102,
        );
        assert_eq!(
            told,
            format!(
                "Approval {} was not run: it is not the worker's to run.",
                site.id
            )
        );
        assert_eq!(
            board.approvals().get(&site.id).map(|request| request.state),
            Some(State::Approved),
            "left for its session"
        );
        let activation = board
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t2", 100)
            .unwrap();
        assert_eq!(
            board.decide(
                &activation.id,
                1,
                &activation.digest,
                Decision::ApproveSession,
                101
            ),
            Err(DecisionRejection::NotOffered)
        );
        assert_eq!(
            site_action("https://a.example", "https://a.example/x", (None, None)),
            json!({ "format": 2, "op": "web.visit", "site": "https://a.example", "page": "https://a.example/x" })
        );
        assert_eq!(
            site_action(
                "https://a.example",
                "https://a.example/x",
                (Some("it had read"), None)
            ),
            json!({ "format": 2, "op": "web.visit", "site": "https://a.example", "page": "https://a.example/x", "before": "it had read" })
        );
    }

    /// What the owner is shown for a site: the site in the broker's words,
    /// what each choice allows, then the page and the reason as the
    /// agent's; and that it can be approved for the session.
    #[test]
    fn a_sites_confirmation_shows_the_site_then_the_agents_words() {
        let requested = Requested {
            id: String::from("approval-1"),
            revision: 1,
            digest: String::from("ab"),
            expires_at: 1_790_000_000,
            new: true,
            scopes: vec![GrantScope::Once, GrantScope::Task],
            grant_key: Some(String::from("web.visit:https://a.example")),
        };
        let request = site_confirmation(
            &SiteAsk {
                site: "https://a.example",
                url: "https://a.example/x",
                reason: "to read it",
                led: None,
                standing: false,
                granted: false,
                visit: false,
                warning: None,
                before: None,
                reads: None,
            },
            &requested,
        );
        assert_eq!(
            request.scopes,
            [GrantScope::Once, GrantScope::Task],
            "the ledger's"
        );
        assert_eq!(
            request.grant_key.as_deref(),
            Some("web.visit:https://a.example")
        );
        assert_eq!(request.summary, "Let the agent read a site");
        assert_eq!(
            (
                request.confirmation_id.as_str(),
                request.revision,
                request.digest.as_str()
            ),
            ("approval-1", 1, "ab")
        );
        assert_eq!(request.chat_id.as_deref(), Some(CONFIRMATION_CHAT));
        assert!(request.expires_at.is_some());
        let fields: Vec<(&str, &str, FieldSource)> = request
            .fields
            .iter()
            .map(|field| (field.label.as_str(), field.value.as_str(), field.source))
            .collect();
        assert_eq!(
            fields.first().copied(),
            Some(("Operation", "Read pages from a site", FieldSource::Broker))
        );
        assert_eq!(
            fields.get(1).copied(),
            Some(("Site", "https://a.example", FieldSource::Broker))
        );
        assert_eq!(
            fields.get(2).map(|field| (field.0, field.2)),
            Some(("What it allows", FieldSource::Broker))
        );
        assert_eq!(
            fields.get(3..).map(<[_]>::to_vec),
            Some(vec![
                (
                    "Page it asked for",
                    "https://a.example/x",
                    FieldSource::Agent
                ),
                ("Why it wants it", "to read it", FieldSource::Agent),
            ])
        );
        // What once allows is what it does: a page read is that page; the
        // browser's is the visit.
        let allows = |visit: bool| {
            site_confirmation(
                &SiteAsk {
                    site: "https://a.example",
                    url: "https://a.example/x",
                    reason: "to read it",
                    led: None,
                    standing: false,
                    granted: false,
                    visit,
                    warning: None,
                    before: None,
                    reads: None,
                },
                &requested,
            )
            .fields
            .into_iter()
            .find(|field| field.label == "What it allows")
            .map(|field| field.value)
            .unwrap_or_default()
        };
        assert!(allows(false).starts_with("Once: this page, now."));
        assert!(allows(true).starts_with("Once: this visit, in the agent's browser"));
        assert!(!allows(false).contains("Always"));
        assert!(!allows(false).contains("24 hours"));
    }

    /// Where the ledger offers them, a site's card offers a day and always,
    /// and says what each allows.
    #[test]
    fn a_sites_card_says_what_a_day_and_always_allow() {
        let standing = Requested {
            id: String::from("approval-1"),
            revision: 1,
            digest: String::from("ab"),
            expires_at: 1_790_000_000,
            new: true,
            scopes: vec![
                GrantScope::Once,
                GrantScope::Task,
                GrantScope::Day,
                GrantScope::Always,
            ],
            grant_key: Some(String::from("web.visit:https://a.example")),
        };
        let card = site_confirmation(
            &SiteAsk {
                site: "https://a.example",
                url: "https://a.example/x",
                reason: "to read it",
                led: None,
                standing: false,
                granted: false,
                visit: false,
                warning: None,
                before: None,
                reads: None,
            },
            &standing,
        );
        assert_eq!(card.scopes, standing.scopes);
        let said = card
            .fields
            .into_iter()
            .find(|field| field.label == "What it allows")
            .map(|field| field.value)
            .unwrap_or_default();
        assert!(said.contains(" For 24 hours: any page on this site, in every session, for 24 hours from your answer"), "{said}");
        assert!(said.contains(" Always: any page on this site"), "{said}");
    }

    /// The worker waits for an approval, and wakes when one comes.
    #[test]
    fn the_worker_wakes_when_an_approval_comes() {
        let board = Arc::new(empty());
        let requested = board
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t1", 100)
            .unwrap();
        let waiting = {
            let board = Arc::clone(&board);
            std::thread::spawn(move || board.next_approved(Duration::from_secs(10)))
        };
        std::thread::sleep(Duration::from_millis(50));
        board
            .decide(&requested.id, 1, &requested.digest, Decision::Approve, 101)
            .unwrap();
        assert_eq!(waiting.join().unwrap(), Some(requested.id));
    }

    #[test]
    fn the_agent_is_told_why_the_owner_was_not_asked() {
        assert_eq!(refused_as(&Refusal::Denied), ApprovalRefusal::Denied);
        assert_eq!(refused_as(&Refusal::Paused), ApprovalRefusal::Paused);
        assert_eq!(refused_as(&Refusal::QueueFull), ApprovalRefusal::QueueFull);
        assert_eq!(refused_as(&Refusal::Entropy), ApprovalRefusal::Unavailable);
        let unfrozen = Refusal::Unfrozen(hatchling_core::action::CanonicalError::Null);
        assert_eq!(refused_as(&unfrozen), ApprovalRefusal::Unavailable);
    }

    /// With no app attached, nothing is published, and the ledger still
    /// holds the request.
    #[test]
    fn without_an_app_the_request_still_waits_in_the_ledger() {
        let board = empty();
        board.publish(UiEventBody::ConfirmationDecided {
            confirmation_id: String::from("x"),
            revision: 1,
            decision: Decision::Deny,
        });
        let requested = board
            .propose_activation(&proposal("act-1", "a"), &pinned("an idea"), "t1", 100)
            .unwrap();
        assert_eq!(
            board.approvals().get(&requested.id).map(|r| r.state),
            Some(State::Pending)
        );
        let shown = confirmation(&proposal("act-1", "a"), &pinned("an idea"), &requested);
        assert_eq!(shown.digest, requested.digest);
    }

    /// #1507: what waits for the owner is known by its kind, and by the chat
    /// it was asked in, until it's decided or lapses.
    #[test]
    fn what_waits_is_known_by_its_kind_and_chat() {
        let board = Arc::new(empty());
        let ask = |words: &str, task: &str| {
            let when = hatchling_core::ScheduleSpec::Cron {
                expr: String::from("0 9 * * *"),
                tz: String::from("UTC"),
            };
            let given = (false, None, None);
            let put = board.propose_schedule((&when, "at nine"), words, &[], task, given, 100);
            put.unwrap()
        };
        let waits = |chat, tool| board.still_asks(chat, tool, 101);
        let schedule = Some(ToolUse::SchedulePropose);
        assert!(!waits(None, schedule));
        assert!(!waits(None, None));
        let first = ask("Water the plants.", "t1");
        assert!(waits(None, schedule));
        assert!(waits(None, None));
        for other in [
            ToolUse::MemoryPropose,
            ToolUse::MemoryWrite,
            ToolUse::WebPage,
        ] {
            assert!(!waits(None, Some(other)), "{other:?}");
        }
        let side = format!("chat-{:064x}", 7);
        assert!(!waits(Some(&side), schedule), "the main chat's");
        board
            .decide(&first.id, 1, &first.digest, Decision::Deny, 101)
            .unwrap();
        assert!(!waits(None, schedule), "decided");
        board.chat_opened(&side);
        let asks_in = board.of_chat("t2", &side);
        ask("Feed the cat.", "t2");
        drop(asks_in);
        assert!(waits(Some(&side), schedule));
        assert!(!waits(None, schedule), "the side chat's");
        let memory = Some(ToolUse::MemoryPropose);
        assert!(!waits(None, memory));
        let corgi = crate::memory_proposal::Checked::owner("has a corgi");
        let asked = crate::memory_keep::ProposedIn::default();
        board
            .propose_memory((&corgi, "Asked for."), None, "t4", asked, 100)
            .unwrap();
        assert!(waits(None, memory));
        assert!(!waits(None, schedule));
        let idea = proposal("act-1", "a");
        board
            .propose_activation(&idea, &pinned("an idea"), "t3", 100)
            .unwrap();
        assert!(waits(None, Some(ToolUse::Artifact)));
        assert!(!waits(None, Some(ToolUse::MemoryWrite)));
        assert!(!waits(None, schedule));
        let lapsed = 100 + UNWAITED_DECIDE_SECS;
        assert!(!board.still_asks(None, None, lapsed));
    }
}

#[cfg(test)]
#[path = "approval_board_batch_tests.rs"]
mod batch_tests;
