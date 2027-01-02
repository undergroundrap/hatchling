use hatchling_core::subagent::{MAX_REFUSAL_BYTES, ToolUse};
use hatchling_core::{ActivationProposal, IdeaRef, RoomResult, WebHit};

use super::*;
use crate::run_trail::{ending_of, said_of};

/// What an agent or an owner might have said, in every place a response has
/// for text.
const THEIRS: &str = "https://private.example/secret-plan";

fn theirs() -> String {
    String::from(THEIRS)
}

fn webs() -> Vec<WebResult> {
    let mut all: Vec<_> = approvals()
        .into_iter()
        .map(|reason| WebResult::Unasked { reason })
        .collect();
    all.extend(told().map(|reason| WebResult::Refused { reason }));
    all.extend([
        WebResult::Denied { site: theirs() },
        WebResult::Expired { site: theirs() },
        WebResult::Off,
    ]);
    all
}

fn browsers() -> Vec<BrowserResult> {
    let failures = [
        BrowserFailure::NoPage,
        BrowserFailure::UnknownElement,
        BrowserFailure::NotPossible,
        BrowserFailure::Timeout,
        BrowserFailure::LoadFailed,
        BrowserFailure::BrowserGone,
        BrowserFailure::BadCommand,
        BrowserFailure::OtherOrigin,
        BrowserFailure::OutOfMemory,
    ];
    let mut all: Vec<_> = failures
        .into_iter()
        .map(|failure| BrowserResult::Failed { failure })
        .collect();
    let unasked = approvals().into_iter();
    all.extend(unasked.map(|reason| BrowserResult::Unasked { reason }));
    all.extend(told().map(|reason| BrowserResult::Refused { reason }));
    all.extend([
        BrowserResult::Denied { site: theirs() },
        BrowserResult::Expired { site: theirs() },
        BrowserResult::Off,
        BrowserResult::CodeDeclined,
        BrowserResult::CodeExpired,
    ]);
    all
}

const fn approvals() -> [ApprovalRefusal; 4] {
    [
        ApprovalRefusal::Denied,
        ApprovalRefusal::Paused,
        ApprovalRefusal::QueueFull,
        ApprovalRefusal::Unavailable,
    ]
}

/// What an agent is told of a site: the fixed sentences, and one that isn't.
fn told() -> impl Iterator<Item = String> {
    [
        crate::web_ops::OPERATOR_REFUSES,
        crate::web_ops::INSIDE,
        crate::web_ops::APPROVAL_GONE,
        crate::site_blocks::OWNER_BLOCKED,
        crate::site_blocks::UNREADABLE,
        crate::browser_ops::CHANGED_SINCE,
        crate::web_ops::OVER_UNHEARD,
        crate::web_ops::OVER_UNDONE,
        THEIRS,
    ]
    .into_iter()
    .map(String::from)
}

fn schedules() -> Vec<ScheduleResult> {
    let refusals = [
        ScheduleRefusal::ExceedsGrants,
        ScheduleRefusal::MissingTimezone,
        ScheduleRefusal::UnknownTimezone,
        ScheduleRefusal::InvalidSpec,
        ScheduleRefusal::NotInFuture,
        ScheduleRefusal::ChannelNotGranted,
        ScheduleRefusal::BadTask,
        ScheduleRefusal::TooManyGrants,
        ScheduleRefusal::Full,
        ScheduleRefusal::UnknownSource,
        ScheduleRefusal::MaxFollowupDepth,
        ScheduleRefusal::FollowupTaken,
        ScheduleRefusal::BadDelay,
    ];
    let refused = refusals.into_iter();
    let mut all: Vec<_> = refused
        .map(|reason| ScheduleResult::Refused { reason })
        .collect();
    all.extend([
        ScheduleResult::Denied,
        ScheduleResult::Unasked { reason: theirs() },
        ScheduleResult::ScheduleError,
    ]);
    all
}

fn spaces() -> Vec<SpaceResult> {
    let refusals = [
        SpaceRefusal::NoSuchSpace,
        SpaceRefusal::NotAdmitted,
        SpaceRefusal::StaleAdmission,
        SpaceRefusal::PeerChanged,
        SpaceRefusal::Expired,
        SpaceRefusal::BadName,
        SpaceRefusal::BadKey,
        SpaceRefusal::BadValue,
        SpaceRefusal::NoSuchItem,
        SpaceRefusal::ExceedsGrants,
        SpaceRefusal::BadTask,
        SpaceRefusal::NoSuchTask,
        SpaceRefusal::Full,
        SpaceRefusal::NotAllowed,
        SpaceRefusal::SchedulerOff,
        SpaceRefusal::TooManyChanges,
        SpaceRefusal::BadMedia,
        SpaceRefusal::MediaTooLarge,
        SpaceRefusal::WrongMediaType,
        SpaceRefusal::NoSuchMedia,
    ];
    let refused = refusals.into_iter();
    let mut all: Vec<_> = refused
        .map(|reason| SpaceResult::Refused { reason })
        .collect();
    all.extend([SpaceResult::Denied, SpaceResult::SpaceError]);
    all
}

fn subagents() -> Vec<SubagentResult> {
    let refusals = [
        SubagentRefusal::TooDeep,
        SubagentRefusal::ExceedsGrants,
        SubagentRefusal::BadBudget,
        SubagentRefusal::BadTask,
        SubagentRefusal::LedgerSpent,
        SubagentRefusal::Unavailable,
        SubagentRefusal::UnknownChild,
    ];
    let refused = refusals.into_iter();
    let mut all: Vec<_> = refused
        .map(|reason| SubagentResult::Refused { reason })
        .collect();
    all.push(SubagentResult::SubagentError);
    all
}

fn artifacts() -> Vec<ArtifactResult> {
    let proposal = ActivationProposal {
        activation: theirs(),
        idea: IdeaRef {
            idea: theirs(),
            revision: 1,
            sha256: theirs(),
        },
        build_kind: theirs(),
        builder: theirs(),
        description: theirs(),
        inputs: Vec::new(),
        request_hash: theirs(),
    };
    let deliveries = [
        DeliveryRefusal::UnknownBuild,
        DeliveryRefusal::Incomplete,
        DeliveryRefusal::HashMismatch,
        DeliveryRefusal::Blocked,
        DeliveryRefusal::GateError,
        DeliveryRefusal::BadTarget,
        DeliveryRefusal::DeliveryFailed,
    ];
    let ideas = [
        IdeaRefusal::UnknownIdea,
        IdeaRefusal::BadText,
        IdeaRefusal::Full,
        IdeaRefusal::BadNote,
        IdeaRefusal::TooManyNotes,
        IdeaRefusal::BadDescription,
        IdeaRefusal::ConfirmationRequired,
        IdeaRefusal::NotConfirmed,
        IdeaRefusal::NoProposal,
        IdeaRefusal::UnreadableSource,
    ];
    let builds = [
        BuildFailure::BadRequest,
        BuildFailure::UnknownBuilder,
        BuildFailure::CapabilityDenied,
        BuildFailure::BuilderFailed,
        BuildFailure::BadOutput,
        BuildFailure::Full,
        BuildFailure::UnknownKind,
    ];
    let mut all = vec![ArtifactResult::Denied, ArtifactResult::ArtifactError];
    let refused = deliveries.into_iter();
    all.extend(refused.map(|reason| ArtifactResult::Refused { reason }));
    let refused = ideas.into_iter();
    all.extend(refused.map(|reason| ArtifactResult::IdeaRefused { reason }));
    let failed = builds.into_iter();
    all.extend(failed.map(|reason| ArtifactResult::BuildFailed { reason }));
    let unasked = approvals().into_iter();
    all.extend(unasked.map(|reason| ArtifactResult::ApprovalRefused {
        proposal: proposal.clone(),
        reason,
    }));
    all
}

/// Every way a use of these tools is refused or fails, each list by itself.
fn every() -> Vec<Vec<SessionResponse>> {
    let egress = vec![EgressResult::Denied, EgressResult::EgressError];
    vec![
        egress.into_iter().map(SessionResponse::Egress).collect(),
        webs().into_iter().map(SessionResponse::Web).collect(),
        browsers()
            .into_iter()
            .map(SessionResponse::Browser)
            .collect(),
        schedules()
            .into_iter()
            .map(SessionResponse::Schedule)
            .collect(),
        spaces().into_iter().map(SessionResponse::Space).collect(),
        subagents()
            .into_iter()
            .map(SessionResponse::Subagent)
            .collect(),
        artifacts()
            .into_iter()
            .map(SessionResponse::Artifact)
            .collect(),
        vec![not_handed_over(crate::hand_over::IN_A_SIDE_CHAT)],
    ]
}

/// A file the agent was told, as `told`, that it can't give the owner.
fn not_handed_over(told: &str) -> SessionResponse {
    SessionResponse::Room(RoomResult::NotHandedOver {
        reason: String::from(told),
    })
}

/// Each way of being refused or failing has words of its own, whole within
/// the trail's bound, and never what the agent, a site or the owner said.
#[test]
fn every_refusal_has_fixed_words_that_hold_nobodys_own() {
    for list in every() {
        let count = list.len();
        let mut said: Vec<String> = Vec::new();
        for response in list {
            assert!(
                matches!(
                    ending_of(&response),
                    crate::run_trail::Ending::Refused | crate::run_trail::Ending::Failed
                ),
                "{response:?}"
            );
            let words = said_of(&response).unwrap();
            assert_eq!(Some(words.as_str()), of(&response), "whole");
            assert!(words.len() <= MAX_REFUSAL_BYTES, "{words}");
            assert!(!words.contains("private"), "{words}");
            assert!(!words.ends_with('.') && !words.contains(';'), "{words}");
            said.push(words);
        }
        said.sort();
        said.dedup();
        // Two of the same are two that say the same to the owner: an answer
        // that came too late for a browser's site and for its code don't.
        assert_eq!(said.len(), count, "{said:?}");
    }
}

/// A use that was done, or waits for the owner, has none; nor has one whose
/// reason isn't in the list.
#[test]
fn what_was_not_refused_has_no_words() {
    let done = [
        SessionResponse::Egress(EgressResult::Staged { held: 1 }),
        SessionResponse::Web(WebResult::Waiting {
            site: theirs(),
            request: theirs(),
        }),
        SessionResponse::Web(WebResult::Results {
            results: Vec::<WebHit>::new(),
        }),
        SessionResponse::Browser(BrowserResult::Closed),
        SessionResponse::Browser(BrowserResult::CodeWaiting { origin: theirs() }),
        SessionResponse::Schedule(ScheduleResult::NotFound),
        SessionResponse::Schedule(ScheduleResult::Proposed { when: theirs() }),
        SessionResponse::Space(SpaceResult::Stored),
        SessionResponse::Artifact(ArtifactResult::UnknownBuild),
        // One that failed, for a reason that isn't listed.
        not_handed_over(THEIRS),
    ];
    for response in done {
        assert_eq!(said_of(&response), None, "{response:?}");
    }
}

/// What a run's trail keeps of them: the tool, and those words once.
#[test]
fn a_trail_says_why_a_site_was_refused_and_not_which() {
    let mut trail = crate::run_trail::Trail::new(None, "session-1", "run-1");
    for site in [THEIRS, "https://other.example"] {
        let denied = WebResult::Denied {
            site: String::from(site),
        };
        trail.note(Some(ToolUse::WebPage), &SessionResponse::Web(denied));
    }
    let summary = serde_json::to_string(&trail.summary()).unwrap();
    assert_eq!(summary.matches("the owner said no to this site").count(), 1);
    assert!(!summary.contains(".example"), "{summary}");
}

/// In the browser the owner may have said no to one act, as a click that
/// orders something, so it isn't said to be the site; reading a page is a
/// site's.
#[test]
fn a_no_in_the_browser_isnt_said_to_be_the_sites() {
    let clicked = SessionResponse::Browser(BrowserResult::Denied { site: theirs() });
    assert_eq!(of(&clicked), Some("the owner said no to this"));
    let read = SessionResponse::Web(WebResult::Denied { site: theirs() });
    assert_eq!(of(&read), Some("the owner said no to this site"));
}
