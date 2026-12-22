//! HTTPS to a credentialed or public destination: rustls, over a
//! connection to the allowlist's pinned addresses, read under the local
//! client's bounds.
//!
//! - **Pinned.** The connection goes to the addresses the allowlist
//!   resolved at startup, never to a fresh lookup, and its peer is checked
//!   against them before a byte is written: DNS cannot be rebound between
//!   the allowlist check and the connection.
//! - **One root store.** The bundled Mozilla roots (`webpki-roots`), plus
//!   the operator's own CA bundle when one is given. The system CA store
//!   is never read, and nothing is decrypted in the middle: the broker is
//!   the TLS client, end to end, and every root it trusts is a file the
//!   owner can read.
//! - **Bounded.** The request is framed and the response read by
//!   [`crate::local`]'s HTTP/1.1 code, under its bounds on every line, the
//!   head and the body. A body that runs to the close must end with the
//!   server's `close_notify`; one that just stops is a truncation, and
//!   fails.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::proxy::{EgressRequest, EgressResponse};
use crate::{Error, Result};

/// How long the proxy waits to connect to an HTTPS destination.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How long each read or write on an HTTPS connection may block.
pub const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// The most an HTTPS forward takes in all, however its upstream trickles
/// (#684): a hosted model's answer comes well within it, and a run's end
/// cuts it sooner.
pub const FORWARD_TIME: Duration = Duration::from_secs(10 * 60);

/// The proxy's TLS client: its one root store, built once.
#[derive(Clone)]
pub struct TlsClient {
    config: Arc<ClientConfig>,
    operator_roots: usize,
}

impl std::fmt::Debug for TlsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsClient")
            .field("bundled_roots", &webpki_roots::TLS_SERVER_ROOTS.len())
            .field("operator_roots", &self.operator_roots)
            .finish_non_exhaustive()
    }
}

impl TlsClient {
    /// The bundled Mozilla roots, and nothing else.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidTrustBundle`] if the TLS configuration
    /// cannot be built (defensive: the bundled set always builds).
    pub fn bundled() -> Result<Self> {
        Self::build(Vec::new())
    }

    /// The bundled roots and every certificate in the operator's PEM
    /// `bundle`: hatchling's own CA, or a local service's.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidTrustBundle`] for a bundle that is not PEM,
    /// holds no certificate, or holds one rustls cannot use as a root.
    pub fn with_operator_bundle(bundle: &[u8]) -> Result<Self> {
        let invalid = |reason: String| Error::InvalidTrustBundle { reason };
        let certs = CertificateDer::pem_slice_iter(bundle)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| invalid(format!("not a PEM certificate bundle: {error}")))?;
        if certs.is_empty() {
            return Err(invalid(String::from("the bundle holds no certificate")));
        }
        Self::build(certs)
    }

    fn build(operator: Vec<CertificateDer<'static>>) -> Result<Self> {
        let invalid = |reason: String| Error::InvalidTrustBundle { reason };
        let mut roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let operator_roots = operator.len();
        for cert in operator {
            roots
                .add(cert)
                .map_err(|error| invalid(format!("a certificate is not a usable root: {error}")))?;
        }
        let config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|error| invalid(error.to_string()))?
                .with_root_certificates(roots)
                .with_no_client_auth();
        Ok(Self {
            config: Arc::new(config),
            operator_roots,
        })
    }

    /// How many roots the operator's bundle added.
    #[must_use]
    pub const fn operator_roots(&self) -> usize {
        self.operator_roots
    }

    /// A client connection to `name`, under this root store.
    pub(crate) fn connection(&self, name: ServerName<'static>) -> Result<ClientConnection> {
        ClientConnection::new(Arc::clone(&self.config), name).map_err(|error| {
            tracing::warn!(%error, "egress TLS connection could not start");
            Error::UpstreamFailed
        })
    }
}

/// Forwards `request` over HTTPS to one of `pinned`, the destination's
/// pinned addresses, with `credential` as the bearer if it has one.
///
/// The request is framed before connecting, so one that cannot be sent
/// never opens a connection.
///
/// # Errors
///
/// [`Error::InvalidSurrogate`] for a request that cannot be framed safely
/// or a destination that is no server name; [`Error::DestinationDenied`]
/// for a peer that is not a pinned address; [`Error::UpstreamFailed`] when
/// no pinned address answers, the handshake or certificate check fails,
/// or the response is malformed or truncated; [`Error::ResponseTooLarge`]
/// past the body bound.
///
/// A streamed reply's count of events goes to `progress` as it's read.
pub(crate) fn forward(
    tls: &TlsClient,
    pinned: &[SocketAddr],
    request: &EgressRequest,
    credential: Option<&[u8]>,
    cut: &crate::Cut,
    progress: &dyn Fn(u64),
) -> Result<EgressResponse> {
    let bytes = crate::local::request_bytes(request, credential)?;
    let posted = request.method == "POST";
    send_or_cut(
        tls,
        pinned,
        &request.destination,
        &bytes,
        posted,
        cut,
        progress,
    )
}

/// Sends the framed request `bytes` over HTTPS to one of `pinned`, the
/// addresses of `destination` (`host:port`), and reads the answer.
///
/// # Errors
///
/// As [`forward`].
pub(crate) fn send(
    tls: &TlsClient,
    pinned: &[SocketAddr],
    destination: &str,
    bytes: &[u8],
) -> Result<EgressResponse> {
    send_or_cut(
        tls,
        pinned,
        destination,
        bytes,
        false,
        &crate::Cut::default(),
        &|_| {},
    )
}

/// As [`send`], with its connection held for `cut` before a byte is sent:
/// the answer to a `POST` when `posted`, which may be a streamed model
/// reply. A `POST` sent whole is said to `progress` as 0, before a byte of
/// its answer is read; then a stream's count of events.
///
/// # Errors
///
/// As [`forward`], and [`Error::UpstreamFailed`] once cut.
fn send_or_cut(
    tls: &TlsClient,
    pinned: &[SocketAddr],
    destination: &str,
    bytes: &[u8],
    posted: bool,
    cut: &crate::Cut,
    progress: &dyn Fn(u64),
) -> Result<EgressResponse> {
    let stream = open(tls, pinned, destination, bytes, cut, FORWARD_TIME)?;
    if posted {
        // Sent whole: a paid call that fails from here was billed (WO-066).
        progress(0);
    }
    crate::local::read_watched(
        stream,
        posted,
        crate::MAX_HOSTED_STREAM_RESPONSE_BYTES,
        progress,
    )
}

/// Connects to one of `pinned`, the addresses of `destination`
/// (`host:port`), holds the connection for `cut`, sends the framed request
/// `bytes`, and gives back the stream its answer comes on. All of it, to
/// the answer's last byte, is done within `time` or fails.
///
/// # Errors
///
/// As [`forward`], and [`Error::UpstreamFailed`] once cut.
pub(crate) fn open(
    tls: &TlsClient,
    pinned: &[SocketAddr],
    destination: &str,
    bytes: &[u8],
    cut: &crate::Cut,
    time: Duration,
) -> Result<StreamOwned<ClientConnection, Timed>> {
    let now = Instant::now();
    let until = now.checked_add(time).unwrap_or(now);
    let host = destination
        .rsplit_once(':')
        .map(|(host, _)| host)
        .ok_or(Error::InvalidSurrogate)?;
    let name = ServerName::try_from(host.to_owned()).map_err(|_| Error::InvalidSurrogate)?;
    let tcp = connect(pinned, cut)?;
    cut.hold(&tcp)?;
    let connection = tls.connection(name)?;
    let mut stream = StreamOwned::new(connection, Timed { tcp, until });
    stream
        .write_all(bytes)
        .and_then(|()| stream.flush())
        .map_err(|error| {
            tracing::warn!(%error, %destination, "egress TLS request failed");
            Error::UpstreamFailed
        })?;
    Ok(stream)
}

/// A connection that must be done by a time.
///
/// The clock is looked at before each read and write of the socket itself,
/// under TLS, and no wait goes past it. A limit kept above TLS can't hold: one
/// read there goes on until a whole record has come, and a server may send it a
/// byte at a time.
#[derive(Debug)]
pub(crate) struct Timed {
    tcp: TcpStream,
    until: Instant,
}

impl Timed {
    /// The longest the next wait may be: what's left, up to [`IO_TIMEOUT`].
    fn wait(&self) -> std::io::Result<Duration> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(left.min(IO_TIMEOUT))
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.wait()?))?;
        self.tcp.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.wait()?))?;
        self.tcp.write(bytes)
    }

    /// A socket holds nothing back.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Connects to the first pinned address that answers, then checks that
/// the kernel connected to one of them before handing it back. A cut,
/// before any address or between them, opens nothing more (#684).
pub(crate) fn connect(pinned: &[SocketAddr], cut: &crate::Cut) -> Result<TcpStream> {
    for addr in pinned {
        if cut.is_cut() {
            return Err(Error::UpstreamFailed);
        }
        let Ok(stream) = TcpStream::connect_timeout(addr, CONNECT_TIMEOUT) else {
            continue;
        };
        let peer = stream.peer_addr().map_err(|_| Error::UpstreamFailed)?;
        if !pinned.contains(&peer) {
            tracing::warn!(peer = %peer, "egress peer is not a pinned address");
            return Err(Error::DestinationDenied);
        }
        return Ok(stream);
    }
    tracing::warn!("egress destination unreachable at its pinned addresses");
    Err(Error::UpstreamFailed)
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "the proxy's tests share this module's in-memory certificates"
)]
pub(crate) mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc;

    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

    use super::*;
    use crate::MAX_RESPONSE_BYTES;

    /// A forward no cut comes for.
    fn forward(
        tls: &TlsClient,
        pinned: &[SocketAddr],
        request: &EgressRequest,
        credential: Option<&[u8]>,
    ) -> Result<EgressResponse> {
        super::forward(
            tls,
            pinned,
            request,
            credential,
            &crate::Cut::default(),
            &|_| {},
        )
    }

    /// An HTTPS forward is held for its cut as a local one is: cut, it ends
    /// at once, and the upstream sees its client gone (#657).
    #[test]
    fn an_https_forward_cut_in_flight_ends_at_once() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // It takes the connection and the handshake's first bytes, and
        // never answers: what it reads after says how it ended.
        let upstream = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut buffer = [0_u8; 4096];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break Ok(()),
                    Ok(_) => {}
                    Err(error) => break Err(error.kind()),
                }
            }
        });
        let cut = crate::Cut::default();
        let cutter = cut.clone();
        let cutting = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            cutter.cut();
        });
        let started = Instant::now();
        let client = TlsClient::bundled().unwrap();
        let request = EgressRequest {
            method: String::from("GET"),
            destination: format!("localhost:{}", addr.port()),
            path: String::from("/"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        assert!(matches!(
            super::forward(&client, &[addr], &request, None, &cut, &|_| {}),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the forward waited {:?} after its cut",
            started.elapsed()
        );
        assert_eq!(
            upstream.join().unwrap(),
            Ok(()),
            "the upstream wasn't hung up on"
        );
        cutting.join().unwrap();
    }

    /// The time being up is said as that, not left to the system to refuse a
    /// wait of nothing.
    #[test]
    fn no_wait_is_left_once_the_time_is_up() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let until = Instant::now();
        let error = Timed { tcp, until }.wait().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    /// A server that sends one TLS record a byte at a time is held to the
    /// time: each byte comes well within the wait for one, and the record
    /// never ends.
    #[test]
    fn a_server_sending_a_byte_at_a_time_cannot_outlast_the_time() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            // A handshake record said to be 16 KiB long. It stops by itself
            // after four seconds, so the test fails without the limit, and
            // doesn't hang.
            let mut bytes = vec![0x16, 0x03, 0x03, 0x40, 0x00];
            bytes.resize(200, 0);
            for byte in bytes {
                if tcp.write_all(&[byte]).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = Instant::now();
        let opened = open(
            &TlsClient::bundled().unwrap(),
            &[addr],
            "localhost:443",
            b"GET / HTTP/1.1\r\n\r\n",
            &crate::Cut::default(),
            Duration::from_millis(400),
        );
        assert!(matches!(opened, Err(Error::UpstreamFailed)));
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(400), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    /// An HTTPS forward cut before it connects opens no connection (#684).
    #[test]
    fn an_https_forward_cut_before_it_connects_opens_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let cut = crate::Cut::default();
        cut.cut();
        let request = EgressRequest {
            method: String::from("GET"),
            destination: format!("localhost:{}", addr.port()),
            path: String::from("/"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: String::new(),
        };
        let client = TlsClient::bundled().unwrap();
        assert!(matches!(
            super::forward(&client, &[addr], &request, None, &cut, &|_| {}),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "it connected all the same"
        );
    }

    /// A throwaway CA, made fresh for this test, and a server certificate
    /// it signs for `name`: no key is ever committed. Built here as DER and
    /// signed with ring, so the tests need no certificate crate.
    pub(crate) struct Pki {
        pub(crate) ca_pem: String,
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    }

    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};

    // The OIDs, DER-encoded: the algorithms, the subject's common name,
    // and the four extensions a CA and a server certificate need.
    const OID_ECDSA_SHA256: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
    const OID_EC_PUBLIC_KEY: &[u8] = &[0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
    const OID_P256: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
    const OID_COMMON_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x04, 0x03];
    const OID_BASIC_CONSTRAINTS: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x13];
    const OID_KEY_USAGE: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x0f];
    const OID_EXT_KEY_USAGE: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x25];
    const OID_SUBJECT_ALT_NAME: &[u8] = &[0x06, 0x03, 0x55, 0x1d, 0x11];
    const OID_SERVER_AUTH: &[u8] = &[0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01];

    /// One DER element: `tag`, its definite length, `content`.
    fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let length = content.len();
        let mut out = vec![tag];
        if length < 0x80 {
            out.push(u8::try_from(length).unwrap());
        } else {
            let digits: Vec<u8> = length
                .to_be_bytes()
                .into_iter()
                .skip_while(|byte| *byte == 0)
                .collect();
            out.push(0x80 | u8::try_from(digits.len()).unwrap());
            out.extend(digits);
        }
        out.extend_from_slice(content);
        out
    }

    fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
        tlv(0x30, &parts.concat())
    }

    /// A name with one common name.
    fn name(common: &str) -> Vec<u8> {
        let attribute = seq(&[OID_COMMON_NAME.to_vec(), tlv(0x0c, common.as_bytes())]);
        seq(&[tlv(0x31, &attribute)])
    }

    fn extension(oid: &[u8], critical: bool, value: &[u8]) -> Vec<u8> {
        let mut parts = vec![oid.to_vec()];
        if critical {
            parts.push(vec![0x01, 0x01, 0xff]);
        }
        parts.push(tlv(0x04, value));
        seq(&parts)
    }

    /// A v3 certificate for `subject`'s public key, issued by `issuer` and
    /// signed by its key, valid from 2020 to 2120.
    fn certificate(
        serial: u8,
        issuer: &str,
        subject: &str,
        public_key: &[u8],
        extensions: &[Vec<u8>],
        signer: &EcdsaKeyPair,
    ) -> Vec<u8> {
        let algorithm = seq(&[OID_ECDSA_SHA256.to_vec()]);
        let key_info = seq(&[
            seq(&[OID_EC_PUBLIC_KEY.to_vec(), OID_P256.to_vec()]),
            tlv(0x03, &[&[0_u8][..], public_key].concat()),
        ]);
        let validity = seq(&[tlv(0x17, b"200101000000Z"), tlv(0x18, b"21200101000000Z")]);
        let tbs = seq(&[
            tlv(0xa0, &[0x02, 0x01, 0x02]),
            tlv(0x02, &[serial]),
            algorithm.clone(),
            name(issuer),
            validity,
            name(subject),
            key_info,
            tlv(0xa3, &seq(extensions)),
        ]);
        let signature = signer.sign(&SystemRandom::new(), &tbs).unwrap();
        seq(&[
            tbs,
            algorithm,
            tlv(0x03, &[&[0_u8][..], signature.as_ref()].concat()),
        ])
    }

    /// A fresh P-256 key: its PKCS#8 document and the key pair.
    fn key() -> (Vec<u8>, EcdsaKeyPair) {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        (pkcs8.as_ref().to_vec(), pair)
    }

    /// `der` as one PEM certificate.
    fn pem(der: &[u8]) -> String {
        use base64::Engine as _;
        let text = base64::engine::general_purpose::STANDARD.encode(der);
        let lines: Vec<&str> = text
            .as_bytes()
            .chunks(64)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lines.join("\n")
        )
    }

    pub(crate) fn pki(name: &str) -> Pki {
        const CA: &str = "hatchling test CA";
        let (_, ca_key) = key();
        let ca = certificate(
            1,
            CA,
            CA,
            ca_key.public_key().as_ref(),
            &[
                extension(OID_BASIC_CONSTRAINTS, true, &seq(&[vec![0x01, 0x01, 0xff]])),
                extension(OID_KEY_USAGE, true, &[0x03, 0x02, 0x01, 0x06]),
            ],
            &ca_key,
        );
        let (leaf_pkcs8, leaf_key) = key();
        let leaf = certificate(
            2,
            CA,
            name,
            leaf_key.public_key().as_ref(),
            &[
                extension(OID_BASIC_CONSTRAINTS, true, &seq(&[])),
                extension(OID_KEY_USAGE, true, &[0x03, 0x02, 0x07, 0x80]),
                extension(OID_EXT_KEY_USAGE, false, &seq(&[OID_SERVER_AUTH.to_vec()])),
                extension(
                    OID_SUBJECT_ALT_NAME,
                    false,
                    &seq(&[tlv(0x82, name.as_bytes())]),
                ),
            ],
            &ca_key,
        );
        Pki {
            ca_pem: pem(&ca),
            chain: vec![CertificateDer::from(leaf)],
            key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_pkcs8)),
        }
    }

    /// How the test server ends its answer.
    #[derive(Clone, Copy)]
    pub(crate) enum Ending {
        /// With TLS `close_notify`.
        Notify,
        /// By dropping the connection: a truncation, to the client.
        Drop,
        /// With `close_notify`, the answer itself coming only after a while.
        Late(Duration),
        /// By saying nothing more for a while, the connection open.
        Hold(Duration),
    }

    /// A TLS server on 127.0.0.1 with `pki`'s certificate, answering one
    /// request with `answer`. It sends back the request head it read.
    pub(crate) fn serve(
        pki: &Pki,
        answer: Vec<u8>,
        ending: Ending,
    ) -> (SocketAddr, mpsc::Receiver<String>) {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(pki.chain.clone(), pki.key.clone_key())
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (heads, head) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok((tcp, _)) = listener.accept() else {
                return;
            };
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut tls = StreamOwned::new(connection, tcp);
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                match tls.read(&mut byte) {
                    Ok(1) => request.extend_from_slice(&byte),
                    // A refused handshake, or the client gave up.
                    Ok(_) | Err(_) => return,
                }
            }
            let _ = heads.send(String::from_utf8_lossy(&request).into_owned());
            if let Ending::Late(late) = ending {
                std::thread::sleep(late);
            }
            let _ = tls.write_all(&answer);
            match ending {
                Ending::Hold(quiet) => {
                    let _ = tls.flush();
                    std::thread::sleep(quiet);
                }
                Ending::Notify | Ending::Late(_) => {
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                }
                Ending::Drop => {
                    let _ = tls.flush();
                }
            }
        });
        (addr, head)
    }

    fn get(destination: &str) -> EgressRequest {
        EgressRequest {
            method: String::from("GET"),
            destination: destination.to_owned(),
            path: String::from("/v1/models"),
            headers: vec![(String::from("accept"), String::from("application/json"))],
            body: Vec::new(),
            surrogate_b64: String::new(),
        }
    }

    fn trusting(pki: &Pki) -> TlsClient {
        TlsClient::with_operator_bundle(pki.ca_pem.as_bytes()).unwrap()
    }

    #[test]
    fn a_connection_starts_its_handshake_under_the_clients_roots() {
        let tls = TlsClient::bundled().unwrap();
        let name = ServerName::try_from("vendor.example").unwrap();
        let connection = tls.connection(name).unwrap();
        assert!(connection.is_handshaking());
        assert!(connection.wants_write(), "the client speaks first");
    }

    #[test]
    fn a_request_reaches_a_server_the_operator_trusts_with_its_credential() {
        let pki = pki("localhost");
        let (addr, head) = serve(
            &pki,
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
            Ending::Notify,
        );
        let destination = format!("localhost:{}", addr.port());
        let response = forward(
            &trusting(&pki),
            &[addr],
            &get(&destination),
            Some(b"secret-key"),
        )
        .unwrap();
        assert_eq!(
            (response.status, response.body.as_slice()),
            (200, b"hello".as_slice())
        );
        let head = head.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head.starts_with("GET /v1/models HTTP/1.1\r\n"), "{head}");
        let host = format!("\r\nHost: {destination}\r\n");
        assert!(head.contains(&host), "{head}");
        assert!(
            head.contains("\r\nAuthorization: Bearer secret-key\r\n"),
            "{head}"
        );
        assert!(head.contains("\r\naccept: application/json\r\n"), "{head}");
    }

    /// A credential that a header can't carry goes nowhere over HTTPS
    /// either: the server's one answer is still there for a good one
    /// (#959).
    #[test]
    fn a_credential_no_header_carries_is_never_sent() {
        let pki = pki("localhost");
        let (addr, head) = serve(
            &pki,
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
            Ending::Notify,
        );
        let destination = format!("localhost:{}", addr.port());
        let sent = |credential: &[u8]| {
            forward(
                &trusting(&pki),
                &[addr],
                &get(&destination),
                Some(credential),
            )
        };
        for bad in [&b"key\nX: 1"[..], b"key\rX: 1", b"key\0"] {
            assert!(matches!(sent(bad), Err(Error::UpstreamFailed)), "{bad:?}");
        }
        assert_eq!(sent(b"good").unwrap().status, 200);
        let head = head.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            head.contains("\r\nAuthorization: Bearer good\r\n"),
            "{head}"
        );
    }

    #[test]
    fn the_bundled_roots_alone_refuse_a_private_ca() {
        let pki = pki("localhost");
        let (addr, head) = serve(&pki, b"HTTP/1.1 200 OK\r\n\r\n".to_vec(), Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        let bundled = TlsClient::bundled().unwrap();
        assert_eq!(bundled.operator_roots(), 0);
        assert!(matches!(
            forward(&bundled, &[addr], &get(&destination), None),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            head.recv_timeout(Duration::from_secs(5)).is_err(),
            "no request reached it"
        );
    }

    #[test]
    fn a_certificate_for_another_name_is_refused() {
        let pki = pki("wrong.test");
        let (addr, head) = serve(&pki, b"HTTP/1.1 200 OK\r\n\r\n".to_vec(), Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        assert!(matches!(
            forward(&trusting(&pki), &[addr], &get(&destination), None),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            head.recv_timeout(Duration::from_secs(5)).is_err(),
            "no request reached it"
        );
    }

    #[test]
    fn a_body_that_runs_to_the_close_needs_close_notify() {
        let pki = pki("localhost");
        let to_close = b"HTTP/1.1 200 OK\r\n\r\nall of it".to_vec();
        let (addr, _) = serve(&pki, to_close.clone(), Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        let response = forward(&trusting(&pki), &[addr], &get(&destination), None).unwrap();
        assert_eq!(response.body, b"all of it");
        let (addr, _) = serve(&pki, to_close, Ending::Drop);
        let destination = format!("localhost:{}", addr.port());
        assert!(
            matches!(
                forward(&trusting(&pki), &[addr], &get(&destination), None),
                Err(Error::UpstreamFailed)
            ),
            "a connection that just stops is a truncation"
        );
    }

    #[test]
    fn a_response_past_the_bound_is_refused() {
        let pki = pki("localhost");
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            MAX_RESPONSE_BYTES + 1
        )
        .into_bytes();
        answer.extend(std::iter::repeat_n(b'x', MAX_RESPONSE_BYTES + 1));
        let (addr, _) = serve(&pki, answer, Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        assert!(matches!(
            forward(&trusting(&pki), &[addr], &get(&destination), None),
            Err(Error::ResponseTooLarge)
        ));
    }

    /// A streamed reply past [`MAX_RESPONSE_BYTES`] is read when it
    /// answers a `POST`, a model call, and refused when it answers a
    /// `GET`, or a search's [`send`] (WO-064).
    #[test]
    fn a_long_stream_is_read_only_for_a_post() {
        let pki = pki("localhost");
        let len = MAX_RESPONSE_BYTES + 1;
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {len}\r\n\r\n"
        )
        .into_bytes();
        answer.extend(std::iter::repeat_n(b'x', len));
        let (addr, _) = serve(&pki, answer.clone(), Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        let post = EgressRequest {
            method: String::from("POST"),
            ..get(&destination)
        };
        let reply = forward(&trusting(&pki), &[addr], &post, None).unwrap();
        assert_eq!(reply.body.len(), len);
        let (addr, _) = serve(&pki, answer.clone(), Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        assert!(matches!(
            forward(&trusting(&pki), &[addr], &get(&destination), None),
            Err(Error::ResponseTooLarge)
        ));
        let (addr, _) = serve(&pki, answer, Ending::Notify);
        let destination = format!("localhost:{}", addr.port());
        let bytes = crate::local::request_bytes(&post, None).unwrap();
        assert!(matches!(
            send(&trusting(&pki), &[addr], &destination, &bytes),
            Err(Error::ResponseTooLarge)
        ));
    }

    /// A streamed reply over HTTPS, a hosted model's, is held to its own
    /// bound, past a local server's: read at exactly
    /// [`crate::MAX_HOSTED_STREAM_RESPONSE_BYTES`], refused a byte past it
    /// (WO-064 slice 3).
    #[test]
    fn a_hosted_stream_is_bounded_at_its_own_limit() {
        const { assert!(crate::MAX_STREAM_RESPONSE_BYTES < crate::MAX_HOSTED_STREAM_RESPONSE_BYTES) };
        assert_eq!(crate::MAX_HOSTED_STREAM_RESPONSE_BYTES, 16 << 20, "16 MiB");
        let pki = pki("localhost");
        for (len, read) in [
            (crate::MAX_HOSTED_STREAM_RESPONSE_BYTES, true),
            (crate::MAX_HOSTED_STREAM_RESPONSE_BYTES + 1, false),
        ] {
            let mut answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {len}\r\n\r\n"
            )
            .into_bytes();
            answer.extend(std::iter::repeat_n(b'x', len));
            let (addr, _) = serve(&pki, answer, Ending::Notify);
            let destination = format!("localhost:{}", addr.port());
            let post = EgressRequest {
                method: String::from("POST"),
                ..get(&destination)
            };
            match forward(&trusting(&pki), &[addr], &post, None) {
                Ok(reply) => assert!(read && reply.body.len() == len, "{len}"),
                Err(error) => assert!(
                    !read && matches!(error, Error::ResponseTooLarge),
                    "{len}: {error}"
                ),
            }
        }
    }

    /// A streamed model reply over HTTPS says how far it has got as it's
    /// read, as a local one does, and a `GET`'s says nothing (WO-064).
    #[test]
    fn an_https_stream_says_how_far_it_has_got() {
        let pki = pki("localhost");
        let events = b"data: {\"n\":1}\n\ndata: {\"n\":2}\n\ndata: [DONE]\n\n";
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
            events.len()
        )
        .into_bytes();
        answer.extend_from_slice(events);
        // A `POST` says it was sent, then how far its stream got.
        for (method, heard) in [("POST", &[0, 2][..]), ("GET", &[][..])] {
            let (addr, _) = serve(&pki, answer.clone(), Ending::Notify);
            let destination = format!("localhost:{}", addr.port());
            let request = EgressRequest {
                method: String::from(method),
                ..get(&destination)
            };
            let said = std::cell::RefCell::new(Vec::new());
            let reply = super::forward(
                &trusting(&pki),
                &[addr],
                &request,
                None,
                &crate::Cut::default(),
                &|events| said.borrow_mut().push(events),
            )
            .unwrap();
            assert_eq!(reply.body, events, "{method}");
            assert_eq!(said.take(), heard, "{method}");
        }
    }

    #[test]
    fn only_the_pinned_addresses_are_dialed() {
        let pki = pki("localhost");
        let (addr, head) = serve(&pki, b"HTTP/1.1 200 OK\r\n\r\n".to_vec(), Ending::Notify);
        // The destination names the live server, but its pin is a port
        // nothing listens on: the proxy never looks the name up again.
        let closed = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let destination = format!("localhost:{}", addr.port());
        assert!(matches!(
            forward(&trusting(&pki), &[closed], &get(&destination), None),
            Err(Error::UpstreamFailed)
        ));
        assert!(
            head.recv_timeout(Duration::from_millis(300)).is_err(),
            "the live server was never dialed"
        );
        assert!(matches!(
            connect(&[], &crate::Cut::default()),
            Err(Error::UpstreamFailed)
        ));
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(IO_TIMEOUT, Duration::from_secs(30));
        assert_eq!(FORWARD_TIME, Duration::from_secs(600));
    }

    #[test]
    fn a_destination_that_names_no_server_is_refused_before_connecting() {
        let client = TlsClient::bundled().unwrap();
        let nowhere = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        for destination in ["no-port", "[::1]:443"] {
            assert!(
                matches!(
                    forward(&client, &[nowhere], &get(destination), None),
                    Err(Error::InvalidSurrogate)
                ),
                "{destination}"
            );
        }
    }

    #[test]
    fn the_root_store_is_the_bundled_set_plus_the_operators() {
        assert_eq!(TlsClient::build(Vec::new()).unwrap().operator_roots(), 0);
        let pki = pki("localhost");
        let ca = CertificateDer::from_pem_slice(pki.ca_pem.as_bytes()).unwrap();
        assert_eq!(TlsClient::build(vec![ca]).unwrap().operator_roots(), 1);
        assert!(matches!(
            TlsClient::build(vec![CertificateDer::from(vec![0_u8; 3])]),
            Err(Error::InvalidTrustBundle { .. })
        ));
    }

    #[test]
    fn an_operator_bundle_must_hold_usable_certificates() {
        let pki = pki("localhost");
        let client = trusting(&pki);
        assert_eq!(client.operator_roots(), 1);
        let shown = format!("{client:?}");
        assert!(shown.contains("operator_roots: 1"), "{shown}");
        let two = format!("{}{}", pki.ca_pem, self::pki("x.test").ca_pem);
        assert_eq!(
            TlsClient::with_operator_bundle(two.as_bytes())
                .unwrap()
                .operator_roots(),
            2
        );
        for (bundle, why) in [
            (&b""[..], "holds no certificate"),
            (b"not a certificate at all", "holds no certificate"),
            (
                b"-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n",
                "not a PEM certificate bundle",
            ),
            (
                b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
                "not a usable root",
            ),
        ] {
            let refused = TlsClient::with_operator_bundle(bundle);
            assert!(
                matches!(&refused, Err(Error::InvalidTrustBundle { reason }) if reason.contains(why)),
                "{why}: {refused:?}"
            );
        }
    }
}
