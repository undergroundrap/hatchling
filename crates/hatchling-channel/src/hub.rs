//! The local channel's hub: where the broker's ingress meets its
//! sessions.
//!
//! A [`LocalHub`] is shared between the broker's ingress (which queues
//! what the local user sends) and every session's local channel (which
//! receives from the queue and delivers replies back). Replies go to
//! the one *sink* the ingress attached for its connected client; with no
//! client attached, a reply has nowhere to go and the send fails.
//!
//! The hub carries messages only. Identity is not its concern: whatever
//! sender or channel an injected [`Message`] claims, the broker stamps
//! both on receive, as it does for any backend.
//!
//! Every reply passes the hub's [`OutputGate`] before its sink sees it
//!: the sink takes a [`Cleared`] message, which only the gate
//! makes, so no delivery skips it.
//!
//! The hub also numbers the local channel's conversation (WO-026): the
//! owner starts a new one with [`LocalHub::new_conversation`], and each
//! queued message carries the number it was sent in, so a message sent
//! before the owner started a new conversation is never taken as part of
//! it.
//!
//! The queue lives in memory, so the broker keeps a sealed copy of what
//! waits (#1193): [`LocalHub::waiting`] says it. A message the chat takes
//! is held in hand until the broker has noted it elsewhere and settles it
//! ([`LocalHub::settle`]): a copy kept between the two still has it. Every
//! change to what waits is counted ([`LocalHub::changes`]), so the broker
//! keeps it however it changed: sent by the app or the ingress, taken,
//! settled.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::gate::{Cleared, OutputGate};
use crate::{Error, Message};

/// Most injected messages the hub holds unreceived. Past it the ingress
/// refuses more: a flood cannot grow broker memory without bound.
pub const MAX_QUEUED_MESSAGES: usize = 64;

/// Largest injected message text, in bytes. Well inside a session
/// frame, so a queued message always fits the reply that delivers it.
pub const MAX_INGRESS_TEXT_BYTES: usize = 16 * 1024;

/// How many runs' unfinished asks are offered to keep at once: past it,
/// the oldest offer goes.
pub const MAX_OFFERS: usize = 8;

/// Most of the broker's own notes the hub holds for the next run that
/// answers the owner. Past it the oldest goes: a note is a reminder of
/// something that is there to see, never the only word of it.
pub const MAX_NOTES: usize = 64;

/// The most words held as not the owner's own at once.
const MAX_HELD_WORDS: usize = 256;

/// What the owner asked in a chat run whose answer ran out of steps,
/// offered for them to keep for later.
struct Offer {
    /// The run, by its cell id.
    run: String,
    /// What they asked, as it would be kept.
    words: String,
    /// What the run last said, as it would be kept: the agent's own
    /// words, a claim. Empty when it said nothing.
    run_said: String,
}

/// What a hub let go of as its chat started afresh
/// ([`LocalHub::start_afresh`]).
#[derive(Default)]
pub struct LetGo {
    notes: VecDeque<(String, String)>,
    taken: Vec<String>,
    continuing: Option<u64>,
    /// How often it had started afresh then, that time among them.
    afresh: u64,
    /// What [`HubState::anew`] and [`HubState::apart_to`] were before it.
    was: (u64, Option<u64>),
}

impl std::fmt::Debug for LetGo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LetGo")
            .field("notes", &self.notes.len())
            .finish_non_exhaustive()
    }
}

/// A note no run is given until the owner allows it.
struct HeldNote {
    /// What the owner's word names it by: never given to another note.
    id: String,
    /// The key it can be forgotten by, and is kept by once allowed.
    key: String,
    line: String,
}

/// What the ingress tells its client, one frame per event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event")]
pub enum IngressEvent {
    /// The injected message is queued: a receive will now deliver it.
    #[serde(rename = "queued")]
    Queued,
    /// The injected message was not queued: the queue is full or the
    /// text is over [`MAX_INGRESS_TEXT_BYTES`].
    #[serde(rename = "refused")]
    Refused,
    /// A reply the agent sent on the local channel.
    #[serde(rename = "reply")]
    Reply {
        /// The reply text.
        text: String,
    },
}

/// Delivers one reply, cleared by the output gate, to the ingress client.
pub type Sink = Box<dyn FnMut(&Cleared) -> Result<(), Error> + Send>;

/// The message being answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now<'a> {
    /// What it says.
    pub text: &'a str,
    /// Whether it was taken, for a run to answer. One that wasn't is the
    /// next that will be, and may wait for another chat's run (WO-078).
    pub taken: bool,
}

/// Told the message being answered each time that changes: none once
/// nothing is. It's called with the hub locked, so it mustn't call the hub.
pub type Watcher = Box<dyn Fn(Option<Now<'_>>) + Send>;

/// The broker's word that it answers what's queued with runs, for as long
/// as this is kept ([`LocalHub::answers`]).
#[derive(Debug)]
#[must_use = "dropped, nothing queued is said to be answered"]
pub struct Answers(LocalHub);

impl std::ops::Deref for Answers {
    type Target = LocalHub;

    fn deref(&self) -> &LocalHub {
        &self.0
    }
}

impl Drop for Answers {
    /// Nothing answers any more, whatever ended it: a panic too.
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.answers = false;
        state.answering = None;
        state.tell();
    }
}

/// Identifies an attached sink, so only its own connection detaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkId(u64);

#[derive(Default)]
struct HubState {
    /// Each queued message, with the conversation it was sent in.
    inbound: VecDeque<(Message, u64)>,
    /// When each was queued, as [`Beside::turn`] counts it, in their order.
    turns: VecDeque<u64>,
    /// Whether the chat is gone ([`LocalHub::close`]).
    closed: bool,
    /// How often the chat has started afresh ([`LocalHub::start_afresh`]).
    afresh: u64,
    /// Which of those times was the last that stood: one it went on after all
    /// ([`LocalHub::goes_on`]) is none.
    anew: u64,
    /// The turn of the last message queued before that one.
    apart_to: Option<u64>,
    /// The message last taken off the queue: its turn, and how often the chat
    /// had started afresh by the time it was taken.
    took: (Option<u64>, u64),
    /// What was taken off the queue to answer and isn't yet settled, the
    /// oldest first: still waiting, as far as a copy kept can tell.
    in_hand: VecDeque<String>,
    /// How many times what waits has changed.
    changes: u64,
    conversation: u64,
    /// What the owner started the conversation for, when they said.
    started_for: Option<String>,
    /// Words in a conversation that aren't its owner's own, whatever they
    /// look like, each with the conversation: the newest [`MAX_HELD_WORDS`].
    held_words: VecDeque<(u64, String)>,
    /// The conversation whose chat box the app put words in that aren't
    /// the owner's own, and how many messages sent in it may yet be those:
    /// what waited then, and the next.
    put: Option<(u64, usize)>,
    /// What the owner may keep for later from the conversation open now,
    /// the oldest first.
    offers: VecDeque<Offer>,
    /// The conversation whose last run stopped before it was done, so the
    /// owner may ask the next to keep going (WO-053): set by the chat.
    continuing: Option<u64>,
    /// The broker's own notes for the next run that answers the owner,
    /// each by a key it can be forgotten by, the oldest first.
    notes: VecDeque<(String, String)>,
    /// The keys of the notes last taken, while they may be given back:
    /// one forgotten meanwhile is gone from here too, and isn't.
    taken: Vec<String>,
    /// The notes that wait for the owner's word, the oldest first, apart
    /// from the others: they are in no count of theirs, and no run takes
    /// one.
    held_notes: VecDeque<HeldNote>,
    sink: Option<(SinkId, Sink)>,
    /// Where a reply goes while no client is attached: the broker's own
    /// record of the chat, which a client reads when it connects.
    fallback: Option<Sink>,
    attached: u64,
    arrivals: usize,
    /// Whether what's queued is answered with runs ([`Answers`]).
    answers: bool,
    /// The message being answered now, from when it's taken until what was
    /// started for it is over.
    answering: Option<String>,
    /// What the watcher was last told: the message, and whether it was
    /// taken.
    told: Option<(String, bool)>,
    watcher: Option<Watcher>,
}

impl HubState {
    /// What takes a reply: the attached client, or the fallback.
    fn client(&mut self) -> Result<&mut Sink, Error> {
        self.sink
            .as_mut()
            .map(|(_, sink)| sink)
            .or(self.fallback.as_mut())
            .ok_or_else(|| Error::Backend(String::from("no local ingress client to deliver to")))
    }
}

/// Whether `cleared` is what was written: an error when it's the gate's
/// notice in its place.
fn as_written(cleared: &Cleared) -> Result<(), Error> {
    cleared.redaction().map_or(Ok(()), |(category, event_id)| {
        Err(Error::Redacted {
            category: category.as_str().to_owned(),
            event_id: event_id.clone(),
        })
    })
}

impl HubState {
    /// What is being answered: the message taken, or the first that waits
    /// for a run to take it, so between a message and its run, and between
    /// two runs, it's not none.
    fn now(&self) -> Option<Now<'_>> {
        let next = self.inbound.front().filter(|_| self.answers);
        let taken = self
            .answering
            .as_deref()
            .map(|text| Now { text, taken: true });
        taken.or_else(|| {
            next.map(|(message, _)| Now {
                text: &message.text,
                taken: false,
            })
        })
    }

    /// Tells the watcher what is being answered, if that changed.
    fn tell(&mut self) {
        let now = self.now();
        let before = self.told.as_ref();
        if now
            != before.map(|(text, taken)| Now {
                text,
                taken: *taken,
            })
        {
            if let Some(watcher) = &self.watcher {
                watcher(now);
            }
            self.told = now.map(|now| (now.text.to_owned(), now.taken));
        }
    }

    /// Keeps `line` by `key`, in place of any note kept or held by it.
    fn keep_note(&mut self, key: String, line: String) {
        self.held_notes.retain(|held| held.key != key);
        self.notes.retain(|(kept, _)| *kept != key);
        if self.notes.len() >= MAX_NOTES {
            self.notes.pop_front();
        }
        self.notes.push_back((key, line));
    }

    /// Forgets every note by `key`: kept, held, or taken.
    fn forget_note(&mut self, key: &str) {
        self.notes.retain(|(kept, _)| kept != key);
        self.held_notes.retain(|held| held.key != key);
        self.taken.retain(|taken| taken != key);
    }

    /// Holds `text`, taken off the queue, until it's settled. No more than
    /// the queue holds are: past it the oldest goes, as one never settled.
    fn hold(&mut self, text: &str) {
        if self.in_hand.len() >= MAX_QUEUED_MESSAGES {
            self.in_hand.pop_front();
            self.changes = self.changes.wrapping_add(1);
        }
        self.in_hand.push_back(text.to_owned());
    }
}

/// What the hubs of one broker's chats share (WO-078).
#[derive(Default)]
struct Beside {
    /// How many messages wait, in all of them.
    waiting: AtomicUsize,
    /// The turn the next message queued takes, in any of them.
    turn: AtomicU64,
}

impl Beside {
    /// Room for one more message among those waiting: its turn, unless as
    /// many wait as may.
    fn enter(&self) -> Option<u64> {
        self.waiting
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |waiting| {
                (waiting < MAX_QUEUED_MESSAGES).then_some(waiting + 1)
            })
            .ok()
            .map(|_| self.turn.fetch_add(1, Ordering::SeqCst))
    }

    /// `gone` messages no longer wait.
    fn leave(&self, gone: usize) {
        self.waiting.fetch_sub(gone, Ordering::SeqCst);
    }
}

/// The hub's state and the gate every reply passes.
struct Shared {
    state: Mutex<HubState>,
    beside: Arc<Beside>,
    gate: Arc<OutputGate>,
    /// Held from judging a reply to showing it: one delivery at a time.
    /// Taken before `state`, never while it's held.
    delivering: Mutex<()>,
    /// The numbers of the held messages a client was sent
    /// ([`LocalHub::reached`]).
    reached: Mutex<Vec<u64>>,
}

/// The shared queue and reply sink behind the local channel.
#[derive(Clone)]
pub struct LocalHub(Arc<Shared>);

impl std::fmt::Debug for LocalHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state();
        f.debug_struct("LocalHub")
            .field("queued", &state.inbound.len())
            .field("client", &state.sink.is_some())
            .finish()
    }
}

impl LocalHub {
    /// Whether `other` is this hub, not a hub like it.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A hub with an empty queue and no client, whose replies pass
    /// `gate`.
    #[must_use]
    pub fn new(gate: OutputGate) -> Self {
        Self::sharing(Arc::default(), Arc::new(gate))
    }

    /// A hub for another chat of the same broker's (WO-078): with a queue,
    /// a conversation and a client of its own, none yet, whose replies pass
    /// the same gate. The bound on messages that wait is one for both.
    #[must_use]
    pub fn beside(&self) -> Self {
        Self::sharing(Arc::clone(&self.0.beside), Arc::clone(&self.0.gate))
    }

    fn sharing(beside: Arc<Beside>, gate: Arc<OutputGate>) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::default(),
            beside,
            gate,
            delivering: Mutex::default(),
            reached: Mutex::default(),
        }))
    }

    /// Whether `other` is this hub, or another chat's of the same broker's.
    #[must_use]
    pub fn is_beside(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.beside, &other.0.beside)
    }

    /// When the oldest message that waits was queued, among those in every
    /// hub [`beside`](Self::beside) this one: a lower one came first. None
    /// when none waits.
    #[must_use]
    pub fn oldest(&self) -> Option<u64> {
        self.state().turns.front().copied()
    }

    /// The chat is gone (WO-078): what waits is let go, nothing is queued
    /// from now on, and no reply reaches a client.
    pub fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        self.0.beside.leave(state.inbound.len());
        state.inbound.clear();
        state.turns.clear();
        state.notes.clear();
        state.held_notes.clear();
        state.sink = None;
        state.fallback = None;
        state.changes = state.changes.wrapping_add(1);
        state.tell();
    }

    /// The chat shares from here on what it was kept separate from (WO-082):
    /// what waits was sent before, and so says
    /// [`took_apart`](Self::took_apart) of each as it's taken. The notes kept
    /// for the next run go, those a run was given too, and there's nothing to
    /// keep going from. What went, for [`goes_on`](Self::goes_on).
    #[must_use = "dropped, it's let go of for good"]
    pub fn start_afresh(&self) -> LetGo {
        let mut state = self.state();
        let was = (state.anew, state.apart_to);
        state.afresh = state.afresh.saturating_add(1);
        state.anew = state.afresh;
        state.apart_to = state.turns.back().copied().max(state.apart_to);
        LetGo {
            notes: std::mem::take(&mut state.notes),
            taken: std::mem::take(&mut state.taken),
            continuing: state.continuing.take(),
            afresh: state.afresh,
            was,
        }
    }

    /// The chat stays separate after all: what it let go of as it was to
    /// [`start_afresh`](Self::start_afresh) is there again, ahead of the notes
    /// kept since, and what was sent and begun before goes on as before. When
    /// it has started afresh once more since, that stands, and nothing of
    /// before comes back.
    pub fn goes_on(&self, was: LetGo) {
        let mut state = self.state();
        if state.afresh != was.afresh {
            return;
        }
        (state.anew, state.apart_to) = was.was;
        let since = std::mem::take(&mut state.notes);
        for (key, line) in was.notes.into_iter().chain(since) {
            state.keep_note(key, line);
        }
        state.taken.extend(was.taken);
        state.continuing = state.continuing.or(was.continuing);
    }

    /// How often the chat has started afresh.
    #[must_use]
    pub fn afresh(&self) -> u64 {
        self.state().afresh
    }

    /// Whether the message last taken off the queue was sent before the chat
    /// last started afresh.
    #[must_use]
    pub fn took_apart(&self) -> bool {
        let state = self.state();
        let (turn, then) = state.took;
        (turn.is_some() && turn <= state.apart_to) || then < state.anew
    }

    /// Whether the chat is gone ([`close`](Self::close)).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.state().closed
    }

    /// The oldest message in `state`'s queue, taken off it, with the
    /// conversation it was sent in.
    fn pop(&self, state: &mut HubState) -> Option<(Message, u64)> {
        let taken = state.inbound.pop_front()?;
        let turn = state.turns.pop_front();
        state.took = (turn, state.afresh);
        self.0.beside.leave(1);
        Some(taken)
    }

    /// The state, even if a holder panicked: the queue and the sink stay
    /// structurally valid across any panic, so poisoning is not fatal.
    fn state(&self) -> MutexGuard<'_, HubState> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The gate every reply passes.
    #[must_use]
    pub fn gate(&self) -> &OutputGate {
        &self.0.gate
    }

    /// Queues an injected message, or refuses it when as many wait as may
    /// or the text is over [`MAX_INGRESS_TEXT_BYTES`].
    #[must_use]
    pub fn inject(&self, msg: Message) -> IngressEvent {
        self.queue(&mut self.state(), msg)
    }

    /// As [`inject`](Self::inject), the message having the conversation open
    /// now's run keep going (WO-053): `None`, and nothing queued, when it
    /// has none. Queued, the offer is taken, so that two presses send one
    /// message; refused, it stands.
    #[must_use]
    pub fn inject_keep_going(&self, msg: Message) -> Option<IngressEvent> {
        let mut state = self.state();
        if state.continuing != Some(state.conversation) {
            return None;
        }
        let queued = self.queue(&mut state, msg);
        if queued == IngressEvent::Queued {
            state.continuing = None;
        }
        drop(state);
        Some(queued)
    }

    /// As [`inject`](Self::inject), of a message written while the chat was
    /// kept separate (WO-082): `None`, and nothing queued, when it has started
    /// afresh since [`afresh`](Self::afresh) said `since`.
    #[must_use]
    pub fn inject_since(&self, since: u64, msg: Message) -> Option<IngressEvent> {
        let mut state = self.state();
        (since >= state.anew).then(|| self.queue(&mut state, msg))
    }

    /// Queues `msg` in `state`, unless it's too long or too many wait.
    fn queue(&self, state: &mut HubState, msg: Message) -> IngressEvent {
        if msg.text.len() > MAX_INGRESS_TEXT_BYTES || state.closed {
            return IngressEvent::Refused;
        }
        let Some(turn) = self.0.beside.enter() else {
            return IngressEvent::Refused;
        };
        let conversation = state.conversation;
        state.turns.push_back(turn);
        state.inbound.push_back((msg, conversation));
        state.arrivals = state.arrivals.saturating_add(1);
        state.changes = state.changes.wrapping_add(1);
        IngressEvent::Queued
    }

    /// How many messages were queued since the last call, resetting the
    /// count: what the broker's hook dispatcher fires `channel-message`
    /// hooks on. Only [`inject`](Self::inject) counts, and only
    /// what it queued; a reply delivered to the client is not an arrival.
    #[must_use]
    pub fn take_arrivals(&self) -> usize {
        std::mem::take(&mut self.state().arrivals)
    }

    /// The held messages a client was sent. Its own lock: a sink tells of
    /// one while it runs, under the state's.
    fn sent(&self) -> MutexGuard<'_, Vec<u64>> {
        self.0
            .reached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A client was sent the message its deliverer holds as `number`. A
    /// sink may call it as it runs.
    pub fn reached(&self, number: u64) {
        self.sent().push(number);
    }

    /// The numbers of the messages a client was sent since the last call.
    #[must_use]
    pub fn take_reached(&self) -> Vec<u64> {
        std::mem::take(&mut *self.sent())
    }

    /// Takes the oldest queued message, if any, for good: a session's
    /// local channel receives it.
    #[must_use]
    pub fn take(&self) -> Option<Message> {
        let mut state = self.state();
        let (msg, _) = self.pop(&mut state)?;
        state.changes = state.changes.wrapping_add(1);
        state.tell();
        drop(state);
        Some(msg)
    }

    /// Takes the oldest queued message, if any, with the number of the
    /// conversation it was sent in: held in hand until
    /// [`settled`](Self::settle), and the message being answered until
    /// [`answered`](Self::answered).
    #[must_use]
    pub fn take_in_conversation(&self) -> Option<(Message, u64)> {
        let mut state = self.state();
        let taken = self.pop(&mut state)?;
        state.hold(&taken.0.text);
        state.answering = Some(taken.0.text.clone());
        state.tell();
        drop(state);
        Some(taken)
    }

    /// Takes the oldest queued message if `wanted` says so of it and of
    /// the number of the conversation it was sent in, held in hand as
    /// [`take_in_conversation`](Self::take_in_conversation) holds it. One
    /// that isn't wanted stays where it is, first in the queue, and so does
    /// any when the chat has started afresh since [`afresh`](Self::afresh)
    /// said `since` (WO-082). `wanted` is asked while the hub is held: it can
    /// ask the hub nothing itself.
    #[must_use]
    pub fn take_if(
        &self,
        since: u64,
        wanted: impl FnOnce(&Message, u64) -> bool,
    ) -> Option<Message> {
        let mut state = self.state();
        if since < state.anew {
            return None;
        }
        let (message, sent_in) = state.inbound.front()?;
        if !wanted(message, *sent_in) {
            return None;
        }
        let (message, _) = self.pop(&mut state)?;
        state.hold(&message.text);
        drop(state);
        Some(message)
    }

    /// Lets go of `texts`, taken off the queue and since noted elsewhere,
    /// or answered: each the oldest held with its text. Text held twice
    /// is the same either way.
    pub fn settle(&self, texts: &[String]) {
        let mut state = self.state();
        for text in texts {
            if let Some(at) = state.in_hand.iter().position(|held| held == text) {
                state.in_hand.remove(at);
                state.changes = state.changes.wrapping_add(1);
            }
        }
    }

    /// Says that what's queued from now on, and what is already, is answered
    /// with runs, until the word given back is dropped.
    pub fn answers(&self) -> Answers {
        let mut state = self.state();
        state.answers = true;
        state.tell();
        drop(state);
        Answers(self.clone())
    }

    /// The message last taken to be answered no longer is: its run ended,
    /// however it did, or none was started for it.
    pub fn answered(&self) {
        let mut state = self.state();
        state.answering = None;
        state.tell();
    }

    /// Has `watcher` told what is being answered from now on, in place of
    /// any earlier one, and at once of what is now, if only that nothing is.
    pub fn watch(&self, watcher: Watcher) {
        let mut state = self.state();
        let now = state.now();
        watcher(now);
        let told = now.map(|now| (now.text.to_owned(), now.taken));
        state.told = told;
        state.watcher = Some(watcher);
    }

    /// Tells the watcher of what was queued. [`inject`](Self::inject)
    /// doesn't by itself, so the message can be shown first.
    pub fn tell_queued(&self) {
        self.state().tell();
    }

    /// How many times what waits has changed: a count that differs from
    /// one read before says it has since.
    #[must_use]
    pub fn changes(&self) -> u64 {
        self.state().changes
    }

    /// What waits to be answered, the oldest first: what's in hand, then
    /// what's queued.
    #[must_use]
    pub fn waiting(&self) -> Vec<String> {
        let state = self.state();
        state
            .in_hand
            .iter()
            .cloned()
            .chain(
                state
                    .inbound
                    .iter()
                    .map(|(message, _)| message.text.clone()),
            )
            .collect()
    }

    /// The number of the conversation now: messages queued from here on
    /// are sent in it.
    #[must_use]
    pub fn conversation(&self) -> u64 {
        self.state().conversation
    }

    /// Starts a new conversation. Messages already queued stay queued, in
    /// the conversation they were sent in.
    pub fn new_conversation(&self) {
        let mut state = self.state();
        state.conversation = state.conversation.wrapping_add(1);
        state.started_for = None;
        state.offers.clear();
        state.continuing = None;
    }

    /// Holds `words` as not the owner's own in the conversation numbered
    /// `conversation`: whoever reads what's said in it may ask
    /// ([`held_words`](Self::held_words)). In memory alone; past
    /// [`MAX_HELD_WORDS`] another conversation's oldest go. Whether they're
    /// held: not where this one has as many, and none of its own is let go.
    #[must_use]
    pub fn hold_words(&self, conversation: u64, words: &str) -> bool {
        let mut state = self.state();
        if state
            .held_words
            .iter()
            .any(|(of, held)| *of == conversation && held == words)
        {
            return true;
        }
        if state.held_words.len() >= MAX_HELD_WORDS {
            let other = state
                .held_words
                .iter()
                .position(|(of, _)| *of != conversation);
            let Some(other) = other else {
                return false;
            };
            state.held_words.remove(other);
        }
        state.held_words.push_back((conversation, words.to_owned()));
        true
    }

    /// The app put words that aren't the owner's own in the chat box of the
    /// conversation open now: the next message sent may be them, whatever
    /// the owner made of them.
    pub fn put_in_box(&self) {
        let mut state = self.state();
        let now = state.conversation;
        let waiting = state.inbound.iter().filter(|(_, of)| *of == now).count();
        state.put = Some((now, waiting.saturating_add(1)));
    }

    /// Whether the message now taken, sent in the conversation numbered
    /// `conversation`, may be what the app put in its chat box
    /// ([`put_in_box`](Self::put_in_box)).
    #[must_use]
    pub fn takes_put(&self, conversation: u64) -> bool {
        let mut state = self.state();
        let Some((_, left)) = state.put.filter(|(of, _)| *of == conversation) else {
            return false;
        };
        state.put = left
            .checked_sub(1)
            .filter(|left| *left > 0)
            .map(|left| (conversation, left));
        true
    }

    /// The words held in the conversation numbered `conversation`, the
    /// oldest first.
    #[must_use]
    pub fn held_words(&self, conversation: u64) -> Vec<String> {
        self.state()
            .held_words
            .iter()
            .filter(|(of, _)| *of == conversation)
            .map(|(_, words)| words.clone())
            .collect()
    }

    /// Keeps `line`, a note of the broker's own, for the next run that
    /// answers the owner, by `key`: a note by the same key is replaced.
    /// Held in memory alone; past [`MAX_NOTES`] the oldest goes.
    pub fn note(&self, key: String, line: String) {
        self.state().keep_note(key, line);
    }

    /// Holds a note back until the owner allows it by `id`
    /// ([`allow_note`](Self::allow_note)): no run is given it before. It
    /// takes the place of any note by the same `key`, one taken and not
    /// given back too. Held in memory alone; past [`MAX_NOTES`] held the
    /// oldest goes, and is never told.
    pub fn hold_note(&self, id: String, key: String, line: String) {
        let mut state = self.state();
        state.forget_note(&key);
        if state.held_notes.len() >= MAX_NOTES {
            state.held_notes.pop_front();
        }
        state.held_notes.push_back(HeldNote { id, key, line });
    }

    /// Keeps the note held by `id` as [`note`](Self::note) would, for the
    /// next run that answers the owner: whether one was held by it.
    #[must_use]
    pub fn allow_note(&self, id: &str) -> bool {
        let mut state = self.state();
        let at = state.held_notes.iter().position(|held| held.id == id);
        let Some(note) = at.and_then(|at| state.held_notes.remove(at)) else {
            return false;
        };
        state.keep_note(note.key, note.line);
        drop(state);
        true
    }

    /// Whether a note waits for the owner's word.
    #[must_use]
    pub fn holds_notes(&self) -> bool {
        !self.state().held_notes.is_empty()
    }

    /// Forgets the note kept or held by `key`, if one is, and one taken by
    /// that key, which then isn't given back.
    pub fn forget_note(&self, key: &str) {
        self.state().forget_note(key);
    }

    /// Takes every note kept, the oldest first, by key. One held isn't
    /// taken, nor told of.
    #[must_use]
    pub fn take_notes(&self) -> Vec<(String, String)> {
        let mut state = self.state();
        let taken: Vec<(String, String)> = state.notes.drain(..).collect();
        state.taken = taken.iter().map(|(key, _)| key.clone()).collect();
        taken
    }

    /// Gives back `notes` taken for a run that didn't start, or that
    /// ended without an answer (#498), ahead of any kept since, as
    /// [`note`](Self::note) would keep them. Only those last taken come
    /// back, and of them none forgotten since: the model isn't told of a
    /// file no longer there.
    pub fn give_back_notes(&self, notes: Vec<(String, String)>) {
        let mut state = self.state();
        let taken = std::mem::take(&mut state.taken);
        let notes = notes.into_iter().filter(|(key, _)| taken.contains(key));
        let since: Vec<(String, String)> = state.notes.drain(..).collect();
        for (key, line) in notes.chain(since) {
            state.keep_note(key, line);
        }
    }

    /// Starts a new conversation the owner started for `what`, which is
    /// kept with it until the next one starts. It is kept in memory
    /// alone: after a restart no conversation was started for anything.
    pub fn new_conversation_for(&self, what: String) {
        let mut state = self.state();
        state.conversation = state.conversation.wrapping_add(1);
        state.started_for = Some(what);
        state.offers.clear();
        state.continuing = None;
    }

    /// Says whether the conversation numbered `conversation` has a run to
    /// keep going from (WO-053): the chat says so when a run stops before
    /// it's done, and that it hasn't once one answers. Held for that
    /// conversation alone: a new one withdraws it.
    pub fn may_keep_going(&self, conversation: u64, may: bool) {
        let mut state = self.state();
        if may {
            // Held for that conversation: [`Self::keeps_going`] reads it only
            // while it's the one open.
            state.continuing = Some(conversation);
        } else if state.continuing == Some(conversation) {
            state.continuing = None;
        }
    }

    /// Whether the conversation open now has a run to keep going from.
    #[must_use]
    pub fn keeps_going(&self) -> bool {
        let state = self.state();
        state.continuing == Some(state.conversation)
    }

    /// Offers the owner to keep for later what they asked in the run
    /// `run`, `words`, whose answer ran out of steps in the conversation
    /// numbered `conversation`, with that answer, `run_said`. Held in memory alone, while that
    /// conversation is open: a new one, or a restart, withdraws it. One
    /// for a conversation no longer open isn't held, and past
    /// [`MAX_OFFERS`] the oldest goes.
    pub fn offer(&self, run: String, words: String, run_said: String, conversation: u64) {
        let mut state = self.state();
        if state.conversation != conversation {
            return;
        }
        state.offers.retain(|offer| offer.run != run);
        if state.offers.len() >= MAX_OFFERS {
            state.offers.pop_front();
        }
        state.offers.push_back(Offer {
            run,
            words,
            run_said,
        });
    }

    /// What the owner asked in the run `run`, if it is offered to keep.
    #[must_use]
    pub fn offered(&self, run: &str) -> Option<String> {
        self.state()
            .offers
            .iter()
            .find(|offer| offer.run == run)
            .map(|offer| offer.words.clone())
    }

    /// What the owner asked in the run `run`, and what that run last
    /// said, if it is offered to keep.
    #[must_use]
    pub fn offer_of(&self, run: &str) -> Option<(String, String)> {
        self.state()
            .offers
            .iter()
            .find(|offer| offer.run == run)
            .map(|offer| (offer.words.clone(), offer.run_said.clone()))
    }

    /// Withdraws the offer for the run `run`: what it held was kept.
    pub fn withdraw(&self, run: &str) {
        self.state().offers.retain(|offer| offer.run != run);
    }

    /// What the conversation numbered `conversation` was started for:
    /// none when it isn't the one open now, or was started for nothing
    /// the owner named.
    #[must_use]
    pub fn started_for(&self, conversation: u64) -> Option<String> {
        let state = self.state();
        (state.conversation == conversation)
            .then(|| state.started_for.clone())
            .flatten()
    }

    /// The conversation open now was started for `what` no longer, if it
    /// was: what the owner starts again is answered in the conversation
    /// they start for it next, never in this one.
    pub fn forget_started_for(&self, what: &str) {
        let mut state = self.state();
        if state.started_for.as_deref() == Some(what) {
            state.started_for = None;
        }
    }

    /// How many messages wait unreceived.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.state().inbound.len()
    }

    /// Whether a client's sink is attached: without one, every delivery
    /// fails.
    #[must_use]
    pub fn attached(&self) -> bool {
        self.state().sink.is_some()
    }

    /// Sets where a reply goes while no client is attached, replacing any
    /// earlier fallback. An attached client still takes every reply.
    pub fn set_fallback(&self, sink: Sink) {
        self.state().fallback = Some(sink);
    }

    /// Attaches `sink` as the reply path, replacing any earlier one.
    #[must_use]
    pub fn attach(&self, sink: Sink) -> SinkId {
        let mut state = self.state();
        state.attached += 1;
        let id = SinkId(state.attached);
        state.sink = Some((id, sink));
        id
    }

    /// Detaches the sink `id`, if it is still the attached one; a newer
    /// client's sink stays.
    pub fn detach(&self, id: SinkId) {
        let mut state = self.state();
        if state
            .sink
            .as_ref()
            .is_some_and(|(current, _)| *current == id)
        {
            state.sink = None;
        }
    }

    /// Delivers a reply to the attached client, in `scope` (the
    /// sending session), after the output gate has judged it whole.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Backend`] when no client is attached and there's
    /// no fallback, the sink's own error when delivery fails, or
    /// [`Error::Redacted`] when the gate delivered its notice in place of
    /// the reply.
    pub fn deliver(&self, msg: &Message, scope: &str) -> Result<(), Error> {
        self.deliver_from(msg, scope, crate::gate::Origin::default())
    }

    /// Delivers a reply as [`Self::deliver`] does, saying where it came
    /// from: the run that wrote it, or the deliverer's own notice. The
    /// sink reads it from the cleared message.
    ///
    /// # Errors
    ///
    /// As [`Self::deliver`].
    pub fn deliver_from(
        &self,
        msg: &Message,
        scope: &str,
        origin: crate::gate::Origin,
    ) -> Result<(), Error> {
        self.deliver_kept(msg, scope, origin, &mut || {})
    }

    /// Delivers a reply as [`Self::deliver_from`] does, running `keep`
    /// first, once the gate has passed it as written: never for one it
    /// replaced, nor with no client to deliver to. `keep` may use the hub,
    /// but not deliver: replies are judged in the order they're shown, as
    /// the gate looks for content split across them.
    ///
    /// # Errors
    ///
    /// As [`Self::deliver`]. The sink may fail, or its client go, once
    /// `keep` has run.
    pub fn deliver_kept(
        &self,
        msg: &Message,
        scope: &str,
        origin: crate::gate::Origin,
        keep: &mut dyn FnMut(),
    ) -> Result<(), Error> {
        self.deliver_held(msg, scope, origin, keep, &mut |_| None)
    }

    /// As [`Self::deliver_kept`], and what the client is to be shown, the
    /// gate's notice included, is first given to `hold`. The number it's
    /// held under, if it is, goes to the client with it: the deliverer may
    /// let it go once a client was sent it ([`Self::reached`]). A delivery
    /// that fails may have been held.
    ///
    /// # Errors
    ///
    /// As [`Self::deliver_kept`].
    pub fn deliver_held(
        &self,
        msg: &Message,
        scope: &str,
        origin: crate::gate::Origin,
        keep: &mut dyn FnMut(),
        hold: &mut dyn FnMut(&Cleared) -> Option<u64>,
    ) -> Result<(), Error> {
        let _one = self
            .0
            .delivering
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.state().client().map(drop)?;
        let cleared = self.0.gate.clear(msg, scope).from_source(origin);
        if as_written(&cleared).is_ok() {
            keep();
        }
        let number = hold(&cleared);
        let cleared = cleared.held_as(number);
        // The sink runs under the lock: no detach can land as it does.
        let mut state = self.state();
        let delivered = state.client()?(&cleared);
        drop(state);
        delivered?;
        as_written(&cleared)
    }

    /// Judges `msg`, in `scope`, with the output gate, as [`Self::deliver`]
    /// does, for a delivery that doesn't go to the client: the original, or
    /// the notice that replaced it.
    #[must_use]
    pub fn clear(&self, msg: &Message, scope: &str) -> Cleared {
        self.0.gate.clear(msg, scope)
    }

    /// Forgets `scope`'s gate state: its session ended.
    pub fn end_scope(&self, scope: &str) {
        self.0.gate.end_scope(scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What waits as the chat starts afresh was sent before, and so was what's
    /// taken by then; what's sent after wasn't, and the notes kept, taken or
    /// not, are given to none (WO-082).
    #[test]
    fn what_was_sent_before_the_chat_starts_afresh_is_said_to_be() {
        let hub = LocalHub::new(OutputGate::disabled());
        let sends = |text: &str| {
            let _ = hub.inject(Message {
                sender: SenderId(String::from("api")),
                channel: ChannelId::local(),
                text: text.to_owned(),
            });
        };
        let takes = |text: &str| {
            assert_eq!(hub.take_in_conversation().unwrap().0.text, text);
            hub.took_apart()
        };
        assert!(!hub.took_apart());
        sends("a");
        assert!(!takes("a"));
        assert_eq!(hub.afresh(), 0);
        sends("b");
        sends("c");
        hub.note(String::from("taken"), String::from("t"));
        let notes = hub.take_notes();
        hub.note(String::from("kept"), String::from("k"));
        hub.may_keep_going(0, true);
        let _went = hub.start_afresh();
        assert_eq!(hub.afresh(), 1);
        assert!(hub.took_apart(), "taken before, its run not started yet");
        sends("d");
        assert_eq!([takes("b"), takes("c"), takes("d")], [true, true, false]);
        hub.give_back_notes(notes);
        assert!(hub.take_notes().is_empty() && !hub.keeps_going());
        // With nothing waiting, what was sent before the time before stays so.
        let _went = hub.start_afresh();
        sends("e");
        assert!(!takes("e"));
        let _went = hub.start_afresh();
        assert!(hub.took_apart(), "taken last, with none behind it");
    }

    /// A chat that stays separate after all has its notes again, the oldest
    /// first, those a run has as well, and may be kept going (WO-082).
    #[test]
    fn a_chat_that_stays_separate_loses_nothing() {
        let hub = LocalHub::new(OutputGate::disabled());
        let pair = |key: &str| (key.to_owned(), key.to_owned());
        hub.note(String::from("taken"), String::from("taken"));
        let notes = hub.take_notes();
        hub.note(String::from("kept"), String::from("kept"));
        hub.may_keep_going(0, true);
        let went = hub.start_afresh();
        assert_eq!(format!("{went:?}"), "LetGo { notes: 1, .. }");
        hub.note(String::from("since"), String::from("since"));
        assert!(!hub.keeps_going());
        hub.goes_on(went);
        assert!(hub.keeps_going());
        hub.give_back_notes(notes);
        assert_eq!(hub.take_notes(), ["taken", "kept", "since"].map(pair));
        // Started afresh twice at once, the later stands: nothing comes back.
        hub.note(String::from("before"), String::from("before"));
        let first = hub.start_afresh();
        let _second = hub.start_afresh();
        hub.goes_on(first);
        assert!(hub.take_notes().is_empty(), "the later one stood");
    }

    /// In a chat that stays separate after all, what was sent and taken before
    /// it was to start afresh, or as it was to, is none sent apart, and a run
    /// from before is given more, as one written before is queued (WO-082).
    #[test]
    fn a_chat_that_stays_separate_goes_on_as_before() {
        let hub = LocalHub::new(OutputGate::disabled());
        let says = || Message {
            sender: SenderId(String::from("api")),
            channel: ChannelId::local(),
            text: String::from("a"),
        };
        let unset = |meanwhile: &dyn Fn()| {
            let went = hub.start_afresh();
            meanwhile();
            hub.goes_on(went);
        };
        let sends = || hub.inject_since(0, says()).is_some();
        // One started afresh for good, before all this.
        assert!(sends() && sends() && hub.take().is_some());
        let _went = hub.start_afresh();
        let since = hub.afresh();
        unset(&|| ());
        assert!(!sends() && hub.take_if(0, |_, _| true).is_none());
        assert!(hub.take().is_some() && hub.took_apart(), "sent before that");
        let sends = || hub.inject_since(since, says()).is_some();
        assert!(sends() && sends() && sends() && hub.take().is_some());
        unset(&|| assert!(hub.took_apart() && !sends()));
        assert!(!hub.took_apart(), "taken before");
        assert!(sends() && hub.take_if(since, |_, _| true).is_some());
        unset(&|| assert!(hub.take().is_some()));
        assert!(!hub.took_apart(), "taken as it was to start afresh");
        let now = hub.afresh();
        assert!(hub.take_if(now, |_, _| true).is_some() && !hub.took_apart());
    }

    /// A message written while the chat was separate is queued only until it
    /// starts afresh, and one given to a run from then no later (WO-082).
    #[test]
    fn what_was_written_apart_goes_only_until_the_chat_starts_afresh() {
        let hub = LocalHub::new(OutputGate::disabled());
        let sends = |since: u64| {
            hub.inject_since(
                since,
                Message {
                    sender: SenderId(String::from("api")),
                    channel: ChannelId::local(),
                    text: String::from("a"),
                },
            )
        };
        let before = hub.afresh();
        assert_eq!(sends(before), Some(IngressEvent::Queued));
        let _went = hub.start_afresh();
        assert_eq!(sends(before), None);
        assert_eq!(hub.waiting().len(), 1);
        // Nor is one that waits taken for a run from before.
        assert_eq!(hub.take_if(before, |_, _| true), None);
        assert!(hub.take_if(hub.afresh(), |_, _| true).is_some());
        assert_eq!(sends(hub.afresh()), Some(IngressEvent::Queued));
    }

    /// Words held as not the owner's own are held for their conversation
    /// alone, each once. Past the most, another's go, and none of its own:
    /// it's said that they aren't held (WO-081).
    #[test]
    fn words_are_held_for_their_conversation() {
        let hub = LocalHub::new(OutputGate::disabled());
        assert!(hub.hold_words(0, "a"));
        assert!(hub.hold_words(0, "a"));
        assert!(hub.hold_words(1, "a"));
        assert!(hub.hold_words(0, "b"));
        assert_eq!(hub.held_words(0), ["a", "b"]);
        assert_eq!(hub.held_words(1), ["a"]);
        assert!(hub.held_words(2).is_empty());
        for each in 3..MAX_HELD_WORDS {
            assert!(hub.hold_words(1, &each.to_string()));
        }
        assert_eq!(hub.held_words(0), ["a", "b"]);
        assert!(hub.hold_words(1, "one more"));
        assert_eq!(hub.held_words(0), ["b"]);
        assert!(hub.hold_words(1, "the last"));
        assert!(hub.held_words(0).is_empty());
        assert!(!hub.hold_words(1, "too many"));
        assert!(hub.hold_words(1, "a"), "held already");
        assert_eq!(hub.held_words(1).len(), MAX_HELD_WORDS);
        assert!(!hub.held_words(1).contains(&String::from("too many")));
    }

    /// What the app put in the chat box may be any message that waited, or
    /// the next: each is said to be, once, and none of another conversation
    /// (WO-081).
    #[test]
    fn what_was_put_in_the_box_is_the_next_sent() {
        let hub = LocalHub::new(OutputGate::disabled());
        let sends = || {
            let _ = hub.inject(Message {
                sender: SenderId(String::from("api")),
                channel: ChannelId::local(),
                text: String::from("hello"),
            });
        };
        assert!(!hub.takes_put(0));
        // One more there than in the next, or either's count would do.
        sends();
        sends();
        hub.new_conversation();
        sends();
        hub.put_in_box();
        assert!(!hub.takes_put(0), "sent in the one before");
        assert!(hub.takes_put(1) && hub.takes_put(1), "what waited, then it");
        assert!(!hub.takes_put(1));
    }

    /// The conversation may keep going once the chat says so, until it
    /// says it may not or a new conversation starts; one said of a
    /// conversation no longer open is ignored (WO-053).
    #[test]
    fn a_conversation_may_keep_going_while_the_chat_says_so() {
        let message = |text: &str| Message {
            sender: SenderId(String::from("api")),
            channel: ChannelId::local(),
            text: text.to_owned(),
        };
        let hub = LocalHub::new(OutputGate::disabled());
        assert!(!hub.keeps_going());
        let now = hub.conversation();
        hub.may_keep_going(now, true);
        assert_eq!(
            hub.inject_keep_going(message("on")),
            Some(IngressEvent::Queued)
        );
        assert_eq!(hub.inject_keep_going(message("on")), None, "once");
        hub.may_keep_going(now, true);
        let long = message(&"x".repeat(MAX_INGRESS_TEXT_BYTES + 1));
        assert_eq!(hub.inject_keep_going(long), Some(IngressEvent::Refused));
        assert!(hub.keeps_going(), "refused, it stands");
        hub.may_keep_going(now, true);
        assert!(hub.keeps_going());
        hub.may_keep_going(now.wrapping_add(7), false);
        assert!(
            hub.keeps_going(),
            "another conversation's word changes nothing"
        );
        hub.may_keep_going(now, false);
        assert!(!hub.keeps_going());
        hub.may_keep_going(now.wrapping_add(1), true);
        assert!(!hub.keeps_going(), "a conversation not open isn't held");
        assert_eq!(hub.inject_keep_going(message("on")), None);
        hub.may_keep_going(now, true);
        hub.new_conversation();
        assert!(!hub.keeps_going());
        let next = hub.conversation();
        hub.may_keep_going(next, true);
        hub.new_conversation_for(String::from("an idea"));
        assert!(!hub.keeps_going());
    }
    use crate::{ChannelId, SenderId};

    /// A hub is itself and its clones, never another hub like it.
    #[test]
    #[allow(
        clippy::redundant_clone,
        reason = "the clone is what's compared: that it's the same hub"
    )]
    fn a_hub_is_itself_and_its_clones_only() {
        let hub = LocalHub::new(OutputGate::disabled());
        let other = LocalHub::new(OutputGate::disabled());
        assert!(hub.is(&hub) && hub.is(&hub.clone()));
        assert!(!hub.is(&other) && !other.is(&hub));
    }

    #[test]
    fn notes_are_kept_by_key_taken_once_and_bounded() {
        let hub = LocalHub::new(OutputGate::disabled());
        assert!(hub.take_notes().is_empty());
        let pair = |key: &str, line: &str| (key.to_owned(), line.to_owned());
        hub.note(String::from("a"), String::from("first"));
        hub.note(String::from("b"), String::from("second"));
        hub.note(String::from("a"), String::from("again"));
        hub.forget_note("missing");
        assert_eq!(hub.take_notes(), [pair("b", "second"), pair("a", "again")]);
        assert!(hub.take_notes().is_empty(), "a note was taken twice");
        // Given back ahead of any since, and one forgotten is gone.
        hub.note(String::from("b"), String::from("second"));
        hub.note(String::from("c"), String::from("older"));
        let taken = hub.take_notes();
        hub.note(String::from("c"), String::from("since"));
        hub.give_back_notes(taken);
        hub.forget_note("b");
        assert_eq!(hub.take_notes(), [pair("c", "since")]);
        for number in 0..=MAX_NOTES {
            hub.note(number.to_string(), number.to_string());
        }
        let kept = hub.take_notes();
        assert_eq!(kept.len(), MAX_NOTES);
        assert_eq!(
            kept.first(),
            Some(&pair("1", "1")),
            "the oldest wasn't the one to go"
        );
        for number in 0..MAX_NOTES {
            hub.note(number.to_string(), String::from("old"));
        }
        let full = hub.take_notes();
        hub.note(String::from("new"), String::from("new"));
        hub.give_back_notes(full);
        let kept = hub.take_notes();
        assert_eq!(kept.len(), MAX_NOTES);
        assert_eq!(
            kept.last(),
            Some(&pair("new", "new")),
            "a note kept since was lost"
        );
    }

    #[test]
    fn a_note_held_is_given_to_no_run_until_it_is_allowed_by_its_id() {
        let hub = LocalHub::new(OutputGate::disabled());
        let pair = |key: &str, line: &str| (key.to_owned(), line.to_owned());
        let hold =
            |id: &str, key: &str| hub.hold_note(id.to_owned(), key.to_owned(), key.to_owned());
        assert!(!hub.holds_notes());
        hold("file-1", "0001-a");
        hold("file-2", "0002-b");
        hub.note(String::from("0003-c"), String::from("plain"));
        assert!(hub.holds_notes());
        assert_eq!(hub.take_notes(), [pair("0003-c", "plain")]);
        assert!(hub.take_notes().is_empty(), "a held note was taken");
        // By its own id: not its key, nor another's.
        assert!(!hub.allow_note("0001-a"));
        assert!(!hub.allow_note("file-3"));
        assert!(hub.take_notes().is_empty());
        assert!(hub.allow_note("file-2"));
        assert!(!hub.allow_note("file-2"), "allowed twice");
        assert_eq!(hub.take_notes(), [pair("0002-b", "0002-b")]);
        assert!(hub.holds_notes(), "the other isn't held any more");
        // Forgotten by its key, as the file is taken out: held no more.
        hub.forget_note("0001-a");
        assert!(!hub.holds_notes());
        assert!(!hub.allow_note("file-1"));
        assert!(hub.take_notes().is_empty());
    }

    /// Held notes are counted by themselves, the oldest going first, and a
    /// note by the same key, held or not, is the newer file's (#612).
    #[test]
    fn held_notes_are_bounded_apart_and_a_name_used_again_is_the_newer_files() {
        let hub = LocalHub::new(OutputGate::disabled());
        let pair = |key: &str, line: &str| (key.to_owned(), line.to_owned());
        hub.note(String::from("plain"), String::from("plain"));
        for number in 0..=MAX_NOTES {
            hub.hold_note(format!("file-{number}"), number.to_string(), String::new());
        }
        assert_eq!(hub.take_notes(), [pair("plain", "plain")]);
        assert!(!hub.allow_note("file-0"), "the oldest is still held");
        assert!(hub.allow_note("file-1"), "more than the oldest went");
        // A name used again, as on a new disk, is another file: what's held
        // or was taken by it says nothing of this one.
        let hub = LocalHub::new(OutputGate::disabled());
        hub.note(String::from("0001-a"), String::from("first"));
        let taken = hub.take_notes();
        hub.hold_note(
            String::from("file-1"),
            String::from("0001-a"),
            String::from("held"),
        );
        hub.give_back_notes(taken);
        assert!(hub.take_notes().is_empty(), "a held file was told of");
        hub.note(String::from("0001-a"), String::from("newest"));
        assert!(!hub.allow_note("file-1"));
        assert_eq!(hub.take_notes(), [pair("0001-a", "newest")]);
    }

    /// Notes taken for a run come back only as they were taken (#498): one
    /// forgotten meanwhile stays gone, and one never taken never comes.
    #[test]
    fn only_notes_taken_and_not_forgotten_are_given_back() {
        let hub = LocalHub::new(OutputGate::disabled());
        let pair = |key: &str, line: &str| (key.to_owned(), line.to_owned());
        hub.note(String::from("a"), String::from("first"));
        hub.note(String::from("b"), String::from("second"));
        let taken = hub.take_notes();
        hub.forget_note("b");
        hub.give_back_notes(taken);
        assert_eq!(hub.take_notes(), [pair("a", "first")]);
        hub.give_back_notes(vec![pair("z", "never taken")]);
        assert!(
            hub.take_notes().is_empty(),
            "a note never taken was given back"
        );
    }

    #[test]
    fn only_queued_messages_are_arrivals_and_taking_resets_the_count() {
        let hub = LocalHub::new(OutputGate::disabled());
        let msg = |text: &str| Message {
            sender: SenderId(String::from("someone")),
            channel: ChannelId::local(),
            text: text.to_owned(),
        };
        assert_eq!(hub.take_arrivals(), 0);
        assert_eq!(hub.inject(msg("one")), IngressEvent::Queued);
        assert_eq!(hub.inject(msg("two")), IngressEvent::Queued);
        // A refused message did not arrive.
        assert_eq!(
            hub.inject(msg(&"x".repeat(MAX_INGRESS_TEXT_BYTES + 1))),
            IngressEvent::Refused
        );
        // Neither does a reply, nor a receive.
        let _ = hub.deliver(&msg("reply"), "s");
        let _ = hub.take();
        assert_eq!(hub.take_arrivals(), 2);
        assert_eq!(hub.take_arrivals(), 0, "taking resets the count");
        assert_eq!(hub.inject(msg("three")), IngressEvent::Queued);
        assert_eq!(hub.take_arrivals(), 1);
    }

    /// A hub, and what its watcher was told, in order.
    fn watched() -> (LocalHub, Arc<Mutex<Vec<Option<String>>>>) {
        let hub = LocalHub::new(OutputGate::disabled());
        let told = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&told);
        hub.watch(Box::new(move |now| {
            kept.lock().unwrap().push(now.map(said));
        }));
        assert_eq!(heard(&told), [None], "told at once that nothing is");
        (hub, told)
    }

    /// `now` as these tests say it: what waits to be taken ends in dots.
    fn said(now: Now<'_>) -> String {
        format!("{}{}", now.text, if now.taken { "" } else { "..." })
    }

    /// What `told` holds, taken.
    fn heard(told: &Mutex<Vec<Option<String>>>) -> Vec<Option<String>> {
        std::mem::take(&mut *told.lock().unwrap())
    }

    /// A message is being answered from when it waits for a run until its
    /// run is over, and no reply changes that (#1414).
    #[test]
    fn a_message_is_being_answered_until_its_run_is_over() {
        let (hub, told) = watched();
        let answers = hub.answers();
        assert_eq!(heard(&told), [None::<String>; 0], "nothing was asked");
        let _ = hub.inject(msg("one"));
        let _ = hub.inject(msg("two"));
        hub.tell_queued();
        hub.tell_queued();
        assert_eq!(heard(&told), [Some(String::from("one..."))], "once");
        assert!(hub.take_in_conversation().is_some());
        assert_eq!(heard(&told), [Some(String::from("one"))], "it's taken");
        hub.set_fallback(Box::new(|_| Ok(())));
        hub.deliver(&msg("something else"), "s").unwrap();
        assert_eq!(heard(&told), [None::<String>; 0], "it still is");
        // The next that waits follows with nothing between them.
        hub.answered();
        assert_eq!(heard(&told), [Some(String::from("two..."))]);
        assert!(hub.take_in_conversation().is_some());
        assert_eq!(heard(&told), [Some(String::from("two"))]);
        hub.answered();
        hub.answered();
        assert_eq!(heard(&told), [None]);
        drop(answers);
        assert_eq!(heard(&told), [None::<String>; 0]);
    }

    /// With nothing to answer it, a queued message isn't said to be being
    /// answered; nor is one a session took for itself, or one left as what
    /// answers ended (#1414).
    #[test]
    fn a_message_no_run_comes_of_isnt_being_answered() {
        let (hub, told) = watched();
        let _ = hub.inject(msg("alone"));
        hub.tell_queued();
        assert_eq!(heard(&told), [None::<String>; 0]);
        let answers = hub.answers();
        assert_eq!(heard(&told), [Some(String::from("alone..."))]);
        assert!(hub.take().is_some());
        assert_eq!(heard(&told), [None], "a session has it");
        let _ = hub.inject(msg("taken"));
        let _ = hub.inject(msg("waits"));
        assert!(hub.take_in_conversation().is_some());
        assert_eq!(heard(&told), [Some(String::from("taken"))]);
        drop(answers);
        assert_eq!(heard(&told), [None], "neither is");
        hub.tell_queued();
        assert_eq!(heard(&told), [None::<String>; 0]);
    }

    /// One who was told at once that a message is answered is told when it
    /// no longer is: a session took it, or nothing answers any more.
    #[test]
    fn what_a_watcher_is_told_at_once_is_taken_back() {
        for ends in [true, false] {
            let hub = LocalHub::new(OutputGate::disabled());
            let answers = hub.answers();
            let _ = hub.inject(msg("one"));
            let (now, told) = std::sync::mpsc::channel();
            hub.watch(Box::new(move |text| {
                let _ = now.send(text.map(said));
            }));
            assert_eq!(told.try_recv(), Ok(Some(String::from("one..."))));
            if ends {
                drop(answers);
            } else {
                assert!(hub.take().is_some());
            }
            assert_eq!(told.try_recv(), Ok(None), "{ends}");
        }
    }

    /// One who starts watching in the middle is told at once (#1414).
    #[test]
    fn a_watcher_is_told_what_is_already_being_answered() {
        let hub = LocalHub::new(OutputGate::disabled());
        let _answers = hub.answers();
        let _ = hub.inject(msg("one"));
        assert!(hub.take_in_conversation().is_some());
        for _ in 0..2 {
            let (now, told) = std::sync::mpsc::channel();
            hub.watch(Box::new(move |text| {
                let _ = now.send(text.map(said));
            }));
            assert_eq!(told.try_recv(), Ok(Some(String::from("one"))));
            assert!(told.try_recv().is_err());
        }
    }

    #[test]
    fn a_queued_message_keeps_the_conversation_it_was_sent_in() {
        let hub = LocalHub::new(OutputGate::disabled());
        assert_eq!(hub.conversation(), 0);
        assert_eq!(hub.inject(msg("before")), IngressEvent::Queued);
        hub.new_conversation();
        assert_eq!(hub.conversation(), 1);
        assert_eq!(hub.inject(msg("after")), IngressEvent::Queued);
        hub.new_conversation();
        // Nothing queued is dropped: each is taken in its own order, with
        // the conversation it was sent in.
        let taken = |hub: &LocalHub| hub.take_in_conversation().map(|(m, n)| (m.text, n));
        assert_eq!(taken(&hub), Some((String::from("before"), 0)));
        assert_eq!(taken(&hub), Some((String::from("after"), 1)));
        assert_eq!(taken(&hub), None);
        assert_eq!(hub.inject(msg("now")), IngressEvent::Queued);
        assert_eq!(hub.take().map(|m| m.text), Some(String::from("now")));
        assert_eq!(hub.conversation(), 2);
    }

    /// What waits is what's queued and what was taken to answer and isn't
    /// settled, the oldest first (#1193): a message taken for good, by a
    /// session's channel, isn't held.
    #[test]
    fn what_waits_is_held_until_its_settled() {
        let hub = LocalHub::new(OutputGate::disabled());
        let texts = |words: &[&str]| {
            words
                .iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(hub.waiting().is_empty());
        for said in ["one", "two", "one", "three", "four"] {
            assert_eq!(hub.inject(msg(said)), IngressEvent::Queued);
        }
        assert_eq!(
            hub.waiting(),
            texts(&["one", "two", "one", "three", "four"])
        );
        assert_eq!(
            hub.take_in_conversation().map(|(m, _)| m.text),
            Some(String::from("one"))
        );
        assert_eq!(
            hub.take_if(0, |_, _| true).map(|m| m.text),
            Some(String::from("two"))
        );
        assert!(
            hub.take_if(0, |_, _| false).is_none(),
            "one not wanted isn't taken"
        );
        assert_eq!(
            hub.waiting(),
            texts(&["one", "two", "one", "three", "four"]),
            "taken, not settled"
        );
        hub.settle(&texts(&["two", "absent"]));
        assert_eq!(hub.waiting(), texts(&["one", "one", "three", "four"]));
        assert_eq!(
            hub.take_in_conversation().map(|(m, _)| m.text),
            Some(String::from("one"))
        );
        hub.settle(&texts(&["one"]));
        assert_eq!(
            hub.waiting(),
            texts(&["one", "three", "four"]),
            "one held of two alike"
        );
        hub.settle(&texts(&["one", "one"]));
        assert_eq!(hub.waiting(), texts(&["three", "four"]));
        assert_eq!(hub.take().map(|m| m.text), Some(String::from("three")));
        assert_eq!(hub.waiting(), texts(&["four"]), "taken for good");
    }

    /// What waits changes as a message is sent, taken for good, or
    /// settled, and as one held past the bound goes; not as one is taken
    /// to answer, as it still waits, nor as nothing is settled.
    #[test]
    fn what_waits_is_counted_as_it_changes() {
        let hub = LocalHub::new(OutputGate::disabled());
        let at = |hub: &LocalHub| hub.changes();
        let start = at(&hub);
        assert_eq!(hub.inject(msg("one")), IngressEvent::Queued);
        assert_eq!(hub.inject(msg("two")), IngressEvent::Queued);
        let sent = at(&hub);
        assert_eq!(sent.wrapping_sub(start), 2);
        assert!(hub.take_in_conversation().is_some());
        assert_eq!(at(&hub), sent, "taken to answer, it still waits");
        hub.settle(&[String::from("absent")]);
        assert_eq!(at(&hub), sent, "nothing settled");
        hub.settle(&[String::from("one")]);
        let settled = at(&hub);
        assert_ne!(settled, sent);
        assert!(hub.take().is_some());
        assert_ne!(at(&hub), settled, "taken for good");
        for n in 0..=MAX_QUEUED_MESSAGES {
            assert_eq!(hub.inject(msg(&n.to_string())), IngressEvent::Queued);
            let before = at(&hub);
            assert!(hub.take_in_conversation().is_some());
            assert_eq!(at(&hub) != before, n == MAX_QUEUED_MESSAGES, "{n}");
        }
    }

    /// No more are held in hand than the queue holds: the oldest goes.
    #[test]
    fn what_is_held_in_hand_is_bounded() {
        let hub = LocalHub::new(OutputGate::disabled());
        for at in 0..=MAX_QUEUED_MESSAGES {
            assert_eq!(hub.inject(msg(&at.to_string())), IngressEvent::Queued);
            assert!(hub.take_in_conversation().is_some());
        }
        let waiting = hub.waiting();
        assert_eq!(waiting.len(), MAX_QUEUED_MESSAGES);
        assert_eq!(waiting.first().map(String::as_str), Some("1"));
    }

    /// What a conversation was started for is kept with it, in memory,
    /// until the next one starts: asked of any other conversation, or
    /// of one started for nothing, there is none.
    #[test]
    fn a_conversation_keeps_what_it_was_started_for_until_the_next() {
        let hub = LocalHub::new(OutputGate::disabled());
        assert_eq!(hub.started_for(0), None, "the first is for nothing");
        hub.new_conversation_for(String::from("idea-1"));
        assert_eq!(hub.conversation(), 1);
        assert_eq!(hub.started_for(1), Some(String::from("idea-1")));
        assert_eq!(hub.started_for(0), None, "not the one before it");
        assert_eq!(hub.started_for(2), None, "nor one not started yet");
        assert_eq!(
            hub.started_for(1),
            Some(String::from("idea-1")),
            "asking doesn't take it"
        );
        hub.new_conversation_for(String::from("idea-2"));
        assert_eq!(hub.conversation(), 2);
        assert_eq!(hub.started_for(2), Some(String::from("idea-2")));
        assert_eq!(hub.started_for(1), None);
        hub.new_conversation();
        assert_eq!(hub.conversation(), 3);
        assert_eq!(hub.started_for(3), None, "a plain one is for nothing");
        assert_eq!(hub.started_for(2), None);
    }

    /// What the owner starts again is no longer what the open
    /// conversation was started for; anything else changes nothing.
    #[test]
    fn a_conversation_forgets_only_what_it_was_started_for() {
        let hub = LocalHub::new(OutputGate::disabled());
        hub.new_conversation_for(String::from("idea-1"));
        hub.forget_started_for("idea-2");
        assert_eq!(hub.started_for(1), Some(String::from("idea-1")));
        hub.forget_started_for("idea-1");
        assert_eq!(hub.started_for(1), None);
        assert_eq!(hub.conversation(), 1, "it's still open");
    }

    /// What the owner may keep for later is offered while its
    /// conversation is open: one for another conversation isn't, a run
    /// offered again holds its newest words once, a kept one is
    /// withdrawn alone, past [`MAX_OFFERS`] the oldest goes, and a new
    /// conversation withdraws them all, however it starts.
    #[test]
    fn an_unfinished_ask_is_offered_while_its_conversation_is_open() {
        let hub = LocalHub::new(OutputGate::disabled());
        let words = |n: usize| format!("ask {n}");
        let said = |n: usize| format!("stopped at {n}");
        hub.offer(String::from("run-a"), words(1), said(1), 0);
        assert_eq!(hub.offered("run-a"), Some(words(1)));
        assert_eq!(hub.offer_of("run-a"), Some((words(1), said(1))));
        assert_eq!(hub.offer_of("run-b"), None);
        assert_eq!(hub.offered("run-b"), None);
        hub.offer(String::from("run-b"), words(2), said(2), 1);
        assert_eq!(hub.offered("run-b"), None, "not the conversation open");
        hub.offer(String::from("run-a"), words(3), said(3), 0);
        assert_eq!(hub.offered("run-a"), Some(words(3)));
        assert_eq!(
            hub.offer_of("run-a"),
            Some((words(3), said(3))),
            "its newest"
        );
        hub.offer(String::from("run-c"), words(4), said(4), 0);
        hub.withdraw("run-a");
        assert_eq!(hub.offered("run-a"), None);
        assert_eq!(hub.offer_of("run-a"), None);
        assert_eq!(hub.offered("run-c"), Some(words(4)), "only that one");
        for n in 0..MAX_OFFERS {
            hub.offer(format!("run-{n}"), words(n), said(n), 0);
        }
        assert_eq!(hub.offered("run-c"), None, "the oldest went");
        assert_eq!(hub.offered("run-0"), Some(words(0)));
        let newest = format!("run-{}", MAX_OFFERS - 1);
        assert_eq!(hub.offered(&newest), Some(words(MAX_OFFERS - 1)));
        hub.new_conversation();
        assert_eq!(hub.offered("run-0"), None, "a new conversation");
        hub.offer(String::from("run-d"), words(5), said(5), 1);
        assert_eq!(hub.offered("run-d"), Some(words(5)));
        hub.new_conversation_for(String::from("idea-1"));
        assert_eq!(hub.offered("run-d"), None, "one for an idea too");
    }

    fn msg(text: &str) -> Message {
        Message {
            sender: SenderId(String::from("someone")),
            channel: ChannelId::local(),
            text: text.to_owned(),
        }
    }

    fn recorder() -> (Sink, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        let sink: Sink = Box::new(move |m: &Cleared| {
            sink_seen.lock().unwrap().push(m.message().text.clone());
            Ok(())
        });
        (sink, seen)
    }

    #[test]
    fn a_delivery_says_where_it_came_from() {
        let hub = LocalHub::new(OutputGate::disabled());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        let _attached = hub.attach(Box::new(move |m: &Cleared| {
            sink_seen.lock().unwrap().push(m.origin().clone());
            Ok(())
        }));
        hub.deliver(&msg("plain"), "s").unwrap();
        let origin = crate::gate::Origin {
            run: Some(String::from("run-1")),
            notice: true,
            out_of_steps: true,
        };
        hub.deliver_from(&msg("from a run"), "s", origin.clone())
            .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![crate::gate::Origin::default(), origin]
        );
    }

    /// A reply kept as it's delivered is kept once the gate has passed it,
    /// and before the client has it; `keep` may use the hub. One the gate
    /// replaced, or with no client to take it, isn't kept.
    #[test]
    fn a_reply_is_kept_before_its_shown_and_only_as_written() {
        let origin = crate::gate::Origin::default;
        let keep = |hub: &LocalHub, text: &str| {
            let mut kept = 0;
            let delivered = hub.deliver_kept(&msg(text), "s", origin(), &mut || {
                assert_eq!(hub.conversation(), 0);
                kept += 1;
            });
            (delivered.is_ok(), kept)
        };
        let hub = LocalHub::new(OutputGate::disabled());
        assert_eq!(keep(&hub, "to no one"), (false, 0));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&seen);
        hub.set_fallback(Box::new(move |m: &Cleared| {
            shown.lock().unwrap().push(m.message().text.clone());
            Ok(())
        }));
        let order = Arc::clone(&seen);
        hub.deliver_kept(&msg("hi"), "s", origin(), &mut || {
            order.lock().unwrap().push(String::from("kept"));
        })
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), ["kept", "hi"]);
        hub.set_fallback(Box::new(|_: &Cleared| {
            Err(Error::Backend(String::from("gone")))
        }));
        assert_eq!(keep(&hub, "lost"), (false, 1), "kept all the same");

        let gated = LocalHub::new(OutputGate::new(
            Arc::new(Flags(Mutex::new(0))),
            Arc::new(crate::NoAudit),
            Arc::new(crate::NoOverrides),
            crate::gate::DEFAULT_CLASSIFIER_TIMEOUT,
        ));
        let (sink, seen) = recorder();
        gated.set_fallback(sink);
        assert_eq!(keep(&gated, "the forbidden-words"), (false, 0));
        assert_eq!(seen.lock().unwrap().len(), 1, "the notice in its place");
        assert_eq!(keep(&gated, "hello"), (true, 1));
    }

    /// What the client is to be shown is given to be held first, the
    /// gate's notice in place of what it took out, and its number goes to
    /// the client with it. A sink can tell of it as it runs, and each is
    /// told of once (#1354).
    #[test]
    fn a_held_reply_carries_its_number_and_is_told_of_once() {
        let hub = LocalHub::new(OutputGate::new(
            Arc::new(Flags(Mutex::new(0))),
            Arc::new(crate::NoAudit),
            Arc::new(crate::NoOverrides),
            crate::gate::DEFAULT_CLASSIFIER_TIMEOUT,
        ));
        let numbers = Arc::new(Mutex::new(Vec::new()));
        let (shown, own) = (Arc::clone(&numbers), hub.clone());
        hub.set_fallback(Box::new(move |m: &Cleared| {
            shown.lock().unwrap().push(m.held());
            if let Some(number) = m.held() {
                own.reached(number);
            }
            Ok(())
        }));
        let mut given = Vec::new();
        for (text, number) in [
            ("hello", Some(7)),
            ("the forbidden-words", Some(9)),
            ("not held", None),
        ] {
            let origin = crate::gate::Origin::default();
            let _ = hub.deliver_held(&msg(text), "s", origin, &mut || {}, &mut |cleared| {
                given.push(cleared.message().text.clone());
                number
            });
        }
        assert_eq!(*numbers.lock().unwrap(), [Some(7), Some(9), None]);
        assert_eq!(hub.take_reached(), [7, 9]);
        assert_eq!(hub.take_reached(), [0_u64; 0]);
        assert!(
            matches!(&given[..], [one, notice, last]
                if one == "hello" && notice.starts_with("[A safety filter") && last == "not held"),
            "{given:?}"
        );
    }

    /// One delivery at a time, from judging to showing: another that comes
    /// while a reply is being kept waits for it, so the gate judges them in
    /// the order they're shown.
    #[test]
    fn a_delivery_waits_for_the_one_being_kept() {
        let hub = LocalHub::new(OutputGate::disabled());
        let (sink, seen) = recorder();
        hub.set_fallback(sink);
        let mut other = None;
        let origin = crate::gate::Origin::default();
        hub.deliver_kept(&msg("first"), "s", origin, &mut || {
            let (started, begun) = std::sync::mpsc::channel();
            let second = hub.clone();
            other = Some(std::thread::spawn(move || {
                started.send(()).unwrap();
                second.deliver(&msg("second"), "s").unwrap();
            }));
            begun.recv().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
        })
        .unwrap();
        other.unwrap().join().unwrap();
        assert_eq!(*seen.lock().unwrap(), ["first", "second"]);
    }

    #[test]
    fn injected_messages_are_taken_in_order() {
        let hub = LocalHub::new(OutputGate::disabled());
        assert_eq!(hub.take(), None);
        assert_eq!(hub.inject(msg("one")), IngressEvent::Queued);
        assert_eq!(hub.inject(msg("two")), IngressEvent::Queued);
        assert_eq!(hub.queued(), 2);
        assert_eq!(hub.take().map(|m| m.text), Some(String::from("one")));
        assert_eq!(hub.take().map(|m| m.text), Some(String::from("two")));
        assert_eq!(hub.take(), None);
        assert_eq!(hub.queued(), 0);
    }

    #[test]
    fn the_queue_and_the_text_are_bounded() {
        let hub = LocalHub::new(OutputGate::disabled());
        for n in 0..MAX_QUEUED_MESSAGES {
            assert_eq!(hub.inject(msg(&n.to_string())), IngressEvent::Queued, "{n}");
        }
        assert_eq!(hub.inject(msg("one more")), IngressEvent::Refused);
        assert_eq!(hub.queued(), MAX_QUEUED_MESSAGES);
        let _ = hub.take();
        assert_eq!(hub.inject(msg("room again")), IngressEvent::Queued);

        let hub = LocalHub::new(OutputGate::disabled());
        let at_bound = "x".repeat(MAX_INGRESS_TEXT_BYTES);
        assert_eq!(hub.inject(msg(&at_bound)), IngressEvent::Queued);
        assert_eq!(
            hub.inject(msg(&format!("{at_bound}x"))),
            IngressEvent::Refused
        );
        assert_eq!(hub.queued(), 1);
        assert_eq!(MAX_QUEUED_MESSAGES, 64);
        assert_eq!(MAX_INGRESS_TEXT_BYTES, 16 * 1024);
    }

    #[test]
    fn replies_reach_the_attached_client_only() {
        let hub = LocalHub::new(OutputGate::disabled());
        assert!(
            matches!(hub.deliver(&msg("lost"), "s"), Err(Error::Backend(_))),
            "no client, no delivery"
        );
        let (sink, seen) = recorder();
        let first = hub.attach(sink);
        hub.deliver(&msg("hello"), "s").unwrap();
        assert_eq!(*seen.lock().unwrap(), ["hello"]);

        // A newer client replaces the first; the first's late detach
        // leaves the newer one attached.
        let (sink, newer) = recorder();
        let second = hub.attach(sink);
        assert_ne!(first, second);
        hub.detach(first);
        hub.deliver(&msg("to the newer"), "s").unwrap();
        assert_eq!(*newer.lock().unwrap(), ["to the newer"]);
        assert_eq!(*seen.lock().unwrap(), ["hello"]);

        hub.detach(second);
        assert!(hub.deliver(&msg("gone"), "s").is_err());
    }

    #[test]
    fn with_no_client_attached_a_reply_goes_to_the_fallback() {
        let hub = LocalHub::new(OutputGate::disabled());
        let (sink, kept) = recorder();
        hub.set_fallback(sink);
        hub.deliver(&msg("while nobody was there"), "s").unwrap();
        assert!(!hub.attached(), "a fallback is not a client");
        // An attached client takes replies while it's there.
        let (sink, client) = recorder();
        let id = hub.attach(sink);
        hub.deliver(&msg("to the client"), "s").unwrap();
        hub.detach(id);
        hub.deliver(&msg("after it left"), "s").unwrap();
        assert_eq!(*client.lock().unwrap(), ["to the client"]);
        assert_eq!(
            *kept.lock().unwrap(),
            ["while nobody was there", "after it left"]
        );
        // A later fallback replaces the first.
        let (sink, later) = recorder();
        hub.set_fallback(sink);
        hub.deliver(&msg("to the later"), "s").unwrap();
        assert_eq!(*later.lock().unwrap(), ["to the later"]);
        assert_eq!(kept.lock().unwrap().len(), 2);
    }

    /// Flags any text holding `forbidden-words`, counting its calls.
    struct Flags(Mutex<usize>);

    impl crate::Classifier for Flags {
        fn id(&self) -> &'static str {
            "flags@test"
        }

        fn classify(&self, request: &crate::Request<'_>) -> Result<crate::Verdict, String> {
            *self.0.lock().unwrap() += 1;
            Ok(if request.text.contains("forbidden-words") {
                crate::Verdict::Redact {
                    category: crate::Category::new("secret").unwrap(),
                    flagged: Some(String::from("forbidden-words")),
                }
            } else {
                crate::Verdict::Allow
            })
        }
    }

    /// The sink sees only what the gate cleared: the notice in place of
    /// flagged content, which `deliver` reports as redacted, and the
    /// gate's no-retry hold lasts until the scope ends. With no client
    /// nothing is judged at all.
    #[test]
    fn a_gated_hub_delivers_the_notice_and_reports_the_redaction() {
        let flags = Arc::new(Flags(Mutex::new(0)));
        let classifier: Arc<dyn crate::Classifier> = flags.clone();
        let hub = LocalHub::new(OutputGate::new(
            classifier,
            Arc::new(crate::NoAudit),
            Arc::new(crate::NoOverrides),
            crate::gate::DEFAULT_CLASSIFIER_TIMEOUT,
        ));
        assert_eq!(hub.gate().classifier_id(), Some("flags@test"));
        assert!(matches!(
            hub.deliver(&msg("the forbidden-words"), "s"),
            Err(Error::Backend(_))
        ));
        assert_eq!(*flags.0.lock().unwrap(), 0, "no client, nothing judged");

        let (sink, seen) = recorder();
        let _ = hub.attach(sink);
        hub.deliver(&msg("hello"), "s").unwrap();
        let Err(Error::Redacted { category, event_id }) =
            hub.deliver(&msg("the forbidden-words"), "s")
        else {
            unreachable!("flagged content was not reported redacted");
        };
        assert_eq!(category, "secret");
        let shown = crate::notice(&crate::Category::new("secret").unwrap(), &event_id);
        assert_eq!(*seen.lock().unwrap(), ["hello", shown.as_str()]);

        // Reworded, it is held back in its scope only, until that ends.
        assert!(matches!(
            hub.deliver(&msg("Forbidden Words!"), "s"),
            Err(Error::Redacted { .. })
        ));
        hub.deliver(&msg("Forbidden Words!"), "t").unwrap();
        hub.end_scope("s");
        hub.deliver(&msg("Forbidden Words!"), "s").unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 5);
        assert!(
            !seen.iter().any(|text| text.contains("forbidden-words")),
            "{seen:?}"
        );
    }

    #[test]
    fn a_failing_sink_fails_the_delivery() {
        let hub = LocalHub::new(OutputGate::disabled());
        let _ = hub.attach(Box::new(|_: &Cleared| {
            Err(Error::Backend(String::from("client went away")))
        }));
        assert!(
            matches!(hub.deliver(&msg("x"), "s"), Err(Error::Backend(r)) if r == "client went away")
        );
    }

    #[test]
    fn the_hub_debugs_its_shape_not_its_contents() {
        let hub = LocalHub::new(OutputGate::disabled());
        let _ = hub.inject(msg("private"));
        assert_eq!(format!("{hub:?}"), "LocalHub { queued: 1, client: false }");
        let (sink, _) = recorder();
        let _ = hub.attach(sink);
        assert_eq!(format!("{hub:?}"), "LocalHub { queued: 1, client: true }");
    }

    #[test]
    fn ingress_event_wire_forms_are_pinned() {
        for (event, json) in [
            (IngressEvent::Queued, r#"{"event":"queued"}"#),
            (IngressEvent::Refused, r#"{"event":"refused"}"#),
            (
                IngressEvent::Reply {
                    text: String::from("hi"),
                },
                r#"{"event":"reply","text":"hi"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&event).unwrap(), json);
            assert_eq!(serde_json::from_str::<IngressEvent>(json).unwrap(), event);
        }
    }

    /// The oldest message is taken only if it is wanted, by its words and
    /// the conversation it was sent in. One that isn't stays first, and
    /// what is behind it stays behind it.
    #[test]
    fn the_oldest_message_is_taken_only_if_it_is_wanted() {
        let hub = LocalHub::new(OutputGate::disabled());
        let said = |text: &str| Message {
            sender: SenderId(String::from("owner")),
            channel: ChannelId::local(),
            text: text.to_owned(),
        };
        assert_eq!(hub.take_if(0, |_, _| true), None, "nothing waits");
        let _ = hub.inject(said("first"));
        hub.new_conversation();
        let _ = hub.inject(said("second"));
        // The first is asked about, with its conversation, and left.
        let mut asked = Vec::new();
        assert_eq!(
            hub.take_if(0, |message, sent_in| {
                asked.push((message.text.clone(), sent_in));
                false
            }),
            None
        );
        assert_eq!(asked, [(String::from("first"), 0)]);
        assert_eq!(hub.queued(), 2);
        assert_eq!(
            hub.take_if(0, |message, sent_in| message.text == "second"
                && sent_in == 1),
            None,
            "the second isn't the oldest"
        );
        assert_eq!(
            hub.take_if(0, |_, sent_in| sent_in == 0)
                .map(|message| message.text),
            Some(String::from("first"))
        );
        assert_eq!(
            hub.take_if(0, |_, sent_in| sent_in == 1)
                .map(|message| message.text),
            Some(String::from("second"))
        );
        assert_eq!(hub.queued(), 0);
    }

    /// Hubs of the same broker's chats (WO-078): each has its own queue,
    /// conversation and client, and says when its oldest message was sent
    /// among all of theirs, whichever way messages were taken before.
    #[test]
    fn hubs_beside_each_other_share_the_order_and_nothing_else() {
        let main = LocalHub::new(OutputGate::disabled());
        let side = main.beside();
        assert!(side.is_beside(&main) && main.is_beside(&side) && main.is_beside(&main));
        assert!(!main.is_beside(&LocalHub::new(OutputGate::disabled())));
        assert_eq!((main.oldest(), side.oldest()), (None, None));
        for (hub, text) in [(&side, "a"), (&main, "b"), (&main, "c"), (&side, "d")] {
            assert_eq!(hub.inject(msg(text)), IngressEvent::Queued);
        }
        assert!(side.oldest() < main.oldest());
        assert_eq!(side.take().unwrap().text, "a");
        assert!(main.oldest() < side.oldest());
        assert_eq!(main.take_in_conversation().unwrap().0.text, "b");
        assert!(main.oldest() < side.oldest());
        assert_eq!(main.take_if(0, |_, _| true).unwrap().text, "c");
        assert_eq!(main.oldest(), None);
        assert_eq!(side.take().unwrap().text, "d");
        side.new_conversation();
        assert_eq!((main.conversation(), side.conversation()), (0, 1));
        let (sink, replies) = recorder();
        let _ = side.attach(sink);
        assert!(main.deliver(&msg("to main"), "s").is_err());
        side.deliver(&msg("beside"), "s").unwrap();
        assert_eq!(replies.lock().unwrap().len(), 1);
    }

    /// Their replies pass the one gate the first was made with.
    #[test]
    fn a_hub_beside_another_passes_the_same_gate() {
        let main = LocalHub::new(OutputGate::disabled());
        assert!(Arc::ptr_eq(&main.0.gate, &main.beside().0.gate));
    }

    /// As many messages wait as may, in all the chats together: past that
    /// each refuses, and one taken in any chat makes room in every.
    #[test]
    fn the_bound_on_waiting_messages_is_one_for_all_chats() {
        let main = LocalHub::new(OutputGate::disabled());
        let sides = [main.beside(), main.beside()];
        for n in 0..MAX_QUEUED_MESSAGES {
            let hub = sides.get(n % 3).unwrap_or(&main);
            assert_eq!(hub.inject(msg("x")), IngressEvent::Queued);
        }
        for hub in sides.iter().chain([&main]) {
            assert_eq!(hub.inject(msg("x")), IngressEvent::Refused);
        }
        let [one, two] = &sides;
        assert!(one.take().is_some());
        assert_eq!(two.inject(msg("x")), IngressEvent::Queued);
        assert_eq!(one.inject(msg("x")), IngressEvent::Refused);
        // What waited in a chat that's gone makes room too, once.
        let waited = two.queued();
        two.close();
        two.close();
        for _ in 0..waited {
            assert_eq!(main.inject(msg("x")), IngressEvent::Queued);
        }
        assert_eq!(main.inject(msg("x")), IngressEvent::Refused);
    }

    /// A chat that's gone queues nothing, holds nothing, says it answers
    /// nothing that waited, and shows no reply; the one beside it goes on.
    #[test]
    fn a_closed_hub_takes_and_shows_nothing() {
        let (hub, told) = watched();
        let answers = hub.answers();
        let (sink, replies) = recorder();
        let _ = hub.attach(sink);
        hub.set_fallback(Box::new(|_| Ok(())));
        let beside = hub.beside();
        let _ = hub.inject(msg("waits"));
        hub.tell_queued();
        assert_eq!(heard(&told), [Some(String::from("waits..."))]);
        hub.note(String::from("0001-a"), String::from("a file"));
        hub.hold_note(
            String::from("file-2"),
            String::from("0002-b"),
            String::from("one held"),
        );
        assert!(!hub.is_closed());
        hub.close();
        assert!(hub.is_closed() && !beside.is_closed());
        assert_eq!(heard(&told), [None]);
        assert_eq!((hub.queued(), hub.oldest()), (0, None));
        assert!(hub.take_notes().is_empty() && !hub.holds_notes());
        assert_eq!(hub.inject(msg("late")), IngressEvent::Refused);
        assert!(hub.deliver(&msg("reply"), "s").is_err());
        assert_eq!(replies.lock().unwrap().len(), 0);
        assert_eq!(beside.inject(msg("goes on")), IngressEvent::Queued);
        drop(answers);
    }
}
