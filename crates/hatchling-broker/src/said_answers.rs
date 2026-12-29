//! What the agent answered in one chat, given to a search in another (#1494).
//!
//! The owner asks in one chat for what the agent suggested in another. Their
//! own message there is found ([`crate::said_search`]), and doesn't say it. So
//! beside such a message comes a piece of its answer
//! ([`crate::conversation_store::answers`]).
//!
//! - **Only for a message the run finds by its own chat** ([`Finds`]): both
//!   chats share. None comes through a chat the owner picked for a separate
//!   one, as an answer may recite what all the others share. None comes from
//!   the run's own chat either: it has the conversation open there, and no
//!   earlier one's answers are kept.
//! - **It's never the owner's word.** It's told apart from what they wrote,
//!   and held as a paste is ([`crate::said::hold`]), whatever it says: whose
//!   words an answer repeats isn't known here. So a memory it says waits for
//!   the owner. An answer from a conversation that read from outside marks the
//!   run as having done so ([`Answer::mark`]).
//! - **Once a search,** to the first of the messages that were answered as one.
//!   A later search may give another piece of it.
//! - **Not one from another model server** than the run's, or an unknown one,
//!   but where the run may have any message ([`Reader::may_read`]).
//! - **Not one that holds a secret of the vault's now.** All of it is looked
//!   through, before a piece is cut: a secret may stand across the cut.
//! - **At most [`MOST_ANSWERS`] a search,** [`MOST_OF_ONE`] and
//!   [`MOST_A_SEARCH`] bytes of them. They count in what a run is given of
//!   messages in all, and the messages have room first.
//! - **It's asked for again right before it's given** ([`crate::said_given`]):
//!   the owner may have forgotten what it says since, or made its chat separate.
//!
//! **No word of an answer is in a log line here.**

use hatchling_vault::OpensStores;

use crate::Config;
use crate::background_reads::Reader;
use crate::conversation_store::ConversationStore;
use crate::conversation_store::answers::{Answer, Talks};
use crate::conversation_store::said::{Message, Read};
use crate::said::InRun;
use crate::said_finds::Finds;
use crate::said_given::{Chosen, Piece};
use crate::said_rank;

/// The most answers a search gives.
pub const MOST_ANSWERS: usize = 3;

/// The most bytes of one of them.
pub const MOST_OF_ONE: usize = 800;

/// The most bytes of them all.
pub const MOST_A_SEARCH: usize = 2048;

/// The run that searches: whose settings, and its cell.
#[derive(Clone, Copy)]
pub(crate) struct Run<'a> {
    pub(crate) config: &'a Config,
    pub(crate) keys: &'a dyn OpensStores,
    pub(crate) cell: &'a str,
}

impl Run<'_> {
    /// Of all the messages `read`, what tells whose an answer is.
    pub(crate) fn talks(&self, read: &Read) -> Talks {
        let finds = Finds::to_give(self.config, self.keys);
        let here = crate::said::chat_of(self.config);
        Talks::of(read, |chat| chat != here && finds.has_chat(chat))
    }

    /// Whether it may be given what was answered to `message`, going by the
    /// chats as `finds` has them.
    fn may_have(&self, finds: &Finds, message: &Message) -> bool {
        message.chat != crate::said::chat_of(self.config) && finds.has(message)
    }
}

/// The answers found to some messages.
pub(crate) struct Looked<'m> {
    found: Vec<(&'m Message, Answer)>,
    /// Whether there may be one that isn't among them: it couldn't be read,
    /// told from another message's or checked, or it holds a secret.
    unread: bool,
}

/// What was answered to those of `messages`, the best match first, whose
/// answers `run` may be given.
pub(crate) fn look_up<'m>(
    run: Run<'_>,
    talks: &Talks,
    messages: impl Iterator<Item = &'m Message>,
) -> Looked<'m> {
    let mut looked = Looked {
        found: Vec::new(),
        unread: false,
    };
    let Some(store) = ConversationStore::of(run.config, run.keys) else {
        return looked;
    };
    let finds = Finds::to_give(run.config, run.keys);
    looked.unread = finds.is_unread();
    let endpoint = run.config.scheduler.model_endpoint.as_deref();
    let reader = Reader::at(&run.config.scheduler.owners(), endpoint);
    for message in messages.filter(|message| run.may_have(&finds, message)) {
        match store.answer_to(message, talks) {
            Ok(Some(answer)) if reader.may_read(answer.server.as_deref().unwrap_or_default()) => {
                looked.found.push((message, answer));
            }
            Ok(_) => {}
            Err(error) => {
                tracing::info!(%error, "what was answered to an earlier message can't be told: it isn't given");
                looked.unread = true;
            }
        }
    }
    let texts: Vec<&str> = looked
        .found
        .iter()
        .map(|(_, answer)| answer.text.as_str())
        .collect();
    let mut clean = crate::said_search::hold_none(&texts, |text| {
        crate::said::holds_secret(run.config, run.keys, Some(run.cell), text)
    })
    .into_iter();
    looked.found.retain(|_| {
        let clean = matches!(clean.next(), Some(Ok(true)));
        looked.unread |= !clean;
        clean
    });
    looked
}

impl<'m> Looked<'m> {
    /// Adds to `chosen` those to the messages it has, of each what best matches
    /// `query`, as far as a search and the run's `room` hold them.
    pub(crate) fn choose(self, room: &mut InRun, chosen: &mut Chosen<'m>, query: &str) {
        chosen.unread |= self.unread;
        let mut left = MOST_A_SEARCH;
        for (message, answer) in self.found {
            let beside = |(of, _): &(&Message, String)| of.id == message.id;
            // Two messages answered as one have one answer.
            let has_it = |piece: &Piece<'_>| {
                piece.message.chat == message.chat && piece.answer.number == answer.number
            };
            if !chosen.passages.iter().any(beside) || chosen.pieces.iter().any(has_it) {
                continue;
            }
            let text = piece(&answer.text, query);
            let Some(rest) = left
                .checked_sub(text.len())
                .filter(|_| chosen.pieces.len() < MOST_ANSWERS)
            else {
                chosen.more = true;
                continue;
            };
            if !room.give(&[(message.id, &text)]) {
                chosen.spent = true;
                continue;
            }
            left = rest;
            chosen.pieces.push(Piece {
                message,
                answer,
                text,
            });
        }
    }
}

/// The passage of `text` that best matches `query`, with what's around it, or
/// the start: at most [`MOST_OF_ONE`] bytes.
fn piece(text: &str, query: &str) -> String {
    let all = [said_rank::Said { text, own: true }];
    let best = said_rank::find(&all, query).into_iter().next();
    let passage = best.map_or(0..text.len(), |hit| hit.passage);
    said_rank::excerpt(text, &passage, query, MOST_OF_ONE)
}

#[cfg(test)]
#[path = "said_answers_tests.rs"]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the tests of a search's last step share its chats"
)]
pub(crate) mod tests;
