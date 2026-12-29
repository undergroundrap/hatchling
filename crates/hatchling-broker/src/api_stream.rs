//! The local API's event stream: what `Subscribe` replays and
//! then follows.
//!
//! A [`Bus`] holds the retained events, numbered in arrival order. Two
//! things feed it: the activity log ([`Follower`]), whose every line is
//! one activity event (a subagent's lifecycle, or an API call's audit
//! record), and the agent's replies on the local channel, pushed as chat
//! messages when they arrive.
//!
//! What's said, done or asked in a side chat is known as that chat's
//! (WO-078), so it isn't sent to a client that doesn't know side chats, and
//! it goes, and none more comes, once the chat is deleted. When events make
//! room, each chat keeps its newest messages: a busy one doesn't push a
//! quiet one out.
//!
//! Sequence numbers start from the broker's start time, in microseconds,
//! so a number from a later broker is always larger than any from an
//! earlier one: a client resuming across a restart misses nothing, and
//! at worst sees the retained activity again (each activity event carries
//! its own `event_id`, which is how a client tells a repeat).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hatchling_channel::{LocalHub, Now as Answered};
use hatchling_core::conversation::ChatExchange;
use hatchling_core::subagent::ActivityEvent;
use hatchling_core::ui::{
    BrowserSession, BrowserState, ChatAuthor, CodeState, Handoff, UiEvent, UiEventBody,
    activity_state,
};
use hatchling_scheduler::Timestamp;

use crate::chat_status::Statuses;
use crate::conversation_store::said::without;

/// Most events the bus retains. Past it what an app can best do without is
/// dropped first ([`Kind`]): a client resuming from before what's held
/// starts at the oldest still held.
pub const MAX_RETAINED: usize = 4096;

/// Above this many, what has passed goes before anything else (#1409).
///
/// A working agent tells two or three steps for each tool it uses, and a
/// browser its state and a picture for each command. The next one makes the
/// last one old: with them as good as the rest, some thousand tool calls
/// pushed the whole chat off the bus.
pub const PASSING_LEAST: usize = 64;

/// Above this many, activity goes before what was said (#1409).
///
/// Each of the app's own requests is a line of the activity log, and the
/// whole log is read onto the bus when the broker starts.
pub const ACTIVITY_LEAST: usize = 1024;

/// How many of a chat's newest messages stay while there's anything else to
/// drop (WO-078): 33 chats' are a little more than half of all that's held.
pub const MESSAGES_LEAST: usize = 64;

/// The most cards and browsers of side chats known by the chat they're of,
/// and the most browsers known to go on without theirs: past it the oldest is
/// known no more, long after anything is said of it.
const MOST_THINGS: usize = 1024;

/// How often the follower looks for new activity.
pub const FOLLOW_POLL: Duration = Duration::from_millis(250);

/// The retained events and the next number to give.
#[derive(Debug)]
struct Retained {
    next: u64,
    events: VecDeque<Kept>,
    /// The events that stand for something until a client was sent them: each
    /// one's number here, and for what.
    held: BTreeMap<u64, For>,
    /// How many of the events are activity.
    activity: usize,
    /// How many of the events have passed.
    passing: usize,
    /// The events that say how something is now, by their numbers: the next
    /// one that says so takes the place, and this one has passed.
    now: BTreeMap<Now, u64>,
    /// How many messages are held of each chat: a side chat's by its id.
    messages: BTreeMap<Option<String>, usize>,
    /// Which side chat each card and browser is of, by its id, the oldest
    /// first: most of what's said of one names no chat.
    things: VecDeque<(String, String)>,
    /// The side chats deleted: nothing of one is taken in any more.
    gone: BTreeSet<String>,
    /// The browsers that go on without their side chat (#1494), the oldest
    /// first: from its deletion on they're the main chat's.
    go_on: VecDeque<String>,
    /// The number of the first event since each chat's conversation began: none
    /// where all that's held is of it, or older than this start.
    begun: BTreeMap<Option<String>, u64>,
}

/// An event held.
#[derive(Debug)]
struct Kept {
    /// What it's worth to an app that opens later.
    kind: Kind,
    /// The side chat it's of, when it's of one.
    side: Option<String>,
    /// Which apps are sent it, when it's of none.
    to: To,
    event: UiEvent,
}

/// Which apps are sent an event of the main chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum To {
    /// Each one.
    Every,
    /// Those that know side chats: it was of one, which is gone (#1494).
    KnowsSides,
    /// Those that know none, told by it what the others had been.
    KnowsNone,
}

impl Kept {
    /// Whether it's a message in a chat.
    const fn is_message(&self) -> bool {
        matches!(self.event.body, UiEventBody::ChatMessage(_))
    }

    /// What `author` says in it in the chat `chat_id`, when it's a message of
    /// theirs there.
    fn says(&self, chat_id: &str, author: ChatAuthor) -> Option<&str> {
        let UiEventBody::ChatMessage(message) = &self.event.body else {
            return None;
        };
        (message.chat_id == chat_id && message.author == author).then_some(message.text.as_str())
    }

    /// It, as a client may be sent it.
    fn told(&self) -> Told {
        Told {
            event: self.event.clone(),
            side: self.side.is_some()
                || self.to == To::KnowsSides
                || matches!(self.event.body, UiEventBody::ChatsChanged {}),
            only_main: self.to == To::KnowsNone,
        }
    }
}

/// An event a client may be sent.
#[derive(Debug, Clone)]
pub(crate) struct Told {
    /// It.
    pub(crate) event: UiEvent,
    /// Whether it's of a side chat, or of their list: only for a client that
    /// knows them (WO-078).
    pub(crate) side: bool,
    /// Whether it's only for a client that doesn't: the others had it as of a
    /// side chat (#1494).
    pub(crate) only_main: bool,
}

impl Told {
    /// It, as a client that knows side chats, or not, is sent it, if it is.
    pub(crate) fn to(self, knows_sides: bool) -> Option<UiEvent> {
        if knows_sides {
            (!self.only_main).then_some(self.event)
        } else {
            crate::api_ops::of_the_main_chat(self)
        }
    }
}

/// What an event stands for until a client was sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum For {
    /// A message held under this number (#1354) in the store of its side
    /// chat, or, with none, of the main one: each numbers its own (#1494).
    Message(Option<String>, u64),
    /// That the owner has yet to be told of the memory listed as this
    /// (WO-081), or a notice known by this ([`crate::memory_nothing`]).
    Memory(String),
}

/// What's told the id of a memory, once a client was sent the event that says
/// it was kept.
struct MemoryTold(Box<dyn Fn(&str) + Send + Sync>);

impl std::fmt::Debug for MemoryTold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemoryTold")
    }
}

/// What an event is to an app that opens later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// What was so for a moment, and is old: the agent's steps, and how
    /// something was before a newer event said how it is.
    Passing,
    /// A line of the activity log or of a browser's, or a schedule's notice:
    /// one that runs each quarter of an hour tells two hundred a day.
    Activity,
    /// What was said, given, asked or decided, and how things are now.
    Said,
}

/// What an event says the present state of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Now {
    /// What the agent is doing in a chat: the main one, or a side chat.
    Agent(Option<String>),
    /// That there's a browser: the first event held of it. An app passes
    /// over whatever else it's told of a browser it doesn't know.
    Browser(String),
    /// How a browser is, once it has been told again.
    BrowserState(String),
    /// A browser's page.
    BrowserPage(String),
}

impl Retained {
    /// Holds `body`, said at `ts`, as the newest: of the side chat `side` if
    /// it's of one, and else for the apps that `to` says. Its number.
    fn hold(&mut self, ts: String, body: UiEventBody, side: Option<String>, to: To) -> u64 {
        let seq = self.next;
        self.next = seq.saturating_add(1);
        let event = UiEvent { seq, ts, body };
        // How it is now for one kind of app alone is no other's.
        let now = if to == To::KnowsNone {
            None
        } else if matches!(event.body, UiEventBody::AgentStatus { .. }) {
            Some(Now::Agent(side.clone()))
        } else if let UiEventBody::BrowserFrame(frame) = &event.body {
            Some(Now::BrowserPage(frame.session_id.clone()))
        } else if let UiEventBody::BrowserSession(session) = &event.body {
            let first = Now::Browser(session.session_id.clone());
            Some(if self.now.contains_key(&first) {
                Now::BrowserState(session.session_id.clone())
            } else {
                first
            })
        } else {
            None
        };
        if let Some(before) = now.and_then(|now| self.now.insert(now, event.seq)) {
            self.pass(before);
        }
        let kind = if matches!(event.body, UiEventBody::AgentStep { .. }) {
            Kind::Passing
        } else if matches!(
            event.body,
            UiEventBody::Activity { .. } | UiEventBody::BrowserAction(_) | UiEventBody::Schedule(_)
        ) {
            Kind::Activity
        } else {
            Kind::Said
        };
        self.count(kind, usize::saturating_add);
        let kept = Kept {
            kind,
            side,
            to,
            event,
        };
        if kept.is_message() {
            let of = self.messages.entry(kept.side.clone()).or_default();
            *of = of.saturating_add(1);
        }
        self.events.push_back(kept);
        seq
    }

    /// Lets go of one event when there are more than may be.
    fn keep_within(&mut self) {
        if self.events.len() > MAX_RETAINED {
            self.drop_one();
        }
    }

    /// The card or browser `thing` is of the side chat `chat`.
    fn know(&mut self, thing: &str, chat: &str) {
        self.things.retain(|(known, _)| known != thing);
        if self.things.len() >= MOST_THINGS {
            self.things.pop_front();
        }
        self.things.push_back((thing.to_owned(), chat.to_owned()));
    }

    /// The side chat `body` is of, if it's of one. A card's and a browser's
    /// is known from then on, as what's said of them next doesn't name it.
    fn side_of(&mut self, body: &UiEventBody) -> Option<String> {
        let (named, thing) = names(body);
        if let Some(chat) = named {
            if let Some(thing) = thing {
                self.know(thing, chat);
            }
            return Some(chat.to_owned());
        }
        let thing = thing?;
        self.things
            .iter()
            .find(|(known, _)| known == thing)
            .map(|(_, chat)| chat.clone())
    }

    /// Has `body` name the main chat when it's of a browser that goes on
    /// without its own, and that's gone (#1494).
    fn move_out(&self, body: &mut UiEventBody) {
        if let UiEventBody::BrowserSession(session) = body {
            let is_gone = |chat: &String| self.gone.contains(chat);
            if session.chat_id.as_ref().is_some_and(is_gone)
                && self.go_on.contains(&session.session_id)
            {
                session.chat_id = Some(String::from(crate::api_ops::LOCAL_CHAT));
            }
        }
    }

    /// Has the browsers of the side chat `id`, which is gone, that go on
    /// without it and haven't ended be the main chat's, with all that's held of
    /// them: that keeps its numbers, and is still for the apps that know side
    /// chats alone, which were sent it or will be. What's to be said of the
    /// move, and to whom: to those, where each is now, and to the others all
    /// they need to know of it ([`Retained::as_from_the_start`]).
    ///
    /// Nothing else is said again to an app that may have it. A handoff is a
    /// step and not a state, and one that can't follow the last ends the app's
    /// connection.
    fn browsers_out(&mut self, id: &str) -> Vec<(UiEventBody, To)> {
        let mut told = Vec::new();
        let (its, others): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.things)
            .into_iter()
            .partition(|(thing, chat)| chat == id && self.go_on.contains(thing));
        self.things = others;
        for (browser, _) in its {
            let of = |kept: &Kept| names(&kept.event.body).1 == Some(browser.as_str());
            let Some(session) = self
                .events
                .iter()
                .rev()
                .filter(|kept| of(kept))
                .find_map(|kept| {
                    if let UiEventBody::BrowserSession(session) = &kept.event.body {
                        Some(session.clone())
                    } else {
                        None
                    }
                })
            else {
                continue;
            };
            if matches!(
                session.state,
                BrowserState::Completed | BrowserState::Failed | BrowserState::Cancelled
            ) {
                self.things.push_back((browser, id.to_owned()));
                continue;
            }
            for kept in self.events.iter_mut().filter(|kept| of(kept)) {
                kept.side = None;
                kept.to = To::KnowsSides;
                if let UiEventBody::BrowserSession(session) = &mut kept.event.body {
                    session.chat_id = Some(String::from(crate::api_ops::LOCAL_CHAT));
                }
            }
            let session = UiEventBody::BrowserSession(BrowserSession {
                chat_id: Some(String::from(crate::api_ops::LOCAL_CHAT)),
                ..session
            });
            told.push((session.clone(), To::KnowsSides));
            let all = std::iter::once(session).chain(self.as_from_the_start(&browser));
            told.extend(all.map(|body| (body, To::KnowsNone)));
        }
        told
    }

    /// What an app that knows nothing of `browser` but its session is told of
    /// it: who drives, by the handoffs from the agent's turn on, then its page,
    /// which may have come after the last of them, and the code it waits for.
    fn as_from_the_start(&self, browser: &str) -> Vec<UiEventBody> {
        let mut last = [None, None, None];
        for kept in &self.events {
            let body = &kept.event.body;
            if names(body).1 != Some(browser) {
                continue;
            }
            let [control, page, code] = &mut last;
            if matches!(body, UiEventBody::BrowserControl { .. }) {
                *control = Some(body);
            } else if matches!(body, UiEventBody::BrowserFrame(_)) {
                *page = Some(body);
            } else if let UiEventBody::BrowserCode { state, .. } = body {
                *code = (*state == CodeState::Asked).then_some(body);
            }
        }
        let [control, page, code] = last;
        let mut all = Vec::new();
        if let Some(UiEventBody::BrowserControl {
            handoff,
            frame_sequence,
            ..
        }) = control
        {
            all.extend(
                steps_to(*handoff)
                    .iter()
                    .map(|handoff| UiEventBody::BrowserControl {
                        session_id: browser.to_owned(),
                        handoff: *handoff,
                        frame_sequence: *frame_sequence,
                    }),
            );
        }
        all.extend([page, code].into_iter().flatten().cloned());
        all
    }

    /// Whether `body`, of the chat `side`, is taken in: nothing of a chat
    /// that's gone is, but that a card of its closed, which an app may still
    /// show.
    fn takes(&self, body: &UiEventBody, side: Option<&String>) -> bool {
        side.is_none_or(|side| !self.gone.contains(side))
            || matches!(body, UiEventBody::ConfirmationClosed { .. })
    }

    /// The event numbered `seq` is old from now on.
    fn pass(&mut self, seq: u64) {
        let at = self.events.partition_point(|kept| kept.event.seq < seq);
        if let Some(kept) = self.events.get_mut(at) {
            kept.kind = Kind::Passing;
            self.count(Kind::Passing, usize::saturating_add);
        }
    }

    /// Counts one more or one fewer of `kind`.
    fn count(&mut self, kind: Kind, by: fn(usize, usize) -> usize) {
        match kind {
            Kind::Passing => self.passing = by(self.passing, 1),
            Kind::Activity => self.activity = by(self.activity, 1),
            Kind::Said => {}
        }
    }

    /// Lets go of the event at `at`.
    fn let_go(&mut self, at: usize) {
        let Some(gone) = self.events.remove(at) else {
            return;
        };
        self.held.remove(&gone.event.seq);
        self.now.retain(|_, seq| *seq != gone.event.seq);
        self.count(gone.kind, usize::saturating_sub);
        if gone.is_message() {
            if let Some(of) = self.messages.get_mut(&gone.side) {
                *of = of.saturating_sub(1);
            }
        }
    }

    /// The oldest event that isn't one of its chat's newest messages
    /// ([`MESSAGES_LEAST`]), nor stands for a held one.
    fn oldest_spare(&self) -> Option<usize> {
        let mut left = self.messages.clone();
        self.events.iter().position(|kept| {
            let newest = kept.is_message()
                && left.get_mut(&kept.side).is_some_and(|left| {
                    let newest = *left <= MESSAGES_LEAST;
                    *left = left.saturating_sub(1);
                    newest
                });
            !newest && !self.held.contains_key(&kept.event.seq)
        })
    }

    /// Drops one event to stay within the bound: the oldest that has passed,
    /// or the oldest activity, while there's more of it than its least, or
    /// else the oldest of all but each chat's newest messages. One that
    /// stands for a held message goes only when there's nothing else.
    fn drop_one(&mut self) {
        let first = if self.passing > PASSING_LEAST {
            Some(Kind::Passing)
        } else if self.activity > ACTIVITY_LEAST {
            Some(Kind::Activity)
        } else {
            None
        };
        let oldest = match first {
            Some(first) => self
                .events
                .iter()
                .position(|kept| kept.kind == first && !self.held.contains_key(&kept.event.seq)),
            None => self.oldest_spare(),
        };
        self.let_go(oldest.unwrap_or(0));
    }
}

/// The handoffs from the agent's turn to where `last` left it.
const fn steps_to(last: Handoff) -> &'static [Handoff] {
    match last {
        Handoff::Takeover => &[Handoff::Takeover],
        Handoff::Granted => &[Handoff::Takeover, Handoff::Granted],
        Handoff::HandBack => &[Handoff::Takeover, Handoff::Granted, Handoff::HandBack],
        Handoff::Resumed => &[],
    }
}

/// `id` when it's a side chat's: the main one has two names, as cards had
/// one of their own.
fn side(id: &str) -> Option<&str> {
    (id != crate::api_ops::LOCAL_CHAT && id != "main").then_some(id)
}

/// The side chat `body` names, if it names one, and the card or the browser
/// it's of, if it's of one.
fn names(body: &UiEventBody) -> (Option<&str>, Option<&str>) {
    let (chat, thing) = match body {
        UiEventBody::ChatMessage(message) => (Some(message.chat_id.as_str()), None),
        UiEventBody::Attachment { chat_id, .. } => (Some(chat_id.as_str()), None),
        UiEventBody::FileIn(file) => (Some(file.chat_id.as_str()), None),
        UiEventBody::FileHeld(file) => (Some(file.chat_id.as_str()), None),
        UiEventBody::FileOffered(file) => (Some(file.chat_id.as_str()), None),
        UiEventBody::FileWithheld(file) => (Some(file.chat_id.as_str()), None),
        UiEventBody::FolderOffered(folder) => (Some(folder.chat_id.as_str()), None),
        UiEventBody::AgentStatus { chat_id, .. }
        | UiEventBody::AgentStep { chat_id, .. }
        | UiEventBody::MessagesJoined { chat_id, .. } => (chat_id.as_deref(), None),
        UiEventBody::Confirmation(card) => {
            (card.chat_id.as_deref(), Some(card.confirmation_id.as_str()))
        }
        UiEventBody::ConfirmationDecided {
            confirmation_id, ..
        }
        | UiEventBody::ConfirmationClosed {
            confirmation_id, ..
        } => (None, Some(confirmation_id.as_str())),
        UiEventBody::BrowserSession(session) => (
            session.chat_id.as_deref(),
            Some(session.session_id.as_str()),
        ),
        UiEventBody::BrowserFrame(frame) => (None, Some(frame.session_id.as_str())),
        UiEventBody::BrowserAction(done) => (None, Some(done.session_id.as_str())),
        UiEventBody::BrowserControl { session_id, .. }
        | UiEventBody::BrowserCode { session_id, .. } => (None, Some(session_id.as_str())),
        UiEventBody::Activity { .. }
        | UiEventBody::Artifact(_)
        | UiEventBody::Schedule(_)
        | UiEventBody::ChatsChanged {}
        | UiEventBody::ArtifactListed(_)
        | UiEventBody::LibraryChanged {} => (None, None),
    };
    (chat.and_then(side), thing)
}

/// The API's event stream.
#[derive(Debug)]
pub struct Bus {
    state: Mutex<Retained>,
    arrived: Condvar,
    /// What's told that a held message was sent to a client: of each chat, a
    /// side one by its id. Never taken while `state` is held.
    hubs: Mutex<BTreeMap<Option<String>, LocalHub>>,
    /// What's told that the owner was told of a memory.
    told: OnceLock<MemoryTold>,
    /// What each chat was said to be doing. Taken before `state`, never
    /// while it's held.
    statuses: Statuses,
}

impl Bus {
    /// An empty bus whose first event is numbered `first`.
    #[must_use]
    pub const fn starting_at(first: u64) -> Self {
        Self {
            state: Mutex::new(Retained {
                next: first,
                events: VecDeque::new(),
                held: BTreeMap::new(),
                activity: 0,
                passing: 0,
                now: BTreeMap::new(),
                messages: BTreeMap::new(),
                things: VecDeque::new(),
                gone: BTreeSet::new(),
                go_on: VecDeque::new(),
                begun: BTreeMap::new(),
            }),
            arrived: Condvar::new(),
            hubs: Mutex::new(BTreeMap::new()),
            told: OnceLock::new(),
            statuses: Statuses::new(),
        }
    }

    /// An empty bus numbered from now: the microseconds since the epoch.
    #[must_use]
    pub fn starting_now() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |since| {
                u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
            });
        Self::starting_at(now)
    }

    fn state(&self) -> MutexGuard<'_, Retained> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds an event with `body` at `ts`, and returns its number. An
    /// estimate of a streamed reply's tokens takes the place of one held
    /// just before it (WO-064): a long stream, told twice a second, keeps
    /// one event, not thousands pushing older ones out.
    pub fn push(&self, ts: String, body: UiEventBody) -> u64 {
        self.push_kept(ts, body, None)
    }

    /// Tells `hub`, the main chat's, each held message of that chat a client
    /// is sent from now on.
    pub fn tells(&self, hub: &LocalHub) {
        self.tells_in(crate::api_ops::LOCAL_CHAT, hub);
    }

    /// [`Self::tells`], of the chat `chat_id`, whose `hub` is.
    pub(crate) fn tells_in(&self, chat_id: &str, hub: &LocalHub) {
        self.hubs()
            .insert(side(chat_id).map(str::to_owned), hub.clone());
    }

    fn hubs(&self) -> MutexGuard<'_, BTreeMap<Option<String>, LocalHub>> {
        self.hubs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `told` be given the id of each memory a client is told of from now
    /// on, of those put here by [`Self::push_untold`].
    pub fn tells_of_memories(&self, told: Box<dyn Fn(&str) + Send + Sync>) {
        let _ = self.told.set(MemoryTold(told));
    }

    /// The event numbered `seq` was sent to a client: if it stands for a
    /// held message, or a memory the owner has yet to be told of, that has
    /// reached one.
    pub fn sent(&self, seq: u64) {
        let held = self.state().held.remove(&seq);
        match held {
            Some(For::Message(chat, number)) => {
                let hub = self.hubs().get(&chat).cloned();
                if let Some(hub) = hub {
                    hub.reached(number);
                }
            }
            Some(For::Memory(id)) => {
                if let Some(MemoryTold(told)) = self.told.get() {
                    told(&id);
                }
            }
            None => {}
        }
    }

    /// Whether an event here stands for the message the chat `chat_id` holds
    /// as `number`, and no client was sent it yet.
    #[must_use]
    pub fn holds(&self, chat_id: &str, number: u64) -> bool {
        let of = For::Message(side(chat_id).map(str::to_owned), number);
        self.state().held.values().any(|held| *held == of)
    }

    /// [`Self::push`], the event standing for the message held as `held`, if
    /// it does. One no client was sent yet isn't pushed out by newer events:
    /// one that stands for none goes instead.
    ///
    /// What's said of a side chat that was deleted isn't held or sent
    /// (WO-078): its number is that of the event before it.
    pub fn push_kept(&self, ts: String, body: UiEventBody, held: Option<u64>) -> u64 {
        let held = held.map(|number| {
            let chat = names(&body).0;
            For::Message(chat.map(str::to_owned), number)
        });
        self.push_for(ts, body, held)
    }

    /// [`Self::push`], the event telling the owner of the memory listed as
    /// `id`, of which they've yet to be told: held as a message is, and once a
    /// client was sent it, [`Self::tells_of_memories`]'s is given `id`.
    pub fn push_untold(&self, ts: String, body: UiEventBody, id: String) -> u64 {
        self.push_for(ts, body, Some(For::Memory(id)))
    }

    /// Takes back what [`Self::push_untold`] put here as `id`, if no client was
    /// sent it: it isn't so any more.
    pub(crate) fn take_back(&self, id: &str) {
        let mut state = self.state();
        let of = For::Memory(id.to_owned());
        let held: Vec<u64> = state
            .held
            .iter()
            .filter(|(_, held)| **held == of)
            .map(|(seq, _)| *seq)
            .collect();
        for seq in held {
            let its = |kept: &Kept| kept.event.seq == seq;
            if let Some(at) = state.events.iter().position(its) {
                state.let_go(at);
            }
        }
    }

    /// [`Self::push`], the event standing for `held` until a client was sent
    /// it.
    fn push_for(&self, ts: String, mut body: UiEventBody, held: Option<For>) -> u64 {
        let mut state = self.state();
        state.move_out(&mut body);
        let side = state.side_of(&body);
        if !state.takes(&body, side.as_ref()) {
            return state.next.saturating_sub(1);
        }
        if is_estimate(&body)
            && state
                .events
                .back()
                .is_some_and(|last| is_estimate(&last.event.body) && last.side == side)
        {
            let last = state.events.len().saturating_sub(1);
            state.let_go(last);
        }
        let seq = state.hold(ts, body, side, To::Every);
        if let Some(held) = held {
            state.held.insert(seq, held);
        }
        state.keep_within();
        drop(state);
        self.arrived.notify_all();
        seq
    }

    /// The browser `session_id` begins in the chat `chat_id`: what's said of
    /// it is of that chat from the first, which names none (WO-078). One that
    /// `goes_on` without that chat is the main one's once it's deleted (#1494).
    pub(crate) fn browser_in(&self, session_id: &str, chat_id: &str, goes_on: bool) {
        let Some(chat) = side(chat_id) else {
            return;
        };
        let mut state = self.state();
        if goes_on {
            if state.go_on.len() >= MOST_THINGS {
                state.go_on.pop_front();
            }
            state.go_on.push_back(session_id.to_owned());
        }
        if !goes_on || !state.gone.contains(chat) {
            state.know(session_id, chat);
        }
    }

    /// The chat `id` is watched from now on: what it does is told, first as
    /// it is now, by [`Self::answering`].
    pub(crate) fn watched(&self, id: &str) {
        self.statuses.watched(id);
    }

    /// The chat `id` answers `now`, by its hub's word: each chat whose status
    /// that changes is told of.
    pub(crate) fn answering(&self, id: &str, now: Option<Answered<'_>>) {
        self.statuses.tell(id, now, |body| {
            self.push(Timestamp::now().to_string(), body);
        });
    }

    /// The side chat `id` was deleted (WO-078): what's held of it goes, and
    /// nothing more of it is held or sent. The browsers that work it had
    /// scheduled has open go on in the main chat (#1494), told there at once:
    /// what they say next comes after that.
    pub(crate) fn forget_chat(&self, id: &str) {
        let mut state = self.state();
        state.gone.insert(id.to_owned());
        let told = state.browsers_out(id);
        for at in (0..state.events.len()).rev() {
            let its = |kept: &Kept| kept.side.as_deref() == Some(id);
            if state.events.get(at).is_some_and(its) {
                state.let_go(at);
            }
        }
        state.messages.remove(&Some(id.to_owned()));
        state.begun.remove(&Some(id.to_owned()));
        for (body, to) in told {
            state.hold(Timestamp::now().to_string(), body, None, to);
            state.keep_within();
        }
        drop(state);
        self.arrived.notify_all();
        self.hubs().remove(&Some(id.to_owned()));
        self.statuses.forget(id, |body| {
            self.push(Timestamp::now().to_string(), body);
        });
    }

    /// A new conversation begins in the chat `chat_id`: what's held of it so far
    /// is of those before.
    pub(crate) fn begins(&self, chat_id: &str) {
        let mut state = self.state();
        let next = state.next;
        state.begun.insert(side(chat_id).map(str::to_owned), next);
    }

    /// Takes what the owner asked out of each status of the chat `chat_id`, or
    /// with none of every chat's, whose detail `goes`: that the agent worked
    /// then stays, and isn't said again with those words.
    fn unsay_status(&self, chat_id: Option<&str>, goes: impl Fn(&str) -> bool) {
        self.statuses.unsay(chat_id, &goes);
        let mut state = self.state();
        for kept in &mut state.events {
            let its = chat_id.is_none_or(|id| kept.side.as_deref() == side(id));
            if let UiEventBody::AgentStatus { detail, .. } = &mut kept.event.body {
                if its && goes(detail) {
                    detail.clear();
                }
            }
        }
    }

    /// The owner deleted a message of theirs, which says `says` or starts so,
    /// and that a run was given in the chat `chat_id` at `at`, in Unix seconds:
    /// it's not held, nor sent again. `rest` says what else is in a message that
    /// has it in it.
    ///
    /// Of those that say the same it's the newest one there was by then. One
    /// shown again after a restart is as old as that, and may hold others sent
    /// with it: those stay.
    pub(crate) fn unsay<R>(&self, chat_id: &str, (at, says): (i64, &str), rest: R)
    where
        R: Fn(&str) -> Option<String>,
    {
        let shown = crate::api_ops::status_detail(says);
        self.unsay_status(Some(chat_id), |detail| detail == shown);
        let mut state = self.state();
        let mut found: Option<(u8, usize, String)> = None;
        for (here, kept) in state.events.iter().enumerate() {
            let said = kept.says(chat_id, ChatAuthor::User);
            let Some(left) = said.and_then(&rest) else {
                continue;
            };
            let ts = kept.event.ts.parse::<Timestamp>();
            let fits = match (left.is_empty(), ts.is_ok_and(|ts| ts.as_second() <= at)) {
                (true, true) => 2,
                (true, false) => 1,
                (false, _) => 0,
            };
            let last = found.as_ref().map(|(fits, ..)| *fits);
            if last.is_none_or(|last| fits > last || (fits == 2 && last == 2)) {
                found = Some((fits, here, left));
            }
        }
        let Some((_, here, left)) = found else {
            return;
        };
        if left.is_empty() {
            state.let_go(here);
        } else if let Some(Kept {
            event:
                UiEvent {
                    body: UiEventBody::ChatMessage(message),
                    ..
                },
            ..
        }) = state.events.get_mut(here)
        {
            message.text = left;
        }
        drop(state);
    }

    /// The owner deleted all they said, in every chat.
    pub(crate) fn unsay_all(&self) {
        self.unsay_status(None, |_| true);
        let mut state = self.state();
        for here in (0..state.events.len()).rev() {
            let theirs = |kept: &Kept| matches!(&kept.event.body, UiEventBody::ChatMessage(message) if message.author == ChatAuthor::User);
            if state.events.get(here).is_some_and(theirs) {
                state.let_go(here);
            }
        }
    }

    /// The exchange `gone` of the chat `chat_id` went with what the owner
    /// deleted: its answer isn't held, nor sent again, nor, with `both`, what
    /// they said in it: then the open conversation goes, so what's held from
    /// before it began stays. An answer that says the same as another is told by
    /// what it's an answer to. Where that's held no more, it's the first of
    /// them, as the oldest are let go first.
    pub(crate) fn unsay_exchange(&self, chat_id: &str, gone: &ChatExchange, both: bool) {
        if both {
            let shown = shown_of(&gone.user);
            self.unsay_status(Some(chat_id), |detail| shown.contains(detail));
        }
        let mut state = self.state();
        let says = |here: &usize, author| state.events.get(*here)?.says(chat_id, author);
        let all = state.events.len();
        let began = state.begun.get(&side(chat_id).map(str::to_owned));
        let from = began.filter(|_| both).map_or(0, |began| {
            state.events.partition_point(|kept| kept.event.seq < *began)
        });
        let asked = (from..all)
            .find(|here| {
                says(here, ChatAuthor::User).is_some_and(|said| without(&gone.user, said).is_some())
            })
            .unwrap_or(from);
        let answer = (asked..all)
            .find(|here| says(here, ChatAuthor::Agent) == Some(gone.assistant.as_str()));
        let mut go: Vec<usize> = answer.into_iter().collect();
        let mut left = gone.user.clone();
        let before = if both { answer.unwrap_or(all) } else { from };
        for here in (from..before).rev() {
            let said = says(&here, ChatAuthor::User).and_then(|said| without(&left, said));
            if let Some(rest) = said {
                go.push(here);
                left = rest;
            }
            if left.is_empty() {
                break;
            }
        }
        // The last first, so those before it stay where they are.
        for here in go {
            state.let_go(here);
        }
    }

    /// Adds `event` as activity, with its feed state.
    pub fn push_activity(&self, event: ActivityEvent) -> u64 {
        let state = activity_state(&event.kind);
        self.push(event.ts.clone(), UiEventBody::Activity { event, state })
    }

    /// The retained events numbered after `seq` (all of them for `None`).
    #[must_use]
    pub fn after(&self, seq: Option<u64>) -> Vec<UiEvent> {
        self.told_after(seq)
            .into_iter()
            .map(|told| told.event)
            .collect()
    }

    /// [`Self::after`], each with whether it's of a side chat.
    fn told_after(&self, seq: Option<u64>) -> Vec<Told> {
        self.state()
            .events
            .iter()
            .filter(|kept| seq.is_none_or(|seq| kept.event.seq > seq))
            .map(Kept::told)
            .collect()
    }

    /// The number of the newest event retained that `sent` says a client
    /// is sent: what a client that has it, or a later one, waits no
    /// longer for. None when there is none.
    #[must_use]
    pub(crate) fn newest(&self, sent: impl Fn(Told) -> bool) -> Option<u64> {
        self.state()
            .events
            .iter()
            .rev()
            .find(|kept| sent(kept.told()))
            .map(|kept| kept.event.seq)
    }

    /// The events after `seq`, waiting up to `wait` for one to arrive
    /// when there are none yet.
    #[must_use]
    pub fn wait_after(&self, seq: Option<u64>, wait: Duration) -> Vec<UiEvent> {
        let told = self.wait_told(seq, wait);
        told.into_iter().map(|told| told.event).collect()
    }

    /// [`Self::wait_after`], each with whether it's of a side chat.
    pub(crate) fn wait_told(&self, seq: Option<u64>, wait: Duration) -> Vec<Told> {
        // Waits while nothing is held after the mark.
        let waiting = |state: &mut Retained| match seq {
            Some(seq) => state.events.back().is_none_or(|last| last.event.seq <= seq),
            None => state.events.is_empty(),
        };
        drop(self.arrived.wait_timeout_while(self.state(), wait, waiting));
        self.told_after(seq)
    }
}

/// What the agent's status may have said while it answered `user`, all the owner
/// said in an exchange: which messages that's made of isn't known, only that an
/// empty line stands between them.
fn shown_of(user: &str) -> BTreeSet<String> {
    let starts = std::iter::once(0).chain(user.match_indices("\n\n").map(|(at, _)| at + 2));
    let from = starts.filter_map(|at| user.get(at..));
    from.flat_map(|rest| [rest, rest.split("\n\n").next().unwrap_or_default()])
        .map(crate::api_ops::status_detail)
        .collect()
}

/// Whether `body` is an estimate of a streamed reply's tokens (WO-064).
const fn is_estimate(body: &UiEventBody) -> bool {
    matches!(
        body,
        UiEventBody::AgentStep {
            estimated: true,
            ..
        }
    )
}

/// Follows the activity log: each complete line read since the last
/// look becomes one event on the bus.
#[derive(Debug)]
pub struct Follower {
    log: PathBuf,
    offset: u64,
    partial: Vec<u8>,
    /// Whether the log's older copy ([`crate::audit_log::older`]) is
    /// still to be read: once, first.
    older_first: bool,
    /// The older copy's length and time when last looked at: it changes
    /// only when the log moves to it.
    older_seen: Option<(u64, SystemTime)>,
}

impl Follower {
    /// A follower of `log` from its start: its older copy, then the log.
    #[must_use]
    pub const fn new(log: PathBuf) -> Self {
        Self {
            log,
            offset: 0,
            partial: Vec::new(),
            older_first: true,
            older_seen: None,
        }
    }

    /// The log followed.
    #[must_use]
    pub fn log(&self) -> &Path {
        &self.log
    }

    /// Reads what the log gained since the last look and pushes each
    /// complete line onto `bus`; returns how many events it pushed.
    ///
    /// A line still being written waits for its newline. A line that is
    /// not an activity event is skipped, and logged. When the log moved
    /// to its older copy, the rest of what it held is read there, and the
    /// log again from its start; a log that shrank otherwise was replaced,
    /// and is read again from its start.
    pub fn poll(&mut self, bus: &Bus) -> usize {
        let Some(Gained { older, log }) = self.look() else {
            return 0;
        };
        // Read once the log is let go: its writers wait for it, and the
        // owner's requests are among them.
        let before = older.map_or(0, |older| {
            let pushed = self.push(&older, bus);
            // A line the older copy left unfinished isn't the log's.
            self.partial.clear();
            pushed
        });
        before.saturating_add(self.push(&log, bus))
    }

    /// What the log, and its older copy, gained since the last look, the
    /// log held only meanwhile. None when there's no log.
    fn look(&mut self) -> Option<Gained> {
        let mut file = File::open(&self.log).ok()?;
        // Held as its writers hold it, so it can't move during the look.
        if let Err(error) = hatchling_sys::flock_shared(&file) {
            tracing::warn!(%error, log = %self.log.display(), "the activity log couldn't be held while read");
        }
        let copy = crate::audit_log::older(&self.log);
        let stamp = std::fs::metadata(&copy)
            .and_then(|meta| Ok((meta.len(), meta.modified()?)))
            .ok();
        let length = file.metadata().map_or(0, |meta| meta.len());
        let mut older = None;
        if std::mem::take(&mut self.older_first) {
            older = read_from(&copy, 0);
            self.older_seen = stamp;
        } else if stamp.is_some() && stamp != self.older_seen {
            self.older_seen = stamp;
            // A move leaves the copy longer than the log, which starts
            // again; one that failed part way leaves the log whole.
            if let Some((copied, _)) = stamp.filter(|(copied, _)| length < *copied) {
                // A copy shorter than what was read is a second move's:
                // the first's rest is gone, and the copy is all unread.
                let from = if copied < self.offset {
                    tracing::warn!(log = %self.log.display(), "the activity log moved twice since it was read: what moved first is skipped");
                    self.partial.clear();
                    0
                } else {
                    self.offset
                };
                older = Some(read_from(&copy, from).unwrap_or_default());
                self.offset = 0;
            }
        }
        if length < self.offset {
            self.offset = 0;
            self.partial.clear();
        }
        let log = rest_of(&mut file, self.offset).unwrap_or_default();
        self.offset = self
            .offset
            .saturating_add(u64::try_from(log.len()).unwrap_or(u64::MAX));
        Some(Gained { older, log })
    }

    /// Pushes each line `gained` completes onto `bus`, and keeps the one it
    /// doesn't: how many events it pushed.
    fn push(&mut self, gained: &[u8], bus: &Bus) -> usize {
        self.partial.extend_from_slice(gained);
        let text = std::mem::take(&mut self.partial);
        let whole = text
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |end| end.saturating_add(1));
        let (lines, rest) = text.split_at(whole);
        let mut pushed = 0_usize;
        for line in lines.split(|byte| *byte == b'\n') {
            if line.is_empty() {
                continue;
            }
            match serde_json::from_slice::<ActivityEvent>(line) {
                Ok(event) => {
                    bus.push_activity(event);
                    pushed = pushed.saturating_add(1);
                }
                Err(error) => {
                    let damaged = crate::error::damaged_at(&error);
                    tracing::warn!(%damaged, log = %self.log.display(), "activity log line is not an activity event: skipped");
                }
            }
        }
        self.partial = rest.to_vec();
        pushed
    }

    /// Follows the log forever, looking every `poll`.
    pub fn follow(&mut self, bus: &Bus, poll: Duration) -> ! {
        loop {
            self.poll(bus);
            std::thread::sleep(poll);
        }
    }
}

/// What a look found the activity log gained.
#[derive(Debug)]
struct Gained {
    /// In its older copy, when there's anything of it still to be read.
    older: Option<Vec<u8>>,
    /// In the log.
    log: Vec<u8>,
}

/// The file at `path` from `from` to its end, if it can be read.
fn read_from(path: &Path, from: u64) -> Option<Vec<u8>> {
    rest_of(&mut File::open(path).ok()?, from)
}

/// `file` from `from` to its end, if it can be read.
fn rest_of(file: &mut File, from: u64) -> Option<Vec<u8>> {
    let mut rest = Vec::new();
    file.seek(SeekFrom::Start(from)).ok()?;
    file.read_to_end(&mut rest).ok()?;
    Some(rest)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use hatchling_core::subagent::SubagentEvent;
    use hatchling_core::ui::{
        ActivityState, Actor, ApiOutcome, ApiRequest, BrowserAction, BrowserFrame, BrowserSession,
        BrowserState, ChatAuthor, ChatMessage, Handoff, ScheduleNotice,
    };

    use hatchling_core::ui::AgentState;

    use super::*;

    /// What's told that a memory was sent is shown by its name.
    #[test]
    fn what_is_told_of_a_memory_is_shown_by_its_name() {
        let told = MemoryTold(Box::new(|_| {}));
        assert_eq!(format!("{told:?}"), "MemoryTold");
    }

    fn call(id: &str) -> ActivityEvent {
        ActivityEvent {
            event_id: id.to_owned(),
            ts: String::from("2026-10-07T09:00:00Z"),
            run_id: String::from("api"),
            kind: SubagentEvent::ApiCall {
                caller: String::from("uid 1000"),
                capabilities: Vec::new(),
                request: ApiRequest::Hello,
                outcome: ApiOutcome::Served,
            },
        }
    }

    fn chat(text: &str) -> UiEventBody {
        UiEventBody::ChatMessage(ChatMessage {
            chat_id: String::from("local"),
            message_id: String::from("m"),
            author: ChatAuthor::Agent,
            run: None,
            out_of_steps: false,
            remembered: None,
            brings_back: None,
            spoken: false,
            text: text.to_owned(),
        })
    }

    fn seqs(events: &[UiEvent]) -> Vec<u64> {
        events.iter().map(|event| event.seq).collect()
    }

    #[test]
    fn events_are_numbered_in_order_and_replayed_after_a_mark() {
        let bus = Bus::starting_at(100);
        assert!(bus.after(None).is_empty());
        assert_eq!(bus.push(String::from("t1"), chat("a")), 100);
        assert_eq!(bus.push_activity(call("e1")), 101);
        assert_eq!(bus.push(String::from("t3"), chat("c")), 102);
        assert_eq!(seqs(&bus.after(None)), [100, 101, 102]);
        assert_eq!(seqs(&bus.after(Some(100))), [101, 102]);
        assert!(bus.after(Some(102)).is_empty());
        let activity = bus.after(Some(100)).into_iter().next().unwrap();
        assert_eq!(activity.ts, "2026-10-07T09:00:00Z");
        assert!(matches!(
            activity.body,
            UiEventBody::Activity {
                state: ActivityState::Success,
                ..
            }
        ));
        let later = Bus::starting_now();
        assert!(
            later.push(String::new(), chat("x")) > 1_700_000_000_000_000,
            "numbered from the epoch, in microseconds"
        );
    }

    #[test]
    fn the_oldest_events_go_past_the_retention_bound() {
        let bus = Bus::starting_at(1);
        for _ in 0..=MAX_RETAINED {
            bus.push(String::new(), chat("x"));
        }
        let held = bus.after(None);
        assert_eq!(held.len(), MAX_RETAINED);
        assert_eq!(held.first().map(|event| event.seq), Some(2));
    }

    /// How many of the events held are of `of`.
    fn count(bus: &Bus, of: Kind) -> usize {
        bus.state()
            .events
            .iter()
            .filter(|kept| kept.kind == of)
            .count()
    }

    const fn step(tokens: Option<u64>, estimated: bool) -> UiEventBody {
        UiEventBody::AgentStep {
            tool: None,
            tokens,
            loading: None,
            busy: false,
            estimated,
            chat_id: None,
        }
    }

    fn many(bus: &Bus, count: usize, body: impl Fn() -> UiEventBody) {
        for _ in 0..count {
            bus.push(String::new(), body());
        }
    }

    fn calls(bus: &Bus, count: usize) {
        for _ in 0..count {
            bus.push_activity(call("e"));
        }
    }

    /// What was said stays, however long the activity log that's read onto
    /// the bus after it (#1409): only older activity makes room.
    #[test]
    fn activity_doesnt_push_the_chat_off_the_bus() {
        let bus = Bus::starting_at(1);
        many(&bus, 100, || chat("said"));
        calls(&bus, 10_000);
        let kept = seqs(&bus.after(None));
        assert_eq!(kept.len(), MAX_RETAINED);
        assert!(kept.iter().take(100).copied().eq(1..=100), "chat was lost");
        let first = 10_100 - u64::try_from(MAX_RETAINED).unwrap() + 100;
        assert_eq!(kept.get(100), Some(&(first + 1)), "the newest stay");
        assert_eq!(kept.last(), Some(&10_100));
    }

    /// Nor do ten thousand tool calls, two steps and a line of activity
    /// each: the steps go first, and what the agent is doing now is held
    /// though all of them came after it.
    #[test]
    fn tool_calls_dont_push_the_chat_off_the_bus() {
        let bus = Bus::starting_at(1);
        many(&bus, 100, || chat("said"));
        let working = || UiEventBody::AgentStatus {
            state: AgentState::Working,
            detail: String::new(),
            chat_id: None,
            waits_for: None,
        };
        many(&bus, 2, working);
        for _ in 0..10_000 {
            many(&bus, 2, || step(None, false));
            calls(&bus, 1);
        }
        let kept = seqs(&bus.after(None));
        assert_eq!(kept.len(), MAX_RETAINED);
        assert!(kept.iter().take(100).copied().eq(1..=100), "chat was lost");
        assert_eq!(kept.get(100), Some(&102), "what it does now, not before");
        assert_eq!(count(&bus, Kind::Passing), PASSING_LEAST);
        assert_eq!(kept.last(), Some(&30_102));
    }

    /// What one command in the browser `id` tells an app: what was done, how
    /// the browser is, and its page.
    fn command(bus: &Bus, id: &str, number: u64) {
        let (session_id, words) = (id.to_owned(), format!("{number}"));
        let done = BrowserAction {
            session_id: session_id.clone(),
            by: Actor::Agent,
            narration: words.clone(),
        };
        let state = BrowserSession {
            session_id: session_id.clone(),
            chat_id: None,
            title: String::new(),
            site: String::new(),
            state: BrowserState::Running,
            step: words.clone(),
            last_confirmed: String::new(),
        };
        let page = BrowserFrame {
            session_id,
            sequence: number,
            captured_at: String::new(),
            title: words,
            image: None,
        };
        bus.push(String::new(), UiEventBody::BrowserSession(state));
        bus.push(String::new(), UiEventBody::BrowserFrame(page));
        bus.push(String::new(), UiEventBody::BrowserAction(done));
    }

    /// Nor does long work in a browser (#1413). An app that opens then is
    /// told of each browser first that there's one, and last how it is and
    /// its page as it is, however long ago that was.
    #[test]
    fn browser_work_doesnt_push_the_chat_off_the_bus() {
        let bus = Bus::starting_at(1);
        many(&bus, 100, || chat("said"));
        (1..=3).for_each(|number| command(&bus, "idle", number));
        calls(&bus, 5_000);
        for number in 1..=2_000 {
            many(&bus, 3, || step(None, false));
            command(&bus, "busy", number);
        }
        let kept = bus.after(None);
        assert_eq!(kept.len(), MAX_RETAINED);
        assert!(
            seqs(&kept).iter().take(100).copied().eq(1..=100),
            "chat was lost"
        );
        let told = |id: &str| {
            let (mut states, mut pages, mut first) = (Vec::new(), Vec::new(), None);
            for event in &kept {
                let of = if let UiEventBody::BrowserSession(session) = &event.body {
                    states.push(session.step.clone());
                    &session.session_id
                } else if let UiEventBody::BrowserFrame(frame) = &event.body {
                    pages.push(frame.sequence);
                    &frame.session_id
                } else if let UiEventBody::BrowserAction(done) = &event.body {
                    &done.session_id
                } else {
                    continue;
                };
                if of == id && first.is_none() {
                    first = Some(matches!(event.body, UiEventBody::BrowserSession(_)));
                }
            }
            (states, pages, first)
        };
        let (states, pages, first) = told("idle");
        assert_eq!(first, Some(true), "an app has to know of it first");
        // Both browsers' are listed: the idle one's first and last, then the
        // busy one's first, and the newest few of what has passed.
        assert_eq!(
            states.get(..3),
            Some(&["1", "3", "1"].map(String::from)[..])
        );
        assert_eq!(states.last().map(String::as_str), Some("2000"));
        assert_eq!((pages.first(), pages.last()), (Some(&3), Some(&2_000)));
        assert_eq!(told("busy").2, Some(true));
        assert_eq!(count(&bus, Kind::Passing), PASSING_LEAST);
        assert_eq!(
            count(&bus, Kind::Activity),
            MAX_RETAINED - 100 - PASSING_LEAST - 6
        );
    }

    /// `body` said in the chat `id`.
    fn chat_in(id: &str, text: &str) -> UiEventBody {
        let mut body = chat(text);
        if let UiEventBody::ChatMessage(message) = &mut body {
            message.chat_id = id.to_owned();
        }
        body
    }

    /// What's held, by the chat each event is of: only its messages' words.
    fn said_in(bus: &Bus, id: &str) -> Vec<String> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::ChatMessage(message) = event.body {
                    (message.chat_id == id).then_some(message.text)
                } else {
                    None
                }
            })
            .collect()
    }

    /// `text` said by `author` in the chat `id` at `at`, on `bus`.
    fn says_at(bus: &Bus, id: &str, (author, text): (ChatAuthor, &str), at: i64) {
        let mut body = chat_in(id, text);
        if let UiEventBody::ChatMessage(message) = &mut body {
            message.author = author;
        }
        let ts = Timestamp::from_second(at).unwrap().to_string();
        bus.push(ts, body);
    }

    /// Where each message that says it is younger than the deleted one, as after
    /// a restart, the first of them goes, and one by itself before one sent
    /// with others.
    #[test]
    fn of_messages_shown_again_the_first_by_itself_goes() {
        let bus = Bus::starting_at(1);
        for (text, at) in [("one\n\nsame", 10), ("same", 20), ("same", 30)] {
            says_at(&bus, "local", (ChatAuthor::User, text), at);
        }
        let left = || -> Vec<i64> {
            let shown = bus.after(None);
            let at = shown.iter().map(|event| event.ts.parse::<Timestamp>());
            at.map(|ts| ts.unwrap().as_second()).collect()
        };
        bus.unsay("local", (5, "same"), |said| without(said, "same"));
        assert_eq!(left(), [10, 30]);
        bus.unsay("local", (5, "same"), |said| without(said, "same"));
        assert_eq!(left(), [10]);
        assert_eq!(said_in(&bus, "local"), ["one\n\nsame"]);
        bus.unsay("local", (5, "same"), |said| without(said, "same"));
        assert_eq!(said_in(&bus, "local"), ["one"]);
    }

    /// A deleted message goes, in its chat alone: of those that say the same,
    /// the newest there was when a run was given it. One sent with others
    /// leaves them.
    #[test]
    fn a_deleted_message_is_neither_held_nor_sent_again() {
        let bus = Bus::starting_at(1);
        for (id, text, at) in [
            ("local", "same", 10),
            ("local", "same", 20),
            ("local", "same", 40),
            ("chat-1", "same", 20),
            ("local", "one\n\ntwo\n\nthree", 50),
        ] {
            says_at(&bus, id, (ChatAuthor::User, text), at);
        }
        says_at(&bus, "local", (ChatAuthor::Agent, "same"), 60);
        bus.unsay("local", (30, "same"), |said| without(said, "same"));
        let ts: Vec<i64> = bus
            .after(None)
            .iter()
            .map(|event| event.ts.parse::<Timestamp>().unwrap().as_second())
            .collect();
        assert_eq!(ts, [10, 40, 20, 50, 60]);
        // Shown again after a restart, they're younger than the message is.
        for text in ["same", "two", "not there"] {
            bus.unsay("local", (5, text), |said| without(said, text));
        }
        assert_eq!(said_in(&bus, "local"), ["same", "one\n\nthree", "same"]);
        assert_eq!(said_in(&bus, "chat-1"), ["same"]);
        bus.unsay_all();
        assert_eq!(said_in(&bus, "local"), ["same"], "the agent's stays");
        assert_eq!(said_in(&bus, "chat-1"), [""; 0]);
    }

    /// What the agent works on is told in the owner's words, so those go from
    /// there with the message, in its chat alone, and aren't told again when
    /// something else changes: that it worked stays. Nothing an app is sent
    /// says a word of what was deleted.
    #[test]
    fn a_deleted_message_leaves_what_the_agent_works_on() {
        let asks = "Plan the quillmere trip.\nAnd book it.";
        let next = "Feed the ostrander cat.";
        let bus = Bus::starting_at(1);
        for id in ["local", "chat-1", "chat-2"] {
            bus.watched(id);
            let now = Answered {
                text: if id == "chat-2" { next } else { asks },
                taken: id == "local",
            };
            says_at(&bus, id, (ChatAuthor::User, now.text), 10);
            bus.answering(id, Some(now));
        }
        let holds = |words: &str| {
            let all = serde_json::to_string(&bus.after(None)).unwrap();
            all.matches(words).count()
        };
        assert_eq!((holds("quillmere"), holds("ostrander")), (4, 2));
        for id in ["local", "chat-1"] {
            bus.unsay(id, (10, asks), |said| without(said, asks));
            assert_eq!(holds("quillmere"), if id == "local" { 2 } else { 0 });
        }
        let worked = |body: &UiEventBody| matches!(body, UiEventBody::AgentStatus { state, .. } if *state == AgentState::Working);
        let count = |bus: &Bus| {
            bus.after(None)
                .iter()
                .filter(|event| worked(&event.body))
                .count()
        };
        let before = count(&bus);
        assert!(before >= 3, "that it worked stays");
        // The run in the main chat is over: the others wait for it no more.
        bus.answering("local", None);
        assert!(count(&bus) > before, "each says so");
        assert_eq!((holds("quillmere"), holds("ostrander")), (0, 3));
        bus.unsay_all();
        assert_eq!(holds("ostrander"), 0);
    }

    /// A conversation that goes takes what the agent was told to work on in it,
    /// whichever of its messages that was, and nothing of the one before, though
    /// the same was said there. Said to be kept or not, it goes: a message the
    /// store let go of first is no more in the way than one that's there.
    #[test]
    fn a_conversation_that_goes_leaves_the_one_before() {
        let status = |detail: &str| UiEventBody::AgentStatus {
            state: AgentState::Working,
            detail: detail.to_owned(),
            chat_id: None,
            waits_for: None,
        };
        for gone_first in [true, false] {
            let bus = Bus::starting_at(1);
            for _ in 0..2 {
                bus.begins("local");
                for text in ["Good morning.", "Is it raining?\n\nAnd cold?"] {
                    says_at(&bus, "local", (ChatAuthor::User, text), 10);
                }
                bus.push(String::new(), status("Is it raining?\u{2026}"));
                says_at(&bus, "local", (ChatAuthor::Agent, "Yes."), 11);
            }
            if gone_first {
                bus.unsay("local", (10, "Good morning."), |said| {
                    without(said, "Good morning.")
                });
            }
            let gone = ChatExchange {
                user: String::from("Good morning.\n\nIs it raining?\n\nAnd cold?"),
                assistant: String::from("Yes."),
            };
            bus.unsay_exchange("local", &gone, true);
            let left = ["Good morning.", "Is it raining?\n\nAnd cold?", "Yes."];
            assert_eq!(said_in(&bus, "local"), left, "{gone_first}");
            let worked = bus.after(None).into_iter().filter_map(|event| {
                if let UiEventBody::AgentStatus { detail, .. } = event.body {
                    Some(detail)
                } else {
                    None
                }
            });
            assert_eq!(worked.collect::<Vec<_>>(), ["", ""]);
        }
    }

    /// The question was let go of before its answer, as the older event: the
    /// answer that goes is then the first of those that say the same.
    #[test]
    fn an_answer_whose_question_is_gone_goes_first() {
        let bus = Bus::starting_at(1);
        says_at(&bus, "local", (ChatAuthor::Agent, "Yes."), 10);
        says_at(&bus, "local", (ChatAuthor::User, "second"), 11);
        says_at(&bus, "local", (ChatAuthor::Agent, "Yes."), 12);
        let gone = ChatExchange {
            user: String::from("first"),
            assistant: String::from("Yes."),
        };
        bus.unsay_exchange("local", &gone, false);
        assert_eq!(said_in(&bus, "local"), ["second", "Yes."]);
    }

    /// An answer that went with a deleted message is told from another that
    /// says the same by what it answers. With all the owner said in it, that
    /// goes too, sent at once or one after the other.
    #[test]
    fn a_deleted_exchanges_answer_goes() {
        let exchange = |user: &str| ChatExchange {
            user: user.to_owned(),
            assistant: String::from("Yes."),
        };
        let bus = Bus::starting_at(1);
        for text in ["first", "second", "third"] {
            says_at(&bus, "local", (ChatAuthor::User, text), 10);
            says_at(&bus, "local", (ChatAuthor::Agent, "Yes."), 11);
        }
        bus.unsay_exchange("local", &exchange("second"), false);
        assert_eq!(
            said_in(&bus, "local"),
            ["first", "Yes.", "second", "third", "Yes."]
        );
        bus.unsay_exchange("chat-1", &exchange("first"), true);
        assert_eq!(said_in(&bus, "local").len(), 5, "another chat's stays");
        bus.unsay_exchange("local", &exchange("second\n\nthird"), true);
        assert_eq!(said_in(&bus, "local"), ["first", "Yes."]);
    }

    /// A busy chat doesn't push a quiet one out: each keeps its newest
    /// messages, whichever is busy, and the busy one is held to the rest
    /// (WO-078).
    #[test]
    fn a_busy_chat_doesnt_push_a_quiet_one_off_the_bus() {
        let count = |bus: &Bus, id: &str| said_in(bus, id).len();
        for (quiet, busy) in [("local", "chat-1"), ("chat-1", "local")] {
            let bus = Bus::starting_at(1);
            for number in 0..MESSAGES_LEAST + 10 {
                bus.push(String::new(), chat_in(quiet, &number.to_string()));
            }
            for _ in 0..2 * MAX_RETAINED {
                bus.push(String::new(), chat_in(busy, "said"));
            }
            assert_eq!(bus.after(None).len(), MAX_RETAINED);
            assert_eq!(count(&bus, quiet), MESSAGES_LEAST);
            assert_eq!(
                said_in(&bus, quiet).first().map(String::as_str),
                Some("10"),
                "its newest"
            );
            assert_eq!(count(&bus, busy), MAX_RETAINED - MESSAGES_LEAST);
        }
        // As many chats as there may be, each busy in its turn.
        let bus = Bus::starting_at(1);
        for chat in 0..=crate::conversation_store::side::MOST {
            for _ in 0..200 {
                bus.push(String::new(), chat_in(&format!("chat-{chat}"), "said"));
            }
        }
        for chat in 0..=crate::conversation_store::side::MOST {
            // Bound first: clippy 1.85 takes it for a mistake inside `assert!`.
            let id = format!("chat-{chat}");
            assert!(count(&bus, &id) >= MESSAGES_LEAST);
        }
        assert_eq!(bus.after(None).len(), MAX_RETAINED);
    }

    /// What else is said in a chat doesn't stand for its messages: a quiet
    /// chat's one message stays, whatever came after it.
    #[test]
    fn files_take_the_place_of_no_message() {
        let bus = Bus::starting_at(1);
        bus.push(String::new(), chat_in("local", "said"));
        many(&bus, 2 * MESSAGES_LEAST, || files_in("local"));
        many(&bus, 2 * MAX_RETAINED, || chat_in("chat-1", "busy"));
        assert_eq!(said_in(&bus, "local"), ["said"]);
    }

    /// Each of a side chat's cards is known to be its, however many were
    /// asked after it, until there are too many: then the one asked longest
    /// ago is known no more.
    #[test]
    fn each_card_is_known_by_its_chat_until_there_are_too_many() {
        let bus = Bus::starting_at(1);
        let ask = |id: &str| {
            bus.push(String::new(), card(id, Some("chat-1")));
        };
        let known = |id: &str| {
            bus.push(String::new(), decided(id));
            let told = bus.wait_told(None, Duration::ZERO);
            told.last().is_some_and(|told| told.side)
        };
        for number in 0..MOST_THINGS {
            ask(&format!("card-{number}"));
        }
        assert!(known("card-0"));
        // Asked again, it's the newest; and then one too many.
        ask("card-0");
        ask("one-more");
        assert!(known("card-0"));
        assert!(!known("card-1"));
        assert!(known("card-2"));
    }

    fn card(id: &str, chat: Option<&str>) -> UiEventBody {
        UiEventBody::Confirmation(hatchling_core::ui::ConfirmationRequest {
            confirmation_id: id.to_owned(),
            revision: 1,
            chat_id: chat.map(str::to_owned),
            summary: String::new(),
            expires_at: None,
            digest: String::new(),
            fields: Vec::new(),
            grant_key: None,
            scopes: Vec::new(),
            approve: None,
            items: Vec::new(),
        })
    }

    fn decided(id: &str) -> UiEventBody {
        UiEventBody::ConfirmationDecided {
            confirmation_id: id.to_owned(),
            revision: 1,
            decision: hatchling_core::ui::Decision::Deny,
        }
    }

    fn closed(id: &str) -> UiEventBody {
        UiEventBody::ConfirmationClosed {
            confirmation_id: id.to_owned(),
            revision: 1,
            reason: hatchling_core::ui::ConfirmationClosure::Withdrawn,
        }
    }

    /// The page `sequence` of the browser `id`.
    fn page(id: &str, sequence: u64) -> UiEventBody {
        UiEventBody::BrowserFrame(BrowserFrame {
            session_id: id.to_owned(),
            sequence,
            captured_at: String::from("2026-12-27T10:00:00Z"),
            title: String::new(),
            image: None,
        })
    }

    fn browser(id: &str, chat: Option<&str>) -> [UiEventBody; 3] {
        [
            UiEventBody::BrowserSession(BrowserSession {
                session_id: id.to_owned(),
                chat_id: chat.map(str::to_owned),
                title: String::new(),
                site: String::new(),
                state: BrowserState::Running,
                step: String::new(),
                last_confirmed: String::new(),
            }),
            page(id, 1),
            UiEventBody::BrowserAction(BrowserAction {
                session_id: id.to_owned(),
                by: Actor::Agent,
                narration: String::new(),
            }),
        ]
    }

    fn files_in(chat_id: &str) -> UiEventBody {
        UiEventBody::Attachment {
            chat_id: chat_id.to_owned(),
            message_id: String::new(),
            author: ChatAuthor::Agent,
            artifact_id: String::new(),
            revision: 1,
            text: String::new(),
        }
    }

    fn waits_in(chat_id: &str) -> UiEventBody {
        UiEventBody::FileHeld(hatchling_core::ui::FileHeld {
            chat_id: chat_id.to_owned(),
            message_id: String::from("file-1"),
            name: String::from("key.txt"),
            bytes: 1,
            since: 1,
            state: hatchling_core::ui::FileHeldState::Waits,
        })
    }

    /// Everything said, done or asked in `chat`, or in the main one, whose
    /// cards go by either of its names.
    fn all_of(chat: Option<&str>, main: &str) -> Vec<UiEventBody> {
        let tag = chat.unwrap_or(main);
        let mut all = vec![
            chat_in(tag, "said"),
            files_in(tag),
            UiEventBody::AgentStatus {
                state: AgentState::Working,
                detail: String::new(),
                chat_id: chat.map(str::to_owned),
                waits_for: None,
            },
            UiEventBody::AgentStep {
                tool: None,
                tokens: None,
                loading: None,
                estimated: false,
                busy: false,
                chat_id: chat.map(str::to_owned),
            },
            UiEventBody::MessagesJoined {
                count: 1,
                chat_id: chat.map(str::to_owned),
            },
            card(&format!("card-{tag}"), Some(tag)),
            decided(&format!("card-{tag}")),
            closed(&format!("card-{tag}")),
            waits_in(tag),
        ];
        all.extend(browser(&format!("web-{tag}"), Some(tag)));
        all
    }

    /// Each event of a side chat is known to be, those that name only a card
    /// or a browser too, and none of the main chat's is, by either of its
    /// names (WO-078).
    #[test]
    fn an_event_is_known_by_the_chat_its_of() {
        let bus = Bus::starting_at(1);
        for main in ["local", "main"] {
            for body in all_of(None, main) {
                bus.push(String::new(), body);
            }
        }
        bus.push(String::new(), card("card-none", None));
        let sides = |bus: &Bus| -> Vec<bool> {
            let told = bus.wait_told(None, Duration::ZERO);
            told.iter().map(|told| told.side).collect()
        };
        assert_eq!(sides(&bus), [false; 25]);
        let bus = Bus::starting_at(1);
        for body in all_of(Some("chat-1"), "local") {
            bus.push(String::new(), body);
        }
        bus.push(String::new(), UiEventBody::ChatsChanged {});
        assert_eq!(sides(&bus), [true; 13]);
    }

    /// A deleted chat's events go, those that name only its card or its
    /// browser too, and none of its comes any more but that a card of its
    /// was closed: an app may still show it. The others' stay (WO-078).
    #[test]
    fn a_deleted_chats_events_go_and_no_more_come() {
        let bus = Bus::starting_at(1);
        let chats = [None, Some("chat-1"), Some("chat-2")];
        for chat in chats {
            for body in all_of(chat, "local") {
                bus.push(String::new(), body);
            }
        }
        let before = bus.after(None);
        assert_eq!(before.len(), 36);
        bus.forget_chat("chat-1");
        let kept = bus.after(None);
        let rest: Vec<UiEvent> = before
            .into_iter()
            .filter(|event| !(13..=24).contains(&event.seq))
            .collect();
        assert_eq!(kept, rest);
        for body in all_of(Some("chat-1"), "local") {
            bus.push(String::new(), body);
        }
        let late = bus.after(kept.last().map(|event| event.seq));
        let late: Vec<UiEventBody> = late.into_iter().map(|event| event.body).collect();
        assert_eq!(late, [closed("card-chat-1")]);
        bus.push(String::new(), chat_in("chat-2", "goes on"));
        assert_eq!(said_in(&bus, "chat-2"), ["said", "goes on"]);
        // Nothing it left is counted any more: the bus holds as many as it
        // may, and each chat its newest.
        many(&bus, MAX_RETAINED, || chat_in("chat-2", "said"));
        assert_eq!(bus.after(None).len(), MAX_RETAINED);
        assert_eq!(said_in(&bus, "local"), ["said"]);
    }

    /// The browsers of what a chat had done later go on in the main chat once
    /// it's deleted (#1494): all that's held of each is the main chat's, by its
    /// numbers, and where it is now is said, for an app that's open. One that
    /// knows no side chats is told of it anew, the code it waits for too. One
    /// that ended goes with the chat, as its own run's does.
    #[test]
    fn a_later_runs_browsers_go_on_in_the_main_chat() {
        let bus = Bus::starting_at(1);
        let shown = |id: &str, state| {
            let [UiEventBody::BrowserSession(mut session), rest @ ..] = browser(id, Some("chat-1"))
            else {
                unreachable!("its session is first")
            };
            session.state = state;
            bus.push(String::new(), UiEventBody::BrowserSession(session));
            for body in rest {
                bus.push(String::new(), body);
            }
        };
        for (id, goes_on, state) in [
            ("web-its", false, BrowserState::Running),
            ("web-ended", true, BrowserState::Completed),
            ("web-on", true, BrowserState::Running),
        ] {
            bus.browser_in(id, "chat-1", goes_on);
            shown(id, state);
        }
        let code = UiEventBody::BrowserCode {
            session_id: String::from("web-on"),
            request_id: String::from("code-1"),
            origin: String::from("https://a.example"),
            state: CodeState::Asked,
        };
        bus.push(String::new(), code.clone());
        assert!(
            bus.wait_told(None, Duration::ZERO)
                .iter()
                .all(|told| told.side)
        );
        bus.forget_chat("chat-1");
        let [session, frame, action] = browser("web-on", Some("local"));
        let anew = vec![session.clone(), frame.clone(), code.clone()];
        let moved = vec![session.clone(), frame, action, code, session];
        let held = |sides: bool| -> Vec<UiEventBody> {
            let told = bus.wait_told(None, Duration::ZERO).into_iter();
            let sent = told.filter_map(|told| told.to(sides));
            sent.map(|event| event.body).collect()
        };
        assert_eq!([held(true), held(false)], [moved.clone(), anew.clone()]);
        // What's said after is there or nowhere, as the browser is.
        shown("web-its", BrowserState::Running);
        assert_eq!([held(true), held(false)], [moved.clone(), anew.clone()]);
        shown("web-on", BrowserState::Running);
        for (sides, before) in [(true, moved), (false, anew)] {
            let after = held(sides).split_off(before.len());
            assert_eq!(after, browser("web-on", Some("local")));
        }
    }

    /// What an app is sent of a browser that `handoffs` moved between the agent
    /// and the owner, as its chat is deleted: the events held before, those
    /// after, and by their numbers what an app that was open is sent, what one
    /// that's opened then is, and what one that knows no side chats is. Last,
    /// the next handoff, `then`.
    fn moved(handoffs: &[Handoff], then: Handoff) -> serde_json::Value {
        let at = "2026-12-27T10:00:00Z";
        let bus = Bus::starting_at(1);
        bus.browser_in("web-on", "chat-1", true);
        let push = |body| bus.push(String::from(at), body);
        let mut frame = 1;
        let hand = |handoff, frame| {
            push(UiEventBody::BrowserControl {
                session_id: String::from("web-on"),
                handoff,
                frame_sequence: frame,
            })
        };
        for body in browser("web-on", Some("chat-1")) {
            push(body);
        }
        for handoff in handoffs {
            if *handoff == Handoff::Resumed {
                // The agent looked again first.
                frame += 1;
                push(page("web-on", frame));
            }
            hand(*handoff, frame);
        }
        let events = |sides: bool, after: Option<u64>| -> Vec<serde_json::Value> {
            let told = bus.wait_told(after, Duration::ZERO).into_iter();
            told.filter_map(|told| told.to(sides))
                .map(|mut event| {
                    event.ts = String::from(at);
                    serde_json::to_value(hatchling_core::ui::UiResponse::Event(event)).unwrap()
                })
                .collect()
        };
        let numbers = |events: &[serde_json::Value]| -> Vec<serde_json::Value> {
            events.iter().map(|event| event["seq"].clone()).collect()
        };
        let before = events(true, None);
        assert!(events(false, None).is_empty(), "it's the side chat's");
        let mark = bus.newest(|_| true);
        bus.forget_chat("chat-1");
        let known = [events(true, mark), events(true, None)];
        let unknown = [events(false, mark), events(false, None)];
        assert_eq!(unknown[0], unknown[1], "it had nothing of it before");
        let after = bus.wait_told(None, Duration::ZERO).into_iter();
        let after: Vec<serde_json::Value> = after
            .map(|told| {
                let mut event = told.event;
                event.ts = String::from(at);
                serde_json::to_value(hatchling_core::ui::UiResponse::Event(event)).unwrap()
            })
            .collect();
        hand(then, frame + 1);
        let last = events(true, None).pop();
        assert_eq!(last, events(false, None).pop(), "it's the main chat's");
        serde_json::json!({
            "before": before,
            "after": after,
            "open": numbers(&known[0]),
            "opened_after": numbers(&known[1]),
            "knows_no_side_chats": numbers(&unknown[0]),
            "then": last,
        })
    }

    /// A browser the owner took over, or had back, when its chat was deleted: a
    /// handoff is a step and not a state, and an app that's sent one that
    /// can't follow the last disconnects for good. So none is said twice, and
    /// an app that wasn't sent those before is told them from the agent's turn
    /// on. The app's own tests play the same lists
    /// (`frontend/tests/unit/live-surfaces.test.mjs`).
    #[test]
    fn a_moved_browsers_handoffs_are_each_said_once() {
        use Handoff::{Granted, HandBack, Resumed, Takeover};
        let found = serde_json::json!({
            "asked for": moved(&[Takeover], Granted),
            "taken over": moved(&[Takeover, Granted], HandBack),
            "handed back": moved(&[Takeover, Granted, HandBack], Resumed),
            "taken over and handed back": moved(&[Takeover, Granted, HandBack, Resumed], Takeover),
        });
        let kept = include_str!("../../../frontend/tests/fixtures/moved-browser.json");
        let kept: serde_json::Value = serde_json::from_str(kept).unwrap();
        assert!(found == kept, "the app's lists aren't these:\n{found}\n");
    }

    /// What a browser's run says as its chat is deleted comes after what's said
    /// of the move, or before it, never between: how it was could come last.
    #[test]
    fn how_a_moved_browser_was_never_comes_after_how_it_is() {
        let bus = Bus::starting_at(1);
        bus.browser_in("web-on", "chat-1", true);
        for body in browser("web-on", Some("chat-1")) {
            bus.push(String::new(), body);
        }
        let hubs = bus.hubs();
        std::thread::scope(|scope| {
            let _deletes = scope.spawn(|| bus.forget_chat("chat-1"));
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while !bus.state().gone.contains("chat-1") {
                assert!(std::time::Instant::now() < until, "it isn't deleted");
                std::thread::yield_now();
            }
            let [UiEventBody::BrowserSession(mut ended), ..] = browser("web-on", Some("chat-1"))
            else {
                unreachable!("its session is first")
            };
            ended.state = BrowserState::Completed;
            bus.push(String::new(), UiEventBody::BrowserSession(ended));
            drop(hubs);
        });
        let last = bus.after(None).into_iter().rev().find_map(|event| {
            if let UiEventBody::BrowserSession(session) = event.body {
                Some(session.state)
            } else {
                None
            }
        });
        assert_eq!(last, Some(BrowserState::Completed));
    }

    /// An estimate takes the place of one of the same chat's run alone.
    #[test]
    fn an_estimate_takes_no_other_chats_place() {
        let of = |chat: Option<&str>| UiEventBody::AgentStep {
            tool: None,
            tokens: Some(1),
            loading: None,
            estimated: true,
            busy: false,
            chat_id: chat.map(str::to_owned),
        };
        let bus = Bus::starting_at(1);
        for chat in [None, None, Some("chat-1"), Some("chat-1"), None] {
            bus.push(String::new(), of(chat));
        }
        assert_eq!(seqs(&bus.after(None)), [2, 4, 5]);
    }

    /// What one chat does now is held though another's is told after it.
    #[test]
    fn each_chat_says_what_it_does_now() {
        let bus = Bus::starting_at(1);
        for chat in [None, Some("chat-1"), None, Some("chat-1")] {
            for body in all_of(chat, "local").drain(2..3) {
                bus.push(String::new(), body);
            }
        }
        assert_eq!(count(&bus, Kind::Said), 2);
        assert_eq!(count(&bus, Kind::Passing), 2);
        bus.push(String::new(), chat("x"));
        many(&bus, MAX_RETAINED, || step(None, false));
        let kept = seqs(&bus.after(None));
        assert_eq!(kept.get(..3), Some(&[3, 4, 5][..]));
    }

    /// Months of a schedule's comings and goings leave the chat where it is.
    #[test]
    fn a_schedule_doesnt_push_the_chat_off_the_bus() {
        let bus = Bus::starting_at(1);
        many(&bus, 100, || chat("said"));
        many(&bus, 9_000, || {
            UiEventBody::Schedule(ScheduleNotice::Completed {
                schedule_id: String::from("s1"),
            })
        });
        assert_eq!(count(&bus, Kind::Said), 100);
        assert_eq!(bus.after(None).len(), MAX_RETAINED);
    }

    /// Down to its least, activity goes no sooner than anything else as old.
    /// A message held until a client is sent it stays, whatever goes.
    #[test]
    fn activity_goes_first_only_above_its_least() {
        let bus = Bus::starting_at(1);
        bus.push_kept(String::new(), chat("held"), Some(7));
        calls(&bus, 2_000);
        many(&bus, MAX_RETAINED - ACTIVITY_LEAST - 1, || chat("said"));
        assert_eq!(bus.after(None).len(), MAX_RETAINED);
        assert_eq!(count(&bus, Kind::Activity), ACTIVITY_LEAST);
        assert_eq!(seqs(&bus.after(None)).get(..2), Some(&[1, 978][..]));
        bus.push(String::new(), chat("said"));
        assert_eq!(count(&bus, Kind::Activity), ACTIVITY_LEAST - 1);
        assert_eq!(seqs(&bus.after(None)).get(..2), Some(&[1, 979][..]));
        // A bus full of what was said still takes new activity in.
        let bus = Bus::starting_at(1);
        many(&bus, MAX_RETAINED, || chat("said"));
        calls(&bus, ACTIVITY_LEAST + 1);
        assert_eq!(count(&bus, Kind::Activity), ACTIVITY_LEAST);
        assert_eq!(bus.after(None).len(), MAX_RETAINED);
    }

    /// What went is counted no more: after thousands have come and gone, new
    /// ones have their least again.
    #[test]
    fn what_went_leaves_its_room() {
        let bus = Bus::starting_at(1);
        calls(&bus, 6_000);
        many(&bus, 5_000, || chat("said"));
        assert_eq!(count(&bus, Kind::Said), MAX_RETAINED);
        calls(&bus, 500);
        assert_eq!(count(&bus, Kind::Activity), 500);
        let bus = Bus::starting_at(1);
        many(&bus, 5_000, || step(None, false));
        many(&bus, 5_000, || chat("said"));
        assert_eq!(count(&bus, Kind::Said), MAX_RETAINED);
        many(&bus, 100, || step(None, false));
        assert_eq!(count(&bus, Kind::Passing), PASSING_LEAST);
        // An estimate that took another's place is one, not two.
        let bus = Bus::starting_at(1);
        many(&bus, MAX_RETAINED, || chat("said"));
        many(&bus, 200, || step(Some(9), true));
        many(&bus, 10, || step(None, false));
        assert_eq!(count(&bus, Kind::Passing), 11);
    }

    /// A streamed reply's estimates keep one place on the bus: each takes
    /// the place of the one just before it, never another event's
    /// (WO-064). So a long stream pushes nothing older out.
    #[test]
    fn an_estimate_takes_the_place_of_the_one_before_it() {
        let step = |tokens, estimated| step(Some(tokens), estimated);
        let bus = Bus::starting_at(1);
        bus.push(String::new(), chat("asked"));
        for tokens in 0..=u64::try_from(MAX_RETAINED).unwrap() {
            bus.push(String::new(), step(tokens, true));
        }
        let held = bus.after(None);
        assert_eq!(seqs(&held), [1, 4098], "the question is still held");
        assert!(matches!(
            held.last().map(|event| &event.body),
            Some(UiEventBody::AgentStep {
                tokens: Some(4096),
                estimated: true,
                ..
            })
        ));
        // A step that is no estimate is kept, and so is the next estimate.
        bus.push(String::new(), step(4100, false));
        bus.push(String::new(), step(4105, true));
        bus.push(String::new(), chat("answered"));
        bus.push(String::new(), step(5, true));
        assert_eq!(seqs(&bus.after(None)), [1, 4098, 4099, 4100, 4101, 4102]);
        assert_eq!(
            seqs(&bus.after(Some(4097))),
            [4098, 4099, 4100, 4101, 4102],
            "a mark on one taken back misses nothing"
        );
    }

    #[test]
    fn a_waiter_wakes_for_the_next_event_and_times_out_without_one() {
        let bus = Bus::starting_at(1);
        assert!(bus.wait_after(None, Duration::from_millis(20)).is_empty());
        bus.push(String::new(), chat("first"));
        assert_eq!(
            seqs(&bus.wait_after(None, Duration::from_secs(5))),
            [1],
            "a held event returns at once"
        );
        assert!(
            bus.wait_after(Some(1), Duration::from_millis(20))
                .is_empty()
        );
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| bus.wait_after(Some(1), Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(50));
            bus.push(String::new(), chat("second"));
            assert_eq!(seqs(&waiter.join().unwrap()), [2]);
        });
    }

    /// A line that isn't an activity event is logged by where it's damaged,
    /// never by what it holds.
    #[test]
    fn a_damaged_activity_lines_error_says_nothing_it_holds() {
        let mut follower = Follower::new(PathBuf::from("/nowhere/schedules.activity"));
        let mut line = crate::error::marked::record().as_bytes().to_vec();
        line.push(b'\n');
        let logged = crate::test_log::captured(|| {
            assert_eq!(follower.push(&line, &Bus::starting_at(1)), 0);
        });
        crate::error::marked::is_unsaid_in(&logged, "not an activity event");
    }

    #[test]
    fn the_follower_reads_whole_lines_skips_noise_and_rereads_a_replaced_log() {
        let dir = std::env::temp_dir().join(format!("hatchling-api-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("schedules.activity");
        let bus = Bus::starting_at(1);
        let mut follower = Follower::new(log.clone());
        assert_eq!(follower.log(), log.as_path());
        assert_eq!(follower.poll(&bus), 0, "no log yet");
        let line = |id: &str| serde_json::to_string(&call(id)).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let second = line("e2");
        let (head, tail) = second.split_at(10);
        write!(file, "{}\nnot json\n\n{head}", line("e1")).unwrap();
        assert_eq!(follower.poll(&bus), 1, "the half-written line waits");
        writeln!(file, "{tail}").unwrap();
        assert_eq!(follower.poll(&bus), 1);
        assert_eq!(follower.poll(&bus), 0, "nothing new");
        let ids: Vec<String> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::Activity { event, .. } = event.body {
                    Some(event.event_id)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ids, ["e1", "e2"]);
        drop(file);
        std::fs::write(&log, format!("{}\n", line("e3"))).unwrap();
        assert_eq!(
            follower.poll(&bus),
            1,
            "a shorter log is a new one, read from its start"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What moved to the log's older copy is read: all of it first, at
    /// the start, and the rest of what the log held when it moves between
    /// looks.
    #[test]
    fn the_follower_reads_what_moved_to_the_older_copy() {
        let dir = std::env::temp_dir().join(format!("hatchling-api-older-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("schedules.activity");
        let older = crate::audit_log::older(&log);
        let lines = |ids: &[&str]| {
            ids.iter()
                .map(|id| {
                    let mut line = serde_json::to_string(&call(id)).unwrap();
                    line.push('\n');
                    line
                })
                .collect::<String>()
        };
        // As on an install, the older copy is longer than the log.
        std::fs::write(&older, lines(&["e0", "e1"])).unwrap();
        std::fs::write(&log, lines(&["e2"])).unwrap();
        let bus = Bus::starting_at(1);
        let mut follower = Follower::new(log.clone());
        assert_eq!(follower.poll(&bus), 3, "the older copy, then the log");
        assert_eq!(follower.poll(&bus), 0, "the older copy is read once");
        // A move that failed part way: the copy emptied, the log whole.
        std::fs::write(&log, lines(&["e2", "e3"])).unwrap();
        std::fs::write(&older, "").unwrap();
        assert_eq!(follower.poll(&bus), 1, "e3 alone, nothing read again");
        // One that copied it all and then couldn't empty the log.
        std::fs::write(&older, lines(&["e2", "e3"])).unwrap();
        assert_eq!(follower.poll(&bus), 0, "a copy as long as the log");
        // One more line, then the log moves before the next look.
        std::fs::write(&older, lines(&["e2", "e3", "e4"])).unwrap();
        std::fs::write(&log, lines(&["e5"])).unwrap();
        assert_eq!(follower.poll(&bus), 2, "e4 from the copy, then e5");
        // Read to the end, then the log moves twice before the next look:
        // the copy is the second move's, shorter than what was read.
        std::fs::write(&log, lines(&["e5", "e6"])).unwrap();
        assert_eq!(follower.poll(&bus), 1, "e6");
        std::fs::write(&older, lines(&["e7"])).unwrap();
        std::fs::write(&log, "").unwrap();
        assert_eq!(follower.poll(&bus), 1, "e7, from the copy's start");
        // Read to the end, then a move with nothing after: all read already.
        std::fs::write(&log, lines(&["e8", "e9"])).unwrap();
        assert_eq!(follower.poll(&bus), 2, "e8 and e9");
        std::fs::write(&older, lines(&["e8", "e9"])).unwrap();
        std::fs::write(&log, "").unwrap();
        assert_eq!(follower.poll(&bus), 0, "nothing read again");
        let ids: Vec<String> = bus
            .after(None)
            .into_iter()
            .filter_map(|event| {
                if let UiEventBody::Activity { event, .. } = event.body {
                    Some(event.event_id)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            ids,
            ["e0", "e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8", "e9"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A look waits while a writer holds the log, so the log can't move
    /// between finding the copy and reading the log.
    #[test]
    fn the_follower_waits_while_a_writer_holds_the_log() {
        let dir = std::env::temp_dir().join(format!("hatchling-api-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("schedules.activity");
        let mut line = serde_json::to_string(&call("e1")).unwrap();
        line.push('\n');
        std::fs::write(&log, line).unwrap();
        let held = File::open(&log).unwrap();
        hatchling_sys::flock_exclusive(&held).unwrap();
        let bus = Bus::starting_at(1);
        let mut follower = Follower::new(log);
        std::thread::scope(|scope| {
            let looking = scope.spawn(|| follower.poll(&bus));
            std::thread::sleep(Duration::from_millis(200));
            assert!(bus.after(None).is_empty(), "nothing read while it's held");
            drop(held);
            assert_eq!(looking.join().unwrap(), 1);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The log is let go before its lines are read into events: its
    /// writers, the owner's requests among them, don't wait for that.
    #[test]
    fn the_log_is_let_go_before_its_lines_are_read() {
        let dir = std::env::temp_dir().join(format!("hatchling-let-go-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("log");
        std::fs::write(&log, "one\n").unwrap();
        let mut follower = Follower::new(log.clone());
        let gained = follower.look().unwrap();
        let (told, hears) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = told.send(crate::audit_log::append(&log, "two"));
        });
        let wrote = hears.recv_timeout(Duration::from_secs(10));
        assert!(wrote.unwrap().is_ok(), "a writer still waits for the log");
        assert_eq!(gained.log, b"one\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn following_pushes_each_line_the_log_gains() {
        let dir =
            std::env::temp_dir().join(format!("hatchling-api-follows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("schedules.activity");
        let bus: &'static Bus = Box::leak(Box::new(Bus::starting_at(1)));
        let follower: &'static mut Follower = Box::leak(Box::new(Follower::new(log.clone())));
        // Followed for the rest of the test process, as the API follows it.
        std::thread::spawn(move || follower.follow(bus, Duration::from_millis(10)));
        std::fs::write(
            &log,
            format!("{}\n", serde_json::to_string(&call("e1")).unwrap()),
        )
        .unwrap();
        assert_eq!(seqs(&bus.wait_after(None, Duration::from_secs(10))), [1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each browser of what a chat had done later is known to be of that chat
    /// from its first word, before it says which, and each goes on in the main
    /// chat once that one is deleted (#1494): not the last one alone.
    #[test]
    fn each_later_browser_is_its_chats_from_its_first_word() {
        let bus = Bus::starting_at(1);
        let ids = ["web-a", "web-b"];
        for id in ids {
            bus.browser_in(id, "chat-1", true);
        }
        let asks = |request: &str| {
            for id in ids {
                let code = UiEventBody::BrowserCode {
                    session_id: id.to_owned(),
                    request_id: request.to_owned(),
                    origin: String::from("https://a.example"),
                    state: CodeState::Asked,
                };
                bus.push(String::new(), code);
            }
        };
        // Of what's held: whose it is, and whether it's a side chat's.
        let asked = |request: &str| -> Vec<(String, bool)> {
            let told = bus.wait_told(None, Duration::ZERO).into_iter();
            told.filter_map(|told| {
                if let UiEventBody::BrowserCode {
                    session_id,
                    request_id,
                    ..
                } = told.event.body
                {
                    (request_id == request).then_some((session_id, told.side))
                } else {
                    None
                }
            })
            .collect()
        };
        asks("first");
        assert_eq!(asked("first"), ids.map(|id| (id.to_owned(), true)));
        bus.forget_chat("chat-1");
        asks("later");
        assert_eq!(asked("later"), ids.map(|id| (id.to_owned(), false)));
    }
}
