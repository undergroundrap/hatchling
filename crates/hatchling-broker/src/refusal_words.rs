//! Why the broker refused a tool's use, or why it failed, as the run's trail
//! says it to the owner (#834).
//!
//! A closed list of the broker's own words. What the agent is told may hold an
//! address, a name or words of the owner's, and what it sent may too: none of
//! that is said here. Where all there is to go by is such a text, it's matched
//! against the fixed ones the broker has, and anything else gets one fixed
//! sentence.
//!
//! A memory use's reasons are [`crate::memory_keep::said_of`]'s. A message, a
//! skill, a goal, a query, a hook, an idea and the agent's computer have none
//! here yet, but for a file that a side chat's run can't give the owner.

use hatchling_core::browser::BrowserFailure;
use hatchling_core::subagent::{SubagentRefusal, SubagentResult};
use hatchling_core::{
    ApprovalRefusal, ArtifactResult, BrowserResult, BuildFailure, DeliveryRefusal, EgressResult,
    IdeaRefusal, RoomResult, ScheduleRefusal, ScheduleResult, SessionResponse, SpaceRefusal,
    SpaceResult, WebResult,
};

/// What's said when the broker couldn't do it.
const COULDNT: &str = "Hatchling couldn't do it";

/// What's said of anything the owner hasn't turned on for runs like this one.
const NOT_AVAILABLE: &str = "it isn't available to this run";

/// Why the use `response` answers was refused, or failed, when it's one this
/// has words for: `None` for one that wasn't.
pub(crate) fn of(response: &SessionResponse) -> Option<&'static str> {
    match response {
        SessionResponse::Egress(result) => egress(result),
        SessionResponse::Web(result) => web(result),
        SessionResponse::Browser(result) => browser(result),
        SessionResponse::Schedule(result) => schedule(result),
        SessionResponse::Space(result) => space(result),
        SessionResponse::Subagent(result) => subagent(result),
        SessionResponse::Artifact(result) => artifact(result),
        SessionResponse::Room(result) => room(result),
        SessionResponse::Channel(_)
        | SessionResponse::Memory(_)
        | SessionResponse::Skill(_)
        | SessionResponse::Goals(_)
        | SessionResponse::Query(_)
        | SessionResponse::Hook(_)
        | SessionResponse::Suggest(_)
        | SessionResponse::Chat(_) => None,
    }
}

const fn egress(result: &EgressResult) -> Option<&'static str> {
    match result {
        EgressResult::Denied => Some("Hatchling doesn't let this run make that request"),
        EgressResult::EgressError => Some("the request failed, or its answer was too large"),
        EgressResult::Surrogate { .. }
        | EgressResult::Ok { .. }
        | EgressResult::Staged { .. }
        | EgressResult::Part { .. } => None,
    }
}

fn web(result: &WebResult) -> Option<&'static str> {
    match result {
        WebResult::Denied { .. } => Some(SAID_NO),
        WebResult::Expired { .. } => Some(TOO_LATE),
        WebResult::Unasked { reason } => Some(unasked(*reason)),
        WebResult::Refused { reason } => Some(site(reason).unwrap_or(
            "it couldn't be read, or Hatchling refused what was asked: the agent was told why",
        )),
        WebResult::Off => Some("reading the web is off"),
        WebResult::Page { .. }
        | WebResult::Results { .. }
        | WebResult::Redirect { .. }
        | WebResult::Waiting { .. } => None,
    }
}

fn browser(result: &BrowserResult) -> Option<&'static str> {
    match result {
        BrowserResult::Denied { .. } => Some("the owner said no to this"),
        BrowserResult::Expired { .. } => Some(TOO_LATE),
        BrowserResult::Unasked { reason } => Some(unasked(*reason)),
        BrowserResult::Refused { reason } => Some(site(reason).unwrap_or(
            "Hatchling refused what was asked, or couldn't do it: the agent was told why",
        )),
        BrowserResult::Failed { failure } => Some(browser_failed(*failure)),
        BrowserResult::Off => Some("no browser is set up"),
        BrowserResult::CodeDeclined => Some("the owner didn't want to give the code"),
        BrowserResult::CodeExpired => Some("the owner didn't give the code in time"),
        BrowserResult::Page { .. }
        | BrowserResult::Waiting { .. }
        | BrowserResult::Allowed { .. }
        | BrowserResult::Closed
        | BrowserResult::Stopped
        | BrowserResult::OwnerDriving
        | BrowserResult::HandedBack { .. }
        | BrowserResult::CodeWaiting { .. } => None,
    }
}

/// What's said of a site the owner said no to reading. In the browser it may
/// be one act they said no to, and not its site.
const SAID_NO: &str = "the owner said no to this site";

/// What's said of a site the owner was asked for, and didn't decide on.
const TOO_LATE: &str = "the owner didn't decide in time";

/// Why a site was refused, when the agent was `told` it in one of the broker's
/// fixed sentences.
fn site(told: &str) -> Option<&'static str> {
    [
        (
            crate::web_ops::OPERATOR_REFUSES,
            "this install is set to turn that site away",
        ),
        (
            crate::web_ops::INSIDE,
            "that name can only mean a machine inside a network",
        ),
        (
            crate::web_ops::APPROVAL_GONE,
            "the owner's yes was used or withdrawn before this could use it",
        ),
        (
            crate::site_blocks::OWNER_BLOCKED,
            "the owner blocked that site",
        ),
        (
            crate::site_blocks::UNREADABLE,
            "Hatchling can't read which sites the owner blocked, so it opens none",
        ),
        (
            crate::browser_ops::CHANGED_SINCE,
            "the page changed while the owner decided",
        ),
        (crate::web_ops::OVER_UNHEARD, crate::web_ops::OVER_UNHEARD),
        (crate::web_ops::OVER_UNDONE, crate::web_ops::OVER_UNDONE),
    ]
    .into_iter()
    .find_map(|(fixed, said)| (fixed == told).then_some(said))
}

/// Why the owner wasn't asked.
const fn unasked(reason: ApprovalRefusal) -> &'static str {
    match reason {
        ApprovalRefusal::Denied => "the owner said no to this before",
        ApprovalRefusal::Paused => "Hatchling isn't asking the owner anything for now",
        ApprovalRefusal::QueueFull => {
            "too many requests already wait for the owner, or one of this run's does"
        }
        ApprovalRefusal::Unavailable => "it couldn't be put to the owner",
    }
}

const fn browser_failed(failure: BrowserFailure) -> &'static str {
    match failure {
        BrowserFailure::NoPage => "no page was open",
        BrowserFailure::UnknownElement => "the page has no such element, or no longer",
        BrowserFailure::NotPossible => {
            "that element can't take that action, or the text is too long"
        }
        BrowserFailure::Timeout => "the page didn't load, or the action didn't finish, in time",
        BrowserFailure::LoadFailed => "the page couldn't be loaded",
        BrowserFailure::BrowserGone => "the browser stopped, or its connection broke",
        BrowserFailure::BadCommand => "the browser didn't understand what was asked",
        BrowserFailure::OtherOrigin => "the page isn't on the site that sign-in is for",
        BrowserFailure::OutOfMemory => "the computer most likely ran out of memory",
    }
}

const fn schedule(result: &ScheduleResult) -> Option<&'static str> {
    match result {
        ScheduleResult::Refused { reason } => Some(schedule_refused(*reason)),
        ScheduleResult::Denied => Some("scheduling is off here, or only the owner may do that"),
        ScheduleResult::Unasked { .. } => Some(
            "it wasn't put to the owner: its timing or its task doesn't work, they said no before, or no request can be made now",
        ),
        ScheduleResult::ScheduleError => Some(COULDNT),
        ScheduleResult::Created { .. }
        | ScheduleResult::Cancelled
        | ScheduleResult::NotFound
        | ScheduleResult::Listed { .. }
        | ScheduleResult::Resolved
        | ScheduleResult::Retried
        | ScheduleResult::Parked { .. }
        | ScheduleResult::HeldHooks { .. }
        | ScheduleResult::Dismissed
        | ScheduleResult::KeepsRunning { .. }
        | ScheduleResult::Proposed { .. } => None,
    }
}

const fn schedule_refused(reason: ScheduleRefusal) -> &'static str {
    match reason {
        ScheduleRefusal::ExceedsGrants => "it asked for more than this run is granted",
        ScheduleRefusal::MissingTimezone => "it named no time zone",
        ScheduleRefusal::UnknownTimezone => "it named a time zone that isn't known",
        ScheduleRefusal::InvalidSpec => "its timing can't be read, or never comes",
        ScheduleRefusal::NotInFuture => "its time isn't in the future, or doesn't exist that day",
        ScheduleRefusal::ChannelNotGranted => "it has nowhere it may send its answer",
        ScheduleRefusal::BadTask => "its task is empty, too long or can't be used",
        ScheduleRefusal::TooManyGrants => "it asked for too many grants",
        ScheduleRefusal::Full => "Hatchling keeps no more schedules",
        ScheduleRefusal::UnknownSource => "it was to start on something Hatchling can't vouch for",
        ScheduleRefusal::MaxFollowupDepth => "this run is itself the last of a row of follow-ups",
        ScheduleRefusal::FollowupTaken => "this run already asked for its one follow-up",
        ScheduleRefusal::BadDelay => "a follow-up can't wait that long, or not at all",
    }
}

const fn space(result: &SpaceResult) -> Option<&'static str> {
    match result {
        SpaceResult::Refused { reason } => Some(space_refused(*reason)),
        SpaceResult::Denied => Some(NOT_AVAILABLE),
        SpaceResult::SpaceError => Some(COULDNT),
        SpaceResult::Created { .. }
        | SpaceResult::Admitted { .. }
        | SpaceResult::Stored
        | SpaceResult::Value { .. }
        | SpaceResult::Removed
        | SpaceResult::TaskAdded { .. }
        | SpaceResult::TaskQueued { .. }
        | SpaceResult::PairingCode { .. }
        | SpaceResult::Changes { .. }
        | SpaceResult::Pushed { .. }
        | SpaceResult::ConflictLog { .. }
        | SpaceResult::MediaStored { .. }
        | SpaceResult::Media { .. } => None,
    }
}

const fn space_refused(reason: SpaceRefusal) -> &'static str {
    match reason {
        SpaceRefusal::NoSuchSpace => "this run is in no such space",
        SpaceRefusal::NotAdmitted => "it hasn't joined that space",
        SpaceRefusal::StaleAdmission => "it joined that space in another session",
        SpaceRefusal::PeerChanged => "someone else joined that space with that ticket",
        SpaceRefusal::Expired => "its time in that space is over: it has to join again",
        SpaceRefusal::BadName => "the name is blank, too long or can't be used",
        SpaceRefusal::BadKey => "the item's name can't be used",
        SpaceRefusal::BadValue => "what it would keep is too long",
        SpaceRefusal::NoSuchItem => "the space has no such item",
        SpaceRefusal::ExceedsGrants => "it asked for more than it's granted",
        SpaceRefusal::BadTask => "the task is blank or too long, or asks for too many grants",
        SpaceRefusal::NoSuchTask => "the space has no such task",
        SpaceRefusal::Full => "Hatchling keeps no more of those",
        SpaceRefusal::NotAllowed => "a run may not do that in a space",
        SpaceRefusal::SchedulerOff => "tasks can't run: scheduling is off here",
        SpaceRefusal::TooManyChanges => "it sent too many changes at once",
        SpaceRefusal::BadMedia => "the file is empty or can't be read",
        SpaceRefusal::MediaTooLarge => "the file is too large",
        SpaceRefusal::WrongMediaType => {
            "the file isn't of a kind Hatchling takes, or not of the one it said"
        }
        SpaceRefusal::NoSuchMedia => "the space has no such file",
    }
}

const fn subagent(result: &SubagentResult) -> Option<&'static str> {
    match result {
        SubagentResult::Refused { reason } => Some(match reason {
            SubagentRefusal::TooDeep => "a subagent can't start one of its own",
            SubagentRefusal::ExceedsGrants => "it asked for more than this run is granted",
            SubagentRefusal::BadBudget => "it asked for no steps, or for too many",
            SubagentRefusal::BadTask => {
                "the brief is empty or too long, or the reason to stop it is"
            }
            SubagentRefusal::LedgerSpent => {
                "this run has too few steps left for it, or has started as many as it may"
            }
            SubagentRefusal::Unavailable => "no subagent can be started here",
            SubagentRefusal::UnknownChild => {
                "this run has no such subagent, or was given its report"
            }
        }),
        SubagentResult::SubagentError => Some(COULDNT),
        SubagentResult::Spawned { .. } | SubagentResult::Report(_) => None,
    }
}

const fn artifact(result: &ArtifactResult) -> Option<&'static str> {
    match result {
        ArtifactResult::Refused { reason } => Some(delivery(*reason)),
        ArtifactResult::ApprovalRefused { reason, .. } => Some(unasked(*reason)),
        ArtifactResult::IdeaRefused { reason } => Some(idea(*reason)),
        ArtifactResult::BuildFailed { reason } => Some(build(*reason)),
        ArtifactResult::Denied => Some(NOT_AVAILABLE),
        ArtifactResult::ArtifactError => Some(COULDNT),
        ArtifactResult::Built { .. }
        | ArtifactResult::Delivered { .. }
        | ArtifactResult::Described { .. }
        | ArtifactResult::UnknownBuild
        | ArtifactResult::IdeaSaved { .. }
        | ArtifactResult::Ideas { .. }
        | ArtifactResult::ActivationProposed { .. } => None,
    }
}

/// Of what the agent's computer does, only a file or a folder that a side
/// chat's run was to give the owner (WO-078).
fn room(result: &RoomResult) -> Option<&'static str> {
    let RoomResult::NotHandedOver { reason } = result else {
        return None;
    };
    (reason == crate::hand_over::IN_A_SIDE_CHAT)
        .then_some("a side chat's run can't give the owner files: only the main chat's can")
}

const fn delivery(reason: DeliveryRefusal) -> &'static str {
    match reason {
        DeliveryRefusal::UnknownBuild => "there's no such build",
        DeliveryRefusal::Incomplete => "the build isn't finished, or it failed",
        DeliveryRefusal::HashMismatch => "the build's files changed since it was made",
        DeliveryRefusal::Blocked => "the check before sharing blocked it",
        DeliveryRefusal::GateError => "the check before sharing couldn't be made",
        DeliveryRefusal::BadTarget => "this run can't deliver to that place",
        DeliveryRefusal::DeliveryFailed => "it passed the check, and couldn't be written there",
    }
}

const fn idea(reason: IdeaRefusal) -> &'static str {
    match reason {
        IdeaRefusal::UnknownIdea => "there's no such idea",
        IdeaRefusal::BadText => "the idea's text is blank or too long",
        IdeaRefusal::Full => "Hatchling keeps no more ideas",
        IdeaRefusal::BadNote => "the note is blank, too long or can't be used",
        IdeaRefusal::TooManyNotes => "the idea has as many notes as it can",
        IdeaRefusal::BadDescription => "the description is blank, too long or can't be used",
        IdeaRefusal::ConfirmationRequired => "an idea is only built once that's confirmed",
        IdeaRefusal::NotConfirmed => "it wasn't confirmed, or that's over",
        IdeaRefusal::NoProposal => "nothing waits to be confirmed under that name",
        IdeaRefusal::UnreadableSource => "what the idea came from can't be read",
    }
}

const fn build(reason: BuildFailure) -> &'static str {
    match reason {
        BuildFailure::BadRequest => "the build's request can't be used",
        BuildFailure::UnknownBuilder => "there's no such builder",
        BuildFailure::CapabilityDenied => "that skill may not build",
        BuildFailure::BuilderFailed => "the builder failed, took too long or made too much",
        BuildFailure::BadOutput => "what the builder made can't be used",
        BuildFailure::Full => "Hatchling keeps no more builds",
        BuildFailure::UnknownKind => "Hatchling doesn't know that kind of build",
    }
}

#[cfg(test)]
#[path = "refusal_words_tests.rs"]
mod tests;
