//! The runs of a schedule that is a script's (WO-079): the broker's own, with
//! no agent and no model.
//!
//! [`ScriptLauncher`] wraps the launcher of every other run. It takes the
//! sealed copy the owner approved, held against its hash, and asks the
//! spawner to run it alone in a Room started for it. What it printed, under
//! a line in the broker's words, is the run's output, which the dispatcher
//! delivers to the owner's chat as it does any other's.
//!
//! - **It waits its turn.** While a chat's run is answering, a due script
//!   isn't claimed. One claimed as something else took the computer asks
//!   again for [`WAIT`].
//! - **A pause ends it,** as it does any run without its owner: its caller
//!   hangs up and its job is stopped. One that was over by then is told as it
//!   ended, and one that only waited is told as never started.
//! - **So does its removal,** and nothing is said of it. What it's to run is
//!   read again before each try, and the store ends the run of a schedule
//!   that goes, so there's no moment in which a removed script starts.
//! - **Every other end is told.** The text says how it ended, and the
//!   schedule's record keeps it. Three failures in a row stop the schedule
//!   ([`hatchling_scheduler::ScheduledScript::stopped`]).
//! - **What it printed is the owner's to read, and no one's to act on.** It's
//!   shown as plain text, in a block of its own that it can't close, and no
//!   run is given it. The log and Activity have its size alone.

use std::fmt::Write as _;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread::Scope;
use std::time::{Duration, Instant};

use hatchling_artifact::request::sha256_hex;
use hatchling_channel::LocalHub;
use hatchling_core::answer::whole_lines;
use hatchling_core::room::{Captured, Ended, JobId};
use hatchling_core::subagent::{ActivityEvent, SubagentEvent};
use hatchling_core::{ScriptEnd, ScriptRan};
use hatchling_scheduler::dispatcher::{LOST_SCRIPT, PAUSED_BEFORE_START};
use hatchling_scheduler::{
    Ending, FileNow, Launcher, Run, RunRequest, SCRIPT_FAILURES, ScheduledScript, Timestamp,
};
use hatchling_vault::OpensStores;

use crate::held_check::HeldHit;
use crate::room_job::{End, RoomJobAnswer, RoomJobState, RoomJobStopped, Stream};
use crate::room_session::{IN_USE, NO_COPY_FULL, NO_JOB};
use crate::run_launcher::Pausable;
use crate::schedule_ops::RAN_ONCE;
use crate::schedule_ops::script::{Found, KeptScript, Next};
use crate::{Config, SealedScheduleStore};

/// The most of what a script printed that is posted, in bytes.
const POSTED: usize = 8_192;

/// Of that, how much is its end, when it printed more.
const POSTED_END: usize = 2_048;

/// Of that, how much is what it wrote of its failure.
const POSTED_ERROR: usize = 2_048;

/// How long a script that has been claimed waits for the computer.
const WAIT: Duration = Duration::from_secs(3_600);

/// How long it waits before it asks again.
const AGAIN: Duration = Duration::from_secs(5);

/// How often it looks whether the owner has paused.
const LOOK: Duration = Duration::from_millis(100);

/// How much of a job's name there is, `script-` and 16 random bytes in hex:
/// a job's name is at most 64 bytes long.
const JOB_NAME: usize = 39;

/// Why a run ended that the owner's pause cut off.
const PAUSED: &str = "the owner paused Hatchling while the script ran";

/// Why a run ended whose thread went without a word.
const UNHEARD: &str = "the script's run ended, and it isn't known how";

/// The agent's computer, for a script that has it alone.
pub(crate) trait Alone: Sync {
    /// As [`crate::spawner::Spawner::room_script`].
    fn run(&self, job: &JobId, script: &[u8], caller: &UnixStream)
    -> Result<RoomJobAnswer, String>;
    /// As [`crate::spawner::Spawner::room_stop`].
    fn stop(&self, job: &JobId) -> Result<RoomJobAnswer, String>;
    /// As [`crate::spawner::Spawner::room_output`].
    fn output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String>;
    /// As [`crate::spawner::Spawner::room_take`].
    fn take(&self, path: &str) -> Result<Vec<u8>, String>;
}

impl Alone for crate::spawner::Spawner {
    fn run(
        &self,
        job: &JobId,
        script: &[u8],
        caller: &UnixStream,
    ) -> Result<RoomJobAnswer, String> {
        self.room_script(job, script, caller)
    }

    fn stop(&self, job: &JobId) -> Result<RoomJobAnswer, String> {
        self.room_stop(job)
    }

    fn output(&self, job: &JobId, stream: Stream, end: End) -> Result<Vec<u8>, String> {
        self.room_output(job, stream, end)
    }

    fn take(&self, path: &str) -> Result<Vec<u8>, String> {
        self.room_take(path)
    }
}

/// The agent's computer, where the broker has a spawner to ask.
fn here() -> Option<&'static dyn Alone> {
    crate::spawner::spawner().map(|spawner| -> &dyn Alone { spawner })
}

/// The launcher of every other run, with a script's answered by the broker.
pub struct ScriptLauncher<'scope, 'env, L> {
    scope: &'scope Scope<'scope, 'env>,
    config: &'env Config,
    key: &'env dyn OpensStores,
    hub: Option<&'env LocalHub>,
    rooms: Option<&'env dyn Alone>,
    wait: Duration,
    again: Duration,
    inner: L,
}

impl<L: std::fmt::Debug> std::fmt::Debug for ScriptLauncher<'_, '_, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptLauncher")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

impl<'scope, 'env, L> ScriptLauncher<'scope, 'env, L> {
    /// `inner`, with the scripts of `config`'s schedules, sealed under `key`,
    /// run by the broker in the agent's computer, once no run answers in the
    /// chat of `hub`.
    #[must_use]
    pub fn new(
        scope: &'scope Scope<'scope, 'env>,
        config: &'env Config,
        key: &'env dyn OpensStores,
        hub: Option<&'env LocalHub>,
        inner: L,
    ) -> Self {
        Self {
            scope,
            config,
            key,
            hub,
            rooms: here(),
            wait: WAIT,
            again: AGAIN,
            inner,
        }
    }
}

/// Whether a run is answering in the chat of `hub`: a script waits for it.
fn answering(hub: Option<&LocalHub>) -> bool {
    hub.is_some_and(crate::follow_ups::in_flight_for)
}

impl<L> ScriptLauncher<'_, '_, L> {
    /// That `request`, for a run of an agent, isn't of a schedule whose record
    /// lost its script to an older Hatchling: an agent is no stand-in for it.
    /// That's told once: the schedule goes with it, as it could only fail.
    fn has_its_script(&self, request: &RunRequest) -> Result<(), String> {
        let store = SealedScheduleStore::new(&self.config.scheduler.root, self.key);
        if !request.chat && self.config.scheduler.enabled() {
            match store.lost_its_script(&request.schedule_id) {
                Ok(false) => {}
                Ok(true) => {
                    if let Err(error) = store.end_lost(&request.schedule_id) {
                        tracing::error!(schedule = %request.schedule_id, %error, "a schedule that lost its script couldn't be taken off the clock");
                    }
                    return Err(String::from(LOST_SCRIPT));
                }
                Err(error) => return Err(format!("the schedule store can't be read: {error}")),
            }
        }
        Ok(())
    }

    /// Ends the agent's run just started for `request` if its schedule was
    /// removed since its claim (#1584): that ends only the runs known by then,
    /// and this one wasn't until it had started.
    fn end_if_removed(&self, request: &RunRequest) {
        // A hook's has an event, and no schedule.
        if request.chat || request.event.is_some() || !self.config.scheduler.enabled() {
            return;
        }
        let id = &request.schedule_id;
        match SealedScheduleStore::new(&self.config.scheduler.root, self.key).is_kept(id) {
            Ok(true) => {}
            Ok(false) => {
                let ended = crate::run_launcher::end_removed(&self.config.scheduler.root, id);
                crate::schedule_runs::note_removed(self.config, id, &ended);
            }
            Err(error) => {
                tracing::error!(schedule = %id, %error, "whether a run's schedule is still there can't be read: it goes on");
            }
        }
    }
}

impl<L: Launcher> Launcher for ScriptLauncher<'_, '_, L> {
    type Run = ScriptRun<L::Run>;

    /// Any other run, unless a script is kept for its schedule
    /// ([`ScriptLauncher::has_its_script`]).
    fn launch(&self, request: RunRequest) -> Result<Self::Run, String> {
        self.has_its_script(&request)?;
        let started = self.inner.launch(request.clone())?;
        self.end_if_removed(&request);
        Ok(ScriptRun::Other(started))
    }

    fn launch_last(&self, request: RunRequest) -> Result<Self::Run, String> {
        self.has_its_script(&request)?;
        let started = self.inner.launch_last(request.clone())?;
        self.end_if_removed(&request);
        Ok(ScriptRun::Other(started))
    }

    fn script_may_start(&self) -> bool {
        !answering(self.hub)
    }

    fn launch_script(
        &self,
        request: RunRequest,
        script: &ScheduledScript,
    ) -> Result<Self::Run, String> {
        let hit = HeldHit::default();
        // A name of its own: a stop names this run, and not the next (#1584).
        let run = crate::approval::random_hex("script-")
            .map_err(|error| format!("no name for the script's run: {error}"))?;
        let pausable = Pausable::of(
            &self.config.scheduler.root,
            (&request.schedule_id, &run),
            &hit,
            request.keeps_running,
        );
        let (told, answer) = mpsc::channel();
        let turn = Turn {
            config: self.config,
            key: self.key,
            hub: self.hub,
            rooms: self.rooms,
            wait: self.wait,
            again: self.again,
            hit: hit.clone(),
            approved: script.clone(),
            request,
        };
        std::thread::Builder::new()
            .name(String::from("script"))
            .spawn_scoped(self.scope, move || {
                let _ = told.send(turn.take());
            })
            .map_err(|error| format!("no thread for the script: {error}"))?;
        Ok(ScriptRun::Script(Going {
            answer,
            hit,
            _pausable: pausable,
        }))
    }
}

/// A run: an approved script's, or the wrapped launcher's.
#[derive(Debug)]
pub enum ScriptRun<R> {
    /// An approved script's.
    Script(Going),
    /// Any other run.
    Other(R),
}

/// An approved script's run, until it's over.
#[derive(Debug)]
pub struct Going {
    /// What it came to, once it's over.
    answer: Receiver<Result<String, String>>,
    /// What a pause ends it by, or its owner.
    hit: HeldHit,
    /// Its place among the runs they end.
    _pausable: Pausable,
}

impl<R: Run> Run for ScriptRun<R> {
    fn poll(&mut self) -> Option<Result<String, String>> {
        match self {
            Self::Script(going) => {
                let outcome = match going.answer.try_recv() {
                    Ok(outcome) => outcome,
                    Err(TryRecvError::Empty) => return None,
                    Err(TryRecvError::Disconnected) => Err(String::from(UNHEARD)),
                };
                Some(if going.hit.stopped() {
                    Err(String::from(crate::chat_run::YOU_STOPPED))
                } else {
                    outcome
                })
            }
            Self::Other(run) => run.poll(),
        }
    }

    fn ending(&self) -> Option<Ending> {
        match self {
            Self::Script(going) if going.hit.stopped() => Some(Ending::OwnerStopped),
            Self::Script(going) => going.hit.paused().then_some(Ending::Paused),
            Self::Other(run) => run.ending(),
        }
    }

    fn cell_id(&self) -> Option<String> {
        match self {
            Self::Script(_) => None,
            Self::Other(run) => run.cell_id(),
        }
    }

    fn server(&self) -> Option<String> {
        match self {
            Self::Script(_) => None,
            Self::Other(run) => run.server(),
        }
    }

    fn begun(&self) {
        match self {
            Self::Script(_) => {}
            Self::Other(run) => run.begun(),
        }
    }

    fn apart(&self) -> bool {
        match self {
            Self::Script(_) => false,
            Self::Other(run) => run.apart(),
        }
    }

    fn answered(&self) -> bool {
        match self {
            Self::Script(_) => false,
            Self::Other(run) => run.answered(),
        }
    }
}

/// One run of one script, from its claim to its text.
struct Turn<'env> {
    config: &'env Config,
    key: &'env dyn OpensStores,
    hub: Option<&'env LocalHub>,
    rooms: Option<&'env dyn Alone>,
    /// How long it waits for the computer, [`WAIT`].
    wait: Duration,
    /// How long it waits before it asks again, [`AGAIN`].
    again: Duration,
    hit: HeldHit,
    /// What the owner approved, as the schedule was when it was claimed.
    approved: ScheduledScript,
    request: RunRequest,
}

/// How a script's run came out.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Came {
    end: ScriptEnd,
    ran_ms: u64,
    /// All it printed, counted.
    printed: u64,
    /// What it printed, as much as is posted.
    output: String,
    /// What it wrote of its failure, as much as is posted.
    error: String,
    /// Why it wasn't started, when it wasn't.
    why: &'static str,
}

impl Came {
    /// It wasn't started, or wasn't heard of again, as `why` says.
    const fn nowhere(end: ScriptEnd, why: &'static str) -> Self {
        Self {
            end,
            ran_ms: 0,
            printed: 0,
            output: String::new(),
            error: String::new(),
            why,
        }
    }
}

/// What's posted for an output the output gate withholds.
const WITHHELD: &str =
    "[withheld: it holds a secret or a private key, or couldn't be checked for one]";
/// The approved copy is missing, or isn't what the owner approved.
const NOT_THE_COPY: &str = "The copy you approved is missing or was changed, so nothing was run. Remove it in Schedules, and ask for the script again.";
/// The approved copy can't be read.
const UNREAD: &str = "Its approved copy couldn't be read, so nothing was run. `sudo hatchling-broker doctor` checks the install.";
/// The disk of the agent's computer is full.
const FULL: &str = "The disk of the agent's computer is full, so nothing was run.";
/// The agent's computer couldn't run it.
const NO_ROOM: &str = "The agent's computer couldn't start it, so nothing was run. `sudo hatchling-broker doctor` checks the install.";
/// Something else had the computer.
const TAKEN: &str = "Something else had the agent's computer for an hour, so nothing was run.";
/// The computer stopped.
const STOPPED: &str =
    "The agent's computer stopped before it was over. What it had done by then may be half done.";

/// What came of asking for the computer once.
enum Asked {
    /// It's over, however it ended, or it can't be started.
    Came(Came),
    /// Nothing: something else has the computer, or its owner ended it
    /// before it started.
    NotStarted,
    /// Its owner ended it while it ran.
    CutOff,
}

/// What there is to run, as the store has it now.
enum Copy {
    /// It, whole.
    Whole(Vec<u8>),
    /// Nothing: its schedule was removed, or stopped, since its claim.
    Gone,
    /// Nothing that may run, and why.
    Unfit(&'static str),
}

impl Turn<'_> {
    fn store(&self) -> SealedScheduleStore<'_> {
        SealedScheduleStore::new(&self.config.scheduler.root, self.key)
    }

    /// What there is to run now.
    fn copy(&self) -> Copy {
        let id = &self.request.schedule_id;
        match self.store().script_of(id) {
            Ok(KeptScript::None) => Copy::Gone,
            Ok(KeptScript::Whole(script, _)) if script.stopped() => Copy::Gone,
            Ok(KeptScript::Whole(script, bytes)) if script.sha256 == self.approved.sha256 => {
                Copy::Whole(bytes)
            }
            Ok(KeptScript::Whole(..) | KeptScript::Changed) => Copy::Unfit(NOT_THE_COPY),
            Err(error) => {
                tracing::error!(schedule = %id, %error, "an approved script can't be read");
                Copy::Unfit(UNREAD)
            }
        }
    }

    /// Runs the script, keeps how it went, and says what the owner is told:
    /// nothing, when it ended well, printed nothing and there's nothing else
    /// to say, or when its schedule is gone, or its owner stopped it.
    fn take(&self) -> Result<String, String> {
        let id = &self.request.schedule_id;
        let came = self.run()?;
        // What it came to is kept from here: a Stop after this is too late.
        self.hit.settle();
        let Some(came) = came.filter(|_| !self.hit.stopped()) else {
            tracing::info!(schedule = %id, "a script's run was stopped, or its schedule removed: nothing of it is told");
            return Ok(String::new());
        };
        let now = Timestamp::now();
        let ran = ScriptRan {
            at: now.as_second(),
            end: came.end,
            ran_ms: came.ran_ms,
            printed: came.printed,
        };
        self.log(ran, now);
        let found = self.file_now(came.end);
        let (next, tell) = self
            .store()
            .script_ran(id, ran, &found)
            .unwrap_or_else(|error| {
                tracing::error!(schedule = %id, %error, "how a script's run went couldn't be kept");
                (Next::GoesOn, true)
            });
        Ok(self.text(&came, if tell { &found } else { &Found::Nothing }, next))
    }

    /// Runs the script, once the computer is free: `None` when its schedule
    /// went first, or while it ran, or its owner stopped it. One that was over
    /// by itself just then is for [`Self::take`] to let go of. What there is to
    /// run is read before each try, and the store ends this run if the
    /// schedule goes after that.
    ///
    /// # Errors
    ///
    /// That the owner paused first ([`PAUSED_BEFORE_START`]), or cut it off
    /// ([`PAUSED`]). One that was over by then is told as it ended.
    fn run(&self) -> Result<Option<Came>, String> {
        let from = Instant::now();
        loop {
            if self.hit.stopped() {
                return Ok(None);
            }
            if self.hit.over() {
                return Err(String::from(PAUSED_BEFORE_START));
            }
            // Asked last, so an owner who ended it isn't told that it waited.
            let Some(left) = self.wait.checked_sub(from.elapsed()) else {
                return Ok(Some(Came::nowhere(ScriptEnd::Busy, TAKEN)));
            };
            let bytes = match self.copy() {
                Copy::Whole(bytes) => bytes,
                Copy::Gone => return Ok(None),
                Copy::Unfit(why) => return Ok(Some(Came::nowhere(ScriptEnd::NotStarted, why))),
            };
            let Some(rooms) = self.rooms else {
                return Ok(Some(Came::nowhere(ScriptEnd::NotStarted, NO_ROOM)));
            };
            if !answering(self.hub) {
                match self.once(rooms, &bytes) {
                    Asked::Came(came) => return Ok(Some(came)),
                    Asked::CutOff if self.hit.stopped() => return Ok(None),
                    Asked::CutOff => return Err(String::from(PAUSED)),
                    Asked::NotStarted => {}
                }
            }
            self.rest(self.again.min(left));
        }
    }

    /// Waits for `time` before the computer is asked for again, or until its
    /// owner ends it.
    fn rest(&self, time: Duration) {
        let from = Instant::now();
        while let Some(left) = time.checked_sub(from.elapsed()) {
            if self.hit.over() {
                return;
            }
            std::thread::sleep(LOOK.min(left));
        }
    }

    /// Asks for the computer once.
    fn once(&self, rooms: &dyn Alone, bytes: &[u8]) -> Asked {
        let unnamed = Came::nowhere(ScriptEnd::NotStarted, NO_ROOM);
        // A name of its own: one that was asked for is never asked for again.
        let Some(job) = crate::approval::random_hex("script-")
            .ok()
            .and_then(|name| name.get(..JOB_NAME)?.parse::<JobId>().ok())
        else {
            tracing::error!("no name for a script's job");
            return Asked::Came(unnamed);
        };
        let (caller, watched) = match UnixStream::pair() {
            Ok(pair) => pair,
            Err(error) => {
                tracing::error!(%error, "no connection for a script's job");
                return Asked::Came(unnamed);
            }
        };
        let (running, over) = mpsc::channel();
        let answer = std::thread::scope(|scope| {
            let (job, caller) = (&job, &caller);
            scope.spawn(move || self.watch(rooms, job, caller, &over));
            let answer = rooms.run(job, bytes, &watched);
            drop(running);
            answer
        });
        // Looked at before its output is fetched: a pause that comes later
        // had no part in how it ended.
        let ended = self.hit.over();
        match answer {
            Ok(answer) => self.heard(rooms, &job, &answer.job.state, ended),
            Err(reason) if reason == IN_USE => Asked::NotStarted,
            Err(_) if ended => self.cut_off(rooms, &job),
            Err(reason) => {
                tracing::error!(schedule = %self.request.schedule_id, %reason, "an approved script wasn't started");
                let why = if reason == NO_COPY_FULL {
                    FULL
                } else {
                    NO_ROOM
                };
                Asked::Came(Came::nowhere(ScriptEnd::NotStarted, why))
            }
        }
    }

    /// What became of `job`, whose caller hung up on it as its owner ended
    /// it: it never started only if the computer knows of no such job. One
    /// that started all the same as its caller went is stopped by the asking,
    /// and one that was over by itself is told as it ended.
    fn cut_off(&self, rooms: &dyn Alone, job: &JobId) -> Asked {
        match rooms.stop(job) {
            Ok(answer) => self.heard(rooms, job, &answer.job.state, true),
            Err(reason) if reason == NO_JOB => Asked::NotStarted,
            Err(_) => Asked::CutOff,
        }
    }

    /// What came of `job`, which the computer says is `state`, when its owner
    /// had `ended` it or not. They cut it off only if it was stopped for
    /// that, or went with its computer: one that died by its own signal, or
    /// exited before it could be stopped, ended by itself.
    fn heard(&self, rooms: &dyn Alone, job: &JobId, state: &RoomJobState, ended: bool) -> Asked {
        let stopped = matches!(
            state,
            RoomJobState::Ended {
                how: Ended::Signaled(_),
                stopped: Some(RoomJobStopped::Asked),
                ..
            }
        );
        let came = self.came(rooms, job, state);
        if ended && (stopped || came.end == ScriptEnd::Lost) {
            Asked::CutOff
        } else {
            Asked::Came(came)
        }
    }

    /// Ends `job` if its owner pauses, or removes its schedule, before it's
    /// `over`, which is when that channel's other end goes: hangs up on it,
    /// so it isn't started any more, and stops it if it was.
    fn watch(&self, rooms: &dyn Alone, job: &JobId, caller: &UnixStream, over: &Receiver<()>) {
        // At once first: it may have gone since the run last looked.
        let mut next = Duration::ZERO;
        loop {
            match over.recv_timeout(next) {
                Err(RecvTimeoutError::Timeout) => next = LOOK,
                Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            }
            if self.hit.over() {
                if let Err(error) = rooms.stop(job) {
                    tracing::debug!(%error, "a paused script had no job to stop");
                }
                let _ = caller.shutdown(Shutdown::Both);
                return;
            }
        }
    }

    /// How `job` came out, whose end is `state`, with what it wrote.
    fn came(&self, rooms: &dyn Alone, job: &JobId, state: &RoomJobState) -> Came {
        let &RoomJobState::Ended {
            how,
            stopped,
            ran_ms,
            ref stdout,
            ref stderr,
        } = state
        else {
            if matches!(state, RoomJobState::Running { .. }) {
                // Past every limit it has: it's stopped, and told as lost.
                let _ = rooms.stop(job);
            }
            tracing::warn!(schedule = %self.request.schedule_id, "a script's computer ended before it did");
            return Came::nowhere(ScriptEnd::Lost, STOPPED);
        };
        let end = match (stopped, how) {
            (Some(RoomJobStopped::Limit), _) => ScriptEnd::OutOfTime,
            (_, Ended::Exited(0)) => ScriptEnd::Done,
            (_, Ended::Exited(code)) => ScriptEnd::Exited { code },
            (_, Ended::Signaled(signal)) => ScriptEnd::Signaled { signal },
        };
        let (most, error) = if end == ScriptEnd::Done {
            (POSTED, String::new())
        } else {
            // Its end alone: that says what went wrong.
            let most = (0, POSTED_ERROR);
            let said = self.printed(rooms, job, (Stream::Stderr, stderr), most);
            (POSTED - POSTED_ERROR, said)
        };
        Came {
            end,
            ran_ms,
            printed: stdout.total(),
            output: self.printed(
                rooms,
                job,
                (Stream::Stdout, stdout),
                (most - POSTED_END, POSTED_END),
            ),
            error,
            why: "",
        }
    }

    /// What `job` wrote to `stream`, `kept`, as much as is posted: when it's
    /// more than `most` of its start and of its end together, those, in whole
    /// lines where it can be, with how much is between. Nothing of one the
    /// output gate withholds.
    fn printed(
        &self,
        rooms: &dyn Alone,
        job: &JobId,
        (stream, kept): (Stream, &Captured),
        most: (usize, usize),
    ) -> String {
        let head = had(rooms, job, stream, End::Head, kept.total());
        let tail = had(rooms, job, stream, End::Tail, u64::from(kept.tail));
        let all = [head.as_slice(), &tail].concat();
        let length = |bytes: &[u8]| u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let whole = length(&all) == kept.total();
        if whole && all.len() <= most.0 + most.1 {
            return plain_text(&all);
        }
        // As it would be shown.
        let text = plain_text(&all);
        let withholds = crate::output_gate::withholds(self.config, self.key, &text);
        if withholds != Ok(false) {
            tracing::warn!(error = ?withholds.err(), "what a script wrote is withheld");
            return String::from(WITHHELD);
        }
        let rest = match kept.dropped {
            0 if whole => all,
            // A piece couldn't be had, so where the rest of it ends isn't known.
            0 => Vec::new(),
            _ => tail,
        };
        let first = whole_lines(&head, 0..crate::room_ops::start(&head, most.0).len());
        let first = first.strip_suffix(b"\r").unwrap_or(first);
        let last = rest.len() - crate::room_ops::finish(&rest, most.1).len();
        let last = whole_lines(&rest, last..rest.len());
        let left_out = kept
            .total()
            .saturating_sub(length(first).saturating_add(length(last)));
        let between = format!("[{left_out} bytes left out]");
        let last = plain_text(last).trim_start_matches('\n').to_owned();
        let mut said = vec![plain_text(first), between, last];
        said.retain(|part| !part.is_empty());
        said.join("\n")
    }

    /// What has become of the file the script was taken from, after a run
    /// that ended as `end`.
    fn file_now(&self, end: ScriptEnd) -> Found {
        if matches!(end, ScriptEnd::NotStarted | ScriptEnd::Busy) {
            return Found::Nothing;
        }
        let Some(rooms) = self.rooms else {
            return Found::Nothing;
        };
        match rooms.take(&self.approved.path).map(|now| sha256_hex(&now)) {
            Ok(now) if now == self.approved.sha256 => Found::Same,
            Ok(now) => Found::Now(FileNow::Other(now)),
            Err(error) => {
                tracing::info!(schedule = %self.request.schedule_id, %error, "the file a script was taken from can't be read");
                Found::Now(FileNow::Gone)
            }
        }
    }

    /// What the owner is told of that file, `found` so: nothing, when
    /// there's nothing to say.
    fn file_words(&self, found: &Found) -> Option<String> {
        let path = &self.approved.path;
        match found {
            Found::Nothing | Found::Same => None,
            Found::Now(FileNow::Other(_)) => Some(format!(
                "The file {path} is different now from the copy you approved. The approved copy ran. To run the new one, ask the agent to put it on the schedule: your yes to that replaces this one."
            )),
            Found::Now(FileNow::Gone) => Some(format!(
                "The file {path} is gone, or can't be read. The copy you approved ran."
            )),
        }
    }

    /// Tells the log and Activity how it went, and nothing it printed.
    fn log(&self, ran: ScriptRan, now: Timestamp) {
        let id = &self.request.schedule_id;
        tracing::info!(schedule = %id, end = ?ran.end, ran_ms = ran.ran_ms, printed = ran.printed, "an approved script's run is over");
        crate::subagent_ops::record(
            crate::run_trail::activity_log(self.config).as_deref(),
            &ActivityEvent {
                event_id: format!("{id}:script:{}", now.as_millisecond()),
                ts: now.to_string(),
                run_id: id.clone(),
                kind: SubagentEvent::ScriptRan {
                    schedule_id: id.clone(),
                    sha256: self.approved.sha256.clone(),
                    ran,
                },
            },
            "an approved script's run",
        );
    }

    /// What the owner is told of a run that came out as `came`, whose file
    /// was `found` so, with what comes `next`: nothing, when there's nothing
    /// to say.
    fn text(&self, came: &Came, found: &Found, next: Next) -> String {
        let file = self.file_words(found);
        if came.end == ScriptEnd::Done && came.printed == 0 && file.is_none() {
            return String::new();
        }
        let name = called(&self.approved.name);
        let mut said = match came.end {
            ScriptEnd::Done if came.printed == 0 => {
                format!("Your script “{name}” ran and printed nothing.")
            }
            ScriptEnd::Done => format!("Your script “{name}” ran. This is what it printed:"),
            ScriptEnd::Exited { code } => {
                format!("Your script “{name}” failed: it ended with exit code {code}.")
            }
            ScriptEnd::Signaled { signal } => {
                format!("Your script “{name}” failed: it was ended by signal {signal}.")
            }
            ScriptEnd::OutOfTime => format!(
                "Your script “{name}” failed: it was still running after {} seconds, and was stopped.",
                self.approved.limit_secs
            ),
            ScriptEnd::Lost => format!("Your script “{name}” failed. {}", came.why),
            ScriptEnd::NotStarted | ScriptEnd::Busy => {
                format!("Your script “{name}” didn't run. {}", came.why)
            }
        };
        if !came.output.is_empty() {
            if came.end != ScriptEnd::Done {
                said.push_str(" It printed:");
            }
            said.push_str(&fenced(&came.output));
        }
        if !came.error.is_empty() {
            said.push_str("\n\nThe error it gave:");
            said.push_str(&fenced(&came.error));
        }
        if self.request.missed {
            let ran = !matches!(came.end, ScriptEnd::NotStarted | ScriptEnd::Busy);
            said.push_str("\n\n");
            said.push_str(&self.late(ran));
        }
        if let Some(file) = file {
            said.push_str("\n\n");
            said.push_str(&file);
        }
        match next {
            Next::Stopped => {
                let _ = write!(
                    said,
                    "\n\nThat's {SCRIPT_FAILURES} failures in a row, so it's stopped. “Run again” in Schedules starts it."
                );
            }
            Next::Over if came.end != ScriptEnd::Done => {
                let _ = write!(said, "\n\n{RAN_ONCE}");
            }
            Next::Over | Next::GoesOn | Next::Removed => {}
        }
        said
    }

    /// When a missed run was due, on the clock of this machine's zone, and
    /// that it `ran` late, if it did.
    fn late(&self, ran: bool) -> String {
        let due = hatchling_scheduler::system_zone()
            .and_then(|zone| hatchling_scheduler::local_time(self.request.due.as_second(), &zone));
        match (due, ran) {
            (Some(due), true) => format!("It ran late: it was due at {due}."),
            (None, true) => String::from("It ran late."),
            (Some(due), false) => format!("It was due at {due}."),
            (None, false) => String::from("It was due earlier."),
        }
    }
}

/// The first line of `name`, short enough for a sentence.
fn called(name: &str) -> String {
    const MOST: usize = 80;
    let line = name.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= MOST {
        return line.to_owned();
    }
    let cut: String = line.chars().take(MOST).collect();
    format!("{}…", cut.trim_end())
}

/// A kept piece of what `job` wrote to `stream`, of which there are `total`
/// bytes. One that can't be had is as nothing written.
fn had(rooms: &dyn Alone, job: &JobId, stream: Stream, end: End, total: u64) -> Vec<u8> {
    if total == 0 {
        return Vec::new();
    }
    rooms.output(job, stream, end).unwrap_or_else(|error| {
        tracing::warn!(%error, "what a script wrote couldn't be had");
        Vec::new()
    })
}

/// `bytes` as text the owner sees as it is: what's no text, isn't drawn or
/// turns the reading direction is the replacement character. Without the
/// ends of lines after it.
fn plain_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .chars()
        .map(|c| {
            let kept = matches!(c, '\n' | '\t');
            if !kept && (c.is_control() || hatchling_memory::recall_index::hidden(c)) {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// `text` as a block of plain text, after what's said of it: its fence is
/// longer than any in it, so nothing in it closes the block.
fn fenced(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.saturating_add(1).max(3));
    format!("\n\n{fence}text\n{text}\n{fence}")
}

#[cfg(test)]
#[path = "script_run_tests.rs"]
mod tests;
