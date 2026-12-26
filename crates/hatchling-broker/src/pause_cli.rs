//! `hatchling-broker pause`, `resume` and `paused`: the owner's pause, from
//! a terminal (WO-070).
//!
//! A client of the local API, as `limits` and `schedule` are: run as the
//! owner, without `sudo`. It asks the actions the app's switch asks
//! (`pause`, `resume`), and reads the pause from what's set up
//! (`read_setup`), so the same checks hold, the owner's connection alone
//! among them.

use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use hatchling_core::cli::EX_USAGE;
use hatchling_core::ui::{
    ActionRefusal, MissedFire, PauseView, PausedBy, UiAction, UiActionResult,
};

use crate::limits_cli::Session;
use crate::schedule_cli::socket;

/// How long the broker has to answer each request.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The usage, for a command that doesn't parse.
pub const USAGE: &str = "\
Usage:
  hatchling-broker pause
  hatchling-broker resume
  hatchling-broker paused

Run them as yourself, not with sudo. `pause` holds back everything that runs
without you: no schedule fires, no follow-up starts, and no background loop
runs, until you resume; scheduled work that was running is stopped, and kept
for you to review. Your own chat still answers. `resume` lifts it: each
schedule fires next from now, and the fires missed while paused are listed,
none of them run. `paused` says whether Hatchling is paused, since when and
why. The switch in the app does the same.";

/// One of the three commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Pause.
    Pause,
    /// Lift the pause.
    Resume,
    /// Say whether it's paused.
    Paused,
}

/// Parses `verb`, the command's own name, and `args`, the arguments after it.
///
/// # Errors
///
/// When they aren't a command, saying why.
pub fn parse(verb: &str, args: &[String]) -> Result<Command, String> {
    let command = match verb {
        "pause" => Command::Pause,
        "resume" => Command::Resume,
        "paused" => Command::Paused,
        _ => return Err(format!("{verb} isn't pause, resume or paused")),
    };
    if args.is_empty() {
        Ok(command)
    } else {
        Err(format!("{verb} takes nothing after it"))
    }
}

/// `seconds` (Unix) on this machine's clock, in `zone`, as the owner
/// reads it.
fn shown(seconds: u64, zone: &str) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| hatchling_scheduler::local_time(seconds, zone))
        .unwrap_or_else(|| format!("{seconds} (Unix seconds)"))
}

/// What holding back means, said after every pause.
const HOLDS: &str = "No schedule fires, no follow-up starts, and no background loop runs until you resume: `hatchling-broker resume`. Scheduled work that was running is stopped, and kept for you to review; an answer it had finished waits for the resume. Your own chat still answers.";

/// [`HOLDS`], of the pause for the owner's being away.
const HOLDS_AWAY: &str = "No other schedule fires, no follow-up starts, and no background loop runs until you resume: `hatchling-broker resume`. Any of that work that was running is stopped, and kept for you to review. Your own chat still answers.";

/// `pause`, as the owner reads it, with times in `zone`: none when
/// Hatchling isn't paused.
#[must_use]
pub fn describe(pause: Option<PauseView>, zone: &str) -> Vec<String> {
    let Some(pause) = pause else {
        return vec![String::from("Hatchling isn't paused.")];
    };
    let since = |by: &str| {
        pause.since.map_or_else(
            || format!("Hatchling is paused: {by}."),
            |since| format!("Hatchling is paused, since {}: {by}.", shown(since, zone)),
        )
    };
    let said = match pause.by {
        PausedBy::Owner => since("you paused it"),
        PausedBy::Away => since("you'd been away. Schedules you marked to keep running still run"),
        PausedBy::Unreadable => String::from(
            "Hatchling holds back as though paused: its pause couldn't be read, so it can't tell that it isn't. Its log says why: `journalctl -u hatchling`. Resuming lifts it.",
        ),
    };
    let holds = match pause.by {
        PausedBy::Away => HOLDS_AWAY,
        PausedBy::Owner | PausedBy::Unreadable => HOLDS,
    };
    vec![said, String::from(holds)]
}

/// What resuming said, as the owner reads it, with times in `zone`.
#[must_use]
pub fn describe_missed(missed: &[MissedFire], zone: &str) -> Vec<String> {
    let mut lines = vec![String::from(
        "Hatchling is running again: each schedule fires next from now.",
    )];
    if missed.is_empty() {
        lines.push(String::from(
            "No schedule missed a fire while it was paused.",
        ));
        return lines;
    }
    lines.push(String::from(
        "These missed their fires while it was paused, and none of them ran:",
    ));
    lines.extend(missed.iter().map(|fire| {
        let from = shown(fire.first, zone);
        if fire.once {
            format!("  {}  its one fire, at {from}: it's gone", fire.schedule_id)
        } else if fire.count == 1 {
            format!("  {}  one fire, at {from}", fire.schedule_id)
        } else {
            let more = if fire.count >= hatchling_core::ui::MAX_MISSED_COUNTED {
                "or more "
            } else {
                ""
            };
            format!(
                "  {}  {} {more}fires, from {from}",
                fire.schedule_id, fire.count
            )
        }
    }));
    lines
}

/// Why the broker refused `command`, in a sentence.
const fn refusal(command: Command, reason: ActionRefusal) -> &'static str {
    match (command, reason) {
        (_, ActionRefusal::NotGranted | ActionRefusal::NotConnected) => {
            "this connection may not pause or resume Hatchling: run this as Hatchling's owner"
        }
        // A resume that fails part way has moved some schedules on.
        (Command::Resume, ActionRefusal::Unavailable) => {
            "Hatchling couldn't resume, so it's still paused, though some schedules may have moved on: scheduling may be off, or its log says why"
        }
        (Command::Paused, ActionRefusal::Unavailable) => {
            "Hatchling couldn't say what's set up here, so it can't say whether it's paused: its log says why"
        }
        (Command::Pause, ActionRefusal::Unavailable) => {
            "Hatchling couldn't keep the pause, so don't count on one: `hatchling-broker paused` says whether one is on. Any scheduled work that was running is stopped. Scheduling may be off, or its log says why"
        }
        (
            _,
            ActionRefusal::TooBig
            | ActionRefusal::BadRequest
            | ActionRefusal::NoSuchChat
            | ActionRefusal::MainChatOnly
            | ActionRefusal::ChatShares,
        ) => "the broker couldn't take that, so nothing changed",
    }
}

/// Carries out `command`, asking the broker with `ask`, with times in
/// `zone`.
fn run(
    command: Command,
    zone: &str,
    ask: impl FnOnce(UiAction) -> Result<UiActionResult, String>,
) -> Result<Vec<String>, String> {
    let action = match command {
        Command::Pause => UiAction::Pause {},
        Command::Resume => UiAction::Resume {},
        Command::Paused => UiAction::ReadSetup {},
    };
    match (command, ask(action)?) {
        (Command::Pause, UiActionResult::Paused { pause }) => Ok(describe(Some(pause), zone)),
        (Command::Resume, UiActionResult::Resumed { missed }) => Ok(describe_missed(&missed, zone)),
        (Command::Paused, UiActionResult::Setup { setup }) => Ok(describe(setup.paused, zone)),
        (_, UiActionResult::Refused { reason }) => Err(String::from(refusal(command, reason))),
        (Command::Pause | Command::Resume | Command::Paused, _) => {
            Err(String::from("the broker answered with something else"))
        }
    }
}

/// Runs `command` against the broker at the API socket `path`, on a
/// connection of its own.
fn run_at(path: &Path, command: Command, answer_within: Duration) -> Result<Vec<String>, String> {
    let stream = UnixStream::connect(path).map_err(|error| {
        format!(
            "can't reach Hatchling's API at {} ({error}): is it running, with HATCHLING_API_SOCKET set if it's elsewhere?",
            path.display()
        )
    })?;
    stream
        .set_read_timeout(Some(answer_within))
        .map_err(|error| error.to_string())?;
    let mut session = Session::open_as(&stream, "pause")?;
    let zone = hatchling_scheduler::system_zone().unwrap_or_else(|| String::from("UTC"));
    run(command, &zone, |action| session.ask(action))
}

/// Runs `verb`, one of `pause`, `resume` and `paused`, with `args`, the
/// arguments after it.
#[must_use]
pub fn pause_main(program: &str, verb: &str, args: &[String]) -> ExitCode {
    let command = match parse(verb, args) {
        Ok(command) => command,
        Err(why) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program} {verb}: {why}\n\n{USAGE}"
            );
            return ExitCode::from(EX_USAGE);
        }
    };
    match run_at(
        &socket(|key| std::env::var(key).ok()),
        command,
        ANSWER_TIMEOUT,
    ) {
        Ok(lines) => {
            let mut out = std::io::stdout().lock();
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "{program} {verb}: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
