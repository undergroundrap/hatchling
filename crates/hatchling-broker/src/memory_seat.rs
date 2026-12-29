//! The memory loop's runs (WO-058 slice 1b-ii): the background clock starts
//! its seat in a cell an hour after the owner's last chat, and each run's
//! claims are judged and counted.
//!
//! - **What it reads.** Every memory the agent recalls, and of the
//!   conversation kept, what its model's server may be given
//!   ([`crate::memory_loop::snapshot`], [`crate::background_reads`]).
//! - **A night in two parts** (#1458). Of those, a run reads only the clean
//!   exchanges while there are any: those of conversations that had read
//!   nothing from outside, each by its own mark. What's kept of one is judged
//!   by those marks, not by the conversation open now. The marked ones are
//!   passed over, and read by a run right after
//!   ([`background::Run::more`]): it's given the owner's own typed messages
//!   alone, and all it finds waits for the owner, or isn't done: what it
//!   would keep or correct waits, and what it would merge or ask about is
//!   left to the next clean run.
//! - **Its cell.** A scheduled run's, with no grants and no follow-up, its
//!   packet in its cell config: the memory kind's prompt, the loop's
//!   assignment and its records. The cell runs `seat memory`.
//! - **What it said.** Its cell prints how its step ended. A finished output
//!   is checked again here, then judged by the loop's rule.
//! - **What it does** ([`crate::memory_apply`]): the judged claims are
//!   applied, each target rechecked first, and the loop keeps the last
//!   exchange it read and its run's counts. The broker's log says the
//!   counts, never text.
//! - **What it made of each message** (WO-081, [`crate::memory_answered`]) is
//!   worked out here of its output and what it was given. A lasting wish it
//!   found is held to what the broker knows as it's judged: the owner's
//!   messages as they're kept, and the guidance there is ([`Wishes`]).
//! - **One that came to nothing is noted** (#1539), with when and why, for the
//!   owner's Memory page: also one that couldn't start
//!   ([`crate::memory_nothing`]).

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use hatchling_core::conversation::ChatExchange;
use hatchling_core::memory_answers::Account;
use hatchling_core::seat::{Broke, Ended, Handle, Origin, Packet, PacketRecord, Snapshot};
use hatchling_core::ui::LoopNothing;
use hatchling_scheduler::background::{self, Cadence, Loop, Outcome};
use hatchling_vault::OpensStores;
use sha2::{Digest as _, Sha256};

use crate::held_check::HeldHit;
use crate::memory_answered::{Made, Sent, SentIn, Unheard};
use crate::memory_apply::{Applied, LoopState, Unread};
use crate::memory_loop::{Before, Facts, Given, Judged, LOOP, QUIET_SECS, Reading, Tally, judge};
use crate::memory_wish::{Found, Wishes};
use crate::run_launcher::CellRun;
use crate::{CellLauncher, Config};

/// The conversation's name in a message's handle: the owner has one chat,
/// and its exchanges are numbered across it.
pub const CHAT: &str = "chat";

/// The memory loop, as the clock runs it: an hour after the owner's last
/// chat, and only when there's been one since it last started.
#[must_use]
pub const fn memory_loop() -> Loop {
    Loop {
        name: LOOP,
        cadence: Cadence::AfterActivity {
            quiet_secs: QUIET_SECS,
        },
        needs_activity: true,
    }
}

/// The packet a memory seat is handed for `snapshot`: the memory kind's
/// prompt, the loop's assignment, and the records.
#[must_use]
pub fn packet(snapshot: &Snapshot) -> Packet {
    Packet {
        prompt: hatchling_prompt::system_prompt_for(hatchling_prompt::PromptKind::Memory),
        assignment: hatchling_core::memory_loop::assignment(),
        records: snapshot
            .records()
            .map(|record| PacketRecord {
                handle: record.handle.to_string(),
                fingerprint: record.fingerprint.clone(),
                origin: record.origin,
                text: record.text.clone(),
            })
            .collect(),
    }
}

/// Why a run came to nothing: what its cell said, never its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NothingCame {
    /// Its cell didn't say how its step ended.
    Unsaid,
    /// The broker refused its output, breaking these rules (#845).
    Refused(Broke),
    /// Its own check refused its output twice, the second time breaking
    /// these rules, as its reasons name them.
    RefusedTwice(Broke),
    /// It never handed anything back.
    Unfinished,
    /// The owner deleted what they said in one of the exchanges it was
    /// given, while it read them (WO-081): the rest is read again, without.
    Deleted,
    /// Whether they did can't be told: the store can't be read. A failure,
    /// as any is: one that lasts would have it read, and paid for, again at
    /// once each time.
    Untold,
    /// Whether what it found holds a secret can't be told: the keeper gave no
    /// answer. Nothing of it is used, and the same is read again.
    Unchecked,
    /// Its model's provider refused Hatchling's key, as the broker saw it
    /// (#1444).
    KeyRefused,
    /// Its model's calls are used up for now, as the broker saw it (#1444).
    CallsUsedUp {
        /// Until when, in Unix seconds.
        until: i64,
    },
}

impl NothingCame {
    /// Whether the window it read made it so (#799): its output, refused
    /// for what it was given. Never when it handed nothing back, or said
    /// nothing the broker reads: a model that's down, or a cell that
    /// failed, isn't the window's doing.
    #[must_use]
    pub const fn the_windows(self) -> bool {
        matches!(self, Self::Refused(_) | Self::RefusedTwice(_))
    }

    /// Why its run came to nothing, once the broker's own sight of its model
    /// calls is counted in: `key_refused` when the last was turned away for
    /// the key, `used_up` until when when it was as they're used up. A step
    /// whose output was judged came to that, all the same.
    #[must_use]
    pub const fn seen(self, key_refused: bool, used_up: Option<i64>) -> Self {
        if !matches!(self, Self::Unsaid | Self::Unfinished) {
            self
        } else if key_refused {
            Self::KeyRefused
        } else if let Some(until) = used_up {
            Self::CallsUsedUp { until }
        } else {
            self
        }
    }

    /// How the clock takes it. A run whose words the owner deleted is as if
    /// it hadn't started: it runs again at once with what's left. One whose
    /// model's provider turned it away is no try, and runs again once that's
    /// over. Any other failed, and waits for its time.
    const fn outcome(self) -> Outcome {
        match self {
            Self::Deleted => Outcome::Stopped,
            Self::KeyRefused => Outcome::KeyRefused,
            Self::CallsUsedUp { until } => Outcome::CallsUsedUp { until },
            Self::Untold
            | Self::Unchecked
            | Self::Unsaid
            | Self::Refused(_)
            | Self::RefusedTwice(_)
            | Self::Unfinished => Outcome::Failed,
        }
    }

    /// What's kept of it for the owner's Memory page (#1539), and whether it
    /// counts as a night that came to nothing: none of a run whose words they
    /// deleted, as that runs again at once. What its model's provider turned
    /// away doesn't count, being told of as such, but on its `last_try`, which
    /// holds nothing and is told of nowhere else (#1444).
    const fn noted(self, last_try: bool) -> Option<(LoopNothing, bool)> {
        Some(match self {
            Self::Deleted => return None,
            Self::Unsaid => (LoopNothing::Stopped, true),
            Self::Refused(_) | Self::RefusedTwice(_) => (LoopNothing::Refused, true),
            Self::Unfinished => (LoopNothing::Unfinished, true),
            Self::Untold => (LoopNothing::Unreadable, true),
            Self::Unchecked => (LoopNothing::Unchecked, true),
            Self::KeyRefused => (LoopNothing::KeyRefused, false),
            Self::CallsUsedUp { .. } => (LoopNothing::CallsUsedUp, last_try),
        })
    }
}

impl std::fmt::Display for NothingCame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsaid => f.write_str("its cell didn't say how its step ended"),
            Self::Refused(broke) => {
                write!(f, "the broker refused its output: it broke {broke}")
            }
            Self::RefusedTwice(broke) => {
                write!(f, "its output was refused twice: it broke {broke}")
            }
            Self::Unfinished => f.write_str("it never handed anything back"),
            Self::Deleted => f.write_str("the owner deleted some of what it was given"),
            Self::Untold => {
                f.write_str("whether the owner deleted any of what it was given can't be read")
            }
            Self::Unchecked => {
                f.write_str("what it found couldn't be checked for the secrets Hatchling keeps")
            }
            Self::KeyRefused => f.write_str("the model's provider refused Hatchling's key"),
            Self::CallsUsedUp { .. } => f.write_str("the model's calls are used up for now"),
        }
    }
}

/// What a run came to, before any of it is applied.
#[derive(Debug, Default)]
pub struct Came {
    /// Its claims and the lasting wishes it found, as judged.
    pub judged: Vec<Judged>,
    /// Whether it took its repair.
    pub repaired: bool,
    /// What it said of each message it was given.
    pub account: Account,
    /// The owner's kept messages of what it was given.
    pub sent: Sent,
}

/// What a seat's cell `said` it did, judged against the `snapshot` it was
/// given, or why there's nothing. The reasons never carry its text.
///
/// # Errors
///
/// Why nothing came of it: its cell said something else, its output was
/// refused here, refused twice there, or never came.
pub fn judged(said: &str, snapshot: &Snapshot, facts: &Facts<'_>) -> Result<Came, NothingCame> {
    let ended: Ended = serde_json::from_str(said.trim()).map_err(|_| NothingCame::Unsaid)?;
    match ended {
        Ended::Finished { output, repaired } => {
            let checked = hatchling_core::memory_loop::check(&output, snapshot)
                .map_err(|refused| NothingCame::Refused(Broke::of(&refused.0)))?;
            // A fault in what it answered costs none of its claims.
            let account = hatchling_core::memory_answers::account(&output, snapshot);
            let found: Vec<Found> = account
                .messages
                .iter()
                .flat_map(|answered| {
                    answered.wishes.iter().map(|words| Found {
                        message: answered.message.clone(),
                        words: words.clone(),
                        replaces: answered.replaces.clone(),
                    })
                })
                .collect();
            Ok(Came {
                judged: judge(checked, &found, snapshot, facts),
                repaired,
                account,
                sent: None,
            })
        }
        // The cell's reasons are read for the rules they name, and only
        // ones the broker knows are said: never their text.
        Ended::Failed { reasons } => Err(NothingCame::RefusedTwice(Broke::of(&reasons))),
        Ended::Unfinished => Err(NothingCame::Unfinished),
    }
}

/// The bytes of what a seat is told beside its records: the memory kind's
/// prompt, the loop's assignment and `finish`'s schema (#807).
fn brief_bytes() -> usize {
    hatchling_prompt::system_prompt_for(hatchling_prompt::PromptKind::Memory)
        .len()
        .saturating_add(hatchling_core::memory_loop::assignment().len())
        .saturating_add(
            hatchling_core::memory_loop::finish_schema()
                .to_string()
                .len(),
        )
}

/// Whether the owner refused `proposal`'s words: on a card, a skip or the
/// Review page in this broker's life, or past it, or by forgetting them
/// (#803, #824). Asked of where `config` keeps: a side chat's own refusals are
/// its own (WO-082).
pub(crate) fn refused_now(config: &Config, proposal: &crate::memory_proposal::Checked) -> bool {
    crate::approval_board::board(config).refuses_memory(proposal, config.memory.own.as_ref())
        || crate::memory_refused::refused(
            &config.scheduler.owners(),
            config.memory.place(),
            &proposal.content,
        )
}

/// Lets go of the exchanges set aside for the loop that it read, as its
/// `state` keeps (#797), logged when it can't: a run that ends with nothing
/// new, or fails, lets go at the next one's start.
fn release(config: &Config, key: &dyn OpensStores, state: &LoopState) {
    let store = crate::conversation_store::ConversationStore::of(config, key);
    let Some((store, read_to)) = store.zip(state.read_to) else {
        return;
    };
    if let Err(error) = store.release(read_to, &state.waiting) {
        tracing::warn!(%error, "the exchanges the memory loop read weren't let go");
    }
}

/// Removes the damaged record of the agent's ideas once `state`, as it's kept,
/// has read all that was said before it was set aside (#1458), of `unread`,
/// what hadn't been: from then on nothing waits for it.
fn read_past(config: &Config, state: &LoopState, unread: impl IntoIterator<Item = u64>) {
    let Some(lost) = state.lost else {
        return;
    };
    let mut unread = unread.into_iter();
    if unread.any(|number| number <= lost.to && state.hasnt_read(number)) {
        return;
    }
    if let Err(error) = crate::suggestions::drop_set_aside(&config.scheduler, lost.when) {
        tracing::warn!(%error, "the Ideas page's damaged record, read past, wasn't removed");
    }
}

/// Seconds since the epoch.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What a seat reads, and what it was made of.
#[derive(Default)]
struct Reads {
    snapshot: Snapshot,
    given: Given,
    /// Whether what it reads is of conversations that read from outside: by
    /// each exchange's own mark, never a clean one's among them (#1458).
    tainted: bool,
    /// The exchanges it hadn't read, and whether it could (#806, #1458).
    unread: Vec<Unread>,
    /// Those it may read, but left for the night's other part (#1458).
    next: Vec<u64>,
    /// Of each it could read, what tells it from any other (WO-081).
    words: BTreeMap<u64, Words>,
    /// Those of them whose message is shaped like a paste, so that it isn't
    /// read as the owner's own words, and none is answered for (WO-081).
    pasted: Vec<u64>,
    /// Whether there was something to read, and the model's window can't hold
    /// what a run needs (#807): then it reads nothing.
    too_small: bool,
}

/// What tells an exchange from any other: a digest of both its sides.
type Words = [u8; 32];

/// `exchange`'s.
fn words_of(exchange: &ChatExchange) -> Words {
    let mut digest = Sha256::new();
    // The first side's length, so that no other two sides read the same.
    digest.update(exchange.user.len().to_le_bytes());
    digest.update(&exchange.user);
    digest.update(&exchange.assistant);
    digest.finalize().into()
}

impl Reads {
    /// How many of the messages it was given are shaped like a paste.
    fn pasted(&self) -> u32 {
        let given = |number: &&u64| Some(**number) <= self.given.read_to;
        u32::try_from(self.pasted.iter().filter(given).count()).unwrap_or(u32::MAX)
    }

    /// Whether there's nothing here to run a seat for.
    fn nothing(&self) -> bool {
        self.snapshot.records().next().is_none() || self.wordless()
    }

    /// Whether it reads exchanges, and none of them has a word of the
    /// owner's to read: each message is shaped like a paste, in a
    /// conversation that read from outside.
    fn wordless(&self) -> bool {
        self.given.read_to.is_some()
            && !self
                .snapshot
                .records()
                .any(|record| matches!(record.handle, Handle::Message { .. }))
    }
}

/// What a seat reads now of `config`'s stores on `model`, of what's new since
/// `state`, and the state as it is for that.
///
/// The clean exchanges first, while there are any, and those of
/// conversations that read from outside once there are none (#1458).
fn reads(
    config: &Config,
    key: &dyn OpensStores,
    state: LoopState,
    model: &crate::model_choice::Server,
) -> Result<(LoopState, Reads), String> {
    let memories = crate::memory_keep::recalled(config, unix_now())?;
    // Before the exchanges are listed: all said before it's among them. When
    // it can't be told, what's found waits ([`MemoryRun::ideas_lost`]).
    let lost = crate::suggestions::set_aside(&config.scheduler).unwrap_or_default();
    let (exchanges, newest) = match crate::conversation_store::ConversationStore::of(config, key) {
        Some(store) => (store.for_loop()?, store.last_number()?),
        None => (Vec::new(), None),
    };
    let state = state.of(newest).beside(lost, newest).tonight(unix_now());
    let reader = crate::background_reads::Reader::at(&config.scheduler, model.endpoint.as_deref());
    let unread = state.unread(exchanges);
    read_past(config, &state, unread.iter().map(|(number, _)| *number));
    // One a run of this night gave no answer for waits for the next (WO-081).
    let (left_out, unread): (Vec<_>, Vec<_>) = unread
        .into_iter()
        .partition(|(number, _)| state.left_out.contains(number));
    let (readable, waiting): (Vec<_>, Vec<_>) = unread
        .into_iter()
        .partition(|(_, read)| reader.may_read(&read.server));
    if !waiting.is_empty() {
        tracing::info!(
            waiting = waiting.len(),
            "the memory loop passes over exchanges that went to another model server"
        );
    }
    let tainted = readable.iter().all(|(_, read)| read.tainted);
    let (chosen, left): (Vec<_>, Vec<_>) = readable
        .into_iter()
        .partition(|(_, read)| read.tainted == tainted);
    let next: Vec<u64> = left.iter().map(|(number, _)| *number).collect();
    let mut unread: Vec<Unread> = chosen.iter().map(|(number, _)| (*number, true)).collect();
    unread.extend(waiting.iter().map(|(number, _)| (*number, false)));
    unread.extend(next.iter().map(|number| (*number, false)));
    unread.extend(left_out.iter().map(|(number, _)| (*number, false)));
    unread.sort_unstable();
    // No exchange at all isn't of a conversation that read from outside.
    let tainted = tainted && !chosen.is_empty();
    let reading = if tainted {
        Reading::OwnersWords
    } else {
        Reading::Whole
    };
    let words = chosen
        .iter()
        .map(|(number, read)| (*number, words_of(&read.exchange)))
        .collect();
    let pasted = chosen
        .iter()
        .filter(|(_, read)| crate::conversation_taint::pasted(&read.exchange.user))
        .map(|(number, _)| *number)
        .collect();
    let exchanges: Vec<_> = chosen
        .into_iter()
        .map(|(number, read)| (number, read.exchange))
        .collect();
    let window = model.context_window;
    // Sized to the window of the model the seat runs on (#807).
    let Some(budget) = crate::memory_loop::snapshot_bytes(window, brief_bytes()) else {
        tracing::warn!(
            ?window,
            "the model's window is too small for the memory loop's step: it doesn't run, and what's unread stays unread"
        );
        let too_small = !(memories.is_empty() && exchanges.is_empty());
        return Ok((
            state,
            Reads {
                too_small,
                ..Reads::default()
            },
        ));
    };
    let (snapshot, given) =
        crate::memory_loop::snapshot_within(&memories, CHAT, &exchanges, reading, budget);
    let reads = Reads {
        snapshot,
        given,
        tainted,
        unread,
        next,
        words,
        pasted,
        too_small: false,
    };
    Ok((state, reads))
}

/// Starts the memory loop's seats in cells.
pub struct MemoryLauncher<'scope, 'env> {
    cells: CellLauncher<'scope, 'env>,
    config: &'env Config,
    key: &'env dyn OpensStores,
}

impl std::fmt::Debug for MemoryLauncher<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryLauncher").finish_non_exhaustive()
    }
}

impl<'scope, 'env> MemoryLauncher<'scope, 'env> {
    /// Seats started by `cells`, reading `config`'s stores with `key`.
    #[must_use]
    pub const fn new(
        cells: CellLauncher<'scope, 'env>,
        config: &'env Config,
        key: &'env dyn OpensStores,
    ) -> Self {
        Self { cells, config, key }
    }
}

impl<'scope, 'env> background::Launcher for MemoryLauncher<'scope, 'env> {
    type Run = MemoryRun<'scope, 'env>;

    fn start(&self, name: &str, missed: bool) -> Result<Self::Run, String> {
        self.start_run(name, missed, HeldHit::default())
    }

    fn start_last(&self, name: &str, missed: bool) -> Result<Self::Run, String> {
        let hit = HeldHit::default();
        hit.last_try();
        self.start_run(name, missed, hit)
    }
}

impl<'scope, 'env> MemoryLauncher<'scope, 'env> {
    /// Starts `name`'s run, ended by `hit`. One that can't is noted for the
    /// owner's Memory page (#1539).
    fn start_run(
        &self,
        name: &str,
        missed: bool,
        hit: HeldHit,
    ) -> Result<MemoryRun<'scope, 'env>, String> {
        if name != LOOP {
            return Err(format!("no background loop named {name:?} can run"));
        }
        self.try_start(missed, hit).map_err(|(why, reason)| {
            crate::memory_nothing::note(self.config, self.key, (why, true), unix_now());
            reason
        })
    }

    /// The loop's run, or why it can't start: as the owner is told, and as the
    /// log says it.
    fn try_start(
        &self,
        missed: bool,
        hit: HeldHit,
    ) -> Result<MemoryRun<'scope, 'env>, (LoopNothing, String)> {
        let not_started = |reason| (LoopNothing::NotStarted, reason);
        // Its model, read once: the one its packet is sized for is the one
        // it runs on.
        let model = crate::run_launcher::run_model(&self.config.scheduler);
        let mut run = begun(self.config, self.key, &model.0)
            .map_err(|reason| (LoopNothing::Unreadable, reason))?;
        if run.reads.nothing() {
            run.not_needed();
        } else {
            let packet = packet(&run.reads.snapshot);
            packet.env().map_err(|error| {
                not_started(format!("its packet can't be handed over: {error}"))
            })?;
            let cell = self
                .cells
                .launch_seat(LOOP, packet, missed, hit.clone(), model)
                .map_err(not_started)?;
            run.cell = Some((cell, hit));
        }
        Ok(run)
    }
}

/// A run on `model` with `key` to `config`'s stores, as it starts: what it
/// reads, taken, and no cell yet. One with nothing in what it reads to run
/// for has read it.
///
/// # Errors
///
/// The loop's state, or what it reads, can't be read.
fn begun<'scope, 'env>(
    config: &'env Config,
    key: &'env dyn OpensStores,
    model: &crate::model_choice::Server,
) -> Result<MemoryRun<'scope, 'env>, String> {
    let state = match crate::memory_apply::state(&config.scheduler, key) {
        Ok(state) => state,
        // A corrupt entry starts the loop over, as a new install's:
        // it's written whole at the run's end.
        Err(crate::Error::ScheduleStore { reason }) => {
            tracing::warn!(%reason, "the memory loop's state was corrupt: it starts over");
            LoopState::default()
        }
        Err(error) => return Err(format!("the loop's state can't be read: {error}")),
    };
    // What it read before, kept in its state, is let go first.
    release(config, key, &state);
    let (state, reads) = reads(config, key, state, model)?;
    let mut run = MemoryRun {
        cell: None,
        reads,
        state,
        config,
        key,
        stopped: false,
        more: false,
        tally: None,
        applied: None,
    };
    if run.reads.wordless() {
        run.keep_read(Applied::default(), &Made::default(), unix_now());
    }
    Ok(run)
}

/// One run of the memory loop.
pub struct MemoryRun<'scope, 'env> {
    /// Its seat's cell and what ends it: none when there was nothing to read.
    cell: Option<(CellRun<'scope>, HeldHit)>,
    reads: Reads,
    /// The loop's state as the run started.
    state: LoopState,
    config: &'env Config,
    key: &'env dyn OpensStores,
    stopped: bool,
    /// Whether it left something a run right after it reads (#1458).
    more: bool,
    tally: Option<Tally>,
    applied: Option<Applied>,
}

impl std::fmt::Debug for MemoryRun<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryRun")
            .field("stopped", &self.stopped)
            .field("tally", &self.tally)
            .field("applied", &self.applied)
            .finish_non_exhaustive()
    }
}

impl MemoryRun<'_, '_> {
    /// Its claims' tally, once it's done.
    #[must_use]
    pub const fn tally(&self) -> Option<Tally> {
        self.tally
    }

    /// What it did, once it's done.
    #[must_use]
    pub const fn applied(&self) -> Option<Applied> {
        self.applied
    }

    /// Whether what it was given may hold words from outside: what it read
    /// is marked so, or has been since it started, or can't be told now
    /// (#1458). Only its own exchanges' marks count, not the open
    /// conversation's, and only while what's there is what it read.
    fn read_outside(&self) -> bool {
        let store = crate::conversation_store::ConversationStore::of(self.config, self.key);
        let Some(store) = store.filter(|_| !self.reads.tainted) else {
            return self.reads.tainted;
        };
        let marks = store.for_loop().unwrap_or_default();
        self.reads
            .unread
            .iter()
            .filter(|(number, could)| *could && Some(*number) <= self.reads.given.read_to)
            .any(|(number, _)| {
                marks
                    .iter()
                    .find(|(kept, _)| kept == number)
                    .is_none_or(|(_, kept)| kept.tainted || !self.read(*number, &kept.exchange))
            })
    }

    /// Whether `there` is what it was given as exchange `number`.
    fn read(&self, number: u64, there: &ChatExchange) -> bool {
        self.reads.words.get(&number) == Some(&words_of(there))
    }

    /// Whether ideas of the agent's may stand unseen in what this night has to
    /// read (#1458): a damaged record of them was set aside, and it hasn't yet
    /// read all that was said before, but what went to another model server.
    fn ideas_lost(&self) -> bool {
        let lost = match crate::suggestions::set_aside(&self.config.scheduler) {
            Ok(None) => return false,
            Ok(lost) => lost,
            Err(error) => {
                tracing::warn!(%error, "whether the Ideas page's record was set aside can't be told");
                None
            }
        };
        // Set aside since the run started, it's all from before.
        let Some(seen) = self.state.lost.filter(|seen| Some(seen.when) == lost) else {
            return true;
        };
        self.reads
            .unread
            .iter()
            .filter(|(_, could)| *could)
            .map(|(number, _)| number)
            .chain(&self.reads.next)
            .any(|number| *number <= seen.to)
    }

    /// The owner's kept messages of what it was given, as `store` has it, and
    /// what they said that it wasn't given as theirs.
    fn sent(
        &self,
        store: &crate::conversation_store::ConversationStore<'_>,
    ) -> Option<(BTreeMap<u64, SentIn>, Unheard)> {
        let kept = crate::conversation_store::said::Said::of(self.config, self.key)?.read();
        let there = store.for_loop();
        let (Ok(kept), Ok(there)) = (kept, there) else {
            tracing::warn!(
                "the owner's messages can't be read as they were kept: a lasting wish the memory loop finds waits"
            );
            return None;
        };
        let said: BTreeMap<u64, &str> = there
            .iter()
            .map(|(number, there)| (*number, there.exchange.user.as_str()))
            .collect();
        let mut sent = crate::memory_answered::sent_of(&said, &kept.messages);
        let given: BTreeSet<u64> = there
            .iter()
            .filter(|(number, there)| {
                // It has the words of those alone that it could read.
                self.read(*number, &there.exchange)
            })
            .map(|(number, _)| *number)
            .collect();
        sent.retain(|number, _| given.contains(number));
        for (number, there) in &there {
            if let Some(sent) = sent.get_mut(number) {
                sent.run.clone_from(&there.run);
            }
        }
        // One given as a paste, or cut to fit, wasn't given as what they said.
        let whole = |number: &u64| {
            self.reads.snapshot.records().any(|record| {
                record.origin == Origin::Owner
                    && crate::memory_answered::exchange_of(&record.handle) == Some(*number)
                    && said.get(number).is_some_and(|said| record.text == *said)
            })
        };
        let heard = sent
            .iter()
            .filter(|(number, _)| whole(number))
            .map(|(number, sent)| (*number, sent.clone()))
            .collect();
        let unheard = Unheard::beside(&heard, &said, &kept.messages, kept.unread);
        Some((sent, unheard))
    }

    /// What a lasting wish of this run's is held to at `now` (WO-081):
    /// strictest when a store can't be read. `tellable` when what else the
    /// owner's messages are told from could be.
    fn wishes(
        &self,
        sent: Option<(BTreeMap<u64, SentIn>, Unheard)>,
        tellable: bool,
        now: u64,
    ) -> Wishes {
        let (sent, unheard) = sent.unzip();
        let guidance = crate::memory_keep::recalled(self.config, now)
            .inspect_err(|reason| {
                tracing::warn!(%reason, "the memories kept can't be read: a lasting wish the memory loop finds waits");
            })
            .ok()
            .map(|kept| {
                kept.into_iter()
                    .map(|(_, item)| item)
                    .filter(crate::memory_wish::may_guide)
                    .collect()
            });
        let late = self.state.read_to.map(|to| to.saturating_add(1));
        Wishes {
            owners_words: self.reads.tainted && tellable,
            sent,
            unheard,
            guidance,
            night_from: self.state.night_from.or(late),
        }
    }

    /// What `said` comes to, judged with what the broker knows at `now`.
    fn judge_said(&self, said: &str, now: u64) -> Result<Came, NothingCame> {
        // Strictest when a store can't be read: a keep waits, and each
        // keep's words are taken to hold a secret.
        let store = crate::conversation_store::ConversationStore::of(self.config, self.key);
        // Before anything is read by its number: one that's gone comes to
        // nothing, and one that only can't be read has its finds wait.
        let read: Vec<u64> = self
            .reads
            .unread
            .iter()
            .filter(|(_, could)| *could)
            .map(|(number, _)| *number)
            .collect();
        // By its words too, not by its number alone.
        let same = |number, there: &ChatExchange| self.read(number, there);
        match store
            .as_ref()
            .map(|store| store.loop_still_has(&read, same))
        {
            Some(Ok(false)) => return Err(NothingCame::Deleted),
            Some(Err(reason)) => {
                tracing::warn!(%reason, "what the owner deleted can't be told");
                return Err(NothingCame::Untold);
            }
            Some(Ok(true)) | None => {}
        }
        // The skill descriptions held (WO-069): unreadable, every keep
        // waits, as from a conversation that read from outside.
        let described = store.as_ref().map_or_else(
            || Ok(Vec::new()),
            crate::conversation_store::ConversationStore::described,
        );
        let sent = store.as_ref().and_then(|store| self.sent(store));
        let wishes = self.wishes(sent, described.is_ok(), now);
        let tainted = self.read_outside() || described.is_err();
        // Where it can't be told, there are. Ones let go of leave only the
        // conversation's mark (#1494), which counts where what was read has
        // none: what has one waits for the owner, who sees its reasons.
        let holds_others = store.as_ref().is_some_and(|store| {
            store.held_words().map_or(true, |held| !held.is_empty())
                || (!tainted && store.tainted().unwrap_or(true))
        });
        let described = described.unwrap_or_default();
        // So with the ideas of the agent's an owner's message may hold
        // (#1458): said, as nothing's kept until the owner mends it.
        let ideas = crate::suggestions::ideas(&self.config.scheduler)
            .inspect_err(|error| {
                tracing::warn!(%error, "the agent's ideas can't be told from the owner's words: what the memory loop finds waits, and doctor says how to mend it");
            })
            .ok();
        let lost = self.ideas_lost();
        if lost {
            tracing::info!(
                "some of the agent's ideas were lost with a damaged record: what the memory loop finds waits until it has read what was said before"
            );
        }
        let ideas = ideas.filter(|_| !lost);
        let secrets = Secrets::default();
        let holds_secret = |text: &str| {
            secrets.holds(text, |text| {
                crate::said::holds_secret(self.config, self.key, None, text)
            })
        };
        let refused =
            |proposal: &crate::memory_proposal::Checked| refused_now(self.config, proposal);
        // One it passed over is older than ones it's read: what the owner
        // said since may have changed it (#806).
        let late = self.state.read_to.map(|to| to.saturating_add(1));
        let curated = crate::memory_curated::before(&self.config.scheduler.owners());
        // The runs it follows have spent some of the night's.
        let before = if self.state.goes_on(now) {
            Before {
                merged: self.state.applied.merged,
                asked: self.state.applied.asked,
            }
        } else {
            Before::default()
        };
        let facts = Facts {
            given: &self.reads.given,
            tainted,
            keeps_left: crate::memory_keep::keeps_left(self.config, now),
            now,
            holds_secret: &holds_secret,
            refused: &refused,
            curated_before: curated,
            read_before: late,
            described: &described,
            holds_others,
            ideas: ideas.as_ref(),
            before,
            wishes: &wishes,
        };
        let mut came = judged(said, &self.reads.snapshot, &facts)?;
        if secrets.unanswered.get() {
            return Err(NothingCame::Unchecked);
        }
        came.sent = wishes.sent;
        Ok(came)
    }
}

/// What's known of the secrets in the night's findings.
///
/// Each text is asked about once, though a wish is judged more than once. The
/// keeper may take minutes to say nothing at all, so after one question that
/// wasn't answered there's no other: the run comes to nothing
/// ([`NothingCame::Unchecked`]).
#[derive(Default)]
struct Secrets {
    known: std::cell::RefCell<BTreeMap<String, bool>>,
    unanswered: std::cell::Cell<bool>,
}

impl Secrets {
    /// Whether `text` holds a secret, as `ask` says of it, or may.
    fn holds(&self, text: &str, ask: impl Fn(&str) -> Result<bool, String>) -> bool {
        let known = self.known.borrow().get(text).copied();
        if known.is_some() || self.unanswered.get() {
            return known.unwrap_or(true);
        }
        match ask(text) {
            Ok(holds) => {
                self.known.borrow_mut().insert(text.to_owned(), holds);
                holds
            }
            Err(error) => {
                tracing::error!(%error, "what the memory loop found can't be checked for a secret of the vault's: none of it is used, and the same is read again");
                self.unanswered.set(true);
                true
            }
        }
    }
}

impl MemoryRun<'_, '_> {
    /// Notes what a run without a cell says of the loop's tries (#1539): that
    /// they come to nothing, when the model's window is too small for one, and
    /// else that there's nothing left to try.
    fn not_needed(&self) {
        if self.reads.too_small {
            let why = (LoopNothing::TooSmall, true);
            crate::memory_nothing::note(self.config, self.key, why, unix_now());
        } else if self.state.nothing.is_some() {
            crate::memory_nothing::clear(self.config, self.key);
        }
    }

    /// Keeps what it read, and that it `applied` as it did at `now`, then lets
    /// go of what was set aside of it. Until that's kept, none of it counts
    /// as read, and no run follows.
    fn keep_read(&mut self, mut applied: Applied, made: &Made, now: u64) {
        applied.answers.pasted = self.reads.pasted();
        let read = crate::memory_apply::counted_read(self.reads.given.read_to, &applied);
        let state = self.state.after(
            read,
            &self.reads.unread,
            &self.reads.next,
            (applied, made),
            now,
        );
        match crate::memory_apply::keep_state(&self.config.scheduler, self.key, &state) {
            Ok(()) => {
                self.let_go(&state);
                self.more = state.more;
                // It worked: what no app was sent of the nights before is over.
                crate::memory_nothing::look(self.config, self.key);
            }
            Err(error) => {
                tracing::warn!(%error, "the memory loop's state wasn't kept: its next run reads this one's again");
            }
        }
    }

    /// Notes that none of what it found could be written (#1539). Its output was
    /// taken, so in the same write the runs refused for its window before are no
    /// longer in a row (#799).
    fn kept_none(&self, now: u64) {
        let state = LoopState {
            failing: self.state.failing_beside(&self.reads.unread),
            ..self.state.clone()
        };
        let why = (LoopNothing::NotKept, true);
        let kept = crate::memory_nothing::keep(self.config, self.key, why, now, |kept| {
            *kept = state;
        });
        if let Err(error) = kept {
            tracing::warn!(%error, "that nothing the memory loop found could be kept wasn't noted");
        }
    }

    /// Lets go of what `state`, now kept, has read past.
    fn let_go(&self, state: &LoopState) {
        release(self.config, self.key, state);
        let unread = self.reads.unread.iter().map(|(number, _)| *number);
        read_past(self.config, state, unread);
    }

    /// Applies what `came` of the loop's run `run`, keeps what the loop read
    /// and did, and logs the counts. When none of what it found could be
    /// written, that's all that's kept: it's all read again (#1539).
    fn done(&mut self, came: &Came, run: &str) {
        let now = unix_now();
        let judged = came.judged.as_slice();
        let made =
            crate::memory_answered::made(&came.account, judged, &self.state.again, &came.sent);
        let mut applied = crate::memory_apply::apply(
            self.config,
            self.key,
            judged,
            &self.reads.snapshot,
            &self.reads.given,
            run,
            now,
        );
        applied.answers = made.answers;
        if applied.came_to_nothing() {
            self.kept_none(now);
        } else {
            self.keep_read(applied, &made, now);
        }
        crate::memory_told::tell(self.config);
        tracing::info!(
            merged = applied.merged,
            corrected = applied.corrected,
            kept = applied.kept,
            asked = applied.asked,
            waiting = applied.waiting,
            held = applied.held,
            dropped = applied.dropped,
            stale = applied.stale,
            failed = applied.failed,
            again = applied.answers.again,
            unanswered = applied.answers.unanswered,
            repaired = came.repaired,
            tainted = self.reads.tainted,
            more = self.more,
            "the memory loop ran"
        );
        // Past what a run can be shown, a card of memories the owner might
        // forget (WO-062): proposed, never applied.
        crate::memory_tidy::propose(
            self.config,
            self.key,
            &crate::memory_tidy::duplicates(judged, &self.reads.given),
            now,
        );
        self.tally = Some(Tally::of(judged));
        self.applied = Some(applied);
    }
}

impl MemoryRun<'_, '_> {
    /// Notes that it came to nothing, for `reason` (#1539), on its loop's
    /// `last_try` or not.
    fn came_to_nothing(&mut self, reason: NothingCame, last_try: bool) {
        if reason.the_windows() {
            self.refused_for_window();
        } else if let Some(why) = reason.noted(last_try) {
            crate::memory_nothing::note(self.config, self.key, why, unix_now());
        }
    }

    /// Counts a run whose output was refused for the window it read, and
    /// skips the window once that's happened too often in a row (#799). In the
    /// same write, that it came to nothing.
    fn refused_for_window(&mut self) {
        let now = unix_now();
        let state = crate::memory_apply::after_refused(
            &self.state,
            self.reads.given.read_to,
            &self.reads.unread,
            &self.reads.next,
            now,
        );
        let why = (LoopNothing::Refused, true);
        let kept = crate::memory_nothing::keep(self.config, self.key, why, now, |kept| {
            *kept = state;
        });
        match kept {
            Ok(state) => {
                // A window skipped is read: what was set aside of it goes.
                tracing::warn!(
                    runs = ?state.failing.map(|failing| failing.runs),
                    from = ?self.state.read_to,
                    read_to = ?state.read_to,
                    "the memory loop's run was refused for what it read: a window refused too often is skipped"
                );
                self.let_go(&state);
                // Followed only once it's past the window.
                self.more = state.failing.is_none() && state.more;
            }
            Err(error) => {
                tracing::warn!(%error, "the memory loop's failed runs weren't counted");
            }
        }
    }
}

impl background::Run for MemoryRun<'_, '_> {
    fn poll(&mut self) -> Option<Outcome> {
        let Some((cell, hit)) = self.cell.as_mut() else {
            return Some(Outcome::NothingNew);
        };
        let ended = hatchling_scheduler::Run::poll(cell)?;
        let key_refused = hit.key_refused();
        let used_up = hit.used_up();
        let last_try = hit.is_last_try();
        let run =
            hatchling_scheduler::Run::cell_id(cell).unwrap_or_else(|| format!("background-{LOOP}"));
        // Stopped as it ended: what it said, if anything, isn't applied.
        if self.stopped {
            return Some(Outcome::Stopped);
        }
        let ending = hatchling_scheduler::Run::ending(cell);
        let reason = if let Ok(said) = ended {
            match self.judge_said(&said, unix_now()) {
                Ok(came) => {
                    self.done(&came, &run);
                    let failed = self.applied.is_some_and(|did| did.came_to_nothing());
                    return Some(if failed {
                        Outcome::Failed
                    } else {
                        Outcome::Done
                    });
                }
                Err(reason) => {
                    let reason = reason.seen(key_refused, used_up);
                    tracing::warn!(%reason, "the memory loop's run came to nothing");
                    reason
                }
            }
        } else {
            let reason = NothingCame::Unsaid.seen(key_refused, used_up);
            tracing::warn!(?ending, %reason, "the memory loop's seat failed");
            reason
        };
        self.came_to_nothing(reason, last_try);
        Some(reason.outcome())
    }

    fn stop(&mut self) {
        if let Some((_, hit)) = &self.cell {
            self.stopped = true;
            hit.stop();
        }
    }

    fn more(&self) -> bool {
        self.more
    }

    fn answered(&self) -> bool {
        let hit = self.cell.as_ref().map(|(_, hit)| hit);
        hit.is_some_and(HeldHit::had_answer)
    }
}

#[cfg(test)]
#[path = "memory_seat_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "memory_night_tests.rs"]
mod night_tests;
