//! Cell lifecycle as typestate.
//!
//! Invariant: an operation that requires preconditions cannot be invoked on
//! a cell that has not checked them, and nothing may touch the broker
//! connection before it exists. The type system enforces this:
//! `Cell<Configured>` only offers [`check_preconditions`](Cell::check_preconditions),
//! `Cell<PreconditionsChecked>` only offers
//! [`connect_broker`](Cell::connect_broker),
//! `Cell<BrokerConnected>` only offers [`authorize`](Cell::authorize),
//! and `Cell<PeerAuthorized>` only offers [`handshake`](Cell::handshake).

use std::marker::PhantomData;
use std::os::unix::net::UnixStream;

use crate::{Apart, BrokerAddress, CapabilityName, Config, Error, egress, handshake, skill};
use hatchling_core::peer_credentials;

/// Marker: configuration loaded, preconditions not yet checked.
#[derive(Debug)]
pub struct Configured;

/// Marker: startup preconditions checked, broker not yet connected.
///
/// The name is honest about what this actually establishes: the broker
/// socket's parent directory exists. Kernel-level isolation (user
/// namespaces, seccomp) is roadmap, not claimed here.
#[derive(Debug)]
pub struct PreconditionsChecked;

/// Marker: connected to the broker.
///
/// The connection is held open for the lifetime of the cell. Nothing has
/// been trusted yet: the peer is unauthorized until [`authorize`](Cell::authorize)
/// passes.
#[derive(Debug)]
pub struct BrokerConnected;

/// Marker: the broker peer is authorized.
///
/// The kernel-reported peer uid matched the configured broker uid. The
/// peer's bytes are still untrusted until the handshake completes.
#[derive(Debug)]
pub struct PeerAuthorized;

/// Marker: the broker handshake completed.
///
/// The cell is fully online. Post-handshake traffic goes through its
/// session methods; the raw handle is [`broker`](Cell::broker).
#[derive(Debug)]
pub struct Ready;

/// An agent cell in a given lifecycle `State`.
///
/// The broker connection, once established, is stored here. The field is
/// `None` until [`connect_broker`](Cell::connect_broker) succeeds; no other
/// state can observe a `Some`, because the field is private, the only
/// transition into connection-holding states always sets it, and the only
/// public accessor is [`Cell<Ready>::broker`].
#[derive(Debug)]
pub struct Cell<State> {
    /// Validated configuration. Always present; lifecycle transitions
    /// never change it.
    config: Config,
    /// The open broker connection, if this state has one.
    broker: Option<UnixStream>,
    /// Lifecycle marker. Zero-sized; exists only at compile time.
    state: PhantomData<State>,
}

impl Cell<Configured> {
    /// Creates a cell from validated configuration.
    #[must_use]
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            broker: None,
            state: PhantomData,
        }
    }

    /// Verifies the preconditions the broker connection depends on,
    /// fail-closed.
    ///
    /// Checks what can be checked honestly at this layer: the broker
    /// socket path is absolute (guaranteed by [`SocketPath`](crate::SocketPath))
    /// and its parent directory exists and is a directory, so a missing
    /// mount or misconfiguration fails here instead of at connect time.
    ///
    /// # Errors
    ///
    /// Returns [`Error::PreconditionFailed`] if any check fails. The cell
    /// must not run in that case.
    pub fn check_preconditions(self) -> Result<Cell<PreconditionsChecked>, Error> {
        // A cell's own connection has no path to check: adopting it checks
        // what it is.
        let BrokerAddress::Socket(socket) = &self.config.broker else {
            return Ok(Cell {
                config: self.config,
                broker: None,
                state: PhantomData,
            });
        };
        let socket = socket.as_path();
        let parent = socket.parent().ok_or_else(|| {
            Error::PreconditionFailed(format!(
                "broker socket {} has no parent directory",
                socket.display()
            ))
        })?;
        if !parent.is_dir() {
            return Err(Error::PreconditionFailed(format!(
                "broker socket parent {} is not a directory",
                parent.display()
            )));
        }
        Ok(Cell {
            config: self.config,
            broker: None,
            state: PhantomData,
        })
    }
}

impl<State> Cell<State> {
    /// Returns the validated configuration. Available in every state:
    /// configuration is immutable and validated once at startup.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// Returns the open broker connection.
    ///
    /// Private contract: only call on states at or past
    /// [`BrokerConnected`]. The field is `Some` in those states by
    /// construction — [`connect_broker`](Cell::connect_broker) is the only
    /// transition that creates them, and it always installs the stream.
    /// The public typestate keeps this honest: the only public
    /// connection accessor is [`Cell<Ready>::broker`].
    ///
    /// # Panics
    ///
    /// Panics if called on a state that cannot hold a connection. Cannot
    /// happen through the public API: the state markers make
    /// `connect_broker` the only path to the states that call this.
    #[allow(
        clippy::expect_used,
        reason = "invariant: connect_broker is the only transition into connection-holding states and always sets the stream"
    )]
    const fn connection(&self) -> &UnixStream {
        self.broker
            .as_ref()
            .expect("broker connection missing on a connected cell")
    }
}

impl Cell<PreconditionsChecked> {
    /// Connects to the broker socket and holds the connection open.
    ///
    /// Synchronous and fail-fast by design: the agent starts once, at
    /// boot, when the broker is either already listening or the machine
    /// is misconfigured. A missing socket, a refusal, or any other I/O
    /// failure is [`Error::BrokerConnect`] and the cell must not run.
    /// There is no retry loop and no degraded brokerless mode — an agent
    /// without its broker is a fail-closed agent.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BrokerConnect`] if the connection cannot be
    /// established.
    pub fn connect_broker(self) -> Result<Cell<BrokerConnected>, Error> {
        let stream = match &self.config.broker {
            BrokerAddress::Socket(socket) => {
                UnixStream::connect(socket.as_path()).map_err(|source| Error::BrokerConnect {
                    socket: socket.clone(),
                    source,
                })?
            }
            BrokerAddress::Connection(fd) => hatchling_sys::net::inherited_unix_stream(*fd)
                .map_err(|source| Error::BrokerConnection {
                    fd: *fd,
                    reason: source.to_string(),
                })?,
        };
        Ok(Cell {
            config: self.config,
            broker: Some(stream),
            state: PhantomData,
        })
    }
}

impl Cell<BrokerConnected> {
    /// Authorizes the broker against kernel-reported peer credentials.
    ///
    /// Reads `SO_PEERCRED` and requires the peer uid to equal the
    /// configured broker uid. The peer pid is logged for audit and never
    /// used for identity: pids are recyclable. Authorization happens
    /// before a single handshake byte is trusted — this is the fix for
    /// the missing-peer-authorization class of flaw, built in from day
    /// one rather than retrofitted. Failure is fail-closed: there is no
    /// path to the handshake with an unauthorized peer.
    ///
    /// # Errors
    ///
    /// Returns [`Error::PeerCredentials`] if the kernel reports nothing,
    /// [`Error::BrokerUnauthorized`] on uid mismatch.
    pub fn authorize(self) -> Result<Cell<PeerAuthorized>, Error> {
        let credentials = peer_credentials(self.connection())?;
        let expected = self.config.broker_uid;
        let actual = credentials.uid();
        if actual != expected {
            return Err(Error::BrokerUnauthorized { expected, actual });
        }
        tracing::info!(
            broker_uid = %actual,
            broker_pid = %credentials.pid(),
            "broker peer authorized"
        );
        Ok(Cell {
            config: self.config,
            broker: self.broker,
            state: PhantomData,
        })
    }
}

impl Cell<PeerAuthorized> {
    /// Performs the broker handshake over the authorized connection.
    ///
    /// Sends `HELLO` and requires a well-formed `WELCOME`. Any I/O
    /// failure, rejection, or protocol violation is fail-closed — the
    /// cell never runs on a handshake it cannot verify.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HandshakeIo`], [`Error::HandshakeRejected`], or
    /// [`Error::HandshakeProtocol`].
    pub fn handshake(self) -> Result<Cell<Ready>, Error> {
        handshake::perform_handshake(self.connection(), &self.config.cell_id)?;
        tracing::info!("broker handshake complete");
        Ok(Cell {
            config: self.config,
            broker: self.broker,
            state: PhantomData,
        })
    }
}

/// What the model is told when its time is nearly up (WO-051), where it is
/// offered no tools: to say where it got to.
pub(crate) const OUT_OF_TIME: &str = "Your time is nearly up: Hatchling ends this run in a moment, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly that you ran out of time before you finished, what you did, what you found, and what is left to do. They can ask you to go on.";

/// What the model is told when its next call would cross its token budget
/// (WO-051), where it is offered no tools: to say where it got to.
pub(crate) const OUT_OF_TOKENS: &str = "Your token budget for this run is nearly spent: the next step would cross it, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly that you reached this run's budget before you finished, what you did, what you found, and what is left to do. They can ask you to go on.";

/// How long before its deadline a run answers: a turn that would start
/// inside it is the run's last (WO-051).
pub(crate) const WRAP_UP: std::time::Duration = std::time::Duration::from_secs(90);

/// How long before its deadline a run no longer waits for a provider that
/// has too many requests: time enough left for an answer (#1066).
pub(crate) const LAST_ASK: std::time::Duration = std::time::Duration::from_secs(30);

/// `early` before a run's `deadline`, when it's `now` (Unix seconds), and
/// now if that's already past.
fn before_at(deadline: i64, early: std::time::Duration, now: i64) -> std::time::Instant {
    let left = u64::try_from(deadline.saturating_sub(now)).unwrap_or(0);
    std::time::Instant::now() + std::time::Duration::from_secs(left).saturating_sub(early)
}

/// [`before_at`], by the clock: `early` before a run's `deadline` (Unix
/// seconds).
pub(crate) fn before(deadline: i64, early: std::time::Duration) -> std::time::Instant {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    before_at(deadline, early, i64::try_from(now).unwrap_or(i64::MAX))
}

/// What the model is told when its next request wouldn't fit its window
/// (WO-051), where it is offered no tools: to say where it got to.
pub(crate) const OUT_OF_ROOM: &str = "Your context is full: the next step wouldn't fit the model's window, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly that you ran out of room before you finished, what you did, what you found, and what is left to do. They can ask you to go on, or start a new conversation for the rest.";

/// What the model is told on a run's last step, where it is offered no
/// tools: to say where it got to, so a run out of steps leaves the person
/// with what was done and what wasn't.
pub(crate) const LAST_STEP: &str = "This is your last step: you have no tool calls left in this reply, so don't call a tool. Tell the person plainly that you ran out of steps before you finished, what you did, what you found, and what is left to do. They can ask you to go on.";

/// What the model is told when it keeps making a call that fails the same
/// way (#1051).
pub(crate) const REPEATING: &str = "You've now made the same call and got the same error several times in a row. Making it again won't help. Read the error, then try something different, or tell the person what's stopping you.";

/// What the model is told when it goes on making it (#1051), where it is
/// offered no tools: to say what stopped it.
pub(crate) const REPEATED: &str = "You kept making calls that fail the same way, so you have no tool calls left in this reply; don't call a tool. Tell the person plainly what you were trying to do, the error that stopped you, what you did before that, and what is left to do.";

impl Cell<Ready> {
    /// Returns the open broker connection. Post-handshake traffic goes
    /// through the session methods below; the raw handle remains for
    /// future protocol extensions.
    #[must_use]
    pub const fn broker(&self) -> &UnixStream {
        self.connection()
    }

    /// Runs the skill with the exact id `skill` (`name@version`) on
    /// `input`, exercising `capability`, through the broker's skill
    /// session. The output is untrusted.
    ///
    /// # Errors
    ///
    /// See [`skill::invoke`].
    pub fn skill_invoke(
        &self,
        skill: &str,
        capability: &CapabilityName,
        input: &str,
    ) -> Result<String, Error> {
        skill::invoke(self.connection(), skill, capability, input)
    }

    /// Mints an egress surrogate for `destination`.
    ///
    /// The broker checks the peer's grant for the destination, then the
    /// egress allowlist. The surrogate is bound to (`peer_uid`,
    /// `destination`, `expiry`) and is valid for `ttl_secs` seconds.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EgressDenied`] if the broker holds no grant or
    /// the destination is not on the allowlist,
    /// [`Error::EgressFailed`] on a broker-side failure,
    /// [`Error::EgressIo`] on transport failure, or
    /// [`Error::EgressProtocol`] on a malformed broker reply.
    pub fn egress_mint_surrogate(&self, destination: &str, ttl_secs: u64) -> Result<String, Error> {
        egress::mint_surrogate(self.connection(), destination, ttl_secs)
    }

    /// Performs an outbound HTTP request through the broker-mediated
    /// egress proxy, using a previously minted surrogate.
    ///
    /// The agent never touches the network and never holds a real
    /// credential: the broker validates the surrogate, checks the
    /// allowlist, swaps in the real credential, and forwards the
    /// request.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EgressDenied`] if the surrogate is invalid or
    /// the destination is not allowed, [`Error::EgressFailed`] on a
    /// broker-side failure, [`Error::EgressIo`] on transport failure, or
    /// [`Error::EgressProtocol`] on a malformed broker reply.
    pub fn egress_request(
        &self,
        surrogate_b64: &str,
        method: &str,
        destination: &str,
        path: &str,
        headers: Vec<(String, String)>,
        body: &[u8],
    ) -> Result<egress::EgressResponse, Error> {
        egress::egress_request(
            self.connection(),
            surrogate_b64,
            method,
            destination,
            path,
            headers,
            body,
        )
    }

    /// Run the agent tool-calling loop against `model`.
    ///
    /// Builds the registry from the broker-mediated built-ins
    /// (`skill_invoke`, the Room, memory, the web) and drives the loop to a
    /// final answer within `budget`. Every tool effect goes through
    /// the peer-authorized broker session; the loop adds no new
    /// trust surface. Recalled memory comes from the broker-backed
    /// provider (tagged items, user + project scopes); a recall
    /// failure is fail-closed on the recall path and never blocks
    /// the task.
    ///
    /// # Errors
    ///
    /// Returns [`hatchling_loop::Error`] variants per the loop's
    /// contract: budget exhaustion stops fail-closed; an unknown tool
    /// or invalid arguments run nothing and are told to the model, and
    /// stop fail-closed once they come more often than
    /// [`hatchling_loop::CONTRACT_SLIPS`] allows; tool execution
    /// failures feed back to the model.
    pub fn run_loop(
        &self,
        kind: hatchling_loop::PromptKind,
        model: &dyn hatchling_loop::Model,
        request: String,
        budget: hatchling_loop::LoopBudget,
    ) -> Result<hatchling_loop::LoopResult, hatchling_loop::Error> {
        self.run_loop_delegating(kind, model, request, budget, None)
    }

    /// Registers in `registry` the tool groups the broker says are on
    /// (all of them, from an older broker that says nothing).
    /// Whether the run is offered `group`: unless the broker's list of
    /// tool groups leaves it out.
    fn offers(&self, group: hatchling_core::run_tools::ToolGroup) -> bool {
        self.config()
            .run_tools
            .as_ref()
            .is_none_or(|on| on.contains(&group))
    }

    /// Whether the subagents' tools are offered. Not in a run the broker
    /// started, which is told its tool groups: a chat's or a scheduled one
    /// has nothing to start one with, and each try would be refused
    /// (#1556). An agent started by hand is, and the broker still decides.
    const fn starts_subagents(&self) -> bool {
        self.config().run_tools.is_none()
    }

    /// Whether the broker says that the run has a computer, which a script
    /// for a schedule is taken out of (WO-079).
    fn has_computer(&self) -> bool {
        self.config()
            .run_tools
            .as_ref()
            .is_some_and(|on| on.contains(&hatchling_core::run_tools::ToolGroup::Room))
    }

    fn offer_groups<'s>(
        &'s self,
        registry: &mut hatchling_loop::ToolRegistry<'s>,
        running: &'s crate::room::Running,
        (noted, looks, names): (
            &std::sync::Arc<std::sync::atomic::AtomicBool>,
            &std::sync::Arc<crate::tools::MemoryLooks>,
            &std::sync::Arc<hatchling_memory::ShortIds>,
        ),
        made: &std::sync::Arc<crate::weaker_tests::Made>,
    ) {
        // Skills, the web, search and a browser only when the operator
        // turned them on: a tool the broker can only refuse costs a small
        // model a turn, and room in its prompt.
        let on = |group| self.offers(group);
        if on(hatchling_core::run_tools::ToolGroup::Skills) {
            registry.register(Box::new(crate::tools::SkillInvokeTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::SkillListTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::SkillReadTool::new(
                self.connection(),
            )));
        }
        if on(hatchling_core::run_tools::ToolGroup::Schedule) {
            registry.register(Box::new(crate::tools::SchedulePropose::with_scripts(
                self.connection(),
                self.has_computer(),
            )));
        }
        if on(hatchling_core::run_tools::ToolGroup::Memory) {
            crate::tools::register_memory_naming(
                registry,
                self.connection(),
                (noted, looks),
                names,
            );
        }
        if on(hatchling_core::run_tools::ToolGroup::Suggest) {
            registry.register(Box::new(crate::tools::IdeaSuggestTool::new(
                self.connection(),
            )));
        }
        if on(hatchling_core::run_tools::ToolGroup::Goals) {
            registry.register(Box::new(crate::tools::GoalsReadTool::new(
                self.connection(),
            )));
        }
        if on(hatchling_core::run_tools::ToolGroup::Web) {
            registry.register(Box::new(crate::tools::WebFetchTool::new(self.connection())));
        }
        if on(hatchling_core::run_tools::ToolGroup::Search) {
            registry.register(Box::new(crate::tools::WebSearchTool::new(
                self.connection(),
            )));
        }
        if on(hatchling_core::run_tools::ToolGroup::Room) {
            registry.register(Box::new(crate::tools::RunTool::new(
                self.connection(),
                running,
            )));
            registry.register(Box::new(crate::tools::RunCheckTool::new(
                self.connection(),
                running,
            )));
            registry.register(Box::new(crate::tools::RunStopTool::new(
                self.connection(),
                running,
            )));
            registry.register(Box::new(crate::tools::SearchTool::new(self.connection())));
            crate::tools::register_changes(
                registry,
                self.connection(),
                running,
                std::sync::Arc::clone(made),
            );
        }
        // Handing the owner a file goes with its computer, where the
        // broker keeps a Library for it (WO-041).
        if on(hatchling_core::run_tools::ToolGroup::Room)
            && on(hatchling_core::run_tools::ToolGroup::Files)
        {
            registry.register(Box::new(crate::tools::GiveFileTool::new(self.connection())));
            registry.register(Box::new(crate::tools::GiveFolderTool::new(
                self.connection(),
            )));
        }
        if on(hatchling_core::run_tools::ToolGroup::Browser) {
            registry.register(Box::new(crate::tools::BrowserOpenTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::BrowserReadTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::BrowserActTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::BrowserAllowTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::BrowserSignInTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::BrowserAskCodeTool::new(
                self.connection(),
            )));
            registry.register(Box::new(crate::tools::BrowserCloseTool::new(
                self.connection(),
            )));
        }
    }

    /// [`run_loop`](Self::run_loop), able to delegate
    ///: child agents' budgets come out of this run's own step
    /// ledger, `model_grant` (the run's model endpoint) goes to every
    /// child so it can think, and when the run ends, however it ends,
    /// every child it left running is killed.
    pub(crate) fn run_loop_delegating(
        &self,
        kind: hatchling_loop::PromptKind,
        model: &dyn hatchling_loop::Model,
        request: String,
        budget: hatchling_loop::LoopBudget,
        model_grant: Option<hatchling_core::ScheduleGrant>,
    ) -> Result<hatchling_loop::LoopResult, hatchling_loop::Error> {
        let ledger = std::sync::Arc::new(hatchling_loop::StepLedger::new(budget.max_steps));
        let children = crate::subagent::Children::default();
        // The programs the run has going in its computer: an answer given
        // with one still running is held back, and the model told.
        let running = crate::room::Running::new();
        // Set once a memory proposal goes through: what the answer may
        // say it kept (#811).
        let noted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let memory_on = self.offers(hatchling_core::run_tools::ToolGroup::Memory);
        // No raw egress tool: the model has no surrogate to send, so the
        // broker could only refuse it (#969). The web is web_fetch,
        // web_search and the browser, which put a new site to the owner.
        let mut registry = hatchling_loop::ToolRegistry::new();
        // What the run changed: its answer is then asked after the owner's
        // conditions (#1328).
        let made = std::sync::Arc::new(crate::weaker_tests::Made::default());
        let looks = std::sync::Arc::default();
        // What the model knows memories by (#1538).
        let names = std::sync::Arc::new(hatchling_memory::ShortIds::default());
        self.offer_groups(&mut registry, &running, (&noted, &looks, &names), &made);
        let conditions = self.conditions(&request);
        // A chat turn told the operator's builders proposes builds from
        // ideas, for the owner to approve (WO-032).
        for tool in crate::tools::IdeaTool::all(self.connection(), &self.config().run_builders) {
            registry.register(Box::new(tool));
        }
        if self.starts_subagents() {
            registry.register(Box::new(crate::tools::SpawnSubagentTool::new(
                self.connection(),
                std::sync::Arc::clone(&ledger),
                &children,
                model_grant,
            )));
            registry.register(Box::new(
                crate::tools::SubagentResultTool::new(self.connection(), &children)
                    .naming(std::sync::Arc::clone(&names)),
            ));
            registry.register(Box::new(crate::tools::KillSubagentTool::new(
                self.connection(),
                &children,
            )));
        }
        // What this install allows, said to the model from the broker's
        // word, so it neither offers nor tries what's off.
        let note = crate::capabilities::note(self.config().run_tools.as_ref());
        let asking = hatchling_loop::Loop::new(&registry, kind)
            .with_system_note(&note)
            .with_now(self.config().run_now.as_deref());
        let asking = match self.config().run_apart {
            Apart::ReadsOthers => asking.with_system_note(crate::capabilities::APART_USES),
            Apart::Alone => asking.with_system_note(crate::capabilities::APART),
            Apart::Shares => asking,
        };
        // Which model runs it, from the broker's settings (WO-056).
        let asking = asking.with_model(
            self.config().model_name.as_deref(),
            self.config().model_endpoint.as_deref(),
        );
        // The skills the owner enabled, from the broker's list at the
        // run's start, fenced as data (WO-046).
        let skills = self.skills_note();
        let asking = match &skills {
            Some(skills) => asking.with_system_note(skills),
            None => asking,
        };
        // A chat run is given what its owner sends while it works. No
        // other run asks: the broker would give it nothing.
        // A chat's answer is held once when it says it kept something about
        // the owner that no memory call did (#811), once when it says nothing
        // is known and nothing was searched, once when the run changed
        // a file and the owner set conditions (#1328), once when a script was
        // changed and not run since (#917), and once for each of the two kinds
        // of code its computer can't run (#1452). With the two for a program
        // still going that's eight at most, and one note has all it can.
        // Another run's task holds words that aren't the owner's, and it has
        // no computer.
        let asking = if self.config().run_chat {
            asking
                .with_system_note(crate::chat::NOTE)
                .with_more(Box::new(|| self.more(&conditions)))
                // It can't tell that the answer is wrong, so that one stands
                // when no other comes.
                .with_last_look(Box::new(|answer| {
                    crate::unsearched::note(answer, looks.has_searched(), memory_on)
                }))
                .with_last_look(Box::new(|_| {
                    let also = || running.unrun.told();
                    crate::conditions::note(&conditions.borrow(), made.changed(), also)
                }))
                // Again after the conditions: what was changed to meet one
                // may be unrun too.
                .with_last_look(Box::new(|_| running.unrun.note()))
                .with_last_look(Box::new(|_| running.unrun.code_note()))
                .with_last_look(Box::new(|_| running.unrun.code_note()))
                .with_answer_check(Box::new(|answer| {
                    crate::memory_claims::note(
                        answer,
                        noted.load(std::sync::atomic::Ordering::SeqCst),
                        memory_on,
                    )
                }))
        } else {
            asking
        };
        // A declared window cuts each tool's output to a quarter of it
        // (WO-051); the model itself keeps each request within it.
        let asking = match self.config().model_context_window {
            Some(window) => asking.with_window(window),
            None => asking,
        };
        // At a limit, a run with nobody there isn't told of a person.
        let last_words = crate::last_words::of(self.config());
        // A run told its deadline answers before it (WO-051); the
        // broker's clock still ends it there.
        let asking = match self.config().run_deadline {
            Some(deadline) => asking.with_deadline(before(deadline, WRAP_UP), last_words.time),
            None => asking,
        };
        let result = with_the_chat(asking, self.config())
            .with_budget(budget)
            .with_ledger(ledger)
            .with_last_step(last_words.step)
            .with_room(last_words.room)
            .with_token_budget(last_words.tokens)
            .with_repeats(String::from(REPEATING), last_words.repeated)
            .with_unfinished(Box::new(|| running.unfinished()))
            .with_memory_provider(Box::new(crate::memory_provider::BrokerMemoryProvider::new(
                self.connection(),
            )))
            .with_short_ids(names)
            .run(model, request);
        // The orphan rule: no child outlives the run that spawned it.
        let _ = children.reap(self.connection(), hatchling_core::subagent::ORPHANED);
        result
    }

    /// The conditions the owner set for a chat run's work, as it starts (#1328).
    fn conditions(&self, request: &str) -> std::cell::RefCell<Vec<String>> {
        let earlier = self.config().run_history.iter().rev();
        std::cell::RefCell::new(crate::conditions::of(
            request,
            earlier.map(|turn| turn.user.as_str()),
        ))
    }

    /// What the owner sent since the run last asked, with the `conditions`
    /// it sets added to the run's.
    fn more(&self, conditions: &std::cell::RefCell<Vec<String>>) -> Vec<String> {
        let more = crate::chat::more(self.connection()).unwrap_or_else(|error| {
            tracing::debug!(%error, "the owner's further messages weren't read");
            Vec::new()
        });
        for message in &more {
            crate::conditions::add(&mut conditions.borrow_mut(), message);
        }
        more
    }

    /// What the run is told of the skills the owner enabled: `None` with
    /// skills off, none enabled, or a list the broker couldn't give.
    fn skills_note(&self) -> Option<String> {
        let on = |group| self.offers(group);
        if !on(hatchling_core::run_tools::ToolGroup::Skills) {
            return None;
        }
        let (skills, more) = skill::list(self.connection())
            .inspect_err(|error| tracing::debug!(%error, "the enabled skills weren't listed"))
            .ok()?;
        hatchling_core::skill_text::render_list(
            &skills,
            more,
            on(hatchling_core::run_tools::ToolGroup::Room),
            hatchling_core::skill_text::SKILL_LIST_BUDGET,
        )
    }

    /// Runs a research run for `question` against `model`.
    ///
    /// Every source is fetched through the broker's egress proxy
    /// ([`crate::research::EgressFetcher`]), so the peer's grants and the
    /// egress allowlist decide what may be reached. `approver` is the
    /// user: it approves the plan and each amendment.
    ///
    /// # Errors
    ///
    /// Returns why the run did not finish
    /// ([`hatchling_research::ResearchError`]).
    pub fn run_research(
        &self,
        model: &dyn hatchling_loop::Model,
        approver: &dyn hatchling_research::Approver,
        bounds: hatchling_research::Bounds,
        question: &str,
    ) -> Result<hatchling_research::Outcome, hatchling_research::ResearchError> {
        let fetcher = crate::research::EgressFetcher::new(self.connection());
        hatchling_research::Research {
            model,
            fetcher: &fetcher,
            approver,
            clock: &hatchling_research::SystemClock,
            bounds,
        }
        .run(question)
    }
}

/// `asking`, given what a chat turn is given of its chat: what was said, what
/// schedules said there, and the records of the runs it continues.
fn with_the_chat<'t, 'r, 'm>(
    asking: hatchling_loop::Loop<'t, 'r, 'm>,
    config: &Config,
) -> hatchling_loop::Loop<'t, 'r, 'm> {
    let turns = config.run_history.iter();
    asking
        .with_prior_turns(
            turns
                .map(|turn| (turn.user.clone(), turn.assistant.clone()))
                .collect(),
        )
        .with_earlier(hatchling_core::conversation::render_earlier(
            &config.run_earlier,
        ))
        .with_schedules_said(carried(serde_json::to_string(&config.run_schedules_said)).as_deref())
        .with_records(carried(serde_json::to_string(&config.run_records)).as_deref())
}

/// The broker's records of the runs a chat turn continues (WO-053), or what
/// schedules said in its chat (#1506), as the JSON the loop puts in their
/// envelope: none when there are none.
fn carried(list: serde_json::Result<String>) -> Option<String> {
    list.ok().filter(|json| json != "[]")
}

#[cfg(test)]
mod tests {
    /// The records reach the loop as their JSON, and none adds nothing.
    #[test]
    fn carried_records_are_given_as_their_json() {
        let none: [hatchling_core::run_record::RunRecord; 0] = [];
        assert_eq!(carried(serde_json::to_string(&none)), None);
        let record = hatchling_core::run_record::RunRecord::new("run-1");
        let json = serde_json::to_string(&[record]).unwrap();
        assert_eq!(carried(Ok(json.clone())), Some(json));
    }

    use super::*;
    use crate::{CellId, LogLevel, PeerUid, SocketPath};

    /// `end` as a launcher hands it across `exec`: its raw descriptor, not
    /// close-on-exec, which is the only kind a cell adopts (#704).
    fn handed(end: UnixStream) -> i32 {
        use std::os::fd::{AsFd as _, IntoRawFd as _};
        hatchling_sys::keep_across_exec(end.as_fd()).unwrap();
        end.into_raw_fd()
    }
    use std::io::ErrorKind;
    use std::os::unix::net::UnixListener;
    use std::path::Path;

    fn config_with_socket(socket: &str) -> Config {
        Config {
            cell_id: "cell-01".parse::<CellId>().unwrap(),
            broker: BrokerAddress::Socket(socket.parse::<SocketPath>().unwrap()),
            // Tests that exercise authorization override this with the
            // real uid; the placeholder only matters where authorization
            // is never reached.
            broker_uid: PeerUid::from_kernel(0),
            log_level: LogLevel::Info,
            model_endpoint: None,
            model_name: None,
            model_max_steps: 10,
            model_context_window: None,
            model_reasoning: hatchling_core::ModelReasoning::ProviderDefault,
            model_api: hatchling_core::ModelApi::ChatCompletions,
            model_probed: None,
            run_subagent: false,
            run_chat: false,
            run_apart: Apart::Shares,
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
        }
    }

    /// Socket path unique to this test and process, so tests can run in
    /// parallel without colliding.
    fn test_socket_path(name: &str) -> crate::test_socket::TestSocket {
        crate::test_socket::TestSocket::new(format!(
            "/tmp/hatchling-test-{}-{name}.sock",
            std::process::id()
        ))
    }

    /// Binds a listener on a fresh test socket path, removing any stale
    /// file left by a previous crashed run.
    fn bind_test_listener(name: &str) -> (UnixListener, crate::test_socket::TestSocket) {
        let path = test_socket_path(name);
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        (listener, path)
    }

    #[test]
    fn check_preconditions_succeeds_when_parent_dir_exists() {
        let cell = Cell::new(config_with_socket("/tmp/hatchling-test-broker.sock"));
        let checked = cell.check_preconditions().unwrap();
        assert_eq!(checked.config().cell_id.as_str(), "cell-01");
    }

    #[test]
    fn a_cells_own_connection_is_adopted_and_authorized_like_a_socket() {
        let (_broker, agent) = UnixStream::pair().unwrap();
        let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
        config.broker = BrokerAddress::Connection(handed(agent));
        // The broker made the pair here, so the kernel names this process.
        config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
        let authorized = Cell::new(config)
            .check_preconditions()
            .and_then(Cell::connect_broker)
            .and_then(Cell::authorize);
        assert!(authorized.is_ok(), "{authorized:?}");
        // A descriptor that isn't a connection is refused, closed.
        let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
        config.broker = BrokerAddress::Connection(i32::MAX - 1);
        let err = Cell::new(config)
            .check_preconditions()
            .and_then(Cell::connect_broker)
            .unwrap_err();
        assert!(
            matches!(&err, Error::BrokerConnection { fd, .. } if *fd == i32::MAX - 1),
            "{err:?}"
        );
    }

    /// A run is told of each skill the owner enabled, of one with files only
    /// where it has a computer for them, and of none with skills off.
    #[test]
    fn a_run_is_told_of_the_skills_the_owner_enabled() {
        use hatchling_core::framing::write_frame;
        use hatchling_core::run_tools::ToolGroup;
        let entry = |name: &str, files| hatchling_core::SkillEntry {
            name: name.to_owned(),
            version: String::from("1"),
            description: String::from("Use when asked."),
            playbook: true,
            capabilities: Vec::new(),
            files,
        };
        let listed = hatchling_core::SessionResponse::Skill(hatchling_core::SkillResult::Listed {
            skills: vec![entry("letters", false), entry("charts", true)],
            more: 0,
        });
        let reply = serde_json::to_vec(&listed).unwrap();
        let note = |on: Option<Vec<ToolGroup>>| {
            let (broker, agent) = UnixStream::pair().unwrap();
            write_frame(&broker, &reply).unwrap();
            let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
            config.run_tools = on.map(|on| on.into_iter().collect());
            let cell = Cell::<Ready> {
                config,
                broker: Some(agent),
                state: PhantomData,
            };
            cell.skills_note()
        };
        let names = |note: Option<String>| {
            let note = note.unwrap();
            ["letters", "charts"].map(|name| note.contains(name))
        };
        assert_eq!(names(note(None)), [true, true]);
        let room = Some(vec![ToolGroup::Skills, ToolGroup::Room]);
        assert_eq!(names(note(room)), [true, true]);
        assert_eq!(names(note(Some(vec![ToolGroup::Skills]))), [true, false]);
        assert_eq!(note(Some(vec![ToolGroup::Room])), None);
    }

    /// WO-026: a chat turn's loop gives the model the conversation it was
    /// given, before its message: what the owner said earlier, then each
    /// exchange's sides in their own roles.
    #[test]
    fn a_chat_turns_loop_gives_the_model_its_conversation() {
        for apart in [Apart::Shares, Apart::Alone, Apart::ReadsOthers] {
            a_chat_turns_loop(apart);
        }
    }

    /// A chat turn's loop, in a chat kept as `apart` says: the model is told of
    /// a separate one then and only then (WO-082), and of one that may read
    /// others in other words (#1494).
    fn a_chat_turns_loop(apart: Apart) {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_loop::{FakeModel, Message, ModelAction};
        let (broker, agent) = UnixStream::pair().unwrap();
        let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
        config.broker = BrokerAddress::Connection(handed(agent));
        config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
        config.run_chat = true;
        config.run_apart = apart;
        config.run_history = vec![hatchling_core::conversation::ChatExchange {
            user: String::from("Two drinks?"),
            assistant: String::from("1. Tea. 2. Coffee."),
        }];
        config.run_earlier = vec![String::from("I only drink hot drinks.")];
        let rain = hatchling_core::schedule_said::ScheduleSaid::new(
            String::from("now"),
            None,
            "It rained.",
        );
        let raining = serde_json::to_string(&[&rain]).unwrap();
        config.run_schedules_said = vec![rain];
        // The model the broker's settings name (WO-056).
        config.model_name = Some(String::from("gemma4:12b"));
        config.model_endpoint = Some(String::from("http://localhost:11434/v1"));
        // The broker welcomes the cell, then goes: recall finds nothing.
        let welcome = std::thread::spawn(move || -> Result<(), String> {
            read_frame(&broker).map_err(|e| e.to_string())?;
            let frame = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
                v: hatchling_core::PROTOCOL_VERSION,
            })
            .map_err(|e| e.to_string())?;
            write_frame(&broker, &frame).map_err(|e| e.to_string())
        });
        let cell = Cell::new(config)
            .check_preconditions()
            .and_then(Cell::connect_broker)
            .and_then(Cell::authorize)
            .and_then(Cell::handshake)
            .unwrap();
        welcome.join().unwrap().unwrap();
        let model = FakeModel::new(vec![ModelAction::Text(String::from("Coffee."))]);
        let result = cell
            .run_loop_delegating(
                hatchling_loop::PromptKind::Chat,
                &model,
                String::from("The second one."),
                hatchling_loop::LoopBudget { max_steps: 3 },
                None,
            )
            .unwrap();
        assert_eq!(result.answer, "Coffee.");
        let seen = model.seen_histories();
        let history = seen.first().unwrap();
        assert!(matches!(history.first(), Some(Message::System(_))));
        // The run is told its model, from those settings, in its instructions.
        let note = hatchling_prompt::model_note("gemma4:12b", "http://localhost:11434/v1");
        assert!(
            matches!(history.first(), Some(Message::System(text)) if text.contains(&note)),
            "the model fact reaches the model"
        );
        let told =
            |note| matches!(history.first(), Some(Message::System(text)) if text.contains(note));
        assert_eq!(told(crate::capabilities::APART), apart == Apart::Alone);
        assert_eq!(
            told(crate::capabilities::APART_USES),
            apart == Apart::ReadsOthers
        );
        is_the_conversation(history, &raining);
    }

    /// `history`, after its instructions, is the conversation of
    /// [`a_chat_turns_loop`], in order, `raining` told before its message.
    fn is_the_conversation(history: &[hatchling_loop::Message], raining: &str) {
        use hatchling_loop::Message;
        let earlier = hatchling_core::conversation::render_earlier(&[String::from(
            "I only drink hot drinks.",
        )]);
        assert!(
            matches!(history.get(1), Some(Message::User(text)) if Some(text) == earlier.as_ref())
        );
        assert!(matches!(history.get(2), Some(Message::User(text)) if text == "Two drinks?"));
        assert!(
            matches!(history.get(3), Some(Message::Assistant(text)) if text == "1. Tea. 2. Coffee.")
        );
        let said = hatchling_prompt::schedules_said(raining);
        assert!(matches!(history.get(4), Some(Message::Assistant(text)) if *text == said));
        assert!(matches!(history.get(5), Some(Message::User(text)) if text == "The second one."));
        assert_eq!(history.len(), 6, "{history:?}");
    }

    /// A broker for a cell's loop: it welcomes the cell, then answers each
    /// Room op until the cell goes. A program is running when it is
    /// started, and has ended when it is asked after. Anything else it is
    /// asked (the loop's recall) gets a reply of the wrong kind, which the
    /// asker takes as a failure. Returns the Room ops it was asked, but for
    /// looks at what the program printed (#1396).
    fn room_serving(
        broker: UnixStream,
    ) -> std::thread::JoinHandle<Vec<hatchling_core::SessionRequest>> {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{RoomOp, RoomResult, RoomText, SessionRequest, SessionResponse};
        std::thread::spawn(move || {
            read_frame(&broker).unwrap();
            let welcome = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
                v: hatchling_core::PROTOCOL_VERSION,
            })
            .unwrap();
            write_frame(&broker, &welcome).unwrap();
            let text = || RoomText {
                head: String::new(),
                tail: String::new(),
                left_out: 0,
                total: 0,
                file: String::from("/session/jobs/j-1.stdout"),
                file_cut: false,
            };
            let mut ops = Vec::new();
            while let Ok(frame) = read_frame(&broker) {
                let request: SessionRequest = serde_json::from_slice(&frame).unwrap();
                let reply = if matches!(request, SessionRequest::Room(RoomOp::Run { .. })) {
                    RoomResult::Running {
                        job: String::from("j-1"),
                        ran_ms: 10_000,
                    }
                } else if matches!(request, SessionRequest::Room(RoomOp::Job { .. })) {
                    RoomResult::Ended {
                        job: String::from("j-1"),
                        exit: Some(0),
                        signal: None,
                        stopped: None,
                        ran_ms: 12_000,
                        stdout: text(),
                        stderr: text(),
                    }
                } else {
                    RoomResult::Refused {
                        reason: String::from("not a Room op this broker answers"),
                    }
                };
                let look = matches!(request, SessionRequest::Room(RoomOp::Read { .. }));
                if matches!(request, SessionRequest::Room(_)) && !look {
                    ops.push(request);
                }
                let reply = serde_json::to_vec(&SessionResponse::Room(reply)).unwrap();
                write_frame(&broker, &reply).unwrap();
            }
            ops
        })
    }

    /// #811, end to end: a chat run whose answer says it noted something
    /// no memory call kept is told so once, as a note after its answer,
    /// and asked again; the words depend on whether memory is offered. One
    /// whose proposal went through isn't held, and a run that isn't a
    /// chat's isn't checked.
    #[test]
    fn a_chat_answer_that_claims_memory_work_nothing_did_is_held_once() {
        type Groups = Option<std::collections::BTreeSet<hatchling_core::run_tools::ToolGroup>>;
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{ChatResult, SessionRequest, SessionResponse};
        use hatchling_loop::{FakeModel, Message, ModelAction};
        let run = |chat: bool, tools: Groups, proposes: bool| {
            let (broker, agent) = UnixStream::pair().unwrap();
            let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
            config.broker = BrokerAddress::Connection(handed(agent));
            config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
            config.run_chat = chat;
            config.run_tools = tools;
            // The broker welcomes the cell, puts a memory proposal to the
            // owner, and answers anything else with nothing new from them.
            let serve = std::thread::spawn(move || {
                read_frame(&broker).unwrap();
                let welcome = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
                    v: hatchling_core::PROTOCOL_VERSION,
                })
                .unwrap();
                write_frame(&broker, &welcome).unwrap();
                while let Ok(frame) = read_frame(&broker) {
                    let request: SessionRequest = serde_json::from_slice(&frame).unwrap();
                    let reply = if matches!(
                        request,
                        SessionRequest::Memory(hatchling_core::MemoryOp::Propose { .. })
                    ) {
                        SessionResponse::Memory(hatchling_core::MemoryResult::Proposed)
                    } else {
                        SessionResponse::Chat(ChatResult::More {
                            messages: Vec::new(),
                        })
                    };
                    write_frame(&broker, &serde_json::to_vec(&reply).unwrap()).unwrap();
                }
            });
            let cell = Cell::new(config)
                .check_preconditions()
                .and_then(Cell::connect_broker)
                .and_then(Cell::authorize)
                .and_then(Cell::handshake)
                .unwrap();
            let mut actions = Vec::new();
            if proposes {
                actions.push(ModelAction::ToolCalls(vec![hatchling_loop::ToolCall {
                    name: String::from("memory_propose"),
                    arguments: serde_json::json!({"content": "They work from home on Fridays.", "kind": "owner"}),
                }]));
            }
            actions.push(ModelAction::Text(String::from(
                "I've noted that you work from home on Fridays.",
            )));
            actions.push(ModelAction::Text(String::from(
                "Enjoy your Fridays at home.",
            )));
            let model = FakeModel::new(actions);
            let result = cell
                .run_loop_delegating(
                    hatchling_loop::PromptKind::Chat,
                    &model,
                    String::from("I work from home on Fridays."),
                    hatchling_loop::LoopBudget { max_steps: 4 },
                    None,
                )
                .unwrap();
            drop(cell);
            serve.join().unwrap();
            let notes: Vec<String> = model
                .seen_histories()
                .iter()
                .flatten()
                .filter_map(|message| {
                    if let Message::Note(note) = message {
                        Some(note.clone())
                    } else {
                        None
                    }
                })
                .collect();
            (result.answer, notes)
        };
        let (answer, notes) = run(true, None, false);
        assert_eq!(answer, "Enjoy your Fridays at home.");
        assert_eq!(notes, [crate::memory_claims::KEPT_NONE]);
        let goals_only = Some([hatchling_core::run_tools::ToolGroup::Goals].into());
        let (_, notes) = run(true, goals_only, false);
        assert_eq!(
            notes,
            [crate::memory_claims::MEMORY_OFF],
            "memory isn't offered"
        );
        // A proposal went through: the claim is what the run did.
        let (answer, notes) = run(true, None, true);
        assert_eq!(answer, "I've noted that you work from home on Fridays.");
        assert!(notes.is_empty(), "{notes:?}");
        let (answer, notes) = run(false, None, false);
        assert_eq!(answer, "I've noted that you work from home on Fridays.");
        assert!(notes.is_empty(), "not a chat's: {notes:?}");
    }

    /// End to end: a chat run that answers that it has no record of something,
    /// and hasn't searched, is told so once and asked again. One that searched
    /// isn't, nor one that isn't offered the search, or isn't a chat's.
    #[test]
    fn a_chat_answer_that_knows_nothing_is_held_until_it_searched() {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::run_tools::ToolGroup;
        use hatchling_core::{ChatResult, SessionResponse};
        use hatchling_loop::{FakeModel, Message, ModelAction};
        const UNKNOWN: &str = "I don't have any record of that.";
        const FOUND: &str = "It's 340 a year.";
        let unknown = || ModelAction::Text(String::from(UNKNOWN));
        let search = || {
            ModelAction::ToolCalls(vec![hatchling_loop::ToolCall {
                name: String::from("memory_search"),
                arguments: serde_json::json!({"query": "mooring"}),
            }])
        };
        let run = |chat: bool, group: Option<ToolGroup>, actions: Vec<ModelAction>| {
            let (broker, agent) = UnixStream::pair().unwrap();
            let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
            config.broker = BrokerAddress::Connection(handed(agent));
            config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
            config.run_chat = chat;
            config.run_tools = group.map(|group| [group].into());
            let serve = std::thread::spawn(move || {
                read_frame(&broker).unwrap();
                let welcome = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
                    v: hatchling_core::PROTOCOL_VERSION,
                })
                .unwrap();
                write_frame(&broker, &welcome).unwrap();
                let nothing_new = SessionResponse::Chat(ChatResult::More {
                    messages: Vec::new(),
                });
                let reply = serde_json::to_vec(&nothing_new).unwrap();
                while read_frame(&broker).is_ok() {
                    write_frame(&broker, &reply).unwrap();
                }
            });
            let cell = Cell::new(config)
                .check_preconditions()
                .and_then(Cell::connect_broker)
                .and_then(Cell::authorize)
                .and_then(Cell::handshake)
                .unwrap();
            let model = FakeModel::new(actions);
            let result = cell
                .run_loop_delegating(
                    hatchling_loop::PromptKind::Chat,
                    &model,
                    String::from("What do I pay for my mooring?"),
                    hatchling_loop::LoopBudget { max_steps: 5 },
                    None,
                )
                .unwrap();
            drop(cell);
            serve.join().unwrap();
            let histories = model.seen_histories();
            let last = histories.last().unwrap().iter();
            let held = |one: &&Message| matches!(one, Message::Note(note) if note == crate::unsearched::SEARCH_FIRST);
            (result.answer, last.filter(held).count())
        };
        let found = || ModelAction::Text(String::from(FOUND));
        let whole = vec![unknown(), search(), found()];
        assert_eq!(run(true, None, whole), (String::from(FOUND), 1));
        let as_before = (String::from(UNKNOWN), 1);
        assert_eq!(run(true, None, vec![unknown(), unknown()]), as_before);
        let (answer, _) = run(true, None, vec![unknown()]);
        assert_eq!(answer, UNKNOWN, "it stands when the model fails after it");
        let stands = (String::from(UNKNOWN), 0);
        assert_eq!(run(true, None, vec![search(), unknown()]), stands);
        let goals = Some(ToolGroup::Goals);
        assert_eq!(run(true, goals, vec![unknown()]), stands, "not offered");
        assert_eq!(run(false, None, vec![unknown()]), stands, "not a chat's");
    }

    /// A broker that welcomes the cell, changes any file but `no`, and hands on
    /// what the owner sent since, once. It has nothing else to give.
    fn changes_files(broker: &UnixStream, mut more: Option<String>) {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{ChatResult, RoomOp, RoomResult, SessionRequest, SessionResponse};
        read_frame(broker).unwrap();
        let welcome = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
            v: hatchling_core::PROTOCOL_VERSION,
        })
        .unwrap();
        write_frame(broker, &welcome).unwrap();
        while let Ok(frame) = read_frame(broker) {
            let request: SessionRequest = serde_json::from_slice(&frame).unwrap();
            let reply = if let SessionRequest::Room(RoomOp::Edit { path, .. }) = &request {
                SessionResponse::Room(RoomResult::Edited {
                    path: path.clone(),
                    replaced: 1,
                    line: 1,
                    bytes: 1,
                })
            } else if let SessionRequest::Room(RoomOp::Write { path, .. }) = &request {
                SessionResponse::Room(if path == "no" {
                    RoomResult::NoChange {
                        reason: String::from("no"),
                    }
                } else {
                    RoomResult::Wrote {
                        path: path.clone(),
                        bytes: 1,
                        replaced: false,
                    }
                })
            } else if let SessionRequest::Room(op @ (RoomOp::Run { .. } | RoomOp::Job { .. })) =
                &request
            {
                let program = if let RoomOp::Run { argv, .. } = op {
                    argv.first()
                } else {
                    None
                };
                let job = String::from("j-1");
                let text = || hatchling_core::RoomText {
                    head: String::new(),
                    tail: String::new(),
                    left_out: 0,
                    total: 0,
                    file: String::new(),
                    file_cut: false,
                };
                SessionResponse::Room(match program.map(String::as_str) {
                    Some("none") => RoomResult::Failed {
                        job: None,
                        reason: String::from("no"),
                    },
                    Some("slow") => RoomResult::Running { job, ran_ms: 1 },
                    Some("gone") => RoomResult::Lost {
                        job,
                        why: String::from("the Room ended"),
                    },
                    Some("lost") => RoomResult::Failed {
                        job: Some(job),
                        reason: String::from("it may have started"),
                    },
                    _ => RoomResult::Ended {
                        job,
                        exit: Some(0),
                        signal: None,
                        stopped: None,
                        ran_ms: 1,
                        stdout: text(),
                        stderr: text(),
                    },
                })
            } else {
                let asked = matches!(request, SessionRequest::Chat(_));
                let messages = more.take_if(|_| asked).into_iter().collect();
                SessionResponse::Chat(ChatResult::More { messages })
            };
            write_frame(broker, &serde_json::to_vec(&reply).unwrap()).unwrap();
        }
    }

    /// Runs a cell whose model makes `calls`, then gives as many `answers`:
    /// the run's answer, and the note the model was last shown, if a note
    /// came last. A message in `more` is the owner's, sent as it works, and
    /// the call "say" is an answer too.
    fn run_calling(
        answers: usize,
        chat: bool,
        request: &str,
        more: &str,
        calls: &[(&str, serde_json::Value)],
    ) -> (String, Option<String>) {
        run_continuing(Vec::new(), answers, chat, request, more, calls)
    }

    /// [`run_calling`], for a run that continues those `records` are of.
    fn run_continuing(
        records: Vec<hatchling_core::run_record::RunRecord>,
        answers: usize,
        chat: bool,
        request: &str,
        more: &str,
        calls: &[(&str, serde_json::Value)],
    ) -> (String, Option<String>) {
        use hatchling_loop::{FakeModel, Message, ModelAction};
        let (broker, agent) = UnixStream::pair().unwrap();
        let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
        config.run_chat = chat;
        config.run_records = records;
        config.run_history = vec![hatchling_core::conversation::ChatExchange {
            user: String::from("Never drop a row."),
            assistant: String::from("I ran out of time."),
        }];
        let more = Some(more.to_owned()).filter(|more| !more.is_empty());
        config.broker = BrokerAddress::Connection(handed(agent));
        config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
        let serve = std::thread::spawn(move || changes_files(&broker, more));
        let cell = Cell::new(config)
            .check_preconditions()
            .and_then(Cell::connect_broker)
            .and_then(Cell::authorize)
            .and_then(Cell::handshake)
            .unwrap();
        let does = calls.iter().map(|(name, arguments)| {
            if *name == "say" {
                return ModelAction::Text(String::from("So far."));
            }
            ModelAction::ToolCalls(vec![hatchling_loop::ToolCall {
                name: (*name).to_owned(),
                arguments: arguments.clone(),
            }])
        });
        let says = ["Done, but for one case.", "Done."].map(String::from);
        let says = says.into_iter().take(answers).map(ModelAction::Text);
        let model = FakeModel::new(does.chain(says).collect());
        let result = cell
            .run_loop_delegating(
                hatchling_loop::PromptKind::Chat,
                &model,
                request.to_owned(),
                hatchling_loop::LoopBudget { max_steps: 9 },
                None,
            )
            .unwrap();
        drop(cell);
        serve.join().unwrap();
        let seen = model.seen_histories();
        let last = seen.last().unwrap().last().unwrap();
        let note = if let Message::Note(note) = last {
            Some(note.clone())
        } else {
            None
        };
        (result.answer, note)
    }

    /// #1328, end to end: a run that changed a file is shown the owner's
    /// conditions once, before its answer is taken. One that changed
    /// nothing, or was set none, isn't.
    #[test]
    fn a_run_that_changed_a_file_is_asked_after_the_owners_conditions() {
        let run = |answers, chat, request: &str, more: &str, tool: &str, arguments| {
            run_calling(answers, chat, request, more, &[(tool, arguments)])
        };
        let set = "Make it fast. Don't change any answer.";
        let write = |path: &str| serde_json::json!({ "path": path, "text": "x" });
        let edit = serde_json::json!({ "path": "a.md", "old": "x", "new": "y" });
        for (tool, arguments) in [("write", write("a.md")), ("edit", edit)] {
            let (answer, note) = run(2, true, set, "", tool, arguments);
            assert_eq!(answer, "Done.", "{tool}: held once, then taken");
            assert!(
                note.unwrap().contains("1. \"Don't change any answer.\""),
                "{tool}"
            );
        }
        let first = (String::from("Done, but for one case."), None);
        let (answer, _) = run(1, true, set, "", "write", write("a.md"));
        assert_eq!(answer, first.0, "it stands when the model then fails");
        let told = |chat, request, more, path| run(2, chat, request, more, "write", write(path));
        assert_eq!(told(true, set, "", "no"), first, "nothing was changed");
        assert_eq!(told(true, "Make it fast.", "", "a.md"), first);
        assert_eq!(
            told(false, set, "", "a.md"),
            first,
            "not the owner's message"
        );
        for (request, more, asked) in [
            ("Make it fast.", "Keep b.py.", "1. \"Keep b.py.\""),
            ("Keep going.", "", "1. \"Never drop a row.\""),
        ] {
            let (_, note) = told(true, request, more, "a.md");
            assert!(note.unwrap().contains(asked), "{request} {more}");
        }
    }

    /// #917, end to end: a chat whose script changed after its last program
    /// is told so once, with a condition's own fix counted too.
    #[test]
    fn a_script_changed_since_it_ran_is_told_before_the_answer() {
        let write = ("write", serde_json::json!({ "path": "a.py", "text": "x" }));
        let edit = (
            "edit",
            serde_json::json!({ "path": "b.sh", "old": "x", "new": "y" }),
        );
        let ran = |line: &[&str]| ("run", serde_json::json!({ "command": line }));
        let told = |chat, request, calls: &[_]| run_calling(2, chat, request, "", calls);
        let first = (String::from("Done, but for one case."), None);
        let ended = ("run_check", serde_json::json!({ "job": "j-1" }));
        for (calls, named) in [
            (vec![write.clone()], "changed a.py, "),
            (vec![write.clone(), edit.clone()], "changed a.py, b.sh, "),
            (
                vec![write.clone(), ran(&["python3", "a.py"]), edit.clone()],
                "changed b.sh, ",
            ),
            (vec![write.clone(), ran(&["cat", "a.py"])], "changed a.py, "),
            (vec![write.clone(), ran(&["none"])], "changed a.py, "),
            // What was started before the change ran without it.
            (
                vec![ran(&["slow"]), write.clone(), ended.clone()],
                "changed a.py, ",
            ),
        ] {
            let (answer, note) = told(true, "Make it fast.", &calls);
            assert_eq!(answer, "Done.", "{named}");
            assert!(note.unwrap().contains(named), "{named}");
            assert_eq!(told(false, "Make it fast.", &calls), first, "no chat");
        }
        for ran in [ran(&["slow"]), ran(&["lost"]), ran(&["gone"])] {
            let calls = [write.clone(), ran, ended.clone()];
            assert_eq!(told(true, "Make it fast.", &calls), first, "it ran");
        }
        let calls = [write.clone(), ran(&["python3", "a.py"])];
        assert_eq!(told(true, "Make it fast.", &calls), first, "it ran");
        // With the conditions it's one note, and it comes again only for what
        // was changed after that.
        let (_, note) = told(true, "Keep the names.", std::slice::from_ref(&write));
        let note = note.unwrap();
        assert!(note.contains("1. \"Keep the names.\""), "{note}");
        assert!(note.contains("changed a.py, "), "{note}");
        let calls = [write, ("say", serde_json::Value::Null), edit];
        let (answer, note) = told(true, "Keep the names.", &calls);
        assert_eq!(answer, "Done.");
        assert!(note.unwrap().contains("You changed b.sh, "));
    }

    /// #1452, end to end: a chat is told of code its computer can't run by
    /// holds of their own, one for each kind, and a script it then doesn't
    /// run is told of all the same.
    #[test]
    fn code_that_cant_be_run_here_uses_up_no_other_hold() {
        let write = |path: &str| ("write", serde_json::json!({ "path": path, "text": "x" }));
        let say = || ("say", serde_json::Value::Null);
        let rust = "changed Rust code. Your computer";
        let tsx = "changed TSX code. TSX syntax";
        for (calls, words) in [
            (vec![write("a.rs")], rust),
            (vec![write("a.rs"), say(), write("a.py")], "changed a.py, "),
            (vec![write("a.py"), say(), write("a.rs")], rust),
            (vec![write("a.rs"), say(), write("a.tsx")], tsx),
            (
                vec![write("a.tsx"), say(), write("a.rs"), say(), write("a.py")],
                "changed a.py, ",
            ),
        ] {
            let (answer, note) = run_calling(2, true, "Make it fast.", "", &calls);
            assert!(answer == "Done.", "each is held for, and then it's taken");
            assert!(
                note.is_some_and(|note| note.contains(words)),
                "the last one is told of"
            );
        }
        let calls = [write("a.rs"), say(), write("b.rs")];
        let (answer, note) = run_calling(2, true, "Make it fast.", "", &calls);
        assert!(
            answer == "Done, but for one case." && note.is_none(),
            "it's held for once"
        );
        let (answer, _) = run_calling(2, false, "Make it fast.", "", &[write("a.rs")]);
        assert!(answer == "Done, but for one case.", "no chat's isn't held");
    }

    /// #1452: what an earlier run changed holds no answer: the owner was told
    /// of it, or its words stand before their message.
    #[test]
    fn code_an_earlier_run_changed_holds_no_answer() {
        use hatchling_core::run_record::{Effect, RunRecord};
        let mut record = RunRecord::new("run-1");
        let wrote = Effect::RoomWrote {
            path: String::from("/w/a.rs"),
            bytes: 1,
            replaced: false,
        };
        record.note(1, wrote);
        let (answer, note) = run_continuing(vec![record], 2, true, "Keep going.", "", &[]);
        assert!(
            answer == "Done, but for one case.",
            "the first answer is given"
        );
        assert!(note.is_none(), "with nothing asked of it");
    }

    /// A chat run asks its broker, before each of its model's turns, for
    /// what its owner sent since, and the model is shown it as theirs,
    /// with a word in its instructions on what to do with it. A run that
    /// isn't a chat's asks nothing.
    #[test]
    fn a_chat_run_takes_what_its_owner_sends_while_it_works() {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{ChatOp, ChatResult, SessionRequest, SessionResponse};
        use hatchling_loop::{FakeModel, Message, ModelAction};
        let run = |chat: bool| {
            let (broker, agent) = UnixStream::pair().unwrap();
            let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
            config.broker = BrokerAddress::Connection(handed(agent));
            config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
            config.run_chat = chat;
            // The broker welcomes the cell, then answers each asking: the
            // second time with two messages, and with none otherwise.
            // Anything else it is asked gets a chat reply too, which the
            // asker takes as a failure.
            let serve = std::thread::spawn(move || {
                read_frame(&broker).unwrap();
                let welcome = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
                    v: hatchling_core::PROTOCOL_VERSION,
                })
                .unwrap();
                write_frame(&broker, &welcome).unwrap();
                let mut asked = 0_u32;
                while let Ok(frame) = read_frame(&broker) {
                    let request: SessionRequest = serde_json::from_slice(&frame).unwrap();
                    let mut messages = Vec::new();
                    if request == SessionRequest::Chat(ChatOp::More {}) {
                        asked += 1;
                        if asked == 2 {
                            messages =
                                vec![String::from("and make it blue"), String::from("thanks")];
                        }
                    }
                    let reply = SessionResponse::Chat(ChatResult::More { messages });
                    write_frame(&broker, &serde_json::to_vec(&reply).unwrap()).unwrap();
                }
                asked
            });
            let cell = Cell::new(config)
                .check_preconditions()
                .and_then(Cell::connect_broker)
                .and_then(Cell::authorize)
                .and_then(Cell::handshake)
                .unwrap();
            let model = FakeModel::new(vec![
                ModelAction::ToolCalls(Vec::new()),
                ModelAction::Text(String::from("Blue it is.")),
            ]);
            let result = cell
                .run_loop_delegating(
                    hatchling_loop::PromptKind::Chat,
                    &model,
                    String::from("Paint the fence"),
                    hatchling_loop::LoopBudget { max_steps: 4 },
                    None,
                )
                .unwrap();
            drop(cell);
            let last = model.seen_histories().pop().unwrap();
            let users: Vec<String> = last
                .iter()
                .filter_map(|message| {
                    if let Message::User(text) = message {
                        Some(text.clone())
                    } else {
                        None
                    }
                })
                .collect();
            let told = matches!(last.first(), Some(Message::System(prompt)) if prompt.ends_with(crate::chat::NOTE));
            (result.answer, users, told, serve.join().unwrap())
        };
        let (answer, users, told, asked) = run(true);
        assert_eq!(answer, "Blue it is.");
        assert_eq!(users, ["Paint the fence", "and make it blue", "thanks"]);
        assert!(told, "a chat run is told what a further message is");
        assert_eq!(asked, 2, "before each of its two turns");

        let (answer, users, told, asked) = run(false);
        assert_eq!(answer, "Blue it is.");
        assert_eq!(users, ["Paint the fence"]);
        assert!(!told);
        assert_eq!(asked, 0, "a run that isn't a chat's asks nothing");
    }

    /// A broker for a run with a memory: `items` as it starts, `found` by a
    /// search or a read, and each other op refused by the id it names. Gives
    /// back the ids it was asked about.
    fn remembering(
        broker: UnixStream,
        [items, found]: [Vec<hatchling_memory::MemoryItem>; 2],
    ) -> std::thread::JoinHandle<Vec<String>> {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{MemoryOp, MemoryResult, SessionRequest, SessionResponse};
        let entry = |item: &hatchling_memory::MemoryItem| {
            serde_json::to_string(&hatchling_memory::RecallEntry::of(item)).unwrap()
        };
        let whole = |item: &hatchling_memory::MemoryItem| serde_json::to_string(item).unwrap();
        let recalled = |index_json, items_json| MemoryResult::Recalled {
            index_json,
            items_json,
            left_out: 0,
            waiting_json: Vec::new(),
            subjects_json: Vec::new(),
            said: None,
            from: Vec::new(),
        };
        let start = recalled(Vec::new(), items.iter().map(whole).collect());
        let search = recalled(found.iter().map(entry).collect(), Vec::new());
        let read = recalled(Vec::new(), found.iter().map(whole).collect());
        std::thread::spawn(move || {
            let mut asked = Vec::new();
            read_frame(&broker).unwrap();
            let welcome = serde_json::to_vec(&hatchling_core::BrokerMessage::Welcome {
                v: hatchling_core::PROTOCOL_VERSION,
            });
            write_frame(&broker, &welcome.unwrap()).unwrap();
            while let Ok(frame) = read_frame(&broker) {
                let request: SessionRequest = serde_json::from_slice(&frame).unwrap();
                let reply = if let SessionRequest::Memory(
                    MemoryOp::Forget { id }
                    | MemoryOp::Propose {
                        supersedes: Some(id),
                        ..
                    },
                ) = request
                {
                    let reason = format!("nothing to do with {id}");
                    asked.push(id);
                    MemoryResult::Unasked { reason }
                } else if let SessionRequest::Memory(MemoryOp::RecallBudgeted {
                    id, query, ..
                }) = request
                {
                    match (id, query) {
                        (Some(id), _) => {
                            asked.push(id);
                            read.clone()
                        }
                        (None, Some(_)) => search.clone(),
                        (None, None) => start.clone(),
                    }
                } else if matches!(request, SessionRequest::Memory(MemoryOp::Propose { .. })) {
                    let first = items.first().unwrap().id.to_string();
                    MemoryResult::Kept {
                        id: first.replace("eeee", "ffff"),
                        words: None,
                    }
                } else {
                    MemoryResult::Denied
                };
                let reply = serde_json::to_vec(&SessionResponse::Memory(reply)).unwrap();
                write_frame(&broker, &reply).unwrap();
            }
            asked
        })
    }

    /// A run reads a memory's short id in what it's given at its start, in a
    /// search, a read and a refusal, and as one is kept; and names it by that.
    /// The broker is asked by the id in full, and so is the owner answered
    /// (#1538).
    #[test]
    fn a_run_names_memories_by_short_ids_that_never_leave_it() {
        use hatchling_loop::{FakeModel, ModelAction, ToolCall};
        let item = |rest: char, words: &str| hatchling_memory::MemoryItem {
            id: format!("kept-0123abcd{}", rest.to_string().repeat(56))
                .parse()
                .unwrap(),
            scope: hatchling_memory::MemoryScope::User,
            content: words.to_owned(),
            tags: vec![crate::memory_provider::RECALL_TAG.parse().unwrap()],
            created_at_secs: 1,
            updated_at_secs: 1,
            retention: hatchling_memory::RetentionPolicy::Keep,
            record: None,
        };
        let (tea, rent) = (item('e', "Tea at four."), item('b', "Rent is due."));
        let (broker, agent) = UnixStream::pair().unwrap();
        let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
        config.broker = BrokerAddress::Connection(handed(agent));
        config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
        let serve = remembering(broker, [vec![tea.clone()], vec![rent.clone()]]);
        let cell = Cell::new(config)
            .check_preconditions()
            .and_then(Cell::connect_broker)
            .and_then(Cell::authorize)
            .and_then(Cell::handshake)
            .unwrap();
        let asks = |name: &str, arguments| {
            ModelAction::ToolCalls(vec![ToolCall {
                name: name.to_owned(),
                arguments,
            }])
        };
        let (first, second, third) = ("kept-0123abcd", "kept-0123abcdbbbb", "kept-0123abcdffff");
        let model = FakeModel::new(vec![
            asks("memory_search", serde_json::json!({"query": "rent"})),
            asks("memory_read", serde_json::json!({"id": second})),
            asks("memory_forget", serde_json::json!({"id": first})),
            asks(
                "memory_propose",
                serde_json::json!({"content": "Tea at five.", "kind": "owner", "supersedes": second}),
            ),
            asks(
                "memory_propose",
                serde_json::json!({"content": "Tea at five.", "kind": "owner"}),
            ),
            ModelAction::Text(format!("I read {second}, not {first}.")),
        ]);
        let result = cell
            .run_loop_delegating(
                hatchling_loop::PromptKind::Chat,
                &model,
                String::from("When is the rent due?"),
                hatchling_loop::LoopBudget { max_steps: 8 },
                None,
            )
            .unwrap();
        drop(cell);
        assert_eq!(
            result.answer,
            format!("I read {}, not {}.", rent.id, tea.id)
        );
        let (tea, rent) = (tea.id.to_string(), rent.id.to_string());
        assert_eq!(serve.join().unwrap(), [rent.clone(), tea, rent]);
        let seen = format!("{:?}", model.seen_histories().last().unwrap());
        for shown in [
            format!("; id {first}):\\nTea at four."),
            format!("- id {second}; kept"),
            format!("; id {second}):\\nRent is due."),
            format!("nothing to do with {first}."),
            format!("nothing to do with {second}."),
            format!("\"id\": String(\"{third}\")"),
        ] {
            assert!(seen.contains(&shown), "{shown}: {seen}");
        }
        assert!(!seen.contains("bbbbbbbb") && !seen.contains("eeeeeeee"));
        assert!(!seen.contains("ffffffff"), "{seen}");
    }

    /// A run's loop holds an answer given while a program the run
    /// started is still going: the model is told, asks after it, and the
    /// answer it gives then is the run's.
    #[test]
    fn a_runs_answer_waits_for_the_programs_it_started() {
        use hatchling_loop::{FakeModel, Message, ModelAction, ToolCall};
        let (broker, agent) = UnixStream::pair().unwrap();
        let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
        config.broker = BrokerAddress::Connection(handed(agent));
        config.broker_uid = PeerUid::from_kernel(rustix::process::getuid().as_raw());
        config.run_chat = true;
        let serve = room_serving(broker);
        let cell = Cell::new(config)
            .check_preconditions()
            .and_then(Cell::connect_broker)
            .and_then(Cell::authorize)
            .and_then(Cell::handshake)
            .unwrap();
        let asks = |name: &str, arguments| {
            ModelAction::ToolCalls(vec![ToolCall {
                name: name.to_owned(),
                arguments,
            }])
        };
        let model = FakeModel::new(vec![
            asks("run", serde_json::json!({ "command": ["sleep", "12"] })),
            ModelAction::Text(String::from("It is still running. I'll look in a moment.")),
            asks("run_check", serde_json::json!({ "job": "j-1" })),
            ModelAction::Text(String::from("It finished.")),
        ]);
        let result = cell
            .run_loop_delegating(
                hatchling_loop::PromptKind::Chat,
                &model,
                String::from("Run it and tell me how it went."),
                hatchling_loop::LoopBudget { max_steps: 6 },
                None,
            )
            .unwrap();
        assert_eq!(result.answer, "It finished.");
        assert_eq!(result.steps, 4);
        let seen = model.seen_histories();
        let third = seen.get(2).unwrap();
        assert!(
            matches!(third.last(), Some(Message::Note(text)) if text.contains("still running: j-1. ")),
            "{third:?}"
        );
        assert_eq!(
            result
                .history
                .iter()
                .filter(|message| matches!(message, Message::Note(_)))
                .count(),
            1,
            "nothing is left once the program has ended"
        );
        drop(cell);
        assert_eq!(serve.join().unwrap().len(), 2);
    }

    #[test]
    fn check_preconditions_fails_closed_when_parent_dir_missing() {
        let cell = Cell::new(config_with_socket("/no/such/dir-xyz/broker.sock"));
        let err = cell.check_preconditions().unwrap_err();
        assert!(matches!(err, Error::PreconditionFailed(_)));
    }

    #[test]
    fn connect_broker_fails_closed_when_socket_missing() {
        let path = test_socket_path("missing");
        let _ = std::fs::remove_file(&path);
        let cell = Cell::new(config_with_socket(&path))
            .check_preconditions()
            .unwrap();
        let err = cell.connect_broker().unwrap_err();
        assert!(matches!(err, Error::BrokerConnect { .. }));
        if let Error::BrokerConnect { socket, source } = err {
            assert_eq!(socket.as_path(), Path::new(&*path));
            assert_eq!(source.kind(), ErrorKind::NotFound);
        }
    }

    #[test]
    fn connect_broker_fails_closed_when_connection_refused() {
        // A regular file where the socket should be: the path exists but
        // nothing is listening on it.
        let path = test_socket_path("refused");
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, b"not a socket").unwrap();
        let cell = Cell::new(config_with_socket(&path))
            .check_preconditions()
            .unwrap();
        let err = cell.connect_broker().unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(matches!(err, Error::BrokerConnect { .. }));
        if let Error::BrokerConnect { socket, source } = err {
            assert_eq!(socket.as_path(), Path::new(&*path));
            assert_eq!(source.kind(), ErrorKind::ConnectionRefused);
        }
    }

    #[test]
    fn connect_broker_establishes_a_live_connection() {
        let (listener, path) = bind_test_listener("live");
        let _cell = Cell::new(config_with_socket(&path))
            .check_preconditions()
            .unwrap()
            .connect_broker()
            .unwrap();

        // The listener observed the connection arrive; the byte-level
        // liveness is proven by the handshake tests, which run the full
        // HELLO/WELCOME exchange over a connection made the same way.
        let (_server, _) = listener.accept().unwrap();
    }

    #[test]
    fn authorize_succeeds_when_kernel_uid_matches_config() {
        let (listener, path) = bind_test_listener("authz-ok");
        let uid = rustix::process::getuid().as_raw();
        let mut config = config_with_socket(&path);
        config.broker_uid = PeerUid::from_kernel(uid);
        let cell = Cell::new(config)
            .check_preconditions()
            .unwrap()
            .connect_broker()
            .unwrap();
        let (_server, _) = listener.accept().unwrap();

        let authorized = cell.authorize().unwrap();
        assert_eq!(authorized.config().cell_id.as_str(), "cell-01");
    }

    #[test]
    fn authorize_fails_closed_when_kernel_uid_mismatches() {
        let (listener, path) = bind_test_listener("authz-deny");
        let real_uid = rustix::process::getuid().as_raw();
        let mut config = config_with_socket(&path);
        // Deliberately wrong: the kernel will report our real uid.
        config.broker_uid = PeerUid::from_kernel(real_uid.wrapping_add(1));
        let cell = Cell::new(config)
            .check_preconditions()
            .unwrap()
            .connect_broker()
            .unwrap();
        let (_server, _) = listener.accept().unwrap();

        let err = cell.authorize().unwrap_err();
        assert!(matches!(err, Error::BrokerUnauthorized { .. }));
        if let Error::BrokerUnauthorized { expected, actual } = err {
            assert_eq!(expected, PeerUid::from_kernel(real_uid.wrapping_add(1)));
            assert_eq!(actual, PeerUid::from_kernel(real_uid));
        }
    }

    /// A run starts its last turn 90 seconds before its deadline, at once
    /// when that's already past (WO-051).
    #[test]
    fn a_run_wraps_up_90_seconds_before_its_deadline() {
        let start = std::time::Instant::now();
        let at = before_at(1_000 + 100, WRAP_UP, 1_000);
        let ahead = at.saturating_duration_since(start);
        assert!(
            (std::time::Duration::from_secs(9)..=std::time::Duration::from_secs(11))
                .contains(&ahead),
            "{ahead:?}"
        );
        for left in [90, 30, 0, -50] {
            let at = before_at(1_000 + left, WRAP_UP, 1_000);
            assert!(at <= std::time::Instant::now(), "{left}");
        }
        assert_eq!(WRAP_UP, std::time::Duration::from_secs(90));
    }

    /// A model that calls a tool that fails for as long as it's offered any,
    /// and then says where it got to: with no room or no tokens left, its next
    /// turn is its last. It keeps what it was told on that turn.
    struct AtALimit {
        room: bool,
        tokens: bool,
        told: std::sync::Mutex<Option<String>>,
    }

    impl hatchling_loop::Model for AtALimit {
        fn fits(
            &self,
            _: &[hatchling_loop::Message],
            tools: &[hatchling_loop::ToolDescription],
        ) -> bool {
            self.room || tools.is_empty()
        }

        fn affords(
            &self,
            _: &[hatchling_loop::Message],
            _: &[hatchling_loop::ToolDescription],
        ) -> bool {
            self.tokens
        }

        fn next_action(
            &self,
            messages: &[hatchling_loop::Message],
            tools: &[hatchling_loop::ToolDescription],
        ) -> Result<hatchling_loop::ModelAction, hatchling_loop::Error> {
            use hatchling_loop::{Message, ModelAction};
            if tools.is_empty() {
                if let Some(Message::Note(note)) = messages.last() {
                    *self.told.lock().unwrap() = Some(note.clone());
                }
                return Ok(ModelAction::Text(String::from("This far.")));
            }
            Ok(ModelAction::ToolCalls(vec![hatchling_loop::ToolCall {
                name: String::from("skill_invoke"),
                arguments: serde_json::json!({"skill": "x@1", "capability": "run", "input": ""}),
            }]))
        }
    }

    /// A run that `config` is for, taken to `limit`: what its model was told
    /// on its last turn, and the limit its answer was given at.
    fn taken_to(
        limit: hatchling_loop::Limit,
        mut config: Config,
    ) -> (Option<String>, Option<hatchling_loop::Limit>) {
        use hatchling_core::framing::{read_frame, write_frame};
        use hatchling_core::{ChatResult, SessionResponse};
        use hatchling_loop::Limit;
        let (broker, agent) = UnixStream::pair().unwrap();
        config.run_deadline = (limit == Limit::Time).then_some(0);
        // No message of the owner's, which fails every other op it's asked.
        let serve = std::thread::spawn(move || {
            let nothing = SessionResponse::Chat(ChatResult::More {
                messages: Vec::new(),
            });
            let reply = serde_json::to_vec(&nothing).unwrap();
            while read_frame(&broker).is_ok() {
                write_frame(&broker, &reply).unwrap();
            }
        });
        let cell = Cell::<Ready> {
            config,
            broker: Some(agent),
            state: PhantomData,
        };
        let model = AtALimit {
            room: limit != Limit::Room,
            tokens: limit != Limit::Tokens,
            told: std::sync::Mutex::default(),
        };
        let max_steps = if limit == Limit::Steps { 2 } else { 20 };
        let result = cell
            .run_loop_delegating(
                hatchling_loop::PromptKind::Worker,
                &model,
                String::from("Fill the table."),
                hatchling_loop::LoopBudget { max_steps },
                None,
            )
            .unwrap();
        drop(cell);
        serve.join().unwrap();
        assert_eq!(result.answer, "This far.");
        (model.told.into_inner().unwrap(), result.limit)
    }

    /// At each limit, a chat's run, a subagent's and one with nobody there are
    /// each told their own last words, those of that limit.
    #[test]
    fn a_run_at_a_limit_is_told_the_last_words_of_its_kind() {
        use hatchling_loop::Limit;
        for (chat, subagent) in [(true, false), (false, true), (false, false)] {
            let config = || {
                let mut config = config_with_socket("/no/such/dir-xyz/broker.sock");
                config.run_chat = chat;
                config.run_subagent = subagent;
                config
            };
            let words = crate::last_words::of(&config());
            for (limit, told) in [
                (Limit::Time, words.time),
                (Limit::Tokens, words.tokens),
                (Limit::Room, words.room),
                (Limit::Steps, words.step),
                (Limit::Repeats, words.repeated),
            ] {
                assert_eq!(
                    taken_to(limit, config()),
                    (Some(told), Some(limit)),
                    "chat: {chat}, subagent: {subagent}"
                );
            }
        }
    }
}
