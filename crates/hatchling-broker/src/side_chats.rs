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
//!   side chat is served, and none is opened, which would write over it.
//! - **A title is the owner's.** It's in no error and no log line here.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use super::{
    AtStart, CARRIED, ConversationStore, Entries, IN_FLIGHT, INDEX, INTERRUPTED, SLOTS, STORE,
    UNANSWERED, WAITED, WAITING,
};
use crate::Config;

/// The most side chats there are, one being removed among them.
pub const MOST: usize = 32;

/// The most characters a side chat's title has.
pub const MOST_TITLE_CHARS: usize = 60;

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
}

/// The list, as it's kept: in the order they were opened.
#[derive(Debug, Default, Serialize, Deserialize)]
struct List {
    chats: Vec<Listed>,
}

/// Why what the owner asked of their side chats wasn't done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The title is empty, too long, or more than one line.
    Title,
    /// There are [`MOST`] already.
    Full,
    /// There's no such side chat.
    Unknown,
    /// The store couldn't, for the reason given: never with a title in it.
    Store(String),
}

impl From<String> for Refused {
    fn from(reason: String) -> Self {
        Self::Store(reason)
    }
}

/// Whether `id` is one the broker makes for a side chat.
fn is_id(id: &str) -> bool {
    id.strip_prefix(PREFIX).is_some_and(|hex| {
        hex.len() == crate::approval::TOKEN_BYTES * 2
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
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

    /// The side chats there are, those being removed too, in the order they
    /// were opened.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    pub fn side_chats(&self) -> Result<Vec<Listed>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(Self::list_in(&self.install()?)?.chats)
    }

    /// Writes the list as `change` makes it, in one write: nothing when it
    /// refuses.
    fn change_list<T>(
        &self,
        change: impl FnOnce(&mut Vec<Listed>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.install()?;
        let mut list = Self::list_in(&vault)?;
        let done = change(&mut list.chats)?;
        Self::write_json(&vault, LIST, &list)?;
        Ok(done)
    }

    /// Removes every entry a side chat can have: one already gone is fine.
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
        for side in [
            IN_FLIGHT,
            INTERRUPTED,
            UNANSWERED,
            WAITING,
            WAITED,
            CARRIED,
            INDEX,
        ] {
            Self::remove_side(&vault, side)?;
        }
        (0..SLOTS).try_for_each(|slot| Self::clear_slot(&vault, slot))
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

/// The side chats of one broker's owner.
pub struct SideChats<'k> {
    config: &'k Config,
    keys: &'k dyn OpensStores,
    main: LocalHub,
    sides: Mutex<Vec<Side>>,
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
        let chats = Self {
            config,
            keys,
            main: main.clone(),
            sides: Mutex::default(),
        };
        let listed = chats.store().map_or_else(Vec::new, |store| {
            store.side_chats().unwrap_or_else(|error| {
                tracing::error!(%error, "the side chats can't be read: none is shown, and none is removed");
                Vec::new()
            })
        });
        for chat in listed {
            if chat.going {
                chats.finish(&chat.id);
            } else if let Some(store) = chats.store() {
                let start = AtStart::read(&store.in_chat(Some(chat.id.clone())), config);
                chats.serve(chat.id, start);
            }
        }
        chats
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
        self.held().push(side.clone());
        side
    }

    /// Those served now, one that's going among them until its run ended.
    #[must_use]
    pub fn all(&self) -> Vec<Side> {
        self.held().clone()
    }

    /// The store, or that there's none.
    fn listed(&self) -> Result<ConversationStore<'k>, Refused> {
        self.store()
            .ok_or_else(|| Refused::Store(String::from("no conversation is kept here")))
    }

    /// Opens a side chat the owner calls `title`: listed first, so none of
    /// its entries is ever written unnamed.
    ///
    /// # Errors
    ///
    /// Why it isn't opened: then nothing changed.
    pub fn open(&self, title: &str) -> Result<Side, Refused> {
        let title = title_of(title).ok_or(Refused::Title)?;
        let id = crate::approval::random_hex(PREFIX)
            .map_err(|error| Refused::Store(format!("no id can be made: {error}")))?;
        self.listed()?.change_list(|chats| {
            if chats.len() >= MOST {
                return Err(Refused::Full);
            }
            chats.push(Listed {
                id: id.clone(),
                title,
                opened_at: Timestamp::now().as_second(),
                going: false,
            });
            Ok(())
        })?;
        Ok(self.serve(id, AtStart::default()))
    }

    /// Calls the side chat `id` `title` from now on.
    ///
    /// # Errors
    ///
    /// Why it isn't: then nothing changed.
    pub fn rename(&self, id: &str, title: &str) -> Result<(), Refused> {
        let title = title_of(title).ok_or(Refused::Title)?;
        self.listed()?.change_list(|chats| {
            let chat = chats
                .iter_mut()
                .find(|chat| chat.id == id && !chat.going)
                .ok_or(Refused::Unknown)?;
            chat.title = title;
            Ok(())
        })
    }

    /// Removes the side chat `id`: marked in the list first, then closed, so
    /// nothing more is sent, shown or kept there, and its run stopped. The
    /// chat's loop lets it go once that run has ended
    /// ([`Self::finish`]).
    ///
    /// # Errors
    ///
    /// Why it isn't: then nothing changed.
    pub fn remove(&self, id: &str) -> Result<(), Refused> {
        self.listed()?.change_list(|chats| {
            let chat = chats
                .iter_mut()
                .find(|chat| chat.id == id && !chat.going)
                .ok_or(Refused::Unknown)?;
            chat.going = true;
            Ok(())
        })?;
        for side in self.held().iter().filter(|side| side.id == id) {
            side.hub.close();
            let _ = crate::follow_ups::stop(&side.hub);
        }
        Ok(())
    }

    /// Lets go of the side chat `id`, marked to go, with no run of its going:
    /// its entries, its runs' traces, and its line in the list last. One
    /// that can't go now does at the next start, and is served no more.
    pub fn finish(&self, id: &str) {
        let gone = self.listed().and_then(|store| {
            self.store_of(id)?.remove_side_chat()?;
            if let Some(traces) = crate::trace_store::TraceStore::of(self.config, self.keys) {
                traces.forget_chat_before(id, i64::MAX)?;
            }
            store.change_list(|chats| {
                chats.retain(|chat| chat.id != id);
                Ok(())
            })
        });
        if let Err(error) = gone {
            tracing::error!(
                ?error,
                "a side chat isn't all removed: the next start does the rest"
            );
        }
        self.held().retain(|side| side.id != id);
    }

    /// The store of the side chat `id`.
    fn store_of(&self, id: &str) -> Result<ConversationStore<'k>, Refused> {
        Ok(self.listed()?.in_chat(Some(id.to_owned())))
    }
}

#[cfg(test)]
#[path = "side_chats_tests.rs"]
mod tests;
