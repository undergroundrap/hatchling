//! The frontend wire protocol: the frames the UI receives and
//! the actions it sends.
//!
//! One schema, two generated sides. These types, with every session
//! type in [`crate::messages`] and [`crate::subagent`], are the source
//! of truth: `hatchling-dev protocol-schema` derives
//! `frontend/protocol/schema.json` from them, and the frontend
//! generates its TypeScript types from that file. Editing either
//! output by hand fails a drift check on its side.
//!
//! # Versioning
//!
//! [`UI_SCHEMA_VERSION`] versions this protocol. A breaking change
//! bumps it, and the two ends must match exactly. A mismatch is a
//! user-facing event, not a bare refusal: [`negotiate`] answers with
//! [`UiResponse::Incompatible`] carrying a sentence a person can act
//! on ([`incompatibility_message`]), and the frontend builds the same
//! sentence from the same templates when it is the newer side.
//!
//! # Replay
//!
//! Every event carries a sequence number, strictly increasing within
//! a session's stream. The client keeps the highest number it has
//! applied and, on reconnect, resumes by sending
//! [`UiRequest::Subscribe`] with that number as `after_seq`. Events are idempotent: an
//! event at or below the client's mark is a duplicate and is dropped.
//! A client whose mark is past the `kept_to` it is welcomed with, or that
//! is welcomed with none, drops its mark and subscribes from the start:
//! the numbers began anew, or what it had last isn't kept any more.
//! A confirmation is decided at most once: once the client has seen
//! [`UiEventBody::ConfirmationDecided`] for it, replaying its request
//! never presents it again. One that stops waiting without a decision,
//! because it lapsed or was withdrawn, is closed the same way
//! ([`UiEventBody::ConfirmationClosed`]): nothing can be decided on it,
//! and it is never presented as waiting again.
//!
//! # Interactive surfaces (v2)
//!
//! The agent's status, artifacts and files, and the live browser, in
//! [`surfaces`]; who drives a shared surface, in [`control`]. A browser
//! session's control moves only by [`UiEventBody::BrowserControl`]
//! handoffs that [`Control::after`] allows.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::PROTOCOL_VERSION;
use crate::messages::{
    BuildFailure, DeliveryRefusal, ScheduleOp, ScheduleRefusal, ScheduleResult, ScheduleSpec,
    SkillOp, SkillResult,
};
use crate::subagent::{
    ActivityEvent, ChildVerdict, FileAnswer, FileInEnded, FileOutEnded, HarnessOutcome,
    SubagentEvent, ToolUse,
};

pub mod api;
pub mod call;
pub mod control;
pub mod files;
pub mod operator;
pub mod parts;
pub mod runs;
pub mod surfaces;

pub use api::{ApiOutcome, ApiRequest, ApiToken};
pub use call::{CALL_SOUND_BYTES, CallOver, CallRefusal, CallState, CallUpdate, HeardWords};
pub use control::{Actor, Control, Handoff};
pub use files::{
    FILE_IN_BYTES, FILE_IN_NAME_BYTES, FILE_IN_PART_BYTES, FOLDER_PAGE, FileHeld, FileHeldState,
    FileIn, FileInRefusal, FileOffered, FileOutRefusal, FileWithheld, FolderEntry, FolderOffered,
    InboxFile, LibraryFile, LibraryFolder, LibraryRemoved, LibraryStanding, WaitingFile,
};
pub use runs::{
    CallSide, RunsOp, RunsResult, TRACE_CALLS_PAGE, TRACE_PART_BYTES, TracedCall, TracedRun,
};
pub use surfaces::{
    AgentState, ArtifactBody, ArtifactRefusal, ArtifactRevision, BrowserAction, BrowserFrame,
    BrowserSession, BrowserState, ControlRefusal, FileContent, FileFormat, FileRefusal, ImageType,
    InlineImage, UiArtifact,
};

/// The frontend protocol's version. A breaking change bumps it.
///
/// 2: the interactive surfaces.
/// 3: the local API: `Hello`'s token, the `not_granted`
/// refusal, and `api_call` activity.
/// 4: coding-harness runs: `harness_run` activity.
/// 5: files into the Room's inbox (WO-041): the file-in and inbox
/// actions, the `file_in` event, and `file_in` activity.
/// 6: files the agent hands the owner (WO-041): the `file_offered` and
/// `file_withheld` events, and `file_out` activity.
/// 7: the Library in the app (WO-041): its list, a file read out in
/// parts, removal, the `library_changed` event, and when a file was kept.
/// 8: the Library's folders (WO-043): listed with every item's
/// conversation and reply, a folder's list in pages, a file of a folder
/// read out, the conversation's bytes read and files in all, and a
/// folder's count of files in Activity.
/// 9: grants bound to keys and scopes (WO-036): a confirmation's
/// `grant_key` and `scopes` in place of `session` and `always`, the
/// `approve_day` decision, whether a standing yes was kept,
/// `manage_grants` in place of `manage_sites`, and `list_covered`.
/// 10: the skills the owner enables (WO-046): `manage_skills`, to list
/// what the broker found, enable one bound to the digest the owner saw,
/// and disable one.
/// 11: Stop (WO-051): `stop_run`, the owner's, to end a chat's run in
/// flight, answered `run_stopped` or `nothing_to_stop`.
/// 12: Keep going (WO-053): `keep_going`, the owner's, to have the next
/// run carry on from one that stopped before it was done, answered
/// `message_accepted` or `nothing_to_continue`.
/// 15: several memories on one card (WO-055): a confirmation's `items`,
/// each memory's fields in order.
/// 16: the context panel and the model in use (WO-056): a run summary's
/// `model`, `chat_id` and `context_parts`.
/// 17: a memory waiting on the owner's Review (WO-057): the review kind
/// `remember`, for one asked in a conversation that read from outside or by
/// a background run.
/// 18: the owner's say over automatic memory (WO-057): `manage_memory`'s
/// `mode` and `set_mode`, a kept memory's `kept_by`, and a chat notice's
/// `remembered`, the memory it says was kept.
/// 19: what a working chat run has spent and is waiting on (#775): an
/// `agent_step`'s `tokens`, and `loading`, the model its server is
/// loading.
/// 20: why a run's uses were refused or failed (#834): a `run_summary`'s
/// `refusals`, each a tool and the broker's reason, never what a call
/// carried.
/// 21: the memory loop on the Memory page (WO-058 slice 3): a kept
/// memory's `merged`, and `manage_memory`'s `loop` and `set_loop`,
/// answered `loop`. One the loop kept is `kept_by` automatic from a `run`.
/// 22: the owner runs the memory loop now (#846): `manage_memory`'s
/// `run_loop`, answered `loop`.
/// 23: why the memory loop asked whether a memory is still so (#857): a
/// kept memory's `loop_asked`.
/// 24: the owner's memory as one document (WO-059 slice 1):
/// `manage_memory`'s `document`, answered `document`.
/// 25: the owner saves it (WO-059 slice 2): `manage_memory`'s
/// `save_document`, answered `would_save`, `saved`, `changed_since` or
/// `not_saved`; a kept memory's `from` may be `edit`.
/// 26: an answer written with thinking off says so (#876): a
/// `run_summary`'s `thinking_off`, the calls the agent sent with its
/// model's thinking turned off after one went with it on.
/// 27: the owner reads what each run's model was sent and answered
/// (WO-060 slice 2): `manage_runs`'s `list`, `trace` and `call`.
/// 28: the memory map (WO-062 slice 1): `manage_memory`'s `usage`,
/// answered `usage`; a kept memory's `from` may be `loop`.
/// 30: thinking effort chosen in the app (WO-063): `set_model_reasoning`,
/// and a model's `reasoning_configured` and `reasoning_chosen`.
/// 29: the memory tidy (WO-062 slice 3): a review item of kind `tidy`
/// with its `candidates`, `manage_review`'s `tidy`, answered `decided` or
/// `bad_choice`.
/// 31: a model's progress as it streams (WO-064): an `agent_step`'s
/// `estimated`, its `tokens` counted from the streamed reply's events so
/// far, which the reply's own count replaces when it ends.
/// 32: what model calls cost (WO-066 slice 4): a usage report's
/// `prices_of`, each day's and model's `cost_micro_usd`, and a model's
/// `unlisted`.
/// 33: a spend limit (WO-066 slice 4): the limits' `daily_spend_micro_usd`
/// and `monthly_spend_micro_usd`, and what's spent's `cost_today_micro_usd`
/// and `cost_month_micro_usd`.
/// 34: a usage report's `limits_unread` and `spent_unread` (#1022).
/// 35: any number of model servers (WO-066 slice 5): the model's
/// `servers` and the `server` in use, a server's `label`, and a switch's
/// `server` and `endpoint`.
/// 36: a run waiting on a busy server (#1066): an `agent_step`'s `busy`.
/// 37: answers too long for a frame (#863): `manage_memory`'s `list` by
/// the page, with its `after` and its answer's `next`, and an action's
/// refusal `too_big`.
/// 38: all that approving a waiting memory keeps or retires: a review
/// item's `fields`.
/// 39: how much of what a model read came from its server's cache (#814):
/// a usage report's `cached_tokens`, each day's and each model's.
/// 40: messages the memory loop passes over (#806): its report's
/// `elsewhere`, `server` and `reads_all`, and `manage_memory`'s
/// `set_loop_reads`, answered `loop`.
/// 41: what the agent forgets (WO-068): a review item's kind `forget`, and
/// `manage_memory`'s `recently_forgotten`, answered `recently_forgotten`,
/// and `restore`, answered `restored`.
/// 42: a kept memory's one-line description (#1107): `Kept`'s
/// `description`.
/// 43: what a chain of corrections and merges retired before (#1153):
/// `Kept`'s `earlier`.
/// 44: the skills a run was told of (WO-069): a run summary's `skills`.
/// 45: a chat run Hatchling stopped while it answered (WO-044): the
/// activity event `run_interrupted`.
/// 46: the owner's pause (WO-070): the actions `pause` and `resume`,
/// answered `paused` and `resumed`, and the setup's `paused`.
/// 47: schedules that keep running while the owner is away (WO-070):
/// `manage_schedule`'s `keep-running`, answered `keeps-running`, and a
/// schedule summary's `keeps_running`.
/// 48: after how long without the owner Hatchling pauses itself (WO-070):
/// the action `set_away`, answered `away`, and the setup's `away`.
/// 49: what a run did outside itself, counted (WO-053): a run summary's
/// `did`.
/// 50: a call with the agent (#610): the actions `start_call`, `call_sound`,
/// `stop_speaking` and `end_call`, answered `call_started`, `call_taken` or
/// `call_refused`, the frame `call`, a chat message's
/// `spoken`, and the activity event `called`. A run summary's `did` says
/// what was changed after the last command, `unrun` (WO-073). A schedule on
/// hold is listed for the owner though it has grants the connection lacks,
/// with how many, `grants_not_shown`; `manage_schedule`'s `list-held-hooks`,
/// answered `held-hooks` (#1293); and the browser failure `out_of_memory`
/// (#1352). A goal's `category`, on it, when it's set and when it's changed
/// (#1383); where an idea was answered, `answered_in` (#612); the frame
/// `action_part`, which begins an answer too long for one frame, where such
/// an answer was refused as `too_big` before; and the newest event the
/// stream keeps for a connection, the welcome's `kept_to`. The action
/// `change_schedule`, answered `schedule_change` (WO-076). The action
/// `answer_file`, the owner's yes or no to a file with a secret, answered
/// `file_answered` (#612); a file that waits for it (#1525): the answer
/// `file_in_waits`, the event `file_held`, the action `list_waiting`, answered
/// `waiting_files`, and by whose word it ended, `answered` in its activity.
/// `manage_grants`'s `block`, `unblock` and `list_blocked`, answered `blocked`, `unblocked`,
/// `blocked_sites`, `blocks_full`, `not_a_site` and `store_shut`, and the
/// refusal of the owner's input to a browser, `site_blocked` (WO-077). Side
/// chats (WO-078), each with what it shares (WO-082): the action
/// `manage_chats`, answered `chats`;
/// `hello` with `side_chats`, without which a client is sent nothing of
/// one; the event `chats_changed`; the chat an `agent_status`, an
/// `agent_step` and a `messages_joined` are of, and the one a status waits
/// for; `list_decisions` with `side_chats`, and the chat a decision was asked
/// in; the refusals `no_such_chat` and `main_chat_only`; and what a chat was
/// shown to share as a message was sent, `memory`, refused `chat_shares`. A
/// schedule that is an approved script's says so, with how its last run
/// went, `script`; a confirmation's field that is a program's text, `code`;
/// the action `read_schedule_script`, answered `schedule_script`; and the
/// activity event `script_ran` (WO-079). `set_model` and
/// `set_model_reasoning` name the `server` and `endpoint` the owner was
/// shown, and change nothing once another answers (#1441). What the owner
/// wrote before (WO-081): the action `manage_said`, answered `said`;
/// `new_conversation`'s `forget`; a run summary's `said`; and what went and
/// what stayed of it, when a memory is `forgotten` or the memory document
/// is `saved`. A run summary's `answers`, and the chats they were
/// `answered_in` (#1494). A separate chat may read others that the owner picks
/// (#1494): `set_memory`'s and a side chat's `uses`, its `used_others`, the
/// chats that one made separate `left`, the refusals `pick_uses_others`,
/// `is_picked`, `no_such_pick` and `not_separate`, and a run summary's
/// `looked_in`. The memory loop's report says when its last try came to
/// nothing, and why, `failed` (#1539).
///
/// 51: how many memories can't be read, `unread`, with those `listed` and in the
/// memory map's `usage` (#1571).
///
/// 52: the runs of schedules that go on now (#1584): `list_schedule_runs`,
/// answered `schedule_runs`, which also says whose last run the owner stopped;
/// `stop_schedule_run` stops one, answered `schedule_run_stopped` or
/// `schedule_run_over`; the `schedule` event's outcome `ended`; and the
/// activity event `run_stopped`.
///
/// 53: where a schedule's run got to when a limit stopped it, for the owner to
/// see and clear: `list_schedule_notes`, answered `schedule_notes`, and
/// `clear_schedule_note`, answered `schedule_note_cleared` or
/// `schedule_note_not_cleared`.
pub const UI_SCHEMA_VERSION: u16 = 53;

/// The incompatibility sentence when the frontend is newer than the
/// backend. `{frontend}` and `{backend}` are replaced by the versions.
pub const FRONTEND_NEWER: &str = "frontend v{frontend} needs broker \u{2265} v{frontend}; broker is v{backend} \u{2014} restart the broker to update";

/// The incompatibility sentence when the backend is newer than the
/// frontend. `{frontend}` and `{backend}` are replaced by the versions.
pub const BACKEND_NEWER: &str = "broker v{backend} needs frontend \u{2265} v{backend}; frontend is v{frontend} \u{2014} reload the frontend to update";

/// The placeholder in the templates for the frontend's version.
const FRONTEND_SLOT: &str = "{frontend}";

/// The placeholder in the templates for the backend's version.
const BACKEND_SLOT: &str = "{backend}";

/// A frame the UI sends.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiRequest {
    /// The first frame on a connection: the UI's protocol version.
    Hello {
        /// The UI's [`UI_SCHEMA_VERSION`].
        schema_version: u16,
        /// Who is connecting, for the broker's log.
        client: String,
        /// A token for a token provider (a hosted deployment's). The
        /// local API identifies its callers by their socket and ignores
        /// it; a UI sends `null`.
        token: Option<ApiToken>,
        /// Whether the client knows side chats (v50, WO-078): for as long
        /// as the connection lasts. One that doesn't say so is sent what
        /// it would be if there were none: nothing said, done or asked in
        /// one, nor that the list of them changed, and a `kept_to` that
        /// counts none of it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        side_chats: bool,
    },
    /// Start the event stream, or resume it after a reconnect.
    Subscribe {
        /// The highest sequence number the client has applied, or
        /// `None` to start from the oldest retained event.
        after_seq: Option<u64>,
    },
    /// A user action, answered by one [`UiResponse::ActionResult`]
    /// carrying the same `request_id`.
    Action {
        /// The client's id for this request.
        request_id: String,
        /// What the user asked for.
        action: UiAction,
    },
}

/// A frame the UI receives.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiResponse {
    /// The versions match: the connection is open.
    Welcome {
        /// The backend's [`UI_SCHEMA_VERSION`].
        schema_version: u16,
        /// The backend's session protocol version
        /// ([`PROTOCOL_VERSION`]).
        session_protocol: u16,
        /// The grants this connection holds: what a schedule it creates
        /// may be given, and what the app shows such a schedule may do.
        /// Empty from an older broker, and left off the wire when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        grants: Vec<crate::ScheduleGrant>,
        /// The newest event the stream held for this connection when it
        /// opened (v50): once the UI has it, or a later one, it has all
        /// that the stream still kept for it. That isn't all that ever
        /// happened: the stream keeps a bounded number of events. Nor does
        /// it say anything of the answers to actions, which aren't ordered
        /// against events. None when the stream held none. Lower than the
        /// last event the UI has, or none when it has one, the numbers
        /// began anew or that event is gone, and the UI can't go by its
        /// mark ("Replay" in the module docs).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept_to: Option<u64>,
    },
    /// The versions differ. The connection is refused, and `message`
    /// says what to do about it.
    Incompatible {
        /// The UI's version.
        frontend: u16,
        /// The backend's version.
        backend: u16,
        /// A sentence for the person at the UI.
        message: String,
    },
    /// One event on the stream.
    Event(UiEvent),
    /// The first of an answer too long for one frame, or what goes on from
    /// it (v50): its lists go on in the next part, and end in the
    /// [`Self::ActionResult`] with the same `request_id` ([`parts`]).
    ActionPart {
        /// The `request_id` of the action answered.
        request_id: String,
        /// This part of what happened.
        result: UiActionResult,
    },
    /// The answer to one [`UiRequest::Action`], or the last part of it.
    ActionResult {
        /// The `request_id` of the action answered.
        request_id: String,
        /// What happened.
        result: UiActionResult,
    },
    /// News of the call this connection started (v50): sent to no other,
    /// and not an event, so it's never numbered or kept.
    Call {
        /// The call, as its start answered.
        call_id: String,
        /// The news.
        update: CallUpdate,
    },
}

/// One event on the UI's stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UiEvent {
    /// Strictly increasing within a session's stream.
    pub seq: u64,
    /// When the backend emitted it, RFC 3339.
    pub ts: String,
    /// What happened.
    pub body: UiEventBody,
}

impl UiEvent {
    /// An activity event at `seq`, with its state derived by
    /// [`activity_state`] and its time taken from the event.
    #[must_use]
    pub fn activity(seq: u64, event: ActivityEvent) -> Self {
        let state = activity_state(&event.kind);
        Self {
            seq,
            ts: event.ts.clone(),
            body: UiEventBody::Activity { event, state },
        }
    }
}

/// What an event is about.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiEventBody {
    /// An activity-monitor event, with its state for the feed.
    Activity {
        /// The event, as the activity-monitor contract defines it.
        event: ActivityEvent,
        /// The row state the feed shows for it.
        state: ActivityState,
    },
    /// A chat message.
    ChatMessage(ChatMessage),
    /// A build or delivery changed state.
    Artifact(ArtifactStatus),
    /// A schedule fired, finished, or was cancelled.
    Schedule(ScheduleNotice),
    /// The agent asks the user to approve or deny something.
    Confirmation(ConfirmationRequest),
    /// A confirmation was decided. It is never presented again.
    ConfirmationDecided {
        /// The confirmation decided.
        confirmation_id: String,
        /// The revision the decision applied to.
        revision: u64,
        /// The decision.
        decision: Decision,
    },
    /// A confirmation stopped waiting without a decision. Nothing can be
    /// decided on it any more, and it is never presented as waiting again.
    ConfirmationClosed {
        /// The confirmation closed.
        confirmation_id: String,
        /// The revision that was waiting.
        revision: u64,
        /// Why it stopped waiting.
        reason: ConfirmationClosure,
    },
    /// What the agent is doing now (v2).
    AgentStatus {
        /// The state.
        state: AgentState,
        /// What it is about, in the user's words. Untrusted text.
        detail: String,
        /// The side chat it is said of (v50, WO-078): none is the main one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
        /// The chat whose run this one's message waits for, while it does
        /// (v50, WO-078): the owner's chats have one run at a time, and the
        /// message sent first goes first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waits_for: Option<String>,
    },
    /// The step a working agent just started, as the broker serves it
    /// (v23). The next [`Self::AgentStatus`] ends it. It says what kind of
    /// thing is being done, and never what with: no command, path, page or
    /// words.
    AgentStep {
        /// The tool it is using, named by what the tool does; none while
        /// it waits for its model.
        tool: Option<ToolUse>,
        /// The tokens the run's model has written so far, as its server
        /// reported them (v19, #775): told again after each of its replies.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens: Option<u64>,
        /// The model the run waits for, while its server on this machine
        /// is still loading it (v19, #775): its first answer after a
        /// restart can take a minute or two. The broker's word, from the
        /// server's own list of what it has loaded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loading: Option<String>,
        /// Whether `tokens` is an estimate (v31, WO-064): what the run's
        /// model had written before this call, and the call's own as its
        /// streamed reply's events so far, a number the egress proxy counted
        /// and nothing of what they say. The call's real count replaces it
        /// when it ends, and a call that counts nothing takes it back. Each
        /// estimate is told at most twice a second.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        estimated: bool,
        /// Whether the model's server just turned the run's call away for too
        /// many requests (v36, #1066), HTTP 429: the run may wait and ask
        /// again. The next step, the model's when it asks again, says it no
        /// more.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        busy: bool,
        /// The side chat its run answers (v50, WO-078): none is the main one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
    },
    /// The run answering the owner took more of their messages into it
    /// (v24): the oldest `count` of those sent since the one it was
    /// started for. Its answer is for all of them, and no run is started
    /// for them.
    MessagesJoined {
        /// How many.
        count: u32,
        /// The side chat they were sent in (v50, WO-078): none is the main
        /// one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
    },
    /// The owner's side chats changed: one was opened, renamed or deleted
    /// (v50, WO-078). The list is read again. It says none of their titles.
    ChatsChanged {},
    /// An artifact was listed or changed: its whole record (v2).
    ArtifactListed(UiArtifact),
    /// The owner put a file in the Room's inbox (v5).
    FileIn(FileIn),
    /// A file of the owner's waits for their yes, or no longer does (v50,
    /// #1525).
    FileHeld(FileHeld),
    /// The agent handed the owner a file, kept in the Library (v6).
    FileOffered(FileOffered),
    /// The agent tried to hand the owner a file, and it was withheld (v6).
    FileWithheld(FileWithheld),
    /// The agent handed the owner a folder, kept in the Library (v8).
    FolderOffered(FolderOffered),
    /// The Library changed: a file was removed. Its list is read again
    /// (v7).
    LibraryChanged {},
    /// A file was sent in a chat, as an artifact revision (v2).
    Attachment {
        /// The chat.
        chat_id: String,
        /// Stable across replays.
        message_id: String,
        /// Who sent it.
        author: ChatAuthor,
        /// The artifact.
        artifact_id: String,
        /// Its revision.
        revision: u32,
        /// What was said with it. Untrusted text.
        text: String,
    },
    /// A browser session appeared or changed (v2).
    BrowserSession(BrowserSession),
    /// A new snapshot of a browser session's page (v2).
    BrowserFrame(BrowserFrame),
    /// One action on a browser session's page, for its log (v2).
    BrowserAction(BrowserAction),
    /// A browser session's control moved by one handoff (v2).
    BrowserControl {
        /// The session.
        session_id: String,
        /// The handoff.
        handoff: Handoff,
        /// The newest frame of the page when it happened. On
        /// [`Handoff::Resumed`] it is a frame the agent captured after
        /// the user handed back: the agent looked again before acting.
        frame_sequence: u64,
    },
    /// A browser session's page asks for a one-time code, or the request
    /// moved on (WO-030).
    BrowserCode {
        /// The session.
        session_id: String,
        /// The request.
        request_id: String,
        /// The origin the code is for, `https://host[:port]`.
        origin: String,
        /// Where it stands.
        state: CodeState,
    },
}

/// The state the activity feed shows for an event. `Interrupted` is a
/// killed child, distinct from `Failed`: a killed child did not fail.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActivityState {
    /// Still running.
    Pending,
    /// Finished and completed its brief.
    Success,
    /// Finished with only part of its brief done.
    Partial,
    /// Died or timed out on its own.
    Failed,
    /// Killed by its parent.
    Interrupted,
}

/// The feed state for an activity event.
///
/// Per the activity-monitor contract: spawned and progress are pending,
/// a finish is its verdict, a kill is interrupted, and a failure is
/// failed. An API call the API served is a success, and one it refused
/// is failed. A run's summary is a record of a session that ended: a
/// success, whatever its tools' endings. A file in that was put is a
/// success, as is one the owner said no to; one refused is failed, and one
/// not known either way, let go before it was whole, or never answered for,
/// was interrupted.
#[must_use]
pub const fn activity_state(event: &SubagentEvent) -> ActivityState {
    match event {
        SubagentEvent::Spawned { .. } | SubagentEvent::Progress { .. } => ActivityState::Pending,
        SubagentEvent::Finished {
            verdict: ChildVerdict::Ok,
            ..
        }
        | SubagentEvent::ApiCall {
            outcome: ApiOutcome::Served,
            ..
        }
        | SubagentEvent::HarnessRun {
            outcome: HarnessOutcome::Done,
            ..
        }
        | SubagentEvent::RunSummary { .. }
        | SubagentEvent::FileIn {
            ended: FileInEnded::Placed,
            ..
        }
        // Done as the owner said.
        | SubagentEvent::FileIn {
            answered: Some(FileAnswer::No),
            ..
        }
        | SubagentEvent::FileOut {
            ended: FileOutEnded::Offered,
            ..
        }
        | SubagentEvent::Called { .. } => ActivityState::Success,
        SubagentEvent::ScriptRan { ran, .. } => match ran.end {
            crate::ScriptEnd::Done => ActivityState::Success,
            crate::ScriptEnd::Busy | crate::ScriptEnd::Lost => ActivityState::Interrupted,
            crate::ScriptEnd::Exited { .. }
            | crate::ScriptEnd::Signaled { .. }
            | crate::ScriptEnd::OutOfTime
            | crate::ScriptEnd::NotStarted => ActivityState::Failed,
        },
        SubagentEvent::Finished {
            verdict: ChildVerdict::Partial,
            ..
        }
        | SubagentEvent::HarnessRun {
            outcome: HarnessOutcome::NeedsClarification,
            ..
        } => ActivityState::Partial,
        SubagentEvent::Killed { .. }
        | SubagentEvent::RunInterrupted { .. }
        | SubagentEvent::RunStopped { .. }
        | SubagentEvent::FileIn {
            ended: FileInEnded::Unknown | FileInEnded::Abandoned,
            ..
        }
        | SubagentEvent::FileOut {
            ended: FileOutEnded::Unchecked,
            ..
        } => ActivityState::Interrupted,
        SubagentEvent::Failed { .. }
        | SubagentEvent::FileIn {
            ended: FileInEnded::Refused,
            ..
        }
        | SubagentEvent::FileOut {
            ended: FileOutEnded::Withheld | FileOutEnded::Refused,
            ..
        }
        | SubagentEvent::ApiCall {
            outcome: ApiOutcome::Refused,
            ..
        }
        | SubagentEvent::HarnessRun {
            outcome: HarnessOutcome::Failed | HarnessOutcome::TimedOut | HarnessOutcome::Refused,
            ..
        } => ActivityState::Failed,
    }
}

/// One chat message. Its time is its event's `ts`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChatMessage {
    /// The chat it belongs to.
    pub chat_id: String,
    /// Stable across replays.
    pub message_id: String,
    /// Who wrote it.
    pub author: ChatAuthor,
    /// Plain text. The UI renders it as text, never as markup.
    pub text: String,
    /// The run that wrote it, by its cell id, when an agent run did: the
    /// broker's own word, which the activity record's run summary names
    /// too. Never read from the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Whether the run that wrote it answered at a limit, by its agent's
    /// own exit status: out of steps, room, time or tokens (WO-051). What
    /// the owner asked may be unfinished, and they may keep it for later
    /// ([`SuggestionOp::Keep`]). Said only of an answer in their chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub out_of_steps: bool,
    /// The memory this notice says the broker kept automatically, by its
    /// id as [`KeptOp::List`] lists it (v18, WO-057): for the app's link to
    /// forget it. The broker's word, said only on its own notice. Never
    /// read from the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remembered: Option<String>,
    /// The lasting wish that one took the place of, by its id as
    /// [`KeptOp::Restore`] takes it (v50, WO-081): for the app's button to
    /// bring it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brings_back: Option<String>,
    /// Whether the owner said it in a call, and these are the words their
    /// voice was turned into (v50). The broker's own word: no message an
    /// app or a channel sends carries it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoken: bool,
}

/// Who wrote a chat message.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChatAuthor {
    /// The person at the UI.
    User,
    /// The agent.
    Agent,
    /// Hatchling itself (notices, not the agent's words).
    System,
}

/// A build or delivery state change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ArtifactStatus {
    /// A build started.
    Building {
        /// The build.
        build_id: String,
        /// The builder kind (`"document"`, `"page"`, ...).
        build_kind: String,
    },
    /// A build finished.
    Built {
        /// The build.
        build_id: String,
        /// The builder kind.
        build_kind: String,
    },
    /// A build failed, for a typed reason.
    Failed {
        /// The build.
        build_id: String,
        /// The builder kind.
        build_kind: String,
        /// Why.
        failure: BuildFailure,
    },
    /// A build was delivered.
    Delivered {
        /// The build.
        build_id: String,
    },
    /// A delivery was refused, for a typed reason.
    Refused {
        /// The build.
        build_id: String,
        /// Why.
        refusal: DeliveryRefusal,
    },
}

/// A schedule's state change. Its time is its event's `ts`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ScheduleNotice {
    /// A scheduled run started.
    Fired {
        /// The schedule.
        schedule_id: String,
    },
    /// A scheduled run finished. A script's (WO-079) may have failed, or not
    /// have run: its `script_ran` event says how it went, and so does
    /// `last` in its schedule's listing.
    Completed {
        /// The schedule.
        schedule_id: String,
    },
    /// A scheduled run failed.
    Failed {
        /// The schedule.
        schedule_id: String,
        /// Redacted detail.
        detail: String,
    },
    /// A scheduled run is over, and nothing of it is delivered or kept now
    /// (v52, #1584): it was stopped, it waits to run again, or its answer
    /// waits while Hatchling is paused.
    Ended {
        /// The schedule.
        schedule_id: String,
    },
    /// The schedule was cancelled.
    Cancelled {
        /// The schedule.
        schedule_id: String,
    },
}

/// The agent asks the user to approve or deny something.
///
/// What is asked is the broker's record of one frozen action (WO-027): its
/// digest, and its fields in the order the owner reviews them, the broker's
/// first and the agent's after, each labeled with who stated it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConfirmationRequest {
    /// Stable across replays.
    pub confirmation_id: String,
    /// Bumped when the request changes. A decision names the revision
    /// it applies to, and a stale one is rejected.
    pub revision: u64,
    /// The chat it belongs to, if any.
    pub chat_id: Option<String>,
    /// What is being asked, as plain text: the broker's name for the
    /// operation, never the agent's words.
    pub summary: String,
    /// When the request lapses, RFC 3339, if it does.
    pub expires_at: Option<String>,
    /// The digest of the exact action the approval would run. A decision
    /// names it.
    pub digest: String,
    /// The action's fields, in review order.
    pub fields: Vec<ConfirmationField>,
    /// The grant a standing yes on it would make, as the broker names it
    /// (WO-036): `web.visit:https://a.example` for a site. `None` for a
    /// request only ever approved once. Never the agent's words.
    pub grant_key: Option<String>,
    /// The scopes it can be approved for, in this order: what the request's
    /// kind allows, and no other. A decision for a scope not here is
    /// refused ([`DecisionRejection::NotOffered`]).
    pub scopes: Vec<GrantScope>,
    /// What approving it does, in a few words, when that's more than
    /// allowing it once: "Remember it" for something the agent asks to
    /// keep. The broker's, never the agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<String>,
    /// Each thing a batch asks for, in order (WO-055, v15): the memories a
    /// task asked to keep, gathered on one card, each with its own fields.
    /// Empty for any request that isn't a batch, whose `fields` say it all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ConfirmationItem>,
}

/// One thing a batch confirmation asks for (WO-055): its fields, in review
/// order, each labeled with who stated it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConfirmationItem {
    /// Its fields.
    pub fields: Vec<ConfirmationField>,
}

/// The owner's Feed page as a schedule's delivery target: a run delivering
/// here is kept as a post on the page, and goes nowhere else. Only the owner
/// may point a schedule at it.
pub const FEED_PAGE: &str = "feed";

/// The owner's Ideas page as a schedule's delivery target: a run for it
/// suggests ideas there, and its answer goes nowhere. Only the owner may
/// point a schedule at it.
pub const IDEAS_PAGE: &str = "ideas";

/// Where a suggestion on the Ideas page stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SuggestionState {
    /// Waiting for the owner.
    Suggested,
    /// The owner started it: their chat box was filled with it.
    Started,
    /// The owner set it aside.
    Dismissed,
    /// The owner started it, and the run in the conversation they
    /// started for it answered them, with steps to spare. The broker's
    /// finding: that an answer was shown, not that the idea was carried
    /// out.
    Answered,
    /// It waited too long: the owner neither started it nor set it
    /// aside. The broker's finding, never the agent's.
    Stale,
    /// What it came from is gone: its goal was closed or removed. The
    /// broker's finding, never the agent's.
    SourceGone,
}

/// Where a suggestion came from, as the broker found it when the idea was
/// suggested: the broker's record, never the agent's words.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SuggestionSource {
    /// One of the owner's goals, open when the idea was suggested.
    Goal {
        /// The goal's id.
        id: String,
        /// The goal's title then.
        title: String,
    },
    /// The owner kept it for later, from a chat whose run ran out of
    /// steps ([`SuggestionOp::Keep`]): what it would do is their own
    /// words, and its run is that chat's.
    Chat,
}

/// Where an idea was answered: the broker's record, never the agent's
/// words.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AnsweredIn {
    /// The run whose answer it was, as its chat message
    /// ([`ChatMessage::run`]) and the owner's Activity name it.
    pub run: String,
    /// The chat the answer was shown in.
    pub chat_id: String,
}

/// Where an idea was answered as it was kept, or none for anything that
/// isn't one: a card that couldn't be read would take the owner's whole
/// page with it.
fn answered_in_or_none<'de, D>(deserializer: D) -> Result<Option<AnsweredIn>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let kept = serde_json::Value::deserialize(deserializer)?;
    Ok(AnsweredIn::deserialize(kept).ok())
}

/// A suggestion on the owner's Ideas page: the agent's words, all but
/// where it came from, which run suggested it and where it was answered,
/// which are the broker's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Suggestion {
    /// Its id.
    pub suggestion_id: String,
    /// Its title.
    pub title: String,
    /// What it would do.
    pub summary: String,
    /// Why it would help them, as the agent said.
    pub why: String,
    /// Where it would help.
    pub area: crate::messages::SuggestionArea,
    /// When it was suggested, or last brought back by the owner, RFC 3339:
    /// what it has waited since.
    pub suggested_at: String,
    /// Where it stands.
    pub state: SuggestionState,
    /// The tool groups doing it would use, as the agent said: none for
    /// one that needs none, or one kept before needs were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<crate::run_tools::ToolGroup>,
    /// Where it came from: none for one kept before sources were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SuggestionSource>,
    /// The run that suggested it, as the owner's Activity names it:
    /// empty for one kept before runs were.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
    /// v31: where the run said it stopped, of a card the owner kept from
    /// a chat ([`SuggestionSource::Chat`]): the last answer of the run
    /// that ran out of steps, as the agent wrote it, trimmed. The agent's
    /// claim, never checked, and never given to a run started from the
    /// card. None for any other card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_said: Option<String>,
    /// v50: where it was answered, of a card that is
    /// ([`SuggestionState::Answered`]), and still of one the owner set aside
    /// since. Starting it again or bringing it back takes it away. None for
    /// one never answered, or answered before this was kept.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "answered_in_or_none"
    )]
    pub answered_in: Option<AnsweredIn>,
}

/// An operation on the owner's Ideas page, from their app.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SuggestionOp {
    /// List the suggestions, the newest first: those with a source come
    /// before any kept before sources were.
    List,
    /// Mark one started: the owner took it to their chat.
    Start {
        /// It, as listed.
        id: String,
    },
    /// Set one aside.
    Dismiss {
        /// It, as listed.
        id: String,
    },
    /// Bring one set aside back.
    Restore {
        /// It, as listed.
        id: String,
    },
    /// Keep for later what the owner asked in the chat run `run`, whose
    /// answer ran out of steps: a card in their own words, waiting on
    /// the page. Only what the broker offered, in the conversation open
    /// now.
    Keep {
        /// The run, by its cell id, as its answer named it.
        run: String,
    },
}

/// The result of a [`SuggestionOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SuggestionResult {
    /// The suggestions, the newest first.
    Listed {
        /// They.
        suggestions: Vec<Suggestion>,
    },
    /// It was changed: as it now stands.
    Changed {
        /// It, boxed (v31): a card is many times the size of any other
        /// answer here. Written as the card itself.
        suggestion: Box<Suggestion>,
    },
    /// No suggestion has the id.
    NotFound,
    /// The broker keeps no Ideas page: scheduled work is off.
    Off,
    /// The broker couldn't read or change the page; its log says why.
    Failed,
}

/// What a background loop may not apply itself, waiting for the owner on
/// their Review page (WO-054): proposed by the loop, never applied by it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReviewItem {
    /// Its id.
    pub item_id: String,
    /// The loop that proposed it, such as `memory`.
    pub proposed_by: String,
    /// What kind of change it is.
    pub kind: ReviewKind,
    /// The record it would change, by its handle (`memory:<id>`), when it
    /// changes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// What would change, as the loop proposed it.
    pub change: String,
    /// Why, as the loop said it.
    pub why: String,
    /// Where it came from: the handles it cites.
    pub evidence: Vec<String>,
    /// When it was proposed, RFC 3339.
    pub proposed_at: String,
    /// Where it stands.
    pub state: ReviewState,
    /// When the owner decided, RFC 3339, once they have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<String>,
    /// A tidy's memories (v29, WO-062): each one the owner may keep or
    /// forget. Empty for every other kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<TidyCandidate>,
    /// What approving a memory keeps or retires beside its words and its
    /// reason (v38): what kind it is, whether it records that something
    /// isn't so, what it replaces, when it applies, and the day to check
    /// it again. Read as the list is, for a memory that waits; empty for
    /// every other item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<ConfirmationField>,
}

/// A memory a tidy proposes the owner might forget (v29, WO-062).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TidyCandidate {
    /// The memory, by its listed id, `<scope>/<id>`.
    pub memory: String,
    /// Its words, as kept, cut at a character's end past 280 bytes.
    pub words: String,
    /// Why it's proposed.
    pub why: TidyWhy,
    /// What the owner chose, once they have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<TidyChoice>,
}

/// Why a tidy proposes a memory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum TidyWhy {
    /// Not given to a run in 90 days.
    Unused {
        /// When it last was, Unix seconds; none if never since the broker
        /// began keeping track.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_used: Option<u64>,
    },
    /// Past the day it was to be checked again.
    Due {
        /// That day, `YYYY-MM-DD`.
        check_by: String,
    },
    /// A duplicate the memory loop found, past what it merges in a run.
    Duplicate,
}

/// What became of a tidy's memory, as the owner chose.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TidyChoice {
    /// Kept: not proposed again.
    Kept,
    /// Forgotten.
    Forgotten,
    /// Not forgotten: it changed after it was proposed, or was already
    /// gone.
    Changed,
}

/// What kind of change a review item is: each one a loop may not make
/// on its own (WO-054).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    /// Replace one of the owner's preferences, boundaries or commitments.
    Replace,
    /// Remove one of them.
    Remove,
    /// A fact about who the owner is.
    Identity,
    /// Something its checks couldn't resolve.
    Unresolved,
    /// Install new guidance: what changes how the agent works.
    Guidance,
    /// Remember something about the owner (WO-057): asked in a conversation
    /// that read from outside, or by a background run, so it's kept only if
    /// the owner approves. Approved, the broker keeps it at once.
    Remember,
    /// Memories the owner might forget, each kept or forgotten by them
    /// (v29, WO-062): proposed by the memory loop when the memory outgrows
    /// what a run can be shown. Only the owner's choice forgets one.
    Tidy,
    /// Forget one of the owner's memories (v41, WO-068): asked by the agent
    /// where the owner's word didn't settle it. Approved, the broker
    /// forgets it at once, and the owner may restore it for 30 days.
    Forget,
}

/// Where a review item stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    /// It waits for the owner.
    Waiting,
    /// The owner approved it: its loop applies it, checking its target
    /// hasn't changed.
    Approved,
    /// The owner rejected it: nothing changes.
    Rejected,
    /// Its target changed after it was proposed: approving it does
    /// nothing.
    Stale,
}

/// An operation on the owner's Review page (WO-054).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewOp {
    /// List the items, the newest first.
    List,
    /// Approve one waiting item, or reject it.
    Decide {
        /// It, as listed.
        item_id: String,
        /// Approve, or reject.
        approve: bool,
    },
    /// Decide a waiting tidy (v29, WO-062): forget the memories at the
    /// places `forget` names, from 0, and keep the rest.
    Tidy {
        /// It, as listed.
        item_id: String,
        /// The places of the memories to forget: none keeps them all.
        forget: Vec<u32>,
    },
}

/// The result of a [`ReviewOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ReviewResult {
    /// The items, the newest first.
    Listed {
        /// They.
        items: Vec<ReviewItem>,
    },
    /// It was decided: as it now stands.
    Decided {
        /// It.
        item: Box<ReviewItem>,
    },
    /// No item has the id.
    NotFound,
    /// It isn't waiting: decided already, or stale.
    NotWaiting {
        /// Where it stands.
        state: ReviewState,
    },
    /// The choice doesn't fit the item (v29): a tidy decided as an
    /// approval, another kind as a tidy, or a place repeated or past its
    /// memories. Nothing is decided.
    BadChoice,
    /// The broker keeps no Review page: scheduled work is off.
    Off,
    /// The broker couldn't read or change the page; its log says why.
    Failed,
}

/// A post on the owner's Feed page: what one scheduled run wrote for it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FeedPost {
    /// Its id.
    pub post_id: String,
    /// When it was kept, RFC 3339.
    pub written_at: String,
    /// What the run wrote, as the output gate cleared it: the agent's words,
    /// its first line the title.
    pub text: String,
}

/// A decision the owner made, kept: the card as they were shown it, and what
/// they decided.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DecisionRecord {
    /// The confirmation.
    pub confirmation_id: String,
    /// The side chat it was asked in: none for the main one, as in every
    /// record from before there were others (WO-078).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// What was asked, the broker's words.
    pub summary: String,
    /// Its fields, in review order, each labelled with who stated it.
    pub fields: Vec<ConfirmationField>,
    /// What they decided.
    pub decision: Decision,
    /// When, RFC 3339.
    pub decided_at: String,
    /// Whether that chat was kept separate as it asked (WO-082): what was
    /// asked, the summary and the fields, goes when the chat is deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

/// One field of what a confirmation asks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConfirmationField {
    /// What the field is, in the broker's words.
    pub label: String,
    /// Its value, as plain text, whole: never cut short.
    pub value: String,
    /// Who stated the value.
    pub source: FieldSource,
    /// Whether the value is a program's text (v50, WO-079): shown line by
    /// line, as it's written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
}

/// Who stated a confirmation field's value.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FieldSource {
    /// The broker: it resolved or checked the value itself.
    Broker,
    /// The agent: words it wrote, which the action will use as they are.
    Agent,
}

/// A user's decision on a confirmation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Go ahead, this once.
    Approve,
    /// Go ahead, and for the rest of the task: the agent's session, which
    /// in a chat is the answer ([`GrantScope::Task`]).
    ApproveSession,
    /// Go ahead, and for 24 hours by the broker's clock
    /// ([`GrantScope::Day`]).
    ApproveDay,
    /// Go ahead, and always, until the owner revokes it
    /// ([`GrantScope::Always`]).
    ApproveAlways,
    /// Do not.
    Deny,
}

impl Decision {
    /// The scope it approves for; `None` for a denial.
    #[must_use]
    pub const fn scope(self) -> Option<GrantScope> {
        match self {
            Self::Approve => Some(GrantScope::Once),
            Self::ApproveSession => Some(GrantScope::Task),
            Self::ApproveDay => Some(GrantScope::Day),
            Self::ApproveAlways => Some(GrantScope::Always),
            Self::Deny => None,
        }
    }
}

/// How long a yes lasts (WO-036). A request offers only the scopes its
/// kind allows ([`ConfirmationRequest::scopes`]).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GrantScope {
    /// This request, as it was shown.
    Once,
    /// The rest of the task: the agent's session.
    Task,
    /// 24 hours from the decision, by the broker's clock.
    Day,
    /// Until the owner revokes it.
    Always,
}

/// What a standing grant allows (WO-036).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum GrantKind {
    /// Reading a site's pages, and visiting it in the agent's browser.
    #[serde(rename = "web.visit")]
    WebVisit,
}

/// An operation on the owner's standing grants (WO-036).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GrantOp {
    /// List them.
    List,
    /// Revoke one, by its key: it covers nothing from then on, a running
    /// task included.
    Revoke {
        /// The grant's key, as listed: `web.visit:https://a.example`.
        key: String,
    },
    /// Block a site for good (WO-077): its host, every name under it, and
    /// every port. The agent can't reach it from then on, isn't asked about
    /// it, and what it holds there is let go, in running tasks too.
    Block {
        /// The site, as its card shows it: `https://host[:port]`. A leading
        /// `www.` is dropped when two labels remain.
        site: String,
    },
    /// Lift a block (WO-077). It gives nothing back: the next visit asks.
    Unblock {
        /// The host, as listed.
        host: String,
    },
    /// List the sites blocked.
    ListBlocked,
}

/// A site the owner blocked for good (WO-077).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BlockedSite {
    /// What's blocked: this host, every name under it, and every port.
    pub host: String,
    /// When the owner blocked it, RFC 3339.
    pub blocked_at: String,
}

/// Where a standing grant stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GrantState {
    /// It covers what its key names.
    Covering,
    /// A 24-hour grant the broker's clock reads earlier than it has before:
    /// it covers nothing until the clock catches up, and can be revoked.
    ClockBehind,
}

/// One of the owner's standing grants.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StandingGrant {
    /// Its key, the broker's: `web.visit:https://a.example`.
    pub key: String,
    /// What it allows.
    pub kind: GrantKind,
    /// What it allows it on: for a site, `https://host[:port]`.
    pub target: String,
    /// How long it lasts: [`GrantScope::Day`] or [`GrantScope::Always`].
    pub scope: GrantScope,
    /// When the owner made it, RFC 3339.
    pub made_at: String,
    /// When it ends, RFC 3339: a 24-hour grant's. `None` for always.
    pub ends_at: Option<String>,
    /// Where it stands.
    pub state: GrantState,
}

/// How a request a standing grant covered reached its site.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CoveredVia {
    /// A page read.
    Fetch,
    /// A page the agent's browser opened, or a site a page of it needed.
    Browser,
}

/// A request a standing grant covered, so the owner wasn't asked (WO-036):
/// kept, the owner's alone, in a log of its own.
///
/// A task's first requests under a grant are each kept with the address the
/// agent asked for; past those, a record counts them as the count doubles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CoveredRecord {
    /// The grant that covered it, as listed: `web.visit:https://a.example`.
    pub key: String,
    /// How long that grant lasts: [`GrantScope::Day`] or
    /// [`GrantScope::Always`].
    pub scope: GrantScope,
    /// The address the agent asked for, the agent's words: what a standing
    /// grant lets it send. `None` for a record that counts.
    pub url: Option<String>,
    /// How it reached the site.
    pub via: CoveredVia,
    /// The task it was for, as the broker knows it.
    pub task: String,
    /// How many of the task's requests the grant had covered, this one
    /// included.
    pub count: u64,
    /// When, RFC 3339.
    pub at: String,
}

/// The result of a [`GrantOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum GrantResult {
    /// The grants not ended, in the order they were made.
    Listed {
        /// The grants.
        grants: Vec<StandingGrant>,
    },
    /// The grant was revoked.
    Revoked,
    /// No grant has that key.
    NotFound,
    /// The broker keeps no grants: the operator hasn't given it a place to.
    Off,
    /// The broker couldn't read or change them; its log says why.
    Failed,
    /// The site is blocked (WO-077).
    Blocked {
        /// What is blocked now: this host, every name under it, and every
        /// port.
        host: String,
    },
    /// The block was lifted: the next visit asks.
    Unblocked,
    /// The sites blocked, by host.
    BlockedSites {
        /// The sites.
        sites: Vec<BlockedSite>,
    },
    /// As many sites are blocked as the broker keeps: lift one first.
    BlocksFull,
    /// What was to be blocked isn't a site's `https` address.
    NotASite,
    /// It wasn't blocked: the store for blocked sites can't be opened. It
    /// keeps no list, so nothing is blocked.
    StoreShut,
}

/// The model usage the broker counted, as the model server reported it
/// with each reply: never what the agent says it used.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageReport {
    /// Whether the broker counts usage: it does wherever scheduling is on,
    /// which every chat and run needs.
    pub counted: bool,
    /// Each of the last seven days on this machine's clock, today first,
    /// days without a call included.
    pub days: Vec<UsageDay>,
    /// Each model's use over those days, the most tokens first.
    pub models: Vec<UsageModel>,
    /// The limits the owner set.
    pub limits: UsageLimits,
    /// The tokens counted against those limits.
    pub spent: UsageSpent,
    /// When the prices the broker counts costs at were read, `YYYY-MM-DD`
    /// (WO-066).
    #[serde(default)]
    pub prices_of: String,
    /// Whether the limits are there and couldn't be read (#1022).
    ///
    /// `limits` is then none, and the broker holds back every model call
    /// until they can be read. A client that sets limits mustn't send these
    /// back as the owner's: the others would be taken away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limits_unread: bool,
    /// Whether what's been counted this month couldn't all be read
    /// (#1022).
    ///
    /// `spent` is then nothing, and the broker holds back the model calls a
    /// limit needs the count for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spent_unread: bool,
}

/// The most model tokens, and the most spent on paid model calls, the
/// owner allows.
///
/// They're read and written together. Past a token limit, the broker
/// refuses every model call until it resets; past a spend limit, every
/// paid one. A day resets at midnight, a month on the 1st, on this
/// machine's clock.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct UsageLimits {
    /// The most tokens in a day; none when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_tokens: Option<u64>,
    /// The most tokens in a calendar month; none when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_tokens: Option<u64>,
    /// The most paid model calls may cost in a day, in millionths of a
    /// US dollar; none when unset. Zero allows no paid call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_spend_micro_usd: Option<u64>,
    /// The most paid model calls may cost in a calendar month, in
    /// millionths of a US dollar; none when unset. Zero allows no paid
    /// call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_spend_micro_usd: Option<u64>,
}

/// The model Hatchling uses, and the models its server has: what the
/// owner chooses from in the app.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelState {
    /// The model's server, as the operator set it; none when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// The model the operator set (`HATCHLING_SCHEDULER_MODEL_NAME`):
    /// the one used unless the owner chose another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured: Option<String>,
    /// The model the owner chose in the app, used over the configured
    /// one; none when they haven't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<String>,
    /// The models the server has, by their ids, when it lists them: a
    /// local server answering in plain HTTP does. None when it doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<Vec<String>>,
    /// The window of the model in use, in tokens: as its server says,
    /// when it's loaded, else as the operator declared it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u32>,
    /// All the model in use takes, in bytes, when it's loaded and its
    /// server says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// How much of that runs on the CPU, more slowly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_cpu: Option<u64>,
    /// The other server the operator set up, that the owner may switch
    /// to: none when there's one. With [`ModelState::switched`], the
    /// operator's first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<ModelServer>,
    /// Whether the owner switched to the operator's other server: the
    /// endpoint and the configured model above are its.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switched: bool,
    /// Every server the operator set up, the first first, each by its
    /// name: the owner may switch to any of them. Left out when there's
    /// one, or none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<ModelServer>,
    /// The name of the server in use, one of [`ModelState::servers`]';
    /// none when they're left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// How hard the operator set the server in use to think (#877): what
    /// runs send unless the owner chose otherwise. Left out when it's the
    /// provider's default.
    #[serde(default, skip_serializing_if = "provider_default")]
    pub reasoning_configured: crate::ModelReasoning,
    /// How hard the owner chose the model in use to think, in the app
    /// (WO-063), used over the operator's; none when they haven't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_chosen: Option<crate::ModelReasoning>,
}

/// Whether `reasoning` is the provider's default: what a model's wire form
/// leaves out.
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
fn provider_default(reasoning: &crate::ModelReasoning) -> bool {
    *reasoning == crate::ModelReasoning::ProviderDefault
}

/// A model's server the operator set up, and the model they set on it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelServer {
    /// The name the operator gave it: `first` for the one in the
    /// service's settings, `other` for the other there, and a file's
    /// name for one in their directory of servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The API's base URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// The model's id on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// How the vault opens.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum VaultTier {
    /// With a key file on this machine, by itself after a restart.
    File,
    /// With a code from an authenticator app.
    Totp,
    /// With a security key.
    HardwareKey,
}

/// Who can open the vault: how, and how many. Never a key's name or id,
/// and never anything that opens it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VaultProtection {
    /// How it opens.
    pub tier: VaultTier,
    /// The security keys that open it.
    pub keys: u32,
    /// The backup codes left.
    pub codes: u32,
    /// Whether the owner never confirmed saving those codes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub codes_unconfirmed: bool,
}

/// What's set up on this machine, for the app's checklist.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetupState {
    /// Who can open the vault.
    pub vault: VaultProtection,
    /// When the last backup was made, in Unix seconds, as of this start of
    /// the broker: making one restarts it. None when there's been none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_backup: Option<u64>,
    /// Whether the Windows setup made this install, so the checklist points
    /// to the Start menu rather than to a Linux shell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub windows_setup: bool,
    /// The agent's room disk, its encrypted computer: none from a broker
    /// from before there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_disk: Option<RoomDiskView>,
    /// Whether cells are held by process limits alone, with no cgroup to
    /// bound each one's memory and CPU as a whole: weaker, so the app's
    /// security page says it of an install that has it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub process_limits_only: bool,
    /// Whether Windows keeps Hatchling running while the owner is logged
    /// in (WO-054), as it last said: none off Windows, or before it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_running: Option<bool>,
    /// The latest stretch Hatchling wasn't running, as its background clock
    /// saw it (WO-054): none when there's been none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<StoppedView>,
    /// Whether Hatchling is paused (v46, WO-070): since when, and why.
    /// None when it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<PauseView>,
    /// After how long without the owner Hatchling pauses itself (v48,
    /// WO-070). None when scheduling is off, so nothing runs without them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<AwayAfter>,
}

/// After how long without the owner Hatchling pauses itself, sparing the
/// schedules they marked to keep running (WO-070): the owner's setting.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AwayAfter {
    /// After this many days, from 1 to [`MAX_AWAY_DAYS`].
    Days(u16),
    /// Never.
    Never,
}

impl AwayAfter {
    /// The setting until the owner chooses: two weeks.
    pub const DEFAULT: Self = Self::Days(14);
}

/// The most days the owner can set before Hatchling pauses itself: a
/// year. Longer is never.
pub const MAX_AWAY_DAYS: u16 = 365;

/// Hatchling's pause (WO-070), as the owner is shown it: nothing that
/// runs without them starts while it's on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PauseView {
    /// When it was paused, in Unix seconds: none when its pause couldn't
    /// be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    /// Why.
    pub by: PausedBy,
}

/// Why Hatchling is paused (WO-070).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PausedBy {
    /// The owner paused it.
    Owner,
    /// The owner had been away past their setting's days: everything but
    /// the schedules they marked to keep running is paused.
    Away,
    /// Its pause couldn't be read: Hatchling holds back as though paused,
    /// as it can't tell that it isn't, until the owner resumes.
    Unreadable,
}

/// The fires one schedule missed while Hatchling was paused (WO-070),
/// listed for the owner as the pause is lifted: none of them ran.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissedFire {
    /// The schedule.
    pub schedule_id: String,
    /// When its first missed fire was due, in Unix seconds.
    pub first: u64,
    /// How many fires it missed, counted to [`MAX_MISSED_COUNTED`]: one
    /// that missed more is said to have missed that many.
    pub count: u32,
    /// Whether it fires only once: then it's gone, as its one fire was
    /// missed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once: bool,
}

/// The most missed fires counted for one schedule (WO-070).
pub const MAX_MISSED_COUNTED: u32 = 1000;

/// A stretch Hatchling wasn't running, stopped or with the machine asleep,
/// in Unix seconds: its last tick before, and its first after.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StoppedView {
    /// When it was last seen running.
    pub from: u64,
    /// When it was seen running again.
    pub to: u64,
}

/// The agent's room disk, as the app shows it: how it is, and its sizes in
/// bytes. Numbers and fixed reasons only, never a path or what a program
/// said.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RoomDiskView {
    /// How it is.
    pub state: RoomDiskCondition,
    /// Why it's off, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off: Option<RoomDiskOff>,
    /// The most it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<u64>,
    /// What's in use inside, while it's open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    /// What's free inside, while it's open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free: Option<u64>,
    /// What it takes of this machine's disk: it never shrinks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_disk: Option<u64>,
    /// What's free on this machine's disk, for it to grow into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_free: Option<u64>,
}

/// How the room disk is.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RoomDiskCondition {
    /// None has been made yet.
    Absent,
    /// Made, and closed.
    Closed,
    /// Decrypted on this machine, but not mounted at its usual location:
    /// something kept it from being closed. Another mount may still use it.
    Mapped,
    /// Decrypted and mounted. An `off` reason still means the room is off.
    Open,
    /// Off, for a reason [`RoomDiskOff`] gives.
    Off,
}

/// Why the room disk is off.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RoomDiskOff {
    /// This install can't have one: it needs a broker run as root, with a
    /// vault keeper.
    NotHere,
    /// It couldn't be made or opened when the broker started.
    NotOpened,
    /// How it is couldn't be read just now.
    NotRead,
}

/// The tokens, and the cost, counted toward the owner's limits, read
/// and written together.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageSpent {
    /// Tokens today, on this machine's clock.
    pub today: u64,
    /// Tokens this calendar month, today included.
    pub month: u64,
    /// The month, `YYYY-MM`.
    pub month_of: String,
    /// What paid model calls cost today, in millionths of a US dollar.
    #[serde(default)]
    pub cost_today_micro_usd: u64,
    /// What paid model calls cost this calendar month, today included,
    /// in millionths of a US dollar.
    #[serde(default)]
    pub cost_month_micro_usd: u64,
}

/// One day's model usage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageDay {
    /// The day, `YYYY-MM-DD` on this machine's clock.
    pub date: String,
    /// Model calls answered.
    pub calls: u32,
    /// Tokens the model read: prompts, history and tool results.
    pub input_tokens: u64,
    /// Tokens the model wrote, thinking included.
    pub output_tokens: u64,
    /// Calls whose reply reported no usage, so their tokens aren't in the
    /// counts.
    pub unreported: u32,
    /// Of the tokens read, those the model's server said it read from its
    /// cache (v39, #814): never more than were read. None from a server
    /// that doesn't say.
    #[serde(default)]
    pub cached_tokens: u64,
    /// What the day's calls to providers that charge cost, in millionths
    /// of a dollar, at the prices when each was counted (WO-066).
    #[serde(default)]
    pub cost_micro_usd: u64,
}

/// One model's usage over the report's days.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageModel {
    /// The model, as its server named it in replies.
    pub model: String,
    /// Model calls answered.
    pub calls: u32,
    /// Tokens the model read.
    pub input_tokens: u64,
    /// Tokens the model wrote.
    pub output_tokens: u64,
    /// Of the tokens read, those its server said it read from its cache
    /// (v39, #814), as in [`UsageDay::cached_tokens`].
    #[serde(default)]
    pub cached_tokens: u64,
    /// What its calls to providers that charge cost, in millionths of a
    /// dollar, at the prices when each was counted (WO-066).
    #[serde(default)]
    pub cost_micro_usd: u64,
    /// Whether any of its calls was priced at the dearest listed price for
    /// want of its own: a model not on the list, or an `OpenRouter` reply
    /// that didn't say its cost.
    #[serde(default)]
    pub unlisted: bool,
}

/// What part of their life the owner put a goal under, on their own page.
/// The agent is never told it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GoalCategory {
    /// Health and fitness.
    Health,
    /// The people in their life.
    Relationships,
    /// Money.
    Money,
    /// Their work.
    Career,
    /// What they like to do.
    Interests,
    /// Getting things done.
    Productivity,
    /// None of the others.
    Other,
}

/// An operation on the owner's goals, from their app: the same goals the
/// agent reads in a chat and a feed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GoalOp {
    /// List them, open and closed.
    List,
    /// Set a new goal.
    Create {
        /// One line.
        title: String,
        /// What reaching it looks like; may be empty.
        detail: String,
        /// v50: what the owner put it under. None: they didn't say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        category: Option<GoalCategory>,
    },
    /// Change an open goal's title, detail or category: what isn't named
    /// stays as it is.
    Update {
        /// The goal.
        id: String,
        /// A new title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// A new detail.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// v50: a new category.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        category: Option<GoalCategory>,
    },
    /// Close an open goal: it's kept, and can't be reopened.
    Close {
        /// The goal.
        id: String,
        /// Whether it was reached.
        achieved: bool,
    },
}

/// What a side chat shares of what's remembered and said (v50, WO-082).
///
/// An app or a broker that doesn't know a word here takes it for
/// [`Self::Separate`]: that never says of a chat that it shares what it
/// doesn't, or gives it what it isn't to have.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChatMemory {
    /// It's given what Hatchling remembers, and what the owner writes in it
    /// can be found from their other shared chats.
    Shared,
    /// It's given nothing from outside it, and nothing of it is found,
    /// remembered or learned elsewhere.
    Separate,
}

/// What a separate chat's `uses` calls what the shared chats have together
/// (v50, #1494). No chat has it for its id.
pub const USES_SHARED: &str = "shared";

/// An operation on the owner's side chats, from their app (v50, WO-078).
///
/// The main chat, `local`, is always there: it's in no list, and can't be
/// renamed or deleted. A message is sent to a side chat as to the main one,
/// by its id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SideChatOp {
    /// List them, in the order they were opened.
    List,
    /// Open one.
    Open {
        /// What the owner calls it: one line of 1 to 60 characters.
        title: String,
        /// What it shares.
        memory: ChatMemory,
    },
    /// Call one something else.
    Rename {
        /// The side chat.
        chat_id: String,
        /// What the owner calls it from now on.
        title: String,
    },
    /// Change what one shares, from its next message on (WO-082): its run
    /// stops, when it has one. What was read already isn't taken back.
    SetMemory {
        /// The side chat.
        chat_id: String,
        /// What it shares from now on.
        memory: ChatMemory,
        /// What a separate one may read besides itself from now on (#1494),
        /// and never change: [`USES_SHARED`] for what the shared chats
        /// remember and the owner wrote in them, `local` or a shared chat's
        /// id for what they wrote there, and a separate chat's id for that
        /// and its memories. None, when left out.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        uses: Vec<String>,
    },
    /// Delete one: its run stops, what it asked is withdrawn, and what was
    /// said in it is removed.
    Delete {
        /// The side chat.
        chat_id: String,
        /// The schedules that answer in it to cancel with it (#1494), by their
        /// ids: each that the owner was shown and chose. One that isn't named
        /// goes on, and has the chat come back, empty, as it next answers.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        cancel: Vec<String>,
    },
}

/// One of the owner's side chats.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SideChatView {
    /// Its id: what a message to it names, and its events do.
    pub chat_id: String,
    /// What the owner calls it.
    pub title: String,
    /// When it was opened, Unix seconds.
    pub opened_at: u64,
    /// What it shares (WO-082), a [`ChatMemory`]. The schema says only that
    /// it's a word: an app that checks what it's sent by it can still read
    /// the list with a word of a later version in it.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub memory: ChatMemory,
    /// What it may read besides itself (#1494), as [`SideChatOp::SetMemory`]
    /// has it. One that isn't there any more, or that this broker doesn't
    /// know, gives it nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// Whether it ever might (#1494), also when it no longer does: what it
    /// remembers may come from there, which the owner is told as they pick it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub used_others: bool,
    /// The schedules that answer in it (#1494), in a list alone: none said
    /// when they can't be read, or as only this chat was told of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedules: Option<Vec<ChatSchedule>>,
}

/// A schedule that answers in a side chat (v50, #1494).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChatSchedule {
    /// Its id, for [`SideChatOp::Delete`].
    pub id: String,
    /// What it's called: the start of its task, or its script's name. None
    /// when an agent wrote the task and the owner wasn't shown it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub called: Option<String>,
    /// When it fires, which tells one that isn't named from another.
    pub when: ScheduleSpec,
}

/// Why a [`SideChatOp`] wasn't done. Nothing changed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SideChatRefusal {
    /// The title is empty, too long, or more than one line.
    Title,
    /// There are as many side chats as there may be.
    Full,
    /// There's no such side chat: it was deleted, or never was.
    Unknown,
    /// It's the main chat, which is always there.
    MainChat,
    /// The list of side chats can't be read, so none is changed.
    Unreadable,
    /// This broker keeps no side chats.
    Off,
    /// A chat that was picked may read others itself (#1494): it can't be
    /// read from another.
    PickUsesOthers,
    /// Another chat may read this one, so this one can't read any (#1494).
    IsPicked,
    /// What was picked isn't a chat that's there, or is this one (#1494).
    NoSuchPick,
    /// Only a separate chat may be given others to read (#1494).
    NotSeparate,
    /// It couldn't be done: the broker's log says why.
    Failed,
}

/// The result of a [`SideChatOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SideChatResult {
    /// The side chats, in the order they were opened.
    Listed {
        /// Them.
        chats: Vec<SideChatView>,
    },
    /// It was opened.
    Opened {
        /// The new one.
        chat: SideChatView,
    },
    /// It was renamed.
    Renamed {
        /// It, as it's called now.
        chat: SideChatView,
    },
    /// What it shares was set.
    MemorySet {
        /// It, as it is now.
        chat: SideChatView,
        /// The chats that might read it until it was made separate (#1494),
        /// by their ids: they can't any more.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        left: Vec<String>,
    },
    /// It was deleted.
    Deleted {
        /// Which it was.
        chat_id: String,
    },
    /// It wasn't done.
    Refused {
        /// Why.
        reason: SideChatRefusal,
        /// Why, in plain words for the owner.
        said: String,
    },
}

/// Where a goal stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GoalState {
    /// Being worked toward.
    Open,
    /// Reached.
    Achieved,
    /// Set aside.
    Abandoned,
}

/// One of the owner's goals.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GoalView {
    /// Its id.
    pub id: String,
    /// One line.
    pub title: String,
    /// What reaching it looks like; may be empty.
    pub detail: String,
    /// Where it stands.
    pub state: GoalState,
    /// When it was set, Unix seconds.
    pub created_at: u64,
    /// When it last changed, Unix seconds: its close, once closed.
    pub updated_at: u64,
    /// v50: what the owner put it under. None for one they never chose
    /// it for, or one the agent set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<GoalCategory>,
}

/// The result of a [`GoalOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum GoalResult {
    /// Every goal, open first, the newest first within each.
    Listed {
        /// The goals.
        goals: Vec<GoalView>,
    },
    /// The goal, as it stands now: set, changed or closed.
    Saved {
        /// The goal.
        goal: GoalView,
    },
    /// No goal has the id.
    NotFound,
    /// The goal is closed: it can't be changed or closed again.
    AlreadyClosed,
    /// The title or detail wasn't accepted: a title is one line, and each
    /// has a length it may not pass.
    Rejected,
    /// The most goals one may keep are kept.
    LimitReached,
    /// The broker keeps no goals: the operator hasn't given it a place to.
    Off,
    /// The broker couldn't read or change them; its log says why.
    Failed,
}

impl KeptResult {
    /// One forgotten, that no message of the owner's went with.
    pub const FORGOTTEN: Self = Self::Forgotten {
        messages: 0,
        alike: 0,
        unread: false,
        stayed: Vec::new(),
    };
}

/// An operation on the owner's own earlier messages (v50, WO-081), from
/// their app.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SaidOp {
    /// List them, the newest first, by the page: the whole list, one page
    /// after the other, is what a download of them is.
    List {
        /// Only those that have each of these words in them, capitals or
        /// not.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        find: Option<String>,
        /// The page after the one whose answer said this as its `next`;
        /// none for the first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// Delete one, whole and for good.
    Forget {
        /// It, as listed.
        id: String,
    },
    /// Delete them all, for good.
    ForgetAll,
    /// Keep them from now on, or don't: turned off, those there are go too.
    Keep {
        /// Whether to.
        on: bool,
    },
}

/// The result of a [`SaidOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SaidResult {
    /// A page of them.
    Listed {
        /// Whether they're kept.
        on: bool,
        /// How many there are, or how many have the words looked for: said
        /// on the first page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        /// The page.
        messages: Vec<SaidKept>,
        /// What to ask for as `after` for the next page; none on the last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        /// When the oldest there is was sent, in Unix seconds: said on the
        /// first page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<i64>,
        /// Whether older ones went, to make room: said on the first page.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
        /// Whether some may be there that aren't listed: they can't be read,
        /// or a deletion of all couldn't take them. `forget_all` deletes those too.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unread: bool,
    },
    /// What was asked to go is gone.
    Forgotten,
    /// Whether they're kept, now.
    Kept {
        /// Whether they are.
        on: bool,
    },
    /// There's no such message.
    NotFound,
    /// This install has no place to keep them.
    Off,
    /// The broker couldn't read or change them; its log says why.
    Failed,
}

/// One of the owner's own earlier messages, as their app lists it (v50,
/// WO-081).
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SaidKept {
    /// What deletes it.
    pub id: String,
    /// When they sent it, in Unix seconds.
    pub at: i64,
    /// The chat it was sent in.
    pub chat_id: String,
    /// Whether it's kept as words that may be somebody else's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pasted: bool,
    /// Whether only its start and its end are kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// What's kept of it.
    pub text: String,
}

impl std::fmt::Debug for SaidKept {
    /// Which it is, never what it says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaidKept")
            .field("id", &self.id)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// An operation on what the agent is given from the owner's memory, from
/// their app.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum KeptOp {
    /// List it, by the page (v37, #863).
    List {
        /// The page after the one whose answer said this as its `next`;
        /// none for the first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        /// The side chat whose own to list (v50, WO-082); none for what all
        /// chats share.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
    },
    /// Forget one: later runs aren't given it.
    Forget {
        /// It, as listed.
        id: String,
    },
    /// Say one is still so (v14, WO-048): it's confirmed as of now, and
    /// isn't asked about again.
    Confirm {
        /// It, as listed.
        id: String,
    },
    /// Say whether what the agent asks to remember is kept at once
    /// (v18, WO-057).
    Mode,
    /// Choose it (v18): from the next thing the agent asks to remember.
    SetMode {
        /// The choice.
        mode: MemoryMode,
    },
    /// Say what the memory loop last did, and whether it runs (v21,
    /// WO-058).
    Loop,
    /// Turn the memory loop on or off (v21): the owner's alone.
    SetLoop {
        /// Whether it runs.
        on: bool,
    },
    /// Let the memory loop give a model server any message, or only those
    /// that went to it (v40, #806). The owner's alone.
    SetLoopReads {
        /// The server, as the loop's report names it.
        server: String,
        /// Whether it may be given any.
        on: bool,
    },
    /// Run the memory loop now (v22, #846): at the clock's next tick,
    /// under its usual rules. The owner's alone.
    RunLoop,
    /// Read the owner's memory as one Markdown document (v24, WO-059):
    /// what the agent is given about them, by kind, each bullet with its
    /// memory's reference. The owner's alone.
    Document,
    /// Save the owner's edit of it (v25, WO-059): applied only when all of it
    /// can be, and `version` is the document's now. Unconfirmed, it says
    /// what it would do and changes nothing. The owner's alone.
    SaveDocument {
        /// The document as they edited it.
        text: String,
        /// The version of the document they edited.
        version: String,
        /// Whether to apply it: false asks what it would do.
        confirm: bool,
    },
    /// How much is kept, where it came from, and how much of it a run can
    /// be shown (v28, WO-062): the memory map. The owner's alone.
    Usage,
    /// List what the agent forgot in the last 30 days (v41, WO-068), the
    /// newest first: at the owner's word, or with their approval.
    RecentlyForgotten {
        /// The side chat whose own to list (v50, WO-082); none for what all
        /// chats share.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
    },
    /// Keep one of those again, as it was (v41): the agent is given it
    /// from the next run, and its words may be kept automatically again.
    /// The owner's alone.
    Restore {
        /// It, as listed.
        id: String,
    },
}

/// A memory the agent forgot (v41, WO-068), which the owner may restore.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ForgottenMemory {
    /// What restores it.
    pub id: String,
    /// Its words, as they were kept.
    pub content: String,
    /// When it was forgotten, in Unix seconds.
    pub forgotten_at: i64,
    /// The last day it may be restored, in Unix seconds.
    pub until: i64,
}

/// The owner's memory, measured (WO-062): what the memory map shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryUsage {
    /// How many memories a run can recall.
    pub items: u32,
    /// Their words, in bytes.
    pub bytes: u64,
    /// By where they came from, the most first.
    pub sources: Vec<UsageBySource>,
    /// By the store's scope.
    pub scopes: Vec<UsageByScope>,
    /// How many a run can be shown at once, asked for nothing in
    /// particular: each as a line of its memory index or given whole.
    pub shown: u32,
    /// How many of those it's given whole.
    pub shown_whole: u32,
    /// How many have never been given to a run since the broker began
    /// keeping track.
    pub never_recalled: u32,
    /// How many haven't been given to a run in the last 90 days.
    pub idle: u32,
    /// The memory file's size, in bytes, and its limit.
    pub document_bytes: u64,
    /// The most the memory file may be, in bytes.
    pub document_max_bytes: u64,
    /// How many memories the memory file lists, and its limit.
    pub document_items: u32,
    /// The most the memory file may list.
    pub document_max_items: u32,
    /// How many more are kept that can't be read (v51): none of the numbers
    /// above counts them. One may be an older version of another.
    #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
    pub unread: u32,
}

/// The memories that came from one source.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageBySource {
    /// Where they came from.
    pub from: KeptFrom,
    /// How many.
    pub items: u32,
    /// Their words, in bytes.
    pub bytes: u64,
}

/// The memories in one of the store's scopes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UsageByScope {
    /// The scope: `user`, the owner's own, or `project`.
    pub scope: String,
    /// How many.
    pub items: u32,
    /// Their words, in bytes.
    pub bytes: u64,
    /// When one was last given to a run, in Unix seconds; none if never.
    pub last_recalled: Option<u64>,
    /// When one last changed, in Unix seconds; none if it holds none.
    pub last_changed: Option<u64>,
}

/// Whether what the agent asks to remember is kept at once (WO-057): the
/// owner's choice.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MemoryMode {
    /// Kept at once from a chat whose conversation read nothing from
    /// outside, so many a day; asked otherwise.
    Automatic,
    /// Every one is asked.
    Ask,
}

/// Who kept a memory (v18, WO-057).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum KeptBy {
    /// The owner approved it.
    Owner,
    /// The broker kept it at once, from what the owner said: they didn't
    /// approve it.
    Automatic,
}

/// Where a kept memory came from, as the broker recorded it (WO-048).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum KeptFrom {
    /// A chat's run asked, and the owner approved.
    Chat {
        /// The chat.
        chat: String,
    },
    /// A scheduled run asked, and the owner approved.
    Run,
    /// The owner approved it, from no run the broker started.
    Approval,
    /// Kept before records were: where it came from isn't recorded.
    NotRecorded,
    /// The owner wrote it, in their memory file (v25, WO-059).
    Edit,
    /// The memory loop kept it, or the owner approved what the loop
    /// proposed (v28, WO-062).
    Loop,
}

/// The most earlier memories one listed memory names, in [`Kept::earlier`].
pub const KEPT_EARLIER_MOST: usize = 32;

/// One thing the agent is given from the owner's memory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Kept {
    /// Its id.
    pub id: String,
    /// The words kept.
    pub content: String,
    /// When it was kept, Unix seconds.
    pub kept_at: u64,
    /// Whether the owner approved it: what the agent asked to keep, and
    /// they approved, is; anything kept some other way isn't.
    pub approved: bool,
    /// Where it came from (v14).
    #[serde(default = "not_recorded")]
    pub from: KeptFrom,
    /// Who kept it (v18): none for what was kept some other way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_by: Option<KeptBy>,
    /// What kind of thing it is: `owner`, `guidance`, `work` or `pointer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Why, as the owner gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// When it applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how_to_apply: Option<String>,
    /// What it's about, in one line, as a run described it (v42, #1107).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether it records something known not to be so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absence: bool,
    /// When the owner last confirmed it, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<u64>,
    /// The day after which the owner is asked whether it's still so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_by: Option<String>,
    /// Whether that day has come: the owner is asked now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub due: bool,
    /// The words of the memory it replaced, when it corrects one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// The words of the memories the memory loop merged into it, as
    /// duplicates (v21), and of those it corrects beside the one it
    /// `replaces` (#1569): they're retired, so they aren't listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merged: Vec<String>,
    /// The words of what those it replaced or merged had replaced or merged
    /// in turn, and so on back to the first (v43, #1153), the nearest first,
    /// each once: they're retired, so they aren't listed. At most
    /// [`KEPT_EARLIER_MOST`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<String>,
    /// Why the memory loop asked whether it's still so (v23, #857), as its
    /// model gave it: with `due`, the loop asked, not the owner. None when
    /// the owner agreed the day, or once they've answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_asked: Option<String>,
    /// When the owner said it, Unix seconds, of a lasting wish the memory loop
    /// kept in their own words (v50, WO-081): of nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said_at: Option<u64>,
    /// The lasting wish it took the place of, by its id as
    /// [`KeptOp::Restore`] takes it, as long as that can be brought back (v50,
    /// WO-081): its words are in `replaces`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brings_back: Option<String>,
}

/// What the memory loop found and didn't keep, by why (v50, #1458): counts,
/// never what it was.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct LoopDropped {
    /// It rested on none of the owner's own messages.
    pub not_theirs: u32,
    /// The owner's words it quoted don't say it.
    pub unsaid: u32,
    /// A memory already says it.
    pub known: u32,
    /// The owner had said no to it.
    pub refused: u32,
    /// It held a secret kept in the vault.
    pub secret: u32,
    /// Its words aren't what a memory may be: too long, or about a day
    /// without saying which.
    pub unfit: u32,
    /// A tidying that would have lost something the owner's memory says, or
    /// one more than a night's.
    pub tidying: u32,
}

impl LoopDropped {
    /// Whether nothing was dropped.
    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// What the memory loop made of the owner's messages it last read (v50,
/// WO-081): how many of each, never what they say.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
pub struct LoopAnswers {
    /// It found something in it: kept, waiting, or not kept for a reason
    /// [`LoopReport::dropped`] counts.
    pub found: u32,
    /// A memory says it already.
    pub already_kept: u32,
    /// It mattered then, not later.
    pub only_that_day: u32,
    /// Keeping it would have been a guess.
    pub guess: u32,
    /// Its words weren't the owner's own.
    pub not_theirs: u32,
    /// There was nothing in it to keep.
    pub nothing: u32,
    /// It passed over it: it reads it once more, the next night.
    pub again: u32,
    /// It passed over it twice: not answered for.
    pub unanswered: u32,
    /// It's shaped like something pasted, by its length or its paragraphs, as
    /// three or more messages sent in one go are: it isn't read as the owner's
    /// own words, and isn't answered for.
    pub pasted: u32,
}

impl LoopAnswers {
    /// Whether it read none.
    #[must_use]
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// Why the memory loop left something out (v50, WO-081).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum LoopLeftWhy {
    /// It mattered then, not later.
    OnlyThatDay,
    /// Keeping it would have been a guess.
    Guess,
    /// Its words weren't the owner's own.
    NotTheirs,
    /// What it would have kept isn't what the owner said there.
    Unsaid,
    /// The owner had said no to it.
    Refused,
    /// It held a secret kept in the vault.
    Secret,
    /// Its words aren't what a memory may be.
    Unfit,
    /// It passed over the message twice.
    Unanswered,
}

/// Something the owner said that the memory loop left out (v50, WO-081): when
/// and why, never what it says.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoopLeft {
    /// Why.
    pub why: LoopLeftWhy,
    /// When the owner said it, Unix seconds: none when that isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Which of their messages it is ([`SaidKept::id`]): none when it isn't
    /// kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Why the memory loop's last try came to nothing (v50, #1539): one of these,
/// never a word of what it read or wrote.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LoopNothing {
    /// It broke off before it was done.
    Stopped,
    /// It ended without handing anything back.
    Unfinished,
    /// What came of it was refused by Hatchling's checks.
    Refused,
    /// What it reads, or what it's checked against, couldn't be read.
    Unreadable,
    /// It couldn't be started.
    NotStarted,
    /// What it found couldn't be kept.
    NotKept,
    /// What it found couldn't be checked for the secrets Hatchling keeps.
    Unchecked,
    /// The model in use then couldn't take in enough at once for it.
    TooSmall,
    /// The model's provider refused Hatchling's key.
    KeyRefused,
    /// The model's calls were used up.
    CallsUsedUp,
    /// Hatchling was stopped in the middle of it.
    Interrupted,
    /// It isn't known, or a later version's reason.
    #[serde(other)]
    Unknown,
}

/// When the memory loop is tried again (v50, #1539).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LoopAgain {
    /// An hour after the owner's next chat.
    AfterNextChat,
    /// An hour after their last one, which was since.
    AfterLastChat,
    /// As soon as nothing holds it.
    Soon,
}

/// The memory loop's last try, when it came to nothing (v50, #1539).
///
/// Its words are sent as they are, so that an app reads one it doesn't know as
/// no reason given.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoopFailed {
    /// When it ended, Unix seconds.
    pub at: u64,
    /// Why, as a [`LoopNothing`] is written.
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub why: LoopNothing,
    /// When it's tried again, as a [`LoopAgain`] is written: none when that
    /// isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub again: Option<LoopAgain>,
}

/// What the memory loop last did, and whether it runs (v21, WO-058): the
/// counts of its last run that applied, with those it followed, never what
/// it read or wrote.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LoopReport {
    /// Whether it runs: the owner's switch.
    pub on: bool,
    /// When its last run that applied ended, Unix seconds; none before
    /// its first.
    pub last_run: Option<u64>,
    /// Duplicates that run merged.
    pub merged: u32,
    /// Memories it corrected.
    pub corrected: u32,
    /// Memories it kept.
    pub kept: u32,
    /// Memories it asked the owner to confirm.
    pub asked: u32,
    /// Changes it left waiting for the owner on their Memory page.
    pub waiting: u32,
    /// The owner's messages it hasn't read because they went to another
    /// model server than the one in use (v40, #806). None when they can't
    /// be counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elsewhere: Option<u32>,
    /// The model server in use, as a `host:port`, unless it's on this
    /// machine (v40).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// Whether the owner lets it give that server any message (v40).
    #[serde(default)]
    pub reads_all: bool,
    /// What it found and didn't keep, by why (v50, #1458).
    #[serde(default, skip_serializing_if = "LoopDropped::is_none")]
    pub dropped: LoopDropped,
    /// Whether it left something it may read (v50, #1458): a run right
    /// after it reads that, or the one after the next chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// What it made of each of the owner's messages (v50, WO-081).
    #[serde(default, skip_serializing_if = "LoopAnswers::is_none")]
    pub answers: LoopAnswers,
    /// What it left out, the oldest first: the newest 40 (v50, WO-081).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<LoopLeft>,
    /// Its last try, when that came to nothing (v50, #1539): what the rest
    /// says is of the last run that applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<LoopFailed>,
}

/// Where a memory listed without it came from.
const fn not_recorded() -> KeptFrom {
    KeptFrom::NotRecorded
}

/// The most messages an answer names that say much of what a forgotten
/// memory said, and stay (WO-081): it counts them all.
pub const MOST_STAYED: usize = 8;

/// The result of a [`KeptOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum KeptResult {
    /// What the agent is given, the newest first: a page of it.
    Listed {
        /// It. One too long for a page alone has its words cut, ending in
        /// an ellipsis.
        kept: Vec<Kept>,
        /// What to ask for as [`KeptOp::List`]'s `after` for the next page
        /// (v37, #863); none on the last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        /// The side chats that keep some of their own, by id, with the first
        /// page of what all chats share (v50, WO-082): never what they keep.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        in_chats: Vec<String>,
        /// How many kept there can't be read, with the first page (v51). None
        /// is in `kept`, measured on the map or in the document, or given to a
        /// run. One may be an older version of another, or a run's own note.
        #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
        unread: u32,
    },
    /// It was forgotten, and with it, for good, what the owner had written
    /// in their chats that says it (v50, WO-081).
    Forgotten {
        /// How many of the owner's messages went.
        #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
        messages: u32,
        /// How many others name the same things, and stay.
        #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
        alike: u32,
        /// Whether some couldn't be read, so one that says it may stay.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unread: bool,
        /// The newest of those that stay, for the owner to look at: at most
        /// [`MOST_STAYED`], and as many as fit the answer.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        stayed: Vec<SaidKept>,
    },
    /// It's confirmed as still so (v14).
    Confirmed,
    /// Whether what the agent asks to remember is kept at once, now (v18).
    Mode {
        /// The owner's choice.
        mode: MemoryMode,
    },
    /// What the memory loop last did, and whether it runs, now (v21).
    Loop {
        /// It.
        report: Box<LoopReport>,
    },
    /// The owner's memory as one Markdown document (v24, WO-059).
    Document {
        /// It: a `# Memory` title, a `## ` heading for each kind kept, and
        /// a bullet for each memory, ending with its reference,
        /// `<!-- m:user/<id> -->`.
        text: String,
        /// A fingerprint of the memories it was made from: any change to
        /// them changes it.
        version: String,
    },
    /// What a save would do, unconfirmed (v25): nothing is changed.
    WouldSave {
        /// The new memories it keeps.
        kept: u32,
        /// The memories whose words or kind it changes.
        changed: u32,
        /// The memories it forgets.
        forgotten: u32,
    },
    /// The save is applied (v25), and what the owner had written in their
    /// chats that says a memory it forgot went, as with
    /// [`KeptResult::Forgotten`] (v50, WO-081).
    Saved {
        /// The new memories kept.
        kept: u32,
        /// The memories whose words or kind changed.
        changed: u32,
        /// The memories forgotten.
        forgotten: u32,
        /// The document now.
        text: String,
        /// Its version now.
        version: String,
        /// How many of the owner's messages went with what it forgot.
        #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
        messages: u32,
        /// How many others name the same things, and stay.
        #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
        alike: u32,
        /// Whether some couldn't be read, so one that says it may stay.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unread: bool,
        /// The newest of those that stay, within the same bounds.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        stayed: Vec<SaidKept>,
    },
    /// The memories aren't what the version saved from says any more (v25):
    /// the document as it is now. They changed before the save, and nothing
    /// of it is applied, or it failed part way, and the changes before that
    /// are made.
    ChangedSince {
        /// It.
        text: String,
        /// Its version.
        version: String,
    },
    /// The save isn't applied, and nothing is (v25).
    NotSaved {
        /// The bullet it's about, from 1; 0 for another line.
        bullet: u32,
        /// Why, in the owner's terms: never a secret's value.
        reason: String,
    },
    /// The memory map (v28, WO-062).
    Usage {
        /// The owner's memory, measured.
        usage: Box<MemoryUsage>,
    },
    /// What the agent forgot in the last 30 days (v41, WO-068), the
    /// newest first, as many as one answer holds.
    RecentlyForgotten {
        /// Them.
        forgotten: Vec<ForgottenMemory>,
    },
    /// It's kept again (v41).
    Restored,
    /// Nothing kept has the id.
    NotFound,
    /// The broker keeps no memory: the operator hasn't given it a place to.
    Off,
    /// The broker couldn't read or change it; its log says why.
    Failed,
}

/// An operation on the skills the broker found (WO-046): the owner's
/// alone. A skill runs only while the owner has enabled it, and the
/// enabling is bound to the digest the owner saw.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SkillsOp {
    /// List every skill the broker found that verifies, and where each
    /// stands.
    List,
    /// Enable a skill: it runs, with the capabilities its program
    /// declares. Refused as changed unless `digest` is the skill's now.
    Enable {
        /// The skill's name, as listed.
        name: String,
        /// Its digest, as listed: what the owner saw.
        digest: String,
    },
    /// Disable a skill: it stops running at once.
    Disable {
        /// The skill's name, as listed.
        name: String,
    },
}

/// Where a skill the broker found stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    /// Enabled as it is: it runs.
    Enabled,
    /// Never enabled: it waits for the owner.
    Waiting,
    /// Enabled before, and changed since: it waits for the owner again.
    Changed,
}

/// One file of a skill, as its signed manifest lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SkillFile {
    /// Its path inside the skill.
    pub path: String,
    /// Its size in bytes.
    pub bytes: u64,
}

/// A skill the broker found, for the owner to read before enabling it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SkillListing {
    /// Its name.
    pub name: String,
    /// Its signer's version.
    pub version: String,
    /// When it applies, in its signer's words.
    pub description: String,
    /// The fingerprint of the key that signed it: SHA-256, lowercase hex.
    pub signer: String,
    /// Its digest: the SHA-256 of its signed manifest, which lists every
    /// file's hash. Enabling is bound to it.
    pub digest: String,
    /// The capabilities its program declares: what enabling it grants.
    pub capabilities: Vec<String>,
    /// Its playbook's file, if it has one.
    pub instructions: Option<String>,
    /// Its program's file, if it has one.
    pub program: Option<String>,
    /// Every file it holds.
    pub files: Vec<SkillFile>,
    /// Where it stands.
    pub state: SkillState,
}

/// The result of a [`SkillsOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SkillsResult {
    /// Every skill found that verifies, by name.
    Listed {
        /// They.
        skills: Vec<SkillListing>,
    },
    /// It's enabled, and runs.
    Enabled,
    /// It's disabled, and stopped.
    Disabled,
    /// No skill found has the name.
    NotFound,
    /// The skill isn't the one the owner saw: its digest is another now.
    /// Nothing was enabled.
    Changed,
    /// Skills are off: the operator hasn't given the broker any.
    Off,
    /// The broker couldn't read or change it; its log says why.
    Failed,
}

/// An operation on the owner's signed-in profiles (WO-030).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ProfileOp {
    /// List them.
    List,
    /// Sign one out: its kept session is dropped, its sites kept.
    SignOut {
        /// The profile, as listed.
        profile_id: String,
    },
    /// Delete one: its kept session and its sites.
    Delete {
        /// The profile, as listed.
        profile_id: String,
    },
}

/// A signed-in profile: a site the owner signed in to, with the sites its
/// sign-in went through.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SignedInProfile {
    /// Its id.
    pub profile_id: String,
    /// Its sites, `host:port`, the one signed in on first.
    pub sites: Vec<String>,
    /// Whether a session is kept for it: false once it's signed out.
    pub signed_in: bool,
    /// When it was made, RFC 3339.
    pub created_at: String,
    /// When its session was last kept, RFC 3339.
    pub last_used: String,
}

/// The result of a [`ProfileOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ProfileResult {
    /// The profiles, in the order they were made.
    Listed {
        /// The profiles.
        profiles: Vec<SignedInProfile>,
    },
    /// The profile was signed out.
    SignedOut,
    /// The profile was deleted.
    Deleted,
    /// No such profile.
    NotFound,
    /// The broker keeps no profiles: the operator hasn't given it a place
    /// to.
    Off,
    /// The broker couldn't read or change them; its log says why.
    Failed,
}

/// A secret the user types into the app for the broker to keep (WO-030):
/// a site's username or password. It travels as a plain string and is
/// never shown: its `Debug` hides it, and it's wiped when dropped.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Concealed(String);

impl Concealed {
    /// `secret`, concealed.
    #[must_use]
    pub const fn new(secret: String) -> Self {
        Self(secret)
    }

    /// `bytes` as a secret, when they're text: `None` otherwise, and they
    /// are wiped either way.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Option<Self> {
        match String::from_utf8(bytes) {
            Ok(secret) => Some(Self(secret)),
            Err(error) => {
                zeroize::Zeroize::zeroize(&mut error.into_bytes());
                None
            }
        }
    }

    /// The secret itself: for the broker's store, and nothing else.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Concealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Concealed(..)")
    }
}

impl Drop for Concealed {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

/// An operation on the sign-ins the broker fills for a signed-in profile
/// (WO-030): the owner's alone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SignInOp {
    /// List them, by label: never a username or a password.
    List,
    /// Keep a sign-in for one profile and one exact origin.
    Store {
        /// The profile it signs in, as listed.
        profile_id: String,
        /// The exact origin it's filled on, `https://host[:port]`: one of
        /// the profile's sites.
        origin: String,
        /// What the owner calls it.
        label: String,
        /// The username.
        username: Concealed,
        /// The password.
        password: Concealed,
    },
    /// Delete one.
    Delete {
        /// The sign-in, as listed.
        sign_in_id: String,
    },
}

/// A sign-in the broker keeps, as the owner's app is told it: its label and
/// where it's filled, never its username or password.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SiteSignIn {
    /// Its id.
    pub sign_in_id: String,
    /// The profile it signs in.
    pub profile_id: String,
    /// The exact origin it's filled on.
    pub origin: String,
    /// What the owner calls it.
    pub label: String,
    /// When it was kept, RFC 3339.
    pub created_at: String,
}

/// Why a sign-in wasn't kept.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SignInRefusal {
    /// No such profile.
    NoProfile,
    /// The origin isn't an `https` origin alone: a path, a query, a user,
    /// or not `https`.
    BadOrigin,
    /// The origin isn't one of the profile's sites.
    NotTheProfiles,
    /// The label is empty, or has a control character.
    BadLabel,
    /// The password is empty.
    NoPassword,
    /// The label, the username or the password is past its bound.
    TooLong,
    /// The broker keeps as many sign-ins as it may: delete one first.
    Full,
}

/// The result of a [`SignInOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SignInResult {
    /// The sign-ins, in the order they were kept.
    Listed {
        /// The sign-ins.
        sign_ins: Vec<SiteSignIn>,
    },
    /// The sign-in was kept.
    Stored {
        /// The sign-in, as listed.
        sign_in: SiteSignIn,
    },
    /// The sign-in was deleted.
    Deleted,
    /// No such sign-in.
    NotFound,
    /// The sign-in wasn't kept, and why.
    Refused {
        /// Why.
        reason: SignInRefusal,
    },
    /// The broker keeps no sign-ins: the operator hasn't given it a place
    /// to.
    Off,
    /// The broker couldn't read or change them; its log says why.
    Failed,
}

/// Where a browser's one-time code stands (WO-030).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CodeState {
    /// The page asks for it, and the owner is asked.
    Asked,
    /// It was typed into the page, and forgotten.
    Filled,
    /// The owner declined.
    Declined,
    /// Nobody answered in time.
    Expired,
}

/// Why a code the user gave wasn't taken.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CodeRefusal {
    /// No such request is waiting: it was answered, it expired, or the
    /// browser asked for another since.
    NoRequest,
    /// The code is empty.
    Empty,
    /// The code is past its bound.
    TooLong,
}

/// A run of a schedule that goes on now (v52, #1584).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ScheduleRun {
    /// The schedule, or what starts on an event.
    pub schedule_id: String,
    /// The run: what a [`UiAction::StopScheduleRun`] names.
    pub run: String,
    /// When it started, in Unix seconds.
    pub since: i64,
}

/// A schedule whose last run the owner stopped (v52, #1584).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct StoppedRun {
    /// The schedule.
    pub schedule_id: String,
    /// When that run was due, in Unix seconds.
    pub due: i64,
}

/// Where a schedule's run got to when a limit stopped it (v53).
///
/// The run's own words, which may repeat what it read anywhere: shown as
/// plain text, and given to no run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ScheduleNote {
    /// The schedule.
    pub schedule_id: String,
    /// What the run answered: at most 4 KiB, its beginning.
    pub text: String,
    /// When that run ended, in Unix seconds.
    pub at: i64,
    /// Whether the answer was longer, and only its beginning is here.
    pub cut: bool,
}

/// The script a schedule runs, as the owner's to read back (v50, WO-079).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ScheduleScript {
    /// It.
    Script {
        /// The approved copy, whole: what the next run runs.
        text: String,
    },
    /// No schedule has that id, or it's no script's.
    NotFound,
    /// The copy kept isn't the one the owner approved, so it isn't shown,
    /// and it doesn't run.
    Changed,
    /// The broker couldn't read it, and its log says why.
    Failed,
}

/// What the owner may change of a schedule (v50, WO-076): all three of
/// them, always, so a change is one step and says what it was made from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SchedulePlan {
    /// When it runs.
    pub when: ScheduleSpec,
    /// What a run of it is asked.
    pub task: String,
    /// The place its answers go, a channel by name.
    pub channel: String,
}

/// What became of a change to a schedule (v50, WO-076). Whatever isn't
/// `changed` changed nothing, but for `failed`. The same change is safe to
/// ask for again.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ScheduleChange {
    /// It's as the owner wants it, whether this changed it or it was so
    /// already.
    Changed {
        /// Whether a run that was due when its time changed is still to
        /// come: it runs now, once, and the new times follow.
        owed: bool,
    },
    /// It isn't what the app showed any more.
    Stale,
    /// There's no such schedule: removed, or it ran its one time.
    NotFound,
    /// A run of it is going.
    Running,
    /// Its last run ended, and what it answered isn't delivered yet: it
    /// waits while Hatchling is paused, say.
    AnswerWaits,
    /// Hatchling is paused and a run of it is due, so its time can't be
    /// changed until the owner resumes, but for one single time for
    /// another. Its words and its place can.
    DueWhilePaused,
    /// It's on hold: the owner retries or resolves that first.
    Held,
    /// It isn't one the owner may change: an agent's, a follow-up's, a
    /// feed's, a space's, one of their own pages', or one whose task isn't
    /// shown.
    NotChangeable,
    /// The plan was refused, as a new schedule's would be.
    Refused {
        /// Why.
        reason: ScheduleRefusal,
    },
    /// Scheduling is off.
    Off,
    /// The broker's store failed, and its log says how: it's the old
    /// schedule or the new one, whole.
    Failed,
}

/// A user action.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum UiAction {
    /// Send a chat message.
    SendMessage {
        /// The chat.
        chat_id: String,
        /// Plain text.
        text: String,
        /// What the chat was shown to share as the owner sent it (v50,
        /// WO-082): words written while it was kept separate are refused in
        /// one that shares ([`ActionRefusal::ChatShares`]). Left out, it's
        /// sent to the chat as it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        memory: Option<ChatMemory>,
    },
    /// Start a new conversation in a chat (WO-026): the agent is given
    /// nothing said before it.
    NewConversation {
        /// The chat.
        chat_id: String,
        /// The idea on the owner's Ideas page the new conversation is
        /// for, when they started one: the broker then knows which
        /// conversation its answer comes in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idea: Option<String>,
        /// Delete what the owner wrote in the conversation that ends too
        /// (v50, WO-081). Left out, it's kept, for the agent to find.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forget: bool,
    },
    /// Stop the chat's run in flight (WO-051): the owner's alone. Its
    /// whole tree ends at once, nothing it says after is delivered, and the
    /// chat says it was stopped.
    StopRun {
        /// The chat.
        chat_id: String,
    },
    /// Have the next run carry on from the last, which stopped before it
    /// was done (WO-053): the owner's alone. It's a message from them,
    /// shown as theirs, and its run is given the broker's record of the
    /// runs it continues. Answered `nothing_to_continue` when the last run
    /// answered, or none stopped in this conversation.
    KeepGoing {
        /// The chat.
        chat_id: String,
    },
    /// Approve or deny a confirmation, at the revision and the action
    /// digest the user saw.
    Decide {
        /// The confirmation.
        confirmation_id: String,
        /// The revision the user saw.
        revision: u64,
        /// The digest of the action the user saw.
        digest: String,
        /// The decision.
        decision: Decision,
        /// The items kept, by their place on the revision shown (WO-055,
        /// v15): an approval of some of a batch's memories, the rest
        /// skipped. `None` keeps them all. Refused on a request without
        /// items, with a denial, and when empty, out of range or repeated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep: Option<Vec<u32>>,
    },
    /// List or revoke the owner's standing grants (WO-036): the owner's
    /// alone.
    ManageGrants {
        /// The operation.
        op: GrantOp,
    },
    /// Create, cancel, or follow up a schedule.
    ManageSchedule {
        /// The schedule operation, as the session protocol defines it.
        op: ScheduleOp,
    },
    /// Change a schedule whose task the owner wrote, in place (v50,
    /// WO-076): the owner's alone. It isn't a [`ScheduleOp`], as those are
    /// the agent's to send too, and no session has it.
    ChangeSchedule {
        /// The schedule.
        id: String,
        /// The plan as the app showed it: one changed since is `stale`.
        was: Box<SchedulePlan>,
        /// The plan as the owner wants it.
        to: Box<SchedulePlan>,
    },
    /// Read back the script a schedule runs, as the owner approved it (v50,
    /// WO-079): the owner's alone. No session has it.
    ReadScheduleScript {
        /// The schedule.
        id: String,
    },
    /// Which schedules have a run going on now, and whose last run the owner
    /// stopped (v52, #1584): the owner's alone. No session has it.
    ListScheduleRuns {},
    /// Stop one run of a schedule, and no other (v52, #1584): the owner's
    /// alone, and no session has it. Its whole tree ends at once, nothing it
    /// says after is delivered, and its schedule stays, and runs at its next
    /// time. It names the run as [`UiAction::ListScheduleRuns`] did, so a stop
    /// that comes late ends no later one.
    StopScheduleRun {
        /// The schedule.
        schedule_id: String,
        /// The run.
        run: String,
    },
    /// Where the schedules' runs got to that a limit stopped (v53): the
    /// owner's alone. No session has it. A page of them, the newest first.
    ListScheduleNotes {
        /// The schedule whose note was the last of the page before, for those
        /// after it: none for the first page.
        #[serde(default)]
        after: Option<String>,
    },
    /// Clear the note of one schedule (v53): the owner's alone, and no session
    /// has it. A run that began before leaves none after it.
    ClearScheduleNote {
        /// The schedule.
        schedule_id: String,
    },
    /// Invoke a skill.
    InvokeSkill {
        /// The skill operation, as the session protocol defines it.
        op: SkillOp,
    },
    /// Fetch one revision of an artifact to show it (v2).
    OpenArtifact {
        /// The artifact.
        artifact_id: String,
        /// The revision.
        revision: u32,
    },
    /// Share one revision of an artifact, through the share-review gate
    /// (v2).
    ShareArtifact {
        /// The artifact.
        artifact_id: String,
        /// The revision the user reviewed.
        revision: u32,
    },
    /// Send one revision of an artifact in a chat (v2).
    AttachArtifact {
        /// The chat.
        chat_id: String,
        /// The artifact.
        artifact_id: String,
        /// The revision.
        revision: u32,
    },
    /// Save a file from the user's device as a new artifact (v2).
    SaveFile {
        /// The chat it was added in, if any.
        chat_id: Option<String>,
        /// Its name. Untrusted text.
        name: String,
        /// What kind of file it is.
        format: FileFormat,
        /// Its content.
        content: FileContent,
    },
    /// Ask to drive a browser session (v2). Control moves only when the
    /// broker reports the handoff.
    TakeControl {
        /// The session.
        session_id: String,
    },
    /// Hand a browser session back to the agent (v2).
    ReturnControl {
        /// The session.
        session_id: String,
        /// The newest frame the user saw.
        frame_sequence: u64,
    },
    /// Stop a browser session (v2). Allowed whoever drives.
    StopBrowser {
        /// The session.
        session_id: String,
    },
    /// The user's own input to a browser session they drive (v2): a
    /// click at a point of the page, text typed or a key pressed where its
    /// focus is, or a scroll. A frame of the page after it follows.
    BrowserInput {
        /// The session.
        session_id: String,
        /// What the user did.
        input: crate::browser::OwnerInput,
    },
    /// Keep the sign-in of a browser session the user drives, and signed in
    /// on themselves (WO-030): its site, the sites its sign-in went
    /// through, and its session, sealed, used whenever the agent opens one
    /// of those sites again.
    KeepSignedIn {
        /// The session.
        session_id: String,
    },
    /// List, sign out or delete the user's signed-in profiles (WO-030).
    ManageProfiles {
        /// The operation.
        op: ProfileOp,
    },
    /// List, keep or delete the sign-ins the broker fills (WO-030).
    ManageSignIns {
        /// The operation.
        op: SignInOp,
    },
    /// List, open, rename or delete the owner's side chats (v50, WO-078): the
    /// owner's alone.
    ManageChats {
        /// The operation.
        op: SideChatOp,
    },
    /// List, set, change or close the owner's goals: the owner's alone.
    ManageGoals {
        /// The operation.
        op: GoalOp,
    },
    /// List or forget what the agent is given from the owner's memory: the
    /// owner's alone.
    ManageMemory {
        /// The operation.
        op: KeptOp,
    },
    /// List, find or delete the owner's own earlier messages, or turn
    /// keeping them off (v50, WO-081): the owner's alone.
    ManageSaid {
        /// The operation.
        op: SaidOp,
    },
    /// List, enable or disable the skills the broker found (WO-046): the
    /// owner's alone.
    ManageSkills {
        /// The operation.
        op: SkillsOp,
    },
    /// List the decisions the owner made, the newest first: the owner's
    /// alone.
    ListDecisions {
        /// Whether the client knows side chats: without it, it's given those
        /// made in the main chat alone (WO-078).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        side_chats: bool,
    },
    /// List the requests the owner's standing grants covered, the newest
    /// first (WO-036): the owner's alone.
    ListCovered {},
    /// Read the model usage the broker counted: the owner's alone.
    ReadUsage {},
    /// Set the limits on model usage, answered with the usage as it now
    /// stands: the owner's alone.
    SetUsageLimits {
        /// The limits, each replacing what was set; an unset one is no
        /// limit.
        limits: UsageLimits,
    },
    /// Read the model Hatchling uses, and the models its server has: the
    /// owner's alone.
    ReadModel {},
    /// Read what's set up on this machine: the owner's alone.
    ReadSetup {},
    /// Pause everything that runs without the owner (WO-070): schedules'
    /// fires and the follow-ups they'd start, and Hatchling's background
    /// loops. The owner's alone; their own chat isn't paused. Answered
    /// with the pause, the one already on when there is one.
    Pause {},
    /// Lift the pause (WO-070): each schedule's next fire is worked out
    /// from now, and the fires it missed are answered, none of them run.
    /// The owner's alone.
    Resume {},
    /// Set after how long without the owner Hatchling pauses itself
    /// (WO-070), answered `away` with the setting as it then stands: the
    /// owner's alone. Days out of range are refused `bad_request`.
    SetAway {
        /// The setting.
        after: AwayAfter,
    },
    /// Choose the model Hatchling uses from the next run on, answered with
    /// the model as it then stands: the owner's alone.
    SetModel {
        /// The model, by its id on the server; none goes back to the one
        /// the operator set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The server the owner was shown the model on, by its name, as
        /// [`ModelState::server`] said it: none only when it said none. Once
        /// another answers, the choice is refused, and nothing changes: it
        /// was made for this one (v50, #1441).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        /// Where that server answers, as [`ModelState::endpoint`] said it:
        /// one the operator has since moved elsewhere is refused too (v50).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
    },
    /// Choose how hard the model in use thinks, from the next run on,
    /// answered with the model as it then stands: the owner's alone
    /// (WO-063). The choice is kept for this server and model. Only the
    /// server is checked against what the owner was shown, not the model on
    /// it.
    SetModelReasoning {
        /// The effort; none goes back to the one the operator set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<crate::ModelReasoning>,
        /// The server the owner was shown the model on, by its name, as
        /// [`ModelState::server`] said it: none only when it said none. Once
        /// another answers, the choice is refused, and nothing changes: it
        /// was made for this one (v50, #1441).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        /// Where that server answers, as [`ModelState::endpoint`] said it:
        /// one the operator has since moved elsewhere is refused too (v50).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
    },
    /// Switch to another model's server the operator set up, or back to
    /// their first, from the next run on, answered with the model as it
    /// then stands: the owner's alone. Where the owner's words go changes,
    /// so the app asks them first.
    SwitchModelServer {
        /// To the other server; false goes back to the first. Ignored
        /// when `server` names one.
        other: bool,
        /// The server to switch to, by its [`ModelServer::label`]: `first`
        /// goes back to the first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<String>,
        /// Where the owner was told `server` answers, its
        /// [`ModelServer::endpoint`]: a server the operator has since moved
        /// elsewhere is refused, so words go only where the owner agreed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<String>,
    },
    /// Read the posts on the owner's Feed page, the newest first: the
    /// owner's alone.
    ReadFeed {},
    /// List, start, dismiss or restore the suggestions on the owner's
    /// Ideas page: the owner's alone.
    ManageSuggestions {
        /// The operation.
        op: SuggestionOp,
    },
    /// List or decide what background work waits for the owner on their
    /// Review page (WO-054, v13): the owner's alone.
    ManageReview {
        /// The operation.
        op: ReviewOp,
    },
    /// List the runs whose model traces are kept, or read one's calls
    /// and their bodies (WO-060, v27): the owner's alone.
    ManageRuns {
        /// The operation.
        op: RunsOp,
    },
    /// Give the one-time code a browser session's page asks for (WO-030):
    /// typed into the page by the broker, used once and not kept.
    GiveCode {
        /// The session.
        session_id: String,
        /// The request, as the stream showed it.
        request_id: String,
        /// The code.
        code: Concealed,
    },
    /// Decline to give a code a browser session's page asks for (WO-030).
    DeclineCode {
        /// The session.
        session_id: String,
        /// The request, as the stream showed it.
        request_id: String,
    },
    /// Begin sending a file for the Room's inbox (v5): the owner's alone,
    /// one file at a time. Its parts follow, then its end.
    BeginFileIn {
        /// The chat it is sent in.
        chat_id: String,
        /// The owner's name for it. Untrusted text, never used on disk.
        name: String,
        /// Its size: every part together is exactly this.
        bytes: u64,
    },
    /// One part of the file being sent (v5), in order from 0, each at
    /// most [`FILE_IN_PART_BYTES`].
    FileInPart {
        /// The file, as its beginning answered.
        upload_id: String,
        /// Its place: one past the last part's.
        seq: u32,
        /// Its bytes, base64.
        data: String,
    },
    /// End the file being sent (v5): it's put in the inbox, or waits for the
    /// owner's yes where it holds a secret or couldn't be checked (v50).
    EndFileIn {
        /// The file, as its beginning answered.
        upload_id: String,
    },
    /// The owner's answer for a file that waits, as it holds a secret or
    /// couldn't be checked (v50): theirs alone. With a yes it's put in the
    /// inbox, and the next run that answers the owner is told of it. With a no
    /// it's deleted.
    AnswerFile {
        /// The file, as its beginning answered: never its name.
        upload_id: String,
        /// Whether the agent gets it.
        give: bool,
    },
    /// Start a call in a chat (v50): the owner's alone, one at a time. It
    /// belongs to this connection, and ends with it.
    StartCall {
        /// The chat.
        chat_id: String,
        /// The voice that reads the answers, by its name; the one the
        /// broker picks when it's left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
    },
    /// What the microphone hears (v50), in order from 0, sent all through
    /// the call: silence too, while it's muted.
    CallSound {
        /// The call, as its start answered.
        call_id: String,
        /// Its place: one past the last one's.
        seq: u32,
        /// Its samples, 16-bit and little-endian, 16,000 a second, one
        /// channel, base64: at most [`CALL_SOUND_BYTES`] of them.
        data: String,
    },
    /// Stop reading the answer out (v50). The agent's work goes on.
    StopSpeaking {
        /// The call.
        call_id: String,
    },
    /// End the call (v50).
    EndCall {
        /// The call.
        call_id: String,
    },
    /// List the files in the Room's inbox (v5): the owner's alone.
    ListInbox {},
    /// List the files that wait for the owner's yes (v50, #1525): the owner's
    /// alone. They're kept by Hatchling, so it answers with the agent's
    /// computer off too.
    ListWaiting {},
    /// Remove a file from the Room's inbox (v5): the owner's alone.
    RemoveInboxFile {
        /// Its name in the inbox.
        name: String,
    },
    /// List the Library, the files the agent gave the owner (v7): the
    /// owner's alone.
    ListLibrary {},
    /// Begin reading a file out of the Library (v7): the owner's alone,
    /// one at a time a connection. Its parts are asked in order.
    BeginFileOut {
        /// The Library's id for it, or for the folder it is in.
        id: String,
        /// Its place in the folder's list, from 0 (v8): a folder's file
        /// only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<u32>,
    },
    /// Read a page of a folder's list (v8): the owner's alone.
    ListFolder {
        /// The Library's id for the folder.
        id: String,
        /// The place of the page's first entry, from 0.
        from: u32,
    },
    /// Read one part of the file being read out (v7), in order from 0,
    /// each at most [`FILE_IN_PART_BYTES`].
    FileOutPart {
        /// The download, as its beginning answered.
        download_id: String,
        /// Its place.
        seq: u32,
    },
    /// Remove a file from the Library (v7): the owner's alone.
    RemoveLibraryFile {
        /// The Library's id for it.
        id: String,
    },
}

/// What an action did.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum UiActionResult {
    /// The message was accepted into the chat.
    MessageAccepted {
        /// Its id, as it will appear in the chat's events.
        message_id: String,
    },
    /// A new conversation started in the chat (WO-026).
    ConversationStarted {
        /// The chat.
        chat_id: String,
    },
    /// The decision was recorded.
    Decided {
        /// The confirmation.
        confirmation_id: String,
        /// The decision recorded.
        decision: Decision,
        /// For a standing yes (24 hours or always), whether its grant was
        /// kept. One that wasn't covers only the request the owner was
        /// shown, once. `None` for every other decision.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept: Option<bool>,
    },
    /// The decision was not recorded, for a typed reason.
    DecisionRejected {
        /// The confirmation.
        confirmation_id: String,
        /// Why.
        reason: DecisionRejection,
    },
    /// A schedule operation's result.
    Schedule {
        /// The result, as the session protocol defines it.
        outcome: ScheduleResult,
    },
    /// What became of a [`UiAction::ChangeSchedule`] (v50).
    ScheduleChange {
        /// The result.
        outcome: ScheduleChange,
    },
    /// The answer to a [`UiAction::ListScheduleRuns`] (v52).
    ScheduleRuns {
        /// The runs going on now that can still be stopped.
        running: Vec<ScheduleRun>,
        /// The schedules whose last run the owner stopped.
        stopped: Vec<StoppedRun>,
    },
    /// The run of the schedule was stopped (v52): nothing it says after this
    /// is delivered.
    ScheduleRunStopped {
        /// The schedule.
        schedule_id: String,
        /// The run.
        run: String,
    },
    /// The schedule has no such run to stop: it's over, or its answer is
    /// already on its way (v52). Nothing was stopped.
    ScheduleRunOver {
        /// The schedule.
        schedule_id: String,
        /// The run.
        run: String,
    },
    /// The answer to a [`UiAction::ListScheduleNotes`] (v53).
    ScheduleNotes {
        /// The notes, the newest first: of a schedule that's still there as it
        /// was, and of the model that's in use.
        notes: Vec<ScheduleNote>,
        /// The schedule to ask for those after, when there are more.
        next: Option<String>,
        /// Whether they can't be read, and why is in the broker's log: there
        /// may be some then.
        unread: bool,
    },
    /// The schedule keeps no note now (v53), whether there was one or not.
    ScheduleNoteCleared {
        /// The schedule.
        schedule_id: String,
    },
    /// The note couldn't be cleared (v53): it may still be there, and the
    /// broker's log says why.
    ScheduleNoteNotCleared {
        /// The schedule.
        schedule_id: String,
    },
    /// The answer to a [`UiAction::ReadScheduleScript`] (v50).
    ScheduleScript {
        /// The result.
        outcome: ScheduleScript,
    },
    /// A standing grants operation's result.
    Grants {
        /// The result.
        outcome: GrantResult,
    },
    /// A skill invocation's result.
    Skill {
        /// The result, as the session protocol defines it.
        outcome: SkillResult,
    },
    /// The action was refused before anything ran.
    Refused {
        /// Why.
        reason: ActionRefusal,
    },
    /// An artifact revision's content (v2).
    ArtifactOpened {
        /// The artifact.
        artifact_id: String,
        /// The revision.
        revision: u32,
        /// What to show.
        body: ArtifactBody,
    },
    /// The artifact revision was shared (v2).
    ArtifactShared {
        /// The artifact.
        artifact_id: String,
        /// The revision shared.
        revision: u32,
    },
    /// The share-review gate refused it, and nothing left (v2).
    ShareRefused {
        /// The artifact.
        artifact_id: String,
        /// Why.
        reason: DeliveryRefusal,
    },
    /// The file was saved as an artifact revision (v2).
    ArtifactSaved {
        /// The artifact.
        artifact_id: String,
        /// Its revision.
        revision: u32,
    },
    /// The file was not saved (v2).
    FileRefused {
        /// Why.
        reason: FileRefusal,
    },
    /// The artifact action found nothing to act on (v2).
    ArtifactRefused {
        /// The artifact.
        artifact_id: String,
        /// Why.
        reason: ArtifactRefusal,
    },
    /// The control action was accepted; the handoff event follows (v2).
    ControlAccepted {
        /// The session.
        session_id: String,
        /// The handoff it starts.
        handoff: Handoff,
    },
    /// The control action was refused, and control did not move (v2).
    ControlRefused {
        /// The session.
        session_id: String,
        /// Why.
        reason: ControlRefusal,
    },
    /// The sign-in was kept, as this profile (WO-030).
    SignedInKept {
        /// The session.
        session_id: String,
        /// The profile it's kept as.
        profile: SignedInProfile,
    },
    /// A profile operation's result (WO-030).
    Profiles {
        /// The result.
        outcome: ProfileResult,
    },
    /// A sign-in operation's result (WO-030).
    SignIns {
        /// The result.
        outcome: SignInResult,
    },
    /// A side chat operation's result (v50, WO-078).
    Chats {
        /// The result.
        outcome: SideChatResult,
    },
    /// A goal operation's result.
    Goals {
        /// The result.
        outcome: GoalResult,
    },
    /// A memory operation's result.
    Memory {
        /// The result.
        outcome: KeptResult,
    },
    /// An operation on the owner's own earlier messages' result (v50,
    /// WO-081).
    Said {
        /// The result.
        outcome: SaidResult,
    },
    /// A skills operation's result (WO-046).
    Skills {
        /// The result.
        outcome: SkillsResult,
    },
    /// The decisions the owner made, the newest first.
    Decisions {
        /// They.
        decisions: Vec<DecisionRecord>,
    },
    /// The requests the owner's standing grants covered, the newest first.
    Covered {
        /// They.
        covered: Vec<CoveredRecord>,
    },
    /// The model usage the broker counted.
    Usage {
        /// The report.
        usage: UsageReport,
    },
    /// The model Hatchling uses, and the models its server has.
    Model {
        /// It.
        model: ModelState,
    },
    /// What's set up on this machine.
    Setup {
        /// It.
        setup: SetupState,
    },
    /// Hatchling is paused (v46, WO-070).
    Paused {
        /// Since when, and why.
        pause: PauseView,
    },
    /// After how long without the owner Hatchling pauses itself, as now set
    /// (v48, WO-070).
    Away {
        /// The setting.
        after: AwayAfter,
    },
    /// The pause is lifted (v46, WO-070): what the schedules missed while
    /// it was on, none of it run. Empty when nothing was missed, or when
    /// Hatchling wasn't paused.
    Resumed {
        /// The fires missed, a schedule each.
        missed: Vec<MissedFire>,
    },
    /// The posts on the owner's Feed page, the newest first.
    Feed {
        /// They.
        posts: Vec<FeedPost>,
    },
    /// An Ideas page operation's result.
    Suggestions {
        /// The result.
        outcome: SuggestionResult,
    },
    /// A Review page operation's result (WO-054).
    Review {
        /// The result.
        outcome: ReviewResult,
    },
    /// A runs operation's result (WO-060).
    Runs {
        /// The result.
        outcome: RunsResult,
    },
    /// The code was taken: the broker types it into the page next.
    CodeTaken {
        /// The session.
        session_id: String,
    },
    /// The code request was declined.
    CodeDeclined {
        /// The session.
        session_id: String,
    },
    /// The code wasn't taken, and why.
    CodeRefused {
        /// The session.
        session_id: String,
        /// Why.
        reason: CodeRefusal,
    },
    /// The user's input was done; a frame of the page after it follows
    /// (v2).
    InputDone {
        /// The session.
        session_id: String,
    },
    /// The browser didn't do the user's input (v2).
    InputFailed {
        /// The session.
        session_id: String,
        /// Why.
        failure: crate::browser::BrowserFailure,
    },
    /// The browser session was stopped (v2).
    BrowserStopped {
        /// The session.
        session_id: String,
    },
    /// The chat's run was stopped: the chat says so as it ends (v11).
    RunStopped {
        /// The chat.
        chat_id: String,
    },
    /// The chat had no run in flight to stop: it had ended (v11).
    NothingToStop {
        /// The chat.
        chat_id: String,
    },
    /// The chat's last run answered, or none stopped in its conversation:
    /// there's nothing to keep going from (v12).
    NothingToContinue {
        /// The chat.
        chat_id: String,
    },
    /// A call started (v50). Its first news follows.
    CallStarted {
        /// Its id.
        call_id: String,
    },
    /// The sound was taken, or the call does as asked (v50).
    CallTaken {
        /// The call.
        call_id: String,
    },
    /// The action on a call wasn't done (v50).
    CallRefused {
        /// Why.
        reason: CallRefusal,
    },
    /// A file may be sent: its parts follow (v5).
    FileInBegun {
        /// The file's id, for its parts and its end.
        upload_id: String,
        /// The most bytes a part carries.
        part_bytes: u32,
    },
    /// A part of the file was taken (v5).
    FileInPartTaken {
        /// The file.
        upload_id: String,
        /// The part.
        seq: u32,
    },
    /// The file was put in the Room's inbox (v5).
    FileInPlaced {
        /// The file.
        upload_id: String,
        /// How the chat shows it.
        file: FileIn,
    },
    /// The file is whole, and waits for the owner's yes (v50, #1525): it
    /// isn't in the inbox.
    FileInWaits {
        /// It, as the list of those that wait has it too.
        file: WaitingFile,
    },
    /// The owner's answer was done as they said (v50): with a yes the file is
    /// in the inbox, and the next run that answers them is told of it; with a
    /// no Hatchling's copy is deleted.
    FileAnswered {
        /// The file.
        upload_id: String,
        /// Their answer.
        give: bool,
    },
    /// The file wasn't taken in, the inbox wasn't listed or changed (v5),
    /// or no file by that id waits for the owner's word (v50).
    FileInRefused {
        /// Why.
        reason: FileInRefusal,
    },
    /// The files in the Room's inbox, by number (v5).
    Inbox {
        /// Its files.
        files: Vec<InboxFile>,
    },
    /// The files that wait for the owner's yes (v50, #1525). None of them is
    /// in the inbox.
    WaitingFiles {
        /// Them, the oldest first.
        files: Vec<WaitingFile>,
        /// How many more wait that can't be read now.
        #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
        unread: u32,
    },
    /// The file was taken out of the Room's inbox (v5).
    InboxFileRemoved {
        /// Its name, as it was.
        name: String,
    },
    /// The Library's files and folders, each newest first, and its
    /// standing (v7; folders v8).
    Library {
        /// Its files.
        files: Vec<LibraryFile>,
        /// Its folders (v8).
        folders: Vec<LibraryFolder>,
        /// What was removed that the open conversation gave, oldest first
        /// (v8): its chat says so.
        removed: Vec<LibraryRemoved>,
        /// Its use, and the open conversation's.
        standing: LibraryStanding,
    },
    /// A page of a folder's list (v8): at most [`FOLDER_PAGE`] entries,
    /// read back whole and to the folder's hash.
    Folder {
        /// The folder.
        id: String,
        /// The place of the first entry.
        from: u32,
        /// How many files the folder holds.
        total: u32,
        /// The page's entries, in the list's order.
        entries: Vec<FolderEntry>,
    },
    /// A file of a folder is ready to be read out (v8), read back whole and
    /// to its own hash. Its parts are asked as a file's are.
    FolderFileOutBegun {
        /// The download: its parts are asked by it.
        download_id: String,
        /// The folder.
        id: String,
        /// Its place in the folder's list.
        file: u32,
        /// Its path in the folder.
        path: String,
        /// Its length, in bytes.
        bytes: u64,
        /// Its SHA-256, in lowercase hex.
        sha256: String,
        /// How many parts it is, each [`FILE_IN_PART_BYTES`] but the last.
        parts: u32,
    },
    /// A file is ready to be read out of the Library (v7), read back
    /// whole and to its hash.
    FileOutBegun {
        /// The download: its parts are asked by it.
        download_id: String,
        /// The file.
        file: LibraryFile,
        /// How many parts it is, each [`FILE_IN_PART_BYTES`] but the last.
        parts: u32,
    },
    /// One part of the file being read out (v7).
    FileOutPartRead {
        /// The download.
        download_id: String,
        /// The part.
        seq: u32,
        /// Its bytes, base64.
        data: String,
    },
    /// The file wasn't read out (v7).
    FileOutRefused {
        /// Why.
        reason: FileOutRefusal,
    },
    /// The file was removed from the Library (v7).
    LibraryFileRemoved {
        /// The Library's id for it, as it was.
        id: String,
    },
}

/// Why a confirmation stopped waiting without the owner's decision.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ConfirmationClosure {
    /// The owner didn't decide in time.
    Expired,
    /// The broker took it back: nothing is left to act on an answer.
    Withdrawn,
}

/// Why a decision was not recorded.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DecisionRejection {
    /// No such confirmation.
    Unknown,
    /// The request changed since the user saw it.
    StaleRevision,
    /// The request lapsed.
    Expired,
    /// It was already decided. The earlier decision stands.
    AlreadyDecided,
    /// The request doesn't offer that decision: approving for the session
    /// what can only be approved once.
    NotOffered,
    /// The items it names to keep can't be kept (WO-055): the request has
    /// no items, it's a denial, or they're none, out of range or repeated.
    InvalidKeep,
}

/// Why an action was refused before anything ran.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActionRefusal {
    /// The connection has not completed the handshake.
    NotConnected,
    /// The action is malformed.
    BadRequest,
    /// This backend does not offer it.
    Unavailable,
    /// The caller's grants do not cover it: an API caller may
    /// do only what its grants allow, never more than the owner.
    NotGranted,
    /// Its answer is too long to send (v37, #863). It may have been done.
    TooBig,
    /// The side chat it names isn't there: it was deleted (v50, WO-078).
    NoSuchChat,
    /// What it asks for is done in the main chat only (v50, WO-078).
    MainChatOnly,
    /// The message was written while its chat was kept separate, and that
    /// shares what's remembered now (v50, WO-082). Nothing of it is kept.
    ChatShares,
}

/// The sentence for a version mismatch: the newer side's template,
/// with both versions filled in. `None` when the versions match.
#[must_use]
pub fn incompatibility_message(frontend: u16, backend: u16) -> Option<String> {
    let template = match frontend.cmp(&backend) {
        Ordering::Equal => return None,
        Ordering::Greater => FRONTEND_NEWER,
        Ordering::Less => BACKEND_NEWER,
    };
    Some(
        template
            .replace(FRONTEND_SLOT, &frontend.to_string())
            .replace(BACKEND_SLOT, &backend.to_string()),
    )
}

/// The backend's answer to a [`UiRequest::Hello`] at `frontend`.
#[must_use]
pub fn negotiate(frontend: u16) -> UiResponse {
    negotiate_between(frontend, UI_SCHEMA_VERSION)
}

/// [`negotiate`] against a given backend version.
fn negotiate_between(frontend: u16, backend: u16) -> UiResponse {
    incompatibility_message(frontend, backend).map_or(
        UiResponse::Welcome {
            schema_version: backend,
            session_protocol: PROTOCOL_VERSION,
            grants: Vec::new(),
            kept_to: None,
        },
        |message| UiResponse::Incompatible {
            frontend,
            backend,
            message,
        },
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::subagent::ChildFailure;

    /// Cells held by process limits alone are on the wire only when they
    /// are: an install whose cells have a cgroup says what it always said.
    #[test]
    fn process_limits_only_is_on_the_wire_only_when_true() {
        let setup = |process_limits_only| SetupState {
            vault: VaultProtection {
                tier: VaultTier::File,
                keys: 0,
                codes: 0,
                codes_unconfirmed: false,
            },
            last_backup: None,
            windows_setup: false,
            room_disk: None,
            process_limits_only,
            keep_running: None,
            stopped: None,
            paused: None,
            away: None,
        };
        pinned(
            &setup(false),
            &json!({"vault": {"tier": "file", "keys": 0, "codes": 0}}),
        );
        pinned(
            &setup(true),
            &json!({
                "vault": {"tier": "file", "keys": 0, "codes": 0},
                "process_limits_only": true,
            }),
        );
    }

    /// Keeping Hatchling running and when it wasn't are on the wire only
    /// when the broker knows them (WO-054).
    #[test]
    fn keep_running_and_a_stop_are_on_the_wire_only_when_known() {
        let bare = SetupState {
            vault: VaultProtection {
                tier: VaultTier::File,
                keys: 0,
                codes: 0,
                codes_unconfirmed: false,
            },
            last_backup: None,
            windows_setup: true,
            room_disk: None,
            process_limits_only: false,
            keep_running: None,
            stopped: None,
            paused: None,
            away: None,
        };
        pinned(
            &bare,
            &json!({"vault": {"tier": "file", "keys": 0, "codes": 0}, "windows_setup": true}),
        );
        pinned(
            &SetupState {
                keep_running: Some(false),
                stopped: Some(StoppedView { from: 10, to: 70 }),
                ..bare
            },
            &json!({
                "vault": {"tier": "file", "keys": 0, "codes": 0},
                "windows_setup": true,
                "keep_running": false,
                "stopped": {"from": 10, "to": 70},
            }),
        );
    }

    /// The away setting, its action and answer, and the setup's `away`, on
    /// the wire (v48, WO-070).
    #[test]
    fn the_away_setting_is_on_the_wire() {
        pinned(
            &UiAction::SetAway {
                after: AwayAfter::Days(30),
            },
            &json!({"action": "set_away", "after": {"days": 30}}),
        );
        pinned(
            &UiAction::SetAway {
                after: AwayAfter::Never,
            },
            &json!({"action": "set_away", "after": "never"}),
        );
        pinned(
            &UiActionResult::Away {
                after: AwayAfter::DEFAULT,
            },
            &json!({"result": "away", "after": {"days": 14}}),
        );
        assert_eq!(MAX_AWAY_DAYS, 365);
        assert_eq!(UI_SCHEMA_VERSION, 53);
    }

    /// The owner's pause, its actions and answers, and the setup's
    /// `paused`, on the wire (WO-070).
    #[test]
    fn the_pause_is_on_the_wire() {
        pinned(&UiAction::Pause {}, &json!({"action": "pause"}));
        pinned(&UiAction::Resume {}, &json!({"action": "resume"}));
        let pause = PauseView {
            since: Some(1_700),
            by: PausedBy::Owner,
        };
        pinned(
            &UiActionResult::Paused { pause },
            &json!({"result": "paused", "pause": {"since": 1_700, "by": "owner"}}),
        );
        pinned(
            &PauseView {
                by: PausedBy::Away,
                ..pause
            },
            &json!({"since": 1_700, "by": "away"}),
        );
        pinned(
            &PauseView {
                since: None,
                by: PausedBy::Unreadable,
            },
            &json!({"by": "unreadable"}),
        );
        pinned(
            &UiActionResult::Resumed {
                missed: vec![
                    MissedFire {
                        schedule_id: String::from("s1"),
                        first: 60,
                        count: 3,
                        once: false,
                    },
                    MissedFire {
                        schedule_id: String::from("s2"),
                        first: 120,
                        count: 1,
                        once: true,
                    },
                ],
            },
            &json!({"result": "resumed", "missed": [
                {"schedule_id": "s1", "first": 60, "count": 3},
                {"schedule_id": "s2", "first": 120, "count": 1, "once": true},
            ]}),
        );
        pinned(
            &SetupState {
                vault: VaultProtection {
                    tier: VaultTier::File,
                    keys: 0,
                    codes: 0,
                    codes_unconfirmed: false,
                },
                last_backup: None,
                windows_setup: false,
                room_disk: None,
                process_limits_only: false,
                keep_running: None,
                stopped: None,
                paused: Some(pause),
                away: None,
            },
            &json!({
                "vault": {"tier": "file", "keys": 0, "codes": 0},
                "paused": {"since": 1_700, "by": "owner"},
            }),
        );
    }

    /// Serializes to exactly `expected` and reads back unchanged.
    fn pinned<T>(value: &T, expected: &Value)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        assert_eq!(&serde_json::to_value(value).unwrap(), expected);
        let back: T = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(&back, value);
    }

    fn event(kind: SubagentEvent) -> ActivityEvent {
        ActivityEvent {
            event_id: String::from("run-1:3"),
            ts: String::from("2026-10-07T02:00:00Z"),
            run_id: String::from("run-1"),
            kind,
        }
    }

    fn finished(verdict: ChildVerdict) -> SubagentEvent {
        SubagentEvent::Finished {
            child_id: String::from("c1"),
            result_hash: String::from("ab"),
            steps_spent: 2,
            verdict,
        }
    }

    fn api_call(outcome: ApiOutcome) -> SubagentEvent {
        SubagentEvent::ApiCall {
            caller: String::from("uid 1000"),
            capabilities: vec![String::from("goals:read")],
            request: ApiRequest::ManageSchedule,
            outcome,
        }
    }

    fn harness_run(outcome: HarnessOutcome) -> SubagentEvent {
        SubagentEvent::HarnessRun {
            harness: String::from("claude-code"),
            binary_sha256: String::from("ab"),
            brief_sha256: String::from("cd"),
            outcome,
            files_changed: 2,
            network: None,
        }
    }

    fn file_in(ended: FileInEnded) -> SubagentEvent {
        SubagentEvent::FileIn {
            name: (ended == FileInEnded::Placed).then(|| String::from("0001-notes.txt")),
            bytes: 3,
            ended,
            answered: None,
            upload_id: None,
        }
    }

    /// A file that waited for the owner's yes, as Activity keeps it.
    fn waited(ended: FileInEnded, answer: FileAnswer) -> SubagentEvent {
        SubagentEvent::FileIn {
            name: (ended == FileInEnded::Placed).then(|| String::from("0001-notes.txt")),
            bytes: 3,
            ended,
            answered: Some(answer),
            upload_id: Some(String::from("file-1")),
        }
    }

    /// A file in is activity by the inbox's name, its size and how it
    /// ended: never what it held, nor the owner's name for it.
    #[test]
    fn a_file_out_is_activity_by_its_name_size_and_ending() {
        let out = |name: Option<&str>, ended| SubagentEvent::FileOut {
            name: name.map(str::to_owned),
            bytes: 9,
            ended,
            files: None,
        };
        pinned(
            &event(out(Some("report.pdf"), FileOutEnded::Offered)),
            &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "file_out", "name": "report.pdf", "bytes": 9, "ended": "offered"}),
        );
        // A folder kept says its count of files (v8).
        pinned(
            &event(SubagentEvent::FileOut {
                name: Some(String::from("site")),
                bytes: 9,
                ended: FileOutEnded::Offered,
                files: Some(3),
            }),
            &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "file_out", "name": "site", "bytes": 9, "ended": "offered", "files": 3}),
        );
        for (ended, word, state) in [
            (FileOutEnded::Offered, "offered", ActivityState::Success),
            (FileOutEnded::Withheld, "withheld", ActivityState::Failed),
            (
                FileOutEnded::Unchecked,
                "unchecked",
                ActivityState::Interrupted,
            ),
            (FileOutEnded::Refused, "refused", ActivityState::Failed),
        ] {
            pinned(
                &event(out(None, ended)),
                &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                    "event": "file_out", "bytes": 9, "ended": word}),
            );
            assert_eq!(activity_state(&out(None, ended)), state, "{word}");
        }
    }

    /// A chat run Hatchling stopped while it answered is activity by its
    /// run and how many commands it lost (WO-044): never what they were.
    #[test]
    fn a_run_hatchling_stopped_is_activity_by_its_count_of_lost_commands() {
        pinned(
            &event(SubagentEvent::RunInterrupted { lost: 2 }),
            &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "run_interrupted", "lost": 2}),
        );
    }

    /// A call that ended is activity by how long it was (v50).
    #[test]
    fn a_call_that_ended_is_activity_by_its_length() {
        pinned(
            &event(SubagentEvent::Called { seconds: 61 }),
            &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "called", "seconds": 61}),
        );
    }

    /// A script's run is activity by its schedule, its hash and how it went
    /// (v50, WO-079): nothing of what it is or printed.
    #[test]
    fn a_scripts_run_is_activity_by_its_hash_and_how_it_went() {
        use crate::ScriptEnd::{Busy, Done, Exited, Lost, NotStarted, OutOfTime, Signaled};

        let ran = |end| SubagentEvent::ScriptRan {
            schedule_id: s("sch-1"),
            sha256: s("ab"),
            ran: crate::ScriptRan {
                at: 1_790_000_000,
                end,
                ran_ms: 1_200,
                printed: 40,
            },
        };
        for (end, wire, state, failed) in [
            (Done, json!({"how": "done"}), ActivityState::Success, false),
            (
                Exited { code: 1 },
                json!({"how": "exited", "code": 1}),
                ActivityState::Failed,
                true,
            ),
            (
                Signaled { signal: 9 },
                json!({"how": "signaled", "signal": 9}),
                ActivityState::Failed,
                true,
            ),
            (
                OutOfTime,
                json!({"how": "out-of-time"}),
                ActivityState::Failed,
                true,
            ),
            (
                Lost,
                json!({"how": "lost"}),
                ActivityState::Interrupted,
                true,
            ),
            (
                NotStarted,
                json!({"how": "not-started"}),
                ActivityState::Failed,
                true,
            ),
            (
                Busy,
                json!({"how": "busy"}),
                ActivityState::Interrupted,
                false,
            ),
        ] {
            pinned(
                &event(ran(end)),
                &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                    "event": "script_ran", "schedule_id": "sch-1", "sha256": "ab",
                    "ran": {"at": 1_790_000_000, "end": wire, "ran_ms": 1200, "printed": 40}}),
            );
            assert_eq!(activity_state(&ran(end)), state, "its place in the feed");
            assert_eq!(end.failed(), failed, "whether it counts as a failure");
        }
    }

    /// Each decision approves for its own scope, and a denial for none
    /// (WO-036): what a card's scopes are checked against.
    #[test]
    fn each_decision_approves_for_its_own_scope() {
        assert_eq!(Decision::Approve.scope(), Some(GrantScope::Once));
        assert_eq!(Decision::ApproveSession.scope(), Some(GrantScope::Task));
        assert_eq!(Decision::ApproveDay.scope(), Some(GrantScope::Day));
        assert_eq!(Decision::ApproveAlways.scope(), Some(GrantScope::Always));
        assert_eq!(Decision::Deny.scope(), None);
        pinned(&Decision::ApproveDay, &json!("approve_day"));
        pinned(&GrantScope::Day, &json!("day"));
        pinned(&GrantKind::WebVisit, &json!("web.visit"));
    }

    /// What a covered request is said as, on the wire.
    #[test]
    fn covered_requests_are_listed_as_kept() {
        pinned(
            &UiAction::ListCovered {},
            &json!({"action": "list_covered"}),
        );
        pinned(
            &UiActionResult::Covered {
                covered: vec![CoveredRecord {
                    key: s("web.visit:https://a.example"),
                    scope: GrantScope::Day,
                    url: Some(s("https://a.example/page?q=1")),
                    via: CoveredVia::Browser,
                    task: s("t-1"),
                    count: 1,
                    at: s("2026-11-20T08:00:00Z"),
                }],
            },
            &json!({"result": "covered", "covered": [{"key": "web.visit:https://a.example", "scope": "day", "url": "https://a.example/page?q=1", "via": "browser", "task": "t-1", "count": 1, "at": "2026-11-20T08:00:00Z"}]}),
        );
    }

    #[test]
    fn a_file_offered_and_one_withheld_have_their_wire_form() {
        let file = LibraryFile {
            id: s("f1"),
            name: s("report.pdf"),
            bytes: 9,
            sha256: s("ab"),
            kept_at: s("2026-11-17T00:00:00Z"),
            conversation: 4,
            reply: Some(s("run-1")),
        };
        pinned(
            &UiEventBody::FileOffered(FileOffered {
                chat_id: s("local"),
                message_id: s("file-1"),
                file,
            }),
            &json!({"kind": "file_offered", "chat_id": "local", "message_id": "file-1",
                "file": {"id": "f1", "name": "report.pdf", "bytes": 9, "sha256": "ab",
                    "kept_at": "2026-11-17T00:00:00Z", "conversation": 4, "reply": "run-1"}}),
        );
        for (name, expected) in [
            (
                Some(s("notes.txt")),
                json!({"kind": "file_withheld", "chat_id": "local",
                "message_id": "file-2", "name": "notes.txt"}),
            ),
            (
                None,
                json!({"kind": "file_withheld", "chat_id": "local", "message_id": "file-2"}),
            ),
        ] {
            pinned(
                &UiEventBody::FileWithheld(FileWithheld {
                    chat_id: s("local"),
                    message_id: s("file-2"),
                    name,
                }),
                &expected,
            );
        }
        assert_eq!(UI_SCHEMA_VERSION, 53);
    }

    /// A batch card's items on the wire (WO-055, v15): each memory's fields
    /// in order; a card without any says none, and one from before v15
    /// reads as none.
    #[test]
    fn a_batch_cards_items_have_their_wire_form() {
        let field = |label: &str, value: &str, source| ConfirmationField {
            label: label.to_owned(),
            value: value.to_owned(),
            source,
            code: false,
        };
        let card = ConfirmationRequest {
            confirmation_id: s("k1"),
            revision: 2,
            chat_id: Some(s("main")),
            summary: s("Remember these 2 things?"),
            expires_at: None,
            digest: s("ab12"),
            fields: vec![field("Operation", "Keep each.", FieldSource::Broker)],
            grant_key: None,
            scopes: vec![GrantScope::Once],
            approve: Some(s("Remember them")),
            items: vec![
                ConfirmationItem {
                    fields: vec![field(
                        "What it would remember",
                        "A cat.",
                        FieldSource::Agent,
                    )],
                },
                ConfirmationItem {
                    fields: vec![field(
                        "What it would remember",
                        "Metric.",
                        FieldSource::Agent,
                    )],
                },
            ],
        };
        let wire = json!({"confirmation_id": "k1", "revision": 2, "chat_id": "main", "summary": "Remember these 2 things?", "expires_at": null, "digest": "ab12", "fields": [{"label": "Operation", "value": "Keep each.", "source": "broker"}], "grant_key": null, "scopes": ["once"], "approve": "Remember them", "items": [{"fields": [{"label": "What it would remember", "value": "A cat.", "source": "agent"}]}, {"fields": [{"label": "What it would remember", "value": "Metric.", "source": "agent"}]}]});
        assert_eq!(serde_json::to_value(&card).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<ConfirmationRequest>(wire).unwrap(),
            card
        );
        let mut before = serde_json::to_value(&card).unwrap();
        before.as_object_mut().unwrap().remove("items");
        assert!(
            serde_json::from_value::<ConfirmationRequest>(before)
                .unwrap()
                .items
                .is_empty()
        );
    }

    /// A decision that keeps some of a batch (WO-055, v15): `keep` names
    /// the places kept; without it, it's left out, and a decision from
    /// before v15 reads as keeping them all. Its rejection has its name.
    #[test]
    fn a_decision_keeping_some_items_has_its_wire_form() {
        let some = UiAction::Decide {
            confirmation_id: s("k1"),
            revision: 3,
            digest: s("ab12"),
            decision: Decision::Approve,
            keep: Some(vec![0, 2]),
        };
        let wire = json!({"action": "decide", "confirmation_id": "k1", "revision": 3, "digest": "ab12", "decision": "approve", "keep": [0, 2]});
        assert_eq!(serde_json::to_value(&some).unwrap(), wire);
        assert_eq!(serde_json::from_value::<UiAction>(wire).unwrap(), some);
        let all = json!({"action": "decide", "confirmation_id": "k1", "revision": 3, "digest": "ab12", "decision": "approve"});
        let read = serde_json::from_value::<UiAction>(all.clone()).unwrap();
        assert!(matches!(&read, UiAction::Decide { keep: None, .. }));
        assert_eq!(serde_json::to_value(&read).unwrap(), all);
        assert_eq!(
            serde_json::to_value(DecisionRejection::InvalidKeep).unwrap(),
            json!("invalid_keep")
        );
    }

    #[test]
    fn the_skills_action_and_results_have_their_wire_form() {
        let digest = "ab".repeat(32);
        for (op, expected) in [
            (SkillsOp::List, json!({"op": "list"})),
            (
                SkillsOp::Enable {
                    name: s("notes"),
                    digest: digest.clone(),
                },
                json!({"op": "enable", "name": "notes", "digest": digest}),
            ),
            (
                SkillsOp::Disable { name: s("notes") },
                json!({"op": "disable", "name": "notes"}),
            ),
        ] {
            pinned(
                &UiAction::ManageSkills { op },
                &json!({"action": "manage_skills", "op": expected}),
            );
        }
        let listing = SkillListing {
            name: s("notes"),
            version: s("1"),
            description: s("Use when asked."),
            signer: "cd".repeat(32),
            digest: digest.clone(),
            capabilities: vec![s("fs.read")],
            instructions: Some(s("SKILL.md")),
            program: None,
            files: vec![SkillFile {
                path: s("SKILL.md"),
                bytes: 8,
            }],
            state: SkillState::Changed,
        };
        pinned(
            &UiActionResult::Skills {
                outcome: SkillsResult::Listed {
                    skills: vec![listing],
                },
            },
            &json!({"result": "skills", "outcome": {"result": "listed", "skills": [{
                "name": "notes", "version": "1", "description": "Use when asked.",
                "signer": "cd".repeat(32), "digest": digest,
                "capabilities": ["fs.read"], "instructions": "SKILL.md", "program": null,
                "files": [{"path": "SKILL.md", "bytes": 8}], "state": "changed"
            }]}}),
        );
        for (outcome, tag) in [
            (SkillsResult::Enabled, "enabled"),
            (SkillsResult::Disabled, "disabled"),
            (SkillsResult::NotFound, "not_found"),
            (SkillsResult::Changed, "changed"),
            (SkillsResult::Off, "off"),
            (SkillsResult::Failed, "failed"),
        ] {
            pinned(
                &UiActionResult::Skills { outcome },
                &json!({"result": "skills", "outcome": {"result": tag}}),
            );
        }
        for (state, tag) in [
            (SkillState::Enabled, "enabled"),
            (SkillState::Waiting, "waiting"),
        ] {
            pinned(&state, &json!(tag));
        }
    }

    #[test]
    fn the_librarys_actions_results_and_event_have_their_wire_form() {
        for (action, expected) in [
            (UiAction::ListLibrary {}, json!({"action": "list_library"})),
            (
                UiAction::BeginFileOut {
                    id: s("f1"),
                    file: None,
                },
                json!({"action": "begin_file_out", "id": "f1"}),
            ),
            (
                UiAction::BeginFileOut {
                    id: s("d1"),
                    file: Some(3),
                },
                json!({"action": "begin_file_out", "id": "d1", "file": 3}),
            ),
            (
                UiAction::ListFolder {
                    id: s("d1"),
                    from: 32,
                },
                json!({"action": "list_folder", "id": "d1", "from": 32}),
            ),
            (
                UiAction::FileOutPart {
                    download_id: s("out-1"),
                    seq: 2,
                },
                json!({"action": "file_out_part", "download_id": "out-1", "seq": 2}),
            ),
            (
                UiAction::RemoveLibraryFile { id: s("f1") },
                json!({"action": "remove_library_file", "id": "f1"}),
            ),
        ] {
            pinned(&action, &expected);
        }
        let file = LibraryFile {
            id: s("f1"),
            name: s("report.pdf"),
            bytes: 9,
            sha256: s("ab"),
            kept_at: s("2026-11-17T00:00:00Z"),
            conversation: 2,
            reply: Some(s("run-1")),
        };
        let shown = json!({"id": "f1", "name": "report.pdf", "bytes": 9, "sha256": "ab",
            "kept_at": "2026-11-17T00:00:00Z", "conversation": 2, "reply": "run-1"});
        for (result, expected) in [
            (
                UiActionResult::FileOutBegun {
                    download_id: s("out-1"),
                    file,
                    parts: 1,
                },
                json!({"result": "file_out_begun", "download_id": "out-1", "file": shown, "parts": 1}),
            ),
            (
                UiActionResult::FileOutPartRead {
                    download_id: s("out-1"),
                    seq: 0,
                    data: s("YWI="),
                },
                json!({"result": "file_out_part_read", "download_id": "out-1", "seq": 0, "data": "YWI="}),
            ),
            (
                UiActionResult::LibraryFileRemoved { id: s("f1") },
                json!({"result": "library_file_removed", "id": "f1"}),
            ),
        ] {
            pinned(&result, &expected);
        }
        for (reason, said) in [
            (FileOutRefusal::Gone, "gone"),
            (FileOutRefusal::Damaged, "damaged"),
            (FileOutRefusal::Busy, "busy"),
            (FileOutRefusal::UnknownDownload, "unknown_download"),
            (FileOutRefusal::NotAFolder, "not_a_folder"),
            (FileOutRefusal::AFolder, "a_folder"),
            (FileOutRefusal::OutOfRange, "out_of_range"),
            (FileOutRefusal::OutOfStep, "out_of_step"),
        ] {
            pinned(
                &UiActionResult::FileOutRefused { reason },
                &json!({"result": "file_out_refused", "reason": {"refusal": said}}),
            );
        }
        pinned(
            &UiEventBody::LibraryChanged {},
            &json!({"kind": "library_changed"}),
        );
    }

    #[test]
    fn a_file_in_is_activity_by_its_inbox_name_size_and_ending() {
        pinned(
            &event(file_in(FileInEnded::Placed)),
            &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "file_in", "name": "0001-notes.txt", "bytes": 3, "ended": "placed"}),
        );
        pinned(
            &event(file_in(FileInEnded::Unknown)),
            &json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "file_in", "bytes": 3, "ended": "unknown"}),
        );
    }

    #[test]
    fn a_file_that_waited_is_activity_with_whose_word_it_ended_by() {
        for (ended, answer, by, state) in [
            ("placed", FileAnswer::Yes, "yes", ActivityState::Success),
            ("abandoned", FileAnswer::No, "no", ActivityState::Success),
            (
                "abandoned",
                FileAnswer::Nobody,
                "nobody",
                ActivityState::Interrupted,
            ),
            (
                "unknown",
                FileAnswer::Yes,
                "yes",
                ActivityState::Interrupted,
            ),
        ] {
            let how = serde_json::from_value(json!(ended)).unwrap();
            let kind = waited(how, answer);
            assert_eq!(activity_state(&kind), state, "{ended} by {by}");
            let mut line = json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z", "run_id": "run-1",
                "event": "file_in", "bytes": 3, "ended": ended, "answered": by, "upload_id": "file-1"});
            if ended == "placed" {
                let fields = line.as_object_mut().unwrap();
                fields.insert(String::from("name"), json!("0001-notes.txt"));
            }
            pinned(&event(kind), &line);
        }
    }

    /// 0.13.0's own words for a file in, and for how it ended, as its source
    /// has them: it reads the lines of a file that waited, so an owner who
    /// goes back to it still sees them. A new value of `ended` it couldn't
    /// read, and the line would be missing there: say anything new beside it.
    #[test]
    fn the_last_release_reads_the_line_of_a_file_that_waited() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(rename_all = "snake_case")]
        enum Ended {
            Placed,
            Refused,
            Unknown,
            Abandoned,
        }
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "event")]
        enum Kind {
            #[serde(rename = "file_in")]
            FileIn {
                #[serde(default)]
                name: Option<String>,
                bytes: u64,
                ended: Ended,
            },
        }
        #[derive(Debug, Deserialize)]
        struct Line {
            event_id: String,
            #[serde(flatten)]
            kind: Kind,
        }
        for (ended, answer, read) in [
            (FileInEnded::Placed, FileAnswer::Yes, Ended::Placed),
            (FileInEnded::Refused, FileAnswer::Yes, Ended::Refused),
            (FileInEnded::Unknown, FileAnswer::Yes, Ended::Unknown),
            (FileInEnded::Abandoned, FileAnswer::No, Ended::Abandoned),
            (FileInEnded::Abandoned, FileAnswer::Nobody, Ended::Abandoned),
        ] {
            let written = serde_json::to_string(&event(waited(ended, answer))).unwrap();
            assert!(written.contains("answered"), "{written}");
            let line: Line = serde_json::from_str(&written).unwrap();
            assert_eq!(line.event_id, "run-1:3");
            let name = (ended == FileInEnded::Placed).then(|| String::from("0001-notes.txt"));
            assert_eq!(
                line.kind,
                Kind::FileIn {
                    name,
                    bytes: 3,
                    ended: read
                }
            );
        }
    }

    #[test]
    fn a_harness_run_is_activity_with_its_pinned_binary_and_brief_hash() {
        pinned(
            &event(harness_run(HarnessOutcome::NeedsClarification)),
            &json!({
                "event_id": "run-1:3",
                "ts": "2026-10-07T02:00:00Z",
                "run_id": "run-1",
                "event": "harness_run",
                "harness": "claude-code",
                "binary_sha256": "ab",
                "brief_sha256": "cd",
                "outcome": "needs_clarification",
                "files_changed": 2,
            }),
        );
    }

    #[test]
    fn an_api_call_is_activity_with_its_kind_never_its_content() {
        pinned(
            &event(api_call(ApiOutcome::Served)),
            &json!({
                "event_id": "run-1:3",
                "ts": "2026-10-07T02:00:00Z",
                "run_id": "run-1",
                "event": "api_call",
                "caller": "uid 1000",
                "capabilities": ["goals:read"],
                "request": "manage_schedule",
                "outcome": "served",
            }),
        );
        pinned(
            &UiActionResult::Refused {
                reason: ActionRefusal::NotGranted,
            },
            &json!({"result": "refused", "reason": "not_granted"}),
        );
    }

    #[test]
    fn every_subagent_event_has_its_feed_state() {
        let spawned = SubagentEvent::Spawned {
            child_id: String::from("c1"),
            parent_run_id: String::from("run-1"),
            task_brief_hash: String::from("cd"),
            budget_steps: 3,
            capabilities: Vec::new(),
            depth: 1,
        };
        let progress = SubagentEvent::Progress {
            child_id: String::from("c1"),
            note: String::from("reading"),
            steps_spent: 1,
        };
        let killed = SubagentEvent::Killed {
            child_id: String::from("c1"),
            reason: String::from("enough"),
            partial_result_hash: None,
            steps_spent: 1,
        };
        let failed = SubagentEvent::Failed {
            child_id: String::from("c1"),
            failure: ChildFailure::Timeout,
            detail: String::new(),
            steps_spent: 3,
        };
        for (kind, state) in [
            (spawned, ActivityState::Pending),
            (progress, ActivityState::Pending),
            (finished(ChildVerdict::Ok), ActivityState::Success),
            (finished(ChildVerdict::Partial), ActivityState::Partial),
            (killed, ActivityState::Interrupted),
            (failed, ActivityState::Failed),
            (api_call(ApiOutcome::Served), ActivityState::Success),
            (api_call(ApiOutcome::Refused), ActivityState::Failed),
            (harness_run(HarnessOutcome::Done), ActivityState::Success),
            (
                harness_run(HarnessOutcome::NeedsClarification),
                ActivityState::Partial,
            ),
            (harness_run(HarnessOutcome::Failed), ActivityState::Failed),
            (harness_run(HarnessOutcome::TimedOut), ActivityState::Failed),
            (harness_run(HarnessOutcome::Refused), ActivityState::Failed),
            (file_in(FileInEnded::Placed), ActivityState::Success),
            (file_in(FileInEnded::Refused), ActivityState::Failed),
            (file_in(FileInEnded::Unknown), ActivityState::Interrupted),
            (file_in(FileInEnded::Abandoned), ActivityState::Interrupted),
            (
                SubagentEvent::RunInterrupted { lost: 2 },
                ActivityState::Interrupted,
            ),
            (
                SubagentEvent::Called { seconds: 61 },
                ActivityState::Success,
            ),
            (
                SubagentEvent::RunSummary {
                    cell_id: String::from("run-1"),
                    chat: true,
                    skills: Vec::new(),
                    tools: Vec::new(),
                    model_calls: 1,
                    model_calls_refused: 1,
                    refusals: Vec::new(),
                    said: 0,
                    peak_input_tokens: 10,
                    output_tokens: 2,
                    thinking_off: 0,
                    did: crate::run_record::Did::default(),
                    context_window: None,
                    model_on_cpu: None,
                    memory_low: false,
                    model: None,
                    chat_id: None,
                    context_parts: None,
                    answers: 0,
                    answered_in: Vec::new(),
                    looked_in: Vec::new(),
                },
                ActivityState::Success,
            ),
        ] {
            assert_eq!(activity_state(&kind), state, "{kind:?}");
        }
    }

    #[test]
    fn an_activity_event_carries_its_state_and_time_on_the_wire() {
        let ui = UiEvent::activity(7, event(finished(ChildVerdict::Ok)));
        assert_eq!(ui.seq, 7);
        assert_eq!(ui.ts, "2026-10-07T02:00:00Z");
        pinned(
            &UiResponse::Event(ui),
            &json!({
                "type": "event",
                "seq": 7,
                "ts": "2026-10-07T02:00:00Z",
                "body": {
                    "kind": "activity",
                    "state": "success",
                    "event": {
                        "event_id": "run-1:3",
                        "ts": "2026-10-07T02:00:00Z",
                        "run_id": "run-1",
                        "event": "subagent_finished",
                        "child_id": "c1",
                        "result_hash": "ab",
                        "steps_spent": 2,
                        "verdict": "ok",
                    },
                },
            }),
        );
        let killed = UiEvent::activity(
            8,
            event(SubagentEvent::Killed {
                child_id: String::from("c1"),
                reason: String::from("enough"),
                partial_result_hash: Some(String::from("ef")),
                steps_spent: 1,
            }),
        );
        let body = serde_json::to_value(&killed.body).unwrap();
        assert_eq!(body.get("state"), Some(&json!("interrupted")));
    }

    #[test]
    fn the_handshake_and_its_refusal_are_pinned() {
        pinned(
            &UiRequest::Hello {
                schema_version: 1,
                client: String::from("web"),
                token: None,
                side_chats: false,
            },
            &json!({"type": "hello", "schema_version": 1, "client": "web", "token": null}),
        );
        pinned(
            &UiRequest::Hello {
                schema_version: 3,
                client: String::from("cli"),
                token: Some(ApiToken::new(String::from("t"))),
                side_chats: false,
            },
            &json!({"type": "hello", "schema_version": 3, "client": "cli", "token": "t"}),
        );
        // A UI that predates the token still reads as tokenless.
        assert_eq!(
            serde_json::from_value::<UiRequest>(
                json!({"type": "hello", "schema_version": 3, "client": "web"})
            )
            .unwrap(),
            UiRequest::Hello {
                schema_version: 3,
                client: String::from("web"),
                token: None,
                side_chats: false,
            }
        );
        pinned(
            &UiRequest::Subscribe {
                after_seq: Some(41),
            },
            &json!({"type": "subscribe", "after_seq": 41}),
        );
        pinned(
            &UiRequest::Subscribe { after_seq: None },
            &json!({"type": "subscribe", "after_seq": null}),
        );
        pinned(
            &negotiate(UI_SCHEMA_VERSION),
            &json!({"type": "welcome", "schema_version": UI_SCHEMA_VERSION, "session_protocol": PROTOCOL_VERSION}),
        );
        // A welcome names the connection's grants, and the newest event
        // kept for it; one without them reads as holding none.
        pinned(
            &UiResponse::Welcome {
                schema_version: UI_SCHEMA_VERSION,
                session_protocol: PROTOCOL_VERSION,
                grants: vec![crate::ScheduleGrant::ChannelSend {
                    channel: String::from("local"),
                }],
                kept_to: Some(42),
            },
            &json!({
                "type": "welcome",
                "schema_version": UI_SCHEMA_VERSION,
                "session_protocol": PROTOCOL_VERSION,
                "grants": [{"grant": "channel-send", "channel": "local"}],
                "kept_to": 42,
            }),
        );
        let message = incompatibility_message(UI_SCHEMA_VERSION + 1, UI_SCHEMA_VERSION).unwrap();
        pinned(
            &negotiate(UI_SCHEMA_VERSION + 1),
            &json!({
                "type": "incompatible",
                "frontend": UI_SCHEMA_VERSION + 1,
                "backend": UI_SCHEMA_VERSION,
                "message": message,
            }),
        );
    }

    #[test]
    fn a_mismatch_says_which_side_to_update_in_plain_words() {
        assert_eq!(
            incompatibility_message(3, 3),
            None,
            "matching versions are no mismatch"
        );
        assert_eq!(
            incompatibility_message(3, 2).as_deref(),
            Some(
                "frontend v3 needs broker \u{2265} v3; broker is v2 \u{2014} restart the broker to update"
            )
        );
        assert_eq!(
            incompatibility_message(2, 3).as_deref(),
            Some(
                "broker v3 needs frontend \u{2265} v3; frontend is v2 \u{2014} reload the frontend to update"
            )
        );
        assert_eq!(
            negotiate_between(4, 4),
            UiResponse::Welcome {
                schema_version: 4,
                session_protocol: PROTOCOL_VERSION,
                grants: Vec::new(),
                kept_to: None,
            }
        );
        let older_backend = negotiate_between(5, 4);
        let expected = UiResponse::Incompatible {
            frontend: 5,
            backend: 4,
            message: incompatibility_message(5, 4).unwrap(),
        };
        assert_eq!(older_backend, expected);
        let newer_backend = negotiate_between(4, 5);
        let expected = UiResponse::Incompatible {
            frontend: 4,
            backend: 5,
            message: incompatibility_message(4, 5).unwrap(),
        };
        assert_eq!(newer_backend, expected);
    }

    #[test]
    fn chat_artifact_schedule_and_confirmation_events_are_pinned() {
        let at = |seq, body| UiEvent {
            seq,
            ts: String::from("t"),
            body,
        };
        pinned(
            &at(
                1,
                UiEventBody::ChatMessage(ChatMessage {
                    chat_id: String::from("main"),
                    message_id: String::from("m1"),
                    author: ChatAuthor::Agent,
                    run: None,
                    out_of_steps: false,
                    remembered: None,
                    brings_back: None,
                    spoken: false,
                    text: String::from("<b>hi</b>"),
                }),
            ),
            &json!({"seq": 1, "ts": "t", "body": {"kind": "chat_message", "chat_id": "main", "message_id": "m1", "author": "agent", "text": "<b>hi</b>"}}),
        );
        pinned(
            &at(
                2,
                UiEventBody::Artifact(ArtifactStatus::Failed {
                    build_id: String::from("b1"),
                    build_kind: String::from("page"),
                    failure: BuildFailure::BadOutput,
                }),
            ),
            &json!({"seq": 2, "ts": "t", "body": {"kind": "artifact", "state": "failed", "build_id": "b1", "build_kind": "page", "failure": "bad-output"}}),
        );
        pinned(
            &at(
                3,
                UiEventBody::Artifact(ArtifactStatus::Refused {
                    build_id: String::from("b1"),
                    refusal: DeliveryRefusal::HashMismatch,
                }),
            ),
            &json!({"seq": 3, "ts": "t", "body": {"kind": "artifact", "state": "refused", "build_id": "b1", "refusal": "hash-mismatch"}}),
        );
        pinned(
            &at(
                4,
                UiEventBody::Schedule(ScheduleNotice::Failed {
                    schedule_id: String::from("s1"),
                    detail: String::from("timeout"),
                }),
            ),
            &json!({"seq": 4, "ts": "t", "body": {"kind": "schedule", "outcome": "failed", "schedule_id": "s1", "detail": "timeout"}}),
        );
        pinned(
            &at(
                5,
                UiEventBody::Confirmation(ConfirmationRequest {
                    confirmation_id: String::from("k1"),
                    revision: 2,
                    chat_id: Some(String::from("main")),
                    summary: String::from("send the email"),
                    expires_at: None,
                    digest: String::from("ab12"),
                    fields: vec![
                        ConfirmationField {
                            label: String::from("To"),
                            value: String::from("pat@example.com"),
                            source: FieldSource::Broker,
                            code: false,
                        },
                        ConfirmationField {
                            label: String::from("Text"),
                            value: String::from("Hello"),
                            source: FieldSource::Agent,
                            code: false,
                        },
                    ],
                    grant_key: None,
                    scopes: vec![GrantScope::Once],
                    approve: None,
                    items: Vec::new(),
                }),
            ),
            &json!({"seq": 5, "ts": "t", "body": {"kind": "confirmation", "confirmation_id": "k1", "revision": 2, "chat_id": "main", "summary": "send the email", "expires_at": null, "digest": "ab12", "fields": [{"label": "To", "value": "pat@example.com", "source": "broker"}, {"label": "Text", "value": "Hello", "source": "agent"}], "grant_key": null, "scopes": ["once"]}}),
        );
        pinned(
            &at(
                6,
                UiEventBody::ConfirmationDecided {
                    confirmation_id: String::from("k1"),
                    revision: 2,
                    decision: Decision::Deny,
                },
            ),
            &json!({"seq": 6, "ts": "t", "body": {"kind": "confirmation_decided", "confirmation_id": "k1", "revision": 2, "decision": "deny"}}),
        );
    }

    /// A confirmation that stopped waiting without a decision, as the wire
    /// says it: which one, at which revision, and why.
    #[test]
    fn a_closed_confirmation_is_pinned() {
        let at = |seq, body| UiEvent {
            seq,
            ts: String::from("t"),
            body,
        };
        for (reason, said) in [
            (ConfirmationClosure::Expired, "expired"),
            (ConfirmationClosure::Withdrawn, "withdrawn"),
        ] {
            pinned(
                &at(
                    7,
                    UiEventBody::ConfirmationClosed {
                        confirmation_id: String::from("k1"),
                        revision: 2,
                        reason,
                    },
                ),
                &json!({"seq": 7, "ts": "t", "body": {"kind": "confirmation_closed", "confirmation_id": "k1", "revision": 2, "reason": said}}),
            );
        }
    }

    #[test]
    fn actions_and_their_results_are_pinned() {
        pinned(
            &UiRequest::Action {
                request_id: String::from("r1"),
                action: UiAction::Decide {
                    confirmation_id: String::from("k1"),
                    revision: 2,
                    digest: String::from("ab12"),
                    decision: Decision::Approve,
                    keep: None,
                },
            },
            &json!({"type": "action", "request_id": "r1", "action": {"action": "decide", "confirmation_id": "k1", "revision": 2, "digest": "ab12", "decision": "approve"}}),
        );
        pinned(
            &UiAction::Decide {
                confirmation_id: String::from("k1"),
                revision: 2,
                digest: String::from("ab12"),
                decision: Decision::ApproveSession,
                keep: None,
            },
            &json!({"action": "decide", "confirmation_id": "k1", "revision": 2, "digest": "ab12", "decision": "approve_session"}),
        );
        pinned(
            &UiAction::SendMessage {
                chat_id: String::from("main"),
                text: String::from("hello"),
                memory: None,
            },
            &json!({"action": "send_message", "chat_id": "main", "text": "hello"}),
        );
        pinned(
            &UiAction::NewConversation {
                chat_id: String::from("local"),
                idea: None,
                forget: false,
            },
            &json!({"action": "new_conversation", "chat_id": "local"}),
        );
        // v50: and what the owner wrote in the one that ends goes too.
        pinned(
            &UiAction::NewConversation {
                chat_id: String::from("local"),
                idea: None,
                forget: true,
            },
            &json!({"action": "new_conversation", "chat_id": "local", "forget": true}),
        );
        // v29: the idea it was started for, when the owner started one.
        pinned(
            &UiAction::NewConversation {
                chat_id: String::from("local"),
                idea: Some(String::from("0a1b")),
                forget: false,
            },
            &json!({"action": "new_conversation", "chat_id": "local", "idea": "0a1b"}),
        );
        pinned(
            &UiActionResult::ConversationStarted {
                chat_id: String::from("local"),
            },
            &json!({"result": "conversation_started", "chat_id": "local"}),
        );
        pinned(
            &UiAction::ManageSchedule {
                op: ScheduleOp::Cancel {
                    id: String::from("s1"),
                },
            },
            &json!({"action": "manage_schedule", "op": {"op": "cancel", "id": "s1"}}),
        );
        pinned(
            &UiResponse::ActionResult {
                request_id: String::from("r1"),
                result: UiActionResult::DecisionRejected {
                    confirmation_id: String::from("k1"),
                    reason: DecisionRejection::AlreadyDecided,
                },
            },
            &json!({"type": "action_result", "request_id": "r1", "result": {"result": "decision_rejected", "confirmation_id": "k1", "reason": "already_decided"}}),
        );
        pinned(
            &UiActionResult::Skill {
                outcome: SkillResult::UnknownSkill,
            },
            &json!({"result": "skill", "outcome": {"r": "unknown-skill"}}),
        );
        pinned(
            &UiActionResult::Refused {
                reason: ActionRefusal::NotConnected,
            },
            &json!({"result": "refused", "reason": "not_connected"}),
        );
    }

    /// A page of a folder's list, and a file of a folder begun, have their
    /// wire form (v8).
    #[test]
    fn a_folders_page_and_file_have_their_wire_form() {
        let file = LibraryFile {
            id: s("f1"),
            name: s("report.pdf"),
            bytes: 9,
            sha256: s("ab"),
            kept_at: s("2026-11-17T00:00:00Z"),
            conversation: 2,
            reply: Some(s("run-1")),
        };
        let shown = json!({"id": "f1", "name": "report.pdf", "bytes": 9, "sha256": "ab",
            "kept_at": "2026-11-17T00:00:00Z", "conversation": 2, "reply": "run-1"});
        let folder = LibraryFolder {
            id: s("d1"),
            name: s("site"),
            files: 2,
            bytes: 7,
            sha256: s("cd"),
            kept_at: s("2026-11-18T00:00:00Z"),
            conversation: 3,
            reply: None,
            left_out: crate::LeftOut {
                links: 1,
                mounts: 0,
                others: 0,
            },
        };
        let (result, expected) = (
            UiActionResult::Library {
                files: vec![file],
                folders: vec![folder],
                removed: vec![LibraryRemoved {
                    id: s("r1"),
                    name: s("old.txt"),
                    folder: false,
                    files: 1,
                    bytes: 4,
                    reply: s("run-1"),
                }],
                standing: LibraryStanding {
                    files: 2,
                    file_limit: 64,
                    bytes: 16,
                    byte_limit: 268_435_456,
                    given: 1,
                    given_limit: 16,
                    off: false,
                    files_in_all: 3,
                    files_in_all_limit: 4096,
                    read: 16,
                    read_limit: 134_217_728,
                    conversation: 3,
                },
            },
            json!({"result": "library", "files": [shown], "folders": [{"id": "d1",
                    "name": "site", "files": 2, "bytes": 7, "sha256": "cd",
                    "kept_at": "2026-11-18T00:00:00Z", "conversation": 3,
                    "left_out": {"links": 1, "mounts": 0, "others": 0}}],
                    "removed": [{"id": "r1", "name": "old.txt", "folder": false, "files": 1,
                    "bytes": 4, "reply": "run-1"}],
                    "standing": {"files": 2, "file_limit": 64, "bytes": 16,
                    "byte_limit": 268_435_456, "given": 1, "given_limit": 16, "off": false,
                    "files_in_all": 3, "files_in_all_limit": 4096, "read": 16,
                    "read_limit": 134_217_728, "conversation": 3}}),
        );
        pinned(&result, &expected);
        pinned(
            &UiActionResult::Folder {
                id: s("d1"),
                from: 0,
                total: 2,
                entries: vec![FolderEntry {
                    path: s("css/a.css"),
                    bytes: 4,
                    sha256: s("ef"),
                }],
            },
            &json!({"result": "folder", "id": "d1", "from": 0, "total": 2,
                "entries": [{"path": "css/a.css", "bytes": 4, "sha256": "ef"}]}),
        );
        pinned(
            &UiActionResult::FolderFileOutBegun {
                download_id: s("out-2"),
                id: s("d1"),
                file: 1,
                path: s("css/a.css"),
                bytes: 4,
                sha256: s("ef"),
                parts: 1,
            },
            &json!({"result": "folder_file_out_begun", "download_id": "out-2", "id": "d1",
                "file": 1, "path": "css/a.css", "bytes": 4, "sha256": "ef", "parts": 1}),
        );
    }

    /// A folder offered says the folder, as the list does (v8).
    #[test]
    fn a_folder_offered_has_its_wire_form() {
        let folder = LibraryFolder {
            id: s("d1"),
            name: s("site"),
            files: 2,
            bytes: 7,
            sha256: s("cd"),
            kept_at: s("2026-11-18T00:00:00Z"),
            conversation: 3,
            reply: None,
            left_out: crate::LeftOut {
                links: 1,
                mounts: 0,
                others: 0,
            },
        };
        pinned(
            &UiEventBody::FolderOffered(FolderOffered {
                chat_id: s("local"),
                message_id: s("file-3"),
                folder,
            }),
            &json!({"kind": "folder_offered", "chat_id": "local", "message_id": "file-3",
                "folder": {"id": "d1", "name": "site", "files": 2, "bytes": 7, "sha256": "cd",
                "kept_at": "2026-11-18T00:00:00Z", "conversation": 3,
                "left_out": {"links": 1, "mounts": 0, "others": 0}}}),
        );
    }

    /// A page of a folder's list of the longest paths, and a Library of
    /// the most folders said at their longest, each fit one frame (v8).
    #[test]
    fn the_largest_folder_page_and_library_fit_one_frame() {
        let entry = FolderEntry {
            path: "p".repeat(1024),
            bytes: u64::MAX,
            sha256: "f".repeat(64),
        };
        let page = UiResponse::ActionResult {
            request_id: s("request-1"),
            result: UiActionResult::Folder {
                id: "f".repeat(64),
                from: u32::MAX,
                total: u32::MAX,
                entries: vec![entry; usize::try_from(FOLDER_PAGE).unwrap()],
            },
        };
        assert!(crate::fits_one_frame(&page));
        let folder = LibraryFolder {
            id: "f".repeat(64),
            name: "n".repeat(64),
            files: u32::MAX,
            bytes: u64::MAX,
            sha256: "f".repeat(64),
            // A time the index can hold that JSON says twice as long.
            kept_at: "\"".repeat(40),
            conversation: (1 << 53) - 1,
            reply: Some(format!("run-{}", "f".repeat(24))),
            left_out: crate::LeftOut {
                links: u32::MAX,
                mounts: u32::MAX,
                others: u32::MAX,
            },
        };
        let standing = LibraryStanding {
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
            conversation: (1 << 53) - 1,
        };
        let library = UiResponse::ActionResult {
            request_id: s("request-1"),
            result: UiActionResult::Library {
                files: Vec::new(),
                folders: vec![folder; 64],
                removed: Vec::new(),
                standing,
            },
        };
        assert!(crate::fits_one_frame(&library));
    }

    fn s(text: &str) -> String {
        String::from(text)
    }

    fn png() -> InlineImage {
        InlineImage {
            media_type: ImageType::Png,
            base64: s("iVBORw0KGgo="),
        }
    }

    #[test]
    fn surface_events_are_pinned() {
        pinned(
            &UiEventBody::AgentStatus {
                state: AgentState::AwaitingApproval,
                detail: s("Post the summary?"),
                chat_id: None,
                waits_for: None,
            },
            &json!({"kind": "agent_status", "state": "awaiting_approval", "detail": "Post the summary?"}),
        );
        let revision = ArtifactRevision {
            revision: 2,
            build_id: s("b2"),
            created_at: s("2026-10-07T09:00:00Z"),
            bytes: 120,
            attribution: None,
        };
        pinned(
            &UiEventBody::ArtifactListed(UiArtifact {
                artifact_id: s("a1"),
                title: s("Notes"),
                format: FileFormat::Markdown,
                revisions: vec![revision],
                shared_revision: Some(1),
            }),
            &json!({"kind": "artifact_listed", "artifact_id": "a1", "title": "Notes", "format": "markdown", "shared_revision": 1,
                "revisions": [{"revision": 2, "build_id": "b2", "created_at": "2026-10-07T09:00:00Z", "bytes": 120, "attribution": null}]}),
        );
        pinned(
            &UiEventBody::Attachment {
                chat_id: s("main"),
                message_id: s("m1"),
                author: ChatAuthor::Agent,
                artifact_id: s("a1"),
                revision: 2,
                text: s("Here it is."),
            },
            &json!({"kind": "attachment", "chat_id": "main", "message_id": "m1", "author": "agent", "artifact_id": "a1", "revision": 2, "text": "Here it is."}),
        );
        pinned(
            &UiEventBody::BrowserSession(BrowserSession {
                session_id: s("w1"),
                chat_id: Some(s("main")),
                title: s("Find a tote"),
                site: s("shop.example"),
                state: BrowserState::Running,
                step: s("Searching"),
                last_confirmed: s("Home page"),
            }),
            &json!({"kind": "browser_session", "session_id": "w1", "chat_id": "main", "title": "Find a tote", "site": "shop.example", "state": "running", "step": "Searching", "last_confirmed": "Home page"}),
        );
        pinned(
            &UiEventBody::BrowserFrame(BrowserFrame {
                session_id: s("w1"),
                sequence: 7,
                captured_at: s("2026-10-07T09:00:01Z"),
                title: s("Results"),
                image: Some(png()),
            }),
            &json!({"kind": "browser_frame", "session_id": "w1", "sequence": 7, "captured_at": "2026-10-07T09:00:01Z", "title": "Results", "image": {"media_type": "png", "base64": "iVBORw0KGgo="}}),
        );
        pinned(
            &UiEventBody::BrowserAction(BrowserAction {
                session_id: s("w1"),
                by: Actor::User,
                narration: s("Opened the second result"),
            }),
            &json!({"kind": "browser_action", "session_id": "w1", "by": "user", "narration": "Opened the second result"}),
        );
        pinned(
            &UiEventBody::BrowserControl {
                session_id: s("w1"),
                handoff: Handoff::Resumed,
                frame_sequence: 9,
            },
            &json!({"kind": "browser_control", "session_id": "w1", "handoff": "resumed", "frame_sequence": 9}),
        );
        pinned(
            &UiEventBody::BrowserCode {
                session_id: s("w1"),
                request_id: s("code-1"),
                origin: s("https://a.example"),
                state: CodeState::Asked,
            },
            &json!({"kind": "browser_code", "session_id": "w1", "request_id": "code-1", "origin": "https://a.example", "state": "asked"}),
        );
    }

    #[test]
    fn surface_actions_are_pinned() {
        let actions = [
            (
                UiAction::OpenArtifact {
                    artifact_id: s("a1"),
                    revision: 2,
                },
                json!({"action": "open_artifact", "artifact_id": "a1", "revision": 2}),
            ),
            (
                UiAction::ShareArtifact {
                    artifact_id: s("a1"),
                    revision: 2,
                },
                json!({"action": "share_artifact", "artifact_id": "a1", "revision": 2}),
            ),
            (
                UiAction::AttachArtifact {
                    chat_id: s("main"),
                    artifact_id: s("a1"),
                    revision: 2,
                },
                json!({"action": "attach_artifact", "chat_id": "main", "artifact_id": "a1", "revision": 2}),
            ),
            (
                UiAction::SaveFile {
                    chat_id: None,
                    name: s("photo.png"),
                    format: FileFormat::Image,
                    content: FileContent::Image(png()),
                },
                json!({"action": "save_file", "chat_id": null, "name": "photo.png", "format": "image", "content": {"type": "image", "media_type": "png", "base64": "iVBORw0KGgo="}}),
            ),
            (
                UiAction::TakeControl {
                    session_id: s("w1"),
                },
                json!({"action": "take_control", "session_id": "w1"}),
            ),
            (
                UiAction::ReturnControl {
                    session_id: s("w1"),
                    frame_sequence: 8,
                },
                json!({"action": "return_control", "session_id": "w1", "frame_sequence": 8}),
            ),
            (
                UiAction::StopBrowser {
                    session_id: s("w1"),
                },
                json!({"action": "stop_browser", "session_id": "w1"}),
            ),
            (
                UiAction::StopRun {
                    chat_id: s("local"),
                },
                json!({"action": "stop_run", "chat_id": "local"}),
            ),
            (
                UiAction::KeepGoing {
                    chat_id: s("local"),
                },
                json!({"action": "keep_going", "chat_id": "local"}),
            ),
            (
                UiAction::KeepSignedIn {
                    session_id: s("w1"),
                },
                json!({"action": "keep_signed_in", "session_id": "w1"}),
            ),
            (
                UiAction::ManageProfiles {
                    op: ProfileOp::SignOut {
                        profile_id: s("profile-1"),
                    },
                },
                json!({"action": "manage_profiles", "op": {"op": "sign_out", "profile_id": "profile-1"}}),
            ),
            (
                UiAction::BrowserInput {
                    session_id: s("w1"),
                    input: crate::browser::OwnerInput::Click { x: 4, y: 5 },
                },
                json!({"action": "browser_input", "session_id": "w1", "input": {"input": "click", "x": 4, "y": 5}}),
            ),
        ];
        for (action, expected) in &actions {
            pinned(action, expected);
        }
    }

    #[test]
    fn surface_results_are_pinned() {
        let results = [
            (
                UiActionResult::ArtifactOpened {
                    artifact_id: s("a1"),
                    revision: 2,
                    body: ArtifactBody::Text {
                        text: s("<script>x</script>"),
                    },
                },
                json!({"result": "artifact_opened", "artifact_id": "a1", "revision": 2, "body": {"type": "text", "text": "<script>x</script>"}}),
            ),
            (
                UiActionResult::ArtifactShared {
                    artifact_id: s("a1"),
                    revision: 2,
                },
                json!({"result": "artifact_shared", "artifact_id": "a1", "revision": 2}),
            ),
            (
                UiActionResult::ShareRefused {
                    artifact_id: s("a1"),
                    reason: DeliveryRefusal::Blocked,
                },
                json!({"result": "share_refused", "artifact_id": "a1", "reason": "blocked"}),
            ),
            (
                UiActionResult::ArtifactSaved {
                    artifact_id: s("a2"),
                    revision: 1,
                },
                json!({"result": "artifact_saved", "artifact_id": "a2", "revision": 1}),
            ),
            (
                UiActionResult::FileRefused {
                    reason: FileRefusal::TooLarge { limit: 1024 },
                },
                json!({"result": "file_refused", "reason": {"refusal": "too_large", "limit": 1024}}),
            ),
            (
                UiActionResult::ArtifactRefused {
                    artifact_id: s("a9"),
                    reason: ArtifactRefusal::UnknownArtifact,
                },
                json!({"result": "artifact_refused", "artifact_id": "a9", "reason": "unknown_artifact"}),
            ),
            (
                UiActionResult::ControlAccepted {
                    session_id: s("w1"),
                    handoff: Handoff::Takeover,
                },
                json!({"result": "control_accepted", "session_id": "w1", "handoff": "takeover"}),
            ),
            (
                UiActionResult::ControlRefused {
                    session_id: s("w1"),
                    reason: ControlRefusal::StaleFrame,
                },
                json!({"result": "control_refused", "session_id": "w1", "reason": "stale_frame"}),
            ),
            (
                UiActionResult::BrowserStopped {
                    session_id: s("w1"),
                },
                json!({"result": "browser_stopped", "session_id": "w1"}),
            ),
            (
                UiActionResult::RunStopped {
                    chat_id: s("local"),
                },
                json!({"result": "run_stopped", "chat_id": "local"}),
            ),
            (
                UiActionResult::NothingToStop {
                    chat_id: s("local"),
                },
                json!({"result": "nothing_to_stop", "chat_id": "local"}),
            ),
            (
                UiActionResult::NothingToContinue {
                    chat_id: s("local"),
                },
                json!({"result": "nothing_to_continue", "chat_id": "local"}),
            ),
            (
                UiActionResult::InputDone {
                    session_id: s("w1"),
                },
                json!({"result": "input_done", "session_id": "w1"}),
            ),
            (
                UiActionResult::InputFailed {
                    session_id: s("w1"),
                    failure: crate::browser::BrowserFailure::NotPossible,
                },
                json!({"result": "input_failed", "session_id": "w1", "failure": "not_possible"}),
            ),
        ];
        for (result, expected) in &results {
            pinned(result, expected);
        }
    }

    #[test]
    fn profile_results_are_pinned() {
        let results = [
            (
                UiActionResult::SignedInKept {
                    session_id: s("w1"),
                    profile: SignedInProfile {
                        profile_id: s("profile-1"),
                        sites: vec![s("a.example:443")],
                        signed_in: true,
                        created_at: s("2026-10-22T00:00:00Z"),
                        last_used: s("2026-10-22T00:00:00Z"),
                    },
                },
                json!({"result": "signed_in_kept", "session_id": "w1", "profile": {
                    "profile_id": "profile-1", "sites": ["a.example:443"], "signed_in": true,
                    "created_at": "2026-10-22T00:00:00Z", "last_used": "2026-10-22T00:00:00Z"
                }}),
            ),
            (
                UiActionResult::Profiles {
                    outcome: ProfileResult::Listed {
                        profiles: Vec::new(),
                    },
                },
                json!({"result": "profiles", "outcome": {"result": "listed", "profiles": []}}),
            ),
            (
                UiActionResult::Profiles {
                    outcome: ProfileResult::NotFound,
                },
                json!({"result": "profiles", "outcome": {"result": "not_found"}}),
            ),
        ];
        for (result, expected) in &results {
            pinned(result, expected);
        }
    }

    /// What's asked of a call, and its answers, travel as the wire says (v50).
    #[test]
    fn a_call_is_asked_and_answered_as_the_wire_says() {
        let id = || s("call-1");
        for (action, expected) in [
            (
                UiAction::StartCall {
                    chat_id: s("main"),
                    voice: None,
                },
                json!({"action": "start_call", "chat_id": "main"}),
            ),
            (
                UiAction::StartCall {
                    chat_id: s("main"),
                    voice: Some(s("harper")),
                },
                json!({"action": "start_call", "chat_id": "main", "voice": "harper"}),
            ),
            (
                UiAction::CallSound {
                    call_id: id(),
                    seq: 2,
                    data: s("AAA="),
                },
                json!({"action": "call_sound", "call_id": "call-1", "seq": 2, "data": "AAA="}),
            ),
            (
                UiAction::StopSpeaking { call_id: id() },
                json!({"action": "stop_speaking", "call_id": "call-1"}),
            ),
            (
                UiAction::EndCall { call_id: id() },
                json!({"action": "end_call", "call_id": "call-1"}),
            ),
        ] {
            pinned(&action, &expected);
        }
        for (result, expected) in [
            (
                UiActionResult::CallStarted { call_id: id() },
                json!({"result": "call_started", "call_id": "call-1"}),
            ),
            (
                UiActionResult::CallTaken { call_id: id() },
                json!({"result": "call_taken", "call_id": "call-1"}),
            ),
        ] {
            pinned(&result, &expected);
        }
        for (reason, word) in [
            (CallRefusal::NoVoice, "no_voice"),
            (CallRefusal::UnknownVoice, "unknown_voice"),
            (CallRefusal::NoRoom, "no_room"),
            (CallRefusal::Busy, "busy"),
            (CallRefusal::Failed, "failed"),
            (CallRefusal::Paused, "paused"),
            (CallRefusal::UnknownCall, "unknown_call"),
            (CallRefusal::OutOfStep, "out_of_step"),
        ] {
            pinned(
                &UiActionResult::CallRefused { reason },
                &json!({"result": "call_refused", "reason": word}),
            );
        }
    }

    /// The news of a call travels as the wire says (v50), and is no event.
    #[test]
    fn a_calls_news_travels_as_the_wire_says() {
        let over = |why| CallUpdate::State {
            now: CallState::Over { why },
        };
        let state = |now| CallUpdate::State { now };
        let heard = |became| CallUpdate::Heard {
            words: s("hello"),
            became,
        };
        for (update, expected) in [
            (
                state(CallState::GettingReady),
                json!({"told": "state", "now": {"state": "getting_ready"}}),
            ),
            (
                state(CallState::Listening),
                json!({"told": "state", "now": {"state": "listening"}}),
            ),
            (
                state(CallState::Working),
                json!({"told": "state", "now": {"state": "working"}}),
            ),
            (
                state(CallState::Speaking),
                json!({"told": "state", "now": {"state": "speaking"}}),
            ),
            (
                over(CallOver::Ended),
                json!({"told": "state", "now": {"state": "over", "why": "ended"}}),
            ),
            (
                over(CallOver::ListenerStopped),
                json!({"told": "state", "now": {"state": "over", "why": "listener_stopped"}}),
            ),
            (
                over(CallOver::SpeakerStopped),
                json!({"told": "state", "now": {"state": "over", "why": "speaker_stopped"}}),
            ),
            (
                over(CallOver::TooFarBehind),
                json!({"told": "state", "now": {"state": "over", "why": "too_far_behind"}}),
            ),
            (
                over(CallOver::Paused),
                json!({"told": "state", "now": {"state": "over", "why": "paused"}}),
            ),
            (
                heard(HeardWords::Sent),
                json!({"told": "heard", "words": "hello", "became": "sent"}),
            ),
            (
                heard(HeardWords::SpokenOver),
                json!({"told": "heard", "words": "hello", "became": "spoken_over"}),
            ),
            (
                heard(HeardWords::NotTaken),
                json!({"told": "heard", "words": "hello", "became": "not_taken"}),
            ),
            (
                CallUpdate::Speech {
                    seq: 3,
                    data: s("AAA="),
                },
                json!({"told": "speech", "seq": 3, "data": "AAA="}),
            ),
            (CallUpdate::Hush, json!({"told": "hush"})),
        ] {
            let frame = UiResponse::Call {
                call_id: s("call-1"),
                update,
            };
            pinned(
                &frame,
                &json!({"type": "call", "call_id": "call-1", "update": expected}),
            );
        }
    }

    /// A message says it was spoken only when it was (v50), and one from
    /// before says nothing of it.
    #[test]
    fn a_message_says_it_was_spoken_only_when_it_was() {
        let typed = json!({"chat_id": "main", "message_id": "m-1", "author": "user", "text": "hi"});
        let mut message: ChatMessage = serde_json::from_value(typed.clone()).unwrap();
        assert!(!message.spoken);
        pinned(&message, &typed);
        message.spoken = true;
        pinned(
            &message,
            &json!({"chat_id": "main", "message_id": "m-1", "author": "user", "text": "hi", "spoken": true}),
        );
    }

    /// The largest piece of sound fits one frame, either way (v50).
    #[test]
    fn a_calls_sound_fits_a_frame() {
        let bytes = usize::try_from(CALL_SOUND_BYTES).unwrap();
        let data = "A".repeat(bytes.div_ceil(3) * 4);
        let up = UiRequest::Action {
            request_id: "r".repeat(64),
            action: UiAction::CallSound {
                call_id: "c".repeat(64),
                seq: u32::MAX,
                data: data.clone(),
            },
        };
        let down = UiResponse::Call {
            call_id: "c".repeat(64),
            update: CallUpdate::Speech {
                seq: u32::MAX,
                data,
            },
        };
        for frame in [
            serde_json::to_vec(&up).unwrap(),
            serde_json::to_vec(&down).unwrap(),
        ] {
            assert!(frame.len() < 65_536, "{}", frame.len());
        }
    }

    /// A file in travels as its wire says (v5): its parts as base64, its
    /// owner's name as text, and every refusal by a fixed word.
    #[test]
    fn a_file_in_and_the_inbox_travel_as_the_wire_says() {
        for (action, expected) in [
            (
                UiAction::BeginFileIn {
                    chat_id: s("main"),
                    name: s("notes.txt"),
                    bytes: 3,
                },
                json!({"action": "begin_file_in", "chat_id": "main", "name": "notes.txt", "bytes": 3}),
            ),
            (
                UiAction::FileInPart {
                    upload_id: s("file-1"),
                    seq: 0,
                    data: s("YWJj"),
                },
                json!({"action": "file_in_part", "upload_id": "file-1", "seq": 0, "data": "YWJj"}),
            ),
            (
                UiAction::EndFileIn {
                    upload_id: s("file-1"),
                },
                json!({"action": "end_file_in", "upload_id": "file-1"}),
            ),
            (
                UiAction::AnswerFile {
                    upload_id: s("file-1"),
                    give: false,
                },
                json!({"action": "answer_file", "upload_id": "file-1", "give": false}),
            ),
            (UiAction::ListInbox {}, json!({"action": "list_inbox"})),
            (UiAction::ListWaiting {}, json!({"action": "list_waiting"})),
            (
                UiAction::RemoveInboxFile {
                    name: s("0001-notes.txt"),
                },
                json!({"action": "remove_inbox_file", "name": "0001-notes.txt"}),
            ),
        ] {
            pinned(&action, &expected);
        }
    }

    /// A file in is answered as the wire says (v5).
    #[test]
    fn a_file_in_is_answered_as_the_wire_says() {
        let file = FileIn {
            chat_id: s("main"),
            message_id: s("file-1"),
            name: s("notes.txt"),
            placed_as: s("0001-notes.txt"),
            bytes: 3,
            holds_secret: false,
        };
        let shown = json!({"chat_id": "main", "message_id": "file-1", "name": "notes.txt", "placed_as": "0001-notes.txt", "bytes": 3, "holds_secret": false});
        for (result, expected) in [
            (
                UiActionResult::FileInBegun {
                    upload_id: s("file-1"),
                    part_bytes: FILE_IN_PART_BYTES,
                },
                json!({"result": "file_in_begun", "upload_id": "file-1", "part_bytes": 32768}),
            ),
            (
                UiActionResult::FileInPartTaken {
                    upload_id: s("file-1"),
                    seq: 4,
                },
                json!({"result": "file_in_part_taken", "upload_id": "file-1", "seq": 4}),
            ),
            (
                UiActionResult::FileInPlaced {
                    upload_id: s("file-1"),
                    file: file.clone(),
                },
                json!({"result": "file_in_placed", "upload_id": "file-1", "file": shown}),
            ),
            (
                UiActionResult::FileInRefused {
                    reason: FileInRefusal::TooLarge {
                        limit: FILE_IN_BYTES,
                    },
                },
                json!({"result": "file_in_refused", "reason": {"refusal": "too_large", "limit": 8_388_608}}),
            ),
            (
                UiActionResult::FileInRefused {
                    reason: FileInRefusal::Refused { said: s("full") },
                },
                json!({"result": "file_in_refused", "reason": {"refusal": "refused", "said": "full"}}),
            ),
            (
                UiActionResult::FileAnswered {
                    upload_id: s("file-1"),
                    give: true,
                },
                json!({"result": "file_answered", "upload_id": "file-1", "give": true}),
            ),
            (
                UiActionResult::FileInRefused {
                    reason: FileInRefusal::Unknown,
                },
                json!({"result": "file_in_refused", "reason": {"refusal": "unknown"}}),
            ),
            (
                UiActionResult::Inbox {
                    files: vec![InboxFile {
                        name: s("0001-notes.txt"),
                        bytes: 3,
                    }],
                },
                json!({"result": "inbox", "files": [{"name": "0001-notes.txt", "bytes": 3}]}),
            ),
            (
                UiActionResult::InboxFileRemoved {
                    name: s("0001-notes.txt"),
                },
                json!({"result": "inbox_file_removed", "name": "0001-notes.txt"}),
            ),
        ] {
            pinned(&result, &expected);
        }
        pinned(
            &UiEventBody::FileIn(file),
            &json!({"kind": "file_in", "chat_id": "main", "message_id": "file-1", "name": "notes.txt",
                "placed_as": "0001-notes.txt", "bytes": 3, "holds_secret": false}),
        );
        // A part's bytes fit one frame as base64, with room for the rest.
        let part = usize::try_from(FILE_IN_PART_BYTES).unwrap();
        assert!(part.div_ceil(3) * 4 + 1024 < crate::framing::MAX_FRAME_BYTES);
    }

    /// A file that waits for the owner's yes is said to wait, by words that a
    /// client of a file that's in can't take for one (v50, #1525): another
    /// answer, another event, a list of its own, and no name in an inbox.
    #[test]
    fn a_file_that_waits_is_never_told_as_one_that_is_in() {
        let file = WaitingFile {
            upload_id: s("file-1"),
            name: s("key.txt"),
            bytes: 3,
            since: 5,
        };
        let shown = json!({"upload_id": "file-1", "name": "key.txt", "bytes": 3, "since": 5});
        let waits = UiActionResult::FileInWaits { file: file.clone() };
        pinned(&waits, &json!({"result": "file_in_waits", "file": shown}));
        let listed = UiActionResult::WaitingFiles {
            files: vec![file],
            unread: 2,
        };
        pinned(
            &listed,
            &json!({"result": "waiting_files", "files": [shown], "unread": 2}),
        );
        pinned(
            &UiActionResult::WaitingFiles {
                files: Vec::new(),
                unread: 0,
            },
            &json!({"result": "waiting_files", "files": []}),
        );
        for (state, word) in [
            (FileHeldState::Waits, "waits"),
            (FileHeldState::LetGo, "let_go"),
            (FileHeldState::Unconfirmed, "unconfirmed"),
        ] {
            let held = UiEventBody::FileHeld(FileHeld {
                chat_id: s("local"),
                message_id: s("file-1"),
                name: s("key.txt"),
                bytes: 3,
                since: 5,
                state,
            });
            let wire = json!({"kind": "file_held", "chat_id": "local", "message_id": "file-1", "name": "key.txt", "bytes": 3, "since": 5, "state": word});
            pinned(&held, &wire);
            assert!(serde_json::from_value::<FileIn>(wire).is_err());
        }
    }

    #[test]
    fn a_code_travels_as_a_string_and_never_shows() {
        let give = UiAction::GiveCode {
            session_id: s("w1"),
            request_id: s("code-1"),
            code: Concealed::new(s("481516")),
        };
        pinned(
            &give,
            &json!({"action": "give_code", "session_id": "w1", "request_id": "code-1", "code": "481516"}),
        );
        let shown = format!("{give:?}");
        assert!(!shown.contains("481516"), "{shown}");
        pinned(
            &UiAction::DeclineCode {
                session_id: s("w1"),
                request_id: s("code-1"),
            },
            &json!({"action": "decline_code", "session_id": "w1", "request_id": "code-1"}),
        );
        for (result, expected) in [
            (
                UiActionResult::CodeTaken {
                    session_id: s("w1"),
                },
                json!({"result": "code_taken", "session_id": "w1"}),
            ),
            (
                UiActionResult::CodeDeclined {
                    session_id: s("w1"),
                },
                json!({"result": "code_declined", "session_id": "w1"}),
            ),
            (
                UiActionResult::CodeRefused {
                    session_id: s("w1"),
                    reason: CodeRefusal::NoRequest,
                },
                json!({"result": "code_refused", "session_id": "w1", "reason": "no_request"}),
            ),
        ] {
            pinned(&result, &expected);
        }
    }

    #[test]
    fn a_sign_in_travels_as_strings_and_its_secrets_never_show() {
        let store = UiAction::ManageSignIns {
            op: SignInOp::Store {
                profile_id: s("profile-1"),
                origin: s("https://a.example"),
                label: s("Work"),
                username: Concealed::new(s("ada@a.example")),
                password: Concealed::new(s("hunter2-secret")),
            },
        };
        pinned(
            &store,
            &json!({"action": "manage_sign_ins", "op": {"op": "store", "profile_id": "profile-1",
                "origin": "https://a.example", "label": "Work", "username": "ada@a.example",
                "password": "hunter2-secret"}}),
        );
        let shown = format!("{store:?}");
        assert!(
            !shown.contains("hunter2") && !shown.contains("ada@"),
            "{shown}"
        );
        assert!(shown.contains("Concealed(..)"), "{shown}");
        assert_eq!(Concealed::new(s("x")).expose(), "x");
        assert_eq!(
            Concealed::from_bytes(b"pw \"q\"".to_vec()).map(|secret| secret.expose().to_owned()),
            Some(s("pw \"q\""))
        );
        assert!(
            Concealed::from_bytes(b"pw \xff".to_vec()).is_none(),
            "a secret that isn't text"
        );
        let credential = SiteSignIn {
            sign_in_id: s("cred-1"),
            profile_id: s("profile-1"),
            origin: s("https://a.example"),
            label: s("Work"),
            created_at: s("2026-10-22T00:00:00Z"),
        };
        let results = [
            (
                UiActionResult::SignIns {
                    outcome: SignInResult::Stored {
                        sign_in: credential,
                    },
                },
                json!({"result": "sign_ins", "outcome": {"result": "stored", "sign_in": {
                    "sign_in_id": "cred-1", "profile_id": "profile-1", "origin": "https://a.example",
                    "label": "Work", "created_at": "2026-10-22T00:00:00Z"
                }}}),
            ),
            (
                UiActionResult::SignIns {
                    outcome: SignInResult::Refused {
                        reason: SignInRefusal::NotTheProfiles,
                    },
                },
                json!({"result": "sign_ins", "outcome": {"result": "refused", "reason": "not_the_profiles"}}),
            ),
        ];
        for (result, expected) in &results {
            pinned(result, expected);
        }
        pinned(
            &UiAction::ManageSignIns {
                op: SignInOp::Delete {
                    sign_in_id: s("cred-1"),
                },
            },
            &json!({"action": "manage_sign_ins", "op": {"op": "delete", "sign_in_id": "cred-1"}}),
        );
    }

    #[test]
    fn suggestions_are_managed_by_id_and_read_as_the_agents_words() {
        pinned(
            &UiAction::ManageSuggestions {
                op: SuggestionOp::Start { id: s("idea-1") },
            },
            &json!({"action": "manage_suggestions", "op": {"op": "start", "id": "idea-1"}}),
        );
        pinned(
            &UiAction::ManageSuggestions {
                op: SuggestionOp::List,
            },
            &json!({"action": "manage_suggestions", "op": {"op": "list"}}),
        );
        pinned(
            &UiActionResult::Suggestions {
                outcome: SuggestionResult::Listed {
                    suggestions: vec![Suggestion {
                        suggestion_id: s("idea-1"),
                        title: s("A morning run plan"),
                        summary: s("A week of short runs."),
                        why: s("You set a goal to run 5k."),
                        area: crate::messages::SuggestionArea::Health,
                        suggested_at: s("2026-11-04T08:30:00Z"),
                        state: SuggestionState::Suggested,
                        needs: Vec::new(),
                        source: None,
                        run: String::new(),
                        run_said: None,
                        answered_in: None,
                    }],
                },
            },
            &json!({"result": "suggestions", "outcome": {"result": "listed", "suggestions": [{
                "suggestion_id": "idea-1",
                "title": "A morning run plan",
                "summary": "A week of short runs.",
                "why": "You set a goal to run 5k.",
                "area": "health",
                "suggested_at": "2026-11-04T08:30:00Z",
                "state": "suggested"
            }]}}),
        );
        for (outcome, tag) in [
            (SuggestionResult::NotFound, "not_found"),
            (SuggestionResult::Off, "off"),
            (SuggestionResult::Failed, "failed"),
        ] {
            let wire = serde_json::to_value(UiActionResult::Suggestions { outcome }).unwrap();
            assert_eq!(wire.pointer("/outcome/result"), Some(&json!(tag)), "{wire}");
        }
        assert_eq!(IDEAS_PAGE, "ideas");
    }

    #[test]
    fn the_feed_is_read_as_kept_posts() {
        pinned(&UiAction::ReadFeed {}, &json!({"action": "read_feed"}));
        pinned(
            &UiActionResult::Feed {
                posts: vec![FeedPost {
                    post_id: s("post-1"),
                    written_at: s("2026-11-04T08:30:00Z"),
                    text: s("Your morning\nTwo goals moved."),
                }],
            },
            &json!({"result": "feed", "posts": [{
                "post_id": "post-1",
                "written_at": "2026-11-04T08:30:00Z",
                "text": "Your morning\nTwo goals moved."
            }]}),
        );
        assert_eq!(FEED_PAGE, "feed");
    }

    #[test]
    fn a_report_from_before_spend_limits_spent_nothing_and_has_none() {
        let before = serde_json::from_value::<UsageReport>(json!({
            "counted": true,
            "days": [],
            "models": [],
            "limits": {"daily_tokens": 9},
            "spent": {"today": 10, "month": 10, "month_of": "2026-11"},
        }))
        .map(|report| {
            (
                report.limits,
                report.spent.cost_today_micro_usd,
                report.spent.cost_month_micro_usd,
            )
        });
        assert_eq!(
            before.ok(),
            Some((
                UsageLimits {
                    daily_tokens: Some(9),
                    ..UsageLimits::default()
                },
                0,
                0
            ))
        );
    }

    #[test]
    fn a_usage_report_says_what_couldnt_be_read() {
        // Limits, or a count, that couldn't be read are said (#1022). A
        // report that read them says nothing of it (the next test pins
        // one), and one from before it was said reads as read.
        pinned(
            &UsageReport {
                counted: true,
                days: Vec::new(),
                models: Vec::new(),
                limits: UsageLimits::default(),
                spent: UsageSpent::default(),
                prices_of: s("2026-12-04"),
                limits_unread: true,
                spent_unread: true,
            },
            &json!({"counted": true, "days": [], "models": [], "limits": {},
                "spent": {"today": 0, "month": 0, "month_of": "", "cost_today_micro_usd": 0, "cost_month_micro_usd": 0},
                "prices_of": "2026-12-04", "limits_unread": true, "spent_unread": true}),
        );
        let older = serde_json::from_value::<UsageReport>(json!({
            "counted": true, "days": [], "models": [], "limits": {},
            "spent": {"today": 0, "month": 0, "month_of": ""},
        }))
        .map(|report| (report.limits_unread, report.spent_unread));
        assert_eq!(older.ok(), Some((false, false)));
    }

    #[test]
    fn usage_is_read_as_counted_days_and_models() {
        pinned(&UiAction::ReadUsage {}, &json!({"action": "read_usage"}));
        let day = |date: &str, calls| UsageDay {
            date: s(date),
            calls,
            input_tokens: 1200,
            output_tokens: 300,
            unreported: 1,
            cached_tokens: 900,
            cost_micro_usd: 4_250,
        };
        pinned(
            &UiActionResult::Usage {
                usage: UsageReport {
                    counted: true,
                    days: vec![day("2026-11-03", 4), day("2026-11-02", 0)],
                    models: vec![UsageModel {
                        model: s("qwen3.5:9b"),
                        calls: 4,
                        input_tokens: 2400,
                        output_tokens: 600,
                        cached_tokens: 1800,
                        cost_micro_usd: 8_500,
                        unlisted: true,
                    }],
                    limits: UsageLimits {
                        daily_tokens: Some(500_000),
                        monthly_spend_micro_usd: Some(100_000_000),
                        ..UsageLimits::default()
                    },
                    spent: UsageSpent {
                        today: 1500,
                        month: 9000,
                        month_of: s("2026-11"),
                        cost_today_micro_usd: 4_250,
                        cost_month_micro_usd: 25_000,
                    },
                    prices_of: s("2026-12-04"),
                    limits_unread: false,
                    spent_unread: false,
                },
            },
            &json!({"result": "usage", "usage": {
                "counted": true,
                "days": [
                    {"date": "2026-11-03", "calls": 4, "input_tokens": 1200, "output_tokens": 300, "unreported": 1, "cached_tokens": 900, "cost_micro_usd": 4_250},
                    {"date": "2026-11-02", "calls": 0, "input_tokens": 1200, "output_tokens": 300, "unreported": 1, "cached_tokens": 900, "cost_micro_usd": 4_250},
                ],
                "models": [{"model": "qwen3.5:9b", "calls": 4, "input_tokens": 2400, "output_tokens": 600, "cached_tokens": 1800, "cost_micro_usd": 8_500, "unlisted": true}],
                "limits": {"daily_tokens": 500_000, "monthly_spend_micro_usd": 100_000_000},
                "spent": {"today": 1500, "month": 9000, "month_of": "2026-11", "cost_today_micro_usd": 4_250, "cost_month_micro_usd": 25_000},
                "prices_of": "2026-12-04",
            }}),
        );
        // A report from before costs and the cache were counted reads as none.
        let before = serde_json::from_value::<UsageReport>(json!({
            "counted": true,
            "days": [{"date": "2026-11-03", "calls": 1, "input_tokens": 9, "output_tokens": 1, "unreported": 0}],
            "models": [{"model": "m", "calls": 1, "input_tokens": 9, "output_tokens": 1}],
            "limits": {},
            "spent": {"today": 10, "month": 10, "month_of": "2026-11"},
        }));
        let before = before.map(|report| {
            (
                report.prices_of,
                report
                    .days
                    .iter()
                    .map(|day| day.cost_micro_usd.saturating_add(day.cached_tokens))
                    .sum::<u64>(),
                report
                    .models
                    .iter()
                    .map(|model| (model.cost_micro_usd, model.cached_tokens, model.unlisted))
                    .collect::<Vec<_>>(),
            )
        });
        assert_eq!(before.ok(), Some((String::new(), 0, vec![(0, 0, false)])));
        pinned(
            &UiAction::SetUsageLimits {
                limits: UsageLimits {
                    monthly_tokens: Some(20_000_000),
                    daily_spend_micro_usd: Some(0),
                    ..UsageLimits::default()
                },
            },
            &json!({"action": "set_usage_limits", "limits": {"monthly_tokens": 20_000_000, "daily_spend_micro_usd": 0}}),
        );
        pinned(
            &UiAction::SetUsageLimits {
                limits: UsageLimits::default(),
            },
            &json!({"action": "set_usage_limits", "limits": {}}),
        );
        let unknown = serde_json::from_value::<UiAction>(
            json!({"action": "set_usage_limits", "limits": {"hourly_tokens": 5}}),
        );
        assert!(unknown.is_err(), "{unknown:?}");
    }

    #[test]
    fn the_model_is_read_and_chosen() {
        pinned(&UiAction::ReadModel {}, &json!({"action": "read_model"}));
        pinned(&UiAction::ReadSetup {}, &json!({"action": "read_setup"}));
        pinned(
            &UiAction::SetModel {
                name: Some(s("gemma4:12b")),
                server: Some(s("first")),
                endpoint: Some(s("http://localhost:11434/v1")),
            },
            &json!({"action": "set_model", "name": "gemma4:12b", "server": "first", "endpoint": "http://localhost:11434/v1"}),
        );
        pinned(
            &UiAction::SetModel {
                name: None,
                server: None,
                endpoint: None,
            },
            &json!({"action": "set_model"}),
        );
        pinned(
            &UiAction::SetModelReasoning {
                reasoning: Some(crate::ModelReasoning::High),
                server: Some(s("first")),
                endpoint: Some(s("http://localhost:11434/v1")),
            },
            &json!({"action": "set_model_reasoning", "reasoning": "high", "server": "first", "endpoint": "http://localhost:11434/v1"}),
        );
        pinned(
            &UiAction::SetModelReasoning {
                reasoning: None,
                server: None,
                endpoint: None,
            },
            &json!({"action": "set_model_reasoning"}),
        );
        pinned(
            &UiActionResult::Model {
                model: ModelState {
                    endpoint: Some(s("http://localhost:11434/v1")),
                    configured: Some(s("qwen3.5:9b")),
                    chosen: Some(s("gemma4:12b")),
                    available: Some(vec![s("gemma4:12b"), s("qwen3.5:9b")]),
                    window: Some(32768),
                    size: Some(6_600_000_000),
                    on_cpu: Some(0),
                    other: None,
                    switched: false,
                    servers: Vec::new(),
                    server: None,
                    reasoning_configured: crate::ModelReasoning::Disabled,
                    reasoning_chosen: Some(crate::ModelReasoning::High),
                },
            },
            &json!({"result": "model", "model": {
                "endpoint": "http://localhost:11434/v1",
                "configured": "qwen3.5:9b",
                "chosen": "gemma4:12b",
                "available": ["gemma4:12b", "qwen3.5:9b"],
                "window": 32768,
                "size": 6_600_000_000_u64,
                "on_cpu": 0,
                "reasoning_configured": "disabled",
                "reasoning_chosen": "high",
            }}),
        );
    }

    /// The owner switches the model's server, by its name from v35
    /// (WO-066), and the model says every server set up.
    #[test]
    fn the_models_server_is_switched_and_listed() {
        pinned(
            &UiAction::SwitchModelServer {
                other: true,
                server: None,
                endpoint: None,
            },
            &json!({"action": "switch_model_server", "other": true}),
        );
        pinned(
            &UiAction::SwitchModelServer {
                other: true,
                server: Some(s("anthropic")),
                endpoint: Some(s("https://api.anthropic.com/v1")),
            },
            &json!({"action": "switch_model_server", "other": true, "server": "anthropic", "endpoint": "https://api.anthropic.com/v1"}),
        );
        pinned(
            &UiActionResult::Model {
                model: ModelState {
                    endpoint: Some(s("https://openrouter.ai/api/v1")),
                    configured: Some(s("nvidia/nemotron-3-ultra-550b-a55b:free")),
                    other: Some(ModelServer {
                        label: Some(s("first")),
                        endpoint: Some(s("http://localhost:11434/v1")),
                        name: Some(s("qwen3.5:9b")),
                    }),
                    switched: true,
                    servers: vec![
                        ModelServer {
                            label: Some(s("first")),
                            endpoint: Some(s("http://localhost:11434/v1")),
                            name: Some(s("qwen3.5:9b")),
                        },
                        ModelServer {
                            label: Some(s("other")),
                            endpoint: Some(s("https://openrouter.ai/api/v1")),
                            name: Some(s("nvidia/nemotron-3-ultra-550b-a55b:free")),
                        },
                    ],
                    server: Some(s("other")),
                    ..ModelState::default()
                },
            },
            &json!({"result": "model", "model": {
                "endpoint": "https://openrouter.ai/api/v1",
                "configured": "nvidia/nemotron-3-ultra-550b-a55b:free",
                "other": {"label": "first", "endpoint": "http://localhost:11434/v1", "name": "qwen3.5:9b"},
                "switched": true,
                "servers": [
                    {"label": "first", "endpoint": "http://localhost:11434/v1", "name": "qwen3.5:9b"},
                    {"label": "other", "endpoint": "https://openrouter.ai/api/v1", "name": "nvidia/nemotron-3-ultra-550b-a55b:free"},
                ],
                "server": "other",
            }}),
        );
        pinned(
            &UiActionResult::Model {
                model: ModelState::default(),
            },
            &json!({"result": "model", "model": {}}),
        );
    }

    /// The five things the owner does with side chats (WO-078).
    #[test]
    fn side_chats_travel_as_their_ops() {
        let title = || s("Trip");
        let id = || s("chat-1");
        for (op, wire) in [
            (SideChatOp::List, json!({"op": "list"})),
            (
                SideChatOp::Open {
                    title: title(),
                    memory: ChatMemory::Shared,
                },
                json!({"op": "open", "title": "Trip", "memory": "shared"}),
            ),
            (
                SideChatOp::Rename {
                    chat_id: id(),
                    title: title(),
                },
                json!({"op": "rename", "chat_id": "chat-1", "title": "Trip"}),
            ),
            (
                SideChatOp::SetMemory {
                    chat_id: id(),
                    memory: ChatMemory::Separate,
                    uses: Vec::new(),
                },
                json!({"op": "set_memory", "chat_id": "chat-1", "memory": "separate"}),
            ),
            // One that may read others (#1494).
            (
                SideChatOp::SetMemory {
                    chat_id: id(),
                    memory: ChatMemory::Separate,
                    uses: vec![s(USES_SHARED), s("chat-2")],
                },
                json!({"op": "set_memory", "chat_id": "chat-1", "memory": "separate", "uses": ["shared", "chat-2"]}),
            ),
            (
                SideChatOp::Delete {
                    chat_id: id(),
                    cancel: Vec::new(),
                },
                json!({"op": "delete", "chat_id": "chat-1"}),
            ),
            // With the schedules to cancel with it (#1494).
            (
                SideChatOp::Delete {
                    chat_id: id(),
                    cancel: vec![s("sch-1")],
                },
                json!({"op": "delete", "chat_id": "chat-1", "cancel": ["sch-1"]}),
            ),
        ] {
            pinned(
                &UiAction::ManageChats { op },
                &json!({"action": "manage_chats", "op": wire}),
            );
        }
    }

    /// A separate chat that may read others says which, and that it might
    /// before (#1494). Its answers and refusals name what's of that.
    #[test]
    fn a_side_chat_that_may_read_others_travels_with_them() {
        let reads = SideChatView {
            chat_id: s("chat-1"),
            title: s("Trip"),
            opened_at: 5,
            memory: ChatMemory::Separate,
            uses: vec![s("local")],
            used_others: true,
            schedules: None,
        };
        let view = json!({"chat_id": "chat-1", "title": "Trip", "opened_at": 5, "memory": "separate", "uses": ["local"], "used_others": true});
        pinned(&reads, &view);
        pinned(
            &SideChatResult::MemorySet {
                chat: reads,
                left: vec![s("chat-2")],
            },
            &json!({"result": "memory_set", "chat": view, "left": ["chat-2"]}),
        );
        for (reason, name) in [
            (SideChatRefusal::PickUsesOthers, "pick_uses_others"),
            (SideChatRefusal::IsPicked, "is_picked"),
            (SideChatRefusal::NoSuchPick, "no_such_pick"),
            (SideChatRefusal::NotSeparate, "not_separate"),
        ] {
            let refused = SideChatResult::Refused {
                reason,
                said: s("why"),
            };
            let wire = json!({"result": "refused", "reason": name, "said": "why"});
            pinned(&refused, &wire);
        }
    }

    /// Every answer to those. The list says which schedules answer in a chat
    /// (#1494), none being said when that isn't known.
    #[test]
    fn side_chats_travel_as_what_became_of_them() {
        let id = || s("chat-1");
        let with = |schedules| SideChatView {
            chat_id: id(),
            title: s("Trip"),
            opened_at: 5,
            memory: ChatMemory::Shared,
            uses: Vec::new(),
            used_others: false,
            schedules,
        };
        let when = ScheduleSpec::Cron {
            expr: s("0 9 * * *"),
            tz: s("UTC"),
        };
        let its = |id: &str, called: Option<&str>| ChatSchedule {
            id: s(id),
            called: called.map(s),
            when: when.clone(),
        };
        let nine = json!({"every": "cron", "expr": "0 9 * * *", "tz": "UTC"});
        let mut listed =
            json!({"chat_id": "chat-1", "title": "Trip", "opened_at": 5, "memory": "shared"});
        pinned(&with(None), &listed);
        for (schedules, wire) in [
            (vec![], json!([])),
            (
                vec![its("sch-1", Some("Call")), its("sch-2", None)],
                json!([
                    {"id": "sch-1", "called": "Call", "when": nine},
                    {"id": "sch-2", "when": nine},
                ]),
            ),
        ] {
            let _ = listed.as_object_mut().unwrap().insert(s("schedules"), wire);
            pinned(&with(Some(schedules)), &listed);
        }
        let chat = || with(None);
        let view =
            json!({"chat_id": "chat-1", "title": "Trip", "opened_at": 5, "memory": "shared"});
        for (outcome, wire) in [
            (
                SideChatResult::Listed {
                    chats: vec![chat()],
                },
                json!({"result": "listed", "chats": [view]}),
            ),
            (
                SideChatResult::Opened { chat: chat() },
                json!({"result": "opened", "chat": view}),
            ),
            (
                SideChatResult::Renamed { chat: chat() },
                json!({"result": "renamed", "chat": view}),
            ),
            (
                SideChatResult::MemorySet {
                    chat: chat(),
                    left: Vec::new(),
                },
                json!({"result": "memory_set", "chat": view}),
            ),
            (
                SideChatResult::Deleted { chat_id: id() },
                json!({"result": "deleted", "chat_id": "chat-1"}),
            ),
        ] {
            pinned(
                &UiActionResult::Chats { outcome },
                &json!({"result": "chats", "outcome": wire}),
            );
        }
        for (reason, name) in [
            (SideChatRefusal::Title, "title"),
            (SideChatRefusal::Full, "full"),
            (SideChatRefusal::Unknown, "unknown"),
            (SideChatRefusal::MainChat, "main_chat"),
            (SideChatRefusal::Unreadable, "unreadable"),
            (SideChatRefusal::Off, "off"),
            (SideChatRefusal::Failed, "failed"),
        ] {
            let refused = SideChatResult::Refused {
                reason,
                said: s("why"),
            };
            let wire = json!({"result": "refused", "reason": name, "said": "why"});
            pinned(&refused, &wire);
        }
        for (reason, name) in [
            (ActionRefusal::NoSuchChat, "no_such_chat"),
            (ActionRefusal::MainChatOnly, "main_chat_only"),
            (ActionRefusal::ChatShares, "chat_shares"),
        ] {
            pinned(
                &UiActionResult::Refused { reason },
                &json!({"result": "refused", "reason": name}),
            );
        }
    }

    /// A message says what its chat was shown to share as it was sent (WO-082),
    /// in the words the chats' list has.
    #[test]
    fn a_message_says_what_its_chat_was_shown_to_share() {
        for (memory, name) in [
            (ChatMemory::Shared, "shared"),
            (ChatMemory::Separate, "separate"),
        ] {
            pinned(
                &UiAction::SendMessage {
                    chat_id: s("chat-1"),
                    text: s("hello"),
                    memory: Some(memory),
                },
                &json!({"action": "send_message", "chat_id": "chat-1", "text": "hello", "memory": name}),
            );
        }
    }

    /// What says it of a side chat names it, and what says it of the main
    /// one is what it was before there were others (WO-078). A client that
    /// says nothing of side chats is one that doesn't know them.
    #[test]
    fn an_event_of_a_side_chat_names_it_and_the_main_chats_is_as_it_was() {
        let id = || Some(s("chat-1"));
        let status =
            |chat_id: Option<String>, waits_for: Option<String>| UiEventBody::AgentStatus {
                state: AgentState::Working,
                detail: s("hi"),
                chat_id,
                waits_for,
            };
        pinned(
            &status(None, None),
            &json!({"kind": "agent_status", "state": "working", "detail": "hi"}),
        );
        pinned(
            &status(id(), Some(s("local"))),
            &json!({"kind": "agent_status", "state": "working", "detail": "hi", "chat_id": "chat-1", "waits_for": "local"}),
        );
        let step = |chat_id: Option<String>| UiEventBody::AgentStep {
            tool: None,
            tokens: None,
            loading: None,
            estimated: false,
            busy: false,
            chat_id,
        };
        pinned(
            &step(id()),
            &json!({"kind": "agent_step", "tool": null, "chat_id": "chat-1"}),
        );
        pinned(
            &UiEventBody::MessagesJoined {
                count: 2,
                chat_id: None,
            },
            &json!({"kind": "messages_joined", "count": 2}),
        );
        pinned(
            &UiEventBody::MessagesJoined {
                count: 2,
                chat_id: id(),
            },
            &json!({"kind": "messages_joined", "count": 2, "chat_id": "chat-1"}),
        );
        pinned(
            &UiEventBody::ChatsChanged {},
            &json!({"kind": "chats_changed"}),
        );
        pinned(
            &UiRequest::Hello {
                schema_version: 50,
                client: String::from("web"),
                token: None,
                side_chats: true,
            },
            &json!({"type": "hello", "schema_version": 50, "client": "web", "token": null, "side_chats": true}),
        );
    }

    #[test]
    fn goals_travel_as_their_ops_and_results() {
        pinned(
            &UiAction::ManageGoals { op: GoalOp::List },
            &json!({"action": "manage_goals", "op": {"op": "list"}}),
        );
        pinned(
            &UiAction::ManageGoals {
                op: GoalOp::Create {
                    title: s("Run a 10k"),
                    detail: s("Under an hour"),
                    category: None,
                },
            },
            &json!({"action": "manage_goals", "op": {"op": "create", "title": "Run a 10k", "detail": "Under an hour"}}),
        );
        pinned(
            &UiAction::ManageGoals {
                op: GoalOp::Update {
                    id: s("g1"),
                    title: None,
                    detail: Some(s("Under 55 minutes")),
                    category: None,
                },
            },
            &json!({"action": "manage_goals", "op": {"op": "update", "id": "g1", "detail": "Under 55 minutes"}}),
        );
        pinned(
            &UiAction::ManageGoals {
                op: GoalOp::Close {
                    id: s("g1"),
                    achieved: true,
                },
            },
            &json!({"action": "manage_goals", "op": {"op": "close", "id": "g1", "achieved": true}}),
        );
        let goal = GoalView {
            id: s("g1"),
            title: s("Run a 10k"),
            detail: String::new(),
            state: GoalState::Achieved,
            created_at: 10,
            updated_at: 20,
            category: None,
        };
        pinned(
            &UiActionResult::Goals {
                outcome: GoalResult::Listed {
                    goals: vec![goal.clone()],
                },
            },
            &json!({"result": "goals", "outcome": {"result": "listed", "goals": [
                {"id": "g1", "title": "Run a 10k", "detail": "", "state": "achieved", "created_at": 10, "updated_at": 20}
            ]}}),
        );
        for (outcome, tag) in [
            (GoalResult::Saved { goal }, "saved"),
            (GoalResult::NotFound, "not_found"),
            (GoalResult::AlreadyClosed, "already_closed"),
            (GoalResult::Rejected, "rejected"),
            (GoalResult::LimitReached, "limit_reached"),
            (GoalResult::Off, "off"),
            (GoalResult::Failed, "failed"),
        ] {
            let wire = serde_json::to_value(UiActionResult::Goals { outcome }).unwrap();
            assert_eq!(wire.pointer("/outcome/result"), Some(&json!(tag)), "{wire}");
        }
    }

    /// v50: a part of an answer is told from the end of it.
    #[test]
    fn a_part_of_an_answer_says_that_more_comes() {
        pinned(
            &UiResponse::ActionPart {
                request_id: s("r1"),
                result: UiActionResult::Feed { posts: Vec::new() },
            },
            &json!({"type": "action_part", "request_id": "r1", "result": {"result": "feed", "posts": []}}),
        );
    }

    fn plan(task: &str, channel: &str) -> SchedulePlan {
        SchedulePlan {
            when: ScheduleSpec::Cron {
                expr: s("0 8 * * *"),
                tz: s("Europe/Berlin"),
            },
            task: task.to_owned(),
            channel: channel.to_owned(),
        }
    }

    /// v50 (WO-077): what's asked of the blocked sites, and each answer.
    #[test]
    fn blocking_a_site_travels_as_the_wire_says() {
        for (op, wire) in [
            (
                GrantOp::Block {
                    site: s("https://shop.example"),
                },
                json!({"op": "block", "site": "https://shop.example"}),
            ),
            (
                GrantOp::Unblock {
                    host: s("shop.example"),
                },
                json!({"op": "unblock", "host": "shop.example"}),
            ),
            (GrantOp::ListBlocked, json!({"op": "list_blocked"})),
        ] {
            pinned(
                &UiAction::ManageGrants { op },
                &json!({"action": "manage_grants", "op": wire}),
            );
        }
        for (outcome, wire) in [
            (
                GrantResult::Blocked {
                    host: s("shop.example"),
                },
                json!({"result": "blocked", "host": "shop.example"}),
            ),
            (GrantResult::Unblocked, json!({"result": "unblocked"})),
            (
                GrantResult::BlockedSites {
                    sites: vec![BlockedSite {
                        host: s("shop.example"),
                        blocked_at: s("2026-12-23T08:00:00Z"),
                    }],
                },
                json!({"result": "blocked_sites",
                    "sites": [{"host": "shop.example", "blocked_at": "2026-12-23T08:00:00Z"}]}),
            ),
            (GrantResult::BlocksFull, json!({"result": "blocks_full"})),
            (GrantResult::NotASite, json!({"result": "not_a_site"})),
            (GrantResult::StoreShut, json!({"result": "store_shut"})),
        ] {
            pinned(
                &UiActionResult::Grants { outcome },
                &json!({"result": "grants", "outcome": wire}),
            );
        }
    }

    /// v50 (WO-076): a change names the schedule, the plan the app showed
    /// and the one the owner wants, each whole; and each answer has a word.
    #[test]
    fn a_change_of_a_schedule_travels_whole() {
        let action = UiAction::ChangeSchedule {
            id: s("sch-1"),
            was: Box::new(plan("Read the news", "local")),
            to: Box::new(plan("Read the mail", "signal")),
        };
        let when = json!({"every": "cron", "expr": "0 8 * * *", "tz": "Europe/Berlin"});
        pinned(
            &action,
            &json!({"action": "change_schedule", "id": "sch-1",
                "was": {"when": when, "task": "Read the news", "channel": "local"},
                "to": {"when": when, "task": "Read the mail", "channel": "signal"}}),
        );
        // Every part of a plan is said, and nothing else is one.
        for part in ["when", "task", "channel"] {
            let mut short = serde_json::to_value(plan("t", "local")).unwrap();
            assert!(short.as_object_mut().unwrap().remove(part).is_some());
            assert!(
                serde_json::from_value::<SchedulePlan>(short).is_err(),
                "{part}"
            );
        }
        let mut more = serde_json::to_value(plan("t", "local")).unwrap();
        more.as_object_mut().unwrap().insert(s("grants"), json!([]));
        assert!(serde_json::from_value::<SchedulePlan>(more).is_err());
        for (outcome, wire) in [
            (
                ScheduleChange::Changed { owed: true },
                json!({"result": "changed", "owed": true}),
            ),
            (ScheduleChange::Stale, json!({"result": "stale"})),
            (ScheduleChange::NotFound, json!({"result": "not_found"})),
            (ScheduleChange::Running, json!({"result": "running"})),
            (
                ScheduleChange::AnswerWaits,
                json!({"result": "answer_waits"}),
            ),
            (
                ScheduleChange::DueWhilePaused,
                json!({"result": "due_while_paused"}),
            ),
            (ScheduleChange::Held, json!({"result": "held"})),
            (
                ScheduleChange::NotChangeable,
                json!({"result": "not_changeable"}),
            ),
            (
                ScheduleChange::Refused {
                    reason: ScheduleRefusal::ChannelNotGranted,
                },
                json!({"result": "refused", "reason": "channel-not-granted"}),
            ),
            (ScheduleChange::Off, json!({"result": "off"})),
            (ScheduleChange::Failed, json!({"result": "failed"})),
        ] {
            pinned(
                &UiActionResult::ScheduleChange { outcome },
                &json!({"result": "schedule_change", "outcome": wire}),
            );
        }
    }

    /// The longest change fits one frame: both plans' words at a schedule's
    /// most, 4 KiB, each byte of them one that's written as six.
    #[test]
    fn the_longest_change_of_a_schedule_fits_a_frame() {
        let longest = || {
            let mut plan = plan(&"\u{1}".repeat(4096), &"c".repeat(256));
            plan.when = ScheduleSpec::Cron {
                expr: "9".repeat(1024),
                tz: "z".repeat(256),
            };
            plan
        };
        let request = UiRequest::Action {
            request_id: "r".repeat(64),
            action: UiAction::ChangeSchedule {
                id: "s".repeat(64),
                was: Box::new(longest()),
                to: Box::new(longest()),
            },
        };
        assert!(crate::fits_one_frame(&request));
    }

    /// No session can ask for a change (WO-076): it isn't one of the
    /// schedule operations a cell sends, however it's written.
    #[test]
    fn a_change_of_a_schedule_is_no_session_op() {
        use crate::messages::SessionRequest;
        let reads = |request| serde_json::from_value::<SessionRequest>(request).is_ok();
        for name in [
            "change_schedule",
            "change-schedule",
            "change",
            "update",
            "edit",
        ] {
            for kind in ["schedule", "change_schedule"] {
                let asked = json!({"kind": kind, "op": name, "id": "sch-1",
                    "was": plan("a", "local"), "to": plan("b", "local")});
                assert!(!reads(asked), "{kind} {name}");
            }
        }
        // One a session has reads, so the shape above is a session's.
        assert!(reads(
            json!({"kind": "schedule", "op": "cancel", "id": "sch-1"})
        ));
        assert_eq!(PROTOCOL_VERSION, 47);
    }

    /// v50 (WO-079): the owner reads a schedule's script back whole, and each
    /// answer has a word. The longest there is fits one frame, each byte of
    /// it one that's written as two. No session can ask for it.
    #[test]
    fn a_schedules_script_travels_whole() {
        pinned(
            &UiAction::ReadScheduleScript { id: s("sch-1") },
            &json!({"action": "read_schedule_script", "id": "sch-1"}),
        );
        for (outcome, wire) in [
            (
                ScheduleScript::Script {
                    text: s("print(1)\n"),
                },
                json!({"result": "script", "text": "print(1)\n"}),
            ),
            (ScheduleScript::NotFound, json!({"result": "not_found"})),
            (ScheduleScript::Changed, json!({"result": "changed"})),
            (ScheduleScript::Failed, json!({"result": "failed"})),
        ] {
            pinned(
                &UiActionResult::ScheduleScript { outcome },
                &json!({"result": "schedule_script", "outcome": wire}),
            );
        }
        assert!(crate::fits_one_frame(&UiActionResult::ScheduleScript {
            outcome: ScheduleScript::Script {
                text: "\n".repeat(16_384),
            },
        }));
        for kind in ["schedule", "read_schedule_script"] {
            let asked = json!({"kind": kind, "op": "read_schedule_script", "id": "sch-1"});
            assert!(
                serde_json::from_value::<crate::messages::SessionRequest>(asked).is_err(),
                "a session can ask for a script's text"
            );
        }
    }

    /// v53: the owner sees where a schedule's run got to, and clears it. No
    /// session can ask for either.
    #[test]
    fn a_schedules_note_is_listed_and_cleared_on_the_wire() {
        pinned(
            &UiAction::ListScheduleNotes { after: None },
            &json!({"action": "list_schedule_notes", "after": null}),
        );
        pinned(
            &UiAction::ListScheduleNotes {
                after: Some(s("sch-1")),
            },
            &json!({"action": "list_schedule_notes", "after": "sch-1"}),
        );
        pinned(
            &UiAction::ClearScheduleNote {
                schedule_id: s("sch-1"),
            },
            &json!({"action": "clear_schedule_note", "schedule_id": "sch-1"}),
        );
        pinned(
            &UiActionResult::ScheduleNotes {
                notes: vec![ScheduleNote {
                    schedule_id: s("sch-1"),
                    text: s("Done: page 1."),
                    at: 1_790_000_000,
                    cut: true,
                }],
                next: Some(s("sch-1")),
                unread: false,
            },
            &json!({
                "result": "schedule_notes",
                "notes": [{
                    "schedule_id": "sch-1",
                    "text": "Done: page 1.",
                    "at": 1_790_000_000,
                    "cut": true,
                }],
                "next": "sch-1",
                "unread": false,
            }),
        );
        pinned(
            &UiActionResult::ScheduleNoteCleared {
                schedule_id: s("sch-1"),
            },
            &json!({"result": "schedule_note_cleared", "schedule_id": "sch-1"}),
        );
        pinned(
            &UiActionResult::ScheduleNoteNotCleared {
                schedule_id: s("sch-1"),
            },
            &json!({"result": "schedule_note_not_cleared", "schedule_id": "sch-1"}),
        );
        for op in ["list_schedule_notes", "clear_schedule_note"] {
            for kind in ["schedule", "run", "action"] {
                let asked = json!({"kind": kind, "op": op, "schedule_id": "sch-1"});
                assert!(
                    serde_json::from_value::<crate::messages::SessionRequest>(asked).is_err(),
                    "a session can ask for {op}"
                );
            }
        }
    }

    /// v52 (#1584): the owner sees which schedules have a run going on, and
    /// stops one by its name. No session can ask for either.
    #[test]
    fn a_schedules_run_is_listed_and_stopped_on_the_wire() {
        pinned(
            &UiAction::ListScheduleRuns {},
            &json!({"action": "list_schedule_runs"}),
        );
        pinned(
            &UiAction::StopScheduleRun {
                schedule_id: s("sch-1"),
                run: s("run-1"),
            },
            &json!({"action": "stop_schedule_run", "schedule_id": "sch-1", "run": "run-1"}),
        );
        pinned(
            &UiActionResult::ScheduleRuns {
                running: vec![ScheduleRun {
                    schedule_id: s("sch-1"),
                    run: s("run-1"),
                    since: 1_790_000_000,
                }],
                stopped: vec![StoppedRun {
                    schedule_id: s("sch-2"),
                    due: 1_789_990_000,
                }],
            },
            &json!({
                "result": "schedule_runs",
                "running": [{"schedule_id": "sch-1", "run": "run-1", "since": 1_790_000_000}],
                "stopped": [{"schedule_id": "sch-2", "due": 1_789_990_000}],
            }),
        );
        pinned(
            &UiActionResult::ScheduleRunStopped {
                schedule_id: s("sch-1"),
                run: s("run-1"),
            },
            &json!({"result": "schedule_run_stopped", "schedule_id": "sch-1", "run": "run-1"}),
        );
        pinned(
            &UiActionResult::ScheduleRunOver {
                schedule_id: s("sch-1"),
                run: s("run-1"),
            },
            &json!({"result": "schedule_run_over", "schedule_id": "sch-1", "run": "run-1"}),
        );
        pinned(
            &UiEventBody::Schedule(ScheduleNotice::Ended {
                schedule_id: s("sch-1"),
            }),
            &json!({"kind": "schedule", "outcome": "ended", "schedule_id": "sch-1"}),
        );
        for removed in [false, true] {
            let stopped = SubagentEvent::RunStopped {
                schedule_id: s("sch-1"),
                removed,
            };
            assert_eq!(activity_state(&stopped), ActivityState::Interrupted);
            let mut written = json!({"event_id": "run-1:3", "ts": "2026-10-07T02:00:00Z",
                "run_id": "run-1", "event": "run_stopped", "schedule_id": "sch-1"});
            if removed {
                let fields = written.as_object_mut().unwrap();
                fields.insert(s("removed"), json!(true));
            }
            pinned(&event(stopped), &written);
        }
        for op in ["list_schedule_runs", "stop_schedule_run"] {
            for kind in ["schedule", op] {
                let asked = json!({"kind": kind, "op": op, "schedule_id": "sch-1", "run": "run-1"});
                assert!(
                    serde_json::from_value::<crate::messages::SessionRequest>(asked).is_err(),
                    "a session can ask for {op}"
                );
            }
        }
    }

    /// v50 (WO-079): a field that is a program's text says so, and any other
    /// is written as before.
    #[test]
    fn a_field_says_whether_it_is_code() {
        let mut field = ConfirmationField {
            label: s("The script"),
            value: s("print(1)\n"),
            source: FieldSource::Broker,
            code: false,
        };
        let plain = json!({"label": "The script", "value": "print(1)\n", "source": "broker"});
        pinned(&field, &plain);
        field.code = true;
        let mut code = plain;
        code.as_object_mut().unwrap().insert(s("code"), json!(true));
        pinned(&field, &code);
    }

    /// v50: a goal's category, its own word of a closed list; an op or a
    /// goal without one is written as before.
    #[test]
    fn a_goals_category_travels_with_it() {
        for (category, word) in [
            (GoalCategory::Health, "health"),
            (GoalCategory::Relationships, "relationships"),
            (GoalCategory::Money, "money"),
            (GoalCategory::Career, "career"),
            (GoalCategory::Interests, "interests"),
            (GoalCategory::Productivity, "productivity"),
            (GoalCategory::Other, "other"),
        ] {
            pinned(&category, &json!(word));
        }
        pinned(
            &GoalOp::Create {
                title: s("Run a 10k"),
                detail: String::new(),
                category: Some(GoalCategory::Health),
            },
            &json!({"op": "create", "title": "Run a 10k", "detail": "", "category": "health"}),
        );
        pinned(
            &GoalOp::Update {
                id: s("g1"),
                title: None,
                detail: None,
                category: Some(GoalCategory::Interests),
            },
            &json!({"op": "update", "id": "g1", "category": "interests"}),
        );
        pinned(
            &GoalView {
                id: s("g1"),
                title: s("Run a 10k"),
                detail: String::new(),
                state: GoalState::Open,
                created_at: 10,
                updated_at: 20,
                category: Some(GoalCategory::Health),
            },
            &json!({"id": "g1", "title": "Run a 10k", "detail": "", "state": "open", "created_at": 10, "updated_at": 20, "category": "health"}),
        );
        // Words of the app's own aren't kept as one.
        assert!(serde_json::from_value::<GoalCategory>(json!("Health & fitness")).is_err());
    }

    /// v50 (WO-081): the owner's own earlier messages.
    #[test]
    fn the_owners_earlier_messages_travel() {
        let op = |op| UiAction::ManageSaid { op };
        pinned(
            &op(SaidOp::List {
                find: None,
                after: None,
            }),
            &json!({"action": "manage_said", "op": {"op": "list"}}),
        );
        pinned(
            &op(SaidOp::List {
                find: Some(s("wrench")),
                after: Some(s("7")),
            }),
            &json!({"action": "manage_said", "op": {"op": "list", "find": "wrench", "after": "7"}}),
        );
        pinned(
            &op(SaidOp::Forget { id: s("said/7") }),
            &json!({"action": "manage_said", "op": {"op": "forget", "id": "said/7"}}),
        );
        pinned(
            &op(SaidOp::ForgetAll),
            &json!({"action": "manage_said", "op": {"op": "forget_all"}}),
        );
        pinned(
            &op(SaidOp::Keep { on: false }),
            &json!({"action": "manage_said", "op": {"op": "keep", "on": false}}),
        );
        let said = |outcome| UiActionResult::Said { outcome };
        pinned(
            &said(SaidResult::Listed {
                on: true,
                count: Some(1),
                messages: vec![SaidKept {
                    id: s("said/7"),
                    at: 12,
                    chat_id: s("local"),
                    pasted: false,
                    cut: false,
                    text: s("It's in the shed."),
                }],
                next: None,
                since: Some(12),
                full: false,
                unread: false,
            }),
            &json!({"result": "said", "outcome": {"result": "listed", "on": true, "count": 1, "since": 12,
                "messages": [{"id": "said/7", "at": 12, "chat_id": "local", "text": "It's in the shed."}]}}),
        );
        for (result, name) in [
            (SaidResult::Forgotten, "forgotten"),
            (SaidResult::NotFound, "not_found"),
            (SaidResult::Off, "off"),
            (SaidResult::Failed, "failed"),
        ] {
            pinned(
                &said(result),
                &json!({"result": "said", "outcome": {"result": name}}),
            );
        }
        pinned(
            &said(SaidResult::Kept { on: true }),
            &json!({"result": "said", "outcome": {"result": "kept", "on": true}}),
        );
        // A memory forgotten that took none with it is as it was.
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::FORGOTTEN,
            },
            &json!({"result": "memory", "outcome": {"result": "forgotten"}}),
        );
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Forgotten {
                    messages: 2,
                    alike: 1,
                    unread: true,
                    stayed: vec![SaidKept {
                        id: s("said/7"),
                        at: 12,
                        chat_id: s("local"),
                        pasted: false,
                        cut: false,
                        text: s("Hello."),
                    }],
                },
            },
            &json!({"result": "memory", "outcome": {"result": "forgotten", "messages": 2, "alike": 1, "unread": true, "stayed": [{"id": "said/7", "at": 12, "chat_id": "local", "text": "Hello."}]}}),
        );
    }

    /// What a message says is in no debug print, so in no log: which it is,
    /// and how long, are.
    #[test]
    fn a_messages_words_are_not_in_its_debug() {
        let kept = SaidKept {
            id: s("said/7"),
            at: 12,
            chat_id: s("local"),
            pasted: false,
            cut: false,
            text: s("quillmere"),
        };
        let hit = crate::messages::SaidHit {
            id: s("said/7"),
            day: s("today"),
            elsewhere: false,
            from: None,
            text: s("quillmere"),
        };
        let shown = format!("{kept:?}{hit:?}");
        assert!(!shown.contains("quillmere"));
        let which = r#"{ id: "said/7", bytes: 9, .. }"#;
        assert!(
            shown == format!("SaidKept {which}SaidHit {which}"),
            "a debug print doesn't say which message it is"
        );
    }

    /// v37 (#863): what's too long for one answer.
    #[test]
    fn what_is_kept_travels_by_the_page_and_an_answer_can_be_too_big() {
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::List {
                    after: Some(s("10/user/kept-1")),
                    chat_id: None,
                },
            },
            &json!({"action": "manage_memory", "op": {"op": "list", "after": "10/user/kept-1"}}),
        );
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Listed {
                    kept: Vec::new(),
                    next: Some(s("10/user/kept-1")),
                    in_chats: vec![s("chat-1")],
                    unread: 2,
                },
            },
            &json!({"result": "memory", "outcome": {"result": "listed", "kept": [], "next": "10/user/kept-1", "in_chats": ["chat-1"], "unread": 2}}),
        );
        pinned(
            &UiActionResult::Refused {
                reason: ActionRefusal::TooBig,
            },
            &json!({"result": "refused", "reason": "too_big"}),
        );
    }

    /// v51 (#1571): how many can't be read, left out when none is.
    #[test]
    fn the_memory_map_says_how_many_cant_be_read() {
        let measured = |unread| MemoryUsage {
            items: 1,
            bytes: 2,
            sources: Vec::new(),
            scopes: Vec::new(),
            shown: 1,
            shown_whole: 1,
            never_recalled: 0,
            idle: 0,
            document_bytes: 3,
            document_max_bytes: 4,
            document_items: 1,
            document_max_items: 5,
            unread,
        };
        let mut told = json!({"items": 1, "bytes": 2, "sources": [], "scopes": [], "shown": 1,
            "shown_whole": 1, "never_recalled": 0, "idle": 0, "document_bytes": 3,
            "document_max_bytes": 4, "document_items": 1, "document_max_items": 5});
        pinned(&measured(0), &told);
        told.as_object_mut().unwrap().insert(s("unread"), json!(2));
        pinned(&measured(2), &told);
    }

    #[test]
    fn what_is_kept_travels_as_its_ops_and_results() {
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::List {
                    after: None,
                    chat_id: None,
                },
            },
            &json!({"action": "manage_memory", "op": {"op": "list"}}),
        );
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::Forget { id: s("kept-1") },
            },
            &json!({"action": "manage_memory", "op": {"op": "forget", "id": "kept-1"}}),
        );
        // v14: a kept memory's record, and confirming one (WO-048).
        let old = Kept {
            id: s("kept-1"),
            content: s("Their cat is Biscuit."),
            kept_at: 10,
            approved: true,
            from: KeptFrom::NotRecorded,
            kept_by: None,
            kind: None,
            why: None,
            how_to_apply: None,
            description: None,
            absence: false,
            confirmed_at: None,
            check_by: None,
            due: false,
            replaces: None,
            merged: Vec::new(),
            earlier: Vec::new(),
            loop_asked: None,
            said_at: None,
            brings_back: None,
        };
        let recorded = Kept {
            id: s("kept-2"),
            content: s("Use metric units."),
            from: KeptFrom::Chat { chat: s("local") },
            kind: Some(s("guidance")),
            why: Some(s("They live in Europe.")),
            how_to_apply: Some(s("Any measurement.")),
            absence: true,
            confirmed_at: Some(20),
            check_by: Some(s("2027-01-01")),
            due: true,
            replaces: Some(s("Use miles.")),
            loop_asked: Some(s("They may move.")),
            ..old.clone()
        };
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Listed {
                    kept: vec![old, recorded],
                    next: None,
                    in_chats: Vec::new(),
                    unread: 0,
                },
            },
            &json!({"result": "memory", "outcome": {"result": "listed", "kept": [
                {"id": "kept-1", "content": "Their cat is Biscuit.", "kept_at": 10, "approved": true, "from": {"from": "not_recorded"}},
                {"id": "kept-2", "content": "Use metric units.", "kept_at": 10, "approved": true,
                 "from": {"from": "chat", "chat": "local"}, "kind": "guidance", "why": "They live in Europe.",
                 "how_to_apply": "Any measurement.", "absence": true, "confirmed_at": 20, "check_by": "2027-01-01",
                 "due": true, "replaces": "Use miles.", "loop_asked": "They may move."}
            ]}}),
        );
        // A listing from a broker before v14 reads as not recorded.
        let older: Kept = serde_json::from_value(
            json!({"id": "kept-1", "content": "x", "kept_at": 1, "approved": false}),
        )
        .unwrap();
        assert_eq!(older.from, KeptFrom::NotRecorded);
        for (from, tag) in [(KeptFrom::Run, "run"), (KeptFrom::Approval, "approval")] {
            assert_eq!(serde_json::to_value(from).unwrap(), json!({"from": tag}));
        }
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::Confirm { id: s("kept-2") },
            },
            &json!({"action": "manage_memory", "op": {"op": "confirm", "id": "kept-2"}}),
        );
        for (outcome, tag) in [
            (KeptResult::Confirmed, "confirmed"),
            (KeptResult::FORGOTTEN, "forgotten"),
            (KeptResult::NotFound, "not_found"),
            (KeptResult::Off, "off"),
            (KeptResult::Failed, "failed"),
        ] {
            let wire = serde_json::to_value(UiActionResult::Memory { outcome }).unwrap();
            assert_eq!(wire.pointer("/outcome/result"), Some(&json!(tag)), "{wire}");
        }
    }

    /// v41 (WO-068): what the agent forgot, and restoring one, on the wire.
    #[test]
    fn what_the_agent_forgot_is_on_the_wire() {
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::RecentlyForgotten { chat_id: None },
            },
            &json!({"action": "manage_memory", "op": {"op": "recently_forgotten"}}),
        );
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::RecentlyForgotten {
                    chat_id: Some(s("chat-1")),
                },
            },
            &json!({"action": "manage_memory", "op": {"op": "recently_forgotten", "chat_id": "chat-1"}}),
        );
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::Restore {
                    id: s("user/kept-1"),
                },
            },
            &json!({"action": "manage_memory", "op": {"op": "restore", "id": "user/kept-1"}}),
        );
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::RecentlyForgotten {
                    forgotten: vec![ForgottenMemory {
                        id: s("user/kept-1"),
                        content: s("The owner parks in spot B14."),
                        forgotten_at: 1_795_000_000,
                        until: 1_797_592_000,
                    }],
                },
            },
            &json!({"result": "memory", "outcome": {"result": "recently_forgotten", "forgotten": [{
                "id": "user/kept-1", "content": "The owner parks in spot B14.",
                "forgotten_at": 1_795_000_000, "until": 1_797_592_000
            }]}}),
        );
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Restored,
            },
            &json!({"result": "memory", "outcome": {"result": "restored"}}),
        );
    }

    /// v21 (WO-058 slice 3): what the memory loop did and whether it runs,
    /// and the owner's switch for it.
    #[test]
    fn the_memory_loop_is_on_the_wire() {
        pinned(
            &UiAction::ManageMemory { op: KeptOp::Loop },
            &json!({"action": "manage_memory", "op": {"op": "loop"}}),
        );
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::SetLoop { on: false },
            },
            &json!({"action": "manage_memory", "op": {"op": "set_loop", "on": false}}),
        );
        // v22 (#846): run it now.
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::RunLoop,
            },
            &json!({"action": "manage_memory", "op": {"op": "run_loop"}}),
        );
        // v40 (#806): what it may give a model server.
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::SetLoopReads {
                    server: s("openrouter.ai:443"),
                    on: true,
                },
            },
            &json!({"action": "manage_memory", "op": {
                "op": "set_loop_reads", "server": "openrouter.ai:443", "on": true
            }}),
        );
        // v24 (WO-059): the owner's memory as one document.
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::Document,
            },
            &json!({"action": "manage_memory", "op": {"op": "document"}}),
        );
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Document {
                    text: s("# Memory\n"),
                    version: s("ab12"),
                },
            },
            &json!({"result": "memory", "outcome": {"result": "document", "text": "# Memory\n", "version": "ab12"}}),
        );
    }

    /// What its last run did (v21), and what it didn't keep (v50).
    #[test]
    fn what_the_memory_loop_did_is_on_the_wire() {
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Loop {
                    report: Box::new(LoopReport {
                        on: true,
                        last_run: Some(1_795_000_000),
                        merged: 2,
                        corrected: 1,
                        kept: 3,
                        asked: 1,
                        waiting: 0,
                        elsewhere: Some(4),
                        server: Some(s("openrouter.ai:443")),
                        reads_all: true,
                        dropped: LoopDropped {
                            not_theirs: 1,
                            unsaid: 2,
                            known: 3,
                            refused: 4,
                            secret: 5,
                            unfit: 6,
                            tidying: 7,
                        },
                        more: true,
                        answers: LoopAnswers {
                            found: 1,
                            already_kept: 2,
                            only_that_day: 3,
                            guess: 4,
                            not_theirs: 5,
                            nothing: 6,
                            again: 7,
                            unanswered: 8,
                            pasted: 9,
                        },
                        left: vec![
                            LoopLeft {
                                why: LoopLeftWhy::OnlyThatDay,
                                at: Some(1_797_595_200),
                                message: Some(s("said/1025")),
                            },
                            LoopLeft {
                                why: LoopLeftWhy::NotTheirs,
                                at: None,
                                message: None,
                            },
                        ],
                        failed: Some(LoopFailed {
                            at: 1_797_600_000,
                            why: LoopNothing::NotStarted,
                            again: Some(LoopAgain::AfterNextChat),
                        }),
                    }),
                },
            },
            &json!({"result": "memory", "outcome": {"result": "loop", "report": {
                "on": true, "last_run": 1_795_000_000_u64, "merged": 2, "corrected": 1,
                "kept": 3, "asked": 1, "waiting": 0, "elsewhere": 4,
                "server": "openrouter.ai:443", "reads_all": true,
                "dropped": {"not_theirs": 1, "unsaid": 2, "known": 3, "refused": 4,
                            "secret": 5, "unfit": 6, "tidying": 7},
                "more": true,
                "answers": {"found": 1, "already_kept": 2, "only_that_day": 3, "guess": 4,
                            "not_theirs": 5, "nothing": 6, "again": 7, "unanswered": 8, "pasted": 9},
                "left": [{"why": "only_that_day", "at": 1_797_595_200_u64, "message": "said/1025"},
                         {"why": "not_theirs"}],
                "failed": {"at": 1_797_600_000_u64, "why": "not_started", "again": "after_next_chat"}
            }}}),
        );
    }

    /// One that never ran, and one from before v40 and v50; a memory from
    /// before v21, and one a run merged.
    #[test]
    fn a_loop_that_never_ran_and_what_it_merged_are_on_the_wire() {
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Loop {
                    report: Box::default(),
                },
            },
            &json!({"result": "memory", "outcome": {"result": "loop", "report": {
                "on": false, "last_run": null, "merged": 0, "corrected": 0,
                "kept": 0, "asked": 0, "waiting": 0, "reads_all": false
            }}}),
        );
        let older: LoopReport = serde_json::from_value(json!({
            "on": false, "last_run": null, "merged": 0, "corrected": 0,
            "kept": 0, "asked": 0, "waiting": 0
        }))
        .unwrap();
        assert_eq!(older, LoopReport::default());
        let older: Kept = serde_json::from_value(
            json!({"id": "kept-1", "content": "x", "kept_at": 1, "approved": false}),
        )
        .unwrap();
        assert!(older.merged.is_empty());
        let tidied = Kept {
            from: KeptFrom::Run,
            kept_by: Some(KeptBy::Automatic),
            merged: vec![s("Pepper is a cat."), s("Their cat is Pepper.")],
            ..older
        };
        pinned(
            &tidied,
            &json!({"id": "kept-1", "content": "x", "kept_at": 1, "approved": false,
                    "from": {"from": "run"}, "kept_by": "automatic",
                    "merged": ["Pepper is a cat.", "Their cat is Pepper."]}),
        );
    }

    /// v43 (#1153): a listed memory says what a chain of corrections and
    /// merges retired before what it replaced.
    #[test]
    fn what_came_before_is_on_the_wire() {
        let chained: Kept = serde_json::from_value(
            json!({"id": "kept-1", "content": "x", "kept_at": 1, "approved": false}),
        )
        .unwrap();
        assert!(chained.earlier.is_empty());
        let chained = Kept {
            replaces: Some(s("Their cat is Tofu.")),
            earlier: vec![s("Their cat is Miso."), s("They have no cat.")],
            ..chained
        };
        pinned(
            &chained,
            &json!({"id": "kept-1", "content": "x", "kept_at": 1, "approved": false,
                    "from": {"from": "not_recorded"}, "replaces": "Their cat is Tofu.",
                    "earlier": ["Their cat is Miso.", "They have no cat."]}),
        );
    }

    /// v25 (WO-059): the owner saves their memory file, and each answer.
    #[test]
    fn the_memory_files_save_has_its_wire_form() {
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::SaveDocument {
                    text: s("# Memory\n"),
                    version: s("ab12"),
                    confirm: false,
                },
            },
            &json!({"action": "manage_memory", "op": {"op": "save_document", "text": "# Memory\n", "version": "ab12", "confirm": false}}),
        );
        for (outcome, expected) in [
            (
                KeptResult::WouldSave {
                    kept: 1,
                    changed: 2,
                    forgotten: 3,
                },
                json!({"result": "would_save", "kept": 1, "changed": 2, "forgotten": 3}),
            ),
            (
                KeptResult::Saved {
                    kept: 1,
                    changed: 0,
                    forgotten: 0,
                    text: s("# Memory\n"),
                    version: s("cd34"),
                    messages: 0,
                    alike: 0,
                    unread: false,
                    stayed: Vec::new(),
                },
                json!({"result": "saved", "kept": 1, "changed": 0, "forgotten": 0, "text": "# Memory\n", "version": "cd34"}),
            ),
            (
                KeptResult::Saved {
                    kept: 0,
                    changed: 0,
                    forgotten: 1,
                    text: s("# Memory\n"),
                    version: s("cd34"),
                    messages: 2,
                    alike: 9,
                    unread: true,
                    stayed: vec![SaidKept {
                        id: s("said/7"),
                        at: 12,
                        chat_id: s("local"),
                        pasted: true,
                        cut: false,
                        text: s("Hello."),
                    }],
                },
                json!({"result": "saved", "kept": 0, "changed": 0, "forgotten": 1, "text": "# Memory\n", "version": "cd34", "messages": 2, "alike": 9, "unread": true, "stayed": [{"id": "said/7", "at": 12, "chat_id": "local", "pasted": true, "text": "Hello."}]}),
            ),
            (
                KeptResult::ChangedSince {
                    text: s("# Memory\n"),
                    version: s("ef56"),
                },
                json!({"result": "changed_since", "text": "# Memory\n", "version": "ef56"}),
            ),
            (
                KeptResult::NotSaved {
                    bullet: 2,
                    reason: s("it says the same as bullet 1"),
                },
                json!({"result": "not_saved", "bullet": 2, "reason": "it says the same as bullet 1"}),
            ),
        ] {
            pinned(
                &UiActionResult::Memory { outcome },
                &json!({"result": "memory", "outcome": expected}),
            );
        }
        assert_eq!(
            serde_json::to_value(KeptFrom::Edit).unwrap(),
            json!({"from": "edit"})
        );
    }

    /// v19 (#775): a step says what the run has spent, and the model its
    /// server is loading; a step from before says neither.
    #[test]
    fn a_step_says_its_tokens_and_the_model_being_loaded() {
        pinned(
            &UiEventBody::AgentStep {
                tool: None,
                tokens: Some(2100),
                loading: Some(s("gemma4:12b")),
                estimated: false,
                busy: false,
                chat_id: None,
            },
            &json!({"kind": "agent_step", "tool": null, "tokens": 2100, "loading": "gemma4:12b"}),
        );
        // v31 (WO-064): an estimate says so; a count that isn't one says
        // nothing, as before.
        pinned(
            &UiEventBody::AgentStep {
                tool: None,
                tokens: Some(2140),
                loading: None,
                estimated: true,
                busy: false,
                chat_id: None,
            },
            &json!({"kind": "agent_step", "tool": null, "tokens": 2140, "estimated": true}),
        );
        // v36 (#1066): a server with too many requests is said so.
        pinned(
            &UiEventBody::AgentStep {
                tool: None,
                tokens: None,
                loading: None,
                estimated: false,
                busy: true,
                chat_id: None,
            },
            &json!({"kind": "agent_step", "tool": null, "busy": true}),
        );
        let older: UiEventBody =
            serde_json::from_value(json!({"kind": "agent_step", "tool": null})).unwrap();
        assert_eq!(
            older,
            UiEventBody::AgentStep {
                tool: None,
                tokens: None,
                loading: None,
                estimated: false,
                busy: false,
                chat_id: None,
            }
        );
        assert_eq!(
            serde_json::to_value(&older).unwrap(),
            json!({"kind": "agent_step", "tool": null})
        );
    }

    /// v18 (WO-057): the owner's say over automatic memory, and who kept
    /// each memory, on the wire.
    #[test]
    fn the_memory_mode_and_who_kept_each_are_on_the_wire() {
        let older: Kept = serde_json::from_value(
            json!({"id": "kept-1", "content": "x", "kept_at": 1, "approved": false}),
        )
        .unwrap();
        pinned(
            &UiAction::ManageMemory { op: KeptOp::Mode },
            &json!({"action": "manage_memory", "op": {"op": "mode"}}),
        );
        pinned(
            &UiAction::ManageMemory {
                op: KeptOp::SetMode {
                    mode: MemoryMode::Ask,
                },
            },
            &json!({"action": "manage_memory", "op": {"op": "set_mode", "mode": "ask"}}),
        );
        pinned(
            &UiActionResult::Memory {
                outcome: KeptResult::Mode {
                    mode: MemoryMode::Automatic,
                },
            },
            &json!({"result": "memory", "outcome": {"result": "mode", "mode": "automatic"}}),
        );
        for (by, tag) in [(KeptBy::Owner, "owner"), (KeptBy::Automatic, "automatic")] {
            let kept = Kept {
                kept_by: Some(by),
                ..older.clone()
            };
            let wire = serde_json::to_value(&kept).unwrap();
            assert_eq!(wire.get("kept_by"), Some(&json!(tag)), "{wire}");
            assert_eq!(serde_json::from_value::<Kept>(wire).unwrap(), kept);
        }
        assert_eq!(older.kept_by, None);
        assert!(
            serde_json::to_value(&older)
                .unwrap()
                .get("kept_by")
                .is_none()
        );
    }

    #[test]
    fn decisions_are_listed_as_kept() {
        for (side_chats, wire) in [
            (false, json!({"action": "list_decisions"})),
            (
                true,
                json!({"action": "list_decisions", "side_chats": true}),
            ),
        ] {
            pinned(&UiAction::ListDecisions { side_chats }, &wire);
        }
        let aside: DecisionRecord = serde_json::from_value(json!({
            "confirmation_id": "req-2", "chat_id": "chat-1", "summary": "s",
            "fields": [], "decision": "deny", "decided_at": "t",
        }))
        .unwrap();
        assert_eq!(aside.chat_id.as_deref(), Some("chat-1"));
        assert!(!aside.apart);
        pinned(
            &UiActionResult::Decisions {
                decisions: vec![DecisionRecord {
                    confirmation_id: s("req-1"),
                    chat_id: None,
                    summary: s("Remember this about you?"),
                    fields: vec![ConfirmationField {
                        label: s("What it would remember"),
                        value: s("Their cat is Biscuit."),
                        source: FieldSource::Agent,
                        code: false,
                    }],
                    decision: Decision::Approve,
                    decided_at: s("2026-11-03T12:00:00Z"),
                    apart: false,
                }],
            },
            &json!({"result": "decisions", "decisions": [{
                "confirmation_id": "req-1",
                "summary": "Remember this about you?",
                "fields": [{"label": "What it would remember", "value": "Their cat is Biscuit.", "source": "agent"}],
                "decision": "approve",
                "decided_at": "2026-11-03T12:00:00Z",
            }]}),
        );
    }

    /// A kept suggestion carries what it needs, where the broker found it
    /// came from, and the run that suggested it; one kept before those
    /// were is read with none of them, and written as it was.
    #[test]
    fn a_suggestion_carries_its_needs_its_source_and_its_run() {
        use crate::run_tools::ToolGroup;
        let old = r#"{"suggestion_id":"idea-1","title":"A run plan","summary":"A week of short runs.","why":"You set a goal to run 5k.","area":"health","suggested_at":"2026-11-04T08:30:00Z","state":"suggested"}"#;
        let kept: Suggestion = serde_json::from_str(old).unwrap();
        assert_eq!(
            (kept.needs.as_slice(), &kept.source, kept.run.as_str()),
            ([].as_slice(), &None, "")
        );
        assert_eq!(serde_json::to_string(&kept).unwrap(), old);
        let new = Suggestion {
            needs: vec![ToolGroup::Room, ToolGroup::Goals],
            source: Some(SuggestionSource::Goal {
                id: String::from("0a1b"),
                title: String::from("Run 5k by June"),
            }),
            run: String::from("3f9c"),
            ..kept
        };
        let json = serde_json::to_string(&new).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{},"needs":["room","goals"],"source":{{"kind":"goal","id":"0a1b","title":"Run 5k by June"}},"run":"3f9c"}}"#,
                old.trim_end_matches('}')
            )
        );
        assert_eq!(serde_json::from_str::<Suggestion>(&json).unwrap(), new);
    }

    /// A kept suggestion's state is written as one word. The two that
    /// say it retired are the broker's (v28), and so is the one that says
    /// its conversation was answered (v29).
    #[test]
    fn a_suggestions_state_has_its_wire_form() {
        for (state, word) in [
            (SuggestionState::Suggested, "suggested"),
            (SuggestionState::Started, "started"),
            (SuggestionState::Dismissed, "dismissed"),
            (SuggestionState::Answered, "answered"),
            (SuggestionState::Stale, "stale"),
            (SuggestionState::SourceGone, "source_gone"),
        ] {
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(json, format!("\"{word}\""));
            assert_eq!(
                serde_json::from_str::<SuggestionState>(&json).unwrap(),
                state
            );
        }
        assert!(serde_json::from_str::<SuggestionState>("\"retired\"").is_err());
        assert_eq!(PROTOCOL_VERSION, 47);
    }

    /// v30: a chat answer says when its run ran out of steps, and is
    /// written as before when it didn't; the owner's keep, and the
    /// source of a card they kept, have their wire forms.
    #[test]
    fn keeping_an_unfinished_chat_has_its_wire_forms() {
        let answer = |out_of_steps| ChatMessage {
            chat_id: String::from("local"),
            message_id: String::from("m1"),
            author: ChatAuthor::Agent,
            text: String::from("this far"),
            run: Some(String::from("run-1")),
            out_of_steps,
            remembered: None,
            brings_back: None,
            spoken: false,
        };
        pinned(
            &answer(false),
            &json!({"chat_id": "local", "message_id": "m1", "author": "agent", "text": "this far", "run": "run-1"}),
        );
        pinned(
            &answer(true),
            &json!({"chat_id": "local", "message_id": "m1", "author": "agent", "text": "this far", "run": "run-1", "out_of_steps": true}),
        );
        pinned(
            &SuggestionOp::Keep {
                run: String::from("run-1"),
            },
            &json!({"op": "keep", "run": "run-1"}),
        );
        pinned(&SuggestionSource::Chat, &json!({"kind": "chat"}));
        // v18: the broker's notice of a memory it kept automatically names
        // it, for the app's link to forget it.
        pinned(
            &ChatMessage {
                author: ChatAuthor::System,
                run: None,
                remembered: Some(String::from("user/mem-1")),
                brings_back: Some(String::from("user/mem-0")),
                spoken: false,
                ..answer(false)
            },
            &json!({"chat_id": "local", "message_id": "m1", "author": "system", "text": "this far", "remembered": "user/mem-1", "brings_back": "user/mem-0"}),
        );
    }

    /// v31: a card kept from a chat carries where its run said it
    /// stopped, and a card without it is written as before.
    #[test]
    fn a_kept_card_carries_where_its_run_said_it_stopped() {
        let old = r#"{"suggestion_id":"idea-1","title":"Pick up where a chat stopped","summary":"make the tools","why":"You kept it.","area":"productivity","suggested_at":"2026-11-16T08:30:00Z","state":"suggested","source":{"kind":"chat"},"run":"run-1"}"#;
        let kept: Suggestion = serde_json::from_str(old).unwrap();
        assert_eq!(kept.run_said, None);
        assert_eq!(serde_json::to_string(&kept).unwrap(), old);
        let said = Suggestion {
            run_said: Some(String::from("Two tools made; the third is left.")),
            ..kept
        };
        let json = serde_json::to_string(&said).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{},"run_said":"Two tools made; the third is left."}}"#,
                old.trim_end_matches('}')
            )
        );
        assert_eq!(serde_json::from_str::<Suggestion>(&json).unwrap(), said);
        assert_eq!(PROTOCOL_VERSION, 47);
    }

    /// v50: an answered card says which run answered it and where; one
    /// answered before that was kept is written as before, and a value
    /// that isn't one is none, never a page that can't be read.
    #[test]
    fn an_answered_card_carries_where_it_was_answered() {
        let old = r#"{"suggestion_id":"idea-1","title":"A run plan","summary":"A week of short runs.","why":"You set a goal to run 5k.","area":"health","suggested_at":"2026-11-04T08:30:00Z","state":"answered","run":"run-1"}"#;
        let kept: Suggestion = serde_json::from_str(old).unwrap();
        assert_eq!(kept.answered_in, None);
        assert_eq!(serde_json::to_string(&kept).unwrap(), old);
        let with =
            |value: &str| format!(r#"{},"answered_in":{value}}}"#, old.trim_end_matches('}'));
        let json = with(r#"{"run":"run-2","chat_id":"local"}"#);
        let answered: Suggestion = serde_json::from_str(&json).unwrap();
        assert_eq!(
            answered.answered_in,
            Some(AnsweredIn {
                run: String::from("run-2"),
                chat_id: String::from("local"),
            })
        );
        assert_eq!(serde_json::to_string(&answered).unwrap(), json);
        for wrong in [
            "7",
            r#""run-2""#,
            r#"{"run":"run-2"}"#,
            r#"{"run":7,"chat_id":"local"}"#,
            "null",
        ] {
            let read: Suggestion = serde_json::from_str(&with(wrong)).unwrap();
            assert_eq!(read, kept, "{wrong}");
        }
    }
}
