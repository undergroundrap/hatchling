//! Subagent delegation: the protocol for bounded child agents,
//! and the activity events their lifecycle emits.
//!
//! A subagent is not a second agent with ambient authority. It is a
//! scoped execution context the broker starts for a parent session:
//!
//! - **its own cell**: a broker-spawned run cell with its own socket,
//!   never the parent's cell and never a bare process;
//! - **narrowed grants**: what the parent asks to delegate, which must be
//!   a subset of what the parent itself holds (narrowing only);
//! - **budget drawn from the parent**: steps allocated to a child are
//!   spent at allocation, used or not (no refunds, so no laundering
//!   budget through serial children);
//! - **a report back, not a stream**: the parent sees the child's typed
//!   report, never its tool calls.
//!
//! # Raising the depth (threat note)
//!
//! [`MAX_DEPTH`] is 1: a child cannot spawn a child. The bound is
//! structural (a child's session refuses every spawn), not advisory. It
//! must not be raised without answering, for every level:
//!
//! - **Transitive narrowing.** A grandchild's grants must be a subset of
//!   its parent's *delegated* grants, not of the root's: each level
//!   checks against the session it is spawned from, so a child cannot
//!   hand its own child something it was never given.
//! - **Transitive budget monotonicity.** A child's allocation must be
//!   drawn from its own ledger, which is itself a spent allocation of its
//!   parent's. No level may refund upward, and the root's total spend
//!   bounds the whole tree.
//! - **The orphan rule, recursively.** A child's death must reap its
//!   children before its own report is final, so no descendant outlives
//!   the root's run, however the chain ends (finish, kill, timeout).
//! - **Accountability.** Every level's brief hash is logged with its
//!   result hash, so data smuggled down a chain and back up leaves a
//!   trail at each hop, not only at the root.
//!
//! If raising the constant does not require answering these, the bound
//! was theater.

use serde::{Deserialize, Serialize};

use crate::messages::ScheduleGrant;
use crate::run_record::Did;
use crate::ui::{ApiOutcome, ApiRequest};

/// The deepest a subagent may sit: 1, so a child cannot spawn a child.
pub const MAX_DEPTH: u8 = 1;

/// The longest brief a child may be given, in bytes.
pub const MAX_BRIEF_BYTES: usize = 4096;

/// The most steps one child may be allocated.
pub const MAX_CHILD_STEPS: u32 = 32;

/// The most steps all of one parent session's children may be allocated,
/// together. Allocation is spend: this only ever fills.
pub const MAX_LEDGER_STEPS: u32 = 64;

/// The most children one parent session may spawn.
pub const MAX_CHILDREN: u32 = 8;

/// The longest reason a parent may give for a kill, in bytes.
pub const MAX_REASON_BYTES: usize = 256;

/// The reason recorded for a child killed because its parent's run
/// ended: the orphan rule.
pub const ORPHANED: &str = "the parent's run ended";

/// A subagent operation, from a parent session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum SubagentOp {
    /// Start a child on `task`, with `budget` steps drawn from the
    /// parent's and `capabilities` narrowed from the parent's grants.
    #[serde(rename = "spawn")]
    Spawn {
        /// The brief. Untrusted text: it enters the child below its
        /// system prompt, as the child's task.
        task: String,
        /// Steps allocated to the child, spent at allocation.
        budget: u32,
        /// What the child may use: a subset of the parent's grants.
        capabilities: Vec<ScheduleGrant>,
    },
    /// Wait for a child to end, and take its report.
    #[serde(rename = "wait")]
    Wait {
        /// The child id `Spawn` returned.
        child: String,
    },
    /// Kill a running child.
    #[serde(rename = "kill")]
    Kill {
        /// The child id `Spawn` returned.
        child: String,
        /// Why, for the activity record.
        reason: String,
    },
}

/// The broker's reply to one [`SubagentOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum SubagentResult {
    /// The child was admitted and started.
    #[serde(rename = "spawned")]
    Spawned {
        /// The child's id: its run cell's.
        child: String,
        /// SHA-256 of the brief, logged with the child's result.
        brief_hash: String,
        /// The steps allocated, now spent from the parent's ledger.
        budget: u32,
        /// The grants the child was actually given.
        capabilities: Vec<ScheduleGrant>,
    },
    /// The child ended: its report.
    #[serde(rename = "report")]
    Report(ChildReport),
    /// The op was refused, for a reason in the request itself.
    #[serde(rename = "refused")]
    Refused {
        /// Why.
        reason: SubagentRefusal,
    },
    /// The broker could not complete the op. Opaque by design.
    #[serde(rename = "subagent-error")]
    SubagentError,
}

/// Why a subagent op was refused.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum SubagentRefusal {
    /// This session is itself a subagent: depth is bounded at
    /// [`MAX_DEPTH`].
    #[serde(rename = "too-deep")]
    TooDeep,
    /// A requested capability is not one the parent holds.
    #[serde(rename = "exceeds-grants")]
    ExceedsGrants,
    /// The budget is zero or over [`MAX_CHILD_STEPS`].
    #[serde(rename = "bad-budget")]
    BadBudget,
    /// The brief is empty or over [`MAX_BRIEF_BYTES`], or the kill
    /// reason is over [`MAX_REASON_BYTES`].
    #[serde(rename = "bad-task")]
    BadTask,
    /// The parent's ledger cannot cover the budget, or it has spawned
    /// [`MAX_CHILDREN`] already. Nothing is ever refunded.
    #[serde(rename = "ledger-spent")]
    LedgerSpent,
    /// This broker cannot start children (no run environment).
    #[serde(rename = "unavailable")]
    Unavailable,
    /// No child of this session has that id, or its report was taken.
    #[serde(rename = "unknown-child")]
    UnknownChild,
}

/// A child's report to its parent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChildReport {
    /// The child.
    pub child: String,
    /// The steps it spent, at most its budget.
    pub steps_spent: u32,
    /// How it ended.
    pub outcome: ChildOutcome,
}

/// How a child ended.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome")]
pub enum ChildOutcome {
    /// It returned normally.
    #[serde(rename = "finished")]
    Finished {
        /// Whether it completed its brief.
        verdict: ChildVerdict,
        /// Its answer, withheld if it would expose a secret.
        answer: String,
        /// SHA-256 of the answer as the child returned it.
        result_hash: String,
    },
    /// Its parent killed it.
    #[serde(rename = "killed")]
    Killed {
        /// The parent's reason.
        reason: String,
        /// What it had produced when it died, if anything.
        partial: Option<String>,
        /// SHA-256 of that partial result.
        partial_hash: Option<String>,
    },
    /// It died, or timed out, on its own.
    #[serde(rename = "failed")]
    Failed {
        /// The typed failure.
        failure: ChildFailure,
        /// Detail, with nothing secret in it.
        detail: String,
    },
}

/// Whether a child completed its brief.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChildVerdict {
    /// It did.
    Ok,
    /// It returned, but not everything the brief asked for.
    Partial,
}

/// Why a child failed on its own.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChildFailure {
    /// It ran past the run time bound.
    Timeout,
    /// Its cell failed, or it ended without a report.
    CellFailed,
    /// It used up its step budget without finishing.
    BudgetExhausted,
}

/// What a child agent prints as its run's output when it runs as a
/// subagent: its own account of how it ended.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "status")]
pub enum ChildEnvelope {
    /// The loop finished with an answer.
    #[serde(rename = "done")]
    Done {
        /// Whether the brief was completed.
        verdict: ChildVerdict,
        /// The final answer.
        answer: String,
        /// Steps the loop took.
        steps: u32,
    },
    /// The loop ended without an answer.
    #[serde(rename = "failed")]
    Failed {
        /// The typed failure.
        failure: ChildFailure,
        /// Steps the loop took.
        steps: u32,
    },
}

/// One activity event (the activity-monitor contract, v0.1: the subagent
/// lifecycle, and from the local API's calls). Field names and
/// value strings are the contract's.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivityEvent {
    /// Unique per event.
    pub event_id: String,
    /// When, RFC 3339.
    pub ts: String,
    /// The parent run that owns the activity thread.
    pub run_id: String,
    /// What happened.
    #[serde(flatten)]
    pub kind: SubagentEvent,
}

/// Whether `count` is zero: a count serialized only when there is one.
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
pub(crate) const fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// The activity events: the subagent lifecycle, and the local API's
/// calls.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event")]
pub enum SubagentEvent {
    /// The broker admitted a child.
    #[serde(rename = "subagent_spawned")]
    Spawned {
        /// The child's id: its lane.
        child_id: String,
        /// The parent run.
        parent_run_id: String,
        /// SHA-256 of the exact brief.
        task_brief_hash: String,
        /// Steps allocated, spent at allocation.
        budget_steps: u64,
        /// The narrowed grants actually given.
        capabilities: Vec<String>,
        /// The child's depth.
        depth: u8,
    },
    /// An observable milestone of a child. Best-effort: v0.1 emits none.
    #[serde(rename = "subagent_progress")]
    Progress {
        /// The child.
        child_id: String,
        /// The milestone, already redacted.
        note: String,
        /// Cumulative.
        steps_spent: u64,
    },
    /// A child returned normally.
    #[serde(rename = "subagent_finished")]
    Finished {
        /// The child.
        child_id: String,
        /// SHA-256 of the result, logged next to the brief hash.
        result_hash: String,
        /// Final, at most the budget.
        steps_spent: u64,
        /// Whether it completed its brief.
        verdict: ChildVerdict,
    },
    /// The parent killed a child.
    #[serde(rename = "subagent_killed")]
    Killed {
        /// The child.
        child_id: String,
        /// The parent's reason.
        reason: String,
        /// SHA-256 of the child's partial result, when one exists.
        partial_result_hash: Option<String>,
        /// Steps spent.
        steps_spent: u64,
    },
    /// A child died or timed out on its own.
    #[serde(rename = "subagent_failed")]
    Failed {
        /// The child.
        child_id: String,
        /// The typed failure.
        failure: ChildFailure,
        /// Detail, redacted.
        detail: String,
        /// Steps spent.
        steps_spent: u64,
    },
    /// One call on the local API: who called, with which
    /// grants, what kind of request, and whether the API served it. The
    /// request's content is never recorded.
    #[serde(rename = "api_call")]
    ApiCall {
        /// The caller, as its provider names it.
        caller: String,
        /// The caller's grants, as labels.
        capabilities: Vec<String>,
        /// What kind of request it was.
        request: ApiRequest,
        /// Whether the API served it or refused it.
        outcome: ApiOutcome,
    },
    /// One run of an external coding harness: which harness,
    /// pinned to the exact binary that ran, the brief it was given (by
    /// hash, never its text), how the run ended, and how many files it
    /// changed.
    #[serde(rename = "harness_run")]
    HarnessRun {
        /// The harness skill's name, e.g. `claude-code`.
        harness: String,
        /// SHA-256 of the harness binary that ran: its pinned identity.
        binary_sha256: String,
        /// SHA-256 of the exact brief.
        brief_sha256: String,
        /// How the run ended.
        outcome: HarnessOutcome,
        /// Files the run changed, added or removed.
        files_changed: u32,
        /// What a real CLI sent through its relay: absent for a
        /// harness that ran offline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<HarnessNetworkUse>,
    },
    /// What one agent session did, as the broker served it: each tool it
    /// used and how each use ended, and its model calls. Written when the
    /// session ends, by the broker, never from what the agent says it
    /// did; never what a call carried.
    #[serde(rename = "run_summary")]
    RunSummary {
        /// The session's cell.
        cell_id: String,
        /// Whether it was a chat run, answering the owner: otherwise
        /// background work.
        chat: bool,
        /// Each tool it used, in the order first used.
        tools: Vec<ToolTally>,
        /// The skills it was told of as the owner enabled them, by name
        /// (v44, WO-069), in the order told, at most 64: never what their
        /// descriptions say. Empty when it was told of none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skills: Vec<String>,
        /// Why uses were refused or failed, in the broker's own words
        /// (v20, #834): each reason once per tool, at most
        /// [`MAX_REFUSALS`], never what a call carried. Empty when the
        /// broker had none to give.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refusals: Vec<ToolRefusal>,
        /// Model calls answered.
        model_calls: u32,
        /// Model calls the broker held back: a usage limit reached, the
        /// limits or their count unreadable, or the run's token budget
        /// spent.
        model_calls_refused: u32,
        /// Tokens the largest model call read: how full the model's
        /// context got.
        peak_input_tokens: u64,
        /// Tokens the model wrote, over the session.
        output_tokens: u64,
        /// Model calls the agent sent with its model's thinking turned off
        /// after an earlier call in the session went with it on (v26,
        /// #876): Hatchling's fallback for a model that put its whole
        /// answer in its thinking. Never the owner's setting, which turns
        /// thinking off from the first call. What those calls wrote was
        /// written without thinking, and the owner is told.
        #[serde(default, skip_serializing_if = "is_zero")]
        thinking_off: u32,
        /// How many of the owner's earlier messages its searches were given
        /// (v50, WO-081), as the broker counted them: never what they say.
        #[serde(default, skip_serializing_if = "is_zero")]
        said: u32,
        /// How many pieces of the agent's own earlier answers its searches
        /// were given beside those (v50, #1494): never what they say.
        #[serde(default, skip_serializing_if = "is_zero")]
        answers: u32,
        /// The chats those were answered in, each once (v50, #1494): `local`
        /// for the main one, and otherwise a chat's id. Never a name.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answered_in: Vec<String>,
        /// The chats besides its own that it was given something from (v50,
        /// #1494), which its owner lets it read: each once, `shared` for
        /// what the shared ones remember, and otherwise a chat's id. Never a
        /// name, or what it was.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        looked_in: Vec<String>,
        /// What it did outside itself, counted from the broker's record of
        /// it (v49, WO-053), its subagents' part with it: never which file
        /// or command. Left out when it did none of it.
        #[serde(default, skip_serializing_if = "Did::is_none")]
        did: Did,
        /// The model's context window in tokens: the one the model's
        /// server says it gives the model (Ollama does), else the one the
        /// operator declared. What the largest call is measured against;
        /// `None` when neither is known.
        #[serde(default)]
        context_window: Option<u32>,
        /// Bytes of the model that ran from the computer's own memory, on
        /// its CPU, when the session ended, as the model's server says
        /// (Ollama does): answers are slower for it. `None` when the
        /// server doesn't say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_on_cpu: Option<u64>,
        /// Whether the computer was low on memory when the session ended:
        /// less than a tenth of it free.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        memory_low: bool,
        /// The model, as the broker's settings name it (WO-056, v16);
        /// `None` when they don't.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The chat the run answered (WO-056, v16), so the meter shows the
        /// chat in view; `None` for background work.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
        /// What filled the largest call's prompt (WO-056, v16): its
        /// server's count split by the bytes of each part of the request
        /// the broker forwarded. The parts sum to `peak_input_tokens`;
        /// `None` without a model call the broker could read.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_parts: Option<Box<ContextParts>>,
    },
    /// A file the owner began sending into the Room's inbox (WO-041),
    /// once it ended: the inbox's name for it, its size, and how it
    /// ended. Never what it holds, the owner's name for it, or a path.
    #[serde(rename = "file_in")]
    FileIn {
        /// Its name in the inbox: none when it wasn't put, it isn't known
        /// whether it was, or that name holds a secret or couldn't be
        /// checked for one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Its size.
        bytes: u64,
        /// How it ended. One that waited for the owner's yes and wasn't given
        /// is `abandoned`: nothing was put.
        ended: FileInEnded,
        /// Who said so, of a file that waited for the owner's yes (v50): none
        /// for one that never waited.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered: Option<FileAnswer>,
        /// The broker's id for it, where it waited (v50): so one told twice is
        /// known for the same.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upload_id: Option<String>,
    },
    /// A file the agent began handing its owner (WO-041), once it ended:
    /// the broker's name for it, its size, and how it ended. Never what
    /// it holds, or its path in the Room.
    #[serde(rename = "file_out")]
    FileOut {
        /// The broker's name for it: none unless it was checked and found
        /// to hold no secret.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Its size: 0 when it was never read out.
        bytes: u64,
        /// How it ended.
        ended: FileOutEnded,
        /// A folder's count of files, once it is kept (v8, WO-043): none
        /// for a file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<u32>,
    },
    /// A chat run Hatchling stopped while it answered, found as Hatchling
    /// came back (v45, WO-044): the event's run is that run, and its time
    /// when Hatchling came back. How many of its commands were lost, never
    /// what they were.
    #[serde(rename = "run_interrupted")]
    RunInterrupted {
        /// Its commands still running, or starting, when Hatchling stopped.
        lost: u32,
    },
    /// A call with the agent, once it ended (v50, WO-049): how long it was.
    /// Never what was said in it, or any sound.
    #[serde(rename = "called")]
    Called {
        /// Its length, in seconds.
        seconds: u64,
    },
    /// An approved script was run on its schedule by the broker, with no
    /// agent, or couldn't be (v50, WO-079). Never its text, its name, or
    /// what it printed.
    #[serde(rename = "script_ran")]
    ScriptRan {
        /// Its schedule.
        schedule_id: String,
        /// The SHA-256 of the approved copy.
        sha256: String,
        /// How it went.
        ran: crate::ScriptRan,
    },
    /// The owner stopped this run of a schedule while it went on, or its
    /// schedule was removed (UI v52, #1584): nothing it said after that is
    /// delivered.
    #[serde(rename = "run_stopped")]
    RunStopped {
        /// Its schedule.
        schedule_id: String,
        /// Whether it ended because its schedule was removed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        removed: bool,
    },
}

/// How a file the agent began handing its owner ended.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FileOutEnded {
    /// It was kept in the Library, and offered to the owner.
    Offered,
    /// It held a secret the broker keeps: nothing was kept, and handing
    /// files over is off for the conversation.
    Withheld,
    /// It couldn't be checked: nothing was kept, and nothing turned off.
    Unchecked,
    /// It was refused before it could be checked, or kept: not a file
    /// the Room hands over, a name that can't be one, a Library full, a
    /// conversation that has handed over as many as it may or is off.
    Refused,
}

/// How a file sent into the Room's inbox ended.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FileInEnded {
    /// It was put.
    Placed,
    /// The inbox refused it.
    Refused,
    /// It isn't known whether it was put: the spawner didn't answer.
    Unknown,
    /// It was let go before it was whole: a part out of step, an end
    /// short of its size, its turn taken while it was idle, or its
    /// connection closed. Nothing was put.
    Abandoned,
}

/// Whose word a file that waited for the owner's yes ended by.
///
/// A field beside [`FileInEnded`] and no new ending of it: a Hatchling that
/// doesn't know it passes over the field, and still reads the line.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FileAnswer {
    /// The owner's yes.
    Yes,
    /// The owner's no.
    No,
    /// Nobody's: they didn't answer in at least seven days.
    Nobody,
}

/// A tool an agent session used, named by what it does: never by what it
/// carried.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ToolUse {
    /// Read the owner's goals or their tracking.
    GoalsRead,
    /// Set, changed or closed a goal, or added to its tracking.
    GoalsWrite,
    /// Recalled what's kept in memory.
    MemoryRecall,
    /// Asked the owner to keep something in memory.
    MemoryPropose,
    /// Wrote to or removed from memory.
    MemoryWrite,
    /// Listed scheduled work.
    ScheduleRead,
    /// Created, changed or cancelled scheduled work.
    ScheduleWrite,
    /// Asked the owner to schedule something.
    SchedulePropose,
    /// Created or cancelled a hook.
    Hook,
    /// Suggested an idea for the owner's Ideas page.
    IdeaSuggest,
    /// Searched the web.
    WebSearch,
    /// Read a web page.
    WebPage,
    /// Used the browser.
    Browser,
    /// Read messages, or the accounts they come from.
    MessageRead,
    /// Sent a message.
    MessageSend,
    /// Started or managed a subagent.
    Subagent,
    /// Ran a skill.
    Skill,
    /// Used the vault: in a record from before v46, as no tool does now.
    Vault,
    /// Built, delivered or worked on an artifact or an idea for one.
    Artifact,
    /// Used a shared space.
    Space,
    /// Sent a request through the egress that isn't a model call.
    Network,
    /// Ran a command in its own computer, asked after or stopped one, or
    /// read, searched, wrote or edited its files.
    Room,
}

/// What filled a model call's prompt (WO-056).
///
/// Its server's count of it, split by the size of each part of the request
/// the broker forwarded. Each part is about right; their sum is the
/// server's count exactly.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContextParts {
    /// The instructions: the system messages.
    pub system: u64,
    /// The tools' definitions.
    pub tools: u64,
    /// The memory the run was given.
    pub memory: u64,
    /// Everything else: the conversation, tool calls and their results.
    pub conversation: u64,
}

/// How often a session used one tool, by how each use ended.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolTally {
    /// The tool.
    pub tool: ToolUse,
    /// Uses it answered.
    pub done: u32,
    /// Uses it put to the owner, to approve or answer.
    pub asked: u32,
    /// Uses it refused: no grant, a limit, or the owner said no.
    pub refused: u32,
    /// Uses that failed.
    pub failed: u32,
}

/// Why one of a session's uses of a tool was refused or failed, in the
/// broker's own words (v20, #834): never what the call carried.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolRefusal {
    /// The tool.
    pub tool: ToolUse,
    /// Why, as the broker says it: at most [`MAX_REFUSAL_BYTES`].
    pub reason: String,
}

/// The most refusal reasons a run's summary holds.
pub const MAX_REFUSALS: usize = 8;

/// The most bytes of one refusal's reason.
pub const MAX_REFUSAL_BYTES: usize = 200;

/// What a real CLI's run sent through its relay. Its requests
/// are not confirmed one by one: they go to its vendor's API and nowhere
/// else, and are counted here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HarnessNetworkUse {
    /// The vendor destination, `host:port`.
    pub destination: String,
    /// Requests the relay forwarded to it.
    pub requests: u32,
    /// Requests the relay answered itself and never forwarded.
    pub refused: u32,
}

/// How a harness run ended.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HarnessOutcome {
    /// The harness finished its task.
    Done,
    /// The harness stopped to ask a question; its answer comes in the
    /// next brief.
    NeedsClarification,
    /// The harness exited with a failure, or wrote more than it may.
    Failed,
    /// The harness ran out of time and was killed.
    TimedOut,
    /// Hatchling refused the run before it started: a bad brief, or a
    /// harness binary that is not the pinned one.
    Refused,
}

/// A grant's label in an activity event: its kind and fields, joined
/// with `:`.
#[must_use]
pub fn grant_label(grant: &ScheduleGrant) -> String {
    match grant {
        ScheduleGrant::Vault { action, name } => format!("vault:{action}:{name}"),
        ScheduleGrant::Egress { destination } => format!("egress:{destination}"),
        ScheduleGrant::Memory { scope, action } => format!("memory:{scope}:{action}"),
        ScheduleGrant::Goals { action } => format!("goals:{action}"),
        ScheduleGrant::ChannelSend { channel } => format!("channel-send:{channel}"),
    }
}

/// The grant a [`grant_label`] names, if it names one: the form a
/// model writes capabilities in when it delegates.
#[must_use]
pub fn parse_grant_label(label: &str) -> Option<ScheduleGrant> {
    let (kind, rest) = label.split_once(':')?;
    let field = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let pair = |text: &str| {
        let (first, second) = text.split_once(':')?;
        Some((field(first)?, field(second)?))
    };
    match kind {
        "vault" => pair(rest).map(|(action, name)| ScheduleGrant::Vault { action, name }),
        "egress" => field(rest).map(|destination| ScheduleGrant::Egress { destination }),
        "memory" => pair(rest).map(|(scope, action)| ScheduleGrant::Memory { scope, action }),
        "goals" => field(rest).map(|action| ScheduleGrant::Goals { action }),
        "channel-send" => field(rest).map(|channel| ScheduleGrant::ChannelSend { channel }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn wire<T: Serialize>(value: &T) -> Value {
        serde_json::to_value(value).unwrap()
    }

    fn round_trip<T>(value: &T) -> T
    where
        T: Serialize + for<'de> Deserialize<'de>,
    {
        serde_json::from_value(wire(value)).unwrap()
    }

    fn egress() -> ScheduleGrant {
        ScheduleGrant::Egress {
            destination: String::from("api.example.com:443"),
        }
    }

    /// What a run did is on the wire as its counts, left out when it did
    /// nothing outside itself, and a summary from before v49 reads as none.
    #[test]
    fn a_run_summary_says_what_the_run_did_only_when_it_did_something() {
        let summary = |did| SubagentEvent::RunSummary {
            cell_id: String::from("run-1"),
            chat: true,
            skills: Vec::new(),
            tools: Vec::new(),
            model_calls: 1,
            model_calls_refused: 0,
            refusals: Vec::new(),
            peak_input_tokens: 100,
            output_tokens: 5,
            thinking_off: 0,
            said: 0,
            did,
            context_window: None,
            model_on_cpu: None,
            memory_low: false,
            model: None,
            chat_id: None,
            context_parts: None,
            answers: 0,
            answered_in: Vec::new(),
            looked_in: Vec::new(),
        };
        let did = Did {
            files: 29,
            commands: 2,
            commands_failed: 1,
            handed_over: 3,
            more: false,
            unrun: 0,
        };
        let wire = serde_json::to_value(summary(did)).unwrap();
        assert_eq!(
            wire.get("did"),
            Some(&serde_json::json!({
                "files": 29, "commands": 2, "commands_failed": 1, "handed_over": 3
            }))
        );
        assert_eq!(
            serde_json::from_value::<SubagentEvent>(wire).unwrap(),
            summary(did)
        );
        let none = serde_json::to_value(summary(Did::default())).unwrap();
        assert_eq!(none.get("did"), None);
        assert_eq!(
            serde_json::from_value::<SubagentEvent>(none).unwrap(),
            summary(Did::default())
        );
    }

    /// A run summary's model, chat and what filled its largest prompt
    /// (WO-056, v16): on the wire when known, left out when not, and a
    /// summary from before v16 reads as none of them.
    #[test]
    fn a_run_summarys_model_chat_and_context_parts_have_their_wire_form() {
        let summary = SubagentEvent::RunSummary {
            cell_id: String::from("run-1"),
            chat: true,
            skills: Vec::new(),
            tools: Vec::new(),
            model_calls: 1,
            model_calls_refused: 0,
            refusals: Vec::new(),
            peak_input_tokens: 100,
            output_tokens: 5,
            thinking_off: 0,
            said: 0,
            did: Did::default(),
            context_window: Some(65536),
            model_on_cpu: None,
            memory_low: false,
            model: Some(String::from("gemma4:12b")),
            chat_id: Some(String::from("main")),
            context_parts: Some(Box::new(ContextParts {
                system: 30,
                tools: 20,
                memory: 10,
                conversation: 40,
            })),
            answers: 2,
            answered_in: vec![String::from("local")],
            looked_in: Vec::new(),
        };
        let wire = serde_json::json!({
            "event": "run_summary", "cell_id": "run-1", "chat": true, "tools": [],
            "model_calls": 1, "model_calls_refused": 0, "peak_input_tokens": 100,
            "output_tokens": 5, "context_window": 65536, "model": "gemma4:12b",
            "chat_id": "main",
            "context_parts": {"system": 30, "tools": 20, "memory": 10, "conversation": 40},
            "answers": 2, "answered_in": ["local"]
        });
        assert_eq!(serde_json::to_value(&summary).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<SubagentEvent>(wire.clone()).unwrap(),
            summary
        );
        let mut before = wire;
        for gone in [
            "model",
            "chat_id",
            "context_parts",
            "answers",
            "answered_in",
        ] {
            before.as_object_mut().unwrap().remove(gone);
        }
        let read = serde_json::from_value::<SubagentEvent>(before.clone()).unwrap();
        assert!(matches!(
            read,
            SubagentEvent::RunSummary {
                model: None,
                chat_id: None,
                context_parts: None,
                answers: 0,
                ..
            }
        ));
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            before,
            "none of them sent"
        );
    }

    /// v26 (#876): the calls sent with thinking turned off are on the wire
    /// when there are any, and a run summary without them reads as none.
    #[test]
    fn a_run_summarys_thinking_off_is_sent_only_when_there_is_some() {
        let summary = |thinking_off| SubagentEvent::RunSummary {
            said: 0,
            cell_id: String::from("run-1"),
            chat: true,
            skills: Vec::new(),
            tools: Vec::new(),
            model_calls: 3,
            model_calls_refused: 0,
            refusals: Vec::new(),
            peak_input_tokens: 100,
            output_tokens: 5,
            thinking_off,
            did: Did::default(),
            context_window: None,
            model_on_cpu: None,
            memory_low: false,
            model: None,
            chat_id: None,
            context_parts: None,
            answers: 0,
            answered_in: Vec::new(),
            looked_in: Vec::new(),
        };
        let wire = serde_json::to_value(summary(2)).unwrap();
        assert_eq!(wire.get("thinking_off"), Some(&serde_json::json!(2)));
        assert_eq!(
            serde_json::from_value::<SubagentEvent>(wire).unwrap(),
            summary(2)
        );
        let none = serde_json::to_value(summary(0)).unwrap();
        assert_eq!(none.get("thinking_off"), None);
        assert_eq!(
            serde_json::from_value::<SubagentEvent>(none).unwrap(),
            summary(0)
        );
    }

    /// v20 (#834): why a run's uses were refused, on the wire as a tool and
    /// the broker's reason; a summary from before v20 reads as none.
    #[test]
    fn a_run_summarys_refusals_have_their_wire_form() {
        let summary = SubagentEvent::RunSummary {
            cell_id: String::from("run-1"),
            chat: true,
            skills: Vec::new(),
            tools: vec![ToolTally {
                tool: ToolUse::MemoryPropose,
                done: 0,
                asked: 0,
                refused: 1,
                failed: 0,
            }],
            refusals: vec![ToolRefusal {
                tool: ToolUse::MemoryPropose,
                reason: String::from("it names a day relative to today"),
            }],
            model_calls: 1,
            model_calls_refused: 0,
            peak_input_tokens: 100,
            output_tokens: 5,
            thinking_off: 0,
            said: 0,
            did: Did::default(),
            context_window: None,
            model_on_cpu: None,
            memory_low: false,
            model: None,
            chat_id: None,
            context_parts: None,
            answers: 0,
            answered_in: Vec::new(),
            looked_in: Vec::new(),
        };
        let wire = serde_json::json!({
            "event": "run_summary", "cell_id": "run-1", "chat": true,
            "tools": [{"tool": "memory_propose", "done": 0, "asked": 0, "refused": 1, "failed": 0}],
            "refusals": [{"tool": "memory_propose", "reason": "it names a day relative to today"}],
            "model_calls": 1, "model_calls_refused": 0, "peak_input_tokens": 100,
            "output_tokens": 5, "context_window": null
        });
        assert_eq!(serde_json::to_value(&summary).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<SubagentEvent>(wire.clone()).unwrap(),
            summary
        );
        let mut before = wire;
        before.as_object_mut().unwrap().remove("refusals");
        assert!(matches!(
            serde_json::from_value::<SubagentEvent>(before).unwrap(),
            SubagentEvent::RunSummary { refusals, .. } if refusals.is_empty()
        ));
        assert_eq!((MAX_REFUSALS, MAX_REFUSAL_BYTES), (8, 200));
    }

    #[test]
    fn the_bounds_are_pinned() {
        assert_eq!((MAX_DEPTH, MAX_BRIEF_BYTES, MAX_CHILD_STEPS), (1, 4096, 32));
        assert_eq!(
            (MAX_LEDGER_STEPS, MAX_CHILDREN, MAX_REASON_BYTES),
            (64, 8, 256)
        );
    }

    #[test]
    fn subagent_op_wire_forms_are_pinned() {
        let spawn = SubagentOp::Spawn {
            task: String::from("summarize"),
            budget: 4,
            capabilities: vec![egress()],
        };
        assert_eq!(
            wire(&spawn),
            json!({"op": "spawn", "task": "summarize", "budget": 4,
                   "capabilities": [{"grant": "egress", "destination": "api.example.com:443"}]})
        );
        let wait = SubagentOp::Wait {
            child: String::from("run-1"),
        };
        assert_eq!(wire(&wait), json!({"op": "wait", "child": "run-1"}));
        let kill = SubagentOp::Kill {
            child: String::from("run-1"),
            reason: String::from("enough"),
        };
        assert_eq!(
            wire(&kill),
            json!({"op": "kill", "child": "run-1", "reason": "enough"})
        );
        for op in [spawn, wait, kill] {
            assert_eq!(round_trip(&op), op);
        }
    }

    #[test]
    fn subagent_result_wire_forms_are_pinned() {
        let spawned = SubagentResult::Spawned {
            child: String::from("run-1"),
            brief_hash: String::from("ab"),
            budget: 4,
            capabilities: vec![egress()],
        };
        assert_eq!(
            wire(&spawned),
            json!({"result": "spawned", "child": "run-1", "brief_hash": "ab", "budget": 4,
                   "capabilities": [{"grant": "egress", "destination": "api.example.com:443"}]})
        );
        let finished = SubagentResult::Report(ChildReport {
            child: String::from("run-1"),
            steps_spent: 2,
            outcome: ChildOutcome::Finished {
                verdict: ChildVerdict::Ok,
                answer: String::from("done"),
                result_hash: String::from("cd"),
            },
        });
        assert_eq!(
            wire(&finished),
            json!({"result": "report", "child": "run-1", "steps_spent": 2,
                   "outcome": {"outcome": "finished", "verdict": "ok", "answer": "done", "result_hash": "cd"}})
        );
        let killed = ChildOutcome::Killed {
            reason: String::from("enough"),
            partial: None,
            partial_hash: None,
        };
        assert_eq!(
            wire(&killed),
            json!({"outcome": "killed", "reason": "enough", "partial": null, "partial_hash": null})
        );
        let failed = ChildOutcome::Failed {
            failure: ChildFailure::BudgetExhausted,
            detail: String::from("d"),
        };
        assert_eq!(
            wire(&failed),
            json!({"outcome": "failed", "failure": "budget_exhausted", "detail": "d"})
        );
        let refused = SubagentResult::Refused {
            reason: SubagentRefusal::TooDeep,
        };
        assert_eq!(
            wire(&refused),
            json!({"result": "refused", "reason": "too-deep"})
        );
        assert_eq!(
            wire(&SubagentResult::SubagentError),
            json!({"result": "subagent-error"})
        );
        for result in [spawned, finished, refused, SubagentResult::SubagentError] {
            assert_eq!(round_trip(&result), result);
        }
        let reasons = [
            (SubagentRefusal::TooDeep, "too-deep"),
            (SubagentRefusal::ExceedsGrants, "exceeds-grants"),
            (SubagentRefusal::BadBudget, "bad-budget"),
            (SubagentRefusal::BadTask, "bad-task"),
            (SubagentRefusal::LedgerSpent, "ledger-spent"),
            (SubagentRefusal::Unavailable, "unavailable"),
            (SubagentRefusal::UnknownChild, "unknown-child"),
        ];
        for (reason, name) in reasons {
            assert_eq!(wire(&reason), json!(name));
        }
        for (failure, name) in [
            (ChildFailure::Timeout, "timeout"),
            (ChildFailure::CellFailed, "cell_failed"),
            (ChildFailure::BudgetExhausted, "budget_exhausted"),
        ] {
            assert_eq!(wire(&failure), json!(name));
        }
        assert_eq!(wire(&ChildVerdict::Partial), json!("partial"));
    }

    #[test]
    fn a_child_envelope_wire_form_is_pinned() {
        let done = ChildEnvelope::Done {
            verdict: ChildVerdict::Ok,
            answer: String::from("a"),
            steps: 3,
        };
        assert_eq!(
            wire(&done),
            json!({"status": "done", "verdict": "ok", "answer": "a", "steps": 3})
        );
        let failed = ChildEnvelope::Failed {
            failure: ChildFailure::BudgetExhausted,
            steps: 5,
        };
        assert_eq!(
            wire(&failed),
            json!({"status": "failed", "failure": "budget_exhausted", "steps": 5})
        );
        assert_eq!(round_trip(&done), done);
    }

    fn event(kind: SubagentEvent) -> ActivityEvent {
        ActivityEvent {
            event_id: String::from("ev-1"),
            ts: String::from("2026-10-03T12:00:00Z"),
            run_id: String::from("parent"),
            kind,
        }
    }

    /// A run's record says how the model fit when it says anything: the
    /// model's part on the CPU and low memory, each on the wire only
    /// when set.
    #[test]
    fn a_run_summary_says_how_the_model_fit() {
        let summary = event(SubagentEvent::RunSummary {
            cell_id: String::from("run-2"),
            chat: true,
            skills: Vec::new(),
            tools: Vec::new(),
            model_calls: 1,
            model_calls_refused: 0,
            refusals: Vec::new(),
            peak_input_tokens: 5400,
            output_tokens: 70,
            thinking_off: 0,
            said: 0,
            did: Did::default(),
            context_window: Some(32768),
            model_on_cpu: Some(1_200_000_000),
            memory_low: true,
            model: None,
            chat_id: None,
            context_parts: None,
            answers: 0,
            answered_in: Vec::new(),
            looked_in: Vec::new(),
        });
        assert_eq!(
            wire(&summary),
            json!({"event": "run_summary", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                   "run_id": "parent", "cell_id": "run-2", "chat": true, "tools": [],
                   "model_calls": 1, "model_calls_refused": 0,
                   "peak_input_tokens": 5400, "output_tokens": 70,
                   "context_window": 32768, "model_on_cpu": 1_200_000_000_u64,
                   "memory_low": true})
        );
        assert_eq!(round_trip(&summary), summary);
    }

    #[test]
    fn each_lifecycle_event_has_exactly_the_contracts_fields() {
        let cases = [
            (
                event(SubagentEvent::Spawned {
                    child_id: String::from("run-1"),
                    parent_run_id: String::from("parent"),
                    task_brief_hash: String::from("ab"),
                    budget_steps: 4,
                    capabilities: vec![String::from("egress:api.example.com:443")],
                    depth: 1,
                }),
                json!({"event": "subagent_spawned", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                       "run_id": "parent", "child_id": "run-1", "parent_run_id": "parent",
                       "task_brief_hash": "ab", "budget_steps": 4,
                       "capabilities": ["egress:api.example.com:443"], "depth": 1}),
            ),
            (
                event(SubagentEvent::Progress {
                    child_id: String::from("run-1"),
                    note: String::from("n"),
                    steps_spent: 1,
                }),
                json!({"event": "subagent_progress", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                       "run_id": "parent", "child_id": "run-1", "note": "n", "steps_spent": 1}),
            ),
            (
                event(SubagentEvent::Finished {
                    child_id: String::from("run-1"),
                    result_hash: String::from("cd"),
                    steps_spent: 2,
                    verdict: ChildVerdict::Ok,
                }),
                json!({"event": "subagent_finished", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                       "run_id": "parent", "child_id": "run-1", "result_hash": "cd",
                       "steps_spent": 2, "verdict": "ok"}),
            ),
            (
                event(SubagentEvent::Killed {
                    child_id: String::from("run-1"),
                    reason: String::from("enough"),
                    partial_result_hash: None,
                    steps_spent: 4,
                }),
                json!({"event": "subagent_killed", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                       "run_id": "parent", "child_id": "run-1", "reason": "enough",
                       "partial_result_hash": null, "steps_spent": 4}),
            ),
            (
                event(SubagentEvent::Failed {
                    child_id: String::from("run-1"),
                    failure: ChildFailure::Timeout,
                    detail: String::from("d"),
                    steps_spent: 4,
                }),
                json!({"event": "subagent_failed", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                       "run_id": "parent", "child_id": "run-1", "failure": "timeout",
                       "detail": "d", "steps_spent": 4}),
            ),
            (
                event(SubagentEvent::RunSummary {
                    cell_id: String::from("run-1"),
                    chat: true,
                    skills: Vec::new(),
                    tools: vec![ToolTally {
                        tool: ToolUse::GoalsRead,
                        done: 1,
                        asked: 0,
                        refused: 2,
                        failed: 0,
                    }],
                    model_calls: 3,
                    model_calls_refused: 1,
                    refusals: Vec::new(),
                    peak_input_tokens: 5400,
                    output_tokens: 700,
                    thinking_off: 0,
                    said: 0,
                    did: Did::default(),
                    context_window: Some(16384),
                    model_on_cpu: None,
                    memory_low: false,
                    model: None,
                    chat_id: None,
                    context_parts: None,
                    answers: 0,
                    answered_in: Vec::new(),
                    looked_in: Vec::new(),
                }),
                json!({"event": "run_summary", "event_id": "ev-1", "ts": "2026-10-03T12:00:00Z",
                       "run_id": "parent", "cell_id": "run-1", "chat": true,
                       "tools": [{"tool": "goals_read", "done": 1, "asked": 0, "refused": 2, "failed": 0}],
                       "model_calls": 3, "model_calls_refused": 1,
                       "peak_input_tokens": 5400, "output_tokens": 700,
                       "context_window": 16384}),
            ),
        ];
        for (event, expected) in cases {
            assert_eq!(wire(&event), expected);
            assert_eq!(round_trip(&event), event);
        }
    }

    #[test]
    fn a_grant_is_labeled_by_its_kind_and_fields() {
        let labels = [
            (
                ScheduleGrant::Vault {
                    action: String::from("fetch"),
                    name: String::from("k"),
                },
                "vault:fetch:k",
            ),
            (egress(), "egress:api.example.com:443"),
            (
                ScheduleGrant::Memory {
                    scope: String::from("user"),
                    action: String::from("recall"),
                },
                "memory:user:recall",
            ),
            (
                ScheduleGrant::Goals {
                    action: String::from("query-goals"),
                },
                "goals:query-goals",
            ),
            (
                ScheduleGrant::ChannelSend {
                    channel: String::from("local"),
                },
                "channel-send:local",
            ),
        ];
        for (grant, label) in labels {
            assert_eq!(grant_label(&grant), label);
            assert_eq!(parse_grant_label(label), Some(grant));
        }
        for bad in [
            "",
            "vault",
            "vault:",
            "vault:fetch",
            "vault:fetch:",
            "vault::k",
            "egress:",
            "memory:user",
            "memory::recall",
            "goals:",
            "channel-send:",
            "shell:rm",
        ] {
            assert_eq!(parse_grant_label(bad), None, "{bad:?}");
        }
    }
}
