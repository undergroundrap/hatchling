//! The owner's further messages, for the chat run in flight.
//!
//! The chat answers one message at a time, and what the owner sends
//! while a run is working waits in the local hub's queue. A run used to
//! see none of it: each waiting message became a run of its own, after
//! the answer to the last. A chat run can now ask, between its steps,
//! for what the owner has sent since ([`hatchling_core::ChatOp::More`]),
//! and take it into the task it is on.
//!
//! Only the chat's run in flight is given anything, and only messages
//! sent in the conversation its own message was sent in. The chat says
//! which run that is, by its cell ([`began`]): a scheduled run, a
//! subagent, and a chat run that has ended are given nothing. What is
//! given is taken off the queue, so no run is started for it, and is
//! remembered until the run ends ([`ended`]), when the chat keeps it as
//! part of what the owner said in that exchange.
//!
//! A reply carries at most [`CHAT_MORE_BYTES`] of messages as JSON writes
//! them, so it always fits a frame: a message that doesn't fit in what is
//! left waits for the next asking, and one too long for any reply waits
//! for a run of its own.

use std::sync::{Mutex, MutexGuard, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_core::CHAT_MORE_BYTES;

/// The most runs in flight remembered. The chat has one at a time, and
/// forgets it when it ends: past this, the oldest is dropped.
pub const MAX_FLIGHTS: usize = 8;

/// A chat run in flight.
struct Flight {
    /// The run's cell.
    cell: String,
    /// Where the owner's messages wait.
    hub: LocalHub,
    /// The conversation the run's own message was sent in.
    sent_in: u64,
    /// How often its chat had started afresh as it began: `None` when its
    /// message was sent before the last time, so that it's kept apart in a
    /// chat that shares (WO-082).
    afresh: Option<u64>,
    /// What the run was given, oldest first.
    given: Vec<String>,
    /// Those of them that were said in a call ([`crate::call::SENDER`]).
    spoken: Vec<String>,
}

/// The chat runs in flight, oldest first.
pub struct FollowUps {
    flights: Vec<Flight>,
    /// The most at once: [`MAX_FLIGHTS`], but for the one tests share.
    most: usize,
}

impl Default for FollowUps {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FollowUps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FollowUps")
            .field("flights", &self.flights.len())
            .finish_non_exhaustive()
    }
}

impl FollowUps {
    /// None in flight.
    #[must_use]
    pub const fn new() -> Self {
        Self::holding(MAX_FLIGHTS)
    }

    /// As [`FollowUps::new`], at most `most` in flight.
    const fn holding(most: usize) -> Self {
        Self {
            flights: Vec::new(),
            most,
        }
    }

    /// The chat started a run in `cell` for a message sent in the
    /// conversation `sent_in`, and the owner's messages wait in `hub`.
    pub fn began(&mut self, cell: &str, hub: &LocalHub, sent_in: u64) {
        self.flights.retain(|flight| flight.cell != cell);
        if self.flights.len() >= self.most {
            self.flights.remove(0);
        }
        self.flights.push(Flight {
            cell: cell.to_owned(),
            hub: hub.clone(),
            sent_in,
            afresh: (!hub.took_apart()).then(|| hub.afresh()),
            given: Vec::new(),
            spoken: Vec::new(),
        });
    }

    /// What the owner has sent since the message `cell`'s run was started
    /// for, oldest first, taken off the queue. Nothing for a cell that
    /// isn't a chat run in flight.
    pub fn more(&mut self, cell: &str) -> Vec<String> {
        self.more_held(cell)
            .map(|(more, _)| more)
            .unwrap_or_default()
    }

    /// [`FollowUps::more`], with the hub it was taken from, held in hand
    /// there until it's settled (#1193): none for a cell that isn't a chat
    /// run in flight. One kept apart in a chat that shares by now is given
    /// nothing, and what's sent waits for the next run (WO-082).
    pub fn more_held(&mut self, cell: &str) -> Option<(Vec<String>, LocalHub)> {
        let flight = self.flights.iter_mut().find(|flight| flight.cell == cell)?;
        let mut room = CHAT_MORE_BYTES;
        let mut now = Vec::new();
        loop {
            let mut size = 0;
            let fits = |message: &hatchling_channel::Message, sent_in: u64| {
                size = written(&message.text);
                sent_in == flight.sent_in && size <= room
            };
            let taken = flight
                .afresh
                .and_then(|since| flight.hub.take_if(since, fits));
            let Some(message) = taken else {
                break;
            };
            room -= size;
            if message.sender.0 == crate::call::SENDER {
                flight.spoken.push(message.text.clone());
            }
            now.push(message.text);
        }
        flight.given.extend(now.iter().cloned());
        Some((now, flight.hub.clone()))
    }

    /// Where `cell`'s run was sent its message, and the hub that waits in:
    /// `None` when it isn't a chat run in flight.
    #[must_use]
    pub fn sent_in(&self, cell: &str) -> Option<(LocalHub, u64)> {
        self.flights
            .iter()
            .find(|flight| flight.cell == cell)
            .map(|flight| (flight.hub.clone(), flight.sent_in))
    }

    /// Whether the message `cell`'s run answers is the last the owner sent, as
    /// far as is known: the run was given none since, and none waits. No for a
    /// cell that isn't a chat run in flight.
    #[must_use]
    pub fn is_last(&self, cell: &str) -> bool {
        self.flights
            .iter()
            .find(|flight| flight.cell == cell)
            .is_some_and(|flight| flight.given.is_empty() && flight.hub.queued() == 0)
    }

    /// Whether `text`, which `cell`'s run was given since its own message, was
    /// said in a call.
    #[must_use]
    pub fn was_spoken(&self, cell: &str, text: &str) -> bool {
        let mut flights = self.flights.iter();
        flights
            .find(|flight| flight.cell == cell)
            .is_some_and(|flight| flight.spoken.iter().any(|spoken| spoken == text))
    }

    /// Whether anything `cell`'s run was given since its own message was said
    /// in a call.
    #[must_use]
    pub fn took_spoken(&self, cell: &str) -> bool {
        let mut flights = self.flights.iter();
        flights.any(|flight| flight.cell == cell && !flight.spoken.is_empty())
    }

    /// Whether `cell`'s run is the chat's in flight, and its own message
    /// was sent in the conversation open now: `None` when it isn't a chat
    /// run in flight.
    #[must_use]
    pub fn open_for(&self, cell: &str) -> Option<bool> {
        self.flights
            .iter()
            .find(|flight| flight.cell == cell)
            .map(|flight| flight.sent_in == flight.hub.conversation())
    }

    /// The cells of the runs in flight for the chat whose messages wait in
    /// `hub`.
    fn cells_of(&self, hub: &LocalHub) -> Vec<String> {
        self.flights
            .iter()
            .filter(|flight| flight.hub.is(hub))
            .map(|flight| flight.cell.clone())
            .collect()
    }

    /// `cell`'s run ended: everything it was given, oldest first. It is
    /// given nothing more.
    pub fn ended(&mut self, cell: &str) -> Vec<String> {
        let Some(at) = self.flights.iter().position(|flight| flight.cell == cell) else {
            return Vec::new();
        };
        self.flights.remove(at).given
    }
}

/// The bytes JSON writes `text` in, quotes and escapes and all.
fn written(text: &str) -> usize {
    serde_json::to_string(text).map_or(usize::MAX, |json| json.len())
}

/// The broker's own.
static SHARED: Mutex<FollowUps> = Mutex::new(FollowUps::holding(SHARED_FLIGHTS));

/// The most the broker's own holds. Tests run in one process start more
/// chats at once than a broker does, and one mustn't let go of another's.
const SHARED_FLIGHTS: usize = if cfg!(test) { 4096 } else { MAX_FLIGHTS };

fn shared() -> MutexGuard<'static, FollowUps> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`FollowUps::began`], of the broker's own.
pub fn began(cell: &str, hub: &LocalHub, sent_in: u64) {
    shared().began(cell, hub, sent_in);
}

/// [`FollowUps::more`], of the broker's own.
#[must_use]
pub fn more(cell: &str) -> Vec<String> {
    shared().more(cell)
}

/// [`FollowUps::more_held`], of the broker's own: what's given, and the
/// hub it waits in until it's settled.
#[must_use]
pub fn more_held(cell: &str) -> (Vec<String>, Option<LocalHub>) {
    shared()
        .more_held(cell)
        .map_or_else(|| (Vec::new(), None), |(more, hub)| (more, Some(hub)))
}

/// [`FollowUps::sent_in`], of the broker's own.
#[must_use]
pub fn sent_in(cell: &str) -> Option<(LocalHub, u64)> {
    shared().sent_in(cell)
}

/// [`FollowUps::is_last`], of the broker's own.
#[must_use]
pub fn is_last(cell: &str) -> bool {
    shared().is_last(cell)
}

/// [`FollowUps::was_spoken`], of the broker's own.
#[must_use]
pub fn was_spoken(cell: &str, text: &str) -> bool {
    shared().was_spoken(cell, text)
}

/// [`FollowUps::took_spoken`], of the broker's own.
#[must_use]
pub fn took_spoken(cell: &str) -> bool {
    shared().took_spoken(cell)
}

/// [`FollowUps::open_for`], of the broker's own.
#[must_use]
pub fn open_for(cell: &str) -> Option<bool> {
    shared().open_for(cell)
}

/// Stops the chat's runs in flight, the chat whose messages wait in `hub`:
/// each one's whole tree, there and then (WO-051). The cells stopped: none
/// when none was running.
#[must_use]
pub fn stop(hub: &LocalHub) -> Vec<String> {
    let mut cells = shared().cells_of(hub);
    cells.retain(|cell| crate::run_launcher::stop_chat_run(cell));
    cells
}

/// Whether a run is in flight for the chat whose messages wait in `hub`.
#[must_use]
pub fn in_flight(hub: &LocalHub) -> bool {
    !shared().cells_of(hub).is_empty()
}

/// Whether a run is in flight for the chat whose messages wait in `hub`, or
/// for another of the same owner's (WO-078): background work waits while one
/// is (WO-054).
#[must_use]
pub fn in_flight_for(hub: &LocalHub) -> bool {
    shared()
        .flights
        .iter()
        .any(|flight| flight.hub.is_beside(hub))
}

/// [`FollowUps::ended`], of the broker's own.
#[must_use]
pub fn ended(cell: &str) -> Vec<String> {
    shared().ended(cell)
}

#[cfg(test)]
mod tests {
    use hatchling_channel::{ChannelId, Message, OutputGate, SenderId};

    use super::*;

    fn hub() -> LocalHub {
        LocalHub::new(OutputGate::disabled())
    }

    fn send(hub: &LocalHub, text: &str) {
        let message = Message {
            sender: SenderId(String::from("owner")),
            channel: ChannelId::local(),
            text: text.to_owned(),
        };
        assert_eq!(
            hub.inject(message),
            hatchling_channel::IngressEvent::Queued,
            "{text}"
        );
    }

    /// A message a run took that was said in a call is known as one, of that
    /// run, while it works.
    #[test]
    fn a_message_said_in_a_call_is_known_as_one() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, hub.conversation());
        send(&hub, "typed");
        let _ = hub.inject(Message {
            sender: SenderId(String::from(crate::call::SENDER)),
            channel: ChannelId::local(),
            text: String::from("heard"),
        });
        assert_eq!(flights.more("cell-a"), ["typed", "heard"]);
        assert!(flights.was_spoken("cell-a", "heard"));
        assert!(!flights.was_spoken("cell-a", "typed"));
        assert!(!flights.was_spoken("cell-b", "heard"));
        let _ = flights.ended("cell-a");
        assert!(!flights.was_spoken("cell-a", "heard"));
    }

    /// The broker's own tells a message typed from one said in a call: a
    /// typed one is never taken for a spoken one.
    #[test]
    fn the_brokers_own_tells_typed_from_spoken() {
        let hub = hub();
        let cell = "follow-ups-typed-or-spoken";
        began(cell, &hub, hub.conversation());
        send(&hub, "typed");
        assert_eq!(more(cell), ["typed"]);
        assert!(!was_spoken(cell, "typed"));
        assert!(!took_spoken(cell));
        let _ = hub.inject(Message {
            sender: SenderId(String::from(crate::call::SENDER)),
            channel: ChannelId::local(),
            text: String::from("heard"),
        });
        assert_eq!(more(cell), ["heard"]);
        assert!(was_spoken(cell, "heard"));
        assert!(took_spoken(cell));
        assert!(!was_spoken(cell, "typed"));
        let _ = ended(cell);
        assert!(!was_spoken(cell, "heard"));
        assert!(!took_spoken(cell));
    }

    /// What the owner wrote is in no debug form, so in no log: how many runs
    /// are in flight is.
    #[test]
    fn a_debug_form_says_how_many_and_never_the_words() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, hub.conversation());
        send(&hub, "quillmere");
        assert_eq!(flights.more("cell-a").len(), 1);
        let shown = format!("{flights:?}");
        assert!(!shown.contains("quillmere"));
        assert!(
            shown == "FollowUps { flights: 1, .. }",
            "a debug form doesn't say how many there are"
        );
    }

    /// A run in flight is in the open conversation until the owner starts
    /// a new one; a run that isn't in flight, or ended, is no chat run.
    #[test]
    fn a_run_is_in_the_open_conversation_until_a_new_one_starts() {
        let hub = hub();
        let mut flights = FollowUps::new();
        assert_eq!(flights.open_for("cell-a"), None);
        flights.began("cell-a", &hub, hub.conversation());
        assert_eq!(flights.open_for("cell-a"), Some(true));
        assert_eq!(flights.open_for("cell-b"), None);
        hub.new_conversation();
        assert_eq!(flights.open_for("cell-a"), Some(false));
        flights.began("cell-b", &hub, hub.conversation());
        assert_eq!(flights.open_for("cell-b"), Some(true));
        let _ = flights.ended("cell-a");
        assert_eq!(flights.open_for("cell-a"), None);
    }

    /// The broker's own says whether a run is in flight for a chat: one
    /// began on its hub, until it ends, and never another hub's.
    #[test]
    fn the_brokers_own_says_whether_a_chat_has_a_run_in_flight() {
        let (mine, theirs) = (hub(), hub());
        assert!(!in_flight_for(&mine));
        began("cell-in-flight-for-mine", &mine, mine.conversation());
        assert!(in_flight_for(&mine));
        assert!(!in_flight_for(&theirs));
        let _ = ended("cell-in-flight-for-mine");
        assert!(!in_flight_for(&mine));
    }

    /// A chat's runs in flight are its own: another hub's, or one ended,
    /// aren't among them (WO-051).
    #[test]
    fn a_chats_runs_in_flight_are_its_own() {
        let (hub, other) = (hub(), hub());
        assert!(hub.is(&hub.clone()) && !hub.is(&other));
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, 0);
        flights.began("cell-b", &other, 0);
        flights.began("cell-c", &hub, 0);
        assert_eq!(flights.cells_of(&hub), ["cell-a", "cell-c"]);
        let _ = flights.ended("cell-a");
        assert_eq!(flights.cells_of(&hub), ["cell-c"]);
        assert_eq!(flights.cells_of(&other), ["cell-b"]);
    }

    /// A run kept apart in a chat that shares by now takes no further message
    /// (WO-082): one that was at work as the chat started afresh, and one for a
    /// message sent before that. They wait for the next run, which may.
    #[test]
    fn a_run_kept_apart_in_a_chat_that_shares_takes_no_more() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, 0);
        send(&hub, "before");
        assert_eq!(flights.more("cell-a"), ["before"], "the chat is separate");
        let _went = hub.start_afresh();
        send(&hub, "since");
        assert!(flights.more("cell-a").is_empty(), "given to a run apart");
        let _ = flights.ended("cell-a");
        // Its message was sent before, and waited.
        let _went = hub.start_afresh();
        assert!(hub.take_in_conversation().is_some() && hub.took_apart());
        flights.began("cell-b", &hub, 0);
        send(&hub, "later");
        assert!(flights.more("cell-b").is_empty(), "given to one for before");
        assert_eq!(hub.waiting(), ["before", "since", "later"]);
        let _ = flights.ended("cell-b");
        assert!(hub.take_in_conversation().is_some() && !hub.took_apart());
        flights.began("cell-c", &hub, 0);
        send(&hub, "last");
        assert_eq!(flights.more("cell-c"), ["last"]);
    }

    /// A run in flight is given what the owner sent, oldest first and
    /// once, and it is off the queue; when the run ends, all it was given
    /// is handed over, and it is given no more.
    #[test]
    fn a_run_in_flight_is_given_what_the_owner_sent_since() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, 0);
        assert!(flights.more("cell-a").is_empty(), "nothing was sent");
        send(&hub, "and make it blue");
        send(&hub, "with a border");
        assert_eq!(
            flights.more("cell-a"),
            ["and make it blue", "with a border"]
        );
        assert_eq!(hub.queued(), 0, "what was given is off the queue");
        assert!(flights.more("cell-a").is_empty(), "given once");
        send(&hub, "thanks");
        assert_eq!(flights.more("cell-a"), ["thanks"]);
        assert_eq!(
            flights.ended("cell-a"),
            ["and make it blue", "with a border", "thanks"]
        );
        send(&hub, "one more thing");
        assert!(flights.more("cell-a").is_empty(), "the run has ended");
        assert_eq!(hub.queued(), 1, "it waits for a run of its own");
        assert!(flights.ended("cell-a").is_empty(), "handed over once");
    }

    /// What a run is given waits, in the hub it came with, until the
    /// session that noted it settles it (#1193): only the chat run's own
    /// cell is given any.
    #[test]
    fn what_a_run_is_given_waits_until_its_settled() {
        let hub = hub();
        began("cell-settle", &hub, 0);
        send(&hub, "one");
        send(&hub, "two");
        let (none, other) = more_held("cell-settle-other");
        assert!(none.is_empty() && other.is_none());
        let (given, held) = more_held("cell-settle");
        assert_eq!(given, ["one", "two"]);
        assert_eq!(hub.waiting(), ["one", "two"], "given, not yet noted");
        // Its run ended meanwhile: what it was given still settles where
        // it waited.
        let _ = ended("cell-settle");
        let held = held.unwrap();
        assert!(held.is(&hub));
        held.settle(&given);
        assert!(hub.waiting().is_empty());
    }

    /// Only the run the chat named is given anything: another cell gets
    /// nothing, and the message stays for the run it is for.
    #[test]
    fn another_cell_is_given_nothing() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, 0);
        send(&hub, "for the chat's run");
        assert!(flights.more("cell-b").is_empty());
        assert!(flights.more("").is_empty());
        assert_eq!(hub.queued(), 1);
        assert!(flights.ended("cell-b").is_empty());
        assert_eq!(flights.more("cell-a"), ["for the chat's run"]);
    }

    /// A message sent in another conversation isn't the run's: it stays
    /// first in the queue, and what is behind it stays too.
    #[test]
    fn a_message_of_another_conversation_is_left_where_it_is() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, 0);
        send(&hub, "in the run's conversation");
        hub.new_conversation();
        send(&hub, "in a new conversation");
        assert_eq!(flights.more("cell-a"), ["in the run's conversation"]);
        assert!(flights.more("cell-a").is_empty());
        assert_eq!(hub.queued(), 1);
        // A run started in the new conversation is given it.
        flights.began("cell-b", &hub, 1);
        assert_eq!(flights.more("cell-b"), ["in a new conversation"]);
    }

    /// A reply's messages fit a frame as JSON writes them: one that
    /// doesn't fit in what is left waits for the next asking, and one too
    /// long for any reply is never given.
    #[test]
    fn what_is_given_at_once_fits_a_frame() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-a", &hub, 0);
        // Each is 16000 bytes, and 16002 as JSON writes it.
        let long = |letter: &str| letter.repeat(16_000);
        for letter in ["a", "b", "c", "d"] {
            send(&hub, &long(letter));
        }
        let first = flights.more("cell-a");
        assert_eq!(first, [long("a"), long("b"), long("c")]);
        let reply = hatchling_core::SessionResponse::Chat(hatchling_core::ChatResult::More {
            messages: first,
        });
        let frame = serde_json::to_vec(&reply).unwrap();
        assert!(
            frame.len() <= hatchling_core::framing::MAX_FRAME_BYTES,
            "{}",
            frame.len()
        );
        assert_eq!(flights.more("cell-a"), [long("d")], "the next asking");

        // A message is measured as JSON writes it.
        assert_eq!(written("ab"), 4);
        assert_eq!(written("a\nb"), 6, "an escape is counted as written");
        // Sixteen thousand line ends are 32002 bytes as JSON: two don't
        // fit one reply, and each fits its own.
        let lines = "\n".repeat(16_000);
        send(&hub, &lines);
        send(&hub, &lines);
        assert_eq!(flights.more("cell-a"), [lines.as_str()]);
        assert_eq!(flights.more("cell-a"), [lines.as_str()]);
    }

    /// A run begun again starts with nothing given; and past the bound
    /// the oldest run in flight is forgotten.
    #[test]
    fn the_runs_in_flight_are_bounded() {
        let hub = hub();
        let mut flights = FollowUps::new();
        flights.began("cell-0", &hub, 0);
        send(&hub, "first");
        assert_eq!(flights.more("cell-0"), ["first"]);
        flights.began("cell-0", &hub, 0);
        assert!(
            flights.ended("cell-0").is_empty(),
            "begun again, given none"
        );

        flights.began("cell-0", &hub, 0);
        for n in 1..=MAX_FLIGHTS {
            flights.began(&format!("cell-{n}"), &hub, 0);
        }
        send(&hub, "second");
        assert!(flights.more("cell-0").is_empty(), "the oldest was dropped");
        assert_eq!(flights.more("cell-1"), ["second"], "the next oldest wasn't");
        assert_eq!(format!("{flights:?}"), "FollowUps { flights: 8, .. }");
    }

    /// The broker's own is one for the process: a cell of its own in each
    /// test keeps them apart.
    #[test]
    fn the_brokers_own_is_asked_by_cell() {
        let hub = hub();
        began("follow-ups-own-cell", &hub, 0);
        send(&hub, "to the broker's own");
        assert!(more("follow-ups-other-cell").is_empty());
        assert_eq!(more("follow-ups-own-cell"), ["to the broker's own"]);
        assert_eq!(ended("follow-ups-own-cell"), ["to the broker's own"]);
        assert!(ended("follow-ups-own-cell").is_empty());
    }
}
