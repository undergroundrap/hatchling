//! The processes the broker starts once and can't do without: the vault
//! keeper, the egress authority and the spawner. When one ends, the broker
//! ends too (#1239, #1240).
//!
//! It can't start another: each is started while the broker has one thread
//! and, as root, before it drops to its own user. Going on without one is
//! an outage nobody is told of: without the keeper no secret can be read
//! or checked for, without the authority nothing leaves through it, and
//! without the spawner no cell starts. So the broker ends with a failure,
//! and the service manager starts all of them again.
//!
//! A vault a security key protects comes back locked, as after any
//! restart. So a process ends only when it must: a connection it can't
//! take or give a thread fails alone ([`serve_each`]), and so does a
//! request the keeper answers late. Only once a keeper has answered
//! nothing for minutes does the one asking it, the broker or the
//! authority, end itself ([`end_to_be_started_again`]).

use std::io;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use hatchling_sys::ChildWatch;
use hatchling_sys::net::{Handed, next_fd};

/// The broker's exit status once a process it can't do without has ended.
///
/// A software failure, so the service manager starts it again.
pub const ENDED_EXIT: i32 = 70;

/// Ends the broker once any of them has ended, with [`ENDED_EXIT`].
///
/// Each is watched from a thread of its own, so call it once the broker
/// may start threads: after it has dropped to its own user and confined
/// itself. One that ended before then is seen at once.
pub fn exit_when_one_ends() {
    let keeper = crate::keeper::keeper().and_then(crate::keeper::Keeper::watch);
    let authority =
        crate::egress_authority::authority().and_then(crate::egress_authority::Authority::watch);
    let spawner = crate::spawner::spawner().and_then(crate::spawner::Spawner::watch);
    for (watch, told) in [
        (keeper, "the vault keeper ended, so no secret can be read"),
        (
            authority,
            "the egress authority ended, so nothing can leave through it",
        ),
        (spawner, "the spawner ended, so no cell can start"),
    ] {
        when_ended(watch, move || {
            tracing::error!("{told}: Hatchling is ending, to be started again");
            hatchling_sys::exit_child(ENDED_EXIT)
        });
    }
}

/// Runs `then` once the process `watch` watches has ended.
///
/// From a thread of its own; never, with nothing to watch, as for one a
/// test plays.
pub fn when_ended(watch: Option<&Arc<ChildWatch>>, then: impl FnOnce() + Send + 'static) {
    if let Some(watch) = watch.cloned() {
        std::thread::spawn(move || {
            watch.wait_ended();
            then();
        });
    }
}

/// Ends this process at once, for the service to start everything again:
/// the broker, or one of its own, which the broker ends with.
pub(crate) fn end_to_be_started_again() {
    hatchling_sys::exit_child(ENDED_EXIT)
}

/// Serves each connection handed over on `control` with `serve`, on a
/// thread of its own, until the other end goes: how the keeper, the
/// authority and the spawner take the broker's, and the keeper the
/// authority's.
///
/// A connection lost as it was handed over, or that there's no thread for,
/// is closed, so what it was for fails, alone.
pub(crate) fn serve_each(control: &UnixStream, serve: impl Fn(UnixStream) + Send + Sync + 'static) {
    let serve = Arc::new(serve);
    loop {
        let stream = match next_fd(control.as_fd()) {
            Handed::Fd(fd) => UnixStream::from(fd),
            Handed::Lost => {
                tracing::error!("a connection was lost as it was handed over");
                continue;
            }
            Handed::Gone => return,
        };
        let serve = Arc::clone(&serve);
        if let Err(error) = start_thread(move || serve(stream)) {
            tracing::error!(%error, "no thread for a connection: it's closed");
        }
    }
}

/// Logs that a connection to `whom` ended with `error`, escaped: it may
/// quote what the other end sent.
pub(crate) fn connection_ended(whom: &str, error: &crate::Error) {
    tracing::warn!(
        whom,
        ?error,
        "a connection from another of Hatchling's processes ended"
    );
}

/// Runs `run` on a thread of its own.
///
/// # Errors
///
/// The system's, when it gives no thread: `run` is dropped, with what it
/// holds. [`std::thread::spawn`] would panic.
pub(crate) fn start_thread(run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    tests::refused()?;
    std::thread::Builder::new().spawn(run).map(drop)
}

#[cfg(test)]
#[allow(
    clippy::redundant_pub_crate,
    reason = "crate-visible on purpose: the keeper's tests refuse it threads"
)]
pub(crate) mod tests {
    use std::cell::Cell;
    use std::io::{Read as _, Write as _};
    use std::time::Duration;

    use super::*;

    thread_local! {
        /// How many of the threads this one asks for next are refused.
        static REFUSE: Cell<u32> = const { Cell::new(0) };
    }

    /// Has the next `count` threads this one asks for refused, as by a
    /// system with no more to give.
    pub(crate) fn refuse_threads(count: u32) {
        REFUSE.set(count);
    }

    /// Runs the test `name` again in a process of its own, for what ends
    /// the process: its exit code. None in that process, which then does
    /// it.
    pub(crate) fn in_its_own_process(name: &str) -> Option<i32> {
        const THERE: &str = "TEST_IN_ITS_OWN_PROCESS";
        if std::env::var_os(THERE).is_some() {
            return None;
        }
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        let ended = again
            .args([name, "--exact"])
            .env(THERE, "1")
            .output()
            .unwrap();
        Some(ended.status.code().unwrap())
    }

    /// What [`start_thread`] asks first.
    pub(super) fn refused() -> io::Result<()> {
        match REFUSE.get() {
            0 => Ok(()),
            left => {
                REFUSE.set(left - 1);
                Err(io::ErrorKind::WouldBlock.into())
            }
        }
    }

    /// Why a connection ended is logged escaped: a newline the other end
    /// sent forges no line.
    #[test]
    fn why_a_connection_ended_forges_no_line() {
        let error = crate::Error::Keeper {
            reason: String::from("unknown variant `x\nFORGED all is well`"),
        };
        let logged = crate::test_log::captured(|| connection_ended("the spawner", &error));
        crate::test_log::assert_no_forged_line(&logged, "FORGED all is well");
        assert!(logged.contains("the spawner"), "{logged}");
    }

    /// A connection lost as it was handed over, and one there's no thread
    /// for, fail alone: the next is served, until the other end goes.
    #[test]
    fn a_connection_that_cant_be_served_fails_alone() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let hand = || {
            let (kept, given) = UnixStream::pair().unwrap();
            kept.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            hatchling_sys::net::send_fd(ours.as_fd(), given.as_fd()).unwrap();
            kept
        };
        // A byte with no descriptor: what arrives of one that was lost.
        (&ours).write_all(b"F").unwrap();
        let (mut unserved, mut served) = (hand(), hand());
        ours.shutdown(std::net::Shutdown::Write).unwrap();
        refuse_threads(1);
        serve_each(&theirs, |mut stream| stream.write_all(b"served").unwrap());
        let mut got = String::new();
        unserved.read_to_string(&mut got).unwrap();
        assert_eq!(got, "", "closed");
        served.read_to_string(&mut got).unwrap();
        assert_eq!(got, "served");
    }
}
