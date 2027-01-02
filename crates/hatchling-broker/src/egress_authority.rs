//! The egress authority (WO-017, step 2): the process that alone holds the
//! credentials the broker's outgoing requests use, and only while it puts
//! one into a request it makes itself.
//!
//! [`start`] runs in the broker's start, right after the vault keeper's,
//! while the broker still has one thread. It starts the broker's own binary
//! again as `egress-authority`, joined to the broker by a socket pair of
//! its own and to the keeper by the end of a pair the broker made when it
//! started the keeper. The broker keeps neither end of the keeper's pair,
//! so what reaches the keeper on it comes from the authority alone: the
//! keeper releases the authority's purposes there, and refuses them on the
//! broker's own channel.
//!
//! **Connections.** The pair with the broker carries only connections:
//! for each, the broker makes a socket pair and sends the authority one
//! end ([`Authority::connect`]), which it serves on a thread of its own.
//! A session's egress is one connection for the session's life; a search
//! is one connection for one search. So nothing waits on another's
//! request, and a connection's state (a session's surrogate key) is gone
//! when its end closes. The broker ends if the authority does
//! ([`crate::own_processes`]).
//!
//! **A run's end** (#657). A run's session holds its link for the run's
//! [`hatchling_egress::Cut`]: when the run ends (its owner's Stop, a hit,
//! its clock), the link is shut down, so the session waits for no answer.
//! The authority watches the broker's end while it forwards: gone, the
//! request's upstream connection is cut, so the answer nobody will read
//! isn't made.
//!
//! **What it does now:**
//! - **The egress swap** (slice 2). A session's connection opens its
//!   egress ([`Connection::egress`]): the authority builds the session a
//!   proxy of its own, with a fresh surrogate key, over the allowlist it
//!   resolved once. It mints the cell's surrogates and forwards its
//!   requests, putting in each destination's credential, which it reads
//!   from the keeper for that request alone. The broker checks the
//!   session's grants first and relays the requests and answers
//!   ([`EgressLink`]); it never holds a credential or the surrogate key.
//!   The authority checks a destination against the operator's grants
//!   too, so a broker can't send it anywhere no agent may go.
//! - **Web search** (slice 4). The broker sends a query; the authority
//!   reads the search provider's key from the keeper, runs the search,
//!   and answers with the results.
//! - **The harness relay** (slice 3). A harness run's connection names
//!   its harness and the surrogate its cell holds ([`Connection::relay`]).
//!   The authority finds the harness's vendor in its own configuration
//!   (its API, its one destination, its pinned addresses) and reads the
//!   vendor key from the keeper, so a missing key refuses the run before
//!   its cell starts. When the cell is about to start, the broker hands
//!   over the run's handoff socket ([`PendingRelay::start`]): the
//!   authority takes the cell's listener from it and serves the relay
//!   ([`crate::harness_relay`]), swapping the surrogate for the key, until
//!   the broker asks how it went ([`AuthorityRelay::finish`]) or the
//!   connection closes. The broker never holds the key, or names where it
//!   goes. While it serves, the relay asks the broker before each counted
//!   model call goes, and tells it each call it counted (WO-066), and what
//!   it decided about each request: the broker holds the owner's limits,
//!   the usage ledger and the operator's list, and answers on a thread of
//!   its own for the run.
//!
//! **What it holds against.** A compromised broker can't read a key the
//! authority holds: the keeper releases it to the authority's channel
//! alone, and the authority isn't dumpable. It is not yet an
//! operating-system boundary: the broker starts it as its own user, and a
//! root broker can reach any process. And until the spawner split, the
//! peer uid a request is bound to is the broker's word. The spawner split
//! gives each its own user.

use std::collections::BTreeMap;
use std::os::fd::{AsFd as _, AsRawFd as _};
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hatchling_core::framing::{read_frame, read_frame_or_eof, write_frame};
use hatchling_core::ui::operator::EgressVerdict;
use hatchling_core::{SecretName, fits_one_frame};
use hatchling_egress::search::{Hit, SearchError};
use hatchling_egress::web::WebUrl;
use hatchling_egress::{
    EgressRequest, EgressResponse, MAX_HOSTED_STREAM_RESPONSE_BYTES, MAX_REQUEST_BYTES, Proxy,
    TlsClient,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::egress_path::{EgressPath, Refusal, RefusalKind};
use crate::harness_relay::{Relay, RelayCount, Vendor};
use crate::keeper::Keeper;
use crate::prices::{Offered, Told};
use crate::serve::{destination_to_secret_name, egress_tls};
use crate::usage::{Call, Meter, Refused};
use crate::web_ops::{FETCH_DEADLINE, SEARCH_KEY};
use crate::{Config, Error};

/// The authority's subcommand: `hatchling-broker egress-authority`,
/// started only by the broker.
pub const EGRESS_AUTHORITY_SUBCOMMAND: &str = "egress-authority";

/// The authority's user when the broker runs as root (WO-017, step 3).
pub const EGRESS_USER: &str = "hatchling-egress";

/// How long the broker waits for the authority to say it started.
const START_TIMEOUT: Duration = Duration::from_secs(60);

/// The setting that names the authority's end of its pair with the broker.
const BROKER_FD: &str = crate::environment::HATCHLING_AUTHORITY_FD.name;

/// The setting that names the authority's end of its pair with the keeper.
const KEEPER_FD: &str = crate::environment::HATCHLING_AUTHORITY_KEEPER_FD.name;

/// How long the broker waits for each of a connection's frames: past the
/// longest the authority itself waits on an upstream read (a local model
/// may think for minutes).
pub(crate) const ANSWER_TIMEOUT: Duration =
    Duration::from_secs(hatchling_egress::local::IO_TIMEOUT.as_secs() + 30);

/// The most bytes of a body one frame carries: a body moves as many.
const PART_BYTES: usize = 60 * 1024;
const _: () = assert!(PART_BYTES <= hatchling_core::MAX_FRAME_BYTES);

/// The longest a harness run's relay serves: past any run's timeout and
/// its grace.
const MAX_RELAY: Duration = Duration::from_secs(2 * 3600);

/// How long a relay asked to serve `seconds` serves: that, up to
/// [`MAX_RELAY`].
fn relay_time(seconds: u64) -> Duration {
    Duration::from_secs(seconds).min(MAX_RELAY)
}

/// The longest a relay waits for the broker to say whether a counted call
/// may go: past it, the call is refused (WO-066).
const ASK_TIMEOUT: Duration = Duration::from_secs(10);

/// The most calls a relay's asks may hold at once, not yet spent: well
/// past the calls a relay lets be in flight (WO-066).
const MAX_ASKS: usize = 64;

/// What the broker is told when the authority can't be reached, or
/// answers out of step.
const UNAVAILABLE: &str = "the egress authority is unavailable";

/// Runs one search with the provider's key.
pub type Provider = Arc<dyn Fn(&[u8], &str) -> Result<Vec<Hit>, SearchError> + Send + Sync>;

/// What the broker asks on a connection.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    /// A web search for `query`.
    Search { query: String },
    /// Open this connection's egress: a proxy of its own.
    Egress,
    /// Mint a surrogate for `peer_uid` to reach `destination`.
    Mint {
        peer_uid: u32,
        destination: String,
        ttl_secs: u64,
    },
    /// Forward a request presented by `peer_uid`. Its body follows in
    /// `parts` frames of its own.
    Forward {
        peer_uid: u32,
        method: String,
        destination: String,
        path: String,
        headers: Vec<(String, String)>,
        surrogate_b64: String,
        parts: usize,
    },
    /// Ask `OpenRouter` what the call it made as `id` cost (#1054).
    Cost { id: String },
    /// Ask `OpenRouter` what `model` costs (#1054).
    Price { model: String },
    /// Make ready a harness run's relay: `harness` names it, and
    /// `surrogate` is what its cell holds.
    Relay { harness: String, surrogate: String },
    /// Start the relay made ready, serving for `seconds`. The run's
    /// handoff socket follows, as a descriptor.
    Start { seconds: u64 },
    /// Stop the relay, and say what it did.
    Finish,
    /// The answer to the relay's `Ask` numbered `ask`: `refused` says why
    /// the call may not go, when it may not, and `in_flight` whether it's
    /// held back only until calls in flight end (WO-066).
    Go {
        ask: u64,
        refused: Option<String>,
        #[serde(default)]
        in_flight: bool,
    },
}

/// What the authority answers.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case", deny_unknown_fields)]
enum Reply {
    /// A search's results, the provider's words.
    Results { hits: Vec<Found> },
    /// A search refused, and why: the broker's to tell the agent.
    Refused { reason: String },
    /// The connection's egress is open.
    Ready,
    /// The connection's egress couldn't be opened, and why.
    Failed { reason: String },
    /// A minted surrogate.
    Surrogate { surrogate_b64: String },
    /// A forwarded request's answer. Its body follows in `parts` frames
    /// of its own.
    Answer {
        status: u16,
        headers: Vec<(String, String)>,
        parts: usize,
    },
    /// How far a forwarded request's streamed answer has got: the count
    /// of its events so far, a number and nothing of what they say, sent
    /// at most twice a second while the upstream writes, before its
    /// `Answer` (WO-064). Each is a new wait for the next frame; the
    /// upstream's `FORWARD_TIME` still bounds the whole. A `POST` sent
    /// whole says 0 first, before any of its answer: one that fails after
    /// it is counted as billed (WO-066).
    Progress { events: u64 },
    /// What `OpenRouter` says a call cost and wrote, two numbers and nothing
    /// else it says of it; `None` when it doesn't say yet (#1054).
    Cost { told: Option<Told> },
    /// The most `OpenRouter` says a model costs, its prices and the most it
    /// writes, and nothing else it says of it; `None` when it doesn't say
    /// (#1054).
    Price { price: Option<Offered> },
    /// A mint or a request refused, or failed.
    Denied { refusal: Refusal },
    /// What a relay did, and the trouble it had, if any.
    Relayed {
        forwarded: u32,
        refused: u32,
        problem: Option<String>,
    },
    /// A relay asks whether a counted model call, which may be counted as
    /// `estimate`, may go now: the broker answers `Go`, with the same
    /// `ask`, and holds its estimate against the owner's limits until the
    /// relay says it's `Spent` (WO-066).
    Ask { ask: u64, estimate: Call },
    /// The call let go by the ask numbered `ask` has ended: `call` is what
    /// the relay counted it as, for the broker to keep, when it's counted
    /// (WO-066).
    Spent { ask: u64, call: Option<Call> },
    /// What the relay decided about a request of its cell's, for the
    /// broker's list of them ([`crate::machine::decided`]), which knows the
    /// cell and its one destination.
    Decided { verdict: EgressVerdict },
}

/// One search result, as it crosses to the broker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Found {
    title: String,
    url: String,
    snippet: String,
}

/// The broker's end of the authority.
#[derive(Debug)]
pub struct Authority {
    /// Carries the connections' ends, one at a time.
    control: Mutex<UnixStream>,
    /// Set once a connection couldn't be handed over: none is again.
    lost: AtomicBool,
    /// Kept so the authority isn't left a zombie; it leaves when the
    /// broker does.
    _child: Option<Child>,
    /// Tells when the authority ends (#1240); none, for one a test plays.
    watch: Option<Arc<hatchling_sys::ChildWatch>>,
}

/// The broker's authority, once started.
static AUTHORITY: OnceLock<Authority> = OnceLock::new();

/// The authority this broker started, if it started one.
pub(crate) fn authority() -> Option<&'static Authority> {
    AUTHORITY.get()
}

/// Starts the authority, given `keeper`: its end of the pair the broker
/// made with the keeper.
///
/// # Errors
///
/// As [`Authority::start_with`], and [`Error::Authority`] when the broker's
/// binary can't be found or an authority is already running.
pub fn start(keeper: UnixStream) -> Result<(), Error> {
    let program = std::env::current_exe().map_err(|e| Error::Authority {
        reason: format!("cannot locate the broker binary: {e}"),
    })?;
    let authority = Authority::start_with(Command::new(program), &keeper)?;
    drop(keeper);
    AUTHORITY.set(authority).map_err(|_| Error::Authority {
        reason: String::from("an egress authority is already running"),
    })
}

impl Authority {
    /// Starts the authority as `program`, the broker's binary with its
    /// environment, given its subcommand, its end of a new pair with the
    /// broker, and `keeper`, its end of the pair with the keeper; as root,
    /// as [`EGRESS_USER`]. Returns once it says it started.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Authority`] when it can't be started, refuses to
    /// start (its reason, as it gave it), or doesn't say within
    /// [`START_TIMEOUT`].
    pub fn start_with(mut program: Command, keeper: &UnixStream) -> Result<Self, Error> {
        let failed = |reason: String| Error::Authority { reason };
        if let Some((uid, gid)) = egress_user()? {
            program.uid(uid).gid(gid);
        }
        let (ours, theirs) =
            UnixStream::pair().map_err(|e| failed(format!("cannot make the socket pair: {e}")))?;
        for end in [theirs.as_fd(), keeper.as_fd()] {
            hatchling_sys::keep_across_exec(end)
                .map_err(|e| failed(format!("cannot hand the authority its socket: {e}")))?;
        }
        let child = program
            .arg(EGRESS_AUTHORITY_SUBCOMMAND)
            .env(BROKER_FD, theirs.as_raw_fd().to_string())
            .env(KEEPER_FD, keeper.as_raw_fd().to_string())
            .spawn()
            .map_err(|e| failed(format!("cannot start: {e}")))?;
        let watch = hatchling_sys::watch_child(child.id())
            .map_err(|e| failed(format!("cannot watch it: {e}")))?;
        drop(theirs);
        let authority = Self {
            _child: Some(child),
            watch: Some(Arc::new(watch)),
            ..Self::over(ours)
        };
        authority.started()?;
        Ok(authority)
    }

    /// Waits for the authority to say it started: an empty frame, or why
    /// it won't.
    ///
    /// # Errors
    ///
    /// [`Error::Authority`] with its reason, or when it says nothing.
    fn started(&self) -> Result<(), Error> {
        self.started_within(START_TIMEOUT)
    }

    /// [`Self::started`], waiting `wait` for its word.
    fn started_within(&self, wait: Duration) -> Result<(), Error> {
        let failed = |reason: String| Error::Authority { reason };
        let control = self
            .control
            .lock()
            .map_err(|_| failed(String::from("its channel was poisoned")))?;
        control
            .set_read_timeout(Some(wait))
            .map_err(|e| failed(format!("cannot bound its start: {e}")))?;
        let said = read_frame(&control).map_err(|e| failed(format!("didn't start: {e}")))?;
        control
            .set_read_timeout(None)
            .map_err(|e| failed(format!("cannot wait on it: {e}")))?;
        drop(control);
        if said.is_empty() {
            Ok(())
        } else {
            Err(failed(String::from_utf8_lossy(&said).into_owned()))
        }
    }

    /// The broker's end, `control`, of an authority already running.
    #[must_use]
    pub const fn over(control: UnixStream) -> Self {
        Self {
            control: Mutex::new(control),
            lost: AtomicBool::new(false),
            _child: None,
            watch: None,
        }
    }

    /// What tells when this authority ends; none, for one a test plays.
    pub(crate) const fn watch(&self) -> Option<&Arc<hatchling_sys::ChildWatch>> {
        self.watch.as_ref()
    }

    /// A new connection to the authority, served on a thread of its own.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Authority`] when it can't be made or handed over.
    pub fn connect(&self) -> Result<Connection, Error> {
        let (ours, theirs) = UnixStream::pair().map_err(gone)?;
        let control = self.control.lock().map_err(|_| Error::Authority {
            reason: String::from("an earlier connection to it panicked"),
        })?;
        if self.lost.load(Ordering::SeqCst) {
            return Err(Error::Authority {
                reason: String::from("lost: a connection couldn't be handed over"),
            });
        }
        let sent = hatchling_sys::net::send_fd(control.as_fd(), theirs.as_fd());
        if sent.is_err() {
            self.lost.store(true, Ordering::SeqCst);
            // It may still run, but nothing reaches it again: closed, it
            // ends as when the broker goes, and the broker ends with it,
            // to be started again (#1240).
            let _ = control.shutdown(std::net::Shutdown::Both);
        }
        drop(control);
        sent.map_err(gone)?;
        drop(theirs);
        Connection::over(ours)
    }

    /// Searches the web for `query`, through the authority: the results,
    /// or why there are none.
    ///
    /// # Errors
    ///
    /// A sentence for the agent: the authority refused, or can't be
    /// reached.
    pub fn search(&self, query: &str) -> Result<Vec<Hit>, String> {
        self.connect()
            .map_err(|error| {
                tracing::error!(%error, "the egress authority can't be reached");
                String::from(UNAVAILABLE)
            })?
            .search(query)
    }
}

/// One connection to the authority: the broker's end.
#[derive(Debug)]
pub struct Connection {
    stream: UnixStream,
}

impl Connection {
    /// The broker's end, `stream`, of a connection the authority serves.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Authority`] when its answers can't be bounded.
    pub fn over(stream: UnixStream) -> Result<Self, Error> {
        Self::over_within(stream, ANSWER_TIMEOUT)
    }

    /// [`Connection::over`], each answer waited for at most `wait`.
    fn over_within(stream: UnixStream, wait: Duration) -> Result<Self, Error> {
        stream
            .set_read_timeout(Some(wait))
            .map_err(|e| Error::Authority {
                reason: format!("cannot bound its answers: {e}"),
            })?;
        Ok(Self { stream })
    }

    /// Searches the web for `query`.
    ///
    /// # Errors
    ///
    /// A sentence for the agent: the authority refused, or can't be
    /// reached.
    pub fn search(&self, query: &str) -> Result<Vec<Hit>, String> {
        let request = Request::Search {
            query: query.to_owned(),
        };
        let answer = send(&self.stream, &request).and_then(|()| receive(&self.stream));
        let hits = match answer {
            Ok(Reply::Results { hits }) => hits,
            Ok(Reply::Refused { reason }) => return Err(reason),
            Ok(
                Reply::Ready
                | Reply::Failed { .. }
                | Reply::Surrogate { .. }
                | Reply::Answer { .. }
                | Reply::Denied { .. }
                | Reply::Relayed { .. }
                | Reply::Ask { .. }
                | Reply::Spent { .. }
                | Reply::Decided { .. }
                | Reply::Cost { .. }
                | Reply::Price { .. }
                | Reply::Progress { .. },
            ) => return Err(String::from(UNAVAILABLE)),
            Err(error) => {
                tracing::error!(%error, "the egress authority can't be reached");
                return Err(String::from(UNAVAILABLE));
            }
        };
        hits.into_iter()
            .map(|found| {
                WebUrl::parse(&found.url)
                    .map(|url| Hit {
                        title: found.title,
                        url,
                        snippet: found.snippet,
                    })
                    .map_err(|_| String::from("the egress authority answered a bad result"))
            })
            .collect()
    }

    /// Opens this connection's egress: a session's, for its life.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Authority`] when the authority couldn't open it
    /// (its allowlist doesn't resolve) or can't be reached.
    pub fn egress(self) -> Result<EgressLink, Error> {
        send(&self.stream, &Request::Egress)?;
        match receive(&self.stream)? {
            Reply::Ready => Ok(EgressLink {
                stream: Mutex::new(self.stream),
                lost: AtomicBool::new(false),
                cut: None,
            }),
            Reply::Failed { reason } => Err(Error::Authority { reason }),
            Reply::Results { .. }
            | Reply::Refused { .. }
            | Reply::Surrogate { .. }
            | Reply::Answer { .. }
            | Reply::Denied { .. }
            | Reply::Relayed { .. }
            | Reply::Ask { .. }
            | Reply::Spent { .. }
            | Reply::Decided { .. }
            | Reply::Cost { .. }
            | Reply::Price { .. }
            | Reply::Progress { .. } => Err(out_of_step()),
        }
    }
}

impl Connection {
    /// Makes ready a harness run's relay: the authority reads `harness`'s
    /// vendor key now, so a run with none is refused before its cell
    /// starts. `surrogate` is what the cell holds.
    ///
    /// # Errors
    ///
    /// The outer error: the authority can't be reached, or answered out
    /// of step. The inner one: the run is refused, in words for its
    /// report.
    pub fn relay(
        self,
        harness: &str,
        surrogate: &str,
    ) -> Result<Result<PendingRelay, String>, Error> {
        let request = Request::Relay {
            harness: harness.to_owned(),
            surrogate: surrogate.to_owned(),
        };
        send(&self.stream, &request)?;
        match receive(&self.stream)? {
            Reply::Ready => Ok(Ok(PendingRelay { connection: self })),
            Reply::Refused { reason } => Ok(Err(reason)),
            Reply::Failed { reason } => Err(Error::Authority { reason }),
            Reply::Results { .. }
            | Reply::Surrogate { .. }
            | Reply::Answer { .. }
            | Reply::Denied { .. }
            | Reply::Relayed { .. }
            | Reply::Ask { .. }
            | Reply::Spent { .. }
            | Reply::Decided { .. }
            | Reply::Cost { .. }
            | Reply::Price { .. }
            | Reply::Progress { .. } => Err(out_of_step()),
        }
    }
}

/// A harness run's relay, made ready: the vendor key read.
#[derive(Debug)]
pub struct PendingRelay {
    connection: Connection,
}

impl PendingRelay {
    /// Starts the relay: the authority takes the cell's listener from
    /// `handoff` and serves it for `serving`. `meter` answers its asks,
    /// and keeps the calls it counts.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Authority`] when the authority can't be reached,
    /// or couldn't start it.
    pub fn start(
        self,
        handoff: &UnixListener,
        serving: Duration,
        meter: Arc<dyn Meter>,
    ) -> Result<AuthorityRelay, Error> {
        let stream = &self.connection.stream;
        send(
            stream,
            &Request::Start {
                seconds: serving.as_secs(),
            },
        )?;
        hatchling_sys::net::send_fd(stream.as_fd(), handoff.as_fd()).map_err(gone)?;
        match receive(stream)? {
            Reply::Ready => AuthorityRelay::metered(self.connection, meter),
            Reply::Failed { reason } => Err(Error::Authority { reason }),
            Reply::Results { .. }
            | Reply::Refused { .. }
            | Reply::Surrogate { .. }
            | Reply::Answer { .. }
            | Reply::Denied { .. }
            | Reply::Relayed { .. }
            | Reply::Ask { .. }
            | Reply::Spent { .. }
            | Reply::Decided { .. }
            | Reply::Cost { .. }
            | Reply::Price { .. }
            | Reply::Progress { .. } => Err(out_of_step()),
        }
    }
}

/// A harness run's relay, serving in the authority, and the thread that
/// answers it for the run's meter (WO-066).
#[derive(Debug)]
pub struct AuthorityRelay {
    connection: Connection,
    /// The broker's writes on the connection, a whole frame at a time.
    writer: Arc<Mutex<UnixStream>>,
    /// What the relay did, once the authority says.
    told: mpsc::Receiver<(RelayCount, Option<String>)>,
    metering: Option<JoinHandle<()>>,
}

impl AuthorityRelay {
    /// The relay serving on `connection`: its asks answered, and the calls
    /// it counts kept, by `meter`, on a thread of its own.
    fn metered(connection: Connection, meter: Arc<dyn Meter>) -> Result<Self, Error> {
        let reader = connection.stream.try_clone().map_err(gone)?;
        // A run is long, and its relay quiet between calls: the thread
        // waits for each frame without a bound. The run's end, or the
        // authority's leaving, ends it.
        reader.set_read_timeout(None).map_err(gone)?;
        let writer = Arc::new(Mutex::new(connection.stream.try_clone().map_err(gone)?));
        let (tell, told) = mpsc::channel();
        let answering = Arc::clone(&writer);
        let metering = std::thread::spawn(move || {
            let _ = tell.send(meter_relay(&reader, &answering, meter.as_ref()));
        });
        Ok(Self {
            connection,
            writer,
            told,
            metering: Some(metering),
        })
    }

    /// Stops the relay and reports what it did, and the trouble it had:
    /// the calls it cut at the run's end are counted first.
    #[must_use]
    pub fn finish(mut self) -> (RelayCount, Option<String>) {
        let told = match send_locked(&self.writer, &Request::Finish) {
            Ok(()) => self.told.recv_timeout(ANSWER_TIMEOUT).unwrap_or_else(|_| {
                (
                    RelayCount::default(),
                    Some(String::from("it didn't say how the relay went")),
                )
            }),
            Err(error) => (RelayCount::default(), Some(error.to_string())),
        };
        let _ = self.connection.stream.shutdown(std::net::Shutdown::Both);
        if let Some(metering) = self.metering.take() {
            let _ = metering.join();
        }
        told
    }
}

impl Drop for AuthorityRelay {
    /// Not finished: the authority hears its end close, and stops the
    /// relay; the thread ends with it.
    fn drop(&mut self) {
        let _ = self.connection.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// Answers a relay's asks with `meter`, and keeps the calls it counted,
/// reading `reader` and writing `writer`, until the authority says what
/// the relay did (WO-066): that, or why it can't be told.
fn meter_relay(
    reader: &UnixStream,
    writer: &Mutex<UnixStream>,
    meter: &dyn Meter,
) -> (RelayCount, Option<String>) {
    let failed = |reason: String| (RelayCount::default(), Some(reason));
    // The meter's ticket for each call let go and not yet spent: those
    // left when the relay ends are let go with it.
    let mut tickets = BTreeMap::new();
    let told = loop {
        match receive(reader) {
            // Past the calls a relay may have in flight, an authority that
            // asks and never says spent holds nothing more.
            Ok(Reply::Ask { ask, .. }) if tickets.len() >= MAX_ASKS => {
                let go = Request::Go {
                    ask,
                    refused: Some(String::from("too many calls are waiting to be counted")),
                    in_flight: false,
                };
                if let Err(error) = send_locked(writer, &go) {
                    break failed(error.to_string());
                }
            }
            Ok(Reply::Ask { ask, estimate }) => {
                let (refused, in_flight) = match meter.allows(&estimate) {
                    Ok(ticket) => {
                        if let Some(asked) = tickets.insert(ask, ticket) {
                            meter.ended(asked, None);
                        }
                        (None, false)
                    }
                    Err(refused) => (Some(refused.told), refused.in_flight),
                };
                let go = Request::Go {
                    ask,
                    refused,
                    in_flight,
                };
                if let Err(error) = send_locked(writer, &go) {
                    break failed(error.to_string());
                }
            }
            Ok(Reply::Spent { ask, call }) => {
                meter.ended(tickets.remove(&ask).unwrap_or(0), call);
            }
            Ok(Reply::Decided { verdict }) => meter.decided(verdict),
            Ok(Reply::Relayed {
                forwarded,
                refused,
                problem,
            }) => break (RelayCount { forwarded, refused }, problem),
            Ok(Reply::Failed { reason }) => break failed(reason),
            Ok(
                Reply::Results { .. }
                | Reply::Refused { .. }
                | Reply::Ready
                | Reply::Surrogate { .. }
                | Reply::Answer { .. }
                | Reply::Denied { .. }
                | Reply::Cost { .. }
                | Reply::Price { .. }
                | Reply::Progress { .. },
            ) => break failed(out_of_step().to_string()),
            Err(error) => break failed(error.to_string()),
        }
    };
    for ticket in tickets.into_values() {
        meter.ended(ticket, None);
    }
    told
}

/// Sends `message` on the stream `writer` holds, a whole frame at a time.
fn send_locked(writer: &Mutex<UnixStream>, message: &impl Serialize) -> Result<(), Error> {
    send(
        &writer.lock().unwrap_or_else(PoisonError::into_inner),
        message,
    )
}

/// The broker's answer to a relay's ask: the ask's number, why the call
/// may not go, when it may not, and whether that's only until calls in
/// flight end.
type Go = (u64, Option<String>, bool);

/// The broker, as a relay serving in the authority asks it and tells it
/// (WO-066): over the relay's connection, one ask at a time.
struct BrokerMeter {
    writer: Arc<Mutex<UnixStream>>,
    /// The last ask's number, and where the broker's answers come.
    asked: Mutex<(u64, mpsc::Receiver<Go>)>,
}

impl Meter for BrokerMeter {
    /// Asks the broker, and waits up to [`ASK_TIMEOUT`] for its answer: a
    /// broker that doesn't answer in time, or a run that has ended,
    /// refuses the call. The ask's number is its ticket.
    fn allows(&self, estimate: &Call) -> Result<u64, Refused> {
        let unchecked = || Refused {
            told: String::from("the owner's usage limits couldn't be checked"),
            in_flight: false,
            unchecked: true,
        };
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        // Never 0, which holds nothing.
        asked.0 = asked.0.wrapping_add(1).max(1);
        let ask = asked.0;
        let asking = Reply::Ask {
            ask,
            estimate: estimate.clone(),
        };
        send_locked(&self.writer, &asking).map_err(|_| unchecked())?;
        let until = Instant::now() + ASK_TIMEOUT;
        loop {
            match asked
                .1
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok((answered, refused, in_flight)) if answered == ask => {
                    return refused.map_or(Ok(ask), |told| {
                        Err(Refused {
                            told,
                            in_flight,
                            unchecked: false,
                        })
                    });
                }
                // An answer to an earlier ask, come too late.
                Ok(_) => {}
                Err(_) => {
                    // Should the broker yet let it go, it lets it go again.
                    self.ended(ask, None);
                    return Err(unchecked());
                }
            }
        }
    }

    fn ended(&self, ticket: u64, call: Option<Call>) {
        if let Err(error) = send_locked(&self.writer, &Reply::Spent { ask: ticket, call }) {
            tracing::warn!(%error, "a harness's model call couldn't be told to the broker");
        }
    }

    fn decided(&self, verdict: EgressVerdict) {
        if let Err(error) = send_locked(&self.writer, &Reply::Decided { verdict }) {
            tracing::warn!(%error, "what a harness's request came to couldn't be told to the broker");
        }
    }
}

fn out_of_step() -> Error {
    Error::Authority {
        reason: String::from("it answered out of step"),
    }
}

/// A session's egress, through the authority: the broker's end.
#[derive(Debug)]
pub struct EgressLink {
    stream: Mutex<UnixStream>,
    /// Set once an exchange broke off: a late answer could be read as the
    /// next one's, so no request is sent again.
    lost: AtomicBool,
    /// What its run's end cuts it with, for a run's session (#657).
    cut: Option<hatchling_egress::Cut>,
}

impl EgressLink {
    /// This link, held for `cut`: cut, the link is shut down, so an
    /// exchange in flight ends at once and nothing more is sent. The
    /// authority, seeing it gone, cuts the request's upstream. With no
    /// `cut`, it's as it was.
    #[must_use]
    pub fn cut_by(mut self, cut: Option<&hatchling_egress::Cut>) -> Self {
        if let Some(cut) = cut {
            let stream = self
                .stream
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner);
            if cut.hold(&*stream).is_err() {
                // Cut already, or not to be held: nothing is sent on it.
                self.lost.store(true, Ordering::SeqCst);
            }
            self.cut = Some(cut.clone());
        }
        self
    }

    /// Whether its run's end cut it.
    fn was_cut(&self) -> bool {
        self.cut.as_ref().is_some_and(hatchling_egress::Cut::is_cut)
    }

    /// Runs one exchange alone. One that breaks off, or is answered out
    /// of step, loses the link.
    fn exchange<T>(
        &self,
        run: impl FnOnce(&UnixStream) -> Result<Option<T>, Error>,
    ) -> Result<T, Refusal> {
        let stream = self
            .stream
            .lock()
            .map_err(|_| Refusal::failed(UNAVAILABLE))?;
        if self.was_cut() {
            self.lost.store(true, Ordering::SeqCst);
            return Err(Refusal::ended());
        }
        if self.lost.load(Ordering::SeqCst) {
            return Err(Refusal::failed(UNAVAILABLE));
        }
        let outcome = run(&stream);
        drop(stream);
        match outcome {
            Ok(Some(answer)) => Ok(answer),
            // Cut as it ran: the run ended, and its answer isn't wanted.
            Err(_) if self.was_cut() => {
                self.lost.store(true, Ordering::SeqCst);
                tracing::debug!("the link was cut: its run ended");
                Err(Refusal::ended())
            }
            Ok(None) => {
                self.lost.store(true, Ordering::SeqCst);
                tracing::error!("the egress authority answered out of step");
                Err(Refusal::failed(UNAVAILABLE))
            }
            // The wait ran out with the authority still there: what it
            // asked hadn't finished answering. The link is lost all the
            // same, as a late answer could be read as the next one's.
            Err(Error::AuthorityQuiet) => {
                self.lost.store(true, Ordering::SeqCst);
                tracing::error!("the egress authority gave no answer in the time waited");
                Err(Refusal::no_answer())
            }
            Err(error) => {
                self.lost.store(true, Ordering::SeqCst);
                tracing::error!(%error, "the egress authority can't be reached");
                Err(Refusal::failed(UNAVAILABLE))
            }
        }
    }
}

impl EgressPath for EgressLink {
    fn mint(&self, peer_uid: u32, destination: &str, ttl_secs: u64) -> Result<String, Refusal> {
        let request = Request::Mint {
            peer_uid,
            destination: destination.to_owned(),
            ttl_secs,
        };
        self.exchange(|stream| {
            send(stream, &request)?;
            Ok(match receive(stream)? {
                Reply::Surrogate { surrogate_b64 } => Some(Ok(surrogate_b64)),
                Reply::Denied { refusal } => Some(Err(refusal)),
                Reply::Results { .. }
                | Reply::Refused { .. }
                | Reply::Ready
                | Reply::Failed { .. }
                | Reply::Answer { .. }
                | Reply::Relayed { .. }
                | Reply::Ask { .. }
                | Reply::Spent { .. }
                | Reply::Decided { .. }
                | Reply::Cost { .. }
                | Reply::Price { .. }
                | Reply::Progress { .. } => None,
            })
        })?
    }

    fn forward_watched(
        &self,
        peer_uid: u32,
        request: &EgressRequest,
        progress: &dyn Fn(u64),
    ) -> Result<EgressResponse, Refusal> {
        let header = Request::Forward {
            peer_uid,
            method: request.method.clone(),
            destination: request.destination.clone(),
            path: request.path.clone(),
            headers: request.headers.clone(),
            surrogate_b64: request.surrogate_b64.clone(),
            parts: request.body.chunks(PART_BYTES).count(),
        };
        self.exchange(|stream| {
            send(stream, &header)?;
            for part in request.body.chunks(PART_BYTES) {
                write_frame(stream, part).map_err(gone)?;
            }
            // A streamed answer's progress comes first, then the answer
            // (WO-064): each frame is a new wait for the next.
            loop {
                return Ok(match receive(stream)? {
                    Reply::Progress { events } => {
                        progress(events);
                        continue;
                    }
                    Reply::Answer {
                        status,
                        headers,
                        parts,
                    } => Some(Ok(EgressResponse {
                        status,
                        headers,
                        // The authority bounded it already: a streamed model
                        // reply's bound, the larger a hosted one's, or any
                        // other answer's (WO-064).
                        body: read_parts(stream, parts, MAX_HOSTED_STREAM_RESPONSE_BYTES)?,
                    })),
                    Reply::Denied { refusal } => Some(Err(refusal)),
                    Reply::Results { .. }
                    | Reply::Refused { .. }
                    | Reply::Ready
                    | Reply::Failed { .. }
                    | Reply::Surrogate { .. }
                    | Reply::Relayed { .. }
                    | Reply::Ask { .. }
                    | Reply::Spent { .. }
                    | Reply::Decided { .. }
                    | Reply::Cost { .. }
                    | Reply::Price { .. } => None,
                });
            }
        })?
    }

    fn cost_of(&self, id: &str) -> Result<Option<Told>, Refusal> {
        let request = Request::Cost { id: id.to_owned() };
        self.exchange(|stream| {
            send(stream, &request)?;
            Ok(match receive(stream)? {
                Reply::Cost { told } => Some(Ok(told)),
                Reply::Denied { refusal } => Some(Err(refusal)),
                Reply::Results { .. }
                | Reply::Refused { .. }
                | Reply::Ready
                | Reply::Failed { .. }
                | Reply::Surrogate { .. }
                | Reply::Answer { .. }
                | Reply::Relayed { .. }
                | Reply::Ask { .. }
                | Reply::Spent { .. }
                | Reply::Decided { .. }
                | Reply::Price { .. }
                | Reply::Progress { .. } => None,
            })
        })?
    }

    fn price_of(&self, model: &str) -> Result<Option<Offered>, Refusal> {
        let request = Request::Price {
            model: model.to_owned(),
        };
        self.exchange(|stream| {
            send(stream, &request)?;
            Ok(match receive(stream)? {
                Reply::Price { price } => Some(Ok(price)),
                Reply::Denied { refusal } => Some(Err(refusal)),
                Reply::Results { .. }
                | Reply::Refused { .. }
                | Reply::Ready
                | Reply::Failed { .. }
                | Reply::Surrogate { .. }
                | Reply::Answer { .. }
                | Reply::Relayed { .. }
                | Reply::Ask { .. }
                | Reply::Spent { .. }
                | Reply::Decided { .. }
                | Reply::Cost { .. }
                | Reply::Progress { .. } => None,
            })
        })?
    }
}

/// Writes `message` as one frame.
fn send(stream: &UnixStream, message: &impl Serialize) -> Result<(), Error> {
    let bytes = serde_json::to_vec(message).map_err(|e| Error::Authority {
        reason: format!("cannot write a message: {e}"),
    })?;
    write_frame(stream, &bytes).map_err(gone)
}

/// Reads one reply.
fn receive(stream: &UnixStream) -> Result<Reply, Error> {
    let frame = read_frame(stream).map_err(unread)?;
    serde_json::from_slice(&frame).map_err(|e| Error::Authority {
        reason: format!("an answer that doesn't parse: {e}"),
    })
}

/// Reads a body sent as `parts` frames, refusing one that would be more
/// than `max` bytes.
fn read_parts(stream: &UnixStream, parts: usize, max: usize) -> Result<Vec<u8>, Error> {
    let too_large = || Error::Authority {
        reason: format!("a body of more than {max} bytes"),
    };
    if parts > max.div_ceil(PART_BYTES) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    for _ in 0..parts {
        let part = read_frame(stream).map_err(unread)?;
        if part.len() > PART_BYTES || body.len() + part.len() > max {
            return Err(too_large());
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}

fn gone(error: impl std::fmt::Display) -> Error {
    Error::Authority {
        reason: format!("cannot be reached: {error}"),
    }
}

/// A frame that wasn't read: the wait for it ran out, which says the
/// authority is there and hasn't answered, or anything else, which says
/// it can't be reached.
fn unread(error: hatchling_core::Error) -> Error {
    use std::io::ErrorKind;
    let waited = matches!(
        &error,
        hatchling_core::Error::FrameIo { source }
            if matches!(source.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
    );
    if waited {
        Error::AuthorityQuiet
    } else {
        gone(error)
    }
}

/// The authority: `hatchling-broker egress-authority`.
#[must_use]
pub fn egress_authority_main() -> ExitCode {
    let inherited = |fd: Result<String, std::env::VarError>| {
        fd.ok()
            .and_then(|fd| fd.parse::<i32>().ok())
            .map(hatchling_sys::net::inherited_unix_stream)
    };
    let (broker, keeper) = match (
        inherited(std::env::var(BROKER_FD)),
        inherited(std::env::var(KEEPER_FD)),
    ) {
        (Some(Ok(broker)), Some(Ok(keeper))) => (broker, keeper),
        (Some(Err(error)), _) | (_, Some(Err(error))) => return refuse_to_run(&error.to_string()),
        (None, _) | (_, None) => return refuse_to_run("only the broker starts it"),
    };
    let begun = hatchling_sys::set_not_dumpable()
        .map_err(|source| Error::Authority {
            reason: format!("cannot keep its memory to itself: {source}"),
        })
        .and_then(|()| Config::from_env())
        .and_then(|config| {
            let _ = tracing_subscriber::fmt()
                .with_writer(std::io::stderr)
                .with_max_level(config.log_level.to_tracing())
                .try_init();
            // Which user it runs as: as root, its own.
            tracing::info!(euid = hatchling_sys::euid(), "the egress authority started");
            let tls = egress_tls(|key| std::env::var(key).ok())?;
            let provider = config.web.search.then(|| {
                let tls = tls.clone();
                let provider: Provider =
                    Arc::new(move |key, query| hatchling_egress::search::brave(&tls, key, query));
                provider
            });
            let vendors = crate::harness::Harnesses::from_env(&config)?
                .with_tls(&tls)
                .vendors()
                .clone();
            Keeper::over(keeper).map(|keeper| Shared {
                config,
                keeper,
                tls,
                provider,
                deadline: FETCH_DEADLINE,
                vendors,
            })
        });
    match begun {
        // The broker waits for its word: started, or why not.
        Ok(shared) => {
            if let Err(error) = write_frame(&broker, b"") {
                return refuse_to_run(&format!("cannot tell the broker it started: {error}"));
            }
            serve(&broker, &Arc::new(shared));
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = write_frame(&broker, error.to_string().as_bytes());
            refuse_to_run(&error.to_string())
        }
    }
}

/// The authority's user, its uid and gid, when this process runs as root;
/// none otherwise.
///
/// # Errors
///
/// [`Error::Authority`] when this process runs as root and there's no
/// such user, or it is root itself.
pub fn egress_user() -> Result<Option<(u32, u32)>, Error> {
    crate::keeper::service_user(EGRESS_USER, "its egress authority")
        .map_err(|reason| Error::Authority { reason })
}

fn refuse_to_run(reason: &str) -> ExitCode {
    use std::io::Write as _;
    let _ = writeln!(
        std::io::stderr(),
        "hatchling-broker egress-authority: {reason}"
    );
    ExitCode::FAILURE
}

/// What every connection the authority serves shares.
struct Shared {
    config: Config,
    /// The authority's channel to the keeper.
    keeper: Keeper,
    /// The egress proxy's HTTPS roots.
    tls: TlsClient,
    /// The search provider, while search is on.
    provider: Option<Provider>,
    /// How long a search may take.
    deadline: Duration,
    /// Each harness's vendor, by name, from the authority's own
    /// configuration: the built-in harnesses' and the manifests'.
    vendors: BTreeMap<String, Vendor>,
}

/// Serves each connection the broker hands over on `broker`, on a thread
/// of its own, until the broker goes.
fn serve(broker: &UnixStream, shared: &Arc<Shared>) {
    let shared = Arc::clone(shared);
    crate::own_processes::serve_each(broker, move |stream| {
        if let Err(error) = serve_connection(&stream, &shared) {
            crate::own_processes::connection_ended("the egress authority", &error);
        }
    });
}

/// Answers one connection until the broker closes it.
fn serve_connection(stream: &UnixStream, shared: &Shared) -> Result<(), Error> {
    let mut proxy = None;
    let mut relay = Relaying::None;
    // A relay serving writes its asks and counts from its own threads.
    let writer = Arc::new(Mutex::new(stream.try_clone().map_err(gone)?));
    while let Some(frame) = read_frame_or_eof(stream).map_err(gone)? {
        let request: Request = serde_json::from_slice(&frame).map_err(|e| Error::Authority {
            reason: format!("a request that doesn't parse: {e}"),
        })?;
        if out_of_turn(&relay, &request) {
            refuse_out_of_turn(stream, &writer, &request)?;
            continue;
        }
        let reply = match request {
            Request::Search { query } => searched(shared, &query),
            Request::Egress => match open_proxy(shared) {
                Ok(opened) => {
                    proxy = Some(opened);
                    Reply::Ready
                }
                Err(error) => Reply::Failed {
                    reason: error.to_string(),
                },
            },
            Request::Mint {
                peer_uid,
                destination,
                ttl_secs,
            } => match granted(shared, proxy.as_ref(), &destination) {
                Ok(proxy) => match EgressPath::mint(proxy, peer_uid, &destination, ttl_secs) {
                    Ok(surrogate_b64) => Reply::Surrogate { surrogate_b64 },
                    Err(refusal) => Reply::Denied { refusal },
                },
                Err(refusal) => Reply::Denied { refusal },
            },
            Request::Forward {
                peer_uid,
                method,
                destination,
                path,
                headers,
                surrogate_b64,
                parts,
            } => {
                let body = read_parts(stream, parts, MAX_REQUEST_BYTES)?;
                let request = EgressRequest {
                    method,
                    destination,
                    path,
                    headers,
                    body,
                    surrogate_b64,
                };
                // How far a streamed answer has got goes to the broker as
                // it comes, a number (WO-064). One it can't take is let go:
                // its hanging up cuts the forward.
                let progress = |events| {
                    if let Err(error) = send(stream, &Reply::Progress { events }) {
                        tracing::debug!(%error, "a streamed answer's progress wasn't sent");
                    }
                };
                let forwarded = match granted(shared, proxy.as_ref(), &request.destination) {
                    Ok(proxy) => while_asked(stream, |cut| {
                        proxy
                            .forward_watched(peer_uid, &request, cut, &progress)
                            .map_err(|error| Refusal::of(&error))
                    }),
                    Err(refusal) => Some(Err(refusal)),
                };
                match forwarded {
                    // The broker let go: the connection is over.
                    None => return Ok(()),
                    Some(Ok(answer)) => {
                        answer_with(stream, answer)?;
                        continue;
                    }
                    Some(Err(refusal)) => Reply::Denied { refusal },
                }
            }
            Request::Cost { id } => cost_reply(shared, proxy.as_ref(), &id),
            Request::Price { model } => price_reply(shared, proxy.as_ref(), &model),
            Request::Relay { harness, surrogate } => {
                let (reply, ready) = ready_relay(shared, &harness, surrogate);
                relay = ready.map_or(Relaying::None, Relaying::Ready);
                reply
            }
            Request::Start { seconds } => start_relay(stream, &writer, &mut relay, seconds)?,
            Request::Finish => finish_relay(&mut relay),
            Request::Go {
                ask,
                refused,
                in_flight,
            } => {
                answered(&relay, (ask, refused, in_flight));
                continue;
            }
        };
        send_locked(&writer, &reply)?;
    }
    Ok(())
}

/// The reply to a search for `query`: its results, or why there are none.
fn searched(shared: &Shared, query: &str) -> Reply {
    match search(shared, query) {
        Ok(hits) => Reply::Results {
            hits: hits
                .into_iter()
                .map(|hit| Found {
                    title: hit.title,
                    url: hit.url.to_string(),
                    snippet: hit.snippet,
                })
                .collect(),
        },
        Err(reason) => Reply::Refused { reason },
    }
}

/// Whether `request` is out of turn: while a relay serves, the connection
/// is its, and only the broker's answers to its asks, and its end, are
/// read.
const fn out_of_turn(relay: &Relaying, request: &Request) -> bool {
    matches!(relay, Relaying::Serving(..))
        && !matches!(request, Request::Go { .. } | Request::Finish)
}

/// Refuses `request`, out of turn, on `stream`, writing on `writer`. A
/// `Start`'s handoff socket follows it: it's taken all the same, so the
/// connection stays in step.
fn refuse_out_of_turn(
    stream: &UnixStream,
    writer: &Mutex<UnixStream>,
    request: &Request,
) -> Result<(), Error> {
    if matches!(request, Request::Start { .. }) {
        drop(hatchling_sys::net::recv_fd(stream.as_fd()).map_err(gone)?);
    }
    send_locked(
        writer,
        &Reply::Failed {
            reason: String::from("a relay is serving on this connection"),
        },
    )
}

/// Passes the broker's answer `go` to the ask waiting for it, if a relay
/// serves; none waits once the run ends.
fn answered(relay: &Relaying, go: Go) {
    if let Relaying::Serving(_, answers) = relay {
        let _ = answers.send(go);
    }
}

/// Runs `forward` with a cut for its upstream, cut if the broker hangs up
/// on `broker` first: its run ended, and nobody will read the answer
/// (#657). The broker sends nothing while it waits for an answer, so
/// anything it sends then (its end shut down, or a frame out of step)
/// ends the request, and the connection with it: `None`.
fn while_asked<T>(
    broker: &UnixStream,
    forward: impl FnOnce(&hatchling_egress::Cut) -> Result<T, Refusal>,
) -> Option<Result<T, Refusal>> {
    let cut = hatchling_egress::Cut::default();
    let Ok((done, answered)) = hatchling_sys::fds::pipe() else {
        // Not watched: it runs to its own end, as before.
        tracing::warn!("a request couldn't be watched for its broker hanging up");
        return Some(forward(&cut));
    };
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| watch_broker(broker, &done, &cut));
        let outcome = forward(&cut);
        drop(answered);
        outcome
    });
    (!cut.is_cut()).then_some(outcome)
}

/// Waits until `broker` hangs up or sends, and cuts `cut`, or until
/// `done` says the forward ended, and leaves it.
fn watch_broker(broker: &UnixStream, done: &std::os::fd::OwnedFd, cut: &hatchling_egress::Cut) {
    match hatchling_sys::fds::wait_readable(&[broker.as_fd(), done.as_fd()]) {
        // Forwarded: whatever the broker does next is the next request's.
        Ok(ready) if ready.get(1).copied().unwrap_or(true) => {}
        Ok(_) => {
            tracing::info!("the broker let go of a request in flight: its upstream is cut");
            cut.cut();
        }
        Err(error) => {
            tracing::warn!(%error, "a request couldn't be watched for its broker hanging up");
        }
    }
}

/// Starts the relay made ready, serving for `seconds`, with the handoff
/// socket that follows on `stream`; it asks the broker, and tells it,
/// writing on `writer`. The socket is taken whatever the relay's state,
/// so the stream stays in step.
fn start_relay(
    stream: &UnixStream,
    writer: &Arc<Mutex<UnixStream>>,
    relay: &mut Relaying,
    seconds: u64,
) -> Result<Reply, Error> {
    let handoff = hatchling_sys::net::recv_fd(stream.as_fd()).map_err(gone)?;
    Ok(match std::mem::replace(relay, Relaying::None) {
        Relaying::Ready(ready) => {
            let serving = relay_time(seconds);
            let (answers, asked) = mpsc::channel();
            let meter = Arc::new(BrokerMeter {
                writer: Arc::clone(writer),
                asked: Mutex::new((0, asked)),
            });
            *relay = Relaying::Serving(
                Relay::start(
                    UnixListener::from(handoff),
                    ready.vendor,
                    ready.surrogate,
                    ready.key,
                    meter,
                    Instant::now() + serving,
                ),
                answers,
            );
            Reply::Ready
        }
        Relaying::None | Relaying::Serving(..) => Reply::Failed {
            reason: String::from("no relay was made ready"),
        },
    })
}

/// Stops the relay started, and says what it did.
fn finish_relay(relay: &mut Relaying) -> Reply {
    match std::mem::replace(relay, Relaying::None) {
        Relaying::Serving(serving, answers) => {
            // An ask waiting now is refused at once: the run has ended.
            drop(answers);
            let (count, problem) = serving.finish();
            Reply::Relayed {
                forwarded: count.forwarded,
                refused: count.refused,
                problem,
            }
        }
        Relaying::None | Relaying::Ready(_) => Reply::Failed {
            reason: String::from("no relay was started"),
        },
    }
}

/// A connection's harness relay, as far as it has got: serving, with where
/// the broker's answers to its asks go.
enum Relaying {
    None,
    Ready(ReadyRelay),
    Serving(Relay, mpsc::Sender<Go>),
}

/// A relay made ready: its vendor, the surrogate the cell holds, and the
/// vendor key.
struct ReadyRelay {
    vendor: Vendor,
    surrogate: Zeroizing<String>,
    key: Zeroizing<String>,
}

/// Makes ready a relay for the harness `harness` names: its vendor from
/// the authority's own configuration, its key from the keeper. The reply,
/// and the relay when it's ready.
fn ready_relay(shared: &Shared, harness: &str, surrogate: String) -> (Reply, Option<ReadyRelay>) {
    let refused = |reason: String| (Reply::Refused { reason }, None);
    let Some(vendor) = shared.vendors.get(harness) else {
        return refused(format!(
            "{harness:?} is not a harness with a vendor API configured"
        ));
    };
    let secret = crate::harness::secret_name(harness);
    let no_key = || {
        refused(format!(
            "the vendor key is not in the vault: store it as the secret {secret}"
        ))
    };
    let Ok(name) = secret.parse::<SecretName>() else {
        return no_key();
    };
    let stored = shared
        .keeper
        .read("harness", std::slice::from_ref(&name))
        .ok()
        .and_then(|mut read| read.pop().flatten());
    let Some(stored) = stored else {
        return no_key();
    };
    let Some(key) = crate::harness::key_text(&stored) else {
        return refused(crate::harness::unusable_key(&secret));
    };
    let ready = ReadyRelay {
        vendor: vendor.clone(),
        surrogate: Zeroizing::new(surrogate),
        key,
    };
    (Reply::Ready, Some(ready))
}

/// The connection's proxy, for `destination` one of the operator's
/// grants: a broker can't send the authority anywhere no agent may go.
fn granted<'p, P: EgressPath>(
    shared: &Shared,
    proxy: Option<&'p P>,
    destination: &str,
) -> Result<&'p P, Refusal> {
    let proxy = proxy.ok_or_else(|| Refusal::failed("this connection's egress isn't open"))?;
    if shared
        .config
        .egress
        .grants
        .iter()
        .any(|grant| grant == destination)
    {
        Ok(proxy)
    } else {
        tracing::warn!(
            destination = ?destination,
            "refused a destination no agent is granted"
        );
        Err(Refusal {
            kind: RefusalKind::NotAllowed,
            reason: String::from("no agent is granted this destination"),
            call: None,
        })
    }
}

/// What `OpenRouter` says the call it made as `id` cost, asked through the
/// connection's proxy, when the operator grants `OpenRouter` to agents.
fn cost_reply<P: EgressPath>(shared: &Shared, proxy: Option<&P>, id: &str) -> Reply {
    granted(shared, proxy, hatchling_egress::OPENROUTER)
        .and_then(|proxy| proxy.cost_of(id))
        .map_or_else(
            |refusal| Reply::Denied { refusal },
            |told| Reply::Cost { told },
        )
}

/// What `OpenRouter` says `model` costs, asked through the connection's
/// proxy, when the operator grants `OpenRouter` to agents.
fn price_reply<P: EgressPath>(shared: &Shared, proxy: Option<&P>, model: &str) -> Reply {
    granted(shared, proxy, hatchling_egress::OPENROUTER)
        .and_then(|proxy| proxy.price_of(model))
        .map_or_else(
            |refusal| Reply::Denied { refusal },
            |price| Reply::Price { price },
        )
}

/// Sends `answer`: its status and headers, then its body in parts. One
/// whose headers don't fit a frame is refused instead.
fn answer_with(stream: &UnixStream, answer: EgressResponse) -> Result<(), Error> {
    let header = Reply::Answer {
        status: answer.status,
        headers: answer.headers,
        parts: answer.body.chunks(PART_BYTES).count(),
    };
    if !fits_one_frame(&header) {
        return send(
            stream,
            &Reply::Denied {
                refusal: Refusal::failed("the answer's headers don't fit a frame"),
            },
        );
    }
    send(stream, &header)?;
    for part in answer.body.chunks(PART_BYTES) {
        write_frame(stream, part).map_err(gone)?;
    }
    Ok(())
}

/// A session's proxy: a fresh surrogate key, over the allowlist resolved
/// once for the authority's life, with each credential read from the
/// keeper for the request that needs it.
///
/// # Errors
///
/// Returns [`Error::Egress`] when the allowlist doesn't resolve, or the
/// surrogate key can't be made.
#[allow(
    clippy::type_complexity,
    reason = "the credential-lookup closure type is inherent to the proxy's generic design"
)]
fn open_proxy(
    shared: &Shared,
) -> Result<Proxy<impl Fn(&str) -> Option<Zeroizing<Vec<u8>>> + '_>, Error> {
    let allowlist = shared
        .config
        .egress
        .allowlist
        .resolve()
        .map_err(|source| Error::Egress { source })?;
    let keeper = &shared.keeper;
    Proxy::shared(allowlist, shared.tls.clone(), move |destination: &str| {
        let name = destination_to_secret_name(destination)
            .parse::<SecretName>()
            .ok()?;
        let secret = keeper
            .read("egress", std::slice::from_ref(&name))
            .ok()?
            .pop()??;
        Some(Zeroizing::new(secret.as_bytes().to_vec()))
    })
    .map_err(|source| Error::Egress { source })
}

/// Why a search was refused when its key couldn't be read, as the agent
/// is told it.
const KEY_UNREAD: &str = "the search key couldn't be read";

/// Searches for `query` with the provider's key, read from the keeper,
/// giving up after the shared deadline.
fn search(shared: &Shared, query: &str) -> Result<Vec<Hit>, String> {
    let Some(provider) = shared
        .provider
        .as_ref()
        .filter(|_| shared.config.web.search)
    else {
        return Err(String::from("search is off"));
    };
    let name: SecretName = SEARCH_KEY
        .parse()
        .map_err(|_| String::from("the search key's name is invalid"))?;
    let read = shared
        .keeper
        .read("search", std::slice::from_ref(&name))
        .map_err(|error| {
            // The keeper's error can carry an OS error's or the vault's
            // text, and the reason goes to the agent: it goes to the log.
            tracing::warn!(?error, "the search key couldn't be read");
            String::from(KEY_UNREAD)
        })?;
    let secret =
        read.into_iter().next().flatten().ok_or_else(|| {
            format!("no search key is stored: keep it in the vault as {SEARCH_KEY}")
        })?;
    let key = Zeroizing::new(secret.as_bytes().to_vec());
    let (sender, receiver) = mpsc::channel();
    let provider = Arc::clone(provider);
    let query = query.to_owned();
    std::thread::spawn(move || {
        let _ = sender.send(provider(&key, &query));
    });
    receiver.recv_timeout(shared.deadline).map_or_else(
        |_| {
            Err(format!(
                "the search took longer than {} seconds",
                FETCH_DEADLINE.as_secs()
            ))
        },
        |answer| answer.map_err(|error| error.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use crate::harness_relay::tests::Counting;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::Mutex as StdMutex;
    use std::time::Instant;

    use super::*;

    /// An authority that says nothing is given up on at its wait, as
    /// not started; one that starts is waited on without a bound after
    /// (#1226). Milliseconds stand for its minute.
    #[test]
    fn a_quiet_authority_is_given_up_on_at_its_wait() {
        assert_eq!(START_TIMEOUT, Duration::from_secs(60));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let authority = Authority::over(ours);
        // Quiet for 3 s, then it starts: a wait ignored fails, never hangs.
        let starting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            write_frame(&theirs, b"").unwrap();
            theirs
        });
        let started = Instant::now();
        let quiet = authority
            .started_within(Duration::from_millis(300))
            .unwrap_err();
        assert!(quiet.to_string().contains("didn't start"), "{quiet}");
        // A socket's wait counts in the kernel's ticks, and can end a little early.
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(started.elapsed() < Duration::from_secs(3), "at its wait");
        let _theirs = starting.join().unwrap();
        authority
            .started_within(Duration::from_millis(300))
            .unwrap();
        assert_eq!(
            authority.control.lock().unwrap().read_timeout().unwrap(),
            None
        );
    }

    /// The broker waits for the authority's word: an empty frame is
    /// started, any other is why not, and an authority gone said nothing.
    #[test]
    fn the_broker_hears_whether_the_authority_started() {
        let said = |word: Option<&[u8]>| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            if let Some(word) = word {
                write_frame(&theirs, word).unwrap();
            }
            drop(theirs);
            Authority::over(ours).started()
        };
        said(Some(b"")).unwrap();
        let refused = said(Some(b"cannot read the CA bundle")).unwrap_err();
        assert!(
            refused.to_string().contains("cannot read the CA bundle"),
            "{refused}"
        );
        let gone = said(None).unwrap_err();
        assert!(gone.to_string().contains("didn't start"), "{gone}");
        // Not as root, the authority is the broker's own user.
        if hatchling_sys::euid() != 0 {
            assert!(egress_user().unwrap().is_none());
        }
    }

    /// The purposes a fake keeper was asked for, in order.
    type Asked = Arc<StdMutex<Vec<String>>>;

    /// A credential lookup, as a plain function.
    type Fetcher = fn(&str) -> Option<Zeroizing<Vec<u8>>>;

    /// A keeper on the other end of a pair: it answers each read with the
    /// value it holds for the read's purpose, or with nothing stored, and
    /// records each request's purpose.
    fn keeper_holding(values: &'static [(&'static str, &'static [u8])]) -> (Keeper, Asked) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let asked = Arc::new(StdMutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let answer = move |theirs: UnixStream| {
            while let Ok(Some(frame)) = read_frame_or_eof(&theirs) {
                let request: serde_json::Value = serde_json::from_slice(&frame).unwrap();
                let purpose = request
                    .get("purpose")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let value = values
                    .iter()
                    .find(|(held, _)| *held == purpose)
                    .map(|(_, value)| *value);
                log.lock().unwrap().push(purpose);
                let found = serde_json::json!({"reply": "read", "found": [value.is_some()]});
                write_frame(&theirs, &serde_json::to_vec(&found).unwrap()).unwrap();
                if let Some(value) = value {
                    write_frame(&theirs, value).unwrap();
                }
            }
        };
        std::thread::spawn(move || crate::own_processes::serve_each(&theirs, answer));
        (Keeper::over(ours).unwrap(), asked)
    }

    fn shared_with(
        config: Config,
        values: &'static [(&'static str, &'static [u8])],
        provider: Option<Provider>,
        deadline: Duration,
    ) -> (Shared, Asked) {
        let (keeper, asked) = keeper_holding(values);
        let shared = Shared {
            config,
            keeper,
            tls: TlsClient::bundled().unwrap(),
            provider,
            deadline,
            vendors: BTreeMap::new(),
        };
        (shared, asked)
    }

    fn searching() -> Config {
        let mut config = crate::api_auth::tests::owner_config(None);
        config.web.search = true;
        config
    }

    /// A config whose egress allows and grants `destination`, with
    /// `allowlist` its allowlist.
    fn egressing(allowlist: &str, grants: &[&str]) -> Config {
        let mut config = crate::api_auth::tests::owner_config(None);
        config.egress = crate::EgressConfig {
            allowlist: crate::EgressAllowlist::new(allowlist),
            grants: grants.iter().map(|grant| (*grant).to_owned()).collect(),
        };
        config
    }

    /// An authority serving `shared` over a pair, and the broker's end.
    fn serving(shared: Shared) -> (Authority, JoinHandle<()>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let shared = Arc::new(shared);
        let served = std::thread::spawn(move || serve(&theirs, &shared));
        (Authority::over(ours), served)
    }

    fn hit(url: &str) -> Hit {
        Hit {
            title: String::from("A"),
            url: WebUrl::parse(url).unwrap(),
            snippet: String::from("about A"),
        }
    }

    #[test]
    fn a_search_runs_with_the_key_the_keeper_releases_to_the_authority() {
        let given = Arc::new(StdMutex::new(Vec::new()));
        let log = Arc::clone(&given);
        let provider: Provider = Arc::new(move |key, query| {
            log.lock().unwrap().push((key.to_vec(), query.to_owned()));
            Ok(vec![hit("https://docs.example/a")])
        });
        let (shared, asked) = shared_with(
            searching(),
            &[("search", b"k-brave")],
            Some(provider),
            FETCH_DEADLINE,
        );
        assert_eq!(
            search(&shared, "rust"),
            Ok(vec![hit("https://docs.example/a")])
        );
        assert_eq!(
            *given.lock().unwrap(),
            [(b"k-brave".to_vec(), String::from("rust"))]
        );
        assert_eq!(*asked.lock().unwrap(), ["search"], "read for search alone");
    }

    #[test]
    fn a_search_is_off_or_refused_with_why() {
        let provider: Provider = Arc::new(|_, _| Ok(Vec::new()));
        let (shared, asked) = shared_with(searching(), &[], Some(provider), FETCH_DEADLINE);
        assert_eq!(
            search(&shared, "q"),
            Err(format!(
                "no search key is stored: keep it in the vault as {SEARCH_KEY}"
            ))
        );
        let (unprovided, _) = shared_with(searching(), &[], None, FETCH_DEADLINE);
        assert_eq!(
            search(&unprovided, "q"),
            Err(String::from("search is off")),
            "no provider"
        );
        let provider: Provider = Arc::new(|_, _| Ok(Vec::new()));
        let mut off = shared;
        off.config.web.search = false;
        off.provider = Some(provider);
        assert_eq!(search(&off, "q"), Err(String::from("search is off")));
        assert_eq!(
            asked.lock().unwrap().len(),
            1,
            "no key read while search is off"
        );
        let failing: Provider = Arc::new(|_, _| Err(SearchError::Status { status: 429 }));
        let (failing, _) = shared_with(
            searching(),
            &[("search", b"k")],
            Some(failing),
            FETCH_DEADLINE,
        );
        assert_eq!(
            search(&failing, "q"),
            Err(SearchError::Status { status: 429 }.to_string())
        );
        let slow: Provider = Arc::new(|_, _| {
            std::thread::sleep(Duration::from_secs(3));
            Ok(Vec::new())
        });
        let (slow, _) = shared_with(
            searching(),
            &[("search", b"k")],
            Some(slow),
            Duration::from_millis(100),
        );
        let started = Instant::now();
        assert_eq!(
            search(&slow, "q"),
            Err(format!(
                "the search took longer than {} seconds",
                FETCH_DEADLINE.as_secs()
            ))
        );
        assert!(started.elapsed() < Duration::from_secs(3), "waited for it");
        // A keeper that's gone: the key couldn't be read.
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        let provider: Provider = Arc::new(|_, _| Ok(Vec::new()));
        let gone_keeper = Shared {
            config: searching(),
            keeper: Keeper::over(ours).unwrap(),
            tls: TlsClient::bundled().unwrap(),
            provider: Some(provider),
            deadline: FETCH_DEADLINE,
            vendors: BTreeMap::new(),
        };
        // The keeper's own error, an OS error's text, stays in the log.
        assert_eq!(search(&gone_keeper, "q"), Err(String::from(KEY_UNREAD)));
    }

    /// Each connection is served on its own: a session's egress opens and
    /// mints while a slow search runs on another, and the authority ends
    /// when the broker goes.
    #[test]
    fn each_connection_is_served_on_its_own() {
        let slow: Provider = Arc::new(|_, query| {
            std::thread::sleep(Duration::from_secs(2));
            Ok(vec![hit(&format!("https://docs.example/{query}"))])
        });
        let mut config = egressing("internal:localhost:443", &["localhost:443"]);
        config.web.search = true;
        let (shared, _) = shared_with(config, &[("search", b"k")], Some(slow), FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let authority = Arc::new(authority);
        let searcher = Arc::clone(&authority);
        let searching = std::thread::spawn(move || searcher.search("rust"));
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        let link = authority.connect().unwrap().egress().unwrap();
        assert!(link.mint(1000, "localhost:443", 60).is_ok());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the egress waited on the search"
        );
        assert_eq!(
            searching.join().unwrap(),
            Ok(vec![hit("https://docs.example/rust")])
        );
        drop(link);
        drop(authority);
        served.join().unwrap();
    }

    /// A one-request upstream on loopback: it records what it was sent,
    /// and answers with `reply`.
    fn upstream(reply: Vec<u8>) -> (u16, JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut seen = Vec::new();
            let mut byte = [0_u8; 1];
            while !seen.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                seen.extend_from_slice(&byte);
            }
            let head = String::from_utf8_lossy(&seen).into_owned();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            seen.extend_from_slice(&body);
            stream.write_all(&reply).unwrap();
            seen
        });
        (port, handle)
    }

    /// A session's request goes through the authority whole: its body in
    /// parts, the destination's credential put in from the keeper, and
    /// the answer back in parts with the credential scrubbed from it.
    #[test]
    fn a_request_goes_through_the_authority_with_its_credential_put_in() {
        let mut answer_body = vec![b'a'; 150 * 1024];
        answer_body.extend_from_slice(b"echo: Bearer cred-zq-7");
        let mut reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            answer_body.len()
        )
        .into_bytes();
        reply.extend_from_slice(&answer_body);
        let (port, upstream) = upstream(reply);
        let destination = format!("localhost:{port}");
        let config = egressing(&format!("local:{destination}"), &[&destination]);
        let (shared, asked) =
            shared_with(config, &[("egress", b"cred-zq-7")], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let link = authority.connect().unwrap().egress().unwrap();
        let surrogate_b64 = link.mint(1000, &destination, 60).unwrap();
        let body = format!(r#"{{"model":"{}"}}"#, "xyz".repeat(130 * 1024 / 3)).into_bytes();
        let request = EgressRequest {
            method: String::from("POST"),
            destination,
            path: String::from("/v1/chat/completions"),
            // A header the agent may set (WO-066), carried as it was set.
            headers: vec![(String::from("Accept"), String::from("p-7"))],
            body: body.clone(),
            surrogate_b64,
        };
        let answer = link.forward(1000, &request).unwrap();
        let seen = upstream.join().unwrap();
        let seen_text = String::from_utf8_lossy(&seen);
        assert!(
            seen_text.contains("\r\nAuthorization: Bearer cred-zq-7\r\n"),
            "the credential wasn't put in"
        );
        assert!(seen_text.contains("Accept: p-7"));
        assert!(seen.ends_with(&body), "the body didn't arrive whole");
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body.len(), answer_body.len());
        assert!(
            answer
                .body
                .starts_with(answer_body.get(..150 * 1024).unwrap())
        );
        assert!(
            !String::from_utf8_lossy(&answer.body).contains("cred-zq-7"),
            "the credential came back"
        );
        assert_eq!(*asked.lock().unwrap(), ["egress"]);
        drop(link);
        drop(authority);
        served.join().unwrap();
    }

    /// A Messages call's key goes to its own destination as a bearer token,
    /// never `x-api-key`, and to no other (WO-066): what was given for one
    /// is refused at another the agent is granted too, before any key is
    /// read or anything is sent there. Each then takes a call of its own,
    /// the only one it sees.
    #[test]
    fn a_messages_calls_key_goes_to_its_own_destination_and_no_other() {
        let stream = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-x","content":[],"usage":{"input_tokens":3,"output_tokens":1}}}"#,
            "\n\nevent: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n\n",
        );
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{stream}",
            stream.len()
        );
        // Each server answers one call, whoever makes it.
        let (port, first) = upstream(reply.clone().into_bytes());
        let (other_port, second) = upstream(reply.into_bytes());
        let own = format!("localhost:{port}");
        let other = format!("localhost:{other_port}");
        let config = egressing(&format!("local:{own},local:{other}"), &[&own, &other]);
        let (shared, asked) =
            shared_with(config, &[("egress", b"cred-zq-7")], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let link = authority.connect().unwrap().egress().unwrap();
        let call = |to: &str, given_for: &str| {
            let request = EgressRequest {
                method: String::from("POST"),
                destination: to.to_owned(),
                path: String::from("/v1/messages"),
                headers: vec![(
                    String::from("anthropic-version"),
                    String::from(hatchling_core::messages_stream::ANTHROPIC_VERSION),
                )],
                body: br#"{"model":"claude-x","max_tokens":9,"stream":true,"messages":[{"role":"user","content":"hi"}]}"#.to_vec(),
                surrogate_b64: link.mint(1000, given_for, 60).unwrap(),
            };
            link.forward(1000, &request)
        };
        let refusal = call(&other, &own).unwrap_err();
        assert_eq!(refusal.kind, RefusalKind::BadSurrogate);
        assert!(asked.lock().unwrap().is_empty(), "a key was read");
        for (to, server) in [(&own, first), (&other, second)] {
            assert_eq!(call(to, to).unwrap().body, stream.as_bytes());
            let seen = String::from_utf8(server.join().unwrap()).unwrap();
            let start = format!("POST /v1/messages HTTP/1.1\r\nHost: {to}\r\n");
            assert!(seen.starts_with(&start), "{seen}");
            assert_eq!(seen.matches("cred-zq-7").count(), 1);
            assert!(seen.contains("\r\nAuthorization: Bearer cred-zq-7\r\n"));
            assert!(!seen.to_ascii_lowercase().contains("x-api-key"));
        }
        assert_eq!(*asked.lock().unwrap(), ["egress", "egress"]);
        drop(link);
        drop(authority);
        served.join().unwrap();
    }

    /// A surrogate is its own session's: another session under the same
    /// authority, with the same uid and the same destination, can't spend
    /// it, and no credential is read for it (#948).
    #[test]
    fn a_surrogate_from_another_session_is_refused() {
        let reply = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
        let (port, upstream) = upstream(reply);
        let destination = format!("localhost:{port}");
        let config = egressing(&format!("local:{destination}"), &[&destination]);
        let (shared, asked) =
            shared_with(config, &[("egress", b"cred-zq-7")], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let first = authority.connect().unwrap().egress().unwrap();
        let second = authority.connect().unwrap().egress().unwrap();
        let request = |surrogate_b64: String| EgressRequest {
            method: String::from("POST"),
            destination: destination.clone(),
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: b"{}".to_vec(),
            surrogate_b64,
        };
        let firsts = request(first.mint(1000, &destination, 60).unwrap());
        // The second may ask for this very thing, with a surrogate of its own.
        second.mint(1000, &destination, 60).unwrap();
        let refused = second.forward(1000, &firsts).unwrap_err();
        assert_eq!(refused.kind, RefusalKind::BadSurrogate);
        assert!(asked.lock().unwrap().is_empty(), "a credential was read");
        // It's good all the same, in the session it was made for.
        assert_eq!(first.forward(1000, &firsts).unwrap().status, 200);
        upstream.join().unwrap();
        assert_eq!(*asked.lock().unwrap(), ["egress"]);
        drop((first, second, authority));
        served.join().unwrap();
    }

    /// A call whose answer fails after its upstream named it comes back
    /// through the authority as a failure that says its id (#1054).
    #[test]
    fn a_call_that_fails_is_named_through_the_authority() {
        for (named, call) in [("X-Generation-Id: gen-1\r\n", Some("gen-1")), ("", None)] {
            let reply = format!("HTTP/1.1 200 OK\r\n{named}Content-Length: 9\r\n\r\nabc");
            let (port, upstream) = upstream(reply.into_bytes());
            let destination = format!("localhost:{port}");
            let config = egressing(&format!("local:{destination}"), &[&destination]);
            let (shared, _asked) =
                shared_with(config, &[("egress", b"cred-zq-7")], None, FETCH_DEADLINE);
            let (authority, served) = serving(shared);
            let link = authority.connect().unwrap().egress().unwrap();
            let surrogate_b64 = link.mint(1000, &destination, 60).unwrap();
            let request = EgressRequest {
                method: String::from("POST"),
                destination,
                path: String::from("/v1/chat/completions"),
                headers: Vec::new(),
                body: b"{}".to_vec(),
                surrogate_b64,
            };
            let refusal = link.forward(1000, &request).unwrap_err();
            upstream.join().unwrap();
            assert_eq!(refusal.kind, RefusalKind::Failed);
            assert_eq!(refusal.call.as_deref(), call);
            drop(link);
            drop(authority);
            served.join().unwrap();
        }
    }

    /// A streamed model reply past the 1 MiB other answers are held to
    /// comes back through the authority whole, the credential it echoes
    /// scrubbed (WO-064).
    #[test]
    fn a_long_streamed_reply_comes_through_the_authority_scrubbed() {
        let event = b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n";
        let mut answer_body = Vec::new();
        while answer_body.len() <= hatchling_egress::MAX_RESPONSE_BYTES {
            answer_body.extend_from_slice(event);
        }
        answer_body.extend_from_slice(b"data: {\"echo\":\"Bearer cred-zq-7\"}\n\ndata: [DONE]\n\n");
        let mut reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
            answer_body.len()
        )
        .into_bytes();
        reply.extend_from_slice(&answer_body);
        let (port, upstream) = upstream(reply);
        let destination = format!("localhost:{port}");
        let config = egressing(&format!("local:{destination}"), &[&destination]);
        let (shared, _asked) =
            shared_with(config, &[("egress", b"cred-zq-7")], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let link = authority.connect().unwrap().egress().unwrap();
        let surrogate_b64 = link.mint(1000, &destination, 60).unwrap();
        let request = EgressRequest {
            method: String::from("POST"),
            destination,
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: b"{}".to_vec(),
            surrogate_b64,
        };
        let answer = link.forward(1000, &request).unwrap();
        upstream.join().unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body.len(), answer_body.len());
        assert!(answer.body.ends_with(b"data: [DONE]\n\n"));
        assert!(
            !String::from_utf8_lossy(&answer.body).contains("cred-zq-7"),
            "the credential came back"
        );
        drop(link);
        drop(authority);
        served.join().unwrap();
    }

    /// The broker reads an answer over the link up to a hosted model's
    /// streamed reply's bound, past a local server's, and not a byte past
    /// it: the authority bounded it, and the link holds it to the most any
    /// answer may be (WO-064 slice 3).
    #[test]
    fn an_answer_up_to_a_hosted_streams_bound_comes_over_the_link() {
        const { assert!(hatchling_egress::MAX_STREAM_RESPONSE_BYTES < MAX_HOSTED_STREAM_RESPONSE_BYTES) };
        for (len, read) in [
            (MAX_HOSTED_STREAM_RESPONSE_BYTES, true),
            (MAX_HOSTED_STREAM_RESPONSE_BYTES + 1, false),
        ] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let authority = std::thread::spawn(move || {
                // The broker asks for egress, then forwards: its header and
                // its body's one part.
                read_frame(&theirs).unwrap();
                send(&theirs, &Reply::Ready).unwrap();
                read_frame(&theirs).unwrap();
                read_frame(&theirs).unwrap();
                let answer = EgressResponse {
                    status: 200,
                    headers: vec![(
                        String::from("content-type"),
                        String::from("text/event-stream"),
                    )],
                    body: vec![b'a'; len],
                };
                // The broker may hang up past the bound: what's left unsent
                // is its to refuse.
                let _ = answer_with(&theirs, answer);
            });
            let link = Connection::over(ours).unwrap().egress().unwrap();
            let request = EgressRequest {
                method: String::from("POST"),
                destination: String::from("openrouter.ai:443"),
                path: String::from("/api/v1/chat/completions"),
                headers: Vec::new(),
                body: b"{}".to_vec(),
                surrogate_b64: String::from("s"),
            };
            match link.forward(1000, &request) {
                Ok(answer) => assert!(read && answer.body.len() == len, "{len}"),
                Err(refusal) => assert!(!read, "{len}: {refusal:?}"),
            }
            drop(link);
            authority.join().unwrap();
        }
    }

    /// While a streamed model reply comes, slowly, the broker hears how
    /// far it has got through the authority: counts that grow to the
    /// reply's events, at most twice a second, and nothing else. The
    /// reply then comes whole, the credential it echoed split across two
    /// reads scrubbed (WO-064).
    #[test]
    fn a_streamed_reply_says_how_far_it_has_got_through_the_authority() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let event = b"data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n";
        // Three bursts of four events, 400 ms apart, then the echo cut in
        // two reads, then the end.
        let upstream = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut byte = [0_u8; 1];
            while !seen.ends_with(b"{}") {
                stream.read_exact(&mut byte).unwrap();
                seen.push(byte[0]);
            }
            let chunk = |stream: &mut std::net::TcpStream, bytes: &[u8]| {
                let mut framed = format!("{:x}\r\n", bytes.len()).into_bytes();
                framed.extend_from_slice(bytes);
                framed.extend_from_slice(b"\r\n");
                stream.write_all(&framed).unwrap();
                stream.flush().unwrap();
            };
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                .unwrap();
            for _ in 0..3 {
                for _ in 0..4 {
                    chunk(&mut stream, event);
                }
                std::thread::sleep(Duration::from_millis(400));
            }
            chunk(&mut stream, b"data: {\"echo\":\"Bearer cred-");
            std::thread::sleep(Duration::from_millis(100));
            chunk(&mut stream, b"zq-7\"}\n\ndata: [DONE]\n\n");
            stream.write_all(b"0\r\n\r\n").unwrap();
        });
        let destination = format!("localhost:{port}");
        let config = egressing(&format!("local:{destination}"), &[&destination]);
        let (shared, _asked) =
            shared_with(config, &[("egress", b"cred-zq-7")], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let link = authority.connect().unwrap().egress().unwrap();
        let surrogate_b64 = link.mint(1000, &destination, 60).unwrap();
        let request = EgressRequest {
            method: String::from("POST"),
            destination,
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: b"{}".to_vec(),
            surrogate_b64,
        };
        let heard = Mutex::new(Vec::new());
        let answer = link
            .forward_watched(1000, &request, &|events| {
                heard
                    .lock()
                    .unwrap()
                    .push((events, std::time::Instant::now()));
            })
            .unwrap();
        upstream.join().unwrap();
        assert_eq!(answer.status, 200);
        assert!(answer.body.ends_with(b"data: [DONE]\n\n"));
        assert!(
            !String::from_utf8_lossy(&answer.body).contains("cred-zq-7"),
            "the credential came back"
        );
        let heard = heard.into_inner().unwrap();
        let counts: Vec<u64> = heard.iter().map(|(events, _)| *events).collect();
        // Sent whole first (WO-066), then the events as they came.
        assert_eq!(counts.first(), Some(&0), "{counts:?}");
        let heard = heard.get(1..).unwrap_or_default();
        assert!(counts.len() >= 4, "heard as it came: {counts:?}");
        assert!(counts.is_sorted(), "{counts:?}");
        assert_eq!(counts.last(), Some(&13), "twelve events and the echo");
        // Each but the last came about the wait after the one before, give
        // or take the link's own delay.
        let least =
            hatchling_egress::events::REPORT_EVERY.saturating_sub(Duration::from_millis(100));
        for pair in heard.windows(2).take(heard.len().saturating_sub(2)) {
            if let [(_, before), (_, after)] = pair {
                assert!(after.duration_since(*before) >= least, "{counts:?}");
            }
        }
        drop(link);
        drop(authority);
        served.join().unwrap();
    }

    /// A run's end cuts its session's request in flight through the
    /// authority: the session waits for no answer, and the authority hangs
    /// up on the upstream, so the answer nobody will read isn't made
    /// (#657). Nothing more is sent on the link, and a link held for a cut
    /// that came first sends nothing at all.
    #[test]
    fn a_runs_end_cuts_its_request_in_flight_and_the_upstream_is_hung_up_on() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // A model that reads the request and thinks for 10 s: what it
        // reads after says how it ended.
        let upstream = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut seen = Vec::new();
            let mut byte = [0_u8; 1];
            while !seen.ends_with(b"{}") {
                stream.read_exact(&mut byte).unwrap();
                seen.push(byte[0]);
            }
            let ended = stream.read(&mut byte).map_err(|error| error.kind());
            (ended, Instant::now())
        });
        let destination = format!("localhost:{port}");
        let config = egressing(&format!("local-keyless:{destination}"), &[&destination]);
        let (shared, _) = shared_with(config, &[], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let cut = hatchling_egress::Cut::default();
        let link = authority
            .connect()
            .unwrap()
            .egress()
            .unwrap()
            .cut_by(Some(&cut));
        let surrogate_b64 = link.mint(1000, &destination, 60).unwrap();
        let request = EgressRequest {
            method: String::from("POST"),
            destination: destination.clone(),
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: b"{}".to_vec(),
            surrogate_b64,
        };
        let cutter = cut.clone();
        let cutting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            let at = Instant::now();
            cutter.cut();
            at
        });
        assert_eq!(
            link.forward(1000, &request).map(|_| ()),
            Err(Refusal::ended())
        );
        let returned = Instant::now();
        let cut_at = cutting.join().unwrap();
        assert!(
            returned - cut_at < Duration::from_secs(2),
            "the session waited {:?} after its run ended",
            returned - cut_at
        );
        let (ended, hung_up) = upstream.join().unwrap();
        assert_eq!(ended, Ok(0), "the upstream wasn't hung up on");
        assert!(
            hung_up - cut_at < Duration::from_secs(2),
            "the upstream was hung up on {:?} after the run ended",
            hung_up - cut_at
        );
        assert_eq!(
            link.mint(1000, &destination, 60),
            Err(Refusal::ended()),
            "something more was sent"
        );
        drop(link);
        // Held for a cut that came first: nothing is sent on it.
        let link = authority
            .connect()
            .unwrap()
            .egress()
            .unwrap()
            .cut_by(Some(&cut));
        assert_eq!(link.mint(1000, &destination, 60), Err(Refusal::ended()));
        // The authority serves on: a link no cut came for is answered.
        let link = authority.connect().unwrap().egress().unwrap();
        assert!(link.mint(1000, &destination, 60).is_ok());
        drop((link, authority));
        served.join().unwrap();
    }

    /// The authority refuses what the proxy would, and what no grant
    /// allows, whatever the broker asks; a connection whose egress isn't
    /// open mints nothing; an allowlist that doesn't resolve opens none.
    #[test]
    fn the_authority_refuses_what_no_grant_or_proxy_allows() {
        let config = egressing(
            "internal:localhost:443,internal:localhost:8443",
            &["localhost:443"],
        );
        let (shared, asked) = shared_with(config, &[("egress", b"c")], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        // Not opened: nothing minted.
        let unopened = authority.connect().unwrap();
        send(
            &unopened.stream,
            &Request::Mint {
                peer_uid: 1000,
                destination: String::from("localhost:443"),
                ttl_secs: 60,
            },
        )
        .unwrap();
        assert!(matches!(
            receive(&unopened.stream).unwrap(),
            Reply::Denied { refusal } if refusal.kind == RefusalKind::Failed
        ));
        let link = authority.connect().unwrap().egress().unwrap();
        // On the allowlist, granted to no agent: refused by the authority.
        let ungranted = link.mint(1000, "localhost:8443", 60).unwrap_err();
        assert_eq!(ungranted.kind, RefusalKind::NotAllowed);
        assert_eq!(ungranted.reason, "no agent is granted this destination");
        // A surrogate for another peer, or a forged one: refused.
        let surrogate_b64 = link.mint(1000, "localhost:443", 60).unwrap();
        let request = |surrogate_b64: String| EgressRequest {
            method: String::from("GET"),
            destination: String::from("localhost:443"),
            path: String::from("/"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64,
        };
        let refused = link.forward(1001, &request(surrogate_b64)).unwrap_err();
        assert_eq!(refused.kind, RefusalKind::BadSurrogate);
        let forged = link
            .forward(1000, &request(String::from("c3Vycm9nYXRl")))
            .unwrap_err();
        assert_eq!(forged.kind, RefusalKind::BadSurrogate);
        assert!(asked.lock().unwrap().is_empty(), "a credential was read");
        drop((unopened, link, authority));
        served.join().unwrap();
        // An allowlist that doesn't parse: the session's egress isn't
        // opened, and says why.
        let (shared, _) = shared_with(
            egressing("*.example.com:443", &[]),
            &[],
            None,
            FETCH_DEADLINE,
        );
        let (authority, served) = serving(shared);
        assert!(matches!(
            authority.connect().unwrap().egress(),
            Err(Error::Authority { .. })
        ));
        drop(authority);
        served.join().unwrap();
    }

    /// What a call cost, and what a model costs, are asked over the link,
    /// of `OpenRouter` alone, and only where the operator grants it; an
    /// answer out of step loses the link, as any does (#1054).
    #[test]
    fn a_calls_cost_is_asked_through_the_authority() {
        for (grants, refused) in [
            // Granted to no agent.
            (vec![], "no agent is granted this destination"),
            // Granted, and not on the allowlist.
            (vec!["openrouter.ai:443"], ""),
        ] {
            let config = egressing("internal:localhost:443", &grants);
            let (shared, asked) = shared_with(config, &[("egress", b"c")], None, FETCH_DEADLINE);
            let (authority, served) = serving(shared);
            let link = authority.connect().unwrap().egress().unwrap();
            let denied = link.cost_of("gen-1").unwrap_err();
            assert_eq!(denied.kind, RefusalKind::NotAllowed, "{denied:?}");
            assert!(denied.reason.contains(refused), "{denied:?}");
            // Refused, not lost.
            assert_eq!(link.cost_of("gen-1").unwrap_err(), denied);
            assert_eq!(link.price_of("qwen/a").unwrap_err(), denied);
            assert!(asked.lock().unwrap().is_empty(), "a credential was read");
            drop((link, authority));
            served.join().unwrap();
        }
        // What the authority answers, as the broker reads it.
        let (broker, theirs) = UnixStream::pair().unwrap();
        let link = link_waiting(broker, Duration::from_secs(10));
        let told = Some(Told {
            micro_usd: 903,
            wrote: Some(50),
        });
        let answering = std::thread::spawn(move || {
            for reply in [
                Reply::Cost { told },
                Reply::Cost { told: None },
                Reply::Ready,
            ] {
                let asked = read_frame(&theirs).unwrap();
                assert_eq!(asked, br#"{"request":"cost","id":"gen-1"}"#);
                send(&theirs, &reply).unwrap();
            }
        });
        assert_eq!(link.cost_of("gen-1"), Ok(told));
        assert_eq!(link.cost_of("gen-1"), Ok(None));
        assert_eq!(link.cost_of("gen-1"), Err(Refusal::failed(UNAVAILABLE)));
        answering.join().unwrap();
        assert!(link.lost.load(Ordering::SeqCst));
        let (broker, theirs) = UnixStream::pair().unwrap();
        let link = link_waiting(broker, Duration::from_secs(10));
        let price = Some(Offered {
            read: 1,
            written: 2,
            call: 3,
            most: 4,
        });
        let answering = std::thread::spawn(move || {
            for reply in [
                Reply::Price { price },
                Reply::Price { price: None },
                Reply::Cost { told },
            ] {
                let asked = read_frame(&theirs).unwrap();
                assert_eq!(asked, br#"{"request":"price","model":"qwen/a"}"#);
                send(&theirs, &reply).unwrap();
            }
        });
        assert_eq!(link.price_of("qwen/a"), Ok(price));
        assert_eq!(link.price_of("qwen/a"), Ok(None));
        assert_eq!(link.price_of("qwen/a"), Err(Refusal::failed(UNAVAILABLE)));
        answering.join().unwrap();
        assert!(link.lost.load(Ordering::SeqCst));
    }

    /// A link whose stream waits `wait` for each of the authority's frames.
    fn link_waiting(broker: UnixStream, wait: Duration) -> EgressLink {
        broker.set_read_timeout(Some(wait)).unwrap();
        EgressLink {
            stream: Mutex::new(broker),
            lost: AtomicBool::new(false),
            cut: None,
        }
    }

    /// The key a cell holds in place of a real one is the one the authority
    /// made, for the user, the place and the time asked.
    #[test]
    fn a_minted_surrogate_is_the_authoritys_own() {
        let (broker, theirs) = UnixStream::pair().unwrap();
        let answering = std::thread::spawn(move || {
            let asked = read_frame(&theirs).unwrap();
            let surrogate_b64 = String::from("bWFkZSB0aGVyZQ");
            send(&theirs, &Reply::Surrogate { surrogate_b64 }).unwrap();
            asked
        });
        let link = link_waiting(broker, Duration::from_secs(10));
        let minted = link.mint(1000, "localhost:443", 60);
        assert_eq!(minted.as_deref(), Ok("bWFkZSB0aGVyZQ"));
        let asked = Request::Mint {
            peer_uid: 1000,
            destination: String::from("localhost:443"),
            ttl_secs: 60,
        };
        let asked = serde_json::to_vec(&asked).unwrap();
        assert_eq!(answering.join().unwrap(), asked);
    }

    /// An answer that doesn't come in the time waited is said as that, and
    /// not as an authority that can't be reached: it took the request and
    /// is still there. The link is lost all the same, and nothing more is
    /// sent on it. So is an answer whose body stops coming.
    #[test]
    fn an_answer_that_does_not_come_in_time_is_said_as_that() {
        let wait = Duration::from_millis(150);
        // It takes the request and answers nothing.
        let (broker, theirs) = UnixStream::pair().unwrap();
        let stand_in = std::thread::spawn(move || {
            let _ = read_frame(&theirs);
            read_frame_or_eof(&theirs).unwrap()
        });
        let link = link_waiting(broker, wait);
        assert_eq!(
            link.mint(1000, "localhost:443", 60),
            Err(Refusal::no_answer())
        );
        assert_eq!(
            link.mint(1000, "localhost:443", 60),
            Err(Refusal::failed(UNAVAILABLE)),
            "lost"
        );
        drop(link);
        assert!(
            stand_in.join().unwrap().is_none(),
            "a request was sent after it was lost"
        );

        // It says an answer is coming, and its body doesn't.
        let (broker, theirs) = UnixStream::pair().unwrap();
        let stand_in = std::thread::spawn(move || {
            let _ = read_frame(&theirs);
            write_frame(
                &theirs,
                br#"{"reply":"answer","status":200,"headers":[],"parts":1}"#,
            )
            .unwrap();
            read_frame_or_eof(&theirs).unwrap()
        });
        let link = link_waiting(broker, wait);
        let request = EgressRequest {
            method: String::from("POST"),
            destination: String::from("localhost:443"),
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::from("s"),
        };
        assert_eq!(
            link.forward(1000, &request).map(|_| ()),
            Err(Refusal::no_answer())
        );
        drop(link);
        assert!(stand_in.join().unwrap().is_none());

        // An authority that's gone is still one that can't be reached.
        let (broker, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        let link = link_waiting(broker, wait);
        assert_eq!(
            link.mint(1000, "localhost:443", 60),
            Err(Refusal::failed(UNAVAILABLE))
        );
        assert_eq!(Refusal::no_answer().kind, RefusalKind::NoAnswer);
        assert_ne!(Refusal::no_answer(), Refusal::failed(UNAVAILABLE));
    }

    /// A link answered out of step is lost: nothing more is sent on it.
    /// A connection the authority can't be handed loses the authority.
    #[test]
    fn a_link_or_an_authority_that_breaks_off_is_lost() {
        let (broker, theirs) = UnixStream::pair().unwrap();
        let stand_in = std::thread::spawn(move || {
            let _ = read_frame(&theirs);
            write_frame(&theirs, br#"{"reply":"ready"}"#).unwrap();
            let _ = read_frame(&theirs);
            write_frame(&theirs, br#"{"reply":"ready"}"#).unwrap();
            read_frame_or_eof(&theirs).unwrap()
        });
        let link = Connection::over(broker).unwrap().egress().unwrap();
        let unavailable = Err(Refusal::failed(UNAVAILABLE));
        assert_eq!(link.mint(1000, "localhost:443", 60), unavailable);
        assert_eq!(link.mint(1000, "localhost:443", 60), unavailable, "lost");
        drop(link);
        assert!(
            stand_in.join().unwrap().is_none(),
            "a request was sent after it was lost"
        );
        // An egress answered out of step isn't opened.
        let (broker, theirs) = UnixStream::pair().unwrap();
        std::thread::spawn(move || {
            let _ = read_frame(&theirs);
            write_frame(&theirs, br#"{"reply":"surrogate","surrogate_b64":"x"}"#).unwrap();
        });
        assert!(Connection::over(broker).unwrap().egress().is_err());
        // An authority that's gone: no connection is handed over, ever.
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        let authority = Authority::over(ours);
        assert!(authority.connect().is_err());
        let lost = authority.connect().unwrap_err().to_string();
        assert!(lost.contains("lost"), "{lost}");
        assert_eq!(authority.search("q"), Err(String::from(UNAVAILABLE)));
    }

    /// An authority that runs but can't be handed a connection is told the
    /// broker is gone, so it ends, and the broker with it (#1240).
    #[test]
    fn an_authority_that_cant_be_reached_is_ended() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let authority = Authority::over(ours);
        let _held = authority.connect().unwrap();
        // It takes no more connections, though its end is open: what it
        // sends still goes.
        theirs.shutdown(std::net::Shutdown::Read).unwrap();
        let mut sends = &theirs;
        std::io::Write::write_all(&mut sends, b"x").unwrap();
        assert!(authority.connect().is_err());
        assert!(
            std::io::Write::write_all(&mut sends, b"x").is_err(),
            "the broker's end is closed, so the authority ends"
        );
    }

    /// WO-072: the broker waits for each of the authority's answers past
    /// the longest upstream read the authority makes, and no longer: a
    /// quiet authority is given up on at its wait. 330 s is the
    /// authority's own upstream read, 300 s, and half a minute.
    #[test]
    fn a_quiet_authoritys_answer_is_given_up_on_at_its_wait() {
        assert_eq!(ANSWER_TIMEOUT, Duration::from_secs(330));
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let connection = Connection::over(ours).unwrap();
        assert_eq!(
            connection.stream.read_timeout().unwrap(),
            Some(ANSWER_TIMEOUT)
        );
        let (ours, theirs) = UnixStream::pair().unwrap();
        // Quiet until the test is done, or 10 s at most: a wait ignored
        // fails, never hangs.
        let (done, quiet_until) = mpsc::channel::<()>();
        let quiet = std::thread::spawn(move || {
            let _ = quiet_until.recv_timeout(Duration::from_secs(10));
            drop(theirs);
        });
        let connection = Connection::over_within(ours, Duration::from_millis(300)).unwrap();
        let started = Instant::now();
        assert_eq!(connection.search("q"), Err(String::from(UNAVAILABLE)));
        let waited = started.elapsed();
        drop(done);
        quiet.join().unwrap();
        // A socket's receive timeout counts in the kernel's ticks, and can
        // end up to one tick early.
        assert!(waited >= Duration::from_millis(250), "{waited:?}");
        assert!(waited < Duration::from_secs(2), "at its wait: {waited:?}");
    }

    /// A search's answer is checked: a bad url isn't trusted, and anything
    /// but results or a refusal is the authority being unavailable.
    #[test]
    fn a_searchs_answer_is_checked() {
        let answered = |answer: &'static [u8]| {
            let (broker, theirs) = UnixStream::pair().unwrap();
            std::thread::spawn(move || {
                let _ = read_frame(&theirs);
                write_frame(&theirs, answer).unwrap();
            });
            Connection::over(broker).unwrap().search("q")
        };
        assert_eq!(
            answered(
                br#"{"reply":"results","hits":[{"title":"x","url":"http://plain.example/","snippet":"y"}]}"#
            ),
            Err(String::from("the egress authority answered a bad result"))
        );
        assert_eq!(
            answered(br#"{"reply":"refused","reason":"search is off"}"#),
            Err(String::from("search is off"))
        );
        assert_eq!(
            answered(br#"{"reply":"ready"}"#),
            Err(String::from(UNAVAILABLE))
        );
        assert_eq!(answered(b"not json"), Err(String::from(UNAVAILABLE)));
    }

    /// A body moves in parts of at most `PART_BYTES`, to its bound; more
    /// parts, a larger part, or more bytes are refused. An answer whose
    /// headers don't fit a frame is refused whole.
    #[test]
    fn bodies_move_in_bounded_parts() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        for part in [&b"ab"[..], b"cd"] {
            write_frame(&ours, part).unwrap();
        }
        assert_eq!(read_parts(&theirs, 2, PART_BYTES + 4).unwrap(), b"abcd");
        let (ours, theirs) = UnixStream::pair().unwrap();
        theirs
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        // More parts than the bound allows, however small: refused before
        // any is read.
        for _ in 0..3 {
            write_frame(&ours, b"").unwrap();
        }
        assert!(
            read_parts(&theirs, 3, PART_BYTES).is_err(),
            "too many parts"
        );
        for _ in 0..3 {
            assert_eq!(read_frame(&theirs).unwrap(), b"", "a part was read");
        }
        write_frame(&ours, &vec![0; PART_BYTES + 1]).unwrap();
        assert!(
            read_parts(&theirs, 1, 4 * PART_BYTES).is_err(),
            "a part too large"
        );
        write_frame(&ours, b"abcde").unwrap();
        assert!(
            read_parts(&theirs, 1, 4).is_err(),
            "more bytes than the bound"
        );
        assert_eq!(read_parts(&theirs, 0, 0).unwrap(), b"");
        // Headers too large for a frame: refused, nothing else sent.
        let answer = EgressResponse {
            status: 200,
            headers: vec![(String::from("X-Big"), "v".repeat(70 * 1024))],
            body: b"body".to_vec(),
        };
        answer_with(&ours, answer).unwrap();
        drop(ours);
        assert!(matches!(
            receive(&theirs).unwrap(),
            Reply::Denied { refusal } if refusal == Refusal::failed("the answer's headers don't fit a frame")
        ));
        assert!(read_frame_or_eof(&theirs).unwrap().is_none());
    }

    /// A request that doesn't parse ends its connection, and only it.
    #[test]
    fn a_request_that_does_not_parse_ends_its_connection() {
        let (shared, _) = shared_with(searching(), &[], None, FETCH_DEADLINE);
        let (broker, theirs) = UnixStream::pair().unwrap();
        write_frame(&broker, br#"{"request":"steal"}"#).unwrap();
        assert!(serve_connection(&theirs, &shared).is_err());
        let (broker, theirs) = UnixStream::pair().unwrap();
        drop(broker);
        assert!(serve_connection(&theirs, &shared).is_ok());
        assert!(gone("x").to_string().contains("cannot be reached: x"));
    }

    /// `open_proxy` and `granted`, called directly.
    #[test]
    fn a_sessions_proxy_is_its_own_and_reaches_only_grants() {
        let (shared, _) = shared_with(
            egressing("internal:localhost:443", &["localhost:443"]),
            &[],
            None,
            FETCH_DEADLINE,
        );
        let first = open_proxy(&shared).unwrap();
        let second = open_proxy(&shared).unwrap();
        assert!(std::ptr::eq(first.allowlist(), second.allowlist()));
        let surrogate_b64 = first.mint_surrogate(1000, "localhost:443", 60).unwrap();
        let request = EgressRequest {
            method: String::from("GET"),
            destination: String::from("localhost:443"),
            path: String::from("/"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64,
        };
        assert!(matches!(
            second.forward(1000, &request),
            Err(hatchling_egress::Error::InvalidSurrogate)
        ));
        assert!(granted(&shared, Some(&first), "localhost:443").is_ok());
        assert_eq!(
            granted(&shared, Some(&first), "elsewhere.example:443")
                .map(|_| ())
                .unwrap_err()
                .kind,
            RefusalKind::NotAllowed
        );
        let none: Option<&Proxy<Fetcher>> = None;
        assert_eq!(
            granted(&shared, none, "localhost:443")
                .map(|_| ())
                .unwrap_err()
                .kind,
            RefusalKind::Failed
        );
    }

    /// A vendor upstream for one request: it answers `ok`, and returns
    /// what it was sent.
    fn vendor_once() -> (u16, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut seen = Vec::new();
            let mut byte = [0_u8; 1];
            while !seen.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                seen.extend_from_slice(&byte);
            }
            let mut body = [0_u8; 2];
            stream.read_exact(&mut body).unwrap();
            seen.extend_from_slice(&body);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
            String::from_utf8(seen).unwrap()
        });
        (port, handle)
    }

    /// A harness run's relay serves in the authority: the vendor from its
    /// own configuration, the key from the keeper, the cell's surrogate
    /// swapped for it, and the count back to the broker. A harness with no
    /// vendor, or no key stored, is refused before it starts.
    #[test]
    fn a_harness_runs_relay_serves_in_the_authority_with_the_key_it_reads() {
        let (port, vendor) = vendor_once();
        let destination = format!("localhost:{port}");
        let allowlist = hatchling_egress::Allowlist::parse(&format!("local:{destination}"));
        let (mut shared, asked) = shared_with(
            crate::api_auth::tests::owner_config(None),
            &[("harness", b" sk-real-zq-5\n")],
            None,
            FETCH_DEADLINE,
        );
        shared.vendors.insert(
            String::from("claude-code"),
            Vendor {
                wire: crate::harness_relay::Wire::Anthropic,
                destination,
                allowlist: Arc::new(allowlist.unwrap()),
                tls: TlsClient::bundled().unwrap(),
            },
        );
        let (authority, served) = serving(shared);
        assert_eq!(
            authority
                .connect()
                .unwrap()
                .relay("codex-cli", "s")
                .unwrap()
                .unwrap_err(),
            "\"codex-cli\" is not a harness with a vendor API configured"
        );
        let pending = authority
            .connect()
            .unwrap()
            .relay("claude-code", "sk-surrogate-zq")
            .unwrap()
            .unwrap();
        let dir = crate::api_auth::tests::scratch("authority-relay");
        let handoff_path = dir.0.join("relay.sock");
        let handoff = UnixListener::bind(&handoff_path).unwrap();
        let meter = Arc::new(Counting::default());
        let relay = pending
            .start(&handoff, Duration::from_secs(30), meter.clone())
            .unwrap();
        // The cell hands its listener over; the CLI asks through it.
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let cell_port = cell.local_addr().unwrap().port();
        let to_handoff = UnixStream::connect(&handoff_path).unwrap();
        hatchling_sys::net::send_fd(to_handoff.as_fd(), cell.as_fd()).unwrap();
        let mut cli = std::net::TcpStream::connect(("127.0.0.1", cell_port)).unwrap();
        cli.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        cli.write_all(
            b"POST /v1/messages HTTP/1.1\r\nx-api-key: sk-surrogate-zq\r\nContent-Length: 2\r\n\r\n{}",
        )
        .unwrap();
        let mut answer = String::new();
        cli.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("ok"), "{answer}");
        let seen = vendor.join().unwrap();
        assert!(seen.contains("x-api-key: sk-real-zq-5\r\n"), "{seen}");
        assert!(!seen.contains("sk-surrogate-zq"), "{seen}");
        assert_eq!(
            relay.finish(),
            (
                RelayCount {
                    forwarded: 1,
                    refused: 0
                },
                None
            )
        );
        assert_eq!(*asked.lock().unwrap(), ["harness"]);
        // The broker was asked before it went, and told it was counted.
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
        let kept = meter.kept.lock().unwrap().clone();
        assert_eq!(kept.len(), 1, "{kept:?}");
        let line = kept.first().unwrap();
        assert!(line.contains(r#""model":"unnamed model""#), "{line}");
        // And what the relay decided reached the broker.
        assert_eq!(*meter.decided.lock().unwrap(), [EgressVerdict::Allowed]);
        drop((to_handoff, cell, authority));
        served.join().unwrap();
    }

    /// Past the owner's limit, a relay in the authority refuses a counted
    /// call the broker says may not go (WO-066), and it never reaches the
    /// vendor. Counting tokens costs nothing: it isn't asked for.
    #[test]
    fn a_relay_in_the_authority_asks_the_broker_before_each_counted_call() {
        let (port, vendor) = vendor_once();
        let destination = format!("localhost:{port}");
        let allowlist = hatchling_egress::Allowlist::parse(&format!("local:{destination}"));
        let (mut shared, _) = shared_with(
            crate::api_auth::tests::owner_config(None),
            &[("harness", b" sk-real-zq-5\n")],
            None,
            FETCH_DEADLINE,
        );
        shared.vendors.insert(
            String::from("claude-code"),
            Vendor {
                wire: crate::harness_relay::Wire::Anthropic,
                destination,
                allowlist: Arc::new(allowlist.unwrap()),
                tls: TlsClient::bundled().unwrap(),
            },
        );
        let (authority, served) = serving(shared);
        let pending = authority
            .connect()
            .unwrap()
            .relay("claude-code", "sk-surrogate-zq")
            .unwrap()
            .unwrap();
        let dir = crate::api_auth::tests::scratch("authority-relay-meter");
        let handoff_path = dir.0.join("relay.sock");
        let handoff = UnixListener::bind(&handoff_path).unwrap();
        let meter = Arc::new(Counting {
            refusing: Some(String::from("You've reached the daily limit you set.")),
            ..Counting::default()
        });
        let relay = pending
            .start(&handoff, Duration::from_secs(30), meter.clone())
            .unwrap();
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let cell_port = cell.local_addr().unwrap().port();
        let to_handoff = UnixStream::connect(&handoff_path).unwrap();
        hatchling_sys::net::send_fd(to_handoff.as_fd(), cell.as_fd()).unwrap();
        let ask = |path: &str| {
            let mut cli = std::net::TcpStream::connect(("127.0.0.1", cell_port)).unwrap();
            cli.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let head = format!(
                "POST {path} HTTP/1.1\r\nx-api-key: sk-surrogate-zq\r\nContent-Length: 2\r\n\r\n{{}}"
            );
            cli.write_all(head.as_bytes()).unwrap();
            let mut answer = String::new();
            cli.read_to_string(&mut answer).unwrap();
            answer
        };
        let refused = ask("/v1/messages");
        assert!(refused.starts_with("HTTP/1.1 403 "), "{refused}");
        assert!(refused.contains("reached the daily limit"), "{refused}");
        let free = ask("/v1/messages/count_tokens");
        assert!(free.starts_with("HTTP/1.1 200"), "{free}");
        let seen = vendor.join().unwrap();
        assert!(
            seen.starts_with("POST /v1/messages/count_tokens "),
            "{seen}"
        );
        assert_eq!(
            relay.finish(),
            (
                RelayCount {
                    forwarded: 1,
                    refused: 1
                },
                None
            )
        );
        assert_eq!(meter.asked.load(Ordering::SeqCst), 1);
        assert!(meter.kept.lock().unwrap().is_empty());
        assert_eq!(
            *meter.decided.lock().unwrap(),
            [EgressVerdict::OverLimit, EgressVerdict::Allowed]
        );
        drop((to_handoff, cell, authority));
        served.join().unwrap();
    }

    /// The broker's end of a relay's connection, answering with `meter` on
    /// a thread of its own; the authority's end, and the thread.
    fn metering(meter: Arc<Counting>) -> (UnixStream, JoinHandle<(RelayCount, Option<String>)>) {
        let (broker, authority) = UnixStream::pair().unwrap();
        authority
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let metering = std::thread::spawn(move || {
            let writer = Mutex::new(broker.try_clone().unwrap());
            meter_relay(&broker, &writer, meter.as_ref())
        });
        (authority, metering)
    }

    /// The next frame the broker sent on `authority`, as JSON.
    fn sent_frame(authority: &UnixStream) -> serde_json::Value {
        serde_json::from_slice(&read_frame_or_eof(authority).unwrap().unwrap()).unwrap()
    }

    /// The broker answers a relay's asks with its meter (WO-066): each
    /// call let go has a ticket, ended when the relay says the call is
    /// spent, and kept when it was counted. A spent call it never let go is
    /// kept all the same. Those left when the relay ends are let go with
    /// it.
    #[test]
    fn the_broker_holds_each_call_a_relay_lets_go_until_it_is_spent() {
        let meter = Arc::new(Counting::default());
        let (authority, metering) = metering(Arc::clone(&meter));
        for ask in [7, 8] {
            let estimate = Call::default();
            send(&authority, &Reply::Ask { ask, estimate }).unwrap();
            assert_eq!(
                sent_frame(&authority),
                serde_json::json!({"request": "go", "ask": ask, "refused": null, "in_flight": false})
            );
        }
        for ask in [7, 99] {
            let call = Some(Call::default());
            send(&authority, &Reply::Spent { ask, call }).unwrap();
        }
        let relayed = Reply::Relayed {
            forwarded: 2,
            refused: 0,
            problem: None,
        };
        send(&authority, &relayed).unwrap();
        let count = RelayCount {
            forwarded: 2,
            refused: 0,
        };
        assert_eq!(metering.join().unwrap(), (count, None));
        // Ask 7's ticket, then the stray spent call's none, then ask 8's,
        // left when the relay ended.
        assert_eq!(*meter.ended.lock().unwrap(), [1, 0, 2]);
        assert_eq!(meter.kept.lock().unwrap().len(), 2);
    }

    /// A call the broker holds back only until calls in flight end is told
    /// to the relay as such, so it can be asked again (WO-066); it was
    /// never let go, so nothing is ended.
    #[test]
    fn a_relay_is_told_when_a_call_waits_for_calls_in_flight() {
        let told = "Model calls already under way may take you to it.";
        let busy = Arc::new(Counting {
            refusing: Some(String::from(told)),
            in_flight: true,
            ..Counting::default()
        });
        let (authority, metering) = metering(Arc::clone(&busy));
        let estimate = Call::default();
        send(&authority, &Reply::Ask { ask: 1, estimate }).unwrap();
        assert_eq!(
            sent_frame(&authority),
            serde_json::json!({"request": "go", "ask": 1, "refused": told, "in_flight": true})
        );
        drop(authority);
        assert!(metering.join().unwrap().1.is_some());
        assert!(busy.ended.lock().unwrap().is_empty());
    }

    /// An authority that asks and never says a call is spent holds at most
    /// [`MAX_ASKS`] calls: the next ask is refused, and asks again once
    /// one is spent. Those held are let go when the relay ends.
    #[test]
    fn a_relays_asks_hold_at_most_max_asks_calls() {
        let meter = Arc::new(Counting::default());
        let (authority, metering) = metering(Arc::clone(&meter));
        let asking = |ask: u64| {
            let estimate = Call::default();
            send(&authority, &Reply::Ask { ask, estimate }).unwrap();
            sent_frame(&authority).get("refused").cloned().unwrap()
        };
        for number in 1..=64 {
            assert_eq!(asking(number), serde_json::Value::Null, "{number}");
        }
        assert_eq!(
            asking(65),
            serde_json::json!("too many calls are waiting to be counted")
        );
        send(&authority, &Reply::Spent { ask: 1, call: None }).unwrap();
        assert_eq!(asking(66), serde_json::Value::Null);
        drop(authority);
        assert!(metering.join().unwrap().1.is_some());
        assert_eq!(meter.asked.load(Ordering::SeqCst), 65);
        assert_eq!(meter.ended.lock().unwrap().len(), 65);
    }

    /// A relay the broker drops unfinished is stopped by the authority,
    /// which hears the relay's connection close: the cell's listener
    /// closes with it.
    #[test]
    fn a_relay_dropped_unfinished_is_stopped_by_the_authority() {
        let (mut shared, _) = shared_with(
            crate::api_auth::tests::owner_config(None),
            &[("harness", b" sk-real-zq-5\n")],
            None,
            FETCH_DEADLINE,
        );
        let allowlist = hatchling_egress::Allowlist::parse("local:localhost:1").unwrap();
        shared.vendors.insert(
            String::from("claude-code"),
            Vendor {
                wire: crate::harness_relay::Wire::Anthropic,
                destination: String::from("localhost:1"),
                allowlist: Arc::new(allowlist),
                tls: TlsClient::bundled().unwrap(),
            },
        );
        let (authority, served) = serving(shared);
        let pending = authority
            .connect()
            .unwrap()
            .relay("claude-code", "sk-surrogate-zq")
            .unwrap()
            .unwrap();
        let dir = crate::api_auth::tests::scratch("authority-relay-dropped");
        let handoff_path = dir.0.join("relay.sock");
        let handoff = UnixListener::bind(&handoff_path).unwrap();
        let relay = pending
            .start(
                &handoff,
                Duration::from_secs(30),
                Arc::new(Counting::default()),
            )
            .unwrap();
        let cell = TcpListener::bind("127.0.0.1:0").unwrap();
        let cell_port = cell.local_addr().unwrap().port();
        let to_handoff = UnixStream::connect(&handoff_path).unwrap();
        hatchling_sys::net::send_fd(to_handoff.as_fd(), cell.as_fd()).unwrap();
        drop(cell);
        // Serving: a call outside the vendor's API is answered, and refused.
        let mut cli = std::net::TcpStream::connect(("127.0.0.1", cell_port)).unwrap();
        cli.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        cli.write_all(b"GET /elsewhere HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        cli.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        drop(relay);
        let until = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", cell_port)).is_ok() {
            assert!(Instant::now() < until, "the relay still serves");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop((to_handoff, authority));
        served.join().unwrap();
    }

    /// A relay for a harness that isn't one, or whose key isn't stored, is
    /// refused, in words for the run's report.
    #[test]
    fn a_relay_is_refused_without_its_harness_or_its_key() {
        let (mut shared, _) = shared_with(
            crate::api_auth::tests::owner_config(None),
            &[],
            None,
            FETCH_DEADLINE,
        );
        let allowlist = hatchling_egress::Allowlist::parse("local:localhost:1").unwrap();
        shared.vendors.insert(
            String::from("claude-code"),
            Vendor {
                wire: crate::harness_relay::Wire::Anthropic,
                destination: String::from("localhost:1"),
                allowlist: Arc::new(allowlist),
                tls: TlsClient::bundled().unwrap(),
            },
        );
        let (refused, _) = ready_relay(&shared, "claude-code", String::from("s"));
        assert!(matches!(
            refused,
            Reply::Refused { reason } if reason == "the vendor key is not in the vault: store it as the secret harness-claude-code"
        ));
        let (unknown, none) = ready_relay(&shared, "vim", String::from("s"));
        assert!(none.is_none());
        assert!(
            matches!(unknown, Reply::Refused { reason } if reason == "\"vim\" is not a harness with a vendor API configured")
        );
    }

    /// A vendor key that a header can't carry makes no relay ready, so
    /// nothing is sent with it: the refusal names the secret, never what it
    /// holds (#959).
    #[test]
    fn a_vendor_key_no_header_carries_makes_no_relay_ready() {
        let bad: [&'static [(&'static str, &'static [u8])]; 4] = [
            &[("harness", b"sk-zq-7\nX: 1")],
            &[("harness", b"sk-zq-7\rX: 1")],
            &[("harness", b"sk-zq-7\0")],
            &[("harness", b" \n")],
        ];
        for held in bad {
            let (mut shared, _) = shared_with(
                crate::api_auth::tests::owner_config(None),
                held,
                None,
                FETCH_DEADLINE,
            );
            let allowlist = hatchling_egress::Allowlist::parse("local:localhost:1").unwrap();
            shared.vendors.insert(
                String::from("claude-code"),
                Vendor {
                    wire: crate::harness_relay::Wire::Anthropic,
                    destination: String::from("localhost:1"),
                    allowlist: Arc::new(allowlist),
                    tls: TlsClient::bundled().unwrap(),
                },
            );
            let (reply, ready) = ready_relay(&shared, "claude-code", String::from("s"));
            assert!(ready.is_none(), "{held:?}");
            let Reply::Refused { reason } = reply else {
                unreachable!("not refused: {held:?}")
            };
            let names = "the vendor key stored as the secret harness-claude-code can't be sent";
            assert!(reason.starts_with(names), "it doesn't say which");
            assert!(!reason.contains("sk-zq-7"), "it says what it holds");
        }
    }

    /// The log says which destination's credential a header can't carry,
    /// and never what the credential holds (#959).
    #[test]
    fn a_credential_no_header_carries_is_logged_by_its_destination() {
        // Held, and never answered: nothing connects to it.
        let held = TcpListener::bind("127.0.0.1:0").unwrap();
        let destination = format!("localhost:{}", held.local_addr().unwrap().port());
        let fetch: Fetcher = |_| Some(Zeroizing::new(b"sk-zq-8\0tail".to_vec()));
        let proxy = Proxy::new(&format!("local:{destination}"), fetch).unwrap();
        let request = EgressRequest {
            method: String::from("GET"),
            destination: destination.clone(),
            path: String::from("/v1/models"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: proxy.mint_surrogate(1000, &destination, 60).unwrap(),
        };
        let logged = crate::test_log::captured(|| {
            assert!(matches!(
                proxy.forward(1000, &request),
                Err(hatchling_egress::Error::UpstreamFailed)
            ));
        });
        let line = logged
            .lines()
            .find(|line| line.contains("can't go in a header"))
            .unwrap_or_else(|| unreachable!("not said: {logged}"));
        assert!(line.contains(&destination), "{line}");
        assert!(!logged.contains("sk-zq-8"), "{logged}");
    }

    /// A relay is started only once made ready, and finished only once
    /// started; the handoff socket is taken either way, so the
    /// connection stays in step.
    #[test]
    fn a_relay_runs_its_steps_in_order() {
        let (shared, _) = shared_with(searching(), &[], None, FETCH_DEADLINE);
        let (authority, served) = serving(shared);
        let connection = authority.connect().unwrap();
        let dir = crate::api_auth::tests::scratch("authority-relay-order");
        let handoff = UnixListener::bind(dir.0.join("relay.sock")).unwrap();
        let unready = PendingRelay { connection };
        assert!(matches!(
            unready.start(&handoff, Duration::from_secs(1), Arc::new(Counting::default())),
            Err(Error::Authority { reason }) if reason == "no relay was made ready"
        ));
        let unstarted =
            AuthorityRelay::metered(authority.connect().unwrap(), Arc::new(Counting::default()))
                .unwrap();
        let (count, problem) = unstarted.finish();
        assert_eq!(count, RelayCount::default());
        assert!(problem.is_some_and(|problem| problem.contains("no relay was started")));
        assert!(matches!(
            finish_relay(&mut Relaying::None),
            Reply::Failed { reason } if reason == "no relay was started"
        ));
        assert!(
            out_of_step()
                .to_string()
                .contains("it answered out of step")
        );
        // Started with nothing made ready: the handoff is taken all the
        // same, and refused.
        let (ours, theirs) = UnixStream::pair().unwrap();
        hatchling_sys::net::send_fd(ours.as_fd(), handoff.as_fd()).unwrap();
        assert!(matches!(
            start_relay(
                &theirs,
                &Arc::new(Mutex::new(theirs.try_clone().unwrap())),
                &mut Relaying::None,
                1
            )
            .unwrap(),
            Reply::Failed { reason } if reason == "no relay was made ready"
        ));
        drop(authority);
        served.join().unwrap();
    }

    /// A relay serves what its run asks, up to two hours: a backstop
    /// past any run's timeout and its grace (WO-072).
    #[test]
    fn a_relay_serves_what_it_asks_up_to_two_hours() {
        assert_eq!(relay_time(0), Duration::ZERO);
        assert_eq!(relay_time(600), Duration::from_secs(600));
        assert_eq!(relay_time(7200), Duration::from_secs(7200));
        assert_eq!(relay_time(7201), Duration::from_secs(7200));
        assert_eq!(relay_time(u64::MAX), Duration::from_secs(7200));
    }

    /// While a relay serves, its connection is its: only the broker's
    /// answers to its asks, and its end, are read. Anything else is
    /// refused, and a `Start`'s handoff socket taken all the same, so the
    /// connection stays in step.
    #[test]
    fn while_a_relay_serves_only_its_answers_and_its_end_are_read() {
        assert!(!out_of_turn(&Relaying::None, &Request::Egress));
        let dir = crate::api_auth::tests::scratch("authority-relay-turn");
        let handoff = UnixListener::bind(dir.0.join("relay.sock")).unwrap();
        let allowlist = hatchling_egress::Allowlist::parse("local:localhost:1").unwrap();
        let relay = Relay::start(
            handoff,
            Vendor {
                wire: crate::harness_relay::Wire::Anthropic,
                destination: String::from("localhost:1"),
                allowlist: Arc::new(allowlist),
                tls: TlsClient::bundled().unwrap(),
            },
            Zeroizing::new(String::from("s")),
            Zeroizing::new(String::from("k")),
            Arc::new(Counting::default()),
            Instant::now() + Duration::from_secs(1),
        );
        let (answers, _asked) = mpsc::channel();
        let mut serving = Relaying::Serving(relay, answers);
        assert!(out_of_turn(&serving, &Request::Egress));
        assert!(out_of_turn(&serving, &Request::Start { seconds: 1 }));
        assert!(!out_of_turn(&serving, &Request::Finish));
        assert!(!out_of_turn(
            &serving,
            &Request::Go {
                ask: 1,
                refused: None,
                in_flight: false,
            }
        ));
        assert!(matches!(
            finish_relay(&mut serving),
            Reply::Relayed {
                forwarded: 0,
                refused: 0,
                ..
            }
        ));
        // A `Start` out of turn: refused, its socket taken, the next
        // request read in step.
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        theirs
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let socket = UnixListener::bind(dir.0.join("again.sock")).unwrap();
        hatchling_sys::net::send_fd(ours.as_fd(), socket.as_fd()).unwrap();
        send(&ours, &Request::Finish).unwrap();
        let writer = Mutex::new(theirs.try_clone().unwrap());
        refuse_out_of_turn(&theirs, &writer, &Request::Start { seconds: 1 }).unwrap();
        assert!(matches!(
            receive(&ours).unwrap(),
            Reply::Failed { reason } if reason == "a relay is serving on this connection"
        ));
        let next = read_frame_or_eof(&theirs).unwrap().unwrap();
        assert!(matches!(
            serde_json::from_slice::<Request>(&next).unwrap(),
            Request::Finish
        ));
        // Anything else is refused, and nothing taken.
        send(&ours, &Request::Finish).unwrap();
        refuse_out_of_turn(&theirs, &writer, &Request::Egress).unwrap();
        assert!(matches!(receive(&ours).unwrap(), Reply::Failed { .. }));
        let next = read_frame_or_eof(&theirs).unwrap().unwrap();
        assert!(matches!(
            serde_json::from_slice::<Request>(&next).unwrap(),
            Request::Finish
        ));
    }

    /// A relay in the authority asks the broker before each counted call,
    /// and waits for the answer to that ask, past any to an earlier one
    /// come too late. Once the run has ended, nobody answers, and the call
    /// is refused at once. Each call counted is told to the broker.
    #[test]
    fn a_relay_asks_the_broker_and_waits_for_its_own_answer() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (answers, asked) = mpsc::channel();
        let meter = BrokerMeter {
            writer: Arc::new(Mutex::new(theirs)),
            asked: Mutex::new((0, asked)),
        };
        let unchecked = Refused {
            told: String::from("the owner's usage limits couldn't be checked"),
            in_flight: false,
            unchecked: true,
        };
        let estimate = Call::default();
        answers
            .send((0, Some(String::from("late")), false))
            .unwrap();
        answers.send((1, None, false)).unwrap();
        assert_eq!(meter.allows(&estimate), Ok(1));
        assert!(matches!(
            receive(&ours).unwrap(),
            Reply::Ask { ask: 1, estimate: asked } if asked == estimate
        ));
        let reached = String::from("You've reached the daily limit you set.");
        answers.send((2, Some(reached.clone()), false)).unwrap();
        assert_eq!(
            meter.allows(&estimate),
            Err(Refused {
                told: reached,
                in_flight: false,
                unchecked: false
            })
        );
        assert!(matches!(receive(&ours).unwrap(), Reply::Ask { ask: 2, .. }));
        // Held back until calls in flight end: it says so.
        let busy = String::from("Model calls already under way may take you to it.");
        answers.send((3, Some(busy.clone()), true)).unwrap();
        assert_eq!(
            meter.allows(&estimate),
            Err(Refused {
                told: busy,
                in_flight: true,
                unchecked: false
            })
        );
        assert!(matches!(receive(&ours).unwrap(), Reply::Ask { ask: 3, .. }));
        drop(answers);
        let since = Instant::now();
        assert_eq!(meter.allows(&estimate), Err(unchecked.clone()));
        assert!(since.elapsed() < ASK_TIMEOUT);
        assert!(matches!(receive(&ours).unwrap(), Reply::Ask { ask: 4, .. }));
        // Unanswered: let go, should the broker have let it go late.
        assert!(matches!(
            receive(&ours).unwrap(),
            Reply::Spent { ask: 4, call: None }
        ));
        meter.ended(1, Some(Call::default()));
        assert!(matches!(
            receive(&ours).unwrap(),
            Reply::Spent { ask: 1, call: Some(call) } if call == Call::default()
        ));
        // The broker gone: unchecked, and refused.
        drop(ours);
        assert_eq!(meter.allows(&estimate), Err(unchecked));
    }

    #[test]
    fn the_authority_runs_only_as_the_broker_starts_it() {
        let failure = format!("{:?}", ExitCode::FAILURE);
        assert_eq!(format!("{:?}", egress_authority_main()), failure);
        assert_eq!(format!("{:?}", refuse_to_run("why")), failure);
    }
}
