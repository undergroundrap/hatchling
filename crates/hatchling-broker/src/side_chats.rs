//! The owner's side chats (WO-078): the list of them, and what the broker
//! holds of each while it runs.
//!
//! - **The main chat isn't in the list.** It's always there, and its entries
//!   are named as they were before there were others.
//! - **A chat is found only through the list,** as the store can't say what
//!   it holds. So the list has a chat before its first entry is written, and
//!   until its last is gone: a stop in between leaves nothing unnamed.
//! - **A chat that's removed is marked first,** and goes once its run has
//!   ended. A stop at any point is finished at the next start.
//! - **A list that can't be read removes nothing.** The main chat works, no
//!   side chat is served, and none is opened, which would write over it, until
//!   the next start. Doctor says so ([`unread_in`]).
//! - **A title is the owner's.** It's in no error and no log line here.

use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_core::ui::{ChatMemory, ChatSchedule};
use hatchling_scheduler::{AskedIn, Creator, Timestamp, memory_said, said_at_all, separate};
use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use super::given::GIVEN;
use super::going::GOING;
use super::numbers::NUMBERS;
use super::open::{NOTED, OPEN};
use super::said::Said;
use super::{
    AtStart, CARRIED, ConversationStore, Entries, HELD_WORDS, IN_FLIGHT, INDEX, INTERRUPTED, SLOTS,
    STORE, UNANSWERED, WAITED, WAITING, at_work,
};
use crate::Config;
use crate::memory_sealed::{piece_of, remove_own, remove_piece};
use crate::schedule_ops::{Cancel, SealedScheduleStore};
use crate::trace_store::{Forgotten, forget_deleted_chat, forget_unlisted_chats};

/// What of a deleted chat couldn't all be removed, for now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each part of a chat stays or goes by itself"
)]
struct Stayed {
    /// Its line in the list, which has what the owner called it: it goes last.
    name: bool,
    /// What was said in it.
    messages: bool,
    /// What it asked to remember or forget that still waits for the owner.
    asked: bool,
    /// What it asked the owner to decide, when it was kept separate (WO-082).
    decided: bool,
    /// What its runs' models were sent (#1427).
    traces: bool,
    /// A schedule asked for in it that the owner cancelled with it (#1494).
    schedule: bool,
    /// Those they kept don't all say how it comes back.
    untold: bool,
    /// What tracing, now off, had kept of runs: not said to be this chat's,
    /// and no reason for its line to stay.
    left: bool,
}

/// What became of the schedules asked for in a chat as it's removed (#1494).
#[derive(Debug, Default)]
struct Settled {
    /// How many were cancelled with it now.
    cancelled: usize,
    /// Why one that was to be cancelled may still be there.
    stayed: Option<String>,
    /// Why one that was kept may not say how the chat comes back.
    untold: Option<String>,
}

impl Settled {
    /// Nothing, once all of it is done.
    ///
    /// # Errors
    ///
    /// Why it isn't.
    fn all(self) -> Result<(), String> {
        self.stayed.or(self.untold).map_or(Ok(()), Err)
    }
}

impl Stayed {
    /// All of it: nothing could be tried.
    const ALL: Self = Self {
        name: true,
        messages: true,
        asked: true,
        decided: true,
        traces: true,
        schedule: false,
        untold: false,
        left: false,
    };

    /// What the owner is told of it in the main chat, each part that may
    /// still be there by name, and what tracing left: nothing when all went.
    fn told(self) -> Option<String> {
        let parts: Vec<&str> = [
            (self.name, "its name"),
            (self.messages, "its messages"),
            (self.asked, "what it asked to remember or forget"),
            (self.decided, "what you decided in it"),
            (self.traces, "what its runs' models were sent"),
        ]
        .into_iter()
        .filter_map(|(stayed, part)| stayed.then_some(part))
        .collect();
        let mut said = Vec::new();
        if let Some((last, first)) = parts.split_last() {
            let and = if first.is_empty() { "" } else { " and " };
            said.push(format!(
                "The chat you deleted isn't all gone: {}{and}{last} may still be on this computer.",
                first.join(", ")
            ));
        }
        if self.schedule {
            said.push(String::from(SCHEDULE_STAYED));
        }
        if self.untold {
            said.push(String::from(KEPT_UNTOLD));
        }
        if self.left {
            said.push(String::from(TRACING_LEFT));
        }
        if said.is_empty() {
            return None;
        }
        said.push(String::from(TRIES_AGAIN));
        Some(said.join(" "))
    }
}

/// What the owner is told of a schedule they cancelled with a chat that's
/// still there: until it's gone, it answers in the main chat.
const SCHEDULE_STAYED: &str =
    "A schedule you cancelled with it couldn't be removed yet, so it may still run.";

/// What the owner is told when how the chat comes back couldn't be kept with
/// each schedule asked for in it: there may be none, which isn't known when
/// they can't be read.
const KEPT_UNTOLD: &str = "Your schedules couldn't be read or changed, so any you kept from it answer in the main chat for now.";

/// Why a deleted chat doesn't come back for an answer (#1494): there are as
/// many side chats as there can be.
const NO_ROOM: &str = "It can't come back, as you have 32 side chats, the most there can be.";

/// The same, when it couldn't be written down.
const CANT_COME: &str = "It couldn't come back: the broker's log says why.";

/// What the owner is told of what tracing left, as a chat was deleted.
pub const TRACING_LEFT: &str = "Tracing is off, but some of what it kept of earlier runs couldn't be removed, and is still on this computer.";

/// What comes after what couldn't go.
const TRIES_AGAIN: &str = "Hatchling tries again when it next starts, and its log says why.";

/// The most side chats there are, less those being removed.
pub const MOST: usize = 32;

/// The most lines the list has, those being removed among them: past it none
/// is opened, however few there are.
const MOST_LISTED: usize = 2 * MOST;

/// The most characters a side chat's title has.
pub const MOST_TITLE_CHARS: usize = 60;

/// The most characters of what a schedule is called that the list of side
/// chats has: a dialog's line.
const MOST_CALLED_CHARS: usize = 80;

/// What a side chat's id starts with. No entry of the main chat's does.
const PREFIX: &str = "chat-";

/// The entry that lists them.
const LIST: &str = "chats";

/// A side chat, as the list has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// The broker's id for it.
    pub id: String,
    /// What the owner calls it.
    pub title: String,
    /// When it was opened, in Unix seconds.
    pub opened_at: i64,
    /// Whether it's being removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub going: bool,
    /// What it shares (WO-082): nothing, unless its line plainly says so.
    #[serde(default = "separate", deserialize_with = "memory_said")]
    pub memory: ChatMemory,
    /// While it's being removed, the schedules asked for in it that the owner
    /// cancelled with it (#1494), by their ids: what's still there of them
    /// goes at the next start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cancel: Vec<String>,
    /// For one kept separate, what else it may read (#1494): what the others
    /// share ([`hatchling_core::ui::USES_SHARED`]), and chats, each by its id.
    /// What each gives is worked out in [`crate::chat_picks`] alone. A word
    /// that isn't known here stays, and gives nothing.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "uses_said"
    )]
    pub uses: Vec<String>,
    /// Whether it ever used others: what it remembers may be from them then.
    /// It's never taken back, and goes with the chat, but for one that comes
    /// back for a schedule: that says it too, as the schedule's task may be put
    /// in words of theirs.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "said_at_all"
    )]
    pub used_others: bool,
}

/// What stands in [`Listed::uses`] for what isn't a word: it names no chat, so
/// it gives nothing, and the chat still counts as one that uses others.
const NO_WORD: &str = "unknown";

/// What a line says its chat uses, whatever was written there: a line that
/// can't be read would take every side chat with it.
fn uses_said<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    use serde_json::Value;
    let word = |value: Value| match value {
        Value::String(word) => word,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            String::from(NO_WORD)
        }
    };
    Ok(match Value::deserialize(from)? {
        Value::Array(words) => words.into_iter().map(word).collect(),
        one @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => vec![word(one)],
    })
}

/// The list, as it's kept: in the order they were opened.
#[derive(Debug, Default, Serialize, Deserialize)]
struct List {
    chats: Vec<Listed>,
}

/// Why what the owner asked of their side chats wasn't done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// It's the main chat.
    MainChat,
    /// The list can't be read.
    Unreadable,
    /// No conversation is kept here, so there are none.
    Off,
    /// The title is empty, too long, or more than one line.
    Title,
    /// There are [`MOST`] already.
    Full,
    /// So many are still being removed that the list has no room for more.
    Going,
    /// There's no such side chat.
    Unknown,
    /// The store couldn't, for the reason given: never with a title in it.
    Store(String),
    /// A chat it was to use, this one, uses others itself (#1494).
    PickUsesOthers(Titled),
    /// It was to use others, and this one uses it.
    IsPicked(Titled),
    /// A chat it was to use isn't there, or is itself.
    NoSuchPick,
    /// It was to use others, and to share.
    NotSeparate,
}

/// What the owner calls a chat, for what they're told alone: it's in no log.
#[derive(Clone, PartialEq, Eq)]
pub struct Titled(pub String);

impl std::fmt::Debug for Titled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Titled(..)")
    }
}

impl From<String> for Refused {
    fn from(reason: String) -> Self {
        Self::Store(reason)
    }
}

/// Whether `id` is one the broker makes for a side chat.
pub(crate) fn is_id(id: &str) -> bool {
    id.strip_prefix(PREFIX).is_some_and(|hex| {
        hex.len() == crate::approval::TOKEN_BYTES * 2
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// An id for a side chat that nothing was ever kept under.
fn new_id() -> Result<String, Refused> {
    crate::approval::random_hex(PREFIX)
        .map_err(|error| Refused::Store(format!("no id can be made: {error}")))
}

/// The side chat whose the entry `name` is: none for the main chat's, and for
/// the install's own.
pub(super) fn id_in(name: &str) -> Option<&str> {
    let id = name.get(..PREFIX.len() + crate::approval::TOKEN_BYTES * 2)?;
    let rest = name.get(id.len()..)?;
    (is_id(id) && rest.starts_with('-')).then_some(id)
}

/// `said` as a title, without the space around it: none when it isn't one.
fn title_of(said: &str) -> Option<String> {
    let title = said.trim();
    let one_line = !title
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
    (!title.is_empty() && title.chars().count() <= MOST_TITLE_CHARS && one_line)
        .then(|| title.to_owned())
}

/// The file that says the list couldn't be read, in the owner's directory:
/// it's there only while that's so.
const UNREAD_FILE: &str = "chats-unread";

/// Whether the broker last found that the list of side chats in it can't be
/// read, as it kept that in `dir` for doctor.
///
/// # Errors
///
/// Why that isn't known.
pub(crate) fn unread_in(dir: &Path) -> std::io::Result<bool> {
    dir.join(UNREAD_FILE).try_exists()
}

impl ConversationStore<'_> {
    /// The list in the install's own entries, `vault`: an empty one when
    /// there's none.
    fn list_in(vault: &Entries<'_>) -> Result<List, String> {
        let list = Self::read_whole::<List>(vault, LIST)?.unwrap_or_default();
        let mut ids = std::collections::BTreeSet::new();
        if !list
            .chats
            .iter()
            .all(|chat| is_id(&chat.id) && ids.insert(chat.id.as_str()))
        {
            return Err(String::from("the list of side chats names what isn't one"));
        }
        Ok(list)
    }

    /// The side chats there are, those being removed too, the store locked.
    pub(super) fn chats_in(vault: &Entries<'_>) -> Result<Vec<Listed>, String> {
        Ok(Self::list_in(vault)?.chats)
    }

    /// The ids of the side chats there are, those being removed too.
    pub(super) fn side_ids(vault: &Entries<'_>) -> Result<Vec<String>, String> {
        let chats = Self::list_in(vault)?.chats.into_iter();
        Ok(chats.map(|chat| chat.id).collect())
    }

    /// The ids of those that share what's remembered.
    pub(super) fn sharing_ids(vault: &Entries<'_>) -> Result<Vec<String>, String> {
        let chats = Self::list_in(vault)?.chats.into_iter();
        let shares = chats.filter(|chat| chat.memory == ChatMemory::Shared);
        Ok(shares.map(|chat| chat.id).collect())
    }

    /// Whether the side chat `id` is kept separate, if that can be read.
    pub(super) fn is_apart(vault: &Entries<'_>, id: &str) -> Option<bool> {
        let mut chats = Self::list_in(vault).ok()?.chats.into_iter();
        let chat = chats.find(|chat| chat.id == id)?;
        Some(chat.memory == ChatMemory::Separate)
    }

    /// Whether the side chat `id` is there, not being removed, and kept as
    /// `apart` says.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    pub(super) fn is_there_as(vault: &Entries<'_>, id: &str, apart: bool) -> Result<bool, String> {
        let mut chats = Self::list_in(vault)?.chats.into_iter();
        let chat = chats.find(|chat| chat.id == id && !chat.going);
        Ok(chat.is_some_and(|chat| (chat.memory == ChatMemory::Separate) == apart))
    }

    /// The side chats there are, those being removed too, in the order they
    /// were opened.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    pub fn side_chats(&self) -> Result<Vec<Listed>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::chats_in(&self.install()?)
    }

    /// When this chat was opened, the store locked: none for the main one, and
    /// for one that isn't there.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    pub(super) fn opened_at(&self) -> Result<Option<i64>, String> {
        let chats = Self::list_in(&self.install()?)?.chats.into_iter();
        let mut its = chats.filter(|chat| self.side.as_ref() == Some(&chat.id));
        Ok(its.next().map(|chat| chat.opened_at))
    }

    /// The ids of the side chats there are, those being removed too. `None`
    /// when no list was kept: that says nothing of which there were, as the
    /// last one deleted leaves a list with none in it.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    fn side_chat_ids(&self) -> Result<Option<std::collections::BTreeSet<String>>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.install()?;
        if Self::read_whole::<List>(&vault, LIST)?.is_none() {
            return Ok(None);
        }
        let ids = Self::list_in(&vault)?.chats.into_iter().map(|chat| chat.id);
        Ok(Some(ids.collect()))
    }

    /// Writes the list as `change` makes it, in one write: nothing when it
    /// refuses.
    fn change_list<T>(
        &self,
        change: impl FnOnce(&mut Vec<Listed>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.change_reach(change).map(|(done, _)| done)
    }

    /// [`Self::change_list`], with the ids of the chats whose own runs reach
    /// anything else since: by this change or, when one they use was changed,
    /// through it. What they have in flight is to be stopped.
    fn change_reach<T>(
        &self,
        change: impl FnOnce(&mut Vec<Listed>) -> Result<T, Refused>,
    ) -> Result<(T, std::collections::BTreeSet<String>), Refused> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.install()?;
        let mut list = Self::list_in(&vault).map_err(|error| {
            tracing::error!(%error, "the list of side chats can't be read: nothing in it is changed");
            Refused::Unreadable
        })?;
        let was = list.chats.clone();
        let done = change(&mut list.chats)?;
        Self::write_json(&vault, LIST, &list)?;
        let reach = |chats: &[Listed], id: &str| crate::chat_reach::reach_in(chats, id, true);
        let ids = list.chats.iter().map(|chat| chat.id.clone());
        let changed = ids.filter(|id| reach(&was, id) != reach(&list.chats, id));
        Ok((done, changed.collect()))
    }

    /// Removes every entry a side chat can have, the memory of its own among
    /// them (WO-082), and what a write of one had written when it was cut
    /// short: one already gone is fine.
    ///
    /// # Errors
    ///
    /// Why one can't be removed, or that this is the main chat's store.
    fn remove_side_chat(&self) -> Result<(), String> {
        if self.side.is_none() {
            return Err(String::from("the main chat can't be removed"));
        }
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        self.let_go_of_answers(&vault, &(0..SLOTS).collect::<Vec<_>>());
        for side in [
            IN_FLIGHT,
            INTERRUPTED,
            UNANSWERED,
            WAITING,
            WAITED,
            CARRIED,
            HELD_WORDS,
            GIVEN,
            GOING,
            OPEN,
            NOTED,
            INDEX,
            NUMBERS,
        ] {
            Self::remove_side(&vault, side)?;
        }
        (0..SLOTS).try_for_each(|slot| Self::clear_slot(&vault, slot))?;
        Self::forget_unseen(&vault)?;
        let is_it = |chat: &str| self.side.as_deref() == Some(chat);
        for file in std::fs::read_dir(self.root).map_err(|error| error.to_string())? {
            let file = file.map_err(|error| error.to_string())?.file_name();
            let Some(name) = file.to_str() else {
                continue;
            };
            if piece_of(name).and_then(id_in).is_some_and(is_it) {
                remove_piece(self.root, name)?;
            }
        }
        remove_own(&vault, self.root, is_it)?;
        at_work::starts(&self.run_slot());
        Ok(())
    }

    /// Removes the memory of side chats that aren't in the list any more
    /// (WO-082): how many entries, none when no list was kept.
    ///
    /// # Errors
    ///
    /// Why the list can't be read, and then nothing goes, or an entry can't
    /// be removed.
    fn remove_unlisted_memory(&self) -> Result<usize, String> {
        let Some(ids) = self.side_chat_ids()? else {
            return Ok(0);
        };
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.install()?;
        remove_own(&vault, self.root, |chat| !ids.contains(chat))
    }
}

#[cfg(test)]
impl ConversationStore<'_> {
    /// Has the side chat `id`'s line say that it uses `uses`, as no setting
    /// writes it.
    pub(crate) fn writes_uses(&self, id: &str, uses: &[&str]) -> Result<(), Refused> {
        self.change_list(|chats| {
            for chat in chats.iter_mut().filter(|chat| chat.id == id) {
                chat.uses = uses.iter().map(|word| (*word).to_owned()).collect();
            }
            Ok(())
        })
    }
}

/// A side chat the broker serves.
#[derive(Debug, Clone)]
pub struct Side {
    /// Its id.
    pub id: String,
    /// Where its messages wait, and its replies go.
    pub hub: LocalHub,
    /// What was kept of it when the broker started.
    pub start: Arc<AtStart>,
}

impl Side {
    /// Whether it's being removed: its run is to stop, and then it goes.
    #[must_use]
    pub fn is_going(&self) -> bool {
        self.hub.is_closed()
    }
}

/// Where what was asked for in a side chat is answered (#1494).
#[derive(Debug)]
pub(crate) enum Answers {
    /// There.
    There {
        /// The chat.
        side: Side,
        /// Whether it was deleted and came back for this, and its owner is
        /// yet to be told so there ([`SideChats::is_back`]).
        is_back: bool,
    },
    /// In the main chat, given to no run: the chat was deleted.
    Deleted {
        /// What it was called, when that's known.
        title: Option<String>,
        /// Why it doesn't come back, when a schedule that was kept has it.
        why: Option<&'static str>,
    },
    /// In the main chat, given to no run: which chats there are can't be read.
    Unread,
}

/// The side chats of one broker's owner.
pub struct SideChats<'k> {
    config: &'k Config,
    keys: &'k dyn OpensStores,
    main: LocalHub,
    sides: Mutex<Vec<Side>>,
    /// Held while a chat is deleted, and its schedules told, and while one
    /// comes back (#1494): neither finds the other half done.
    coming: Mutex<()>,
    /// The list couldn't be read as the broker started: nothing is done with
    /// it until the next start, as the chats in it aren't served.
    unread: bool,
}

impl std::fmt::Debug for SideChats<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SideChats")
            .field("sides", &self.all().len())
            .finish_non_exhaustive()
    }
}

impl<'k> SideChats<'k> {
    /// The side chats `config`'s store lists, as the broker starts, beside
    /// the `main` chat's hub. What was kept of each is read now, before any
    /// message is taken there, and one a stop left half removed goes. With
    /// no store there are none.
    #[must_use]
    pub fn at_start(config: &'k Config, keys: &'k dyn OpensStores, main: &LocalHub) -> Self {
        let (chats, listed) = Self::read(config, keys, main.clone());
        for chat in listed {
            if let Some(store) = chats.store() {
                let store = store.in_chat(Some(chat.id.clone()));
                let shares = chat.memory == ChatMemory::Shared;
                let start = AtStart::read(&store, config).of_side(&store, shares);
                chats.serve(chat.id, start);
            }
        }
        chats
    }

    /// The side chats a broker starts with: [`Self::at_start`], beside the
    /// `main` chat's hub. With none, no chat is answered here, and none is
    /// served: one a stop left half removed goes all the same.
    #[must_use]
    pub fn starting(
        config: &'k Config,
        keys: &'k dyn OpensStores,
        main: Option<&LocalHub>,
    ) -> Option<Self> {
        let Some(main) = main else {
            let none = LocalHub::new(hatchling_channel::OutputGate::disabled());
            let _not_served = Self::read(config, keys, none);
            return None;
        };
        Some(Self::at_start(config, keys, main))
    }

    /// The side chats the list has, none served yet, those left half removed
    /// gone by now, and doctor told whether it could be read.
    fn read(config: &'k Config, keys: &'k dyn OpensStores, main: LocalHub) -> (Self, Vec<Listed>) {
        let mut chats = Self {
            config,
            keys,
            main,
            sides: Mutex::default(),
            coming: Mutex::default(),
            unread: false,
        };
        let mut listed = chats.store().map_or_else(Vec::new, |store| {
            store.side_chats().unwrap_or_else(|error| {
                tracing::error!(%error, "the side chats can't be read: none is shown, and none is removed");
                chats.unread = true;
                Vec::new()
            })
        });
        chats.tell_doctor();
        crate::approval_board::board(config).chats_unread(chats.unread);
        for chat in listed.iter().filter(|chat| chat.going) {
            // Said when it was deleted, and logged each time since.
            let _stay = chats.let_go(&chat.id);
        }
        listed.retain(|chat| !chat.going);
        chats.forget_unlisted();
        (chats, listed)
    }

    /// Forgets the traces of side chats that aren't in the list any more, and
    /// what one kept for itself as it was being removed (WO-082). When
    /// the list can't be read, or none was kept, which they are isn't known,
    /// and nothing goes.
    fn forget_unlisted(&self) {
        let Some(store) = self.store() else {
            return;
        };
        match store.remove_unlisted_memory() {
            Ok(0) => {}
            Ok(entries) => {
                tracing::info!(
                    entries,
                    "forgot what deleted side chats had kept for themselves"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "what deleted side chats kept for themselves may still be there: the next start tries again");
            }
        }
        let forgotten = store.side_chat_ids().and_then(|ids| {
            ids.map_or(Ok(0), |ids| {
                let is_gone = |chat: &str| chat.starts_with(PREFIX) && !ids.contains(chat);
                forget_unlisted_chats(self.config, self.keys, is_gone)
            })
        });
        match forgotten {
            Ok(0) => {}
            Ok(runs) => tracing::info!(runs, "forgot the traces deleted side chats had left"),
            Err(error) => {
                tracing::warn!(%error, "traces of deleted side chats may still be there: the next start tries again");
            }
        }
    }

    /// Keeps for doctor whether the list could be read: a file that's there
    /// when it couldn't.
    fn tell_doctor(&self) {
        if !self.config.scheduler.enabled() {
            return;
        }
        let dir = self.config.scheduler.owner_dir();
        let file = dir.join(UNREAD_FILE);
        let kept = if self.unread {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .and_then(|()| {
                    let mut new = std::fs::OpenOptions::new();
                    new.create(true).truncate(true).write(true).mode(0o600);
                    new.open(&file).map(drop)
                })
        } else {
            match std::fs::remove_file(&file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                Ok(()) | Err(_) => Ok(()),
            }
        };
        if let Err(error) = kept {
            tracing::warn!(%error, "whether the side chats could be read wasn't kept for doctor");
        }
    }

    /// The main chat's store, with the list in it.
    fn store(&self) -> Option<ConversationStore<'k>> {
        ConversationStore::of(self.config, self.keys)
    }

    fn held(&self) -> MutexGuard<'_, Vec<Side>> {
        self.sides.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self, id: String, start: AtStart) -> Side {
        let side = Side {
            id,
            hub: self.main.beside(),
            start: Arc::new(start),
        };
        crate::approval_board::board(self.config).chat_opened(&side.id);
        self.held().push(side.clone());
        side
    }

    /// Those served now, one that's going among them until its run ended.
    #[must_use]
    pub fn all(&self) -> Vec<Side> {
        self.held().clone()
    }

    /// Whether the list couldn't be read as the broker started: then which
    /// chats there are isn't known.
    #[must_use]
    pub const fn is_unread(&self) -> bool {
        self.unread
    }

    /// The side chat `id`, unless it's going or there's none.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Side> {
        self.held()
            .iter()
            .find(|side| side.id == id && !side.is_going())
            .cloned()
    }

    /// Where what was `asked` for in a side chat is answered now. One that was
    /// deleted comes back for it (#1494), if it `may_come` and a schedule that
    /// the owner kept still has it: what was `asked` may be of before that.
    pub(crate) fn answers(&self, asked: &AskedIn, may_come: bool) -> Answers {
        let there = |asked: &AskedIn| {
            let is_back = false;
            let side = self.get(&asked.chat_id);
            side.map(|side| Answers::There { side, is_back })
        };
        // Before it's looked for: what's said in a chat that's being deleted
        // goes with it.
        let _one = self.coming.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(there) = there(asked).filter(|_| asked.deleted.is_none()) {
            return there;
        }
        let now = (!self.unread).then(|| self.asked_now(asked)).flatten();
        let Some(now) = now else {
            return self.not_there(asked);
        };
        if let Some(title) = now.deleted.clone().filter(|_| may_come) {
            return self.comes_back(&now, title);
        }
        there(&now).unwrap_or_else(|| self.not_there(&now))
    }

    /// What the schedules that are there say now of the chat that was `asked`
    /// in: none when none is of it, or that can't be read. One deleted before
    /// it was kept how it comes back does as a separate chat.
    fn asked_now(&self, asked: &AskedIn) -> Option<AskedIn> {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.keys);
        let read = || {
            store.asked_now(&asked.chat_id).unwrap_or_else(|error| {
                tracing::error!(%error, "a deleted chat can't come back: the schedules can't be read");
                None
            })
        };
        let now = read()?;
        let Some(title) = now.deleted.as_ref().filter(|_| now.back.is_none()) else {
            return Some(now);
        };
        // Nor could it read others then.
        let line = Listed {
            id: now.chat_id.clone(),
            title: title.clone(),
            opened_at: 0,
            going: true,
            memory: separate(),
            cancel: Vec::new(),
            uses: Vec::new(),
            used_others: false,
        };
        if let Err(error) = self.name_in_schedules(&line) {
            tracing::error!(%error, "a chat deleted before it was kept how it comes back may not come back yet");
        }
        read().filter(|now| now.back.is_some())
    }

    /// Has the deleted chat that `now` is of come back, called `title`: empty,
    /// sharing what it did, and under an id that nothing was ever kept under.
    /// It uses no other chat, and none uses it: what the owner picked, they
    /// picked for the chat they deleted. If that one ever used others, it says
    /// so still: the schedule it comes back for was asked for there.
    /// It's there already when its owner wasn't told so yet.
    fn comes_back(&self, now: &AskedIn, title: String) -> Answers {
        let is_back = true;
        if let Some(side) = self.get(&now.chat_id) {
            return Answers::There { side, is_back };
        }
        let line = Listed {
            id: now.chat_id.clone(),
            title: title.clone(),
            opened_at: Timestamp::now().as_second(),
            going: false,
            memory: now.back.as_ref().map_or_else(separate, |back| back.memory),
            cancel: Vec::new(),
            uses: Vec::new(),
            used_others: now.back.as_ref().is_some_and(|back| back.used_others),
        };
        match self.list_new(line) {
            Ok(side) => {
                tracing::info!(
                    "a side chat the owner had deleted came back, for a schedule they kept"
                );
                crate::app_stream::stream(self.config).opens_chat(&side);
                Answers::There { side, is_back }
            }
            Err(refused) => {
                tracing::warn!(
                    ?refused,
                    "a deleted side chat can't come back for a schedule's answer"
                );
                let is_full = refused == Refused::Full;
                Answers::Deleted {
                    title: Some(title),
                    why: Some(if is_full { NO_ROOM } else { CANT_COME }),
                }
            }
        }
    }

    /// The side chat `id` came back, and its owner was told so there.
    pub(crate) fn is_back(&self, id: &str) {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.keys);
        if let Err(error) = store.chat_is_back(id) {
            tracing::warn!(%error, "a chat that came back says so again at the next answer");
        }
    }

    /// Where what was `asked` for in a side chat that isn't there is answered:
    /// in the main one.
    fn not_there(&self, asked: &AskedIn) -> Answers {
        let why = None;
        match self.listed().and_then(|store| Ok(store.side_chats()?)) {
            Ok(chats) => {
                let mut chats = chats.into_iter();
                let chat = chats.find(|chat| chat.id == asked.chat_id);
                let title = chat.map(|chat| chat.title);
                let title = asked.deleted.clone().or(title);
                Answers::Deleted { title, why }
            }
            Err(error) => {
                tracing::warn!(?error, "a side chat to be answered can't be found");
                Answers::Unread
            }
        }
    }

    /// The store, or why there's nothing to do with the list in it.
    fn listed(&self) -> Result<ConversationStore<'k>, Refused> {
        if self.unread {
            return Err(Refused::Unreadable);
        }
        self.store().ok_or(Refused::Off)
    }

    /// The side chats there are, less those that are going, in the order
    /// they were opened.
    ///
    /// # Errors
    ///
    /// Why the list can't be given.
    pub fn list(&self) -> Result<Vec<Listed>, Refused> {
        let mut listed = self.listed()?.side_chats().map_err(|error| {
            tracing::error!(%error, "the list of side chats can't be read");
            Refused::Unreadable
        })?;
        listed.retain(|chat| !chat.going);
        Ok(listed)
    }

    /// The schedules that answer in a side chat (#1494), each with that chat's
    /// id: none when they can't be read.
    pub(crate) fn schedules(&self) -> Option<Vec<(String, ChatSchedule)>> {
        let scheduler = &self.config.scheduler;
        if !scheduler.enabled() {
            return Some(Vec::new());
        }
        let store = SealedScheduleStore::new(&scheduler.root, self.keys);
        let asked = store.asked_in_chats().map_err(|error| {
            tracing::error!(%error, "which schedules answer in a side chat can't be read");
        });
        let its = asked.ok()?.into_iter().map(|(asked, schedule)| {
            let shown = schedule.task_shown.then(|| {
                let called = schedule.called().chars();
                called.take(MOST_CALLED_CHARS).collect()
            });
            let its = ChatSchedule {
                id: schedule.id,
                called: shown,
                when: schedule.when,
            };
            (asked.chat_id, its)
        });
        Some(its.collect())
    }

    /// Opens a side chat the owner calls `title`, which shares as chats do
    /// when nothing else is said: listed first, so none of its entries is
    /// ever written unnamed.
    ///
    /// # Errors
    ///
    /// Why it isn't opened: then nothing changed.
    pub fn open(&self, title: &str) -> Result<Side, Refused> {
        let opened = self.open_listed(title, ChatMemory::Shared);
        opened.map(|(side, _)| side)
    }

    /// [`Self::open`], sharing what `memory` says, with its line in the list.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub fn open_listed(&self, title: &str, memory: ChatMemory) -> Result<(Side, Listed), Refused> {
        let listed = Listed {
            id: new_id()?,
            title: title_of(title).ok_or(Refused::Title)?,
            opened_at: Timestamp::now().as_second(),
            going: false,
            memory,
            cancel: Vec::new(),
            uses: Vec::new(),
            used_others: false,
        };
        Ok((self.list_new(listed.clone())?, listed))
    }

    /// Lists `new`, and serves it from now on: an empty chat, while there's
    /// room for it.
    fn list_new(&self, new: Listed) -> Result<Side, Refused> {
        let id = new.id.clone();
        self.listed()?.change_list(|chats| {
            if chats.iter().filter(|chat| !chat.going).count() >= MOST {
                return Err(Refused::Full);
            }
            // One id is never listed twice: that list couldn't be read.
            if chats.len() >= MOST_LISTED || chats.iter().any(|chat| chat.id == new.id) {
                return Err(Refused::Going);
            }
            chats.push(new);
            Ok(())
        })?;
        Ok(self.serve(id, AtStart::default()))
    }

    /// Calls the side chat `id` `title` from now on: its line in the list.
    ///
    /// # Errors
    ///
    /// Why it isn't: then nothing changed.
    pub fn rename(&self, id: &str, title: &str) -> Result<Listed, Refused> {
        let title = title_of(title).ok_or(Refused::Title)?;
        self.listed()?.change_list(|chats| {
            let chat = chats
                .iter_mut()
                .find(|chat| chat.id == id && !chat.going)
                .ok_or(Refused::Unknown)?;
            chat.title = title;
            Ok(chat.clone())
        })
    }

    /// Has the side chat `id` share what `memory` says from its next run on
    /// (WO-082), and use `uses` when that's nothing (#1494): in the list first,
    /// then its run is stopped, so none started since has what's no longer its
    /// to have. One that's set just so already is left as it is, and so is its
    /// run. With it, the chats that used it and don't any more, by their ids:
    /// becoming separate, it goes out of what every other uses
    /// ([`crate::chat_picks::set`]). Their runs are stopped too.
    ///
    /// From separate to shared the agent starts afresh there: no run that
    /// shares is given what was said before ([`super::given`]). That's noted
    /// before the list says that the chat shares, and the owner is told of it
    /// there, when something was said.
    ///
    /// # Errors
    ///
    /// Why it doesn't: then the chat shares what it did, and has all that its
    /// next run would be given.
    pub fn set_memory(
        &self,
        id: &str,
        memory: ChatMemory,
        uses: &[String],
    ) -> Result<(Listed, Vec<String>), Refused> {
        self.set_memory_then(id, (memory, uses), || {})
    }

    /// [`Self::set_memory`], with what goes on `meanwhile`: once the list says
    /// it, and before the chat goes by it.
    fn set_memory_then(
        &self,
        id: &str,
        (memory, uses): (ChatMemory, &[String]),
        meanwhile: impl FnOnce(),
    ) -> Result<(Listed, Vec<String>), Refused> {
        let was = self.list()?.into_iter().find(|chat| chat.id == id);
        let was = was.ok_or(Refused::Unknown)?.memory;
        let side = self.get(id);
        let afresh = was == ChatMemory::Separate && memory == ChatMemory::Shared;
        let list = self.listed()?;
        let (mut said, went) = if afresh {
            let said = self.store_of(id)?.start_afresh()?;
            // Before the list says it too: a run that finds there that the
            // chat shares finds what waited sent before.
            (said, side.as_ref().map(|side| side.hub.start_afresh()))
        } else {
            (false, None)
        };
        // Which chat uses which is looked at in the one write that changes it:
        // of two changes that would make a chain, the second finds the first.
        let set = list.change_reach(|chats| crate::chat_picks::set(chats, id, (memory, uses)));
        if let (Err(_), Some(side), Some(went)) = (&set, &side, went) {
            side.hub.goes_on(went);
        }
        let (set, changed) = set?;
        meanwhile();
        // Once more, for what was sent and told until now.
        if let Some(side) = side.filter(|_| afresh && changed.contains(id)) {
            let _went = side.hub.start_afresh();
            said |= !side.hub.waiting().is_empty() || crate::follow_ups::in_flight(&side.hub);
            said |= list
                .in_chat(Some(id.to_owned()))
                .sets_said_aside()
                .unwrap_or_else(|error| {
                    tracing::error!(%error, "what a schedule said just as its chat began to share may be given to that chat's runs");
                    false
                });
        } else {
            said = false;
        }
        self.stop_all(&changed);
        if said {
            crate::approval_board::board(self.config).tell_in(Some(id), super::AFRESH);
        }
        Ok(set)
    }

    /// Stops the runs the side chats `ids` have in flight.
    fn stop_all(&self, ids: &std::collections::BTreeSet<String>) {
        for side in self.all() {
            if ids.contains(&side.id) {
                self.stop(&side);
            }
        }
    }

    /// Removes the side chat `id`: marked in the list first, then closed, so
    /// nothing more is sent, shown or kept there. The app is told nothing more
    /// of it, its run is stopped, and what it asked the owner is taken back.
    /// The same mark takes it out of what other chats use (#1494), and stops
    /// what those have in flight.
    /// The chat's loop lets it go once that run has ended ([`Self::finish`]).
    ///
    /// Of the schedules asked for in it, those in `cancel` go too, which the
    /// owner was shown and chose (#1494): the mark names them, so a stop
    /// anywhere after it leaves none behind. The others go on, and bring the
    /// chat back.
    ///
    /// How many it cancelled so far.
    ///
    /// # Errors
    ///
    /// Why it isn't: then nothing changed.
    pub fn remove(&self, id: &str, cancel: &[String]) -> Result<usize, Refused> {
        self.remove_then(id, cancel, || {})
    }

    /// [`Self::remove`], with what goes on `meanwhile`: once the list says that
    /// it goes, and before its schedules do.
    pub(crate) fn remove_then(
        &self,
        id: &str,
        cancel: &[String],
        meanwhile: impl FnOnce(),
    ) -> Result<usize, Refused> {
        let one = self.coming.lock().unwrap_or_else(PoisonError::into_inner);
        let cancel = self.of_chat(id, cancel)?;
        let (marked, changed) = self.listed()?.change_reach(|chats| {
            let chat = chats
                .iter_mut()
                .find(|chat| chat.id == id && !chat.going)
                .ok_or(Refused::Unknown)?;
            chat.going = true;
            chat.cancel = cancel;
            let marked = chat.clone();
            let _used = crate::chat_picks::out_of_every_pick(chats, id);
            Ok(marked)
        })?;
        meanwhile();
        // Before it's closed: what's said from then on goes by them. What
        // isn't done here is tried again as the chat is let go.
        let settled = self.settle_schedules(&marked);
        let sides = self.all().into_iter().filter(|side| side.id == id);
        let sides: Vec<_> = sides.inspect(|side| side.hub.close()).collect();
        drop(one);
        for side in &sides {
            crate::app_stream::stream(self.config).forget_chat(id);
            self.stop(side);
        }
        // Those that used it.
        self.stop_all(&changed);
        crate::approval_board::board(self.config).forget_chat(id);
        Ok(settled.cancelled)
    }

    /// Stops the run `side` has in flight, if it has one. What that run had
    /// asked to do later is held for the owner, as at their Stop.
    pub(crate) fn stop(&self, side: &Side) {
        let stopped = crate::follow_ups::stop(&side.hub);
        crate::schedule_ops::hold_asked_by_each(&self.config.scheduler, self.keys, &stopped);
    }

    /// Lets go of the side chat `id`, marked to go, with no run of its going
    /// ([`Self::let_go`]). The owner is told what of it didn't all go.
    pub fn finish(&self, id: &str) {
        if let Some(told) = self.let_go(id).told() {
            crate::approval_board::board(self.config).tell_owner(&told);
        }
    }

    /// Removes what there is of the side chat `id`: what the owner wrote in it
    /// (WO-081) and nothing they wrote in another, its entries, the memories it
    /// asked to keep or forget that still wait for the owner, its runs'
    /// traces, and its line in the list last. What was scheduled in it goes
    /// on, but for what was cancelled with it, and brings an empty chat of its
    /// name back as it answers. One that can't all go
    /// keeps its line, and is served no more: the next start does the rest.
    /// What stays of it.
    fn let_go(&self, id: &str) -> Stayed {
        let mut stayed = Stayed::ALL;
        let gone = self.listed().and_then(|store| {
            let listed = store.side_chats()?;
            let line = listed.iter().find(|chat| chat.id == id);
            let settled = line.map_or_else(Settled::default, |chat| self.settle_schedules(chat));
            // Each is tried, whatever became of the others: what the owner
            // wrote first, which may note something in the chat's entries.
            let said = self.forget_said(id);
            let entries = self
                .store_of(id)
                .and_then(|store| Ok(store.remove_side_chat()?));
            let scheduler = &self.config.scheduler;
            let waiting = crate::review_queue::let_go_of_chat(scheduler, self.keys, id);
            let is_apart = line.is_some_and(|chat| chat.memory == ChatMemory::Separate);
            let decided = crate::decisions::forget_words(&scheduler.decisions_log(), id, is_apart);
            let traces = forget_deleted_chat(self.config, self.keys, id);
            stayed = Stayed {
                name: true,
                messages: said.is_err() || entries.is_err(),
                asked: waiting.is_err(),
                decided: decided.is_err(),
                traces: traces.is_err(),
                schedule: settled.stayed.is_some(),
                untold: settled.untold.is_some(),
                left: traces == Ok(Forgotten::TracingLeft),
            };
            said?;
            entries?;
            waiting.map_err(|error| error.to_string())?;
            decided.map_err(|error| error.to_string())?;
            traces?;
            settled.all()?;
            store.change_list(|chats| {
                chats.retain(|chat| chat.id != id);
                let _used = crate::chat_picks::out_of_every_pick(chats, id);
                Ok(())
            })?;
            stayed.name = false;
            Ok(())
        });
        if let Err(error) = gone {
            tracing::error!(
                ?error,
                "a side chat isn't all removed: the next start does the rest"
            );
        }
        self.held().retain(|side| side.id != id);
        crate::approval_board::board(self.config).chat_goes(id, stayed.name);
        stayed
    }

    /// The schedules asked for in the side chat `id` that `ids` names: no
    /// other's is cancelled with it.
    ///
    /// # Errors
    ///
    /// That they can't be read, when some are named.
    fn of_chat(&self, id: &str, ids: &[String]) -> Result<Vec<String>, Refused> {
        let scheduler = &self.config.scheduler;
        if ids.is_empty() || !scheduler.enabled() {
            return Ok(Vec::new());
        }
        let store = SealedScheduleStore::new(&scheduler.root, self.keys);
        let asked = store.asked_in_chats().map_err(|error| error.to_string())?;
        let of_it = asked.into_iter().filter(|(asked, _)| asked.chat_id == id);
        let of_it = of_it.map(|(_, schedule)| schedule.id);
        Ok(of_it.filter(|one| ids.contains(one)).collect())
    }

    /// Cancels the schedules that `chat`, which is going, was deleted with, and
    /// has the others keep how it comes back. Done again, it does the rest.
    fn settle_schedules(&self, chat: &Listed) -> Settled {
        let scheduler = &self.config.scheduler;
        let mut settled = Settled::default();
        if !scheduler.enabled() {
            return settled;
        }
        let store = SealedScheduleStore::new(&scheduler.root, self.keys);
        for id in &chat.cancel {
            match store.cancel_as(id, Creator::Owner) {
                Ok((done, ended)) => {
                    crate::schedule_runs::note_removed(self.config, id, &ended);
                    settled.cancelled += usize::from(done == Cancel::Done);
                }
                Err(error) => {
                    tracing::error!(schedule = %id, %error, "a schedule cancelled with its chat may still be there: the next start tries again");
                    settled.stayed = Some(error.to_string());
                }
            }
        }
        match self.name_in_schedules(chat) {
            Ok(now) => crate::approval_board::board(self.config).chat_moved(&chat.id, &now),
            Err(error) => {
                tracing::error!(%error, "a schedule asked for in a deleted chat may not say how that comes back: the next start tries again");
                settled.untold = Some(error);
            }
        }
        settled
    }

    /// Keeps on each schedule asked for in `chat`, which is going, how that
    /// comes back: its name, what it shares, and an id of its own. What they
    /// say of it now.
    ///
    /// # Errors
    ///
    /// Why one may not say it, which answers in the main chat then. `chat` has
    /// to stay in the list until each does: one that says still what was so
    /// before could bring it back as it was then.
    fn name_in_schedules(&self, chat: &Listed) -> Result<AskedIn, String> {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.keys);
        let anew = new_id().map_err(|error| format!("{error:?}"))?;
        let ids = (chat.id.as_str(), anew);
        let had = (chat.memory, chat.used_others);
        let told = store.chat_deleted(ids, &chat.title, had, &chat.cancel);
        told.map_err(|error| error.to_string())
    }

    /// Deletes what the owner wrote in the side chat `id`, from the one list of
    /// every chat's (WO-081).
    ///
    /// # Errors
    ///
    /// Why some of it may still be there: what can't be read now is tried
    /// again.
    fn forget_said(&self, id: &str) -> Result<(), String> {
        let Some(said) = Said::of(self.config, self.keys) else {
            return Ok(());
        };
        if said.forget_chat(id)?.waits {
            return Err(String::from(
                "some of the owner's messages can't be read, and may be of the chat",
            ));
        }
        Ok(())
    }

    /// The store of the side chat `id`.
    fn store_of(&self, id: &str) -> Result<ConversationStore<'k>, Refused> {
        Ok(self.listed()?.in_chat(Some(id.to_owned())))
    }
}

#[cfg(test)]
#[path = "side_chats_tests.rs"]
mod tests;
