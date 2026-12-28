//! What the broker does with a file that has to wait for the owner's yes
//! (#1525): it's kept, listed, given or let go, and each time the owner is
//! told ([`crate::waiting_files`] is where it's kept).
//!
//! The threat is a run that reads such a file before the owner allows it. So
//! one that holds a secret, or couldn't be checked for one, goes into the
//! sealed store and never into the Room's inbox. Only the owner's yes puts it
//! there, and where it can't be kept to wait it's refused.
//!
//! What's said of a file is said in one order, so that a stop in between has
//! nothing told that isn't so:
//!
//! - **Given:** it's kept, then the chat is told that it waits, then the app
//!   has its answer.
//! - **A yes:** that's written and the file is put in the inbox. Once the inbox
//!   confirmed it, that's written too and the broker's bytes go; then the next
//!   run is told of it, then the chat, then Activity; then the last of it goes
//!   and the app has its answer. Cut short, it's never put a second time: the
//!   owner is told that it's in where that was written, and else that it isn't
//!   known whether it is.
//! - **A no, or no answer in time:** that's written, the broker's copy goes,
//!   then the chat is told, then Activity; then what said so goes too.
//!
//! Activity has one line a file, once it's settled: given by the owner's yes,
//! not given by their no, or not given as nobody answered. A telling that was
//! cut short is told again, and by the file's id its line is written once. A
//! line that Activity can't take is written by a later sweep, and the chat isn't
//! told a second time for it while Hatchling runs. The inbox's name for a file is
//! in its line only where it's known to hold no secret.

use std::io::BufRead as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hatchling_channel::LocalHub;
use hatchling_core::FileAnswer;
use hatchling_core::FileInEnded;
use hatchling_core::subagent::{ActivityEvent, SubagentEvent};
use hatchling_core::ui::{
    FileHeld, FileHeldState, FileIn, FileInRefusal, UiActionResult, UiEventBody,
};
use hatchling_scheduler::Timestamp;
use hatchling_vault::OpensStores;

use crate::Config;
use crate::api_ops::{API_RUN_ID, Inbox, LOCAL_CHAT, placed, plain};
use crate::api_stream::Bus;
use crate::file_in::Ready;
use crate::waiting_files::{
    Given, Giving, LastSweep, LetGo, Listed, NewFile, Swept, WaitingFile, WaitingFiles, Why,
};

/// Said of a file that has to wait where there is no sealed store for it.
pub(crate) const NOWHERE: &str = "it, or its name, holds a secret you saved, or couldn't be checked for one, so it has to wait for your yes, and Hatchling has nowhere to keep it until then: the Library is off. HATCHLING_LIBRARY_DIR in Hatchling's settings turns it on";

/// Said of one that couldn't be kept.
pub(crate) const NOT_KEPT: &str = "it, or its name, holds a secret you saved, or couldn't be checked for one, so it has to wait for your yes, and Hatchling couldn't keep it until then: its log says why";

/// Said where what waits can't be read.
pub(crate) const UNREAD: &str =
    "Hatchling couldn't read the files that wait for your yes: its log says why";

/// Said of a yes to a file that isn't what was kept any more.
pub(crate) const DAMAGED: &str =
    "it can't be read back as you gave it: don't give it, and send it again";

/// Said of a no whose bytes couldn't be removed.
pub(crate) const NOT_YET: &str = "your no is written down, so the agent never gets it, but Hatchling couldn't delete its copy: it tries again within the hour, and its log says why";

/// How often the broker looks whether a sweep of what waits is due.
pub(crate) const LOOK_EVERY: Duration = Duration::from_secs(60);

/// How often what waits is swept while Hatchling runs.
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// The clock went on by so many seconds more than Hatchling ran between two
/// looks: the computer slept, or its clock was put forward.
const WOKE_SECS: u64 = 120;

/// The clock, in Unix seconds.
pub(crate) fn unix_now() -> u64 {
    u64::try_from(Timestamp::now().as_second()).unwrap_or(0)
}

/// The event that `file` came to `state`. Files are given in the main chat
/// alone.
fn held(file: &WaitingFile, state: FileHeldState) -> UiEventBody {
    UiEventBody::FileHeld(FileHeld {
        chat_id: String::from(LOCAL_CHAT),
        message_id: file.id.clone(),
        name: file.name.clone(),
        bytes: file.bytes,
        since: file.since,
        state,
    })
}

/// `file`, in the inbox as `placed_as`, as the chat shows it.
fn given(file: &WaitingFile, placed_as: &str) -> FileIn {
    FileIn {
        chat_id: String::from(LOCAL_CHAT),
        message_id: file.id.clone(),
        name: file.name.clone(),
        placed_as: placed_as.to_owned(),
        bytes: file.bytes,
        holds_secret: true,
    }
}

fn push(bus: Option<&Bus>, body: UiEventBody) {
    if let Some(bus) = bus {
        bus.push(Timestamp::now().to_string(), body);
    }
}

/// What Activity keeps of `file`, which waited: never the owner's name for it,
/// and the inbox's, `placed_as`, only where that's known to hold no secret.
/// Activity isn't sealed, and callers without the owner's grants read it.
fn settled(
    file: &WaitingFile,
    (ended, answered): (FileInEnded, FileAnswer),
    placed_as: Option<String>,
) -> SubagentEvent {
    SubagentEvent::FileIn {
        name: placed_as.filter(|_| file.is_name_clear),
        bytes: file.bytes,
        ended,
        answered: Some(answered),
        upload_id: Some(file.id.clone()),
    }
}

/// How the file `id` ended by the last line that says it was `answered` so, in
/// the activity log at `log`, if there is one, or its older copy: none where
/// no line does. A file that's answered for again, as after a backup was put
/// back, may have another line of another answer.
fn line_of(
    log: Option<&Path>,
    id: &str,
    answered: FileAnswer,
) -> std::io::Result<Option<FileInEnded>> {
    let mut last = None;
    let Some(log) = log else {
        return Ok(last);
    };
    for log in [&crate::audit_log::older(log), log] {
        let file = match std::fs::File::open(log) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for line in std::io::BufReader::new(file).split(b'\n') {
            let Ok(line) = String::from_utf8(line?) else {
                continue;
            };
            if !line.contains(id) {
                continue;
            }
            if let Ok(SubagentEvent::FileIn {
                ended,
                answered: Some(said),
                upload_id: Some(of),
                ..
            }) = serde_json::from_str::<ActivityEvent>(&line).map(|event| event.kind)
            {
                if of == id && said == answered {
                    last = Some(ended);
                }
            }
        }
    }
    Ok(last)
}

/// Writes `kind`, how the file `id` that waited ended, in the activity log at
/// `log`: the stream has it from there.
fn write_line(log: &Path, id: &str, kind: SubagentEvent) -> Result<(), String> {
    let event = ActivityEvent {
        event_id: format!("{id}:settled:{}", Timestamp::now().as_nanosecond()),
        ts: Timestamp::now().to_string(),
        run_id: String::from(API_RUN_ID),
        kind,
    };
    let line = serde_json::to_string(&event)
        .map_err(|error| format!("Activity's line of a file doesn't encode: {error}"))?;
    crate::audit_log::append(log, &line)
        .map_err(|error| format!("Activity's line of a file can't be written: {error}"))
}

/// Tells the owner what became of a file that waits no longer: in the chat,
/// where it wasn't told since Hatchling started, then in Activity, where
/// there's no such line of it yet. One that's in the inbox is told as in at
/// each start till all of it is gone: the line alone doesn't say that the chat
/// has it. Of a yes cut short whose line says that the file is in nothing is
/// said, as that isn't unknown. Nor is anything of one that can't be read, as
/// nobody can say which that was.
///
/// It's run while the store's lock is held ([`crate::waiting_files::Tell`]),
/// and asks nothing of the store: the stream and the log each have a lock of
/// their own, and neither is ever held by anyone who waits for the store's.
///
/// # Errors
///
/// When Activity's line can't be written, or it can't be read whether it's
/// there. The next sweep tells of the file again.
pub(crate) fn told_of(bus: Option<&Bus>, log: Option<&Path>, swept: &Swept) -> Result<(), String> {
    let Some(file) = &swept.file else {
        tracing::warn!(file = %swept.id, "a file that waited for the owner's yes couldn't be read, and is deleted");
        return Ok(());
    };
    let (body, ended, answered) = match swept.why {
        Why::NoAnswer => (
            held(file, FileHeldState::LetGo),
            FileInEnded::Abandoned,
            FileAnswer::Nobody,
        ),
        Why::LetGo => (
            held(file, FileHeldState::LetGo),
            FileInEnded::Abandoned,
            FileAnswer::No,
        ),
        Why::CutShort => (
            held(file, FileHeldState::Unconfirmed),
            FileInEnded::Unknown,
            FileAnswer::Yes,
        ),
        Why::Placed => (
            UiEventBody::FileIn(given(file, swept.placed_as.as_deref().unwrap_or_default())),
            FileInEnded::Placed,
            FileAnswer::Yes,
        ),
        Why::Told | Why::Damaged => return Ok(()),
    };
    let line = line_of(log, &file.id, answered)
        .map_err(|error| format!("Activity can't be read for a file's line: {error}"));
    let is_in = line == Ok(Some(FileInEnded::Placed));
    if !swept.is_said && (swept.why == Why::Placed || !is_in) {
        push(bus, body);
    }
    let is_there = line? == Some(ended) || is_in;
    let (false, Some(log)) = (is_there, log) else {
        return Ok(());
    };
    let kind = settled(file, (ended, answered), swept.placed_as.clone());
    write_line(log, &file.id, kind)
}

/// The sweeps of what waits, for as long as Hatchling runs: each hour, and
/// when the computer wakes, as Hatchling's own time stands still while it
/// sleeps. The first is [`at_start`]'s.
pub(crate) struct Rounds {
    last: LastSweep,
    /// When the last sweep was.
    swept: Instant,
    /// When it was last looked, and what the clock said.
    looked: (Instant, u64),
}

impl Rounds {
    /// Those after a start at `at`, as the clock said `now`.
    pub(crate) const fn after_start(at: Instant, now: u64) -> Self {
        Self {
            last: LastSweep::begun(at),
            swept: at,
            looked: (at, now),
        }
    }

    /// Whether a sweep is due at `at`, as the clock says `now`: an hour after
    /// the last, or where the clock went on more than Hatchling ran since the
    /// last look. A clock that was put back wakes nothing.
    fn is_due(&mut self, at: Instant, now: u64) -> bool {
        let (looked, said) = std::mem::replace(&mut self.looked, (at, now));
        let ran = at.saturating_duration_since(looked).as_secs();
        let has_woken = now.saturating_sub(said) >= ran.saturating_add(WOKE_SECS);
        let is_due = has_woken || at.saturating_duration_since(self.swept) >= SWEEP_EVERY;
        if is_due {
            self.swept = at;
        }
        is_due
    }

    /// Sweeps what waits in `config`'s store, where that's due at `at`.
    pub(crate) fn look(
        &mut self,
        (config, keys): (&Config, &dyn OpensStores),
        bus: Option<&Bus>,
        at: Instant,
        now: u64,
    ) {
        if self.is_due(at, now) {
            sweep((config, keys), bus, &mut self.last, at, now);
        }
    }
}

/// One sweep of what waits in `config`'s store.
fn sweep(
    (config, keys): (&Config, &dyn OpensStores),
    bus: Option<&Bus>,
    last: &mut LastSweep,
    at: Instant,
    now: u64,
) {
    let Some(waiting) = WaitingFiles::of(config, keys) else {
        return;
    };
    let log = crate::run_trail::activity_log(config);
    let mut tell = |swept: &Swept| told_of(bus, log.as_deref(), swept);
    if let Err(error) = waiting.sweep(last, now, at, &mut tell) {
        tracing::warn!(%error, "not all that no longer waits for the owner's yes could be told and removed: tried again within the hour");
    }
}

/// What waits as Hatchling starts: what no longer does goes and is told of,
/// then each file that waits is told of, so the chat asks about it again.
pub(crate) fn at_start(config: &Config, keys: &dyn OpensStores, bus: Option<&Bus>) {
    let at = Instant::now();
    sweep(
        (config, keys),
        bus,
        &mut LastSweep::default(),
        at,
        unix_now(),
    );
    let Some(waiting) = WaitingFiles::of(config, keys) else {
        return;
    };
    let told = waiting.tell_waiting(&mut |file| push(bus, held(file, FileHeldState::Waits)));
    match told {
        Ok(0) => {}
        Ok(unread) => {
            tracing::warn!(
                unread,
                "some files that wait for the owner's yes can't be read"
            );
        }
        Err(error) => {
            tracing::warn!(%error, "whether files wait for the owner's yes can't be read");
        }
    }
}

/// `file` as the app is shown it.
fn shown(file: WaitingFile) -> hatchling_core::ui::WaitingFile {
    hatchling_core::ui::WaitingFile {
        upload_id: file.id,
        name: file.name,
        bytes: file.bytes,
        since: file.since,
    }
}

const fn not(reason: FileInRefusal) -> UiActionResult {
    UiActionResult::FileInRefused { reason }
}

fn said(words: &str) -> UiActionResult {
    not(FileInRefusal::Refused {
        said: words.to_owned(),
    })
}

/// What the owner's answers for files reach.
pub(crate) struct Waits<'a> {
    pub(crate) config: &'a Config,
    pub(crate) keys: &'a dyn OpensStores,
    /// The main chat's hub, whose next run is told of a file that's given.
    pub(crate) hub: Option<&'a LocalHub>,
    pub(crate) bus: &'a Arc<Bus>,
}

impl std::fmt::Debug for Waits<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waits").finish_non_exhaustive()
    }
}

impl Waits<'_> {
    fn store(&self) -> Option<WaitingFiles<'_>> {
        WaitingFiles::of(self.config, self.keys)
    }

    /// [`told_of`], on this chat's stream and in its Activity.
    fn tell(&self, swept: &Swept) -> Result<(), String> {
        let log = crate::run_trail::activity_log(self.config);
        told_of(Some(self.bus), log.as_deref(), swept)
    }

    /// Keeps `ready`, a file that's whole and has to wait: it's told of in
    /// the chat before the app has this answer. Where it can't be kept it's
    /// refused, and is nowhere. `is_name_clear` where its name was looked
    /// through and holds no secret.
    pub(crate) fn keep(&self, ready: &Ready, is_name_clear: bool) -> UiActionResult {
        let Some(waiting) = self.store() else {
            return said(NOWHERE);
        };
        let new = NewFile {
            id: &ready.upload_id,
            name: &ready.name,
            stem: &ready.stem,
            bytes: &ready.bytes,
            is_name_clear,
        };
        let kept = waiting.keep(
            &new,
            unix_now(),
            &mut |swept| self.tell(swept),
            &mut |file| push(Some(self.bus), held(file, FileHeldState::Waits)),
        );
        match kept {
            Ok(Ok(file)) => UiActionResult::FileInWaits { file: shown(file) },
            Ok(Err(full)) => said(full.words()),
            Err(error) => {
                tracing::error!(%error, "a file couldn't be kept until the owner says yes: it's refused");
                said(NOT_KEPT)
            }
        }
    }

    /// The files that wait. None can where there's nowhere to keep one; a
    /// store that can't be read is never said to be empty.
    pub(crate) fn list(&self) -> UiActionResult {
        let listed = self.store().map_or_else(
            || {
                Ok(Listed {
                    files: Vec::new(),
                    unread: 0,
                })
            },
            |waiting| waiting.list(),
        );
        match listed {
            Ok(Listed { files, unread }) => UiActionResult::WaitingFiles {
                files: files.into_iter().map(shown).collect(),
                unread: u32::try_from(unread).unwrap_or(u32::MAX),
            },
            Err(error) => {
                tracing::warn!(%error, "the files that wait for the owner's yes couldn't be listed");
                said(UNREAD)
            }
        }
    }

    /// The owner's no to the file `id`.
    pub(crate) fn let_go(&self, id: &str) -> UiActionResult {
        let Some(waiting) = self.store() else {
            return not(FileInRefusal::UnknownUpload);
        };
        match waiting.let_go(id, &mut |swept| self.tell(swept)) {
            Ok(LetGo::Removed) => UiActionResult::FileAnswered {
                upload_id: id.to_owned(),
                give: false,
            },
            Ok(LetGo::NotYet) => said(NOT_YET),
            Ok(LetGo::Going) => not(FileInRefusal::Busy),
            Ok(LetGo::Gone) => not(FileInRefusal::UnknownUpload),
            Err(error) => {
                tracing::warn!(%error, "the owner's no to a file couldn't be done");
                said(UNREAD)
            }
        }
    }

    /// The owner's yes to the file `id`: it's put in `inbox`, one file at a
    /// time, as one that's sent in is.
    pub(crate) fn give(&self, id: &str, inbox: &dyn Inbox) -> UiActionResult {
        let Some(waiting) = self.store() else {
            return not(FileInRefusal::UnknownUpload);
        };
        if !inbox.read_by_the_agent() {
            return not(FileInRefusal::NoRoom);
        }
        let Some(_turn) = inbox.turn().take_now(Instant::now()) else {
            return not(FileInRefusal::Busy);
        };
        match waiting.give(id) {
            Ok(Given::Now(giving)) => self.put(*giving, inbox),
            Ok(Given::Going) => not(FileInRefusal::Busy),
            Ok(Given::Gone) => not(FileInRefusal::UnknownUpload),
            Ok(Given::Damaged) => said(DAMAGED),
            Err(error) => {
                tracing::warn!(%error, "the owner's yes to a file couldn't be done: it waits still");
                said(UNREAD)
            }
        }
    }

    /// Puts `giving` in `inbox`, and tells what came of it.
    fn put(&self, mut giving: Giving<'_, '_>, inbox: &dyn Inbox) -> UiActionResult {
        let file = giving.file();
        let named = match inbox.put(&file.stem, giving.bytes()) {
            Ok(name) if placed(&name, &file.stem) => Some(name),
            Ok(_) => {
                // That name may hold what the file's does.
                tracing::warn!(file = %file.id, "the spawner named a file in the Room's inbox as the inbox doesn't");
                None
            }
            Err(unheard) if unheard.starts_with(crate::spawner::INBOX_UNHEARD) => None,
            Err(refused) => {
                let waits = giving
                    .waits_on(&mut |file| push(Some(self.bus), held(file, FileHeldState::Waits)));
                if let Err(error) = waits {
                    tracing::warn!(%error, file = %file.id, "that a file waits on couldn't be written: tried again within the hour");
                }
                return said(&plain(&refused));
            }
        };
        let (ended, result) = if let Some(name) = &named {
            if let Err(error) = giving.placed(name) {
                tracing::warn!(%error, file = %file.id, "that a file is in the inbox couldn't be written, or not all of Hatchling's copy could go: tried again within the hour");
            }
            if let Some(hub) = self.hub {
                hub.note(name.clone(), crate::file_in::note(name, file.bytes));
            }
            push(Some(self.bus), UiEventBody::FileIn(given(&file, name)));
            let answered = UiActionResult::FileAnswered {
                upload_id: file.id.clone(),
                give: true,
            };
            (FileInEnded::Placed, answered)
        } else {
            push(Some(self.bus), held(&file, FileHeldState::Unconfirmed));
            (FileInEnded::Unknown, not(FileInRefusal::Unknown))
        };
        let kind = settled(&file, (ended, FileAnswer::Yes), named);
        if let Some(log) = crate::run_trail::activity_log(self.config) {
            if let Err(error) = write_line(&log, &file.id, kind) {
                tracing::error!(%error, file = %file.id, "what came of the owner's yes to a file isn't in Activity: tried again within the hour");
                giving.unlogged();
                return result;
            }
        }
        if let Err(error) = giving.over() {
            tracing::warn!(%error, file = %file.id, "the copy of a file that was given is left for the next sweep");
        }
        result
    }
}

#[cfg(test)]
#[path = "waiting_ops_tests.rs"]
mod tests;
