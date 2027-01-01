//! The local API's part of the protocol.
//!
//! Hatchling's API speaks this same protocol to external agents, scripts
//! and tools. Two things are its own: the [`ApiToken`] a caller may
//! present in its `Hello`, for a token provider (a hosted deployment's;
//! the local provider identifies callers by their socket instead), and
//! what the activity feed records about each call: the [`ApiRequest`]
//! kind and the [`ApiOutcome`], never the request's content.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{UiAction, UiRequest};

/// A bearer token, presented in `Hello` for a token provider.
///
/// Opaque to the protocol. Its `Debug` never shows it, so no log line or
/// panic message can carry one.
// Its memory is wiped when it's dropped; on the wire it's a plain string.
// (A plain comment, so the generated protocol schema doesn't change.)
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ApiToken(#[cfg_attr(feature = "schema", schemars(with = "String"))] Zeroizing<String>);

impl ApiToken {
    /// The token `text`, taken whole: its buffer is the one wiped.
    #[must_use]
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// The token's text, for the provider that checks it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiToken(<redacted>)")
    }
}

/// What one API call asked for: the request's kind, never its content
/// (a message's text, a file, a schedule's task).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ApiRequest {
    /// Opening the connection.
    Hello,
    /// Starting or resuming the event stream.
    Subscribe,
    /// [`UiAction::SendMessage`].
    SendMessage,
    /// [`UiAction::NewConversation`].
    NewConversation,
    /// [`UiAction::StopRun`].
    StopRun,
    /// [`UiAction::KeepGoing`].
    KeepGoing,
    /// [`UiAction::Decide`].
    Decide,
    /// [`UiAction::ManageSchedule`], [`UiAction::ChangeSchedule`] and
    /// [`UiAction::ReadScheduleScript`].
    ManageSchedule,
    /// [`UiAction::ListScheduleRuns`] (v52).
    ListScheduleRuns,
    /// [`UiAction::StopScheduleRun`] (v52).
    StopScheduleRun,
    /// [`UiAction::ListScheduleNotes`] (v53).
    ListScheduleNotes,
    /// [`UiAction::ClearScheduleNote`] (v53).
    ClearScheduleNote,
    /// [`UiAction::ManageGrants`]. Activity kept before v9 named it
    /// `manage_sites`.
    #[serde(alias = "manage_sites")]
    ManageGrants,
    /// [`UiAction::InvokeSkill`].
    InvokeSkill,
    /// [`UiAction::OpenArtifact`].
    OpenArtifact,
    /// [`UiAction::ShareArtifact`].
    ShareArtifact,
    /// [`UiAction::AttachArtifact`].
    AttachArtifact,
    /// [`UiAction::SaveFile`].
    SaveFile,
    /// [`UiAction::TakeControl`].
    TakeControl,
    /// [`UiAction::ReturnControl`].
    ReturnControl,
    /// [`UiAction::StopBrowser`].
    StopBrowser,
    /// [`UiAction::BrowserInput`].
    BrowserInput,
    /// [`UiAction::KeepSignedIn`].
    KeepSignedIn,
    /// [`UiAction::ManageProfiles`].
    ManageProfiles,
    /// [`UiAction::ManageSignIns`].
    ManageSignIns,
    /// [`UiAction::ManageChats`] (v50): which chat, or what it's called, is
    /// never recorded.
    ManageChats,
    /// [`UiAction::ManageGoals`].
    ManageGoals,
    /// [`UiAction::ManageMemory`].
    ManageMemory,
    /// [`UiAction::ManageSkills`].
    ManageSkills,
    /// [`UiAction::ListDecisions`].
    ListDecisions,
    /// [`UiAction::ListCovered`].
    ListCovered,
    /// [`UiAction::ReadUsage`].
    ReadUsage,
    /// [`UiAction::SetUsageLimits`].
    SetUsageLimits,
    /// [`UiAction::ReadModel`].
    ReadModel,
    /// [`UiAction::ReadSetup`].
    ReadSetup,
    /// [`UiAction::Pause`].
    Pause,
    /// [`UiAction::Resume`].
    Resume,
    /// [`UiAction::SetAway`].
    SetAway,
    /// [`UiAction::SetModel`].
    SetModel,
    /// [`UiAction::SetModelReasoning`].
    SetModelReasoning,
    /// [`UiAction::SwitchModelServer`].
    SwitchModelServer,
    /// [`UiAction::ReadFeed`].
    ReadFeed,
    /// [`UiAction::ManageSuggestions`].
    ManageSuggestions,
    /// [`UiAction::ManageReview`].
    ManageReview,
    /// [`UiAction::ManageRuns`].
    ManageRuns,
    /// [`UiAction::GiveCode`].
    GiveCode,
    /// [`UiAction::DeclineCode`].
    DeclineCode,
    /// [`UiAction::BeginFileIn`].
    BeginFileIn,
    /// [`UiAction::FileInPart`].
    FileInPart,
    /// [`UiAction::EndFileIn`].
    EndFileIn,
    /// [`UiAction::AnswerFile`].
    AnswerFile,
    /// [`UiAction::StartCall`].
    StartCall,
    /// [`UiAction::CallSound`].
    CallSound,
    /// [`UiAction::StopSpeaking`].
    StopSpeaking,
    /// [`UiAction::EndCall`].
    EndCall,
    /// [`UiAction::ListInbox`].
    ListInbox,
    /// [`UiAction::ListWaiting`].
    ListWaiting,
    /// [`UiAction::RemoveInboxFile`].
    RemoveInboxFile,
    /// [`UiAction::ListLibrary`].
    ListLibrary,
    /// [`UiAction::BeginFileOut`].
    BeginFileOut,
    /// [`UiAction::FileOutPart`].
    FileOutPart,
    /// [`UiAction::RemoveLibraryFile`].
    RemoveLibraryFile,
    /// [`UiAction::ListFolder`] (v8).
    ListFolder,
    /// [`UiAction::ManageSaid`] (v50).
    ManageSaid,
}

impl ApiRequest {
    /// The kind of `request`.
    #[must_use]
    pub const fn of(request: &UiRequest) -> Self {
        match request {
            UiRequest::Hello { .. } => Self::Hello,
            UiRequest::Subscribe { .. } => Self::Subscribe,
            UiRequest::Action { action, .. } => Self::of_action(action),
        }
    }

    /// The kind of `action`.
    #[must_use]
    pub const fn of_action(action: &UiAction) -> Self {
        match action {
            UiAction::SendMessage { .. } => Self::SendMessage,
            UiAction::NewConversation { .. } => Self::NewConversation,
            UiAction::StopRun { .. } => Self::StopRun,
            UiAction::KeepGoing { .. } => Self::KeepGoing,
            UiAction::Decide { .. } => Self::Decide,
            UiAction::ManageSchedule { .. }
            | UiAction::ChangeSchedule { .. }
            | UiAction::ReadScheduleScript { .. } => Self::ManageSchedule,
            UiAction::ListScheduleRuns {} => Self::ListScheduleRuns,
            UiAction::StopScheduleRun { .. } => Self::StopScheduleRun,
            UiAction::ListScheduleNotes { .. } => Self::ListScheduleNotes,
            UiAction::ClearScheduleNote { .. } => Self::ClearScheduleNote,
            UiAction::ManageGrants { .. } => Self::ManageGrants,
            UiAction::InvokeSkill { .. } => Self::InvokeSkill,
            UiAction::OpenArtifact { .. } => Self::OpenArtifact,
            UiAction::ShareArtifact { .. } => Self::ShareArtifact,
            UiAction::AttachArtifact { .. } => Self::AttachArtifact,
            UiAction::SaveFile { .. } => Self::SaveFile,
            UiAction::TakeControl { .. } => Self::TakeControl,
            UiAction::ReturnControl { .. } => Self::ReturnControl,
            UiAction::StopBrowser { .. } => Self::StopBrowser,
            UiAction::BrowserInput { .. } => Self::BrowserInput,
            UiAction::KeepSignedIn { .. } => Self::KeepSignedIn,
            UiAction::ManageProfiles { .. } => Self::ManageProfiles,
            UiAction::ManageSignIns { .. } => Self::ManageSignIns,
            UiAction::ManageChats { .. } => Self::ManageChats,
            UiAction::ManageGoals { .. } => Self::ManageGoals,
            UiAction::ManageMemory { .. } => Self::ManageMemory,
            UiAction::ManageSkills { .. } => Self::ManageSkills,
            UiAction::ListDecisions { .. } => Self::ListDecisions,
            UiAction::ListCovered {} => Self::ListCovered,
            UiAction::ReadUsage {} => Self::ReadUsage,
            UiAction::SetUsageLimits { .. } => Self::SetUsageLimits,
            UiAction::ReadModel {} => Self::ReadModel,
            UiAction::ReadSetup {} => Self::ReadSetup,
            UiAction::Pause {} => Self::Pause,
            UiAction::Resume {} => Self::Resume,
            UiAction::SetAway { .. } => Self::SetAway,
            UiAction::SetModel { .. } => Self::SetModel,
            UiAction::SetModelReasoning { .. } => Self::SetModelReasoning,
            UiAction::SwitchModelServer { .. } => Self::SwitchModelServer,
            UiAction::ReadFeed {} => Self::ReadFeed,
            UiAction::ManageSuggestions { .. } => Self::ManageSuggestions,
            UiAction::ManageReview { .. } => Self::ManageReview,
            UiAction::ManageRuns { .. } => Self::ManageRuns,
            UiAction::GiveCode { .. } => Self::GiveCode,
            UiAction::DeclineCode { .. } => Self::DeclineCode,
            UiAction::BeginFileIn { .. } => Self::BeginFileIn,
            UiAction::FileInPart { .. } => Self::FileInPart,
            UiAction::EndFileIn { .. } => Self::EndFileIn,
            UiAction::AnswerFile { .. } => Self::AnswerFile,
            UiAction::StartCall { .. } => Self::StartCall,
            UiAction::CallSound { .. } => Self::CallSound,
            UiAction::StopSpeaking { .. } => Self::StopSpeaking,
            UiAction::EndCall { .. } => Self::EndCall,
            UiAction::ListInbox {} => Self::ListInbox,
            UiAction::ListWaiting {} => Self::ListWaiting,
            UiAction::RemoveInboxFile { .. } => Self::RemoveInboxFile,
            UiAction::ListLibrary {} => Self::ListLibrary,
            UiAction::BeginFileOut { .. } => Self::BeginFileOut,
            UiAction::FileOutPart { .. } => Self::FileOutPart,
            UiAction::RemoveLibraryFile { .. } => Self::RemoveLibraryFile,
            UiAction::ListFolder { .. } => Self::ListFolder,
            UiAction::ManageSaid { .. } => Self::ManageSaid,
        }
    }
}

/// How the API answered one call.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ApiOutcome {
    /// The API passed the call to its backend and returned the backend's
    /// answer, whatever that answer was.
    Served,
    /// The API refused the call before any backend saw it: an
    /// unidentified caller, grants that do not cover it, a request out
    /// of order, or an action this backend does not offer.
    Refused,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::messages::{ScheduleOp, ScheduleSpec, SkillOp};
    use crate::ui::{Decision, FileContent, FileFormat};

    #[test]
    fn a_token_never_shows_in_debug_and_is_a_plain_string_on_the_wire() {
        let token = ApiToken::new(String::from("s3cret"));
        assert_eq!(format!("{token:?}"), "ApiToken(<redacted>)");
        assert_eq!(token.expose(), "s3cret");
        assert_eq!(serde_json::to_value(&token).unwrap(), json!("s3cret"));
        assert_eq!(
            serde_json::from_value::<ApiToken>(json!("s3cret")).unwrap(),
            token
        );
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one table row per request kind")]
    fn every_request_names_its_kind() {
        let action = |action: UiAction| UiRequest::Action {
            request_id: String::from("r"),
            action,
        };
        let id = || String::from("x");
        let plan = || crate::ui::SchedulePlan {
            when: ScheduleSpec::Once { at: id(), tz: id() },
            task: id(),
            channel: id(),
        };
        let cases = [
            (
                UiRequest::Hello {
                    schema_version: 3,
                    client: id(),
                    token: None,
                    side_chats: false,
                },
                ApiRequest::Hello,
            ),
            (
                UiRequest::Subscribe { after_seq: None },
                ApiRequest::Subscribe,
            ),
            (
                action(UiAction::SendMessage {
                    chat_id: id(),
                    text: id(),
                    memory: None,
                }),
                ApiRequest::SendMessage,
            ),
            (
                action(UiAction::NewConversation {
                    chat_id: id(),
                    idea: None,
                    forget: false,
                }),
                ApiRequest::NewConversation,
            ),
            (
                action(UiAction::Decide {
                    confirmation_id: id(),
                    revision: 1,
                    digest: id(),
                    decision: Decision::Approve,
                    keep: None,
                }),
                ApiRequest::Decide,
            ),
            (
                action(UiAction::ManageSchedule {
                    op: ScheduleOp::Cancel { id: id() },
                }),
                ApiRequest::ManageSchedule,
            ),
            (
                action(UiAction::ChangeSchedule {
                    id: id(),
                    was: Box::new(plan()),
                    to: Box::new(plan()),
                }),
                ApiRequest::ManageSchedule,
            ),
            (
                action(UiAction::ReadScheduleScript { id: id() }),
                ApiRequest::ManageSchedule,
            ),
            (
                action(UiAction::ListScheduleRuns {}),
                ApiRequest::ListScheduleRuns,
            ),
            (
                action(UiAction::StopScheduleRun {
                    schedule_id: id(),
                    run: id(),
                }),
                ApiRequest::StopScheduleRun,
            ),
            (
                action(UiAction::ListScheduleNotes { after: None }),
                ApiRequest::ListScheduleNotes,
            ),
            (
                action(UiAction::ClearScheduleNote { schedule_id: id() }),
                ApiRequest::ClearScheduleNote,
            ),
            (
                action(UiAction::InvokeSkill {
                    op: SkillOp::Invoke {
                        skill: id(),
                        capability: "read".parse().unwrap(),
                        input: String::new(),
                    },
                }),
                ApiRequest::InvokeSkill,
            ),
            (
                action(UiAction::OpenArtifact {
                    artifact_id: id(),
                    revision: 1,
                }),
                ApiRequest::OpenArtifact,
            ),
            (
                action(UiAction::ShareArtifact {
                    artifact_id: id(),
                    revision: 1,
                }),
                ApiRequest::ShareArtifact,
            ),
            (
                action(UiAction::AttachArtifact {
                    chat_id: id(),
                    artifact_id: id(),
                    revision: 1,
                }),
                ApiRequest::AttachArtifact,
            ),
            (
                action(UiAction::SaveFile {
                    chat_id: None,
                    name: id(),
                    format: FileFormat::Text,
                    content: FileContent::Text { text: id() },
                }),
                ApiRequest::SaveFile,
            ),
            (
                action(UiAction::TakeControl { session_id: id() }),
                ApiRequest::TakeControl,
            ),
            (
                action(UiAction::ReturnControl {
                    session_id: id(),
                    frame_sequence: 1,
                }),
                ApiRequest::ReturnControl,
            ),
            (
                action(UiAction::StopBrowser { session_id: id() }),
                ApiRequest::StopBrowser,
            ),
            (
                action(UiAction::StopRun { chat_id: id() }),
                ApiRequest::StopRun,
            ),
            (
                action(UiAction::KeepGoing { chat_id: id() }),
                ApiRequest::KeepGoing,
            ),
            (
                action(UiAction::BrowserInput {
                    session_id: id(),
                    input: crate::browser::OwnerInput::Scroll { down: true },
                }),
                ApiRequest::BrowserInput,
            ),
            (
                action(UiAction::KeepSignedIn { session_id: id() }),
                ApiRequest::KeepSignedIn,
            ),
            (
                action(UiAction::ManageProfiles {
                    op: crate::ui::ProfileOp::List,
                }),
                ApiRequest::ManageProfiles,
            ),
            (
                action(UiAction::ManageSignIns {
                    op: crate::ui::SignInOp::List,
                }),
                ApiRequest::ManageSignIns,
            ),
            (
                action(UiAction::ManageChats {
                    op: crate::ui::SideChatOp::List,
                }),
                ApiRequest::ManageChats,
            ),
            (
                action(UiAction::ManageGoals {
                    op: crate::ui::GoalOp::List,
                }),
                ApiRequest::ManageGoals,
            ),
            (
                action(UiAction::ManageMemory {
                    op: crate::ui::KeptOp::List {
                        after: None,
                        chat_id: None,
                    },
                }),
                ApiRequest::ManageMemory,
            ),
            (
                action(UiAction::ManageSaid {
                    op: crate::ui::SaidOp::ForgetAll,
                }),
                ApiRequest::ManageSaid,
            ),
            (
                action(UiAction::ManageSkills {
                    op: crate::ui::SkillsOp::List,
                }),
                ApiRequest::ManageSkills,
            ),
            (
                action(UiAction::ListDecisions { side_chats: true }),
                ApiRequest::ListDecisions,
            ),
            (action(UiAction::ListCovered {}), ApiRequest::ListCovered),
            (action(UiAction::ReadUsage {}), ApiRequest::ReadUsage),
            (
                action(UiAction::SetUsageLimits {
                    limits: crate::ui::UsageLimits::default(),
                }),
                ApiRequest::SetUsageLimits,
            ),
            (action(UiAction::ReadModel {}), ApiRequest::ReadModel),
            (action(UiAction::ReadSetup {}), ApiRequest::ReadSetup),
            (action(UiAction::Pause {}), ApiRequest::Pause),
            (action(UiAction::Resume {}), ApiRequest::Resume),
            (
                action(UiAction::SetAway {
                    after: crate::ui::AwayAfter::Never,
                }),
                ApiRequest::SetAway,
            ),
            (
                action(UiAction::SetModel {
                    name: None,
                    server: None,
                    endpoint: None,
                }),
                ApiRequest::SetModel,
            ),
            (
                action(UiAction::SetModelReasoning {
                    reasoning: None,
                    server: None,
                    endpoint: None,
                }),
                ApiRequest::SetModelReasoning,
            ),
            (
                action(UiAction::SwitchModelServer {
                    other: true,
                    server: None,
                    endpoint: None,
                }),
                ApiRequest::SwitchModelServer,
            ),
            (action(UiAction::ReadFeed {}), ApiRequest::ReadFeed),
            (
                action(UiAction::ManageSuggestions {
                    op: crate::ui::SuggestionOp::List,
                }),
                ApiRequest::ManageSuggestions,
            ),
            (
                action(UiAction::ManageReview {
                    op: crate::ui::ReviewOp::List,
                }),
                ApiRequest::ManageReview,
            ),
            (
                action(UiAction::ManageRuns {
                    op: crate::ui::RunsOp::List,
                }),
                ApiRequest::ManageRuns,
            ),
            (
                action(UiAction::GiveCode {
                    session_id: id(),
                    request_id: id(),
                    code: crate::ui::Concealed::new(String::from("1")),
                }),
                ApiRequest::GiveCode,
            ),
            (
                action(UiAction::DeclineCode {
                    session_id: id(),
                    request_id: id(),
                }),
                ApiRequest::DeclineCode,
            ),
            (
                action(UiAction::BeginFileIn {
                    chat_id: id(),
                    name: id(),
                    bytes: 1,
                }),
                ApiRequest::BeginFileIn,
            ),
            (
                action(UiAction::FileInPart {
                    upload_id: id(),
                    seq: 0,
                    data: String::from("eA=="),
                }),
                ApiRequest::FileInPart,
            ),
            (
                action(UiAction::EndFileIn { upload_id: id() }),
                ApiRequest::EndFileIn,
            ),
            (
                action(UiAction::StartCall {
                    chat_id: id(),
                    voice: None,
                }),
                ApiRequest::StartCall,
            ),
            (
                action(UiAction::CallSound {
                    call_id: id(),
                    seq: 0,
                    data: String::from("AAA="),
                }),
                ApiRequest::CallSound,
            ),
            (
                action(UiAction::StopSpeaking { call_id: id() }),
                ApiRequest::StopSpeaking,
            ),
            (
                action(UiAction::EndCall { call_id: id() }),
                ApiRequest::EndCall,
            ),
            (
                action(UiAction::AnswerFile {
                    upload_id: id(),
                    give: true,
                }),
                ApiRequest::AnswerFile,
            ),
            (action(UiAction::ListInbox {}), ApiRequest::ListInbox),
            (action(UiAction::ListWaiting {}), ApiRequest::ListWaiting),
            (
                action(UiAction::RemoveInboxFile { name: id() }),
                ApiRequest::RemoveInboxFile,
            ),
            (action(UiAction::ListLibrary {}), ApiRequest::ListLibrary),
            (
                action(UiAction::BeginFileOut {
                    id: id(),
                    file: None,
                }),
                ApiRequest::BeginFileOut,
            ),
            (
                action(UiAction::ListFolder { id: id(), from: 0 }),
                ApiRequest::ListFolder,
            ),
            (
                action(UiAction::FileOutPart {
                    download_id: id(),
                    seq: 0,
                }),
                ApiRequest::FileOutPart,
            ),
            (
                action(UiAction::RemoveLibraryFile { id: id() }),
                ApiRequest::RemoveLibraryFile,
            ),
        ];
        for (request, kind) in cases {
            assert_eq!(ApiRequest::of(&request), kind, "{request:?}");
        }
        assert_eq!(
            ApiRequest::of_action(&UiAction::StopBrowser { session_id: id() }),
            ApiRequest::StopBrowser
        );
        assert_eq!(
            serde_json::to_value(ApiRequest::ManageSchedule).unwrap(),
            json!("manage_schedule")
        );
        assert_eq!(
            serde_json::to_value(ApiOutcome::Refused).unwrap(),
            json!("refused")
        );
    }
}
