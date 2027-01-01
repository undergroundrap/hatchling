//! `use-hosted` and `use-local`: the model, its server, its window and the
//! egress that reaches it, switched together in one command.
//!
//! Done by hand, a switch is eight settings in the service's file
//! ([`crate::doctor::SERVICE_SETTINGS`]) that must agree: the endpoint,
//! the model, thinking, the API its server speaks, the window, the
//! allowlist, the egress grants and the app's grants. One typo and the agent can't reach its model. This
//! command makes them agree:
//!
//! 1. It checks what it's given: the model's name, the endpoint, and, for
//!    a local server, that the server has the model.
//! 2. For a hosted one, it makes sure the vault holds the server's key,
//!    asking for it at `secret add`'s prompt when it doesn't (a key typed
//!    or piped, never an argument). A key not given stops it: nothing
//!    else changes. For a paid one, `OpenAI`'s, Anthropic's or a model
//!    `OpenRouter` charges for, it sets a spend limit of $100 a month when
//!    none is set ([`DEFAULT_SPEND_MICRO_USD`]), as the broker's user, and
//!    says what one chat run could cost at the model's price.
//! 3. It writes any server on this machine named as `127.0.0.1` as
//!    `localhost` ([`crate::model_mend`]), and backs the file up, beside it, and writes it whole, the model's
//!    and egress's lines changed and every other line as it was. The old
//!    server stays allowed, so switching back is this command again.
//! 4. It forgets a model the owner chose in the app ([`crate::model_choice`]),
//!    which was one on the old server, and restarts the broker.
//!
//! It runs as root, before the service's settings are taken on, since it
//! writes the file they're read from and restarts the service.
//!
//! With `--add`, a server is set up beside the one in use instead, for the
//! owner to switch to ([`crate::model_add`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use std::process::ExitCode;

use hatchling_core::cli::EX_USAGE;

use crate::environment as env;
use crate::prices::Provider;

/// The command to use a hosted model.
pub const USE_HOSTED: &str = "use-hosted";

/// The command to use a local model.
pub const USE_LOCAL: &str = "use-local";

/// `OpenRouter`: its API, and the free model with a million-token window
/// that calls tools well with thinking off (docs/hosted-models.md).
const OPENROUTER: &str = "https://openrouter.ai/api/v1";
const OPENROUTER_MODEL: &str = "nvidia/nemotron-3-ultra-550b-a55b:free";
const OPENROUTER_WINDOW: u32 = 1_000_000;

/// `OpenAI`'s own API, through its Responses API, and the model its model
/// pages say to start with (2026-12-05). It takes 922,000 tokens in, but
/// above 272,000 a call costs twice as much to read and half as much again
/// to write, so its window is held there; `--window` gives it more.
const OPENAI: &str = "https://api.openai.com/v1";
const OPENAI_MODEL: &str = "gpt-6.2-astra";
const OPENAI_WINDOW: u32 = 272_000;

/// Anthropic's own API, through Messages, and the model its models page
/// says to start with, with its million-token window (2026-12-05).
const ANTHROPIC: &str = "https://api.anthropic.com/v1";
const ANTHROPIC_MODEL: &str = "claude-opus-5-5";
const ANTHROPIC_WINDOW: u32 = 1_000_000;

/// A hosted model's server, its API and the model used on it unless the
/// owner names another.
struct Preset {
    /// What `use-hosted` calls it.
    name: &'static str,
    endpoint: &'static str,
    /// The API it speaks; none for chat completions, or what an earlier
    /// switch to it set.
    api: Option<&'static str>,
    model: &'static str,
    /// The model's window, used only with that model.
    window: u32,
    /// Whether the model is used with thinking off.
    thinking_off: bool,
}

/// The presets.
const PRESETS: [Preset; 3] = [
    Preset {
        name: "openrouter",
        endpoint: OPENROUTER,
        api: None,
        model: OPENROUTER_MODEL,
        window: OPENROUTER_WINDOW,
        thinking_off: true,
    },
    Preset {
        name: "openai",
        endpoint: OPENAI,
        api: Some("responses"),
        model: OPENAI_MODEL,
        window: OPENAI_WINDOW,
        thinking_off: false,
    },
    Preset {
        name: "anthropic",
        endpoint: ANTHROPIC,
        api: Some("messages"),
        model: ANTHROPIC_MODEL,
        window: ANTHROPIC_WINDOW,
        thinking_off: false,
    },
];

/// The preset `name` names.
fn preset_named(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|preset| preset.name == name)
}

/// The spend limit a switch to a paid model sets when none is set: $100
/// a month (the maintainer, 2026-12-03), in millionths of a dollar.
pub const DEFAULT_SPEND_MICRO_USD: u64 = 100_000_000;

/// Ollama's API on this machine, a local model's server by default.
const OLLAMA: &str = "http://localhost:11434/v1";

/// How the commands are used.
const USAGE: &str = "usage: sudo hatchling-broker use-hosted openrouter|openai|anthropic [--model <id>] [--window <tokens>] [--thinking off|on] [--add [--name <name>]] [--no-restart]\n       sudo hatchling-broker use-hosted --endpoint https://<host>[:<port>]/<path> --model <id> [--window <tokens>] [--thinking off|on] [--add --name <name>] [--no-restart]\n       sudo hatchling-broker use-local --model <name> [--endpoint http://localhost:<port>/<path>] [--window <tokens>] [--thinking off|on] [--add [--name <name>]] [--no-restart]\n--add sets the server up beside the one in use, for the owner to switch to, and changes nothing else.";

/// What to switch to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The API's base URL.
    pub endpoint: String,
    /// Its `host:port`: what egress allows and grants.
    pub destination: String,
    /// The API it speaks, when a preset says: `None` is the one a server
    /// already set up speaks, or chat completions.
    pub api: Option<&'static str>,
    /// The model's id on it.
    pub model: String,
    /// Its window in tokens, when known; none is learned (Ollama says
    /// it) or unknown.
    pub window: Option<u32>,
    /// Thinking off (`disabled`), or the provider's default (`None`).
    pub thinking_off: bool,
    /// Whether it's a server on this machine, reached in plain HTTP.
    pub local: bool,
    /// Whether to restart the broker after.
    pub restart: bool,
    /// With `--add`, the name it's set up under, beside the server in use,
    /// for the owner to switch to: `--name`, else the preset's, else
    /// `local` for a local server. None switches to it.
    pub add: Option<String>,
}

/// What's asked for, read from `args` (after the command), or what's
/// wrong with it.
///
/// # Errors
///
/// What's wrong, in a sentence, for a usage error.
pub fn target(command: &str, args: &[&str]) -> Result<Target, String> {
    let (preset, rest) = match (command, args) {
        (USE_HOSTED, [name, rest @ ..]) if preset_named(name).is_some() => {
            (preset_named(name), rest)
        }
        (USE_HOSTED | USE_LOCAL, rest) => (None, rest),
        _ => return Err(String::from("not a model switch")),
    };
    let (mut endpoint, mut model, mut window, mut thinking, mut restart) =
        (None, None, None, None, true);
    let (mut add, mut label) = (false, None);
    let mut words = rest.iter();
    while let Some(flag) = words.next() {
        let mut value = || {
            words
                .next()
                .map(|value| (*value).to_owned())
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match *flag {
            "--endpoint" => endpoint = Some(value()?),
            "--model" => model = Some(value()?),
            "--window" => window = Some(value()?),
            "--thinking" => thinking = Some(value()?),
            "--no-restart" => restart = false,
            "--add" => add = true,
            "--name" => label = Some(value()?),
            other => return Err(format!("{other} isn't an option of {command}")),
        }
    }
    let local = command == USE_LOCAL;
    let add = server_label(add, label, preset, local)?;
    let (endpoint, destination) = endpoint_of(preset, endpoint, local)?;
    let model = match (preset, model) {
        (_, Some(model)) => model,
        (Some(preset), None) => String::from(preset.model),
        (None, None) => return Err(String::from("--model names the model")),
    };
    if !crate::model_choice::valid_name(&model) {
        return Err(format!("{model:?} can't be a model's id"));
    }
    let preset_model = preset.filter(|preset| model == preset.model);
    let window = match window {
        Some(window) => Some(
            window
                .parse::<u32>()
                .ok()
                .filter(|window| *window >= crate::config::MIN_CONTEXT_WINDOW)
                .ok_or_else(|| {
                    format!(
                        "--window is a number of tokens, at least {}",
                        crate::config::MIN_CONTEXT_WINDOW
                    )
                })?,
        ),
        None => preset_model.map(|preset| preset.window),
    };
    let thinking_off = match thinking.as_deref() {
        Some("off") => true,
        Some("on") => false,
        Some(other) => return Err(format!("--thinking is off or on, not {other:?}")),
        None => preset_model.is_some_and(|preset| preset.thinking_off),
    };
    Ok(Target {
        endpoint,
        destination,
        api: preset.and_then(|preset| preset.api),
        model,
        window,
        thinking_off,
        local,
        restart,
        add,
    })
}

/// The endpoint to write down, and its `host:port`: `preset`'s, or `given`
/// (`--endpoint`), or Ollama's for a `local` server with none. It's one the
/// agent takes, by the agent's own rule, so every run can use it (#1422).
fn endpoint_of(
    preset: Option<&Preset>,
    given: Option<String>,
    local: bool,
) -> Result<(String, String), String> {
    let endpoint = match (preset, given) {
        (Some(preset), Some(_)) => {
            return Err(format!("{} names its endpoint already", preset.name));
        }
        (Some(preset), None) => String::from(preset.endpoint),
        (None, Some(given)) => as_localhost(&given).unwrap_or(given),
        (None, None) if local => String::from(OLLAMA),
        (None, None) => {
            return Err(String::from(
                "say which: openrouter, openai, anthropic, or --endpoint",
            ));
        }
    };
    let destination = destination_of(&endpoint, local)?;
    hatchling_model::Endpoint::parse(&endpoint).map_err(|error| error.to_string())?;
    Ok((endpoint, destination))
}

/// `endpoint`, a server at `http://127.0.0.1`, by the one name the agent and
/// egress take this machine's by, `localhost`. None for any other.
pub(crate) fn as_localhost(endpoint: &str) -> Option<String> {
    let rest = endpoint.strip_prefix("http://127.0.0.1")?;
    (rest.is_empty() || rest.starts_with([':', '/'])).then(|| format!("http://localhost{rest}"))
}

/// What's said when `target`'s endpoint isn't written down as it was given
/// in `words`: none when it is.
fn renamed(words: &[&str], target: &Target) -> Option<String> {
    let given = words
        .iter()
        .find(|word| as_localhost(word).as_ref() == Some(&target.endpoint))?;
    Some(format!(
        "{given} is written down as {}: the same server, by the name Hatchling uses for this machine.",
        target.endpoint
    ))
}

/// The name a server `--add` sets up goes by: `label` (`--name`), else
/// `preset`'s, else `local` for a local server. Only with `--add`.
fn server_label(
    add: bool,
    label: Option<String>,
    preset: Option<&Preset>,
    local: bool,
) -> Result<Option<String>, String> {
    if !add {
        return match label {
            Some(_) => Err(String::from(
                "--name names a server --add sets up beside the one in use",
            )),
            None => Ok(None),
        };
    }
    let label = label
        .or_else(|| preset.map(|preset| String::from(preset.name)))
        .or_else(|| local.then(|| String::from("local")))
        .ok_or_else(|| String::from("--add with --endpoint needs --name <name>, the server's"))?;
    crate::model_servers::check_name(&label)?;
    Ok(Some(label))
}

/// Whether `one` and `other` are one server, by the agent's own reading.
pub(crate) fn same_server(one: &str, other: &str) -> bool {
    use hatchling_model::Endpoint;
    one == other
        || matches!((Endpoint::parse(one), Endpoint::parse(other)), (Ok(one), Ok(other)) if one == other)
}

/// The `host:port` of `endpoint`: `https` for a hosted server (port 443
/// unless it says), plain `http` on this machine for a local one. Its
/// characters are a URL's plain ones, so it's written as it is.
///
/// Settings from before #1422 may name this machine as `127.0.0.1`: they're
/// read, so the broker starts, and [`crate::model_mend`] puts them right.
pub(crate) fn destination_of(endpoint: &str, local: bool) -> Result<String, String> {
    let plain = endpoint
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-._~:/%".contains(&byte));
    if !plain {
        return Err(format!("{endpoint:?} has a character an endpoint doesn't"));
    }
    let (scheme, default_port) = if local {
        ("http://", None)
    } else {
        ("https://", Some("443"))
    };
    let rest = endpoint.strip_prefix(scheme).ok_or_else(|| {
        if local {
            format!("{endpoint} isn't http://localhost:<port>/...: a local model's server is on this machine")
        } else {
            format!("{endpoint} isn't https://...: a hosted model is reached over TLS")
        }
    })?;
    let authority = rest
        .split_once('/')
        .map_or(rest, |(authority, _)| authority);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, default_port),
    };
    let port = port
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0);
    let Some(port) = port.filter(|_| !host.is_empty()) else {
        return Err(format!("{endpoint} has no host and port"));
    };
    if local && !matches!(host, "localhost" | "127.0.0.1") {
        return Err(format!(
            "{endpoint} isn't on this machine: use-local is for localhost; a server elsewhere is use-hosted"
        ));
    }
    Ok(format!("{host}:{port}"))
}

/// `list` (comma-separated), with `item` added at its end unless an item
/// is already `same` as it.
fn with_item(list: Option<&String>, item: &str, same: impl Fn(&str) -> bool) -> String {
    let mut items: Vec<&str> = list
        .map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !items.iter().any(|existing| same(existing)) {
        items.push(item);
    }
    items.join(",")
}

/// Whether `item`, an allowlist entry or a grant, is for `127.0.0.1`.
/// Egress takes this machine as `localhost` alone, and an allowlist with
/// such an entry allows nothing at all (#1422).
pub(crate) fn by_number(item: &str) -> bool {
    allowed(item.strip_prefix("egress:").unwrap_or(item)).starts_with("127.0.0.1:")
}

/// An allowlist entry's `host:port`, its qualifier taken off.
pub(crate) fn allowed(entry: &str) -> &str {
    ["public:", "local:", "local-keyless:", "internal:"]
        .iter()
        .find_map(|qualifier| entry.strip_prefix(qualifier))
        .unwrap_or(entry)
}

/// The settings to change, from `settings`, to switch to `target`: each
/// key's new value, or `None` to take its line out.
///
/// A server the settings name as `127.0.0.1` is written as `localhost`
/// first ([`crate::model_mend`]), so the one switched from is kept as one
/// the owner can switch back to (#1422).
#[must_use]
pub fn changes(
    settings: &BTreeMap<String, String>,
    target: &Target,
) -> Vec<(&'static str, Option<String>)> {
    let mended = crate::model_mend::mended(settings);
    let settings = &mended.settings;
    let mut changes = vec![
        (
            env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name,
            Some(target.endpoint.clone()),
        ),
        (
            env::HATCHLING_SCHEDULER_MODEL_NAME.name,
            Some(target.model.clone()),
        ),
        (
            env::HATCHLING_SCHEDULER_MODEL_REASONING.name,
            target.thinking_off.then(|| String::from("disabled")),
        ),
        // The API: the preset's, the one a server already set up speaks,
        // the current or the other, or chat completions (WO-066).
        (
            env::HATCHLING_SCHEDULER_MODEL_API.name,
            target
                .api
                .map(String::from)
                .or_else(|| api_of(settings, target)),
        ),
        (
            env::HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW.name,
            target.window.map(|window| window.to_string()),
        ),
    ];
    changes.extend(reaching(settings, target));
    // The server switched from stays set up, as the other one the owner
    // may switch back to from the app ([`crate::model_choice::switch`]).
    let other = switched_from(settings, target).map_or_else(
        || crate::model_mend::second_taken_out(&with(settings, &changes)),
        |(endpoint, name)| moved_to_other(settings, endpoint, name),
    );
    changes.extend(other);
    with_mended(mended.changes, changes)
}

/// `settings` with `changes` made.
fn with(
    settings: &BTreeMap<String, String>,
    changes: &[(&'static str, Option<String>)],
) -> BTreeMap<String, String> {
    let mut after = settings.clone();
    for (key, value) in changes {
        match value {
            Some(value) => after.insert((*key).to_owned(), value.clone()),
            None => after.remove(*key),
        };
    }
    after
}

/// `changes`, after those of `mended` to settings they leave alone.
pub(crate) fn with_mended(
    mut mended: Vec<(&'static str, Option<String>)>,
    changes: Vec<(&'static str, Option<String>)>,
) -> Vec<(&'static str, Option<String>)> {
    mended.retain(|(key, _)| !changes.iter().any(|(changed, _)| changed == key));
    mended.extend(changes);
    mended
}

/// The settings to change, from `settings`, so the service reaches
/// `target`'s server: egress allows and grants it, to runs and, where the
/// app has grants, to the chat.
pub(crate) fn reaching(
    settings: &BTreeMap<String, String>,
    target: &Target,
) -> Vec<(&'static str, Option<String>)> {
    let destination = target.destination.as_str();
    let entry = if target.local {
        format!("local-keyless:{destination}")
    } else {
        destination.to_owned()
    };
    let mut changes = vec![
        (
            env::HATCHLING_EGRESS_ALLOWLIST.name,
            Some(with_item(
                settings.get(env::HATCHLING_EGRESS_ALLOWLIST.name),
                &entry,
                |existing| allowed(existing) == destination,
            )),
        ),
        (
            env::HATCHLING_EGRESS_GRANTS.name,
            Some(with_item(
                settings.get(env::HATCHLING_EGRESS_GRANTS.name),
                destination,
                |existing| existing == destination,
            )),
        ),
    ];
    // The app's chat calls the model with the app's grants: where it has
    // some, the new server is among them.
    if let Some(grants) = settings.get(env::HATCHLING_API_GRANTS.name) {
        let grant = format!("egress:{destination}");
        changes.push((
            env::HATCHLING_API_GRANTS.name,
            Some(with_item(Some(grants), &grant, |existing| {
                existing == grant
            })),
        ));
    }
    changes
}

/// The settings that keep the server in use, `name` at `endpoint`, set up
/// as the other, from `settings`.
fn moved_to_other(
    settings: &BTreeMap<String, String>,
    endpoint: String,
    name: String,
) -> Vec<(&'static str, Option<String>)> {
    let old = |key: &str| {
        settings
            .get(key)
            .filter(|value| !value.trim().is_empty())
            .cloned()
    };
    vec![
        (
            env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name,
            Some(endpoint),
        ),
        (env::HATCHLING_SCHEDULER_MODEL_OTHER_NAME.name, Some(name)),
        (
            env::HATCHLING_SCHEDULER_MODEL_OTHER_REASONING.name,
            old(env::HATCHLING_SCHEDULER_MODEL_REASONING.name),
        ),
        (
            env::HATCHLING_SCHEDULER_MODEL_OTHER_API.name,
            old(env::HATCHLING_SCHEDULER_MODEL_API.name),
        ),
        (
            env::HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW.name,
            old(env::HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW.name),
        ),
    ]
}

/// The server, and model, `settings` use, when a switch to `target` moves
/// off it: its endpoint and model's name. None when there's none, it's the
/// server switched to, or it's at an address no run can use.
fn switched_from(settings: &BTreeMap<String, String>, target: &Target) -> Option<(String, String)> {
    let set = |key: &str| {
        settings
            .get(key)
            .filter(|value| !value.trim().is_empty())
            .cloned()
    };
    let endpoint = set(env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name)?;
    let name = set(env::HATCHLING_SCHEDULER_MODEL_NAME.name)?;
    (!same_server(&endpoint, &target.endpoint)
        && crate::model_choice::valid_name(&name)
        && hatchling_model::Endpoint::parse(&endpoint).is_ok())
    .then_some((endpoint, name))
}

/// The API `target` speaks, when it's a server `settings` already set up:
/// the current one's, or the other's. Any other speaks chat completions
/// (WO-066): `None`, the default.
fn api_of(settings: &BTreeMap<String, String>, target: &Target) -> Option<String> {
    let set = |key: &str| {
        settings
            .get(key)
            .filter(|value| !value.trim().is_empty())
            .cloned()
    };
    [
        (
            env::HATCHLING_SCHEDULER_MODEL_ENDPOINT.name,
            env::HATCHLING_SCHEDULER_MODEL_API.name,
        ),
        (
            env::HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT.name,
            env::HATCHLING_SCHEDULER_MODEL_OTHER_API.name,
        ),
    ]
    .into_iter()
    .find(|(endpoint, _)| set(endpoint).as_deref() == Some(target.endpoint.as_str()))
    .and_then(|(_, api)| set(api))
}

/// `text`, a settings file, with `changes` made.
///
/// A changed key's first line holds its new value (later ones go), a key
/// set to `None` loses its lines, and a new key goes at the end. Every
/// other line, comments included, is as it was.
#[must_use]
pub fn edited(text: &str, changes: &[(&str, Option<String>)]) -> String {
    let key_of = |line: &str| -> Option<String> {
        let line = line.trim_start();
        if line.starts_with(['#', ';']) {
            return None;
        }
        line.split_once('=').map(|(key, _)| key.trim().to_owned())
    };
    let mut written = std::collections::BTreeSet::new();
    let mut out = String::new();
    for line in text.lines() {
        let change = key_of(line).and_then(|key| {
            changes
                .iter()
                .find(|(changed, _)| *changed == key)
                .map(|(changed, value)| (*changed, value))
        });
        match change {
            None => {
                out.push_str(line);
                out.push('\n');
            }
            Some((key, Some(value))) if written.insert(key) => {
                let _ = writeln!(out, "{key}={value}");
            }
            Some(_) => {}
        }
    }
    for (key, value) in changes {
        if let Some(value) = value {
            if !written.contains(key) {
                let _ = writeln!(out, "{key}={value}");
            }
        }
    }
    out
}

/// Runs `use-hosted` or `use-local` with `args` (the command first).
#[must_use]
pub fn switch_main(program: &str, args: &[String]) -> ExitCode {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (command, rest) = words
        .split_first()
        .map_or(("", &[][..]), |(command, rest)| (*command, rest));
    let mut err = std::io::stderr().lock();
    let target = match target(command, rest) {
        Ok(target) => target,
        Err(why) => {
            let _ = writeln!(err, "{program} {command}: {why}\n{USAGE}");
            return ExitCode::from(EX_USAGE);
        }
    };
    drop(err);
    match switch(&target, Path::new(crate::doctor::SERVICE_SETTINGS)) {
        Ok(()) => {
            if let Some(said) = renamed(rest, &target) {
                let _ = writeln!(std::io::stdout().lock(), "{said}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            let _ = writeln!(std::io::stderr().lock(), "{program} {command}: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Switches the service whose settings are at `path` to `target`, as
/// root: the file must be root's, the key is asked for by this program's
/// `secret add`, and the broker is restarted by `systemctl`.
fn switch(target: &Target, path: &Path) -> Result<(), String> {
    if hatchling_sys::euid() != 0 {
        return Err(String::from(
            "it changes the service's settings and restarts it: run it with sudo",
        ));
    }
    let program = std::env::current_exe()
        .map_err(|err| format!("can't find this program to ask for the key: {err}"))?;
    let steps = Steps {
        owner: 0,
        ask_key: &|destination| ask_key(&program, destination),
        spend_limit: &default_spend_limit_as_broker,
        restart: &|| restart(Path::new("systemctl")),
    };
    switch_with(target, path, &steps, &mut std::io::stdout().lock())
}

/// What a switch does outside the settings file, so each can be told
/// apart: the file's owner, asking for a key, the spend limit, restarting
/// the broker.
pub(crate) struct Steps<'a> {
    /// Whose the settings file must be.
    pub(crate) owner: u32,
    /// Makes sure the vault holds the key for a `host:port`.
    pub(crate) ask_key: &'a dyn Fn(&str) -> Result<(), String>,
    /// Sets the spend limit in a usage directory when none is set
    /// ([`default_spend_limit`]).
    pub(crate) spend_limit: &'a dyn Fn(&Path) -> Result<Defaulted, String>,
    /// Restarts the broker.
    pub(crate) restart: &'a dyn Fn() -> Result<(), String>,
}

/// Switches the settings at `path` to `target`, with `steps`, saying what
/// it did on `out`; or, with `--add`, sets `target` up beside the server
/// in use.
pub(crate) fn switch_with(
    target: &Target,
    path: &Path,
    steps: &Steps<'_>,
    out: &mut dyn std::io::Write,
) -> Result<(), String> {
    if target.add.is_some() {
        return crate::model_add::add_with(target, path, steps, out);
    }
    let text = crate::service_settings::read_trusted_text(path, steps.owner)
        .map_err(|unread| format!("{}\n{}", unread.what, unread.fix))?;
    let given = crate::doctor::parse_settings(&text);
    let mended = crate::model_mend::mended(&given);
    let settings = mended.settings;
    let paid = paid(target)
        .map(|provider| usage_dir(&settings, target).map(|usage| (provider, usage)))
        .transpose()?;
    if target.local {
        has_model(target)?;
    } else {
        let _ = writeln!(out, "The key for {}:", target.destination);
        (steps.ask_key)(&target.destination)?;
    }
    if let Some((provider, usage)) = paid {
        limit_spend(target, provider, &usage, steps, out)?;
    }
    let backup = rewrite(path, &text, &changes(&given, target))?;
    for said in &mended.said {
        let _ = writeln!(out, "{said}");
    }
    let _ = writeln!(
        out,
        "Hatchling uses {} at {}{}{}. The old settings are in {}.",
        target.model,
        target.endpoint,
        target.window.map_or_else(String::new, |window| format!(
            ", with a {window}-token window"
        )),
        if target.thinking_off {
            ", thinking off"
        } else {
            ""
        },
        backup.display()
    );
    if let Some((endpoint, name)) = switched_from(&settings, target) {
        let _ = writeln!(
            out,
            "{name} at {endpoint} stays set up: switch back to it in the app, under Settings, General, Model."
        );
    }
    if let Some(root) = settings.get(env::HATCHLING_SCHEDULER_DIR.name) {
        let owner = crate::config::owner_dir_of(Path::new(root));
        let owners = crate::broker_user::own_users();
        if forget(&owner, crate::model_choice::MODEL_FILE, &owners) {
            let _ = writeln!(
                out,
                "The model chosen in the app was one on the old server: it's forgotten."
            );
        }
        // The broker may still keep one until it restarts. What says which
        // server that's for (`MODEL_FOR_FILE`) stays, or a choice kept right
        // now would come to count for the new server (#1441).
        // A switch the owner made in the app was between the old servers:
        // kept, it could come back to life on a later switch.
        if forget(&owner, crate::model_choice::SERVER_FILE, &owners) {
            let _ = writeln!(
                out,
                "The server switched to in the app was one of the old pair: it's forgotten."
            );
        }
    }
    if !target.restart {
        let _ = writeln!(
            out,
            "Restart the broker to use it: `sudo systemctl restart hatchling`."
        );
        return Ok(());
    }
    (steps.restart)()?;
    let _ = writeln!(
        out,
        "Restarted the broker. Send a message in the app to check it."
    );
    Ok(())
}

/// The provider that charges for `target`'s calls: a hosted server the
/// broker prices, but not for a model `OpenRouter` gives free.
pub(crate) fn paid(target: &Target) -> Option<Provider> {
    if target.local {
        return None;
    }
    crate::prices::provider_of(&target.destination)
        .filter(|provider| !crate::prices::is_free(*provider, &target.model))
}

/// Where `settings` count what model calls cost: beside the scheduler's
/// store, as the broker does ([`crate::config`]). A switch to a model
/// `target`'s provider charges for needs it, to set a spend limit there,
/// so with none, or one not absolute, which the broker refuses, it's
/// refused before anything is asked for or changed.
pub(crate) fn usage_dir(
    settings: &BTreeMap<String, String>,
    target: &Target,
) -> Result<std::path::PathBuf, String> {
    let root = settings
        .get(env::HATCHLING_SCHEDULER_DIR.name)
        .map(|root| Path::new(root.trim()))
        .filter(|root| root.is_absolute())
        .ok_or_else(|| {
            format!(
                "{} calls cost money, and Hatchling counts what they cost beside the scheduler's store, which the settings don't name as an absolute path ({}), so no spend limit could hold them: nothing was changed",
                target.model,
                env::HATCHLING_SCHEDULER_DIR.name
            )
        })?;
    Ok(root.with_extension("usage"))
}

/// Before a switch to a model `provider` charges for: sets the spend
/// limit in `usage` by `steps` when none is set, and says what one chat
/// run could cost, and who sees what's sent. When no limit could be set,
/// the settings aren't changed.
pub(crate) fn limit_spend(
    target: &Target,
    provider: Provider,
    usage: &Path,
    steps: &Steps<'_>,
    out: &mut dyn std::io::Write,
) -> Result<(), String> {
    let unchanged = |why: &str| format!("{why}; the settings weren't changed");
    match (steps.spend_limit)(usage).map_err(|why| unchanged(&why))? {
        Defaulted::Set => {
            let _ = writeln!(
                out,
                "A spend limit of {} a month is set, as none was: change it under Settings, Usage, or with `hatchling-broker limits`.",
                crate::usage::dollars(DEFAULT_SPEND_MICRO_USD)
            );
        }
        Defaulted::Kept => {
            let _ = writeln!(out, "Your spend limit stays as you set it.");
        }
        Defaulted::Unreadable => {
            return Err(unchanged(
                "your usage limits can't be read, so no spend limit could be set: set them again under Settings, Usage, or with `hatchling-broker limits set month-spend 100 --afresh`",
            ));
        }
        Defaulted::NotWritten => {
            return Err(unchanged(
                "no spend limit could be written: see `journalctl -u hatchling`, or set one under Settings, Usage",
            ));
        }
    }
    let _ = writeln!(out, "{}", run_cost(target, provider));
    let _ = writeln!(
        out,
        "{} sees what Hatchling sends the model, and keeps it as its API's terms say: docs/hosted-models.md says what each provider keeps.",
        match provider {
            Provider::OpenAi => "OpenAI",
            Provider::Anthropic => "Anthropic",
            Provider::OpenRouter => "OpenRouter, and the provider it routes to,",
        }
    );
    Ok(())
}

/// What one chat run could cost on `target`, at `provider`'s standard
/// price ([`crate::prices::PRICES_OF`]), 1.1x at one of `OpenAI`'s
/// regional hosts.
///
/// A run's calls stop once they've sent
/// [`crate::run_launcher::CHAT_RUN_TOKENS`], and the call that passes it
/// finishes, so what a run sends counts as at most that and one window
/// more, each token at most the model's dearest way of sending one. With no
/// window known, that last call is said apart, and the model's long price is
/// used. A token read from the cache counts as its price's share of one
/// (#1583), said where that's less than one: a run may send more then, for
/// no more, as the share is rounded up. What a run writes is priced apart.
/// `OpenRouter` states each call's cost, which the limit counts.
fn run_cost(target: &Target, provider: Provider) -> String {
    let budget = crate::run_launcher::CHAT_RUN_TOKENS;
    let share = crate::prices::cached_share(provider, &target.model);
    let (cached, verb) = if share < hatchling_core::CachedShare::FULL {
        let percent = share.percent();
        (
            format!(", one read from the cache counted as {percent}% of one"),
            "count as",
        )
    } else {
        (String::new(), "send")
    };
    if provider == Provider::OpenRouter {
        return format!(
            "One chat run stops once its calls have sent {} tokens{cached}. OpenRouter says what each call cost, and the limit counts that: {}'s price is on its page.",
            crate::usage::grouped(budget),
            target.model
        );
    }
    let price = crate::prices::per_million(
        provider,
        &target.model,
        target.window.map_or(u64::MAX, u64::from),
    );
    let here = |micro| crate::prices::at_destination(&target.destination, micro);
    let (read, written) = (here(price.read), here(price.written));
    let (most, last) = target.window.map_or((budget, None), |window| {
        (budget.saturating_add(u64::from(window)), Some(window))
    });
    let whose = if price.unlisted {
        format!(
            "{} isn't among Hatchling's prices of {}, so it's counted at its provider's dearest:",
            target.model,
            crate::prices::PRICES_OF
        )
    } else {
        format!(
            "At {}'s standard prices of {},",
            target.model,
            crate::prices::PRICES_OF
        )
    };
    let sent = last.map_or_else(
        || {
            format!(
                "its calls {verb} up to {}, and one more",
                crate::usage::grouped(budget)
            )
        },
        |window| {
            format!(
                "its calls {verb} at most {}, its last at its {}-token window",
                crate::usage::grouped(most),
                crate::usage::grouped(u64::from(window))
            )
        },
    );
    format!(
        "One chat run stops once its calls have sent {} tokens{cached}, so {sent}. {whose} that's at most {}{} ({} a million, its dearest for sending), and {} a million it writes.",
        crate::usage::grouped(budget),
        crate::usage::dollars(most.saturating_mul(read) / 1_000_000),
        if last.is_some() {
            ""
        } else {
            " and that last call"
        },
        crate::usage::dollars(read),
        crate::usage::dollars(written)
    )
}

/// What [`default_spend_limit`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Defaulted {
    /// No spend limit was set: it's [`DEFAULT_SPEND_MICRO_USD`] a month.
    Set,
    /// One was, and stays.
    Kept,
    /// The limits can't be read.
    Unreadable,
    /// It couldn't be written.
    NotWritten,
}

impl Defaulted {
    /// Each, in the order its child answers it.
    const ALL: [Self; 4] = [Self::Set, Self::Kept, Self::Unreadable, Self::NotWritten];

    /// How a child answers it.
    fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|known| *known == self)
            .and_then(|at| u8::try_from(at).ok())
            .unwrap_or(u8::MAX)
    }

    /// What a child's answer says.
    fn of(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }
}

/// Sets the owner's spend limit in the usage directory `dir` to
/// [`DEFAULT_SPEND_MICRO_USD`] a month when no spend limit, a day's or a
/// month's, is set, keeping their token limits.
pub(crate) fn default_spend_limit(dir: &Path) -> Defaulted {
    match crate::usage::limit_when_none(dir, DEFAULT_SPEND_MICRO_USD) {
        Ok(true) => Defaulted::Set,
        Ok(false) => Defaulted::Kept,
        Err(None) => Defaulted::Unreadable,
        Err(Some(_)) => Defaulted::NotWritten,
    }
}

/// [`default_spend_limit_as`] the broker's user.
fn default_spend_limit_as_broker(usage: &Path) -> Result<Defaulted, String> {
    let (uid, gid) = crate::broker_user::broker_user()
        .map_err(|err| err.to_string())?
        .ok_or_else(|| String::from("there's no broker user to set the spend limit as"))?;
    default_spend_limit_as(usage, uid, gid)
}

/// Sets the default spend limit in `usage` from root, as `uid` and `gid`.
///
/// The limit is written as the user whose directory it is, so a link
/// planted there reaches only what that user may
/// ([`hatchling_sys::as_user`]).
///
/// A directory that isn't that user's yet is made, or handed to it, as
/// the broker does when it starts ([`crate::keeper::hand_to`]). One that
/// is already its is left as it is: that user may be acting in it, so
/// root changes nothing there.
///
/// # Errors
///
/// Why the directory couldn't be handed over, or the user's child gave
/// no answer.
pub fn default_spend_limit_as(usage: &Path, uid: u32, gid: u32) -> Result<Defaulted, String> {
    use std::os::unix::fs::MetadataExt as _;
    let theirs = std::fs::symlink_metadata(usage)
        .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.gid() == gid);
    if !theirs {
        crate::keeper::hand_to(
            crate::broker_user::BROKER_USER,
            &[usage.to_path_buf()],
            uid,
            gid,
        )?;
    }
    let code = hatchling_sys::as_user(uid, gid, SPEND_LIMIT_DEADLINE, || {
        default_spend_limit(usage).code()
    })
    .map_err(|err| format!("the spend limit couldn't be set: {err}"))?;
    Defaulted::of(code).ok_or_else(|| String::from("the spend limit couldn't be set"))
}

/// How long setting the spend limit may take: a file read and written.
const SPEND_LIMIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether the owner's choice `name` in `dir` went: run as root, in a
/// directory the broker's user owns, only a file of `owners`' does.
/// Anything else planted at the name stays, and isn't said to be forgotten.
fn forget(dir: &Path, name: &str, owners: &[u32]) -> bool {
    let file = dir.join(name);
    hatchling_sys::remove_file_of(&file, hatchling_sys::FileKind::Regular, owners)
        .is_ok_and(|removed| removed)
}

/// How long the server is given to say which models it runs elsewhere.
const ASK: std::time::Duration = std::time::Duration::from_secs(3);

/// Whether the local server `target` names has its model: before
/// anything changes, a model it hasn't, or runs somewhere else, is refused.
pub(crate) fn has_model(target: &Target) -> Result<(), String> {
    let away = || {
        Err(format!(
            "{} doesn't run on this machine: the server at {} sends what it's asked to another. Choose a model that runs here, or a hosted one with use-hosted; nothing was changed",
            target.model, target.endpoint
        ))
    };
    if hatchling_egress::policy::cloud_model(&target.model) {
        return away();
    }
    let models = crate::model_choice::available(&target.endpoint).ok_or_else(|| {
        format!(
            "nothing at {} lists its models: start the model's server (for Ollama, `sudo systemctl start ollama`); nothing was changed",
            target.endpoint
        )
    })?;
    let latest = format!("{}:latest", target.model);
    let is_it = |id: &String| *id == target.model || *id == latest;
    if models.iter().any(is_it) {
        return Ok(());
    }
    let elsewhere = crate::doctor::plain_http(&target.endpoint)
        .map(|(authority, _)| crate::model_window::elsewhere_at(authority, ASK, ASK))
        .unwrap_or_default();
    if elsewhere.iter().any(is_it) {
        return away();
    }
    Err(format!(
        "the server at {} has no model {}: fetch it first (for Ollama, `ollama pull {}`); nothing was changed",
        target.endpoint, target.model, target.model
    ))
}

/// Makes sure the vault holds the key for `destination`, by `program`'s
/// `secret add --for <destination> --if-missing`: asked for at its prompt,
/// or from a pipe, when it doesn't.
fn ask_key(program: &Path, destination: &str) -> Result<(), String> {
    let given = std::process::Command::new(program)
        .args(["secret", "add", "--for", destination, "--if-missing"])
        .status()
        .map_err(|err| format!("can't ask for the key: {err}"))?;
    if given.success() {
        Ok(())
    } else {
        Err(String::from(
            "the key wasn't stored, so nothing was changed",
        ))
    }
}

/// Restarts the broker's service with `systemctl`, the program at that
/// name or path.
fn restart(systemctl: &Path) -> Result<(), String> {
    let restarted = std::process::Command::new(systemctl)
        .args(["restart", "hatchling.service"])
        .status()
        .map_err(|err| {
            format!("can't restart the broker: {err}; `sudo systemctl restart hatchling` does")
        })?;
    if restarted.success() {
        Ok(())
    } else {
        Err(String::from(
            "the broker didn't restart: see `journalctl -u hatchling`, and `sudo hatchling-broker doctor`",
        ))
    }
}

/// Writes `text`, the settings at `path`, with `changes` made: the old
/// file backed up beside it first, the new one written whole beside and
/// put in place. Answers where the backup is.
pub(crate) fn rewrite(
    path: &Path,
    text: &str,
    changes: &[(&str, Option<String>)],
) -> Result<std::path::PathBuf, String> {
    let backup = back_up(path, text)?;
    put(path, &edited(text, changes))
        .map_err(|err| format!("can't write {}: {err}; it's as it was", path.display()))?;
    Ok(backup)
}

/// The mode of a file only its owner reads.
const PRIVATE: u32 = 0o600;

/// Makes `text` the settings at `path`, private, as [`put_whole`] does.
fn put(path: &Path, text: &str) -> std::io::Result<()> {
    let next = path.with_extension("env.next");
    put_whole(&next, path, text.as_bytes(), PRIVATE)
}

/// Makes `bytes` the file at `path`, of `mode`, whole or not at all.
///
/// They're written to `next`, a new file on the same disk, and synced there
/// before it's moved into place: power lost at any moment leaves the old
/// file or the new one, never an empty or a cut-off one. An error leaves
/// `path` as it was, and nothing at `next`.
pub(crate) fn put_whole(next: &Path, path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let folder = |of: &Path| std::fs::File::open(of.parent().unwrap_or(of));
    let folders = [folder(next)?, folder(path)?];
    // The folder may be reached by a link, which the write wouldn't follow.
    let next = &std::fs::canonicalize(next.parent().unwrap_or(next))?
        .join(next.file_name().unwrap_or_default());
    let written = hatchling_sys::replace_file(next, bytes, None)
        .map_err(std::io::Error::other)
        .and_then(|()| std::fs::File::open(next))
        .and_then(|file| {
            file.set_permissions(std::fs::Permissions::from_mode(mode))?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(next, path));
    if written.is_err() {
        let _ = std::fs::remove_file(next);
    }
    written?;
    // It's in place already, so this is no failed write: only power lost in
    // the next seconds could still bring the old file back.
    for folder in folders {
        folder_synced(path, Ok(folder));
    }
    Ok(())
}

/// Syncs `folder`, which holds the file at `path`. That file is whole and
/// synced by then, so a folder that can't be is a warning, never a failed
/// write.
fn folder_synced(path: &Path, folder: std::io::Result<std::fs::File>) {
    if let Err(error) = folder.and_then(|folder| folder.sync_all()) {
        tracing::warn!(path = %path.display(), %error, "a folder couldn't be synced");
    }
}

/// Puts the settings at `path` back as `text`, what they were before a
/// change that came to nothing.
pub(crate) fn restore(path: &Path, text: &str) -> Result<(), String> {
    put(path, text)
        .map_err(|err| format!("{} couldn't be put back as it was ({err})", path.display()))
}

/// The most backups made in one second: past that, something's wrong.
const MAX_BACKUPS_A_SECOND: u32 = 100;

/// Keeps `text`, the file at `path` as it was, in a new file
/// beside it, named for the time (UTC) as the installer names its own,
/// and never one already there: a second switch in the same second gets
/// `-2`, and so on. Answers its path once it's synced. One that can't be
/// written whole isn't left there, where it would pass for a good one.
pub(crate) fn back_up(path: &Path, text: &str) -> Result<std::path::PathBuf, String> {
    let stamp: String = hatchling_scheduler::Timestamp::now()
        .to_string()
        .chars()
        .take(19)
        .filter_map(|character| match character {
            '-' | ':' => None,
            'T' => Some('-'),
            other => Some(other),
        })
        .collect();
    let failed = |err: std::io::Error| format!("can't back up {}: {err}", path.display());
    let kind = path.extension().unwrap_or_default().to_string_lossy();
    for attempt in 1..=MAX_BACKUPS_A_SECOND {
        let name = if attempt == 1 {
            format!("{kind}.before-{stamp}")
        } else {
            format!("{kind}.before-{stamp}-{attempt}")
        };
        let backup = path.with_extension(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(PRIVATE)
            .open(&backup)
        {
            Ok(file) => {
                return filled(&backup, file, |file| file.write_all(text.as_bytes()))
                    .map(|()| backup)
                    .map_err(failed);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(failed(err)),
        }
    }
    Err(format!(
        "can't back up {}: {MAX_BACKUPS_A_SECOND} backups this second already",
        path.display()
    ))
}

/// Fills `file`, just made at `path`, with `write`, and syncs it: all of
/// it, or no file at all. Its folder is synced as [`folder_synced`] does.
fn filled(
    path: &Path,
    mut file: std::fs::File,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    write(&mut file)
        .and_then(|()| file.sync_all())
        .inspect_err(|_| {
            let _ = std::fs::remove_file(path);
        })?;
    folder_synced(path, std::fs::File::open(path.parent().unwrap_or(path)));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A backup that can't be written whole, as on a full disk, isn't left
    /// for one: nothing is, and the error says so.
    #[test]
    fn a_backup_cut_off_isnt_left() {
        let dir = std::env::temp_dir().join(format!("hatchling-cut-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hatchling.env.before-now");
        let make = || std::fs::File::create_new(&path).unwrap();
        let full = filled(&path, make(), |file| {
            file.write_all(b"A=")?;
            Err(std::io::ErrorKind::StorageFull.into())
        });
        assert_eq!(full.unwrap_err().kind(), std::io::ErrorKind::StorageFull);
        assert!(!path.exists());
        filled(&path, make(), |file| file.write_all(b"A=1")).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "A=1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Words that name no switch are refused as a wrong use, before any
    /// setting is read.
    #[test]
    fn a_switch_to_nothing_is_a_wrong_use() {
        for words in [&[USE_HOSTED][..], &[USE_LOCAL, "--model"], &[]] {
            let args: Vec<String> = words.iter().map(|word| s(word)).collect();
            assert_eq!(
                switch_main("hatchling-broker", &args),
                ExitCode::from(EX_USAGE),
                "{words:?}"
            );
        }
    }

    /// A folder that can't be synced loses no file that was written whole,
    /// and is said in the log: here it's moved away before its turn, so it
    /// isn't found.
    #[test]
    fn a_folder_that_cant_be_synced_loses_nothing() {
        let dir = std::env::temp_dir().join(format!("hatchling-unsynced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (before, after) = (dir.join("before"), dir.join("after"));
        std::fs::create_dir_all(&before).unwrap();
        let path = before.join("hatchling.env.before-now");
        let file = std::fs::File::create_new(&path).unwrap();
        let logged = crate::test_log::captured(|| {
            filled(&path, file, |file| {
                file.write_all(b"A=1")?;
                std::fs::rename(&before, &after)
            })
            .unwrap();
        });
        assert!(logged.contains("a folder couldn't be synced"), "{logged}");
        assert!(logged.contains(path.to_str().unwrap()), "{logged}");
        let kept = after.join("hatchling.env.before-now");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "A=1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file is put in place whole, of its mode, over what a stopped write
    /// left, also in a folder reached by a link. One that can't be leaves
    /// the old file, and nothing beside it.
    #[test]
    fn a_file_is_put_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("hatchling-whole-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real").join("in")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("linked")).unwrap();
        let from = dir.join("linked");
        let (next, path) = (from.join("next"), from.join("in").join("file"));
        std::fs::write(&next, "left by a write that stopped").unwrap();
        for (text, mode) in [("one", 0o600), ("two", 0o644)] {
            put_whole(&next, &path, text.as_bytes(), mode).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            let is = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(is & 0o777, mode);
            assert!(!next.exists());
        }
        // A directory where it goes: the move fails.
        assert!(put_whole(&next, &from.join("in"), b"three", 0o600).is_err());
        assert!(!next.exists(), "what couldn't be moved is left");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each backup is a new file, named for the time, holding the
    /// settings as they were: one made in the same second never takes
    /// another's place.
    #[test]
    fn a_backup_never_takes_anothers_place() {
        let dir = std::env::temp_dir().join(format!("hatchling-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hatchling.env");
        let first = back_up(&path, "A=1\n").unwrap();
        let second = back_up(&path, "A=2\n").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "A=1\n");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "A=2\n");
        let name = first.file_name().unwrap().to_str().unwrap();
        let stamp = name.strip_prefix("hatchling.env.before-").unwrap();
        assert_eq!(stamp.len(), 15, "{name}");
        assert!(
            stamp.chars().enumerate().all(|(at, character)| if at == 8 {
                character == '-'
            } else {
                character.is_ascii_digit()
            }),
            "YYYYmmdd-HHMMSS: {name}"
        );
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&first).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn s(text: &str) -> String {
        String::from(text)
    }

    #[test]
    fn openrouter_is_its_free_million_token_model_with_thinking_off() {
        let openrouter = target(USE_HOSTED, &["openrouter"]).unwrap();
        assert_eq!(
            openrouter,
            Target {
                endpoint: s(OPENROUTER),
                destination: s("openrouter.ai:443"),
                api: None,
                model: s(OPENROUTER_MODEL),
                window: Some(1_000_000),
                thinking_off: true,
                local: false,
                restart: true,
                add: None,
            }
        );
        // Another of its models: its window and thinking are as said.
        let other = target(
            USE_HOSTED,
            &["openrouter", "--model", "google/gemma-4-31b-it:free"],
        )
        .unwrap();
        assert_eq!((other.window, other.thinking_off), (None, false));
        let said = target(
            USE_HOSTED,
            &[
                "openrouter",
                "--model",
                "m",
                "--window",
                "262144",
                "--thinking",
                "off",
                "--no-restart",
            ],
        )
        .unwrap();
        assert_eq!(
            (said.window, said.thinking_off, said.restart),
            (Some(262_144), true, false)
        );
    }

    #[test]
    fn a_hosted_endpoint_is_https_and_a_local_one_on_this_machine() {
        let hosted = target(
            USE_HOSTED,
            &["--endpoint", "https://api.example.com/v1", "--model", "m"],
        )
        .unwrap();
        assert_eq!(hosted.destination, "api.example.com:443");
        let port = target(
            USE_HOSTED,
            &[
                "--endpoint",
                "https://api.example.com:8443/v1",
                "--model",
                "m",
            ],
        )
        .unwrap();
        assert_eq!(port.destination, "api.example.com:8443");
        let local = target(USE_LOCAL, &["--model", "qwen3.5:9b"]).unwrap();
        assert_eq!(
            (
                local.endpoint.as_str(),
                local.destination.as_str(),
                local.local,
                local.window,
                local.thinking_off
            ),
            (OLLAMA, "localhost:11434", true, None, false)
        );
        for (command, args) in [
            (
                USE_HOSTED,
                &["--endpoint", "http://api.example.com/v1", "--model", "m"][..],
            ),
            (
                USE_HOSTED,
                &[
                    "--endpoint",
                    "https://user@api.example.com/v1",
                    "--model",
                    "m",
                ],
            ),
            (
                USE_HOSTED,
                &["--endpoint", "https://api.example.com:0/v1", "--model", "m"],
            ),
            (
                USE_HOSTED,
                &["--endpoint", "https://:443/v1", "--model", "m"],
            ),
            (
                USE_HOSTED,
                &[
                    "--endpoint",
                    "https://api.example.com/v1?x=1",
                    "--model",
                    "m",
                ],
            ),
            (
                USE_LOCAL,
                &["--endpoint", "http://192.168.1.5:11434/v1", "--model", "m"],
            ),
            (
                USE_LOCAL,
                &["--endpoint", "https://localhost:11434/v1", "--model", "m"],
            ),
            (
                USE_LOCAL,
                &["--endpoint", "http://localhost/v1", "--model", "m"],
            ),
        ] {
            assert!(target(command, args).is_err(), "{command} {args:?}");
        }
    }

    /// Every address a switch takes is one the agent takes, as it's written
    /// down (#1422): 127.0.0.1 is written as localhost, and said to be.
    #[test]
    fn every_address_taken_is_one_the_agent_takes() {
        let given = |command: &str, endpoint: &str| {
            target(command, &["--endpoint", endpoint, "--model", "m"])
        };
        for (address, written, destination) in [
            (
                "http://127.0.0.1:11434/v1",
                "http://localhost:11434/v1",
                "localhost:11434",
            ),
            (
                "http://127.0.0.1:8080",
                "http://localhost:8080",
                "localhost:8080",
            ),
            (
                "http://localhost:8080/v1",
                "http://localhost:8080/v1",
                "localhost:8080",
            ),
        ] {
            let local = given(USE_LOCAL, address).unwrap();
            assert_eq!(
                (local.endpoint.as_str(), local.destination.as_str()),
                (written, destination)
            );
            let agent = hatchling_model::Endpoint::parse(&local.endpoint).unwrap();
            assert!(agent.is_local(), "{address}");
            assert_eq!(agent.destination(), destination);
            let said = renamed(&["--model", "m", "--endpoint", address], &local);
            assert_eq!(said.is_some(), address != written, "{said:?}");
            if let Some(said) = said {
                assert_eq!(
                    said,
                    format!(
                        "{address} is written down as {written}: the same server, by the name Hatchling uses for this machine."
                    )
                );
            }
        }
        for address in [
            "http://127.0.0.1/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:70000/v1",
            "http://127.0.0.1.example.com:11434/v1",
            "http://127.0.0.11:11434/v1",
            "http://127.0.0.2:11434/v1",
            "http://user@127.0.0.1:11434/v1",
            "http://127.0.0.1:11434/v1?x=1",
            "https://127.0.0.1:11434/v1",
        ] {
            assert!(given(USE_LOCAL, address).is_err(), "{address}");
        }
        // Plain HTTP is never a hosted model's.
        assert!(given(USE_HOSTED, "http://127.0.0.1:11434/v1").is_err());
        for other in [
            "https://127.0.0.1:1/v1",
            "http://127.0.0.1.example.com:1/v1",
            "http://127.0.0.11:1/v1",
            "http://localhost:1/v1",
        ] {
            assert_eq!(as_localhost(other), None, "{other}");
        }
        assert_eq!(
            as_localhost("http://127.0.0.1").as_deref(),
            Some("http://localhost")
        );
        assert_eq!(
            as_localhost("http://127.0.0.1/v1").as_deref(),
            Some("http://localhost/v1")
        );
    }

    /// A service whose settings name its model's server as 127.0.0.1 is put
    /// right by a switch: the server is found, though it listens on that
    /// address alone, nothing keeps the name no run can use, and egress
    /// allows the server where it is.
    #[test]
    fn a_switch_puts_right_settings_no_run_could_use() {
        let (dir, path) = service("by-number");
        let (address, served) = crate::model_window::answering(vec![String::from(
            "HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"qwen3.5:9b\"}]}",
        )]);
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("localhost:11434", &address);
        put(
            &path,
            &(text + &format!("HATCHLING_API_GRANTS=channel-send:local,egress:{address}\n")),
        )
        .unwrap();
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Err(String::from("a local model needs no key")),
            spend_limit: &|_| Err(String::from("a local model sets no spend limit")),
            restart: &|| Ok(()),
        };
        let given = format!("http://{address}/v1");
        let args = ["--model", "qwen3.5:9b", "--endpoint", given.as_str()];
        let local = target(USE_LOCAL, &args).unwrap();
        switch_with(&local, &path, &steps, &mut Vec::new()).unwrap();
        served.join().unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("127.0.0.1"), "{written}");
        let port = address.rsplit_once(':').unwrap().1;
        let settings = crate::doctor::parse_settings(&written);
        let setting = |key: &str| settings.get(key).cloned().unwrap_or_default();
        assert_eq!(
            setting("HATCHLING_SCHEDULER_MODEL_ENDPOINT"),
            format!("http://localhost:{port}/v1")
        );
        assert_eq!(setting("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT"), "");
        assert_eq!(
            setting("HATCHLING_EGRESS_GRANTS"),
            format!("localhost:{port}")
        );
        assert_eq!(
            setting("HATCHLING_API_GRANTS"),
            format!("channel-send:local,egress:localhost:{port}")
        );
        let allowlist =
            hatchling_egress::Allowlist::parse(&setting("HATCHLING_EGRESS_ALLOWLIST")).unwrap();
        let reached = allowlist.local(&format!("localhost:{port}")).unwrap();
        assert!(
            reached
                .addrs()
                .iter()
                .any(|reached| reached.to_string() == address)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A hosted model instead of a server named as 127.0.0.1 keeps that
    /// server to switch back to, by its name, with its window and its
    /// grants, and says so (#1422).
    #[test]
    fn a_server_by_number_switched_from_is_kept_by_name() {
        let (dir, path) = service("kept-by-name");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("localhost:11434", "127.0.0.1:11434");
        let more = "HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW=65536\nHATCHLING_API_GRANTS=channel-send:local,egress:127.0.0.1:11434\n";
        put(&path, &(text + more)).unwrap();
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Ok(()),
            spend_limit: &|_| Err(String::from("a free model sets no spend limit")),
            restart: &|| Ok(()),
        };
        let hosted = target(USE_HOSTED, &["openrouter"]).unwrap();
        let mut said = Vec::new();
        switch_with(&hosted, &path, &steps, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains("qwen3.5:9b at http://localhost:11434/v1 stays set up"),
            "{said}"
        );
        assert!(
            said.contains("http://127.0.0.1:11434/v1 is now http://localhost:11434/v1"),
            "{said}"
        );
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("127.0.0.1"), "{written}");
        let settings = crate::doctor::parse_settings(&written);
        for (key, value) in [
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", OPENROUTER),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", OLLAMA),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "qwen3.5:9b"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW", "65536"),
            (
                "HATCHLING_EGRESS_ALLOWLIST",
                "local-keyless:localhost:11434,openrouter.ai:443",
            ),
            (
                "HATCHLING_EGRESS_GRANTS",
                "localhost:11434,openrouter.ai:443",
            ),
            (
                "HATCHLING_API_GRANTS",
                "channel-send:local,egress:localhost:11434,egress:openrouter.ai:443",
            ),
        ] {
            assert_eq!(settings.get(key).map(String::as_str), Some(value), "{key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The server in use is never the other one too, whichever name either
    /// had: switched to again, or put right by hand beside what was there.
    #[test]
    fn a_switch_never_makes_the_pair_one_server_twice() {
        let (name, number) = (OLLAMA, "http://127.0.0.1:11434/v1");
        let local = target(USE_LOCAL, &["--model", "qwen3.5:9b"]).unwrap();
        for (first, other) in [
            (number, None),
            (number, Some(name)),
            (name, Some(number)),
            (number, Some(number)),
            ("http://localhost:11434/v1/", Some(name)),
        ] {
            let mut pairs = vec![
                ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", first),
                ("HATCHLING_SCHEDULER_MODEL_NAME", "qwen3.5:9b"),
            ];
            if let Some(other) = other {
                pairs.push(("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", other));
                pairs.push(("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "qwen3.5:9b"));
            }
            let lines: Vec<String> = pairs
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect();
            let text = lines.join("\n");
            let written = edited(&text, &changes(&settings(&pairs), &local));
            let after = crate::doctor::parse_settings(&written);
            assert_eq!(
                after
                    .get("HATCHLING_SCHEDULER_MODEL_ENDPOINT")
                    .map(String::as_str),
                Some(name)
            );
            assert!(!written.contains("_OTHER_"), "{first} {other:?}: {written}");
        }
        // Used another way, it's one to switch to: it stays as it was set.
        let another_way = settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", name),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "qwen3.5:9b"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", name),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "qwen3.5:9b"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW", "16384"),
        ]);
        assert!(other_of(&changes(&another_way, &local)).is_empty());
        // Another model on it is one to switch back to, by its name.
        let other = settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", name),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "qwen3.5:9b"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", number),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "llama3.2"),
        ]);
        assert_eq!(
            other_of(&changes(&other, &local)),
            [(s("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT"), Some(s(name)))]
        );
    }

    #[test]
    fn what_isnt_asked_for_properly_is_refused() {
        for (command, args) in [
            (USE_HOSTED, &[][..]),
            (USE_HOSTED, &["--model", "m"]),
            (
                USE_HOSTED,
                &["openrouter", "--endpoint", "https://x.example/v1"],
            ),
            (USE_HOSTED, &["openrouter", "--model"]),
            (USE_HOSTED, &["openrouter", "--model", "two words"]),
            (USE_HOSTED, &["openrouter", "--window", "4096"]),
            (USE_HOSTED, &["openrouter", "--window", "many"]),
            (USE_HOSTED, &["openrouter", "--thinking", "maybe"]),
            (USE_HOSTED, &["openrouter", "--fast"]),
            (
                USE_HOSTED,
                &["anthropic", "--endpoint", "https://x.example/v1"],
            ),
            (USE_HOSTED, &["openai", "--window", "8191"]),
            (USE_HOSTED, &["gemini"]),
            (USE_LOCAL, &[]),
            ("use-other", &["openrouter"]),
        ] {
            assert!(target(command, args).is_err(), "{command} {args:?}");
        }
        // A hosted model with no preset or endpoint is asked which, not
        // sent to the local server's.
        for args in [&[][..], &["--model", "m"]] {
            assert_eq!(
                target(USE_HOSTED, args).unwrap_err(),
                "say which: openrouter, openai, anthropic, or --endpoint",
                "{args:?}"
            );
        }
    }

    fn settings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| (s(key), s(value)))
            .collect()
    }

    #[test]
    fn the_changes_make_the_eight_settings_agree_and_keep_the_old_server() {
        let local = settings(&[
            (
                "HATCHLING_EGRESS_ALLOWLIST",
                "local-keyless:localhost:11434",
            ),
            ("HATCHLING_EGRESS_GRANTS", "localhost:11434"),
            (
                "HATCHLING_API_GRANTS",
                "egress:localhost:11434,channel-send:local",
            ),
        ]);
        let hosted = changes(&local, &target(USE_HOSTED, &["openrouter"]).unwrap());
        assert_eq!(
            hosted,
            vec![
                ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", Some(s(OPENROUTER))),
                ("HATCHLING_SCHEDULER_MODEL_NAME", Some(s(OPENROUTER_MODEL))),
                ("HATCHLING_SCHEDULER_MODEL_REASONING", Some(s("disabled"))),
                ("HATCHLING_SCHEDULER_MODEL_API", None),
                (
                    "HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW",
                    Some(s("1000000"))
                ),
                (
                    "HATCHLING_EGRESS_ALLOWLIST",
                    Some(s("local-keyless:localhost:11434,openrouter.ai:443"))
                ),
                (
                    "HATCHLING_EGRESS_GRANTS",
                    Some(s("localhost:11434,openrouter.ai:443"))
                ),
                (
                    "HATCHLING_API_GRANTS",
                    Some(s(
                        "egress:localhost:11434,channel-send:local,egress:openrouter.ai:443"
                    ))
                ),
            ]
        );
        // Back: the local server's entries are there, so nothing is added;
        // thinking and the window go back to the server's.
        let switched = settings(&[
            (
                "HATCHLING_EGRESS_ALLOWLIST",
                "local-keyless:localhost:11434,openrouter.ai:443",
            ),
            (
                "HATCHLING_EGRESS_GRANTS",
                "localhost:11434,openrouter.ai:443",
            ),
        ]);
        let back = changes(
            &switched,
            &target(USE_LOCAL, &["--model", "qwen3.5:9b"]).unwrap(),
        );
        assert_eq!(
            back,
            vec![
                ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", Some(s(OLLAMA))),
                ("HATCHLING_SCHEDULER_MODEL_NAME", Some(s("qwen3.5:9b"))),
                ("HATCHLING_SCHEDULER_MODEL_REASONING", None),
                ("HATCHLING_SCHEDULER_MODEL_API", None),
                ("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW", None),
                (
                    "HATCHLING_EGRESS_ALLOWLIST",
                    Some(s("local-keyless:localhost:11434,openrouter.ai:443"))
                ),
                (
                    "HATCHLING_EGRESS_GRANTS",
                    Some(s("localhost:11434,openrouter.ai:443"))
                ),
            ],
            "no app grants set, none added"
        );
        // An entry for the server with another qualifier counts as it.
        let public = changes(
            &settings(&[("HATCHLING_EGRESS_ALLOWLIST", "public:openrouter.ai:443")]),
            &target(USE_HOSTED, &["openrouter"]).unwrap(),
        );
        assert!(public.contains(&(
            "HATCHLING_EGRESS_ALLOWLIST",
            Some(s("public:openrouter.ai:443"))
        )));
        assert!(public.contains(&("HATCHLING_EGRESS_GRANTS", Some(s("openrouter.ai:443")))));
    }

    /// The other server's five settings among `changes`, by key.
    fn other_of(changes: &[(&str, Option<String>)]) -> Vec<(String, Option<String>)> {
        changes
            .iter()
            .filter(|(key, _)| key.starts_with("HATCHLING_SCHEDULER_MODEL_OTHER_"))
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect()
    }

    #[test]
    fn the_server_switched_from_stays_set_up_as_the_other() {
        let local = settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", OLLAMA),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "qwen3.5:9b"),
            ("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW", "65536"),
        ]);
        let hosted = target(USE_HOSTED, &["openrouter"]).unwrap();
        assert_eq!(
            other_of(&changes(&local, &hosted)),
            vec![
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT"),
                    Some(s(OLLAMA))
                ),
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_NAME"),
                    Some(s("qwen3.5:9b"))
                ),
                (s("HATCHLING_SCHEDULER_MODEL_OTHER_REASONING"), None),
                (s("HATCHLING_SCHEDULER_MODEL_OTHER_API"), None),
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW"),
                    Some(s("65536"))
                ),
            ]
        );
        // And back: the hosted one is the other now, thinking and all.
        let on_hosted = settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", OPENROUTER),
            ("HATCHLING_SCHEDULER_MODEL_NAME", OPENROUTER_MODEL),
            ("HATCHLING_SCHEDULER_MODEL_REASONING", "disabled"),
            ("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW", "1000000"),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT", OLLAMA),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_NAME", "qwen3.5:9b"),
        ]);
        let back = target(USE_LOCAL, &["--model", "qwen3.5:9b"]).unwrap();
        assert_eq!(
            other_of(&changes(&on_hosted, &back)),
            vec![
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT"),
                    Some(s(OPENROUTER))
                ),
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_NAME"),
                    Some(s(OPENROUTER_MODEL))
                ),
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_REASONING"),
                    Some(s("disabled"))
                ),
                (s("HATCHLING_SCHEDULER_MODEL_OTHER_API"), None),
                (
                    s("HATCHLING_SCHEDULER_MODEL_OTHER_CONTEXT_WINDOW"),
                    Some(s("1000000"))
                ),
            ]
        );
        // Another model on the same server isn't another server: the
        // other stays as it was.
        assert!(other_of(&changes(&on_hosted, &hosted)).is_empty());
        // Nor is there one to keep with no model set, or a name that
        // isn't one.
        assert!(other_of(&changes(&settings(&[]), &hosted)).is_empty());
        let unnamed = settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", OLLAMA),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "not a name"),
        ]);
        assert!(other_of(&changes(&unnamed, &hosted)).is_empty());
    }

    /// A server that speaks Messages keeps its API (WO-066): kept as the
    /// other when a preset switches from it, and carried over when a switch
    /// goes to it, as the current server or the other.
    #[test]
    fn a_messages_servers_api_goes_with_it() {
        let back = target(USE_LOCAL, &["--model", "qwen3.5:9b"]).unwrap();
        // A preset switch away from it clears the API, and keeps it as the
        // other server's.
        let on_messages = settings(&[
            (
                "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
                "https://api.anthropic.com/v1",
            ),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "claude-opus-5-5"),
            ("HATCHLING_SCHEDULER_MODEL_API", "messages"),
        ]);
        let from_messages = changes(&on_messages, &back);
        assert!(
            from_messages.contains(&("HATCHLING_SCHEDULER_MODEL_API", None))
                && from_messages
                    .contains(&("HATCHLING_SCHEDULER_MODEL_OTHER_API", Some(s("messages")))),
            "{from_messages:?}"
        );
        // Another model on the Messages server keeps its API, and so does
        // a switch back to it as the other.
        let anthropic = |model: &str| {
            target(
                USE_HOSTED,
                &[
                    "--endpoint",
                    "https://api.anthropic.com/v1",
                    "--model",
                    model,
                ],
            )
            .unwrap()
        };
        assert!(
            changes(&on_messages, &anthropic("claude-opus-5-5"))
                .contains(&("HATCHLING_SCHEDULER_MODEL_API", Some(s("messages"))))
        );
        let messages_other = settings(&[
            ("HATCHLING_SCHEDULER_MODEL_ENDPOINT", OLLAMA),
            ("HATCHLING_SCHEDULER_MODEL_NAME", "qwen3.5:9b"),
            (
                "HATCHLING_SCHEDULER_MODEL_OTHER_ENDPOINT",
                "https://api.anthropic.com/v1",
            ),
            ("HATCHLING_SCHEDULER_MODEL_OTHER_API", "messages"),
        ]);
        assert!(
            changes(&messages_other, &anthropic("claude-sonnet-5-5"))
                .contains(&("HATCHLING_SCHEDULER_MODEL_API", Some(s("messages"))))
        );
    }

    #[test]
    fn the_file_keeps_every_other_line_and_takes_each_change_once() {
        let text = "# Hatchling\nHATCHLING_SCHEDULER_MODEL_NAME=qwen3.5:9b\n\n; old\nHATCHLING_OTHER=kept\nHATCHLING_SCHEDULER_MODEL_NAME=again\nHATCHLING_SCHEDULER_MODEL_REASONING=disabled\n# HATCHLING_SCHEDULER_MODEL_NAME=commented\n";
        let changed = edited(
            text,
            &[
                ("HATCHLING_SCHEDULER_MODEL_NAME", Some(s("gemma4:12b"))),
                ("HATCHLING_SCHEDULER_MODEL_REASONING", None),
                ("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW", Some(s("32768"))),
            ],
        );
        assert_eq!(
            changed,
            "# Hatchling\nHATCHLING_SCHEDULER_MODEL_NAME=gemma4:12b\n\n; old\nHATCHLING_OTHER=kept\n# HATCHLING_SCHEDULER_MODEL_NAME=commented\nHATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW=32768\n"
        );
        assert_eq!(edited("A=1", &[]), "A=1\n", "a last line gets its newline");
        assert_eq!(edited("", &[("A", None)]), "");
    }

    #[test]
    fn an_allowlist_entry_is_its_host_and_port() {
        for (entry, bare) in [
            ("openrouter.ai:443", "openrouter.ai:443"),
            ("public:openrouter.ai:443", "openrouter.ai:443"),
            ("local:localhost:11434", "localhost:11434"),
            ("local-keyless:localhost:11434", "localhost:11434"),
            ("internal:db.lan:5432", "db.lan:5432"),
        ] {
            assert_eq!(allowed(entry), bare);
        }
        assert_eq!(with_item(None, "a:1", |item| item == "a:1"), "a:1");
        assert_eq!(
            with_item(Some(&s(" a:1 , ,b:2")), "a:1", |item| item == "a:1"),
            "a:1,b:2"
        );
    }

    /// A settings file in a fresh directory, as the service's would be,
    /// but this user's, with a scheduler root whose owner directory holds
    /// a model chosen in the app.
    fn service(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;
        let dir =
            std::env::temp_dir().join(format!("hatchling-switch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("schedules.owner")).unwrap();
        std::fs::write(
            dir.join("schedules.owner")
                .join(crate::model_choice::MODEL_FILE),
            "{\"name\":\"gemma4:12b\"}",
        )
        .unwrap();
        std::fs::write(
            dir.join("schedules.owner")
                .join(crate::model_choice::SERVER_FILE),
            "{\"endpoint\":\"https://openrouter.ai/api/v1\"}",
        )
        .unwrap();
        let path = dir.join("hatchling.env");
        std::fs::write(
            &path,
            format!(
                "# Hatchling\nHATCHLING_SCHEDULER_DIR={}\nHATCHLING_SCHEDULER_MODEL_ENDPOINT=http://localhost:11434/v1\nHATCHLING_SCHEDULER_MODEL_NAME=qwen3.5:9b\nHATCHLING_EGRESS_ALLOWLIST=local-keyless:localhost:11434\nHATCHLING_EGRESS_GRANTS=localhost:11434\n",
                dir.join("schedules").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        (dir, path)
    }

    /// The backups beside `path`.
    fn backups(path: &Path) -> usize {
        std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter(|entry| {
                entry.as_ref().is_ok_and(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("hatchling.env.before-")
                })
            })
            .count()
    }

    #[test]
    fn a_switch_asks_for_the_key_writes_the_settings_and_restarts() {
        let (dir, path) = service("hosted");
        let asked = std::cell::RefCell::new(Vec::new());
        let restarted = std::cell::Cell::new(0_u32);
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|destination| {
                asked.borrow_mut().push(destination.to_owned());
                Ok(())
            },
            spend_limit: &|_| Err(String::from("a free model sets no spend limit")),
            restart: &|| {
                restarted.set(restarted.get().saturating_add(1));
                Ok(())
            },
        };
        let mut said = Vec::new();
        let openrouter = target(USE_HOSTED, &["openrouter"]).unwrap();
        switch_with(&openrouter, &path, &steps, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert_eq!(*asked.borrow(), ["openrouter.ai:443"]);
        assert_eq!(restarted.get(), 1);
        let settings = crate::doctor::parse_settings(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(
            settings
                .get("HATCHLING_SCHEDULER_MODEL_NAME")
                .map(String::as_str),
            Some(OPENROUTER_MODEL)
        );
        assert_eq!(
            settings.get("HATCHLING_EGRESS_GRANTS").map(String::as_str),
            Some("localhost:11434,openrouter.ai:443")
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .starts_with("# Hatchling\n")
        );
        assert_eq!(backups(&path), 1);
        for file in [
            crate::model_choice::MODEL_FILE,
            crate::model_choice::SERVER_FILE,
        ] {
            assert!(!dir.join("schedules.owner").join(file).exists(), "{file}");
        }
        assert_eq!(
            settings
                .get("HATCHLING_SCHEDULER_MODEL_OTHER_NAME")
                .map(String::as_str),
            Some("qwen3.5:9b")
        );
        assert!(said.starts_with("The key for openrouter.ai:443:\nHatchling uses nvidia/nemotron-3-ultra-550b-a55b:free at https://openrouter.ai/api/v1, with a 1000000-token window, thinking off."), "{said}");
        assert!(said.contains("it's forgotten"), "{said}");
        assert!(
            said.contains(
                "qwen3.5:9b at http://localhost:11434/v1 stays set up: switch back to it in the app"
            ),
            "{said}"
        );
        assert!(
            said.contains("The server switched to in the app was one of the old pair"),
            "{said}"
        );
        assert!(
            said.ends_with("Restarted the broker. Send a message in the app to check it.\n"),
            "{said}"
        );
        // Not restarted when asked not to, and said so.
        let mut said = Vec::new();
        let unrestarted = target(USE_HOSTED, &["openrouter", "--no-restart"]).unwrap();
        switch_with(&unrestarted, &path, &steps, &mut said).unwrap();
        assert_eq!(restarted.get(), 1);
        assert!(
            String::from_utf8(said)
                .unwrap()
                .ends_with("`sudo systemctl restart hatchling`.\n")
        );
        assert_eq!(backups(&path), 2, "each switch keeps its own backup");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_not_given_or_a_model_not_there_changes_nothing() {
        let (dir, path) = service("refused");
        let before = std::fs::read_to_string(&path).unwrap();
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| {
                Err(String::from(
                    "the key wasn't stored, so nothing was changed",
                ))
            },
            spend_limit: &|_| Err(String::from("a free model sets no spend limit")),
            restart: &|| Err(String::from("restarted")),
        };
        let openrouter = target(USE_HOSTED, &["openrouter"]).unwrap();
        let refused = switch_with(&openrouter, &path, &steps, &mut Vec::new()).unwrap_err();
        assert!(refused.contains("nothing was changed"), "{refused}");
        // A local server without the model, or with none answering.
        let (address, served) = crate::model_window::answering(vec![String::from(
            "HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"qwen3.5:9b\"}]}",
        )]);
        let mut missing = target(USE_LOCAL, &["--model", "gemma4:12b"]).unwrap();
        missing.endpoint = format!("http://{address}/v1");
        let refused = switch_with(&missing, &path, &steps, &mut Vec::new()).unwrap_err();
        served.join().unwrap();
        assert!(refused.contains("ollama pull gemma4:12b"), "{refused}");
        let refusing = crate::test_port::RefusingPort::new();
        missing.endpoint = format!("http://{}/v1", refusing.addr());
        let refused = switch_with(&missing, &path, &steps, &mut Vec::new()).unwrap_err();
        assert!(refused.starts_with("nothing at "), "{refused}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(backups(&path), 0);
        assert!(
            dir.join("schedules.owner")
                .join(crate::model_choice::MODEL_FILE)
                .exists()
        );
        // A file someone else owns isn't read; a restart that fails says so.
        let other = Steps {
            owner: hatchling_sys::euid().wrapping_add(1),
            ..steps
        };
        assert!(switch_with(&openrouter, &path, &other, &mut Vec::new()).is_err());
        let ok_key = Steps {
            ask_key: &|_| Ok(()),
            ..steps
        };
        assert_eq!(
            switch_with(&openrouter, &path, &ok_key, &mut Vec::new()).unwrap_err(),
            "restarted"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only a file of the owners' is forgotten: a link at the name stays,
    /// with what it points at, as does a directory or a stranger's file,
    /// and none is said to have gone.
    #[test]
    fn only_the_owners_file_is_forgotten() {
        let dir = std::env::temp_dir().join(format!("hatchling-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let me = [hatchling_sys::euid()];
        let stranger = [me[0].wrapping_add(1)];
        let file = dir.join("model");
        assert!(!forget(&dir, "model", &me), "nothing there");
        std::fs::write(&file, b"m").unwrap();
        assert!(!forget(&dir, "model", &stranger));
        assert!(file.exists(), "a stranger's");
        assert!(forget(&dir, "model", &me));
        assert!(!file.exists());
        let target = dir.join("target");
        std::fs::write(&target, b"untouched").unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        assert!(!forget(&dir, "model", &me));
        assert!(std::fs::symlink_metadata(&file).is_ok(), "the link went");
        assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(!forget(&dir, "model", &me));
        assert!(file.is_dir());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_local_model_on_its_server_is_switched_to() {
        let (dir, path) = service("local");
        let (address, served) = crate::model_window::answering(vec![String::from(
            "HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"qwen3.5:9b\"},{\"id\":\"llama3.2:latest\"}]}",
        )]);
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Err(String::from("a local model needs no key")),
            spend_limit: &|_| Err(String::from("a local model sets no spend limit")),
            restart: &|| Ok(()),
        };
        let mut local = target(USE_LOCAL, &["--model", "llama3.2"]).unwrap();
        local.endpoint = format!("http://{address}/v1");
        switch_with(&local, &path, &steps, &mut Vec::new()).unwrap();
        served.join().unwrap();
        let settings = crate::doctor::parse_settings(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(
            settings
                .get("HATCHLING_SCHEDULER_MODEL_NAME")
                .map(String::as_str),
            Some("llama3.2")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `use-hosted` and `use-local` forget the model chosen on the old
    /// server, and leave what says which server a choice is for: the broker,
    /// not restarted yet, may keep one more, and the new server doesn't take
    /// it for one of its own (#1441).
    #[test]
    fn what_a_choice_is_for_outlives_a_switch_by_command() {
        use crate::model_choice::{MODEL_FILE, MODEL_FOR_FILE};
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Ok(()),
            spend_limit: &|_| Err(String::from("neither sets a spend limit")),
            restart: &|| Ok(()),
        };
        let (address, served) = crate::model_window::answering(vec![String::from(
            "HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"llama3.2:latest\"}]}",
        )]);
        let hosted = target(USE_HOSTED, &["openrouter"]).unwrap();
        let mut here = target(USE_LOCAL, &["--model", "llama3.2"]).unwrap();
        here.endpoint = format!("http://{address}/v1");
        for (name, target) in [("for-hosted", hosted), ("for-local", here)] {
            let (dir, path) = service(name);
            let owner = dir.join("schedules.owner");
            let old = r#"{"endpoint":"http://localhost:11434/v1","names":["gemma4:12b"]}"#;
            std::fs::write(owner.join(MODEL_FOR_FILE), old).unwrap();
            switch_with(&target, &path, &steps, &mut Vec::new()).unwrap();
            assert!(!owner.join(MODEL_FILE).exists(), "{name}");
            assert!(
                std::fs::read_to_string(owner.join(MODEL_FOR_FILE)).is_ok_and(|kept| kept == old),
                "{name}: what a choice is for went with it"
            );
            // The broker that still runs keeps one right now.
            std::fs::write(owner.join(MODEL_FILE), r#"{"name":"gemma4:12b"}"#).unwrap();
            let after = crate::config::SchedulerConfig {
                root: dir.join("schedules"),
                model_endpoint: Some(target.endpoint.clone()),
                model_name: Some(target.model.clone()),
                ..crate::config::SchedulerConfig::disabled()
            };
            assert!(
                crate::model_choice::server(&after).name.as_ref() == Some(&target.model),
                "{name}: the new server took the old one's choice"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
        served.join().unwrap();
    }

    /// A model Ollama runs on its own servers isn't switched to as a local
    /// one: it's refused by its name, and nothing is changed.
    #[test]
    fn a_model_that_runs_elsewhere_is_not_switched_to_as_local() {
        let (dir, path) = service("elsewhere");
        let before = std::fs::read_to_string(&path).unwrap();
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Err(String::from("no key is asked for")),
            spend_limit: &|_| Err(String::from("no limit is set")),
            restart: &|| Err(String::from("nothing is restarted")),
        };
        let cloud = target(USE_LOCAL, &["--model", "gpt-oss:120b-cloud"]).unwrap();
        let why = switch_with(&cloud, &path, &steps, &mut Vec::new()).unwrap_err();
        assert!(
            why.starts_with("gpt-oss:120b-cloud doesn't run on this machine"),
            "{why}"
        );
        // Called something else here: by what the server says of it.
        let list = "HTTP/1.0 200 OK\r\n\r\n{\"data\":[{\"id\":\"mine:latest\"}]}";
        let tags = "HTTP/1.0 200 OK\r\n\r\n{\"models\":[{\"name\":\"mine:latest\",\"remote_host\":\"h\"}]}";
        let (address, served) =
            crate::model_window::answering([list, tags, tags].map(String::from).to_vec());
        let mut alias = target(USE_LOCAL, &["--model", "mine"]).unwrap();
        alias.endpoint = format!("http://{address}/v1");
        let why = switch_with(&alias, &path, &steps, &mut Vec::new()).unwrap_err();
        served.join().unwrap();
        assert!(why.starts_with("mine doesn't run on this machine"), "{why}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `OpenAI`'s and Anthropic's own APIs: each its endpoint, API, the
    /// model its maker says to start with and that model's window, thinking
    /// as the provider has it. Another model is theirs to say the window of.
    #[test]
    fn openai_and_anthropic_are_their_own_apis_and_starting_models() {
        assert_eq!(
            target(USE_HOSTED, &["openai"]).unwrap(),
            Target {
                endpoint: s("https://api.openai.com/v1"),
                destination: s("api.openai.com:443"),
                api: Some("responses"),
                model: s("gpt-6.2-astra"),
                window: Some(272_000),
                thinking_off: false,
                local: false,
                restart: true,
                add: None,
            }
        );
        assert_eq!(
            target(USE_HOSTED, &["anthropic"]).unwrap(),
            Target {
                endpoint: s("https://api.anthropic.com/v1"),
                destination: s("api.anthropic.com:443"),
                api: Some("messages"),
                model: s("claude-opus-5-5"),
                window: Some(1_000_000),
                thinking_off: false,
                local: false,
                restart: true,
                add: None,
            }
        );
        let other = target(USE_HOSTED, &["openai", "--model", "gpt-6.2-sol"]).unwrap();
        assert_eq!(
            (other.api, other.window, other.thinking_off),
            (Some("responses"), None, false)
        );
        let said = target(
            USE_HOSTED,
            &["anthropic", "--window", "200000", "--thinking", "off"],
        )
        .unwrap();
        assert_eq!((said.window, said.thinking_off), (Some(200_000), true));
        // An endpoint named by hand is no preset's.
        let by_hand = target(
            USE_HOSTED,
            &["--endpoint", "https://api.openai.com/v1", "--model", "m"],
        )
        .unwrap();
        assert_eq!((by_hand.api, by_hand.window), (None, None));
        assert_eq!(
            target(
                USE_HOSTED,
                &["openai", "--endpoint", "https://x.example/v1"]
            )
            .unwrap_err(),
            "openai names its endpoint already"
        );
    }

    /// A preset's API is written, whatever the settings had; with none,
    /// the API is the one a server set up speaks.
    #[test]
    fn a_presets_api_is_the_one_written() {
        let had = settings(&[
            (
                "HATCHLING_SCHEDULER_MODEL_ENDPOINT",
                "https://api.anthropic.com/v1",
            ),
            ("HATCHLING_SCHEDULER_MODEL_API", "chat-completions"),
        ]);
        let api = |target: &Target| {
            changes(&had, target)
                .into_iter()
                .find(|(key, _)| *key == "HATCHLING_SCHEDULER_MODEL_API")
                .and_then(|(_, value)| value)
        };
        let anthropic = target(USE_HOSTED, &["anthropic"]).unwrap();
        assert_eq!(api(&anthropic).as_deref(), Some("messages"));
        assert_eq!(
            api(&target(USE_HOSTED, &["openai"]).unwrap()).as_deref(),
            Some("responses")
        );
        let by_hand = Target {
            api: None,
            ..anthropic
        };
        assert_eq!(api(&by_hand).as_deref(), Some("chat-completions"));
    }

    /// A paid model's calls are charged for by its provider: a hosted
    /// server the broker prices, but not a free `OpenRouter` model.
    #[test]
    fn a_paid_model_is_one_its_provider_charges_for() {
        let hosted = |args: &[&str]| paid(&target(USE_HOSTED, args).unwrap());
        assert_eq!(hosted(&["openai"]), Some(Provider::OpenAi));
        assert_eq!(hosted(&["anthropic"]), Some(Provider::Anthropic));
        assert_eq!(
            hosted(&["--endpoint", "https://api.openai.com/v1", "--model", "m"]),
            Some(Provider::OpenAi)
        );
        assert_eq!(hosted(&["openrouter"]), None);
        assert_eq!(
            hosted(&["openrouter", "--model", "anthropic/claude-opus-5.5"]),
            Some(Provider::OpenRouter)
        );
        assert_eq!(
            hosted(&["--endpoint", "https://api.example.com/v1", "--model", "m"]),
            None
        );
        let mut local = target(USE_LOCAL, &["--model", "m"]).unwrap();
        assert_eq!(paid(&local), None);
        // A local server is never paid, whatever its address.
        local.destination = s("api.openai.com:443");
        assert_eq!(paid(&local), None);
    }

    /// What one chat run could cost: its most read at the model's dearest
    /// for reading, at its long price when its window passes where that
    /// starts or isn't known, and what it writes; a model with no listed
    /// price at its provider's dearest, said so; `OpenRouter`'s as stated.
    #[test]
    fn what_one_run_could_cost_is_said_at_the_models_price() {
        let at = |args: &[&str]| {
            let target = target(USE_HOSTED, args).unwrap();
            run_cost(&target, paid(&target).unwrap())
        };
        // Its budget and one window more: 3,000,000 at $8.00 a million.
        assert_eq!(
            at(&["anthropic"]),
            "One chat run stops once its calls have sent 2,000,000 tokens, one read from the cache counted as 5% of one, so its calls count as at most 3,000,000, its last at its 1,000,000-token window. At claude-opus-5-5's standard prices of 2026-12-04, that's at most $24.00 ($8.00 a million, its dearest for sending), and $20.00 a million it writes."
        );
        // 2,272,000 at $10.00 a million.
        assert_eq!(
            at(&["openai"]),
            "One chat run stops once its calls have sent 2,000,000 tokens, one read from the cache counted as 5% of one, so its calls count as at most 2,272,000, its last at its 272,000-token window. At gpt-6.2-astra's standard prices of 2026-12-04, that's at most $22.72 ($10.00 a million, its dearest for sending), and $40.00 a million it writes."
        );
        assert!(
            at(&["openai", "--window", "272001"]).contains("at most $45.45 ($20.00 a million"),
            "past 272K, the long price"
        );
        // A regional host is 1.1x.
        assert!(
            at(&[
                "--endpoint",
                "https://eu.api.openai.com/v1",
                "--model",
                "gpt-6.2-astra",
                "--window",
                "272000"
            ])
            .contains("at most $25.00 ($11.00 a million, its dearest for sending), and $44.00"),
        );
        assert_eq!(
            at(&["openai", "--model", "gpt-6.2-sol"]),
            "One chat run stops once its calls have sent 2,000,000 tokens, one read from the cache counted as 5% of one, so its calls count as up to 2,000,000, and one more. At gpt-6.2-sol's standard prices of 2026-12-04, that's at most $10.00 and that last call ($5.00 a million, its dearest for sending), and $15.00 a million it writes."
        );
        assert_eq!(
            at(&["anthropic", "--model", "claude-next", "--window", "200000"]),
            "One chat run stops once its calls have sent 2,000,000 tokens, so its calls send at most 2,200,000, its last at its 200,000-token window. claude-next isn't among Hatchling's prices of 2026-12-04, so it's counted at its provider's dearest: that's at most $44.00 ($20.00 a million, its dearest for sending), and $50.00 a million it writes."
        );
        assert!(
            at(&["openrouter", "--model", "anthropic/claude-opus-5.5"]).ends_with(
                "the limit counts that: anthropic/claude-opus-5.5's price is on its page."
            ),
        );
        // What a cached token counts is said for it too, and of no model
        // whose price for one isn't known (#1583).
        let routed = |model: &str| {
            at(&["openrouter", "--model", model])
                .starts_with("One chat run stops once its calls have sent 2,000,000 tokens, one read from the cache counted as 10% of one. ")
        };
        assert!(routed("anthropic/claude-haiku-5.5"));
        assert!(!routed("z-ai/glm-5"));
        assert!(
            at(&["openai", "--model", "gpt-5.5-pro", "--window", "200000"])
                .contains("2,000,000 tokens, so its calls send at most 2,200,000, "),
            "its cached input is priced as input"
        );
    }

    /// The usage directory a test's service counts in, and its limits.
    fn usage_of(dir: &Path) -> std::path::PathBuf {
        dir.join("schedules.usage")
    }

    /// With no spend limit set, one of $100 a month is, beside the token
    /// limits; one set, a day's or a month's, stays. Limits that can't be
    /// read stay as they are.
    #[test]
    fn the_default_spend_limit_is_set_only_where_none_is() {
        use hatchling_core::ui::UsageLimits;
        let dir = std::env::temp_dir().join(format!("hatchling-spend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let usage = usage_of(&dir);
        assert_eq!(default_spend_limit(&usage), Defaulted::Set);
        assert_eq!(
            crate::usage::read_limits(&usage).unwrap(),
            UsageLimits {
                monthly_spend_micro_usd: Some(DEFAULT_SPEND_MICRO_USD),
                ..UsageLimits::default()
            }
        );
        assert_eq!(DEFAULT_SPEND_MICRO_USD, 100_000_000);
        let tokens = UsageLimits {
            daily_tokens: Some(9_000),
            monthly_tokens: Some(90_000),
            ..UsageLimits::default()
        };
        crate::usage::set_limits(&usage, &tokens).unwrap();
        assert_eq!(default_spend_limit(&usage), Defaulted::Set);
        assert_eq!(
            crate::usage::read_limits(&usage).unwrap(),
            UsageLimits {
                monthly_spend_micro_usd: Some(DEFAULT_SPEND_MICRO_USD),
                ..tokens
            }
        );
        for set in [
            UsageLimits {
                daily_spend_micro_usd: Some(0),
                ..tokens
            },
            UsageLimits {
                monthly_spend_micro_usd: Some(5_000_000),
                ..tokens
            },
        ] {
            crate::usage::set_limits(&usage, &set).unwrap();
            assert_eq!(default_spend_limit(&usage), Defaulted::Kept);
            assert_eq!(crate::usage::read_limits(&usage).unwrap(), set);
        }
        let file = usage.join(crate::usage::LIMITS_FILE);
        std::fs::write(&file, b"{").unwrap();
        assert_eq!(default_spend_limit(&usage), Defaulted::Unreadable);
        assert_eq!(std::fs::read(&file).unwrap(), b"{");
        // A directory it can't write in, as when the disk is read-only.
        if hatchling_sys::euid() != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::remove_file(&file).unwrap();
            std::fs::set_permissions(&usage, std::fs::Permissions::from_mode(0o500)).unwrap();
            assert_eq!(default_spend_limit(&usage), Defaulted::NotWritten);
            std::fs::set_permissions(&usage, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(!file.exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a child answers is what it did, each told apart.
    #[test]
    fn what_was_done_is_answered_and_read_back() {
        for done in Defaulted::ALL {
            assert_eq!(Defaulted::of(done.code()), Some(done));
        }
        assert_eq!(
            Defaulted::ALL.map(Defaulted::code),
            [0, 1, 2, 3],
            "each its own answer"
        );
        assert_eq!(Defaulted::of(4), None);
        assert!(u8::try_from(Defaulted::ALL.len()).unwrap() <= hatchling_sys::AS_USER_MOST);
    }

    /// A switch to a paid model sets the spend limit in the service's usage
    /// directory, after the key and before the settings, and says what one
    /// run could cost and who sees what's sent; the next keeps it.
    #[test]
    fn a_paid_switch_sets_the_spend_limit_and_says_what_a_run_could_cost() {
        let (dir, path) = service("paid");
        let usage = usage_of(&dir);
        let order = std::cell::RefCell::new(Vec::new());
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|destination| {
                order.borrow_mut().push(format!("key {destination}"));
                Ok(())
            },
            spend_limit: &|at| {
                order.borrow_mut().push(format!("limit {}", at.display()));
                Ok(default_spend_limit(at))
            },
            restart: &|| Ok(()),
        };
        let mut said = Vec::new();
        let anthropic = target(USE_HOSTED, &["anthropic"]).unwrap();
        switch_with(&anthropic, &path, &steps, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert_eq!(
            *order.borrow(),
            [
                s("key api.anthropic.com:443"),
                format!("limit {}", usage.display())
            ]
        );
        assert_eq!(
            crate::usage::read_limits(&usage)
                .unwrap()
                .monthly_spend_micro_usd,
            Some(DEFAULT_SPEND_MICRO_USD)
        );
        assert!(
            said.starts_with(
                "The key for api.anthropic.com:443:\nA spend limit of $100.00 a month is set, as none was: change it under Settings, Usage, or with `hatchling-broker limits`.\nOne chat run stops once its calls have sent 2,000,000 tokens, one read from the cache counted as 5% of one, so its calls count as at most 3,000,000, its last at its 1,000,000-token window. At claude-opus-5-5's standard prices of 2026-12-04, that's at most $24.00 "
            ),
            "{said}"
        );
        assert!(
            said.contains("\nAnthropic sees what Hatchling sends the model, and keeps it as its API's terms say"),
            "{said}"
        );
        let settings = crate::doctor::parse_settings(&std::fs::read_to_string(&path).unwrap());
        let setting = |key: &str| settings.get(key).map(String::as_str);
        assert_eq!(
            (
                setting("HATCHLING_SCHEDULER_MODEL_ENDPOINT"),
                setting("HATCHLING_SCHEDULER_MODEL_API"),
                setting("HATCHLING_SCHEDULER_MODEL_NAME"),
                setting("HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW"),
                setting("HATCHLING_SCHEDULER_MODEL_REASONING"),
                setting("HATCHLING_EGRESS_GRANTS"),
            ),
            (
                Some("https://api.anthropic.com/v1"),
                Some("messages"),
                Some("claude-opus-5-5"),
                Some("1000000"),
                None,
                Some("localhost:11434,api.anthropic.com:443"),
            )
        );
        // The next paid switch keeps the limit the owner has.
        crate::usage::set_limits(
            &usage,
            &hatchling_core::ui::UsageLimits {
                monthly_spend_micro_usd: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        let mut said = Vec::new();
        let openai = target(USE_HOSTED, &["openai", "--no-restart"]).unwrap();
        switch_with(&openai, &path, &steps, &mut said).unwrap();
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains("\nYour spend limit stays as you set it.\nOne chat run stops once its calls have sent 2,000,000 tokens"),
            "{said}"
        );
        assert!(
            said.contains("\nOpenAI sees what Hatchling sends"),
            "{said}"
        );
        assert_eq!(
            crate::usage::read_limits(&usage)
                .unwrap()
                .monthly_spend_micro_usd,
            Some(0)
        );
        let settings = crate::doctor::parse_settings(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(
            settings
                .get("HATCHLING_SCHEDULER_MODEL_API")
                .map(String::as_str),
            Some("responses")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A paid switch with no spend limit that could hold it changes
    /// nothing: no scheduler's store to count beside, limits that can't
    /// be read or written, or a step that fails. A key not given stops it
    /// before the limit.
    #[test]
    fn a_paid_switch_no_limit_could_hold_changes_nothing() {
        let (dir, path) = service("unheld");
        let anthropic = target(USE_HOSTED, &["anthropic"]).unwrap();
        let (asked, limited) = (std::cell::Cell::new(0_u32), std::cell::Cell::new(0_u32));
        let refused_with = |answer: Result<Defaulted, String>, path: &Path| {
            let steps = Steps {
                owner: hatchling_sys::euid(),
                ask_key: &|_| {
                    asked.set(asked.get().saturating_add(1));
                    Ok(())
                },
                spend_limit: &|_| {
                    limited.set(limited.get().saturating_add(1));
                    answer.clone()
                },
                restart: &|| Ok(()),
            };
            switch_with(&anthropic, path, &steps, &mut Vec::new()).unwrap_err()
        };
        let before = std::fs::read_to_string(&path).unwrap();
        for (answer, says) in [
            (Ok(Defaulted::Unreadable), "can't be read"),
            (Ok(Defaulted::NotWritten), "no spend limit could be written"),
            (Err(s("no broker user")), "no broker user"),
        ] {
            let refused = refused_with(answer, &path);
            assert!(refused.contains(says), "{refused}");
            assert!(
                refused.ends_with("; the settings weren't changed"),
                "{refused}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        }
        assert_eq!((asked.get(), limited.get()), (3, 3));
        // No scheduler's store, or one not absolute: refused before the
        // key is asked for, and no limit is tried.
        let unscheduled = dir.join("unscheduled.env");
        for root in [None, Some("HATCHLING_SCHEDULER_DIR=schedules\n")] {
            std::fs::write(
                &unscheduled,
                before
                    .split_inclusive('\n')
                    .map(|line| {
                        if line.starts_with("HATCHLING_SCHEDULER_DIR=") {
                            root.unwrap_or_default()
                        } else {
                            line
                        }
                    })
                    .collect::<String>(),
            )
            .unwrap();
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&unscheduled, std::fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
            let refused = refused_with(Ok(Defaulted::Set), &unscheduled);
            assert!(
                refused.contains(
                    "which the settings don't name as an absolute path (HATCHLING_SCHEDULER_DIR)"
                ),
                "{root:?}: {refused}"
            );
            assert!(refused.ends_with(": nothing was changed"), "{refused}");
        }
        assert_eq!((asked.get(), limited.get()), (3, 3));
        // The key comes first: not given, no limit is set.
        let steps = Steps {
            owner: hatchling_sys::euid(),
            ask_key: &|_| Err(s("the key wasn't stored, so nothing was changed")),
            spend_limit: &|_| {
                limited.set(limited.get().saturating_add(1));
                Ok(Defaulted::Set)
            },
            restart: &|| Ok(()),
        };
        assert!(switch_with(&anthropic, &path, &steps, &mut Vec::new()).is_err());
        assert_eq!(limited.get(), 3);
        assert_eq!(backups(&path), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_key_and_the_restart_are_the_programs_answers() {
        let yes = Path::new("/bin/true");
        let no = Path::new("/bin/false");
        assert_eq!(ask_key(yes, "openrouter.ai:443"), Ok(()));
        assert!(
            ask_key(no, "openrouter.ai:443")
                .unwrap_err()
                .contains("nothing was changed")
        );
        assert!(
            ask_key(Path::new("/nonexistent/hatchling"), "x:1")
                .unwrap_err()
                .starts_with("can't ask")
        );
        assert_eq!(restart(yes), Ok(()));
        assert!(
            restart(no)
                .unwrap_err()
                .starts_with("the broker didn't restart")
        );
        assert!(
            restart(Path::new("/nonexistent/systemctl"))
                .unwrap_err()
                .starts_with("can't restart")
        );
    }

    #[test]
    fn without_root_nothing_is_read() {
        if hatchling_sys::euid() == 0 {
            return;
        }
        let openrouter = target(USE_HOSTED, &["openrouter"]).unwrap();
        let refused = switch(&openrouter, Path::new("/nonexistent/hatchling.env")).unwrap_err();
        assert!(refused.ends_with("run it with sudo"), "{refused}");
    }
}
