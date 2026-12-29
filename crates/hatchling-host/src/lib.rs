//! Hatchling's frontend host: the UI's way to the broker.
//!
//! A browser can't open a Unix socket, so the host serves the built UI on
//! `127.0.0.1` and carries the browser's WebSocket to the broker's UI
//! socket (`HATCHLING_UI_SOCKET`), frame for frame. It is a transport
//! and nothing more: it decides nothing about what a message may do, and
//! the `arch` check holds it to that (its dependencies, and no
//! authorization vocabulary in its code). Every hello it carries must
//! hold the UI token, which the broker checks; the host only prints the
//! address to open, with the token in the URL's fragment, which a
//! browser never sends to a server.
//!
//! - [`http`]: the request head, the UI's files, and the upgrade.
//! - [`websocket`]: the frames, read strictly.
//! - [`bridge`]: one browser to one broker connection.

pub mod bridge;
pub mod cli;
pub mod environment;
pub mod http;
pub mod port;
pub mod websocket;

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// The port the host serves on unless told otherwise.
pub const DEFAULT_PORT: u16 = 7340;

/// The most connections served at once.
pub const MAX_CONNECTIONS: usize = 16;

/// How long a new connection may take to send its request's head.
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a kept connection may sit idle between requests before it's
/// closed, so the idle connections a browser keeps don't hold the host's
/// [`MAX_CONNECTIONS`] for long.
pub const KEEP_ALIVE_IDLE: Duration = Duration::from_secs(5);

/// How long one answer, or one message on a browser's channel, may take to
/// be read. A browser that stops reading is let go, so it can't hold one of
/// the host's [`MAX_CONNECTIONS`] for good.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// The most requests one connection is answered before it's closed: a
/// browser reuses one for many files, but none keeps it for good.
pub const MAX_REQUESTS_PER_CONNECTION: usize = 256;

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A read or write failed.
    #[error("I/O failed: {0}")]
    Io(#[from] std::io::Error),
    /// The browser sent a frame the host doesn't accept.
    #[error("refused a frame: {0}")]
    Frame(&'static str),
    /// The browser sent a request the host doesn't answer.
    #[error("refused a request: {0}")]
    Request(&'static str),
    /// A message couldn't be framed to the broker.
    #[error("the broker's framing failed: {0}")]
    Broker(#[from] hatchling_core::Error),
    /// A required setting is missing.
    #[error("missing required configuration {0}; set it in the environment")]
    Missing(&'static str),
    /// A setting is invalid.
    #[error("invalid configuration {key}: {reason}")]
    Invalid {
        /// The setting.
        key: &'static str,
        /// Why.
        reason: String,
    },
    /// Nothing listens on the app's port.
    #[error(
        "the app isn't being served on 127.0.0.1:{port} yet, so there's no address to open. To see why: systemctl status 'hatchling-host@*', and journalctl -u 'hatchling-host@*'"
    )]
    NotServed {
        /// The port.
        port: u16,
    },
    /// A program of another account listens on the app's port.
    #[error(
        "a program of another account on this machine is using 127.0.0.1:{port}, where the app is served. The address isn't printed, as it holds a key to your agent. To see which program: sudo ss -ltnp 'sport = :{port}'. Once it has stopped: sudo systemctl restart 'hatchling-host@*'"
    )]
    AnotherAccounts {
        /// The port.
        port: u16,
    },
    /// The host can't serve on a port that another program has.
    #[error(
        "127.0.0.1:{port} is taken: another program listens there, so the app isn't served. To see which: sudo ss -ltnp 'sport = :{port}'"
    )]
    PortTaken {
        /// The port.
        port: u16,
    },
}

/// The host's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The broker's UI socket.
    pub ui_socket: PathBuf,
    /// The built frontend.
    pub ui_dir: PathBuf,
    /// The port on `127.0.0.1`.
    pub port: u16,
    /// The broker's operator socket, when the Machine view is served too.
    pub operator_socket: Option<PathBuf>,
    /// Where the vault keeper waits while it's locked, when that's known.
    pub unlock_socket: Option<PathBuf>,
}

impl Settings {
    /// The settings `get` reads.
    ///
    /// # Errors
    ///
    /// [`Error::Missing`] for a required setting, and [`Error::Invalid`]
    /// for a relative path or a port that isn't one.
    pub fn parse(get: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let absolute_path = |key: &'static str, raw: &str| -> Result<PathBuf, Error> {
            let path = PathBuf::from(raw);
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(Error::Invalid {
                    key,
                    reason: format!("must be an absolute path, not {raw:?}"),
                })
            }
        };
        let absolute = |key: &'static str| -> Result<PathBuf, Error> {
            let raw = get(key).ok_or(Error::Missing(key))?;
            absolute_path(key, &raw)
        };
        let port = match get(environment::HATCHLING_HOST_PORT.name) {
            None => DEFAULT_PORT,
            Some(raw) => raw.trim().parse().map_err(|_| Error::Invalid {
                key: "HATCHLING_HOST_PORT",
                reason: format!("must be a port number, not {raw:?}"),
            })?,
        };
        let operator_socket = get(environment::HATCHLING_OPERATOR_SOCKET.name)
            .map(|raw| absolute_path("HATCHLING_OPERATOR_SOCKET", &raw))
            .transpose()?;
        let unlock_socket = get(environment::HATCHLING_UNLOCK_SOCKET.name)
            .map(|raw| absolute_path("HATCHLING_UNLOCK_SOCKET", &raw))
            .transpose()?;
        Ok(Self {
            ui_socket: absolute(environment::HATCHLING_UI_SOCKET.name)?,
            ui_dir: absolute(environment::HATCHLING_HOST_UI.name)?,
            port,
            operator_socket,
            unlock_socket,
        })
    }
}

/// Where the broker keeps the token for `socket` (the UI's or the
/// operator's): the socket's path with `.token` added.
#[must_use]
pub fn token_path(socket: &Path) -> PathBuf {
    let mut path = socket.as_os_str().to_owned();
    path.push(".token");
    PathBuf::from(path)
}

/// The token the broker minted for `socket`, the setting `key` names, to
/// put in the address the person opens.
///
/// # Errors
///
/// [`Error::Invalid`] when it can't be read: the broker isn't running
/// with that socket, or runs as another user.
pub fn read_token(socket: &Path, key: &'static str) -> Result<String, Error> {
    let path = token_path(socket);
    std::fs::read_to_string(&path)
        .map(|token| token.trim().to_owned())
        .map_err(|error| Error::Invalid {
            key,
            reason: format!(
                "the token {} can't be read ({error}): is the broker running with this socket, as this user?",
                path.display()
            ),
        })
}

/// The address to open: the UI on `port`, with `token` in the fragment as
/// `#hatchling-ui=<token>`, which the UI takes and clears before its own
/// routing reads the fragment.
#[must_use]
pub fn address(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/#hatchling-ui={token}")
}

/// The Machine view's address on `port`, with the operator's `token` in
/// the fragment as `#hatchling-operator=<token>`.
#[must_use]
pub fn machine_address(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/machine.html#hatchling-operator={token}")
}

/// Binds the host's listener on `127.0.0.1` only.
///
/// # Errors
///
/// [`Error::PortTaken`] when another program has the port, and [`Error::Io`]
/// when it can't be bound otherwise.
pub fn bind(port: u16) -> Result<TcpListener, Error> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            Error::PortTaken { port }
        } else {
            Error::Io(error)
        }
    })
}

/// Answers one connection: the UI's files, or the upgrade and its bridge.
///
/// A connection that asked for files is kept for the next one (#527), so a
/// load of the app's many files opens a few connections, not one each.
///
/// # Errors
///
/// As [`http::read_head`], [`http::answer`] and [`bridge::bridge`].
pub fn handle(stream: TcpStream, settings: &Settings) -> Result<(), Error> {
    serve_connection(stream, settings, Waits::HOST, &AtomicUsize::new(1))
}

/// How long a connection is waited on.
#[derive(Debug, Clone, Copy)]
struct Waits {
    /// For its next request, once it's kept.
    idle: Duration,
    /// For it to read one answer, or one message on its channel.
    write: Duration,
}

impl Waits {
    /// The host's own.
    const HOST: Self = Self {
        idle: KEEP_ALIVE_IDLE,
        write: WRITE_TIMEOUT,
    };
}

/// [`handle`], waiting on the connection as `waits` says, and keeping none
/// while `open` says more than half of [`MAX_CONNECTIONS`] are taken.
fn serve_connection(
    stream: TcpStream,
    settings: &Settings,
    waits: Waits,
    open: &AtomicUsize,
) -> Result<(), Error> {
    let mut head = http::read_head(&mut By::deadline(&stream, HEAD_TIMEOUT))?;
    let mut answered = 1;
    loop {
        // The port the request arrived on: the configured one may be 0.
        let port = stream.local_addr()?.port();
        let mut answer = By::deadline(&stream, waits.write);
        if !head.addressed_to(port) {
            return http::forbid(&mut answer);
        }
        let socket = match head.websocket() {
            Some((http::Channel::Ui, key)) => Some((&settings.ui_socket, key)),
            Some((http::Channel::Operator, key)) => settings
                .operator_socket
                .as_ref()
                .map(|socket| (socket, key)),
            None => None,
        };
        let keep = answered < MAX_REQUESTS_PER_CONNECTION
            && open.load(Ordering::SeqCst) <= MAX_CONNECTIONS / 2
            && head.keeps_alive();
        match socket {
            Some(_) if !head.from_page_on(port) => return http::forbid(&mut answer),
            Some((socket, key)) => {
                http::accept_upgrade(&mut answer, key)?;
                stream.set_read_timeout(None)?;
                return bridge::bridge(stream, socket, waits.write);
            }
            None if head.asks_if_locked() => http::locked(&mut answer, locked(settings), keep)?,
            None => http::answer(&mut answer, &settings.ui_dir, &head, keep)?,
        }
        if !keep {
            return Ok(());
        }
        // A kept connection the browser closes, leaves idle, or sends a
        // head it can't finish in time, ends here.
        let Ok(next) = http::read_head(&mut By::deadline(&stream, waits.idle)) else {
            return Ok(());
        };
        head = next;
        answered += 1;
    }
}

/// A connection read or written by a deadline: each read and write waits
/// only as long as is left, so a head sent a byte at a time, or an answer
/// read a byte at a time, still ends when it's due.
struct By<'stream> {
    stream: &'stream TcpStream,
    deadline: std::time::Instant,
}

impl<'stream> By<'stream> {
    /// `stream`, read and written until `within` from now.
    fn deadline(stream: &'stream TcpStream, within: Duration) -> Self {
        Self {
            stream,
            deadline: std::time::Instant::now() + within,
        }
    }

    /// How long is left.
    ///
    /// # Errors
    ///
    /// [`std::io::ErrorKind::TimedOut`] once none is.
    fn left(&self) -> std::io::Result<Duration> {
        let left = self
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            Err(std::io::ErrorKind::TimedOut.into())
        } else {
            Ok(left)
        }
    }
}

impl std::io::Read for By<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.set_read_timeout(Some(self.left()?))?;
        let mut stream = self.stream;
        std::io::Read::read(&mut stream, buf)
    }
}

impl std::io::Write for By<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.set_write_timeout(Some(self.left()?))?;
        let mut stream = self.stream;
        std::io::Write::write(&mut stream, buf)
    }

    /// Nothing to do: a socket holds nothing back.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether the vault keeper is waiting to be unlocked: all the host knows
/// of it, and all it says.
fn locked(settings: &Settings) -> bool {
    settings
        .unlock_socket
        .as_ref()
        .is_some_and(|socket| std::fs::symlink_metadata(socket).is_ok())
}

/// Serves `listener` forever, each connection on its own thread, at most
/// [`MAX_CONNECTIONS`] at once; one past that is closed at once.
pub fn serve(listener: &TcpListener, settings: &Settings) -> ! {
    let open = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        loop {
            let Ok((stream, _)) = listener.accept() else {
                continue;
            };
            if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                open.fetch_sub(1, Ordering::SeqCst);
                drop(stream);
                continue;
            }
            let open = &open;
            scope.spawn(move || {
                if let Err(error) = serve_connection(stream, settings, Waits::HOST, open) {
                    tracing::debug!(?error, "connection ended");
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixListener;

    use hatchling_core::framing::{read_frame, write_frame};

    use super::*;

    fn parse(vars: &[(&str, &str)]) -> Result<Settings, Error> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Settings::parse(|key| vars.get(key).cloned())
    }

    #[test]
    fn settings_need_both_paths_absolute_and_a_real_port() {
        let both = [
            ("HATCHLING_UI_SOCKET", "/run/hatchling/ui.sock"),
            ("HATCHLING_HOST_UI", "/srv/hatchling/ui"),
        ];
        let settings = parse(&both).unwrap();
        assert_eq!(settings.port, DEFAULT_PORT);
        assert_eq!(settings.operator_socket, None);
        let mut operated = both.to_vec();
        operated.push(("HATCHLING_OPERATOR_SOCKET", "/run/hatchling/operator.sock"));
        assert_eq!(
            parse(&operated).unwrap().operator_socket,
            Some(PathBuf::from("/run/hatchling/operator.sock"))
        );
        let mut relative = both.to_vec();
        relative.push(("HATCHLING_OPERATOR_SOCKET", "operator.sock"));
        assert!(matches!(
            parse(&relative),
            Err(Error::Invalid {
                key: "HATCHLING_OPERATOR_SOCKET",
                ..
            })
        ));
        assert_eq!(settings.ui_socket, PathBuf::from("/run/hatchling/ui.sock"));
        assert_eq!(settings.ui_dir, PathBuf::from("/srv/hatchling/ui"));
        let mut chosen = both.to_vec();
        chosen.push(("HATCHLING_HOST_PORT", " 0 "));
        assert_eq!(parse(&chosen).unwrap().port, 0);
        let mut bad = both.to_vec();
        bad.push(("HATCHLING_HOST_PORT", "70000"));
        assert!(matches!(
            parse(&bad),
            Err(Error::Invalid {
                key: "HATCHLING_HOST_PORT",
                ..
            })
        ));
        assert!(matches!(
            parse(&[("HATCHLING_HOST_UI", "/srv/ui")]),
            Err(Error::Missing("HATCHLING_UI_SOCKET"))
        ));
        assert!(matches!(
            parse(&[("HATCHLING_UI_SOCKET", "/run/ui.sock")]),
            Err(Error::Missing("HATCHLING_HOST_UI"))
        ));
        assert!(matches!(
            parse(&[
                ("HATCHLING_UI_SOCKET", "ui.sock"),
                ("HATCHLING_HOST_UI", "/srv/ui")
            ]),
            Err(Error::Invalid {
                key: "HATCHLING_UI_SOCKET",
                ..
            })
        ));
        assert!(matches!(
            parse(&[
                ("HATCHLING_UI_SOCKET", "/run/ui.sock"),
                ("HATCHLING_HOST_UI", "dist")
            ]),
            Err(Error::Invalid {
                key: "HATCHLING_HOST_UI",
                ..
            })
        ));
    }

    #[test]
    fn the_token_is_read_beside_the_socket_and_goes_only_in_the_fragment() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("ui.sock");
        assert_eq!(token_path(&socket), dir.join("ui.sock.token"));
        assert!(matches!(
            read_token(&socket, "HATCHLING_UI_SOCKET"),
            Err(Error::Invalid {
                key: "HATCHLING_UI_SOCKET",
                ..
            })
        ));
        assert!(matches!(
            read_token(&socket, "HATCHLING_OPERATOR_SOCKET"),
            Err(Error::Invalid {
                key: "HATCHLING_OPERATOR_SOCKET",
                ..
            })
        ));
        std::fs::write(token_path(&socket), "abc123\n").unwrap();
        assert_eq!(
            read_token(&socket, "HATCHLING_UI_SOCKET").unwrap(),
            "abc123"
        );
        assert_eq!(
            address(7340, "abc123"),
            "http://127.0.0.1:7340/#hatchling-ui=abc123"
        );
        assert_eq!(
            machine_address(7340, "abc123"),
            "http://127.0.0.1:7340/machine.html#hatchling-operator=abc123"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The app's question gets its answer, over a real connection, and
    /// not a file by that name.
    #[test]
    fn the_app_can_ask_if_its_locked() {
        use std::io::{Read as _, Write as _};
        let dir = std::env::temp_dir().join(format!("hatchling-host-ask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("unlock.sock");
        std::fs::write(&socket, b"").unwrap();
        let settings = Settings {
            ui_socket: dir.join("ui.sock"),
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: None,
            unlock_socket: Some(socket),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            serve_connection(stream, &settings, idle_for(QUICK), &AtomicUsize::new(1))
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            client,
            "GET /hatchling-locked HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        serving.join().unwrap().unwrap();
        assert!(answer.ends_with("{\"locked\":true}"), "{answer}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether it's locked is the host's to say to its own pages alone:
    /// asked by another name, a rebound one, it's refused, and says nothing.
    #[test]
    fn another_host_is_refused_the_locked_answer() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("unlock.sock");
        std::fs::write(&socket, b"").unwrap();
        let settings = Settings {
            ui_socket: dir.join("ui.sock"),
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: None,
            unlock_socket: Some(socket),
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle(stream, &settings)
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            client,
            "GET /hatchling-locked HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        serving.join().unwrap().unwrap();
        assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");
        assert!(!answer.contains("locked"), "{answer}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The socket being there is what locked means, and nothing else is
    /// looked at.
    #[test]
    fn locked_means_the_keepers_socket_is_there() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("unlock.sock");
        let mut settings = parse(&[
            ("HATCHLING_UI_SOCKET", "/run/ui.sock"),
            ("HATCHLING_HOST_UI", "/srv/ui"),
            ("HATCHLING_UNLOCK_SOCKET", socket.to_str().unwrap()),
        ])
        .unwrap();
        assert_eq!(settings.unlock_socket.as_deref(), Some(socket.as_path()));
        assert!(!locked(&settings));
        std::fs::write(&socket, b"").unwrap();
        assert!(locked(&settings));
        settings.unlock_socket = None;
        assert!(!locked(&settings));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            parse(&[
                ("HATCHLING_UI_SOCKET", "/run/ui.sock"),
                ("HATCHLING_HOST_UI", "/srv/ui"),
                ("HATCHLING_UNLOCK_SOCKET", "relative"),
            ])
            .is_err()
        );
    }

    #[test]
    fn the_host_binds_loopback_only() {
        let listener = bind(0).unwrap();
        let local = listener.local_addr().unwrap();
        assert!(local.ip().is_loopback(), "{local}");
        assert_ne!(local.port(), 0);
        // Held here, so taken: what's said names the port and what to do.
        let taken = bind(local.port()).unwrap_err();
        assert_eq!(
            taken.to_string(),
            format!(
                "127.0.0.1:{0} is taken: another program listens there, so the app isn't served. To see which: sudo ss -ltnp 'sport = :{0}'",
                local.port()
            )
        );
    }

    /// A browser's side of the upgrade, on `stream`.
    fn upgrade(stream: &mut TcpStream) {
        upgrade_on(stream, "/ui");
    }

    /// A browser's upgrade to `path`, from a page the host on `port`
    /// served, as its own page sends it.
    fn upgrade_request(path: &str, port: u16) -> String {
        format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )
    }

    /// The fake broker's side of the next connection to `listener`,
    /// within five seconds: a channel never carried fails the test
    /// instead of hanging it.
    fn accepted(listener: &UnixListener) -> std::os::unix::net::UnixStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let accepted = loop {
            match listener.accept() {
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => break other,
            }
        };
        let (stream, _) = accepted.expect("a channel reaches the broker within five seconds");
        stream.set_nonblocking(false).unwrap();
        stream
    }

    /// The opening handshake for `path`, read to its end.
    fn upgrade_on(stream: &mut TcpStream, path: &str) {
        let port = stream.peer_addr().unwrap().port();
        stream
            .write_all(upgrade_request(path, port).as_bytes())
            .unwrap();
        let mut answer = Vec::new();
        let mut byte = [0_u8; 1];
        while !answer.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            answer.extend_from_slice(&byte);
        }
        assert!(answer.starts_with(b"HTTP/1.1 101 "));
    }

    /// A masked text frame, as a browser sends one.
    fn masked(text: &[u8]) -> Vec<u8> {
        let mask = [7_u8, 1, 9, 3];
        let mut frame = vec![0x81, 0x80 + u8::try_from(text.len()).unwrap()];
        frame.extend_from_slice(&mask);
        frame.extend(text.iter().zip(mask.iter().cycle()).map(|(b, k)| b ^ k));
        frame
    }

    #[test]
    fn a_browsers_messages_reach_the_broker_and_its_answers_come_back_unchanged() {
        let dir =
            std::env::temp_dir().join(format!("hatchling-host-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("ui.sock");
        let broker = UnixListener::bind(&socket).unwrap();
        let settings = Settings {
            ui_socket: socket,
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: None,
            unlock_socket: None,
        };
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                handle(stream, &settings)
            });
            let fake_broker = scope.spawn(|| {
                let stream = accepted(&broker);
                let heard = read_frame(&stream).unwrap();
                write_frame(&stream, b"{\"type\":\"welcome\"}").unwrap();
                heard
            });
            let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            browser
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            upgrade(&mut browser);
            browser.write_all(&masked(b"{\"type\":\"hello\"}")).unwrap();
            assert_eq!(websocket_text(&mut browser), b"{\"type\":\"welcome\"}");
            assert_eq!(fake_broker.join().unwrap(), b"{\"type\":\"hello\"}");
            // The broker gone: the browser is told it's closing.
            let mut close = [0_u8; 2];
            browser.read_exact(&mut close).unwrap();
            assert_eq!(close, [0x88, 0]);
            drop(browser);
            let _ = host.join().unwrap();
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_ping_is_answered_and_a_browser_that_closes_ends_the_brokers_side() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("ui.sock");
        let broker = UnixListener::bind(&socket).unwrap();
        let settings = Settings {
            ui_socket: socket,
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: None,
            unlock_socket: None,
        };
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                handle(stream, &settings)
            });
            let fake_broker = scope.spawn(|| {
                let stream = accepted(&broker);
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                hatchling_core::framing::read_frame_or_eof(&stream).unwrap()
            });
            let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            browser
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            upgrade(&mut browser);
            // A masked ping with "hi": answered with a pong holding it.
            browser
                .write_all(&[0x89, 0x82, 0, 0, 0, 0, b'h', b'i'])
                .unwrap();
            let mut pong = [0_u8; 4];
            browser.read_exact(&mut pong).unwrap();
            assert_eq!(pong, [0x8A, 2, b'h', b'i']);
            // A masked close: the broker's side sees its connection end.
            browser.write_all(&[0x88, 0x80, 0, 0, 0, 0]).unwrap();
            assert_eq!(fake_broker.join().unwrap(), None);
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_machine_views_channel_goes_to_the_operator_socket_only_when_there_is_one() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-op-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ui = UnixListener::bind(dir.join("ui.sock")).unwrap();
        let operator = UnixListener::bind(dir.join("operator.sock")).unwrap();
        let with = Settings {
            ui_socket: dir.join("ui.sock"),
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: Some(dir.join("operator.sock")),
            unlock_socket: None,
        };
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                handle(stream, &with)
            });
            // It waits at most five seconds: a channel sent elsewhere fails
            // the test instead of hanging it.
            let fake_operator = scope.spawn(|| {
                operator.set_nonblocking(true).unwrap();
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let stream = loop {
                    match operator.accept() {
                        Ok((stream, _)) => break Some(stream),
                        Err(_) if std::time::Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break None,
                    }
                }?;
                stream.set_nonblocking(false).unwrap();
                let heard = read_frame(&stream).unwrap();
                write_frame(&stream, b"{\"type\":\"welcome\"}").unwrap();
                Some(heard)
            });
            let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            browser
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            upgrade_on(&mut browser, "/operator");
            browser.write_all(&masked(b"{\"type\":\"hello\"}")).unwrap();
            assert_eq!(
                fake_operator.join().unwrap().as_deref(),
                Some(&b"{\"type\":\"hello\"}"[..]),
                "the operator socket heard the hello"
            );
            assert_eq!(websocket_text(&mut browser), b"{\"type\":\"welcome\"}");
            drop(browser);
            let _ = host.join().unwrap();
        });
        // Nothing reached the UI's socket.
        ui.set_nonblocking(true).unwrap();
        assert!(ui.accept().is_err());
        // Without an operator socket, /operator is no channel: a plain 404.
        let without = Settings {
            operator_socket: None,
            ..with
        };
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        // Connected before the host accepts, so a failed assertion never
        // leaves it waiting for a connection.
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                serve_connection(stream, &without, idle_for(QUICK), &AtomicUsize::new(1))
            });
            browser
                .write_all(upgrade_request("/operator", port).as_bytes())
                .unwrap();
            let answer = rest(&mut browser);
            assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_request_that_isnt_an_upgrade_gets_the_uis_files() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-get-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), b"ui").unwrap();
        let settings = Settings {
            ui_socket: dir.join("absent.sock"),
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: None,
            unlock_socket: None,
        };
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        // Connected before the host accepts, so a failed assertion never
        // leaves it waiting for a connection.
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                serve_connection(stream, &settings, idle_for(QUICK), &AtomicUsize::new(1))
            });
            browser
                .write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
                .unwrap();
            let answer = rest(&mut browser);
            assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
            assert!(answer.ends_with("\r\n\r\nui"));
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How long a test's kept connection waits for the next request.
    const QUICK: Duration = Duration::from_millis(50);

    /// What the browser says of a request from the app's own page.
    const OWN: &str = "Sec-Fetch-Site: same-origin\r\n";

    /// The host's own waits, but for how long a kept connection may idle.
    const fn idle_for(idle: Duration) -> Waits {
        Waits {
            idle,
            write: WRITE_TIMEOUT,
        }
    }

    /// Waits that let a browser that stops reading go quickly.
    const IMPATIENT: Waits = Waits {
        idle: KEEP_ALIVE_IDLE,
        write: Duration::from_millis(300),
    };

    /// Runs `host`, which serves a browser that has stopped reading, and
    /// says whether it ended by itself. If it didn't, `browser` hangs up and
    /// reads what's left, so the test fails rather than waits.
    fn lets_go(mut browser: &TcpStream, host: impl FnOnce() + Send) -> bool {
        std::thread::scope(|scope| {
            let host = scope.spawn(host);
            let started = std::time::Instant::now();
            while !host.is_finished() && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let ended = host.is_finished();
            let _ = browser.shutdown(std::net::Shutdown::Write);
            let mut left = vec![0_u8; 64 << 10];
            while !host.is_finished() {
                let _ = browser.read(&mut left);
            }
            ended
        })
    }

    /// A UI directory holding `files`, and settings that serve it.
    fn serving(name: &str, files: &[(&str, &str)]) -> (PathBuf, Settings) {
        let dir =
            std::env::temp_dir().join(format!("hatchling-host-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        let settings = Settings {
            ui_socket: dir.join("absent.sock"),
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: None,
            unlock_socket: None,
        };
        (dir, settings)
    }

    /// A browser's connection to `port`, which gives up on a read after a
    /// while rather than wait for good.
    fn browser_on(port: u16) -> TcpStream {
        let browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        browser
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        browser
    }

    /// `read` off `stream`; on a failure the stream is shut first, so the
    /// host's side ends rather than wait for good, then the test fails.
    fn or_hang_up<T>(stream: &TcpStream, read: std::io::Result<T>) -> T {
        if read.is_err() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        read.unwrap()
    }

    /// One response off `stream`: its head, then the body its length says.
    fn response(stream: &mut TcpStream) -> String {
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let read = stream.read_exact(&mut byte);
            or_hang_up(stream, read);
            head.extend_from_slice(&byte);
        }
        let head = String::from_utf8(head).unwrap();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![0_u8; length];
        let read = stream.read_exact(&mut body);
        or_hang_up(stream, read);
        head + &String::from_utf8(body).unwrap()
    }

    /// What's left on `stream` until the host closes it. A host that
    /// closes with bytes it never read resets the connection rather than
    /// end it: that ends it too.
    fn rest(stream: &mut TcpStream) -> String {
        let mut rest = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => rest.extend_from_slice(chunk.get(..n).unwrap_or_default()),
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => break,
                Err(error) => or_hang_up(stream, Err(error)),
            }
        }
        String::from_utf8(rest).unwrap()
    }

    #[test]
    fn a_connection_that_asked_for_files_is_kept_for_the_next_until_it_says_close() {
        let (dir, settings) = serving("kept", &[("index.html", "ui"), ("app.js", "go()")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        // Connected before the host accepts, so a failed assertion never
        // leaves it waiting for a connection.
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                serve_connection(
                    stream,
                    &settings,
                    idle_for(Duration::from_secs(10)),
                    &AtomicUsize::new(1),
                )
            });
            let ask = |browser: &mut TcpStream, target: &str, extra: &str| {
                browser
                    .write_all(
                        format!(
                            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}{extra}\r\n"
                        )
                        .as_bytes(),
                    )
                    .unwrap();
                response(browser)
            };
            for (target, status, body) in [
                ("/", "200 OK", "ui"),
                ("/app.js", "200 OK", "go()"),
                ("/hatchling-locked", "200 OK", "{\"locked\":false}"),
                ("/nope.html", "404 Not Found", ""),
            ] {
                let answer = ask(&mut browser, target, "");
                assert!(
                    answer.starts_with(&format!("HTTP/1.1 {status}\r\n")),
                    "{target}: {answer}"
                );
                assert!(
                    answer.contains("\r\nConnection: keep-alive\r\n"),
                    "{target}: {answer}"
                );
                assert!(
                    answer.ends_with(&format!("\r\n\r\n{body}")),
                    "{target}: {answer}"
                );
            }
            let last = ask(&mut browser, "/app.js", "Connection: close\r\n");
            assert!(last.contains("\r\nConnection: close\r\n"), "{last}");
            assert_eq!(rest(&mut browser), "", "closed once asked");
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_request_that_frames_a_body_is_answered_and_the_connection_closed() {
        let (dir, settings) = serving("framed", &[("index.html", "ui"), ("next.html", "smuggled")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        for framing in [
            "Content-Length: 56\r\n",
            "Transfer-Encoding: chunked\r\n",
            "Content-Length: 0\r\nContent-Length: 56\r\n",
        ] {
            // Connected before the host accepts, so a failed assertion
            // never leaves it waiting for a connection.
            let mut browser = browser_on(port);
            std::thread::scope(|scope| {
                let host = scope.spawn(|| {
                    let (stream, _) = listener.accept().unwrap();
                    serve_connection(
                        stream,
                        &settings,
                        idle_for(Duration::from_secs(10)),
                        &AtomicUsize::new(1),
                    )
                });
                browser
                    .write_all(
                        format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}{framing}\r\n")
                            .as_bytes(),
                    )
                    .unwrap();
                let answer = response(&mut browser);
                assert!(
                    answer.contains("\r\nConnection: close\r\n"),
                    "{framing:?}: {answer}"
                );
                // The body: on a kept connection, the next request (the
                // host never reads a body). The host may have closed already.
                let _ = browser.write_all(
                    format!("GET /next.html HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
                );
                let after = rest(&mut browser);
                assert!(!after.contains("smuggled"), "{framing:?}: {after}");
                assert!(host.join().unwrap().is_ok());
            });
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_idle_kept_connection_is_closed_after_a_few_seconds() {
        let (dir, settings) = serving("idle", &[("index.html", "ui")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        // Connected before the host accepts, so a failed assertion never
        // leaves it waiting for a connection.
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                handle(stream, &settings)
            });
            browser
                .write_all(
                    format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n").as_bytes(),
                )
                .unwrap();
            assert!(response(&mut browser).contains("Keep-Alive: timeout=5\r\n"));
            let idle = std::time::Instant::now();
            assert_eq!(rest(&mut browser), "");
            let waited = idle.elapsed();
            assert!(
                waited >= KEEP_ALIVE_IDLE.saturating_sub(Duration::from_millis(500))
                    && waited < KEEP_ALIVE_IDLE * 2,
                "closed after {waited:?}"
            );
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_connection_is_kept_while_more_than_half_the_host_is_taken() {
        let (dir, settings) = serving("crowded", &[("index.html", "ui")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                let open = AtomicUsize::new(MAX_CONNECTIONS / 2 + 1);
                serve_connection(stream, &settings, idle_for(Duration::from_secs(10)), &open)
            });
            browser
                .write_all(
                    format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n").as_bytes(),
                )
                .unwrap();
            let answer = response(&mut browser);
            assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
            assert!(answer.contains("\r\nConnection: close\r\n"), "{answer}");
            assert_eq!(rest(&mut browser), "");
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_head_sent_a_byte_at_a_time_still_ends_when_its_due() {
        let (dir, settings) = serving("trickle", &[("index.html", "ui")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                let idle = Duration::from_millis(300);
                serve_connection(stream, &settings, idle_for(idle), &AtomicUsize::new(1))
            });
            browser
                .write_all(
                    format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n").as_bytes(),
                )
                .unwrap();
            assert!(response(&mut browser).contains("\r\nConnection: keep-alive\r\n"));
            // Each byte well within the idle time, the head never finished.
            let started = std::time::Instant::now();
            for byte in "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Slow: "
                .bytes()
                .cycle()
                .take(60)
            {
                if host.is_finished() {
                    break;
                }
                let _ = browser.write_all(&[byte]);
                std::thread::sleep(Duration::from_millis(50));
            }
            let waited = started.elapsed();
            assert!(host.is_finished(), "still reading after {waited:?}");
            assert!(waited < Duration::from_secs(2), "ended after {waited:?}");
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A browser that asks for a file and never reads it doesn't hold its
    /// connection for good.
    #[test]
    fn a_browser_that_never_reads_its_file_is_let_go() {
        let large = "x".repeat(32 << 20);
        let (dir, settings) = serving("unread-file", &[("index.html", &large)]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut browser = browser_on(port);
        browser
            .write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n").as_bytes())
            .unwrap();
        let ended = lets_go(&browser, || {
            let (stream, _) = listener.accept().unwrap();
            let served = serve_connection(stream, &settings, IMPATIENT, &AtomicUsize::new(1));
            assert!(served.is_err(), "its answer was never read whole");
        });
        assert!(ended, "still held by a browser that isn't reading");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nor does one that reads a little at a time: the whole answer has one
    /// deadline, not each write. It reads fast enough that no one write is
    /// late, and the whole file would take it several times as long.
    #[test]
    fn a_browser_that_reads_its_file_slowly_is_let_go() {
        let waits = Waits {
            write: Duration::from_secs(2),
            ..IMPATIENT
        };
        let large = "x".repeat(32 << 20);
        let (dir, settings) = serving("slow-file", &[("index.html", &large)]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut browser = browser_on(port);
        browser
            .write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n").as_bytes())
            .unwrap();
        let reading = browser.try_clone().unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut chunk = vec![0_u8; 64 << 10];
                // Until the host has let go, or the test is over.
                while !done.load(Ordering::SeqCst)
                    && (&reading).read(&mut chunk).is_ok_and(|read| read > 0)
                {
                    std::thread::sleep(Duration::from_millis(25));
                }
            });
            let ended = lets_go(&browser, || {
                let (stream, _) = listener.accept().unwrap();
                let served = serve_connection(stream, &settings, waits, &AtomicUsize::new(1));
                assert!(served.is_err(), "its answer was never read whole");
            });
            done.store(true, Ordering::SeqCst);
            assert!(ended, "still held by a browser that reads slowly");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Serves a channel whose browser never reads, `broker` on one end and
    /// what `browser` sends on the other, and checks that it's let go.
    fn a_channel_unread(
        name: &str,
        broker: impl FnOnce(std::os::unix::net::UnixStream) + Send,
        browser: impl FnOnce(TcpStream) + Send,
    ) {
        let (dir, mut settings) = serving(name, &[("index.html", "ui")]);
        settings.ui_socket = dir.join("ui.sock");
        let ui = UnixListener::bind(&settings.ui_socket).unwrap();
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut client = browser_on(port);
        client
            .write_all(upgrade_request(http::UI_PATH, port).as_bytes())
            .unwrap();
        let sending = client.try_clone().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| broker(accepted(&ui)));
            scope.spawn(move || browser(sending));
            let ended = lets_go(&client, || {
                let (stream, _) = listener.accept().unwrap();
                let _ = serve_connection(stream, &settings, IMPATIENT, &AtomicUsize::new(1));
            });
            assert!(ended, "still held by a browser that isn't reading");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A browser that pings and never reads the answers doesn't hold its
    /// channel, though the broker keeps its side open.
    #[test]
    fn a_channel_whose_browser_never_reads_its_pongs_is_let_go() {
        a_channel_unread(
            "unread-pongs",
            |broker| {
                // Open until the host ends it.
                let _ = hatchling_core::framing::read_frame_or_eof(&broker);
            },
            |mut browser| {
                // A ping of the longest short payload, over and over, until
                // the host has let go.
                let mut ping = vec![0x89, 0x80 + 125, 0, 0, 0, 0];
                ping.extend_from_slice(&[b'p'; 125]);
                let pings = ping.repeat(4096);
                while browser.write_all(&pings).is_ok() {}
            },
        );
    }

    /// Nor does one that never reads what the broker tells it, and the
    /// broker's side is closed too.
    #[test]
    fn a_channel_whose_browser_never_reads_its_messages_is_let_go() {
        a_channel_unread(
            "unread-messages",
            |broker| {
                let message = vec![b'm'; 60_000];
                while write_frame(&broker, &message).is_ok() {}
            },
            drop,
        );
    }

    /// Nor does one whose own messages the broker isn't reading: what's
    /// being carried to the broker then is let go too.
    #[test]
    fn a_channel_neither_side_reads_is_let_go() {
        a_channel_unread(
            "unread-both",
            |broker| {
                // Past the test's own wait, so a channel still held fails it
                // rather than hangs: one limit for each write, and one for
                // them all, as a host that takes every message never makes
                // a write wait.
                let within = Duration::from_secs(15);
                broker.set_write_timeout(Some(within)).unwrap();
                let started = std::time::Instant::now();
                let message = vec![b'm'; 60_000];
                while started.elapsed() < within && write_frame(&broker, &message).is_ok() {}
            },
            |mut browser| {
                let messages = masked(&[b'b'; 100]).repeat(4096);
                while browser.write_all(&messages).is_ok() {}
            },
        );
    }

    #[test]
    fn a_kept_connection_can_still_be_upgraded_and_its_bridge_outlasts_the_idle_time() {
        let (dir, mut settings) = serving("kept-upgrade", &[("index.html", "ui")]);
        settings.ui_socket = dir.join("ui.sock");
        let broker = UnixListener::bind(&settings.ui_socket).unwrap();
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                serve_connection(stream, &settings, idle_for(QUICK), &AtomicUsize::new(1))
            });
            let fake_broker = scope.spawn(|| {
                let stream = accepted(&broker);
                let heard = read_frame(&stream).unwrap();
                write_frame(&stream, b"{\"type\":\"welcome\"}").unwrap();
                heard
            });
            browser
                .write_all(
                    format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n").as_bytes(),
                )
                .unwrap();
            assert!(response(&mut browser).contains("\r\nConnection: keep-alive\r\n"));
            upgrade(&mut browser);
            // Longer than a kept connection may idle.
            std::thread::sleep(QUICK * 4);
            browser.write_all(&masked(b"{\"type\":\"hello\"}")).unwrap();
            assert_eq!(websocket_text(&mut browser), b"{\"type\":\"welcome\"}");
            assert_eq!(fake_broker.join().unwrap(), b"{\"type\":\"hello\"}");
            drop(browser);
            let _ = host.join().unwrap();
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_connection_is_kept_past_its_share_of_requests() {
        let (dir, settings) = serving("share", &[("index.html", "ui")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        // Connected before the host accepts, so a failed assertion never
        // leaves it waiting for a connection.
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                serve_connection(
                    stream,
                    &settings,
                    idle_for(Duration::from_secs(10)),
                    &AtomicUsize::new(1),
                )
            });
            let one = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\n");
            browser
                .write_all(one.repeat(MAX_REQUESTS_PER_CONNECTION).as_bytes())
                .unwrap();
            let answers: Vec<String> = (0..MAX_REQUESTS_PER_CONNECTION)
                .map(|_| response(&mut browser))
                .collect();
            // One past its share; the host may have closed already.
            let _ = browser.write_all(one.as_bytes());
            assert!(
                answers
                    .iter()
                    .all(|answer| answer.starts_with("HTTP/1.1 200 OK\r\n"))
            );
            let kept = answers
                .iter()
                .filter(|answer| answer.contains("\r\nConnection: keep-alive\r\n"))
                .count();
            assert_eq!(kept, MAX_REQUESTS_PER_CONNECTION - 1);
            assert!(
                answers
                    .last()
                    .unwrap()
                    .contains("\r\nConnection: close\r\n")
            );
            assert_eq!(
                rest(&mut browser),
                "",
                "the one past its share isn't answered"
            );
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_connection_that_names_another_host_is_refused_and_closed() {
        let (dir, settings) = serving("rebound", &[("index.html", "ui")]);
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        // Connected before the host accepts, so a failed assertion never
        // leaves it waiting for a connection.
        let mut browser = browser_on(port);
        std::thread::scope(|scope| {
            let host = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                serve_connection(
                    stream,
                    &settings,
                    idle_for(Duration::from_secs(10)),
                    &AtomicUsize::new(1),
                )
            });
            browser
                .write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{OWN}\r\nGET / HTTP/1.1\r\nHost: rebound.example:{port}\r\n{OWN}\r\n").as_bytes())
                .unwrap();
            assert!(response(&mut browser).starts_with("HTTP/1.1 200 OK\r\n"));
            let refused = response(&mut browser);
            assert!(
                refused.starts_with("HTTP/1.1 403 Forbidden\r\n"),
                "{refused}"
            );
            assert_eq!(rest(&mut browser), "");
            assert!(host.join().unwrap().is_ok());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_request_from_another_site_is_refused_and_reaches_no_socket() {
        let dir = std::env::temp_dir().join(format!("hatchling-host-site-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), b"ui").unwrap();
        let ui = UnixListener::bind(dir.join("ui.sock")).unwrap();
        let operator = UnixListener::bind(dir.join("operator.sock")).unwrap();
        let settings = Settings {
            ui_socket: dir.join("ui.sock"),
            ui_dir: dir.clone(),
            port: 0,
            operator_socket: Some(dir.join("operator.sock")),
            unlock_socket: None,
        };
        let upgrade = |path: &str, host: &str, origin: Option<&str>| {
            let origin = origin.map_or(String::new(), |origin| format!("Origin: {origin}\r\n"));
            format!(
                "GET {path} HTTP/1.1\r\nHost: {host}\r\n{origin}Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )
        };
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let here = format!("127.0.0.1:{port}");
        let page = format!("http://127.0.0.1:{port}");
        let rebound = format!("evil.example:{port}");
        let refused = [
            // Another site's page, in the user's browser.
            upgrade("/ui", &here, Some("http://evil.example")),
            upgrade("/operator", &here, Some("http://evil.example")),
            upgrade("/ui", &here, Some("null")),
            // Not from a page at all: a browser always sends an Origin.
            upgrade("/ui", &here, None),
            // A page that rebinds its own name to 127.0.0.1.
            upgrade("/ui", &rebound, Some(&format!("http://{rebound}"))),
            format!("GET / HTTP/1.1\r\nHost: {rebound}\r\n\r\n"),
            String::from("GET / HTTP/1.1\r\n\r\n"),
            // The right page, but addressed to another port's host.
            upgrade(
                "/ui",
                &format!("127.0.0.1:{}", port.wrapping_add(1)),
                Some(&page),
            ),
        ];
        // The host on a thread of its own, joined only once every answer
        // was a refusal: a request wrongly let through holds its bridge
        // open, and the test must fail at once, not wait on it.
        let host = {
            let count = refused.len();
            std::thread::spawn(move || {
                for _ in 0..count {
                    let (stream, _) = listener.accept().unwrap();
                    handle(stream, &settings).unwrap();
                }
            })
        };
        for request in &refused {
            let mut browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            browser
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            browser.write_all(request.as_bytes()).unwrap();
            let mut answer = String::new();
            let read = browser.read_to_string(&mut answer);
            assert!(
                read.is_ok() && answer.starts_with("HTTP/1.1 403 Forbidden\r\n"),
                "{request:?} got {answer:?}, then {read:?}"
            );
            assert!(answer.ends_with("\r\n\r\n"), "a refusal has no body");
        }
        host.join().unwrap();
        // Nothing reached either socket.
        ui.set_nonblocking(true).unwrap();
        operator.set_nonblocking(true).unwrap();
        assert!(ui.accept().is_err() && operator.accept().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bridge_reports_a_broker_it_cannot_reach() {
        let listener = bind(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let _browser = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let missing = std::env::temp_dir().join(format!(
            "hatchling-host-missing-{}.sock",
            std::process::id()
        ));
        assert!(matches!(
            bridge::bridge(accepted, &missing, WRITE_TIMEOUT),
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound
        ));
    }

    /// One unmasked text frame from the host, under 126 bytes.
    fn websocket_text(stream: &mut TcpStream) -> Vec<u8> {
        let mut head = [0_u8; 2];
        stream.read_exact(&mut head).unwrap();
        assert_eq!(head.first(), Some(&0x81));
        let mut payload = vec![0_u8; usize::from(*head.get(1).unwrap())];
        stream.read_exact(&mut payload).unwrap();
        payload
    }
}
