//! What the owner said in the open conversation that no answer is kept to,
//! and where it stood (#1271).
//!
//! A run the owner stopped, or one a restart cut off, leaves no exchange. What
//! it was given was shown until something else was answered, and at the start
//! after that the chat read as if it had never been asked. The owner's
//! messages are kept in an entry of their own ([`super::said`]), so what's
//! missing is found there, and nothing more is stored: one the owner deletes
//! is gone from here too.
//!
//! - **It's told by what's kept, so it says no more than that:** the owner
//!   reads that no answer *was kept*, which also holds for one that couldn't
//!   be.
//! - **When it can't be told, nothing is shown.** An exchange that no message
//!   is found of, since that one held a secret or was deleted, may be the
//!   answer to one beside it. Nor is it known what "Keep going." went on
//!   with. So no message is shown there.
//! - **Nor before the first exchange that's left,** unless none ever went:
//!   what stood there may have been answered in one that did.

use super::open::{Open, Talk};
use super::said::{MAIN, Message};
use super::{ConversationStore, Index, STORE};
use crate::chat_run::KEEP_GOING_TEXT;
use hatchling_core::conversation::Conversation;
use std::collections::BTreeSet;
use std::sync::PoisonError;

/// What the app shows above a message no answer is kept to.
pub const NO_ANSWER_KEPT: &str = "No answer to the message below was kept, so the agent may not know of it. Send it again if you still want it.";

/// [`NO_ANSWER_KEPT`], for several.
pub const NO_ANSWER_KEPT_ALL: &str = "No answer to the messages below was kept, so the agent may not know of them. Send them again if you still want them.";

/// The bytes of the owner's newest messages looked through: more than a
/// conversation holds of them, beside another chat's.
const LOOKED_AT: usize = 512 * 1024;

/// The most paragraphs that are held against another: past it, nothing is
/// shown.
const MOST_STEPS: usize = 4_000_000;

/// A message no answer is kept to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    /// How many stand before it, of what the owner said earlier and of the
    /// exchanges together.
    pub(super) after: usize,
    /// What it says.
    pub(super) said: String,
}

/// Whether the owner's words `said` are, or begin with, the press of "Keep
/// going.": it went on with something before it, and doesn't say with what.
fn goes_on(said: &str) -> bool {
    paragraphs(said).first() == Some(&KEEP_GOING_TEXT)
}

/// Whether `message` stands in one of `spare`, what the owner said in those
/// that no message was found in: a longer one said twice can have taken the
/// place of those between.
fn stands_in(message: &Message, spare: &[&str]) -> bool {
    let parts = paragraphs(message.start());
    let cut = message.cut.is_some();
    spare.iter().any(|said| {
        let there: Vec<(usize, &str)> =
            paragraphs(said).into_iter().map(|part| (0, part)).collect();
        (0..there.len()).any(|at| {
            there
                .get(at..)
                .is_some_and(|rest| begins(rest, &parts, cut))
        })
    })
}

/// The paragraphs of `text`. A run is given several messages with an empty
/// line between, so each of them is some of its paragraphs.
fn paragraphs(text: &str) -> Vec<&str> {
    let each = text.split("\n\n").map(str::trim);
    each.filter(|part| !part.is_empty()).collect()
}

/// Whether `said`, a message's paragraphs, begin `there`: the last one's start
/// alone when the message was `cut` after it.
fn begins(there: &[(usize, &str)], said: &[&str], cut: bool) -> bool {
    let Some(((of, last), whole)) = there.get(..said.len()).and_then(<[_]>::split_last) else {
        return false;
    };
    let Some((end, start)) = said.split_last() else {
        return false;
    };
    let same = whole.iter().map(|(_, part)| part).eq(start);
    same && whole.iter().all(|(at, _)| at == of) && (last == end || (cut && last.starts_with(end)))
}

/// Which of `kept`, what the owner said in each exchange, each of `messages`
/// is in: so that as much of `kept` as can be is found, in the order both
/// stand in. Of two with the same words the later one, since one that wasn't
/// answered is sent again. None when it would take too long to tell.
fn exchanges_of(messages: &[Message], kept: &[&str]) -> Option<Vec<Option<usize>>> {
    let there: Vec<(usize, &str)> = (0..)
        .zip(kept)
        .flat_map(|(of, said)| paragraphs(said).into_iter().map(move |part| (of, part)))
        .collect();
    let said: Vec<(Vec<&str>, bool)> = messages
        .iter()
        .map(|message| (paragraphs(message.start()), message.cut.is_some()))
        .collect();
    let parts: usize = said.iter().map(|(parts, _)| parts.len()).sum();
    if parts.saturating_mul(there.len()) > MOST_STEPS {
        return None;
    }
    let at = |row: &[usize], place: usize| row.get(place).copied().unwrap_or_default();
    let fits = |(parts, cut): &(Vec<&str>, bool), place: usize| {
        there
            .get(place..)
            .is_some_and(|rest| begins(rest, parts, *cut))
    };
    // How many paragraphs the messages from one on can be found in, from a
    // paragraph on: a row for each message, the last one's first. Counted in
    // messages, one that ends as another does would take that one's place.
    let mut most: Vec<Vec<usize>> = vec![Vec::new()];
    for message in said.iter().rev() {
        let after = most.last().cloned().unwrap_or_default();
        let mut row = vec![0];
        for place in (0..there.len()).rev() {
            let found = if fits(message, place) {
                at(&after, place + message.0.len()) + message.0.len()
            } else {
                0
            };
            let next = row.last().copied().unwrap_or_default();
            row.push(found.max(next).max(at(&after, place)));
        }
        row.reverse();
        most.push(row);
    }
    most.reverse();
    let mut from = 0;
    let rows = most.iter().zip(most.iter().skip(1));
    let found = said.iter().zip(rows).map(|(message, (row, after))| {
        let can = at(row, from);
        if at(after, from) == can {
            return None;
        }
        let place = (from..there.len()).find(|place| {
            let parts = message.0.len();
            fits(message, *place) && at(after, place + parts) + parts == can
        })?;
        from = place + message.0.len();
        there.get(place).map(|(of, _)| *of)
    });
    Some(found.collect())
}

/// Those of `messages`, the open conversation's, that none of `kept` answers,
/// each where it stood: `kept` is what the owner said in each exchange that's
/// left, `shown` what stands after them as it is, and `all` whether `kept` is
/// every one there was.
fn places(messages: &[Message], kept: &[&str], shown: &[&str], all: bool) -> Vec<Place> {
    let there = [kept, shown].concat();
    let Some(found) = exchanges_of(messages, &there) else {
        tracing::info!("the conversation is too long to tell which messages have no answer kept");
        return Vec::new();
    };
    let named: BTreeSet<usize> = found.iter().flatten().copied().collect();
    let unknown = |at: usize| {
        let said = kept.get(at).copied().unwrap_or_default();
        !named.contains(&at) && !said.trim().is_empty()
    };
    let spare: Vec<&str> = (0..)
        .zip(&there)
        .filter_map(|(at, said)| (!named.contains(&at)).then_some(*said))
        .collect();
    let mut before = None;
    let mut left = Vec::new();
    for (at, message) in messages.iter().enumerate() {
        if let Some(of) = found.get(at).copied().flatten() {
            before = Some(of);
            continue;
        }
        let next = found.iter().skip(at).flatten().next().copied();
        let after = next.unwrap_or(kept.len()).min(kept.len());
        let from = before.map_or(0, |of: usize| of + 1);
        let unsure = (from..after).any(unknown)
            || kept.get(after).is_some_and(|said| goes_on(said))
            || stands_in(message, &spare);
        if (all || before.is_some()) && !unsure {
            left.push(Place {
                after,
                said: message.text.clone(),
            });
        }
    }
    left
}

impl ConversationStore<'_> {
    /// The owner's messages in the open conversation, `kept`, that no answer
    /// is kept to: without those of `shown`, which stand at its end already, in
    /// the order they were said. None, and why is logged, when they can't be read.
    pub(super) fn unanswered(&self, kept: &Conversation, shown: &[&str]) -> Vec<Place> {
        self.unanswered_in(kept, shown)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "the messages no answer was kept to can't be told: they aren't shown");
                Vec::new()
            })
    }

    /// The owner's messages in the open conversation that were said in a call:
    /// the app shows them so again after a restart. None, and why is logged,
    /// when they can't be read.
    pub(super) fn spoken(&self) -> Vec<Message> {
        let sent = self.sent_in_open().unwrap_or_else(|error| {
            tracing::warn!(%error, "which messages were said in a call can't be told: none is shown so");
            None
        });
        let mut messages = sent.map_or_else(Vec::new, |(_, _, messages)| messages);
        messages.retain(|message| message.spoken);
        messages
    }

    fn unanswered_in(&self, kept: &Conversation, shown: &[&str]) -> Result<Vec<Place>, String> {
        let Some((index, talk, messages)) = self.sent_in_open()? else {
            return Ok(Vec::new());
        };
        let whole = kept.exchanges.iter().map(|exchange| exchange.user.as_str());
        let said: Vec<&str> = kept
            .earlier
            .iter()
            .map(String::as_str)
            .chain(whole)
            .collect();
        // Where the chat's first one began isn't noted: with the store itself.
        let made = index.next.checked_sub(talk.from.unwrap_or_default());
        let all = made.is_some_and(|made| u64::try_from(said.len()) == Ok(made));
        Ok(places(&messages, &said, shown, all))
    }

    /// The owner's messages sent in the open conversation, the newest of them,
    /// with its index and which one it is: none when that was never noted.
    fn sent_in_open(&self) -> Result<Option<(Index, Talk, Vec<Message>)>, String> {
        let (index, open) = {
            let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
            let vault = self.vault()?;
            let index = Self::index_or_new(&vault)?;
            let open: Option<Open> = self.open_beside(&vault, &index)?;
            (index, open)
        };
        let Some(talk) = open.and_then(|open| open.talk) else {
            return Ok(None);
        };
        let owners = self.said();
        let chat = self.side.as_deref().unwrap_or(MAIN);
        let mut messages = owners.read_before(u64::MAX, LOOKED_AT)?.messages;
        messages.retain(|message| {
            message.chat == chat
                && message.conversation == talk.number
                && !message.start().trim().is_empty()
        });
        let messages = owners.still_wanted(messages)?;
        Ok(Some((index, talk, messages)))
    }
}

#[cfg(test)]
#[path = "conversation_unanswered_tests.rs"]
pub(super) mod tests;
