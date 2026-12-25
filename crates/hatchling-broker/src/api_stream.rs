//! The local API's event stream: what `Subscribe` replays and
//! then follows.
//!
//! A [`Bus`] holds the retained events, numbered in arrival order. Two
//! things feed it: the activity log ([`Follower`]), whose every line is
//! one activity event (a subagent's lifecycle, or an API call's audit
//! record), and the agent's replies on the local channel, pushed as chat
//! messages when they arrive.
//!
//! Sequence numbers start from the broker's start time, in microseconds,
//! so a number from a later broker is always larger than any from an
//! earlier one: a client resuming across a restart misses nothing, and
//! at worst sees the retained activity again (each activity event carries
//! its own `event_id`, which is how a client tells a repeat).

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hatchling_channel::LocalHub;
use hatchling_core::subagent::ActivityEvent;
use hatchling_core::ui::{UiEvent, UiEventBody, activity_state};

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

/// How often the follower looks for new activity.
pub const FOLLOW_POLL: Duration = Duration::from_millis(250);

/// The retained events and the next number to give.
#[derive(Debug)]
struct Retained {
    next: u64,
    /// Each event, and what it's worth to an app that opens later.
    events: VecDeque<(Kind, UiEvent)>,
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
}

/// What an event stands for until a client was sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum For {
    /// A message held under this number (#1354).
    Message(u64),
    /// That the owner has yet to be told of the memory listed as this
    /// (WO-081).
    Memory(String),
}

/// What's told the id of a memory, once a client was sent the event that says
/// it was kept.
struct Told(Box<dyn Fn(&str) + Send + Sync>);

impl std::fmt::Debug for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Told")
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
    /// What the agent is doing.
    Agent,
    /// That there's a browser: the first event held of it. An app passes
    /// over whatever else it's told of a browser it doesn't know.
    Browser(String),
    /// How a browser is, once it has been told again.
    BrowserState(String),
    /// A browser's page.
    BrowserPage(String),
}

impl Retained {
    /// Holds `event` as the newest.
    fn hold(&mut self, event: UiEvent) {
        let now = if matches!(event.body, UiEventBody::AgentStatus { .. }) {
            Some(Now::Agent)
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
        self.events.push_back((kind, event));
    }

    /// The event numbered `seq` is old from now on.
    fn pass(&mut self, seq: u64) {
        let at = self.events.partition_point(|(_, event)| event.seq < seq);
        if let Some((kind, _)) = self.events.get_mut(at) {
            *kind = Kind::Passing;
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
        let Some((kind, gone)) = self.events.remove(at) else {
            return;
        };
        self.held.remove(&gone.seq);
        self.now.retain(|_, seq| *seq != gone.seq);
        self.count(kind, usize::saturating_sub);
    }

    /// Drops one event to stay within the bound: the oldest that has passed,
    /// or the oldest activity, while there's more of it than its least, or
    /// else the oldest of all. One that stands for a held message goes only
    /// when there's nothing else.
    fn drop_one(&mut self) {
        let first = if self.passing > PASSING_LEAST {
            Some(Kind::Passing)
        } else if self.activity > ACTIVITY_LEAST {
            Some(Kind::Activity)
        } else {
            None
        };
        let oldest = self.events.iter().position(|(kind, event)| {
            !self.held.contains_key(&event.seq) && first.is_none_or(|first| *kind == first)
        });
        self.let_go(oldest.unwrap_or(0));
    }
}

/// The API's event stream.
#[derive(Debug)]
pub struct Bus {
    state: Mutex<Retained>,
    arrived: Condvar,
    /// What's told that a held message was sent to a client.
    hub: OnceLock<LocalHub>,
    /// What's told that the owner was told of a memory.
    told: OnceLock<Told>,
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
            }),
            arrived: Condvar::new(),
            hub: OnceLock::new(),
            told: OnceLock::new(),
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

    /// Tells `hub` each held message a client is sent from now on.
    pub fn tells(&self, hub: &LocalHub) {
        let _ = self.hub.set(hub.clone());
    }

    /// Has `told` be given the id of each memory a client is told of from now
    /// on, of those put here by [`Self::push_untold`].
    pub fn tells_of_memories(&self, told: Box<dyn Fn(&str) + Send + Sync>) {
        let _ = self.told.set(Told(told));
    }

    /// The event numbered `seq` was sent to a client: if it stands for a
    /// held message, or a memory the owner has yet to be told of, that has
    /// reached one.
    pub fn sent(&self, seq: u64) {
        let held = self.state().held.remove(&seq);
        match held {
            Some(For::Message(number)) => {
                if let Some(hub) = self.hub.get() {
                    hub.reached(number);
                }
            }
            Some(For::Memory(id)) => {
                if let Some(Told(told)) = self.told.get() {
                    told(&id);
                }
            }
            None => {}
        }
    }

    /// Whether an event here stands for the message held as `number`, and no
    /// client was sent it yet.
    #[must_use]
    pub fn holds(&self, number: u64) -> bool {
        self.state()
            .held
            .values()
            .any(|held| *held == For::Message(number))
    }

    /// [`Self::push`], the event standing for the message held as `held`, if
    /// it does. One no client was sent yet isn't pushed out by newer events:
    /// one that stands for none goes instead.
    pub fn push_kept(&self, ts: String, body: UiEventBody, held: Option<u64>) -> u64 {
        self.push_for(ts, body, held.map(For::Message))
    }

    /// [`Self::push`], the event telling the owner of the memory listed as
    /// `id`, of which they've yet to be told: held as a message is, and once a
    /// client was sent it, [`Self::tells_of_memories`]'s is given `id`.
    pub fn push_untold(&self, ts: String, body: UiEventBody, id: String) -> u64 {
        self.push_for(ts, body, Some(For::Memory(id)))
    }

    /// [`Self::push`], the event standing for `held` until a client was sent
    /// it.
    fn push_for(&self, ts: String, body: UiEventBody, held: Option<For>) -> u64 {
        let mut state = self.state();
        if is_estimate(&body)
            && state
                .events
                .back()
                .is_some_and(|(_, last)| is_estimate(&last.body))
        {
            let last = state.events.len().saturating_sub(1);
            state.let_go(last);
        }
        let seq = state.next;
        state.next = seq.saturating_add(1);
        state.hold(UiEvent { seq, ts, body });
        if let Some(held) = held {
            state.held.insert(seq, held);
        }
        if state.events.len() > MAX_RETAINED {
            state.drop_one();
        }
        drop(state);
        self.arrived.notify_all();
        seq
    }

    /// Adds `event` as activity, with its feed state.
    pub fn push_activity(&self, event: ActivityEvent) -> u64 {
        let state = activity_state(&event.kind);
        self.push(event.ts.clone(), UiEventBody::Activity { event, state })
    }

    /// The retained events numbered after `seq` (all of them for `None`).
    #[must_use]
    pub fn after(&self, seq: Option<u64>) -> Vec<UiEvent> {
        self.state()
            .events
            .iter()
            .map(|(_, event)| event)
            .filter(|event| seq.is_none_or(|seq| event.seq > seq))
            .cloned()
            .collect()
    }

    /// The number of the newest event retained that `sent` says a client
    /// is sent: what a client that has it, or a later one, waits no
    /// longer for. None when there is none.
    #[must_use]
    pub fn newest(&self, sent: impl Fn(&UiEvent) -> bool) -> Option<u64> {
        self.state()
            .events
            .iter()
            .rev()
            .find(|(_, event)| sent(event))
            .map(|(_, event)| event.seq)
    }

    /// The events after `seq`, waiting up to `wait` for one to arrive
    /// when there are none yet.
    #[must_use]
    pub fn wait_after(&self, seq: Option<u64>, wait: Duration) -> Vec<UiEvent> {
        // Waits while nothing is held after the mark.
        let waiting = |state: &mut Retained| match seq {
            Some(seq) => state.events.back().is_none_or(|(_, last)| last.seq <= seq),
            None => state.events.is_empty(),
        };
        drop(self.arrived.wait_timeout_while(self.state(), wait, waiting));
        self.after(seq)
    }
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
                    tracing::warn!(%error, log = %self.log.display(), "activity log line is not an activity event: skipped");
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
        BrowserState, ChatAuthor, ChatMessage, ScheduleNotice,
    };

    use super::*;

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
            .filter(|(kind, _)| *kind == of)
            .count()
    }

    const fn step(tokens: Option<u64>, estimated: bool) -> UiEventBody {
        UiEventBody::AgentStep {
            tool: None,
            tokens,
            loading: None,
            busy: false,
            estimated,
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
            state: hatchling_core::ui::AgentState::Working,
            detail: String::new(),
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
}
