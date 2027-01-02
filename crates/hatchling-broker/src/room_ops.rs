//! A session's use of the Room: the agent's own computer.
//!
//! An agent session with its person there (a chat) may run a command in
//! the Room, ask after one it ran, and stop one. The command is a program
//! and its arguments, as they are; the spawner starts it in the Room, as
//! the Room's user, and what comes back is the Room's own words: bounded
//! here, and untrusted wherever it goes.
//!
//! A session names nothing: the broker gives each command its name, so no
//! session can ask after another's. A command still running when its
//! session ends is stopped, since nothing would be there to hear how it
//! came out.
//!
//! The same session may read a page of a file there. The Room's
//! supervisor reads it: no command is run, and nothing here looks into
//! what the file holds. It is carried as it came, with what isn't text
//! shown as the replacement character.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::net::UnixStream;

use hatchling_core::room::{
    Captured, End, Ended, Found, JobId, Page, Stream, WORKSPACE, check_page, check_search,
    spill_path,
};
use hatchling_core::run_record::JobState;
use hatchling_core::ui::{RoomDiskCondition, RoomDiskView};
use hatchling_core::{
    ROOM_HEAD_BYTES, ROOM_READ_LINES, ROOM_TAIL_BYTES, ROOM_WAIT_MAX_SECS, ROOM_WAIT_SECS, RoomOp,
    RoomResult, RoomStopped, RoomText,
};

use crate::config::Config;
use crate::room_job::{RoomJob, RoomJobAnswer, RoomJobState, RoomJobStopped, RoomRun};
use crate::room_session::{NO_JOB, for_the_agent};
use crate::spawner::{RoomChange, RoomChanged, RoomSearch};

/// What a session without its person there is told.
const UNATTENDED: &str =
    "commands run only in a chat, with the owner there: this run has no computer";

/// What a session is told where there is no Room to ask.
pub(crate) const NO_ROOM: &str = "there is no computer on this install";

/// What runs a command in the Room: the spawner, or a stand-in for it.
pub(crate) trait Rooms {
    /// As [`crate::spawner::Spawner::room_run_for`].
    fn run(&self, run: &RoomRun, caller: Option<&UnixStream>) -> Result<RoomJobAnswer, String>;
    /// As [`crate::spawner::Spawner::room_job_for`].
    fn job(
        &self,
        job: &JobId,
        wait_secs: u32,
        caller: Option<&UnixStream>,
    ) -> Result<RoomJobAnswer, String>;
    /// As [`crate::spawner::Spawner::room_stop`].
    fn stop(&self, job: &JobId) -> Result<RoomJobAnswer, String>;
    /// As [`crate::spawner::Spawner::room_output`].
    fn output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String>;
    /// As [`crate::spawner::Spawner::room_page`].
    fn page(&self, path: &str, from: u64, lines: u32) -> Result<Page, String>;
    /// As [`crate::spawner::Spawner::room_search`].
    fn search(&self, search: &RoomSearch) -> Result<Found, String>;
    /// As [`crate::spawner::Spawner::room_change`].
    fn change(&self, change: &RoomChange) -> Result<RoomChanged, String>;
    /// As [`crate::spawner::Spawner::room_take`].
    fn take(&self, path: &str) -> Result<Vec<u8>, String>;
    /// As [`crate::spawner::Spawner::room_list`].
    fn list(&self, path: &str) -> Result<crate::spawner::Listing, String>;
}

/// The real Room's answers, each failure in words the agent may be told
/// ([`for_the_agent`], #570).
impl Rooms for crate::spawner::Spawner {
    fn run(&self, run: &RoomRun, caller: Option<&UnixStream>) -> Result<RoomJobAnswer, String> {
        self.room_run_for(run, caller).map_err(for_the_agent)
    }

    fn job(
        &self,
        job: &JobId,
        wait_secs: u32,
        caller: Option<&UnixStream>,
    ) -> Result<RoomJobAnswer, String> {
        self.room_job_for(job, wait_secs, caller)
            .map_err(for_the_agent)
    }

    fn stop(&self, job: &JobId) -> Result<RoomJobAnswer, String> {
        self.room_stop(job).map_err(for_the_agent)
    }

    fn output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String> {
        self.room_output(job, stream, end).map_err(for_the_agent)
    }

    fn page(&self, path: &str, from: u64, lines: u32) -> Result<Page, String> {
        self.room_page(path, from, lines).map_err(for_the_agent)
    }

    fn search(&self, search: &RoomSearch) -> Result<Found, String> {
        self.room_search(search).map_err(for_the_agent)
    }

    fn change(&self, change: &RoomChange) -> Result<RoomChanged, String> {
        self.room_change(change).map_err(for_the_agent)
    }

    fn take(&self, path: &str) -> Result<Vec<u8>, String> {
        self.room_take(path).map_err(for_the_agent)
    }

    fn list(&self, path: &str) -> Result<crate::spawner::Listing, String> {
        self.room_list(path).map_err(for_the_agent)
    }
}

/// The agent's computer, where the broker has a spawner to ask.
pub(crate) fn here() -> Option<&'static dyn Rooms> {
    crate::spawner::spawner().map(|spawner| -> &dyn Rooms { spawner })
}

/// Whether there is a Room a run could be offered: a spawner, nothing that
/// stops the Room starting here, and its room disk open with nothing
/// turning the room off.
pub(crate) fn open() -> bool {
    can_open(crate::room_launch::could_start(), disk_open)
}

/// Whether there is a Room to offer, where it could start as the broker did
/// (`could_start`, #549) and its disk is open, as `disk` says: asked only
/// where it could.
fn can_open(could_start: bool, disk: impl FnOnce() -> bool) -> bool {
    could_start && disk()
}

/// Whether the room disk is open, whether or not the Room could start: what
/// the owner put in its inbox is there to be listed and taken out.
pub(crate) fn disk_open() -> bool {
    is_open(
        crate::spawner::spawner().is_some(),
        crate::room_disk::view_here,
    )
}

/// Whether the room disk is open, with a spawner or none (`spawner`) and
/// the disk as `disk` says it is: asked only where there is a spawner to
/// ask.
fn is_open(spawner: bool, disk: impl FnOnce() -> RoomDiskView) -> bool {
    spawner && {
        let disk = disk();
        disk.state == RoomDiskCondition::Open && disk.off.is_none()
    }
}

/// Whether a session under `config` has its person there: a chat, as its
/// web and its activity take it.
pub(crate) const fn attended(config: &Config) -> bool {
    config.web.attended && config.scheduler.followup.is_some()
}

/// Whether a run is offered its computer: a chat (`chat`), with the Room
/// open. Whether it is open is asked only for a chat.
pub(crate) fn offered(chat: bool, open: impl FnOnce() -> bool) -> bool {
    chat && open()
}

/// One session's commands in the Room.
pub(crate) struct RoomSession<'r> {
    /// Whether the session may ask: its person is there.
    attended: bool,
    /// What runs its commands, where there is something to.
    rooms: Option<&'r dyn Rooms>,
    /// The session's own connection: once it is hung up on, a command it
    /// asked for and that has no place in the Room yet is let go, and one it
    /// asks after isn't waited for.
    caller: Option<&'r UnixStream>,
    /// What every name this session gives a command starts with.
    stem: String,
    /// How many commands it has named.
    named: u32,
    /// The commands it ran, by name.
    ran: BTreeSet<JobId>,
    /// Those of them known to be over.
    over: BTreeSet<JobId>,
    /// How it hands the owner a file, where it may (WO-041).
    handing: Option<crate::hand_over::Handing<'r>>,
    /// How each command earlier replies in its conversation ran came
    /// out, by its name, where it has a conversation (WO-044).
    earlier: Option<Box<Earlier<'r>>>,
    /// What `earlier` said, once it was first asked: the records are read
    /// once a session, however often a cell asks.
    earlier_read: OnceCell<BTreeMap<String, JobState>>,
}

/// How each command earlier replies ran came out, by its name, as their
/// records say.
pub(crate) type Earlier<'r> = dyn Fn() -> BTreeMap<String, JobState> + 'r;

impl Drop for RoomSession<'_> {
    /// A session that ends stops what it left running: nothing is there
    /// to ask how it came out.
    fn drop(&mut self) {
        if let Some(rooms) = self.rooms {
            for job in self.ran.difference(&self.over) {
                if let Err(error) = rooms.stop(job) {
                    tracing::warn!(job = job.as_str(), %error, "a session's Room command could not be stopped as it ended");
                }
            }
        }
    }
}

impl<'r> RoomSession<'r> {
    /// The Room for a session under `config`, asked through the broker's
    /// spawner. A session's person is there in a chat, as for its web
    /// and its activity.
    ///
    /// The session is asked on `caller`. A command that waits for a place
    /// in the Room is let go once that is hung up on: nothing would hear
    /// how it came out, so it must not start.
    pub(crate) fn new(config: &Config, caller: &'r UnixStream) -> Self {
        let mut session = Self::over_rooms(
            attended(config),
            here(),
            // A name's stem is short for a model to say again, and unlike
            // any other session's. With no entropy there is none, and
            // nothing is run.
            crate::approval::random_hex("j")
                .ok()
                .and_then(|hex| hex.get(..9).map(str::to_owned)),
        );
        session.caller = Some(caller);
        session
    }

    /// The Room `rooms` for a session that is `attended`, naming its
    /// commands from `stem`.
    fn over_rooms(attended: bool, rooms: Option<&'r dyn Rooms>, stem: Option<String>) -> Self {
        Self {
            attended,
            rooms: rooms.filter(|_| stem.is_some()),
            caller: None,
            stem: stem.unwrap_or_default(),
            named: 0,
            ran: BTreeSet::new(),
            over: BTreeSet::new(),
            handing: None,
            earlier: None,
            earlier_read: OnceCell::new(),
        }
    }

    /// Answers a name it didn't run from what `earlier` says of it.
    #[must_use]
    pub(crate) fn asking_earlier(mut self, earlier: Box<Earlier<'r>>) -> Self {
        self.earlier = Some(earlier);
        self
    }

    /// Hands the owner a file as `handing` does.
    #[must_use]
    pub(crate) fn handing(mut self, handing: crate::hand_over::Handing<'r>) -> Self {
        self.handing = Some(handing);
        self
    }

    /// Answers `op`.
    pub(crate) fn handle(&mut self, op: &RoomOp) -> RoomResult {
        if !self.attended {
            return refused(UNATTENDED);
        }
        let Some(rooms) = self.rooms else {
            return self.roomless(op);
        };
        match op {
            RoomOp::Run {
                argv,
                dir,
                stdin,
                wait_secs,
                limit_secs,
            } => {
                let Some(job) = self.name() else {
                    return refused("this chat has run as many commands as it may");
                };
                let run = RoomRun {
                    job: job.clone(),
                    argv: argv.clone(),
                    dir: dir.as_deref().map(placed),
                    stdin: stdin.clone().unwrap_or_default().into_bytes(),
                    limit_secs: *limit_secs,
                    wait_secs: wait(*wait_secs),
                };
                // What can't be asked is known here, before anything is.
                if let Err(reason) = crate::room_job::check(&run) {
                    return RoomResult::Refused { reason };
                }
                tracing::info!(
                    job = job.as_str(),
                    program = ?argv.first().map_or("", String::as_str),
                    arguments = argv.len().saturating_sub(1),
                    "a session runs a command in the Room"
                );
                self.ran.insert(job.clone());
                match rooms.run(&run, self.caller) {
                    Ok(answer) => self.told(rooms, answer.job),
                    Err(reason) => self.unanswered(rooms, &job, reason),
                }
            }
            RoomOp::Job { job, wait_secs } => {
                let Some(job) = self.own(job) else {
                    return self.not_own(job);
                };
                match rooms.job(&job, wait(*wait_secs), self.caller) {
                    Ok(answer) => self.told(rooms, answer.job),
                    Err(reason) => RoomResult::Failed {
                        reason,
                        job: Some(job.as_str().to_owned()),
                    },
                }
            }
            RoomOp::Stop { job } => {
                let Some(job) = self.own(job) else {
                    return self.not_own(job);
                };
                match rooms.stop(&job) {
                    Ok(answer) => self.told(rooms, answer.job),
                    Err(reason) => RoomResult::Failed {
                        reason,
                        job: Some(job.as_str().to_owned()),
                    },
                }
            }
            RoomOp::Read { path, from, lines } => paged(rooms, path, *from, *lines),
            RoomOp::Search {
                pattern,
                path,
                glob,
                ignore_case,
                literal,
            } => searched(
                rooms,
                RoomSearch {
                    pattern: pattern.clone(),
                    path: placed(path.as_deref().unwrap_or(WORKSPACE)),
                    glob: glob.clone(),
                    ignore_case: *ignore_case,
                    literal: *literal,
                },
            ),
            RoomOp::Write { .. } | RoomOp::Edit { .. } => changed(rooms, op),
            RoomOp::HandOver { path } => self.hand(|handing| handing.hand(rooms, path)),
            RoomOp::HandOverFolder { path } => {
                self.hand(|handing| handing.hand_folder(rooms, path))
            }
        }
    }

    /// What `hand` gives, through this session's way to hand the owner
    /// something: none where the operator gave the broker no Library.
    fn hand(&self, hand: impl FnOnce(&crate::hand_over::Handing<'r>) -> RoomResult) -> RoomResult {
        self.handing.as_ref().map_or_else(
            || RoomResult::NotHandedOver {
                reason: String::from(crate::hand_over::OFF_HERE),
            },
            hand,
        )
    }

    /// The next name this session gives a command, while it has one.
    fn name(&mut self) -> Option<JobId> {
        self.named = self.named.checked_add(1)?;
        format!("{}-{}", self.stem, self.named).parse().ok()
    }

    /// What `op` is answered where there is no Room to ask. What an
    /// earlier reply's command came to is in its record all the same.
    fn roomless(&self, op: &RoomOp) -> RoomResult {
        if let RoomOp::Job { job, .. } | RoomOp::Stop { job } = op {
            if let Some(told) = self.earlier_told(job) {
                return told;
            }
        }
        let reason = String::from(NO_ROOM);
        if matches!(op, RoomOp::Read { .. }) {
            RoomResult::NoPage { reason }
        } else if matches!(op, RoomOp::Search { .. }) {
            RoomResult::NoSearch { reason }
        } else if matches!(op, RoomOp::Write { .. } | RoomOp::Edit { .. }) {
            RoomResult::NoChange { reason }
        } else if matches!(op, RoomOp::HandOver { .. } | RoomOp::HandOverFolder { .. }) {
            RoomResult::NotHandedOver { reason }
        } else {
            RoomResult::Failed { reason, job: None }
        }
    }

    /// What the session is told of `name`, a command it didn't run: how a
    /// command an earlier reply ran by that name came out, or that it ran
    /// none. In the broker's words, as a refusal: a lost answer would say
    /// this session's Room closed, and an ended one would say what it
    /// wrote, which no record keeps.
    fn not_own(&self, name: &str) -> RoomResult {
        self.earlier_told(name)
            .unwrap_or_else(|| RoomResult::Unknown {
                job: name.to_owned(),
            })
    }

    /// What the session is told of `name` as an earlier reply's record
    /// says it came out: none where no record keeps it.
    fn earlier_told(&self, name: &str) -> Option<RoomResult> {
        // Only a name the broker could have given is looked for.
        name.parse::<JobId>().ok()?;
        let earlier = self.earlier.as_ref()?;
        let state = self.earlier_read.get_or_init(earlier).get(name)?;
        Some(RoomResult::Refused {
            reason: ran_earlier(name, state),
        })
    }

    /// The command `name` names, if this session ran it.
    fn own(&self, name: &str) -> Option<JobId> {
        let job: JobId = name.parse().ok()?;
        self.ran.contains(&job).then_some(job)
    }

    /// A run the spawner didn't answer with a job: whether one was
    /// started all the same is asked before anything is said, so nothing
    /// is run twice for a lost answer.
    ///
    /// A spawner that knows no such job never will, though this is asked on
    /// another connection than the run was. An ask that got no answer has
    /// its own connection ended before this one is opened, and a session
    /// starts nothing for a caller that has gone, however late it takes the
    /// ask in. So the name is forgotten: kept, each would be one more stop
    /// to ask for as this session ends.
    fn unanswered(&mut self, rooms: &dyn Rooms, job: &JobId, reason: String) -> RoomResult {
        match rooms.job(job, 0, None) {
            Ok(answer) => self.told(rooms, answer.job),
            Err(none) if none == NO_JOB => {
                self.ran.remove(job);
                RoomResult::Failed { reason, job: None }
            }
            Err(_) => RoomResult::Failed {
                reason,
                job: Some(job.as_str().to_owned()),
            },
        }
    }

    /// What the session is told of `job`, as the spawner says it is.
    fn told(&mut self, rooms: &dyn Rooms, job: RoomJob) -> RoomResult {
        let name = job.job.as_str().to_owned();
        match job.state {
            RoomJobState::Running { ran_ms } => RoomResult::Running { job: name, ran_ms },
            RoomJobState::Lost { why } => {
                self.over.insert(job.job);
                RoomResult::Lost {
                    job: name,
                    why: for_the_agent(why),
                }
            }
            RoomJobState::Ended {
                how,
                stopped,
                ran_ms,
                stdout,
                stderr,
            } => {
                let stdout = text(rooms, &job.job, Stream::Stdout, &stdout);
                let stderr = text(rooms, &job.job, Stream::Stderr, &stderr);
                self.over.insert(job.job);
                let (exit, signal) = match how {
                    Ended::Exited(code) => (Some(code), None),
                    Ended::Signaled(signal) => (None, Some(signal)),
                };
                RoomResult::Ended {
                    job: name,
                    exit,
                    signal,
                    stopped: stopped.map(|why| match why {
                        RoomJobStopped::Limit => RoomStopped::Limit,
                        RoomJobStopped::Asked => RoomStopped::Asked,
                    }),
                    ran_ms,
                    stdout,
                    stderr,
                }
            }
        }
    }
}

/// What a session is told of `job`, run by an earlier reply, that came to
/// `state`.
fn ran_earlier(job: &str, state: &JobState) -> String {
    let how = match state {
        JobState::Lost { why } => {
            return format!(
                "{job} ran in an earlier reply, and was lost: {why}. What it wrote to /workspace then is there, and may be half done"
            );
        }
        JobState::Running | JobState::Unknown => {
            String::from("was stopped as that reply ended, if it was still running")
        }
        JobState::Ended {
            stopped: Some(RoomStopped::Limit),
            ..
        } => String::from("was stopped at its time limit"),
        JobState::Ended {
            stopped: Some(RoomStopped::Asked),
            ..
        } => String::from("was stopped"),
        JobState::Ended {
            exit: Some(code),
            stopped: None,
            ..
        } => format!("exited with code {code}"),
        JobState::Ended {
            exit: None,
            signal: Some(signal),
            stopped: None,
        } => format!("was ended by signal {signal}"),
        JobState::Ended {
            exit: None,
            signal: None,
            stopped: None,
        } => String::from("ended"),
    };
    format!(
        "{job} ran in an earlier reply, and {how}. What it wrote then wasn't kept: run it again if you need it"
    )
}

/// What reading a page of the file a session names comes to, asked of
/// `rooms`: from the first line and the ordinary count unless it says.
fn paged(rooms: &dyn Rooms, path: &str, from: Option<u64>, lines: Option<u32>) -> RoomResult {
    let path = placed(path);
    let from = from.unwrap_or(1);
    let lines = lines.unwrap_or(ROOM_READ_LINES);
    // What can't be asked is known here, before anything is.
    if let Err(reason) = check_page(&path, from, lines) {
        return refused(reason);
    }
    // The log says a file was read, and not which.
    tracing::info!(from, lines, "a session reads a file in the Room");
    match rooms.page(&path, from, lines) {
        Ok(page) => RoomResult::Page {
            path,
            from,
            text: words(&page.bytes),
            more: page.more,
            cut: page.cut,
            size: page.size,
        },
        Err(reason) => RoomResult::NoPage { reason },
    }
}

/// What a search of the Room's files comes to, asked of `rooms`.
fn searched(rooms: &dyn Rooms, search: RoomSearch) -> RoomResult {
    // What can't be asked is known here, before anything is.
    if let Err(reason) = check_search(&search.pattern, &search.path, search.glob.as_deref()) {
        return refused(reason);
    }
    // The log says files were searched, and not for what or where.
    tracing::info!(
        glob = search.glob.is_some(),
        "a session searches files in the Room"
    );
    match rooms.search(&search) {
        Ok(found) => RoomResult::Found {
            path: search.path,
            text: words(&found.bytes),
            more: found.more,
        },
        Err(reason) => RoomResult::NoSearch { reason },
    }
}

/// The change to a file that `op` asks for, as the Room is asked for it,
/// when it asks for one: a path that isn't absolute is under the
/// workspace.
fn change_of(op: &RoomOp) -> Option<RoomChange> {
    match op {
        RoomOp::Write {
            path,
            text,
            replace,
        } => Some(RoomChange::Write {
            path: placed(path),
            bytes: text.clone().into_bytes(),
            replace: *replace,
        }),
        RoomOp::Edit {
            path,
            old,
            new,
            all,
        } => Some(RoomChange::Edit {
            path: placed(path),
            old: old.clone().into_bytes(),
            new: new.clone().into_bytes(),
            all: *all,
        }),
        RoomOp::Run { .. }
        | RoomOp::Job { .. }
        | RoomOp::Stop { .. }
        | RoomOp::Read { .. }
        | RoomOp::Search { .. }
        | RoomOp::HandOver { .. }
        | RoomOp::HandOverFolder { .. } => None,
    }
}

/// What the change to one of the Room's files that `op` asks for comes
/// to, asked of `rooms`.
fn changed(rooms: &dyn Rooms, op: &RoomOp) -> RoomResult {
    let Some(change) = change_of(op) else {
        return refused("that asks for no change to a file");
    };
    // What can't be asked is known here, before anything is.
    if let Err(reason) = change.check() {
        return refused(reason);
    }
    // The log says a file was written or edited, and not which or with
    // what.
    let edit = matches!(change, RoomChange::Edit { .. });
    tracing::info!(edit, "a session changes a file in the Room");
    let made = rooms.change(&change);
    let (RoomChange::Write { path, .. } | RoomChange::Edit { path, .. }) = change;
    match made {
        Ok(RoomChanged::Wrote(wrote)) => RoomResult::Wrote {
            path,
            bytes: wrote.size,
            replaced: wrote.replaced,
        },
        Ok(RoomChanged::Edited(edited)) => RoomResult::Edited {
            path,
            replaced: edited.replaced,
            line: edited.line,
            bytes: edited.size,
        },
        Err(reason) => RoomResult::NoChange { reason },
    }
}

/// A refusal, in `reason`'s words.
fn refused(reason: &str) -> RoomResult {
    RoomResult::Refused {
        reason: reason.to_owned(),
    }
}

/// The file or folder a session names, as the Room is asked for it: a path
/// that isn't absolute is under the workspace.
pub(crate) fn placed(path: &str) -> String {
    if path.starts_with('/') {
        return path.to_owned();
    }
    format!("{WORKSPACE}/{path}")
}

/// How long an op waits for its command to end, of the wait it names.
fn wait(asked: Option<u32>) -> u32 {
    asked.unwrap_or(ROOM_WAIT_SECS).min(ROOM_WAIT_MAX_SECS)
}

/// What the ended command `job` wrote to `stream`, as much as is shown,
/// from the pieces the spawner kept. A piece that can't be had shows
/// nothing, and says how much that leaves out.
fn text(rooms: &dyn Rooms, job: &JobId, stream: Stream, kept: &Captured) -> RoomText {
    let piece = |end, held: u32| {
        if held == 0 {
            return Vec::new();
        }
        rooms.output(job, stream, end).unwrap_or_else(|error| {
            tracing::warn!(job = job.as_str(), %error, "what a Room command wrote could not be had");
            Vec::new()
        })
    };
    let head = piece(End::Head, kept.head);
    let tail = piece(End::Tail, kept.tail);
    let (head, tail, left_out) = shown(&head, &tail, kept);
    RoomText {
        head,
        tail,
        left_out,
        total: kept.total(),
        file: spill_path(job, stream),
        file_cut: kept.spill_cut,
    }
}

/// The start and the end of a stream that are shown, and how many of its
/// bytes aren't, from the kept pieces `head` and `tail` and the counts
/// `kept`. A stream no longer than what is shown is all in the start.
fn shown(head: &[u8], tail: &[u8], kept: &Captured) -> (String, String, u64) {
    let whole = kept.dropped == 0;
    if whole && head.len().saturating_add(tail.len()) <= ROOM_HEAD_BYTES + ROOM_TAIL_BYTES {
        let all = [head, tail].concat();
        let left_out = kept.total().saturating_sub(length(&all));
        return (words(&all), String::new(), left_out);
    }
    let first = start(head, ROOM_HEAD_BYTES);
    // The end is the tail piece's. Where that is short, the stream has no
    // gap, and its end reaches back into the head piece.
    let rest = if whole {
        [head.get(first.len()..).unwrap_or_default(), tail].concat()
    } else {
        tail.to_vec()
    };
    let last = finish(&rest, ROOM_TAIL_BYTES);
    let left_out = kept
        .total()
        .saturating_sub(length(first))
        .saturating_sub(length(last));
    (words(first), words(last), left_out)
}

/// How many bytes `bytes` is.
fn length(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

/// `bytes` as text: what isn't UTF-8 is shown as the replacement
/// character.
fn words(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Whether `byte` is inside a UTF-8 character, not the start of one.
const fn inside(byte: u8) -> bool {
    byte & 0xC0 == 0x80
}

/// The longest a character is in UTF-8, less one: how far inside one a
/// cut can be.
const INSIDE_MOST: usize = 3;

/// At most the first `most` bytes of `bytes`, ending on a whole character
/// where it is cut. Bytes that are no character's are cut where they are.
pub(crate) fn start(bytes: &[u8], most: usize) -> &[u8] {
    let end = bytes.len().min(most);
    let whole = |at: &usize| bytes.get(*at).is_none_or(|byte| !inside(*byte));
    let cut = (end.saturating_sub(INSIDE_MOST)..=end)
        .rev()
        .find(whole)
        .unwrap_or(end);
    bytes.get(..cut).unwrap_or_default()
}

/// At most the last `most` bytes of `bytes`, starting on a whole character
/// where it is cut. Bytes that are no character's are cut where they are.
pub(crate) fn finish(bytes: &[u8], most: usize) -> &[u8] {
    let from = bytes.len().saturating_sub(most);
    let whole = |at: &usize| bytes.get(*at).is_none_or(|byte| !inside(*byte));
    let cut = (from..=from.saturating_add(INSIDE_MOST))
        .find(whole)
        .unwrap_or(from);
    bytes.get(cut..).unwrap_or_default()
}

#[cfg(test)]
mod tests;
