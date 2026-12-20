//! The agent binary must survive its own startup under the installed
//! agent seccomp profile.
//!
//! The profile is fail-closed (`KILL_PROCESS`): any syscall the real
//! agent needs at startup but the profile omits kills it with SIGSYS
//! before `main`. This test forks a child, installs
//! [`SeccompProfile::agent()`], and execs the real agent binary with a
//! dead broker socket — the dynamic loader, the Rust runtime, config
//! parsing, tracing init, and the clean broker-connect failure must
//! all complete without tripping the filter. That is the exact
//! install-then-exec ordering the real cell spawn uses
//! (`hatchling-broker`'s `child_main`), minus the namespaces.
//!
//! Needs no user namespace — fork + seccomp + exec only — so it runs
//! on every Linux worker, including ones where the cell boundary
//! tests skip. The startup test expects exit 1 (the agent starts, then
//! fails cleanly to connect); the handshake test drives a full
//! HELLO/WELCOME over a real socket and expects exit 0; the `mremap`
//! test grows a mapped block under the filter and expects exit 0.
//! 128+31 = 159 means SIGSYS, i.e. the profile is missing a syscall.

use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt as _;

use std::time::Duration;

use hatchling_sys::process::{ForkResult, child_exit_code, exit_child, fork, set_no_new_privs};
use hatchling_sys::seccomp::{SeccompProfile, install};

/// Locates the agent binary: `HATCHLING_AGENT_BIN` wins, otherwise the
/// workspace `target/debug` build. Panics (never skips) when absent —
/// a skipping test is how the `access` startup kill went unnoticed on
/// machines that couldn't run the cell path.
fn agent_binary() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("HATCHLING_AGENT_BIN") {
        let path = std::path::PathBuf::from(path);
        assert!(
            path.is_file(),
            "HATCHLING_AGENT_BIN points nowhere: {}; run `cargo build -p hatchling-agent`",
            path.display()
        );
        return path;
    }
    let candidate = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug/hatchling-agent");
    assert!(
        candidate.is_file(),
        "hatchling-agent binary not found at {}: run `cargo build -p hatchling-agent` first (or set HATCHLING_AGENT_BIN)",
        candidate.display()
    );
    candidate
}

#[test]
fn agent_survives_startup_under_its_seccomp_profile() {
    let agent = agent_binary();
    let child = match fork().expect("fork for seccomp startup test") {
        ForkResult::Parent { child } => child,
        ForkResult::Child => {
            // Child: NoNewPrivs first (unprivileged seccomp install
            // requires it), then the filter, then exec. Mirrors the
            // real spawn's ordering.
            if set_no_new_privs().is_err() {
                exit_child(99);
            }
            let Ok(profile) = SeccompProfile::agent() else {
                exit_child(98);
            };
            if install(&profile).is_err() {
                exit_child(97);
            }
            // Enough config for the agent to get through startup and
            // fail cleanly on the dead broker socket. The socket path
            // is deliberately nonexistent: connect fails with ENOENT,
            // the agent reports the error and exits 1.
            //
            // Env is passed on the Command (safe `.env`), not via
            // set_var: this crate's tests deny unsafe_code, and the
            // explicit env mirrors the real spawn's exec anyway.
            let _err = std::process::Command::new(&agent)
                .env("HATCHLING_CELL_ID", "seccomp-startup-test")
                .env(
                    "HATCHLING_BROKER_SOCKET",
                    "/nonexistent/hatchling-seccomp-test-broker.sock",
                )
                .env("HATCHLING_BROKER_UID", "1000")
                .env("HATCHLING_LOG_LEVEL", "error")
                .exec();
            // `exec` only returns on failure; the parent's exit-code
            // contract reports that as 96.
            exit_child(96);
        }
    };

    let status = child
        .wait_deadline(Duration::from_secs(60))
        .expect("bounded wait for seccomp startup test");
    let code = child_exit_code(status);
    // Exit-code contract:
    //   1   agent survived the filter, failed cleanly to connect (pass)
    //   159 SIGSYS: the filter killed the agent at startup (FAIL —
    //       the profile is missing a startup syscall)
    //   99/98/97/96 harness or environment failure (fail loudly)
    assert!(
        code == 1,
        "agent under its seccomp profile exited {code}, expected 1 (clean connect failure): \
         159 = SIGSYS, the profile is missing a startup syscall; \
         99/98/97/96 = test harness failure"
    );
}

/// A block bigger than glibc's largest mmap threshold (32 MiB on 64-bit),
/// so glibc maps it on its own unless its heap's top already holds that
/// much, which nothing in this test process makes it. The test was seen
/// failing with 159 with `mremap` taken out of the agent's profile.
const MAPPED_BLOCK: usize = 40 << 20;

#[test]
fn a_buffer_grown_past_the_mmap_threshold_survives_the_agents_filter() {
    // #945: glibc's `realloc` moves a mapped block with `mremap`, and the
    // agent was killed (159) growing the buffer of a long streamed model
    // reply. Here the child grows one mapped block to twice its size under
    // the agent's own filter. The test process's allocator is the agent's
    // (the system one, glibc's), and the fork leaves it usable in the child.
    let child = match fork().expect("fork for the mremap test") {
        ForkResult::Parent { child } => child,
        ForkResult::Child => {
            if set_no_new_privs().is_err() {
                exit_child(99);
            }
            let Ok(profile) = SeccompProfile::agent() else {
                exit_child(98);
            };
            if install(&profile).is_err() {
                exit_child(97);
            }
            let mut buffer = vec![1_u8; MAPPED_BLOCK];
            buffer.reserve_exact(MAPPED_BLOCK);
            buffer.resize(2 * MAPPED_BLOCK, 2);
            let buffer = std::hint::black_box(buffer);
            let grown = buffer.len() == 2 * MAPPED_BLOCK && buffer.last() == Some(&2);
            exit_child(if grown { 0 } else { 95 });
        }
    };
    let status = child
        .wait_deadline(Duration::from_secs(60))
        .expect("bounded wait for the mremap test");
    let code = child_exit_code(status);
    // 0 grown; 159 SIGSYS, the filter refused `mremap`; 95 the buffer
    // came out wrong; 99/98/97 harness failure.
    assert!(
        code == 0,
        "growing a mapped block under the agent's filter exited {code}, expected 0: \
         159 = SIGSYS, the profile is missing mremap"
    );
}

/// The test broker's socket under `/tmp`, removed when the test ends,
/// pass or fail. The forked child never drops it: it execs or
/// exits without unwinding.
struct SocketFile(String);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn agent_completes_handshake_under_its_seccomp_profile() {
    use hatchling_core::framing::{read_frame, write_frame};
    use hatchling_core::{AgentMessage, BrokerMessage, PROTOCOL_VERSION};

    // A full HELLO/WELCOME over a plain Unix socket, with the agent
    // under the installed filter: reading HELLO exercises recvfrom,
    // writing WELCOME exercises sendto, and the agent's teardown
    // exercises fcntl. The startup test above cannot catch a missing
    // handshake syscall — the agent dies only after connect.
    let sock_path = SocketFile(format!(
        "/tmp/hatchling-test-sechandshake-{}.sock",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sock_path.0);
    let listener = UnixListener::bind(&sock_path.0).expect("bind test broker socket");
    let agent = agent_binary();
    let broker_uid = hatchling_sys::euid().to_string();

    let child = match fork().expect("fork for seccomp handshake test") {
        ForkResult::Parent { child } => child,
        ForkResult::Child => {
            // Same install-then-exec ordering as the real spawn.
            if set_no_new_privs().is_err() {
                exit_child(99);
            }
            let Ok(profile) = SeccompProfile::agent() else {
                exit_child(98);
            };
            if install(&profile).is_err() {
                exit_child(97);
            }
            // The broker socket is real this time; the peer uid is the
            // test process's own, so the agent's peer gate passes.
            let _err = std::process::Command::new(&agent)
                .env("HATCHLING_CELL_ID", "seccomp-handshake-test")
                .env("HATCHLING_BROKER_SOCKET", &sock_path.0)
                .env("HATCHLING_BROKER_UID", &broker_uid)
                .env("HATCHLING_LOG_LEVEL", "error")
                .exec();
            exit_child(96);
        }
    };

    // Parent plays the broker. Accept with a deadline so a SIGSYS'd
    // agent fails the test instead of hanging it.
    listener
        .set_nonblocking(true)
        .expect("set listener nonblocking");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) => {
                assert_eq!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock,
                    "broker accept failed: {e}"
                );
                assert!(
                    std::time::Instant::now() <= deadline,
                    "timed out waiting for the agent to connect: it likely died under the filter"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    // The agent speaks first: HELLO. The frame must be non-empty —
    // an empty read would mean the agent died before writing.
    let frame = read_frame(&stream).expect("read HELLO from the agent");
    assert!(!frame.is_empty(), "agent closed without sending HELLO");
    let hello: AgentMessage = serde_json::from_slice(&frame).expect("parse HELLO");
    let AgentMessage::Hello { v, .. } = hello;
    assert_eq!(v, PROTOCOL_VERSION, "agent must speak the current protocol");
    // Answer WELCOME; the agent exits 0 after a clean handshake.
    let welcome = serde_json::to_vec(&BrokerMessage::Welcome {
        v: PROTOCOL_VERSION,
    })
    .expect("encode WELCOME");
    write_frame(&stream, &welcome).expect("write WELCOME to the agent");
    drop(stream);

    let status = child
        .wait_deadline(Duration::from_secs(60))
        .expect("bounded wait for seccomp handshake test");
    let code = child_exit_code(status);
    // Exit-code contract:
    //   0   agent completed the handshake under the filter (pass)
    //   159 SIGSYS: the profile is missing a handshake syscall (FAIL —
    //       sendto, recvfrom, or fcntl)
    //   1   agent failed the handshake for a non-filter reason (FAIL)
    //   99/98/97/96 harness or environment failure (fail loudly)
    assert!(
        code == 0,
        "agent under its seccomp profile exited {code}, expected 0 (clean handshake): \
         159 = SIGSYS, the profile is missing a handshake syscall; \
         99/98/97/96 = test harness failure"
    );
}

/// How the process `pid` stands, from `/proc`: `S` while it waits, `T` once
/// it's stopped, `Z` when it has ended.
fn state_of(pid: i32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ")?.1.chars().next()
}

/// Waits until `pid` stands as `wanted`: false if it has ended, or hasn't got
/// there in ten seconds.
fn comes_to(pid: i32, wanted: char) -> bool {
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < until {
        match state_of(pid) {
            Some(state) if state == wanted => return true,
            Some('Z') | None => return false,
            Some(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    false
}

/// What a paused machine does to a wait: the process is stopped and goes on,
/// and the kernel resumes its call, under another number on `x86_64`. It's
/// stopped once it's seen to wait, and goes on once it's seen stopped.
#[test]
fn a_wait_stopped_and_gone_on_with_survives_the_agents_filter() {
    use rustix::process::{Pid, Signal, kill_process};

    let child = match fork().expect("fork for the stopped wait") {
        ForkResult::Parent { child } => child,
        ForkResult::Child => {
            if set_no_new_privs().is_err() {
                exit_child(99);
            }
            let Ok(profile) = SeccompProfile::agent() else {
                exit_child(98);
            };
            if install(&profile).is_err() {
                exit_child(97);
            }
            hatchling_sys::pause(Duration::from_secs(3));
            exit_child(0);
        }
    };
    let raw = child.pid().get();
    let pid = Pid::from_raw(raw).expect("the child's pid");
    let waited = comes_to(raw, 'S');
    // Signalling one already killed does nothing: its status says how it ended.
    let _ = kill_process(pid, Signal::Stop);
    let stopped = comes_to(raw, 'T');
    let _ = kill_process(pid, Signal::Cont);
    let status = child
        .wait_deadline(Duration::from_secs(60))
        .expect("bounded wait for the stopped wait");
    assert_eq!(
        child_exit_code(status),
        0,
        "159 = SIGSYS: the filter refuses the call a stopped wait goes on with"
    );
    assert!(
        waited && stopped,
        "never stopped inside its wait, so it shows nothing: waiting {waited}, stopped {stopped}"
    );
}
