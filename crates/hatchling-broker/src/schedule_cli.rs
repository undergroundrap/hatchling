//! `hatchling-broker schedule`: the owner's scheduled work from a shell.
//!
//! A client of the local API, as the app is. Run as the owner, without
//! `sudo`: the API socket admits the owner by the kernel's credentials,
//! and the broker decides everything. A schedule added here gets the
//! connection's grants, the ones a chat message's run has, and delivers to
//! the local chat, exactly as one added in the app.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use hatchling_core::cli::EX_USAGE;
use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::ui::parts::Parts;
use hatchling_core::ui::{
    ActionRefusal, UI_SCHEMA_VERSION, UiAction, UiActionResult, UiRequest, UiResponse,
};
use hatchling_core::{
    HeldHook, HookSource, ScheduleGrant, ScheduleOp, ScheduleRefusal, ScheduleResult, ScheduleSpec,
};

/// Where `scripts/install.sh` has the broker put its API socket.
pub const INSTALLED_API_SOCKET: &str = "/var/lib/hatchling/api.sock";

/// How long the broker has to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The usage, for a command that doesn't parse.
pub const USAGE: &str = "\
Usage:
  hatchling-broker schedule list
  hatchling-broker schedule add <task> <when> [--tz <zone>]
  hatchling-broker schedule remove <id>    a schedule, or one that starts on
                                           an event (hk-..., the whole id)
  hatchling-broker schedule retry <id>     run one on hold again
  hatchling-broker schedule resolve <id>   let one on hold go, without that:
                                           one that runs once is removed,
                                           and one that starts on an event
                                           (hk-...) can start again

<when> is one of:
  --at \"YYYY-MM-DD HH:MM\"   once
  --every <minutes>m        every 1 to 59 minutes
  --daily HH:MM             every day
  --weekdays HH:MM          Monday to Friday
  --cron \"<expr>\"           minute hour day-of-month month day-of-week

Run it as yourself, not with sudo. Times are in this machine's time zone
unless --tz names another. The work runs as a chat message's would, and its
results arrive in the chat.";

/// One parsed `schedule` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// List the schedules.
    List,
    /// Add `task` at `when`.
    Add {
        /// What the run is asked to do.
        task: String,
        /// When.
        when: ScheduleSpec,
    },
    /// Remove the schedule `id`.
    Remove {
        /// Its id.
        id: String,
    },
    /// Run the fire held on the schedule `id` again.
    Retry {
        /// Its id.
        id: String,
    },
    /// Take the schedule `id` off hold, without running what was held.
    Resolve {
        /// Its id.
        id: String,
    },
}

/// Parses the arguments after `schedule`, with `zone` the time zone to use
/// when `--tz` names none.
///
/// # Errors
///
/// What's wrong, in a sentence.
pub fn parse(args: &[String], zone: Option<String>) -> Result<Command, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["list"] => Ok(Command::List),
        ["remove", id] => Ok(Command::Remove {
            id: (*id).to_owned(),
        }),
        ["retry", id] => Ok(Command::Retry {
            id: (*id).to_owned(),
        }),
        ["resolve", id] => Ok(Command::Resolve {
            id: (*id).to_owned(),
        }),
        ["add", task, flag, value, rest @ ..] => {
            let tz = match rest {
                [] => zone.ok_or_else(|| {
                    String::from(
                        "this machine names no time zone: add --tz, such as --tz Europe/Berlin",
                    )
                })?,
                ["--tz", tz] => (*tz).to_owned(),
                _ => return Err(String::from("after the timing, only --tz <zone>")),
            };
            Ok(Command::Add {
                task: (*task).to_owned(),
                when: when(flag, value, tz)?,
            })
        }
        _ => Err(String::from("not a schedule command")),
    }
}

/// `HH:MM` as hour and minute.
fn clock(value: &str) -> Option<(u8, u8)> {
    let (hour, minute) = value.split_once(':')?;
    let digits = |text: &str| text.len() == 2 && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(hour) || !digits(minute) {
        return None;
    }
    let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// The timing `flag value` names, in `tz`.
pub(crate) fn when(flag: &str, value: &str, tz: String) -> Result<ScheduleSpec, String> {
    let cron = |expr: String| ScheduleSpec::Cron {
        expr,
        tz: tz.clone(),
    };
    match flag {
        "--at" => {
            let (date, time) = value
                .split_once(' ')
                .filter(|(date, time)| date.len() == 10 && clock(time).is_some())
                .ok_or_else(|| String::from("--at takes \"YYYY-MM-DD HH:MM\""))?;
            Ok(ScheduleSpec::Once {
                at: format!("{date}T{time}"),
                tz,
            })
        }
        "--every" => {
            let minutes: u8 = value
                .strip_suffix('m')
                .and_then(|count| count.parse().ok())
                .filter(|count| (1..60).contains(count))
                .ok_or_else(|| String::from("--every takes 1m to 59m"))?;
            Ok(cron(if minutes == 1 {
                String::from("* * * * *")
            } else {
                format!("*/{minutes} * * * *")
            }))
        }
        "--daily" | "--weekdays" => {
            let (hour, minute) =
                clock(value).ok_or_else(|| format!("{flag} takes a time, HH:MM"))?;
            let days = if flag == "--daily" { "*" } else { "1-5" };
            Ok(cron(format!("{minute} {hour} * * {days}")))
        }
        "--cron" => {
            if value.split_whitespace().count() != 5 {
                return Err(String::from(
                    "--cron takes five fields: minute hour day-of-month month day-of-week",
                ));
            }
            Ok(cron(value.split_whitespace().collect::<Vec<_>>().join(" ")))
        }
        _ => Err(format!(
            "{flag} isn't a timing: use --at, --every, --daily, --weekdays or --cron"
        )),
    }
}

/// What [`ask`] says when the connection may not do what was asked.
const NOT_GRANTED: &str = "this connection may not change schedules";

/// Says hello on `stream`, then asks the broker `op`: the welcome's grants
/// and the answer. `op` is given the grants when it's a create.
///
/// # Errors
///
/// What went wrong, in a sentence.
pub fn ask(
    stream: &UnixStream,
    op: impl FnOnce(&[ScheduleGrant]) -> ScheduleOp,
) -> Result<ScheduleResult, String> {
    let send = |request: &UiRequest| {
        let bytes = serde_json::to_vec(request).map_err(|error| error.to_string())?;
        write_frame(stream, &bytes).map_err(|error| format!("couldn't reach the broker: {error}"))
    };
    let receive = || -> Result<UiResponse, String> {
        let bytes = read_frame(stream).map_err(|_| {
            String::from(
                "the broker closed the connection: run this as Hatchling's owner, without sudo",
            )
        })?;
        serde_json::from_slice(&bytes)
            .map_err(|_| String::from("the broker answered with something this command can't read"))
    };
    send(&UiRequest::Hello {
        schema_version: UI_SCHEMA_VERSION,
        client: String::from("hatchling-broker schedule"),
        token: None,
        side_chats: false,
    })?;
    let grants = match receive()? {
        UiResponse::Welcome { grants, .. } => grants,
        UiResponse::Incompatible { message, .. } => return Err(message),
        UiResponse::Event(_)
        | UiResponse::ActionPart { .. }
        | UiResponse::ActionResult { .. }
        | UiResponse::Call { .. } => {
            return Err(String::from("the broker didn't say hello"));
        }
    };
    let request_id = String::from("schedule-1");
    send(&UiRequest::Action {
        request_id: request_id.clone(),
        action: UiAction::ManageSchedule { op: op(&grants) },
    })?;
    let mut parts = Parts::default();
    // Nothing is subscribed to, but whatever else arrives isn't the answer.
    let result = loop {
        if let Some(result) = parts.take(&request_id, receive()?) {
            break result;
        }
    };
    if let UiActionResult::Schedule { outcome } = result {
        Ok(outcome)
    } else if let UiActionResult::Refused { reason } = result {
        Err(String::from(if reason == ActionRefusal::NotGranted {
            NOT_GRANTED
        } else {
            "the broker couldn't answer that"
        }))
    } else {
        Err(String::from("the broker answered with something else"))
    }
}

/// Why the broker refused, in words.
const fn refusal(reason: ScheduleRefusal) -> &'static str {
    match reason {
        ScheduleRefusal::ExceedsGrants | ScheduleRefusal::TooManyGrants => {
            "this connection may not give a schedule those permissions"
        }
        ScheduleRefusal::MissingTimezone => "the schedule needs a time zone: add --tz",
        ScheduleRefusal::UnknownTimezone => "the broker doesn't know that time zone",
        ScheduleRefusal::InvalidSpec => "that timing never happens",
        ScheduleRefusal::NotInFuture => {
            "that time has passed, or doesn't exist there (a daylight-saving change)"
        }
        ScheduleRefusal::ChannelNotGranted => "this connection may not post in the chat",
        ScheduleRefusal::BadTask => "say what should happen, in fewer words",
        ScheduleRefusal::Full => "Hatchling keeps as many schedules as it can: remove one first",
        ScheduleRefusal::UnknownSource
        | ScheduleRefusal::MaxFollowupDepth
        | ScheduleRefusal::FollowupTaken
        | ScheduleRefusal::BadDelay => "the broker refused it",
    }
}

/// What a listing with a schedule on hold ends with.
const HELD: &str = "One that's held waits for you. `hatchling-broker schedule retry <id>` runs it again. `hatchling-broker schedule resolve <id>` lets it go without that: one that repeats carries on, and one that runs once is removed.";

/// What a listing with a hook on hold ends with.
const HELD_HOOK: &str = "`hatchling-broker schedule resolve <id>`, with the whole id, takes one that starts on an event off hold: it starts the next time that happens.";

/// The same, while no hook can start.
const HELD_HOOK_LATER: &str = "`hatchling-broker schedule resolve <id>`, with the whole id, takes one that starts on an event off hold. None starts until Hatchling can read everything that's scheduled.";

/// What's said of a hook let go while no hook can start.
const NONE_STARTS: &str = "Nothing that starts on an event does yet: Hatchling can't read everything that's scheduled. `sudo hatchling-broker doctor` says what to do.";

/// What a listing ends with when some hooks can't be read.
const HOOKS_UNREAD: &str = "Nothing that starts on an event is running: Hatchling can't read what's set to. `sudo hatchling-broker doctor` says what to do.";

/// How much of a schedule's id a listing shows, and enough to name it.
const SHORT_ID: usize = 12;

/// `id` as a listing shows it.
fn short(id: &str) -> String {
    id.chars().take(SHORT_ID).collect()
}

/// The day names a cron day of the week stands for, Sunday first.
const DAY_NAMES: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// `when` in words: the timings this command and the app make read back,
/// any other cron as itself.
pub(crate) fn describe(when: &ScheduleSpec) -> String {
    let (expr, tz) = match when {
        ScheduleSpec::Once { at, tz } => {
            return format!("Once, {} ({tz})", at.replace('T', " at "));
        }
        ScheduleSpec::Cron { expr, tz } => (expr, tz),
    };
    let fields: Vec<&str> = expr.split(' ').collect();
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let words = match fields.as_slice() {
        ["*", "*", "*", "*", "*"] => Some(String::from("Every minute")),
        [minute, "*", "*", "*", "*"] => minute
            .strip_prefix("*/")
            .filter(|step| digits(step))
            .map(|step| format!("Every {step} minutes")),
        [minute, hour, "*", "*", day] if digits(minute) && digits(hour) => {
            let time = format!("{hour:0>2}:{minute:0>2}");
            match *day {
                "*" => Some(format!("Every day at {time}")),
                "1-5" => Some(format!("Weekdays at {time}")),
                day => day
                    .parse::<usize>()
                    .ok()
                    .and_then(|day| DAY_NAMES.get(day))
                    .map(|name| format!("Every {name} at {time}")),
            }
        }
        _ => None,
    };
    format!("{} ({tz})", words.unwrap_or_else(|| format!("cron {expr}")))
}

/// The one schedule in `schedules` whose id starts with `prefix`.
///
/// # Errors
///
/// None does, or more than one: in words.
fn named(prefix: &str, schedules: &[hatchling_core::ScheduleSummary]) -> Result<String, String> {
    let mut matches = schedules
        .iter()
        .filter(|schedule| schedule.id.starts_with(prefix));
    match (matches.next(), matches.next()) {
        (Some(only), None) => Ok(only.id.clone()),
        (None, _) => Err(format!("there's no schedule {prefix}")),
        (Some(_), Some(_)) => Err(format!(
            "{prefix} is the start of more than one schedule's id: give more of it"
        )),
    }
}

/// What `outcome` means for `command`, as lines for the person, or why it
/// failed.
///
/// # Errors
///
/// The broker's refusal, or an answer that isn't the command's, in words.
pub fn report(command: &Command, outcome: ScheduleResult) -> Result<Vec<String>, String> {
    match (command, outcome) {
        (Command::Add { .. }, ScheduleResult::Created { id }) => Ok(vec![format!(
            "Scheduled: {}. Its results arrive in the chat.",
            short(&id)
        )]),
        (Command::Remove { id }, ScheduleResult::Cancelled) => {
            Ok(vec![format!("Removed {}: it won't run again.", short(id))])
        }
        (Command::Remove { id }, ScheduleResult::NotFound) if is_hook(id) => Err(format!(
            "there's no {id}: what starts on an event goes by its whole id"
        )),
        (Command::Remove { id }, ScheduleResult::NotFound) => {
            Err(format!("there's no schedule {}", short(id)))
        }
        (Command::Retry { id }, ScheduleResult::Retried) => Ok(vec![format!(
            "{} runs again within a minute, or once you resume Hatchling if it's paused.",
            short(id)
        )]),
        (Command::Resolve { id }, ScheduleResult::Resolved) if is_hook(id) => Ok(vec![format!(
            "{} is off hold: it starts on its next event. One that starts after a schedule that's gone has none.",
            short(id)
        )]),
        (Command::Resolve { id }, ScheduleResult::Resolved) => Ok(vec![format!(
            "{} is off hold: one that repeats carries on, and one that runs once is gone.",
            short(id)
        )]),
        (Command::Resolve { id }, ScheduleResult::NotFound) if is_hook(id) => Err(format!(
            "nothing called {id} is on hold: what starts on an event goes by its whole id"
        )),
        (Command::Retry { id } | Command::Resolve { id }, ScheduleResult::NotFound) => {
            Err(format!("no schedule called {} is on hold", short(id)))
        }
        (Command::List, ScheduleResult::Listed { schedules, .. }) if schedules.is_empty() => {
            Ok(vec![String::from("No scheduled work.")])
        }
        (Command::List, ScheduleResult::Listed { schedules, .. }) => Ok(schedules
            .iter()
            .map(|schedule| {
                let tz = match &schedule.when {
                    ScheduleSpec::Cron { tz, .. } | ScheduleSpec::Once { tz, .. } => tz,
                };
                let next = next_of(schedule, tz);
                let task = schedule
                    .task
                    .as_deref()
                    .unwrap_or("(its task isn't shown: you didn't write it here)");
                format!(
                    "{}  {}  {next}  {task}{}",
                    short(&schedule.id),
                    describe(&schedule.when),
                    taken_out(schedule.grants_not_shown)
                )
            })
            .chain(
                schedules
                    .iter()
                    .any(|schedule| schedule.held.is_some())
                    .then(|| String::from(HELD)),
            )
            .collect()),
        (_, ScheduleResult::Refused { reason }) => Err(String::from(refusal(reason))),
        (_, ScheduleResult::Denied) => Err(String::from(
            "Hatchling has no scheduler: the operator has not turned scheduled work on",
        )),
        (Command::List, ScheduleResult::ScheduleError) => Err(String::from(
            "the broker couldn't read its schedules, so none of them runs, nor anything that starts on an event: `sudo hatchling-broker doctor` checks the install",
        )),
        (_, ScheduleResult::ScheduleError) => Err(String::from(
            "the broker couldn't change its schedules: `sudo hatchling-broker doctor` checks the install",
        )),
        (_, _) => Err(String::from("the broker answered with something else")),
    }
}

/// When `schedule` runs next, on the clock of the zone `tz`, or why it waits
/// for the owner instead.
fn next_of(schedule: &hatchling_core::ScheduleSummary, tz: &str) -> String {
    match schedule.held {
        Some(held) if held.stopped && !held.started => {
            String::from("held: a run that asked for this was stopped")
        }
        Some(held) if held.stopped => {
            String::from("held: Hatchling stopped a run that tried to send a saved secret")
        }
        Some(_) => String::from("held: a run was cut short when Hatchling stopped"),
        None if schedule.script.as_ref().is_some_and(|it| it.stopped) => {
            let failures = schedule.script.as_ref().map_or(0, |it| it.failures);
            format!(
                "stopped: {} (`hatchling-broker schedule retry {}` starts it)",
                why_stopped(failures),
                short(&schedule.id)
            )
        }
        None => hatchling_scheduler::local_time(schedule.next_due, tz)
            .map_or_else(|| String::from("not scheduled"), |at| format!("next {at}")),
    }
}

/// Why a script is stopped, by its `failures` in a row: with too few of them to
/// stop it, it came back from a backup.
const fn why_stopped(failures: u32) -> &'static str {
    if failures < hatchling_scheduler::SCRIPT_FAILURES {
        "it came back from a backup, and you may have removed it since"
    } else {
        "its script kept failing"
    }
}

/// How many of a schedule's permissions the broker doesn't show here, as the
/// owner took them out of its settings since: nothing when none.
fn taken_out(count: u32) -> String {
    match count {
        0 => String::new(),
        1 => String::from(
            "  (1 of its permissions was taken out of Hatchling's settings: a run won't have it)",
        ),
        count => format!(
            "  ({count} of its permissions were taken out of Hatchling's settings: a run won't have them)"
        ),
    }
}

/// Whether `id` is a hook's.
fn is_hook(id: &str) -> bool {
    id.starts_with(crate::schedule_ops::HOOK_ID_PREFIX)
}

/// What the broker lists of the hooks on hold.
#[derive(Default)]
struct OnHold {
    hooks: Vec<HeldHook>,
    /// Why that may not be all of them, in words for the person.
    trouble: Option<String>,
}

impl OnHold {
    /// Whether some can't be read: then no hook starts.
    fn unread(&self) -> bool {
        self.trouble.as_deref() == Some(HOOKS_UNREAD)
    }
}

/// `on_hold` as lines for the person: each hook by its whole id, which is
/// what names it. `schedules` is what the broker lists of those, none when it
/// couldn't.
///
/// A hook that starts after a run of a schedule that isn't listed may have
/// nothing left to start on. It's not known: one with a permission this
/// connection lacks isn't listed either.
fn hook_lines(
    on_hold: &OnHold,
    schedules: Option<&[hatchling_core::ScheduleSummary]>,
) -> Vec<String> {
    let listed = |id: &str| schedules.is_none_or(|all| all.iter().any(|one| one.id == id));
    on_hold
        .hooks
        .iter()
        .map(|hook| {
            let event = match &hook.source {
                HookSource::ChannelMessage { channel } => format!("a message on {channel}"),
                HookSource::ScheduleRunFinished { schedule_id } if listed(schedule_id) => {
                    format!("the end of a run of {}", short(schedule_id))
                }
                HookSource::ScheduleRunFinished { schedule_id } => format!(
                    "the end of a run of {}, which isn't listed: if it's gone, this won't start again",
                    short(schedule_id)
                ),
            };
            format!(
                "{}  On {event}  held: Hatchling stopped a run that tried to send a saved secret  (its task isn't shown: you didn't write it here)",
                hook.id
            )
        })
        .chain((!on_hold.hooks.is_empty()).then(|| {
            String::from(if schedules.is_none() || on_hold.unread() {
                HELD_HOOK_LATER
            } else {
                HELD_HOOK
            })
        }))
        .collect()
}

/// The API socket: `HATCHLING_API_SOCKET`, or the installed broker's.
pub(crate) fn socket(get: impl Fn(&str) -> Option<String>) -> PathBuf {
    get("HATCHLING_API_SOCKET").map_or_else(|| PathBuf::from(INSTALLED_API_SOCKET), PathBuf::from)
}

/// Runs `schedule` with `args`, the arguments after it.
#[must_use]
pub fn schedule_main(program: &str, args: &[String]) -> ExitCode {
    let command = match parse(args, hatchling_scheduler::system_zone()) {
        Ok(command) => command,
        Err(why) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program} schedule: {why}\n\n{USAGE}"
            );
            return ExitCode::from(EX_USAGE);
        }
    };
    match run(&command, &socket(|key| std::env::var(key).ok())) {
        Ok(lines) => {
            let mut out = std::io::stdout().lock();
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "{program} schedule: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Asks the broker at the API socket `path` for `op`, made from the
/// connection's grants.
fn ask_at(
    path: &Path,
    op: impl FnOnce(&[ScheduleGrant]) -> ScheduleOp,
) -> Result<ScheduleResult, String> {
    let stream = UnixStream::connect(path).map_err(|error| {
        format!(
            "can't reach Hatchling's API at {} ({error}): is it running, with HATCHLING_API_SOCKET set?",
            path.display()
        )
    })?;
    stream
        .set_read_timeout(Some(ANSWER_TIMEOUT))
        .map_err(|error| error.to_string())?;
    ask(&stream, op)
}

/// Every schedule the broker at `path` lists, every page of it; or its
/// answer when that isn't a listing.
fn list_all(path: &Path) -> Result<ScheduleResult, String> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let page = ask_at(path, |_| ScheduleOp::List {
            after: after.clone(),
        })?;
        let ScheduleResult::Listed { schedules, next } = page else {
            return Ok(page);
        };
        all.extend(schedules);
        if next.is_none() {
            return Ok(ScheduleResult::Listed {
                schedules: all,
                next: None,
            });
        }
        after = next;
    }
}

/// Every hook on hold the broker at `path` lists, every page of it, and why
/// that may not be all: some can't be read, or a page of them didn't come.
/// None, and nothing said, for a connection with less than the owner's
/// grants, which isn't told of them.
fn hooks_on_hold(path: &Path) -> OnHold {
    let mut all = OnHold::default();
    let mut after = None;
    loop {
        let page = ask_at(path, |_| ScheduleOp::ListHeldHooks {
            after: after.clone(),
        });
        match page {
            Ok(ScheduleResult::HeldHooks { hooks, next }) => {
                all.hooks.extend(hooks);
                if next.is_none() {
                    return all;
                }
                after = next;
            }
            Ok(ScheduleResult::Denied) => return all,
            Err(why) if why == NOT_GRANTED => return all,
            Ok(ScheduleResult::ScheduleError) => {
                all.trouble = Some(String::from(HOOKS_UNREAD));
                return all;
            }
            Ok(_) => {
                all.trouble = Some(not_listed("the broker answered with something else"));
                return all;
            }
            Err(why) => {
                all.trouble = Some(not_listed(&why));
                return all;
            }
        }
    }
}

/// What's said when the hooks on hold couldn't be asked for: `why`.
fn not_listed(why: &str) -> String {
    format!("what starts on an event and is on hold may not all be listed here: {why}")
}

/// Whether what starts on an event can: not while the broker at `path` can't
/// read a schedule, or a hook. True when it doesn't say.
fn hooks_can_start(path: &Path) -> bool {
    let schedules = ask_at(path, |_| ScheduleOp::List { after: None });
    !matches!(schedules, Ok(ScheduleResult::ScheduleError)) && !hooks_on_hold(path).unread()
}

/// The schedules the broker at `path` lists, and the hooks on hold, as lines
/// for the person. The hooks are told whether or not the schedules can be
/// listed: a schedule's damaged record hides those alone. A list that may not
/// be whole is an error, with what there is of it.
fn list(path: &Path) -> Result<Vec<String>, String> {
    let listed = list_all(path)?;
    let schedules = if let ScheduleResult::Listed { schedules, .. } = &listed {
        Some(schedules.as_slice())
    } else {
        None
    };
    let on_hold = hooks_on_hold(path);
    let hooks = hook_lines(&on_hold, schedules);
    let no_schedule = schedules.is_some_and(<[_]>::is_empty);
    let mut lines = Vec::new();
    let mut wrong = Vec::new();
    // "No scheduled work" isn't so with a hook, or not known.
    if !no_schedule || (hooks.is_empty() && on_hold.trouble.is_none()) {
        match report(&Command::List, listed) {
            Ok(said) => lines = said,
            Err(why) => wrong.push(why),
        }
    }
    lines.extend(hooks);
    wrong.extend(on_hold.trouble);
    if wrong.is_empty() {
        Ok(lines)
    } else {
        wrong.extend(lines);
        Err(wrong.join("\n"))
    }
}

/// Connects to the API socket at `path` and carries out `command`.
fn run(command: &Command, path: &Path) -> Result<Vec<String>, String> {
    match command {
        Command::List => list(path),
        // A hook's whole id needs no list to name it, and the schedules may
        // be what can't be listed.
        Command::Resolve { id } if is_hook(id) => {
            let answer = ask_at(path, |_| ScheduleOp::Resolve { id: id.clone() })?;
            let let_go = matches!(answer, ScheduleResult::Resolved);
            let said = report(command, answer)?;
            Ok(if !let_go || hooks_can_start(path) {
                said
            } else {
                vec![format!("{} is off hold. {NONE_STARTS}", short(id))]
            })
        }
        Command::Retry { id } if is_hook(id) => Err(format!(
            "{id} starts on an event, so it can't be run again from here, only let go: `hatchling-broker schedule resolve {id}`"
        )),
        Command::Add { task, when } => report(
            command,
            ask_at(path, |grants| ScheduleOp::Create {
                when: when.clone(),
                task: task.clone(),
                grants: grants.to_vec(),
                channel: String::from("local"),
            })?,
        ),
        Command::Remove { id } if is_hook(id) => report(
            command,
            ask_at(path, |_| ScheduleOp::Cancel { id: id.clone() })?,
        ),
        Command::Remove { id } => {
            let listed = list_all(path)?;
            let unread = matches!(listed, ScheduleResult::ScheduleError);
            let id = if unread {
                // One record that can't be read keeps every one from being
                // listed. Its whole id names it here, as the log says it or
                // as its file is called.
                id.strip_prefix("schedule-").unwrap_or(id).to_owned()
            } else if let ScheduleResult::Listed { schedules, .. } = &listed {
                named(id, schedules)?
            } else {
                return report(command, listed);
            };
            let outcome = ask_at(path, |_| ScheduleOp::Cancel { id: id.clone() })?;
            if unread && matches!(outcome, ScheduleResult::NotFound) {
                return Err(format!(
                    "the schedules can't be read, and {id} isn't the whole id of one: the service's log has it (journalctl -u hatchling)"
                ));
            }
            report(&Command::Remove { id }, outcome)
        }
        Command::Retry { id } | Command::Resolve { id } => {
            let listed = list_all(path)?;
            let ScheduleResult::Listed { schedules, .. } = listed else {
                return report(command, listed);
            };
            // One the list leaves out, for a permission this connection
            // lacks, goes by its whole id.
            let left_out = !schedules.iter().any(|one| one.id.starts_with(id));
            let id = if left_out {
                id.clone()
            } else {
                named(id, &schedules)?
            };
            let (command, op) = if matches!(command, Command::Retry { .. }) {
                (Command::Retry { id: id.clone() }, ScheduleOp::Retry { id })
            } else {
                (
                    Command::Resolve { id: id.clone() },
                    ScheduleOp::Resolve { id },
                )
            };
            report(&command, ask_at(path, |_| op)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    const ZONE: &str = "America/New_York";

    fn zone() -> String {
        String::from(ZONE)
    }

    fn cron(expr: &str) -> ScheduleSpec {
        ScheduleSpec::Cron {
            expr: expr.to_owned(),
            tz: String::from(ZONE),
        }
    }

    fn added(words: &[&str]) -> Result<ScheduleSpec, String> {
        match parse(&args(words), Some(zone()))? {
            Command::Add { when, .. } => Ok(when),
            other @ (Command::List
            | Command::Remove { .. }
            | Command::Retry { .. }
            | Command::Resolve { .. }) => Err(format!("{other:?}")),
        }
    }

    #[test]
    fn each_timing_is_the_brokers_spec_in_the_machines_zone() {
        assert_eq!(
            added(&["add", "t", "--every", "5m"]),
            Ok(cron("*/5 * * * *"))
        );
        assert_eq!(added(&["add", "t", "--every", "1m"]), Ok(cron("* * * * *")));
        assert_eq!(
            added(&["add", "t", "--daily", "07:30"]),
            Ok(cron("30 7 * * *"))
        );
        assert_eq!(
            added(&["add", "t", "--weekdays", "08:00"]),
            Ok(cron("0 8 * * 1-5"))
        );
        assert_eq!(
            added(&["add", "t", "--cron", " 0  8 * * 1-5 "]),
            Ok(cron("0 8 * * 1-5"))
        );
        assert_eq!(
            added(&["add", "t", "--at", "2026-11-04 08:00"]),
            Ok(ScheduleSpec::Once {
                at: String::from("2026-11-04T08:00"),
                tz: String::from(ZONE),
            })
        );
        assert_eq!(
            added(&["add", "t", "--daily", "07:30", "--tz", "Asia/Kolkata"]),
            Ok(ScheduleSpec::Cron {
                expr: String::from("30 7 * * *"),
                tz: String::from("Asia/Kolkata"),
            })
        );
        assert_eq!(
            parse(&args(&["add", "Stretch", "--daily", "08:00"]), Some(zone())),
            Ok(Command::Add {
                task: String::from("Stretch"),
                when: cron("0 8 * * *"),
            })
        );
        assert_eq!(parse(&args(&["list"]), None), Ok(Command::List));
        assert_eq!(
            parse(&args(&["remove", "sch-1"]), None),
            Ok(Command::Remove {
                id: String::from("sch-1")
            })
        );
    }

    #[test]
    fn a_timing_that_isnt_one_is_refused_before_the_broker_is_asked() {
        for words in [
            &["add", "t", "--every", "0m"][..],
            &["add", "t", "--every", "60m"],
            &["add", "t", "--every", "5"],
            &["add", "t", "--every", "xm"],
            &["add", "t", "--daily", "8:00"],
            &["add", "t", "--daily", "24:00"],
            &["add", "t", "--daily", "08:60"],
            &["add", "t", "--weekdays", "0800"],
            &["add", "t", "--daily", "aa:bb"],
            &["add", "t", "--at", "2026-11-04"],
            &["add", "t", "--at", "2026-11-4 08:00"],
            &["add", "t", "--at", "2026-11-04 8:00"],
            &["add", "t", "--cron", "0 8 * *"],
            &["add", "t", "--hourly", "08:00"],
            &["add", "t", "--daily", "08:00", "--zone", "UTC"],
            &["add", "t", "--daily", "08:00", "--tz"],
            &["add", "t", "--daily"],
            &["add", "t"],
            &["list", "all"],
            &["remove"],
            &["retry"],
            &["resolve", "sch-1", "sch-2"],
            &[],
        ] {
            assert!(parse(&args(words), Some(zone())).is_err(), "{words:?}");
        }
        // No zone here, and none named: say how to name one.
        let why = parse(&args(&["add", "t", "--daily", "08:00"]), None).unwrap_err();
        assert!(why.contains("--tz"), "{why}");
    }

    fn summary(task: Option<&str>, held: bool) -> hatchling_core::ScheduleSummary {
        held_for(task, held.then_some(false))
    }

    /// A summary held, when `stopped` is given, for a run stopped for a
    /// secret if it's `true`.
    fn held_for(task: Option<&str>, stopped: Option<bool>) -> hatchling_core::ScheduleSummary {
        hatchling_core::ScheduleSummary {
            id: String::from("sch-1"),
            kind: hatchling_core::ScheduleKind::Task,
            when: cron("0 8 * * 1-5"),
            channel: String::from("local"),
            grants: Vec::new(),
            grants_not_shown: 0,
            next_due: 1_790_000_000,
            held: stopped.map(|stopped| hatchling_core::HeldFire {
                due: 1,
                started: true,
                stopped,
            }),
            task: task.map(str::to_owned),
            keeps_running: false,
            script: None,
        }
    }

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "every command's answers, one table: each line is a case"
    )]
    fn each_answer_is_a_line_or_a_reason() {
        let add = Command::Add {
            task: String::from("t"),
            when: cron("0 8 * * *"),
        };
        let remove = Command::Remove {
            id: String::from("sch-1"),
        };
        assert_eq!(
            report(
                &add,
                ScheduleResult::Created {
                    id: String::from("sch-82d3c6215ca6e9d2")
                }
            ),
            // The short id `list` shows, and `remove` takes.
            Ok(vec![String::from(
                "Scheduled: sch-82d3c621. Its results arrive in the chat."
            )])
        );
        assert_eq!(
            report(&remove, ScheduleResult::Cancelled),
            Ok(vec![String::from("Removed sch-1: it won't run again.")])
        );
        assert_eq!(
            report(&remove, ScheduleResult::NotFound),
            Err(String::from("there's no schedule sch-1"))
        );
        let listed = |schedules| ScheduleResult::Listed {
            schedules,
            next: None,
        };
        assert_eq!(
            report(&Command::List, listed(Vec::new())),
            Ok(vec![String::from("No scheduled work.")])
        );
        // 1_790_000_000 is 2026-09-21 14:13 UTC: 10:13 in New York.
        assert_eq!(
            report(
                &Command::List,
                listed(vec![summary(Some("Stretch"), false)])
            ),
            Ok(vec![String::from(
                "sch-1  Weekdays at 08:00 (America/New_York)  next 2026-09-21 10:13  Stretch"
            )])
        );
        let hidden = report(&Command::List, listed(vec![summary(None, true)])).unwrap();
        assert!(
            hidden.first().is_some_and(|line| line
                .contains("held: a run was cut short when Hatchling stopped")
                && line.contains("isn't shown")),
            "{hidden:?}"
        );
        let mut asked = held_for(None, Some(true));
        asked.held.as_mut().unwrap().started = false;
        let asked = report(&Command::List, listed(vec![asked])).unwrap();
        assert!(
            asked
                .first()
                .is_some_and(|line| line.contains("held: a run that asked for this was stopped")),
            "{asked:?}"
        );
        let stopped = report(&Command::List, listed(vec![held_for(None, Some(true))])).unwrap();
        assert!(
            stopped
                .first()
                .is_some_and(|line| line.contains("held: Hatchling stopped a run")),
            "a stopped run's hold isn't said: {stopped:?}"
        );
        for reason in [
            ScheduleRefusal::ExceedsGrants,
            ScheduleRefusal::MissingTimezone,
            ScheduleRefusal::UnknownTimezone,
            ScheduleRefusal::InvalidSpec,
            ScheduleRefusal::NotInFuture,
            ScheduleRefusal::ChannelNotGranted,
            ScheduleRefusal::BadTask,
            ScheduleRefusal::TooManyGrants,
            ScheduleRefusal::Full,
            ScheduleRefusal::UnknownSource,
        ] {
            assert!(report(&add, ScheduleResult::Refused { reason }).is_err());
        }
        assert!(
            report(&add, ScheduleResult::Denied)
                .unwrap_err()
                .contains("no scheduler")
        );
        assert!(
            report(&add, ScheduleResult::ScheduleError)
                .unwrap_err()
                .contains("doctor")
        );
        assert!(
            report(&add, ScheduleResult::Cancelled).is_err(),
            "not the command's answer"
        );
        assert_eq!(
            describe(&ScheduleSpec::Once {
                at: String::from("2026-11-04T08:00"),
                tz: String::from(ZONE),
            }),
            "Once, 2026-11-04 at 08:00 (America/New_York)"
        );
        for (expr, words) in [
            ("* * * * *", "Every minute"),
            ("*/15 * * * *", "Every 15 minutes"),
            ("0 8 * * *", "Every day at 08:00"),
            ("30 7 * * 1-5", "Weekdays at 07:30"),
            ("5 23 * * 0", "Every Sunday at 23:05"),
            ("0 0 * * 6", "Every Saturday at 00:00"),
            ("0 8 * * 7", "cron 0 8 * * 7"),
            ("0 8 * * 1,3", "cron 0 8 * * 1,3"),
            ("*/x * * * *", "cron */x * * * *"),
            ("5 * * * *", "cron 5 * * * *"),
            ("0 8 1 * *", "cron 0 8 1 * *"),
            ("a 8 * * *", "cron a 8 * * *"),
            ("0 8 * *", "cron 0 8 * *"),
        ] {
            assert_eq!(describe(&cron(expr)), format!("{words} ({ZONE})"), "{expr}");
        }
    }

    /// A script that's stopped is listed so, with why and what starts it
    /// (WO-079), not with a time that won't come: it kept failing, or a restore
    /// brought it back.
    #[test]
    fn a_stopped_script_is_listed_as_stopped() {
        let came_back = "it came back from a backup, and you may have removed it since";
        for (failures, why) in [
            (3, "its script kept failing"),
            (2, came_back),
            (0, came_back),
        ] {
            let mut script = summary(Some("Rain check"), false);
            script.script = Some(hatchling_core::ScriptSummary {
                path: String::from("/workspace/rain.py"),
                sha256: String::from("ab"),
                bytes: 9,
                limit_secs: 120,
                last: None,
                failures,
                stopped: true,
            });
            let listed = ScheduleResult::Listed {
                schedules: vec![script],
                next: None,
            };
            let kept = report(&Command::List, listed).unwrap();
            let says = format!(
                "stopped: {why} (`hatchling-broker schedule retry sch-1` starts it)  Rain check"
            );
            assert!(
                kept.first().is_some_and(|line| line.ends_with(&says)),
                "it isn't said why it's stopped after {failures} failures"
            );
        }
    }

    #[test]
    fn a_schedule_is_named_by_any_start_of_its_id() {
        let listed = |ids: &[&str]| -> Vec<hatchling_core::ScheduleSummary> {
            ids.iter()
                .map(|id| hatchling_core::ScheduleSummary {
                    id: (*id).to_owned(),
                    ..summary(None, false)
                })
                .collect()
        };
        let both = listed(&["sch-82d3c6215ca6", "sch-d92259e73524"]);
        assert_eq!(
            named("sch-82d3", &both),
            Ok(String::from("sch-82d3c6215ca6"))
        );
        assert_eq!(
            named("sch-d92259e73524", &both),
            Ok(String::from("sch-d92259e73524"))
        );
        assert!(named("sch-", &both).unwrap_err().contains("more than one"));
        assert!(named("sch-0", &both).unwrap_err().contains("no schedule"));
        assert!(named("sch-1", &[]).is_err());
        assert_eq!(short("sch-82d3c6215ca6e9d23352"), "sch-82d3c621");
        assert_eq!(short("sch-1"), "sch-1");
    }

    /// What `command` says, and the last thing it asks, of a broker that
    /// answers `answers`, one to each connection.
    fn asked(
        command: &Command,
        answers: Vec<ScheduleResult>,
    ) -> (Result<Vec<String>, String>, Option<ScheduleOp>) {
        let answers = answers
            .into_iter()
            .map(|outcome| Some(UiActionResult::Schedule { outcome }))
            .collect();
        answered(command, answers)
    }

    /// As [`asked`], for any answers: a connection given none is closed.
    fn answered(
        command: &Command,
        answers: Vec<Option<UiActionResult>>,
    ) -> (Result<Vec<String>, String>, Option<ScheduleOp>) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "hatchling-test-cli-{}-{}.sock",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let broker = std::thread::spawn(move || {
            let mut last = None;
            for result in answers {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(ANSWER_TIMEOUT)).unwrap();
                let hello: UiRequest =
                    serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                assert!(matches!(hello, UiRequest::Hello { .. }), "{hello:?}");
                let welcome = UiResponse::Welcome {
                    schema_version: UI_SCHEMA_VERSION,
                    session_protocol: 0,
                    grants: Vec::new(),
                    kept_to: None,
                };
                write_frame(&stream, &serde_json::to_vec(&welcome).unwrap()).unwrap();
                let action = serde_json::from_slice(&read_frame(&stream).unwrap()).unwrap();
                let UiRequest::Action {
                    request_id,
                    action: UiAction::ManageSchedule { op },
                } = action
                else {
                    unreachable!("{action:?}");
                };
                last = Some(op);
                let Some(result) = result else { continue };
                let answer = UiResponse::ActionResult { request_id, result };
                write_frame(&stream, &serde_json::to_vec(&answer).unwrap()).unwrap();
            }
            last
        });
        let said = run(command, &path);
        // A command that asks less than it should doesn't leave the broker
        // waiting: it's hung up on, and the test fails.
        let _ = UnixStream::connect(&path);
        let last = broker.join().unwrap();
        let _ = std::fs::remove_file(&path);
        (said, last)
    }

    /// A schedule on hold is run again, or let go, by any start of its id
    /// (#1293); the listing says how.
    #[test]
    fn a_schedule_on_hold_is_got_going_from_a_shell() {
        let held = || ScheduleResult::Listed {
            schedules: vec![hatchling_core::ScheduleSummary {
                id: String::from("sch-82d3c6215ca6"),
                ..summary(None, true)
            }],
            next: None,
        };
        let whole = || String::from("sch-82d3c6215ca6");
        let retry = parse(&args(&["retry", "sch-82"]), None).unwrap();
        let resolve = parse(&args(&["resolve", "sch-82"]), None).unwrap();
        assert_eq!(
            asked(&retry, vec![held(), ScheduleResult::Retried]),
            (
                Ok(vec![String::from(
                    "sch-82d3c621 runs again within a minute, or once you resume Hatchling if it's paused."
                )]),
                Some(ScheduleOp::Retry { id: whole() })
            )
        );
        let (said, op) = asked(&resolve, vec![held(), ScheduleResult::Resolved]);
        assert_eq!(op, Some(ScheduleOp::Resolve { id: whole() }));
        let said = said.unwrap().concat();
        assert!(said.contains("sch-82d3c621 is off hold"), "{said}");
        assert!(said.contains("one that runs once is gone"), "{said}");
        for command in [&retry, &resolve] {
            let (said, _) = asked(command, vec![held(), ScheduleResult::NotFound]);
            assert!(said.unwrap_err().contains("is on hold"));
            // One the list leaves out, by its whole id.
            let empty = ScheduleResult::Listed {
                schedules: Vec::new(),
                next: None,
            };
            let (said, op) = asked(command, vec![empty, ScheduleResult::NotFound]);
            assert_eq!(said.unwrap_err(), "no schedule called sch-82 is on hold");
            assert!(matches!(
                op,
                Some(ScheduleOp::Retry { id } | ScheduleOp::Resolve { id }) if id == "sch-82"
            ));
            let (said, op) = asked(command, vec![ScheduleResult::ScheduleError]);
            assert!(said.unwrap_err().contains("doctor"));
            assert_eq!(op, Some(ScheduleOp::List { after: None }));
        }
        let none = || ScheduleResult::HeldHooks {
            hooks: Vec::new(),
            next: None,
        };
        let (listed, _) = asked(&Command::List, vec![held(), none()]);
        let listed = listed.unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert!(
            listed.concat().contains("schedule retry <id>"),
            "{listed:?}"
        );
        let free = ScheduleResult::Listed {
            schedules: vec![summary(None, false)],
            next: None,
        };
        assert_eq!(
            asked(&Command::List, vec![free, none()]).0.unwrap().len(),
            1
        );
    }

    /// A hook on hold is listed after the schedules, every page of them, by
    /// its whole id: what lets it go. One that isn't listed hides no
    /// schedule (#1293).
    #[test]
    fn a_hook_on_hold_is_listed_and_let_go_from_a_shell() {
        let schedules = || ScheduleResult::Listed {
            schedules: vec![hatchling_core::ScheduleSummary {
                id: String::from("sch-82d3c6215ca6"),
                ..summary(None, false)
            }],
            next: None,
        };
        let page = |id: &str, source: HookSource, next: Option<&str>| ScheduleResult::HeldHooks {
            hooks: vec![HeldHook {
                id: id.to_owned(),
                source,
            }],
            next: next.map(str::to_owned),
        };
        let message = HookSource::ChannelMessage {
            channel: String::from("local"),
        };
        let finished = HookSource::ScheduleRunFinished {
            schedule_id: String::from("sch-82d3c6215ca6"),
        };
        let first = "hk-0123456789abcdef";
        let answers = vec![
            schedules(),
            page(first, message, Some(first)),
            page("hk-2", finished, None),
        ];
        let (listed, last) = asked(&Command::List, answers);
        let listed = listed.unwrap();
        assert_eq!(listed.len(), 4, "{listed:?}");
        let line = |at: usize| listed.get(at).unwrap().as_str();
        assert!(line(1).starts_with("hk-0123456789abcdef  On a message on local  held: "));
        assert!(line(2).starts_with("hk-2  On the end of a run of sch-82d3c621  held: "));
        assert_eq!(line(3), HELD_HOOK);
        assert_eq!(
            last,
            Some(ScheduleOp::ListHeldHooks {
                after: Some(first.to_owned())
            })
        );
        let answers = vec![schedules(), ScheduleResult::Denied];
        assert_eq!(asked(&Command::List, answers).0.unwrap().len(), 1);

        let resolve = parse(&args(&["resolve", first]), None).unwrap();
        // At once: with one damaged schedule there's no list to name it by.
        let (said, op) = asked(&resolve, vec![ScheduleResult::NotFound]);
        assert!(said.unwrap_err().contains("goes by its whole id"));
        assert_eq!(
            op,
            Some(ScheduleOp::Resolve {
                id: first.to_owned()
            })
        );
        // It isn't said to start while nothing on an event can.
        let none = || ScheduleResult::HeldHooks {
            hooks: Vec::new(),
            next: None,
        };
        let unread = || ScheduleResult::ScheduleError;
        for (then, starts) in [
            (vec![schedules(), none()], true),
            (vec![unread()], false),
            (vec![schedules(), unread()], false),
        ] {
            let mut answers = vec![ScheduleResult::Resolved];
            answers.extend(then);
            let said = asked(&resolve, answers).0.unwrap().concat();
            assert!(said.starts_with("hk-012345678 is off hold"), "{said}");
            let next = "it starts on its next event";
            assert_eq!(said.contains(next), starts, "{said}");
            assert_eq!(said.contains(NONE_STARTS), !starts, "{said}");
        }
        // It has no run to do again, so nothing is asked.
        let retry = parse(&args(&["retry", first]), None).unwrap();
        let (said, op) = asked(&retry, Vec::new());
        let why = said.unwrap_err();
        assert!(why.contains(&format!("schedule resolve {first}")), "{why}");
        assert_eq!(op, None);
        assert!(USAGE.contains("one that starts on an event"));
    }

    /// What starts on an event is removed by its whole id, at once: it's in
    /// no list of schedules, and those may be what can't be listed (#1293).
    #[test]
    fn what_starts_on_an_event_is_removed_from_a_shell() {
        let id = "hk-0123456789abcdef";
        let remove = parse(&args(&["remove", id]), None).unwrap();
        let (said, op) = asked(&remove, vec![ScheduleResult::Cancelled]);
        let done = "Removed hk-012345678: it won't run again.";
        assert_eq!(said.unwrap(), [done]);
        assert_eq!(op, Some(ScheduleOp::Cancel { id: id.to_owned() }));
        let (said, _) = asked(&remove, vec![ScheduleResult::NotFound]);
        assert!(said.unwrap_err().contains("goes by its whole id"));
    }

    /// The hooks on hold that a connection may not list aren't spoken of.
    /// Any other way they don't come is said, with what did, and isn't a
    /// success (#1293).
    #[test]
    fn hooks_on_hold_that_do_not_come_are_said() {
        let schedule = |outcome| Some(UiActionResult::Schedule { outcome });
        let listed = || {
            schedule(ScheduleResult::Listed {
                schedules: vec![summary(None, false)],
                next: None,
            })
        };
        let refused = |reason| Some(UiActionResult::Refused { reason });
        let list = |answers| answered(&Command::List, answers).0;
        let not_granted = refused(ActionRefusal::NotGranted);
        assert_eq!(list(vec![listed(), not_granted]).unwrap().len(), 1);
        let page = schedule(ScheduleResult::HeldHooks {
            hooks: vec![HeldHook {
                id: String::from("hk-1"),
                source: HookSource::ChannelMessage {
                    channel: String::from("local"),
                },
            }],
            next: Some(String::from("hk-1")),
        });
        for (answers, first_page) in [
            (vec![listed(), None], false),
            (vec![listed(), refused(ActionRefusal::Unavailable)], false),
            (vec![listed(), schedule(ScheduleResult::Dismissed)], false),
            (vec![listed(), page, None], true),
        ] {
            let why = list(answers).unwrap_err();
            let may = "what starts on an event and is on hold may not all be listed here: ";
            assert!(why.starts_with(may), "{why}");
            assert!(why.contains("\nsch-"), "the schedules: {why}");
            assert_eq!(why.contains("\nhk-1  "), first_page, "{why}");
        }
    }

    /// A schedule says how many of its permissions were taken out of the
    /// settings, as a run won't have them (#1293).
    #[test]
    fn a_schedule_says_how_many_permissions_it_lost() {
        let line = |grants_not_shown| {
            let schedule = hatchling_core::ScheduleSummary {
                grants_not_shown,
                ..summary(None, true)
            };
            let listed = ScheduleResult::Listed {
                schedules: vec![schedule],
                next: None,
            };
            report(&Command::List, listed).unwrap().concat()
        };
        assert!(!line(0).contains("permission"), "{}", line(0));
        assert!(line(1).contains("1 of its permissions was taken"));
        assert!(line(2).contains("2 of its permissions were taken"));
    }

    /// The hooks on hold are listed whether or not the schedules can be, and
    /// ones that can't be read are said, not left out. With no schedule and a
    /// hook on hold it isn't said that there's no work (#1293).
    #[test]
    fn hooks_on_hold_are_listed_whatever_the_schedules_are() {
        let hook = |id: &str, source: HookSource, next: Option<&str>| ScheduleResult::HeldHooks {
            hooks: vec![HeldHook {
                id: id.to_owned(),
                source,
            }],
            next: next.map(str::to_owned),
        };
        let message = || HookSource::ChannelMessage {
            channel: String::from("local"),
        };
        let none = || ScheduleResult::Listed {
            schedules: Vec::new(),
            next: None,
        };
        let unread = || ScheduleResult::ScheduleError;
        let list = |answers| asked(&Command::List, answers).0;
        let nothing = ScheduleResult::HeldHooks {
            hooks: Vec::new(),
            next: None,
        };
        assert_eq!(list(vec![none(), nothing]).unwrap(), ["No scheduled work."]);
        let listed = list(vec![none(), hook("hk-1", message(), None)]).unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert!(listed.concat().starts_with("hk-1  "), "{listed:?}");
        assert_eq!(listed.last().unwrap(), HELD_HOOK);
        // Not known, so it isn't said that there's none.
        assert_eq!(list(vec![none(), unread()]).unwrap_err(), HOOKS_UNREAD);
        // The rest of them can't be read, so none starts.
        let some = hook("hk-1", message(), Some("hk-1"));
        let why = list(vec![none(), some, unread()]).unwrap_err();
        let lines: Vec<&str> = why.lines().collect();
        assert_eq!(lines.len(), 3, "{why}");
        assert_eq!(*lines.first().unwrap(), HOOKS_UNREAD);
        assert_eq!(*lines.last().unwrap(), HELD_HOOK_LATER);
        // Nor can the schedules, and each is said.
        let why = list(vec![unread(), unread()]).unwrap_err();
        assert!(why.starts_with("the broker couldn't read its schedules"));
        assert!(why.ends_with(HOOKS_UNREAD), "{why}");
        let why = list(vec![unread(), hook("hk-1", message(), None)]).unwrap_err();
        assert!(why.ends_with(HELD_HOOK_LATER), "{why}");
        let schedules = "the broker couldn't read its schedules";
        assert!(why.starts_with(schedules), "{why}");
        let line = "\nhk-1  On a message on local  held: ";
        assert!(why.contains(line), "{why}");
        let denied = || ScheduleResult::Denied;
        let why = list(vec![denied(), denied()]).unwrap_err();
        assert!(!why.contains('\n'), "{why}");
    }

    /// A hook that starts after a run of a schedule that isn't listed may
    /// never start again. That's said, and only when the schedules were
    /// listed (#1293).
    #[test]
    fn a_hook_whose_schedule_is_gone_is_not_said_to_start_again() {
        let after = || ScheduleResult::HeldHooks {
            hooks: vec![HeldHook {
                id: String::from("hk-2"),
                source: HookSource::ScheduleRunFinished {
                    schedule_id: String::from("sch-gone"),
                },
            }],
            next: None,
        };
        let none = ScheduleResult::Listed {
            schedules: Vec::new(),
            next: None,
        };
        let listed = asked(&Command::List, vec![none, after()]).0;
        let listed = listed.unwrap().concat();
        let gone = "sch-gone, which isn't listed: if it's gone, this won't start again";
        assert!(listed.contains(gone), "{listed}");
        let unread = ScheduleResult::ScheduleError;
        let why = asked(&Command::List, vec![unread, after()]).0;
        let why = why.unwrap_err();
        assert!(why.contains("a run of sch-gone  held: "), "{why}");
    }

    /// When the schedules can't be listed, a whole id still removes one:
    /// its own record may be why.
    #[test]
    fn a_schedule_is_removed_by_its_whole_id_when_none_can_be_listed() {
        let remove = Command::Remove {
            id: String::from("sch-82d3c6215ca6"),
        };
        let unread = || ScheduleResult::ScheduleError;
        let (said, op) = asked(&remove, vec![unread(), ScheduleResult::Cancelled]);
        assert!(said.unwrap().concat().contains("Removed sch-82d3c621"));
        assert_eq!(
            op,
            Some(ScheduleOp::Cancel {
                id: String::from("sch-82d3c6215ca6")
            })
        );
        // As its file is called, which the log says too.
        let filed = Command::Remove {
            id: String::from("schedule-sch-82d3c6215ca6"),
        };
        let (_, op) = asked(&filed, vec![unread(), ScheduleResult::Cancelled]);
        assert!(matches!(op, Some(ScheduleOp::Cancel { id }) if id == "sch-82d3c6215ca6"));
        let (said, _) = asked(&remove, vec![unread(), ScheduleResult::NotFound]);
        assert!(said.unwrap_err().contains("the whole id"));
        let (said, _) = asked(&remove, vec![unread(), unread()]);
        assert!(said.unwrap_err().contains("doctor"));
        let (said, _) = asked(&remove, vec![ScheduleResult::Denied]);
        assert!(said.unwrap_err().contains("no scheduler"));
    }

    #[test]
    fn the_socket_is_the_settings_or_the_installed_brokers() {
        assert_eq!(socket(|_| None), PathBuf::from(INSTALLED_API_SOCKET));
        assert_eq!(
            socket(|key| (key == "HATCHLING_API_SOCKET").then(|| String::from("/run/x.sock"))),
            PathBuf::from("/run/x.sock")
        );
        let unreachable = run(&Command::List, Path::new("/nonexistent/hatchling/api.sock"));
        assert!(unreachable.unwrap_err().contains("can't reach"));
    }
}
