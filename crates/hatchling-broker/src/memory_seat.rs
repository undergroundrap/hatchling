//! The memory loop's runs (WO-058 slice 1b-ii): the background clock starts
//! its seat in a cell an hour after the owner's last chat, and each run's
//! claims are judged and counted.
//!
//! - **What it reads.** Every memory the agent recalls, and the conversation
//!   kept ([`crate::memory_loop::snapshot`]).
//! - **Its cell.** A scheduled run's, with no grants and no follow-up, its
//!   packet in its cell config: the memory kind's prompt, the loop's
//!   assignment and its records. The cell runs `seat memory`.
//! - **What it said.** Its cell prints how its step ended. A finished output
//!   is checked again here, then judged by the loop's rule.
//! - **Nothing is applied yet.** Each run's claims are counted, as would
//!   apply, would wait and dropped, and the broker's log says so: counts,
//!   never text. Apply is slice 2's.

use std::time::{SystemTime, UNIX_EPOCH};

use hatchling_core::seat::{Ended, Packet, PacketRecord, Snapshot};
use hatchling_scheduler::background::{self, Cadence, Loop, Outcome};
use hatchling_vault::OpensStores;

use crate::held_check::HeldHit;
use crate::memory_loop::{Facts, Given, LOOP, QUIET_SECS, Tally, judge};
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
        assignment: hatchling_core::memory_loop::ASSIGNMENT.to_owned(),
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

/// What a seat's cell `said` it did, judged against the `snapshot` it was
/// given: the tally of its claims and whether it took its repair, or why
/// there's none. The reasons never carry its text.
///
/// # Errors
///
/// Why nothing came of it: its cell said something else, its output was
/// refused here, refused twice there, or never came.
pub fn judged(said: &str, snapshot: &Snapshot, facts: &Facts<'_>) -> Result<(Tally, bool), String> {
    let ended: Ended = serde_json::from_str(said.trim())
        .map_err(|_| String::from("its cell didn't say how its step ended"))?;
    match ended {
        Ended::Finished { output, repaired } => {
            let checked =
                hatchling_core::memory_loop::check(&output, snapshot).map_err(|refused| {
                    format!(
                        "the broker refused its output, for {} reasons",
                        refused.0.len()
                    )
                })?;
            Ok((Tally::of(&judge(checked, snapshot, facts)), repaired))
        }
        Ended::Failed { reasons } => Err(format!(
            "its output was refused twice, for {} reasons",
            reasons.len()
        )),
        Ended::Unfinished => Err(String::from("it never handed anything back")),
    }
}

/// Seconds since the epoch.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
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

    /// The snapshot the seat reads now, and what it was made of.
    fn snapshot(&self) -> Result<(Snapshot, Given), String> {
        let memories = crate::memory_keep::recalled(self.config, unix_now())?;
        let exchanges =
            match crate::conversation_store::ConversationStore::of(self.config, self.key) {
                Some(store) => store.numbered()?,
                None => Vec::new(),
            };
        Ok(crate::memory_loop::snapshot(&memories, CHAT, &exchanges))
    }
}

impl<'scope, 'env> background::Launcher for MemoryLauncher<'scope, 'env> {
    type Run = MemoryRun<'scope, 'env>;

    fn start(&self, name: &str, missed: bool) -> Result<Self::Run, String> {
        if name != LOOP {
            return Err(format!("no background loop named {name:?} can run"));
        }
        let (snapshot, given) = self.snapshot()?;
        let cell = if snapshot.records().next().is_none() {
            None
        } else {
            let packet = packet(&snapshot);
            packet
                .env()
                .map_err(|error| format!("its packet can't be handed over: {error}"))?;
            let hit = HeldHit::default();
            let run = self.cells.launch_seat(LOOP, packet, missed, hit.clone())?;
            Some((run, hit))
        };
        Ok(MemoryRun {
            cell,
            snapshot,
            given,
            config: self.config,
            key: self.key,
            stopped: false,
            tally: None,
        })
    }
}

/// One run of the memory loop.
pub struct MemoryRun<'scope, 'env> {
    /// Its seat's cell and what ends it: none when there was nothing to read.
    cell: Option<(CellRun<'scope>, HeldHit)>,
    snapshot: Snapshot,
    given: Given,
    config: &'env Config,
    key: &'env dyn OpensStores,
    stopped: bool,
    tally: Option<Tally>,
}

impl std::fmt::Debug for MemoryRun<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryRun")
            .field("stopped", &self.stopped)
            .field("tally", &self.tally)
            .finish_non_exhaustive()
    }
}

impl MemoryRun<'_, '_> {
    /// Its claims' tally, once it's done.
    #[must_use]
    pub const fn tally(&self) -> Option<Tally> {
        self.tally
    }

    /// What `said` comes to, judged with what the broker knows now.
    fn judge_said(&self, said: &str) -> Result<(Tally, bool), String> {
        let now = unix_now();
        // Strictest when a store can't be read: a keep waits, and each
        // keep's words are taken to hold a secret.
        let tainted = crate::conversation_store::ConversationStore::of(self.config, self.key)
            .is_some_and(|store| store.tainted().unwrap_or(true));
        let secrets = crate::artifact_ops::held_secrets(self.config, self.key);
        let holds_secret = |text: &str| {
            secrets
                .as_ref()
                .map_or(true, |held| held.exposed_in(text.as_bytes()))
        };
        let board = crate::approval_board::board(self.config);
        let refused = |proposal: &crate::memory_proposal::Checked| board.refuses_memory(proposal);
        let facts = Facts {
            given: &self.given,
            tainted,
            keeps_left: crate::memory_keep::keeps_left(self.config, now),
            now,
            holds_secret: &holds_secret,
            refused: &refused,
        };
        judged(said, &self.snapshot, &facts)
    }
}

impl background::Run for MemoryRun<'_, '_> {
    fn poll(&mut self) -> Option<Outcome> {
        let Some((cell, _)) = self.cell.as_mut() else {
            return Some(Outcome::NothingNew);
        };
        let ended = hatchling_scheduler::Run::poll(cell)?;
        Some(match ended {
            Err(_) if self.stopped => Outcome::Stopped,
            Err(_) => {
                let ending = hatchling_scheduler::Run::ending(cell);
                tracing::warn!(?ending, "the memory loop's seat failed");
                Outcome::Failed
            }
            Ok(said) => match self.judge_said(&said) {
                Ok((tally, repaired)) => {
                    tracing::info!(
                        would_apply = tally.apply,
                        would_wait = tally.wait,
                        dropped = tally.dropped,
                        repaired,
                        "the memory loop ran: nothing is applied yet"
                    );
                    self.tally = Some(tally);
                    Outcome::Done
                }
                Err(reason) => {
                    tracing::warn!(%reason, "the memory loop's run came to nothing");
                    Outcome::Failed
                }
            },
        })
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
