//! Handshake message types: the vocabulary of the `HELLO` / `WELCOME` /
//! `REJECT` exchange.
//!
//! These are the only messages either end may send before the handshake
//! completes. The tagged JSON encoding is part of the wire contract.
//!
//! After the handshake, the session speaks [`SessionRequest`] (agent to
//! broker) and [`SessionResponse`] (broker to agent): the unified
//! post-handshake vocabulary covering egress, channel, memory, and
//! skill ops. Every op names one thing and performs one action; there is
//! no bulk operation in the vocabulary by design.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::CapabilityName;

/// A message the agent sends.
///
/// Public because the handshake protocol is a cross-crate contract: the
/// agent, the broker, and test fixtures all speak it.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "t")]
pub enum AgentMessage {
    /// Opens the handshake: protocol version plus the cell's identity.
    #[serde(rename = "hello")]
    Hello {
        /// [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION).
        v: u16,
        /// The cell the agent runs in. Informational for the broker's
        /// audit trail; identity comes from the kernel, never this field.
        cell_id: String,
    },
}

/// A message the broker may send in reply.
///
/// Public for the same reason as [`AgentMessage`].
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "t")]
pub enum BrokerMessage {
    /// Handshake accepted.
    #[serde(rename = "welcome")]
    Welcome {
        /// [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION).
        v: u16,
    },
    /// Handshake refused. The agent must not retry or downgrade.
    #[serde(rename = "reject")]
    Reject {
        /// [`PROTOCOL_VERSION`](crate::PROTOCOL_VERSION).
        v: u16,
        /// Why the broker refused.
        reason: String,
    },
}

/// A memory operation: the agent's post-handshake memory vocabulary.
///
/// Each variant names exactly one item and performs exactly one
/// action. There is deliberately no list, bulk-read, or dump variant —
/// the protocol cannot express enumeration, so a compromised agent
/// cannot bulk-read the store. The no-list rule applies by
/// analogy: scoped reads, no dumps.
///
/// Public because the memory protocol is a cross-crate contract: the
/// agent, the broker, and test fixtures all speak it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum MemoryOp {
    /// Stores `content` under (`scope`, `id`), replacing any existing
    /// value. `retention` is `keep` or `ttl-secs:<n>`: there is no
    /// default, the caller names it explicitly.
    #[serde(rename = "write")]
    Write {
        /// `user`, `project`, or `session`. The broker re-validates:
        /// the agent's bytes are never trusted.
        scope: String,
        /// The item id within the scope.
        id: String,
        /// The item content.
        content: String,
        /// Tags for scoped recall.
        tags: Vec<String>,
        /// `keep` or `ttl-secs:<n>`.
        retention: String,
    },
    /// Recalls the item stored under (`scope`, `id`).
    #[serde(rename = "recall")]
    Recall {
        /// `user`, `project`, or `session`.
        scope: String,
        /// The item id within the scope.
        id: String,
    },
    /// Recalls items under `scope` carrying `tag`, ordered by id, one
    /// page per op. Scoped, not a dump: the caller must already know the
    /// tag.
    #[serde(rename = "recall-by-tag")]
    RecallByTag {
        /// `user`, `project`, or `session`.
        scope: String,
        /// The tag to match.
        tag: String,
        /// Resume after this cursor (a memory id): the previous page's
        /// `next`. Absent for the first page.
        after: Option<String>,
    },
    /// What a run is given of the items carrying `tag` (v38, WO-048), in
    /// each of the user and project scopes it may recall: an index, one
    /// entry each, within `index_bytes`, and the items given whole within
    /// `full_bytes`. The broker reads only what it gives. It bounds both.
    #[serde(rename = "recall-budgeted")]
    RecallBudgeted {
        /// The tag to match.
        tag: String,
        /// The most the index's lines may take, in bytes.
        index_bytes: u32,
        /// The most the items given whole may take, in bytes.
        full_bytes: u32,
        /// Words to rank by (v39): a search. Without them, a run's recall
        /// is ranked by what the run is for, as the broker received it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        /// One item alone, by its id (v39): a read of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Removes the item stored under (`scope`, `id`). Idempotent:
    /// removing a missing item reports
    /// [`Removed`](MemoryResult::Removed) with `removed: false`.
    #[serde(rename = "remove")]
    Remove {
        /// `user`, `project`, or `session`.
        scope: String,
        /// The item id within the scope.
        id: String,
    },
    /// Appends `text` to the session's append-only context log.
    #[serde(rename = "context-append")]
    ContextAppend {
        /// The note to append.
        text: String,
    },
    /// Reads the session's context entries in sequence order, one page
    /// per op.
    #[serde(rename = "context-read")]
    ContextRead {
        /// Resume after this cursor (a sequence number): the previous
        /// page's `next`. Absent for the first page.
        after: Option<String>,
    },
    /// Ask the owner to keep `content` about them in their memory (v18):
    /// one line or a few, in the agent's words. Nothing is written until
    /// the owner approves it, in the app; then the broker keeps it, in the
    /// user scope, recalled into later runs. The agent never writes there
    /// itself.
    ///
    /// From v35 (WO-048) it says what kind of thing it is, and for guidance
    /// or a fact about ongoing work, why and when it applies. The broker
    /// checks each, shows them to the owner with the words, and keeps the
    /// ones they approve in the item's record.
    #[serde(rename = "propose")]
    Propose {
        /// What to keep. Untrusted text: shown to the owner as the
        /// agent's words.
        content: String,
        /// `owner` (about the owner), `guidance` (how they want the agent
        /// to work), `work` (a fact about ongoing work) or `pointer` (where
        /// something lives). Required from v35.
        /// (Not `kind`: that names the request's family on the wire.)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        memory_kind: Option<String>,
        /// Why, as the owner gave it: required for `guidance` and `work`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// When it matters: required for `guidance` and `work`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        how_to_apply: Option<String>,
        /// What it's about, in one line, for recall (v43, #1107): a run's
        /// memory index shows it in place of the first words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// A calendar day, `YYYY-MM-DD`, after which the owner is asked to
        /// confirm it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_by: Option<String>,
        /// Whether it records a settled negative (v36): a claim found
        /// untrue, something that doesn't exist, a thread closed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        absence: bool,
        /// The id of a recalled memory this corrects (v37): approved, it
        /// replaces that one, which isn't recalled any more.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supersedes: Option<String>,
    },
    /// Forget one of the owner's memories this run was given (v42,
    /// WO-068), by its id as recalled. The broker forgets it at once only
    /// for the chat's own run, in a conversation that read nothing from
    /// outside and was given no paste, when the owner's last message names
    /// it; otherwise it waits for the owner's approval. Forgotten, the
    /// owner may restore it for 30 days.
    #[serde(rename = "forget")]
    Forget {
        /// The memory, as recalled.
        id: String,
    },
}

/// The broker's reply to one [`MemoryOp`].
///
/// Mirrors the request: write ops get [`Stored`](MemoryResult::Stored),
/// recall ops get [`Item`](MemoryResult::Item) or
/// [`NotFound`](MemoryResult::NotFound).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum MemoryResult {
    /// The item was stored.
    #[serde(rename = "stored")]
    Stored,
    /// The requested item, as JSON. Exactly one item.
    #[serde(rename = "item")]
    Item {
        /// JSON-encoded memory item.
        item_json: String,
    },
    /// One page of items matching the tag, each as JSON. Scoped
    /// recall, not a dump.
    #[serde(rename = "items")]
    Items {
        /// JSON-encoded memory items.
        items_json: Vec<String>,
        /// The cursor to pass as `after` for the next page, or `None`
        /// when this page ends the result.
        next: Option<String>,
    },
    /// What a budgeted recall gives (v38).
    #[serde(rename = "recalled")]
    Recalled {
        /// The index's entries, each JSON-encoded, in the order given.
        index_json: Vec<String>,
        /// The items given whole, each JSON-encoded, in the order given.
        items_json: Vec<String>,
        /// How many recalled items are neither given whole nor listed.
        left_out: u32,
        /// The corrections of what's given that wait for the owner's
        /// approval (v41, WO-068), each JSON-encoded: the memory it would
        /// replace, and its words only when they came from the owner's own
        /// chat.
        waiting_json: Vec<String>,
        /// What the memories that are in neither are about (v44,
        /// #1108), each JSON-encoded `{"words", "count"}`: the words their
        /// lines begin with, and how many begin with them, the most first,
        /// as many as fit the index's room. One of a chat that the owner lets
        /// this one read names it as `"chat"` (v47, #1494).
        subjects_json: Vec<String>,
        /// What a search found of what the owner sent in earlier
        /// conversations (v47, WO-081): none when it was no search, or they
        /// aren't kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<SaidFound>,
        /// Those of them that aren't the run's own chat's, but were found in
        /// one its owner lets it read (v47, #1494): none when all are.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        from: Vec<FoundIn>,
    },
    /// No item is stored under the id.
    #[serde(rename = "not-found")]
    NotFound,
    /// The item was removed; `removed` reports whether one existed.
    #[serde(rename = "removed")]
    Removed {
        /// True if an item was actually removed.
        removed: bool,
    },
    /// The note was appended to the context log.
    #[serde(rename = "context-appended")]
    ContextAppended,
    /// One page of the session's context entries, each as JSON, in
    /// sequence order.
    #[serde(rename = "context-entries")]
    ContextEntries {
        /// JSON-encoded context entries.
        entries_json: Vec<String>,
        /// The cursor to pass as `after` for the next page, or `None`
        /// when this page ends the log.
        next: Option<String>,
    },
    /// The broker holds no grant for this op. Checked before the store
    /// is touched: an ungranted op never reaches the filesystem.
    #[serde(rename = "denied")]
    Denied,
    /// The memory backend failed, or the op was semantically rejected
    /// (e.g. an oversize value). Deliberately opaque.
    #[serde(rename = "memory-error")]
    MemoryError,
    /// A proposal was put to the owner (v18): nothing is kept unless they
    /// approve it.
    #[serde(rename = "proposed")]
    Proposed,
    /// A proposal was kept at once (v40, WO-057): the owner chose automatic
    /// memory, and the conversation it came from read nothing from outside,
    /// as the broker recorded it. The owner is told in the chat, and may
    /// forget it.
    #[serde(rename = "kept")]
    Kept {
        /// The kept memory's id: what a later correction names.
        id: String,
        /// The owner's own sentence, when that's what was kept, and not the
        /// words proposed (v47): they asked for it to be remembered, in a
        /// conversation that read from outside. Left out for any other.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        words: Option<String>,
    },
    /// A memory was forgotten at once (v42, WO-068), at the owner's word.
    /// They're told in the chat, and may restore it for 30 days.
    #[serde(rename = "forgotten")]
    Forgotten,
    /// The same, in a chat that may read others its owner picked (v47,
    /// #1494): nothing is forgotten there, so a run there may still be given
    /// it.
    #[serde(rename = "forgotten-here")]
    ForgottenHere {
        /// Where it still is, or something near it, each as the owner is told
        /// of it: none when it was found in none of them.
        also_in: Vec<String>,
        /// Which of them couldn't be looked through, or not all of it, so it
        /// may still be there. Left out when that's none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unread: Vec<String>,
    },
    /// A proposal wasn't put to the owner (v18): they said no to the same
    /// one already, or their requests are paused or full. `reason` says
    /// which, for the agent to tell them.
    #[serde(rename = "unasked")]
    Unasked {
        /// Why.
        reason: String,
    },
}

/// Where a recalled memory was found, when that's in a chat the owner lets
/// the run's read (#1494).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FoundIn {
    /// The memory.
    pub id: String,
    /// The chat, as the owner is told of it.
    pub chat: String,
}

/// What a search found of the owner's own earlier messages (WO-081): a
/// record of what they sent, never a request, and never their word now.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SaidFound {
    /// Whether they were searched.
    pub state: SaidState,
    /// Those in the owner's own words, the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub own: Vec<SaidHit>,
    /// Those whose words may be somebody else's, the newest first: what
    /// they pasted or quoted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pasted: Vec<SaidHit>,
    /// What the agent answered to some of those, where they were sent in
    /// another chat (v47, #1494): never the owner's word.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answered: Vec<SaidAnswer>,
    /// How many are kept that weren't searched: they went to another model
    /// server than the run's, and the owner hasn't allowed it them.
    #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
    pub held_back: u32,
    /// Whether some couldn't be read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// Whether the run has been given as much as one is in all, or has
    /// searched as often as one may: then nothing was looked at, and more
    /// may match.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spent: bool,
    /// Whether more was found than one search gives.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

/// Whether the owner's earlier messages were searched (WO-081).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SaidState {
    /// They were.
    #[default]
    Searched,
    /// They weren't: only a run answering the owner in their chat is given
    /// any.
    NotThisRun,
    /// They couldn't be read.
    Unreadable,
    /// They weren't: the search has no word to look for.
    NoWords,
}

/// One of the owner's earlier messages, as a search gives it (WO-081).
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SaidHit {
    /// What forgets it: `said/` and its number.
    pub id: String,
    /// The day they sent it, and how long ago that is, as they'd say it.
    pub day: String,
    /// Whether it was in another chat than the run's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
    /// The chat it's in, as the owner is told of it, when the run's is a
    /// separate one that they let read it (v47, #1494).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The passage found and what's around it: data.
    pub text: String,
}

impl fmt::Debug for SaidHit {
    /// Which it is, never what it says.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaidHit")
            .field("id", &self.id)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// A piece of what the agent answered to one of the owner's earlier messages
/// (#1494).
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SaidAnswer {
    /// The message's id, one of those given with it.
    pub to: String,
    /// The piece: data, and no words of the owner's.
    pub text: String,
}

impl fmt::Debug for SaidAnswer {
    /// Which it is, never what it says.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaidAnswer")
            .field("to", &self.to)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// A goals operation: the agent's post-handshake write vocabulary for
/// the goals and tracking store.
///
/// Every variant writes, and nothing else does: reads are a separate
/// session kind ([`QueryOp`]). A read-only holder — the feed — speaks a
/// vocabulary with no write in it, and no goals op can be spelled as a
/// query. Every op is bound to the broker-asserted peer uid; none names
/// a user.
///
/// Public because the goals protocol is a cross-crate contract: the
/// agent, the broker, and test fixtures all speak it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum GoalsOp {
    /// Records a new open goal the user explicitly asked for. The broker
    /// mints the id: a create never overwrites a goal.
    #[serde(rename = "goal-create")]
    GoalCreate {
        /// One-line title.
        title: String,
        /// Free-form detail; may be empty.
        detail: String,
    },
    /// Changes the title and/or detail of an open goal. At least one
    /// must be set.
    #[serde(rename = "goal-update")]
    GoalUpdate {
        /// The goal id, as minted at create.
        id: String,
        /// A new title, or `None` to keep it.
        title: Option<String>,
        /// A new detail, or `None` to keep it.
        detail: Option<String>,
    },
    /// Closes an open goal with the outcome the user named. Final: a
    /// closed goal is kept but never changes again.
    #[serde(rename = "goal-close")]
    GoalClose {
        /// The goal id.
        id: String,
        /// `achieved` or `abandoned`.
        outcome: String,
    },
    /// Appends one entry to the user's append-only tracking log.
    #[serde(rename = "tracking-append")]
    TrackingAppend {
        /// Where the report came from (`user`, `whatsapp`, …), carried
        /// verbatim as the entry's original source.
        source: String,
        /// What happened.
        text: String,
    },
}

/// The broker's reply to one [`GoalsOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum GoalsResult {
    /// The goal was recorded under the broker-minted `id`.
    #[serde(rename = "goal-created")]
    GoalCreated {
        /// The new goal's id.
        id: String,
    },
    /// The update or close was applied.
    #[serde(rename = "goal-changed")]
    GoalChanged,
    /// The user has no goal with this id.
    #[serde(rename = "goal-not-found")]
    GoalNotFound,
    /// The goal is closed and can no longer change.
    #[serde(rename = "goal-already-closed")]
    GoalAlreadyClosed,
    /// The entry was appended at sequence number `seq`.
    #[serde(rename = "tracking-appended")]
    TrackingAppended {
        /// The entry's position in the user's log.
        seq: u64,
    },
    /// The op's content was refused: an empty or oversize field, a
    /// control character, or an update that changes nothing.
    #[serde(rename = "rejected")]
    Rejected,
    /// The user is at a store bound (goals held, or tracking entries).
    #[serde(rename = "limit-reached")]
    LimitReached,
    /// The broker holds no grant for this op. Checked before the store
    /// is touched.
    #[serde(rename = "denied")]
    Denied,
    /// The store backend failed. Deliberately opaque.
    #[serde(rename = "goals-error")]
    GoalsError,
}

/// A read-scoped query: the vocabulary the feed reads through.
///
/// Every variant reads, and nothing else is expressible here: the
/// writes live in [`GoalsOp`], a different session kind. Each query
/// selects one store; every reply item is a feed item carrying its
/// provenance (which store, and its original source) from the store
/// layer.
///
/// `after` resumes a paged query past the `next` cursor of the previous
/// reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum QueryOp {
    /// The user's goals, ordered by id.
    #[serde(rename = "goals")]
    Goals {
        /// `open`, `closed`, or `any`.
        status: String,
        /// Only goals changed at or after this unix time.
        updated_since_secs: Option<u64>,
        /// Resume after this cursor (a goal id).
        after: Option<String>,
    },
    /// The user's tracking entries, in log order.
    #[serde(rename = "tracking")]
    Tracking {
        /// Only entries recorded at or after this unix time.
        since_secs: Option<u64>,
        /// Only entries recorded before this unix time.
        until_secs: Option<u64>,
        /// Only entries reported from this source.
        source: Option<String>,
        /// Resume after this cursor (a sequence number).
        after: Option<String>,
    },
    /// The user's memory items carrying `tag`, ordered by id. Tag
    /// scoped like every memory read, and gated by the memory grants.
    #[serde(rename = "memory")]
    Memory {
        /// The tag to recall.
        tag: String,
        /// Resume after this cursor (a memory id).
        after: Option<String>,
    },
}

/// The broker's reply to one [`QueryOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum QueryResult {
    /// One page of feed items, each as JSON with its provenance.
    #[serde(rename = "items")]
    Items {
        /// JSON-encoded feed items.
        items_json: Vec<String>,
        /// The cursor to pass as `after` for the next page, or `None`
        /// when this page ends the result.
        next: Option<String>,
    },
    /// The broker holds no grant for this query.
    #[serde(rename = "denied")]
    Denied,
    /// The store backend failed. Deliberately opaque.
    #[serde(rename = "query-error")]
    QueryError,
}

/// A schedule operation: the agent's vocabulary for the
/// broker-owned schedule store.
///
/// There is no list, read, or describe op: the store is broker-private,
/// and the cell never sees it, not even read-only. It creates a schedule
/// (and learns only its id) and cancels one by that id. Every op is
/// bound to the broker-asserted peer; a schedule's grants must be a
/// subset of the creator's, checked when it is created and again when
/// it fires.
///
/// Public because the schedule protocol is a cross-crate contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum ScheduleOp {
    /// Create a schedule.
    #[serde(rename = "create")]
    Create {
        /// When it fires.
        when: ScheduleSpec,
        /// The task the scheduled run is given. Untrusted text: it
        /// enters the run below the system prompt, as a user task.
        task: String,
        /// The capabilities the run may use: a subset of the creator's.
        grants: Vec<ScheduleGrant>,
        /// The channel the run's output is delivered to. Must be one the
        /// grants may send on.
        channel: String,
    },
    /// Create a feed: a schedule whose run is a digest of the
    /// user's own records, generated by the broker, read-only.
    ///
    /// There is no task and no grants field: the broker derives the read
    /// grants from `feed` (one per section), so a feed can never hold a
    /// write. They must be a subset of the creator's, as for `Create`.
    #[serde(rename = "create-feed")]
    CreateFeed {
        /// When it fires.
        when: ScheduleSpec,
        /// The channel each digest is delivered to.
        channel: String,
        /// What each digest gathers.
        feed: FeedSpec,
    },
    /// Cancel a schedule by the id `Create` returned. The owner's also
    /// removes a hook, by its id.
    #[serde(rename = "cancel")]
    Cancel {
        /// The schedule id, or the hook's.
        id: String,
    },
    /// List the schedules the caller may see, a page at a time:
    /// those whose every grant the caller holds, in id order. Read-only;
    /// nothing says how many others exist. The owner's app is also given
    /// one on hold with a grant it lacks, without that grant (v50).
    #[serde(rename = "list")]
    List {
        /// Resume after this schedule id: a previous page's `next`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// Ask for one follow-up of this run: a one-shot run of
    /// `task`, `delay_secs` from now, delivered to this run's channel.
    ///
    /// Only a scheduled or hook run's own session may ask, and only once
    /// per run. The broker knows the run's grants and its depth in the
    /// follow-up chain; the request carries neither. `grants` must be a
    /// subset of the *run's* grants, and a run at the chain's depth bound
    /// is refused.
    #[serde(rename = "followup")]
    Followup {
        /// The follow-up run's task. Untrusted text, as for `Create`.
        task: String,
        /// How long from now it fires, in seconds.
        delay_secs: u64,
        /// The capabilities it may use: a subset of this run's.
        grants: Vec<ScheduleGrant>,
    },
    /// Mark a schedule's held fire resolved: the owner's word, after
    /// looking at what it did. One of unknown outcome (WO-025), or one held
    /// because a run was stopped. The schedule resumes its
    /// cadence; a one-shot is done. Given a hook's id, a hook held because
    /// its run was stopped fires on its events again. The owner's alone.
    #[serde(rename = "resolve")]
    Resolve {
        /// The schedule id.
        id: String,
    },
    /// Run a schedule's held fire again, as a new attempt: it is due now,
    /// and runs as any fire does, under the grants the creator holds then
    /// (WO-025). The owner's alone.
    #[serde(rename = "retry")]
    Retry {
        /// The schedule id.
        id: String,
    },
    /// Mark a schedule the owner created to keep running, or not, while
    /// Hatchling is paused for their being away (v45, WO-070): a backup,
    /// say. Their own pause still pauses it. The owner's alone.
    #[serde(rename = "keep-running")]
    KeepRunning {
        /// The schedule id.
        id: String,
        /// Whether it keeps running.
        on: bool,
    },
    /// List the results that couldn't be delivered, kept for the owner, a
    /// page at a time, oldest first. The owner's alone.
    #[serde(rename = "list-parked")]
    ListParked {
        /// Resume after this parked result: a previous page's `next`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// List the hooks on hold (v50), a page at a time, in id order: each
    /// starts nothing until `Resolve` is given its id. The owner's alone.
    #[serde(rename = "list-held-hooks")]
    ListHeldHooks {
        /// Resume after this hook id: a previous page's `next`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// Dismiss a parked result, once the owner has read it. The owner's
    /// alone.
    #[serde(rename = "dismiss")]
    Dismiss {
        /// The parked result's id, as `ListParked` gave it.
        id: String,
    },
    /// Ask the owner to schedule `task` (v19): put to them in the app, and
    /// created as theirs, with the asking session's grants, only once they
    /// approve. Nothing is scheduled before.
    #[serde(rename = "propose")]
    Propose {
        /// How it repeats: `at` (once, `today HH:MM`, `tomorrow HH:MM` or
        /// `YYYY-MM-DD HH:MM`), `every` (`15m`, 1 to 59 minutes), `daily`
        /// or `weekdays` (`HH:MM`), or `cron` (five fields), on the
        /// owner's clock.
        timing: String,
        /// The timing's value.
        value: String,
        /// What should happen. Untrusted text: shown to the owner as the
        /// agent's words.
        task: String,
        /// The Python file the broker runs by itself then, in the agent's
        /// computer, with no agent (v47, WO-079): the owner is shown the
        /// whole of it, and `task` is only what it's called. For a run with
        /// its person there alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script: Option<String>,
    },
}

/// What a feed digest gathers: the user's own tuning, as rules.
///
/// Each section reads one store through the read-only query path, and
/// needs that query's grant. At least one section must be on.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FeedSpec {
    /// Goals changed in the window: `open` or `any`; absent for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goals: Option<String>,
    /// Tracking entries recorded in the window.
    #[serde(default)]
    pub tracking: bool,
    /// Only tracking entries reported from this source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracking_source: Option<String>,
    /// Memory items carrying these tags, in the user scope.
    #[serde(default)]
    pub memory_tags: Vec<String>,
    /// How far back each digest looks, in hours.
    pub lookback_hours: u32,
    /// Most items in one digest.
    pub max_items: u32,
}

/// What a hook fires on: a closed set of event sources, each
/// named by the broker when it observes the event.
///
/// There is no free-form source. A string-typed source could be claimed
/// by anything that can write text; these can only be asserted by the
/// broker code that observes them. A frame naming any other source does
/// not decode, and ends the session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "source", deny_unknown_fields)]
pub enum HookSource {
    /// A message arrived on a local channel through the broker's
    /// authenticated ingress.
    #[serde(rename = "channel-message")]
    ChannelMessage {
        /// The channel id.
        channel: String,
    },
    /// A run of one schedule finished.
    #[serde(rename = "schedule-run-finished")]
    ScheduleRunFinished {
        /// The schedule's id.
        schedule_id: String,
    },
}

impl fmt::Display for HookSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChannelMessage { channel } => write!(f, "channel-message:{channel}"),
            Self::ScheduleRunFinished { schedule_id } => {
                write!(f, "schedule-run-finished:{schedule_id}")
            }
        }
    }
}

/// A hook operation: the agent's vocabulary for the
/// broker-owned hook registry.
///
/// There is no list or read op: the registry is broker-private. Hooks are
/// created and cancelled through the peer-authorized session only, never
/// from a scheduled run's session. The owner's app lists those on hold
/// ([`ScheduleOp::ListHeldHooks`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum HookOp {
    /// Register a hook.
    #[serde(rename = "create")]
    Create {
        /// The event it fires on.
        source: HookSource,
        /// The task a hook run is given. Untrusted text.
        task: String,
        /// The capabilities a hook run may use: a subset of the
        /// creator's, checked when it is created and again when it fires.
        grants: Vec<ScheduleGrant>,
        /// The channel a hook run's output is delivered to. Must be one
        /// the grants may send on.
        channel: String,
    },
    /// Cancel a hook by the id `Create` returned.
    #[serde(rename = "cancel")]
    Cancel {
        /// The hook id.
        id: String,
    },
}

/// The broker's reply to one [`HookOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum HookResult {
    /// The hook was registered; this is its id.
    #[serde(rename = "created")]
    Created {
        /// The hook id, for `Cancel`.
        id: String,
    },
    /// The hook was cancelled.
    #[serde(rename = "cancelled")]
    Cancelled,
    /// No hook has that id.
    #[serde(rename = "not-found")]
    NotFound,
    /// The create was refused, for a reason in the request itself.
    #[serde(rename = "refused")]
    Refused {
        /// Why.
        reason: ScheduleRefusal,
    },
    /// Hooks are not available to this session, or the one it would cancel
    /// is on hold, which only the owner lets go.
    #[serde(rename = "denied")]
    Denied,
    /// The store backend failed. Deliberately opaque.
    #[serde(rename = "hook-error")]
    HookError,
}

/// When a schedule fires. Every form names an IANA timezone explicitly:
/// there is no server-local default that shifts when the host moves.
///
/// `tz` is required, in the type and in the published schema. A
/// request that leaves it out or sends `null` still decodes, with an empty
/// name, so the broker refuses it by name (`missing-timezone`) instead of
/// failing the whole frame; nothing is ever defaulted.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "every", deny_unknown_fields)]
pub enum ScheduleSpec {
    /// A five-field cron expression (`minute hour day-of-month month
    /// day-of-week`), evaluated in `tz`.
    #[serde(rename = "cron")]
    Cron {
        /// The cron expression.
        expr: String,
        /// The IANA timezone (`Europe/Berlin`).
        tz: String,
    },
    /// Once, at a local date and time (`2026-10-01T09:00`) in `tz`.
    #[serde(rename = "once")]
    Once {
        /// The local date and time.
        at: String,
        /// The IANA timezone, as for cron.
        tz: String,
    },
}

impl<'de> Deserialize<'de> for ScheduleSpec {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        WireSpec::deserialize(deserializer).map(Self::from)
    }
}

/// [`ScheduleSpec`] as it decodes: the same forms, with `tz` possibly
/// absent or `null`, which becomes the empty name the broker refuses.
#[derive(Deserialize)]
#[serde(tag = "every", deny_unknown_fields)]
enum WireSpec {
    #[serde(rename = "cron")]
    Cron {
        expr: String,
        #[serde(default)]
        tz: Option<String>,
    },
    #[serde(rename = "once")]
    Once {
        at: String,
        #[serde(default)]
        tz: Option<String>,
    },
}

impl From<WireSpec> for ScheduleSpec {
    fn from(wire: WireSpec) -> Self {
        match wire {
            WireSpec::Cron { expr, tz } => Self::Cron {
                expr,
                tz: tz.unwrap_or_default(),
            },
            WireSpec::Once { at, tz } => Self::Once {
                at,
                tz: tz.unwrap_or_default(),
            },
        }
    }
}

/// One capability a scheduled run may hold. The vocabulary mirrors the
/// broker's own grants, so "subset of the creator's" is an exact set
/// comparison.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "grant", deny_unknown_fields)]
pub enum ScheduleGrant {
    /// A vault grant: `action` on the secret `name`. Retired (#1282):
    /// read only so a schedule stored with one loads; no one holds one.
    #[serde(rename = "vault")]
    Vault {
        /// The vault action (`fetch`, `store`, `remove`).
        action: String,
        /// The secret name.
        name: String,
    },
    /// An egress grant for one `host:port` destination.
    #[serde(rename = "egress")]
    Egress {
        /// The destination.
        destination: String,
    },
    /// A memory grant: `action` in `scope`.
    #[serde(rename = "memory")]
    Memory {
        /// The memory scope (`user`, `project`, `session`).
        scope: String,
        /// The memory action.
        action: String,
    },
    /// A goals or query grant, by action name.
    #[serde(rename = "goals")]
    Goals {
        /// The action.
        action: String,
    },
    /// Sending on a channel.
    #[serde(rename = "channel-send")]
    ChannelSend {
        /// The channel id.
        channel: String,
    },
}

/// The broker's reply to one [`ScheduleOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum ScheduleResult {
    /// The schedule was stored; this is its id.
    #[serde(rename = "created")]
    Created {
        /// The schedule id, for `Cancel`.
        id: String,
    },
    /// The schedule was cancelled.
    #[serde(rename = "cancelled")]
    Cancelled,
    /// No schedule has that id.
    #[serde(rename = "not-found")]
    NotFound,
    /// One page of the schedules the caller may see.
    #[serde(rename = "listed")]
    Listed {
        /// The schedules, in id order.
        schedules: Vec<ScheduleSummary>,
        /// The `after` that resumes the list; absent on its last page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// The create was refused, for a reason in the cell's own request.
    #[serde(rename = "refused")]
    Refused {
        /// Why.
        reason: ScheduleRefusal,
    },
    /// Scheduling is not enabled on this broker, the operation is the
    /// owner's alone, or an agent would cancel a schedule that's on hold,
    /// which only the owner lets go.
    #[serde(rename = "denied")]
    Denied,
    /// The store backend failed. Deliberately opaque.
    #[serde(rename = "schedule-error")]
    ScheduleError,
    /// The schedule's held fire is marked resolved, or the held hook
    /// released.
    #[serde(rename = "resolved")]
    Resolved,
    /// The schedule's held fire is due again, as a new attempt.
    #[serde(rename = "retried")]
    Retried,
    /// One page of the parked results.
    #[serde(rename = "parked")]
    Parked {
        /// The parked results, oldest first.
        parked: Vec<ParkedSummary>,
        /// The `after` that resumes the list; absent on its last page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// One page of the hooks on hold (v50).
    #[serde(rename = "held-hooks")]
    HeldHooks {
        /// The hooks, in id order.
        hooks: Vec<HeldHook>,
        /// The `after` that resumes the list; absent on its last page.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    /// The parked result is dismissed.
    #[serde(rename = "dismissed")]
    Dismissed,
    /// The schedule keeps running while Hatchling is paused for the
    /// owner's being away, or no longer does, as `on` says (v45).
    #[serde(rename = "keeps-running")]
    KeepsRunning {
        /// Whether it keeps running.
        on: bool,
    },
    /// A proposal was put to the owner (v19): nothing is scheduled unless
    /// they approve it.
    #[serde(rename = "proposed")]
    Proposed {
        /// Its timing in words, as the owner was shown it.
        when: String,
    },
    /// A proposal wasn't put to the owner (v19): its timing doesn't read
    /// or has already passed, they said no to the same one, or their
    /// requests are paused or full.
    #[serde(rename = "unasked")]
    Unasked {
        /// Why, for the agent to tell them.
        reason: String,
    },
}

/// A result that couldn't be delivered, kept for the owner (WO-025).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ParkedSummary {
    /// Its id, for `Dismiss`.
    pub id: String,
    /// The schedule (or hook) it came from.
    pub schedule_id: String,
    /// The channel it was for.
    pub channel: String,
    /// When its fire was due, in Unix seconds.
    pub due: i64,
    /// Why it was parked.
    pub reason: String,
    /// The run's output, or what went wrong, bounded.
    pub text: String,
}

/// A schedule's fire held for the owner, until they resolve or retry it.
///
/// It's of unknown outcome, claimed or running when a broker stopped
/// (WO-025), or held because a run was stopped: see
/// [`stopped`](Self::stopped).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HeldFire {
    /// When it was due, in Unix seconds.
    pub due: i64,
    /// Whether its run had been started.
    pub started: bool,
    /// Whether it's held because a run was stopped. That's any stop, not
    /// only one for a secret: a follow-up that never started is held when
    /// the run that asked for it was stopped by the owner, by their pause
    /// or for a secret. A fire whose own run was `started` is held for a
    /// secret alone. `false` for a fire of unknown outcome.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

/// A hook on hold: a run it started was stopped for trying to send a secret
/// Hatchling keeps, and it starts nothing until the owner resolves it (v50).
///
/// Its task isn't shown, as an agent may have written it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HeldHook {
    /// Its id, for `Resolve`.
    pub id: String,
    /// The event it starts on.
    pub source: HookSource,
}

/// What a schedule list shows of one schedule: enough to inspect
/// and cancel it.
///
/// Its task text only when the owner wrote it, through the API, the
/// app or the CLI: an agent's schedule's text is untrusted run input,
/// and shown beside the owner's it would read as theirs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScheduleSummary {
    /// The id, for `Cancel`.
    pub id: String,
    /// What its runs are.
    pub kind: ScheduleKind,
    /// When it fires.
    pub when: ScheduleSpec,
    /// Where a run's output goes.
    pub channel: String,
    /// The grants a run holds.
    pub grants: Vec<ScheduleGrant>,
    /// How many more grants it has that aren't in `grants`, as the caller
    /// doesn't hold them (v50). Only the owner's app is shown such a
    /// schedule, and only while it's on hold.
    #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
    pub grants_not_shown: u32,
    /// The next fire, in Unix seconds, broker clock.
    pub next_due: i64,
    /// Its fire held for the owner, when it has one: of unknown outcome
    /// (WO-025), or held for a run that was stopped. The schedule is held
    /// until the owner resolves or retries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldFire>,
    /// The task text, for a schedule the owner created; `None` for any
    /// other (an agent's, a space's, a feed's, or one stored before
    /// the broker recorded this).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Whether the owner marked it to keep running while Hatchling is
    /// paused for their being away (v45, WO-070).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeps_running: bool,
    /// The script the owner approved, when its runs are one (v50, WO-079).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ScriptSummary>,
}

/// What a schedule list shows of a script its owner approved (v50, WO-079):
/// what the yes was for, and how it has gone since. Its text is the owner's
/// to read back by itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptSummary {
    /// The file it was taken from. What runs is the approved copy, whatever
    /// that file is now.
    pub path: String,
    /// The SHA-256 of the approved copy, in lowercase hex.
    pub sha256: String,
    /// How many bytes the approved copy has.
    pub bytes: u32,
    /// The longest a run of it may take, in seconds.
    pub limit_secs: u32,
    /// How its last run went, once it has had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<ScriptRan>,
    /// How many of its runs in a row have failed.
    #[serde(default, skip_serializing_if = "crate::subagent::is_zero")]
    pub failures: u32,
    /// Whether it's stopped: it isn't due again until the owner runs it
    /// again, with `Retry`. Three failures in a row stop it. With fewer, it
    /// came back from a backup, and they may have removed it since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
}

/// One run of an approved script (v50, WO-079).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScriptRan {
    /// When it was over, in Unix seconds, broker clock.
    pub at: i64,
    /// How it ended.
    pub end: ScriptEnd,
    /// How long it ran, in milliseconds.
    pub ran_ms: u64,
    /// How many bytes it printed.
    pub printed: u64,
}

/// How a run of an approved script ended (v50, WO-079).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "how", rename_all = "kebab-case")]
pub enum ScriptEnd {
    /// It ended well.
    Done,
    /// It ended with an exit code that says it failed.
    Exited {
        /// The code.
        code: u8,
    },
    /// Something ended it: this signal.
    Signaled {
        /// The signal.
        signal: u8,
    },
    /// It was still running at its limit, and was stopped.
    OutOfTime,
    /// The computer it ran in stopped before it was over.
    Lost,
    /// It wasn't started.
    NotStarted,
    /// It wasn't started, as something else had the computer all the while:
    /// that's no failure of its own.
    Busy,
}

impl ScriptEnd {
    /// Whether it failed: this is what stops a schedule when it goes on.
    #[must_use]
    pub const fn failed(self) -> bool {
        !matches!(self, Self::Done | Self::Busy)
    }
}

/// What a schedule's runs are.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ScheduleKind {
    /// An agent run of the schedule's task.
    #[serde(rename = "task")]
    Task,
    /// A digest the broker builds.
    #[serde(rename = "feed")]
    Feed,
}

/// Why a create was refused. Each names a fault in the request itself,
/// so saying which leaks nothing the cell did not send.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ScheduleRefusal {
    /// A requested grant is not one the creator holds.
    #[serde(rename = "exceeds-grants")]
    ExceedsGrants,
    /// No timezone was given.
    #[serde(rename = "missing-timezone")]
    MissingTimezone,
    /// The timezone is not a known IANA name.
    #[serde(rename = "unknown-timezone")]
    UnknownTimezone,
    /// The cron expression or date/time does not parse, or never fires.
    #[serde(rename = "invalid-spec")]
    InvalidSpec,
    /// A one-shot time is not in the future, or does not exist locally
    /// (inside a daylight-saving gap).
    #[serde(rename = "not-in-future")]
    NotInFuture,
    /// The grants do not include sending on the delivery channel.
    #[serde(rename = "channel-not-granted")]
    ChannelNotGranted,
    /// The task text is empty or over the bound; for a feed, its
    /// spec is unusable: no section on, an unknown goal status, a bad
    /// source label or tag, or a bound out of range.
    #[serde(rename = "bad-task")]
    BadTask,
    /// Too many grants on one schedule.
    #[serde(rename = "too-many-grants")]
    TooManyGrants,
    /// The store already holds the most schedules it keeps.
    #[serde(rename = "full")]
    Full,
    /// A hook names an event source the broker cannot authenticate: a
    /// channel without an authenticated ingress the creator reads, or
    /// a schedule that does not exist.
    #[serde(rename = "unknown-source")]
    UnknownSource,
    /// This run is already at the follow-up chain's depth bound.
    #[serde(rename = "max-followup-depth")]
    MaxFollowupDepth,
    /// This run already asked for its one follow-up.
    #[serde(rename = "followup-taken")]
    FollowupTaken,
    /// A follow-up's delay is zero or over the bound.
    #[serde(rename = "bad-delay")]
    BadDelay,
}

/// The size of one part of an egress body sent in parts: 32 KiB, which
/// base64 makes about 43 KiB, well within a frame with the message
/// around it.
pub const EGRESS_PART_BYTES: usize = 32_768;
const _: () = assert!(crate::carried::fits(
    crate::carried::base64(EGRESS_PART_BYTES),
    crate::carried::AROUND,
    crate::MAX_FRAME_BYTES
));

/// An egress operation: the agent's post-handshake outbound-network
/// request vocabulary.
///
/// The agent never touches the network directly. It presents a
/// broker-minted surrogate (see `hatchling-egress`); the broker
/// validates the surrogate, checks the destination against the
/// allowlist, swaps in the real credential, and forwards the request.
///
/// There are two ops: `MintSurrogate` (ask the broker for a surrogate
/// for a destination the peer is granted for) and `Egress` (perform a
/// request with a previously minted surrogate). Two more move a body
/// too large for one frame (v13): `Stage` sends a request body's parts
/// before its `Egress` op, and `Read` fetches an answer's body after
/// its `Ok`, a part at a time.
///
/// Public because the egress protocol is a cross-crate contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum EgressOp {
    /// Mints a surrogate for `destination`. The broker checks the
    /// peer's grant for the destination, then the egress allowlist.
    /// The surrogate is bound to (`peer_uid`, `destination`, `expiry`).
    #[serde(rename = "mint-surrogate")]
    MintSurrogate {
        /// Destination `host:port` to mint the surrogate for.
        destination: String,
        /// Time-to-live in seconds.
        ttl_secs: u64,
    },
    /// Performs an outbound request with a previously minted surrogate.
    #[serde(rename = "egress")]
    Egress {
        /// HTTP method (`GET`, `POST`, etc.).
        method: String,
        /// Destination `host:port`. Must match the surrogate's binding
        /// and the allowlist.
        destination: String,
        /// Request path, starting with `/`.
        path: String,
        /// Request headers (name, value). `Authorization` and `Host`
        /// are forbidden — they come from the swap.
        headers: Vec<(String, String)>,
        /// Request body bytes, base64-encoded: all of it, or what
        /// follows the `staged` bytes. Bounded.
        body_b64: String,
        /// The broker-minted surrogate authorizing this request.
        surrogate_b64: String,
        /// How many bytes the body begins with, sent before this op in
        /// `Stage` parts (v13); 0 when `body_b64` is all of it. The
        /// broker refuses the request if its stage holds a different
        /// count, and empties the stage either way.
        #[serde(default)]
        staged: u64,
    },
    /// Adds a part of a request body to the session's stage (v13), for
    /// an `Egress` op to send. The stage holds at most the egress
    /// proxy's request bound.
    #[serde(rename = "stage")]
    Stage {
        /// The part, base64-encoded: at most [`EGRESS_PART_BYTES`] bytes.
        part_b64: String,
    },
    /// Reads the next part of the body the broker holds from the last
    /// `Ok` answer (v13): what its `more` said was left.
    #[serde(rename = "read")]
    Read {},
}

/// The broker's reply to one [`EgressOp`].
///
/// Replies are per-operation. Failures that would leak internals
/// collapse to opaque variants: the agent learns that the op failed,
/// not why.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "r")]
pub enum EgressResult {
    /// A surrogate was minted.
    #[serde(rename = "surrogate")]
    Surrogate {
        /// The broker-minted surrogate, base64-encoded.
        surrogate_b64: String,
    },
    /// The egress request was forwarded; this is the bounded upstream
    /// response.
    #[serde(rename = "ok")]
    Ok {
        /// HTTP status code.
        status: u16,
        /// Response headers.
        headers: Vec<(String, String)>,
        /// Response body, base64-encoded, capped: all of it, or nothing
        /// when `more` says the broker holds it.
        body_b64: String,
        /// Bytes of the body the broker holds, because the whole answer
        /// wouldn't fit one frame (v13): read them with `Read` ops. 0
        /// when `body_b64` is all of it.
        #[serde(default)]
        more: u64,
    },
    /// A part was added to the stage (v13): how many bytes it holds now.
    #[serde(rename = "staged")]
    Staged {
        /// Bytes on the stage, this part included.
        held: u64,
    },
    /// The next part of a held answer's body (v13).
    #[serde(rename = "part")]
    Part {
        /// The part, base64-encoded: at most [`EGRESS_PART_BYTES`] bytes.
        body_b64: String,
        /// Bytes still held after this part; 0 when it ends the body.
        more: u64,
    },
    /// The op was denied: no grant, not on the allowlist, invalid
    /// surrogate, or no credential configured. The agent learns nothing
    /// beyond "no".
    #[serde(rename = "denied")]
    Denied,
    /// The upstream request failed, or the response was too large; or,
    /// for a body in parts, the stage would pass its bound, an `Egress`
    /// op's `staged` doesn't match it, or there is no part to read.
    /// Deliberately opaque.
    #[serde(rename = "egress-error")]
    EgressError,
}

/// A post-handshake session request: an egress op, a channel op, and so
/// on, one kind per family.
///
/// The `kind` tag discriminates: `egress` frames carry an [`EgressOp`],
/// `channel` frames carry a [`ChannelOp`]. Unknown kinds, `vault` among
/// them since v46, are protocol violations: the session ends, unknown
/// traffic is never acted on.
///
/// Public because the session protocol is a cross-crate contract.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind")]
pub enum SessionRequest {
    /// An egress operation.
    #[serde(rename = "egress")]
    Egress(EgressOp),
    /// A channel operation.
    #[serde(rename = "channel")]
    Channel(ChannelOp),
    /// A memory operation.
    #[serde(rename = "memory")]
    Memory(MemoryOp),
    /// A skill operation.
    #[serde(rename = "skill")]
    Skill(SkillOp),
    /// A goals or tracking write.
    #[serde(rename = "goals")]
    Goals(GoalsOp),
    /// A read-scoped query over goals, tracking, and memory.
    #[serde(rename = "query")]
    Query(QueryOp),
    /// A schedule operation.
    #[serde(rename = "schedule")]
    Schedule(ScheduleOp),
    /// A hook operation.
    #[serde(rename = "hook")]
    Hook(HookOp),
    /// An artifact operation.
    #[serde(rename = "artifact")]
    Artifact(ArtifactOp),
    /// A space operation.
    #[serde(rename = "space")]
    Space(SpaceOp),
    /// A subagent operation.
    #[serde(rename = "subagent")]
    Subagent(crate::subagent::SubagentOp),
    /// A web operation (WO-028).
    #[serde(rename = "web")]
    Web(WebOp),
    /// A browser operation (WO-029).
    #[serde(rename = "browser")]
    Browser(BrowserOp),
    /// A suggestion for the owner's Ideas page (v20).
    #[serde(rename = "suggest")]
    Suggest(SuggestOp),
    /// A command in the agent's own computer, the Room (v21).
    #[serde(rename = "room")]
    Room(RoomOp),
    /// What a chat run asks of the conversation it is answering in (v24).
    #[serde(rename = "chat")]
    Chat(ChatOp),
}

/// The broker's reply to one [`SessionRequest`].
///
/// Mirrors the request kind: egress ops get [`EgressResult`], channel
/// ops get [`ChannelResult`].
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind")]
pub enum SessionResponse {
    /// Reply to an egress op.
    #[serde(rename = "egress")]
    Egress(EgressResult),
    /// Reply to a channel op.
    #[serde(rename = "channel")]
    Channel(ChannelResult),
    /// Reply to a memory op.
    #[serde(rename = "memory")]
    Memory(MemoryResult),
    /// Reply to a skill op.
    #[serde(rename = "skill")]
    Skill(SkillResult),
    /// Reply to a goals op.
    #[serde(rename = "goals")]
    Goals(GoalsResult),
    /// Reply to a query.
    #[serde(rename = "query")]
    Query(QueryResult),
    /// Reply to a schedule op.
    #[serde(rename = "schedule")]
    Schedule(ScheduleResult),
    /// Reply to a hook op.
    #[serde(rename = "hook")]
    Hook(HookResult),
    /// Reply to an artifact op.
    #[serde(rename = "artifact")]
    Artifact(ArtifactResult),
    /// Reply to a space op.
    #[serde(rename = "space")]
    Space(SpaceResult),
    /// Reply to a subagent op.
    #[serde(rename = "subagent")]
    Subagent(crate::subagent::SubagentResult),
    /// Reply to a web op.
    #[serde(rename = "web")]
    Web(WebResult),
    /// Reply to a browser op.
    #[serde(rename = "browser")]
    Browser(BrowserResult),
    /// Reply to a suggestion (v20).
    #[serde(rename = "suggest")]
    Suggest(SuggestResult),
    /// Reply to a Room op (v21).
    #[serde(rename = "room")]
    Room(RoomResult),
    /// Reply to a chat op (v24).
    #[serde(rename = "chat")]
    Chat(ChatResult),
}

/// A Room operation (v21): a command run in the agent's own computer, or
/// (v22) a page of a file read there.
///
/// The Room has no network, and none of the owner's files but what is in
/// its own workspace. A command is a program and its arguments, as they
/// are: no shell reads them. Only a session with its person there (a chat)
/// may ask, and it may ask after and stop only what it ran itself.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum RoomOp {
    /// Run a command, and wait a while for it to end.
    #[serde(rename = "run")]
    Run {
        /// The program, named plainly or by its absolute path in the Room,
        /// and its arguments.
        argv: Vec<String>,
        /// The directory it starts in: the workspace when none is named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
        /// What it reads on its standard input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<String>,
        /// How long to wait for it to end, in seconds: [`ROOM_WAIT_SECS`]
        /// when none is named, and never more than [`ROOM_WAIT_MAX_SECS`].
        /// It waits for a place first when the Room runs as many as it
        /// may. One still running then is answered as running, and goes
        /// on; one still without a place failed, and never starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_secs: Option<u32>,
        /// How long it may run, in seconds, before it is stopped: the
        /// Room's ordinary limit when none is named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit_secs: Option<u32>,
    },
    /// Ask how a command this session ran is, waiting a while for it to
    /// end.
    #[serde(rename = "job")]
    Job {
        /// The command's name, as [`RoomResult::Running`] gave it.
        job: String,
        /// How long to wait for it to end, in seconds, as for a run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_secs: Option<u32>,
    },
    /// Stop a command this session ran: everything it started is ended.
    #[serde(rename = "stop")]
    Stop {
        /// The command's name.
        job: String,
    },
    /// Read a page of a file (v22): some of its lines, whole. The Room's
    /// supervisor reads it, and no command is run.
    #[serde(rename = "read")]
    Read {
        /// The file: its absolute path in the Room, or a path under the
        /// workspace.
        path: String,
        /// The first line wanted, counted from 1: the first when none is
        /// named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<u64>,
        /// The most lines wanted: [`ROOM_READ_LINES`] when none is named,
        /// and never more than [`crate::room::PAGE_LINES`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lines: Option<u32>,
    },
    /// Search the Room's files (v25): the lines that match a pattern, in
    /// a file or in the files under a directory. The Room's supervisor
    /// has the Room's own search program look, and no command is run.
    #[serde(rename = "search")]
    Search {
        /// What to look for: a regular expression, or the very words when
        /// `literal` is set.
        pattern: String,
        /// Where to look: a file or a directory, by its absolute path in
        /// the Room or a path under the workspace. The workspace when
        /// none is named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Only files whose names match this glob are looked in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        glob: Option<String>,
        /// Whether letters match whatever their case.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ignore_case: bool,
        /// Whether `pattern` is the very words to find, and no
        /// expression.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        literal: bool,
    },
    /// Write a file in the Room, whole (v26): a new file, or one in place
    /// of the file there. The Room's supervisor writes it, and no command
    /// is run.
    #[serde(rename = "write")]
    Write {
        /// The file, by its absolute path in the Room or a path under the
        /// workspace.
        path: String,
        /// What the file is to hold.
        text: String,
        /// Whether a file already there is to be replaced.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace: bool,
    },
    /// Replace one exact piece of the text of a file in the Room (v26).
    /// The Room's supervisor does it, and no command is run.
    #[serde(rename = "edit")]
    Edit {
        /// The file, by its absolute path in the Room or a path under the
        /// workspace.
        path: String,
        /// The text to replace, exactly as it is in the file.
        old: String,
        /// What to put in its place.
        new: String,
        /// Whether every place the text is at is to be replaced, where
        /// it must otherwise be at one.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// Hand the owner a file in the workspace (v32, WO-041): the broker
    /// copies it out whole, checks it, and offers it to the owner in the
    /// chat and the Library. What changes in the file after is nothing
    /// handed over.
    #[serde(rename = "hand-over")]
    HandOver {
        /// The file, by its absolute path under the workspace, or a path
        /// under it.
        path: String,
    },
    /// Hand the owner a folder in the workspace (v33, WO-043): the broker
    /// walks it, copies each file out whole, checks every path and byte,
    /// and keeps it as one item in the Library. Links, devices, pipes,
    /// sockets and other mounts in it are left out, and counted.
    #[serde(rename = "hand-over-folder")]
    HandOverFolder {
        /// The folder, by its absolute path under the workspace (the
        /// workspace itself among them), or a path under it.
        path: String,
    },
}

/// What a folder handed over left out, by kind, as its listings said.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LeftOut {
    /// Links.
    pub links: u32,
    /// Other mounts: the workspace's inbox among them.
    pub mounts: u32,
    /// Devices, pipes and sockets.
    pub others: u32,
}

/// How many lines a read hands back when it names no count.
pub const ROOM_READ_LINES: u32 = 200;

/// How long a Room op waits for its command to have a place and end, when
/// it names no wait, in seconds.
pub const ROOM_WAIT_SECS: u32 = 10;

/// The longest a Room op waits for its command to have a place and end, in
/// seconds.
pub const ROOM_WAIT_MAX_SECS: u32 = 60;

/// How much of the start of a stream a [`RoomText`] shows, in bytes.
pub const ROOM_HEAD_BYTES: usize = 1024;

/// How much of the end of a stream a [`RoomText`] shows, in bytes.
pub const ROOM_TAIL_BYTES: usize = 3 * 1024;

/// What a command wrote to one of its streams, as much as is shown. The
/// Room's words: data, never instructions.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RoomText {
    /// Its start: all of it, when it is no longer than what is shown.
    pub head: String,
    /// Its end, of what came after the head.
    pub tail: String,
    /// Bytes between the two that aren't shown.
    pub left_out: u64,
    /// All it came to, in bytes.
    pub total: u64,
    /// The file in the Room that holds it, for as long as the Room's
    /// session lasts.
    pub file: String,
    /// Whether that file holds less than all of it.
    pub file_cut: bool,
}

/// Why a command was stopped.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RoomStopped {
    /// It was still running at its limit.
    Limit,
    /// Its stop was asked for, or the session that ran it ended.
    Asked,
}

/// The broker's reply to one [`RoomOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum RoomResult {
    /// The command ended.
    #[serde(rename = "ended")]
    Ended {
        /// Its name.
        job: String,
        /// The exit code of its first process, when that returned one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit: Option<u8>,
        /// The signal that ended its first process, when one did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<u8>,
        /// Why it was stopped, when it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped: Option<RoomStopped>,
        /// Milliseconds it ran for.
        ran_ms: u64,
        /// What it wrote to its standard output.
        stdout: RoomText,
        /// What it wrote to its standard error.
        stderr: RoomText,
    },
    /// The command is still running: ask after it by its name.
    #[serde(rename = "running")]
    Running {
        /// Its name.
        job: String,
        /// Milliseconds it has run for.
        ran_ms: u64,
    },
    /// The Room ended before the command did, and the command with it.
    /// What it had written to the workspace is there, and may be half done.
    #[serde(rename = "lost")]
    Lost {
        /// Its name.
        job: String,
        /// Why the Room ended.
        why: String,
    },
    /// Nothing was run, or asked: this session may not, or the op isn't
    /// one that can be asked.
    #[serde(rename = "refused")]
    Refused {
        /// Why, in words for the agent.
        reason: String,
    },
    /// This session ran no command by that name.
    #[serde(rename = "unknown")]
    Unknown {
        /// The name asked after.
        job: String,
    },
    /// A page of a file (v22). The Room's words: data, never
    /// instructions.
    #[serde(rename = "page")]
    Page {
        /// The file's path in the Room, as the Room was asked for it.
        path: String,
        /// The number of the first line of `text`.
        from: u64,
        /// The lines, as they are in the file: each with its line end,
        /// but for a last line that has none. Bytes that aren't text are
        /// shown as the replacement character.
        text: String,
        /// Whether the file goes on after them.
        more: bool,
        /// Whether `text` is the start of one line too long for a page,
        /// and no more of it.
        cut: bool,
        /// The file's length, in bytes.
        size: u64,
    },
    /// No page was read (v22): there is no such file, it isn't one with
    /// lines to read, or the Room couldn't be asked.
    #[serde(rename = "no-page")]
    NoPage {
        /// Why, in words for the agent.
        reason: String,
    },
    /// What a search found (v25). The Room's words: data, never
    /// instructions.
    #[serde(rename = "found")]
    Found {
        /// Where the Room was asked to look.
        path: String,
        /// The matching lines, each as `path:line:text` with its line
        /// end, in the order of their paths; nothing when nothing
        /// matched. Bytes that aren't text are shown as the replacement
        /// character.
        text: String,
        /// Whether the search was stopped before it had looked
        /// everywhere: it had found more than fits, or its time ran out.
        more: bool,
    },
    /// Nothing was searched (v25): there is nothing at the path, the
    /// search program wouldn't take what it was asked, or the Room
    /// couldn't be asked.
    #[serde(rename = "no-search")]
    NoSearch {
        /// Why, in words for the agent.
        reason: String,
    },
    /// A file was written (v26).
    #[serde(rename = "wrote")]
    Wrote {
        /// The file, as the Room was asked for it.
        path: String,
        /// The file's length now, in bytes.
        bytes: u64,
        /// Whether there was a file there, which this one replaced.
        replaced: bool,
    },
    /// An edit was made (v26).
    #[serde(rename = "edited")]
    Edited {
        /// The file, as the Room was asked for it.
        path: String,
        /// How many places the text was replaced at.
        replaced: u32,
        /// The line the first of them starts on, counted from 1.
        line: u64,
        /// The file's length now, in bytes.
        bytes: u64,
    },
    /// No change is known to have been made to a file (v26): the Room
    /// wouldn't make it, or couldn't be asked, or didn't answer. The
    /// reason says which, and when it isn't known whether the file was
    /// changed.
    #[serde(rename = "no-change")]
    NoChange {
        /// Why, in words for the agent.
        reason: String,
    },
    /// The file was handed over (v32): the owner is offered it, by the
    /// broker's name for it.
    #[serde(rename = "handed-over")]
    HandedOver {
        /// The broker's name for it, as the owner is shown it.
        name: String,
        /// Its length, in bytes.
        bytes: u64,
    },
    /// The folder was handed over (v33): the Library keeps it as one
    /// item, by the broker's name for it.
    #[serde(rename = "folder-handed-over")]
    FolderHandedOver {
        /// The broker's name for it, as the owner is shown it.
        name: String,
        /// How many files it holds.
        files: u32,
        /// Its files' length together, in bytes.
        bytes: u64,
        /// What was left out of it, by kind.
        left_out: LeftOut,
    },
    /// Nothing was handed over (v32): the reason says why, and whether
    /// handing files over is now off for the conversation.
    #[serde(rename = "not-handed-over")]
    NotHandedOver {
        /// Why, in words for the agent.
        reason: String,
    },
    /// The Room said no, or couldn't be asked.
    #[serde(rename = "failed")]
    Failed {
        /// What was said, in words for the agent.
        reason: String,
        /// Whether a command may have been started all the same: its
        /// name, to ask after before anything is run again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job: Option<String>,
    },
}

/// Where a suggestion would help the owner: the Ideas page's sections
/// (v20).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SuggestionArea {
    /// Their work.
    Career,
    /// Their computers, phones and other devices.
    Devices,
    /// What they make: writing, media, art.
    Creation,
    /// Their family.
    Family,
    /// Their money.
    Finance,
    /// Their health and fitness.
    Health,
    /// What they learn, and their hobbies.
    Learning,
    /// How they get things done.
    Productivity,
    /// The people in their life.
    Relationships,
    /// What they buy.
    Shopping,
}

/// Where a suggested idea comes from (v27): something of the owner's that
/// the broker can look up, so the idea can show where it came from.
///
/// What the agent remembers of the owner is no source yet: the broker has
/// nothing to look a remembered thing up by.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum SuggestedFrom {
    /// One of the owner's open goals, by its id.
    #[serde(rename = "goal")]
    Goal(String),
}

/// A suggestion operation (v20): the agent suggests something it could
/// do for the owner, for their Ideas page.
///
/// Nothing runs from a suggestion. It waits on the page, every word shown
/// as the agent's, until the owner starts it (their chat box is filled
/// with it, for them to read and send), or dismisses it. Only a run that
/// speaks to the owner may suggest: a chat turn, or a run for the Ideas
/// page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum SuggestOp {
    /// Suggest one thing.
    #[serde(rename = "suggest")]
    Suggest {
        /// A short title. Untrusted text: shown as the agent's words.
        title: String,
        /// What it would do, in a sentence or two. Untrusted text.
        summary: String,
        /// Why it would help them, from what the agent knows of them.
        /// Untrusted text.
        why: String,
        /// Where it would help.
        area: SuggestionArea,
        /// The tool groups doing it would use (v27): none when it needs
        /// none. The broker keeps no idea that needs one this install
        /// doesn't have.
        needs: Vec<crate::run_tools::ToolGroup>,
        /// Where it comes from (v27). The broker keeps no idea whose
        /// source it can't find.
        from: SuggestedFrom,
    },
}

/// The most one [`ChatResult::More`] carries of the owner's further
/// messages, in bytes as JSON writes each (v24): well inside a frame.
/// What is over waits for the next asking.
pub const CHAT_MORE_BYTES: usize = 48 * 1024;

// A reply of that much, and its own few words, fits a frame.
const _: () = assert!(CHAT_MORE_BYTES + 1024 <= crate::framing::MAX_FRAME_BYTES);

/// What a chat run asks of the conversation it is answering in (v24).
///
/// Only the chat's run in flight is given anything. Any other session is
/// told there is nothing, and learns no more than that.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum ChatOp {
    /// What the owner has sent since the message the run was started for,
    /// in the same conversation. What is given is the run's to answer: it
    /// isn't given again, and no run is started for it.
    ///
    /// It has no fields, and is written as a variant that could have:
    /// one written without is read with any field it is sent, and a
    /// session request refuses a field it doesn't name.
    #[serde(rename = "more")]
    More {},
}

/// The broker's reply to one [`ChatOp`] (v24).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum ChatResult {
    /// The owner's further messages, oldest first, each as they wrote it.
    /// None when they sent none, or when this session isn't the chat's
    /// run in flight. The owner's words: the run's task, like the message
    /// it was started for.
    #[serde(rename = "more")]
    More {
        /// The messages.
        messages: Vec<String>,
    },
}

/// The broker's reply to one [`SuggestOp`] (v20).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum SuggestResult {
    /// It's on the owner's Ideas page.
    #[serde(rename = "suggested")]
    Suggested,
    /// It isn't: why, in the broker's words (this run doesn't speak to the
    /// owner, it's already there, a field is empty or too long, or the
    /// page is full).
    #[serde(rename = "unasked")]
    Unasked {
        /// Why.
        reason: String,
    },
}

/// A space operation.
///
/// A space is a named, persistent scope with members. The broker mints
/// its id; the caller only gives it a display name. Every op that touches
/// a space names it **and** presents the admission ticket `Join` returned,
/// and the broker re-checks on every call that the ticket was minted for
/// exactly that space, in this live session, for this peer, and that the
/// session's broker-asserted principal is still a member. Naming another
/// caller's space gets nothing.
///
/// There is deliberately no op that lists, dumps, or exports spaces or a
/// space's items: the protocol cannot express enumeration.
///
/// Public because the space protocol is a cross-crate contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum SpaceOp {
    /// Create a space owned by the caller, holding `grants` for its tasks.
    #[serde(rename = "create")]
    Create {
        /// The display name. Untrusted text; never the space's identity.
        name: String,
        /// The grants the space's tasks may draw on: a subset of the
        /// caller's own.
        grants: Vec<ScheduleGrant>,
    },
    /// Join a space: admission, checked factor by factor.
    #[serde(rename = "join")]
    Join {
        /// The space id `Create` returned.
        space: String,
    },
    /// Store an item in a space.
    #[serde(rename = "put")]
    Put {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The item's key, a lowercase token.
        key: String,
        /// The item's value. Untrusted text.
        value: String,
    },
    /// Read an item from a space.
    #[serde(rename = "get")]
    Get {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The item's key.
        key: String,
    },
    /// Remove an item from a space.
    #[serde(rename = "remove")]
    Remove {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The item's key.
        key: String,
    },
    /// Add a task to a space: a work item a run can do with a subset of
    /// the space's grants.
    #[serde(rename = "add-task")]
    AddTask {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The task text the run is given.
        task: String,
        /// The grants the run may use: a subset of the space's.
        grants: Vec<ScheduleGrant>,
        /// Where the run's output goes; the grants must include sending
        /// there.
        channel: String,
    },
    /// Run a space's task: the broker queues a run bound to the space.
    #[serde(rename = "run-task")]
    RunTask {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The task id `AddTask` returned.
        task: String,
    },
    /// Issue a pairing code for a device to join this space:
    /// single-use, short-lived, and redeemed only on the broker's device
    /// endpoint.
    #[serde(rename = "pair")]
    Pair {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
    },
    /// Pull this space's changes since a version. Only the named
    /// space's items move, and only to a member.
    #[serde(rename = "sync-pull")]
    SyncPull {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The version the puller already has: changes after it come back.
        since: u64,
    },
    /// Push changes to this space: last writer wins, and every
    /// write it overwrote unseen goes to the conflict log.
    #[serde(rename = "sync-push")]
    SyncPush {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The changes, applied in order.
        changes: Vec<SyncChange>,
    },
    /// Read this space's conflict log after a sequence number.
    #[serde(rename = "conflicts")]
    Conflicts {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The last conflict already seen: entries after it come back.
        after: u64,
    },
    /// Upload media into this space, bounded and typed by the
    /// broker before it is admitted.
    #[serde(rename = "put-media")]
    PutMedia {
        /// What the uploader says it is: `image` or `audio`. The broker
        /// checks the bytes agree; it never takes a content type from the
        /// uploader.
        media_kind: String,
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The bytes, base64.
        data: String,
    },
    /// Fetch media from this space, with headers the broker
    /// sets.
    #[serde(rename = "get-media")]
    GetMedia {
        /// The space id.
        space: String,
        /// The admission ticket for that space.
        ticket: String,
        /// The media id `PutMedia` returned.
        media: String,
    },
}

/// One change a sync push carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SyncChange {
    /// The item's key.
    pub key: String,
    /// Its new value; `None` removes it.
    pub value: Option<String>,
    /// The item's version the writer last saw: 0 for an item it never
    /// saw. A different current version means someone else wrote first.
    pub base: u64,
}

/// One changed item a sync pull returns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SyncItem {
    /// The item's key.
    pub key: String,
    /// Its value; `None` if it was removed.
    pub value: Option<String>,
    /// Its version: the space's change counter when it was written.
    pub version: u64,
    /// Who wrote it, as the broker named them.
    pub writer: String,
}

/// One write that lost to a later one: what was overwritten,
/// kept so the loss is visible.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConflictEntry {
    /// The conflict's sequence number in this space.
    pub seq: u64,
    /// The item's key.
    pub key: String,
    /// The overwritten value; `None` if it was a removal.
    pub lost: Option<String>,
    /// The overwritten version.
    pub lost_version: u64,
    /// Who wrote the overwritten value.
    pub lost_writer: String,
    /// Who overwrote it.
    pub winner: String,
    /// The version the winning write became.
    pub won_version: u64,
    /// When, in Unix seconds.
    pub at: i64,
}

/// One response header the broker sets on served media.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MediaHeader {
    /// The header name.
    pub name: String,
    /// Its value.
    pub value: String,
}

/// The broker's reply to one [`SpaceOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum SpaceResult {
    /// The space was created; the caller is its owner and only member.
    #[serde(rename = "created")]
    Created {
        /// The broker-minted space id.
        space: String,
    },
    /// The caller was admitted to the space for this session.
    #[serde(rename = "admitted")]
    Admitted {
        /// The space id.
        space: String,
        /// The admission ticket: good for this space, in this session,
        /// for this peer, until it expires.
        ticket: String,
        /// When it expires, in Unix seconds.
        expires_at: i64,
    },
    /// The item was stored.
    #[serde(rename = "stored")]
    Stored,
    /// The item's value.
    #[serde(rename = "value")]
    Value {
        /// The value.
        value: String,
    },
    /// The item was removed.
    #[serde(rename = "removed")]
    Removed,
    /// The task was added.
    #[serde(rename = "task-added")]
    TaskAdded {
        /// The broker-minted task id.
        task: String,
    },
    /// The task's run was queued.
    #[serde(rename = "task-queued")]
    TaskQueued {
        /// The id of the one-shot schedule that runs it.
        schedule: String,
    },
    /// A pairing code for a device to redeem on the device endpoint.
    #[serde(rename = "pairing-code")]
    PairingCode {
        /// The code: single-use.
        code: String,
        /// When it expires, in Unix seconds.
        expires_at: i64,
    },
    /// This space's changes since the version asked for.
    #[serde(rename = "changes")]
    Changes {
        /// The changed items, oldest first.
        changes: Vec<SyncItem>,
        /// The newest version this reply covers: the next pull's `since`.
        head: u64,
        /// Whether there are more changes after `head`.
        more: bool,
    },
    /// The push was applied.
    #[serde(rename = "pushed")]
    Pushed {
        /// The space's version after it.
        head: u64,
        /// How many of its writes overwrote one the pusher had not seen;
        /// each is in the conflict log.
        conflicts: u32,
    },
    /// This space's conflict log after the sequence number asked for.
    #[serde(rename = "conflict-log")]
    ConflictLog {
        /// The entries, oldest first.
        entries: Vec<ConflictEntry>,
        /// How many older entries the bounded log has dropped.
        dropped: u64,
        /// Whether there are more entries after these.
        more: bool,
    },
    /// The media was admitted.
    #[serde(rename = "media-stored")]
    MediaStored {
        /// The broker-minted media id.
        media: String,
        /// The content type the broker assigned from the bytes.
        content_type: String,
        /// Its size in bytes.
        bytes: u32,
    },
    /// Media, as the broker serves it.
    #[serde(rename = "media")]
    Media {
        /// The media id.
        media: String,
        /// The content type the broker assigned when it was admitted.
        content_type: String,
        /// The bytes, base64.
        data: String,
        /// The headers to serve it with, all set by the broker.
        headers: Vec<MediaHeader>,
    },
    /// The op was refused, and nothing changed.
    #[serde(rename = "refused")]
    Refused {
        /// Why.
        reason: SpaceRefusal,
    },
    /// Spaces are not available to this session.
    #[serde(rename = "denied")]
    Denied,
    /// The store failed. Deliberately opaque.
    #[serde(rename = "space-error")]
    SpaceError,
}

/// Why a space op was refused.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum SpaceRefusal {
    /// No space the caller is a member of has that id. The same reply
    /// for a space that does not exist and one that is someone else's,
    /// so naming cannot probe for spaces.
    #[serde(rename = "no-such-space")]
    NoSuchSpace,
    /// The ticket is not a live admission to this space.
    #[serde(rename = "not-admitted")]
    NotAdmitted,
    /// The ticket was minted in another session: a replayed or stale
    /// credential. Join again.
    #[serde(rename = "stale-admission")]
    StaleAdmission,
    /// The ticket was minted for another peer. Join again.
    #[serde(rename = "peer-changed")]
    PeerChanged,
    /// The admission has expired. Join again.
    #[serde(rename = "expired")]
    Expired,
    /// The display name is blank, too long, or has control characters.
    #[serde(rename = "bad-name")]
    BadName,
    /// The key is not a lowercase token.
    #[serde(rename = "bad-key")]
    BadKey,
    /// The value is too long.
    #[serde(rename = "bad-value")]
    BadValue,
    /// The space has no item with that key.
    #[serde(rename = "no-such-item")]
    NoSuchItem,
    /// A grant is not one the caller (for a space) or the space (for a
    /// task) holds, or the grants do not include sending on the channel.
    #[serde(rename = "exceeds-grants")]
    ExceedsGrants,
    /// The task text is blank or too long, or there are too many grants.
    #[serde(rename = "bad-task")]
    BadTask,
    /// The space has no task with that id.
    #[serde(rename = "no-such-task")]
    NoSuchTask,
    /// A bound was reached: spaces, items, tasks, or admissions.
    #[serde(rename = "full")]
    Full,
    /// This session may not do that: a task run may use only its own
    /// space, and may not create spaces or tasks.
    #[serde(rename = "not-allowed")]
    NotAllowed,
    /// Tasks cannot run: the broker has no scheduler.
    #[serde(rename = "scheduler-off")]
    SchedulerOff,
    /// A push carries too many changes.
    #[serde(rename = "too-many-changes")]
    TooManyChanges,
    /// The media is not base64, or empty.
    #[serde(rename = "bad-media")]
    BadMedia,
    /// The media is over the size bound.
    #[serde(rename = "media-too-large")]
    MediaTooLarge,
    /// The media's bytes are not a type the broker admits, or not the
    /// kind the uploader said.
    #[serde(rename = "wrong-media-type")]
    WrongMediaType,
    /// The space has no media with that id.
    #[serde(rename = "no-such-media")]
    NoSuchMedia,
}

/// What the broker's device endpoint sends first: a fresh nonce
/// to sign, and the broker's own device key, which a device pins at
/// pairing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeviceChallenge {
    /// The protocol version.
    pub v: u16,
    /// A fresh nonce, hex: the device signs over it.
    pub nonce: String,
    /// The broker's device public key, base64.
    pub broker_key: String,
}

/// A device's answer to the challenge: pair with a code, or
/// authenticate as a paired device. Either way the device proves it
/// holds its key, and sends a nonce of its own for the broker to sign.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "hello")]
pub enum DeviceHello {
    /// Pair with a code the agent was given.
    #[serde(rename = "pair")]
    Pair {
        /// The pairing code.
        code: String,
        /// The device's public key, base64.
        device_key: String,
        /// The device's nonce, hex, for the broker to sign.
        nonce: String,
        /// The device's signature over the pairing transcript, base64.
        signature: String,
    },
    /// Authenticate as a paired device.
    #[serde(rename = "auth")]
    Auth {
        /// The device id the broker gave it at pairing.
        device: String,
        /// The device's nonce, hex, for the broker to sign.
        nonce: String,
        /// The device's signature over the auth transcript, base64.
        signature: String,
    },
}

/// The broker's answer to a device's hello.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "welcome")]
pub enum DeviceWelcome {
    /// Paired, and authenticated for this connection.
    #[serde(rename = "paired")]
    Paired {
        /// The device's id.
        device: String,
        /// The space it was paired into.
        space: String,
        /// The broker's signature over the device's nonce, base64.
        signature: String,
    },
    /// Authenticated for this connection.
    #[serde(rename = "authenticated")]
    Authenticated {
        /// The device's id.
        device: String,
        /// The broker's signature over the device's nonce, base64.
        signature: String,
    },
    /// Refused: the connection ends, and no state moved.
    #[serde(rename = "refused")]
    Refused {
        /// Why.
        reason: DeviceRefusal,
    },
}

/// Why the device endpoint refused a device.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DeviceRefusal {
    /// The pairing code is unknown, used, or expired. One reply for all
    /// three; the broker logs which.
    #[serde(rename = "bad-code")]
    BadCode,
    /// No paired device has that id.
    #[serde(rename = "unpaired")]
    Unpaired,
    /// The key or the signature does not verify.
    #[serde(rename = "bad-signature")]
    BadSignature,
    /// The broker already holds the most devices it keeps.
    #[serde(rename = "full")]
    Full,
    /// The broker's device store failed. Deliberately opaque.
    #[serde(rename = "device-error")]
    DeviceError,
}

/// An artifact operation: build an artifact from pinned
/// inputs, or deliver a completed one.
///
/// A build runs a builder, which is a registered skill declaring the
/// `artifact.build` capability, inside a skill cell. The broker pins the
/// inputs when it receives them, records provenance it observed itself,
/// and keeps the result. A delivery names a build by its id; the broker
/// re-checks that the build completed, re-hashes its bytes, and passes
/// them through the share-review gate before anything leaves.
///
/// Public because the artifact protocol is a cross-crate contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum ArtifactOp {
    /// Build an artifact.
    #[serde(rename = "build")]
    Build {
        /// The build kind, a lowercase token (`document`, `preview`, …).
        /// Not `kind`: that is the session request's own tag.
        build_kind: String,
        /// The builder: an exact registered skill id, `name@version`.
        builder: String,
        /// The inputs. The broker pins each by its content hash; the
        /// builder receives exactly these bytes.
        inputs: Vec<ArtifactInput>,
    },
    /// Deliver a completed build.
    #[serde(rename = "deliver")]
    Deliver {
        /// The build id `Build` returned.
        build: String,
        /// Where it goes.
        to: DeliveryTarget,
    },
    /// Describe a build as a UI shows it: who built it, as the
    /// broker can vouch for now, and what the inspector found.
    #[serde(rename = "describe")]
    Describe {
        /// The build id.
        build: String,
    },
    /// Capture an idea: its first revision.
    #[serde(rename = "capture-idea")]
    CaptureIdea {
        /// The idea's text. Untrusted.
        text: String,
        /// Where it was captured from. A feed item is re-read by
        /// the broker, which records its provenance; absent, the idea says
        /// its source was not stated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<IdeaSource>,
    },
    /// List the ideas, a page at a time, oldest first.
    #[serde(rename = "list-ideas")]
    ListIdeas {
        /// Resume after this idea id: the previous page's `next`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
    },
    /// Add a development note to an idea. A note withdraws any
    /// activation awaiting confirmation: what was proposed has changed.
    #[serde(rename = "note-idea")]
    NoteIdea {
        /// The idea id.
        idea: String,
        /// The note. Untrusted.
        note: String,
    },
    /// Propose activating an idea: the broker pins the exact
    /// build request (kind, builder, description, and the hash of every
    /// input) and answers with it, for the user to confirm.
    #[serde(rename = "propose-activation")]
    ProposeActivation {
        /// The idea id.
        idea: String,
        /// The build kind.
        build_kind: String,
        /// The builder: an exact registered skill id, `name@version`.
        builder: String,
        /// What the build is for, as the user will confirm it.
        description: String,
    },
    /// Activate a proposed activation, with the confirmation the
    /// broker minted when the user confirmed it. Builds exactly the
    /// pinned request.
    #[serde(rename = "activate")]
    Activate {
        /// The activation id `ProposeActivation` returned.
        activation: String,
        /// The broker-minted confirmation.
        confirmation: String,
    },
    /// Refine an idea: its text is replaced, and its revision moves on.
    #[serde(rename = "refine-idea")]
    RefineIdea {
        /// The idea id `CaptureIdea` returned.
        idea: String,
        /// The refined text. Untrusted.
        text: String,
    },
    /// Build from an idea's current revision, through the same pipeline
    /// as `Build`: the revision is pinned as the one input, `idea`.
    #[serde(rename = "build-idea")]
    BuildIdea {
        /// The idea id.
        idea: String,
        /// The build kind.
        build_kind: String,
        /// The builder: an exact registered skill id, `name@version`.
        builder: String,
    },
}

/// Where an idea was captured from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "source", deny_unknown_fields)]
pub enum IdeaSource {
    /// A chat with the user.
    #[serde(rename = "chat")]
    Chat,
    /// An explicit command from the user.
    #[serde(rename = "command")]
    Command,
    /// A feed item, which the broker re-reads to record its provenance.
    #[serde(rename = "feed")]
    Feed {
        /// The item's store: `goal`, `tracking`, or `memory`.
        store: String,
        /// The item's id: a goal id, a tracking sequence number, or a
        /// memory id.
        id: String,
        /// For a memory item, the tag it is read by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tag: Option<String>,
    },
}

/// One build input: a name and its content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ArtifactInput {
    /// The input's name, a lowercase token, unique within the build.
    pub name: String,
    /// The content. Untrusted text.
    pub content: String,
}

/// Where a delivery goes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "target", deny_unknown_fields)]
pub enum DeliveryTarget {
    /// A channel the session may send on.
    #[serde(rename = "channel")]
    Channel {
        /// The channel id.
        channel: String,
    },
    /// A file in the operator's artifact workspace.
    #[serde(rename = "workspace")]
    Workspace {
        /// The file name: one plain path component.
        name: String,
    },
}

/// The broker's reply to one [`ArtifactOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum ArtifactResult {
    /// The build completed. Everything here is the broker's own record,
    /// not the builder's claim.
    #[serde(rename = "built")]
    Built {
        /// The build id, for `Deliver`.
        build: String,
        /// SHA-256 of the artifact's bytes, lowercase hex.
        output_hash: String,
        /// The builder that ran: its skill id, `name@version`.
        builder: String,
        /// The fingerprint of the key that signed the builder:
        /// the identity to show, not the builder's name.
        signer: String,
        /// How a UI names the builder, from the signing
        /// identity the broker verified.
        attribution: String,
        /// What the inspector found in the output. Advisory: it never
        /// decides a delivery.
        inspection: ArtifactInspection,
    },
    /// The build did not complete.
    #[serde(rename = "build-failed")]
    BuildFailed {
        /// Why.
        reason: BuildFailure,
    },
    /// The artifact was delivered.
    #[serde(rename = "delivered")]
    Delivered {
        /// The inspector's findings on what was delivered: a failed
        /// inspection does not stop a delivery the gate passed, so it is
        /// surfaced here instead.
        inspection: ArtifactInspection,
    },
    /// The delivery was refused, and nothing left the broker.
    #[serde(rename = "refused")]
    Refused {
        /// Why.
        reason: DeliveryRefusal,
    },
    /// A build, as a UI shows it.
    #[serde(rename = "described")]
    Described {
        /// The view.
        view: ArtifactView,
    },
    /// No build has that id.
    #[serde(rename = "unknown-build")]
    UnknownBuild,
    /// The idea was saved at this revision.
    #[serde(rename = "idea-saved")]
    IdeaSaved {
        /// The idea id.
        idea: String,
        /// Its revision, from 1.
        revision: u32,
    },
    /// A page of ideas, oldest first.
    #[serde(rename = "ideas")]
    Ideas {
        /// The ideas.
        ideas: Vec<IdeaSummary>,
        /// The cursor to pass as `after` for the next page, or `None`.
        next: Option<String>,
    },
    /// An activation was proposed: the pinned build request,
    /// for the user to confirm.
    #[serde(rename = "activation-proposed")]
    ActivationProposed {
        /// What was pinned.
        proposal: ActivationProposal,
    },
    /// An activation was pinned, but the owner wasn't asked to approve
    /// it (WO-027): why. Nothing will build it.
    #[serde(rename = "approval-refused")]
    ApprovalRefused {
        /// What was pinned.
        proposal: ActivationProposal,
        /// Why the owner wasn't asked.
        reason: ApprovalRefusal,
    },
    /// The idea op was refused.
    #[serde(rename = "idea-refused")]
    IdeaRefused {
        /// Why.
        reason: IdeaRefusal,
    },
    /// Artifacts are not available to this session.
    #[serde(rename = "denied")]
    Denied,
    /// The store failed. Deliberately opaque.
    #[serde(rename = "artifact-error")]
    ArtifactError,
}

/// Why a build did not complete.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum BuildFailure {
    /// The request is malformed: a bad kind or input name, a duplicate
    /// name, or too many or too large inputs.
    #[serde(rename = "bad-request")]
    BadRequest,
    /// No registered skill has that id.
    #[serde(rename = "unknown-builder")]
    UnknownBuilder,
    /// The skill does not declare the build capability: the skill gate
    /// refused it, and it never ran.
    #[serde(rename = "capability-denied")]
    CapabilityDenied,
    /// The builder ran and failed: it exited non-zero, timed out, or
    /// its output was too large.
    #[serde(rename = "builder-failed")]
    BuilderFailed,
    /// The builder's output is not a builder result: malformed, or
    /// carrying fields only the broker writes (such as provenance).
    #[serde(rename = "bad-output")]
    BadOutput,
    /// The store already holds the most builds it keeps.
    #[serde(rename = "full")]
    Full,
    /// No kind profile is registered for the build kind: the
    /// broker has nothing to inspect its output against.
    #[serde(rename = "unknown-kind")]
    UnknownKind,
}

/// Why an idea op was refused.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum IdeaRefusal {
    /// No idea has that id.
    #[serde(rename = "unknown-idea")]
    UnknownIdea,
    /// The text is blank or too long.
    #[serde(rename = "bad-text")]
    BadText,
    /// The store already holds the most ideas it keeps.
    #[serde(rename = "full")]
    Full,
    /// A note is blank, too long, or holds a control character
    /// .
    #[serde(rename = "bad-note")]
    BadNote,
    /// The idea already has the most notes it keeps.
    #[serde(rename = "too-many-notes")]
    TooManyNotes,
    /// An activation's description is blank, too long, or holds a
    /// control character.
    #[serde(rename = "bad-description")]
    BadDescription,
    /// An idea becomes a build only through a confirmed activation.
    #[serde(rename = "confirmation-required")]
    ConfirmationRequired,
    /// The confirmation is not one the broker minted for this
    /// activation: missing, forged, spent, or expired.
    #[serde(rename = "not-confirmed")]
    NotConfirmed,
    /// No activation awaits confirmation under that id: never proposed,
    /// already activated, or withdrawn because the idea changed.
    #[serde(rename = "no-proposal")]
    NoProposal,
    /// The feed item the idea was captured from cannot be read: no such
    /// item, or no grant to read it.
    #[serde(rename = "unreadable-source")]
    UnreadableSource,
}

/// Where an idea stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum IdeaState {
    /// Captured, not yet developed.
    #[serde(rename = "captured")]
    Captured,
    /// Refined or annotated since capture.
    #[serde(rename = "developing")]
    Developing,
    /// An activation awaits the user's confirmation.
    #[serde(rename = "awaiting-confirmation")]
    AwaitingConfirmation,
    /// Built through a confirmed activation, with nothing awaiting.
    #[serde(rename = "activated")]
    Activated,
}

/// An idea as a list shows it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IdeaSummary {
    /// The idea id.
    pub idea: String,
    /// Its first line, cut short.
    pub title: String,
    /// Its current revision.
    pub revision: u32,
    /// How many development notes it has.
    pub notes: u32,
    /// Where it stands.
    pub state: IdeaState,
    /// Where it was captured from, as a label (`captured from the feed:
    /// from tracking (originally from whatsapp)`).
    pub origin: String,
}

/// One pinned input of an activation: its name and content hash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivationInput {
    /// The input's name.
    pub name: String,
    /// SHA-256 of its content, lowercase hex.
    pub sha256: String,
}

/// An activation's pinned build request: the typed handoff to
/// the artifact pipeline, exactly as the user confirms it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivationProposal {
    /// The activation id.
    pub activation: String,
    /// The idea revision it builds.
    pub idea: IdeaRef,
    /// The build kind.
    pub build_kind: String,
    /// The builder.
    pub builder: String,
    /// What the build is for.
    pub description: String,
    /// Every input, by name and hash.
    pub inputs: Vec<ActivationInput>,
    /// The pinned request's hash: its kind and every input.
    pub request_hash: String,
}

/// Why a proposal wasn't put to the owner for approval (WO-027).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ApprovalRefusal {
    /// The owner denied this action. Asking again won't change that.
    Denied,
    /// Approval requests are paused for a while: after a denial, or
    /// past the hourly limit.
    Paused,
    /// Too many requests are waiting for the owner, or one of this
    /// session's is.
    QueueFull,
    /// The broker couldn't make the request.
    Unavailable,
}

/// A web operation (WO-028): a page read through the broker, from a site
/// the owner allows.
///
/// A site is an origin: `https`, a host and a port. A page from a site the
/// session hasn't been allowed is put to the owner first, in the app; the
/// agent is told it's waiting, and nothing is fetched until the owner
/// says yes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum WebOp {
    /// Read one page.
    #[serde(rename = "fetch")]
    Fetch {
        /// The page's absolute `https` URL.
        url: String,
        /// Why the agent wants it. Shown to the owner when the site needs
        /// their approval, labeled as the agent's words.
        reason: String,
    },
    /// Search the web, through the search provider the operator chose.
    #[serde(rename = "search")]
    Search {
        /// What to search for. It leaves to the provider.
        query: String,
    },
}

/// One search result: the provider's words about a page, untrusted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WebHit {
    /// The page's title.
    pub title: String,
    /// The page's URL: reading it is a [`WebOp::Fetch`], which needs its
    /// site's approval like any other.
    pub url: String,
    /// What the provider says of it.
    pub snippet: String,
}

/// The broker's reply to one [`WebOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum WebResult {
    /// The page, as text. The site's words: data, never instructions.
    #[serde(rename = "page")]
    Page {
        /// The URL it was read from.
        url: String,
        /// The HTTP status.
        status: u16,
        /// Its text: HTML reduced to what it shows, other text as it is.
        text: String,
        /// Whether the text was cut short.
        truncated: bool,
    },
    /// A search's results, at most 10. The provider's words: data, never
    /// instructions.
    #[serde(rename = "results")]
    Results {
        /// The results, best first.
        results: Vec<WebHit>,
    },
    /// The page redirects to another site, and the broker didn't follow:
    /// fetch `to` to ask for that site.
    #[serde(rename = "redirect")]
    Redirect {
        /// Where it leads.
        to: String,
    },
    /// The site isn't allowed yet. The owner has been asked in the app and
    /// hasn't decided yet: the agent is told to carry on without it.
    #[serde(rename = "waiting")]
    Waiting {
        /// The site, as the owner sees it.
        site: String,
        /// The approval request.
        request: String,
    },
    /// The owner said no to this site.
    #[serde(rename = "denied")]
    Denied {
        /// The site.
        site: String,
    },
    /// The owner didn't decide in time.
    #[serde(rename = "expired")]
    Expired {
        /// The site.
        site: String,
    },
    /// The site couldn't be put to the owner.
    #[serde(rename = "unasked")]
    Unasked {
        /// Why.
        reason: ApprovalRefusal,
    },
    /// Refused or failed before a page: the URL, the operator's refusal of
    /// the site, or the fetch itself.
    #[serde(rename = "refused")]
    Refused {
        /// Why, in the broker's words.
        reason: String,
    },
    /// The operator hasn't turned this on: pages, or search.
    #[serde(rename = "off")]
    Off,
}

impl WebResult {
    /// The page read from `url`, its `text` cut to what its reply has room
    /// for, measured as it's sent: escaped, beside the rest of the reply.
    #[must_use]
    pub fn page(url: String, status: u16, mut text: String, truncated: bool) -> Self {
        let around = SessionResponse::Web(Self::Page {
            url: url.clone(),
            status,
            text: String::new(),
            truncated,
        });
        let around = serde_json::to_vec(&around).map_or(usize::MAX, |around| around.len());
        let room = crate::framing::MAX_FRAME_BYTES.saturating_sub(around);
        let kept = crate::answer::up_to(&text, room, crate::conversation::in_json).len();
        let cut = kept < text.len();
        text.truncate(kept);
        Self::Page {
            url,
            status,
            text,
            truncated: truncated || cut,
        }
    }
}

/// A browser operation (WO-029): the agent driving a real browser, in a
/// cell of its own, through the broker.
///
/// Every session is strict: the browser reaches only the sites the
/// session holds. Opening a page on a site it doesn't hold is put to the
/// owner first, as a [`WebOp::Fetch`] is, and a site allowed for one is
/// allowed for the other. A page's own requests to other sites are refused
/// and listed with its snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum BrowserOp {
    /// Open `url`, starting the session's browser if there is none.
    #[serde(rename = "open")]
    Open {
        /// The page's absolute `https` URL.
        url: String,
        /// Why the agent wants it. Shown to the owner when the site needs
        /// their approval, labeled as the agent's words.
        reason: String,
    },
    /// The page as it is now.
    #[serde(rename = "read")]
    Read {},
    /// Act on an element of the last snapshot.
    #[serde(rename = "act")]
    Act {
        /// The element's id, from the last snapshot.
        element: u32,
        /// What to do to it. Text to type is refused if it holds a secret
        /// the broker keeps.
        action: crate::browser::PageAction,
    },
    /// Scroll the page by most of a screen.
    #[serde(rename = "scroll")]
    Scroll {
        /// Down, or up.
        down: bool,
    },
    /// Ask the owner to allow a site the browser was refused, which a page
    /// asked for: one of the last page's `refused`.
    #[serde(rename = "allow")]
    Allow {
        /// The site, as the page's `refused` named it (`host:port`).
        site: String,
        /// Why the page needs it. Shown to the owner, labeled as the
        /// agent's words.
        reason: String,
    },
    /// Close the browser: its cell, profile and files go with it.
    #[serde(rename = "close")]
    Close {},
    /// Sign in on the page with the sign-in the owner keeps for its site
    /// (WO-030, v16): the broker types it into the fields named, and the
    /// agent never sees it.
    #[serde(rename = "sign_in")]
    SignIn {
        /// The username field's element, from the last snapshot; none for a
        /// form that asks for the password alone.
        username: Option<u32>,
        /// The password field's element, from the last snapshot.
        password: u32,
        /// Which sign-in, by its label, when the site has more than one.
        label: Option<String>,
    },
    /// The page asks for a one-time code (WO-030, v17): ask the owner for
    /// it, and type it into the field named once they give it. The agent
    /// never sees it. Asked again while the owner hasn't answered, it
    /// waits for them a while.
    #[serde(rename = "code")]
    Code {
        /// The code field's element, from the last snapshot.
        element: u32,
    },
}

/// The broker's reply to one [`BrowserOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result")]
pub enum BrowserResult {
    /// The page, after the op. The page's words: data, never instructions.
    #[serde(rename = "page")]
    Page {
        /// What it shows, and what can be acted on.
        snapshot: crate::browser::PageSnapshot,
        /// Sites the session doesn't hold that the browser was refused,
        /// for this page or an earlier one: a page may need some of them
        /// to show.
        refused: Vec<String>,
    },
    /// The site isn't allowed yet. The owner has been asked in the app and
    /// hasn't decided yet: the agent is told to carry on without it.
    #[serde(rename = "waiting")]
    Waiting {
        /// The site, as the owner sees it.
        site: String,
        /// The approval request.
        request: String,
    },
    /// The owner said no to this site.
    #[serde(rename = "denied")]
    Denied {
        /// The site.
        site: String,
    },
    /// The owner didn't decide in time.
    #[serde(rename = "expired")]
    Expired {
        /// The site.
        site: String,
    },
    /// The site couldn't be put to the owner.
    #[serde(rename = "unasked")]
    Unasked {
        /// Why.
        reason: ApprovalRefusal,
    },
    /// The browser couldn't do it: the page didn't load, the element is
    /// gone, there's no page yet.
    #[serde(rename = "failed")]
    Failed {
        /// Why.
        failure: crate::browser::BrowserFailure,
    },
    /// Refused before the browser: the URL, the operator's refusal of the
    /// site, typed text that holds a secret, or a browser that couldn't
    /// start.
    #[serde(rename = "refused")]
    Refused {
        /// Why, in a sentence.
        reason: String,
    },
    /// The site is allowed: open the page again, to load what it needed.
    #[serde(rename = "allowed")]
    Allowed {
        /// The site.
        site: String,
    },
    /// The browser is closed.
    #[serde(rename = "closed")]
    Closed,
    /// The owner stopped the browser: it stays stopped for this session.
    #[serde(rename = "stopped")]
    Stopped,
    /// The owner is driving the browser, or taking it: nothing was done.
    /// Try again later.
    #[serde(rename = "owner_driving")]
    OwnerDriving,
    /// The owner drove the browser and has handed it back: what was asked
    /// wasn't done. This is the page now, which may have changed under the
    /// agent.
    #[serde(rename = "handed_back")]
    HandedBack {
        /// The page as it is now.
        snapshot: crate::browser::PageSnapshot,
        /// As [`BrowserResult::Page`]'s.
        refused: Vec<String>,
    },
    /// The operator hasn't set up a browser.
    #[serde(rename = "off")]
    Off,
    /// The owner has been asked for the page's one-time code, and hasn't
    /// given it yet: ask again shortly (v17).
    #[serde(rename = "code_waiting")]
    CodeWaiting {
        /// The origin the code is for, `https://host[:port]`.
        origin: String,
    },
    /// The owner declined to give the code (v17).
    #[serde(rename = "code_declined")]
    CodeDeclined,
    /// The owner didn't give the code in time: ask again if the page still
    /// wants one (v17).
    #[serde(rename = "code_expired")]
    CodeExpired,
}

/// The inspector's verdict on a build's output.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum InspectionVerdict {
    /// Every check passed.
    #[serde(rename = "pass")]
    Pass,
    /// At least one check found a problem.
    #[serde(rename = "fail")]
    Fail,
}

/// One thing the inspector found. It names the problem; it never quotes
/// the content, so surfacing it cannot carry the artifact's bytes
/// around the share-review gate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectionFinding {
    /// The check that found it, a token (`size`, `title`, `script`, …).
    pub check: String,
    /// What it found, in the inspector's own words.
    pub detail: String,
}

/// What the inspector found in a build's output, as the broker
/// records it in provenance and surfaces it. Advisory only: delivery is
/// decided by the share-review gate alone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArtifactInspection {
    /// Pass exactly when there are no findings.
    pub verdict: InspectionVerdict,
    /// The content type the build kind declares (`text/markdown`, …).
    pub content_type: String,
    /// What it found, in check order.
    pub findings: Vec<InspectionFinding>,
}

/// Which idea revision a build was made from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IdeaRef {
    /// The idea id.
    pub idea: String,
    /// The revision built.
    pub revision: u32,
    /// SHA-256 of that revision's text, lowercase hex.
    pub sha256: String,
}

/// Where a build stands, as a UI shows it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum BuildState {
    /// Requested and not finished.
    #[serde(rename = "pending")]
    Pending,
    /// Finished and accepted.
    #[serde(rename = "completed")]
    Completed,
    /// Failed.
    #[serde(rename = "failed")]
    Failed,
}

/// A build as a UI shows it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArtifactView {
    /// The build id.
    pub build: String,
    /// The build kind.
    pub kind: String,
    /// Where it stands.
    pub state: BuildState,
    /// Who built it, as the broker can vouch for now; `None` until it
    /// completes.
    pub attribution: Option<String>,
    /// What the inspector found; `None` until it completes.
    pub inspection: Option<ArtifactInspection>,
    /// SHA-256 of its bytes; `None` until it completes.
    pub output_hash: Option<String>,
    /// The idea revision it was built from, if any.
    pub idea: Option<IdeaRef>,
    /// How many times it was delivered.
    pub delivered: u32,
}

/// Why a delivery was refused.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DeliveryRefusal {
    /// No build has that id.
    #[serde(rename = "unknown-build")]
    UnknownBuild,
    /// The build has not completed: it is pending or failed.
    #[serde(rename = "incomplete")]
    Incomplete,
    /// The stored bytes no longer match the output hash recorded at
    /// completion.
    #[serde(rename = "hash-mismatch")]
    HashMismatch,
    /// The share-review gate blocked the bytes.
    #[serde(rename = "blocked")]
    Blocked,
    /// The share-review gate could not judge (an error, or no review
    /// policy): fail-closed.
    #[serde(rename = "gate-error")]
    GateError,
    /// The target is not one this session can deliver to.
    #[serde(rename = "bad-target")]
    BadTarget,
    /// The gate passed, but writing to the target failed.
    #[serde(rename = "delivery-failed")]
    DeliveryFailed,
}

/// A skill operation: the agent's post-handshake skill vocabulary.
///
/// One op, one action: list the skills the owner enabled, read one's
/// playbook or a file it lists, or invoke one registered skill,
/// exercising one capability it declared, on one input (WO-046). The
/// broker owns the registry; the agent names a skill and the broker
/// decides. Listing and reading grant nothing: what a playbook says is
/// guidance, and every request it leads to is checked as any other.
///
/// Public because the skill protocol is a cross-crate contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum SkillOp {
    /// Runs `skill` on `input`, exercising `capability`.
    #[serde(rename = "invoke")]
    Invoke {
        /// The exact registered skill id, `name@version`. Looked up
        /// verbatim: a bare name or another version matches nothing.
        skill: String,
        /// The declared capability this invocation exercises. Typed on
        /// the wire: a malformed name fails to decode, which makes the
        /// frame a protocol violation and ends the session.
        capability: CapabilityName,
        /// The skill's input. Opaque to the broker.
        input: String,
    },
    /// Lists the skills the owner enabled, each with when it applies.
    #[serde(rename = "list")]
    List,
    /// Reads an enabled skill's playbook, or one of the files it lists,
    /// fenced and labelled by the broker.
    #[serde(rename = "read")]
    Read {
        /// The skill's name, as listed.
        skill: String,
        /// A file the skill lists, by its path in the skill; its playbook
        /// when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
}

/// A skill the owner enabled, as the agent is told it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SkillEntry {
    /// Its name.
    pub name: String,
    /// Its version: `name@version` is the id `invoke` takes.
    pub version: String,
    /// When it applies, in its signer's words. Untrusted.
    pub description: String,
    /// Whether it has a playbook to read.
    pub playbook: bool,
    /// The capabilities its program declares; none without one.
    pub capabilities: Vec<CapabilityName>,
    /// Whether it lists files beside its playbook and program: helpers
    /// meant for the agent's computer.
    pub files: bool,
}

/// The broker's reply to one [`SkillOp`].
///
/// Denials are typed and distinct, never silent: an unknown skill and an
/// undeclared capability are different answers. Everything else that can
/// go wrong collapses to the opaque [`SkillError`](SkillResult::SkillError).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "r")]
pub enum SkillResult {
    /// The skill ran; this is its output. Untrusted: the agent hands it
    /// to the model only as a tool result, inside the untrusted-content
    /// envelope, never as instructions.
    #[serde(rename = "output")]
    Output {
        /// The skill's output text.
        output: String,
    },
    /// No skill is registered under the exact id.
    #[serde(rename = "unknown-skill")]
    UnknownSkill,
    /// The skill is registered but did not declare the capability.
    /// Checked on every call, not only at admission.
    #[serde(rename = "capability-denied")]
    CapabilityDenied,
    /// The skill could not run, or failed. Deliberately opaque.
    #[serde(rename = "skill-error")]
    SkillError,
    /// The skills the owner enabled, by name.
    #[serde(rename = "listed")]
    Listed {
        /// They, as many as fit one frame.
        skills: Vec<SkillEntry>,
        /// How many more there are than fit.
        more: u32,
    },
    /// What was read, fenced and labelled by the broker: guidance, never
    /// a grant.
    #[serde(rename = "text")]
    Text {
        /// The fenced text.
        text: String,
    },
    /// The skill lists no such file, or has no playbook.
    #[serde(rename = "no-such-file")]
    NoSuchFile,
    /// The file is larger than one read gives the agent.
    #[serde(rename = "too-large")]
    TooLarge {
        /// Its size.
        bytes: u64,
    },
    /// The file isn't text.
    #[serde(rename = "not-text")]
    NotText,
}

/// The most of one skill file a read gives the agent, in bytes: a
/// playbook's bound.
pub const MAX_SKILL_READ_BYTES: usize = 32 * 1024;

/// Largest skill input the protocol carries, in bytes.
///
/// Sized so that the worst-case encoded request (every byte a control
/// character, which JSON escapes as six) still fits one frame.
pub const MAX_SKILL_INPUT_BYTES: usize = 8 * 1024;
const _: () = assert!(crate::carried::fits(
    crate::carried::json(MAX_SKILL_INPUT_BYTES),
    crate::carried::AROUND,
    crate::MAX_FRAME_BYTES
));

/// Largest skill output the protocol carries, in bytes. Sized like
/// [`MAX_SKILL_INPUT_BYTES`], for the reply.
pub const MAX_SKILL_OUTPUT_BYTES: usize = 8 * 1024;
const _: () = assert!(crate::carried::fits(
    crate::carried::json(MAX_SKILL_OUTPUT_BYTES),
    crate::carried::AROUND,
    crate::MAX_FRAME_BYTES
));

/// A channel operation: the agent's post-handshake messaging vocabulary.
///
/// The agent never touches a channel socket directly. It asks the broker
/// to receive or send; the broker owns the endpoints, stamps identities,
/// and enforces the confirmation-rail boundary on state-changing sends.
///
/// Accounts: a channel that authenticates to its backend has
/// one or more accounts, whose secrets only the broker holds. The cell
/// names an account by the opaque handle [`Accounts`](ChannelOp::Accounts)
/// returned, never by anything secret; a credential-less channel (the
/// local one) takes no account.
///
/// Public because the channel protocol is a cross-crate contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", deny_unknown_fields)]
pub enum ChannelOp {
    /// Receive the next inbound message on `channel`, or
    /// [`NoMessage`](ChannelResult::NoMessage) if none is waiting.
    #[serde(rename = "receive")]
    Receive {
        /// The broker-assigned channel id.
        channel: String,
        /// The account handle to receive as, for a credentialed
        /// channel; absent for a credential-less one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
    /// List the accounts of `channel`, as broker-minted handles.
    #[serde(rename = "accounts")]
    Accounts {
        /// The broker-assigned channel id.
        channel: String,
    },
    /// Send `text` on `channel`. The broker stamps the sender from the
    /// authenticated peer before delivery — the agent cannot spoof it.
    ///
    /// The broker decides whether the send needs the confirmation rail
    ///: only a conversational reply — answering an inbound
    /// message the broker delivered on this channel, once — goes
    /// without an approval. Anything else is refused with
    /// [`Denied`](ChannelResult::Denied) unless `approval` carries a
    /// broker-minted token for exactly this channel and text.
    #[serde(rename = "send")]
    Send {
        /// The broker-assigned channel id.
        channel: String,
        /// The message text. Untrusted on receipt; the loop places it
        /// below the system prompt.
        text: String,
        /// The cell's own view that the message triggers external
        /// actions. It can put a send on the rail, never take one off:
        /// the broker classifies regardless.
        state_changing: bool,
        /// A broker-minted rail approval (`rail-v1-…`) for exactly this
        /// channel and text. Presenting one spends it; a string the
        /// broker did not mint, or an expired or mismatched token, is
        /// refused.
        approval: Option<String>,
        /// The account handle to send as, for a credentialed channel;
        /// absent for a credential-less one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
    },
}

/// One account of a credentialed channel, as the cell sees it: a
/// broker-minted handle and the operator's label for it. Neither is
/// secret, and neither derives from the secret.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ChannelAccount {
    /// Opaque, unguessable, valid on this session only.
    pub handle: String,
    /// The operator's name for the account (`work`, `personal`).
    pub label: String,
}

/// The broker's reply to one [`ChannelOp`].
///
/// Replies are per-operation and carry no more than the op asked for.
/// Failures that would leak internals collapse to opaque variants.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "r")]
pub enum ChannelResult {
    /// An inbound message. Sender and channel are broker-asserted.
    #[serde(rename = "message")]
    Message {
        /// Broker-stamped sender identity.
        sender: String,
        /// The channel this arrived on.
        channel: String,
        /// The message text.
        text: String,
    },
    /// No inbound message is waiting.
    #[serde(rename = "no-message")]
    NoMessage,
    /// The outbound message was delivered.
    #[serde(rename = "sent")]
    Sent,
    /// The op was denied: unknown channel, state-changing send without
    /// confirmation-rail approval, or no grant. The agent learns nothing
    /// beyond "no".
    #[serde(rename = "denied")]
    Denied,
    /// The channel backend failed. Deliberately opaque.
    #[serde(rename = "channel-error")]
    ChannelError,
    /// The channel's accounts, in label order. Empty for a
    /// credential-less channel.
    #[serde(rename = "accounts")]
    Accounts {
        /// One entry per configured account.
        accounts: Vec<ChannelAccount>,
    },
    /// The op named no account this session's broker minted for this
    /// channel: a forged, foreign, or missing handle on a credentialed
    /// channel, or any handle on a credential-less one. It tells the
    /// cell nothing it did not already hold.
    #[serde(rename = "unknown-account")]
    UnknownAccount,
    /// The broker's output gate redacted the message: a notice
    /// naming the category and the event was delivered in its place.
    /// The flagged text is not echoed back.
    #[serde(rename = "redacted")]
    Redacted {
        /// The category it was redacted under.
        category: String,
        /// The redaction's event id, which the operator reviews it by.
        event_id: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a cell sends names no field its request doesn't (WO-027): at
    /// the top, in a nested input, schedule or grant, and in an op that
    /// takes no fields.
    #[test]
    fn a_session_request_with_a_field_it_doesnt_name_is_refused() {
        let read = |json: &str| serde_json::from_str::<SessionRequest>(json);
        let build = r#"{"kind":"artifact","op":"build","build_kind":"page","builder":"b@1.0.0","inputs":[{"name":"a","content":"x"}]}"#;
        let create = r#"{"kind":"schedule","op":"create","when":{"every":"once","at":"2026-12-01T09:00","tz":"UTC"},"task":"t","grants":[{"grant":"channel-send","channel":"local"}],"channel":"local"}"#;
        for json in [
            r#"{"kind":"egress","op":"mint-surrogate","destination":"d:443","ttl_secs":60}"#,
            build,
            create,
            r#"{"kind":"browser","op":"read"}"#,
        ] {
            assert!(read(json).is_ok(), "{json}: {:?}", read(json).err());
        }
        for (json, what) in [
            (
                r#"{"kind":"egress","op":"mint-surrogate","destination":"d:443","ttl_secs":60,"note":"x"}"#
                    .to_owned(),
                "at the top",
            ),
            (
                build.replace(r#""content":"x"}"#, r#""content":"x","note":"y"}"#),
                "in an input",
            ),
            (
                create.replace(r#""tz":"UTC"}"#, r#""tz":"UTC","note":1}"#),
                "in a schedule",
            ),
            (
                create.replace(r#""channel":"local"}]"#, r#""channel":"local","note":1}]"#),
                "in a grant",
            ),
            (
                r#"{"kind":"browser","op":"read","note":"x"}"#.to_owned(),
                "in an op that takes no fields",
            ),
        ] {
            assert!(read(&json).is_err(), "taken {what}: {json}");
        }
    }

    #[test]
    fn egress_op_serde_round_trip() {
        // Pins the wire tags: the JSON shape is the cross-crate contract.
        let op = EgressOp::MintSurrogate {
            destination: String::from("api.github.com:443"),
            ttl_secs: 3600,
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(
            json,
            br#"{"op":"mint-surrogate","destination":"api.github.com:443","ttl_secs":3600}"#
                .as_slice()
        );
        assert_eq!(serde_json::from_slice::<EgressOp>(&json).unwrap(), op);

        let op = EgressOp::Egress {
            method: String::from("GET"),
            destination: String::from("api.github.com:443"),
            path: String::from("/user"),
            headers: vec![(String::from("Accept"), String::from("application/json"))],
            body_b64: String::new(),
            surrogate_b64: String::from("c3Vycm9nYXRl"),
            staged: 7,
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(serde_json::from_slice::<EgressOp>(&json).unwrap(), op);

        let result = EgressResult::Ok {
            status: 200,
            headers: vec![],
            body_b64: String::from("aGVsbG8="),
            more: 0,
        };
        let json = serde_json::to_vec(&result).unwrap();
        assert_eq!(
            json,
            br#"{"r":"ok","status":200,"headers":[],"body_b64":"aGVsbG8=","more":0}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<EgressResult>(&json).unwrap(),
            result
        );
    }

    #[test]
    fn egress_bodies_in_parts_have_their_own_tags() {
        // v13: a body too large for one frame moves in parts.
        let cases: [(EgressOp, &[u8]); 2] = [
            (
                EgressOp::Stage {
                    part_b64: String::from("cGFydA=="),
                },
                br#"{"op":"stage","part_b64":"cGFydA=="}"#,
            ),
            (EgressOp::Read {}, br#"{"op":"read"}"#),
        ];
        for (op, json) in cases {
            assert_eq!(serde_json::to_vec(&op).unwrap(), json);
            assert_eq!(serde_json::from_slice::<EgressOp>(json).unwrap(), op);
        }
        let cases: [(EgressResult, &[u8]); 2] = [
            (
                EgressResult::Staged { held: 32_768 },
                br#"{"r":"staged","held":32768}"#,
            ),
            (
                EgressResult::Part {
                    body_b64: String::from("cGFydA=="),
                    more: 4,
                },
                br#"{"r":"part","body_b64":"cGFydA==","more":4}"#,
            ),
        ];
        for (result, json) in cases {
            assert_eq!(serde_json::to_vec(&result).unwrap(), json);
            assert_eq!(
                serde_json::from_slice::<EgressResult>(json).unwrap(),
                result
            );
        }
        // A body sent whole needs neither field.
        let op: EgressOp = serde_json::from_slice(
            br#"{"op":"egress","method":"GET","destination":"d:443","path":"/","headers":[],"body_b64":"","surrogate_b64":"s"}"#,
        )
        .unwrap();
        assert!(matches!(op, EgressOp::Egress { staged: 0, .. }));
        let result: EgressResult =
            serde_json::from_slice(br#"{"r":"ok","status":200,"headers":[],"body_b64":""}"#)
                .unwrap();
        assert!(matches!(result, EgressResult::Ok { more: 0, .. }));
        assert_eq!(EGRESS_PART_BYTES, 32 << 10);
    }

    #[test]
    fn egress_op_rejects_unknown_tag() {
        // A frame claiming an op the protocol has no variant for must
        // not decode: unknown traffic is never acted on.
        let json = br#"{"op":"egress-admin","destination":"x"}"#;
        assert!(serde_json::from_slice::<EgressOp>(json).is_err());
    }

    #[test]
    fn session_request_serde_round_trip() {
        let req = SessionRequest::Egress(EgressOp::MintSurrogate {
            destination: String::from("api.github.com:443"),
            ttl_secs: 3600,
        });
        let json = serde_json::to_vec(&req).unwrap();
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(&json).unwrap(),
            req
        );

        let resp = SessionResponse::Egress(EgressResult::Denied);
        let json = serde_json::to_vec(&resp).unwrap();
        assert_eq!(json, br#"{"kind":"egress","r":"denied"}"#.as_slice());
        assert_eq!(
            serde_json::from_slice::<SessionResponse>(&json).unwrap(),
            resp
        );
    }

    #[test]
    fn session_request_rejects_unknown_kind() {
        let json = br#"{"kind":"admin","op":"fetch","name":"x"}"#;
        assert!(serde_json::from_slice::<SessionRequest>(json).is_err());
        // Retired in v46 (#1282): a cell asks for nothing in the vault.
        for json in [
            br#"{"kind":"vault","op":"fetch","name":"x"}"#.as_slice(),
            br#"{"kind":"vault","op":"store","name":"x","secret_b64":"eA=="}"#,
            br#"{"kind":"vault","op":"remove","name":"x"}"#,
        ] {
            assert!(serde_json::from_slice::<SessionRequest>(json).is_err());
        }
        let reply = br#"{"kind":"vault","r":"denied"}"#;
        assert!(serde_json::from_slice::<SessionResponse>(reply).is_err());
        // The owner's word on a file is no cell's to give (#612).
        for json in [
            br#"{"action":"answer_file","upload_id":"file-1","give":true}"#.as_slice(),
            br#"{"kind":"answer_file","upload_id":"file-1","give":true}"#,
        ] {
            assert!(serde_json::from_slice::<SessionRequest>(json).is_err());
        }
    }

    #[test]
    fn channel_op_serde_round_trip() {
        // Pins the wire tags: the JSON shape is the cross-crate contract.
        let op = ChannelOp::Receive {
            channel: String::from("local"),
            account: None,
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(json, br#"{"op":"receive","channel":"local"}"#.as_slice());
        assert_eq!(serde_json::from_slice::<ChannelOp>(&json).unwrap(), op);

        let op = ChannelOp::Send {
            channel: String::from("local"),
            text: String::from("hello"),
            state_changing: false,
            approval: None,
            account: None,
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(serde_json::from_slice::<ChannelOp>(&json).unwrap(), op);

        let op = ChannelOp::Send {
            channel: String::from("local"),
            text: String::from("rm -rf /"),
            state_changing: true,
            approval: Some(String::from("rail-token-123")),
            account: None,
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(serde_json::from_slice::<ChannelOp>(&json).unwrap(), op);

        let result = ChannelResult::Message {
            sender: String::from("uid:1000"),
            channel: String::from("local"),
            text: String::from("hi"),
        };
        let json = serde_json::to_vec(&result).unwrap();
        assert_eq!(
            json,
            br#"{"r":"message","sender":"uid:1000","channel":"local","text":"hi"}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<ChannelResult>(&json).unwrap(),
            result
        );
    }

    #[test]
    fn channel_account_wire_forms_are_pinned() {
        // an account handle rides on receive and send, and is
        // omitted entirely for a credential-less channel — the forms
        // above are byte-identical to before accounts existed.
        let op = ChannelOp::Receive {
            channel: String::from("mail"),
            account: Some(String::from("acct-v1-ab")),
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(
            json,
            br#"{"op":"receive","channel":"mail","account":"acct-v1-ab"}"#.as_slice()
        );
        assert_eq!(serde_json::from_slice::<ChannelOp>(&json).unwrap(), op);

        let op = ChannelOp::Send {
            channel: String::from("mail"),
            text: String::from("hi"),
            state_changing: false,
            approval: None,
            account: Some(String::from("acct-v1-ab")),
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(
            json,
            br#"{"op":"send","channel":"mail","text":"hi","state_changing":false,"approval":null,"account":"acct-v1-ab"}"#
                .as_slice()
        );
        assert_eq!(serde_json::from_slice::<ChannelOp>(&json).unwrap(), op);

        let op = ChannelOp::Accounts {
            channel: String::from("mail"),
        };
        let json = serde_json::to_vec(&op).unwrap();
        assert_eq!(json, br#"{"op":"accounts","channel":"mail"}"#.as_slice());
        assert_eq!(serde_json::from_slice::<ChannelOp>(&json).unwrap(), op);

        let result = ChannelResult::Accounts {
            accounts: vec![ChannelAccount {
                handle: String::from("acct-v1-ab"),
                label: String::from("work"),
            }],
        };
        let json = serde_json::to_vec(&result).unwrap();
        assert_eq!(
            json,
            br#"{"r":"accounts","accounts":[{"handle":"acct-v1-ab","label":"work"}]}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<ChannelResult>(&json).unwrap(),
            result
        );

        let json = serde_json::to_vec(&ChannelResult::UnknownAccount).unwrap();
        assert_eq!(json, br#"{"r":"unknown-account"}"#.as_slice());
        assert_eq!(
            serde_json::from_slice::<ChannelResult>(&json).unwrap(),
            ChannelResult::UnknownAccount
        );

        let result = ChannelResult::Redacted {
            category: String::from("secret"),
            event_id: String::from("red-1-2-3"),
        };
        let json = serde_json::to_vec(&result).unwrap();
        assert_eq!(
            json,
            br#"{"r":"redacted","category":"secret","event_id":"red-1-2-3"}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<ChannelResult>(&json).unwrap(),
            result
        );
    }

    #[test]
    fn a_missing_or_null_timezone_decodes_as_the_empty_name() {
        // A missing or null timezone decodes, as the empty name, so the
        // broker can refuse it by name.
        for bare in [
            r#"{"every":"once","at":"2026-10-01T09:00"}"#,
            r#"{"every":"once","at":"2026-10-01T09:00","tz":null}"#,
        ] {
            assert_eq!(
                serde_json::from_str::<ScheduleSpec>(bare).unwrap(),
                ScheduleSpec::Once {
                    at: String::from("2026-10-01T09:00"),
                    tz: String::new(),
                }
            );
        }
        for bare in [
            r#"{"every":"cron","expr":"0 9 * * *"}"#,
            r#"{"every":"cron","expr":"0 9 * * *","tz":null}"#,
        ] {
            let mut decoder = serde_json::Deserializer::from_str(bare);
            assert_eq!(
                ScheduleSpec::deserialize(&mut decoder).unwrap(),
                ScheduleSpec::Cron {
                    expr: String::from("0 9 * * *"),
                    tz: String::new(),
                }
            );
        }
        // Anything else malformed still fails to decode.
        for bad in [
            r#"{"every":"cron","tz":"UTC"}"#,
            r#"{"every":"once","at":"x","tz":3}"#,
            r#"{"every":"weekly","tz":"UTC"}"#,
        ] {
            assert!(serde_json::from_str::<ScheduleSpec>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_schedule_list_wire_forms_are_pinned() {
        let list = SessionRequest::Schedule(ScheduleOp::List { after: None });
        assert_eq!(
            serde_json::to_string(&list).unwrap(),
            r#"{"kind":"schedule","op":"list"}"#
        );
        let resumed = SessionRequest::Schedule(ScheduleOp::List {
            after: Some(String::from("sch-1")),
        });
        let json = serde_json::to_string(&resumed).unwrap();
        assert_eq!(json, r#"{"kind":"schedule","op":"list","after":"sch-1"}"#);
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            resumed
        );
        let listed = ScheduleResult::Listed {
            schedules: vec![ScheduleSummary {
                id: String::from("sch-1"),
                kind: ScheduleKind::Feed,
                when: ScheduleSpec::Cron {
                    expr: String::from("0 8 * * *"),
                    tz: String::from("UTC"),
                },
                channel: String::from("local"),
                grants: vec![ScheduleGrant::ChannelSend {
                    channel: String::from("local"),
                }],
                grants_not_shown: 0,
                next_due: 1_790_000_000,
                held: None,
                task: None,
                keeps_running: false,
                script: None,
            }],
            next: Some(String::from("sch-1")),
        };
        let json = serde_json::to_string(&listed).unwrap();
        assert_eq!(
            json,
            r#"{"result":"listed","schedules":[{"id":"sch-1","kind":"feed","when":{"every":"cron","expr":"0 8 * * *","tz":"UTC"},"channel":"local","grants":[{"grant":"channel-send","channel":"local"}],"next_due":1790000000}],"next":"sch-1"}"#
        );
        // The owner's task text, when shown, is one more field.
        let ScheduleResult::Listed { schedules, .. } = &listed else {
            unreachable!("built as a listing");
        };
        let mut owners = schedules.first().unwrap().clone();
        owners.task = Some(String::from("Stretch for five minutes"));
        let shown = serde_json::to_value(&owners).unwrap();
        assert_eq!(
            shown.get("task"),
            Some(&serde_json::json!("Stretch for five minutes"))
        );
        assert_eq!(
            serde_json::from_value::<ScheduleSummary>(shown).unwrap(),
            owners
        );
        assert_eq!(
            serde_json::from_str::<ScheduleResult>(&json).unwrap(),
            listed
        );
        // One the owner marked to keep running while they're away says so
        // (v45); one that doesn't keeps the field off the wire.
        let mut kept = schedules.first().unwrap().clone();
        kept.keeps_running = true;
        let kept_json = serde_json::to_value(&kept).unwrap();
        assert_eq!(
            kept_json.get("keeps_running"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            serde_json::from_value::<ScheduleSummary>(kept_json).unwrap(),
            kept
        );
        // So does one with grants the caller isn't shown (v50).
        kept.grants_not_shown = 2;
        let kept_json = serde_json::to_value(&kept).unwrap();
        assert_eq!(
            kept_json.get("grants_not_shown"),
            Some(&serde_json::json!(2))
        );
        assert_eq!(
            serde_json::from_value::<ScheduleSummary>(kept_json).unwrap(),
            kept
        );
        assert_eq!(
            serde_json::to_string(&ScheduleKind::Task).unwrap(),
            r#""task""#
        );
    }

    /// v45: the owner marks a schedule to keep running while they're
    /// away, and is answered whether it does.
    #[test]
    fn keep_running_wire_forms_are_pinned() {
        let op = ScheduleOp::KeepRunning {
            id: String::from("sch-1"),
            on: true,
        };
        let json = serde_json::to_string(&op).unwrap();
        assert_eq!(json, r#"{"op":"keep-running","id":"sch-1","on":true}"#);
        assert_eq!(serde_json::from_str::<ScheduleOp>(&json).unwrap(), op);
        let answered = ScheduleResult::KeepsRunning { on: false };
        let json = serde_json::to_string(&answered).unwrap();
        assert_eq!(json, r#"{"result":"keeps-running","on":false}"#);
        assert_eq!(
            serde_json::from_str::<ScheduleResult>(&json).unwrap(),
            answered
        );
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// v50 of the local API: the hooks on hold, listed for the owner.
    #[test]
    fn held_hooks_wire_forms_are_pinned() {
        let op = ScheduleOp::ListHeldHooks { after: None };
        let json = serde_json::to_string(&op).unwrap();
        assert_eq!(json, r#"{"op":"list-held-hooks"}"#);
        assert_eq!(serde_json::from_str::<ScheduleOp>(&json).unwrap(), op);
        let answered = ScheduleResult::HeldHooks {
            hooks: vec![HeldHook {
                id: String::from("hk-1"),
                source: HookSource::ChannelMessage {
                    channel: String::from("local"),
                },
            }],
            next: Some(String::from("hk-1")),
        };
        let json = serde_json::to_string(&answered).unwrap();
        assert_eq!(
            json,
            r#"{"result":"held-hooks","hooks":[{"id":"hk-1","source":{"source":"channel-message","channel":"local"}}],"next":"hk-1"}"#
        );
        assert_eq!(
            serde_json::from_str::<ScheduleResult>(&json).unwrap(),
            answered
        );
    }

    #[test]
    fn schedule_wire_forms_are_pinned() {
        let create = SessionRequest::Schedule(ScheduleOp::Create {
            when: ScheduleSpec::Cron {
                expr: String::from("0 9 * * 1-5"),
                tz: String::from("Europe/Berlin"),
            },
            task: String::from("summarize"),
            grants: vec![
                ScheduleGrant::ChannelSend {
                    channel: String::from("local"),
                },
                ScheduleGrant::Vault {
                    action: String::from("fetch"),
                    name: String::from("app-token"),
                },
            ],
            channel: String::from("local"),
        });
        let json = serde_json::to_string(&create).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"schedule","op":"create","when":{"every":"cron","expr":"0 9 * * 1-5","tz":"Europe/Berlin"},"task":"summarize","grants":[{"grant":"channel-send","channel":"local"},{"grant":"vault","action":"fetch","name":"app-token"}],"channel":"local"}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            create
        );

        for (grant, json) in [
            (
                ScheduleGrant::Egress {
                    destination: String::from("a:1"),
                },
                r#"{"grant":"egress","destination":"a:1"}"#,
            ),
            (
                ScheduleGrant::Memory {
                    scope: String::from("user"),
                    action: String::from("recall"),
                },
                r#"{"grant":"memory","scope":"user","action":"recall"}"#,
            ),
            (
                ScheduleGrant::Goals {
                    action: String::from("goal-create"),
                },
                r#"{"grant":"goals","action":"goal-create"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&grant).unwrap(), json);
        }
    }

    #[test]
    fn schedule_replies_are_pinned() {
        let cancel = SessionRequest::Schedule(ScheduleOp::Cancel {
            id: String::from("sch-1"),
        });
        assert_eq!(
            serde_json::to_string(&cancel).unwrap(),
            r#"{"kind":"schedule","op":"cancel","id":"sch-1"}"#
        );
        for (result, json) in [
            (
                ScheduleResult::Created {
                    id: String::from("sch-1"),
                },
                r#"{"kind":"schedule","result":"created","id":"sch-1"}"#,
            ),
            (
                ScheduleResult::Cancelled,
                r#"{"kind":"schedule","result":"cancelled"}"#,
            ),
            (
                ScheduleResult::NotFound,
                r#"{"kind":"schedule","result":"not-found"}"#,
            ),
            (
                ScheduleResult::Refused {
                    reason: ScheduleRefusal::MissingTimezone,
                },
                r#"{"kind":"schedule","result":"refused","reason":"missing-timezone"}"#,
            ),
            (
                ScheduleResult::Denied,
                r#"{"kind":"schedule","result":"denied"}"#,
            ),
            (
                ScheduleResult::ScheduleError,
                r#"{"kind":"schedule","result":"schedule-error"}"#,
            ),
        ] {
            let response = SessionResponse::Schedule(result);
            assert_eq!(serde_json::to_string(&response).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionResponse>(json).unwrap(),
                response
            );
        }
    }

    #[test]
    fn followup_and_hook_wire_forms_are_pinned() {
        let followup = SessionRequest::Schedule(ScheduleOp::Followup {
            task: String::from("check again"),
            delay_secs: 600,
            grants: vec![ScheduleGrant::ChannelSend {
                channel: String::from("local"),
            }],
        });
        let json = serde_json::to_string(&followup).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"schedule","op":"followup","task":"check again","delay_secs":600,"grants":[{"grant":"channel-send","channel":"local"}]}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            followup
        );
        let create = SessionRequest::Hook(HookOp::Create {
            source: HookSource::ChannelMessage {
                channel: String::from("local"),
            },
            task: String::from("triage"),
            grants: Vec::new(),
            channel: String::from("local"),
        });
        let json = serde_json::to_string(&create).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"hook","op":"create","source":{"source":"channel-message","channel":"local"},"task":"triage","grants":[],"channel":"local"}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            create
        );
        let finished = HookSource::ScheduleRunFinished {
            schedule_id: String::from("sch-1"),
        };
        assert_eq!(
            serde_json::to_string(&finished).unwrap(),
            r#"{"source":"schedule-run-finished","schedule_id":"sch-1"}"#
        );
        assert_eq!(finished.to_string(), "schedule-run-finished:sch-1");
        assert_eq!(
            HookSource::ChannelMessage {
                channel: String::from("local")
            }
            .to_string(),
            "channel-message:local"
        );
        // The source set is closed: anything else does not decode.
        for bad in [
            r#"{"source":"webhook","url":"x"}"#,
            r#"{"source":"channel-message"}"#,
            r#""channel-message:local""#,
        ] {
            assert!(serde_json::from_str::<HookSource>(bad).is_err(), "{bad}");
        }
        let cancel = SessionRequest::Hook(HookOp::Cancel {
            id: String::from("hk-1"),
        });
        assert_eq!(
            serde_json::to_string(&cancel).unwrap(),
            r#"{"kind":"hook","op":"cancel","id":"hk-1"}"#
        );
    }

    #[test]
    fn hook_replies_and_new_refusals_are_pinned() {
        for (result, json) in [
            (
                HookResult::Created {
                    id: String::from("hk-1"),
                },
                r#"{"kind":"hook","result":"created","id":"hk-1"}"#,
            ),
            (
                HookResult::Cancelled,
                r#"{"kind":"hook","result":"cancelled"}"#,
            ),
            (
                HookResult::NotFound,
                r#"{"kind":"hook","result":"not-found"}"#,
            ),
            (
                HookResult::Refused {
                    reason: ScheduleRefusal::UnknownSource,
                },
                r#"{"kind":"hook","result":"refused","reason":"unknown-source"}"#,
            ),
            (HookResult::Denied, r#"{"kind":"hook","result":"denied"}"#),
            (
                HookResult::HookError,
                r#"{"kind":"hook","result":"hook-error"}"#,
            ),
        ] {
            let response = SessionResponse::Hook(result);
            assert_eq!(serde_json::to_string(&response).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionResponse>(json).unwrap(),
                response
            );
        }
        for (reason, json) in [
            (ScheduleRefusal::MaxFollowupDepth, r#""max-followup-depth""#),
            (ScheduleRefusal::FollowupTaken, r#""followup-taken""#),
            (ScheduleRefusal::BadDelay, r#""bad-delay""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
    }

    #[test]
    fn artifact_wire_forms_are_pinned() {
        let build = SessionRequest::Artifact(ArtifactOp::Build {
            build_kind: String::from("document"),
            builder: String::from("doc@1.0.0"),
            inputs: vec![ArtifactInput {
                name: String::from("body"),
                content: String::from("hello"),
            }],
        });
        let json = serde_json::to_string(&build).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"artifact","op":"build","build_kind":"document","builder":"doc@1.0.0","inputs":[{"name":"body","content":"hello"}]}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            build
        );
        let deliver = SessionRequest::Artifact(ArtifactOp::Deliver {
            build: String::from("art-1"),
            to: DeliveryTarget::Workspace {
                name: String::from("out.md"),
            },
        });
        let json = serde_json::to_string(&deliver).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"artifact","op":"deliver","build":"art-1","to":{"target":"workspace","name":"out.md"}}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            deliver
        );
        assert_eq!(
            serde_json::to_string(&DeliveryTarget::Channel {
                channel: String::from("local")
            })
            .unwrap(),
            r#"{"target":"channel","channel":"local"}"#
        );
        for (op, json) in [
            (
                ArtifactOp::Describe {
                    build: String::from("art-1"),
                },
                r#"{"kind":"artifact","op":"describe","build":"art-1"}"#,
            ),
            (
                ArtifactOp::CaptureIdea {
                    text: String::from("a zine"),
                    from: None,
                },
                r#"{"kind":"artifact","op":"capture-idea","text":"a zine"}"#,
            ),
            (
                ArtifactOp::RefineIdea {
                    idea: String::from("idea-1"),
                    text: String::from("a zine, 8 pages"),
                },
                r#"{"kind":"artifact","op":"refine-idea","idea":"idea-1","text":"a zine, 8 pages"}"#,
            ),
            (
                ArtifactOp::BuildIdea {
                    idea: String::from("idea-1"),
                    build_kind: String::from("page"),
                    builder: String::from("page@1.0.0"),
                },
                r#"{"kind":"artifact","op":"build-idea","idea":"idea-1","build_kind":"page","builder":"page@1.0.0"}"#,
            ),
        ] {
            let request = SessionRequest::Artifact(op);
            assert_eq!(serde_json::to_string(&request).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionRequest>(json).unwrap(),
                request
            );
        }
    }

    #[test]
    fn artifact_result_wire_forms_are_pinned() {
        let inspection = ArtifactInspection {
            verdict: InspectionVerdict::Fail,
            content_type: String::from("text/html"),
            findings: vec![InspectionFinding {
                check: String::from("script"),
                detail: String::from("the page runs a script"),
            }],
        };
        let inspected = r#"{"verdict":"fail","content_type":"text/html","findings":[{"check":"script","detail":"the page runs a script"}]}"#;
        for (result, json) in [
            (
                ArtifactResult::Built {
                    build: String::from("art-1"),
                    output_hash: String::from("ab"),
                    builder: String::from("doc@1.0.0"),
                    signer: String::from("cd"),
                    attribution: String::from("built by verified builder doc@1.0.0"),
                    inspection: inspection.clone(),
                },
                format!(
                    r#"{{"kind":"artifact","result":"built","build":"art-1","output_hash":"ab","builder":"doc@1.0.0","signer":"cd","attribution":"built by verified builder doc@1.0.0","inspection":{inspected}}}"#
                ),
            ),
            (
                ArtifactResult::BuildFailed {
                    reason: BuildFailure::CapabilityDenied,
                },
                String::from(
                    r#"{"kind":"artifact","result":"build-failed","reason":"capability-denied"}"#,
                ),
            ),
            (
                ArtifactResult::Delivered { inspection },
                format!(r#"{{"kind":"artifact","result":"delivered","inspection":{inspected}}}"#),
            ),
            (
                ArtifactResult::Described {
                    view: ArtifactView {
                        build: String::from("art-1"),
                        kind: String::from("page"),
                        state: BuildState::Completed,
                        attribution: Some(String::from("a")),
                        inspection: None,
                        output_hash: Some(String::from("ab")),
                        idea: Some(IdeaRef {
                            idea: String::from("idea-1"),
                            revision: 2,
                            sha256: String::from("ef"),
                        }),
                        delivered: 1,
                    },
                },
                String::from(
                    r#"{"kind":"artifact","result":"described","view":{"build":"art-1","kind":"page","state":"completed","attribution":"a","inspection":null,"output_hash":"ab","idea":{"idea":"idea-1","revision":2,"sha256":"ef"},"delivered":1}}"#,
                ),
            ),
            (
                ArtifactResult::UnknownBuild,
                String::from(r#"{"kind":"artifact","result":"unknown-build"}"#),
            ),
            (
                ArtifactResult::IdeaSaved {
                    idea: String::from("idea-1"),
                    revision: 1,
                },
                String::from(
                    r#"{"kind":"artifact","result":"idea-saved","idea":"idea-1","revision":1}"#,
                ),
            ),
            (
                ArtifactResult::IdeaRefused {
                    reason: IdeaRefusal::BadText,
                },
                String::from(r#"{"kind":"artifact","result":"idea-refused","reason":"bad-text"}"#),
            ),
            (
                ArtifactResult::Refused {
                    reason: DeliveryRefusal::GateError,
                },
                String::from(r#"{"kind":"artifact","result":"refused","reason":"gate-error"}"#),
            ),
            (
                ArtifactResult::Denied,
                String::from(r#"{"kind":"artifact","result":"denied"}"#),
            ),
            (
                ArtifactResult::ArtifactError,
                String::from(r#"{"kind":"artifact","result":"artifact-error"}"#),
            ),
        ] {
            let response = SessionResponse::Artifact(result);
            assert_eq!(serde_json::to_string(&response).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionResponse>(&json).unwrap(),
                response
            );
        }
    }

    #[test]
    fn space_op_wire_forms_are_pinned_and_no_op_enumerates() {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        for (op, json) in [
            (
                SpaceOp::Create {
                    name: String::from("Garden"),
                    grants: vec![send.clone()],
                },
                r#"{"kind":"space","op":"create","name":"Garden","grants":[{"grant":"channel-send","channel":"local"}]}"#,
            ),
            (
                SpaceOp::Join {
                    space: String::from("spc-1"),
                },
                r#"{"kind":"space","op":"join","space":"spc-1"}"#,
            ),
            (
                SpaceOp::Put {
                    space: String::from("spc-1"),
                    ticket: String::from("adm-1"),
                    key: String::from("plan"),
                    value: String::from("v"),
                },
                r#"{"kind":"space","op":"put","space":"spc-1","ticket":"adm-1","key":"plan","value":"v"}"#,
            ),
            (
                SpaceOp::Get {
                    space: String::from("spc-1"),
                    ticket: String::from("adm-1"),
                    key: String::from("plan"),
                },
                r#"{"kind":"space","op":"get","space":"spc-1","ticket":"adm-1","key":"plan"}"#,
            ),
            (
                SpaceOp::Remove {
                    space: String::from("spc-1"),
                    ticket: String::from("adm-1"),
                    key: String::from("plan"),
                },
                r#"{"kind":"space","op":"remove","space":"spc-1","ticket":"adm-1","key":"plan"}"#,
            ),
            (
                SpaceOp::AddTask {
                    space: String::from("spc-1"),
                    ticket: String::from("adm-1"),
                    task: String::from("water"),
                    grants: vec![send],
                    channel: String::from("local"),
                },
                r#"{"kind":"space","op":"add-task","space":"spc-1","ticket":"adm-1","task":"water","grants":[{"grant":"channel-send","channel":"local"}],"channel":"local"}"#,
            ),
            (
                SpaceOp::RunTask {
                    space: String::from("spc-1"),
                    ticket: String::from("adm-1"),
                    task: String::from("tsk-1"),
                },
                r#"{"kind":"space","op":"run-task","space":"spc-1","ticket":"adm-1","task":"tsk-1"}"#,
            ),
        ] {
            let request = SessionRequest::Space(op);
            assert_eq!(serde_json::to_string(&request).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionRequest>(json).unwrap(),
                request
            );
        }
        // No op enumerates: these are not space ops at all.
        for op in ["list", "dump", "export", "sync", "list-items", "members"] {
            let json = format!(r#"{{"kind":"space","op":"{op}","space":"spc-1"}}"#);
            assert!(
                serde_json::from_str::<SessionRequest>(&json).is_err(),
                "{op}"
            );
        }
    }

    #[test]
    fn space_result_wire_forms_are_pinned() {
        for (result, json) in [
            (
                SpaceResult::Created {
                    space: String::from("spc-1"),
                },
                r#"{"kind":"space","result":"created","space":"spc-1"}"#,
            ),
            (
                SpaceResult::Admitted {
                    space: String::from("spc-1"),
                    ticket: String::from("adm-1"),
                    expires_at: 1_790_000_900,
                },
                r#"{"kind":"space","result":"admitted","space":"spc-1","ticket":"adm-1","expires_at":1790000900}"#,
            ),
            (SpaceResult::Stored, r#"{"kind":"space","result":"stored"}"#),
            (
                SpaceResult::Value {
                    value: String::from("v"),
                },
                r#"{"kind":"space","result":"value","value":"v"}"#,
            ),
            (
                SpaceResult::Removed,
                r#"{"kind":"space","result":"removed"}"#,
            ),
            (
                SpaceResult::TaskAdded {
                    task: String::from("tsk-1"),
                },
                r#"{"kind":"space","result":"task-added","task":"tsk-1"}"#,
            ),
            (
                SpaceResult::TaskQueued {
                    schedule: String::from("sch-1"),
                },
                r#"{"kind":"space","result":"task-queued","schedule":"sch-1"}"#,
            ),
            (
                SpaceResult::Refused {
                    reason: SpaceRefusal::StaleAdmission,
                },
                r#"{"kind":"space","result":"refused","reason":"stale-admission"}"#,
            ),
            (SpaceResult::Denied, r#"{"kind":"space","result":"denied"}"#),
            (
                SpaceResult::SpaceError,
                r#"{"kind":"space","result":"space-error"}"#,
            ),
        ] {
            let response = SessionResponse::Space(result);
            assert_eq!(serde_json::to_string(&response).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionResponse>(json).unwrap(),
                response
            );
        }
        for (reason, json) in [
            (SpaceRefusal::NoSuchSpace, r#""no-such-space""#),
            (SpaceRefusal::NotAdmitted, r#""not-admitted""#),
            (SpaceRefusal::StaleAdmission, r#""stale-admission""#),
            (SpaceRefusal::PeerChanged, r#""peer-changed""#),
            (SpaceRefusal::Expired, r#""expired""#),
            (SpaceRefusal::BadName, r#""bad-name""#),
            (SpaceRefusal::BadKey, r#""bad-key""#),
            (SpaceRefusal::BadValue, r#""bad-value""#),
            (SpaceRefusal::NoSuchItem, r#""no-such-item""#),
            (SpaceRefusal::ExceedsGrants, r#""exceeds-grants""#),
            (SpaceRefusal::BadTask, r#""bad-task""#),
            (SpaceRefusal::NoSuchTask, r#""no-such-task""#),
            (SpaceRefusal::Full, r#""full""#),
            (SpaceRefusal::NotAllowed, r#""not-allowed""#),
            (SpaceRefusal::SchedulerOff, r#""scheduler-off""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
    }

    #[test]
    fn sync_and_media_op_wire_forms_are_pinned() {
        let base = || (String::from("spc-1"), String::from("adm-1"));
        let (space, ticket) = base();
        for (op, json) in [
            (
                SpaceOp::Pair {
                    space: space.clone(),
                    ticket: ticket.clone(),
                },
                r#"{"kind":"space","op":"pair","space":"spc-1","ticket":"adm-1"}"#,
            ),
            (
                SpaceOp::SyncPull {
                    space: space.clone(),
                    ticket: ticket.clone(),
                    since: 7,
                },
                r#"{"kind":"space","op":"sync-pull","space":"spc-1","ticket":"adm-1","since":7}"#,
            ),
            (
                SpaceOp::SyncPush {
                    space: space.clone(),
                    ticket: ticket.clone(),
                    changes: vec![
                        SyncChange {
                            key: String::from("a"),
                            value: Some(String::from("v")),
                            base: 3,
                        },
                        SyncChange {
                            key: String::from("b"),
                            value: None,
                            base: 0,
                        },
                    ],
                },
                r#"{"kind":"space","op":"sync-push","space":"spc-1","ticket":"adm-1","changes":[{"key":"a","value":"v","base":3},{"key":"b","value":null,"base":0}]}"#,
            ),
            (
                SpaceOp::Conflicts {
                    space: space.clone(),
                    ticket: ticket.clone(),
                    after: 2,
                },
                r#"{"kind":"space","op":"conflicts","space":"spc-1","ticket":"adm-1","after":2}"#,
            ),
            (
                SpaceOp::PutMedia {
                    media_kind: String::from("image"),
                    space: space.clone(),
                    ticket: ticket.clone(),
                    data: String::from("iVBO"),
                },
                r#"{"kind":"space","op":"put-media","media_kind":"image","space":"spc-1","ticket":"adm-1","data":"iVBO"}"#,
            ),
            (
                SpaceOp::GetMedia {
                    space,
                    ticket,
                    media: String::from("med-1"),
                },
                r#"{"kind":"space","op":"get-media","space":"spc-1","ticket":"adm-1","media":"med-1"}"#,
            ),
        ] {
            let request = SessionRequest::Space(op);
            assert_eq!(serde_json::to_string(&request).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionRequest>(json).unwrap(),
                request
            );
        }
    }

    #[test]
    fn sync_and_media_result_wire_forms_are_pinned() {
        for (result, json) in [
            (
                SpaceResult::PairingCode {
                    code: String::from("pair-1"),
                    expires_at: 9,
                },
                r#"{"result":"pairing-code","code":"pair-1","expires_at":9}"#,
            ),
            (
                SpaceResult::Changes {
                    changes: vec![SyncItem {
                        key: String::from("a"),
                        value: None,
                        version: 4,
                        writer: String::from("device:dev-1"),
                    }],
                    head: 4,
                    more: false,
                },
                r#"{"result":"changes","changes":[{"key":"a","value":null,"version":4,"writer":"device:dev-1"}],"head":4,"more":false}"#,
            ),
            (
                SpaceResult::Pushed {
                    head: 5,
                    conflicts: 1,
                },
                r#"{"result":"pushed","head":5,"conflicts":1}"#,
            ),
            (
                SpaceResult::ConflictLog {
                    entries: vec![ConflictEntry {
                        seq: 1,
                        key: String::from("a"),
                        lost: Some(String::from("old")),
                        lost_version: 2,
                        lost_writer: String::from("uid:1000"),
                        winner: String::from("device:dev-1"),
                        won_version: 3,
                        at: 8,
                    }],
                    dropped: 0,
                    more: false,
                },
                r#"{"result":"conflict-log","entries":[{"seq":1,"key":"a","lost":"old","lost_version":2,"lost_writer":"uid:1000","winner":"device:dev-1","won_version":3,"at":8}],"dropped":0,"more":false}"#,
            ),
            (
                SpaceResult::MediaStored {
                    media: String::from("med-1"),
                    content_type: String::from("image/png"),
                    bytes: 12,
                },
                r#"{"result":"media-stored","media":"med-1","content_type":"image/png","bytes":12}"#,
            ),
            (
                SpaceResult::Media {
                    media: String::from("med-1"),
                    content_type: String::from("image/png"),
                    data: String::from("iVBO"),
                    headers: vec![MediaHeader {
                        name: String::from("X-Content-Type-Options"),
                        value: String::from("nosniff"),
                    }],
                },
                r#"{"result":"media","media":"med-1","content_type":"image/png","data":"iVBO","headers":[{"name":"X-Content-Type-Options","value":"nosniff"}]}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&result).unwrap(), json);
            assert_eq!(serde_json::from_str::<SpaceResult>(json).unwrap(), result);
        }
        for (reason, json) in [
            (SpaceRefusal::TooManyChanges, r#""too-many-changes""#),
            (SpaceRefusal::BadMedia, r#""bad-media""#),
            (SpaceRefusal::MediaTooLarge, r#""media-too-large""#),
            (SpaceRefusal::WrongMediaType, r#""wrong-media-type""#),
            (SpaceRefusal::NoSuchMedia, r#""no-such-media""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
    }

    #[test]
    fn device_handshake_wire_forms_are_pinned() {
        let challenge = DeviceChallenge {
            v: 10,
            nonce: String::from("ab"),
            broker_key: String::from("Kk"),
        };
        assert_eq!(
            serde_json::to_string(&challenge).unwrap(),
            r#"{"v":10,"nonce":"ab","broker_key":"Kk"}"#
        );
        for (hello, json) in [
            (
                DeviceHello::Pair {
                    code: String::from("pair-1"),
                    device_key: String::from("Kd"),
                    nonce: String::from("cd"),
                    signature: String::from("Sg"),
                },
                r#"{"hello":"pair","code":"pair-1","device_key":"Kd","nonce":"cd","signature":"Sg"}"#,
            ),
            (
                DeviceHello::Auth {
                    device: String::from("dev-1"),
                    nonce: String::from("cd"),
                    signature: String::from("Sg"),
                },
                r#"{"hello":"auth","device":"dev-1","nonce":"cd","signature":"Sg"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&hello).unwrap(), json);
            assert_eq!(serde_json::from_str::<DeviceHello>(json).unwrap(), hello);
        }
        for (welcome, json) in [
            (
                DeviceWelcome::Paired {
                    device: String::from("dev-1"),
                    space: String::from("spc-1"),
                    signature: String::from("Sb"),
                },
                r#"{"welcome":"paired","device":"dev-1","space":"spc-1","signature":"Sb"}"#,
            ),
            (
                DeviceWelcome::Authenticated {
                    device: String::from("dev-1"),
                    signature: String::from("Sb"),
                },
                r#"{"welcome":"authenticated","device":"dev-1","signature":"Sb"}"#,
            ),
            (
                DeviceWelcome::Refused {
                    reason: DeviceRefusal::BadCode,
                },
                r#"{"welcome":"refused","reason":"bad-code"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&welcome).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<DeviceWelcome>(json).unwrap(),
                welcome
            );
        }
        for (reason, json) in [
            (DeviceRefusal::BadCode, r#""bad-code""#),
            (DeviceRefusal::Unpaired, r#""unpaired""#),
            (DeviceRefusal::BadSignature, r#""bad-signature""#),
            (DeviceRefusal::Full, r#""full""#),
            (DeviceRefusal::DeviceError, r#""device-error""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
    }

    #[test]
    fn idea_lifecycle_op_wire_forms_are_pinned() {
        for (op, json) in [
            (
                ArtifactOp::CaptureIdea {
                    text: String::from("a zine"),
                    from: Some(IdeaSource::Feed {
                        store: String::from("memory"),
                        id: String::from("m-1"),
                        tag: Some(String::from("travel")),
                    }),
                },
                r#"{"kind":"artifact","op":"capture-idea","text":"a zine","from":{"source":"feed","store":"memory","id":"m-1","tag":"travel"}}"#,
            ),
            (
                ArtifactOp::CaptureIdea {
                    text: String::from("t"),
                    from: Some(IdeaSource::Chat),
                },
                r#"{"kind":"artifact","op":"capture-idea","text":"t","from":{"source":"chat"}}"#,
            ),
            (
                ArtifactOp::CaptureIdea {
                    text: String::from("t"),
                    from: Some(IdeaSource::Command),
                },
                r#"{"kind":"artifact","op":"capture-idea","text":"t","from":{"source":"command"}}"#,
            ),
            (
                ArtifactOp::ListIdeas { after: None },
                r#"{"kind":"artifact","op":"list-ideas"}"#,
            ),
            (
                ArtifactOp::ListIdeas {
                    after: Some(String::from("idea-1")),
                },
                r#"{"kind":"artifact","op":"list-ideas","after":"idea-1"}"#,
            ),
            (
                ArtifactOp::NoteIdea {
                    idea: String::from("idea-1"),
                    note: String::from("A5"),
                },
                r#"{"kind":"artifact","op":"note-idea","idea":"idea-1","note":"A5"}"#,
            ),
            (
                ArtifactOp::ProposeActivation {
                    idea: String::from("idea-1"),
                    build_kind: String::from("document"),
                    builder: String::from("doc@1.0.0"),
                    description: String::from("a printable zine"),
                },
                r#"{"kind":"artifact","op":"propose-activation","idea":"idea-1","build_kind":"document","builder":"doc@1.0.0","description":"a printable zine"}"#,
            ),
            (
                ArtifactOp::Activate {
                    activation: String::from("act-1"),
                    confirmation: String::from("confirm-1"),
                },
                r#"{"kind":"artifact","op":"activate","activation":"act-1","confirmation":"confirm-1"}"#,
            ),
        ] {
            let request = SessionRequest::Artifact(op);
            assert_eq!(serde_json::to_string(&request).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<SessionRequest>(json).unwrap(),
                request
            );
        }
    }

    #[test]
    fn idea_lifecycle_result_wire_forms_are_pinned() {
        let ideas = SessionResponse::Artifact(ArtifactResult::Ideas {
            ideas: vec![IdeaSummary {
                idea: String::from("idea-1"),
                title: String::from("a zine"),
                revision: 2,
                notes: 1,
                state: IdeaState::Developing,
                origin: String::from("captured from chat"),
            }],
            next: None,
        });
        let json = serde_json::to_string(&ideas).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"artifact","result":"ideas","ideas":[{"idea":"idea-1","title":"a zine","revision":2,"notes":1,"state":"developing","origin":"captured from chat"}],"next":null}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            ideas
        );
        let proposed = SessionResponse::Artifact(ArtifactResult::ActivationProposed {
            proposal: ActivationProposal {
                activation: String::from("act-1"),
                idea: IdeaRef {
                    idea: String::from("idea-1"),
                    revision: 2,
                    sha256: String::from("ab"),
                },
                build_kind: String::from("document"),
                builder: String::from("doc@1.0.0"),
                description: String::from("a zine"),
                inputs: vec![ActivationInput {
                    name: String::from("idea"),
                    sha256: String::from("ab"),
                }],
                request_hash: String::from("cd"),
            },
        });
        let json = serde_json::to_string(&proposed).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"artifact","result":"activation-proposed","proposal":{"activation":"act-1","idea":{"idea":"idea-1","revision":2,"sha256":"ab"},"build_kind":"document","builder":"doc@1.0.0","description":"a zine","inputs":[{"name":"idea","sha256":"ab"}],"request_hash":"cd"}}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            proposed
        );
    }

    #[test]
    fn a_feed_schedule_wire_form_is_pinned() {
        let create = SessionRequest::Schedule(ScheduleOp::CreateFeed {
            when: ScheduleSpec::Cron {
                expr: String::from("0 8 * * *"),
                tz: String::from("Europe/Berlin"),
            },
            channel: String::from("local"),
            feed: FeedSpec {
                goals: Some(String::from("open")),
                tracking: true,
                tracking_source: Some(String::from("whatsapp")),
                memory_tags: vec![String::from("travel")],
                lookback_hours: 24,
                max_items: 20,
            },
        });
        let json = serde_json::to_string(&create).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"schedule","op":"create-feed","when":{"every":"cron","expr":"0 8 * * *","tz":"Europe/Berlin"},"channel":"local","feed":{"goals":"open","tracking":true,"tracking_source":"whatsapp","memory_tags":["travel"],"lookback_hours":24,"max_items":20}}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            create
        );
        // The smallest spec, and one with a field the spec does not have.
        let minimal: FeedSpec =
            serde_json::from_str(r#"{"tracking":true,"lookback_hours":1,"max_items":1}"#).unwrap();
        assert_eq!(
            (
                minimal.goals,
                minimal.tracking_source,
                minimal.memory_tags.len()
            ),
            (None, None, 0)
        );
        assert!(
            serde_json::from_str::<FeedSpec>(
                r#"{"tracking":true,"lookback_hours":1,"max_items":1,"act":true}"#
            )
            .is_err()
        );
    }

    #[test]
    fn artifact_reason_wire_forms_are_pinned() {
        for (reason, json) in [
            (BuildFailure::BadRequest, r#""bad-request""#),
            (BuildFailure::UnknownBuilder, r#""unknown-builder""#),
            (BuildFailure::BuilderFailed, r#""builder-failed""#),
            (BuildFailure::BadOutput, r#""bad-output""#),
            (BuildFailure::Full, r#""full""#),
            (BuildFailure::UnknownKind, r#""unknown-kind""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
        for (reason, json) in [
            (IdeaRefusal::UnknownIdea, r#""unknown-idea""#),
            (IdeaRefusal::BadText, r#""bad-text""#),
            (IdeaRefusal::Full, r#""full""#),
            (IdeaRefusal::BadNote, r#""bad-note""#),
            (IdeaRefusal::TooManyNotes, r#""too-many-notes""#),
            (IdeaRefusal::BadDescription, r#""bad-description""#),
            (
                IdeaRefusal::ConfirmationRequired,
                r#""confirmation-required""#,
            ),
            (IdeaRefusal::NotConfirmed, r#""not-confirmed""#),
            (IdeaRefusal::NoProposal, r#""no-proposal""#),
            (IdeaRefusal::UnreadableSource, r#""unreadable-source""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
        for (state, json) in [
            (IdeaState::Captured, r#""captured""#),
            (IdeaState::Developing, r#""developing""#),
            (
                IdeaState::AwaitingConfirmation,
                r#""awaiting-confirmation""#,
            ),
            (IdeaState::Activated, r#""activated""#),
        ] {
            assert_eq!(serde_json::to_string(&state).unwrap(), json);
        }
        for (state, json) in [
            (BuildState::Pending, r#""pending""#),
            (BuildState::Failed, r#""failed""#),
        ] {
            assert_eq!(serde_json::to_string(&state).unwrap(), json);
        }
        assert_eq!(
            serde_json::to_string(&InspectionVerdict::Pass).unwrap(),
            r#""pass""#
        );
        for (reason, json) in [
            (DeliveryRefusal::UnknownBuild, r#""unknown-build""#),
            (DeliveryRefusal::Incomplete, r#""incomplete""#),
            (DeliveryRefusal::HashMismatch, r#""hash-mismatch""#),
            (DeliveryRefusal::Blocked, r#""blocked""#),
            (DeliveryRefusal::BadTarget, r#""bad-target""#),
            (DeliveryRefusal::DeliveryFailed, r#""delivery-failed""#),
        ] {
            assert_eq!(serde_json::to_string(&reason).unwrap(), json);
        }
    }

    #[test]
    fn skill_op_serde_round_trip() {
        // Pins the wire tags: the JSON shape is the cross-crate contract.
        let req = SessionRequest::Skill(SkillOp::Invoke {
            skill: String::from("web@1.0.0"),
            capability: "net.egress".parse().unwrap(),
            input: String::from("q"),
        });
        let json = serde_json::to_vec(&req).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"skill","op":"invoke","skill":"web@1.0.0","capability":"net.egress","input":"q"}"#
                .as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(&json).unwrap(),
            req
        );

        for (result, wire) in [
            (
                SkillResult::Output {
                    output: String::from("hi"),
                },
                br#"{"kind":"skill","r":"output","output":"hi"}"#.as_slice(),
            ),
            (
                SkillResult::UnknownSkill,
                br#"{"kind":"skill","r":"unknown-skill"}"#.as_slice(),
            ),
            (
                SkillResult::CapabilityDenied,
                br#"{"kind":"skill","r":"capability-denied"}"#.as_slice(),
            ),
            (
                SkillResult::SkillError,
                br#"{"kind":"skill","r":"skill-error"}"#.as_slice(),
            ),
        ] {
            let resp = SessionResponse::Skill(result);
            let json = serde_json::to_vec(&resp).unwrap();
            assert_eq!(json, wire);
            assert_eq!(
                serde_json::from_slice::<SessionResponse>(&json).unwrap(),
                resp
            );
        }
    }

    #[test]
    fn the_skill_caps_are_pinned() {
        // Part of the wire contract: both ends size buffers and refuse
        // by these. A change is a deliberate protocol change.
        assert_eq!(MAX_SKILL_INPUT_BYTES, 8192);
        assert_eq!(MAX_SKILL_OUTPUT_BYTES, 8192);
    }

    #[test]
    fn worst_case_skill_frames_fit_one_frame() {
        // Every byte a control character: the most expensive escaping
        // JSON does. With a maximal capability and a long id, the capped
        // request and reply still fit a frame.
        let request = SessionRequest::Skill(SkillOp::Invoke {
            skill: format!("{}@{}", "n".repeat(256), "1".repeat(64)),
            capability: "c".repeat(128).parse().unwrap(),
            input: "\u{1}".repeat(MAX_SKILL_INPUT_BYTES),
        });
        let len = serde_json::to_vec(&request).unwrap().len();
        assert!(len <= crate::MAX_FRAME_BYTES, "request frame {len}");
        let reply = SessionResponse::Skill(SkillResult::Output {
            output: "\u{1}".repeat(MAX_SKILL_OUTPUT_BYTES),
        });
        let len = serde_json::to_vec(&reply).unwrap().len();
        assert!(len <= crate::MAX_FRAME_BYTES, "reply frame {len}");
    }

    #[test]
    fn skill_op_refuses_a_malformed_capability_at_decode() {
        // The capability is typed on the wire: a name the parser refuses
        // never becomes a request, so it cannot reach the broker's
        // enforcement path as a string.
        let long = "a".repeat(129);
        for capability in ["", "has space", "semi;colon", long.as_str()] {
            let json = format!(
                r#"{{"kind":"skill","op":"invoke","skill":"a@1","capability":"{capability}","input":""}}"#
            );
            assert!(
                serde_json::from_str::<SessionRequest>(&json).is_err(),
                "capability {capability:?} must not decode"
            );
        }
    }

    #[test]
    fn skill_op_rejects_unknown_tag() {
        let json = br#"{"op":"describe"}"#;
        assert!(serde_json::from_slice::<SkillOp>(json).is_err());
        let json = br#"{"r":"granted"}"#;
        assert!(serde_json::from_slice::<SkillResult>(json).is_err());
    }

    #[test]
    fn the_skill_list_and_read_ops_and_their_results_have_their_wire_form() {
        let pin = |value: serde_json::Value, json: &str| {
            assert_eq!(
                value,
                serde_json::from_str::<serde_json::Value>(json).unwrap()
            );
        };
        for (op, json) in [
            (SkillOp::List, r#"{"op":"list"}"#),
            (
                SkillOp::Read {
                    skill: String::from("notes"),
                    path: None,
                },
                r#"{"op":"read","skill":"notes"}"#,
            ),
            (
                SkillOp::Read {
                    skill: String::from("notes"),
                    path: Some(String::from("a.md")),
                },
                r#"{"op":"read","skill":"notes","path":"a.md"}"#,
            ),
        ] {
            pin(serde_json::to_value(&op).unwrap(), json);
            assert_eq!(serde_json::from_str::<SkillOp>(json).unwrap(), op);
        }
        let entry = SkillEntry {
            name: String::from("notes"),
            version: String::from("1"),
            description: String::from("Use when asked."),
            playbook: true,
            capabilities: vec!["fs.read".parse().unwrap()],
            files: false,
        };
        for (result, json) in [
            (
                SkillResult::Listed {
                    skills: vec![entry],
                    more: 2,
                },
                r#"{"r":"listed","skills":[{"name":"notes","version":"1","description":"Use when asked.","playbook":true,"capabilities":["fs.read"],"files":false}],"more":2}"#,
            ),
            (
                SkillResult::Text {
                    text: String::from("t"),
                },
                r#"{"r":"text","text":"t"}"#,
            ),
            (SkillResult::NoSuchFile, r#"{"r":"no-such-file"}"#),
            (
                SkillResult::TooLarge { bytes: 9 },
                r#"{"r":"too-large","bytes":9}"#,
            ),
            (SkillResult::NotText, r#"{"r":"not-text"}"#),
        ] {
            pin(serde_json::to_value(&result).unwrap(), json);
            assert_eq!(serde_json::from_str::<SkillResult>(json).unwrap(), result);
        }
        assert_eq!(MAX_SKILL_READ_BYTES, 32 * 1024);
    }

    #[test]
    fn channel_op_rejects_unknown_tag() {
        let json = br#"{"op":"broadcast","channel":"x"}"#;
        assert!(serde_json::from_slice::<ChannelOp>(json).is_err());
    }

    #[test]
    fn session_request_channel_round_trip() {
        // The v4 session envelope: kind=channel carries a ChannelOp.
        let req = SessionRequest::Channel(ChannelOp::Receive {
            channel: String::from("local"),
            account: None,
        });
        let json = serde_json::to_vec(&req).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"channel","op":"receive","channel":"local"}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(&json).unwrap(),
            req
        );

        let resp = SessionResponse::Channel(ChannelResult::Denied);
        let json = serde_json::to_vec(&resp).unwrap();
        assert_eq!(json, br#"{"kind":"channel","r":"denied"}"#.as_slice());
        assert_eq!(
            serde_json::from_slice::<SessionResponse>(&json).unwrap(),
            resp
        );
    }

    #[test]
    fn goals_op_wire_form_is_pinned() {
        let create = SessionRequest::Goals(GoalsOp::GoalCreate {
            title: String::from("run a 5k"),
            detail: String::new(),
        });
        let json = serde_json::to_vec(&create).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"goals","op":"goal-create","title":"run a 5k","detail":""}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(&json).unwrap(),
            create
        );
        for op in [
            GoalsOp::GoalUpdate {
                id: String::from("g1"),
                title: None,
                detail: Some(String::from("by spring")),
            },
            GoalsOp::GoalClose {
                id: String::from("g1"),
                outcome: String::from("achieved"),
            },
            GoalsOp::TrackingAppend {
                source: String::from("whatsapp"),
                text: String::from("see you at the race"),
            },
        ] {
            let json = serde_json::to_vec(&SessionRequest::Goals(op.clone())).unwrap();
            assert_eq!(
                serde_json::from_slice::<SessionRequest>(&json).unwrap(),
                SessionRequest::Goals(op)
            );
        }
        let reply = SessionResponse::Goals(GoalsResult::TrackingAppended { seq: 3 });
        let json = serde_json::to_vec(&reply).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"goals","result":"tracking-appended","seq":3}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionResponse>(&json).unwrap(),
            reply
        );
    }

    #[test]
    fn query_op_wire_form_is_pinned_and_optional_fields_default() {
        let query = SessionRequest::Query(QueryOp::Tracking {
            since_secs: Some(10),
            until_secs: None,
            source: Some(String::from("user")),
            after: None,
        });
        let json = serde_json::to_vec(&query).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"query","op":"tracking","since_secs":10,"until_secs":null,"source":"user","after":null}"#
                .as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(&json).unwrap(),
            query
        );
        // Absent optional fields decode as `None`.
        let bare = br#"{"kind":"query","op":"goals","status":"open"}"#;
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(bare).unwrap(),
            SessionRequest::Query(QueryOp::Goals {
                status: String::from("open"),
                updated_since_secs: None,
                after: None,
            })
        );
        let memory = br#"{"kind":"query","op":"memory","tag":"feed"}"#;
        assert!(serde_json::from_slice::<SessionRequest>(memory).is_ok());
        let reply = SessionResponse::Query(QueryResult::Items {
            items_json: vec![String::from("{}")],
            next: Some(String::from("4")),
        });
        let json = serde_json::to_vec(&reply).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"query","result":"items","items_json":["{}"],"next":"4"}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionResponse>(&json).unwrap(),
            reply
        );
    }

    #[test]
    fn no_goals_op_can_be_spelled_as_a_query() {
        // The feed's vocabulary has no write in it: every goals op,
        // re-sent under the query kind, fails to decode — the broker
        // ends the session instead of acting on it.
        for op in [
            GoalsOp::GoalCreate {
                title: String::from("t"),
                detail: String::new(),
            },
            GoalsOp::GoalUpdate {
                id: String::from("g1"),
                title: Some(String::from("t")),
                detail: None,
            },
            GoalsOp::GoalClose {
                id: String::from("g1"),
                outcome: String::from("achieved"),
            },
            GoalsOp::TrackingAppend {
                source: String::from("user"),
                text: String::from("t"),
            },
        ] {
            let json = String::from_utf8(serde_json::to_vec(&SessionRequest::Goals(op)).unwrap())
                .unwrap()
                .replace(r#""kind":"goals""#, r#""kind":"query""#);
            assert!(json.contains(r#""kind":"query""#));
            assert!(
                serde_json::from_str::<SessionRequest>(&json).is_err(),
                "a write decoded as a query: {json}"
            );
        }
    }

    #[test]
    fn goals_and_query_reject_unknown_tags() {
        assert!(serde_json::from_slice::<GoalsOp>(br#"{"op":"goal-delete","id":"g1"}"#).is_err());
        assert!(serde_json::from_slice::<QueryOp>(br#"{"op":"dump"}"#).is_err());
        assert!(serde_json::from_slice::<GoalsResult>(br#"{"result":"deleted"}"#).is_err());
    }
}

#[cfg(test)]
mod memory_paging_wire_tests {
    use super::*;

    #[test]
    fn paged_memory_ops_decode_without_a_cursor() {
        // A first page names no cursor: the absent field is `None`, so a
        // request that predates paging still decodes.
        let bare = br#"{"kind":"memory","op":"context-read"}"#;
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(bare).unwrap(),
            SessionRequest::Memory(MemoryOp::ContextRead { after: None })
        );
        let tag = br#"{"kind":"memory","op":"recall-by-tag","scope":"user","tag":"t"}"#;
        assert_eq!(
            serde_json::from_slice::<SessionRequest>(tag).unwrap(),
            SessionRequest::Memory(MemoryOp::RecallByTag {
                scope: String::from("user"),
                tag: String::from("t"),
                after: None,
            })
        );
    }

    #[test]
    fn paged_memory_replies_carry_their_cursor() {
        let reply = SessionResponse::Memory(MemoryResult::Items {
            items_json: vec![String::from("{}")],
            next: Some(String::from("note-2")),
        });
        let json = serde_json::to_vec(&reply).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"memory","result":"items","items_json":["{}"],"next":"note-2"}"#.as_slice()
        );
        assert_eq!(
            serde_json::from_slice::<SessionResponse>(&json).unwrap(),
            reply
        );
        let entries = SessionResponse::Memory(MemoryResult::ContextEntries {
            entries_json: vec![],
            next: None,
        });
        let json = serde_json::to_vec(&entries).unwrap();
        assert_eq!(
            json,
            br#"{"kind":"memory","result":"context-entries","entries_json":[],"next":null}"#
                .as_slice()
        );
    }
}

#[cfg(test)]
mod room_tests {
    use super::*;

    fn asked(text: &str) -> Result<SessionRequest, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// A Room op is what it says and nothing more: what it may leave out
    /// is none, and a field it doesn't have never decodes.
    #[test]
    fn a_room_op_decodes_only_as_itself() {
        assert_eq!(
            asked(r#"{"kind":"room","op":"run","argv":["ls","-la"]}"#).unwrap(),
            SessionRequest::Room(RoomOp::Run {
                argv: vec![String::from("ls"), String::from("-la")],
                dir: None,
                stdin: None,
                wait_secs: None,
                limit_secs: None,
            })
        );
        let full = r#"{"kind":"room","op":"run","argv":["cat"],"dir":"/session","stdin":"in","wait_secs":5,"limit_secs":30}"#;
        assert_eq!(
            serde_json::to_string(&asked(full).unwrap()).unwrap(),
            full,
            "every field goes as it came"
        );
        for (op, text) in [
            (
                RoomOp::Job {
                    job: String::from("j-1"),
                    wait_secs: None,
                },
                r#"{"kind":"room","op":"job","job":"j-1"}"#,
            ),
            (
                RoomOp::Stop {
                    job: String::from("j-1"),
                },
                r#"{"kind":"room","op":"stop","job":"j-1"}"#,
            ),
            (
                RoomOp::Read {
                    path: String::from("notes.txt"),
                    from: None,
                    lines: None,
                },
                r#"{"kind":"room","op":"read","path":"notes.txt"}"#,
            ),
            (
                RoomOp::Read {
                    path: String::from("/workspace/notes.txt"),
                    from: Some(201),
                    lines: Some(50),
                },
                r#"{"kind":"room","op":"read","path":"/workspace/notes.txt","from":201,"lines":50}"#,
            ),
        ] {
            assert_eq!(
                serde_json::to_string(&SessionRequest::Room(op.clone())).unwrap(),
                text
            );
            assert_eq!(asked(text).unwrap(), SessionRequest::Room(op));
        }
        for bad in [
            r#"{"kind":"room","op":"run"}"#,
            r#"{"kind":"room","op":"run","argv":"ls -la"}"#,
            r#"{"kind":"room","op":"run","argv":["ls"],"shell":true}"#,
            r#"{"kind":"room","op":"run","argv":["ls"],"wait_secs":-1}"#,
            r#"{"kind":"room","op":"job"}"#,
            r#"{"kind":"room","op":"stop","job":"j-1","wait_secs":1}"#,
            r#"{"kind":"room","op":"input","job":"j-1"}"#,
            r#"{"kind":"room","op":"read"}"#,
            r#"{"kind":"room","op":"read","path":"a","from":-1}"#,
            r#"{"kind":"room","op":"read","path":"a","bytes":10}"#,
            r#"{"kind":"room","op":"read","path":["a"]}"#,
            r#"{"kind":"room"}"#,
        ] {
            assert!(asked(bad).is_err(), "{bad}");
        }
    }

    /// A Room result says what happened, and leaves out what didn't.
    #[test]
    fn a_room_result_is_written_as_what_happened() {
        let wrote =
            |result: RoomResult| serde_json::to_string(&SessionResponse::Room(result)).unwrap();
        let text = RoomText {
            head: String::from("a"),
            tail: String::from("z"),
            left_out: 7,
            total: 9,
            file: String::from("/session/jobs/j-1.stdout"),
            file_cut: true,
        };
        assert_eq!(
            wrote(RoomResult::Ended {
                job: String::from("j-1"),
                exit: Some(0),
                signal: None,
                stopped: None,
                ran_ms: 12,
                stdout: text,
                stderr: RoomText::default(),
            }),
            concat!(
                r#"{"kind":"room","result":"ended","job":"j-1","exit":0,"ran_ms":12,"#,
                r#""stdout":{"head":"a","tail":"z","left_out":7,"total":9,"file":"/session/jobs/j-1.stdout","file_cut":true},"#,
                r#""stderr":{"head":"","tail":"","left_out":0,"total":0,"file":"","file_cut":false}}"#
            )
        );
        assert_eq!(
            wrote(RoomResult::Ended {
                job: String::from("j-1"),
                exit: None,
                signal: Some(9),
                stopped: Some(RoomStopped::Limit),
                ran_ms: 1,
                stdout: RoomText::default(),
                stderr: RoomText::default(),
            })
            .split(r#","stdout""#)
            .next(),
            Some(
                r#"{"kind":"room","result":"ended","job":"j-1","signal":9,"stopped":"limit","ran_ms":1"#
            )
        );
        for (result, text) in [
            (
                RoomResult::Running {
                    job: String::from("j-1"),
                    ran_ms: 10_000,
                },
                r#"{"kind":"room","result":"running","job":"j-1","ran_ms":10000}"#,
            ),
            (
                RoomResult::Lost {
                    job: String::from("j-1"),
                    why: String::from("closed"),
                },
                r#"{"kind":"room","result":"lost","job":"j-1","why":"closed"}"#,
            ),
            (
                RoomResult::Refused {
                    reason: String::from("no"),
                },
                r#"{"kind":"room","result":"refused","reason":"no"}"#,
            ),
            (
                RoomResult::Unknown {
                    job: String::from("j-9"),
                },
                r#"{"kind":"room","result":"unknown","job":"j-9"}"#,
            ),
            (
                RoomResult::Failed {
                    reason: String::from("why"),
                    job: None,
                },
                r#"{"kind":"room","result":"failed","reason":"why"}"#,
            ),
            (
                RoomResult::Failed {
                    reason: String::from("why"),
                    job: Some(String::from("j-3")),
                },
                r#"{"kind":"room","result":"failed","reason":"why","job":"j-3"}"#,
            ),
        ] {
            assert_eq!(wrote(result.clone()), text);
            assert_eq!(
                serde_json::from_str::<SessionResponse>(text).unwrap(),
                SessionResponse::Room(result)
            );
        }
        assert_eq!(
            serde_json::to_string(&RoomStopped::Asked).unwrap(),
            r#""asked""#
        );
        assert_eq!((ROOM_WAIT_SECS, ROOM_WAIT_MAX_SECS), (10, 60));
        assert_eq!((ROOM_HEAD_BYTES, ROOM_TAIL_BYTES), (1024, 3072));
    }

    /// A page whose reply fills a frame exactly is whole, and one letter more
    /// is cut, and says so (#1600). One cut before still says so.
    #[test]
    fn a_page_is_cut_only_past_what_its_reply_has_room_for() {
        let page =
            |text: &str, cut| WebResult::page(String::from("https://a/"), 200, text.into(), cut);
        let around = serde_json::to_vec(&SessionResponse::Web(page("", false))).unwrap();
        let fits = "x".repeat(crate::MAX_FRAME_BYTES - around.len());
        let given = |text: &str, truncated| WebResult::Page {
            url: String::from("https://a/"),
            status: 200,
            text: text.to_owned(),
            truncated,
        };
        assert_eq!(page(&fits, false), given(&fits, false));
        assert!(crate::fits_one_frame(&SessionResponse::Web(page(
            &fits, false
        ))));
        assert_eq!(page(&format!("{fits}y"), false), given(&fits, true));
        assert_eq!(page("short", true), given("short", true));
        let quotes = page(&"\"".repeat(crate::MAX_FRAME_BYTES), false);
        assert!(crate::fits_one_frame(&SessionResponse::Web(quotes)));
    }

    /// A page that was read, and why one wasn't, are written as they are.
    #[test]
    fn a_page_is_written_as_what_was_read() {
        for (result, text) in [
            (
                RoomResult::Page {
                    path: String::from("/workspace/a"),
                    from: 3,
                    text: String::from("c\nd"),
                    more: false,
                    cut: false,
                    size: 7,
                },
                r#"{"kind":"room","result":"page","path":"/workspace/a","from":3,"text":"c\nd","more":false,"cut":false,"size":7}"#,
            ),
            (
                RoomResult::NoPage {
                    reason: String::from("no such file"),
                },
                r#"{"kind":"room","result":"no-page","reason":"no such file"}"#,
            ),
        ] {
            assert_eq!(
                serde_json::to_string(&SessionResponse::Room(result.clone())).unwrap(),
                text
            );
            assert_eq!(
                serde_json::from_str::<SessionResponse>(text).unwrap(),
                SessionResponse::Room(result)
            );
        }
        assert_eq!(ROOM_READ_LINES, 200);
    }

    /// The chat op and its reply go as the protocol document says (v24),
    /// an op with a field it doesn't name is refused, and what a reply
    /// may carry of the owner's messages leaves a frame room to spare.
    #[test]
    fn the_chat_op_and_its_reply_have_their_wire_form() {
        let asking = SessionRequest::Chat(ChatOp::More {});
        let json = serde_json::to_string(&asking).unwrap();
        assert_eq!(json, r#"{"kind":"chat","op":"more"}"#);
        assert_eq!(
            serde_json::from_str::<SessionRequest>(&json).unwrap(),
            asking
        );
        assert!(
            serde_json::from_str::<SessionRequest>(r#"{"kind":"chat","op":"more","cell":"x"}"#)
                .is_err()
        );
        let given = SessionResponse::Chat(ChatResult::More {
            messages: vec![String::from("and make it blue")],
        });
        let json = serde_json::to_string(&given).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"chat","result":"more","messages":["and make it blue"]}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            given
        );
        assert_eq!(CHAT_MORE_BYTES, 49_152);
    }

    /// A search and what it comes to go as the protocol document says
    /// (v25): what is left out is the workspace, no glob and neither
    /// switch, and a field that isn't named never decodes.
    #[test]
    fn a_search_op_and_its_results_have_their_wire_form() {
        let plain = SessionRequest::Room(RoomOp::Search {
            pattern: String::from("TODO"),
            path: None,
            glob: None,
            ignore_case: false,
            literal: false,
        });
        let json = serde_json::to_string(&plain).unwrap();
        assert_eq!(json, r#"{"kind":"room","op":"search","pattern":"TODO"}"#);
        assert_eq!(asked(&json).unwrap(), plain);
        let every = SessionRequest::Room(RoomOp::Search {
            pattern: String::from("to do"),
            path: Some(String::from("notes")),
            glob: Some(String::from("*.md")),
            ignore_case: true,
            literal: true,
        });
        let json = serde_json::to_string(&every).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"search","pattern":"to do","path":"notes","glob":"*.md","ignore_case":true,"literal":true}"#
        );
        assert_eq!(asked(&json).unwrap(), every);
        assert!(
            asked(r#"{"kind":"room","op":"search"}"#).is_err(),
            "no pattern"
        );
        assert!(
            asked(r#"{"kind":"room","op":"search","pattern":"x","shell":true}"#).is_err(),
            "a field it doesn't name"
        );
        assert!(
            asked(r#"{"kind":"room","op":"search","pattern":"x","literal":"yes"}"#).is_err(),
            "a switch that isn't one"
        );
        let found = SessionResponse::Room(RoomResult::Found {
            path: String::from("/workspace"),
            text: String::from("/workspace/a:1:TODO\n"),
            more: true,
        });
        let json = serde_json::to_string(&found).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","result":"found","path":"/workspace","text":"/workspace/a:1:TODO\n","more":true}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            found
        );
        let none = SessionResponse::Room(RoomResult::NoSearch {
            reason: String::from("the Room has nothing at that path"),
        });
        let json = serde_json::to_string(&none).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","result":"no-search","reason":"the Room has nothing at that path"}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            none
        );
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// A write, an edit and what they come to go as the protocol document
    /// says (v26): a switch that is off is left out, and a field that
    /// isn't named never decodes.
    #[test]
    fn a_write_op_an_edit_op_and_their_results_have_their_wire_form() {
        let write = |replace: bool| {
            SessionRequest::Room(RoomOp::Write {
                path: String::from("notes/a.md"),
                text: String::from("hi\n"),
                replace,
            })
        };
        let json = serde_json::to_string(&write(false)).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"write","path":"notes/a.md","text":"hi\n"}"#
        );
        assert_eq!(asked(&json).unwrap(), write(false));
        let json = serde_json::to_string(&write(true)).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"write","path":"notes/a.md","text":"hi\n","replace":true}"#
        );
        assert_eq!(asked(&json).unwrap(), write(true));
        let edit = |all: bool| {
            SessionRequest::Room(RoomOp::Edit {
                path: String::from("notes/a.md"),
                old: String::from("hi"),
                new: String::new(),
                all,
            })
        };
        let json = serde_json::to_string(&edit(false)).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"edit","path":"notes/a.md","old":"hi","new":""}"#
        );
        assert_eq!(asked(&json).unwrap(), edit(false));
        let json = serde_json::to_string(&edit(true)).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"edit","path":"notes/a.md","old":"hi","new":"","all":true}"#
        );
        assert_eq!(asked(&json).unwrap(), edit(true));
        for (bad, why) in [
            (r#"{"kind":"room","op":"write","path":"a"}"#, "no text"),
            (r#"{"kind":"room","op":"write","text":"x"}"#, "no path"),
            (
                r#"{"kind":"room","op":"write","path":"a","text":"x","mode":511}"#,
                "a field it doesn't name",
            ),
            (
                r#"{"kind":"room","op":"write","path":"a","text":"x","replace":"yes"}"#,
                "a switch that isn't one",
            ),
            (
                r#"{"kind":"room","op":"edit","path":"a","old":"x"}"#,
                "no new text",
            ),
            (
                r#"{"kind":"room","op":"edit","path":"a","new":"x"}"#,
                "no old text",
            ),
            (
                r#"{"kind":"room","op":"edit","path":"a","old":"x","new":"y","regex":true}"#,
                "a field it doesn't name",
            ),
        ] {
            assert!(asked(bad).is_err(), "{why}");
        }
        let said = |result: RoomResult, written: &str| {
            let response = SessionResponse::Room(result);
            let json = serde_json::to_string(&response).unwrap();
            assert_eq!(json, written);
            assert_eq!(
                serde_json::from_str::<SessionResponse>(&json).unwrap(),
                response
            );
        };
        said(
            RoomResult::Wrote {
                path: String::from("/workspace/notes/a.md"),
                bytes: 3,
                replaced: false,
            },
            r#"{"kind":"room","result":"wrote","path":"/workspace/notes/a.md","bytes":3,"replaced":false}"#,
        );
        said(
            RoomResult::Edited {
                path: String::from("/workspace/notes/a.md"),
                replaced: 2,
                line: 7,
                bytes: 40,
            },
            r#"{"kind":"room","result":"edited","path":"/workspace/notes/a.md","replaced":2,"line":7,"bytes":40}"#,
        );
        said(
            RoomResult::NoChange {
                reason: String::from("the Room has no such file"),
            },
            r#"{"kind":"room","result":"no-change","reason":"the Room has no such file"}"#,
        );
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// A hand-over and its results go on the wire as written, and a field
    /// they don't have never decodes.
    #[test]
    fn a_hand_over_op_and_its_results_have_their_wire_form() {
        let give = SessionRequest::Room(RoomOp::HandOver {
            path: String::from("out/report.pdf"),
        });
        let json = serde_json::to_string(&give).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"hand-over","path":"out/report.pdf"}"#
        );
        assert_eq!(asked(&json).unwrap(), give);
        assert!(asked(r#"{"kind":"room","op":"hand-over","path":"a","name":"b"}"#).is_err());
        assert!(asked(r#"{"kind":"room","op":"hand-over"}"#).is_err());
        let handed = SessionResponse::Room(RoomResult::HandedOver {
            name: String::from("report.pdf"),
            bytes: 9,
        });
        let json = serde_json::to_string(&handed).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","result":"handed-over","name":"report.pdf","bytes":9}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            handed
        );
        let not = SessionResponse::Room(RoomResult::NotHandedOver {
            reason: String::from("withheld"),
        });
        let json = serde_json::to_string(&not).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","result":"not-handed-over","reason":"withheld"}"#
        );
        assert_eq!(serde_json::from_str::<SessionResponse>(&json).unwrap(), not);
    }

    /// A folder is asked for by its path alone, and what came of it says
    /// its name, files, bytes and what was left out (v33).
    #[test]
    fn a_folder_hand_over_op_and_its_result_have_their_wire_form() {
        let give = SessionRequest::Room(RoomOp::HandOverFolder {
            path: String::from("site"),
        });
        let json = serde_json::to_string(&give).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","op":"hand-over-folder","path":"site"}"#
        );
        assert_eq!(asked(&json).unwrap(), give);
        assert!(asked(r#"{"kind":"room","op":"hand-over-folder","path":"a","name":"b"}"#).is_err());
        assert!(asked(r#"{"kind":"room","op":"hand-over-folder"}"#).is_err());
        let handed = SessionResponse::Room(RoomResult::FolderHandedOver {
            name: String::from("site"),
            files: 3,
            bytes: 9,
            left_out: LeftOut {
                links: 1,
                mounts: 2,
                others: 0,
            },
        });
        let json = serde_json::to_string(&handed).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"room","result":"folder-handed-over","name":"site","files":3,"bytes":9,"left_out":{"links":1,"mounts":2,"others":0}}"#
        );
        assert_eq!(
            serde_json::from_str::<SessionResponse>(&json).unwrap(),
            handed
        );
        assert!(
            serde_json::from_str::<LeftOut>(r#"{"links":0,"mounts":0,"others":0,"x":1}"#).is_err()
        );
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// A suggested idea says what it needs and the goal it comes from
    /// (v27): one that says neither, or names a source or a need that
    /// isn't one, never decodes.
    #[test]
    fn a_suggestion_names_what_it_needs_and_the_goal_it_comes_from() {
        use crate::run_tools::ToolGroup;
        let idea = |needs: Vec<ToolGroup>| {
            SessionRequest::Suggest(SuggestOp::Suggest {
                title: String::from("A run plan"),
                summary: String::from("A week of short runs."),
                why: String::from("You set a goal to run 5k."),
                area: SuggestionArea::Health,
                needs,
                from: SuggestedFrom::Goal(String::from("0a1b")),
            })
        };
        let start = r#"{"kind":"suggest","op":"suggest","title":"A run plan","summary":"A week of short runs.","why":"You set a goal to run 5k.","area":"health","#;
        let json = serde_json::to_string(&idea(vec![ToolGroup::Room, ToolGroup::Search])).unwrap();
        assert_eq!(
            json,
            format!(r#"{start}"needs":["room","search"],"from":{{"goal":"0a1b"}}}}"#)
        );
        assert_eq!(
            asked(&json).unwrap(),
            idea(vec![ToolGroup::Room, ToolGroup::Search])
        );
        let json = serde_json::to_string(&idea(Vec::new())).unwrap();
        assert_eq!(
            json,
            format!(r#"{start}"needs":[],"from":{{"goal":"0a1b"}}}}"#)
        );
        assert_eq!(asked(&json).unwrap(), idea(Vec::new()));
        for (rest, why) in [
            (r#""from":{"goal":"0a1b"}}"#, "no needs"),
            (r#""needs":[]}"#, "no source"),
            (
                r#""needs":["shell"],"from":{"goal":"0a1b"}}"#,
                "a need that isn't one",
            ),
            (
                r#""needs":"room","from":{"goal":"0a1b"}}"#,
                "needs that are no list",
            ),
            (
                r#""needs":[],"from":{"memory":"runs at 8pm"}}"#,
                "a source that isn't one",
            ),
            (r#""needs":[],"from":"0a1b"}"#, "a source with no kind"),
            (r#""needs":[],"from":{"goal":7}}"#, "an id that is no text"),
            (
                r#""needs":[],"from":{"goal":"0a1b"},"rank":1}"#,
                "a field it doesn't name",
            ),
        ] {
            assert!(asked(&format!("{start}{rest}")).is_err(), "{why}");
        }
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// v40 (WO-057): a proposal kept at once is answered `kept`, with the
    /// id it was kept as, and nothing else is read as one.
    #[test]
    fn a_memory_kept_at_once_is_said_with_its_id() {
        let kept = MemoryResult::Kept {
            id: String::from("kept-0a1b"),
            words: None,
        };
        let json = serde_json::to_string(&kept).unwrap();
        assert_eq!(json, r#"{"result":"kept","id":"kept-0a1b"}"#);
        assert_eq!(serde_json::from_str::<MemoryResult>(&json).unwrap(), kept);
        // v47: in the owner's own words, it's said with them.
        let asked = MemoryResult::Kept {
            id: String::from("kept-0a1b"),
            words: Some(String::from("My bay is F11, please remember that.")),
        };
        let json = serde_json::to_string(&asked).unwrap();
        assert_eq!(
            json,
            r#"{"result":"kept","id":"kept-0a1b","words":"My bay is F11, please remember that."}"#
        );
        assert_eq!(serde_json::from_str::<MemoryResult>(&json).unwrap(), asked);
        assert!(serde_json::from_str::<MemoryResult>(r#"{"result":"kept"}"#).is_err());
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// v41 (WO-068): a recall says which of what it gives has a correction
    /// waiting, and isn't read without it.
    #[test]
    fn a_recall_says_the_corrections_that_wait() {
        let recalled = MemoryResult::Recalled {
            index_json: Vec::new(),
            items_json: Vec::new(),
            left_out: 0,
            waiting_json: vec![String::from(r#"{"id":"kept-0a1b"}"#)],
            subjects_json: Vec::new(),
            said: None,
            from: Vec::new(),
        };
        let json = serde_json::to_string(&recalled).unwrap();
        assert_eq!(
            json,
            r#"{"result":"recalled","index_json":[],"items_json":[],"left_out":0,"waiting_json":["{\"id\":\"kept-0a1b\"}"],"subjects_json":[]}"#
        );
        assert_eq!(
            serde_json::from_str::<MemoryResult>(&json).unwrap(),
            recalled
        );
        assert!(
            serde_json::from_str::<MemoryResult>(
                r#"{"result":"recalled","index_json":[],"items_json":[],"left_out":0}"#
            )
            .is_err()
        );
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }

    /// v47 (#1494): what's of another chat says which, and so does a forget.
    /// Nothing is said of it where all is the run's own chat's.
    #[test]
    fn what_another_chat_has_names_it() {
        let hit = |from: Option<&str>| SaidHit {
            id: String::from("said/7"),
            day: String::from("today"),
            elsewhere: true,
            from: from.map(str::to_owned),
            text: String::from("Tea."),
        };
        let own = r#"{"id":"said/7","day":"today","elsewhere":true,"text":"Tea."}"#;
        let named = r#"{"id":"said/7","day":"today","elsewhere":true,"from":"the chat “Trip”","text":"Tea."}"#;
        for (hit, json) in [(hit(None), own), (hit(Some("the chat “Trip”")), named)] {
            assert_eq!(serde_json::to_string(&hit).unwrap(), json);
            assert_eq!(serde_json::from_str::<SaidHit>(json).unwrap(), hit);
        }
        let recalled = MemoryResult::Recalled {
            index_json: Vec::new(),
            items_json: Vec::new(),
            left_out: 0,
            waiting_json: Vec::new(),
            subjects_json: Vec::new(),
            said: None,
            from: vec![FoundIn {
                id: String::from("kept-1"),
                chat: String::from("the chat “Trip”"),
            }],
        };
        let here = |unread: &[&str]| MemoryResult::ForgottenHere {
            also_in: vec![String::from("the chat “Trip”")],
            unread: unread.iter().map(|one| (*one).to_owned()).collect(),
        };
        for (result, json) in [
            (
                recalled,
                r#"{"result":"recalled","index_json":[],"items_json":[],"left_out":0,"waiting_json":[],"subjects_json":[],"from":[{"id":"kept-1","chat":"the chat “Trip”"}]}"#,
            ),
            (
                here(&[]),
                r#"{"result":"forgotten-here","also_in":["the chat “Trip”"]}"#,
            ),
            (
                here(&["the chat “Taxes”"]),
                r#"{"result":"forgotten-here","also_in":["the chat “Trip”"],"unread":["the chat “Taxes”"]}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&result).unwrap(), json);
            assert_eq!(serde_json::from_str::<MemoryResult>(json).unwrap(), result);
        }
    }

    /// v47 (#1494): what was answered to a message is a field of its own, and
    /// isn't there when there's none.
    #[test]
    fn what_was_answered_to_a_message_travels_apart() {
        let found = |answered: &[&str]| SaidFound {
            answered: answered
                .iter()
                .map(|text| SaidAnswer {
                    to: String::from("said/7"),
                    text: (*text).to_owned(),
                })
                .collect(),
            ..SaidFound::default()
        };
        let without = serde_json::to_string(&found(&[])).unwrap();
        assert!(!without.contains("answered"));
        let one = serde_json::to_value(found(&["Tea."])).unwrap();
        assert_eq!(
            one.get("answered"),
            Some(&serde_json::json!([{"to": "said/7", "text": "Tea."}]))
        );
        assert_eq!(
            serde_json::from_value::<SaidFound>(one).unwrap(),
            found(&["Tea."])
        );
        let shown = format!("{:?}", found(&["Tea."]));
        assert!(!shown.contains("Tea"));
        assert!(shown.contains(r#"SaidAnswer { to: "said/7", bytes: 4, .. }"#));
    }

    /// v47 (WO-079): a chat may name a script with the work it proposes. One
    /// that names none is asked for as before, word for word.
    #[test]
    fn a_proposed_schedule_may_name_a_script() {
        let propose = |script: Option<&str>| {
            SessionRequest::Schedule(ScheduleOp::Propose {
                timing: String::from("daily"),
                value: String::from("07:30"),
                task: String::from("Rain check"),
                script: script.map(str::to_owned),
            })
        };
        let before = r#"{"kind":"schedule","op":"propose","timing":"daily","value":"07:30","task":"Rain check"}"#;
        let named = r#"{"kind":"schedule","op":"propose","timing":"daily","value":"07:30","task":"Rain check","script":"rain.py"}"#;
        for (asked, json) in [(propose(None), before), (propose(Some("rain.py")), named)] {
            assert_eq!(serde_json::to_string(&asked).unwrap(), json);
            assert_eq!(serde_json::from_str::<SessionRequest>(json).unwrap(), asked);
        }
    }

    /// v50 (WO-079): a schedule's summary says which script it runs and how
    /// that has gone, and what hasn't happened yet isn't in it.
    #[test]
    fn a_scripts_summary_says_how_it_has_gone() {
        let new = ScriptSummary {
            path: String::from("/workspace/rain.py"),
            sha256: String::from("ab"),
            bytes: 13,
            limit_secs: 120,
            last: None,
            failures: 0,
            stopped: false,
        };
        let json = serde_json::to_string(&new).unwrap();
        assert_eq!(
            json,
            r#"{"path":"/workspace/rain.py","sha256":"ab","bytes":13,"limit_secs":120}"#
        );
        assert_eq!(serde_json::from_str::<ScriptSummary>(&json).unwrap(), new);
        for (end, how, failed) in [
            (ScriptEnd::Done, r#"{"how":"done"}"#, false),
            (
                ScriptEnd::Exited { code: 3 },
                r#"{"how":"exited","code":3}"#,
                true,
            ),
            (
                ScriptEnd::Signaled { signal: 9 },
                r#"{"how":"signaled","signal":9}"#,
                true,
            ),
            (ScriptEnd::OutOfTime, r#"{"how":"out-of-time"}"#, true),
            (ScriptEnd::Lost, r#"{"how":"lost"}"#, true),
            (ScriptEnd::NotStarted, r#"{"how":"not-started"}"#, true),
            (ScriptEnd::Busy, r#"{"how":"busy"}"#, false),
        ] {
            assert_eq!(end.failed(), failed, "{how}");
            let ran = ScriptSummary {
                last: Some(ScriptRan {
                    at: 1_790_000_000,
                    end,
                    ran_ms: 5,
                    printed: 7,
                }),
                failures: 3,
                stopped: true,
                ..new.clone()
            };
            let json = serde_json::to_string(&ran).unwrap();
            let last = format!(
                r#""last":{{"at":1790000000,"end":{how},"ran_ms":5,"printed":7}},"failures":3,"stopped":true}}"#
            );
            assert!(json.ends_with(&last), "{how}");
            assert_eq!(serde_json::from_str::<ScriptSummary>(&json).unwrap(), ran);
        }
    }

    /// v42 (WO-068): a run asks to forget a memory by its id, and hears
    /// whether it was forgotten at once.
    #[test]
    fn a_run_asks_to_forget_a_memory_by_its_id() {
        let forget = MemoryOp::Forget {
            id: String::from("kept-0a1b"),
        };
        let json = serde_json::to_string(&forget).unwrap();
        assert_eq!(json, r#"{"op":"forget","id":"kept-0a1b"}"#);
        assert_eq!(serde_json::from_str::<MemoryOp>(&json).unwrap(), forget);
        assert!(serde_json::from_str::<MemoryOp>(r#"{"op":"forget"}"#).is_err());
        assert!(serde_json::from_str::<MemoryOp>(r#"{"op":"forget","id":"x","why":"y"}"#).is_err());
        let json = serde_json::to_string(&MemoryResult::Forgotten).unwrap();
        assert_eq!(json, r#"{"result":"forgotten"}"#);
        assert_eq!(
            serde_json::from_str::<MemoryResult>(&json).unwrap(),
            MemoryResult::Forgotten
        );
        assert_eq!(crate::PROTOCOL_VERSION, 47);
    }
}
