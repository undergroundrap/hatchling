//! From where on a side chat's runs are given what was said in it, once it
//! shares after it was kept separate (WO-082).
//!
//! What's written in a separate chat stays there, and the owner was told so.
//! **The threat is their own later press:** the next run of a chat that shares
//! reaches what every chat shares, so one that was also given what was said
//! before would carry it out. So a run that shares is given only what's been
//! said since, and what's above stays in the chat for them to read.
//!
//! - **An entry of its own** ([`GIVEN`]), as 0.13.0 opens no index with a
//!   field it doesn't know, and never looks at an entry it doesn't either.
//! - **It's written before the list says that the chat shares**
//!   ([`ConversationStore::start_afresh`]), so no stop between the two leaves
//!   a chat that shares without it.
//! - **It's moved before an exchange of a run kept apart is kept**
//!   ([`ConversationStore::note_given`]): one that ends just as its chat is
//!   changed is before it too.
//! - **It goes by the exchanges' numbers, and they may go on from further**
//!   ([`super::numbers`]). It's moved with them before the index is
//!   ([`ConversationStore::move_given`]), so a stop between the two gives less
//!   of what's there, never more.
//! - **One that isn't there, or can't be read, says nothing older may be
//!   given.** A chat that always shared has it from its first exchange on.
//!
//! The main chat always shares, and has none.

use hatchling_core::conversation::Conversation;
use serde::{Deserialize, Serialize};

use super::{
    CARRIED, Carried, ConversationStore, Entries, IN_FLIGHT, INTERRUPTED, Index, Interrupted, Note,
    PoisonError, STORE,
};

/// The entry.
pub(super) const GIVEN: &str = "given-from";

/// What a run started now is given of its chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gives {
    /// All of it: it's the main chat, which always shares.
    All,
    /// All of it, and nothing from outside: the chat is kept separate.
    Apart,
    /// What's been said in it since it shares.
    Since(Fresh),
}

/// How much was said in a chat since the runs that share are given it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fresh {
    /// How many exchanges were kept.
    exchanges: u64,
    /// In how many of those the owner said nothing: what they say in one that
    /// no longer fits whole is kept as said earlier, and of these nothing is.
    blank: u64,
}

impl Fresh {
    /// With one exchange more, in which the owner said `user`.
    #[must_use]
    pub const fn and(self, user: &str) -> Self {
        Self {
            exchanges: self.exchanges.saturating_add(1),
            blank: self.blank.saturating_add(blank(user)),
        }
    }

    /// The one of the two that gives less.
    #[must_use]
    pub const fn least(self, other: Self) -> Self {
        if other.exchanges < self.exchanges {
            other
        } else {
            self
        }
    }

    /// Of `kept`, what's this new: its last exchanges, and of what the owner
    /// said earlier what they said in those that no longer fit.
    #[must_use]
    pub fn of(self, mut kept: Conversation) -> Conversation {
        let whole = u64::try_from(kept.exchanges.len()).unwrap_or(u64::MAX);
        let given = whole.min(self.exchanges);
        newest(&mut kept.exchanges, given);
        let blank_there = kept.exchanges.iter().fold(0_u64, |sum, exchange| {
            sum.saturating_add(blank(&exchange.user))
        });
        let gone = self.exchanges.saturating_sub(given);
        let said = gone.saturating_sub(self.blank.saturating_sub(blank_there));
        newest(&mut kept.earlier, if whole > given { 0 } else { said });
        kept
    }
}

/// One, when the owner said nothing in an exchange that has `user` of them.
const fn blank(user: &str) -> u64 {
    if user.is_empty() { 1 } else { 0 }
}

/// Whether anything was said in the conversation of `index`.
fn says_any(index: &Index) -> bool {
    index.kept > 0 || !index.earlier.is_empty()
}

/// Leaves of `items` the last `most`.
fn newest<T>(items: &mut Vec<T>, most: u64) {
    let most = usize::try_from(most).unwrap_or(usize::MAX);
    items.drain(..items.len().saturating_sub(most));
}

/// What the entry holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GivenFrom {
    /// The number of the first exchange a run that shares may be given.
    from: u64,
    /// Of those from it on, in how many the owner said nothing.
    #[serde(default, skip_serializing_if = "is_none")]
    blank: u64,
}

/// Whether there are none: as serde asks it.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde gives a field by reference"
)]
const fn is_none(count: &u64) -> bool {
    *count == 0
}

impl GivenFrom {
    /// Nothing until now: only what's said from here on, beside `index`.
    const fn now(index: &Index) -> Self {
        Self {
            from: index.next,
            blank: 0,
        }
    }

    /// What `noted` says beside `index`. In a conversation with nothing in it
    /// there's nothing older to keep back, whatever an earlier one had. One
    /// past the next exchange was noted for one that was never kept: none of
    /// what's there is given, and what's said from here on is.
    fn beside(noted: Option<Self>, index: &Index) -> Self {
        match noted {
            Some(noted) if says_any(index) && noted.from <= index.next => noted,
            _ => Self::now(index),
        }
    }
}

impl ConversationStore<'_> {
    /// What the entry says: none when it isn't there, and, which the log says,
    /// when it never will read.
    ///
    /// # Errors
    ///
    /// Why it can't be read, when that may pass.
    fn given_from(vault: &Entries<'_>) -> Result<Option<GivenFrom>, String> {
        let read = Self::read_json::<GivenFrom>(vault, GIVEN)?;
        Ok(read.and_then(|from| {
            from.inspect_err(|error| {
                tracing::error!(%error, "from where on a side chat's runs are given it can't be read: nothing said in it before is given");
            })
            .ok()
        }))
    }

    /// How much was said in this chat, a side one, since a run that shares is
    /// given it. None of it, when that can't be told.
    #[must_use]
    pub fn given(&self) -> Fresh {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let read = self.vault().and_then(|vault| {
            let index = Self::index_or_new(&vault)?;
            let from = GivenFrom::beside(Self::given_from(&vault)?, &index);
            Ok(Fresh {
                exchanges: index.next.saturating_sub(from.from),
                blank: from.blank,
            })
        });
        read.unwrap_or_else(|error| {
            tracing::error!(%error, "how much of a side chat its run may be given can't be told: it's given none of it");
            Fresh::default()
        })
    }

    /// Whether exchange `number` of the chat, which `index` holds, is one a run
    /// that shares may be given, the store locked: none of a side chat's from
    /// before it shared again.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub(super) fn may_give(
        &self,
        vault: &Entries<'_>,
        index: &Index,
        number: u64,
    ) -> Result<bool, String> {
        if self.side.is_none() {
            return Ok(true);
        }
        let noted = Self::read_whole::<GivenFrom>(vault, GIVEN)?;
        Ok(number >= GivenFrom::beside(noted, index).from)
    }

    /// Notes, before the exchange is kept in which the owner said `user`, from
    /// where on a run that shares is given this chat, a side one: past that
    /// exchange, when its run was kept `apart`. Nothing when `current` says,
    /// with the store locked, that its conversation isn't the chat's any more.
    ///
    /// # Errors
    ///
    /// Why it can't be noted: then the exchange isn't to be kept.
    pub fn note_given(
        &self,
        current: impl FnOnce() -> bool,
        apart: bool,
        user: &str,
    ) -> Result<(), String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !current() {
            return Ok(());
        }
        let vault = self.vault()?;
        let index = Self::index_or_new(&vault)?;
        let noted = Self::given_from(&vault)?;
        let had = GivenFrom::beside(noted, &index);
        let from = if apart {
            GivenFrom {
                from: index.next.saturating_add(1),
                blank: 0,
            }
        } else {
            GivenFrom {
                blank: had.blank.saturating_add(blank(user)),
                ..had
            }
        };
        if noted == Some(from) {
            return Ok(());
        }
        Self::write_json(&vault, GIVEN, &from)
    }

    /// Has what's noted go on beside an index whose next number is `next`, in
    /// place of `index`: the same exchanges are given as before. Called before
    /// that index is written, so a stop between the two leaves it further on, as
    /// does moving it once more then: less is given, never more.
    ///
    /// # Errors
    ///
    /// Why it can't be read now, or written.
    pub(super) fn move_given(vault: &Entries<'_>, index: &Index, next: u64) -> Result<(), String> {
        // One that never reads gives nothing older already.
        let Some(Ok(given)) = Self::read_json::<GivenFrom>(vault, GIVEN)? else {
            return Ok(());
        };
        let on = next.saturating_sub(index.next);
        let given = GivenFrom {
            from: given.from.saturating_add(on),
            ..given
        };
        Self::write_json(vault, GIVEN, &given)
    }

    /// Holds what's noted for the first exchange of a conversation to the
    /// number it's about to be kept with, beside `index`. With no index there
    /// yet, what tells that number may have gone on since it was noted: then a
    /// run that shares isn't given that exchange, as its run may have been kept
    /// apart.
    ///
    /// # Errors
    ///
    /// Why it can't be read now, or written: the exchange isn't to be kept.
    pub(super) fn given_begins(vault: &Entries<'_>, index: &Index) -> Result<(), String> {
        if says_any(index) {
            return Ok(());
        }
        match Self::read_json::<GivenFrom>(vault, GIVEN)? {
            Some(Ok(given)) if given.from < index.next => {
                let from = index.next.saturating_add(1);
                Self::write_json(vault, GIVEN, &GivenFrom { from, blank: 0 })
            }
            _ => Ok(()),
        }
    }

    /// From here on a run that shares is given this chat, a side one: nothing
    /// that was said in it until now, nor what its runs did. The text stays.
    /// Whether there was any of it: said in its open conversation, or left by
    /// a run that stopped or failed before it answered.
    ///
    /// # Errors
    ///
    /// Why it can't be noted: then the chat isn't to share.
    pub fn start_afresh(&self) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let index = Self::index_or_new(&vault)?;
        Self::write_json(&vault, GIVEN, &GivenFrom::now(&index))?;
        let mut any = says_any(&index);
        // What the next run would continue. One that can't be read already
        // says that no run is given any.
        if let Some(Ok(mut carried)) = Self::read_json::<Carried>(&vault, CARRIED)? {
            for record in &mut carried.records {
                record.apart = true;
                any = true;
            }
            Self::write_side(&vault, CARRIED, &carried.fitted()?)?;
        }
        if let Some(Ok(mut left)) = Self::read_json::<Interrupted>(&vault, INTERRUPTED)? {
            left.record.apart = true;
            any = true;
            Self::write_json(&vault, INTERRUPTED, &left)?;
        }
        // And of the run at work: should Hatchling stop before that has, this
        // is what it left.
        if let Some(Ok(mut note)) = Self::read_json::<Note>(&vault, IN_FLIGHT)? {
            note.record.apart = true;
            Self::write_json(&vault, IN_FLIGHT, &note)?;
        }
        // Nor what schedules told the owner there (#1494).
        any |= Self::set_said_aside(&vault)?;
        Ok(any)
    }
}

#[cfg(test)]
#[path = "conversation_given_tests.rs"]
mod tests;
