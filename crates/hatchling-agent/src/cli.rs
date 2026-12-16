//! The agent's command line, shared by the `hatchling-agent` binary and
//! `hatchling agent` (the `hatchling-runtime` crate).
//!
//! Thin by design: parse config and arguments, install logging, run
//! the cell lifecycle, and translate the outcome to a process exit
//! code.
//!
//! Note the denied lints: no `println!`/`eprint!`/`process::exit`.
//! Startup diagnostics go to stderr via `io::Write`, the task answer
//! goes to stdout the same way, and the process outcome is a returned
//! [`ExitCode`].

use std::io::Write as _;
use std::process::ExitCode;

use hatchling_core::cli::{EX_USAGE, help_requested, render_help};

use crate::{Cell, Config, Error, run_command};

/// Runs the agent's command line.
///
/// `args` are the arguments after the program name; `program` is how
/// the agent was invoked (`hatchling-agent`, or `hatchling agent`),
/// used in usage text and as the prefix of a startup error.
#[must_use]
pub fn main(program: &str, args: &[String]) -> ExitCode {
    if help_requested(args) {
        let _ = write!(std::io::stdout().lock(), "{}", help(program));
        return ExitCode::SUCCESS;
    }
    if !valid_args(args) {
        let _ = write!(std::io::stderr().lock(), "{}", help(program));
        return ExitCode::from(EX_USAGE);
    }
    match run(program, args) {
        Ok(status) => ExitCode::from(status),
        Err(err) => {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "{program}: failed to start: {err}");
            if matches!(err, Error::Usage(_)) {
                let _ = write!(stderr, "{}", help(program));
                ExitCode::from(EX_USAGE)
            } else {
                // The broker tells the person why in plain words.
                err.run_failure()
                    .map_or(ExitCode::FAILURE, |failure| ExitCode::from(failure.code()))
            }
        }
    }
}

/// Help for either agent invocation, using its configuration declarations.
#[must_use]
pub fn help(program: &str) -> String {
    render_help(
        program,
        "[run [\"task\"] | seat <loop>] | --help | -h",
        "Runs inside a cell built by the broker; the broker supplies its\nidentity, socket and configuration. With no subcommand, complete the\ncell handshake and report readiness. run executes one task, the\nbroker's unless one is given, and prints its final answer. seat runs a\nbackground loop's step on the records the broker gave it and prints how\nit ended, as JSON. Model requests cross the broker's egress boundary.",
        crate::environment::ENVIRONMENT,
    )
}

fn valid_args(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        None | Some("run") => true,
        Some("seat") => args.len() == 2,
        Some(_) => false,
    }
}

/// Dispatches on the subcommand. Bare invocation keeps the historical
/// behavior: connect, handshake, report readiness, exit.
fn run(program: &str, args: &[String]) -> Result<u8, Error> {
    match args.first().map(String::as_str) {
        None => run_lifecycle().map(|()| 0),
        Some("run") => run_task(args.get(1..).unwrap_or_default()),
        Some("seat") => run_seat(args.get(1).map_or("", String::as_str)),
        Some(other) => Err(Error::Usage(format!(
            "unknown subcommand {other:?}; usage: {program} run \"task\""
        ))),
    }
}

/// Parses configuration, checks preconditions, connects to the broker,
/// authorizes the broker's kernel peer credentials, and completes the
/// handshake.
///
/// # Errors
///
/// Propagates [`Error`] from config parsing, precondition checks, the
/// broker connection, peer authorization, or the handshake. Any failure
/// is fail-closed: the cell does not run.
fn run_lifecycle() -> Result<(), Error> {
    let config = Config::from_env()?;
    tracing_subscriber::fmt()
        .with_max_level(config.log_level.to_tracing())
        .init();
    let cell = Cell::new(config)
        .check_preconditions()?
        .connect_broker()?
        .authorize()?
        .handshake()?;
    tracing::info!(cell_id = %cell.config().cell_id, "cell authorized, handshake complete, ready");
    Ok(())
}

/// The status a run that answered exits with: its own when its steps or
/// its room ran out as it answered, so the broker knows its answer may
/// leave work undone.
const fn answered(run: &crate::model::RunAnswer) -> u8 {
    use hatchling_core::run_failure::{
        ANSWERED_OUT_OF_ROOM, ANSWERED_OUT_OF_STEPS, ANSWERED_OUT_OF_TIME, ANSWERED_OUT_OF_TOKENS,
        ANSWERED_REPEATING,
    };
    match run.limit {
        Some(hatchling_loop::Limit::Steps) => ANSWERED_OUT_OF_STEPS,
        Some(hatchling_loop::Limit::Room) => ANSWERED_OUT_OF_ROOM,
        Some(hatchling_loop::Limit::Time) => ANSWERED_OUT_OF_TIME,
        Some(hatchling_loop::Limit::Tokens) => ANSWERED_OUT_OF_TOKENS,
        Some(hatchling_loop::Limit::Repeats) => ANSWERED_REPEATING,
        None => 0,
    }
}

/// Prints the final answer of one agent task to stdout, and says by its
/// status whether the run's steps ran out as it answered.
///
/// The library owns the whole subcommand flow (see [`run_command`]);
/// this only moves the answer to stdout. Logs already went to stderr,
/// so the answer stays machine-readable.
///
/// # Errors
///
/// Propagates [`Error`] from [`run_command`]: empty task, missing or
/// invalid model configuration, mint failure, or loop failure.
fn run_task(task_args: &[String]) -> Result<u8, Error> {
    let run = run_command(task_args)?;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{}", run.answer);
    Ok(answered(&run))
}

/// Prints how one seat step ended to stdout, as JSON: the broker checks it
/// again before anything is applied.
///
/// # Errors
///
/// Propagates [`Error`] from [`crate::model::seat_command`].
fn run_seat(seat: &str) -> Result<u8, Error> {
    let ended = crate::model::seat_command(seat)?;
    let said =
        serde_json::to_string(&ended).map_err(|error| Error::LoopFailed(error.to_string()))?;
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{said}");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn main_fails_closed_on_misuse() {
        assert_eq!(
            main("hatchling-agent", &args(&["frobnicate"])),
            ExitCode::from(EX_USAGE)
        );
        assert_eq!(
            main("hatchling-agent", &args(&["run"])),
            ExitCode::from(EX_USAGE)
        );
        assert_eq!(
            main("hatchling-agent", &args(&["run", "   "])),
            ExitCode::from(EX_USAGE)
        );
    }

    #[test]
    fn an_unknown_subcommand_names_the_program_in_its_usage() {
        let result = run("hatchling agent", &args(&["frobnicate"]));
        assert!(
            matches!(&result, Err(Error::Usage(text)) if text.contains("usage: hatchling agent run")),
            "{result:?}"
        );
    }

    #[test]
    fn run_task_refuses_an_empty_task() {
        assert!(run_task(&[]).is_err());
        assert!(run_task(&args(&["  "])).is_err());
    }

    #[test]
    fn run_lifecycle_refuses_without_configuration() {
        // No HATCHLING_* configuration in a test process: the cell never
        // starts, rather than running unconfigured.
        assert!(run_lifecycle().is_err());
    }

    #[test]
    fn help_explains_the_cell_and_every_setting() {
        for flag in ["--help", "-h"] {
            assert_eq!(main("hatchling-agent", &args(&[flag])), ExitCode::SUCCESS);
        }
        let text = help("hatchling agent");
        assert!(text.starts_with("Usage: hatchling agent "));
        assert!(text.contains("cell built by the broker"));
        for variable in crate::environment::ENVIRONMENT {
            assert!(text.contains(variable.name));
            assert!(text.contains(variable.requirement));
            assert!(text.contains(variable.description));
        }
        assert_eq!(
            main("hatchling-agent", &args(&["-h", "extra"])),
            ExitCode::from(EX_USAGE)
        );
    }

    #[test]
    fn a_run_that_answered_as_its_steps_ran_out_has_a_status_of_its_own() {
        use hatchling_core::run_failure::{
            ANSWERED_OUT_OF_ROOM, ANSWERED_OUT_OF_STEPS, ANSWERED_OUT_OF_TIME,
            ANSWERED_OUT_OF_TOKENS, ANSWERED_REPEATING,
        };
        use hatchling_loop::Limit;
        let ran = |limit| crate::model::RunAnswer {
            answer: String::new(),
            limit,
        };
        assert_eq!(answered(&ran(None)), 0);
        assert_eq!(answered(&ran(Some(Limit::Steps))), ANSWERED_OUT_OF_STEPS);
        assert_eq!(answered(&ran(Some(Limit::Room))), ANSWERED_OUT_OF_ROOM);
        assert_eq!(answered(&ran(Some(Limit::Time))), ANSWERED_OUT_OF_TIME);
        assert_eq!(answered(&ran(Some(Limit::Tokens))), ANSWERED_OUT_OF_TOKENS);
        assert_eq!(answered(&ran(Some(Limit::Repeats))), ANSWERED_REPEATING);
    }

    #[test]
    fn valid_args_keeps_tasks_as_task_text() {
        assert!(valid_args(&[]));
        assert!(valid_args(&args(&["run", "task", "with", "words"])));
        assert!(valid_args(&args(&["run", "--a-task-not-a-flag"])));
        assert!(valid_args(&args(&["run"])), "the broker's task");
        assert!(!valid_args(&args(&["bogus"])));
        assert!(valid_args(&args(&["seat", "memory"])));
        assert!(!valid_args(&args(&["seat"])));
        assert!(!valid_args(&args(&["seat", "memory", "extra"])));
        // A loop with no seat is refused before anything is read.
        assert_eq!(
            main("hatchling-agent", &args(&["seat", "bogus"])),
            ExitCode::from(EX_USAGE)
        );
    }
}
