//! Plain HTTP to a local model endpoint, over a connection
//! the proxy has verified is loopback.
//!
//! "Local" is a claim, not a fact. The allowlist pins a local
//! endpoint's `localhost` to the loopback addresses it resolved to at
//! startup (see [`crate::allowlist`]); this module connects only to
//! those pinned addresses, never to a fresh lookup, and then checks
//! the connection itself: connect, then verify, with the peer the
//! kernel reports (`getpeername`) required to be a pinned loopback
//! address before a single request byte is written. Resolving and then
//! connecting would leave a window between the check and the use.
//!
//! The client is deliberately small: one HTTP/1.1 request per
//! connection (`Connection: close`), `GET` or `POST` only, and a
//! response read under a bound on every line, the head, and the body,
//! whether the body is length-delimited, chunked, or runs to the close.
//! Anything it does not understand fails closed.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::allowlist::is_pinned_loopback;
use crate::events::EventCount;
use crate::proxy::{EgressRequest, EgressResponse, MAX_RESPONSE_BYTES, MAX_STREAM_RESPONSE_BYTES};
use crate::{Error, Result};

/// How long the proxy waits to connect to a local endpoint.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a forward waits for a local model's server that takes no
/// connection yet, before it fails (#539).
///
/// One that has just started, or started again, can take a while to
/// listen; asking again costs nothing, as no request has been sent.
pub const STARTING: Duration = Duration::from_secs(30);

/// The longest pause between tries while a local model's server starts.
const STARTING_PAUSE: Duration = Duration::from_millis(500);

/// How long the proxy waits on a local endpoint's reads and writes.
/// Longer than the cloud path's: a model on a desktop CPU may think
/// for minutes. Still a bound, so the session is never held forever.
pub const IO_TIMEOUT: Duration = Duration::from_secs(300);

/// The most a forward to a local model takes in all, however its upstream
/// trickles (#684).
///
/// It leaves room for a long answer, under a chat run's 30 minutes, whose
/// end cuts it anyway. A run with nobody there has 10, which end it first.
pub const FORWARD_TIME: Duration = Duration::from_secs(20 * 60);

/// A reader that stops at a time: a read once it's past fails, so an
/// upstream trickling a byte at a time can't hold a forward open past it.
/// One read can overshoot it by its own timeout, which bounds a read.
pub(crate) struct Within<R> {
    inner: R,
    at: std::time::Instant,
}

impl<R: Read> Read for Within<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if std::time::Instant::now() >= self.at {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "past the forward's time",
            ));
        }
        self.inner.read(buffer)
    }
}

/// `inner`, read for at most `time` from now.
pub(crate) fn within<R: Read>(inner: R, time: Duration) -> Within<R> {
    let now = std::time::Instant::now();
    Within {
        inner,
        at: now.checked_add(time).unwrap_or(now),
    }
}

/// The longest status, header, or chunk-size line accepted.
pub const MAX_LINE_BYTES: usize = 8 * 1024;

/// The largest response head (status line and headers) accepted.
pub const MAX_HEAD_BYTES: usize = 32 * 1024;

/// Request headers the proxy writes itself: the agent may not frame
/// the request.
const FRAMING_HEADERS: [&str; 3] = ["content-length", "transfer-encoding", "connection"];

/// Request headers that would let the response be compressed. The proxy
/// drops them and asks for `identity` itself, so the response can be
/// scrubbed (see [`crate::scrub`]).
const UNCOMPRESSED_ONLY: [&str; 2] = ["accept-encoding", "te"];

/// Forwards `request` to the local endpoint pinned at `pinned`, with
/// `credential` as the bearer if it has one.
///
/// The request is built before connecting, so a request that cannot
/// be sent never opens a connection.
///
/// # Errors
///
/// [`Error::DestinationDenied`] for a method other than `GET` or
/// `POST`, or a peer that is not a pinned loopback address;
/// [`Error::InvalidSurrogate`] for a request that cannot be framed
/// safely; [`Error::UpstreamFailed`] when no pinned address answers or
/// the response is malformed; [`Error::ResponseTooLarge`] past the
/// body bound.
///
/// A `POST` sent whole is said to `progress` as 0, before a byte of its
/// answer is read; then a streamed reply's count of events, as it's read
/// ([`read_watched`]).
pub(crate) fn forward(
    pinned: &[SocketAddr],
    request: &EgressRequest,
    credential: Option<&[u8]>,
    cut: &crate::Cut,
    progress: &dyn Fn(u64),
) -> Result<EgressResponse> {
    forward_waiting(pinned, request, credential, cut, progress, STARTING)
}

/// [`forward`], waiting up to `starting` for a server that takes no
/// connection yet ([`connect_starting`]).
fn forward_waiting(
    pinned: &[SocketAddr],
    request: &EgressRequest,
    credential: Option<&[u8]>,
    cut: &crate::Cut,
    progress: &dyn Fn(u64),
    starting: Duration,
) -> Result<EgressResponse> {
    if request.method != "GET" && request.method != "POST" {
        tracing::warn!(method = %request.method, "local model endpoint method denied");
        return Err(Error::DestinationDenied);
    }
    let bytes = request_bytes(request, credential)?;
    let mut stream = connect_starting(pinned, cut, starting)?;
    // Held for a cut before a byte is sent: whoever asked may go (#657).
    cut.hold(&stream)?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(IO_TIMEOUT)))
        .map_err(|_| Error::UpstreamFailed)?;
    stream
        .write_all(&bytes)
        .map_err(|_| Error::UpstreamFailed)?;
    let posted = request.method == "POST";
    if posted {
        // Sent whole: a paid call that fails from here was billed (WO-066).
        progress(0);
    }
    read_watched(
        within(stream, FORWARD_TIME),
        posted,
        MAX_STREAM_RESPONSE_BYTES,
        progress,
    )
}

/// Connects to the first pinned address that answers, tried again for up to
/// `wait` while none takes the connection: a local model's server that is
/// starting (#539). A cut ends the wait, and a peer that isn't pinned isn't
/// asked again.
pub(crate) fn connect_starting(
    pinned: &[SocketAddr],
    cut: &crate::Cut,
    wait: Duration,
) -> Result<TcpStream> {
    let now = std::time::Instant::now();
    let until = now.checked_add(wait).unwrap_or(now);
    let reached = try_connect(pinned, cut);
    if settled(&reached, cut) {
        return reached;
    }
    tracing::info!("local model endpoint not taking connections yet: waiting for it to start");
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            tracing::warn!("local model endpoint unreachable");
            return Err(Error::UpstreamFailed);
        }
        std::thread::sleep(left.min(STARTING_PAUSE));
        let reached = try_connect(pinned, cut);
        if settled(&reached, cut) {
            return reached;
        }
    }
}

/// Whether a try to connect is the last: it connected, or failed for a
/// reason trying again won't change, or the forward was cut.
fn settled(reached: &Result<TcpStream>, cut: &crate::Cut) -> bool {
    !matches!(reached, Err(Error::UpstreamFailed)) || cut.is_cut()
}

/// Connects to the first pinned address that answers, then verifies
/// the connection's actual peer before handing it back. A cut, before any
/// address or between them, opens nothing more (#684).
fn try_connect(pinned: &[SocketAddr], cut: &crate::Cut) -> Result<TcpStream> {
    for addr in pinned {
        if cut.is_cut() {
            return Err(Error::UpstreamFailed);
        }
        let Ok(stream) = TcpStream::connect_timeout(addr, CONNECT_TIMEOUT) else {
            continue;
        };
        // Connect, then verify: the peer the kernel connected to, not
        // the address the proxy meant to reach.
        let peer = stream.peer_addr().map_err(|_| Error::UpstreamFailed)?;
        verify_peer(&peer, pinned)?;
        if reached_itself(&stream) {
            continue;
        }
        return Ok(stream);
    }
    Err(Error::UpstreamFailed)
}

/// Whether `stream` is connected to itself. With nothing listening on a port
/// in the kernel's own range, a connection to it can be given that same port
/// to come from, and reach its own end: no server, and the port is then
/// taken from the one that's starting.
fn reached_itself(stream: &TcpStream) -> bool {
    matches!(
        (stream.local_addr(), stream.peer_addr()),
        (Ok(ours), Ok(theirs)) if ours == theirs
    )
}

/// A connection's peer must be loopback, and one of the addresses the
/// endpoint was pinned to.
fn verify_peer(peer: &SocketAddr, pinned: &[SocketAddr]) -> Result<()> {
    if is_pinned_loopback(peer)
        && pinned
            .iter()
            .any(|addr| addr.ip() == peer.ip() && addr.port() == peer.port())
    {
        Ok(())
    } else {
        tracing::warn!(peer = %peer, "local model endpoint peer is not a pinned loopback address");
        Err(Error::DestinationDenied)
    }
}

/// Frames the request: the request line, the proxy's own `Host`,
/// `Connection` and `Content-Length`, the credential if any, the
/// agent's headers, and the body.
///
/// The credential is written once, into a buffer allocated at the
/// request's exact size and wiped when dropped: no copy of it is left in
/// freed memory, by a reallocation or otherwise.
pub(crate) fn request_bytes(
    request: &EgressRequest,
    credential: Option<&[u8]>,
) -> Result<Zeroizing<Vec<u8>>> {
    if request
        .path
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte == b' ')
    {
        return Err(Error::InvalidSurrogate);
    }
    let mut head = String::new();
    let _ = write!(
        head,
        "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: {}\r\n",
        request.method,
        request.path,
        request.destination,
        request.body.len()
    );
    if let Some(credential) = credential {
        if !is_header_credential(credential) {
            tracing::warn!(
                destination = %request.destination,
                "the credential for this destination can't go in a header, as it holds a line break or another character no header carries: the request wasn't sent"
            );
            return Err(Error::UpstreamFailed);
        }
    }
    let mut tail = String::new();
    for (name, value) in &request.headers {
        if UNCOMPRESSED_ONLY
            .iter()
            .any(|chosen| name.eq_ignore_ascii_case(chosen))
        {
            continue;
        }
        if !is_token(name)
            || !is_field_value(value)
            || FRAMING_HEADERS
                .iter()
                .any(|framing| name.eq_ignore_ascii_case(framing))
        {
            return Err(Error::InvalidSurrogate);
        }
        let _ = write!(tail, "{name}: {value}\r\n");
    }
    tail.push_str("\r\n");
    let credential = credential.map(|credential| [AUTHORIZATION, credential, CRLF]);
    let size = head.len()
        + credential.map_or(0, |line| line.iter().map(|part| part.len()).sum())
        + tail.len()
        + request.body.len();
    let mut bytes = Zeroizing::new(Vec::with_capacity(size));
    bytes.extend_from_slice(head.as_bytes());
    for part in credential.iter().flatten() {
        bytes.extend_from_slice(part);
    }
    bytes.extend_from_slice(tail.as_bytes());
    bytes.extend_from_slice(&request.body);
    Ok(bytes)
}

/// The credential's header, up to the credential itself.
const AUTHORIZATION: &[u8] = b"Authorization: Bearer ";

/// A header line's end.
const CRLF: &[u8] = b"\r\n";

/// An HTTP token (a header name): non-empty, visible, no separators.
fn is_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

/// A header value: no control character but tab, so no line break can
/// smuggle in a header or a second request.
fn is_field_value(value: &str) -> bool {
    !value
        .bytes()
        .any(|byte| byte.is_ascii_control() && byte != b'\t')
}

/// Whether `credential` can be sent in a request's header: text, with no
/// line break, NUL or other control character but tab. One that can't is
/// refused wherever a header is made of it (#959).
#[must_use]
pub fn is_header_credential(credential: &[u8]) -> bool {
    std::str::from_utf8(credential).is_ok_and(is_field_value)
}

/// How a response's body is delimited.
#[derive(Debug, PartialEq, Eq)]
enum Framing {
    Length(usize),
    Chunked,
    ToClose,
}

/// Reads one response under its bounds: the answer to a `POST` when
/// `posted`, which may be a streamed model reply from a local server
/// ([`body_limit`]).
#[cfg(test)]
pub(crate) fn read_response(reader: impl Read, posted: bool) -> Result<EgressResponse> {
    read_watched(reader, posted, MAX_STREAM_RESPONSE_BYTES, &|_| {})
}

/// As [`read_response`], with a streamed model reply bounded at
/// `stream_limit`, and its count of events said to `progress` as its body
/// is read: at most twice a second, and once at the end (WO-064). Nothing
/// else is said: no byte of the reply.
pub(crate) fn read_watched(
    reader: impl Read,
    posted: bool,
    stream_limit: usize,
    progress: &dyn Fn(u64),
) -> Result<EgressResponse> {
    let mut reader = BufReader::new(reader);
    let (status, headers) = read_head(&mut reader)?;
    let body = read_body(&mut reader, &headers, posted, stream_limit, progress);
    // A call its upstream named before its answer failed can be asked about.
    let body = body.map_err(
        |error| match posted.then(|| call_named(&headers)).flatten() {
            Some(id) => Error::Unfinished {
                id: id.to_owned(),
                source: Box::new(error),
            },
            None => error,
        },
    )?;
    Ok(EgressResponse {
        status,
        headers,
        body,
    })
}

/// Reads a response's head, at most [`MAX_HEAD_BYTES`] of it: its status and
/// its headers.
pub(crate) fn read_head(reader: &mut impl BufRead) -> Result<(u16, Vec<(String, String)>)> {
    let status_line = read_line(reader)?;
    let status = parse_status(&status_line)?;
    let mut headers = Vec::new();
    let mut head_bytes = status_line.len();
    loop {
        let line = read_line(reader)?;
        if line.is_empty() {
            return Ok((status, headers));
        }
        head_bytes += line.len();
        if head_bytes > MAX_HEAD_BYTES {
            return Err(Error::UpstreamFailed);
        }
        headers.push(parse_header(&line)?);
    }
}

/// The id a response's `headers` name the call they answer by, when it's
/// written as `OpenRouter` writes one (#1054).
fn call_named(headers: &[(String, String)]) -> Option<&str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(crate::GENERATION_ID))
        .map(|(_, id)| id.as_str())
        .filter(|id| crate::proxy::is_generation_id(id))
}

/// Reads the body of a response with `headers`, as [`read_watched`] does.
fn read_body(
    mut reader: impl BufRead,
    headers: &[(String, String)],
    posted: bool,
    stream_limit: usize,
    progress: &dyn Fn(u64),
) -> Result<Vec<u8>> {
    // A compressed body would hide an echoed credential from the scrub.
    if headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-encoding") && !crate::scrub::is_identity(value)
    }) {
        tracing::warn!("the upstream sent a compressed response, which can't be scrubbed");
        return Err(Error::UpstreamFailed);
    }
    let limit = body_limit(headers, posted, stream_limit);
    let mut count = is_model_stream(headers, posted).then(|| EventCount::new(progress));
    let body = match framing(headers)? {
        Framing::Length(length) => read_length(&mut reader, length, limit, &mut count)?,
        Framing::Chunked => read_chunked(&mut reader, limit, &mut count)?,
        Framing::ToClose => read_to_close(&mut reader, limit, &mut count)?,
    };
    if let Some(count) = count {
        count.finish();
    }
    Ok(body)
}

/// The most a response's body may be: `stream_limit` for an event stream
/// that answers a `POST`, a streamed model reply (WO-064):
/// [`MAX_STREAM_RESPONSE_BYTES`] from a local server,
/// [`MAX_HOSTED_STREAM_RESPONSE_BYTES`](crate::MAX_HOSTED_STREAM_RESPONSE_BYTES)
/// over HTTPS. [`MAX_RESPONSE_BYTES`] for anything else.
fn body_limit(headers: &[(String, String)], posted: bool, stream_limit: usize) -> usize {
    if is_model_stream(headers, posted) {
        stream_limit
    } else {
        MAX_RESPONSE_BYTES
    }
}

/// Whether a response is a streamed model reply: an event stream that
/// answers a `POST`.
fn is_model_stream(headers: &[(String, String)], posted: bool) -> bool {
    posted
        && headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("content-type")
                && value
                    .split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"))
        })
}

/// Reads one CRLF-terminated line of at most [`MAX_LINE_BYTES`],
/// without its terminator. A longer line, a bare LF, or the stream
/// ending first is malformed.
fn read_line(reader: &mut impl BufRead) -> Result<String> {
    let mut line = Vec::new();
    let limit = u64::try_from(MAX_LINE_BYTES + 2).map_err(|_| Error::UpstreamFailed)?;
    reader
        .take(limit)
        .read_until(b'\n', &mut line)
        .map_err(|_| Error::UpstreamFailed)?;
    let line = line.strip_suffix(b"\r\n").ok_or(Error::UpstreamFailed)?;
    String::from_utf8(line.to_vec()).map_err(|_| Error::UpstreamFailed)
}

/// `HTTP/1.x NNN reason` → `NNN`.
fn parse_status(line: &str) -> Result<u16> {
    let mut parts = line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    let code = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.")
        || code.len() != 3
        || !code.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(Error::UpstreamFailed);
    }
    code.parse().map_err(|_| Error::UpstreamFailed)
}

/// `Name: value` → (`Name`, `value`), the value trimmed.
fn parse_header(line: &str) -> Result<(String, String)> {
    let (name, value) = line.split_once(':').ok_or(Error::UpstreamFailed)?;
    if !is_token(name) {
        return Err(Error::UpstreamFailed);
    }
    Ok((name.to_owned(), value.trim().to_owned()))
}

/// The body's framing. Chunked is the only transfer coding accepted,
/// and a response that frames itself two ways, or gives two lengths,
/// is refused rather than guessed at.
fn framing(headers: &[(String, String)]) -> Result<Framing> {
    let named = |wanted: &str| {
        headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.as_str())
            .collect::<Vec<_>>()
    };
    let codings = named("transfer-encoding");
    let lengths = named("content-length");
    match (codings.as_slice(), lengths.as_slice()) {
        ([], []) => Ok(Framing::ToClose),
        ([], [length]) => {
            if length.is_empty() || !length.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(Error::UpstreamFailed);
            }
            length
                .parse()
                .map(Framing::Length)
                .map_err(|_| Error::UpstreamFailed)
        }
        ([coding], []) if coding.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
        _ => Err(Error::UpstreamFailed),
    }
}

/// A length-delimited body, refused before reading if over `limit`.
fn read_length(
    reader: &mut impl Read,
    length: usize,
    limit: usize,
    count: &mut Option<EventCount<'_>>,
) -> Result<Vec<u8>> {
    if length > limit {
        return Err(Error::ResponseTooLarge);
    }
    let mut body = vec![0; length];
    fill(reader, &mut body, count)?;
    Ok(body)
}

/// Fills `into` from `reader`, each piece as it comes fed to `count`:
/// the stream ending first is a failure.
fn fill(reader: &mut impl Read, into: &mut [u8], count: &mut Option<EventCount<'_>>) -> Result<()> {
    let mut filled = 0;
    while let Some(rest) = into.get_mut(filled..).filter(|rest| !rest.is_empty()) {
        let read = read_some(reader, rest)?;
        if read == 0 {
            return Err(Error::UpstreamFailed);
        }
        if let Some(count) = count.as_mut() {
            count.feed(rest.get(..read).unwrap_or_default());
        }
        filled += read;
    }
    Ok(())
}

/// How many reads in a row a signal may interrupt before the upstream is
/// taken as failed: a signal now and then, never one without end.
const INTERRUPTED_TRIES: usize = 16;

/// One read into `into`, an interrupted read tried again, up to
/// [`INTERRUPTED_TRIES`] times.
pub(crate) fn read_some(reader: &mut impl Read, into: &mut [u8]) -> Result<usize> {
    for _ in 0..INTERRUPTED_TRIES {
        match reader.read(into) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            read => return read.map_err(|_| Error::UpstreamFailed),
        }
    }
    Err(Error::UpstreamFailed)
}

/// A chunked body: size lines in hex, each chunk followed by CRLF, a
/// zero-size chunk, then trailer lines up to an empty one. Refused past
/// `limit`.
fn read_chunked(
    reader: &mut impl BufRead,
    limit: usize,
    count: &mut Option<EventCount<'_>>,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line = read_line(reader)?;
        let size_text = line.split(';').next().unwrap_or_default().trim();
        if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::UpstreamFailed);
        }
        let size = usize::from_str_radix(size_text, 16).map_err(|_| Error::UpstreamFailed)?;
        if size == 0 {
            break;
        }
        if body
            .len()
            .checked_add(size)
            .is_none_or(|total| total > limit)
        {
            return Err(Error::ResponseTooLarge);
        }
        let start = body.len();
        body.resize(start + size, 0);
        fill(
            reader,
            body.get_mut(start..).ok_or(Error::UpstreamFailed)?,
            count,
        )?;
        if !read_line(reader)?.is_empty() {
            return Err(Error::UpstreamFailed);
        }
    }
    let mut trailer_bytes = 0;
    loop {
        let line = read_line(reader)?;
        if line.is_empty() {
            return Ok(body);
        }
        trailer_bytes += line.len();
        if trailer_bytes > MAX_HEAD_BYTES {
            return Err(Error::UpstreamFailed);
        }
    }
}

/// A body that runs until the server closes the connection, refused past
/// `limit`.
fn read_to_close(
    reader: &mut impl Read,
    limit: usize,
    count: &mut Option<EventCount<'_>>,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut piece = [0; 16_384];
    loop {
        let read = read_some(reader, &mut piece)?;
        if read == 0 {
            return Ok(body);
        }
        let got = piece.get(..read).unwrap_or_default();
        if body.len() + got.len() > limit {
            return Err(Error::ResponseTooLarge);
        }
        if let Some(count) = count.as_mut() {
            count.feed(got);
        }
        body.extend_from_slice(got);
    }
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "the proxy's tests share this module's local-server helpers"
)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    /// A forward no cut comes for, that fails at once when nothing answers.
    fn forward(
        pinned: &[SocketAddr],
        request: &EgressRequest,
        credential: Option<&[u8]>,
    ) -> Result<EgressResponse> {
        forward_waiting(
            pinned,
            request,
            credential,
            &crate::Cut::default(),
            &|_| {},
            Duration::ZERO,
        )
    }

    /// A connection that reached its own end isn't a server's: one is made
    /// by a socket bound to a port and connected to it.
    #[test]
    fn a_connection_to_itself_is_told_from_a_servers() {
        use rustix::net::{AddressFamily, SocketType, bind_v4, connect_v4, getsockname, socket};
        let alone = socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
        let any = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0);
        bind_v4(&alone, &any).unwrap();
        let rustix::net::SocketAddrAny::V4(own) = getsockname(&alone).unwrap() else {
            unreachable!("an IPv4 socket's address is IPv4");
        };
        connect_v4(&alone, &own).unwrap();
        assert!(reached_itself(&TcpStream::from(alone)));
        let server = TcpListener::bind(any).unwrap();
        let stream = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        assert!(!reached_itself(&stream));
    }

    /// A forward cut while the upstream thinks ends at once, and the
    /// upstream sees its client gone: an answer nobody will read isn't
    /// waited for, or made (#657). One cut before it connects opens
    /// nothing (#684).
    #[test]
    fn a_forward_cut_in_flight_ends_at_once_and_hangs_up_on_the_upstream() {
        use std::io::Read as _;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let live = listener.local_addr().unwrap();
        // It reads the request, then waits on its client for 10 s,
        // answering nothing: what it reads next says how it ended.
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
            stream.read(&mut byte).map_err(|error| error.kind())
        });
        let cut = crate::Cut::default();
        let cutter = cut.clone();
        let cutting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            cutter.cut();
        });
        let started = std::time::Instant::now();
        let request = request("POST", &[], b"{}");
        let said = std::cell::RefCell::new(Vec::new());
        let told = |events: u64| said.borrow_mut().push(events);
        assert!(matches!(
            super::forward(&[live], &request, None, &cut, &told),
            Err(Error::UpstreamFailed)
        ));
        // It was sent whole before its cut, and said so (WO-066).
        assert_eq!(said.take(), [0]);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the forward waited {:?} after its cut",
            started.elapsed()
        );
        assert_eq!(
            upstream.join().unwrap(),
            Ok(0),
            "the upstream wasn't hung up on"
        );
        cutting.join().unwrap();
        // Cut before it connects: refused, and nothing is even opened
        // (#684).
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let live = listener.local_addr().unwrap();
        assert!(matches!(
            super::forward(&[live], &request, None, &cut, &told),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "a cut forward connected"
        );
        assert!(said.take().is_empty(), "a forward never sent said it was");
    }

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    fn request(method: &str, headers: &[(&str, &str)], body: &[u8]) -> EgressRequest {
        EgressRequest {
            method: method.to_owned(),
            destination: String::from("localhost:11434"),
            path: String::from("/v1/chat/completions"),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.to_vec(),
            surrogate_b64: String::new(),
        }
    }

    fn response(raw: &[u8]) -> Result<EgressResponse> {
        read_response(raw, false)
    }

    /// An answer that fails after it named its call says the call's id, and
    /// fails as it would have: only an answer to a `POST`, only by an id
    /// that's one, and only once its head has come whole (#1054).
    #[test]
    fn an_answer_that_fails_says_the_call_it_named() {
        let named = "HTTP/1.1 200 OK\r\nx-generation-ID: gen-1-aB\r\n";
        let failed = |raw: &str, posted| {
            let error = read_response(raw.as_bytes(), posted).unwrap_err();
            let shown = error.to_string();
            let id = if let Error::Unfinished { id, source } = error {
                assert_eq!(shown, source.to_string());
                Some(id)
            } else {
                None
            };
            (id, shown)
        };
        let id = || Some(String::from("gen-1-aB"));
        let broke = || Error::UpstreamFailed.to_string();
        // It broke off, can't be read, or ran past its bound.
        for (rest, how) in [
            (String::from("Content-Length: 9\r\n\r\nabc"), broke()),
            (
                String::from("Transfer-Encoding: chunked\r\n\r\n5\r\nabc"),
                broke(),
            ),
            (String::from("Content-Encoding: gzip\r\n\r\n"), broke()),
            (String::from("Content-Length: x\r\n\r\n"), broke()),
            (
                format!("Content-Length: {}\r\n\r\n", MAX_RESPONSE_BYTES + 1),
                Error::ResponseTooLarge.to_string(),
            ),
        ] {
            let raw = format!("{named}{rest}");
            assert_eq!(failed(&raw, true), (id(), how.clone()), "{raw}");
            assert_eq!(failed(&raw, false), (None, how), "{raw}");
        }
        // No id, one that isn't, or a head cut short.
        for raw in [
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc",
            "HTTP/1.1 200 OK\r\nX-Generation-Id: gen-1&id=2\r\nContent-Length: 9\r\n\r\nabc",
            named,
        ] {
            assert_eq!(failed(raw, true), (None, broke()), "{raw}");
        }
    }

    fn body_of(raw: &[u8]) -> Vec<u8> {
        response(raw).unwrap().body
    }

    fn upstream_failed(raw: &[u8]) -> bool {
        matches!(response(raw), Err(Error::UpstreamFailed))
    }

    fn too_large(raw: &[u8]) -> bool {
        matches!(response(raw), Err(Error::ResponseTooLarge))
    }

    #[test]
    fn a_peer_must_be_a_pinned_loopback_address() {
        let pinned = [addr("127.0.0.1:11434"), addr("[::1]:11434")];
        assert!(verify_peer(&addr("127.0.0.1:11434"), &pinned).is_ok());
        assert!(verify_peer(&addr("[::1]:11434"), &pinned).is_ok());
        for peer in [
            "127.0.0.1:11435",
            "[::1]:80",
            "127.0.0.2:11434",
            "10.0.0.5:11434",
        ] {
            assert!(
                matches!(
                    verify_peer(&addr(peer), &pinned),
                    Err(Error::DestinationDenied)
                ),
                "{peer} must be refused"
            );
        }
        // Only the IPv4 address pinned: the IPv6 loopback is not it.
        assert!(verify_peer(&addr("[::1]:11434"), &[addr("127.0.0.1:11434")]).is_err());
        // A remote address is refused even were it somehow pinned.
        let remote = addr("10.0.0.5:11434");
        assert!(matches!(
            verify_peer(&remote, &[remote]),
            Err(Error::DestinationDenied)
        ));
    }

    #[test]
    fn a_request_is_framed_by_the_proxy_alone() {
        let bytes = request_bytes(
            &request("POST", &[("content-type", "application/json")], b"{}"),
            Some(b"local-key"),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(bytes.to_vec()).unwrap(),
            "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost:11434\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: 2\r\nAuthorization: Bearer local-key\r\ncontent-type: application/json\r\n\r\n{}"
        );
        // Allocated once, at its exact size: never grown, so no copy of the
        // credential was left behind in a buffer it outgrew.
        assert_eq!(bytes.capacity(), bytes.len());
        let keyless = request_bytes(&request("GET", &[], b""), None).unwrap();
        assert_eq!(keyless.capacity(), keyless.len());
        assert_eq!(
            String::from_utf8(keyless.to_vec()).unwrap(),
            "GET /v1/chat/completions HTTP/1.1\r\nHost: localhost:11434\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: 0\r\n\r\n"
        );
    }

    /// The headers a model call to `OpenRouter` names the app by (#974)
    /// reach the wire as the agent wrote them. A hosted call is framed
    /// here too ([`crate::https`]).
    #[test]
    fn the_app_headers_reach_the_wire_unchanged() {
        let app = [
            (
                "http-referer",
                "https://github.com/undergroundrap/hatchling",
            ),
            ("x-openrouter-title", "Hatchling"),
        ];
        let mut call = request("POST", &app, b"{}");
        call.destination = String::from("openrouter.ai:443");
        let bytes = request_bytes(&call, Some(b"key")).unwrap();
        assert!(
            String::from_utf8(bytes.to_vec()).unwrap().ends_with(
                "Authorization: Bearer key\r\nhttp-referer: https://github.com/undergroundrap/hatchling\r\nx-openrouter-title: Hatchling\r\n\r\n{}"
            )
        );
    }

    #[test]
    fn nothing_can_smuggle_a_line_into_the_request() {
        for path in ["/v1 x", "/v1\r\nX: y", "/v1\n", "/v1\0", "/v1\t"] {
            let mut bad = request("POST", &[], b"");
            bad.path = path.to_owned();
            assert!(
                matches!(request_bytes(&bad, None), Err(Error::InvalidSurrogate)),
                "path {path:?}"
            );
        }
        for (name, value) in [
            ("", "v"),
            ("a b", "v"),
            ("a:b", "v"),
            ("a(b", "v"),
            ("a\"b", "v"),
            ("a/b", "v"),
            ("x", "v\r\nInjected: 1"),
            ("x", "v\n"),
            ("x", "v\r"),
            ("x", "\0"),
            ("Content-Length", "5"),
            ("TRANSFER-ENCODING", "chunked"),
            ("connection", "keep-alive"),
        ] {
            assert!(
                matches!(
                    request_bytes(&request("POST", &[(name, value)], b""), None),
                    Err(Error::InvalidSurrogate)
                ),
                "header {name:?}: {value:?}"
            );
        }
        // Every token character is a header name; a tab may sit in a value.
        let name = "Az09!#$%&'*+-.^_`|~";
        assert!(request_bytes(&request("POST", &[(name, "a\tb c")], b""), None).is_ok());
        for credential in [
            &b"key\r\nX: y"[..],
            b"key\n",
            b"key\r",
            b"key\0",
            b"\0",
            b"k\x7fy",
            b"\xff\xfe",
        ] {
            assert!(
                !is_header_credential(credential),
                "credential {credential:?}"
            );
            assert!(
                matches!(
                    request_bytes(&request("POST", &[], b""), Some(credential)),
                    Err(Error::UpstreamFailed)
                ),
                "credential {credential:?}"
            );
        }
        assert!(is_header_credential(b"sk-key a\tb"));
    }

    #[test]
    fn a_response_is_read_by_its_framing() {
        let length = response(b"HTTP/1.1 200 OK\r\nContent-Type:  application/json \r\nContent-Length: 5\r\n\r\nhello-and-more").unwrap();
        assert_eq!(length.status, 200);
        assert_eq!(
            length.headers,
            vec![
                (
                    String::from("Content-Type"),
                    String::from("application/json")
                ),
                (String::from("Content-Length"), String::from("5")),
            ]
        );
        assert_eq!(length.body, b"hello");
        assert_eq!(
            body_of(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n5;ext=1\r\nhello\r\n1\r\n!\r\n0\r\nX-Trailer: t\r\n\r\n"),
            b"hello!"
        );
        assert_eq!(
            body_of(b"HTTP/1.0 200 OK\r\n\r\nto the close"),
            b"to the close"
        );
        assert_eq!(body_of(b"HTTP/1.1 204\r\n\r\n"), b"");
        let status =
            response(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\n\r\n").unwrap();
        assert_eq!(status.status, 429);
    }

    #[test]
    fn a_malformed_response_fails_closed() {
        for raw in [
            &b""[..],
            b"HTTP/2 200 OK\r\n\r\n",
            b"HTTP/1.1 20 OK\r\n\r\n",
            b"HTTP/1.1 2000 OK\r\n\r\n",
            b"HTTP/1.1 2x0 OK\r\n\r\n",
            b"HTTP/1.1\r\n\r\n",
            b"HTTP/1.1 200 OK\n\n",
            b"HTTP/1.1 200 OK\r\n",
            b"HTTP/1.1 200 OK\r\nno colon\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nbad name: v\r\n\r\n",
            b"HTTP/1.1 200 OK\r\n\xff: v\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nhi",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\nhi",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\nhi",
            // A coding other than chunked is refused even when its body
            // would read as chunks.
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\nhi",
            b"HTTP/1.1 200 OK\r\nContent-Length: \r\n\r\nhi",
            b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n\r\nhi",
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhi",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\nhi\r\n0\r\n\r\n",
            // A sign the integer parser would take is not a hex digit.
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n+2\r\nhi\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\r\nhi\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhiX\r\n0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhi",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n",
        ] {
            assert!(upstream_failed(raw), "{:?}", String::from_utf8_lossy(raw));
        }
    }

    /// A status line, then headers padded to exactly `head` bytes of
    /// head (status line included), then a short body.
    fn head_of(head: usize) -> Vec<u8> {
        let status = "HTTP/1.1 200 OK";
        let mut raw = format!("{status}\r\n");
        let mut left = head - status.len();
        while left > 0 {
            let line = left.min(8000);
            let _ = write!(raw, "x-pad:{}\r\n", "a".repeat(line - 6));
            left -= line;
        }
        raw.push_str("Content-Length: 0\r\n\r\n");
        raw.into_bytes()
    }

    #[test]
    fn the_head_is_bounded_at_its_exact_limit() {
        let length_line = "Content-Length: 0".len();
        assert!(response(&head_of(MAX_HEAD_BYTES - length_line)).is_ok());
        assert!(upstream_failed(&head_of(MAX_HEAD_BYTES - length_line + 1)));
        assert_eq!((MAX_HEAD_BYTES, MAX_LINE_BYTES), (32 * 1024, 8 * 1024));
    }

    #[test]
    fn a_line_is_bounded_at_its_exact_limit() {
        let line = |value_len: usize| {
            format!(
                "HTTP/1.1 200 OK\r\nx:{}\r\nContent-Length: 0\r\n\r\n",
                "a".repeat(value_len)
            )
            .into_bytes()
        };
        assert!(response(&line(MAX_LINE_BYTES - 2)).is_ok());
        assert!(upstream_failed(&line(MAX_LINE_BYTES - 1)));
    }

    #[test]
    fn a_length_body_is_bounded_at_its_exact_limit() {
        let mut exact =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {MAX_RESPONSE_BYTES}\r\n\r\n").into_bytes();
        exact.resize(exact.len() + MAX_RESPONSE_BYTES, b'a');
        assert_eq!(body_of(&exact).len(), MAX_RESPONSE_BYTES);
        // One over is refused before a byte of it is read.
        let over = MAX_RESPONSE_BYTES + 1;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {over}\r\n\r\n");
        assert!(too_large(head.as_bytes()));
    }

    #[test]
    fn a_chunked_body_is_bounded_at_its_exact_limit() {
        let chunked = |sizes: &[usize]| {
            let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            for size in sizes {
                raw.extend_from_slice(format!("{size:x}\r\n").as_bytes());
                raw.resize(raw.len() + size, b'a');
                raw.extend_from_slice(b"\r\n");
            }
            raw.extend_from_slice(b"0\r\n\r\n");
            raw
        };
        let half = MAX_RESPONSE_BYTES / 2;
        assert_eq!(body_of(&chunked(&[half, half])).len(), MAX_RESPONSE_BYTES);
        assert!(too_large(&chunked(&[half, half + 1])));
        // A size that would overflow is too large, not a panic.
        assert!(too_large(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\nffffffffffffffff\r\n"
        ));
    }

    #[test]
    fn chunked_trailers_are_bounded_at_their_exact_limit() {
        let trailers = |total: usize| {
            let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec();
            let mut left = total;
            while left > 0 {
                let line = left.min(8000);
                raw.extend_from_slice(format!("t:{}\r\n", "a".repeat(line - 2)).as_bytes());
                left -= line;
            }
            raw.extend_from_slice(b"\r\n");
            raw
        };
        assert!(response(&trailers(MAX_HEAD_BYTES)).is_ok());
        assert!(upstream_failed(&trailers(MAX_HEAD_BYTES + 1)));
    }

    #[test]
    fn a_body_to_the_close_is_bounded_at_its_exact_limit() {
        let to_close = |len: usize| {
            let mut raw = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
            raw.resize(raw.len() + len, b'a');
            raw
        };
        assert_eq!(
            body_of(&to_close(MAX_RESPONSE_BYTES)).len(),
            MAX_RESPONSE_BYTES
        );
        assert!(too_large(&to_close(MAX_RESPONSE_BYTES + 1)));
    }

    /// An event stream that answers a `POST`, a streamed model reply, is
    /// bounded at [`MAX_STREAM_RESPONSE_BYTES`] whichever way it's framed;
    /// any other answer, an event stream to a `GET` among them, stays at
    /// [`MAX_RESPONSE_BYTES`] (WO-064).
    #[test]
    fn a_streamed_model_reply_is_bounded_at_its_own_limit() {
        let framed = |kind: &str, framing: &str, len: usize, posted: bool| {
            let mut raw =
                format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{framing}\r\n").into_bytes();
            if framing.starts_with("Transfer-Encoding") {
                raw.extend_from_slice(format!("{len:x}\r\n").as_bytes());
                raw.resize(raw.len() + len, b'a');
                raw.extend_from_slice(b"\r\n0\r\n\r\n");
            } else {
                raw.resize(raw.len() + len, b'a');
            }
            read_response(raw.as_slice(), posted).map(|reply| reply.body.len())
        };
        let stream = "text/event-stream";
        let exact = MAX_STREAM_RESPONSE_BYTES;
        for framing in [
            format!("Content-Length: {exact}\r\n"),
            String::from("Transfer-Encoding: chunked\r\n"),
            String::new(),
        ] {
            assert_eq!(
                framed(stream, &framing, exact, true).unwrap(),
                exact,
                "{framing}"
            );
            assert_eq!(
                framed("Text/Event-Stream ; charset=utf-8", &framing, exact, true).unwrap(),
                exact,
                "{framing}"
            );
            assert!(matches!(
                framed(stream, &framing, MAX_RESPONSE_BYTES + 1, false),
                Err(Error::ResponseTooLarge)
            ));
            assert!(matches!(
                framed("application/json", &framing, MAX_RESPONSE_BYTES + 1, true),
                Err(Error::ResponseTooLarge)
            ));
        }
        let over = exact + 1;
        for framing in [
            format!("Content-Length: {over}\r\n"),
            String::from("Transfer-Encoding: chunked\r\n"),
            String::new(),
        ] {
            assert!(
                matches!(
                    framed(stream, &framing, over, true),
                    Err(Error::ResponseTooLarge)
                ),
                "{framing}"
            );
        }
        const { assert!(MAX_RESPONSE_BYTES < MAX_STREAM_RESPONSE_BYTES) };
        assert_eq!(MAX_STREAM_RESPONSE_BYTES, 6_553_600, "6.25 MiB");
    }

    /// `events`, framed as `framing` says (chunked in pieces of `piece`
    /// bytes, so a line is cut across chunks), as a `kind` reply.
    fn reply_of(kind: &str, framing: &str, events: &[u8], piece: usize) -> Vec<u8> {
        let mut raw =
            format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{framing}\r\n").into_bytes();
        if framing.starts_with("Transfer-Encoding") {
            for chunk in events.chunks(piece) {
                raw.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
                raw.extend_from_slice(chunk);
                raw.extend_from_slice(b"\r\n");
            }
            raw.extend_from_slice(b"0\r\n\r\n");
        } else {
            raw.extend_from_slice(events);
        }
        raw
    }

    const EVENTS: &[u8] = b"data: {\"a\":1}\n\n: keep-alive\n\ndata: {\"b\":2}\n\ndata: [DONE]\n\n";

    /// The framings a reply of `EVENTS` may come in.
    fn framings() -> [String; 3] {
        [
            format!("Content-Length: {}\r\n", EVENTS.len()),
            String::from("Transfer-Encoding: chunked\r\n"),
            String::new(),
        ]
    }

    /// A streamed model reply says how far it has got as its body is
    /// read, whichever way it's framed and however its chunks cut its
    /// lines; any other answer says nothing (WO-064).
    #[test]
    fn a_streamed_model_reply_says_how_far_it_has_got() {
        let counted = |kind: &str, framing: &str, posted: bool| {
            let raw = reply_of(kind, framing, EVENTS, 5);
            let said = std::cell::RefCell::new(Vec::new());
            let reply = read_watched(
                raw.as_slice(),
                posted,
                MAX_STREAM_RESPONSE_BYTES,
                &|count| {
                    said.borrow_mut().push(count);
                },
            )
            .unwrap();
            assert_eq!(reply.body, EVENTS, "{framing}");
            said.into_inner()
        };
        for framing in framings() {
            assert_eq!(
                counted("text/event-stream", &framing, true).last(),
                Some(&2),
                "{framing}"
            );
            assert!(
                counted("text/event-stream", &framing, false).is_empty(),
                "{framing}"
            );
            assert!(
                counted("application/json", &framing, true).is_empty(),
                "{framing}"
            );
        }
    }

    /// A reader whose every other read is interrupted, and which hands
    /// back at most three bytes a read.
    struct Jumpy<'a> {
        bytes: &'a [u8],
        jumped: bool,
    }

    impl Read for Jumpy<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            self.jumped = !self.jumped;
            if self.jumped {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let read = into.len().min(self.bytes.len()).min(3);
            let (head, rest) = self.bytes.split_at(read);
            into.get_mut(..read).unwrap().copy_from_slice(head);
            self.bytes = rest;
            Ok(read)
        }
    }

    /// A read interrupted by a signal is tried again, whichever way the
    /// body is framed, not taken as the upstream failing.
    #[test]
    fn an_interrupted_read_is_tried_again() {
        for framing in framings() {
            let raw = reply_of("text/event-stream", &framing, EVENTS, 7);
            let jumpy = Jumpy {
                bytes: &raw,
                jumped: false,
            };
            let said = std::cell::Cell::new(0);
            let reply = read_watched(jumpy, true, MAX_STREAM_RESPONSE_BYTES, &|count| {
                said.set(count);
            })
            .unwrap();
            assert_eq!(reply.body, EVENTS, "{framing}");
            assert_eq!(said.get(), 2, "{framing}");
        }
    }

    /// A reader that gives the first `head` bytes, then fails with `kind`
    /// a number of times, then reads the rest of `bytes` whole.
    struct Failing<'a> {
        kind: std::io::ErrorKind,
        failures: usize,
        head: usize,
        bytes: &'a [u8],
    }

    impl Read for Failing<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            if self.head == 0 && self.failures > 0 {
                self.failures -= 1;
                return Err(self.kind.into());
            }
            let limit = if self.head > 0 { self.head } else { usize::MAX };
            let read = into.len().min(self.bytes.len()).min(limit);
            self.head -= read.min(self.head);
            let (head, rest) = self.bytes.split_at(read);
            into.get_mut(..read).unwrap().copy_from_slice(head);
            self.bytes = rest;
            Ok(read)
        }
    }

    /// A read is tried again only when a signal interrupted it, and not
    /// without end: any other error, or a reader interrupted every time,
    /// is the upstream failing.
    #[test]
    fn only_an_interrupted_read_is_tried_again_and_not_for_ever() {
        let [length, ..] = framings();
        let raw = reply_of("text/event-stream", &length, EVENTS, 64);
        // The head is read whole first: the failures come in the body.
        let head = raw.windows(4).position(|end| end == b"\r\n\r\n").unwrap() + 4;
        let read = |kind, failures| {
            read_response(
                Failing {
                    kind,
                    failures,
                    head,
                    bytes: &raw,
                },
                true,
            )
        };
        assert_eq!(
            read(std::io::ErrorKind::Interrupted, INTERRUPTED_TRIES - 1)
                .unwrap()
                .body,
            EVENTS
        );
        assert!(matches!(
            read(std::io::ErrorKind::Interrupted, INTERRUPTED_TRIES),
            Err(Error::UpstreamFailed)
        ));
        assert!(matches!(
            read(std::io::ErrorKind::TimedOut, 1),
            Err(Error::UpstreamFailed)
        ));
    }

    #[test]
    fn framing_is_read_from_the_headers() {
        let headers = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect()
        };
        assert_eq!(framing(&headers(&[])).unwrap(), Framing::ToClose);
        assert_eq!(
            framing(&headers(&[("content-LENGTH", "12")])).unwrap(),
            Framing::Length(12)
        );
        assert_eq!(
            framing(&headers(&[("Transfer-Encoding", "CHUNKED")])).unwrap(),
            Framing::Chunked
        );
        assert_eq!(
            framing(&headers(&[("x", "1"), ("content-length", "0")])).unwrap(),
            Framing::Length(0)
        );
    }

    /// A one-shot local server: accepts one connection, reads one
    /// request (head and `Content-Length` body), answers `reply`, and
    /// hands back what it read.
    pub(crate) fn serve_once(reply: &'static [u8]) -> (SocketAddr, JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let bound = listener.local_addr().unwrap();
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
            stream.write_all(reply).unwrap();
            seen
        });
        (bound, handle)
    }

    /// An address nothing listens on: a port bound, then released.
    /// A loopback address nothing listens on, held for as long as the
    /// socket lives: bound, without `SO_REUSEADDR`, and never listening, so
    /// a connection to it is refused, and no other test's socket is given
    /// its port while a forward waits on it.
    pub(crate) fn held_dead() -> (rustix::fd::OwnedFd, SocketAddr) {
        use rustix::net::{AddressFamily, SocketAddrAny, SocketType};
        let socket = rustix::net::socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
        rustix::net::bind_v4(
            &socket,
            &std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 0),
        )
        .unwrap();
        let SocketAddrAny::V4(bound) = rustix::net::getsockname(&socket).unwrap() else {
            unreachable!("an IPv4 socket's own address is IPv4");
        };
        (socket, SocketAddr::V4(bound))
    }

    pub(crate) fn dead_addr() -> SocketAddr {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
    }

    #[test]
    fn forward_speaks_to_the_first_pinned_address_that_answers() {
        let (live, server) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let reply = forward(
            &[dead_addr(), live],
            &request(
                "POST",
                &[("content-type", "application/json")],
                b"{\"a\":1}",
            ),
            Some(b"k"),
        )
        .unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"ok"[..]));
        assert_eq!(
            String::from_utf8(server.join().unwrap()).unwrap(),
            "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost:11434\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: 7\r\nAuthorization: Bearer k\r\ncontent-type: application/json\r\n\r\n{\"a\":1}"
        );
    }

    /// A streamed reply past [`MAX_RESPONSE_BYTES`] is read when it
    /// answers a `POST`, a model call, and refused when it answers a
    /// `GET` (WO-064).
    #[test]
    fn a_forward_reads_a_long_stream_only_for_a_post() {
        let len = MAX_RESPONSE_BYTES + 1;
        let mut raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {len}\r\n\r\n"
        )
        .into_bytes();
        raw.resize(raw.len() + len, b'a');
        let raw: &'static [u8] = Vec::leak(raw);
        let (live, server) = serve_once(raw);
        let reply = forward(&[live], &request("POST", &[], b"{}"), None).unwrap();
        assert_eq!(reply.body.len(), len);
        server.join().unwrap();
        // A local server's stream keeps its own bound, below a hosted
        // one's (WO-064 slice 3).
        let len = MAX_STREAM_RESPONSE_BYTES + 1;
        let mut past = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {len}\r\n\r\n"
        )
        .into_bytes();
        past.resize(past.len() + len, b'a');
        let (live, _server) = serve_once(Vec::leak(past));
        assert!(matches!(
            forward(&[live], &request("POST", &[], b"{}"), None),
            Err(Error::ResponseTooLarge)
        ));
        let (live, server) = serve_once(raw);
        assert!(matches!(
            forward(&[live], &request("GET", &[], b""), None),
            Err(Error::ResponseTooLarge)
        ));
        // It may find its client gone while it writes.
        let _ = server.join();
    }

    #[test]
    fn forward_refuses_before_connecting_and_fails_when_nothing_answers() {
        let dead = [dead_addr()];
        assert!(matches!(
            forward(&dead, &request("POST", &[], b""), None),
            Err(Error::UpstreamFailed)
        ));
        assert!(matches!(
            forward(&[], &request("GET", &[], b""), None),
            Err(Error::UpstreamFailed)
        ));
        // A method other than GET or POST, or a request that cannot be
        // framed, is refused without connecting: against a dead address,
        // connecting would have failed upstream instead.
        for method in ["PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"] {
            assert!(
                matches!(
                    forward(&dead, &request(method, &[], b""), None),
                    Err(Error::DestinationDenied)
                ),
                "{method}"
            );
        }
        assert!(matches!(
            forward(&dead, &request("POST", &[("x", "a\nb")], b""), None),
            Err(Error::InvalidSurrogate)
        ));
        assert_eq!(
            (CONNECT_TIMEOUT, IO_TIMEOUT, FORWARD_TIME, STARTING),
            (
                Duration::from_secs(5),
                Duration::from_secs(300),
                Duration::from_secs(1200),
                Duration::from_secs(30)
            )
        );
    }

    /// A local model's server that starts listening only after the run
    /// asked is waited for, and answers (#539): the first chat after its
    /// server started failed while the server wasn't listening yet.
    #[test]
    fn a_server_that_starts_listening_late_is_waited_for() {
        let (socket, addr) = held_dead();
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            rustix::net::listen(&socket, 1).unwrap();
            let listener = TcpListener::from(socket);
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.extend_from_slice(&byte);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .unwrap();
        });
        let asked = std::time::Instant::now();
        let reply = super::forward(
            &[addr],
            &request("GET", &[], b""),
            None,
            &crate::Cut::default(),
            &|_| {},
        )
        .unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"ok"[..]));
        assert!(asked.elapsed() >= Duration::from_millis(1000));
        server.join().unwrap();
    }

    /// The wait for a starting server ends at its bound, and at once on a
    /// cut, with nothing reached.
    #[test]
    fn the_wait_for_a_starting_server_ends_at_its_bound_or_a_cut() {
        let (_held, dead) = held_dead();
        let dead = [dead];
        let asked = std::time::Instant::now();
        assert!(matches!(
            connect_starting(&dead, &crate::Cut::default(), Duration::from_millis(1200)),
            Err(Error::UpstreamFailed)
        ));
        let waited = asked.elapsed();
        assert!(
            waited >= Duration::from_millis(1100) && waited < Duration::from_secs(5),
            "gave up after {waited:?}"
        );
        let cut = std::sync::Arc::new(crate::Cut::default());
        let cutter = {
            let cut = std::sync::Arc::clone(&cut);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                cut.cut();
            })
        };
        let asked = std::time::Instant::now();
        assert!(matches!(
            connect_starting(&dead, &cut, STARTING),
            Err(Error::UpstreamFailed)
        ));
        let waited = asked.elapsed();
        assert!(
            waited < Duration::from_secs(2),
            "cut, yet waited {waited:?}"
        );
        cutter.join().unwrap();
    }

    /// A forward cut before it connects opens no connection: the
    /// upstream never sees one come (#684).
    #[test]
    fn a_forward_cut_before_it_connects_opens_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let cut = crate::Cut::default();
        cut.cut();
        assert!(matches!(
            super::forward(&[addr], &request("GET", &[], b""), None, &cut, &|_| {}),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "it connected all the same"
        );
    }

    /// An upstream that trickles its answer a byte at a time is read no
    /// longer than the forward's time (#684).
    #[test]
    fn a_trickling_answer_ends_at_the_forwards_time() {
        struct Trickle(std::iter::Cycle<std::slice::Iter<'static, u8>>);
        impl Read for Trickle {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(Duration::from_millis(20));
                match (buffer.first_mut(), self.0.next()) {
                    (Some(slot), Some(&byte)) => {
                        *slot = byte;
                        Ok(1)
                    }
                    _ => Ok(0),
                }
            }
        }
        let started = std::time::Instant::now();
        let trickle = Trickle(b"HTTP/1.1 200 OK\r\nX-A: b\r\n".iter().cycle());
        assert!(matches!(
            read_response(within(trickle, Duration::from_millis(300)), false),
            Err(Error::UpstreamFailed)
        ));
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "read for {took:?}");
        // In its time, an answer is read whole.
        let whole =
            std::io::Cursor::new(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec());
        let reply = read_response(within(whole, Duration::from_secs(5)), false).unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"ok"[..]));
        // A time already past reads nothing.
        let none = std::io::Cursor::new(b"HTTP/1.1 200 OK\r\n\r\n".to_vec());
        assert!(read_response(within(none, Duration::ZERO), false).is_err());
    }

    /// `is_field_value`, called directly: no control character but tab.
    #[test]
    fn a_field_value_holds_no_line_break() {
        assert!(is_field_value("Bearer abc\tdef ~!"));
        assert!(is_field_value(""));
        for bad in ["a\r\nb", "a\nb", "a\rb", "a\u{0}b", "a\u{7f}b"] {
            assert!(!is_field_value(bad), "{bad:?}");
        }
    }
}
