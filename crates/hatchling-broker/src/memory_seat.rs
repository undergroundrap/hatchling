//! The memory loop's runs (WO-058 slice 1b-ii): the background clock starts
//! its seat in a cell an hour after the owner's last chat, and each run's
//! claims are judged and counted.
//!
//! - **What it reads.** Every memory the agent recalls, and of the
//!   conversation kept, what its model's server may be given
//!   ([`crate::memory_loop::snapshot`], [`crate::background_reads`]).
//! - **Its cell.** A scheduled run's, with no grants and no follow-up, its
//!   packet in its cell config: the memory kind's prompt, the loop's
//!   assignment and its records. The cell runs `seat memory`.
//! - **What it said.** Its cell prints how its step ended. A finished output
//!   is checked again here, then judged by the loop's rule.
//! - **What it does** ([`crate::memory_apply`]): the judged claims are
//!   applied, each target rechecked first, and the loop keeps the last
//!   exchange it read and its run's counts. The broker's log says the
//!   counts, never text: with them how many of its records the seat read
//!   (#801), and the rules its outputs and claims broke (#792).
//! - **What's left** (#798). A run that left exchanges unread that it could
//!   have read says so, and the clock carries the loop on without waiting
//!   for a chat ([`hatchling_scheduler::background::Run::more`]).

use std::time::{SystemTime, UNIX_EPOCH};

use hatchling_core::memory_loop::LoopClaim;
use hatchling_core::seat::{Broke, Ended, Packet, PacketRecord, Refusals, Snapshot};
use hatchling_scheduler::background::{self, Cadence, Loop, Outcome};
use hatchling_vault::OpensStores;

use crate::held_check::HeldHit;
use crate::memory_apply::{Applied, LoopState, MAX_FAILED_RUNS, Unread};
use crate::memory_loop::{Dropped, Facts, Given, Judged, LOOP, QUIET_SECS, Tally, Verdict, judge};
use crate::run_launcher::CellRun;
use crate::{CellLauncher, Config};

/// The conversation's name in a message's handle: the owner has one chat,
/// and its exchanges are numbered across it.
pub const CHAT: &str = "chat";

/// The memory loop, as the clock runs it: an hour after the owner's last
/// chat, and only when there's been one since it last started, or its last
/// run left more to read (#798).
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
        }
    }
}

/// What the broker notes of a step beside its claims: counts and rules'
/// names, never text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Noted {
    /// How many of its records its cell says it read (#801), at most those
    /// it was given: none when it doesn't say.
    pub read: Option<usize>,
    /// The rules each claim let go for a mistake broke (#792).
    pub dropped: Vec<Broke>,
    /// How often each rule was broken, by its outputs refused and its
    /// claims let go.
    pub refusals: Refusals,
}

/// What a seat's cell said, as the broker heard it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    /// What's noted of it.
    pub noted: Noted,
    /// Its claims as judged and whether it took its repair, or why there's
    /// none: its cell said something else, its output was refused here,
    /// refused twice there, or never came. Never its text.
    pub came: Result<(Vec<Judged>, bool), NothingCame>,
}

/// What a seat's cell `said` it did, judged against the `snapshot` it was
/// given.
#[must_use]
pub fn heard(said: &str, snapshot: &Snapshot, facts: &Facts<'_>) -> Heard {
    let mut noted = Noted::default();
    let came = serde_json::from_str(said.trim())
        .map_err(|_| NothingCame::Unsaid)
        .and_then(|ended| judged(ended, snapshot, facts, &mut noted));
    Heard { noted, came }
}

/// [`heard`], of how its step `ended`, noting what's noted of it.
fn judged(
    ended: Ended,
    snapshot: &Snapshot,
    facts: &Facts<'_>,
    noted: &mut Noted,
) -> Result<(Vec<Judged>, bool), NothingCame> {
    // Its cell's word, for the record alone: nothing is decided on it.
    if let Some(trail) = ended.trail() {
        noted.read = Some(trail.read.min(snapshot.records().count()));
        noted.refusals.add(trail.broke());
    }
    match ended {
        Ended::Finished {
            output, repaired, ..
        } => {
            let checked =
                hatchling_core::memory_loop::check(&output, snapshot).map_err(|refused| {
                    let broke = Broke::of(&refused.0);
                    noted.refusals.add(broke);
                    NothingCame::Refused(broke)
                })?;
            noted.dropped.clone_from(&checked.dropped);
            for broke in &checked.dropped {
                noted.refusals.add(*broke);
            }
            Ok((judge(checked, snapshot, facts), repaired))
        }
        // The cell's reasons are read for the rules they name, and only
        // ones the broker knows are said: never their text.
        Ended::Failed { reasons, .. } => {
            let broke = Broke::of(&reasons);
            noted.refusals.add(broke);
            Err(NothingCame::RefusedTwice(broke))
        }
        Ended::Unfinished { .. } => Err(NothingCame::Unfinished),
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
/// (#803, #824).
fn refused_now(config: &Config, proposal: &crate::memory_proposal::Checked) -> bool {
    crate::approval_board::board(config).refuses_memory(proposal)
        || crate::memory_refused::refused(&config.scheduler.owners(), &proposal.content)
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
    /// Whether any exchange it read is from a conversation that read from
    /// outside: one set aside may be (#797).
    tainted: bool,
    /// The exchanges it hadn't read, and whether it could (#806).
    unread: Vec<Unread>,
}

/// What a seat reads now of `config`'s stores on `model`, of what's new since
/// `state`, and the state as it is for that.
fn reads(
    config: &Config,
    key: &dyn OpensStores,
    state: LoopState,
    model: &crate::model_choice::Server,
) -> Result<(LoopState, Reads), String> {
    let memories = crate::memory_keep::recalled(config, unix_now())?;
    let exchanges = match crate::conversation_store::ConversationStore::of(config, key) {
        Some(store) => store.for_loop()?,
        None => Vec::new(),
    };
    let state = state.of(&exchanges);
    let reader = crate::background_reads::Reader::at(&config.scheduler, model.endpoint.as_deref());
    let (readable, waiting): (Vec<_>, Vec<_>) = state
        .unread(exchanges)
        .into_iter()
        .partition(|(_, read)| reader.may_read(&read.server));
    if !waiting.is_empty() {
        tracing::info!(
            waiting = waiting.len(),
            "the memory loop passes over exchanges that went to another model server"
        );
    }
    let mut unread: Vec<Unread> = readable.iter().map(|(number, _)| (*number, true)).collect();
    unread.extend(waiting.iter().map(|(number, _)| (*number, false)));
    unread.sort_unstable();
    let tainted = readable.iter().any(|(_, read)| read.tainted);
    let exchanges: Vec<_> = readable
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
        return Ok((state, Reads::default()));
    };
    let (snapshot, given) = crate::memory_loop::snapshot_within(
        &memories,
        state.looked_to.as_ref(),
        CHAT,
        &exchanges,
        budget,
    );
    let reads = Reads {
        snapshot,
        given,
        tainted,
        unread,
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

impl MemoryLauncher<'_, '_> {
    /// Whether the conversation kept read from outside: so when its store
    /// can't say.
    fn tainted(&self) -> bool {
        crate::conversation_store::ConversationStore::of(self.config, self.key)
            .is_some_and(|store| store.tainted().unwrap_or(true))
    }
}

impl<'scope, 'env> background::Launcher for MemoryLauncher<'scope, 'env> {
    type Run = MemoryRun<'scope, 'env>;

    fn start(&self, name: &str, missed: bool) -> Result<Self::Run, String> {
        if name != LOOP {
            return Err(format!("no background loop named {name:?} can run"));
        }
        let state = match crate::memory_apply::state(&self.config.scheduler, self.key) {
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
        release(self.config, self.key, &state);
        // Whether the conversation it reads had read from outside, as it
        // reads it: a new conversation started before it ends doesn't clean it.
        let tainted_now = self.tainted();
        // Its model, read once: the one its packet is sized for is the one
        // it runs on.
        let model = crate::run_launcher::run_model(&self.config.scheduler);
        let (state, reading) = reads(self.config, self.key, state, &model.0)?;
        let Reads {
            snapshot,
            given,
            tainted,
            unread,
        } = reading;
        let tainted_at_start = tainted_now || tainted;
        let cell = if snapshot.records().next().is_none() {
            None
        } else {
            let packet = packet(&snapshot);
            packet
                .env()
                .map_err(|error| format!("its packet can't be handed over: {error}"))?;
            let hit = HeldHit::default();
            let run = self
                .cells
                .launch_seat(LOOP, packet, missed, hit.clone(), model)?;
            Some((run, hit))
        };
        Ok(MemoryRun {
            cell,
            snapshot,
            given,
            unread,
            state,
            tainted_at_start,
            config: self.config,
            key: self.key,
            stopped: false,
            more: false,
            tally: None,
            applied: None,
        })
    }
}

/// One run of the memory loop.
pub struct MemoryRun<'scope, 'env> {
    /// Its seat's cell and what ends it: none when there was nothing to read.
    cell: Option<(CellRun<'scope>, HeldHit)>,
    snapshot: Snapshot,
    given: Given,
    unread: Vec<Unread>,
    /// The loop's state as the run started.
    state: LoopState,
    /// Whether the conversation had read from outside as the run started.
    tainted_at_start: bool,
    config: &'env Config,
    key: &'env dyn OpensStores,
    stopped: bool,
    /// It got somewhere, and left exchanges it could have read (#798).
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

    /// What `said` comes to, judged with what the broker knows at `now`.
    fn judge_said(&self, said: &str, now: u64) -> Heard {
        // Strictest when a store can't be read: a keep waits, and each
        // keep's words are taken to hold a secret.
        let store = crate::conversation_store::ConversationStore::of(self.config, self.key);
        // The skill descriptions held (WO-069): unreadable, every keep
        // waits, as from a conversation that read from outside.
        let described = store.as_ref().map_or_else(
            || Ok(Vec::new()),
            crate::conversation_store::ConversationStore::described,
        );
        let tainted = self.tainted_at_start
            || described.is_err()
            || store
                .as_ref()
                .is_some_and(|store| store.tainted().unwrap_or(true));
        let described = described.unwrap_or_default();
        let secrets = crate::artifact_ops::held_secrets(self.config, self.key);
        let holds_secret = |text: &str| {
            secrets
                .as_ref()
                .map_or(true, |held| held.exposed_in(text.as_bytes()))
        };
        let refused =
            |proposal: &crate::memory_proposal::Checked| refused_now(self.config, proposal);
        // One it passed over is older than ones it's read: what the owner
        // said since may have changed it (#806).
        let late = self.state.read_to.map(|to| to.saturating_add(1));
        let curated = crate::memory_curated::before(&self.config.scheduler.owners());
        let facts = Facts {
            given: &self.given,
            tainted,
            keeps_left: crate::memory_keep::keeps_left(self.config, now),
            checks_left: self.state.checks_left(now),
            now,
            holds_secret: &holds_secret,
            refused: &refused,
            curated_before: curated,
            read_before: late,
            described: &described,
        };
        heard(said, &self.snapshot, &facts)
    }

    /// Whether it left exchanges it could have read, having read to `read`:
    /// never when it read none, or the loop would run again for nothing.
    fn left_after(&self, read: Option<u64>) -> bool {
        read.is_some_and(|read| {
            self.unread
                .iter()
                .any(|(number, could)| *could && *number > read)
        })
    }

    /// Counts the memories `judged` puts to the owner at `now` before they
    /// are (#800), so a broker that stops in between has counted them. When
    /// the count can't be kept, none is asked about.
    fn count_checks(&self, judged: &mut [Judged], now: u64) {
        let asks = |each: &Judged| {
            matches!(each.claim, LoopClaim::Check { .. }) && each.verdict == Verdict::Apply
        };
        let count = judged.iter().filter(|each| asks(each)).count();
        if count == 0 {
            return;
        }
        let counted = self.state.having_asked(count, now);
        let kept = crate::memory_apply::keep_state(&self.config.scheduler, self.key, &counted);
        if let Err(error) = kept {
            tracing::warn!(%error, "the memory loop's questions couldn't be counted: none is asked");
            for each in judged.iter_mut().filter(|each| asks(each)) {
                each.verdict = Verdict::Drop(Dropped::Uncounted);
            }
        }
    }
}

impl MemoryRun<'_, '_> {
    /// Applies `judged` as the loop's run `run`, keeps what the loop read
    /// and did, what's `noted` of it with it, and logs the counts.
    fn done(&mut self, mut judged: Vec<Judged>, repaired: bool, run: &str, noted: &Noted) {
        let now = unix_now();
        for broke in &noted.dropped {
            tracing::info!(%broke, "the memory loop let go of a claim with a mistake in it");
        }
        self.count_checks(&mut judged, now);
        let mut applied = crate::memory_apply::apply(
            self.config,
            self.key,
            &judged,
            &self.snapshot,
            &self.given,
            run,
            now,
        );
        applied.dropped = applied.dropped.saturating_add(noted.dropped.len());
        let mut read = crate::memory_apply::counted_read(self.given.read_to, &applied);
        let mut state = if applied.crowded_out() {
            // Its window is read again, and skipped once that's come to
            // nothing too often, as one refused is: the owner may not look
            // at what waits for weeks.
            let state = crate::memory_apply::after_refused(
                &self.state,
                self.given.read_to,
                &self.unread,
                now,
            );
            read = self.given.read_to.filter(|_| state.failing.is_none());
            state
        } else {
            let (read_to, waiting) = self.state.having_read(read, &self.unread);
            LoopState {
                read_to,
                waiting,
                failing: None,
                ..self.state.clone()
            }
        };
        state.last_run = Some(now);
        state.applied = applied;
        state = state.having_asked(applied.asked, now);
        state.refusals.add_all(&noted.refusals);
        if applied.counts() || (applied.crowded_out() && had_its_turns(&state)) {
            state.looked_to.clone_from(&self.given.looked_to);
        }
        match crate::memory_apply::keep_state(&self.config.scheduler, self.key, &state) {
            // What it read, set aside, is let go once its reading is kept.
            Ok(()) => {
                release(self.config, self.key, &state);
                self.more = self.left_after(read);
            }
            Err(error) => {
                tracing::warn!(%error, "the memory loop's state wasn't kept: its next run reads this one's again");
            }
        }
        tracing::info!(
            given = self.snapshot.records().count(),
            read = ?noted.read,
            refusals = %noted.refusals,
            more = self.more,
            merged = applied.merged,
            corrected = applied.corrected,
            kept = applied.kept,
            asked = applied.asked,
            waiting = applied.waiting,
            held = applied.held,
            dropped = applied.dropped,
            stale = applied.stale,
            failed = applied.failed,
            no_place = applied.no_place,
            failing = ?state.failing.map(|failing| failing.runs),
            repaired,
            "the memory loop ran"
        );
        // Past what a run can be shown, a card of memories the owner might
        // forget (WO-062): proposed, never applied.
        crate::memory_tidy::propose(
            self.config,
            self.key,
            &crate::memory_tidy::duplicates(&judged, &self.given),
            now,
        );
        let mut tally = Tally::of(&judged);
        tally.dropped = tally.dropped.saturating_add(noted.dropped.len());
        self.tally = Some(tally);
        self.applied = Some(applied);
    }
}

impl MemoryRun<'_, '_> {
    /// Keeps what's `noted` of a run that handed nothing back, when it has
    /// refusals to count (#792).
    fn unfinished(&self, noted: &Noted) {
        if noted.refusals.is_empty() {
            return;
        }
        let mut state = self.state.clone();
        state.refusals.add_all(&noted.refusals);
        if let Err(error) =
            crate::memory_apply::keep_state(&self.config.scheduler, self.key, &state)
        {
            tracing::warn!(%error, "the memory loop's refusals weren't counted");
        }
    }

    /// Counts a run whose output was refused for the window it read, and
    /// skips the window once that's happened too often in a row (#799).
    fn refused_for_window(&mut self, noted: &Noted) {
        let mut state = crate::memory_apply::after_refused(
            &self.state,
            self.given.read_to,
            &self.unread,
            unix_now(),
        );
        state.refusals.add_all(&noted.refusals);
        if had_its_turns(&state) {
            state.looked_to.clone_from(&self.given.looked_to);
        }
        match crate::memory_apply::keep_state(&self.config.scheduler, self.key, &state) {
            Ok(()) => {
                self.more = state.failing.is_none() && self.left_after(self.given.read_to);
                // A window skipped is read: what was set aside of it goes.
                tracing::warn!(
                    runs = ?state.failing.map(|failing| failing.runs),
                    from = ?self.state.read_to,
                    read_to = ?state.read_to,
                    "the memory loop's run was refused for what it read: a window refused too often is skipped"
                );
                release(self.config, self.key, &state);
            }
            Err(error) => {
                tracing::warn!(%error, "the memory loop's failed runs weren't counted");
            }
        }
    }
}

/// Whether the memories a run was shown have come to nothing as often as a
/// window may, `state` being kept after it: they may be what stops it.
fn had_its_turns(state: &LoopState) -> bool {
    state
        .failing
        .is_none_or(|failing| failing.runs >= MAX_FAILED_RUNS)
}

impl background::Run for MemoryRun<'_, '_> {
    fn poll(&mut self) -> Option<Outcome> {
        let Some((cell, _)) = self.cell.as_mut() else {
            return Some(Outcome::NothingNew);
        };
        let ended = hatchling_scheduler::Run::poll(cell)?;
        let run =
            hatchling_scheduler::Run::cell_id(cell).unwrap_or_else(|| format!("background-{LOOP}"));
        // Stopped as it ended: what it said, if anything, isn't applied.
        if self.stopped {
            return Some(Outcome::Stopped);
        }
        let ending = hatchling_scheduler::Run::ending(cell);
        Some(ended.map_or_else(
            |_| {
                tracing::warn!(?ending, "the memory loop's seat failed");
                Outcome::Failed
            },
            |said| {
                let Heard { noted, came } = self.judge_said(&said, unix_now());
                match came {
                    Ok((judged, repaired)) => {
                        self.done(judged, repaired, &run, &noted);
                        Outcome::Done
                    }
                    Err(reason) => {
                        tracing::warn!(
                            %reason,
                            given = self.snapshot.records().count(),
                            read = ?noted.read,
                            refusals = %noted.refusals,
                            "the memory loop's run came to nothing"
                        );
                        if reason.the_windows() {
                            self.refused_for_window(&noted);
                        } else {
                            self.unfinished(&noted);
                        }
                        Outcome::Failed
                    }
                }
            },
        ))
    }

    fn more(&self) -> bool {
        self.more
    }

    fn stop(&mut self) {
        if let Some((_, hit)) = &self.cell {
            self.stopped = true;
            hit.stop();
        }
    }
}

#[cfg(test)]
#[path = "memory_seat_tests.rs"]
mod tests;
