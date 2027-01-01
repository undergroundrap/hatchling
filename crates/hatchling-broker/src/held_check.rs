//! Whether a text holds a secret Hatchling keeps.
//!
//! It's asked of what a harness is given and hands back, and of what the
//! agent sends off the machine: a web read's address, a search, a page's
//! address, and text typed into a page.
//!
//! All of that goes to someone else, so the check covers everything in the
//! vault and every sign-in's password, whether or not a cell has ever had
//! it: API keys, vendor keys, the search key, channel accounts and sign-in
//! passwords. A kept browser session's cookies aren't looked for. The broker
//! never holds most of those, so with a keeper running the keeper answers
//! ([`crate::keeper::Keeper::contains`]): the text goes in, one boolean
//! comes out, and no value, name or position ever leaves it. A broker with
//! no keeper reads them itself ([`check_here`]), as it reads everything.
//!
//! **What counts as holding one.** A value is looked for whole, never by
//! part. One of at least [`MIN_SCAN_BYTES`] is found as
//! [`hatchling_artifact::SecretSet`] finds it: raw, hex or base64 at any
//! alignment, anywhere in the text. Base64 keeps only the characters the
//! value fixes, so that form can be up to two bytes short of the value at
//! each end, which is no help in guessing one. A shorter value is too
//! short to look for inside anything without matching by chance, and that
//! would tell an asker about it piece by piece, so it matches only when
//! the whole text is exactly that value. A value stored with space around
//! it is looked for with and without it, as a vendor key is used trimmed
//! ([`crate::harness::key_text`]).
//!
//! **An address is checked as a site reads it** ([`as_read`]): percent
//! escapes hide a value from a plain look, and the site undoes them. So
//! the text is the address as written and as decoded once, in one check.
//!
//! **A hit ends the run** ([`HeldHit`]). A refusal tells the agent that what
//! it sent matched, so a tricked agent could find a weak password by trying
//! it, one refusal at a time. So when the agent's own text is found to hold
//! one, its run is over: every cell its tree holds is killed there and then,
//! which takes each cell's channel to the keeper with it, the broker ends
//! the session and refuses everything after it, however the cell behaves,
//! and the owner is told once, in Hatchling's own words: what kind of thing
//! was stopped, never which secret. Each check is in the vault's access log,
//! a hit as found, with what it was for ([`CheckFor`]) and the cell whose run
//! it was. The log is what answers the oracle, so a run of guesses has to be
//! tied to a run: both come from the broker's own code at the place it asks,
//! and neither from anything a cell sends.
//!
//! What a harness hands back counts too. The files it's given are checked
//! clean first, so a secret in its patch, its message, or a file's name is
//! one the run put together, and a brief like "join these two parts" would
//! otherwise be a guess the agent reads the answer to. A project file
//! holding a secret isn't the agent's guess: a harness refuses that, and
//! the run goes on. Neither is a check that couldn't be answered: nothing
//! is delivered, and nothing was found.
//!
//! **A memory that holds one isn't kept, and the run goes on.** The owner may
//! have typed the secret in the chat, and the agent only repeats it. It's told
//! that the memory holds a secret, never which. That is an answer to a guess,
//! too, so a run gets few of them. It's asked last: a guess that's wrong is
//! kept, waits or is on a card, where the owner sees it. The first that's right
//! is told to the owner, and is the last that the run is answered
//! ([`HeldHit::found_in_memory`]). No run asks more than
//! [`MOST_ASKED_OF_MEMORY`] times ([`HeldHit::asks_of_memory`]).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use hatchling_artifact::SecretSet;
use hatchling_core::{CellId, SecretName};
use hatchling_isolation::Supervised;
use hatchling_scheduler::SentTo;
use hatchling_vault::{OpensStores, SealedVault};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::Config;
use crate::browser_credentials::Credentials;
use crate::harness::MAX_WORK_BYTES;
use crate::keeper::{Keeper, RELEASED_RECORD};
use crate::run_record::Shared;
use crate::vault_access::{Caller, Outcome, record_check};

/// The shortest value looked for inside a text. A shorter one matches only
/// a text that is exactly that value.
pub const MIN_SCAN_BYTES: usize = 8;

/// The most one check takes: past the largest patch a run can make, every
/// byte of both trees twice over with a sign before each line, and room
/// for each file's headers.
pub const MAX_CHECK_BYTES: u64 = 40 * 1024 * 1024;

/// How often one run, with its subagents, may have the vault asked about what it
/// wants remembered. Tried again, a run counts anew.
pub const MOST_ASKED_OF_MEMORY: u32 = 20;

/// Stands for how often one was asked that has nothing more to ask: something it
/// wanted remembered held a secret.
const HELD_ONE: u32 = u32::MAX;

/// A check too long to be a run's fails, and so stops what asked it.
const _: () = assert!(4 * MAX_WORK_BYTES < MAX_CHECK_BYTES);

/// What a check is for, as the access log says it: a fixed set, one word
/// named by the code at each place that asks, so nothing a cell or a page
/// chose can reach a log line through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckFor {
    /// What a harness is given, or hands back.
    Harness,
    /// A page's address: a web read's, or the browser's.
    Web,
    /// A search.
    Search,
    /// Text the agent types into a page.
    Typed,
    /// A file the owner sends into the Room's inbox (WO-041): one with a hit
    /// isn't put, and waits outside it for the owner's yes (#1525).
    FileIn,
    /// A file the agent hands the owner, and its name (WO-041): a hit
    /// withholds it, and turns handing files over off for the
    /// conversation. The run goes on.
    FileOut,
    /// A run's record, before it's kept (WO-053): a string that holds a
    /// secret is kept as withheld.
    Record,
    /// The owner's edit of their memory file (WO-059): a memory that holds
    /// one refuses the save, naming the memory, never the secret.
    MemoryEdit,
    /// A message of the owner's (WO-081): before it's kept, when one that
    /// holds a secret isn't, and before a search gives it, when one that
    /// holds one saved since is deleted instead. And a memory, before it's
    /// kept or put to them. A hit ends no run: the owner may have typed it.
    Said,
}

impl CheckFor {
    /// What the access log calls it.
    #[must_use]
    pub const fn purpose(self) -> &'static str {
        match self {
            Self::Harness => "harness-check",
            Self::Web => "web-check",
            Self::Search => "search-check",
            Self::Typed => "typed-check",
            Self::FileIn => "file-in-check",
            Self::FileOut => "file-out-check",
            Self::Record => "record-check",
            Self::MemoryEdit => "memory-edit-check",
            Self::Said => "said-check",
        }
    }
}

/// Whether a run's tree has ended on a hit, on what, and what a hit kills:
/// one state, shared by a run's session, its children's sessions and what
/// watches them. The first hit stays.
///
/// Its owner's Stop ends a tree the same way ([`HeldHit::stop`], WO-051).
///
/// A hit kills every cell the tree holds there and then, from whatever
/// thread found it: a run's cell can hold a channel to the keeper that no
/// session stands in front of, so ending the session isn't enough, and the
/// next look at the run may be a while off. A cell held after the hit dies
/// as it's held, so one that started in the same moment can't slip through.
///
/// A kill can't reach anything but that cell. Only a [`Weak`] is kept, so
/// nothing is killed once its run lets go of its helper; and what's killed
/// is that helper through its own pidfd, or through the spawner, which
/// holds one on the same connection, so a pid reused since can't be named.
/// The cell goes with its helper: it's bound to it by a parent-death
/// signal, and everything else in it dies with its pid namespace's init.
#[derive(Debug, Clone, Default)]
pub struct HeldHit(Arc<Mutex<Tree>>);

/// A cell in a tree: its helper, as its run shares it.
type Held = Weak<dyn Supervised + Send + Sync>;

/// A [`HeldHit`]'s state.
#[derive(Debug, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is one thing that happened to the run, and they come in any order"
)]
struct Tree {
    /// Where the first hit was on its way to.
    to: Option<SentTo>,
    /// Whether its owner stopped it, from the app (WO-051).
    owner: bool,
    /// Whether the owner's pause stopped it (WO-070).
    paused: bool,
    /// Whether its run's end was taken ([`HeldHit::settle`]).
    settled: bool,
    /// The tree's cells, while their runs last and until a hit.
    cells: Vec<Held>,
    /// How many of the tree's sessions are being served: what a cell sent
    /// before it ended is still read in one.
    serving: usize,
    /// The journal of the tree's run, once its session starts (WO-053).
    journal: Option<Shared>,
    /// What the broker saw of its work.
    seen: Seen,
    /// Whether what its run was given isn't noted yet
    /// ([`HeldHit::waits_for_marks`]).
    unmarked: bool,
    /// How often the vault was asked about what it wants remembered:
    /// [`HELD_ONE`] once that held a secret.
    asked_of_memory: u32,
}

/// What a tree's model call was turned away for by its provider, when that
/// holds for every call (#1444).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnedAway {
    /// Hatchling's key.
    Key,
    /// The model's calls are used up.
    UsedUp {
        /// Until when, in Unix seconds.
        until: i64,
    },
}

/// What a model's server answered a call with that says why the run got no
/// answer from it, by its status, or the error in place of the answer, as the
/// broker's own proxy saw it (#1276).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerSaid {
    /// That it found nothing there (404): most often it doesn't have the
    /// model, or not for this account.
    NoSuchModel,
    /// That it failed (5xx), or an error that came with success.
    Fault,
}

impl ServerSaid {
    /// What `status` says, if it's one of these.
    pub(crate) const fn of(status: u16) -> Option<Self> {
        match status {
            404 => Some(Self::NoSuchModel),
            500..=599 => Some(Self::Fault),
            _ => None,
        }
    }
}

/// What the broker saw a tree do, for one that's turned away by its model's
/// provider (#1444).
#[derive(Debug, Default)]
struct Seen {
    /// What its last model call was turned away for, none before it having
    /// been answered.
    turned_away: Option<TurnedAway>,
    /// Whether one of its model calls was answered.
    answered: bool,
    /// Whether it has done something, or may have: more than read.
    acted: bool,
    /// Whether it isn't put back once more ([`HeldHit::last_try`]).
    last_try: bool,
    /// What its server said to its last model call, when that's why the call
    /// had no answer.
    said: Option<ServerSaid>,
}

impl Tree {
    /// Whether the tree's work is done: it had a cell, none of them runs
    /// now, and no session still reads what one sent. One whose state can't
    /// be read counts as running.
    fn done(&self) -> bool {
        let mut cells = self.cells.iter().filter_map(Weak::upgrade).peekable();
        self.serving == 0
            && cells.peek().is_some()
            && cells.all(|cell| matches!(cell.has_ended(), Ok(true)))
    }
}

/// Between two looks at whether what a run was given is noted.
const MARKS_POLL: Duration = Duration::from_millis(1);

/// A session of a tree being served, until it's dropped.
#[derive(Debug)]
pub(crate) struct Serving(HeldHit);

impl Drop for Serving {
    fn drop(&mut self) {
        let mut tree = self.0.tree();
        tree.serving = tree.serving.saturating_sub(1);
    }
}

/// Kills `cell`, if its run still has it.
fn kill(cell: &Held) {
    if let Some(cell) = cell.upgrade() {
        if let Err(error) = cell.terminate() {
            // The next look at the run kills it again, and a helper whose
            // spawner has gone is ended by its own watch on it.
            tracing::error!(?error, "a stopped run's cell couldn't be killed");
        }
    }
}

impl HeldHit {
    /// This state, whatever a thread that panicked left: a flag and a list
    /// are whole at every step.
    fn tree(&self) -> MutexGuard<'_, Tree> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the run: the agent's own text, on its way to `to`, held a
    /// secret. Every cell held is killed before this returns.
    pub fn record(&self, to: SentTo) {
        let cells = {
            let mut tree = self.tree();
            tree.to.get_or_insert(to);
            std::mem::take(&mut tree.cells)
        };
        cells.iter().for_each(kill);
    }

    /// Ends the run: its owner stopped it, from the app (WO-051). As for a
    /// hit, every cell held is killed before this returns.
    ///
    /// Returns whether it ended the run: not one whose end was taken by then
    /// ([`Self::settle`]), which ends as it did.
    #[allow(
        clippy::must_use_candidate,
        reason = "it ends the run, whether or not the caller asks if it did"
    )]
    pub fn stop(&self) -> bool {
        self.end(false)
    }

    /// Ends the run as [`Self::stop`] does, as the schedule it's a run of was
    /// removed (WO-079, #1584). One that was done already, and only waits to be
    /// looked at, keeps its answer, as at a pause.
    pub(crate) fn remove(&self) -> bool {
        self.end(true)
    }

    /// Ends the run, unless its end was taken, or it was done and is
    /// `kept_if_done`.
    fn end(&self, kept_if_done: bool) -> bool {
        let cells = {
            let mut tree = self.tree();
            if tree.settled || (kept_if_done && tree.done()) {
                return false;
            }
            tree.owner = true;
            std::mem::take(&mut tree.cells)
        };
        cells.iter().for_each(kill);
        true
    }

    /// Whether its cells have all ended, with nothing they sent still read.
    #[cfg(test)]
    pub(crate) fn is_done(&self) -> bool {
        self.tree().done()
    }

    /// The run's end is being taken: a Stop that comes after this is too late,
    /// and says so, as what the run came to is on its way. One that came
    /// before has ended it: asked after this, [`Self::stopped`] is the last
    /// word.
    pub(crate) fn settle(&self) {
        self.tree().settled = true;
    }

    /// Whether a Stop still ends the run: nothing has yet, and its end wasn't
    /// taken.
    pub(crate) fn can_be_stopped(&self) -> bool {
        !self.over() && !self.tree().settled
    }

    /// Ends the run: the owner paused Hatchling while it ran (WO-070). As
    /// for a hit, every cell held is killed before this returns.
    ///
    /// Returns whether the pause ended it. A run that was done already, and
    /// only waits to be looked at, isn't the pause's: it ends as it did.
    pub fn pause(&self) -> bool {
        let cells = {
            let mut tree = self.tree();
            if tree.done() {
                return false;
            }
            tree.paused = true;
            std::mem::take(&mut tree.cells)
        };
        cells.iter().for_each(kill);
        true
    }

    /// Counts a session of this tree as served, until what's returned is
    /// dropped: till then a pause ends the run, its cell gone or not, so
    /// nothing the cell sent last is acted on after.
    pub(crate) fn serving(&self) -> Serving {
        let mut tree = self.tree();
        tree.serving = tree.serving.saturating_add(1);
        drop(tree);
        Serving(self.clone())
    }

    /// Whether nothing more that the run asks to remember is looked at: one held
    /// a secret, or it has asked as often as it may.
    pub(crate) fn asked_enough_of_memory(&self) -> bool {
        self.tree().asked_of_memory >= MOST_ASKED_OF_MEMORY
    }

    /// Counts one more question to the vault about what the run asks to
    /// remember: whether it may be asked.
    pub(crate) fn asks_of_memory(&self) -> bool {
        let mut tree = self.tree();
        let may = tree.asked_of_memory < MOST_ASKED_OF_MEMORY;
        if may {
            tree.asked_of_memory += 1;
        }
        may
    }

    /// What the run asked to remember holds a secret: it's answered no other
    /// such question. Whether that's the first.
    pub(crate) fn found_in_memory(&self) -> bool {
        let mut tree = self.tree();
        std::mem::replace(&mut tree.asked_of_memory, HELD_ONE) != HELD_ONE
    }

    /// Where the hit was on its way to, once there's been one.
    #[must_use]
    pub fn seen(&self) -> Option<SentTo> {
        self.tree().to
    }

    /// Whether its owner stopped it ([`HeldHit::stop`]).
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.tree().owner
    }

    /// Whether the owner's pause stopped it ([`HeldHit::pause`]).
    #[must_use]
    pub fn paused(&self) -> bool {
        self.tree().paused
    }

    /// Whether the tree is over, on a hit, its owner's Stop or their pause:
    /// nothing it sends after is read.
    #[must_use]
    pub fn over(&self) -> bool {
        let tree = self.tree();
        tree.to.is_some() || tree.owner || tree.paused
    }

    /// Notes a model call of the tree, and whether it was turned away for the
    /// key, as the broker saw its server answer (#1444).
    pub(crate) fn key_told(&self, refused: bool) {
        self.tree().seen.turned_away = refused.then_some(TurnedAway::Key);
    }

    /// Notes that the tree asks its model again: what its server said before
    /// is no longer why the run has no answer.
    pub(crate) fn asks_its_model(&self) {
        self.tree().seen.said = None;
    }

    /// Notes what the server said to the call just asked.
    pub(crate) fn server_told(&self, said: Option<ServerSaid>) {
        self.tree().seen.said = said;
    }

    /// What its server said to its last model call, when it answered that one
    /// with something that says why there's no answer (#1276).
    pub(crate) fn server_said(&self) -> Option<ServerSaid> {
        self.tree().seen.said
    }

    /// Notes that the model call just noted ([`Self::key_told`]) was turned
    /// away as the model's calls are used up `until` then.
    pub(crate) fn used_up_told(&self, until: i64) {
        self.tree().seen.turned_away = Some(TurnedAway::UsedUp { until });
    }

    /// Notes that the run has been put back as often as one may be, its
    /// model's calls used up each time: its own call may be too large to ever
    /// pass. Turned away once more, it isn't put back, and nothing waits for
    /// what its provider said to it.
    pub(crate) fn last_try(&self) {
        self.tree().seen.last_try = true;
    }

    /// Notes, before its run starts, that what it's given is noted only once
    /// it has: its session answers nothing until then
    /// ([`Self::until_marked`]).
    pub(crate) fn waits_for_marks(&self) {
        self.tree().unmarked = true;
    }

    /// What its run was given is noted.
    pub(crate) fn marked(&self) {
        self.tree().unmarked = false;
    }

    /// Waits until what its run was given is noted, for as long as `within`:
    /// whether it is. Not when the tree is over or `stop` is set first.
    pub(crate) fn until_marked(&self, stop: &AtomicBool, within: Duration) -> bool {
        let started = Instant::now();
        while self.tree().unmarked {
            if stop.load(Ordering::Acquire) || self.over() {
                return false;
            }
            if started.elapsed() >= within {
                return false;
            }
            std::thread::sleep(MARKS_POLL);
        }
        true
    }

    /// Whether it's its last try ([`Self::last_try`]).
    pub(crate) fn is_last_try(&self) -> bool {
        self.tree().seen.last_try
    }

    /// Notes that one of the tree's model calls was answered: from then on
    /// none tells of the key.
    pub(crate) fn model_answered(&self) {
        self.tree().seen.answered = true;
    }

    /// Whether one of its model calls was answered.
    pub(crate) fn had_answer(&self) -> bool {
        self.tree().seen.answered
    }

    /// Whether its last model call was turned away for the key, with none
    /// answered before it.
    pub(crate) fn key_refused(&self) -> bool {
        self.tree().seen.turned_away == Some(TurnedAway::Key)
    }

    /// Until when its model's calls are used up, when its last was turned away
    /// for that, with none answered before it.
    pub(crate) fn used_up(&self) -> Option<i64> {
        let turned_away = self.tree().seen.turned_away;
        match turned_away {
            Some(TurnedAway::UsedUp { until }) => Some(until),
            Some(TurnedAway::Key) | None => None,
        }
    }

    /// Notes that the tree did something, or may have: it isn't started over.
    pub(crate) fn acts(&self) {
        self.tree().seen.acted = true;
    }

    /// Whether it did something, or may have.
    pub(crate) fn acted(&self) -> bool {
        self.tree().seen.acted
    }

    /// The journal of the tree's run, which its subagents' sessions share
    /// (WO-053): `start`ed by the first session to ask, the run's own, since
    /// only that session can start a subagent.
    pub(crate) fn journal(&self, start: impl FnOnce() -> Shared) -> Shared {
        self.tree().journal.get_or_insert_with(start).clone()
    }

    /// Holds `cell`, a cell of this tree, for a hit to kill: at once if
    /// there's been one.
    pub(crate) fn hold<P: Supervised + Send + Sync + 'static>(&self, cell: &Arc<P>) {
        let weak = Arc::downgrade(cell);
        let cell: Held = weak;
        let mut tree = self.tree();
        if tree.to.is_none() && !tree.owner && !tree.paused {
            // A tree's runs come and go: what's left is what's alive.
            tree.cells.retain(|held| held.strong_count() > 0);
            tree.cells.push(cell);
        } else {
            drop(tree);
            kill(&cell);
        }
    }
}

/// What a check looks for under `config`: each secret in the vault, whoever
/// it's for, and each sign-in's password. A username isn't one, and nor is a
/// kept browser session's cookie. `keys` must
/// open the secrets and the sign-ins: the keeper's own, or those of a
/// broker with no keeper.
///
/// Each value is wiped when dropped.
///
/// # Errors
///
/// Why they couldn't all be read.
pub(crate) fn held_values(
    config: &Config,
    keys: &dyn OpensStores,
) -> Result<Vec<Zeroizing<Vec<u8>>>, String> {
    let root = config.vault.root.as_path();
    let unread = |error: &dyn std::fmt::Display| format!("the vault can't be read: {error}");
    let names: Vec<SecretName> = crate::vault_access::stored_names(root)
        .map_err(|error| unread(&error))?
        .into_iter()
        .filter(|name| name != RELEASED_RECORD)
        .filter_map(|name| name.parse().ok())
        .collect();
    let mut values = Vec::with_capacity(names.len());
    if !names.is_empty() {
        let vault = SealedVault::open(root, keys).map_err(|error| unread(&error))?;
        for name in &names {
            match vault.fetch(name) {
                Ok(secret) => values.push(Zeroizing::new(secret.as_bytes().to_vec())),
                // Removed since it was listed: no longer held.
                Err(hatchling_vault::Error::NotFound { .. }) => {}
                Err(error) => return Err(unread(&error)),
            }
        }
    }
    if let Some(sign_ins) = Credentials::through(None, config, keys) {
        for kept in sign_ins.list()? {
            let sign_in = sign_ins.sign_in(&kept.id)?;
            values.push(Zeroizing::new(
                sign_in.password.expose().as_bytes().to_vec(),
            ));
        }
    }
    Ok(values)
}

/// Whether `text` holds one of `values`, by the rules above: one answer for
/// all of them.
pub(crate) fn holds(values: &[Zeroizing<Vec<u8>>], text: &[u8]) -> bool {
    let forms: BTreeSet<&[u8]> = values
        .iter()
        .flat_map(|value| [value.as_slice(), value.trim_ascii()])
        .filter(|form| !form.is_empty())
        .collect();
    let whole = forms.contains(text);
    let long = forms
        .into_iter()
        .filter(|form| form.len() >= MIN_SCAN_BYTES)
        .map(|form| Zeroizing::new(form.to_vec()));
    whole || SecretSet::new(long).exposed_in(text)
}

/// Records one check by `caller`, for the run of `cell` if it was one, of a
/// text of `size` bytes, then gives its answer. One that can't be recorded
/// isn't given: as with a read, nothing is answered off the record.
///
/// # Errors
///
/// Why the check failed, or couldn't be recorded.
pub(crate) fn on_record(
    root: &Path,
    caller: Caller,
    cell: Option<&CellId>,
    size: u64,
    answer: Result<bool, String>,
) -> Result<bool, String> {
    let outcome = if answer.is_ok() {
        Outcome::Allowed
    } else {
        Outcome::Failed
    };
    record_check(
        root,
        caller,
        cell,
        size,
        answer.as_ref().ok().copied(),
        outcome,
    )
    .map_err(|error| error.to_string())?;
    answer
}

/// Who a check for `check` is recorded as, when the broker asks it.
pub(crate) fn broker(check: CheckFor) -> Caller {
    Caller::Broker {
        purpose: check.purpose().to_owned(),
    }
}

/// Whether `text` holds a secret: asked of `keeper`, or with none, of the
/// broker itself ([`check_here`]), for `check`, in the run of `cell` if it's
/// a run's.
///
/// # Errors
///
/// Why nothing is known: the keeper refused it, can't be reached, or the
/// check couldn't be made or recorded. A caller treats that as holding one.
pub(crate) fn check(
    keeper: Option<&Keeper>,
    config: &Config,
    keys: &dyn OpensStores,
    check: CheckFor,
    cell: Option<&CellId>,
    text: &[u8],
) -> Result<bool, String> {
    keeper.map_or_else(
        || check_here(config, keys, check, cell, text),
        |keeper| {
            keeper
                .contains(check, cell, text)
                .map_err(|error| error.to_string())
        },
    )
}

/// The address `url` as the text to check: as written, then as a site reads
/// it, each on a line of its own. Decoded once, as a site does: `%` escapes
/// everywhere, then with `+` as a space too, as a query is. A form that adds
/// nothing is left out.
pub(crate) fn as_read(url: &str) -> Vec<u8> {
    let written = url.as_bytes();
    let plain = decoded(written, false);
    let query = decoded(written, true);
    let mut text = written.to_vec();
    if plain != written {
        text.push(b'\n');
        text.extend_from_slice(&plain);
    }
    if query != plain {
        text.push(b'\n');
        text.extend_from_slice(&query);
    }
    text
}

/// `text` with its `%` escapes undone, and `+` as a space if `plus`. A `%`
/// that doesn't start an escape stands for itself.
fn decoded(text: &[u8], plus: bool) -> Vec<u8> {
    let digit = |byte: Option<&u8>| byte.and_then(|byte| char::from(*byte).to_digit(16));
    let mut plain = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = (byte == b'%')
            .then(|| Some((digit(after.first())? << 4) | digit(after.get(1))?))
            .flatten()
            .and_then(|value| u8::try_from(value).ok());
        if let Some(value) = escaped {
            plain.push(value);
            rest = after.get(2..).unwrap_or_default();
        } else {
            plain.push(if plus && byte == b'+' { b' ' } else { byte });
            rest = after;
        }
    }
    plain
}

/// The check, for a broker with no keeper, reading the secrets itself with
/// `keys`, and on the record as the keeper's are.
///
/// # Errors
///
/// As [`held_values`] and [`on_record`].
pub(crate) fn check_here(
    config: &Config,
    keys: &dyn OpensStores,
    check: CheckFor,
    cell: Option<&CellId>,
    text: &[u8],
) -> Result<bool, String> {
    let answer = held_values(config, keys).map(|values| holds(&values, text));
    on_record(
        &config.vault.root,
        broker(check),
        cell,
        u64::try_from(text.len()).unwrap_or(u64::MAX),
        answer,
    )
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
    use hatchling_core::ui::Concealed;
    use hatchling_vault::{MasterKey, Secret};

    use super::*;
    use crate::browser_credentials::{SignIn, SignInAnswer, SignInRequest};
    use crate::cell::Process;

    fn values(list: &[&[u8]]) -> Vec<Zeroizing<Vec<u8>>> {
        list.iter()
            .map(|value| Zeroizing::new(value.to_vec()))
            .collect()
    }

    /// A run whose marks are to come waits for them, as long as it's told to:
    /// not once they're there, it's over or its session is stopped. Any other
    /// waits for nothing.
    #[test]
    fn a_session_waits_until_what_its_run_was_given_is_noted() {
        let (on, off) = (AtomicBool::new(false), AtomicBool::new(true));
        let (long, short) = (Duration::from_secs(60), Duration::from_millis(20));
        assert!(HeldHit::default().until_marked(&on, Duration::ZERO));

        let hit = HeldHit::default();
        hit.waits_for_marks();
        let began = Instant::now();
        // One that never ends by itself is stopped here, so this fails and
        // doesn't hang.
        let last = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let session = scope.spawn(|| hit.until_marked(&last, short));
            let gave_up = (0..2000).any(|_| {
                std::thread::sleep(short / 2);
                session.is_finished()
            });
            last.store(true, Ordering::Release);
            assert!(gave_up, "nobody noted anything, and its time was up");
            assert!(!session.join().unwrap());
        });
        assert!(!hit.until_marked(&off, long), "its session is stopped");
        assert!(began.elapsed() < long, "and that ended the wait");

        std::thread::scope(|scope| {
            let session = scope.spawn(|| hit.clone().until_marked(&on, long));
            std::thread::sleep(short);
            assert!(!session.is_finished(), "it goes on only once they're there");
            hit.marked();
            assert!(session.join().unwrap());
        });
        assert!(hit.until_marked(&on, Duration::ZERO), "and from then on");

        let ended = HeldHit::default();
        ended.waits_for_marks();
        ended.stop();
        assert!(!ended.until_marked(&on, long), "its owner stopped it");
        assert!(began.elapsed() < long, "and that ended the wait");
    }

    /// A hit stays, the first one, and every clone in a run's tree sees it.
    #[test]
    #[allow(
        clippy::redundant_clone,
        reason = "clippy 1.85 takes the clone for unused: both ends are, here"
    )]
    fn a_hit_is_seen_across_a_tree_and_the_first_stays() {
        let hit = HeldHit::default();
        let child = hit.clone();
        assert_eq!(hit.seen(), None);
        child.record(SentTo::Search);
        hit.record(SentTo::Page);
        assert_eq!(hit.seen(), Some(SentTo::Search));
        assert_eq!(child.seen(), Some(SentTo::Search));
        assert_eq!(HeldHit::default().seen(), None, "another run's is its own");
        assert!(hit.over() && !hit.stopped(), "a hit isn't a Stop");
    }

    /// The owner's Stop ends a tree as a hit does: every cell held, there
    /// and then, and one held after; it's seen across the tree, and it is
    /// no hit (WO-051).
    #[test]
    #[allow(
        clippy::redundant_clone,
        reason = "clippy 1.85 takes the clone for unused: both ends are, here"
    )]
    fn a_stop_kills_each_cell_it_holds_and_is_no_hit() {
        let (hit, other) = (HeldHit::default(), HeldHit::default());
        let (parent, child, elsewhere) = (lingering(), lingering(), lingering());
        hit.hold(&parent);
        let tree = hit.clone();
        tree.hold(&child);
        other.hold(&elsewhere);
        assert!(!hit.over() && !hit.stopped());
        tree.stop();
        assert!(dies(&parent) && dies(&child), "the tree's cells are killed");
        assert!(hit.over() && hit.stopped(), "seen across the tree");
        assert_eq!(hit.seen(), None, "a Stop is no hit");
        let late = lingering();
        hit.hold(&late);
        assert!(dies(&late), "a cell held after the Stop dies as it's held");
        assert_eq!(elsewhere.try_wait().unwrap(), None, "another tree runs on");
        assert!(!other.over());
        let _ = elsewhere.terminate();
        assert!(dies(&elsewhere));
    }

    /// The owner's Stop of one schedule's run ends a subagent's cell with it
    /// (#1584), and not that of another run of the same store.
    #[test]
    fn a_stop_of_a_schedules_run_ends_a_childs_cell_too() {
        use crate::run_launcher::{Pausable, stop_scheduled};
        let root = Path::new("/a-childs-store");
        let (hit, other) = (HeldHit::default(), HeldHit::default());
        let _places = [("sch-a", "run-a", &hit), ("sch-b", "run-b", &other)]
            .map(|(schedule, run, hit)| Pausable::of(root, (schedule, run), hit, false));
        let (parent, child, elsewhere) = (lingering(), lingering(), lingering());
        hit.hold(&parent);
        hit.hold(&child);
        other.hold(&elsewhere);
        assert!(stop_scheduled(root, "sch-a", "run-a"));
        assert!(dies(&parent) && dies(&child), "the whole tree");
        assert_eq!(elsewhere.try_wait().unwrap(), None, "another run's");
        let _ = elsewhere.terminate();
        assert!(dies(&elsewhere));
    }

    /// The owner's pause kills each cell the tree holds, and one held
    /// after it, as a Stop does; it's neither a hit nor a Stop (WO-070).
    #[test]
    fn a_pause_kills_each_cell_it_holds_and_is_neither_a_hit_nor_a_stop() {
        let (hit, other) = (HeldHit::default(), HeldHit::default());
        let (parent, child, elsewhere) = (lingering(), lingering(), lingering());
        hit.hold(&parent);
        let tree = hit.clone();
        tree.hold(&child);
        other.hold(&elsewhere);
        assert!(!hit.over() && !hit.paused());
        // Paused from another thread, as the owner's pause comes.
        std::thread::spawn(move || tree.pause()).join().unwrap();
        assert!(dies(&parent) && dies(&child), "the tree's cells are killed");
        assert!(hit.over() && hit.paused(), "seen across the tree");
        assert!(
            hit.seen().is_none() && !hit.stopped(),
            "neither a hit nor a Stop"
        );
        let late = lingering();
        hit.hold(&late);
        assert!(dies(&late), "a cell held after the pause dies as it's held");
        assert!(!other.over() && !other.paused());
        assert_eq!(elsewhere.try_wait().unwrap(), None, "another tree runs on");
        let _ = elsewhere.terminate();
        assert!(dies(&elsewhere));
    }

    /// A pause ends what still runs, and leaves a run that was done be: one
    /// whose cells have all ended, with nothing they sent still being read.
    /// A run whose cell hasn't started yet isn't done (#1267).
    #[test]
    fn a_pause_leaves_a_run_that_was_done() {
        let ended = || {
            let cell = helper("exit 0");
            let started = Instant::now();
            while !cell.has_ended().unwrap() {
                assert!(started.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
            cell
        };
        let hit = HeldHit::default();
        let (done, child) = (ended(), ended());
        hit.hold(&done);
        hit.hold(&child);
        let sessions = [hit.serving(), hit.serving()];
        drop(sessions);
        assert!(!hit.pause() && !hit.over(), "done: it isn't the pause's");
        assert_eq!(done.try_wait().unwrap().map(|exit| exit.code), Some(0));

        let reading = HeldHit::default();
        let sent = ended();
        reading.hold(&sent);
        let [first, second] = [reading.serving(), reading.serving()];
        drop(first);
        assert!(
            reading.pause() && reading.paused(),
            "one session still reads what it sent"
        );
        drop(second);
        assert!(reading.pause(), "and it stays the pause's");

        let partly = HeldHit::default();
        let (over, running) = (ended(), lingering());
        partly.hold(&over);
        partly.hold(&running);
        assert!(partly.pause() && partly.paused(), "one cell still runs");
        assert!(dies(&running));

        let unstarted = HeldHit::default();
        assert!(unstarted.pause() && unstarted.paused(), "no cell yet");
    }

    /// `/bin/sh -c script`, supervised as a helper is.
    fn helper(script: &str) -> Arc<Process> {
        let started = std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .spawn()
            .unwrap();
        let process = hatchling_isolation::IsolationBackend::supervise(
            &hatchling_isolation::platform(),
            started,
        )
        .unwrap();
        Arc::new(Process::Local(process))
    }

    /// A helper that lives until it's killed, as a cell's does.
    fn lingering() -> Arc<Process> {
        helper("exec sleep 60")
    }

    /// Dead within five seconds, and reaped here. It can only die of a
    /// kill: nothing else ends it for a minute.
    fn dies(cell: &Process) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            if cell.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// A hit kills every cell of the tree there and then, with nothing
    /// looking at the runs, and only that tree's.
    #[test]
    fn a_hit_kills_each_cell_it_holds_at_once() {
        let (hit, other) = (HeldHit::default(), HeldHit::default());
        let (parent, child, elsewhere) = (lingering(), lingering(), lingering());
        hit.hold(&parent);
        hit.hold(&child);
        other.hold(&elsewhere);
        assert_eq!(parent.try_wait().unwrap(), None, "no hit: it runs on");
        hit.record(SentTo::Search);
        assert!(dies(&parent), "the cell that was running");
        assert!(dies(&child), "the rest of its tree");
        assert_eq!(elsewhere.try_wait().unwrap(), None, "another run's");
    }

    /// A run and its subagents share how often the vault is asked about what
    /// they'd have remembered. Once one of those held a secret it's asked no
    /// more, and only the first is news.
    #[test]
    fn a_tree_asks_so_often_of_its_memories() {
        let (hit, other) = (HeldHit::default(), HeldHit::default());
        let tree = [hit.clone(), hit];
        let asked = tree.iter().cycle().take_while(|run| run.asks_of_memory());
        let most = usize::try_from(MOST_ASKED_OF_MEMORY).unwrap();
        assert_eq!(asked.take(most + 1).count(), most);
        assert!(tree.iter().all(HeldHit::asked_enough_of_memory));
        assert!(other.asks_of_memory());
        assert!(other.found_in_memory());
        assert!(other.asked_enough_of_memory() && !other.asks_of_memory());
        assert!(!other.found_in_memory());
        assert_eq!(other.seen(), None, "its run goes on");
    }

    /// A cell started as the hit lands can't slip through: held after it,
    /// it dies as it's held.
    #[test]
    fn a_cell_held_after_a_hit_dies_as_it_is_held() {
        let hit = HeldHit::default();
        hit.record(SentTo::Page);
        let late = lingering();
        hit.hold(&late);
        assert!(dies(&late));
    }

    /// A kill reaches only what its run still has: a run that let go of its
    /// cell leaves nothing for a hit to find, and a cell already reaped is
    /// answered by the kernel through its pidfd, whatever its pid names
    /// now. Neither stops the cells after it.
    #[test]
    fn a_hit_reaches_nothing_that_has_ended() {
        let hit = HeldHit::default();
        let gone = lingering();
        hit.hold(&gone);
        drop(gone);
        let reaped = helper("exit 0");
        reaped.wait_deadline(Duration::from_secs(5)).unwrap();
        hit.hold(&reaped);
        let last = lingering();
        hit.hold(&last);
        assert_eq!(hit.tree().cells.len(), 2, "what has gone isn't kept");
        hit.record(SentTo::Website);
        assert!(reaped.terminate().is_ok(), "a reaped cell is no error");
        assert!(dies(&last));
    }

    /// An address is the text written, then what a site reads from it. A
    /// `%` that starts no escape stands, and a form that's the same as
    /// another isn't sent twice.
    #[test]
    fn an_address_is_checked_as_written_and_as_read() {
        let lines = |url: &str| {
            String::from_utf8_lossy(&as_read(url))
                .lines()
                .map(str::to_owned)
                .collect::<Vec<String>>()
        };
        assert_eq!(
            lines("https://a.example/plain"),
            ["https://a.example/plain"]
        );
        assert_eq!(
            lines("https://a.example/%73k%2dA"),
            ["https://a.example/%73k%2dA", "https://a.example/sk-A"]
        );
        assert_eq!(
            lines("https://a.example/a+b%2Bc"),
            [
                "https://a.example/a+b%2Bc",
                "https://a.example/a+b+c",
                "https://a.example/a b+c"
            ]
        );
        assert_eq!(
            lines("https://a.example/a+b"),
            ["https://a.example/a+b", "https://a.example/a b"]
        );
        for stands in ["100%", "%", "%4", "%zz", "%g1"] {
            assert_eq!(lines(stands), [stands], "{stands}");
        }
        assert_eq!(as_read("%41%ff"), b"%41%ff\nA\xff");
        // Decoded once: what's escaped twice reads as escaped once.
        assert_eq!(lines("%2541"), ["%2541", "%41"]);
        // What the whole check finds in it.
        let held = values(&[b"correct horse", b"sk-live-0123456789"]);
        assert!(holds(
            &held,
            &as_read("https://a.example/?k=%73k-live-0123456789")
        ));
        assert!(holds(&held, &as_read("https://a.example/?p=correct+horse")));
        assert!(holds(
            &held,
            &as_read("https://a.example/?p=correct%20horse")
        ));
        assert!(!holds(&held, &as_read("https://a.example/?k=sk-live")));
    }

    /// A value of the minimum length is found anywhere, and one a byte
    /// shorter only as the whole text: never inside anything, nor encoded.
    #[test]
    fn a_short_secret_matches_only_the_whole_text() {
        let long = b"exactly8";
        assert_eq!(long.len(), MIN_SCAN_BYTES);
        assert!(holds(&values(&[long]), b"say exactly8 here"));
        let short = b"seven-7";
        assert_eq!(short.len(), MIN_SCAN_BYTES - 1);
        let held = values(&[short]);
        assert!(holds(&held, short), "the whole text is the secret");
        assert!(!holds(&held, b"seven-7 "), "trailing space");
        assert!(!holds(&held, b" seven-7"), "leading space");
        assert!(!holds(&held, b"xxseven-7xx"), "inside a text");
        assert!(!holds(&held, b"seven-"), "a prefix");
        assert!(!holds(&held, hex(short).as_bytes()), "hex");
        assert!(
            !holds(&held, STANDARD_NO_PAD.encode(short).as_bytes()),
            "base64"
        );
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut hex, byte| {
            let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{byte:02x}"));
            hex
        })
    }

    /// A long enough value is found raw, as hex in either case, and as
    /// either base64 at any alignment; a part of it isn't.
    #[test]
    fn a_long_secret_is_found_raw_hex_and_base64() {
        let secret = b"sk-live-0123456789";
        let held = values(&[secret]);
        assert!(holds(&held, b"KEY=sk-live-0123456789;"));
        assert!(holds(&held, format!("x{}y", hex(secret)).as_bytes()));
        assert!(holds(&held, hex(secret).to_ascii_uppercase().as_bytes()));
        for lead in ["", "a", "ab"] {
            let stream = [lead.as_bytes(), secret, b"tail"].concat();
            assert!(
                holds(&held, STANDARD_NO_PAD.encode(&stream).as_bytes()),
                "base64 after {lead:?}"
            );
            assert!(
                holds(&held, URL_SAFE_NO_PAD.encode(&stream).as_bytes()),
                "url-safe base64 after {lead:?}"
            );
        }
        assert!(!holds(&held, b"sk-live-012345678"), "all but its last byte");
        assert!(!holds(&held, b"k-live-0123456789"), "all but its first");
        assert!(!holds(&held, b"nothing like it"));
    }

    /// Stored with a newline, a key is still found as it's used: trimmed.
    /// A value of nothing but space looks for nothing, and an empty text
    /// holds nothing.
    #[test]
    fn a_value_is_looked_for_as_it_is_used() {
        let held = values(&[b"sk-live-0123456789\n"]);
        assert!(holds(&held, b"KEY=sk-live-0123456789;"));
        assert!(holds(&held, b"sk-live-0123456789\nKEY"));
        let short = values(&[b" short\n"]);
        assert!(holds(&short, b"short"));
        assert!(holds(&short, b" short\n"));
        let blank = values(&[b" \n"]);
        assert!(!holds(&blank, b""));
        assert!(!holds(&blank, b"anything"));
        assert!(holds(&blank, b" \n"), "the value itself, whole");
        assert!(!holds(&[], b""));
        assert!(!holds(&[], b"anything"));
    }

    /// With no keeper, a broker checks every secret stored and every
    /// sign-in's password, whether any cell has had them, and not the
    /// released record; a sign-in's username isn't a secret. Each check is
    /// on the record: one answer, no name, and its size.
    #[test]
    fn with_no_keeper_the_broker_checks_all_it_holds_on_the_record() {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("held-check");
        config.vault.root = dir.0.join("vault");
        config.web.credentials = dir.0.join("sign-ins");
        let key = MasterKey::generate().unwrap();
        let vault = SealedVault::open(&config.vault.root, &key).unwrap();
        let store = |name: &str, value: &[u8]| {
            vault
                .store(
                    &name.parse().unwrap(),
                    &Secret::new(value.to_vec()).unwrap(),
                )
                .unwrap();
        };
        store("egress-api-example-com-443", b"egress-credential");
        store("search-brave", b"search-key-value");
        store(RELEASED_RECORD, br#"["a-released-name"]"#);
        let sign_ins = Credentials::through(None, &config, &key).unwrap();
        let kept = crate::browser_credentials::answer(
            &sign_ins,
            SignInRequest::Keep {
                profile_id: String::from("profile-1"),
                origin: String::from("https://a.example"),
                label: String::from("Work"),
                sign_in: SignIn {
                    username: Concealed::new(String::from("zoe-the-user")),
                    password: Concealed::new(String::from("sign-in-password")),
                },
                now: 1,
            },
        );
        assert!(matches!(kept, SignInAnswer::Kept { .. }), "{kept:?}");
        let held = [
            ("the credential", "egress-credential"),
            ("search's key", "search-key-value"),
            ("the password", "sign-in-password"),
        ];
        for (what, value) in held {
            let text = format!("a {value} b");
            assert_eq!(
                check_here(&config, &key, CheckFor::Web, None, text.as_bytes()),
                Ok(true),
                "{what}"
            );
        }
        for free in ["zoe-the-user", r#"["a-released-name"]"#, "nothing"] {
            assert_eq!(
                check_here(&config, &key, CheckFor::Web, None, free.as_bytes()),
                Ok(false),
                "{free}"
            );
        }
        let (accesses, unreadable) = crate::vault_access::read_log(&config.vault.root).unwrap();
        assert_eq!(unreadable, 0);
        assert_eq!(accesses.len(), 6);
        let first = accesses.first().unwrap();
        assert_eq!(first.caller, broker(CheckFor::Web));
        assert_eq!(first.action, crate::vault_access::CHECK_ACTION);
        assert!(first.names.is_empty(), "{first:?}");
        assert_eq!(first.size, Some(21));
        assert_eq!((first.found, first.outcome), (Some(true), Outcome::Allowed));
        let last = accesses.last().unwrap();
        assert_eq!((last.found, last.outcome), (Some(false), Outcome::Allowed));
    }

    /// A vault that can't be read answers no check, on the record, and
    /// neither does a check that can't be recorded. No secrets, and no
    /// vault, is simply none held.
    #[test]
    fn a_check_that_cannot_be_made_or_recorded_answers_nothing() {
        let mut config = crate::api_auth::tests::owner_config(None);
        let dir = crate::api_auth::tests::scratch("held-check-fails");
        config.vault.root = dir.0.join("vault");
        config.web.credentials = std::path::PathBuf::new();
        let key = MasterKey::generate().unwrap();
        let here =
            |keys: &dyn OpensStores| check_here(&config, keys, CheckFor::Harness, None, b"x");
        assert_eq!(here(&key), Ok(false));
        SealedVault::open(&config.vault.root, &key)
            .unwrap()
            .store(
                &"token".parse().unwrap(),
                &Secret::new(b"a-held-value".to_vec()).unwrap(),
            )
            .unwrap();
        let wrong = MasterKey::generate().unwrap();
        let failed = here(&wrong).unwrap_err();
        assert!(!failed.contains("a-held-value"), "the error shows a value");
        let (accesses, _) = crate::vault_access::read_log(&config.vault.root).unwrap();
        let [only] = accesses.as_slice() else {
            unreachable!("{accesses:?}");
        };
        assert_eq!((only.found, only.outcome), (None, Outcome::Failed));
        // Here the log itself can't be written: nothing is answered.
        std::fs::create_dir(dir.0.join("vault-log")).unwrap();
        std::fs::create_dir(
            dir.0
                .join("vault-log")
                .join(crate::vault_access::ACCESS_LOG),
        )
        .unwrap();
        let asked = broker(CheckFor::Harness);
        assert!(on_record(&dir.0.join("vault-log"), asked.clone(), None, 1, Ok(true)).is_err());
        assert_eq!(
            on_record(&dir.0.join("vault"), asked, None, 1, Ok(true)),
            Ok(true)
        );
    }

    /// The access log's word for each check, which the owner reads: none is
    /// changed or lost by accident.
    #[test]
    fn each_check_has_its_own_word_in_the_access_log() {
        for (check, purpose) in [
            (CheckFor::Harness, "harness-check"),
            (CheckFor::Web, "web-check"),
            (CheckFor::Search, "search-check"),
            (CheckFor::Typed, "typed-check"),
            (CheckFor::FileIn, "file-in-check"),
            (CheckFor::FileOut, "file-out-check"),
            (CheckFor::Record, "record-check"),
            (CheckFor::MemoryEdit, "memory-edit-check"),
            (CheckFor::Said, "said-check"),
        ] {
            assert_eq!(check.purpose(), purpose);
        }
    }
}
