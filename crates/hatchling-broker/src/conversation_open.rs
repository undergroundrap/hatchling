//! Which conversation is open, and which of its exchanges are never read for
//! the owner's memory (WO-081), in an entry of its own ([`OPEN`]).
//!
//! It stands beside the conversation's index, not in it. **The threat is a
//! version from before it:** 0.13.0 refuses an index, a list of what's set
//! aside or a run's note with a field it doesn't know, and starts over
//! without it. So somebody who went back to it would have lost the open
//! conversation, and what waited to be read. It never opens this entry.
//!
//! - **What the owner deleted is noted here** ([`Open::skips`]): an exchange
//!   the open conversation still holds, of which a message went, isn't read
//!   by the memory loop, nor set aside for it. One set aside already is
//!   taken out at once, so nothing depends on this entry to keep it out.
//! - **Two entries, so a stop may come between the writes.** The index is
//!   still the one write that starts a conversation. This entry is written
//!   before it, and says both which conversation is open and which one
//!   begins ([`Open::begins`]); the index tells the two apart
//!   ([`Open::beside`]). So a stop before the index leaves the last
//!   conversation open, one after it the new one, and what the owner writes
//!   is counted where they wrote it either way.
//! - **Another version may have kept exchanges, or started a conversation,
//!   since.** Then the index isn't the one this entry was written beside:
//!   which conversation is open is counted anew, past each a message is kept
//!   of, and what was deleted still is.
//! - **Each chat has its own** (WO-078), beside its own index: what's deleted
//!   in one says nothing of another's exchanges, or of which conversation is
//!   open there.
//! - **One that's lost closes.** It's lost when it doesn't open or decode,
//!   or isn't there though it was once ([`NOTED`]). That a message is kept
//!   doesn't say so: it may be another chat's. Nobody can tell then what they
//!   deleted, so no exchange there is by then is read ([`Open::shut`]), and
//!   no later write makes it "nothing was deleted". Those after are read:
//!   that ends by itself.
//! - **One that can't be read for now** is an error, and nothing is read.
//! - **Until a deletion of all is finished** ([`super::going`]), no exchange
//!   it covers is read, whatever this entry says.

use serde::{Deserialize, Serialize};

use super::{ConversationStore, Entries, IN_FLIGHT, Index};
use crate::in_flight::Note;

/// The entry. Not one of the pages: it has no number.
pub(super) const OPEN: &str = "said-open";

/// The entry that says this one was ever written: what's in it says nothing.
pub(super) const NOTED: &str = "said-noted";

/// Which of its chat's conversations the one open is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Talk {
    /// Its number, one past the last one's.
    pub(super) number: u64,
    /// The number its first exchange has, so what's set aside of it for the
    /// memory loop can be told from the last one's: none when that isn't
    /// known, as of one begun before messages were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) from: Option<u64>,
    /// The last one the owner deleted what they wrote in: a message of it
    /// that comes later isn't kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) gone: Option<u64>,
}

/// What the index can't say of the conversation open now.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Open {
    /// Which one it is: none until a message is kept of it, when that has to
    /// be counted first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) talk: Option<Talk>,
    /// The index it was written beside: its next number, and how many
    /// exchanges it holds.
    next: u64,
    kept: u64,
    /// The conversation being started, if one is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    begins: Option<Talk>,
    /// The numbers of its exchanges a message of which the owner deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gone: Vec<u64>,
    /// No exchange with a lower number is read: what was deleted of them
    /// can't be told any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shut: Option<u64>,
    /// The run at work of which the owner deleted a message: its exchange
    /// has no number yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<String>,
}

impl Open {
    /// Beside `index`, when nothing was noted yet.
    pub(super) fn of(index: &Index) -> Self {
        Self {
            next: index.next,
            kept: index.kept,
            ..Self::default()
        }
    }

    /// Whether the memory loop never reads exchange `number`.
    pub(super) fn skips(&self, number: u64) -> bool {
        self.shut.is_some_and(|shut| number < shut) || self.gone.contains(&number)
    }

    /// The memory loop never reads exchange `number`: whether that's new.
    pub(super) fn skip(&mut self, number: u64) -> bool {
        let new = !self.skips(number);
        if new {
            self.gone.push(number);
        }
        new
    }

    /// Nor the exchange the run `run` will make: whether that's new.
    pub(super) fn skip_run(&mut self, run: &str) -> bool {
        let new = self.run.as_deref() != Some(run);
        self.run = Some(run.to_owned());
        new
    }

    /// Nor any numbered below `number`: whether that's new.
    pub(super) fn shut_below(&mut self, number: u64) -> bool {
        let new = self.shut.is_none_or(|shut| shut < number);
        self.shut = self.shut.max(Some(number));
        new
    }

    /// What it says beside `index`, which may have been written since.
    fn beside(mut self, index: &Index) -> Self {
        let begun = self
            .begins
            .take()
            .filter(|talk| index.kept == 0 && talk.from == Some(index.next));
        // One exchange more was noted here, and never got into the index.
        let ahead = index.next.checked_add(1) == Some(self.next)
            && self.kept <= index.kept.saturating_add(1);
        let same = self.next == index.next && self.kept == index.kept;
        if begun.is_some() || !(same || ahead) {
            self.talk = begun;
        }
        // A number no exchange has yet was given to none.
        self.gone.retain(|number| *number < index.next);
        self.next = index.next;
        self.kept = index.kept;
        self
    }

    /// Beside the index its newest exchange is kept with, which the run `run`
    /// made: that has `next` and `kept`.
    pub(super) fn with_newest(mut self, run: Option<&str>, next: u64, kept: u64) -> Self {
        if run.is_some() && self.run.as_deref() == run {
            self.gone.push(self.next);
            self.run = None;
        }
        self.next = next;
        self.kept = kept;
        self
    }

    /// The conversation `talk` is being started.
    pub(super) const fn beginning(mut self, talk: Talk) -> Self {
        self.begins = Some(talk);
        self
    }
}

impl ConversationStore<'_> {
    /// What's noted beside `index`, the store locked: none when nothing ever
    /// was. What a deletion of all that isn't finished covers is passed over
    /// too ([`super::going`]). Changes nothing.
    ///
    /// # Errors
    ///
    /// Why it can't be read, when that may pass.
    pub(super) fn open_beside(
        &self,
        vault: &Entries<'_>,
        index: &Index,
    ) -> Result<Option<Open>, String> {
        let noted = self.noted_beside(vault, index)?;
        let Some(going) = Self::going(vault)? else {
            return Ok(noted);
        };
        let mut open = noted.unwrap_or_else(|| Open::of(index));
        open.shut_below(match going.exchanges {
            Some(end) => end,
            None => Self::next_unkept(vault, index)?,
        });
        Ok(Some(open))
    }

    /// Past each exchange there is beside `index`, and the one a run at work
    /// will make, which has the next number.
    fn next_unkept(vault: &Entries<'_>, index: &Index) -> Result<u64, String> {
        let at_work = Self::read_json::<Note>(vault, IN_FLIGHT)?.is_some();
        Ok(index.next.saturating_add(u64::from(at_work)))
    }

    /// What the entry says beside `index`. One that's lost is as [`Open`]'s
    /// doc says each time it's read, until it's written again.
    pub(super) fn noted_beside(
        &self,
        vault: &Entries<'_>,
        index: &Index,
    ) -> Result<Option<Open>, String> {
        let error = match Self::read_json::<Open>(vault, OPEN)? {
            Some(Ok(open)) => return Ok(Some(open.beside(index))),
            None if !self.ever_noted(vault)? => return Ok(None),
            None => String::from("it isn't there"),
            Some(Err(error)) => error,
        };
        tracing::warn!(%error, "what the owner deleted of the open conversation can't be told: what they said in it until now isn't read for their memory");
        Ok(Some(Open {
            shut: Some(Self::next_unkept(vault, index)?),
            ..Open::of(index)
        }))
    }

    /// Whether anything was ever noted of the chat's conversations.
    fn ever_noted(&self, vault: &Entries<'_>) -> Result<bool, String> {
        let names = crate::vault_access::stored_names(self.root)
            .map_err(|_| String::from("the conversation's entries can't be listed"))?;
        Ok(names.contains(&vault.raw(NOTED)))
    }

    /// Notes `open`, the store locked.
    ///
    /// # Errors
    ///
    /// Why it can't be.
    pub(super) fn write_open(&self, vault: &Entries<'_>, open: &Open) -> Result<(), String> {
        // First, so that this entry gone later is known to be lost.
        if !self.ever_noted(vault)? {
            Self::write(vault, NOTED, b"noted".to_vec())?;
        }
        Self::write_json(vault, OPEN, open)
    }

    /// Takes out of what's set aside for the memory loop each exchange
    /// `open` has as deleted, and out of `open` each the conversation holds
    /// no longer.
    ///
    /// None is set aside here: a version from before this may have, not
    /// knowing that it was deleted.
    ///
    /// # Errors
    ///
    /// Why it can't: `open` is then as it was.
    pub(super) fn drop_deleted(vault: &Entries<'_>, open: &mut Open) -> Result<(), String> {
        if open.gone.is_empty() {
            return Ok(());
        }
        Self::let_go_aside(vault, |held, _| open.gone.contains(&held.number()))?;
        let first = open.next.saturating_sub(open.kept);
        open.gone.retain(|number| *number >= first);
        Ok(())
    }
}

#[cfg(test)]
#[path = "conversation_open_tests.rs"]
mod tests;
