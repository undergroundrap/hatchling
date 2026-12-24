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
//! - **In pages,** numbered from the oldest, each one sealed entry of at
//!   most [`PAGE_BYTES`]. A message's number holds its page's, is never
//!   given twice, and finds the message without an index. There's no index
//!   of words on disk, sealed or not.
//! - **What there is, the pages say:** their names are the list of them. So
//!   a page is there or it isn't, whenever a stop comes, and nothing has to
//!   be brought in line with it after. A small list beside them has only
//!   what no page can say ([`List`]).
//! - **At most [`PAGES`] of them,** 32 MiB: past it the oldest goes, and the
//!   owner's page says since when they're there.
//! - **What can't be read is said to be unreadable,** never passed over in
//!   silence: a page that doesn't open or decode, or one missing between two
//!   others. The rest is still found, and the chat still answers.
//! - **No word of a message is in an error or a log line here.**

use std::collections::BTreeMap;
use std::sync::PoisonError;

use hatchling_vault::{OpensStores, SealedVault};
use serde::{Deserialize, Serialize};

use super::{ConversationStore, STORE};
use crate::Config;

/// The most bytes a page holds, as it's written: an entry's.
pub const PAGE_BYTES: usize = hatchling_core::MAX_SECRET_BYTES;

/// The most pages kept: 32 MiB of them.
pub const PAGES: usize = 1024;

/// How many numbers a page has for its messages.
const NUMBERS: u64 = 1024;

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
    /// The model server it went to, as a `host:port`: empty when that isn't
    /// known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    /// Whether its words may be somebody else's, as it was when it was
    /// kept: a paste's, a quote's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marked: bool,
    /// Where its middle was left out, in bytes of `text`, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<usize>,
    /// What it says, or its start and its end.
    pub text: String,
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
    /// When it was given to a run, in Unix seconds.
    pub at: i64,
    /// The model server it went to, when that's known.
    pub to: Option<&'t str>,
    /// Whether its words may be somebody else's.
    pub marked: bool,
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
    /// Each chat's conversations, by the chat: the main one's is empty.
    #[serde(default)]
    chats: BTreeMap<String, Talks>,
}

/// Where a chat's conversations stand.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Talks {
    /// The number of the one open now.
    now: u64,
    /// The number its first exchange had, so what's set aside of it for the
    /// memory loop can be told from the last one's.
    from: u64,
    /// The last one the owner deleted what they wrote in: a message of it
    /// that comes later isn't kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gone: Option<u64>,
}

/// What's kept, as it was read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Read {
    /// The messages, the oldest first.
    pub messages: Vec<Message>,
    /// Whether some couldn't be read.
    pub unread: bool,
}

/// How a deletion went.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Gone {
    /// How many messages went.
    pub messages: usize,
    /// Whether some couldn't be read, so one that should have gone may
    /// still be there.
    pub unread: bool,
}

/// The owner's own messages, in the conversation's sealed store.
#[derive(Debug)]
pub struct Said<'k>(ConversationStore<'k>);

/// The name of page `page`.
fn page_name(page: u64) -> String {
    format!("{PAGE}{page}")
}

impl<'k> Said<'k> {
    /// The messages `config` has the broker keep, opened with `keys`: none
    /// when the operator gave the conversation no store.
    #[must_use]
    pub fn of(config: &'k Config, keys: &'k dyn OpensStores) -> Option<Self> {
        ConversationStore::of(config, keys).map(Self)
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
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !may() {
            return Ok(None);
        }
        let vault = self.0.vault()?;
        let pages = self.pages()?;
        let mut list = Self::list_or_new(&vault, &pages)?;
        let talks = list.chats.entry(new.chat.to_owned()).or_default();
        let conversation = talks.now.saturating_sub(ago());
        if talks.gone.is_some_and(|gone| conversation <= gone) {
            return Ok(None);
        }
        let message = |id| Message {
            id,
            at: new.at,
            conversation,
            chat: new.chat.to_owned(),
            to: new.to.unwrap_or_default().to_owned(),
            marked: new.marked,
            cut: new.cut,
            text: new.text.to_owned(),
        };
        // One that can't be read is left as it is: the next message starts
        // another.
        let newest = pages.last().copied();
        if let Some((number, mut page)) =
            newest.and_then(|number| Some((number, Self::page(&vault, number).ok()?)))
        {
            let id = number * NUMBERS + page.next;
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

    /// Every message kept, the oldest first.
    ///
    /// # Errors
    ///
    /// Why none could be read at all.
    pub fn read(&self) -> Result<Read, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let pages = self.pages()?;
        if pages.is_empty() {
            return Ok(Read::default());
        }
        let vault = self.0.vault()?;
        let mut read = Read {
            messages: Vec::new(),
            unread: missing(&pages),
        };
        for number in pages {
            match Self::page(&vault, number) {
                Ok(mut page) => read.messages.append(&mut page.said),
                Err(error) => {
                    read.unread = true;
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
        };
        let mut had = 0;
        for number in pages.into_iter().rev() {
            if number > before / NUMBERS {
                continue;
            }
            if had > bytes {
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

    /// Whether the oldest messages went, for want of room.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub fn full(&self) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let list: Option<List> = ConversationStore::read_whole(&self.0.vault()?, LIST)?;
        Ok(list.is_some_and(|list| list.full))
    }

    /// Deletes every message `gone` says so of, whole and for good.
    ///
    /// # Errors
    ///
    /// Why it couldn't be done: some may have gone.
    pub fn forget(&self, gone: impl FnMut(&Message) -> bool) -> Result<Gone, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.0.vault()?;
        Self::forget_in(&vault, &self.pages()?, gone)
    }

    /// Deletes every message of the chat `chat`, and what's known of its
    /// conversations: what deleting a chat does with what the owner wrote in
    /// it. Called once its last run has ended, since a run may still be given
    /// one until then.
    ///
    /// # Errors
    ///
    /// Why it couldn't be done: some may have gone.
    pub fn forget_chat(&self, chat: &str) -> Result<Gone, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.0.vault()?;
        let pages = self.pages()?;
        let gone = Self::forget_in(&vault, &pages, |message| message.chat == chat)?;
        if let Some(mut list) = ConversationStore::read_whole::<List>(&vault, LIST)? {
            if list.chats.remove(chat).is_some() {
                Self::write_list(&vault, &list)?;
            }
        }
        Ok(gone)
    }

    /// Deletes them all, read or not.
    ///
    /// # Errors
    ///
    /// Why it couldn't be done: some may have gone.
    pub fn clear(&self) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let pages = self.pages()?;
        let vault = self.0.vault()?;
        let mut list = match ConversationStore::read_json::<List>(&vault, LIST)? {
            None if pages.is_empty() => return Ok(()),
            Some(Ok(list)) => list,
            None | Some(Err(_)) => List::default(),
        };
        // Numbers go on from where they were: a message asked for by its
        // number is never another.
        list.next = Self::after(&pages, &list);
        for page in pages {
            ConversationStore::remove(&vault, &page_name(page))?;
        }
        list.full = false;
        Self::write_list(&vault, &list)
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

    fn page(vault: &SealedVault<'_>, number: u64) -> Result<Page, String> {
        let name = page_name(number);
        let page = vault
            .fetch(&ConversationStore::name(&name)?)
            .map_err(|error| format!("the conversation's {name} can't be read: {error}"))?;
        // Where, never what: it holds the owner's words.
        serde_json::from_slice(page.as_bytes()).map_err(|error| {
            let (kind, line, at) = (error.classify(), error.line(), error.column());
            format!("the conversation's {name} is corrupt: {kind:?} at line {line} column {at}")
        })
    }

    fn encoded(page: &Page) -> Result<Vec<u8>, String> {
        serde_json::to_vec(page)
            .map_err(|_| String::from("a page of the owner's messages doesn't encode"))
    }

    fn write_list(vault: &SealedVault<'_>, list: &List) -> Result<(), String> {
        ConversationStore::write_json(vault, LIST, list)
    }

    /// The list, or a new store's. One that doesn't decode starts again,
    /// past every conversation a page names: what it had is where each chat
    /// stood, and no message. It's kept at once, or a message that comes
    /// before it is would move the conversation on again.
    fn list_or_new(vault: &SealedVault<'_>, pages: &[u64]) -> Result<List, String> {
        match ConversationStore::read_json::<List>(vault, LIST)? {
            Some(Ok(list)) => return Ok(list),
            None if pages.is_empty() => return Ok(List::default()),
            None => {}
            Some(Err(error)) => {
                tracing::warn!(%error, "the list of the owner's earlier messages starts again");
            }
        }
        let mut list = List::default();
        for page in pages
            .iter()
            .filter_map(|page| Self::page(vault, *page).ok())
        {
            for message in page.said {
                let talks = list.chats.entry(message.chat).or_default();
                talks.now = talks.now.max(message.conversation.saturating_add(1));
            }
        }
        list.next = pages.first().copied().unwrap_or_default();
        Self::write_list(vault, &list)?;
        Ok(list)
    }

    fn forget_in(
        vault: &SealedVault<'_>,
        pages: &[u64],
        mut goes: impl FnMut(&Message) -> bool,
    ) -> Result<Gone, String> {
        let mut gone = Gone {
            messages: 0,
            unread: missing(pages),
        };
        for number in pages {
            let Ok(mut page) = Self::page(vault, *number) else {
                gone.unread = true;
                continue;
            };
            let before = page.said.len();
            page.said.retain(|message| !goes(message));
            let went = before - page.said.len();
            if went > 0 {
                // Left empty, it stays: one missing is one that was lost.
                ConversationStore::write(vault, &page_name(*number), Self::encoded(&page)?)?;
                gone.messages += went;
            }
        }
        Ok(gone)
    }
}

/// Whether a page is missing between two of `pages`. The oldest go for want
/// of room, and all go at once, so none ever goes from between.
fn missing(pages: &[u64]) -> bool {
    pages
        .windows(2)
        .any(|two| matches!(two, [one, next] if one.saturating_add(1) != *next))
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
    /// The chat's conversation ends, its store locked: its messages are
    /// counted from here as the next one's, whose first exchange is numbered
    /// `next`. With [`Before::Goes`], those of the one that ends are deleted
    /// first, with what's set aside of it for the memory loop.
    ///
    /// # Errors
    ///
    /// Why they couldn't be deleted or counted: the new one then doesn't
    /// start. Some that can't be read at all don't keep it from starting,
    /// and [`Gone::unread`] says there are.
    pub(super) fn another_said(
        &self,
        vault: &SealedVault<'_>,
        next: u64,
        before: Before,
    ) -> Result<Gone, String> {
        let said = Said(Self {
            root: self.root,
            keys: self.keys,
            aside: self.aside,
        });
        let chat = String::new();
        let pages = said.pages()?;
        // Counted though nothing is kept yet: what is, from the owner's next
        // choice on, is of this conversation, not of all before it.
        let mut list = Said::list_or_new(vault, &pages)?;
        let mut gone = Gone::default();
        let talks = list.chats.entry(chat.clone()).or_default();
        if before == Before::Goes {
            let ended = *talks;
            talks.gone = Some(ended.now);
            gone = Said::forget_in(vault, &pages, |message| {
                message.chat == chat && message.conversation == ended.now
            })?;
            Self::forget_aside_from(vault, ended.from)?;
        }
        talks.now = talks.now.saturating_add(1);
        talks.from = next;
        Said::write_list(vault, &list)?;
        Ok(gone)
    }
}

#[cfg(test)]
#[path = "conversation_said_tests.rs"]
mod tests;
