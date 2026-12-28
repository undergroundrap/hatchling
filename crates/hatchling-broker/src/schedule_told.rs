//! What a chat's next runs are told became of a schedule that was asked for
//! there (#1494).
//!
//! A run asks for a schedule, and the owner answers its card later. They're
//! told in the chat what came of it, and the run that asked is over by then.
//! So the chat keeps one note for the runs after it, beside what its schedules
//! said ([`crate::conversation_store::unseen`]): that it was scheduled, that
//! the owner said no, that it couldn't be scheduled after all, or that they
//! didn't answer in time. It's shown to nobody.
//!
//! **The threat is a page whose words come back as the owner's or the
//! broker's.** The task of a schedule was put in words by a run that may have
//! read one. So:
//!
//! - The task is quoted apart from what Hatchling says, as that run's words,
//!   and none of it is in the sentences of the broker's.
//! - The note is marked as that run was as it asked ([`AskedBy`]), and a run
//!   that isn't known counts as one that read from outside: whoever is given it
//!   then counts as having read from outside too.
//! - It belongs to the chat it was asked in, as that was kept then, and for a
//!   chat's own run to the conversation it was asked in: once that's over, or
//!   the chat is gone or shares what it didn't, nobody is told. What was asked
//!   in the main chat for one that's gone is told in neither.
//!
//! **It says only what's so.** That it was scheduled is noted once the
//! schedule is stored, never on the owner's yes. A stop in between leaves
//! nothing noted: what's asked is held in memory, as the requests are.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_core::schedule_said::cut;
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;

use crate::approval_board::{Approved, Board, ScheduleCreate};
use crate::config::Config;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::unseen::Said;
use crate::conversation_taint::Runs;

/// Whose conversation a schedule was asked for in.
#[derive(Debug, Clone, Default)]
enum Within {
    /// It isn't known.
    #[default]
    Unknown,
    /// The one of this number in the chat of this hub: a run of the chat's
    /// own asked.
    Conversation(LocalHub, u64),
    /// None: a run of something scheduled asked, in the chat that's of.
    Any,
}

/// The run that asked for a schedule, as it was when it asked.
#[derive(Debug, Clone, Default)]
pub struct AskedBy {
    /// Whether it was known to have read nothing from outside.
    clean: bool,
    within: Within,
}

impl PartialEq for AskedBy {
    fn eq(&self, other: &Self) -> bool {
        let within = match (&self.within, &other.within) {
            (Within::Unknown, Within::Unknown) | (Within::Any, Within::Any) => true,
            (Within::Conversation(mine, one), Within::Conversation(theirs, other)) => {
                mine.is(theirs) && one == other
            }
            _ => false,
        };
        within && self.clean == other.clean
    }
}

impl Eq for AskedBy {}

impl AskedBy {
    /// The run in `cell`, whose session has `config`, as it is now: one that
    /// isn't known with none. A subagent asks as the run `of`, which its tree
    /// is of.
    pub(crate) fn now(config: &Config, cell: Option<&str>, of: &str) -> Self {
        if config.scheduler.subagent_depth > 0 {
            return Self::subagents(of);
        }
        let Some(cell) = cell else {
            return Self::default();
        };
        if crate::room_ops::attended(config) {
            let sent_in = crate::follow_ups::sent_in(cell);
            return Self::chats(
                sent_in,
                crate::conversation_taint::with(|runs| clean(runs, cell)),
            );
        }
        Self::later(!crate::outside_reads::what(cell).0)
    }

    /// A subagent of the run `of`: what it read isn't followed, so it may have
    /// from outside. One whose run is over, or isn't known, is nobody's.
    fn subagents(of: &str) -> Self {
        let sent_in = crate::follow_ups::sent_in(of);
        if sent_in.is_none() && crate::outside_reads::is_known(of) {
            return Self::later(false);
        }
        Self::chats(sent_in, false)
    }

    /// A chat's own run, which was sent its message `sent_in` there.
    pub(crate) fn chats(sent_in: Option<(LocalHub, u64)>, clean: bool) -> Self {
        let within = sent_in.map_or(Within::Unknown, |(hub, number)| {
            Within::Conversation(hub, number)
        });
        Self { clean, within }
    }

    /// A run of something scheduled.
    pub(crate) const fn later(clean: bool) -> Self {
        Self {
            clean,
            within: Within::Any,
        }
    }
}

/// Whether the chat's run in `cell` put what it asks in words of the owner's
/// alone: a paste it was given isn't theirs, and its words are held only
/// while that's in the conversation, which a note may outlast.
fn clean(runs: &Runs, cell: &str) -> bool {
    runs.clean(cell) && !runs.given_a_paste(cell)
}

/// What became of a schedule that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Became {
    /// It's stored.
    Scheduled,
    /// The owner said no.
    Declined,
    /// The owner said yes, and it wasn't stored: what they were told.
    NotMade(String),
    /// The owner didn't answer in time.
    Unanswered,
}

/// The most bytes of when it's to run, as the run that asked wrote it, or of
/// what the owner was told: cut there, two notes stay within their share
/// ([`hatchling_core::schedule_said::MOST_OF_NOTES`]), and all that's said of
/// the owner's decision is whole.
const MOST_OF_ITS: usize = 400;

/// What ends the note of one that's stored.
const CHANGED: &str = "They may have changed or cancelled it since.";

/// What ends the note of a no, and no other's.
const NOT_AGAIN: &str = "It isn't to be asked for again unless the owner does.";

/// Whether `text`, what a note of Hatchling's says, is of a no.
pub(crate) fn is_a_no(text: &str) -> bool {
    text.ends_with(NOT_AGAIN)
}

/// What the runs are told of `asked`, which `became` so: Hatchling's words
/// alone, with nothing of the task.
fn words(asked: &ScheduleCreate, became: &Became) -> String {
    let what = if asked.script.is_some() {
        "A run asked here to have this script run on a schedule."
    } else {
        "A run asked here to have this scheduled."
    };
    let then = match became {
        Became::Scheduled => format!(
            "The owner said yes, and it was scheduled: {}. {CHANGED}",
            cut(&crate::schedule_cli::describe(&asked.when), MOST_OF_ITS)
        ),
        Became::Declined => {
            format!("The owner said no, so it isn't scheduled. {NOT_AGAIN}")
        }
        Became::NotMade(told) => {
            let told = cut(told, MOST_OF_ITS);
            format!("The owner said yes, but it isn't scheduled. They were told: “{told}”")
        }
        Became::Unanswered => String::from(
            "The owner didn't answer in time, so it isn't scheduled. The owner can still ask for it.",
        ),
    };
    format!("{what} {then}")
}

/// One request settled, and where it was asked.
#[derive(Debug)]
struct Settled {
    asked: ScheduleCreate,
    became: Became,
    /// The side chat it was asked in: none for the main one.
    chat: Option<String>,
    /// Whether that was kept separate then.
    apart: bool,
}

impl Settled {
    /// Has the chat it was asked in keep it for its next runs: whether it did.
    fn keep(&self, config: &Config, keys: &dyn OpensStores) -> Result<bool, String> {
        let conversation = match &self.asked.by.within {
            Within::Unknown => return Ok(false),
            Within::Conversation(hub, number) => Some((hub, *number)),
            Within::Any => None,
        };
        // With no store the chat has none of what its schedules said either.
        let Some(store) = ConversationStore::of_main(config, keys) else {
            return Ok(false);
        };
        let note = Said {
            at: Timestamp::now().to_string(),
            notice: true,
            run: None,
            text: words(&self.asked, &self.became),
            asked: Some(self.asked.task.clone()),
            from_outside: !self.asked.by.clean,
            aside: false,
        };
        store
            .in_chat(self.chat.clone())
            .note_for_runs(&note, conversation, self.apart)
    }
}

/// What a [`Board`] holds of this.
#[derive(Debug)]
pub(crate) struct Told {
    /// Which run each session that asks for a schedule now is of, by the task
    /// its requests carry.
    by: Mutex<BTreeMap<String, AskedBy>>,
    /// What was settled and isn't kept yet, oldest first.
    settled: Mutex<VecDeque<Settled>>,
    /// Held while they're kept, so whoever settled one finds it kept: taken
    /// before the store's, and never while `settled` is held.
    keeping: Mutex<()>,
}

impl Told {
    /// Nothing asked and nothing settled.
    pub(crate) const fn new() -> Self {
        Self {
            by: Mutex::new(BTreeMap::new()),
            settled: Mutex::new(VecDeque::new()),
            keeping: Mutex::new(()),
        }
    }
}

/// A session that asks for a schedule ([`Board::asks_as`]), until it has.
#[derive(Debug)]
pub(crate) struct AsksAs {
    board: Arc<Board>,
    task: String,
}

impl Drop for AsksAs {
    fn drop(&mut self) {
        let told = &self.board.told;
        let mut by = told.by.lock().unwrap_or_else(PoisonError::into_inner);
        by.remove(&self.task);
    }
}

impl Board {
    /// What the session of `task` asks to have scheduled until what this
    /// returns is dropped is asked `by` that run.
    #[must_use]
    pub(crate) fn asks_as(self: &Arc<Self>, task: &str, by: AskedBy) -> AsksAs {
        let mut asking = self.told.by.lock().unwrap_or_else(PoisonError::into_inner);
        asking.insert(task.to_owned(), by);
        drop(asking);
        AsksAs {
            board: Arc::clone(self),
            task: task.to_owned(),
        }
    }

    /// The run the session of `task` is of: one that isn't known when nobody
    /// said.
    pub(crate) fn asker(&self, task: &str) -> AskedBy {
        let asking = self.told.by.lock().unwrap_or_else(PoisonError::into_inner);
        asking.get(task).cloned().unwrap_or_default()
    }

    /// Request `id` `became` so: noted for the runs of the chat it was asked
    /// in, if it's for a schedule, until [`Self::tell_runs`] has it kept.
    /// Nothing of one a chat that's gone asked for in the main one.
    pub(crate) fn settles(&self, id: &str, became: Became) {
        let Some(request) = self.approvals().get(id) else {
            return;
        };
        let (Approved::Schedule(asked), Some((chat, apart))) = (request.run(), self.told_in(id))
        else {
            return;
        };
        let settled = Settled {
            asked: asked.clone(),
            became,
            chat,
            apart,
        };
        let mut waiting = self
            .told
            .settled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        waiting.push_back(settled);
    }

    /// The oldest that was settled and isn't kept yet.
    fn next_settled(&self) -> Option<Settled> {
        let mut waiting = self
            .told
            .settled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        waiting.pop_front()
    }

    /// Has each chat keep what was settled of its requests, for its next runs.
    /// What can't be kept is let go: the owner was told of it all the same.
    pub(crate) fn tell_runs(&self, config: &Config, keys: &dyn OpensStores) {
        let _one = self
            .told
            .keeping
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while let Some(settled) = self.next_settled() {
            if let Err(error) = settled.keep(config, keys) {
                tracing::warn!(%error, "what became of a schedule that was asked for can't be kept for the chat's next runs");
            }
        }
    }
}

#[cfg(test)]
#[path = "schedule_told_tests.rs"]
mod tests;
