//! Schedules: when they fire, what they may do, and how a create is
//! validated.
//!
//! A schedule's timing always names an IANA timezone, and its grants
//! are always a subset of what its creator holds. Both are checked
//! here, once when the schedule is created. The dispatcher checks the
//! grants again when it fires ([`effective_grants`]).

use std::collections::BTreeSet;

use hatchling_core::ui::ChatMemory;
use hatchling_core::{FeedSpec, ScheduleGrant, ScheduleRefusal, ScheduleSpec, ScriptRan};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use crate::cron::{CronExpr, resolve};

/// Longest task text a schedule carries, in bytes.
pub const MAX_TASK_BYTES: usize = 4 * 1024;

/// Most grants one schedule may carry.
pub const MAX_GRANTS: usize = 64;

/// How long a follow-up chain may grow: a run at this depth
/// may not ask for another. A schedule's or a hook's own run is depth
/// 0, so a chain is at most this many follow-ups long.
pub const MAX_FOLLOWUP_DEPTH: u32 = 5;

/// Longest delay a follow-up may ask for, in seconds: one day.
pub const MAX_FOLLOWUP_DELAY_SECS: u64 = 24 * 60 * 60;

/// How many failures in a row stop a script's schedule (WO-079): it isn't
/// due again until its owner runs it again.
pub const SCRIPT_FAILURES: u32 = 3;

/// A schedule's timing, parsed and resolved.
#[derive(Debug, Clone)]
pub enum Timing {
    /// A cron expression in a timezone.
    Cron {
        /// The expression.
        expr: CronExpr,
        /// Its timezone.
        tz: TimeZone,
    },
    /// One instant.
    Once {
        /// When.
        at: Timestamp,
    },
}

impl Timing {
    /// Parses a wire spec. The timezone is required and must be a known
    /// IANA name.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduleRefusal::MissingTimezone`],
    /// [`ScheduleRefusal::UnknownTimezone`],
    /// [`ScheduleRefusal::InvalidSpec`], or, for a one-shot time that
    /// does not exist locally, [`ScheduleRefusal::NotInFuture`].
    pub fn parse(spec: &ScheduleSpec) -> Result<Self, ScheduleRefusal> {
        match spec {
            ScheduleSpec::Cron { expr, tz } => Ok(Self::Cron {
                expr: CronExpr::parse(expr).map_err(|_| ScheduleRefusal::InvalidSpec)?,
                tz: timezone(tz)?,
            }),
            ScheduleSpec::Once { at, tz } => {
                let tz = timezone(tz)?;
                let local: DateTime = at.parse().map_err(|_| ScheduleRefusal::InvalidSpec)?;
                let at = resolve(&tz, local).ok_or(ScheduleRefusal::NotInFuture)?;
                Ok(Self::Once { at })
            }
        }
    }

    /// The first fire strictly after `after`, or `None` if there is
    /// none: a one-shot already past, or a cron that never fires.
    #[must_use]
    pub fn next_after(&self, after: Timestamp) -> Option<Timestamp> {
        match self {
            Self::Cron { expr, tz } => expr.next_after(after, tz),
            Self::Once { at } => (*at > after).then_some(*at),
        }
    }

    /// Its first fire after `now`, for a schedule made or changed then.
    ///
    /// # Errors
    ///
    /// [`ScheduleRefusal::NotInFuture`] for a one-shot already past, and
    /// [`ScheduleRefusal::InvalidSpec`] for a cron that never fires.
    pub fn first(&self, now: Timestamp) -> Result<Timestamp, ScheduleRefusal> {
        self.next_after(now).ok_or_else(|| {
            if self.is_once() {
                ScheduleRefusal::NotInFuture
            } else {
                ScheduleRefusal::InvalidSpec
            }
        })
    }

    /// Whether this timing fires at most once.
    #[must_use]
    pub const fn is_once(&self) -> bool {
        matches!(self, Self::Once { .. })
    }
}

/// Looks up an IANA timezone by name. There is no default: a blank name
/// is a missing one (a request that left `tz` out decodes with it empty).
fn timezone(name: &str) -> Result<TimeZone, ScheduleRefusal> {
    let name = Some(name.trim())
        .filter(|name| !name.is_empty())
        .ok_or(ScheduleRefusal::MissingTimezone)?;
    jiff::tz::db()
        .get(name)
        .map_err(|_| ScheduleRefusal::UnknownTimezone)
}

/// This machine's IANA time zone, if it names one: what a schedule made
/// from a shell here is in, unless the person says otherwise.
#[must_use]
pub fn system_zone() -> Option<String> {
    TimeZone::system().iana_name().map(str::to_owned)
}

/// `seconds` (Unix) on the clock of the time zone `tz`, as
/// `YYYY-MM-DD HH:MM`; `None` for a zone it doesn't know or an instant out
/// of range.
#[must_use]
pub fn local_time(seconds: i64, tz: &str) -> Option<String> {
    let zone = timezone(tz).ok()?;
    let at = Timestamp::from_second(seconds).ok()?.to_zoned(zone);
    Some(at.strftime("%Y-%m-%d %H:%M").to_string())
}

/// The date `days` after the one `seconds` (Unix) falls on, on the clock of
/// the time zone `tz`, as `YYYY-MM-DD`: today for 0, tomorrow for 1.
///
/// Days are calendar days there, so a day the clocks change is still one
/// day. `None` for a zone it doesn't know or a date out of range.
#[must_use]
pub fn local_date(seconds: i64, tz: &str, days: i8) -> Option<String> {
    let zone = timezone(tz).ok()?;
    let today = Timestamp::from_second(seconds).ok()?.to_zoned(zone).date();
    let span = jiff::Span::new().try_days(i64::from(days)).ok()?;
    let date = today.checked_add(span).ok()?;
    Some(date.strftime("%Y-%m-%d").to_string())
}

/// The `days` dates up to the one `seconds` (Unix) falls on, newest first.
///
/// Each is `YYYY-MM-DD` on the clock of `tz`, or of this machine when `tz`
/// is `None`. Empty for a zone it doesn't know or an instant out of range.
#[must_use]
pub fn recent_dates(seconds: i64, tz: Option<&str>, days: usize) -> Vec<String> {
    let zone = match tz {
        Some(tz) => match timezone(tz) {
            Ok(zone) => zone,
            Err(_) => return Vec::new(),
        },
        None => TimeZone::system(),
    };
    let Ok(at) = Timestamp::from_second(seconds) else {
        return Vec::new();
    };
    let mut date = at.to_zoned(zone).date();
    let mut dates = Vec::with_capacity(days);
    for _ in 0..days {
        dates.push(date.to_string());
        let Ok(before) = date.yesterday() else {
            break;
        };
        date = before;
    }
    dates
}

/// When the day and the month that `seconds` (Unix) falls in began, on the
/// clock of `tz` (this machine's when `None`), as Unix seconds.
///
/// `None` for a zone it doesn't know or an instant out of range.
#[must_use]
pub fn day_and_month_start(seconds: i64, tz: Option<&str>) -> Option<PeriodStart> {
    let zone = match tz {
        Some(tz) => timezone(tz).ok()?,
        None => TimeZone::system(),
    };
    let at = Timestamp::from_second(seconds).ok()?.to_zoned(zone);
    Some(PeriodStart {
        day: at.start_of_day().ok()?.timestamp().as_second(),
        month: at
            .first_of_month()
            .ok()?
            .start_of_day()
            .ok()?
            .timestamp()
            .as_second(),
        month_of: at.strftime("%Y-%m").to_string(),
    })
}

/// When a day and a month began, from [`day_and_month_start`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodStart {
    /// The day's first second, Unix.
    pub day: i64,
    /// The month's first second, Unix.
    pub month: i64,
    /// The month, `YYYY-MM`.
    pub month_of: String,
}

/// Who created a schedule. The broker records it; a cell lists and
/// cancels only the agent's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Creator {
    /// The owner, through the local API, or the broker itself (a space
    /// task's run). It's also what a schedule stored before creators were
    /// recorded counts as, so a cell can't touch one it can't be shown to
    /// have made.
    #[default]
    Owner,
    /// An agent session: a cell, or a run asking for its follow-up.
    Agent,
}

impl Creator {
    /// Whether a caller that is `self` may see and cancel a schedule
    /// `made_by` created: the owner, any; the agent, only its own.
    #[must_use]
    pub fn reaches(self, made_by: Self) -> bool {
        self == Self::Owner || made_by == self
    }
}

/// The side chat a schedule was asked in (WO-078).
///
/// It's answered there (#1494). Once that chat is deleted, it comes back for the
/// next answer, empty: by the name and with the memory setting kept here, as
/// nothing else is left of it by then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedIn {
    /// The chat's id. Of one that was deleted, the id it comes back under,
    /// never the one it had ([`ComesBack::was`]).
    pub chat_id: String,
    /// What the owner called it, once it was deleted and until it's back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<String>,
    /// How it comes back, or came back, since it was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<ComesBack>,
    /// Whether the chat was kept separate as this was asked (WO-082): what
    /// that says of the chat is given to no run there once it shares. Not
    /// known of a schedule stored before that was noted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apart: Option<bool>,
}

/// What's kept of a deleted chat for it to come back (#1494).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComesBack {
    /// The id it had. A run that was going as it was deleted still names it
    /// by that. What may be left of it is under that id too, so nothing new
    /// ever is.
    pub was: String,
    /// What it shared as it was deleted: nothing, unless this plainly says so.
    #[serde(default = "separate", deserialize_with = "memory_said")]
    pub memory: ChatMemory,
    /// Whether it ever read others: what it was asked to do later may be put in
    /// words of theirs, so the chat that comes back counts as one that did. One
    /// stored without it was deleted before a chat could read any, or never did.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        deserialize_with = "said_at_all"
    )]
    pub used_others: bool,
}

/// Whether what was kept says so: anything but a plain no does.
///
/// # Errors
///
/// That what's there can't be read at all.
pub fn said_at_all<'de, D: serde::Deserializer<'de>>(said: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Said {
        Known(bool),
        Other(serde::de::IgnoredAny),
    }
    Ok(!matches!(Said::deserialize(said)?, Said::Known(false)))
}

/// What a side chat shares when nothing is kept of it (WO-082).
#[must_use]
pub const fn separate() -> ChatMemory {
    ChatMemory::Separate
}

/// What was kept of what a side chat shares. Anything but the one word for it
/// is [`ChatMemory::Separate`], a later version's among them, and costs the
/// owner nothing of what it's kept with.
///
/// # Errors
///
/// That what's there can't be read at all.
pub fn memory_said<'de, D: serde::Deserializer<'de>>(said: D) -> Result<ChatMemory, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Said {
        Known(ChatMemory),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Said::deserialize(said)? {
        Said::Known(memory) => memory,
        Said::Other(_) => ChatMemory::Separate,
    })
}

impl AskedIn {
    /// Whether the side chat `id` is the one this names, by the id it has or
    /// the one it had before it was deleted.
    #[must_use]
    pub fn is_of(&self, id: &str) -> bool {
        self.chat_id == id || self.back.as_ref().is_some_and(|back| back.was == id)
    }

    /// Whether it was deleted, isn't back yet, and isn't known to have shared.
    pub(crate) fn comes_back_separate(&self) -> bool {
        let shared = self.back.as_ref().map(|back| back.memory) == Some(ChatMemory::Shared);
        self.deleted.is_some() && !shared
    }

    /// `text` as the owner is given it in the main chat: under a line naming
    /// this chat, when it was deleted.
    #[must_use]
    pub fn told(&self, text: &str) -> String {
        self.deleted.as_deref().map_or_else(
            || text.to_owned(),
            |title| format!("Asked in a chat you deleted, “{title}”.\n\n{text}"),
        )
    }
}

/// The script that a schedule's runs are, by what its owner's yes was for
/// (WO-079). Its bytes are the store's to keep, apart from this.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledScript {
    /// What its schedule is called: the agent's word for it, which the owner
    /// saw on the card, or their own since ([`Schedule::called`]).
    pub name: String,
    /// The file it was taken from, by its whole path in the agent's
    /// computer.
    pub path: String,
    /// The SHA-256 of its bytes, in lowercase hex.
    pub sha256: String,
    /// How many bytes it has.
    pub bytes: u32,
    /// The longest a run of it may take, in seconds.
    pub limit_secs: u32,
    /// How many runs in a row have failed.
    #[serde(default)]
    pub failures: u32,
    /// How its last run went, once it has had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<ScriptRan>,
    /// When its owner approved it, in Unix seconds, broker clock.
    #[serde(default)]
    pub approved_at: i64,
    /// Whether it came back from a backup, and its owner hasn't started it
    /// since: they may have removed it after that backup was made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restored: bool,
    /// What its owner was last told that the file it was taken from has
    /// become, so each change is told once: none while it's as approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_told: Option<FileNow>,
}

/// What has become of the file that an approved script was taken from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileNow {
    /// It has other bytes: their SHA-256, in lowercase hex.
    Other(String),
    /// It's gone, or can't be read.
    Gone,
}

impl ScheduledScript {
    /// Whether it's stopped until its owner starts it: it has failed too
    /// often ([`SCRIPT_FAILURES`]), or it came back from a backup.
    #[must_use]
    pub const fn stopped(&self) -> bool {
        self.failures >= SCRIPT_FAILURES || self.restored
    }

    /// Its owner started it again: nothing counts against it any more.
    pub const fn start(&mut self) {
        self.failures = 0;
        self.restored = false;
    }
}

/// One stored schedule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// The broker-minted id.
    pub id: String,
    /// When it fires, as created.
    pub when: ScheduleSpec,
    /// The task a run is given. A script's is one sentence of the broker's,
    /// never its name: an older broker, which doesn't know scripts, would
    /// give an agent what's here.
    pub task: String,
    /// The grants a run may use, as created.
    pub grants: Vec<ScheduleGrant>,
    /// Where a run's output goes.
    pub channel: String,
    /// The next fire, in Unix seconds, broker clock.
    pub next_due: i64,
    /// Its place in a follow-up chain: 0 for a schedule a session
    /// created, and one more than its parent run's for a follow-up.
    /// Broker-set; never on the wire.
    #[serde(default)]
    pub depth: u32,
    /// For a space task's one-shot run, the space it is a task
    /// of. Broker-set; never on the wire.
    #[serde(default)]
    pub space: Option<String>,
    /// For a feed, what its digest gathers: its run is generated
    /// by the broker, read-only. Broker-set at `CreateFeed`.
    #[serde(default)]
    pub feed: Option<FeedSpec>,
    /// Who created it (see [`Creator`]). Broker-set; never on the wire.
    #[serde(default)]
    pub creator: Creator,
    /// Whether the owner wrote its task, through the API, the app or the
    /// CLI, so a listing may show it. Broker-set at the owner's create;
    /// `false` for every other, and for one stored before this was
    /// recorded, which may be a cell's.
    #[serde(default)]
    pub task_shown: bool,
    /// Whether the run that proposed it had read from outside before, so its
    /// task may hold words from there, though the owner approved it.
    /// Broker-set; never on the wire. Off for one stored before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_outside: bool,
    /// Whether the owner marked it to keep running while Hatchling is
    /// paused for their being away (WO-070): only on one they created.
    /// Their own pause still pauses it. Off for one stored before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeps_running: bool,
    /// For a follow-up, the run that asked for it, by its token: if that
    /// run is stopped for trying to send a secret, the follow-up is held
    /// for the owner. Broker-set; never on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The side chat it was asked in, when it was in one (WO-078).
    /// Broker-set; never on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_in: Option<AskedIn>,
    /// The script its owner approved, when its runs are one: the broker
    /// runs that by itself, and no agent (WO-079). Broker-set; never on the
    /// wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ScheduledScript>,
    /// Its claimed fire, until that fire is resolved (WO-025). Broker-set;
    /// never on the wire.
    #[serde(default)]
    pub ledger: Ledger,
}

impl Schedule {
    /// The next fire as a timestamp: none once a one-shot's fire is
    /// claimed, and none of a script that has been stopped.
    #[must_use]
    pub fn due(&self) -> Option<Timestamp> {
        let stopped = self.script.as_ref().is_some_and(ScheduledScript::stopped);
        if self.ledger.exhausted || stopped {
            return None;
        }
        Timestamp::from_second(self.next_due).ok()
    }

    /// What its owner is shown it by: a script's name, or the task.
    #[must_use]
    pub fn called(&self) -> &str {
        self.script
            .as_ref()
            .map_or(self.task.as_str(), |script| script.name.as_str())
    }

    /// The channel its answers go to, the side chat it was asked in, if in one,
    /// and whether they're what a script printed.
    pub(crate) fn answers_to(&self) -> (&str, Option<&AskedIn>, bool) {
        let is_printed = self.script.is_some();
        (&self.channel, self.asked_in.as_ref(), is_printed)
    }

    /// Makes `words` what its owner is shown it by.
    pub(crate) fn call(&mut self, words: &str) {
        let kept = self
            .script
            .as_mut()
            .map_or(&mut self.task, |script| &mut script.name);
        words.clone_into(kept);
    }

    /// Whether its next fire is one the owner asked for by itself: a run
    /// of theirs at a time they chose, or a fire they retried. They may be
    /// waiting for it, so it isn't held back for memory (#1335). A space
    /// task's run is the broker's.
    #[must_use]
    pub fn asked_for(&self) -> bool {
        let once = matches!(self.when, ScheduleSpec::Once { .. });
        self.ledger.retried || (once && self.creator == Creator::Owner && self.space.is_none())
    }
}

/// What a schedule's record keeps beside its definition (WO-025): its
/// claimed fire, from the claim until the fire's result is delivered or
/// kept for the user.
///
/// A record holds one unresolved fire at most. A fire is claimed in the
/// same write that moves the cadence on, so one never happens without the
/// other, and the run is launched only once that write is committed. While
/// a fire's run is claimed or running, a later fire is skipped; while its
/// result waits to be delivered, a later fire's claim is refused. So a
/// record stays within one stored result, and nothing unresolved is ever
/// dropped to make room.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    /// Moves on with every write of the record: a claim made from an
    /// older read of it is refused.
    #[serde(default)]
    pub revision: u64,
    /// A one-shot whose fire has been claimed: never due again, and
    /// removed once that fire is resolved.
    #[serde(default)]
    pub exhausted: bool,
    /// The claimed fire not yet resolved, if there is one.
    #[serde(default)]
    pub occurrence: Option<Occurrence>,
    /// The owner retried its held fire, and it hasn't been claimed since:
    /// lifting a pause leaves it due, as the owner's, not a missed fire
    /// (WO-070).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retried: bool,
    /// When its last fire was due, in Unix seconds, if the owner stopped that
    /// one's run (#1584): until its next fire is claimed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<i64>,
}

impl Ledger {
    /// Resolves the fire in hand, if there is one: the next may be claimed. One
    /// whose run the owner stopped is noted as the last there was.
    pub fn resolve(&mut self) {
        self.stopped = self.occurrence.take().and_then(|fire| {
            let OccurrenceState::Finished { outcome } = &fire.state else {
                return None;
            };
            outcome.stopped_by_owner().then_some(fire.due)
        });
    }
}

/// One fire of a schedule, from its claim until it is resolved (WO-025).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    /// When it was due, in Unix seconds: with the schedule's id, it names
    /// the fire.
    pub due: i64,
    /// Whether it was claimed late, because the broker missed it.
    pub missed: bool,
    /// Where it has got to.
    pub state: OccurrenceState,
}

/// Where a claimed fire has got to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum OccurrenceState {
    /// Claimed, and its cadence moved on. A claim doesn't prove the run
    /// began.
    Claimed,
    /// Its run was started.
    Running,
    /// Its run ended, or never started: the result, kept until it is
    /// delivered or parked. A result is stored before it is delivered.
    Finished {
        /// What the run came to.
        outcome: Outcome,
    },
    /// Claimed or running when the broker stopped: whether its run began,
    /// ended, or acted is not known. It is never marked succeeded, never
    /// described as failed before doing anything, and never run again on
    /// its own: it holds its schedule until the owner marks it resolved
    /// or retries it as a new attempt.
    Unknown {
        /// Whether its run had been started.
        started: bool,
    },
    /// Held because a run was stopped: this fire's own, for trying to send a
    /// secret Hatchling keeps, its result kept for the owner, or, for a
    /// follow-up not yet run, the run that asked for it, whatever stopped it
    /// (a secret, the owner, or their pause). A schedule fires
    /// again on its own, and each fire is another run of tries, so it's
    /// never run again on its own: as with [`Self::Unknown`], it holds its
    /// schedule until the owner marks it resolved or retries it.
    Stopped {
        /// Whether it was this fire's own run that was stopped: `false` for
        /// a follow-up held before it ran, for the run that asked for it.
        started: bool,
    },
}

impl OccurrenceState {
    /// Whether it holds its schedule until the owner resolves or retries it:
    /// of unknown outcome, or stopped. One whose run was stopped for a secret
    /// does from its end on: its result may wait a while to be kept, and
    /// until then it's still [`Self::Finished`].
    #[must_use]
    pub const fn is_held(&self) -> bool {
        match self {
            Self::Unknown { .. } | Self::Stopped { .. } => true,
            Self::Finished { outcome } => outcome.stopped_for_a_secret(),
            Self::Claimed | Self::Running => false,
        }
    }
}

/// What a fire's run came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum Outcome {
    /// Its output, to deliver.
    Output {
        /// The output.
        text: String,
        /// The run that wrote it, by its cell id, when it ran in one: what
        /// it's delivered as coming from. `None` in a record from before
        /// this was kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
    },
    /// It failed.
    Failed {
        /// Why.
        reason: String,
        /// How its run ended, when the run could say: what the person is
        /// told. `None` in a record from before this was kept. Stored so
        /// that the version before this one reads it too.
        #[serde(flatten, with = "kept_ending")]
        ending: Option<crate::dispatcher::Ending>,
    },
    /// It didn't start.
    NotStarted {
        /// Why.
        reason: String,
    },
}

/// How a failed run's ending is stored.
///
/// A version that finds an ending it doesn't know can't read the schedule,
/// and one that can't be read stops them all: after a downgrade, none would
/// fire. So `ending` holds only what v0.13.0 knows, and one that came since
/// stands in `newer_ending` beside it, which that version skips.
mod kept_ending {
    use hatchling_core::run_failure::RunFailure;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::dispatcher::Ending;

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct Kept {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub(super) ending: Option<Ending>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub(super) newer_ending: Option<Ending>,
    }

    impl Kept {
        /// `ending` as it's stored.
        pub(super) fn of(ending: Option<Ending>) -> Self {
            let known = match ending {
                // Its agent says the same, as it exits.
                Some(Ending::KeyRefused { .. }) => {
                    Some(Ending::Exited(i32::from(RunFailure::KeyRefused.code())))
                }
                // Put back, it isn't stored: were it, as its agent says it.
                Some(Ending::CallsUsedUp { .. }) => {
                    let busy = i32::from(RunFailure::ModelBusy.code());
                    return Self::known(Some(Ending::Exited(busy)));
                }
                Some(Ending::OutOfMemory) | None => None,
                Some(
                    Ending::Exited(_)
                    | Ending::TimedOut
                    | Ending::Stopped(_)
                    | Ending::OwnerStopped
                    | Ending::Paused,
                ) => return Self::known(ending),
            };
            Self {
                ending: known,
                newer_ending: ending,
            }
        }

        const fn known(ending: Option<Ending>) -> Self {
            Self {
                ending,
                newer_ending: None,
            }
        }
    }

    // As serde calls it: by reference, whatever it's of.
    #[allow(clippy::ref_option, clippy::trivially_copy_pass_by_ref)]
    pub(super) fn serialize<S: Serializer>(
        ending: &Option<Ending>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        Kept::of(*ending).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Ending>, D::Error> {
        let kept = Kept::deserialize(deserializer)?;
        Ok(kept.newer_ending.or(kept.ending))
    }
}

impl Outcome {
    /// Whether it's a run stopped for trying to send a secret.
    #[must_use]
    pub const fn stopped_for_a_secret(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                ending: Some(crate::dispatcher::Ending::Stopped(_)),
                ..
            }
        )
    }

    /// Whether it's a run its owner stopped, by itself or as they removed what
    /// it was for (#1584).
    #[must_use]
    pub const fn stopped_by_owner(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                ending: Some(crate::dispatcher::Ending::OwnerStopped),
                ..
            }
        )
    }
}

/// A create, validated against the creator's grants at `now`: the
/// schedule to store, and its first fire.
///
/// Checks run in a fixed order, so each refusal names the first fault:
/// the task, the grant count, the timing, the grants, the delivery
/// channel, and finally whether it fires at all.
///
/// # Errors
///
/// Returns the [`ScheduleRefusal`] for the first fault.
pub fn validate(
    id: String,
    when: ScheduleSpec,
    task: String,
    grants: Vec<ScheduleGrant>,
    channel: String,
    held: &BTreeSet<ScheduleGrant>,
    now: Timestamp,
) -> Result<Schedule, ScheduleRefusal> {
    check_task(&task, &grants)?;
    let timing = Timing::parse(&when)?;
    check_grants(&grants, &channel, held)?;
    let first = timing.first(now)?;
    Ok(Schedule {
        id,
        when,
        task,
        grants,
        channel,
        next_due: first.as_second(),
        depth: 0,
        space: None,
        feed: None,
        creator: Creator::Owner,
        task_shown: false,
        from_outside: false,
        keeps_running: false,
        asked_by: None,
        asked_in: None,
        script: None,
        ledger: Ledger::default(),
    })
}

/// The task and grant-count checks every create runs first.
pub(crate) fn check_task(task: &str, grants: &[ScheduleGrant]) -> Result<(), ScheduleRefusal> {
    if task.trim().is_empty() || task.len() > MAX_TASK_BYTES {
        return Err(ScheduleRefusal::BadTask);
    }
    if grants.len() > MAX_GRANTS {
        return Err(ScheduleRefusal::TooManyGrants);
    }
    Ok(())
}

/// Subset-closure and the delivery channel: every grant is one `held`
/// holds, and the grants include sending on `channel`.
pub(crate) fn check_grants(
    grants: &[ScheduleGrant],
    channel: &str,
    held: &BTreeSet<ScheduleGrant>,
) -> Result<(), ScheduleRefusal> {
    if grants.iter().any(|grant| !held.contains(grant)) {
        return Err(ScheduleRefusal::ExceedsGrants);
    }
    let send = ScheduleGrant::ChannelSend {
        channel: channel.to_owned(),
    };
    if !grants.contains(&send) {
        return Err(ScheduleRefusal::ChannelNotGranted);
    }
    Ok(())
}

/// What the broker knows about a run that asks for a follow-up. None of
/// it comes from the request: the broker set it when it started the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowupParent<'a> {
    /// The run's own grants, as it was started with them.
    pub grants: &'a [ScheduleGrant],
    /// The channel its output goes to; the follow-up's goes there too.
    pub channel: &'a str,
    /// The run's depth in its follow-up chain.
    pub depth: u32,
}

/// A follow-up request from `parent`, validated at `now`: a one-shot
/// schedule `delay_secs` from now, one deeper in the chain.
///
/// This is subset-closure applied to the *run's* authority: the
/// follow-up may hold only grants the run holds, so a chain can only
/// narrow. The depth bound comes first, so a run at the bound is
/// refused whatever else it asks.
///
/// # Errors
///
/// [`ScheduleRefusal::MaxFollowupDepth`] at the bound,
/// [`ScheduleRefusal::BadDelay`] for a zero or over-long delay, then
/// the same refusals as [`validate`], with the run's grants as the
/// held set.
pub fn validate_followup(
    id: String,
    parent: &FollowupParent<'_>,
    task: String,
    delay_secs: u64,
    grants: Vec<ScheduleGrant>,
    now: Timestamp,
) -> Result<Schedule, ScheduleRefusal> {
    if parent.depth >= MAX_FOLLOWUP_DEPTH {
        return Err(ScheduleRefusal::MaxFollowupDepth);
    }
    if delay_secs == 0 || delay_secs > MAX_FOLLOWUP_DELAY_SECS {
        return Err(ScheduleRefusal::BadDelay);
    }
    // Whole seconds: the stored due time is in seconds, so a fractional
    // fire time would be due a fraction before the one-shot is spent, and
    // fire twice.
    let at = i64::try_from(delay_secs)
        .ok()
        .and_then(|secs| now.as_second().checked_add(secs))
        .and_then(|secs| Timestamp::from_second(secs).ok())
        .ok_or(ScheduleRefusal::BadDelay)?;
    let when = ScheduleSpec::Once {
        at: at.to_zoned(TimeZone::UTC).datetime().to_string(),
        tz: String::from("UTC"),
    };
    let held: BTreeSet<ScheduleGrant> = parent.grants.iter().cloned().collect();
    let mut schedule = validate(
        id,
        when,
        task,
        grants,
        parent.channel.to_owned(),
        &held,
        now,
    )?;
    schedule.depth = parent.depth.saturating_add(1);
    // A follow-up is asked for by a run, an agent session.
    schedule.creator = Creator::Agent;
    Ok(schedule)
}

/// A space task's run, validated at `now`: a one-shot schedule
/// due one second from now, bound to `space`.
///
/// Subset-closure again, one level down: the run may hold only grants
/// the space holds, so a task can never reach outside its space. The
/// dispatcher then narrows them once more, at fire time, to those the
/// creator still holds.
///
/// # Errors
///
/// The same refusals as [`validate`], with the space's grants as the held
/// set.
pub fn validate_space_task(
    id: String,
    space: &str,
    task: String,
    grants: Vec<ScheduleGrant>,
    channel: String,
    space_grants: &BTreeSet<ScheduleGrant>,
    now: Timestamp,
) -> Result<Schedule, ScheduleRefusal> {
    let at = now
        .as_second()
        .checked_add(1)
        .and_then(|secs| Timestamp::from_second(secs).ok())
        .ok_or(ScheduleRefusal::BadDelay)?;
    let when = ScheduleSpec::Once {
        at: at.to_zoned(TimeZone::UTC).datetime().to_string(),
        tz: String::from("UTC"),
    };
    let mut schedule = validate(id, when, task, grants, channel, space_grants, now)?;
    schedule.space = Some(space.to_owned());
    Ok(schedule)
}

/// The grants something was stored with, as they're named now.
///
/// Settings from before #1422 could name a server on this machine as
/// `127.0.0.1`, and what was stored then kept the name; they've been
/// written as `localhost` since. So an egress grant for `127.0.0.1` reads
/// as the one for `localhost`, at the same port, when that's the one in
/// `held`: the same server, which the same owner granted. A grant that's
/// held as it was stored, or neither way, stays as it is.
///
/// Every reader of stored grants reads them through this. A request made
/// now never does: what it names is checked as it's written.
#[must_use]
pub fn stored_grants(
    stored: &[ScheduleGrant],
    held: &BTreeSet<ScheduleGrant>,
) -> Vec<ScheduleGrant> {
    let mut read: Vec<ScheduleGrant> = Vec::with_capacity(stored.len());
    for grant in stored {
        let named = on_this_machine(grant)
            .filter(|named| held.contains(named) && !held.contains(grant))
            .unwrap_or_else(|| grant.clone());
        // Stored by both names, it's one grant.
        if named == *grant || !(stored.contains(&named) || read.contains(&named)) {
            read.push(named);
        }
    }
    read
}

/// The grant for `localhost` that `grant`, one for `127.0.0.1`, is now:
/// none for any other.
fn on_this_machine(grant: &ScheduleGrant) -> Option<ScheduleGrant> {
    let ScheduleGrant::Egress { destination } = grant else {
        return None;
    };
    let port = destination.strip_prefix("127.0.0.1:")?;
    Some(ScheduleGrant::Egress {
        destination: format!("localhost:{port}"),
    })
}

/// A run's grants at fire time: the schedule's grants the creator still
/// holds, and the ones since revoked.
///
/// This is the fire-time half of subset-closure. A grant revoked after
/// the schedule was created is not the run's to use, however the
/// schedule was stored. They're read as [`stored_grants`] says.
#[must_use]
pub fn effective_grants(
    grants: &[ScheduleGrant],
    held: &BTreeSet<ScheduleGrant>,
) -> (Vec<ScheduleGrant>, Vec<ScheduleGrant>) {
    stored_grants(grants, held)
        .into_iter()
        .partition(|grant| held.contains(grant))
}

#[cfg(test)]
mod tests {
    use crate::dispatcher::{Ending, SentTo};

    /// A deleted chat's schedule is of the chat it was asked in by the id
    /// that had, and by the one it comes back under (#1494).
    #[test]
    fn a_deleted_chats_schedule_is_of_it_by_both_its_ids() {
        let mut asked = AskedIn {
            chat_id: String::from("chat-new"),
            deleted: None,
            back: None,
            apart: None,
        };
        let is_of =
            |asked: &AskedIn| ["chat-new", "chat-old", "chat-other"].map(|id| asked.is_of(id));
        assert_eq!(is_of(&asked), [true, false, false], "never deleted");
        asked.back = Some(ComesBack {
            was: String::from("chat-old"),
            memory: ChatMemory::Shared,
            used_others: false,
        });
        assert_eq!(is_of(&asked), [true, true, false], "deleted");
    }

    /// Whether a deleted chat ever read others is taken for a yes unless what's
    /// kept is a plain no (#1494).
    #[test]
    fn a_chat_that_comes_back_read_others_unless_its_plainly_not_so() {
        use serde::de::IntoDeserializer as _;
        use serde::de::value::Error;
        assert_eq!(
            said_at_all(false.into_deserializer()),
            Ok::<_, Error>(false)
        );
        assert_eq!(said_at_all(true.into_deserializer()), Ok::<_, Error>(true));
        assert_eq!(said_at_all(().into_deserializer()), Ok::<_, Error>(true));
        assert_eq!(said_at_all("no".into_deserializer()), Ok::<_, Error>(true));
    }

    #[test]
    fn an_instant_is_read_on_a_zones_clock() {
        // 1_790_000_000 is 2026-09-21 14:13:20 UTC.
        assert_eq!(
            local_time(1_790_000_000, "UTC").as_deref(),
            Some("2026-09-21 14:13")
        );
        assert_eq!(
            local_time(1_790_000_000, "America/New_York").as_deref(),
            Some("2026-09-21 10:13")
        );
        assert_eq!(local_time(1_790_000_000, "Mars/Olympus"), None);
        assert_eq!(local_time(i64::MAX, "UTC"), None);
    }

    /// What waits for the owner holds its schedule, and nothing else does:
    /// one that's going on, or that ended on its own, well or not.
    #[test]
    fn only_what_waits_for_the_owner_holds_its_schedule() {
        let ended = |ending| OccurrenceState::Finished {
            outcome: Outcome::Failed {
                reason: String::from("it ended"),
                ending,
            },
        };
        let sent = Ending::Stopped(SentTo::Website);
        for (state, held) in [
            (OccurrenceState::Claimed, false),
            (OccurrenceState::Running, false),
            (ended(None), false),
            (ended(Some(Ending::TimedOut)), false),
            (ended(Some(sent)), true),
            (OccurrenceState::Stopped { started: false }, true),
        ] {
            assert_eq!(state.is_held(), held, "{state:?}");
        }
    }

    /// An ending v0.13.0 doesn't know is stored beside one it does, or none,
    /// and it's the newer that's read back.
    #[test]
    fn an_ending_is_stored_as_the_version_before_knows_it() {
        use serde::de::value::{Error, MapDeserializer};
        use serde::de::{Deserializer, IntoDeserializer, Visitor};
        /// A field that's there, as JSON gives one.
        struct Given(&'static str);
        impl IntoDeserializer<'_, Error> for Given {
            type Deserializer = Self;
            fn into_deserializer(self) -> Self {
                self
            }
        }
        impl<'de> Deserializer<'de> for Given {
            type Error = Error;
            fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
                visitor.visit_some(self.0.into_deserializer())
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str
                string bytes byte_buf option unit unit_struct newtype_struct seq
                tuple tuple_struct map struct enum identifier ignored_any
            }
        }
        let refused = Some(Ending::KeyRefused { acted: true });
        let memory = Some(Ending::OutOfMemory);
        for (ending, known, newer) in [
            (refused, Some(Ending::Exited(68)), refused),
            (memory, None, memory),
            (
                Some(Ending::CallsUsedUp { until: 9 }),
                Some(Ending::Exited(86)),
                None,
            ),
            (Some(Ending::TimedOut), Some(Ending::TimedOut), None),
            (None, None, None),
        ] {
            let kept = kept_ending::Kept::of(ending);
            assert_eq!((kept.ending, kept.newer_ending), (known, newer));
        }
        let read = |entries: Vec<(&'static str, &'static str)>| {
            let entries = entries
                .into_iter()
                .map(|(name, value)| (name, Given(value)));
            let stored = MapDeserializer::<_, Error>::new(entries);
            kept_ending::deserialize(stored).unwrap()
        };
        assert_eq!(read(vec![]), None);
        assert_eq!(read(vec![("ending", "paused")]), Some(Ending::Paused));
        let both = vec![("ending", "timed-out"), ("newer_ending", "out-of-memory")];
        assert_eq!(read(both), memory);
    }

    /// Today and tomorrow are days on the zone's own calendar: the date
    /// there, not the date in UTC, and one day on however long the day is.
    #[test]
    fn a_date_some_days_on_is_a_calendar_day_on_the_zones_clock() {
        let at = |instant: &str| instant.parse::<Timestamp>().unwrap().as_second();
        let late = at("2026-11-11T23:30:00Z");
        assert_eq!(local_date(late, "UTC", 0).as_deref(), Some("2026-11-11"));
        assert_eq!(local_date(late, "UTC", 1).as_deref(), Some("2026-11-12"));
        assert_eq!(local_date(late, "UTC", -1).as_deref(), Some("2026-11-10"));
        assert_eq!(
            local_date(late, "Asia/Tokyo", 0).as_deref(),
            Some("2026-11-12"),
            "already tomorrow there"
        );
        assert_eq!(
            local_date(late, "America/New_York", 1).as_deref(),
            Some("2026-11-12")
        );
        assert_eq!(
            local_date(at("2026-12-31T12:00:00Z"), "UTC", 1).as_deref(),
            Some("2027-01-01")
        );
        // The clocks go back in New York on 2026-11-01, a day of 25 hours:
        // half past midnight and a day on is the 2nd, not still the 1st.
        let long_day = at("2026-11-01T04:30:00Z");
        assert_eq!(
            local_date(long_day, "America/New_York", 0).as_deref(),
            Some("2026-11-01")
        );
        assert_eq!(
            local_date(long_day, "America/New_York", 1).as_deref(),
            Some("2026-11-02")
        );
        assert_eq!(local_date(late, "Mars/Olympus", 0), None);
        assert_eq!(local_date(late, "", 0), None);
        assert_eq!(local_date(i64::MAX, "UTC", 0), None);
    }

    #[test]
    fn recent_dates_count_back_from_the_day_on_a_zones_clock() {
        // 1_790_000_000 is 2026-09-21 14:13:20 UTC; 1_789_960_000 is
        // 2026-09-21 03:06:40 UTC, still the 20th in New York.
        assert_eq!(
            recent_dates(1_790_000_000, Some("UTC"), 3),
            ["2026-09-21", "2026-09-20", "2026-09-19"]
        );
        assert_eq!(
            recent_dates(1_789_960_000, Some("America/New_York"), 2),
            ["2026-09-20", "2026-09-19"]
        );
        assert_eq!(
            recent_dates(1_790_000_000, Some("UTC"), 0),
            Vec::<String>::new()
        );
        assert_eq!(recent_dates(1_790_000_000, None, 1).len(), 1);
        assert_eq!(
            recent_dates(1_790_000_000, Some("Mars/Olympus"), 3),
            Vec::<String>::new()
        );
        assert_eq!(recent_dates(i64::MAX, Some("UTC"), 3), Vec::<String>::new());
        // Near the first day there is, it stops there.
        let first = recent_dates(Timestamp::MIN.as_second(), Some("UTC"), 5);
        assert!(!first.is_empty() && first.len() < 5, "{first:?}");
    }

    #[test]
    fn a_day_and_a_month_start_at_midnight_on_a_zones_clock() {
        // 2026-09-21 14:13:20 UTC.
        assert_eq!(
            day_and_month_start(1_790_000_000, Some("UTC")),
            Some(PeriodStart {
                day: 1_789_948_800,
                month: 1_788_220_800,
                month_of: String::from("2026-09"),
            })
        );
        // 2026-09-21 03:06:40 UTC is the 20th in New York, four hours
        // behind.
        assert_eq!(
            day_and_month_start(1_789_960_000, Some("America/New_York")),
            Some(PeriodStart {
                day: 1_789_876_800,
                month: 1_788_235_200,
                month_of: String::from("2026-09"),
            })
        );
        // On the 1st, the day and the month begin together.
        let first = day_and_month_start(1_788_220_800 + 60, Some("UTC")).unwrap();
        assert_eq!((first.day, first.month), (1_788_220_800, 1_788_220_800));
        assert!(day_and_month_start(1_790_000_000, None).is_some());
        assert_eq!(
            day_and_month_start(1_790_000_000, Some("Mars/Olympus")),
            None
        );
        assert_eq!(day_and_month_start(i64::MAX, Some("UTC")), None);
    }

    #[test]
    fn this_machines_zone_is_one_the_broker_knows() {
        // The machine's own, as the zone database reads it: on a machine
        // that names none, nothing.
        let zone = system_zone();
        assert_eq!(zone, TimeZone::system().iana_name().map(str::to_owned));
        if let Some(name) = zone {
            assert!(timezone(&name).is_ok(), "{name}");
        }
    }

    use super::*;

    #[test]
    fn the_owner_reaches_every_schedule_and_the_agent_only_its_own() {
        assert!(Creator::Owner.reaches(Creator::Owner));
        assert!(Creator::Owner.reaches(Creator::Agent));
        assert!(Creator::Agent.reaches(Creator::Agent));
        assert!(!Creator::Agent.reaches(Creator::Owner));
        assert_eq!(Creator::default(), Creator::Owner);
    }

    #[test]
    fn a_timezone_is_named_and_known_or_refused_by_name() {
        for blank in ["", " ", "\t"] {
            assert_eq!(
                timezone(blank).unwrap_err(),
                ScheduleRefusal::MissingTimezone,
                "{blank:?}"
            );
        }
        assert_eq!(
            timezone("Nowhere/Atlantis").unwrap_err(),
            ScheduleRefusal::UnknownTimezone
        );
        assert_eq!(
            timezone(" Europe/Berlin ").unwrap().iana_name(),
            Some("Europe/Berlin")
        );
    }

    fn now() -> Timestamp {
        // 2026-09-21T14:13:20Z
        Timestamp::from_second(1_790_000_000).unwrap()
    }

    fn cron(expr: &str, tz: Option<&str>) -> ScheduleSpec {
        ScheduleSpec::Cron {
            expr: expr.to_owned(),
            tz: tz.unwrap_or_default().to_owned(),
        }
    }

    fn send(channel: &str) -> ScheduleGrant {
        ScheduleGrant::ChannelSend {
            channel: channel.to_owned(),
        }
    }

    fn egress(destination: &str) -> ScheduleGrant {
        ScheduleGrant::Egress {
            destination: destination.to_owned(),
        }
    }

    fn held() -> BTreeSet<ScheduleGrant> {
        BTreeSet::from([send("local"), egress("api.example.com:443")])
    }

    fn create(
        when: ScheduleSpec,
        task: &str,
        grants: Vec<ScheduleGrant>,
    ) -> Result<Schedule, ScheduleRefusal> {
        validate(
            String::from("sch-1"),
            when,
            task.to_owned(),
            grants,
            String::from("local"),
            &held(),
            now(),
        )
    }

    #[test]
    fn a_valid_cron_schedule_is_stored_with_its_first_fire() {
        let schedule = create(
            cron("0 9 * * *", Some("Europe/Berlin")),
            "summarize the inbox",
            vec![send("local"), egress("api.example.com:443")],
        )
        .unwrap();
        assert_eq!(schedule.id, "sch-1");
        assert_eq!(schedule.channel, "local");
        // 09:00 Berlin (CEST, UTC+2) on 2026-09-22.
        assert_eq!(
            schedule.due().map(|t| t.to_string()),
            Some(String::from("2026-09-22T07:00:00Z"))
        );
    }

    #[test]
    fn a_one_shot_resolves_its_local_time() {
        let schedule = create(
            ScheduleSpec::Once {
                at: String::from("2026-10-01T09:00"),
                tz: String::from("America/New_York"),
            },
            "ping",
            vec![send("local")],
        )
        .unwrap();
        assert_eq!(
            schedule.due().map(|t| t.to_string()),
            Some(String::from("2026-10-01T13:00:00Z"))
        );
    }

    fn ok() -> Vec<ScheduleGrant> {
        vec![send("local")]
    }

    fn once(at: &str, tz: Option<&str>) -> ScheduleSpec {
        ScheduleSpec::Once {
            at: at.to_owned(),
            tz: tz.unwrap_or_default().to_owned(),
        }
    }

    #[test]
    fn one_shot_refusals_name_their_fault() {
        for (spec, refusal) in [
            (
                once("2026-01-01T09:00", Some("UTC")),
                ScheduleRefusal::NotInFuture,
            ),
            // Inside New York's spring-forward gap: no such local time.
            (
                once("2027-03-14T02:30", Some("America/New_York")),
                ScheduleRefusal::NotInFuture,
            ),
            (once("tomorrow", Some("UTC")), ScheduleRefusal::InvalidSpec),
            (
                once("2027-01-01T09:00", None),
                ScheduleRefusal::MissingTimezone,
            ),
        ] {
            assert_eq!(
                create(spec.clone(), "t", ok()).err(),
                Some(refusal),
                "{spec:?}"
            );
        }
    }

    #[test]
    fn every_refusal_names_its_fault() {
        let cases: Vec<(Result<Schedule, ScheduleRefusal>, ScheduleRefusal)> = vec![
            (
                create(cron("0 9 * * *", Some("UTC")), "", ok()),
                ScheduleRefusal::BadTask,
            ),
            (
                create(cron("0 9 * * *", Some("UTC")), "   ", ok()),
                ScheduleRefusal::BadTask,
            ),
            (
                create(
                    cron("0 9 * * *", Some("UTC")),
                    &"x".repeat(MAX_TASK_BYTES + 1),
                    ok(),
                ),
                ScheduleRefusal::BadTask,
            ),
            (
                create(
                    cron("0 9 * * *", Some("UTC")),
                    "t",
                    vec![send("local"); MAX_GRANTS + 1],
                ),
                ScheduleRefusal::TooManyGrants,
            ),
            (
                create(cron("0 9 * * *", None), "t", ok()),
                ScheduleRefusal::MissingTimezone,
            ),
            (
                create(cron("0 9 * * *", Some(" ")), "t", ok()),
                ScheduleRefusal::MissingTimezone,
            ),
            (
                create(cron("0 9 * * *", Some("Mars/Olympus")), "t", ok()),
                ScheduleRefusal::UnknownTimezone,
            ),
            (
                create(cron("0 25 * * *", Some("UTC")), "t", ok()),
                ScheduleRefusal::InvalidSpec,
            ),
            (
                create(cron("0 0 31 2 *", Some("UTC")), "t", ok()),
                ScheduleRefusal::InvalidSpec,
            ),
            (
                create(
                    cron("0 9 * * *", Some("UTC")),
                    "t",
                    vec![send("local"), egress("evil.example:443")],
                ),
                ScheduleRefusal::ExceedsGrants,
            ),
            (
                create(
                    cron("0 9 * * *", Some("UTC")),
                    "t",
                    vec![egress("api.example.com:443")],
                ),
                ScheduleRefusal::ChannelNotGranted,
            ),
        ];
        for (index, (result, refusal)) in cases.into_iter().enumerate() {
            assert_eq!(result.err(), Some(refusal), "case {index}");
        }
        // At the bounds: accepted.
        assert!(
            create(
                cron("0 9 * * *", Some("UTC")),
                &"x".repeat(MAX_TASK_BYTES),
                ok()
            )
            .is_ok()
        );
        let mut at_bound = vec![send("local"); MAX_GRANTS];
        at_bound.truncate(MAX_GRANTS);
        assert!(create(cron("0 9 * * *", Some("UTC")), "t", at_bound).is_ok());
        assert_eq!((MAX_TASK_BYTES, MAX_GRANTS), (4096, 64));
    }

    #[test]
    fn a_revoked_grant_is_not_the_run_s_to_use() {
        let grants = vec![send("local"), egress("api.example.com:443")];
        let (kept, revoked) = effective_grants(&grants, &held());
        assert_eq!(kept, grants);
        assert!(revoked.is_empty());
        let after_revocation = BTreeSet::from([send("local")]);
        let (kept, revoked) = effective_grants(&grants, &after_revocation);
        assert_eq!(kept, [send("local")]);
        assert_eq!(revoked, [egress("api.example.com:443")]);
    }

    /// A grant stored while the settings named this machine as `127.0.0.1`
    /// is the one for `localhost` they name since (#1422), once, and only
    /// when that's held.
    #[test]
    fn a_grant_stored_by_number_is_the_one_held_by_name() {
        let (number, name) = (egress("127.0.0.1:8080"), egress("localhost:8080"));
        let held = BTreeSet::from([send("local"), name.clone()]);
        let stored = [send("local"), number.clone()];
        let read = stored_grants(&stored, &held);
        assert_eq!(read, [send("local"), name.clone()]);
        assert_eq!(effective_grants(&stored, &held), (read, Vec::new()));
        for both in [
            [number.clone(), name.clone()],
            [name.clone(), number.clone()],
            [number.clone(), number.clone()],
        ] {
            assert_eq!(
                stored_grants(&both, &held),
                std::slice::from_ref(&name),
                "{both:?}"
            );
        }
        // Settings not written again yet hold it by number: it stays so.
        let before = BTreeSet::from([number.clone()]);
        assert_eq!(
            stored_grants(&stored, &before),
            [send("local"), number.clone()]
        );
        assert_eq!(
            effective_grants(std::slice::from_ref(&name), &before).1,
            [name],
            "never the other way"
        );
        // Neither way held, or another port or host: withheld, as it was.
        for other in [
            number,
            egress("127.0.0.1:80801"),
            egress("127.0.0.11:8080"),
            egress("a.127.0.0.1:8080"),
        ] {
            let held = BTreeSet::from([egress("localhost:80")]);
            let stored = [other];
            assert_eq!(stored_grants(&stored, &held), stored);
            assert_eq!(
                effective_grants(&stored, &held),
                (Vec::new(), stored.to_vec())
            );
        }
    }

    /// Asked for now, `127.0.0.1` is a server nobody holds a grant for: only
    /// a stored grant is read as `localhost`.
    #[test]
    fn a_grant_asked_for_now_by_number_is_refused() {
        let held = BTreeSet::from([send("local"), egress("localhost:8080")]);
        let ask = |destination: &str| {
            validate(
                String::from("sch-1"),
                cron("0 9 * * *", Some("UTC")),
                String::from("t"),
                vec![send("local"), egress(destination)],
                String::from("local"),
                &held,
                now(),
            )
        };
        assert_eq!(
            ask("127.0.0.1:8080").err(),
            Some(ScheduleRefusal::ExceedsGrants)
        );
        assert!(ask("localhost:8080").is_ok());
    }

    fn followup(
        depth: u32,
        run_grants: &[ScheduleGrant],
        delay_secs: u64,
        grants: Vec<ScheduleGrant>,
    ) -> Result<Schedule, ScheduleRefusal> {
        validate_followup(
            String::from("sch-f"),
            &FollowupParent {
                grants: run_grants,
                channel: "local",
                depth,
            },
            String::from("look again"),
            delay_secs,
            grants,
            now(),
        )
    }

    #[test]
    fn a_followup_is_a_one_shot_one_deeper_on_the_run_s_channel() {
        let run = [send("local"), egress("api.example.com:443")];
        let schedule = followup(2, &run, 600, vec![send("local")]).unwrap();
        assert_eq!(schedule.id, "sch-f");
        assert_eq!(schedule.task, "look again");
        assert_eq!(schedule.channel, "local");
        assert_eq!(schedule.grants, [send("local")]);
        assert_eq!(schedule.depth, 3);
        assert_eq!(schedule.next_due, now().as_second() + 600);
        assert!(Timing::parse(&schedule.when).unwrap().is_once());
        assert_eq!(
            schedule.when,
            ScheduleSpec::Once {
                at: String::from("2026-09-21T14:23:20"),
                tz: String::from("UTC"),
            }
        );
        // A created schedule starts every chain at depth 0.
        let created = create(cron("0 9 * * *", Some("UTC")), "t", ok()).unwrap();
        assert_eq!(created.depth, 0);
    }

    #[test]
    fn a_followup_from_a_sub_second_clock_fires_once_on_a_whole_second() {
        let run = [send("local")];
        let now = Timestamp::from_second(1_790_000_000)
            .unwrap()
            .checked_add(jiff::SignedDuration::from_millis(750))
            .unwrap();
        let schedule = validate_followup(
            String::from("sch-f"),
            &FollowupParent {
                grants: &run,
                channel: "local",
                depth: 0,
            },
            String::from("t"),
            60,
            vec![send("local")],
            now,
        )
        .unwrap();
        assert_eq!(schedule.next_due, 1_790_000_060);
        let due = schedule.due().unwrap();
        let timing = Timing::parse(&schedule.when).unwrap();
        // Fired at its due second, it has no fire after: it is spent.
        assert_eq!(timing.next_after(due), None);
        assert_eq!(timing.next_after(now), Some(due));
    }

    #[test]
    fn a_followup_may_not_hold_more_than_its_run() {
        // The privilege pump: the creator holds the egress grant, but the
        // run asking for the follow-up does not, so neither may it.
        let run = [send("local")];
        assert!(held().contains(&egress("api.example.com:443")));
        assert_eq!(
            followup(
                0,
                &run,
                60,
                vec![send("local"), egress("api.example.com:443")]
            )
            .err(),
            Some(ScheduleRefusal::ExceedsGrants)
        );
        // Its output goes where the run's does, and it must be able to.
        assert_eq!(
            followup(0, &[send("local"), send("ops")], 60, vec![send("ops")]).err(),
            Some(ScheduleRefusal::ChannelNotGranted)
        );
        assert_eq!(
            followup(0, &run, 60, vec![send("local")]).map(|s| s.grants),
            Ok(vec![send("local")])
        );
    }

    #[test]
    fn the_depth_bound_ends_the_chain() {
        let run = [send("local")];
        // Depth 0 is a schedule's own run; MAX_FOLLOWUP_DEPTH - 1 is the
        // last that may ask.
        let mut depth = 0;
        while let Ok(next) = followup(depth, &run, 60, vec![send("local")]) {
            assert_eq!(next.depth, depth + 1);
            depth = next.depth;
        }
        assert_eq!(depth, MAX_FOLLOWUP_DEPTH, "the chain stops at the bound");
        // At the bound the refusal comes first, whatever else is wrong.
        assert_eq!(
            followup(MAX_FOLLOWUP_DEPTH, &run, 0, vec![egress("evil:1")]).err(),
            Some(ScheduleRefusal::MaxFollowupDepth)
        );
        assert_eq!(
            followup(u32::MAX, &run, 60, vec![send("local")]).err(),
            Some(ScheduleRefusal::MaxFollowupDepth)
        );
        assert_eq!(MAX_FOLLOWUP_DEPTH, 5);
    }

    #[test]
    fn a_followup_delay_is_bounded() {
        let run = [send("local")];
        for delay in [0, MAX_FOLLOWUP_DELAY_SECS + 1, u64::MAX] {
            assert_eq!(
                followup(0, &run, delay, vec![send("local")]).err(),
                Some(ScheduleRefusal::BadDelay),
                "{delay}"
            );
        }
        for delay in [1, MAX_FOLLOWUP_DELAY_SECS] {
            let schedule = followup(0, &run, delay, vec![send("local")]).unwrap();
            assert_eq!(
                schedule.next_due,
                now().as_second() + i64::try_from(delay).unwrap()
            );
        }
        assert_eq!(MAX_FOLLOWUP_DELAY_SECS, 86_400);
        // The task is checked as for any schedule.
        assert_eq!(
            validate_followup(
                String::from("sch-f"),
                &FollowupParent {
                    grants: &run,
                    channel: "local",
                    depth: 0,
                },
                String::new(),
                60,
                vec![send("local")],
                now(),
            )
            .err(),
            Some(ScheduleRefusal::BadTask)
        );
    }

    #[test]
    fn timings_report_their_next_fire() {
        let once = Timing::parse(&ScheduleSpec::Once {
            at: String::from("2026-09-21T14:14"),
            tz: String::from("UTC"),
        })
        .unwrap();
        assert!(once.is_once());
        let at = once.next_after(now()).unwrap();
        assert_eq!(at.to_string(), "2026-09-21T14:14:00Z");
        assert_eq!(once.next_after(at), None, "a one-shot fires once");
        let every = Timing::parse(&cron("* * * * *", Some("UTC"))).unwrap();
        assert!(!every.is_once());
        assert_eq!(
            every.next_after(now()).map(|t| t.to_string()),
            Some(String::from("2026-09-21T14:14:00Z"))
        );
    }
}
