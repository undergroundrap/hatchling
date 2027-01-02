//! What an agent session did, as the broker served it: each tool it used
//! and how each use ended, and its model calls.
//!
//! The broker answers every request a cell makes, so it knows which tools
//! a run really used, whatever the agent says it did. A session's
//! [`Trail`] notes each request and its answer as they pass, and when the
//! session ends, however it ends, writes one `run_summary` event to the
//! activity log: the owner's Activity shows it as the run's trail, so an
//! answer that claims a tool did something the trail doesn't show stands
//! out.
//!
//! - **Named by what a tool does,** never by what it carried: no
//!   arguments, answers, pages, or secrets.
//! - **Model calls are counted apart:** how many, how many the broker
//!   refused at a usage limit, the tokens the largest one read (how full
//!   the model's context got), and the tokens written.
//! - **Plumbing isn't a tool:** minting a surrogate, staging a body or
//!   reading a held answer are part of the request they serve, and listing
//!   the owner's skills is how a run starts (#1078).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hatchling_core::subagent::{MAX_REFUSAL_BYTES, MAX_REFUSALS};
use hatchling_core::{
    ActivityEvent, ArtifactResult, BrowserResult, CachedShare, ChannelOp, ChannelResult, EgressOp,
    EgressResult, GoalsResult, HookResult, InputTokens, MemoryOp, MemoryResult, QueryOp,
    QueryResult, RoomResult, ScheduleOp, ScheduleResult, SessionRequest, SessionResponse, SkillOp,
    SkillResult, SpaceResult, SubagentEvent, SubagentResult, SuggestResult, ToolRefusal, ToolTally,
    ToolUse, WebOp, WebResult,
};

/// How one use of a tool ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// It answered.
    Done,
    /// It was put to the owner, to approve or answer.
    Asked,
    /// It was refused: no grant, a limit, or the owner said no.
    Refused,
    /// It failed.
    Failed,
}

/// What a session did so far, and where its summary goes when it ends.
#[derive(Debug)]
pub struct Trail {
    log: Option<PathBuf>,
    run_id: String,
    cell_id: String,
    chat: bool,
    /// Where the owner's model usage is counted, and their limits kept.
    usage: PathBuf,
    /// The model's context window, in tokens: the declared one, until
    /// its server says its own.
    context_window: Option<u32>,
    /// The model's endpoint and name, to ask its server the window when
    /// the session ends.
    model: Option<(String, String)>,
    /// The model's endpoint and name again, when the session is a run's,
    /// held to its own model.
    own_model: Option<(String, String)>,
    /// The model's thinking setting, as the run was launched with it: a
    /// capability probe that passed is noted for it (WO-061).
    thinking: hatchling_core::ModelReasoning,
    /// The API the run's model is spoken to in, as it was launched with it
    /// (WO-066).
    api: hatchling_core::ModelApi,
    /// Bytes of the model on the CPU when the session ended, as its
    /// server says.
    model_on_cpu: Option<u64>,
    /// Whether the computer was low on memory when the session ended.
    memory_low: bool,
    /// Where the computer's memory is read: [`crate::model_window::memory`].
    memory: fn() -> Option<(u64, u64)>,
    /// Asks the model's server whether it has the model loaded:
    /// [`crate::model_window::is_loaded`].
    loaded: fn(&str, &str) -> Option<bool>,
    tools: Vec<ToolTally>,
    /// Why uses were refused or failed, as the broker says it (#834).
    refusals: Vec<ToolRefusal>,
    /// The skills it was told of, by name (WO-069).
    skills: Vec<String>,
    model_calls: u32,
    model_calls_refused: u32,
    /// Whether a model call has gone with its thinking as set: not
    /// turned off (#876).
    thought: bool,
    /// Model calls that went with thinking turned off after one went
    /// with it on (#876).
    thinking_off: u32,
    /// How many of the owner's earlier messages its searches gave it
    /// (WO-081).
    said: u32,
    /// How many pieces of answers they gave it (#1494), and of which chats.
    answers: u32,
    answered_in: std::collections::BTreeSet<String>,
    /// The other chats its own reads that it was given something of (#1494),
    /// by their ids: this log isn't sealed, so not by what they're called.
    looked_in: std::collections::BTreeSet<String>,
    /// What it did outside itself, counted from its record (WO-053).
    did: hatchling_core::run_record::Did,
    peak_input_tokens: u64,
    /// What filled the largest call's prompt, split by the broker (WO-056).
    peak_parts: Option<hatchling_core::subagent::ContextParts>,
    /// The chat the run answers, if it's a chat run (WO-056).
    chat_id: Option<String>,
    output_tokens: u64,
    /// The input tokens of every model call answered, summed.
    input_tokens: u64,
    /// The same, as they count toward the run's budget: one read from the
    /// cache at `cached_share` (#1583).
    spent: u64,
    /// The run's token budget, when the session is a run's (WO-051).
    budget: Option<u64>,
    /// What a token its model reads from the cache counts toward it.
    cached_share: CachedShare,
    /// The owner's app, told each step a chat run starts.
    app: Option<Arc<crate::app_stream::AppStream>>,
    /// The step last told.
    step: Option<Step>,
    /// Whether an estimate of the call in flight was told and not yet
    /// replaced by a count ([`Self::writing`], [`Self::settle`]).
    estimated: std::cell::Cell<bool>,
    /// What an event of the call in flight is taken to carry.
    rate: std::cell::Cell<crate::event_tokens::Rate>,
    /// The session's model calls, as forwarded, when the broker keeps
    /// traces (WO-060), and when it started.
    trace: Option<(crate::run_trace::Recorder, i64)>,
    /// The run it's a session of: told whether its key was refused, or its
    /// model's calls were used up, and that
    /// it did something (#1444).
    run: Option<crate::held_check::HeldHit>,
}

/// A step a chat run is on, as its owner's app is told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// It waits for its model.
    Model,
    /// It is using a tool.
    Tool(ToolUse),
}

impl Trail {
    /// The trail of the session `run_id`, in cell `cell_id`, summarized
    /// in the activity log `log` when it ends; with no log, only in the
    /// broker's own.
    #[must_use]
    pub fn new(log: Option<PathBuf>, run_id: &str, cell_id: &str) -> Self {
        Self {
            log,
            run_id: run_id.to_owned(),
            cell_id: cell_id.to_owned(),
            chat: false,
            usage: PathBuf::new(),
            context_window: None,
            model: None,
            own_model: None,
            thinking: hatchling_core::ModelReasoning::ProviderDefault,
            api: hatchling_core::ModelApi::ChatCompletions,
            model_on_cpu: None,
            memory_low: false,
            memory: crate::model_window::memory,
            loaded: crate::model_window::is_loaded,
            tools: Vec::new(),
            refusals: Vec::new(),
            skills: Vec::new(),
            model_calls: 0,
            model_calls_refused: 0,
            thought: false,
            thinking_off: 0,
            said: 0,
            answers: 0,
            answered_in: std::collections::BTreeSet::new(),
            looked_in: std::collections::BTreeSet::new(),
            did: hatchling_core::run_record::Did::default(),
            peak_input_tokens: 0,
            peak_parts: None,
            chat_id: None,
            output_tokens: 0,
            estimated: std::cell::Cell::new(false),
            rate: std::cell::Cell::new(crate::event_tokens::Rate::ONE_EACH),
            input_tokens: 0,
            spent: 0,
            budget: None,
            cached_share: CachedShare::FULL,
            trace: None,
            app: None,
            step: None,
            run: None,
        }
    }

    /// The trail of a session of the run `run`.
    #[must_use]
    pub(crate) fn in_run(mut self, run: crate::held_check::HeldHit) -> Self {
        self.run = Some(run);
        self
    }

    /// Notes that a model call is about to be asked: it may not go, or get no
    /// reply, and then what its server said to the one before isn't why the
    /// run has no answer (#1276). Its estimate goes by what the last calls to
    /// its model taught (#961).
    pub(crate) fn asks_its_model(&self) {
        if self.chat {
            if let Some(own) = self.own_connection() {
                self.rate.set(crate::event_tokens::of(&own));
            }
        }
        if let Some(run) = &self.run {
            run.asks_its_model();
        }
    }

    /// Notes what `response`, to `request` sent at `sent` and answered at
    /// `at`, says of Hatchling's key, and of its model's calls (#1444): for
    /// the run, and for what waits on its model ([`crate::model_hold`]). Only
    /// a run's call to its own model says any of it: its status is the
    /// server's, through the broker's own proxy. Of the key, only until one
    /// is answered: a refusal after that may be of that call alone. That the
    /// calls are used up any of them says, and only a run that had no answer
    /// is told. On its last try such a run holds nothing: once it had one,
    /// it's the limit that's met, and not a call too large for it. An error in
    /// place of the answer is none, whatever its status
    /// ([`crate::no_answer`]). A status that says why there's no answer, or
    /// such an error, is noted for the run (#1276).
    pub(crate) fn key_told(
        &self,
        request: &hatchling_egress::EgressRequest,
        response: &hatchling_egress::EgressResponse,
        sent: i64,
        at: i64,
    ) {
        let Some(own) = self.own_call(request) else {
            return;
        };
        let is_success = (200..300).contains(&response.status);
        let failed = is_success
            .then(|| crate::no_answer::failed_unsaid(&response.body))
            .flatten();
        let answered = is_success && failed.is_none();
        let had_answer = self
            .run
            .as_ref()
            .is_some_and(crate::held_check::HeldHit::had_answer);
        let alone = !had_answer
            && self
                .run
                .as_ref()
                .is_some_and(crate::held_check::HeldHit::is_last_try);
        let refused =
            !had_answer && crate::model_hold::refuses_key(response.status, &response.body);
        let too_many = crate::used_up::too_many(response, at);
        let until = crate::used_up::until(response, at).filter(|_| !alone);
        if refused {
            crate::model_hold::turned_away(&own, crate::model_hold::Why::Key, sent, at);
        } else if let Some(until) = until {
            let why = crate::model_hold::Why::UsedUp { until };
            crate::model_hold::turned_away(&own, why, sent, at);
        } else if answered {
            crate::model_hold::answered(&own, sent, at);
        } else if too_many && alone {
            crate::used_up::turned_away_alone(&own, at);
        } else if crate::used_up::out_of_credit(response) {
            crate::used_up::credit_is_out(&own);
        }
        if let Some(run) = &self.run {
            run.key_told(refused);
            let by_status = || crate::held_check::ServerSaid::of(response.status);
            run.server_told(failed.map_or_else(by_status, |failed| failed.said));
            // Close to that time no answer says it's worth waiting for, and
            // the agent has asked for minutes by then. On its last try it's
            // turned away for any 429.
            if too_many && !had_answer {
                let held = crate::used_up::held_until(&own, None, at);
                if let Some(until) = held.or_else(|| alone.then_some(at)) {
                    run.used_up_told(until);
                }
            }
            if answered {
                run.model_answered();
            }
        }
    }

    /// The run's model at its server, when the session is a run's.
    fn own_connection(&self) -> Option<crate::model_hold::Connection> {
        let (endpoint, name) = self.own_model.as_ref()?;
        crate::model_hold::Connection::of(endpoint, name)
    }

    /// That one, when `request` is a run's call to its own model.
    fn own_call(
        &self,
        request: &hatchling_egress::EgressRequest,
    ) -> Option<crate::model_hold::Connection> {
        self.own_connection().filter(|own| {
            own.is_at(&request.destination)
                && crate::usage::is_model_call(&request.method, &request.path)
                && !self.other_model(request)
        })
    }

    /// The trail, telling the owner's `app` each step a chat run starts
    /// ([`Self::starting`]).
    #[must_use]
    pub fn telling(mut self, app: Arc<crate::app_stream::AppStream>) -> Self {
        self.app = Some(app);
        self
    }

    /// Tells the owner's app that a chat run started a step: `tool`, or
    /// none for a call to its model. Only a change of step is told: a tool
    /// used again straight after itself is the same step going on, but a
    /// model call after one turned away for too many requests is told. A run
    /// that isn't answering the owner tells nothing.
    ///
    /// The app is told what kind of thing is being done, as the summary
    /// says it afterwards, and nothing of what with.
    ///
    /// With each step goes what the run's model has written so far, and,
    /// as it waits for a model whose server on this machine says it isn't
    /// loaded, that model's name: its answer waits for it to load (#775).
    pub fn starting(&mut self, tool: Option<ToolUse>) {
        let step = tool.map_or(Step::Model, Step::Tool);
        if !self.chat || self.step == Some(step) {
            return;
        }
        if let Some(app) = &self.app {
            let loading = if step == Step::Model {
                self.model
                    .as_ref()
                    .filter(|(endpoint, name)| (self.loaded)(endpoint, name) == Some(false))
                    .map(|(_, name)| name.clone())
            } else {
                None
            };
            app.step_with(self.side(), tool, self.tokens(), loading);
        }
        self.step = Some(step);
    }

    /// The trail, noting its model calls for the trace store from `now`,
    /// when `on` (WO-060).
    #[must_use]
    pub fn tracing(mut self, on: bool, now: i64) -> Self {
        self.trace = on.then(|| (crate::run_trace::Recorder::default(), now));
        self
    }

    /// Notes a forwarded `request` for the trace, with its `reply` when one
    /// came, `started` and `ended`: a model call only, and only when the
    /// session is traced.
    ///
    /// A streamed reply is kept put back together (WO-064).
    pub fn traced(
        &mut self,
        request: &hatchling_egress::EgressRequest,
        reply: Option<&hatchling_egress::EgressResponse>,
        started: i64,
        ended: i64,
    ) {
        if !crate::usage::is_model_call(&request.method, &request.path) {
            return;
        }
        if let Some((recorder, _)) = &mut self.trace {
            // A streamed reply is kept put back together, as the one JSON
            // reply it makes, about a fiftieth of its bytes, in any shape
            // (WO-066); one that won't go back together is kept as it
            // came (WO-064).
            let whole = reply
                .filter(|reply| hatchling_model::stream::is_stream(&reply.body))
                .and_then(|reply| hatchling_core::messages_stream::assemble_either(&reply.body))
                .and_then(|whole| serde_json::to_vec(&whole).ok());
            recorder.call(
                &request.body,
                reply.map(|reply| {
                    (
                        reply.status,
                        whole.as_deref().unwrap_or(reply.body.as_slice()),
                    )
                }),
                started,
                ended,
            );
        }
    }

    /// The session's trace, to keep as it ends: its cell, its chat, when
    /// it started and its calls. Taken once.
    pub fn take_trace(
        &mut self,
    ) -> Option<(String, Option<String>, i64, crate::run_trace::Recorder)> {
        self.trace.take().map(|(recorder, started)| {
            (
                self.cell_id.clone(),
                self.chat_id.clone(),
                started,
                recorder,
            )
        })
    }

    /// Tells a chat's app what its model has written so far while a
    /// streamed reply comes, as an estimate: the run's count before this
    /// call and `events`, the call's events so far, each at the tokens the
    /// calls before it taught that one of its model's carries, or one, about
    /// what a model on this machine streams ([`crate::event_tokens`]). The
    /// call's real count replaces it when it ends ([`Self::count`]) (WO-064).
    pub fn writing(&self, events: u64) {
        if self.chat {
            if let Some(app) = &self.app {
                let wrote = self.rate.get().tokens_in(events);
                if app.estimate(self.side(), self.output_tokens.saturating_add(wrote)) {
                    self.estimated.set(true);
                }
            }
        }
    }

    /// Takes back an estimate told of a call that won't be counted (it
    /// failed, or wasn't answered with success): the app is told the
    /// run's count as it was, so no number for a call that counted
    /// nothing stays on show.
    pub fn settle(&self) {
        if self.estimated.replace(false) {
            if let Some(app) = &self.app {
                app.step_with(self.side(), None, Some(self.output_tokens), None);
            }
        }
    }

    /// The side chat the run answers, when it does one (WO-078).
    fn side(&self) -> Option<&str> {
        let main = crate::api_ops::LOCAL_CHAT;
        self.chat_id.as_deref().filter(|chat| *chat != main)
    }

    /// The tokens the run's model has written so far: none before any.
    fn tokens(&self) -> Option<u64> {
        (self.output_tokens > 0).then_some(self.output_tokens)
    }

    /// The trail, asking whether the model is loaded with `loaded`.
    #[cfg(test)]
    pub(crate) const fn asking_loaded(mut self, loaded: fn(&str, &str) -> Option<bool>) -> Self {
        self.loaded = loaded;
        self
    }

    /// Tells the owner's app that a chat run took `count` more of their
    /// messages into the task it is on, when it took any: its answer is
    /// for those too, and no run is started for them.
    pub fn joined(&self, count: usize) {
        let Ok(count) = u32::try_from(count) else {
            return;
        };
        if !self.chat || count == 0 {
            return;
        }
        if let Some(app) = &self.app {
            app.joined(self.side(), count);
        }
    }

    /// The trail, of a chat run when `chat` is set: answering the owner.
    #[must_use]
    pub const fn of_chat(mut self, chat: bool) -> Self {
        self.chat = chat;
        self
    }

    /// The trail of a run answering the chat `chat` (WO-056): its summary
    /// names it, so the meter shows the chat in view.
    #[must_use]
    pub fn in_chat(mut self, chat: Option<String>) -> Self {
        self.chat_id = chat;
        self
    }

    /// The trail, measuring prompts against the model's declared context
    /// window, `window`, when there is one.
    #[must_use]
    pub const fn with_window(mut self, window: Option<u32>) -> Self {
        self.context_window = window;
        self
    }

    /// The trail, asking the server at `endpoint` the window it gives
    /// the model `name` when the session ends, after its model calls
    /// ([`crate::model_window`]): the window the server says is the one
    /// it keeps to, so it's used over the declared one.
    #[must_use]
    pub fn asking(mut self, endpoint: Option<&str>, name: Option<&str>) -> Self {
        self.model = endpoint
            .zip(name)
            .map(|(endpoint, name)| (endpoint.to_owned(), name.to_owned()));
        self
    }

    /// The trail, `on` when it's a run's: the server it's [`Self::asking`]
    /// is asked for that model alone ([`Self::other_model`]).
    #[must_use]
    pub fn own_model(mut self, on: bool) -> Self {
        self.own_model = self.model.clone().filter(|_| on);
        self
    }

    /// Whether `request` asks the run's model's server for a model that
    /// isn't the run's: its agent asks for its own alone, the one its
    /// owner chose and knows the price of.
    #[must_use]
    pub fn other_model(&self, request: &hatchling_egress::EgressRequest) -> bool {
        let Some((endpoint, name)) = &self.own_model else {
            return false;
        };
        request.method == "POST"
            && crate::model_choice::destination(endpoint).as_ref() == Some(&request.destination)
            && serde_json::from_slice::<serde_json::Value>(&request.body)
                .ok()
                .as_ref()
                .and_then(|body| body.get("model")?.as_str())
                != Some(name)
    }

    /// The trail, its model asked with `reasoning` (WO-061).
    #[must_use]
    pub const fn thinking(mut self, reasoning: hatchling_core::ModelReasoning) -> Self {
        self.thinking = reasoning;
        self
    }

    /// The trail, its model spoken to in `api` (WO-066).
    #[must_use]
    pub const fn speaking(mut self, api: hatchling_core::ModelApi) -> Self {
        self.api = api;
        self
    }

    /// The trail, reading the computer's memory with `memory`.
    #[cfg(test)]
    pub(crate) const fn reading_memory(mut self, memory: fn() -> Option<(u64, u64)>) -> Self {
        self.memory = memory;
        self
    }

    /// Asks the model's server the window it gives the model, and how
    /// much of it is on the GPU, and reads the computer's memory, after
    /// the session's model calls: with none, the model may not be
    /// loaded, and the question isn't worth a connection.
    fn learn_window(&mut self) {
        if self.model_calls == 0 {
            return;
        }
        self.memory_low = (self.memory)()
            .is_some_and(|(available, total)| crate::model_window::memory_low(available, total));
        let Some((endpoint, name)) = &self.model else {
            return;
        };
        if let Some(loaded) = crate::model_window::learned(endpoint, name) {
            if let Some(window) = loaded.window {
                self.context_window = Some(window);
            }
            self.model_on_cpu = Some(loaded.on_cpu());
        }
    }

    /// The trail, counting model calls in the usage directory `usage`,
    /// and checking the owner's limits kept there ([`crate::usage`]).
    #[must_use]
    pub fn counting_in(mut self, usage: &Path) -> Self {
        usage.clone_into(&mut self.usage);
        self
    }

    /// Holds the session's model calls to `budget` input tokens, summed
    /// (WO-051): [`over_budget`](Self::over_budget) says when they've
    /// reached it.
    #[must_use]
    pub const fn with_budget(mut self, budget: Option<u64>) -> Self {
        self.budget = budget;
        self
    }

    /// Counts a token the run's own model reads from its provider's cache as
    /// `share` of one toward that budget (#1583): what the broker took from
    /// its own price list as it launched the run.
    #[must_use]
    pub const fn with_cached_share(mut self, share: CachedShare) -> Self {
        self.cached_share = share;
        self
    }

    /// Whether the session's model calls have reached its budget: the
    /// next is refused. The call that crossed it finished, as the call
    /// that crosses an owner's limit does. A refusal is counted.
    pub fn over_budget(&mut self) -> Option<u64> {
        let budget = self.budget.filter(|budget| self.spent >= *budget)?;
        self.model_calls_refused = self.model_calls_refused.saturating_add(1);
        Some(budget)
    }

    /// Whether the owner's usage limits let `request`, a counted call
    /// about to go at `now` (Unix seconds), to a provider that charges when
    /// `paid`, go ([`crate::usage::admit`]): its estimate is held against
    /// them until what's returned is dropped, once it's counted. Or why
    /// they hold it back: it's refused, and noted as a model call refused
    /// when it's a `model_call` (an embedding isn't one). `price` is the
    /// most its model costs, when that's known ([`crate::offered_prices`]).
    ///
    /// # Errors
    ///
    /// Why it's held back.
    pub fn admit(
        &mut self,
        request: &hatchling_egress::EgressRequest,
        now: i64,
        paid: bool,
        model_call: bool,
        price: Option<crate::prices::Offered>,
    ) -> Result<crate::usage::Admitted, crate::usage::Held> {
        let estimate = crate::usage::Sent::of(
            &request.destination,
            &request.method,
            &request.path,
            &request.body,
        )
        .map(|sent| sent.priced_at(price).estimate(now))
        .unwrap_or_default();
        crate::usage::admit(&self.usage, now, paid, &estimate).inspect_err(|_| {
            if model_call {
                self.model_calls_refused = self.model_calls_refused.saturating_add(1);
            }
        })
    }

    /// Counts `request`, sent whole and then cut off or failed before its
    /// answer came whole, at `at`: a counted call is kept in the owner's
    /// usage, as what it sent and the `events` its stream got to (WO-066),
    /// priced when its provider charges. A model call's tokens are the
    /// run's too, held to its budget: a run whose calls keep breaking off
    /// isn't let run on unheld. Its estimate isn't the run's largest prompt.
    /// `run_ended` says it was dropped because its run ended, `ask` is asked
    /// what it cost, and `price` is the most its model costs
    /// ([`crate::usage::count_cut`]).
    pub fn cut_off(
        &mut self,
        request: &hatchling_egress::EgressRequest,
        events: u64,
        at: i64,
        run_ended: bool,
        ask: &dyn Fn() -> Option<crate::prices::Told>,
        price: Option<crate::prices::Offered>,
    ) {
        if let Some((input, output)) =
            crate::usage::count_cut(&self.usage, request, events, at, run_ended, ask, price)
        {
            self.model_calls = self.model_calls.saturating_add(1);
            self.input_tokens = self.input_tokens.saturating_add(input);
            // Nobody says what of it came from the cache: in full.
            self.spent = self.spent.saturating_add(input);
            self.output_tokens = self.output_tokens.saturating_add(output);
        }
    }

    /// Counts `request`'s answer `response`, at `at` (Unix seconds): a
    /// model call answered is the owner's usage, and the session's.
    pub fn count(
        &mut self,
        request: &hatchling_egress::EgressRequest,
        response: &hatchling_egress::EgressResponse,
        at: i64,
    ) {
        self.count_asking(request, response, at, &|_| None);
    }

    /// As [`Self::count`], asking `ask` what a call cost when its reply
    /// doesn't say ([`crate::usage::count_asking`]).
    pub fn count_asking(
        &mut self,
        request: &hatchling_egress::EgressRequest,
        response: &hatchling_egress::EgressResponse,
        at: i64,
        ask: &dyn Fn(&str) -> Option<crate::prices::Told>,
    ) {
        // A capability probe its model passed, as the broker forwarded it
        // and the model answered: the next run needn't ask (WO-061).
        if let Some(model) = self.model.as_ref().and_then(|(endpoint, name)| {
            crate::probe_memory::Model::of(endpoint, name, self.thinking, self.api)
        }) {
            crate::probe_memory::note(&model, request, response, at);
        }
        // What its server says it wrote, against its events (#961).
        if (200..300).contains(&response.status) {
            if let Some((own, (tokens, events))) = self
                .own_call(request)
                .zip(crate::usage::stated_in_stream(&response.body))
            {
                crate::event_tokens::learn(&own, tokens, events);
            }
        }
        let counted = crate::usage::count_asking(&self.usage, request, response, at, ask);
        if let Some((input, output)) = counted {
            // The largest prompt yet: what filled it, from the request the
            // broker forwarded, never from the cell's word (WO-056). One it
            // can't read has no parts: a smaller call's aren't its.
            if let Some(read) = input
                .map(|input| input.all)
                .filter(|read| *read >= self.peak_input_tokens)
            {
                self.peak_parts = crate::prompt_parts::measure(&request.path, &request.body)
                    .map(|bytes| crate::prompt_parts::split(read, bytes));
            }
            // The share is its own model's price: any other call is in full.
            let share = if self.own_call(request).is_some() {
                self.cached_share
            } else {
                CachedShare::FULL
            };
            self.read_and_wrote(input, output, share);
            // Thinking turned off after a call that thought is the agent's
            // fallback, not the owner's setting (#876).
            if asked_thinking_off(&request.body) {
                self.thinking_off = self.thinking_off.saturating_add(u32::from(self.thought));
            } else {
                self.thought = true;
            }
            // A chat's app is told what its model has written so far, and
            // that it's no longer loading (#775): a reply follows the
            // model's step, so the step told is the model's.
            if self.chat {
                if let Some(app) = &self.app {
                    // An estimate told is replaced even by a count of none.
                    let tokens = if self.estimated.replace(false) {
                        Some(self.output_tokens)
                    } else {
                        self.tokens()
                    };
                    app.step_with(self.side(), None, tokens, None);
                }
            }
        }
        // An answer that counted nothing (not a success, or no reply a
        // count reads) takes back an estimate told of it.
        self.settle();
        if response.status == 429 && crate::usage::is_model_call(&request.method, &request.path) {
            self.turned_away();
        }
    }

    /// Tells a chat's app that its model's server has too many requests:
    /// the run may wait and ask again (#1066). Whatever it does next is a
    /// new step, so it's told.
    fn turned_away(&mut self) {
        if self.chat {
            if let Some(app) = &self.app {
                app.busy(self.side(), self.tokens());
            }
            self.step = None;
        }
    }

    /// What the session spent on its model so far (WO-053).
    #[must_use]
    pub const fn spend(&self) -> hatchling_core::run_record::Spend {
        hatchling_core::run_record::Spend {
            model_calls: self.model_calls,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
        }
    }

    /// Notes the skills `response` tells the session of (WO-069), by name,
    /// each once, at most [`crate::conversation_taint::MAX_TOLD`], and how
    /// many of the owner's earlier messages it gives (WO-081), and of the
    /// answers to them (#1494): never which.
    pub fn told(&mut self, response: &SessionResponse) {
        if let SessionResponse::Memory(MemoryResult::Recalled {
            said: Some(found), ..
        }) = response
        {
            let given = found.own.len() + found.pasted.len();
            self.said = self
                .said
                .saturating_add(u32::try_from(given).unwrap_or(u32::MAX));
            let answers = u32::try_from(found.answered.len()).unwrap_or(u32::MAX);
            self.answers = self.answers.saturating_add(answers);
        }
        let SessionResponse::Skill(SkillResult::Listed { skills, .. }) = response else {
            return;
        };
        for skill in skills {
            if self.skills.len() < crate::conversation_taint::MAX_TOLD
                && !self.skills.contains(&skill.name)
            {
                self.skills.push(skill.name.clone());
            }
        }
    }

    /// Notes that it was given something of each of `chats`, which its own
    /// chat only reads: each as the setting names it
    /// ([`crate::chat_picks::Reads::found`]).
    pub fn looked_in(&mut self, chats: &std::collections::BTreeSet<String>) {
        self.looked_in.extend(chats.iter().cloned());
    }

    /// Notes that it was given pieces of answers of `chats`, each as the setting
    /// names it ([`crate::chat_picks::Reads::answered`]).
    pub fn answered_in(&mut self, chats: &std::collections::BTreeSet<String>) {
        self.answered_in.extend(chats.iter().cloned());
    }

    /// Notes a use of `tool`, the tool a request used ([`tool_of`]), if
    /// it used one, answered with `response`: by how it ended. A model
    /// call is noted apart ([`Self::model_call`]).
    pub fn note(&mut self, tool: Option<ToolUse>, response: &SessionResponse) {
        let Some(tool) = tool else {
            return;
        };
        let ending = ending_of(response);
        if ending != Ending::Refused && !only_reads(tool) {
            if let Some(run) = &self.run {
                run.acts();
            }
        }
        let at = if let Some(at) = self.tools.iter().position(|tally| tally.tool == tool) {
            at
        } else {
            self.tools.push(ToolTally {
                tool,
                done: 0,
                asked: 0,
                refused: 0,
                failed: 0,
            });
            self.tools.len() - 1
        };
        let Some(tally) = self.tools.get_mut(at) else {
            return;
        };
        let count = match ending {
            Ending::Done => &mut tally.done,
            Ending::Asked => &mut tally.asked,
            Ending::Refused => &mut tally.refused,
            Ending::Failed => &mut tally.failed,
        };
        *count = count.saturating_add(1);
        if matches!(ending, Ending::Refused | Ending::Failed) {
            self.why(tool, response);
        }
    }

    /// Keeps why a use of `tool` answered with `response` was refused or
    /// failed, when the broker has words for it ([`said_of`]): each reason
    /// once per tool, at most [`MAX_REFUSALS`].
    fn why(&mut self, tool: ToolUse, response: &SessionResponse) {
        let Some(reason) = said_of(response) else {
            return;
        };
        let refusal = ToolRefusal { tool, reason };
        if self.refusals.len() < MAX_REFUSALS && !self.refusals.contains(&refusal) {
            self.refusals.push(refusal);
        }
    }

    /// Notes a model call answered, with the tokens it read and wrote as
    /// its server reported them, each counted in full.
    pub fn model_call(&mut self, input: Option<u64>, output: Option<u64>) {
        self.read_and_wrote(input.map(InputTokens::in_full), output, CachedShare::FULL);
    }

    /// Notes a model call answered: all it read is the owner's to see, and
    /// what came from the cache counts toward the budget at `share` (#1583).
    fn read_and_wrote(
        &mut self,
        input: Option<InputTokens>,
        output: Option<u64>,
        share: CachedShare,
    ) {
        let input = input.unwrap_or_default();
        self.model_calls = self.model_calls.saturating_add(1);
        self.peak_input_tokens = self.peak_input_tokens.max(input.all);
        self.input_tokens = self.input_tokens.saturating_add(input.all);
        self.spent = self.spent.saturating_add(share.counts(input));
        self.output_tokens = self.output_tokens.saturating_add(output.unwrap_or(0));
    }

    /// What the session did outside itself, as its record counts it: said
    /// in its summary.
    pub const fn did(&mut self, did: hatchling_core::run_record::Did) {
        self.did = did;
    }

    /// The summary, if the session did anything to summarize.
    #[must_use]
    pub fn summary(&self) -> Option<SubagentEvent> {
        (!self.tools.is_empty() || self.model_calls > 0 || self.model_calls_refused > 0).then(
            || SubagentEvent::RunSummary {
                cell_id: self.cell_id.clone(),
                chat: self.chat,
                tools: self.tools.clone(),
                skills: self.skills.clone(),
                refusals: self.refusals.clone(),
                model_calls: self.model_calls,
                model_calls_refused: self.model_calls_refused,
                peak_input_tokens: self.peak_input_tokens,
                output_tokens: self.output_tokens,
                thinking_off: self.thinking_off,
                said: self.said,
                answers: self.answers,
                answered_in: self.answered_in.iter().cloned().collect(),
                did: self.did,
                context_window: self.context_window,
                model_on_cpu: self.model_on_cpu,
                memory_low: self.memory_low,
                model: self.model.as_ref().map(|(_, name)| name.clone()),
                chat_id: self.chat_id.clone(),
                context_parts: self.peak_parts.map(Box::new),
                looked_in: self.looked_in.iter().cloned().collect(),
            },
        )
    }
}

impl Drop for Trail {
    /// The session ended, however it ended: its summary is written.
    fn drop(&mut self) {
        self.learn_window();
        let Some(kind) = self.summary() else {
            return;
        };
        let event = ActivityEvent {
            event_id: format!("{}:summary", self.run_id),
            ts: hatchling_scheduler::Timestamp::now().to_string(),
            run_id: self.run_id.clone(),
            kind,
        };
        crate::subagent_ops::record(self.log.as_deref(), &event, "run summary");
    }
}

/// Whether a model request asks for its model's thinking off: its
/// `reasoning` says `enabled: false` or `effort: "none"`, as Hatchling's
/// model client writes it (#876).
fn asked_thinking_off(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|body| body.get("reasoning").cloned())
        .is_some_and(|reasoning| {
            reasoning.get("enabled") == Some(&serde_json::Value::Bool(false))
                || reasoning.get("effort").and_then(serde_json::Value::as_str) == Some("none")
        })
}

/// Where a session's activity goes: the store's activity log when
/// scheduling is on, and a run's, through its follow-up scope, since a
/// run's own scheduling is off; none otherwise.
#[must_use]
pub fn activity_log(config: &crate::Config) -> Option<PathBuf> {
    if config.scheduler.enabled() {
        return Some(config.scheduler.activity_log());
    }
    config
        .scheduler
        .followup
        .as_ref()
        .map(|followup| followup.root.as_path())
        .filter(|root| !root.as_os_str().is_empty())
        .map(|root: &Path| root.with_extension("activity"))
}

/// Whether every use of `tool` leaves things as they were, so a run that
/// used no other can be started over (#1444). Reading a message takes it from
/// those waiting, so that isn't one.
const fn only_reads(tool: ToolUse) -> bool {
    matches!(
        tool,
        ToolUse::GoalsRead
            | ToolUse::MemoryRecall
            | ToolUse::ScheduleRead
            | ToolUse::WebSearch
            | ToolUse::WebPage
    )
}

/// The tool `request` uses, if it's one: a model call, the egress's
/// plumbing, and listing the owner's skills aren't.
#[must_use]
pub fn tool_of(request: &SessionRequest) -> Option<ToolUse> {
    Some(match request {
        SessionRequest::Egress(EgressOp::Egress { method, path, .. }) => {
            if crate::usage::is_model_call(method, path) {
                return None;
            }
            ToolUse::Network
        }
        // Asking after the owner's further messages is no tool's use. Nor
        // is listing the skills the owner enabled, as every run does when
        // it starts (#1078): reading one, or running one, is. A list that
        // names one marks the run's site cards, and its descriptions are
        // held (WO-069, `conversation_taint::listed`).
        SessionRequest::Egress(_)
        | SessionRequest::Chat(_)
        | SessionRequest::Skill(SkillOp::List) => return None,
        SessionRequest::Channel(ChannelOp::Send { .. }) => ToolUse::MessageSend,
        SessionRequest::Channel(_) => ToolUse::MessageRead,
        SessionRequest::Memory(MemoryOp::Propose { .. }) => ToolUse::MemoryPropose,
        // Each op by name, so a new one is placed here on purpose: a read
        // told as a write misstates what the agent did (#749).
        SessionRequest::Memory(
            MemoryOp::Recall { .. }
            | MemoryOp::RecallByTag { .. }
            | MemoryOp::RecallBudgeted { .. }
            | MemoryOp::ContextRead { .. },
        )
        | SessionRequest::Query(QueryOp::Memory { .. }) => ToolUse::MemoryRecall,
        SessionRequest::Memory(
            MemoryOp::Write { .. }
            | MemoryOp::Remove { .. }
            | MemoryOp::ContextAppend { .. }
            | MemoryOp::Forget { .. },
        ) => ToolUse::MemoryWrite,
        SessionRequest::Skill(SkillOp::Read { .. } | SkillOp::Invoke { .. }) => ToolUse::Skill,
        SessionRequest::Goals(_) => ToolUse::GoalsWrite,
        SessionRequest::Query(_) => ToolUse::GoalsRead,
        SessionRequest::Schedule(ScheduleOp::Propose { .. }) => ToolUse::SchedulePropose,
        SessionRequest::Schedule(
            ScheduleOp::List { .. }
            | ScheduleOp::ListParked { .. }
            | ScheduleOp::ListHeldHooks { .. },
        ) => ToolUse::ScheduleRead,
        SessionRequest::Schedule(_) => ToolUse::ScheduleWrite,
        SessionRequest::Hook(_) => ToolUse::Hook,
        SessionRequest::Artifact(_) => ToolUse::Artifact,
        SessionRequest::Space(_) => ToolUse::Space,
        SessionRequest::Subagent(_) => ToolUse::Subagent,
        SessionRequest::Web(WebOp::Search { .. }) => ToolUse::WebSearch,
        SessionRequest::Web(_) => ToolUse::WebPage,
        SessionRequest::Browser(_) => ToolUse::Browser,
        SessionRequest::Suggest(_) => ToolUse::IdeaSuggest,
        SessionRequest::Room(_) => ToolUse::Room,
    })
}

/// Why a use answered with `response` was refused or failed, in the
/// broker's own words (#834).
///
/// Never what the call carried, and within [`MAX_REFUSAL_BYTES`]. None
/// when it has none to give: [`crate::refusal_words`] lists whose are said.
#[must_use]
pub fn said_of(response: &SessionResponse) -> Option<String> {
    let said = if let SessionResponse::Memory(result) = response {
        crate::memory_keep::said_of(result)?
    } else {
        crate::refusal_words::of(response)?.into()
    };
    // The last character's end within the bound: a bounded scan, never a
    // search back that could run on.
    let end = said
        .char_indices()
        .map(|(at, c)| at.saturating_add(c.len_utf8()))
        .take_while(|end| *end <= MAX_REFUSAL_BYTES)
        .last()
        .unwrap_or(0);
    said.get(..end).map(str::to_owned)
}

/// How the use `response` answers ended.
pub(crate) fn ending_of(response: &SessionResponse) -> Ending {
    match response {
        SessionResponse::Egress(result) => egress_ending(result),
        SessionResponse::Channel(result) => channel_ending(result),
        SessionResponse::Memory(result) => memory_ending(result),
        SessionResponse::Skill(result) => skill_ending(result),
        SessionResponse::Goals(result) => goals_ending(result),
        SessionResponse::Query(result) => query_ending(result),
        SessionResponse::Schedule(result) => schedule_ending(result),
        SessionResponse::Hook(result) => hook_ending(result),
        SessionResponse::Artifact(result) => artifact_ending(result),
        SessionResponse::Space(result) => space_ending(result),
        SessionResponse::Subagent(result) => subagent_ending(result),
        SessionResponse::Web(result) => web_ending(result),
        SessionResponse::Browser(result) => browser_ending(result),
        SessionResponse::Suggest(result) => suggest_ending(result),
        SessionResponse::Room(result) => room_ending(result),
        SessionResponse::Chat(_) => Ending::Done,
    }
}

/// How a use answered with `result` ended.
const fn egress_ending(result: &EgressResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        EgressResult::Denied => Refused,
        EgressResult::EgressError => Failed,
        EgressResult::Surrogate { .. }
        | EgressResult::Ok { .. }
        | EgressResult::Staged { .. }
        | EgressResult::Part { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn channel_ending(result: &ChannelResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        ChannelResult::Denied | ChannelResult::Redacted { .. } => Refused,
        ChannelResult::ChannelError => Failed,
        ChannelResult::Message { .. }
        | ChannelResult::NoMessage
        | ChannelResult::Sent
        | ChannelResult::Accounts { .. }
        | ChannelResult::UnknownAccount => Done,
    }
}

/// How a use answered with `result` ended.
const fn memory_ending(result: &MemoryResult) -> Ending {
    use Ending::{Asked, Done, Failed, Refused};
    match result {
        MemoryResult::Proposed => Asked,
        MemoryResult::Denied | MemoryResult::Unasked { .. } => Refused,
        MemoryResult::MemoryError => Failed,
        MemoryResult::Kept { .. }
        | MemoryResult::Forgotten
        | MemoryResult::ForgottenHere { .. }
        | MemoryResult::Stored
        | MemoryResult::Item { .. }
        | MemoryResult::Items { .. }
        | MemoryResult::NotFound
        | MemoryResult::Removed { .. }
        | MemoryResult::ContextAppended
        | MemoryResult::ContextEntries { .. }
        | MemoryResult::Recalled { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn skill_ending(result: &SkillResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        SkillResult::UnknownSkill
        | SkillResult::CapabilityDenied
        | SkillResult::NoSuchFile
        | SkillResult::TooLarge { .. }
        | SkillResult::NotText => Refused,
        SkillResult::SkillError => Failed,
        SkillResult::Output { .. } | SkillResult::Listed { .. } | SkillResult::Text { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn goals_ending(result: &GoalsResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        GoalsResult::Rejected | GoalsResult::LimitReached | GoalsResult::Denied => Refused,
        GoalsResult::GoalsError => Failed,
        GoalsResult::GoalCreated { .. }
        | GoalsResult::GoalChanged
        | GoalsResult::GoalNotFound
        | GoalsResult::GoalAlreadyClosed
        | GoalsResult::TrackingAppended { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn query_ending(result: &QueryResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        QueryResult::Denied => Refused,
        QueryResult::QueryError => Failed,
        QueryResult::Items { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn schedule_ending(result: &ScheduleResult) -> Ending {
    use Ending::{Asked, Done, Failed, Refused};
    match result {
        ScheduleResult::Proposed { .. } => Asked,
        ScheduleResult::Refused { .. }
        | ScheduleResult::Denied
        | ScheduleResult::Unasked { .. } => Refused,
        ScheduleResult::ScheduleError => Failed,
        ScheduleResult::Created { .. }
        | ScheduleResult::Cancelled
        | ScheduleResult::NotFound
        | ScheduleResult::Listed { .. }
        | ScheduleResult::Resolved
        | ScheduleResult::Retried
        | ScheduleResult::Parked { .. }
        | ScheduleResult::HeldHooks { .. }
        | ScheduleResult::Dismissed
        | ScheduleResult::KeepsRunning { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn hook_ending(result: &HookResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        HookResult::Refused { .. } | HookResult::Denied => Refused,
        HookResult::HookError => Failed,
        HookResult::Created { .. } | HookResult::Cancelled | HookResult::NotFound => Done,
    }
}

/// How a use answered with `result` ended.
const fn artifact_ending(result: &ArtifactResult) -> Ending {
    use Ending::{Asked, Done, Failed, Refused};
    match result {
        ArtifactResult::ActivationProposed { .. } => Asked,
        ArtifactResult::Refused { .. }
        | ArtifactResult::ApprovalRefused { .. }
        | ArtifactResult::IdeaRefused { .. }
        | ArtifactResult::Denied => Refused,
        ArtifactResult::BuildFailed { .. } | ArtifactResult::ArtifactError => Failed,
        ArtifactResult::Built { .. }
        | ArtifactResult::Delivered { .. }
        | ArtifactResult::Described { .. }
        | ArtifactResult::UnknownBuild
        | ArtifactResult::IdeaSaved { .. }
        | ArtifactResult::Ideas { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn space_ending(result: &SpaceResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        SpaceResult::Refused { .. } | SpaceResult::Denied => Refused,
        SpaceResult::SpaceError => Failed,
        SpaceResult::Created { .. }
        | SpaceResult::Admitted { .. }
        | SpaceResult::Stored
        | SpaceResult::Value { .. }
        | SpaceResult::Removed
        | SpaceResult::TaskAdded { .. }
        | SpaceResult::TaskQueued { .. }
        | SpaceResult::PairingCode { .. }
        | SpaceResult::Changes { .. }
        | SpaceResult::Pushed { .. }
        | SpaceResult::ConflictLog { .. }
        | SpaceResult::MediaStored { .. }
        | SpaceResult::Media { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn subagent_ending(result: &SubagentResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        SubagentResult::Refused { .. } => Refused,
        SubagentResult::SubagentError => Failed,
        SubagentResult::Spawned { .. } | SubagentResult::Report(_) => Done,
    }
}

/// How a use answered with `result` ended.
fn web_ending(result: &WebResult) -> Ending {
    use Ending::{Asked, Done, Failed, Refused};
    match result {
        WebResult::Refused { reason } if crate::web_ops::says_over(reason) => Failed,
        WebResult::Waiting { .. } => Asked,
        WebResult::Denied { .. }
        | WebResult::Expired { .. }
        | WebResult::Unasked { .. }
        | WebResult::Refused { .. }
        | WebResult::Off => Refused,
        WebResult::Page { .. } | WebResult::Results { .. } | WebResult::Redirect { .. } => Done,
    }
}

/// How a use answered with `result` ended.
fn browser_ending(result: &BrowserResult) -> Ending {
    use Ending::{Asked, Done, Failed, Refused};
    match result {
        BrowserResult::Refused { reason } if crate::web_ops::says_over(reason) => Failed,
        BrowserResult::Waiting { .. } | BrowserResult::CodeWaiting { .. } => Asked,
        BrowserResult::Denied { .. }
        | BrowserResult::Expired { .. }
        | BrowserResult::Unasked { .. }
        | BrowserResult::Refused { .. }
        | BrowserResult::Off
        | BrowserResult::CodeDeclined
        | BrowserResult::CodeExpired => Refused,
        BrowserResult::Failed { .. } => Failed,
        BrowserResult::Page { .. }
        | BrowserResult::Allowed { .. }
        | BrowserResult::Closed
        | BrowserResult::Stopped
        | BrowserResult::OwnerDriving
        | BrowserResult::HandedBack { .. } => Done,
    }
}

/// How a use answered with `result` ended.
const fn suggest_ending(result: &SuggestResult) -> Ending {
    use Ending::{Done, Refused};
    match result {
        SuggestResult::Unasked { .. } => Refused,
        SuggestResult::Suggested => Done,
    }
}

/// How a use answered with `result` ended. A command that ran is done,
/// however it came out: its exit is the agent's to read. So is a page of
/// a file that was read, and a search that was made, whatever it found;
/// a file that couldn't be read and a search that couldn't be made are
/// failures.
const fn room_ending(result: &RoomResult) -> Ending {
    use Ending::{Done, Failed, Refused};
    match result {
        RoomResult::Ended { .. }
        | RoomResult::Running { .. }
        | RoomResult::Page { .. }
        | RoomResult::Found { .. }
        | RoomResult::Wrote { .. }
        | RoomResult::Edited { .. }
        | RoomResult::HandedOver { .. }
        | RoomResult::FolderHandedOver { .. } => Done,
        RoomResult::Refused { .. } | RoomResult::Unknown { .. } => Refused,
        RoomResult::Lost { .. }
        | RoomResult::Failed { .. }
        | RoomResult::NoPage { .. }
        | RoomResult::NoSearch { .. }
        | RoomResult::NoChange { .. }
        | RoomResult::NotHandedOver { .. } => Failed,
    }
}

#[cfg(test)]
mod tests {
    use hatchling_core::{GoalsOp, RoomOp, SuggestOp, SuggestionArea, WebOp};

    use super::*;

    fn s(text: &str) -> String {
        String::from(text)
    }

    fn egress(method: &str, path: &str) -> SessionRequest {
        SessionRequest::Egress(EgressOp::Egress {
            method: s(method),
            destination: s("localhost:11434"),
            path: s(path),
            headers: Vec::new(),
            body_b64: String::new(),
            surrogate_b64: String::new(),
            staged: 0,
        })
    }

    /// A tool is named by what it does, whatever it carried; a model call
    /// and the egress's plumbing aren't tools.
    #[test]
    fn each_request_is_the_tool_it_uses() {
        let cases = [
            (
                SessionRequest::Query(QueryOp::Goals {
                    status: s("open"),
                    updated_since_secs: None,
                    after: None,
                }),
                Some(ToolUse::GoalsRead),
            ),
            (
                SessionRequest::Goals(GoalsOp::GoalClose {
                    id: s("g1"),
                    outcome: s("reached"),
                }),
                Some(ToolUse::GoalsWrite),
            ),
            (
                SessionRequest::Memory(MemoryOp::Recall {
                    scope: s("user"),
                    id: s("m1"),
                }),
                Some(ToolUse::MemoryRecall),
            ),
            (
                SessionRequest::Memory(MemoryOp::Propose {
                    content: s("likes tea"),
                    memory_kind: None,
                    why: None,
                    how_to_apply: None,
                    description: None,
                    check_by: None,
                    absence: false,
                    supersedes: None,
                }),
                Some(ToolUse::MemoryPropose),
            ),
            (
                SessionRequest::Schedule(ScheduleOp::List { after: None }),
                Some(ToolUse::ScheduleRead),
            ),
            (
                SessionRequest::Web(WebOp::Search { query: s("q") }),
                Some(ToolUse::WebSearch),
            ),
            (
                SessionRequest::Web(WebOp::Fetch {
                    url: s("https://example.com"),
                    reason: s("r"),
                }),
                Some(ToolUse::WebPage),
            ),
            (
                SessionRequest::Channel(ChannelOp::Send {
                    channel: s("local"),
                    text: s("hi"),
                    state_changing: false,
                    approval: None,
                    account: None,
                }),
                Some(ToolUse::MessageSend),
            ),
            (
                SessionRequest::Channel(ChannelOp::Receive {
                    channel: s("local"),
                    account: None,
                }),
                Some(ToolUse::MessageRead),
            ),
            (
                SessionRequest::Suggest(SuggestOp::Suggest {
                    title: s("t"),
                    summary: s("s"),
                    why: s("w"),
                    area: SuggestionArea::Learning,
                    needs: Vec::new(),
                    from: hatchling_core::SuggestedFrom::Goal(s("g")),
                }),
                Some(ToolUse::IdeaSuggest),
            ),
            (
                SessionRequest::Room(RoomOp::Stop { job: s("j") }),
                Some(ToolUse::Room),
            ),
            (egress("GET", "/v1/models"), Some(ToolUse::Network)),
            (egress("POST", "/v1/chat/completions"), None),
            (SessionRequest::Egress(EgressOp::Read {}), None),
        ];
        for (request, tool) in cases {
            assert_eq!(tool_of(&request), tool, "{request:?}");
        }
    }

    /// #1078: listing the skills, as every run does when it starts, is no
    /// skill's use; reading one, or running one, is.
    /// WO-069: the skills a session was told of are named in its summary,
    /// each once, at most `MAX_TOLD`, never their descriptions' words.
    #[test]
    fn the_skills_told_of_are_named_and_not_described() {
        let entry = |name: &str| hatchling_core::SkillEntry {
            name: name.to_owned(),
            version: s("1"),
            description: s("Use when the owner's Quillmere ledger comes up."),
            playbook: false,
            capabilities: Vec::new(),
            files: false,
        };
        let listed = |names: &[&str]| {
            SessionResponse::Skill(SkillResult::Listed {
                skills: names.iter().map(|name| entry(name)).collect(),
                more: 0,
            })
        };
        let mut trail = Trail::new(None, "run", "cell");
        trail.told(&listed(&["ledger", "trains"]));
        trail.told(&listed(&["trains", "notes"]));
        trail.told(&SessionResponse::Skill(SkillResult::SkillError));
        trail.model_call(Some(10), Some(1));
        let summary = trail.summary();
        let Some(SubagentEvent::RunSummary { skills, .. }) = &summary else {
            unreachable!("no summary");
        };
        assert_eq!(*skills, ["ledger", "trains", "notes"]);
        let json = serde_json::to_string(&summary).unwrap();
        assert!(!json.contains("Quillmere"), "{json}");
        let many: Vec<String> = (0..=crate::conversation_taint::MAX_TOLD)
            .map(|at| format!("skill-{at}"))
            .collect();
        let names: Vec<&str> = many.iter().map(String::as_str).collect();
        let mut full = Trail::new(None, "run", "cell");
        full.told(&listed(&names));
        full.model_call(Some(10), Some(1));
        let Some(SubagentEvent::RunSummary { skills, .. }) = full.summary() else {
            unreachable!("no summary");
        };
        assert_eq!(skills.len(), crate::conversation_taint::MAX_TOLD);
    }

    /// WO-081: a run's record says how many of the owner's earlier messages
    /// its searches gave it, and none of what they say.
    #[test]
    fn a_runs_record_counts_the_owners_messages_it_was_given() {
        let hit = |id: &str| hatchling_core::SaidHit {
            id: id.to_owned(),
            day: String::from("24 December, today"),
            elsewhere: false,
            from: None,
            text: String::from("Quillmere"),
        };
        let recalled = |said| {
            SessionResponse::Memory(MemoryResult::Recalled {
                index_json: Vec::new(),
                items_json: Vec::new(),
                left_out: 0,
                waiting_json: Vec::new(),
                subjects_json: Vec::new(),
                said,
                from: Vec::new(),
            })
        };
        let mut trail = Trail::new(None, "run", "cell");
        trail.told(&recalled(None));
        trail.told(&recalled(Some(hatchling_core::SaidFound {
            own: vec![hit("said/1"), hit("said/2")],
            pasted: vec![hit("said/3")],
            ..hatchling_core::SaidFound::default()
        })));
        trail.told(&recalled(Some(hatchling_core::SaidFound {
            own: vec![hit("said/1")],
            answered: vec![hatchling_core::SaidAnswer {
                to: String::from("said/1"),
                text: String::from("Quillmere"),
            }],
            ..hatchling_core::SaidFound::default()
        })));
        trail.model_call(Some(10), Some(1));
        let summary = trail.summary();
        let Some(SubagentEvent::RunSummary { said, answers, .. }) = &summary else {
            unreachable!("no summary");
        };
        assert_eq!((*said, *answers), (4, 1));
        let json = serde_json::to_string(&summary).unwrap();
        assert!(!json.contains("Quillmere") && !json.contains("said/"));
    }

    #[test]
    fn listing_the_skills_is_no_skills_use() {
        for (request, tool) in [
            (SessionRequest::Skill(SkillOp::List), None),
            (
                SessionRequest::Skill(SkillOp::Read {
                    skill: s("notes"),
                    path: None,
                }),
                Some(ToolUse::Skill),
            ),
            (
                SessionRequest::Skill(SkillOp::Invoke {
                    skill: s("notes@1"),
                    capability: s("text.read").try_into().unwrap(),
                    input: String::new(),
                }),
                Some(ToolUse::Skill),
            ),
        ] {
            assert_eq!(tool_of(&request), tool, "{request:?}");
        }
    }

    /// Every memory op is told as a read or a write by what it does: a
    /// run's recall, and the agent's search and read, are reads (#749).
    #[test]
    fn each_memory_op_is_told_as_a_read_or_a_write() {
        let cases = [
            (
                SessionRequest::Memory(MemoryOp::RecallBudgeted {
                    tag: s("approved"),
                    index_bytes: 3072,
                    full_bytes: 5120,
                    query: None,
                    id: None,
                }),
                Some(ToolUse::MemoryRecall),
            ),
            (
                SessionRequest::Memory(MemoryOp::RecallBudgeted {
                    tag: s("approved"),
                    index_bytes: 2048,
                    full_bytes: 0,
                    query: Some(s("pepper")),
                    id: None,
                }),
                Some(ToolUse::MemoryRecall),
            ),
            (
                SessionRequest::Memory(MemoryOp::RecallByTag {
                    scope: s("user"),
                    tag: s("approved"),
                    after: None,
                }),
                Some(ToolUse::MemoryRecall),
            ),
            (
                SessionRequest::Memory(MemoryOp::ContextRead { after: None }),
                Some(ToolUse::MemoryRecall),
            ),
            (
                SessionRequest::Memory(MemoryOp::Write {
                    scope: s("user"),
                    id: s("m1"),
                    content: s("likes tea"),
                    tags: Vec::new(),
                    retention: s("keep"),
                }),
                Some(ToolUse::MemoryWrite),
            ),
            (
                SessionRequest::Memory(MemoryOp::Remove {
                    scope: s("user"),
                    id: s("m1"),
                }),
                Some(ToolUse::MemoryWrite),
            ),
            (
                SessionRequest::Memory(MemoryOp::ContextAppend { text: s("noted") }),
                Some(ToolUse::MemoryWrite),
            ),
        ];
        for (request, tool) in cases {
            assert_eq!(tool_of(&request), tool, "{request:?}");
        }
    }

    /// The steps told on `bus`, in order: the tool, or none for the model.
    fn steps_told(bus: &crate::api_stream::Bus) -> Vec<Option<ToolUse>> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let hatchling_core::ui::UiEventBody::AgentStep { tool, .. } = event.body {
                    Some(tool)
                } else {
                    None
                }
            })
            .collect()
    }

    /// A stream with an app attached, and what that app is told.
    fn attached() -> (
        Arc<crate::app_stream::AppStream>,
        Arc<crate::api_stream::Bus>,
    ) {
        let app = Arc::new(crate::app_stream::AppStream::default());
        let bus = Arc::new(crate::api_stream::Bus::starting_at(1));
        app.attach(Arc::clone(&bus));
        (app, bus)
    }

    /// A chat run's steps are told to the owner's app as they change, and
    /// only then: a tool used again straight after itself is one step. A
    /// run that isn't answering the owner tells nothing, and a trail with
    /// no app to tell goes on as it did.
    #[test]
    fn a_chat_runs_steps_are_told_as_they_change() {
        let (app, bus) = attached();
        let mut trail = Trail::new(None, "run", "cell").of_chat(true).telling(app);
        for step in [
            None,
            None,
            Some(ToolUse::Room),
            Some(ToolUse::Room),
            None,
            Some(ToolUse::MemoryRecall),
            Some(ToolUse::Room),
        ] {
            trail.starting(step);
        }
        assert_eq!(
            steps_told(&bus),
            [
                None,
                Some(ToolUse::Room),
                None,
                Some(ToolUse::MemoryRecall),
                Some(ToolUse::Room)
            ]
        );

        let (app, bus) = attached();
        let mut background = Trail::new(None, "run", "cell").telling(app);
        background.starting(None);
        background.starting(Some(ToolUse::Room));
        assert_eq!(steps_told(&bus), [], "not a chat run");

        let mut alone = Trail::new(None, "run", "cell").of_chat(true);
        alone.starting(None);
        alone.starting(Some(ToolUse::Room));
    }

    /// Each step told, with the tokens and the model being loaded it says:
    /// an estimate isn't one.
    fn progress_told(
        bus: &crate::api_stream::Bus,
    ) -> Vec<(Option<ToolUse>, Option<u64>, Option<String>)> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let hatchling_core::ui::UiEventBody::AgentStep {
                    tool,
                    tokens,
                    loading,
                    estimated: false,
                    busy: false,
                    chat_id: None,
                } = event.body
                {
                    Some((tool, tokens, loading))
                } else {
                    None
                }
            })
            .collect()
    }

    /// As a chat run waits for its model, the app is told the model is
    /// loading only when its server listed what it has loaded and that
    /// isn't there (#775); each reply then tells what the model has written
    /// so far, and that it's no longer loading.
    #[test]
    fn a_chat_run_tells_the_model_loading_and_its_tokens_so_far() {
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        let (app, bus) = attached();
        let mut trail = Trail::new(None, "run", "cell")
            .of_chat(true)
            .telling(app)
            .counting_in(&usage)
            .asking(Some("http://localhost:11434/v1"), Some("gemma4:12b"))
            .asking_loaded(|endpoint, name| {
                assert_eq!(
                    (endpoint, name),
                    ("http://localhost:11434/v1", "gemma4:12b")
                );
                Some(false)
            });
        let request = hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        let reply = hatchling_egress::EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":7}}"#.to_vec(),
        };
        let now = hatchling_scheduler::Timestamp::now().as_second();
        trail.starting(None);
        trail.count(&request, &reply, now);
        trail.starting(Some(ToolUse::Room));
        trail.starting(None);
        trail.count(&request, &reply, now);
        assert_eq!(
            progress_told(&bus),
            [
                (None, None, Some(s("gemma4:12b"))),
                (None, Some(7), None),
                (Some(ToolUse::Room), Some(7), None),
                (None, Some(7), Some(s("gemma4:12b"))),
                (None, Some(14), None),
            ]
        );
        // Loaded, or a server that can't say: never said to be loading.
        for answer in [|_: &str, _: &str| Some(true), |_: &str, _: &str| None] {
            let (app, bus) = attached();
            let mut trail = Trail::new(None, "run", "cell")
                .of_chat(true)
                .telling(app)
                .asking(Some("http://localhost:11434/v1"), Some("gemma4:12b"))
                .asking_loaded(answer);
            trail.starting(None);
            assert_eq!(progress_told(&bus), [(None, None, None)]);
        }
        // With no model named, nothing is said to be loading, whatever a
        // server would say.
        let (app, bus) = attached();
        let mut trail = Trail::new(None, "run", "cell")
            .of_chat(true)
            .telling(app)
            .asking_loaded(|_, _| Some(false));
        trail.starting(None);
        assert_eq!(progress_told(&bus), [(None, None, None)]);
        // A run that isn't answering the owner tells nothing as it counts.
        let (app, bus) = attached();
        let mut background = Trail::new(None, "run", "cell")
            .telling(app)
            .counting_in(&usage);
        background.starting(None);
        background.count(&request, &reply, now);
        assert_eq!(progress_told(&bus), []);
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// A chat run's call turned away for too many requests is told to the
    /// app, and so is the one that asks again, or whatever the run does
    /// next (#1066). Another status, another request or another run isn't.
    #[test]
    fn a_chat_run_tells_a_busy_server_until_its_next_step() {
        let steps = |bus: &crate::api_stream::Bus| -> Vec<(Option<ToolUse>, bool)> {
            bus.after(None)
                .into_iter()
                .filter_map(|event| {
                    if let hatchling_core::ui::UiEventBody::AgentStep { tool, busy, .. } =
                        event.body
                    {
                        Some((tool, busy))
                    } else {
                        None
                    }
                })
                .collect()
        };
        let request = |path: &str| hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("example.com:443"),
            path: path.to_owned(),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        let reply = |status| hatchling_egress::EgressResponse {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let model = request("/v1/chat/completions");
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-busy-{}", std::process::id()));
        for (chat, request, status, told) in [
            (true, &model, 429, true),
            (true, &model, 503, false),
            (true, &request("/elsewhere"), 429, false),
            (false, &model, 429, false),
        ] {
            let (app, bus) = attached();
            let mut trail = Trail::new(None, "run", "cell")
                .of_chat(chat)
                .telling(app)
                .counting_in(&usage);
            trail.starting(None);
            trail.count(request, &reply(status), 0);
            trail.starting(None);
            trail.starting(None);
            trail.starting(Some(ToolUse::Room));
            let mut expected = Vec::new();
            if chat {
                expected.push((None, false));
            }
            if told {
                expected.extend([(None, true), (None, false)]);
            }
            if chat {
                expected.push((Some(ToolUse::Room), false));
            }
            assert_eq!(steps(&bus), expected, "{chat} {} {status}", request.path);
        }
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// The tokens of each estimate told, and only of those: each is the
    /// model's step, and says no model is loading.
    fn estimates_told(bus: &crate::api_stream::Bus) -> Vec<u64> {
        bus.after(None)
            .into_iter()
            .filter_map(|event| {
                if let hatchling_core::ui::UiEventBody::AgentStep {
                    tool: None,
                    tokens,
                    loading: None,
                    estimated: true,
                    busy: false,
                    chat_id: None,
                } = event.body
                {
                    tokens
                } else {
                    None
                }
            })
            .collect()
    }

    /// A model call by a run, to `server`, of `model`.
    fn model_call(server: &str, model: &str) -> hatchling_egress::EgressRequest {
        hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s(server),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: format!(r#"{{"model":"{model}"}}"#).into_bytes(),
            surrogate_b64: String::new(),
        }
    }

    fn reply(status: u16, body: &[u8]) -> hatchling_egress::EgressResponse {
        hatchling_egress::EgressResponse {
            status,
            headers: Vec::new(),
            body: body.to_vec(),
        }
    }

    /// The broker's own sight of a run's model calls makes the note and
    /// clears it, a chat's as any (#1444). Nothing else a cell asks for does:
    /// another server's refusal, another model's, a path that calls none, or
    /// a refusal of what its request said.
    #[test]
    fn only_a_runs_own_model_call_says_its_key_is_refused() {
        use hatchling_scheduler::ModelHold;
        const SERVER: &str = "trail.refused.test:443";
        let mut scheduler = crate::SchedulerConfig::disabled();
        scheduler.model_endpoint = Some(s("https://trail.refused.test/v1"));
        scheduler.model_name = Some(s("mine"));
        let now = 1_798_034_700;
        let held = |second| {
            let at = hatchling_scheduler::Timestamp::from_second(second).unwrap();
            crate::model_hold::hold(&scheduler, at) != ModelHold::Off
        };
        let hit = crate::held_check::HeldHit::default();
        let trail = |own| {
            Trail::new(None, "run", "cell")
                .asking(
                    scheduler.model_endpoint.as_deref(),
                    scheduler.model_name.as_deref(),
                )
                .own_model(own)
                .in_run(hit.clone())
        };
        let mine = trail(true);
        let limit = br#"{"error":{"message":"Key limit exceeded","code":403}}"#;
        let flagged = br#"{"error":{"code":403,"metadata":{"reasons":["violence"]}}}"#;
        let mut models = model_call(SERVER, "mine");
        models.path = s("/v1/models");
        for (trail, request, status, body) in [
            (
                &mine,
                model_call("elsewhere.refused.test:443", "mine"),
                401,
                &limit[..],
            ),
            (&mine, model_call(SERVER, "other"), 401, limit),
            (&mine, models, 401, limit),
            (&mine, model_call(SERVER, "mine"), 403, flagged),
            (&mine, model_call(SERVER, "mine"), 429, limit),
            (&trail(false), model_call(SERVER, "mine"), 401, limit),
        ] {
            trail.key_told(&request, &reply(status, body), now, now);
            assert!(
                !held(now) && !hit.key_refused(),
                "{status} {}",
                request.path
            );
        }
        mine.key_told(
            &model_call(SERVER, "mine"),
            &reply(403, limit),
            now,
            now + 1,
        );
        assert!(held(now + 1) && hit.key_refused());
        // A chat is never held, and its answered call lets go.
        let chat = trail(true).of_chat(true);
        chat.key_told(
            &model_call(SERVER, "mine"),
            &reply(200, b"{}"),
            now + 5,
            now + 9,
        );
        assert!(!held(now + 9) && !hit.key_refused());
        // Answered once, the run's refusals tell nothing of the key: it may
        // be that call's size. Another run's first call tells.
        for status in [401, 402, 403] {
            mine.key_told(
                &model_call(SERVER, "mine"),
                &reply(status, limit),
                now + 10,
                now + 11,
            );
            assert!(!held(now + 11) && !hit.key_refused(), "{status}");
        }
        let next = crate::held_check::HeldHit::default();
        trail(true).in_run(next.clone()).key_told(
            &model_call(SERVER, "mine"),
            &reply(402, limit),
            now + 12,
            now + 13,
        );
        assert!(held(now + 13) && next.key_refused());
    }

    /// Any of a run's calls says that its model's calls are used up, a
    /// chat's as any, and nothing else it asks for does. The run is known as
    /// turned away for that only when none was answered: until then the last
    /// call counts, a 429 with no time to come back too, while it holds.
    #[test]
    fn any_of_a_runs_own_calls_says_its_calls_are_used_up() {
        use hatchling_scheduler::ModelHold;
        const SERVER: &str = "trail.used.test:443";
        let mut scheduler = crate::SchedulerConfig::disabled();
        scheduler.model_endpoint = Some(s("https://trail.used.test/v1"));
        scheduler.model_name = Some(s("mine"));
        let now = 1_798_034_700;
        let held = |second| {
            let at = hatchling_scheduler::Timestamp::from_second(second).unwrap();
            crate::model_hold::hold(&scheduler, at) == ModelHold::On
        };
        let trail = |own, hit: &crate::held_check::HeldHit| {
            Trail::new(None, "run", "cell")
                .asking(
                    scheduler.model_endpoint.as_deref(),
                    scheduler.model_name.as_deref(),
                )
                .own_model(own)
                .in_run(hit.clone())
        };
        let turned = |after: &str| hatchling_egress::EgressResponse {
            headers: vec![(s("Retry-After"), s(after))],
            ..reply(429, b"{}")
        };
        let hit = crate::held_check::HeldHit::default();
        let mine = trail(true, &hit);
        let own = model_call(SERVER, "mine");
        let mut models = model_call(SERVER, "mine");
        models.path = s("/v1/models");
        for (trail, request, after) in [
            (&mine, model_call("elsewhere.used.test:443", "mine"), "3600"),
            (&mine, model_call(SERVER, "other"), "3600"),
            (&mine, models, "3600"),
            (&mine, own.clone(), "60"),
            (&trail(false, &hit), own.clone(), "3600"),
        ] {
            trail.key_told(&request, &turned(after), now, now);
            assert!(
                !held(now) && hit.used_up().is_none(),
                "{after} {}",
                request.path
            );
        }
        mine.key_told(&own, &turned("3600"), now, now + 1);
        assert!(held(now + 1) && !hit.key_refused());
        assert_eq!(hit.used_up(), Some(now + 3_601));
        // Near the time, or with none said, it's turned away for the same.
        mine.key_told(&own, &turned("60"), now + 2, now + 3_541);
        assert_eq!(hit.used_up(), Some(now + 3_601), "of two, the later");
        mine.key_told(&own, &reply(429, b"{}"), now + 2, now + 3_600);
        assert_eq!(hit.used_up(), Some(now + 3_601));
        mine.key_told(&own, &reply(429, b"{}"), now + 2, now + 3_601);
        assert_eq!(hit.used_up(), None, "over by then");
        // A chat's answered call lets it go; another run's later call,
        // though it had an answer, says it's used up again.
        let chat = trail(true, &crate::held_check::HeldHit::default()).of_chat(true);
        chat.key_told(&own, &reply(200, b"{}"), now + 3_542, now + 3_550);
        assert!(!held(now + 3_551));
        let hit = crate::held_check::HeldHit::default();
        let later = trail(true, &hit);
        later.key_told(&own, &reply(200, b"{}"), now + 4_000, now + 4_001);
        later.key_told(&own, &turned("3600"), now + 4_002, now + 4_003);
        assert!(held(now + 4_004), "a limit is over for every call");
        assert_eq!(hit.used_up(), None, "it had an answer: it ends as any");
    }

    /// What a run's own model's server answers a call with is known when it
    /// says why there's none, by its status or by an error that came in place
    /// of an answer; the next call it asks, and any other reply, ends that.
    /// Nothing else it asks for says any (#1276).
    #[test]
    fn a_run_is_known_by_what_its_server_said_to_its_last_call() {
        use crate::held_check::ServerSaid;
        const SERVER: &str = "trail.said.test:443";
        let hit = crate::held_check::HeldHit::default();
        let trail = |own| {
            Trail::new(None, "run", "cell")
                .asking(Some("https://trail.said.test/v1"), Some("mine"))
                .own_model(own)
                .in_run(hit.clone())
        };
        let mine = trail(true);
        let now = 1_798_034_700;
        let own = model_call(SERVER, "mine");
        let mut models = model_call(SERVER, "mine");
        models.path = s("/v1/models");
        for (trail, request) in [
            (&mine, model_call("elsewhere.said.test:443", "mine")),
            (&mine, model_call(SERVER, "other")),
            (&mine, models),
            (&trail(false), own.clone()),
        ] {
            trail.key_told(&request, &reply(404, b"{}"), now, now);
            assert_eq!(hit.server_said(), None, "{}", request.path);
        }
        for (status, said) in [
            (404, Some(ServerSaid::NoSuchModel)),
            (500, Some(ServerSaid::Fault)),
            (503, Some(ServerSaid::Fault)),
            (529, Some(ServerSaid::Fault)),
            (599, Some(ServerSaid::Fault)),
            (499, None),
            (600, None),
            (400, None),
            (403, None),
            (405, None),
            (410, None),
            (429, None),
            (200, None),
        ] {
            mine.key_told(&own, &reply(502, b"{}"), now, now);
            mine.key_told(&own, &reply(status, b"{}"), now, now);
            assert_eq!(hit.server_said(), said, "{status}");
        }
        // A relay says 200 before it knows, and its error comes in the reply.
        for (body, said) in [
            (
                &b"data: {\"error\":{\"code\":502}}\n\n"[..],
                Some(ServerSaid::Fault),
            ),
            (b"{\"error\":{\"message\":\"busy\"}}", Some(ServerSaid::Fault)),
            (
                b"data: {\"error\":{\"code\":404}}\n\n",
                Some(ServerSaid::NoSuchModel),
            ),
            (b"{\"error\":{\"code\":429}}", None),
            (
                b"data: {\"choices\":[{\"delta\":{\"content\":\"He\"}}]}\n\ndata: {\"error\":{}}\n\n",
                None,
            ),
        ] {
            mine.key_told(&own, &reply(200, body), now, now);
            assert_eq!(hit.server_said(), said, "{}", String::from_utf8_lossy(body));
        }
        mine.key_told(&own, &reply(404, b"{}"), now, now);
        mine.asks_its_model();
        assert_eq!(hit.server_said(), None, "the next call may get no reply");
        Trail::new(None, "run", "cell").asks_its_model();
    }

    /// An error that comes with success, before anything the model said, is no
    /// answer: it lets neither a refused key nor used-up calls go, and the
    /// run's next refusal is still its first. An answer that broke off is one
    /// (#1444).
    #[test]
    fn an_error_in_a_reply_that_came_with_success_lets_nothing_go() {
        use hatchling_scheduler::ModelHold;
        const SERVER: &str = "trail.stream.test:443";
        let mut scheduler = crate::SchedulerConfig::disabled();
        scheduler.model_endpoint = Some(s("https://trail.stream.test/v1"));
        scheduler.model_name = Some(s("mine"));
        let now = 1_798_034_700;
        let held = |second| {
            let at = hatchling_scheduler::Timestamp::from_second(second).unwrap();
            crate::model_hold::hold(&scheduler, at) == ModelHold::On
        };
        let hit = crate::held_check::HeldHit::default();
        let trail = Trail::new(None, "run", "cell")
            .asking(
                scheduler.model_endpoint.as_deref(),
                scheduler.model_name.as_deref(),
            )
            .own_model(true)
            .in_run(hit.clone());
        let own = model_call(SERVER, "mine");
        let failed = reply(200, b"data: {\"error\":{\"code\":429}}\n\n");
        let said = &b"data: {\"choices\":[{\"delta\":{\"content\":\"He\"}}]}\n\ndata: {\"error\":{\"code\":429}}\n\n"[..];
        let why = crate::model_hold::Why::UsedUp { until: now + 3_600 };
        let server = crate::model_hold::Connection::of("https://trail.stream.test/v1", "mine");
        let server = server.unwrap();
        crate::model_hold::turned_away(&server, why, now, now);
        trail.key_told(&own, &failed, now + 1, now + 2);
        assert!(held(now + 3) && !hit.had_answer());
        crate::model_hold::turned_away(&server, crate::model_hold::Why::Key, now + 3, now + 3);
        trail.key_told(&own, &failed, now + 4, now + 5);
        assert!(held(now + 5) && !hit.had_answer());
        trail.key_told(&own, &reply(401, b"{}"), now + 6, now + 7);
        assert!(hit.key_refused(), "its first call that tells");
        trail.key_told(&own, &reply(200, said), now + 8, now + 9);
        assert!(!held(now + 9) && hit.had_answer());
    }

    /// An account out of credit isn't a limit that starts over: its run isn't
    /// put back for it, while used-up calls hold the rest too, and the chat no
    /// longer says that it's over then. A run on its last try holds nothing for
    /// the time it's given, and is known as turned away for any 429 but that.
    /// Once it had an answer, it holds the rest as any (#1444).
    #[test]
    fn out_of_credit_and_a_last_try_put_no_run_back() {
        use hatchling_scheduler::ModelHold;
        const SERVER: &str = "trail.last.test:443";
        let mut scheduler = crate::SchedulerConfig::disabled();
        scheduler.model_endpoint = Some(s("https://trail.last.test/v1"));
        scheduler.model_name = Some(s("mine"));
        let now = 1_798_034_700;
        let held = |second| {
            let at = hatchling_scheduler::Timestamp::from_second(second).unwrap();
            crate::model_hold::hold(&scheduler, at) == ModelHold::On
        };
        let told = |hit: &crate::held_check::HeldHit, body: &[u8], at: i64| {
            let mut response = reply(429, body);
            response.headers = vec![(s("Retry-After"), s("3600"))];
            Trail::new(None, "run", "cell")
                .asking(
                    scheduler.model_endpoint.as_deref(),
                    scheduler.model_name.as_deref(),
                )
                .own_model(true)
                .in_run(hit.clone())
                .key_told(&model_call(SERVER, "mine"), &response, at, at);
        };
        let last = crate::held_check::HeldHit::default();
        last.last_try();
        told(&last, b"{}", now);
        assert!(!held(now), "its last try");
        assert_eq!(last.used_up(), Some(now));
        let spent = br#"{"error":{"code":"insufficient_quota"}}"#;
        told(&last, spent, now);
        assert_eq!(last.used_up(), None);
        let hit = crate::held_check::HeldHit::default();
        told(&hit, b"{}", now + 1);
        assert!(held(now + 1) && hit.used_up().is_some());
        let own = crate::model_hold::Connection::of("https://trail.last.test/v1", "mine");
        let own = own.unwrap();
        let chat = |second| {
            let at = hatchling_scheduler::Timestamp::from_second(second).unwrap();
            crate::used_up::chat_told(&own, at).is_some()
        };
        told(&last, b"{}", now + 2);
        assert_eq!(crate::used_up::alone_at(&own), Some(now + 2));
        assert!(chat(now + 2));
        told(&hit, spent, now + 3);
        assert!(held(now + 3), "out of credit");
        assert_eq!(hit.used_up(), None);
        assert!(!chat(now + 3), "nobody knows until when");
        told(&hit, b"{}", now + 4);
        assert!(!chat(now + 4), "nor by one that met the limit as well");
        crate::model_hold::answered(&own, now + 5, now + 6);
        assert!(!held(now + 6));
        last.model_answered();
        told(&last, b"{}", now + 7);
        assert!(held(now + 7) && chat(now + 7), "it's the limit");
        assert_eq!(last.used_up(), None, "it had an answer: it ends as any");
    }

    /// Only a 429 on a run's last try counts as turned away on it, and only a
    /// refusal that names the credit says that it's out: a server's error, or a
    /// limit on a minute's calls, changes nothing of what's known (#1444).
    #[test]
    fn another_failure_says_nothing_of_used_up_calls() {
        let endpoint = "https://trail.other.test/v1";
        let own = crate::model_hold::Connection::of(endpoint, "mine").unwrap();
        let now = 1_798_034_700;
        let why = crate::model_hold::Why::UsedUp { until: now + 3_600 };
        crate::model_hold::turned_away(&own, why, now, now);
        for (last, status, alone) in [
            (false, 500, None),
            (false, 429, None),
            (true, 500, None),
            (true, 429, Some(now + 1)),
        ] {
            let hit = crate::held_check::HeldHit::default();
            if last {
                hit.last_try();
            }
            Trail::new(None, "run", "cell")
                .asking(Some(endpoint), Some("mine"))
                .own_model(true)
                .in_run(hit)
                .key_told(
                    &model_call("trail.other.test:443", "mine"),
                    &reply(status, b"{}"),
                    now + 1,
                    now + 1,
                );
            assert_eq!(crate::used_up::alone_at(&own), alone, "{last} {status}");
            let at = hatchling_scheduler::Timestamp::from_second(now + 2).unwrap();
            let chat = crate::used_up::chat_told(&own, at);
            assert!(chat.is_some(), "{last} {status}: until when is known");
        }
    }

    /// A run that only read can be started over once its key is taken; one
    /// that did anything else, or tried and may have, can't (#1444).
    #[test]
    fn a_run_that_did_more_than_read_has_acted() {
        let hit = crate::held_check::HeldHit::default();
        let mut trail = Trail::new(None, "run", "cell").in_run(hit.clone());
        for read in [
            ToolUse::GoalsRead,
            ToolUse::MemoryRecall,
            ToolUse::ScheduleRead,
            ToolUse::WebSearch,
            ToolUse::WebPage,
        ] {
            trail.note(Some(read), &SessionResponse::Query(QueryResult::QueryError));
        }
        trail.note(
            Some(ToolUse::GoalsWrite),
            &SessionResponse::Query(QueryResult::Denied),
        );
        assert!(!hit.acted(), "it read, and was refused the rest");
        trail.note(
            Some(ToolUse::GoalsWrite),
            &SessionResponse::Query(QueryResult::QueryError),
        );
        assert!(hit.acted(), "one that failed may have done it");
    }

    /// While a chat run's model streams its reply, its app is told an
    /// estimate as the events come: the run's tokens before the call and
    /// the call's events so far. The call's own count, when it ends, is
    /// told as before, and the next call's estimate starts from it. A run
    /// that isn't answering the owner tells nothing (WO-064).
    #[test]
    fn a_streamed_reply_is_told_as_an_estimate_as_it_comes() {
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-estimate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        let request = hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        let reply = hatchling_egress::EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":7}}"#.to_vec(),
        };
        let now = hatchling_scheduler::Timestamp::now().as_second();
        let (app, bus) = attached();
        let mut trail = Trail::new(None, "run", "cell")
            .of_chat(true)
            .telling(app)
            .counting_in(&usage);
        trail.starting(None);
        trail.writing(3);
        trail.writing(6);
        trail.count(&request, &reply, now);
        trail.writing(2);
        // The bus holds the latest of estimates told one after another.
        assert_eq!(estimates_told(&bus), [6, 9]);
        assert_eq!(
            progress_told(&bus),
            [(None, None, None), (None, Some(7), None)]
        );
        let (app, bus) = attached();
        let background = Trail::new(None, "run", "cell").telling(app);
        background.writing(5);
        assert!(estimates_told(&bus).is_empty());
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// A chat run's estimate goes by what its model's server said of the
    /// calls before: ten tokens in each event, here (#961). It's learned from
    /// a call its server counted in a stream, whichever run made it, and used
    /// from the next on. A call another server answered teaches nothing, nor
    /// does one that isn't a run's, or failed.
    #[test]
    fn an_estimate_goes_by_what_an_event_carried_before() {
        const SERVER: &str = "trail.carries.test:443";
        let request = model_call(SERVER, "mine");
        let stream = |tokens: u64| {
            let events =
                "data: {\"choices\":[{\"delta\":{\"content\":\"a few words\"}}]}\n\n".repeat(3);
            let end = format!(
                "data: {{\"model\":\"mine\",\"choices\":[],\"usage\":{{\"prompt_tokens\":4,\"completion_tokens\":{tokens}}}}}\n\ndata: [DONE]\n\n"
            );
            format!("{events}{end}").into_bytes()
        };
        let now = hatchling_scheduler::Timestamp::now().as_second();
        let trail = |own| {
            Trail::new(None, "run", "cell")
                .asking(Some("https://trail.carries.test/v1"), Some("mine"))
                .own_model(own)
        };
        let (app, bus) = attached();
        let mut chat = trail(true).of_chat(true).telling(app);
        let elsewhere = model_call("elsewhere.carries.test:443", "mine");
        trail(false).count(&request, &reply(200, &stream(400)), now);
        trail(true).count(&elsewhere, &reply(200, &stream(400)), now);
        trail(true).count(&model_call(SERVER, "other"), &reply(200, &stream(400)), now);
        trail(true).count(&request, &reply(500, &stream(400)), now);
        chat.asks_its_model();
        chat.writing(3);
        chat.count(&request, &reply(200, &stream(40)), now);
        chat.asks_its_model();
        chat.writing(2);
        // Another run's call teaches it too: from the next one it asks.
        trail(true).count(&request, &reply(200, &stream(4)), now);
        chat.writing(4);
        chat.settle();
        chat.asks_its_model();
        chat.writing(6);
        assert_eq!(estimates_told(&bus), [3, 80, 64]);
    }

    /// A run's call to its own server, on this machine or hosted, is for
    /// its model; a call to any other server isn't held to one, nor is a
    /// listing, nor any call in a session that isn't a run's.
    #[test]
    fn a_runs_server_is_asked_for_the_runs_model_alone() {
        let call = |method: &str, destination: &str, body: &str| hatchling_egress::EgressRequest {
            method: s(method),
            destination: s(destination),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
            surrogate_b64: String::new(),
        };
        let here = "localhost:11434";
        let run = |endpoint: &str| {
            Trail::new(None, "r", "c")
                .asking(Some(endpoint), Some("gemma4:12b"))
                .own_model(true)
        };
        let local = run("http://localhost:11434/v1");
        for body in [
            r#"{"model":"other"}"#,
            r#"{"model":"gemma4"}"#,
            r#"{"model":"gemma4:12b "}"#,
            r#"{"model":"sha256:0000"}"#,
            r#"{"model":7}"#,
            r#"{"Model":"gemma4:12b"}"#,
            "[]",
            "not json",
            "",
        ] {
            assert!(local.other_model(&call("POST", here, body)), "{body}");
        }
        let (own, other) = (r#"{"model":"gemma4:12b"}"#, r#"{"model":"other"}"#);
        assert!(!local.other_model(&call("POST", here, own)));
        assert!(!local.other_model(&call("GET", here, "")));
        assert!(!local.other_model(&call("POST", "localhost:8080", other)));
        let no_port = run("http://localhost/v1");
        assert!(no_port.other_model(&call("POST", "localhost:80", other)));
        assert!(!no_port.other_model(&call("POST", "localhost:80", own)));
        let hosted = run("https://models.example/v1");
        assert!(hosted.other_model(&call("POST", "models.example:443", other)));
        assert!(hosted.other_model(&call("POST", "models.example:443", "")));
        assert!(!hosted.other_model(&call("POST", "models.example:443", own)));
        assert!(!hosted.other_model(&call("GET", "models.example:443", "")));
        assert!(!hosted.other_model(&call("POST", "other.example:443", other)));
        let by_hand = run("http://localhost:11434/v1").own_model(false);
        assert!(!by_hand.other_model(&call("POST", here, other)));
        let unnamed = Trail::new(None, "r", "c").own_model(true);
        assert!(!unnamed.other_model(&call("POST", here, other)));
    }

    /// An estimate of a call that counted nothing is taken back: the app
    /// is told the run's count as it was. A call counted, or no estimate,
    /// takes nothing back (WO-064).
    #[test]
    fn an_estimate_of_a_call_that_counted_nothing_is_taken_back() {
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        let request = hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        let answer = |status| hatchling_egress::EgressResponse {
            status,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":7}}"#.to_vec(),
        };
        let now = hatchling_scheduler::Timestamp::now().as_second();
        let (app, bus) = attached();
        let mut trail = Trail::new(None, "run", "cell")
            .of_chat(true)
            .telling(app)
            .counting_in(&usage);
        trail.settle();
        assert!(
            progress_told(&bus).is_empty(),
            "no estimate, nothing to take back"
        );
        trail.writing(3);
        trail.count(&request, &answer(200), now);
        trail.settle();
        trail.writing(20);
        trail.count(&request, &answer(500), now);
        trail.writing(4);
        trail.settle();
        assert_eq!(estimates_told(&bus), [3, 27, 11]);
        assert_eq!(
            progress_told(&bus),
            [
                (None, Some(7), None),
                (None, Some(7), None),
                (None, Some(7), None)
            ],
            "counted once; then a 500 and a failure each take theirs back, once"
        );
        // A count of none still replaces an estimate told before it.
        let (app, bus) = attached();
        let mut first = Trail::new(None, "run", "cell")
            .of_chat(true)
            .telling(app)
            .counting_in(&usage);
        first.writing(2);
        let none = hatchling_egress::EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":0}}"#.to_vec(),
        };
        first.count(&request, &none, now);
        first.settle();
        assert_eq!(progress_told(&bus), [(None, Some(0), None)]);
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// A chat run that took some of the owner's further messages tells
    /// their app how many, each time. One that took none, a run that
    /// isn't answering the owner, and a trail with no app tell nothing;
    /// and asking after them is no tool's use, and no step.
    #[test]
    fn a_chat_run_tells_the_app_the_messages_it_took() {
        let joined_told = |bus: &crate::api_stream::Bus| {
            bus.after(None)
                .into_iter()
                .filter_map(|event| {
                    if let hatchling_core::ui::UiEventBody::MessagesJoined { count, .. } =
                        event.body
                    {
                        Some(count)
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        let (app, bus) = attached();
        let trail = Trail::new(None, "run", "cell").of_chat(true).telling(app);
        trail.joined(0);
        trail.joined(2);
        trail.joined(1);
        assert_eq!(joined_told(&bus), [2, 1]);
        assert_eq!(steps_told(&bus), [], "taking them is no step");

        let (app, bus) = attached();
        Trail::new(None, "run", "cell").telling(app).joined(2);
        assert_eq!(joined_told(&bus), [0_u32; 0], "not a chat run");
        Trail::new(None, "run", "cell").of_chat(true).joined(2);

        let asking = SessionRequest::Chat(hatchling_core::ChatOp::More {});
        assert_eq!(tool_of(&asking), None);
        let given = SessionResponse::Chat(hatchling_core::ChatResult::More {
            messages: vec![String::from("more")],
        });
        let mut counted = Trail::new(None, "run", "cell");
        counted.note(tool_of(&asking), &given);
        assert_eq!(counted.summary(), None, "nothing was used");
        assert!(matches!(ending_of(&given), Ending::Done));
    }

    /// What a side chat's run does is told as that chat's (WO-078): its
    /// steps, the messages it took, its tokens and its wait. The main chat's
    /// names none, so an app that knows no other reads it as it did.
    #[test]
    fn a_side_chats_run_names_its_chat_in_all_its_told() {
        use hatchling_core::ui::UiEventBody;
        for (chat, named) in [("chat-1", Some(s("chat-1"))), ("local", None)] {
            let (app, bus) = attached();
            let mut trail = Trail::new(None, "run", "cell")
                .of_chat(true)
                .in_chat(Some(s(chat)))
                .telling(app);
            trail.joined(2);
            trail.starting(Some(ToolUse::GoalsRead));
            trail.writing(9);
            trail.settle();
            let told: Vec<_> = bus
                .after(None)
                .into_iter()
                .map(|event| {
                    let (UiEventBody::AgentStep { chat_id, .. }
                    | UiEventBody::MessagesJoined { chat_id, .. }) = event.body
                    else {
                        unreachable!("nothing else is told")
                    };
                    chat_id
                })
                .collect();
            assert!(told.len() >= 3, "{told:?}");
            assert!(told.iter().all(|chat| *chat == named), "{told:?}");
        }
    }

    /// Each use is counted by how it ended, under its tool, in the order
    /// tools were first used; model calls apart, the largest prompt kept.
    #[test]
    fn a_trail_tallies_each_use_by_how_it_ended() {
        let mut trail = Trail::new(None, "session-1", "run-1");
        assert_eq!(trail.summary(), None, "nothing done, nothing to say");
        let goals = Some(ToolUse::GoalsRead);
        let memory = Some(ToolUse::MemoryPropose);
        trail.note(
            goals,
            &SessionResponse::Query(QueryResult::Items {
                items_json: Vec::new(),
                next: None,
            }),
        );
        trail.note(memory, &SessionResponse::Memory(MemoryResult::Proposed));
        trail.note(goals, &SessionResponse::Query(QueryResult::Denied));
        trail.note(goals, &SessionResponse::Query(QueryResult::QueryError));
        trail.note(
            memory,
            &SessionResponse::Memory(MemoryResult::Unasked {
                reason: s("paused"),
            }),
        );
        trail.note(None, &SessionResponse::Egress(EgressResult::Denied));
        trail.model_call(Some(5400), Some(300));
        trail.model_call(Some(900), None);
        trail.model_call(None, Some(20));
        trail.model_calls_refused = 1;
        let tally = |tool, done, asked, refused, failed| ToolTally {
            tool,
            done,
            asked,
            refused,
            failed,
        };
        assert_eq!(
            trail.summary(),
            Some(SubagentEvent::RunSummary {
                cell_id: s("run-1"),
                chat: false,
                skills: Vec::new(),
                tools: vec![
                    tally(ToolUse::GoalsRead, 1, 0, 1, 1),
                    tally(ToolUse::MemoryPropose, 0, 1, 1, 0),
                ],
                model_calls: 3,
                model_calls_refused: 1,
                refusals: vec![ToolRefusal {
                    tool: ToolUse::MemoryPropose,
                    reason: s("paused"),
                }],
                peak_input_tokens: 5400,
                output_tokens: 320,
                thinking_off: 0,
                said: 0,
                did: hatchling_core::run_record::Did::default(),
                context_window: None,
                model_on_cpu: None,
                memory_low: false,
                model: None,
                chat_id: None,
                context_parts: None,
                answers: 0,
                answered_in: Vec::new(),
                looked_in: Vec::new(),
            })
        );
    }

    /// #834: why a use was refused or failed, in the broker's own words: a
    /// memory proposal's reason as the agent was told it, but never the
    /// agent's own words; each once per tool, within its bounds.
    #[test]
    fn a_trail_says_why_a_use_was_refused_never_its_words() {
        let unasked =
            |reason: &str| SessionResponse::Memory(MemoryResult::Unasked { reason: s(reason) });
        let refusals = |trail: &Trail| {
            let Some(SubagentEvent::RunSummary { refusals, .. }) = trail.summary() else {
                unreachable!("a run's summary");
            };
            refusals
        };
        let said = |tool, reason: &str| ToolRefusal {
            tool,
            reason: s(reason),
        };
        let memory = Some(ToolUse::MemoryPropose);
        let kept = "it's already kept: the agent is given it in every run";
        let mut trail = Trail::new(None, "session-1", "run-1");
        trail.note(memory, &unasked(kept));
        trail.note(memory, &unasked(kept));
        trail.note(
            memory,
            &unasked(
                "“next thursday” means a different day next week: name the calendar date instead, as YYYY-MM-DD",
            ),
        );
        trail.note(
            memory,
            &unasked(
                "no memory the owner approved is recalled with the id user/plan-for-tuesday: name one by the id it's recalled with",
            ),
        );
        trail.note(
            Some(ToolUse::MemoryRecall),
            &SessionResponse::Memory(MemoryResult::Denied),
        );
        trail.note(memory, &SessionResponse::Memory(MemoryResult::MemoryError));
        // Neither refused nor failed, or no words for it: nothing said.
        trail.note(memory, &SessionResponse::Memory(MemoryResult::Proposed));
        trail.note(
            Some(ToolUse::GoalsRead),
            &SessionResponse::Query(QueryResult::Denied),
        );
        trail.note(
            Some(ToolUse::Network),
            &SessionResponse::Egress(EgressResult::Denied),
        );
        assert_eq!(
            refusals(&trail),
            [
                said(ToolUse::MemoryPropose, kept),
                said(ToolUse::MemoryPropose, "it names a day relative to today"),
                said(
                    ToolUse::MemoryPropose,
                    "it corrects no memory the owner approved"
                ),
                said(ToolUse::MemoryRecall, "it isn't granted to this run"),
                said(
                    ToolUse::MemoryPropose,
                    "Hatchling couldn't do it: its log says why"
                ),
                said(
                    ToolUse::Network,
                    "Hatchling doesn't let this run make that request"
                ),
            ]
        );
        // At most MAX_REFUSALS, each within MAX_REFUSAL_BYTES, cut at a
        // character's edge.
        let mut many = Trail::new(None, "session-2", "run-2");
        for n in 0..=MAX_REFUSALS {
            many.note(memory, &unasked(&format!("reason {n}")));
        }
        assert_eq!(refusals(&many).len(), MAX_REFUSALS);
        let mut long = Trail::new(None, "session-3", "run-3");
        // The bound falls inside an "é": cut before it.
        let wide = format!("a{}", "é".repeat(MAX_REFUSAL_BYTES));
        long.note(memory, &unasked(&wide));
        let cut = refusals(&long);
        let reason = cut.first().map(|refusal| refusal.reason.as_str());
        let kept = format!("a{}", "é".repeat(MAX_REFUSAL_BYTES / 2 - 1));
        assert_eq!(reason, Some(kept.as_str()));
        let mut exact = Trail::new(None, "session-4", "run-4");
        exact.note(memory, &unasked(&"a".repeat(MAX_REFUSAL_BYTES + 1)));
        let exactly = refusals(&exact);
        assert_eq!(
            exactly.first().map(|refusal| refusal.reason.len()),
            Some(MAX_REFUSAL_BYTES)
        );
    }

    /// A call let go holds its estimate against the owner's limits until
    /// what holds it is dropped (WO-066): another call that would take the
    /// calls in flight to a limit is refused, noted as a model call
    /// refused, and goes once the first has ended.
    #[test]
    fn a_trails_call_in_flight_holds_the_next_back_until_it_ends() {
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-flight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        crate::usage::set_limits(
            &usage,
            &hatchling_core::ui::UsageLimits {
                daily_tokens: Some(100),
                ..hatchling_core::ui::UsageLimits::default()
            },
        )
        .unwrap();
        let mut trail = Trail::new(None, "session-1", "run-1").counting_in(&usage);
        let now = hatchling_scheduler::Timestamp::now().as_second();
        let request = hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: br#"{"model":"gemma4:12b","max_tokens":90}"#.to_vec(),
            surrogate_b64: String::new(),
        };
        let first = trail.admit(&request, now, false, true, None).unwrap();
        let held = trail.admit(&request, now, false, true, None).unwrap_err();
        assert!(matches!(held, crate::usage::Held::InFlight(_)), "{held:?}");
        drop(first);
        let second = trail.admit(&request, now, false, true, None).unwrap();
        drop(second);
        assert!(matches!(
            trail.summary(),
            Some(SubagentEvent::RunSummary {
                model_calls_refused: 1,
                ..
            })
        ));
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// A model call answered is counted in the usage directory and the
    /// trail; past the owner's limit, the next is refused and noted.
    #[test]
    fn a_trail_counts_model_calls_and_refuses_past_a_limit() {
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        let mut trail = Trail::new(None, "session-1", "run-1").counting_in(&usage);
        let now = hatchling_scheduler::Timestamp::now().as_second();
        let request = hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        assert!(
            trail.admit(&request, now, false, true, None).is_ok(),
            "no limit set"
        );
        let reply = |status| hatchling_egress::EgressResponse {
            status,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":2}}"#.to_vec(),
        };
        trail.count(&request, &reply(500), now);
        trail.count(&request, &reply(200), now);
        crate::usage::set_limits(
            &usage,
            &hatchling_core::ui::UsageLimits {
                daily_tokens: Some(42),
                ..hatchling_core::ui::UsageLimits::default()
            },
        )
        .unwrap();
        assert_eq!(
            trail
                .admit(&request, now, false, true, None)
                .err()
                .and_then(crate::usage::Held::limit)
                .map(|reached| reached.spent),
            Some(42)
        );
        // Limits that can't be read hold the call back, and say why.
        let limits = usage.join(crate::usage::LIMITS_FILE);
        std::fs::write(&limits, "not json").unwrap();
        let mut unread = Trail::new(None, "session-1", "run-3").counting_in(&usage);
        assert_eq!(
            unread.admit(&request, now, false, true, None).err(),
            Some(crate::usage::Held::Unreadable)
        );
        assert!(unread.summary().is_some());
        crate::usage::set_limits(
            &usage,
            &hatchling_core::ui::UsageLimits {
                daily_tokens: Some(42),
                ..hatchling_core::ui::UsageLimits::default()
            },
        )
        .unwrap();
        // An embedding refused is refused, and isn't a model call refused.
        let mut other = Trail::new(None, "session-1", "run-2").counting_in(&usage);
        assert!(other.admit(&request, now, false, false, None).is_err());
        assert_eq!(other.summary(), None);
        assert_eq!(
            trail.summary(),
            Some(SubagentEvent::RunSummary {
                cell_id: s("run-1"),
                chat: false,
                skills: Vec::new(),
                tools: Vec::new(),
                model_calls: 1,
                model_calls_refused: 1,
                refusals: Vec::new(),
                peak_input_tokens: 40,
                output_tokens: 2,
                thinking_off: 0,
                said: 0,
                did: hatchling_core::run_record::Did::default(),
                context_window: None,
                model_on_cpu: None,
                memory_low: false,
                model: None,
                chat_id: None,
                context_parts: None,
                answers: 0,
                answered_in: Vec::new(),
                looked_in: Vec::new(),
            })
        );
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// A model call with thinking turned off after one that thought is
    /// counted, and only then: the owner's own setting, off from the first
    /// call, never is (#876). Whatever names off counts; nothing else does.
    #[test]
    fn thinking_turned_off_after_a_call_that_thought_is_counted() {
        let usage =
            std::env::temp_dir().join(format!("hatchling-trail-thinking-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&usage);
        let now = hatchling_scheduler::Timestamp::now().as_second();
        let request = |body: &str| hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
            surrogate_b64: String::new(),
        };
        let reply = |status| hatchling_egress::EgressResponse {
            status,
            headers: Vec::new(),
            body: br#"{"model":"m","usage":{"prompt_tokens":40,"completion_tokens":2}}"#.to_vec(),
        };
        let thought = r#"{"model":"m","messages":[]}"#;
        let off = r#"{"model":"m","reasoning":{"enabled":false,"effort":"none"}}"#;
        let off_of = |calls: &[&str]| {
            let mut trail = Trail::new(None, "session", "run").counting_in(&usage);
            for body in calls {
                trail.count(&request(body), &reply(200), now);
            }
            match trail.summary() {
                Some(SubagentEvent::RunSummary { thinking_off, .. }) => thinking_off,
                _ => u32::MAX,
            }
        };
        assert_eq!(
            off_of(&[thought, off, off]),
            2,
            "turned off after it thought"
        );
        assert_eq!(off_of(&[thought, thought]), 0);
        assert_eq!(
            off_of(&[off, off, off]),
            0,
            "the owner's setting, from the first call"
        );
        assert_eq!(off_of(&[off, thought, off]), 1);
        for named in [
            r#"{"reasoning":{"enabled":false}}"#,
            r#"{"reasoning":{"effort":"none"}}"#,
        ] {
            assert_eq!(off_of(&[thought, named]), 1, "{named}");
        }
        for not_off in [
            r#"{"reasoning":{"enabled":true,"effort":"high"}}"#,
            r#"{"reasoning":{"effort":"low"}}"#,
            r#"{"reasoning":false}"#,
            r#"{"enabled":false}"#,
            "not json",
        ] {
            assert_eq!(off_of(&[thought, not_off]), 0, "{not_off}");
        }
        // A call its server failed on isn't a model call answered.
        let mut failed = Trail::new(None, "session", "run").counting_in(&usage);
        failed.count(&request(thought), &reply(200), now);
        failed.count(&request(off), &reply(500), now);
        assert!(matches!(
            failed.summary(),
            Some(SubagentEvent::RunSummary {
                thinking_off: 0,
                said: 0,
                ..
            })
        ));
        let _ = std::fs::remove_dir_all(&usage);
    }

    /// What filled the largest prompt is the broker's split of the request
    /// it forwarded (WO-056): the parts sum to the server's count, a smaller
    /// call later doesn't replace them and a larger one does, and the
    /// summary names the model and the chat.
    #[test]
    fn the_largest_prompt_is_split_from_the_request_forwarded() {
        let mut trail = Trail::new(None, "session-1", "run-1")
            .of_chat(true)
            .in_chat(Some(s("main")))
            .asking(Some("http://127.0.0.1:9/v1"), Some("gemma4:12b"));
        let request = |body: &serde_json::Value| hatchling_egress::EgressRequest {
            method: s("POST"),
            destination: s("localhost:11434"),
            path: s("/v1/chat/completions"),
            headers: Vec::new(),
            body: serde_json::to_vec(body).unwrap(),
            surrogate_b64: String::new(),
        };
        let reply = |read: u64| hatchling_egress::EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: format!(
                r#"{{"model":"m","usage":{{"prompt_tokens":{read},"completion_tokens":1}}}}"#
            )
            .into_bytes(),
        };
        let system = serde_json::json!({"role": "system", "content": "x".repeat(300)});
        let memory = serde_json::json!({"role": "user", "content": format!("[RECALLED-MEMORY 0a]\n{}", "m".repeat(80))});
        let owner = serde_json::json!({"role": "user", "content": "hi"});
        let first = serde_json::json!({"messages": [system, memory, owner]});
        trail.count(&request(&first), &reply(1000), 1);
        let parts = |trail: &Trail| {
            if let Some(SubagentEvent::RunSummary {
                context_parts,
                model,
                chat_id,
                ..
            }) = trail.summary()
            {
                (context_parts, model, chat_id)
            } else {
                (None, None, None)
            }
        };
        let (split, model, chat) = parts(&trail);
        let split = split.unwrap();
        assert_eq!(
            split.system + split.tools + split.memory + split.conversation,
            1000
        );
        assert!(
            split.system > split.memory && split.memory > split.conversation,
            "{split:?}"
        );
        assert_eq!(split.tools, 0);
        assert_eq!(
            (model.as_deref(), chat.as_deref()),
            (Some("gemma4:12b"), Some("main"))
        );
        // A smaller call after doesn't replace what filled the largest.
        let smaller = serde_json::json!({"messages": [owner]});
        trail.count(&request(&smaller), &reply(400), 2);
        assert_eq!(parts(&trail).0, Some(split));
        // A larger one does.
        trail.count(&request(&smaller), &reply(2000), 3);
        assert_eq!(
            parts(&trail).0,
            Some(Box::new(hatchling_core::subagent::ContextParts {
                conversation: 2000,
                ..hatchling_core::subagent::ContextParts::default()
            }))
        );
        // One in another API's shape is split by its own: here a Messages
        // call, whose system prompt isn't one of its messages (WO-066).
        let messages = serde_json::json!({
            "system": [{"type": "text", "text": "x".repeat(300)}], "messages": [owner],
        });
        let to_messages = hatchling_egress::EgressRequest {
            path: s("/v1/messages"),
            ..request(&messages)
        };
        trail.count(&to_messages, &reply(3000), 4);
        let split = parts(&trail).0.unwrap();
        assert!(split.system > 2000, "{split:?}");
        assert_eq!(split.system + split.conversation, 3000);
        // The largest yet, in a body the broker can't read, has no parts:
        // a smaller one's aren't its.
        let unread = hatchling_egress::EgressRequest {
            body: b"not json".to_vec(),
            ..request(&smaller)
        };
        trail.count(&unread, &reply(4000), 5);
        assert_eq!(parts(&trail).0, None);
    }

    /// When the session ends, its summary is written to the activity log
    /// once, as the run's event; a session that did nothing writes none.
    #[test]
    fn an_ended_session_writes_its_summary() {
        let log = std::env::temp_dir().join(format!("hatchling-trail-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&log);
        drop(Trail::new(Some(log.clone()), "quiet", "run-0"));
        assert!(!log.exists(), "nothing to say");
        let mut trail = Trail::new(Some(log.clone()), "session-1", "run-1");
        trail.note(
            Some(ToolUse::IdeaSuggest),
            &SessionResponse::Suggest(SuggestResult::Suggested),
        );
        drop(trail);
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "{text}");
        let event: ActivityEvent = serde_json::from_str(lines.first().unwrap()).unwrap();
        assert_eq!(
            (event.event_id.as_str(), event.run_id.as_str()),
            ("session-1:summary", "session-1")
        );
        assert!(matches!(
            event.kind,
            SubagentEvent::RunSummary { ref tools, .. } if tools.len() == 1
        ));
        let _ = std::fs::remove_file(&log);
    }

    /// The window in each summary written to `log`, in order, and how
    /// many events it holds in all.
    fn windows_in(log: &Path) -> (Vec<Option<u32>>, usize) {
        let text = std::fs::read_to_string(log).unwrap();
        let windows = text
            .lines()
            .filter_map(|line| {
                let event: ActivityEvent = serde_json::from_str(line).unwrap();
                let SubagentEvent::RunSummary { context_window, .. } = event.kind else {
                    return None;
                };
                Some(context_window)
            })
            .collect();
        (windows, text.lines().count())
    }

    /// A session that called the model asks its server the window when
    /// it ends, and the server's is used over the declared one; one that
    /// didn't call it doesn't ask, and when the server doesn't say, the
    /// declared window stands.
    #[test]
    fn an_ended_session_learns_the_window_from_the_models_server() {
        let log =
            std::env::temp_dir().join(format!("hatchling-trail-window-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&log);
        let (address, served) = crate::model_window::answering(vec![crate::model_window::loaded(
            r#"{"name":"m","context_length":16384}"#,
        )]);
        let endpoint = format!("http://{address}/v1");
        let trail = |id: &str, endpoint: &str| {
            Trail::new(Some(log.clone()), id, "run-1")
                .with_window(Some(32768))
                .asking(Some(endpoint), Some("m"))
        };
        let mut quiet = trail("no-calls", &endpoint);
        quiet.note(
            Some(ToolUse::IdeaSuggest),
            &SessionResponse::Suggest(SuggestResult::Suggested),
        );
        drop(quiet);
        let mut called = trail("called", &endpoint);
        called.model_call(Some(40), Some(2));
        drop(called);
        let heads = served.join().unwrap();
        assert_eq!(
            heads.len(),
            1,
            "only the session that called the model asked"
        );
        assert!(
            heads
                .first()
                .is_some_and(|head| head.starts_with("GET /api/ps ")),
            "{heads:?}"
        );
        let refusing = crate::test_port::RefusingPort::new();
        let mut unsaid = trail("unsaid", &format!("http://{}/v1", refusing.addr()));
        unsaid.model_call(Some(40), Some(2));
        drop(unsaid);
        let mut unasked =
            Trail::new(Some(log.clone()), "unasked", "run-1").with_window(Some(32768));
        unasked.model_call(Some(40), Some(2));
        drop(unasked);
        assert_eq!(
            windows_in(&log),
            (vec![Some(32768), Some(16384), Some(32768), Some(32768)], 4)
        );
        let _ = std::fs::remove_file(&log);
    }

    /// A session that called the model records how it fit, as the
    /// model's server says, and whether the computer was low on memory;
    /// one that didn't call it reads neither.
    #[test]
    fn an_ended_session_records_how_the_model_fit() {
        let (address, served) = crate::model_window::answering(vec![crate::model_window::loaded(
            r#"{"name":"m","context_length":131072,"size":10700000000,"size_vram":9800000000}"#,
        )]);
        let endpoint = format!("http://{address}/v1");
        let mut called = Trail::new(None, "called", "run-1")
            .asking(Some(&endpoint), Some("m"))
            .reading_memory(|| Some((1, 100)));
        called.model_call(Some(40), Some(2));
        called.learn_window();
        served.join().unwrap();
        assert!(matches!(
            called.summary(),
            Some(SubagentEvent::RunSummary {
                context_window: Some(131_072),
                model_on_cpu: Some(900_000_000),
                memory_low: true,
                ..
            })
        ));
        let mut roomy = Trail::new(None, "roomy", "run-1").reading_memory(|| Some((50, 100)));
        roomy.model_call(Some(40), Some(2));
        roomy.learn_window();
        assert!(matches!(
            roomy.summary(),
            Some(SubagentEvent::RunSummary {
                model_on_cpu: None,
                memory_low: false,
                ..
            })
        ));
        let mut quiet = Trail::new(None, "quiet", "run-1").reading_memory(|| Some((1, 100)));
        quiet.note(
            Some(ToolUse::IdeaSuggest),
            &SessionResponse::Suggest(SuggestResult::Suggested),
        );
        quiet.learn_window();
        assert!(matches!(
            quiet.summary(),
            Some(SubagentEvent::RunSummary {
                memory_low: false,
                ..
            })
        ));
    }

    /// Every answer is done, put to the owner, refused, or failed.
    #[test]
    fn each_answer_ends_one_way() {
        use Ending::{Asked, Done, Failed, Refused};
        let cases = [
            (SessionResponse::Egress(EgressResult::EgressError), Failed),
            (SessionResponse::Channel(ChannelResult::Sent), Done),
            (
                SessionResponse::Channel(ChannelResult::ChannelError),
                Failed,
            ),
            (SessionResponse::Memory(MemoryResult::Proposed), Asked),
            (SessionResponse::Memory(MemoryResult::MemoryError), Failed),
            (
                SessionResponse::Skill(SkillResult::CapabilityDenied),
                Refused,
            ),
            (SessionResponse::Skill(SkillResult::SkillError), Failed),
            (SessionResponse::Goals(GoalsResult::GoalChanged), Done),
            (SessionResponse::Goals(GoalsResult::LimitReached), Refused),
            (SessionResponse::Goals(GoalsResult::GoalsError), Failed),
            (SessionResponse::Schedule(ScheduleResult::Dismissed), Done),
            (
                SessionResponse::Schedule(ScheduleResult::KeepsRunning { on: true }),
                Done,
            ),
            (SessionResponse::Schedule(ScheduleResult::Denied), Refused),
            (
                SessionResponse::Schedule(ScheduleResult::ScheduleError),
                Failed,
            ),
            (SessionResponse::Hook(HookResult::Cancelled), Done),
            (SessionResponse::Hook(HookResult::Denied), Refused),
            (SessionResponse::Hook(HookResult::HookError), Failed),
            (
                SessionResponse::Artifact(ArtifactResult::UnknownBuild),
                Done,
            ),
            (SessionResponse::Artifact(ArtifactResult::Denied), Refused),
            (
                SessionResponse::Artifact(ArtifactResult::ArtifactError),
                Failed,
            ),
            (SessionResponse::Space(SpaceResult::Removed), Done),
            (SessionResponse::Space(SpaceResult::Denied), Refused),
            (SessionResponse::Space(SpaceResult::SpaceError), Failed),
            (
                SessionResponse::Subagent(SubagentResult::SubagentError),
                Failed,
            ),
            (SessionResponse::Web(WebResult::Off), Refused),
            (
                SessionResponse::Web(WebResult::Refused {
                    reason: s(crate::web_ops::OVER_UNHEARD),
                }),
                Failed,
            ),
            (
                SessionResponse::Web(WebResult::Refused { reason: s("no") }),
                Refused,
            ),
            (
                SessionResponse::Browser(BrowserResult::Refused {
                    reason: s(crate::web_ops::OVER_UNDONE),
                }),
                Failed,
            ),
            (
                SessionResponse::Browser(BrowserResult::Refused { reason: s("no") }),
                Refused,
            ),
            (SessionResponse::Browser(BrowserResult::Closed), Done),
            (
                SessionResponse::Browser(BrowserResult::CodeDeclined),
                Refused,
            ),
            (SessionResponse::Suggest(SuggestResult::Suggested), Done),
            (
                SessionResponse::Suggest(SuggestResult::Unasked { reason: s("full") }),
                Refused,
            ),
        ];
        for (response, ending) in cases {
            assert_eq!(ending_of(&response), ending, "{response:?}");
        }
    }

    /// A command that ran, a page that was read and a search that was
    /// made are done; what the session may not ask is refused; a Room
    /// that couldn't answer, a file that couldn't be read and a search
    /// that couldn't be made are failures.
    #[test]
    fn each_answer_about_the_room_ends_one_way() {
        use Ending::{Done, Failed, Refused};
        let cases = [
            (
                SessionResponse::Room(RoomResult::Running {
                    job: s("j"),
                    ran_ms: 1,
                }),
                Done,
            ),
            (
                SessionResponse::Room(RoomResult::Page {
                    path: s("/a"),
                    from: 1,
                    text: s("x"),
                    more: false,
                    cut: false,
                    size: 1,
                }),
                Done,
            ),
            (
                SessionResponse::Room(RoomResult::Found {
                    path: s("/a"),
                    text: String::new(),
                    more: true,
                }),
                Done,
            ),
            (
                SessionResponse::Room(RoomResult::NoSearch { reason: s("none") }),
                Failed,
            ),
            (
                SessionResponse::Room(RoomResult::Refused { reason: s("no") }),
                Refused,
            ),
            (
                SessionResponse::Room(RoomResult::Unknown { job: s("j") }),
                Refused,
            ),
            (
                SessionResponse::Room(RoomResult::NoPage { reason: s("none") }),
                Failed,
            ),
            (
                SessionResponse::Room(RoomResult::Lost {
                    job: s("j"),
                    why: s("gone"),
                }),
                Failed,
            ),
            (
                SessionResponse::Room(RoomResult::Failed {
                    reason: s("why"),
                    job: None,
                }),
                Failed,
            ),
        ];
        for (response, ending) in cases {
            assert_eq!(ending_of(&response), ending, "{response:?}");
        }
    }

    /// A file that was written and an edit that was made are done; a
    /// change that isn't known to have been made is a failure.
    #[test]
    fn a_change_to_a_file_ends_as_done_or_failed() {
        use Ending::{Done, Failed};
        let wrote = SessionResponse::Room(RoomResult::Wrote {
            path: s("/a"),
            bytes: 1,
            replaced: true,
        });
        assert_eq!(ending_of(&wrote), Done);
        let edited = SessionResponse::Room(RoomResult::Edited {
            path: s("/a"),
            replaced: 1,
            line: 1,
            bytes: 1,
        });
        assert_eq!(ending_of(&edited), Done);
        let none = SessionResponse::Room(RoomResult::NoChange { reason: s("no") });
        assert_eq!(ending_of(&none), Failed);
        // A file handed over is done; one that wasn't, a failure.
        let handed = SessionResponse::Room(RoomResult::HandedOver {
            name: s("a.txt"),
            bytes: 1,
        });
        assert_eq!(ending_of(&handed), Done);
        let folder = SessionResponse::Room(RoomResult::FolderHandedOver {
            name: s("site"),
            files: 2,
            bytes: 1,
            left_out: hatchling_core::LeftOut::default(),
        });
        assert_eq!(ending_of(&folder), Done);
        let unhanded = SessionResponse::Room(RoomResult::NotHandedOver { reason: s("no") });
        assert_eq!(ending_of(&unhanded), Failed);
    }

    /// A run's session finds the store's activity log through its
    /// follow-up; with neither, there's none.
    #[test]
    fn a_runs_activity_goes_to_the_stores_log() {
        let mut config = crate::api_auth::tests::owner_config(None);
        assert_eq!(activity_log(&config), None);
        config.scheduler.followup = Some(crate::FollowupScope {
            root: PathBuf::from("/srv/h/schedules"),
            run: s("t"),
            grants: Vec::new(),
            channel: s("local"),
            depth: 0,
            ask: String::new(),
        });
        assert_eq!(
            activity_log(&config),
            Some(PathBuf::from("/srv/h/schedules.activity"))
        );
        if let Some(followup) = config.scheduler.followup.as_mut() {
            followup.root = PathBuf::new();
        }
        assert_eq!(activity_log(&config), None);
        config.scheduler.root = PathBuf::from("/srv/h/s");
        assert_eq!(
            activity_log(&config),
            Some(PathBuf::from("/srv/h/s.activity"))
        );
    }

    /// A run's session sums the input tokens of the model calls answered;
    /// once they reach its budget, the next is refused and noted. The call
    /// that crossed it finished (WO-051).
    #[test]
    fn a_runs_calls_are_refused_once_they_reach_its_budget() {
        let mut trail = Trail::new(None, "session-1", "run-1").with_budget(Some(100));
        assert_eq!(trail.over_budget(), None, "nothing spent");
        trail.model_call(Some(60), Some(1));
        assert_eq!(trail.over_budget(), None, "60 of 100");
        trail.model_call(Some(50), Some(1));
        assert_eq!(
            trail.over_budget(),
            Some(100),
            "110 of 100: the next is refused"
        );
        trail.model_call(None, None);
        assert_eq!(
            trail.over_budget(),
            Some(100),
            "a call reporting nothing spends nothing"
        );
        let mut exact = Trail::new(None, "session-2", "run-2").with_budget(Some(100));
        exact.model_call(Some(100), None);
        assert_eq!(exact.over_budget(), Some(100), "reached exactly");
        let mut unbounded = Trail::new(None, "session-3", "run-3");
        unbounded.model_call(Some(u64::MAX), None);
        assert_eq!(unbounded.over_budget(), None, "no budget, no refusal");
        let Some(SubagentEvent::RunSummary {
            model_calls_refused,
            ..
        }) = trail.summary()
        else {
            unreachable!("a run's summary");
        };
        assert_eq!(model_calls_refused, 2, "each refusal noted");
    }

    /// A run on `model` at `endpoint`, held to `budget`, a cached token at
    /// `share` of one, and a call of its to its own model that asks `path`.
    fn counting_run(
        (endpoint, model): (&str, &str),
        budget: u64,
        share: CachedShare,
        path: &str,
    ) -> (Trail, hatchling_egress::EgressRequest) {
        let trail = Trail::new(None, "session", "run")
            .asking(Some(endpoint), Some(model))
            .own_model(true)
            .with_budget(Some(budget))
            .with_cached_share(share);
        let server = crate::model_choice::destination(endpoint).unwrap();
        let mut request = model_call(&server, model);
        request.path = s(path);
        (trail, request)
    }

    /// A reply that says `usage`, as `api` sends it: the path asked, its stream
    /// to the end, and its stream broken off once it had said that.
    fn streams_of(api: &str, usage: &serde_json::Value) -> (&'static str, String, String) {
        use serde_json::json;
        let sent = |events: &[serde_json::Value]| -> String {
            events
                .iter()
                .map(|event| format!("data: {event}\n\n"))
                .collect::<Vec<_>>()
                .concat()
        };
        match api {
            "messages" => {
                let start = json!({"type": "message_start", "message":
                    {"id": "msg_1", "type": "message", "role": "assistant", "model": "mine",
                     "content": [], "stop_reason": null, "usage": usage}});
                let error = json!({"type": "error", "error":
                    {"type": "overloaded_error", "message": "Overloaded"}});
                let ended = [
                    start.clone(),
                    json!({"type": "content_block_start", "index": 0,
                           "content_block": {"type": "text", "text": ""}}),
                    json!({"type": "content_block_delta", "index": 0,
                           "delta": {"type": "text_delta", "text": "a"}}),
                    json!({"type": "content_block_stop", "index": 0}),
                    json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"},
                           "usage": usage}),
                    json!({"type": "message_stop"}),
                ];
                ("/v1/messages", sent(&ended), sent(&[start, error]))
            }
            "responses" => {
                let end = |kind: &str, status: &str| {
                    json!({"type": kind, "response":
                        {"id": "resp_1", "object": "response", "model": "mine",
                         "status": status, "output": [], "usage": usage}})
                };
                (
                    "/v1/responses",
                    sent(&[end("response.completed", "completed")]),
                    sent(&[end("response.failed", "failed")]),
                )
            }
            _ => {
                let said = json!({"model": "mine", "choices": [], "usage": usage});
                let ended = [
                    json!({"model": "mine", "choices":
                        [{"index": 0, "delta": {"content": "a"}, "finish_reason": "stop"}]}),
                    said.clone(),
                ];
                (
                    "/v1/chat/completions",
                    sent(&ended) + "data: [DONE]\n\n",
                    sent(&[said]),
                )
            }
        }
    }

    /// What each reply counts toward its run's budget, in each API's words, is
    /// what the agent counts, whole and streamed (#1583), and so for a stream
    /// that broke off once it had said what it read. Its owner sees what it
    /// read. A call that isn't to the run's own model, and a session that has
    /// none, count it in full.
    #[test]
    fn a_cached_token_counts_as_the_agent_counts_it() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../hatchling-core/src/input_tokens_cases.json"
        ))
        .unwrap();
        assert_eq!(cases.len(), 23);
        for case in cases {
            let number = |key: &str| case.get(key).and_then(serde_json::Value::as_u64).unwrap();
            let (read, counts) = (number("read"), number("counts"));
            let usage = case.get("usage").unwrap();
            let (path, ended, broken) =
                streams_of(case.get("api").unwrap().as_str().unwrap(), usage);
            let together =
                |body: &str| hatchling_core::messages_stream::assemble_either(body.as_bytes());
            assert!(together(&ended).is_some(), "{ended}");
            assert!(together(&broken).is_none(), "{broken}");
            let of = ("https://api.anthropic.com/v1", "mine");
            let share = number("share").try_into().unwrap();
            let run = || counting_run(of, 1, share, path);
            let whole = serde_json::json!({"model": "mine", "usage": usage}).to_string();
            for body in [&whole, &ended, &broken] {
                let (mut trail, mut request) = run();
                request.body = br#"{"model":"mine","max_tokens":100}"#.to_vec();
                trail.count(&request, &reply(200, body.as_bytes()), 1_798_034_700);
                assert_eq!(trail.spent, counts, "{case}");
                assert_eq!(trail.spend().input_tokens, read, "{case}");
                assert_eq!(trail.peak_input_tokens, read, "{case}");
            }
            let (mut trail, mut request) = run();
            request.body = br#"{"model":"other"}"#.to_vec();
            trail.count(&request, &reply(200, whole.as_bytes()), 1_798_034_700);
            assert_eq!(trail.spent, read, "another model: {case}");
            let (trail, mut request) = run();
            let mut trail = trail.own_model(false);
            trail.count(&request, &reply(200, whole.as_bytes()), 1_798_034_700);
            assert_eq!(trail.spent, read, "no run's: {case}");
            let (mut trail, _) = run();
            request.destination = s("elsewhere.said.test:443");
            trail.count(&request, &reply(200, whole.as_bytes()), 1_798_034_700);
            assert_eq!(trail.spent, read, "another server: {case}");
        }
    }

    /// A chat's run that reads mostly from the cache goes on past its budget in
    /// tokens sent, and is refused at no more than its budget costs read anew;
    /// a schedule's on the same model is refused where it always was, as is a
    /// chat's whose model's price for a cached token isn't known (#1583).
    #[test]
    fn a_mostly_cached_chat_run_is_refused_at_the_same_cost() {
        use crate::prices::{Provider, Used, priced};
        use crate::run_launcher::{cached_share, run_tokens};
        // As measured on 2026-12-31: nearly all of each call was cached.
        let body = br#"{"usage":{"prompt_tokens":50000,"prompt_tokens_details":{"cached_tokens":48000},"completion_tokens":1}}"#;
        let endpoint = "https://openrouter.ai/api/v1";
        let calls = |chat: bool, model: &str| {
            let share = cached_share(chat, Some(endpoint), Some(model));
            let (mut trail, request) = counting_run(
                (endpoint, model),
                run_tokens(chat),
                share,
                "/api/v1/chat/completions",
            );
            let mut calls = 0_u64;
            while trail.over_budget().is_none() {
                assert!(calls < 1_000, "never refused");
                trail.count(&request, &reply(200, body), 1_798_034_700);
                calls += 1;
            }
            assert_eq!(trail.spend().input_tokens, calls * 50_000);
            calls
        };
        let haiku = "anthropic/claude-haiku-5.5";
        // 6,800 each: 14,750,000 tokens sent.
        assert_eq!(calls(true, haiku), 295);
        assert_eq!(calls(true, "anthropic/claude-unknown"), 40);
        assert_eq!(calls(false, haiku), 4);
        assert_eq!(calls(false, "anthropic/claude-unknown"), 4);
        let cost = |used: Used| priced(Provider::Anthropic, "claude-haiku-5-5", &used).micro_usd;
        let sent = 295
            * cost(Used {
                input: 50_000,
                cache_read: 48_000,
                ..Used::default()
            });
        let anew = 41
            * cost(Used {
                input: 50_000,
                ..Used::default()
            });
        assert!(sent <= anew, "{sent} of {anew}");
    }

    /// A call cut off counts in full, whatever its run's share: nobody says
    /// what of it came from the cache (#1583).
    #[test]
    fn a_call_cut_off_counts_in_full() {
        let (mut trail, mut request) = counting_run(
            ("https://api.anthropic.com/v1", "claude-opus-5-5"),
            1_000,
            1.try_into().unwrap(),
            "/v1/messages",
        );
        request.body.resize(2_997, b' ');
        trail.cut_off(&request, 0, 1_798_034_700, true, &|| None, None);
        assert_eq!((trail.spent, trail.over_budget()), (999, None));
        request.body.resize(3, b' ');
        trail.cut_off(&request, 0, 1_798_034_700, true, &|| None, None);
        assert_eq!(trail.over_budget(), Some(1_000));
        assert_eq!(trail.spend().input_tokens, 1_000);
    }

    /// A reply that doesn't say what it read is counted from what was sent, in
    /// full (#1583).
    #[test]
    fn a_reply_that_says_no_input_counts_in_full() {
        let (mut trail, mut request) = counting_run(
            ("https://api.openai.com/v1", "gpt-6.2-astra"),
            1_000,
            5.try_into().unwrap(),
            "/v1/chat/completions",
        );
        request.body.resize(3_000, b' ');
        let silent = b"data: {\"choices\":[],\"usage\":{\"prompt_tokens_details\":{\"cached_tokens\":900},\"completion_tokens\":3}}\n\n";
        trail.count(&request, &reply(200, silent), 1_798_034_700);
        assert_eq!(trail.spent, 1_000);
    }

    /// A streamed reply is traced put back together, as the reply it
    /// makes; one that won't go back together, or a reply sent whole, as
    /// it came (WO-064).
    #[test]
    fn a_streamed_reply_is_traced_put_back_together() {
        let request = hatchling_egress::EgressRequest {
            method: String::from("POST"),
            destination: String::from("localhost:11434"),
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: b"asked".to_vec(),
            surrogate_b64: String::new(),
        };
        let reply = |body: &[u8]| hatchling_egress::EgressResponse {
            status: 200,
            headers: Vec::new(),
            body: body.to_vec(),
        };
        let streamed: &[u8] = b"data: {\"id\":\"c\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        let broken: &[u8] = b"data: {broken\n\n";
        let whole: &[u8] = b"{\"whole\":1}";
        let messages: &[u8] = br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-x","usage":{"input_tokens":25,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":15}}

event: message_stop
data: {"type":"message_stop"}

"#;
        let responses: &[u8] = br#"event: response.output_item.added
data: {"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg_1","role":"assistant","content":[]}}

event: response.output_text.delta
data: {"type":"response.output_text.delta","output_index":0,"item_id":"msg_1","content_index":0,"delta":"hi"}

event: response.output_item.done
data: {"type":"response.output_item.done","output_index":0,"item":{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"hi"}]}}

event: response.completed
data: {"type":"response.completed","response":{"id":"resp_1","model":"gpt-x","status":"completed","output":[]}}

"#;
        let mut trail = Trail::new(None, "run", "cell").tracing(true, 500);
        for body in [streamed, broken, whole, messages, responses] {
            trail.traced(&request, Some(&reply(body)), 501, 502);
        }
        let (_, _, _, recorder) = trail.take_trace().unwrap();
        let (calls, bodies) = recorder.finish();
        let kept = |at: usize| bodies.get(at).unwrap().reply.as_deref().unwrap();
        let first: serde_json::Value = serde_json::from_slice(kept(0)).unwrap();
        assert_eq!(first, hatchling_model::stream::assemble(streamed).unwrap());
        assert_eq!(first.pointer("/choices/0/message/content").unwrap(), "hi");
        assert_eq!(
            calls.first().unwrap().reply_bytes,
            u64::try_from(kept(0).len()).unwrap()
        );
        assert_eq!((kept(1), kept(2)), (broken, whole));
        // A Messages stream (WO-066) is kept put back together too.
        let fourth: serde_json::Value = serde_json::from_slice(kept(3)).unwrap();
        assert_eq!(
            fourth,
            hatchling_core::messages_stream::assemble(messages).unwrap()
        );
        assert_eq!(fourth.pointer("/content/0/text").unwrap(), "hi");
        // And a Responses one (slice 3).
        let fifth: serde_json::Value = serde_json::from_slice(kept(4)).unwrap();
        assert_eq!(
            fifth,
            hatchling_core::responses_stream::assemble(responses).unwrap()
        );
        assert_eq!(fifth.pointer("/output/0/content/0/text").unwrap(), "hi");
    }
}
