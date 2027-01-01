//! The dispatcher: fires due schedules, delivers what their runs
//! produce, and parks what cannot be delivered.
//!
//! It is a plain state machine driven by [`Dispatcher::tick`], with the
//! clock, the store, the run launcher, and the delivery path all passed
//! in. The broker ticks it with the real ones; tests tick it with fakes
//! and a fake clock.
//!
//! Between ticks, [`Dispatcher::poll`] sees a run end, and
//! [`Dispatcher::gather`] does at once what the tick would with it: stores
//! and delivers its result, and starts the hooks on its finishing. So a
//! restart before the next tick loses none of it (#1281).
//!
//! One tick:
//!
//! 1. **Finished runs are stored, then delivered** (WO-025). Each run
//!    that has finished since the last look has its result stored in its
//!    schedule's record first; one the store can't take yet stays in
//!    memory and is tried again. Then every stored result is delivered
//!    from the store to its schedule's channel, if the creator still
//!    holds `channel-send` on it. A failed delivery is logged and retried
//!    once. If the retry fails too, the output is parked for the user. A
//!    result is resolved only once it is delivered or kept: one that can
//!    be neither stays stored, for a later tick, and holds its schedule's
//!    next fire. Nothing is dropped. Delivery is at least once: a result
//!    delivered whose resolution then fails is delivered again. While the
//!    owner has Hatchling paused, an answer stays stored, and goes out once
//!    they resume (#1267).
//! 2. **Due schedules fire.** For each schedule whose `next_due` has
//!    come:
//!    - **Claimed before it starts.** The fire is claimed in the same
//!      store write that moves the cadence on (or marks a one-shot
//!      exhausted), and its run is launched only once that write is
//!      committed. A claim that fails launches nothing; one read from a
//!      record that has changed since is refused.
//!    - **A failed claim may have landed.** A store write can fail after
//!      its new state is visible (the rename went through; the sync after
//!      it didn't), so a failed claim is remembered as uncertain, and no
//!      schedule fires while one is. The next tick, before anything fires,
//!      writes it again: if it landed, that write makes it durable, and its
//!      run is launched, once; if it didn't, it is forgotten, and the fire
//!      is claimed afresh; if the write fails too, it stays uncertain, and
//!      nothing is launched.
//!    - **Overlap: skip.** If its previous run is still claimed or
//!      active, this fire is skipped. At most one run per schedule exists
//!      at any time, so a run slower than its interval cannot stack.
//!    - **Missed fires: once, flagged.** If the fire is more than
//!      [`MISSED_GRACE_SECS`] late (the broker was down), it fires once,
//!      with `missed: true` in the run request, and not once per missed
//!      occurrence. The flag is the broker's, not the agent's.
//!    - **Grants re-checked.** The run gets the schedule's grants that
//!      the creator still holds. A grant revoked since creation is not
//!      the run's to use.
//!
//!    Either way, the schedule then moves to its next fire after `now`,
//!    resuming its cadence. A one-shot is removed once its fire is
//!    resolved. A follow-up is a one-shot like any other, so a chain runs
//!    one link at a time.
//!
//!    - **Nothing starts on a model that can't be called.** While its
//!      provider refuses the key, or takes no more calls for now
//!      ([`Services::model`], #1444), a fire due
//!      waits as it does for memory: unclaimed, and still due. One the
//!      owner asked for again starts, as does a feed's, which calls no
//!      model. Now and then the broker lets one through, to find out
//!      whether a refused key is taken again.
//!    - **A run refused before it did anything is put back**
//!      ([`Ending::KeyRefused`], [`Ending::CallsUsedUp`]): due again, and
//!      not a fire that failed. One that had done something by then failed,
//!      so that isn't done twice.
//!    - **One that's turned away on its last try too** failed, and each
//!      later fire of the same schedule or hook is a last try from the
//!      start, until a run of it gets an answer from its model: its own
//!      request may be too large, and the rest would wait for it at every
//!      fire. Its owner is told of it once a day at most, and only one
//!      they're told of, or that couldn't be told, is kept, in the place of
//!      the one kept before.
//!    - **A stopped run holds what fired it.** A run stopped for trying to
//!      send a secret Hatchling keeps ([`Ending::Stopped`]) has its result
//!      kept for the owner, and its fire stays, held
//!      ([`OccurrenceState::Stopped`]): its schedule, a follow-up's
//!      one-shot too, doesn't fire again until the owner resolves or
//!      retries it, as for a fire of unknown outcome. Each fire is another
//!      run of tries at a secret, with nobody asked.
//!    - **A run its owner stopped is let go of** ([`Ending::OwnerStopped`],
//!      #1584). Nothing of it is delivered, told or kept, nothing waits on
//!      its finishing, and it isn't tried again: they know, as it was their
//!      doing. Its schedule fires at its next time, and a one-shot is done.
//!      A run whose schedule was removed ends the same way.
//! 3. **Events fire hooks.** An event is a [`HookSource`] the
//!    broker asserts:
//!    - **From outside the dispatcher,** only a channel message that
//!      arrived through an authenticated ingress, on a channel in
//!      [`Services::authenticated`]. Any other event is refused before
//!      a run spawns: it is not one the broker can vouch for.
//!    - **From the dispatcher itself:** a schedule's run finished
//!      (step 1). Nothing else can assert that, and a run's output is
//!      never parsed for events.
//!
//!    Each hook on the event fires through the same path as a schedule:
//!    at most one run per hook (a fire while it runs is skipped), and
//!    the hook's grants the creator still holds. A hook whose run was
//!    stopped for a secret is held, and fires on no event until the owner
//!    resolves it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hatchling_core::{FeedSpec, HookSource, ScheduleGrant, ScheduleSpec};
use jiff::Timestamp;

use crate::hook::Hook;
use crate::model_hold::{Attempt, Heard, ModelHold, PutBack};
use crate::schedule::{
    AskedIn, Occurrence, OccurrenceState, Outcome, Schedule, ScheduledScript, Timing,
    effective_grants,
};
use crate::short_memory::{Short, Waited};

/// How late a fire may be and still count as on time, in seconds. The
/// broker ticks well inside this, so only a broker that was down (or
/// stalled) produces a missed fire.
pub const MISSED_GRACE_SECS: i64 = 60;

/// Why a claim settled while paused never ran (WO-070).
pub const PAUSED_BEFORE_START: &str = "Hatchling was paused before this run started.";

/// Why a run didn't start whose record lost the script it was (WO-079): an
/// older Hatchling wrote the record, and dropped what it didn't know.
pub const LOST_SCRIPT: &str = "It ran a script, and an older Hatchling lost which. So it's off your schedule: to have it run again, ask the agent to put the script on the schedule.";

/// Why an answer with no place to wait was parked while paused.
const PAUSED_BEFORE_DELIVERY: &str = "Hatchling was paused before it was delivered";

/// What a chat run is given of its chat (WO-082), and so what it may be given
/// of anything else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Past {
    /// Only what a run that shares may be given. Whether it does is read as
    /// it's launched. So it is for every run that isn't a chat's.
    #[default]
    Shared,
    /// The same, of what a side chat asked for before it was noted whether that
    /// was kept separate (#1494): it may have been, so what it asks for in its
    /// turn is noted as a separate chat's.
    Unknown,
    /// What was said in it while it was kept separate too: whatever its chat
    /// shares by the time it's launched, it reaches nothing outside it.
    Apart,
}

impl Past {
    /// What a run is given of the chat it was `asked_in`, a side chat's, or the
    /// main one's when none.
    fn of(asked_in: Option<&AskedIn>) -> Self {
        asked_in.map_or(Self::Shared, |asked| match asked.apart {
            Some(true) => Self::Apart,
            // No list says it any more of one that comes back separate.
            Some(false) | None if asked.comes_back_separate() => Self::Apart,
            Some(false) => Self::Shared,
            None => Self::Unknown,
        })
    }
}

/// Whose words a run's task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskBy {
    /// The owner's: they wrote it, or approved it as it is.
    Owner,
    /// Another's, or not known whose: it may be a run's. So is one they
    /// approved that a run proposed after it had read from outside.
    Another,
}

impl TaskBy {
    /// Whose the task of a fire of `schedule` is, if it's one of a schedule.
    fn of(schedule: Option<&Schedule>) -> Self {
        if schedule.is_some_and(|schedule| schedule.task_shown && !schedule.from_outside) {
            Self::Owner
        } else {
            Self::Another
        }
    }
}

/// One scheduled or hook run, as the launcher is asked to start it.
/// Every field is the broker's: none comes from a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    /// The schedule or hook it is for.
    pub schedule_id: String,
    /// The task text.
    pub task: String,
    /// The grants the run may use: the schedule's or hook's, minus any
    /// revoked.
    pub grants: Vec<ScheduleGrant>,
    /// When this fire was due.
    pub due: Timestamp,
    /// Whether the fire is late because the broker missed it.
    pub missed: bool,
    /// Where the run's output goes.
    pub channel: String,
    /// The run's depth in its follow-up chain: 0 unless it is a
    /// follow-up.
    pub depth: u32,
    /// For a hook run, the event that fired it.
    pub event: Option<HookSource>,
    /// For a space task's run, the space it is a task of: its
    /// session may use that space and no other.
    pub space: Option<String>,
    /// For a feed's run, what its digest gathers: the broker
    /// generates it, read-only, instead of starting a cell.
    pub feed: Option<FeedSpec>,
    /// Whether it answers the user's message on the local channel: its
    /// agent then speaks with the chat prompt, not the worker's.
    pub chat: bool,
    /// For a chat run, the side chat whose message it answers (WO-078):
    /// none for the main chat's. For a schedule's, the one that was asked in,
    /// where it's answered (#1494).
    pub side: Option<String>,
    /// Whose words `task` is.
    pub by: TaskBy,
    /// Whether it's a fire of a schedule the owner marked to keep running
    /// while they're away (WO-070): Hatchling's pausing for their being
    /// away spares it, and their own pause doesn't.
    pub keeps_running: bool,
    /// For a chat run, the conversation's last exchanges, oldest first
    /// (WO-026): only the broker's record of what the owner said and was
    /// shown. Empty for every other run.
    pub history: Vec<hatchling_core::conversation::ChatExchange>,
    /// For a chat run, what the owner said earlier, in exchanges past the
    /// history's bounds, oldest first (WO-026): the broker's record too.
    /// Empty for every other run.
    pub earlier: Vec<String>,
    /// For a chat run, the broker's records of the runs it continues,
    /// oldest first (WO-053): what they did outside themselves, never a
    /// run's own account. Empty for every other run, and for a chat run
    /// that follows one that answered.
    pub records: Vec<hatchling_core::run_record::RunRecord>,
    /// For a chat run, what schedules said in its chat, oldest first
    /// (#1506): what other runs wrote, never the owner's words. Empty for
    /// every other run.
    pub schedules_said: Vec<hatchling_core::schedule_said::ScheduleSaid>,
    /// For a chat run, which of its chat's past that is (WO-082). For a
    /// schedule's, when it was asked: one asked in a chat kept separate is of
    /// that time, whatever the chat shares since.
    pub past: Past,
}

/// A result that could not be delivered, kept for the user.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Parked {
    /// The schedule it came from.
    pub schedule_id: String,
    /// The channel it was for.
    pub channel: String,
    /// The run's output, or what went wrong.
    pub text: String,
    /// When the fire was due, in Unix seconds.
    pub due: i64,
    /// Why it was parked.
    pub reason: String,
}

impl Parked {
    /// Whether it's kept in `earlier`'s place: both are runs of the same
    /// schedule or hook, turned away on their last try (#1444). One that's too
    /// large fails so at each fire, and would fill the place there is for
    /// what's kept.
    #[must_use]
    pub fn replaces(&self, earlier: &Self) -> bool {
        let turned_away = |one: &Self| one.reason == RUN_FAILED && tried(&one.text).is_some();
        self.schedule_id == earlier.schedule_id && turned_away(self) && turned_away(earlier)
    }
}

/// What a claim on a due fire came to (WO-025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// Committed: the fire is claimed and the cadence moved on, in one
    /// write. Only now may its run be launched.
    Claimed,
    /// Not due as the store has it: moved on, cancelled, or edited since
    /// it was read. Nothing was written.
    NotDue,
    /// Its last fire's result still waits to be delivered or kept for the
    /// user: no new fire is claimed until it is, and nothing is dropped
    /// to make room.
    Full,
}

/// Where schedules live. Broker-private: only the broker implements it.
///
/// Every change reads the schedule's latest record under the store's own
/// serialization: a change never writes back a copy the dispatcher read
/// earlier, which could undo an edit or a cancel made in between.
pub trait Store {
    /// A backend failure.
    type Error: std::fmt::Display;

    /// Every stored schedule.
    ///
    /// # Errors
    ///
    /// Returns the backend's error, a schedule the index names whose
    /// record is missing among them.
    fn load(&self) -> Result<Vec<Schedule>, Self::Error>;

    /// Claims the fire of `id` due at `due`, when its record is still at
    /// `revision` with that fire due and no fire unresolved: records it
    /// claimed (with `missed`), and moves the cadence to `next_due`, or
    /// marks a one-shot exhausted when there is none, in one write.
    ///
    /// # Errors
    ///
    /// Returns the backend's error: then nothing is claimed, and nothing
    /// may be launched.
    fn claim_due(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        next_due: Option<i64>,
        missed: bool,
    ) -> Result<Claim, Self::Error>;

    /// Moves the cadence of `id` past the fire due at `due` without
    /// claiming it (its previous fire is still running), when its record
    /// is still at `revision`. Returns whether it moved.
    ///
    /// # Errors
    ///
    /// Returns the backend's error.
    fn skip_due(
        &self,
        id: &str,
        revision: u64,
        due: i64,
        next_due: Option<i64>,
    ) -> Result<bool, Self::Error>;

    /// Moves the claimed fire of `id` due at `due` to `state`. Returns
    /// whether that fire is still the schedule's (a cancel wins).
    ///
    /// # Errors
    ///
    /// Returns the backend's error.
    fn record(&self, id: &str, due: i64, state: OccurrenceState) -> Result<bool, Self::Error>;

    /// Resolves the claimed fire of `id` due at `due`: delivered, or,
    /// with `parked`, kept for the user first, as [`Self::park`] keeps it. An
    /// exhausted one-shot goes with its fire. Returns whether that fire was
    /// still the schedule's. Tried again after it failed, it keeps `parked`
    /// once.
    ///
    /// # Errors
    ///
    /// Returns the backend's error, among them a full place for parked
    /// results: then the fire stays as it was, and its result with it.
    fn resolve(&self, id: &str, due: i64, parked: Option<&Parked>) -> Result<bool, Self::Error>;

    /// Takes back the claim on the fire of `id` due at `due`, claimed or
    /// running: its schedule, a one-shot too, is due as it was, as if it had
    /// never fired (#1444), and marked `retried` if the owner had retried
    /// that fire. Returns whether it was still the schedule's, and not held
    /// for the owner.
    ///
    /// # Errors
    ///
    /// Returns the backend's error: then the fire stays as it was.
    fn put_back(&self, id: &str, due: i64, retried: bool) -> Result<bool, Self::Error>;

    /// Marks every fire left claimed or running as of unknown outcome
    /// ([`OccurrenceState::Unknown`]): what a broker does once, as it
    /// starts, before its first tick, when no run of its own is in flight.
    /// Those it couldn't mark are tried again by name, as `of`: then the
    /// rest may be the broker's own, and stay as they are. One not marked
    /// yet doesn't fire, as its last fire isn't over.
    ///
    /// # Errors
    ///
    /// Returns the backend's error when it can't say what was in flight.
    fn hold_in_flight(&self, of: Option<&[String]>) -> Result<InFlight, Self::Error>;

    /// Holds the hook `id` for the owner, as [`Hook::held`] says: a run it
    /// fired was stopped for a secret. Returns whether it exists.
    ///
    /// # Errors
    ///
    /// Returns the backend's error: then it isn't held yet.
    fn hold_hook(&self, id: &str) -> Result<bool, Self::Error>;

    /// Removes a schedule. Returns whether it existed.
    ///
    /// # Errors
    ///
    /// Returns the backend's error.
    fn remove(&self, id: &str) -> Result<bool, Self::Error>;

    /// Every stored hook.
    ///
    /// # Errors
    ///
    /// Returns the backend's error.
    fn hooks(&self) -> Result<Vec<Hook>, Self::Error>;

    /// Keeps an undeliverable hook result for the user. The same one (its
    /// schedule, fire and text) kept already isn't kept again: a store whose
    /// later write failed is asked again. What it takes the place of
    /// ([`Parked::replaces`]) goes as it's kept, in the same write, and is no
    /// reason for the place to be full.
    ///
    /// # Errors
    ///
    /// Returns the backend's error, among them a full place for parked
    /// results: nothing kept is dropped to make room.
    fn park(&self, parked: &Parked) -> Result<(), Self::Error>;
}

/// A running scheduled run.
pub trait Run {
    /// `None` while it runs; its output, or why it failed, once done.
    fn poll(&mut self) -> Option<Result<String, String>>;

    /// How it ended, once [`poll`](Self::poll) has said it failed:
    /// what a person can be told. Also once it has given the answer of
    /// a run whose steps ran out as it answered, with that run's
    /// status. `None` when nothing more is known.
    fn ending(&self) -> Option<Ending> {
        None
    }

    /// The run's cell, by its id, when it runs in one: what its answer is
    /// delivered as coming from, and the activity record names.
    fn cell_id(&self) -> Option<String> {
        None
    }

    /// The chat has noted it as its run in flight, and all it was given: it
    /// needn't wait for that any longer. By now, what the owner changes in
    /// that chat finds it. What changed since it started didn't, so it looks
    /// again at what it started with first (WO-082).
    fn begun(&self) {}

    /// The model server it calls, as a `host:port`: what it was told went
    /// there (#806). `None` when it isn't known.
    fn server(&self) -> Option<String> {
        None
    }

    /// Whether it's the run of a chat kept separate, which reaches nothing
    /// outside it (WO-082): what's said in it stays there.
    fn apart(&self) -> bool {
        false
    }

    /// Whether its model answered one of its calls, whatever became of it
    /// after: a run that gives an answer needn't say. Until one of its runs
    /// got one, a schedule that was turned away on its last try has no other
    /// kind (#1444).
    fn answered(&self) -> bool {
        false
    }
}

/// How a failed run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ending {
    /// Its agent exited with this status.
    Exited(i32),
    /// It ran past its time and was stopped.
    TimedOut,
    /// The computer stopped it: there wasn't the memory for it (#1335).
    OutOfMemory,
    /// Hatchling ended it: it tried to send a secret Hatchling keeps, to
    /// this.
    Stopped(SentTo),
    /// Its owner stopped it, from the app (WO-051).
    OwnerStopped,
    /// The owner paused Hatchling while it ran, or before a claim that
    /// may have landed was settled (WO-070).
    Paused,
    /// Its model's provider refused Hatchling's key, as the broker saw it
    /// (#1444).
    KeyRefused {
        /// Whether it had done something by then: then it isn't put back,
        /// as it would do it again.
        acted: bool,
    },
    /// Its model's calls were used up before one was answered, and before it
    /// did anything, as the broker saw it (#1444): it's put back, unless this
    /// was its last try ([`Launcher::launch_last`]).
    CallsUsedUp {
        /// Until when, in Unix seconds, as the provider said.
        until: i64,
    },
}

/// Where a run's secret was caught going: all the person is told of it,
/// never which secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SentTo {
    /// A site: a page's address.
    Website,
    /// The search provider.
    Search,
    /// A web page, typed in.
    Page,
    /// A coding harness, in its brief.
    Harness,
    /// Back from a coding harness: not sent to anyone yet, but the run put
    /// it together, and would have read it.
    HarnessReturn,
}

/// Starts scheduled runs: the bounded agent runs the broker spawns.
pub trait Launcher {
    /// The run handle.
    type Run: Run;

    /// Starts one run.
    ///
    /// # Errors
    ///
    /// Returns why it could not start.
    fn launch(&self, request: RunRequest) -> Result<Self::Run, String>;

    /// Starts one run for the last time in a row: its model's calls were used
    /// up each time before (#1444).
    ///
    /// Turned away once more, it's to hold nothing else, and its
    /// [`Ending::CallsUsedUp`] is taken as a run that failed.
    ///
    /// # Errors
    ///
    /// Returns why it could not start.
    fn launch_last(&self, request: RunRequest) -> Result<Self::Run, String> {
        self.launch(request)
    }

    /// Whether a script could start now (WO-079). One that's due while it
    /// couldn't waits, not claimed, and is looked at again on the next tick.
    fn script_may_start(&self) -> bool {
        true
    }

    /// Starts one run of `script`, which its owner approved, in place of an
    /// agent's run of the request's task. A launcher that knows no scripts
    /// refuses: a script's name is never given to an agent as a task.
    ///
    /// # Errors
    ///
    /// Returns why it could not start.
    fn launch_script(
        &self,
        request: RunRequest,
        script: &ScheduledScript,
    ) -> Result<Self::Run, String> {
        let _ = (request, script);
        Err(String::from("this launcher runs no scripts"))
    }
}

/// Delivers a run's output to a channel.
pub trait Delivery {
    /// Delivers `text` on `channel`.
    ///
    /// # Errors
    ///
    /// Returns why it could not.
    fn deliver(&self, channel: &str, text: &str) -> Result<(), String>;

    /// Whether the owner has Hatchling paused now, so no run's answer may go
    /// out: they may have paused since the tick began.
    fn paused(&self) -> bool {
        false
    }

    /// Delivers `text` on `channel`, as [`deliver`](Self::deliver) does,
    /// and says whether the person was shown `text` itself: `false` when
    /// something else reached them in its place (an output gate's
    /// notice), or when the delivery path can't tell. A chat keeps an
    /// exchange as context only on `true` (WO-026).
    ///
    /// # Errors
    ///
    /// As [`deliver`](Self::deliver).
    fn deliver_verbatim(&self, channel: &str, text: &str) -> Result<bool, String> {
        self.deliver(channel, text).map(|()| false)
    }

    /// Delivers a run's answer `text` on `channel`, as
    /// [`deliver_verbatim`](Self::deliver_verbatim) does, saying it came
    /// from the run in cell `run`, when it ran in one, and whether that
    /// run ran out of steps as it answered.
    ///
    /// # Errors
    ///
    /// As [`deliver`](Self::deliver).
    fn deliver_answer(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        out_of_steps: bool,
    ) -> Result<bool, String> {
        let _ = (run, out_of_steps);
        self.deliver_verbatim(channel, text)
    }

    /// Delivers a scheduled run's answer as
    /// [`deliver_answer`](Self::deliver_answer) does, where it was asked for:
    /// in the side chat `asked_in`, or in the main one with none (#1494).
    ///
    /// # Errors
    ///
    /// As [`deliver`](Self::deliver).
    fn deliver_scheduled(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        asked_in: Option<&AskedIn>,
    ) -> Result<bool, String> {
        let _ = asked_in;
        // Only a chat's answer is said to have run out of steps: what a
        // scheduled run was asked is the schedule's, kept already.
        self.deliver_answer(channel, text, run, false)
    }

    /// Delivers what a script on a schedule printed (WO-079), as
    /// [`deliver_scheduled`](Self::deliver_scheduled) does an agent's answer:
    /// it's the owner's to read, and no run is given it. A delivery that gives
    /// runs what it delivered has to tell the two apart itself.
    ///
    /// # Errors
    ///
    /// As [`deliver`](Self::deliver).
    fn deliver_printed(
        &self,
        channel: &str,
        text: &str,
        asked_in: Option<&AskedIn>,
    ) -> Result<bool, String> {
        self.deliver_scheduled(channel, text, None, asked_in)
    }

    /// Delivers a run's answer as [`deliver_answer`](Self::deliver_answer)
    /// does, running `keep` when the person is shown `text` itself: before
    /// they are, so a stop between the two loses nothing, where the path
    /// can tell by then. Once, or not at all.
    ///
    /// # Errors
    ///
    /// As [`deliver`](Self::deliver): `keep` may have run.
    fn deliver_kept(
        &self,
        channel: &str,
        text: &str,
        run: Option<&str>,
        out_of_steps: bool,
        keep: &mut dyn FnMut(),
    ) -> Result<bool, String> {
        let shown = self.deliver_answer(channel, text, run, out_of_steps)?;
        if shown {
            keep();
        }
        Ok(shown)
    }

    /// Delivers `text` on `channel` as the delivery path's own notice, in
    /// its own words: never what a run wrote.
    ///
    /// # Errors
    ///
    /// As [`deliver`](Self::deliver).
    fn deliver_notice(&self, channel: &str, text: &str) -> Result<(), String> {
        self.deliver(channel, text)
    }

    /// Tells the person on `channel` that a run started late, as it waited
    /// for memory, in the delivery path's own words.
    ///
    /// # Errors
    ///
    /// Returns why it could not.
    fn notify_waited(&self, channel: &str, waited: &WaitNotice) -> Result<(), String> {
        let _ = (channel, waited);
        Err(String::from("this delivery path tells no one of waits"))
    }

    /// Tells the person on `channel` that a scheduled run failed, in the
    /// delivery path's own words: never the run's. A path that has none
    /// says so, and the result is kept all the same.
    ///
    /// # Errors
    ///
    /// Returns why it could not.
    fn notify_failure(&self, channel: &str, failure: &FailureNotice) -> Result<(), String> {
        let _ = (channel, failure);
        Err(String::from("this delivery path tells no one of failures"))
    }
}

/// A run that started late, as it waited for memory (#1335): what the person
/// is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitNotice {
    /// The owner's own text for it, when there is one.
    pub task: Option<String>,
    /// How long it waited.
    pub minutes: i64,
    /// Whether it started with memory still low, having waited its longest.
    pub still_low: bool,
    /// The side chat its schedule was asked in, when it was in one: where
    /// it's told.
    pub asked_in: Option<AskedIn>,
}

/// A scheduled run that failed, as the person is told of it: nothing the
/// run itself wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureNotice {
    /// The schedule it came from.
    pub schedule_id: String,
    /// Its task, when the owner wrote it; `None` for any other, whose text
    /// is untrusted.
    pub task: Option<String>,
    /// Whether its run started.
    pub started: bool,
    /// How the run ended, when it could say.
    pub ending: Option<Ending>,
    /// The side chat its schedule was asked in, when it was in one: where
    /// it's told.
    pub asked_in: Option<AskedIn>,
    /// Whether it didn't start as its record had lost the script it was
    /// ([`LOST_SCRIPT`]): nothing is wrong with the install then.
    pub lost_script: bool,
    /// How many times it was tried, when each time its model's calls were
    /// used up before one was answered (#1444), and it isn't put back again.
    /// Once is a later fire, turned away as the last try before it was.
    pub tries: Option<u32>,
    /// Whether it was to run once, and was a script or has its
    /// [`Self::tries`] behind it: its schedule goes with this run, so it
    /// won't run again by itself.
    pub last: bool,
}

/// What one tick did, for the broker's logs and for tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TickReport {
    /// Runs started: schedule id, and whether the fire was missed.
    pub launched: Vec<(String, bool)>,
    /// Fires skipped because the previous run was still active.
    pub skipped: Vec<String>,
    /// Outputs delivered, by schedule id.
    pub delivered: Vec<String>,
    /// Results parked, by schedule id.
    pub parked: Vec<String>,
    /// Runs their owner stopped, or whose schedule was removed meanwhile
    /// (#1584), by schedule or hook id: nothing of them was delivered or kept.
    pub stopped: Vec<String>,
    /// Runs that are over, by schedule or hook id, whatever becomes of what
    /// they came to: an answer may wait for the owner's resume, say. One that
    /// was stopped is said again once the store lets go of it, if that was later.
    pub ended: Vec<String>,
    /// Those whose run was turned away on its last try once more, less than a
    /// day after their owner was told of that (#1444): it failed, and is
    /// neither told of nor kept.
    pub failed_again: Vec<String>,
    /// Grants withheld from a run because they were revoked.
    pub revoked: Vec<(String, ScheduleGrant)>,
    /// Schedules removed: one-shots done, or no longer evaluable.
    pub removed: Vec<String>,
    /// Events refused: not from a source the broker authenticates.
    pub refused_events: Vec<HookSource>,
    /// Claims refused: the schedule's last result still waits (WO-025).
    pub refused: Vec<String>,
    /// Fires held until the owner resolves or retries them: the schedule's
    /// last fire is of unknown outcome (WO-025), or its run was stopped for
    /// a secret, as was a hook's. A schedule or hook held as its stopped
    /// run ends is here too.
    pub held: Vec<String>,
    /// Claims that may have landed, settled while paused as runs the pause
    /// stopped (WO-070), by schedule id.
    pub paused: Vec<String>,
    /// Schedules due that wait, as the computer is short of memory (#1335).
    pub waiting: Vec<String>,
    /// Schedules due, and hooks whose event came, that wait as the model's
    /// provider turns Hatchling away (#1444): each would start now if it
    /// didn't. Not one held for the owner, nor one whose last run isn't over.
    pub model_waits: Vec<String>,
    /// The one of those let through, to find out whether it still does.
    pub tried: Option<String>,
    /// Those whose run was refused before it did anything: they wait again.
    pub put_back: Vec<String>,
}

/// What a run in flight was started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Schedule,
    Hook,
}

/// A run in flight, or one that ended and whose result isn't stored yet.
struct Active<R> {
    /// The run, while it runs; none once it didn't start.
    run: Option<R>,
    channel: String,
    due: Timestamp,
    kind: Kind,
    /// The side chat its schedule was asked in, as last read (WO-078): the
    /// schedule may be cancelled before the run ends.
    asked_in: Option<AskedIn>,
    /// Whether it's an approved script's (WO-079).
    script: bool,
    /// What it came to, once it ended: a schedule run's result stays here
    /// until the store has it.
    ended: Option<Outcome>,
    /// The event that fired it, for a hook's.
    event: Option<HookSource>,
    /// Whether its fire was one the owner had retried.
    retried: bool,
    /// What it is for it to be turned away as its model's calls are used up.
    attempt: Attempt,
    /// The schedule as it was at this fire, when it's a last try: none for a
    /// hook, which isn't changed in place.
    plan: Option<Plan>,
}

/// What a schedule's owner may change of it, and what its runs may do: another
/// one is another run (#1444).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    when: ScheduleSpec,
    task: String,
    grants: Vec<ScheduleGrant>,
    channel: String,
}

impl Plan {
    /// `schedule` as it is.
    fn of(schedule: &Schedule) -> Self {
        Self {
            when: schedule.when.clone(),
            task: schedule.task.clone(),
            grants: schedule.grants.clone(),
            channel: schedule.channel.clone(),
        }
    }
}

/// A schedule or a hook whose last try was turned away too (#1444).
#[derive(Debug)]
struct TooLarge {
    /// The schedule as it was then: none for a hook.
    plan: Option<Plan>,
    /// When its owner last heard of it.
    heard: Heard,
}

impl<R> Active<R> {
    /// Until when its model's calls are used up, when it ended for that.
    const fn used_up(&self) -> Option<i64> {
        match self.ended {
            Some(Outcome::Failed {
                ending: Some(Ending::CallsUsedUp { until }),
                ..
            }) => Some(until),
            _ => None,
        }
    }
}

/// A schedule's fire whose claim failed, and may have landed.
#[derive(Debug, Clone, Copy)]
struct Unsettled {
    /// When it was due.
    due: Timestamp,
    /// Whether it was missed.
    missed: bool,
    /// Whether the owner had retried it.
    retried: bool,
    /// How many times the owner had paused as it was claimed.
    pauses: u64,
}

/// One run to start: what [`Dispatcher::start`] needs, from a schedule
/// or a hook.
struct Start<'a> {
    id: &'a str,
    task: &'a str,
    grants: &'a [ScheduleGrant],
    channel: &'a str,
    due: Timestamp,
    missed: bool,
    depth: u32,
    event: Option<HookSource>,
    space: Option<&'a str>,
    feed: Option<&'a FeedSpec>,
    script: Option<&'a ScheduledScript>,
    kind: Kind,
    keeps_running: bool,
    /// The side chat it was asked in (WO-078).
    asked_in: Option<&'a AskedIn>,
    /// Whether the owner had retried this fire.
    retried: bool,
    /// The schedule it's a fire of: none for a hook's event.
    schedule: Option<&'a Schedule>,
}

/// The dispatcher's state: the runs in flight, one per schedule at most,
/// and the claims whose write failed but may have landed.
pub struct Dispatcher<R> {
    active: HashMap<String, Active<R>>,
    /// Each schedule's fire whose claim failed: settled the next tick
    /// (WO-025), as the pause's if one began since (WO-070).
    uncertain: HashMap<String, Unsettled>,
    /// The events whose hooks haven't started yet: schedule runs that
    /// finished, and messages that came in. Each is here once, however long
    /// the store can't list the hooks.
    events: Vec<Event>,
    /// How many times the owner had paused at the last look: what was kept
    /// before a pause starts no hook after it, however short it was.
    pauses: u64,
    /// Since when the computer has been short of memory (#1335).
    short: Short,
    /// How long each schedule due has waited for it.
    waiting: HashMap<String, Waited>,
    /// The schedules whose failure was told of, by when that fire was due:
    /// one that can't be kept yet isn't told of on every tick (#1348). Not
    /// stored: after a restart it's told of again.
    told: HashMap<String, i64>,
    /// The schedules and hooks put back as their run's key was refused
    /// (#1444), while the model can't be called, each with when it was: from
    /// 1, the latest highest. A schedule's fire the owner had retried has had
    /// its start, and waits with the rest.
    refused: BTreeMap<String, u64>,
    /// The schedules and hooks whose run was put back as its model's calls
    /// were used up (#1444): when that fire was due, `None` for a hook's
    /// event, and how often in a row. Not stored: after a restart it's
    /// counted anew.
    used_up: BTreeMap<String, (Option<i64>, PutBack)>,
    /// The schedules and hooks whose last try was turned away too, for as
    /// long as they're as they were then: each of their fires is a last try
    /// until one gets an answer (#1444). Not stored: after a restart it's
    /// counted anew.
    too_large: BTreeMap<String, TooLarge>,
    /// What a run started now would call, as last said
    /// ([`Self::runs_call`]).
    calls: Option<String>,
}

/// An event whose hooks haven't started yet.
struct Event {
    source: HookSource,
    /// How long they've waited for memory, if they have.
    waited: Option<Waited>,
    /// The hooks that were on it as it last came in, once it waits: one made
    /// later isn't for what came before.
    hooks: Option<Vec<String>>,
}

impl<R> Default for Dispatcher<R> {
    fn default() -> Self {
        Self {
            active: HashMap::new(),
            uncertain: HashMap::new(),
            events: Vec::new(),
            pauses: 0,
            short: Short::default(),
            waiting: HashMap::new(),
            told: HashMap::new(),
            refused: BTreeMap::new(),
            used_up: BTreeMap::new(),
            too_large: BTreeMap::new(),
            calls: None,
        }
    }
}

impl<R> std::fmt::Debug for Dispatcher<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dispatcher")
            .field("active", &self.active.len())
            .field("uncertain", &self.uncertain.len())
            .field("events", &self.events.len())
            .field("pauses", &self.pauses)
            .field("short", &self.short)
            .field("waiting", &self.waiting.len())
            .field("told", &self.told.len())
            .field("refused", &self.refused.len())
            .field("used_up", &self.used_up.len())
            .field("too_large", &self.too_large.len())
            .field("calls", &self.calls.is_some())
            .finish()
    }
}

/// What [`Store::hold_in_flight`] did with the fires left in flight.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InFlight {
    /// The schedules it held.
    pub held: Vec<String>,
    /// Those it couldn't: to be tried again.
    pub left: Vec<String>,
}

/// What the owner's pause holds back (WO-070).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pause {
    /// It's off: everything runs.
    #[default]
    Off,
    /// Hatchling paused itself, as the owner has been away: only the
    /// fires of schedules they marked to keep running start.
    Away,
    /// It's on: nothing starts, and no run's answer goes out. A finished
    /// run's waits in the store for the resume, and a hook's, which has no
    /// place to wait, is parked.
    On,
}

/// The services one tick uses.
pub struct Services<'a, S, L, D> {
    /// The schedule store.
    pub store: &'a S,
    /// The run launcher.
    pub launcher: &'a L,
    /// The delivery path.
    pub delivery: &'a D,
    /// What the creator holds right now.
    pub held: &'a BTreeSet<ScheduleGrant>,
    /// Events the broker observed outside the dispatcher since the last
    /// tick: messages that arrived through its authenticated ingress.
    pub events: &'a [HookSource],
    /// The channels whose messages the broker authenticates.
    pub authenticated: &'a BTreeSet<String>,
    /// The owner's pause, when it's on (WO-070): what's in flight is still
    /// taken as it ends, and one that failed is told of. An answer isn't
    /// delivered until the pause is lifted ([`Pause::On`]).
    pub paused: Pause,
    /// How many times the owner has paused since the broker started
    /// (WO-070): a claim left unsettled across a pause is the pause's,
    /// even once it's lifted.
    pub pauses: u64,
    /// Whether the computer is short of memory now: nothing new starts until
    /// it isn't, or has been for an hour (#1335).
    pub memory_low: bool,
    /// Whether the model can be called: while its provider refuses the key,
    /// nothing starts that nobody asked for (#1444).
    pub model: ModelHold,
}

impl<R: Run> Dispatcher<R> {
    /// How many runs are in flight.
    #[must_use]
    pub fn active(&self) -> usize {
        self.active.len()
    }

    /// Whether a run that `id` fired is in flight, or its end isn't stored
    /// yet.
    #[must_use]
    pub fn runs(&self, id: &str) -> bool {
        self.active.contains_key(id)
    }

    /// Whether a claim's write failed and isn't settled: until it is, no
    /// schedule fires.
    #[must_use]
    pub fn unsettled(&self) -> bool {
        !self.uncertain.is_empty()
    }

    /// Notes what a run started now would call: `what` names the model, its
    /// server and the key there is, however the caller writes them, and is
    /// only compared.
    ///
    /// To be said before each look. How often a run was put back
    /// ([`Ending::CallsUsedUp`]) says nothing of another, which never turned
    /// it away: each count begins anew, one that's still running counts for
    /// none, and no fire is a last try from the start.
    pub fn runs_call(&mut self, what: &str) {
        if self.calls.as_deref() == Some(what) {
            return;
        }
        self.calls = Some(what.to_owned());
        self.used_up.clear();
        self.too_large.clear();
        for active in self.active.values_mut() {
            active.attempt = Attempt::Superseded;
        }
    }

    /// Runs one tick at `now`. See the module docs for what it does.
    ///
    /// # Errors
    ///
    /// Returns the store's error if the schedules cannot be loaded.
    /// Failures on a single schedule are logged and reported, and do not
    /// stop the tick.
    pub fn tick<S, L, D>(
        &mut self,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
    ) -> Result<TickReport, S::Error>
    where
        S: Store,
        L: Launcher<Run = R>,
        D: Delivery,
    {
        let mut report = TickReport::default();
        // Looked at whatever else the tick does, so it's right after a pause.
        let hold = self.short.holds(services.memory_low, now.as_second());
        self.poll();
        self.settle_ended(now, services, &mut report);
        self.forget_events(services.paused, services.pauses);
        // Taken before anything the store can fail: the caller has them no
        // more, and their hooks start on a later look (#1293).
        self.take_events(services, &mut report);
        // What finished is delivered before anything fires, so a schedule
        // whose last fire just ended can claim its next one.
        self.deliver_stored(now, services, &mut report)?;
        // Paused, no fire, settled claim or hook starts a run (WO-070): the
        // owner's resume moves each schedule on from then.
        if services.paused == Pause::On {
            self.settle_paused(services, &mut report);
            return Ok(report);
        }
        let away = services.paused == Pause::Away;
        let schedules = services.store.load()?;
        self.forget_used_up(&schedules);
        self.settle(&schedules, now, services, &mut report);
        let due: Vec<(&Schedule, Timestamp)> = schedules
            .iter()
            // Away, only what the owner marked to keep running fires.
            .filter(|schedule| !away || schedule.keeps_running)
            .filter_map(|schedule| Some((schedule, schedule.due()?)))
            .filter(|(_, at)| *at <= now)
            .collect();
        let hook = self.hook_to_try(services);
        let (due, turn) = self.waits_for_model(due, services.model, hook.as_ref(), &mut report);
        self.fire_due(&due, hold, now, services, &mut report);
        report.tried =
            turn.filter(|turn| !self.unsettled() && !report.waiting.iter().any(|id| id == turn));
        self.deliver_stored(now, services, &mut report)?;
        if away {
            // No hook starts while it's on, as for the owner's pause.
            return Ok(report);
        }
        // What else the tick did is reported all the same.
        if let Err(error) = self.start_hooks(hold, now, hook.as_ref(), services, &mut report) {
            tracing::error!(%error, "the hooks on what happened wait for the next tick");
        }
        Ok(report)
    }

    /// When the run of `id` was last refused, among those that were while
    /// the model can't be called: 0 when it wasn't. The one try goes to the
    /// lowest (#1444), so a run refused for its own call, too large for what
    /// credit is left, say, doesn't take each one from the rest.
    fn last_refused(&self, id: &str) -> u64 {
        self.refused.get(id).copied().unwrap_or_default()
    }

    /// The hook that waits for the model and is first to try it, and when it
    /// was last refused: none when it isn't time for a try.
    fn hook_to_try<S: Store, L, D>(
        &self,
        services: &Services<'_, S, L, D>,
    ) -> Option<(u64, String)> {
        let now = services.model == ModelHold::OneTry && services.paused == Pause::Off;
        if !now || self.events.is_empty() {
            return None;
        }
        // Hooks that can't be listed start none either.
        let hooks = services.store.hooks().ok()?;
        let waits = |hook: &Hook| {
            self.events.iter().any(|event| {
                let for_it = event.hooks.as_ref();
                event.source == hook.source && for_it.is_none_or(|ids| ids.contains(&hook.id))
            })
        };
        hooks
            .into_iter()
            .filter(|hook| !hook.held && !self.active.contains_key(&hook.id) && waits(hook))
            .map(|hook| (self.last_refused(&hook.id), hook.id))
            .min_by_key(|(last, _)| *last)
    }

    /// Forgets how often each schedule's run was put back whose fire isn't
    /// waited for any more: it was cancelled, or moved on by a pause. And
    /// forgets that the last try of one was turned away, once it's gone or
    /// changed. A hook's put-backs have no fire, as it has none here.
    fn forget_used_up(&mut self, schedules: &[Schedule]) {
        let Self {
            active,
            used_up,
            too_large,
            ..
        } = self;
        too_large.retain(|id, known| {
            let Some(plan) = &known.plan else {
                return true;
            };
            let mut same = schedules.iter().filter(|schedule| schedule.id == *id);
            same.any(|schedule| Plan::of(schedule) == *plan)
        });
        used_up.retain(|id, (fire, _)| {
            let due = schedules
                .iter()
                .find(|schedule| schedule.id == *id)
                .and_then(|schedule| Some(schedule.due()?.as_second()));
            active.contains_key(id) || *fire == due
        });
    }

    /// The same for the hooks, as events have gone: one whose event isn't
    /// kept for it any more. Its next event is another.
    fn forget_hooks_used_up(&mut self) {
        let Self {
            active,
            events,
            used_up,
            ..
        } = self;
        used_up.retain(|id, (fire, _)| {
            let waits = events.iter().any(|event| {
                let hooks = event.hooks.as_ref();
                hooks.is_some_and(|ids| ids.contains(id))
            });
            active.contains_key(id) || fire.is_some() || waits
        });
    }

    /// Whether a run of `id` that starts at `now` has been put back as often
    /// as it may be, its model's calls used up each time, or the last try
    /// before it was turned away too.
    fn on_its_last_try(&self, id: &str, now: Timestamp) -> bool {
        let put_back = self.used_up.get(id).map(|(_, put_back)| *put_back);
        self.too_large.contains_key(id)
            || put_back.is_some_and(|put_back| put_back.is_spent(now.as_second()))
    }

    /// Whether `schedule`, its fire `retried` by the owner or not, waits
    /// while the model can't be called (#1444). A feed's and an approved
    /// script's call none, and one they retried starts, once.
    fn waits_out_a_refusal(&self, schedule: &Schedule, retried: bool) -> bool {
        schedule.feed.is_none()
            && schedule.script.is_none()
            && (!retried || self.refused.contains_key(&schedule.id))
    }

    /// What of the schedules `due` may start under `hold` (#1444): each one
    /// the owner asked for again, and each feed's and script's, which call no model. The
    /// rest wait, unclaimed. When it's time for one try, one that can start is
    /// let through too, and named: of those not refused yet, the one due
    /// longest, then whichever was refused longest ago. It gives way to
    /// `hook`, when that was refused before it, or never.
    fn waits_for_model<'s>(
        &mut self,
        due: Vec<(&'s Schedule, Timestamp)>,
        hold: ModelHold,
        hook: Option<&(u64, String)>,
        report: &mut TickReport,
    ) -> (Vec<(&'s Schedule, Timestamp)>, Option<String>) {
        if hold == ModelHold::Off {
            self.refused.clear();
            return (due, None);
        }
        let waits =
            |schedule: &Schedule| self.waits_out_a_refusal(schedule, schedule.ledger.retried);
        // Its last fire is over, and isn't held for the owner.
        let can_start = |schedule: &Schedule| {
            schedule.ledger.occurrence.is_none() && !self.active.contains_key(&schedule.id)
        };
        let turn = due
            .iter()
            .filter(|(schedule, _)| {
                hold == ModelHold::OneTry && waits(schedule) && can_start(schedule)
            })
            .map(|(schedule, at)| (self.last_refused(&schedule.id), *at, &schedule.id))
            .min()
            .filter(|(last, _, _)| hook.is_none_or(|(hooks, _)| last <= hooks))
            .map(|(_, _, id)| id.clone());
        let (waiting, starts): (Vec<_>, Vec<_>) = due
            .into_iter()
            .partition(|(schedule, _)| waits(schedule) && turn.as_ref() != Some(&schedule.id));
        report.model_waits.extend(
            waiting
                .iter()
                .filter(|(schedule, _)| can_start(schedule))
                .map(|(schedule, _)| schedule.id.clone()),
        );
        (starts, turn)
    }

    /// Fires the schedules `due`, unless the computer is short of memory
    /// (`hold`, #1335): then each waits, for an hour at most, and isn't
    /// claimed. Those that waited start one a tick, the longest wait first,
    /// so each sees what memory the one before it left.
    fn fire_due<S: Store, L: Launcher<Run = R>, D: Delivery>(
        &mut self,
        due: &[(&Schedule, Timestamp)],
        hold: bool,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let mut waited = std::mem::take(&mut self.waiting);
        let due = &self.scripts_waiting(due, &mut waited, services.launcher, report);
        let turn = due
            .iter()
            .filter_map(|(schedule, _)| Some((waited.get(&schedule.id)?.secs(), &schedule.id)))
            .max_by_key(|(secs, _)| *secs)
            .map(|(_, id)| id);
        for (schedule, at) in due {
            if self.unsettled() {
                // A claim that may have landed stops every fire until a
                // write settles it.
                break;
            }
            let before = waited.remove(&schedule.id);
            let waits = before.map_or(hold, |before| {
                let over = before.at(now.as_second()).over();
                (hold && !over) || turn != Some(&schedule.id)
            });
            if waits && !schedule.asked_for() {
                if before.is_none() {
                    tracing::info!(schedule = %schedule.id, "due, and waits: this computer is low on memory");
                }
                let before = before.unwrap_or_default().at(now.as_second());
                self.waiting.insert(schedule.id.clone(), before);
                report.waiting.push(schedule.id.clone());
                continue;
            }
            self.fire(schedule, *at, now, services, report);
            tell_waited(&Waiter::of(schedule), before, now, services, report);
            if let Some(before) = before.filter(|_| self.unsettled()) {
                // It may have been claimed: it's told of once that's settled.
                self.waiting.insert(schedule.id.clone(), before);
            }
        }
        if self.unsettled() {
            // Nor does one that wasn't come to lose its wait.
            self.waiting.extend(waited);
        }
    }

    /// The schedules of `due` that can fire now: all, but for the scripts
    /// while none may start (WO-079). Those wait, not claimed, with what they
    /// had `waited` for memory already.
    fn scripts_waiting<'s, L: Launcher<Run = R>>(
        &mut self,
        due: &[(&'s Schedule, Timestamp)],
        waited: &mut HashMap<String, Waited>,
        launcher: &L,
        report: &mut TickReport,
    ) -> Vec<(&'s Schedule, Timestamp)> {
        let scripts = due.iter().any(|(schedule, _)| schedule.script.is_some());
        if !scripts || launcher.script_may_start() {
            return due.to_vec();
        }
        let (wait, now): (Vec<_>, Vec<_>) = due
            .iter()
            .copied()
            .partition(|(schedule, _)| schedule.script.is_some());
        for (schedule, _) in wait {
            tracing::info!(schedule = %schedule.id, "a script is due, and waits: the computer is in use");
            if let Some(before) = waited.remove(&schedule.id) {
                self.waiting.insert(schedule.id.clone(), before);
            }
            report.waiting.push(schedule.id.clone());
        }
        now
    }

    /// Keeps the events `services` brings for their hooks, each once. One
    /// the broker can't vouch for is refused. While paused, or away, none is
    /// kept: no hook starts on it, then or later.
    fn take_events<S, L, D>(&mut self, services: &Services<'_, S, L, D>, report: &mut TickReport) {
        if services.paused != Pause::Off {
            return;
        }
        for event in services.events {
            if authenticated(event, services.authenticated) {
                self.keep_event(event.clone());
            } else {
                tracing::warn!(%event, "event from a source the broker cannot vouch for: refused");
                report.refused_events.push(event.clone());
            }
        }
    }

    /// Keeps the event `source` for its hooks, once. One that waits already
    /// has come in again: it's for the hooks there are now.
    fn keep_event(&mut self, source: HookSource) {
        if let Some(kept) = self.events.iter_mut().find(|event| event.source == source) {
            kept.hooks = None;
        } else {
            self.events.push(Event {
                source,
                waited: None,
                hooks: None,
            });
        }
    }

    /// Keeps the event `source` for its hook `id` alone, whose run it fired
    /// was refused before it did anything (#1444). One that waits already is
    /// for that hook too.
    fn keep_event_for(&mut self, source: HookSource, id: &str) {
        if let Some(kept) = self.events.iter_mut().find(|event| event.source == source) {
            if let Some(hooks) = kept
                .hooks
                .as_mut()
                .filter(|ids| !ids.iter().any(|on| on == id))
            {
                hooks.push(id.to_owned());
            }
        } else {
            self.events.push(Event {
                source,
                waited: None,
                hooks: Some(vec![id.to_owned()]),
            });
        }
    }

    /// Of the hooks `on` the event `source`, those that may start under
    /// `hold` (#1444): none, or `turn` when it's time for one try and no
    /// schedule was it. The event is kept for the rest.
    fn hooks_wait_for_model<'h>(
        &mut self,
        source: &HookSource,
        on: Vec<&'h Hook>,
        hold: ModelHold,
        turn: Option<&(u64, String)>,
        report: &mut TickReport,
    ) -> Vec<&'h Hook> {
        if hold == ModelHold::Off {
            return on;
        }
        let turn = turn.filter(|_| report.tried.is_none());
        let (starts, waiting): (Vec<_>, Vec<_>) = on
            .into_iter()
            .partition(|hook| turn.is_some_and(|(_, id)| *id == hook.id));
        if let Some(hook) = starts.first() {
            report.tried = Some(hook.id.clone());
        }
        for hook in waiting {
            self.keep_event_for(source.clone(), &hook.id);
            // One held for the owner wouldn't start, nor one whose last run
            // isn't over.
            if !hook.held && !self.active.contains_key(&hook.id) {
                report.model_waits.push(hook.id.clone());
            }
        }
        starts
    }

    /// Starts each hook on the events kept. A store that can't say which
    /// hooks there are leaves them for the next look. Short of memory
    /// (`hold`), an event that has a hook waits as a schedule does, and those
    /// that waited are taken one a look, in the order they came. While the
    /// model can't be called, only the hook `to_try` may start.
    fn start_hooks<S: Store, L: Launcher<Run = R>, D: Delivery>(
        &mut self,
        hold: bool,
        now: Timestamp,
        to_try: Option<&(u64, String)>,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) -> Result<(), S::Error> {
        if self.events.is_empty() {
            return Ok(());
        }
        let hooks = services.store.hooks()?;
        self.too_large
            .retain(|id, known| known.plan.is_some() || hooks.iter().any(|hook| hook.id == *id));
        let mut turn = true;
        for mut event in std::mem::take(&mut self.events) {
            let on: Vec<&Hook> = hooks
                .iter()
                .filter(|hook| hook.source == event.source)
                .filter(|hook| {
                    event
                        .hooks
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&hook.id))
                })
                .collect();
            if on.is_empty() {
                continue;
            }
            let before = event.waited;
            let waits = before.map_or(hold, |before| {
                (hold && !before.at(now.as_second()).over()) || !turn
            });
            if waits {
                event.waited = Some(before.unwrap_or_default().at(now.as_second()));
                event.hooks = Some(on.iter().map(|hook| hook.id.clone()).collect());
                self.events.push(event);
                continue;
            }
            turn = turn && before.is_none();
            let source = event.source;
            let on = self.hooks_wait_for_model(&source, on, services.model, to_try, report);
            for hook in on {
                if hook.held {
                    tracing::warn!(hook = %hook.id, "a run it fired was stopped for a secret: held until the owner resolves it");
                    report.held.push(hook.id.clone());
                    continue;
                }
                self.start(
                    &Start {
                        id: &hook.id,
                        task: &hook.task,
                        grants: &hook.grants,
                        channel: &hook.channel,
                        due: now,
                        missed: false,
                        depth: 0,
                        event: Some(source.clone()),
                        space: None,
                        feed: None,
                        script: None,
                        kind: Kind::Hook,
                        keeps_running: false,
                        asked_in: None,
                        retried: false,
                        schedule: None,
                    },
                    now,
                    services,
                    report,
                );
                let run = Waiter {
                    id: &hook.id,
                    channel: &hook.channel,
                    task: None,
                    asked_in: None,
                };
                tell_waited(&run, before, now, services, report);
            }
        }
        self.forget_hooks_used_up();
        Ok(())
    }

    /// While `paused`, or away, no hook starts on what's kept, then or
    /// later: nor once the owner has paused since the last look, at which
    /// they had `count` times.
    fn forget_events(&mut self, paused: Pause, count: u64) {
        let since = std::mem::replace(&mut self.pauses, count) != count;
        if paused == Pause::Off && !since {
            return;
        }
        // What waited for memory is the pause's now: resumed, each schedule
        // is due anew.
        if since || paused == Pause::On {
            self.waiting.clear();
        }
        for event in std::mem::take(&mut self.events) {
            tracing::info!(
                source = ?event.source,
                "paused before its hooks started: none starts on it, then or later"
            );
        }
        self.forget_hooks_used_up();
    }

    /// Whether a run ended since the last look. It asks the runs alone,
    /// not the store, so it's cheap to ask often; [`gather`](Self::gather)
    /// takes what it saw.
    pub fn poll(&mut self) -> bool {
        let running = self.running();
        for source in self.take_ended() {
            self.keep_event(source);
        }
        self.running() < running
    }

    /// Between ticks, once [`poll`](Self::poll) saw a run end: stores and
    /// delivers what ended, and starts the hooks on its finishing, so a
    /// restart before the next tick loses nothing and finds no fire of
    /// unknown outcome (#1281). No schedule fires. What the store doesn't
    /// take is tried again on the tick.
    ///
    /// # Errors
    ///
    /// Returns the store's error if the schedules cannot be loaded: what's
    /// left is done on a later look.
    pub fn gather<S, L, D>(
        &mut self,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
    ) -> Result<TickReport, S::Error>
    where
        S: Store,
        L: Launcher<Run = R>,
        D: Delivery,
    {
        let mut report = TickReport::default();
        let hold = self.short.holds(services.memory_low, now.as_second());
        self.settle_ended(now, services, &mut report);
        self.forget_events(services.paused, services.pauses);
        self.deliver_stored(now, services, &mut report)?;
        // What was delivered is reported all the same. The one try is the
        // tick's, which sees the schedules that wait too (#1444).
        if let Err(error) = self.start_hooks(hold, now, None, services, &mut report) {
            tracing::error!(%error, "the hooks on what happened wait for the next tick");
        }
        Ok(report)
    }

    /// Puts back each run that was refused, stores or hands over what any other
    /// that ended came to, and says which are over by that.
    fn settle_ended<S: Store, L, D: Delivery>(
        &mut self,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let started = self.active.iter().filter(|(_, one)| one.run.is_some());
        let mut over: Vec<String> = started.map(|(id, _)| id.clone()).collect();
        self.put_back_refused(now, services, report);
        self.store_ended(now, services, report);
        over.retain(|id| !self.active.contains_key(id));
        report.ended.extend(over);
        report.ended.sort_unstable();
    }

    /// How many runs haven't ended, as far as was last looked.
    fn running(&self) -> usize {
        self.active
            .values()
            .filter(|active| active.ended.is_none())
            .count()
    }

    /// Takes what each run that ended came to, and returns the events that
    /// asserts: one [`HookSource::ScheduleRunFinished`] per schedule run
    /// that finished.
    fn take_ended(&mut self) -> Vec<HookSource> {
        let mut events = Vec::new();
        let Self {
            active, too_large, ..
        } = self;
        for (id, active) in active {
            if active.ended.is_some() {
                continue;
            }
            let Some(run) = active.run.as_mut() else {
                continue;
            };
            let Some(outcome) = run.poll() else {
                continue;
            };
            if outcome.is_ok() || run.answered() {
                too_large.remove(id);
            }
            active.ended = Some(match outcome {
                Ok(text) => Outcome::Output {
                    text,
                    run: run.cell_id(),
                },
                Err(reason) => Outcome::Failed {
                    reason,
                    ending: run.ending(),
                },
            });
            // A run stopped for a secret didn't finish: what waits on its
            // finishing waits with it, held, for the owner. Nor did one the
            // owner or their pause stopped, and nothing waits on it. One to
            // be put back hasn't run yet.
            let unfinished = active.ended.as_ref().is_some_and(|outcome| {
                outcome.stopped_for_a_secret()
                    || outcome.stopped_by_owner()
                    || paused(outcome)
                    || refused_unstarted(outcome)
            });
            if active.kind == Kind::Schedule && !unfinished {
                events.push(HookSource::ScheduleRunFinished {
                    schedule_id: id.clone(),
                });
            }
        }
        events
    }

    /// Takes each run that was turned away on its last try as one that
    /// failed, and finished: its next fire is a last try as well. Not once runs
    /// call another model than it did: its count is gone, and it's put back as
    /// any.
    fn end_last_tries(&mut self) {
        let Self {
            active,
            used_up,
            too_large,
            ..
        } = self;
        let mut finished = Vec::new();
        for (id, active) in active {
            if active.attempt != Attempt::Last || active.used_up().is_none() {
                continue;
            }
            // None were put back when the last try before it was turned away.
            let before = used_up.get(id).map_or(0, |(_, put_back)| put_back.times());
            let tried = before.saturating_add(1);
            too_large.entry(id.clone()).or_insert_with(|| TooLarge {
                plan: active.plan.take(),
                heard: Heard::default(),
            });
            tracing::warn!(%id, tried, "the model's provider turned this run away each time it was tried: it isn't put back again");
            active.ended = Some(turned_away_each_time(tried));
            if active.kind == Kind::Schedule {
                finished.push(id.clone());
            }
        }
        for schedule_id in finished {
            self.keep_event(HookSource::ScheduleRunFinished { schedule_id });
        }
    }

    /// Puts back each run whose model's provider turned it away before it
    /// did anything (#1444): its schedule is due as it was, so a pause after
    /// that isn't what it missed, and a hook's event is kept for it. It isn't a
    /// fire that failed, and nobody is told of it as one. One the store
    /// can't put back yet is tried again. Those put back as their model's
    /// calls were used up are counted ([`PutBack`]): a fire that was for that
    /// has a last try.
    fn put_back_refused<S: Store, L, D: Delivery>(
        &mut self,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        self.end_last_tries();
        let refused: Vec<(String, i64, bool, Option<HookSource>)> = self
            .active
            .iter()
            .filter(|(_, active)| active.ended.as_ref().is_some_and(refused_unstarted))
            .map(|(id, active)| {
                let due = active.due.as_second();
                (id.clone(), due, active.retried, active.event.clone())
            })
            .collect();
        for (id, due, retried, event) in refused {
            if let Some(source) = event {
                self.keep_event_for(source, &id);
            } else {
                match services.store.put_back(&id, due, retried) {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::info!(schedule = %id, "a refused run's schedule was cancelled meanwhile: nothing to put back");
                        self.active.remove(&id);
                        continue;
                    }
                    Err(error) => {
                        tracing::error!(schedule = %id, %error, "a refused run not put back yet: kept, and tried again");
                        continue;
                    }
                }
            }
            tracing::warn!(%id, "the model's provider turned this run away before it did anything: it waits, still due");
            if let Some(ended) = self.active.remove(&id) {
                self.count_used_up(&id, &ended, now);
            }
            let latest = self.refused.values().max().copied().unwrap_or_default();
            self.refused.insert(id.clone(), latest.saturating_add(1));
            report.put_back.push(id);
        }
    }

    /// Counts, at `now`, that the run of `id` was put back, if it `ended` as
    /// its model's calls are used up. One turned away for its key begins the
    /// count anew, and one that called another model than runs do now says
    /// nothing of this one.
    fn count_used_up(&mut self, id: &str, ended: &Active<R>, now: Timestamp) {
        let before = self.used_up.remove(id);
        let Some(until) = ended
            .used_up()
            .filter(|_| ended.attempt != Attempt::Superseded)
        else {
            return;
        };
        let now = now.as_second();
        let put_back = before.map_or_else(
            || PutBack::first(until, now),
            |(_, before)| before.again(until, now),
        );
        let fire = (ended.kind == Kind::Schedule).then(|| ended.due.as_second());
        self.used_up.insert(id.to_owned(), (fire, put_back));
    }

    /// Stores each result that ended and isn't stored yet. A schedule
    /// run's result is stored before anything else is done with it
    /// (WO-025): it stays in memory, and is tried again next tick, until
    /// the store has it. A hook run's result is delivered, or parked, at
    /// once.
    fn store_ended<S: Store, L, D: Delivery>(
        &mut self,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let ended: Vec<String> = self
            .active
            .iter()
            .filter(|(_, active)| {
                // One to be put back has no result to store.
                let ended = active.ended.as_ref();
                ended.is_some_and(|outcome| !refused_unstarted(outcome))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ended {
            self.used_up.remove(&id);
            let Some(active) = self.active.get(&id) else {
                continue;
            };
            let Some(outcome) = active.ended.clone() else {
                continue;
            };
            if active.kind == Kind::Hook {
                // Held before it's told, and kept in memory until it is: a
                // hook not held yet would fire on its next event.
                if outcome.stopped_for_a_secret() {
                    if let Err(error) = services.store.hold_hook(&id) {
                        tracing::error!(hook = %id, %error, "a stopped run's hook not held yet: kept, and tried again");
                        continue;
                    }
                    report.held.push(id.clone());
                }
                self.hand_over(&id, &outcome, now, services, report);
                continue;
            }
            let stored = services.store.record(
                &id,
                active.due.as_second(),
                OccurrenceState::Finished {
                    outcome: outcome.clone(),
                },
            );
            match stored {
                Ok(true) => {
                    self.active.remove(&id);
                }
                Ok(false) => {
                    // Cancelled while it ran: there is no record to keep
                    // the result in, so it is delivered or parked now.
                    self.hand_over(&id, &outcome, now, services, report);
                }
                Err(error) => {
                    tracing::error!(schedule = %id, %error, "a finished run's result not stored yet: kept, and tried again");
                }
            }
        }
    }

    /// Delivers every result the store holds that is still waiting (WO-025):
    /// to its channel, when the creator still holds `channel-send` on it, or
    /// parked for the user. A result is resolved only once it is delivered or
    /// kept; one that can't be either stays where it is, for a later tick, as
    /// an answer does while the owner has Hatchling paused.
    ///
    /// A result delivered whose resolution then fails is delivered again next
    /// tick: delivery is at least once. A failure isn't told of again while it
    /// can't be kept: `told` is those whose notice went out.
    ///
    /// One whose record isn't known to be written yet, as the run is still in
    /// hand ([`Self::store_ended`]), waits for that: it would be handed over a
    /// second time then (#1350).
    fn deliver_stored<S: Store, L, D: Delivery>(
        &mut self,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) -> Result<(), S::Error> {
        let Self {
            active,
            told,
            too_large,
            ..
        } = self;
        let schedules = services.store.load()?;
        follow_chats(active, &schedules);
        // Only what still waits, as that same fire.
        told.retain(|id, due| {
            let mut all = schedules.iter();
            all.any(|schedule| schedule.id == *id && waits_to_be_told(schedule, *due))
        });
        for schedule in schedules {
            let Some(Occurrence {
                due,
                state: OccurrenceState::Finished { outcome },
                ..
            }) = &schedule.ledger.occurrence
            else {
                continue;
            };
            let id = &schedule.id;
            let waits = matches!(outcome, Outcome::Output { .. }) && answers_wait(services);
            let in_hand = active.get(id).map(|run| run.due.as_second()) == Some(*due);
            if waits || in_hand {
                continue;
            }
            if outcome.stopped_by_owner() {
                let_go_of_stopped(&schedule, *due, services.store, report);
                continue;
            }
            let parked = |text: &str, reason: String| Parked {
                schedule_id: id.clone(),
                channel: schedule.channel.clone(),
                text: text.to_owned(),
                due: *due,
                reason,
            };
            let task = schedule.task_shown.then_some(schedule.called());
            let told_of = schedule.script.is_some() || tries(outcome).is_some();
            let last = told_of && schedule.ledger.exhausted;
            let mut known = false;
            if !told.contains_key(id) {
                let notice = Notice {
                    id,
                    outcome,
                    channel: &schedule.channel,
                    task,
                    last,
                    asked_in: schedule.asked_in.as_ref(),
                };
                match tell_failed_daily(&notice, too_large.get_mut(id), now, services) {
                    Telling::Told => {
                        told.insert(id.clone(), *due);
                    }
                    Telling::Known => known = true,
                    Telling::NotOut => {}
                }
            }
            let undelivered = if known || nothing_said(outcome, schedule.script.is_some()) {
                None
            } else {
                undelivered(outcome, schedule.answers_to(), services, &parked)
            };
            if outcome.stopped_for_a_secret() {
                match hold_stopped(services.store, id, *due, undelivered.as_ref()) {
                    Ok(true) => {
                        tracing::warn!(schedule = %id, "its run was stopped for a secret: kept, and held until the owner resolves or retries it");
                        report.parked.push(id.clone());
                        report.held.push(id.clone());
                    }
                    Ok(false) => {}
                    Err(error) => {
                        tracing::error!(schedule = %id, %error, "a stopped run's result not kept and held yet: it stays stored");
                    }
                }
                continue;
            }
            match services.store.resolve(id, *due, undelivered.as_ref()) {
                Ok(true) => {
                    match undelivered {
                        None if known => report.failed_again.push(id.clone()),
                        None => report.delivered.push(id.clone()),
                        Some(parked) => {
                            tracing::warn!(schedule = %id, reason = %parked.reason, "scheduled result parked");
                            report.parked.push(id.clone());
                        }
                    }
                    if schedule.ledger.exhausted {
                        report.removed.push(id.clone());
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::error!(schedule = %id, %error, "a result neither delivered nor kept yet: it stays stored");
                }
            }
        }
        Ok(())
    }

    /// Delivers or parks `outcome`, how the run of `id` ended, when it has
    /// no record to wait in: a hook's, or a schedule's cancelled while its
    /// run ran. An answer that can't go out while paused is parked, and kept
    /// in memory until it is, so one there's no room for isn't lost.
    fn hand_over<S: Store, L, D: Delivery>(
        &mut self,
        id: &str,
        outcome: &Outcome,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let Some(active) = self.active.get(id) else {
            return;
        };
        if outcome.stopped_by_owner() {
            tracing::info!(%id, "its owner stopped this run, or removed what it was for: nothing of it is delivered");
            self.active.remove(id);
            report.stopped.push(id.to_owned());
            return;
        }
        if nothing_said(outcome, active.script) {
            self.active.remove(id);
            return;
        }
        if let Outcome::Output { text, .. } = outcome {
            if answers_wait(services) {
                let parked = Parked {
                    schedule_id: id.to_owned(),
                    channel: active.channel.clone(),
                    text: under_its_chat(active.asked_in.as_ref(), text),
                    due: active.due.as_second(),
                    reason: String::from(PAUSED_BEFORE_DELIVERY),
                };
                if let Err(error) = services.store.park(&parked) {
                    tracing::error!(schedule = %id, %error, "an answer that came while paused not parked yet: kept, and tried again");
                    return;
                }
                report.parked.push(id.to_owned());
                self.active.remove(id);
                return;
            }
        }
        let known = self.too_large.get_mut(id);
        deliver_now(id, active, outcome, (known, now), services, report);
        self.active.remove(id);
    }

    fn fire<S: Store, L: Launcher<Run = R>, D: Delivery>(
        &mut self,
        schedule: &Schedule,
        due: Timestamp,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let id = schedule.id.clone();
        let Ok(timing) = Timing::parse(&schedule.when) else {
            // Its timezone left the system database, say. It can never
            // be evaluated again: remove it, loudly.
            tracing::error!(schedule = %id, "schedule no longer evaluable: removed");
            let _ = services.store.remove(&id);
            report.removed.push(id);
            return;
        };
        // Resume the cadence from now: never once per missed occurrence.
        // A one-shot has no fire after its own, and is exhausted.
        let next = timing.next_after(now).map(Timestamp::as_second);
        let revision = schedule.ledger.revision;
        let last = schedule.ledger.occurrence.as_ref();
        if last.is_some_and(|fire| fire.state.is_held()) {
            tracing::warn!(schedule = %id, "its last fire's outcome is unknown, or its run was stopped for a secret: this fire is held until the owner resolves or retries it");
            if let Err(error) = services
                .store
                .skip_due(&id, revision, due.as_second(), next)
            {
                tracing::error!(schedule = %id, %error, "a held fire's cadence not moved on");
            }
            report.held.push(id);
            return;
        }
        let running = matches!(
            schedule.ledger.occurrence,
            Some(Occurrence {
                state: OccurrenceState::Claimed | OccurrenceState::Running,
                ..
            })
        );
        if running || self.active.contains_key(&id) {
            tracing::warn!(schedule = %id, "previous run still active: fire skipped");
            if let Err(error) = services
                .store
                .skip_due(&id, revision, due.as_second(), next)
            {
                tracing::error!(schedule = %id, %error, "a skipped fire's cadence not moved on");
            }
            report.skipped.push(id);
            return;
        }
        let missed = now.as_second() >= due.as_second().saturating_add(MISSED_GRACE_SECS);
        match services
            .store
            .claim_due(&id, revision, due.as_second(), next, missed)
        {
            Ok(Claim::Claimed) => self.start(
                &Start {
                    id: &id,
                    task: &schedule.task,
                    grants: &schedule.grants,
                    channel: &schedule.channel,
                    due,
                    missed,
                    depth: schedule.depth,
                    event: None,
                    space: schedule.space.as_deref(),
                    feed: schedule.feed.as_ref(),
                    script: schedule.script.as_ref(),
                    kind: Kind::Schedule,
                    keeps_running: schedule.keeps_running,
                    asked_in: schedule.asked_in.as_ref(),
                    retried: schedule.ledger.retried,
                    schedule: Some(schedule),
                },
                now,
                services,
                report,
            ),
            Ok(Claim::NotDue) => {}
            Ok(Claim::Full) => {
                tracing::error!(schedule = %id, "its last result still waits to be delivered or kept: this fire is refused");
                report.refused.push(id);
            }
            Err(error) => {
                tracing::error!(schedule = %id, %error, "the fire's claim failed, and may have landed: nothing launched until the next tick settles it");
                let unsettled = Unsettled {
                    due,
                    missed,
                    retried: schedule.ledger.retried,
                    pauses: services.pauses,
                };
                self.uncertain.insert(id, unsettled);
            }
        }
    }

    /// Settles each claim whose write failed (WO-025): writes it again.
    /// One that landed is then durable, and its run is launched, once; one
    /// that didn't land, or whose schedule is gone, is forgotten; one
    /// whose write fails again stays uncertain, and nothing is launched.
    fn settle<S: Store, L: Launcher<Run = R>, D: Delivery>(
        &mut self,
        schedules: &[Schedule],
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        for (id, unsettled) in std::mem::take(&mut self.uncertain) {
            let Unsettled {
                due,
                missed,
                retried,
                pauses,
            } = unsettled;
            if pauses != services.pauses {
                // Paused since, and maybe resumed: it's the pause's.
                self.settle_as_paused(id, unsettled, services, report);
                continue;
            }
            let Some(schedule) = schedules.iter().find(|schedule| schedule.id == id) else {
                continue;
            };
            if services.paused == Pause::Away && !schedule.keeps_running {
                // Away, only what keeps running starts, a settled claim
                // included.
                self.settle_as_paused(id, unsettled, services, report);
                continue;
            }
            if services.model != ModelHold::Off && self.waits_out_a_refusal(schedule, retried) {
                // Its model can't be called: it's due again if it landed, and
                // waits with the rest.
                if let Err(error) = services.store.put_back(&id, due.as_second(), retried) {
                    tracing::error!(schedule = %id, %error, "a failed claim could not be taken back: still nothing launched");
                    self.uncertain.insert(id, unsettled);
                }
                continue;
            }
            match services
                .store
                .record(&id, due.as_second(), OccurrenceState::Claimed)
            {
                Ok(true) => {
                    self.start(
                        &Start {
                            id: &id,
                            task: &schedule.task,
                            grants: &schedule.grants,
                            channel: &schedule.channel,
                            due,
                            missed,
                            depth: schedule.depth,
                            event: None,
                            space: schedule.space.as_deref(),
                            feed: schedule.feed.as_ref(),
                            script: schedule.script.as_ref(),
                            kind: Kind::Schedule,
                            keeps_running: schedule.keeps_running,
                            asked_in: schedule.asked_in.as_ref(),
                            retried,
                            schedule: Some(schedule),
                        },
                        now,
                        services,
                        report,
                    );
                    let before = self.waiting.remove(&id);
                    tell_waited(&Waiter::of(schedule), before, now, services, report);
                }
                Ok(false) => {
                    tracing::warn!(schedule = %id, "a failed claim did not land: the fire is claimed afresh");
                }
                Err(error) => {
                    tracing::error!(schedule = %id, %error, "a failed claim could not be settled: still nothing launched");
                    self.uncertain.insert(id, unsettled);
                }
            }
        }
    }

    /// Paused, settles each claim that may have landed as the pause's
    /// (WO-070): see [`settle_as_paused`](Self::settle_as_paused).
    fn settle_paused<S: Store, L, D: Delivery>(
        &mut self,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        for (id, unsettled) in std::mem::take(&mut self.uncertain) {
            self.settle_as_paused(id, unsettled, services, report);
        }
    }

    /// Settles `id`'s claim that may have landed, `unsettled`, as the
    /// pause's (WO-070): its fire, if it landed, is kept as one the pause
    /// kept from starting, so it never launches once the pause is lifted.
    /// One whose write fails again stays unsettled, and nothing launches.
    fn settle_as_paused<S: Store, L, D: Delivery>(
        &mut self,
        id: String,
        unsettled: Unsettled,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let due = unsettled.due;
        let outcome = Outcome::Failed {
            reason: String::from(PAUSED_BEFORE_START),
            ending: Some(Ending::Paused),
        };
        match services
            .store
            .record(&id, due.as_second(), OccurrenceState::Finished { outcome })
        {
            Ok(true) => {
                tracing::warn!(schedule = %id, "a claim that landed as Hatchling was paused: kept as stopped by the pause, never launched");
                report.paused.push(id);
            }
            Ok(false) => {
                tracing::warn!(schedule = %id, "a failed claim did not land: nothing to settle");
            }
            Err(error) => {
                tracing::error!(schedule = %id, %error, "a failed claim could not be settled as the pause's: still nothing launched");
                self.uncertain.insert(id, unsettled);
            }
        }
    }

    /// Starts one run of a schedule or hook at `now`: skipped while its previous
    /// run is active, with the grants the creator still holds. A schedule
    /// run starts only on a committed claim; one that can't start is
    /// recorded as such, and parked from the store.
    fn start<S: Store, L: Launcher<Run = R>, D: Delivery>(
        &mut self,
        start: &Start<'_>,
        now: Timestamp,
        services: &Services<'_, S, L, D>,
        report: &mut TickReport,
    ) {
        let id = start.id.to_owned();
        if self.active.contains_key(&id) {
            tracing::warn!(schedule = %id, "previous run still active: fire skipped");
            report.skipped.push(id);
            return;
        }
        let (grants, revoked) = effective_grants(start.grants, services.held);
        for grant in revoked {
            tracing::warn!(schedule = %id, ?grant, "revoked grant withheld from the run");
            report.revoked.push((id.clone(), grant));
        }
        let request = RunRequest {
            schedule_id: id.clone(),
            task: start.task.to_owned(),
            grants,
            due: start.due,
            missed: start.missed,
            channel: start.channel.to_owned(),
            depth: start.depth,
            event: start.event.clone(),
            space: start.space.map(str::to_owned),
            feed: start.feed.cloned(),
            chat: false,
            side: start.asked_in.map(|asked| asked.chat_id.clone()),
            by: TaskBy::of(start.schedule),
            keeps_running: start.keeps_running,
            history: Vec::new(),
            earlier: Vec::new(),
            records: Vec::new(),
            schedules_said: Vec::new(),
            past: Past::of(start.asked_in),
        };
        // It has its turn: one they retry after this starts again.
        self.refused.remove(&id);
        let last_try = start.script.is_none() && self.on_its_last_try(&id, now);
        let launched = match start.script {
            Some(script) => services.launcher.launch_script(request, script),
            None if last_try => services.launcher.launch_last(request),
            None => services.launcher.launch(request),
        };
        let (run, ended) = match launched {
            Ok(run) => {
                if start.kind == Kind::Schedule {
                    let running =
                        services
                            .store
                            .record(&id, start.due.as_second(), OccurrenceState::Running);
                    if let Err(error) = running {
                        tracing::error!(schedule = %id, %error, "a started run not recorded as running");
                    }
                }
                report.launched.push((id.clone(), start.missed));
                (Some(run), None)
            }
            Err(failure) => {
                tracing::error!(schedule = %id, %failure, "scheduled run did not start");
                (None, Some(Outcome::NotStarted { reason: failure }))
            }
        };
        self.active.insert(
            id,
            Active {
                run,
                channel: start.channel.to_owned(),
                due: start.due,
                kind: start.kind,
                asked_in: start.asked_in.cloned(),
                script: start.script.is_some(),
                ended,
                event: start.event.clone(),
                retried: start.retried,
                attempt: Attempt::started(last_try),
                plan: start.schedule.filter(|_| last_try).map(Plan::of),
            },
        );
        // A run that didn't start is stored, or for a hook parked, now.
        if self.active.values().any(|active| active.run.is_none()) {
            self.store_ended(now, services, report);
        }
    }
}

/// A run that started, as its wait for memory is told of.
struct Waiter<'a> {
    id: &'a str,
    channel: &'a str,
    /// The owner's own words for it, when there are any.
    task: Option<&'a str>,
    /// The side chat it was asked in, when it was in one.
    asked_in: Option<&'a AskedIn>,
}

impl<'a> Waiter<'a> {
    /// The run of `schedule`.
    fn of(schedule: &'a Schedule) -> Self {
        Self {
            id: &schedule.id,
            channel: &schedule.channel,
            task: schedule.task_shown.then_some(schedule.called()),
            asked_in: schedule.asked_in.as_ref(),
        }
    }
}

/// Tells the person that `run`, if it did start now, waited for memory:
/// `before`, as of the last look. A short wait goes untold.
fn tell_waited<S, L, D: Delivery>(
    run: &Waiter<'_>,
    before: Option<Waited>,
    now: Timestamp,
    services: &Services<'_, S, L, D>,
    report: &TickReport,
) {
    let told = before.and_then(|before| before.at(now.as_second()).told_minutes());
    let started = report
        .launched
        .last()
        .is_some_and(|(last, _)| last == run.id);
    let send = ScheduleGrant::ChannelSend {
        channel: run.channel.to_owned(),
    };
    let Some(minutes) = told.filter(|_| started && services.held.contains(&send)) else {
        return;
    };
    let notice = WaitNotice {
        task: run.task.map(str::to_owned),
        minutes,
        still_low: services.memory_low,
        asked_in: run.asked_in.cloned(),
    };
    if let Err(error) = services.delivery.notify_waited(run.channel, &notice) {
        tracing::warn!(id = %run.id, %error, "a run's wait for memory wasn't told");
    }
}

/// Notes for each run of `schedules` still in hand which chat its schedule
/// was asked in, as it's called now: the owner may rename or delete it
/// meanwhile.
fn follow_chats<R>(active: &mut HashMap<String, Active<R>>, schedules: &[Schedule]) {
    for schedule in schedules {
        if let Some(run) = active.get_mut(&schedule.id) {
            run.asked_in.clone_from(&schedule.asked_in);
        }
    }
}

/// Whether no run's answer may go out now: the owner's pause was on as the
/// tick began, or they've paused since. Asked as each is about to go, since
/// a tick can be long.
fn answers_wait<S, L, D: Delivery>(services: &Services<'_, S, L, D>) -> bool {
    services.paused == Pause::On || services.delivery.paused()
}

/// Whether `outcome` is a run the owner's pause stopped (WO-070).
const fn paused(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Failed {
            ending: Some(Ending::Paused),
            ..
        }
    )
}

/// Whether `outcome` is a run whose model's provider turned it away, for the
/// key or as its calls are used up, before it did anything (#1444).
const fn refused_unstarted(outcome: &Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Failed {
            ending: Some(Ending::KeyRefused { acted: false } | Ending::CallsUsedUp { .. }),
            ..
        }
    )
}

/// What's kept of a run that was turned away on its last try, before how
/// many times it was tried.
const TRIED: &str = "It was tried ";

/// What's kept after that ([`TRIED`]).
const TURNED_AWAY: &str =
    " times, and its calls were turned away each time: a limit on them was used up.";

/// What's kept of one that was turned away on its last try as the one before
/// it was, and wasn't put back in between.
const TURNED_AWAY_AGAIN: &str =
    "It was tried again, and its calls were turned away again: a limit on them was used up.";

/// What a run comes to that was turned away on its last try, `tried` times in
/// all (#1444). It's stored as its agent would say it: a server that's busy.
/// How often is in what's kept for the owner, and read from there
/// ([`tries`]): a record has no other place for it that an older Hatchling
/// knows.
fn turned_away_each_time(tried: u32) -> Outcome {
    let busy = hatchling_core::run_failure::RunFailure::ModelBusy.code();
    let reason = if tried == 1 {
        String::from(TURNED_AWAY_AGAIN)
    } else {
        format!("{TRIED}{tried}{TURNED_AWAY}")
    };
    Outcome::Failed {
        reason,
        ending: Some(Ending::Exited(i32::from(busy))),
    }
}

/// How many times the run that came to `outcome` was tried, when it was
/// turned away each time ([`turned_away_each_time`]): once, when it wasn't put
/// back since the last try before it was turned away.
fn tries(outcome: &Outcome) -> Option<u32> {
    let Outcome::Failed { reason, .. } = outcome else {
        return None;
    };
    tried(reason)
}

/// The same, of the `reason` it failed for.
fn tried(reason: &str) -> Option<u32> {
    if reason == TURNED_AWAY_AGAIN {
        return Some(1);
    }
    let tried = reason.strip_prefix(TRIED)?.strip_suffix(TURNED_AWAY)?;
    tried.parse().ok()
}

/// Why the result of a run that failed is parked.
const RUN_FAILED: &str = "the run failed";

/// Keeps a stopped run's result, `parked`, for the owner, then holds its
/// fire of `id` due at `due` ([`OccurrenceState::Stopped`]): only the owner
/// resolves it, so its schedule doesn't fire again, and a one-shot stays
/// until they do. Kept first: a stop between never loses it, and the next try
/// doesn't keep it again ([`Store::park`]). Returns whether that fire was still the schedule's.
fn hold_stopped<S: Store>(
    store: &S,
    id: &str,
    due: i64,
    parked: Option<&Parked>,
) -> Result<bool, S::Error> {
    if let Some(parked) = parked {
        store.park(parked)?;
    }
    store.record(id, due, OccurrenceState::Stopped { started: true })
}

/// Lets go of `schedule`'s fire due at `due`, whose run its owner stopped
/// (#1584): nothing of it is delivered, told or kept, and its schedule fires
/// at its next time. One the store can't let go of yet stays as it is, and is
/// tried again.
fn let_go_of_stopped<S: Store>(schedule: &Schedule, due: i64, store: &S, report: &mut TickReport) {
    let id = &schedule.id;
    match store.resolve(id, due, None) {
        Ok(true) => {
            tracing::info!(schedule = %id, "its owner stopped this run: nothing of it is delivered");
            report.stopped.push(id.clone());
            // Said again when the store couldn't let go of it at first: only
            // now does its schedule say that it was stopped.
            if !report.ended.contains(id) {
                report.ended.push(id.clone());
            }
            if schedule.ledger.exhausted {
                report.removed.push(id.clone());
            }
        }
        Ok(false) => {}
        Err(error) => {
            tracing::error!(schedule = %id, %error, "a run its owner stopped not let go of yet: it stays stored");
        }
    }
}

/// What [`tell_failed`] tells of.
#[derive(Clone, Copy)]
struct Notice<'a> {
    /// What the run was started for.
    id: &'a str,
    /// What it came to.
    outcome: &'a Outcome,
    /// Where it's told.
    channel: &'a str,
    /// The owner's own words for it, when there are any.
    task: Option<&'a str>,
    /// [`FailureNotice::last`].
    last: bool,
    /// The side chat it was asked in, when it was in one.
    asked_in: Option<&'a AskedIn>,
}

/// What came of telling the person that a run failed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Telling {
    /// The notice went out.
    Told,
    /// It didn't, or there was none to give: what's kept is all there is.
    NotOut,
    /// They know: they were told of one like it less than a day ago, so it
    /// isn't kept either.
    Known,
}

/// [`tell_failed`], but for a run turned away on its last try as the one
/// before it was: its owner heard of that `known` one a day ago at the least,
/// or isn't told at `now`.
fn tell_failed_daily<S, L, D: Delivery>(
    notice: &Notice<'_>,
    known: Option<&mut TooLarge>,
    now: Timestamp,
    services: &Services<'_, S, L, D>,
) -> Telling {
    let now = now.as_second();
    let known = known.filter(|_| tries(notice.outcome).is_some());
    if known.as_ref().is_some_and(|known| known.heard.lately(now)) {
        tracing::info!(id = %notice.id, "turned away again: its owner was told of it less than a day ago, so it isn't kept");
        return Telling::Known;
    }
    if !tell_failed(notice, services) {
        return Telling::NotOut;
    }
    if let Some(known) = known {
        known.heard.told(now);
    }
    Telling::Told
}

/// Tells the person that a run failed, or didn't start, as `notice` says: no
/// scheduled run fails silently, but for one turned away again less than a day
/// after they were told of that ([`tell_failed_daily`]). An output isn't told
/// of: it's delivered. Returns whether the notice went out.
fn tell_failed<S, L, D: Delivery>(notice: &Notice<'_>, services: &Services<'_, S, L, D>) -> bool {
    let Notice {
        id,
        outcome,
        channel,
        task,
        last,
        asked_in,
    } = *notice;
    let (started, ending) = match outcome {
        // A claim the pause settled never started (WO-070).
        Outcome::Failed { reason, ending } => (reason != PAUSED_BEFORE_START, *ending),
        Outcome::NotStarted { .. } => (false, None),
        Outcome::Output { .. } => return false,
    };
    let send = ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    };
    // A run stopped for a secret is told of whatever it could post: it
    // isn't the run's words, and the owner has to hear of it.
    if !services.held.contains(&send) && !outcome.stopped_for_a_secret() {
        return false;
    }
    let notice = FailureNotice {
        schedule_id: id.to_owned(),
        task: task.map(str::to_owned),
        started,
        ending,
        asked_in: asked_in.cloned(),
        lost_script: matches!(outcome, Outcome::NotStarted { reason } if reason == LOST_SCRIPT),
        tries: tries(outcome),
        last,
    };
    let told = services.delivery.notify_failure(channel, &notice);
    if let Err(error) = &told {
        tracing::warn!(schedule = %notice.schedule_id, %error, "a failed run's notice wasn't delivered");
    }
    told.is_ok()
}

/// `text`, the answer of a run asked for in the side chat `asked_in`, when it
/// was in one, as it's kept for the owner ([`AskedIn::told`]). Where it's
/// delivered, the delivery says which chat it's of, or brings that back.
fn under_its_chat(asked_in: Option<&AskedIn>, text: &str) -> String {
    asked_in.map_or_else(|| text.to_owned(), |asked| asked.told(text))
}

/// Whether what `schedule`'s fire of `due` came to still waits to be told.
fn waits_to_be_told(schedule: &Schedule, due: i64) -> bool {
    let fire = schedule.ledger.occurrence.as_ref();
    fire.is_some_and(|fire| {
        fire.due == due && matches!(fire.state, OccurrenceState::Finished { .. })
    })
}

/// Whether `outcome` is that of a `script` which printed nothing and ended
/// well (WO-079): then there's nothing to say, and nothing is posted.
fn nothing_said(outcome: &Outcome, script: bool) -> bool {
    matches!(outcome, Outcome::Output { text, .. } if script && text.is_empty())
}

/// What becomes of `outcome`, a script's if `is_printed`: `None` once delivered
/// on `channel`, where it was `asked_in`, or the record to park it under. A failure is always kept, and
/// [`tell_failed`] tells the person of it: one that isn't told of, as they know of it already
/// ([`Telling::Known`]), isn't kept either, and never comes here.
fn undelivered<S, L, D: Delivery>(
    outcome: &Outcome,
    (channel, asked_in, is_printed): (&str, Option<&AskedIn>, bool),
    services: &Services<'_, S, L, D>,
    parked: &impl Fn(&str, String) -> Parked,
) -> Option<Parked> {
    match outcome {
        Outcome::Failed { reason, .. } if reason != PAUSED_BEFORE_START => {
            Some(parked(reason, String::from(RUN_FAILED)))
        }
        Outcome::Failed { reason, .. } | Outcome::NotStarted { reason } => {
            Some(parked(reason, String::from("the run did not start")))
        }
        Outcome::Output { text, run } => {
            let send = ScheduleGrant::ChannelSend {
                channel: channel.to_owned(),
            };
            if services.held.contains(&send) {
                let to = (channel, asked_in, is_printed);
                deliver_with_retry(services.delivery, to, text, run.as_deref())
                    .err()
                    .map(|error| {
                        let text = under_its_chat(asked_in, text);
                        parked(&text, format!("delivery failed twice: {error}"))
                    })
            } else {
                Some(parked(
                    &under_its_chat(asked_in, text),
                    String::from("channel-send was revoked before delivery"),
                ))
            }
        }
    }
}

/// Delivers, or parks, a result that has no record to wait in: a hook's,
/// or a schedule's cancelled while its run ran, at `now`: `known` is what's
/// known of it when its last try before was turned away.
fn deliver_now<R, S: Store, L, D: Delivery>(
    id: &str,
    active: &Active<R>,
    outcome: &Outcome,
    (known, now): (Option<&mut TooLarge>, Timestamp),
    services: &Services<'_, S, L, D>,
    report: &mut TickReport,
) {
    let parked = |text: &str, reason: String| Parked {
        schedule_id: id.to_owned(),
        channel: active.channel.clone(),
        text: text.to_owned(),
        due: active.due.as_second(),
        reason,
    };
    let notice = Notice {
        id,
        outcome,
        channel: &active.channel,
        task: None,
        last: false,
        asked_in: active.asked_in.as_ref(),
    };
    if tell_failed_daily(&notice, known, now, services) == Telling::Known {
        report.failed_again.push(id.to_owned());
        return;
    }
    match undelivered(
        outcome,
        (&active.channel, active.asked_in.as_ref(), active.script),
        services,
        &parked,
    ) {
        None => report.delivered.push(id.to_owned()),
        Some(parked) => {
            tracing::warn!(schedule = %id, reason = %parked.reason, "scheduled result parked");
            if let Err(error) = services.store.park(&parked) {
                tracing::error!(schedule = %id, %error, "parking a result failed");
            }
            report.parked.push(id.to_owned());
        }
    }
}

/// Whether an event observed outside the dispatcher is one the broker
/// can vouch for: a message on a channel it authenticates. A finished
/// run is never one: only the dispatcher asserts that, from its own
/// state.
fn authenticated(event: &HookSource, channels: &BTreeSet<String>) -> bool {
    match event {
        HookSource::ChannelMessage { channel } => channels.contains(channel),
        HookSource::ScheduleRunFinished { .. } => false,
    }
}

/// Delivers `text`, the output of the run in cell `run` when it ran in
/// one, or what a script printed if `is_printed`, retrying once after a logged
/// failure.
fn deliver_with_retry<D: Delivery>(
    delivery: &D,
    (channel, asked_in, is_printed): (&str, Option<&AskedIn>, bool),
    text: &str,
    run: Option<&str>,
) -> Result<(), String> {
    let deliver = || {
        if is_printed {
            delivery.deliver_printed(channel, text, asked_in)
        } else {
            delivery.deliver_scheduled(channel, text, run, asked_in)
        }
    };
    match deliver() {
        Ok(_) => Ok(()),
        Err(first) => {
            tracing::warn!(channel, error = %first, "scheduled delivery failed; retrying once");
            deliver().map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A run goes by whether its chat was separate as it was asked for, and one
    /// of a side chat that isn't known for (#1494) says so. The main chat never
    /// is.
    #[test]
    fn what_was_asked_in_a_chat_is_of_its_time() {
        let past = |apart| {
            Past::of(Some(&AskedIn {
                chat_id: String::from("chat-1"),
                deleted: None,
                apart,
                back: None,
            }))
        };
        assert_eq!(past(Some(true)), Past::Apart);
        assert_eq!(past(Some(false)), Past::Shared);
        assert_eq!(past(None), Past::Unknown);
        assert_eq!(Past::of(None), Past::Shared);
    }

    /// A store that holds nothing and keeps what is parked.
    #[derive(Default)]
    struct Nothing(RefCell<Vec<Parked>>);

    impl Store for Nothing {
        type Error = String;

        fn load(&self) -> Result<Vec<Schedule>, String> {
            Ok(Vec::new())
        }

        fn claim_due(
            &self,
            _id: &str,
            _revision: u64,
            _due: i64,
            _next_due: Option<i64>,
            _missed: bool,
        ) -> Result<Claim, String> {
            Ok(Claim::NotDue)
        }

        fn skip_due(
            &self,
            _id: &str,
            _revision: u64,
            _due: i64,
            _next_due: Option<i64>,
        ) -> Result<bool, String> {
            Ok(false)
        }

        fn record(&self, _id: &str, _due: i64, _state: OccurrenceState) -> Result<bool, String> {
            Ok(true)
        }

        fn resolve(&self, _id: &str, _due: i64, _parked: Option<&Parked>) -> Result<bool, String> {
            Ok(true)
        }

        fn put_back(&self, _id: &str, _due: i64, _retried: bool) -> Result<bool, String> {
            Ok(false)
        }

        fn hold_in_flight(&self, _of: Option<&[String]>) -> Result<InFlight, String> {
            Ok(InFlight::default())
        }

        fn hold_hook(&self, _id: &str) -> Result<bool, String> {
            Ok(false)
        }

        fn remove(&self, _id: &str) -> Result<bool, String> {
            Ok(true)
        }

        fn hooks(&self) -> Result<Vec<Hook>, String> {
            Ok(Vec::new())
        }

        fn park(&self, parked: &Parked) -> Result<(), String> {
            self.0.borrow_mut().push(parked.clone());
            Ok(())
        }
    }

    /// A run that never ends.
    struct Running;

    impl Run for Running {
        fn poll(&mut self) -> Option<Result<String, String>> {
            None
        }
    }

    /// A launcher that keeps what it was asked to start.
    #[derive(Default)]
    struct Asked(RefCell<Vec<RunRequest>>);

    impl Launcher for Asked {
        type Run = Running;

        fn launch(&self, request: RunRequest) -> Result<Running, String> {
            self.0.borrow_mut().push(request);
            Ok(Running)
        }
    }

    struct Nowhere;

    impl Delivery for Nowhere {
        fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
            Ok(())
        }
    }

    /// Delivers everything, and says nothing more.
    struct Plain;

    impl Delivery for Plain {
        fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
            Ok(())
        }
    }

    /// Records each failure it's told of.
    #[derive(Default)]
    struct Told(RefCell<Vec<(String, FailureNotice)>>);

    impl Delivery for Told {
        fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
            Ok(())
        }

        fn notify_failure(&self, channel: &str, failure: &FailureNotice) -> Result<(), String> {
            self.0
                .borrow_mut()
                .push((channel.to_owned(), failure.clone()));
            Ok(())
        }
    }

    /// Refuses everything.
    struct Closed;

    impl Delivery for Closed {
        fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
            Err(String::from("closed"))
        }
    }

    /// By default, an answer is kept once the person was shown it as
    /// written, and not when they weren't or can't be known to have been.
    #[test]
    fn an_answer_is_kept_only_as_shown() {
        struct Shows(Result<bool, String>);
        impl Delivery for Shows {
            fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
                Err(String::from("plain delivery isn't used for an answer"))
            }

            fn deliver_verbatim(&self, _channel: &str, _text: &str) -> Result<bool, String> {
                self.0.clone()
            }
        }
        for (shown, times) in [(Ok(true), 1), (Ok(false), 0), (Err(String::from("no")), 0)] {
            let mut kept = 0;
            let delivered =
                Shows(shown.clone()).deliver_kept("local", "hi", None, false, &mut || kept += 1);
            assert_eq!((delivered, kept), (shown.clone(), times));
            // And a schedule's says the same, wherever it was asked.
            let side = AskedIn {
                chat_id: String::from("chat-1"),
                deleted: None,
                apart: None,
                back: None,
            };
            for asked in [None, Some(&side)] {
                let delivered = Shows(shown.clone()).deliver_scheduled("local", "hi", None, asked);
                assert_eq!(delivered, shown);
            }
        }
    }

    /// By default, a run names no cell and no ending; an answer is
    /// delivered as plain text, and a notice as any delivery, failures and
    /// all.
    #[test]
    fn the_defaults_name_nothing_and_deliver_as_plain_text() {
        struct Quiet;
        impl Run for Quiet {
            fn poll(&mut self) -> Option<Result<String, String>> {
                None
            }
        }
        assert_eq!(Quiet.cell_id(), None);
        assert_eq!(Quiet.ending(), None);
        assert_eq!(
            Plain.deliver_answer("local", "hi", Some("run-1"), true),
            Ok(false)
        );
        assert_eq!(
            Closed.deliver_answer("local", "hi", None, false),
            Err(String::from("closed"))
        );
        assert_eq!(Plain.deliver_notice("local", "hi"), Ok(()));
        assert_eq!(
            Closed.deliver_notice("local", "hi"),
            Err(String::from("closed"))
        );
    }

    /// WO-026: a delivery path that can't tell what the person was shown
    /// never claims they saw the text itself.
    #[test]
    fn a_delivery_that_cant_tell_never_says_the_text_was_shown() {
        assert_eq!(Plain.deliver_verbatim("local", "hi"), Ok(false));
        assert_eq!(
            Closed.deliver_verbatim("local", "hi"),
            Err(String::from("closed"))
        );
    }

    #[test]
    fn a_started_run_is_asked_for_as_scheduled_work_never_a_chat_turn() {
        let (store, launcher) = (Nothing::default(), Asked::default());
        let (held, authenticated) = (BTreeSet::new(), BTreeSet::new());
        let services = Services {
            store: &store,
            launcher: &launcher,
            delivery: &Nowhere,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let mut dispatcher = Dispatcher::<Running>::default();
        let mut report = TickReport::default();
        let due = Timestamp::from_second(1_790_000_000).unwrap();
        let aside = AskedIn {
            chat_id: String::from("chat-1"),
            deleted: None,
            apart: Some(true),
            back: None,
        };
        let start = Start {
            id: "sch-1",
            task: "tidy the inbox",
            grants: &[],
            channel: "local",
            due,
            missed: true,
            depth: 2,
            event: None,
            space: Some("garden"),
            feed: None,
            script: None,
            kind: Kind::Schedule,
            keeps_running: true,
            asked_in: Some(&aside),
            retried: false,
            schedule: None,
        };
        dispatcher.start(&start, due, &services, &mut report);
        let asked = launcher.0.borrow();
        let request = asked.first().unwrap();
        assert_eq!(
            (
                request.schedule_id.as_str(),
                request.task.as_str(),
                request.channel.as_str()
            ),
            ("sch-1", "tidy the inbox", "local")
        );
        assert_eq!((request.due, request.missed, request.depth), (due, true, 2));
        assert_eq!(request.space.as_deref(), Some("garden"));
        assert!(request.keeps_running, "the away pause spares it");
        assert_eq!(
            request.side.as_deref(),
            Some("chat-1"),
            "where it was asked"
        );
        assert!(
            !request.chat,
            "scheduled work speaks with the worker's prompt"
        );
        assert_eq!(request.past, Past::Apart, "of when it was asked");
        assert_eq!(report.launched, [(String::from("sch-1"), true)]);
        assert_eq!(dispatcher.active(), 1);
        // Known from the start: the store may not be read again before it ends.
        let kept = dispatcher.active.get("sch-1").unwrap();
        assert_eq!(kept.asked_in.as_ref(), Some(&aside));
        drop(asked);
        // A second start while it runs is skipped, not launched again.
        dispatcher.start(&start, due, &services, &mut report);
        assert_eq!(launcher.0.borrow().len(), 1);
        assert_eq!(report.skipped, [String::from("sch-1")]);
    }

    /// A store of one schedule at most, for the dispatcher's parts.
    #[derive(Default)]
    struct One {
        schedule: RefCell<Option<Schedule>>,
        parked: RefCell<Vec<Parked>>,
        /// Whether every change fails.
        broken: bool,
    }

    impl Store for One {
        type Error = String;

        fn load(&self) -> Result<Vec<Schedule>, String> {
            Ok(self.schedule.borrow().iter().cloned().collect())
        }

        fn claim_due(
            &self,
            _id: &str,
            _revision: u64,
            due: i64,
            next_due: Option<i64>,
            missed: bool,
        ) -> Result<Claim, String> {
            if self.broken {
                return Err(String::from("broken"));
            }
            let mut held = self.schedule.borrow_mut();
            let Some(stored) = held.as_mut() else {
                return Ok(Claim::NotDue);
            };
            stored.ledger.occurrence = Some(Occurrence {
                due,
                missed,
                state: OccurrenceState::Claimed,
            });
            match next_due {
                Some(next) => stored.next_due = next,
                None => stored.ledger.exhausted = true,
            }
            Ok(Claim::Claimed)
        }

        fn skip_due(
            &self,
            _id: &str,
            _revision: u64,
            _due: i64,
            next_due: Option<i64>,
        ) -> Result<bool, String> {
            let mut held = self.schedule.borrow_mut();
            if let (Some(stored), Some(next)) = (held.as_mut(), next_due) {
                stored.next_due = next;
            }
            Ok(true)
        }

        fn record(&self, _id: &str, _due: i64, state: OccurrenceState) -> Result<bool, String> {
            if self.broken {
                return Err(String::from("broken"));
            }
            let mut held = self.schedule.borrow_mut();
            let Some(fire) = held
                .as_mut()
                .and_then(|stored| stored.ledger.occurrence.as_mut())
            else {
                return Ok(false);
            };
            let held = matches!(
                fire.state,
                OccurrenceState::Unknown { .. } | OccurrenceState::Stopped { .. }
            );
            if held && !matches!(state, OccurrenceState::Stopped { .. }) {
                return Ok(false);
            }
            fire.state = state;
            Ok(true)
        }

        fn resolve(&self, _id: &str, _due: i64, parked: Option<&Parked>) -> Result<bool, String> {
            if let Some(parked) = parked {
                self.parked.borrow_mut().push(parked.clone());
            }
            let mut held = self.schedule.borrow_mut();
            if let Some(stored) = held.as_mut() {
                stored.ledger.occurrence = None;
            }
            Ok(true)
        }

        fn put_back(&self, _id: &str, due: i64, retried: bool) -> Result<bool, String> {
            if self.broken {
                return Err(String::from("broken"));
            }
            let mut held = self.schedule.borrow_mut();
            let Some(stored) = held.as_mut() else {
                return Ok(false);
            };
            stored.ledger.exhausted = false;
            stored.ledger.retried = retried;
            stored.next_due = due;
            Ok(stored.ledger.occurrence.take().is_some())
        }

        fn hold_in_flight(&self, _of: Option<&[String]>) -> Result<InFlight, String> {
            let mut held = self.schedule.borrow_mut();
            let Some(stored) = held.as_mut() else {
                return Ok(InFlight::default());
            };
            let Some(fire) = stored.ledger.occurrence.as_mut() else {
                return Ok(InFlight::default());
            };
            let started = match fire.state {
                OccurrenceState::Claimed => false,
                OccurrenceState::Running => true,
                OccurrenceState::Finished { .. }
                | OccurrenceState::Unknown { .. }
                | OccurrenceState::Stopped { .. } => {
                    return Ok(InFlight::default());
                }
            };
            fire.state = OccurrenceState::Unknown { started };
            Ok(InFlight {
                held: vec![stored.id.clone()],
                left: Vec::new(),
            })
        }

        fn hold_hook(&self, _id: &str) -> Result<bool, String> {
            Ok(false)
        }

        fn remove(&self, _id: &str) -> Result<bool, String> {
            Ok(self.schedule.borrow_mut().take().is_some())
        }

        fn hooks(&self) -> Result<Vec<Hook>, String> {
            Ok(Vec::new())
        }

        fn park(&self, parked: &Parked) -> Result<(), String> {
            if self.broken {
                return Err(String::from("broken"));
            }
            self.parked.borrow_mut().push(parked.clone());
            Ok(())
        }
    }

    /// A run that has ended with `outcome`.
    struct Done(Option<Result<String, String>>);

    impl Run for Done {
        fn poll(&mut self) -> Option<Result<String, String>> {
            self.0.take()
        }
    }

    /// Starts a run that ends at once with "done".
    struct Quick;

    impl Launcher for Quick {
        type Run = Done;

        fn launch(&self, _request: RunRequest) -> Result<Done, String> {
            Ok(Done(Some(Ok(String::from("done")))))
        }
    }

    fn due_at() -> Timestamp {
        Timestamp::from_second(1_790_000_000).unwrap()
    }

    /// The notice of `outcome` on `channel`, of a schedule whose task isn't
    /// shown, asked for in the main chat.
    const fn notice<'a>(outcome: &'a Outcome, channel: &'a str) -> Notice<'a> {
        Notice {
            id: "sch-1",
            outcome,
            channel,
            task: None,
            last: false,
            asked_in: None,
        }
    }

    /// An hourly schedule due at [`due_at`], delivering on `local`.
    fn hourly() -> Schedule {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let mut schedule = crate::validate(
            String::from("sch-1"),
            ScheduleSpec::Cron {
                expr: String::from("0 * * * *"),
                tz: String::from("UTC"),
            },
            String::from("tidy the inbox"),
            vec![send.clone()],
            String::from("local"),
            &BTreeSet::from([send]),
            Timestamp::from_second(1_789_990_000).unwrap(),
        )
        .unwrap();
        schedule.next_due = due_at().as_second();
        schedule
    }

    /// The dispatcher's parts, called directly (WO-025): a fire claims
    /// before it starts and skips while its last run is out; what ends is
    /// stored, and kept in memory while the store refuses it; a stored
    /// result is delivered, or parked when it can't be; a result with no
    /// record to wait in is delivered at once.
    #[test]
    fn the_parts_claim_store_and_deliver() {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let held = BTreeSet::from([send]);
        let authenticated = BTreeSet::new();
        let store = One {
            schedule: RefCell::new(Some(hourly())),
            ..One::default()
        };
        let services = Services {
            store: &store,
            launcher: &Quick,
            delivery: &Plain,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let mut dispatcher = Dispatcher::<Done>::default();
        let mut report = TickReport::default();
        // fire: claimed, then started.
        let schedule = hourly();
        dispatcher.fire(&schedule, due_at(), due_at(), &services, &mut report);
        assert_eq!(report.launched, [(String::from("sch-1"), false)]);
        // fire again while it is out: skipped, nothing launched.
        let claimed = store.load().unwrap().into_iter().next().unwrap();
        dispatcher.fire(&claimed, due_at(), due_at(), &services, &mut report);
        assert_eq!(report.skipped, [String::from("sch-1")]);
        assert_eq!(report.launched.len(), 1);
        // take_ended and store_ended: the run's result goes into the record.
        let events = dispatcher.take_ended();
        dispatcher.store_ended(Timestamp::UNIX_EPOCH, &services, &mut report);
        assert_eq!(events.len(), 1);
        assert_eq!(dispatcher.active(), 0);
        let stored = store.load().unwrap().into_iter().next().unwrap();
        assert!(matches!(
            stored.ledger.occurrence,
            Some(Occurrence {
                state: OccurrenceState::Finished { .. },
                ..
            })
        ));
        // deliver_stored: delivered, and resolved.
        dispatcher
            .deliver_stored(Timestamp::UNIX_EPOCH, &services, &mut report)
            .unwrap();
        assert_eq!(report.delivered, [String::from("sch-1")]);
        assert!(
            store
                .load()
                .unwrap()
                .iter()
                .all(|s| s.ledger.occurrence.is_none())
        );
    }

    /// The dispatcher's parts that park and keep, called directly
    /// (WO-025): a failure is parked with its reason, an output delivered
    /// where `channel-send` is held and parked where it isn't; a result
    /// with no record to wait in is delivered or parked at once; a result
    /// the store refuses stays in memory, to try again.
    /// A failure is told on the channel, in the delivery's words, with how
    /// its run ended and the owner's task; and it's kept as well. No
    /// scheduled run fails silently.
    #[test]
    fn a_failed_run_is_told_and_kept() {
        let held = BTreeSet::from([ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }]);
        let authenticated = BTreeSet::new();
        let store = One::default();
        let told = Told::default();
        let telling = Services {
            store: &store,
            launcher: &Quick,
            delivery: &told,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let failed = Outcome::Failed {
            reason: String::from("it broke"),
            ending: Some(Ending::Exited(69)),
        };
        let unstarted = Outcome::NotStarted {
            reason: String::from("no cell"),
        };
        let aside = AskedIn {
            chat_id: String::from("chat-1"),
            deleted: Some(String::from("Taxes")),
            apart: None,
            back: None,
        };
        let theirs = Notice {
            task: Some("Stretch"),
            asked_in: Some(&aside),
            ..notice(&failed, "local")
        };
        assert!(tell_failed(&theirs, &telling));
        assert!(tell_failed(&notice(&unstarted, "local"), &telling));
        let first = FailureNotice {
            schedule_id: String::from("sch-1"),
            task: Some(String::from("Stretch")),
            started: true,
            ending: Some(Ending::Exited(69)),
            asked_in: Some(aside.clone()),
            lost_script: false,
            tries: None,
            last: false,
        };
        assert_eq!(
            *told.0.borrow(),
            [
                (String::from("local"), first.clone()),
                (
                    String::from("local"),
                    FailureNotice {
                        schedule_id: String::from("sch-1"),
                        task: None,
                        started: false,
                        ending: None,
                        asked_in: None,
                        lost_script: false,
                        tries: None,
                        last: false,
                    }
                ),
            ]
        );
        // Not on a channel the schedule may no longer send on.
        assert!(!tell_failed(&notice(&failed, "elsewhere"), &telling));
        assert_eq!(told.0.borrow().len(), 2);
        // A path with no words of its own tells no one, and keeps it.
        assert!(Plain.notify_failure("local", &first).is_err());
        let waited = WaitNotice {
            task: None,
            minutes: 5,
            still_low: false,
            asked_in: None,
        };
        assert!(Plain.notify_waited("local", &waited).is_err());
    }

    /// A run stopped for a secret is told even with no way to post left:
    /// the owner has to hear of that, and it's the delivery's words, not
    /// the run's.
    #[test]
    fn a_stopped_run_is_told_whatever_it_could_send_on() {
        let held = BTreeSet::new();
        let authenticated = BTreeSet::new();
        let store = One::default();
        let told = Told::default();
        let telling = Services {
            store: &store,
            launcher: &Quick,
            delivery: &told,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let stopped = Outcome::Failed {
            reason: String::from("stopped"),
            ending: Some(Ending::Stopped(SentTo::Harness)),
        };
        assert!(tell_failed(&notice(&stopped, "local"), &telling));
        assert_eq!(told.0.borrow().len(), 1, "told, with no send held");
        let failed = Outcome::Failed {
            reason: String::from("it broke"),
            ending: Some(Ending::TimedOut),
        };
        assert!(!tell_failed(&notice(&failed, "local"), &telling));
        assert_eq!(told.0.borrow().len(), 1, "anything else isn't");
    }

    #[test]
    fn the_parts_park_and_keep_what_cannot_go() {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let held = BTreeSet::from([send]);
        let authenticated = BTreeSet::new();
        let store = One::default();
        let services = Services {
            store: &store,
            launcher: &Quick,
            delivery: &Plain,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let mut dispatcher = Dispatcher::<Done>::default();
        let mut report = TickReport::default();
        // undelivered: failures are parked with their reasons.
        let park = |text: &str, reason: String| Parked {
            schedule_id: String::from("sch-1"),
            channel: String::from("local"),
            text: text.to_owned(),
            due: 0,
            reason,
        };
        let failed = Outcome::Failed {
            reason: String::from("it broke"),
            ending: Some(Ending::Exited(69)),
        };
        let unstarted = Outcome::NotStarted {
            reason: String::from("no cell"),
        };
        let output = Outcome::Output {
            text: String::from("ok"),
            run: None,
        };
        assert_eq!(
            undelivered(&failed, ("local", None, false), &services, &park).map(|p| p.reason),
            Some(String::from("the run failed"))
        );
        assert_eq!(
            undelivered(&unstarted, ("local", None, false), &services, &park).map(|p| p.reason),
            Some(String::from("the run did not start"))
        );
        assert_eq!(
            undelivered(&output, ("local", None, false), &services, &park),
            None
        );
        assert!(undelivered(&output, ("elsewhere", None, false), &services, &park).is_some());
        // deliver_now: no record to wait in: delivered at once.
        let active = Active::<Done> {
            run: None,
            channel: String::from("local"),
            due: due_at(),
            kind: Kind::Hook,
            asked_in: None,
            script: false,
            ended: None,
            event: None,
            retried: false,
            attempt: Attempt::Counted,
            plan: None,
        };
        let mut now_report = TickReport::default();
        let at = || (None, Timestamp::UNIX_EPOCH);
        deliver_now("hook-1", &active, &output, at(), &services, &mut now_report);
        assert_eq!(now_report.delivered, [String::from("hook-1")]);
        deliver_now("hook-1", &active, &failed, at(), &services, &mut now_report);
        assert_eq!(now_report.parked, [String::from("hook-1")]);
        // store_ended: a result the store refuses stays in memory.
        let broken = One {
            schedule: RefCell::new(Some(hourly())),
            broken: true,
            ..One::default()
        };
        let services = Services {
            store: &broken,
            ..services
        };
        dispatcher.active.insert(
            String::from("sch-1"),
            Active {
                run: None,
                channel: String::from("local"),
                due: due_at(),
                kind: Kind::Schedule,
                asked_in: None,
                script: false,
                ended: Some(output),
                event: None,
                retried: false,
                attempt: Attempt::Counted,
                plan: None,
            },
        );
        dispatcher.store_ended(Timestamp::UNIX_EPOCH, &services, &mut report);
        assert_eq!(dispatcher.active(), 1, "kept, to try again");
    }

    /// A script removed as it ran, and that printed nothing, is told of
    /// nowhere: not under the name of the deleted chat it was asked in
    /// (WO-078), and not as an answer a pause kept. What it did print is.
    #[test]
    fn a_silent_scripts_run_with_no_schedule_left_says_nothing() {
        let held = BTreeSet::from([ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        }]);
        let authenticated = BTreeSet::new();
        for (paused, printed, script, kept) in [
            (Pause::Off, "", true, [0, 0]),
            (Pause::On, "", true, [0, 0]),
            (Pause::Off, "dry", true, [1, 0]),
            (Pause::On, "dry", true, [0, 1]),
            (Pause::On, "", false, [0, 1]),
        ] {
            let store = One::default();
            let services = Services {
                store: &store,
                launcher: &Quick,
                delivery: &Plain,
                held: &held,
                events: &[],
                authenticated: &authenticated,
                paused,
                pauses: 0,
                memory_low: false,
                model: ModelHold::Off,
            };
            let mut dispatcher = Dispatcher::<Done>::default();
            let active = Active {
                run: None,
                channel: String::from("local"),
                due: due_at(),
                kind: Kind::Schedule,
                asked_in: Some(AskedIn {
                    chat_id: String::from("chat-1"),
                    deleted: Some(String::from("Taxes")),
                    apart: None,
                    back: None,
                }),
                script,
                ended: None,
                event: None,
                retried: false,
                attempt: Attempt::Counted,
                plan: None,
            };
            dispatcher.active.insert(String::from("sch-1"), active);
            let mut report = TickReport::default();
            let outcome = Outcome::Output {
                text: String::from(printed),
                run: None,
            };
            dispatcher.hand_over("sch-1", &outcome, due_at(), &services, &mut report);
            let went = [report.delivered.len(), report.parked.len()];
            assert_eq!(went, kept, "{paused:?}, script {script}, {printed:?}");
            assert_eq!(dispatcher.active(), 0, "it's still in hand");
        }
    }

    /// A run the pause stopped is stored as the pause's, and didn't
    /// finish: nothing waits on it, so no hook on its schedule's finishing
    /// fires (WO-070).
    #[test]
    fn a_run_the_pause_stopped_is_kept_as_its_and_fires_no_finished_hook() {
        /// A run the pause stopped as it was first looked at.
        struct PausedRun;
        impl Run for PausedRun {
            fn poll(&mut self) -> Option<Result<String, String>> {
                Some(Err(String::from("paused")))
            }
            fn ending(&self) -> Option<Ending> {
                Some(Ending::Paused)
            }
        }
        /// Starts runs the pause stops.
        struct Pausing;
        impl Launcher for Pausing {
            type Run = PausedRun;
            fn launch(&self, _request: RunRequest) -> Result<PausedRun, String> {
                Ok(PausedRun)
            }
        }
        let (held, authenticated) = (BTreeSet::new(), BTreeSet::new());
        let store = One {
            schedule: RefCell::new(Some(hourly())),
            ..One::default()
        };
        let services = Services {
            store: &store,
            launcher: &Pausing,
            delivery: &Plain,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let mut dispatcher = Dispatcher::<PausedRun>::default();
        let mut report = TickReport::default();
        dispatcher.fire(&hourly(), due_at(), due_at(), &services, &mut report);
        let events = dispatcher.take_ended();
        dispatcher.store_ended(Timestamp::UNIX_EPOCH, &services, &mut report);
        assert!(events.is_empty(), "{events:?}");
        let stored = store.load().unwrap().into_iter().next().unwrap();
        assert!(matches!(
            stored.ledger.occurrence,
            Some(Occurrence {
                state: OccurrenceState::Finished {
                    outcome: Outcome::Failed {
                        ending: Some(Ending::Paused),
                        ..
                    }
                },
                ..
            })
        ));
    }

    /// Paused, a finished run's answer waits in the store, and goes out on
    /// the first tick after the resume; a pause for the owner's being away
    /// holds none back. A failure is still told of and kept (#1267).
    #[test]
    fn an_answer_waits_for_the_resume_and_a_failure_does_not() {
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let (held, authenticated) = (BTreeSet::from([send]), BTreeSet::new());
        let finished = |outcome: Outcome| {
            let mut schedule = hourly();
            schedule.next_due = due_at().as_second() + 3600;
            schedule.ledger.occurrence = Some(Occurrence {
                due: due_at().as_second(),
                missed: false,
                state: OccurrenceState::Finished { outcome },
            });
            One {
                schedule: RefCell::new(Some(schedule)),
                ..One::default()
            }
        };
        assert!(!Plain.paused(), "a delivery path knows of no pause");
        let tick = |store: &One, paused: Pause| {
            let services = Services {
                store,
                launcher: &Asked::default(),
                delivery: &Plain,
                held: &held,
                events: &[],
                authenticated: &authenticated,
                paused,
                pauses: 0,
                memory_low: false,
                model: ModelHold::Off,
            };
            Dispatcher::<Running>::default()
                .tick(due_at(), &services)
                .unwrap()
        };
        let answer = || Outcome::Output {
            text: String::from("the answer"),
            run: None,
        };
        let store = finished(answer());
        for _ in 0..2 {
            let report = tick(&store, Pause::On);
            assert!(report.delivered.is_empty() && report.parked.is_empty());
        }
        assert_eq!(
            tick(&store, Pause::Off).delivered,
            [String::from("sch-1")],
            "kept for the resume"
        );
        assert!(store.parked.borrow().is_empty());
        let away = tick(&finished(answer()), Pause::Away);
        assert_eq!(away.delivered, [String::from("sch-1")]);
        let failed = finished(Outcome::Failed {
            reason: String::from("no"),
            ending: Some(Ending::Paused),
        });
        assert_eq!(
            tick(&failed, Pause::On).parked,
            [String::from("sch-1")],
            "a failure is kept at once"
        );
    }

    /// A hook run's answer has no place to wait in: paused, it's parked
    /// with what it says, never delivered, whether the pause was on as the
    /// tick began or came since. While there's no room to park it, it's kept
    /// and tried again; unpaused, it's delivered (#1267).
    #[test]
    fn paused_a_hook_runs_answer_is_parked_whole() {
        /// A delivery path that says whether the owner paused since.
        struct Since(bool);
        impl Delivery for Since {
            fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
                Ok(())
            }
            fn paused(&self) -> bool {
                self.0
            }
        }
        let send = ScheduleGrant::ChannelSend {
            channel: String::from("local"),
        };
        let (held, authenticated) = (BTreeSet::from([send]), BTreeSet::new());
        let mut dispatcher = Dispatcher::<Running>::default();
        let mut ended = |store: &One, paused: Pause, since: bool| {
            dispatcher.active.insert(
                String::from("hook-1"),
                Active {
                    run: None,
                    channel: String::from("local"),
                    due: due_at(),
                    kind: Kind::Hook,
                    asked_in: None,
                    script: false,
                    ended: Some(Outcome::Output {
                        text: String::from("the answer"),
                        run: None,
                    }),
                    event: None,
                    retried: false,
                    attempt: Attempt::Counted,
                    plan: None,
                },
            );
            let services = Services {
                store,
                launcher: &Asked::default(),
                delivery: &Since(since),
                held: &held,
                events: &[],
                authenticated: &authenticated,
                paused,
                pauses: 0,
                memory_low: false,
                model: ModelHold::Off,
            };
            let mut report = TickReport::default();
            dispatcher.store_ended(Timestamp::UNIX_EPOCH, &services, &mut report);
            let kept = store
                .parked
                .borrow()
                .iter()
                .map(|kept| (kept.text.clone(), kept.reason.clone()))
                .collect::<Vec<_>>();
            (report, kept, dispatcher.active())
        };
        let kept = [(
            String::from("the answer"),
            String::from(PAUSED_BEFORE_DELIVERY),
        )];
        for (paused, since) in [(Pause::On, false), (Pause::Off, true), (Pause::Away, true)] {
            let (report, parked, active) = ended(&One::default(), paused, since);
            assert!(report.delivered.is_empty(), "{paused:?}");
            assert_eq!(report.parked, [String::from("hook-1")], "{paused:?}");
            assert_eq!((parked.as_slice(), active), (kept.as_slice(), 0));
        }
        let full = One {
            broken: true,
            ..One::default()
        };
        let (report, parked, active) = ended(&full, Pause::On, false);
        assert!(report.parked.is_empty() && report.delivered.is_empty());
        assert_eq!((parked.len(), active), (0, 1), "kept, to try again");
        let (report, parked, active) = ended(&One::default(), Pause::Off, false);
        assert_eq!(report.delivered, [String::from("hook-1")]);
        assert_eq!((parked.len(), active), (0, 0));
    }

    /// Paused, a claim that may have landed is settled as the pause's
    /// (WO-070): kept unsettled while its write fails, then kept as a run
    /// the pause stopped, delivered as such, and never launched, then or
    /// once the pause is lifted.
    #[test]
    fn paused_a_landed_claim_is_settled_as_stopped_and_never_launched() {
        let (held, authenticated) = (BTreeSet::new(), BTreeSet::new());
        let mut claimed = hourly();
        // Landed: its fire claimed, and its cadence moved on.
        claimed.next_due = due_at().as_second() + 3600;
        claimed.ledger.occurrence = Some(Occurrence {
            due: due_at().as_second(),
            missed: false,
            state: OccurrenceState::Claimed,
        });
        let broken = One {
            schedule: RefCell::new(Some(claimed.clone())),
            broken: true,
            ..One::default()
        };
        let launcher = Asked::default();
        let mut dispatcher = Dispatcher::<Running>::default();
        dispatcher.uncertain.insert(
            String::from("sch-1"),
            Unsettled {
                due: due_at(),
                missed: false,
                retried: false,
                pauses: 0,
            },
        );
        let services = Services {
            store: &broken,
            launcher: &launcher,
            delivery: &Plain,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::On,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        let report = dispatcher.tick(due_at(), &services).unwrap();
        assert!(report.paused.is_empty());
        assert_eq!(dispatcher.uncertain.len(), 1, "kept while its write fails");
        assert!(dispatcher.unsettled());
        let healthy = One {
            schedule: RefCell::new(Some(claimed)),
            ..One::default()
        };
        let services = Services {
            store: &healthy,
            ..services
        };
        let report = dispatcher.tick(due_at(), &services).unwrap();
        assert_eq!(report.paused, [String::from("sch-1")]);
        assert!(dispatcher.uncertain.is_empty());
        assert!(!dispatcher.unsettled());
        let stored = healthy.load().unwrap().into_iter().next().unwrap();
        let Some(Occurrence {
            state:
                OccurrenceState::Finished {
                    outcome: Outcome::Failed { reason, ending },
                },
            ..
        }) = stored.ledger.occurrence
        else {
            unreachable!("kept as the pause's: {:?}", stored.ledger.occurrence);
        };
        assert_eq!(
            (reason.as_str(), ending),
            (PAUSED_BEFORE_START, Some(Ending::Paused))
        );
        let services = Services {
            paused: Pause::Off,
            pauses: 0,
            ..services
        };
        let report = dispatcher.tick(due_at(), &services).unwrap();
        assert_eq!(report.parked, [String::from("sch-1")]);
        assert_eq!(
            healthy
                .parked
                .borrow()
                .first()
                .map(|parked| parked.reason.as_str()),
            Some("the run did not start")
        );
        assert!(launcher.0.borrow().is_empty(), "never launched");
    }

    /// A claim left unsettled across a pause is the pause's, even when the
    /// pause was lifted before the next tick: kept as one it kept from
    /// starting, never launched (WO-070).
    #[test]
    fn a_claim_unsettled_across_a_pause_and_resume_is_the_pauses() {
        let (held, authenticated) = (BTreeSet::new(), BTreeSet::new());
        let mut claimed = hourly();
        claimed.next_due = due_at().as_second() + 3600;
        claimed.ledger.occurrence = Some(Occurrence {
            due: due_at().as_second(),
            missed: false,
            state: OccurrenceState::Claimed,
        });
        let store = One {
            schedule: RefCell::new(Some(claimed)),
            ..One::default()
        };
        let launcher = Asked::default();
        let mut dispatcher = Dispatcher::<Running>::default();
        dispatcher.uncertain.insert(
            String::from("sch-1"),
            Unsettled {
                due: due_at(),
                missed: false,
                retried: false,
                pauses: 0,
            },
        );
        let services = Services {
            store: &store,
            launcher: &launcher,
            delivery: &Plain,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 1,
            memory_low: false,
            model: ModelHold::Off,
        };
        let report = dispatcher.tick(due_at(), &services).unwrap();
        assert_eq!(report.paused, [String::from("sch-1")]);
        assert!(dispatcher.uncertain.is_empty());
        assert!(launcher.0.borrow().is_empty(), "never launched");
    }

    /// Away (WO-070), a claim that may have landed is settled as the
    /// pause's unless its schedule keeps running: that one is launched, and
    /// its run told so.
    #[test]
    fn away_a_landed_claim_launches_only_if_it_keeps_running() {
        let (held, authenticated) = (BTreeSet::new(), BTreeSet::new());
        for kept in [false, true] {
            let mut claimed = hourly();
            claimed.keeps_running = kept;
            claimed.next_due = due_at().as_second() + 3600;
            claimed.ledger.occurrence = Some(Occurrence {
                due: due_at().as_second(),
                missed: false,
                state: OccurrenceState::Claimed,
            });
            let store = One {
                schedule: RefCell::new(Some(claimed)),
                ..One::default()
            };
            let launcher = Asked::default();
            let mut dispatcher = Dispatcher::<Running>::default();
            dispatcher.uncertain.insert(
                String::from("sch-1"),
                Unsettled {
                    due: due_at(),
                    missed: false,
                    retried: false,
                    pauses: 0,
                },
            );
            let services = Services {
                store: &store,
                launcher: &launcher,
                delivery: &Plain,
                held: &held,
                events: &[],
                authenticated: &authenticated,
                paused: Pause::Away,
                pauses: 0,
                memory_low: false,
                model: ModelHold::Off,
            };
            let report = dispatcher.tick(due_at(), &services).unwrap();
            assert!(dispatcher.uncertain.is_empty());
            let asked = launcher.0.borrow();
            if kept {
                assert!(report.paused.is_empty(), "{report:?}");
                assert_eq!(asked.len(), 1);
                assert!(asked.first().unwrap().keeps_running);
            } else {
                assert_eq!(report.paused, [String::from("sch-1")]);
                assert!(asked.is_empty(), "never launched");
            }
        }
    }

    /// `settle`, called directly (WO-025, part 3): a claim whose write
    /// fails again stays uncertain and launches nothing; once the write
    /// succeeds it launches, once, as the fire it claimed; one whose
    /// schedule is gone is forgotten.
    #[test]
    fn settle_launches_a_landed_claim_once_it_is_written_again() {
        let (held, authenticated) = (BTreeSet::new(), BTreeSet::new());
        let mut claimed = hourly();
        claimed.ledger.occurrence = Some(Occurrence {
            due: due_at().as_second(),
            missed: true,
            state: OccurrenceState::Claimed,
        });
        let broken = One {
            schedule: RefCell::new(Some(claimed.clone())),
            broken: true,
            ..One::default()
        };
        let launcher = Asked::default();
        let mut dispatcher = Dispatcher::<Running>::default();
        let mut report = TickReport::default();
        dispatcher.uncertain.insert(
            String::from("sch-1"),
            Unsettled {
                due: due_at(),
                missed: true,
                retried: false,
                pauses: 0,
            },
        );
        let services = Services {
            store: &broken,
            launcher: &launcher,
            delivery: &Plain,
            held: &held,
            events: &[],
            authenticated: &authenticated,
            paused: Pause::Off,
            pauses: 0,
            memory_low: false,
            model: ModelHold::Off,
        };
        dispatcher.settle(
            std::slice::from_ref(&claimed),
            due_at(),
            &services,
            &mut report,
        );
        assert!(launcher.0.borrow().is_empty());
        assert_eq!(dispatcher.uncertain.len(), 1, "kept while its write fails");
        let healthy = One {
            schedule: RefCell::new(Some(claimed.clone())),
            ..One::default()
        };
        let services = Services {
            store: &healthy,
            ..services
        };
        dispatcher.settle(
            std::slice::from_ref(&claimed),
            due_at(),
            &services,
            &mut report,
        );
        assert_eq!(report.launched, [(String::from("sch-1"), true)]);
        assert_eq!(
            launcher.0.borrow().first().map(|request| request.due),
            Some(due_at())
        );
        assert!(dispatcher.uncertain.is_empty());
        dispatcher.uncertain.insert(
            String::from("sch-gone"),
            Unsettled {
                due: due_at(),
                missed: false,
                retried: false,
                pauses: 0,
            },
        );
        dispatcher.settle(&[claimed], due_at(), &services, &mut report);
        assert!(dispatcher.uncertain.is_empty(), "a schedule that's gone");
        assert_eq!(launcher.0.borrow().len(), 1);
    }

    /// Only a run that says so is a separate chat's (WO-082): one that says
    /// nothing of it is of a chat that shares, as every run was before.
    #[test]
    fn a_run_that_says_nothing_of_it_isnt_kept_apart() {
        /// A run that says no more than it must.
        struct Plain;
        impl Run for Plain {
            fn poll(&mut self) -> Option<Result<String, String>> {
                Some(Ok(String::new()))
            }
        }
        assert!(Plain.poll().is_some());
        assert!(!Plain.apart(), "it was taken for a separate chat's");
    }

    /// A scheduled run's output is delivered as coming from its run, on the
    /// retry too.
    #[test]
    fn a_scheduled_output_names_its_run() {
        struct Flaky(RefCell<Vec<Option<String>>>);
        impl Delivery for Flaky {
            fn deliver(&self, _channel: &str, _text: &str) -> Result<(), String> {
                Err(String::from("plain delivery isn't used for output"))
            }

            fn deliver_answer(
                &self,
                _channel: &str,
                _text: &str,
                run: Option<&str>,
                out_of_steps: bool,
            ) -> Result<bool, String> {
                assert!(
                    !out_of_steps,
                    "a scheduled run's answer isn't said to be unfinished"
                );
                let mut seen = self.0.borrow_mut();
                seen.push(run.map(str::to_owned));
                if seen.len() == 1 {
                    Err(String::from("once"))
                } else {
                    Ok(true)
                }
            }
        }
        let flaky = Flaky(RefCell::new(Vec::new()));
        assert_eq!(
            deliver_with_retry(&flaky, ("local", None, false), "hi", Some("run-1")),
            Ok(())
        );
        assert_eq!(
            *flaky.0.borrow(),
            [Some(String::from("run-1")), Some(String::from("run-1"))]
        );
    }
}
