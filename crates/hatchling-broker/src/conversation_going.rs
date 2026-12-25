//! That the owner asked for all they wrote to be deleted (WO-081), noted in
//! an entry of its own ([`GOING`]) before any of it goes, until all of it
//! went.
//!
//! **The threat is a deletion that stops half-way:** a step that fails, or
//! the computer turned off. Then the messages may be gone from the owner's
//! page while the exchanges they were sent in still wait for the memory loop,
//! which would make a memory of words they deleted, with nothing left to show
//! them that it could.
//!
//! - **It's written first,** and nothing is deleted when it can't be
//!   ([`super::said::Said::clear`]): the owner is told that it wasn't done,
//!   and their messages are still listed.
//! - **While it's there, nothing from before it is learned from.** The memory
//!   loop reads no exchange it covers ([`ConversationStore::open_beside`]),
//!   and no search gives a message it covers
//!   ([`super::said::Said::still_wanted`]).
//! - **Each chat has its own** (WO-078), beside its index, as each numbers its
//!   exchanges by itself. They're all written before anything of any chat
//!   goes. The messages are one list, so the main chat's says how far it
//!   reaches in that.
//! - **It goes last,** once all the rest went. Until then the owner's page
//!   says that some may be left, past a reload and a restart, and offers to
//!   delete it ([`super::said::Said::leaves_some`]).
//! - **What it can't say is covered.** One that's damaged, or was written
//!   while the store couldn't say how far it reaches, covers all there is for
//!   as long as it's there.

use serde::{Deserialize, Serialize};

use super::{ConversationStore, Entries, IN_FLIGHT};
use crate::in_flight::Note;

/// The entry. Not one of the pages: it has no number.
pub(super) const GOING: &str = "said-going";

/// How far a deletion of all reaches: what came after it stays.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Going {
    /// Each exchange with a lower number: all of them when that isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) exchanges: Option<u64>,
    /// Each message with a lower number: all of them when that isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    messages: Option<u64>,
}

impl Going {
    /// Whether message `id` was to go.
    pub(super) fn covers(&self, id: u64) -> bool {
        self.messages.is_none_or(|end| id < end)
    }
}

impl ConversationStore<'_> {
    /// How far a deletion of all that isn't finished reaches: none when
    /// there's none.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub(super) fn going(vault: &Entries<'_>) -> Result<Option<Going>, String> {
        let going = Self::read_json::<Going>(vault, GOING)?;
        Ok(going.map(|going| {
            going.unwrap_or_else(|error| {
                tracing::warn!(%error, "how far a deletion of all the owner wrote reaches can't be told: it covers all there is");
                Going::default()
            })
        }))
    }

    /// Notes in the entries of one chat that all the owner wrote is to go:
    /// each message numbered below `messages`, when that's known, and each
    /// exchange there is of that chat, that of a run at work too.
    ///
    /// # Errors
    ///
    /// Why it can't be noted: then nothing may be deleted.
    pub(super) fn begin_going(vault: &Entries<'_>, messages: Option<u64>) -> Result<(), String> {
        let going = Going {
            exchanges: Self::next_known(vault).map_or_else(
                |error| {
                    tracing::warn!(%error, "a deletion of all the owner wrote covers every exchange there is until it's done");
                    None
                },
                |next| {
                    // The exchange a run at work will make has the next one.
                    let note = Self::read_json::<Note>(vault, IN_FLIGHT);
                    let at_work = !matches!(note, Ok(None));
                    Some(next.saturating_add(u64::from(at_work)))
                },
            ),
            messages,
        };
        let write = || Self::write_json(vault, GOING, &going);
        // Everything rests on it: one write that failed is tried again.
        write().or_else(|_| write())
    }

    /// Notes that all of it went.
    ///
    /// # Errors
    ///
    /// Why it can't be: then it still counts as unfinished.
    pub(super) fn end_going(vault: &Entries<'_>) -> Result<(), String> {
        Self::remove(vault, GOING)
    }

    /// The number the next exchange kept will have.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    fn next_known(vault: &Entries<'_>) -> Result<u64, String> {
        Self::index_unless_lost(vault)?
            .map_or_else(|| Self::past_those_set_aside(vault), |index| Ok(index.next))
    }
}
