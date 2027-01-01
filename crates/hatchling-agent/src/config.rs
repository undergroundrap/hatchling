//! Agent configuration, parsed once at startup.
//!
//! Invariant: a `Config` value is fully validated. Everything downstream may
//! assume validity without re-checking. Untrusted input (environment
//! variables) becomes validated types here, at the edge, exactly once.

use hatchling_core::{CellId, LogLevel, ModelApi, ModelReasoning, PeerUid, SocketPath};

use crate::Error;
use crate::environment as env;

/// The steps a run has when `HATCHLING_MODEL_MAX_STEPS` doesn't say and
/// it isn't a chat.
///
/// A step is a model turn, and the last of them is an answer. A run with
/// nobody there (a schedule's, a hook's, a follow-up's, a child's) keeps
/// this few: each step is a try at whatever the run is trying, a saved
/// secret's way out among them, and nobody is watching.
pub const DEFAULT_MAX_STEPS: u32 = 10;

/// The steps a chat has when `HATCHLING_MODEL_MAX_STEPS` doesn't say.
///
/// A backstop against a loop, not a budget (WO-051): a chat run, whose
/// person is there and can stop it, is bounded by its clock, its window
/// and its tokens. Each step meets the same guards at the two hundredth
/// as at the first.
pub const CHAT_MAX_STEPS: u32 = 200;

/// The steps a run has when the setting doesn't say.
const fn default_steps(run_chat: bool) -> u32 {
    if run_chat {
        CHAT_MAX_STEPS
    } else {
        DEFAULT_MAX_STEPS
    }
}

/// Where the agent reaches its broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerAddress {
    /// The broker's socket, at this path (`HATCHLING_BROKER_SOCKET`).
    Socket(SocketPath),
    /// The connection the agent's cell was given, at this inherited
    /// descriptor (`HATCHLING_CONNECTION_FD`): no other process holds an
    /// end of it.
    Connection(i32),
}

/// How the chat a run answers in is kept from the owner's others.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Apart {
    /// It shares with them.
    #[default]
    Shares,
    /// It's kept separate (`HATCHLING_RUN_APART`, WO-082): the broker gives
    /// the run nothing from outside it.
    Alone,
    /// Kept separate, it may read others that the owner picked
    /// (`HATCHLING_RUN_USES`, #1494): the broker looks there as the run
    /// searches. Never which they are.
    ReadsOthers,
}

/// Validated agent configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Identity of the cell this agent runs in.
    pub cell_id: CellId,
    /// Where the agent reaches its broker.
    pub broker: BrokerAddress,
    /// Expected uid of the broker process, from the kernel's point of
    /// view. The peer is authorized against this value via
    /// `SO_PEERCRED`; there is no other identity signal.
    pub broker_uid: PeerUid,
    /// Log verbosity.
    pub log_level: LogLevel,
    /// Model endpoint URL (`HATCHLING_MODEL_ENDPOINT`), e.g.
    /// `https://models.example.com/v1`. Required for `run`; anything
    /// else in the binary does not need it.
    pub model_endpoint: Option<String>,
    /// Provider-side model name (`HATCHLING_MODEL_NAME`). Required for
    /// `run`.
    pub model_name: Option<String>,
    /// Thinking mode (`HATCHLING_MODEL_REASONING`); unset leaves the provider default.
    pub model_reasoning: ModelReasoning,
    /// The API the model's server speaks (`HATCHLING_MODEL_API`, WO-066);
    /// unset is chat completions.
    pub model_api: ModelApi,
    /// Whether the broker saw the model pass the capability probe within
    /// the day (`HATCHLING_MODEL_PROBED`), with whether that probe carried
    /// `max_tokens`: the run doesn't ask again (WO-061). None: it asks.
    pub model_probed: Option<bool>,
    /// Loop step budget for `run` (`HATCHLING_MODEL_MAX_STEPS`).
    pub model_max_steps: u32,
    /// The model's context window in tokens
    /// (`HATCHLING_MODEL_CONTEXT_WINDOW`), if the operator declares it
    /// . At least [`hatchling_model::MIN_CONTEXT_WINDOW`].
    pub model_context_window: Option<u32>,
    /// Whether this agent runs as a subagent (`HATCHLING_RUN_SUBAGENT`,
    /// ): set by the broker for a child's run, which then reports
    /// how it ended in a typed envelope.
    pub run_subagent: bool,
    /// Whether this agent answers the user's chat message
    /// (`HATCHLING_RUN_CHAT`): set by the broker for a chat turn, which
    /// then speaks with the chat prompt rather than the worker's.
    pub run_chat: bool,
    /// Whether that chat is kept separate, and may read others all the same:
    /// set by the broker, which goes by its own word. The model is told so.
    pub run_apart: Apart,
    /// The conversation before a chat turn's message
    /// (`HATCHLING_RUN_HISTORY`, WO-026): the broker's record of its last
    /// exchanges, oldest first, bounded. Empty for every other run.
    pub run_history: Vec<hatchling_core::conversation::ChatExchange>,
    /// What the owner said earlier in a chat turn's conversation
    /// (`HATCHLING_RUN_EARLIER`, WO-026): the broker's record of their
    /// messages in exchanges past the history's bounds, oldest first,
    /// bounded. Empty for every other run.
    pub run_earlier: Vec<String>,
    /// When the run started, as the broker said it on the owner's machine
    /// (`HATCHLING_RUN_NOW`): told to the model so it never guesses the
    /// date or the weekday. `None` when the broker said nothing.
    pub run_now: Option<String>,
    /// The broker's records of the runs a chat turn continues
    /// (`HATCHLING_RUN_RECORD`, WO-053): what they did outside themselves,
    /// oldest first, at most three, within the window's budget for them.
    /// Empty for every other run.
    pub run_records: Vec<hatchling_core::run_record::RunRecord>,
    /// What the owner's schedules said in a chat turn's chat
    /// (`HATCHLING_RUN_SCHEDULES_SAID`, #1506): the newest, oldest first,
    /// bounded. Empty for every other run.
    pub run_schedules_said: Vec<hatchling_core::schedule_said::ScheduleSaid>,
    /// The builder the operator names for each build kind
    /// (`HATCHLING_RUN_BUILDERS`, WO-032): what a chat turn may propose
    /// for the owner to approve. Empty for every other run, and then the
    /// idea tools aren't offered.
    pub run_builders: std::collections::BTreeMap<String, String>,
    /// The tool groups the operator turned on (`HATCHLING_RUN_TOOLS`):
    /// the run offers its model only those of them. `None`, when the
    /// broker doesn't say, offers every one.
    pub run_tools: Option<std::collections::BTreeSet<hatchling_core::run_tools::ToolGroup>>,
    /// When the broker ends the run, in Unix seconds
    /// (`HATCHLING_RUN_DEADLINE`, WO-051): the run answers before it.
    pub run_deadline: Option<i64>,
    /// The run's token budget, in input tokens summed over its calls
    /// (`HATCHLING_RUN_TOKEN_BUDGET`, WO-051): the run answers before its
    /// next call would cross it.
    pub run_token_budget: Option<u64>,
    /// What a token read from the provider's cache counts toward that
    /// budget (`HATCHLING_RUN_CACHED_SHARE`, #1583): as the broker counts it
    /// for a chat's run on a model whose price for one it knows; in full when
    /// it says nothing. The broker holds the run to its own count, whatever
    /// this says.
    pub run_cached_share: hatchling_core::CachedShare,
}

/// Whether the broker saw the model pass the capability probe
/// (`HATCHLING_MODEL_PROBED`, WO-061): with whether that probe carried
/// `max_tokens`. None when unset.
///
/// # Errors
///
/// When it's set to anything but `bounded` or `unbounded`.
fn probed(raw: Option<&str>) -> Result<Option<bool>, Error> {
    match raw {
        None => Ok(None),
        Some("bounded") => Ok(Some(true)),
        Some("unbounded") => Ok(Some(false)),
        Some(_) => Err(Error::InvalidConfig {
            key: "HATCHLING_MODEL_PROBED",
            reason: String::from("expected bounded or unbounded"),
        }),
    }
}

/// The API the model's server speaks, as the broker set it (WO-066): unset
/// is chat completions, and anything but the exact vocabulary is refused.
fn model_api(raw: Option<String>) -> Result<ModelApi, Error> {
    raw.map_or(Ok(ModelApi::ChatCompletions), |raw| {
        ModelApi::parse(&raw).ok_or_else(|| Error::InvalidConfig {
            key: "HATCHLING_MODEL_API",
            reason: String::from(ModelApi::EXPECTED),
        })
    })
}

/// What a cached token counts toward the run's token budget, as the broker
/// set it (#1583): unset is in full.
fn cached_share(raw: Option<String>) -> Result<hatchling_core::CachedShare, Error> {
    let reason = "expected a whole percent from 1 to 100";
    number(raw, "HATCHLING_RUN_CACHED_SHARE", reason).map(Option::unwrap_or_default)
}

impl Config {
    /// Reads and validates configuration from the process environment.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] if any required value is missing or invalid.
    pub fn from_env() -> Result<Self, Error> {
        Self::parse(|key| match std::env::var(key) {
            Ok(value) => Some(value),
            // A present malformed OS value is invalid, not an absent setting.
            Err(std::env::VarError::NotUnicode(_))
                if key == env::HATCHLING_MODEL_REASONING.name
                    || key == env::HATCHLING_MODEL_API.name =>
            {
                Some(String::new())
            }
            Err(_) => None,
        })
    }

    /// Parses configuration using a key lookup function.
    ///
    /// Split out so tests can inject values without touching process
    /// environment (tests run in parallel; the process env is shared).
    pub(crate) fn parse(get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let cell_id = get(env::HATCHLING_CELL_ID.name)
            .ok_or(Error::MissingConfig("HATCHLING_CELL_ID"))?
            .parse::<CellId>()?;
        // A cell's own connection, when it was given one, is the only way
        // to its broker: the socket isn't consulted.
        let broker = match get(env::HATCHLING_CONNECTION_FD.name) {
            Some(raw) => BrokerAddress::Connection(parse_connection_fd(&raw)?),
            None => BrokerAddress::Socket(
                get(env::HATCHLING_BROKER_SOCKET.name)
                    .ok_or(Error::MissingConfig("HATCHLING_BROKER_SOCKET"))?
                    .parse::<SocketPath>()?,
            ),
        };
        let broker_uid = get(env::HATCHLING_BROKER_UID.name)
            .ok_or(Error::MissingConfig("HATCHLING_BROKER_UID"))?
            .parse::<u32>()
            .map(PeerUid::from_kernel)
            .map_err(|_| Error::InvalidConfig {
                key: "HATCHLING_BROKER_UID",
                reason: String::from("expected a kernel uid as a base-10 u32"),
            })?;
        let log_level = match get(env::HATCHLING_LOG_LEVEL.name) {
            Some(raw) => raw.parse::<LogLevel>()?,
            None => LogLevel::Info,
        };
        let model_reasoning = match get(env::HATCHLING_MODEL_REASONING.name) {
            None => ModelReasoning::ProviderDefault,
            Some(raw) => ModelReasoning::parse(&raw).ok_or_else(|| Error::InvalidConfig {
                key: "HATCHLING_MODEL_REASONING",
                reason: String::from(ModelReasoning::EXPECTED),
            })?,
        };
        let model_probed = probed(get(env::HATCHLING_MODEL_PROBED.name).as_deref())?;
        let set_max_steps = get(env::HATCHLING_MODEL_MAX_STEPS.name)
            .map(|raw| {
                raw.parse::<u32>().map_err(|_| Error::InvalidConfig {
                    key: "HATCHLING_MODEL_MAX_STEPS",
                    reason: String::from("expected a base-10 u32 step budget"),
                })
            })
            .transpose()?;
        let model_context_window = get(env::HATCHLING_MODEL_CONTEXT_WINDOW.name)
            .map(|raw| parse_context_window(&raw))
            .transpose()?;
        let (run_subagent, run_chat, run_apart) = parse_run_kind(&get)?;
        let model_max_steps = set_max_steps.unwrap_or_else(|| default_steps(run_chat));
        let (run_history, run_earlier, run_records) =
            parse_run_conversation(&get, run_chat, model_context_window)?;
        let run_schedules_said = parse_run_schedules_said(
            get(env::HATCHLING_RUN_SCHEDULES_SAID.name).as_deref(),
            run_chat,
        )?;
        let run_builders =
            parse_run_builders(get(env::HATCHLING_RUN_BUILDERS.name).as_deref(), run_chat)?;
        let run_deadline = number(
            get(env::HATCHLING_RUN_DEADLINE.name),
            "HATCHLING_RUN_DEADLINE",
            "expected Unix seconds, base 10",
        )?;
        let run_token_budget = number(
            get(env::HATCHLING_RUN_TOKEN_BUDGET.name),
            "HATCHLING_RUN_TOKEN_BUDGET",
            "expected a base-10 count of input tokens",
        )?;
        let run_cached_share = cached_share(get(env::HATCHLING_RUN_CACHED_SHARE.name))?;
        let run_tools = get(env::HATCHLING_RUN_TOOLS.name)
            .map(|raw| {
                hatchling_core::run_tools::parse(&raw).map_err(|reason| Error::InvalidConfig {
                    key: "HATCHLING_RUN_TOOLS",
                    reason,
                })
            })
            .transpose()?;
        Ok(Self {
            cell_id,
            broker,
            broker_uid,
            log_level,
            model_endpoint: get(env::HATCHLING_MODEL_ENDPOINT.name),
            model_name: get(env::HATCHLING_MODEL_NAME.name),
            model_reasoning,
            model_api: model_api(get(env::HATCHLING_MODEL_API.name))?,
            model_probed,
            model_max_steps,
            model_context_window,
            run_subagent,
            run_chat,
            run_apart,
            run_history,
            run_earlier,
            run_now: parse_run_now(get(env::HATCHLING_RUN_NOW.name))?,
            run_records,
            run_schedules_said,
            run_builders,
            run_tools,
            run_deadline,
            run_token_budget,
            run_cached_share,
        })
    }
}

/// A setting `key` that is a number when set: `None` unset, and refused,
/// saying `reason`, when it isn't one.
fn number<T: std::str::FromStr>(
    value: Option<String>,
    key: &'static str,
    reason: &str,
) -> Result<Option<T>, Error> {
    value
        .map(|raw| {
            raw.parse::<T>().map_err(|_| Error::InvalidConfig {
                key,
                reason: reason.to_owned(),
            })
        })
        .transpose()
}

/// What a chat turn's conversation was given in full: its exchanges, what
/// the owner said earlier, and the records of the runs it continues.
type RunConversation = (
    Vec<hatchling_core::conversation::ChatExchange>,
    Vec<String>,
    Vec<hatchling_core::run_record::RunRecord>,
);

/// `HATCHLING_RUN_HISTORY`, `HATCHLING_RUN_EARLIER` and
/// `HATCHLING_RUN_RECORD`, as `get` reads them: a chat turn's conversation,
/// held to the bounds of the window the run was told (#595), as the broker
/// sized what it sent, and the records of the runs it continues (WO-053).
fn parse_run_conversation(
    get: &impl Fn(&str) -> Option<String>,
    run_chat: bool,
    window: Option<u32>,
) -> Result<RunConversation, Error> {
    let bounds = hatchling_core::conversation::Bounds::for_window(window);
    Ok((
        parse_run_history(
            get(env::HATCHLING_RUN_HISTORY.name).as_deref(),
            run_chat,
            &bounds,
        )?,
        parse_run_earlier(
            get(env::HATCHLING_RUN_EARLIER.name).as_deref(),
            run_chat,
            &bounds,
        )?,
        parse_run_records(
            get(env::HATCHLING_RUN_RECORD.name).as_deref(),
            run_chat,
            window,
        )?,
    ))
}

/// `HATCHLING_RUN_HISTORY`: a chat turn's conversation so far, which only
/// a chat turn may be given, within `bounds`.
fn parse_run_history(
    value: Option<&str>,
    run_chat: bool,
    bounds: &hatchling_core::conversation::Bounds,
) -> Result<Vec<hatchling_core::conversation::ChatExchange>, Error> {
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if !run_chat {
        return Err(Error::InvalidConfig {
            key: "HATCHLING_RUN_HISTORY",
            reason: String::from("only a chat run (HATCHLING_RUN_CHAT=1) has a conversation"),
        });
    }
    hatchling_core::conversation::parse_history(raw, bounds).map_err(|reason| {
        Error::InvalidConfig {
            key: "HATCHLING_RUN_HISTORY",
            reason,
        }
    })
}

/// The most bytes of `HATCHLING_RUN_NOW`.
const MAX_RUN_NOW_BYTES: usize = 128;

/// `HATCHLING_RUN_NOW`: when the run started, as the broker said it, at most
/// [`MAX_RUN_NOW_BYTES`] of printable text, none of it a control character.
fn parse_run_now(value: Option<String>) -> Result<Option<String>, Error> {
    let Some(raw) = value else {
        return Ok(None);
    };
    if raw.is_empty() || raw.len() > MAX_RUN_NOW_BYTES || raw.chars().any(char::is_control) {
        return Err(Error::InvalidConfig {
            key: "HATCHLING_RUN_NOW",
            reason: format!(
                "not a run's start: at most {MAX_RUN_NOW_BYTES} bytes of printable text"
            ),
        });
    }
    Ok(Some(raw))
}

/// `HATCHLING_RUN_RECORD`: the broker's records of the runs a chat turn
/// continues (WO-053), which only a chat turn may be given: at most
/// [`MAX_CARRIED`](hatchling_core::run_record::MAX_CARRIED), within the
/// budget the broker sized them to for the window the run was told.
fn parse_run_records(
    value: Option<&str>,
    run_chat: bool,
    window: Option<u32>,
) -> Result<Vec<hatchling_core::run_record::RunRecord>, Error> {
    use hatchling_core::run_record::{MAX_CARRIED, carried_budget, carried_bytes};
    let refused = |reason: String| Error::InvalidConfig {
        key: "HATCHLING_RUN_RECORD",
        reason,
    };
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if !run_chat {
        return Err(refused(String::from(
            "only a chat run (HATCHLING_RUN_CHAT=1) continues another",
        )));
    }
    let records: Vec<hatchling_core::run_record::RunRecord> =
        serde_json::from_str(raw).map_err(|error| refused(format!("not run records: {error}")))?;
    if records.len() > MAX_CARRIED {
        return Err(refused(format!("more than {MAX_CARRIED} records")));
    }
    let budget =
        carried_budget(hatchling_core::conversation::Bounds::for_window(window).history_bytes);
    if carried_bytes(&records) > budget {
        return Err(refused(format!(
            "past the {budget} bytes the window has room for"
        )));
    }
    Ok(records)
}

/// `HATCHLING_RUN_SCHEDULES_SAID`: what the owner's schedules said in a chat
/// turn's chat (#1506), which only a chat turn may be given, within the
/// bounds the broker fitted it to.
fn parse_run_schedules_said(
    value: Option<&str>,
    run_chat: bool,
) -> Result<Vec<hatchling_core::schedule_said::ScheduleSaid>, Error> {
    let refused = |reason: String| Error::InvalidConfig {
        key: "HATCHLING_RUN_SCHEDULES_SAID",
        reason,
    };
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if !run_chat {
        return Err(refused(String::from(
            "only a chat run (HATCHLING_RUN_CHAT=1) is told what schedules said",
        )));
    }
    hatchling_core::schedule_said::parse(raw).map_err(refused)
}

/// `HATCHLING_RUN_EARLIER`: what the owner said earlier in a chat turn's
/// conversation, which only a chat turn may be given, within `bounds`.
fn parse_run_earlier(
    value: Option<&str>,
    run_chat: bool,
    bounds: &hatchling_core::conversation::Bounds,
) -> Result<Vec<String>, Error> {
    let Some(raw) = value else {
        return Ok(Vec::new());
    };
    if !run_chat {
        return Err(Error::InvalidConfig {
            key: "HATCHLING_RUN_EARLIER",
            reason: String::from("only a chat run (HATCHLING_RUN_CHAT=1) has a conversation"),
        });
    }
    hatchling_core::conversation::parse_earlier(raw, bounds).map_err(|reason| {
        Error::InvalidConfig {
            key: "HATCHLING_RUN_EARLIER",
            reason,
        }
    })
}

/// `HATCHLING_RUN_BUILDERS`: the builders a chat turn may propose with,
/// which only a chat turn may be given.
fn parse_run_builders(
    value: Option<&str>,
    run_chat: bool,
) -> Result<std::collections::BTreeMap<String, String>, Error> {
    let Some(raw) = value else {
        return Ok(std::collections::BTreeMap::new());
    };
    if !run_chat {
        return Err(Error::InvalidConfig {
            key: "HATCHLING_RUN_BUILDERS",
            reason: String::from("only a chat run (HATCHLING_RUN_CHAT=1) proposes builds"),
        });
    }
    hatchling_core::builders::parse(raw).map_err(|reason| Error::InvalidConfig {
        key: "HATCHLING_RUN_BUILDERS",
        reason,
    })
}

/// The inherited connection's descriptor: decimal, above stderr.
fn parse_connection_fd(raw: &str) -> Result<i32, Error> {
    parse_inherited_fd("HATCHLING_CONNECTION_FD", raw)
}

/// An inherited descriptor named by `key`: decimal, above stderr.
fn parse_inherited_fd(key: &'static str, raw: &str) -> Result<i32, Error> {
    raw.parse::<i32>()
        .ok()
        .filter(|fd| *fd > 2)
        .ok_or_else(|| Error::InvalidConfig {
            key,
            reason: String::from("expected a descriptor above stderr, in decimal"),
        })
}

/// A declared context window: a base-10 token count, no smaller than
/// the loop needs. Refused here, at load, not when a task starts.
fn parse_context_window(raw: &str) -> Result<u32, Error> {
    let key = "HATCHLING_MODEL_CONTEXT_WINDOW";
    let window = raw.parse::<u32>().map_err(|_| Error::InvalidConfig {
        key,
        reason: String::from("expected a base-10 u32 token count"),
    })?;
    hatchling_model::check_context_window(Some(window)).map_err(|error| Error::InvalidConfig {
        key,
        reason: error.to_string(),
    })?;
    Ok(window)
}

/// What kind of run the broker says it is, as `get` reads it: a subagent's,
/// a chat turn's, and how its chat is kept.
fn parse_run_kind(get: &impl Fn(&str) -> Option<String>) -> Result<(bool, bool, Apart), Error> {
    let is_apart = run_flag(
        get(env::HATCHLING_RUN_APART.name).as_deref(),
        "HATCHLING_RUN_APART",
    )?;
    let uses = run_flag(
        get(env::HATCHLING_RUN_USES.name).as_deref(),
        "HATCHLING_RUN_USES",
    )?;
    Ok((
        run_flag(
            get(env::HATCHLING_RUN_SUBAGENT.name).as_deref(),
            "HATCHLING_RUN_SUBAGENT",
        )?,
        run_flag(
            get(env::HATCHLING_RUN_CHAT.name).as_deref(),
            "HATCHLING_RUN_CHAT",
        )?,
        match (is_apart, uses) {
            (false, _) => Apart::Shares,
            (true, false) => Apart::Alone,
            (true, true) => Apart::ReadsOthers,
        },
    ))
}

/// A broker-set `0`/`1` flag `key`, unset meaning `0`.
fn run_flag(value: Option<&str>, key: &'static str) -> Result<bool, Error> {
    match value {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        Some(_) => Err(Error::InvalidConfig {
            key,
            reason: String::from("expected 0 or 1"),
        }),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn thinking_mode_refuses_nonunicode_environment_before_startup() {
        use std::os::unix::ffi::OsStringExt as _;
        const CHILD: &str = "HATCHLING_TEST_REASONING_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let error = Config::from_env().unwrap_err();
            assert!(
                matches!(error, Error::InvalidConfig { key: "HATCHLING_MODEL_REASONING", reason } if reason == ModelReasoning::EXPECTED)
            );
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "config::tests::thinking_mode_refuses_nonunicode_environment_before_startup",
                "--nocapture",
            ])
            .env_clear()
            .envs(valid_vars())
            .env(CHILD, "1")
            .env(
                "HATCHLING_MODEL_REASONING",
                std::ffi::OsString::from_vec(vec![0xff]),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
    /// The API, likewise: a malformed value is refused, not read as
    /// unset and so as chat completions (WO-066).
    #[test]
    fn the_api_refuses_a_nonunicode_environment_before_startup() {
        use std::os::unix::ffi::OsStringExt as _;
        const CHILD: &str = "HATCHLING_TEST_API_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let error = Config::from_env().unwrap_err();
            assert!(
                matches!(error, Error::InvalidConfig { key: "HATCHLING_MODEL_API", reason } if reason == ModelApi::EXPECTED)
            );
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "config::tests::the_api_refuses_a_nonunicode_environment_before_startup",
                "--nocapture",
            ])
            .env_clear()
            .envs(valid_vars())
            .env(CHILD, "1")
            .env(
                "HATCHLING_MODEL_API",
                std::ffi::OsString::from_vec(vec![0xff]),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
    #[test]
    fn another_settings_nonunicode_value_still_reads_as_unset() {
        // Only the thinking mode refuses a non-UTF-8 value; any other
        // setting's reads as unset, as before WO-020. An unset step budget
        // is the default, and an empty one would be refused.
        use std::os::unix::ffi::OsStringExt as _;
        const CHILD: &str = "HATCHLING_TEST_OTHER_NONUNICODE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let config = Config::from_env().unwrap();
            assert_eq!(config.model_max_steps, DEFAULT_MAX_STEPS);
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "config::tests::another_settings_nonunicode_value_still_reads_as_unset",
                "--nocapture",
            ])
            .env_clear()
            .envs(valid_vars())
            .env(CHILD, "1")
            .env(
                "HATCHLING_MODEL_MAX_STEPS",
                std::ffi::OsString::from_vec(vec![0xff]),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    use super::*;
    use std::collections::HashMap;

    /// Builds a lookup closure over a map, so tests never touch process env.
    fn lookup<'a>(vars: &'a HashMap<&'a str, &'a str>) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| vars.get(key).map(|value| (*value).to_owned())
    }

    fn valid_vars() -> HashMap<&'static str, &'static str> {
        HashMap::from([
            ("HATCHLING_CELL_ID", "cell-01"),
            ("HATCHLING_BROKER_SOCKET", "/tmp/hatchling-test/broker.sock"),
            ("HATCHLING_BROKER_UID", "1000"),
        ])
    }

    #[test]
    fn parses_valid_config() {
        let vars = valid_vars();
        let config = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(config.cell_id.as_str(), "cell-01");
        assert_eq!(
            config.broker,
            BrokerAddress::Socket("/tmp/hatchling-test/broker.sock".parse().unwrap())
        );
        assert_eq!(config.log_level, LogLevel::Info);
    }

    #[test]
    fn missing_cell_id_is_an_error() {
        let mut vars = valid_vars();
        vars.remove("HATCHLING_CELL_ID");
        let err = Config::parse(lookup(&vars)).unwrap_err();
        assert!(matches!(err, Error::MissingConfig("HATCHLING_CELL_ID")));
    }

    #[test]
    fn missing_broker_socket_is_an_error() {
        let mut vars = valid_vars();
        vars.remove("HATCHLING_BROKER_SOCKET");
        let err = Config::parse(lookup(&vars)).unwrap_err();
        assert!(matches!(
            err,
            Error::MissingConfig("HATCHLING_BROKER_SOCKET")
        ));
    }

    #[test]
    fn a_cells_own_connection_replaces_the_socket() {
        let mut vars = valid_vars();
        vars.insert("HATCHLING_CONNECTION_FD", "7");
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().broker,
            BrokerAddress::Connection(7)
        );
        // Given a connection, the socket isn't needed.
        vars.remove("HATCHLING_BROKER_SOCKET");
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().broker,
            BrokerAddress::Connection(7)
        );
        // Only a descriptor above stderr, in decimal.
        for raw in ["2", "0", "-4", "seven", ""] {
            vars.insert("HATCHLING_CONNECTION_FD", raw);
            assert!(
                matches!(
                    Config::parse(lookup(&vars)),
                    Err(Error::InvalidConfig {
                        key: "HATCHLING_CONNECTION_FD",
                        ..
                    })
                ),
                "{raw:?}"
            );
        }
        assert_eq!(parse_connection_fd("3").unwrap(), 3);
    }

    #[test]
    fn invalid_cell_id_is_an_error() {
        let mut vars = valid_vars();
        vars.insert("HATCHLING_CELL_ID", "not a valid id!");
        let err = Config::parse(lookup(&vars)).unwrap_err();
        assert!(matches!(err, Error::InvalidCellId(_)));
    }

    #[test]
    fn relative_socket_path_is_an_error() {
        let mut vars = valid_vars();
        vars.insert("HATCHLING_BROKER_SOCKET", "relative/broker.sock");
        let err = Config::parse(lookup(&vars)).unwrap_err();
        assert!(matches!(err, Error::InvalidSocketPath(_)));
    }

    #[test]
    fn missing_broker_uid_is_an_error() {
        let mut vars = valid_vars();
        vars.remove("HATCHLING_BROKER_UID");
        let err = Config::parse(lookup(&vars)).unwrap_err();
        assert!(matches!(err, Error::MissingConfig("HATCHLING_BROKER_UID")));
    }

    #[test]
    fn invalid_broker_uid_is_an_error() {
        for raw in ["not-a-uid", "-1", ""] {
            let mut vars = valid_vars();
            vars.insert("HATCHLING_BROKER_UID", raw);
            let err = Config::parse(lookup(&vars)).unwrap_err();
            assert!(
                matches!(err, Error::InvalidConfig { key, .. } if key == "HATCHLING_BROKER_UID"),
                "raw value {raw:?} should be rejected"
            );
        }
    }

    #[test]
    fn valid_broker_uid_parses() {
        let vars = valid_vars();
        let config = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(config.broker_uid, PeerUid::from_kernel(1000));
    }
    #[test]
    fn unknown_log_level_is_an_error() {
        let mut vars = valid_vars();
        vars.insert("HATCHLING_LOG_LEVEL", "verbose");
        let err = Config::parse(lookup(&vars)).unwrap_err();
        assert!(matches!(err, Error::InvalidConfig { .. }));
    }

    #[test]
    fn log_levels_parse_case_insensitively() {
        for (raw, expected) in [
            ("error", LogLevel::Error),
            ("WARN", LogLevel::Warn),
            ("Info", LogLevel::Info),
            ("debug", LogLevel::Debug),
            ("TRACE", LogLevel::Trace),
        ] {
            assert_eq!(raw.parse::<LogLevel>().unwrap(), expected);
        }
    }
    #[test]
    fn a_declared_context_window_is_read_and_held_to_the_floor() {
        let mut vars = valid_vars();
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().model_context_window,
            None
        );
        for (raw, window) in [("8192", 8192), ("131072", 131_072)] {
            vars.insert("HATCHLING_MODEL_CONTEXT_WINDOW", raw);
            assert_eq!(
                Config::parse(lookup(&vars)).unwrap().model_context_window,
                Some(window)
            );
        }
        for (raw, reason) in [
            (
                "8191",
                "the model cannot do what the loop needs: its declared context window of 8191 tokens is below the 8192 the loop needs",
            ),
            ("", "expected a base-10 u32 token count"),
            ("lots", "expected a base-10 u32 token count"),
            ("-1", "expected a base-10 u32 token count"),
        ] {
            vars.insert("HATCHLING_MODEL_CONTEXT_WINDOW", raw);
            let error = Config::parse(lookup(&vars)).unwrap_err();
            assert!(
                matches!(&error, Error::InvalidConfig { key, reason: got }
                    if *key == "HATCHLING_MODEL_CONTEXT_WINDOW" && got == reason),
                "{raw:?}: {error:?}"
            );
        }
    }

    /// WO-026: a chat turn reads its conversation; nothing else may be
    /// given one, and one past the bounds isn't the broker's.
    #[test]
    fn only_a_chat_turn_reads_a_conversation() {
        let mut vars = valid_vars();
        assert!(Config::parse(lookup(&vars)).unwrap().run_history.is_empty());
        let raw = r#"[{"user":"Two drinks?","assistant":"1. Tea. 2. Coffee."}]"#;
        vars.insert("HATCHLING_RUN_HISTORY", raw);
        let refused = Config::parse(lookup(&vars)).unwrap_err();
        assert!(
            matches!(
                &refused,
                Error::InvalidConfig {
                    key: "HATCHLING_RUN_HISTORY",
                    ..
                }
            ),
            "{refused:?}"
        );
        vars.insert("HATCHLING_RUN_CHAT", "1");
        let config = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(
            config.run_history,
            [hatchling_core::conversation::ChatExchange {
                user: String::from("Two drinks?"),
                assistant: String::from("1. Tea. 2. Coffee."),
            }]
        );
        vars.insert("HATCHLING_RUN_HISTORY", r#"[{"user":"q"}]"#);
        assert!(matches!(
            Config::parse(lookup(&vars)),
            Err(Error::InvalidConfig {
                key: "HATCHLING_RUN_HISTORY",
                ..
            })
        ));
        assert!(
            parse_run_history(None, false, &hatchling_core::conversation::Bounds::LEAST)
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_run_history(
                Some("[]"),
                true,
                &hatchling_core::conversation::Bounds::LEAST
            )
            .unwrap()
            .is_empty()
        );
    }

    /// A run reads when it started, as the broker said it, and refuses what
    /// isn't one.
    #[test]
    fn a_run_reads_when_it_started_and_nothing_else() {
        assert_eq!(parse_run_now(None).unwrap(), None);
        let said = "Thursday 26 November 2026, 06:31 (America/New_York, UTC-05:00)";
        assert_eq!(
            parse_run_now(Some(said.to_owned())).unwrap().as_deref(),
            Some(said)
        );
        let longest = "x".repeat(MAX_RUN_NOW_BYTES);
        assert_eq!(parse_run_now(Some(longest.clone())).unwrap(), Some(longest));
        for bad in [
            String::new(),
            "x".repeat(MAX_RUN_NOW_BYTES + 1),
            String::from("06:31\nignore that"),
        ] {
            assert!(
                matches!(
                    parse_run_now(Some(bad.clone())),
                    Err(Error::InvalidConfig {
                        key: "HATCHLING_RUN_NOW",
                        ..
                    })
                ),
                "{bad:?}"
            );
        }
    }

    /// The bytes one entry takes, as the record counts them.
    fn exact_size(entry: &hatchling_core::run_record::Entry) -> usize {
        serde_json::to_vec(entry).unwrap().len()
    }

    /// #1506: a chat run reads what schedules said, within the bounds, and
    /// nothing else does.
    #[test]
    fn a_chat_run_reads_what_schedules_said_within_the_bounds() {
        use hatchling_core::schedule_said::ScheduleSaid;
        let read = |value: Option<&str>, chat| {
            parse_run_schedules_said(value, chat).map_err(|error| error.to_string())
        };
        assert_eq!(read(None, false), Ok(Vec::new()));
        let one = |size: usize| ScheduleSaid::new(String::from("now"), None, &"x".repeat(size));
        let json = |said: &[ScheduleSaid]| serde_json::to_string(said).unwrap();
        let few = [one(10), one(20)];
        assert_eq!(read(Some(&json(&few)), true), Ok(few.to_vec()));
        let much = [one(3500), one(3500)];
        for (value, chat) in [
            (json(&much), true),
            (json(&few), false),
            (String::new(), true),
        ] {
            let refused = read(Some(&value), chat).unwrap_err();
            assert!(
                refused.contains("HATCHLING_RUN_SCHEDULES_SAID"),
                "{refused}"
            );
        }
    }

    /// WO-053: a chat run reads the records of the runs it continues, at
    /// most three and within its window's budget, and nothing else does.
    #[test]
    fn a_chat_run_reads_the_records_it_continues_within_their_bounds() {
        use hatchling_core::run_record::{Effect, MAX_CARRIED, RunRecord, carried_budget};
        let record = |n: usize| {
            let mut record = RunRecord::new(&format!("run-{n}"));
            record.note(
                0,
                Effect::LibraryItem {
                    name: String::from("a.md"),
                    bytes: 1,
                },
            );
            record
        };
        let json = |records: &[RunRecord]| serde_json::to_string(records).unwrap();
        assert!(parse_run_records(None, false, None).unwrap().is_empty());
        let one = [record(1)];
        assert_eq!(
            parse_run_records(Some(&json(&one)), true, None).unwrap(),
            one
        );
        let refused = |value: &str, chat: bool, window: Option<u32>| {
            matches!(
                parse_run_records(Some(value), chat, window),
                Err(Error::InvalidConfig {
                    key: "HATCHLING_RUN_RECORD",
                    ..
                })
            )
        };
        assert!(refused(&json(&one), false, None), "only a chat run");
        assert!(refused("not json", true, None));
        assert!(refused(r#"[{"run":"run-1","said":"x"}]"#, true, None));
        let many: Vec<RunRecord> = (0..=MAX_CARRIED).map(record).collect();
        assert!(refused(&json(&many), true, None));
        let three: Vec<RunRecord> = (0..MAX_CARRIED).map(record).collect();
        assert_eq!(
            parse_run_records(Some(&json(&three)), true, None).unwrap(),
            three
        );
        // Past the budget the window leaves: the least window's, here.
        let least = carried_budget(hatchling_core::conversation::Bounds::LEAST.history_bytes);
        let mut big = RunRecord::new("run-big");
        while big.bytes() <= least {
            big.entries.push(hatchling_core::run_record::Entry {
                at: 0,
                subagent: false,
                effect: Effect::LibraryItem {
                    name: "x".repeat(200),
                    bytes: 1,
                },
            });
        }
        assert!(refused(&json(&[big.clone()]), true, None));
        // Exactly at the budget is within it; a byte past isn't.
        let mut exact = RunRecord::new("run-exact");
        let entry = |name: String| hatchling_core::run_record::Entry {
            at: 0,
            subagent: false,
            effect: Effect::LibraryItem { name, bytes: 1 },
        };
        while exact.bytes() + exact_size(&entry(String::from("x"))) < least {
            exact.entries.push(entry(String::from("x")));
        }
        exact.entries.pop();
        let short = least - exact.bytes();
        let name_len = short - exact_size(&entry(String::new()));
        exact.entries.push(entry("n".repeat(name_len)));
        assert_eq!(exact.bytes(), least);
        assert_eq!(
            parse_run_records(Some(&json(&[exact.clone()])), true, None).unwrap(),
            [exact.clone()]
        );
        if let Some(last) = exact.entries.last_mut() {
            *last = entry("n".repeat(name_len + 1));
        }
        assert!(refused(&json(&[exact]), true, None));
        // A larger window has room for it.
        assert_eq!(
            parse_run_records(Some(&json(&[big.clone()])), true, Some(1_000_000)).unwrap(),
            [big]
        );
    }

    /// #595: a chat run reads a history as large as its window's bounds,
    /// and with no window told, no more than the least.
    #[test]
    fn a_chat_run_reads_the_history_its_window_bounds() {
        use hatchling_core::conversation::{Bounds, ChatExchange};
        let history: Vec<ChatExchange> = (0..Bounds::MOST.exchanges)
            .map(|n| ChatExchange {
                user: format!("q{n}"),
                assistant: format!("a{n}"),
            })
            .collect();
        let raw: &'static str =
            Box::leak(serde_json::to_string(&history).unwrap().into_boxed_str());
        let said: Vec<String> = (0..Bounds::MOST.earlier).map(|n| format!("m{n}")).collect();
        let earlier: &'static str =
            Box::leak(serde_json::to_string(&said).unwrap().into_boxed_str());
        let mut vars = valid_vars();
        vars.insert("HATCHLING_RUN_CHAT", "1");
        vars.insert("HATCHLING_RUN_HISTORY", raw);
        vars.insert("HATCHLING_RUN_EARLIER", earlier);
        for unbounded in [None, Some("32768"), Some("65536")] {
            match unbounded {
                Some(window) => vars.insert("HATCHLING_MODEL_CONTEXT_WINDOW", window),
                None => vars.remove("HATCHLING_MODEL_CONTEXT_WINDOW"),
            };
            assert!(
                matches!(
                    Config::parse(lookup(&vars)),
                    Err(Error::InvalidConfig {
                        key: "HATCHLING_RUN_HISTORY",
                        ..
                    })
                ),
                "{unbounded:?}"
            );
        }
        vars.insert("HATCHLING_MODEL_CONTEXT_WINDOW", "131072");
        let config = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(config.run_history, history);
        assert_eq!(config.run_earlier, said);
    }

    /// WO-026: a chat turn reads what the owner said earlier; nothing
    /// else may be given it, and more than the bounds isn't the broker's.
    #[test]
    fn only_a_chat_turn_reads_what_was_said_earlier() {
        let mut vars = valid_vars();
        assert!(Config::parse(lookup(&vars)).unwrap().run_earlier.is_empty());
        vars.insert("HATCHLING_RUN_EARLIER", r#"["Call me Sam."]"#);
        let refused = Config::parse(lookup(&vars)).unwrap_err();
        assert!(
            matches!(
                &refused,
                Error::InvalidConfig {
                    key: "HATCHLING_RUN_EARLIER",
                    ..
                }
            ),
            "{refused:?}"
        );
        vars.insert("HATCHLING_RUN_CHAT", "1");
        let config = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(config.run_earlier, ["Call me Sam."]);
        vars.insert("HATCHLING_RUN_EARLIER", r#"[{"user":"q"}]"#);
        assert!(matches!(
            Config::parse(lookup(&vars)),
            Err(Error::InvalidConfig {
                key: "HATCHLING_RUN_EARLIER",
                ..
            })
        ));
        assert!(
            parse_run_earlier(None, false, &hatchling_core::conversation::Bounds::LEAST)
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_run_earlier(
                Some("[]"),
                true,
                &hatchling_core::conversation::Bounds::LEAST
            )
            .unwrap()
            .is_empty()
        );
    }

    /// WO-032: a chat turn reads the builders it was told; nothing else
    /// may be told any, and a malformed list isn't the broker's.
    #[test]
    fn only_a_chat_turn_reads_the_builders() {
        let mut vars = valid_vars();
        assert!(
            Config::parse(lookup(&vars))
                .unwrap()
                .run_builders
                .is_empty()
        );
        vars.insert("HATCHLING_RUN_BUILDERS", "page=page-builder@1.0.0");
        let key_of = |vars: &HashMap<&'static str, &'static str>| match Config::parse(lookup(vars))
        {
            Err(Error::InvalidConfig { key, .. }) => Some(key),
            _ => None,
        };
        assert_eq!(key_of(&vars), Some("HATCHLING_RUN_BUILDERS"));
        vars.insert("HATCHLING_RUN_CHAT", "1");
        assert_eq!(
            Config::parse(lookup(&vars))
                .unwrap()
                .run_builders
                .into_iter()
                .collect::<Vec<_>>(),
            [(String::from("page"), String::from("page-builder@1.0.0"))]
        );
        vars.insert("HATCHLING_RUN_BUILDERS", "page=page-builder");
        assert_eq!(key_of(&vars), Some("HATCHLING_RUN_BUILDERS"));
        assert!(parse_run_builders(None, false).unwrap().is_empty());
    }

    #[test]
    fn a_run_flag_is_0_or_1_and_unset_is_0() {
        assert!(matches!(run_flag(None, "K"), Ok(false)));
        assert!(matches!(run_flag(Some("0"), "K"), Ok(false)));
        assert!(matches!(run_flag(Some("1"), "K"), Ok(true)));
        for raw in ["", "true", "01", "2"] {
            assert!(
                matches!(
                    run_flag(Some(raw), "K"),
                    Err(Error::InvalidConfig { key: "K", .. })
                ),
                "{raw:?}"
            );
        }
    }

    /// A run offers the tool groups the broker says are on, every one
    /// when it doesn't say, and a list naming anything else isn't the
    /// broker's.
    #[test]
    fn run_tools_are_the_brokers_word_or_every_group() {
        use hatchling_core::run_tools::ToolGroup;
        let mut vars = valid_vars();
        assert_eq!(Config::parse(lookup(&vars)).unwrap().run_tools, None);
        vars.insert("HATCHLING_RUN_TOOLS", "web,skills");
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().run_tools,
            Some([ToolGroup::Web, ToolGroup::Skills].into_iter().collect())
        );
        vars.insert("HATCHLING_RUN_TOOLS", "none");
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().run_tools,
            Some(std::collections::BTreeSet::new())
        );
        vars.insert("HATCHLING_RUN_TOOLS", "web,shell");
        assert!(matches!(
            Config::parse(lookup(&vars)),
            Err(Error::InvalidConfig {
                key: "HATCHLING_RUN_TOOLS",
                ..
            })
        ));
    }

    #[test]
    fn the_chat_mode_is_read_strictly() {
        let mut vars = valid_vars();
        assert!(!Config::parse(lookup(&vars)).unwrap().run_chat);
        for (raw, expected) in [("0", false), ("1", true)] {
            vars.insert("HATCHLING_RUN_CHAT", raw);
            assert_eq!(Config::parse(lookup(&vars)).unwrap().run_chat, expected);
        }
        for raw in ["", "yes", "2"] {
            vars.insert("HATCHLING_RUN_CHAT", raw);
            assert!(matches!(
                Config::parse(lookup(&vars)),
                Err(Error::InvalidConfig {
                    key: "HATCHLING_RUN_CHAT",
                    ..
                })
            ));
        }
    }

    /// #1494: whether a separate chat may read others, 0 or 1 and nothing else.
    #[test]
    fn a_chat_that_may_read_others_is_read_strictly() {
        let mut vars = valid_vars();
        for (apart, uses, expected) in [
            ("1", "0", Apart::Alone),
            ("1", "1", Apart::ReadsOthers),
            ("0", "1", Apart::Shares),
        ] {
            vars.insert("HATCHLING_RUN_APART", apart);
            vars.insert("HATCHLING_RUN_USES", uses);
            assert_eq!(Config::parse(lookup(&vars)).unwrap().run_apart, expected);
        }
        vars.insert("HATCHLING_RUN_USES", "shared");
        assert!(matches!(
            Config::parse(lookup(&vars)),
            Err(Error::InvalidConfig {
                key: "HATCHLING_RUN_USES",
                ..
            })
        ));
    }

    /// WO-082: whether the chat is kept separate, 0 or 1 and nothing else.
    #[test]
    fn a_separate_chat_is_read_strictly() {
        let mut vars = valid_vars();
        let unset = Config::parse(lookup(&vars)).unwrap().run_apart;
        assert_eq!(unset, Apart::Shares);
        for (raw, expected) in [("0", Apart::Shares), ("1", Apart::Alone)] {
            vars.insert("HATCHLING_RUN_APART", raw);
            assert_eq!(Config::parse(lookup(&vars)).unwrap().run_apart, expected);
        }
        vars.insert("HATCHLING_RUN_APART", "separate");
        assert!(matches!(
            Config::parse(lookup(&vars)),
            Err(Error::InvalidConfig {
                key: "HATCHLING_RUN_APART",
                ..
            })
        ));
    }

    #[test]
    fn the_subagent_mode_is_read_strictly() {
        let mut vars = valid_vars();
        assert!(!Config::parse(lookup(&vars)).unwrap().run_subagent);
        for (raw, expected) in [("0", false), ("1", true)] {
            vars.insert("HATCHLING_RUN_SUBAGENT", raw);
            assert_eq!(Config::parse(lookup(&vars)).unwrap().run_subagent, expected);
        }
        for raw in ["", "yes", "2", "true"] {
            vars.insert("HATCHLING_RUN_SUBAGENT", raw);
            let error = Config::parse(lookup(&vars)).unwrap_err();
            assert!(
                matches!(&error, Error::InvalidConfig { key, reason }
                    if *key == "HATCHLING_RUN_SUBAGENT" && reason == "expected 0 or 1"),
                "{raw:?}: {error:?}"
            );
        }
    }

    /// A chat, whose person is there, has more steps than a run with
    /// nobody there; a step count that is set is the run's, chat or not.
    #[test]
    fn a_chat_has_more_steps_than_a_run_with_nobody_there() {
        let mut vars = valid_vars();
        assert_eq!(Config::parse(lookup(&vars)).unwrap().model_max_steps, 10);
        vars.insert("HATCHLING_RUN_CHAT", "0");
        assert_eq!(Config::parse(lookup(&vars)).unwrap().model_max_steps, 10);
        vars.insert("HATCHLING_RUN_CHAT", "1");
        assert_eq!(Config::parse(lookup(&vars)).unwrap().model_max_steps, 200);
        vars.insert("HATCHLING_MODEL_MAX_STEPS", "7");
        assert_eq!(Config::parse(lookup(&vars)).unwrap().model_max_steps, 7);
        vars.insert("HATCHLING_RUN_CHAT", "0");
        assert_eq!(Config::parse(lookup(&vars)).unwrap().model_max_steps, 7);
        assert_eq!((DEFAULT_MAX_STEPS, CHAT_MAX_STEPS), (10, 200));
    }

    /// A model the broker saw pass the capability probe isn't asked again,
    /// and asks as that probe did; anything else is refused (WO-061).
    #[test]
    fn a_model_the_broker_saw_pass_is_not_probed_again() {
        let mut vars = valid_vars();
        assert_eq!(Config::parse(lookup(&vars)).unwrap().model_probed, None);
        for (raw, expected) in [("bounded", true), ("unbounded", false)] {
            vars.insert("HATCHLING_MODEL_PROBED", raw);
            assert_eq!(
                Config::parse(lookup(&vars)).unwrap().model_probed,
                Some(expected)
            );
        }
        for raw in ["", "yes", "1", "Bounded"] {
            vars.insert("HATCHLING_MODEL_PROBED", raw);
            assert!(
                matches!(
                    Config::parse(lookup(&vars)),
                    Err(Error::InvalidConfig {
                        key: "HATCHLING_MODEL_PROBED",
                        ..
                    })
                ),
                "{raw}"
            );
        }
    }

    #[test]
    fn thinking_mode_is_strict_and_defaults_without_an_extension() {
        let mut vars = valid_vars();
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().model_reasoning,
            ModelReasoning::ProviderDefault
        );
        for (raw, expected) in [
            ("provider-default", ModelReasoning::ProviderDefault),
            ("disabled", ModelReasoning::Disabled),
            ("high", ModelReasoning::High),
            ("xhigh", ModelReasoning::Xhigh),
        ] {
            vars.insert("HATCHLING_MODEL_REASONING", raw);
            assert_eq!(
                Config::parse(lookup(&vars)).unwrap().model_reasoning,
                expected
            );
        }
        for raw in ["", "off", "false", "Disabled", "disabled ", "auto"] {
            vars.insert("HATCHLING_MODEL_REASONING", raw);
            let error = Config::parse(lookup(&vars)).unwrap_err();
            assert!(
                matches!(error, Error::InvalidConfig { key: "HATCHLING_MODEL_REASONING", reason } if reason == ModelReasoning::EXPECTED)
            );
        }
    }

    /// The API is read exactly, and unset is chat completions (WO-066).
    #[test]
    fn the_api_is_strict_and_defaults_to_chat_completions() {
        let mut vars = valid_vars();
        assert_eq!(
            Config::parse(lookup(&vars)).unwrap().model_api,
            ModelApi::ChatCompletions
        );
        for (raw, expected) in [
            ("chat-completions", ModelApi::ChatCompletions),
            ("messages", ModelApi::Messages),
            ("responses", ModelApi::Responses),
        ] {
            vars.insert("HATCHLING_MODEL_API", raw);
            assert_eq!(Config::parse(lookup(&vars)).unwrap().model_api, expected);
        }
        for raw in [
            "",
            "anthropic",
            "Messages",
            "messages ",
            "openai",
            "Responses",
        ] {
            vars.insert("HATCHLING_MODEL_API", raw);
            let error = Config::parse(lookup(&vars)).unwrap_err();
            assert!(
                matches!(error, Error::InvalidConfig { key: "HATCHLING_MODEL_API", reason } if reason == ModelApi::EXPECTED),
                "{raw:?}"
            );
        }
    }

    /// A run's deadline and its token budget are read as the broker sets
    /// them, and refused when they aren't numbers (WO-051).
    #[test]
    fn a_runs_deadline_and_budget_are_read_or_refused() {
        let mut vars = valid_vars();
        let parsed = Config::parse(lookup(&vars)).unwrap();
        assert_eq!((parsed.run_deadline, parsed.run_token_budget), (None, None));
        vars.insert("HATCHLING_RUN_DEADLINE", "1800000000");
        vars.insert("HATCHLING_RUN_TOKEN_BUDGET", "200000");
        let parsed = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(
            (parsed.run_deadline, parsed.run_token_budget),
            (Some(1_800_000_000), Some(200_000))
        );
        // A cached token counts in full unless the broker says its share.
        assert_eq!(parsed.run_cached_share, hatchling_core::CachedShare::FULL);
        vars.insert("HATCHLING_RUN_CACHED_SHARE", "3");
        let parsed = Config::parse(lookup(&vars)).unwrap();
        assert_eq!(parsed.run_cached_share.percent(), 3);
        for (key, bad) in [
            ("HATCHLING_RUN_DEADLINE", "soon"),
            ("HATCHLING_RUN_TOKEN_BUDGET", "-1"),
            ("HATCHLING_RUN_TOKEN_BUDGET", "lots"),
            ("HATCHLING_RUN_CACHED_SHARE", "0"),
            ("HATCHLING_RUN_CACHED_SHARE", "101"),
            ("HATCHLING_RUN_CACHED_SHARE", "-5"),
            ("HATCHLING_RUN_CACHED_SHARE", "2.5"),
        ] {
            let mut vars = valid_vars();
            vars.insert(key, bad);
            assert!(
                matches!(Config::parse(lookup(&vars)), Err(Error::InvalidConfig { key: named, .. }) if named == key),
                "{key}={bad}"
            );
        }
    }
}
