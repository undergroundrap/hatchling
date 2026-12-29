//! The owner's conversation, kept across a restart (WO-026): sealed in a
//! store of its own (`HATCHLING_CONVERSATION_DIR`), written by the chat
//! and cleared by the owner alone.
//!
//! - **What's kept is what the chat holds:** the newest exchanges within
//!   the bounds of the window in use ([`conversation::Bounds`]), each kept
//!   once its answer is to be shown as written, and what the owner said
//!   in those before them. Read back, it's held to [`Bounds::MOST`], the
//!   most any window's bounds are. No session op reaches this store, so a
//!   cell can't add to it, read it or clear it.
//! - **Each side is kept raw, in entries of its own:** one, and as many
//!   more as it needs, up to [`PARTS`]. A side is at most
//!   [`Bounds::MOST`]'s history bytes as a run is sent it, so less as
//!   text, and an entry holds [`hatchling_core::MAX_SECRET_BYTES`]. A side
//!   kept before it could take more is its first entry alone. The index
//!   says which exchanges are the conversation, and their sides live in [`SLOTS`] slots, one more
//!   than a conversation holds at the most, so a new exchange never
//!   overwrites one kept. What the owner said earlier is in the index, so
//!   it changes with the exchanges it was said in, in one write.
//! - **A store from before there were [`SLOTS`]** has [`LEGACY_SLOTS`],
//!   and its index says none. It's moved as the broker starts
//!   ([`ConversationStore::resume`]): its sides are written again under
//!   numbers from [`LEGACY_SLOTS`] on, so in slots it never used, then the
//!   index names them, then the old slots go. Stopped at any step, the
//!   index names a whole conversation, the old one or the moved one.
//! - **A new conversation removes every slot,** whatever the index says,
//!   before the owner is told it started. What the memory loop hasn't read
//!   of it is set aside for the loop alone first
//!   (`conversation_aside`, #797), as is what compaction takes out; the
//!   chat is never given it again. A keep checks, with the store
//!   locked, that its conversation is still the chat's, so an answer to a
//!   message sent before is never written after.
//! - **Read once, at the broker's start** ([`at_start`]): the chat resumes
//!   it, and the app is shown it, under a notice. One that can't be read
//!   is removed, and the owner is told a new conversation started.
//! - **What the next run continues** (WO-053) is kept too
//!   ([`ConversationStore::carry_if`]): the records of the runs that
//!   stopped before they were done. They're tied to the exchange kept
//!   last, so ones a stop left behind, from before a later answer, are
//!   given to no run.
//! - **What was said with no app there to show it** (#1354) is kept beside
//!   it until an app was sent it ([`unseen`]): a schedule's answer, and
//!   Hatchling's own notices. The newest answers stay a week after that
//!   (#1505), so a restart doesn't take them from the chat.
//! - **Whether it read from outside** (WO-057) is in the index too
//!   ([`ConversationStore::taint_if`]): a conversation tainted before a
//!   restart is still tainted after it, and a new one isn't.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_core::SecretName;
use hatchling_core::conversation::{self, Bounds, ChatExchange, Conversation};
use hatchling_core::run_record::{Effect, JobState, RunRecord};
use hatchling_core::subagent::ToolUse;
use hatchling_core::ui::{ChatAuthor, ChatMessage, ReviewKind, ReviewState, UiEventBody};
use hatchling_scheduler::Timestamp;
use hatchling_vault::{OpensStores, SealedVault, Secret, Store};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::damaged_at;
use crate::in_flight::{Interrupted, Note, Waited};

use crate::Config;
use crate::api_stream::Bus;
use crate::app_stream::AppStream;
use crate::chat_run::Keeps;

#[path = "conversation_answers.rs"]
pub mod answers;
#[path = "conversation_aside.rs"]
mod aside;
#[path = "conversation_at_work.rs"]
mod at_work;
#[path = "conversation_given.rs"]
pub mod given;
#[path = "conversation_going.rs"]
mod going;
#[path = "conversation_numbers.rs"]
mod numbers;
#[path = "conversation_open.rs"]
mod open;
pub use aside::{ASIDE_SLOTS, ForLoop};

#[path = "conversation_said.rs"]
pub mod said;

#[path = "conversation_unanswered.rs"]
mod unanswered;
pub use unanswered::{NO_ANSWER_KEPT, NO_ANSWER_KEPT_ALL};

#[path = "conversation_unseen.rs"]
pub mod unseen;

#[path = "side_chats.rs"]
pub mod side;

/// The slots the sides are kept in: one more than a conversation holds at
/// the most ([`Bounds::MOST`]).
pub const SLOTS: u64 = 25;

/// The slots of a store from before #595, whose index says none: one more
/// than the 8 exchanges a conversation held then.
pub const LEGACY_SLOTS: u64 = 9;

/// The most entries one side is kept in: a side is at most
/// [`Bounds::MOST`]'s history bytes, and an entry holds
/// [`hatchling_core::MAX_SECRET_BYTES`].
pub const PARTS: usize = 3;

// A side at the most fits its parts, and a moved store's exchanges fit the
// slots the old one never used: held when the broker is built.
const _: () = assert!(Bounds::MOST.history_bytes <= PARTS * hatchling_core::MAX_SECRET_BYTES);
const _: () = assert!(LEGACY_SLOTS - 1 <= SLOTS - LEGACY_SLOTS);
const _: () = assert!(
    crate::conversation_taint::MAX_DESCRIBED_BYTES <= PARTS * hatchling_core::MAX_SECRET_BYTES
);

/// The slots an index that names none has: a store's from before #595.
const fn legacy_slots() -> u64 {
    LEGACY_SLOTS
}

/// What the app shows above a conversation kept across a restart.
pub const KEPT: &str =
    "Kept from before the broker restarted: the agent is still given this conversation.";

/// What the app shows above what the owner said earlier, kept across a
/// restart.
pub const EARLIER: &str = "Kept from before the broker restarted: what you said earlier in this conversation. The agent is still given these messages, but not its answers to them.";

/// What the app shows above what was said in a side chat before it started
/// afresh ([`AFRESH`]), kept across a restart.
pub const NOT_GIVEN: &str = "Kept from before the broker restarted, for you to read: the agent isn't given this part of the conversation.";

/// What the owner is told in a side chat they have share again what every
/// chat does (WO-082), where that begins.
pub const AFRESH: &str = "The agent starts afresh here. What's above stays in this chat for you to read, and the agent isn't given it any more.";

/// What the app shows above the message a run never finished answering
/// (WO-044, #1191).
pub const NOT_ANSWERED: &str = "Hatchling stopped before it answered the message below. It wasn't run again: send it again if you still want it.";

/// [`NOT_ANSWERED`], for a message and the further messages its run was
/// given.
pub const NOT_ANSWERED_ALL: &str = "Hatchling stopped before it answered the messages below. They weren't run again: send them again if you still want them.";

/// [`NOT_ANSWERED`], for a message that couldn't be kept to show.
pub const NOT_ANSWERED_UNKEPT: &str = "Hatchling stopped before it answered your last message, which couldn't be kept to show here. It wasn't run again: send it again if you still want it.";

/// What the app shows of `interrupted`, a run that never finished: which of
/// the owner's messages it hadn't answered, and how many of its Room
/// commands stopped with it, none said with none.
///
/// One it had only asked for may still have been waiting for a place: the
/// broker isn't told which.
#[must_use]
pub fn not_answered(interrupted: &Interrupted) -> String {
    let notice = if !interrupted.given.is_empty() {
        NOT_ANSWERED_ALL
    } else if interrupted.said.is_empty() {
        NOT_ANSWERED_UNKEPT
    } else {
        NOT_ANSWERED
    };
    let notice = match interrupted.lost {
        0 => notice.to_owned(),
        1 => format!(
            "{notice} Its run had a command running in its computer, or waiting to run, which stopped with it."
        ),
        lost => format!(
            "{notice} Its run had {lost} commands running in its computer, or waiting to run, which stopped with it."
        ),
    };
    match interrupted.ungiven {
        0 => notice,
        1 => format!("{notice} One more message it was given couldn't be kept to show here."),
        more => {
            format!("{notice} {more} more messages it was given couldn't be kept to show here.")
        }
    }
}

/// What the app shows above the owner's messages that stops before the
/// last left unanswered (#1270).
pub const NOT_ANSWERED_BEFORE: &str = "Earlier, Hatchling stopped before it answered the messages below. They weren't run again: send them again if you still want them.";

/// [`NOT_ANSWERED_BEFORE`], for one message.
pub const NOT_ANSWERED_BEFORE_ONE: &str = "Earlier, Hatchling stopped before it answered the message below. It wasn't run again: send it again if you still want it.";

/// [`NOT_ANSWERED_BEFORE`], for messages none of which could be kept to
/// show.
pub const NOT_ANSWERED_BEFORE_UNKEPT: &str = "Earlier, Hatchling stopped before it answered you, and what you sent couldn't be kept to show here. It wasn't run again: send it again if you still want it.";

/// What the app shows of `before`, the owner's messages that stops before
/// the last left unanswered, and how many couldn't be kept to show.
#[must_use]
pub fn not_answered_before(before: &Waited) -> String {
    if before.said.is_empty() {
        return String::from(NOT_ANSWERED_BEFORE_UNKEPT);
    }
    let notice = if before.count() == 1 {
        NOT_ANSWERED_BEFORE_ONE
    } else {
        NOT_ANSWERED_BEFORE
    };
    with_unkept(notice, before.unkept)
}

/// `notice`, then how many messages couldn't be kept to show under it,
/// none said with none.
fn with_unkept(notice: &str, unkept: u32) -> String {
    match unkept {
        0 => notice.to_owned(),
        1 => format!("{notice} One more couldn't be kept to show here."),
        more => format!("{notice} {more} more couldn't be kept to show here."),
    }
}

/// What the app shows above the owner's messages that waited their turn
/// when Hatchling stopped (#1193).
pub const NOT_TAKEN: &str = "Hatchling stopped while the messages below waited their turn. They weren't run: send them again if you still want them.";

/// [`NOT_TAKEN`], for one message.
pub const NOT_TAKEN_ONE: &str = "Hatchling stopped while the message below waited its turn. It wasn't run: send it again if you still want it.";

/// What the app shows of `waited`, the owner's messages that waited their
/// turn when Hatchling stopped, and how many couldn't be kept to show.
#[must_use]
pub fn not_taken(waited: &Waited) -> String {
    let notice = if waited.count() == 1 {
        NOT_TAKEN_ONE
    } else {
        NOT_TAKEN
    };
    with_unkept(notice, waited.unkept)
}

/// What the app shows when the conversation kept couldn't be read.
pub const UNREADABLE: &str = "The conversation kept before the broker restarted couldn't be read, so this is a new conversation. The broker's log says why.";

/// The index's entry name.
const INDEX: &str = "index";

/// The entry the skill descriptions the broker holds are kept in
/// (WO-069), in parts as a side is: the install's, so a new conversation
/// leaves it.
const DESCRIBED: &str = "described";

/// The entry the chat run in flight is noted in (WO-044), in parts as a
/// side is.
const IN_FLIGHT: &str = "in-flight";

/// The entry what a run that never finished left is kept in (WO-044,
/// #1191), until the next exchange is kept.
const INTERRUPTED: &str = "interrupted";

/// The entry the owner's messages that stops before the last left
/// unanswered are kept in (#1270), in parts as a side is, until the next
/// exchange is kept.
const UNANSWERED: &str = "unanswered";

/// The entry the owner's messages waiting their turn are kept in (#1193),
/// in parts as a side is.
const WAITING: &str = "waiting";

/// The entry what waited when Hatchling stopped is held in, until the
/// next exchange is kept.
const WAITED: &str = "waited";

/// The entry the records the chat's next run continues are kept in
/// (WO-053): one entry, so a stop as it's written leaves the last whole.
const CARRIED: &str = "carried";

/// The entry with the words in the conversation that aren't the owner's own,
/// whatever they look like, for the runs after the one given them
/// ([`crate::said::hold`]): in parts as a side is, until the next
/// conversation.
const HELD_WORDS: &str = "held-words";

/// Between two descriptions kept: a control character, which none holds
/// ([`crate::conversation_taint::described`]).
const BETWEEN: char = '\u{1e}';

/// Serializes the store's writers within a broker.
static STORE: Mutex<()> = Mutex::new(());

/// What the main chat's store held when the broker started, read once.
static AT_START: OnceLock<AtStart> = OnceLock::new();

/// What one chat's store held when the broker started, read once, before
/// anything is kept there.
#[derive(Debug)]
pub struct AtStart {
    /// The conversation kept.
    pub resumed: Resumed,
    /// The run that answered each exchange kept (WO-043).
    runs: Vec<String>,
    /// What a run that never finished left (WO-044).
    pub interrupted: Option<Interrupted>,
    /// Whether that run is one the last stop ended, not one held from a
    /// start before.
    pub stopped_now: bool,
    /// Whether what a run that never finished left couldn't be held: the
    /// conversation goes on as having read from outside.
    hold_failed: bool,
    /// The owner's messages that stops before the last left unanswered
    /// (#1270).
    unanswered: Option<Waited>,
    /// What waited its turn when Hatchling stopped (#1193).
    waited: Option<Waited>,
    /// The messages in it that no answer is kept to, and where they stood
    /// (#1271).
    left: Vec<unanswered::Place>,
    /// Those of the owner's messages in it that were said in a call.
    spoken: Vec<said::Message>,
    /// How much of the conversation a run that shares is given (WO-082): none
    /// when all of it is, as in the main chat, and in one kept separate.
    fresh: Option<given::Fresh>,
    /// What schedules said in it that no app was sent, and what one was
    /// (#1494): a side chat's, as the main one's is [`unseen`]'s to hold.
    unseen: unseen::Unseen,
}

impl Default for AtStart {
    /// A new chat's: nothing.
    fn default() -> Self {
        Self {
            resumed: Resumed::Kept(Conversation::default()),
            runs: Vec::new(),
            interrupted: None,
            stopped_now: false,
            hold_failed: false,
            unanswered: None,
            waited: None,
            left: Vec::new(),
            spoken: Vec::new(),
            fresh: None,
            unseen: unseen::Unseen::default(),
        }
    }
}

/// The conversations whose earlier waiting couldn't be held at start, by
/// their store's root and their side chat (#1193): nothing is kept in its place, so the next
/// start finds it still.
static WAITING_HELD_FAILED: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// Which exchanges are the conversation: those numbered from
/// `next - kept` up to `next`, each in the slot its number gives among
/// `slots`, and what the owner said `earlier`, oldest first. An index from
/// before there was any says nothing was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    next: u64,
    kept: u64,
    /// How many slots its sides go round: [`SLOTS`], or [`LEGACY_SLOTS`]
    /// in an index from before there were more.
    #[serde(default = "legacy_slots")]
    slots: u64,
    #[serde(default)]
    earlier: Vec<String>,
    /// The cell id of the run that answered each exchange kept, in their
    /// order; none, empty, for one that named none (WO-043). Empty in an
    /// index from before runs were kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runs: Vec<String>,
    /// The model server each exchange kept went to, as a `host:port`, in
    /// their order; none, empty, for one that isn't known (#806). Empty in
    /// an index from before servers were kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    servers: Vec<String>,
    /// Whether a run in the conversation read from outside, or a file was
    /// sent into it (WO-057): none in an index from before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tainted: bool,
}

/// What entry [`HELD_WORDS`] holds.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HeldWords {
    /// Whether a run was given a message of the owner's since the
    /// conversation began: the words may be what it was given, and say
    /// nothing of what the owner writes after.
    begun: bool,
    /// The words, the oldest first.
    words: Vec<String>,
}

impl Default for Index {
    /// A new store's: nothing kept, in [`SLOTS`] slots.
    fn default() -> Self {
        Self {
            next: 0,
            kept: 0,
            slots: SLOTS,
            earlier: Vec::new(),
            runs: Vec::new(),
            servers: Vec::new(),
            tainted: false,
        }
    }
}

/// What the chat's next run is given of the runs before it that stopped
/// before they were done (WO-053), as the chat holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Carried {
    /// The number the next exchange has once the last of these runs' is
    /// kept: once another is, they're from before it.
    next: u64,
    /// The records, oldest first.
    pub records: Vec<RunRecord>,
    /// Whether the conversation carries none from now on: one held a
    /// secret.
    pub withheld: bool,
}

impl Carried {
    /// This, as JSON that fits one entry: past it, the oldest record's last
    /// entries are counted in place of kept, as one past a record's bounds
    /// is.
    fn fitted(mut self) -> Result<String, String> {
        loop {
            let text = serde_json::to_string(&self)
                .map_err(|error| format!("the conversation's {CARRIED} doesn't encode: {error}"))?;
            let over = text.len().saturating_sub(hatchling_core::MAX_SECRET_BYTES);
            if over == 0 {
                return Ok(text);
            }
            let Some(oldest) = self
                .records
                .iter_mut()
                .find(|record| !record.entries.is_empty())
            else {
                return Err(format!(
                    "the conversation's {CARRIED} is larger than is kept"
                ));
            };
            oldest.cut_to(oldest.bytes().saturating_sub(over));
        }
    }

    /// One that can't be read: the conversation carries none.
    #[must_use]
    pub const fn unreadable() -> Self {
        Self {
            next: 0,
            records: Vec::new(),
            withheld: true,
        }
    }
}

#[cfg(test)]
impl Carried {
    /// `records` and `withheld`, as a store read them.
    pub(crate) const fn of(records: Vec<RunRecord>, withheld: bool) -> Self {
        Self {
            next: 0,
            records,
            withheld,
        }
    }
}

/// `each` exchange kept's, in their order, and the newest's, as the index
/// that keeps the last `kept` of them says them.
fn and_newest(mut each: Vec<String>, newest: Option<&str>, kept: u64) -> Vec<String> {
    each.push(newest.unwrap_or_default().to_owned());
    let over = each
        .len()
        .saturating_sub(usize::try_from(kept).unwrap_or(usize::MAX));
    each.split_off(over)
}

/// The slot exchange `number` is kept in, among `slots`.
const fn slot(number: u64, slots: u64) -> u64 {
    number % slots
}

/// Whether the chat goes on with a conversation from before the broker
/// started, as `resumed` says: one kept with something in it. With none
/// kept, or none read, the chat's conversation is a new one.
#[must_use]
pub fn goes_on(resumed: Option<&Resumed>) -> bool {
    matches!(
        resumed,
        Some(Resumed::Kept(kept)) if !kept.exchanges.is_empty() || !kept.earlier.is_empty()
    )
}

/// What the broker found kept when it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resumed {
    /// The conversation kept; empty when there was none.
    Kept(Conversation),
    /// One that couldn't be read, and was removed.
    Unreadable,
}

/// Why an entry couldn't be read, never what it holds.
struct Unread {
    why: String,
    /// Whether it may be read later: a failure of the disk, not damage.
    may_pass: bool,
}

/// The conversation's sealed store.
pub struct ConversationStore<'k> {
    root: &'k Path,
    keys: &'k dyn OpensStores,
    /// Where the broker's vault is, which says whose app is told of a deletion:
    /// none for a run's note alone.
    vault: Option<&'k Path>,
    /// Whether exchanges taken out are set aside for the memory loop: only
    /// when scheduling is on, as the loop runs only then (#797).
    aside: bool,
    /// The side chat whose conversation it is (WO-078): none is the main
    /// chat's.
    side: Option<String>,
}

/// The store's entries, as one chat names them: a side chat's have its id
/// in front (WO-078), and the main chat's are as they were before there
/// were others.
struct Entries<'s> {
    vault: SealedVault<'s>,
    side: Option<&'s str>,
}

impl<'s> std::ops::Deref for Entries<'s> {
    type Target = SealedVault<'s>;

    fn deref(&self) -> &SealedVault<'s> {
        &self.vault
    }
}

#[cfg(test)]
impl<'s> From<SealedVault<'s>> for Entries<'s> {
    /// The main chat's, and the install's.
    fn from(vault: SealedVault<'s>) -> Self {
        Self { vault, side: None }
    }
}

impl Entries<'_> {
    /// The name of the chat's entry `raw`.
    fn name(&self, raw: &str) -> Result<SecretName, String> {
        ConversationStore::name(&self.raw(raw))
    }

    /// [`Self::name`], as it stands among the store's.
    fn raw(&self, raw: &str) -> String {
        self.side
            .map_or_else(|| raw.to_owned(), |side| format!("{side}-{raw}"))
    }
}

impl std::fmt::Debug for ConversationStore<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConversationStore")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl<'k> ConversationStore<'k> {
    /// The store `config` gives the broker, opened with `keys`, for the
    /// chat a run's own `config` answers, or the main one; `None` when
    /// the operator gave it none, and the conversation stays in memory.
    #[must_use]
    pub fn of(config: &'k Config, keys: &'k dyn OpensStores) -> Option<Self> {
        Self::of_main(config, keys).map(|store| store.in_chat(config.scheduler.side_chat.clone()))
    }

    /// [`Self::of`], for the main chat, whichever `config` answers.
    pub(crate) fn of_main(config: &'k Config, keys: &'k dyn OpensStores) -> Option<Self> {
        let root = config.scheduler.conversation.as_path();
        (!root.as_os_str().is_empty()).then_some(Self {
            root,
            keys,
            vault: Some(config.vault.root.as_path()),
            aside: config.scheduler.enabled(),
            side: None,
        })
    }

    /// The store of the conversation in the side chat `side`, or, with
    /// none, as it is (WO-078). The memory loop reads the main chat alone,
    /// so nothing of a side chat's is set aside for it.
    #[must_use]
    pub fn in_chat(self, side: Option<String>) -> Self {
        if side.is_none() {
            return self;
        }
        Self {
            aside: false,
            side,
            ..self
        }
    }

    /// The store at `root`, opened with `keys`, for a run's note alone: it
    /// sets nothing aside.
    #[must_use]
    pub const fn at(root: &'k Path, keys: &'k dyn OpensStores) -> Self {
        Self {
            root,
            keys,
            vault: None,
            aside: false,
            side: None,
        }
    }

    /// Does `with` the stream to the owner's app, where there is one. The store
    /// may be locked: the stream takes no lock of the store's.
    fn on_the_stream(&self, with: impl FnOnce(&AppStream)) {
        if let Some(vault) = self.vault {
            with(&crate::app_stream::stream_of(vault));
        }
    }

    /// Its chat, as a message kept says it was sent in one: [`said::MAIN`]
    /// for the main one.
    fn chat(&self) -> &str {
        self.side.as_deref().unwrap_or(said::MAIN)
    }

    /// Where its run at work is noted.
    fn run_slot(&self) -> at_work::At {
        at_work::At::new(self.root, self.chat())
    }

    /// The chat's own entries.
    fn vault(&self) -> Result<Entries<'_>, String> {
        Ok(Entries {
            side: self.side.as_deref(),
            ..self.install()?
        })
    }

    /// The entries that are the install's, one for all its chats: what the
    /// main chat's are named as.
    fn install(&self) -> Result<Entries<'_>, String> {
        SealedVault::open_in(self.root, self.keys, Store::CONVERSATION)
            .map(|vault| Entries { vault, side: None })
            .map_err(|error| format!("the conversation can't be opened: {error}"))
    }

    /// Where the chat's failure to hold what waited is noted.
    fn waits_at(&self) -> std::path::PathBuf {
        self.side
            .as_ref()
            .map_or_else(|| self.root.to_path_buf(), |side| self.root.join(side))
    }

    fn name(raw: &str) -> Result<SecretName, String> {
        raw.parse()
            .map_err(|_| format!("the conversation's entry name {raw:?} is invalid"))
    }

    /// The entry names of slot `slot`'s sides: what the owner said, and
    /// what the owner was shown.
    fn sides(slot: u64) -> [String; 2] {
        [format!("user-{slot}"), format!("assistant-{slot}")]
    }

    /// The entry name of the record of the run that answered slot `slot`'s
    /// exchange (WO-053).
    fn record_entry(slot: u64) -> String {
        format!("record-{slot}")
    }

    fn read_index(vault: &Entries<'_>) -> Result<Option<Index>, String> {
        let secret = match vault.fetch(&vault.name(INDEX)?) {
            Ok(secret) => secret,
            Err(hatchling_vault::Error::NotFound { .. }) => return Ok(None),
            Err(error) => return Err(format!("the conversation can't be read: {error}")),
        };
        Self::index_of(secret.as_bytes()).map(Some)
    }

    /// The index `bytes` hold.
    ///
    /// # Errors
    ///
    /// Why they never will be one.
    fn index_of(bytes: &[u8]) -> Result<Index, String> {
        let index: Index = serde_json::from_slice(bytes).map_err(|error| {
            format!(
                "the conversation's index is corrupt: {}",
                damaged_at(&error)
            )
        })?;
        if index.slots != SLOTS && index.slots != LEGACY_SLOTS {
            return Err(String::from(
                "the conversation's index names slots no store has",
            ));
        }
        if index.kept >= index.slots || index.kept > index.next {
            return Err(String::from(
                "the conversation's index holds more than a conversation can",
            ));
        }
        if conversation::earlier(&index.earlier, &Bounds::MOST).len() != index.earlier.len() {
            return Err(String::from(
                "what the owner said earlier is past the bounds a run is given",
            ));
        }
        let runs = u64::try_from(index.runs.len()).unwrap_or(u64::MAX);
        if !(runs == 0 || runs == index.kept)
            || !index.runs.iter().all(|run| crate::library::is_reply(run))
        {
            return Err(String::from(
                "the conversation's runs aren't its exchanges'",
            ));
        }
        let servers = u64::try_from(index.servers.len()).unwrap_or(u64::MAX);
        if !(servers == 0 || servers == index.kept) {
            return Err(String::from(
                "the conversation's servers aren't its exchanges'",
            ));
        }
        Ok(index)
    }

    fn write(vault: &Entries<'_>, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        let secret = Secret::new(bytes)
            .map_err(|error| format!("the conversation's {name} doesn't fit: {error}"))?;
        vault
            .store(&vault.name(name)?, &secret)
            .map_err(|error| format!("the conversation's {name} can't be written: {error}"))
    }

    /// The index, or a new one: numbered past every exchange there was
    /// ([`numbers`]), so a number is never the loop's twice (#797).
    fn index_or_new(vault: &Entries<'_>) -> Result<Index, String> {
        Self::read_index(vault)?.map_or_else(|| Self::new_index(vault), Ok)
    }

    /// The index of a store that has none that reads.
    ///
    /// # Errors
    ///
    /// Why it can't be told how far the numbers got.
    fn new_index(vault: &Entries<'_>) -> Result<Index, String> {
        Ok(Index {
            next: Self::past_all(vault)?,
            ..Index::default()
        })
    }

    /// The index, if there is one that reads: none for one that never will,
    /// whose conversation the next start leaves behind. Judged by one read:
    /// one that failed in passing never counts as lost.
    ///
    /// # Errors
    ///
    /// Why the store couldn't read it, when that may pass.
    fn index_unless_lost(vault: &Entries<'_>) -> Result<Option<Index>, String> {
        match vault.fetch(&vault.name(INDEX)?) {
            Ok(secret) => Ok(Self::index_of(secret.as_bytes()).ok()),
            Err(error) if Self::never_reads(&error) => Ok(None),
            Err(error) => Err(format!("the conversation can't be read: {error}")),
        }
    }

    /// Whether there's no entry, or one that never opens, where reading it
    /// failed with `error`.
    const fn never_reads(error: &hatchling_vault::Error) -> bool {
        matches!(error, hatchling_vault::Error::NotFound { .. }) || Self::never_opens(error)
    }

    /// Whether an entry that failed to open with `error` never will: it's
    /// damaged, or sealed with another key. A failure of the disk may pass.
    const fn never_opens(error: &hatchling_vault::Error) -> bool {
        use hatchling_vault::Error;
        matches!(
            error,
            Error::DecryptFailed { .. }
                | Error::Malformed { .. }
                | Error::NotSealed { .. }
                | Error::OldEnvelope { .. }
        )
    }

    /// Writes the index, and before it that its numbers are given.
    fn write_index(vault: &Entries<'_>, index: &Index) -> Result<(), String> {
        Self::reserve(vault, index.next);
        let bytes = serde_json::to_vec(index)
            .map_err(|error| format!("the conversation's index doesn't encode: {error}"))?;
        Self::write(vault, INDEX, bytes)
    }

    /// The entry name of part `part` of side `side`: the side's own name
    /// for its first.
    fn part(side: &str, part: usize) -> String {
        if part == 0 {
            side.to_owned()
        } else {
            format!("{side}-{part}")
        }
    }

    /// Removes the entry `name`: one already gone is fine.
    fn remove(vault: &Entries<'_>, name: &str) -> Result<(), String> {
        match vault.remove(&vault.name(name)?) {
            Ok(()) | Err(hatchling_vault::Error::NotFound { .. }) => Ok(()),
            Err(error) => Err(format!(
                "the conversation's {name} can't be removed: {error}"
            )),
        }
    }

    /// Removes each of the entries `names`, whichever of the others won't go.
    ///
    /// # Errors
    ///
    /// Why the first that's still there couldn't be removed.
    fn remove_all(
        vault: &Entries<'_>,
        names: impl IntoIterator<Item = String>,
    ) -> Result<(), String> {
        names
            .into_iter()
            .map(|name| Self::remove(vault, &name))
            .fold(Ok(()), Result::and)
    }

    /// The names slot `slot`'s entries have: its sides', every part, and
    /// its record's.
    fn slot_entries(slot: u64) -> impl Iterator<Item = String> {
        Self::sides(slot)
            .into_iter()
            .flat_map(|side| (0..PARTS).map(move |part| Self::part(&side, part)))
            .chain(std::iter::once(Self::record_entry(slot)))
    }

    /// Removes slot `slot`'s sides, every part: one already gone is fine.
    fn clear_slot(vault: &Entries<'_>, slot: u64) -> Result<(), String> {
        Self::slot_entries(slot).try_for_each(|name| Self::remove(vault, &name))
    }

    /// The names of the store's entries, of every chat, as they're stored.
    ///
    /// # Errors
    ///
    /// Why they can't be listed.
    fn stored(&self) -> Result<std::collections::BTreeSet<String>, String> {
        crate::vault_access::stored_names(self.root)
            .map(|names| names.into_iter().collect())
            .map_err(|_| String::from("the conversation's entries can't be listed"))
    }

    /// The names of the chat's entries that are there of exchanges its open
    /// conversation doesn't hold: an earlier one's, that couldn't be cleared
    /// when it ended. With an index that will never read, all of them are.
    /// So are those set aside for the memory loop that its list doesn't name:
    /// a stop between writing the two leaves them. And so is what schedules
    /// said there that was to go and couldn't ([`Self::told_unnamed`]).
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    fn left_behind(&self, vault: &Entries<'_>) -> Result<Vec<String>, String> {
        let index = Self::index_unless_lost(vault)?.unwrap_or_default();
        let held: std::collections::BTreeSet<u64> = (index.next.saturating_sub(index.kept)
            ..index.next)
            .map(|number| slot(number, index.slots))
            .collect();
        let there = self.stored()?;
        Ok((0..SLOTS)
            .filter(|slot| !held.contains(slot))
            .flat_map(Self::slot_entries)
            .chain(Self::aside_unnamed(vault)?)
            .chain(Self::told_unnamed(vault)?)
            .filter(|name| there.contains(&vault.raw(name)))
            .collect())
    }

    /// Keeps `text` as side `side`: in as many parts as it needs, and
    /// any part an earlier side there had past them removed.
    fn write_side(vault: &Entries<'_>, side: &str, text: &str) -> Result<(), String> {
        let bytes = text.as_bytes();
        let parts: Vec<&[u8]> = if bytes.is_empty() {
            vec![bytes]
        } else {
            bytes.chunks(hatchling_core::MAX_SECRET_BYTES).collect()
        };
        if parts.len() > PARTS {
            return Err(format!(
                "the conversation's {side} is larger than a side is kept"
            ));
        }
        for (at, part) in parts.iter().enumerate() {
            Self::write(vault, &Self::part(side, at), part.to_vec())?;
        }
        for past in parts.len()..PARTS {
            Self::remove(vault, &Self::part(side, past))?;
        }
        Ok(())
    }

    /// Side `side`, its parts read in order until one isn't there.
    fn read_side(vault: &Entries<'_>, side: &str) -> Result<String, String> {
        Self::read_judged(vault, side)
            .map_err(|unread| unread.why)?
            .ok_or_else(|| format!("the conversation's {side} isn't there"))
    }

    /// [`Self::read_side`], none when it isn't there, and whether what kept
    /// it from being read may pass: not when it's damaged, as nothing will
    /// ever be read there. Judged by the read that failed: another one tells
    /// of another moment, and would have a failure that passed meanwhile taken
    /// for damage.
    fn read_judged(vault: &Entries<'_>, side: &str) -> Result<Option<String>, Unread> {
        let mut bytes = Vec::new();
        for at in 0..PARTS {
            let name = Self::part(side, at);
            // Nothing is read without a name, so nothing is damaged.
            let entry = vault.name(&name).map_err(|why| Unread {
                why,
                may_pass: true,
            })?;
            match vault.fetch(&entry) {
                Ok(secret) => bytes.extend_from_slice(secret.as_bytes()),
                Err(hatchling_vault::Error::NotFound { .. }) if at > 0 => break,
                Err(hatchling_vault::Error::NotFound { .. }) => return Ok(None),
                Err(error) => {
                    return Err(Unread {
                        why: format!("the conversation's {name} can't be read: {error}"),
                        may_pass: !Self::never_opens(&error),
                    });
                }
            }
        }
        String::from_utf8(bytes).map(Some).map_err(|_| Unread {
            why: format!("the conversation's {side} isn't text"),
            may_pass: false,
        })
    }

    /// [`Self::read_judged`], made once more after a failure that may pass.
    fn read_twice(vault: &Entries<'_>, side: &str) -> Result<Option<String>, Unread> {
        match Self::read_judged(vault, side) {
            Err(unread) if unread.may_pass => Self::read_judged(vault, side),
            judged => judged,
        }
    }

    /// The conversation kept, oldest first; nothing when none is.
    ///
    /// The sides a keep wrote before its index, when the broker stopped
    /// in between, are removed: they were never part of it. A store with
    /// [`LEGACY_SLOTS`] is moved to [`SLOTS`] ([`Self::move_slots`]).
    ///
    /// # Errors
    ///
    /// Why it can't be read: the store's failure, an entry that isn't
    /// what the chat writes, or a conversation past the most a run is
    /// given.
    pub fn resume(&self) -> Result<Conversation, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let Some(index) = Self::read_index(&vault)? else {
            return Ok(Conversation::default());
        };
        Self::clear_slot(&vault, slot(index.next, index.slots))?;
        let exchanges = (index.next - index.kept..index.next)
            .map(|number| {
                let [user, assistant] = Self::sides(slot(number, index.slots));
                Ok(ChatExchange {
                    user: Self::read_side(&vault, &user)?,
                    assistant: Self::read_side(&vault, &assistant)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if conversation::recent(&exchanges, &Bounds::MOST).len() != exchanges.len() {
            return Err(String::from(
                "the conversation kept is past the most a run is given",
            ));
        }
        let earlier = index.earlier.clone();
        if index.slots == SLOTS {
            self.gone_on(&vault, index);
        } else {
            Self::move_slots(&vault, &index, &exchanges)?;
        }
        Ok(Conversation { earlier, exchanges })
    }

    /// Moves a conversation kept in `index`'s slots to [`SLOTS`], its
    /// `exchanges` read: each is written again, numbered from
    /// `index.slots` on, so in a slot the old index never names; then the
    /// new index names them, in one write; then the old slots go. A stop
    /// before the index leaves the old conversation whole, and one after
    /// leaves the new.
    fn move_slots(
        vault: &Entries<'_>,
        index: &Index,
        exchanges: &[ChatExchange],
    ) -> Result<(), String> {
        let first = index.slots;
        for (number, exchange) in (first..).zip(exchanges) {
            let [user, assistant] = Self::sides(slot(number, SLOTS));
            Self::write_side(vault, &user, &exchange.user)?;
            Self::write_side(vault, &assistant, &exchange.assistant)?;
        }
        let kept = u64::try_from(exchanges.len()).unwrap_or(u64::MAX);
        Self::write_index(
            vault,
            &Index {
                next: first.saturating_add(kept),
                kept,
                slots: SLOTS,
                earlier: index.earlier.clone(),
                runs: index.runs.clone(),
                servers: index.servers.clone(),
                tainted: index.tainted,
            },
        )?;
        for old in 0..index.slots {
            Self::clear_slot(vault, old)?;
        }
        tracing::info!(
            kept,
            "the conversation kept was moved to its store's new slots"
        );
        Ok(())
    }

    /// Keeps `conversation`, as the chat holds it once its newest exchange
    /// (the last, if any) is kept, if `current` says, with the store
    /// locked, that its conversation is still the chat's. Whether it did.
    ///
    /// The newest exchange is written, and named the conversation's with
    /// those before it the chat holds, never more than the store holds
    /// with it; with none, nothing is. What the owner said earlier is
    /// kept with them.
    ///
    /// # Errors
    ///
    /// Why it can't be kept: the store's failure.
    pub fn keep_if(
        &self,
        current: impl FnOnce() -> bool,
        conversation: &Conversation,
        run: Option<&str>,
        record: Option<&RunRecord>,
        server: Option<&str>,
    ) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !current() {
            return Ok(false);
        }
        let vault = self.vault()?;
        let index = self.gone_on(&vault, Self::index_or_new(&vault)?);
        Self::given_begins(&vault, &index)?;
        let kept = u64::try_from(conversation.exchanges.len())
            .unwrap_or(u64::MAX)
            .min(index.kept.saturating_add(1))
            .min(index.slots.saturating_sub(1));
        let number = index.next;
        let next = number
            .checked_add(1)
            .ok_or_else(|| String::from("the conversation has no number left"))?;
        // With an exchange, at least it is kept: every store has slots
        // for more than one.
        if let Some(newest) = conversation.exchanges.last() {
            let at = slot(number, index.slots);
            let [user, assistant] = Self::sides(at);
            Self::write_side(&vault, &user, &newest.user)?;
            Self::write_side(&vault, &assistant, &newest.assistant)?;
            // An exchange kept after a run that never finished: the owner
            // has seen what it left, and the next run was given it. So
            // with what waited its turn.
            Self::remove_side(&vault, INTERRUPTED)?;
            Self::remove_side(&vault, UNANSWERED)?;
            Self::remove_side(&vault, WAITED)?;
            // The record of the run that answered it (WO-053), when the
            // session left one: a slot never holds another run's.
            match record {
                Some(record) => {
                    let bytes = serde_json::to_vec(record).map_err(|error| {
                        format!("the conversation's record doesn't encode: {error}")
                    })?;
                    Self::write(&vault, &Self::record_entry(at), bytes)?;
                }
                None => Self::remove(&vault, &Self::record_entry(at))?,
            }
        }
        // Whether the owner deleted what they said in it while its run worked
        // (WO-081): said before the index names it.
        Self::bound_going(
            &vault,
            || Ok(number),
            // The messages are the install's, one list for all its chats.
            || Ok(self.said().next_message(&self.install()?)),
        )?;
        let mut open = self.open_beside(&vault, &index)?;
        let newest = conversation.exchanges.last();
        if newest.is_some_and(|newest| self.says_forgotten(newest)) {
            open.get_or_insert_with(|| open::Open::of(&index))
                .skip(number);
        }
        if let Some(open) = open {
            self.write_open(&vault, &open.with_newest(run, next, kept))?;
        }
        let earlier = conversation::earlier(&conversation.earlier, &Bounds::MOST);
        // The exchanges the conversation no longer holds, set aside for the
        // memory loop before they go (#797).
        if self.aside {
            self.set_aside_logged(&vault, &index, number - index.kept..next - kept);
        }
        let gone = number - index.kept..next - kept;
        let gone: Vec<u64> = gone.map(|gone| slot(gone, index.slots)).collect();
        self.let_go_of_answers(&vault, &gone);
        // The run that answered each exchange kept, and the server it went
        // to: those before, as the index says them, and the newest's, kept
        // with it in this one write. With none kept, they're none.
        let run = run.filter(|run| crate::library::is_reply(run));
        let runs = and_newest(Self::runs_of(&index), run, kept);
        let servers = and_newest(Self::servers_of(&index), server, kept);
        Self::write_index(
            &vault,
            &Index {
                next,
                kept,
                slots: index.slots,
                earlier,
                runs,
                servers,
                tainted: index.tainted,
            },
        )?;
        // The exchanges the conversation no longer holds.
        for gone in gone {
            Self::clear_slot(&vault, gone)?;
        }
        // The run that answered it is done, once its exchange is kept: a
        // stop before this leaves a note whose run is kept, which the
        // start drops ([`ConversationStore::hold_interrupted`]).
        if let Some(run) = run.filter(|_| !conversation.exchanges.is_empty()) {
            let ended = Self::read_json::<Note>(&vault, IN_FLIGHT).and_then(|note| match note {
                Some(Ok(note)) if note.run == run => Self::remove_side(&vault, IN_FLIGHT),
                _ => Ok(()),
            });
            if let Err(error) = ended {
                tracing::warn!(%error, "a kept run's note can't be cleared");
            }
            at_work::ended(&self.run_slot(), run);
        }
        Ok(true)
    }

    /// The run that answered each of `index`'s exchanges: none for each of
    /// an index from before runs were kept.
    fn runs_of(index: &Index) -> Vec<String> {
        if index.runs.is_empty() {
            vec![String::new(); usize::try_from(index.kept).unwrap_or(0)]
        } else {
            index.runs.clone()
        }
    }

    /// The server each of `index`'s exchanges went to: not known for each
    /// of an index from before servers were kept.
    fn servers_of(index: &Index) -> Vec<String> {
        if index.servers.is_empty() {
            vec![String::new(); usize::try_from(index.kept).unwrap_or(0)]
        } else {
            index.servers.clone()
        }
    }

    /// The run that answered each exchange kept, in their order: none,
    /// empty, for one kept before runs were.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn runs(&self) -> Result<Vec<String>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        Ok(Self::read_index(&vault)?.map_or_else(Vec::new, |index| Self::runs_of(&index)))
    }

    /// The record of the run that answered each exchange kept, in their
    /// order (WO-053): none for one whose run left none, or kept before
    /// records were.
    ///
    /// # Errors
    ///
    /// Why they can't be read: the store's failure, or a record that isn't
    /// one.
    pub fn records(&self) -> Result<Vec<Option<RunRecord>>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::records_in(&self.vault()?)
    }

    /// Keeps `records` as what the conversation's next run continues
    /// (WO-053), in place of what was kept, if `current` says, with the
    /// store locked, that it's still the chat's: whether it did. With
    /// `withheld`, it carries none from now on. With neither, what was
    /// kept goes. `ahead` of an exchange, they're of the run it's kept for.
    ///
    /// # Errors
    ///
    /// Why they can't be kept: the store's failure.
    pub fn carry_if(
        &self,
        current: impl FnOnce() -> bool,
        records: &[RunRecord],
        withheld: bool,
        ahead: bool,
    ) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !current() {
            return Ok(false);
        }
        let vault = self.vault()?;
        if records.is_empty() && !withheld {
            Self::remove_side(&vault, CARRIED)?;
        } else {
            let next = Self::index_or_new(&vault)?.next;
            let carried = Carried {
                next: next.saturating_add(u64::from(ahead)),
                records: records.to_vec(),
                withheld,
            };
            Self::write_side(&vault, CARRIED, &carried.fitted()?)?;
        }
        Ok(true)
    }

    /// What the conversation's next run continues, as it was last kept
    /// ([`ConversationStore::carry_if`]): no records when an exchange was
    /// kept since, as that run answered. Kept ahead of one that never was,
    /// they're still what the next run continues.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn carried(&self) -> Result<Carried, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::carried_in(&self.vault()?)
    }

    /// [`ConversationStore::carried`], from `vault`.
    fn carried_in(vault: &Entries<'_>) -> Result<Carried, String> {
        let mut carried = Self::read_whole::<Carried>(vault, CARRIED)?.unwrap_or_default();
        if carried.next < Self::index_or_new(vault)?.next {
            carried.records.clear();
        }
        Ok(carried)
    }

    /// How each command the conversation's runs ran came out, by its
    /// name, as last said (WO-044): in the receipt of a run that never
    /// finished, unless the owner had left its conversation, then in what
    /// its next run continues, which an earlier such run's record is in
    /// while it's carried (#1270), then in each exchange's record from the latest.
    /// Those of runs kept apart are said only to a run that's `apart` too
    /// (WO-082).
    ///
    /// # Errors
    ///
    /// Why they can't be read: the store's failure, or a record or
    /// receipt that isn't one.
    pub fn job_states(&self, apart: bool) -> Result<BTreeMap<String, JobState>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let receipt = Self::read_whole::<Interrupted>(&vault, INTERRUPTED)?
            .filter(|receipt| !receipt.moved)
            .map(|receipt| receipt.record);
        // What it continues that can't be read is said as the chat starts,
        // and what's known without it still is.
        let carried = Self::carried_in(&vault).unwrap_or_default();
        let records = Self::records_in(&vault)?;
        let mut states = BTreeMap::new();
        for record in receipt
            .iter()
            .chain(carried.records.iter().rev())
            .chain(records.iter().rev().flatten())
            .filter(|record| apart || !record.apart)
        {
            for entry in &record.entries {
                if let Effect::RoomJob { job, state, .. } = &entry.effect {
                    states.entry(job.clone()).or_insert_with(|| state.clone());
                }
            }
        }
        Ok(states)
    }

    /// What [`ConversationStore::records`] reads, from `vault`.
    fn records_in(vault: &Entries<'_>) -> Result<Vec<Option<RunRecord>>, String> {
        let Some(index) = Self::read_index(vault)? else {
            return Ok(Vec::new());
        };
        (index.next - index.kept..index.next)
            .map(|number| {
                let name = Self::record_entry(slot(number, index.slots));
                match vault.fetch(&vault.name(&name)?) {
                    Ok(secret) => {
                        serde_json::from_slice(secret.as_bytes())
                            .map(Some)
                            .map_err(|error| {
                                format!(
                                    "the conversation's {name} is corrupt: {}",
                                    damaged_at(&error)
                                )
                            })
                    }
                    Err(hatchling_vault::Error::NotFound { .. }) => Ok(None),
                    Err(error) => Err(format!("the conversation's {name} can't be read: {error}")),
                }
            })
            .collect()
    }

    /// Marks the conversation tainted (WO-057), if `current` says, with the
    /// store locked, that it's still the chat's: whether it did. A store
    /// with nothing kept yet is given an index that says so.
    ///
    /// # Errors
    ///
    /// Why it can't be marked: the store's failure.
    pub fn taint_if(&self, current: impl FnOnce() -> bool) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !current() {
            return Ok(false);
        }
        let vault = self.vault()?;
        let index = Self::index_or_new(&vault)?;
        if !index.tainted {
            Self::write_index(
                &vault,
                &Index {
                    tainted: true,
                    ..index
                },
            )?;
        }
        Ok(true)
    }

    /// The number the conversation's next exchange will have (#866): every
    /// exchange said before now has a lower one, across new conversations and
    /// an index that's lost.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn next_number(&self) -> Result<u64, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        Self::next_known(&vault)
    }

    /// The skill descriptions the broker holds (WO-069), the oldest first:
    /// none when none was ever kept.
    ///
    /// # Errors
    ///
    /// Why they can't be read.
    pub fn described(&self) -> Result<Vec<String>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::described_in(&self.install()?)
    }

    fn described_in(vault: &Entries<'_>) -> Result<Vec<String>, String> {
        match vault.fetch(&vault.name(DESCRIBED)?) {
            Ok(_) => {}
            Err(hatchling_vault::Error::NotFound { .. }) => return Ok(Vec::new()),
            Err(error) => {
                return Err(format!(
                    "the skill descriptions held can't be read: {error}"
                ));
            }
        }
        Ok(Self::read_side(vault, DESCRIBED)?
            .split(BETWEEN)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Keeps `texts` as the skill descriptions the broker holds (WO-069),
    /// unless they're what's kept already.
    ///
    /// # Errors
    ///
    /// Why they can't be kept: one holds what goes between them, or the
    /// store's failure.
    pub fn describe(&self, texts: &[String]) -> Result<(), String> {
        if texts.iter().any(|text| text.contains(BETWEEN)) {
            return Err(String::from(
                "a skill description holds a control character",
            ));
        }
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.install()?;
        if Self::described_in(&vault)? == texts {
            return Ok(());
        }
        Self::write_side(&vault, DESCRIBED, &texts.join(&BETWEEN.to_string()))
    }

    /// What entry `side` holds, as JSON: none when there's none, and an
    /// error inside when what it holds doesn't open or decode. That error
    /// says where, never what: it may hold the owner's words.
    ///
    /// A read that fails in passing is made once more, and judged by that one
    /// alone: an answer isn't kept, or a run is given nothing, when one can't
    /// be read. Damage is never read again.
    ///
    /// # Errors
    ///
    /// Why it can't be read now: whether there is one can't be told.
    fn read_json<T: DeserializeOwned>(
        vault: &Entries<'_>,
        side: &str,
    ) -> Result<Option<Result<T, String>>, String> {
        let text = match Self::read_twice(vault, side) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(None),
            Err(unread) if unread.may_pass => return Err(unread.why),
            Err(unread) => return Ok(Some(Err(unread.why))),
        };
        Ok(Some(serde_json::from_str(&text).map_err(|error| {
            format!(
                "the conversation's {side} is corrupt: {}",
                damaged_at(&error)
            )
        })))
    }

    /// [`ConversationStore::read_json`], what doesn't decode an error.
    fn read_whole<T: DeserializeOwned>(
        vault: &Entries<'_>,
        side: &str,
    ) -> Result<Option<T>, String> {
        Self::read_json(vault, side)?.transpose()
    }

    /// Keeps `value` in entry `side`, as JSON.
    fn write_json(vault: &Entries<'_>, side: &str, value: &impl Serialize) -> Result<(), String> {
        let text = serde_json::to_string(value)
            .map_err(|error| format!("the conversation's {side} doesn't encode: {error}"))?;
        Self::write_side(vault, side, &text)
    }

    /// Removes entry `side`, each of its parts.
    fn remove_side(vault: &Entries<'_>, side: &str) -> Result<(), String> {
        for part in 0..PARTS {
            Self::remove(vault, &Self::part(side, part))?;
        }
        Ok(())
    }

    /// Notes `note`, of the chat run starting now (WO-044), in place of
    /// another run's: the chat answers one message at a time. What its
    /// session noted already, as it started, is kept.
    /// With the store locked, `left` says whether the owner has already left
    /// the conversation its message was sent in: what it does isn't the new
    /// one's.
    ///
    /// # Errors
    ///
    /// Why it can't be kept.
    pub fn begin_in_flight(&self, note: &Note, left: impl FnOnce() -> bool) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_open(&note.run);
        at_work::begins(&self.run_slot(), &note.run);
        self.begin_noted(note, left)
            .inspect_err(|_| at_work::untold(&self.run_slot(), &note.run))
    }

    /// [`Self::begin_in_flight`], the store locked.
    fn begin_noted(&self, note: &Note, left: impl FnOnce() -> bool) -> Result<(), String> {
        let vault = self.vault()?;
        let mut note = note.clone();
        note.moved |= left();
        // One that can't be read now isn't written over: it may be this run's.
        if let Some(Ok(noted)) = Self::read_json::<Note>(&vault, IN_FLIGHT)? {
            if noted.run == note.run {
                let apart = note.record.apart || noted.record.apart;
                note.record = noted.record;
                note.record.apart = apart;
                note.starting = noted.starting;
                note.given = noted.given;
                note.moved |= noted.moved;
            } else {
                tracing::warn!(
                    run = %noted.run,
                    "another chat run's note is replaced: it was never cleared"
                );
            }
        }
        Self::write_json(&vault, IN_FLIGHT, &note)
    }

    /// Changes the note of the chat run `run` as `change` does: its
    /// session's, which may come before the chat's own. Another run's is
    /// replaced, as by [`ConversationStore::begin_in_flight`].
    ///
    /// # Errors
    ///
    /// Why it can't be read or kept.
    pub fn update_in_flight(
        &self,
        run: &str,
        change: impl FnOnce(&mut Note),
    ) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_open(run);
        at_work::heard(&self.run_slot(), run);
        self.update_noted(run, change)
            .inspect_err(|_| at_work::untold(&self.run_slot(), run))
    }

    /// [`Self::update_in_flight`], the store locked.
    fn update_noted(&self, run: &str, change: impl FnOnce(&mut Note)) -> Result<(), String> {
        let vault = self.vault()?;
        let mut note = Self::read_json::<Note>(&vault, IN_FLIGHT)?
            .and_then(Result::ok)
            .filter(|note| note.run == run)
            .unwrap_or_else(|| Note::unplaced(run));
        change(&mut note);
        Self::write_json(&vault, IN_FLIGHT, &note)
    }

    /// Clears the note of the run `run`, which ended with the broker up:
    /// nothing when the note is another run's.
    ///
    /// # Errors
    ///
    /// Why it can't be read or removed.
    pub fn end_in_flight(&self, run: &str) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        at_work::ended(&self.run_slot(), run);
        let vault = self.vault()?;
        // The chat runs one at a time: a note that can't be read is this
        // run's, as far as anyone can tell.
        match Self::read_json::<Note>(&vault, IN_FLIGHT) {
            Ok(Some(Ok(note))) if note.run != run => Ok(()),
            // Another run is at work by now: it may be that one's.
            Err(error) if at_work::of(&self.run_slot()).is_some() => Err(error),
            _ => Self::remove_side(&vault, IN_FLIGHT),
        }
    }

    /// The note of the chat run in flight, if there is one.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn in_flight(&self) -> Result<Option<Note>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::read_whole(&self.vault()?, IN_FLIGHT)
    }

    /// At start: a note an earlier broker left is of a run that never
    /// finished, and is made what it left, Hatchling back at `back_at`,
    /// kept in place of any before it, whose messages are held apart
    /// ([`ConversationStore::unanswered_before`]). Unless the owner had left its
    /// conversation, that conversation is taken to have read from outside
    /// (WO-057): nobody can tell what the run read. What's kept now, if
    /// anything. `made` is given one as it's made, before the note is
    /// removed: not one held from an earlier start.
    ///
    /// # Errors
    ///
    /// Why it can't be read or kept, the note left as it was. One that
    /// doesn't decode is removed, and the error says so.
    pub fn hold_interrupted(
        &self,
        back_at: i64,
        made: impl FnOnce(&Interrupted),
    ) -> Result<Option<Interrupted>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        at_work::starts(&self.run_slot());
        let vault = self.vault()?;
        match Self::read_json::<Note>(&vault, IN_FLIGHT)? {
            // Its exchange was kept, and Hatchling stopped before the note
            // was cleared: it was answered.
            Some(Ok(note)) if Self::runs_of(&Self::index_or_new(&vault)?).contains(&note.run) => {
                Self::remove_side(&vault, IN_FLIGHT)?;
            }
            Some(Ok(note)) => {
                // One that may be this conversation's, though not known to be.
                if !note.moved {
                    Self::taint_kept(&vault)?;
                }
                let interrupted = note.interrupted(back_at);
                Self::hold_the_one_before(&vault, &interrupted.record.run);
                Self::write_json(&vault, INTERRUPTED, &interrupted)?;
                made(&interrupted);
                Self::remove_side(&vault, IN_FLIGHT)?;
                return Ok(Some(interrupted));
            }
            // A run was in flight, and nobody can tell what it read.
            Some(Err(error)) => {
                Self::taint_kept(&vault)?;
                Self::remove_side(&vault, IN_FLIGHT)?;
                return Err(format!("{error}: it was removed"));
            }
            None => {}
        }
        match Self::read_json(&vault, INTERRUPTED)? {
            Some(Err(error)) => {
                Self::remove_side(&vault, INTERRUPTED)?;
                Err(format!("{error}: it was removed"))
            }
            held => Ok(held.and_then(Result::ok)),
        }
    }

    /// Holds the messages of the run that never finished before the run
    /// `now`, whose place it's about to take, after those held already
    /// (#1270). A stop between the two shows them twice. What can't be read
    /// or held is logged and let go: it never keeps `now`'s own from being
    /// held.
    fn hold_the_one_before(vault: &Entries<'_>, now: &str) {
        let before = match Self::read_whole::<Interrupted>(vault, INTERRUPTED) {
            // `now`'s own, made before a stop, isn't one before it.
            Ok(before) => before.filter(|before| before.record.run != now),
            Err(error) => {
                tracing::warn!(%error, "an earlier message never answered can't be read: it isn't shown");
                None
            }
        };
        let Some(before) = before else {
            return;
        };
        let held = Self::read_whole::<Waited>(vault, UNANSWERED).unwrap_or_else(|error| {
            tracing::warn!(%error, "the earlier messages never answered can't be read: they aren't shown");
            None
        });
        let both = held.unwrap_or_default().then(before.unanswered());
        if let Err(error) = Self::write_json(vault, UNANSWERED, &both) {
            tracing::warn!(%error, "an earlier message never answered can't be held: it isn't shown");
        }
    }

    /// The owner's messages that stops before the last left unanswered,
    /// the oldest first, held until the next exchange (#1270).
    ///
    /// # Errors
    ///
    /// Why they can't be read.
    pub fn unanswered_before(&self) -> Result<Option<Waited>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::read_whole(&self.vault()?, UNANSWERED)
    }

    /// Keeps what waits in `hub` to be answered (#1193), in place of what
    /// was kept. Read here, so what's kept last is what waits last.
    /// Whether it was kept: not if what waited before couldn't be held at
    /// start, which is said once then, so the next start finds it still, and
    /// not once the chat is gone (WO-078).
    ///
    /// # Errors
    ///
    /// Why it can't be kept.
    pub fn keep_waiting(&self, hub: &LocalHub) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if WAITING_HELD_FAILED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&self.waits_at())
        {
            return Ok(false);
        }
        if hub.is_closed() {
            return Ok(false);
        }
        let vault = self.vault()?;
        Self::write_json(&vault, WAITING, &Waited::of(&hub.waiting())).map(|()| true)
    }

    /// At start: what an earlier broker kept waiting is held, after what
    /// was held from an earlier start, until the next exchange is kept.
    /// What's held now, if anything. What was held that doesn't decode is
    /// removed and logged: it was shown at the start that held it.
    ///
    /// # Errors
    ///
    /// Why it can't be read or held, what waited left as it was, and
    /// nothing kept in its place this start.
    pub fn hold_waited(&self) -> Result<Option<Waited>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let held = self.hold_waited_now();
        if held.is_err() {
            WAITING_HELD_FAILED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(self.waits_at());
        }
        held
    }

    /// [`ConversationStore::hold_waited`], the store's writers held.
    fn hold_waited_now(&self) -> Result<Option<Waited>, String> {
        let vault = self.vault()?;
        let held = match Self::read_json::<Waited>(&vault, WAITED)? {
            Some(Err(error)) => {
                Self::remove_side(&vault, WAITED)?;
                tracing::warn!(%error, "what waited at an earlier start can't be read: it was removed");
                None
            }
            held => held.and_then(Result::ok),
        };
        let held = match Self::read_json::<Waited>(&vault, WAITING)? {
            Some(Ok(waiting)) => {
                let both = held.unwrap_or_default().then(waiting);
                Self::write_json(&vault, WAITED, &both)?;
                Self::remove_side(&vault, WAITING)?;
                Some(both)
            }
            Some(Err(error)) => {
                Self::remove_side(&vault, WAITING)?;
                tracing::warn!(%error, "what waited when Hatchling stopped can't be read: it was removed");
                held
            }
            None => held,
        };
        Ok(held.filter(|held| held.count() > 0))
    }

    /// What waited its turn when Hatchling stopped, held until the next
    /// exchange.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn waited(&self) -> Result<Option<Waited>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::read_whole(&self.vault()?, WAITED)
    }

    /// Marks the conversation kept as having read from outside (WO-057).
    fn taint_kept(vault: &Entries<'_>) -> Result<(), String> {
        let index = Self::index_or_new(vault)?;
        if index.tainted {
            return Ok(());
        }
        Self::write_index(
            vault,
            &Index {
                tainted: true,
                ..index
            },
        )
    }

    /// What a run that never finished left, kept until the next exchange.
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn interrupted(&self) -> Result<Option<Interrupted>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::read_whole(&self.vault()?, INTERRUPTED)
    }

    /// Spoils the skill descriptions held, as a damaged entry would: they
    /// aren't text. For tests of what can't read them.
    ///
    /// # Errors
    ///
    /// Why they can't be written.
    #[cfg(test)]
    pub fn spoil_described(&self) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        Self::write(&vault, &Self::part(DESCRIBED, 0), vec![0xff, 0xfe])
    }

    /// Whether the conversation kept read from outside (WO-057).
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn tainted(&self) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        Ok(Self::read_index(&vault)?.is_some_and(|index| index.tainted))
    }

    /// Starts a new conversation: every slot is removed, whatever the
    /// index says, and then `start` runs, with the store locked. What the
    /// memory loop hasn't read is set aside for it first (#797), and an
    /// index that didn't read numbers on past what was.
    ///
    /// # Errors
    ///
    /// Why the conversation can't be removed; `start` hasn't run.
    pub fn start_new(&self, start: impl FnOnce()) -> Result<(), String> {
        self.start_new_with(start, said::Before::Stays, &[])
            .map(|_| ())
    }

    /// [`Self::start_new_with`], of the side chat whose messages wait in
    /// `hub` (WO-078): not one that was deleted, of which nothing is kept.
    ///
    /// # Errors
    ///
    /// As [`Self::start_new_with`], and when the chat is gone.
    pub fn start_new_in(
        &self,
        hub: &LocalHub,
        start: impl FnOnce(),
        before: said::Before,
    ) -> Result<said::Gone, String> {
        let there = || !hub.is_closed();
        self.start_over((there, start), Self::forget_unseen, before, &[])
    }

    /// [`Self::start_new`], `before` saying what becomes of what the owner
    /// wrote in the last one (WO-081), and `held` the words held in this one
    /// from its start ([`Self::hold_if`]). What was deleted.
    ///
    /// # Errors
    ///
    /// Why the store can't be cleared, or what they wrote can't be deleted.
    pub fn start_new_with(
        &self,
        start: impl FnOnce(),
        before: said::Before,
        held: &[String],
    ) -> Result<said::Gone, String> {
        self.start_over((|| true, start), Self::forget_unseen, before, held)
    }

    /// The words held in the chat's conversation open now, the oldest first.
    ///
    /// # Errors
    ///
    /// Why they can't be read.
    pub fn held_words(&self) -> Result<Vec<String>, String> {
        Ok(self.held()?.words)
    }

    /// [`Self::held_words`], and whether a run has begun there.
    fn held(&self) -> Result<HeldWords, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self::read_whole(&self.vault()?, HELD_WORDS)?.unwrap_or_default())
    }

    /// Whether a run was given a message of the owner's in the chat's
    /// conversation open now, where words are held ([`Self::begin_held`]).
    ///
    /// # Errors
    ///
    /// Why it can't be read.
    pub fn held_begun(&self) -> Result<bool, String> {
        Ok(self.held()?.begun)
    }

    /// Notes that a run was given a message of the owner's in the chat's open
    /// conversation, if `current` says, with the store locked, that it's
    /// still that one, and words are held there.
    ///
    /// # Errors
    ///
    /// Why it can't be noted.
    pub fn begin_held(&self, current: impl FnOnce() -> bool) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !current() {
            return Ok(());
        }
        let vault = self.vault()?;
        match Self::read_whole::<HeldWords>(&vault, HELD_WORDS)? {
            Some(held) if !held.begun => {
                let begun = true;
                Self::write_json(&vault, HELD_WORDS, &HeldWords { begun, ..held })
            }
            _ => Ok(()),
        }
    }

    /// Holds `words` in the chat's open conversation, if `current` says, with
    /// the store locked, that it's still that one. Whether they weren't held
    /// there already.
    ///
    /// # Errors
    ///
    /// Why they can't be held, which is so of more than an entry's parts
    /// hold.
    pub fn hold_if(&self, current: impl FnOnce() -> bool, words: &str) -> Result<bool, String> {
        self.hold_for(current, words, false)
    }

    /// [`Self::hold_if`], with `by_run` of words a run was given: that one has
    /// begun there is noted with them, in one write.
    ///
    /// # Errors
    ///
    /// Why they can't be held.
    pub(crate) fn hold_for(
        &self,
        current: impl FnOnce() -> bool,
        words: &str,
        by_run: bool,
    ) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !current() {
            return Ok(false);
        }
        let vault = self.vault()?;
        let mut held: HeldWords = Self::read_whole(&vault, HELD_WORDS)?.unwrap_or_default();
        if held.words.iter().any(|kept| kept == words) {
            return Ok(false);
        }
        held.words.push(words.to_owned());
        held.begun |= by_run;
        Self::write_json(&vault, HELD_WORDS, &held)?;
        Ok(true)
    }

    /// Lets go of `words`, held here for a run that wasn't given them after
    /// all. So what's said there goes by nothing of theirs, and the
    /// conversation doesn't count as one that read from outside for it. Logged
    /// when they can't go.
    pub(crate) fn unhold(&self, words: &[String]) {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.unhold_now(words);
    }

    /// [`Self::unhold`], the store locked.
    fn unhold_now(&self, words: &[String]) {
        if words.is_empty() {
            return;
        }
        if let Err(error) = self.without_held(words) {
            tracing::warn!(%error, "words held for a run that wasn't given them stay held until its conversation ends");
        }
    }

    fn without_held(&self, words: &[String]) -> Result<(), String> {
        let vault = self.vault()?;
        let Some(mut held) = Self::read_whole::<HeldWords>(&vault, HELD_WORDS)? else {
            return Ok(());
        };
        held.words.retain(|kept| !words.contains(kept));
        if held.words.is_empty() {
            Self::remove_side(&vault, HELD_WORDS)
        } else {
            Self::write_json(&vault, HELD_WORDS, &held)
        }
    }

    /// [`Self::start_new_with`], if `may` says so with the store locked, before
    /// anything is written; `unseen` says what becomes of what no app was sent
    /// yet.
    ///
    /// The index is what starts it, in one write: until then the last
    /// conversation is still the chat's, and whatever stops this part way,
    /// what the owner wrote is counted where they wrote it. Nothing after
    /// can keep it from starting.
    fn start_over(
        &self,
        (may, start): (impl FnOnce() -> bool, impl FnOnce()),
        unseen: impl FnOnce(&Entries<'_>) -> Result<(), String>,
        before: said::Before,
        held: &[String],
    ) -> Result<said::Gone, String> {
        let stays = before == said::Before::Stays;
        let ahead = self.said().ahead(self.chat(), !stays);
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !may() {
            return Err(String::from("the chat was deleted"));
        }
        let vault = self.vault()?;
        let read = Self::read_index(&vault);
        let unreadable = read.is_err();
        let index = match read {
            Ok(index) => index,
            Err(_) if stays => None,
            // Which conversation it is can't be told, so nor can what they
            // wrote in it.
            Err(error) => return Err(error),
        }
        .map(|index| self.gone_on(&vault, index));
        if let Some(index) = index.as_ref().filter(|_| self.aside && stays) {
            self.set_aside_logged(&vault, index, index.next - index.kept..index.next);
        }
        let last = index.clone().unwrap_or_else(|| Index {
            next: Self::past_those_told(&vault),
            ..Index::default()
        });
        let empty = Index {
            // One that held no exchange has an index like the next one's:
            // that one's first has a number more, so they can be told apart.
            // One whose index doesn't read is told apart by that.
            next: last
                .next
                .saturating_add(u64::from(last.kept == 0 && !unreadable)),
            ..Index::default()
        };
        // Read before any of it goes.
        let deleted = if stays {
            Vec::new()
        } else {
            self.of_the_open(&vault)
        };
        let going = (before, ahead);
        let mut gone = self.another_said(&vault, &last, empty.next, going)?;
        // What its runs did goes before it does: a stop between the two
        // gives the new conversation none of it.
        Self::remove_side(&vault, CARRIED)?;
        Self::moved_on(&vault)?;
        unseen(&vault)?;
        self.let_go_of_answers(&vault, &(0..SLOTS).collect::<Vec<_>>());
        // Should this stop here, the last conversation goes on without what
        // was held in it: as one that read from outside, then.
        let had = Self::read_json::<HeldWords>(&vault, HELD_WORDS)?.is_some();
        if let Some(index) = index.filter(|index| had && !index.tainted) {
            let tainted = true;
            Self::write_index(&vault, &Index { tainted, ..index })?;
        }
        if held.is_empty() {
            Self::remove_side(&vault, HELD_WORDS)?;
        } else {
            let held = HeldWords {
                begun: false,
                words: held.to_vec(),
            };
            Self::write_json(&vault, HELD_WORDS, &held)?;
        }
        if let Err(error) = Self::write_index(&vault, &empty) {
            // The last step of a write can fail with the new index there:
            // then this one has started, whatever that step said.
            if Self::read_index(&vault)?.as_ref() != Some(&empty) {
                return Err(error);
            }
            tracing::warn!(%error, "a new conversation's index is there, but may not outlast a power cut");
        }
        // Said so already, beside the last one: this only tidies.
        let tidied = self.open_beside(&vault, &empty).and_then(|open| {
            let Some(mut open) = open else {
                return Ok(());
            };
            self.drop_deleted(&vault, &mut open)?;
            self.write_open(&vault, &open)
        });
        if let Err(error) = tidied {
            tracing::warn!(%error, "what's noted of the new conversation is as it was written before it began");
        }
        for slot in 0..SLOTS {
            if let Err(error) = Self::clear_slot(&vault, slot) {
                tracing::error!(%error, "words of the last conversation are still in the store: the next new one tries again");
                gone.unread |= !stays;
            }
        }
        self.on_the_stream(|stream| {
            stream.unsay_exchanges(self.chat(), &deleted);
            stream.begins(self.chat());
        });
        start();
        Ok(gone)
    }

    /// A new conversation: what a run that never finished left is the old
    /// one's, and so is what a run still going did. Its note is marked so,
    /// to be shown and given to no run, or removed if it can't be read.
    ///
    /// # Errors
    ///
    /// Why any of it would stay for the new conversation.
    fn moved_on(vault: &Entries<'_>) -> Result<(), String> {
        Self::remove_side(vault, INTERRUPTED)?;
        Self::remove_side(vault, UNANSWERED)?;
        Self::remove_side(vault, WAITED)?;
        match Self::read_json::<Note>(vault, IN_FLIGHT) {
            Ok(None) => Ok(()),
            Ok(Some(Ok(mut note))) => {
                note.moved = true;
                Self::write_json(vault, IN_FLIGHT, &note)
            }
            Ok(Some(Err(error))) | Err(error) => {
                tracing::warn!(%error, "a chat run's note can't be read, to be marked as the old conversation's: it's removed");
                Self::remove_side(vault, IN_FLIGHT)
            }
        }
    }

    /// The conversation kept, or, when it can't be read, a new one: the
    /// store is cleared, and the broker's log says why.
    #[must_use]
    pub fn resume_or_start_new(&self) -> Resumed {
        match self.resume() {
            Ok(kept) => Resumed::Kept(kept),
            Err(reason) => {
                tracing::warn!(%reason, "the conversation kept can't be read: a new one starts");
                // What no app was sent isn't part of it, so it stays.
                let kept = said::Before::Stays;
                if let Err(error) = self.start_over((|| true, || {}), |_| Ok(()), kept, &[]) {
                    tracing::error!(%error, "the conversation kept can't be removed");
                }
                Resumed::Unreadable
            }
        }
    }
}

/// What `store` held when the broker started: the main chat's.
///
/// It's read the first time it's asked, so the chat and the app are given
/// the same. A run that never finished is kept in `config`'s activity log
/// too, when it has one.
#[must_use]
pub fn at_start(store: &ConversationStore<'_>, config: &Config) -> &'static Resumed {
    &main_at_start(store, config).resumed
}

/// [`at_start`], all of it.
#[must_use]
pub fn main_at_start(store: &ConversationStore<'_>, config: &Config) -> &'static AtStart {
    AT_START.get_or_init(|| {
        let at_start = AtStart::read(store, config);
        unseen::read_at_start(store);
        at_start
    })
}

impl AtStart {
    /// Reads what `store`'s chat had kept, and holds what a stop cut short:
    /// once, before the chat or an app takes a message there.
    #[must_use]
    pub fn read(store: &ConversationStore<'_>, config: &Config) -> Self {
        let resumed = store.resume_or_start_new();
        let runs = match &resumed {
            Resumed::Kept(_) => store.runs().unwrap_or_default(),
            Resumed::Unreadable => Vec::new(),
        };
        let back_at = Timestamp::now().as_second();
        let mut stopped_now = false;
        let mut hold_failed = false;
        let interrupted = store
            .hold_interrupted(back_at, |interrupted| {
                stopped_now = true;
                // Activity is told as it's made, before its note goes: a
                // stop between the two tells it again, as the same event.
                crate::subagent_ops::record(
                    crate::run_trail::activity_log(config).as_deref(),
                    &interrupted.activity(),
                    "a run Hatchling stopped",
                );
            })
            .inspect_err(|error| {
                hold_failed = true;
                tracing::warn!(%error, "what a run that never finished left can't be read");
            })
            .ok()
            .flatten();
        if let Some(interrupted) = &interrupted {
            tracing::warn!(
                run = %interrupted.record.run,
                lost = interrupted.lost,
                "a chat run never finished: Hatchling stopped while it answered"
            );
        }
        let unanswered = store
            .unanswered_before()
            .inspect_err(|error| {
                tracing::warn!(%error, "the earlier messages never answered can't be read");
            })
            .ok()
            .flatten();
        // What waited its turn (#1193): before the chat or the app takes a
        // message, so none is kept in its place.
        let waited = store
            .hold_waited()
            .inspect_err(|error| {
                tracing::warn!(%error, "what waited when Hatchling stopped can't be read");
            })
            .ok()
            .flatten();
        if let Some(waited) = &waited {
            tracing::warn!(
                waited = waited.count(),
                "the owner's messages waited their turn as Hatchling stopped: they weren't run"
            );
        }
        let left = match &resumed {
            Resumed::Kept(kept) => {
                let last = interrupted
                    .iter()
                    .flat_map(|last| std::iter::once(&last.said).chain(&last.given));
                let earlier = unanswered.iter().flat_map(|held| &held.said);
                let later = waited.iter().flat_map(|held| &held.said);
                let shown = earlier.chain(last).chain(later);
                let shown: Vec<&str> = shown.map(String::as_str).collect();
                store.unanswered(kept, &shown)
            }
            Resumed::Unreadable => Vec::new(),
        };
        let spoken = store.spoken();
        Self {
            resumed,
            runs,
            interrupted,
            stopped_now,
            hold_failed,
            unanswered,
            waited,
            left,
            spoken,
            fresh: None,
            unseen: unseen::Unseen::default(),
        }
    }

    /// The same, of the side chat of `store`, which shares when `shares`.
    #[must_use]
    pub fn of_side(self, store: &ConversationStore<'_>, shares: bool) -> Self {
        Self {
            fresh: shares.then(|| store.given()),
            unseen: unseen::read(store),
            ..self
        }
    }

    /// Whether the chat goes on with a conversation that read from outside
    /// (WO-057): what `store` keeps, as [`resumes_tainted`] says it.
    #[must_use]
    pub fn tainted(&self, store: Option<&ConversationStore<'_>>) -> bool {
        resumes_tainted_after(store, self.hold_failed)
    }
}

/// Whether the main chat goes on with a conversation that read from outside
/// (WO-057).
///
/// It's what `store` keeps, read once [`at_start`] has. With no store, the
/// conversation starts new; one whose mark can't be read is tainted, so
/// nothing is kept from it without the owner, and so is one whose run
/// that never finished couldn't be held (WO-044).
#[must_use]
pub fn resumes_tainted(store: Option<&ConversationStore<'_>>) -> bool {
    resumes_tainted_after(store, AT_START.get().is_some_and(|at| at.hold_failed))
}

/// [`resumes_tainted`], `hold_failed` saying whether what a run that
/// never finished left couldn't be held at the start.
fn resumes_tainted_after(store: Option<&ConversationStore<'_>>, hold_failed: bool) -> bool {
    store.is_some_and(|store| hold_failed || store.tainted().unwrap_or(true))
}

/// Shows the app what was kept across a restart, on the local chat: what
/// the owner said earlier under a notice, then each exchange as it was
/// under another.
///
/// Nothing when none was. What no app was sent yet comes last, under a
/// notice of its own ([`unseen`]).
pub fn show(bus: &Bus, resumed: &Resumed) {
    show_main(bus, resumed, AT_START.get());
    unseen::show_at_start(bus);
}

/// [`show`], of what the main chat's store held `at` the start, but for what no
/// app was sent yet.
fn show_main(bus: &Bus, resumed: &Resumed, at: Option<&AtStart>) {
    let runs = at.map_or(&[][..], |at| at.runs.as_slice());
    let left = at.map_or(&[][..], |at| at.left.as_slice());
    let on = On {
        spoken: at.map_or(&[][..], |at| at.spoken.as_slice()),
        ..On::from(bus)
    };
    show_with(on, resumed, runs, left, None);
    show_unanswered(
        on,
        at.and_then(|at| at.unanswered.as_ref()),
        at.and_then(|at| at.interrupted.as_ref()),
    );
    show_waited(on, at.and_then(|at| at.waited.as_ref()));
}

/// Shows the app what was kept across a restart of `side`, a side chat, there
/// (WO-078), as [`show`] does the main one's.
pub(crate) fn show_side(bus: &Bus, side: &side::Side) {
    let at = side.start.as_ref();
    let on = On {
        bus,
        chat: &side.id,
        spoken: &at.spoken,
    };
    show_with(on, &at.resumed, &at.runs, &at.left, at.fresh);
    show_unanswered(on, at.unanswered.as_ref(), at.interrupted.as_ref());
    show_waited(on, at.waited.as_ref());
    unseen::show(on, &at.unseen);
}

/// Where what was kept is shown: a chat, on the stream. The main one, unless
/// it's said which.
#[derive(Clone, Copy)]
struct On<'a> {
    bus: &'a Bus,
    chat: &'a str,
    /// The owner's messages there that were said in a call.
    spoken: &'a [said::Message],
}

impl<'a> From<&'a Bus> for On<'a> {
    fn from(bus: &'a Bus) -> Self {
        Self {
            bus,
            chat: crate::api_ops::LOCAL_CHAT,
            spoken: &[],
        }
    }
}

/// Shows the app the owner's messages left unanswered, as they were sent,
/// each under a notice that says so: those of `before`, stops before the
/// last (#1270), then the one the run of `interrupted` never finished
/// answering (WO-044).
fn show_unanswered<'a>(
    on: impl Into<On<'a>>,
    before: Option<&Waited>,
    interrupted: Option<&Interrupted>,
) {
    let on = on.into();
    if let Some(before) = before {
        said_on(on, ChatAuthor::System, &not_answered_before(before), None);
        for said in &before.said {
            said_on(on, ChatAuthor::User, said, None);
        }
    }
    if let Some(interrupted) = interrupted {
        said_on(on, ChatAuthor::System, &not_answered(interrupted), None);
        for said in std::iter::once(&interrupted.said)
            .chain(&interrupted.given)
            .filter(|said| !said.is_empty())
        {
            said_on(on, ChatAuthor::User, said, None);
        }
    }
}

/// Shows the app `waited`, the owner's messages that waited their turn
/// when Hatchling stopped, under a notice that says so (#1193): after the
/// messages runs never finished answering.
fn show_waited<'a>(on: impl Into<On<'a>>, waited: Option<&Waited>) {
    if let Some(waited) = waited {
        let on = on.into();
        said_on(on, ChatAuthor::System, &not_taken(waited), None);
        for said in &waited.said {
            said_on(on, ChatAuthor::User, said, None);
        }
    }
}

/// Shows the app `text`, said by `author` in the chat `on`, with the run that
/// said it if one did: as said in a call, when any of the owner's messages it's
/// made of was.
fn said_on(on: On<'_>, author: ChatAuthor, text: &str, run: Option<&String>) {
    let spoken = author == ChatAuthor::User && on.spoken.iter().any(|message| message.is_in(text));
    match crate::approval::random_hex("msg-") {
        Ok(message_id) => {
            on.bus.push(
                Timestamp::now().to_string(),
                UiEventBody::ChatMessage(ChatMessage {
                    chat_id: on.chat.to_owned(),
                    message_id,
                    author,
                    run: run.filter(|run| !run.is_empty()).cloned(),
                    out_of_steps: false,
                    remembered: None,
                    brings_back: None,
                    spoken,
                    text: text.to_owned(),
                }),
            );
        }
        Err(error) => tracing::warn!(%error, "a kept message can't be shown"),
    }
}

/// [`show`], each exchange's answer said with the run that answered it,
/// as `runs` says them in order: what the chat draws its cards under
/// (WO-043). What's older than what's `fresh` comes first, under a notice
/// that no run is given it (WO-082). Each of those `left` without an answer
/// comes where it stood, under a notice that says so (#1271).
fn show_with<'a>(
    on: impl Into<On<'a>>,
    resumed: &Resumed,
    runs: &[String],
    left: &[unanswered::Place],
    fresh: Option<given::Fresh>,
) {
    let on = on.into();
    let push = |author: ChatAuthor, text: &str, run: Option<&String>| {
        said_on(on, author, text, run);
    };
    let Resumed::Kept(kept) = resumed else {
        push(ChatAuthor::System, UNREADABLE, None);
        return;
    };
    let given = fresh.map_or_else(|| kept.clone(), |fresh| fresh.of(kept.clone()));
    let old = kept.earlier.len() - given.earlier.len();
    let old_whole = kept.exchanges.len() - given.exchanges.len();
    let left_at = |after: usize| {
        let here: Vec<&str> = left
            .iter()
            .filter(|place| place.after == after)
            .map(|place| place.said.as_str())
            .collect();
        match here.len() {
            0 => return,
            1 => push(ChatAuthor::System, NO_ANSWER_KEPT, None),
            _ => push(ChatAuthor::System, NO_ANSWER_KEPT_ALL, None),
        }
        for said in here {
            push(ChatAuthor::User, said, None);
        }
    };
    let earlier = |from: usize, said: &[String]| {
        for (at, said) in (from..).zip(said) {
            left_at(at);
            push(ChatAuthor::User, said, None);
        }
    };
    let whole = |from: usize, exchanges: &[ChatExchange]| {
        for (at, exchange) in (from..).zip(exchanges) {
            left_at(kept.earlier.len() + at);
            push(ChatAuthor::User, &exchange.user, None);
            push(ChatAuthor::Agent, &exchange.assistant, runs.get(at));
        }
    };
    if old + old_whole > 0 {
        push(ChatAuthor::System, NOT_GIVEN, None);
        earlier(0, kept.earlier.get(..old).unwrap_or_default());
        whole(0, kept.exchanges.get(..old_whole).unwrap_or_default());
        push(ChatAuthor::System, AFRESH, None);
    }
    if !given.earlier.is_empty() {
        push(ChatAuthor::System, EARLIER, None);
        earlier(old, &given.earlier);
    }
    if !given.exchanges.is_empty() {
        push(ChatAuthor::System, KEPT, None);
        whole(old_whole, &given.exchanges);
    }
    left_at(kept.earlier.len() + kept.exchanges.len());
}

/// What the owner is told when an answer, with what they wrote before it,
/// couldn't be kept in the conversation (#1265).
pub const UNKEPT_ANSWER: &str = "The last answer, and what you wrote before it, may not have been kept on this computer. The conversation goes on, but they may be missing from it once Hatchling starts again. The disk may be full or failing. What comes next may not be kept either: you're told an hour after your conversation is kept again, unless Hatchling starts again first.";

/// How long the conversation is kept again before the owner is told, in
/// seconds: on a disk that takes a short answer and not a long one, each
/// would be told of otherwise.
const KEPT_AGAIN_SECS: i64 = 3_600;

/// What they're told once it has been kept again for that long.
pub const KEPT_AGAIN: &str = "The conversation is kept on this computer again. What was said while it couldn't be may still be missing from it once Hatchling starts again.";

/// The same, told in another conversation than the one that couldn't be:
/// nothing is missing from this one.
pub const KEPT_AGAIN_ELSEWHERE: &str = "The conversation is kept on this computer again.";

/// How the keeping of the chat's answers goes (#1265).
#[derive(Debug)]
struct Keeping {
    /// Whether the last answer couldn't be kept.
    is_unkept: bool,
    /// The conversation of the last one that couldn't be.
    unkept_in: u64,
    /// When that was last so, in Unix seconds, once the owner was told of it
    /// and until they're told of its end.
    told: Option<i64>,
}

/// The chat's sealed conversation: each exchange kept while its hub's
/// conversation is still the one it was sent in.
#[derive(Debug)]
pub struct SealedConversation<'k> {
    store: ConversationStore<'k>,
    hub: LocalHub,
    /// The hub's count of changes to what waits as it was last kept, plus
    /// one: none kept yet is zero (#1193).
    kept_at: std::sync::atomic::AtomicU64,
    /// The same count as it was when it last couldn't be kept: that's
    /// said once for each change, and tried again every turn.
    unkept_at: std::sync::atomic::AtomicU64,
    /// The conversation whose taint couldn't be kept, plus one: none is
    /// zero. It's kept before any more of that conversation is.
    untainted: std::sync::atomic::AtomicU64,
    /// Whose own messages are kept too, past this conversation (WO-081), as
    /// sent in the chat the store is of, and whose app is told there when an
    /// answer can't be kept (#1265).
    config: Cow<'k, Config>,
    /// Whether the answers are kept, and what the owner knows of it.
    keeping: Mutex<Keeping>,
}

impl<'k> SealedConversation<'k> {
    /// `store`, kept for `hub`'s conversation, with the owner's own messages
    /// as `config` says; its app is told when an answer can't be kept. Both
    /// are of the chat the store is of.
    #[must_use]
    pub fn new(store: ConversationStore<'k>, hub: &LocalHub, config: &'k Config) -> Self {
        let config = if config.scheduler.side_chat == store.side {
            Cow::Borrowed(config)
        } else {
            let mut own = config.clone();
            own.scheduler.side_chat.clone_from(&store.side);
            Cow::Owned(own)
        };
        Self {
            store,
            hub: hub.clone(),
            kept_at: std::sync::atomic::AtomicU64::new(0),
            unkept_at: std::sync::atomic::AtomicU64::new(0),
            untainted: std::sync::atomic::AtomicU64::new(0),
            config,
            keeping: Mutex::new(Keeping {
                is_unkept: false,
                unkept_in: 0,
                told: None,
            }),
        }
    }

    /// Tells the owner `text` in this chat, where what it's about was said.
    /// Whether an app was attached.
    fn tell(&self, text: &str) -> bool {
        crate::held_notice::tell_in(&self.config, self.store.side.as_deref(), text)
    }

    fn keeping(&self) -> std::sync::MutexGuard<'_, Keeping> {
        self.keeping.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The last answer, given in the conversation `sent_in`, couldn't be kept:
    /// the owner is told at the chat's next turn.
    fn unkept(&self, sent_in: u64) {
        let mut keeping = self.keeping();
        keeping.is_unkept = true;
        keeping.unkept_in = sent_in;
    }

    /// Whether the taint of the conversation `sent_in` couldn't be kept yet.
    fn owes_taint(&self, sent_in: u64) -> bool {
        let owed = self.untainted.load(std::sync::atomic::Ordering::SeqCst);
        owed == sent_in.wrapping_add(1)
    }

    /// Whether more of the conversation `sent_in` may be kept: once any
    /// taint it owes is, tried again here. Kept without its mark, it would
    /// come back as one that never read from outside.
    fn may_keep(&self, sent_in: u64) -> bool {
        if self.owes_taint(sent_in) {
            self.taint(sent_in);
        }
        let may = !self.owes_taint(sent_in);
        if !may {
            tracing::warn!("no more of the conversation is kept: its taint can't be");
        }
        may
    }
}

impl Keeps for SealedConversation<'_> {
    fn keep(
        &self,
        sent_in: u64,
        kept: &Conversation,
        run: Option<&str>,
        record: Option<&RunRecord>,
        server: Option<&str>,
    ) {
        let current = || self.hub.conversation() == sent_in;
        let is_unkept = if self.may_keep(sent_in) {
            match self.store.keep_if(current, kept, run, record, server) {
                Ok(true) => false,
                // One the owner left meanwhile isn't kept, and none is lost.
                Ok(false) => return,
                Err(error) => {
                    tracing::warn!(%error, "the conversation can't be kept");
                    true
                }
            }
        } else {
            true
        };
        if is_unkept {
            self.unkept(sent_in);
        } else {
            self.keeping().is_unkept = false;
        }
    }

    fn tell_unkept(&self, now: Timestamp) {
        let now = now.as_second();
        let mut keeping = self.keeping();
        let is_unkept = keeping.is_unkept;
        let again = if keeping.unkept_in == self.hub.conversation() {
            KEPT_AGAIN
        } else {
            KEPT_AGAIN_ELSEWHERE
        };
        // What couldn't be told is tried again at the next turn.
        keeping.told = match keeping.told {
            None if is_unkept => self.tell(UNKEPT_ANSWER).then_some(now),
            Some(_) if is_unkept => Some(now),
            Some(last)
                if crate::held_notice::is_time(Some(last), now, KEPT_AGAIN_SECS)
                    && self.tell(again) =>
            {
                None
            }
            as_it_was => as_it_was,
        };
    }

    fn carried(&self, sent_in: u64, records: &[RunRecord], withheld: bool, ahead: bool) {
        if !self.may_keep(sent_in) {
            return;
        }
        let current = || self.hub.conversation() == sent_in;
        if let Err(error) = self.store.carry_if(current, records, withheld, ahead) {
            tracing::warn!(%error, "the records the next run continues can't be kept");
        }
    }

    fn taint(&self, sent_in: u64) {
        let current = || self.hub.conversation() == sent_in;
        let owed = match self.store.taint_if(current) {
            Ok(_) => 0,
            Err(error) => {
                tracing::warn!(%error, "the conversation's taint can't be kept");
                sent_in.wrapping_add(1)
            }
        };
        self.untainted
            .store(owed, std::sync::atomic::Ordering::SeqCst);
    }

    fn describe(&self, texts: &[String]) -> bool {
        self.store
            .describe(texts)
            .inspect_err(|error| {
                tracing::warn!(%error, "the skill descriptions held can't be kept");
            })
            .is_ok()
    }

    fn began(&self, sent_in: u64, run: &str, said: &str, at: i64, apart: bool) -> bool {
        let left = || self.hub.conversation() != sent_in;
        let mut note = Note::new(run, said, at);
        note.record.apart = apart;
        self.store
            .begin_in_flight(&note, left)
            .inspect_err(|error| tracing::warn!(%error, "a chat run's note can't be kept"))
            .is_ok()
    }

    fn said(&self, sent_in: u64, sent: &crate::said::Sent<'_>) {
        crate::said::keep(&self.config, self.store.keys, &self.hub, sent_in, sent);
    }

    fn kept_waiting(&self) {
        use std::sync::atomic::Ordering;
        let changes = self.hub.changes().wrapping_add(1);
        if self.kept_at.load(Ordering::Relaxed) == changes {
            return;
        }
        match self.store.keep_waiting(&self.hub) {
            Ok(_) => self.kept_at.store(changes, Ordering::Relaxed),
            Err(error) => {
                if self.unkept_at.swap(changes, Ordering::Relaxed) != changes {
                    tracing::warn!(%error, "the messages waiting their turn can't be kept");
                }
            }
        }
    }

    fn ended(&self, run: &str) {
        if let Err(error) = self.store.end_in_flight(run) {
            tracing::warn!(%error, "a chat run's note can't be cleared");
        }
    }

    fn gives(&self) -> given::Gives {
        let side = self.store.side.as_deref();
        if side.is_none() {
            return given::Gives::All;
        }
        if crate::chat_reach::is_separate(&self.config, self.store.keys, side) {
            given::Gives::Apart
        } else {
            given::Gives::Since(self.store.given())
        }
    }

    fn still_asks(&self, tool: Option<ToolUse>) -> bool {
        let now = Timestamp::now().as_second();
        let board = crate::approval_board::board(&self.config);
        if board.still_asks(self.store.side.as_deref(), tool, now) {
            return true;
        }
        // Some of what's asked to be remembered or forgotten waits on the
        // Memory page, which outlasts a restart. Nothing of a separate chat's
        // does, and it isn't told of the rest.
        let on_the_page = match tool {
            None => vec![ReviewKind::Remember, ReviewKind::Forget],
            Some(ToolUse::MemoryPropose) => vec![ReviewKind::Remember],
            Some(ToolUse::MemoryWrite) => vec![ReviewKind::Forget],
            Some(_) => return false,
        };
        if self.gives() == given::Gives::Apart {
            return false;
        }
        crate::review_queue::list(&self.config.scheduler.owners(), self.store.keys).map_or(
            true,
            |items| {
                items.iter().any(|item| {
                    item.state == ReviewState::Waiting && on_the_page.contains(&item.kind)
                })
            },
        )
    }

    fn schedules_said(&self, sent_in: u64) -> Vec<unseen::Said> {
        // Only what was said in the conversation that's open is kept.
        if self.hub.conversation() != sent_in {
            return Vec::new();
        }
        self.store
            .schedules_said()
            .inspect_err(|error| {
                tracing::warn!(%error, "what schedules said can't be read: the chat's run isn't told of it");
            })
            .unwrap_or_default()
    }

    fn note_given(&self, sent_in: u64, apart: bool, user: &str) -> bool {
        if self.store.side.is_none() {
            return true;
        }
        let current = || self.hub.conversation() == sent_in;
        self.store
            .note_given(current, apart, user)
            .inspect_err(|error| {
                tracing::error!(%error, "an exchange of a side chat isn't kept: from where on its runs are given it can't be noted");
                self.unkept(sent_in);
            })
            .is_ok()
    }
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the chat's tests keep a conversation for real"
)]
pub(crate) mod tests {
    use hatchling_core::conversation::{MAX_EARLIER_BYTES, MAX_EXCHANGES, MAX_HISTORY_BYTES};
    use hatchling_core::ui::UiEvent;
    use hatchling_vault::MasterKey;

    use super::*;

    /// A config whose conversation is kept in a scratch directory.
    pub(crate) fn kept(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
        let scratch = crate::api_auth::tests::scratch(&format!("conversation-{name}"));
        let mut config = crate::api_auth::tests::owner_config(None);
        // An app is told by its broker's vault: this one's is its own.
        config.vault.root = scratch.0.join("vault");
        config.scheduler.conversation = scratch.0.join("conversation");
        // Scheduling on, as the memory loop runs only then (#797).
        config.scheduler.root = scratch.0.join("schedules");
        (config, scratch, MasterKey::generate().unwrap())
    }

    /// The keys a broker running with `config` has: its own stores' alone. The
    /// master key, which it doesn't have, would open what it can't.
    pub(crate) fn running(config: &Config, master: &MasterKey) -> hatchling_vault::StoreKeys {
        let stores = crate::vault_ops::broker_stores(config, None);
        let stores: Vec<_> = stores.iter().map(|(of, root)| (*of, &**root)).collect();
        hatchling_vault::StoreKeys::unwrap(master, &stores).unwrap()
    }

    /// [`kept`], with the keys a broker running with that config has.
    pub(crate) fn kept_running(
        name: &str,
    ) -> (
        Config,
        crate::api_auth::tests::Scratch,
        hatchling_vault::StoreKeys,
    ) {
        let (config, scratch, master) = kept(name);
        let keys = running(&config, &master);
        (config, scratch, keys)
    }

    fn exchange(user: &str, assistant: &str) -> ChatExchange {
        ChatExchange {
            user: user.to_owned(),
            assistant: assistant.to_owned(),
        }
    }

    /// Keeps each of `exchanges` as the chat would, after `kept`: the
    /// conversation then.
    fn keep_on(
        store: &ConversationStore<'_>,
        mut kept: Conversation,
        exchanges: &[ChatExchange],
    ) -> Conversation {
        for exchange in exchanges {
            kept.push(exchange.clone(), &Bounds::LEAST);
            assert!(store.keep_if(|| true, &kept, None, None, None).unwrap());
        }
        kept
    }

    /// Keeps each of `exchanges` as the chat would, from the start.
    fn keep_all(store: &ConversationStore<'_>, exchanges: &[ChatExchange]) -> Conversation {
        keep_on(store, Conversation::default(), exchanges)
    }

    /// A conversation of `exchanges` alone.
    fn holding(exchanges: &[ChatExchange]) -> Conversation {
        Conversation {
            earlier: Vec::new(),
            exchanges: exchanges.to_vec(),
        }
    }

    fn said(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_owned()).collect()
    }

    /// The slots holding a side.
    fn held(config: &Config, key: &MasterKey) -> Vec<u64> {
        let vault =
            SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION).unwrap();
        (0..SLOTS)
            .filter(|&slot| {
                ConversationStore::sides(slot)
                    .iter()
                    .any(|side| vault.exists(&side.parse().unwrap()))
            })
            .collect()
    }

    fn plant(config: &Config, key: &MasterKey, name: &str, bytes: &[u8]) {
        let vault =
            SealedVault::open_in(&config.scheduler.conversation, key, Store::CONVERSATION).unwrap();
        vault
            .store(
                &name.parse().unwrap(),
                &Secret::new(bytes.to_vec()).unwrap(),
            )
            .unwrap();
    }

    /// The exchanges the memory loop reads, each with its number, without
    /// their taint.
    pub(super) fn numbered(store: &ConversationStore<'_>) -> Vec<(u64, ChatExchange)> {
        store
            .for_loop()
            .unwrap()
            .into_iter()
            .map(|(number, read)| (number, read.exchange))
            .collect()
    }

    /// WO-058: the memory loop reads each exchange kept with its number,
    /// the oldest first, and the numbers go on across a new conversation,
    /// whose exchanges before are set aside for it (#797). Reading changes
    /// nothing.
    #[test]
    fn the_memory_loop_reads_each_exchange_with_its_number() {
        let (config, _scratch, key) = kept("numbered");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(numbered(&store), Vec::new());
        let first = [exchange("a", "b"), exchange("c", "d")];
        let _ = keep_all(&store, &first);
        let before = held(&config, &key);
        let read = numbered(&store);
        let after = held(&config, &key);
        store.start_new(|| {}).unwrap();
        let fresh = numbered(&store);
        let _ = keep_all(&store, &[exchange("e", "f")]);
        let next = numbered(&store);
        let both = vec![(0, first[0].clone()), (1, first[1].clone())];
        assert_eq!(read, both);
        assert_eq!(after, before, "reading changes nothing");
        assert_eq!(fresh, both, "set aside, unread");
        assert_eq!(held(&config, &key).len(), 1, "the new conversation's one");
        let mut all = both;
        all.push((2, exchange("e", "f")));
        assert_eq!(next, all);
    }

    /// WO-057: the chat's store marks the conversation a run was sent in
    /// only while it's the hub's, and a chat resumes tainted when the store
    /// says so or its mark can't be read.
    #[test]
    fn the_chat_marks_its_conversation_and_resumes_as_it_was() {
        let (config, _scratch, key) = kept("sealed-taint");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&config, &key).unwrap();
        assert!(!resumes_tainted(None), "no store: a new conversation");
        assert!(!resumes_tainted(Some(&store)));
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let open = hub.conversation();
        hub.new_conversation();
        sealed.taint(open);
        assert!(!store.tainted().unwrap(), "the one left isn't marked");
        sealed.taint(hub.conversation());
        assert!(store.tainted().unwrap());
        assert!(resumes_tainted(Some(&store)));
        // A mark that can't be read is tainted.
        ConversationStore::write(&store.vault().unwrap(), INDEX, b"not an index".to_vec()).unwrap();
        assert!(resumes_tainted(Some(&store)));
    }

    /// A run whose message was sent in a conversation the owner has left is
    /// noted as that one's, so a stop gives what it did to no run of the
    /// new one (WO-044).
    #[test]
    fn a_run_of_a_conversation_already_left_is_noted_as_its_own() {
        let (config, _scratch, key) = kept("left-before");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sent_in = hub.conversation();
        let keeps =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let moved = || store.in_flight().unwrap().map(|note| note.moved);
        assert!(keeps.began(sent_in, &run(1), "in it", 5, false));
        assert_eq!(moved(), Some(false));
        hub.new_conversation();
        assert!(keeps.began(sent_in, &run(2), "sent before it", 6, false));
        assert_eq!(moved(), Some(true));
        assert!(keeps.began(hub.conversation(), &run(3), "in the new one", 7, false));
        assert_eq!(moved(), Some(false));
    }

    /// The note of a run kept apart says so from the start (WO-082), whether
    /// its session noted what it did before or not, and as either says.
    #[test]
    fn the_note_of_a_run_kept_apart_says_so_from_its_start() {
        let (config, _scratch, key) = kept("apart-from-the-start");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let keeps =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let begins = |n: u64, session: Option<bool>, apart: bool| {
            if let Some(apart) = session {
                let notes = |note: &mut Note| note.record.apart = apart;
                store.update_in_flight(&run(n), notes).unwrap();
            }
            assert!(keeps.began(hub.conversation(), &run(n), "q", 5, apart));
            store.in_flight().unwrap().unwrap().record.apart
        };
        assert!(!begins(1, None, false) && begins(2, None, true));
        assert!(begins(3, Some(false), true) && begins(4, Some(true), false));
        assert!(!begins(5, Some(false), false));
    }

    /// WO-057: a taint that can't be kept is kept before any more of the
    /// conversation is, so a restart never takes it for one that read
    /// nothing from outside.
    #[test]
    fn nothing_more_is_kept_until_a_taint_that_failed_is() {
        let (config, scratch, key) = kept("taint-owed");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sent_in = hub.conversation();
        let keeps =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let one = holding(&[exchange("q0", "a0")]);
        keeps.keep(sent_in, &one, None, None, None);
        assert_eq!(store.resume().unwrap(), one);
        // A file stands where the store was: nothing can be written.
        let at = &config.scheduler.conversation;
        let aside = scratch.0.join("aside");
        std::fs::rename(at, &aside).unwrap();
        std::fs::write(at, b"").unwrap();
        keeps.taint(sent_in);
        let both = holding(&[exchange("q0", "a0"), exchange("q1", "a1")]);
        let records = [jobs_of(1, &[("j1-1", JobState::Running)])];
        let carry = || keeps.carried(sent_in, &records, false, false);
        for logged in [
            crate::test_log::captured(|| keeps.keep(sent_in, &both, None, None, None)),
            crate::test_log::captured(carry),
        ] {
            assert!(logged.contains("its taint can't be"), "{logged}");
        }
        std::fs::remove_file(at).unwrap();
        std::fs::rename(&aside, at).unwrap();
        assert!(!store.tainted().unwrap(), "it couldn't be kept");
        assert_eq!(store.resume().unwrap(), one, "nor any more of it");
        carry();
        assert!(
            store.tainted().unwrap(),
            "before what the next run continues"
        );
        assert_eq!(store.carried().unwrap().records, records);
        keeps.keep(sent_in, &both, None, None, None);
        assert!(store.tainted().unwrap(), "kept first, once it can be");
        assert_eq!(store.resume().unwrap(), both);
    }

    /// WO-057: whether the conversation read from outside is kept with
    /// it: marked only while it's the chat's, carried by each keep, and
    /// cleared by a new conversation.
    #[test]
    fn the_taint_is_kept_with_the_conversation_and_a_new_one_clears_it() {
        let (config, _scratch, key) = kept("taint");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert!(!store.tainted().unwrap());
        assert!(!store.taint_if(|| false).unwrap());
        assert!(
            !store.tainted().unwrap(),
            "not for a conversation the owner left"
        );
        assert!(store.taint_if(|| true).unwrap());
        assert!(store.tainted().unwrap(), "with nothing kept yet");
        assert!(store.taint_if(|| true).unwrap(), "again, unchanged");
        let kept = keep_all(&store, &[exchange("a", "b"), exchange("c", "d")]);
        assert!(store.tainted().unwrap(), "each keep carries it");
        assert_eq!(store.resume().unwrap(), kept);
        store.start_new(|| {}).unwrap();
        assert!(!store.tainted().unwrap());
        keep_all(&store, &[exchange("e", "f")]);
        assert!(!store.tainted().unwrap(), "the new one is clean");
    }

    /// WO-069: the skill descriptions held are kept as they were, in
    /// parts past one entry, across a new conversation, and none holding
    /// what goes between them.
    #[test]
    fn the_descriptions_held_are_kept_past_a_new_conversation() {
        let (config, _scratch, key) = kept("described");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert!(store.described().unwrap().is_empty(), "none kept yet");
        let held = vec![
            String::from("notes: Use when asked to tidy notes."),
            "x".repeat(hatchling_core::MAX_SECRET_BYTES),
            String::from("trains: Use for timetables."),
        ];
        store.describe(&held).unwrap();
        assert_eq!(store.described().unwrap(), held, "in parts");
        store.describe(&held).unwrap();
        keep_all(&store, &[exchange("a", "b")]);
        store.start_new(|| {}).unwrap();
        assert_eq!(store.described().unwrap(), held, "the install's");
        let fewer = vec![String::from("trains: Use for timetables.")];
        store.describe(&fewer).unwrap();
        assert_eq!(store.described().unwrap(), fewer, "no part left over");
        assert!(store.describe(&[String::from("one\u{1e}two")]).is_err());
        assert_eq!(store.described().unwrap(), fewer);
        // The chat's store says whether they're kept.
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        assert!(Keeps::describe(&sealed, &held));
        assert_eq!(store.described().unwrap(), held);
        assert!(!Keeps::describe(&sealed, &[String::from("one\u{1e}two")]));
        assert_eq!(store.described().unwrap(), held);
    }

    #[test]
    fn there_is_one_slot_more_than_a_conversation_holds() {
        assert_eq!(SLOTS, u64::try_from(Bounds::MOST.exchanges).unwrap() + 1);
        assert_eq!(LEGACY_SLOTS, u64::try_from(MAX_EXCHANGES).unwrap() + 1);
        // Exchanges go round the slots in order.
        assert_eq!(
            [
                slot(0, SLOTS),
                slot(24, SLOTS),
                slot(25, SLOTS),
                slot(30, SLOTS)
            ],
            [0, 24, 0, 5]
        );
        assert_eq!(
            [
                slot(8, LEGACY_SLOTS),
                slot(9, LEGACY_SLOTS),
                slot(13, LEGACY_SLOTS)
            ],
            [8, 0, 4]
        );
        assert_eq!(Index::default().slots, SLOTS);
    }

    /// #595: a side larger than one entry is kept in parts and read back
    /// whole, characters split across them included; kept again shorter,
    /// the parts past it go; a slot is emptied of every part; and one past
    /// every part isn't kept.
    #[test]
    fn a_side_larger_than_an_entry_is_kept_in_parts() {
        let (config, _scratch, key) = kept("parts");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = store.vault().unwrap();
        let entry = hatchling_core::MAX_SECRET_BYTES;
        // An odd byte first, so each "é" (two bytes) is split at a part.
        let long = format!("x{}", "é".repeat(entry));
        ConversationStore::write_side(&vault, "user-3", &long).unwrap();
        assert_eq!(
            ConversationStore::read_side(&vault, "user-3").unwrap(),
            long
        );
        let exists = |name: &str| vault.exists(&name.parse().unwrap());
        assert!(exists("user-3-1") && exists("user-3-2"));
        ConversationStore::write_side(&vault, "user-3", "short").unwrap();
        assert_eq!(
            ConversationStore::read_side(&vault, "user-3").unwrap(),
            "short"
        );
        assert!(!exists("user-3-1") && !exists("user-3-2"));
        ConversationStore::write_side(&vault, "assistant-3", "").unwrap();
        assert_eq!(
            ConversationStore::read_side(&vault, "assistant-3").unwrap(),
            ""
        );
        ConversationStore::write_side(&vault, "user-3", &long).unwrap();
        ConversationStore::clear_slot(&vault, 3).unwrap();
        assert!(!exists("user-3") && !exists("user-3-1") && !exists("user-3-2"));
        let past = "x".repeat(PARTS * entry + 1);
        let reason = ConversationStore::write_side(&vault, "user-4", &past).unwrap_err();
        assert!(reason.contains("larger than a side is kept"), "{reason}");
    }

    /// #595: a conversation at the most any window gives, a side larger
    /// than one entry among it, is kept and resumed as it was.
    #[test]
    fn a_conversation_at_the_most_is_kept_and_resumed() {
        let (config, _scratch, key) = kept("most");
        let store = ConversationStore::of(&config, &key).unwrap();
        let most = Bounds::MOST;
        let big = "b".repeat(hatchling_core::MAX_SECRET_BYTES + 100);
        let mut kept = Conversation::default();
        for n in 0..most.exchanges + 2 {
            let user = if n == most.exchanges {
                big.clone()
            } else {
                format!("q{n}")
            };
            kept.push(exchange(&user, &format!("a{n}")), &most);
            assert!(store.keep_if(|| true, &kept, None, None, None).unwrap());
        }
        assert_eq!(kept.exchanges.len(), most.exchanges);
        assert_eq!(kept.earlier, said(&["q0", "q1"]));
        assert_eq!(store.resume().unwrap(), kept);
    }

    /// #595: a store from before there were more slots is moved as it's
    /// resumed, to slots the old one never used, and goes on from there;
    /// what the old slots held is gone.
    #[test]
    fn a_store_from_before_is_moved_to_its_new_slots() {
        let (config, _scratch, key) = kept("legacy");
        let store = ConversationStore::of(&config, &key).unwrap();
        // Exchanges 4 to 11, in a 9-slot store's slots, and an index
        // that names no slots.
        let old: Vec<_> = (4..12)
            .map(|n| exchange(&format!("q{n}"), &format!("a{n}")))
            .collect();
        for (n, exchange) in (4_u64..).zip(&old) {
            let at = slot(n, LEGACY_SLOTS);
            plant(
                &config,
                &key,
                &format!("user-{at}"),
                exchange.user.as_bytes(),
            );
            plant(
                &config,
                &key,
                &format!("assistant-{at}"),
                exchange.assistant.as_bytes(),
            );
        }
        plant(
            &config,
            &key,
            INDEX,
            br#"{"next":12,"kept":8,"earlier":["q0","q1"]}"#,
        );
        let expected = Conversation {
            earlier: said(&["q0", "q1"]),
            exchanges: old,
        };
        assert_eq!(store.resume().unwrap(), expected);
        let vault = store.vault().unwrap();
        let index = ConversationStore::read_index(&vault).unwrap().unwrap();
        assert_eq!((index.slots, index.next, index.kept), (SLOTS, 17, 8));
        assert_eq!(held(&config, &key), (9..17).collect::<Vec<u64>>());
        assert_eq!(store.resume().unwrap(), expected, "moved once");
        // It goes on, in the new slots.
        let kept = keep_on(&store, expected, &[exchange("q12", "a12")]);
        assert_eq!(store.resume().unwrap(), kept);
        assert_eq!(held(&config, &key), (10..18).collect::<Vec<u64>>());
    }

    /// A move stopped before its index is written leaves the old store as
    /// it was, and is made again; one stopped after leaves the moved one,
    /// whatever the old slots still hold.
    #[test]
    fn a_move_stopped_part_way_leaves_a_whole_conversation() {
        let (config, _scratch, key) = kept("legacy-stop");
        let store = ConversationStore::of(&config, &key).unwrap();
        plant(&config, &key, "user-0", b"q0");
        plant(&config, &key, "assistant-0", b"a0");
        // Before the index: a new slot written, the old index still the
        // store's.
        plant(&config, &key, "user-9", b"half moved");
        plant(&config, &key, INDEX, br#"{"next":1,"kept":1}"#);
        assert_eq!(store.resume().unwrap(), holding(&[exchange("q0", "a0")]));
        assert_eq!(held(&config, &key), [9]);
        // After the index: old slots left, never read.
        plant(&config, &key, "user-0", b"stale");
        plant(&config, &key, "assistant-0", b"stale");
        assert_eq!(store.resume().unwrap(), holding(&[exchange("q0", "a0")]));
        let index = ConversationStore::read_index(&store.vault().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!((index.slots, index.next), (SLOTS, 10));
        // An index naming slots no store has is damage.
        plant(&config, &key, INDEX, br#"{"next":1,"kept":1,"slots":10}"#);
        let reason = store.resume().unwrap_err();
        assert!(reason.contains("slots no store has"), "{reason}");
    }

    /// Each entry is written, read back, and removed as it was: the index,
    /// a side, and a slot's two sides; what isn't one is refused.
    #[test]
    fn the_stores_entries_are_written_read_and_removed() {
        let (config, _scratch, key) = kept("entries");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = store.vault().unwrap();
        assert!(ConversationStore::name("user-3").is_ok());
        assert!(ConversationStore::name("user 3").is_err());
        assert_eq!(ConversationStore::read_index(&vault).unwrap(), None);
        let index = Index {
            next: 12,
            kept: 3,
            slots: SLOTS,
            earlier: said(&["Call me Sam."]),
            runs: Vec::new(),
            servers: vec![String::from("a:443"), String::new(), String::from("a:443")],
            tainted: true,
        };
        ConversationStore::write_index(&vault, &index).unwrap();
        assert_eq!(ConversationStore::read_index(&vault).unwrap(), Some(index));
        ConversationStore::write(&vault, "user-4", b"said".to_vec()).unwrap();
        ConversationStore::write(&vault, "assistant-4", Vec::new()).unwrap();
        assert_eq!(
            ConversationStore::read_side(&vault, "user-4").unwrap(),
            "said"
        );
        assert_eq!(
            ConversationStore::read_side(&vault, "assistant-4").unwrap(),
            ""
        );
        let too_big = vec![b'x'; hatchling_core::MAX_SECRET_BYTES + 1];
        let reason = ConversationStore::write(&vault, "user-5", too_big).unwrap_err();
        assert!(reason.contains("doesn't fit"), "{reason}");
        ConversationStore::write(&vault, "user-5", vec![0xff]).unwrap();
        let reason = ConversationStore::read_side(&vault, "user-5").unwrap_err();
        assert!(reason.contains("isn't text"), "{reason}");
        // A slot is emptied whole, and an empty one is emptied again.
        ConversationStore::clear_slot(&vault, 4).unwrap();
        ConversationStore::clear_slot(&vault, 4).unwrap();
        assert!(ConversationStore::read_side(&vault, "user-4").is_err());
        assert!(ConversationStore::read_side(&vault, "assistant-4").is_err());
        // Slot 5 is left as it was.
        assert_eq!(held(&config, &key), vec![5_u64]);
    }

    /// The store is read once a broker: the chat and the app are given the
    /// same, even after it changes. A run that never finished is held
    /// then, and shown after what was kept (WO-044), and what waited its
    /// turn after it (#1193).
    #[test]
    fn what_was_kept_at_the_start_is_read_once() {
        let (config, _scratch, key) = kept("at-start");
        let store = ConversationStore::of(&config, &key).unwrap();
        let kept = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &kept, Some(&run(9)), None, None)
                .unwrap()
        );
        // One the owner stopped after it (#1271).
        unanswered::tests::says(&config, &key, "", "q0");
        unanswered::tests::says(&config, &key, "", "stopped");
        // One a stop before left, and then the last one's (#1270).
        store.begin_in_flight(&noted(8, "q-1"), || false).unwrap();
        assert!(store.hold_interrupted(40, |_| {}).unwrap().is_some());
        store.begin_in_flight(&noted(10, "q1"), || false).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let _ = hub.inject(hatchling_channel::Message {
            sender: hatchling_channel::SenderId(String::from("api")),
            channel: hatchling_channel::ChannelId::local(),
            text: String::from("q2"),
        });
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        store
            .hold_unseen(&unseen::Said {
                asked: None,
                from_outside: false,
                aside: false,
                at: String::from("2026-12-19T09:00:00Z"),
                notice: false,
                run: None,
                text: String::from("It rained."),
            })
            .unwrap();
        let activity = config.scheduler.activity_log();
        assert!(AT_START.get().is_none(), "no stop has been read yet");
        let first = at_start(&store, &config);
        let start = main_at_start(&store, &config);
        assert!(start.stopped_now, "the stop just read ended that run");
        let interrupted = start.interrupted.as_ref();
        assert_eq!(first, &Resumed::Kept(kept));
        assert_eq!(
            interrupted.map(|interrupted| interrupted.said.as_str()),
            Some("q1")
        );
        // The answer is shown again with the run read with it (WO-043).
        let bus = Bus::starting_at(1);
        show(&bus, first);
        let runs: Vec<Option<String>> = bus
            .after(None)
            .into_iter()
            .filter_map(|event: UiEvent| {
                if let UiEventBody::ChatMessage(chat) = event.body {
                    Some(chat.run)
                } else {
                    None
                }
            })
            .collect();
        let mut shown = vec![None, None, Some(run(9))];
        shown.resize(13, None);
        assert_eq!(runs, shown);
        let said: Vec<String> = chats(&bus).into_iter().map(|(_, text)| text).collect();
        assert_eq!(
            said.get(11..),
            Some([unseen::UNSEEN, "It rained."].map(String::from).as_slice()),
            "what no app was sent comes last (#1354)"
        );
        assert_eq!(
            said.get(3..7),
            Some(
                [NO_ANSWER_KEPT, "stopped", NOT_ANSWERED_BEFORE_ONE, "q-1",]
                    .map(String::from)
                    .as_slice()
            )
        );
        assert_eq!(
            AT_START
                .get()
                .and_then(|at| at.waited.as_ref())
                .map(|waited| waited.said.as_slice()),
            Some([String::from("q2")].as_slice())
        );
        store.start_new(|| {}).unwrap();
        assert!(std::ptr::eq(at_start(&store, &config), first));
        // Activity is told of the run once (WO-044).
        let told: Vec<hatchling_core::ActivityEvent> = std::fs::read_to_string(&activity)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(told, [interrupted.unwrap().activity()]);
    }

    /// A run that never finished is given to `made` as it's made, before
    /// its note goes: not when it's held again at a later start, nor for a
    /// note whose exchange was kept (WO-044).
    #[test]
    fn a_run_that_never_finished_is_told_as_its_made() {
        let (config, _scratch, key) = kept("told-as-made");
        let store = ConversationStore::of(&config, &key).unwrap();
        store.begin_in_flight(&noted(10, "q1"), || false).unwrap();
        let mut told = Vec::new();
        let held = store
            .hold_interrupted(50, |interrupted| told.push(interrupted.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(told, std::slice::from_ref(&held));
        let mut again_told = 0_u32;
        let again = store.hold_interrupted(50, |_| again_told += 1).unwrap();
        assert_eq!(again, Some(held));
        // A note whose exchange was kept was answered: nothing is made.
        let kept_run = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &kept_run, Some(&run(11)), None, None)
                .unwrap()
        );
        store.begin_in_flight(&noted(11, "q2"), || false).unwrap();
        store.hold_interrupted(60, |_| again_told += 1).unwrap();
        assert_eq!(again_told, 0, "a held or answered run was told");
    }

    /// No store, nothing kept: a restart starts a new conversation.
    #[test]
    fn without_a_store_the_conversation_stays_in_memory() {
        let config = crate::api_auth::tests::owner_config(None);
        let key = MasterKey::generate().unwrap();
        assert!(ConversationStore::of(&config, &key).is_none());
    }

    /// What's kept comes back as the owner said it and was shown it,
    /// control characters and all.
    #[test]
    fn the_conversation_kept_is_resumed_as_it_was() {
        let (config, _scratch, key) = kept("resume");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(store.resume().unwrap(), Conversation::default());
        // Each control character is six bytes as a run is sent it.
        let wide = "\u{1}".repeat(MAX_HISTORY_BYTES / 12 - 100);
        let exchanges = [
            exchange("Remember the word heron.", "Noted."),
            exchange(&wide, &wide),
            exchange("", "An empty message, answered."),
        ];
        keep_all(&store, &exchanges);
        assert_eq!(store.resume().unwrap(), holding(&exchanges));
        assert_eq!(held(&config, &key), [0, 1, 2]);
        // What the owner said earlier, at its bound in control characters,
        // still fits the index's one entry.
        let earlier = Conversation {
            earlier: vec!["\u{1}".repeat(MAX_EARLIER_BYTES / 6)],
            exchanges: Vec::new(),
        };
        let kept = keep_on(&store, earlier, &[exchange("q", "a")]);
        assert_eq!(kept.earlier.len(), 1);
        assert_eq!(store.resume().unwrap(), kept);
    }

    /// Only what a run is given stays: past the bound, the oldest
    /// exchanges go, their slots are emptied, and what the owner said in
    /// them is kept; one too big to give ends it there.
    #[test]
    fn only_what_a_run_is_given_is_kept() {
        let (config, _scratch, key) = kept("bounds");
        let store = ConversationStore::of(&config, &key).unwrap();
        let many: Vec<_> = (0..12)
            .map(|n| exchange(&format!("q{n}"), &format!("a{n}")))
            .collect();
        let kept = keep_all(&store, &many);
        let resumed = store.resume().unwrap();
        assert_eq!(resumed.exchanges, many.get(4..).unwrap());
        assert_eq!(resumed.earlier, said(&["q0", "q1", "q2", "q3"]));
        assert_eq!(resumed, kept);
        // Exchanges 4 to 11, in slots 4 to 11: slot 12 is next.
        assert_eq!(held(&config, &key), (4..12).collect::<Vec<u64>>());
        let huge = "x".repeat(MAX_HISTORY_BYTES);
        let kept = keep_on(&store, kept, &[exchange("big", &huge)]);
        let resumed = store.resume().unwrap();
        assert!(resumed.exchanges.is_empty());
        assert_eq!(resumed.earlier.last().map(String::as_str), Some("big"));
        assert_eq!(resumed.earlier.len(), 13);
        assert!(held(&config, &key).is_empty());
        // And the conversation goes on from there.
        let first = many.first().unwrap();
        keep_on(&store, kept, std::slice::from_ref(first));
        assert_eq!(
            store.resume().unwrap().exchanges,
            std::slice::from_ref(first)
        );
    }

    /// A keep never claims an exchange the store doesn't hold.
    #[test]
    fn a_keep_claims_no_more_than_the_store_holds() {
        let (config, _scratch, key) = kept("claims");
        let store = ConversationStore::of(&config, &key).unwrap();
        let claimed: Vec<_> = (0..5)
            .map(|n| exchange(&format!("q{n}"), &format!("a{n}")))
            .collect();
        assert!(
            store
                .keep_if(|| true, &holding(&claimed), None, None, None)
                .unwrap()
        );
        assert_eq!(store.resume().unwrap(), holding(&[exchange("q4", "a4")]));
    }

    /// An answer to a message from before a new conversation writes
    /// nothing.
    #[test]
    fn a_keep_for_a_conversation_moved_on_writes_nothing() {
        let (config, _scratch, key) = kept("moved");
        let store = ConversationStore::of(&config, &key).unwrap();
        let kept = keep_all(&store, &[exchange("q0", "a0")]);
        let mut moved = kept.clone();
        moved.push(exchange("q1", "a1"), &Bounds::LEAST);
        assert!(!store.keep_if(|| false, &moved, None, None, None).unwrap());
        assert_eq!(store.resume().unwrap(), kept);
        assert_eq!(held(&config, &key), [0]);
    }

    /// A new conversation removes every slot, one the index doesn't name
    /// too, before it starts.
    #[test]
    fn a_new_conversation_removes_everything_kept() {
        let (config, _scratch, key) = kept("new");
        let store = ConversationStore::of(&config, &key).unwrap();
        let earlier = Conversation {
            earlier: said(&["said before"]),
            exchanges: Vec::new(),
        };
        keep_on(
            &store,
            earlier,
            &[exchange("q0", "a0"), exchange("q1", "a1")],
        );
        plant(&config, &key, "assistant-6", b"left behind");
        let mut started = false;
        store.start_new(|| started = true).unwrap();
        assert!(started);
        assert_eq!(store.resume().unwrap(), Conversation::default());
        // Its numbers go on from the last conversation's, in a new store's
        // slots.
        let index = ConversationStore::read_index(&store.vault().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!((index.next, index.kept, index.slots), (2, 0, SLOTS));
        assert!(held(&config, &key).is_empty());
        keep_all(&store, &[exchange("q2", "a2")]);
        assert_eq!(store.resume().unwrap(), holding(&[exchange("q2", "a2")]));
    }

    /// The sides a keep wrote before the broker stopped, without its
    /// index, never come back.
    #[test]
    fn sides_written_without_their_index_are_never_resumed() {
        let (config, _scratch, key) = kept("crash");
        let store = ConversationStore::of(&config, &key).unwrap();
        keep_all(&store, &[exchange("q0", "a0")]);
        plant(&config, &key, "user-1", b"q1");
        plant(&config, &key, "assistant-1", b"a1");
        assert_eq!(store.resume().unwrap(), holding(&[exchange("q0", "a0")]));
        assert_eq!(held(&config, &key), [0]);
    }

    /// What the chat never writes isn't read as a conversation, and one
    /// that can't be read starts a new one, emptied.
    #[test]
    fn a_conversation_that_cant_be_read_starts_a_new_one() {
        let (config, _scratch, key) = kept("unreadable");
        let store = ConversationStore::of(&config, &key).unwrap();
        let unreadable = |index: &[u8], error: &str| {
            plant(&config, &key, INDEX, index);
            let reason = store.resume().unwrap_err();
            assert!(reason.contains(error), "{reason}");
        };
        unreadable(b"[]", "corrupt");
        unreadable(br#"{"next":9,"kept":1,"more":1}"#, "corrupt");
        unreadable(br#"{"next":0,"kept":0,"earlier":[1]}"#, "corrupt");
        let too_many = serde_json::json!({
            "next": 0,
            "kept": 0,
            "earlier": vec!["x"; Bounds::MOST.earlier + 1],
        });
        unreadable(&serde_json::to_vec(&too_many).unwrap(), "past the bounds");
        unreadable(br#"{"next":9,"kept":9}"#, "more than");
        unreadable(br#"{"next":1,"kept":2}"#, "more than");
        unreadable(br#"{"next":1,"kept":1}"#, "user-0");
        plant(&config, &key, "user-0", &[0xff]);
        unreadable(br#"{"next":1,"kept":1}"#, "isn't text");
        // Past the most a run is given: each side half the most and one
        // byte more, in two parts.
        let entry = hatchling_core::MAX_SECRET_BYTES;
        let rest = "x".repeat(Bounds::MOST.history_bytes / 2 + 1 - entry);
        for side in ["user-0", "assistant-0"] {
            plant(&config, &key, side, "x".repeat(entry).as_bytes());
            plant(&config, &key, &format!("{side}-1"), rest.as_bytes());
        }
        unreadable(br#"{"next":1,"kept":1}"#, "past the most");
        // Sealed under another key, nothing opens.
        keep_all(&store, &[exchange("q0", "a0")]);
        let other = MasterKey::generate().unwrap();
        let reason = ConversationStore::of(&config, &other)
            .unwrap()
            .resume()
            .unwrap_err();
        assert!(reason.contains("can't be"), "{reason}");
        // One that can't be read is emptied, and a new one starts.
        plant(&config, &key, INDEX, b"[]");
        assert_eq!(store.resume_or_start_new(), Resumed::Unreadable);
        assert_eq!(
            store.resume_or_start_new(),
            Resumed::Kept(Conversation::default())
        );
        assert!(held(&config, &key).is_empty());
    }

    /// The chat's keeps follow the local hub's conversation.
    #[test]
    fn the_chat_keeps_only_while_its_conversation_is_the_hubs() {
        let (config, _scratch, key) = kept("hub");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        sealed.keep(0, &holding(&[exchange("q0", "a0")]), None, None, None);
        hub.new_conversation();
        sealed.keep(
            0,
            &holding(&[exchange("q0", "a0"), exchange("q1", "a1")]),
            None,
            None,
            None,
        );
        sealed.keep(
            1,
            &holding(&[exchange("q0", "a0"), exchange("q2", "a2")]),
            None,
            None,
            None,
        );
        assert_eq!(
            ConversationStore::of(&config, &key)
                .unwrap()
                .resume()
                .unwrap(),
            holding(&[exchange("q0", "a0"), exchange("q2", "a2")])
        );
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

    /// A run id of the grammar the broker mints.
    fn run(n: u64) -> String {
        format!("run-{n:024x}")
    }

    /// Each exchange is kept with the run that answered it, in the one
    /// index write that keeps it; the oldest goes with its exchange; one
    /// that names no run, or one that can't be a run's, is kept as none
    /// (WO-043).
    #[test]
    fn each_exchange_is_kept_with_the_run_that_answered_it() {
        let (config, _scratch, key) = kept("runs");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(store.runs().unwrap(), Vec::<String>::new());
        let mut kept = Conversation::default();
        let most = u64::try_from(MAX_EXCHANGES).unwrap();
        for n in 0..=most {
            kept.push(exchange(&format!("q{n}"), &format!("a{n}")), &Bounds::LEAST);
            let named = run(n);
            let said = match n {
                1 => None,
                2 => Some("session-not-a-run"),
                _ => Some(named.as_str()),
            };
            assert!(store.keep_if(|| true, &kept, said, None, None).unwrap());
        }
        let runs = store.runs().unwrap();
        let expected: Vec<String> = (1..=most)
            .map(|n| match n {
                1 | 2 => String::new(),
                _ => run(n),
            })
            .collect();
        assert_eq!(runs, expected);
        assert_eq!(runs.len(), store.resume().unwrap().exchanges.len());
        // A new conversation keeps none.
        store.start_new(|| {}).unwrap();
        assert_eq!(store.runs().unwrap(), Vec::<String>::new());
    }

    /// An index from before runs were kept reads with none for each
    /// exchange; one whose runs aren't its exchanges' is damage.
    #[test]
    fn an_index_without_runs_reads_and_one_with_others_is_damage() {
        let (config, _scratch, key) = kept("runs-old");
        let store = ConversationStore::of(&config, &key).unwrap();
        keep_all(&store, &[exchange("q0", "a0"), exchange("q1", "a1")]);
        let vault = store.vault().unwrap();
        let index = ConversationStore::read_index(&vault).unwrap().unwrap();
        let old = Index {
            runs: Vec::new(),
            ..index.clone()
        };
        ConversationStore::write_index(&vault, &old).unwrap();
        assert_eq!(store.runs().unwrap(), [String::new(), String::new()]);
        for runs in [vec![run(1)], vec![run(1), String::from("cell-1")]] {
            let other = Index {
                runs,
                ..index.clone()
            };
            ConversationStore::write_index(&vault, &other).unwrap();
            assert!(store.runs().is_err());
            assert!(store.resume().is_err());
        }
        // Nor are servers that aren't one to an exchange (#806).
        for (servers, reads) in [(1, false), (2, true), (3, false)] {
            let other = Index {
                servers: vec![String::from("a:443"); servers],
                ..index.clone()
            };
            ConversationStore::write_index(&vault, &other).unwrap();
            assert_eq!(store.resume().is_ok(), reads, "{servers}");
        }
    }

    pub(super) fn noted(n: u64, said: &str) -> Note {
        let mut note = Note::new(&run(n), said, 5);
        note.record.note(
            6,
            Effect::RoomJob {
                job: String::from("j1-1"),
                command: String::from("make"),
                state: JobState::Running,
            },
        );
        note
    }

    /// A chat run's note is kept sealed; what its session noted first is
    /// kept by the chat's note, another run's is replaced, and it's
    /// cleared only by its own run's end (WO-044).
    #[test]
    fn a_runs_note_is_kept_until_its_own_run_ends() {
        let (config, _scratch, key) = kept("in-flight");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(store.in_flight().unwrap(), None);
        // Its session may note a command before the chat's note is kept:
        // the chat's keeps it.
        store
            .update_in_flight(&run(1), |note| note.starting = Some(String::from("make")))
            .unwrap();
        let mut note = Note::new(&run(1), "build it", 5);
        store.begin_in_flight(&note, || false).unwrap();
        note.starting = Some(String::from("make"));
        assert_eq!(store.in_flight().unwrap().as_ref(), Some(&note));
        store
            .update_in_flight(&run(1), |note| note.starting = None)
            .unwrap();
        note.starting = None;
        assert_eq!(store.in_flight().unwrap().as_ref(), Some(&note));
        // Another run's note is replaced, and keeps nothing of it.
        store
            .update_in_flight(&run(2), |note| note.sent_at = 9)
            .unwrap();
        let mut other = Note::unplaced(&run(2));
        other.sent_at = 9;
        assert_eq!(store.in_flight().unwrap().as_ref(), Some(&other));
        store.begin_in_flight(&note, || false).unwrap();
        assert_eq!(store.in_flight().unwrap().as_ref(), Some(&note));
        store.end_in_flight(&run(2)).unwrap();
        assert!(store.in_flight().unwrap().is_some());
        store.end_in_flight(&run(1)).unwrap();
        assert_eq!(store.in_flight().unwrap(), None);
        // Sealed: the owner's words aren't on disk in the clear.
        store
            .begin_in_flight(&Note::new(&run(3), "plainword-said", 5), || false)
            .unwrap();
        for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(
                !bytes.windows(9).any(|window| window == b"plainword"),
                "a note is on disk in the clear"
            );
        }
    }

    /// A note an earlier broker left is held as what its run left, each
    /// command still running lost, the note cleared; it's held through
    /// another start, and let go once an exchange is kept (WO-044, #1191).
    #[test]
    fn a_note_left_is_held_until_an_exchange_is_kept() {
        let (config, _scratch, key) = kept("interrupted");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(store.hold_interrupted(50, |_| {}).unwrap(), None);
        store
            .begin_in_flight(&noted(1, "build it"), || false)
            .unwrap();
        let held = store.hold_interrupted(50, |_| {}).unwrap().unwrap();
        assert_eq!(
            (held.said.as_str(), held.lost, held.back_at),
            ("build it", 1, 50)
        );
        assert_eq!(store.in_flight().unwrap(), None);
        assert_eq!(
            store.hold_interrupted(80, |_| {}).unwrap().as_ref(),
            Some(&held)
        );
        assert_eq!(store.interrupted().unwrap().as_ref(), Some(&held));
        let first = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(2)), None, None)
                .unwrap()
        );
        assert_eq!(store.interrupted().unwrap(), None);
        assert_eq!(store.hold_interrupted(90, |_| {}).unwrap(), None);
    }

    /// What waits its turn is kept sealed, and none kept once none waits;
    /// at start it's held, after what an earlier start held, through
    /// another start, until an exchange is kept (#1193).
    #[test]
    fn what_waits_is_kept_and_held_until_an_exchange_is_kept() {
        let (config, _scratch, key) = kept("waiting");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let inject = |text: &str| {
            let _ = hub.inject(hatchling_channel::Message {
                sender: hatchling_channel::SenderId(String::from("api")),
                channel: hatchling_channel::ChannelId::local(),
                text: text.to_owned(),
            });
        };
        let words =
            |said: &[&str]| -> Vec<String> { said.iter().map(|s| (*s).to_owned()).collect() };
        assert_eq!(store.hold_waited().unwrap(), None);
        inject("plainword-first");
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(
                !bytes.windows(9).any(|window| window == b"plainword"),
                "what waits is on disk in the clear"
            );
        }
        // Taken off the queue to answer, it's still kept until settled.
        assert!(hub.take_in_conversation().is_some());
        inject("second");
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        let held = store.hold_waited().unwrap().unwrap();
        assert_eq!(held.said, words(&["plainword-first", "second"]));
        assert_eq!(store.waited().unwrap().as_ref(), Some(&held));
        // Held through another start, with what waited since after it.
        hub.settle(&words(&["plainword-first"]));
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        let again = store.hold_waited().unwrap().unwrap();
        assert_eq!(again.said, words(&["plainword-first", "second", "second"]));
        assert_eq!(store.hold_waited().unwrap().as_ref(), Some(&again));
        // None waiting keeps none.
        assert!(hub.take_in_conversation().is_some());
        hub.settle(&words(&["second"]));
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        assert_eq!(store.hold_waited().unwrap().as_ref(), Some(&again));
        let first = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(2)), None, None)
                .unwrap()
        );
        assert_eq!(store.waited().unwrap(), None);
        assert_eq!(store.hold_waited().unwrap(), None);
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        assert_eq!(store.hold_waited().unwrap(), None, "none waited");
        // A new conversation lets go of it too.
        inject("third");
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        assert!(store.hold_waited().unwrap().is_some());
        store.start_new(|| {}).unwrap();
        assert_eq!(store.waited().unwrap(), None);
    }

    /// While its store is `away`, nothing can be kept there or read.
    struct Away(std::path::PathBuf);

    impl Away {
        fn of(config: &Config) -> Self {
            let root = config.scheduler.conversation.clone();
            std::fs::rename(&root, root.with_extension("away")).unwrap();
            std::fs::write(&root, b"").unwrap();
            Self(root)
        }

        fn back(self) {
            std::fs::remove_file(&self.0).unwrap();
            std::fs::rename(self.0.with_extension("away"), &self.0).unwrap();
        }
    }

    /// An answer that can't be kept is told of, once however many follow, and
    /// so is one that waits for its conversation's mark (#1265). That it's
    /// kept again is told once it has been for an hour, and a spell after that
    /// is told of by itself.
    #[test]
    fn the_owner_is_told_when_answers_cant_be_kept_and_when_they_are_again() {
        for owes in [false, true] {
            let (config, _scratch, key) = kept(&format!("unkept-told-{owes}"));
            let bus = std::sync::Arc::new(Bus::starting_at(1));
            crate::app_stream::stream(&config).attach(std::sync::Arc::clone(&bus));
            let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
            let store = ConversationStore::of(&config, &key).unwrap();
            let sealed = SealedConversation::new(store, &hub, &config);
            let sent_in = hub.conversation();
            let mut talk = Conversation::default();
            let mut answers = |user: &str, now| {
                talk.push(exchange(user, "Yes."), &Bounds::LEAST);
                sealed.keep(sent_in, &talk, None, None, None);
                sealed.tell_unkept(second(now));
                sealed.tell_unkept(second(now));
            };
            answers("Hello.", 0);
            assert_eq!(system_said(&bus), Vec::<String>::new(), "it was kept");
            let away = Away::of(&config);
            if owes {
                sealed.taint(sent_in);
            }
            answers("The car is a Fiat.", 1);
            answers("The hall is free.", 100);
            assert_eq!(system_said(&bus), [UNKEPT_ANSWER], "{owes}");
            away.back();
            answers("Bye.", 200);
            answers("Hello again.", 100 + KEPT_AGAIN_SECS - 1);
            assert_eq!(system_said(&bus), [UNKEPT_ANSWER], "{owes}: too soon");
            sealed.tell_unkept(second(100 + KEPT_AGAIN_SECS));
            assert_eq!(system_said(&bus), [UNKEPT_ANSWER, KEPT_AGAIN], "{owes}");
            let away = Away::of(&config);
            answers("Once more.", 5_000);
            away.back();
            answers("And again.", 5_000 + KEPT_AGAIN_SECS);
            assert_eq!(
                system_said(&bus),
                [UNKEPT_ANSWER, KEPT_AGAIN, UNKEPT_ANSWER, KEPT_AGAIN],
                "{owes}"
            );
        }
    }

    /// On a disk that takes one answer and not the next, the owner is told
    /// once that answers may not be kept, and never meanwhile that they are:
    /// not until none has failed for an hour (#1265).
    #[test]
    fn a_disk_that_takes_every_other_answer_is_told_of_once() {
        let (config, _scratch, key) = kept("unkept-by-turns");
        let bus = std::sync::Arc::new(Bus::starting_at(1));
        crate::app_stream::stream(&config).attach(std::sync::Arc::clone(&bus));
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&config, &key).unwrap();
        let sealed = SealedConversation::new(store, &hub, &config);
        let talk = holding(&[exchange("Hello.", "Hi.")]);
        let answers = |now| {
            sealed.keep(hub.conversation(), &talk, None, None, None);
            sealed.tell_unkept(second(now));
        };
        answers(0);
        // Two hours of it, one a minute.
        for minute in 0..120 {
            let away = (minute % 2 == 0).then(|| Away::of(&config));
            answers(minute * 60);
            away.into_iter().for_each(Away::back);
        }
        assert_eq!(system_said(&bus).len(), 1);
        answers(118 * 60 + KEPT_AGAIN_SECS);
        assert_eq!(system_said(&bus), [UNKEPT_ANSWER, KEPT_AGAIN]);
        // A clock set back doesn't keep it from being told.
        let away = Away::of(&config);
        answers(50_000);
        away.back();
        answers(100);
        assert_eq!(system_said(&bus).len(), 4);
    }

    /// Told in another conversation, that it's kept again says nothing is
    /// missing from it: only what was said in the one an answer was lost in may
    /// be, and that's the last one there was (#1265).
    #[test]
    fn kept_again_says_whats_missing_only_in_its_own_conversation() {
        let (config, _scratch, key) = kept("unkept-elsewhere");
        let bus = std::sync::Arc::new(Bus::starting_at(1));
        crate::app_stream::stream(&config).attach(std::sync::Arc::clone(&bus));
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&config, &key).unwrap();
        let sealed = SealedConversation::new(store, &hub, &config);
        let talk = holding(&[exchange("Hello.", "Hi.")]);
        let answers = |now| {
            sealed.keep(hub.conversation(), &talk, None, None, None);
            sealed.tell_unkept(second(now));
        };
        answers(0);
        let away = Away::of(&config);
        answers(1);
        away.back();
        hub.new_conversation();
        answers(5_000);
        assert_eq!(system_said(&bus), [UNKEPT_ANSWER, KEPT_AGAIN_ELSEWHERE]);
        // One spell that goes on into the next conversation.
        let away = Away::of(&config);
        answers(10_000);
        hub.new_conversation();
        answers(10_001);
        away.back();
        answers(20_000);
        assert_eq!(
            system_said(&bus).get(2..),
            Some([UNKEPT_ANSWER, KEPT_AGAIN].map(String::from).as_slice())
        );
    }

    /// An answer in a conversation the owner has left is neither kept nor
    /// lost: nothing's told of it, and a spell goes on. With no app open,
    /// what's to be told waits for one, and of what was never told no end is
    /// (#1265).
    #[test]
    fn an_answer_in_a_conversation_left_tells_nothing() {
        let (config, _scratch, key) = kept("unkept-left");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&config, &key).unwrap();
        let sealed = SealedConversation::new(store, &hub, &config);
        let sent_in = hub.conversation();
        let talk = holding(&[exchange("Hello.", "Hi.")]);
        let answers = |sent_in, now| {
            sealed.keep(sent_in, &talk, None, None, None);
            sealed.tell_unkept(second(now));
        };
        answers(sent_in, 0);
        // One nobody could be told of, over before an app was there.
        let away = Away::of(&config);
        answers(sent_in, 0);
        away.back();
        answers(sent_in, 1);
        let bus = std::sync::Arc::new(Bus::starting_at(1));
        let app = std::sync::Arc::clone(&bus);
        let away = Away::of(&config);
        answers(sent_in, 10_000);
        crate::app_stream::stream(&config).attach(app);
        sealed.tell_unkept(second(10_001));
        assert_eq!(system_said(&bus), [UNKEPT_ANSWER], "once there's an app");
        away.back();
        answers(sent_in.wrapping_add(1), 20_000);
        assert_eq!(system_said(&bus), [UNKEPT_ANSWER], "not kept, nor lost");
        answers(sent_in, 30_000);
        assert_eq!(system_said(&bus), [UNKEPT_ANSWER, KEPT_AGAIN]);
        answers(sent_in.wrapping_add(1), 40_000);
        assert_eq!(system_said(&bus).len(), 2);
    }

    fn second(now: i64) -> Timestamp {
        Timestamp::from_second(now).unwrap()
    }

    /// What `bus` was told in the chat, as Hatchling.
    fn system_said(bus: &Bus) -> Vec<String> {
        let mut said = Vec::new();
        for event in bus.after(None) {
            if let UiEventBody::ChatMessage(message) = event.body {
                if message.author == ChatAuthor::System {
                    said.push(message.text);
                }
            }
        }
        said
    }

    /// The chat's sealed conversation keeps what waits in its hub (#1193).
    #[test]
    fn the_sealed_conversation_keeps_what_waits_in_its_hub() {
        let (config, _scratch, key) = kept("waiting-sealed");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let _ = hub.inject(hatchling_channel::Message {
            sender: hatchling_channel::SenderId(String::from("api")),
            channel: hatchling_channel::ChannelId::local(),
            text: String::from("waits"),
        });
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        Keeps::kept_waiting(&sealed);
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said),
            Some(vec![String::from("waits")])
        );
        // Kept again only once it changed.
        Keeps::kept_waiting(&sealed);
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said.len()),
            Some(1)
        );
        let _ = hub.inject(hatchling_channel::Message {
            sender: hatchling_channel::SenderId(String::from("api")),
            channel: hatchling_channel::ChannelId::local(),
            text: String::from("more"),
        });
        Keeps::kept_waiting(&sealed);
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said.len()),
            Some(3)
        );
    }

    /// What waited that can't be read is removed, and said, without its
    /// words: nothing is held.
    #[test]
    fn what_waited_that_cant_be_read_is_removed() {
        let (config, _scratch, key) = kept("waiting-spoiled");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = store.vault().unwrap();
        ConversationStore::write(&vault, WAITING, br#"{"said": "plainword"}"#.to_vec()).unwrap();
        let logged = crate::test_log::captured(|| {
            assert_eq!(store.hold_waited().unwrap(), None);
        });
        assert!(
            logged.contains("can't be read: it was removed") && !logged.contains("plainword"),
            "{logged}"
        );
        assert_eq!(store.hold_waited().unwrap(), None);
        // What was held at an earlier start is still held, though what
        // waited since can't be read.
        ConversationStore::write(&vault, WAITING, br#"{"said": ["held"]}"#.to_vec()).unwrap();
        assert!(store.hold_waited().unwrap().is_some());
        ConversationStore::write(&vault, WAITING, b"{not json".to_vec()).unwrap();
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said),
            Some(vec![String::from("held")])
        );
        ConversationStore::write(&vault, WAITED, br#"{"said": []}"#.to_vec()).unwrap();
        // What was held at an earlier start that can't be read goes, and
        // what waited since is still held.
        ConversationStore::write(&vault, WAITED, b"{not json".to_vec()).unwrap();
        ConversationStore::write(&vault, WAITING, br#"{"said": ["since"]}"#.to_vec()).unwrap();
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said),
            Some(vec![String::from("since")])
        );
        // Either removed, nothing stops what waits from being kept.
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        assert_eq!(store.keep_waiting(&hub), Ok(true));
    }

    /// What waited that couldn't be held at start isn't written over: it's
    /// found still at the next. That's said at start, not at each turn.
    /// What can't be kept otherwise is said once for each change, and
    /// tried again each turn.
    #[test]
    fn what_couldnt_be_held_isnt_written_over() {
        let (config, _scratch, key) = kept("waiting-unheld");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let _ = hub.inject(hatchling_channel::Message {
            sender: hatchling_channel::SenderId(String::from("api")),
            channel: hatchling_channel::ChannelId::local(),
            text: String::from("earlier"),
        });
        assert_eq!(store.keep_waiting(&hub), Ok(true));
        // As a hold that failed leaves it: what waited is still there.
        WAITING_HELD_FAILED
            .lock()
            .unwrap()
            .push(config.scheduler.conversation.clone());
        let empty = LocalHub::new(hatchling_channel::OutputGate::disabled());
        assert_eq!(store.keep_waiting(&empty), Ok(false));
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let logged = crate::test_log::captured(|| {
            for _ in 0..3 {
                Keeps::kept_waiting(&sealed);
            }
        });
        assert!(!logged.contains("can't be kept"), "{logged}");
        WAITING_HELD_FAILED
            .lock()
            .unwrap()
            .retain(|root| *root != config.scheduler.conversation);
        assert_eq!(
            store.hold_waited().unwrap().map(|waited| waited.said),
            Some(vec![String::from("earlier")])
        );
        // A store that can't be opened: said once for each change.
        let mut unopened = config.clone();
        unopened.scheduler.conversation = config.scheduler.conversation.join("not-a-directory");
        std::fs::write(&unopened.scheduler.conversation, b"").unwrap();
        let sealed = SealedConversation::new(
            ConversationStore::of(&unopened, &key).unwrap(),
            &hub,
            &unopened,
        );
        let said = || {
            crate::test_log::captured(|| {
                for _ in 0..3 {
                    Keeps::kept_waiting(&sealed);
                }
            })
            .matches("can't be kept")
            .count()
        };
        assert_eq!(said(), 1);
        assert_eq!(said(), 0, "said once");
        let _ = hub.inject(hatchling_channel::Message {
            sender: hatchling_channel::SenderId(String::from("api")),
            channel: hatchling_channel::ChannelId::local(),
            text: String::from("later"),
        });
        assert_eq!(said(), 1, "and again once it changed");
        // A run's note that can't be kept is said not to be.
        assert!(!Keeps::began(
            &sealed,
            hub.conversation(),
            "run-unnoted",
            "said",
            0,
            false
        ));
        let kept =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        assert!(Keeps::began(
            &kept,
            hub.conversation(),
            "run-noted",
            "said",
            0,
            false
        ));
        // What waited that can't be held at start: what's kept for that
        // store is left as it is, and that's no error later.
        let unopened_store = ConversationStore::of(&unopened, &key).unwrap();
        assert!(unopened_store.hold_waited().is_err());
        assert_eq!(unopened_store.keep_waiting(&hub), Ok(false));
        WAITING_HELD_FAILED
            .lock()
            .unwrap()
            .retain(|root| *root != unopened.scheduler.conversation);
        // A session's further messages are told apart as noted or not.
        let mut noting = crate::in_flight::Noting::new(
            ConversationStore::of(&unopened, &key).unwrap(),
            "run-unnoted",
        );
        assert!(!noting.given(&[String::from("further")]));
        assert!(noting.given(&[]), "nothing to note");
        let mut noting = crate::in_flight::Noting::new(
            ConversationStore::of(&config, &key).unwrap(),
            "run-noted",
        );
        assert!(noting.given(&[String::from("further")]));
    }

    /// What waited is shown under a notice that says so, after the message
    /// a run never finished answering, and how many couldn't be kept.
    #[test]
    fn what_waited_is_shown_under_its_notice() {
        let bus = Bus::starting_at(1);
        let waited = Waited::of(&[String::from("one"), String::from("two")]);
        show_waited(&bus, Some(&waited));
        let said = |author: ChatAuthor, text: &str| (author, text.to_owned());
        assert_eq!(
            chats(&bus),
            [
                said(ChatAuthor::System, NOT_TAKEN),
                said(ChatAuthor::User, "one"),
                said(ChatAuthor::User, "two"),
            ]
        );
        let bus = Bus::starting_at(1);
        show_waited(&bus, None);
        assert!(chats(&bus).is_empty());
        let unkept = |said: &[&str], unkept: u32| {
            not_taken(&Waited {
                said: said.iter().map(|s| (*s).to_owned()).collect(),
                unkept,
            })
        };
        assert_eq!(unkept(&["one"], 0), NOT_TAKEN_ONE);
        assert_eq!(unkept(&["one", "two"], 0), NOT_TAKEN);
        assert_eq!(
            unkept(&["one"], 1),
            format!("{NOT_TAKEN} One more couldn't be kept to show here.")
        );
        assert!(unkept(&["one"], 3).ends_with(" 3 more couldn't be kept to show here."));
    }

    /// A note that can't be read is removed, and said, its conversation
    /// taken to have read from outside: nothing is held.
    #[test]
    fn a_note_that_cant_be_read_is_removed() {
        let (config, _scratch, key) = kept("in-flight-spoiled");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = store.vault().unwrap();
        ConversationStore::write(&vault, IN_FLIGHT, b"{not json".to_vec()).unwrap();
        let error = store.hold_interrupted(50, |_| {}).unwrap_err();
        assert!(error.contains("line 1"), "{error}");
        assert!(
            store.tainted().unwrap(),
            "nobody can tell what its run read"
        );
        assert_eq!(store.in_flight().unwrap(), None);
        assert_eq!(store.interrupted().unwrap(), None);
        // What it left that doesn't decode goes too, its words unsaid.
        ConversationStore::write(&vault, INTERRUPTED, br#"{"said": 7}"#.to_vec()).unwrap();
        ConversationStore::write(
            &vault,
            IN_FLIGHT,
            br#"{"run": "r", "said": "s", "sent_at": "plainword-said"}"#.to_vec(),
        )
        .unwrap();
        let error = store.hold_interrupted(50, |_| {}).unwrap_err();
        assert!(!error.contains("plainword"), "{error}");
        let error = store.hold_interrupted(50, |_| {}).unwrap_err();
        assert!(error.contains("interrupted"), "{error}");
        assert_eq!(store.hold_interrupted(50, |_| {}).unwrap(), None);
    }

    /// The note of the run whose exchange is kept goes once it's kept;
    /// another run's stays (WO-044).
    #[test]
    fn a_kept_exchange_ends_its_runs_note() {
        let (config, _scratch, key) = kept("in-flight-kept");
        let store = ConversationStore::of(&config, &key).unwrap();
        store.begin_in_flight(&noted(1, "q0"), || false).unwrap();
        let first = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(2)), None, None)
                .unwrap()
        );
        assert!(store.in_flight().unwrap().is_some(), "another run's");
        let both = holding(&[exchange("q0", "a0"), exchange("q1", "a1")]);
        assert!(
            store
                .keep_if(|| true, &both, Some(&run(1)), None, None)
                .unwrap()
        );
        assert_eq!(store.in_flight().unwrap(), None);
    }

    /// A note left when Hatchling stopped after its run's exchange was
    /// kept, before the note was cleared, is of a run that was answered:
    /// the start drops it, and nothing is shown or marked.
    #[test]
    fn a_note_of_a_kept_run_is_dropped_at_start() {
        let (config, _scratch, key) = kept("in-flight-answered");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert!(
            store
                .keep_if(
                    || true,
                    &holding(&[exchange("q0", "a0")]),
                    Some(&run(1)),
                    None,
                    None
                )
                .unwrap()
        );
        store.begin_in_flight(&noted(1, "q0"), || false).unwrap();
        assert_eq!(store.hold_interrupted(50, |_| {}).unwrap(), None);
        assert_eq!(store.in_flight().unwrap(), None);
        assert!(!store.tainted().unwrap());
    }

    /// The chat's note keeps what its session noted first: the further
    /// messages it was given, and that the owner left its conversation.
    /// Another run's note, never cleared, is replaced.
    #[test]
    fn a_runs_note_keeps_what_its_session_noted_first() {
        let (config, _scratch, key) = kept("in-flight-merged");
        let store = ConversationStore::of(&config, &key).unwrap();
        store
            .update_in_flight(&run(4), |note| {
                note.give(&[String::from("more")]);
                note.moved = true;
            })
            .unwrap();
        store
            .begin_in_flight(&Note::new(&run(4), "q4", 8), || false)
            .unwrap();
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(
            (note.said.as_str(), note.given.as_slice()),
            ("q4", &[String::from("more")][..])
        );
        assert!(note.moved);
        store
            .begin_in_flight(&Note::new(&run(5), "q5", 9), || false)
            .unwrap();
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!((note.run, note.given.len(), note.moved), (run(5), 0, false));
    }

    /// A run only its session noted, the chat's own note not kept, may have
    /// answered a message from a conversation the owner has left: what it
    /// did is shown, and given to no run, and the conversation there is
    /// taken to have read from outside. Once the chat notes it, it's placed.
    #[test]
    fn a_run_only_its_session_noted_is_given_to_no_run() {
        let (config, _scratch, key) = kept("in-flight-unplaced");
        let store = ConversationStore::of(&config, &key).unwrap();
        let note = |n: u64| {
            store
                .update_in_flight(&run(n), |note| {
                    note.record = jobs_of(n, &[("j1-1", JobState::Running)]);
                })
                .unwrap();
        };
        note(1);
        let held = store.hold_interrupted(50, |_| {}).unwrap().unwrap();
        assert!(held.moved && !held.record.entries.is_empty());
        assert!(store.tainted().unwrap(), "it may have been this one's");
        assert_eq!(store.job_states(false).unwrap().get("j1-1"), None);
        note(2);
        store
            .begin_in_flight(&Note::new(&run(2), "q2", 8), || false)
            .unwrap();
        note(2);
        let held = store.hold_interrupted(60, |_| {}).unwrap().unwrap();
        assert!(!held.moved, "the chat placed it");
    }

    /// A run's note that can't be read goes with its conversation. While
    /// anything a run left can't be removed, no new conversation starts: it
    /// would be given it.
    #[test]
    fn a_new_conversation_waits_until_what_a_run_left_is_gone() {
        let (config, _scratch, key) = kept("in-flight-unmarked");
        let store = ConversationStore::of(&config, &key).unwrap();
        let mut started = 0;
        // The first use of the store makes its directory.
        store.start_new(|| {}).unwrap();
        for entry in [INTERRUPTED, UNANSWERED, WAITED, IN_FLIGHT] {
            // A directory there is neither read nor removed.
            let at = config.scheduler.conversation.join(entry);
            std::fs::create_dir(&at).unwrap();
            assert!(store.start_new(|| started += 1).is_err(), "{entry}");
            std::fs::remove_dir(&at).unwrap();
        }
        assert_eq!(started, 0);
        plant(&config, &key, IN_FLIGHT, b"not a note");
        assert!(store.in_flight().is_err());
        store.start_new(|| started += 1).unwrap();
        assert_eq!((store.in_flight().unwrap(), started), (None, 1));
    }

    /// A conversation goes on as having read from outside when what a run
    /// that never finished left couldn't be held at the start.
    #[test]
    fn a_failed_hold_resumes_tainted() {
        let (config, _scratch, key) = kept("in-flight-hold-failed");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert!(!resumes_tainted_after(Some(&store), false));
        assert!(resumes_tainted_after(Some(&store), true));
        assert!(
            !resumes_tainted_after(None, true),
            "no store: a new conversation"
        );
    }

    pub(in super::super) fn jobs_of(n: u64, jobs: &[(&str, JobState)]) -> RunRecord {
        let mut record = RunRecord::new(&run(n));
        for (job, state) in jobs {
            record.note(
                0,
                Effect::RoomJob {
                    job: (*job).to_owned(),
                    command: String::from("make"),
                    state: state.clone(),
                },
            );
        }
        record
    }

    /// A command is found by its name in the receipt of a run that never
    /// finished, then in each exchange's record from the latest; not in a
    /// receipt whose conversation the owner left, nor once a new
    /// conversation starts (WO-044).
    #[test]
    fn a_command_is_found_in_its_conversations_records() {
        let exited = |code| JobState::Ended {
            exit: Some(code),
            signal: None,
            stopped: None,
        };
        let lost = JobState::Lost {
            why: String::from("the Room closed"),
        };
        let (config, _scratch, key) = kept("job-state");
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(store.job_states(false).unwrap().get("j1-1").cloned(), None);
        let first = holding(&[exchange("q0", "a0")]);
        let earlier = jobs_of(1, &[("j1-1", exited(0)), ("j1-2", lost.clone())]);
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(1)), Some(&earlier), None)
                .unwrap()
        );
        let both = holding(&[exchange("q0", "a0"), exchange("q1", "a1")]);
        let later = jobs_of(2, &[("j1-1", exited(3))]);
        assert!(
            store
                .keep_if(|| true, &both, Some(&run(2)), Some(&later), None)
                .unwrap()
        );
        assert_eq!(
            store.job_states(false).unwrap().get("j1-1").cloned(),
            Some(exited(3))
        );
        assert_eq!(
            store.job_states(false).unwrap().get("j1-2").cloned(),
            Some(lost)
        );
        assert_eq!(store.job_states(false).unwrap().get("j1-3").cloned(), None);
        // A run that never finished: its receipt is read first.
        store.begin_in_flight(&noted(10, "q2"), || false).unwrap();
        assert!(store.hold_interrupted(50, |_| {}).unwrap().is_some());
        assert!(matches!(
            store.job_states(false).unwrap().get("j1-1").cloned(),
            Some(JobState::Lost { .. })
        ));
        store.start_new(|| {}).unwrap();
        assert_eq!(store.job_states(false).unwrap().get("j1-1").cloned(), None);
        // One whose conversation the owner left is given to no run.
        store.begin_in_flight(&noted(11, "q3"), || false).unwrap();
        store
            .update_in_flight(&run(11), |note| note.moved = true)
            .unwrap();
        assert!(store.hold_interrupted(60, |_| {}).unwrap().is_some());
        assert_eq!(store.job_states(false).unwrap().get("j1-1").cloned(), None);
    }

    /// How a run's commands came out while its chat was separate is told to a
    /// run kept apart, and to none that shares (WO-082): of an exchange, of
    /// what the next run continues, and of a run that never finished.
    #[test]
    fn a_command_of_a_run_kept_apart_is_told_to_no_other() {
        let (config, _scratch, key) = kept("job-state-apart");
        let store = ConversationStore::of(&config, &key).unwrap();
        let running = |n: u64, job: &str, apart: bool| {
            let mut record = jobs_of(n, &[(job, JobState::Running)]);
            record.apart = apart;
            record
        };
        let mut said = Vec::new();
        for (n, apart) in [(1, true), (2, false)] {
            said.push(exchange("q", "a"));
            let record = running(n, &format!("j{n}-1"), apart);
            let kept = store.keep_if(|| true, &holding(&said), Some(&run(n)), Some(&record), None);
            assert!(kept.unwrap());
        }
        let carries = [running(3, "j3-1", true), running(4, "j4-1", false)];
        assert!(store.carry_if(|| true, &carries, false, false).unwrap());
        let mut note = Note::new(&run(5), "q", 7);
        note.record = running(5, "j5-1", true);
        store.begin_in_flight(&note, || false).unwrap();
        assert!(store.hold_interrupted(50, |_| {}).unwrap().is_some());
        let told =
            |apart| -> Vec<String> { store.job_states(apart).unwrap().into_keys().collect() };
        assert_eq!(told(false), ["j2-1", "j4-1"]);
        assert_eq!(told(true), ["j1-1", "j2-1", "j3-1", "j4-1", "j5-1"]);
    }

    /// The chat's store keeps a run's note as it starts and clears it as
    /// it ends.
    #[test]
    fn the_chats_store_keeps_a_runs_note() {
        let (config, _scratch, key) = kept("in-flight-sealed");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&config, &key).unwrap();
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        Keeps::began(&sealed, hub.conversation(), &run(3), "q3", 7, false);
        let note = store.in_flight().unwrap().unwrap();
        assert_eq!(
            (note.run, note.said, note.sent_at),
            (run(3), String::from("q3"), 7)
        );
        Keeps::ended(&sealed, &run(3));
        assert_eq!(store.in_flight().unwrap(), None);
    }

    /// A run that never finished leaves its conversation taken to have read
    /// from outside. A new conversation drops what one left, and marks a
    /// run still going as the old one's: shown, and its conversation left
    /// clean (WO-044, WO-057).
    #[test]
    fn a_new_conversation_takes_nothing_from_an_unfinished_run() {
        let (config, _scratch, key) = kept("in-flight-moved");
        let store = ConversationStore::of(&config, &key).unwrap();
        store
            .begin_in_flight(&noted(1, "build it"), || false)
            .unwrap();
        assert!(!store.tainted().unwrap());
        let held = store.hold_interrupted(50, |_| {}).unwrap().unwrap();
        assert!(!held.moved);
        assert!(store.tainted().unwrap(), "nobody can tell what it read");
        store
            .begin_in_flight(&noted(2, "build more"), || false)
            .unwrap();
        store.start_new(|| {}).unwrap();
        assert_eq!(store.interrupted().unwrap(), None);
        assert!(!store.tainted().unwrap());
        let note = store.in_flight().unwrap().unwrap();
        assert!(note.moved);
        // What the old run's session notes after keeps it the old one's.
        store
            .update_in_flight(&run(2), |note| note.starting = Some(String::from("make")))
            .unwrap();
        assert!(store.in_flight().unwrap().unwrap().moved);
        let held = store.hold_interrupted(60, |_| {}).unwrap().unwrap();
        assert!(held.moved);
        assert_eq!(held.said, "build more");
        assert!(
            !store.tainted().unwrap(),
            "the new conversation read nothing"
        );
    }

    /// Stopped again before an answer is kept, what the stop before left
    /// unanswered is held too, in the order it was sent, and shown before
    /// the last. Held through another start, let go with an exchange kept or a new conversation
    /// (#1270).
    #[test]
    fn each_message_stops_left_unanswered_is_held() {
        let (config, _scratch, key) = kept("unanswered");
        let store = ConversationStore::of(&config, &key).unwrap();
        let stopped = |n: u64, said: &str, given: &[&str]| {
            store.begin_in_flight(&noted(n, said), || false).unwrap();
            store
                .update_in_flight(&run(n), |note| {
                    note.give(
                        &given
                            .iter()
                            .map(|text| (*text).to_owned())
                            .collect::<Vec<_>>(),
                    );
                })
                .unwrap();
            store.hold_interrupted(50, |_| {}).unwrap().unwrap()
        };
        let before = || store.unanswered_before().unwrap().map(|held| held.said);
        let words = |said: &[&str]| {
            Some(
                said.iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<String>>(),
            )
        };
        let first = stopped(1, "plainword-one", &["and this"]);
        assert_eq!(before(), None, "one alone is the last");
        assert!(
            store
                .carry_if(|| true, std::slice::from_ref(&first.record), false, false)
                .unwrap()
        );
        let _ = stopped(2, "two", &[]);
        assert_eq!(before(), words(&["plainword-one", "and this"]));
        let third = stopped(3, "three", &[]);
        assert_eq!(before(), words(&["plainword-one", "and this", "two"]));
        assert_eq!(store.interrupted().unwrap().as_ref(), Some(&third));
        for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(!bytes.windows(9).any(|window| window == b"plainword"));
        }
        // A start with nothing new left holds the same.
        let again = store.hold_interrupted(80, |_| {}).unwrap();
        assert_eq!(again.as_ref(), Some(&third));
        assert_eq!(before().map(|said| said.len()), Some(3));
        let bus = Bus::starting_at(1);
        let held = store.unanswered_before().unwrap();
        show_unanswered(&bus, held.as_ref(), again.as_ref());
        let shown: Vec<String> = chats(&bus).into_iter().map(|(_, text)| text).collect();
        assert_eq!(
            shown,
            [
                NOT_ANSWERED_BEFORE,
                "plainword-one",
                "and this",
                "two",
                &not_answered(&third),
                "three",
            ]
        );
        let first_answer = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &first_answer, Some(&run(4)), None, None)
                .unwrap()
        );
        assert_eq!(before(), None, "let go with an exchange kept");
        let _ = stopped(5, "five", &[]);
        assert_eq!(before(), None, "answered since");
        let _ = stopped(6, "six", &[]);
        assert_eq!(before(), words(&["five"]));
        store.start_new(|| {}).unwrap();
        assert_eq!(before(), None, "let go with its conversation");
    }

    /// A command an earlier run that never finished lost is found by its
    /// name once a later one didn't finish either: its record is in what
    /// the next run continues (#1270). What can't be read there hides
    /// nothing else.
    #[test]
    fn a_command_is_found_after_a_second_stop() {
        let (config, _scratch, key) = kept("unanswered-jobs");
        let store = ConversationStore::of(&config, &key).unwrap();
        let stopped = |n: u64, job: &str| {
            let mut note = Note::new(&run(n), "q", 7);
            note.record = jobs_of(n, &[(job, JobState::Running)]);
            store.begin_in_flight(&note, || false).unwrap();
            store.hold_interrupted(50, |_| {}).unwrap().unwrap().record
        };
        let lost = |job: &str| {
            matches!(
                store.job_states(false).unwrap().get(job),
                Some(JobState::Lost { .. })
            )
        };
        let first = stopped(1, "j1-1");
        assert!(store.carry_if(|| true, &[first], false, false).unwrap());
        let _ = stopped(2, "j2-1");
        assert!(lost("j1-1") && lost("j2-1"));
        let vault = store.vault().unwrap();
        ConversationStore::write(&vault, CARRIED, b"{not json".to_vec()).unwrap();
        assert!(lost("j2-1") && !lost("j1-1"));
    }

    /// A stop between an earlier message held and its place taken holds it
    /// again, never not at all; one between that and the note's end isn't
    /// held as its own earlier one. What can't be read, its seal broken or
    /// its words not a receipt's, is logged without its words, and hides
    /// nothing else (#1270).
    #[test]
    fn an_earlier_message_is_held_through_a_stop_and_damage() {
        let (config, _scratch, key) = kept("unanswered-again");
        let store = ConversationStore::of(&config, &key).unwrap();
        let begin = |n: u64, said: &str| {
            store.begin_in_flight(&noted(n, said), || false).unwrap();
        };
        let hold = || store.hold_interrupted(50, |_| {}).unwrap().unwrap().said;
        let before = || store.unanswered_before().unwrap().map(|held| held.said);
        begin(1, "one");
        assert_eq!(hold(), "one");
        // Its note is there still, as a stop before its end leaves it.
        begin(1, "one");
        assert_eq!(hold(), "one");
        assert_eq!(before(), None, "it isn't before itself");
        let vault = store.vault().unwrap();
        // Held, and then a stop before the next took its place.
        let one = store.interrupted().unwrap().unwrap();
        ConversationStore::hold_the_one_before(&vault, &run(2));
        assert_eq!(store.interrupted().unwrap().as_ref(), Some(&one));
        assert_eq!(before(), Some(vec![String::from("one")]));
        begin(2, "two");
        assert_eq!(hold(), "two");
        assert_eq!(before(), Some(vec![String::from("one"); 2]), "twice");
        ConversationStore::write_json(&vault, INTERRUPTED, &one).unwrap();
        let logged = crate::test_log::captured(|| {
            ConversationStore::write(&vault, UNANSWERED, br#"{"said": "plainword"}"#.to_vec())
                .unwrap();
            begin(2, "two");
            assert_eq!(hold(), "two");
        });
        assert!(logged.contains("can't be read"), "{logged}");
        assert!(!logged.contains("plainword"), "{logged}");
        assert_eq!(before(), Some(vec![String::from("one")]));
        let damaged = crate::test_log::captured(|| {
            ConversationStore::write(&vault, INTERRUPTED, br#"{"said": "plainword"}"#.to_vec())
                .unwrap();
            begin(3, "three");
            assert_eq!(hold(), "three");
        });
        assert!(damaged.contains("can't be read"), "{damaged}");
        assert!(!damaged.contains("plainword"), "{damaged}");
        assert_eq!(before(), Some(vec![String::from("one")]));
        // Neither broken seal keeps the last from being held.
        std::fs::write(config.scheduler.conversation.join(UNANSWERED), b"broken").unwrap();
        assert!(matches!(
            ConversationStore::read_json::<Waited>(&vault, UNANSWERED),
            Ok(Some(Err(_)))
        ));
        begin(4, "four");
        assert_eq!(hold(), "four");
        assert_eq!(before(), Some(vec![String::from("three")]));
        std::fs::write(config.scheduler.conversation.join(INTERRUPTED), b"broken").unwrap();
        assert!(matches!(
            ConversationStore::read_json::<Waited>(&vault, INTERRUPTED),
            Ok(Some(Err(_)))
        ));
        begin(5, "five");
        assert_eq!(hold(), "five");
        assert_eq!(before(), Some(vec![String::from("three")]));
        // Nor does an entry that can't be written.
        ConversationStore::remove_side(&vault, UNANSWERED).unwrap();
        let blocked = config.scheduler.conversation.join(UNANSWERED);
        std::fs::create_dir(&blocked).unwrap();
        begin(6, "six");
        assert_eq!(hold(), "six");
        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(before(), None);
    }

    /// One read that fails as a start holds the last message never answered
    /// loses none before it, wherever it fails: they're held, or are at the
    /// next start.
    #[test]
    fn a_read_that_fails_once_loses_no_earlier_message() {
        use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
        let mut nth = 0;
        loop {
            let (config, _scratch, key) = kept(&format!("unanswered-blip-{nth}"));
            let store = ConversationStore::of(&config, &key).unwrap();
            for (n, said) in [(1, "one"), (2, "two"), (3, "three")] {
                store.begin_in_flight(&noted(n, said), || false).unwrap();
                if n < 3 {
                    store.hold_interrupted(50, |_| {}).unwrap();
                }
            }
            fail_nth(Step::Read, nth);
            drop(store.hold_interrupted(50, |_| {}));
            let came = fail_no_more();
            let last = store.hold_interrupted(60, |_| {}).unwrap().unwrap();
            let before = store.unanswered_before().unwrap().unwrap().said;
            assert!(last.said == "three" && before == ["one", "two"], "{nth}");
            if !came {
                break;
            }
            nth += 1;
        }
        assert!(nth >= 6, "{nth} reads");
    }

    /// A read that fails in passing is made once more, and that one tells: an
    /// entry that isn't there is none, never damage, and a damaged one is
    /// damage, never none, whichever part of it. What fails twice can't be told.
    #[test]
    fn a_read_is_judged_by_the_one_after_a_passing_failure() {
        use hatchling_vault::fault::{Step, fail_from, fail_no_more};
        let (config, _scratch, key) = kept("read-again");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = store.vault().unwrap();
        let long = "a".repeat(hatchling_core::MAX_SECRET_BYTES);
        let whole = || ConversationStore::write_json(&vault, WAITED, &long).unwrap();
        let path = |part| {
            let name = ConversationStore::part(WAITED, part);
            config.scheduler.conversation.join(name)
        };
        let read = || match ConversationStore::read_json::<String>(&vault, WAITED) {
            Ok(None) => "none",
            Ok(Some(Ok(text))) if text == long => "it",
            Ok(Some(Ok(_))) => "another",
            Ok(Some(Err(_))) => "damage",
            Err(_) => "can't be told",
        };
        // Of a stranger's key, moved from another name, and not sealed at all.
        let stranger = MasterKey::generate().unwrap();
        let strange = kept("read-again-strange");
        let other = ConversationStore::of(&strange.0, &stranger).unwrap();
        let other = other.vault().unwrap();
        ConversationStore::write_json(&other, WAITED, &long).unwrap();
        let strange = strange.0.scheduler.conversation.join(WAITED);
        for (how, reads, expected) in [
            ("absent", 1, "none"),
            ("whole", 2, "it"),
            ("not sealed", 1, "damage"),
            ("another key's", 1, "damage"),
            ("another name's", 1, "damage"),
            ("second part damaged", 2, "damage"),
        ] {
            whole();
            match how {
                "absent" => ConversationStore::remove_side(&vault, WAITED).unwrap(),
                "not sealed" => std::fs::write(path(0), b"broken").unwrap(),
                "another key's" => drop(std::fs::copy(&strange, path(0)).unwrap()),
                "another name's" => drop(std::fs::copy(path(1), path(0)).unwrap()),
                "second part damaged" => std::fs::write(path(1), b"broken").unwrap(),
                _ => {}
            }
            assert_eq!(read(), expected, "{how}");
            for nth in 0..reads {
                fail_from(Step::Read, nth, 1);
                assert_eq!(read(), expected, "{how}: {nth} fails once");
                assert!(fail_no_more(), "{how}: {nth}");
                fail_from(Step::Read, nth, 2);
                assert_eq!(read(), "can't be told", "{how}: {nth} fails twice");
                assert!(fail_no_more(), "{how}: {nth}");
            }
        }
    }

    /// Damage is judged by the read that found it: nothing is read after, as
    /// one that failed in passing then would call it unknown.
    #[test]
    fn a_read_is_judged_once_when_it_finds_damage() {
        use hatchling_vault::fault::{Step, fail_no_more, fail_nth};
        let (config, _scratch, key) = kept("read-once");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = store.vault().unwrap();
        ConversationStore::write_json(&vault, WAITED, &"a").unwrap();
        let name = ConversationStore::part(WAITED, 0);
        std::fs::write(config.scheduler.conversation.join(name), b"broken").unwrap();
        fail_nth(Step::Read, 1);
        let read = ConversationStore::read_json::<String>(&vault, WAITED);
        assert!(!fail_no_more(), "it's read once");
        assert!(matches!(read, Ok(Some(Err(_)))), "damage");
    }

    /// What the notice above them says: one, more, and how many couldn't
    /// be kept (#1270).
    #[test]
    fn the_notice_of_earlier_messages_counts_those_not_kept() {
        let of = |said: &[&str], unkept: u32| {
            not_answered_before(&Waited {
                said: said.iter().map(|s| (*s).to_owned()).collect(),
                unkept,
            })
        };
        assert_eq!(of(&[], 1), NOT_ANSWERED_BEFORE_UNKEPT);
        assert_eq!(of(&["a"], 0), NOT_ANSWERED_BEFORE_ONE);
        assert_eq!(of(&["a", "b"], 0), NOT_ANSWERED_BEFORE);
        assert!(of(&["a"], 1).ends_with("One more couldn't be kept to show here."));
        assert!(of(&["a"], 2).ends_with("2 more couldn't be kept to show here."));
    }

    /// The message a run never finished answering is shown after what was
    /// kept, under a notice that says so and how many commands it lost.
    #[test]
    fn a_message_never_answered_is_shown_after_what_was_kept() {
        let bus = Bus::starting_at(1);
        let interrupted = noted(1, "build it").interrupted(50);
        let kept = Resumed::Kept(holding(&[exchange("q0", "a0")]));
        show_with(&bus, &kept, &[], &[], None);
        show_unanswered(&bus, None, Some(&interrupted));
        let said = |author: ChatAuthor, text: &str| (author, text.to_owned());
        assert_eq!(
            chats(&bus),
            [
                said(ChatAuthor::System, KEPT),
                said(ChatAuthor::User, "q0"),
                said(ChatAuthor::Agent, "a0"),
                said(ChatAuthor::System, &not_answered(&interrupted)),
                said(ChatAuthor::User, "build it"),
            ]
        );
        let bus = Bus::starting_at(1);
        show_with(&bus, &Resumed::Unreadable, &[], &[], None);
        show_unanswered(&bus, None, Some(&interrupted));
        assert_eq!(chats(&bus).len(), 3);
        let lost = |lost: u32, said: &str, given: &[&str]| {
            not_answered(&Interrupted {
                lost,
                said: said.to_owned(),
                given: given.iter().map(|text| (*text).to_owned()).collect(),
                ..interrupted.clone()
            })
        };
        assert_eq!(lost(0, "q", &[]), NOT_ANSWERED);
        assert!(lost(2, "q", &[]).contains("2 commands"));
        assert!(lost(1, "q", &[]).contains("a command"));
        assert_eq!(lost(0, "", &[]), NOT_ANSWERED_UNKEPT);
        assert_eq!(lost(0, "q", &["more"]), NOT_ANSWERED_ALL);
        // Further messages are shown after it, and an unkept message isn't.
        let bus = Bus::starting_at(1);
        let further = Interrupted {
            said: String::new(),
            given: vec![String::from("and this")],
            ..interrupted.clone()
        };
        show_unanswered(&bus, None, Some(&further));
        assert_eq!(
            chats(&bus),
            [
                said(ChatAuthor::System, &not_answered(&further)),
                said(ChatAuthor::User, "and this"),
            ]
        );
    }

    /// Each answer is shown again with the run that answered it, and what
    /// the owner said with none (WO-043).
    #[test]
    fn each_answer_shown_again_names_its_run() {
        let bus = Bus::starting_at(1);
        show_with(
            &bus,
            &Resumed::Kept(holding(&[exchange("q0", "a0"), exchange("q1", "a1")])),
            &[run(7), String::new()],
            &[],
            None,
        );
        let runs: Vec<(ChatAuthor, Option<String>)> = bus
            .after(None)
            .into_iter()
            .filter_map(|event: UiEvent| {
                if let UiEventBody::ChatMessage(chat) = event.body {
                    Some((chat.author, chat.run))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            runs,
            [
                (ChatAuthor::System, None),
                (ChatAuthor::User, None),
                (ChatAuthor::Agent, Some(run(7))),
                (ChatAuthor::User, None),
                (ChatAuthor::Agent, None),
            ]
        );
    }

    /// The app is shown what the agent is still given, under Hatchling's
    /// notices, or told a new conversation started.
    #[test]
    fn the_app_is_shown_what_was_kept() {
        let bus = Bus::starting_at(1);
        show(&bus, &Resumed::Kept(Conversation::default()));
        assert_eq!(chats(&bus), []);
        show(
            &bus,
            &Resumed::Kept(holding(&[exchange("q0", "a0"), exchange("q1", "a1")])),
        );
        let said = |author, text: &str| (author, text.to_owned());
        assert_eq!(
            chats(&bus),
            [
                said(ChatAuthor::System, KEPT),
                said(ChatAuthor::User, "q0"),
                said(ChatAuthor::Agent, "a0"),
                said(ChatAuthor::User, "q1"),
                said(ChatAuthor::Agent, "a1"),
            ]
        );
        // What the owner said earlier comes first, under its own notice.
        let bus = Bus::starting_at(1);
        let earlier = Conversation {
            earlier: vec![String::from("e0"), String::from("e1")],
            exchanges: vec![exchange("q2", "a2")],
        };
        show(&bus, &Resumed::Kept(earlier.clone()));
        assert_eq!(
            chats(&bus),
            [
                said(ChatAuthor::System, EARLIER),
                said(ChatAuthor::User, "e0"),
                said(ChatAuthor::User, "e1"),
                said(ChatAuthor::System, KEPT),
                said(ChatAuthor::User, "q2"),
                said(ChatAuthor::Agent, "a2"),
            ]
        );
        let bus = Bus::starting_at(1);
        let only_earlier = Conversation {
            exchanges: Vec::new(),
            ..earlier
        };
        show(&bus, &Resumed::Kept(only_earlier));
        assert_eq!(
            chats(&bus),
            [
                said(ChatAuthor::System, EARLIER),
                said(ChatAuthor::User, "e0"),
                said(ChatAuthor::User, "e1"),
            ]
        );
        let bus = Bus::starting_at(1);
        show(&bus, &Resumed::Unreadable);
        assert_eq!(chats(&bus), [said(ChatAuthor::System, UNREADABLE)]);
    }

    /// A record of the run `n`, holding one item named `name`.
    fn record_of(n: u64, name: &str) -> RunRecord {
        let mut record = RunRecord::new(&run(n));
        record.note(
            0,
            Effect::LibraryItem {
                name: name.to_owned(),
                bytes: 1,
            },
        );
        record
    }

    /// Each exchange keeps the record of the run that answered it, sealed:
    /// read back by a store opened again, as after a restart, and never on
    /// disk in the clear (WO-053).
    #[test]
    fn a_runs_record_is_kept_sealed_with_its_exchange() {
        let (config, _scratch, key) = kept("records");
        let store = ConversationStore::of(&config, &key).unwrap();
        let first = holding(&[exchange("q0", "a0")]);
        let one = record_of(1, "first-plainword.md");
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(1)), Some(&one), None)
                .unwrap()
        );
        let both = holding(&[exchange("q0", "a0"), exchange("q1", "a1")]);
        assert!(
            store
                .keep_if(|| true, &both, Some(&run(2)), None, None)
                .unwrap()
        );
        let all = holding(&[
            exchange("q0", "a0"),
            exchange("q1", "a1"),
            exchange("q2", "a2"),
        ]);
        let three = record_of(3, "third-plainword.md");
        assert!(
            store
                .keep_if(|| true, &all, Some(&run(3)), Some(&three), None)
                .unwrap()
        );
        let again = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(again.records().unwrap(), [Some(one), None, Some(three)]);
        // A keep that isn't the conversation's keeps no record either.
        assert!(
            !store
                .keep_if(
                    || false,
                    &all,
                    Some(&run(4)),
                    Some(&record_of(4, "x")),
                    None
                )
                .unwrap()
        );
        assert_eq!(again.records().unwrap().len(), 3);
        for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(
                !bytes.windows(9).any(|window| window == b"plainword"),
                "a record is on disk in the clear"
            );
        }
    }

    /// An exchange kept with no record leaves none in its slot, even one
    /// an earlier keep there left; a new conversation takes them all, and
    /// a record goes with its exchange once the conversation lets it go.
    #[test]
    fn a_slot_never_holds_another_runs_record() {
        let (config, _scratch, key) = kept("records-slot");
        let store = ConversationStore::of(&config, &key).unwrap();
        let vault = Entries::from(
            SealedVault::open_in(&config.scheduler.conversation, &key, Store::CONVERSATION)
                .unwrap(),
        );
        // A record left in slot 0, as a stopped keep would leave it.
        let stale = serde_json::to_vec(&record_of(8, "stale.md")).unwrap();
        ConversationStore::write(&vault, &ConversationStore::record_entry(0), stale).unwrap();
        let first = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(1)), None, None)
                .unwrap()
        );
        assert_eq!(store.records().unwrap(), [None]);
        let has = |slot: u64| vault.exists(&ConversationStore::record_entry(slot).parse().unwrap());
        assert!(!has(0));
        // Kept with one, then gone with New conversation.
        let both = holding(&[exchange("q0", "a0"), exchange("q1", "a1")]);
        assert!(
            store
                .keep_if(
                    || true,
                    &both,
                    Some(&run(2)),
                    Some(&record_of(2, "b.md")),
                    None
                )
                .unwrap()
        );
        assert!(has(1));
        store.start_new(|| {}).unwrap();
        assert!(!has(1));
        assert_eq!(store.records().unwrap(), Vec::<Option<RunRecord>>::new());
        // Past what the conversation holds, the oldest exchange goes, and
        // its record with it.
        let mut exchanges = Vec::new();
        let mut kept_so_far = Conversation::default();
        for n in 0..SLOTS {
            exchanges.push(exchange(&format!("q{n}"), &format!("a{n}")));
            kept_so_far.exchanges.clone_from(&exchanges);
            let record = record_of(n + 10, &format!("item-{n}.md"));
            assert!(
                store
                    .keep_if(
                        || true,
                        &kept_so_far,
                        Some(&run(n + 10)),
                        Some(&record),
                        None
                    )
                    .unwrap()
            );
        }
        let records = store.records().unwrap();
        assert_eq!(
            u64::try_from(records.len()).unwrap(),
            SLOTS - 1,
            "the store holds one fewer than its slots"
        );
        assert_eq!(
            records.first().cloned().flatten().map(|record| record.run),
            Some(run(11))
        );
        assert!(records.iter().all(Option::is_some));
    }

    /// A record that isn't one is an error to read, and never stops the
    /// conversation itself being resumed.
    #[test]
    fn a_corrupt_record_is_an_error_to_read_but_not_to_resume() {
        let (config, _scratch, key) = kept("records-corrupt");
        let store = ConversationStore::of(&config, &key).unwrap();
        let first = holding(&[exchange("q0", "a0")]);
        assert!(
            store
                .keep_if(
                    || true,
                    &first,
                    Some(&run(1)),
                    Some(&record_of(1, "a.md")),
                    None
                )
                .unwrap()
        );
        let vault = Entries::from(
            SealedVault::open_in(&config.scheduler.conversation, &key, Store::CONVERSATION)
                .unwrap(),
        );
        ConversationStore::write(
            &vault,
            &ConversationStore::record_entry(0),
            b"not a record".to_vec(),
        )
        .unwrap();
        let reason = store.records().unwrap_err();
        assert!(reason.contains("record-0 is corrupt"), "{reason}");
        assert_eq!(store.resume().unwrap(), first);
    }

    /// A damaged record's error says which and where, never what it holds:
    /// it may be the owner's words.
    #[test]
    fn a_damaged_records_error_says_nothing_it_holds() {
        use crate::error::marked;
        let (config, _scratch, key) = kept("records-unsaid");
        let store = ConversationStore::of(&config, &key).unwrap();
        let first = holding(&[exchange("q0", "a0")]);
        let record = record_of(1, "a.md");
        assert!(
            store
                .keep_if(|| true, &first, Some(&run(1)), Some(&record), None)
                .unwrap()
        );
        let vault = store.vault().unwrap();
        for entry in [ConversationStore::record_entry(0), String::from(CARRIED)] {
            let spoilt = marked::record().as_bytes().to_vec();
            ConversationStore::write(&vault, &entry, spoilt).unwrap();
        }
        marked::is_unsaid_in(&store.records().unwrap_err(), "record-0 is corrupt");
        let carried = ConversationStore::read_whole::<Carried>(&vault, CARRIED);
        marked::is_unsaid_in(&carried.map(drop).unwrap_err(), "carried is corrupt");
        let index = ConversationStore::index_of(marked::record().as_bytes());
        marked::is_unsaid_in(&index.map(drop).unwrap_err(), "index is corrupt");
    }

    /// The chat's keep keeps the record of the run it's given with the
    /// exchange; one for a conversation no longer the hub's isn't kept.
    #[test]
    fn the_chats_keep_keeps_its_runs_record() {
        let (config, _scratch, key) = kept("records-chat");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let record = record_of(21, "from-the-session.md");
        let first = holding(&[exchange("q0", "a0")]);
        let server = Some("openrouter.ai:443");
        sealed.keep(
            hub.conversation(),
            &first,
            Some(&run(21)),
            Some(&record),
            server,
        );
        let read = sealed.store.for_loop().unwrap();
        let went_to = read.first().map(|(_, read)| read.server.as_str());
        assert_eq!(went_to, server);
        let store = ConversationStore::of(&config, &key).unwrap();
        assert_eq!(store.records().unwrap(), [Some(record)]);
        // Sent in an earlier conversation: not kept.
        let both = holding(&[exchange("q0", "a0"), exchange("q1", "a1")]);
        sealed.keep(
            hub.conversation().wrapping_add(1),
            &both,
            Some(&run(22)),
            Some(&record_of(22, "late.md")),
            None,
        );
        assert_eq!(store.records().unwrap().len(), 1);
    }

    /// WO-053: what the next run continues is kept sealed across a
    /// restart, and goes with New conversation. Ones from before a later
    /// answer, left by a stop between the two writes, are given to no run.
    #[test]
    fn what_the_next_run_continues_is_kept_sealed_until_an_answer_or_a_new_conversation() {
        let (config, _scratch, key) = kept("carried");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sealed =
            SealedConversation::new(ConversationStore::of(&config, &key).unwrap(), &hub, &config);
        let open = hub.conversation();
        let read = || {
            let carried = ConversationStore::of(&config, &key)
                .unwrap()
                .carried()
                .unwrap();
            (carried.records, carried.withheld)
        };
        assert_eq!(read(), (Vec::new(), false), "none at first");
        let chain = [record_of(31, "sent-once.md"), record_of(32, "second.md")];
        sealed.carried(open, &chain, false, false);
        assert_eq!(read(), (chain.to_vec(), false), "a reopened store has it");
        for file in std::fs::read_dir(&config.scheduler.conversation).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            assert!(
                !bytes.windows(9).any(|window| window == b"sent-once"),
                "a record is on disk in the clear"
            );
        }
        // Ahead of its own answer: whether or not Hatchling stopped before
        // that was kept.
        sealed.carried(open, &chain, false, true);
        assert_eq!(read().0.len(), 2);
        let own = holding(&[exchange("q", "this far")]);
        sealed.keep(open, &own, Some(&run(32)), None, None);
        assert_eq!(read().0.len(), 2);
        // An answer kept after it, and Hatchling stopped before the chain
        // was let go: it's from before that answer.
        let first = holding(&[exchange("q0", "a0")]);
        sealed.keep(open, &first, Some(&run(33)), None, None);
        assert_eq!(read(), (Vec::new(), false));
        sealed.carried(open, &chain, false, false);
        assert_eq!(read().0.len(), 2, "kept again after it, it's the newest");
        sealed.carried(open, &[], false, false);
        assert_eq!(read(), (Vec::new(), false), "let go");
        // That the conversation carries none is kept past its answers.
        sealed.carried(open, &[], true, false);
        sealed.keep(open, &first, Some(&run(34)), None, None);
        assert_eq!(read(), (Vec::new(), true));
        let store = ConversationStore::of(&config, &key).unwrap();
        store.start_new(|| {}).unwrap();
        assert_eq!(read(), (Vec::new(), false), "a new conversation is whole");
        sealed.carried(open, &chain, false, false);
        store.start_new(|| hub.new_conversation()).unwrap();
        assert_eq!(read(), (Vec::new(), false), "and carries nothing over");
        // A run that ends after the owner left its conversation.
        sealed.carried(open, &chain, false, false);
        assert_eq!(read(), (Vec::new(), false));
        plant(&config, &key, CARRIED, b"{\"next\": 0}");
        let refused = store.carried().unwrap_err();
        assert!(refused.contains("carried is corrupt"), "{refused}");
    }

    /// #1507: what the agent asked to remember may wait on the Memory page,
    /// which outlasts a restart: it's asked still then.
    #[test]
    fn what_waits_on_the_memory_page_is_asked_still() {
        let (config, _scratch, key) = kept("still-asks");
        let store = ConversationStore::of(&config, &key).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let sealed = SealedConversation::new(store, &hub, &config);
        let asks = |tool| Keeps::still_asks(&sealed, tool);
        let propose = |kind, target| {
            crate::review_queue::propose(
                &config.scheduler,
                &key,
                &crate::review_queue::Proposal {
                    proposed_by: "chat",
                    kind,
                    target,
                    change: "Has a corgi.",
                    why: "",
                    evidence: &[String::from("run:run-1")],
                },
                Timestamp::now(),
            )
            .unwrap();
        };
        let remember = Some(ToolUse::MemoryPropose);
        let forget = Some(ToolUse::MemoryWrite);
        let all = |of: [Option<ToolUse>; 4]| of.map(asks);
        let kinds = [remember, forget, Some(ToolUse::SchedulePropose), None];
        propose(ReviewKind::Guidance, None);
        assert_eq!(all(kinds), [false; 4], "the memory loop's own");
        propose(ReviewKind::Forget, Some("memory:corgi"));
        assert_eq!(all(kinds), [false, true, false, true]);
        propose(ReviewKind::Remember, None);
        assert_eq!(all(kinds), [true, true, false, true]);
        // A chat kept separate, as one the list doesn't name counts, isn't
        // told of the page all chats share.
        let mut side = ConversationStore::of(&config, &key).unwrap();
        side.side = Some(format!("chat-{:064x}", 7));
        let apart = SealedConversation::new(side, &hub, &config);
        assert_eq!(apart.gives(), given::Gives::Apart);
        assert!(!Keeps::still_asks(&apart, forget));
        assert!(!Keeps::still_asks(&apart, None));
        // Decided, none of them waits.
        let items = crate::review_queue::list(&config.scheduler, &key).unwrap();
        for item in items {
            let id = item.item_id;
            crate::review_queue::decide(&config.scheduler, &key, &id, false, Timestamp::now())
                .unwrap();
        }
        assert_eq!(all(kinds), [false; 4]);
    }

    /// #1506, #1494: what schedules said is the open conversation's, of the
    /// chat they said it in.
    #[test]
    fn only_its_own_chats_run_is_told_what_schedules_said() {
        let (config, _scratch, key) = kept("schedules-said");
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let store = ConversationStore::of(&config, &key).unwrap();
        store
            .hold_unseen(&unseen::Said {
                at: Timestamp::now().to_string(),
                notice: false,
                run: None,
                text: String::from("It rained."),
                asked: None,
                from_outside: true,
                aside: false,
            })
            .unwrap();
        let sealed = SealedConversation::new(store, &hub, &config);
        let open = hub.conversation();
        let told = |keeps: &SealedConversation<'_>, sent_in| keeps.schedules_said(sent_in).len();
        assert_eq!(told(&sealed, open), 1);
        assert_eq!(told(&sealed, open + 1), 0, "not the one that's open");
        let mut side = ConversationStore::of(&config, &key).unwrap();
        side.side = Some(format!("chat-{:064x}", 7));
        assert_eq!(told(&SealedConversation::new(side, &hub, &config), open), 0);

        assert_eq!(Some(sealed).schedules_said(open).len(), 1);
    }

    /// Records at their most, as many as are ever carried, are kept in one
    /// entry, so a stop can't leave half of two: the newest whole, and what
    /// the older ones had past it counted.
    #[test]
    fn the_most_that_is_carried_fits_its_entry() {
        use hatchling_core::run_record::{MAX_CARRIED, MAX_RECORD_BYTES};
        let (config, _scratch, key) = kept("carried-most");
        let store = ConversationStore::of(&config, &key).unwrap();
        let full = |n: u64| {
            let mut record = RunRecord::new(&run(n));
            while record.more.is_empty() {
                record.note(
                    0,
                    Effect::LibraryItem {
                        name: "\u{1}".repeat(256),
                        bytes: u64::MAX,
                    },
                );
            }
            record
        };
        let chain: Vec<RunRecord> = (0..MAX_CARRIED)
            .map(|at| full(40 + u64::try_from(at).unwrap()))
            .collect();
        let size = serde_json::to_string(&chain).unwrap().len();
        assert!(size > MAX_CARRIED * (MAX_RECORD_BYTES - 4096), "{size}");
        assert!(size > hatchling_core::MAX_SECRET_BYTES);
        assert!(store.carry_if(|| true, &chain, false, false).unwrap());
        let vault = store.vault().unwrap();
        let second = ConversationStore::part(CARRIED, 1);
        let second = vault.fetch(&ConversationStore::name(&second).unwrap());
        assert!(matches!(
            second,
            Err(hatchling_vault::Error::NotFound { .. })
        ));
        let read = store.carried().unwrap().records;
        let did = |record: &RunRecord| {
            let past: usize = record
                .more
                .values()
                .map(|count| usize::try_from(*count).unwrap())
                .sum();
            record.entries.len() + past
        };
        assert_eq!(read.last(), chain.last(), "the newest whole");
        assert!(read.first().unwrap().entries.len() < chain.first().unwrap().entries.len());
        assert_eq!(
            read.iter().map(did).collect::<Vec<_>>(),
            chain.iter().map(did).collect::<Vec<_>>(),
            "nothing left out uncounted"
        );
    }
}
