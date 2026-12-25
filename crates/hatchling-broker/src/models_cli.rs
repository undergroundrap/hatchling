//! `hatchling-broker models`: the model servers the owner switches
//! between, from a terminal (WO-066, slice 5).
//!
//! A client of the local API, as `limits` is: run as the owner, without
//! `sudo`. It reads the model as Settings shows it (`read_model`), and
//! switches with the action Settings uses (`switch_model_server`), so the
//! same checks hold: the owner's connection alone, and only to a server
//! the operator set up and egress grants. As Settings does, it says where
//! the owner's words will go, and switches only on their yes.

use std::io::{BufRead, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use hatchling_core::cli::EX_USAGE;
use hatchling_core::ui::{ActionRefusal, ModelServer, ModelState, UiAction, UiActionResult};

use crate::limits_cli::Session;
use crate::model_servers::FIRST;
use crate::schedule_cli::socket;

/// How long the broker has to answer each request.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The usage, for a command that doesn't parse.
pub const USAGE: &str = "\
Usage:
  hatchling-broker models
  hatchling-broker models use <name>

Run it as yourself, not with sudo. With nothing after it, it lists the model
servers the operator set up, by name, and marks the one in use. `use`
says where your words would go, and on your yes switches to that server from
your next message on; `first` is the one Hatchling was installed with. A
model you chose on the old server is forgotten. These are the servers in
Settings › General › Model.";

/// What the owner asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// List the servers.
    List,
    /// Switch to the server by this name.
    Use(String),
}

/// The command `args` ask for.
///
/// # Errors
///
/// What's wrong with them, in a sentence.
pub fn parse(args: &[String]) -> Result<Command, String> {
    match args {
        [] => Ok(Command::List),
        [verb, name] if verb == "use" => Ok(Command::Use(name.clone())),
        _ => Err(String::from("expected nothing, or `use <name>`")),
    }
}

/// `text` as it's safe to print: with what a terminal would act on, such
/// as an escape, escaped. The operator's settings are printed as they set
/// them, and only a few are checked for this.
fn plain(text: &str) -> String {
    if text.chars().any(char::is_control) {
        text.escape_debug().to_string()
    } else {
        text.to_owned()
    }
}

/// `server`, said in a line: its name, its model, and where.
fn line(server: &ModelServer, in_use: bool) -> String {
    let label = plain(server.label.as_deref().unwrap_or("?"));
    let model = plain(server.name.as_deref().unwrap_or("no model set"));
    let endpoint = plain(server.endpoint.as_deref().unwrap_or("no server set"));
    let mark = if in_use { "*" } else { " " };
    let using = if in_use { " (in use)" } else { "" };
    format!("{mark} {label}: {model} at {endpoint}{using}")
}

/// `model`'s servers, said in lines.
#[must_use]
pub fn describe(model: &ModelState) -> Vec<String> {
    if model.servers.is_empty() {
        let only = match (model.configured.as_deref(), model.endpoint.as_deref()) {
            (Some(name), Some(endpoint)) => {
                format!("Hatchling uses {} at {}.", plain(name), plain(endpoint))
            }
            _ => String::from("No model server is set up."),
        };
        return vec![
            only,
            format!("No other server is listed to switch to: {UNLISTED}."),
            String::from(
                "The operator can set up more: docs/hosted-models.md, under \"More than two servers\".",
            ),
        ];
    }
    let mut lines: Vec<String> = model
        .servers
        .iter()
        .map(|server| {
            line(
                server,
                server.label.is_some() && server.label == model.server,
            )
        })
        .collect();
    if let Some(chosen) = model.chosen.as_deref() {
        lines.push(format!("You chose {} on the server in use.", plain(chosen)));
    }
    lines
}

/// The model `result` answers with.
///
/// # Errors
///
/// What the broker said instead, in a sentence.
pub fn model_of(result: UiActionResult) -> Result<ModelState, String> {
    if let UiActionResult::Model { model } = result {
        return Ok(model);
    }
    let UiActionResult::Refused { reason } = result else {
        return Err(String::from("the broker answered with something else"));
    };
    Err(String::from(match reason {
        ActionRefusal::BadRequest
        | ActionRefusal::NoSuchChat
        | ActionRefusal::MainChatOnly
        | ActionRefusal::ChatShares => "there's no server by that name to switch to",
        ActionRefusal::Unavailable => {
            "Hatchling couldn't switch: its settings don't let it reach that server, scheduling is off, a write failed, or no spending limit could be set for a model that costs money. The main chat says if it was the limit. If not, `sudo hatchling-broker doctor` or its log says which"
        }
        ActionRefusal::TooBig => "Hatchling's answer was too long to send",
        ActionRefusal::NotGranted | ActionRefusal::NotConnected => {
            "this connection may not read or switch the model: run this as Hatchling's owner, not with sudo"
        }
    }))
}

/// Why the broker lists no servers: it leaves them out for either.
const UNLISTED: &str =
    "only one is set up, or scheduling is off (`sudo hatchling-broker doctor` says which)";

/// What switching to `server` changes, for the owner to agree to: where
/// their words go from then on.
///
/// Says too that a spend limit comes with a model that's charged for, from
/// `now`, one that isn't (#1465).
fn asked(now: &ModelState, server: &ModelServer) -> Vec<String> {
    use crate::model_choice::charged;
    let model = plain(server.name.as_deref().unwrap_or("its model"));
    let endpoint = server
        .endpoint
        .as_deref()
        .map_or_else(|| String::from("its server"), plain);
    let in_use = now.chosen.as_deref().or(now.configured.as_deref());
    let limit = (!charged(now.endpoint.as_deref(), in_use)
        && charged(server.endpoint.as_deref(), server.name.as_deref()))
    .then(|| {
        format!(
            "{model} costs money. If you have no spending limit, one of {} a month is set first: `hatchling-broker limits` shows it.",
            crate::usage::dollars(crate::model_switch::DEFAULT_SPEND_MICRO_USD)
        )
    });
    let mut lines = vec![
        format!(
            "From now on, what you say to Hatchling, what you've already said to it, and what it remembers and reads for you go to {endpoint} for {model} to answer."
        ),
        String::from(
            "Hatchling keeps your conversation, memory, goals and schedules either way. A model you chose on the server in use is forgotten.",
        ),
    ];
    lines.extend(limit);
    lines
}

/// Carries out `command`, asking the broker with `ask`, and the owner
/// with `confirm` before a switch.
fn run(
    command: Command,
    mut ask: impl FnMut(UiAction) -> Result<UiActionResult, String>,
    confirm: impl FnOnce(&[String], &str) -> Result<bool, String>,
) -> Result<Vec<String>, String> {
    let now = model_of(ask(UiAction::ReadModel {})?)?;
    let name = match command {
        Command::List => return Ok(describe(&now)),
        Command::Use(name) => name,
    };
    if now.servers.is_empty() {
        return Err(format!("no server is listed to switch to: {UNLISTED}"));
    }
    let Some(target) = now
        .servers
        .iter()
        .find(|server| server.label.as_deref() == Some(name.as_str()))
    else {
        return Err(format!(
            "no server is named {name:?}: run `hatchling-broker models` to list them"
        ));
    };
    if now.server.as_deref() == Some(name.as_str()) {
        let mut lines = vec![format!("Hatchling already uses {name}.")];
        lines.extend(describe(&now));
        return Ok(lines);
    }
    if !confirm(&asked(&now, target), &format!("Switch to {name}?"))? {
        return Err(format!(
            "not switched: Hatchling uses {} as it did",
            now.server.as_deref().unwrap_or("the server")
        ));
    }
    let switched = model_of(
        ask(UiAction::SwitchModelServer {
            other: name != FIRST,
            server: Some(name.clone()),
            endpoint: target.endpoint.clone(),
        })
        .map_err(|why| {
            format!("{why}. The switch may or may not have been made: run `hatchling-broker models` to see")
        })?,
    )?;
    let model = switched
        .chosen
        .as_deref()
        .or(switched.configured.as_deref())
        .unwrap_or("its model");
    let mut lines = vec![format!(
        "Hatchling uses {name} from your next message: {}.",
        plain(model)
    )];
    lines.extend(describe(&switched));
    Ok(lines)
}

/// Shows `shown`, asks `question`, and reads a yes as a line from `input`.
///
/// # Errors
///
/// When the answer can't be read.
pub fn confirm_from(
    shown: &[String],
    question: &str,
    input: &mut impl BufRead,
    out: &mut impl std::io::Write,
) -> Result<bool, String> {
    for line in shown {
        let _ = writeln!(out, "{line}");
    }
    let _ = write!(out, "{question} Type yes to switch: ");
    let _ = out.flush();
    let mut answer = String::new();
    std::io::Read::take(&mut *input, 64)
        .read_line(&mut answer)
        .map_err(|error| format!("can't read the answer: {error}"))?;
    Ok(answer.trim() == "yes")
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
    let mut session = Session::open_as(&stream, "models")?;
    run(
        command,
        |action| session.ask(action),
        |shown, question| {
            confirm_from(
                shown,
                question,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout().lock(),
            )
        },
    )
}

/// Runs `models` with `args`, the arguments after it.
#[must_use]
pub fn models_main(program: &str, args: &[String]) -> ExitCode {
    let command = match parse(args) {
        Ok(command) => command,
        Err(why) => {
            let _ = writeln!(
                std::io::stderr().lock(),
                "{program} models: {why}\n\n{USAGE}"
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
            let _ = writeln!(std::io::stderr().lock(), "{program} models: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "models_cli_tests.rs"]
mod tests;
