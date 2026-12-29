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
//! the message's, and a damaged page of messages may have one that says the
//! same. Only where it can't have one of that conversation is it passed over
//! ([`Talks`]): a page damaged for good would keep every answer back. Who may read that chat, and which model server the answer may
//! go to, isn't looked at here: whoever asks does.
//!
//! **An answer isn't the owner's word, and may be a page's.** A run that's
//! given any of it is marked first ([`Answer::mark`]).

use std::collections::BTreeMap;

use hatchling_vault::OpensStores;

use super::said::{MAIN, Message, Read};
use super::side::Listed;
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

/// What a search found, as it all stands while the store is locked.
pub(crate) struct AtOnce {
    /// The messages that are kept still, and that a run may be given.
    pub(crate) messages: Vec<Message>,
    /// What was answered to each message that was asked about, in their order.
    pub(crate) answers: Vec<Result<Option<Answer>, String>>,
    /// The side chats there are, those being removed too.
    pub(crate) chats: Result<Vec<Listed>, String>,
}

/// The messages of the last conversation of each chat, as a search read them:
/// what tells whose an answer is, as only the open one's are kept.
#[derive(Default)]
pub(crate) struct Talks {
    /// Each by its chat.
    last: BTreeMap<String, Last>,
    /// Every message numbered lower was looked for.
    next: u64,
    /// The first number after the last page that couldn't be read, and when
    /// the message there was sent, if there's one.
    lost: Option<(u64, Option<i64>)>,
}

/// The last conversation of a chat.
struct Last {
    number: u64,
    said: Vec<Message>,
    /// The number of the last message of an earlier one before those.
    before: Option<u64>,
}

impl Talks {
    /// Those of the chats `of` says, of `read`: every message of the owner's,
    /// with none left out.
    pub(crate) fn of(read: &Read, of: impl Fn(&str) -> bool) -> Self {
        let asked = || read.messages.iter().filter(|message| of(&message.chat));
        let mut last: BTreeMap<String, Last> = BTreeMap::new();
        for message in asked() {
            let talk = last.entry(message.chat.clone()).or_insert(Last {
                number: 0,
                said: Vec::new(),
                before: None,
            });
            talk.number = talk.number.max(message.conversation);
        }
        for message in asked() {
            if let Some(talk) = last.get_mut(&message.chat) {
                if message.conversation == talk.number {
                    talk.said.push(message.clone());
                } else if talk.said.is_empty() {
                    talk.before = Some(message.id);
                }
            }
        }
        let after = |lost: &u64| {
            let first = read.messages.iter().find(|message| message.id >= *lost);
            (*lost, first.map(|message| message.at))
        };
        Self {
            last,
            next: read.messages.last().map_or(0, |last| last.id + 1),
            lost: read.lost.as_ref().map(after),
        }
    }

    /// The messages `message`'s conversation has in the chat `chat` is of, when
    /// it's sure that none of them is on a page that couldn't be read. A chat's
    /// runs are given its messages one after the other, so none stands there
    /// when one of an earlier conversation comes after it, or when the chat was
    /// opened later than that.
    ///
    /// # Errors
    ///
    /// Why it isn't sure.
    fn with(&self, message: &Message, chat: &ConversationStore<'_>) -> Result<&[Message], String> {
        let talk = self.last.get(&message.chat);
        let talk = talk.filter(|talk| talk.number == message.conversation);
        let talk = talk.ok_or_else(|| String::from("its conversation wasn't looked at"))?;
        if let Some((lost, after)) = self.lost {
            let is_past = talk.before.is_some_and(|before| before >= lost);
            if !is_past
                && after
                    .zip(chat.opened_at()?)
                    .is_none_or(|(at, opened)| opened <= at)
            {
                return Err(String::from("some of its messages may not be readable"));
            }
        }
        Ok(&talk.said)
    }
}

impl ConversationStore<'_> {
    /// What the agent answered to `message`, in the chat that was sent in,
    /// whichever chat this store is of: none when it isn't kept, or isn't to be
    /// given ([`self`]). `talks` is of the messages the search that found this one
    /// read: only those kept since are read here.
    ///
    /// The store is locked only while it's read, and the owner may delete or
    /// forget something right after: ask again just before any of it is given
    /// ([`Self::at_once`]).
    ///
    /// # Errors
    ///
    /// Why it can't be told, never what's said: something doesn't read, or more
    /// than one may be the message's.
    pub(crate) fn answer_to(
        &self,
        message: &Message,
        talks: &Talks,
    ) -> Result<Option<Answer>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.answer_now(message, talks)
    }

    /// Tells `judges` of the messages numbered `ids`, and of what was answered to
    /// each of `asked` ([`Self::answer_to`]), and lets go of the held words it
    /// returns ([`Self::unhold`]). The store is locked once for all of it:
    /// nothing is deleted, forgotten or kept separate between.
    ///
    /// # Errors
    ///
    /// Why the messages can't be told.
    pub(crate) fn at_once(
        &self,
        ids: &[u64],
        asked: &[&Message],
        talks: &Talks,
        judges: impl FnOnce(AtOnce) -> Vec<String>,
    ) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let said = self.said();
        let goes = judges(AtOnce {
            messages: said.wanted(said.numbered(ids)?)?,
            answers: asked
                .iter()
                .map(|message| self.answer_now(message, talks))
                .collect(),
            chats: Self::chats_in(&self.install()?),
        });
        self.unhold_now(&goes);
        Ok(())
    }

    /// [`Self::answer_to`], the store locked.
    fn answer_now(&self, message: &Message, talks: &Talks) -> Result<Option<Answer>, String> {
        let chat = self.beside((message.chat != MAIN).then(|| message.chat.clone()));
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
        let is_twin = |other: &Message| message.is_alike(other, &user);
        let since = chat.said().since(talks.next)?;
        if talks
            .with(message, &chat)?
            .iter()
            .chain(&since)
            .any(is_twin)
        {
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
