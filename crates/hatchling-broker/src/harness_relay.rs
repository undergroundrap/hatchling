//! A real CLI's vendor relay: the trusted side of a harness cell's only
//! network.
//!
//! A harness cell with a network has one TCP listener, on its own loopback,
//! which its cell hands over. The egress authority serves it here
//! ([`crate::egress_authority`]; in-process, with no authority running, the
//! broker does), one HTTP/1.1 request per connection, and:
//!
//! - **answers locally, never forwarding,** a request that does not carry
//!   the run's surrogate key in the vendor's own header, names a method or
//!   path its API does not use, or breaks the bounds or the framing;
//! - **swaps the surrogate for the vendor key** the authority read from the
//!   vault for this run, which never enters the cell, so a harness that
//!   sends its key anywhere sends a value that works nowhere else;
//! - **forwards to the vendor's one destination**, at the addresses pinned
//!   at startup, and streams the answer back as it arrives;
//! - **holds each model call to the owner's usage limits, and counts it**
//!   (WO-066): before a counted call ([`crate::usage::is_counted`]) goes,
//!   it asks the run's [`Meter`], the broker, which checks the owner's
//!   limits as it checks its own egress's calls, and refuses it with a
//!   403 once one is reached. A paid call that asks for more than its
//!   count would see, a dearer tier, a longer-lived cache or input the
//!   provider keeps, is refused with a 400, as the egress refuses the
//!   agent's ([`crate::metered`]).
//!   Once its answer has ended, the call is counted
//!   ([`crate::usage::relayed`]). When the run ends, the calls
//!   still in flight are cut, since nobody will read their answers, and
//!   each is counted as cut off.
//!
//! This is a carve-out from the egress confirmation rails, decided in
//! a CLI makes hundreds of calls to one API per task, so they are
//! not confirmed one by one. They go to its vendor's API host and nowhere
//! else, each run's count is in its `harness_run` activity event, and each
//! request that's read whole is on the operator's list of egress decisions,
//! with its verdict ([`Meter::decided`]).

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hatchling_core::ui::operator::EgressVerdict;
use hatchling_egress::events::EventCount;
use hatchling_egress::relay::Upstream;
use hatchling_egress::scrub::{Scrubber, is_identity, scrub_text};
use hatchling_egress::{Allowlist, TlsClient};
use hatchling_scheduler::Timestamp;
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

use crate::usage::{self, Meter};

/// The port of a harness cell's relay, on its own loopback: each cell has
/// its own network, so one fixed port serves every run.
pub const RELAY_PORT: u16 = 8787;

/// Longest request line or header line: 16 KiB. The sizes are written
/// as literals, so no operator is left for mutation.
const MAX_LINE_BYTES: usize = 16_384;
/// Most header lines a request or an answer may carry.
const MAX_HEADERS: usize = 100;
/// Largest request body, 32 MiB: a CLI sends its whole conversation each
/// turn.
pub const MAX_REQUEST_BODY_BYTES: usize = 33_554_432;
/// Largest answer the relay passes back for one request: 64 MiB.
pub const MAX_RESPONSE_BYTES: u64 = 67_108_864;
/// How long a read or write may stall, either side: a model may think
/// for minutes before its first token.
const IO_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the cell has to hand its listener over.
pub(crate) const HANDOFF_TIMEOUT: Duration = Duration::from_secs(60);
/// Most connections the relay serves at once.
const MAX_LIVE: u32 = 16;
/// Most request-body bytes one run's connections hold between them: 64
/// MiB, two of the largest bodies. Without it, a cell could open
/// [`MAX_LIVE`] connections, each declaring the largest body, and hold
/// half a GiB of the broker's memory.
const MAX_HELD_BYTES: usize = 67_108_864;
/// How often the accept loop looks at its deadline and stop flag.
const POLL: Duration = Duration::from_millis(20);

/// The most of one answer kept to count its call (WO-066): past it, the
/// call is counted from what it sent and its events.
const MAX_KEPT_BYTES: usize = 8 << 20;

/// The most the taps of a run's calls keep between them, to count them
/// (WO-066): an answer past it is counted from its length and its events.
const MAX_TAPPED_BYTES: usize = 64 << 20;

/// The most interim (`1xx`) heads read before an answer's own.
const MAX_INTERIM: usize = 8;

/// The longest a run's end waits for its calls, once cut, to be counted.
const CUT_WAIT: Duration = Duration::from_secs(5);

/// How long a harness's client is asked to wait before asking again, when
/// its call is held back until calls in flight end (WO-066).
const RETRY_AFTER: Duration = Duration::from_secs(10);

/// The two vendor APIs the relay speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// Anthropic's Messages API: the key in `x-api-key`.
    Anthropic,
    /// `OpenAI`'s Responses API: the key as an `Authorization` bearer.
    OpenAi,
}

impl Wire {
    /// Whether the API uses `method` on `target` (a path and its query).
    fn allows(self, method: &str, target: &str) -> bool {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        match self {
            Self::Anthropic => {
                method == "POST"
                    && matches!(path, "/v1/messages" | "/v1/messages/count_tokens")
                    && matches!(query, "" | "beta=true")
            }
            Self::OpenAi => {
                (method == "POST" && path == "/v1/responses" && query.is_empty())
                    || (method == "GET" && path == "/v1/models" && plain_query(query))
            }
        }
    }

    /// The header the API carries its key in, lower case.
    const fn key_header(self) -> &'static str {
        match self {
            Self::Anthropic => "x-api-key",
            Self::OpenAi => "authorization",
        }
    }

    /// What goes before the key in its header's value.
    const fn key_prefix(self) -> &'static str {
        match self {
            Self::Anthropic => "",
            Self::OpenAi => "Bearer ",
        }
    }

    /// The key header's value for `key`.
    fn key_value(self, key: &str) -> Zeroizing<String> {
        match self {
            Self::Anthropic => Zeroizing::new(key.to_owned()),
            Self::OpenAi => Zeroizing::new(format!("Bearer {key}")),
        }
    }
}

/// A query of letters, digits and `=&._-` only.
fn plain_query(query: &str) -> bool {
    query
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"=&._-".contains(&byte))
}

/// Where one harness's requests go.
#[derive(Debug, Clone)]
pub struct Vendor {
    /// The API it speaks.
    pub wire: Wire,
    /// Its one destination, `host:port`, as the allowlist lists it.
    pub destination: String,
    /// The allowlist holding that destination, pinned at startup.
    pub allowlist: Arc<Allowlist>,
    /// The egress root store.
    pub tls: TlsClient,
}

/// What a run's relay did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayCount {
    /// Requests forwarded to the vendor.
    pub forwarded: u32,
    /// Requests answered locally, never forwarded.
    pub refused: u32,
}

/// A relay serving one run.
#[derive(Debug)]
pub struct Relay {
    context: Arc<Context>,
    serving: Option<JoinHandle<Result<(), String>>>,
}

impl Relay {
    /// Starts the relay for one run: it waits on `handoff` for the cell's
    /// listener, then serves it until [`Relay::finish`] or `deadline`.
    /// `surrogate` is what the cell holds; `key` is the vendor key.
    /// `meter` holds the run's model calls to the owner's limits, and
    /// keeps them.
    #[must_use]
    pub fn start(
        handoff: UnixListener,
        vendor: Vendor,
        surrogate: Zeroizing<String>,
        key: Zeroizing<String>,
        meter: Arc<dyn Meter>,
        deadline: Instant,
    ) -> Self {
        let context = Arc::new(Context::new(vendor, surrogate, key, meter));
        let serves = Arc::clone(&context);
        let serving = std::thread::spawn(move || {
            let listener = receive(
                &handoff,
                deadline.min(Instant::now() + HANDOFF_TIMEOUT),
                &serves.stop,
            )?;
            serve(&listener, &serves, deadline);
            Ok(())
        });
        Self {
            context,
            serving: Some(serving),
        }
    }

    /// Stops the relay and reports what it did, once the run has ended.
    ///
    /// No call goes after it, and the calls still in flight are cut:
    /// nobody will read their answers. Each is counted as cut off
    /// (WO-066), within [`CUT_WAIT`], before the count is told.
    pub fn finish(mut self) -> (RelayCount, Option<String>) {
        self.context.end();
        let problem = self
            .serving
            .take()
            .and_then(|serving| serving.join().ok())
            .and_then(Result::err);
        let until = Instant::now() + CUT_WAIT;
        while self.context.live.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            std::thread::sleep(POLL);
        }
        (self.count(), problem)
    }

    /// The counts so far.
    fn count(&self) -> RelayCount {
        RelayCount {
            forwarded: self.context.counts.0.load(Ordering::SeqCst),
            refused: self.context.counts.1.load(Ordering::SeqCst),
        }
    }
}

/// A run's relay, wherever it serves: in the egress authority, which
/// reads the vendor key (WO-017, step 2), or, in-process with no
/// authority running, in the broker, with the key it read.
#[derive(Debug)]
pub enum RunRelay {
    /// The broker's own.
    Local(Relay),
    /// The egress authority's.
    Authority(crate::egress_authority::AuthorityRelay),
    /// One that couldn't be started, and why.
    Unstarted(String),
}

impl RunRelay {
    /// Stops the relay and reports what it did, and the trouble it had.
    #[must_use]
    pub fn finish(self) -> (RelayCount, Option<String>) {
        match self {
            Self::Local(relay) => relay.finish(),
            Self::Authority(relay) => relay.finish(),
            Self::Unstarted(why) => (RelayCount::default(), Some(why)),
        }
    }
}

impl Drop for Relay {
    /// Unfinished, it ends its run as finishing does: its calls in flight
    /// are cut.
    fn drop(&mut self) {
        self.context.end();
    }
}

/// What every connection of one run shares. Its `Debug` shows neither key:
/// [`Zeroizing`]'s own prints what it holds.
struct Context {
    vendor: Vendor,
    surrogate: Zeroizing<String>,
    key: Zeroizing<String>,
    counts: Arc<(AtomicU32, AtomicU32)>,
    live: AtomicU32,
    /// Request-body bytes the run's connections hold now (see [`Share`]).
    held: AtomicUsize,
    /// Answer bytes the run's taps keep now, to count their calls (see
    /// [`Tap`]).
    tapped: AtomicUsize,
    /// Holds the run's counted calls to the owner's limits, and keeps
    /// them (WO-066).
    meter: Arc<dyn Meter>,
    /// Set once the run has ended: no call goes after it.
    stop: AtomicBool,
    /// Ends a call's wait to connect, with the run.
    opening: hatchling_egress::Cut,
    /// How long a call waits for a model server on this machine that's
    /// still starting (#1207).
    starting: Duration,
    /// The upstream and client connections of the calls in flight, by
    /// number, so the run's end can cut them.
    upstreams: Mutex<BTreeMap<u64, [TcpStream; 2]>>,
    /// The next call's number.
    next: AtomicU64,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("vendor", &self.vendor)
            .field("surrogate", &"[redacted]")
            .field("key", &"[redacted]")
            .field("counts", &self.counts)
            .field("live", &self.live)
            .field("held", &self.held)
            .field("tapped", &self.tapped)
            .field("stop", &self.stop)
            .finish_non_exhaustive()
    }
}

impl Context {
    /// A run's context: its vendor, the surrogate its cell holds, the
    /// vendor key, and its meter.
    fn new(
        vendor: Vendor,
        surrogate: Zeroizing<String>,
        key: Zeroizing<String>,
        meter: Arc<dyn Meter>,
    ) -> Self {
        Self {
            vendor,
            surrogate,
            key,
            counts: Arc::new((AtomicU32::new(0), AtomicU32::new(0))),
            live: AtomicU32::new(0),
            held: AtomicUsize::new(0),
            tapped: AtomicUsize::new(0),
            meter,
            stop: AtomicBool::new(false),
            opening: hatchling_egress::Cut::default(),
            starting: hatchling_egress::local::STARTING,
            upstreams: Mutex::new(BTreeMap::new()),
            next: AtomicU64::new(0),
        }
    }

    /// Puts a call's `upstream`, and its `client`, among the run's calls
    /// in flight, so its end can cut them: a call it ends is then bounded,
    /// whichever side it waits on. Refused, and the call isn't sent, once
    /// the run has ended, or when it couldn't be cut.
    fn in_flight(&self, upstream: &Upstream, client: &TcpStream) -> Result<InFlight<'_>, Refusal> {
        let sockets = upstream
            .socket()
            .and_then(|upstream| client.try_clone().map(|client| [upstream, client]))
            .map_err(|error| {
                tracing::warn!(%error, "a relayed call couldn't be made cuttable");
                (502, "the vendor could not be reached")
            })?;
        let number = self.next.fetch_add(1, Ordering::SeqCst);
        // The run's end sets its stop and cuts under this lock: a call is
        // either here to be cut, or sees the stop and isn't sent.
        let mut upstreams = self
            .upstreams
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.stop.load(Ordering::SeqCst) {
            return Err((503, "the run has ended"));
        }
        upstreams.insert(number, sockets);
        drop(upstreams);
        Ok(InFlight {
            context: self,
            number,
        })
    }

    /// Ends the run: no call goes after it, those waiting to connect stop
    /// waiting, and those in flight are cut, upstream and client.
    fn end(&self) {
        let upstreams = self
            .upstreams
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.stop.store(true, Ordering::SeqCst);
        self.opening.cut();
        for socket in upstreams.values().flatten() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        drop(upstreams);
    }
}

/// A call's upstream among its run's in flight, taken out when dropped.
struct InFlight<'a> {
    context: &'a Context,
    number: u64,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.context
            .upstreams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.number);
    }
}

/// A connection's place among its run's [`MAX_LIVE`], given back when its
/// thread ends, however it ends.
struct Live(Arc<Context>);

impl Drop for Live {
    fn drop(&mut self) {
        self.0.live.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A connection's share of a budget of its run's: of [`MAX_HELD_BYTES`],
/// what it holds of a request body, or of [`MAX_TAPPED_BYTES`], what its
/// tap keeps of an answer; given back when it's dropped.
struct Share<'a> {
    held: &'a AtomicUsize,
    most: usize,
    bytes: usize,
}

impl<'a> Share<'a> {
    /// A share of nothing yet, of the run's `held`, within
    /// [`MAX_HELD_BYTES`].
    const fn new(held: &'a AtomicUsize) -> Self {
        Self::within(held, MAX_HELD_BYTES)
    }

    /// A share of nothing yet, of the run's `held`, within `most`.
    const fn within(held: &'a AtomicUsize, most: usize) -> Self {
        Self {
            held,
            most,
            bytes: 0,
        }
    }

    /// Takes `more` bytes of the run's budget, or refuses, taking
    /// nothing, if the run's connections would hold more than its most
    /// between them.
    fn grow(&mut self, more: usize) -> Result<(), Refusal> {
        let most = self.most;
        self.held
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
                held.checked_add(more).filter(|total| *total <= most)
            })
            .map_err(|_| (503, "the run's requests hold too much at once"))?;
        self.bytes += more;
        Ok(())
    }
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        self.held.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}

/// Counts nothing it's told: a tap's events are read when its answer ends.
const fn unreported(_: u64) {}

/// What the relay keeps of a counted call's answer, to count the call
/// (WO-066): its status, its body as passed on, within [`MAX_KEPT_BYTES`]
/// and the run's [`MAX_TAPPED_BYTES`], its length, and its events.
struct Tap<'a> {
    status: Option<u16>,
    /// The body so far, while it's kept.
    kept: Option<Vec<u8>>,
    share: Share<'a>,
    length: usize,
    events: EventCount<'static>,
    /// Whether the answer was read to its end, whatever its client did.
    read_whole: bool,
}

impl<'a> Tap<'a> {
    /// A tap that keeps an answer's body, out of the run's `tapped`, when
    /// its call is `counted`.
    fn new(counted: bool, tapped: &'a AtomicUsize) -> Self {
        Self {
            status: None,
            kept: counted.then(Vec::new),
            share: Share::within(tapped, MAX_TAPPED_BYTES),
            length: 0,
            events: EventCount::new(&unreported),
            read_whole: false,
        }
    }

    /// Reads the answer's status from its status `line`.
    fn status(&mut self, line: &str) {
        self.status = status_code(line);
    }

    /// Reads the next `bytes` of the answer's body, as passed on. What's
    /// kept grows as a vector grows, and its share is what it takes.
    fn feed(&mut self, bytes: &[u8]) {
        self.length = self.length.saturating_add(bytes.len());
        self.events.feed(bytes);
        let Some(kept) = &mut self.kept else {
            return;
        };
        let needed = kept.len().saturating_add(bytes.len());
        if needed > kept.capacity() {
            let room = needed
                .max(kept.capacity().saturating_mul(2))
                .min(MAX_KEPT_BYTES);
            if needed > MAX_KEPT_BYTES || self.share.grow(room - kept.capacity()).is_err() {
                // Too large to keep: what was kept goes, and its share.
                self.kept = None;
                self.share = Share::within(self.share.held, MAX_TAPPED_BYTES);
                return;
            }
            kept.reserve_exact(room - kept.len());
        }
        kept.extend_from_slice(bytes);
    }

    /// How the answer ended: `whole`, or cut off.
    fn ended(&self, whole: bool) -> usage::Answer<'_> {
        match self.status {
            Some(status) if whole || !(200..=299).contains(&status) => usage::Answer::Whole {
                status,
                body: self.kept.as_deref(),
                length: self.length,
                events: self.events.events(),
            },
            _ => usage::Answer::Cut {
                events: self.events.events(),
            },
        }
    }
}

/// Waits on `handoff` for the cell's listener, until `deadline` or `stop`.
pub(crate) fn receive(
    handoff: &UnixListener,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<TcpListener, String> {
    handoff
        .set_nonblocking(true)
        .map_err(|error| format!("relay handoff: {error}"))?;
    loop {
        match handoff.accept() {
            Ok((stream, _)) => {
                stream
                    .set_nonblocking(false)
                    .and_then(|()| stream.set_read_timeout(Some(HANDOFF_TIMEOUT)))
                    .map_err(|error| format!("relay handoff: {error}"))?;
                let fd = hatchling_sys::net::recv_fd(std::os::fd::AsFd::as_fd(&stream))
                    .map_err(|error| format!("relay handoff: {error}"))?;
                let listening = hatchling_sys::net::is_listening(std::os::fd::AsFd::as_fd(&fd))
                    .map_err(|error| format!("relay handoff: {error}"))?;
                if !listening {
                    return Err(String::from("relay handoff: not a listening socket"));
                }
                return Ok(TcpListener::from(fd));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if stop.load(Ordering::SeqCst) || Instant::now() >= deadline {
                    return Err(String::from(
                        "relay handoff: the cell's listener never came",
                    ));
                }
                std::thread::sleep(POLL);
            }
            Err(error) => return Err(format!("relay handoff: {error}")),
        }
    }
}

/// Serves `listener` until the run ends or `deadline`: each connection on
/// its own thread, at most [`MAX_LIVE`] at once.
fn serve(listener: &TcpListener, context: &Arc<Context>, deadline: Instant) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    while !context.stop.load(Ordering::SeqCst) && Instant::now() < deadline {
        match listener.accept() {
            Ok((client, _)) => {
                if context.live.load(Ordering::SeqCst) >= MAX_LIVE {
                    context.counts.1.fetch_add(1, Ordering::SeqCst);
                    let _ = answer(&client, 503, "too many requests at once");
                    continue;
                }
                context.live.fetch_add(1, Ordering::SeqCst);
                let live = Live(Arc::clone(context));
                std::thread::spawn(move || {
                    let forwarded = relay_one(&client, &live.0);
                    let counter = if forwarded {
                        &live.0.counts.0
                    } else {
                        &live.0.counts.1
                    };
                    counter.fetch_add(1, Ordering::SeqCst);
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(POLL);
            }
            Err(_) => return,
        }
    }
}

/// Checks `body`, a request to `vendor`, against the model request policy,
/// as a server on this machine is held to it when `vendor` is one.
fn within_policy(vendor: &Vendor, body: &[u8]) -> Result<(), &'static str> {
    if vendor.allowlist.local(&vendor.destination).is_some() {
        hatchling_egress::policy::check_local_body(body)
    } else {
        hatchling_egress::policy::check_body(body)
    }
}

/// Refuses `client`'s request with `status` and `reason`, put on the
/// operator's list as `verdict`: always false, not forwarded.
fn refuse(
    client: &TcpStream,
    context: &Context,
    verdict: EgressVerdict,
    (status, reason): Refusal,
) -> bool {
    context.meter.decided(verdict);
    let _ = answer(client, status, reason);
    false
}

/// One request: checked, then forwarded, or answered here. Whether it was
/// forwarded.
fn relay_one(client: &TcpStream, context: &Context) -> bool {
    relay_one_within(client, context, IO_TIMEOUT)
}

/// [`relay_one`], each read and write on either side bounded by `io`.
fn relay_one_within(client: &TcpStream, context: &Context, io: Duration) -> bool {
    let timed = client
        .set_nonblocking(false)
        .and_then(|()| client.set_read_timeout(Some(io)))
        .and_then(|()| client.set_write_timeout(Some(io)));
    if timed.is_err() {
        return false;
    }
    let mut reader = BufReader::new(client);
    let request = match read_request(&mut reader) {
        Ok(request) => request,
        Err((status, reason)) => {
            let _ = answer(client, status, reason);
            return false;
        }
    };
    let vendor = &context.vendor;
    if !vendor.wire.allows(&request.method, &request.target) {
        let why = (404, "the relay serves the vendor's API only");
        return refuse(client, context, EgressVerdict::NotAllowed, why);
    }
    let presented = request.header(vendor.wire.key_header()).unwrap_or_default();
    let expected = vendor.wire.key_value(&context.surrogate);
    if !bool::from(presented.as_bytes().ct_eq(expected.as_bytes())) {
        let why = (401, "not this run's key");
        return refuse(client, context, EgressVerdict::BadSurrogate, why);
    }
    let mut share = Share::new(&context.held);
    let body = match read_body(&mut reader, &request, &mut share) {
        Ok(body) => body,
        Err((status, reason)) => {
            let _ = answer(client, status, reason);
            return false;
        }
    };
    // The model request policy: the vendor is not asked to fetch anything
    // on the cell's behalf (see `hatchling_egress::policy`).
    if let Err(reason) = within_policy(vendor, &body) {
        tracing::warn!(reason, "relay request refused by the model request policy");
        return refuse(client, context, EgressVerdict::Policy, (403, reason));
    }
    // A counted call is held to the owner's limits before it goes, and
    // counted once its answer has ended (WO-066).
    let sent = usage::Sent::of(&vendor.destination, &request.method, &request.target, &body);
    // Held against the owner's limits until it has ended, however it ends.
    let admission = match &sent {
        Some(sent) => match admitted(client, context, sent, &body) {
            Some(admission) => Some(admission),
            None => return false,
        },
        None => None,
    };
    let failed = |why| refuse(client, context, EgressVerdict::Failed, why);
    if context.stop.load(Ordering::SeqCst) {
        return failed((503, "the run has ended"));
    }
    let head = upstream_head(&request, body.len(), vendor, &context.key);
    let opened = hatchling_egress::relay::open(
        &vendor.allowlist,
        &vendor.tls,
        &vendor.destination,
        io,
        context.starting,
        &context.opening,
    );
    let Ok(mut upstream) = opened else {
        return failed((502, "the vendor could not be reached"));
    };
    let in_flight = match context.in_flight(&upstream, client) {
        Ok(in_flight) => in_flight,
        Err(why) => return failed(why),
    };
    if upstream
        .write_all(&head)
        .and_then(|()| upstream.write_all(&body))
        .and_then(|()| upstream.flush())
        .is_err()
    {
        return failed((502, "the vendor could not be reached"));
    }
    // The body has gone upstream: its share of the run's budget goes back
    // before the answer streams, which can take minutes.
    drop(body);
    drop(share);
    let mut tap = Tap::new(sent.is_some(), &context.tapped);
    // An answer that doesn't stream is billed whole, however soon the CLI
    // hangs up: it's read to its end, to count it.
    let drained = sent.as_ref().is_some_and(|sent| !sent.streamed());
    let streamed = stream_back(
        &mut upstream,
        &mut Sink::new(client, drained),
        context.key.as_bytes(),
        &mut tap,
    );
    drop(in_flight);
    // Sent, whatever came of it: answered, once the vendor gave a status.
    context.meter.decided(if tap.status.is_some() {
        EgressVerdict::Allowed
    } else {
        EgressVerdict::Failed
    });
    if matches!(streamed, Ok(true)) {
        tracing::warn!("the vendor echoed its key; it was scrubbed from the answer");
    }
    // Read to its end, it's whole, whatever its client did. Otherwise it
    // was sent whole: an answer that broke off, or ran past its bound, or
    // was cut at the run's end, was billed all the same.
    let ended = tap.ended(tap.read_whole);
    if let Some(mut admission) = admission {
        admission.call =
            sent.and_then(|sent| usage::relayed(&sent, ended, Timestamp::now().as_second()));
    }
    true
}

/// A counted call its meter let go (WO-066): its estimate is held against
/// the owner's limits until this is dropped, however its call ends, and
/// then what it's counted as is kept ([`Meter::ended`]).
struct Admission<'a> {
    meter: &'a dyn Meter,
    ticket: u64,
    /// What the call is counted as, once its answer has ended.
    call: Option<usage::Call>,
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        self.meter.ended(self.ticket, self.call.take());
    }
}

/// Whether the counted call `sent`, with `body`, may go: its admission,
/// when it may; answered here when it may not (WO-066). One that couldn't
/// be counted is refused ([`usage::Sent::uncountable`]), and a paid one
/// that asks for more than its count would see
/// ([`usage::Sent::asks_more`]); any other is held to the owner's limits,
/// its estimate held against them while it's in flight
/// ([`usage::Sent::estimate`]).
///
/// One held back only until calls in flight end is answered `429`, with a
/// `Retry-After`, which a harness's client waits out and asks again; one
/// held back by a limit reached, `403`.
fn admitted<'a>(
    client: &TcpStream,
    context: &'a Context,
    sent: &usage::Sent,
    body: &[u8],
) -> Option<Admission<'a>> {
    if let Some(reason) = sent.uncountable() {
        refuse(client, context, EgressVerdict::Policy, (400, reason));
        return None;
    }
    if let Some(reason) = sent.asks_more(body) {
        tracing::warn!(
            reason,
            "a harness's paid model call refused: it asks for what isn't counted"
        );
        refuse(client, context, EgressVerdict::Policy, (400, reason));
        return None;
    }
    let estimate = sent.estimate(Timestamp::now().as_second());
    match context.meter.allows(&estimate) {
        Ok(ticket) => Some(Admission {
            meter: context.meter.as_ref(),
            ticket,
            call: None,
        }),
        Err(refused) => {
            tracing::info!(
                in_flight = refused.in_flight,
                unchecked = refused.unchecked,
                "a harness's model call refused: the owner's usage limits hold it back"
            );
            let status = if refused.in_flight { 429 } else { 403 };
            context.meter.decided(if refused.unchecked {
                EgressVerdict::Failed
            } else {
                EgressVerdict::OverLimit
            });
            let _ = answer(client, status, &refused.told);
            None
        }
    }
}

/// Where an answer goes: its client, until it hangs up. One that hangs up
/// on an answer that's `drained` is let go, and the rest is read all the
/// same, to count it (WO-066); otherwise the answer stops there.
struct Sink<'a> {
    client: &'a TcpStream,
    drained: bool,
    gone: bool,
}

impl<'a> Sink<'a> {
    /// The answer's way to `client`, `drained` past its hanging up or not.
    const fn new(client: &'a TcpStream, drained: bool) -> Self {
        Self {
            client,
            drained,
            gone: false,
        }
    }

    /// Passes on `data`, unless the client has gone.
    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        let mut client = self.client;
        self.passed(|| client.write_all(data))
    }

    /// Flushes what's passed on, unless the client has gone.
    fn flush(&mut self) -> std::io::Result<()> {
        let mut client = self.client;
        self.passed(|| client.flush())
    }

    /// `pass`, unless the client has gone; a failure lets it go, when
    /// the answer is drained.
    fn passed(&mut self, pass: impl FnOnce() -> std::io::Result<()>) -> std::io::Result<()> {
        if self.gone {
            return Ok(());
        }
        match pass() {
            Err(_) if self.drained => {
                self.gone = true;
                Ok(())
            }
            passed => passed,
        }
    }
}

/// The status code a status `line` says.
fn status_code(line: &str) -> Option<u16> {
    line.split(' ').nth(1).and_then(|code| code.parse().ok())
}

/// The status line of the answer's own head, past at most
/// [`MAX_INTERIM`] interim (`1xx`) heads, which aren't passed on: the
/// client asked for none.
fn final_status(reader: &mut impl std::io::BufRead) -> std::io::Result<String> {
    for _ in 0..=MAX_INTERIM {
        let status = read_line(reader).map_err(|_| std::io::Error::other("no status line"))?;
        if !status_code(&status).is_some_and(|code| (100..=199).contains(&code)) {
            return Ok(status);
        }
        let ended = (0..=MAX_HEADERS)
            .map(|_| read_line(reader).map(|line| line.is_empty()))
            .find(|line| !matches!(line, Ok(false)));
        if !matches!(ended, Some(Ok(true))) {
            return Err(std::io::Error::other("an interim head that doesn't end"));
        }
    }
    Err(std::io::Error::other("too many interim heads"))
}

/// A parsed request head.
#[derive(Debug)]
struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Request {
    /// The value of `name` (lower case), if it is present once.
    fn header(&self, name: &str) -> Option<&str> {
        let mut found = self
            .headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str());
        let first = found.next();
        found.next().map_or(first, |_| None)
    }
}

/// A local refusal: an HTTP status and its reason.
type Refusal = (u16, &'static str);

/// Reads one line, without its line ending, within [`MAX_LINE_BYTES`].
fn read_line(reader: &mut impl std::io::BufRead) -> Result<String, Refusal> {
    let mut line = Vec::new();
    let read = reader
        .take(u64::try_from(MAX_LINE_BYTES).unwrap_or(u64::MAX) + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| (400, "the request could not be read"))?;
    if read == 0 || !line.ends_with(b"\r\n") {
        return Err((400, "a request line must end in CRLF within its bound"));
    }
    line.truncate(line.len() - 2);
    String::from_utf8(line).map_err(|_| (400, "a request line is not UTF-8"))
}

/// Reads and checks a request head.
fn read_request(reader: &mut impl std::io::BufRead) -> Result<Request, Refusal> {
    let line = read_line(reader)?;
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err((400, "not an HTTP/1.1 request line"));
    };
    if !target.starts_with('/')
        || target.contains("//")
        || target.contains("..")
        || target.contains('#')
    {
        return Err((400, "the request target is not a plain path"));
    }
    let mut headers = Vec::new();
    loop {
        let line = read_line(reader)?;
        if line.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err((431, "too many header lines"));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err((400, "a header line has no colon"));
        };
        if name.is_empty()
            || !name.bytes().all(is_token_byte)
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() && byte != b'\t')
        {
            return Err((400, "a header line is malformed"));
        }
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    Ok(Request {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
    })
}

/// An HTTP token character (RFC 9110).
const fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Reads a request's body, framed by `Content-Length` or chunked, never
/// both, within [`MAX_REQUEST_BODY_BYTES`] and the run's budget: `share`
/// takes each byte before it's allocated.
fn read_body(
    reader: &mut impl std::io::BufRead,
    request: &Request,
    share: &mut Share<'_>,
) -> Result<Vec<u8>, Refusal> {
    let length = request
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .count();
    let chunked = request.header("transfer-encoding");
    match (length, chunked) {
        (0, None) => Ok(Vec::new()),
        (1, None) => {
            let length: usize = request
                .header("content-length")
                .and_then(|value| value.parse().ok())
                .ok_or((400, "the content length is not a number"))?;
            if length > MAX_REQUEST_BODY_BYTES {
                return Err((413, "the request body is past its bound"));
            }
            share.grow(length)?;
            let mut body = vec![0; length];
            reader
                .read_exact(&mut body)
                .map_err(|_| (400, "the request body ended early"))?;
            Ok(body)
        }
        (0, Some(coding)) if coding.eq_ignore_ascii_case("chunked") => read_chunked(reader, share),
        _ => Err((400, "the request body's framing is ambiguous")),
    }
}

/// Reads a chunked body, within [`MAX_REQUEST_BODY_BYTES`] and `share`.
fn read_chunked(
    reader: &mut impl std::io::BufRead,
    share: &mut Share<'_>,
) -> Result<Vec<u8>, Refusal> {
    let mut body = Vec::new();
    loop {
        let line = read_line(reader)?;
        let size = line.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size, 16)
            .map_err(|_| (400, "a chunk size is not hexadecimal"))?;
        if size == 0 {
            // Trailers are read and dropped; the blank line ends the body.
            while !read_line(reader)?.is_empty() {}
            return Ok(body);
        }
        // Checked: a chunk size near the largest number must not wrap
        // around to a small one.
        let total = body
            .len()
            .checked_add(size)
            .filter(|total| *total <= MAX_REQUEST_BODY_BYTES)
            .ok_or((413, "the request body is past its bound"))?;
        share.grow(size)?;
        let start = body.len();
        body.resize(total, 0);
        let chunk = body
            .get_mut(start..)
            .ok_or((400, "a chunk could not be read"))?;
        reader
            .read_exact(chunk)
            .map_err(|_| (400, "a chunk ended early"))?;
        if !read_line(reader)?.is_empty() {
            return Err((400, "a chunk did not end in CRLF"));
        }
    }
}

/// Headers never passed on: the hop's own, the host, and either key
/// header (the relay adds its own).
const DROPPED: [&str; 14] = [
    "host",
    "authorization",
    "x-api-key",
    "connection",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "expect",
    // The relay asks for an uncompressed answer itself, so it can be
    // scrubbed for the vendor key.
    "accept-encoding",
];

/// The head of the request the vendor receives, for a body of `length`
/// bytes sent after it: the cell's head, with the vendor key in place of
/// the surrogate, the vendor's host, its own framing, and a closed
/// connection.
fn upstream_head(
    request: &Request,
    length: usize,
    vendor: &Vendor,
    key: &str,
) -> Zeroizing<Vec<u8>> {
    let host = vendor
        .destination
        .strip_suffix(":443")
        .unwrap_or(&vendor.destination);
    let length = length.to_string();
    let mut parts: Vec<&str> = vec![
        request.method.as_str(),
        " ",
        request.target.as_str(),
        " HTTP/1.1\r\nHost: ",
        host,
        "\r\n",
    ];
    for (name, value) in &request.headers {
        if !DROPPED
            .iter()
            .any(|dropped| name.eq_ignore_ascii_case(dropped))
        {
            parts.extend([name.as_str(), ": ", value.as_str(), "\r\n"]);
        }
    }
    let wire = vendor.wire;
    parts.extend([
        wire.key_header(),
        ": ",
        wire.key_prefix(),
        key,
        "\r\nAccept-Encoding: identity\r\nContent-Length: ",
        length.as_str(),
        "\r\nConnection: close\r\n\r\n",
    ]);
    // One allocation at the exact size: the key is written once, into a
    // buffer wiped when dropped, and no buffer it outgrew is left behind.
    let mut head = Zeroizing::new(Vec::with_capacity(
        parts.iter().map(|part| part.len()).sum(),
    ));
    for part in parts {
        head.extend_from_slice(part.as_bytes());
    }
    head
}

/// Passes the vendor's answer back as it arrives: its head with the
/// connection marked closed, then its body, within [`MAX_RESPONSE_BYTES`].
///
/// The vendor key is scrubbed from all of it (see
/// [`hatchling_egress::scrub`]): from each header line, and from the body
/// as it streams, through any chunked framing, so a vendor that echoes
/// the key never hands it to the cell. An answer the scrub can't read,
/// compressed or in another transfer coding, is refused with a 502.
/// `tap` reads the answer's status and its body as passed on. Whether the
/// key was anywhere in the answer.
fn stream_back(
    upstream: &mut impl Read,
    client: &mut Sink<'_>,
    key: &[u8],
    tap: &mut Tap<'_>,
) -> std::io::Result<bool> {
    let mut reader = BufReader::new(upstream);
    let mut head = Vec::new();
    let mut status = final_status(&mut reader)?;
    let mut found = scrub_text(&mut status, key);
    tap.status(&status);
    head.extend_from_slice(status.as_bytes());
    head.extend_from_slice(b"\r\n");
    let mut chunked = false;
    for _ in 0..=MAX_HEADERS {
        let mut line =
            read_line(&mut reader).map_err(|_| std::io::Error::other("no header line"))?;
        if line.is_empty() {
            head.extend_from_slice(b"Connection: close\r\n\r\n");
            client.write_all(&head)?;
            let mut body = reader.take(MAX_RESPONSE_BYTES);
            let streamed = if chunked {
                stream_chunked(&mut body, client, key, tap)
            } else {
                stream_raw(&mut body, client, key, tap)
            };
            // At its bound, what's past it was never read: cut, not whole.
            if body.limit() == 0 {
                tap.read_whole = false;
            }
            let echoed = streamed?;
            client.flush()?;
            return Ok(found || echoed);
        }
        let (name, value) = line
            .split_once(':')
            .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
            .unwrap_or_default();
        let unreadable = (name == "content-encoding" && !is_identity(&value))
            || (name == "transfer-encoding" && !value.eq_ignore_ascii_case("chunked"));
        if unreadable {
            let _ = answer(
                client.client,
                502,
                "the vendor's answer is encoded so it can't be checked for its key",
            );
            return Err(std::io::Error::other("an answer the scrub can't read"));
        }
        chunked |= name == "transfer-encoding";
        if !["connection", "keep-alive"].contains(&name.as_str()) {
            found |= scrub_text(&mut line, key);
            head.extend_from_slice(line.as_bytes());
            head.extend_from_slice(b"\r\n");
        }
    }
    Err(std::io::Error::other("too many header lines"))
}

/// The size of each read of an answer's body.
const PIECE: usize = 8192;

/// Passes on a body read to its end, scrubbed for `key` as it goes, and
/// fed to `tap`. Whether the key was in it.
fn stream_raw(
    body: &mut impl Read,
    client: &mut Sink<'_>,
    key: &[u8],
    tap: &mut Tap<'_>,
) -> std::io::Result<bool> {
    let mut scrubber = Scrubber::new(key);
    let mut piece = [0_u8; PIECE];
    loop {
        let read = match body.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => read,
            // retry-unbounded: an answer goes on for as long as the vendor sends it.
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let passed = scrubber.push(piece.get(..read).unwrap_or_default());
        tap.feed(&passed);
        client.write_all(&passed)?;
    }
    tap.read_whole = true;
    let found = scrubber.found();
    let passed = scrubber.finish();
    tap.feed(&passed);
    client.write_all(&passed)?;
    Ok(found)
}

/// Passes on a chunked body: decoded as it arrives, scrubbed for `key`,
/// and chunked again. A key the vendor split across chunks is put back
/// together before the scrub, as the client would put it together.
/// Trailers are dropped. What's passed on is fed to `tap`, without its
/// framing. Whether the key was in it.
fn stream_chunked(
    body: &mut impl Read,
    client: &mut Sink<'_>,
    key: &[u8],
    tap: &mut Tap<'_>,
) -> std::io::Result<bool> {
    fn chunk(client: &mut Sink<'_>, data: &[u8]) -> std::io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        client.write_all(format!("{:x}\r\n", data.len()).as_bytes())?;
        client.write_all(data)?;
        client.write_all(b"\r\n")
    }
    let framing = |_| std::io::Error::other("the answer's chunked framing is broken");
    let mut reader = BufReader::new(body);
    let mut scrubber = Scrubber::new(key);
    let mut piece = [0_u8; PIECE];
    loop {
        let line = read_line(&mut reader).map_err(framing)?;
        let size = line.split(';').next().unwrap_or_default().trim();
        let size = u64::from_str_radix(size, 16)
            .map_err(|_| std::io::Error::other("a chunk size is not hexadecimal"))?;
        if size == 0 {
            break;
        }
        let mut data = (&mut reader).take(size);
        let mut left = size;
        while left > 0 {
            let read = match data.read(&mut piece) {
                Ok(0) => return Err(std::io::Error::other("the answer ended inside a chunk")),
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            left = left.saturating_sub(u64::try_from(read).unwrap_or(u64::MAX));
            let passed = scrubber.push(piece.get(..read).unwrap_or_default());
            tap.feed(&passed);
            chunk(client, &passed)?;
        }
        if !read_line(&mut reader).map_err(framing)?.is_empty() {
            return Err(std::io::Error::other(
                "a chunk doesn't end where its size says",
            ));
        }
    }
    // Trailers could carry anything; they aren't passed on.
    for _ in 0..=MAX_HEADERS {
        if read_line(&mut reader).map_err(framing)?.is_empty() {
            tap.read_whole = true;
            let found = scrubber.found();
            let passed = scrubber.finish();
            tap.feed(&passed);
            chunk(client, &passed)?;
            client.write_all(b"0\r\n\r\n")?;
            return Ok(found);
        }
    }
    Err(std::io::Error::other("too many trailer lines"))
}

/// Answers locally with `status` and a JSON error naming `reason`.
fn answer(client: &TcpStream, status: u16, reason: &str) -> std::io::Result<()> {
    let body =
        serde_json::json!({"error": {"type": "hatchling_relay", "message": reason}}).to_string();
    let text = match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        _ => "Service Unavailable",
    };
    // Held back until calls in flight end: asked again after a wait.
    let retry = if status == 429 {
        format!("Retry-After: {}\r\n", RETRY_AFTER.as_secs())
    } else {
        String::new()
    };
    let mut client = client;
    client.write_all(
        format!(
            "HTTP/1.1 {status} {text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{retry}Connection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )?;
    client.flush()
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the egress authority's tests share the test meter"
)]
pub(crate) mod tests {
    use std::io::Cursor;
    use std::os::fd::AsFd as _;
    use std::sync::mpsc;

    use super::*;

    const SOON: Duration = Duration::from_secs(5);

    /// The run's budget of a tap that keeps nothing.
    static NOWHERE: AtomicUsize = AtomicUsize::new(0);

    fn back(upstream: &mut impl Read, client: &TcpStream, key: &[u8]) -> std::io::Result<bool> {
        let mut sink = Sink::new(client, false);
        stream_back(upstream, &mut sink, key, &mut Tap::new(false, &NOWHERE))
    }

    fn raw(body: &mut impl Read, client: &TcpStream, key: &[u8]) -> std::io::Result<bool> {
        let mut sink = Sink::new(client, false);
        stream_raw(body, &mut sink, key, &mut Tap::new(false, &NOWHERE))
    }

    fn chunked(body: &mut impl Read, client: &TcpStream, key: &[u8]) -> std::io::Result<bool> {
        let mut sink = Sink::new(client, false);
        stream_chunked(body, &mut sink, key, &mut Tap::new(false, &NOWHERE))
    }

    /// Both ends of a loopback TCP connection: (client, server).
    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        (client, server)
    }

    fn request(method: &str, target: &str, headers: &[(&str, &str)]) -> Request {
        Request {
            method: method.to_owned(),
            target: target.to_owned(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        }
    }

    fn reader(bytes: &[u8]) -> BufReader<Cursor<Vec<u8>>> {
        BufReader::new(Cursor::new(bytes.to_vec()))
    }

    /// A plain local vendor that answers each connection with `answer`
    /// and reports every request it got, whole.
    pub(crate) fn mock_vendor(answer: &'static [u8]) -> (u16, mpsc::Receiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                // Bounded: a request that never comes whole (an empty one
                // from a broken relay) is answered anyway, and fails the
                // test's assertions instead of stalling it.
                stream.set_read_timeout(Some(SOON)).unwrap();
                let mut got = BufReader::new(stream.try_clone().unwrap());
                let mut head = Vec::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    if got.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("Content-Length: ") {
                        length = value.trim().parse().unwrap();
                    }
                    head.extend_from_slice(line.as_bytes());
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                got.read_exact(&mut body).unwrap();
                head.extend_from_slice(&body);
                let _ = tx.send(head);
                stream.write_all(answer).unwrap();
            }
        });
        (port, rx)
    }

    pub(crate) fn vendor(wire: Wire, port: u16) -> Vendor {
        let destination = format!("localhost:{port}");
        Vendor {
            wire,
            allowlist: Arc::new(Allowlist::parse(&format!("local:{destination}")).unwrap()),
            destination,
            tls: TlsClient::bundled().unwrap(),
        }
    }

    /// A run's keys never show in its `Debug`, as [`Zeroizing`]'s would.
    #[test]
    fn a_runs_debug_shows_neither_key() {
        let context = context(vendor(Wire::Anthropic, 1));
        let shown = format!("{context:?}");
        for (what, key) in [("surrogate", &*context.surrogate), ("key", &*context.key)] {
            assert!(!shown.contains(key.as_str()), "the {what} showed");
        }
        assert!(shown.contains("[redacted]"));
    }

    fn context(vendor: Vendor) -> Context {
        metered(vendor, Arc::new(Counting::default()))
    }

    /// A run's context, its calls held and kept by `meter`.
    fn metered(vendor: Vendor, meter: Arc<dyn Meter>) -> Context {
        Context::new(
            vendor,
            Zeroizing::new(String::from("sk-ant-hatchling-cell")),
            Zeroizing::new(String::from("real-vendor-key")),
            meter,
        )
    }

    /// A meter that refuses with `refusing`, when it's some, held back by
    /// calls in flight when `in_flight`; that gives each call it lets go
    /// the ticket of its ask, counting from 1; and that keeps each call as
    /// its ledger line, and each ticket ended, with its estimate's tokens,
    /// and each verdict it's told.
    #[derive(Default)]
    pub(crate) struct Counting {
        pub(crate) refusing: Option<String>,
        pub(crate) in_flight: bool,
        pub(crate) unchecked: bool,
        pub(crate) asked: AtomicU32,
        pub(crate) kept: Mutex<Vec<String>>,
        pub(crate) ended: Mutex<Vec<u64>>,
        pub(crate) estimates: Mutex<Vec<(Option<u64>, Option<u64>)>>,
        pub(crate) decided: Mutex<Vec<EgressVerdict>>,
    }

    impl Meter for Counting {
        fn allows(&self, estimate: &usage::Call) -> Result<u64, usage::Refused> {
            let asked = self.asked.fetch_add(1, Ordering::SeqCst);
            let line = serde_json::to_value(estimate).unwrap();
            self.estimates.lock().unwrap().push((
                line.get("in").and_then(serde_json::Value::as_u64),
                line.get("out").and_then(serde_json::Value::as_u64),
            ));
            self.refusing.clone().map_or_else(
                || Ok(u64::from(asked) + 1),
                |told| {
                    Err(usage::Refused {
                        told,
                        in_flight: self.in_flight,
                        unchecked: self.unchecked,
                    })
                },
            )
        }

        fn ended(&self, ticket: u64, call: Option<usage::Call>) {
            self.ended.lock().unwrap().push(ticket);
            if let Some(call) = call {
                self.kept
                    .lock()
                    .unwrap()
                    .push(serde_json::to_string(&call).unwrap());
            }
        }

        fn decided(&self, verdict: EgressVerdict) {
            self.decided.lock().unwrap().push(verdict);
        }
    }

    /// Sends `bytes` as the client of a connection `relay_one` serves;
    /// whether it forwarded, and what the client got back.
    fn relay_once(context: &Context, bytes: &[u8]) -> (bool, String) {
        let (mut client, server) = pair();
        client.set_read_timeout(Some(SOON)).unwrap();
        client.write_all(bytes).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let forwarded = relay_one(&server, context);
        assert_eq!(server.read_timeout().unwrap(), Some(IO_TIMEOUT));
        drop(server);
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        (forwarded, answer)
    }

    /// A client that sends nothing is given up on at its wait, and
    /// nothing is forwarded (#1226). Milliseconds stand for its 5 minutes.
    #[test]
    fn a_quiet_client_is_given_up_on_at_its_wait() {
        assert_eq!(IO_TIMEOUT, Duration::from_secs(300));
        let context = context(vendor(Wire::Anthropic, 1));
        let (client, server) = pair();
        // Quiet for 3 s, then gone: a wait ignored fails, never hangs.
        let quiet = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            drop(client);
        });
        let started = Instant::now();
        assert!(!relay_one_within(
            &server,
            &context,
            Duration::from_millis(300)
        ));
        // A socket's wait counts in the kernel's ticks, and can end a little early.
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(started.elapsed() < Duration::from_secs(3), "at its wait");
        assert_eq!(
            server.read_timeout().unwrap(),
            Some(Duration::from_millis(300))
        );
        quiet.join().unwrap();
    }

    #[test]
    fn the_bounds_are_16_kib_lines_32_mib_requests_and_64_mib_answers() {
        assert_eq!(MAX_LINE_BYTES, 16 << 10);
        assert_eq!(MAX_REQUEST_BODY_BYTES, 32 << 20);
        assert_eq!(MAX_RESPONSE_BYTES, 64 << 20);
        assert_eq!(MAX_HELD_BYTES, 64 << 20);
    }

    #[test]
    fn a_runs_connections_hold_at_most_its_budget_between_them() {
        let held = AtomicUsize::new(0);
        let mut first = Share::new(&held);
        first.grow(MAX_HELD_BYTES - 10).unwrap();
        let mut second = Share::new(&held);
        second.grow(4).unwrap();
        second.grow(6).unwrap();
        // Exactly the budget is held; past it is refused, taking nothing.
        assert_eq!(held.load(Ordering::SeqCst), MAX_HELD_BYTES);
        let refused = (503, "the run's requests hold too much at once");
        assert_eq!(second.grow(1).unwrap_err(), refused);
        assert_eq!(second.grow(usize::MAX).unwrap_err(), refused);
        assert_eq!(held.load(Ordering::SeqCst), MAX_HELD_BYTES);
        // Each share gives back what it took, and no more.
        drop(first);
        assert_eq!(held.load(Ordering::SeqCst), 10);
        drop(second);
        assert_eq!(held.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_body_the_runs_budget_cannot_hold_is_refused_before_it_is_read() {
        let held = AtomicUsize::new(MAX_HELD_BYTES - 2);
        let mut share = Share::new(&held);
        let length = |length: &'static str| request("POST", "/", &[("Content-Length", length)]);
        let refused = (503, "the run's requests hold too much at once");
        assert_eq!(
            read_body(&mut reader(b"abc"), &length("3"), &mut share).unwrap_err(),
            refused
        );
        assert_eq!(
            read_body(&mut reader(b"ab"), &length("2"), &mut share).unwrap(),
            b"ab"
        );
        assert_eq!(held.load(Ordering::SeqCst), MAX_HELD_BYTES);
        drop(share);
        assert_eq!(held.load(Ordering::SeqCst), MAX_HELD_BYTES - 2);
        // A chunked body takes its share chunk by chunk.
        let mut share = Share::new(&held);
        assert_eq!(
            read_chunked(&mut reader(b"1\r\na\r\n2\r\nbc\r\n0\r\n\r\n"), &mut share).unwrap_err(),
            refused
        );
        assert_eq!(held.load(Ordering::SeqCst), MAX_HELD_BYTES - 1);
        drop(share);
        assert_eq!(held.load(Ordering::SeqCst), MAX_HELD_BYTES - 2);
    }

    #[test]
    fn the_relay_refuses_what_the_runs_budget_cannot_hold_and_frees_what_it_forwarded() {
        let sent = b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\
                     Content-Length: 2\r\n\r\n{}";
        let full = context(vendor(Wire::Anthropic, 1));
        full.held.store(MAX_HELD_BYTES, Ordering::SeqCst);
        let (forwarded, answer) = relay_once(&full, sent);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
        assert_eq!(full.held.load(Ordering::SeqCst), MAX_HELD_BYTES);
        let (port, got) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let open = context(vendor(Wire::Anthropic, port));
        let (forwarded, answer) = relay_once(&open, sent);
        assert!(forwarded, "{answer}");
        assert!(got.recv().unwrap().ends_with(b"\r\n\r\n{}"));
        assert_eq!(open.held.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_connection_gives_its_place_back_however_its_thread_ends() {
        let context = Arc::new(context(vendor(Wire::Anthropic, 1)));
        context.live.fetch_add(2, Ordering::SeqCst);
        let live = Live(Arc::clone(&context));
        drop(live);
        assert_eq!(context.live.load(Ordering::SeqCst), 1);
        let live = Live(Arc::clone(&context));
        let ended = std::thread::spawn(move || {
            let _live = live;
            std::panic::resume_unwind(Box::new("the connection's thread broke"));
        })
        .join();
        assert!(ended.is_err());
        assert_eq!(context.live.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn each_wire_names_its_own_key_header_and_value() {
        assert_eq!(Wire::Anthropic.key_header(), "x-api-key");
        assert_eq!(Wire::OpenAi.key_header(), "authorization");
        assert_eq!(Wire::Anthropic.key_value("k").as_str(), "k");
        assert_eq!(Wire::OpenAi.key_value("k").as_str(), "Bearer k");
        assert_eq!(Wire::Anthropic.key_prefix(), "");
        assert_eq!(Wire::OpenAi.key_prefix(), "Bearer ");
    }

    #[test]
    fn each_wire_allows_only_its_apis_calls() {
        let anthropic = Wire::Anthropic;
        assert!(anthropic.allows("POST", "/v1/messages"));
        assert!(anthropic.allows("POST", "/v1/messages?beta=true"));
        assert!(anthropic.allows("POST", "/v1/messages/count_tokens"));
        assert!(!anthropic.allows("GET", "/v1/messages"));
        assert!(!anthropic.allows("POST", "/v1/messages?beta=false"));
        assert!(!anthropic.allows("POST", "/v1/responses"));
        let openai = Wire::OpenAi;
        assert!(openai.allows("POST", "/v1/responses"));
        assert!(!openai.allows("POST", "/v1/responses?x=1"));
        assert!(openai.allows("GET", "/v1/models"));
        assert!(openai.allows("GET", "/v1/models?client_version=0.162.0"));
        assert!(!openai.allows("GET", "/v1/models?a=%2F"));
        assert!(!openai.allows("POST", "/v1/models"));
        assert!(!openai.allows("GET", "/v1/responses"));
        assert!(!openai.allows("POST", "/v1/messages"));
    }

    #[test]
    fn a_plain_query_is_letters_digits_and_five_marks() {
        assert!(plain_query(""));
        assert!(plain_query("a=1&b=c.d_e-f"));
        for bad in ["a b", "a=%2F", "a/b", "a?b", "a+b", "\u{e9}"] {
            assert!(!plain_query(bad), "{bad}");
        }
    }

    #[test]
    fn a_header_counts_only_when_present_exactly_once() {
        let once = request("POST", "/", &[("X-Api-Key", "k"), ("a", "1")]);
        assert_eq!(once.header("x-api-key"), Some("k"));
        assert_eq!(once.header("missing"), None);
        let twice = request("POST", "/", &[("x-api-key", "k"), ("X-API-KEY", "j")]);
        assert_eq!(twice.header("x-api-key"), None);
    }

    #[test]
    fn a_line_ends_in_crlf_within_its_bound() {
        assert_eq!(read_line(&mut reader(b"abc\r\nrest")).unwrap(), "abc");
        assert_eq!(read_line(&mut reader(b"\r\n")).unwrap(), "");
        for bad in [&b""[..], b"abc\n", b"abc", b"a\xff\r\n"] {
            assert_eq!(read_line(&mut reader(bad)).unwrap_err().0, 400);
        }
        // The bound counts the line ending: MAX_LINE_BYTES - 1 bytes and
        // CRLF fit, one more does not.
        let mut fits = vec![b'a'; MAX_LINE_BYTES - 1];
        fits.extend_from_slice(b"\r\n");
        assert_eq!(
            read_line(&mut reader(&fits)).unwrap().len(),
            MAX_LINE_BYTES - 1
        );
        let mut over = vec![b'a'; MAX_LINE_BYTES];
        over.extend_from_slice(b"\r\n");
        assert_eq!(
            read_line(&mut reader(&over)).unwrap_err(),
            (400, "a request line must end in CRLF within its bound")
        );
    }

    #[test]
    fn a_token_is_letters_digits_and_rfc_9110s_marks() {
        for byte in b"aZ09!#$%&'*+-.^_`|~" {
            assert!(is_token_byte(*byte), "{}", char::from(*byte));
        }
        for byte in b" :\"(),/;<=>?@[\\]{}\t\x7f\x80" {
            assert!(!is_token_byte(*byte), "{byte:#x}");
        }
    }

    #[test]
    fn a_request_head_is_one_plain_http_11_line_and_well_formed_headers() {
        let head = read_request(&mut reader(
            b"POST /v1/messages HTTP/1.1\r\nX-Api-Key:  k \r\nTab: a\tb\r\n\r\nbody",
        ))
        .unwrap();
        assert_eq!(head.method, "POST");
        assert_eq!(head.target, "/v1/messages");
        assert_eq!(
            head.headers,
            vec![
                (String::from("X-Api-Key"), String::from("k")),
                (String::from("Tab"), String::from("a\tb")),
            ]
        );
        for (bad, status) in [
            (&b"POST /v1/messages HTTP/1.0\r\n\r\n"[..], 400),
            (b"POST /v1/messages\r\n\r\n", 400),
            (b"POST /v1/messages HTTP/1.1 x\r\n\r\n", 400),
            (b"POST v1/messages HTTP/1.1\r\n\r\n", 400),
            (b"POST //v1 HTTP/1.1\r\n\r\n", 400),
            (b"POST /v1/../x HTTP/1.1\r\n\r\n", 400),
            (b"POST /v1#x HTTP/1.1\r\n\r\n", 400),
            (b"POST / HTTP/1.1\r\nno colon\r\n\r\n", 400),
            (b"POST / HTTP/1.1\r\n: empty\r\n\r\n", 400),
            (b"POST / HTTP/1.1\r\nbad name: x\r\n\r\n", 400),
            (b"POST / HTTP/1.1\r\nx: a\x01b\r\n\r\n", 400),
            (b"POST / HTTP/1.1\r\nx: unended", 400),
        ] {
            assert_eq!(
                read_request(&mut reader(bad)).unwrap_err().0,
                status,
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn a_request_head_holds_at_most_its_header_bound() {
        let head = |count: usize| {
            let mut bytes = b"POST / HTTP/1.1\r\n".to_vec();
            for index in 0..count {
                bytes.extend_from_slice(format!("h{index}: v\r\n").as_bytes());
            }
            bytes.extend_from_slice(b"\r\n");
            read_request(&mut reader(&bytes))
        };
        assert_eq!(head(MAX_HEADERS).unwrap().headers.len(), MAX_HEADERS);
        assert_eq!(
            head(MAX_HEADERS + 1).unwrap_err(),
            (431, "too many header lines")
        );
    }

    #[test]
    fn a_body_is_framed_one_way_within_its_bound() {
        let post = |headers: &[(&str, &str)], bytes: &[u8]| {
            read_body(
                &mut reader(bytes),
                &request("POST", "/", headers),
                &mut Share::new(&AtomicUsize::new(0)),
            )
        };
        assert_eq!(post(&[], b"ignored").unwrap(), b"");
        assert_eq!(post(&[("Content-Length", "3")], b"abcd").unwrap(), b"abc");
        assert_eq!(
            post(&[("transfer-encoding", "Chunked")], b"2\r\nab\r\n0\r\n\r\n").unwrap(),
            b"ab"
        );
        assert_eq!(post(&[("Content-Length", "x")], b"").unwrap_err().0, 400);
        assert_eq!(
            post(&[("Content-Length", "3")], b"ab").unwrap_err(),
            (400, "the request body ended early")
        );
        let over = (MAX_REQUEST_BODY_BYTES + 1).to_string();
        assert_eq!(
            post(&[("Content-Length", over.as_str())], b"").unwrap_err(),
            (413, "the request body is past its bound")
        );
        // Exactly the bound is read, not refused (it ends early here).
        let bound = MAX_REQUEST_BODY_BYTES.to_string();
        assert_eq!(
            post(&[("Content-Length", bound.as_str())], b"").unwrap_err(),
            (400, "the request body ended early")
        );
        let ambiguous = (400, "the request body's framing is ambiguous");
        for headers in [
            &[("Content-Length", "1"), ("Transfer-Encoding", "chunked")][..],
            &[("Content-Length", "1"), ("content-length", "1")],
            &[("Transfer-Encoding", "gzip")],
        ] {
            assert_eq!(post(headers, b"x").unwrap_err(), ambiguous, "{headers:?}");
        }
    }

    #[test]
    fn a_chunked_body_is_read_whole_within_its_bound() {
        let chunked =
            |bytes: &[u8]| read_chunked(&mut reader(bytes), &mut Share::new(&AtomicUsize::new(0)));
        assert_eq!(
            chunked(b"3;ext=1\r\nabc\r\nA\r\n0123456789\r\n0\r\nTrailer: x\r\n\r\n").unwrap(),
            b"abc0123456789"
        );
        assert_eq!(
            chunked(b"zz\r\n").unwrap_err(),
            (400, "a chunk size is not hexadecimal")
        );
        assert_eq!(
            chunked(b"3\r\nabcX\r\n").unwrap_err(),
            (400, "a chunk did not end in CRLF")
        );
        assert_eq!(
            chunked(b"3\r\nab").unwrap_err(),
            (400, "a chunk ended early")
        );
        // The bound is on the whole body: past it is refused before any
        // byte of the chunk is read; exactly at it, the chunk is read.
        let over = format!("1\r\na\r\n{MAX_REQUEST_BODY_BYTES:x}\r\n");
        assert_eq!(
            chunked(over.as_bytes()).unwrap_err(),
            (413, "the request body is past its bound")
        );
        let at = format!("1\r\na\r\n{:x}\r\n", MAX_REQUEST_BODY_BYTES - 1);
        assert_eq!(
            chunked(at.as_bytes()).unwrap_err(),
            (400, "a chunk ended early")
        );
        // A size so large the running total would wrap is refused too.
        let wraps = format!("1\r\na\r\n{:x}\r\n", usize::MAX);
        assert_eq!(
            chunked(wraps.as_bytes()).unwrap_err(),
            (413, "the request body is past its bound")
        );
    }

    #[test]
    fn the_vendor_gets_the_key_its_host_and_fresh_framing_and_nothing_hop_by_hop() {
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("anthropic-version", "1"),
        ];
        for dropped in DROPPED {
            headers.push((dropped, "drop me"));
        }
        headers.push(("X-API-KEY", "drop me too"));
        let head = request("POST", "/v1/messages?beta=true", &headers);
        let mut anthropic = vendor(Wire::Anthropic, 443);
        anthropic.destination = String::from("api.anthropic.com:443");
        let bytes = upstream_head(&head, 2, &anthropic, "real");
        assert_eq!(
            String::from_utf8(bytes.to_vec()).unwrap(),
            "POST /v1/messages?beta=true HTTP/1.1\r\nHost: api.anthropic.com\r\n\
             Content-Type: application/json\r\nanthropic-version: 1\r\n\
             x-api-key: real\r\nAccept-Encoding: identity\r\nContent-Length: 2\r\nConnection: close\r\n\r\n"
        );
        let openai = vendor(Wire::OpenAi, 8443);
        let bytes = upstream_head(&request("GET", "/v1/models", &[]), 0, &openai, "real");
        assert_eq!(
            String::from_utf8(bytes.to_vec()).unwrap(),
            "GET /v1/models HTTP/1.1\r\nHost: localhost:8443\r\n\
             authorization: Bearer real\r\nAccept-Encoding: identity\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        // Allocated once, at its exact size: never grown, so no copy of the
        // key was left behind in a buffer it outgrew.
        assert_eq!(bytes.capacity(), bytes.len());
    }

    #[test]
    fn the_answer_streams_back_with_the_connection_marked_closed() {
        let (mut client, server) = pair();
        let mut upstream = Cursor::new(
            b"HTTP/1.1 200 OK\r\nConnection: keep-alive\r\nKeep-Alive: 5\r\nX-A: 1\r\n\r\nbody"
                .to_vec(),
        );
        back(&mut upstream, &server, b"real-vendor-key").unwrap();
        drop(server);
        let mut got = String::new();
        client.read_to_string(&mut got).unwrap();
        assert_eq!(
            got,
            "HTTP/1.1 200 OK\r\nX-A: 1\r\nConnection: close\r\n\r\nbody"
        );
        let (_client, server) = pair();
        assert!(back(&mut Cursor::new(b"".to_vec()), &server, b"k").is_err());
        assert!(
            back(
                &mut Cursor::new(b"HTTP/1.1 200 OK\r\nX: 1".to_vec()),
                &server,
                b"k"
            )
            .is_err()
        );
    }

    /// A body that reads as `steps`, in order, then ends. A step longer
    /// than the reader's buffer is read in parts.
    struct Scripted(std::collections::VecDeque<std::io::Result<Vec<u8>>>);

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(step) = self.0.pop_front() else {
                return Ok(0);
            };
            let bytes = step?;
            let (now, later) = bytes.split_at(bytes.len().min(buf.len()));
            buf.get_mut(..now.len()).unwrap().copy_from_slice(now);
            if !later.is_empty() {
                self.0.push_front(Ok(later.to_vec()));
            }
            Ok(now.len())
        }
    }

    fn interrupted() -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
    }

    fn failed() -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::other("the vendor hung up"))
    }

    /// The answer a client receives from `stream_back`, for an upstream
    /// that sends `bytes`, with `key` as the vendor key.
    fn streamed(bytes: &[u8], key: &[u8]) -> (std::io::Result<bool>, Vec<u8>) {
        let (mut client, server) = pair();
        let result = back(&mut Cursor::new(bytes.to_vec()), &server, key);
        drop(server);
        let mut got = Vec::new();
        client.read_to_end(&mut got).unwrap();
        (result, got)
    }

    /// A chunked body, decoded: what the client would put together.
    fn unchunked(mut body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let line_end = body.windows(2).position(|pair| pair == b"\r\n").unwrap();
            let (size, rest) = body.split_at(line_end);
            let size = usize::from_str_radix(std::str::from_utf8(size).unwrap(), 16).unwrap();
            let rest = rest.get(2..).unwrap();
            if size == 0 {
                assert_eq!(rest, b"\r\n", "the last chunk ends the body");
                return out;
            }
            let (data, rest) = rest.split_at(size);
            out.extend_from_slice(data);
            assert!(
                rest.starts_with(b"\r\n"),
                "each chunk ends where its size says"
            );
            body = rest.get(2..).unwrap();
        }
    }

    #[test]
    fn a_body_streams_scrubbed_and_says_whether_the_key_was_in_it() {
        let raw = |steps: Vec<std::io::Result<Vec<u8>>>| {
            let (mut client, server) = pair();
            let found = raw(&mut Scripted(steps.into()), &server, b"key");
            drop(server);
            let mut got = Vec::new();
            client.read_to_end(&mut got).unwrap();
            (found.ok(), got)
        };
        // An interrupted read is retried, and a key split around it is found.
        assert_eq!(
            raw(vec![
                Ok(b"a k".to_vec()),
                interrupted(),
                Ok(b"ey b".to_vec())
            ]),
            (Some(true), b"a *** b".to_vec())
        );
        assert_eq!(
            raw(vec![Ok(b"clean".to_vec())]),
            (Some(false), b"clean".to_vec())
        );
        // A failed read ends the stream, even if the vendor sends more.
        assert_eq!(
            raw(vec![Ok(b"a".to_vec()), failed(), Ok(b"b".to_vec())]).0,
            None
        );

        let chunked = |steps: Vec<std::io::Result<Vec<u8>>>| {
            let (mut client, server) = pair();
            let found = chunked(&mut Scripted(steps.into()), &server, b"key");
            drop(server);
            let mut got = Vec::new();
            client.read_to_end(&mut got).unwrap();
            (found.ok(), got)
        };
        let (found, got) = chunked(vec![
            Ok(b"3\r\na ".to_vec()),
            interrupted(),
            Ok(b"k\r\n2\r\ney\r\n0\r\n\r\n".to_vec()),
        ]);
        assert_eq!(found, Some(true));
        assert_eq!(unchunked(&got), b"a ***".to_vec());
        let (found, got) = chunked(vec![Ok(b"3\r\nabc\r\n0\r\n\r\n".to_vec())]);
        assert_eq!(found, Some(false));
        assert_eq!(unchunked(&got), b"abc".to_vec());
        assert_eq!(
            chunked(vec![
                Ok(b"3\r\na".to_vec()),
                failed(),
                Ok(b"bc\r\n0\r\n\r\n".to_vec())
            ])
            .0,
            None
        );
    }

    #[test]
    fn stream_back_says_whether_the_key_was_anywhere_in_the_answer() {
        for (answer, echoed) in [
            (
                &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"[..],
                false,
            ),
            (
                &b"HTTP/1.1 401 real-vendor-key\r\nContent-Length: 2\r\n\r\nok"[..],
                true,
            ),
            (
                &b"HTTP/1.1 200 OK\r\nX-Echo: real-vendor-key\r\nContent-Length: 2\r\n\r\nok"[..],
                true,
            ),
            (
                &b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\nreal-vendor-key"[..],
                true,
            ),
        ] {
            let (result, _) = streamed(answer, b"real-vendor-key");
            assert_eq!(
                result.unwrap(),
                echoed,
                "{}",
                String::from_utf8_lossy(answer)
            );
        }
    }

    #[test]
    fn the_vendor_key_is_scrubbed_from_the_head_and_a_plain_body() {
        let (result, got) = streamed(
            b"HTTP/1.1 401 real-vendor-key\r\nX-Echo: key=real-vendor-key\r\nContent-Length: 30\r\n\r\nreal-vendor-keyreal-vendor-key",
            b"real-vendor-key",
        );
        result.unwrap();
        assert_eq!(
            String::from_utf8(got).unwrap(),
            "HTTP/1.1 401 ***************\r\nX-Echo: key=***************\r\nContent-Length: 30\r\n\
             Connection: close\r\n\r\n******************************"
        );
    }

    #[test]
    fn a_key_split_across_chunks_is_put_together_and_scrubbed() {
        // "real-" and "vendor-key" in two chunks, a chunk extension, and a
        // trailer that is dropped.
        let (result, got) = streamed(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
              6;x=1\r\nkey: \"\r\n5\r\nreal-\r\na\r\nvendor-key\r\n2\r\n\"!\r\n0\r\nX-Trailer: real-vendor-key\r\n\r\n",
            b"real-vendor-key",
        );
        result.unwrap();
        let text = String::from_utf8_lossy(&got).into_owned();
        assert!(!text.contains("real-"), "{text}");
        assert!(!text.contains("vendor-key"), "{text}");
        assert!(!text.contains("X-Trailer"), "trailers are dropped: {text}");
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert_eq!(
            head,
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close"
        );
        assert_eq!(
            unchunked(body.as_bytes()),
            b"key: \"***************\"!".to_vec()
        );
        // A clean chunked body comes through whole.
        let (result, got) = streamed(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
            b"real-vendor-key",
        );
        result.unwrap();
        let text = String::from_utf8(got).unwrap();
        let (_, body) = text.split_once("\r\n\r\n").unwrap();
        assert_eq!(unchunked(body.as_bytes()), b"abcde".to_vec());
    }

    #[test]
    fn broken_chunked_framing_is_cut_off() {
        for broken in [
            &b"zz\r\nabc\r\n0\r\n\r\n"[..], // a size that isn't hex
            &b"5\r\nabc"[..],               // the answer ends inside a chunk
            &b"3\r\nabcX\r\n0\r\n\r\n"[..], // a chunk longer than its size
            &b"3\r\nabc\r\n"[..],           // no last chunk
        ] {
            let mut bytes = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            bytes.extend_from_slice(broken);
            let (result, got) = streamed(&bytes, b"real-vendor-key");
            assert!(result.is_err(), "{}", String::from_utf8_lossy(broken));
            assert!(
                !got.ends_with(b"0\r\n\r\n"),
                "a broken body is never ended cleanly"
            );
        }
    }

    #[test]
    fn an_answer_the_scrub_cannot_read_is_refused() {
        for encoding in [
            "Content-Encoding: gzip",
            "Content-Encoding: br",
            "Transfer-Encoding: gzip, chunked",
        ] {
            let (result, got) = streamed(
                format!("HTTP/1.1 200 OK\r\n{encoding}\r\n\r\nsecret").as_bytes(),
                b"real-vendor-key",
            );
            assert!(result.is_err(), "{encoding}");
            let text = String::from_utf8(got).unwrap();
            assert!(text.starts_with("HTTP/1.1 502 "), "{encoding}: {text}");
            assert!(!text.contains("secret"), "{encoding}: {text}");
        }
        let (result, _) = streamed(
            b"HTTP/1.1 200 OK\r\nContent-Encoding: identity\r\nContent-Length: 2\r\n\r\nok",
            b"real-vendor-key",
        );
        result.unwrap();
    }

    #[test]
    fn a_request_asking_the_vendor_to_fetch_is_refused_and_never_sent() {
        let (port, requests) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let context = context(vendor(Wire::Anthropic, port));
        let fetch = br#"{"model":"m","max_tokens":1,"messages":[],"tools":[{"type":"web_fetch_20250910","name":"web_fetch"}]}"#;
        let mut sent = format!(
            "POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\nContent-Length: {}\r\n\r\n",
            fetch.len()
        )
        .into_bytes();
        sent.extend_from_slice(fetch);
        let (forwarded, answer) = relay_once(&context, &sent);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{answer}");
        assert!(answer.contains("a tool the vendor runs"), "{answer}");
        assert!(
            requests.recv_timeout(SOON).is_err(),
            "nothing reached the vendor"
        );
    }

    /// A vendor on this machine isn't asked for a model it runs elsewhere.
    #[test]
    fn a_vendor_on_this_machine_is_asked_for_a_model_that_runs_here() {
        let (port, requests) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let context = context(vendor(Wire::Anthropic, port));
        let body = br#"{"model":"m:cloud","max_tokens":1,"messages":[]}"#;
        let mut sent = format!(
            "POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        sent.extend_from_slice(body);
        let (forwarded, answer) = relay_once(&context, &sent);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{answer}");
        assert!(answer.contains("it runs somewhere else"), "{answer}");
        assert!(
            requests.recv_timeout(SOON).is_err(),
            "nothing reached the vendor"
        );
    }

    #[test]
    fn a_vendor_that_echoes_its_key_never_hands_it_to_the_cell() {
        let (port, requests) = mock_vendor(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 34\r\n\r\n{\"bad key\":\"Bearer real-vendor-key\"}",
        );
        let context = context(vendor(Wire::OpenAi, port));
        let (forwarded, answer) = relay_once(
            &context,
            b"POST /v1/responses HTTP/1.1\r\nAuthorization: Bearer sk-ant-hatchling-cell\r\n\
              Accept-Encoding: gzip\r\nContent-Length: 2\r\n\r\n{}",
        );
        assert!(forwarded);
        assert!(!answer.contains("real-vendor-key"), "{answer}");
        assert!(
            answer.ends_with("{\"bad key\":\"Bearer ***************\"}"),
            "{answer}"
        );
        let sent = String::from_utf8(requests.recv_timeout(SOON).unwrap()).unwrap();
        assert!(sent.contains("\r\nAccept-Encoding: identity\r\n"), "{sent}");
        assert!(
            !sent.contains("gzip"),
            "the cell's encodings are dropped: {sent}"
        );
    }

    #[test]
    fn an_answer_holds_at_most_its_header_bound() {
        let answer = |count: usize| {
            let mut bytes = b"HTTP/1.1 200 OK\r\n".to_vec();
            for index in 0..count {
                bytes.extend_from_slice(format!("h{index}: v\r\n").as_bytes());
            }
            bytes.extend_from_slice(b"\r\n");
            let (_client, server) = pair();
            back(&mut Cursor::new(bytes), &server, b"k")
        };
        assert!(answer(MAX_HEADERS).is_ok());
        assert!(answer(MAX_HEADERS + 1).is_err());
    }

    #[test]
    fn an_answer_is_cut_at_its_bound() {
        let (client, server) = pair();
        let reading = std::thread::spawn(move || {
            let mut client = client;
            let mut sink = Vec::new();
            client.read_to_end(&mut sink).unwrap();
            sink.len()
        });
        let mut endless = (&b"HTTP/1.1 200 OK\r\n\r\n"[..]).chain(std::io::repeat(b'x'));
        back(&mut endless, &server, b"real-vendor-key").unwrap();
        drop(server);
        let sent = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".len();
        assert_eq!(
            reading.join().unwrap(),
            sent + usize::try_from(MAX_RESPONSE_BYTES).unwrap()
        );
    }

    #[test]
    fn a_local_answer_names_its_status_and_reason_in_json() {
        for (status, text) in [
            (400, "Bad Request"),
            (401, "Unauthorized"),
            (404, "Not Found"),
            (413, "Content Too Large"),
            (431, "Request Header Fields Too Large"),
            (502, "Bad Gateway"),
            (503, "Service Unavailable"),
        ] {
            let (mut client, server) = pair();
            answer(&server, status, "why").unwrap();
            drop(server);
            let mut got = String::new();
            client.read_to_string(&mut got).unwrap();
            let (head, body) = got.split_once("\r\n\r\n").unwrap();
            assert_eq!(
                head,
                format!(
                    "HTTP/1.1 {status} {text}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close",
                    body.len()
                )
            );
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(body).unwrap(),
                serde_json::json!({"error": {"type": "hatchling_relay", "message": "why"}})
            );
        }
    }

    #[test]
    fn one_request_is_forwarded_only_with_the_runs_key_on_the_vendors_api() {
        let (port, got) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let context = context(vendor(Wire::Anthropic, port));
        let (forwarded, answer) = relay_once(
            &context,
            b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\
              Content-Length: 2\r\n\r\n{}",
        );
        assert!(forwarded);
        assert_eq!(
            answer,
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
        );
        let sent = String::from_utf8(got.recv_timeout(SOON).unwrap()).unwrap();
        assert!(
            sent.contains("\r\nx-api-key: real-vendor-key\r\n"),
            "{sent}"
        );
        assert!(!sent.contains("hatchling-cell"), "{sent}");
        for (bytes, status) in [
            (
                &b"POST /v1/messages HTTP/1.1\r\nx-api-key: forged\r\n\r\n"[..],
                "401",
            ),
            (b"POST /v1/messages HTTP/1.1\r\n\r\n", "401"),
            (
                b"GET /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\r\n",
                "404",
            ),
            (b"POST /v1/messages HTTP/1.0\r\n\r\n", "400"),
            (
                b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\
                  Content-Length: 9\r\n\r\n{}",
                "400",
            ),
        ] {
            let (forwarded, answer) = relay_once(&context, bytes);
            assert!(!forwarded, "{answer}");
            assert!(
                answer.starts_with(&format!("HTTP/1.1 {status} ")),
                "{answer}"
            );
        }
        assert!(got.try_recv().is_err(), "a refusal reached the vendor");
    }

    /// A request with the run's key and `body`, to `target`.
    fn posted(target: &str, body: &str) -> Vec<u8> {
        format!(
            "POST {target} HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// Each request read whole is told as decided once, with what became of
    /// it, whether it went or not and whether it was answered; what never
    /// was a request isn't.
    #[test]
    fn each_request_is_told_as_decided_with_what_became_of_it() {
        let (port, _got) = mock_vendor(b"HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n");
        let (silent, _asked) = mock_vendor(b"");
        let closed = crate::test_port::RefusingPort::new();
        let free = "/v1/messages/count_tokens";
        let after = |port: u16, refusing: Option<&str>, bytes: &[u8]| {
            let meter = Arc::new(Counting {
                refusing: refusing.map(str::to_owned),
                unchecked: refusing == Some("unasked"),
                ..Counting::default()
            });
            let told: Arc<Counting> = Arc::clone(&meter);
            let mut context = metered(vendor(Wire::Anthropic, port), told);
            context.starting = Duration::ZERO;
            let _ = relay_once(&context, bytes);
            meter.decided.lock().unwrap().clone()
        };
        // Answered, whatever the answer says.
        assert_eq!(
            after(port, None, &posted(free, "{}")),
            [EgressVerdict::Allowed]
        );
        for port in [silent, closed.addr().port()] {
            let failed = after(port, None, &posted(free, "{}"));
            assert_eq!(failed, [EgressVerdict::Failed]);
        }
        let elsewhere = posted("/v1/files", "{}");
        assert_eq!(after(port, None, &elsewhere), [EgressVerdict::NotAllowed]);
        let forged = b"POST /v1/messages HTTP/1.1\r\nx-api-key: forged\r\n\r\n";
        assert_eq!(after(port, None, forged), [EgressVerdict::BadSurrogate]);
        let fetching = r#"{"tools":[{"type":"web_fetch_20250910","name":"web_fetch"}]}"#;
        let fetching = posted("/v1/messages", fetching);
        assert_eq!(after(port, None, &fetching), [EgressVerdict::Policy]);
        let counted = posted("/v1/messages", "{}");
        let held = after(port, Some("the limit"), &counted);
        assert_eq!(held, [EgressVerdict::OverLimit]);
        let unasked = after(port, Some("unasked"), &counted);
        assert_eq!(unasked, [EgressVerdict::Failed]);
        assert!(after(port, None, b"not a request\r\n\r\n").is_empty());
    }

    /// A request that comes once its run has ended isn't sent, and is told
    /// as decided all the same.
    #[test]
    fn a_request_after_its_runs_end_is_told_as_decided() {
        let meter = Arc::new(Counting::default());
        let told: Arc<Counting> = Arc::clone(&meter);
        let context = metered(vendor(Wire::Anthropic, 1), told);
        context.end();
        let (forwarded, _) = relay_once(&context, &posted("/v1/messages/count_tokens", "{}"));
        assert!(!forwarded);
        assert_eq!(*meter.decided.lock().unwrap(), [EgressVerdict::Failed]);
    }

    #[test]
    fn a_vendor_that_cannot_be_reached_is_a_bad_gateway() {
        let closed = crate::test_port::RefusingPort::new();
        let mut context = context(vendor(Wire::OpenAi, closed.addr().port()));
        assert_eq!(context.starting, Duration::from_secs(30));
        context.starting = Duration::ZERO;
        let asked =
            b"GET /v1/models HTTP/1.1\r\nAuthorization: Bearer sk-ant-hatchling-cell\r\n\r\n";
        let (forwarded, answer) = relay_once(&context, asked);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
        // Waited for, as a server that's starting is, until the run ends
        // (#1207).
        context.starting = Duration::from_secs(30);
        let since = Instant::now();
        let (forwarded, answer) = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(1));
                context.end();
            });
            relay_once(&context, asked)
        });
        let waited = since.elapsed();
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
        assert!(waited >= Duration::from_secs(1), "not waited: {waited:?}");
        assert!(waited < Duration::from_secs(20), "past its run: {waited:?}");
    }

    /// A relay started on a fresh handoff socket, and the cell's side.
    fn started(vendor: Vendor, deadline: Instant) -> (Relay, std::path::PathBuf) {
        started_with(vendor, deadline, Arc::new(Counting::default()))
    }

    /// [`started`], its calls held and kept by `meter`.
    fn started_with(
        vendor: Vendor,
        deadline: Instant,
        meter: Arc<dyn Meter>,
    ) -> (Relay, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "hatchling-relay-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("handoff");
        let handoff = UnixListener::bind(&path).unwrap();
        let relay = Relay::start(
            handoff,
            vendor,
            Zeroizing::new(String::from("sk-ant-hatchling-cell")),
            Zeroizing::new(String::from("real-vendor-key")),
            meter,
            deadline,
        );
        (relay, path)
    }

    /// Finishes `relay`, which must stop promptly: the tests' deadlines
    /// are far past [`SOON`], so a relay deaf to its stop fails here
    /// instead of hanging.
    fn finish_soon(relay: Relay) -> (RelayCount, Option<String>) {
        let started = Instant::now();
        let finished = relay.finish();
        assert!(started.elapsed() < SOON, "the relay did not stop");
        finished
    }

    /// Hands `listener` over on `path`, as a cell does.
    pub(crate) fn hand_over(path: &std::path::Path, listener: &TcpListener) {
        let channel = std::os::unix::net::UnixStream::connect(path).unwrap();
        hatchling_sys::net::send_fd(channel.as_fd(), listener.as_fd()).unwrap();
    }

    pub(crate) fn ask(port: u16, bytes: &[u8]) -> String {
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client.set_read_timeout(Some(SOON)).unwrap();
        client.write_all(bytes).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn a_relay_serves_its_cells_listener_and_counts_what_it_did() {
        let (vendor_port, got) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        let (relay, path) = started(
            vendor(Wire::Anthropic, vendor_port),
            Instant::now() + Duration::from_secs(20),
        );
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = cell.local_addr().unwrap().port();
        hand_over(&path, &cell);
        drop(cell);
        let ok = ask(
            port,
            b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\r\n",
        );
        assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
        got.recv_timeout(SOON).unwrap();
        let refused = ask(port, b"POST /v1/messages HTTP/1.1\r\nx-api-key: no\r\n\r\n");
        assert!(refused.starts_with("HTTP/1.1 401 "), "{refused}");
        // The counter of a connection's thread moves after its answer.
        let until = Instant::now() + SOON;
        while relay.count()
            != (RelayCount {
                forwarded: 1,
                refused: 1,
            })
        {
            assert!(Instant::now() < until, "{:?}", relay.count());
            std::thread::sleep(POLL);
        }
        let (count, problem) = finish_soon(relay);
        assert_eq!(
            count,
            RelayCount {
                forwarded: 1,
                refused: 1
            }
        );
        assert_eq!(problem, None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn past_its_bound_of_live_connections_the_relay_answers_503() {
        let (relay, path) = started(
            vendor(Wire::Anthropic, 1),
            Instant::now() + Duration::from_secs(20),
        );
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = cell.local_addr().unwrap().port();
        hand_over(&path, &cell);
        drop(cell);
        // Each silent connection holds its thread at its first read.
        let mut silent = Vec::new();
        for _ in 0..MAX_LIVE {
            silent.push(TcpStream::connect(("127.0.0.1", port)).unwrap());
        }
        // Accepted in order, each counted live as it is accepted: the
        // next one is past the bound.
        let answer = ask(port, b"");
        assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
        drop(silent);
        let until = Instant::now() + SOON;
        while relay.count().refused < MAX_LIVE + 1 {
            assert!(Instant::now() < until, "{:?}", relay.count());
            std::thread::sleep(POLL);
        }
        let (count, _) = finish_soon(relay);
        assert_eq!(
            count,
            RelayCount {
                forwarded: 0,
                refused: MAX_LIVE + 1
            }
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_handoff_that_never_comes_or_is_no_listener_is_the_runs_problem() {
        let (relay, path) = started(vendor(Wire::OpenAi, 1), Instant::now() + POLL);
        let (count, problem) = finish_soon(relay);
        assert_eq!(count, RelayCount::default());
        assert_eq!(
            problem.as_deref(),
            Some("relay handoff: the cell's listener never came")
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        // A connected socket is not a listener.
        let (relay, path) = started(
            vendor(Wire::OpenAi, 1),
            Instant::now() + Duration::from_secs(20),
        );
        let (client, _server) = pair();
        let channel = std::os::unix::net::UnixStream::connect(&path).unwrap();
        hatchling_sys::net::send_fd(channel.as_fd(), client.as_fd()).unwrap();
        let (_, problem) = finish_soon(relay);
        assert_eq!(
            problem.as_deref(),
            Some("relay handoff: not a listening socket")
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_dropped_relay_stops_waiting_for_its_handoff() {
        let (relay, path) = started(
            vendor(Wire::OpenAi, 1),
            Instant::now() + Duration::from_secs(20),
        );
        drop(relay);
        // Ten of its polls later, a listener offered on the handoff anyway
        // must never be served. (A probe that only connects proves nothing:
        // a relay still waiting takes the connection for a handoff, fails
        // on it, and stops by itself.)
        std::thread::sleep(POLL * 10);
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = cell.local_addr().unwrap().port();
        if let Ok(channel) = std::os::unix::net::UnixStream::connect(&path) {
            let _ = hatchling_sys::net::send_fd(channel.as_fd(), cell.as_fd());
        }
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client
            .write_all(b"POST /v1/responses HTTP/1.1\r\n\r\n")
            .unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut answer = Vec::new();
        let _ = client.read_to_end(&mut answer);
        assert!(
            answer.is_empty(),
            "a dropped relay served: {}",
            String::from_utf8_lossy(&answer)
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn serving_ends_at_once_when_its_listener_fails() {
        // A connected stream's fd taken as a listener: `accept` on it is
        // EINVAL, not "nothing yet", and serving ends there.
        let (stream, _server) = pair();
        let broken = TcpListener::from(std::os::fd::OwnedFd::from(stream));
        let context = Arc::new(context(vendor(Wire::OpenAi, 1)));
        bounded(move || {
            serve(&broken, &context, Instant::now() + Duration::from_secs(20));
        });
    }

    #[test]
    fn a_handoff_socket_that_fails_is_the_runs_problem_at_once() {
        // A connected stream's fd taken as a listener: `accept` on it is
        // EINVAL, an error that is not "nothing yet".
        let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let broken = UnixListener::from(std::os::fd::OwnedFd::from(stream));
        let started = Instant::now();
        let failed = receive(
            &broken,
            Instant::now() + Duration::from_secs(20),
            &AtomicBool::new(false),
        );
        let reason = failed.unwrap_err();
        assert!(reason.starts_with("relay handoff: "), "{reason}");
        assert_ne!(reason, "relay handoff: the cell's listener never came");
        assert!(started.elapsed() < SOON, "it waited instead of failing");
    }

    /// Runs `wait` on a thread of its own and gives what it returned, with
    /// how long it took; a wait that does not end within [`SOON`] fails the
    /// test instead of hanging it (its thread is left behind).
    fn bounded<T: Send + 'static>(wait: impl FnOnce() -> T + Send + 'static) -> (T, Duration) {
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        std::thread::spawn(move || {
            let _ = tx.send(wait());
        });
        let got = rx.recv_timeout(SOON);
        assert!(got.is_ok(), "the wait did not end");
        (got.unwrap(), started.elapsed())
    }

    #[test]
    fn a_handoff_wait_ends_at_its_deadline_or_its_stop() {
        let dir = std::env::temp_dir().join(format!("hatchling-relay-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let never = "relay handoff: the cell's listener never came";
        let path = dir.join("deadline");
        let handoff = UnixListener::bind(&path).unwrap();
        let (waited, took) = bounded(move || {
            receive(
                &handoff,
                Instant::now() + Duration::from_millis(200),
                &AtomicBool::new(false),
            )
        });
        assert_eq!(waited.unwrap_err(), never);
        assert!(took >= Duration::from_millis(200));
        let handoff = UnixListener::bind(dir.join("stop")).unwrap();
        let (stopped, _) = bounded(move || {
            receive(
                &handoff,
                Instant::now() + Duration::from_secs(20),
                &AtomicBool::new(true),
            )
        });
        assert_eq!(stopped.unwrap_err(), never);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn serving_ends_at_its_deadline_or_its_stop() {
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let context = Arc::new(context(vendor(Wire::OpenAi, 1)));
        let shared = Arc::clone(&context);
        let ((), took) = bounded(move || {
            serve(&cell, &shared, Instant::now() + Duration::from_millis(200));
        });
        assert!(took >= Duration::from_millis(200));
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        context.end();
        let shared = Arc::clone(&context);
        bounded(move || {
            serve(&cell, &shared, Instant::now() + Duration::from_secs(20));
        });
        assert_eq!(context.counts.1.load(Ordering::SeqCst), 0);
    }

    /// A model call, as the cell sends it: Anthropic's messages.
    const MESSAGE: &[u8] =
        b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\nContent-Length: 2\r\n\r\n{}";

    /// `body` answered with `status`, as a vendor writes it: kept for the
    /// test's run, as [`mock_vendor`] takes it.
    fn answered(status: &str, body: &str) -> &'static [u8] {
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        Box::leak(answer.into_bytes().into_boxed_slice())
    }

    /// Past the owner's limit, a counted call is refused before it goes,
    /// in the owner's words (WO-066); counting tokens costs nothing, so it
    /// isn't asked for.
    #[test]
    fn a_counted_call_past_the_owners_limit_is_refused_before_it_goes() {
        let refusing = Arc::new(Counting {
            refusing: Some(String::from("You've reached the daily limit you set.")),
            ..Counting::default()
        });
        // Port 1: a call let through would fail to connect, and say 502.
        let held = metered(vendor(Wire::Anthropic, 1), refusing.clone());
        let (forwarded, answer) = relay_once(&held, MESSAGE);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 403 "), "{answer}");
        assert!(answer.contains("reached the daily limit"), "{answer}");
        assert!(!answer.contains("Retry-After"), "{answer}");
        assert_eq!(refusing.asked.load(Ordering::SeqCst), 1);
        // Refused, it was never let go: nothing to end.
        assert!(refusing.ended.lock().unwrap().is_empty());
        // Held back only until calls in flight end: asked again later.
        let busy = Arc::new(Counting {
            refusing: Some(String::from(
                "Model calls already under way may take you to it.",
            )),
            in_flight: true,
            ..Counting::default()
        });
        let waiting = metered(vendor(Wire::Anthropic, 1), busy.clone());
        let (forwarded, answer) = relay_once(&waiting, MESSAGE);
        assert!(!forwarded);
        assert!(
            answer.starts_with("HTTP/1.1 429 Too Many Requests\r\n"),
            "{answer}"
        );
        assert!(answer.contains("\r\nRetry-After: 10\r\n"), "{answer}");
        assert!(answer.contains("already under way"), "{answer}");
        assert!(busy.ended.lock().unwrap().is_empty());
        // Let go, and then the vendor can't be reached: its estimate is let
        // go all the same, and nothing is kept.
        let unreached = Arc::new(Counting::default());
        let mut gone = metered(vendor(Wire::Anthropic, 1), unreached.clone());
        gone.starting = Duration::ZERO;
        let (forwarded, answer) = relay_once(&gone, MESSAGE);
        assert!(
            !forwarded && answer.starts_with("HTTP/1.1 502 "),
            "{answer}"
        );
        assert_eq!(*unreached.ended.lock().unwrap(), [1]);
        assert!(unreached.kept.lock().unwrap().is_empty());
        let (port, got) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let free = metered(vendor(Wire::Anthropic, port), refusing.clone());
        let tokens = b"POST /v1/messages/count_tokens HTTP/1.1\r\n\
                       x-api-key: sk-ant-hatchling-cell\r\nContent-Length: 2\r\n\r\n{}";
        let (forwarded, answer) = relay_once(&free, tokens);
        assert!(forwarded, "{answer}");
        got.recv_timeout(SOON).unwrap();
        assert_eq!(refusing.asked.load(Ordering::SeqCst), 1);
        assert!(refusing.kept.lock().unwrap().is_empty());
    }

    /// A relayed call is counted from its answer once it has ended
    /// (WO-066), and gives back what it held: its share of the run's
    /// budget, and its place among the calls in flight. One that isn't a
    /// success counts nothing.
    #[test]
    fn a_relayed_call_is_counted_from_its_answer() {
        let reply = r#"{"model":"claude-opus-5-5","usage":{"input_tokens":7,"output_tokens":3}}"#;
        let (port, got) = mock_vendor(answered("200 OK", reply));
        let meter = Arc::new(Counting::default());
        let context = metered(vendor(Wire::Anthropic, port), meter.clone());
        let (forwarded, answer) = relay_once(&context, MESSAGE);
        assert!(forwarded, "{answer}");
        assert!(answer.ends_with(reply), "{answer}");
        got.recv_timeout(SOON).unwrap();
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
        let kept = meter.kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1, "{kept:?}");
        let line = kept.first().unwrap();
        // A local vendor charges nothing: the tokens alone.
        assert!(
            line.ends_with(r#","model":"claude-opus-5-5","in":7,"out":3}"#),
            "{line}"
        );
        assert_eq!(context.held.load(Ordering::SeqCst), 0);
        assert_eq!(context.tapped.load(Ordering::SeqCst), 0);
        assert!(context.upstreams.lock().unwrap().is_empty());
        // Asked with its estimate, what it sends, and the most it said it
        // may write, none; its ticket ended once it was kept.
        assert_eq!(*meter.estimates.lock().unwrap(), [(Some(1), Some(0))]);
        assert_eq!(*meter.ended.lock().unwrap(), [1]);
        let (port, got) = mock_vendor(answered("529 Overloaded", reply));
        let meter = Arc::new(Counting::default());
        let busy = metered(vendor(Wire::Anthropic, port), meter.clone());
        let (forwarded, answer) = relay_once(&busy, MESSAGE);
        assert!(forwarded && answer.starts_with("HTTP/1.1 529 "), "{answer}");
        got.recv_timeout(SOON).unwrap();
        assert!(meter.kept.lock().unwrap().is_empty());
        assert_eq!(*meter.ended.lock().unwrap(), [1]);
    }

    /// A streamed answer is counted as the stream it passed on, its chunked
    /// framing aside: one that says nothing of its usage, from what was
    /// sent and its events.
    #[test]
    fn a_streamed_answer_is_counted_from_what_it_passed_on() {
        let (port, got) = mock_vendor(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
              c\r\ndata: {}\n\nda\r\n8\r\nta: {}\n\n\r\n0\r\n\r\n",
        );
        let meter = Arc::new(Counting::default());
        let context = metered(vendor(Wire::Anthropic, port), meter.clone());
        let (forwarded, answer) = relay_once(&context, MESSAGE);
        assert!(forwarded, "{answer}");
        got.recv_timeout(SOON).unwrap();
        let kept = meter.kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1, "{kept:?}");
        let line = kept.first().unwrap();
        assert!(
            line.ends_with(r#","model":"unnamed model","in":1,"out":2}"#),
            "{line}"
        );
    }

    /// A tap keeps a counted call's answer within its bound and the run's
    /// budget, and gives its share back once it can't: the call is then
    /// counted from its length and its events. An answer whose status
    /// isn't a success stays whole, so it counts nothing, cut off or not;
    /// one that broke off, or never said its status, is cut.
    #[test]
    fn a_tap_keeps_an_answer_within_its_bound_and_the_runs_budget() {
        const fn whole(body: Option<&[u8]>, length: usize, events: u64) -> usage::Answer<'_> {
            usage::Answer::Whole {
                status: 200,
                body,
                length,
                events,
            }
        }
        let held = AtomicUsize::new(0);
        let mut tap = Tap::new(true, &held);
        tap.status("HTTP/1.1 200 OK");
        tap.feed(b"data: 1\n");
        assert_eq!(held.load(Ordering::SeqCst), 8);
        assert_eq!(tap.ended(true), whole(Some(&b"data: 1\n"[..]), 8, 1));
        tap.feed(&vec![b'x'; MAX_KEPT_BYTES - 8]);
        assert_eq!(held.load(Ordering::SeqCst), MAX_KEPT_BYTES);
        assert!(matches!(
            tap.ended(true),
            usage::Answer::Whole { body: Some(_), .. }
        ));
        tap.feed(b"y");
        assert_eq!(held.load(Ordering::SeqCst), 0, "its share went back");
        assert_eq!(tap.ended(true), whole(None, MAX_KEPT_BYTES + 1, 1));
        tap.feed(b"z");
        assert_eq!(held.load(Ordering::SeqCst), 0);
        assert_eq!(tap.ended(false), usage::Answer::Cut { events: 1 });
        for status in [199, 300, 500] {
            tap.status(&format!("HTTP/1.1 {status} X"));
            assert!(
                matches!(tap.ended(false), usage::Answer::Whole { status: said, .. } if said == status),
                "{status}"
            );
        }
        tap.status("HTTP/1.1 299 X");
        assert_eq!(tap.ended(false), usage::Answer::Cut { events: 1 });
        assert_eq!(
            Tap::new(true, &held).ended(false),
            usage::Answer::Cut { events: 0 }
        );
        // A call that isn't counted keeps nothing.
        let mut free = Tap::new(false, &held);
        free.status("HTTP/1.1 200 OK");
        free.feed(b"abc");
        assert_eq!(held.load(Ordering::SeqCst), 0);
        assert_eq!(free.ended(true), whole(None, 3, 0));
        assert_eq!(MAX_KEPT_BYTES, 8 << 20);
        assert_eq!(MAX_TAPPED_BYTES, 64 << 20);
    }

    /// A tap keeps an answer out of its run's own budget for taps, apart
    /// from its requests': nothing once it's full, and to the byte within
    /// it. What's kept grows as a vector grows, and its share is what it
    /// takes.
    #[test]
    fn a_taps_share_of_its_runs_budget_is_what_it_takes() {
        const fn whole(body: Option<&[u8]>, length: usize, events: u64) -> usage::Answer<'_> {
            usage::Answer::Whole {
                status: 200,
                body,
                length,
                events,
            }
        }
        // The run's budget, full: nothing is kept.
        let full = AtomicUsize::new(MAX_TAPPED_BYTES);
        let mut tap = Tap::new(true, &full);
        tap.status("HTTP/1.1 200 OK");
        tap.feed(b"a");
        assert_eq!(tap.ended(true), whole(None, 1, 0));
        assert_eq!(full.load(Ordering::SeqCst), MAX_TAPPED_BYTES);
        // Within one byte of it: kept, its share what it takes.
        let nearly = AtomicUsize::new(MAX_TAPPED_BYTES - 1);
        let mut tap = Tap::new(true, &nearly);
        tap.feed(b"a");
        assert_eq!(nearly.load(Ordering::SeqCst), MAX_TAPPED_BYTES);
        drop(tap);
        assert_eq!(nearly.load(Ordering::SeqCst), MAX_TAPPED_BYTES - 1);
        // Grown as a vector grows: its share is what it takes.
        let doubling = AtomicUsize::new(0);
        let mut tap = Tap::new(true, &doubling);
        tap.feed(b"12345678");
        tap.feed(b"9");
        assert_eq!(doubling.load(Ordering::SeqCst), 16);
        assert_eq!(tap.kept.as_ref().map(Vec::capacity), Some(16));
        // Filled to the byte, it doesn't grow.
        tap.feed(b"abcdefg");
        assert_eq!(doubling.load(Ordering::SeqCst), 16);
        assert_eq!(tap.kept.as_ref().map(Vec::capacity), Some(16));
        tap.feed(&[b'x'; 20]);
        assert_eq!(doubling.load(Ordering::SeqCst), 36);
        assert_eq!(tap.kept.as_ref().map(Vec::capacity), Some(36));
    }

    /// Writes with `write` until it fails, as a write does once its peer's
    /// reset has come, however late: within [`SOON`].
    fn until_reset(mut write: impl FnMut() -> std::io::Result<()>) {
        let deadline = Instant::now() + SOON;
        while write().is_ok() {
            assert!(Instant::now() < deadline, "no reset came");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A client that hangs up is let go from an answer that's drained, and
    /// the rest goes nowhere; from any other, its failure ends the answer.
    #[test]
    fn a_client_that_hangs_up_is_let_go_only_from_a_drained_answer() {
        let (client, server) = pair();
        let mut drained = Sink::new(&server, true);
        drained.write_all(b"here").unwrap();
        assert!(!drained.gone);
        drop(client);
        let piece = [0_u8; PIECE];
        let mut stopped = Sink::new(&server, false);
        until_reset(|| stopped.write_all(&piece));
        assert!(!stopped.gone);
        assert!((0..64).all(|_| drained.write_all(&piece).is_ok()));
        assert!(drained.gone);
        drained.flush().unwrap();
    }

    /// A CLI that hangs up on an answer that doesn't stream is let go, and
    /// the answer read to its end all the same, and counted from it: its
    /// vendor wrote it whole, and bills it whole (WO-066).
    #[test]
    fn an_answer_the_cli_hung_up_on_is_counted_whole() {
        let reply = format!(
            r#"{{"model":"claude-opus-5-5","usage":{{"input_tokens":7,"output_tokens":3}},"text":"{}"}}"#,
            "x".repeat(200_000)
        );
        let (port, got) = mock_vendor(answered("200 OK", &reply));
        let meter = Arc::new(Counting::default());
        let context = metered(vendor(Wire::Anthropic, port), meter.clone());
        let (mut client, server) = pair();
        client.write_all(MESSAGE).unwrap();
        drop(client);
        assert!(relay_one(&server, &context));
        got.recv_timeout(SOON).unwrap();
        let kept = meter.kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1, "{kept:?}");
        let line = kept.first().unwrap();
        assert!(
            line.ends_with(r#","model":"claude-opus-5-5","in":7,"out":3}"#),
            "{line}"
        );
        assert_eq!(context.tapped.load(Ordering::SeqCst), 0);
    }

    /// A paid call whose answer doesn't stream, and says no most it may
    /// write, is refused before it goes: cut off, nothing would say what it
    /// was billed (WO-066). Bounded, it's held to the owner's limits.
    #[test]
    fn a_paid_call_that_cant_be_counted_if_cut_off_is_refused() {
        let meter = Arc::new(Counting::default());
        let mut paid = vendor(Wire::Anthropic, 1);
        paid.destination = String::from("api.anthropic.com:443");
        let context = metered(paid, meter.clone());
        let (forwarded, answer) = relay_once(&context, MESSAGE);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(answer.contains("the most it may write"), "{answer}");
        assert_eq!(meter.asked.load(Ordering::SeqCst), 0);
        // Bounded: asked for, then (not on the allowlist) not reached.
        let bounded = b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\
                        Content-Length: 16\r\n\r\n{\"max_tokens\":8}";
        let (forwarded, answer) = relay_once(&context, bounded);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
        // The same on the Responses API, and an answer asked for later.
        let mut openai = vendor(Wire::OpenAi, 1);
        openai.destination = String::from("api.openai.com:443");
        let responses = metered(openai, meter.clone());
        for body in ["{}", r#"{"background":true,"stream":true}"#] {
            let call = format!(
                "POST /v1/responses HTTP/1.1\r\nAuthorization: Bearer sk-ant-hatchling-cell\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let (forwarded, answer) = relay_once(&responses, call.as_bytes());
            assert!(!forwarded);
            assert!(answer.starts_with("HTTP/1.1 400 "), "{body}: {answer}");
        }
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
    }

    /// A paid call that asks for more than its count would see, a dearer
    /// tier, a longer-lived cache or input the provider keeps, is refused
    /// before it goes, as the egress refuses the agent's (WO-066). At the standard tier it goes;
    /// to a vendor that charges nothing, it may ask for what it likes.
    #[test]
    fn a_paid_call_asking_for_more_than_its_count_sees_is_refused_before_it_goes() {
        let meter = Arc::new(Counting::default());
        // `header` is what comes before the run's key: `x-api-key: ` or
        // `Authorization: Bearer `.
        let call = |path: &str, header: &str, body: &str| {
            format!(
                "POST {path} HTTP/1.1\r\n{header}sk-ant-hatchling-cell\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let mut anthropic = vendor(Wire::Anthropic, 1);
        anthropic.destination = String::from("api.anthropic.com:443");
        let messages = metered(anthropic, meter.clone());
        let mut openai = vendor(Wire::OpenAi, 1);
        openai.destination = String::from("api.openai.com:443");
        let responses = metered(openai, meter.clone());
        for (context, path, header, body, why) in [
            (
                &messages,
                "/v1/messages",
                "x-api-key: ",
                r#"{"max_tokens":8,"speed":"fast"}"#,
                "dearer tier",
            ),
            (
                &messages,
                "/v1/messages",
                "x-api-key: ",
                r#"{"max_tokens":8,"inference_geo":"us"}"#,
                "dearer tier",
            ),
            (
                &messages,
                "/v1/messages",
                "x-api-key: ",
                r#"{"max_tokens":8,"service_tier":"priority"}"#,
                "dearer tier",
            ),
            (
                &responses,
                "/v1/responses",
                "Authorization: Bearer ",
                r#"{"max_output_tokens":8,"stream":true,"service_tier":"priority"}"#,
                "dearer tier",
            ),
            (
                &responses,
                "/v1/responses",
                "Authorization: Bearer ",
                r#"{"max_output_tokens":8,"stream":true,"prompt_cache_options":{}}"#,
                "cache's lifetime",
            ),
            (
                &responses,
                "/v1/responses",
                "Authorization: Bearer ",
                r#"{"stream":true,"previous_response_id":"resp_1"}"#,
                "whole input",
            ),
            (
                &responses,
                "/v1/responses",
                "Authorization: Bearer ",
                r#"{"stream":true,"input":[{"type":"item_reference","id":"msg_1"}]}"#,
                "whole input",
            ),
            (
                &messages,
                "/v1/messages",
                "x-api-key: ",
                r#"{"max_tokens":8,"messages":[{"role":"user","content":[{"type":"document","source":{"type":"file","file_id":"file_1"}}]}]}"#,
                "whole input",
            ),
        ] {
            let (forwarded, answer) = relay_once(context, call(path, header, body).as_bytes());
            assert!(!forwarded, "{body}");
            assert!(answer.starts_with("HTTP/1.1 400 "), "{body}: {answer}");
            assert!(answer.contains(why), "{body}: {answer}");
        }
        assert_eq!(meter.asked.load(Ordering::SeqCst), 0, "none was asked for");
        assert!(meter.kept.lock().unwrap().is_empty(), "none was counted");
        // At the standard tier: asked for, then (not on the allowlist) not
        // reached.
        let standard = r#"{"max_tokens":8,"speed":"standard","inference_geo":"global"}"#;
        let (forwarded, answer) = relay_once(
            &messages,
            call("/v1/messages", "x-api-key: ", standard).as_bytes(),
        );
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
        // A vendor that charges nothing isn't held to it.
        let (port, requests) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let free = context(vendor(Wire::Anthropic, port));
        let fast = r#"{"max_tokens":8,"speed":"fast"}"#;
        let (forwarded, answer) =
            relay_once(&free, call("/v1/messages", "x-api-key: ", fast).as_bytes());
        assert!(forwarded, "{answer}");
        assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
        assert!(requests.recv_timeout(SOON).is_ok());
    }

    /// An answer read to its end is whole, whatever its client did after:
    /// its vendor wrote it all, and its usage is in it (WO-066). One that
    /// broke off isn't.
    #[test]
    fn an_answer_read_to_its_end_is_whole_whatever_its_client_did() {
        let (client, server) = pair();
        let mut probe = &server;
        probe.write_all(b"here").unwrap();
        // Hung up with what it was sent unread: a reset.
        drop(client);
        until_reset(|| probe.write_all(&[0_u8; PIECE]));
        // Shorter than the key, each answer is held back to its end, and
        // only its last write meets the client gone.
        let key = b"sk-a-key-longer-than-the-answer";
        let tapped = AtomicUsize::new(0);
        let mut tap = Tap::new(true, &tapped);
        tap.status("HTTP/1.1 200 OK");
        let mut sink = Sink::new(&server, false);
        assert!(stream_raw(&mut Cursor::new(b"ok".to_vec()), &mut sink, key, &mut tap).is_err());
        assert!(tap.read_whole);
        assert_eq!(
            tap.ended(tap.read_whole),
            usage::Answer::Whole {
                status: 200,
                body: Some(&b"ok"[..]),
                length: 2,
                events: 0
            }
        );
        let mut tap = Tap::new(true, &tapped);
        let mut whole = Cursor::new(b"2\r\nok\r\n0\r\n\r\n".to_vec());
        assert!(stream_chunked(&mut whole, &mut sink, key, &mut tap).is_err());
        assert!(tap.read_whole);
        let mut tap = Tap::new(true, &tapped);
        let mut broken = Cursor::new(b"2\r\nok".to_vec());
        assert!(stream_chunked(&mut broken, &mut sink, key, &mut tap).is_err());
        assert!(!tap.read_whole);
    }

    /// A plain answer that runs past its bound is cut there, not whole;
    /// within it, it's whole.
    #[test]
    fn a_plain_answer_past_its_bound_is_cut_there() {
        let (client, server) = pair();
        drop(client);
        let tapped = AtomicUsize::new(0);
        let mut sink = Sink::new(&server, true);
        let mut tap = Tap::new(false, &tapped);
        let mut endless =
            Cursor::new(b"HTTP/1.1 200 OK\r\n\r\n".to_vec()).chain(std::io::repeat(b'x'));
        assert!(stream_back(&mut endless, &mut sink, b"k3y", &mut tap).is_ok());
        assert_eq!(tap.length, usize::try_from(MAX_RESPONSE_BYTES).unwrap());
        assert!(!tap.read_whole);
        assert_eq!(tap.ended(tap.read_whole), usage::Answer::Cut { events: 0 });
        let mut tap = Tap::new(false, &tapped);
        let mut short = Cursor::new(b"HTTP/1.1 200 OK\r\n\r\nok".to_vec());
        assert!(stream_back(&mut short, &mut sink, b"k3y", &mut tap).is_ok());
        assert!(tap.read_whole);
    }

    /// Finishing waits for the calls still in flight to end, so each is
    /// counted before the count is told, and no longer than [`CUT_WAIT`]
    /// for one that doesn't.
    #[test]
    fn finishing_waits_for_its_calls_in_flight_within_its_bound() {
        let deadline = Instant::now() + Duration::from_secs(20);
        let (relay, path) = started(vendor(Wire::Anthropic, 1), deadline);
        let context = Arc::clone(&relay.context);
        context.live.fetch_add(1, Ordering::SeqCst);
        let ending = Arc::clone(&context);
        let ended = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            ending.live.fetch_sub(1, Ordering::SeqCst);
        });
        let since = Instant::now();
        let _ = relay.finish();
        let waited = since.elapsed();
        assert!(
            waited >= Duration::from_millis(250) && waited < CUT_WAIT,
            "{waited:?}"
        );
        assert_eq!(context.live.load(Ordering::SeqCst), 0);
        ended.join().unwrap();
        let (stuck, _) = started(vendor(Wire::Anthropic, 1), deadline);
        stuck.context.live.fetch_add(1, Ordering::SeqCst);
        let since = Instant::now();
        let _ = stuck.finish();
        let waited = since.elapsed();
        assert!(waited >= CUT_WAIT && waited < CUT_WAIT + SOON, "{waited:?}");
        assert_eq!(CUT_WAIT, Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A relay dropped unfinished ends its run as finishing does: its
    /// calls in flight are cut.
    #[test]
    fn a_relay_dropped_unfinished_cuts_its_calls_in_flight() {
        let (relay, path) = started(
            vendor(Wire::Anthropic, 1),
            Instant::now() + Duration::from_secs(20),
        );
        let context = Arc::clone(&relay.context);
        let (mut vendor_end, upstream) = pair();
        let (_client, server) = pair();
        let in_flight = context
            .in_flight(&Upstream::Plain(upstream), &server)
            .unwrap();
        drop(relay);
        vendor_end.set_read_timeout(Some(SOON)).unwrap();
        assert_eq!(vendor_end.read(&mut [0_u8; 1]).unwrap(), 0);
        drop(in_flight);
        assert!(context.stop.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Interim heads (`1xx`) aren't passed on: the answer's own is, and
    /// counted. At most [`MAX_INTERIM`] are read past.
    #[test]
    fn interim_heads_are_read_past_and_not_passed_on() {
        let (mut client, server) = pair();
        let mut upstream = Cursor::new(
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\n\
              HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                .to_vec(),
        );
        let tapped = AtomicUsize::new(0);
        let mut tap = Tap::new(true, &tapped);
        let mut sink = Sink::new(&server, false);
        assert!(!stream_back(&mut upstream, &mut sink, b"sk-absent-zq", &mut tap).unwrap());
        assert_eq!(
            tap.ended(true),
            usage::Answer::Whole {
                status: 200,
                body: Some(&b"ok"[..]),
                length: 2,
                events: 0
            }
        );
        drop(server);
        let mut passed = String::new();
        client.read_to_string(&mut passed).unwrap();
        assert!(passed.starts_with("HTTP/1.1 200 OK\r\n"), "{passed}");
        assert!(
            !passed.contains("Continue") && !passed.contains("Link"),
            "{passed}"
        );
        let interim = "HTTP/1.1 100 Continue\r\nX: y\r\n\r\n";
        let most = format!("{}HTTP/1.1 200 OK\r\n", interim.repeat(MAX_INTERIM));
        assert_eq!(
            final_status(&mut reader(most.as_bytes())).unwrap(),
            "HTTP/1.1 200 OK"
        );
        let more = format!("{}HTTP/1.1 200 OK\r\n", interim.repeat(MAX_INTERIM + 1));
        assert!(final_status(&mut reader(more.as_bytes())).is_err());
        // An interim head that never ends, or breaks off.
        let endless = format!(
            "HTTP/1.1 100 Continue\r\n{}",
            "X: y\r\n".repeat(MAX_HEADERS + 1)
        );
        assert!(final_status(&mut reader(endless.as_bytes())).is_err());
        let longest = format!(
            "HTTP/1.1 100 Continue\r\n{}\r\nHTTP/1.1 204 No Content\r\n",
            "X: y\r\n".repeat(MAX_HEADERS)
        );
        assert_eq!(
            final_status(&mut reader(longest.as_bytes())).unwrap(),
            "HTTP/1.1 204 No Content"
        );
        assert!(final_status(&mut reader(b"HTTP/1.1 100 Continue\r\nX: y")).is_err());
        assert_eq!(
            final_status(&mut reader(b"HTTP/1.1 200 OK\r\n")).unwrap(),
            "HTTP/1.1 200 OK"
        );
        assert_eq!(status_code("HTTP/1.1 418 Teapot"), Some(418));
        assert_eq!(status_code("HTTP/1.1"), None);
    }

    /// The run's end cuts a call in flight at both ends, its client as
    /// well as its upstream, so a call waiting on either ends; none is
    /// let in after it.
    #[test]
    fn the_runs_end_cuts_a_call_at_both_ends() {
        let context = context(vendor(Wire::Anthropic, 1));
        let (mut vendor_end, upstream) = pair();
        let (mut client, server) = pair();
        let upstream = Upstream::Plain(upstream);
        let in_flight = context.in_flight(&upstream, &server).unwrap();
        context.end();
        for end in [&mut vendor_end, &mut client] {
            end.set_read_timeout(Some(SOON)).unwrap();
            assert_eq!(end.read(&mut [0_u8; 1]).unwrap(), 0);
        }
        drop(in_flight);
        assert!(context.upstreams.lock().unwrap().is_empty());
        assert_eq!(
            context.in_flight(&upstream, &server).err(),
            Some((503, "the run has ended"))
        );
    }

    /// Once its run has ended, no call goes: it's refused before it's sent.
    #[test]
    fn no_call_goes_once_its_run_has_ended() {
        let (port, got) = mock_vendor(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let context = context(vendor(Wire::Anthropic, port));
        context.end();
        let (forwarded, answer) = relay_once(&context, MESSAGE);
        assert!(!forwarded);
        assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
        assert!(answer.contains("the run has ended"), "{answer}");
        assert!(got.recv_timeout(Duration::from_millis(300)).is_err());
        assert!(context.upstreams.lock().unwrap().is_empty());
    }

    /// A local vendor that answers its one call's head and first event, then
    /// holds the answer open: it says when its connection is cut.
    fn hanging_vendor() -> (u16, mpsc::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let mut got = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if got.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                      31\r\ndata: 1                                        \n\n\r\n",
                )
                .unwrap();
            let mut rest = Vec::new();
            let _ = got.read_to_end(&mut rest);
            let _ = tx.send(());
        });
        (port, rx)
    }

    /// When the run ends, its calls in flight are cut, since nobody will
    /// read their answers, and the relay waits for them before it says
    /// what it did (WO-066).
    #[test]
    fn the_runs_end_cuts_its_calls_in_flight() {
        let (vendor_port, cut) = hanging_vendor();
        let meter = Arc::new(Counting::default());
        let (relay, path) = started_with(
            vendor(Wire::Anthropic, vendor_port),
            Instant::now() + Duration::from_secs(20),
            meter.clone(),
        );
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = cell.local_addr().unwrap().port();
        hand_over(&path, &cell);
        drop(cell);
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client.set_read_timeout(Some(SOON)).unwrap();
        client
            .write_all(b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-ant-hatchling-cell\r\n\r\n")
            .unwrap();
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("data: 1") {
            let mut piece = [0_u8; 256];
            let read = client.read(&mut piece).unwrap();
            assert!(read > 0, "{}", String::from_utf8_lossy(&seen));
            seen.extend_from_slice(piece.get(..read).unwrap_or_default());
        }
        let (count, problem) = finish_soon(relay);
        cut.recv_timeout(SOON)
            .expect("the vendor's connection was cut");
        assert_eq!(
            count,
            RelayCount {
                forwarded: 1,
                refused: 0
            }
        );
        assert_eq!(problem, None);
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
