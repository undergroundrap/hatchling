//! The Room kept between commands, and the jobs run in it.
//!
//! The install has one Room session at a time. One thread of the spawner
//! holds it from its launch until it is down: the launch, every job, every
//! reason it ends and the cleanup after are that thread's alone.
//! Connections hand it messages and wait for its answers, so nothing about
//! a session is decided in two places.
//!
//! A command in the Room is a job, named by whoever asks for it. Only so
//! many run at once. One asked for when every place is taken waits in line
//! for the next, first come first served, for as long as its caller waits:
//! a place is often free in seconds, and a caller turned away would go on
//! without what the job was for. One that gets none in that time never
//! starts, and its caller is told how many run and how many of them are
//! its own run's, never whose the others are.
//!
//! A job has a limit, counted from when it has a place, or from the ask
//! where one was free: still running then, it is stopped, which kills
//! every process in its group. Its caller waits for it only so long, and
//! is then told it is running; whoever asks by its name later is told how
//! it is, or how it came out. What is known
//! of a job that is over is kept in a ledger that outlives the session, so
//! a name the spawner knows is never run twice.
//!
//! The supervisor in the Room is asked one thing at a time and must answer
//! it; the one thing it says unasked is that a job has ended. Anything
//! else it says, or doesn't say in time, ends the session.
//!
//! A page of a file in the Room is asked of the supervisor the same way,
//! in its turn. It is no job: nothing is kept of it, and asking again
//! reads the file again. Like a job, it starts a session when there is
//! none. So is a search of the Room's files: asked in its turn, kept
//! nowhere, and looked for again when asked again. And so is a piece of a
//! file to be handed over: each piece is asked in its turn, and the
//! spawner's connection puts them together.
//!
//! A session ends at its time limit, when it has been idle, when a job in
//! it doesn't end after it was stopped, when its supervisor says what it
//! may not or goes quiet, when the disk under it is closed or wiped, and
//! when the broker goes. It always ends the same way: its first process is
//! stopped and confirmed gone, its cgroup is drained and its image mapping
//! closed. Until that has worked the thread keeps the Room's disk claimed
//! and refuses new work. A job still running when its session ends is
//! lost with it, and is said to be. One the supervisor was never given,
//! in line or just out of it, goes on to the next session when this one
//! only reached its time limit: it is asked for again there, in what is
//! left of its caller's wait.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::convert::Infallible;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hatchling_core::room::{
    Ask, Captured, Edited, End, Ended, Found, JobId, Known, Listed, NoEdit, NoList, NoPage,
    NoSearch, NoTake, NoWrite, Page, READINESS_BYTES, RUNNING_MAX, Say, Stream, Took, Wrote,
    check_edit, check_list, check_page, check_search, check_take, check_write,
};

use crate::room_disk::{InboxAnswer, InboxOp, RoomDiskOp, RoomDiskStatus};
use crate::room_job::{
    Checked, RoomJob, RoomJobAnswer, RoomJobState, RoomJobStopped, RoomRun, not_started, of_run,
};
use crate::room_launch::Session;

/// Why a job got no place: its caller's wait ran out first.
const NONE_FREE: &str = "no place came free in time";
/// Why a job got no place: the line for one is full.
const LINE_FULL: &str = "as many as may wait for a place already do";
/// What whoever waited for a job is told when it is stopped in line.
const UNPLACED: &str = "the job was stopped before it had a place";
pub(crate) const NO_JOB: &str = "there is no Room job by that name";
const NOT_OVER: &str =
    "the job is still running: what it has written so far is in its file in the Room";
const LOST: &str = "the job was lost with its Room, and what it wrote went with it";
const EXPIRED: &str = "the job's limit passed before the Room could start it";
const UNREADY: &str = "the Room supervisor did not become ready in time";
const CAPPED: &str = "the Room session reached its time limit";
const IDLE: &str = "the Room session was idle";
pub(crate) const REQUESTER_GONE: &str = "the broker ended the Room request";
const LAUNCHER_ENDED: &str = "the Room's first process ended";
const OUT_OF_TURN: &str = "the Room supervisor spoke out of turn";
pub(crate) const CLOSED: &str = "the Room supervisor closed";
const CLOSED_EARLY: &str = "the Room supervisor closed before readiness";
const BAD_READY: &str = "the Room supervisor sent invalid readiness";
const BAD_SAY: &str = "the Room supervisor said something that can't be read";
const BAD_END: &str = "the Room supervisor said a job ended in a way it can't have";
const BAD_PIECE: &str = "the Room supervisor sent a piece of output of the wrong length";
const BAD_PAGE: &str = "the Room supervisor sent a page of a file that can't be one";
const BAD_FOUND: &str = "the Room supervisor sent what a search found that can't be it";
const BAD_WROTE: &str = "the Room supervisor said it wrote a file in a way it can't have";
const BAD_EDITED: &str = "the Room supervisor said it made an edit in a way it can't have";
const BAD_TOOK: &str = "the Room supervisor sent a piece of a file that can't be the one asked for";
const BAD_LISTED: &str =
    "the Room supervisor sent a page of a folder that can't be the one asked for";
/// Said after why a session ended, to whoever asked for a change the
/// supervisor had been given and hadn't answered.
const UNHEARD: &str =
    ". The file may or may not have been changed: read it before changing it again";
const UNANSWERED: &str = "the Room supervisor didn't answer in time";
const UNSTOPPED: &str = "a Room job didn't end when it was stopped";
const UNSENT: &str = "could not send to the Room supervisor";
const OVERSIZED: &str = "oversized Room supervisor frame";
const DISK_CLOSING: &str = "the Room was stopped: its disk is being closed";
const UNOWNED: &str = "the Room session lost its owner";
const UNSETTLED: &str = "the Room session kept ending; try again";
const LEAVING: &str = "the spawner is leaving";
/// What each request asks the supervisor to do, as [`Asking::what`] says
/// it: the words the Room's own are made of when its image is too old
/// for one (#967).
const WHATS: [&str; 8] = [
    "start a command",
    "stop a command",
    "hand back a command's output",
    "read a file",
    "search files",
    "change a file",
    "hand over a file",
    "hand over a folder",
];
/// How the owner updates a Room image that's older than the broker.
const UPDATE: &str = "update it by installing Hatchling from a release";
/// Said before why the last session is still there.
const HELD: &str = "the last Room session isn't cleared yet: ";
/// What the agent is told of a Room failure the Room has no words
/// for: its detail can name the host's paths, a device or an OS error,
/// so it goes to the broker's log instead.
pub(crate) const UNSAID: &str = "the computer couldn't do that: Hatchling's log says why";

/// Why a scheduled script isn't started now: a chat's work is in the Room,
/// or its files are being read or changed. It is asked for again later.
pub(crate) const IN_USE: &str = "the computer is in use";
/// Why an idle session ended: a scheduled script gets a fresh one.
const MAKING_WAY: &str = "the Room session ended to give a scheduled script a fresh one";
/// Why a scheduled script's session ended: nothing of it is left for
/// whoever comes next.
const ALONE_OVER: &str = "the scheduled script that had the computer to itself is over";
/// What the caller of a job is told that waited, or had no place to wait,
/// while a scheduled script ran.
const SCRIPT_RUNS: &str =
    "a scheduled script has the computer to itself, for two minutes at most: ask again after that";
/// Why a script wasn't started whose copy the Room's disk had no room for.
pub(crate) const NO_COPY_FULL: &str =
    "the script couldn't be put in the computer: its disk is full";
/// Why a script wasn't started whose copy couldn't be put in the Room.
pub(crate) const NO_COPY: &str = "the script couldn't be put in the computer";

/// How many times a request is handed to a session that ends before
/// answering it, or starts one, before it is refused.
const ATTEMPTS: usize = 4;

/// How many jobs that are over the spawner remembers. The oldest goes
/// when another is over, and its name is free again.
const LEDGER_MAX: usize = 64;

/// How many jobs may wait for a place at once. Each holds its input, a
/// connection and a thread of the spawner's, so the line has an end. Four
/// for each place: one behind those would seldom have its turn in the time
/// a caller waits.
const LINE_MAX: usize = 16;

/// What asking about a job comes to.
pub(crate) type JobReply = Result<RoomJobAnswer, String>;
/// What a room disk operation comes to.
pub(crate) type DiskReply = Result<Option<RoomDiskStatus>, String>;
/// What asking the room disk's inbox comes to.
pub(crate) type InboxReply = Result<InboxAnswer, String>;
/// What asking for a page of a file comes to.
pub(crate) type PageReply = Result<Page, String>;

/// What a search of the Room's files comes to.
pub(crate) type SearchReply = Result<Found, String>;

/// What asking for a piece of a file to hand over comes to.
pub(crate) type TakeReply = Result<Took, String>;

/// What asking for a page of a folder to hand over comes to.
pub(crate) type ListReply = Result<Listed, String>;

/// What one search of the Room's files asks for, as its caller gave it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// What to look for.
    pub pattern: String,
    /// The absolute path of the file or directory to look in.
    pub path: String,
    /// Only files whose names match this are looked in.
    pub glob: Option<String>,
    /// Whether letters match whatever their case.
    pub ignore_case: bool,
    /// Whether the pattern is the very words to find.
    pub literal: bool,
}

/// What changing a file in the Room comes to.
pub(crate) type ChangeReply = Result<Changed, String>;

/// A change to one file in the Room, as its caller gave it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Change {
    /// Write the file whole: a new file, or one in place of the file
    /// there when `replace` is set.
    Write {
        /// The file's absolute path in the Room.
        path: String,
        /// What the file is to hold.
        #[serde(with = "hatchling_core::room::b64")]
        bytes: Vec<u8>,
        /// Whether a file already there is to be replaced.
        replace: bool,
    },
    /// Replace `old` with `new` in the file: at the one place it is, or
    /// at every place when `all` is set.
    Edit {
        /// The file's absolute path in the Room.
        path: String,
        /// The text to replace, exactly as it is in the file.
        #[serde(with = "hatchling_core::room::b64")]
        old: Vec<u8>,
        /// What to put in its place.
        #[serde(with = "hatchling_core::room::b64")]
        new: Vec<u8>,
        /// Whether every place the text is at is to be replaced.
        all: bool,
    },
}

impl Change {
    /// Whether this may be asked for.
    ///
    /// # Errors
    ///
    /// Why it may not.
    pub fn check(&self) -> Result<(), &'static str> {
        match self {
            Self::Write { path, bytes, .. } => check_write(path, bytes.len()),
            Self::Edit { path, old, new, .. } => check_edit(path, old, new),
        }
    }

    /// What the supervisor's answer to this must agree with.
    fn expect(&self) -> Expect {
        match self {
            Self::Write { bytes, replace, .. } => Expect::Write {
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                replace: *replace,
            },
            Self::Edit { all, .. } => Expect::Edit { all: *all },
        }
    }
}

/// What a change to a file in the Room came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Changed {
    /// The file was written.
    Wrote(Wrote),
    /// The edit was made.
    Edited(Edited),
}

/// What the answer to a change the supervisor was asked for must agree
/// with: the change itself has gone to the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A file of this length, replaced only if it was to be.
    Write { size: u64, replace: bool },
    /// One place, unless every place was asked for.
    Edit { all: bool },
}

impl Expect {
    /// Whether `wrote` can be what this write came to.
    fn wrote(self, wrote: Wrote) -> bool {
        wrote.check().is_ok()
            && matches!(self, Self::Write { size, replace } if wrote.size == size && (replace || !wrote.replaced))
    }

    /// Whether `edited` can be what this edit came to.
    const fn edited(self, edited: Edited) -> bool {
        edited.check().is_ok() && matches!(self, Self::Edit { all } if all || edited.replaced == 1)
    }
}

/// Why the supervisor wrote no file, in words for whoever asked.
fn no_write(why: NoWrite) -> String {
    String::from(match why {
        NoWrite::Exists => "the Room has a file at that path already, and it wasn't replaced",
        NoWrite::NotAFile => {
            "what the Room has at that path isn't a file: it is a directory or a link, or is under something that is no directory"
        }
        NoWrite::Denied => "the Room's user may not write there",
        NoWrite::Failed => "the Room couldn't write the file",
    })
}

/// Why the supervisor made no edit, in words for whoever asked.
fn no_edit(why: NoEdit) -> String {
    match why {
        NoEdit::NoSuchFile => String::from("the Room has no such file"),
        NoEdit::Denied => {
            String::from("the Room's user may not read that file, or may not write there")
        }
        NoEdit::NotAFile => String::from("that is a directory or a link, not a file"),
        NoEdit::NotText => String::from("that file isn't text, or what was to be put in it isn't"),
        NoEdit::TooBig => {
            String::from("that file is longer than 4 MiB, or the edit would make it so")
        }
        NoEdit::NotFound => String::from(
            "the text to replace isn't in the file as it was given: nothing was changed",
        ),
        NoEdit::Ambiguous { places, lines } => {
            let named: Vec<String> = lines.iter().map(u64::to_string).collect();
            format!(
                "the text to replace is in the file at {places} places, and one was wanted: nothing was changed. The first {} start on lines {}",
                named.len(),
                named.join(", ")
            )
        }
        NoEdit::Failed => String::from("the Room couldn't make the edit"),
    }
}

/// What's said where `nothing` is what the Room has: where the files the
/// owner gave are. The agent goes by the name in the owner's message, and the
/// inbox puts a number before it. Only that one: another there may wait for
/// the owner's word.
fn not_there(nothing: &str) -> String {
    format!(
        "{nothing}. If it's one the owner gave you, look for that one, and no other, in /workspace/inbox before you say you don't have it: it's there until they remove it, with a number before its name, and `_` for spaces and special characters, like 0003-my_notes.txt"
    )
}

/// Why the supervisor handed back nothing of a search, in words for
/// whoever asked.
fn no_search(why: NoSearch) -> String {
    match why {
        NoSearch::NoSuchPath => not_there("the Room has nothing at that path"),
        NoSearch::Refused => String::from(
            "the search wasn't run: the pattern or the glob isn't one, or that path can't be read",
        ),
        NoSearch::Failed => String::from("the Room couldn't run the search"),
    }
}

/// Why the supervisor handed back no piece of a file, in words for
/// whoever asked.
fn no_take(why: NoTake) -> String {
    String::from(match why {
        NoTake::NoSuchFile => "the Room has no such file",
        NoTake::Denied => "the Room's user may not read that file",
        NoTake::NotAFile => "that is a directory or a special file, not a file",
        NoTake::Link => {
            "that path has a link in it, and no link is followed: hand over the file itself"
        }
        NoTake::Outside => {
            "that path leads out of the workspace, or onto another file system: only a file in the workspace is handed over"
        }
        NoTake::Changed => "the file changed while it was read: hand it over once it is done",
        NoTake::Failed => "the Room couldn't read that file",
    })
}

/// Why the supervisor handed back no page of a folder, in words for
/// whoever asked. None names a name the folder holds.
fn no_list(why: NoList) -> String {
    String::from(match why {
        NoList::NoSuchFolder => "the Room has no such folder",
        NoList::Denied => "the Room's user may not read that folder, or what is in it",
        NoList::NotAFolder => "that is a file or a special file, not a folder",
        NoList::Link => {
            "that path has a link in it, and no link is followed: hand over the folder itself"
        }
        NoList::Outside => {
            "that path leads out of the workspace, or onto another file system: only a folder in the workspace is handed over"
        }
        NoList::TooMany => "that folder holds more than 1024 names, the most one handed over may",
        NoList::Changed => "the folder changed while it was read: hand it over once it is done",
        NoList::Failed => "the Room couldn't read that folder",
    })
}

/// Why the supervisor handed back no page, in words for whoever asked.
fn no_page(why: NoPage) -> String {
    match why {
        NoPage::NoSuchFile => not_there("the Room has no such file"),
        NoPage::Denied => String::from("the Room's user may not read that file"),
        NoPage::NotAFile => {
            String::from("that is a directory or a special file, not a file with lines to read")
        }
        NoPage::NotText => String::from("those lines of the file are not text"),
        NoPage::TooFar => {
            String::from("those lines are too far into the file: past its first 32 MiB")
        }
        NoPage::PastEnd(0) => String::from("the file is empty"),
        NoPage::PastEnd(last) => format!("the file's last line is line {last}"),
        NoPage::Failed => String::from("the Room couldn't read that file"),
    }
}

/// How long a session, and each wait in it, may last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The longest a session lives, busy or not.
    pub(crate) cap: Duration,
    /// How long it may sit with no job before it ends.
    pub(crate) idle: Duration,
    /// How long the supervisor may take to say it is ready.
    pub(crate) ready: Duration,
    /// How long the supervisor may take to answer what it's asked.
    pub(crate) answer: Duration,
    /// How long a job may take to end once it has been stopped.
    pub(crate) stop: Duration,
    /// How long between tries to clear a session that won't come down.
    pub(crate) retry: Duration,
}

impl Limits {
    /// What an installed spawner holds every session to.
    pub(crate) const INSTALLED: Self = Self {
        cap: Duration::from_secs(60 * 60),
        idle: Duration::from_secs(15 * 60),
        ready: Duration::from_secs(30),
        answer: Duration::from_secs(10),
        stop: Duration::from_secs(5),
        retry: Duration::from_secs(5),
    };
}

/// A stream's kept head and tail.
type Pieces = [Vec<u8>; 2];

/// What is known of a job that is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Over {
    /// How it came out: ended, or lost.
    state: RoomJobState,
    /// What was kept of standard output, then of standard error.
    pieces: [Pieces; 2],
}

impl Over {
    /// A job that went with its Room.
    fn lost(why: &str) -> Self {
        Self {
            state: RoomJobState::Lost {
                why: why.to_owned(),
            },
            pieces: Default::default(),
        }
    }

    /// A kept piece of what it wrote.
    fn piece(&self, stream: Stream, end: End) -> Result<Vec<u8>, String> {
        if matches!(self.state, RoomJobState::Lost { .. }) {
            return Err(String::from(LOST));
        }
        let [stdout, stderr] = &self.pieces;
        let [head, tail] = match stream {
            Stream::Stdout => stdout,
            Stream::Stderr => stderr,
        };
        Ok(match end {
            End::Head => head.clone(),
            End::Tail => tail.clone(),
        })
    }
}

/// The jobs that are over, newest last. It outlives every session.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    over: VecDeque<(JobId, Over)>,
}

impl Ledger {
    fn get(&self, job: &JobId) -> Option<&Over> {
        self.over
            .iter()
            .find_map(|(id, over)| (id == job).then_some(over))
    }

    fn put(&mut self, job: JobId, over: Over) {
        self.over.push_back((job, over));
        // One was put, so at most one is over the count.
        if self.over.len() > LEDGER_MAX {
            self.over.pop_front();
        }
    }
}

/// The ledger, whatever became of a thread that held it.
fn opened(ledger: &Mutex<Ledger>) -> MutexGuard<'_, Ledger> {
    ledger.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A job as its caller is told of it.
fn told(job: &JobId, state: RoomJobState, started: bool) -> RoomJobAnswer {
    RoomJobAnswer {
        started,
        job: RoomJob {
            job: job.clone(),
            state,
        },
    }
}

/// What the caller of a job that got no place is told, for `why`, when
/// `own` of those running are its own run's. The others are another run's
/// business: only how many run is said. Waiting longer is spoken of only
/// where the caller could have: `longer`.
fn no_place(why: &str, own: usize, longer: bool) -> String {
    let next = match own {
        0 if longer => {
            String::from("None of those running is yours: ask again later, or wait longer")
        }
        0 => String::from("None of those running is yours: ask again later"),
        1 => String::from(
            "1 of those running is yours: wait for it to end or stop it, or ask again later",
        ),
        many => format!(
            "{many} of those running are yours: wait for one to end or stop one, or ask again later"
        ),
    };
    format!("the Room runs {RUNNING_MAX} programs at once, and {why}. {next}")
}

/// A length of time in whole milliseconds.
fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// What a connection asks of the session's thread.
pub(crate) enum Message {
    /// Run this job, for the connection at `requester`: asked of this
    /// session at `asked`, by a caller that waits `until`.
    Run {
        run: Box<RoomRun>,
        checked: Checked,
        requester: UnixStream,
        asked: Instant,
        until: Instant,
        reply: Sender<JobReply>,
    },
    /// Run `script`, which its owner approved, as this job, alone in a
    /// session of its own (WO-079).
    Script {
        run: Box<(RoomRun, Checked)>,
        script: Vec<u8>,
        requester: UnixStream,
        asked: Instant,
        until: Instant,
        reply: Sender<JobReply>,
    },
    /// Say how this job is, waiting up to `wait` for it to end.
    Job {
        job: JobId,
        wait: Duration,
        requester: UnixStream,
        received: Instant,
        reply: Sender<JobReply>,
    },
    /// Stop this job, and say how it came out.
    Stop {
        job: JobId,
        requester: UnixStream,
        reply: Sender<JobReply>,
    },
    /// Hand back a page of a file, for the connection at `requester`.
    Page {
        path: String,
        from: u64,
        lines: u32,
        requester: UnixStream,
        reply: Sender<PageReply>,
    },
    /// Search the Room's files, for the connection at `requester`.
    Search {
        search: Search,
        requester: UnixStream,
        reply: Sender<SearchReply>,
    },
    /// Change a file in the Room, for the connection at `requester`.
    Change {
        change: Change,
        requester: UnixStream,
        reply: Sender<ChangeReply>,
    },
    /// Hand back a piece of a file in the workspace, from byte `at`, for
    /// the connection at `requester`.
    Take {
        path: String,
        at: u64,
        requester: UnixStream,
        reply: Sender<TakeReply>,
    },
    /// Hand back a page of a folder in the workspace, after the name
    /// `after`, for the connection at `requester`.
    List {
        path: String,
        after: Vec<u8>,
        requester: UnixStream,
        reply: Sender<ListReply>,
    },
    /// Say whether the installed Room works.
    Probe { reply: Sender<Result<(), String>> },
    /// Do this to the room disk.
    Disk {
        op: RoomDiskOp,
        reply: Sender<DiskReply>,
    },
    /// Do this to the room disk's inbox. `taken` is set just before it's done,
    /// so whoever asked and was never answered knows that it may have been.
    Inbox {
        op: InboxOp,
        taken: Arc<AtomicBool>,
        reply: Sender<InboxReply>,
    },
    /// End the session: the broker has gone.
    End { reason: &'static str },
}

/// The session thread's end of its channel.
pub(crate) struct Seat {
    inbox: Receiver<Message>,
    wake: UnixStream,
}

/// The connections' end of a session's channel.
struct Door {
    inbox: Sender<Message>,
    wake: UnixStream,
}

impl Door {
    /// A channel to a session thread, and that thread's end of it.
    fn pair() -> io::Result<(Self, Seat)> {
        let (inbox, theirs) = mpsc::channel();
        let (wake, woken) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        woken.set_nonblocking(true)?;
        Ok((
            Self { inbox, wake },
            Seat {
                inbox: theirs,
                wake: woken,
            },
        ))
    }

    /// Hands `message` to the session thread and wakes it. The message
    /// comes back if the thread has ended.
    fn send(&self, message: Message) -> Result<(), Message> {
        self.inbox.send(message).map_err(|refused| refused.0)?;
        // A full wake socket already has the thread on its way.
        let _ = (&self.wake).write(&[0]);
        Ok(())
    }
}

/// Empties the wake socket, and says whether its other end is still held.
fn rested(mut wake: &UnixStream) -> bool {
    let mut bytes = [0_u8; 64];
    loop {
        match wake.read(&mut bytes) {
            Ok(0) => return false,
            Ok(_) => {}
            Err(_) => return true,
        }
    }
}

/// Whether `stream` has neither input nor an end waiting. One that can't
/// be looked at isn't quiet.
fn quiet(stream: &UnixStream) -> bool {
    hatchling_sys::net::unix_stream_quiet(stream.as_fd()).unwrap_or(false)
}

/// Which of a session's own waits runs out first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Due {
    Unready,
    Cap,
    Idle,
}

impl Due {
    const fn reason(self) -> &'static str {
        match self {
            Self::Unready => UNREADY,
            Self::Cap => CAPPED,
            Self::Idle => IDLE,
        }
    }
}

/// When a session started, when it last had something in hand, and,
/// once its supervisor has said it is ready, what it said it knows.
struct Clock {
    started: Instant,
    used: Instant,
    ready: Option<Known>,
}

impl Clock {
    /// The session's own next wait to run out, and when. A session with
    /// something in hand is never idle; its time limit holds whatever it
    /// is doing.
    fn due(&self, limits: &Limits, busy: bool) -> (Instant, Due) {
        let cap = (self.started + limits.cap, Due::Cap);
        let waiting = if self.ready.is_none() {
            (self.started + limits.ready, Due::Unready)
        } else if busy {
            cap
        } else {
            (self.used + limits.idle, Due::Idle)
        };
        if cap.0 < waiting.0 { cap } else { waiting }
    }
}

/// What the session asks the supervisor, in the order it will.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asking {
    Start(JobId),
    Stop(JobId),
    Piece(JobId, Stream, End),
    /// The page the first connection waiting for one wants.
    Page,
    /// The search the first connection waiting for one wants.
    Search,
    /// The change the first connection waiting for one wants.
    Change,
    /// The piece of a file the first connection waiting for one wants.
    Take,
    /// The page of a folder the first connection waiting for one wants.
    List,
}

impl Asking {
    /// What it asks the supervisor to do, as the owner would say it: one
    /// of [`WHATS`].
    const fn what(&self) -> &'static str {
        match self {
            Self::Start(_) => "start a command",
            Self::Stop(_) => "stop a command",
            Self::Piece(..) => "hand back a command's output",
            Self::Page => "read a file",
            Self::Search => "search files",
            Self::Change => "change a file",
            Self::Take => "hand over a file",
            Self::List => "hand over a folder",
        }
    }
}

/// A job's end as the supervisor said it, while its kept output is
/// fetched.
struct Landed {
    state: RoomJobState,
    pieces: [Pieces; 2],
    /// How many pieces are still to come.
    wanted: usize,
}

/// A job waiting for a place.
struct Queued {
    job: JobId,
    argv: Vec<String>,
    dir: String,
    stdin: Vec<u8>,
    /// How long it may run, once it has a place.
    limit: Duration,
}

/// A job that has a place, or had one and is having its output fetched.
struct Flight {
    argv: Vec<String>,
    dir: String,
    stdin: Vec<u8>,
    /// When it had its place: as it was asked for, unless it waited.
    placed: Instant,
    /// When it is stopped if it is still running.
    limit: Instant,
    /// Its start has gone to the supervisor.
    sent: bool,
    /// The supervisor said it started.
    started: bool,
    /// When it was stopped, and why.
    stopping: Option<(Instant, RoomJobStopped)>,
    landed: Option<Landed>,
}

/// The scheduled script a session was started for: it runs with no other
/// job in the Room, before it or beside it.
struct Alone {
    job: JobId,
    /// Its bytes, until they are laid in the Room.
    script: Option<Vec<u8>>,
    /// Whether they were laid there, or may have been.
    laid: bool,
}

/// A connection waiting to be told of a job.
struct Waiter {
    job: JobId,
    requester: UnixStream,
    reply: Sender<JobReply>,
    /// When it is told the job is running, if it still is, or that it
    /// got no place, if it still waits for one.
    until: Instant,
    /// Whether its ask is what started the job.
    started: bool,
    /// Whether an agent that asked for the job could have waited longer.
    longer: bool,
}

/// A connection waiting for a page of a file.
struct Reader {
    path: String,
    from: u64,
    lines: u32,
    requester: UnixStream,
    reply: Sender<PageReply>,
}

/// A connection waiting for a search of the Room's files.
struct Seeker {
    search: Search,
    requester: UnixStream,
    reply: Sender<SearchReply>,
}

/// A connection waiting for a change to a file in the Room.
struct Changer {
    change: Change,
    requester: UnixStream,
    reply: Sender<ChangeReply>,
}

/// A connection waiting for a piece of a file to hand over.
struct Taker {
    path: String,
    at: u64,
    requester: UnixStream,
    reply: Sender<TakeReply>,
}

/// A connection waiting for a page of a folder to hand over.
struct Lister {
    path: String,
    after: Vec<u8>,
    requester: UnixStream,
    reply: Sender<ListReply>,
}

/// An answer kept until the Room is down.
enum Owed {
    /// How a job came out, or why it isn't known.
    Job(Sender<JobReply>, JobReply),
    /// Nothing: what the supervisor was never given, or could be asked twice
    /// for, is asked for again of the next session, by whoever finds this let
    /// go ([`Sessions::ask_or_start`]). Within is whom to tell if there's to
    /// be no next one.
    Again(Box<Self>),
    /// Why there is no page.
    Page(Sender<PageReply>, String),
    /// Why nothing was searched.
    Search(Sender<SearchReply>, String),
    /// Why no change is known to have been made.
    Change(Sender<ChangeReply>, String),
    /// Why there is no piece of a file.
    Take(Sender<TakeReply>, String),
    /// Why there is no page of a folder.
    List(Sender<ListReply>, String),
}

impl Owed {
    /// Gives the answer.
    fn pay(self) {
        match self {
            Self::Job(reply, answer) => {
                let _ = reply.send(answer);
            }
            Self::Again(owed) => drop(owed),
            Self::Page(reply, reason) => {
                let _ = reply.send(Err(reason));
            }
            Self::Search(reply, reason) => {
                let _ = reply.send(Err(reason));
            }
            Self::Change(reply, reason) => {
                let _ = reply.send(Err(reason));
            }
            Self::Take(reply, reason) => {
                let _ = reply.send(Err(reason));
            }
            Self::List(reply, reason) => {
                let _ = reply.send(Err(reason));
            }
        }
    }

    /// Says instead that nothing can be answered, and why.
    fn refuse(self, reason: &str) {
        match self {
            Self::Job(reply, _) => {
                let _ = reply.send(Err(reason.to_owned()));
            }
            Self::Again(owed) => owed.refuse(reason),
            Self::Page(reply, _) => {
                let _ = reply.send(Err(reason.to_owned()));
            }
            Self::Search(reply, _) => {
                let _ = reply.send(Err(reason.to_owned()));
            }
            Self::Change(reply, _) => {
                let _ = reply.send(Err(reason.to_owned()));
            }
            Self::Take(reply, _) => {
                let _ = reply.send(Err(reason.to_owned()));
            }
            Self::List(reply, _) => {
                let _ = reply.send(Err(reason.to_owned()));
            }
        }
    }
}

/// Reads what the supervisor has sent so far into `heard`: never more
/// than a frame of `limit` bytes and its length. The socket doesn't block,
/// so no read here waits or is interrupted.
///
/// A closed socket is an error only when it had nothing more to give, so
/// what the supervisor sent before it closed is still looked at: the
/// close is found by the next call.
fn listen(
    mut supervisor: &UnixStream,
    heard: &mut Vec<u8>,
    limit: usize,
    closed: &'static str,
) -> Result<(), String> {
    let most = limit.saturating_add(4);
    let mut bytes = [0_u8; 8192];
    let before = heard.len();
    while heard.len() < most {
        let room = bytes.len().min(most.saturating_sub(heard.len()));
        let chunk = bytes.get_mut(..room).unwrap_or_default();
        match supervisor.read(chunk) {
            Ok(0) if heard.len() == before => return Err(String::from(closed)),
            Ok(0) => return Ok(()),
            Ok(count) => heard.extend_from_slice(chunk.get(..count).unwrap_or_default()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(format!("cannot read from the Room supervisor: {error}")),
        }
    }
    Ok(())
}

/// The first frame `heard` holds, once it holds a whole one. It is taken
/// out of `heard`.
fn frame(heard: &mut Vec<u8>, limit: usize) -> Result<Option<Vec<u8>>, String> {
    let Some((size, body)) = heard.split_first_chunk::<4>() else {
        return Ok(None);
    };
    let size = usize::try_from(u32::from_be_bytes(*size)).map_err(|error| error.to_string())?;
    if size > limit {
        return Err(String::from(OVERSIZED));
    }
    let Some(body) = body.get(..size) else {
        return Ok(None);
    };
    let body = body.to_vec();
    heard.drain(..size.saturating_add(4));
    Ok(Some(body))
}

/// Why nothing can use the Room while its last session is still there.
fn held(reason: &str) -> String {
    format!("{HELD}{reason}")
}

/// Why `what` wasn't asked of a supervisor that didn't name it when it
/// was ready.
fn too_old(what: &str) -> String {
    format!("this Room image is older than the broker and can't {what}: {UPDATE}")
}

/// Why a session ended whose supervisor closed when asked to `what`,
/// having named nothing it knows: every supervisor did, before
/// supervisors named what they know, so its image is older than the
/// broker.
fn closed_on(what: &str) -> String {
    format!(
        "the Room supervisor closed when asked to {what}: its Room image is older than the broker, and may not know how; {UPDATE}"
    )
}

/// `reason`, why the Room didn't do what was asked, as the agent is
/// told it (#570): as it is when it's in the Room's own words, and
/// otherwise [`UNSAID`], with `reason` in the broker's log.
///
/// A launch that fails, a supervisor that can't be read and a spawner
/// that can't be reached each give their error's own text, which can
/// name a host directory, a device or an OS error: the agent's cell,
/// and a hosted model, never see that. Only the numbers in the Room's
/// words may differ from them. Said after why a session ended, or
/// before why the last one is still there, the words around stay.
/// A request is checked before it's sent to the Room, so a check's
/// refusal never comes back here.
pub(crate) fn for_the_agent(reason: String) -> String {
    if words().contains(&shape(&reason)) {
        return reason;
    }
    if let Some(why) = reason.strip_suffix(UNHEARD) {
        return format!("{}{UNHEARD}", for_the_agent(why.to_owned()));
    }
    if let Some(why) = reason.strip_prefix(HELD) {
        return held(&for_the_agent(why.to_owned()));
    }
    tracing::warn!(
        reason = ?reason,
        "the Room failed without words for the agent, which was told only that it failed"
    );
    String::from(UNSAID)
}

/// `text` with each number, and each list of numbers, as `#`: the shape
/// the Room's words have, whatever they count.
fn shape(text: &str) -> String {
    fn past_number(text: &str) -> &str {
        text.trim_start_matches(|c: char| c.is_ascii_digit())
    }
    let mut shaped = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(next) = rest.chars().next() {
        if next.is_ascii_digit() {
            rest = past_number(rest);
            while let Some(after) = rest.strip_prefix(", ") {
                if !after.starts_with(|c: char| c.is_ascii_digit()) {
                    break;
                }
                rest = past_number(after);
            }
            shaped.push('#');
        } else {
            shaped.push(next);
            rest = rest.get(next.len_utf8()..).unwrap_or_default();
        }
    }
    shaped
}

/// Every sentence the Room says of a failure, each as [`shape`] has it.
fn words() -> &'static BTreeSet<String> {
    static WORDS: OnceLock<BTreeSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        use crate::room_job::not_started;
        use hatchling_core::room::NotStarted;
        let fixed = [
            UNPLACED,
            NO_JOB,
            NOT_OVER,
            LOST,
            EXPIRED,
            UNREADY,
            CAPPED,
            IDLE,
            REQUESTER_GONE,
            LAUNCHER_ENDED,
            OUT_OF_TURN,
            CLOSED,
            CLOSED_EARLY,
            BAD_READY,
            BAD_SAY,
            BAD_END,
            BAD_PIECE,
            BAD_PAGE,
            BAD_FOUND,
            BAD_WROTE,
            BAD_EDITED,
            BAD_TOOK,
            BAD_LISTED,
            UNANSWERED,
            UNSTOPPED,
            UNSENT,
            DISK_CLOSING,
            UNOWNED,
            UNSETTLED,
            LEAVING,
            IN_USE,
            MAKING_WAY,
            ALONE_OVER,
            SCRIPT_RUNS,
            NO_COPY_FULL,
            NO_COPY,
            UNSAID,
            OVERSIZED,
        ]
        .map(String::from);
        let unstarted = [
            NotStarted::Known,
            NotStarted::Full,
            NotStarted::NoSuchDir,
            NotStarted::NoSuchProgram,
            NotStarted::NoSession,
        ]
        .map(|why| String::from(not_started(why)));
        let unplaced = [(NONE_FREE, true), (NONE_FREE, false), (LINE_FULL, false)]
            .into_iter()
            .flat_map(|(why, longer)| [0, 1, 2].map(|own| no_place(why, own, longer)));
        fixed
            .into_iter()
            .chain(unstarted)
            .chain(unplaced)
            .chain(
                WHATS
                    .into_iter()
                    .flat_map(|what| [too_old(what), closed_on(what)]),
            )
            .chain(supervisors_refusals())
            .map(|said| shape(&said))
            .collect()
    })
}

/// Every way the supervisor's refusals are said ([`no_write`] and the
/// rest), with numbers where they have them.
fn supervisors_refusals() -> impl Iterator<Item = String> {
    let unwritten = [
        NoWrite::Exists,
        NoWrite::NotAFile,
        NoWrite::Denied,
        NoWrite::Failed,
    ]
    .map(no_write);
    let unedited = [
        NoEdit::NoSuchFile,
        NoEdit::Denied,
        NoEdit::NotAFile,
        NoEdit::NotText,
        NoEdit::TooBig,
        NoEdit::NotFound,
        NoEdit::Ambiguous {
            places: 2,
            lines: vec![1, 2],
        },
        NoEdit::Failed,
    ]
    .map(no_edit);
    let unsought = [NoSearch::NoSuchPath, NoSearch::Refused, NoSearch::Failed].map(no_search);
    let untaken = [
        NoTake::NoSuchFile,
        NoTake::Denied,
        NoTake::NotAFile,
        NoTake::Link,
        NoTake::Outside,
        NoTake::Changed,
        NoTake::Failed,
    ]
    .map(no_take);
    let unlisted = [
        NoList::NoSuchFolder,
        NoList::Denied,
        NoList::NotAFolder,
        NoList::Link,
        NoList::Outside,
        NoList::TooMany,
        NoList::Changed,
        NoList::Failed,
    ]
    .map(no_list);
    let unpaged = [
        NoPage::NoSuchFile,
        NoPage::Denied,
        NoPage::NotAFile,
        NoPage::NotText,
        NoPage::TooFar,
        NoPage::PastEnd(0),
        NoPage::PastEnd(1),
        NoPage::Failed,
    ]
    .map(no_page);
    unwritten
        .into_iter()
        .chain(unedited)
        .chain(unsought)
        .chain(untaken)
        .chain(unlisted)
        .chain(unpaged)
}

/// One Room session, as the thread that holds it keeps it.
///
/// `disk` does what may be done to the room disk while the session has it
/// claimed: anything but closing or wiping it, which end the session.
/// `inbox` puts, lists or removes a file of its inbox, under the same
/// claim.
pub(crate) struct Kept<D, P> {
    seat: Seat,
    limits: Limits,
    ledger: Arc<Mutex<Ledger>>,
    disk: D,
    inbox: P,
    /// The jobs in hand: running, or ended with output still to fetch.
    flights: BTreeMap<JobId, Flight>,
    /// The jobs waiting for a place, the first to have one first. Each has
    /// a waiter: one nobody waits for any more is let go.
    line: VecDeque<Queued>,
    waiters: Vec<Waiter>,
    /// Whether a job was asked for by a caller that had gone by then.
    late: bool,
    /// Whether anything has been asked of the session yet.
    begun: bool,
    /// The script this session is for, and for nothing else.
    alone: Option<Alone>,
    /// The connections waiting for a page that hasn't been asked for.
    readers: VecDeque<Reader>,
    /// Who is told of the page the supervisor has been asked for.
    reading: Option<Sender<PageReply>>,
    /// The connections waiting for a search that hasn't been asked for.
    seekers: VecDeque<Seeker>,
    /// Who is told of the search the supervisor has been asked for.
    seeking: Option<Sender<SearchReply>>,
    /// The connections waiting for a change that hasn't been asked for.
    changers: VecDeque<Changer>,
    /// Who is told of the change the supervisor has been asked for, and
    /// what its answer must agree with.
    changing: Option<(Sender<ChangeReply>, Expect)>,
    /// The connections waiting for a piece of a file that hasn't been
    /// asked for.
    takers: VecDeque<Taker>,
    /// Who is told of the piece the supervisor has been asked for, and the
    /// byte it was asked from.
    taking: Option<(Sender<TakeReply>, u64)>,
    /// The connections waiting for a page of a folder that hasn't been
    /// asked for.
    listers: VecDeque<Lister>,
    /// Who is told of the page the supervisor has been asked for, and the
    /// name it was asked after.
    listing: Option<(Sender<ListReply>, Vec<u8>)>,
    /// What is still to be asked of the supervisor.
    asks: VecDeque<Asking>,
    /// What it has been asked and hasn't answered: its nonce, and when.
    asked: Option<(String, Asking, Instant)>,
    /// Who asked whether the Room works before its supervisor was ready.
    probes: Vec<Sender<Result<(), String>>>,
    /// Who was waiting when the session ended: they hear once the Room is
    /// down, so nothing they then see is still being taken apart.
    owed: Vec<Owed>,
    /// The close or wipe that ended the session, done once it is down.
    after: Option<(RoomDiskOp, Sender<DiskReply>)>,
    /// The broker has gone: nothing waits on a cleanup that fails.
    left: bool,
}

impl<D: FnMut(RoomDiskOp) -> DiskReply, P: FnMut(&InboxOp) -> InboxReply> Kept<D, P> {
    pub(crate) const fn new(
        seat: Seat,
        limits: Limits,
        ledger: Arc<Mutex<Ledger>>,
        disk: D,
        inbox: P,
    ) -> Self {
        Self {
            seat,
            limits,
            ledger,
            disk,
            inbox,
            flights: BTreeMap::new(),
            line: VecDeque::new(),
            waiters: Vec::new(),
            late: false,
            begun: false,
            alone: None,
            readers: VecDeque::new(),
            reading: None,
            seekers: VecDeque::new(),
            seeking: None,
            changers: VecDeque::new(),
            changing: None,
            takers: VecDeque::new(),
            taking: None,
            listers: VecDeque::new(),
            listing: None,
            asks: VecDeque::new(),
            asked: None,
            probes: Vec::new(),
            owed: Vec::new(),
            after: None,
            left: false,
        }
    }

    /// Whether anything waits for a Room: a job, a page, a search, a
    /// change, a piece of a file or a page of a folder.
    fn wanted(&self) -> bool {
        !self.flights.is_empty() || !self.line.is_empty() || self.files_wanted()
    }

    /// Whether anything waits to be asked about the Room's files.
    fn files_wanted(&self) -> bool {
        !self.readers.is_empty()
            || !self.seekers.is_empty()
            || !self.changers.is_empty()
            || !self.takers.is_empty()
            || !self.listers.is_empty()
    }

    /// How a job that is over came out.
    fn over(&self, job: &JobId) -> Option<RoomJobState> {
        opened(&self.ledger).get(job).map(|over| over.state.clone())
    }

    /// Whether the session has anything in hand: a job, a page or a
    /// search still to ask for, or an ask the supervisor hasn't answered.
    /// Whoever waits, waits for one of them. A job in line is in hand too:
    /// its caller is there, and is owed its place more than being told the
    /// session was idle. It keeps no session for long, as its wait is
    /// bounded, and the session's time limit holds whatever is in hand.
    fn busy(&self) -> bool {
        self.wanted() || self.asked.is_some()
    }

    /// Takes what has been asked of the session so far. `Err` is why it
    /// ends.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm for each message a session takes"
    )]
    fn intake(&mut self) -> Result<(), String> {
        while let Ok(message) = self.seat.inbox.try_recv() {
            let first = !std::mem::replace(&mut self.begun, true);
            match message {
                Message::Run {
                    run,
                    checked,
                    requester,
                    asked,
                    until,
                    reply,
                } => self.run(*run, checked, requester, asked, until, reply),
                Message::Script {
                    run,
                    script,
                    requester,
                    asked,
                    until,
                    reply,
                } => {
                    self.make_way(first, &reply)?;
                    if first {
                        let (run, checked) = *run;
                        let job = run.job.clone();
                        self.run(run, checked, requester, asked, until, reply);
                        self.alone = Some(Alone {
                            job,
                            script: Some(script),
                            laid: false,
                        });
                    }
                }
                Message::Job {
                    job,
                    wait,
                    requester,
                    received,
                    reply,
                } => self.wait_for(job, requester, reply, received + wait),
                Message::Stop {
                    job,
                    requester,
                    reply,
                } => {
                    let now = Instant::now();
                    self.stop(&job, RoomJobStopped::Asked, now);
                    // A stopped job ends within its grace, or the session
                    // does: this is answered then, and not before.
                    self.wait_for(job, requester, reply, now);
                }
                Message::Page {
                    path,
                    from,
                    lines,
                    requester,
                    reply,
                } => {
                    self.readers.push_back(Reader {
                        path,
                        from,
                        lines,
                        requester,
                        reply,
                    });
                    self.asks.push_back(Asking::Page);
                }
                Message::Search {
                    search,
                    requester,
                    reply,
                } => {
                    self.seekers.push_back(Seeker {
                        search,
                        requester,
                        reply,
                    });
                    self.asks.push_back(Asking::Search);
                }
                Message::Change {
                    change,
                    requester,
                    reply,
                } => {
                    self.changers.push_back(Changer {
                        change,
                        requester,
                        reply,
                    });
                    self.asks.push_back(Asking::Change);
                }
                Message::Take {
                    path,
                    at,
                    requester,
                    reply,
                } => {
                    self.takers.push_back(Taker {
                        path,
                        at,
                        requester,
                        reply,
                    });
                    self.asks.push_back(Asking::Take);
                }
                Message::List {
                    path,
                    after,
                    requester,
                    reply,
                } => {
                    self.listers.push_back(Lister {
                        path,
                        after,
                        requester,
                        reply,
                    });
                    self.asks.push_back(Asking::List);
                }
                Message::Probe { reply } => self.probes.push(reply),
                Message::Disk {
                    op: op @ (RoomDiskOp::Close | RoomDiskOp::Wipe),
                    reply,
                } => {
                    self.after = Some((op, reply));
                    return Err(String::from(DISK_CLOSING));
                }
                Message::Disk { op, reply } => {
                    let _ = reply.send((self.disk)(op));
                }
                Message::Inbox { op, taken, reply } => {
                    let _ = reply.send(self.do_inbox(&op, &taken));
                }
                Message::End { reason } => {
                    self.left = true;
                    return Err(String::from(reason));
                }
            }
        }
        Ok(())
    }

    /// Answers a scheduled script that isn't the `first` thing asked of
    /// this session: it gets no Room that anything else was in. One in use
    /// goes on, and the script is told. An idle one ends (`Err`), and the
    /// script is asked for again, of the next.
    fn make_way(&mut self, first: bool, reply: &Sender<JobReply>) -> Result<(), String> {
        if first {
            return Ok(());
        }
        if self.busy() || self.alone.is_some() {
            let _ = reply.send(Err(String::from(IN_USE)));
            return Ok(());
        }
        let whom = Owed::Job(reply.clone(), Err(String::from(MAKING_WAY)));
        self.owed.push(Owed::Again(Box::new(whom)));
        Err(String::from(MAKING_WAY))
    }

    /// How many jobs may have a place at once: none beside a scheduled
    /// script's, nor after it in its session.
    const fn places(&self) -> usize {
        if self.alone.is_some() { 0 } else { RUNNING_MAX }
    }

    /// Lays the script this session is for where the Room can only read
    /// it. One that can't be laid isn't started, and its caller hears why.
    fn lay(&mut self) {
        let Some(alone) = self.alone.as_mut() else {
            return;
        };
        let Some(script) = alone.script.take() else {
            return;
        };
        // Half laid, it is to be taken out all the same.
        alone.laid = true;
        let job = alone.job.clone();
        if let Err(reason) = (self.inbox)(&InboxOp::ApprovedPut { script }) {
            tracing::error!(%reason, "a scheduled script couldn't be put in the Room");
            let full = reason == hatchling_sys::room_skills::DISK_FULL;
            self.unstarted(&job, if full { NO_COPY_FULL } else { NO_COPY });
        }
    }

    /// Takes the script's copy out again, its Room down.
    fn unlay(&mut self) {
        if self.alone.take().is_some_and(|alone| alone.laid) {
            if let Err(reason) = (self.inbox)(&InboxOp::ApprovedRemove) {
                tracing::warn!(%reason, "a scheduled script's copy stays on the Room's disk until the next one");
            }
        }
    }

    /// `Err` once the script this session is for is over, or was never
    /// started: what it left running ends with the session. It waits for
    /// nothing else. A steady reader of the Room's files would keep those
    /// processes alive; it's asked again of the next session.
    fn alone_over(&self) -> Result<(), String> {
        let over = self
            .alone
            .as_ref()
            .is_some_and(|alone| !self.flights.contains_key(&alone.job));
        if over {
            return Err(String::from(ALONE_OVER));
        }
        Ok(())
    }

    /// Owes whoever asked about the Room's files their answer, as the session
    /// ended for `reason`.
    ///
    /// The end of a script's own session is no fault of theirs, nor of the
    /// Room's: what was only to be looked at is asked for again of the next
    /// one, and so is a change the supervisor was never given.
    fn leave_files(&mut self, reason: &str) {
        let why = || reason.to_owned();
        // A page that wasn't handed back isn't going to be.
        let unread = self.readers.drain(..).map(|reader| reader.reply);
        let mut left: Vec<Owed> = self
            .reading
            .take()
            .into_iter()
            .chain(unread)
            .map(|reply| Owed::Page(reply, why()))
            .collect();
        // Nor is a search that wasn't answered.
        let unsought = self.seekers.drain(..).map(|seeker| seeker.reply);
        left.extend(
            self.seeking
                .take()
                .into_iter()
                .chain(unsought)
                .map(|reply| Owed::Search(reply, why())),
        );
        left.extend(
            self.changers
                .drain(..)
                .map(|changer| Owed::Change(changer.reply, why())),
        );
        // Nor is a piece of a file that wasn't handed back.
        let untaken = self.takers.drain(..).map(|taker| taker.reply);
        let taking = self.taking.take().map(|(reply, _)| reply);
        left.extend(
            taking
                .into_iter()
                .chain(untaken)
                .map(|reply| Owed::Take(reply, why())),
        );
        // Nor is a page of a folder.
        let unlisted = self.listers.drain(..).map(|lister| lister.reply);
        let listing = self.listing.take().map(|(reply, _)| reply);
        left.extend(
            listing
                .into_iter()
                .chain(unlisted)
                .map(|reply| Owed::List(reply, why())),
        );
        let again = reason == ALONE_OVER;
        self.owed.extend(left.into_iter().map(|owed| {
            if again {
                Owed::Again(Box::new(owed))
            } else {
                owed
            }
        }));
        // A change the supervisor was given and didn't answer may have
        // been made, and nobody heard: its caller is told that. One it
        // was never given wasn't made.
        if let Some((reply, _)) = self.changing.take() {
            self.owed
                .push(Owed::Change(reply, format!("{reason}{UNHEARD}")));
        }
    }

    /// What the caller of `job` is told, which got no place for `why`.
    fn unplaced(&self, why: &str, job: &JobId, longer: bool) -> String {
        if self.alone.is_some() {
            return String::from(SCRIPT_RUNS);
        }
        no_place(why, self.own(job), longer)
    }

    /// Takes a job to run: it has a place if one is free and nothing waits
    /// for it already, and waits in line otherwise. A name that is known
    /// starts nothing: its caller is told of the job that has it.
    ///
    /// Nor does a caller that has gone start anything. The broker lets go
    /// of an ask before it asks after its job on another connection, and
    /// that can be served first: by now it may have been told that there
    /// is no such job.
    fn run(
        &mut self,
        run: RoomRun,
        checked: Checked,
        requester: UnixStream,
        asked: Instant,
        until: Instant,
        reply: Sender<JobReply>,
    ) {
        let RoomRun {
            job, argv, stdin, ..
        } = run;
        if let Some(state) = self.over(&job) {
            let _ = reply.send(Ok(told(&job, state, false)));
            return;
        }
        let known = self.flights.contains_key(&job) || self.waits(&job);
        if !known {
            if !quiet(&requester) {
                self.late = true;
                let _ = reply.send(Err(String::from(REQUESTER_GONE)));
                return;
            }
            let queued = Queued {
                job: job.clone(),
                argv,
                dir: checked.dir,
                stdin,
                limit: checked.limit,
            };
            if self.line.is_empty() && self.taken() < self.places() {
                // Its limit counts from the ask, as its caller's wait does:
                // one that waits out the limit is told how the job came
                // out, not that it runs a moment before it is stopped.
                self.place(queued, asked);
            } else if self.line.len() < LINE_MAX {
                self.line.push_back(queued);
            } else {
                let _ = reply.send(Err(self.unplaced(LINE_FULL, &job, false)));
                return;
            }
        }
        self.waiters.push(Waiter {
            job,
            requester,
            reply,
            until,
            started: !known,
            longer: checked.wait
                < Duration::from_secs(u64::from(hatchling_core::ROOM_WAIT_MAX_SECS)),
        });
    }

    /// How many places are taken: a job that has ended gives its own up,
    /// though its output is still being fetched.
    fn taken(&self) -> usize {
        self.flights
            .values()
            .filter(|flight| flight.landed.is_none())
            .count()
    }

    /// How many places are taken by jobs of the run `job` is of.
    fn own(&self, job: &JobId) -> usize {
        self.flights
            .iter()
            .filter(|(other, flight)| flight.landed.is_none() && of_run(other) == of_run(job))
            .count()
    }

    /// Whether `job` waits in line for a place.
    fn waits(&self, job: &JobId) -> bool {
        self.line.iter().any(|queued| queued.job == *job)
    }

    /// Gives `queued` a place, `at` which its limit starts to count.
    fn place(&mut self, queued: Queued, at: Instant) {
        self.asks.push_back(Asking::Start(queued.job.clone()));
        self.flights.insert(
            queued.job,
            Flight {
                argv: queued.argv,
                dir: queued.dir,
                stdin: queued.stdin,
                placed: at,
                limit: at + queued.limit,
                sent: false,
                started: false,
                stopping: None,
                landed: None,
            },
        );
    }

    /// Gives every free place to whichever job has waited longest for one
    /// and still has a caller: one may have gone since it was last looked
    /// for.
    fn fill(&mut self, now: Instant) {
        if self.taken() >= self.places() {
            return;
        }
        self.part(|waiter| !quiet(&waiter.requester));
        for _ in self.taken()..self.places() {
            let Some(next) = self.line.pop_front() else {
                return;
            };
            self.place(next, now);
        }
    }

    /// Has a connection wait to be told of `job`: at once, if it is over
    /// or isn't known.
    fn wait_for(
        &mut self,
        job: JobId,
        requester: UnixStream,
        reply: Sender<JobReply>,
        until: Instant,
    ) {
        if let Some(state) = self.over(&job) {
            let _ = reply.send(Ok(told(&job, state, false)));
        } else if self.flights.contains_key(&job) || self.waits(&job) {
            self.waiters.push(Waiter {
                job,
                requester,
                reply,
                until,
                started: false,
                longer: false,
            });
        } else {
            let _ = reply.send(Err(String::from(NO_JOB)));
        }
    }

    /// Stops `job` if it is running: its process group is killed. One
    /// that was never sent to the supervisor is let go instead, one that
    /// waits in line among them.
    fn stop(&mut self, job: &JobId, why: RoomJobStopped, now: Instant) {
        if self.waits(job) {
            self.unstarted(job, UNPLACED);
            return;
        }
        let Some(flight) = self.flights.get_mut(job) else {
            return;
        };
        if flight.landed.is_some() || flight.stopping.is_some() {
            return;
        }
        if flight.sent {
            flight.stopping = Some((now, why));
            self.asks.push_back(Asking::Stop(job.clone()));
        } else {
            self.unstarted(job, EXPIRED);
        }
    }

    /// Lets go of a job that never started: its name is free, and
    /// whoever waited for it hears why.
    fn unstarted(&mut self, job: &JobId, reason: &str) {
        self.flights.remove(job);
        self.line.retain(|queued| queued.job != *job);
        self.asks
            .retain(|asking| !matches!(asking, Asking::Start(id) if id == job));
        let (theirs, others) = std::mem::take(&mut self.waiters)
            .into_iter()
            .partition(|waiter| waiter.job == *job);
        self.waiters = others;
        for waiter in theirs {
            let _ = waiter.reply.send(Err(String::from(reason)));
        }
    }

    /// Lets go of every caller that `gone` says has gone, and of the jobs
    /// that leaves unwanted.
    fn part(&mut self, mut gone: impl FnMut(&Waiter) -> bool) {
        let (parted, staying): (Vec<Waiter>, Vec<Waiter>) = std::mem::take(&mut self.waiters)
            .into_iter()
            .partition(|waiter| gone(waiter));
        self.waiters = staying;
        for waiter in parted {
            let _ = waiter.reply.send(Err(String::from(REQUESTER_GONE)));
        }
        self.unwanted();
    }

    /// Lets go of every job that nobody waits for any more and that
    /// hasn't been sent to the supervisor, in line or not: nothing is
    /// started for a caller that has gone.
    fn unwanted(&mut self) {
        let unsent = self
            .flights
            .iter()
            .filter(|(_, flight)| !flight.sent)
            .map(|(job, _)| job);
        let unwanted: Vec<JobId> = unsent
            .chain(self.line.iter().map(|queued| &queued.job))
            .filter(|job| !self.waiters.iter().any(|waiter| waiter.job == **job))
            .cloned()
            .collect();
        for job in unwanted {
            self.unstarted(&job, REQUESTER_GONE);
        }
    }

    /// Lets go of every caller waiting for a page that has gone.
    fn unread(&mut self) {
        let (staying, gone): (VecDeque<Reader>, VecDeque<Reader>) =
            std::mem::take(&mut self.readers)
                .into_iter()
                .partition(|reader| quiet(&reader.requester));
        self.readers = staying;
        for reader in gone {
            let _ = reader.reply.send(Err(String::from(REQUESTER_GONE)));
        }
    }

    /// Lets go of every caller waiting for a search that has gone.
    fn unsought(&mut self) {
        let (staying, gone): (VecDeque<Seeker>, VecDeque<Seeker>) =
            std::mem::take(&mut self.seekers)
                .into_iter()
                .partition(|seeker| quiet(&seeker.requester));
        self.seekers = staying;
        for seeker in gone {
            let _ = seeker.reply.send(Err(String::from(REQUESTER_GONE)));
        }
    }

    /// Lets go of every caller waiting for a change that has gone: a
    /// file is changed for nobody.
    fn unchanged(&mut self) {
        let (staying, gone): (VecDeque<Changer>, VecDeque<Changer>) =
            std::mem::take(&mut self.changers)
                .into_iter()
                .partition(|changer| quiet(&changer.requester));
        self.changers = staying;
        for changer in gone {
            let _ = changer.reply.send(Err(String::from(REQUESTER_GONE)));
        }
    }

    /// Lets go of every caller waiting for a piece of a file that has
    /// gone: nothing is read for nobody.
    fn untaken(&mut self) {
        let (staying, gone): (VecDeque<Taker>, VecDeque<Taker>) = std::mem::take(&mut self.takers)
            .into_iter()
            .partition(|taker| quiet(&taker.requester));
        self.takers = staying;
        for taker in gone {
            let _ = taker.reply.send(Err(String::from(REQUESTER_GONE)));
        }
    }

    /// Lets go of every caller waiting for a page of a folder that has
    /// gone: nothing is read for nobody.
    fn unlisted(&mut self) {
        let (staying, gone): (VecDeque<Lister>, VecDeque<Lister>) =
            std::mem::take(&mut self.listers)
                .into_iter()
                .partition(|lister| quiet(&lister.requester));
        self.listers = staying;
        for lister in gone {
            let _ = lister.reply.send(Err(String::from(REQUESTER_GONE)));
        }
    }

    /// Sends the supervisor the next thing to ask, when it isn't still
    /// answering the last. One ask is with the supervisor at a time, so
    /// its socket has room for a whole one: a supervisor that can't take
    /// one isn't reading.
    ///
    /// What the supervisor didn't name when it was ready isn't asked: its
    /// caller hears why.
    fn ask(
        &mut self,
        mut supervisor: &UnixStream,
        known: &Known,
        now: Instant,
    ) -> Result<(), String> {
        while self.asked.is_none() {
            let Some(asking) = self.asks.pop_front() else {
                return Ok(());
            };
            let nonce = crate::approval::random_hex("").map_err(|error| error.to_string())?;
            let ask = match &asking {
                Asking::Start(job) => self.flights.get_mut(job).map(|flight| {
                    flight.sent = true;
                    Ask::Start {
                        nonce: nonce.clone(),
                        job: job.clone(),
                        argv: std::mem::take(&mut flight.argv),
                        dir: std::mem::take(&mut flight.dir),
                        stdin: std::mem::take(&mut flight.stdin),
                    }
                }),
                Asking::Stop(job) => self
                    .flights
                    .get(job)
                    .filter(|flight| flight.landed.is_none())
                    .map(|_| Ask::Stop {
                        nonce: nonce.clone(),
                        job: job.clone(),
                    }),
                Asking::Piece(job, stream, end) => Some(Ask::Piece {
                    nonce: nonce.clone(),
                    job: job.clone(),
                    stream: *stream,
                    end: *end,
                }),
                // Nothing is read for a caller that has gone.
                Asking::Page => {
                    self.unread();
                    self.readers.pop_front().map(|reader| {
                        self.reading = Some(reader.reply);
                        Ask::Page {
                            nonce: nonce.clone(),
                            path: reader.path,
                            from: reader.from,
                            lines: reader.lines,
                        }
                    })
                }
                // Nor is anything searched for one.
                Asking::Search => {
                    self.unsought();
                    self.seekers.pop_front().map(|seeker| {
                        self.seeking = Some(seeker.reply);
                        Ask::Search {
                            nonce: nonce.clone(),
                            pattern: seeker.search.pattern,
                            path: seeker.search.path,
                            glob: seeker.search.glob,
                            ignore_case: seeker.search.ignore_case,
                            literal: seeker.search.literal,
                        }
                    })
                }
                // And no file is changed for one.
                Asking::Change => self.change_ask(&nonce),
                // Nor is any of a file read for one.
                Asking::Take => {
                    self.untaken();
                    self.takers.pop_front().map(|taker| {
                        self.taking = Some((taker.reply, taker.at));
                        Ask::Take {
                            nonce: nonce.clone(),
                            path: taker.path,
                            at: taker.at,
                        }
                    })
                }
                // Nor is any of a folder read for one.
                Asking::List => {
                    self.unlisted();
                    self.listers.pop_front().map(|lister| {
                        self.listing = Some((lister.reply, lister.after.clone()));
                        Ask::List {
                            nonce: nonce.clone(),
                            path: lister.path,
                            after: lister.after,
                        }
                    })
                }
            };
            let Some(ask) = ask else {
                continue;
            };
            if !known.knows(&ask) {
                self.refuse_unknown(&asking)?;
                continue;
            }
            let payload = serde_json::to_vec(&ask).map_err(|error| error.to_string())?;
            let size = u32::try_from(payload.len()).map_err(|error| error.to_string())?;
            let mut frame = size.to_be_bytes().to_vec();
            frame.extend(payload);
            match supervisor.write(&frame) {
                Ok(sent) if sent == frame.len() => self.asked = Some((nonce, asking, now)),
                _ => return Err(String::from(UNSENT)),
            }
        }
        Ok(())
    }

    /// Tells whoever asked for what the supervisor can't be asked that
    /// its Room image is too old. A job's stop or output it can't be
    /// asked for ends the session, and the job with it.
    fn refuse_unknown(&mut self, asking: &Asking) -> Result<(), String> {
        let why = too_old(asking.what());
        match asking {
            Asking::Start(job) => self.unstarted(job, &why),
            Asking::Stop(_) | Asking::Piece(..) => return Err(why),
            Asking::Page => self.read(Err(why)),
            Asking::Search => self.sought(Err(why)),
            Asking::Change => {
                if let Some((reply, _)) = self.changing.take() {
                    let _ = reply.send(Err(why));
                }
            }
            Asking::Take => {
                if let Some((reply, _)) = self.taking.take() {
                    let _ = reply.send(Err(why));
                }
            }
            Asking::List => {
                if let Some((reply, _)) = self.listing.take() {
                    let _ = reply.send(Err(why));
                }
            }
        }
        Ok(())
    }

    /// Why the session ends that `why` ended, its supervisor having said
    /// it knows `known`. One that named nothing, and closed when asked for
    /// what some image from before names didn't know, is of an image
    /// older than the broker. Every image knew how to run a command.
    fn why_closed(&self, known: &Known, why: String) -> String {
        match &self.asked {
            Some((
                _,
                asking @ (Asking::Page
                | Asking::Search
                | Asking::Change
                | Asking::Take
                | Asking::List),
                _,
            )) if why == CLOSED && *known == Known::Unnamed => closed_on(asking.what()),
            _ => why,
        }
    }

    /// The ask for the change the first connection still waiting for one
    /// wants, with `nonce`: none when no caller is still there.
    fn change_ask(&mut self, nonce: &str) -> Option<Ask> {
        self.unchanged();
        let changer = self.changers.pop_front()?;
        self.changing = Some((changer.reply, changer.change.expect()));
        let nonce = nonce.to_owned();
        Some(match changer.change {
            Change::Write {
                path,
                bytes,
                replace,
            } => Ask::Write {
                nonce,
                path,
                bytes,
                replace,
            },
            Change::Edit {
                path,
                old,
                new,
                all,
            } => Ask::Edit {
                nonce,
                path,
                old,
                new,
                all,
            },
        })
    }

    /// Does what is due at `now`: a job at its limit is stopped, and a
    /// caller that has waited as long as it said is told its job is
    /// running, or got no place. `Err` is why the session ends.
    fn expire(&mut self, clock: &Clock, now: Instant) -> Result<(), String> {
        let (at, due) = clock.due(&self.limits, self.busy());
        if at <= now {
            return Err(String::from(due.reason()));
        }
        if let Some((_, _, since)) = &self.asked {
            if *since + self.limits.answer <= now {
                return Err(String::from(UNANSWERED));
            }
        }
        let mut late = Vec::new();
        for (job, flight) in &self.flights {
            if flight.landed.is_some() {
                continue;
            }
            if let Some((since, _)) = flight.stopping {
                if since + self.limits.stop <= now {
                    return Err(String::from(UNSTOPPED));
                }
            } else if flight.limit <= now {
                late.push(job.clone());
            }
        }
        for job in late {
            self.stop(&job, RoomJobStopped::Limit, now);
        }
        self.waited(now);
        Ok(())
    }

    /// When the next thing is due.
    fn next(&self, clock: &Clock) -> Instant {
        let mut next = clock.due(&self.limits, self.busy()).0;
        if let Some((_, _, since)) = &self.asked {
            next = next.min(*since + self.limits.answer);
        }
        for flight in self.flights.values() {
            if flight.landed.is_none() {
                next = next.min(match flight.stopping {
                    Some((since, _)) => since + self.limits.stop,
                    None => flight.limit,
                });
            }
        }
        for waiter in &self.waiters {
            if self.runs(&waiter.job) || self.waits(&waiter.job) {
                next = next.min(waiter.until);
            }
        }
        next
    }

    /// Whether a caller whose wait is over is told `job` is running: the
    /// supervisor has said it started, it isn't being stopped, and it
    /// hasn't ended. One that is being stopped ends within its grace, or
    /// the session does; one that has ended is over once its kept output
    /// is fetched. Their callers are told that instead.
    fn runs(&self, job: &JobId) -> bool {
        let Some(flight) = self.flights.get(job) else {
            return false;
        };
        flight.started && flight.stopping.is_none() && flight.landed.is_none()
    }

    /// Tells every caller that has waited as long as it said that its
    /// job is running, where it is, or that it got no place, where it is
    /// still in line. Such a job is let go: it never starts. While a place
    /// is free nobody is told there was none: the line moves up first.
    fn waited(&mut self, now: Instant) {
        let full = self.taken() >= self.places();
        let (waited, waiting): (Vec<Waiter>, Vec<Waiter>) = std::mem::take(&mut self.waiters)
            .into_iter()
            .partition(|waiter| {
                waiter.until <= now && (self.runs(&waiter.job) || (full && self.waits(&waiter.job)))
            });
        self.waiters = waiting;
        for waiter in waited {
            let answer = match self.flights.get(&waiter.job) {
                Some(flight) => {
                    let ran_ms = millis(now.saturating_duration_since(flight.placed));
                    let state = RoomJobState::Running { ran_ms };
                    Ok(told(&waiter.job, state, waiter.started))
                }
                None => Err(self.unplaced(NONE_FREE, &waiter.job, waiter.longer)),
            };
            let _ = waiter.reply.send(answer);
        }
        self.unwanted();
    }

    /// Keeps the launched Room until it must end, and says why it must.
    fn keep(
        &mut self,
        supervisor: &UnixStream,
        launcher: BorrowedFd<'_>,
    ) -> Result<Infallible, String> {
        supervisor
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let started = Instant::now();
        let mut clock = Clock {
            started,
            used: started,
            ready: None,
        };
        let mut heard = Vec::new();
        loop {
            self.intake()?;
            self.lay();
            let now = Instant::now();
            let busy = self.busy();
            self.expire(&clock, now)?;
            self.alone_over()?;
            self.fill(now);
            if let Some(known) = &clock.ready {
                for probe in self.probes.drain(..) {
                    let _ = probe.send(Ok(()));
                }
                self.ask(supervisor, known, now)?;
            }
            let left = self.next(&clock).saturating_duration_since(now);
            let mut watched = vec![self.seat.wake.as_fd(), supervisor.as_fd(), launcher];
            watched.extend(self.waiters.iter().map(|waiter| waiter.requester.as_fd()));
            let ready = hatchling_sys::wait_readable_for(&watched, left)
                .map_err(|error| error.to_string())?;
            let is = |index: usize| ready.get(index).copied().unwrap_or(false);
            if is(0) && !rested(&self.seat.wake) {
                return Err(String::from(UNOWNED));
            }
            if is(2) {
                return Err(String::from(LAUNCHER_ENDED));
            }
            // The broker never sends a second request on a connection:
            // input or an end there is a caller that has gone. Its job,
            // once the supervisor has it, runs on.
            let mut index = 2_usize;
            self.part(|_| {
                index = index.saturating_add(1);
                is(index)
            });
            if is(1) {
                self.hear(supervisor, &mut heard, &mut clock)?;
            }
            // Idleness is counted from when something was last in hand.
            if busy || self.busy() {
                clock.used = Instant::now();
            }
        }
    }

    /// Takes what the supervisor has sent: its readiness, then answers to
    /// what it was asked and the ends of jobs it was given, and nothing
    /// else.
    fn hear(
        &mut self,
        supervisor: &UnixStream,
        heard: &mut Vec<u8>,
        clock: &mut Clock,
    ) -> Result<(), String> {
        // What came after readiness in the same read is taken with it.
        if let Some(known) = &clock.ready {
            listen(supervisor, heard, hatchling_core::MAX_FRAME_BYTES, CLOSED)
                .map_err(|why| self.why_closed(known, why))?;
        } else {
            listen(supervisor, heard, READINESS_BYTES, CLOSED_EARLY)?;
            let Some(body) = frame(heard, READINESS_BYTES)? else {
                return Ok(());
            };
            let known = Known::read(&body).ok_or_else(|| String::from(BAD_READY))?;
            clock.ready = Some(known);
            clock.used = Instant::now();
        }
        while let Some(body) = frame(heard, hatchling_core::MAX_FRAME_BYTES)? {
            let said: Say = serde_json::from_slice(&body).map_err(|_| String::from(BAD_SAY))?;
            self.said(said, Instant::now())?;
        }
        Ok(())
    }

    /// Takes one thing the supervisor said.
    fn said(&mut self, said: Say, now: Instant) -> Result<(), String> {
        if let Say::Ended {
            job,
            how,
            stdout,
            stderr,
        } = said
        {
            return self.ended(&job, how, [stdout, stderr], now);
        }
        let Some((nonce, asking, _)) = self.asked.take() else {
            return Err(String::from(OUT_OF_TURN));
        };
        if said.nonce() != Some(nonce.as_str()) {
            return Err(String::from(OUT_OF_TURN));
        }
        match (asking, said) {
            (Asking::Start(job), Say::Started { .. }) => {
                if let Some(flight) = self.flights.get_mut(&job) {
                    flight.started = true;
                }
                Ok(())
            }
            (Asking::Start(job), Say::NotStarted { why, .. }) => {
                self.unstarted(&job, not_started(why));
                Ok(())
            }
            // A stop that finds its job ended already crossed its end.
            (Asking::Stop(_), Say::Stopping { .. } | Say::NoJob { .. }) => Ok(()),
            (Asking::Piece(job, stream, end), Say::Piece { bytes, .. }) => {
                self.piece(&job, stream, end, bytes)
            }
            (Asking::Page, Say::Page { page, .. }) => {
                if page.check().is_err() {
                    return Err(String::from(BAD_PAGE));
                }
                self.read(Ok(page));
                Ok(())
            }
            (Asking::Page, Say::NoPage { why, .. }) => {
                self.read(Err(no_page(why)));
                Ok(())
            }
            (Asking::Search, Say::Found { found, .. }) => {
                if found.check().is_err() {
                    return Err(String::from(BAD_FOUND));
                }
                self.sought(Ok(found));
                Ok(())
            }
            (Asking::Search, Say::NoSearch { why, .. }) => {
                self.sought(Err(no_search(why)));
                Ok(())
            }
            (Asking::Change, said) => self.changed(said),
            (Asking::Take, Say::Took { took, .. }) => self.took(Ok(took)),
            (Asking::Take, Say::NoTake { why, .. }) => self.took(Err(why)),
            (Asking::List, Say::Listed { listed, .. }) => self.listed(Ok(listed)),
            (Asking::List, Say::NoList { why, .. }) => self.listed(Err(why)),
            _ => Err(String::from(OUT_OF_TURN)),
        }
    }

    /// Takes the supervisor's answer to the piece of a file it was asked
    /// for, holds it to where it was asked from, and tells whoever waits.
    /// A piece that can't be the one asked for ends the session, and
    /// whoever waits is told why once the Room is down.
    fn took(&mut self, said: Result<Took, NoTake>) -> Result<(), String> {
        let Some(&(_, at)) = self.taking.as_ref() else {
            return Err(String::from(OUT_OF_TURN));
        };
        if said.as_ref().is_ok_and(|took| took.check(at).is_err()) {
            return Err(String::from(BAD_TOOK));
        }
        if let Some((reply, _)) = self.taking.take() {
            let _ = reply.send(said.map_err(no_take));
        }
        Ok(())
    }

    /// Takes the supervisor's answer to the page of a folder it was asked
    /// for, holds it to the name it was asked after, and tells whoever
    /// waits. A page that can't be the one asked for ends the session, and
    /// whoever waits is told why once the Room is down.
    fn listed(&mut self, said: Result<Listed, NoList>) -> Result<(), String> {
        let Some((_, after)) = self.listing.as_ref() else {
            return Err(String::from(OUT_OF_TURN));
        };
        if said
            .as_ref()
            .is_ok_and(|listed| listed.check(after).is_err())
        {
            return Err(String::from(BAD_LISTED));
        }
        if let Some((reply, _)) = self.listing.take() {
            let _ = reply.send(said.map_err(no_list));
        }
        Ok(())
    }

    /// Takes the supervisor's answer to the change it was asked for,
    /// holds it to what was asked, and tells whoever waits. An answer to
    /// the other kind of change, or to nothing that was asked, ends the
    /// session.
    fn changed(&mut self, said: Say) -> Result<(), String> {
        let Some((reply, expect)) = self.changing.take() else {
            return Err(String::from(OUT_OF_TURN));
        };
        let answer = match (expect, said) {
            (Expect::Write { .. }, Say::Wrote { wrote, .. }) => {
                if !expect.wrote(wrote) {
                    self.changing = Some((reply, expect));
                    return Err(String::from(BAD_WROTE));
                }
                Ok(Changed::Wrote(wrote))
            }
            (Expect::Write { .. }, Say::NoWrite { why, .. }) => Err(no_write(why)),
            (Expect::Edit { .. }, Say::Edited { edited, .. }) => {
                if !expect.edited(edited) {
                    self.changing = Some((reply, expect));
                    return Err(String::from(BAD_EDITED));
                }
                Ok(Changed::Edited(edited))
            }
            (Expect::Edit { .. }, Say::NoEdit { why, .. }) => {
                if why.check().is_err() {
                    self.changing = Some((reply, expect));
                    return Err(String::from(BAD_EDITED));
                }
                Err(no_edit(why))
            }
            _ => {
                self.changing = Some((reply, expect));
                return Err(String::from(OUT_OF_TURN));
            }
        };
        let _ = reply.send(answer);
        Ok(())
    }

    /// Tells whoever waits for the search the supervisor was asked for.
    fn sought(&mut self, found: SearchReply) {
        if let Some(reply) = self.seeking.take() {
            let _ = reply.send(found);
        }
    }

    /// Tells whoever waits for the page the supervisor was asked for.
    fn read(&mut self, page: PageReply) {
        if let Some(reply) = self.reading.take() {
            let _ = reply.send(page);
        }
    }

    /// Takes the end of a job the supervisor was given, checks it, and
    /// asks for what was kept of its output.
    fn ended(
        &mut self,
        job: &JobId,
        how: Ended,
        kept: [Captured; 2],
        now: Instant,
    ) -> Result<(), String> {
        let Some(flight) = self.flights.get_mut(job) else {
            return Err(String::from(OUT_OF_TURN));
        };
        if !flight.started || flight.landed.is_some() {
            return Err(String::from(OUT_OF_TURN));
        }
        let [stdout, stderr] = kept;
        if how.check().is_err() || stdout.check().is_err() || stderr.check().is_err() {
            return Err(String::from(BAD_END));
        }
        let mut wanted = 0_usize;
        for (stream, captured) in [(Stream::Stdout, stdout), (Stream::Stderr, stderr)] {
            for (end, length) in [(End::Head, captured.head), (End::Tail, captured.tail)] {
                if length > 0 {
                    self.asks.push_back(Asking::Piece(job.clone(), stream, end));
                    wanted = wanted.saturating_add(1);
                }
            }
        }
        flight.landed = Some(Landed {
            state: RoomJobState::Ended {
                how,
                stopped: flight.stopping.map(|(_, why)| why),
                ran_ms: millis(now.saturating_duration_since(flight.placed)),
                stdout,
                stderr,
            },
            pieces: Default::default(),
            wanted,
        });
        if wanted == 0 {
            self.over_now(job);
        }
        Ok(())
    }

    /// Takes a kept piece of an ended job's output: the length the
    /// supervisor said it was, or the session ends.
    fn piece(
        &mut self,
        job: &JobId,
        stream: Stream,
        end: End,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let Some(landed) = self
            .flights
            .get_mut(job)
            .and_then(|flight| flight.landed.as_mut())
        else {
            return Err(String::from(OUT_OF_TURN));
        };
        let RoomJobState::Ended { stdout, stderr, .. } = &landed.state else {
            return Err(String::from(OUT_OF_TURN));
        };
        let captured = match stream {
            Stream::Stdout => stdout,
            Stream::Stderr => stderr,
        };
        let length = match end {
            End::Head => captured.head,
            End::Tail => captured.tail,
        };
        if u32::try_from(bytes.len()) != Ok(length) {
            return Err(String::from(BAD_PIECE));
        }
        let [out, err] = &mut landed.pieces;
        let [head, tail] = match stream {
            Stream::Stdout => out,
            Stream::Stderr => err,
        };
        *match end {
            End::Head => head,
            End::Tail => tail,
        } = bytes;
        landed.wanted = landed.wanted.saturating_sub(1);
        let whole = landed.wanted == 0;
        if whole {
            self.over_now(job);
        }
        Ok(())
    }

    /// Moves an ended job, its output fetched, to the ledger, and tells
    /// whoever waited for it.
    fn over_now(&mut self, job: &JobId) {
        let Some(landed) = self.flights.remove(job).and_then(|flight| flight.landed) else {
            return;
        };
        let state = landed.state.clone();
        opened(&self.ledger).put(
            job.clone(),
            Over {
                state: landed.state,
                pieces: landed.pieces,
            },
        );
        let (theirs, others) = std::mem::take(&mut self.waiters)
            .into_iter()
            .partition(|waiter| waiter.job == *job);
        self.waiters = others;
        for waiter in theirs {
            let _ = waiter
                .reply
                .send(Ok(told(job, state.clone(), waiter.started)));
        }
    }

    /// Everyone still waiting on this session hears that it can't answer.
    fn refuse(&mut self, reason: &str) {
        let reason = held(reason);
        for owed in self.owed.drain(..) {
            owed.refuse(&reason);
        }
        if let Some((_, reply)) = self.after.take() {
            let _ = reply.send(Err(reason.clone()));
        }
        for probe in self.probes.drain(..) {
            let _ = probe.send(Err(reason.clone()));
        }
    }

    /// Does `op` to the inbox, and has `taken` say so first: from here on it
    /// may have been done, whatever comes of the session.
    fn do_inbox(&mut self, op: &InboxOp, taken: &AtomicBool) -> InboxReply {
        taken.store(true, Ordering::SeqCst);
        (self.inbox)(op)
    }

    /// Waits for something to be asked, or for the next try at clearing
    /// the session, and answers what can be answered meanwhile. A close or
    /// a wipe is a reason to try again at once.
    fn wait_held(&mut self, reason: &str) {
        let _ = hatchling_sys::wait_readable_for(&[self.seat.wake.as_fd()], self.limits.retry);
        if !rested(&self.seat.wake) {
            self.left = true;
            return;
        }
        while let Ok(message) = self.seat.inbox.try_recv() {
            match message {
                Message::Run { reply, .. }
                | Message::Script { reply, .. }
                | Message::Job { reply, .. }
                | Message::Stop { reply, .. } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::Page { reply, .. } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::Search { reply, .. } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::Change { reply, .. } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::Take { reply, .. } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::List { reply, .. } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::Probe { reply } => {
                    let _ = reply.send(Err(held(reason)));
                }
                Message::Disk {
                    op: op @ (RoomDiskOp::Close | RoomDiskOp::Wipe),
                    reply,
                } => {
                    self.after = Some((op, reply));
                    return;
                }
                Message::Disk { op, reply } => {
                    let _ = reply.send((self.disk)(op));
                }
                Message::Inbox { op, taken, reply } => {
                    let _ = reply.send(self.do_inbox(&op, &taken));
                }
                Message::End { .. } => {
                    self.left = true;
                    return;
                }
            }
        }
    }

    /// Answers what the session still owes once it is down and its claim
    /// on the disk is let go. `launched` is how its launch went; `direct`
    /// does a disk operation the ordinary way.
    pub(crate) fn finish(
        mut self,
        launched: Result<(), String>,
        direct: impl FnOnce(RoomDiskOp) -> DiskReply,
    ) {
        if let Err(reason) = launched {
            // A launch can fail before anything was taken in: with no
            // disk to open, say. Nothing was started, so every job and
            // every page that was waiting for this Room hears why there
            // is none, and a job's name is free. Whatever else was asked
            // is let go unanswered, and is asked again without a session.
            self.flights.clear();
            for waiter in self.waiters.drain(..) {
                let _ = waiter.reply.send(Err(reason.clone()));
            }
            for reader in self.readers.drain(..) {
                let _ = reader.reply.send(Err(reason.clone()));
            }
            for seeker in self.seekers.drain(..) {
                let _ = seeker.reply.send(Err(reason.clone()));
            }
            for changer in self.changers.drain(..) {
                let _ = changer.reply.send(Err(reason.clone()));
            }
            for taker in self.takers.drain(..) {
                let _ = taker.reply.send(Err(reason.clone()));
            }
            for lister in self.listers.drain(..) {
                let _ = lister.reply.send(Err(reason.clone()));
            }
            while let Ok(message) = self.seat.inbox.try_recv() {
                match message {
                    // The caller this Room was wanted for had gone, and
                    // this one came since: that is no reason to refuse it.
                    // Let go unanswered, its run is asked for again.
                    // Nor is a script that wants a Room to itself.
                    Message::Run { .. } | Message::Script { .. }
                        if reason == REQUESTER_GONE || reason == MAKING_WAY => {}
                    Message::Run { reply, .. } | Message::Script { reply, .. } => {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    Message::Page { reply, .. } => {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    Message::Search { reply, .. } => {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    Message::Change { reply, .. } => {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    Message::Take { reply, .. } => {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    Message::List { reply, .. } => {
                        let _ = reply.send(Err(reason.clone()));
                    }
                    Message::Job { .. }
                    | Message::Stop { .. }
                    | Message::Probe { .. }
                    | Message::Disk { .. }
                    | Message::Inbox { .. }
                    | Message::End { .. } => {}
                }
            }
        }
        for owed in self.owed.drain(..) {
            owed.pay();
        }
        if let Some((op, reply)) = self.after.take() {
            let _ = reply.send(direct(op));
        }
    }
}

impl<D: FnMut(RoomDiskOp) -> DiskReply, P: FnMut(&InboxOp) -> InboxReply> Session for Kept<D, P> {
    fn begin(&mut self) -> Result<(), String> {
        self.intake()?;
        // Nothing is launched for callers that have all gone.
        let asked = self.wanted() || self.late;
        self.part(|waiter| !quiet(&waiter.requester));
        self.unread();
        self.unsought();
        self.unchanged();
        self.untaken();
        self.unlisted();
        if asked && !self.wanted() {
            return Err(String::from(REQUESTER_GONE));
        }
        // The copy of a script whose spawner went before it could take it
        // out. No other Room is to see it.
        if let Err(reason) = (self.inbox)(&InboxOp::ApprovedRemove) {
            tracing::warn!(%reason, "a scheduled script's copy may be on the Room's disk");
        }
        Ok(())
    }

    fn hold(&mut self, supervisor: &UnixStream, launcher: BorrowedFd<'_>) {
        let reason = match self.keep(supervisor, launcher) {
            Ok(never) => match never {},
            Err(reason) => reason,
        };
        tracing::info!(%reason, "the Room session ended");
        // Every job the supervisor was given is lost with the Room. One
        // it was never given didn't start, one in line among them: its
        // name stays free.
        self.asks.clear();
        let line = std::mem::take(&mut self.line);
        let mut ungiven: Vec<JobId> = line.into_iter().map(|queued| queued.job).collect();
        self.asked = None;
        for (job, flight) in std::mem::take(&mut self.flights) {
            if flight.sent {
                opened(&self.ledger).put(job, Over::lost(&reason));
            } else {
                ungiven.push(job);
            }
        }
        for waiter in std::mem::take(&mut self.waiters) {
            // A session that only reached its time limit, or was a
            // script's own, says nothing against the next one. What the
            // supervisor was never given, in line or with a place, is asked
            // for again there, in the wait it has left: it can't run twice.
            let goes_on = reason == CAPPED || reason == ALONE_OVER;
            if goes_on && waiter.started && ungiven.contains(&waiter.job) {
                let whom = Owed::Job(waiter.reply, Err(reason.clone()));
                self.owed.push(Owed::Again(Box::new(whom)));
                continue;
            }
            let answer = self.over(&waiter.job).map_or_else(
                || Err(reason.clone()),
                |state| Ok(told(&waiter.job, state, waiter.started)),
            );
            self.owed.push(Owed::Job(waiter.reply, answer));
        }
        self.leave_files(&reason);
    }

    fn settle(&mut self, down: &mut dyn FnMut() -> Result<(), String>) {
        let mut first = true;
        loop {
            let reason = match down() {
                Ok(()) => {
                    self.unlay();
                    return;
                }
                Err(reason) => reason,
            };
            if first {
                tracing::error!(%reason, "a Room session isn't cleared yet; it stays held");
                first = false;
            }
            self.refuse(&reason);
            if self.left {
                return;
            }
            self.wait_held(&reason);
        }
    }
}

/// A session and the thread that holds it.
struct Live {
    door: Door,
    thread: JoinHandle<()>,
}

/// Whether the spawner has a session.
enum Slot {
    Empty,
    Live(Live),
    /// The broker has gone: no session starts again.
    Shut,
}

impl Slot {
    /// Hands `message` to the live session. It comes back when there is
    /// none: one that ended on its own is seen out first, so its cleanup
    /// is done before anything else uses the Room.
    fn hand(&mut self, message: Message) -> Result<(), Message> {
        let Self::Live(live) = self else {
            return Err(message);
        };
        let message = match live.door.send(message) {
            Ok(()) => return Ok(()),
            Err(message) => message,
        };
        if let Self::Live(ended) = std::mem::replace(self, Self::Empty) {
            let _ = ended.thread.join();
        }
        Err(message)
    }
}

/// How one try at asking the session went.
enum Asked<'a, T> {
    /// It answered.
    Answered(Result<T, String>),
    /// It ended before answering.
    Dropped,
    /// There is none. Nothing starts one while the slot is held.
    Alone(MutexGuard<'a, Slot>, Message, Receiver<Result<T, String>>),
}

/// Starts the thread that holds a session.
type Start = Box<dyn Fn(Seat) -> io::Result<JoinHandle<()>> + Send + Sync>;

/// The spawner's one Room session, as its connections reach it.
///
/// Every request about the Room or its disk comes through here. With a
/// session live, its thread answers; with none, the request is done
/// directly while the slot is held, so no session starts under it. What
/// is asked of a job that is over is answered from the ledger, session or
/// none.
pub(crate) struct Sessions {
    slot: Mutex<Slot>,
    start: Start,
    ledger: Arc<Mutex<Ledger>>,
}

impl Sessions {
    /// `start` starts the thread that holds a session; that thread keeps
    /// its jobs in `ledger` when they are over.
    pub(crate) fn new(
        ledger: Arc<Mutex<Ledger>>,
        start: impl Fn(Seat) -> io::Result<JoinHandle<()>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            slot: Mutex::new(Slot::Empty),
            start: Box::new(start),
            ledger,
        }
    }

    /// A job that is over, as a caller that didn't start it is told.
    fn over(&self, job: &JobId) -> Option<RoomJobAnswer> {
        let state = opened(&self.ledger).get(job)?.state.clone();
        Some(told(job, state, false))
    }

    fn ask<T>(
        &self,
        message: &impl Fn(Sender<Result<T, String>>) -> Result<Message, String>,
    ) -> Result<Asked<'_, T>, String> {
        let (reply, answer) = mpsc::channel();
        let message = message(reply)?;
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*slot, Slot::Shut) {
            return Err(String::from(LEAVING));
        }
        if let Err(message) = slot.hand(message) {
            return Ok(Asked::Alone(slot, message, answer));
        }
        drop(slot);
        Ok(answer.recv().map_or(Asked::Dropped, Asked::Answered))
    }

    /// Asks the live session, or does it `direct`ly when there is none.
    fn ask_or<T>(
        &self,
        message: &impl Fn(Sender<Result<T, String>>) -> Result<Message, String>,
        direct: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        for _ in 0..ATTEMPTS {
            match self.ask(message)? {
                Asked::Answered(answer) => return answer,
                Asked::Dropped => {}
                Asked::Alone(_slot, ..) => return direct(),
            }
        }
        Err(String::from(UNSETTLED))
    }

    /// Runs `run` in the kept Room for the connection at `requester`,
    /// starting a session when there is none. With every place taken it
    /// waits in line for one, for as long as `run` says its caller waits.
    /// Still without a start when that session reaches its time limit, it
    /// is asked for again of the next, in the wait it has left. A name the
    /// spawner knows starts nothing.
    pub(crate) fn run(&self, run: &RoomRun, requester: &UnixStream) -> JobReply {
        let checked = crate::room_job::check(run)?;
        let received = Instant::now();
        let until = received + checked.wait;
        // Asked again, of the session after, it is asked then: its limit
        // doesn't count what it waited in the one before.
        let first = Cell::new(Some(received));
        let message = |reply: Sender<JobReply>| -> Result<Message, String> {
            Ok(Message::Run {
                run: Box::new(run.clone()),
                checked: checked.clone(),
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                asked: first.take().unwrap_or_else(Instant::now),
                until,
                reply,
            })
        };
        self.ask_or_start(&message, || self.over(&run.job))
    }

    /// Runs `script`, which its owner approved, as the job `job` (WO-079):
    /// alone, in a session started for it, which ends with it. An idle
    /// session is ended first. With one in use nothing is started, and the
    /// caller at `requester` is told so ([`IN_USE`]).
    pub(crate) fn script(&self, job: &JobId, script: &[u8], requester: &UnixStream) -> JobReply {
        // The broker has looked at it before each run too. This is the last
        // that does before it's in a Room.
        crate::approved_script::ProposedScript::read("", script.to_vec())
            .map_err(|why| format!("nothing ran: {why}"))?;
        let run = crate::room_job::approved_run(job.clone());
        let checked = crate::room_job::check(&run)?;
        let until = Instant::now() + checked.wait;
        let message = |reply: Sender<JobReply>| -> Result<Message, String> {
            Ok(Message::Script {
                run: Box::new((run.clone(), checked.clone())),
                script: script.to_vec(),
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                asked: Instant::now(),
                until,
                reply,
            })
        };
        self.ask_or_start(&message, || self.over(job))
    }

    /// Hands back a page of the file at `path` in the kept Room: its
    /// lines from line `from`, at most `lines` of them, for the connection
    /// at `requester`. A session is started when there is none.
    pub(crate) fn page(
        &self,
        path: &str,
        from: u64,
        lines: u32,
        requester: &UnixStream,
    ) -> PageReply {
        check_page(path, from, lines)?;
        let message = |reply: Sender<PageReply>| -> Result<Message, String> {
            Ok(Message::Page {
                path: path.to_owned(),
                from,
                lines,
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                reply,
            })
        };
        self.ask_or_start(&message, || None)
    }

    /// Searches the kept Room's files for `search`, for the connection
    /// at `requester`. A session is started when there is none.
    pub(crate) fn search(&self, search: &Search, requester: &UnixStream) -> SearchReply {
        check_search(&search.pattern, &search.path, search.glob.as_deref())?;
        let message = |reply: Sender<SearchReply>| -> Result<Message, String> {
            Ok(Message::Search {
                search: search.clone(),
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                reply,
            })
        };
        self.ask_or_start(&message, || None)
    }

    /// Makes `change` to a file in the kept Room, for the connection at
    /// `requester`. A session is started when there is none.
    ///
    /// A change is handed to a session again only when that session ended
    /// without having taken it. One the supervisor was given and didn't
    /// answer is never asked again: its caller is told it isn't known
    /// whether the file was changed.
    pub(crate) fn change(&self, change: &Change, requester: &UnixStream) -> ChangeReply {
        change.check()?;
        let message = |reply: Sender<ChangeReply>| -> Result<Message, String> {
            Ok(Message::Change {
                change: change.clone(),
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                reply,
            })
        };
        self.ask_or_start(&message, || None)
    }

    /// Hands back a piece of the file at `path` in the kept Room's
    /// workspace, from byte `at`, for the connection at `requester`. A
    /// session is started when there is none.
    pub(crate) fn take(&self, path: &str, at: u64, requester: &UnixStream) -> TakeReply {
        check_take(path, at)?;
        let message = |reply: Sender<TakeReply>| -> Result<Message, String> {
            Ok(Message::Take {
                path: path.to_owned(),
                at,
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                reply,
            })
        };
        self.ask_or_start(&message, || None)
    }

    /// Hands back a page of the folder at `path` in the kept Room's
    /// workspace, after the name `after`, for the connection at
    /// `requester`. A session is started when there is none.
    pub(crate) fn list(&self, path: &str, after: &[u8], requester: &UnixStream) -> ListReply {
        check_list(path, after)?;
        let message = |reply: Sender<ListReply>| -> Result<Message, String> {
            Ok(Message::List {
                path: path.to_owned(),
                after: after.to_vec(),
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                reply,
            })
        };
        self.ask_or_start(&message, || None)
    }

    /// Asks the live session, or starts one for what is asked when there
    /// is none. What `known` answers is the answer, and nothing is asked:
    /// it is looked at before each try.
    fn ask_or_start<T>(
        &self,
        message: &impl Fn(Sender<Result<T, String>>) -> Result<Message, String>,
        known: impl Fn() -> Option<T>,
    ) -> Result<T, String> {
        for _ in 0..ATTEMPTS {
            if let Some(known) = known() {
                return Ok(known);
            }
            match self.ask(message)? {
                Asked::Answered(answer) => return answer,
                Asked::Dropped => {}
                Asked::Alone(mut slot, first, answer) => {
                    let started = Door::pair().and_then(|(door, seat)| {
                        // The thread finds what it was started for
                        // waiting for it.
                        let _ = door.send(first);
                        let thread = (self.start)(seat)?;
                        Ok(Live { door, thread })
                    });
                    *slot = Slot::Live(
                        started
                            .map_err(|error| format!("cannot start the Room session: {error}"))?,
                    );
                    drop(slot);
                    if let Ok(answer) = answer.recv() {
                        return answer;
                    }
                }
            }
        }
        Err(String::from(UNSETTLED))
    }

    /// How `job` is, waiting up to `wait` for it to end. No session is
    /// started for it.
    pub(crate) fn job(&self, job: &JobId, wait: Duration, requester: &UnixStream) -> JobReply {
        let received = Instant::now();
        let message = |reply: Sender<JobReply>| -> Result<Message, String> {
            Ok(Message::Job {
                job: job.clone(),
                wait,
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                received,
                reply,
            })
        };
        let known = || self.over(job).ok_or_else(|| String::from(NO_JOB));
        known().or_else(|_| self.ask_or(&message, known))
    }

    /// Stops `job`, and says how it came out. One that is over already is
    /// told as it is.
    pub(crate) fn stop(&self, job: &JobId, requester: &UnixStream) -> JobReply {
        let message = |reply: Sender<JobReply>| -> Result<Message, String> {
            Ok(Message::Stop {
                job: job.clone(),
                requester: requester.try_clone().map_err(|error| error.to_string())?,
                reply,
            })
        };
        let known = || self.over(job).ok_or_else(|| String::from(NO_JOB));
        known().or_else(|_| self.ask_or(&message, known))
    }

    /// A kept piece of what `job`, which is over, wrote.
    pub(crate) fn output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String> {
        let kept = || {
            opened(&self.ledger)
                .get(job)
                .map(|over| over.piece(stream, end))
        };
        if let Some(piece) = kept() {
            return piece;
        }
        // Running, or not known: a session with it in hand says which.
        let (ours, _theirs) = UnixStream::pair().map_err(|error| error.to_string())?;
        self.job(job, Duration::ZERO, &ours)?;
        kept().unwrap_or_else(|| Err(String::from(NOT_OVER)))
    }

    /// Whether the installed Room works: a live session says so once its
    /// supervisor is ready, and `check` finds out when there is none.
    pub(crate) fn probe(&self, check: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let message = |reply: Sender<Result<(), String>>| -> Result<Message, String> {
            Ok(Message::Probe { reply })
        };
        self.ask_or(&message, check)
    }

    /// Does `op` to the room disk: through the live session, which a
    /// close or a wipe ends first, or `direct`ly when there is none.
    pub(crate) fn disk(
        &self,
        op: RoomDiskOp,
        direct: impl FnOnce(RoomDiskOp) -> DiskReply,
    ) -> DiskReply {
        let message = |reply: Sender<DiskReply>| -> Result<Message, String> {
            Ok(Message::Disk { op, reply })
        };
        self.ask_or(&message, || direct(op))
    }

    /// Does `op` to the room disk's inbox: puts a file in it, lists it,
    /// or takes a file out. Through the live session, which holds the
    /// disk, or `direct`ly when there is none. No session is started for
    /// it.
    ///
    /// A file is handed to a session again only when that session ended
    /// without having taken it. One that was taken and not answered for is
    /// never put again: its caller is told that nobody knows whether it's in
    /// ([`crate::spawner::INBOX_UNHEARD`]).
    pub(crate) fn inbox(
        &self,
        op: &InboxOp,
        direct: impl FnOnce(&InboxOp) -> InboxReply,
    ) -> InboxReply {
        let taken = Arc::new(AtomicBool::new(false));
        let message = |reply: Sender<InboxReply>| -> Result<Message, String> {
            Ok(Message::Inbox {
                op: op.clone(),
                taken: Arc::clone(&taken),
                reply,
            })
        };
        let is_put = matches!(op, InboxOp::Put { .. });
        for _ in 0..ATTEMPTS {
            match self.ask(&message)? {
                Asked::Answered(answer) => return answer,
                Asked::Dropped if is_put && taken.load(Ordering::SeqCst) => {
                    return Err(format!(
                        "{}: the Room session ended with it in hand",
                        crate::spawner::INBOX_UNHEARD
                    ));
                }
                Asked::Dropped => {}
                Asked::Alone(_slot, ..) => return direct(op),
            }
        }
        Err(String::from(UNSETTLED))
    }

    /// Ends the session, waits until it is down, and lets no other start.
    pub(crate) fn shut(&self, reason: &'static str) {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Slot::Live(live) = std::mem::replace(&mut *slot, Slot::Shut) {
            let _ = live.door.send(Message::End { reason });
            let _ = live.thread.join();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
