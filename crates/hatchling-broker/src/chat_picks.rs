//! Which other chats a separate chat may read (#1494).
//!
//! The owner picks them where they set a chat separate: what the others
//! share, and chats. The list of side chats has them as the words they were
//! given in ([`Listed::uses`]), and what each gives is worked out here alone.
//!
//! - **It only reads.** A run writes in the one place it has, its own chat's
//!   ([`crate::config::MemoryConfig::place`]). What's picked is opened to be
//!   read ([`hatchling_memory::Look`]), which has nothing that writes.
//! - **No chains.** A chat that uses others can't be picked, nor one that's
//!   picked use others. A list that says otherwise all the same, as by hand,
//!   has that pick give nothing.
//! - **Only the owner picks.** What a run may read is the broker's to say, by
//!   the list: no request of a cell names a chat.
//! - **When in doubt it's nothing:** a list that can't be read, a word this
//!   broker doesn't know, a chat that's gone or going.
//! - **Each look asks the list anew** ([`Reads::now`]), and has no more than
//!   the run started with. A change of what a chat may read stops its run
//!   too, but only once the list says it.
//!
//! **The threat is a page that tells the agent to look in a picked chat, and
//! to send what it finds to a site.** That site needs the owner's yes in that
//! run, though they allowed it before ([`asks_anew`]), and its card says that
//! the run read from outside and what it can read here ([`shown`]). So does
//! one of a chat that read others before: it may know things from them still.
//! A page's words may also have come in as a paste, or as a message a search
//! gave that's marked as somebody else's: such a run is asked in the same way.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use hatchling_core::ui::{ChatMemory, USES_SHARED};
use hatchling_memory::{Look, MemoryItem, MemoryScope, Tag};
use hatchling_vault::OpensStores;

use crate::api_ops::LOCAL_CHAT;
use crate::config::{Config, MemoryConfig, OwnMemory};
use crate::conversation_store::ConversationStore;
use crate::conversation_store::said::{MAIN, Message, Said};
use crate::conversation_store::side::{Listed, Refused, Titled};
use crate::conversation_taint::Before;
use crate::memory_sealed::{Place, open_published};

/// What one pick of the owner's gives a separate chat's run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pick {
    /// What the owner wrote in this chat while it shared, the main one when
    /// it's [`MAIN`]. Not what's remembered from it, which isn't told apart
    /// from what the others share.
    Messages(String),
    /// What the owner wrote in this separate chat, and what's remembered
    /// there.
    All(String),
    /// What the sharing chats remember, and what the owner wrote in them all.
    Shared,
}

impl Pick {
    /// Which the owner picked, as the setting has it.
    fn word(&self) -> &str {
        match self {
            Self::Messages(chat) if chat == MAIN => LOCAL_CHAT,
            Self::Messages(chat) | Self::All(chat) => chat,
            Self::Shared => USES_SHARED,
        }
    }
}

/// What a separate chat's run may read beside its own: nothing unless the
/// owner picked it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks(BTreeSet<Pick>);

impl Picks {
    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the sharing chats remember, alone.
    #[cfg(test)]
    pub(crate) fn of_the_shared() -> Self {
        Self(BTreeSet::from([Pick::Shared]))
    }
}

/// What the picks of the side chat `side` give its runs, as `chats`, the list,
/// says: nothing unless it's plainly a separate one.
pub(crate) fn picks_in(chats: &[Listed], side: &str) -> Picks {
    let Some(chat) = there(chats, side).filter(|chat| chat.memory == ChatMemory::Separate) else {
        return Picks::default();
    };
    let gives = |word: &String| match word.as_str() {
        USES_SHARED => Some(Pick::Shared),
        LOCAL_CHAT => Some(Pick::Messages(String::from(MAIN))),
        word => there(chats, word)
            .filter(|picked| picked.id != side && picked.uses.is_empty())
            .map(|picked| match picked.memory {
                ChatMemory::Shared => Pick::Messages(picked.id.clone()),
                ChatMemory::Separate => Pick::All(picked.id.clone()),
            }),
    };
    Picks(chat.uses.iter().filter_map(gives).collect())
}

/// The side chat `id` of `chats`, unless it's going.
fn there<'a>(chats: &'a [Listed], id: &str) -> Option<&'a Listed> {
    chats.iter().find(|chat| chat.id == id && !chat.going)
}

/// Has the chat `id` of `chats` share what `memory` says, and use `uses`: its
/// line then, and the chats that used it and don't any more, by their ids.
///
/// A chat that becomes separate goes out of every pick: the owner picked it
/// while it shared, and what's in it now is more. They can pick it again.
///
/// # Errors
///
/// Why it can't, and then `chats` is to be let go of.
pub(crate) fn set(
    chats: &mut [Listed],
    id: &str,
    (memory, uses): (ChatMemory, &[String]),
) -> Result<(Listed, Vec<String>), Refused> {
    let was = there(chats, id).ok_or(Refused::Unknown)?.memory;
    if memory == ChatMemory::Shared && !uses.is_empty() {
        return Err(Refused::NotSeparate);
    }
    let mut picked: Vec<String> = Vec::new();
    for word in uses {
        if ![USES_SHARED, LOCAL_CHAT].contains(&word.as_str()) {
            let chat = there(chats, word).filter(|chat| chat.id != id);
            let chat = chat.ok_or(Refused::NoSuchPick)?;
            if !chat.uses.is_empty() {
                return Err(Refused::PickUsesOthers(Titled(chat.title.clone())));
            }
        }
        if !picked.contains(word) {
            picked.push(word.clone());
        }
    }
    let left = if was == ChatMemory::Shared && memory == ChatMemory::Separate {
        out_of_every_pick(chats, id)
    } else {
        Vec::new()
    };
    let by = |chat: &&Listed| !chat.going && chat.id != id && chat.uses.iter().any(|one| one == id);
    if let Some(by) = chats.iter().find(by).filter(|_| !picked.is_empty()) {
        return Err(Refused::IsPicked(Titled(by.title.clone())));
    }
    let chat = chats
        .iter_mut()
        .find(|chat| chat.id == id && !chat.going)
        .ok_or(Refused::Unknown)?;
    chat.memory = memory;
    chat.used_others |= !picked.is_empty();
    chat.uses = picked;
    Ok((chat.clone(), left))
}

/// Takes the side chat `id` out of what every other uses: which did, by their
/// ids.
pub(crate) fn out_of_every_pick(chats: &mut [Listed], id: &str) -> Vec<String> {
    let mut left = Vec::new();
    for chat in chats.iter_mut().filter(|chat| chat.id != id) {
        let had = chat.uses.len();
        chat.uses.retain(|word| word != id);
        if chat.uses.len() < had {
            left.push(chat.id.clone());
        }
    }
    left
}

/// A chat, as the owner is told of it, and the agent: by its name, which has
/// no line of its own.
fn called(title: &str) -> String {
    format!("the chat “{title}”")
}

/// The main chat, as they're told of it.
const MAIN_CALLED: &str = "the main chat";

/// What the sharing chats remember, as they're told of it.
const SHARED_CALLED: &str = "what the shared chats remember";

/// What the agent is told when it asks to forget or correct what a picked chat
/// has, before that chat's name.
pub(crate) const ELSEWHERE_TOLD: &str = "it's not of this chat, which only reads";

/// What that's said as where a chat's name isn't: the log, and the run's
/// trail.
pub(crate) const ELSEWHERE_LOGGED: &str = "it's of another chat, which this one only reads";

/// What the agent is told when it asks to forget or correct what's in `chat`,
/// one its own chat only reads.
pub(crate) fn only_read(chat: &str) -> String {
    format!(
        "{ELSEWHERE_TOLD} {chat}: nothing there is changed or forgotten from here. The owner can do it there"
    )
}

/// What one run may read beside its own chat, for one request of its.
///
/// It's what the run started with, less what the list doesn't say any more:
/// one that's been taken away is gone at the next look, whether or not the run
/// was stopped for it yet.
#[derive(Default)]
pub struct Reads {
    /// Each pick, with what the place is called.
    places: Vec<(Pick, String)>,
    /// What each chat is called, by its id.
    chats: BTreeMap<String, String>,
    /// The chats that share now.
    sharing: BTreeSet<String>,
    /// Those something was found in, as the setting names them.
    found: BTreeSet<String>,
    /// The chats whose answers were given ([`crate::said_answers`]), which
    /// takes no pick: as the setting names them too.
    answered: BTreeSet<String>,
    /// Whether what the owner picked couldn't be read, so it reads nothing.
    unread: bool,
}

/// The list of side chats, in the store that has the memory `own` of one.
fn list_of(own: &OwnMemory, keys: &dyn OpensStores) -> Result<Vec<Listed>, String> {
    ConversationStore::at(&own.conversation, keys).side_chats()
}

impl std::fmt::Debug for Reads {
    /// How many, never what one is called.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reads")
            .field("places", &self.places.len())
            .finish_non_exhaustive()
    }
}

impl Reads {
    /// What the run `config` is of may read now. A subagent reads nothing
    /// there: what it needs of it, the chat's own run tells it.
    #[must_use]
    pub fn now(config: &Config, keys: &dyn OpensStores) -> Self {
        Self::by_list(config, |own| list_of(own, keys))
    }

    /// [`Self::now`], as the list of side chats `list` reads says.
    pub(crate) fn by_list(
        config: &Config,
        list: impl FnOnce(&OwnMemory) -> Result<Vec<Listed>, String>,
    ) -> Self {
        if config.scheduler.subagent_depth > 0 {
            return Self::default();
        }
        Self::of_chat(config, list).unwrap_or_else(|error| {
            tracing::error!(%error, "what a separate chat may read can't be read: it reads nothing of another's");
            Self {
                unread: true,
                ..Self::default()
            }
        })
    }

    /// What the chat the run `config` is of may read, of what that run started
    /// with.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    fn of_chat(
        config: &Config,
        list: impl FnOnce(&OwnMemory) -> Result<Vec<Listed>, String>,
    ) -> Result<Self, String> {
        let started = &config.scheduler.uses;
        if started.is_empty() {
            return Ok(Self::default());
        }
        let mut reads = Self::listed(config, list)?;
        reads.places.retain(|(pick, _)| started.0.contains(pick));
        Ok(reads)
    }

    /// What the chat whose memory `config` has may read, as the list says now.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    fn listed(
        config: &Config,
        list: impl FnOnce(&OwnMemory) -> Result<Vec<Listed>, String>,
    ) -> Result<Self, String> {
        let Some(own) = config.memory.own.as_ref() else {
            return Ok(Self::default());
        };
        let listed = list(own)?;
        let there = || listed.iter().filter(|chat| !chat.going);
        let mut chats: BTreeMap<String, String> = there()
            .map(|chat| (chat.id.clone(), called(&chat.title)))
            .collect();
        chats.insert(String::from(MAIN), String::from(MAIN_CALLED));
        let shares = there().filter(|chat| chat.memory == ChatMemory::Shared);
        let mut sharing: BTreeSet<String> = shares.map(|chat| chat.id.clone()).collect();
        sharing.insert(String::from(MAIN));
        let now = picks_in(&listed, &own.chat);
        let places = now.0.iter().map(|pick| {
            let name = match pick {
                Pick::Shared => Some(String::from(SHARED_CALLED)),
                Pick::Messages(chat) | Pick::All(chat) => chats.get(chat).cloned(),
            };
            (pick.clone(), name.unwrap_or_default())
        });
        Ok(Self {
            places: places.collect(),
            chats,
            sharing,
            ..Self::default()
        })
    }

    /// Whether there may be more to read than it says.
    pub(crate) const fn is_unread(&self) -> bool {
        self.unread
    }

    /// The pick that gives `message`, if one does.
    fn pick_of(&self, message: &Message) -> Option<&Pick> {
        let gives = |pick: &&Pick| match pick {
            Pick::Shared => !message.apart && self.sharing.contains(&message.chat),
            Pick::Messages(chat) => !message.apart && *chat == message.chat,
            Pick::All(chat) => *chat == message.chat,
        };
        self.places.iter().map(|(pick, _)| pick).find(gives)
    }

    /// What the chat `message` was written in is called, if this may read it
    /// there.
    #[must_use]
    pub fn chat_of(&self, message: &Message) -> Option<&str> {
        self.pick_of(message)?;
        self.chats.get(&message.chat).map(String::as_str)
    }

    /// Notes that `message` was given.
    pub fn gave(&mut self, message: &Message) {
        if let Some(word) = self.pick_of(message).map(|pick| pick.word().to_owned()) {
            self.found.insert(word);
        }
    }

    /// Notes that a memory of the place that's called `name` was given.
    pub fn gave_of(&mut self, name: &str) {
        let of = |(pick, called): &(Pick, String)| (called == name).then(|| pick.word().to_owned());
        self.found.extend(self.places.iter().filter_map(of));
    }

    /// Notes that a piece of what was answered to `message` was given.
    pub fn gave_answer(&mut self, message: &Message) {
        let chat = Pick::Messages(message.chat.clone());
        self.answered.insert(chat.word().to_owned());
    }

    /// The chats an answer was given of so far.
    #[must_use]
    pub const fn answered(&self) -> &BTreeSet<String> {
        &self.answered
    }

    /// Where something was found so far, as the setting names it: never by
    /// what the owner calls it.
    #[must_use]
    pub const fn found(&self) -> &BTreeSet<String> {
        &self.found
    }

    /// Whether the place called `name` is what the sharing chats remember.
    #[must_use]
    pub fn is_shared(&self, name: &str) -> bool {
        name == SHARED_CALLED && self.reads_shared()
    }

    /// Whether what the sharing chats remember is among them.
    #[must_use]
    pub fn reads_shared(&self) -> bool {
        self.places.iter().any(|(pick, _)| *pick == Pick::Shared)
    }

    /// The memories it may read, only to be read, by what each is called: none
    /// for one that can't be opened, which the log says.
    fn stores(&self, memory: &MemoryConfig) -> Vec<(&str, Option<Look>)> {
        let own = memory.own.as_ref();
        let store = |(pick, name): &'_ (Pick, String)| {
            match pick {
            Pick::Shared => Some(Place::shared(&memory.root)),
            Pick::All(chat) => Some(Place::of_chat(&memory.root, &own?.conversation, chat)),
            Pick::Messages(_) => None,
        }
        .map(|place| {
            open_published(place)
                .map(|store| Look::new(store, name.clone()))
                .inspect_err(|error| {
                    tracing::error!(%error, "the memory of a chat this one may read can't be opened: nothing of it is given");
                })
                .ok()
        })
        };
        let of = |place| Some((place, store(place)?));
        let stores = self.places.iter().filter_map(of);
        stores
            .map(|((_, name), look)| (name.as_str(), look))
            .collect()
    }

    /// The memories it may read, only to be read. One that can't be opened is
    /// left out.
    #[must_use]
    pub fn looks(&self, memory: &MemoryConfig) -> Vec<Look> {
        let stores = self.stores(memory).into_iter();
        stores.filter_map(|(_, look)| look).collect()
    }

    /// The memories the owner approved that a run is given of each place this
    /// may read, with what that's called, and whether they're all there are:
    /// what can't be read is left out.
    fn memories(&self, config: &Config) -> Vec<(&str, Vec<MemoryItem>, bool)> {
        let tag = crate::memory_keep::RECALL_TAG.parse::<Tag>();
        let principal = crate::memory_keep::principal(config);
        let now = crate::memory_forget::now_secs();
        let of = |(name, look): (_, Option<Look>)| {
            let (Some(look), Ok(tag), Ok(principal)) = (look, &tag, &principal) else {
                return (name, Vec::new(), false);
            };
            let (mut items, is_all) = look.items((principal, &[MemoryScope::User]), tag, now);
            items.retain(MemoryItem::kept);
            (name, items, is_all)
        };
        self.stores(&config.memory).into_iter().map(of).collect()
    }

    /// Where the memory `id` is kept, if that's a place this may read.
    #[must_use]
    pub fn holds(&self, config: &Config, id: &str) -> Option<String> {
        let mut places = self.memories(config).into_iter();
        let has = |(_, items, _): &(&str, Vec<MemoryItem>, bool)| {
            items.iter().any(|item| item.id.as_str() == id)
        };
        places.find(has).map(|(name, ..)| name.to_owned())
    }

    /// Where one of `words`, which were forgotten in this chat, may still be
    /// among what it reads: nothing there goes with them.
    fn still(&self, config: &Config, keys: &dyn OpensStores, words: &[String]) -> Still {
        let mut still = Still::default();
        if self.places.is_empty() {
            return still;
        }
        let says = crate::said::says_or_nearly(words);
        for (name, items, is_all) in self.memories(config) {
            if items.iter().any(|item| says(&item.content)) {
                still.also_in.push(name.to_owned());
            }
            if !is_all {
                still.unread.push(name.to_owned());
            }
        }
        let (messages, is_all) = match Said::of(config, keys).map(|store| store.read()) {
            None => (Vec::new(), true),
            Some(Ok(read)) => (read.messages, !read.unread),
            Some(Err(error)) => {
                tracing::warn!(%error, "what the owner wrote in a chat this one may read can't be looked through");
                (Vec::new(), false)
            }
        };
        for message in &messages {
            let chat = self.chat_of(message);
            let Some(chat) = chat.filter(|chat| !still.also_in.iter().any(|name| name == chat))
            else {
                continue;
            };
            if says(&message.text) {
                still.also_in.push(chat.to_owned());
            }
        }
        if !is_all {
            still.unread.push(String::from(MESSAGES_CALLED));
        }
        still
    }
}

/// What `give` gives of what may be read, by the list as `now` reads it, with
/// that: the list is read again after, and when it has changed, by one taken
/// away as it was looked through, it's all given anew. Of a list that goes on
/// changing nothing of another chat is given.
pub(crate) fn as_listed<T>(
    now: impl Fn() -> Reads,
    mut give: impl FnMut(&mut Reads) -> T,
) -> (Reads, T) {
    let mut reads = now();
    for _ in 0..MOST_LOOKS {
        let given = give(&mut reads);
        if reads.places.is_empty() {
            return (reads, given);
        }
        let then = now();
        if then.places == reads.places {
            return (reads, given);
        }
        reads = then;
    }
    let mut none = Reads::default();
    let given = give(&mut none);
    (none, given)
}

/// How often what may be read is looked through again when it changed.
const MOST_LOOKS: usize = 3;

/// Where what was forgotten in a chat may still be, of the chats it reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Still {
    /// What says it, or something near it: each by what it's called, once.
    pub(crate) also_in: Vec<String>,
    /// What couldn't be looked through, or not all of it, which may.
    pub(crate) unread: Vec<String>,
}

impl Still {
    /// Which of the chats that the run `config` is of reads may still have
    /// `words`, which it forgot: none when it reads no others.
    pub(crate) fn of_run(
        config: &Config,
        keys: &dyn OpensStores,
        words: &[String],
    ) -> Option<Self> {
        (!config.scheduler.uses.is_empty())
            .then(|| Reads::of_chat(config, |own| list_of(own, keys)))
            .map(|reads| Self::of(reads, config, keys, Some(words)))
    }

    /// The same, of a chat whose memory `config` has, for the owner, who
    /// forgot it by themselves. Without `words`, which couldn't be read, each
    /// of those it reads may have it.
    pub(crate) fn of_owner(
        config: &Config,
        keys: &dyn OpensStores,
        words: Option<&[String]>,
    ) -> Self {
        let reads = Reads::listed(config, |own| list_of(own, keys));
        Self::of(reads, config, keys, words)
    }

    fn of(
        reads: Result<Reads, String>,
        config: &Config,
        keys: &dyn OpensStores,
        words: Option<&[String]>,
    ) -> Self {
        match (reads, words) {
            (Ok(reads), Some(words)) => reads.still(config, keys, words),
            (Ok(reads), None) => Self {
                also_in: Vec::new(),
                unread: reads.places.into_iter().map(|(_, name)| name).collect(),
            },
            (Err(error), _) => {
                tracing::error!(%error, "what a separate chat may read can't be read: it isn't known whether one still has what was forgotten");
                Self {
                    also_in: Vec::new(),
                    unread: vec![String::from(PICKED_CALLED)],
                }
            }
        }
    }

    /// What the owner is told of it, after what they're told of a run's forget:
    /// nothing when it's nowhere that could be told.
    pub(crate) fn told(&self) -> String {
        self.told_with("this chat only reads there, so nothing there was deleted")
    }

    /// The same, after a forget of their own: that one deleted their messages
    /// that say it in every chat, those it reads too.
    pub(crate) fn told_of_theirs(&self) -> String {
        self.told_with(
            "what's remembered there wasn't deleted, nor a message of yours that only comes near it",
        )
    }

    /// What they're told of it, with what `stays` where it still is.
    fn told_with(&self, stays: &str) -> String {
        let mut told = String::new();
        if !self.also_in.is_empty() {
            let _ = write!(
                told,
                " It, or something near it, is still in {}: {stays}.",
                self.also_in.join(", ")
            );
        }
        if !self.unread.is_empty() {
            let _ = write!(
                told,
                " It couldn't be looked for everywhere in {}: it may still be there.",
                self.unread.join(", ")
            );
        }
        told
    }
}

/// What the owner wrote in the chats this one reads, when it can't be said of
/// which chat it couldn't be read.
const MESSAGES_CALLED: &str = "the messages in the chats this one reads";

/// The chats this one reads, when the list of them can't be read.
const PICKED_CALLED: &str = "the chats this one reads";

/// What a card says of what the run it's for can read beside its own chat, for
/// the owner: nothing when they picked nothing. A subagent's says what the
/// chat's own run can, which tells it things.
///
/// Of a chat that ever read others it says that too: what it knows may be from
/// them. Which they were isn't kept.
pub(crate) fn shown(config: &Config, keys: &dyn OpensStores) -> Option<String> {
    let before = config.scheduler.used_others;
    if config.scheduler.uses.is_empty() {
        return before.then(|| format!("{NONE_NOW} {USED_BEFORE}"));
    }
    let reads = Reads::of_chat(config, |own| list_of(own, keys)).unwrap_or_else(|error| {
        tracing::error!(%error, "what a separate chat may read can't be named on a card");
        Reads::default()
    });
    let told = |(pick, name): &(Pick, String)| match pick {
        Pick::Shared => format!("{name}, and what you wrote in them"),
        Pick::Messages(_) => format!("what you wrote in {name}"),
        Pick::All(_) => name.clone(),
    };
    let told: Vec<String> = reads.places.iter().map(told).collect();
    let mut told = if told.is_empty() {
        String::from(UNNAMED)
    } else {
        format!("{}.", told.join("; "))
    };
    if before {
        let _ = write!(told, " {USED_BEFORE}");
    }
    Some(told)
}

/// Whether the run `config` is of asks for a site that the owner allowed
/// before, for a day or always, as if they hadn't: its chat reads others or
/// once did, and it had read from outside `before` it asked, or was `given`
/// words that somebody else may have written, as a paste of the owner's
/// ([`crate::conversation_taint::given_a_paste`]). Either could have it send
/// what it knows from them.
pub(crate) fn asks_anew(config: &Config, before: &Before, given: bool) -> bool {
    config.scheduler.used_others && (given || *before != Before::Clean)
}

/// What a card says then, of why it asks for a site that's allowed.
pub(crate) const WHY_IT_ASKS: &str = "You already allow this site, but this run has read from outside, or was given words that somebody else may have written, and it may know things from your other chats. So it needs your OK once more.";

/// What a card says of a chat that reads no others now.
const NONE_NOW: &str = "No other chats now.";

/// What a card says of a chat that ever read others.
pub(crate) const USED_BEFORE: &str = "It may also know things from chats it used before.";

/// What a card says when it can't name them: it read them until now, or could.
const UNNAMED: &str = "Other chats that you picked, which can't be named now.";

#[cfg(test)]
#[path = "chat_picks_tests.rs"]
mod tests;
