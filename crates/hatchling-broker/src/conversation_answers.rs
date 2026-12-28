//! What the agent answered to one of the owner's earlier messages (#1494), for
//! a search in another of their chats to give a piece of beside the message.
//!
//! No entry says which exchange a message was sent in, so its answer is looked
//! for each time, by what both hold. **The threat is the wrong one:** an answer
//! to something else, one the owner did away with, or one they were told stays
//! in its chat. So there's one only when all of this holds:
//!
//! - **The message's conversation is the one open in its chat**
//!   ([`super::open`]): no other's answers are kept.
//! - **One exchange there has the message in it,** and no other message of that
//!   conversation says the same, or was cut short as it was kept and is in that
//!   exchange too. "Go on" sent twice may have been answered once, and nothing
//!   tells which of the two it was. One that was never kept, as when it held a
//!   secret, leaves no trace to tell.
//! - **The exchange isn't passed over** ([`super::open::Open::skips`]): no
//!   message of it was deleted, and neither side says a memory the owner forgot.
//! - **It isn't from while a side chat was kept separate** (WO-082,
//!   [`super::given`]).
//!
//! What can't be read is an error, never no answer: a damaged exchange may be
//! the message's. Who may read that chat, and which model server the answer may
//! go to, isn't looked at here: whoever asks does.
//!
//! **An answer isn't the owner's word, and may be a page's.** A run that's
//! given any of it is marked first ([`Answer::mark`]).

use hatchling_vault::OpensStores;

use super::said::{MAIN, Message, Read};
use super::{Config, ConversationStore, PoisonError, STORE, slot};

/// What the agent answered to a message.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    /// The number of its exchange, in its chat.
    pub(crate) number: u64,
    /// All it says.
    pub(crate) text: String,
    /// Whether its conversation has read from outside, or was sent a file.
    pub(crate) tainted: bool,
    /// The model server it came from, as a `host:port`: none when that isn't
    /// known.
    pub(crate) server: Option<String>,
}

impl std::fmt::Debug for Answer {
    /// Which it is, never what it says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("number", &self.number)
            .field("tainted", &self.tainted)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

impl Answer {
    /// Marks the run in `cell`, whose own `config` is, as one that read from
    /// outside when this answer's conversation had: before it's given any of
    /// it.
    ///
    /// Its conversation is marked on the disk first. Should Hatchling stop
    /// right after, what the run then says isn't taken for clean.
    ///
    /// # Errors
    ///
    /// Why it can't be: then the run isn't to be given it.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the search that gives answers comes next (#1494)")
    )]
    pub(crate) fn mark(
        &self,
        config: &Config,
        keys: &dyn OpensStores,
        cell: &str,
    ) -> Result<(), String> {
        if !self.tainted {
            return Ok(());
        }
        let (hub, sent_in) = crate::follow_ups::sent_in(cell)
            .ok_or_else(|| String::from("the run isn't one of a chat's"))?;
        if let Some(store) = ConversationStore::of(config, keys) {
            store.taint_if(|| crate::said::is_open(&hub, sent_in))?;
        }
        crate::conversation_taint::read_answer(cell);
        Ok(())
    }
}

impl ConversationStore<'_> {
    /// What the agent answered to `message`, in the chat that was sent in,
    /// whichever chat this store is of: none when it isn't kept, or isn't to be
    /// given ([`self`]). `read` is every message of the owner's, with none left
    /// out, as the search that found this one read them: only those kept since
    /// are read here.
    ///
    /// The store is locked only while it's read, and the owner may delete or
    /// forget something right after: ask again just before any of it is given.
    ///
    /// # Errors
    ///
    /// Why it can't be told, never what's said: something doesn't read, or more
    /// than one may be the message's.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the search that gives answers comes next (#1494)")
    )]
    pub(crate) fn answer_to(
        &self,
        message: &Message,
        read: &Read,
    ) -> Result<Option<Answer>, String> {
        let chat = self.beside((message.chat != MAIN).then(|| message.chat.clone()));
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = chat.vault()?;
        let Some(index) = Self::read_index(&vault)? else {
            return Ok(None);
        };
        if index.kept == 0 {
            return Ok(None);
        }
        let open = chat.open_beside(&vault, &index)?;
        let Some((open, talk)) = open.and_then(|open| open.talk.map(|talk| (open, talk))) else {
            return Err(String::from("which conversation is open can't be told"));
        };
        if talk.number != message.conversation {
            return Ok(None);
        }
        let mut found = None;
        for number in index.next.saturating_sub(index.kept)..index.next {
            let [user, assistant] = Self::sides(slot(number, index.slots));
            let user = Self::read_side(&vault, &user)?;
            if message.is_in(&user) && found.replace((number, user, assistant)).is_some() {
                return Err(String::from("two exchanges may be the message's"));
            }
        }
        let Some((number, user, assistant)) = found else {
            return Ok(None);
        };
        if message.apart || open.skips(number) || !chat.may_give(&vault, &index, number)? {
            return Ok(None);
        }
        let is_twin = |other: &Message| {
            other.id != message.id
                && other.chat == message.chat
                && other.conversation == message.conversation
                && (message.is_in(&other.text) || (other.cut.is_some() && other.is_in(&user)))
        };
        let since = chat.said().since(read)?;
        if read.messages.iter().chain(&since).any(is_twin) {
            return Err(String::from("the exchange may be another message's"));
        }
        Ok(Some(Answer {
            number,
            text: Self::read_side(&vault, &assistant)?,
            tainted: index.tainted,
            server: Some(Self::server_of(&index, number)).filter(|server| !server.is_empty()),
        }))
    }
}

#[cfg(test)]
#[path = "conversation_answers_tests.rs"]
mod tests;
