//! Where a schedule's run got to, kept for its owner to see.
//!
//! A run that stops at a limit says what's done and what's left. The broker
//! keeps a copy of that answer, one a schedule, until a run of it ends
//! without a limit. No run is given it: it's shown to the owner, who can
//! clear it.
//!
//! - **The broker's own doing.** No session op writes, reads or clears it, and
//!   no run's configuration says where it is. The owner's app alone asks for
//!   it ([`crate::api_ops`]).
//! - **Only what the owner was shown.** The output gate let the answer
//!   through as it was written ([`judged`]), or there's no note. An answer
//!   that waits to be sent leaves its note once it is.
//! - **After the answer.** It's kept once the answer is delivered
//!   ([`settle`]), and what goes wrong with it is only logged: no answer
//!   waits for it or fails with it.
//! - **Short-lived.** It goes with an answer without a limit, a change or the
//!   removal of its schedule, another model, a run stopped for a secret, and
//!   after [`MAX_AGE_MS`], looked at by anybody or not ([`tidy`]). After
//!   [`MAX_RUNS`] runs in a row that stopped short, nothing of theirs is
//!   carried on.
//! - **A clear holds.** It's counted ([`CLEARS`]) and its time is kept, so a
//!   run begun before it leaves nothing after it, whatever the clock says.
//! - **It may be thrown away.** Without its key nothing opens it: it's emptied
//!   then, and a start, a rekey, a look or a clear goes on ([`lost_key`]).
//! - **Sealed**, in `Store::NOTES`, beside the schedules. Each reset clears
//!   that store, and no backup holds it ([`crate::backup`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use hatchling_core::ScheduleSpec;
use hatchling_core::run_failure as status;
use hatchling_core::ui::{ScheduleNote, UiActionResult};
use hatchling_scheduler::{Ending, RunRequest, Schedule, Store as _, TickReport, Timestamp};
use hatchling_vault::{OpensStores, SealedVault, Store};
use serde::{Deserialize, Serialize};

use crate::error::damaged_at;
use crate::schedule_ops::{SealedScheduleStore, damaged_entry};
use crate::sealed_blobs::{self, Failure};
use crate::{Config, SchedulerConfig};

/// The most a note holds, in bytes.
pub const MAX_BYTES: usize = 4096;

/// The most runs in a row whose notes count as one row. The next begins
/// another, with its own text alone, so what one of them read can't be
/// carried on for good.
pub const MAX_RUNS: u32 = 8;

/// How long a note stays from the first of those runs: 7 days.
pub const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// The most notes kept, the oldest dropped first.
const MAX_NOTES: usize = 64;

/// How many bytes of notes one answer to the app holds, as they're sent: well
/// within a frame, with one note more, each byte of it escaped.
const PAGE_BYTES: usize = 32 * 1024;
const _: () = assert!(hatchling_core::carried::fits(
    PAGE_BYTES + hatchling_core::carried::json(MAX_BYTES),
    1024,
    hatchling_core::MAX_FRAME_BYTES
));

/// Held around each change of the store, from its read to its write. The
/// schedules' own lock may be taken with it held, and never the other way
/// round.
static NOTES: Mutex<()> = Mutex::new(());

/// The runs that ended and whose schedules' notes aren't settled yet
/// ([`settle`]). In memory alone: a restart in between leaves the note there
/// was.
static ENDED: Mutex<Vec<Ended>> = Mutex::new(Vec::new());

/// How often the note of each schedule of a store was cleared since this
/// process started, and, with no schedule named, all of them were.
///
/// No run outlives the process, so this alone says whether one began before a
/// clear: also when the clock was set back in between, and when the clear
/// couldn't be written.
static CLEARS: Mutex<BTreeMap<(PathBuf, Option<String>), u64>> = Mutex::new(BTreeMap::new());

/// How often the note of `schedule`, in the store at `root`, was cleared by
/// now: alone, and with all the others.
fn clears(root: &Path, schedule: &str) -> (u64, u64) {
    let counts = CLEARS.lock().unwrap_or_else(PoisonError::into_inner);
    let of = |whose: Option<&str>| {
        let count = counts.get(&(root.to_path_buf(), whose.map(str::to_owned)));
        count.copied().unwrap_or_default()
    };
    (of(Some(schedule)), of(None))
}

/// The note of `schedule`, in the store at `root`, or all of them with none
/// named, is about to be cleared. Before the store changes: a run that begins
/// from here on was given nothing of what goes, and one that began earlier
/// leaves nothing from here on.
fn count_clear(root: &Path, schedule: Option<&str>) {
    *CLEARS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry((root.to_path_buf(), schedule.map(str::to_owned)))
        .or_default() += 1;
}

/// One schedule's note, as it's kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Note {
    /// The schedule.
    schedule: String,
    /// What the run answered: its beginning.
    text: String,
    /// Whether the answer was longer.
    cut: bool,
    /// When that run ended, in Unix milliseconds.
    at: i64,
    /// When the first of the runs in a row did.
    first: i64,
    /// How many runs in a row stopped short: this one, those before it, and
    /// those that left nothing since.
    runs: u32,
    /// What the schedule was then: its task, its time and its place
    /// ([`plan_of`]).
    plan: String,
    /// The model it ran on ([`model_id`]).
    model: String,
}

impl Note {
    /// Whether it's past its time at `now`. So is one from a time to come: the
    /// clock was set back, and how old it is isn't known.
    const fn expired(&self, now: i64) -> bool {
        now < self.first || now - self.first > MAX_AGE_MS
    }
}

/// All the store keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    notes: Vec<Note>,
    /// When each schedule's note was last cleared, in Unix milliseconds.
    #[serde(default)]
    cleared: BTreeMap<String, i64>,
    /// When all of them last were.
    #[serde(default)]
    all_cleared: i64,
}

impl Kept {
    fn drop_note(&mut self, schedule: &str) {
        self.notes.retain(|note| note.schedule != schedule);
    }

    /// Lets go of what's past its time at `now`, and of the oldest notes past
    /// [`MAX_NOTES`]. No run goes on for as long as a clear's time is kept.
    fn tidy(&mut self, now: i64) {
        self.notes.retain(|note| !note.expired(now));
        self.notes.sort_by_key(|note| note.at);
        let over = self.notes.len().saturating_sub(MAX_NOTES);
        self.notes.drain(..over);
        let counts = |at: i64| now.saturating_sub(at).saturating_abs() <= MAX_AGE_MS;
        self.cleared.retain(|_, at| counts(*at));
        if !counts(self.all_cleared) {
            self.all_cleared = 0;
        }
    }

    /// Whether a note that `was` holds isn't here, word for word.
    fn lacks_one_of(&self, was: &Self) -> bool {
        was.notes.iter().any(|old| {
            let has = |new: &Note| new.schedule == old.schedule && new.text == old.text;
            !self.notes.iter().any(has)
        })
    }

    /// Whether a run of `schedule` that began at `begun` may leave a note at
    /// `now`: not when it began before a clear of it, nor when that can't be
    /// told, as the clock was set back since.
    fn takes(&self, schedule: &str, begun: i64, now: i64) -> bool {
        let cleared = self.cleared.get(schedule).copied().unwrap_or_default();
        begun > cleared.max(self.all_cleared) && begun <= now
    }

    /// A run of `schedule` left nothing a note could be made of: the note there
    /// was stays, one run older.
    fn count(&mut self, schedule: &str) {
        for note in &mut self.notes {
            if note.schedule == schedule {
                note.runs = note.runs.saturating_add(1);
            }
        }
        self.notes.retain(|note| note.runs <= MAX_RUNS);
    }

    /// Keeps `text`, which `ended` answered, as its schedule's note at `now`, in
    /// place of the one there was. `cut` says that the answer was longer.
    fn write(&mut self, ended: &Ended, plan: &str, (text, cut): (&str, bool), now: i64) {
        // A run that began once that one was past its time starts anew.
        let before = self
            .notes
            .iter()
            .find(|note| note.schedule == ended.schedule)
            .filter(|note| note.plan == plan && note.model == ended.model)
            .map(|note| (note.first, note.runs));
        self.drop_note(&ended.schedule);
        if !self.takes(&ended.schedule, ended.begun, now) {
            return;
        }
        // The ninth in a row begins another: its own text, and nothing of
        // theirs. Once runs are given notes, one after the eighth isn't.
        let (first, earlier) = before
            .filter(|(_, runs)| *runs < MAX_RUNS)
            .unwrap_or((ended.at, 0));
        let runs = earlier.saturating_add(1);
        self.notes.push(Note {
            schedule: ended.schedule.clone(),
            text: text.to_owned(),
            cut,
            at: ended.at,
            first,
            runs,
            plan: plan.to_owned(),
            model: ended.model.clone(),
        });
    }
}

/// What a run may leave a note of: made before it starts, and given back as it
/// ends.
#[derive(Debug, Clone)]
pub(crate) struct Begun {
    root: PathBuf,
    schedule: String,
    /// When, in Unix milliseconds.
    at: i64,
    /// How often its note had been cleared by then ([`clears`]).
    clears: (u64, u64),
    /// What its schedule was then. None when that couldn't be read, or wasn't
    /// what the run was asked for: then it leaves no note, and drops the one
    /// there is.
    plan: Option<String>,
}

/// How a run ended, as far as its schedule's note goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum How {
    /// With an answer at a limit: its beginning, and whether there was more.
    AtALimit(String, bool),
    /// With an answer and no limit, or for a secret: the note goes.
    Done,
    /// With no answer, or an empty one at a limit: the note there was stays,
    /// one run older.
    Nothing,
}

/// A run that ended.
#[derive(Debug, Clone)]
struct Ended {
    root: PathBuf,
    schedule: String,
    run: String,
    begun: i64,
    /// When it did, in Unix milliseconds.
    at: i64,
    clears: (u64, u64),
    plan: Option<String>,
    model: String,
    how: How,
    /// Whether the output gate let its answer through as written: none while
    /// it hasn't judged it.
    passed: Option<bool>,
}

impl Ended {
    /// Whether its answer may still be sent, going by what the dispatcher says
    /// of the schedules it has dealt with since: none when it couldn't look.
    ///
    /// Such an answer waits in the schedules' store, as in a pause, or for
    /// that to be read or written again. One that's parked, or whose run is
    /// over without it, isn't sent from there any more.
    fn waits(&self, report: Option<&TickReport>) -> bool {
        let unjudged = matches!(self.how, How::AtALimit(..)) && self.passed.is_none();
        let is_over = report.is_some_and(|report| {
            // What the schedule came to is dealt with before it runs again:
            // started in the same look, this is the run that was started.
            let started = report.launched.iter().any(|(id, _)| *id == self.schedule);
            let over = [
                &report.delivered,
                &report.parked,
                &report.stopped,
                &report.removed,
                &report.failed_again,
            ];
            !started && over.into_iter().any(|ids| ids.contains(&self.schedule))
        });
        unjudged && !is_over
    }
}

fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// What `model`, an endpoint and a name, is known by here.
fn model_id(model: Option<(&str, &str)>) -> String {
    let (endpoint, name) = model.unwrap_or_default();
    sealed_blobs::key_of(&[endpoint.as_bytes(), name.as_bytes()])
}

/// The model runs are given now.
fn model_now(scheduler: &SchedulerConfig) -> String {
    let server = crate::model_choice::server(scheduler);
    model_id(server.endpoint.as_deref().zip(server.name.as_deref()))
}

/// What `schedule` is, of what its owner may change of it: none when no run of
/// it leaves a note. One does that repeats, that its owner may change, and that
/// an agent runs for the main chat.
fn plan_of(schedule: &Schedule) -> Option<String> {
    let repeats = !matches!(schedule.when, ScheduleSpec::Once { .. });
    let leaves = repeats
        && schedule.script.is_none()
        && schedule.asked_in.is_none()
        && crate::schedule_ops::owner_may_change(schedule);
    let when = serde_json::to_vec(&schedule.when).ok()?;
    let (task, place) = (schedule.task.as_bytes(), schedule.channel.as_bytes());
    leaves.then(|| sealed_blobs::key_of(&[task, &when, place]))
}

/// What `request`'s run may leave a note of, as it's about to start. None for a
/// run that isn't a schedule's, and for one whose schedule keeps no note.
pub(crate) fn begins(
    config: &Config,
    keys: &dyn OpensStores,
    request: &RunRequest,
) -> Option<Begun> {
    let of_a_schedule = !request.chat
        && request.event.is_none()
        && request.feed.is_none()
        && request.space.is_none()
        && request.side.is_none();
    if !of_a_schedule {
        return None;
    }
    let root = Notes::of(config, keys)?.root.to_path_buf();
    let schedule = request.schedule_id.clone();
    // Before the schedule is read: a change that lands after that is a clear
    // after this.
    let (begun, clears) = (now_ms(), clears(&root, &schedule));
    let plan = match SealedScheduleStore::new(&config.scheduler.root, keys).load() {
        Ok(all) => {
            let found = all.iter().find(|one| one.id == schedule)?;
            // Changed since this run was taken up: it does what it was asked
            // to, and not what the schedule is now.
            let asked = found.task == request.task && found.channel == request.channel;
            asked.then_some(plan_of(found)?)
        }
        Err(error) => {
            tracing::warn!(%schedule, %error, "a run leaves no note of where it got to: its schedule can't be read");
            None
        }
    };
    Some(Begun {
        root,
        schedule,
        at: begun,
        clears,
        plan,
    })
}

/// Whether an agent that exited `code` answered as its steps, its room, its
/// time or its tokens ran out. One that was ended for repeating itself isn't
/// among them: it was getting nowhere.
fn ran_out(code: i32) -> bool {
    [
        status::ANSWERED_OUT_OF_STEPS,
        status::ANSWERED_OUT_OF_ROOM,
        status::ANSWERED_OUT_OF_TIME,
        status::ANSWERED_OUT_OF_TOKENS,
    ]
    .into_iter()
    .any(|limit| code == i32::from(limit))
}

/// The beginning of `text` that a note holds, and whether there's more of it.
///
/// An agent that runs out says what's done and what's left first
/// (`last_words`, in the agent), so the end is what goes: at a space, when
/// there's one near.
fn beginning(text: &str) -> (&str, bool) {
    /// How far back from the limit a space is looked for.
    const NEAR: usize = 200;
    let text = text.trim();
    if text.len() <= MAX_BYTES {
        return (text, false);
    }
    let end = (0..=MAX_BYTES)
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or_default();
    let most = text.get(..end).unwrap_or_default();
    let kept = most
        .rfind(char::is_whitespace)
        .filter(|at| *at >= end.saturating_sub(NEAR))
        .and_then(|at| most.get(..at))
        .unwrap_or(most);
    (kept.trim_end(), true)
}

/// What a run that ended with `result`, and as `ending` says if that's known,
/// does to its schedule's note. None when it's put back or turned away,
/// and was no run.
fn how(result: &Result<String, String>, ending: Option<Ending>) -> Option<How> {
    let Ok(text) = result else {
        return match ending {
            Some(Ending::Stopped(_)) => Some(How::Done),
            Some(Ending::KeyRefused { acted: false } | Ending::CallsUsedUp { .. }) => None,
            None
            | Some(
                Ending::Exited(_)
                | Ending::TimedOut
                | Ending::OutOfMemory
                | Ending::OwnerStopped
                | Ending::Paused
                | Ending::KeyRefused { acted: true },
            ) => Some(How::Nothing),
        };
    };
    let at_a_limit = matches!(ending, Some(Ending::Exited(code)) if ran_out(code));
    let (text, cut) = beginning(text);
    Some(match (at_a_limit, text.is_empty()) {
        (true, false) => How::AtALimit(text.to_owned(), cut),
        (true, true) => How::Nothing,
        (false, _) => How::Done,
    })
}

impl Begun {
    /// The run, in the cell `run` and on `model`, ended with `result`, and how
    /// if it's known: [`settle`] has its schedule's note follow.
    pub(crate) fn ended(
        self,
        run: &str,
        model: Option<(&str, &str)>,
        result: &Result<String, String>,
        ending: Option<Ending>,
    ) {
        let Some(how) = how(result, ending) else {
            return;
        };
        let ended = Ended {
            root: self.root,
            schedule: self.schedule,
            run: run.to_owned(),
            begun: self.at,
            at: now_ms(),
            clears: self.clears,
            plan: self.plan,
            model: model_id(model),
            how,
            passed: None,
        };
        ENDED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(ended);
    }
}

/// The output gate judged `text`, what the run `run` had to say, for its owner:
/// whether they were shown it as it's written.
pub(crate) fn judged(run: Option<&str>, text: &str, passed: bool) {
    let Some(run) = run else {
        return;
    };
    let mut ended = ENDED.lock().unwrap_or_else(PoisonError::into_inner);
    for one in ended.iter_mut().filter(|one| one.run == run) {
        if let How::AtALimit(beginning, _) = &one.how {
            // What was judged has to be what's kept. Once it wasn't shown,
            // it stays so.
            let passed = passed && text.contains(beginning.as_str());
            one.passed = Some(passed && one.passed.unwrap_or(true));
        }
    }
}

/// Has the notes of `config`'s schedules follow what their runs came to since
/// the last time.
///
/// Called once what those said is delivered, with the dispatcher's `report` of
/// it: none when it couldn't look. An answer that still waits to be sent keeps
/// its place until it is; one that's parked, as nobody could be shown it, leaves
/// no note.
pub(crate) fn settle(config: &Config, keys: &dyn OpensStores, report: Option<&TickReport>) {
    let Some(notes) = Notes::of(config, keys) else {
        return;
    };
    for one in &over(notes.root, report) {
        if let Err(error) = notes.follow(one, now_ms()) {
            tracing::error!(schedule = %one.schedule, %error, "the note of where a schedule's run got to isn't kept as it should be");
        }
    }
}

/// The runs of the store at `root` that ended and whose answers don't wait any
/// more, in their order: the others stay in [`ENDED`].
fn over(root: &Path, report: Option<&TickReport>) -> Vec<Ended> {
    let mut all = ENDED.lock().unwrap_or_else(PoisonError::into_inner);
    let mut ended = std::mem::take(&mut *all).into_iter();
    let mut over = Vec::new();
    while let Some(one) = ended.next() {
        // A schedule runs again once its last answer is dealt with.
        let ran_again = || {
            let mut later = ended.as_slice().iter();
            later.any(|next| next.root == one.root && next.schedule == one.schedule)
        };
        if one.root != root || (one.waits(report) && !ran_again()) {
            all.push(one);
        } else {
            over.push(one);
        }
    }
    drop(all);
    over
}

/// Whether `error` says that a store's key is missing, damaged, or doesn't
/// unwrap. Nothing opens the store again then. A store whose key this process
/// wasn't handed, as with the vault locked, isn't such a one.
pub(crate) const fn lost_key(error: &hatchling_vault::Error) -> bool {
    matches!(
        error,
        hatchling_vault::Error::StoreKeyMissing { .. }
            | hatchling_vault::Error::StoreKeyMalformed { .. }
            | hatchling_vault::Error::StoreKeyRefused { .. }
    )
}

/// Empties the notes' store at `root`, unopened, as its key is lost: `why`.
///
/// Only for that store: its notes may be thrown away. The caller has made sure
/// that the keys it has are this vault's. No link is followed, and a directory
/// in there, which isn't the store's, stays.
///
/// # Errors
///
/// Why some of it is still there.
pub(crate) fn empty_unopened(root: &Path, why: &hatchling_vault::Error) -> std::io::Result<()> {
    tracing::error!(%why, root = %root.display(), "nothing opens the notes of where schedules' runs got to any more: they're removed");
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// The notes, in their sealed store.
struct Notes<'k> {
    config: &'k Config,
    root: &'k Path,
    keys: &'k dyn OpensStores,
}

/// What was read of them.
enum Read {
    /// All of it.
    Whole(Kept),
    /// It's there, and not as it was written: why.
    Damaged(String),
}

fn key() -> String {
    sealed_blobs::key_of(&[b"notes"])
}

fn failed(what: &str, error: &Failure) -> String {
    format!("the notes' store couldn't {what}: {error:?}")
}

impl<'k> Notes<'k> {
    /// The notes `config` gives the broker, opened with `keys`: none with
    /// scheduling off, and in a run's own session.
    fn of(config: &'k Config, keys: &'k dyn OpensStores) -> Option<Self> {
        let root = config.scheduler.notes.as_path();
        (!root.as_os_str().is_empty()).then_some(Self { config, root, keys })
    }

    /// The store, opened. One whose key is lost is emptied first
    /// ([`lost_key`]): with [`NOTES`] held, so nothing is written there
    /// meanwhile.
    fn vault(&self) -> Result<SealedVault<'_>, String> {
        let open = || SealedVault::open_in(self.root, self.keys, Store::NOTES);
        let opened = match open() {
            Err(error) if lost_key(&error) && self.keys_hold() => {
                empty_unopened(self.root, &error).map_err(|error| {
                    format!("the notes that nothing opens can't be removed: {error}")
                })?;
                open()
            }
            opened => opened,
        };
        opened.map_err(|error| format!("the notes' store can't be opened: {error}"))
    }

    /// Whether the keys the broker has are this vault's: they open the
    /// schedules, which have a key of their own by the time one has a note.
    fn keys_hold(&self) -> bool {
        let root = self.config.scheduler.root.as_path();
        root.join(hatchling_vault::STORE_KEY_FILE).is_file()
            && SealedVault::open_in(root, self.keys, Store::SCHEDULES).is_ok()
    }

    fn read(vault: &SealedVault<'_>) -> Result<Read, String> {
        Ok(match sealed_blobs::read(vault, &key()) {
            Ok(None) => Read::Whole(Kept::default()),
            Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
                Ok(kept) => Read::Whole(kept),
                Err(error) => Read::Damaged(damaged_at(&error)),
            },
            Err(Failure::Corrupt) => Read::Damaged(String::from("a part of it is missing")),
            Err(Failure::Vault(error)) if damaged_entry(&error) => Read::Damaged(error.to_string()),
            Err(error @ (Failure::Vault(_) | Failure::TooLarge { .. })) => {
                return Err(failed("read them", &error));
            }
        })
    }

    /// Reads them, lets `change` change them at `now`, and writes what it made
    /// of them, with nothing else at them from the read to the write.
    ///
    /// Damaged ones are let go of first: which clears they held isn't known, so
    /// that's one of all. So is what's there when a note of it goes: written
    /// over, a part of it that couldn't be removed would stay, and nobody
    /// would know. When what's made of them can't be written, as on a full
    /// disk, what was there goes, and it's tried once more: a note that should
    /// be gone never stays for want of room.
    fn change(&self, now: i64, change: impl FnOnce(&mut Kept)) -> Result<(), String> {
        let _alone = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        let vault = self.vault()?;
        let (was, mut kept) = match Self::read(&vault)? {
            Read::Whole(kept) => (Some(kept.clone()), kept),
            Read::Damaged(why) => {
                tracing::error!(%why, "the notes of where schedules' runs got to are damaged: they're let go of");
                self.discard(&vault)?;
                let all_cleared = now;
                (
                    None,
                    Kept {
                        all_cleared,
                        ..Kept::default()
                    },
                )
            }
        };
        kept.tidy(now);
        change(&mut kept);
        kept.tidy(now);
        if was.as_ref() == Some(&kept) {
            return Ok(());
        }
        let bytes =
            serde_json::to_vec(&kept).map_err(|error| format!("the notes don't write: {error}"))?;
        // What can't be removed is still written over: then no note that went
        // is read again, and the caller is told that some of it may be there.
        let gone = if was.is_some_and(|was| kept.lacks_one_of(&was)) {
            self.discard(&vault).or_else(|_| self.discard(&vault))
        } else {
            Ok(())
        };
        let Err(error) = sealed_blobs::write(&vault, &key(), &bytes) else {
            return gone;
        };
        let error = failed("write them", &error);
        tracing::error!(%error, "the notes of where schedules' runs got to are let go of");
        self.discard(&vault)?;
        sealed_blobs::write(&vault, &key(), &bytes).map_err(|error| {
            // What of it was written goes too, as far as it can.
            let _ = self.discard(&vault);
            failed("write them", &error)
        })
    }

    fn discard(&self, vault: &SealedVault<'_>) -> Result<(), String> {
        sealed_blobs::discard(vault, self.root, &key())
            .map(drop)
            .map_err(|error| failed("let go of them", &error))
    }

    /// What each schedule that keeps a note is now.
    fn plans(&self) -> Result<BTreeMap<String, String>, String> {
        SealedScheduleStore::new(&self.config.scheduler.root, self.keys)
            .load()
            .map(|all| {
                all.iter()
                    .filter_map(|one| Some((one.id.clone(), plan_of(one)?)))
                    .collect()
            })
            .map_err(|error| format!("the schedules can't be read: {error}"))
    }

    /// The plan of `ended`'s schedule, when it and the model are what they were
    /// as that run began, and its note wasn't cleared since.
    fn same_plan(&self, ended: &Ended) -> Option<String> {
        if ended.clears != clears(self.root, &ended.schedule) {
            return None;
        }
        let mut plans = self
            .plans()
            .inspect_err(|error| {
                tracing::error!(%error, "a run leaves no note of where it got to");
            })
            .ok()?;
        let plan = plans.remove(&ended.schedule)?;
        let same =
            ended.plan.as_ref() == Some(&plan) && ended.model == model_now(&self.config.scheduler);
        same.then_some(plan)
    }

    /// Has the note of `ended`'s schedule follow what that run came to.
    fn follow(&self, ended: &Ended, now: i64) -> Result<(), String> {
        let passed = match &ended.how {
            How::AtALimit(text, cut) if ended.passed == Some(true) => Some((text.as_str(), *cut)),
            How::AtALimit(..) | How::Done | How::Nothing => None,
        };
        self.change(now, |kept| {
            if let Some(answer) = passed {
                // Looked at with the notes held: a change or a removal that
                // lands after this clears what's kept here.
                match self.same_plan(ended) {
                    Some(plan) => kept.write(ended, &plan, answer, now),
                    None => kept.drop_note(&ended.schedule),
                }
                return;
            }
            match (&ended.how, ended.passed) {
                // Nobody is shown it now: as if there had been no answer.
                (How::Nothing, _) | (How::AtALimit(..), None) => kept.count(&ended.schedule),
                (How::Done, _) | (How::AtALimit(..), Some(_)) => kept.drop_note(&ended.schedule),
            }
        })
    }

    /// Those the owner can be shown at `now`, the newest first. What's past its
    /// time, of a schedule that isn't what it was, or of another model than runs
    /// are given now is let go of, not only hidden.
    fn shown(&self, now: i64) -> Result<Vec<Note>, String> {
        let alone = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        let was = match Self::read(&self.vault()?)? {
            Read::Whole(kept) => kept,
            Read::Damaged(why) => return Err(format!("the notes are damaged: {why}")),
        };
        drop(alone);
        if was.notes.is_empty() {
            return Ok(Vec::new());
        }
        let (plans, model) = (self.plans()?, model_now(&self.config.scheduler));
        let holds = |note: &Note| {
            let same = plans.get(&note.schedule) == Some(&note.plan);
            !note.expired(now) && same && note.model == model
        };
        let (mut shown, gone): (Vec<Note>, Vec<Note>) = was.notes.into_iter().partition(holds);
        if !gone.is_empty() {
            let done = self.change(now, |kept| kept.notes.retain(|note| !gone.contains(note)));
            if let Err(error) = done {
                tracing::error!(%error, "a note that isn't shown any more is still kept");
            }
        }
        shown.sort_by_key(|note| std::cmp::Reverse(note.at));
        Ok(shown)
    }

    /// The note of `schedule` goes, and no run of it begun before `now` leaves
    /// one.
    fn forget_one(&self, schedule: &str, now: i64) -> Result<(), String> {
        count_clear(self.root, Some(schedule));
        self.change(now, |kept| {
            kept.drop_note(schedule);
            kept.cleared.insert(schedule.to_owned(), now);
        })
    }
}

/// The notes of `config`'s schedules, for their owner: those after the one of
/// the schedule `after`, as many as one answer holds.
pub(crate) fn list(config: &Config, keys: &dyn OpensStores, after: Option<&str>) -> UiActionResult {
    let shown =
        Notes::of(config, keys).map_or_else(|| Ok(Vec::new()), |notes| notes.shown(now_ms()));
    match shown {
        Ok(all) => page(all, after),
        Err(error) => {
            tracing::error!(%error, "where schedules' runs got to can't be read");
            UiActionResult::ScheduleNotes {
                notes: Vec::new(),
                next: None,
                unread: true,
            }
        }
    }
}

/// The page of `all` after the schedule `after`. With that one gone since, the
/// list begins again.
fn page(all: Vec<Note>, after: Option<&str>) -> UiActionResult {
    let from = after
        .and_then(|after| all.iter().position(|note| note.schedule == after))
        .map_or(0, |at| at + 1);
    let mut notes: Vec<ScheduleNote> = Vec::new();
    let (mut bytes, mut next) = (0, None);
    for note in all.into_iter().skip(from) {
        let note = ScheduleNote {
            schedule_id: note.schedule,
            text: note.text,
            at: note.at.div_euclid(1000),
            cut: note.cut,
        };
        bytes += serde_json::to_vec(&note).map_or(PAGE_BYTES, |sent| sent.len());
        if bytes > PAGE_BYTES && !notes.is_empty() {
            next = notes.last().map(|last| last.schedule_id.clone());
            break;
        }
        notes.push(note);
    }
    UiActionResult::ScheduleNotes {
        notes,
        next,
        unread: false,
    }
}

/// The owner clears the note of `schedule`, one of those there are: nothing is
/// kept of any other id.
///
/// Damaged notes all go with it, as which is which can't be told.
pub(crate) fn clear(config: &Config, keys: &dyn OpensStores, schedule: &str) -> UiActionResult {
    let schedule_id = schedule.to_owned();
    let is_there = || {
        let all = SealedScheduleStore::new(&config.scheduler.root, keys).load();
        match all.map(|all| all.iter().any(|one| one.id == schedule)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(String::from("there's no such schedule")),
            Err(error) => Err(format!("the schedules can't be read: {error}")),
        }
    };
    let done = Notes::of(config, keys).map_or(Ok(()), |notes| {
        is_there().and_then(|()| notes.forget_one(schedule, now_ms()))
    });
    match done {
        Ok(()) => {
            tracing::info!(%schedule, "the owner cleared the note of where a run got to");
            UiActionResult::ScheduleNoteCleared { schedule_id }
        }
        Err(error) => {
            tracing::error!(%schedule, %error, "the note of where a run got to isn't cleared");
            UiActionResult::ScheduleNoteNotCleared { schedule_id }
        }
    }
}

/// `schedule` was changed or removed: its note goes, and so does what waits to
/// become one.
pub(crate) fn schedule_changed(config: &Config, keys: &dyn OpensStores, schedule: &str) {
    let Some(notes) = Notes::of(config, keys) else {
        return;
    };
    ENDED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|one| one.root != notes.root || one.schedule != schedule);
    if let Err(error) = notes.forget_one(schedule, now_ms()) {
        // It isn't shown all the same: its schedule isn't what it was.
        tracing::error!(%schedule, %error, "the note of a schedule that was changed or removed is still kept");
    }
}

/// Drops every note that `says` picks, and lets no run begun before now leave
/// one: it may have been given what goes.
///
/// # Errors
///
/// Why some may still be there.
pub(crate) fn forget(
    config: &Config,
    keys: &dyn OpensStores,
    says: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let Some(notes) = Notes::of(config, keys) else {
        return Ok(());
    };
    let now = now_ms();
    count_clear(notes.root, None);
    notes.change(now, |kept| {
        kept.notes.retain(|note| !says(&note.text));
        kept.all_cleared = now;
    })
}

/// Lets go of each note that's past its time, and of each that wouldn't be
/// shown any more, with nobody looking: as the broker starts, and every hour
/// after ([`crate::sweep`]).
pub(crate) fn tidy(config: &Config, keys: &dyn OpensStores) {
    let Some(notes) = Notes::of(config, keys) else {
        return;
    };
    let now = now_ms();
    // What's past its time goes also when the schedules can't be read.
    let done = notes.change(now, |_| {}).and_then(|()| notes.shown(now));
    if let Err(error) = done {
        tracing::warn!(%error, "a note of where a schedule's run got to may be kept past its time");
    }
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the API's tests keep a note for real"
)]
#[path = "run_note_tests.rs"]
pub(crate) mod tests;
