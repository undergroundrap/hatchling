//! Which of the owner's earlier messages are found from where (WO-082).
//!
//! The messages of all chats are one list (WO-081). A run finds one only when
//! its chat shares now, and shared as the message was kept
//! ([`crate::conversation_store::said::Message::apart`]), its own chat's
//! among them. A separate chat's run finds all of its own chat's, and none
//! of another's.
//!
//! What's left out is left out before anything is looked for in it, ranked or
//! counted: a count of messages a run can't find would say what's in them.
//! Forgetting asks here too. What the owner does on their own pages reaches
//! every message.

use std::collections::BTreeSet;

use hatchling_core::ui::ChatMemory;
use hatchling_vault::OpensStores;

use crate::Config;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::said::{MAIN, Message};
use crate::conversation_store::side::Listed;

/// Whose messages are found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finds {
    /// Every chat's: the owner's own pages.
    All,
    /// A run's.
    Of {
        /// The chat it answers.
        here: String,
        /// Whether that one is kept separate: then all of its own.
        apart: bool,
        /// The other chats that share now.
        others: BTreeSet<String>,
        /// Whether there may be more of those: the list couldn't be read.
        unread: bool,
    },
}

impl Finds {
    /// Those a forget of the run `config` is of reaches, as the list of side
    /// chats says in the store `keys` opens. A chat being deleted is among them
    /// until it's gone: what's forgotten goes there too, should that take long.
    #[must_use]
    pub fn of(config: &Config, keys: &dyn OpensStores) -> Self {
        Self::among(config, listed(config, keys))
    }

    /// Those a search of the run `config` is of may give, as the list of side
    /// chats says now: none of a chat being deleted.
    pub(crate) fn to_give(config: &Config, keys: &dyn OpensStores) -> Self {
        Self::given_by(config, listed(config, keys))
    }

    /// [`Self::to_give`], as the list `chats` says. When that doesn't say that
    /// the run's own chat shares still, nothing of another is among them: the
    /// owner may have made it separate, or deleted it, since the run began. A
    /// list that can't be read doesn't say so either.
    pub(crate) fn given_by(config: &Config, chats: Option<Result<Vec<Listed>, String>>) -> Self {
        let there = |mut chats: Vec<Listed>| {
            chats.retain(|chat| !chat.going);
            chats
        };
        let chats = chats.map(|chats| chats.map(there));
        let shares = config.scheduler.side_chat.as_ref().is_none_or(|here| {
            let is_it = |chat: &Listed| chat.id == *here && chat.memory == ChatMemory::Shared;
            matches!(&chats, Some(Ok(chats)) if chats.iter().any(is_it))
        });
        let mut finds = Self::among(config, chats);
        if let Self::Of { others, .. } = &mut finds {
            if !shares {
                others.clear();
            }
        }
        finds
    }

    /// Whether there may be more than these have, for want of the list of side
    /// chats.
    pub(crate) const fn is_unread(&self) -> bool {
        matches!(self, Self::Of { unread: true, .. })
    }

    /// Those of the chats of `chats` that share. With a list that can't be read,
    /// no side chat does.
    fn among(config: &Config, chats: Option<Result<Vec<Listed>, String>>) -> Self {
        let here = crate::said::chat_of(config).to_owned();
        let mut others = BTreeSet::new();
        let mut unread = false;
        let apart = config.memory.own.is_some();
        if !apart {
            others.insert(String::from(MAIN));
            match chats {
                Some(Ok(chats)) => others.extend(
                    chats
                        .into_iter()
                        .filter(|chat| chat.memory == ChatMemory::Shared)
                        .map(|chat| chat.id),
                ),
                Some(Err(error)) => {
                    unread = true;
                    tracing::error!(%error, "which side chats share can't be read: no other's messages are found");
                }
                None => {}
            }
        }
        Self::Of {
            here,
            apart,
            others,
            unread,
        }
    }

    /// Whether `message` is one of them.
    #[must_use]
    pub fn has(&self, message: &Message) -> bool {
        let of_its_own = match self {
            Self::All => true,
            Self::Of { here, apart, .. } => *apart && *here == message.chat,
        };
        of_its_own || (!message.apart && self.has_chat(&message.chat))
    }

    /// Whether what `chat` says is, where nothing says when it was said.
    #[must_use]
    pub fn has_chat(&self, chat: &str) -> bool {
        match self {
            Self::All => true,
            Self::Of { here, others, .. } => here == chat || others.contains(chat),
        }
    }
}

/// The side chats there are: none where the operator gave the conversation no
/// store.
fn listed(config: &Config, keys: &dyn OpensStores) -> Option<Result<Vec<Listed>, String>> {
    ConversationStore::of(config, keys).map(|store| store.side_chats())
}

/// Whether what the owner writes in the chat `config` is of is written apart:
/// its run is a separate chat's, or the chat is separate now. One that can't
/// be told is.
#[must_use]
pub(crate) fn is_apart(config: &Config, keys: &dyn OpensStores) -> bool {
    config.memory.own.is_some()
        || crate::chat_reach::is_separate(config, keys, config.scheduler.side_chat.as_deref())
}
