//! What a run of the memory loop made of each of the owner's messages
//! (WO-081), as the broker works it out: from what it handed back, never from
//! what its cell says of it.
//!
//! - **Counted for the owner's page** ([`LoopAnswers`]): how many messages
//!   something was found in, and why nothing was in the others.
//! - **One it didn't answer for is read again, once,** the next night
//!   ([`crate::memory_apply::LoopState::tonight`]), and after that counted as
//!   not answered for. No claim rests on it, so nothing is found in it twice.
//! - **What was left out is listed** ([`Left`]): when the owner said it, why,
//!   and the number of the message, so the page can show them their own words.
//!   No word of a message is here, nor in what's kept of a run, nor in a log.

use std::collections::{BTreeMap, BTreeSet};

use hatchling_core::memory_answers::{Account, Answered, Why};
use hatchling_core::memory_loop::LoopClaim;
use hatchling_core::seat::{Claim as _, Handle};
use hatchling_core::ui::{LoopAnswers, LoopLeft, LoopLeftWhy};

use crate::conversation_store::said::{MAIN, Message};
use crate::memory_loop::{Dropped, Judged, Verdict};

/// The most entries listed of what was left out: the newest.
pub const MAX_LEFT: usize = 40;

/// The owner's kept messages of one exchange.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SentIn {
    /// Those that say what was said in it: another that says the same is among
    /// them, whenever it was sent.
    pub messages: Vec<Message>,
    /// The numbers of those that were sent in it, one for each thing said.
    pub own: BTreeSet<u64>,
    /// Whether they're all of what the owner said in it, each kept whole. One
    /// that held a secret isn't kept, nor one sent while keeping was off.
    /// "Keep going." isn't either: the owner pressed a button.
    pub whole: bool,
    /// The run that answered it, when that's known (#1511).
    pub run: Option<String>,
}

impl SentIn {
    /// Those that were sent in it, the oldest first.
    #[must_use]
    pub fn its_own(&self) -> impl DoubleEndedIterator<Item = &Message> {
        self.messages
            .iter()
            .filter(|message| self.own.contains(&message.id))
    }

    /// Whether `words`, taken from it, were said in a call: by the messages
    /// they stand in, or, where they stand in none, by any of them.
    #[must_use]
    pub fn in_call(&self, words: &str) -> bool {
        let has = |message: &&Message| message.text.contains(words);
        let none_has = !self.its_own().any(|message| has(&message));
        self.its_own()
            .any(|message| message.spoken && (none_has || has(&message)))
    }
}

/// Those of each exchange a run was given, by its number. None at all when
/// they can't be read.
pub type Sent = Option<BTreeMap<u64, SentIn>>;

/// The messages of `kept` that each exchange of `there` is made of, by its
/// number, with all the owner said in it.
///
/// Two may say the same thing. The later one's message is then the later: so
/// the newest exchange is looked at first, and an older one's own messages
/// stand before any of its.
#[must_use]
pub fn sent_of(there: &BTreeMap<u64, &str>, kept: &[Message]) -> BTreeMap<u64, SentIn> {
    let mut before = u64::MAX;
    let mut of = BTreeMap::new();
    for (number, said) in there.iter().rev() {
        let sent = sent_before(said, kept, before);
        before = sent.own.first().copied().unwrap_or(before);
        of.insert(*number, sent);
    }
    of
}

/// The messages of `kept` that `said`, all the owner said in the newest
/// exchange of the main chat, is made of.
#[must_use]
pub fn sent_in(said: &str, kept: &[Message]) -> SentIn {
    sent_before(said, kept, u64::MAX)
}

/// Those that `said` is made of, its own being numbered below `before`.
fn sent_before(said: &str, kept: &[Message], before: u64) -> SentIn {
    let messages: Vec<Message> = kept
        .iter()
        .filter(|message| message.chat == MAIN && message.is_in(said))
        .cloned()
        .collect();
    // Of those that say the same, the newest.
    let own: BTreeMap<&str, u64> = messages
        .iter()
        .filter(|message| message.id < before)
        .map(|message| (message.text.as_str(), message.id))
        .collect();
    let own = own.into_values().collect();
    let covered: BTreeSet<(usize, usize)> = messages
        .iter()
        .filter(|message| message.cut.is_none())
        .flat_map(|message| {
            said.match_indices(message.text.as_str())
                .map(|(at, text)| (at, at.saturating_add(text.len())))
        })
        .chain(pressed(said))
        .collect();
    let whole = said.char_indices().all(|(here, c)| {
        c.is_whitespace()
            || covered
                .iter()
                .any(|(from, to)| (*from..*to).contains(&here))
    });
    SentIn {
        messages,
        own,
        whole,
        run: None,
    }
}

/// Where the text the app sends for "Keep going" stands in `said`, as a whole
/// message, exactly.
fn pressed(said: &str) -> impl Iterator<Item = (usize, usize)> {
    said.match_indices(crate::chat_run::KEEP_GOING_TEXT)
        .map(|(at, text)| (at, at.saturating_add(text.len())))
        .filter(|(from, to)| {
            let before = said.get(..*from).unwrap_or_default();
            let after = said.get(*to..).unwrap_or_default();
            (before.is_empty() || before.ends_with("\n\n"))
                && (after.is_empty() || after.starts_with("\n\n"))
        })
}

/// What the owner said that a run wasn't given as theirs, or not all of: since
/// a wish it found, that may have changed it.
#[derive(Clone, Default)]
pub struct Unheard {
    /// What each exchange says, by its number.
    exchanges: BTreeMap<u64, String>,
    /// The messages kept of none the run was given.
    messages: Vec<Message>,
    /// Whether some of what they said can't be read.
    unread: bool,
}

impl std::fmt::Debug for Unheard {
    /// How much of it there is, never what it says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unheard")
            .field("exchanges", &self.exchanges.len())
            .field("messages", &self.messages.len())
            .field("unread", &self.unread)
            .finish()
    }
}

impl Unheard {
    /// What stands in `there` and `kept` beside what the run was `given`:
    /// `unread` when some of either can't be read.
    #[must_use]
    pub fn beside(
        given: &BTreeMap<u64, SentIn>,
        there: &BTreeMap<u64, &str>,
        kept: &[Message],
        unread: bool,
    ) -> Self {
        let heard: BTreeSet<u64> = given
            .values()
            .flat_map(|sent| sent.own.iter().copied())
            .collect();
        Self {
            exchanges: there
                .iter()
                .filter(|(number, _)| !given.contains_key(number))
                .map(|(number, said)| (*number, (*said).to_owned()))
                .collect(),
            messages: kept
                .iter()
                .filter(|message| message.chat == MAIN && !heard.contains(&message.id))
                .cloned()
                .collect(),
            unread,
        }
    }

    /// Whether `changes` says so of anything said after message `id` of
    /// exchange `number`, or something said since can't be looked at.
    #[must_use]
    pub fn after(&self, number: u64, id: u64, changes: impl Fn(&str) -> bool) -> bool {
        let later = || self.exchanges.range(number.saturating_add(1)..);
        self.unread
            || later().any(|(_, said)| changes(said))
            || self
                .messages
                .iter()
                .filter(|said| said.id > id)
                .any(|said| {
                    changes(&said.text)
                    // Its middle was left out: only the exchange has it.
                    || (said.cut.is_some() && !later().any(|(_, whole)| said.is_in(whole)))
                })
    }
}

/// The number of the exchange `message` names: `message:chat/12-owner` is 12.
#[must_use]
pub fn exchange_of(message: &Handle) -> Option<u64> {
    let Handle::Message { id, .. } = message else {
        return None;
    };
    id.split_once('-')?.0.parse().ok()
}

/// What a run made of its messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Made {
    /// The counts.
    pub answers: LoopAnswers,
    /// Those it left out the first time: they're read again.
    pub missed: Vec<u64>,
    /// Those it left out, and why, the oldest first.
    pub left: Vec<LoopLeft>,
}

/// What `account` says of each message, `again` being those left out once
/// before, with when each was said from `sent`.
#[must_use]
pub fn made(account: &Account, judged: &[Judged], again: &[u64], sent: &Sent) -> Made {
    let mut made = Made::default();
    let mut leave = |number: Option<u64>, why: LoopLeftWhy| {
        let said = number
            .and_then(|number| sent.as_ref()?.get(&number))
            .and_then(|sent| sent.its_own().next_back());
        made.left.push(LoopLeft {
            why,
            at: said.and_then(|message| u64::try_from(message.at).ok()),
            message: said.map(|message| format!("{}{}", crate::said_search::ID, message.id)),
        });
    };
    for message in &account.messages {
        let number = exchange_of(&message.message);
        let counts = &mut made.answers;
        let count = if !message.is_answered() {
            if number.is_some_and(|number| !again.contains(&number)) {
                made.missed.extend(number);
                &mut counts.again
            } else {
                leave(number, LoopLeftWhy::Unanswered);
                &mut counts.unanswered
            }
        } else if found(message) {
            &mut counts.found
        } else {
            match message.why {
                Some(Why::AlreadyKept) => &mut counts.already_kept,
                Some(Why::OnlyThatDay) => {
                    leave(number, LoopLeftWhy::OnlyThatDay);
                    &mut counts.only_that_day
                }
                Some(Why::Guess) => {
                    leave(number, LoopLeftWhy::Guess);
                    &mut counts.guess
                }
                Some(Why::NotTheirs) => {
                    leave(number, LoopLeftWhy::NotTheirs);
                    &mut counts.not_theirs
                }
                Some(Why::Nothing) | None => &mut counts.nothing,
            }
        };
        *count = count.saturating_add(1);
        for _ in 0..message.reworded {
            leave(number, LoopLeftWhy::Unsaid);
        }
    }
    for each in judged {
        let Verdict::Drop(why) = each.verdict else {
            continue;
        };
        if let Some(why) = left_why(&each.claim, why) {
            leave(rests_on(&each.claim), why);
        }
    }
    // By when they were said, one that isn't known first.
    made.left.sort_by_key(|left| left.at);
    let over = made.left.len().saturating_sub(MAX_LEFT);
    made.left.drain(..over);
    made
}

/// Whether something was found in `message`: a claim rests on it, or it holds
/// a lasting wish, or what was taken for one.
fn found(message: &Answered) -> bool {
    message.cited || !message.wishes.is_empty() || message.reworded > 0
}

/// The exchange of the last of the owner's messages `claim` rests on.
fn rests_on(claim: &LoopClaim) -> Option<u64> {
    claim
        .cites()
        .iter()
        .filter(|cited| cited.handle.ends_with("-owner"))
        .filter_map(|cited| exchange_of(&cited.handle.parse().ok()?))
        .max()
}

/// Why `claim`, dropped for `why`, was left out, as the page says it: none for
/// a tidying, which is about a memory, not something the owner said.
const fn left_why(claim: &LoopClaim, why: Dropped) -> Option<LoopLeftWhy> {
    if !matches!(claim, LoopClaim::Keep { .. } | LoopClaim::Correct { .. }) {
        return None;
    }
    match why {
        Dropped::OutsideOnly | Dropped::NotTheOwners => Some(LoopLeftWhy::NotTheirs),
        Dropped::Unsupported => Some(LoopLeftWhy::Unsaid),
        Dropped::Refused => Some(LoopLeftWhy::Refused),
        Dropped::Secret => Some(LoopLeftWhy::Secret),
        Dropped::Unfit => Some(LoopLeftWhy::Unfit),
        // Nothing of it is missing, or it's about the memories there are.
        Dropped::AlreadyKept
        | Dropped::SaidTwice
        | Dropped::DifferentKinds
        | Dropped::Unknown
        | Dropped::LosesWords
        | Dropped::TooMany
        | Dropped::LeftForClean => None,
    }
}

#[cfg(test)]
#[path = "memory_answered_tests.rs"]
mod tests;
