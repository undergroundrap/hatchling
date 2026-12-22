//! A cell's network: its own loopback, and the one listener on
//! it that the owner serves.
//!
//! A new network namespace holds a loopback interface, down, and nothing
//! else. A harness cell brings it up while it still holds its namespace's
//! capabilities, opens a TCP listener on `127.0.0.1`, and hands the
//! listener out over a unix socket ([`send_fd`]). The cell keeps no copy:
//! the owner accepts the connections, so the only thing the cell can reach
//! is what the owner chooses to answer.

use std::io::{IoSlice, IoSliceMut};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::os::fd::{BorrowedFd, OwnedFd};

use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};

use crate::Error;

/// The loopback interface's name.
const LOOPBACK: &[u8] = b"lo";

/// `IFF_UP` (linux/if.h).
const IFF_UP: libc::c_short = 1;

const fn net_error(operation: &'static str, source: std::io::Error) -> Error {
    Error::Net { operation, source }
}

/// Brings the loopback interface of the caller's network namespace up.
///
/// Needs `CAP_NET_ADMIN` over that namespace: in a cell, before its
/// capabilities are dropped.
///
/// # Errors
///
/// Returns [`Error::Net`] if the interface cannot be read or set.
pub fn loopback_up() -> Result<(), Error> {
    // SAFETY: a plain datagram socket, used only for the interface ioctl
    // below and closed when `socket` drops. The type and its flag are
    // disjoint bits, added: `|` there would leave `^` an equivalent mutant.
    let raw = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM + libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return Err(net_error("socket", std::io::Error::last_os_error()));
    }
    // SAFETY: `raw` is a socket we just opened and own.
    let socket = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(raw) };
    // SAFETY: `ifreq` is plain old data; all zeroes is a valid value.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    for (slot, byte) in request.ifr_name.iter_mut().zip(LOOPBACK) {
        *slot = libc::c_char::from_ne_bytes([*byte]);
    }
    let fd = std::os::fd::AsRawFd::as_raw_fd(&socket);
    // Up, and nothing else asked: the kernel keeps the flags userspace
    // cannot change (`IFF_LOOPBACK`) and marks it running itself. A new
    // namespace's loopback has no other flag to keep.
    request.ifr_ifru.ifru_flags = IFF_UP;
    // SAFETY: SIOCSIFFLAGS sets the flags of the interface named in
    // `request`; `request` outlives the call.
    if unsafe { libc::ioctl(fd, libc::SIOCSIFFLAGS, std::ptr::addr_of_mut!(request)) } < 0 {
        return Err(net_error(
            "bring loopback up",
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

/// A TCP listener on `127.0.0.1:port` in the caller's network namespace,
/// close-on-exec.
///
/// # Errors
///
/// Returns [`Error::Net`] if it cannot be bound.
pub fn loopback_listener(port: u16) -> Result<OwnedFd, Error> {
    TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
        .map(OwnedFd::from)
        .map_err(|source| net_error("listen on loopback", source))
}

/// Sends `fd` over the connected unix stream socket `socket`, with one
/// byte of data so the receiver can tell it from an end of stream.
///
/// # Errors
///
/// Returns [`Error::Net`] if the send fails.
pub fn send_fd(socket: BorrowedFd<'_>, fd: BorrowedFd<'_>) -> Result<(), Error> {
    let fds = [fd];
    let mut space = [0u8; rustix::cmsg_space!(ScmRights(1))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(net_error(
            "send fd",
            std::io::Error::other("no room for the fd"),
        ));
    }
    sendmsg(
        socket,
        &[IoSlice::new(&[FD_BYTE])],
        &mut control,
        SendFlags::NOSIGNAL,
    )
    .map(|_| ())
    .map_err(|errno| net_error("send fd", errno.into()))
}

/// The byte each fd is sent with. Never a frame's first: that's the top of
/// its length, and 0.
const FD_BYTE: u8 = b'F';

/// What [`next_fd`] got.
#[derive(Debug)]
pub enum Handed {
    /// An fd.
    Fd(OwnedFd),
    /// An fd was sent and didn't arrive, as when this process may open no
    /// more. What's sent after it still does.
    Lost,
    /// The other end has gone, the socket failed, or what came isn't an
    /// fd's: nothing more is to be taken.
    Gone,
}

/// The next fd sent by [`send_fd`] on `socket`, close-on-exec: for one
/// that takes fds until the sender goes, and so mustn't mistake an fd
/// that was lost for the sender's end.
#[must_use]
pub fn next_fd(socket: BorrowedFd<'_>) -> Handed {
    match receive(socket) {
        Ok((_, Some(fd))) => Handed::Fd(fd),
        Ok((Some(FD_BYTE), None)) => Handed::Lost,
        Ok((_, None)) | Err(_) => Handed::Gone,
    }
}

/// Receives one fd sent by [`send_fd`] on `socket`, close-on-exec.
///
/// # Errors
///
/// Returns [`Error::Net`] if the receive fails or carries no fd.
pub fn recv_fd(socket: BorrowedFd<'_>) -> Result<OwnedFd, Error> {
    match receive(socket)? {
        (_, Some(fd)) => Ok(fd),
        (_, None) => Err(net_error(
            "receive fd",
            std::io::Error::other("no fd was sent"),
        )),
    }
}

/// The next byte on `socket`, none at its end, and the fd that came with
/// it, if one did.
fn receive(socket: BorrowedFd<'_>) -> Result<(Option<u8>, Option<OwnedFd>), Error> {
    let mut byte = [0u8; 1];
    let mut space = [0u8; rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let received = recvmsg(
        socket,
        &mut [IoSliceMut::new(&mut byte)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )
    .map_err(|errno| net_error("receive fd", errno.into()))?;
    let mut fds = control.drain().filter_map(|message| match message {
        RecvAncillaryMessage::ScmRights(fds) => Some(fds),
        RecvAncillaryMessage::ScmCredentials(_) | _ => None,
    });
    let fd = fds.next().and_then(|mut fds| fds.next());
    Ok(((received.bytes == 1).then_some(byte[0]), fd))
}

/// Whether `fd` is a listening socket: what [`recv_fd`]'s caller checks
/// before serving it.
///
/// # Errors
///
/// Returns [`Error::Net`] if the socket option cannot be read.
pub fn is_listening(fd: BorrowedFd<'_>) -> Result<bool, Error> {
    rustix::net::sockopt::get_socket_acceptconn(fd)
        .map_err(|errno| net_error("read SO_ACCEPTCONN", errno.into()))
}

/// Whether a connected Unix stream has neither input nor EOF ready.
/// This never consumes a byte or waits for the peer.
///
/// # Errors
///
/// Returns a socket error if the descriptor cannot be checked.
pub fn unix_stream_quiet(socket: BorrowedFd<'_>) -> std::io::Result<bool> {
    use rustix::io::Errno;
    loop {
        let mut byte = [0_u8; 1];
        match rustix::net::recv(
            socket,
            &mut byte,
            RecvFlags::PEEK.union(RecvFlags::DONTWAIT),
        ) {
            Err(Errno::AGAIN) => return Ok(true),
            // retry-unbounded: it asks without waiting, so a signal has no wait to cut short.
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
            Ok(_) => return Ok(false),
        }
    }
}

/// Takes ownership of the Unix stream socket this process inherited at
/// `fd`.
///
/// That is the one descriptor a cell's program is given on purpose
/// ([`keep_across_exec`](crate::keep_across_exec)). It must be an
/// `AF_UNIX` stream socket above stderr. It is marked close-on-exec
/// again, so nothing the program starts inherits it.
///
/// It must not be close-on-exec already (#704): one that is wasn't
/// inherited, or was adopted before and is owned already. A second
/// adoption is refused, so two owners can never close it twice.
///
/// # Errors
///
/// [`Error::Net`] if `fd` is stdio, isn't open, or isn't a Unix stream
/// socket; the descriptor is left as it was.
pub fn inherited_unix_stream(fd: i32) -> Result<std::os::unix::net::UnixStream, Error> {
    let refused = |why: &str| {
        net_error(
            "adopt the inherited connection",
            std::io::Error::new(std::io::ErrorKind::InvalidInput, why.to_owned()),
        )
    };
    if fd <= 2 {
        return Err(refused("stdio is not a connection"));
    }
    match crate::fd_flags(fd) {
        None => return Err(refused("the descriptor is not open")),
        Some(flags) if flags & libc::FD_CLOEXEC != 0 => {
            return Err(refused(crate::fds::INHERITED_ONLY));
        }
        Some(_) => {}
    }
    // SAFETY: `fd` is open (checked above), and the borrow ends before
    // anything closes it.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
    let stream = rustix::net::sockopt::get_socket_type(borrowed)
        .is_ok_and(|kind| kind == rustix::net::SocketType::STREAM);
    // SO_DOMAIN, not getsockname: the cell's filter allows getsockopt.
    let unix = rustix::net::sockopt::get_socket_domain(borrowed)
        .is_ok_and(|domain| domain == rustix::net::AddressFamily::UNIX);
    if !(stream && unix) {
        return Err(refused("the descriptor is not a Unix stream socket"));
    }
    rustix::io::fcntl_setfd(borrowed, rustix::io::FdFlags::CLOEXEC)
        .map_err(|errno| net_error("mark the connection close-on-exec", errno.into()))?;
    // SAFETY: `fd` is an open Unix stream socket this process inherited,
    // and the caller hands its ownership over: nothing else here owns it.
    let owned = unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    Ok(std::os::unix::net::UnixStream::from(owned))
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;
    use std::os::fd::AsFd as _;
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn unix_stream_quiet_distinguishes_empty_input_data_and_eof() {
        let (mut ours, mut peer) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .unwrap();
        assert!(unix_stream_quiet(ours.as_fd()).unwrap());
        peer.write_all(b"x").unwrap();
        assert!(!unix_stream_quiet(ours.as_fd()).unwrap());
        let mut byte = [0];
        ours.read_exact(&mut byte).unwrap();
        assert_eq!(byte, *b"x");
        assert!(unix_stream_quiet(ours.as_fd()).unwrap());
        drop(peer);
        readable(&ours);
        assert!(!unix_stream_quiet(ours.as_fd()).unwrap());
    }

    /// Waits until `socket` has input or its end to show.
    ///
    /// The other end's close shows only once every copy of that end is
    /// closed. The tests here run beside tests that start programs, and a
    /// child one of those forked holds a copy of every descriptor this
    /// process had open until it goes on to its own program.
    fn readable(socket: &UnixStream) {
        use rustix::event::{PollFd, PollFlags, poll};
        let mut waited = [PollFd::new(socket, PollFlags::IN)];
        // A signal meant for another test's work may end the wait early:
        // it is taken up again.
        let ready = loop {
            match poll(&mut waited, 10_000) {
                Err(rustix::io::Errno::INTR) => {}
                waited => break waited.unwrap(),
            }
        };
        assert_eq!(ready, 1, "nothing showed in ten seconds");
    }

    /// The fault the wait is for, made to happen every time: with a copy
    /// of the other end still open, its close doesn't show, and the wait
    /// ends only when the copy is closed.
    #[test]
    fn a_close_shows_only_when_the_last_copy_of_the_other_end_is_closed() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let (ours, peer) = UnixStream::pair().unwrap();
        let copy = peer.try_clone().unwrap();
        drop(peer);
        assert!(
            unix_stream_quiet(ours.as_fd()).unwrap(),
            "a copy of the other end is open"
        );
        let let_go = Arc::new(AtomicBool::new(false));
        let closer = {
            let let_go = Arc::clone(&let_go);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let_go.store(true, Ordering::SeqCst);
                drop(copy);
            })
        };
        readable(&ours);
        assert!(
            let_go.load(Ordering::SeqCst),
            "the wait ended with the copy still open"
        );
        assert!(!unix_stream_quiet(ours.as_fd()).unwrap());
        closer.join().unwrap();
    }

    #[test]
    fn only_an_inherited_unix_stream_is_adopted_and_it_closes_on_exec() {
        use std::os::fd::IntoRawFd as _;
        let (ours, theirs) = UnixStream::pair().unwrap();
        let fd = theirs.into_raw_fd();
        // SAFETY: the pair's end was just released to this raw fd, open.
        crate::keep_across_exec(unsafe { BorrowedFd::borrow_raw(fd) }).unwrap();
        let mut adopted = inherited_unix_stream(fd).unwrap();
        assert_eq!(crate::fd_flags(fd), Some(libc::FD_CLOEXEC));
        // Adopted once: a second adoption, while it's owned, is refused, and
        // so is an end never handed across exec (#704).
        assert!(
            inherited_unix_stream(fd)
                .is_err_and(|error| error.to_string().contains("adopted already"))
        );
        let (_one, fresh) = UnixStream::pair().unwrap();
        assert!(inherited_unix_stream(std::os::fd::AsRawFd::as_raw_fd(&fresh)).is_err());
        (&ours).write_all(b"hi").unwrap();
        let mut got = [0u8; 2];
        adopted.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hi");
        // Not a connection: stdio, a closed descriptor, a datagram
        // socket, a TCP listener.
        let refused = |fd: i32| {
            matches!(
                inherited_unix_stream(fd),
                Err(Error::Net {
                    operation: "adopt the inherited connection",
                    ..
                })
            )
        };
        assert!(refused(0) && refused(2));
        assert!(refused(i32::MAX - 1));
        let (datagram, _other) = std::os::unix::net::UnixDatagram::pair().unwrap();
        assert!(refused(std::os::fd::AsRawFd::as_raw_fd(&datagram)));
        let tcp = loopback_listener(0).unwrap();
        assert!(refused(std::os::fd::AsRawFd::as_raw_fd(&tcp)));
    }

    #[test]
    fn a_listener_passes_over_a_unix_socket_and_serves_from_the_other_side() {
        let listener = loopback_listener(0).unwrap();
        let port = TcpListener::from(listener.try_clone().unwrap())
            .local_addr()
            .unwrap()
            .port();
        let (ours, theirs) = UnixStream::pair().unwrap();
        // Bounded: a send that never happened fails the receive, not the
        // suite.
        theirs
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        send_fd(ours.as_fd(), listener.as_fd()).unwrap();
        drop(listener);
        let received = recv_fd(theirs.as_fd()).unwrap();
        assert!(is_listening(received.as_fd()).unwrap());
        assert!(!is_listening(theirs.as_fd()).unwrap());
        let flags = rustix::io::fcntl_getfd(&received).unwrap();
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
        let server = TcpListener::from(received);
        let mut client = TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).unwrap();
        let (mut accepted, _) = server.accept().unwrap();
        client.write_all(b"hello").unwrap();
        let mut got = [0u8; 5];
        accepted.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello");
    }

    #[test]
    fn a_socket_that_cannot_be_opened_is_reported_as_such() {
        // In a forked child allowed no open files, the interface socket
        // itself fails (EMFILE): that failure is reported, nothing goes on.
        use crate::process::{ForkResult, child_exit_code, exit_child, fork};
        let child = match fork().expect("fork") {
            ForkResult::Parent { child } => child,
            ForkResult::Child => {
                let none = rustix::process::Rlimit {
                    current: Some(0),
                    maximum: Some(0),
                };
                if rustix::process::setrlimit(rustix::process::Resource::Nofile, none).is_err() {
                    exit_child(2);
                }
                // A panic here must fail the test: unwinding out of a forked
                // child's only thread would end it with status 0.
                let reported = std::panic::catch_unwind(|| {
                    matches!(
                        loopback_up(),
                        Err(Error::Net { operation: "socket", source })
                            if source.raw_os_error() == Some(24)
                    )
                });
                exit_child(match reported {
                    Ok(true) => 0,
                    Ok(false) => 1,
                    Err(_) => 3,
                });
            }
        };
        let status = child
            .wait_deadline(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(child_exit_code(status), 0);
    }

    #[test]
    fn a_network_failure_names_its_operation_and_keeps_its_cause() {
        let error = net_error("send fd", std::io::Error::from_raw_os_error(32));
        assert!(matches!(
            &error,
            Error::Net { operation: "send fd", source } if source.raw_os_error() == Some(32)
        ));
    }

    #[test]
    fn a_byte_without_an_fd_or_an_end_of_stream_is_no_fd() {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        // A handover that never comes fails the test, not hangs it.
        theirs
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        ours.write_all(b"F").unwrap();
        assert!(matches!(
            recv_fd(theirs.as_fd()),
            Err(Error::Net {
                operation: "receive fd",
                ..
            })
        ));
        // One waiting for the next knows the two apart.
        ours.write_all(b"F").unwrap();
        send_fd(ours.as_fd(), theirs.as_fd()).unwrap();
        assert!(matches!(next_fd(theirs.as_fd()), Handed::Lost));
        assert!(matches!(next_fd(theirs.as_fd()), Handed::Fd(_)));
        // A byte that isn't an fd's: the two are out of step.
        ours.write_all(&[0]).unwrap();
        assert!(matches!(next_fd(theirs.as_fd()), Handed::Gone));
        // Shut down, not dropped: another test's fork can hold a dropped
        // end open, and the receive would wait for it.
        ours.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(recv_fd(theirs.as_fd()).is_err());
        assert!(matches!(next_fd(theirs.as_fd()), Handed::Gone));
    }

    /// What a process that may open no more files gets of an fd sent to it:
    /// one lost, and the sender still there.
    #[test]
    fn an_fd_there_is_no_room_for_is_lost() {
        use crate::process::{ForkResult, child_exit_code, exit_child, fork};
        let (ours, theirs) = UnixStream::pair().unwrap();
        // A handover that never comes fails the test, not hangs it.
        theirs
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        send_fd(ours.as_fd(), ours.as_fd()).unwrap();
        let child = match fork().expect("fork") {
            ForkResult::Parent { child } => child,
            ForkResult::Child => {
                let none = rustix::process::Rlimit {
                    current: Some(0),
                    maximum: Some(0),
                };
                if rustix::process::setrlimit(rustix::process::Resource::Nofile, none).is_err() {
                    exit_child(2);
                }
                let lost =
                    std::panic::catch_unwind(|| matches!(next_fd(theirs.as_fd()), Handed::Lost));
                exit_child(match lost {
                    Ok(true) => 0,
                    Ok(false) => 1,
                    Err(_) => 3,
                });
            }
        };
        let status = child
            .wait_deadline(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(child_exit_code(status), 0);
    }

    #[test]
    fn a_new_namespaces_loopback_comes_up_and_carries_the_relay() {
        use std::time::Duration;

        use crate::process::{ForkResult, child_exit_code, exit_child, fork};
        let child = match fork().expect("fork") {
            ForkResult::Parent { child } => child,
            ForkResult::Child => {
                if crate::unshare_user().is_err() || crate::unshare_net().is_err() {
                    exit_child(99);
                }
                // Down, a new namespace's loopback carries nothing.
                let early = loopback_listener(0)
                    .ok()
                    .and_then(|fd| TcpListener::from(fd).local_addr().ok())
                    .map(|addr| TcpStream::connect(addr).is_ok());
                if early == Some(true) {
                    exit_child(1);
                }
                if loopback_up().is_err() {
                    exit_child(2);
                }
                let Ok(listener) = loopback_listener(0).map(TcpListener::from) else {
                    exit_child(3);
                };
                let reached = listener
                    .local_addr()
                    .ok()
                    .and_then(|addr| TcpStream::connect(addr).ok())
                    .and_then(|_| listener.accept().ok());
                exit_child(if reached.is_some() { 0 } else { 4 });
            }
        };
        let code = child_exit_code(
            child
                .wait_deadline(Duration::from_secs(30))
                .expect("bounded wait"),
        );
        if code == 99 {
            let required = std::env::var("HATCHLING_REQUIRE_CELL").is_ok_and(|v| v == "1");
            assert!(
                !required,
                "HATCHLING_REQUIRE_CELL=1 but namespaces are unavailable"
            );
            return;
        }
        assert_eq!(
            code, 0,
            "1: reachable while down; 2: no up; 3: no listener; 4: unreachable"
        );
    }

    #[test]
    fn the_hosts_loopback_is_not_ours_to_change() {
        // Only a namespace's own capabilities may bring its loopback up:
        // outside one, an unprivileged caller is refused.
        match loopback_up() {
            Ok(()) => assert_eq!(rustix::process::geteuid().as_raw(), 0, "only root"),
            Err(error) => assert!(
                matches!(
                    error,
                    Error::Net {
                        operation: "bring loopback up",
                        ..
                    }
                ),
                "{error}"
            ),
        }
    }

    #[test]
    fn a_listener_needs_a_free_port_and_a_send_needs_a_peer() {
        let taken = TcpListener::from(loopback_listener(0).unwrap());
        let port = taken.local_addr().unwrap().port();
        assert!(matches!(
            loopback_listener(port),
            Err(Error::Net {
                operation: "listen on loopback",
                ..
            })
        ));
        // Shut down, not dropped: another test's fork can hold a dropped
        // peer open for a moment, and the send would land.
        let (ours, _theirs) = UnixStream::pair().unwrap();
        ours.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(matches!(
            send_fd(ours.as_fd(), taken.as_fd()),
            Err(Error::Net {
                operation: "send fd",
                ..
            })
        ));
    }
}
