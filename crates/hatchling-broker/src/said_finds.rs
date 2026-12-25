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
    },
}

impl Finds {
    /// Those the run `config` is of finds now, as the list of side chats says
    /// in the store `keys` opens. With one that can't be read, no side chat
    /// shares.
    #[must_use]
    pub fn of(config: &Config, keys: &dyn OpensStores) -> Self {
        let here = crate::said::chat_of(config).to_owned();
        let mut others = BTreeSet::new();
        let apart = config.memory.own.is_some();
        if !apart {
            others.insert(String::from(MAIN));
            match ConversationStore::of(config, keys).map(|store| store.side_chats()) {
                Some(Ok(chats)) => others.extend(
                    chats
                        .into_iter()
                        .filter(|chat| chat.memory == ChatMemory::Shared)
                        .map(|chat| chat.id),
                ),
                Some(Err(error)) => {
                    tracing::error!(%error, "which side chats share can't be read: no other's messages are found");
                }
                None => {}
            }
        }
        Self::Of {
            here,
            apart,
            others,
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

/// Whether what the owner writes in the chat `config` is of is written apart:
/// its run is a separate chat's, or the chat is separate now. One that can't
/// be told is.
#[must_use]
pub(crate) fn is_apart(config: &Config, keys: &dyn OpensStores) -> bool {
    config.memory.own.is_some()
        || crate::chat_reach::is_separate(config, keys, config.scheduler.side_chat.as_deref())
}
