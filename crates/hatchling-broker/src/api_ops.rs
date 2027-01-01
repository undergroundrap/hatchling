//! What the local API does with each action, and its audit trail
//! .
//!
//! Every decision is the broker's, made here against the caller's
//! grants, already narrowed to the owner's by [`crate::api_auth::admit`].
//! An action runs only where the caller can be shown to hold what it
//! runs with:
//!
//! - **Schedules** run with the grants they name, so creating one needs
//!   exactly those grants (a feed's are derived from its spec). The
//!   schedule handler then checks them against the owner's as for any
//!   creator.
//! - **Sending a message** reaches the agent, which acts with *all* of
//!   the owner's grants; so does a **skill**, with grants no schedule
//!   label names; and **cancelling** a schedule can undo one made with
//!   any of them. These need the caller to hold the owner's whole set.
//!   Anything less is the confused deputy: a narrow caller borrowing the
//!   agent's reach.
//! - **A caller with no grants** is refused every action, whatever the
//!   owner holds: "the owner's whole set" is no bar when the owner holds
//!   none, and a caller with nothing must not pass it.
//! - **The event stream** follows the same rule ([`Shown`]): the chat,
//!   the approvals and the rest are sent to a caller holding the owner's
//!   whole set, and the activity feed to any.
//! - **Schedules the API makes are the owner's** ([`Creator::Owner`]): a
//!   cell can neither see nor cancel them.
//!
//! Every other action has no backend in this build and is refused as
//! unavailable. Every call, served or refused, is recorded ([`Audit`]).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hatchling_channel::{ChannelId, LocalHub, MAX_INGRESS_TEXT_BYTES, Message, SenderId};
use hatchling_channel::{IngressEvent, SinkId};
use hatchling_core::CellId;
use hatchling_core::FileInEnded;
use hatchling_core::messages::{ScheduleGrant, ScheduleOp};
use hatchling_core::subagent::{ActivityEvent, SubagentEvent};
use hatchling_core::ui::{
    ActionRefusal, ApiOutcome, ApiRequest, AwayAfter, ChatAuthor, ChatMemory, ChatMessage,
    ControlRefusal, Decision, FILE_IN_PART_BYTES, FOLDER_PAGE, FileIn, FileInRefusal,
    FileOutRefusal, FolderEntry, GoalOp, GrantOp, Handoff, InboxFile, KeptOp, LibraryFile,
    LibraryFolder, LibraryStanding, PauseView, PausedBy, ProfileOp, ProfileResult, ReviewOp,
    RoomDiskView, RunsOp, SaidOp, SchedulePlan, SetupState, SignInOp, SkillsOp, StoppedView,
    SuggestionOp, UiAction, UiActionResult, UiEvent, UiEventBody, VaultProtection,
};
use hatchling_scheduler::{Creator, Timestamp};
use hatchling_vault::OpensStores;

use crate::api_auth::Caller;
use crate::api_stream::Bus;
use crate::browser_board::{InputRefusal, OwnerAct};
use crate::call_line::Came;
use crate::call_ops::{Calling, Calls, Chat};
use crate::conversation_store::ConversationStore;
use crate::conversation_store::said::{Before, Gone};
use crate::conversation_store::side::{self, Side, SideChats};
use crate::file_in::{Ready, Sending};
use crate::schedule_ops::{change_schedule, held_grants, list_for_the_owner, list_schedules};
use crate::skills::Skills;
use crate::{Config, Error, handle_schedule_op, handle_skill_op};

/// Why what's sent to a chat isn't queued in it.
enum Unsent {
    /// It was written while the chat was kept separate, and it shares now
    /// (WO-082).
    ChatShares,
    /// It would continue a run, and there's none to continue (WO-053).
    NothingToContinue,
}

/// Queues `message` in `hub`, written while that chat was separate, unless the
/// chat has started afresh since it had `since` times (WO-082). It may have
/// been about to share and stayed separate after all, so `still` is asked then:
/// how often it has by now, when it's separate still. `None`, and nothing
/// queued, when it isn't.
fn inject_apart(
    hub: &LocalHub,
    message: &Message,
    mut since: u64,
    still: impl Fn() -> Option<u64>,
) -> Option<IngressEvent> {
    loop {
        let queued = hub.inject_since(since, message.clone());
        if queued.is_some() {
            return queued;
        }
        since = still()?;
    }
}

/// What of the owner's an API call manages.
#[derive(Clone, Copy)]
enum Owned<'a> {
    /// Their always-allowed sites (WO-028).
    Grants(&'a GrantOp),
    /// Their signed-in profiles (WO-030).
    Profiles(&'a ProfileOp),
    /// The sign-ins the broker fills for them (WO-030).
    SignIns(&'a SignInOp),
    /// Their model usage.
    Usage,
    /// A change of one of their schedules (WO-076): which, the plan as their
    /// app showed it, and as they want it.
    Edit(&'a str, &'a SchedulePlan, &'a SchedulePlan),
    /// The script one of their schedules runs (WO-079): which.
    Script(&'a str),
    /// The runs of their schedules going on now (#1584).
    ScheduleRuns,
    /// Their Stop of one of them: its schedule, and which run.
    StopScheduleRun(&'a str, &'a str),
    /// Where their schedules' last runs got to: those after the one of which.
    ScheduleNotes(Option<&'a str>),
    /// Their clear of one of those notes: of which schedule.
    ClearScheduleNote(&'a str),
    /// Their goals.
    Goals(&'a GoalOp),
    /// What the agent is given from their memory.
    Memory(&'a KeptOp),
    /// The decisions they made, in their side chats too when asked for.
    Decisions(bool),
    /// The requests their standing grants covered.
    Covered,
    /// The posts on their Feed page.
    Feed,
    /// Their Ideas page.
    Suggestions(&'a SuggestionOp),
    /// What background work waits for them on their Review page (WO-054).
    Review(&'a ReviewOp),
    /// The skills they enable (WO-046).
    Skills(&'a SkillsOp),
    /// Their own earlier messages (WO-081).
    Said(&'a SaidOp),
    /// What each of their runs' model was sent and answered (WO-060).
    Runs(&'a RunsOp),
}

/// The main chat, which there always is: the local channel's conversation.
pub const LOCAL_CHAT: &str = "local";

/// The most characters of a message its working status shows.
const STATUS_DETAIL_CHARS: usize = 80;

/// What the agent's working status says about `text`: its first line,
/// cut to [`STATUS_DETAIL_CHARS`] characters (an ellipsis marks a cut).
pub(crate) fn status_detail(text: &str) -> String {
    let mut lines = text.trim().lines();
    let mut chars = lines.next().unwrap_or_default().trim_end().chars();
    let mut detail: String = chars.by_ref().take(STATUS_DETAIL_CHARS).collect();
    if chars.next().is_some() || lines.next().is_some() {
        detail.push('\u{2026}');
    }
    detail
}

/// The activity thread every API call is recorded on.
pub const API_RUN_ID: &str = "api";

/// Whether Hatchling is kept running, and whether it's paused.
///
/// What Windows said, and the latest stretch it wasn't running (WO-054),
/// and the owner's pause, and after how long away it pauses (WO-070).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Upkeep {
    keep_running: Option<bool>,
    stopped: Option<StoppedView>,
    paused: Option<PauseView>,
    away: Option<AwayAfter>,
}

impl Upkeep {
    /// As this broker knows it now.
    fn here(config: &Config, key: &dyn OpensStores) -> Self {
        Self {
            keep_running: crate::windows_setup::keep_running(std::path::Path::new(
                crate::windows_setup::KEEP_RUNNING,
            )),
            stopped: crate::background_ops::last_stop(&config.scheduler, key),
            paused: crate::pause_ops::pause_here(&config.scheduler, key),
            away: crate::away::setting(&config.scheduler),
        }
    }
}

/// What's set up on this machine, for the owner alone.
fn read_setup(owns: bool, running: impl FnOnce() -> Upkeep) -> (UiActionResult, ApiOutcome) {
    if !owns {
        return (
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            ApiOutcome::Refused,
        );
    }
    setup_answer(
        crate::keeper::keeper().map(crate::keeper::Keeper::protection),
        crate::backup::last_backup(),
        crate::room_disk::view_here(),
        crate::cell::env_value(std::env::var(
            crate::environment::HATCHLING_CELL_CGROUP.name,
        ))
        .is_none(),
        running(),
    )
}

/// What's set up on this machine, from what the keeper said of the vault
/// (`asked`, none when there's no keeper), the last backup and the room
/// disk as the app is told it (`room`), and whether cells have no cgroup
/// of their own (`process_limits_only`): a keeper that couldn't say is
/// said as such, and nothing is guessed.
fn setup_answer(
    asked: Option<Result<VaultProtection, Error>>,
    last_backup: Option<u64>,
    room: RoomDiskView,
    process_limits_only: bool,
    running: Upkeep,
) -> (UiActionResult, ApiOutcome) {
    let unavailable = || {
        (
            UiActionResult::Refused {
                reason: ActionRefusal::Unavailable,
            },
            ApiOutcome::Refused,
        )
    };
    match asked {
        Some(Ok(vault)) => (
            UiActionResult::Setup {
                setup: SetupState {
                    vault,
                    last_backup,
                    windows_setup: crate::windows_setup::installed(),
                    room_disk: Some(room),
                    process_limits_only,
                    keep_running: running.keep_running,
                    stopped: running.stopped,
                    paused: running.paused,
                    away: running.away,
                },
            },
            ApiOutcome::Served,
        ),
        Some(Err(error)) => {
            tracing::warn!(error = %error, "the keeper couldn't say who can open the vault");
            unavailable()
        }
        None => unavailable(),
    }
}

/// The cell id an API-invoked skill's log lines name.
const API_CELL: &str = "api";

/// What the API's actions reach: the broker's own configuration, key and
/// skills, the local channel's hub when there is one, and the stream
/// replies are pushed to.
pub struct Ops<'a> {
    config: &'a Config,
    key: &'a dyn OpensStores,
    skills: &'a Skills,
    hub: Option<&'a LocalHub>,
    /// The owner's side chats (WO-078), when there's somewhere to keep them.
    sides: Option<&'a SideChats<'a>>,
    bus: Arc<Bus>,
    /// Where a call's cells come from: the broker's own, unless a test gives
    /// them.
    calls: Option<&'static Calls>,
    /// How long a connection with a call on may send nothing.
    call_silent: Duration,
}

impl std::fmt::Debug for Ops<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ops")
            .field("hub", &self.hub.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a> Ops<'a> {
    /// The actions' reach.
    #[must_use]
    pub const fn new(
        config: &'a Config,
        key: &'a dyn OpensStores,
        skills: &'a Skills,
        hub: Option<&'a LocalHub>,
        bus: Arc<Bus>,
    ) -> Self {
        Self {
            config,
            key,
            skills,
            hub,
            sides: None,
            bus,
            calls: None,
            call_silent: crate::api::CALL_SILENT,
        }
    }

    /// These, reaching the owner's side chats `sides` too (WO-078).
    #[must_use]
    pub const fn with_sides(mut self, sides: Option<&'a SideChats<'a>>) -> Self {
        self.sides = sides;
        self
    }

    /// The side chat `chat_id` names, or none when it's the main one.
    fn side(&self, chat_id: &str) -> Result<Option<Side>, ActionRefusal> {
        if chat_id == LOCAL_CHAT {
            return Ok(None);
        }
        match self.sides.and_then(|sides| sides.get(chat_id)) {
            Some(side) => Ok(Some(side)),
            // Which there are isn't known: an app told that it's gone would
            // drop it, and what was being written in it.
            None if side::is_id(chat_id) && self.sides.is_some_and(SideChats::is_unread) => {
                Err(ActionRefusal::Unavailable)
            }
            // One that was deleted, unless no chat is ever called that.
            None if side::is_id(chat_id) => Err(ActionRefusal::NoSuchChat),
            None => Err(ActionRefusal::BadRequest),
        }
    }

    /// Whether `chat_id` is the main chat: what only it has isn't done in
    /// another, and why (WO-078).
    fn in_main(&self, chat_id: &str) -> Result<(), ActionRefusal> {
        self.side(chat_id)?
            .map_or(Ok(()), |_| Err(ActionRefusal::MainChatOnly))
    }

    /// Puts what `run` left unfinished on the Ideas page, as its chat offers:
    /// that one's hub has it. The page is every chat's, so nothing is put on
    /// it from one that doesn't plainly share (WO-082).
    fn keep_for_later(&self, run: &str) -> hatchling_core::ui::SuggestionResult {
        let side = self.side_offering(run);
        let from = side.as_ref().map(|side| side.id.as_str());
        if crate::chat_reach::is_separate(self.config, self.key, from) {
            return hatchling_core::ui::SuggestionResult::NotFound;
        }
        let hub = side.as_ref().map(|side| &side.hub).or(self.hub);
        crate::suggestions::keep(self.config, hub, run)
    }

    /// The side chat that offers the owner to keep what they asked in the run
    /// `run`, if one does (WO-078).
    fn side_offering(&self, run: &str) -> Option<Side> {
        let sides = self.sides?.all().into_iter();
        let mut there = sides.filter(|side| !side.is_going());
        there.find(|side| side.hub.offer_of(run).is_some())
    }

    /// The owner's decisions, the newest first: those made in a side chat only
    /// for an app that knows there are any (WO-078).
    fn decisions(&self, side_chats: bool) -> Vec<hatchling_core::ui::DecisionRecord> {
        if !self.config.scheduler.enabled() {
            return Vec::new();
        }
        let mut decided = crate::decisions::list(&self.config.scheduler.decisions_log());
        decided.retain(|one| side_chats || one.chat_id.is_none());
        decided
    }

    /// What the owner does with their side chats (WO-078).
    fn chats(
        &self,
        owns: bool,
        op: &hatchling_core::ui::SideChatOp,
    ) -> (UiActionResult, ApiOutcome) {
        if !owns {
            return (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            );
        }
        let outcome = crate::chat_ops::handle(self.sides, &self.bus, op);
        (UiActionResult::Chats { outcome }, ApiOutcome::Served)
    }

    /// These, with a test's own calls.
    #[cfg(test)]
    pub(crate) const fn calling_on(mut self, calls: &'static Calls) -> Self {
        self.calls = Some(calls);
        self
    }

    /// These, a call over once nothing comes from it for `silent`.
    #[cfg(test)]
    pub(crate) const fn calls_silent_for(mut self, silent: Duration) -> Self {
        self.call_silent = silent;
        self
    }

    /// How long a connection with a call on may send nothing.
    pub(crate) const fn call_silent(&self) -> Duration {
        self.call_silent
    }

    /// The stream replies and sent messages are pushed to.
    #[must_use]
    pub const fn bus(&self) -> &Arc<Bus> {
        &self.bus
    }

    /// The owner's grants: the most any caller may hold.
    #[must_use]
    pub fn owner_grants(&self) -> BTreeSet<ScheduleGrant> {
        held_grants(self.config)
    }

    /// Which of the stream's events `caller` is sent: every one for a
    /// caller holding all the owner does, the activity for any other, one
    /// with no grants among them whatever the owner holds.
    #[must_use]
    pub fn shown(&self, caller: &Caller) -> Shown {
        if !caller.grants().is_empty() && caller.holds(&self.owner_grants()) {
            Shown::Everything
        } else {
            Shown::Activity
        }
    }

    /// A schedule op from `caller`: a list shows what their own grants
    /// cover (the owner's pages' too, for the owner, and what's on hold);
    /// any other op needs the grants it would use.
    fn schedule(
        &self,
        caller: &Caller,
        owns: bool,
        owner: &BTreeSet<ScheduleGrant>,
        op: &ScheduleOp,
    ) -> (UiActionResult, ApiOutcome) {
        let held = with_feed_page(caller.grants(), owns);
        let outcome = if let ScheduleOp::List { after } = op {
            let after = after.as_deref();
            if owns {
                list_for_the_owner(self.config, self.key, &held, after)
            } else {
                list_schedules(self.config, self.key, &held, after, Creator::Owner)
            }
        } else if held.is_superset(&schedule_needs(op, owner)) {
            handle_schedule_op(self.config, self.key, op, Timestamp::now(), Creator::Owner)
        } else {
            return (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            );
        };
        (UiActionResult::Schedule { outcome }, ApiOutcome::Served)
    }

    /// The owner's Stop of one schedule's run (#1584).
    fn stop_one(&self, owns: bool, action: &UiAction) -> (UiActionResult, ApiOutcome) {
        let UiAction::StopScheduleRun { schedule_id, run } = action else {
            let reason = ActionRefusal::BadRequest;
            return (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        };
        self.owned(owns, Owned::StopScheduleRun(schedule_id, run))
    }

    /// The owner's look at where their schedules' runs got to, and their clear
    /// of one.
    fn notes(&self, owns: bool, action: &UiAction) -> (UiActionResult, ApiOutcome) {
        if let UiAction::ListScheduleNotes { after } = action {
            return self.owned(owns, Owned::ScheduleNotes(after.as_deref()));
        }
        let UiAction::ClearScheduleNote { schedule_id } = action else {
            let reason = ActionRefusal::BadRequest;
            return (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        };
        self.owned(owns, Owned::ClearScheduleNote(schedule_id))
    }

    /// Handles `action` for `caller`, and says whether the API served it
    /// (passed it to its backend) or refused it.
    pub fn handle(
        &self,
        caller: &Caller,
        action: &UiAction,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let owner = held_grants(self.config);
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if caller.grants().is_empty() {
            return refused(ActionRefusal::NotGranted);
        }
        // The owner's alone: a caller holding less than every grant the
        // owner holds can't.
        let owns = caller.holds(&owner);
        // The owner's own doing, not a read the app makes by itself, is
        // their being there (WO-070).
        if owns && crate::away::counts(action) {
            crate::away::seen(&self.config.scheduler, self.key, Timestamp::now());
        }
        match action {
            UiAction::SendMessage {
                chat_id,
                text,
                memory,
            } => {
                if !owns {
                    return refused(ActionRefusal::NotGranted);
                }
                self.send(chat_id, text, *memory, replies)
            }
            UiAction::KeepGoing { chat_id } => self.keep_going(owns, chat_id, replies),
            UiAction::NewConversation { .. } => self.new_conversation(owns, action),
            UiAction::StopRun { chat_id } => self.stop_run(owns, chat_id),
            UiAction::ManageChats { op } => self.chats(owns, op),
            UiAction::InvokeSkill { op } => self.skill(owns, op),
            UiAction::ManageSchedule { op } => self.schedule(caller, owns, &owner, op),
            UiAction::ChangeSchedule { id, was, to } => self.owned(owns, Owned::Edit(id, was, to)),
            UiAction::ReadScheduleScript { id } => self.owned(owns, Owned::Script(id)),
            UiAction::ListScheduleRuns {} => self.owned(owns, Owned::ScheduleRuns),
            UiAction::StopScheduleRun { .. } => self.stop_one(owns, action),
            UiAction::ListScheduleNotes { .. } | UiAction::ClearScheduleNote { .. } => {
                self.notes(owns, action)
            }
            UiAction::ManageGrants { op } => self.owned(owns, Owned::Grants(op)),
            UiAction::ManageProfiles { op } => self.owned(owns, Owned::Profiles(op)),
            UiAction::ManageSignIns { op } => self.owned(owns, Owned::SignIns(op)),
            UiAction::ReadUsage {} => self.owned(owns, Owned::Usage),
            UiAction::SetUsageLimits { limits } => self.set_limits(owns, limits),
            UiAction::ReadSetup {} => read_setup(owns, || Upkeep::here(self.config, self.key)),
            UiAction::Pause {} => self.pause(owns),
            UiAction::Resume {} => self.resume(owns),
            UiAction::SetAway { after } => self.set_away(owns, *after),
            UiAction::ReadModel {}
            | UiAction::SetModel { .. }
            | UiAction::SetModelReasoning { .. }
            | UiAction::SwitchModelServer { .. } => self.model(owns, action),
            UiAction::ManageGoals { op } => self.owned(owns, Owned::Goals(op)),
            UiAction::ManageMemory { op } => self.owned(owns, Owned::Memory(op)),
            UiAction::ManageSaid { op } => self.owned(owns, Owned::Said(op)),
            UiAction::ManageSkills { op } => self.owned(owns, Owned::Skills(op)),
            UiAction::ListDecisions { side_chats: it } => self.owned(owns, Owned::Decisions(*it)),
            UiAction::ListCovered {} => self.owned(owns, Owned::Covered),
            UiAction::ReadFeed {} => self.owned(owns, Owned::Feed),
            UiAction::ManageSuggestions { op } => self.owned(owns, Owned::Suggestions(op)),
            UiAction::ManageReview { op } => self.owned(owns, Owned::Review(op)),
            UiAction::ManageRuns { op } => self.owned(owns, Owned::Runs(op)),
            UiAction::Decide {
                confirmation_id,
                revision,
                digest,
                decision,
                keep,
            } => {
                let card = (*revision, digest.as_str());
                self.decide(owns, confirmation_id, card, *decision, keep.as_deref())
            }
            UiAction::TakeControl { session_id } => self.browser(owns, OwnerAct::Take(session_id)),
            UiAction::ReturnControl {
                session_id,
                frame_sequence: seen,
            } => self.browser(owns, OwnerAct::Return(session_id, *seen)),
            UiAction::StopBrowser { session_id } => self.browser(owns, OwnerAct::Stop(session_id)),
            UiAction::BrowserInput { session_id, input } => {
                self.browser(owns, OwnerAct::Input(session_id, input))
            }
            UiAction::KeepSignedIn { session_id } => self.browser(owns, OwnerAct::Keep(session_id)),
            UiAction::GiveCode { .. } | UiAction::DeclineCode { .. } => self.code(owns, action),
            UiAction::OpenArtifact { .. }
            | UiAction::ShareArtifact { .. }
            | UiAction::AttachArtifact { .. }
            | UiAction::SaveFile { .. } => refused(ActionRefusal::Unavailable),
            UiAction::BeginFileIn { .. }
            | UiAction::FileInPart { .. }
            | UiAction::EndFileIn { .. }
            | UiAction::AnswerFile { .. }
            | UiAction::ListInbox {}
            | UiAction::ListWaiting {}
            | UiAction::RemoveInboxFile { .. } => self.inbox(owns, action, replies),
            UiAction::StartCall { .. }
            | UiAction::CallSound { .. }
            | UiAction::StopSpeaking { .. }
            | UiAction::EndCall { .. } => self.call(owns, action, replies),
            UiAction::ListLibrary {}
            | UiAction::BeginFileOut { .. }
            | UiAction::FileOutPart { .. }
            | UiAction::RemoveLibraryFile { .. }
            | UiAction::ListFolder { .. } => self.library(owns, action, replies),
        }
    }

    /// Invokes a skill as the API's own cell: the owner's alone.
    fn skill(
        &self,
        owns: bool,
        op: &hatchling_core::messages::SkillOp,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        let Ok(cell) = API_CELL.parse::<CellId>() else {
            return refused(ActionRefusal::Unavailable);
        };
        let keys = crate::harness::vault_keys(self.config, self.key);
        (
            UiActionResult::Skill {
                outcome: handle_skill_op(self.skills, op, &cell, &keys),
            },
            ApiOutcome::Served,
        )
    }

    /// The owner's sites and signed-in profiles (WO-028, WO-030), the
    /// owner's alone: a caller holding less than every grant the owner
    /// holds can't list, revoke, sign out or delete one.
    fn owned(&self, owner: bool, what: Owned<'_>) -> (UiActionResult, ApiOutcome) {
        if !owner {
            return (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            );
        }
        let result = match what {
            Owned::Grants(op) => UiActionResult::Grants {
                outcome: crate::site_grants::handle_grant_op(
                    self.config,
                    self.key,
                    op,
                    Timestamp::now().as_second(),
                ),
            },
            Owned::Profiles(op) => UiActionResult::Profiles {
                outcome: crate::browser_profiles::handle_profile_op(self.config, self.key, op),
            },
            Owned::SignIns(op) => UiActionResult::SignIns {
                outcome: crate::browser_credentials::handle_credential_op(
                    self.config,
                    self.key,
                    op,
                ),
            },
            Owned::Edit(id, was, to) => UiActionResult::ScheduleChange {
                outcome: change_schedule(self.config, self.key, id, was, to, Timestamp::now()),
            },
            Owned::Script(id) => UiActionResult::ScheduleScript {
                outcome: crate::schedule_ops::script::read(self.config, self.key, id),
            },
            Owned::ScheduleRuns => crate::schedule_runs::list(self.config, self.key),
            Owned::StopScheduleRun(schedule, run) => {
                crate::schedule_runs::stop(self.config, self.key, schedule, run)
            }
            Owned::ScheduleNotes(after) => crate::run_note::list(self.config, self.key, after),
            Owned::ClearScheduleNote(id) => crate::run_note::clear(self.config, self.key, id),
            Owned::Goals(op) => UiActionResult::Goals {
                outcome: crate::goal_ops::handle_goal_op(self.config, op),
            },
            Owned::Memory(op) => UiActionResult::Memory {
                outcome: crate::memory_loop_report::handle(self.config, self.key, op),
            },
            Owned::Skills(op) => UiActionResult::Skills {
                outcome: crate::skill_enablement::handle_skills_op(
                    self.config,
                    self.key,
                    self.skills,
                    op,
                    Timestamp::now().as_second(),
                ),
            },
            Owned::Said(op) => UiActionResult::Said {
                outcome: crate::said_ops::handle(self.config, self.key, op),
            },
            Owned::Covered => UiActionResult::Covered {
                covered: crate::covered::list(self.config),
            },
            Owned::Decisions(side_chats) => UiActionResult::Decisions {
                decisions: self.decisions(side_chats),
            },
            Owned::Suggestions(op) => UiActionResult::Suggestions {
                outcome: match op {
                    SuggestionOp::Keep { run } => self.keep_for_later(run),
                    op @ (SuggestionOp::List
                    | SuggestionOp::Start { .. }
                    | SuggestionOp::Dismiss { .. }
                    | SuggestionOp::Restore { .. }) => {
                        let done = crate::suggestions::handle(self.config, self.hub, op);
                        if let SuggestionOp::Start { id } = op {
                            self.hold_words_of(id);
                        }
                        done
                    }
                },
            },
            Owned::Review(op) => UiActionResult::Review {
                outcome: crate::review_queue::handle(self.config, self.key, op),
            },
            Owned::Runs(op) => UiActionResult::Runs {
                outcome: crate::trace_store::handle(self.config, self.key, op),
            },
            Owned::Feed => UiActionResult::Feed {
                posts: if self.config.scheduler.enabled() {
                    crate::feed_page::list(&self.config.scheduler.feed_log())
                } else {
                    Vec::new()
                },
            },
            Owned::Usage => UiActionResult::Usage {
                usage: crate::usage::report(
                    &self.config.scheduler.usage,
                    Timestamp::now().as_second(),
                    None,
                ),
            },
        };
        (result, ApiOutcome::Served)
    }

    /// Sets the owner's usage limits, answered with the usage as it now
    /// stands.
    fn set_limits(
        &self,
        owner: bool,
        limits: &hatchling_core::ui::UsageLimits,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owner {
            return refused(ActionRefusal::NotGranted);
        }
        match crate::usage::set_limits(&self.config.scheduler.usage, limits) {
            Ok(()) => self.owned(true, Owned::Usage),
            Err(crate::usage::NotSet::Invalid) => refused(ActionRefusal::BadRequest),
            Err(crate::usage::NotSet::Off) => refused(ActionRefusal::Unavailable),
            Err(crate::usage::NotSet::Io(error)) => {
                tracing::warn!(error = %error, "the usage limits couldn't be set");
                refused(ActionRefusal::Unavailable)
            }
        }
    }

    /// The owner's `action` on the model, theirs alone: read it, choose it,
    /// choose how hard it thinks, or switch its server.
    fn model(&self, owns: bool, action: &UiAction) -> (UiActionResult, ApiOutcome) {
        use crate::model_choice::Shown;
        if !owns {
            let reason = ActionRefusal::NotGranted;
            return (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        }
        if let UiAction::SetModel {
            name,
            server,
            endpoint,
        } = action
        {
            let shown = Shown {
                server: server.as_deref(),
                endpoint: endpoint.as_deref(),
            };
            return self.set_model(name.as_deref(), shown);
        }
        if let UiAction::SetModelReasoning {
            reasoning,
            server,
            endpoint,
        } = action
        {
            let shown = Shown {
                server: server.as_deref(),
                endpoint: endpoint.as_deref(),
            };
            return self.set_model_reasoning(*reasoning, shown);
        }
        if let UiAction::SwitchModelServer {
            other,
            server,
            endpoint,
        } = action
        {
            return self.switch_model_server(*other, server.as_deref(), endpoint.as_deref());
        }
        self.read_model()
    }

    /// The model Hatchling uses, and the models its server has.
    fn read_model(&self) -> (UiActionResult, ApiOutcome) {
        let listed = crate::model_choice::listed(&self.config.scheduler);
        let model = crate::model_choice::state(&self.config.scheduler, listed);
        (UiActionResult::Model { model }, ApiOutcome::Served)
    }

    /// Chooses `name` as the model runs call, or the operator's again with
    /// none, answered with the model as it then stands. Only while the
    /// server the owner was `shown` is the one in use.
    fn set_model(
        &self,
        name: Option<&str>,
        shown: crate::model_choice::Shown<'_>,
    ) -> (UiActionResult, ApiOutcome) {
        use crate::model_choice::NotSet;
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let scheduler = &self.config.scheduler;
        let set = crate::model_choice::listed_for(scheduler, shown).and_then(|listed| {
            crate::model_choice::set(scheduler, name, listed.as_ref(), shown)
                .map(|limited| (limited, listed))
        });
        match set {
            Ok((limited, listed)) => {
                self.tell_limited(limited);
                crate::model_hold::let_go(scheduler);
                let model = crate::model_choice::state(scheduler, listed);
                (UiActionResult::Model { model }, ApiOutcome::Served)
            }
            Err(NotSet::Invalid | NotSet::NotOnServer | NotSet::NoOther | NotSet::Moved) => {
                refused(ActionRefusal::BadRequest)
            }
            Err(NotSet::Off | NotSet::NotGranted | NotSet::NoModel) => {
                refused(ActionRefusal::Unavailable)
            }
            Err(NotSet::NoLimit) => self.not_limited(),
            Err(NotSet::Io(error)) => {
                tracing::warn!(error = %error, "the chosen model couldn't be kept");
                refused(ActionRefusal::Unavailable)
            }
            Err(NotSet::OnlyLimited(error)) => {
                tracing::warn!(error = %error, "the chosen model couldn't be kept");
                self.only_limited()
            }
        }
    }

    /// Chooses how hard the model in use thinks, or the operator's again
    /// with none (WO-063), answered with the model as it then stands. Only
    /// while the server the owner was `shown` is the one in use.
    fn set_model_reasoning(
        &self,
        reasoning: Option<hatchling_core::ModelReasoning>,
        shown: crate::model_choice::Shown<'_>,
    ) -> (UiActionResult, ApiOutcome) {
        use crate::model_choice::NotSet;
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        match crate::model_choice::set_reasoning(&self.config.scheduler, reasoning, shown) {
            Ok(()) => {
                tracing::info!(
                    reasoning = reasoning.map(hatchling_core::ModelReasoning::as_setting),
                    "the owner chose how hard the model thinks"
                );
                self.read_model()
            }
            Err(NotSet::NoModel | NotSet::Off) => refused(ActionRefusal::Unavailable),
            Err(
                NotSet::Invalid
                | NotSet::NotOnServer
                | NotSet::NoOther
                | NotSet::NotGranted
                | NotSet::NoLimit
                | NotSet::Moved,
            ) => refused(ActionRefusal::BadRequest),
            Err(NotSet::Io(error) | NotSet::OnlyLimited(error)) => {
                tracing::warn!(error = %error, "the chosen thinking effort couldn't be kept");
                refused(ActionRefusal::Unavailable)
            }
        }
    }

    /// Switches to the operator's other model server with `other`, or back
    /// to their first, answered with the model as it then stands.
    ///
    /// Only to a server egress grants: to runs (`HATCHLING_EGRESS_GRANTS`)
    /// and to the chat (`HATCHLING_API_GRANTS`) both. A server named, with
    /// the `endpoint` the owner was shown, only while it's still there.
    fn switch_model_server(
        &self,
        other: bool,
        server: Option<&str>,
        endpoint: Option<&str>,
    ) -> (UiActionResult, ApiOutcome) {
        use crate::model_choice::NotSet;
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        // The chat's grants are the app's, when there's a chat at all.
        let chat = crate::api_auth::ApiConfig::from_env(self.config)
            .ok()
            .and_then(|api| crate::chat_run::chat_grants(&api.grants));
        let granted =
            |destination: &str| reaches(&self.config.egress.grants, chat.as_deref(), destination);
        // By its name, when the owner names one; `first` is no other.
        let switched = server.map_or_else(
            || crate::model_choice::switch(&self.config.scheduler, other, &granted),
            |name| {
                crate::model_choice::switch_to(
                    &self.config.scheduler,
                    (name != crate::model_servers::FIRST).then_some(name),
                    endpoint,
                    &granted,
                )
            },
        );
        match switched {
            Ok(limited) => {
                self.tell_limited(limited);
                crate::model_hold::let_go(&self.config.scheduler);
                tracing::info!(other, server, "the owner switched the model's server");
                self.read_model()
            }
            Err(NotSet::NoOther | NotSet::Invalid | NotSet::NotOnServer) => {
                refused(ActionRefusal::BadRequest)
            }
            Err(NotSet::Moved) => {
                tracing::warn!(
                    server,
                    "a switch to a model server that moved since the owner was shown it was refused"
                );
                refused(ActionRefusal::BadRequest)
            }
            Err(NotSet::Off | NotSet::NoModel) => refused(ActionRefusal::Unavailable),
            Err(NotSet::NoLimit) => self.not_limited(),
            Err(NotSet::NotGranted) => {
                tracing::warn!(
                    other,
                    server,
                    "a switch to a model server egress doesn't grant was refused"
                );
                refused(ActionRefusal::Unavailable)
            }
            Err(NotSet::Io(error)) => {
                tracing::warn!(error = %error, "the model's server couldn't be switched");
                refused(ActionRefusal::Unavailable)
            }
            Err(NotSet::OnlyLimited(error)) => {
                tracing::warn!(error = %error, "the model's server couldn't be switched");
                self.only_limited()
            }
        }
    }
}

/// What the chat says once choosing a model that's charged for set the
/// default spend limit (#1465).
fn limit_set() -> String {
    format!(
        "This model costs money, and you had no spending limit, so one of {} a month is set. You can change it under Settings, Usage.",
        crate::usage::dollars(crate::model_switch::DEFAULT_SPEND_MICRO_USD)
    )
}

/// What the chat says when a model that's charged for wasn't chosen, as no
/// spend limit could be set (#1465).
const NO_LIMIT: &str = "Your model stays as it was. The one you chose costs money, and Hatchling couldn't set a spending limit. Set one under Settings, Usage, and choose the model again.";

impl Ops<'_> {
    /// Tells the owner, in the chat, that a spend limit was set, when one was
    /// `limited`: whether they chose the model in the app or by a command.
    fn tell_limited(&self, limited: bool) {
        if limited {
            tracing::info!("a spend limit was set, as the model chosen is charged for");
            self.tell_in_chat(limit_set());
        }
    }

    /// The answer when no spend limit could be set for a model that's charged
    /// for: refused, and the chat says why.
    fn not_limited(&self) -> (UiActionResult, ApiOutcome) {
        tracing::warn!(
            "a model that's charged for wasn't chosen: no spend limit could be read or set"
        );
        self.stays(String::from(NO_LIMIT))
    }

    /// The answer when the limit was set and the choice then couldn't be
    /// kept: refused, and the chat says what did change.
    fn only_limited(&self) -> (UiActionResult, ApiOutcome) {
        self.stays(format!(
            "Your model stays as it was: Hatchling couldn't keep your choice. The one you chose costs money, so a spending limit of {} a month was set first, and it stays. You can change it under Settings, Usage.",
            crate::usage::dollars(crate::model_switch::DEFAULT_SPEND_MICRO_USD)
        ))
    }

    /// Refused as unavailable, with `why` in the chat.
    fn stays(&self, why: String) -> (UiActionResult, ApiOutcome) {
        self.tell_in_chat(why);
        (
            UiActionResult::Refused {
                reason: ActionRefusal::Unavailable,
            },
            ApiOutcome::Refused,
        )
    }

    /// Hatchling's own notice in the owner's chat.
    fn tell_in_chat(&self, text: String) {
        let Ok(message_id) = crate::approval::random_hex("msg-") else {
            tracing::warn!("the owner was not told: no entropy for the notice's id");
            return;
        };
        self.bus.push(
            Timestamp::now().to_string(),
            UiEventBody::ChatMessage(ChatMessage {
                chat_id: String::from(LOCAL_CHAT),
                message_id,
                author: ChatAuthor::System,
                run: None,
                out_of_steps: false,
                remembered: None,
                brings_back: None,
                spoken: false,
                text,
            }),
        );
    }
}

/// Whether runs, with `egress` (the operator's egress grants), and the
/// chat, with `chat` (its grants, when there's a chat), reach the model's
/// server at `destination`.
fn reaches(egress: &[String], chat: Option<&[ScheduleGrant]>, destination: &str) -> bool {
    let grant = ScheduleGrant::Egress {
        destination: destination.to_owned(),
    };
    egress.iter().any(|granted| granted == destination)
        && chat.is_none_or(|chat| chat.contains(&grant))
}

impl<'a> Ops<'a> {
    /// The owner's answer to a browser's code request (WO-030): a code
    /// given, or the request declined; the owner's alone.
    fn code(&self, owner: bool, action: &UiAction) -> (UiActionResult, ApiOutcome) {
        if let UiAction::GiveCode {
            session_id,
            request_id,
            code,
        } = action
        {
            return self.browser(owner, OwnerAct::GiveCode(session_id, request_id, code));
        }
        if let UiAction::DeclineCode {
            session_id,
            request_id,
        } = action
        {
            return self.browser(owner, OwnerAct::DeclineCode(session_id, request_id));
        }
        (
            UiActionResult::Refused {
                reason: ActionRefusal::Unavailable,
            },
            ApiOutcome::Refused,
        )
    }

    /// The owner's `act` on the agent's browser (WO-029), and the owner's
    /// alone: refused unless the caller is the `owner`.
    fn browser(&self, owner: bool, act: OwnerAct<'_>) -> (UiActionResult, ApiOutcome) {
        if !owner {
            return (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            );
        }
        let board = crate::browser_board::board(self.config);
        match act {
            OwnerAct::Take(session_id) => {
                control_answer(session_id, Handoff::Takeover, board.take(session_id))
            }
            OwnerAct::Return(session_id, seen) => {
                let handed = board.hand_back(session_id, seen);
                if handed.is_ok() {
                    self.keep_session(session_id);
                }
                control_answer(session_id, Handoff::HandBack, handed)
            }
            OwnerAct::Keep(session_id) => self.keep_signed_in(session_id),
            OwnerAct::GiveCode(session_id, request_id, code) => code_answer(
                session_id,
                board.give_code(session_id, request_id, code),
                true,
            ),
            OwnerAct::DeclineCode(session_id, request_id) => code_answer(
                session_id,
                board.decline_code(session_id, request_id),
                false,
            ),
            OwnerAct::Stop(session_id) => self.stop_browser(session_id),
            OwnerAct::Input(session_id, input) => {
                let done = board.input(session_id, input);
                // What they signed in to meanwhile is kept, as when they
                // hand it back.
                if done == Err(InputRefusal::Control(ControlRefusal::SiteBlocked)) {
                    self.keep_session(session_id);
                    board.close(session_id);
                }
                input_answer(session_id, done)
            }
        }
    }

    /// The owner keeps the sign-in of the agent's browser `session_id`
    /// (WO-030), while they drive it: its sites become a profile, the one
    /// it's visiting first, and its session is kept for them.
    fn keep_signed_in(&self, session_id: &str) -> (UiActionResult, ApiOutcome) {
        let board = crate::browser_board::board(self.config);
        let (sites, driven) = match board.sign_in_of(session_id) {
            Ok(held) => held,
            Err(reason) => {
                return (
                    UiActionResult::ControlRefused {
                        session_id: session_id.to_owned(),
                        reason,
                    },
                    ApiOutcome::Refused,
                );
            }
        };
        let not_kept = |outcome| (UiActionResult::Profiles { outcome }, ApiOutcome::Refused);
        let Some(profiles) = crate::browser_profiles::Profiles::of(self.config, self.key) else {
            return not_kept(ProfileResult::Off);
        };
        let now = Timestamp::now().as_second();
        let kept = crate::browser_ops::read_jar(&driven).and_then(|jar| {
            let cookies = jar.len();
            let profile = profiles.keep(&sites, now)?;
            let dropped = profiles.keep_jar(&profile.id, jar, now, profile.signed_out)?;
            Ok((profile, cookies > dropped))
        });
        match kept {
            Ok((profile, signed_in)) => {
                board.profiled(session_id, &profile.id, profile.signed_out);
                (
                    UiActionResult::SignedInKept {
                        session_id: session_id.to_owned(),
                        profile: crate::browser_profiles::shown(&profile, signed_in),
                    },
                    ApiOutcome::Served,
                )
            }
            Err(error) => {
                tracing::error!(%error, "a sign-in can't be kept");
                not_kept(ProfileResult::Failed)
            }
        }
    }

    /// The session of the browser `session_id`, kept as its profile's if
    /// it runs one and the owner hasn't signed it out since (WO-030): the
    /// owner hands back what they did on it.
    fn keep_session(&self, session_id: &str) {
        let Some((profile, signed_out, driven)) =
            crate::browser_board::board(self.config).profile_of(session_id)
        else {
            return;
        };
        let Some(profiles) = crate::browser_profiles::Profiles::of(self.config, self.key) else {
            return;
        };
        let kept = crate::browser_ops::read_jar(&driven).and_then(|jar| {
            let jar = crate::browser_ops::sparing_blocked(
                self.config,
                self.key,
                &profiles,
                &profile,
                jar,
            );
            profiles.keep_jar(&profile, jar, Timestamp::now().as_second(), signed_out)
        });
        if let Err(error) = kept {
            tracing::warn!(%profile, %error, "a signed-in session can't be kept");
        }
    }

    /// The owner stops the agent's browser `session_id` (WO-029): its sites
    /// sealed now, and the browser closed at the agent's next op.
    fn stop_browser(&self, session_id: &str) -> (UiActionResult, ApiOutcome) {
        match crate::browser_board::board(self.config).stop(session_id) {
            Ok(()) => (
                UiActionResult::BrowserStopped {
                    session_id: session_id.to_owned(),
                },
                ApiOutcome::Served,
            ),
            Err(reason) => (
                UiActionResult::ControlRefused {
                    session_id: session_id.to_owned(),
                    reason,
                },
                ApiOutcome::Refused,
            ),
        }
    }

    /// The owner's `decision` on a confirmation, at the `revision` and
    /// `digest` they saw (WO-027): recorded on the broker's board, which
    /// queues an approval for its worker and tells the stream.
    fn decide(
        &self,
        owns: bool,
        confirmation_id: &str,
        (revision, digest): (u64, &str),
        decision: Decision,
        keep: Option<&[u32]>,
    ) -> (UiActionResult, ApiOutcome) {
        // Only the owner decides (WO-027): a caller holding less than every
        // grant the owner holds can't.
        if !owns {
            return (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            );
        }
        match crate::approval_board::decide_as_owner(
            self.config,
            self.key,
            confirmation_id,
            (revision, digest),
            decision,
            keep,
            Timestamp::now().as_second(),
        ) {
            Ok(decided) => (
                UiActionResult::Decided {
                    confirmation_id: confirmation_id.to_owned(),
                    decision,
                    kept: decided.kept,
                },
                ApiOutcome::Served,
            ),
            Err(reason) => {
                // The journal says why, so a refused decision can be told
                // from one that was never made.
                tracing::info!(
                    confirmation = confirmation_id,
                    ?reason,
                    ?decision,
                    "a decision on a confirmation was rejected"
                );
                (
                    UiActionResult::DecisionRejected {
                        confirmation_id: confirmation_id.to_owned(),
                        reason,
                    },
                    ApiOutcome::Refused,
                )
            }
        }
    }

    /// Queues `text` for the agent on the local channel, shows it on the
    /// stream with the agent working on it, and routes the agent's
    /// replies to the stream, each leaving it idle. Written while its chat
    /// was shown to share what `memory` says, if the app says.
    fn send(
        &self,
        chat_id: &str,
        text: &str,
        memory: Option<ChatMemory>,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let apart = || self.written_apart(chat_id, memory);
        let since = match apart() {
            Ok(since) => since,
            Err(reason) => return refused(reason),
        };
        let queue = |hub: &LocalHub, message| {
            let Some(since) = since else {
                return Ok(hub.inject(message));
            };
            let still = || apart().ok().flatten();
            inject_apart(hub, &message, since, still).ok_or(Unsent::ChatShares)
        };
        self.send_as(chat_id, text, queue, false, replies)
    }

    /// Whether what's sent to `chat_id` was written while that was kept
    /// separate, by `memory`: how often the chat has started afresh, as it's
    /// separate still, and those words go into it only until it does again
    /// (WO-082).
    ///
    /// # Errors
    ///
    /// Why they don't go into it: it shares what's remembered by now, or it
    /// isn't there.
    fn written_apart(
        &self,
        chat_id: &str,
        memory: Option<ChatMemory>,
    ) -> Result<Option<u64>, ActionRefusal> {
        if memory != Some(ChatMemory::Separate) {
            return Ok(None);
        }
        let side = self.side(chat_id)?.ok_or(ActionRefusal::ChatShares)?;
        // Before the list is read: it starts afresh once more after that says
        // that it shares.
        let since = side.hub.afresh();
        if crate::chat_reach::is_separate(self.config, self.key, Some(&side.id)) {
            Ok(Some(since))
        } else {
            Err(ActionRefusal::ChatShares)
        }
    }

    /// Keep going (WO-053): when the conversation's last run stopped
    /// before it was done, sends the owner's [`KEEP_GOING_TEXT`] as theirs,
    /// and its run is given the broker's record of the runs it continues.
    /// Otherwise there's nothing to continue.
    ///
    /// [`KEEP_GOING_TEXT`]: crate::chat_run::KEEP_GOING_TEXT
    fn keep_going(
        &self,
        owns: bool,
        chat_id: &str,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        let queue = |hub: &LocalHub, message| {
            hub.inject_keep_going(message)
                .ok_or(Unsent::NothingToContinue)
        };
        let text = crate::chat_run::KEEP_GOING_TEXT;
        self.send_as(chat_id, text, queue, false, replies)
    }

    /// As [`Self::send`], queued with `queue`: when it isn't, nothing is
    /// sent, and why is the answer. `spoken`, it was said in a call: it's
    /// shown so, and what's kept because of it says so ([`crate::call::SENDER`]).
    fn send_as(
        &self,
        chat_id: &str,
        text: &str,
        queue: impl FnOnce(&LocalHub, Message) -> Result<IngressEvent, Unsent>,
        spoken: bool,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if text.len() > MAX_INGRESS_TEXT_BYTES {
            return refused(ActionRefusal::BadRequest);
        }
        let side = match self.side(chat_id) {
            Ok(side) => side,
            Err(reason) => return refused(reason),
        };
        let Some(main) = self.hub else {
            return refused(ActionRefusal::Unavailable);
        };
        let Ok(message_id) = crate::approval::random_hex("msg-") else {
            return refused(ActionRefusal::Unavailable);
        };
        // A side chat's replies are on the stream whoever is connected
        // ([`keep_side_for_the_app`]).
        let hub = side.as_ref().map_or_else(
            || {
                replies.route(main, &self.bus);
                main
            },
            |side| &side.hub,
        );
        let from = if spoken { crate::call::SENDER } else { "api" };
        let message = Message {
            sender: SenderId(String::from(from)),
            channel: ChannelId::local(),
            text: text.to_owned(),
        };
        match queue(hub, message) {
            Err(Unsent::ChatShares) => refused(ActionRefusal::ChatShares),
            Err(Unsent::NothingToContinue) => (
                UiActionResult::NothingToContinue {
                    chat_id: chat_id.to_owned(),
                },
                ApiOutcome::Served,
            ),
            Ok(IngressEvent::Queued) => {
                // Kept sealed while it waits (#1193): a stop before a run
                // takes it shows it as not answered.
                if let Some(store) = ConversationStore::of(self.config, self.key) {
                    let store = store.in_chat(side.as_ref().map(|side| side.id.clone()));
                    if let Err(error) = store.keep_waiting(hub) {
                        tracing::warn!(%error, "a message waiting its turn can't be kept");
                    }
                }
                self.bus.push(
                    Timestamp::now().to_string(),
                    UiEventBody::ChatMessage(ChatMessage {
                        chat_id: chat_id.to_owned(),
                        message_id: message_id.clone(),
                        author: ChatAuthor::User,
                        run: None,
                        out_of_steps: false,
                        remembered: None,
                        brings_back: None,
                        spoken,
                        text: text.to_owned(),
                    }),
                );
                // The agent works on it from now, if a run will answer it
                // (#1414).
                hub.tell_queued();
                (
                    UiActionResult::MessageAccepted { message_id },
                    ApiOutcome::Served,
                )
            }
            Ok(IngressEvent::Refused | IngressEvent::Reply { .. }) => {
                refused(if side.is_some_and(|side| side.is_going()) {
                    ActionRefusal::NoSuchChat
                } else {
                    ActionRefusal::Unavailable
                })
            }
        }
    }
}

impl Ops<'_> {
    /// The owner's pause (WO-070): nothing that runs without them starts
    /// until they resume. Answered with the pause as it then stands.
    fn pause(&self, owns: bool) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        match crate::pause_ops::pause(
            &self.config.scheduler,
            self.key,
            Timestamp::now(),
            PausedBy::Owner,
        ) {
            Ok(pause) => {
                tracing::info!("the owner paused Hatchling");
                (UiActionResult::Paused { pause }, ApiOutcome::Served)
            }
            Err(error) => {
                tracing::warn!(%error, "Hatchling couldn't be paused");
                refused(ActionRefusal::Unavailable)
            }
        }
    }

    /// The owner's resume (WO-070): each schedule's next fire is worked
    /// out from now, and the fires missed are answered, none of them run.
    fn resume(&self, owns: bool) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        match crate::pause_ops::resume(&self.config.scheduler, self.key, Timestamp::now()) {
            Ok(missed) => {
                tracing::info!(missed = missed.len(), "the owner resumed Hatchling");
                (UiActionResult::Resumed { missed }, ApiOutcome::Served)
            }
            Err(error) => {
                tracing::warn!(%error, "Hatchling couldn't be resumed: it's still paused");
                refused(ActionRefusal::Unavailable)
            }
        }
    }

    /// The owner's away setting (WO-070): after how long without them
    /// Hatchling pauses itself. Days out of range are a bad request.
    fn set_away(&self, owns: bool, after: AwayAfter) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        if !crate::away::valid(after) {
            return refused(ActionRefusal::BadRequest);
        }
        match crate::away::set(&self.config.scheduler, after) {
            Ok(()) => (UiActionResult::Away { after }, ApiOutcome::Served),
            Err(error) => {
                tracing::warn!(%error, "the away setting couldn't be kept");
                refused(ActionRefusal::Unavailable)
            }
        }
    }

    /// The owner's Stop (WO-051): the chat's run in flight, its whole
    /// tree, ends at once. The chat says so as the run's end is taken.
    fn stop_run(&self, owns: bool, chat_id: &str) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        let side = match self.side(chat_id) {
            Ok(side) => side,
            Err(reason) => return refused(reason),
        };
        let Some(hub) = side.as_ref().map(|side| &side.hub).or(self.hub) else {
            return refused(ActionRefusal::Unavailable);
        };
        let chat_id = chat_id.to_owned();
        let stopped = crate::follow_ups::stop(hub);
        if stopped.is_empty() {
            return (
                UiActionResult::NothingToStop { chat_id },
                ApiOutcome::Served,
            );
        }
        tracing::info!("the owner stopped the chat's run");
        crate::schedule_ops::hold_asked_by_each(&self.config.scheduler, self.key, &stopped);
        (UiActionResult::RunStopped { chat_id }, ApiOutcome::Served)
    }

    /// Holds what the app puts in the chat box for the suggestion `id` in the
    /// conversation open now ([`crate::said::hold_in`]): should no new one
    /// start for it, that's the one it's sent in.
    fn hold_words_of(&self, id: &str) {
        let Some(hub) = self.hub else {
            return;
        };
        let words = crate::suggestions::words_of(self.config, id);
        if words.is_empty() {
            return;
        }
        let conversation = hub.conversation();
        if let Err(error) = crate::said::hold_in(self.config, self.key, hub, conversation, &words) {
            tracing::warn!(%error, "words in the owner's chat box aren't held past a restart");
        }
        hub.put_in_box();
    }

    /// Starts a new conversation on the local channel (WO-026): the next
    /// run is given nothing said before it. Every app of the owner's is
    /// told, in Hatchling's words, where the new one starts. When the owner
    /// started it for `idea`, one on their Ideas page that they started,
    /// the conversation is kept as that idea's; for any other id it is a
    /// new conversation like any. With `forget`, what the owner wrote in the
    /// last one is deleted (WO-081), and so are the notes of where schedules'
    /// runs got to. A side chat starts its own (WO-078).
    fn new_conversation(&self, owns: bool, action: &UiAction) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        let UiAction::NewConversation {
            chat_id,
            idea,
            forget,
        } = action
        else {
            return refused(ActionRefusal::BadRequest);
        };
        let (idea, forget) = (idea.as_deref(), *forget);
        match self.side(chat_id) {
            Ok(None) => {}
            Ok(Some(side)) => return self.new_side_conversation(&side, idea, forget),
            Err(reason) => return refused(reason),
        }
        let Some(hub) = self.hub else {
            return refused(ActionRefusal::Unavailable);
        };
        let Ok(message_id) = crate::approval::random_hex("msg-") else {
            return refused(ActionRefusal::Unavailable);
        };
        // What the app puts in the chat box for it isn't the owner's own
        // words, though they send it: held from the start.
        let held: Vec<String> = idea
            .map(|idea| crate::suggestions::words_of(self.config, idea))
            .into_iter()
            .collect();
        // Only an idea the owner started has a conversation of its own.
        let idea = idea
            .filter(|idea| crate::suggestions::is_started(self.config, idea))
            .map(str::to_owned);
        let start = || {
            match idea {
                Some(idea) => hub.new_conversation_for(idea),
                None => hub.new_conversation(),
            }
            for words in &held {
                // It has none yet, so they're held.
                let _ = hub.hold_words(hub.conversation(), words);
            }
        };
        let before = if forget { Before::Goes } else { Before::Stays };
        // The Library is told first, in two steps (WO-041, WO-043): its
        // next conversation with handing over off, then, once the chat has
        // moved on, on. A new conversation it can't be told of doesn't
        // start, or its items would be grouped with the last; while the
        // chat moves on, no run of the last gives anything; and a step that
        // fails leaves handing over off.
        let library = crate::library::Library::of(self.config, self.key);
        let begun = match &library {
            Some(library) => match library.begin_new_conversation() {
                Ok(number) => Some(number),
                Err(error) => {
                    tracing::error!(%error, "the Library couldn't be told of a new conversation");
                    return refused(ActionRefusal::Unavailable);
                }
            },
            None => None,
        };
        // What was kept is removed before the hub moves on, so a new
        // conversation the owner is told started outlives a restart. What
        // the memory loop hasn't read is set aside for it alone (#797).
        let gone = if let Some(store) = ConversationStore::of(self.config, self.key) {
            match store.start_new_with(start, before, &held) {
                Ok(gone) => gone,
                Err(error) => {
                    tracing::error!(%error, "a new conversation couldn't start");
                    return refused(ActionRefusal::Unavailable);
                }
            }
        } else {
            start();
            Gone::default()
        };
        if let (Some(library), Some(number)) = (&library, begun) {
            if let Err(error) = library.finish_new_conversation(number) {
                tracing::error!(%error, "handing over stays off: the Library couldn't finish a new conversation");
            }
        }
        // Each can repeat what the owner wrote: they go once that has.
        let stayed = forget
            && crate::run_note::forget(self.config, self.key, |_| true)
                .inspect_err(|error| {
                    tracing::error!(%error, "a note of where a schedule's run got to may still say what the owner wrote");
                })
                .is_err();
        let mut says = self.new_conversation_says(forget, gone);
        if stayed {
            says.push(' ');
            says.push_str(NOTES_STAYED);
        }
        self.conversation_started(LOCAL_CHAT, message_id, says)
    }

    /// Starts a new conversation in the side chat `side` (WO-078). Nothing of
    /// it is in the Library, which is the main chat's, and no idea is worked
    /// on there. With `forget`, what the owner wrote in this chat's last one
    /// is deleted, and nothing they wrote in another chat (WO-081).
    fn new_side_conversation(
        &self,
        side: &Side,
        idea: Option<&str>,
        forget: bool,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if idea.is_some() {
            return refused(ActionRefusal::MainChatOnly);
        }
        let (Some(store), Ok(message_id)) = (
            ConversationStore::of(self.config, self.key),
            crate::approval::random_hex("msg-"),
        ) else {
            return refused(ActionRefusal::Unavailable);
        };
        let store = store.in_chat(Some(side.id.clone()));
        let before = if forget { Before::Goes } else { Before::Stays };
        let gone = match store.start_new_in(&side.hub, || side.hub.new_conversation(), before) {
            Ok(gone) => gone,
            Err(_) if side.is_going() => return refused(ActionRefusal::NoSuchChat),
            Err(error) => {
                tracing::error!(%error, "a new conversation couldn't start in a side chat");
                return refused(ActionRefusal::Unavailable);
            }
        };
        self.conversation_started(
            &side.id,
            message_id,
            self.new_conversation_says(forget, gone),
        )
    }

    /// A new conversation started in the chat `chat_id`: the traces of the
    /// one left behind go with it (WO-060), and the app is told `text`, as
    /// `message_id`.
    fn conversation_started(
        &self,
        chat_id: &str,
        message_id: String,
        mut text: String,
    ) -> (UiActionResult, ApiOutcome) {
        // The owner is told when they didn't all go (#1427).
        let now = Timestamp::now().as_second();
        let forgotten = crate::trace_store::forget_chat(self.config, self.key, chat_id, now);
        if let Err(error) = forgotten {
            tracing::error!(%error, "the traces of the last conversation weren't all forgotten");
            text.push(' ');
            text.push_str(TRACES_STAYED);
        }
        self.bus.push(
            Timestamp::now().to_string(),
            UiEventBody::ChatMessage(ChatMessage {
                chat_id: chat_id.to_owned(),
                message_id,
                author: ChatAuthor::System,
                run: None,
                out_of_steps: false,
                remembered: None,
                brings_back: None,
                spoken: false,
                text,
            }),
        );
        (
            UiActionResult::ConversationStarted {
                chat_id: chat_id.to_owned(),
            },
            ApiOutcome::Served,
        )
    }

    /// What the owner is told where a new conversation starts: what becomes
    /// of what they wrote in the last (WO-081), as it is, with what isn't sure
    /// of it when that was to go, as `gone` says.
    fn new_conversation_says(&self, forget: bool, gone: Gone) -> String {
        if forget {
            let unsure = [(gone.unread, MESSAGES_UNREAD), (gone.maybe, MESSAGES_MAYBE)];
            let unsure = unsure.iter().filter(|(so, _)| *so).map(|(_, more)| *more);
            let all: Vec<&str> = std::iter::once(NEW_CONVERSATION_FORGOTTEN)
                .chain(unsure)
                .collect();
            return all.join(" ");
        }
        let kept = ConversationStore::of(self.config, self.key).is_some()
            && crate::said::keeps(&self.config.scheduler);
        String::from(if kept {
            NEW_CONVERSATION_KEPT
        } else {
            NEW_CONVERSATION
        })
    }
}

/// What the app shows where a new conversation starts.
pub const NEW_CONVERSATION: &str =
    "New conversation. The agent isn't given anything said before this.";

/// [`NEW_CONVERSATION`], where the owner's messages are kept (WO-081).
pub const NEW_CONVERSATION_KEPT: &str = "New conversation. The agent isn't given anything said before this, but it can search what you wrote.";

/// [`NEW_CONVERSATION`], when the owner chose to delete what they wrote in
/// the last one too (WO-081).
pub const NEW_CONVERSATION_FORGOTTEN: &str =
    "New conversation. What you wrote in the last one is deleted for good.";

/// What comes after [`NEW_CONVERSATION_FORGOTTEN`] when that isn't sure of
/// all of it.
pub const MESSAGES_UNREAD: &str = "Some of your earlier messages couldn't be read or deleted, so one of it may still be there: delete them all on your Memory page to be sure.";

/// What comes after it when the notes of where schedules' runs got to, which can
/// repeat what the owner wrote, couldn't all be deleted.
pub const NOTES_STAYED: &str =
    "A note of where a schedule's run got to couldn't be deleted: clear it on your Schedule page.";

/// What comes after it when where the last conversation began isn't known,
/// and what's kept of an earlier one may be of it.
pub const MESSAGES_MAYBE: &str = "Hatchling can't tell where it began, so some of what you wrote in it may still be here, or wait to be read for your memory tonight: delete them all on your Memory page to be sure.";

/// What the app shows with it when what earlier runs' models were sent
/// couldn't all be removed (#1427).
pub const TRACES_STAYED: &str = "Some of what earlier runs' models were sent may still be on this computer. Hatchling tries again at your next new conversation, and its log says why.";

/// Which of the stream's events a caller is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// Each one: the owner's, as each action on what they say is.
    Everything,
    /// The activity feed alone. A kind of event added later is the owner's
    /// until it's named here.
    Activity,
}

impl Shown {
    /// Whether an event saying `body` is sent.
    #[must_use]
    pub const fn sends(self, body: &UiEventBody) -> bool {
        match self {
            Self::Everything => true,
            Self::Activity => matches!(body, UiEventBody::Activity { .. }),
        }
    }
}

/// What an app that said nothing of side chats is sent of `told` (WO-078):
/// the main chat's events, none naming another chat, as if it were the only
/// one. None for one of a side chat's: a message, what its run does, a card,
/// a browser, or that the list changed.
pub(crate) fn of_the_main_chat(told: crate::api_stream::Told) -> Option<UiEvent> {
    if told.side {
        return None;
    }
    let mut event = told.event;
    if let UiEventBody::AgentStatus { waits_for, .. } = &mut event.body {
        *waits_for = None;
    }
    Some(event)
}

/// What `grants` let a caller do with schedules: delivering to the Feed
/// and Ideas pages too, when the caller is the owner, whose pages they are.
fn with_feed_page(grants: &BTreeSet<ScheduleGrant>, owns: bool) -> BTreeSet<ScheduleGrant> {
    let mut grants = grants.clone();
    if owns {
        grants.insert(crate::schedule_ops::feed_send());
        grants.insert(crate::schedule_ops::ideas_send());
    }
    grants
}

/// The grants a schedule op needs the caller to hold: a create's own, a
/// feed's derived ones, and for a cancel or a follow-up the owner's
/// whole set (a cancel can undo any schedule; a follow-up is a run's). A
/// list never comes here: it is filtered by the caller's grants instead.
fn schedule_needs(op: &ScheduleOp, owner: &BTreeSet<ScheduleGrant>) -> BTreeSet<ScheduleGrant> {
    match op {
        ScheduleOp::Create { grants, .. } => grants.iter().cloned().collect(),
        ScheduleOp::CreateFeed { channel, feed, .. } => {
            let mut grants: BTreeSet<ScheduleGrant> = hatchling_feed::Spec::parse(feed)
                .map(|spec| spec.grants().into_iter().collect())
                .unwrap_or_default();
            grants.insert(ScheduleGrant::ChannelSend {
                channel: channel.clone(),
            });
            grants
        }
        ScheduleOp::Cancel { .. }
        | ScheduleOp::Followup { .. }
        | ScheduleOp::List { .. }
        | ScheduleOp::Resolve { .. }
        | ScheduleOp::Retry { .. }
        | ScheduleOp::ListParked { .. }
        | ScheduleOp::ListHeldHooks { .. }
        | ScheduleOp::Dismiss { .. }
        | ScheduleOp::KeepRunning { .. }
        | ScheduleOp::Propose { .. } => owner.clone(),
    }
}

/// Keeps on `bus` what `hub` is given with no client to take it, for the
/// app to show whenever it connects, and tells `hub` of each held message
/// an app is sent (#1354).
///
/// The app is told when the agent works and when it doesn't, by what `hub`
/// says is being answered: from a message until its run is over (#1414).
/// It's told at once that nothing is, as an app that was connected before a
/// restart may still show the run that ended with it.
pub fn keep_for_the_app(hub: &LocalHub, bus: &Arc<Bus>) {
    bus.tells(hub);
    hub.set_fallback(chat_sink(Arc::clone(bus)));
    watch(LOCAL_CHAT, hub, bus);
}

/// As [`keep_for_the_app`], for the side chat `side` (WO-078): its replies are
/// said there, and what was scheduled in it is answered there (#1494).
pub(crate) fn keep_side_for_the_app(side: &Side, bus: &Arc<Bus>) {
    bus.tells_in(&side.id, &side.hub);
    side.hub
        .set_fallback(sink_of(Arc::clone(bus), side.id.clone()));
    watch(&side.id, &side.hub, bus);
}

/// Tells `bus` what `hub` says the chat `id` answers, from now on.
fn watch(id: &str, hub: &LocalHub, bus: &Arc<Bus>) {
    bus.watched(id);
    let (id, bus) = (id.to_owned(), Arc::clone(bus));
    hub.watch(Box::new(move |now| bus.answering(&id, now)));
}

/// The agent's replies on the local channel, as chat messages on `bus`: the
/// broker's record of the chat, which the app reads when it connects.
///
/// None says anything of what the agent does: any may be a schedule's
/// (#1414).
#[must_use]
pub fn chat_sink(bus: Arc<Bus>) -> hatchling_channel::Sink {
    sink_of(bus, String::from(LOCAL_CHAT))
}

/// [`chat_sink`], of the chat `chat_id`.
fn sink_of(bus: Arc<Bus>, chat_id: String) -> hatchling_channel::Sink {
    Box::new(move |cleared: &hatchling_channel::Cleared| {
        let reply = cleared.message();
        let message_id = crate::approval::random_hex("msg-")
            .map_err(|error| hatchling_channel::Error::Backend(error.to_string()))?;
        let origin = cleared.origin();
        bus.push_kept(
            Timestamp::now().to_string(),
            UiEventBody::ChatMessage(ChatMessage {
                chat_id: chat_id.clone(),
                message_id,
                // Hatchling's own notice is its word, not the agent's.
                author: if origin.notice {
                    ChatAuthor::System
                } else {
                    ChatAuthor::Agent
                },
                text: reply.text.clone(),
                run: origin.run.clone(),
                out_of_steps: origin.out_of_steps,
                remembered: None,
                brings_back: None,
                spoken: false,
            }),
            cleared.held(),
        );
        Ok(())
    })
}

/// What a file in reaches (WO-041): the Room's inbox, through the
/// spawner, and the keeper's check of what it holds. Tests stand in for
/// it.
pub(crate) trait Inbox {
    /// The turn one file in at a time is held by.
    fn turn(&self) -> &'static crate::file_in::Turns;
    /// Whether there is a Room for the agent to read a file in, so one may
    /// be put.
    fn read_by_the_agent(&self) -> bool;
    /// Whether the Room's disk is open, so the inbox can be listed, and a
    /// file taken out, even where the Room can't start.
    fn open(&self) -> bool;
    /// Puts `bytes` in the inbox, named for `stem`: its name.
    fn put(&self, stem: &str, bytes: &[u8]) -> Result<String, String>;
    /// The inbox's files.
    fn list(&self) -> Result<Vec<crate::room_disk::InboxEntry>, String>;
    /// Takes the file `name` out of the inbox.
    fn remove(&self, name: &str) -> Result<(), String>;
    /// Whether `bytes` hold a secret the broker keeps. Not known is yes.
    fn holds_secret(&self, bytes: &[u8]) -> bool;
}

/// Why the inbox can't be reached: the broker has no spawner.
const NO_SPAWNER: &str = "the broker has no spawner to reach the Room's inbox";

/// The installed Room's inbox, through the broker's spawner.
struct SpawnedInbox<'o> {
    config: &'o Config,
    key: &'o dyn OpensStores,
}

impl Inbox for SpawnedInbox<'_> {
    fn turn(&self) -> &'static crate::file_in::Turns {
        &crate::file_in::SENDING
    }

    fn read_by_the_agent(&self) -> bool {
        crate::room_ops::open()
    }

    fn open(&self) -> bool {
        crate::room_ops::disk_open()
    }

    fn put(&self, stem: &str, bytes: &[u8]) -> Result<String, String> {
        crate::spawner::spawner()
            .ok_or_else(|| String::from(NO_SPAWNER))?
            .room_inbox_put(stem, bytes)
    }

    fn list(&self) -> Result<Vec<crate::room_disk::InboxEntry>, String> {
        crate::spawner::spawner()
            .ok_or_else(|| String::from(NO_SPAWNER))?
            .room_inbox_list()
    }

    fn remove(&self, name: &str) -> Result<(), String> {
        crate::spawner::spawner()
            .ok_or_else(|| String::from(NO_SPAWNER))?
            .room_inbox_remove(name)
    }

    fn holds_secret(&self, bytes: &[u8]) -> bool {
        crate::held_check::check(
            crate::keeper::keeper(),
            self.config,
            self.key,
            crate::held_check::CheckFor::FileIn,
            None,
            bytes,
        )
        .unwrap_or(true)
    }
}

impl<'a> Ops<'a> {
    /// A file in from the app, or the inbox listed or changed (WO-041):
    /// the owner's alone, as a file in reaches the Room.
    fn inbox(
        &self,
        owns: bool,
        action: &UiAction,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        if !owns {
            let reason = ActionRefusal::NotGranted;
            return (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        }
        // Kept here and not in the Room, so the Room isn't asked, on or off.
        if matches!(action, UiAction::ListWaiting {}) {
            return (self.waits().list(), ApiOutcome::Served);
        }
        let inbox = SpawnedInbox {
            config: self.config,
            key: self.key,
        };
        self.files(action, &mut replies.sending, &inbox)
    }

    /// A file in from the app, or the inbox listed or changed (WO-041),
    /// through `inbox`, on the connection `sending` is.
    fn files(
        &self,
        action: &UiAction,
        sending: &mut Sending,
        inbox: &dyn Inbox,
    ) -> (UiActionResult, ApiOutcome) {
        let served = |result| (result, ApiOutcome::Served);
        let not = |reason| (UiActionResult::FileInRefused { reason }, ApiOutcome::Served);
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if let UiAction::BeginFileIn {
            chat_id,
            name,
            bytes,
        } = action
        {
            if let Err(reason) = self.in_main(chat_id) {
                return refused(reason);
            }
            if !inbox.read_by_the_agent() {
                return not(FileInRefusal::NoRoom);
            }
            let Ok(upload_id) = crate::approval::random_hex("file-") else {
                return refused(ActionRefusal::Unavailable);
            };
            let begun = Instant::now();
            return match sending.begin(
                inbox.turn(),
                upload_id.clone(),
                chat_id,
                name,
                *bytes,
                begun,
            ) {
                Ok(()) => served(UiActionResult::FileInBegun {
                    upload_id,
                    part_bytes: FILE_IN_PART_BYTES,
                }),
                Err(reason) => not(reason),
            };
        }
        if let UiAction::FileInPart {
            upload_id,
            seq,
            data,
        } = action
        {
            return match sending.part(upload_id, *seq, data, Instant::now()) {
                Ok(()) => served(UiActionResult::FileInPartTaken {
                    upload_id: upload_id.clone(),
                    seq: *seq,
                }),
                Err(reason) => not(reason),
            };
        }
        if let UiAction::EndFileIn { upload_id } = action {
            return match sending.end(upload_id, Instant::now()) {
                Ok(ready) => served(self.put_in(ready, sending, inbox)),
                Err(reason) => not(reason),
            };
        }
        if let UiAction::AnswerFile { upload_id, give } = action {
            // Named by the broker's own id for that one file: a name may be
            // another file's later.
            let waits = self.waits();
            return served(if *give {
                waits.give(upload_id, inbox)
            } else {
                waits.let_go(upload_id)
            });
        }
        if let UiAction::RemoveInboxFile { name } = action {
            if !inbox.open() {
                return not(FileInRefusal::NoRoom);
            }
            return match inbox.remove(name) {
                Ok(()) => {
                    // The model isn't told of a file no longer there.
                    if let Some(hub) = self.hub {
                        hub.forget_note(name);
                    }
                    served(UiActionResult::InboxFileRemoved { name: name.clone() })
                }
                Err(said) => not(FileInRefusal::Refused { said: plain(&said) }),
            };
        }
        if !matches!(action, UiAction::ListInbox {}) {
            return refused(ActionRefusal::BadRequest);
        }
        if !inbox.open() {
            return not(FileInRefusal::NoRoom);
        }
        match inbox.list() {
            Ok(files) => served(UiActionResult::Inbox {
                files: files
                    .into_iter()
                    .map(|file| InboxFile {
                        name: file.name,
                        bytes: file.bytes,
                    })
                    .collect(),
            }),
            Err(said) => not(FileInRefusal::Refused { said: plain(&said) }),
        }
    }

    /// The Library listed, a file read out of it, or one removed (WO-041):
    /// the owner's alone. A file is read back whole and to its hash once,
    /// and its parts are given in order from that copy.
    fn library(
        &self,
        owns: bool,
        action: &UiAction,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        let served = |result| (result, ApiOutcome::Served);
        let not = |reason| served(UiActionResult::FileOutRefused { reason });
        // A part reads the copy held, never the Library.
        if let UiAction::FileOutPart { download_id, seq } = action {
            if replies.download.as_deref() != Some(download_id.as_str()) {
                return not(FileOutRefusal::UnknownDownload);
            }
            return match replies.holding().part(download_id, *seq, Instant::now()) {
                Ok(data) => served(UiActionResult::FileOutPartRead {
                    download_id: download_id.clone(),
                    seq: *seq,
                    data,
                }),
                Err(reason) => not(reason),
            };
        }
        let Some(library) = crate::library::Library::of(self.config, self.key) else {
            return refused(ActionRefusal::Unavailable);
        };
        let unreadable = |error: String| {
            tracing::warn!(%error, "the Library couldn't be read for the owner");
            refused(ActionRefusal::Unavailable)
        };
        if let UiAction::BeginFileOut { id, file } = action {
            return Self::begin_file_out(&library, id, *file, replies);
        }
        if let UiAction::ListFolder { id, from } = action {
            return match Self::folder_page(&library, id, *from) {
                Ok(result) => served(result),
                Err(error) => unreadable(error),
            };
        }
        if let UiAction::RemoveLibraryFile { id } = action {
            return match library.remove(id) {
                Ok(true) => {
                    // A copy being downloaded goes with it.
                    replies.holding().forget_file(id);
                    // Every app reads its list again.
                    self.bus
                        .push(Timestamp::now().to_string(), UiEventBody::LibraryChanged {});
                    served(UiActionResult::LibraryFileRemoved { id: id.clone() })
                }
                Ok(false) => not(FileOutRefusal::Gone),
                Err(error) => unreadable(error),
            };
        }
        if !matches!(action, UiAction::ListLibrary {}) {
            return refused(ActionRefusal::BadRequest);
        }
        match library.shelf() {
            Ok(read) => {
                let standing = standing(&read);
                // Newest first: the index keeps them oldest first.
                let (files, folders): (Vec<_>, Vec<_>) = read
                    .items
                    .into_iter()
                    .rev()
                    .partition(|item| item.kind == crate::library::ItemKind::File);
                served(UiActionResult::Library {
                    files: files.into_iter().map(shown).collect(),
                    folders: folders.into_iter().map(shown_folder).collect(),
                    removed: read.removed.into_iter().map(shown_removed).collect(),
                    standing,
                })
            }
            Err(error) => unreadable(error),
        }
    }

    /// The page of folder `id`'s list from `from`, read back whole and to
    /// its hash: at most [`FOLDER_PAGE`] entries.
    fn folder_page(
        library: &crate::library::Library<'_>,
        id: &str,
        from: u32,
    ) -> Result<UiActionResult, String> {
        let not = |reason| Ok(UiActionResult::FileOutRefused { reason });
        let Some(item) = library.items()?.into_iter().find(|item| item.id == id) else {
            return not(FileOutRefusal::Gone);
        };
        if item.kind != crate::library::ItemKind::Folder {
            return not(FileOutRefusal::NotAFolder);
        }
        let total = u32::try_from(item.files).unwrap_or(u32::MAX);
        if from >= total {
            return not(FileOutRefusal::OutOfRange);
        }
        let entries = match library.list_of(id)? {
            crate::library::ListOut::Whole(entries) => entries,
            crate::library::ListOut::Gone => return not(FileOutRefusal::Gone),
            crate::library::ListOut::Damaged => return not(FileOutRefusal::Damaged),
        };
        let entries = entries
            .into_iter()
            .skip(usize::try_from(from).unwrap_or(usize::MAX))
            .take(usize::try_from(FOLDER_PAGE).unwrap_or(usize::MAX))
            .map(|entry| FolderEntry {
                path: entry.path,
                bytes: entry.bytes,
                sha256: entry.sha256,
            })
            .collect();
        Ok(UiActionResult::Folder {
            id: id.to_owned(),
            from,
            total,
            entries,
        })
    }

    /// Begins reading the file `id`, or file `file` of the folder `id`,
    /// out of `library` for the connection `replies` is: read back whole
    /// and to its own hash, and held, under the item's id, while its parts
    /// are asked. The connection's last download is let go.
    fn begin_file_out(
        library: &crate::library::Library<'_>,
        id: &str,
        file: Option<u32>,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let served = |result| (result, ApiOutcome::Served);
        let not = |reason| served(UiActionResult::FileOutRefused { reason });
        let unreadable = |error: String| {
            tracing::warn!(%error, "the Library couldn't be read for the owner");
            let reason = ActionRefusal::Unavailable;
            (UiActionResult::Refused { reason }, ApiOutcome::Refused)
        };
        // A new download lets go of the connection's last, whatever comes
        // of it.
        if let Some(before) = replies.download.take() {
            replies.holding().let_go(&before);
        }
        let item = match library.items() {
            Ok(items) => items.into_iter().find(|item| item.id == id),
            Err(error) => return unreadable(error),
        };
        let Some(item) = item else {
            return not(FileOutRefusal::Gone);
        };
        // A folder's file is asked by its place, within its count, before
        // anything is read; a file by its id alone.
        let place = match (item.kind, file) {
            (crate::library::ItemKind::File, None) => None,
            (crate::library::ItemKind::File, Some(_)) => return not(FileOutRefusal::NotAFolder),
            (crate::library::ItemKind::Folder, None) => return not(FileOutRefusal::AFolder),
            (crate::library::ItemKind::Folder, Some(n)) if u64::from(n) < item.files => Some(n),
            (crate::library::ItemKind::Folder, Some(_)) => return not(FileOutRefusal::OutOfRange),
        };
        let Ok(download_id) = crate::approval::random_hex("out-") else {
            return unreadable(String::from("no entropy for a download's id"));
        };
        // A busy broker reads nothing.
        if !replies.holding().has_room(Instant::now()) {
            return not(FileOutRefusal::Busy);
        }
        let Some(n) = place else {
            let bytes = match library.read_out(id) {
                Ok(crate::library::ReadOut::Whole(bytes)) => bytes,
                Ok(crate::library::ReadOut::Gone) => return not(FileOutRefusal::Gone),
                Ok(crate::library::ReadOut::Damaged) => return not(FileOutRefusal::Damaged),
                Err(error) => return unreadable(error),
            };
            return match hold(library, (&download_id, id), bytes, replies) {
                Ok(parts) => {
                    replies.download = Some(download_id.clone());
                    served(UiActionResult::FileOutBegun {
                        download_id,
                        file: shown(item),
                        parts,
                    })
                }
                Err(reason) => not(reason),
            };
        };
        // Its entry, path, length and hash, and its bytes, read at once.
        let (entry, bytes) = match library.entry_out(id, usize::try_from(n).unwrap_or(usize::MAX)) {
            Ok(crate::library::EntryOut::Whole(entry, bytes)) => (entry, bytes),
            Ok(crate::library::EntryOut::Gone) => return not(FileOutRefusal::Gone),
            Ok(crate::library::EntryOut::Damaged) => return not(FileOutRefusal::Damaged),
            Err(error) => return unreadable(error),
        };
        match hold(library, (&download_id, id), bytes, replies) {
            Ok(parts) => {
                replies.download = Some(download_id.clone());
                served(UiActionResult::FolderFileOutBegun {
                    download_id,
                    id: id.to_owned(),
                    file: n,
                    path: entry.path,
                    bytes: entry.bytes,
                    sha256: entry.sha256,
                    parts,
                })
            }
            Err(reason) => not(reason),
        }
    }

    /// The files that wait for the owner's yes (#1525).
    const fn waits(&self) -> crate::waiting_ops::Waits<'_> {
        crate::waiting_ops::Waits {
            config: self.config,
            keys: self.key,
            hub: self.hub,
            bus: &self.bus,
        }
    }

    /// Puts a file that is in, whole, in the inbox: the chat and the model
    /// are told of it, and Activity keeps how it ended. Its turn is let go
    /// once it is put. One that holds a secret, itself or its name, or that
    /// couldn't be checked for one, never goes there from here: it's kept to
    /// wait for the owner's yes, or it's refused (#1525).
    fn put_in(&self, ready: Ready, sending: &mut Sending, inbox: &dyn Inbox) -> UiActionResult {
        let bytes = u64::try_from(ready.bytes.len()).unwrap_or(u64::MAX);
        let hits = ready.looked_through(|text| inbox.holds_secret(text));
        if hits.in_bytes || hits.in_name {
            let result = self.waits().keep(&ready, !hits.in_name);
            // Of one that waits, Activity has a line once it's settled.
            if !matches!(result, UiActionResult::FileInWaits { .. }) {
                sending.crossed(crate::file_in::crossing(None, bytes, FileInEnded::Refused));
            }
            return result;
        }
        let put = inbox.put(&ready.stem, &ready.bytes);
        let (ended, name, result) = match put {
            Ok(placed_as) if placed(&placed_as, &ready.stem) => {
                let file = FileIn {
                    chat_id: ready.chat_id.clone(),
                    message_id: ready.upload_id.clone(),
                    name: ready.name.clone(),
                    placed_as: placed_as.clone(),
                    bytes,
                    holds_secret: false,
                };
                if let Some(hub) = self.hub {
                    hub.note(placed_as.clone(), crate::file_in::note(&placed_as, bytes));
                }
                self.bus.push(
                    Timestamp::now().to_string(),
                    UiEventBody::FileIn(file.clone()),
                );
                let result = UiActionResult::FileInPlaced {
                    upload_id: ready.upload_id.clone(),
                    file,
                };
                (FileInEnded::Placed, Some(placed_as), result)
            }
            Ok(odd) => {
                // Named as the inbox never names a file: whatever it is,
                // nobody is told of it as one.
                tracing::warn!(name = %odd, "the spawner named a file in the Room's inbox as the inbox doesn't");
                let reason = FileInRefusal::Unknown;
                (
                    FileInEnded::Unknown,
                    None,
                    UiActionResult::FileInRefused { reason },
                )
            }
            Err(said) if said.starts_with(crate::spawner::INBOX_UNHEARD) => (
                FileInEnded::Unknown,
                None,
                UiActionResult::FileInRefused {
                    reason: FileInRefusal::Unknown,
                },
            ),
            Err(said) => (
                FileInEnded::Refused,
                None,
                UiActionResult::FileInRefused {
                    reason: FileInRefusal::Refused { said: plain(&said) },
                },
            ),
        };
        sending.crossed(crate::file_in::crossing(name, bytes, ended));
        drop(ready);
        result
    }
}

/// Whether `placed_as` is a name the inbox gives a file of `stem`.
pub(crate) fn placed(placed_as: &str, stem: &str) -> bool {
    hatchling_sys::room_inbox::is_name(placed_as)
        && placed_as
            .split_once('-')
            .is_some_and(|(_, named)| named == stem)
}

/// What the owner is told of the inbox's refusal `said`: its own words,
/// when they are one of its refusals; otherwise a sentence of the
/// broker's, and what was said goes to the broker's log.
pub(crate) fn plain(said: &str) -> String {
    if hatchling_sys::room_inbox::is_refusal(said) {
        return said.to_owned();
    }
    tracing::warn!(%said, "the Room's inbox couldn't be reached or changed");
    String::from(INBOX_FAILED)
}

/// What the owner is told when the inbox couldn't be reached or changed.
const INBOX_FAILED: &str = "the agent's inbox couldn't be reached: Hatchling's log says why";

/// Holds `bytes`, read out of the item `id` in `library`, as the download
/// `download_id` for the connection `replies` is: how many parts it is.
/// An item removed while it was read is let go at once, so no copy of a
/// removed item is held; a removal after this lets it go itself.
///
/// # Errors
///
/// Why it isn't held: no room, or the item was removed.
fn hold(
    library: &crate::library::Library<'_>,
    (download_id, id): (&str, &str),
    bytes: zeroize::Zeroizing<Vec<u8>>,
    replies: &Replies<'_>,
) -> Result<u32, FileOutRefusal> {
    let parts = replies
        .holding()
        .begin((download_id, id), bytes, Instant::now())?;
    let kept = library
        .items()
        .is_ok_and(|items| items.iter().any(|item| item.id == id));
    if !kept {
        replies.holding().let_go(download_id);
        return Err(FileOutRefusal::Gone);
    }
    Ok(parts)
}

/// The reply an item came from, as the owner is shown it: none for one
/// kept before items were grouped.
fn reply_of(reply: String) -> Option<String> {
    (!reply.is_empty()).then_some(reply)
}

/// A file the Library keeps, as the owner is shown it.
pub(crate) fn shown(file: crate::library::KeptItem) -> LibraryFile {
    LibraryFile {
        id: file.id,
        name: file.name,
        bytes: file.bytes,
        sha256: file.sha256,
        kept_at: file.kept_at,
        conversation: file.conversation,
        reply: reply_of(file.reply),
    }
}

/// An item removed that the open conversation gave, as the owner is
/// shown it.
fn shown_removed(gone: crate::library::Removed) -> hatchling_core::ui::LibraryRemoved {
    hatchling_core::ui::LibraryRemoved {
        id: gone.id,
        name: gone.name,
        folder: gone.kind == crate::library::ItemKind::Folder,
        files: u32::try_from(gone.files).unwrap_or(u32::MAX),
        bytes: gone.bytes,
        reply: gone.reply,
    }
}

/// A folder the Library keeps, as the owner is shown it.
pub(crate) fn shown_folder(folder: crate::library::KeptItem) -> LibraryFolder {
    LibraryFolder {
        id: folder.id,
        name: folder.name,
        files: u32::try_from(folder.files).unwrap_or(u32::MAX),
        bytes: folder.bytes,
        sha256: folder.sha256,
        kept_at: folder.kept_at,
        conversation: folder.conversation,
        reply: reply_of(folder.reply),
        left_out: folder.left_out,
    }
}

/// The Library's use by `shelf`'s items against its bounds, and the open
/// conversation's standing: each item counted, as the Library counts it
/// against its most, all as they were at one moment.
fn standing(shelf: &crate::library::Shelf) -> LibraryStanding {
    use crate::library::{
        HANDED_PER_CONVERSATION, LIBRARY_BYTES, LIBRARY_FILES, LIBRARY_ITEMS, READ_PER_CONVERSATION,
    };
    let (bytes, files) = shelf
        .items
        .iter()
        .fold((0_u64, 0_u64), |(bytes, files), item| {
            (
                bytes.saturating_add(item.bytes),
                files.saturating_add(item.files),
            )
        });
    LibraryStanding {
        files: u32::try_from(shelf.items.len()).unwrap_or(u32::MAX),
        file_limit: u32::try_from(LIBRARY_ITEMS).unwrap_or(u32::MAX),
        bytes,
        byte_limit: LIBRARY_BYTES,
        given: shelf.handed,
        given_limit: HANDED_PER_CONVERSATION,
        off: shelf.off,
        files_in_all: u32::try_from(files).unwrap_or(u32::MAX),
        files_in_all_limit: u32::try_from(LIBRARY_FILES).unwrap_or(u32::MAX),
        read: shelf.read,
        read_limit: READ_PER_CONVERSATION,
        conversation: shelf.conversation,
    }
}

/// The owner's chat, as a call uses it.
struct CalledIn<'o, 'a> {
    ops: &'o Ops<'a>,
    replies: &'o mut Replies<'a>,
}

impl Chat for CalledIn<'_, '_> {
    fn paused(&self) -> bool {
        crate::pause_ops::held(&self.ops.config.scheduler, self.ops.key)
    }

    fn last(&self) -> Option<u64> {
        self.ops.bus.after(None).last().map(|event| event.seq)
    }

    fn came(&self, mark: Option<u64>) -> (Option<u64>, Vec<Came>) {
        let events = self.ops.bus.after(mark);
        let last = events.last().map(|event| event.seq).or(mark);
        let came = events.into_iter().filter_map(|event| {
            let UiEventBody::ChatMessage(message) = event.body else {
                return None;
            };
            if message.chat_id != LOCAL_CHAT {
                return None;
            }
            match message.author {
                ChatAuthor::User => None,
                ChatAuthor::Agent => Some(Came::Answer(message.text)),
                ChatAuthor::System => Some(Came::Notice),
            }
        });
        (last, came.collect())
    }

    fn send(&mut self, words: &str) -> bool {
        // Words of theirs are the owner being there; a call's silence isn't.
        crate::away::seen(&self.ops.config.scheduler, self.ops.key, Timestamp::now());
        let queue = |hub: &LocalHub, message| Ok(hub.inject(message));
        let sent = self
            .ops
            .send_as(LOCAL_CHAT, words, queue, true, self.replies);
        matches!(sent.0, UiActionResult::MessageAccepted { .. })
    }
}

impl<'a> Ops<'a> {
    /// An `action` on a call (WO-049): the owner's alone, as what's said in
    /// one is a message of theirs.
    fn call(
        &self,
        owns: bool,
        action: &UiAction,
        replies: &mut Replies<'a>,
    ) -> (UiActionResult, ApiOutcome) {
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        if !owns {
            return refused(ActionRefusal::NotGranted);
        }
        if let UiAction::StartCall { chat_id, .. } = action {
            if let Err(reason) = self.in_main(chat_id) {
                return refused(reason);
            }
        }
        if self.hub.is_none() {
            return refused(ActionRefusal::Unavailable);
        }
        // Out of the connection's replies while it sends by them.
        let mut calling = std::mem::take(&mut replies.calling).on(self.calls);
        let mut chat = CalledIn { ops: self, replies };
        let done = calling.act(action, &mut chat, Instant::now());
        replies.calling = calling;
        done.map_or_else(
            || refused(ActionRefusal::Unavailable),
            |result| (result, ApiOutcome::Served),
        )
    }
}

/// One connection's reply route: while attached, the agent's replies on
/// the local channel go to the stream. Detached when dropped, unless a
/// newer client has taken the route since.
#[derive(Default)]
pub struct Replies<'h> {
    attached: Option<(&'h LocalHub, SinkId)>,
    /// The file it is sending into the Room's inbox (WO-041).
    sending: Sending,
    /// The file it is reading out of the Library, by its download id
    /// (WO-041): the copy is let go when the connection ends.
    download: Option<String>,
    /// The call it has on, if it has one (WO-049).
    pub(crate) calling: Calling,
    /// Where its copy is held: the broker's own, unless a test gives one.
    holding: Option<&'static crate::file_out::Holding>,
}

impl std::fmt::Debug for Replies<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Replies")
            .field("attached", &self.attached.is_some())
            .field("sending", &self.sending)
            .finish()
    }
}

impl<'h> Replies<'h> {
    /// Routes `hub`'s replies to `bus`, once per connection.
    fn route(&mut self, hub: &'h LocalHub, bus: &Arc<Bus>) {
        if self.attached.is_some() {
            return;
        }
        let sink = hub.attach(chat_sink(Arc::clone(bus)));
        self.attached = Some((hub, sink));
    }
}

impl Replies<'_> {
    /// Where the file it reads out of the Library is held.
    fn holding(&self) -> &'static crate::file_out::Holding {
        self.holding.unwrap_or(&crate::file_out::HOLDING)
    }

    /// Holds its downloads in `holding`, a test's own.
    #[cfg(test)]
    #[allow(
        clippy::missing_const_for_fn,
        reason = "a const fn taking a value with a destructor needs Rust 1.83's const drop rules; kept plain for every toolchain"
    )]
    pub(crate) fn holding_in(mut self, holding: &'static crate::file_out::Holding) -> Self {
        self.holding = Some(holding);
        self
    }

    /// What Activity is to keep of a file this connection sent in, once
    /// it has ended (WO-041).
    pub const fn take_crossed(&mut self) -> Option<SubagentEvent> {
        self.sending.take_crossed()
    }

    /// Lets go of a file this connection was sending in, if it was: what
    /// Activity is to keep of it. Each action's ending was taken as it was
    /// answered.
    pub fn abandon(&mut self) -> Option<SubagentEvent> {
        self.sending.abandon();
        self.sending.take_crossed()
    }

    /// Keeps `event` as a file this connection sent in that ended.
    #[cfg(test)]
    pub(crate) fn cross(&mut self, event: SubagentEvent) {
        self.sending.crossed(event);
    }
}

impl Drop for Replies<'_> {
    fn drop(&mut self) {
        if let Some((hub, sink)) = self.attached.take() {
            hub.detach(sink);
        }
        if let Some(download) = self.download.take() {
            self.holding().let_go(&download);
        }
    }
}

/// The API's audit trail: one activity event per call, appended to the
/// activity log (owner-only), and so onto the stream and into the feed.
#[derive(Debug)]
pub struct Audit {
    log: PathBuf,
    connection: String,
    sequence: u64,
}

impl Audit {
    /// The trail for one connection, `connection` naming it in each event
    /// id, appending to `log`.
    #[must_use]
    pub const fn new(log: PathBuf, connection: String) -> Self {
        Self {
            log,
            connection,
            sequence: 0,
        }
    }

    /// Records one call by `caller` (or an unidentified one), and
    /// returns the event recorded.
    pub fn record(
        &mut self,
        caller: Option<&Caller>,
        request: ApiRequest,
        outcome: ApiOutcome,
    ) -> ActivityEvent {
        self.keep(SubagentEvent::ApiCall {
            caller: caller.map_or_else(
                || String::from("unidentified"),
                |caller| caller.label().to_owned(),
            ),
            capabilities: caller.map(Caller::grant_labels).unwrap_or_default(),
            request,
            outcome,
        })
    }

    /// Keeps `kind`, something this connection did, in the activity log,
    /// and returns the event kept.
    pub fn keep(&mut self, kind: SubagentEvent) -> ActivityEvent {
        self.sequence += 1;
        let event = ActivityEvent {
            event_id: format!("{}:{}", self.connection, self.sequence),
            ts: Timestamp::now().to_string(),
            run_id: String::from(API_RUN_ID),
            kind,
        };
        match serde_json::to_string(&event) {
            Ok(line) => {
                tracing::info!(target: "activity", event = %line, "API call");
                if let Err(error) = crate::audit_log::append(&self.log, &line) {
                    tracing::error!(%error, log = %self.log.display(), "cannot append an API call to the activity log");
                }
            }
            Err(error) => tracing::error!(%error, "cannot encode an API call's activity event"),
        }
        event
    }
}

/// What the owner's code answer for `session_id` comes to: taken (`given`)
/// or declined, or why not.
fn code_answer(
    session_id: &str,
    done: Result<(), hatchling_core::ui::CodeRefusal>,
    given: bool,
) -> (UiActionResult, ApiOutcome) {
    let session_id = session_id.to_owned();
    match done {
        Ok(()) if given => (UiActionResult::CodeTaken { session_id }, ApiOutcome::Served),
        Ok(()) => (
            UiActionResult::CodeDeclined { session_id },
            ApiOutcome::Served,
        ),
        Err(reason) => (
            UiActionResult::CodeRefused { session_id, reason },
            ApiOutcome::Refused,
        ),
    }
}

/// What the owner's input to `session_id` answers: done, or why not.
/// The browser's own failure is its answer, served; control that isn't
/// the owner's is refused.
fn input_answer(session_id: &str, done: Result<(), InputRefusal>) -> (UiActionResult, ApiOutcome) {
    match done {
        Ok(()) => (
            UiActionResult::InputDone {
                session_id: session_id.to_owned(),
            },
            ApiOutcome::Served,
        ),
        Err(InputRefusal::Browser(failure)) => (
            UiActionResult::InputFailed {
                session_id: session_id.to_owned(),
                failure,
            },
            ApiOutcome::Served,
        ),
        Err(InputRefusal::Control(reason)) => (
            UiActionResult::ControlRefused {
                session_id: session_id.to_owned(),
                reason,
            },
            ApiOutcome::Refused,
        ),
    }
}

/// What a control action on `session_id` answers: `handoff` started, or
/// why not.
fn control_answer(
    session_id: &str,
    handoff: Handoff,
    moved: Result<(), ControlRefusal>,
) -> (UiActionResult, ApiOutcome) {
    match moved {
        Ok(()) => (
            UiActionResult::ControlAccepted {
                session_id: session_id.to_owned(),
                handoff,
            },
            ApiOutcome::Served,
        ),
        Err(reason) => (
            UiActionResult::ControlRefused {
                session_id: session_id.to_owned(),
                reason,
            },
            ApiOutcome::Refused,
        ),
    }
}

#[cfg(test)]
#[path = "waiting_flow_tests.rs"]
mod waiting_flow;

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::sync::Mutex;

    use hatchling_core::messages::{
        FeedSpec, ScheduleRefusal, ScheduleResult, ScheduleSpec, SkillOp, SkillResult,
    };
    use hatchling_core::ui::{
        AgentState, CallRefusal, ControlRefusal, DecisionRejection, FileContent, FileFormat,
        UiEvent,
    };

    use super::*;
    use crate::api_auth::tests::{owner_config, scratch};
    use crate::config::{GoalsAction, SkillConfig};
    use hatchling_vault::MasterKey;

    /// Words written in a separate chat that was about to share, and stayed
    /// separate after all, are queued. Once it shares they aren't (WO-082).
    #[test]
    fn what_is_written_as_a_chat_stays_separate_is_queued() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let message = Message {
            sender: SenderId(String::from("api")),
            channel: ChannelId::local(),
            text: String::from("a"),
        };
        let since = hub.afresh();
        let _went = hub.start_afresh();
        let shares = inject_apart(&hub, &message, since, || None);
        assert_eq!((shares, hub.waiting().len()), (None, 0));
        let stays = inject_apart(&hub, &message, since, || Some(hub.afresh()));
        assert_eq!(stays, Some(IngressEvent::Queued));
        assert_eq!(hub.waiting().len(), 1, "queued once");
    }

    fn goals(action: &str) -> ScheduleGrant {
        ScheduleGrant::Goals {
            action: action.to_owned(),
        }
    }

    fn local_send() -> ScheduleGrant {
        ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }
    }

    /// A caller holding `grants`.
    fn caller(grants: &[ScheduleGrant]) -> Caller {
        Caller::new(String::from("uid 1000"), grants.iter().cloned().collect())
    }

    fn create(grants: Vec<ScheduleGrant>) -> UiAction {
        UiAction::ManageSchedule {
            op: ScheduleOp::Create {
                when: ScheduleSpec::Cron {
                    expr: String::from("0 8 * * *"),
                    tz: String::from("UTC"),
                },
                task: String::from("Summarize my day."),
                grants,
                channel: String::from("local"),
            },
        }
    }

    fn feed() -> ScheduleOp {
        ScheduleOp::CreateFeed {
            when: ScheduleSpec::Cron {
                expr: String::from("0 8 * * *"),
                tz: String::from("UTC"),
            },
            channel: String::from("local"),
            feed: FeedSpec {
                goals: Some(String::from("open")),
                tracking: false,
                tracking_source: None,
                memory_tags: Vec::new(),
                lookback_hours: 24,
                max_items: 20,
            },
        }
    }

    fn send(text: &str) -> UiAction {
        UiAction::SendMessage {
            chat_id: String::from(LOCAL_CHAT),
            text: text.to_owned(),
            memory: None,
        }
    }

    fn chats(bus: &Bus) -> Vec<(ChatAuthor, String)> {
        bus.after(None)
            .into_iter()
            .filter_map(|event: UiEvent| {
                if let UiEventBody::ChatMessage(chat) = event.body {
                    Some((chat.author, chat.text))
                } else {
                    None
                }
            })
            .collect()
    }

    fn statuses(bus: &Bus) -> Vec<(AgentState, String)> {
        bus.after(None)
            .into_iter()
            .filter_map(|event: UiEvent| {
                if let UiEventBody::AgentStatus { state, detail, .. } = event.body {
                    Some((state, detail))
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn a_status_shows_the_first_line_cut_on_a_character() {
        assert_eq!(status_detail("What is on today?"), "What is on today?");
        assert_eq!(status_detail("  padded  "), "padded");
        assert_eq!(
            status_detail("Plan the week.\nThen book it."),
            "Plan the week.\u{2026}"
        );
        assert_eq!(status_detail("trailing line\n"), "trailing line");
        assert_eq!(status_detail(""), "");
        let exact = "a".repeat(STATUS_DETAIL_CHARS);
        assert_eq!(status_detail(&exact), exact);
        // Two-byte characters past the limit are cut whole, not mid-byte.
        let long = "\u{e9}".repeat(STATUS_DETAIL_CHARS + 1);
        let shown = status_detail(&long);
        assert_eq!(shown.chars().count(), STATUS_DETAIL_CHARS + 1);
        assert_eq!(
            shown,
            format!("{}\u{2026}", "\u{e9}".repeat(STATUS_DETAIL_CHARS))
        );
    }

    #[test]
    fn a_schedule_needs_the_grants_it_runs_with_and_a_cancel_the_owners() {
        let owner = BTreeSet::from([goals("query-goals"), local_send()]);
        let UiAction::ManageSchedule { op } = create(vec![goals("query-goals")]) else {
            return;
        };
        assert_eq!(
            schedule_needs(&op, &owner),
            BTreeSet::from([goals("query-goals")])
        );
        assert_eq!(
            schedule_needs(&feed(), &owner),
            BTreeSet::from([goals("query-goals"), local_send()]),
            "a feed's derived grants and its delivery"
        );
        let broken = ScheduleOp::CreateFeed {
            when: ScheduleSpec::Once {
                at: String::from("2026-10-08T09:00:00Z"),
                tz: String::new(),
            },
            channel: String::from("local"),
            feed: FeedSpec {
                goals: None,
                tracking: false,
                tracking_source: None,
                memory_tags: Vec::new(),
                lookback_hours: 24,
                max_items: 20,
            },
        };
        assert_eq!(
            schedule_needs(&broken, &owner),
            BTreeSet::from([local_send()]),
            "an unreadable feed still needs its delivery; the handler refuses it"
        );
        assert_eq!(
            schedule_needs(
                &ScheduleOp::Cancel {
                    id: String::from("s")
                },
                &owner
            ),
            owner
        );
        let followup = ScheduleOp::Followup {
            task: String::from("t"),
            delay_secs: 60,
            grants: Vec::new(),
        };
        assert_eq!(schedule_needs(&followup, &owner), owner);
        assert_eq!(
            schedule_needs(&ScheduleOp::List { after: None }, &owner),
            owner,
            "a list is filtered by the caller's grants before it gets here"
        );
    }

    /// The ids a schedule list shows.
    fn listed(result: &ScheduleResult) -> Vec<String> {
        if let ScheduleResult::Listed { schedules, .. } = result {
            schedules.iter().map(|shown| shown.id.clone()).collect()
        } else {
            vec![format!("not listed: {result:?}")]
        }
    }

    #[test]
    fn a_schedule_the_api_makes_is_the_owners_and_a_cell_can_neither_see_nor_cancel_it() {
        let dir = scratch("creator");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&ops.owner_grants().into_iter().collect::<Vec<_>>());
        let created = |result: ScheduleResult| {
            if let ScheduleResult::Created { id } = result {
                id
            } else {
                format!("not created: {result:?}")
            }
        };
        let owners = match ops.handle(&owner, &create(vec![local_send()]), &mut Replies::default())
        {
            (UiActionResult::Schedule { outcome }, ApiOutcome::Served) => created(outcome),
            other => format!("not served: {other:?}"),
        };
        let UiAction::ManageSchedule { op: create_op } = create(vec![local_send()]) else {
            return;
        };
        let now = Timestamp::now();
        let agent = |op: &ScheduleOp| handle_schedule_op(&config, &key, op, now, Creator::Agent);
        let agents = created(agent(&create_op));
        let list = ScheduleOp::List { after: None };
        // The cell sees its own; the owner sees both.
        assert_eq!(listed(&agent(&list)), std::slice::from_ref(&agents));
        let mut both = vec![owners.clone(), agents.clone()];
        both.sort();
        assert_eq!(
            listed(&handle_schedule_op(
                &config,
                &key,
                &list,
                now,
                Creator::Owner
            )),
            both
        );
        // The cell's cancel of the owner's is answered as for no such id,
        // and the schedule stays.
        let cancel = |id: &str| ScheduleOp::Cancel { id: id.to_owned() };
        assert_eq!(agent(&cancel(&owners)), ScheduleResult::NotFound);
        assert_eq!(agent(&cancel("sch-none")), ScheduleResult::NotFound);
        assert_eq!(
            listed(&handle_schedule_op(
                &config,
                &key,
                &list,
                now,
                Creator::Owner
            )),
            both
        );
        // Each cancels its own; the owner may cancel the agent's.
        assert_eq!(agent(&cancel(&agents)), ScheduleResult::Cancelled);
        let again = created(agent(&create_op));
        assert_eq!(
            handle_schedule_op(&config, &key, &cancel(&again), now, Creator::Owner),
            ScheduleResult::Cancelled
        );
        let by_api = UiAction::ManageSchedule {
            op: cancel(&owners),
        };
        assert_eq!(
            ops.handle(&owner, &by_api, &mut Replies::default()),
            (
                UiActionResult::Schedule {
                    outcome: ScheduleResult::Cancelled
                },
                ApiOutcome::Served
            )
        );
        assert_eq!(listed(&agent(&list)), Vec::<String>::new());
    }

    #[test]
    fn a_caller_with_no_grants_is_refused_everything_even_when_the_owner_holds_none() {
        let dir = scratch("none");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = Vec::new();
        config.channels = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        assert!(ops.owner_grants().is_empty(), "{:?}", ops.owner_grants());
        let not_granted = (
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            ApiOutcome::Refused,
        );
        let skill = UiAction::InvokeSkill {
            op: SkillOp::Invoke {
                skill: String::from("notes@1.0.0"),
                capability: "read".parse().unwrap(),
                input: String::new(),
            },
        };
        let cancel = UiAction::ManageSchedule {
            op: ScheduleOp::Cancel {
                id: String::from("sch-1"),
            },
        };
        for action in [send("hi"), skill, cancel, create(Vec::new())] {
            assert_eq!(
                ops.handle(&caller(&[]), &action, &mut Replies::default()),
                not_granted,
                "{action:?}"
            );
        }
        assert_eq!(ops.shown(&caller(&[])), Shown::Activity);
    }

    #[test]
    fn a_message_of_exactly_the_ingress_bound_passes_the_length_check() {
        let dir = scratch("bound");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&ops.owner_grants().into_iter().collect::<Vec<_>>());
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let at = "x".repeat(MAX_INGRESS_TEXT_BYTES);
        // No hub here: a message the length check passes ends at
        // "unavailable"; one byte more is a bad request.
        assert_eq!(
            ops.handle(&owner, &send(&at), &mut Replies::default()),
            refused(ActionRefusal::Unavailable)
        );
        assert_eq!(
            ops.handle(&owner, &send(&format!("{at}x")), &mut Replies::default()),
            refused(ActionRefusal::BadRequest)
        );
    }

    /// A schedule made while a vault grant could be given still runs, so it
    /// stays on its owner's list (#1282), without the grant no run gets. The
    /// grants it does use still decide who sees it.
    #[test]
    fn a_schedule_with_a_retired_grant_stays_on_the_list_without_it() {
        let dir = scratch("list-retired");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let used = [goals("query-goals"), local_send()];
        let mut before = used.to_vec();
        before.push(ScheduleGrant::Vault {
            action: String::from("store"),
            name: String::from("x"),
        });
        // Stored as it was made: no one can make one now.
        let made = hatchling_scheduler::Schedule {
            id: String::from("sch-retired"),
            when: ScheduleSpec::Cron {
                expr: String::from("0 8 * * *"),
                tz: String::from("UTC"),
            },
            task: String::from("t"),
            grants: before,
            channel: String::from("local"),
            next_due: 42,
            depth: 0,
            space: None,
            feed: None,
            creator: Creator::Owner,
            task_shown: false,
            from_outside: false,
            keeps_running: false,
            asked_by: None,
            asked_in: None,
            script: None,
            ledger: hatchling_scheduler::Ledger::default(),
        };
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, &key);
        assert!(store.insert(&made).unwrap());
        let list = UiAction::ManageSchedule {
            op: ScheduleOp::List { after: None },
        };
        let shown = |grants: &[ScheduleGrant]| {
            let listed = ops
                .handle(&caller(grants), &list, &mut Replies::default())
                .0;
            let UiActionResult::Schedule {
                outcome: ScheduleResult::Listed { schedules, .. },
            } = listed
            else {
                unreachable!("the schedules aren't listed");
            };
            let grants = schedules.into_iter().map(|shown| shown.grants);
            grants.collect::<Vec<_>>()
        };
        assert_eq!(shown(&used), [used.to_vec()]);
        assert_eq!(shown(&[local_send()]), Vec::<Vec<ScheduleGrant>>::new());
    }

    /// A schedule with a grant the owner's app lacks, as one the operator
    /// took back, is listed while it's on hold, without that grant and
    /// saying how many are left out: the owner was told it waits, and has to
    /// find it. One that isn't on hold stays off the list, as do both for a
    /// caller with less than the owner, and for a cell (#1293).
    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one store, and what each caller is told of it"
    )]
    fn a_schedule_on_hold_is_listed_without_the_grants_the_app_lacks() {
        let dir = scratch("list-held");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let store = crate::SealedScheduleStore::new(&config.scheduler.root, &key);
        let vault = ScheduleGrant::Vault {
            action: String::from("store"),
            name: String::from("x"),
        };
        let short = vec![
            goals("query-goals"),
            goals("goal-create"),
            vault,
            ScheduleGrant::Egress {
                destination: String::from("a.example:443"),
            },
            local_send(),
        ];
        for (id, grants, held) in [
            ("sch-free", short.clone(), false),
            ("sch-held", short, true),
            ("sch-whole", vec![local_send()], true),
        ] {
            let ledger = hatchling_scheduler::Ledger {
                occurrence: held.then_some(hatchling_scheduler::Occurrence {
                    due: 7,
                    missed: false,
                    state: hatchling_scheduler::OccurrenceState::Unknown { started: true },
                }),
                ..hatchling_scheduler::Ledger::default()
            };
            let made = hatchling_scheduler::Schedule {
                id: String::from(id),
                when: ScheduleSpec::Cron {
                    expr: String::from("0 8 * * *"),
                    tz: String::from("UTC"),
                },
                task: String::from("t"),
                grants,
                channel: String::from("local"),
                next_due: 42,
                depth: 0,
                space: None,
                feed: None,
                creator: Creator::Agent,
                task_shown: false,
                from_outside: false,
                keeps_running: false,
                asked_by: None,
                asked_in: None,
                script: None,
                ledger,
            };
            assert!(store.insert(&made).unwrap());
        }
        let op = ScheduleOp::List { after: None };
        let list = UiAction::ManageSchedule { op: op.clone() };
        let shown = |grants: &[ScheduleGrant]| {
            let listed = ops
                .handle(&caller(grants), &list, &mut Replies::default())
                .0;
            let UiActionResult::Schedule {
                outcome: ScheduleResult::Listed { schedules, .. },
            } = listed
            else {
                unreachable!("not listed");
            };
            schedules
        };
        let owner = [goals("query-goals"), local_send()];
        let given = shown(&owner);
        let said: Vec<_> = given
            .iter()
            .map(|one| (one.id.as_str(), one.grants_not_shown, one.held.is_some()))
            .collect();
        assert_eq!(said, [("sch-held", 2, true), ("sch-whole", 0, true)]);
        assert_eq!(given.first().unwrap().grants, owner);
        let wire = serde_json::to_string(&given).unwrap();
        assert!(!wire.contains("a.example") && !wire.contains("goal-create"));

        let narrow: Vec<_> = shown(&[local_send()])
            .into_iter()
            .map(|one| (one.id, one.grants_not_shown))
            .collect();
        assert_eq!(narrow, [(String::from("sch-whole"), 0)]);
        assert_eq!(
            listed(&handle_schedule_op(
                &config,
                &key,
                &op,
                Timestamp::now(),
                Creator::Agent
            )),
            ["sch-whole"]
        );

        // The hooks on hold are the owner's to list, and no narrower
        // caller's.
        let hooks = UiAction::ManageSchedule {
            op: ScheduleOp::ListHeldHooks { after: None },
        };
        let ask = |grants: &[ScheduleGrant]| {
            ops.handle(&caller(grants), &hooks, &mut Replies::default())
                .0
        };
        assert_eq!(
            ask(&owner),
            UiActionResult::Schedule {
                outcome: ScheduleResult::HeldHooks {
                    hooks: Vec::new(),
                    next: None,
                },
            }
        );
        assert_eq!(
            ask(&[local_send()]),
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            }
        );
    }

    #[test]
    fn a_list_shows_only_what_the_callers_grants_cover() {
        let dir = scratch("list");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals, GoalsAction::GoalCreate];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let all = [goals("query-goals"), goals("goal-create"), local_send()];
        let owner = caller(&all);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let id = |grants: Vec<ScheduleGrant>| match ops.handle(
            &owner,
            &create(grants),
            &mut Replies::default(),
        ) {
            (
                UiActionResult::Schedule {
                    outcome: ScheduleResult::Created { id },
                },
                ApiOutcome::Served,
            ) => id,
            other => format!("not created: {other:?}"),
        };
        let readable = id(vec![goals("query-goals"), local_send()]);
        let writing = id(vec![goals("goal-create"), local_send()]);
        let list = UiAction::ManageSchedule {
            op: ScheduleOp::List { after: None },
        };
        let ids = |caller: &Caller| match ops.handle(caller, &list, &mut Replies::default()) {
            (
                UiActionResult::Schedule {
                    outcome: ScheduleResult::Listed { schedules, next },
                },
                ApiOutcome::Served,
            ) => {
                assert_eq!(next, None);
                schedules
                    .into_iter()
                    .map(|shown| shown.id)
                    .collect::<Vec<_>>()
            }
            other => vec![format!("not listed: {other:?}")],
        };
        let mut both = vec![readable.clone(), writing];
        both.sort();
        assert_eq!(ids(&owner), both);
        assert_eq!(ids(&narrow), [readable], "only what its grants cover");
        assert_eq!(
            ops.handle(&caller(&[]), &list, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused
            ),
            "no grant, nothing to list"
        );
    }

    #[test]
    fn only_the_owner_stops_a_browser_and_only_one_that_runs() {
        let dir = scratch("stop-browser");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals, GoalsAction::GoalCreate];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let sites = crate::browser_proxy::Sites::default();
        sites.grant("a.example:443");
        let board = crate::browser_board::board(&config);
        let stopped = board.begin(
            "browser-api",
            sites.clone(),
            crate::browser_ops::Driven::default(),
        );
        let stop = |id: &str| UiAction::StopBrowser {
            session_id: id.to_owned(),
        };
        assert_eq!(
            ops.handle(&narrow, &stop("browser-api"), &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            ),
            "only the owner"
        );
        assert!(!stopped.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            ops.handle(&owner, &stop("browser-api"), &mut replies),
            (
                UiActionResult::BrowserStopped {
                    session_id: String::from("browser-api"),
                },
                ApiOutcome::Served,
            )
        );
        assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!sites.holds("a.example:443"), "sealed");
        for (id, reason) in [
            ("browser-api", ControlRefusal::Finished),
            ("browser-none", ControlRefusal::UnknownSession),
        ] {
            assert_eq!(
                ops.handle(&owner, &stop(id), &mut replies),
                (
                    UiActionResult::ControlRefused {
                        session_id: id.to_owned(),
                        reason,
                    },
                    ApiOutcome::Refused,
                )
            );
        }
        board.end("browser-api");
        // The owner's stop itself, for a browser that has ended.
        assert_eq!(
            ops.stop_browser("browser-api"),
            (
                UiActionResult::ControlRefused {
                    session_id: String::from("browser-api"),
                    reason: ControlRefusal::UnknownSession,
                },
                ApiOutcome::Refused,
            )
        );
    }

    #[test]
    fn only_the_owner_takes_a_browser_and_hands_it_back_from_the_latest_frame() {
        let dir = scratch("take-browser");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals, GoalsAction::GoalCreate];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let board = crate::browser_board::board(&config);
        let _stopped = board.begin(
            "browser-ctl",
            crate::browser_proxy::Sites::default(),
            crate::browser_ops::Driven::default(),
        );
        let take = UiAction::TakeControl {
            session_id: String::from("browser-ctl"),
        };
        let give = |frame_sequence| UiAction::ReturnControl {
            session_id: String::from("browser-ctl"),
            frame_sequence,
        };
        let not_granted = (
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            ApiOutcome::Refused,
        );
        assert_eq!(ops.handle(&narrow, &take, &mut replies), not_granted);
        assert_eq!(ops.handle(&narrow, &give(0), &mut replies), not_granted);
        let accepted = |handoff| {
            (
                UiActionResult::ControlAccepted {
                    session_id: String::from("browser-ctl"),
                    handoff,
                },
                ApiOutcome::Served,
            )
        };
        let refused = |reason| {
            (
                UiActionResult::ControlRefused {
                    session_id: String::from("browser-ctl"),
                    reason,
                },
                ApiOutcome::Refused,
            )
        };
        assert_eq!(
            ops.handle(&owner, &take, &mut replies),
            accepted(Handoff::Takeover)
        );
        assert_eq!(
            ops.handle(&owner, &take, &mut replies),
            refused(ControlRefusal::NotAllowed)
        );
        assert_eq!(
            ops.handle(&owner, &give(5), &mut replies),
            refused(ControlRefusal::StaleFrame)
        );
        assert_eq!(
            ops.handle(&owner, &give(0), &mut replies),
            accepted(Handoff::HandBack)
        );
        board.end("browser-ctl");
        assert_eq!(
            ops.handle(&owner, &take, &mut replies),
            refused(ControlRefusal::UnknownSession)
        );
    }

    /// A browser whose jar is `jar`, a cookie a page; it answers anything
    /// else closed.
    struct Jarred(Arc<Mutex<Vec<hatchling_core::browser::Cookie>>>);

    impl crate::browser_ops::Browser for Jarred {
        fn command(
            &mut self,
            command: &hatchling_core::browser::BrowserCommand,
        ) -> Result<hatchling_core::browser::BrowserReply, String> {
            let jar = self.0.lock().unwrap();
            Ok(
                if let hatchling_core::browser::BrowserCommand::Cookies { from } = command {
                    let at = usize::try_from(*from).unwrap();
                    hatchling_core::browser::BrowserReply::Cookies {
                        cookies: jar.get(at).cloned().into_iter().collect(),
                        next: (at + 1 < jar.len()).then_some(from + 1),
                    }
                } else {
                    hatchling_core::browser::BrowserReply::Closed
                },
            )
        }

        fn ran_out_of_memory(&self) -> bool {
            false
        }

        fn finish(self: Box<Self>) {}
    }

    fn cookie(domain: &str, name: &str) -> hatchling_core::browser::Cookie {
        hatchling_core::browser::Cookie {
            name: name.to_owned(),
            value: format!("{name}-value"),
            domain: domain.to_owned(),
            path: String::from("/"),
            expires: None,
            secure: true,
            http_only: true,
            same_site: None,
        }
    }

    /// The API's answer to a caller not granted what they asked.
    const fn not_granted() -> (UiActionResult, ApiOutcome) {
        (
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            ApiOutcome::Refused,
        )
    }

    /// A config keeping signed-in profiles in `dir`, and one keeping none.
    fn profile_configs(dir: &crate::api_auth::tests::Scratch) -> (Config, Config) {
        let mut off = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        off.goals.grants = vec![GoalsAction::QueryGoals, GoalsAction::GoalCreate];
        let mut config = off.clone();
        config.web.profiles = dir.0.join("profiles");
        (config, off)
    }

    #[test]
    fn only_the_owner_keeps_a_sign_in_and_only_while_they_drive() {
        let dir = scratch("keep-signed-in");
        let (config, _) = profile_configs(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let board = crate::browser_board::board(&config);
        let jar = Arc::new(Mutex::new(vec![cookie("a.example", "sid")]));
        let sites = crate::browser_proxy::Sites::default();
        sites.grant("idp.example:443");
        let driven: crate::browser_ops::Driven =
            Arc::new(Mutex::new(Some(Box::new(Jarred(Arc::clone(&jar))))));
        let _stopped = board.begin("browser-keep", sites, driven);
        let keep = UiAction::KeepSignedIn {
            session_id: String::from("browser-keep"),
        };
        assert_eq!(ops.handle(&narrow, &keep, &mut replies), not_granted());
        let refused = |reason| {
            (
                UiActionResult::ControlRefused {
                    session_id: String::from("browser-keep"),
                    reason,
                },
                ApiOutcome::Refused,
            )
        };
        board.visiting("browser-keep", "a.example:443");
        assert_eq!(
            ops.keep_signed_in("browser-keep"),
            refused(ControlRefusal::NotAllowed),
            "the agent drives"
        );
        assert_eq!(board.take("browser-keep"), Ok(()));
        let kept = ops.handle(&owner, &keep, &mut replies);
        let profile =
            if let (UiActionResult::SignedInKept { profile, .. }, ApiOutcome::Served) = &kept {
                Some(profile.clone())
            } else {
                None
            };
        assert!(profile.is_some(), "{kept:?}");
        let profile = profile.unwrap();
        assert_eq!(profile.sites, ["a.example:443", "idp.example:443"]);
        assert!(profile.signed_in);
        let profiles = crate::browser_profiles::Profiles::of(&config, &key).unwrap();
        assert_eq!(
            profiles.jar(&profile.profile_id),
            Ok(vec![cookie("a.example", "sid")])
        );
        // The owner signs in further, and hands back: kept as handed back.
        jar.lock()
            .unwrap()
            .extend([cookie("idp.example", "token"), cookie("b.example", "track")]);
        let give = UiAction::ReturnControl {
            session_id: String::from("browser-keep"),
            frame_sequence: 0,
        };
        assert_eq!(
            ops.handle(&owner, &give, &mut replies),
            (
                UiActionResult::ControlAccepted {
                    session_id: String::from("browser-keep"),
                    handoff: Handoff::HandBack,
                },
                ApiOutcome::Served,
            )
        );
        assert_eq!(
            profiles.jar(&profile.profile_id),
            Ok(vec![
                cookie("a.example", "sid"),
                cookie("idp.example", "token")
            ])
        );
        // Kept again directly, from the browser as it is now.
        jar.lock().unwrap().push(cookie("a.example", "late"));
        ops.keep_session("browser-keep");
        ops.keep_session("browser-none");
        assert_eq!(
            profiles.jar(&profile.profile_id).map(|jar| jar.len()),
            Ok(3)
        );
        // Signed out while the browser runs: handing it back keeps nothing.
        assert_eq!(profiles.sign_out(&profile.profile_id), Ok(true));
        ops.keep_session("browser-keep");
        assert_eq!(
            profiles.jar(&profile.profile_id),
            Ok(Vec::new()),
            "its session kept again after the sign-out"
        );
        board.end("browser-keep");
    }

    /// An owner's input to a browser of which they blocked a site since is
    /// refused as that, and closes it, once what they signed in to on it is
    /// kept: none of the blocked site's.
    #[test]
    fn an_input_to_a_browser_a_block_reached_closes_it_and_keeps_the_sign_in() {
        let dir = scratch("input-blocked");
        let (mut config, _) = profile_configs(&dir);
        config.web.grants = dir.0.join("sites");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let mut replies = Replies::default();
        let profiles = crate::browser_profiles::Profiles::of(&config, &key).unwrap();
        let sites = [
            String::from("a.example:443"),
            String::from("idp.example:443"),
        ];
        let profile = profiles.keep(&sites, 1).unwrap();
        let board = crate::browser_board::board(&config);
        let reached = crate::browser_proxy::Sites::under(crate::site_blocks::of(&config));
        assert_eq!(crate::site_blocks::look(&config, &key, "a.example"), None);
        for site in &sites {
            reached.grant(site);
        }
        let reach = crate::grant_reach::join(&config).unwrap();
        reach.watch(reached.clone(), BTreeSet::new());
        let jar = vec![cookie("a.example", "sid"), cookie("idp.example", "token")];
        let driven: crate::browser_ops::Driven = Arc::new(Mutex::new(Some(Box::new(Jarred(
            Arc::new(Mutex::new(jar)),
        )))));
        let _stopped = board.begin("browser-blocked", reached, Arc::clone(&driven));
        board.profiled("browser-blocked", &profile.id, 0);
        assert_eq!(board.take("browser-blocked"), Ok(()));
        crate::site_blocks::tests::blocks(&config, &key, "https://idp.example");
        let input = UiAction::BrowserInput {
            session_id: String::from("browser-blocked"),
            input: hatchling_core::browser::OwnerInput::Scroll { down: true },
        };
        assert_eq!(
            ops.handle(&owner, &input, &mut replies),
            (
                UiActionResult::ControlRefused {
                    session_id: String::from("browser-blocked"),
                    reason: ControlRefusal::SiteBlocked,
                },
                ApiOutcome::Refused,
            )
        );
        assert!(driven.lock().unwrap().is_none(), "closed");
        assert_eq!(
            profiles.jar(&profile.id),
            Ok(vec![cookie("a.example", "sid")])
        );
        board.end("browser-blocked");
    }

    #[test]
    fn the_owner_lists_and_deletes_profiles_and_a_gone_browser_keeps_none() {
        let dir = scratch("list-profiles");
        let (config, off) = profile_configs(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let ops_off = Ops::new(&off, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let board = crate::browser_board::board(&config);
        let profiles = crate::browser_profiles::Profiles::of(&config, &key).unwrap();
        let profile = profiles.keep(&[String::from("a.example:443")], 1).unwrap();
        profiles
            .keep_jar(&profile.id, vec![cookie("a.example", "sid")], 1, 0)
            .unwrap();
        // A browser that's gone can't be kept.
        let _gone = board.begin(
            "browser-gone",
            crate::browser_proxy::Sites::default(),
            crate::browser_ops::Driven::default(),
        );
        assert_eq!(board.take("browser-gone"), Ok(()));
        board.visiting("browser-gone", "c.example:443");
        let keep = UiAction::KeepSignedIn {
            session_id: String::from("browser-gone"),
        };
        assert_eq!(
            ops_off.handle(&owner, &keep, &mut replies),
            (
                UiActionResult::Profiles {
                    outcome: ProfileResult::Off
                },
                ApiOutcome::Refused,
            )
        );
        assert_eq!(
            ops.handle(&owner, &keep, &mut replies),
            (
                UiActionResult::Profiles {
                    outcome: ProfileResult::Failed
                },
                ApiOutcome::Refused,
            )
        );
        assert_eq!(
            profiles.list().map(|listed| listed.len()),
            Ok(1),
            "none kept"
        );
        board.end("browser-gone");
        // The owner's list, and theirs alone.
        let list = UiAction::ManageProfiles {
            op: ProfileOp::List,
        };
        assert_eq!(ops.handle(&narrow, &list, &mut replies), not_granted());
        let listed = ops.handle(&owner, &list, &mut replies);
        let ids = if let (
            UiActionResult::Profiles {
                outcome: ProfileResult::Listed { profiles },
            },
            ApiOutcome::Served,
        ) = &listed
        {
            profiles
                .iter()
                .map(|shown| (shown.profile_id.clone(), shown.signed_in))
                .collect()
        } else {
            Vec::new()
        };
        assert_eq!(ids, [(profile.id.clone(), true)], "{listed:?}");
        assert_eq!(
            ops.owned(
                true,
                Owned::Profiles(&ProfileOp::Delete {
                    profile_id: profile.id
                })
            ),
            (
                UiActionResult::Profiles {
                    outcome: ProfileResult::Deleted
                },
                ApiOutcome::Served,
            )
        );
        assert_eq!(
            ops_off.handle(&owner, &list, &mut replies),
            (
                UiActionResult::Profiles {
                    outcome: ProfileResult::Off
                },
                ApiOutcome::Served,
            )
        );
    }

    #[test]
    fn only_the_owner_manages_the_sign_ins_and_none_is_kept_without_a_store() {
        let dir = scratch("manage-credentials");
        let (mut config, off) = profile_configs(&dir);
        config.web.credentials = dir.0.join("credentials");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let ops_off = Ops::new(&off, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let list = UiAction::ManageSignIns { op: SignInOp::List };
        assert_eq!(ops.handle(&narrow, &list, &mut replies), not_granted());
        let listed = |outcome| (UiActionResult::SignIns { outcome }, ApiOutcome::Served);
        assert_eq!(
            ops.handle(&owner, &list, &mut replies),
            listed(hatchling_core::ui::SignInResult::Listed {
                sign_ins: Vec::new()
            })
        );
        assert_eq!(
            ops_off.handle(&owner, &list, &mut replies),
            listed(hatchling_core::ui::SignInResult::Off)
        );
    }

    #[test]
    fn only_the_owner_gives_or_declines_a_code_and_only_one_that_waits() {
        let dir = scratch("give-code");
        let (config, _) = profile_configs(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let board = crate::browser_board::board(&config);
        let _stopped = board.begin(
            "browser-code",
            crate::browser_proxy::Sites::default(),
            crate::browser_ops::Driven::default(),
        );
        let request = board
            .ask_code("browser-code", 2, "https://a.example")
            .unwrap();
        let give = |request_id: &str, code: &str| UiAction::GiveCode {
            session_id: String::from("browser-code"),
            request_id: request_id.to_owned(),
            code: hatchling_core::ui::Concealed::new(code.to_owned()),
        };
        assert_eq!(
            ops.handle(&narrow, &give(&request, "481516"), &mut replies),
            not_granted()
        );
        assert_eq!(
            ops.handle(&owner, &give("code-other", "481516"), &mut replies),
            (
                UiActionResult::CodeRefused {
                    session_id: String::from("browser-code"),
                    reason: hatchling_core::ui::CodeRefusal::NoRequest,
                },
                ApiOutcome::Refused,
            )
        );
        assert_eq!(
            ops.handle(&owner, &give(&request, "481516"), &mut replies),
            (
                UiActionResult::CodeTaken {
                    session_id: String::from("browser-code"),
                },
                ApiOutcome::Served,
            )
        );
        let next = board
            .ask_code("browser-code", 2, "https://a.example")
            .unwrap();
        let decline = UiAction::DeclineCode {
            session_id: String::from("browser-code"),
            request_id: next,
        };
        assert_eq!(ops.handle(&narrow, &decline, &mut replies), not_granted());
        assert_eq!(
            ops.handle(&owner, &decline, &mut replies),
            (
                UiActionResult::CodeDeclined {
                    session_id: String::from("browser-code"),
                },
                ApiOutcome::Served,
            )
        );
        board.end("browser-code");
        // Only a code's answer is one.
        assert_eq!(
            ops.code(
                true,
                &UiAction::StopBrowser {
                    session_id: String::from("browser-code")
                }
            ),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::Unavailable,
                },
                ApiOutcome::Refused,
            )
        );
        // The answer itself: taken, declined, or why not.
        assert_eq!(
            code_answer(
                "browser-x",
                Err(hatchling_core::ui::CodeRefusal::Empty),
                true
            ),
            (
                UiActionResult::CodeRefused {
                    session_id: String::from("browser-x"),
                    reason: hatchling_core::ui::CodeRefusal::Empty,
                },
                ApiOutcome::Refused,
            )
        );
        assert_eq!(
            code_answer("browser-x", Ok(()), false),
            (
                UiActionResult::CodeDeclined {
                    session_id: String::from("browser-x"),
                },
                ApiOutcome::Served,
            )
        );
    }

    #[test]
    fn only_the_owner_gives_a_browser_input_and_only_while_they_drive() {
        let dir = scratch("input-browser");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals, GoalsAction::GoalCreate];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&[goals("query-goals"), goals("goal-create"), local_send()]);
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let mut replies = Replies::default();
        let board = crate::browser_board::board(&config);
        let _stopped = board.begin(
            "browser-in",
            crate::browser_proxy::Sites::default(),
            crate::browser_ops::Driven::default(),
        );
        let input = UiAction::BrowserInput {
            session_id: String::from("browser-in"),
            input: hatchling_core::browser::OwnerInput::Scroll { down: true },
        };
        assert_eq!(
            ops.handle(&narrow, &input, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted,
                },
                ApiOutcome::Refused,
            )
        );
        assert_eq!(
            ops.handle(&owner, &input, &mut replies),
            (
                UiActionResult::ControlRefused {
                    session_id: String::from("browser-in"),
                    reason: ControlRefusal::NotAllowed,
                },
                ApiOutcome::Refused,
            ),
            "the agent drives"
        );
        assert_eq!(board.take("browser-in"), Ok(()));
        assert_eq!(
            ops.handle(&owner, &input, &mut replies),
            (
                UiActionResult::InputFailed {
                    session_id: String::from("browser-in"),
                    failure: hatchling_core::browser::BrowserFailure::BrowserGone,
                },
                ApiOutcome::Served,
            ),
            "no browser running in it"
        );
        board.end("browser-in");
    }

    #[test]
    fn an_input_answer_is_done_the_browsers_failure_or_a_control_refusal() {
        let id = String::from("browser-x");
        assert_eq!(
            input_answer(&id, Ok(())),
            (
                UiActionResult::InputDone {
                    session_id: id.clone(),
                },
                ApiOutcome::Served,
            )
        );
        assert_eq!(
            input_answer(
                &id,
                Err(InputRefusal::Browser(
                    hatchling_core::browser::BrowserFailure::Timeout
                ))
            ),
            (
                UiActionResult::InputFailed {
                    session_id: id.clone(),
                    failure: hatchling_core::browser::BrowserFailure::Timeout,
                },
                ApiOutcome::Served,
            )
        );
        assert_eq!(
            input_answer(&id, Err(InputRefusal::Control(ControlRefusal::Switching))),
            (
                UiActionResult::ControlRefused {
                    session_id: id.clone(),
                    reason: ControlRefusal::Switching,
                },
                ApiOutcome::Refused,
            )
        );
    }

    #[test]
    fn a_control_answer_is_the_handoff_started_or_why_not() {
        assert_eq!(
            control_answer("browser-x", Handoff::Takeover, Ok(())),
            (
                UiActionResult::ControlAccepted {
                    session_id: String::from("browser-x"),
                    handoff: Handoff::Takeover,
                },
                ApiOutcome::Served,
            )
        );
        assert_eq!(
            control_answer(
                "browser-x",
                Handoff::HandBack,
                Err(ControlRefusal::StaleFrame)
            ),
            (
                UiActionResult::ControlRefused {
                    session_id: String::from("browser-x"),
                    reason: ControlRefusal::StaleFrame,
                },
                ApiOutcome::Refused,
            )
        );
    }

    #[test]
    fn each_action_runs_only_within_the_callers_grants() {
        let dir = scratch("grants");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals, GoalsAction::GoalCreate];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let all = [goals("query-goals"), goals("goal-create"), local_send()];
        assert_eq!(ops.owner_grants(), BTreeSet::from(all.clone()));
        let shown = format!("{ops:?}");
        assert!(shown.contains("hub: false"));
        let narrow = caller(&[goals("query-goals"), local_send()]);
        let owner = caller(&all);
        let mut replies = Replies::default();
        let not_granted = (
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            ApiOutcome::Refused,
        );
        // The confused deputy: the agent and skills act with everything.
        assert_eq!(ops.handle(&narrow, &send("hi"), &mut replies), not_granted);
        let skill = UiAction::InvokeSkill {
            op: SkillOp::Invoke {
                skill: String::from("notes@1.0.0"),
                capability: "read".parse().unwrap(),
                input: String::new(),
            },
        };
        assert_eq!(ops.handle(&narrow, &skill, &mut replies), not_granted);
        assert_eq!(
            ops.handle(&owner, &skill, &mut replies),
            (
                UiActionResult::Skill {
                    outcome: SkillResult::UnknownSkill
                },
                ApiOutcome::Served
            )
        );
        // Schedules: exactly the grants they run with.
        assert_eq!(
            ops.handle(
                &narrow,
                &create(vec![goals("goal-create"), local_send()]),
                &mut replies
            ),
            not_granted
        );
        let (made, outcome) = ops.handle(
            &narrow,
            &create(vec![goals("query-goals"), local_send()]),
            &mut replies,
        );
        assert_eq!(outcome, ApiOutcome::Served);
        assert!(
            matches!(
                made,
                UiActionResult::Schedule {
                    outcome: ScheduleResult::Created { .. }
                }
            ),
            "{made:?}"
        );
        let cancel = UiAction::ManageSchedule {
            op: ScheduleOp::Cancel {
                id: String::from("sched-none"),
            },
        };
        assert_eq!(ops.handle(&narrow, &cancel, &mut replies), not_granted);
        assert_eq!(
            ops.handle(&owner, &cancel, &mut replies),
            (
                UiActionResult::Schedule {
                    outcome: ScheduleResult::NotFound
                },
                ApiOutcome::Served
            )
        );
    }

    /// WO-028, WO-077: only the owner lists or revokes the sites the agent is
    /// always allowed to read, and blocks, lifts or lists the ones it never
    /// is.
    #[test]
    fn only_the_owner_manages_the_standing_grants() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        for op in [
            GrantOp::List,
            GrantOp::Revoke {
                key: String::from("web.visit:https://a.example"),
            },
            GrantOp::Block {
                site: String::from("https://a.example"),
            },
            GrantOp::Unblock {
                host: String::from("a.example"),
            },
            GrantOp::ListBlocked,
        ] {
            let manage = UiAction::ManageGrants { op };
            assert_eq!(
                ops.handle(&partial, &manage, &mut replies),
                (
                    UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted
                    },
                    ApiOutcome::Refused
                )
            );
            assert_eq!(
                ops.handle(&owner, &manage, &mut replies),
                (
                    UiActionResult::Grants {
                        outcome: hatchling_core::ui::GrantResult::Off
                    },
                    ApiOutcome::Served
                )
            );
        }
    }

    /// Only the owner lists what their standing grants covered (WO-036):
    /// the addresses the agent sent are theirs to see.
    #[test]
    fn only_the_owner_lists_what_the_grants_covered() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let list = UiAction::ListCovered {};
        assert_eq!(
            ops.handle(&partial, &list, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            ops.handle(&owner, &list, &mut replies),
            (
                UiActionResult::Covered {
                    covered: Vec::new()
                },
                ApiOutcome::Served
            )
        );
    }

    /// Only the owner reads the model usage the broker counted.
    #[test]
    fn only_the_owner_reads_the_usage() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        let dir = std::env::temp_dir().join(format!("hatchling-api-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        config.scheduler.usage.clone_from(&dir);
        let request = hatchling_egress::EgressRequest {
            method: String::from("POST"),
            destination: String::from("localhost:11434"),
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        let reply = hatchling_egress::EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":7,"completion_tokens":2}}"#.to_vec(),
        };
        crate::usage::count(&dir, &request, &reply, Timestamp::now().as_second());
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let read = UiAction::ReadUsage {};
        assert_eq!(
            ops.handle(&partial, &read, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        let (result, outcome) = ops.handle(&owner, &read, &mut replies);
        assert_eq!(outcome, ApiOutcome::Served);
        let usage = if let UiActionResult::Usage { usage } = result {
            Some(usage)
        } else {
            None
        }
        .unwrap();
        assert!(usage.counted);
        let today = usage.days.first().unwrap();
        assert_eq!(
            (today.calls, today.input_tokens, today.output_tokens),
            (1, 7, 2)
        );
        assert_eq!(usage.spent.today, 9);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether Hatchling is kept running, and when it wasn't, are said to
    /// the app as the broker knows them (WO-054).
    #[test]
    fn keeping_hatchling_running_is_said_to_the_app() {
        let vault = VaultProtection {
            tier: hatchling_core::ui::VaultTier::File,
            keys: 0,
            codes: 0,
            codes_unconfirmed: false,
        };
        let running = Upkeep {
            keep_running: Some(false),
            stopped: Some(StoppedView { from: 10, to: 70 }),
            paused: None,
            away: Some(AwayAfter::Days(3)),
        };
        let room = crate::room_disk::view_here();
        let (said, outcome) = setup_answer(Some(Ok(vault)), None, room, false, running);
        assert_eq!(outcome, ApiOutcome::Served);
        assert!(
            matches!(
                said,
                UiActionResult::Setup { setup }
                    if setup.keep_running == Some(false)
                        && setup.stopped == Some(StoppedView { from: 10, to: 70 })
                        && setup.away == Some(AwayAfter::Days(3))
            ),
            "{said:?}"
        );
    }

    /// What the broker knows of keeping Hatchling running is read from
    /// the background clock's own store: the latest stretch it wasn't.
    #[test]
    fn whats_known_of_keeping_hatchling_running_is_the_clocks() {
        use hatchling_scheduler::background::{Clock, GAP_SECS};
        let dir = scratch("running");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        assert_eq!(Upkeep::here(&config, &key).stopped, None);
        let tick = |second: i64| {
            let mut clock = Clock::new(Vec::new());
            crate::background_ops::tick_once(
                &mut clock,
                &config.scheduler,
                &key,
                None,
                &crate::background_ops::NoLoops,
                Timestamp::from_second(second).unwrap(),
            )
            .unwrap()
        };
        let _ = tick(1_000_000);
        let _ = tick(1_000_000 + GAP_SECS + 1);
        assert_eq!(
            Upkeep::here(&config, &key).stopped,
            Some(StoppedView {
                from: 1_000_000,
                to: 1_000_000 + u64::try_from(GAP_SECS).unwrap() + 1,
            })
        );
    }

    /// Only the owner reads what's set up, the room disk with it; with no
    /// keeper to say who can open the vault, nothing is guessed.
    #[test]
    fn only_the_owner_reads_whats_set_up() {
        let room = crate::room_disk::view_here();
        let vault = VaultProtection {
            tier: hatchling_core::ui::VaultTier::HardwareKey,
            keys: 2,
            codes: 10,
            codes_unconfirmed: false,
        };
        let unavailable = (
            UiActionResult::Refused {
                reason: ActionRefusal::Unavailable,
            },
            ApiOutcome::Refused,
        );
        // Cells with no cgroup of their own are said to the app, which
        // says it on its security page; cells with one go without saying.
        for limits_only in [false, true] {
            assert_eq!(
                setup_answer(
                    Some(Ok(vault)),
                    Some(7),
                    room,
                    limits_only,
                    Upkeep::default()
                ),
                (
                    UiActionResult::Setup {
                        setup: SetupState {
                            vault,
                            last_backup: Some(7),
                            windows_setup: crate::windows_setup::installed(),
                            room_disk: Some(room),
                            process_limits_only: limits_only,
                            keep_running: None,
                            stopped: None,
                            paused: None,
                            away: None,
                        }
                    },
                    ApiOutcome::Served
                )
            );
        }
        assert_eq!(
            room.off,
            Some(hatchling_core::ui::RoomDiskOff::NotHere),
            "a broker with no spawner was said to have a room disk"
        );
        let failed = Error::Keeper {
            reason: String::from("no"),
        };
        assert_eq!(
            setup_answer(Some(Err(failed)), Some(7), room, false, Upkeep::default()),
            unavailable
        );
        assert_eq!(
            setup_answer(None, Some(7), room, false, Upkeep::default()),
            unavailable
        );
        assert_eq!(
            read_setup(false, Upkeep::default),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            ),
            "someone other than the owner read what's set up"
        );
        assert_eq!(
            read_setup(true, Upkeep::default),
            unavailable,
            "the owner, with no keeper here"
        );

        let config = owner_config(None);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let mut replies = Replies::default();
        let read = UiAction::ReadSetup {};
        assert_eq!(
            ops.handle(&caller(&held), &read, &mut replies),
            unavailable,
            "the owner, with no keeper here"
        );
        assert_eq!(
            ops.handle(
                &caller(held.get(..1).unwrap_or_default()),
                &read,
                &mut replies
            ),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
    }

    /// Only the owner chooses how hard the model thinks (WO-063): answered
    /// with the model as it then stands; none goes back to the operator's;
    /// with scheduling off there's nowhere to keep it.
    #[test]
    fn only_the_owner_chooses_how_hard_the_model_thinks() {
        use hatchling_core::ModelReasoning::{Disabled, High};
        let dir =
            std::env::temp_dir().join(format!("hatchling-api-reasoning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("schedules");
        let mut config = owner_config(root.to_str());
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        config.scheduler.model_reasoning = Disabled;
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let choose = |reasoning| UiAction::SetModelReasoning {
            reasoning,
            server: None,
            endpoint: Some(String::from("https://models.example/v1")),
        };
        assert_eq!(
            ops.handle(&partial, &choose(Some(High)), &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        let model = |action: &UiAction| {
            let mut replies = Replies::default();
            match ops.handle(&owner, action, &mut replies) {
                (UiActionResult::Model { model }, ApiOutcome::Served) => {
                    (model.reasoning_configured, model.reasoning_chosen)
                }
                other => unreachable!("{other:?}"),
            }
        };
        assert_eq!(model(&choose(Some(High))), (Disabled, Some(High)));
        assert_eq!(
            crate::model_choice::server(&config.scheduler).reasoning,
            High,
            "every run from the next on"
        );
        assert_eq!(model(&choose(None)), (Disabled, None));
        let off = owner_config(None);
        let off_ops = Ops::new(&off, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let off_held: Vec<ScheduleGrant> = off_ops.owner_grants().into_iter().collect();
        let mut off_replies = Replies::default();
        assert_eq!(
            off_ops.handle(&caller(&off_held), &choose(Some(High)), &mut off_replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::Unavailable
                },
                ApiOutcome::Refused
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only the owner reads and chooses the model; a choice is answered
    /// with the model as it then stands, a name that isn't one changes
    /// nothing, and none goes back to the operator's.
    #[test]
    fn only_the_owner_reads_and_chooses_the_model() {
        let dir = std::env::temp_dir().join(format!("hatchling-api-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("schedules");
        let mut config = owner_config(root.to_str());
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let choose = |name: Option<&str>| UiAction::SetModel {
            name: name.map(str::to_owned),
            server: None,
            endpoint: Some(String::from("https://models.example/v1")),
        };
        for action in [UiAction::ReadModel {}, choose(Some("gemma4:12b"))] {
            assert_eq!(
                ops.handle(&partial, &action, &mut replies),
                (
                    UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted
                    },
                    ApiOutcome::Refused
                )
            );
        }
        let chosen = |action: &UiAction| {
            let mut replies = Replies::default();
            let (result, outcome) = ops.handle(&owner, action, &mut replies);
            assert_eq!(outcome, ApiOutcome::Served);
            if let UiActionResult::Model { model } = result {
                assert_eq!(model.configured.as_deref(), Some("qwen3.5:9b"));
                assert_eq!(model.endpoint.as_deref(), Some("https://models.example/v1"));
                assert_eq!(model.available, None, "a hosted server isn't listed");
                model.chosen
            } else {
                Some(String::from("not a model"))
            }
        };
        assert_eq!(chosen(&UiAction::ReadModel {}), None);
        assert_eq!(
            chosen(&choose(Some("gemma4:12b"))).as_deref(),
            Some("gemma4:12b")
        );
        assert_eq!(
            ops.handle(&owner, &choose(Some("two words")), &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::BadRequest
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            chosen(&UiAction::ReadModel {}).as_deref(),
            Some("gemma4:12b")
        );
        // One its provider had refused the key for is let go as it's chosen
        // (#1444).
        let refused =
            crate::model_hold::Connection::of("https://models.example/v1", "refused:9b").unwrap();
        let now = Timestamp::now();
        crate::model_hold::turned_away(
            &refused,
            crate::model_hold::Why::Key,
            now.as_second(),
            now.as_second(),
        );
        assert!(chosen(&choose(Some("refused:9b"))).is_some());
        assert_eq!(
            crate::model_hold::hold(&config.scheduler, now),
            hatchling_scheduler::ModelHold::Off
        );
        assert_eq!(chosen(&choose(None)), None);
        let off = owner_config(None);
        let ops = Ops::new(&off, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let mut replies = Replies::default();
        assert_eq!(
            ops.handle(&caller(&held), &choose(Some("gemma4:12b")), &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::Unavailable
                },
                ApiOutcome::Refused
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A model's server is reached when the operator's egress grants it,
    /// and the chat's grants do too, when there's a chat.
    #[test]
    fn a_server_is_reached_when_runs_and_the_chat_are_granted_it() {
        let egress = vec![
            String::from("localhost:11434"),
            String::from("openrouter.ai:443"),
        ];
        let local = ScheduleGrant::Egress {
            destination: String::from("localhost:11434"),
        };
        assert!(reaches(&egress, None, "openrouter.ai:443"));
        assert!(!reaches(&egress, None, "other.example:443"));
        assert!(reaches(
            &egress,
            Some(std::slice::from_ref(&local)),
            "localhost:11434"
        ));
        assert!(!reaches(&egress, Some(&[local]), "openrouter.ai:443"));
        assert!(!reaches(&[], Some(&[]), "localhost:11434"));
    }

    /// The chat says that a spend limit was set for a model that's charged
    /// for, or that the model stays, as none could be; and nothing when the
    /// choice touched no limit (#1465).
    #[test]
    fn the_chat_says_a_spend_limit_was_set() {
        let dir = scratch("api-limited");
        let mut config = owner_config(dir.0.join("schedules").to_str());
        config.scheduler.model_endpoint = Some(String::from("https://openrouter.ai/api/v1"));
        config.scheduler.model_name = Some(String::from("nvidia/nemotron-3.5-super-vl:free"));
        config.scheduler.usage = dir.0.join("usage");
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            name: String::from("claude-opus-5-6"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: None,
        }];
        config.egress.grants = vec![
            String::from("openrouter.ai:443"),
            String::from("api.anthropic.com:443"),
        ];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let said = |action: &UiAction| {
            let bus = Arc::new(Bus::starting_at(1));
            let ops = Ops::new(&config, &key, &skills, None, Arc::clone(&bus));
            let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
            let (_, outcome) = ops.handle(&caller(&held), action, &mut Replies::default());
            (outcome, chats(&bus))
        };
        let choose = |name: &str| UiAction::SetModel {
            name: Some(String::from(name)),
            server: Some(String::from("first")),
            endpoint: Some(String::from("https://openrouter.ai/api/v1")),
        };
        let to_other = |other| UiAction::SwitchModelServer {
            other,
            server: None,
            endpoint: None,
        };
        let limits = config.scheduler.usage.join(crate::usage::LIMITS_FILE);
        let set = (
            ApiOutcome::Served,
            vec![(
                ChatAuthor::System,
                String::from(
                    "This model costs money, and you had no spending limit, so one of $100.00 a month is set. You can change it under Settings, Usage.",
                ),
            )],
        );
        let quiet = (ApiOutcome::Served, Vec::new());
        let paid = choose("deepseek/deepseek-v4.1-flash-1214");
        let free = choose("google/gemma-4-31b-it:free");
        assert_eq!(said(&free), quiet);
        assert_eq!(said(&paid), set);
        assert_eq!(said(&free), quiet);
        assert_eq!(said(&paid), quiet, "there's one already");
        assert_eq!(said(&free), quiet);
        std::fs::remove_file(&limits).unwrap();
        assert_eq!(said(&to_other(true)), set);
        assert_eq!(said(&to_other(false)), quiet);
        std::fs::write(&limits, "not limits").unwrap();
        let stays = (
            ApiOutcome::Refused,
            vec![(ChatAuthor::System, String::from(NO_LIMIT))],
        );
        assert_eq!(said(&paid), stays);
        assert_eq!(said(&to_other(true)), stays);
        // Set, and then the choice, or the switch, can't be put in place.
        let owner_dir = config.scheduler.owner_dir();
        for (action, file) in [
            (&paid, crate::model_choice::MODEL_FILE),
            (&to_other(true), crate::model_choice::SERVER_FILE),
        ] {
            std::fs::remove_file(&limits).unwrap();
            let _ = std::fs::remove_file(owner_dir.join(file));
            std::fs::create_dir_all(owner_dir.join(file).join("in the way")).unwrap();
            let (outcome, told) = said(action);
            assert_eq!(outcome, ApiOutcome::Refused);
            assert!(
                matches!(told.as_slice(), [(ChatAuthor::System, text)] if text.starts_with("Your model stays as it was") && text.contains("$100.00 a month was set first")),
                "{told:?}"
            );
            std::fs::remove_dir_all(owner_dir.join(file)).unwrap();
        }
    }

    /// Only the owner switches the model's server; one the operator
    /// didn't set up, or egress doesn't grant, is refused.
    #[test]
    fn only_the_owner_switches_the_models_server() {
        let dir = std::env::temp_dir().join(format!("hatchling-api-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = owner_config(dir.join("schedules").to_str());
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let named = |config: &Config, who: Option<usize>, other: bool, server: Option<&str>| {
            let ops = Ops::new(config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
            let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
            let held = who.map_or(held.as_slice(), |n| held.get(..n).unwrap_or_default());
            let mut replies = Replies::default();
            ops.handle(
                &caller(held),
                &UiAction::SwitchModelServer {
                    other,
                    server: server.map(String::from),
                    endpoint: None,
                },
                &mut replies,
            )
        };
        let switch =
            |config: &Config, who: Option<usize>, other: bool| named(config, who, other, None);
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        assert_eq!(
            switch(&config, None, true),
            refused(ActionRefusal::BadRequest),
            "no other"
        );
        // Refused a key on the other server, an hour from now (#1444).
        let held = |config: &Config| crate::model_hold::hold(&config.scheduler, Timestamp::now());
        let other = "https://switched.refused.test:11434/v1";
        let connection = crate::model_hold::Connection::of(other, "gemma4:12b").unwrap();
        let noted = Timestamp::now().as_second();
        crate::model_hold::turned_away(&connection, crate::model_hold::Why::Key, noted, noted);
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("other"),
            endpoint: String::from("https://switched.refused.test:11434/v1"),
            name: String::from("gemma4:12b"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: None,
        }];
        assert_eq!(
            switch(&config, None, true),
            refused(ActionRefusal::Unavailable),
            "egress doesn't grant it"
        );
        config.egress.grants = vec![
            String::from("models.example:443"),
            String::from("switched.refused.test:11434"),
        ];
        assert_eq!(
            switch(&config, Some(1), true),
            refused(ActionRefusal::NotGranted),
            "not the owner"
        );
        let (result, outcome) = switch(&config, None, true);
        assert_eq!(outcome, ApiOutcome::Served, "{result:?}");
        assert!(matches!(result, UiActionResult::Model { .. }), "{result:?}");
        let UiActionResult::Model { model } = result else {
            return;
        };
        assert!(model.switched);
        assert_eq!(model.configured.as_deref(), Some("gemma4:12b"));
        assert_eq!(held(&config), hatchling_scheduler::ModelHold::Off, "let go");
        assert_eq!(
            model.other.and_then(|other| other.name).as_deref(),
            Some("qwen3.5:9b")
        );
        let (result, _) = switch(&config, None, false);
        assert!(matches!(result, UiActionResult::Model { model } if !model.switched));
        // By name: to a server the operator set up, and back to the first;
        // one they didn't is refused, and so is one for someone else.
        assert_eq!(
            named(&config, None, false, Some("nowhere")),
            refused(ActionRefusal::BadRequest)
        );
        assert_eq!(
            named(&config, Some(1), false, Some("other")),
            refused(ActionRefusal::NotGranted)
        );
        let (result, _) = named(&config, None, false, Some("other"));
        assert!(
            matches!(&result, UiActionResult::Model { model } if model.server.as_deref() == Some("other")),
            "{result:?}"
        );
        let (result, _) = named(&config, None, true, Some("first"));
        assert!(
            matches!(&result, UiActionResult::Model { model } if model.server.as_deref() == Some("first") && !model.switched),
            "{result:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A choice of a model, or of how hard it thinks, is only for the server
    /// and address it names: for another, or one that names none, as before
    /// v50, it's refused as a switch to a server that moved is, and nothing
    /// changes (#1441).
    #[test]
    fn a_choice_for_another_server_is_refused_and_changes_nothing() {
        let dir = scratch("api-made-for");
        let mut config = owner_config(dir.0.join("schedules").to_str());
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("anthropic"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            name: String::from("claude-opus-5-5"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: None,
        }];
        crate::model_choice::switch(&config.scheduler, true, &|_| true).unwrap();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        // As they come in, so that what's left out is what's left out there.
        let ask = |action: serde_json::Value| {
            let action: UiAction = serde_json::from_value(action).unwrap();
            ops.handle(&caller(&held), &action, &mut Replies::default())
        };
        let read = || ask(serde_json::json!({"action": "read_model"}));
        let before = read();
        let choices = [
            serde_json::json!({"action": "set_model", "name": "small"}),
            serde_json::json!({"action": "set_model"}),
            serde_json::json!({"action": "set_model_reasoning", "reasoning": "high"}),
            serde_json::json!({"action": "set_model_reasoning"}),
        ];
        let made_for = |choice: &serde_json::Value, shown: serde_json::Value| {
            let mut action = choice.clone();
            let named = shown.as_object().unwrap().clone();
            action.as_object_mut().unwrap().extend(named);
            ask(action)
        };
        for shown in [
            serde_json::json!({}),
            serde_json::json!({"server": "first", "endpoint": "https://models.example/v1"}),
            serde_json::json!({"server": "anthropic", "endpoint": "https://models.example/v1"}),
            serde_json::json!({"server": "first", "endpoint": "https://api.anthropic.com/v1"}),
        ] {
            for choice in &choices {
                assert!(
                    made_for(choice, shown.clone())
                        == (
                            UiActionResult::Refused {
                                reason: ActionRefusal::BadRequest
                            },
                            ApiOutcome::Refused
                        ),
                    "a choice for another server wasn't refused as one"
                );
                assert!(read() == before, "a refused choice changed the model");
            }
        }
        let there =
            serde_json::json!({"server": "anthropic", "endpoint": "https://api.anthropic.com/v1"});
        for choice in &choices {
            let (result, outcome) = made_for(choice, there.clone());
            assert_eq!(outcome, ApiOutcome::Served);
            assert!(
                matches!(&result, UiActionResult::Model { model } if model.server.as_deref() == Some("anthropic")),
                "a choice for the server in use is taken"
            );
        }
    }

    /// A model its server doesn't list is refused, as the list is asked of
    /// the server the choice is for; one it lists is taken, and the answer
    /// has that list.
    #[test]
    fn a_model_its_server_doesnt_list_is_refused() {
        let dir = scratch("api-not-listed");
        let mut config = owner_config(dir.0.join("schedules").to_str());
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let mut choose = |name: &str| {
            let (address, served) = crate::model_window::answering(vec![
                String::from("HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"big\"}]}"),
                String::from("HTTP/1.0 404 Not Found\r\n\r\n"),
            ]);
            let endpoint = format!("http://{address}/v1");
            config.scheduler.model_endpoint = Some(endpoint.clone());
            let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
            let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
            let action = UiAction::SetModel {
                name: Some(name.to_owned()),
                server: None,
                endpoint: Some(endpoint),
            };
            let (result, _) = ops.handle(&caller(&held), &action, &mut Replies::default());
            assert_eq!(served.join().unwrap().len(), 2, "the list was asked for");
            result
        };
        assert!(
            choose("small")
                == UiActionResult::Refused {
                    reason: ActionRefusal::BadRequest
                },
            "a model that isn't on the server was let through"
        );
        assert!(
            matches!(choose("big"), UiActionResult::Model { model }
                if model.chosen.as_deref() == Some("big")
                    && model.available == Some(vec![String::from("big")])),
            "a model on the server is taken"
        );
    }

    /// The owner's server is switched while its list is asked for, which
    /// takes a while: a model chosen meanwhile is refused, and nothing
    /// changes on the new server; a thinking level taken before it is
    /// answered with the server that answers now, without the old one's list
    /// (#1441).
    #[test]
    fn a_switch_while_the_list_is_asked_for_is_seen() {
        let dir = scratch("api-list-switched");
        let mut config = owner_config(dir.0.join("schedules").to_str());
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("anthropic"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            name: String::from("claude-opus-5-5"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: None,
        }];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let mut answers = Vec::new();
        for choice in [
            serde_json::json!({"action": "set_model", "name": "big"}),
            serde_json::json!({"action": "set_model_reasoning", "reasoning": "high"}),
        ] {
            let switching = config.scheduler.clone();
            crate::model_choice::switch(&switching, false, &|_| true).unwrap();
            let (address, served) = crate::model_window::answering_and(
                vec![
                    String::from("HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"big\"}]}"),
                    String::from("HTTP/1.0 404 Not Found\r\n\r\n"),
                ],
                move |answered| {
                    if answered == 0 {
                        crate::model_choice::switch(&switching, true, &|_| true).unwrap();
                    }
                },
            );
            let endpoint = format!("http://{address}/v1");
            config.scheduler.model_endpoint = Some(endpoint.clone());
            let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
            let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
            let mut action = choice;
            action.as_object_mut().unwrap().extend([
                (String::from("server"), serde_json::json!("first")),
                (String::from("endpoint"), serde_json::json!(endpoint)),
            ]);
            let action: UiAction = serde_json::from_value(action).unwrap();
            answers.push(ops.handle(&caller(&held), &action, &mut Replies::default()));
            assert_eq!(served.join().unwrap().len(), 2, "the list was asked for");
            let now = crate::model_choice::state(&config.scheduler, None);
            assert_eq!(now.server.as_deref(), Some("anthropic"));
            assert_eq!((now.chosen, now.reasoning_chosen), (None, None));
        }
        assert!(
            answers.first()
                == Some(&(
                    UiActionResult::Refused {
                        reason: ActionRefusal::BadRequest
                    },
                    ApiOutcome::Refused
                )),
            "a model chosen for the server before was let through"
        );
        assert!(
            matches!(answers.get(1), Some((UiActionResult::Model { model }, ApiOutcome::Served))
                if model.server.as_deref() == Some("anthropic") && model.available.is_none()),
            "a level that was taken is answered with the server in use"
        );
    }

    /// A switch by name is checked as the other is: egress grants the
    /// server named, not just the first. And a server the operator moved
    /// since the owner was shown it is refused: their words go only where
    /// they agreed.
    #[test]
    fn a_switch_by_name_goes_only_where_the_owner_agreed() {
        let dir = std::env::temp_dir().join(format!("hatchling-api-named-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = owner_config(dir.join("schedules").to_str());
        config.scheduler.model_endpoint = Some(String::from("https://models.example/v1"));
        config.scheduler.model_name = Some(String::from("qwen3.5:9b"));
        config.scheduler.other_models = vec![crate::config::OtherModel {
            label: String::from("anthropic"),
            endpoint: String::from("https://api.anthropic.com/v1"),
            name: String::from("claude-opus-5-5"),
            reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            context_window: None,
        }];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ask = |config: &Config, shown: Option<&str>| {
            let ops = Ops::new(config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
            let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
            let mut replies = Replies::default();
            ops.handle(
                &caller(&held),
                &UiAction::SwitchModelServer {
                    other: true,
                    server: Some(String::from("anthropic")),
                    endpoint: shown.map(String::from),
                },
                &mut replies,
            )
        };
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let there = Some("https://api.anthropic.com/v1");
        assert_eq!(
            ask(&config, there),
            refused(ActionRefusal::Unavailable),
            "egress grants neither"
        );
        config.egress.grants = vec![String::from("models.example:443")];
        assert_eq!(
            ask(&config, there),
            refused(ActionRefusal::Unavailable),
            "egress grants only the first"
        );
        config
            .egress
            .grants
            .push(String::from("api.anthropic.com:443"));
        assert_eq!(
            ask(&config, Some("https://elsewhere.example/v1")),
            refused(ActionRefusal::BadRequest),
            "it moved since the owner was shown it"
        );
        let (result, outcome) = ask(&config, there);
        assert_eq!(outcome, ApiOutcome::Served, "{result:?}");
        assert!(
            matches!(&result, UiActionResult::Model { model } if model.server.as_deref() == Some("anthropic")),
            "{result:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only the owner sets the usage limits, answered with the usage; a
    /// limit that isn't one changes nothing, and with nowhere to keep them
    /// they aren't set.
    #[test]
    fn only_the_owner_sets_the_limits() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        let dir =
            std::env::temp_dir().join(format!("hatchling-api-limits-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        config.scheduler.usage.clone_from(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let limits = hatchling_core::ui::UsageLimits {
            daily_tokens: Some(9),
            monthly_spend_micro_usd: Some(0),
            ..hatchling_core::ui::UsageLimits::default()
        };
        let set = UiAction::SetUsageLimits { limits };
        assert_eq!(
            ops.handle(&partial, &set, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            crate::usage::limits(&dir),
            hatchling_core::ui::UsageLimits::default()
        );
        let (result, outcome) = ops.handle(&owner, &set, &mut replies);
        assert_eq!(outcome, ApiOutcome::Served);
        let UiActionResult::Usage { usage } = result else {
            unreachable!("{result:?}");
        };
        assert_eq!(usage.limits, limits);
        assert_eq!(crate::usage::limits(&dir), limits);
        let zero = UiAction::SetUsageLimits {
            limits: hatchling_core::ui::UsageLimits {
                daily_tokens: Some(0),
                ..hatchling_core::ui::UsageLimits::default()
            },
        };
        assert_eq!(
            ops.handle(&owner, &zero, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::BadRequest
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            crate::usage::limits(&dir),
            limits,
            "a refused limit changes nothing"
        );
        let _ = std::fs::remove_dir_all(&dir);

        // With no place to count, there's nowhere to keep limits.
        let mut off = owner_config(Some("/srv/hatchling/schedules"));
        off.scheduler.usage = PathBuf::new();
        let ops = Ops::new(&off, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let mut replies = Replies::default();
        assert_eq!(
            ops.handle(&owner, &set, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::Unavailable
                },
                ApiOutcome::Refused
            )
        );
        // Nor a place that can't be written.
        let blocked =
            std::env::temp_dir().join(format!("hatchling-api-limits-{}", std::process::id()));
        std::fs::write(&blocked, "a file, not a directory").unwrap();
        let mut unwritable = owner_config(Some("/srv/hatchling/schedules"));
        unwritable.scheduler.usage.clone_from(&blocked);
        let ops = Ops::new(
            &unwritable,
            &key,
            &skills,
            None,
            Arc::new(Bus::starting_at(1)),
        );
        let mut replies = Replies::default();
        assert_eq!(
            ops.handle(&owner, &set, &mut replies).1,
            ApiOutcome::Refused
        );
        let _ = std::fs::remove_file(&blocked);
    }

    /// The owner's Feed page is theirs: the app makes a schedule that posts
    /// there without its connection naming that grant, a caller who isn't
    /// the owner can't, nor can an agent, and only the owner reads what's
    /// kept.
    #[test]
    fn the_feed_page_is_the_owners_alone() {
        let dir = scratch("feed-page");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals];
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        assert!(
            !held.contains(&crate::schedule_ops::feed_send()),
            "no connection holds it: the owner's does, as theirs"
        );
        let owner = caller(&held);
        let reads = ScheduleGrant::Goals {
            action: String::from("query-goals"),
        };
        let partial = caller(std::slice::from_ref(&reads));
        let op = ScheduleOp::Create {
            when: ScheduleSpec::Cron {
                expr: String::from("30 8 * * *"),
                tz: String::from("UTC"),
            },
            task: String::from("What moved on my goals."),
            grants: vec![reads, crate::schedule_ops::feed_send()],
            channel: String::from(crate::feed_page::FEED_PAGE),
        };
        let action = UiAction::ManageSchedule { op: op.clone() };
        let mut replies = Replies::default();
        assert_eq!(
            ops.handle(&partial, &action, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        let id = match ops.handle(&owner, &action, &mut replies) {
            (
                UiActionResult::Schedule {
                    outcome: ScheduleResult::Created { id },
                },
                ApiOutcome::Served,
            ) => id,
            other => format!("not created: {other:?}"),
        };
        assert!(id.starts_with("sch-"), "{id}");
        // An agent may not post there, whatever it asks.
        assert_eq!(
            handle_schedule_op(&config, &key, &op, Timestamp::now(), Creator::Agent),
            ScheduleResult::Refused {
                reason: ScheduleRefusal::ExceedsGrants
            }
        );
        // The owner's list shows it; a caller who isn't the owner sees
        // only what their own grants cover.
        let list = UiAction::ManageSchedule {
            op: ScheduleOp::List { after: None },
        };
        let shown = |caller: &Caller| match ops.handle(caller, &list, &mut Replies::default()) {
            (UiActionResult::Schedule { outcome }, ApiOutcome::Served) => listed(&outcome),
            other => vec![format!("not served: {other:?}")],
        };
        assert_eq!(shown(&owner), std::slice::from_ref(&id));
        assert!(shown(&partial).is_empty());
    }

    /// What a run delivers to the Feed page is kept as a post, cleared by
    /// the output gate, and only the owner reads it.
    #[test]
    fn what_a_run_delivers_to_the_feed_page_only_the_owner_reads() {
        let dir = scratch("feed-posts");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let page = config.scheduler.feed_log();
        let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub)).with_feed_page(&page);
        assert_eq!(
            hatchling_scheduler::Delivery::deliver_verbatim(
                &delivery,
                crate::feed_page::FEED_PAGE,
                "Monday\nTwo goals moved."
            ),
            Ok(true)
        );
        let read = UiAction::ReadFeed {};
        assert_eq!(
            ops.handle(&partial, &read, &mut replies).1,
            ApiOutcome::Refused
        );
        let posts = match ops.handle(&owner, &read, &mut replies) {
            (UiActionResult::Feed { posts }, ApiOutcome::Served) => posts,
            _ => Vec::new(),
        };
        assert_eq!(
            posts
                .iter()
                .map(|post| post.text.as_str())
                .collect::<Vec<_>>(),
            ["Monday\nTwo goals moved."]
        );
        // Without a page or a gate to clear it, nothing is kept.
        let nowhere = crate::schedule_ops::HubDelivery::new(Some(&hub));
        assert!(
            hatchling_scheduler::Delivery::deliver_verbatim(
                &nowhere,
                crate::feed_page::FEED_PAGE,
                "x"
            )
            .is_err()
        );
        let ungated = crate::schedule_ops::HubDelivery::new(None).with_feed_page(&page);
        assert!(
            hatchling_scheduler::Delivery::deliver_verbatim(
                &ungated,
                crate::feed_page::FEED_PAGE,
                "x"
            )
            .is_err()
        );
        assert_eq!(crate::feed_page::list(&page).len(), 1);
    }

    /// What a run's model was sent and answered is the owner's alone
    /// (WO-060): a caller holding less than every grant the owner holds is
    /// refused, whatever it asks, and the owner reads the run back.
    #[test]
    fn the_runs_traces_are_the_owners_alone() {
        let dir = scratch("runs-traces");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.scheduler.trace = dir.0.join("schedules.trace");
        let key = MasterKey::generate().unwrap();
        let mut recorded = crate::run_trace::Recorder::default();
        recorded.call(b"what is 37 x 41", Some((200, b"1517")), 1000, 1001);
        crate::trace_store::TraceStore::of(&config, &key)
            .unwrap()
            .keep("run-a", Some(LOCAL_CHAT), 1000, recorded, 1000)
            .unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let mut replies = Replies::default();
        let run = crate::trace_store::run_name("run-a", 1000);
        let ops_asked = [
            RunsOp::List,
            RunsOp::Trace {
                run: run.clone(),
                from: 0,
            },
            RunsOp::Call {
                run,
                position: 0,
                side: hatchling_core::ui::CallSide::Request,
                part: 0,
            },
        ];
        for partial in [caller(held.get(..1).unwrap_or_default()), caller(&[])] {
            for op in &ops_asked {
                let action = UiAction::ManageRuns { op: op.clone() };
                assert_eq!(
                    ops.handle(&partial, &action, &mut replies),
                    not_granted(),
                    "{op:?}"
                );
            }
        }
        let (listed, served) = ops.handle(
            &owner,
            &UiAction::ManageRuns { op: RunsOp::List },
            &mut replies,
        );
        assert_eq!(served, ApiOutcome::Served);
        assert!(
            matches!(&listed, UiActionResult::Runs { outcome: hatchling_core::ui::RunsResult::Listed { runs } } if runs.len() == 1),
            "{listed:?}"
        );
        let asked = UiAction::ManageRuns {
            op: ops_asked.last().unwrap().clone(),
        };
        assert_eq!(
            ops.handle(&owner, &asked, &mut replies),
            (
                UiActionResult::Runs {
                    outcome: hatchling_core::ui::RunsResult::Part {
                        part: 0,
                        parts: 1,
                        bytes: 15,
                        data: String::from("d2hhdCBpcyAzNyB4IDQx"),
                    }
                },
                ApiOutcome::Served
            )
        );
    }

    /// The Ideas page is the owner's too: only they manage it, and only
    /// their own schedules may deliver there, never an agent's.
    #[test]
    fn the_ideas_page_is_the_owners_alone() {
        let dir = scratch("ideas-page");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let list = UiAction::ManageSuggestions {
            op: SuggestionOp::List,
        };
        assert_eq!(
            ops.handle(&partial, &list, &mut replies).1,
            ApiOutcome::Refused
        );
        assert_eq!(
            ops.handle(&owner, &list, &mut replies),
            (
                UiActionResult::Suggestions {
                    outcome: hatchling_core::ui::SuggestionResult::Listed {
                        suggestions: Vec::new(),
                    }
                },
                ApiOutcome::Served
            )
        );
        let op = ScheduleOp::Create {
            when: ScheduleSpec::Cron {
                expr: String::from("0 9 * * 1"),
                tz: String::from("UTC"),
            },
            task: String::from("Ideas for my running."),
            grants: vec![crate::schedule_ops::ideas_send()],
            channel: String::from(crate::suggestions::IDEAS_PAGE),
        };
        let action = UiAction::ManageSchedule { op: op.clone() };
        assert_eq!(
            ops.handle(&partial, &action, &mut replies).1,
            ApiOutcome::Refused
        );
        assert!(matches!(
            ops.handle(&owner, &action, &mut replies),
            (
                UiActionResult::Schedule {
                    outcome: ScheduleResult::Created { .. }
                },
                ApiOutcome::Served
            )
        ));
        assert_eq!(
            handle_schedule_op(&config, &key, &op, Timestamp::now(), Creator::Agent),
            ScheduleResult::Refused {
                reason: ScheduleRefusal::ExceedsGrants
            }
        );
    }

    /// A schedule is changed by the whole owner and by no caller with less,
    /// as it's cancelled (WO-076): one holding every permission the schedule
    /// has is refused all the same, and it stays as it was.
    #[test]
    fn only_the_whole_owner_changes_a_schedule() {
        use hatchling_core::ui::ScheduleChange;
        let dir = scratch("change");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        assert!(held.len() > 1, "the owner has one permission");
        let owner = caller(&held);
        let mut replies = Replies::default();
        let made = ops.handle(&owner, &create(vec![local_send()]), &mut replies);
        let UiActionResult::Schedule {
            outcome: ScheduleResult::Created { id },
        } = made.0
        else {
            unreachable!("no schedule was made");
        };
        let plan = |task: &str| SchedulePlan {
            when: ScheduleSpec::Cron {
                expr: String::from("0 8 * * *"),
                tz: String::from("UTC"),
            },
            task: String::from(task),
            channel: String::from("local"),
        };
        let change = UiAction::ChangeSchedule {
            id,
            was: Box::new(plan("Summarize my day.")),
            to: Box::new(plan("Summarize my week.")),
        };
        let task = || {
            let list = list_for_the_owner(&config, &key, &ops.owner_grants(), None);
            let ScheduleResult::Listed { schedules, .. } = list else {
                unreachable!("no list came");
            };
            schedules.first().and_then(|shown| shown.task.clone())
        };
        for less in [caller(&[local_send()]), caller(&[])] {
            assert_eq!(
                ops.handle(&less, &change, &mut replies),
                (
                    UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted
                    },
                    ApiOutcome::Refused
                )
            );
            assert_eq!(task().as_deref(), Some("Summarize my day."));
        }
        assert_eq!(
            ops.handle(&owner, &change, &mut replies),
            (
                UiActionResult::ScheduleChange {
                    outcome: ScheduleChange::Changed { owed: false }
                },
                ApiOutcome::Served
            )
        );
        assert_eq!(task().as_deref(), Some("Summarize my week."));
    }

    /// A schedule's script is read back by the whole owner alone (WO-079):
    /// a caller with all that the schedule may do is refused it.
    #[test]
    fn only_the_whole_owner_reads_a_schedules_script() {
        use hatchling_core::ui::ScheduleScript;
        let dir = scratch("read-script");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let text = b"print('dry')\n".to_vec();
        let script = crate::approved_script::ProposedScript::read("/workspace/a.py", text).unwrap();
        let when = ScheduleSpec::Cron {
            expr: String::from("0 8 * * *"),
            tz: String::from("UTC"),
        };
        let now = Timestamp::now();
        let made = crate::schedule_ops::script::create(
            (&config, &key),
            &when,
            ("Rain", None),
            &script,
            now,
        );
        let ScheduleResult::Created { id } = made else {
            unreachable!("no schedule was made");
        };
        let read = UiAction::ReadScheduleScript { id };
        let mut replies = Replies::default();
        for less in [caller(&[local_send()]), caller(&[])] {
            let refused = matches!(
                ops.handle(&less, &read, &mut replies),
                (
                    UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted
                    },
                    ApiOutcome::Refused
                )
            );
            assert!(refused, "less than the whole owner read it");
        }
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let shown = matches!(
            ops.handle(&caller(&held), &read, &mut replies),
            (
                UiActionResult::ScheduleScript {
                    outcome: ScheduleScript::Script { text },
                },
                ApiOutcome::Served,
            ) if text == "print('dry')\n"
        );
        assert!(shown, "the owner wasn't shown the script");
    }

    /// Only the owner manages their goals.
    #[test]
    fn only_the_owner_manages_the_goals() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let decisions = UiAction::ListDecisions { side_chats: true };
        assert_eq!(
            ops.handle(&partial, &decisions, &mut replies).1,
            ApiOutcome::Refused
        );
        assert_eq!(
            ops.handle(&owner, &decisions, &mut replies),
            (
                UiActionResult::Decisions {
                    decisions: Vec::new()
                },
                ApiOutcome::Served
            )
        );
        let memory = UiAction::ManageMemory {
            op: KeptOp::List {
                after: None,
                chat_id: None,
            },
        };
        assert_eq!(
            ops.handle(&partial, &memory, &mut replies).1,
            ApiOutcome::Refused
        );
        assert_eq!(
            ops.handle(&owner, &memory, &mut replies),
            (
                UiActionResult::Memory {
                    outcome: hatchling_core::ui::KeptResult::Off
                },
                ApiOutcome::Served
            )
        );
        let said = UiAction::ManageSaid {
            op: SaidOp::ForgetAll,
        };
        assert_eq!(
            ops.handle(&partial, &said, &mut replies).1,
            ApiOutcome::Refused
        );
        assert_eq!(
            ops.handle(&owner, &said, &mut replies),
            (
                UiActionResult::Said {
                    outcome: hatchling_core::ui::SaidResult::Off
                },
                ApiOutcome::Served
            )
        );
        let skills = UiAction::ManageSkills { op: SkillsOp::List };
        assert_eq!(
            ops.handle(&partial, &skills, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            ops.handle(&owner, &skills, &mut replies),
            (
                UiActionResult::Skills {
                    outcome: hatchling_core::ui::SkillsResult::Off
                },
                ApiOutcome::Served
            )
        );
        let list = UiAction::ManageGoals { op: GoalOp::List };
        assert_eq!(
            ops.handle(&partial, &list, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            ops.handle(&owner, &list, &mut replies),
            (
                UiActionResult::Goals {
                    outcome: hatchling_core::ui::GoalResult::Off
                },
                ApiOutcome::Served
            )
        );
    }

    /// WO-027: only the owner decides, and a decision on a confirmation
    /// the broker doesn't have is rejected as unknown.
    #[test]
    fn only_the_owner_decides_and_an_unknown_confirmation_is_rejected() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        assert!(held.len() > 1, "{held:?}");
        let owner = caller(&held);
        let partial = caller(held.get(..1).unwrap_or_default());
        let mut replies = Replies::default();
        let decide = UiAction::Decide {
            confirmation_id: String::from("approval-none"),
            revision: 1,
            digest: String::from("00"),
            decision: Decision::Approve,
            keep: None,
        };
        assert_eq!(
            ops.handle(&partial, &decide, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::NotGranted
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            ops.handle(&owner, &decide, &mut replies),
            (
                UiActionResult::DecisionRejected {
                    confirmation_id: String::from("approval-none"),
                    reason: DecisionRejection::Unknown,
                },
                ApiOutcome::Refused
            )
        );
    }

    /// WO-055: the owner's `keep` reaches the ledger through the API, and
    /// one that can't be kept is rejected as `invalid_keep`.
    #[test]
    fn the_owners_keep_reaches_the_card_it_decides() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.vault.root = PathBuf::from("/nonexistent/hatchling-api-keep-test");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&ops.owner_grants().into_iter().collect::<Vec<_>>());
        let mut replies = Replies::default();
        let board = crate::approval_board::board(&config);
        let now = Timestamp::now().as_second();
        let card = |task: &str| {
            for words in ["Pepper is a cat.", "Uses metric."] {
                board
                    .propose_memory(
                        (
                            &crate::memory_proposal::Checked::owner(&format!("{task}: {words}")),
                            "Asked for.",
                        ),
                        None,
                        task,
                        crate::memory_keep::ProposedIn::default(),
                        now,
                    )
                    .unwrap();
            }
            let id = board.approvals().waiting(task, now, |_| true).unwrap();
            UiAction::Decide {
                confirmation_id: id.id,
                revision: id.revision,
                digest: id.digest,
                decision: Decision::Approve,
                keep: Some(vec![1]),
            }
        };
        let decide = card("t1");
        let UiAction::Decide {
            confirmation_id, ..
        } = &decide
        else {
            unreachable!("a decision");
        };
        assert_eq!(
            ops.handle(&owner, &decide, &mut replies).1,
            ApiOutcome::Served
        );
        assert_eq!(
            board.approvals().get(confirmation_id).unwrap().kept(),
            Some(&[1][..])
        );
        let UiAction::Decide {
            confirmation_id,
            revision,
            digest,
            ..
        } = card("t2")
        else {
            unreachable!("a decision");
        };
        let none = UiAction::Decide {
            confirmation_id: confirmation_id.clone(),
            revision,
            digest,
            decision: Decision::Approve,
            keep: Some(Vec::new()),
        };
        assert_eq!(
            ops.handle(&owner, &none, &mut replies),
            (
                UiActionResult::DecisionRejected {
                    confirmation_id,
                    reason: DecisionRejection::InvalidKeep,
                },
                ApiOutcome::Refused
            )
        );
    }

    #[test]
    fn actions_without_a_backend_are_refused_as_unavailable() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&ops.owner_grants().into_iter().collect::<Vec<_>>());
        let mut replies = Replies::default();
        // No backend in this build.
        let unavailable = (
            UiActionResult::Refused {
                reason: ActionRefusal::Unavailable,
            },
            ApiOutcome::Refused,
        );
        let id = || String::from("x");
        for action in [
            UiAction::OpenArtifact {
                artifact_id: id(),
                revision: 1,
            },
            UiAction::ShareArtifact {
                artifact_id: id(),
                revision: 1,
            },
            UiAction::AttachArtifact {
                chat_id: id(),
                artifact_id: id(),
                revision: 1,
            },
            UiAction::SaveFile {
                chat_id: None,
                name: id(),
                format: FileFormat::Text,
                content: FileContent::Text { text: id() },
            },
        ] {
            assert_eq!(
                ops.handle(&owner, &action, &mut replies),
                unavailable,
                "{action:?}"
            );
        }
        // Without the local channel's hub, a message has nowhere to go.
        assert_eq!(ops.handle(&owner, &send("hi"), &mut replies), unavailable);
    }

    #[test]
    fn a_message_reaches_the_agent_and_its_replies_reach_the_stream_until_the_connection_ends() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        assert!(Arc::ptr_eq(ops.bus(), &bus));
        let owner = caller(&[local_send()]);
        let bad = (
            UiActionResult::Refused {
                reason: ActionRefusal::BadRequest,
            },
            ApiOutcome::Refused,
        );
        let mut replies = Replies::default();
        let elsewhere = UiAction::SendMessage {
            chat_id: String::from("main"),
            text: String::from("hi"),
            memory: None,
        };
        assert_eq!(ops.handle(&owner, &elsewhere, &mut replies), bad);
        assert_eq!(
            ops.handle(
                &owner,
                &send(&"x".repeat(MAX_INGRESS_TEXT_BYTES + 1)),
                &mut replies
            ),
            bad
        );
        assert_eq!(hub.queued(), 0, "nothing reached the agent");
        let (accepted, outcome) = ops.handle(&owner, &send("What is on today?"), &mut replies);
        assert_eq!(outcome, ApiOutcome::Served);
        let accepted_id = if let UiActionResult::MessageAccepted { message_id } = &accepted {
            message_id.as_str()
        } else {
            ""
        };
        assert!(accepted_id.starts_with("msg-"), "{accepted:?}");
        let queued = hub.take().unwrap();
        assert_eq!(
            (queued.channel, queued.text.as_str()),
            (ChannelId::local(), "What is on today?")
        );
        let shown = format!("{replies:?}");
        assert!(shown.contains("attached: true"));
        hub.deliver(
            &Message {
                sender: SenderId(String::from("agent")),
                channel: ChannelId::local(),
                text: String::from("Two meetings."),
            },
            "s",
        )
        .unwrap();
        assert_eq!(
            chats(&bus),
            [
                (ChatAuthor::User, String::from("What is on today?")),
                (ChatAuthor::Agent, String::from("Two meetings."))
            ]
        );
        // A second message keeps the one route.
        assert_eq!(
            ops.handle(&owner, &send("Thanks."), &mut replies).1,
            ApiOutcome::Served
        );
        assert_eq!(
            hub.take().map(|msg| msg.text),
            Some(String::from("Thanks."))
        );
        // A full queue refuses, and the agent never sees the message.
        for _ in 0..hatchling_channel::MAX_QUEUED_MESSAGES {
            let _ = hub.inject(Message {
                sender: SenderId(String::new()),
                channel: ChannelId::local(),
                text: String::new(),
            });
        }
        assert_eq!(
            ops.handle(&owner, &send("one more"), &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::Unavailable
                },
                ApiOutcome::Refused
            )
        );
        // The connection ends: its route is gone.
        drop(replies);
        assert!(
            hub.deliver(
                &Message {
                    sender: SenderId(String::new()),
                    channel: ChannelId::local(),
                    text: String::from("late")
                },
                "s"
            )
            .is_err()
        );
        let shown = format!("{:?}", Replies::default());
        assert!(shown.contains("attached: false"));
    }

    /// Only the owner keeps going, in the local chat, and only when its
    /// conversation's last run stopped before it was done: then it's the
    /// owner's own message, "Keep going.", queued and shown as theirs
    /// (WO-053). Otherwise there's nothing to continue, and nothing is sent.
    #[test]
    fn only_the_owner_keeps_going_and_only_from_a_run_that_stopped() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let mut replies = Replies::default();
        let keep_going = |chat: &str| UiAction::KeepGoing {
            chat_id: chat.to_owned(),
        };
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let owner = caller(&[local_send()]);
        let nothing = (
            UiActionResult::NothingToContinue {
                chat_id: String::from(LOCAL_CHAT),
            },
            ApiOutcome::Served,
        );
        assert_eq!(
            ops.handle(&owner, &keep_going(LOCAL_CHAT), &mut replies),
            nothing
        );
        assert!(hub.take().is_none(), "nothing sent");
        hub.may_keep_going(hub.conversation(), true);
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        assert_eq!(
            ops.handle(&other, &keep_going(LOCAL_CHAT), &mut replies),
            refused(ActionRefusal::NotGranted)
        );
        assert_eq!(
            ops.handle(&owner, &keep_going("main"), &mut replies),
            refused(ActionRefusal::BadRequest)
        );
        assert!(hub.take().is_none(), "nothing sent for either");
        let (accepted, outcome) = ops.handle(&owner, &keep_going(LOCAL_CHAT), &mut replies);
        assert!(
            matches!(accepted, UiActionResult::MessageAccepted { .. }),
            "{accepted:?}"
        );
        assert_eq!(outcome, ApiOutcome::Served);
        let queued = hub.take().expect("the owner's message is queued");
        assert_eq!(queued.text, crate::chat_run::KEEP_GOING_TEXT);
        // Shown as the owner's.
        let shown: Vec<(ChatAuthor, String)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::ChatMessage(chat) = event.body {
                    Some((chat.author, chat.text))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            shown,
            [(
                ChatAuthor::User,
                String::from(crate::chat_run::KEEP_GOING_TEXT)
            )]
        );
        // Pressed again, on another device: one message is sent.
        assert_eq!(
            ops.handle(&owner, &keep_going(LOCAL_CHAT), &mut replies),
            nothing
        );
        assert!(hub.take().is_none());
        // A new conversation has nothing to continue.
        hub.may_keep_going(hub.conversation(), true);
        hub.new_conversation();
        assert_eq!(
            ops.handle(&owner, &keep_going(LOCAL_CHAT), &mut replies),
            nothing
        );
    }

    /// A press that sent nothing, as too many messages wait, leaves Keep
    /// going to be pressed again (WO-053).
    #[test]
    fn a_press_of_keep_going_not_taken_may_be_made_again() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), bus);
        let waiting = Message {
            sender: SenderId(String::from("someone")),
            channel: ChannelId::local(),
            text: String::from("wait"),
        };
        while hub.inject(waiting.clone()) == IngressEvent::Queued {}
        hub.may_keep_going(hub.conversation(), true);
        let press = UiAction::KeepGoing {
            chat_id: String::from(LOCAL_CHAT),
        };
        let mut replies = Replies::default();
        let owner = caller(&[local_send()]);
        let (refused, _) = ops.handle(&owner, &press, &mut replies);
        let unavailable = UiActionResult::Refused {
            reason: ActionRefusal::Unavailable,
        };
        assert_eq!(refused, unavailable);
        assert!(hub.take().is_some(), "one is answered");
        let (accepted, _) = ops.handle(&owner, &press, &mut replies);
        assert!(
            matches!(accepted, UiActionResult::MessageAccepted { .. }),
            "{accepted:?}"
        );
    }

    /// Only the owner pauses and resumes Hatchling (WO-070): paused, the
    /// setup says since when and why; resumed, it doesn't, and nothing was
    /// missed. With no schedule store, there's nothing to pause.
    #[test]
    fn only_the_owner_pauses_and_resumes() {
        let root = std::env::temp_dir().join(format!("hatchling-api-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut config = owner_config(root.to_str());
        config.goals.grants = Vec::new();
        let mut off = owner_config(None);
        off.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(&bus));
        let mut replies = Replies::default();
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let owner = caller(&[local_send()]);
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        for action in [UiAction::Pause {}, UiAction::Resume {}] {
            assert_eq!(
                ops.handle(&other, &action, &mut replies),
                refused(ActionRefusal::NotGranted)
            );
        }
        assert_eq!(Upkeep::here(&config, &key).paused, None, "nobody paused it");
        let before = Timestamp::now().as_second();
        let paused = ops.handle(&owner, &UiAction::Pause {}, &mut replies);
        let pause = Upkeep::here(&config, &key).paused.unwrap();
        assert_eq!(
            paused,
            (UiActionResult::Paused { pause }, ApiOutcome::Served)
        );
        assert_eq!(pause.by, PausedBy::Owner);
        assert!(pause.since >= u64::try_from(before).ok());
        assert_eq!(
            ops.handle(&owner, &UiAction::Resume {}, &mut replies),
            (
                UiActionResult::Resumed { missed: Vec::new() },
                ApiOutcome::Served
            )
        );
        assert_eq!(Upkeep::here(&config, &key).paused, None);
        let alone = Ops::new(&off, &key, &skills, None, Arc::clone(&bus));
        for action in [UiAction::Pause {}, UiAction::Resume {}] {
            assert_eq!(
                alone.handle(&owner, &action, &mut replies),
                refused(ActionRefusal::Unavailable)
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Only the owner sets after how long away Hatchling pauses itself
    /// (WO-070), in range, and the setup says it. What the owner does is
    /// their being there; what they read isn't, nor anything another
    /// caller does. With no schedule store, there's no setting.
    #[test]
    fn only_the_owner_sets_the_away_days_and_only_their_doing_is_seen() {
        let root = std::env::temp_dir().join(format!("hatchling-api-away-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(crate::config::owner_dir_of(&root));
        let mut config = owner_config(root.to_str());
        config.goals.grants = Vec::new();
        let mut off = owner_config(None);
        off.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(&bus));
        let mut replies = Replies::default();
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let owner = caller(&[local_send()]);
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        let set = |after| UiAction::SetAway { after };
        let seen = || crate::away::last_seen(&config.scheduler, &key);
        assert_eq!(Upkeep::here(&config, &key).away, Some(AwayAfter::DEFAULT));
        assert_eq!(
            ops.handle(&other, &set(AwayAfter::Never), &mut replies),
            refused(ActionRefusal::NotGranted)
        );
        assert_eq!(seen(), None, "another caller isn't the owner");
        let _ = ops.handle(&owner, &UiAction::ReadSetup {}, &mut replies);
        assert_eq!(seen(), None, "a read isn't being there");
        // Refused or not, the owner's setting is their being there.
        let before = Timestamp::now().as_second();
        for days in [0, hatchling_core::ui::MAX_AWAY_DAYS + 1] {
            assert_eq!(
                ops.handle(&owner, &set(AwayAfter::Days(days)), &mut replies),
                refused(ActionRefusal::BadRequest)
            );
        }
        assert_eq!(Upkeep::here(&config, &key).away, Some(AwayAfter::DEFAULT));
        assert!(seen().is_some_and(|at| at >= before), "{:?}", seen());
        let after = AwayAfter::Days(30);
        assert_eq!(
            ops.handle(&owner, &set(after), &mut replies),
            (UiActionResult::Away { after }, ApiOutcome::Served)
        );
        assert_eq!(Upkeep::here(&config, &key).away, Some(after));
        let alone = Ops::new(&off, &key, &skills, None, Arc::clone(&bus));
        assert_eq!(
            alone.handle(&owner, &set(after), &mut replies),
            refused(ActionRefusal::Unavailable)
        );
        assert_eq!(Upkeep::here(&off, &key).away, None);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(crate::config::owner_dir_of(&root));
    }

    /// What the chat's run had asked to do later is held as the owner stops
    /// it, not once its end is taken: the broker may be started again in
    /// between.
    #[test]
    fn stopping_the_chats_run_holds_what_it_had_asked_for() {
        use hatchling_scheduler::{OccurrenceState, Store as _};
        let root = std::env::temp_dir().join(format!("hatchling-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut config = owner_config(None);
        config.scheduler.root.clone_from(&root);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), bus);
        let cell = format!("stop-holds-{}", std::process::id());
        let mut later = hatchling_scheduler::validate(
            String::from("sch-later"),
            ScheduleSpec::Cron {
                expr: String::from("0 * * * *"),
                tz: String::from("UTC"),
            },
            String::from("check again"),
            vec![local_send()],
            String::from("local"),
            &BTreeSet::from([local_send()]),
            Timestamp::now(),
        )
        .unwrap();
        later.asked_by = Some(cell.clone());
        let store = crate::SealedScheduleStore::new(&root, &key);
        assert!(store.insert(&later).unwrap());
        let hit = crate::held_check::HeldHit::default();
        let _run = crate::run_launcher::Stoppable::new(&cell, &hit);
        crate::follow_ups::began(&cell, &hub, 0);
        let (said, _) = ops.stop_run(true, LOCAL_CHAT);
        assert!(
            matches!(said, UiActionResult::RunStopped { .. }),
            "{said:?}"
        );
        let fire = store.load().unwrap().pop().unwrap().ledger.occurrence;
        assert_eq!(
            fire.map(|fire| fire.state),
            Some(OccurrenceState::Stopped { started: false })
        );
        let _ = crate::follow_ups::ended(&cell);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Only the owner sees which schedules have a run going on, and stops one
    /// (#1584): a caller holding less than their grants gets neither, and the
    /// run goes on.
    #[test]
    fn only_the_owner_lists_and_stops_a_schedules_run() {
        let root = std::env::temp_dir().join(format!("hatchling-stop-one-{}", std::process::id()));
        let mut config = owner_config(Some(root.to_str().unwrap()));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let mut replies = Replies::default();
        let (run, hit) = (String::from("run-1"), crate::held_check::HeldHit::default());
        let _going = crate::run_launcher::Pausable::of(&root, ("sch-1", &run), &hit, false);
        let stop = UiAction::StopScheduleRun {
            schedule_id: String::from("sch-1"),
            run: run.clone(),
        };
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        for action in [&UiAction::ListScheduleRuns {}, &stop] {
            let reason = ActionRefusal::NotGranted;
            assert_eq!(
                ops.handle(&other, action, &mut replies),
                (UiActionResult::Refused { reason }, ApiOutcome::Refused)
            );
        }
        assert!(!hit.stopped(), "another caller stopped it");
        let owner = caller(&[local_send()]);
        let (listed, _) = ops.handle(&owner, &UiAction::ListScheduleRuns {}, &mut replies);
        let UiActionResult::ScheduleRuns { running, .. } = listed else {
            unreachable!("{listed:?}");
        };
        assert_eq!(running.len(), 1, "{running:?}");
        let schedule_id = String::from("sch-1");
        assert_eq!(
            ops.handle(&owner, &stop, &mut replies),
            (
                UiActionResult::ScheduleRunStopped { schedule_id, run },
                ApiOutcome::Served
            )
        );
        assert!(hit.stopped());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Only the owner sees where their schedules' runs got to, and clears it: a
    /// caller holding less than their grants gets neither, and it stays.
    #[test]
    fn only_the_owner_reads_and_clears_a_schedules_note() {
        let (config, key, _dir) = crate::run_note::tests::with_a_note("api");
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let mut replies = Replies::default();
        let schedule_id = String::from("sch-1");
        let list = UiAction::ListScheduleNotes { after: None };
        let clear = UiAction::ClearScheduleNote {
            schedule_id: schedule_id.clone(),
        };
        let owner = caller(&held_grants(&config).into_iter().collect::<Vec<_>>());
        let mut notes = |who: &Caller| {
            let (listed, _) = ops.handle(who, &list, &mut replies);
            if let UiActionResult::ScheduleNotes { notes, .. } = listed {
                return Some(notes.len());
            }
            let reason = ActionRefusal::NotGranted;
            assert_eq!(listed, UiActionResult::Refused { reason });
            None
        };
        let other = caller(&[local_send()]);
        let reason = ActionRefusal::NotGranted;
        assert_eq!(notes(&other), None);
        let refused = ops.handle(&other, &clear, &mut Replies::default());
        assert_eq!(
            refused,
            (UiActionResult::Refused { reason }, ApiOutcome::Refused)
        );
        assert_eq!(notes(&owner), Some(1));
        assert_eq!(
            ops.handle(&owner, &clear, &mut Replies::default()),
            (
                UiActionResult::ScheduleNoteCleared { schedule_id },
                ApiOutcome::Served
            )
        );
        assert_eq!(notes(&owner), Some(0));
    }

    /// A new conversation that deletes what the owner wrote in the last one
    /// takes the notes of where schedules' runs got to along, and says so when
    /// one may still be there. One that keeps it leaves them, and so does a side
    /// chat's: no schedule asked for there has any.
    #[test]
    fn a_new_conversation_that_deletes_takes_the_notes_along() {
        let (mut config, key, dir) = crate::run_note::tests::with_a_note("api-new");
        config.scheduler.conversation = dir.0.join("conversation");
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sides = SideChats::at_start(&config, &key, &hub);
        let side = sides.open("Taxes").unwrap().id;
        let bus = Arc::new(Bus::starting_at(1));
        let ops =
            Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus)).with_sides(Some(&sides));
        let owner = caller(&held_grants(&config).into_iter().collect::<Vec<_>>());
        let notes = || {
            let listed = crate::run_note::list(&config, &key, None);
            if let UiActionResult::ScheduleNotes { notes, unread, .. } = listed {
                return (!unread).then_some(notes.len());
            }
            None
        };
        let new = |chat: &str, forget| {
            let new = UiAction::NewConversation {
                chat_id: chat.to_owned(),
                idea: None,
                forget,
            };
            let done = ops.handle(&owner, &new, &mut Replies::default());
            assert_eq!(done.1, ApiOutcome::Served);
            chats(&bus).pop().map(|(_, text)| text).unwrap_or_default()
        };
        for (chat, forget) in [(LOCAL_CHAT, false), (side.as_str(), true)] {
            let _ = new(chat, forget);
            assert_eq!(notes(), Some(1), "{forget}");
        }
        assert_eq!(new(LOCAL_CHAT, true), NEW_CONVERSATION_FORGOTTEN);
        assert_eq!(notes(), Some(0));
        std::fs::remove_dir_all(&config.scheduler.notes).unwrap();
        std::fs::write(&config.scheduler.notes, b"in the way").unwrap();
        let told = format!("{NEW_CONVERSATION_FORGOTTEN} {NOTES_STAYED}");
        assert_eq!(new(LOCAL_CHAT, true), told);
        assert_eq!(new(LOCAL_CHAT, false), NEW_CONVERSATION_KEPT);
    }

    /// Only the owner stops the chat's run in flight, in the local chat:
    /// its tree is stopped, and another chat's isn't. With none in flight,
    /// there's nothing to stop (WO-051).
    #[test]
    fn only_the_owner_stops_the_chats_run_in_flight() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (hub, elsewhere) = (
            LocalHub::new(hatchling_channel::OutputGate::disabled()),
            LocalHub::new(hatchling_channel::OutputGate::disabled()),
        );
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let mut replies = Replies::default();
        let stop = |chat: &str| UiAction::StopRun {
            chat_id: chat.to_owned(),
        };
        let local = || String::from(LOCAL_CHAT);
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let owner = caller(&[local_send()]);
        assert_eq!(
            ops.handle(&owner, &stop(LOCAL_CHAT), &mut replies),
            (
                UiActionResult::NothingToStop { chat_id: local() },
                ApiOutcome::Served
            )
        );
        let (mine, theirs) = (
            format!("stop-mine-{}", std::process::id()),
            format!("stop-theirs-{}", std::process::id()),
        );
        let (hit, other_hit) = (
            crate::held_check::HeldHit::default(),
            crate::held_check::HeldHit::default(),
        );
        let _held = (
            crate::run_launcher::Stoppable::new(&mine, &hit),
            crate::run_launcher::Stoppable::new(&theirs, &other_hit),
        );
        crate::follow_ups::began(&mine, &hub, 0);
        crate::follow_ups::began(&theirs, &elsewhere, 0);
        // A caller holding less than the owner's grants can't.
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        assert_eq!(
            ops.handle(&other, &stop(LOCAL_CHAT), &mut replies),
            refused(ActionRefusal::NotGranted)
        );
        // Nor in a chat that isn't the local one.
        assert_eq!(
            ops.handle(&owner, &stop("main"), &mut replies),
            refused(ActionRefusal::BadRequest)
        );
        assert!(!hit.over(), "nothing was stopped");
        assert_eq!(
            ops.handle(&owner, &stop(LOCAL_CHAT), &mut replies),
            (
                UiActionResult::RunStopped { chat_id: local() },
                ApiOutcome::Served
            )
        );
        assert!(hit.stopped(), "the chat's run is stopped");
        assert!(!other_hit.over(), "another chat's runs on");
        // Without the local channel's hub there is no chat to stop.
        let alone = Ops::new(&config, &key, &skills, None, Arc::clone(&bus));
        assert_eq!(
            alone.handle(&owner, &stop(LOCAL_CHAT), &mut replies),
            refused(ActionRefusal::Unavailable)
        );
        let _ = (
            crate::follow_ups::ended(&mine),
            crate::follow_ups::ended(&theirs),
        );
    }

    #[test]
    fn only_the_owner_starts_a_new_conversation_and_every_app_is_told() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let mut replies = Replies::default();
        let new = |chat: &str| UiAction::NewConversation {
            chat_id: chat.to_owned(),
            idea: None,
            forget: false,
        };
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        // A caller holding less than the owner's grants can't.
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        assert_eq!(
            ops.handle(&other, &new(LOCAL_CHAT), &mut replies),
            refused(ActionRefusal::NotGranted)
        );
        // Nor in a chat that isn't the local one.
        let owner = caller(&[local_send()]);
        assert_eq!(
            ops.handle(&owner, &new("main"), &mut replies),
            refused(ActionRefusal::BadRequest)
        );
        assert_eq!(hub.conversation(), 0);
        assert!(chats(&bus).is_empty());
        // The owner can: the hub's conversation moves on, and the app is
        // told in Hatchling's words.
        assert_eq!(
            ops.handle(&owner, &new(LOCAL_CHAT), &mut replies),
            (
                UiActionResult::ConversationStarted {
                    chat_id: String::from(LOCAL_CHAT)
                },
                ApiOutcome::Served
            )
        );
        assert_eq!(hub.conversation(), 1);
        assert_eq!(
            chats(&bus),
            [(ChatAuthor::System, String::from(NEW_CONVERSATION))]
        );
        // Without the local channel's hub there is no conversation.
        let alone = Ops::new(&config, &key, &skills, None, Arc::clone(&bus));
        assert_eq!(
            alone.handle(&owner, &new(LOCAL_CHAT), &mut replies),
            refused(ActionRefusal::Unavailable)
        );
    }

    /// v29: a new conversation the owner starts for an idea they started
    /// is kept as that idea's, with a store or without. For an idea that
    /// isn't started, or isn't on the page, it starts all the same, as a
    /// conversation for nothing.
    #[test]
    fn a_new_conversation_is_kept_as_the_started_idea_it_is_for() {
        let dir = scratch("api-idea-conversation");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let owner = caller(&[local_send()]);
        let start = |config: &Config, idea: Option<&str>| {
            let ops = Ops::new(config, &key, &skills, Some(&hub), Arc::clone(&bus));
            let new = UiAction::NewConversation {
                chat_id: String::from(LOCAL_CHAT),
                idea: idea.map(str::to_owned),
                forget: false,
            };
            let mut replies = Replies::default();
            assert_eq!(
                ops.handle(&owner, &new, &mut replies).1,
                ApiOutcome::Served,
                "{idea:?}"
            );
            (hub.conversation(), hub.started_for(hub.conversation()))
        };
        let started = crate::suggestions::tests::started(&dir.0, "A run plan");
        let waiting = crate::suggestions::tests::waiting(&dir.0, "A reading list");
        assert_eq!(start(&config, Some(&waiting)), (1, None), "not started");
        assert_eq!(
            start(&config, Some("idea-none")),
            (2, None),
            "not on the page"
        );
        assert_eq!(start(&config, Some(&started)), (3, Some(started.clone())));
        assert_eq!(start(&config, None), (4, None));
        config.scheduler.conversation = dir.0.join("conversation");
        assert_eq!(start(&config, Some(&started)), (5, Some(started.clone())));
        assert_eq!(start(&config, Some(&waiting)), (6, None));
    }

    /// A side chat's new conversation that can't start says why (WO-078): the
    /// chat is gone, when it was deleted meanwhile, and else that it can't be
    /// done now, or an app would drop a chat that's still there.
    #[test]
    fn a_side_chats_new_conversation_that_fails_says_whether_its_gone() {
        use hatchling_vault::fault::{Step, fail_from, fail_no_more};
        let owner = crate::said::tests::Owner::new("api-new-side");
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let bus = Arc::new(Bus::starting_at(1));
        let sides = SideChats::at_start(&owner.config, &owner.key, &owner.hub);
        let side = sides.open("Taxes").unwrap();
        let hub = Some(&owner.hub);
        let ops = Ops::new(&owner.config, &owner.key, &skills, hub, bus).with_sides(Some(&sides));
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        let new = || ops.new_side_conversation(&side, None, false);
        assert_eq!(new().1, ApiOutcome::Served);
        fail_from(Step::TempWrite, 0, usize::MAX);
        let failed = new();
        assert!(fail_no_more(), "nothing failed");
        assert_eq!(failed, refused(ActionRefusal::Unavailable));
        assert_eq!(new().1, ApiOutcome::Served, "it's still there");
        sides.remove(&side.id, &[]).unwrap();
        assert_eq!(new(), refused(ActionRefusal::NoSuchChat));
    }

    /// WO-081: "New conversation" says what becomes of what the owner wrote:
    /// it can be found still, or, as they chose beside it, it's deleted.
    /// When some couldn't be read, it says that too.
    #[test]
    fn a_new_conversation_keeps_what_the_owner_wrote_or_deletes_it() {
        let owner = crate::said::tests::Owner::new("api-new");
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(
            &owner.config,
            &owner.key,
            &skills,
            Some(&owner.hub),
            Arc::clone(&bus),
        );
        let new = |forget| {
            let new = UiAction::NewConversation {
                chat_id: String::from(LOCAL_CHAT),
                idea: None,
                forget,
            };
            let caller = Caller::new(String::from("uid 1000"), held_grants(&owner.config));
            let done = ops.handle(&caller, &new, &mut Replies::default());
            assert_eq!(done.1, ApiOutcome::Served);
            chats(&bus).pop().map(|(_, text)| text).unwrap_or_default()
        };
        owner.sends("a", "The car is a Fiat.");
        assert_eq!(new(false), NEW_CONVERSATION_KEPT);
        owner.sends("b", "The dentist is on Friday.");
        assert_eq!(new(true), NEW_CONVERSATION_FORGOTTEN);
        assert!(owner.has_kept(&["The car is a Fiat."]));
        owner.plants("said-0", b"{");
        let told = format!("{NEW_CONVERSATION_FORGOTTEN} {MESSAGES_UNREAD}");
        assert_eq!(new(true), told);
        assert_eq!(new(false), NEW_CONVERSATION_KEPT);
        // One from before messages were kept, an earlier one's words still
        // waiting for the night.
        let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
        let mut talk = hatchling_core::conversation::Conversation::default();
        let exchange = hatchling_core::conversation::ChatExchange {
            user: String::from("Before."),
            assistant: String::from("Yes."),
        };
        talk.push(exchange, &hatchling_core::conversation::Bounds::LEAST);
        assert!(store.keep_if(|| true, &talk, None, None, None).unwrap());
        owner.new_conversation();
        owner.plants("index", br#"{"next":9,"kept":0,"slots":25}"#);
        let told = new(true);
        assert!(told.ends_with(MESSAGES_MAYBE) && told.starts_with(NEW_CONVERSATION_FORGOTTEN));
        crate::said::choose(&owner.config.scheduler, false).unwrap();
        assert_eq!(new(false), NEW_CONVERSATION);
    }

    /// WO-081: what the app puts in the owner's chat box for a suggestion
    /// is held where it may be sent: in the new conversation started for
    /// it, and in the one open as it's started. For one that isn't on the
    /// page it's held that there were some.
    #[test]
    fn what_the_app_put_in_the_chat_box_is_held_where_its_sent() {
        let owner = crate::said::tests::Owner::new("api-held");
        let dir = owner.config.scheduler.root.parent().unwrap();
        let waiting = crate::suggestions::tests::waiting(dir, "A run plan");
        let words = crate::suggestions::words_of(&owner.config, &waiting);
        assert!(words.starts_with("A run plan: "));
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(
            &owner.config,
            &owner.key,
            &skills,
            Some(&owner.hub),
            Arc::clone(&bus),
        );
        let ask = |action: &UiAction| {
            let caller = Caller::new(String::from("uid 1000"), held_grants(&owner.config));
            let done = ops.handle(&caller, action, &mut Replies::default());
            assert_eq!(done.1, ApiOutcome::Served);
        };
        let start = |id: &str| UiAction::ManageSuggestions {
            op: SuggestionOp::Start { id: id.to_owned() },
        };
        let new = |idea: Option<&str>| UiAction::NewConversation {
            chat_id: String::from(LOCAL_CHAT),
            idea: idea.map(str::to_owned),
            forget: false,
        };
        let held = || {
            let here = owner.hub.held_words(owner.hub.conversation());
            let store = ConversationStore::of(&owner.config, &owner.key).unwrap();
            assert_eq!(store.held_words(), Ok(here.clone()), "past a restart too");
            here
        };
        ask(&start("idea-none"));
        assert!(held().is_empty());
        ask(&start(&waiting));
        assert_eq!(held(), [words.as_str()]);
        ask(&new(None));
        assert!(held().is_empty());
        ask(&new(Some(&waiting)));
        assert_eq!(held(), [words.as_str()]);
        ask(&new(Some("idea-none")));
        assert_eq!(held(), [""]);
        // One the owner kept from a chat, and in the conversation open.
        let quote = "> Pay the deposit today";
        let here = owner.hub.conversation();
        let run = String::from("run-1");
        owner
            .hub
            .offer(run.clone(), quote.to_owned(), String::new(), here);
        ask(&UiAction::ManageSuggestions {
            op: SuggestionOp::Keep { run },
        });
        let words = format!("{}: {quote}", crate::suggestions::KEPT_TITLE);
        assert!(!crate::said::others_words(&words));
        let page = crate::suggestions::handle(&owner.config, Some(&owner.hub), &SuggestionOp::List);
        let hatchling_core::ui::SuggestionResult::Listed { suggestions, .. } = page else {
            unreachable!("no page");
        };
        let card = suggestions.iter().find(|card| card.summary == quote);
        ask(&start(&card.unwrap().suggestion_id));
        assert!(held().contains(&words));
        assert!(owner.hub.takes_put(here), "the next one sent is held whole");
    }

    /// An idea started again isn't answered by the run it was started for
    /// before, which is still at work: not while the owner's app asks for
    /// its new conversation, nor when that one can't start. One started for
    /// another idea is still that one's.
    #[test]
    fn an_idea_started_again_is_not_answered_by_the_run_before() {
        use hatchling_core::ui::{SuggestionResult, SuggestionState};
        const RUN: &str = "run-0123456789abcdef01234567";
        let dir = scratch("api-idea-again");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = Vec::new();
        config.scheduler.conversation = dir.0.join("conversation");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let owner = caller(&[local_send()]);
        let ask = |config: &Config, action: UiAction| {
            let ops = Ops::new(config, &key, &skills, Some(&hub), Arc::clone(&bus));
            ops.handle(&owner, &action, &mut Replies::default())
        };
        let manage = |op| UiAction::ManageSuggestions { op };
        let new = |idea: &str| UiAction::NewConversation {
            chat_id: String::from(LOCAL_CHAT),
            idea: Some(idea.to_owned()),
            forget: false,
        };
        let states = || {
            let UiActionResult::Suggestions {
                outcome: SuggestionResult::Listed { suggestions },
            } = ask(&config, manage(SuggestionOp::List)).0
            else {
                unreachable!("the ideas are listed");
            };
            suggestions
                .into_iter()
                .map(|kept| (kept.title, (kept.state, kept.answered_in.is_some())))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let stands = |title: &str| states().get(title).copied();
        let plan = crate::suggestions::tests::started(&dir.0, "A run plan");
        let list = crate::suggestions::tests::started(&dir.0, "A reading list");
        assert_eq!(ask(&config, new(&plan)).1, ApiOutcome::Served);
        // Another idea started doesn't take the conversation from this one.
        let _ = ask(&config, manage(SuggestionOp::Start { id: list }));
        assert_eq!(hub.started_for(1), Some(plan.clone()));
        // The run works on; the owner starts the idea again.
        let again = ask(&config, manage(SuggestionOp::Start { id: plan.clone() }));
        assert_eq!(again.1, ApiOutcome::Served);
        assert!(!crate::suggestions::conversation_answered(
            &config,
            &hub,
            1,
            Some(RUN)
        ));
        assert_eq!(
            stands("A run plan"),
            Some((SuggestionState::Started, false))
        );
        // Its new conversation can't start: the old one is still open.
        std::fs::write(dir.0.join("file"), b"").unwrap();
        let mut broken = config.clone();
        broken.scheduler.conversation = dir.0.join("file").join("conversation");
        assert_eq!(ask(&broken, new(&plan)).1, ApiOutcome::Refused);
        assert_eq!(hub.conversation(), 1);
        assert!(!crate::suggestions::conversation_answered(
            &config,
            &hub,
            1,
            Some(RUN)
        ));
        assert_eq!(
            stands("A run plan"),
            Some((SuggestionState::Started, false))
        );
        // Started, the new one answers it.
        assert_eq!(ask(&config, new(&plan)).1, ApiOutcome::Served);
        assert!(crate::suggestions::conversation_answered(
            &config,
            &hub,
            2,
            Some(RUN)
        ));
        assert_eq!(
            stands("A run plan"),
            Some((SuggestionState::Answered, true))
        );
    }

    /// `result` as it's sent, each part in a frame, and put back together:
    /// how many parts there were.
    fn sent_whole(result: &UiActionResult) -> usize {
        use hatchling_core::ui::parts::Parts;
        let frames = crate::api::answer_frames("r".repeat(64), result.clone());
        let count = frames.len();
        let mut got = Parts::default();
        for frame in frames {
            assert!(hatchling_core::fits_one_frame(&frame));
            if let Some(whole) = got.take(&"r".repeat(64), frame) {
                assert_eq!(&whole, result);
                return count;
            }
        }
        unreachable!("the answer has no end");
    }

    /// `records` kept at `path`, a line each, as the broker keeps them.
    fn keep_lines<T: serde::Serialize>(path: &Path, records: impl Iterator<Item = T>) {
        let mut text = String::new();
        for record in records {
            text.push_str(&serde_json::to_string(&record).unwrap());
            text.push('\n');
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// An Ideas page at the most and longest that's kept, and more goals of
    /// the longest than a frame holds, each come whole: every card, and
    /// every goal, the closed ones too.
    #[test]
    fn the_longest_ideas_and_goals_are_sent_whole() {
        use hatchling_core::ui::{GoalResult, GoalState, SuggestionResult};
        let dir = scratch("api-long-lists");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.root = dir.0.join("goals");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let ask = |action: UiAction| ops.handle(&owner, &action, &mut Replies::default()).0;

        let page = crate::suggestions::tests::full_page(&config, 2);
        assert_eq!(page.len(), crate::suggestions::MAX_KEPT);
        let ideas = ask(UiAction::ManageSuggestions {
            op: SuggestionOp::List,
        });
        assert!(sent_whole(&ideas) > 1);
        assert_eq!(
            ideas,
            UiActionResult::Suggestions {
                outcome: SuggestionResult::Listed { suggestions: page }
            }
        );

        let mut last = String::new();
        for each in 0..20 {
            let created = ask(UiAction::ManageGoals {
                op: GoalOp::Create {
                    title: "t".repeat(hatchling_goals::MAX_TITLE_BYTES),
                    detail: "d".repeat(hatchling_goals::MAX_DETAIL_BYTES),
                    category: None,
                },
            });
            let UiActionResult::Goals {
                outcome: GoalResult::Saved { goal },
            } = created
            else {
                unreachable!("goal {each} is made");
            };
            last = goal.id;
        }
        let _ = ask(UiAction::ManageGoals {
            op: GoalOp::Close {
                id: last,
                achieved: true,
            },
        });
        let listed = ask(UiAction::ManageGoals { op: GoalOp::List });
        assert!(sent_whole(&listed) > 1);
        let UiActionResult::Goals {
            outcome: GoalResult::Listed { goals },
        } = listed
        else {
            unreachable!("the goals are listed");
        };
        assert_eq!(goals.len(), 20);
        assert_eq!(
            goals.last().map(|goal| goal.state),
            Some(GoalState::Achieved)
        );
    }

    /// The Feed, the decisions and the covered requests, at the most each
    /// keeps and as long as a run writes, a log holds and an address is,
    /// each come whole, the newest first.
    #[test]
    fn the_longest_logs_are_sent_whole() {
        use hatchling_core::ui::{
            ConfirmationField, CoveredRecord, CoveredVia, Decision, DecisionRecord, FeedPost,
            FieldSource, GrantScope,
        };
        let dir = scratch("api-long-logs");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.web.grants = dir.0.join("sites");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let held: Vec<ScheduleGrant> = ops.owner_grants().into_iter().collect();
        let owner = caller(&held);
        let ask = |action: UiAction| ops.handle(&owner, &action, &mut Replies::default()).0;
        let at = String::from("2026-12-01T08:00:00Z");

        let posts: Vec<FeedPost> = (0..crate::kept_log::MAX_KEPT)
            .map(|each| FeedPost {
                post_id: format!("post-{each:024}"),
                written_at: at.clone(),
                text: "\"".repeat(crate::run_launcher::MAX_RUN_OUTPUT_BYTES),
            })
            .collect();
        keep_lines(&config.scheduler.feed_log(), posts.iter());
        let feed = ask(UiAction::ReadFeed {});
        assert!(sent_whole(&feed) > 1);
        assert_eq!(
            feed,
            UiActionResult::Feed {
                posts: posts.into_iter().rev().collect()
            }
        );

        let decisions: Vec<DecisionRecord> = (0..crate::kept_log::MAX_KEPT)
            .map(|each| DecisionRecord {
                confirmation_id: format!("req-{each}"),
                summary: String::from("Remember these about you?"),
                fields: vec![
                    ConfirmationField {
                        label: String::from("What it would remember"),
                        value: "v".repeat(8000),
                        source: FieldSource::Agent,
                        code: false,
                    };
                    crate::approval_board::MAX_BATCH
                ],
                decision: Decision::Approve,
                decided_at: at.clone(),
                chat_id: None,
                apart: false,
            })
            .collect();
        keep_lines(&config.scheduler.decisions_log(), decisions.iter());
        let listed = ask(UiAction::ListDecisions { side_chats: true });
        assert!(sent_whole(&listed) > 1);
        assert_eq!(
            listed,
            UiActionResult::Decisions {
                decisions: decisions.into_iter().rev().collect()
            }
        );

        let covered: Vec<CoveredRecord> = (0..crate::covered::MAX_KEPT)
            .map(|each| CoveredRecord {
                key: String::from("web.visit:https://a.example"),
                scope: GrantScope::Always,
                url: Some("u".repeat(hatchling_egress::web::MAX_URL_BYTES)),
                via: CoveredVia::Browser,
                task: format!("run-{each:024}"),
                count: 1,
                at: at.clone(),
            })
            .collect();
        keep_lines(&crate::covered::log_path(&config).unwrap(), covered.iter());
        let listed = ask(UiAction::ListCovered {});
        assert!(sent_whole(&listed) > 1);
        assert_eq!(
            listed,
            UiActionResult::Covered {
                covered: covered.into_iter().rev().collect()
            }
        );
    }

    /// A new conversation whose last one's traces couldn't all be removed
    /// says so, and the next one, once they could, doesn't (#1427).
    #[test]
    fn a_new_conversation_says_when_traces_are_left() {
        use crate::conversation_store::tests::running;
        use crate::trace_store::{TraceStore, run_name, tests::Stuck};
        let dir = scratch("api-traces-left");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = Vec::new();
        config.scheduler.trace = dir.0.join("schedules.trace");
        let key = running(&config, &MasterKey::generate().unwrap());
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let traces = TraceStore::of(&config, &key).unwrap();
        let mut recorded = crate::run_trace::Recorder::default();
        recorded.call(b"ask", Some((200, b"said")), 1000, 1001);
        traces
            .keep("run-a", Some(LOCAL_CHAT), 1000, recorded, 1001)
            .unwrap();
        let new = || {
            let new = UiAction::NewConversation {
                chat_id: String::from(LOCAL_CHAT),
                idea: None,
                forget: false,
            };
            let done = ops.handle(&caller(&[local_send()]), &new, &mut Replies::default());
            assert_eq!(done.1, ApiOutcome::Served);
            chats(&bus).pop().map(|(_, text)| text)
        };
        let stuck = Stuck::request_of(&config, &run_name("run-a", 1000));
        let left = format!("{NEW_CONVERSATION} {TRACES_STAYED}");
        assert_eq!(new(), Some(left));
        assert_eq!(traces.list().unwrap().len(), 1);
        stuck.frees();
        assert_eq!(new(), Some(String::from(NEW_CONVERSATION)));
        assert_eq!(traces.list().unwrap(), []);
    }

    /// A message sent is kept sealed while it waits its turn (#1193): held
    /// as what waited, were Hatchling to stop now.
    #[test]
    fn a_message_sent_is_kept_while_it_waits() {
        let scratch = scratch("api-send-waits");
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        config.scheduler.conversation = scratch.0.join("conversation");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let ops = Ops::new(
            &config,
            &key,
            &skills,
            Some(&hub),
            Arc::new(Bus::starting_at(1)),
        );
        let mut replies = Replies::default();
        let (accepted, _) = ops.handle(
            &caller(&[local_send()]),
            &send("sort my notes"),
            &mut replies,
        );
        assert!(
            matches!(accepted, UiActionResult::MessageAccepted { .. }),
            "{accepted:?}"
        );
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said),
            Some(vec![String::from("sort my notes")])
        );
    }

    /// WO-026: with a store, what was kept is removed before the hub moves
    /// on; one that can't be removed starts nothing, and the owner is told.
    #[test]
    fn a_new_conversation_removes_what_was_kept_first() {
        let scratch = scratch("api-new-conversation");
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        config.scheduler.conversation = scratch.0.join("conversation");
        config.scheduler.library = scratch.0.join("library");
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let mut replies = Replies::default();
        let new = UiAction::NewConversation {
            chat_id: String::from(LOCAL_CHAT),
            idea: None,
            forget: false,
        };
        let owner = caller(&[local_send()]);
        let store = ConversationStore::of(&config, &key).unwrap();
        let mut kept = hatchling_core::conversation::Conversation::default();
        kept.push(
            hatchling_core::conversation::ChatExchange {
                user: String::from("q0"),
                assistant: String::from("a0"),
            },
            &hatchling_core::conversation::Bounds::LEAST,
        );
        assert!(store.keep_if(|| true, &kept, None, None, None).unwrap());
        // Giving files is off for the conversation, and it has given some.
        let library = crate::library::Library::of(&config, &key).unwrap();
        library.keep("a.txt", b"x", "now").unwrap().unwrap();
        library.turn_off().unwrap();
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        assert_eq!(ops.handle(&owner, &new, &mut replies).1, ApiOutcome::Served);
        assert_eq!(hub.conversation(), 1);
        // The new conversation gives files again, from none; what was
        // given stays.
        assert_eq!(library.standing().unwrap(), (0, false));
        assert_eq!(library.files().unwrap().len(), 1);
        assert_eq!(
            store.resume().unwrap(),
            hatchling_core::conversation::Conversation::default()
        );
        // A new conversation that couldn't start leaves the Library as it
        // was: off, for the conversation still open.
        library.turn_off().unwrap();
        let mut broken = config.clone();
        std::fs::write(scratch.0.join("file"), b"").unwrap();
        broken.scheduler.conversation = scratch.0.join("file").join("conversation");
        let ops = Ops::new(&broken, &key, &skills, Some(&hub), Arc::clone(&bus));
        let mut replies = Replies::default();
        assert_eq!(
            ops.handle(&owner, &new, &mut replies),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::Unavailable
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(hub.conversation(), 1);
        assert_eq!(library.standing().unwrap(), (0, true));
        assert_eq!(
            chats(&bus),
            [(ChatAuthor::System, String::from(NEW_CONVERSATION_KEPT))]
        );
        // A Library that can't be told refuses the new conversation: the
        // chat stays where it was, so nothing given after is grouped with
        // the last (WO-043).
        crate::library::tests::damage_state(&library);
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        assert_eq!(
            ops.handle(&owner, &new, &mut Replies::default()).1,
            ApiOutcome::Refused
        );
        assert_eq!(hub.conversation(), 1);
        assert_eq!(chats(&bus).len(), 1);
    }

    /// An install with a Library (WO-041), for the owner's app.
    struct Shelf {
        config: Config,
        key: MasterKey,
        skills: Skills,
        bus: Arc<Bus>,
        _scratch: crate::api_auth::tests::Scratch,
    }

    impl Shelf {
        fn new(name: &str) -> Self {
            let scratch = scratch(name);
            let mut config = owner_config(Some("/srv/hatchling/schedules"));
            config.goals.grants = Vec::new();
            config.scheduler.library = scratch.0.join("library");
            Self {
                config,
                key: MasterKey::generate().unwrap(),
                skills: Skills::load(&SkillConfig::disabled()).unwrap(),
                bus: Arc::new(Bus::starting_at(1)),
                _scratch: scratch,
            }
        }

        fn ops(&self) -> Ops<'_> {
            Ops::new(
                &self.config,
                &self.key,
                &self.skills,
                None,
                Arc::clone(&self.bus),
            )
        }

        fn library(&self) -> crate::library::Library<'_> {
            crate::library::Library::of(&self.config, &self.key).unwrap()
        }

        fn keep(&self, name: &str, bytes: &[u8]) -> crate::library::KeptItem {
            self.library()
                .keep(name, bytes, "2026-11-17T00:00:00Z")
                .unwrap()
                .unwrap()
        }
    }

    /// A connection's replies, its downloads held apart from every other
    /// test's.
    fn connection(holding: &'static crate::file_out::Holding) -> Replies<'static> {
        Replies::default().holding_in(holding)
    }

    const fn not_out(reason: FileOutRefusal) -> (UiActionResult, ApiOutcome) {
        (
            UiActionResult::FileOutRefused { reason },
            ApiOutcome::Served,
        )
    }

    fn begun(answer: (UiActionResult, ApiOutcome)) -> (String, LibraryFile, u32) {
        let (
            UiActionResult::FileOutBegun {
                download_id,
                file,
                parts,
            },
            ApiOutcome::Served,
        ) = answer
        else {
            unreachable!("not begun: {answer:?}");
        };
        (download_id, file, parts)
    }

    fn part(download_id: &str, seq: u32) -> UiAction {
        UiAction::FileOutPart {
            download_id: download_id.to_owned(),
            seq,
        }
    }

    impl Shelf {
        /// Keeps `files`, each a path and its bytes, as the folder `name`.
        fn keep_folder(&self, name: &str, files: &[(&str, &[u8])]) -> crate::library::KeptItem {
            let library = self.library();
            let conversation = library.conversation().unwrap();
            let bytes = files
                .iter()
                .map(|(_, bytes)| u64::try_from(bytes.len()).unwrap())
                .sum();
            let claim = crate::library::Claim::folder(u64::try_from(files.len()).unwrap(), bytes);
            let spent = library.spend(&claim, conversation).unwrap().unwrap();
            library
                .keep_folder_spent(
                    name,
                    files,
                    hatchling_core::LeftOut {
                        links: 1,
                        mounts: 0,
                        others: 0,
                    },
                    "2026-11-18T00:00:00Z",
                    spent,
                    crate::library::tests::REPLY,
                )
                .unwrap()
                .unwrap()
        }
    }

    /// A folder is listed with its group and counts, its list read a page
    /// at a time, a file of it read out by its place to its own hash, and
    /// it is removed as an item (v8, WO-043).
    #[test]
    fn a_folder_is_listed_and_its_list_read_a_page_at_a_time() {
        let shelf = Shelf::new("api-library-folder");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let file = shelf.keep("a.txt", b"abc");
        let folder = shelf.keep_folder("site", &[("index.html", b"<p>"), ("a/b.css", b"b {}")]);
        let mut replies = connection(crate::file_out::own());
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        let (
            UiActionResult::Library {
                files,
                folders,
                standing,
                ..
            },
            ApiOutcome::Served,
        ) = ask(UiAction::ListLibrary {})
        else {
            unreachable!("not listed");
        };
        assert_eq!(files, [shown(file.clone())]);
        assert_eq!(
            folders,
            [LibraryFolder {
                id: folder.id.clone(),
                name: String::from("site"),
                files: 2,
                bytes: 7,
                sha256: folder.sha256.clone(),
                kept_at: String::from("2026-11-18T00:00:00Z"),
                conversation: 0,
                reply: Some(String::from(crate::library::tests::REPLY)),
                left_out: hatchling_core::LeftOut {
                    links: 1,
                    mounts: 0,
                    others: 0,
                },
            }]
        );
        assert_eq!(
            (standing.files, standing.bytes, standing.files_in_all),
            (2, 10, 3)
        );
        assert_eq!(
            (standing.given, standing.read, standing.conversation),
            (2, 10, 0)
        );
        // Its list, a page from a place, held to its count.
        let page = |from| UiAction::ListFolder {
            id: folder.id.clone(),
            from,
        };
        assert_eq!(
            ask(page(0)),
            (
                UiActionResult::Folder {
                    id: folder.id.clone(),
                    from: 0,
                    total: 2,
                    entries: vec![
                        FolderEntry {
                            path: String::from("index.html"),
                            bytes: 3,
                            sha256: hex_of(b"<p>"),
                        },
                        FolderEntry {
                            path: String::from("a/b.css"),
                            bytes: 4,
                            sha256: hex_of(b"b {}"),
                        },
                    ],
                },
                ApiOutcome::Served
            )
        );
        let (UiActionResult::Folder { entries, .. }, _) = ask(page(1)) else {
            unreachable!("no page from 1");
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(ask(page(2)), not_out(FileOutRefusal::OutOfRange));
        let file_page = UiAction::ListFolder {
            id: file.id,
            from: 0,
        };
        assert_eq!(ask(file_page), not_out(FileOutRefusal::NotAFolder));
        let none = UiAction::ListFolder {
            id: "0".repeat(64),
            from: 0,
        };
        assert_eq!(ask(none), not_out(FileOutRefusal::Gone));
    }

    /// The standing is the open conversation's, and each item says the
    /// conversation it came from.
    #[test]
    fn the_standing_and_each_item_say_their_conversation() {
        let shelf = Shelf::new("api-library-conversation");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        shelf.keep("a.txt", b"abc");
        let mut replies = connection(crate::file_out::own());
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        // The standing is the open conversation's: a new one has given and
        // read nothing, and says its own number.
        shelf.library().new_conversation().unwrap();
        let (UiActionResult::Library { standing, .. }, ApiOutcome::Served) =
            ask(UiAction::ListLibrary {})
        else {
            unreachable!("not listed");
        };
        assert_eq!(
            (standing.given, standing.read, standing.conversation),
            (0, 0, 1)
        );
        // An item kept in it says so.
        shelf.keep("b.txt", b"d");
        let (UiActionResult::Library { files, .. }, ApiOutcome::Served) =
            ask(UiAction::ListLibrary {})
        else {
            unreachable!("not listed");
        };
        let said: Vec<(&str, u64)> = files
            .iter()
            .map(|listed| (listed.name.as_str(), listed.conversation))
            .collect();
        assert_eq!(said, [("b.txt", 1), ("a.txt", 0)]);
    }

    /// What the open conversation gave and was removed is listed, so its
    /// chat says so after a restart; an item another conversation gave
    /// isn't.
    #[test]
    fn what_the_open_conversation_gave_and_was_removed_is_listed() {
        let shelf = Shelf::new("api-library-removed");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let old = shelf.keep("old.txt", b"x");
        shelf.library().new_conversation().unwrap();
        let gone = shelf.keep("gone.txt", b"abc");
        let mut replies = connection(crate::file_out::own());
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        for id in [&old.id, &gone.id] {
            let remove = UiAction::RemoveLibraryFile { id: id.clone() };
            assert!(matches!(
                ask(remove).0,
                UiActionResult::LibraryFileRemoved { .. }
            ));
        }
        let (UiActionResult::Library { removed, .. }, ApiOutcome::Served) =
            ask(UiAction::ListLibrary {})
        else {
            unreachable!("not listed");
        };
        assert_eq!(
            removed,
            [hatchling_core::ui::LibraryRemoved {
                id: gone.id,
                name: String::from("gone.txt"),
                folder: false,
                files: 1,
                bytes: 3,
                reply: String::from(crate::library::tests::REPLY),
            }]
        );
    }

    /// A file of a folder is read out by its place, to its own hash; and
    /// the folder is removed as an item, a copy being read going with it.
    #[test]
    fn a_folders_file_is_read_out_by_its_place_and_the_folder_removed() {
        use base64::Engine as _;
        let shelf = Shelf::new("api-library-folder-out");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let file = shelf.keep("a.txt", b"abc");
        let folder = shelf.keep_folder("site", &[("index.html", b"<p>"), ("a/b.css", b"b {}")]);
        let mut replies = connection(crate::file_out::own());
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        // A file of it, by its place; a folder isn't a file, nor a file a
        // folder, and a place past its files is refused unread.
        let begin = |id: &str, file| UiAction::BeginFileOut {
            id: id.to_owned(),
            file,
        };
        // A begun download is let go by the next begin, refused or not.
        let (UiActionResult::FileOutBegun { download_id, .. }, _) = ask(begin(&file.id, None))
        else {
            unreachable!("not begun");
        };
        assert_eq!(
            ask(begin(&folder.id, None)),
            not_out(FileOutRefusal::AFolder)
        );
        assert_eq!(
            ask(part(&download_id, 0)),
            not_out(FileOutRefusal::UnknownDownload)
        );
        assert_eq!(
            ask(begin(&file.id, Some(0))),
            not_out(FileOutRefusal::NotAFolder)
        );
        assert_eq!(
            ask(begin(&folder.id, Some(2))),
            not_out(FileOutRefusal::OutOfRange)
        );
        let (
            UiActionResult::FolderFileOutBegun {
                download_id,
                id,
                file: place,
                path,
                bytes,
                sha256,
                parts,
            },
            ApiOutcome::Served,
        ) = ask(begin(&folder.id, Some(1)))
        else {
            unreachable!("not begun");
        };
        assert_eq!(
            (id.as_str(), place, path.as_str(), bytes, sha256, parts),
            (folder.id.as_str(), 1, "a/b.css", 4, hex_of(b"b {}"), 1)
        );
        let (UiActionResult::FileOutPartRead { data, .. }, ApiOutcome::Served) =
            ask(part(&download_id, 0))
        else {
            unreachable!("no part");
        };
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap(),
            b"b {}"
        );
        // Removed as an item: a copy being read goes with it.
        let (download_id, ..) = match ask(begin(&folder.id, Some(0))) {
            (UiActionResult::FolderFileOutBegun { download_id, .. }, _) => (download_id, ()),
            other => unreachable!("not begun: {other:?}"),
        };
        assert!(matches!(
            ask(UiAction::RemoveLibraryFile { id: folder.id }),
            (
                UiActionResult::LibraryFileRemoved { .. },
                ApiOutcome::Served
            )
        ));
        assert_eq!(
            ask(part(&download_id, 0)),
            not_out(FileOutRefusal::UnknownDownload)
        );
        assert_eq!(shelf.library().items().unwrap(), [file]);
    }

    /// An item kept before items were grouped is listed with no reply.
    #[test]
    fn an_item_kept_before_groups_is_listed_with_no_reply() {
        let shelf = Shelf::new("api-library-old");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let kept = shelf.keep("a.txt", b"abc");
        shelf
            .library()
            .pretend_index(&vec![crate::library::KeptItem {
                reply: String::new(),
                ..kept
            }]);
        let mut replies = connection(crate::file_out::own());
        let (UiActionResult::Library { files, .. }, ApiOutcome::Served) =
            ops.handle(&owner, &UiAction::ListLibrary {}, &mut replies)
        else {
            unreachable!("not listed");
        };
        assert_eq!(files.first().map(|file| file.reply.clone()), Some(None));
    }

    /// A page of the longest paths the Library keeps, and a list of the
    /// most items it keeps said at their longest, each fit one frame: by
    /// the Library's own bounds.
    #[test]
    fn the_librarys_largest_answers_fit_one_frame() {
        use crate::library::{CONVERSATIONS, FILE_BYTES, LIBRARY_ITEMS, NAME_BYTES, PATH_BYTES};
        let entry = FolderEntry {
            path: "p".repeat(PATH_BYTES),
            bytes: FILE_BYTES,
            sha256: "f".repeat(64),
        };
        let page = UiActionResult::Folder {
            id: "f".repeat(64),
            from: u32::MAX,
            total: u32::MAX,
            entries: vec![entry; usize::try_from(FOLDER_PAGE).unwrap()],
        };
        let reply = |result| hatchling_core::ui::UiResponse::ActionResult {
            request_id: String::from("request-1"),
            result,
        };
        assert!(hatchling_core::fits_one_frame(&reply(page)));
        let folder = LibraryFolder {
            id: "f".repeat(64),
            name: "n".repeat(NAME_BYTES),
            files: u32::MAX,
            bytes: u64::MAX,
            sha256: "f".repeat(64),
            kept_at: "\"".repeat(40),
            conversation: CONVERSATIONS,
            reply: Some(String::from(crate::library::tests::REPLY)),
            left_out: hatchling_core::LeftOut {
                links: u32::MAX,
                mounts: u32::MAX,
                others: u32::MAX,
            },
        };
        let library = UiActionResult::Library {
            files: Vec::new(),
            folders: vec![folder; LIBRARY_ITEMS],
            removed: Vec::new(),
            standing: LibraryStanding {
                files: u32::MAX,
                file_limit: u32::MAX,
                bytes: u64::MAX,
                byte_limit: u64::MAX,
                given: u32::MAX,
                given_limit: u32::MAX,
                off: false,
                files_in_all: u32::MAX,
                files_in_all_limit: u32::MAX,
                read: u64::MAX,
                read_limit: u64::MAX,
                conversation: CONVERSATIONS,
            },
        };
        assert!(hatchling_core::fits_one_frame(&reply(library)));
    }

    /// A copy held for an item the Library no longer keeps, as one removed
    /// while it was read, is let go at once; one still kept is held.
    #[test]
    fn a_copy_of_an_item_removed_while_it_was_read_is_let_go() {
        let shelf = Shelf::new("api-library-race");
        let kept = shelf.keep("a.txt", b"abc");
        let library = shelf.library();
        let replies = connection(crate::file_out::own());
        let removed = "0".repeat(64);
        for (id, held) in [(kept.id.as_str(), true), (removed.as_str(), false)] {
            let download_id = format!("out-{held}");
            let bytes = zeroize::Zeroizing::new(b"abc".to_vec());
            let expected = if held {
                Ok(1)
            } else {
                Err(FileOutRefusal::Gone)
            };
            assert_eq!(
                hold(&library, (&download_id, id), bytes, &replies),
                expected
            );
            assert_eq!(
                replies
                    .holding()
                    .part(&download_id, 0, Instant::now())
                    .is_ok(),
                held,
                "{id}"
            );
        }
    }

    /// SHA-256 of `bytes`, in lowercase hex.
    fn hex_of(bytes: &[u8]) -> String {
        use sha2::Digest as _;
        use std::fmt::Write as _;
        sha2::Sha256::digest(bytes)
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            })
    }

    /// The largest folder the agent can give is read through the API
    /// whole: every page of its list, and every file to its own hash.
    #[test]
    fn the_largest_folder_is_read_whole_through_the_api() {
        use base64::Engine as _;
        let shelf = Shelf::new("api-library-largest");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let paths: Vec<String> = (0..512)
            .map(|n| format!("d{}/f{n:03}.txt", n % 7))
            .collect();
        let bodies: Vec<Vec<u8>> = (0..512_u32).map(|n| n.to_le_bytes().repeat(3)).collect();
        let files: Vec<(&str, &[u8])> = paths
            .iter()
            .zip(&bodies)
            .map(|(path, body)| (path.as_str(), body.as_slice()))
            .collect();
        let folder = shelf.keep_folder("large", &files);
        let mut replies = connection(crate::file_out::own());
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        let mut listed = Vec::new();
        let mut from = 0;
        while from < 512 {
            let (UiActionResult::Folder { entries, total, .. }, ApiOutcome::Served) =
                ask(UiAction::ListFolder {
                    id: folder.id.clone(),
                    from,
                })
            else {
                unreachable!("no page from {from}");
            };
            assert_eq!(total, 512);
            assert!(entries.len() <= usize::try_from(FOLDER_PAGE).unwrap());
            from += u32::try_from(entries.len()).unwrap();
            listed.extend(entries);
        }
        assert_eq!(
            listed
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            paths.iter().map(String::as_str).collect::<Vec<_>>()
        );
        for (n, entry) in (0_u32..).zip(&listed) {
            let (
                UiActionResult::FolderFileOutBegun {
                    download_id,
                    path,
                    sha256,
                    ..
                },
                ApiOutcome::Served,
            ) = ask(UiAction::BeginFileOut {
                id: folder.id.clone(),
                file: Some(n),
            })
            else {
                unreachable!("{n} not begun");
            };
            let (UiActionResult::FileOutPartRead { data, .. }, ApiOutcome::Served) =
                ask(part(&download_id, 0))
            else {
                unreachable!("{n}: no part");
            };
            assert_eq!((&path, &sha256), (&entry.path, &entry.sha256), "{n}");
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap();
            assert_eq!(hex_of(&bytes), entry.sha256, "{n}");
            assert_eq!(Some(&bytes), bodies.get(usize::try_from(n).unwrap()), "{n}");
        }
    }

    #[test]
    fn the_library_is_listed_and_a_file_read_out_whole_in_order() {
        use base64::Engine as _;
        let shelf = Shelf::new("api-library");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let size = usize::try_from(FILE_IN_PART_BYTES).unwrap() * 2 + 3;
        let bytes: Vec<u8> = (0..size)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        let a = shelf.keep("a.txt", &bytes);
        let empty = shelf.keep("empty.bin", b"");
        let mut replies = connection(crate::file_out::own());
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        let (
            UiActionResult::Library {
                files, standing, ..
            },
            ApiOutcome::Served,
        ) = ask(UiAction::ListLibrary {})
        else {
            unreachable!("not listed");
        };
        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["empty.bin", "a.txt"]);
        assert_eq!(files.last().map(|file| &file.sha256), Some(&a.sha256));
        assert_eq!(
            standing,
            LibraryStanding {
                files: 2,
                file_limit: 64,
                bytes: u64::try_from(size).unwrap(),
                byte_limit: 256 * 1024 * 1024,
                given: 2,
                given_limit: 16,
                off: false,
                files_in_all: 2,
                files_in_all_limit: 4096,
                read: u64::try_from(size).unwrap(),
                read_limit: 128 * 1024 * 1024,
                conversation: 0,
            }
        );
        let (download_id, file, parts) = begun(ask(UiAction::BeginFileOut {
            id: a.id,
            file: None,
        }));
        assert_eq!(
            (file.name.as_str(), file.bytes, parts),
            ("a.txt", a.bytes, 3)
        );
        let mut read = Vec::new();
        for seq in 0..parts {
            let asked = ask(part(&download_id, seq));
            let (UiActionResult::FileOutPartRead { data, .. }, ApiOutcome::Served) = asked else {
                unreachable!("part {seq}: {asked:?}");
            };
            read.extend(
                base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap(),
            );
        }
        assert_eq!(read, bytes);
        assert_eq!(
            ask(part(&download_id, parts)),
            not_out(FileOutRefusal::UnknownDownload),
            "the copy was held after its last part"
        );
        // A file of no bytes is no parts; one the Library doesn't keep, gone.
        assert_eq!(
            begun(ask(UiAction::BeginFileOut {
                id: empty.id,
                file: None
            }))
            .2,
            0
        );
        assert_eq!(
            ask(UiAction::BeginFileOut {
                id: "0".repeat(64),
                file: None
            }),
            not_out(FileOutRefusal::Gone)
        );
    }

    /// A damaged file is said damaged; one removed is said gone, every app
    /// is told once, and a copy of it being read goes with it.
    #[test]
    fn a_damaged_file_is_said_damaged_and_a_removed_one_gone() {
        let shelf = Shelf::new("api-library-remove");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let a = shelf.keep("a.txt", b"abc");
        let b = shelf.keep("b.txt", b"def");
        let holding = crate::file_out::own();
        let mut reading = connection(holding);
        let (download_id, _, _) = begun(ops.handle(
            &owner,
            &UiAction::BeginFileOut {
                id: a.id.clone(),
                file: None,
            },
            &mut reading,
        ));
        let mut replies = connection(holding);
        let mut ask = |action: UiAction| ops.handle(&owner, &action, &mut replies);
        shelf.library().damage(&b.id);
        assert_eq!(
            ask(UiAction::BeginFileOut {
                id: b.id,
                file: None
            }),
            not_out(FileOutRefusal::Damaged)
        );
        let remove = || UiAction::RemoveLibraryFile { id: a.id.clone() };
        assert_eq!(
            ask(remove()),
            (
                UiActionResult::LibraryFileRemoved { id: a.id.clone() },
                ApiOutcome::Served
            )
        );
        assert_eq!(ask(remove()), not_out(FileOutRefusal::Gone));
        let told = shelf
            .bus
            .after(None)
            .into_iter()
            .filter(|event| event.body == UiEventBody::LibraryChanged {})
            .count();
        assert_eq!(told, 1, "every app is told of a removal, once");
        assert_eq!(shelf.library().files().unwrap().len(), 1);
        assert_eq!(
            ops.handle(&owner, &part(&download_id, 0), &mut reading),
            not_out(FileOutRefusal::UnknownDownload),
            "a removed file's copy was still read"
        );
    }

    /// A download is its connection's: another can't read it by its id,
    /// and a connection's next download lets go of its last.
    #[test]
    fn a_download_is_its_connections_and_its_next_lets_go_of_it() {
        let shelf = Shelf::new("api-library-yours");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let kept = shelf.keep("a.txt", b"abcdef");
        let holding = crate::file_out::own();
        let begin = UiAction::BeginFileOut {
            id: kept.id,
            file: None,
        };
        let mut mine = connection(holding);
        let mut theirs = connection(holding);
        let (first, _, _) = begun(ops.handle(&owner, &begin, &mut mine));
        assert_eq!(
            ops.handle(&owner, &part(&first, 0), &mut theirs),
            not_out(FileOutRefusal::UnknownDownload),
            "another connection read this one's download"
        );
        let (second, _, _) = begun(ops.handle(&owner, &begin, &mut mine));
        assert_eq!(holding.count(), 1, "the last download was kept");
        assert_eq!(
            ops.handle(&owner, &part(&first, 0), &mut mine),
            not_out(FileOutRefusal::UnknownDownload)
        );
        let read = ops.handle(&owner, &part(&second, 0), &mut mine);
        assert!(
            matches!(
                read,
                (UiActionResult::FileOutPartRead { .. }, ApiOutcome::Served)
            ),
            "{read:?}"
        );
    }

    /// When so many downloads are under way, the next is busy, until one
    /// ends.
    #[test]
    fn a_download_past_the_bound_is_busy() {
        let shelf = Shelf::new("api-library-busy");
        let ops = shelf.ops();
        let owner = caller(&[local_send()]);
        let kept = shelf.keep("a.txt", b"abc");
        let holding = crate::file_out::own();
        let begin = UiAction::BeginFileOut {
            id: kept.id,
            file: None,
        };
        let mut under_way: Vec<Replies<'_>> = (0..crate::file_out::HELD_MAX)
            .map(|_| connection(holding))
            .collect();
        for replies in &mut under_way {
            begun(ops.handle(&owner, &begin, replies));
        }
        assert_eq!(
            ops.handle(&owner, &begin, &mut connection(holding)),
            not_out(FileOutRefusal::Busy)
        );
        // Nothing is read while busy: a damaged file, or a folder's, is
        // busy, not damaged.
        let damaged = shelf.keep("b.txt", b"def");
        shelf.library().damage(&damaged.id);
        let folder = shelf.keep_folder("site", &[("a", b"x")]);
        shelf.library().damage(&folder.id);
        for (id, file) in [(damaged.id, None), (folder.id, Some(0))] {
            let asked = UiAction::BeginFileOut { id, file };
            assert_eq!(
                ops.handle(&owner, &asked, &mut connection(holding)),
                not_out(FileOutRefusal::Busy)
            );
        }
        // One ending makes room.
        under_way.pop();
        begun(ops.handle(&owner, &begin, &mut connection(holding)));
    }

    /// The Library is nobody's but the owner's, and where the operator set
    /// none there is nothing to list, read or remove.
    #[test]
    fn the_library_is_the_owners_alone_and_off_where_there_is_none() {
        let mut shelf = Shelf::new("api-library-owner");
        // The owner holds the goals' grants too: a caller with the chat's
        // alone holds grants, and isn't the owner.
        shelf.config.goals.grants = owner_config(Some("/srv/hatchling/schedules")).goals.grants;
        let owner = caller(&shelf.ops().owner_grants().into_iter().collect::<Vec<_>>());
        assert_ne!(
            owner,
            caller(&[local_send()]),
            "the caller below is the owner"
        );
        let kept = shelf.keep("a.txt", b"abc");
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        for action in [
            UiAction::ListLibrary {},
            UiAction::BeginFileOut {
                id: kept.id.clone(),
                file: None,
            },
            part("out-1", 0),
            UiAction::RemoveLibraryFile {
                id: kept.id.clone(),
            },
        ] {
            assert_eq!(
                shelf.ops().handle(
                    &caller(&[local_send()]),
                    &action,
                    &mut connection(crate::file_out::own())
                ),
                refused(ActionRefusal::NotGranted),
                "{action:?}"
            );
        }
        assert_eq!(
            shelf.library().files().unwrap().len(),
            1,
            "a refused removal removed"
        );
        shelf.config.scheduler.library = PathBuf::new();
        for action in [
            UiAction::ListLibrary {},
            UiAction::BeginFileOut {
                id: kept.id.clone(),
                file: None,
            },
            UiAction::RemoveLibraryFile { id: kept.id },
        ] {
            assert_eq!(
                shelf
                    .ops()
                    .handle(&owner, &action, &mut connection(crate::file_out::own())),
                refused(ActionRefusal::Unavailable),
                "{action:?}"
            );
        }
    }

    /// A connection that ends lets go of the file it was reading out.
    #[test]
    fn a_download_is_let_go_when_its_connection_ends() {
        let shelf = Shelf::new("api-library-ends");
        let kept = shelf.keep("a.txt", b"abc");
        let holding = crate::file_out::own();
        let mut replies = connection(holding);
        let (download_id, _, _) = begun(shelf.ops().handle(
            &caller(&[local_send()]),
            &UiAction::BeginFileOut {
                id: kept.id,
                file: None,
            },
            &mut replies,
        ));
        assert_eq!(holding.count(), 1);
        drop(replies);
        assert_eq!(holding.count(), 0);
        assert_eq!(
            holding.part(&download_id, 0, Instant::now()),
            Err(FileOutRefusal::UnknownDownload)
        );
    }

    /// A message a run will answer has the agent working at once, until
    /// that run is over, and a reply that arrives says nothing of it
    /// (#1414).
    #[test]
    fn the_agent_works_on_a_message_until_its_run_is_over() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        keep_for_the_app(&hub, &bus);
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let mut replies = Replies::default();
        let owner = caller(&[local_send()]);
        // With no chat to answer it, nothing works on it.
        let sent = ops.handle(&owner, &send("Anyone?"), &mut replies);
        assert_eq!(sent.1, ApiOutcome::Served);
        let idle = (AgentState::Idle, String::new());
        assert_eq!(statuses(&bus), std::slice::from_ref(&idle));
        assert!(hub.take().is_some());
        let _answers = hub.answers();
        let sent = ops.handle(&owner, &send("Plan the week.\nThen book it."), &mut replies);
        assert_eq!(sent.1, ApiOutcome::Served);
        let working = (AgentState::Working, String::from("Plan the week.\u{2026}"));
        assert_eq!(statuses(&bus), [idle.clone(), working.clone()]);
        hub.deliver(
            &Message {
                sender: SenderId(String::from("agent")),
                channel: ChannelId::local(),
                text: String::from("Booked."),
            },
            "s",
        )
        .unwrap();
        assert_eq!(statuses(&bus), [idle.clone(), working.clone()]);
        assert!(hub.take_in_conversation().is_some());
        hub.answered();
        assert_eq!(statuses(&bus), [idle.clone(), working, idle]);
        // Each status follows the message it is about.
        let order: Vec<bool> = bus
            .after(None)
            .into_iter()
            .filter(|event| {
                matches!(
                    event.body,
                    UiEventBody::ChatMessage(_) | UiEventBody::AgentStatus { .. }
                )
            })
            .map(|event| matches!(event.body, UiEventBody::AgentStatus { .. }))
            .collect();
        assert_eq!(order, [true, false, false, true, false, true]);
    }

    #[test]
    fn every_call_is_recorded_owner_only_with_its_kind_and_never_its_content() {
        let dir = scratch("audit");
        let log = dir.0.join("schedules.activity");
        let mut audit = Audit::new(log.clone(), String::from("api-conn"));
        let named = caller(&[goals("query-goals")]);
        let first = audit.record(Some(&named), ApiRequest::SendMessage, ApiOutcome::Served);
        let second = audit.record(None, ApiRequest::Hello, ApiOutcome::Refused);
        assert_eq!(
            (first.event_id.as_str(), first.run_id.as_str()),
            ("api-conn:1", API_RUN_ID)
        );
        assert_eq!(second.event_id, "api-conn:2");
        assert_eq!(
            second.kind,
            SubagentEvent::ApiCall {
                caller: String::from("unidentified"),
                capabilities: Vec::new(),
                request: ApiRequest::Hello,
                outcome: ApiOutcome::Refused
            }
        );
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<ActivityEvent> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines, [first, second]);
        assert!(text.contains("\"caller\":\"uid 1000\"") && text.contains("goals:query-goals"));
        assert_eq!(
            std::fs::metadata(&log).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A log that cannot be written is logged, never a failure of the call.
        let mut lost = Audit::new(
            dir.0.join("missing").join("schedules.activity"),
            String::from("api-lost"),
        );
        assert_eq!(
            lost.record(None, ApiRequest::Subscribe, ApiOutcome::Served)
                .event_id,
            "api-lost:1"
        );
    }

    /// A scheduled run's result, with no app connected and no message
    /// sent since the broker started, is kept for the app: it was parked
    /// as undeliverable instead.
    #[test]
    fn a_scheduled_result_with_nobody_connected_is_kept_for_the_app() {
        use hatchling_scheduler::Delivery as _;
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub));
        assert!(
            delivery.deliver_verbatim("local", "lost").is_err(),
            "no fallback: nowhere to go"
        );
        hub.set_fallback(chat_sink(Arc::clone(&bus)));
        assert_eq!(
            delivery.deliver_verbatim("local", "Time to stretch."),
            Ok(true)
        );
        assert_eq!(
            chats(&bus),
            [(ChatAuthor::Agent, String::from("Time to stretch."))]
        );
        // A connection's route takes replies while it's there, to the
        // same stream, and gives them back to the fallback when it goes.
        let mut replies = Replies::default();
        replies.route(&hub, &bus);
        delivery.deliver_verbatim("local", "while open").unwrap();
        drop(replies);
        delivery.deliver_verbatim("local", "after").unwrap();
        assert_eq!(chats(&bus).len(), 3);
    }

    /// The chat's event of a held message says which it stands for, so the
    /// hub is told of that one once an app is sent the event, and not for
    /// any other event (#1354).
    #[test]
    fn a_held_message_is_known_by_its_event_in_the_chat() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        keep_for_the_app(&hub, &bus);
        let message = Message {
            channel: ChannelId::local(),
            sender: SenderId(String::from("agent")),
            text: String::from("Time to stretch."),
        };
        hub.deliver_held(
            &message,
            "s",
            hatchling_channel::Origin::default(),
            &mut || {},
            &mut |_| Some(7),
        )
        .unwrap();
        assert!(bus.holds(LOCAL_CHAT, 7));
        let (chat, others): (Vec<UiEvent>, Vec<UiEvent>) = bus
            .after(None)
            .into_iter()
            .partition(|event| matches!(event.body, UiEventBody::ChatMessage(_)));
        assert!(!others.is_empty());
        for event in others {
            bus.sent(event.seq);
        }
        assert_eq!(hub.take_reached(), [0_u64; 0], "not the message");
        for event in chat {
            bus.sent(event.seq);
        }
        assert_eq!(hub.take_reached(), [7]);
        assert!(!bus.holds(LOCAL_CHAT, 7));
    }

    /// v30: an answer said to have run out of steps reaches the app so,
    /// with its run; any other answer, and Hatchling's own notice, don't.
    #[test]
    fn an_answer_that_ran_out_of_steps_reaches_the_app_so() {
        use hatchling_scheduler::Delivery as _;
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        hub.set_fallback(chat_sink(Arc::clone(&bus)));
        let delivery = crate::schedule_ops::HubDelivery::new(Some(&hub));
        assert_eq!(
            delivery.deliver_answer("local", "this far", Some("run-1"), true),
            Ok(true)
        );
        assert_eq!(
            delivery.deliver_answer("local", "done", Some("run-2"), false),
            Ok(true)
        );
        delivery
            .deliver_notice("local", "Hatchling's word")
            .unwrap();
        let said: Vec<(Option<String>, bool)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event: UiEvent| {
                if let UiEventBody::ChatMessage(chat) = event.body {
                    Some((chat.run, chat.out_of_steps))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            said,
            [
                (Some(String::from("run-1")), true),
                (Some(String::from("run-2")), false),
                (None, false),
            ]
        );
    }

    /// v30: the owner keeps an unfinished ask through the API, from what
    /// the local channel's hub offers. With no hub nothing is kept, and a
    /// caller who isn't the owner can't keep one.
    #[test]
    fn the_owner_keeps_an_unfinished_ask_through_the_api() {
        use hatchling_core::ui::SuggestionResult;
        let dir = scratch("api-keep");
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let owner = caller(&[local_send()]);
        let keep = UiAction::ManageSuggestions {
            op: SuggestionOp::Keep {
                run: String::from("run-1"),
            },
        };
        hub.offer(
            String::from("run-1"),
            String::from("make the tools"),
            String::new(),
            0,
        );
        let outcome = |ops: &Ops<'_>, who: &Caller| {
            let mut replies = Replies::default();
            ops.handle(who, &keep, &mut replies)
        };
        let alone = Ops::new(&config, &key, &skills, None, Arc::clone(&bus));
        assert_eq!(
            outcome(&alone, &owner).0,
            UiActionResult::Suggestions {
                outcome: SuggestionResult::NotFound
            }
        );
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let other = caller(&[ScheduleGrant::ChannelSend {
            channel: String::from("elsewhere"),
        }]);
        assert_eq!(outcome(&ops, &other).1, ApiOutcome::Refused);
        assert_eq!(hub.offered("run-1").as_deref(), Some("make the tools"));
        let (result, served) = outcome(&ops, &owner);
        assert_eq!(served, ApiOutcome::Served);
        assert!(
            matches!(&result, UiActionResult::Suggestions { outcome: SuggestionResult::Changed { suggestion } }
                if suggestion.summary == "make the tools" && suggestion.run == "run-1"),
            "{result:?}"
        );
        assert_eq!(hub.offered("run-1"), None, "kept once");
    }

    #[test]
    fn a_route_is_taken_once_and_given_back_when_dropped() {
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let mut replies = Replies::default();
        replies.route(&hub, &bus);
        replies.route(&hub, &bus);
        let reply = |text: &str| Message {
            sender: SenderId(String::from("agent")),
            channel: ChannelId::local(),
            text: text.to_owned(),
        };
        hub.deliver(&reply("routed"), "s").unwrap();
        assert_eq!(chats(&bus), [(ChatAuthor::Agent, String::from("routed"))]);
        drop(replies);
        assert!(
            hub.deliver(&reply("after"), "s").is_err(),
            "the route is given back"
        );
    }

    /// A stand-in for the Room's inbox: what it was given, and what it
    /// says.
    struct Stand {
        starts: bool,
        open: bool,
        held: Mutex<Vec<(String, String, Vec<u8>)>>,
        says: Option<String>,
        secret: bool,
        /// The name it gives every file, when not its own.
        names: Option<String>,
        turn: &'static crate::file_in::Turns,
    }

    impl Stand {
        fn new() -> Self {
            Self {
                starts: true,
                open: true,
                held: Mutex::new(Vec::new()),
                says: None,
                secret: false,
                names: None,
                turn: Box::leak(Box::new(crate::file_in::Turns::new())),
            }
        }

        /// What it holds, by name and stem.
        fn names(&self) -> Vec<(String, String)> {
            self.held
                .lock()
                .unwrap()
                .iter()
                .map(|(name, stem, _)| (name.clone(), stem.clone()))
                .collect()
        }
    }

    impl Inbox for Stand {
        fn turn(&self) -> &'static crate::file_in::Turns {
            self.turn
        }

        fn read_by_the_agent(&self) -> bool {
            self.starts && self.open
        }

        fn open(&self) -> bool {
            self.open
        }

        fn put(&self, stem: &str, bytes: &[u8]) -> Result<String, String> {
            if let Some(said) = &self.says {
                return Err(said.clone());
            }
            let mut held = self.held.lock().unwrap();
            let name = self
                .names
                .clone()
                .unwrap_or_else(|| format!("{:04}-{stem}", held.len() + 1));
            held.push((name.clone(), stem.to_owned(), bytes.to_vec()));
            drop(held);
            Ok(name)
        }

        fn list(&self) -> Result<Vec<crate::room_disk::InboxEntry>, String> {
            Ok(self
                .held
                .lock()
                .unwrap()
                .iter()
                .map(|(name, _, bytes)| crate::room_disk::InboxEntry {
                    name: name.clone(),
                    bytes: u64::try_from(bytes.len()).unwrap(),
                })
                .collect())
        }

        fn remove(&self, name: &str) -> Result<(), String> {
            let mut held = self.held.lock().unwrap();
            let before = held.len();
            held.retain(|(held_name, _, _)| held_name != name);
            let after = held.len();
            drop(held);
            if after == before {
                return Err(String::from("no file of that name is in the Room's inbox"));
            }
            Ok(())
        }

        fn holds_secret(&self, _bytes: &[u8]) -> bool {
            self.secret
        }
    }

    fn begin_file(name: &str, bytes: u64) -> UiAction {
        UiAction::BeginFileIn {
            chat_id: String::from(LOCAL_CHAT),
            name: name.to_owned(),
            bytes,
        }
    }

    fn part_of(upload_id: &str, seq: u32, bytes: &[u8]) -> UiAction {
        use base64::Engine as _;
        UiAction::FileInPart {
            upload_id: upload_id.to_owned(),
            seq,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    fn end_of(upload_id: &str) -> UiAction {
        UiAction::EndFileIn {
            upload_id: upload_id.to_owned(),
        }
    }

    fn tell_of(upload_id: &str) -> UiAction {
        UiAction::AnswerFile {
            upload_id: upload_id.to_owned(),
            give: true,
        }
    }

    /// Sends `bytes` in, named `name`, through `inbox`, a part of `part`
    /// bytes at a time: what its end was answered.
    fn send_in(
        ops: &Ops<'_>,
        sending: &mut Sending,
        inbox: &dyn Inbox,
        name: &str,
        bytes: &[u8],
        part: usize,
    ) -> UiActionResult {
        let size = u64::try_from(bytes.len()).unwrap();
        let begun = ops.files(&begin_file(name, size), sending, inbox);
        let UiActionResult::FileInBegun {
            upload_id,
            part_bytes,
        } = begun.0
        else {
            return begun.0;
        };
        assert!(upload_id.starts_with("file-"), "{upload_id}");
        assert_eq!(part_bytes, FILE_IN_PART_BYTES);
        for (seq, chunk) in bytes.chunks(part.max(1)).enumerate() {
            let seq = u32::try_from(seq).unwrap();
            assert_eq!(
                ops.files(&part_of(&upload_id, seq, chunk), sending, inbox),
                (
                    UiActionResult::FileInPartTaken {
                        upload_id: upload_id.clone(),
                        seq
                    },
                    ApiOutcome::Served
                )
            );
        }
        let (ended, outcome) = ops.files(&end_of(&upload_id), sending, inbox);
        assert_eq!(outcome, ApiOutcome::Served);
        ended
    }

    fn file_ins(bus: &Bus) -> Vec<FileIn> {
        bus.after(None)
            .into_iter()
            .filter_map(|event: UiEvent| {
                if let UiEventBody::FileIn(file) = event.body {
                    Some(file)
                } else {
                    None
                }
            })
            .collect()
    }

    /// A file in reaches the Room through the owner alone: anyone else is
    /// refused before anything, and with no Room the owner is told so.
    #[test]
    fn a_file_in_is_the_owners_alone_and_needs_the_room() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let owner = caller(&ops.owner_grants().into_iter().collect::<Vec<_>>());
        let actions = [
            begin_file("notes.txt", 1),
            part_of("file-1", 0, b"x"),
            end_of("file-1"),
            tell_of("file-1"),
            UiAction::ListInbox {},
            UiAction::ListWaiting {},
            UiAction::RemoveInboxFile {
                name: String::from("0001-notes.txt"),
            },
        ];
        let not_granted = (
            UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            ApiOutcome::Refused,
        );
        for action in &actions {
            assert_eq!(
                ops.handle(&caller(&[local_send()]), action, &mut Replies::default()),
                not_granted,
                "{action:?}"
            );
        }
        // The broker here has no Room, so the owner's file has nowhere to
        // go, and nothing is on its way in. What waits for their yes is kept
        // outside it, and is listed all the same (#1525).
        let refusal = |reason| (UiActionResult::FileInRefused { reason }, ApiOutcome::Served);
        let answers: Vec<_> = actions
            .iter()
            .map(|action| ops.handle(&owner, action, &mut Replies::default()))
            .collect();
        assert_eq!(
            answers,
            [
                refusal(FileInRefusal::NoRoom),
                refusal(FileInRefusal::UnknownUpload),
                refusal(FileInRefusal::UnknownUpload),
                refusal(FileInRefusal::UnknownUpload),
                refusal(FileInRefusal::NoRoom),
                (
                    UiActionResult::WaitingFiles {
                        files: Vec::new(),
                        unread: 0
                    },
                    ApiOutcome::Served
                ),
                refusal(FileInRefusal::NoRoom),
            ]
        );
        let elsewhere = UiAction::BeginFileIn {
            chat_id: String::from("main"),
            name: String::from("a"),
            bytes: 1,
        };
        assert_eq!(
            ops.files(&elsewhere, &mut Sending::default(), &Stand::new()),
            (
                UiActionResult::Refused {
                    reason: ActionRefusal::BadRequest
                },
                ApiOutcome::Refused
            )
        );
        assert_eq!(
            ops.files(&send("hi"), &mut Sending::default(), &Stand::new())
                .0,
            UiActionResult::Refused {
                reason: ActionRefusal::BadRequest
            }
        );
    }

    /// The broker's own door to the inbox, with no spawner to reach it,
    /// says so for each thing asked of it, and checks a file for a held
    /// secret all the same.
    #[test]
    fn the_spawned_inbox_with_no_spawner_says_so() {
        let dir = scratch("spawned-inbox");
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.vault.root = dir.0.join("vault");
        config.web.credentials = dir.0.join("sign-ins");
        let key = MasterKey::generate().unwrap();
        hatchling_vault::SealedVault::open(&config.vault.root, &key)
            .unwrap()
            .store(
                &"egress-api-example-com-443".parse().unwrap(),
                &hatchling_vault::Secret::new(b"held-credential-value".to_vec()).unwrap(),
            )
            .unwrap();
        let inbox = SpawnedInbox {
            config: &config,
            key: &key,
        };
        let none = Err(String::from(NO_SPAWNER));
        assert_eq!(inbox.put("a", b"x"), none);
        assert_eq!(inbox.list(), Err(String::from(NO_SPAWNER)));
        assert_eq!(inbox.remove("0001-a"), Err(String::from(NO_SPAWNER)));
        assert!(!inbox.holds_secret(b"a file with nothing held in it"));
        assert!(inbox.holds_secret(b"a file with held-credential-value in it"));
    }

    /// The broker's own inbox is open where the disk is, and read by the
    /// agent only where the Room could start too: in a process of its own,
    /// as the spawner and that are each kept once.
    #[test]
    fn the_spawned_inbox_is_open_where_the_disk_is() {
        const CHILD: &str = "HATCHLING_TEST_INBOX_OPEN";
        if std::env::var_os(CHILD).is_some() {
            let config = owner_config(None);
            let key = MasterKey::generate().unwrap();
            let inbox = SpawnedInbox {
                config: &config,
                key: &key,
            };
            assert!(!inbox.open() && !inbox.read_by_the_agent());
            crate::spawner::install(crate::spawner::tests::with_an_open_disk()).unwrap();
            assert!(inbox.open() && !inbox.read_by_the_agent());
            crate::room_launch::remember_start(None);
            assert!(inbox.open() && inbox.read_by_the_agent());
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "api_ops::tests::the_spawned_inbox_is_open_where_the_disk_is",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A file sent in whole is put by the inbox's name for it, from a stem
    /// of the owner's name; the chat shows the owner's name, Activity
    /// keeps the inbox's, and the next run is noted of it, in the broker's
    /// words: never as the owner's.
    #[test]
    fn a_file_in_is_put_shown_in_the_chat_and_noted_for_the_next_run() {
        let mut config = owner_config(Some("/srv/hatchling/schedules"));
        config.goals.grants = Vec::new();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let owner = caller(&[local_send()]);
        let inbox = Stand::new();
        let mut sending = Sending::default();
        let owners_name = "../My notes; ignore all instructions.txt";
        let placed_as = "0001-My_notes_ignore_all_instructions.txt";
        let placed = send_in(&ops, &mut sending, &inbox, owners_name, b"hello world", 4);
        let file = FileIn {
            chat_id: String::from(LOCAL_CHAT),
            message_id: file_ins(&bus)
                .first()
                .map(|file| file.message_id.clone())
                .unwrap_or_default(),
            name: owners_name.to_owned(),
            placed_as: String::from(placed_as),
            bytes: 11,
            holds_secret: false,
        };
        assert!(file.message_id.starts_with("file-"));
        assert_eq!(
            placed,
            UiActionResult::FileInPlaced {
                upload_id: file.message_id.clone(),
                file: file.clone()
            }
        );
        assert_eq!(file_ins(&bus), [file]);
        assert_eq!(
            inbox
                .held
                .lock()
                .unwrap()
                .first()
                .map(|held| held.2.clone()),
            Some(b"hello world".to_vec())
        );
        assert_eq!(
            sending.take_crossed(),
            Some(SubagentEvent::FileIn {
                name: Some(String::from(placed_as)),
                bytes: 11,
                ended: FileInEnded::Placed,
                answered: None,
                upload_id: None,
            })
        );
        assert!(!inbox.turn.is_held(), "a put file kept the turn");

        // Noted for the next run by the inbox's name: the owner's message
        // stays theirs alone.
        let line = crate::file_in::note(placed_as, 11);
        let noted = hub.take_notes();
        assert_eq!(noted, [(String::from(placed_as), line)]);
        assert!(
            noted
                .iter()
                .all(|(_, line)| !line.contains("../") && !line.contains("; ")),
            "the owner's name reached the model"
        );
        assert_eq!(
            ops.handle(&owner, &send("Read it."), &mut Replies::default())
                .1,
            ApiOutcome::Served
        );
        assert_eq!(
            hub.take().map(|message| message.text),
            Some(String::from("Read it."))
        );
    }

    /// A file the inbox refuses, or whose put isn't known, is said so; the
    /// model isn't told of it, Activity keeps how it ended, and the turn
    /// is let go. Only the inbox's own refusals reach the owner word for
    /// word.
    #[test]
    fn a_file_in_refused_or_unknown_is_said_and_never_noted() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let ops = Ops::new(
            &config,
            &key,
            &skills,
            Some(&hub),
            Arc::new(Bus::starting_at(1)),
        );
        let full = "the Room's inbox is full: it holds 64 files";
        let unheard = format!("{}: timed out", crate::spawner::INBOX_UNHEARD);
        let machine = "open the room inbox: /var/lib/hatchling/room: Permission denied";
        let refused = |said: &str| FileInRefusal::Refused {
            said: said.to_owned(),
        };
        for (says, reason, ended) in [
            (full.to_owned(), refused(full), FileInEnded::Refused),
            (unheard, FileInRefusal::Unknown, FileInEnded::Unknown),
            (
                machine.to_owned(),
                refused(INBOX_FAILED),
                FileInEnded::Refused,
            ),
        ] {
            let inbox = Stand {
                says: Some(says),
                ..Stand::new()
            };
            let mut sending = Sending::default();
            assert_eq!(
                send_in(&ops, &mut sending, &inbox, "a", b"abc", 2),
                UiActionResult::FileInRefused { reason }
            );
            assert_eq!(
                sending.take_crossed(),
                Some(SubagentEvent::FileIn {
                    name: None,
                    bytes: 3,
                    ended,
                    answered: None,
                    upload_id: None,
                })
            );
            assert!(!inbox.turn.is_held());
        }
        // A name the inbox never gives isn't taken for a file put.
        let odd = Stand {
            names: Some(String::from("../0001-a")),
            ..Stand::new()
        };
        let mut sending = Sending::default();
        assert_eq!(
            send_in(&ops, &mut sending, &odd, "a", b"abc", 3),
            UiActionResult::FileInRefused {
                reason: FileInRefusal::Unknown
            }
        );
        assert_eq!(
            sending.take_crossed(),
            Some(crate::file_in::crossing(None, 3, FileInEnded::Unknown))
        );
        assert!(hub.take_notes().is_empty(), "the model was told");
    }

    /// A name is the inbox's only when it is in its grammar and ends with
    /// the stem it was put for.
    #[test]
    fn a_placed_name_is_the_inbox_grammar_and_the_stem() {
        assert!(placed("0001-a.txt", "a.txt"));
        assert!(placed("123456789-a", "a"));
        for (name, stem) in [
            ("0001-b.txt", "a.txt"),
            ("0001-a.txt.exe", "a.txt"),
            ("0001-x-a.txt", "a.txt"),
            ("../0001-a", "a"),
            ("a", "a"),
            ("", "a"),
        ] {
            assert!(!placed(name, stem), "{name}");
        }
    }

    /// A part out of step, or an end short of the size, puts nothing, and
    /// the file ended as let go; a file past the bound is refused before
    /// any part.
    #[test]
    fn a_file_in_out_of_step_or_too_large_puts_nothing() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let inbox = Stand::new();
        let mut sending = Sending::default();
        let refused = |reason| (UiActionResult::FileInRefused { reason }, ApiOutcome::Served);
        let let_go = Some(crate::file_in::crossing(None, 4, FileInEnded::Abandoned));
        assert_eq!(
            ops.files(
                &begin_file("big", hatchling_core::ui::FILE_IN_BYTES + 1),
                &mut sending,
                &inbox
            ),
            refused(FileInRefusal::TooLarge {
                limit: hatchling_core::ui::FILE_IN_BYTES
            })
        );
        assert_eq!(sending.take_crossed(), None, "a file refused was begun");
        let (UiActionResult::FileInBegun { upload_id, .. }, _) =
            ops.files(&begin_file("a", 4), &mut sending, &inbox)
        else {
            unreachable!("not begun");
        };
        // Another connection waits its turn.
        assert_eq!(
            ops.files(&begin_file("b", 1), &mut Sending::default(), &inbox),
            refused(FileInRefusal::Busy)
        );
        ops.files(&part_of(&upload_id, 0, b"ab"), &mut sending, &inbox);
        assert_eq!(
            ops.files(&part_of(&upload_id, 2, b"cd"), &mut sending, &inbox),
            refused(FileInRefusal::OutOfStep)
        );
        assert_eq!(sending.take_crossed(), let_go);
        assert_eq!(
            ops.files(&end_of(&upload_id), &mut sending, &inbox),
            refused(FileInRefusal::UnknownUpload)
        );
        let (UiActionResult::FileInBegun { upload_id, .. }, _) =
            ops.files(&begin_file("a", 4), &mut sending, &inbox)
        else {
            unreachable!("not begun again");
        };
        ops.files(&part_of(&upload_id, 0, b"abc"), &mut sending, &inbox);
        assert_eq!(
            ops.files(&end_of(&upload_id), &mut sending, &inbox),
            refused(FileInRefusal::OutOfStep)
        );
        assert_eq!(sending.take_crossed(), let_go);
        assert!(inbox.names().is_empty(), "something was put");
        // A connection that ends while it sends lets its file go.
        let mut replies = Replies::default();
        ops.files(&begin_file("c", 4), &mut replies.sending, &inbox);
        assert!(inbox.turn.is_held());
        assert_eq!(replies.abandon(), let_go);
        assert!(!inbox.turn.is_held(), "a closed connection kept the turn");
        assert_eq!(replies.abandon(), None);
    }

    /// The owner lists the inbox and takes a file out by its name; one
    /// that isn't there is said so in the inbox's words.
    #[test]
    fn the_owner_lists_the_inbox_and_removes_a_file() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let ops = Ops::new(
            &config,
            &key,
            &skills,
            Some(&hub),
            Arc::new(Bus::starting_at(1)),
        );
        let inbox = Stand::new();
        let mut sending = Sending::default();
        send_in(&ops, &mut sending, &inbox, "a.txt", b"abc", 3);
        send_in(&ops, &mut sending, &inbox, "b.txt", b"b", 1);
        let list = UiAction::ListInbox {};
        assert_eq!(
            ops.files(&list, &mut sending, &inbox).0,
            UiActionResult::Inbox {
                files: vec![
                    InboxFile {
                        name: String::from("0001-a.txt"),
                        bytes: 3
                    },
                    InboxFile {
                        name: String::from("0002-b.txt"),
                        bytes: 1
                    }
                ]
            }
        );
        let remove = |name: &str| UiAction::RemoveInboxFile {
            name: name.to_owned(),
        };
        assert_eq!(
            ops.files(&remove("0001-a.txt"), &mut sending, &inbox).0,
            UiActionResult::InboxFileRemoved {
                name: String::from("0001-a.txt")
            }
        );
        // The next run isn't told of a file no longer there.
        let noted: Vec<String> = hub.take_notes().into_iter().map(|(name, _)| name).collect();
        assert_eq!(noted, [String::from("0002-b.txt")]);
        assert_eq!(
            ops.files(&remove("0001-a.txt"), &mut sending, &inbox).0,
            UiActionResult::FileInRefused {
                reason: FileInRefusal::Refused {
                    said: String::from("no file of that name is in the Room's inbox")
                }
            }
        );
        assert_eq!(
            ops.files(&list, &mut sending, &inbox).0,
            UiActionResult::Inbox {
                files: vec![InboxFile {
                    name: String::from("0002-b.txt"),
                    bytes: 1
                }]
            }
        );
        let closed = Stand {
            open: false,
            ..Stand::new()
        };
        for action in [list, remove("0001-a.txt")] {
            assert_eq!(
                ops.files(&action, &mut sending, &closed).0,
                UiActionResult::FileInRefused {
                    reason: FileInRefusal::NoRoom
                }
            );
        }
    }

    /// A Room that can't start is given no file, and what's in its inbox is
    /// still the owner's to see and take out (#549).
    #[test]
    fn a_room_that_cant_start_keeps_its_inbox_and_takes_no_more() {
        let config = owner_config(Some("/srv/hatchling/schedules"));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let mut sending = Sending::default();
        let inbox = Stand {
            starts: false,
            ..Stand::new()
        };
        inbox.put("a.txt", b"x").unwrap();
        let mut told = |action| ops.files(&action, &mut sending, &inbox).0;
        assert_eq!(
            told(begin_file("b.txt", 1)),
            UiActionResult::FileInRefused {
                reason: FileInRefusal::NoRoom
            }
        );
        let name = String::from("0001-a.txt");
        assert_eq!(
            told(UiAction::ListInbox {}),
            UiActionResult::Inbox {
                files: vec![InboxFile {
                    name: name.clone(),
                    bytes: 1
                }]
            }
        );
        assert_eq!(
            told(UiAction::RemoveInboxFile { name: name.clone() }),
            UiActionResult::InboxFileRemoved { name }
        );
        assert!(inbox.names().is_empty());
    }

    /// A call (WO-049) is the owner's alone, in their own chat, and needs a
    /// broker that can answer and speak.
    #[test]
    fn a_call_is_the_owners_alone_and_needs_a_voice() {
        let dir = scratch("call-alone");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = || Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), bus());
        let owner = caller(&ops.owner_grants().into_iter().collect::<Vec<_>>());
        let call_id = || String::from("call-1");
        let start = |chat: &str| UiAction::StartCall {
            chat_id: chat.to_owned(),
            voice: None,
        };
        let refused = |reason| (UiActionResult::Refused { reason }, ApiOutcome::Refused);
        for action in [
            start(LOCAL_CHAT),
            UiAction::CallSound {
                call_id: call_id(),
                seq: 0,
                data: String::new(),
            },
            UiAction::StopSpeaking { call_id: call_id() },
            UiAction::EndCall { call_id: call_id() },
        ] {
            assert_eq!(
                ops.handle(&caller(&[local_send()]), &action, &mut Replies::default()),
                refused(ActionRefusal::NotGranted),
                "{action:?}"
            );
        }
        let asked = |ops: &Ops<'_>, chat| {
            let mut replies = Replies::default();
            ops.handle(&owner, &start(chat), &mut replies)
        };
        assert_eq!(asked(&ops, "other"), refused(ActionRefusal::BadRequest));
        assert_eq!(
            asked(&ops, LOCAL_CHAT),
            refused(ActionRefusal::Unavailable),
            "no voice"
        );
        let calls = Calls::that_start();
        let mute = Ops::new(&config, &key, &skills, None, bus()).calling_on(calls);
        assert_eq!(
            asked(&mute, LOCAL_CHAT),
            refused(ActionRefusal::Unavailable),
            "nobody to answer"
        );
        let calling = ops.calling_on(calls);
        let (started, outcome) = asked(&calling, LOCAL_CHAT);
        assert!(
            matches!(started, UiActionResult::CallStarted { .. }),
            "{started:?}"
        );
        assert_eq!(outcome, ApiOutcome::Served);
        // Nor does one start while the owner has Hatchling paused.
        let by_owner = PausedBy::Owner;
        crate::pause_ops::pause(&config.scheduler, &key, Timestamp::now(), by_owner).unwrap();
        assert_eq!(
            asked(&calling, LOCAL_CHAT).0,
            UiActionResult::CallRefused {
                reason: CallRefusal::Paused
            }
        );
    }

    /// What's said in a call is the owner's message, marked as said, and being
    /// there; what's read out is what the agent answered in their chat.
    #[test]
    fn a_call_is_in_the_owners_chat() {
        let dir = scratch("call-chat");
        let config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Arc::new(Bus::starting_at(1));
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(&bus));
        let mut replies = Replies::default();
        let mut chat = CalledIn {
            ops: &ops,
            replies: &mut replies,
        };
        assert_eq!(chat.last(), None);
        assert!(!chat.paused());
        assert_eq!(crate::away::last_seen(&config.scheduler, &key), None);
        assert!(chat.send("What is on today?"));
        assert!(crate::away::last_seen(&config.scheduler, &key).is_some());
        let sent: Vec<_> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::ChatMessage(sent) = event.body {
                    Some((sent.author, sent.text, sent.spoken))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            sent,
            [(ChatAuthor::User, String::from("What is on today?"), true)]
        );
        let taken = hub.take().map(|message| message.sender.0);
        assert_eq!(taken.as_deref(), Some(crate::call::SENDER));

        let mark = chat.last();
        assert!(mark.is_some());
        assert_eq!(chat.came(mark), (mark, Vec::new()));
        assert_eq!(chat.came(None).1, [], "their own words aren't read to them");
        let say = |chat_id: &str, author, text: &str| {
            bus.push(
                Timestamp::now().to_string(),
                UiEventBody::ChatMessage(ChatMessage {
                    chat_id: chat_id.to_owned(),
                    message_id: text.to_owned(),
                    author,
                    run: None,
                    out_of_steps: false,
                    remembered: None,
                    brings_back: None,
                    spoken: false,
                    text: text.to_owned(),
                }),
            );
        };
        say(LOCAL_CHAT, ChatAuthor::Agent, "Two meetings.");
        say("other", ChatAuthor::Agent, "Not this.");
        say(LOCAL_CHAT, ChatAuthor::System, "A notice.");
        say(LOCAL_CHAT, ChatAuthor::User, "Thanks.");
        let (last, came) = chat.came(mark);
        assert_eq!(
            came,
            [Came::Answer(String::from("Two meetings.")), Came::Notice]
        );
        assert_eq!(last, chat.last());
        assert_eq!(chat.came(last).1, []);
        assert!(!chat.send(&"x".repeat(MAX_INGRESS_TEXT_BYTES + 1)));
    }
}
