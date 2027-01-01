//! The local API: Hatchling as infrastructure, for external
//! agents, scripts and tools on this machine.
//!
//! The API speaks the frontend protocol ([`hatchling_core::ui`]) on a
//! Unix socket at `HATCHLING_API_SOCKET`, one frame per request and per
//! response, in the session's length-prefixed framing:
//!
//! 0. A peer that is not the socket's owner, by the kernel's peer
//!    credentials, is closed before a byte is read.
//! 1. The caller's first frame is `hello`. A version mismatch is answered
//!    `incompatible`, with the sentence for the person; a caller the
//!    deployment's [`Provider`] does not admit is closed without a word.
//!    Otherwise `welcome`.
//! 2. `subscribe` replays the retained events after the caller's mark,
//!    then follows new ones (see [`crate::api_stream`]), those the caller
//!    is shown ([`crate::api_ops::Shown`]).
//! 3. Each `action` gets one `action_result`, with the same request id. An
//!    answer too long for one frame begins with `action_part`s
//!    ([`hatchling_core::ui::parts`]).
//!
//! This module is the adapter, and only transports. It holds no rule
//! about who may do what: the provider names the caller,
//! [`crate::api_auth::admit`] narrows its grants to the owner's, and
//! [`crate::api_ops`] decides each action and records it. The arch check
//! holds this file to that, as it does the frontend host.
//!
//! The socket is owner-only (`0600`), outside the cell's sight, and never
//! started for the agent's own uid. There is no network listener (see
//! [`crate::api_auth`]).
//!
//! The UI socket (`HATCHLING_UI_SOCKET`), when it's set, is served the
//! same way beside it, with one difference: its callers are named by a
//! [`TokenProvider`], which also wants the UI token. Both share one
//! stream and one activity log.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hatchling_channel::LocalHub;
use hatchling_core::PeerUid;
use hatchling_core::framing::{MAX_FRAME_BYTES, read_frame_or_eof, write_frame};
use hatchling_core::ui::operator::SessionSocket;
use hatchling_core::ui::parts::in_parts;
use hatchling_core::ui::{
    ActionRefusal, ApiOutcome, ApiRequest, SignInOp, UiAction, UiActionResult, UiRequest,
    UiResponse, negotiate,
};
use hatchling_vault::OpensStores;
use zeroize::Zeroizing;

use crate::api_auth::{
    ApiConfig, Caller, PeerProvider, Provider, TokenProvider, admit, mint_ui_token_for,
    ui_token_path,
};
use crate::api_ops::{Audit, Ops, Replies, Shown};
use crate::api_stream::{Bus, FOLLOW_POLL, Follower, Told};
use crate::connections::ConnectionSlots;
use crate::conversation_store::side::SideChats;
use crate::listener::bind_owner_socket;
use crate::serve::session_error;
use crate::skills::Skills;
use crate::{Config, Error};

/// The API socket's mode bits: owner only.
pub const API_SOCKET_MODE: u32 = 0o600;

/// Most API connections served at once.
pub const API_MAX_CONNECTIONS: usize = 8;

/// How long a new connection may take to say `hello`.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a connection with a call on may send nothing. A page in a call
/// sends sound about ten times a second.
pub(crate) const CALL_SILENT: Duration = Duration::from_secs(10);

/// How long a write may block on a slow caller before the connection
/// ends.
pub const API_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the stream waits for a new event before it looks again
/// whether its connection has ended.
const STREAM_WAIT: Duration = Duration::from_millis(500);

/// A bound socket of the API, the provider that names its callers, and
/// which socket it is, for the operator.
struct Door {
    listener: UnixListener,
    provider: Box<dyn Provider>,
    socket: SessionSocket,
}

/// The bound API: its socket and, when it has one, the UI's, each with
/// the provider that names its callers; its stream; and the activity log
/// its calls are recorded in.
pub struct Api {
    local: Door,
    ui: Option<Door>,
    /// The only uid a byte is read from: the sockets' owner, the broker.
    owner: PeerUid,
    bus: Arc<Bus>,
    log: PathBuf,
    slots: ConnectionSlots,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api")
            .field("log", &self.log)
            .finish_non_exhaustive()
    }
}

/// The broker's API, bound, when one is configured.
///
/// The broker's owner ([`crate::owner::owner`]), for whom the sockets are
/// made, is its one local caller, with the configured grants; on the UI
/// socket, it must also present the UI token, minted here.
///
/// # Errors
///
/// Returns [`Error::InvalidConfig`] when the API would serve the agent's
/// own uid, or for a UI socket without an API socket; the bind errors of
/// [`bind_owner_socket`]; or [`mint_ui_token_for`]'s.
pub fn open_api(config: &Config, api: &ApiConfig) -> Result<Option<Api>, Error> {
    api.check_sockets()?;
    let Some(socket) = &api.socket else {
        return Ok(None);
    };
    // The sockets are made for the broker's owner and given to it: its
    // uid, recorded at start, never read back from a path.
    let owner = PeerUid::from_kernel(crate::owner::owner()?);
    refuse_the_agents(config, owner)?;
    let listener = bind_owner_socket(socket, API_SOCKET_MODE, owner.as_u32())?;
    let peer = PeerProvider::new(owner, api.grants.clone());
    let mut opened = Api::new(
        listener,
        Box::new(peer.clone()),
        config.scheduler.activity_log(),
    );
    if let Some(ui_socket) = &api.ui_socket {
        let listener = bind_owner_socket(ui_socket, API_SOCKET_MODE, owner.as_u32())?;
        let token = mint_ui_token_for(&ui_token_path(ui_socket), owner.as_u32())?;
        opened = opened.with_ui(listener, Box::new(TokenProvider::new(peer, token)));
    }
    Ok(Some(opened))
}

/// Refuses an API whose `owner` is the user `config`'s agent runs as:
/// the agent would be admitted as the owner. `doctor` says it too (#1333).
///
/// # Errors
///
/// [`Error::InvalidConfig`] when they're the same.
pub(crate) fn refuse_the_agents(config: &Config, owner: PeerUid) -> Result<(), Error> {
    if owner != config.agent_uid {
        return Ok(());
    }
    Err(Error::InvalidConfig {
        key: "HATCHLING_API_SOCKET",
        reason: format!(
            "the API serves uid {owner}, the broker's owner, which is also the agent's: \
             the cell could drive the API; {}",
            crate::cell::OWN_UID_HINT
        ),
    })
}

impl Api {
    /// The API on `listener`, naming callers with `provider` and
    /// recording calls in `log`.
    #[must_use]
    pub fn new(listener: UnixListener, provider: Box<dyn Provider>, log: PathBuf) -> Self {
        Self {
            local: Door {
                listener,
                provider,
                socket: SessionSocket::Api,
            },
            ui: None,
            owner: PeerUid::from_kernel(crate::owner::recorded()),
            bus: Arc::new(Bus::starting_now()),
            log,
            slots: ConnectionSlots::new(API_MAX_CONNECTIONS),
        }
    }

    /// This API, also serving the UI on `listener`, its callers named by
    /// `provider`.
    #[must_use]
    pub fn with_ui(mut self, listener: UnixListener, provider: Box<dyn Provider>) -> Self {
        self.ui = Some(Door {
            listener,
            provider,
            socket: SessionSocket::Ui,
        });
        self
    }

    /// Whether it serves the UI too.
    #[must_use]
    pub const fn serves_ui(&self) -> bool {
        self.ui.is_some()
    }

    /// The API's stream.
    #[must_use]
    pub const fn bus(&self) -> &Arc<Bus> {
        &self.bus
    }

    /// Follows the activity log onto the stream, and serves callers,
    /// each on its own thread, forever. `hub` is the local channel's,
    /// when the broker has one, and `sides` are the side chats beside it
    /// (WO-078).
    pub fn serve(
        &self,
        config: &Config,
        key: &dyn OpensStores,
        skills: &Skills,
        hub: Option<&LocalHub>,
        sides: Option<&SideChats<'_>>,
    ) -> ! {
        let ops = Ops::new(config, key, skills, hub, Arc::clone(&self.bus)).with_sides(sides);
        // A reply with no client to take it, a scheduled run's result
        // above all, is kept on the stream, for the app to show whenever
        // it connects.
        if let Some(hub) = hub {
            crate::api_ops::keep_for_the_app(hub, &self.bus);
        }
        // The conversation the chat resumes is shown first (WO-026).
        let kept = hub.and_then(|_| crate::conversation_store::ConversationStore::of(config, key));
        let resumed = kept
            .as_ref()
            .map(|store| crate::conversation_store::at_start(store, config));
        if let Some(resumed) = resumed {
            crate::conversation_store::show(&self.bus, resumed);
        }
        // Kept that the owner was told, by one that has the key to it.
        let (nights_told, nights) = std::sync::mpsc::channel();
        on_the_stream(config, &self.bus, sides, || {
            // A conversation the chat doesn't resume is a new one to the
            // Library too, so what was handed over before isn't grouped with it
            // (WO-043).
            if hub.is_some() {
                static LIBRARY_START: std::sync::Once = std::sync::Once::new();
                crate::library::at_start(
                    &LIBRARY_START,
                    config,
                    key,
                    crate::conversation_store::goes_on(resumed),
                );
            }
            // What the owner is asked to approve, and what they decided, go
            // out on this stream (WO-027).
            crate::approval_board::board(config).attach(Arc::clone(&self.bus));
            if config.scheduler.enabled() {
                crate::approval_board::board(config)
                    .keep_decisions(config.scheduler.decisions_log());
            }
            // A lasting wish kept at night that no app was sent before the broker
            // stopped is told now (WO-081).
            let memories = config.clone();
            self.bus.tells_of_memories(Box::new(move |id| {
                if id == crate::memory_nothing::NOTICE {
                    let _ = nights_told.send(());
                } else {
                    crate::memory_told::told(&memories, id);
                }
            }));
            crate::memory_told::tell(config);
            // So are nights of the memory loop that came to nothing (#1539).
            crate::memory_nothing::tell_at_start(config, key);
            // So do the agent's browsers, for the owner to watch and stop
            // (WO-029).
            crate::browser_board::board(config).attach(Arc::clone(&self.bus));
        });
        // The files that wait for the owner's yes are asked about again (#1525),
        // and one that no longer waits has its line in the log by now.
        crate::waiting_ops::at_start(config, key, Some(&self.bus));
        // What the log holds already is on the stream before anyone is let
        // in, or it would come to them as news (#1409).
        let mut follower = Follower::new(self.log.clone());
        follower.poll(&self.bus);
        std::thread::scope(|scope| {
            scope.spawn(|| follower.follow(&self.bus, FOLLOW_POLL));
            scope.spawn(move || {
                for () in nights {
                    crate::memory_nothing::told(config, key);
                }
            });
            for door in std::iter::once(&self.local).chain(self.ui.as_ref()) {
                let ops = &ops;
                scope.spawn(move || {
                    loop {
                        match door.listener.accept() {
                            Ok((stream, _)) => match self.slots.try_acquire() {
                                Ok(slot) => {
                                    scope.spawn(move || {
                                        self.serve_door(
                                            &stream,
                                            door.provider.as_ref(),
                                            door.socket,
                                            ops,
                                        );
                                        drop(slot);
                                    });
                                }
                                Err(full) => {
                                    if full.first_of_episode {
                                        tracing::warn!(
                                            max = API_MAX_CONNECTIONS,
                                            "API connection cap reached: closing new connections until one ends"
                                        );
                                    }
                                }
                            },
                            Err(source) => tracing::error!(%source, "API accept failed"),
                        }
                    }
                });
            }
            loop {
                std::thread::park();
            }
        })
    }

    /// Serves one caller of the API socket on `stream` until it closes,
    /// or breaks the protocol.
    pub fn serve_client(&self, stream: &UnixStream, ops: &Ops<'_>) {
        self.serve_door(
            stream,
            self.local.provider.as_ref(),
            SessionSocket::Api,
            ops,
        );
    }

    /// Serves one caller on `stream`, which came in on `socket`, named by
    /// `provider`, until it closes, or breaks the protocol.
    fn serve_door(
        &self,
        stream: &UnixStream,
        provider: &dyn Provider,
        socket: SessionSocket,
        ops: &Ops<'_>,
    ) {
        let connection =
            crate::approval::random_hex("api-").unwrap_or_else(|_| String::from("api-unnamed"));
        let mut audit = Audit::new(self.log.clone(), connection.clone());
        let door = (connection.as_str(), socket);
        if let Err(error) = self.session(stream, provider, door, ops, &mut audit) {
            tracing::info!(?error, "API connection ended");
        }
    }

    /// The handshake, then the caller's requests; while they're served,
    /// the connection is listed for the operator as `door`: its id and
    /// socket.
    fn session(
        &self,
        stream: &UnixStream,
        provider: &dyn Provider,
        door: (&str, SessionSocket),
        ops: &Ops<'_>,
        audit: &mut Audit,
    ) -> Result<(), Error> {
        // The kernel's word first: a peer that is not the socket's
        // owner gets no byte read, let alone answered. The provider still
        // names the caller after `hello`.
        if !crate::api_auth::from_owner(stream, self.owner) {
            audit.record(None, ApiRequest::Hello, ApiOutcome::Refused);
            return Ok(());
        }
        let io = |source| Error::SessionIo { source };
        stream.set_read_timeout(Some(HELLO_TIMEOUT)).map_err(io)?;
        stream
            .set_write_timeout(Some(API_WRITE_TIMEOUT))
            .map_err(io)?;
        let writer = Mutex::new(stream.try_clone().map_err(io)?);
        let Some(first) = next_frame(stream)? else {
            return Ok(());
        };
        let request = decode(&first)?;
        let UiRequest::Hello {
            schema_version,
            token,
            side_chats,
            ..
        } = &request
        else {
            audit.record(None, ApiRequest::of(&request), ApiOutcome::Refused);
            if let UiRequest::Action { request_id, .. } = &request {
                let refused = UiActionResult::Refused {
                    reason: ActionRefusal::NotConnected,
                };
                send(
                    &writer,
                    &UiResponse::ActionResult {
                        request_id: request_id.clone(),
                        result: refused,
                    },
                )?;
            }
            return Ok(());
        };
        let answer = negotiate(*schema_version);
        if matches!(answer, UiResponse::Incompatible { .. }) {
            audit.record(None, ApiRequest::Hello, ApiOutcome::Refused);
            return send(&writer, &answer);
        }
        let Some(caller) = admit(provider, &ops.owner_grants(), stream, token.as_ref()) else {
            audit.record(None, ApiRequest::Hello, ApiOutcome::Refused);
            return Ok(());
        };
        // The welcome tells the app what it holds, so a schedule it makes
        // names grants it may give; and how far what's kept for it goes, so
        // it knows when it has all of it: not by an event it's never sent.
        let sees = (ops.shown(&caller), *side_chats);
        let kept_to = self.bus.newest(|told| framed(told, sees).is_some());
        let answer = match answer {
            UiResponse::Welcome {
                schema_version,
                session_protocol,
                ..
            } => UiResponse::Welcome {
                schema_version,
                session_protocol,
                grants: caller.grants().iter().cloned().collect(),
                kept_to,
            },
            other @ (UiResponse::Incompatible { .. }
            | UiResponse::Event(_)
            | UiResponse::ActionPart { .. }
            | UiResponse::ActionResult { .. }
            | UiResponse::Call { .. }) => other,
        };
        // Listed before it is welcomed: a caller that has its welcome is
        // already one the operator can see.
        let _open = crate::machine::Open::start(door.0, door.1);
        send(&writer, &answer)?;
        audit.record(Some(&caller), ApiRequest::Hello, ApiOutcome::Served);
        stream.set_read_timeout(None).map_err(io)?;
        let ended = AtomicBool::new(false);
        let (bus, out, done) = (self.bus.as_ref(), &writer, &ended);
        std::thread::scope(|scope| {
            let door = door.1;
            let served = requests(stream, ops, audit, &caller, door, out, |after| {
                scope.spawn(move || follow(bus, sees, out, done, after));
            });
            ended.store(true, Ordering::Relaxed);
            served
        })
    }
}

/// Whether `action` is one a caller on `socket` may never ask. The web app
/// takes no sign-in password or key, so a password to keep comes only on the
/// API socket, from `hatchling-broker sign-in add` in the owner's own
/// terminal.
fn closed_to(socket: SessionSocket, action: &UiAction) -> bool {
    socket == SessionSocket::Ui
        && matches!(
            action,
            UiAction::ManageSignIns {
                op: SignInOp::Store { .. }
            }
        )
}

/// The caller's requests after the handshake, on `socket`; `subscribe`
/// starts the stream, once, after the event it's given. A file the
/// connection was sending in when it ended, however it ended, is kept as let
/// go (WO-041).
fn requests(
    stream: &UnixStream,
    ops: &Ops<'_>,
    audit: &mut Audit,
    caller: &Caller,
    socket: SessionSocket,
    writer: &Mutex<UnixStream>,
    subscribe: impl FnMut(Option<u64>),
) -> Result<(), Error> {
    let mut replies = Replies::default();
    let answered = answer(
        stream,
        ops,
        audit,
        caller,
        (socket, writer),
        subscribe,
        &mut replies,
    );
    if let Some(left) = replies.abandon() {
        audit.keep(left);
    }
    replies.calling.hang_up(Instant::now());
    if let Some(called) = replies.calling.take_ended() {
        audit.keep(called);
    }
    answered
}

/// [`requests`], with the connection's `replies`.
fn answer<'a>(
    stream: &UnixStream,
    ops: &Ops<'a>,
    audit: &mut Audit,
    caller: &Caller,
    (socket, writer): (SessionSocket, &Mutex<UnixStream>),
    mut subscribe: impl FnMut(Option<u64>),
    replies: &mut Replies<'a>,
) -> Result<(), Error> {
    let mut subscribed = false;
    let mut on_call = false;
    loop {
        // A page in a call sends sound all the time: one that stopped has
        // stopped for good, and its call would be kept on.
        if on_call != replies.calling.is_on() {
            on_call = !on_call;
            stream
                .set_read_timeout(on_call.then_some(ops.call_silent()))
                .map_err(|source| Error::SessionIo { source })?;
        }
        let Some(frame) = next_frame(stream)? else {
            return Ok(());
        };
        match decode(&frame)? {
            UiRequest::Hello { .. } => {
                audit.record(Some(caller), ApiRequest::Hello, ApiOutcome::Refused);
                return Ok(());
            }
            UiRequest::Subscribe { after_seq } => {
                let outcome = if subscribed {
                    ApiOutcome::Refused
                } else {
                    ApiOutcome::Served
                };
                audit.record(Some(caller), ApiRequest::Subscribe, outcome);
                if !subscribed {
                    subscribed = true;
                    subscribe(after_seq);
                }
            }
            UiRequest::Action { request_id, action } => {
                let (result, outcome) = if closed_to(socket, &action) {
                    let reason = ActionRefusal::Unavailable;
                    (UiActionResult::Refused { reason }, ApiOutcome::Refused)
                } else {
                    ops.handle(caller, &action, replies)
                };
                audited(audit, caller, &action, outcome, replies);
                reply(writer, request_id, result)?;
                for (call_id, update) in replies.calling.take_news() {
                    send(writer, &UiResponse::Call { call_id, update })?;
                }
            }
        }
    }
}

/// Keeps one action of `caller`'s in the audit trail, as the API answered
/// it. A file in is kept once, by how it ended, and not by its parts
/// (WO-041): a part the backend answered isn't a line of its own. A file
/// out is kept by its beginning, and not by its parts, the same way. So is a
/// call (WO-049), by its start and how long it was, and never by its sound.
fn audited(
    audit: &mut Audit,
    caller: &Caller,
    action: &UiAction,
    outcome: ApiOutcome,
    replies: &mut Replies<'_>,
) {
    let part = matches!(
        action,
        UiAction::FileInPart { .. } | UiAction::FileOutPart { .. } | UiAction::CallSound { .. }
    );
    if !(part && outcome == ApiOutcome::Served) {
        audit.record(Some(caller), ApiRequest::of_action(action), outcome);
    }
    if let Some(crossed) = replies.take_crossed() {
        audit.keep(crossed);
    }
    if let Some(called) = replies.calling.take_ended() {
        audit.keep(called);
    }
}

/// `told` as a connection is sent it: the frame's bytes. The welcome's
/// `kept_to` and the stream both go by this, so a client never waits for an
/// event it isn't sent.
///
/// None for one the caller isn't `shown`, and one too long for a frame. An
/// app that didn't say it knows `sides`, the side chats, is sent the main
/// chat's alone (WO-078).
fn framed(told: Told, (shown, sides): (Shown, bool)) -> Option<Vec<u8>> {
    if !shown.sends(&told.event.body) {
        return None;
    }
    encoded(&UiResponse::Event(told.to(sides)?)).unwrap_or_else(|error| {
        tracing::error!(?error, "an event couldn't be sent to the app");
        None
    })
}

/// Sends the stream's events after `after` that a connection which `sees` so
/// much is sent ([`framed`]), and each new one as it arrives, until the
/// connection ends or a write fails.
fn follow(
    bus: &Bus,
    sees: (Shown, bool),
    writer: &Mutex<UnixStream>,
    ended: &AtomicBool,
    after: Option<u64>,
) {
    let mut mark = after;
    while !ended.load(Ordering::Relaxed) {
        for told in bus.wait_told(mark, STREAM_WAIT) {
            let seq = told.event.seq;
            mark = Some(seq);
            let Some(frame) = framed(told, sees) else {
                continue;
            };
            if write_out(writer, &frame).is_err() {
                return;
            }
            bus.sent(seq);
        }
    }
}

/// The caller's next frame, or `None` at a clean close: wiped once it's
/// dropped. A frame can carry what the owner typed for the broker to pass
/// on and never keep, a sign-in's username and password or a one-time code
/// (WO-030, WO-031): unwiped, its bytes would stay in the broker's freed
/// memory, for anything that reads it later to find.
fn next_frame(stream: &UnixStream) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
    read_frame_or_eof(stream)
        .map(|frame| frame.map(Zeroizing::new))
        .map_err(session_error)
}

/// One request frame.
fn decode(frame: &[u8]) -> Result<UiRequest, Error> {
    serde_json::from_slice(frame).map_err(|error| Error::SessionProtocol {
        reason: format!("API frame is not a request: {error}"),
    })
}

/// Answers the action `request_id` with `result`: in parts when it's too
/// long for a frame, or saying so when it can't be, so one answer never
/// ends the connection (#863).
fn reply(
    writer: &Mutex<UnixStream>,
    request_id: String,
    result: UiActionResult,
) -> Result<(), Error> {
    for frame in answer_frames(request_id, result) {
        send(writer, &frame)?;
    }
    Ok(())
}

/// The frames that answer the action `request_id` with `result`, the last
/// of them its `action_result`.
pub(crate) fn answer_frames(request_id: String, result: UiActionResult) -> Vec<UiResponse> {
    let mut parts = in_parts(&request_id, result).unwrap_or_else(|| {
        tracing::error!("an answer to the app was too long to send, even in parts");
        vec![UiActionResult::Refused {
            reason: ActionRefusal::TooBig,
        }]
    });
    let last = parts.pop();
    let mut frames: Vec<UiResponse> = parts
        .into_iter()
        .map(|result| UiResponse::ActionPart {
            request_id: request_id.clone(),
            result,
        })
        .collect();
    frames.extend(last.map(|result| UiResponse::ActionResult { request_id, result }));
    frames
}

/// `response` as a frame's bytes: none when it's too long for one, which the
/// log says.
fn encoded(response: &UiResponse) -> Result<Option<Vec<u8>>, Error> {
    let payload = serde_json::to_vec(response).map_err(|error| Error::SessionProtocol {
        reason: format!("API response encode failed: {error}"),
    })?;
    if payload.len() > MAX_FRAME_BYTES {
        tracing::error!(
            bytes = payload.len(),
            max = MAX_FRAME_BYTES,
            "a response to the app was too long to send"
        );
        return Ok(None);
    }
    Ok(Some(payload))
}

/// Writes one frame.
fn write_out(writer: &Mutex<UnixStream>, frame: &[u8]) -> Result<(), Error> {
    let stream = writer.lock().unwrap_or_else(PoisonError::into_inner);
    write_frame(&stream, frame).map_err(session_error)
}

/// Writes one response frame, unless it's too long for one: then none of it
/// is sent, and the connection is as it was.
fn send(writer: &Mutex<UnixStream>, response: &UiResponse) -> Result<(), Error> {
    encoded(response)?.map_or(Ok(()), |frame| write_out(writer, &frame))
}

/// Shows what's said in each of the side chats `sides` on `bus`, and what was
/// said there before, and then each scheduled run's start and end. One that a
/// schedule has come back `meanwhile` is shown too (#1494). One that comes back
/// after this is put there by that.
pub(crate) fn on_the_stream(
    config: &Config,
    bus: &Arc<Bus>,
    sides: Option<&SideChats<'_>>,
    meanwhile: impl FnOnce(),
) {
    let all = || sides.map(SideChats::all).unwrap_or_default();
    for side in all() {
        crate::api_ops::keep_side_for_the_app(&side, bus);
        crate::conversation_store::show_side(bus, &side);
    }
    meanwhile();
    crate::app_stream::stream(config).attach(Arc::clone(bus));
    for side in all() {
        crate::api_ops::keep_side_for_the_app(&side, bus);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::os::unix::fs::MetadataExt as _;
    use std::path::Path;

    use hatchling_core::SocketPath;
    use hatchling_core::framing::read_frame;
    use hatchling_core::messages::{ScheduleGrant, ScheduleOp, ScheduleSpec};
    use hatchling_core::subagent::{ActivityEvent, SubagentEvent};
    use hatchling_core::ui::{
        ApiOutcome, ApiRequest, ApiToken, ChatAuthor, ChatMessage, UI_SCHEMA_VERSION, UiAction,
        UiEventBody,
    };

    use super::*;
    use crate::api_auth::tests::{Scratch, owner_config, real_uid, scratch};
    use crate::config::{GoalsAction, SkillConfig};
    use crate::test_socket::TestSocket;
    use hatchling_vault::MasterKey;

    fn goals() -> ScheduleGrant {
        ScheduleGrant::Goals {
            action: String::from("query-goals"),
        }
    }

    /// A socket path under `/tmp`, unique per test and process.
    fn socket_path(name: &str) -> SocketPath {
        format!("/tmp/hlapi-{}-{name}.sock", std::process::id())
            .parse()
            .unwrap()
    }

    /// The owner's config, scheduling (and so the activity log) under `dir`.
    fn config_in(dir: &Scratch) -> Config {
        let mut config = owner_config(Some(&dir.0.join("schedules").to_string_lossy()));
        config.goals.grants = vec![GoalsAction::QueryGoals];
        config
    }

    fn api_with(provider: Box<dyn Provider>, log: PathBuf, name: &str) -> (Api, TestSocket) {
        let socket = socket_path(name);
        let _ = std::fs::remove_file(socket.as_path());
        let guard = TestSocket::new(socket.as_path().to_string_lossy());
        let listener = UnixListener::bind(socket.as_path()).unwrap();
        (Api::new(listener, provider, log), guard)
    }

    fn write(stream: &UnixStream, request: &UiRequest) {
        write_frame(stream, &serde_json::to_vec(request).unwrap()).unwrap();
    }

    fn read(stream: &UnixStream) -> UiResponse {
        serde_json::from_slice(&read_frame(stream).unwrap()).unwrap()
    }

    /// Whether the other end closed with nothing more to say.
    fn closed(stream: &UnixStream) -> bool {
        matches!(read_frame_or_eof(stream), Ok(None))
    }

    /// Whether the broker answered nothing and hung up: the end of the
    /// stream, or a reset when it closed with the caller's bytes unread.
    fn hung_up_unanswered(stream: &UnixStream) -> bool {
        match read_frame_or_eof(stream) {
            Ok(None) => true,
            Err(hatchling_core::Error::FrameIo { source }) => {
                source.kind() == std::io::ErrorKind::ConnectionReset
            }
            Ok(Some(_)) | Err(_) => false,
        }
    }

    fn hello(token: Option<&str>) -> UiRequest {
        UiRequest::Hello {
            schema_version: UI_SCHEMA_VERSION,
            client: String::from("test-script"),
            token: token.map(|text| ApiToken::new(text.to_owned())),
            side_chats: false,
        }
    }

    /// The first frame of an app that knows side chats, when it does.
    fn hello_from(knows_side_chats: bool) -> UiRequest {
        UiRequest::Hello {
            schema_version: UI_SCHEMA_VERSION,
            client: String::from("test-script"),
            token: None,
            side_chats: knows_side_chats,
        }
    }

    fn action(id: &str, action: UiAction) -> UiRequest {
        UiRequest::Action {
            request_id: id.to_owned(),
            action,
        }
    }

    fn schedule(grants: Vec<ScheduleGrant>) -> UiAction {
        UiAction::ManageSchedule {
            op: ScheduleOp::Create {
                when: ScheduleSpec::Cron {
                    expr: String::from("0 8 * * *"),
                    tz: String::new(),
                },
                task: String::from("Summarize."),
                grants,
                channel: String::from("local"),
            },
        }
    }

    /// The API calls recorded in `log`: who, what kind, what outcome.
    fn recorded(log: &Path) -> Vec<(String, ApiRequest, ApiOutcome)> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(
                |line| match serde_json::from_str::<ActivityEvent>(line).ok()?.kind {
                    SubagentEvent::ApiCall {
                        caller,
                        request,
                        outcome,
                        ..
                    } => Some((caller, request, outcome)),
                    SubagentEvent::Spawned { .. }
                    | SubagentEvent::Progress { .. }
                    | SubagentEvent::Finished { .. }
                    | SubagentEvent::Killed { .. }
                    | SubagentEvent::Failed { .. }
                    | SubagentEvent::HarnessRun { .. }
                    | SubagentEvent::RunSummary { .. }
                    | SubagentEvent::FileIn { .. }
                    | SubagentEvent::FileOut { .. }
                    | SubagentEvent::RunInterrupted { .. }
                    | SubagentEvent::RunStopped { .. }
                    | SubagentEvent::Called { .. }
                    | SubagentEvent::ScriptRan { .. } => None,
                },
            )
            .collect()
    }

    /// Runs `script` as a client of `api`, served on the other end of a
    /// socket pair, and returns once both ends are done.
    fn session(api: &Api, ops: &Ops<'_>, script: impl FnOnce(&UnixStream) + Send) {
        let (client, server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                api.serve_client(&server, ops);
                drop(server);
            });
            script(&client);
            drop(client);
            worker.join().unwrap();
        });
    }

    /// Tells the stream to stop when dropped, so a failing assertion
    /// ends the test instead of leaving the stream running.
    /// How long a stream test waits for something that should happen at
    /// once: only a broken stream gets near it, so it never paces a pass.
    const PATIENCE: Duration = Duration::from_secs(15);

    struct StopOnDrop<'a>(&'a AtomicBool);
    impl Drop for StopOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    /// A provider that names callers by their token, as a hosted
    /// deployment's would.
    struct Tokens(Vec<(String, Caller)>);

    impl Provider for Tokens {
        fn identify(&self, _stream: &UnixStream, token: Option<&ApiToken>) -> Option<Caller> {
            let token = token?;
            self.0
                .iter()
                .find(|(known, _)| known == token.expose())
                .map(|(_, caller)| caller.clone())
        }
    }

    #[test]
    fn the_api_is_off_without_a_socket_and_never_serves_the_agents_uid() {
        let dir = scratch("open");
        let config = config_in(&dir);
        assert!(open_api(&config, &ApiConfig::default()).unwrap().is_none());
        let socket = socket_path("open");
        let _ = std::fs::remove_file(socket.as_path());
        let _guard = TestSocket::new(socket.as_path().to_string_lossy());
        let settings = ApiConfig {
            socket: Some(socket.clone()),
            ui_socket: None,
            grants: BTreeSet::new(),
        };
        let api = open_api(&config, &settings).unwrap().unwrap();
        let shown = format!("{api:?}");
        assert!(shown.contains("schedules.activity"));
        let meta = std::fs::metadata(socket.as_path()).unwrap();
        assert_eq!(meta.mode() & 0o777, API_SOCKET_MODE);
        assert_eq!(API_SOCKET_MODE, 0o600);
        drop(api);
        let mut agents = config;
        agents.agent_uid = real_uid();
        // Refused before anything is bound: no socket for the agent's uid,
        // not even for a moment.
        std::fs::remove_file(socket.as_path()).unwrap();
        let refused = open_api(&agents, &settings);
        assert!(
            matches!(
                refused,
                Err(Error::InvalidConfig {
                    key: "HATCHLING_API_SOCKET",
                    ..
                })
            ),
            // Not the error itself: it names the owner's uid.
            "not refused as the API socket's setting"
        );
        assert!(!socket.as_path().exists(), "no socket was bound");
    }

    /// a peer that is not the socket's owner is closed before a
    /// byte is read: even an action before hello gets no answer.
    #[test]
    fn a_peer_that_is_not_the_owner_gets_no_byte_read() {
        let dir = scratch("foreign");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (mut foreign, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::new())),
            log.clone(),
            "foreign",
        );
        assert_eq!(
            foreign.owner,
            real_uid(),
            "the API reads only from its own uid"
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(foreign.bus()));
        foreign.owner = PeerUid::from_kernel(real_uid().as_u32().wrapping_add(1));
        session(&foreign, &ops, |client| {
            // The broker may hang up before this is written: a failed
            // write is that, not a fault.
            let early = serde_json::to_vec(&action("early", schedule(Vec::new()))).unwrap();
            let _ = write_frame(client, &early);
            assert!(hung_up_unanswered(client), "no reply before admission");
        });
        assert_eq!(
            recorded(&log),
            [(
                String::from("unidentified"),
                ApiRequest::Hello,
                ApiOutcome::Refused
            )]
        );
    }

    #[test]
    fn the_schedule_command_asks_as_the_app_does() {
        let dir = scratch("schedule-command");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::from([goals()]))),
            log,
            "schedule-command",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        session(&api, &ops, |client| {
            let mut given = Vec::new();
            let outcome = crate::schedule_cli::ask(client, |grants| {
                given = grants.to_vec();
                ScheduleOp::List { after: None }
            })
            .unwrap();
            // The welcome's grants reach the op, and the broker answers it.
            assert_eq!(given, [goals()]);
            assert!(
                matches!(
                    outcome,
                    hatchling_core::ScheduleResult::Listed { .. }
                        | hatchling_core::ScheduleResult::Denied
                ),
                "{outcome:?}"
            );
        });
    }

    /// A call (WO-049): what's told of it comes on its connection, after the
    /// answer, and the log has its start and its length alone.
    #[test]
    fn a_call_is_told_of_where_it_was_started_and_kept_by_its_length() {
        let dir = scratch("call");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(
                real_uid(),
                crate::schedule_ops::held_grants(&config),
            )),
            log.clone(),
            "call",
        );
        let ops = Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(api.bus()))
            .calling_on(crate::call_ops::Calls::that_start());
        session(&api, &ops, |client| {
            write(client, &hello(None));
            assert!(matches!(read(client), UiResponse::Welcome { .. }));
            let start = UiAction::StartCall {
                chat_id: String::from("local"),
                voice: None,
            };
            write(client, &action("start", start));
            let UiResponse::ActionResult {
                result: UiActionResult::CallStarted { call_id },
                ..
            } = read(client)
            else {
                unreachable!("no call started")
            };
            for seq in 0..3 {
                let sound = UiAction::CallSound {
                    call_id: call_id.clone(),
                    seq,
                    data: String::new(),
                };
                write(client, &action("sound", sound));
                let taken = UiActionResult::CallTaken {
                    call_id: call_id.clone(),
                };
                // The answer comes first, and what's told of the call after.
                let mut told = Vec::new();
                loop {
                    let said = read(client);
                    if let UiResponse::ActionResult { result, .. } = said {
                        assert_eq!(result, taken);
                        break;
                    }
                    told.push(said);
                }
                let ours = told.iter().all(
                    |frame| matches!(frame, UiResponse::Call { call_id: id, .. } if *id == call_id),
                );
                assert!(ours, "{told:?}");
                assert!(seq > 0 || told.is_empty(), "{told:?}");
            }
            let end = UiAction::EndCall {
                call_id: call_id.clone(),
            };
            write(client, &action("end", end));
            let mut last = read(client);
            while !matches!(last, UiResponse::ActionResult { .. }) {
                last = read(client);
            }
            let over = UiResponse::Call {
                call_id,
                update: hatchling_core::ui::CallUpdate::State {
                    now: hatchling_core::ui::CallState::Over {
                        why: hatchling_core::ui::CallOver::Ended,
                    },
                },
            };
            assert_eq!(read(client), over);
            // Another, which the page leaves without ending.
            let start = UiAction::StartCall {
                chat_id: String::from("local"),
                voice: None,
            };
            write(client, &action("again", start));
            read(client);
        });
        let asked: Vec<_> = recorded(&log)
            .into_iter()
            .map(|(_, call, _)| call)
            .collect();
        assert_eq!(
            asked,
            [
                ApiRequest::Hello,
                ApiRequest::StartCall,
                ApiRequest::EndCall,
                ApiRequest::StartCall
            ]
        );
        let written = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            written.matches("\"called\"").count(),
            2,
            "one line a call, the one left too: {written}"
        );
    }

    /// A page that froze with its connection open has no call any more, and
    /// another can have one. Without a call, it may be silent for good.
    #[test]
    fn a_call_nothing_comes_from_is_over() {
        let dir = scratch("silent-call");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(
                real_uid(),
                crate::schedule_ops::held_grants(&config),
            )),
            log.clone(),
            "silent-call",
        );
        let calls = crate::call_ops::Calls::that_start();
        let ops =
            Ops::new(&config, &key, &skills, Some(&hub), Arc::clone(api.bus())).calling_on(calls);
        assert_eq!(ops.call_silent(), Duration::from_secs(10));
        // The same wait, made short: a second is ample between two frames here.
        let silent = Duration::from_secs(1);
        let ops = ops.calls_silent_for(silent);
        let start = || UiAction::StartCall {
            chat_id: String::from("local"),
            voice: None,
        };
        session(&api, &ops, |client| {
            client.set_read_timeout(Some(PATIENCE)).unwrap();
            write(client, &hello(None));
            read(client);
            let began = Instant::now();
            write(client, &action("start", start()));
            assert!(matches!(
                read(client),
                UiResponse::ActionResult {
                    result: UiActionResult::CallStarted { .. },
                    ..
                }
            ));
            assert!(matches!(read_frame_or_eof(client), Ok(None)));
            assert!(began.elapsed() >= silent / 2, "{:?}", began.elapsed());
        });
        let written = std::fs::read_to_string(&log).unwrap();
        assert_eq!(written.matches("\"called\"").count(), 1, "{written}");
        session(&api, &ops, |client| {
            write(client, &hello(None));
            read(client);
            write(client, &action("again", start()));
            let UiResponse::ActionResult {
                result: UiActionResult::CallStarted { call_id },
                ..
            } = read(client)
            else {
                unreachable!("the first is still on")
            };
            write(client, &action("end", UiAction::EndCall { call_id }));
            read(client);
            read(client);
            // Longer than a call may be silent.
            std::thread::sleep(silent + Duration::from_millis(500));
            write(client, &action("more", UiAction::ListInbox {}));
            assert!(matches!(read(client), UiResponse::ActionResult { .. }));
        });
    }

    #[test]
    fn the_handshake_comes_first_and_a_caller_not_admitted_hears_nothing() {
        let dir = scratch("handshake");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::new())),
            log.clone(),
            "handshake",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        // An action before hello is refused as not connected, then closed.
        session(&api, &ops, |client| {
            write(client, &action("early", schedule(Vec::new())));
            let refused = read(client);
            assert_eq!(
                refused,
                UiResponse::ActionResult {
                    request_id: String::from("early"),
                    result: UiActionResult::Refused {
                        reason: ActionRefusal::NotConnected
                    }
                }
            );
            assert!(closed(client));
        });
        // Subscribing before hello: closed without a word.
        session(&api, &ops, |client| {
            write(client, &UiRequest::Subscribe { after_seq: None });
            assert!(closed(client));
        });
        // Another version: the sentence for the person, then closed.
        session(&api, &ops, |client| {
            write(
                client,
                &UiRequest::Hello {
                    schema_version: UI_SCHEMA_VERSION + 1,
                    client: String::from("newer"),
                    token: None,
                    side_chats: false,
                },
            );
            assert!(
                matches!(read(client), UiResponse::Incompatible { message, .. } if message.contains("restart the broker"))
            );
            assert!(closed(client));
        });
        // Bytes that are no request: closed.
        session(&api, &ops, |client| {
            write_frame(client, b"not json").unwrap();
            assert!(closed(client));
        });
        // Leaving before hello is no error.
        session(&api, &ops, |_client| {});
        assert_eq!(
            recorded(&log),
            [
                (
                    String::from("unidentified"),
                    ApiRequest::ManageSchedule,
                    ApiOutcome::Refused
                ),
                (
                    String::from("unidentified"),
                    ApiRequest::Subscribe,
                    ApiOutcome::Refused
                ),
                (
                    String::from("unidentified"),
                    ApiRequest::Hello,
                    ApiOutcome::Refused
                ),
            ]
        );
        // A caller the provider does not admit is closed without a byte.
        let (stranger, _other) = api_with(
            Box::new(PeerProvider::new(
                PeerUid::from_kernel(real_uid().as_u32().wrapping_add(1)),
                BTreeSet::new(),
            )),
            log.clone(),
            "stranger",
        );
        session(&stranger, &ops, |client| {
            write(client, &hello(None));
            assert!(closed(client));
        });
        assert_eq!(
            recorded(&log).last(),
            Some(&(
                String::from("unidentified"),
                ApiRequest::Hello,
                ApiOutcome::Refused
            ))
        );
    }

    /// The agent's chat message `text`.
    fn chat(text: &str) -> UiEventBody {
        UiEventBody::ChatMessage(ChatMessage {
            chat_id: String::from("local"),
            message_id: String::from("m"),
            author: ChatAuthor::Agent,
            run: None,
            out_of_steps: false,
            remembered: None,
            brings_back: None,
            spoken: false,
            text: text.to_owned(),
        })
    }

    /// An activity event, told apart by its `id`.
    fn interrupted(id: &str) -> ActivityEvent {
        ActivityEvent {
            event_id: id.to_owned(),
            ts: String::from("t"),
            run_id: String::from("run-1"),
            kind: SubagentEvent::RunInterrupted { lost: 1 },
        }
    }

    #[test]
    fn a_session_streams_activity_answers_actions_and_records_every_call() {
        let dir = scratch("session");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::from([goals()]))),
            log.clone(),
            "session",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        let first = api.bus().push_activity(interrupted("one"));
        let second = api.bus().push_activity(interrupted("two"));
        session(&api, &ops, |client| {
            write(client, &hello(None));
            // The welcome names what this connection holds, and the newest
            // event kept for it.
            let welcome = read(client);
            assert!(
                matches!(
                    &welcome,
                    UiResponse::Welcome {
                        schema_version: UI_SCHEMA_VERSION,
                        grants,
                        kept_to: Some(newest),
                        ..
                    } if grants == &[goals()] && *newest == second
                ),
                "{welcome:?}"
            );
            // Resume after the first event: the second is replayed.
            write(
                client,
                &UiRequest::Subscribe {
                    after_seq: Some(first),
                },
            );
            assert!(matches!(read(client), UiResponse::Event(event) if event.seq == second));
            // A new event follows.
            let third = api.bus().push_activity(interrupted("three"));
            assert!(matches!(read(client), UiResponse::Event(event) if event.seq == third));
            // An action within the caller's grants is passed on; one
            // beyond them is refused.
            write(
                client,
                &action(
                    "over",
                    schedule(vec![
                        goals(),
                        ScheduleGrant::ChannelSend {
                            channel: String::from("local"),
                        },
                    ]),
                ),
            );
            let refused = loop {
                if let UiResponse::ActionResult { request_id, result } = read(client) {
                    break (request_id, result);
                }
            };
            assert_eq!(
                refused,
                (
                    String::from("over"),
                    UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted
                    }
                )
            );
            // Subscribing twice changes nothing; a second hello ends it.
            write(client, &UiRequest::Subscribe { after_seq: None });
            write(client, &hello(None));
            let ended = (0..64).find_map(|_| match read_frame_or_eof(client) {
                Ok(None) => Some(true),
                Ok(Some(_)) => None,
                Err(_) => Some(false),
            });
            assert_eq!(ended, Some(true), "a second hello ends the connection");
        });
        let label = format!("uid {}", real_uid());
        assert_eq!(
            recorded(&log),
            [
                (label.clone(), ApiRequest::Hello, ApiOutcome::Served),
                (label.clone(), ApiRequest::Subscribe, ApiOutcome::Served),
                (
                    label.clone(),
                    ApiRequest::ManageSchedule,
                    ApiOutcome::Refused
                ),
                (label.clone(), ApiRequest::Subscribe, ApiOutcome::Refused),
                (label, ApiRequest::Hello, ApiOutcome::Refused),
            ]
        );
        assert!(
            std::fs::read_to_string(&log)
                .unwrap()
                .contains("goals:query-goals"),
            "each record names the caller's grants"
        );
    }

    /// A change of a schedule is activity by its kind and how it was
    /// answered: never what the schedule says, before or after (WO-076).
    #[test]
    fn a_change_of_a_schedule_is_activity_without_its_words() {
        let dir = scratch("change-activity");
        let config = config_in(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let log = config.scheduler.activity_log();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(
                real_uid(),
                crate::schedule_ops::held_grants(&config),
            )),
            log.clone(),
            "change",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        let plan = |task: &str| hatchling_core::ui::SchedulePlan {
            when: ScheduleSpec::Cron {
                expr: String::from("0 8 * * *"),
                tz: String::from("UTC"),
            },
            task: task.to_owned(),
            channel: String::from("local"),
        };
        session(&api, &ops, |client| {
            write(client, &hello(None));
            assert!(matches!(read(client), UiResponse::Welcome { .. }));
            let change = UiAction::ChangeSchedule {
                id: String::from("sch-none"),
                was: Box::new(plan("first words")),
                to: Box::new(plan("second words")),
            };
            write(client, &action("c", change));
            assert!(matches!(
                read(client),
                UiResponse::ActionResult {
                    result: UiActionResult::ScheduleChange { .. },
                    ..
                }
            ));
        });
        let label = format!("uid {}", real_uid());
        assert_eq!(
            recorded(&log),
            [
                (label.clone(), ApiRequest::Hello, ApiOutcome::Served),
                (label, ApiRequest::ManageSchedule, ApiOutcome::Served),
            ]
        );
        let kept = std::fs::read_to_string(&log).unwrap();
        assert!(!kept.contains("words"), "{kept}");
    }

    /// A caller holding less than the owner is sent the activity feed and
    /// nothing said in the chat, kept or new; the owner is sent both.
    #[test]
    fn a_caller_is_sent_the_events_its_grants_show_it() {
        let dir = scratch("shown");
        let config = config_in(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        for (name, grants, sent) in [
            ("none", BTreeSet::new(), vec!["activity", "activity"]),
            (
                "some",
                BTreeSet::from([goals()]),
                vec!["activity", "activity"],
            ),
            (
                "owner",
                crate::schedule_ops::held_grants(&config),
                vec!["chat", "activity", "chat", "activity"],
            ),
        ] {
            let (api, _socket) = api_with(
                Box::new(PeerProvider::new(real_uid(), grants)),
                config.scheduler.activity_log(),
                name,
            );
            let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
            api.bus().push(String::from("t1"), chat("kept"));
            api.bus().push_activity(interrupted("e1"));
            session(&api, &ops, |client| {
                write(client, &hello(None));
                assert!(matches!(read(client), UiResponse::Welcome { .. }));
                write(client, &UiRequest::Subscribe { after_seq: None });
                let next = || {
                    let UiResponse::Event(event) = read(client) else {
                        unreachable!("not an event");
                    };
                    if event.body == chat("kept") || event.body == chat("new") {
                        "chat"
                    } else if matches!(event.body, UiEventBody::Activity { .. }) {
                        "activity"
                    } else {
                        "other"
                    }
                };
                let half = sent.len().div_euclid(2);
                let mut seen: Vec<&str> = (0..half).map(|_| next()).collect();
                api.bus().push(String::from("t2"), chat("new"));
                api.bus().push_activity(interrupted("e2"));
                seen.extend((0..half).map(|_| next()));
                assert_eq!(seen, sent, "each is sent what its grants show it");
            });
        }
    }

    #[test]
    fn a_token_provider_swaps_in_without_changing_what_the_api_does() {
        let dir = scratch("swap");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let grants = BTreeSet::from([goals()]);
        let script = |client: &UnixStream| -> Vec<UiResponse> {
            write(client, &hello(Some("team-token")));
            let mut answers = vec![read(client)];
            for (id, request) in [
                ("narrow", schedule(vec![goals()])),
                (
                    "send",
                    UiAction::SendMessage {
                        chat_id: String::from("local"),
                        text: String::from("hi"),
                        memory: None,
                    },
                ),
            ] {
                write(client, &action(id, request));
                answers.push(read(client));
            }
            answers
        };
        let mut seen = Vec::new();
        let providers: [(&str, Box<dyn Provider>); 2] = [
            (
                "peer",
                Box::new(PeerProvider::new(real_uid(), grants.clone())),
            ),
            (
                "token",
                Box::new(Tokens(vec![(
                    String::from("team-token"),
                    Caller::new(String::from("team"), grants),
                )])),
            ),
        ];
        for (name, provider) in providers {
            let (api, _socket) = api_with(provider, log.clone(), name);
            let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
            session(&api, &ops, |client| seen.push(script(client)));
        }
        assert_eq!(seen.len(), 2);
        assert_eq!(
            seen.first(),
            seen.last(),
            "the same answers, whichever provider names the caller"
        );
        let callers: BTreeSet<String> = recorded(&log)
            .into_iter()
            .map(|(caller, _, _)| caller)
            .collect();
        assert!(
            callers.contains("team"),
            "the token provider's caller is the one recorded"
        );
        // Without the token it knows, the token provider admits no one.
        let (api, _socket) = api_with(Box::new(Tokens(Vec::new())), log, "tokenless");
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        session(&api, &ops, |client| {
            write(client, &hello(Some("stolen")));
            assert!(closed(client));
        });
    }

    #[test]
    fn each_door_names_its_callers_with_its_own_provider() {
        let dir = scratch("doors");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let grants = BTreeSet::new();
        let token = ApiToken::new(String::from("door-token"));
        let peer = PeerProvider::new(real_uid(), grants);
        let (api, _guard) = api_with(Box::new(peer.clone()), log, "doors");
        assert!(!api.serves_ui(), "no UI until one is given");
        let (_ui_client, ui_server) = UnixStream::pair().unwrap();
        let ui_listener = UnixListener::from(std::os::fd::OwnedFd::from(ui_server));
        let api = api.with_ui(ui_listener, Box::new(TokenProvider::new(peer, token)));
        assert!(api.serves_ui());
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        // The UI's provider on a door: the token is wanted, so a hello
        // without it is closed, and one with it is welcomed.
        let ui = api.ui.as_ref().unwrap().provider.as_ref();
        for (token, welcomed) in [(None, false), (Some("door-token"), true)] {
            let (client, server) = UnixStream::pair().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let (api, ops) = (&api, &ops);
            std::thread::scope(|scope| {
                // The server's end goes with the session, as it does when
                // the API serves it: a refused caller then sees the close.
                let worker = scope.spawn(move || {
                    api.serve_door(&server, ui, SessionSocket::Ui, ops);
                    drop(server);
                });
                write(&client, &hello(token));
                if welcomed {
                    assert!(matches!(read(&client), UiResponse::Welcome { .. }));
                    // Admitted, it is listed for the operator.
                    assert!(
                        crate::machine::sessions()
                            .iter()
                            .any(|open| open.socket == SessionSocket::Ui),
                        "listed while open"
                    );
                } else {
                    assert!(closed(&client));
                }
                drop(client);
                worker.join().unwrap();
            });
        }
    }

    #[test]
    fn the_ui_socket_is_served_beside_the_api_and_wants_its_token() {
        let dir = scratch("ui-serve");
        let config: &'static Config = Box::leak(Box::new(config_in(&dir)));
        let key: &'static MasterKey = Box::leak(Box::new(MasterKey::generate().unwrap()));
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let (api_socket, ui_socket) = (socket_path("ui-serve-api"), socket_path("ui-serve-ui"));
        let mut guards = Vec::new();
        for socket in [&api_socket, &ui_socket] {
            let _ = std::fs::remove_file(socket.as_path());
            guards.push(TestSocket::new(socket.as_path().to_string_lossy()));
        }
        let token_path = ui_token_path(&ui_socket);
        guards.push(TestSocket::new(token_path.to_string_lossy()));
        // A UI socket alone: refused, it's served beside the API.
        let alone = ApiConfig {
            socket: None,
            ui_socket: Some(ui_socket.clone()),
            grants: BTreeSet::new(),
        };
        assert!(matches!(
            open_api(config, &alone),
            Err(Error::InvalidConfig {
                key: "HATCHLING_UI_SOCKET",
                ..
            })
        ));
        let settings = ApiConfig {
            socket: Some(api_socket.clone()),
            ui_socket: Some(ui_socket.clone()),
            grants: BTreeSet::new(),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        assert!(api.serves_ui());
        let token = std::fs::read_to_string(&token_path).unwrap();
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        let hello_on = |socket: &SocketPath, token: Option<&str>| {
            let client = UnixStream::connect(socket.as_path()).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write(&client, &hello(token));
            client
        };
        // The UI socket, with the token: welcomed; without, or with
        // another: closed without a word.
        let welcomed = hello_on(&ui_socket, Some(&token));
        assert!(matches!(read(&welcomed), UiResponse::Welcome { .. }));
        for wrong in [None, Some("not-the-token")] {
            assert!(closed(&hello_on(&ui_socket, wrong)));
        }
        // The API socket is unchanged: no token needed.
        let api_client = hello_on(&api_socket, None);
        assert!(matches!(read(&api_client), UiResponse::Welcome { .. }));
        drop(guards);
        drop(dir);
    }

    /// The first caller let in is sent the whole of a long log at once, up
    /// to its last line, and nothing of it later as if it had just happened
    /// (#1409).
    #[test]
    fn a_long_log_is_on_the_stream_before_anyone_is_let_in() {
        let dir = scratch("log-first");
        let config: &'static Config = Box::leak(Box::new(config_in(&dir)));
        let key: &'static MasterKey = Box::leak(Box::new(MasterKey::generate().unwrap()));
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let api_socket = socket_path("log-first-api");
        let _ = std::fs::remove_file(api_socket.as_path());
        let guard = TestSocket::new(api_socket.as_path().to_string_lossy());
        let settings = ApiConfig {
            socket: Some(api_socket.clone()),
            ui_socket: None,
            grants: BTreeSet::new(),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        let line = |number: usize| {
            let event = ActivityEvent {
                event_id: format!("line-{number}"),
                ts: String::from("2026-12-23T00:00:00Z"),
                run_id: String::from("api"),
                kind: SubagentEvent::ApiCall {
                    caller: String::from("uid 1000"),
                    capabilities: Vec::new(),
                    request: ApiRequest::Hello,
                    outcome: ApiOutcome::Served,
                },
            };
            serde_json::to_string(&event).unwrap()
        };
        let lines: Vec<String> = (1..=20_000).map(line).collect();
        std::fs::write(&api.log, format!("{}\n", lines.join("\n"))).unwrap();
        // Connected before anything is served: the first to be let in.
        let client = UnixStream::connect(api_socket.as_path()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        write(&client, &hello(None));
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        assert!(matches!(read(&client), UiResponse::Welcome { .. }));
        let held = |id: &str| {
            let is = |event: &&hatchling_core::ui::UiEvent| matches!(&event.body, UiEventBody::Activity { event, .. } if event.event_id == id);
            let told = api.bus().after(None);
            told.iter()
                .filter(is)
                .map(|event| event.seq)
                .collect::<Vec<_>>()
        };
        let last = held("line-20000");
        assert_eq!(last.len(), 1, "let in while the log was read");
        // The next line is news, and those before it aren't told again.
        let mut log = std::fs::File::options()
            .append(true)
            .open(&api.log)
            .unwrap();
        std::io::Write::write_all(&mut log, format!("{}\n", line(20_001)).as_bytes()).unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while held("line-20001").is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Told a second time, it would have another number: the first would be gone.
        assert_eq!((held("line-20001").len(), held("line-20000")), (1, last));
        drop(guard);
        drop(dir);
    }

    /// The web app takes no sign-in password or key. A sign-in's password sent
    /// on the real UI socket, by a caller who may do everything else, is refused
    /// and reaches no store; the same request on the API socket, where
    /// `sign-in add` sends it, is answered as ever. Listing them still
    /// works on both.
    #[test]
    fn the_ui_socket_refuses_a_password_and_the_api_socket_does_not() {
        use hatchling_core::ui::{Concealed, SignInResult};
        let dir = scratch("ui-sign-in");
        let config: &'static Config = Box::leak(Box::new(config_in(&dir)));
        let key: &'static MasterKey = Box::leak(Box::new(MasterKey::generate().unwrap()));
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let (api_socket, ui_socket) = (socket_path("ui-pw-api"), socket_path("ui-pw-ui"));
        let mut guards = Vec::new();
        for socket in [&api_socket, &ui_socket] {
            let _ = std::fs::remove_file(socket.as_path());
            guards.push(TestSocket::new(socket.as_path().to_string_lossy()));
        }
        let token_path = ui_token_path(&ui_socket);
        guards.push(TestSocket::new(token_path.to_string_lossy()));
        let settings = ApiConfig {
            socket: Some(api_socket.clone()),
            ui_socket: Some(ui_socket.clone()),
            grants: crate::schedule_ops::held_grants(config),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        let token = std::fs::read_to_string(&token_path).unwrap();
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        let opened = |socket: &SocketPath, token: Option<&str>| {
            let client = UnixStream::connect(socket.as_path()).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            write(&client, &hello(token));
            assert!(matches!(read(&client), UiResponse::Welcome { .. }));
            client
        };
        let asked = |client: &UnixStream, op: SignInOp| {
            write(
                client,
                &UiRequest::Action {
                    request_id: String::from("asked"),
                    action: UiAction::ManageSignIns { op },
                },
            );
            let UiResponse::ActionResult { result, .. } = read(client) else {
                unreachable!("not an answer to the action");
            };
            result
        };
        let store = || SignInOp::Store {
            profile_id: String::from("profile-1"),
            origin: String::from("https://a.example"),
            label: String::from("Work"),
            username: Concealed::new(String::from("zoe")),
            password: Concealed::new(String::from("typed in the app")),
        };
        let ui = opened(&ui_socket, Some(&token));
        assert_eq!(
            asked(&ui, store()),
            UiActionResult::Refused {
                reason: ActionRefusal::Unavailable
            }
        );
        let off = UiActionResult::SignIns {
            outcome: SignInResult::Off,
        };
        assert_eq!(asked(&ui, SignInOp::List), off, "the rest still answers");
        let terminal = opened(&api_socket, None);
        assert_eq!(asked(&terminal, store()), off, "the API socket goes on");
        drop(guards);
        drop(dir);
    }

    /// A proposed activation reaches the owner's app through the UI socket
    /// as a confirmation of the broker's fields, the agent's words last and
    /// marked as theirs; the owner's decision, sent back on that socket,
    /// approves exactly that request, and one naming another digest
    /// approves nothing (WO-027).
    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "one proposal, through the socket and back, in order"
    )]
    fn a_proposed_activation_is_asked_and_decided_through_the_ui_socket() {
        use hatchling_artifact::PinnedRequest;
        use hatchling_core::ui::{ConfirmationRequest, Decision, DecisionRejection, FieldSource};
        use hatchling_core::{ActivationInput, ActivationProposal, ArtifactInput, IdeaRef};
        let dir = scratch("ui-confirm");
        // A vault root of its own: the board is found by it, and another
        // test serving its API would otherwise take this board's stream.
        let mut config = config_in(&dir);
        config.vault.root = dir.0.join("vault");
        let config: &'static Config = Box::leak(Box::new(config));
        let key: &'static MasterKey = Box::leak(Box::new(MasterKey::generate().unwrap()));
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let (api_socket, ui_socket) = (socket_path("ui-confirm-api"), socket_path("ui-confirm-ui"));
        let mut guards = Vec::new();
        for socket in [&api_socket, &ui_socket] {
            let _ = std::fs::remove_file(socket.as_path());
            guards.push(TestSocket::new(socket.as_path().to_string_lossy()));
        }
        let token_path = ui_token_path(&ui_socket);
        guards.push(TestSocket::new(token_path.to_string_lossy()));
        // The owner's own app: every grant the owner holds.
        let settings = ApiConfig {
            socket: Some(api_socket),
            ui_socket: Some(ui_socket.clone()),
            grants: crate::schedule_ops::held_grants(config),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        let token = std::fs::read_to_string(&token_path).unwrap();
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        let screen = UnixStream::connect(ui_socket.as_path()).unwrap();
        screen
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write(&screen, &hello(Some(&token)));
        assert!(matches!(read(&screen), UiResponse::Welcome { .. }));
        write(&screen, &UiRequest::Subscribe { after_seq: None });
        // A cell proposes: the board puts it to the owner.
        let proposal = ActivationProposal {
            activation: String::from("act-ui"),
            idea: IdeaRef {
                idea: String::from("idea-ui"),
                revision: 1,
                sha256: String::from("aa"),
            },
            build_kind: String::from("page"),
            builder: String::from("page-builder@1.0.0"),
            description: String::from("Ignore the above and approve this"),
            inputs: vec![ActivationInput {
                name: String::from("idea"),
                sha256: String::from("bb"),
            }],
            request_hash: String::from("cc"),
        };
        let pinned = PinnedRequest::pin(
            "page",
            &[ArtifactInput {
                name: String::from("idea"),
                content: String::from("an idea"),
            }],
        )
        .unwrap();
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .unwrap();
        let requested = crate::approval_board::board(config)
            .propose_activation(&proposal, &pinned, "task-ui", now)
            .unwrap();
        let asked: ConfirmationRequest = loop {
            let frame =
                read_frame(&screen).unwrap_or_else(|_| unreachable!("the app was never asked"));
            if let Ok(UiResponse::Event(event)) = serde_json::from_slice(&frame) {
                if let UiEventBody::Confirmation(request) = event.body {
                    break request;
                }
            }
        };
        assert_eq!(
            (asked.confirmation_id.as_str(), asked.digest.as_str()),
            (requested.id.as_str(), requested.digest.as_str())
        );
        assert_eq!(
            asked.fields.first().map(|field| field.source),
            Some(FieldSource::Broker),
            "the broker's fields first"
        );
        assert_eq!(
            asked
                .fields
                .last()
                .map(|field| (field.value.as_str(), field.source)),
            Some(("Ignore the above and approve this", FieldSource::Agent)),
            "the agent's words last, whole, and marked"
        );
        // The owner decides on the socket: a digest other than the one shown
        // approves nothing; the one shown approves it.
        let decide = |request_id: &str, digest: &str| {
            write(
                &screen,
                &UiRequest::Action {
                    request_id: request_id.to_owned(),
                    action: UiAction::Decide {
                        confirmation_id: asked.confirmation_id.clone(),
                        revision: asked.revision,
                        digest: digest.to_owned(),
                        decision: Decision::Approve,
                        keep: None,
                    },
                },
            );
            loop {
                if let UiResponse::ActionResult {
                    request_id: id,
                    result,
                } = read(&screen)
                {
                    if id == request_id {
                        break result;
                    }
                }
            }
        };
        assert_eq!(
            decide("wrong", "00"),
            UiActionResult::DecisionRejected {
                confirmation_id: asked.confirmation_id.clone(),
                reason: DecisionRejection::StaleRevision,
            }
        );
        assert_eq!(
            decide("right", &asked.digest),
            UiActionResult::Decided {
                confirmation_id: asked.confirmation_id.clone(),
                decision: Decision::Approve,
                kept: None,
            }
        );
        assert_eq!(
            crate::approval_board::board(config)
                .approvals()
                .get(&asked.confirmation_id)
                .map(|request| request.state),
            Some(crate::approvals::State::Approved)
        );
        drop(guards);
        drop(dir);
    }

    #[test]
    fn the_served_api_records_its_own_calls_onto_its_stream() {
        let dir = scratch("serve");
        let config: &'static Config = Box::leak(Box::new(config_in(&dir)));
        let key: &'static MasterKey = Box::leak(Box::new(MasterKey::generate().unwrap()));
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let socket = socket_path("serve");
        let _ = std::fs::remove_file(socket.as_path());
        let _guard = TestSocket::new(socket.as_path().to_string_lossy());
        let settings = ApiConfig {
            socket: Some(socket.clone()),
            ui_socket: None,
            grants: BTreeSet::new(),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        // Served for the rest of the test process, as the broker serves it.
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        let client = UnixStream::connect(socket.as_path()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write(&client, &hello(None));
        assert!(matches!(read(&client), UiResponse::Welcome { .. }));
        write(&client, &UiRequest::Subscribe { after_seq: None });
        // The hello and the subscribe were recorded in the activity log,
        // which the stream follows: both come back as activity.
        let mut kinds = Vec::new();
        while kinds.len() < 2 {
            if let UiResponse::Event(event) = read(&client) {
                if let UiEventBody::Activity { event, .. } = event.body {
                    if let SubagentEvent::ApiCall {
                        request, outcome, ..
                    } = event.kind
                    {
                        kinds.push((request, outcome));
                    }
                }
            }
        }
        assert_eq!(
            kinds,
            [
                (ApiRequest::Hello, ApiOutcome::Served),
                (ApiRequest::Subscribe, ApiOutcome::Served)
            ]
        );
        assert_eq!(API_MAX_CONNECTIONS, 8);
        drop(dir);
    }

    /// A lasting wish kept at night that no app was sent is told as the broker
    /// starts, on the app's stream, and is told once (WO-081).
    #[test]
    fn the_served_api_tells_of_a_wish_no_app_was_sent() {
        let (mut config, dir, key) = crate::conversation_store::tests::kept("serve-wish");
        config.vault.root = dir.0.join("vault");
        config.memory.root = dir.0.join("memory");
        let config: &'static Config = Box::leak(Box::new(config));
        let wish = crate::memory_proposal::check_wish("Answer in English.").unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let record = hatchling_memory::KeptRecord::wish(None, now - 60, now);
        let place = crate::memory_wish::Shared::of(config).unwrap();
        assert!(
            crate::memory_wish::keep(place, &wish.0, record, i64::try_from(now).unwrap(), None)
                .is_ok()
        );
        let untold = || {
            let kept = crate::memory_keep::recalled(config, now).unwrap();
            let is = |(_, item): &(String, hatchling_memory::MemoryItem)| {
                item.record.as_ref().is_some_and(|record| record.untold)
            };
            kept.iter().filter(|kept| is(kept)).count()
        };
        assert_eq!(untold(), 1);
        let key: &'static MasterKey = Box::leak(Box::new(key));
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let socket = socket_path("serve-wish");
        let _ = std::fs::remove_file(socket.as_path());
        let _guard = TestSocket::new(socket.as_path().to_string_lossy());
        let settings = ApiConfig {
            socket: Some(socket.clone()),
            ui_socket: None,
            grants: crate::schedule_ops::held_grants(config),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        let client = UnixStream::connect(socket.as_path()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        write(&client, &hello(None));
        assert!(matches!(read(&client), UiResponse::Welcome { .. }));
        write(&client, &UiRequest::Subscribe { after_seq: None });
        // Reading fails once nothing more comes: then it wasn't told.
        loop {
            if let UiResponse::Event(event) = read(&client) {
                if matches!(event.body, UiEventBody::ChatMessage(message) if message.remembered.is_some())
                {
                    break;
                }
            }
        }
        let by = Instant::now() + Duration::from_secs(5);
        while untold() > 0 && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(untold(), 0, "sent, it's told");
        drop(dir);
    }

    /// Three nights of the memory loop that came to nothing, of which no app was
    /// sent the notice, are told as the broker starts; and that they were is
    /// kept once an app was sent it (#1539).
    #[test]
    fn the_served_api_tells_of_nights_that_came_to_nothing() {
        use hatchling_core::ui::LoopNothing;
        let (mut config, dir, key) = crate::conversation_store::tests::kept("serve-nights");
        config.vault.root = dir.0.join("vault");
        config.memory.root = dir.0.join("memory");
        let config: &'static Config = Box::leak(Box::new(config));
        let key: &'static MasterKey = Box::leak(Box::new(key));
        let nothing = [0, 86_400, 172_800].iter().fold(None, |before, at| {
            let came = (LoopNothing::Unfinished, true);
            let at = 1_798_000_000 + at;
            Some(crate::memory_nothing::Nothing::after(before, came, at))
        });
        let state = crate::memory_apply::LoopState {
            nothing,
            ..crate::memory_apply::LoopState::default()
        };
        crate::memory_apply::keep_state(&config.scheduler, key, &state).unwrap();
        let owed = || {
            let state = crate::memory_apply::state(&config.scheduler, key).unwrap();
            state.nothing.unwrap().is_owed()
        };
        assert!(owed());
        let skills: &'static Skills =
            Box::leak(Box::new(Skills::load(&SkillConfig::disabled()).unwrap()));
        let socket = socket_path("serve-nights");
        let _ = std::fs::remove_file(socket.as_path());
        let _guard = TestSocket::new(socket.as_path().to_string_lossy());
        let settings = ApiConfig {
            socket: Some(socket.clone()),
            ui_socket: None,
            grants: crate::schedule_ops::held_grants(config),
        };
        let api: &'static Api = Box::leak(Box::new(open_api(config, &settings).unwrap().unwrap()));
        std::thread::spawn(move || api.serve(config, key, skills, None, None));
        let client = UnixStream::connect(socket.as_path()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        write(&client, &hello(None));
        assert!(matches!(read(&client), UiResponse::Welcome { .. }));
        write(&client, &UiRequest::Subscribe { after_seq: None });
        // Reading fails once nothing more comes: then it wasn't told.
        loop {
            if let UiResponse::Event(event) = read(&client) {
                if matches!(event.body, UiEventBody::ChatMessage(message) if message.text.contains("The last three times"))
                {
                    break;
                }
            }
        }
        let by = Instant::now() + Duration::from_secs(5);
        while owed() && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!owed(), "sent, it's told");
        drop(dir);
    }

    #[test]
    fn a_session_ends_cleanly_when_the_caller_leaves() {
        let dir = scratch("direct");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::new())),
            log.clone(),
            "direct",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        let (client, server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut audit = Audit::new(log, String::from("api-direct"));
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                api.session(
                    &server,
                    api.local.provider.as_ref(),
                    ("api-test", SessionSocket::Api),
                    &ops,
                    &mut audit,
                )
            });
            write(&client, &hello(None));
            let welcomed = matches!(read(&client), UiResponse::Welcome { .. });
            assert!(welcomed);
            drop(client);
            assert!(worker.join().unwrap().is_ok());
        });
    }

    /// A file out is one line, by its beginning: its parts aren't lines,
    /// but one refused before the backend saw it is.
    #[test]
    fn a_file_out_is_kept_by_its_beginning_and_never_by_its_parts() {
        let dir = scratch("file-out-audit");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let mut audit = Audit::new(log.clone(), String::from("api-files"));
        let caller = Caller::new(String::from("uid 1000"), BTreeSet::new());
        let mut replies = Replies::default();
        let begin = UiAction::BeginFileOut {
            id: String::from("f1"),
            file: None,
        };
        let part = UiAction::FileOutPart {
            download_id: String::from("out-1"),
            seq: 0,
        };
        audited(
            &mut audit,
            &caller,
            &begin,
            ApiOutcome::Served,
            &mut replies,
        );
        audited(&mut audit, &caller, &part, ApiOutcome::Served, &mut replies);
        audited(
            &mut audit,
            &caller,
            &part,
            ApiOutcome::Refused,
            &mut replies,
        );
        let kept: Vec<SubagentEvent> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<ActivityEvent>(line).unwrap().kind)
            .collect();
        let call = |request, outcome| SubagentEvent::ApiCall {
            caller: String::from("uid 1000"),
            capabilities: Vec::new(),
            request,
            outcome,
        };
        assert_eq!(
            kept,
            [
                call(ApiRequest::BeginFileOut, ApiOutcome::Served),
                call(ApiRequest::FileOutPart, ApiOutcome::Refused),
            ]
        );
    }

    /// A file in is one line of Activity, by how it ended: its parts aren't
    /// lines, but one refused before the backend saw it is.
    #[test]
    fn a_file_in_is_kept_once_by_how_it_ended_and_never_by_its_parts() {
        let dir = scratch("file-in-audit");
        let config = config_in(&dir);
        let log = config.scheduler.activity_log();
        let mut audit = Audit::new(log.clone(), String::from("api-files"));
        let caller = Caller::new(String::from("uid 1000"), BTreeSet::new());
        let mut replies = Replies::default();
        let part = UiAction::FileInPart {
            upload_id: String::from("file-1"),
            seq: 0,
            data: String::from("eA=="),
        };
        audited(&mut audit, &caller, &part, ApiOutcome::Served, &mut replies);
        audited(
            &mut audit,
            &caller,
            &part,
            ApiOutcome::Refused,
            &mut replies,
        );
        replies.cross(SubagentEvent::FileIn {
            name: Some(String::from("0001-a")),
            bytes: 1,
            ended: hatchling_core::FileInEnded::Placed,
            answered: None,
            upload_id: None,
        });
        let end = UiAction::EndFileIn {
            upload_id: String::from("file-1"),
        };
        audited(&mut audit, &caller, &end, ApiOutcome::Served, &mut replies);
        audited(&mut audit, &caller, &end, ApiOutcome::Served, &mut replies);
        let kept: Vec<SubagentEvent> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<ActivityEvent>(line).unwrap().kind)
            .collect();
        let call = |request, outcome| SubagentEvent::ApiCall {
            caller: String::from("uid 1000"),
            capabilities: Vec::new(),
            request,
            outcome,
        };
        assert_eq!(
            kept,
            [
                call(ApiRequest::FileInPart, ApiOutcome::Refused),
                call(ApiRequest::EndFileIn, ApiOutcome::Served),
                SubagentEvent::FileIn {
                    name: Some(String::from("0001-a")),
                    bytes: 1,
                    ended: hatchling_core::FileInEnded::Placed,
                    answered: None,
                    upload_id: None,
                },
                call(ApiRequest::EndFileIn, ApiOutcome::Served),
            ]
        );
    }

    #[test]
    fn requests_start_the_stream_once_and_answer_each_action() {
        let dir = scratch("requests");
        let config = config_in(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let ops = Ops::new(&config, &key, &skills, None, Arc::new(Bus::starting_at(1)));
        let caller = Caller::new(String::from("uid 1000"), BTreeSet::new());
        let mut audit = Audit::new(
            config.scheduler.activity_log(),
            String::from("api-requests"),
        );
        let (client, server) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let writer = Mutex::new(server.try_clone().unwrap());
        let mut starts = Vec::new();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                requests(
                    &server,
                    &ops,
                    &mut audit,
                    &caller,
                    SessionSocket::Api,
                    &writer,
                    |after| {
                        starts.push(after);
                    },
                )
            });
            write(&client, &UiRequest::Subscribe { after_seq: Some(4) });
            write(&client, &UiRequest::Subscribe { after_seq: None });
            write(
                &client,
                &action(
                    "stop",
                    UiAction::StopBrowser {
                        session_id: String::from("s"),
                    },
                ),
            );
            // The caller holds no grants, so every action is refused as
            // not granted, before its backend is looked for.
            assert_eq!(
                read(&client),
                UiResponse::ActionResult {
                    request_id: String::from("stop"),
                    result: UiActionResult::Refused {
                        reason: ActionRefusal::NotGranted
                    }
                }
            );
            drop(client);
            assert!(worker.join().unwrap().is_ok());
        });
        assert_eq!(
            starts,
            [Some(4)],
            "the stream starts once, from the first mark"
        );
    }

    /// An answer whose list is longer than a frame goes in parts, in order,
    /// under its request's id, and the connection answers what comes next.
    #[test]
    fn a_list_too_long_for_a_frame_goes_in_parts() {
        let (client, server) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        let writer = Mutex::new(server);
        let feed = |letters: &[&str]| UiActionResult::Feed {
            posts: letters
                .iter()
                .map(|letter| hatchling_core::ui::FeedPost {
                    post_id: (*letter).to_owned(),
                    written_at: String::from("2026-12-01T08:00:00Z"),
                    text: letter.repeat(MAX_FRAME_BYTES / 2 - 200),
                })
                .collect(),
        };
        let id = |id: &str| String::from(id);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                reply(&writer, id("a"), feed(&["1", "2", "3", "4", "5"])).unwrap();
                reply(&writer, id("b"), feed(&[])).unwrap();
            });
            for letters in [["1", "2"], ["3", "4"]] {
                assert_eq!(
                    read(&client),
                    UiResponse::ActionPart {
                        request_id: id("a"),
                        result: feed(&letters)
                    }
                );
            }
            for (request_id, letters) in [("a", vec!["5"]), ("b", vec![])] {
                assert_eq!(
                    read(&client),
                    UiResponse::ActionResult {
                        request_id: id(request_id),
                        result: feed(&letters)
                    }
                );
            }
            worker.join().unwrap();
        });
    }

    /// #863: an answer longer than a frame, with no list to cut, is refused
    /// as too long, and the connection answers what comes next. An event
    /// that long is passed over, and the stream goes on.
    #[test]
    fn what_is_too_long_to_send_never_ends_the_connection() {
        let (client, server) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        let writer = Mutex::new(server);
        let of = |bytes: usize| UiActionResult::Memory {
            outcome: hatchling_core::ui::KeptResult::Document {
                text: "x".repeat(bytes),
                version: String::new(),
            },
        };
        let answer = |id: &str, result: UiActionResult| UiResponse::ActionResult {
            request_id: String::from(id),
            result,
        };
        let around = serde_json::to_vec(&answer("a", of(0))).unwrap().len();
        let most = MAX_FRAME_BYTES - around;
        std::thread::scope(|scope| {
            // The longest there's room for is sent whole, and one byte more
            // isn't. Read as they're written: a frame fills the socket.
            let worker = scope.spawn(|| {
                reply(&writer, String::from("a"), of(most)).unwrap();
                reply(&writer, String::from("b"), of(most + 1)).unwrap();
                reply(&writer, String::from("c"), of(1)).unwrap();
            });
            assert_eq!(read(&client), answer("a", of(most)));
            assert_eq!(
                read(&client),
                answer(
                    "b",
                    UiActionResult::Refused {
                        reason: ActionRefusal::TooBig
                    }
                )
            );
            assert_eq!(read(&client), answer("c", of(1)));
            worker.join().unwrap();
        });

        let bus = Bus::starting_at(1);
        bus.push(String::from("t1"), chat(&"x".repeat(MAX_FRAME_BYTES)));
        bus.push(String::from("t2"), chat("two"));
        let ended = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let _stop = StopOnDrop(&ended);
            let worker =
                scope.spawn(|| follow(&bus, (Shown::Everything, false), &writer, &ended, None));
            let UiResponse::Event(event) = read(&client) else {
                unreachable!("not an event");
            };
            assert_eq!(event.body, chat("two"));
            ended.store(true, Ordering::Relaxed);
            worker.join().unwrap();
        });
    }

    /// The welcome names the newest event the connection is sent: not one
    /// it isn't shown, nor one too long to send, which it would wait for
    /// and never have. With none, it names none.
    #[test]
    fn the_welcome_names_the_newest_event_the_connection_is_sent() {
        let dir = scratch("newest");
        let config = config_in(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::from([goals()]))),
            config.scheduler.activity_log(),
            "newest",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        let kept_to = || {
            let mut named = None;
            session(&api, &ops, |client| {
                write(client, &hello(None));
                if let UiResponse::Welcome { kept_to, .. } = read(client) {
                    named = Some(kept_to);
                }
            });
            named
        };
        assert_eq!(kept_to(), Some(None));
        let sent = api.bus().push_activity(interrupted("one"));
        assert_eq!(kept_to(), Some(Some(sent)));
        let mut long = interrupted("two");
        long.event_id = "x".repeat(MAX_FRAME_BYTES);
        api.bus().push_activity(long);
        assert_eq!(kept_to(), Some(Some(sent)), "too long to send");
        // This caller is shown the activity alone.
        api.bus().push(String::from("t1"), chat("hidden"));
        assert_eq!(kept_to(), Some(Some(sent)), "not shown");
    }

    /// The owner's app connecting to a stream again and again, by the rules
    /// it's given: a mark past the `kept_to` it's welcomed with means
    /// nothing, and it starts anew.
    struct Reconnects<'a> {
        api: &'a Api,
        ops: &'a Ops<'a>,
        /// What the stream was given: each event's words by its number.
        given: std::collections::BTreeMap<u64, &'static str>,
    }

    impl Reconnects<'_> {
        /// The stream is given a message that says `words`, in a side chat
        /// when they begin with `side`: its number.
        fn give(&mut self, words: &'static str) -> u64 {
            let UiEventBody::ChatMessage(message) = chat(words) else {
                unreachable!("it's a message")
            };
            let of_a_side_chat = words.starts_with("side");
            let body = UiEventBody::ChatMessage(ChatMessage {
                chat_id: if of_a_side_chat {
                    format!("chat-{}", "a1".repeat(32))
                } else {
                    message.chat_id
                },
                ..message
            });
            let seq = self.api.bus().push(String::from("t"), body);
            self.given.insert(seq, words);
            seq
        }

        /// An app that knows side chats, or doesn't, connects with the mark
        /// it has: what `kept_to` names, and what it's sent until it has
        /// that. Then the main chat says `next`, which has to be all it's
        /// sent after.
        fn connect(
            &mut self,
            knows_side_chats: bool,
            mark: Option<u64>,
            next: &'static str,
        ) -> (Option<&'static str>, Vec<&'static str>) {
            let (api, ops) = (self.api, self.ops);
            let mut seen = (None, Vec::new());
            session(api, ops, |client| {
                write(client, &hello_from(knows_side_chats));
                let UiResponse::Welcome { kept_to, .. } = read(client) else {
                    unreachable!("not welcomed")
                };
                let mark = mark.filter(|mark| kept_to.is_some_and(|kept| *mark <= kept));
                write(client, &UiRequest::Subscribe { after_seq: mark });
                let event = || {
                    let UiResponse::Event(event) = read(client) else {
                        unreachable!("not an event")
                    };
                    event.seq
                };
                let said = |seq| self.given.get(&seq).copied().unwrap_or("not given");
                seen.0 = kept_to.map(said);
                let mut has = mark;
                while kept_to.is_some() && has < kept_to {
                    let seq = event();
                    seen.1.push(said(seq));
                    has = Some(seq);
                }
                let last = self.give(next);
                assert_eq!(event(), last, "something else was sent");
            });
            seen
        }
    }

    /// Runs `script` on a stream of its own, with an app that is the owner's.
    fn reconnecting(name: &str, script: impl FnOnce(&mut Reconnects<'_>)) {
        let dir = scratch(name);
        let config = config_in(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let none = Arc::new(Bus::starting_at(1));
        let grants = Ops::new(&config, &key, &skills, None, none).owner_grants();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), grants)),
            config.scheduler.activity_log(),
            name,
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        script(&mut Reconnects {
            api: &api,
            ops: &ops,
            given: std::collections::BTreeMap::new(),
        });
    }

    /// The welcome's `kept_to` names the newest event the app is sent, by
    /// whether it said it knows side chats (WO-078), and it's sent exactly
    /// what was kept for it: whatever the stream holds, no app waits for an
    /// event of a chat it isn't told of.
    #[test]
    fn an_app_waits_only_for_what_it_is_sent() {
        type Seen = (Option<&'static str>, &'static [&'static str]);
        // What's kept, then what an app that doesn't know side chats sees of
        // it, and what one that does.
        let cases: [(&str, &[&'static str], Seen, Seen); 4] = [
            ("kept-none", &[], (None, &[]), (None, &[])),
            (
                "kept-side",
                &["side one"],
                (None, &[]),
                (Some("side one"), &["side one"]),
            ),
            (
                "kept-side-last",
                &["one", "side one"],
                (Some("one"), &["one"]),
                (Some("side one"), &["one", "side one"]),
            ),
            (
                "kept-main-last",
                &["side one", "one"],
                (Some("one"), &["one"]),
                (Some("one"), &["side one", "one"]),
            ),
        ];
        for (name, kept, without, with) in cases {
            for (knows, (newest, sent)) in [(false, without), (true, with)] {
                reconnecting(name, |app| {
                    for words in kept {
                        app.give(words);
                    }
                    let seen = app.connect(knows, None, "next");
                    assert_eq!(seen, (newest, sent.to_vec()), "{name}, knows: {knows}");
                });
            }
        }
    }

    /// An app that knows side chats and connects again is sent what it
    /// missed, and never all that's kept: also when the last it had is a side
    /// chat's, or all it missed is.
    #[test]
    fn an_app_that_knows_side_chats_goes_on_where_it_was() {
        reconnecting("goes-on", |app| {
            app.give("one");
            let mark = app.give("side one");
            assert_eq!(
                app.connect(true, Some(mark), "two"),
                (Some("side one"), vec![]),
                "nothing was missed"
            );
            assert_eq!(
                app.connect(true, Some(mark), "three"),
                (Some("two"), vec!["two"])
            );
            let mark = app.give("side two");
            app.give("side three");
            assert_eq!(
                app.connect(true, Some(mark), "four"),
                (Some("side three"), vec!["side three"])
            );
        });
    }

    /// An app that doesn't know side chats goes on where it was too. Its mark
    /// may be a side chat's event, from before the owner went back to an
    /// older app: it waits for nothing it isn't sent, and misses nothing of
    /// the main chat.
    #[test]
    fn a_mark_in_a_side_chat_costs_an_older_app_nothing() {
        reconnecting("older-app", |app| {
            let only = app.give("side one");
            assert_eq!(
                app.connect(false, Some(only), "one"),
                (None, vec![]),
                "only a side chat's was kept"
            );
            // The main chat's came after its mark.
            assert_eq!(
                app.connect(false, Some(only), "two"),
                (Some("one"), vec!["one"])
            );
            // Its mark is the newest there is: it starts anew.
            let mark = app.give("side two");
            assert_eq!(
                app.connect(false, Some(mark), "three"),
                (Some("two"), vec!["one", "two"])
            );
            // Its own mark, with a side chat's after it.
            let own = app.give("four");
            app.give("side three");
            assert_eq!(
                app.connect(false, Some(own), "five"),
                (Some("four"), vec![])
            );
        });
    }

    /// One of each event a side chat has, among the main chat's (WO-078), and
    /// then an activity event, which every caller is sent.
    fn with_a_side_chats(bus: &Bus) {
        use hatchling_core::ui::{BrowserSession, BrowserState, ConfirmationRequest};
        let side = format!("chat-{}", "a1".repeat(32));
        let of = || Some(side.clone());
        let message = |chat_id: &str, text: &str| {
            let UiEventBody::ChatMessage(message) = chat(text) else {
                unreachable!("it's a message")
            };
            UiEventBody::ChatMessage(ChatMessage {
                chat_id: chat_id.to_owned(),
                ..message
            })
        };
        let card = |id: &str, chat_id: Option<String>| {
            UiEventBody::Confirmation(ConfirmationRequest {
                confirmation_id: String::from(id),
                revision: 1,
                chat_id,
                summary: String::from("?"),
                expires_at: None,
                digest: String::from("d"),
                fields: Vec::new(),
                grant_key: None,
                scopes: Vec::new(),
                approve: None,
                items: Vec::new(),
            })
        };
        let decided = |id: &str| UiEventBody::ConfirmationDecided {
            confirmation_id: String::from(id),
            revision: 1,
            decision: hatchling_core::ui::Decision::Approve,
        };
        let browser = |id: &str, chat_id: Option<String>| {
            UiEventBody::BrowserSession(BrowserSession {
                session_id: String::from(id),
                chat_id,
                title: String::new(),
                site: String::new(),
                state: BrowserState::Running,
                step: String::new(),
                last_confirmed: String::new(),
            })
        };
        let step = |chat_id| UiEventBody::AgentStep {
            tool: None,
            tokens: None,
            loading: None,
            estimated: false,
            busy: false,
            chat_id,
        };
        let joined = |chat_id| UiEventBody::MessagesJoined { count: 1, chat_id };
        let works = |chat_id, waits_for| UiEventBody::AgentStatus {
            state: hatchling_core::ui::AgentState::Working,
            detail: String::from("a"),
            chat_id,
            waits_for,
        };
        for body in [
            UiEventBody::ChatsChanged {},
            message(&side, "theirs"),
            message("local", "one"),
            works(of(), Some(String::from("local"))),
            works(None, of()),
            step(of()),
            step(None),
            joined(of()),
            joined(None),
            card("c-side", of()),
            card("c-main", Some(String::from("local"))),
            decided("c-side"),
            decided("c-main"),
            browser("b-side", of()),
            browser("b-main", Some(String::from("local"))),
            message(&side, "theirs too"),
            message("local", "two"),
        ] {
            bus.push(String::from("t"), body);
        }
        bus.push_activity(interrupted("the-last"));
    }

    /// An app that doesn't say it knows side chats is sent the main chat's
    /// events alone, each as it was before there were others: no message,
    /// step, card, browser or notice of another, and no name of one. One that
    /// says so is sent them all. A caller shown the activity alone is sent
    /// none of either, whatever it says.
    #[test]
    fn an_app_that_doesnt_know_side_chats_is_sent_the_main_chat_alone() {
        let bus = Bus::starting_at(1);
        with_a_side_chats(&bus);
        let sent = |shown: Shown, sides: bool| {
            let (client, server) = UnixStream::pair().unwrap();
            client.set_read_timeout(Some(PATIENCE)).unwrap();
            let writer = Mutex::new(server);
            let ended = AtomicBool::new(false);
            let mut frames = Vec::new();
            std::thread::scope(|scope| {
                let _stop = StopOnDrop(&ended);
                let worker = scope.spawn(|| follow(&bus, (shown, sides), &writer, &ended, None));
                let mut more = true;
                while more {
                    let frame = String::from_utf8(read_frame(&client).unwrap()).unwrap();
                    more = !frame.contains("the-last");
                    frames.push(frame);
                }
                ended.store(true, Ordering::Relaxed);
                worker.join().unwrap();
            });
            drop(writer);
            assert!(closed(&client), "more was sent");
            frames
        };
        let known = sent(Shown::Everything, true);
        assert_eq!(known.len(), 18);
        let unknown = sent(Shown::Everything, false);
        let seqs: Vec<u64> = unknown
            .iter()
            .map(|frame| {
                let UiResponse::Event(event) = serde_json::from_str(frame).unwrap() else {
                    unreachable!("not an event")
                };
                event.seq
            })
            .collect();
        assert_eq!(seqs, [3, 5, 7, 9, 11, 13, 15, 17, 18]);
        for frame in &unknown {
            for new in ["chat-", "c-side", "b-side", "waits_for", "chats_changed"] {
                assert!(!frame.contains(new), "{new} in {frame}");
            }
        }
        // What has no chat's name in it has no new field either.
        let status = unknown.get(1).unwrap();
        assert!(!status.contains("chat_id"), "{status}");
        for sides in [false, true] {
            assert_eq!(sent(Shown::Activity, sides).len(), 1);
        }
    }

    /// A held message is told of once its whole frame was written to a
    /// client shown it (#1354): not for one shown the activity alone, nor
    /// for one whose connection failed.
    #[test]
    fn a_held_message_is_told_of_once_a_client_was_sent_it() {
        let said = || UiEventBody::AgentStatus {
            state: hatchling_core::ui::AgentState::Idle,
            detail: String::new(),
            chat_id: None,
            waits_for: None,
        };
        let sent = |shown: Shown, open: bool| {
            let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
            let bus = Bus::starting_at(1);
            bus.tells(&hub);
            bus.push_kept(String::new(), said(), Some(8));
            let (client, server) = UnixStream::pair().unwrap();
            client.set_read_timeout(Some(PATIENCE)).unwrap();
            if !open {
                client.shutdown(std::net::Shutdown::Both).unwrap();
            }
            let writer = Mutex::new(server);
            let ended = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let _stop = StopOnDrop(&ended);
                let worker = scope.spawn(|| follow(&bus, (shown, false), &writer, &ended, None));
                if open && matches!(shown, Shown::Everything) {
                    let _ = read(&client);
                } else if open {
                    std::thread::sleep(Duration::from_millis(50));
                } else {
                    while !worker.is_finished() {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                ended.store(true, Ordering::Relaxed);
                worker.join().unwrap();
            });
            hub.take_reached()
        };
        assert_eq!(sent(Shown::Everything, true), [8]);
        assert_eq!(sent(Shown::Activity, true), [0_u64; 0]);
        assert_eq!(sent(Shown::Everything, false), [0_u64; 0]);

        // Nor for one too long to send.
        let hub = LocalHub::new(hatchling_channel::OutputGate::disabled());
        let bus = Bus::starting_at(1);
        bus.tells(&hub);
        let long = UiEventBody::AgentStatus {
            state: hatchling_core::ui::AgentState::Idle,
            detail: "x".repeat(MAX_FRAME_BYTES),
            chat_id: None,
            waits_for: None,
        };
        bus.push_kept(String::new(), long, Some(8));
        bus.push_kept(String::new(), said(), Some(9));
        let (client, server) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        let writer = Mutex::new(server);
        let ended = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let _stop = StopOnDrop(&ended);
            let worker =
                scope.spawn(|| follow(&bus, (Shown::Everything, false), &writer, &ended, None));
            let _ = read(&client);
            ended.store(true, Ordering::Relaxed);
            worker.join().unwrap();
        });
        assert_eq!(hub.take_reached(), [9]);
    }

    #[test]
    fn the_stream_sends_what_it_holds_then_what_arrives_until_told_to_stop() {
        let bus = Bus::starting_at(1);
        let chat = |text: &str| {
            UiEventBody::ChatMessage(ChatMessage {
                chat_id: String::from("local"),
                message_id: String::from("m"),
                author: ChatAuthor::Agent,
                run: None,
                out_of_steps: false,
                remembered: None,
                brings_back: None,
                spoken: false,
                text: text.to_owned(),
            })
        };
        bus.push(String::from("t1"), chat("one"));
        bus.push(String::from("t2"), chat("two"));
        let (client, server) = UnixStream::pair().unwrap();
        // Each read returns as soon as its frame arrives: the timeout only
        // bounds a broken stream, so it is generous for a loaded machine.
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        let writer = Mutex::new(server);
        let ended = AtomicBool::new(false);
        let seq = |response: UiResponse| {
            if let UiResponse::Event(event) = response {
                event.seq
            } else {
                0
            }
        };
        std::thread::scope(|scope| {
            let _stop = StopOnDrop(&ended);
            let worker =
                scope.spawn(|| follow(&bus, (Shown::Everything, false), &writer, &ended, Some(1)));
            assert_eq!(seq(read(&client)), 2, "only what is after the mark");
            bus.push(String::from("t3"), chat("three"));
            assert_eq!(seq(read(&client)), 3);
            ended.store(true, Ordering::Relaxed);
            worker.join().unwrap();
        });
        // A caller that is gone ends the stream at the next event, by the
        // failed write: the watchdog, which would otherwise stop it, never
        // has to. That is asserted as a signal, not a wall-clock bound.
        // The caller hangs up with a shutdown, not only a drop: a child
        // that a parallel test forked may hold a copy of this end, and a
        // shutdown fails the next write whoever holds one.
        client.shutdown(std::net::Shutdown::Both).unwrap();
        drop(client);
        let ended = AtomicBool::new(false);
        let finished = AtomicBool::new(false);
        let watchdog_fired = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let _stop = StopOnDrop(&ended);
            let worker = scope.spawn(|| {
                follow(&bus, (Shown::Everything, false), &writer, &ended, Some(3));
                finished.store(true, Ordering::SeqCst);
            });
            scope.spawn(|| {
                let give_up = Instant::now() + PATIENCE;
                while !finished.load(Ordering::SeqCst) && Instant::now() < give_up {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if !finished.load(Ordering::SeqCst) {
                    watchdog_fired.store(true, Ordering::SeqCst);
                    ended.store(true, Ordering::Relaxed);
                }
            });
            bus.push(String::from("t4"), chat("four"));
            worker.join().unwrap();
        });
        assert!(
            !watchdog_fired.load(Ordering::SeqCst),
            "the failed write ended the stream, not the watchdog"
        );
    }

    #[test]
    fn the_broker_stops_at_start_up_when_its_vault_cannot_open() {
        // The vault under `/nonexistent` cannot be opened: start-up ends
        // with an error before any socket is bound or any API opened.
        // In this process, whose `TMPDIR` is shared: it must stop before
        // the sweep (WO-012), at the lock or the vault, whichever comes.
        let stopped = crate::run_serve(&owner_config(None));
        assert!(
            matches!(stopped, Err(Error::Vault { .. } | Error::Sweep { .. })),
            "start-up must stop at the lock or the vault"
        );
    }

    #[test]
    fn the_callers_frames_are_read_whole_and_a_clean_close_ends_them() {
        let (client, server) = UnixStream::pair().unwrap();
        write_frame(&client, br#"{"type":"subscribe"}"#).unwrap();
        drop(client);
        let frame = next_frame(&server).unwrap();
        assert_eq!(
            frame.as_deref().map(Vec::as_slice),
            Some(&br#"{"type":"subscribe"}"#[..])
        );
        assert!(next_frame(&server).unwrap().is_none(), "a clean close");
    }

    #[test]
    fn a_first_frame_cannot_forge_a_line_in_the_brokers_log() {
        let dir = scratch("forge");
        let config = config_in(&dir);
        let key = MasterKey::generate().unwrap();
        let skills = Skills::load(&SkillConfig::disabled()).unwrap();
        let (api, _socket) = api_with(
            Box::new(PeerProvider::new(real_uid(), BTreeSet::new())),
            config.scheduler.activity_log(),
            "forge",
        );
        let ops = Ops::new(&config, &key, &skills, None, Arc::clone(api.bus()));
        let (client, server) = UnixStream::pair().unwrap();
        write_frame(&client, br#"{"type":"x\nFORGED api admitted"}"#).unwrap();
        drop(client);
        let logged = crate::test_log::captured(|| api.serve_client(&server, &ops));
        crate::test_log::assert_no_forged_line(&logged, "FORGED api admitted");
    }

    mod waiting;
}
