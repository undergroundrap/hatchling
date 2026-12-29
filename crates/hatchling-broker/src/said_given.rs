//! The last step of a search of the owner's messages (WO-081, #1494): what it
//! found is held, looked at once more, and given.
//!
//! The owner may delete or forget something, or make a chat separate, while a
//! search is at work. **The threat is that it's given all the same, or that a
//! piece of it stays on the disk of the chat that asked.** So:
//!
//! - **All that's written comes first.** What may be somebody else's words is
//!   held as a paste is, and the run is marked where an answer's conversation
//!   had read from outside ([`Answer::mark`]). Each is a write to the disk, and
//!   the owner may act during any of them.
//! - **Then all of it is looked at once more,** messages and answers, with the
//!   store locked once ([`ConversationStore::at_once`]). What isn't there any
//!   more isn't given, nor is what can't be told. Nor is anything of another
//!   chat, when the one that asked shares no longer or is being deleted.
//! - **What isn't given is let go of before the store is unlocked,** where this
//!   search was the first to hold it. So nothing slow comes after the look. A
//!   mark stays: it only makes the run's words count for less.
//! - **One search at a time takes this step** ([`one_at_a_time`]): what one
//!   lets go of, another may be giving.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::chat_picks::Reads;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::answers::{Answer, AtOnce, Talks};
use crate::conversation_store::said::Message;
use crate::said_answers::Run;
use crate::said_finds::Finds;
use crate::said_rank;

static STEP: Mutex<()> = Mutex::new(());

/// Taken before what fits the run is chosen, and kept until it's given.
pub(crate) fn one_at_a_time() -> MutexGuard<'static, ()> {
    STEP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A piece of what was answered to a message.
pub(crate) struct Piece<'m> {
    pub(crate) message: &'m Message,
    pub(crate) answer: Answer,
    pub(crate) text: String,
}

/// What a search chose to give, within its bounds.
#[derive(Default)]
pub(crate) struct Chosen<'m> {
    /// The passages, each with its message, the newest first.
    pub(crate) passages: Vec<(&'m Message, String)>,
    /// The pieces of answers to those messages, the best match's first.
    pub(crate) pieces: Vec<Piece<'m>>,
    /// Whether there may be an answer that isn't given for want of a check.
    pub(crate) unread: bool,
    /// Whether the run has no room for one more that was found.
    pub(crate) spent: bool,
    /// Whether the search hasn't.
    pub(crate) more: bool,
}

/// Gives `run` what of `chosen` is there still, and leaves the rest out of it.
/// `hold` holds words as a paste's are, and says whether they weren't yet.
///
/// # Errors
///
/// Why it can't be told what's there: then none of it is given.
pub(crate) fn give(
    run: Run<'_>,
    talks: &Talks,
    chosen: &mut Chosen<'_>,
    mut hold: impl FnMut(&str) -> bool,
) -> Result<(), String> {
    let mut new: Vec<String> = Vec::new();
    for words in chosen.held() {
        if hold(words) {
            new.push(words.to_owned());
        }
    }
    chosen.mark(run);
    let given = chosen
        .keep_what_stands(run, talks, &mut new)
        .and_then(|()| {
            let took = crate::conversation_taint::said(run.cell, |of| of.give(&chosen.numbered()));
            // It has room for as much as was chosen: one that has ended doesn't.
            (took == Some(true))
                .then_some(())
                .ok_or_else(|| String::from("the run has ended"))
        });
    if given.is_err() {
        chosen.passages.clear();
        chosen.pieces.clear();
        if let Some(store) = ConversationStore::of(run.config, run.keys) {
            store.unhold(&new);
        }
    }
    given
}

impl Chosen<'_> {
    /// What of it may be somebody else's words: a marked message's, by its
    /// mark, and every answer's, as whose words that repeats isn't known.
    fn held(&self) -> impl Iterator<Item = &str> {
        let marked = self.passages.iter().filter(|(message, _)| message.marked);
        let pieces = self.pieces.iter().map(|piece| &piece.text);
        marked
            .map(|(_, text)| text)
            .chain(pieces)
            .map(|text| text.trim_matches(said_rank::REST))
    }

    /// Each text of it, with the number of its message.
    fn numbered(&self) -> Vec<(u64, &str)> {
        let passages = self.passages.iter().map(|(of, text)| (of.id, text));
        let pieces = self.pieces.iter().map(|of| (of.message.id, &of.text));
        passages
            .chain(pieces)
            .map(|(id, text)| (id, text.as_str()))
            .collect()
    }

    /// Marks `run` as what it's about to be given says: one that can't be is
    /// given none of it.
    fn mark(&mut self, run: Run<'_>) {
        // Its run may have been told of a skill, and that isn't noted there.
        if !self.pieces.is_empty()
            && crate::chat_run::resumes_told(crate::conversation_taint::held_described().as_deref())
        {
            crate::conversation_taint::told_earlier(run.cell);
        }
        let unread = &mut self.unread;
        self.pieces.retain(|piece| {
            let marked = piece.answer.mark(run.config, run.keys, run.cell);
            if let Err(error) = &marked {
                tracing::warn!(%error, "what was answered to an earlier message can't be given");
                *unread = true;
            }
            marked.is_ok()
        });
    }

    /// Leaves out what `run` may not be given any more, and lets go of what of
    /// `new`, the words held for it, that takes along.
    ///
    /// # Errors
    ///
    /// Why that can't be told of the messages.
    fn keep_what_stands(
        &mut self,
        run: Run<'_>,
        talks: &Talks,
        new: &mut Vec<String>,
    ) -> Result<(), String> {
        let store = ConversationStore::of(run.config, run.keys)
            .ok_or_else(|| String::from("there's no store of them"))?;
        let ids: Vec<u64> = self
            .passages
            .iter()
            .map(|(message, _)| message.id)
            .collect();
        let asked: Vec<&Message> = self.pieces.iter().map(|piece| piece.message).collect();
        store.at_once(&ids, &asked, talks, |now| {
            self.leave_out(run, now);
            let is_given = |words: &String| self.held().any(|held| held == words);
            let (given, goes) = std::mem::take(new).into_iter().partition(is_given);
            *new = given;
            goes
        })
    }

    /// Leaves out what isn't there `now`, or not for `run`.
    fn leave_out(&mut self, run: Run<'_>, now: AtOnce) {
        let reads = Reads::by_list(run.config, |_| now.chats.clone());
        let finds = Finds::given_by(run.config, Some(now.chats));
        self.unread |= finds.is_unread() || reads.is_unread();
        let there = crate::said_search::those(&finds, &reads, now.messages);
        self.passages.retain(|(message, _)| there.contains(message));
        let mut answers = now.answers.into_iter();
        let unread = &mut self.unread;
        self.pieces.retain(|piece| {
            let answer = answers.next();
            // Whoever may not have the message isn't told of its answer either.
            if !there.contains(piece.message) {
                return false;
            }
            match answer {
                Some(Ok(Some(now))) if now == piece.answer => true,
                // Deleted, or forgotten.
                Some(Ok(None)) => false,
                // It has read from outside since, say.
                Some(Ok(Some(_))) | None => {
                    *unread = true;
                    false
                }
                Some(Err(error)) => {
                    tracing::warn!(%error, "what was answered to an earlier message can't be told again: it isn't given");
                    *unread = true;
                    false
                }
            }
        });
    }
}

#[cfg(test)]
#[path = "said_given_tests.rs"]
mod tests;
