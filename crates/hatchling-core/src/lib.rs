//! `hatchling-core`: the shared foundation every hatchling binary builds on.
//!
//! Part of [Hatchling](https://github.com/undergroundrap/hatchling), published so
//! [`hatchling-runtime`](https://crates.io/crates/hatchling-runtime) can be
//! installed. It carries no stability promise on its own.
//!
//! Licensed AGPL-3.0-or-later, with the additional terms in
//! [NOTICE.md](https://github.com/undergroundrap/hatchling/blob/main/NOTICE.md).
//!
//! This crate owns the cross-binary contract: identity newtypes, the
//! protocol framing and message types, kernel peer credentials, and the
//! small error type the contract can produce. It has no binaries, no
//! configuration, and no opinions about what runs on either end of the
//! socket — the agent and the broker each add their own behavior.

pub mod action;
pub mod answer;
pub mod browser;
pub mod builders;
pub mod carried;
pub mod chat_stream;
pub mod checks;
pub mod cli;
pub mod conversation;
pub mod error;
pub mod framing;
pub mod input_tokens;
pub mod log_level;
pub mod memory_answers;
pub mod memory_loop;
pub mod messages;
pub mod messages_stream;
pub mod model_api;
pub mod model_reasoning;
pub mod peer;
pub mod responses_stream;
pub mod room;
pub mod run_failure;
pub mod run_record;
pub mod run_tools;
pub mod schedule_said;
pub mod seat;
pub mod secret;
pub mod skill_text;
pub mod strict_json;
pub mod subagent;
#[cfg(test)]
mod test_socket;
pub mod types;
pub mod ui;
pub mod unbuilt;
pub mod unrun;

pub use error::Error;
pub use framing::{MAX_FRAME_BYTES, PROTOCOL_VERSION, fits_one_frame};
pub use input_tokens::{CachedShare, InputTokens};
pub use log_level::LogLevel;
pub use messages::{
    ActivationInput, ActivationProposal, AgentMessage, ApprovalRefusal, ArtifactInput,
    ArtifactInspection, ArtifactOp, ArtifactResult, ArtifactView, BrokerMessage, BrowserOp,
    BrowserResult, BuildFailure, BuildState, CHAT_MORE_BYTES, ChannelAccount, ChannelOp,
    ChannelResult, ChatOp, ChatResult, ConflictEntry, DeliveryRefusal, DeliveryTarget,
    DeviceChallenge, DeviceHello, DeviceRefusal, DeviceWelcome, EGRESS_PART_BYTES, EgressOp,
    EgressResult, FeedSpec, FoundIn, GoalsOp, GoalsResult, HeldFire, HeldHook, HookOp, HookResult,
    HookSource, IdeaRef, IdeaRefusal, IdeaSource, IdeaState, IdeaSummary, InspectionFinding,
    InspectionVerdict, LeftOut, MAX_SKILL_INPUT_BYTES, MAX_SKILL_OUTPUT_BYTES,
    MAX_SKILL_READ_BYTES, MediaHeader, MemoryOp, MemoryResult, ParkedSummary, QueryOp, QueryResult,
    ROOM_HEAD_BYTES, ROOM_READ_LINES, ROOM_TAIL_BYTES, ROOM_WAIT_MAX_SECS, ROOM_WAIT_SECS, RoomOp,
    RoomResult, RoomStopped, RoomText, SaidAnswer, SaidFound, SaidHit, SaidState, ScheduleGrant,
    ScheduleKind, ScheduleOp, ScheduleRefusal, ScheduleResult, ScheduleSpec, ScheduleSummary,
    ScriptEnd, ScriptRan, ScriptSummary, SessionRequest, SessionResponse, SkillEntry, SkillOp,
    SkillResult, SpaceOp, SpaceRefusal, SpaceResult, SuggestOp, SuggestResult, SuggestedFrom,
    SuggestionArea, SyncChange, SyncItem, WebHit, WebOp, WebResult,
};
pub use model_api::ModelApi;
pub use model_reasoning::ModelReasoning;
pub use peer::{PeerCredentials, peer_credentials};
pub use secret::{MAX_SECRET_BYTES, decode as decode_secret, encode as encode_secret};
pub use subagent::{
    ActivityEvent, ChildEnvelope, ChildFailure, ChildOutcome, ChildReport, ChildVerdict,
    FileAnswer, FileInEnded, FileOutEnded, SubagentEvent, SubagentOp, SubagentRefusal,
    SubagentResult, ToolRefusal, ToolTally, ToolUse, grant_label, parse_grant_label,
};
pub use types::{CapabilityName, CellId, PeerPid, PeerUid, SecretName, SocketPath};
