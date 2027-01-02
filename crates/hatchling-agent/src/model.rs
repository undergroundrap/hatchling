//! The model provider's transport over the broker-mediated egress path.
//!
//! [`EgressTransport`] implements [`Transport`][hatchling_model::Transport]
//! by minting nothing itself: the surrogate is minted once per task by
//! [`Cell::run_task`][crate::Cell::run_task] and handed in here. The
//! request goes out as a broker egress op; the proxy validates the
//! surrogate, swaps in the real credential for the destination, and
//! sets the `Authorization` header itself — the agent is forbidden from
//! setting that header, so the transport rejects any request that tries
//! (fail fast, instead of sending a request the broker will deny).

use std::os::unix::net::UnixStream;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hatchling_loop::LoopResult;
use hatchling_model::{
    ChatCompletionsProvider, ComeBack, Endpoint, LONGEST_WAIT, MessagesProvider, ProviderConfig,
    Redactor, ResponsesProvider, Transport, TransportError,
};

use crate::cell::{Cell, Ready};
use crate::egress::{EgressResponse, egress_request};
use crate::{Config, Error};

/// TTL for the model-endpoint surrogate, minted once per task. One mint
/// covers the whole task; per-turn minting would widen the surrogate's
/// exposure window for no benefit.
pub const MODEL_SURROGATE_TTL_SECS: u64 = 3600;

/// How long each time a request is turned away as too many (429) waits
/// before it's asked again, in seconds, when its server doesn't say: about
/// three minutes in all (#1066).
const WAITS: [u64; 7] = [2, 5, 10, 20, 40, 60, 60];

/// How long a request turned away for the `turn`th time, from 0, waits: the
/// longer of [`WAITS`] and what its server `said`. `None` when it isn't to
/// be asked again.
fn waits(turn: u32, said: Option<Duration>) -> Option<Duration> {
    let ours = WAITS.get(usize::try_from(turn).ok()?)?;
    let wait = Duration::from_secs(*ours).max(said.unwrap_or_default());
    (wait <= LONGEST_WAIT).then_some(wait)
}

/// How long `response`, come at `at` in Unix seconds, says to wait before
/// asking again. The broker reads the same of it ([`ComeBack`]): a time
/// past [`LONGEST_WAIT`] ends the asking here, and what nobody waits for
/// waits for it there (#1444).
fn retry_after(response: &EgressResponse, at: i64) -> Option<Duration> {
    let said = ComeBack::read(response.status, &response.headers, &response.body, at);
    said.map(|said| said.away(at))
}

/// Now, in Unix seconds.
fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    i64::try_from(since.unwrap_or_default().as_secs()).unwrap_or(i64::MAX)
}

/// [`Transport`][hatchling_model::Transport] over the agent's broker
/// session.
///
/// The provider was built for exactly one endpoint; a request naming
/// any other destination is a host wiring bug and fails closed.
pub struct EgressTransport<'s> {
    stream: &'s UnixStream,
    surrogate: String,
    destination: String,
    /// How long the last answer said to wait before asking again.
    retry_after: Mutex<Option<Duration>>,
    /// When the run has no time left to wait: no wait lasts until it.
    until: Option<Instant>,
}

impl<'s> EgressTransport<'s> {
    /// Builds the transport over the broker session.
    ///
    /// `surrogate` must have been minted for `destination`; the broker
    /// re-checks that binding on every request.
    #[must_use]
    pub const fn new(stream: &'s UnixStream, surrogate: String, destination: String) -> Self {
        Self {
            stream,
            surrogate,
            destination,
            retry_after: Mutex::new(None),
            until: None,
        }
    }

    /// This transport, waiting no later than `until` with a request turned
    /// away as too many.
    #[must_use]
    pub const fn until(mut self, until: Option<Instant>) -> Self {
        self.until = until;
        self
    }

    /// Maps the egress outcome onto the transport vocabulary. Pure, so
    /// unit tests pin every branch without a broker.
    fn translate(result: Result<EgressResponse, Error>) -> Result<Vec<u8>, TransportError> {
        match result {
            Ok(response) if (200..=299).contains(&response.status) => Ok(response.body),
            Ok(response) => Err(TransportError::HttpStatus(response.status)),
            Err(error) => Err(TransportError::Failed(error.to_string())),
        }
    }
}

impl Transport for EgressTransport<'_> {
    fn post(
        &self,
        destination: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        if destination != self.destination {
            return Err(TransportError::Failed(String::from(
                "transport destination mismatch",
            )));
        }
        if headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        {
            return Err(TransportError::Failed(String::from(
                "the egress proxy sets the Authorization header; the agent must not",
            )));
        }
        let headers: Vec<(String, String)> = headers
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let result = egress_request(
            self.stream,
            &self.surrogate,
            "POST",
            destination,
            path,
            headers,
            body,
        );
        let said = result
            .as_ref()
            .ok()
            .and_then(|response| retry_after(response, now()));
        *self
            .retry_after
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = said;
        Self::translate(result)
    }

    fn wait(&self, turn: u32) -> bool {
        let said = *self
            .retry_after
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(wait) = waits(turn, said) else {
            return false;
        };
        let late = |until| Instant::now() + wait >= until;
        if self.until.is_some_and(late) {
            return false;
        }
        tracing::info!(
            seconds = wait.as_secs(),
            "the model's provider has too many requests: waiting to ask again"
        );
        hatchling_sys::pause(wait);
        true
    }
}

impl Cell<Ready> {
    /// Runs one agent task against the configured model provider.
    ///
    /// Mints a surrogate for the endpoint's destination (derived from
    /// the endpoint URL itself — a single source of truth, so the mint
    /// can never disagree with where the requests go), builds the
    /// provider over the [`EgressTransport`], runs the capability
    /// handshake, and drives the loop to a final answer.
    ///
    /// The same steps hold for a cloud endpoint and a local one
    ///: the provider redacts every secret the run fetches
    /// before any request leaves, and the handshake runs every session,
    /// before the task, so an unreachable endpoint or a model that does
    /// not call tools (say, one swapped in behind the endpoint since the
    /// last session) is refused loudly before the loop starts.
    /// The provider sends no `Authorization` header: the egress proxy
    /// swaps the surrogate for the real credential bound to the
    /// destination and sets the header — the only way it gets set.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidConfig`] for an unusable endpoint, model
    /// name, or declared context window, propagates surrogate-mint
    /// failures, returns [`Error::ModelIncapable`] when the capability
    /// handshake finds a model that doesn't call tools and
    /// [`Error::ModelRefused`] when it fails otherwise, and wraps loop
    /// failures in [`Error::LoopFailed`].
    pub fn run_task(
        &self,
        kind: hatchling_loop::PromptKind,
        task: String,
        provider: ProviderConfig,
        max_steps: u32,
    ) -> Result<LoopResult, Error> {
        let (provider, destination) = self.provider(provider)?;
        let model_grant = hatchling_core::ScheduleGrant::Egress { destination };
        self.run_loop_delegating(
            kind,
            &*provider,
            task,
            hatchling_loop::LoopBudget { max_steps },
            Some(model_grant),
        )
        .map_err(|error| loop_error(&error))
    }

    /// Runs one seat step (WO-058): `packet`'s prompt and assignment over
    /// its records, at most `max_steps` model turns, its output held to
    /// `check`. The model is reached as a run's is, and the seat's own tools
    /// are all it's offered.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for a packet that isn't one, and the model's
    /// errors as [`Cell::run_task`] returns them.
    pub fn run_seat(
        &self,
        packet: &hatchling_core::seat::Packet,
        seat: (&crate::seat::Check, &serde_json::Value),
        provider: ProviderConfig,
        max_steps: u32,
    ) -> Result<crate::seat::Ending, Error> {
        let snapshot = packet.snapshot().map_err(|error| Error::InvalidConfig {
            key: hatchling_core::seat::ENV_RECORDS,
            reason: error.to_string(),
        })?;
        let (provider, _) = self.provider(provider)?;
        Ok(crate::seat::run(
            &*provider, packet, &snapshot, seat, max_steps,
        ))
    }

    /// The model `provider` names, reached through the broker's egress over
    /// the API its server speaks (WO-066) and checked to call tools, and the
    /// destination it's reached at.
    fn provider(
        &self,
        provider: ProviderConfig,
    ) -> Result<(Box<dyn hatchling_loop::Model + '_>, String), Error> {
        let endpoint =
            Endpoint::parse(&provider.endpoint).map_err(|error| Error::InvalidConfig {
                key: "HATCHLING_MODEL_ENDPOINT",
                reason: error.to_string(),
            })?;
        if provider.model.is_empty() {
            return Err(Error::InvalidConfig {
                key: "HATCHLING_MODEL_NAME",
                reason: String::from("model name must be non-empty"),
            });
        }
        hatchling_model::check_context_window(provider.context_window).map_err(|error| {
            Error::InvalidConfig {
                key: "HATCHLING_MODEL_CONTEXT_WINDOW",
                reason: error.to_string(),
            }
        })?;
        let surrogate =
            self.egress_mint_surrogate(endpoint.destination(), MODEL_SURROGATE_TTL_SECS)?;
        let transport =
            EgressTransport::new(self.broker(), surrogate, endpoint.destination().to_owned());
        let config = self.config();
        let last = |deadline| crate::cell::before(deadline, crate::cell::LAST_ASK);
        let transport = transport.until(config.run_deadline.map(last));
        let model: Box<dyn hatchling_loop::Model + '_> = match config.model_api {
            hatchling_core::ModelApi::ChatCompletions => {
                let provider = ChatCompletionsProvider::new(provider, transport)
                    .map_err(|error| unusable_endpoint(&error))?
                    .with_reasoning(config.model_reasoning)
                    .with_cached_share(config.run_cached_share)
                    .with_redactor(Redactor::default());
                let provider = match config.run_token_budget {
                    Some(budget) => provider.with_token_budget(budget),
                    None => provider,
                };
                // The broker saw this model pass within the day (WO-061): it
                // isn't asked again, and asks as that probe did.
                if let Some(bounded) = config.model_probed {
                    Box::new(provider.with_bounded(bounded))
                } else {
                    provider
                        .verify_capabilities()
                        .map_err(|error| probe_error(&error))?;
                    Box::new(provider)
                }
            }
            hatchling_core::ModelApi::Messages => {
                let provider = MessagesProvider::new(provider, transport)
                    .map_err(|error| unusable_endpoint(&error))?
                    .with_reasoning(config.model_reasoning)
                    .with_cached_share(config.run_cached_share)
                    .with_redactor(Redactor::default());
                let provider = match config.run_token_budget {
                    Some(budget) => provider.with_token_budget(budget),
                    None => provider,
                };
                // Every request here carries its bound, so a probe the
                // broker saw pass needs nothing more from it.
                if config.model_probed.is_none() {
                    provider
                        .verify_capabilities()
                        .map_err(|error| probe_error(&error))?;
                }
                Box::new(provider)
            }
            hatchling_core::ModelApi::Responses => {
                let provider = ResponsesProvider::new(provider, transport)
                    .map_err(|error| unusable_endpoint(&error))?
                    .with_reasoning(config.model_reasoning)
                    .with_cached_share(config.run_cached_share)
                    .with_redactor(Redactor::default());
                let provider = match config.run_token_budget {
                    Some(budget) => provider.with_token_budget(budget),
                    None => provider,
                };
                // Every request here carries its bound, as for Messages.
                if config.model_probed.is_none() {
                    provider
                        .verify_capabilities()
                        .map_err(|error| probe_error(&error))?;
                }
                Box::new(provider)
            }
        };
        Ok((model, endpoint.destination().to_owned()))
    }

    /// Runs one channel-driven turn: receive → loop → reply.
    ///
    /// Receives a message on `channel` via the broker session, runs the
    /// loop with the message text as the user task (below the system
    /// prompt in precedence, per the instruction hierarchy), and sends
    /// the final answer back as a conversational reply.
    ///
    /// Returns `Ok(None)` when no message is waiting. The caller drives
    /// the polling loop; this is one turn.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] on channel failure, model failure, or loop
    /// failure. A state-changing reply is never sent from here: the
    /// loop's answer is always a conversational reply. If the agent
    /// needs to send a state-changing message, it uses
    /// [`ChannelClient::send_state_changing`] with a rail approval —
    /// that path is explicit, not the default turn.
    pub fn run_channel_turn(
        &self,
        channel: &crate::ChannelClient<'_>,
        provider: ProviderConfig,
        max_steps: u32,
    ) -> Result<Option<String>, Error> {
        let turn = Self::channel_turn(channel, |task| {
            self.run_task(hatchling_loop::PromptKind::Chat, task, provider, max_steps)
        })?;
        Ok(turn.map(|result| result.answer))
    }

    /// Runs one channel-driven turn against a caller-supplied `model`.
    ///
    /// The same turn as [`run_channel_turn`](Self::run_channel_turn) —
    /// receive, loop with the message text as the user task, send the
    /// answer as a conversational reply — but the model is the caller's
    /// instead of the configured provider, and the full
    /// [`LoopResult`](hatchling_loop::LoopResult) comes back. For hosts
    /// that bring their own model, and for tests that must see the
    /// history the channel text produced.
    ///
    /// # Errors
    ///
    /// As [`run_channel_turn`](Self::run_channel_turn), minus provider
    /// configuration.
    pub fn run_channel_turn_with_model(
        &self,
        channel: &crate::ChannelClient<'_>,
        model: &dyn hatchling_loop::Model,
        max_steps: u32,
    ) -> Result<Option<LoopResult>, Error> {
        Self::channel_turn(channel, |task| {
            self.run_loop(
                hatchling_loop::PromptKind::Chat,
                model,
                task,
                hatchling_loop::LoopBudget { max_steps },
            )
            .map_err(|error| Error::LoopFailed(error.to_string()))
        })
    }

    /// The channel turn both entry points share: receive → `run` → reply.
    fn channel_turn(
        channel: &crate::ChannelClient<'_>,
        run: impl FnOnce(String) -> Result<LoopResult, Error>,
    ) -> Result<Option<LoopResult>, Error> {
        let Some(msg) = channel.receive()? else {
            return Ok(None);
        };
        // The message text enters the loop as the user task: below the
        // system prompt, above tool output. The hierarchy holds by
        // construction — the loop places System first, then User.
        let result = run(msg.text)?;
        channel.send_reply(result.answer.clone())?;
        Ok(Some(result))
    }
}

/// A provider that can't be built from its endpoint, as the agent says it.
fn unusable_endpoint(error: &hatchling_model::Error) -> Error {
    Error::InvalidConfig {
        key: "HATCHLING_MODEL_ENDPOINT",
        reason: error.to_string(),
    }
}

/// A capability probe's failure, as the agent says it: whichever API the
/// model's server speaks.
fn probe_error(error: &hatchling_model::Error) -> Error {
    match *error {
        hatchling_model::Error::Incapable { .. } => Error::ModelIncapable(error.to_string()),
        // Its server refused the probe as it was written, even
        // without the output bound: a setting it doesn't take.
        hatchling_model::Error::Transport(TransportError::HttpStatus(status))
        | hatchling_model::Error::FailedMidStream {
            status: Some(status),
            ..
        } if hatchling_model::refused_as_written(status) => {
            Error::RequestRefused(error.to_string())
        }
        // Its server turned the key away (#926).
        hatchling_model::Error::Transport(TransportError::HttpStatus(status))
        | hatchling_model::Error::FailedMidStream {
            status: Some(status),
            ..
        } if hatchling_model::refused_key(status) => Error::KeyRefused(error.to_string()),
        // Its server has too many requests (#656).
        hatchling_model::Error::Transport(TransportError::HttpStatus(429))
        | hatchling_model::Error::FailedMidStream {
            status: Some(429), ..
        } => Error::ModelBusy(error.to_string()),
        // The model declined the probe itself (WO-066).
        hatchling_model::Error::Declined => Error::ModelDeclined(error.to_string()),
        hatchling_model::Error::InvalidEndpoint { .. }
        | hatchling_model::Error::EmptyModelName
        | hatchling_model::Error::Transport(_)
        | hatchling_model::Error::CutOff
        | hatchling_model::Error::BadResponse { .. }
        | hatchling_model::Error::FailedMidStream { .. }
        | hatchling_model::Error::EmptyReply
        | hatchling_model::Error::ThoughtOnly => Error::ModelRefused(error.to_string()),
    }
}

/// A loop's error, as the agent says it.
fn loop_error(error: &hatchling_loop::Error) -> Error {
    match error {
        hatchling_loop::Error::BudgetExhausted { steps } => {
            Error::LoopBudgetExhausted { steps: *steps }
        }
        hatchling_loop::Error::ModelFailed(_) => Error::ModelFailed(error.to_string()),
        hatchling_loop::Error::RequestRefused(_) => Error::RequestRefused(error.to_string()),
        hatchling_loop::Error::KeyRefused(_) => Error::KeyRefused(error.to_string()),
        hatchling_loop::Error::ModelDeclined(_) => Error::ModelDeclined(error.to_string()),
        hatchling_loop::Error::ModelBusy(_) => Error::ModelBusy(error.to_string()),
        hatchling_loop::Error::ModelCutOff(_) | hatchling_loop::Error::OutOfRoom => {
            Error::ModelCutOff(error.to_string())
        }
        hatchling_loop::Error::OutOfTime => Error::OutOfTime(error.to_string()),
        hatchling_loop::Error::OutOfTokens => Error::OutOfTokens(error.to_string()),
        hatchling_loop::Error::ModelSilent(_) => Error::ModelSilent(error.to_string()),
        hatchling_loop::Error::ModelThoughtOnly(_) => Error::ModelThoughtOnly(error.to_string()),
        hatchling_loop::Error::UnknownTool(_)
        | hatchling_loop::Error::InvalidArguments { .. }
        | hatchling_loop::Error::Repeating => Error::ToolsMisused(error.to_string()),
        hatchling_loop::Error::ToolFailed { .. } | hatchling_loop::Error::Io(_) => {
            Error::LoopFailed(error.to_string())
        }
    }
}

/// A scheduled or hook run's task, as its model is given it.
///
/// It's due now, with the owner away, so the answer is what they should be
/// told. Found on a real install: given "Remind me to stretch" bare, a
/// model answered as if asked to set the reminder, not to give it.
#[must_use]
pub fn scheduled_task(task: &str) -> String {
    format!(
        "Scheduled work, due now. It was set up earlier and the owner isn't here to answer questions: carry it out now, and write what they should be told as your answer. If it's a reminder, give the reminder itself.\n\nThe task:\n{task}"
    )
}

/// A run's final answer, and whether its steps ran out as it gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAnswer {
    /// The answer, as the caller prints it: cut, and saying so, when it's
    /// longer than an answer may be ([`hatchling_core::answer`]).
    pub answer: String,
    /// The limit the run answered at, if one
    /// ([`hatchling_loop::LoopResult::limit`]). Never so for a subagent:
    /// its parent reads its status as done or failed.
    pub limit: Option<hatchling_loop::Limit>,
}

impl From<LoopResult> for RunAnswer {
    fn from(result: LoopResult) -> Self {
        Self {
            answer: hatchling_core::answer::given(&result.answer).into_owned(),
            limit: result.limit,
        }
    }
}

/// The run's task: the words given as arguments, or with none, the one the
/// broker gave in the environment.
fn given_task(task_args: &[String], from_broker: Option<String>) -> String {
    if task_args.is_empty() {
        from_broker.unwrap_or_default()
    } else {
        task_args.join(" ")
    }
}

/// Runs the `run` subcommand's full flow as library code.
///
/// The binary stays thin: this takes the task, the arguments' words or,
/// with none, the one the broker gave in the environment, loads the
/// config, assembles the provider config, runs the cell lifecycle,
/// and returns the final answer. The caller prints the answer to
/// stdout; logs go to stderr so the answer stays machine-readable.
///
/// Nothing partial is produced: either the final answer or an error.
///
/// # Errors
///
/// Returns [`Error::Usage`] for an empty task,
/// [`Error::MissingConfig`] for absent model configuration,
/// [`Error::InvalidConfig`] for an unusable endpoint or model
/// name, and propagates mint and loop failures.
pub fn run_command(task_args: &[String]) -> Result<RunAnswer, Error> {
    let task = given_task(task_args, std::env::var("HATCHLING_RUN_TASK").ok());
    if task.trim().is_empty() {
        return Err(Error::Usage(String::from(
            "usage: hatchling-agent run \"task\"",
        )));
    }
    let config = Config::from_env()?;
    let provider = provider_config(&config)?;
    let max_steps = config.model_max_steps;
    let config_subagent = config.run_subagent;
    // Background work is told it's due now, and that no one is there to
    // ask: a chat turn and a subagent's task are already framed.
    let task = if config.run_chat || config.run_subagent {
        task
    } else {
        scheduled_task(&task)
    };
    let prompt = prompt_for(&config);
    // Best-effort: a test harness calling this twice must not panic
    // on the second init.
    let _ = tracing_subscriber::fmt()
        .with_max_level(config.log_level.to_tracing())
        .with_writer(std::io::stderr)
        .try_init();
    let cell = Cell::new(config)
        .check_preconditions()?
        .connect_broker()?
        .authorize()?
        .handshake()?;
    // Only the broker's run launcher starts `run`: a scheduled or hook
    // run or a subagent, which is background work, or a chat turn,
    // which answers the user.
    let outcome = cell.run_task(prompt, task, provider, max_steps);
    if config_subagent {
        return subagent_report(outcome).map(|answer| RunAnswer {
            answer,
            limit: None,
        });
    }
    Ok(outcome?.into())
}

/// Runs the `seat` subcommand's flow (WO-058): the packet in the cell's
/// environment, the check `seat` names, and how the step ended.
///
/// # Errors
///
/// [`Error::Usage`] for a loop with no seat, [`Error::InvalidConfig`] for a
/// packet that isn't one, [`Error::MissingConfig`] for absent model
/// configuration, and the cell's and the model's errors.
pub fn seat_command(seat: &str) -> Result<hatchling_core::seat::Ended, Error> {
    let (Some(check), Some(schema)) = (crate::seat::check_for(seat), crate::seat::schema_for(seat))
    else {
        return Err(Error::Usage(format!("no seat named {seat:?}")));
    };
    // Each read by its own name, as the help lists it.
    let packet = seat_packet([
        std::env::var("HATCHLING_SEAT_PROMPT").ok(),
        std::env::var("HATCHLING_SEAT_ASSIGNMENT").ok(),
        std::env::var("HATCHLING_SEAT_RECORDS").ok(),
    ])?;
    let config = Config::from_env()?;
    let provider = provider_config(&config)?;
    let max_steps = config.model_max_steps;
    let _ = tracing_subscriber::fmt()
        .with_max_level(config.log_level.to_tracing())
        .with_writer(std::io::stderr)
        .try_init();
    let cell = Cell::new(config)
        .check_preconditions()?
        .connect_broker()?
        .authorize()?
        .handshake()?;
    cell.run_seat(&packet, (check, &schema), provider, max_steps)
        .map(Into::into)
}

/// The seat's packet from its environment strings, as `seat` reads them:
/// the prompt, the assignment and the records, each `None` when unset.
///
/// # Errors
///
/// [`Error::InvalidConfig`] saying what [`hatchling_core::seat::Packet::from_env`]
/// refused.
fn seat_packet(said: [Option<String>; 3]) -> Result<hatchling_core::seat::Packet, Error> {
    let [prompt, assignment, records] = said;
    hatchling_core::seat::Packet::from_env(|name| match name {
        hatchling_core::seat::ENV_PROMPT => prompt.clone(),
        hatchling_core::seat::ENV_ASSIGNMENT => assignment.clone(),
        hatchling_core::seat::ENV_RECORDS => records.clone(),
        _ => None,
    })
    .map_err(|error| Error::InvalidConfig {
        key: hatchling_core::seat::ENV_RECORDS,
        reason: error.to_string(),
    })
}

/// The model a run's configuration names. No bearer: the egress proxy swaps
/// the minted surrogate for the real credential and sets the Authorization
/// header, the only way it gets set.
fn provider_config(config: &Config) -> Result<ProviderConfig, Error> {
    Ok(ProviderConfig {
        endpoint: config
            .model_endpoint
            .clone()
            .ok_or(Error::MissingConfig("HATCHLING_MODEL_ENDPOINT"))?,
        model: config
            .model_name
            .clone()
            .ok_or(Error::MissingConfig("HATCHLING_MODEL_NAME"))?,
        bearer: None,
        context_window: config.model_context_window,
    })
}

/// The prompt a `run` speaks with: the chat prompt when the broker says
/// it answers the user's message, the worker's for background work.
#[must_use]
pub const fn prompt_for(config: &Config) -> hatchling_loop::PromptKind {
    if config.run_chat {
        hatchling_loop::PromptKind::Chat
    } else {
        hatchling_loop::PromptKind::Worker
    }
}

/// What a child run prints: how it ended, as a typed envelope.
///
/// Its parent's broker reads it: an answer, or a spent budget. Any other
/// failure fails the run as usual, and the broker records the cell's
/// failure. The broker reads the envelope whole or not at all, so an answer
/// too long for it is cut, and says so (#1599).
///
/// # Errors
///
/// The run's own error, for anything but a spent budget.
pub fn subagent_report(outcome: Result<LoopResult, Error>) -> Result<String, Error> {
    let done = |answer, steps| hatchling_core::ChildEnvelope::Done {
        verdict: hatchling_core::ChildVerdict::Ok,
        answer,
        steps,
    };
    let encoded = |envelope: &hatchling_core::ChildEnvelope| {
        serde_json::to_string(envelope).map_err(|error| Error::SubagentProtocol {
            reason: format!("cannot encode the child's report: {error}"),
        })
    };
    let envelope = match outcome {
        Ok(LoopResult { answer, steps, .. }) => {
            let around = encoded(&done(String::new(), steps))?.len();
            let room = hatchling_core::answer::MAX_ANSWER_BYTES.saturating_sub(around);
            let answer = hatchling_core::answer::given_in_json(&answer, room);
            done(answer.into_owned(), steps)
        }
        Err(Error::LoopBudgetExhausted { steps }) => hatchling_core::ChildEnvelope::Failed {
            failure: hatchling_core::ChildFailure::BudgetExhausted,
            steps,
        },
        Err(error) => return Err(error),
    };
    encoded(&envelope)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The broker's task is taken when no words are given, and words given by
    /// hand stand in its place; with neither, there's none.
    #[test]
    fn a_runs_task_is_the_brokers_unless_words_are_given() {
        let words = [String::from("check"), String::from("it")];
        let broker = || Some(String::from("the owner's message"));
        assert_eq!(given_task(&[], broker()), "the owner's message");
        assert_eq!(given_task(&words, broker()), "check it");
        assert_eq!(given_task(&words, None), "check it");
        assert_eq!(given_task(&[], None), "");
    }

    /// WO-072: the model's surrogate is asked for an hour, which the broker
    /// clamps to at most an hour, and an expired one is refused: the
    /// broker's `a_surrogate_lives_at_most_an_hour`, and the egress's
    /// `expired_surrogate_rejected`.
    #[test]
    fn the_models_surrogate_is_asked_for_an_hour() {
        assert_eq!(MODEL_SURROGATE_TTL_SECS, 3600);
    }

    #[test]
    fn a_seats_packet_is_read_from_its_three_strings_each_by_its_name() {
        use hatchling_core::seat::{Origin, Packet, PacketRecord};
        let packet = Packet {
            prompt: String::from("rules"),
            assignment: String::from("do this"),
            records: vec![PacketRecord {
                handle: String::from("memory:user/k1"),
                fingerprint: String::from("fp"),
                origin: Origin::Owner,
                text: String::from("one"),
            }],
        };
        let [prompt, assignment, records] = packet.env().unwrap().map(|(_, value)| Some(value));
        let said = [prompt, assignment, records];
        assert_eq!(seat_packet(said.clone()).unwrap(), packet);
        for (unset, name) in [
            "HATCHLING_SEAT_PROMPT",
            "HATCHLING_SEAT_ASSIGNMENT",
            "HATCHLING_SEAT_RECORDS",
        ]
        .into_iter()
        .enumerate()
        {
            let mut missing = said.clone();
            if let Some(gone) = missing.get_mut(unset) {
                *gone = None;
            }
            let refused = seat_packet(missing).unwrap_err().to_string();
            assert!(refused.contains(&format!("{name} isn't set")), "{refused}");
        }
    }

    #[test]
    fn a_scheduled_task_is_framed_as_due_now() {
        let framed = scheduled_task("Remind me to stretch.");
        assert!(framed.starts_with("Scheduled work, due now."), "{framed}");
        assert!(framed.contains("give the reminder itself"), "{framed}");
        assert!(
            framed.ends_with("The task:\nRemind me to stretch."),
            "{framed}"
        );
    }
    use std::os::unix::net::UnixStream;

    fn response(status: u16) -> EgressResponse {
        EgressResponse {
            status,
            headers: Vec::new(),
            body: b"reply".to_vec(),
        }
    }

    #[test]
    fn a_chat_turn_speaks_with_the_chat_prompt_and_background_work_the_workers() {
        let mut config = Config {
            cell_id: "cell-01".parse().unwrap(),
            broker: crate::BrokerAddress::Socket("/tmp/broker.sock".parse().unwrap()),
            broker_uid: hatchling_core::PeerUid::from_kernel(0),
            log_level: hatchling_core::LogLevel::Info,
            model_endpoint: None,
            model_name: None,
            model_max_steps: 10,
            model_context_window: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            run_subagent: false,
            run_chat: false,
            run_apart: crate::config::Apart::Shares,
            run_history: Vec::new(),
            run_earlier: Vec::new(),
            run_now: None,
            run_records: Vec::new(),
            run_schedules_said: Vec::new(),
            run_builders: std::collections::BTreeMap::new(),
            run_tools: None,
            run_deadline: None,
            run_token_budget: None,
            run_cached_share: hatchling_core::CachedShare::FULL,
        };
        assert_eq!(prompt_for(&config), hatchling_loop::PromptKind::Worker);
        config.run_chat = true;
        assert_eq!(prompt_for(&config), hatchling_loop::PromptKind::Chat);
    }

    #[test]
    fn translate_accepts_2xx_and_returns_body() {
        for status in [200, 201, 299] {
            let out = EgressTransport::translate(Ok(response(status))).unwrap();
            assert_eq!(out, b"reply");
        }
    }

    #[test]
    fn translate_rejects_non_2xx_with_status() {
        for status in [199, 300, 404, 500] {
            let error = EgressTransport::translate(Ok(response(status))).unwrap_err();
            assert!(
                matches!(error, TransportError::HttpStatus(got) if got == status),
                "status {status} should surface as HttpStatus"
            );
        }
    }

    #[test]
    fn translate_maps_egress_errors_to_failed() {
        let error = EgressTransport::translate(Err(Error::EgressFailed)).unwrap_err();
        assert!(
            matches!(error, TransportError::Failed(reason) if reason.contains("egress backend failed"))
        );
    }

    /// Builds a transport over a stream pair whose far end is never
    /// read: the fail-fast branches return before any I/O, so the
    /// owned end just needs to stay alive for the test. The read
    /// timeout keeps a regression that reaches I/O (e.g. an inverted
    /// guard) failing in seconds instead of hanging the suite.
    fn idle_transport(stream: &UnixStream) -> EgressTransport<'_> {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        EgressTransport::new(
            stream,
            String::from("surrogate"),
            String::from("models.example.com:443"),
        )
    }

    /// A request turned away as too many waits longer each time, or as
    /// long as its server says if that's more, and isn't asked again after
    /// the last, or when that's too long (#1066).
    #[test]
    fn a_request_turned_away_waits_a_bounded_while() {
        let secs = Duration::from_secs;
        let each: Vec<_> = (0..9).map(|turn| waits(turn, None)).collect();
        let ours = [2, 5, 10, 20, 40, 60, 60].map(|wait| Some(secs(wait)));
        assert_eq!(each, [&ours[..], &[None, None]].concat());
        assert_eq!(waits(1, Some(secs(4))), Some(secs(5)));
        assert_eq!(waits(1, Some(secs(6))), Some(secs(6)));
        assert_eq!(waits(1, Some(secs(120))), Some(secs(120)));
        assert_eq!(waits(1, Some(secs(121))), None);
        assert_eq!(waits(7, Some(secs(1))), None);
    }

    /// What an answer says of when to ask again is read as the broker reads
    /// it: a short wait is waited out, whichever header gives it, and one
    /// that's longer, or an account out of credit, ends the asking.
    #[test]
    fn when_to_ask_again_is_read_from_the_answer() {
        let at = 1_798_034_700;
        let said = |headers: &[(&str, &str)], body: &str| {
            let headers = headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
            let answer = EgressResponse {
                headers: headers.collect(),
                body: body.as_bytes().to_vec(),
                ..response(429)
            };
            waits(0, retry_after(&answer, at))
        };
        let secs = |secs| Some(Duration::from_secs(secs));
        let busy = r#"{"error":{"code":"rate_limit_exceeded"}}"#;
        assert_eq!(said(&[("x", "1"), ("retry-After", " 7 ")], busy), secs(7));
        let date = |date| said(&[("Retry-After", date)], busy);
        assert_eq!(date("Wed, 23 Dec 2026 14:05:30 GMT"), secs(30));
        assert_eq!(date("Wed, 23 Dec 2026 14:07:01 GMT"), None);
        let openrouter = |millis| {
            let headers = [
                ("X-RateLimit-Remaining", "0"),
                ("X-RateLimit-Reset", millis),
            ];
            said(&headers, busy)
        };
        assert_eq!(openrouter("1798034740000"), secs(40));
        assert_eq!(openrouter("1798070400000"), None, "tomorrow");
        let anthropic = |reset| {
            let headers = [
                ("anthropic-ratelimit-requests-remaining", "0"),
                ("anthropic-ratelimit-requests-reset", reset),
            ];
            said(&headers, busy)
        };
        assert_eq!(anthropic("2026-12-23T14:05:50Z"), secs(50));
        assert_eq!(anthropic("2026-12-23T15:05:00Z"), None);
        // With no time, or one that's past, it waits as long as it does.
        for ours in ["", "-1", "1.5", "0", "Wed, 23 Dec 2026 14:00:00 GMT"] {
            assert_eq!(date(ours), secs(2), "{ours}");
        }
        assert_eq!(said(&[], "busy"), secs(2));
        let spent = r#"{"error":{"code":"insufficient_quota"}}"#;
        assert_eq!(said(&[("Retry-After", "7")], spent), None);
    }

    /// Asks a model through the transport, each answer a 429 with `headers`
    /// but for the `last`th: how many calls its server got.
    fn calls_made(headers: Vec<(String, String)>, last: usize) -> usize {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{EgressResult, SessionResponse, encode_secret};
        use hatchling_loop::{Message, Model as _};
        let (ours, theirs) = UnixStream::pair().unwrap();
        let broker = std::thread::spawn(move || {
            let mut calls = 0;
            while read_frame(&theirs).is_ok() {
                calls += 1;
                let turned_away = calls < last;
                let reply = br#"{"choices":[{"message":{"role":"assistant","content":"hi"}}]}"#;
                let answer = SessionResponse::Egress(EgressResult::Ok {
                    status: if turned_away { 429 } else { 200 },
                    headers: if turned_away {
                        headers.clone()
                    } else {
                        Vec::new()
                    },
                    body_b64: encode_secret(if turned_away { b"{}" } else { reply }),
                    more: 0,
                });
                write_frame(&theirs, &serde_json::to_vec(&answer).unwrap()).unwrap();
            }
            calls
        });
        let config = ProviderConfig {
            endpoint: String::from("https://models.example.com/v1"),
            model: String::from("m"),
            bearer: None,
            context_window: None,
        };
        // Asked again and again, it's over in seconds all the same.
        let soon = Instant::now().checked_add(Duration::from_secs(8));
        let transport = idle_transport(&ours).until(soon);
        let provider = ChatCompletionsProvider::new(config, transport).unwrap();
        let answered = provider.next_action(&[Message::User(String::from("hi"))], &[]);
        assert_eq!(answered.is_ok(), last < 9, "{answered:?}");
        drop(provider);
        drop(ours);
        broker.join().unwrap()
    }

    /// How long a provider's time to come back is away goes by the clock.
    #[test]
    fn now_is_by_the_clock() {
        let clock = || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            i64::try_from(since.unwrap().as_secs()).unwrap()
        };
        let before = clock();
        let said = now();
        assert!((before..=clock()).contains(&said), "{said}");
    }

    /// A call turned away until tomorrow, as `OpenRouter` says it of a day's
    /// calls, is the only one: each more could count against the limit. A
    /// time soon is waited for once, in place of guessing (#1444).
    #[test]
    fn a_call_turned_away_until_tomorrow_is_the_only_one() {
        let until = |secs: i64| {
            let millis = now().saturating_add(secs).saturating_mul(1000);
            vec![
                (String::from("X-RateLimit-Limit"), String::from("50")),
                (String::from("X-RateLimit-Remaining"), String::from("0")),
                (String::from("X-RateLimit-Reset"), millis.to_string()),
            ]
        };
        let began = Instant::now();
        assert_eq!(calls_made(until(9 * 3600), 9), 1);
        assert!(began.elapsed() < Duration::from_secs(2), "it waited");
        assert_eq!(calls_made(until(4), 2), 2);
        assert!(began.elapsed() >= Duration::from_secs(3), "it asked early");
    }

    /// The transport waits as the last answer said to, and not at all when
    /// the wait would last too late in the run (#1066).
    #[test]
    fn the_transport_waits_as_the_last_answer_said() {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{EgressResult, SessionResponse, encode_secret};
        let (ours, theirs) = UnixStream::pair().unwrap();
        let broker = std::thread::spawn(move || {
            for (status, after) in [(429, Some("121")), (429, None), (200, None)] {
                read_frame(&theirs).unwrap();
                let after = after.map(|secs| (String::from("Retry-After"), String::from(secs)));
                let answer = SessionResponse::Egress(EgressResult::Ok {
                    status,
                    headers: after.into_iter().collect(),
                    body_b64: encode_secret(b"{}"),
                    more: 0,
                });
                write_frame(&theirs, &serde_json::to_vec(&answer).unwrap()).unwrap();
            }
        });
        let transport = idle_transport(&ours);
        let post = || transport.post("models.example.com:443", "/v1/messages", &[], b"{}");
        assert!(matches!(post(), Err(TransportError::HttpStatus(429))));
        assert!(!transport.wait(0), "longer than it waits");
        assert!(matches!(post(), Err(TransportError::HttpStatus(429))));
        let began = Instant::now();
        assert!(transport.wait(0));
        let waited = began.elapsed();
        assert!(waited >= Duration::from_secs(2), "{waited:?}");
        assert!(!transport.wait(7), "waited enough");
        post().unwrap();
        broker.join().unwrap();
        // A run about to end doesn't wait, and one with time does.
        let began = Instant::now();
        let in_secs = |secs| Some(began + Duration::from_secs(secs));
        assert!(!idle_transport(&ours).until(in_secs(1)).wait(0));
        assert!(began.elapsed() < Duration::from_secs(1));
        assert!(idle_transport(&ours).until(in_secs(60)).wait(0));
    }

    #[test]
    fn run_command_rejects_empty_task_before_touching_config() {
        for args in [vec![], vec![String::from("   ")]] {
            let error = run_command(&args).unwrap_err();
            assert!(
                matches!(error, Error::Usage(_)),
                "empty task must fail with Usage, got {error:?}"
            );
        }
    }

    #[test]
    fn post_rejects_destination_mismatch_without_io() {
        let (stream, _held) = UnixStream::pair().unwrap();
        let transport = idle_transport(&stream);
        let error = transport
            .post("other.example.com:443", "/v1/chat/completions", &[], b"{}")
            .unwrap_err();
        assert!(matches!(error, TransportError::Failed(reason) if reason.contains("mismatch")));
    }

    #[test]
    fn post_rejects_authorization_header_without_io() {
        let (stream, _held) = UnixStream::pair().unwrap();
        let transport = idle_transport(&stream);
        let error = transport
            .post(
                "models.example.com:443",
                "/v1/chat/completions",
                &[("Authorization", "Bearer x")],
                b"{}",
            )
            .unwrap_err();
        assert!(
            matches!(error, TransportError::Failed(reason) if reason.contains("Authorization"))
        );
    }

    #[test]
    fn a_child_reports_how_it_ended_in_its_envelope() {
        let done = subagent_report(Ok(LoopResult {
            answer: String::from("a"),
            history: Vec::new(),
            steps: 2,
            limit: None,
        }))
        .unwrap();
        let done_wire = r#"{"status":"done","verdict":"ok","answer":"a","steps":2}"#;
        assert_eq!(done, done_wire);
        let spent = subagent_report(Err(Error::LoopBudgetExhausted { steps: 4 })).unwrap();
        let spent_wire = r#"{"status":"failed","failure":"budget_exhausted","steps":4}"#;
        assert_eq!(spent, spent_wire);
        let other = subagent_report(Err(Error::LoopFailed(String::from("x")))).unwrap_err();
        assert!(
            matches!(&other, Error::LoopFailed(reason) if reason == "x"),
            "{other:?}"
        );
    }

    /// What's printed of an answer is never more than the broker reads, and
    /// says that it was cut and how long it was (#1599): a child's too, whose
    /// envelope is still read.
    #[test]
    fn an_answer_too_long_is_printed_as_its_beginning() {
        let most = hatchling_core::answer::MAX_ANSWER_BYTES;
        let result = |answer: String| LoopResult {
            answer,
            history: Vec::new(),
            steps: 3,
            limit: None,
        };
        let long = "\"a\"\n".repeat(50 * 1024);
        let printed = RunAnswer::from(result(long.clone())).answer;
        assert!(printed.len() <= most && printed.starts_with("\"a\"\n\"a\""));
        let line = "\n\n[Cut here by Hatchling: this answer was 200 KB long,";
        assert!(printed.contains(line), "{} bytes", printed.len());
        let report = subagent_report(Ok(result(long))).unwrap();
        assert!(report.len() <= most && report.len() > most - 32);
        let Ok(hatchling_core::ChildEnvelope::Done { answer, steps, .. }) =
            serde_json::from_str(&report)
        else {
            unreachable!("not an answer");
        };
        assert!(answer.contains(line), "{} bytes", answer.len());
        assert_eq!(steps, 3);
        // What the cut falls in is a secret, maybe: none of it is printed.
        let text = format!("{}{}", "a ".repeat(8000), "k3y".repeat(300));
        let printed = RunAnswer::from(result(text.clone())).answer;
        let report = subagent_report(Ok(result(text))).unwrap();
        assert!(printed.starts_with("a a ") && !printed.contains("k3"));
        assert!(report.contains("a a ") && !report.contains("k3"));
    }

    /// A run's answer keeps what the loop said of its steps and its room.
    #[test]
    fn a_runs_answer_says_whether_its_steps_or_room_ran_out() {
        for limit in [
            Some(hatchling_loop::Limit::Steps),
            Some(hatchling_loop::Limit::Room),
            Some(hatchling_loop::Limit::Time),
            Some(hatchling_loop::Limit::Tokens),
            Some(hatchling_loop::Limit::Repeats),
            None,
        ] {
            let answer = RunAnswer::from(LoopResult {
                answer: String::from("this far"),
                history: Vec::new(),
                steps: 3,
                limit,
            });
            assert_eq!(
                answer,
                RunAnswer {
                    answer: String::from("this far"),
                    limit,
                }
            );
        }
    }
}
