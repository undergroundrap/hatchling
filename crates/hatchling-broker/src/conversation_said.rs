//! What the owner said, kept across conversations (WO-081): their own
//! messages, sealed in the conversation's store, until they delete them.
//!
//! A memory is made of what the agent or the nightly run took to be worth
//! keeping. What the owner says in passing is often neither, and a new
//! conversation used to be the end of it. So each message they send is kept
//! as they sent it, for a search to find (`crate::said_search`).
//!
//! - **Theirs alone.** Only [`Said::keep`] writes here, and it's called
//!   where a message of the owner's is given to a run (`crate::said`). No
//!   answer, no tool's result and no file's contents pass there, and no
//!   session op reaches this store.
//! - **One list for all the owner's chats** (WO-078), whichever a message is
//!   sent in, which it says ([`Message::chat`]): a search and the owner's page
//!   have them all. What's said of one chat alone is in that chat's entries:
//!   which conversation is open ([`super::open`]), and what's held there.
//! - **In pages,** numbered from the oldest, each one sealed entry of at
//!   most [`PAGE_BYTES`]. A message's number holds its page's, is never
//!   given twice, and finds the message without an index. There's no index
//!   of words on disk, sealed or not.
//! - **What there is, the pages say:** their names are the list of them. So
//!   a page is there or it isn't, whenever a stop comes, and nothing has to
//!   be brought in line with it after. A small list beside them has only
//!   what no page can say ([`List`]), and one that can't be read starts
//!   again: it never keeps a message from being kept or deleted.
//! - **Which conversation is open, an entry beside its index says**
//!   ([`super::open`]), and the index's one write starts it: so a message is
//!   counted in the conversation it's sent in, whenever a stop or a failure
//!   comes.
//! - **Deleting one reaches its copies in this store first**
//!   ([`Said::forget`]): the exchange it was sent in, that the memory loop
//!   hasn't read, and words of it held as somebody else's, in any chat a
//!   search gave them in. What was said in another chat isn't touched.
//! - **An answer that leaves its conversation leaves every other chat too**
//!   ([`ConversationStore::let_go_of_answers`]): the pieces of it a search gave
//!   are held there no longer than it's kept.
//! - **Deleting them all is noted before any goes, until all went**
//!   ([`super::going`]): whichever step of it fails, no later run is given
//!   one of them or learns from it, and the owner can finish it.
//! - **At most [`PAGES`] of them,** 32 MiB: past it the oldest goes, and the
//!   owner's page says since when they're there.
//! - **What can't be read is said to be unreadable,** never passed over in
//!   silence: a page that doesn't open or decode, or one missing between two
//!   others. The rest is still found, and the chat still answers.
//! - **No word of a message is in an error or a log line here.**

use std::cell::LazyCell;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use hatchling_vault::OpensStores;
use serde::{Deserialize, Serialize};

use super::aside::Goes;
use super::at_work::Says;
use super::open::{Open, Talk};
use super::{ConversationStore, Entries, HELD_WORDS, HeldWords, Index, STORE, Unread, side};
use crate::Config;
use crate::app_stream::AppStream;

/// The chat a message is said to be of when it's the main one.
pub const MAIN: &str = "";

/// The stores whose list started again, and whose owner hasn't been told
/// yet ([`Said::take_healed`]).
static HEALED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The most bytes a page holds, as it's written: an entry's.
pub const PAGE_BYTES: usize = hatchling_core::MAX_SECRET_BYTES;

/// The most pages kept: 32 MiB of them.
pub const PAGES: usize = 1024;

/// How many numbers a page has for its messages.
const NUMBERS: u64 = 1024;

/// What says a memory the owner forgot, and in which chats it's to go.
#[derive(Clone, Copy)]
struct Forgets<'a> {
    says: &'a Says,
    of: &'a dyn Fn(&str) -> bool,
}

/// The entry of the list. Not `said` alone: what the store keeps in parts
/// ([`ConversationStore::part`]) has `said-1` as its second, a page.
const LIST: &str = "said-list";

/// What a page's name starts with, before its number.
const PAGE: &str = "said-";

/// A message of the owner's, as it's kept.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    /// Its number: its page's, times [`NUMBERS`], and its own in it.
    #[serde(rename = "n")]
    pub id: u64,
    /// When it was given to a run, in Unix seconds.
    pub at: i64,
    /// The conversation it was sent in, counted in its chat.
    #[serde(rename = "in")]
    pub conversation: u64,
    /// The chat it was sent in: empty for the main one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chat: String,
    /// Whether that chat was kept separate then (WO-082): no other finds it
    /// again, whatever the chat shares since ([`crate::said_finds`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
    /// The model server it went to, as a `host:port`: empty when that isn't
    /// known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    /// Whether its words may be somebody else's, as it was when it was
    /// kept: a paste's, a quote's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marked: bool,
    /// Whether it was said in a call: its words are what a speech program made
    /// of what it heard.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoken: bool,
    /// Where its middle was left out, in bytes of `text`, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<usize>,
    /// What it says, or its start and its end.
    pub text: String,
}

impl Message {
    /// What it says up to where it was cut short, if it was.
    #[must_use]
    pub fn start(&self) -> &str {
        self.cut
            .and_then(|at| self.text.get(..at))
            .unwrap_or(&self.text)
    }

    /// Whether `said`, all the owner said in an exchange, is it, or has it
    /// among the messages it's made of, which stand with an empty line
    /// between ([`crate::chat_run`]).
    #[must_use]
    pub fn is_in(&self, said: &str) -> bool {
        self.place_in(said).is_some()
    }

    /// Where it begins in `said`, when it's in it.
    fn place_in(&self, said: &str) -> Option<usize> {
        place_of(self.start(), said, self.cut.is_some())
    }

    /// What else is said in `said`, all the owner said in an exchange, when it's
    /// in it: nothing, when it's all there is.
    #[must_use]
    pub fn out_of(&self, said: &str) -> Option<String> {
        let at = self.place_in(said)?;
        let from = at + self.start().len();
        // Of one kept without its middle, up to where its end stands: at the
        // very end when it began at the very start, and else at the first place
        // where a message can end, since one may say its end more than once.
        let end = self.cut.map_or(Some(from), |cut| {
            let tail = self.text.get(cut..)?.strip_prefix(crate::said::LEFT_OUT)?;
            let after = said.get(from..)?;
            if at == 0 && after.ends_with(tail) {
                return Some(said.len());
            }
            let ends = |end: &usize| {
                let rest = said.get(*end..).unwrap_or_default();
                rest.is_empty() || rest.starts_with("\n\n")
            };
            after
                .match_indices(tail)
                .map(|(found, _)| from + found + tail.len())
                .find(ends)
        });
        Some(around(said, at, end.unwrap_or(said.len())))
    }

    /// Whether the exchange in which the owner said `user`, and that has this
    /// message in it, may be `other`'s: that's of the same conversation, and
    /// may say the same.
    pub(super) fn is_alike(&self, other: &Self, user: &str) -> bool {
        other.id != self.id
            && other.chat == self.chat
            && other.conversation == self.conversation
            && (self.is_in(&other.text) || (other.cut.is_some() && other.is_in(user)))
    }

    /// Whether `held`, words held as somebody else's, are of it: a passage
    /// of it a search gave, or all of it, as it was sent.
    #[must_use]
    pub fn gave(&self, held: &str) -> bool {
        let held = bare(held);
        !held.is_empty()
            && (self.text.contains(held) || (self.cut.is_some() && held.starts_with(self.start())))
    }
}

/// Where `message` begins in `said`, all the owner said in an exchange, when it's
/// one of those that's made of; `cut`, `message` is only its start.
fn place_of(message: &str, said: &str, cut: bool) -> Option<usize> {
    if message.trim().is_empty() {
        return None;
    }
    let stands = |at: &usize| {
        let before = said.get(..*at).unwrap_or_default();
        let after = said.get(at + message.len()..).unwrap_or_default();
        (before.is_empty() || before.ends_with("\n\n"))
            && (cut || after.is_empty() || after.starts_with("\n\n"))
    };
    said.match_indices(message).map(|(at, _)| at).find(stands)
}

/// What `said` says around what stands from `at` to `end`, as messages stand in
/// it: with an empty line between.
fn around(said: &str, at: usize, end: usize) -> String {
    let before = said.get(..at).unwrap_or_default();
    let before = before.strip_suffix("\n\n").unwrap_or(before);
    let after = said.get(end..).unwrap_or_default();
    let after = after.strip_prefix("\n\n").unwrap_or(after);
    let between = if before.is_empty() || after.is_empty() {
        ""
    } else {
        "\n\n"
    };
    format!("{before}{between}{after}")
}

/// What else is said in `said`, all the owner said in an exchange, when
/// `message` is in it ([`Message::out_of`]).
pub(crate) fn without(said: &str, message: &str) -> Option<String> {
    let at = place_of(message, said, false)?;
    Some(around(said, at, at + message.len()))
}

/// `held`, words held as somebody else's, without what stands for the rest of
/// the text a search gave them of.
fn bare(held: &str) -> &str {
    held.trim_matches(crate::said_rank::REST).trim()
}

/// Whether `held` is a piece of `text`, as a search gives one.
fn is_piece(text: &str, held: &str) -> bool {
    let held = bare(held);
    !held.is_empty() && text.contains(held)
}

impl std::fmt::Debug for Message {
    /// Which it is, never what it says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Message")
            .field("id", &self.id)
            .field("marked", &self.marked)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// A message to keep, as [`Said::keep`] is given it.
#[derive(Clone, Copy)]
pub struct New<'t> {
    /// The chat it was sent in: empty for the main one.
    pub chat: &'t str,
    /// Whether that chat is kept separate (WO-082).
    pub apart: bool,
    /// When it was given to a run, in Unix seconds.
    pub at: i64,
    /// The model server it went to, when that's known.
    pub to: Option<&'t str>,
    /// Whether its words may be somebody else's.
    pub marked: bool,
    /// Whether it was said in a call.
    pub spoken: bool,
    /// Where its middle was left out of `text`.
    pub cut: Option<usize>,
    /// What's kept of it.
    pub text: &'t str,
}

impl std::fmt::Debug for New<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("New")
            .field("marked", &self.marked)
            .field("bytes", &self.text.len())
            .finish_non_exhaustive()
    }
}

/// One page: its messages, the oldest first, and the number its next has,
/// which one deleted leaves as it is.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    next: u64,
    said: Vec<Message>,
}

/// What no page can say.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    /// The least number a new page may have, so that none is given twice.
    next: u64,
    /// Whether the oldest went, for want of room.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    full: bool,
}

/// What's kept, as it was read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Read {
    /// The messages, the oldest first.
    pub messages: Vec<Message>,
    /// Whether some couldn't be read.
    pub unread: bool,
    /// The first number after the newest of those, when every page was asked
    /// for: the messages from there on are all here.
    pub(super) lost: Option<u64>,
}

/// How a deletion went.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Gone {
    /// How many messages went.
    pub messages: usize,
    /// Whether some couldn't be read, so one that should have gone may
    /// still be there.
    pub unread: bool,
    /// Whether that's so of a page that's on the disk, which may be read
    /// later: not of one that's missing.
    pub waits: bool,
    /// Whether what's left may be of the conversation deleted, where it
    /// began not being known: messages, or exchanges the memory loop hasn't
    /// read.
    pub maybe: bool,
}

/// What a deletion found to delete, before it does.
#[derive(Default)]
struct Found {
    /// The messages that go.
    go: Vec<Message>,
    /// Each message with a lower number was looked at.
    next: u64,
    /// Whether some couldn't be read.
    unread: bool,
}

/// What was looked at before the store is locked to count conversations, or
/// to delete what was written in one.
#[derive(Default)]
pub(super) struct Ahead {
    /// The conversation open, when that's noted.
    of: Option<u64>,
    /// The last one a message looked at was sent in.
    last: Option<u64>,
    /// The messages of the one open, and how far it looked.
    found: Found,
}

impl Ahead {
    /// The messages it looked at that go with conversation `ended`: as if
    /// it had looked at none, when it can't tell which those are.
    fn found_of(self, ended: u64) -> Found {
        // One past each it looked at has no message among them.
        let past = self.last.is_none_or(|last| last < ended);
        if self.of == Some(ended) {
            self.found
        } else if past {
            Found {
                go: Vec::new(),
                ..self.found
            }
        } else {
            Found::default()
        }
    }
}

/// The owner's own messages, in the conversation's sealed store: of every
/// chat, so it's the main chat's store, whose names are the install's.
#[derive(Debug)]
pub struct Said<'k>(ConversationStore<'k>);

/// The name of page `page`.
fn page_name(page: u64) -> String {
    format!("{PAGE}{page}")
}

impl<'k> Said<'k> {
    /// The messages `config` has the broker keep, opened with `keys`, of
    /// every chat, whichever `config` answers: none when the operator gave
    /// the conversation no store.
    #[must_use]
    pub fn of(config: &'k Config, keys: &'k dyn OpensStores) -> Option<Self> {
        ConversationStore::of_main(config, keys).map(Self)
    }

    /// The store of `chat`, one a message says it was sent in.
    fn of_chat(&self, chat: &str) -> ConversationStore<'_> {
        self.0.beside((chat != MAIN).then(|| chat.to_owned()))
    }

    /// The store of each chat something is there of, the main one first: a
    /// side chat's by its entries' names, so none is left out while the list
    /// of them can't be read, or while it's being removed.
    fn chats(&self) -> Result<Vec<ConversationStore<'_>>, String> {
        let names = self.names()?;
        let sides: BTreeSet<&str> = names.iter().filter_map(|name| side::id_in(name)).collect();
        Ok(std::iter::once(MAIN)
            .chain(sides)
            .map(|chat| self.of_chat(chat))
            .collect())
    }

    /// The store of each chat but `chat` that holds words as somebody else's,
    /// likewise by its entries' names: looked for as every turn of a long
    /// conversation is kept, so a chat with none isn't opened for it.
    fn others_that_hold(&self, chat: &str) -> Result<Vec<ConversationStore<'_>>, String> {
        let names = self.names()?;
        let holds = |name: &String| match name.strip_suffix(HELD_WORDS)? {
            "" => Some(self.of_chat(MAIN)),
            _ => side::id_in(name).map(|side| self.of_chat(side)),
        };
        let mut hold: Vec<_> = names.iter().filter_map(holds).collect();
        hold.retain(|other| other.chat() != chat);
        Ok(hold)
    }

    /// The names of the store's entries.
    fn names(&self) -> Result<Vec<String>, String> {
        crate::vault_access::stored_names(self.0.root)
            .map_err(|_| String::from("the chats' entries can't be listed"))
    }

    /// Keeps `new`, sent `ago` conversations before the one open now, if
    /// `may` says so with the store locked: the owner may have turned
    /// keeping off, or deleted that conversation, since. Its number, if it
    /// was kept.
    ///
    /// # Errors
    ///
    /// Why it can't be kept, never what it says.
    pub fn keep(
        &self,
        new: &New<'_>,
        may: impl FnOnce() -> bool,
        ago: impl FnOnce() -> u64,
    ) -> Result<Option<u64>, String> {
        let ahead = self.ahead(new.chat, false);
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !may() {
            return Ok(None);
        }
        let vault = self.0.vault()?;
        let pages = self.pages()?;
        let mut list = self.list_or_new(&vault, &pages)?;
        // One that can't be read is left as it is: the next message starts
        // another.
        let newest = pages.last().map(|at| (*at, Self::judged(&vault, *at)));
        let next = Self::past_page(newest.as_ref());
        // Which conversation of its chat it's sent in, that chat's own
        // entries say.
        let its = self.of_chat(new.chat);
        let own = its.vault()?;
        let index = ConversationStore::index_or_new(&own)?;
        // The main chat's says how far a deletion of all reaches in the
        // messages, whichever chat this one is sent in. A side chat's own is
        // given its end with its next exchange.
        ConversationStore::bound_going(
            &vault,
            || ConversationStore::index_or_new(&vault).map(|index| index.next),
            || match &newest {
                // It may read again and take more: an end past it would hide
                // those.
                Some((_, Err(unread))) if unread.may_pass => Err(unread.why.clone()),
                _ => Ok(Some(next)),
            },
        )?;
        let noted = its.open_beside(&own, &index)?;
        let mut open = noted.unwrap_or_else(|| Open::of(&index));
        let counted = open.talk;
        let talk = counted.unwrap_or_else(|| Self::first_talk(&vault, &pages, new.chat, &ahead));
        let conversation = talk.number.saturating_sub(ago());
        if talk.gone.is_some_and(|gone| conversation <= gone) {
            return Ok(None);
        }
        // Before the message: one kept is always in a conversation counted.
        if counted.is_none() {
            open.talk = Some(talk);
            its.drop_deleted(&own, &mut open)?;
            its.write_open(&own, &open)?;
        }
        let message = |id| Message {
            id,
            at: new.at,
            conversation,
            chat: new.chat.to_owned(),
            apart: new.apart,
            to: new.to.unwrap_or_default().to_owned(),
            marked: new.marked,
            spoken: new.spoken,
            cut: new.cut,
            text: new.text.to_owned(),
        };
        if let Some((number, Ok(mut page))) = newest {
            let id = next;
            page.said.push(message(id));
            page.next += 1;
            let bytes = Self::encoded(&page)?;
            if page.next <= NUMBERS && bytes.len() <= PAGE_BYTES {
                ConversationStore::write(&vault, &page_name(number), bytes)?;
                return Ok(Some(id));
            }
        }
        let number = Self::after(&pages, &list);
        let id = number * NUMBERS;
        let page = Page {
            next: 1,
            said: vec![message(id)],
        };
        // The list first: one that couldn't be written has let none go.
        let over = (pages.len() + 1).saturating_sub(PAGES);
        list.next = number;
        list.full |= over > 0;
        Self::write_list(&vault, &list)?;
        ConversationStore::write(&vault, &page_name(number), Self::encoded(&page)?)?;
        for old in pages.into_iter().take(over) {
            ConversationStore::remove(&vault, &page_name(old))?;
        }
        Ok(Some(id))
    }

    /// Every message kept, the oldest first. The store is locked for one
    /// page at a time, so a message sent meanwhile waits for one at most.
    ///
    /// # Errors
    ///
    /// Why none could be read at all.
    pub fn read(&self) -> Result<Read, String> {
        let locked = || STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let pages = {
            let _serial = locked();
            self.pages()?
        };
        if pages.is_empty() {
            return Ok(Read::default());
        }
        let vault = self.0.vault()?;
        let lost = after_missing(&pages);
        let mut read = Read {
            messages: Vec::new(),
            unread: lost.is_some(),
            lost,
        };
        for number in pages {
            let _serial = locked();
            match Self::page(&vault, number) {
                Ok(mut page) => read.messages.append(&mut page.said),
                // Deleted since it was listed.
                Err(_) if !self.pages()?.contains(&number) => {}
                Err(error) => {
                    read.unread = true;
                    read.lost = read.lost.max(Some((number + 1) * NUMBERS));
                    tracing::warn!(%error, "some of the owner's earlier messages can't be read");
                }
            }
        }
        Ok(read)
    }

    /// The newest messages numbered below `before`, the oldest first: at
    /// least `bytes` of what they say, or all there are.
    ///
    /// # Errors
    ///
    /// Why none could be read at all.
    pub fn read_before(&self, before: u64, bytes: usize) -> Result<Read, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let pages = self.pages()?;
        let vault = self.0.vault()?;
        let mut read = Read {
            messages: Vec::new(),
            unread: missing(&pages),
            lost: None,
        };
        let mut had = 0;
        for number in pages.into_iter().rev() {
            if number > before / NUMBERS {
                continue;
            }
            if had >= bytes {
                break;
            }
            let Ok(mut page) = Self::page(&vault, number) else {
                read.unread = true;
                continue;
            };
            page.said.retain(|message| message.id < before);
            had += page
                .said
                .iter()
                .map(|message| message.text.len())
                .sum::<usize>();
            page.said.append(&mut read.messages);
            read.messages = page.said;
        }
        Ok(read)
    }

    /// The messages numbered `next` and past it, the store locked.
    ///
    /// # Errors
    ///
    /// Why it can't be told what those are: some can't be read.
    pub(super) fn since(&self, next: u64) -> Result<Vec<Message>, String> {
        let mut pages = self.pages()?;
        pages.retain(|page| *page >= next / NUMBERS);
        if missing(&pages) {
            return Err(String::from("some of the owner's messages aren't there"));
        }
        let vault = self.0.vault()?;
        let mut since = Vec::new();
        for number in pages {
            let said = Self::page(&vault, number)?.said.into_iter();
            since.extend(said.filter(|message| message.id >= next));
        }
        Ok(since)
    }

    /// Whether the oldest messages went, for want of room.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub fn full(&self) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let list = self.list_or_new(&self.0.vault()?, &self.pages()?)?;
        Ok(list.full)
    }

    /// The messages numbered `ids` that are still kept.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub fn get(&self, ids: &[u64]) -> Result<Vec<Message>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.numbered(ids)
    }

    /// [`Self::get`], the store locked.
    pub(super) fn numbered(&self, ids: &[u64]) -> Result<Vec<Message>, String> {
        let pages = self.pages()?;
        let vault = self.0.vault()?;
        let mut there = Vec::new();
        let mut of: Vec<u64> = ids.iter().map(|id| id / NUMBERS).collect();
        of.sort_unstable();
        of.dedup();
        for number in of.into_iter().filter(|number| pages.contains(number)) {
            let said = Self::page(&vault, number)?.said.into_iter();
            there.extend(said.filter(|message| ids.contains(&message.id)));
        }
        Ok(there)
    }

    /// Whether the list started again since this was last asked: the owner
    /// is told, since whether their oldest messages went isn't known after.
    #[must_use]
    pub fn take_healed(&self) -> bool {
        let mut healed = HEALED.lock().unwrap_or_else(PoisonError::into_inner);
        let before = healed.len();
        healed.retain(|root| root != self.0.root);
        healed.len() < before
    }

    /// Deletes every message `gone` says so of, whole and for good, with
    /// what there is of it in this store besides: the exchange it was sent
    /// in, when the memory loop hasn't read that, and its words held as
    /// somebody else's.
    ///
    /// Those go first: a stop part way leaves a message that's still
    /// listed, to delete again, never a copy nobody sees.
    ///
    /// The store isn't locked while `gone` looks through the messages: 32
    /// MiB of them would keep the chat waiting. A message never changes and
    /// its number is never given again, so all that may have moved meanwhile
    /// is that some went, or came. Those that came are looked at once it's
    /// locked, before any is deleted.
    ///
    /// # Errors
    ///
    /// Why it couldn't be done: some may have gone.
    pub fn forget(&self, gone: impl FnMut(&Message) -> bool) -> Result<Gone, String> {
        self.forget_all_that(gone, None)
    }

    /// [`Self::forget`], and the exchanges the memory loop hasn't read, of
    /// any chat `of` says, in which what the owner said, or what the agent
    /// answered, is said by `says` to go too: one whose message was never kept
    /// says a memory they forgot as well, and so does an answer to one that
    /// only asked. `says` is held for as long as the run at work is.
    ///
    /// # Errors
    ///
    /// Why it couldn't be done: some may have gone.
    pub fn forget_what_says(
        &self,
        gone: impl FnMut(&Message) -> bool,
        says: impl Fn(&str) -> bool + Send + Sync + 'static,
        of: &dyn Fn(&str) -> bool,
    ) -> Result<Gone, String> {
        let says: Says = Arc::new(says);
        self.forget_all_that(gone, Some(Forgets { says: &says, of }))
    }

    fn forget_all_that(
        &self,
        mut gone: impl FnMut(&Message) -> bool,
        says: Option<Forgets<'_>>,
    ) -> Result<Gone, String> {
        let found = self.look(&self.0.vault()?, &mut gone)?;
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.forget_found(found, &mut gone, says)
    }

    /// The messages `goes` says so of, looked at a page at a time, the store
    /// locked for as long as one is read.
    ///
    /// # Errors
    ///
    /// Why none could be read at all.
    fn look(
        &self,
        vault: &Entries<'_>,
        goes: &mut dyn FnMut(&Message) -> bool,
    ) -> Result<Found, String> {
        let locked = || STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let pages = {
            let _serial = locked();
            self.pages()?
        };
        let mut found = Found::default();
        for number in pages {
            let read = {
                let _serial = locked();
                match Self::page(vault, number) {
                    Ok(page) => Some(page),
                    // Deleted since it was listed.
                    Err(_) if !self.pages()?.contains(&number) => continue,
                    Err(_) => None,
                }
            };
            let Some(page) = read else {
                found.unread = true;
                found.next = (number + 1) * NUMBERS;
                continue;
            };
            found.next = number * NUMBERS + page.next;
            found
                .go
                .extend(page.said.into_iter().filter(|message| goes(message)));
        }
        Ok(found)
    }

    /// What keeping a message of `chat`, or a new conversation in it, has to
    /// look through every message for, looked at before the store is locked:
    /// 32 MiB of them would keep the chat waiting. That's which conversation
    /// is open, when it isn't noted, and what was written in it, when that
    /// `goes`. What came meanwhile is looked at once it's locked, and all of
    /// it when this couldn't.
    pub(super) fn ahead(&self, chat: &str, goes: bool) -> Ahead {
        let Ok(vault) = self.0.vault() else {
            return Ahead::default();
        };
        let its = self.of_chat(chat);
        let noted = its.vault().and_then(|own| {
            let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
            let index = ConversationStore::index_or_new(&own)?;
            its.open_beside(&own, &index)
        });
        let Ok(noted) = noted else {
            return Ahead::default();
        };
        let of = noted.and_then(|open| open.talk).map(|talk| talk.number);
        if of.is_some() && !goes {
            return Ahead::default();
        }
        let mut last = None;
        let found = self.look(&vault, &mut |message| {
            if message.chat != chat {
                return false;
            }
            last = last.max(Some(message.conversation));
            of == Some(message.conversation)
        });
        found.map_or_else(|_| Ahead::default(), |found| Ahead { of, last, found })
    }

    /// Deletes every message of the side chat `chat`: what deleting a chat
    /// does with what the owner wrote in it. Called once its last run has
    /// ended, since a run may still be given one until then, and before its
    /// entries go: this may note something in them.
    ///
    /// # Errors
    ///
    /// Why it couldn't be done: some may have gone.
    pub fn forget_chat(&self, chat: &str) -> Result<Gone, String> {
        self.forget(|message| message.chat == chat)
    }

    /// Whether words are still in the store, of any chat, that [`Said::clear`]
    /// would take though none is listed: what it couldn't take when it was last asked,
    /// or of an earlier conversation that couldn't be cleared as it ended. So
    /// too when it can't be told.
    #[must_use]
    pub fn leaves_some(&self) -> bool {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let some = |chat: &ConversationStore<'_>| {
            let vault = chat.vault()?;
            let unfinished = ConversationStore::going(&vault)?.is_some();
            Ok(unfinished || !chat.left_behind(&vault)?.is_empty())
        };
        let left: Result<Vec<bool>, String> = self
            .chats()
            .and_then(|chats| chats.iter().map(some).collect());
        left.map_or_else(
            |error| {
                tracing::warn!(%error, "whether words that should have gone are still there can't be told");
                true
            },
            |left| left.contains(&true),
        )
    }

    /// Of `messages`, those a run may still be given: none that was to go
    /// when the owner last deleted them all, though it's still there.
    ///
    /// # Errors
    ///
    /// Why it can't be told: then a run is given none.
    pub fn still_wanted(&self, messages: Vec<Message>) -> Result<Vec<Message>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        self.wanted(messages)
    }

    /// [`Self::still_wanted`], the store locked.
    pub(super) fn wanted(&self, mut messages: Vec<Message>) -> Result<Vec<Message>, String> {
        if let Some(going) = ConversationStore::going(&self.0.vault()?)? {
            messages.retain(|message| !going.covers(message.id));
        }
        Ok(messages)
    }

    /// Deletes them all, read or not, with every exchange the memory loop
    /// hasn't read, every word held, and what couldn't be cleared of an
    /// earlier conversation as it ended: in every chat of the owner's. What
    /// won't go keeps none of the rest here.
    ///
    /// It's noted first, twice in each chat: that all is to go, until it went
    /// ([`super::going`]), and which exchanges of the conversation still open
    /// there the memory loop passes over for good. When either can't be in
    /// one of them, nothing is deleted in any.
    ///
    /// # Errors
    ///
    /// Why it couldn't all be done: some may have gone, and what's left is
    /// given to no run.
    pub fn clear(&self) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.0.vault()?;
        let messages = self.next_message(&vault);
        let note = |chat: &ConversationStore<'_>| {
            let own = chat.vault()?;
            let noted = chat.begin_going(&own, messages);
            // Tried all the same: it alone keeps the open conversation's out.
            let all = Goes {
                deleted: Some(&|_| true),
                forgotten: None,
            };
            let passed = chat.pass_over(&own, all);
            noted.and(passed)
        };
        // The main chat's whatever chats there are: it covers the messages.
        let main = note(&self.0);
        let chats = self.chats()?;
        let sides = chats.iter().filter(|chat| chat.side.is_some());
        sides.map(note).fold(main, Result::and)?;
        let clear = |chat: &ConversationStore<'_>| {
            let own = chat.vault()?;
            let left = chat.left_behind(&own);
            [
                left.and_then(|names| ConversationStore::remove_all(&own, names)),
                chat.forget_aside_from(&own, Some(0), 0).map(drop),
                ConversationStore::forget_held(&own, &|_| true),
            ]
            .into_iter()
            .fold(Ok(()), Result::and)
        };
        let cleared = chats
            .iter()
            .map(clear)
            .fold(self.clear_pages(&vault), Result::and);
        // Also when some wouldn't go: no run is given it from now on.
        self.0.on_the_stream(AppStream::unsay_all);
        cleared?;
        chats
            .iter()
            .try_for_each(|chat| ConversationStore::end_going(&chat.vault()?))
    }

    /// The number after the last there is: none when that can't be told, as
    /// when its page can't be read. That may pass, and the page take more.
    pub(super) fn next_message(&self, vault: &Entries<'_>) -> Option<u64> {
        let Some(last) = self.pages().ok()?.last().copied() else {
            return Some(0);
        };
        let page = Self::page(vault, last).ok()?;
        Some(Self::past_page(Some(&(last, Ok(page)))))
    }

    /// The number after the last of the newest page, `newest`: where that
    /// doesn't read, the first one of the page after it.
    fn past_page(newest: Option<&(u64, Result<Page, Unread>)>) -> u64 {
        newest.map_or(0, |(number, page)| {
            number * NUMBERS + page.as_ref().map_or(NUMBERS, |page| page.next)
        })
    }

    /// Deletes every page of messages, the store locked.
    fn clear_pages(&self, vault: &Entries<'_>) -> Result<(), String> {
        let pages = self.pages()?;
        let mut list = self.list_or_new(vault, &pages)?;
        if pages.is_empty() && !list.full {
            return Ok(());
        }
        // Numbers go on from where they were, and that's kept before a page
        // goes: a message asked for by its number is never another.
        list.next = Self::after(&pages, &list);
        Self::write_list(vault, &list)?;
        ConversationStore::remove_all(vault, pages.into_iter().map(page_name))?;
        if list.full {
            list.full = false;
            Self::write_list(vault, &list)?;
        }
        Ok(())
    }

    /// The numbers of the pages there are, the oldest first.
    fn pages(&self) -> Result<Vec<u64>, String> {
        let names = crate::vault_access::stored_names(self.0.root)
            .map_err(|_| String::from("the owner's earlier messages can't be listed"))?;
        let mut pages: Vec<u64> = names
            .iter()
            .filter_map(|name| name.strip_prefix(PAGE)?.parse().ok())
            .collect();
        pages.sort_unstable();
        Ok(pages)
    }

    /// The number the page after `pages` has.
    fn after(pages: &[u64], list: &List) -> u64 {
        pages
            .last()
            .map_or(list.next, |last| list.next.max(last.saturating_add(1)))
    }

    fn page(vault: &Entries<'_>, number: u64) -> Result<Page, String> {
        Self::judged(vault, number).map_err(|unread| unread.why)
    }

    /// [`Self::page`], and whether what keeps it from being read may pass.
    fn judged(vault: &Entries<'_>, number: u64) -> Result<Page, Unread> {
        let name = page_name(number);
        let lost = |why| Unread {
            why,
            may_pass: false,
        };
        let entry = vault.name(&name).map_err(lost)?;
        let page = vault.fetch(&entry).map_err(|error| Unread {
            why: format!("the conversation's {name} can't be read: {error}"),
            may_pass: !ConversationStore::never_reads(&error),
        })?;
        // Where, never what: it holds the owner's words.
        serde_json::from_slice(page.as_bytes()).map_err(|error| {
            let (kind, line, at) = (error.classify(), error.line(), error.column());
            let at = format!("{kind:?} at line {line} column {at}");
            lost(format!("the conversation's {name} is corrupt: {at}"))
        })
    }

    fn encoded(page: &Page) -> Result<Vec<u8>, String> {
        serde_json::to_vec(page)
            .map_err(|_| String::from("a page of the owner's messages doesn't encode"))
    }

    fn write_list(vault: &Entries<'_>, list: &List) -> Result<(), String> {
        ConversationStore::write_json(vault, LIST, list)
    }

    /// The list, or a new store's. One that's lost, doesn't open or doesn't
    /// decode starts again, and the owner is told ([`Self::take_healed`]):
    /// it holds no message, so it keeps none from being kept or deleted.
    fn list_or_new(&self, vault: &Entries<'_>, pages: &[u64]) -> Result<List, String> {
        let error = match ConversationStore::read_json::<List>(vault, LIST)? {
            Some(Ok(list)) => return Ok(list),
            None if pages.is_empty() => return Ok(List::default()),
            None => String::from("it isn't there"),
            Some(Err(error)) => error,
        };
        tracing::warn!(%error, "the list of the owner's earlier messages starts again");
        let list = List::default();
        Self::write_list(vault, &list)?;
        let mut healed = HEALED.lock().unwrap_or_else(PoisonError::into_inner);
        if healed.iter().all(|root| root != self.0.root) {
            healed.push(self.0.root.to_owned());
        }
        drop(healed);
        Ok(list)
    }

    /// Which conversation of `chat` the one open is, when that was never
    /// noted, or is lost: past each a message is kept of, and none is kept
    /// late for those. Where it began isn't known. The messages `ahead`
    /// looked at aren't read again.
    fn first_talk(vault: &Entries<'_>, pages: &[u64], chat: &str, ahead: &Ahead) -> Talk {
        let last = pages
            .iter()
            .filter(|page| **page >= ahead.found.next / NUMBERS)
            .filter_map(|page| Self::page(vault, *page).ok())
            .flat_map(|page| page.said)
            .filter(|message| message.chat == chat)
            .map(|message| message.conversation)
            .max()
            .max(ahead.last);
        Talk {
            number: last.map_or(0, |last| last.saturating_add(1)),
            from: None,
            gone: last,
        }
    }

    /// Deletes what was `found`, and what `goes` says so of among the
    /// messages that came after it was, the store locked, with what
    /// [`Self::forget_copies`] says there is of them besides.
    fn forget_found(
        &self,
        mut found: Found,
        goes: &mut dyn FnMut(&Message) -> bool,
        says: Option<Forgets<'_>>,
    ) -> Result<Gone, String> {
        let vault = &self.0.vault()?;
        let pages = self.pages()?;
        for number in pages.iter().filter(|page| **page >= found.next / NUMBERS) {
            match Self::page(vault, *number) {
                Ok(page) => {
                    let new = page.said.into_iter().filter(|new| new.id >= found.next);
                    found.go.extend(new.filter(|message| goes(message)));
                }
                Err(_) => found.unread = true,
            }
        }
        let went = &found.go;
        self.forget_copies(went, says)?;
        let ids: BTreeSet<u64> = went.iter().map(|message| message.id).collect();
        let of: BTreeSet<u64> = ids.iter().map(|id| id / NUMBERS).collect();
        let mut gone = Gone {
            unread: found.unread || missing(&pages),
            waits: found.unread,
            ..Gone::default()
        };
        for number in pages.iter().filter(|page| of.contains(page)) {
            let mut page = Self::page(vault, *number)?;
            let before = page.said.len();
            page.said.retain(|message| !ids.contains(&message.id));
            // Left empty, it stays: one missing is one that was lost.
            ConversationStore::write(vault, &page_name(*number), Self::encoded(&page)?)?;
            gone.messages += before - page.said.len();
            let of_page = went.iter().filter(|gone| gone.id / NUMBERS == *number);
            self.0.on_the_stream(|stream| stream.unsay(of_page));
        }
        Ok(gone)
    }

    /// Lets go of what there is in this store of the messages `went`: the
    /// exchange each was sent in, in its own chat, and its words held in any,
    /// as a search gives them there too. With `says`, the exchanges in which
    /// either side said what it says so of, in its chats, as well, and the
    /// words held there that say it. A search gives answers too (#1494), so
    /// what's held of one goes from every chat with the exchange it's of. One
    /// chat's that won't go doesn't keep another's.
    ///
    /// What's held goes before the exchanges do: after a stop between the two
    /// its answer can be read again, and what's held of it known.
    ///
    /// # Errors
    ///
    /// Why some of it couldn't go.
    fn forget_copies(&self, went: &[Message], says: Option<Forgets<'_>>) -> Result<(), String> {
        let chats = self.chats()?;
        let answers = Self::answers_that_go(&chats, went, says);
        // Where that can't be told now, the rest still goes, and the deletion
        // counts as not done.
        let (unknown, told) = match self.held_of_nothing(&chats, &answers) {
            Ok(unknown) => (unknown, Ok(())),
            Err(error) => (Vec::new(), Err(error)),
        };
        let forget_held = |chat: &ConversationStore<'_>| {
            let forgotten = says.filter(|says| (says.of)(chat.chat()));
            let goes = |held: &str| {
                went.iter().any(|message| message.gave(held))
                    || forgotten.is_some_and(|forgets| (forgets.says)(held))
                    || answers.texts.iter().any(|answer| is_piece(answer, held))
                    || unknown
                        .iter()
                        .any(|(of, unknown)| of == chat.chat() && unknown == held)
            };
            ConversationStore::forget_held(&chat.vault()?, &goes)
        };
        let held = chats.iter().map(forget_held).fold(told, Result::and);
        let all_went = held.is_ok();
        let forget_exchanges = |chat: &ConversationStore<'_>| {
            let forget = |goes: Goes<'_>| {
                let own = chat.vault()?;
                if all_went {
                    chat.forget_exchanges(&own, goes)
                } else {
                    // Neither read nor given from now on, and still there to
                    // tell what's held of it by, at the next deletion. It
                    // goes all the same where that can't be noted: the night
                    // would read it.
                    chat.pass_over(&own, goes)
                        .or_else(|_| chat.forget_exchanges(&own, goes))
                }
            };
            with_goes(chat, went, says, forget).unwrap_or(Ok(()))
        };
        // Tried whatever became of those.
        let exchanges = chats.iter().map(forget_exchanges);
        exchanges.fold(Ok(()), Result::and).and(held)
    }

    /// What was answered in the exchanges that go with the messages `went`, or
    /// with what `says` says so of. An exchange that's passed over went before,
    /// and what's held of its answer may still be there: it's among them.
    fn answers_that_go<'m>(
        chats: &[ConversationStore<'_>],
        went: &'m [Message],
        says: Option<Forgets<'_>>,
    ) -> Answers<'m> {
        let mut answers = Answers::default();
        let mut unread = false;
        // Of a chat kept separate nothing answered is given to another.
        let mut left: Vec<&Message> = went.iter().filter(|message| !message.apart).collect();
        for chat in chats {
            let passed = chat.vault().and_then(|own| chat.exchanges(&own, false));
            let passed = passed.map_or_else(|_| Vec::new(), |there| there.each);
            let answered = passed
                .into_iter()
                .filter_map(|kept| kept.sides.into_iter().nth(1)?);
            answers.texts.extend(answered);
            let read = with_goes(chat, went, says, |goes| {
                let own = chat.vault()?;
                // What the owner said to the open conversation's runs.
                let mut told = chat.said_to_run(&own);
                let there = chat.exchanges(&own, true)?;
                for kept in there.each.into_iter().filter(|kept| goes.with(&kept.sides)) {
                    if let [Some(user), Some(assistant)] = kept.sides {
                        told.extend(kept.is_open.then_some(user));
                        answers.texts.push(assistant);
                    } else {
                        unread = true;
                    }
                }
                left.retain(|message| {
                    if message.chat != chat.chat() || Some(message.conversation) != there.talk {
                        return true;
                    }
                    let said = told.iter().find(|said| message.is_in(said));
                    if !there.whole {
                        answers
                            .told
                            .extend(said.map(|said| (*message, said.clone())));
                    }
                    !there.whole && said.is_none()
                });
                Ok::<_, String>(())
            });
            if let Some(Err(error)) = read {
                tracing::warn!(%error, "what was answered to a message that's deleted can't be read");
                unread = true;
            }
        }
        answers.some_lost = unread || !left.is_empty();
        answers
    }

    /// The words held in `chats` that nothing here says whose they are, each
    /// with its chat: no message, and no answer that's still kept. What's held
    /// of an answer that can't be read any more is among them, so they go with
    /// a message whose answer can't be: the owner deleted what it may say. None
    /// when `answers` has all there were.
    ///
    /// Where no run was given anything yet, what's held is what the app put in
    /// the chat box, and no search gave it.
    ///
    /// # Errors
    ///
    /// Why it can't be told now what a chat holds.
    fn held_of_nothing(
        &self,
        chats: &[ConversationStore<'_>],
        answers: &Answers<'_>,
    ) -> Result<Vec<(String, String)>, String> {
        let mut held: Vec<(String, String)> = Vec::new();
        if !answers.some_lost && answers.told.is_empty() {
            return Ok(held);
        }
        for chat in chats {
            let words = ConversationStore::read_json::<HeldWords>(&chat.vault()?, HELD_WORDS)?;
            // Damaged ones all go by themselves ([`Self::forget_held`]).
            if let Some(Ok(there)) = words {
                if there.begun {
                    let of = |words| (chat.chat().to_owned(), words);
                    held.extend(there.words.into_iter().map(of));
                }
            }
        }
        if held.is_empty() {
            return Ok(held);
        }
        let mut pages = self.newest_first()?;
        let mut seen = Vec::new();
        if !answers.some_lost && are_alone(&answers.told, &mut pages, &mut seen) {
            return Ok(Vec::new());
        }
        for chat in chats {
            let there = chat.vault().and_then(|own| chat.exchanges(&own, true));
            let there = there.map_or_else(|_| Vec::new(), |there| there.each);
            for kept in there {
                let [_, answer] = kept.sides;
                held.retain(|(_, held)| !answer.as_ref().is_some_and(|text| is_piece(text, held)));
            }
        }
        Ok(of_none(held, seen.into_iter().chain(pages.flatten())))
    }

    /// The messages of each page, the newest page first, read as it's asked
    /// for: none for one that can't be read or isn't there.
    fn newest_first(&self) -> Result<impl Iterator<Item = Option<Vec<Message>>>, String> {
        let pages = self.pages()?;
        let vault = self.0.vault()?;
        let gap = missing(&pages).then_some(None);
        let read = move |page| Self::page(&vault, page).ok().map(|page| page.said);
        Ok(gap.into_iter().chain(pages.into_iter().rev().map(read)))
    }
}

/// What was answered in the exchanges that go with a deletion.
#[derive(Default)]
struct Answers<'m> {
    texts: Vec<String>,
    /// Whether there may be one more: the answer to a message of an earlier
    /// conversation isn't kept, and one may not read.
    some_lost: bool,
    /// The messages whose exchange was told by its words alone, with all the
    /// owner said in it: it's another's when that says the same, and theirs is
    /// lost.
    told: Vec<(&'m Message, String)>,
}

/// Those of `held`, each with its chat, that no message in `pages` gave: the
/// newest first, as a search gives those more often. No more pages are read
/// than it takes.
fn of_none(
    mut held: Vec<(String, String)>,
    mut pages: impl Iterator<Item = Vec<Message>>,
) -> Vec<(String, String)> {
    while !held.is_empty() {
        let Some(said) = pages.next() else {
            break;
        };
        held.retain(|(_, held)| !said.iter().any(|message| message.gave(held)));
    }
    held
}

/// Whether no message in `pages`, the newest first, may be the one that an
/// exchange of `told` is of in place of its own. What was read of them is added
/// to `seen`.
fn are_alone(
    told: &[(&Message, String)],
    pages: &mut impl Iterator<Item = Option<Vec<Message>>>,
    seen: &mut Vec<Vec<Message>>,
) -> bool {
    let mut left: Vec<&Message> = told.iter().map(|(message, _)| *message).collect();
    while !left.is_empty() {
        let said = match pages.next() {
            Some(Some(said)) => said,
            // It may be on this one.
            Some(None) => return false,
            None => return true,
        };
        let has_alike = |(message, user): &(&Message, String)| {
            said.iter().any(|other| message.is_alike(other, user))
        };
        let is_alone = !told.iter().any(has_alike);
        // Past where its conversation began there's none of it.
        left.retain(|message| {
            let has = |which: Ordering| {
                said.iter().any(|other| {
                    other.chat == message.chat
                        && other.conversation.cmp(&message.conversation) == which
                })
            };
            has(Ordering::Equal) || !has(Ordering::Less)
        });
        seen.push(said);
        if !is_alone {
            return false;
        }
    }
    true
}

/// What `with` makes of which exchanges of `chat` go with the messages `went`,
/// or with what `says` says so of. None when neither reaches it, and nothing of
/// it is to be looked at then: an exchange that doesn't read now would be passed
/// over for good.
fn with_goes<T>(
    chat: &ConversationStore<'_>,
    went: &[Message],
    says: Option<Forgets<'_>>,
    with: impl FnOnce(Goes<'_>) -> T,
) -> Option<T> {
    let here = |message: &&Message| message.chat == chat.chat();
    let here: Vec<&Message> = went.iter().filter(here).collect();
    let forgotten = says.filter(|says| (says.of)(chat.chat()));
    let is_there = |said: &str| here.iter().any(|message| message.is_in(said));
    (!here.is_empty() || forgotten.is_some()).then(|| {
        with(Goes {
            deleted: (!here.is_empty()).then_some(&is_there),
            forgotten: forgotten.map(|forgets| forgets.says),
        })
    })
}

/// Whether a page is missing between two of `pages`. The oldest go for want
/// of room, and all go at once, so none ever goes from between.
fn missing(pages: &[u64]) -> bool {
    after_missing(pages).is_some()
}

/// The first number after the newest page that's [`missing`] from `pages`.
fn after_missing(pages: &[u64]) -> Option<u64> {
    pages.windows(2).rev().find_map(|two| match two {
        [one, next] if one.saturating_add(1) != *next => Some(next * NUMBERS),
        _ => None,
    })
}

/// What a new conversation does with what the owner wrote in the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Before {
    /// It stays, for a later search.
    Stays,
    /// It goes: the owner chose that beside "New conversation".
    Goes,
}

impl ConversationStore<'_> {
    /// This store, as the side chat `side`'s, or, with none, the main one's.
    pub(crate) const fn beside(&self, side: Option<String>) -> ConversationStore<'_> {
        ConversationStore {
            root: self.root,
            keys: self.keys,
            vault: self.vault,
            aside: self.aside && side.is_none(),
            side,
        }
    }

    /// The owner's own messages, of every chat, in this store.
    pub(super) const fn said(&self) -> Said<'_> {
        Said(self.beside(None))
    }

    /// The chat's conversation that `last` is the index of ends, its store
    /// locked: notes which one the next is, whose first exchange is numbered
    /// `next`, before the index that starts it ([`super::open`]). Counted
    /// though nothing is kept yet: what is, from the owner's next choice on,
    /// is of that one, not of all before it.
    ///
    /// With [`Before::Goes`], the messages of the one that ends are deleted,
    /// and no other chat's, with what's set aside of it for the memory loop. `ahead` is what was
    /// looked at of them before the store was locked ([`Said::ahead`]).
    ///
    /// # Errors
    ///
    /// Why they couldn't be deleted: the new one then doesn't start, and
    /// what's left is still this one's. Some that can't be read at all
    /// don't keep it from starting, and [`Gone::unread`] says there are.
    pub(super) fn another_said(
        &self,
        vault: &Entries<'_>,
        last: &Index,
        next: u64,
        (before, ahead): (Before, Ahead),
    ) -> Result<Gone, String> {
        let chat = self.chat();
        let said = self.said();
        let open = self.open_beside(vault, last)?;
        let counted = open.and_then(|open| open.talk);
        let mut talk = match counted {
            Some(talk) => talk,
            None => Said::first_talk(&said.0.vault()?, &said.pages()?, chat, &ahead),
        };
        let mut gone = Gone::default();
        if before == Before::Goes {
            let ended = talk.number;
            let mut of_it =
                |message: &Message| message.chat == chat && message.conversation == ended;
            gone = said.forget_found(ahead.found_of(ended), &mut of_it, None)?;
            let first = last.next.saturating_sub(last.kept);
            let left = self.forget_aside_from(vault, talk.from, first)?;
            // Those kept of the one before may be of it too, then.
            gone.maybe = left || (talk.from.is_none() && ended > 0);
            talk.gone = Some(ended);
        }
        talk.number = talk.number.saturating_add(1);
        talk.from = Some(next);
        // Read again: what was deleted is noted in it.
        let open = self.open_beside(vault, last)?;
        let open = open.unwrap_or_else(|| Open::of(last)).beginning(talk);
        self.write_open(vault, &open)?;
        Ok(gone)
    }

    /// Lets go of the pieces that other chats hold of what was answered in the
    /// slots `gone` of this one, the store locked: those exchanges are about to
    /// go, and no answer is kept anywhere for longer (#1494).
    ///
    /// What the owner wrote in such a chat themselves stays held there, as an
    /// answer they pasted: their message has it still.
    ///
    /// It's never an error. A new conversation is the owner's choice, and isn't
    /// held up by another chat whose store can't be read or written now. That
    /// chat keeps its piece, as somebody else's words, until its own
    /// conversation ends or a deletion takes it.
    pub(super) fn let_go_of_answers(&self, vault: &Entries<'_>, gone: &[u64]) {
        if gone.is_empty() {
            return;
        }
        // Read only where another chat holds anything at all.
        let answers = LazyCell::new(|| Self::answered_in(vault, gone));
        let let_go = |chat: &ConversationStore<'_>| {
            let own = chat.vault()?;
            let written = LazyCell::new(|| chat.written_there(&own));
            Self::forget_held(&own, &|held| {
                answers.iter().any(|answer| is_piece(answer, held))
                    && !written.iter().any(|text| is_piece(text, held))
            })
        };
        let said = self.said();
        // Each is tried, whatever became of another.
        let done = said
            .others_that_hold(self.chat())
            .and_then(|others| others.iter().map(let_go).fold(Ok(()), Result::and));
        if let Err(error) = done {
            tracing::warn!(%error, "a piece of an answer that goes may stay held in another chat until its conversation ends");
        }
    }

    /// What was answered in the slots `slots`: not one that can't be read.
    fn answered_in(vault: &Entries<'_>, slots: &[u64]) -> Vec<String> {
        let answer = |slot: &u64| {
            let [_, assistant] = Self::sides(*slot);
            Self::read_twice(vault, &assistant).unwrap_or_else(|unread| {
                tracing::warn!(error = %unread.why, "an answer that goes can't be read: a piece of it may stay held in another chat");
                None
            })
        };
        slots.iter().filter_map(answer).collect()
    }

    /// What the owner wrote in the chat's open conversation, as far as it can be
    /// read, and in what's set aside of the chat.
    fn written_there(&self, vault: &Entries<'_>) -> Vec<String> {
        let mut written = self.said_to_run(vault);
        if let Ok(there) = self.exchanges(vault, true) {
            written.extend(there.each.into_iter().filter_map(|kept| {
                let [user, _] = kept.sides;
                user
            }));
        }
        if let Ok(Some(index)) = Self::read_index(vault) {
            written.extend(index.earlier);
        }
        written
    }

    /// Lets go of the words held in the chat's conversation that `goes` says
    /// so of, the store locked: they're of a message the owner deleted, or of an
    /// answer that goes.
    /// What was said with them can't be told apart any more, so the
    /// conversation counts as one that read from outside from then on.
    ///
    /// # Errors
    ///
    /// Why it can't: the store's failure.
    fn forget_held(vault: &Entries<'_>, goes: &dyn Fn(&str) -> bool) -> Result<(), String> {
        let mut held = match Self::read_json::<HeldWords>(vault, HELD_WORDS)? {
            None => return Ok(()),
            Some(Ok(held)) => held,
            Some(Err(error)) => {
                tracing::warn!(%error, "the words held in the conversation can't be read: they go");
                HeldWords::default()
            }
        };
        let before = held.words.len();
        held.words.retain(|held| !goes(held));
        if before != 0 && held.words.len() == before {
            return Ok(());
        }
        Self::taint_kept(vault)?;
        if held.words.is_empty() {
            Self::remove_side(vault, HELD_WORDS)
        } else {
            Self::write_json(vault, HELD_WORDS, &held)
        }
    }
}

#[cfg(test)]
#[path = "conversation_said_tests.rs"]
pub(in crate::conversation_store) mod tests;
