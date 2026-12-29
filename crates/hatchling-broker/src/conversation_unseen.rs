//! What was said in the chat with no app there to show it (#1354), in the
//! conversation's own sealed store.
//!
//! A schedule's answer, and what Hatchling says of a schedule, go to the app's
//! stream, which is in memory: with no app open, a restart would lose them,
//! and the schedule is done with its answer by then.
//!
//! - **Kept before it's sent,** as the output gate cleared it: never what
//!   the gate took out.
//! - **Settled once a client was sent it** ([`ConversationStore::seen`]): the
//!   app, or one on the channel ingress. The hub is told which were, and
//!   the scheduler's next tick, which can open the store, settles them. A
//!   stop in between shows them as unseen again. Sent means written to the
//!   client's connection: one that dies before it reads it, with a restart
//!   before it connects again, has it among the settled ones.
//! - **An answer stays a while after that** (#1505): an open app is sent it
//!   whether or not the owner is there. The newest [`MOST_TOLD`] are kept
//!   beside, for [`TOLD_SECS`], and a restart shows them again under a
//!   notice of their own, before what no app was sent. A notice of
//!   Hatchling's own goes: it was of that moment. What the owner has
//!   forgotten takes those that say it along.
//! - **Sent all the same when it can't be kept,** as with a full disk: the
//!   broker's log says so, and then a restart may lose it.
//! - **Shown after a restart** ([`show`]), under a notice, with the time
//!   each was said.
//! - **Bounded.** At most [`MOST_UNSEEN`]: past it the oldest is let go,
//!   and the notice says how many were, but for those a client was sent
//!   after all: the stream holds more.
//! - **A new conversation the owner starts** removes them with the rest. One
//!   that starts because the conversation couldn't be read doesn't.
//!
//! - **What became of a schedule asked for in the chat is a note for its next
//!   runs** ([`ConversationStore::note_for_runs`], #1494): a notice among those
//!   told. The app has said it already, so it's shown by none of this. The
//!   notes have slots of their own there, as many, so none takes a place of an
//!   answer that a restart still has to show.
//!
//! Each chat has its own (#1494), as a schedule is answered in the chat it was
//! asked in. The chat's own answers aren't here: the conversation keeps those.

use std::collections::BTreeSet;
use std::sync::{OnceLock, PoisonError};

use hatchling_channel::LocalHub;
use hatchling_core::ui::{ChatAuthor, ChatMessage, UiEventBody};
use hatchling_scheduler::Timestamp;
use serde::{Deserialize, Serialize};

use super::{ConversationStore, Entries, On, PARTS, STORE};
use crate::api_stream::Bus;

/// The most kept.
pub const MOST_UNSEEN: usize = 32;

/// The slots they're kept in: one more, so a new one is written before the
/// oldest goes.
const UNSEEN_SLOTS: u64 = 33;

/// The entry that lists what's kept.
const LIST: &str = "unseen-list";

/// What the app shows above them.
pub const UNSEEN: &str = "Kept from before the broker restarted: what Hatchling told you that may not have reached an app.";

/// The most answers kept once an app was sent them, and the most notes for
/// runs beside them.
pub const MOST_TOLD: usize = 8;

/// How long they are, in seconds: a week.
pub const TOLD_SECS: i64 = 7 * 24 * 60 * 60;

/// The slots they're kept in, as [`UNSEEN_SLOTS`] is.
const TOLD_SLOTS: u64 = 9;

/// The end of the slots after those, which are the notes for runs: which kind
/// one is, its slot says.
const NOTE_SLOTS: u64 = 2 * TOLD_SLOTS;

/// The entry that lists them.
const TOLD_LIST: &str = "told-list";

/// What the app shows above them.
pub const TOLD: &str =
    "Before Hatchling was started again, it also told you this, in the last week:";

/// The number the notice itself is told by, once an app was sent it: what
/// was lost has been said then.
const NOTICE: u64 = u64::MAX;

/// What was kept of the main chat's when the broker started.
static AT_START: OnceLock<Unseen> = OnceLock::new();

/// One thing said in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    /// When, as the stream says it.
    pub at: String,
    /// Whether it's Hatchling's own notice, not what a run wrote.
    pub notice: bool,
    /// The run that wrote it, when one did.
    pub run: Option<String>,
    /// What was said.
    pub text: String,
    /// What the schedule was asked, when that's known (#1506): of one that was
    /// asked for, what the run that did wrote.
    #[serde(default)]
    pub asked: Option<String>,
    /// Whether it may hold words from outside the owner's own
    /// ([`crate::outside_reads`]): one kept before that was noted may.
    #[serde(default = "may")]
    pub from_outside: bool,
    /// Whether it's of another chat or another time than the runs of the one
    /// it's said in, or that isn't known: then it's shown there, and given to
    /// no run.
    #[serde(default = "may")]
    pub aside: bool,
}

impl Said {
    /// Whether it, or what the schedule was asked, `says` something.
    fn says(&self, says: impl Fn(&str) -> bool) -> bool {
        says(&self.text) || self.asked.as_deref().is_some_and(says)
    }

    /// Whether it's a note that the owner said no to a schedule.
    pub(crate) fn is_a_no(&self) -> bool {
        self.notice && crate::schedule_told::is_a_no(&self.text)
    }

    /// Whether a run of the chat it was said in may be told of it at `now`:
    /// not one said there `aside`, nor one past its week. Nor a notice of
    /// Hatchling's own that no app was sent: one among those told is a note
    /// for runs.
    fn is_for_a_run(&self, now: Timestamp) -> bool {
        !self.aside && !is_past(self, now)
    }
}

/// The chats whose schedules' words a forget reaches.
#[derive(Debug, Clone, Copy)]
pub enum ToldIn<'a> {
    /// Every one: what the owner wrote in any goes.
    Every,
    /// The main one, and each that shares what's remembered.
    Sharing,
    /// This side chat alone: what's forgotten is its own (WO-082).
    Chat(&'a str),
}

/// What isn't known may be.
const fn may() -> bool {
    true
}

/// What's kept: by number, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unseen {
    /// Each, by the number it's let go by.
    pub said: Vec<(u64, Said)>,
    /// How many older ones were let go for newer, or can't be read.
    pub lost: u64,
    /// What an app was sent already, oldest first (#1505).
    pub told: Vec<Said>,
}

/// The list of what an app was sent: each one's number and slot, oldest
/// first.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Told {
    kept: Vec<(u64, u64)>,
    /// Those no app was sent yet, as far as was known, when the owner forgot
    /// what they say: they aren't kept once one was.
    #[serde(default)]
    forgotten: Vec<u64>,
}

/// The list: each one's number and slot, oldest first.
#[derive(Debug, Serialize, Deserialize)]
struct List {
    /// Its first number: one before it was another list's.
    first: u64,
    next: u64,
    kept: Vec<(u64, u64)>,
    lost: u64,
}

impl List {
    /// An empty one, numbered from now in microseconds, so past any list
    /// before it: a number told of late never names another message.
    fn new(lost: u64) -> Self {
        let first = u64::try_from(Timestamp::now().as_microsecond()).unwrap_or(0);
        Self {
            first,
            next: first,
            kept: Vec::new(),
            lost,
        }
    }

    /// A slot nothing kept is in.
    fn free(&self) -> Option<u64> {
        (0..UNSEEN_SLOTS).find(|slot| !self.kept.iter().any(|(_, taken)| taken == slot))
    }
}

/// The entry of slot `slot`.
fn entry(slot: u64) -> String {
    format!("unseen-at-{slot}")
}

/// The entry of slot `slot` of those told.
fn told_entry(slot: u64) -> String {
    format!("told-at-{slot}")
}

/// Whether `said` is as old at `now` as one told isn't kept: one whose time
/// can't be read is.
fn is_past(said: &Said, now: Timestamp) -> bool {
    said.at.parse::<Timestamp>().map_or(true, |at| {
        now.as_second().saturating_sub(at.as_second()) >= TOLD_SECS
    })
}

impl ConversationStore<'_> {
    /// The list; a new one, every slot removed, when what's there doesn't
    /// decode: what was in them is counted as lost.
    fn unseen_list(vault: &Entries<'_>) -> Result<List, String> {
        match Self::read_json(vault, LIST)? {
            None => Ok(List::new(0)),
            Some(Ok(list)) => Ok(list),
            Some(Err(error)) => {
                tracing::warn!(%error, "what no app was sent yet can't be read: it's removed");
                let mut gone = 0_u64;
                for slot in 0..UNSEEN_SLOTS {
                    if vault.fetch(&vault.name(&entry(slot))?).is_ok() {
                        gone = gone.saturating_add(1);
                    }
                }
                let list = List::new(gone);
                Self::write_json(vault, LIST, &list)?;
                Self::empty_slots(vault)?;
                Ok(list)
            }
        }
    }

    /// Removes what's in every slot.
    fn empty_slots(vault: &Entries<'_>) -> Result<(), String> {
        (0..UNSEEN_SLOTS).try_for_each(|slot| Self::remove_side(vault, &entry(slot)))
    }

    /// Removes them all: the list first, so a stop part way leaves none
    /// named.
    pub(super) fn forget_unseen(vault: &Entries<'_>) -> Result<(), String> {
        Self::remove_side(vault, LIST)?;
        Self::empty_slots(vault)?;
        Self::remove_side(vault, TOLD_LIST)?;
        (0..NOTE_SLOTS).try_for_each(|slot| Self::remove_side(vault, &told_entry(slot)))
    }

    /// The entries, there or not, of the slots of those told that their list
    /// doesn't name: what's there of them couldn't be removed as it was let go
    /// or forgotten. With a list that doesn't read, all of them are.
    ///
    /// # Errors
    ///
    /// Why the store couldn't read the list.
    pub(super) fn told_unnamed(
        vault: &Entries<'_>,
    ) -> Result<impl Iterator<Item = String>, String> {
        let kept = Self::told_list(vault)?.kept;
        Ok((0..NOTE_SLOTS)
            .filter(move |slot| kept.iter().all(|(_, kept)| kept != slot))
            .flat_map(|slot| (0..PARTS).map(move |part| Self::part(&told_entry(slot), part))))
    }

    /// What's listed of those told: none when the list can't be read, whose
    /// slots are used again.
    fn told_list(vault: &Entries<'_>) -> Result<Told, String> {
        Ok(match Self::read_json(vault, TOLD_LIST)? {
            None => Told::default(),
            Some(Ok(list)) => list,
            Some(Err(error)) => {
                tracing::warn!(%error, "what an app was sent before can't be read: it's let go");
                Told::default()
            }
        })
    }

    /// Keeps `note`, Hatchling's own of what became of a schedule asked for in
    /// this chat, for its next runs: whether it did. The app isn't shown it.
    ///
    /// Asked for by a run of the chat's own in `conversation`, its hub's and
    /// its number, it's kept only while that's open. In a side chat, only while
    /// that's kept as it was when it was asked for, separate or not, as
    /// `asked_apart` says.
    ///
    /// # Errors
    ///
    /// Why it can't be kept.
    pub(crate) fn note_for_runs(
        &self,
        note: &Said,
        conversation: Option<(&LocalHub, u64)>,
        asked_apart: bool,
    ) -> Result<bool, String> {
        // A new conversation, a delete and a change of what's shared each hold
        // this, so none comes between the look and the write.
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        // A closed one keeps its number, and a chat may have come back since.
        if conversation
            .is_some_and(|(hub, sent_in)| hub.is_closed() || hub.conversation() != sent_in)
        {
            return Ok(false);
        }
        if let Some(id) = &self.side {
            if !Self::is_there_as(&self.install()?, id, asked_apart)? {
                return Ok(false);
            }
        }
        let vault = self.vault()?;
        // A number of the list's own, so what an app is sent never settles it.
        let mut list = Self::unseen_list(&vault)?;
        let number = list.next;
        list.next = number.saturating_add(1);
        Self::write_json(&vault, LIST, &list)?;
        Self::keep_told(&vault, number, note)?;
        Ok(true)
    }

    /// Keeps `said`, which an app was sent or is a note for runs, as `number`:
    /// past the most kept of its kind, one of that goes ([`Self::goes`]).
    fn keep_told(vault: &Entries<'_>, number: u64, said: &Said) -> Result<(), String> {
        let mut list = Self::told_list(vault)?;
        if list.kept.iter().any(|(known, _)| *known == number) || list.forgotten.contains(&number) {
            return Ok(());
        }
        let taken = |slot: &u64| list.kept.iter().any(|(_, taken)| taken == slot);
        let slots = if said.notice {
            TOLD_SLOTS..NOTE_SLOTS
        } else {
            0..TOLD_SLOTS
        };
        let slot = slots
            .clone()
            .find(|slot| !taken(slot))
            .ok_or_else(|| String::from("no slot is free for what an app was sent"))?;
        // It before the list names it, as with one no app was sent.
        Self::write_json(vault, &told_entry(slot), said)?;
        list.kept.push((number, slot));
        let of_kind = |(_, slot): &(u64, u64)| slots.contains(slot);
        let kept: Vec<(u64, u64)> = list.kept.iter().copied().filter(of_kind).collect();
        let oldest = (kept.len() > MOST_TOLD)
            .then(|| Self::goes(vault, &kept))
            .flatten();
        list.kept.retain(|one| Some(*one) != oldest);
        Self::write_json(vault, TOLD_LIST, &list)?;
        oldest.map_or(Ok(()), |(_, slot)| {
            Self::remove_side(vault, &told_entry(slot))
        })
    }

    /// Which of `kept`, all of one kind and oldest first, goes for a newer one:
    /// the oldest, but for the newest no of the last week, which the runs after
    /// it are to know of however much is asked for since.
    fn goes(vault: &Entries<'_>, kept: &[(u64, u64)]) -> Option<(u64, u64)> {
        let now = Timestamp::now();
        let is_no = |(_, slot): &(u64, u64)| {
            Self::read_whole::<Said>(vault, &told_entry(*slot))
                .is_ok_and(|said| said.is_some_and(|said| said.is_a_no() && !is_past(&said, now)))
        };
        let mut kept = kept.iter();
        let oldest = kept.next()?;
        let stays = is_no(oldest) && !kept.clone().any(is_no);
        if stays { kept.next() } else { Some(oldest) }.copied()
    }

    /// Those told that aren't past at `now`, but for those numbered in
    /// `unseen`: a stop between the two writes of [`Self::seen`] leaves one
    /// in both.
    fn told_before(
        vault: &Entries<'_>,
        unseen: &[u64],
        now: Timestamp,
    ) -> Result<Vec<Said>, String> {
        let list = Self::told_list(vault)?;
        let mut told = Vec::with_capacity(list.kept.len());
        for (number, slot) in &list.kept {
            match Self::read_whole::<Said>(vault, &told_entry(*slot)) {
                Ok(Some(said)) if !unseen.contains(number) && !is_past(&said, now) => {
                    told.push(said);
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, number, "a message an app was sent can't be read again");
                }
            }
        }
        Ok(told)
    }

    /// Lets go of those told, in the chats `of`, that `says` the owner has
    /// forgotten: one that can't be read goes too. One no app is known to have
    /// been sent yet is still shown, but isn't kept after that. Whether some
    /// were left, in the chats that aren't `of` those: not what they say.
    ///
    /// # Errors
    ///
    /// Why they can't all be let go: each chat's was tried.
    pub fn forget_told(&self, of: ToldIn<'_>, says: impl Fn(&str) -> bool) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.install()?;
        let there = self.stored()?;
        let forget = |vault: &Entries<'_>| Self::forget_told_in(vault, &there, &says);
        let has_any = |vault: &Entries<'_>| -> Result<bool, String> {
            Ok(!Self::told_list(vault)?.kept.is_empty()
                || !Self::unseen_list(vault)?.kept.is_empty())
        };
        let all = Self::side_ids(&vault);
        let (mut went, sides, mut is_left) = match of {
            // With the main chat's or the others' not read, some may be left.
            ToldIn::Chat(id) => (
                Ok(()),
                vec![id.to_owned()],
                all.is_err() || has_any(&vault).unwrap_or(true),
            ),
            ToldIn::Every => (forget(&vault), all.clone()?, false),
            ToldIn::Sharing => (forget(&vault), Self::sharing_ids(&vault)?, false),
        };
        for id in all.iter().flatten().filter(|id| !sides.contains(id)) {
            let theirs = Entries {
                side: Some(id),
                ..self.install()?
            };
            is_left |= has_any(&theirs).unwrap_or(true);
        }
        for id in &sides {
            let theirs = Entries {
                side: Some(id),
                ..self.install()?
            };
            let gone = forget(&theirs);
            went = went.and(gone);
        }
        went.map(|()| is_left)
    }

    /// [`Self::forget_told`], of the chat of `vault`, with the names of what's
    /// `there` in the store.
    ///
    /// Each time, all that's there and that the list doesn't name goes too:
    /// what couldn't be removed before is named nowhere else.
    fn forget_told_in(
        vault: &Entries<'_>,
        there: &BTreeSet<String>,
        says: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let mut list = Self::told_list(vault)?;
        let before = list.kept.len();
        list.kept.retain(|(_, slot)| {
            Self::read_whole::<Said>(vault, &told_entry(*slot))
                .is_ok_and(|said| said.is_some_and(|said| !said.says(&says)))
        });
        let unseen = Self::unseen_list(vault)?.kept.into_iter();
        let forgotten: Vec<u64> = unseen
            .filter(|(number, slot)| {
                list.forgotten.contains(number)
                    || Self::read_whole::<Said>(vault, &entry(*slot))
                        .map_or(true, |said| said.is_some_and(|said| said.says(&says)))
            })
            .map(|(number, _)| number)
            .collect();
        if list.kept.len() != before || list.forgotten != forgotten {
            list.forgotten = forgotten;
            Self::write_json(vault, TOLD_LIST, &list)?;
        }
        let unnamed = Self::told_unnamed(vault)?;
        Self::remove_all(
            vault,
            unnamed.filter(|name| there.contains(&vault.raw(name))),
        )
    }

    /// Has what schedules said in the chat of `vault` until now given to no
    /// run (WO-082): it's shown all the same. Whether one could have been
    /// given any of it.
    pub(super) fn set_said_aside(vault: &Entries<'_>) -> Result<bool, String> {
        let now = Timestamp::now();
        let told = Self::told_list(vault)?.kept.into_iter();
        let unseen = Self::unseen_list(vault)?.kept.into_iter();
        let names = told
            .map(|(_, slot)| (told_entry(slot), true))
            .chain(unseen.map(|(_, slot)| (entry(slot), false)));
        let mut any = false;
        for (name, is_told) in names {
            // One that never reads is given to none already.
            let Some(Ok(mut said)) = Self::read_json::<Said>(vault, &name)? else {
                continue;
            };
            any |= (is_told || !said.notice) && said.is_for_a_run(now);
            if !said.aside {
                said.aside = true;
                Self::write_json(vault, &name, &said)?;
            }
        }
        Ok(any)
    }

    /// [`Self::set_said_aside`], of this chat.
    pub(super) fn sets_said_aside(&self) -> Result<bool, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::set_said_aside(&self.vault()?)
    }

    /// What schedules said in the chat's conversation open now, oldest first
    /// (#1506): what no app was sent yet, and what one was, as long as it's
    /// kept, with the notes of what became of the schedules asked for there
    /// ([`Self::note_for_runs`]). Hatchling's other notices aren't among them,
    /// nor what was said there aside ([`Said::aside`]), nor what the owner had
    /// forgotten since.
    ///
    /// # Errors
    ///
    /// Why it can't be read: then what was forgotten isn't known either, so
    /// none of it is given.
    pub fn schedules_said(&self) -> Result<Vec<Said>, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let forgotten = Self::read_whole::<Told>(&vault, TOLD_LIST)?
            .unwrap_or_default()
            .forgotten;
        let list = Self::unseen_list(&vault)?;
        let now = Timestamp::now();
        let unseen: Vec<u64> = list.kept.iter().map(|(number, _)| *number).collect();
        let mut said = Self::told_before(&vault, &unseen, now)?;
        said.retain(|one| one.is_for_a_run(now));
        for (number, slot) in &list.kept {
            if forgotten.contains(number) {
                continue;
            }
            match Self::read_whole::<Said>(&vault, &entry(*slot)) {
                Ok(Some(one)) if !one.notice && one.is_for_a_run(now) => said.push(one),
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, number, "what a schedule said can't be read: the chat's run isn't told of it");
                }
            }
        }
        // A note is among those told at once, before what was said earlier and
        // no app was sent yet.
        said.sort_by_key(|one| one.at.parse::<Timestamp>().ok());
        Ok(said)
    }

    /// Keeps `said` until a client was sent it, and returns its number.
    ///
    /// # Errors
    ///
    /// Why it can't be kept.
    pub fn hold_unseen(&self, said: &Said) -> Result<u64, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        Self::hold_in(&self.vault()?, said)
    }

    /// [`Self::hold_unseen`], in the chat of `hub`: nothing is kept of one that
    /// was deleted. In a side chat, its runs are given it only if that's known
    /// to be kept as it was when this was asked for, separate or not, as
    /// `asked_apart` says: a chat's words don't cross with its setting, either
    /// way (WO-082).
    ///
    /// # Errors
    ///
    /// As [`Self::hold_unseen`], and when the chat is gone.
    pub(crate) fn hold_unseen_in(
        &self,
        hub: &LocalHub,
        mut said: Said,
        asked_apart: Option<bool>,
    ) -> Result<u64, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if hub.is_closed() {
            return Err(String::from("the chat was deleted"));
        }
        if let Some(id) = &self.side {
            let is_apart = Self::is_apart(&self.install()?, id);
            said.aside = is_apart.is_none() || is_apart != asked_apart;
        }
        Self::hold_in(&self.vault()?, &said)
    }

    /// [`Self::hold_unseen`], in the chat of `vault`, the store locked.
    fn hold_in(vault: &Entries<'_>, said: &Said) -> Result<u64, String> {
        let mut list = Self::unseen_list(vault)?;
        let slot = list
            .free()
            .ok_or_else(|| String::from("no slot is free for what's said in the chat"))?;
        let number = list.next;
        list.next = number.saturating_add(1);
        // It before the list names it: a stop between the two leaves nothing
        // named that isn't there, and its sender sends it again.
        Self::write_json(vault, &entry(slot), said)?;
        list.kept.push((number, slot));
        let oldest = (list.kept.len() > MOST_UNSEEN).then(|| list.kept.remove(0));
        if oldest.is_some() {
            list.lost = list.lost.saturating_add(1);
        }
        Self::write_json(vault, LIST, &list)?;
        if let Some((number, slot)) = oldest {
            tracing::warn!(
                number,
                "the oldest message no app was sent is let go: {MOST_UNSEEN} are kept"
            );
            // Named no more: its slot is used again all the same.
            if let Err(error) = Self::remove_side(vault, &entry(slot)) {
                tracing::warn!(%error, "a message let go is still in its slot");
            }
        }
        Ok(number)
    }

    /// What no app was sent yet. One that never will read is let go, and
    /// counted as lost, until an app was sent the notice that says so. One
    /// that can't be read now stays, for the next time.
    ///
    /// # Errors
    ///
    /// Why the list can't be read.
    pub fn unseen(&self) -> Result<Unseen, String> {
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let mut list = Self::unseen_list(&vault)?;
        let mut unseen = Unseen {
            said: Vec::new(),
            lost: list.lost,
            told: Vec::new(),
        };
        list.kept.retain(|(number, slot)| {
            let read = Self::read_json(&vault, &entry(*slot))
                .map(|said| said.unwrap_or_else(|| Err(String::from("its entry isn't there"))));
            match read {
                Ok(Ok(said)) => {
                    unseen.said.push((*number, said));
                    true
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, number, "a message no app was sent never will read: it's let go");
                    unseen.lost = unseen.lost.saturating_add(1);
                    false
                }
                Err(error) => {
                    tracing::warn!(%error, number, "a message no app was sent can't be read now");
                    true
                }
            }
        });
        if unseen.lost != list.lost {
            list.lost = unseen.lost;
            // What was read is shown all the same: the next start counts
            // the rest again.
            if let Err(error) = Self::write_json(&vault, LIST, &list) {
                tracing::warn!(%error, "what's lost of what no app was sent can't be noted");
            }
        }
        let numbers: Vec<u64> = list.kept.iter().map(|(number, _)| *number).collect();
        unseen.told = Self::told_before(&vault, &numbers, Timestamp::now())
            .inspect_err(|error| tracing::warn!(%error, "what an app was sent can't be read"))
            .unwrap_or_default();
        unseen.told.retain(|said| !said.notice);
        Ok(unseen)
    }

    /// Settles those numbered in `numbers`: a client was sent them. The
    /// answers among them are kept a while longer ([`TOLD_SECS`]).
    ///
    /// # Errors
    ///
    /// Why they can't be settled: they're kept as they were.
    pub fn seen(&self, numbers: &[u64]) -> Result<(), String> {
        self.settle(|| true, numbers, true)
    }

    /// Settles those that `hub`, the chat's, was told a client was sent
    /// ([`Self::seen`]). Nothing of a chat that was deleted.
    ///
    /// # Errors
    ///
    /// As [`Self::seen`].
    pub fn seen_in(&self, hub: &LocalHub) -> Result<(), String> {
        self.settle(|| !hub.is_closed(), &hub.take_reached(), true)
    }

    /// Lets go of the one numbered `number` of the chat of `hub`, which wasn't
    /// said after all.
    ///
    /// # Errors
    ///
    /// Why it can't be let go: it's kept.
    pub fn unsaid(&self, hub: &LocalHub, number: u64) -> Result<(), String> {
        self.settle(|| !hub.is_closed(), &[number], false)
    }

    /// Lets go of those numbered in `numbers`, the answers among them kept
    /// as told when an app was `sent` them, if the chat is `there` with the
    /// store locked. One let go for a newer one isn't lost after all; any other
    /// that's gone already is fine.
    fn settle(
        &self,
        there: impl FnOnce() -> bool,
        numbers: &[u64],
        sent: bool,
    ) -> Result<(), String> {
        if numbers.is_empty() {
            return Ok(());
        }
        let _serial = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if !there() {
            return Ok(());
        }
        let vault = self.vault()?;
        let mut list = Self::unseen_list(&vault)?;
        let (gone, kept): (Vec<_>, Vec<_>) = list
            .kept
            .into_iter()
            .partition(|(number, _)| numbers.contains(number));
        list.kept = kept;
        // Each number is told once, so one of this list's that isn't kept
        // was let go for a newer one.
        let of_it = |number: &&u64| (list.first..list.next).contains(*number);
        let sent_after_all = numbers
            .iter()
            .filter(of_it)
            .count()
            .saturating_sub(gone.len());
        list.lost = list
            .lost
            .saturating_sub(u64::try_from(sent_after_all).unwrap_or(u64::MAX));
        if numbers.contains(&NOTICE) {
            list.lost = 0;
        }
        for (number, slot) in gone.iter().filter(|_| sent) {
            // One that can't be kept longer goes as it always did.
            let kept = match Self::read_whole::<Said>(&vault, &entry(*slot)) {
                Ok(Some(said)) if !said.notice => Self::keep_told(&vault, *number, &said),
                Ok(_) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = kept {
                tracing::warn!(%error, number, "what an app was sent can't be kept for a restart");
            }
        }
        Self::write_json(&vault, LIST, &list)?;
        gone.iter()
            .try_for_each(|(_, slot)| Self::remove_side(&vault, &entry(*slot)))
    }
}

/// What `store` has kept of what no app was sent, and of what one was: nothing
/// when that can't be read.
pub(super) fn read(store: &ConversationStore<'_>) -> Unseen {
    store
        .unseen()
        .inspect_err(|error| tracing::warn!(%error, "what no app was sent can't be read"))
        .unwrap_or_default()
}

/// Reads what the main chat's `store` kept, once, as the broker starts.
pub(super) fn read_at_start(store: &ConversationStore<'_>) {
    let _ = AT_START.set(read(store));
}

/// Shows the app what was kept of the main chat's at the start.
pub(super) fn show_at_start(bus: &Bus) {
    if let Some(unseen) = AT_START.get() {
        show(bus, unseen);
    }
}

/// Shows the app `unseen` in the chat `on`, under a notice that says so, each
/// as of when it was said, and let go once an app is sent it.
pub(super) fn show<'a>(on: impl Into<On<'a>>, unseen: &Unseen) {
    let on = on.into();
    if !unseen.told.is_empty() {
        let notice = Said {
            at: Timestamp::now().to_string(),
            notice: true,
            run: None,
            text: String::from(TOLD),
            asked: None,
            from_outside: false,
            aside: true,
        };
        for said in std::iter::once(&notice).chain(&unseen.told) {
            show_one(on, said, None);
        }
    }
    // One delivered as the broker started is on the stream already.
    let left: Vec<(u64, &Said)> = unseen
        .said
        .iter()
        .filter(|(number, _)| !on.bus.holds(on.chat, *number))
        .map(|(number, said)| (*number, said))
        .collect();
    if left.is_empty() && unseen.lost == 0 {
        return;
    }
    let lost = match unseen.lost {
        0 => String::new(),
        1 => String::from(" One older message couldn't be kept."),
        lost => format!(" {lost} older messages couldn't be kept."),
    };
    let notice = Said {
        at: Timestamp::now().to_string(),
        notice: true,
        run: None,
        text: format!("{UNSEEN}{lost}"),
        asked: None,
        from_outside: false,
        aside: true,
    };
    for (number, said) in std::iter::once((NOTICE, &notice)).chain(left) {
        show_one(on, said, Some(number));
    }
}

/// Shows the app `said` in the chat `on`, let go as `number` once an app is
/// sent it.
fn show_one(on: On<'_>, said: &Said, number: Option<u64>) {
    match crate::approval::random_hex("msg-") {
        Ok(message_id) => {
            on.bus.push_kept(
                said.at.clone(),
                UiEventBody::ChatMessage(ChatMessage {
                    chat_id: on.chat.to_owned(),
                    message_id,
                    author: if said.notice {
                        ChatAuthor::System
                    } else {
                        ChatAuthor::Agent
                    },
                    run: said.run.clone(),
                    out_of_steps: false,
                    remembered: None,
                    brings_back: None,
                    spoken: false,
                    text: said.text.clone(),
                }),
                number,
            );
        }
        Err(error) => tracing::warn!(%error, "a kept message can't be shown"),
    }
}

#[cfg(test)]
#[path = "conversation_unseen_tests.rs"]
mod tests;
