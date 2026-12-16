//! The bridge: one browser's WebSocket and one connection to the broker's
//! UI socket, each message carried across unchanged.
//!
//! A text frame from the browser becomes one length-prefixed frame to the
//! broker, and each frame from the broker one text frame to the browser.
//! Pings are answered here. Whichever side ends, the other is closed. The
//! broker decides everything about what it receives; the bridge reads
//! nothing in a message.

use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hatchling_core::framing::{read_frame_or_eof, write_frame};

use crate::websocket::{self, Frame};
use crate::{By, Error};

/// Carries `browser`'s messages to a new connection to `ui_socket`, and
/// its answers back, until either side ends.
///
/// Each message the browser is sent has `write` to be read in: past it the
/// browser is let go, so one that stops reading can't hold the connection.
///
/// # Errors
///
/// [`Error::Io`] when the broker can't be reached or the browser's side
/// fails, [`Error::Frame`] for a frame the host refuses, and
/// [`Error::Broker`] when a message can't be framed to the broker.
pub fn bridge(browser: TcpStream, ui_socket: &Path, write: Duration) -> Result<(), Error> {
    let broker = UnixStream::connect(ui_socket)?;
    let to_browser = Mutex::new(browser.try_clone()?);
    let from_broker = broker.try_clone()?;
    let mut from_browser = browser;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while let Ok(Some(message)) = read_frame_or_eof(&from_broker) {
                let sent = send(&to_browser, write, |out| {
                    websocket::write_text(out, &message)
                });
                if sent.is_err() {
                    break;
                }
            }
            // One already let go takes no close: this fails at once.
            let _ = send(&to_browser, write, |out| websocket::write_close(out));
            let _ = lock(&to_browser).shutdown(Shutdown::Both);
            // The broker's too, or a message being carried to it could
            // still be waited on.
            let _ = from_broker.shutdown(Shutdown::Both);
        });
        let carried = carry(&mut from_browser, &broker, &to_browser, write);
        // The broker's side ends with the browser's, which ends the
        // thread above.
        let _ = broker.shutdown(Shutdown::Both);
        carried
    })
}

/// Has `message` written to the browser, which has `write` to read it.
/// One that isn't written whole ends the connection there and then, before
/// anything else can follow half a message or wait as long again.
fn send(
    to_browser: &Mutex<TcpStream>,
    write: Duration,
    message: impl FnOnce(&mut By<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    let out = lock(to_browser);
    let sent = message(&mut By::deadline(&out, write));
    if sent.is_err() {
        let _ = out.shutdown(Shutdown::Both);
    }
    sent
}

/// The browser's frames, carried to `broker` until it closes.
fn carry(
    from_browser: &mut TcpStream,
    broker: &UnixStream,
    to_browser: &Mutex<TcpStream>,
    write: Duration,
) -> Result<(), Error> {
    loop {
        match websocket::read_frame(from_browser)? {
            Frame::Text(message) => write_frame(broker, &message)?,
            Frame::Ping(payload) => {
                send(to_browser, write, |out| {
                    websocket::write_pong(out, &payload)
                })?;
            }
            Frame::Pong => {}
            Frame::Close => return Ok(()),
        }
    }
}

/// The browser's writer. A panic while holding it leaves a stream, not a
/// broken invariant, so a poisoned lock is still taken.
fn lock(writer: &Mutex<TcpStream>) -> MutexGuard<'_, TcpStream> {
    writer.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, TcpListener};

    use super::*;

    /// A connected pair of TCP streams on loopback: (the browser's, ours).
    fn tcp_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (ours, _) = listener.accept().unwrap();
        (browser, ours)
    }

    /// A browser that didn't take a message whole is let go there and then:
    /// nothing follows half a message, or waits as long again.
    #[test]
    fn a_message_not_taken_whole_ends_the_connection() {
        let (mut browser, ours) = tcp_pair();
        browser
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let to_browser = Mutex::new(ours);
        let write = crate::WRITE_TIMEOUT;
        send(&to_browser, write, |out| websocket::write_pong(out, b"p")).unwrap();
        let mut pong = [0_u8; 3];
        browser.read_exact(&mut pong).unwrap();
        assert_eq!(pong, [0x8a, 1, b'p']);
        let failed = send(&to_browser, write, |_| Err(Error::Frame("not taken")));
        assert!(matches!(failed, Err(Error::Frame("not taken"))));
        assert_eq!(browser.read(&mut pong).unwrap(), 0, "let go");
        assert!(send(&to_browser, write, |out| websocket::write_close(out)).is_err());
    }

    #[test]
    fn carry_moves_text_answers_pings_and_stops_at_close() {
        let (mut browser, ours) = tcp_pair();
        let (broker, broker_peer) = UnixStream::pair().unwrap();
        // What never comes fails the test, rather than hangs it.
        let within = Some(Duration::from_secs(10));
        browser.set_read_timeout(within).unwrap();
        broker_peer.set_read_timeout(within).unwrap();
        // A masked "hi", a masked ping "p", a pong, then a close.
        browser
            .write_all(&[
                0x81, 0x82, 0, 0, 0, 0, b'h', b'i', 0x89, 0x81, 0, 0, 0, 0, b'p', 0x8A, 0x80, 0, 0,
                0, 0, 0x88, 0x80, 0, 0, 0, 0,
            ])
            .unwrap();
        let writer = Mutex::new(ours.try_clone().unwrap());
        assert!(lock(&writer).peer_addr().is_ok());
        let mut reader = ours;
        assert!(carry(&mut reader, &broker, &writer, crate::WRITE_TIMEOUT).is_ok());
        assert_eq!(
            hatchling_core::framing::read_frame(&broker_peer).unwrap(),
            b"hi"
        );
        let mut pong = [0_u8; 3];
        browser.read_exact(&mut pong).unwrap();
        assert_eq!(pong, [0x8A, 1, b'p']);
        // A frame the host refuses ends the carry with its reason.
        browser.write_all(&[0x82, 0x80, 0, 0, 0, 0]).unwrap();
        assert!(matches!(
            carry(&mut reader, &broker, &writer, crate::WRITE_TIMEOUT),
            Err(Error::Frame(_))
        ));
    }
}
