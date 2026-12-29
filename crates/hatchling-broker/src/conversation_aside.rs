//! Exchanges set aside for the memory loop (#797), in the conversation's
//! own sealed store.
//!
//! The loop reads the conversation an hour after the owner's last chat.
//! Before then, two things take exchanges out of it:
//! - **a new conversation**, which removes every slot;
//! - **compaction**, which keeps only the owner's words of the oldest once
//!   a conversation passes a run's bounds, unnumbered.
//!
//! Each exchange taken out that the loop hasn't read is first set aside
//! here, whole and with its number, and with whether its conversation read
//! from outside (WO-057). The loop reads them with the conversation, oldest
//! first, and lets them go once it has read them
//! ([`ConversationStore::release`]).
//!
//! - **Only what the loop hasn't read.** The list keeps the last number it
//!   let go, and nothing up to it is set aside again, but for those it
//!   passed over: they went to another model server than the one it read
//!   them for (#806), and wait. With scheduling off, no loop runs, and
//!   nothing is set aside.
//! - **Only the loop reads them.** The chat is never given them again, so
//!   a new conversation is still new to the agent.
//! - **Bounded.** Each is kept in the slot its number gives among
//!   [`ASIDE_SLOTS`], or another that's free (#806). With none free, the
//!   oldest is let go for it, and the broker's log says so.
//! - **Numbers never start again below them.** A new conversation whose
//!   store's index didn't read numbers on past the list ([`super::numbers`]).
//! - **Setting aside never stops the owner.** A new conversation starts,
//!   and an exchange is kept, even when its setting aside fails: the
//!   broker's log says so.
//! - **A list that doesn't open or parse starts over,** every slot removed,
//!   so no words are left unnamed. One the store can't read is an error:
//!   nothing is removed for a failure that may pass.
//! - **An exchange whose message the owner deleted is never read**
//!   (WO-081), nor one in which they or the agent said a memory they forgot
//!   ([`Goes`]): it's noted ([`super::open`]) and passed over from then on
//!   ([`ConversationStore::forget_exchanges`]). One set aside goes after
//!   that, so one that won't go is only words on the disk. A reading of it
//!   that's under way comes to nothing
//!   ([`ConversationStore::loop_still_has`]), and so does one of an exchange
//!   whose number names another by then.

use std::collections::{BTreeMap, BTreeSet};

use hatchling_core::conversation::ChatExchange;
use serde::{Deserialize, Serialize};

use super::at_work::Says;
use super::open::Open;
use super::{ConversationStore, Entries, IN_FLIGHT, Index, STORE, at_work, slot};
use crate::error::damaged_at;
use crate::in_flight::Note;

/// The slots exchanges are set aside in: four conversations at the most.
pub const ASIDE_SLOTS: u64 = 96;

/// The entry naming the exchanges set aside.
const ASIDE: &str = "aside";

/// The entry naming the run that answered each of them (#1511), where that's
/// known. Beside the list, which 0.13.0 refuses with a field it doesn't know.
const RUNS: &str = "aside-runs";

/// The exchanges set aside, by number, oldest first, and the last number
/// the loop let go.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Aside {
    held: Vec<Held>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    read_to: Option<u64>,
    /// The numbers up to `read_to` the loop passed over, and hasn't read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    waiting: Vec<u64>,
}

/// One exchange set aside: its number, whether its conversation had read
/// from outside, and the model server it went to, empty when that isn't
/// known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Held {
    number: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tainted: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    server: String,
    /// The slot it's in, when that isn't the one its number gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    slot: Option<u64>,
}

impl Held {
    /// Its number.
    pub(super) const fn number(&self) -> u64 {
        self.number
    }

    /// The slot its sides are in.
    fn at(&self) -> u64 {
        self.slot.unwrap_or_else(|| slot(self.number, ASIDE_SLOTS))
    }
}

impl Aside {
    /// A slot for exchange `number`: its own number's, or another that's
    /// free, or the oldest's, let go for it. One held for it already is let
    /// go too.
    fn take_slot(&mut self, number: u64) -> u64 {
        self.held.retain(|held| held.number != number);
        let taken: BTreeSet<u64> = self.held.iter().map(Held::at).collect();
        let free = std::iter::once(slot(number, ASIDE_SLOTS))
            .chain(0..ASIDE_SLOTS)
            .find(|at| !taken.contains(at));
        if let Some(at) = free {
            return at;
        }
        let oldest = self.held.remove(0);
        tracing::warn!(
            number = oldest.number,
            "an exchange the memory loop hadn't read was let go: too many wait"
        );
        oldest.at()
    }
}

/// An exchange the memory loop reads: what was said, whether its
/// conversation had read from outside, and where it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForLoop {
    /// What was said.
    pub exchange: ChatExchange,
    /// Whether its conversation read from outside, or was sent a file.
    pub tainted: bool,
    /// The model server it went to, as a `host:port`: empty when that isn't
    /// known (#806).
    pub server: String,
    /// The run that answered it, when that's known (#1511).
    pub run: Option<String>,
}

/// Which exchanges go with what the owner deletes or forgets, by what's said in
/// them.
#[derive(Clone, Copy)]
pub(super) struct Goes<'a> {
    /// Whether one goes in which the owner said this, all of it: it has a
    /// message in it that they deleted. None when there's no such message.
    pub(super) deleted: Option<&'a dyn Fn(&str) -> bool>,
    /// What says a memory they forgot, if they did: one goes in which either
    /// side does. "Who's my dentist?" says nothing of it, and its answer does.
    pub(super) forgotten: Option<&'a Says>,
}

impl Goes<'_> {
    /// Whether the exchange that says `said`, on each side, goes. One that
    /// doesn't read now may later, and may be it.
    pub(super) fn with(self, [user, assistant]: &[Option<String>; 2]) -> bool {
        let says =
            |said: &Option<String>, by: &dyn Fn(&str) -> bool| said.as_deref().is_none_or(by);
        says(user, &|said| {
            self.deleted.is_some_and(|deleted| deleted(said))
        }) || self
            .forgotten
            .is_some_and(|says_it| says(user, &**says_it) || says(assistant, &**says_it))
    }
}

/// What a chat has of its exchanges ([`ConversationStore::exchanges`]).
pub(super) struct Exchanges {
    /// The number of the conversation open there: none when it isn't known.
    pub(super) talk: Option<u64>,
    /// Whether every exchange that one had is there: a message of it that's in
    /// none wasn't answered.
    pub(super) whole: bool,
    pub(super) each: Vec<Kept>,
}

/// One of them.
pub(super) struct Kept {
    /// Whether it's surely of the conversation open now.
    pub(super) is_open: bool,
    /// What's said in it: none for a side that can't be read.
    pub(super) sides: [Option<String>; 2],
}

/// What the list's entry held.
enum Listed {
    /// The list: an empty one when there's no entry.
    Read(Aside),
    /// An entry that isn't a list, one to a slot, oldest first.
    Corrupt(String),
}

/// The exchange with these `sides`: none when one can't be read.
fn exchange(sides: [Option<String>; 2]) -> Option<ChatExchange> {
    let [user, assistant] = sides;
    Some(ChatExchange {
        user: user?,
        assistant: assistant?,
    })
}

impl ConversationStore<'_> {
    /// The entry names of aside slot `at`'s sides.
    fn aside_sides(at: u64) -> [String; 2] {
        [format!("aside-user-{at}"), format!("aside-assistant-{at}")]
    }

    /// The names aside slot `at`'s entries have: its sides', every part.
    fn aside_entries(at: u64) -> impl Iterator<Item = String> {
        Self::aside_sides(at)
            .into_iter()
            .flat_map(|side| (0..super::PARTS).map(move |part| Self::part(&side, part)))
    }

    /// Removes aside slot `at`'s sides, every part.
    fn clear_aside(vault: &Entries<'_>, at: u64) -> Result<(), String> {
        Self::remove_all(vault, Self::aside_entries(at))
    }

    /// The names the entries have of every aside slot the list holds nothing
    /// in: what's there of them was written by a [`set_aside`] stopped before
    /// the list named it.
    ///
    /// [`set_aside`]: Self::set_aside
    ///
    /// # Errors
    ///
    /// Why the store couldn't read the list.
    pub(super) fn aside_unnamed(
        vault: &Entries<'_>,
    ) -> Result<impl Iterator<Item = String>, String> {
        let held: BTreeSet<u64> = match Self::read_aside(vault)? {
            Listed::Read(aside) => aside.held.iter().map(Held::at).collect(),
            Listed::Corrupt(_) => BTreeSet::new(),
        };
        Ok((0..ASIDE_SLOTS)
            .filter(move |at| !held.contains(at))
            .flat_map(Self::aside_entries))
    }

    /// The list of exchanges set aside.
    ///
    /// # Errors
    ///
    /// Why the store couldn't read its entry.
    fn read_aside(vault: &Entries<'_>) -> Result<Listed, String> {
        let secret = match vault.fetch(&vault.name(ASIDE)?) {
            Ok(secret) => secret,
            Err(hatchling_vault::Error::NotFound { .. }) => {
                return Ok(Listed::Read(Aside::default()));
            }
            Err(error) if Self::never_opens(&error) => {
                return Ok(Listed::Corrupt(format!(
                    "the exchanges set aside don't open: {error}"
                )));
            }
            Err(error) => return Err(format!("the exchanges set aside can't be read: {error}")),
        };
        let aside: Aside = match serde_json::from_slice(secret.as_bytes()) {
            Ok(aside) => aside,
            Err(error) => {
                return Ok(Listed::Corrupt(format!(
                    "the exchanges set aside are corrupt: {}",
                    damaged_at(&error)
                )));
            }
        };
        // Oldest first, no number twice, and one to a slot.
        let sorted = aside.held.is_sorted_by(|a, b| a.number < b.number);
        let slots: BTreeSet<u64> = aside.held.iter().map(Held::at).collect();
        let real = slots.iter().all(|at| *at < ASIDE_SLOTS);
        if !sorted || !real || slots.len() != aside.held.len() {
            return Ok(Listed::Corrupt(String::from(
                "the exchanges set aside aren't one to a slot, oldest first",
            )));
        }
        Ok(Listed::Read(aside))
    }

    fn write_aside(vault: &Entries<'_>, aside: &Aside) -> Result<(), String> {
        let bytes = serde_json::to_vec(aside)
            .map_err(|error| format!("the exchanges set aside don't encode: {error}"))?;
        Self::write(vault, ASIDE, bytes)?;
        Self::note_runs(vault, &aside.held, &BTreeMap::new());
        Ok(())
    }

    /// The run that answered each exchange set aside, by its number: none
    /// where that never will read.
    ///
    /// # Errors
    ///
    /// Why it can't be read, when that may pass.
    fn runs_aside(vault: &Entries<'_>) -> Result<BTreeMap<u64, String>, String> {
        let runs = Self::read_json(vault, RUNS)?.unwrap_or_else(|| Ok(BTreeMap::new()));
        Ok(runs.unwrap_or_else(|reason| {
            tracing::warn!(%reason, "which runs answered the exchanges set aside can't be read");
            BTreeMap::new()
        }))
    }

    /// Notes that the runs `new` answered the exchanges with those numbers,
    /// empty where it isn't known, and forgets those of any that `held` hasn't.
    /// Logged when it fails: a wish in one may then be kept twice, and nothing
    /// is lost.
    fn note_runs(vault: &Entries<'_>, held: &[Held], new: &BTreeMap<u64, String>) {
        let noted = Self::runs_aside(vault).and_then(|before| {
            let mut runs = before.clone();
            runs.extend(new.iter().map(|(number, run)| (*number, run.clone())));
            runs.retain(|number, run| {
                !run.is_empty() && held.iter().any(|held| held.number == *number)
            });
            match (runs == before, runs.is_empty()) {
                (true, _) => Ok(()),
                (false, true) => Self::remove_side(vault, RUNS),
                (false, false) => Self::write_json(vault, RUNS, &runs),
            }
        });
        if let Err(error) = noted {
            tracing::warn!(%error, "which runs answered the exchanges set aside wasn't noted");
        }
    }

    /// The list of exchanges set aside, or, when it doesn't parse, none:
    /// every aside slot removed, so none is left unnamed.
    ///
    /// # Errors
    ///
    /// Why the store couldn't read it, or start over.
    fn aside_or_over(vault: &Entries<'_>) -> Result<Aside, String> {
        match Self::read_aside(vault)? {
            Listed::Read(aside) => Ok(aside),
            Listed::Corrupt(reason) => {
                tracing::warn!(%reason, "the exchanges set aside for the memory loop start over");
                for at in 0..ASIDE_SLOTS {
                    Self::clear_aside(vault, at)?;
                }
                let none = Aside::default();
                Self::write_aside(vault, &none)?;
                Ok(none)
            }
        }
    }

    /// The number past every one set aside or let go: 0 when there are none,
    /// or the list isn't one.
    ///
    /// # Errors
    ///
    /// Why the store couldn't read the list.
    pub(super) fn past_those_set_aside(vault: &Entries<'_>) -> Result<u64, String> {
        let Listed::Read(aside) = Self::read_aside(vault)? else {
            return Ok(0);
        };
        let numbers = aside.held.iter().map(|held| held.number);
        let last = numbers.chain(aside.read_to).max();
        Ok(last.map_or(0, |last| last.saturating_add(1)))
    }

    /// Sets aside `index`'s exchanges numbered in `numbers` that the loop
    /// hasn't let go, before they go: each whole, with its number and the
    /// conversation's taint. Those it holds in its slots alone; one whose
    /// sides don't read is skipped.
    ///
    /// First the list drops any held in a slot these take, then their
    /// sides are written, then the list names them: stopped at any step,
    /// the list names only sides it holds whole.
    ///
    /// # Errors
    ///
    /// Why they couldn't be: the store's failure.
    pub(super) fn set_aside(
        &self,
        vault: &Entries<'_>,
        index: &Index,
        numbers: std::ops::Range<u64>,
    ) -> Result<(), String> {
        // Never past the newest kept: a side there is one a stopped keep
        // wrote, and was never the conversation's.
        let numbers = numbers.start..numbers.end.min(index.next);
        if numbers.is_empty() {
            return Ok(());
        }
        let mut aside = Self::aside_or_over(vault)?;
        let open = self.open_beside(vault, index)?;
        let mut read = Vec::new();
        let unread = |number: &u64| {
            open.as_ref().is_none_or(|open| !open.skips(*number))
                && (aside.read_to.is_none_or(|to| *number > to) || aside.waiting.contains(number))
        };
        for number in numbers.filter(unread) {
            let [user, assistant] = Self::sides(slot(number, index.slots));
            match (
                Self::read_side(vault, &user),
                Self::read_side(vault, &assistant),
            ) {
                (Ok(user), Ok(assistant)) => read.push((number, ChatExchange { user, assistant })),
                (Err(reason), _) | (_, Err(reason)) => {
                    tracing::warn!(%reason, number, "an exchange couldn't be set aside for the memory loop");
                }
            }
        }
        if read.is_empty() {
            return Ok(());
        }
        let before = aside.held.clone();
        let mut places = Vec::with_capacity(read.len());
        let mut named = aside.clone();
        for (number, exchange) in &read {
            let at = named.take_slot(*number);
            named.held.push(Held {
                number: *number,
                tainted: index.tainted,
                server: Self::server_of(index, *number),
                slot: (at != slot(*number, ASIDE_SLOTS)).then_some(at),
            });
            named.held.sort_by_key(|held| held.number);
            places.push((at, exchange));
        }
        let taken: BTreeSet<u64> = places.iter().map(|(at, _)| *at).collect();
        aside.held.retain(|held| {
            !taken.contains(&held.at()) && named.held.iter().any(|kept| kept.number == held.number)
        });
        if aside.held != before {
            Self::write_aside(vault, &aside)?;
        }
        for (at, exchange) in places {
            let [user, assistant] = Self::aside_sides(at);
            Self::write_side(vault, &user, &exchange.user)?;
            Self::write_side(vault, &assistant, &exchange.assistant)?;
        }
        let runs = read
            .iter()
            .map(|(number, _)| (*number, Self::run_of(index, *number)));
        Self::note_runs(vault, &named.held, &runs.collect());
        Self::write_aside(vault, &named)
    }

    /// The model server `index`'s exchange `number` went to: empty when it
    /// isn't known.
    pub(super) fn server_of(index: &Index, number: u64) -> String {
        Self::of_exchange(index, number, &Self::servers_of(index))
    }

    /// The run that answered `index`'s exchange `number`: empty when it isn't
    /// known.
    fn run_of(index: &Index, number: u64) -> String {
        Self::of_exchange(index, number, &Self::runs_of(index))
    }

    /// What `each`, one for each of `index`'s exchanges, has for `number`.
    fn of_exchange(index: &Index, number: u64, each: &[String]) -> String {
        number
            .checked_sub(index.next.saturating_sub(index.kept))
            .and_then(|at| usize::try_from(at).ok())
            .and_then(|at| each.get(at).cloned())
            .unwrap_or_default()
    }

    /// [`Self::set_aside`], logged when it fails: what the owner asked for
    /// goes on.
    pub(super) fn set_aside_logged(
        &self,
        vault: &Entries<'_>,
        index: &Index,
        numbers: std::ops::Range<u64>,
    ) {
        if let Err(error) = self.set_aside(vault, index, numbers) {
            tracing::error!(%error, "exchanges the memory loop hasn't read weren't set aside");
        }
    }

    /// What the memory loop reads: the exchanges set aside and those the
    /// conversation keeps, each with its number, oldest first, whether its
    /// conversation read from outside, and where it went. One both set aside
    /// and kept is read as kept, and one whose message the owner deleted
    /// isn't read. Nothing is changed: a list or a side set aside that
    /// doesn't read is skipped, and the broker's log says why.
    ///
    /// # Errors
    ///
    /// Why the conversation kept can't be read, or for now what the owner
    /// deleted of it.
    pub fn for_loop(&self) -> Result<Vec<(u64, ForLoop)>, String> {
        let _serial = STORE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let vault = self.vault()?;
        let mut read = BTreeMap::new();
        // With no index there's none of its exchanges to read.
        let index = Self::index_or_new(&vault)?;
        let deleted = self.open_beside(&vault, &index)?;
        let skips = |number: u64| deleted.as_ref().is_some_and(|open| open.skips(number));
        let Aside { held, .. } = match Self::read_aside(&vault) {
            Ok(Listed::Read(aside)) => aside,
            Ok(Listed::Corrupt(reason)) | Err(reason) => {
                tracing::warn!(%reason, "the exchanges set aside for the memory loop don't read");
                Aside::default()
            }
        };
        let mut runs = Self::runs_aside(&vault).unwrap_or_else(|reason| {
            tracing::warn!(%reason, "which runs answered the exchanges set aside can't be read now");
            BTreeMap::new()
        });
        for held in held.into_iter().filter(|held| !skips(held.number)) {
            let [user, assistant] = Self::aside_sides(held.at());
            match (
                Self::read_side(&vault, &user),
                Self::read_side(&vault, &assistant),
            ) {
                (Ok(user), Ok(assistant)) => {
                    read.insert(
                        held.number,
                        ForLoop {
                            exchange: ChatExchange { user, assistant },
                            tainted: held.tainted,
                            server: held.server,
                            run: runs.remove(&held.number),
                        },
                    );
                }
                (Err(reason), _) | (_, Err(reason)) => {
                    tracing::warn!(%reason, "an exchange set aside for the memory loop doesn't read");
                }
            }
        }
        let open = index.next.saturating_sub(index.kept)..index.next;
        for number in open.filter(|number| !skips(*number)) {
            let [user, assistant] = Self::sides(slot(number, index.slots));
            read.insert(
                number,
                ForLoop {
                    exchange: ChatExchange {
                        user: Self::read_side(&vault, &user)?,
                        assistant: Self::read_side(&vault, &assistant)?,
                    },
                    tainted: index.tainted,
                    server: Self::server_of(&index, number),
                    run: Some(Self::run_of(&index, number)).filter(|run| !run.is_empty()),
                },
            );
        }
        Ok(read.into_iter().collect())
    }

    /// The last number an exchange was given, whatever became of it: none
    /// when none was. The memory loop tells a store that was cleared by it.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub fn last_number(&self) -> Result<Option<u64>, String> {
        let _serial = STORE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(Self::index_or_new(&self.vault()?)?.next.checked_sub(1))
    }

    /// Lets go of the exchanges set aside that the memory loop has read,
    /// those numbered up to `read_to` but for the ones `waiting`, and keeps
    /// that it read them, so none of them is set aside again. A list that
    /// doesn't parse starts over.
    ///
    /// # Errors
    ///
    /// Why it can't: the store's failure.
    pub fn release(&self, read_to: u64, waiting: &[u64]) -> Result<(), String> {
        let _serial = STORE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let vault = self.vault()?;
        let mut aside = Self::aside_or_over(&vault)?;
        let (read, kept): (Vec<Held>, Vec<Held>) = aside
            .held
            .into_iter()
            .partition(|held| held.number <= read_to && !waiting.contains(&held.number));
        // Their words go first: stopped part way, the list names sides
        // that don't read, and those are skipped.
        for held in &read {
            Self::clear_aside(&vault, held.at())?;
        }
        aside.held = kept;
        aside.waiting = waiting.to_vec();
        aside.read_to = Some(aside.read_to.map_or(read_to, |to| to.max(read_to)));
        Self::write_aside(&vault, &aside)
    }

    /// Lets go of the exchanges set aside of the conversation that began at
    /// number `from`, unread: the owner deleted what they wrote in it
    /// (WO-081). When `from` isn't known, of those from `open` on, which the
    /// conversation still holds. Whether any is left that may be of it.
    ///
    /// The loop reads the main chat alone: a side chat has none set aside.
    ///
    /// # Errors
    ///
    /// Why it can't: the store's failure.
    pub(super) fn forget_aside_from(
        &self,
        vault: &Entries<'_>,
        from: Option<u64>,
        open: u64,
    ) -> Result<bool, String> {
        let first = from.unwrap_or(open);
        self.let_go_aside(vault, |held| held.number >= first)?;
        let left = !Self::aside_or_over(vault)?.held.is_empty();
        Ok(left && from.is_none())
    }

    /// Lets go of the exchanges set aside that `goes` says so of. One that won't
    /// go stays named, and keeps no other. What was answered in those that went
    /// goes from the app's stream too.
    pub(super) fn let_go_aside(
        &self,
        vault: &Entries<'_>,
        goes: impl Fn(&Held) -> bool,
    ) -> Result<(), String> {
        let mut aside = Self::aside_or_over(vault)?;
        // Their words go first: stopped part way, the list names sides
        // that don't read, and those are skipped.
        let mut done = Ok(());
        let mut went = BTreeSet::new();
        let mut unsaid = Vec::new();
        aside.held.retain(|held| {
            if !goes(held) {
                return true;
            }
            let sides = Self::read_both(vault, &Self::aside_sides(held.at()));
            let gone = Self::clear_aside(vault, held.at());
            let stays = gone.is_err();
            if !stays {
                went.insert(held.number);
                unsaid.extend(exchange(sides));
            }
            if done.is_ok() {
                done = gone;
            }
            stays
        });
        if !went.is_empty() {
            aside.waiting.retain(|number| !went.contains(number));
            Self::write_aside(vault, &aside)?;
        }
        self.on_the_stream(|stream| stream.unanswer(self.chat(), &unsaid));
        done
    }

    /// The exchanges of the open conversation, those set aside among them, as
    /// far as they can be read: what's to go with it when the owner deletes it.
    pub(super) fn of_the_open(&self, vault: &Entries<'_>) -> Vec<ChatExchange> {
        let there = self.exchanges(vault, true).map_or_else(
            |error| {
                tracing::warn!(%error, "what was said in the conversation that's deleted can't be told: an app may be sent it again until Hatchling restarts");
                Vec::new()
            },
            |there| there.each,
        );
        let open = there.into_iter().filter(|kept| kept.is_open);
        open.filter_map(|kept| exchange(kept.sides)).collect()
    }

    /// The exchanges the conversation holds or that are set aside: with `all`
    /// every one, else only those passed over.
    ///
    /// # Errors
    ///
    /// Why it can't be told which there are.
    pub(super) fn exchanges(&self, vault: &Entries<'_>, all: bool) -> Result<Exchanges, String> {
        let index = Self::index_unless_lost(vault)?.map_or_else(|| Self::new_index(vault), Ok)?;
        let open = self.open_beside(vault, &index)?;
        let passed = |number: u64| open.as_ref().is_some_and(|open| open.skips(number));
        let talk = open.as_ref().and_then(|open| open.talk);
        let from = talk.and_then(|talk| talk.from);
        let aside = match Self::read_aside(vault)? {
            Listed::Read(aside) => aside.held,
            Listed::Corrupt(_) => Vec::new(),
        };
        let first = index.next.saturating_sub(index.kept);
        let here = (first..index.next).map(|at| (at, true, Self::sides(slot(at, index.slots))));
        let aside = aside.iter().map(|held| {
            let is_open = from.is_some_and(|from| held.number >= from);
            (held.number, is_open, Self::aside_sides(held.at()))
        });
        Ok(Exchanges {
            talk: talk.map(|talk| talk.number),
            whole: index.kept == 0 || first <= from.unwrap_or(0),
            each: here
                .chain(aside)
                .filter(|(number, ..)| all || passed(*number))
                .map(|(_, is_open, sides)| Kept {
                    is_open,
                    sides: Self::read_both(vault, &sides),
                })
                .collect(),
        })
    }

    /// What the exchange with the sides `sides` says: none for one that can't
    /// be read.
    fn read_both(vault: &Entries<'_>, sides: &[String; 2]) -> [Option<String>; 2] {
        sides
            .each_ref()
            .map(|side| Self::read_side(vault, side).ok())
    }

    /// Whether the exchange with the sides `sides` goes, by what's said in it.
    fn goes_with(vault: &Entries<'_>, sides: &[String; 2], goes: Goes<'_>) -> bool {
        goes.with(&Self::read_both(vault, sides))
    }

    /// What the owner said to the run at work, as far as its note says: nothing
    /// of what it answers is kept yet.
    pub(super) fn said_to_run(&self, vault: &Entries<'_>) -> Vec<String> {
        let Some(run) = at_work::of(&self.run_slot()) else {
            return Vec::new();
        };
        match Self::read_json::<Note>(vault, IN_FLIGHT) {
            Ok(Some(Ok(note))) if note.run == run.id => {
                std::iter::once(note.said).chain(note.given).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The memory loop never reads an exchange of which `goes` says so
    /// (WO-081), nor is another chat given its answer: one set aside, one the
    /// conversation still holds and the one a run at work will make are
    /// passed over, and then the one set aside is let go.
    ///
    /// # Errors
    ///
    /// Why it can't be: the store's failure.
    pub(super) fn forget_exchanges(
        &self,
        vault: &Entries<'_>,
        goes: Goes<'_>,
    ) -> Result<(), String> {
        // Noted first: one set aside that then won't go isn't read either.
        let passed = self.pass_over(vault, goes);
        // Tried though it couldn't be: one that went needs no note.
        let aside = self.let_go_aside(vault, |held| {
            Self::goes_with(vault, &Self::aside_sides(held.at()), goes)
        });
        passed.and(aside)
    }

    /// Notes each exchange the conversation still holds or that's set aside
    /// of which `goes` says so, and the one a run at work will make: they're
    /// passed over. What that run answers isn't known yet, so whether it says a
    /// memory that's forgotten is asked as its exchange is kept
    /// ([`Self::says_forgotten`]).
    ///
    /// # Errors
    ///
    /// Why it can't be told of one, or noted: what could be told is noted.
    pub(super) fn pass_over(&self, vault: &Entries<'_>, goes: Goes<'_>) -> Result<(), String> {
        if let Some(says) = goes.forgotten {
            at_work::forgets(&self.run_slot(), says);
        }
        let index = Self::index_unless_lost(vault)?.map_or_else(|| Self::new_index(vault), Ok)?;
        // What the entry itself says: a deletion of all under way covers them
        // too, but only until it's done.
        let noted = self.noted_beside(vault, &index)?;
        let mut open = noted.unwrap_or_else(|| Open::of(&index));
        let mut new = false;
        for number in index.next.saturating_sub(index.kept)..index.next {
            if Self::goes_with(vault, &Self::sides(slot(number, index.slots)), goes) {
                new |= open.skip(number);
            }
        }
        let aside = match Self::read_aside(vault) {
            Ok(Listed::Read(aside)) => aside.held,
            // One that isn't a list names none, for the loop either. Where it
            // can't be read, letting those in it go says so.
            Ok(Listed::Corrupt(reason)) | Err(reason) => {
                tracing::warn!(%reason, "which exchanges set aside have a message that's deleted can't be told");
                Vec::new()
            }
        };
        for held in aside {
            if Self::goes_with(vault, &Self::aside_sides(held.at()), goes) {
                new |= open.skip(held.number);
            }
        }
        // Before the run's exchange is kept, only its note says what it's of.
        let note = Self::read_json::<Note>(vault, IN_FLIGHT);
        if let (Some(deleted), Some(run)) = (goes.deleted, at_work::of(&self.run_slot())) {
            let told = match &note {
                Ok(Some(Ok(note))) if note.run == run.id && !run.untold => Some(note),
                _ => None,
            };
            // With none that says all of it, it may be of any.
            let may_go = told.is_none_or(|note| {
                let mut said = std::iter::once(&note.said).chain(&note.given);
                note.may_say_more() || said.any(|said| deleted(said))
            });
            if may_go {
                new |= open.skip_run(&run.id);
            }
        }
        if new {
            self.write_open(vault, &open)?;
        }
        note.map(drop)
    }

    /// Whether either side of `newest`, about to be kept, says a memory the
    /// owner forgot while the run at work answered it.
    pub(super) fn says_forgotten(&self, newest: &ChatExchange) -> bool {
        at_work::of(&self.run_slot()).is_some_and(|run| {
            run.says_forgotten(&newest.user) || run.says_forgotten(&newest.assistant)
        })
    }

    /// Whether the memory loop would still read every exchange numbered in
    /// `numbers`, which a reading under way was given: not when the owner
    /// deleted what they said in one since, nor when one's number names
    /// another exchange now, which `same` tells of the one that's there. One
    /// whose words don't read is still there: what's found in it waits.
    ///
    /// # Errors
    ///
    /// Why it can't be told.
    pub fn loop_still_has(
        &self,
        numbers: &[u64],
        same: impl Fn(u64, &ChatExchange) -> bool,
    ) -> Result<bool, String> {
        let _serial = STORE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let vault = self.vault()?;
        // One that isn't a list names none, as when it's read for the loop.
        let held = match Self::read_aside(&vault)? {
            Listed::Read(aside) => aside.held,
            Listed::Corrupt(_) => Vec::new(),
        };
        let index = Self::index_or_new(&vault)?;
        let open = index.next.saturating_sub(index.kept)..index.next;
        let deleted = self.open_beside(&vault, &index)?;
        for number in numbers {
            // As the loop reads one that's both: as kept.
            let sides = if open.contains(number) {
                Self::sides(slot(*number, index.slots))
            } else if let Some(held) = held.iter().find(|held| held.number == *number) {
                Self::aside_sides(held.at())
            } else {
                return Ok(false);
            };
            if deleted.as_ref().is_some_and(|open| open.skips(*number)) {
                return Ok(false);
            }
            let [user, assistant] = &sides;
            let there = Self::read_side(&vault, user).and_then(|user| {
                Self::read_side(&vault, assistant).map(|assistant| ChatExchange { user, assistant })
            });
            if there.is_ok_and(|there| !same(*number, &there)) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
#[path = "conversation_aside_tests.rs"]
mod tests;
