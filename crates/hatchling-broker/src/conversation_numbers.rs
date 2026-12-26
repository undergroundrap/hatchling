//! An exchange's number is given once, also after what says how far the
//! numbers got is lost (WO-081).
//!
//! What the memory loop read, what the owner deleted and when they last went
//! through their memory are all told by an exchange's number, so a number has
//! to mean one exchange. The next one is in the conversation's index. When
//! that's lost, the count goes on from what's said here.
//!
//! - **An entry of its own** ([`NUMBERS`]) says a number every one given is
//!   below. It's written before an index that goes past it, [`AHEAD`] numbers
//!   further, so not at each exchange. Without an index the numbers go on from
//!   there: some are left out, which harms nothing, as they're only compared.
//! - **What else names a number counts too:** the exchanges set aside, and
//!   what's noted beside the open conversation. A store from before this entry
//!   has only those.
//! - **One that can't be written is logged,** and the exchange is kept all the
//!   same: the next index tries again.
//! - **It isn't the only hold.** With every one of these entries lost, numbers
//!   do start again. So a reading under way is judged by the words it was
//!   given too ([`ConversationStore::loop_still_has`]).
//! - **An index may be written without this entry.** One that goes past it says
//!   so in the first one written with it. One that was begun again lower reads,
//!   and its number is one that was given. This entry is never more than
//!   [`AHEAD`] past the index, but for the one being written, so when it is,
//!   the numbers go on from here ([`ConversationStore::gone_on`]).
//! - **Each chat has its own** (WO-078), as each numbers its exchanges by
//!   itself, and it goes with the chat. What's told by a side chat's is what's
//!   beside its own index: from where on its runs are given it
//!   ([`super::given`]) goes on with them, and nothing of the main chat's is
//!   touched, whose numbers alone the memory loop and the owner's last
//!   clean-up go by.
//!
//! It holds one number: no words, and none of who said what when.

use serde::{Deserialize, Serialize};

use super::open::Open;
use super::{CARRIED, Carried, ConversationStore, Entries, Index};

/// The entry.
pub(super) const NUMBERS: &str = "numbers";

/// How many numbers it's written ahead of the one that needs it.
const AHEAD: u64 = 64;

/// More than anyone gets to: an entry that says more is damaged, and would
/// leave no number for the next exchange.
const MOST: u64 = 1 << 53;

/// How far the numbers got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Numbers {
    /// Every number given is below it.
    below: u64,
}

impl ConversationStore<'_> {
    /// What the entry says: 0 when it isn't there, or never will read.
    ///
    /// # Errors
    ///
    /// Why it can't be read, when that may pass.
    fn below(vault: &Entries<'_>) -> Result<u64, String> {
        // One read, as it's asked before each index.
        let secret = match vault.fetch(&vault.name(NUMBERS)?) {
            Ok(secret) => secret,
            Err(hatchling_vault::Error::NotFound { .. }) => return Ok(0),
            Err(error) if Self::never_opens(&error) => {
                tracing::warn!(%error, "how far the exchanges are numbered doesn't open");
                return Ok(0);
            }
            Err(error) => return Err(format!("the conversation's numbers can't be read: {error}")),
        };
        Ok(serde_json::from_slice::<Numbers>(secret.as_bytes())
            .inspect_err(|_| tracing::warn!("how far the exchanges are numbered doesn't decode"))
            .ok()
            .filter(|numbers| numbers.below <= MOST)
            .map_or(0, |numbers| numbers.below))
    }

    /// How far each entry that says so has the numbers got: 0 for one that
    /// isn't there, or that never will read.
    fn told(vault: &Entries<'_>) -> [Result<u64, String>; 3] {
        [
            Self::below(vault),
            Self::past_those_set_aside(vault),
            Self::past_those_noted(vault),
        ]
    }

    /// The number a new exchange takes when there's no index that says it:
    /// one no exchange was given.
    ///
    /// # Errors
    ///
    /// Why it can't be told for now.
    pub(super) fn past_all(vault: &Entries<'_>) -> Result<u64, String> {
        Self::told(vault)
            .into_iter()
            .try_fold(0, |most, told| told.map(|told| most.max(told)))
    }

    /// [`Self::past_all`] by those that can be read now, for a new
    /// conversation: that's the owner's way out of a store that doesn't read,
    /// so it starts all the same.
    pub(super) fn past_those_told(vault: &Entries<'_>) -> u64 {
        Self::told(vault)
            .into_iter()
            .filter_map(|told| {
                told.inspect_err(|error| {
                    tracing::warn!(%error, "how far the exchanges were numbered can't be told by all that says it");
                })
                .ok()
            })
            .max()
            .unwrap_or(0)
    }

    /// `index`, as it goes on where its numbers went back: those it holds were
    /// given before. Called with the store locked before a number is given.
    /// Logged when it can't be written: the next one tries again.
    pub(super) fn gone_on(&self, vault: &Entries<'_>, index: Index) -> Index {
        match self.renumbered(vault, &index) {
            Ok(None) => index,
            Ok(Some(renumbered)) => renumbered,
            Err(error) => {
                tracing::warn!(%error, "the exchanges' numbers went back, or that can't be told: the next one tries again");
                index
            }
        }
    }

    /// `index` numbered past every one given and written so, when its numbers
    /// went back: none when they didn't.
    ///
    /// An exchange stays in its slot, as they move by all the slots at once,
    /// until the first one held is past every number given too.
    /// The memory loop passes over those the conversation holds: with a higher
    /// number they'd count as said after the owner last went through their
    /// memory, and they may not be ([`crate::memory_curated`]).
    ///
    /// # Errors
    ///
    /// Why it can't be told, or written: the store is as it was, then.
    fn renumbered(&self, vault: &Entries<'_>, index: &Index) -> Result<Option<Index>, String> {
        let below = Self::below(vault)?;
        // One more, as this is written before the index: a stop between the
        // two leaves it so.
        let furthest = index.next.saturating_add(AHEAD).saturating_add(1);
        if below <= furthest {
            return Ok(None);
        }
        let first = index.next.saturating_sub(index.kept);
        let rounds = below.saturating_sub(first).div_ceil(index.slots);
        let went_back = index;
        let mut index = index.clone();
        index.next = index
            .next
            .saturating_add(rounds.saturating_mul(index.slots));
        Self::carry_on(vault, went_back, index.next)?;
        if index.kept > 0 {
            // Which conversation it is stays as it's told beside the index
            // there is.
            let talk = self
                .noted_beside(vault, went_back)?
                .and_then(|open| open.talk);
            let noted = self.noted_beside(vault, &index)?;
            let mut open = noted.unwrap_or_else(|| Open::of(&index));
            open.talk = open.talk.or(talk);
            for number in index.next.saturating_sub(index.kept)..index.next {
                open.skip(number);
            }
            self.write_open(vault, &open)?;
        }
        Self::move_given(vault, went_back, index.next)?;
        Self::write_index(vault, &index)?;
        tracing::warn!(
            held = index.kept,
            "the exchanges' numbers had begun again lower: they go on past every one given, and those the conversation holds aren't read for the owner's memory"
        );
        Ok(Some(index))
    }

    /// Has what the conversation's next run continues go on beside an index
    /// whose next number is `next`, in place of `index`: it says what runs that
    /// failed sent or began already. Where an exchange was kept since, it's
    /// still from before that.
    ///
    /// The numbers move by whole rounds of slots, so what's past those says how
    /// far ahead of the index it was written, also when a stop came after it
    /// was moved and the index wasn't. Any other distance is that of one moved
    /// before a stop, and answered since beside the index as it was: it's
    /// written as over now, as the index may move by fewer rounds than it did,
    /// or not at all.
    ///
    /// # Errors
    ///
    /// Why it can't be read now, or written.
    fn carry_on(vault: &Entries<'_>, index: &Index, next: u64) -> Result<(), String> {
        // One that never reads carries none, as the chat's start says.
        let Some(Ok(carried)) = Self::read_json::<Carried>(vault, CARRIED)? else {
            return Ok(());
        };
        let Some(ahead) = carried.next.checked_sub(index.next) else {
            return Ok(());
        };
        let carried = match ahead % index.slots {
            // Kept for the next exchange at the most.
            ahead @ 0..=1 => Carried {
                next: next.saturating_add(ahead),
                ..carried
            },
            _ => Carried {
                next: 0,
                records: Vec::new(),
                ..carried
            },
        };
        Self::write_side(vault, CARRIED, &carried.fitted()?)
    }

    /// Notes that numbers below `next` are given, ahead of the index that says
    /// so: nothing when it's noted already. Logged when it can't be.
    pub(super) fn reserve(vault: &Entries<'_>, next: u64) {
        let noted = Self::below(vault).and_then(|below| {
            if next <= below {
                return Ok(());
            }
            let below = next.saturating_add(AHEAD);
            Self::write_json(vault, NUMBERS, &Numbers { below })
        });
        if let Err(error) = noted {
            tracing::warn!(%error, "how far the exchanges are numbered can't be noted: the next one tries again");
        }
    }
}

#[cfg(test)]
#[path = "conversation_numbers_tests.rs"]
mod tests;
