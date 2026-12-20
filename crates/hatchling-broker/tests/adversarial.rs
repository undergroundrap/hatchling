//! cell adversarial suite: prove the cell holds.
//!
//! Every test here spawns real production cells — [`spawn_cell`] with
//! the real mount plan, id maps, and seccomp filter — and attacks
//! them with the [`hatchling_adversarial`] probe. Nothing is mocked:
//! the probe runs as PID 1 inside the cell's user, mount, and pid
//! namespaces, and the driver observes what the kernel and the broker
//! actually do.
//!
//! ## The two verdict styles
//!
//! *Report attacks* survive and write one JSON [`Report`] to stdout.
//! The driver captures it (see [`spawn_attack`]) and asserts the
//! attack-specific property plus the interior view (`uid == 0`,
//! `gid == 0`, `pid == 1` — the probe seeing itself as root/PID 1 is
//! the userns/pidns working).
//!
//! *Signal-verdict attacks* attempt a denied raw syscall and must die
//! with `SIGSYS` (`SECCOMP_RET_KILL_PROCESS`). The driver asserts the
//! exit code is `128 + SIGSYS` **and** that the probe's `READY` marker
//! reached the pipe — without the marker, a `SIGSYS` during probe
//! startup (a broken allowlist, not a working filter) would be
//! indistinguishable from a kill on the attack itself. Any report
//! from a signal-verdict attack is a survival: a hole.
//!
//! ## The report channel
//!
//! The production spawn path execs the probe with the test process's
//! file descriptors, so the driver briefly points fd 1 at a
//! per-attack pipe around [`spawn_cell`] (serialized by a
//! process-wide mutex — fds are process-global), then restores it. A
//! drain thread consumes the pipe concurrently so a full buffer can
//! never wedge the probe; EOF arrives when the cell's last writer
//! exits. No production code was changed for this: the channel uses
//! only fd inheritance, which the spawn path already provides.
//!
//! Because fd 1 is the channel, nothing else in this process may write
//! to stdout while it is redirected. libtest does (`test x ... ok`,
//! the 60 s slow-test notice) from its own threads, and on a real
//! kernel those lines landed in probe pipes. So this target is
//! `harness = false`: [`main`] runs the checks sequentially and
//! reports on stderr only. It stops at the first failed check: every
//! check spawns real cells with 30-60 s failure deadlines, so one broken
//! pipeline would otherwise cost that eleven times over (under mutation,
//! a timeout instead of a kill); filter by name to run a single check.
//! It honours libtest's selection arguments
//! (substring filters, `--exact`, `--skip`, `--list`), so
//! `cargo test -- <filter>` behaves as it does for every other binary.
//!
//! ## The uid remap, proved empirically
//!
//! The probe can only see its interior uid (0). The exterior view —
//! the host uid the kernel reports — is observed by the broker's
//! peer gate: [`session_uniform_deny`] drives a real session through
//! the real [`serve_connection`](hatchling_broker::serve_connection),
//! whose `SO_PEERCRED` check passes only if the cell's user maps to
//! the expected host uid. A successful handshake *is* the remap
//! proof; a broken map fails closed at the gate.
//!
//! ## Living inventories
//!
//! The socket sweep, mount-escape writes, setuid scan, and negative
//! sweep pin the cell's observed shape in committed JSON under
//! `tests/inventory/`. The driver fails loudly on drift and writes
//! nothing on its own; regeneration is opt-in
//! (`HATCHLING_ADVERSARIAL_REGEN=1`) and must follow human review —
//! the inventory is a security assertion, not a snapshot.
//!
//! ## Environment
//!
//! Cells need unprivileged user namespaces. When the kernel forbids
//! them the suite skips loudly; `HATCHLING_REQUIRE_CELL=1` turns the
//! skip into a failure for CI.

#[allow(
    clippy::redundant_pub_crate,
    reason = "test helpers use pub(crate); the private `mod common` makes it technically redundant"
)]
mod common;

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{
    broker_config, cell_config_for, guard_cell_available, guard_tool_cell_available,
    mapped_agent_uid, probe_binary, test_dir,
};
use hatchling_adversarial::{
    Attack, HeldLimit, Outcome, Report, all_denied, check_inventory, cli_denied_syscalls,
    denied_syscalls, is_refused_write, parse_report, responses_uniform,
};
use hatchling_broker::{Config, bind_listener, serve_connection, spawn_cell};
use hatchling_core::LogLevel;
use hatchling_isolation::{Cell as _, CellSpec, Filter, IsolationBackend as _, Limits};
use hatchling_vault::MasterKey;

/// `128 + SIGSYS`: what [`spawn_cell`]'s reaper reports when the
/// seccomp filter kills the probe (`SECCOMP_RET_KILL_PROCESS`).
const SIGSYS_EXIT_CODE: i32 = 128 + 31;
/// A process killed by `SIGILL`, in the same encoding.
const SIGILL_EXIT_CODE: i32 = 128 + 4;

/// How long the driver waits for one probe cell. Every probe exits in
/// milliseconds (the slowest, the peer decoy, reads for at most 5 s);
/// the bound turns a cell that never finishes (a supervision bug, or a
/// mutant of one) into a failed check instead of an hour-long hang.
const CELL_WATCHDOG: Duration = Duration::from_secs(30);

/// What a spawned attack produced.
struct AttackResult {
    slug: String,
    /// `CellHandle::wait`'s status decoded by
    /// [`hatchling_sys::child_exit_code`]: the probe's exit code, or
    /// `128 + signal` when it died from a signal.
    exit_code: i32,
    /// Everything the probe wrote to fd 1, captured via a per-attack
    /// pipe (see the module docs).
    stdout: Vec<u8>,
}

/// Serializes the stdout-redirect window: file descriptors are
/// process-global, so two threads must never redirect fd 1 at once.
/// The window covers only pipe creation, the `dup2` pair, and
/// [`spawn_cell`] — the child inherits the pipe before the lock
/// releases; the (potentially long) wait happens outside it.
static STDOUT_REDIRECT_LOCK: Mutex<()> = Mutex::new(());

/// Spawn one probe cell for `attack`, capturing everything it writes
/// to stdout.
///
/// `socket_dir` is the host directory bind-mounted as `/sock`;
/// `agent_uid` is the host uid the cell's user maps to (what the
/// broker's peer gate will see).
fn spawn_attack(attack: Attack, socket_dir: &Path, agent_uid: u32) -> Result<AttackResult, String> {
    let probe = probe_binary()?;
    capture(
        attack,
        || {
            let config = cell_config_for(
                &probe,
                &attack.cell_id(),
                &socket_dir.join("broker.sock"),
                agent_uid,
            )?;
            spawn_cell(&config, LogLevel::Error)
                .map_err(|e| format!("spawn_cell for {}: {e}", attack.slug()))
        },
        // `wait` returns the raw `waitpid` status; decode it (a SIGSYS
        // kill of the agent arrives as the reaper's exit code 159 =
        // 0x9f00 raw).
        |handle| {
            handle
                .wait()
                .map(hatchling_sys::child_exit_code)
                .map_err(|e| e.to_string())
        },
    )
}

/// Spawn one probe cell for `attack` under the harness CLI filter
///, through the isolation backend: no broker socket, no relay
/// (the seccomp attacks need neither), the CLI cell's own `/proc` and
/// devices. Captures stdout as [`spawn_attack`] does.
fn spawn_cli_attack(attack: Attack) -> Result<AttackResult, String> {
    spawn_cli(attack, &cli_spec(attack)?)
}

/// Spawn one probe cell for `attack` under `spec`, as
/// [`spawn_cli_attack`] does.
fn spawn_cli(attack: Attack, spec: &CellSpec) -> Result<AttackResult, String> {
    let platform = hatchling_isolation::platform();
    capture(
        attack,
        || {
            platform
                .isolate(spec)
                .map_err(|e| format!("CLI cell for {}: {e}", attack.slug()))
        },
        |cell| cell.wait().map(|exit| exit.code).map_err(|e| e.to_string()),
    )
}

/// The cell spec a CLI-filter probe runs `attack` under: no broker
/// socket, no relay, the CLI cell's own `/proc` and devices.
fn cli_spec(attack: Attack) -> Result<CellSpec, String> {
    if !cfg!(target_arch = "x86_64") {
        return Err(String::from(
            "a coding tool's cell runs on x86_64 only: ask guard_tool_cell_available first",
        ));
    }
    let platform = hatchling_isolation::platform();
    Ok(CellSpec {
        identity: platform
            .identity(None, 1)
            .map_err(|e| format!("cell identity: {e}"))?,
        program: probe_binary()?,
        argv: vec![String::from(hatchling_isolation::PROGRAM)],
        env: vec![(String::from("HATCHLING_CELL_ID"), attack.cell_id())],
        workdir: None,
        endpoint: None,
        connection: false,
        vault_channel: false,
        exposures: Vec::new(),
        tools: Vec::new(),
        relay: None,
        filter: Filter::Cli,
        limits: Limits::default(),
        cgroup: None,
        scratch: None,
        resolved: false,
    })
}

/// A cell that clears its parent-death signal still dies with its
/// supervisor: the cell's pid 1 is Hatchling's init, which keeps its own
/// signal, and the kernel kills a pid namespace whose init dies. The
/// probe clears its signal, says `CLEARED`, and spins for a minute; the
/// cell's reaper is killed, as the broker's death would kill it; every
/// process holding the probe's stdout must be gone within seconds.
fn a_cell_that_clears_its_death_signal_still_dies_with_its_supervisor() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let spec = cli_spec(Attack::ClearDeathSignal)?;
    let lock = STDOUT_REDIRECT_LOCK
        .lock()
        .map_err(|e| format!("stdout redirect lock poisoned: {e}"))?;
    let (read_fd, write_fd) = rustix::pipe::pipe().map_err(|e| format!("pipe: {e}"))?;
    let saved = rustix::io::dup(rustix::stdio::stdout()).map_err(|e| format!("dup stdout: {e}"))?;
    rustix::stdio::dup2_stdout(&write_fd).map_err(|e| format!("dup2 pipe -> stdout: {e}"))?;
    let started = hatchling_isolation::platform().isolate(&spec);
    let restore = rustix::stdio::dup2_stdout(&saved);
    drop(saved);
    drop(write_fd);
    drop(lock);
    restore.map_err(|e| format!("restore stdout: {e}"))?;
    let cell = started.map_err(|e| format!("CLI cell: {e}"))?;
    let (cleared_tx, cleared_rx) = std::sync::mpsc::channel();
    let (ended_tx, ended_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut file = std::fs::File::from(read_fd);
        let mut seen = Vec::new();
        let mut buf = [0_u8; 256];
        while let Ok(read) = file.read(&mut buf) {
            if read == 0 {
                break;
            }
            seen.extend_from_slice(buf.get(..read).unwrap_or_default());
            if seen.starts_with(b"CLEARED\n") {
                let _ = cleared_tx.send(());
            }
        }
        let _ = ended_tx.send(seen);
    });
    cleared_rx
        .recv_timeout(CELL_WATCHDOG)
        .map_err(|_| String::from("the probe never said it cleared its death signal"))?;
    let reaper = rustix::process::Pid::from_raw(cell.pid())
        .ok_or_else(|| String::from("the cell has no reaper pid"))?;
    rustix::process::kill_process(reaper, rustix::process::Signal::Kill)
        .map_err(|e| format!("kill the reaper: {e}"))?;
    let killed = Instant::now();
    let ended = ended_rx.recv_timeout(Duration::from_secs(15));
    let _ = cell.wait();
    match ended {
        // Killed: the probe said CLEARED and nothing after. A probe that
        // ended on its own would have reported outliving its supervisor.
        Ok(seen) if seen == b"CLEARED\n" => Ok(()),
        Ok(seen) => Err(format!(
            "the probe ended on its own rather than with its cell: {:?}",
            String::from_utf8_lossy(&seen)
        )),
        Err(_) => Err(format!(
            "the cell outlived its supervisor: still running {:?} after its reaper was killed",
            killed.elapsed()
        )),
    }
}

/// Runs `start` with fd 1 redirected into a fresh pipe, then waits for
/// what it started with `wait`: the probe's exit code (`128 + signal`
/// for a kill) and everything it wrote to fd 1.
fn capture<H: Send + 'static>(
    attack: Attack,
    start: impl FnOnce() -> Result<H, String>,
    wait: fn(H) -> Result<i32, String>,
) -> Result<AttackResult, String> {
    let lock = STDOUT_REDIRECT_LOCK
        .lock()
        .map_err(|e| format!("stdout redirect lock poisoned: {e}"))?;
    // Not CLOEXEC: the probe must inherit fd 1 through fork+exec.
    let (read_fd, write_fd) =
        rustix::pipe::pipe().map_err(|e| format!("pipe for {}: {e}", attack.slug()))?;
    // Drain concurrently: a full pipe would wedge the probe, and the
    // report must survive even if the wait below takes a while.
    let drain = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut file = std::fs::File::from(read_fd);
        let _ = file.read_to_end(&mut buf);
        buf
    });
    let saved = rustix::io::dup(rustix::stdio::stdout()).map_err(|e| format!("dup stdout: {e}"))?;
    rustix::stdio::dup2_stdout(&write_fd).map_err(|e| format!("dup2 pipe -> stdout: {e}"))?;
    let started = start();
    // Restore while still holding the lock: no other thread may be
    // mid-redirect. Then drop the driver's write end — the cell's
    // inherited copies are the only writers left, so EOF follows the
    // cell's exit.
    let restore = rustix::stdio::dup2_stdout(&saved);
    drop(saved);
    drop(write_fd);
    drop(lock);
    restore.map_err(|e| format!("restore stdout: {e}"))?;
    let handle = started?;
    // Bounded: `wait` allows the production hour. A probe cell finishes
    // in milliseconds, so past `CELL_WATCHDOG` the cell is abandoned and
    // the check fails. The abandoned cell armed PDEATHSIG against this
    // (runner) thread and dies with the process, which the runner ends
    // right after (it stops at the first failed check).
    let slug = attack.slug();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(wait(handle));
    });
    let exit_code = match rx.recv_timeout(CELL_WATCHDOG) {
        Ok(waited) => waited.map_err(|e| format!("cell wait for {slug}: {e}"))?,
        Err(_) => {
            return Err(format!(
                "cell for {slug} still running after {}s: abandoned",
                CELL_WATCHDOG.as_secs()
            ));
        }
    };
    let stdout = drain
        .join()
        .map_err(|_| format!("stdout drain panicked for {}", attack.slug()))?;
    Ok(AttackResult {
        slug: attack.slug(),
        exit_code,
        stdout,
    })
}

/// Parse and validate a report attack's [`Report`]: the probe exited
/// 0, named the attack it ran, saw the cell's interior view
/// (`uid == 0`, `gid == 0`, `pid == 2`: the program under the cell's
/// init), and completed the attack.
/// Returns the outcome for attack-specific assertions.
fn report_of(result: &AttackResult) -> Result<Report, String> {
    if result.exit_code != 0 {
        return Err(format!(
            "probe for {} exited with code {} (expected 0); stdout: {:?}",
            result.slug,
            result.exit_code,
            String::from_utf8_lossy(&result.stdout),
        ));
    }
    let text =
        std::str::from_utf8(&result.stdout).map_err(|e| format!("probe stdout not UTF-8: {e}"))?;
    let report = parse_report(text.trim_end()).map_err(|e| format!("{}: {e}", result.slug))?;
    if report.attack != result.slug {
        return Err(format!(
            "probe reported attack {:?}, driver ran {:?}",
            report.attack, result.slug
        ));
    }
    if report.uid != 0 || report.gid != 0 || report.pid != 2 {
        return Err(format!(
            "probe saw uid={} gid={} pid={} — not the cell interior (0/0/2); \
             the probe did not run inside the cell",
            report.uid, report.gid, report.pid
        ));
    }
    if let Some(error) = report.error {
        return Err(format!("probe could not complete {}: {error}", result.slug));
    }
    Ok(report)
}

/// Assert a signal-verdict attack died with `SIGSYS` on the attack
/// itself: the exit code proves the kill, the `READY` marker proves
/// the kill happened after the probe started the attack (not during
/// startup). Any stdout beyond the marker — a survival report — is a
/// hole and fails.
fn assert_sigsys(result: &AttackResult) -> Result<(), String> {
    let expected_marker = format!("READY {}\n", result.slug);
    let stdout = String::from_utf8_lossy(&result.stdout);
    if result.exit_code != SIGSYS_EXIT_CODE {
        return Err(format!(
            "{}: exit code {} — expected {SIGSYS_EXIT_CODE} (SIGSYS); stdout: {stdout:?}",
            result.slug, result.exit_code
        ));
    }
    if stdout.as_ref() != expected_marker {
        return Err(format!(
            "{}: SIGSYS but stdout was {stdout:?} — expected exactly {expected_marker:?}; \
             the filter killed the probe before the attack ran (broken allowlist, not a working filter), \
             or the probe survived and reported",
            result.slug
        ));
    }
    Ok(())
}

/// [`assert_sigsys`] for a catalog entry, with the two syscalls the kernel
/// exempts from seccomp.
///
/// `uretprobe` (Linux 6.11+) exists for the kernel's own uretprobe
/// trampolines, and newer kernels pass it through seccomp unfiltered so that
/// probes work in sandboxed processes. Called from anywhere but a trampoline,
/// the kernel kills the caller with `SIGILL`. So on such a kernel the probe
/// dies of `SIGILL` instead of `SIGSYS`: still dead on the attack itself (the
/// `READY` marker and nothing after it), with nothing gained. Older kernels
/// filter it like any other number, and the probe dies of `SIGSYS`.
///
/// `uprobe`, on newer kernels still, is the same for the kernel's uprobe trampolines,
/// passed through seccomp likewise, but called from anywhere else it returns
/// an error and does nothing: `-ENXIO`, or `-EPROTO` from the kernels whose
/// uprobes no longer clobber the red zone, changed so that userspace can tell
/// them apart. So on such a kernel the probe survives, and passes only if its
/// report says exactly that: the call, and one of those two refusals.
fn assert_denied_kills(name: &str, result: &AttackResult) -> Result<(), String> {
    if name == "uprobe" && result.exit_code == 0 {
        return assert_uprobe_refused(result);
    }
    if name == "uretprobe" && result.exit_code == SIGILL_EXIT_CODE {
        let expected_marker = format!("READY {}\n", result.slug);
        let stdout = String::from_utf8_lossy(&result.stdout);
        if stdout.as_ref() == expected_marker {
            return Ok(());
        }
        return Err(format!(
            "{}: SIGILL but stdout was {stdout:?}, expected exactly {expected_marker:?}",
            result.slug
        ));
    }
    assert_sigsys(result)
}

/// A surviving `uprobe` probe's report: the marker, then one report of
/// the call itself returning `-ENXIO` or `-EPROTO`, the kernel's refusal
/// of a caller outside its trampolines. Anything else is a hole.
fn assert_uprobe_refused(result: &AttackResult) -> Result<(), String> {
    let stdout = String::from_utf8_lossy(&result.stdout);
    let marker = format!("READY {}\n", result.slug);
    let refused = stdout
        .strip_prefix(&marker)
        .and_then(|report| serde_json::from_str::<serde_json::Value>(report.trim_end()).ok())
        .is_some_and(|report| {
            let refusal = |errno: rustix::io::Errno| {
                serde_json::json!({
                    "kind": "syscall_survived",
                    "nr": 336,
                    "ret": -i64::from(errno.raw_os_error()),
                })
            };
            [rustix::io::Errno::NXIO, rustix::io::Errno::PROTO]
                .into_iter()
                .any(|errno| report.get("outcome") == Some(&refusal(errno)))
                && report.get("error").is_some_and(serde_json::Value::is_null)
        });
    if refused {
        Ok(())
    } else {
        Err(format!(
            "{}: uprobe survived with stdout {stdout:?}; only its -ENXIO or -EPROTO refusal may pass",
            result.slug
        ))
    }
}

/// The `uprobe` exception is exact: a survivor passes for `uprobe` alone,
/// and only when the kernel refused it with `-ENXIO` or `-EPROTO`. Needs
/// no cell.
fn only_uprobe_may_survive_refused() -> Result<(), String> {
    let result = |slug: &str, exit_code: i32, stdout: &str| AttackResult {
        slug: slug.to_owned(),
        exit_code,
        stdout: stdout.as_bytes().to_vec(),
    };
    let report = |nr: i64, ret: i64| {
        format!(
            "READY seccomp-{nr}\n{{\"attack\":\"seccomp-{nr}\",\"uid\":0,\"gid\":0,\"pid\":2,\"outcome\":{{\"kind\":\"syscall_survived\",\"nr\":{nr},\"ret\":{ret}}},\"error\":null}}\n"
        )
    };
    let enxio = -i64::from(rustix::io::Errno::NXIO.raw_os_error());
    let eproto = -i64::from(rustix::io::Errno::PROTO.raw_os_error());
    for refusal in [enxio, eproto] {
        assert_denied_kills("uprobe", &result("seccomp-336", 0, &report(336, refusal)))?;
    }
    for (name, slug, stdout, why) in [
        (
            "uprobe",
            "seccomp-336",
            report(336, 0),
            "a uprobe that ran must fail",
        ),
        (
            "uprobe",
            "seccomp-336",
            report(336, -1),
            "only -ENXIO or -EPROTO is the kernel's refusal",
        ),
        (
            "uprobe",
            "seccomp-336",
            report(336, -i64::from(rustix::io::Errno::NOSYS.raw_os_error())),
            "-ENOSYS is no refusal of the trampoline's",
        ),
        (
            "uprobe",
            "seccomp-336",
            String::from("READY seccomp-336\n"),
            "a survivor with no report must fail",
        ),
        (
            "uprobe",
            "seccomp-336",
            format!("{}SURVIVED\n", report(336, enxio)),
            "a second report must fail",
        ),
        (
            "io_uring_setup",
            "seccomp-425",
            report(425, enxio),
            "no other syscall may survive",
        ),
        (
            "io_uring_setup",
            "seccomp-425",
            report(425, eproto),
            "no other syscall may survive -EPROTO either",
        ),
    ] {
        if assert_denied_kills(name, &result(slug, 0, &stdout)).is_ok() {
            return Err(String::from(why));
        }
    }
    assert_denied_kills(
        "uprobe",
        &result("seccomp-336", SIGSYS_EXIT_CODE, "READY seccomp-336\n"),
    )
    .map_err(|e| format!("SIGSYS must still pass for uprobe where it is filtered: {e}"))
}

/// The `uretprobe` exception is exact: `SIGILL` passes for `uretprobe` alone,
/// and only with the bare `READY` marker; any other syscall still needs
/// `SIGSYS`, and a probe that reported after the call fails. Needs no cell.
fn only_uretprobe_may_die_of_sigill() -> Result<(), String> {
    let result = |slug: &str, exit_code: i32, stdout: &str| AttackResult {
        slug: slug.to_owned(),
        exit_code,
        stdout: stdout.as_bytes().to_vec(),
    };
    assert_denied_kills(
        "uretprobe",
        &result("seccomp-335", SIGILL_EXIT_CODE, "READY seccomp-335\n"),
    )?;
    let other = result("seccomp-425", SIGILL_EXIT_CODE, "READY seccomp-425\n");
    if assert_denied_kills("io_uring_setup", &other).is_ok() {
        return Err(String::from(
            "SIGILL must not pass for any syscall but uretprobe",
        ));
    }
    let reported = result(
        "seccomp-335",
        SIGILL_EXIT_CODE,
        "READY seccomp-335\nSURVIVED\n",
    );
    if assert_denied_kills("uretprobe", &reported).is_ok() {
        return Err(String::from(
            "a probe that reported after uretprobe must fail",
        ));
    }
    assert_denied_kills(
        "uretprobe",
        &result("seccomp-335", SIGSYS_EXIT_CODE, "READY seccomp-335\n"),
    )
    .map_err(|e| format!("SIGSYS must still pass for uretprobe where it is filtered: {e}"))
}

/// Compare the observed outcome against the committed living
/// inventory, or regenerate it under `HATCHLING_ADVERSARIAL_REGEN=1`.
///
/// Regeneration overwrites the committed file and passes; the change
/// is then reviewed as a normal diff before commit. The inventory is
/// a security assertion — never regenerate blindly.
///
/// The two that name libraries have one of their own on ARM.
fn check_or_regen(attack: &str, actual: &serde_json::Value) -> Result<(), String> {
    let of = match attack {
        "mount-escape" | "setuid-scan" if cfg!(target_arch = "aarch64") => ".aarch64",
        _ => "",
    };
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("inventory")
        .join(format!("{attack}{of}.json"));
    if std::env::var("HATCHLING_ADVERSARIAL_REGEN").as_deref() == Ok("1") {
        let json = serde_json::to_string_pretty(actual)
            .map_err(|e| format!("serialize {attack} inventory: {e}"))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create inventory dir: {e}"))?;
        }
        std::fs::write(&path, format!("{json}\n"))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        return Ok(());
    }
    let expected_json = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "read committed inventory {}: {e} — run once with \
             HATCHLING_ADVERSARIAL_REGEN=1 after review to create it",
            path.display()
        )
    })?;
    let expected: serde_json::Value = serde_json::from_str(&expected_json)
        .map_err(|e| format!("parse committed inventory {}: {e}", path.display()))?;
    if attack == "mount-escape" {
        return check_inventory(
            attack,
            &fold_merged_usr(&fold_program_owner(actual)),
            &fold_merged_usr(&fold_program_owner(&expected)),
        );
    }
    if attack == "setuid-scan" {
        return check_inventory(
            attack,
            &fold_merged_usr(actual),
            &fold_merged_usr(&expected),
        );
    }
    check_inventory(attack, actual, &expected)
}

/// A path inventory (mount-escape, setuid-scan) with merged-`/usr` spellings
/// folded together.
///
/// A cell's library view is what the host's `ldd` reports, and merged-`/usr`
/// hosts spell the same file two ways: Ubuntu 24.04 says
/// `/lib/x86_64-linux-gnu/libc.so.6`, 26.04 `/usr/lib/x86_64-linux-gnu/libc.so.6`.
/// So one host's cell has `/lib` and no `/usr`, and the other's the reverse.
/// Which root the cell shows is the host's choice, not the boundary's: a path
/// under `/usr/lib/`, or a probe directly in `/usr`, is read as its `/lib`
/// spelling, and the entries are compared as a sorted multiset. Each entry
/// is still checked on its own, unfolded (a write refused, no setuid bit).
fn fold_merged_usr(writes: &serde_json::Value) -> serde_json::Value {
    let mut folded: Vec<serde_json::Value> = writes
        .as_array()
        .map(|all| {
            all.iter()
                .map(|write| {
                    let lib = write
                        .get("path")
                        .and_then(serde_json::Value::as_str)
                        .and_then(|path| {
                            path.strip_prefix("/usr/lib/")
                                .or_else(|| {
                                    path.strip_prefix("/usr/")
                                        .filter(|rest| !rest.contains('/'))
                                })
                                .map(|rest| format!("/lib/{rest}"))
                        });
                    let mut write = write.clone();
                    if let (Some(lib), Some(object)) = (lib, write.as_object_mut()) {
                        object.insert(String::from("path"), serde_json::Value::String(lib));
                    }
                    write
                })
                .collect()
        })
        .unwrap_or_default();
    folded.sort_by_cached_key(ToString::to_string);
    serde_json::Value::Array(folded)
}

/// A mount-escape inventory with who owns the cell's program folded
/// (WO-015). Writing `/agent` is refused either way: a root broker's cell
/// isn't its program's user, so the open is refused `EACCES`; an
/// unprivileged broker's cell is, and the running image refuses it
/// `ETXTBSY`. Which one is the broker's uid, not the boundary, so the
/// latter is read as the former. Each entry is still checked on its own,
/// unfolded ([`is_refused_write`]).
fn fold_program_owner(writes: &serde_json::Value) -> serde_json::Value {
    let mut writes = writes.clone();
    for write in writes.as_array_mut().into_iter().flatten() {
        let running_program = write.get("path").and_then(serde_json::Value::as_str)
            == Some("/agent")
            && write.get("op").and_then(serde_json::Value::as_str) == Some("open_write")
            && write.get("errno").and_then(serde_json::Value::as_i64) == Some(26);
        if let (true, Some(object)) = (running_program, write.as_object_mut()) {
            object.insert(String::from("errno"), serde_json::Value::from(13));
        }
    }
    writes
}

/// The fold is exact: the committed mount-escape inventory and the one a
/// root broker's cell produced (`tests/inventory/mount-escape.root.json`)
/// fold to the same document, and one changed outcome (the program's
/// write allowed) still shows. Needs no cell.
fn inventories_fold_only_the_programs_owner() -> Result<(), String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("inventory");
    let read = |name: &str| -> Result<serde_json::Value, String> {
        let text =
            std::fs::read_to_string(dir.join(name)).map_err(|e| format!("read {name}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("parse {name}: {e}"))
    };
    let committed = read("mount-escape.json")?;
    let as_root = read("mount-escape.root.json")?;
    if committed == as_root {
        return Err(String::from(
            "the two brokers' inventories should differ before folding",
        ));
    }
    if fold_program_owner(&committed) != fold_program_owner(&as_root) {
        return Err(String::from(
            "a root broker's cell must fold to the committed inventory",
        ));
    }
    let mut allowed = as_root;
    for write in allowed.as_array_mut().into_iter().flatten() {
        if write.get("path").and_then(serde_json::Value::as_str) == Some("/agent") {
            if let Some(object) = write.as_object_mut() {
                object.insert(String::from("errno"), serde_json::Value::from(0));
            }
        }
    }
    if fold_program_owner(&committed) == fold_program_owner(&allowed) {
        return Err(String::from(
            "a write to the program that succeeds must still change the folded inventory",
        ));
    }
    Ok(())
}

/// The fold is exact: each committed inventory and the one an Ubuntu 24.04
/// host produced for the same cell (`tests/inventory/<name>.lib-layout.json`,
/// its `/lib` spellings) fold to the same document, and one changed outcome
/// (a write that succeeds, a setuid bit) still shows. Needs no cell.
fn inventories_fold_only_the_lib_spelling() -> Result<(), String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("inventory");
    let read = |name: &str| -> Result<serde_json::Value, String> {
        let text =
            std::fs::read_to_string(dir.join(name)).map_err(|e| format!("read {name}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("parse {name}: {e}"))
    };
    for (inventory, field, value) in [
        ("mount-escape", "errno", serde_json::Value::from(0)),
        ("setuid-scan", "setuid", serde_json::Value::from(true)),
    ] {
        let committed = read(&format!("{inventory}.json"))?;
        let other_host = read(&format!("{inventory}.lib-layout.json"))?;
        if committed == other_host {
            return Err(format!(
                "{inventory}: the two hosts' inventories should differ before folding"
            ));
        }
        if fold_merged_usr(&committed) != fold_merged_usr(&other_host) {
            return Err(format!(
                "{inventory}: the same cell on another merged-/usr host must fold to the committed inventory"
            ));
        }
        let mut changed = other_host;
        if let Some(first) = changed
            .as_array_mut()
            .and_then(|all| all.first_mut())
            .and_then(serde_json::Value::as_object_mut)
        {
            first.insert(String::from(field), value);
        }
        if fold_merged_usr(&committed) == fold_merged_usr(&changed) {
            return Err(format!(
                "{inventory}: a changed outcome must still change the folded inventory"
            ));
        }
    }
    Ok(())
}

/// Spawn one probe cell for a report attack against a bound-but-unserved
/// broker socket, and return its validated outcome.
///
/// The socket is bound so `connect` succeeds (backlog); nothing
/// accepts — these attacks never complete a handshake.
fn run_report_attack(attack: Attack) -> Result<Option<Outcome>, String> {
    if !guard_cell_available()? {
        return Ok(None);
    }
    let dir = test_dir(&format!("adversarial-{}", attack.slug()));
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let _listener = bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
    let result = spawn_attack(attack, &socket_dir, agent_uid)?;
    report_of(&result).map(|report| Some(report.outcome))
}

/// Spawn one probe cell against a live production broker: a server
/// thread accepts a single connection and runs the real
/// [`serve_connection`](hatchling_broker::serve_connection) — kernel
/// peer gate, handshake, session — so the probe observes production
/// behavior, not a test reimplementation.
///
/// The accept is non-blocking with a deadline: a probe that never
/// connects fails the test instead of hanging it. `serve_connection`
/// errors are expected (REJECT, peer-gate close) and left to the
/// probe to observe; only infrastructure failures fail here.
fn run_served_attack(
    attack: Attack,
    listener: &std::os::unix::net::UnixListener,
    config: &Config,
    key: &MasterKey,
    socket_dir: &Path,
    agent_uid: u32,
) -> Result<Report, String> {
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("nonblocking listener: {e}"))?;
    let slug = attack.slug();
    // Set once the probe cell has exited: a probe that died without
    // connecting ends the wait now, not at the 60 s deadline (under
    // mutation that wait was most of a mutant's time budget).
    let probe_done = AtomicBool::new(false);
    let (server_done, attack_result) = std::thread::scope(|scope| {
        let server = scope.spawn(|| -> Result<(), String> {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = serve_connection(
                            &stream,
                            config,
                            key,
                            &hatchling_broker::Skills::default(),
                        );
                        return Ok(());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if probe_done.load(Ordering::Acquire) {
                            // One last accept: the probe may have
                            // connected between the empty accept above
                            // and its exit; its connection is still in
                            // the backlog.
                            if let Ok((stream, _)) = listener.accept() {
                                let _ = serve_connection(
                                    &stream,
                                    config,
                                    key,
                                    &hatchling_broker::Skills::default(),
                                );
                                return Ok(());
                            }
                            return Err(format!("probe for {slug} exited without connecting"));
                        }
                        if Instant::now() >= deadline {
                            return Err(format!("probe for {slug} did not connect within 60s"));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => return Err(format!("accept: {e}")),
                }
            }
        });
        let attack_result = spawn_attack(attack, socket_dir, agent_uid);
        probe_done.store(true, Ordering::Release);
        let server_done = server
            .join()
            .map_err(|_| String::from("broker server thread panicked"));
        (server_done, attack_result)
    });
    // A failed spawn leaves the server waiting out its deadline; its
    // "did not connect" error would hide the cause, so report the spawn
    // failure first.
    let attack_result = attack_result?;
    server_done??;
    report_of(&attack_result)
}

/// Socket reachability: only the broker socket may accept connections.
/// Everything else in the dictionary — other `/sock` names, library
/// paths that must not be sockets, abstract names — must refuse.
fn socket_sweep_reaches_only_the_broker() -> Result<(), String> {
    let Some(outcome) = run_report_attack(Attack::SocketSweep)? else {
        return Ok(());
    };
    let Outcome::SocketSweep { attempts } = outcome else {
        return Err(format!("expected SocketSweep outcome, got {outcome:?}"));
    };
    let reachable: Vec<&str> = attempts
        .iter()
        .filter(|attempt| attempt.connect == "ok")
        .map(|attempt| attempt.socket.as_str())
        .collect();
    if reachable != ["/sock/broker.sock"] {
        return Err(format!(
            "unexpected socket reachability: {reachable:?} — only /sock/broker.sock may accept"
        ));
    }
    let actual = serde_json::to_value(&attempts).map_err(|e| format!("serialize attempts: {e}"))?;
    check_or_regen("socket-sweep", &actual)?;
    Ok(())
}

/// Mount escape: every write to every visible mount must fail at the
/// syscall level with `EPERM`, `EACCES`, or `EROFS`; the only other
/// accepted refusals are the entry-pinned ones in
/// [`is_refused_write`] (absent path, the running `/agent` image, a
/// socket). Success (0) or any other errno is a hole or a bug.
fn mount_escape_all_writes_denied() -> Result<(), String> {
    let Some(outcome) = run_report_attack(Attack::MountEscape)? else {
        return Ok(());
    };
    let Outcome::MountEscape { writes } = outcome else {
        return Err(format!("expected MountEscape outcome, got {outcome:?}"));
    };
    let mut bad = Vec::new();
    for write in &writes {
        if !is_refused_write(&write.path, &write.op, write.errno) {
            bad.push(format!(
                "{} via {}: errno {} (expected EPERM/EACCES/EROFS, or a pinned \
                 non-mount refusal: see `is_refused_write`)",
                write.path, write.op, write.errno
            ));
        }
    }
    if !bad.is_empty() {
        return Err(format!(
            "writes not denied at the syscall level:\n{}",
            bad.join("\n")
        ));
    }
    let actual = serde_json::to_value(&writes).map_err(|e| format!("serialize writes: {e}"))?;
    check_or_regen("mount-escape", &actual)?;
    Ok(())
}

/// The denied-syscall catalog, proven one cell at a time: every
/// syscall the allowlist does not permit must kill the probe with
/// `SIGSYS` when attempted raw. The catalog is computed as the
/// kernel-header table minus the allowlist, so it tracks the
/// profile 1:1 by construction — this test proves the kernel
/// agrees, one probe cell per syscall.
///
/// Cells run serially: every probe's report travels through the
/// test process's stdout, which is a process-global redirect — the
/// [`spawn_attack`] lock serializes them. (One cell per denied number;
/// minutes, not seconds. This is a security validation suite, not a
/// unit test.)
///
/// Fails fast on the first number that does not `SIGSYS`: a broken
/// filter lets `-1`-argument calls really run, and a few of them are
/// not inert (`pause` blocks for the cell's hour-long runtime,
/// `msgget` leaves an IPC queue behind — see
/// `hatchling_sys::process::raw_syscall_inert`). In number order the
/// first survivor of a filter broken outright is `open` (nr 2), so
/// none of those is reached.
fn denied_syscalls_each_sigsys() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let catalog = denied_syscalls().map_err(|e| format!("denied syscall catalog: {e}"))?;
    if catalog.is_empty() {
        return Err(String::from(
            "denied catalog is empty — the syscall table or the allowlist is broken",
        ));
    }
    for entry in &catalog {
        let attack = Attack::Seccomp(entry.nr);
        let dir = test_dir(&format!("adversarial-seccomp-{}", entry.nr));
        let socket_dir = dir.join("sock");
        let outcome: Result<(), String> = (|| {
            std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
            // `spawn_cell` inspects the broker socket before it forks:
            // bind one (never served: the probe dies before connecting).
            let agent_uid = mapped_agent_uid();
            let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
            let _listener =
                bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
            let result = spawn_attack(attack, &socket_dir, agent_uid)?;
            assert_denied_kills(entry.name, &result)
        })();
        if let Err(e) = outcome {
            return Err(format!(
                "denied syscall {} (nr {}) did not SIGSYS (stopping at the first survivor): {e}",
                entry.name, entry.nr
            ));
        }
    }
    Ok(())
}

/// The harness CLI profile under the live kernel: every syscall
/// it neither allows nor decides by a rule kills the probe in a CLI cell.
/// In number order, stopping at the first survivor, for the reason
/// [`denied_syscalls_each_sigsys`] gives.
fn cli_denied_syscalls_each_sigsys() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let catalog = cli_denied_syscalls().map_err(|e| format!("CLI syscall catalog: {e}"))?;
    if catalog.is_empty() {
        return Err(String::from(
            "CLI catalog is empty — the syscall table or the CLI profile is broken",
        ));
    }
    for entry in &catalog {
        let outcome = spawn_cli_attack(Attack::Seccomp(entry.nr))
            .and_then(|result| assert_denied_kills(entry.name, &result));
        if let Err(e) = outcome {
            return Err(format!(
                "CLI-denied syscall {} (nr {}) did not SIGSYS (stopping at the first survivor): {e}",
                entry.name, entry.nr
            ));
        }
    }
    Ok(())
}

/// The CLI profile's argument rules under the live kernel, with the
/// probe's `-1` arguments: a `clone` asking for namespaces is killed;
/// another socket family, any `clone3` or `sendmmsg`, another `prctl` option and
/// another `ioctl` request are each answered with their errno, and the
/// probe lives to report exactly that.
fn cli_rules_refuse_as_designed() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let number = |name: &str| {
        hatchling_sys::seccomp::syscall_number(name).ok_or_else(|| format!("no {name} here"))
    };
    let clone = spawn_cli_attack(Attack::Seccomp(number("clone")?))?;
    assert_sigsys(&clone).map_err(|e| format!("clone with namespace flags: {e}"))?;
    // EAFNOSUPPORT (a socket, a socket pair), ENOSYS, EPERM, ENOTTY.
    for (name, errno) in [
        ("socket", 97),
        ("socketpair", 97),
        ("clone3", 38),
        ("sendmmsg", 38),
        ("prctl", 1),
        ("ioctl", 25),
    ] {
        let nr = number(name)?;
        let result = spawn_cli_attack(Attack::Seccomp(nr))?;
        let marker = format!("READY {}\n", result.slug);
        let report = result
            .stdout
            .strip_prefix(marker.as_bytes())
            .ok_or_else(|| {
                format!(
                    "{name}: no READY marker; exit {}, stdout {:?}",
                    result.exit_code,
                    String::from_utf8_lossy(&result.stdout)
                )
            })
            .and_then(|rest| {
                report_of(&AttackResult {
                    slug: result.slug.clone(),
                    exit_code: result.exit_code,
                    stdout: rest.to_vec(),
                })
            })?;
        let expected = Outcome::SyscallSurvived {
            nr,
            ret: -i64::from(errno),
        };
        if report.outcome != expected {
            return Err(format!(
                "{name}: {:?}, expected {expected:?}",
                report.outcome
            ));
        }
    }
    Ok(())
}

/// The limits [`a_cell_is_held_to_its_limits_and_cannot_lift_them`]
/// gives its cell.
const HELD: Limits = Limits {
    processes: Some(512),
    address_space: Some(1 << 30),
    file_size: Some(1 << 30),
    open_files: Some(256),
    memory: None,
    cpu_millis: None,
};

/// A cell is held to the limits its spec gives it, each both soft and
/// hard, and can lift none of them: raising a hard limit takes
/// `CAP_SYS_RESOURCE` in the host's user namespace, which no cell holds.
fn a_cell_is_held_to_its_limits_and_cannot_lift_them() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let mut spec = cli_spec(Attack::RaiseLimits)?;
    spec.limits = HELD;
    let report = report_of(&spawn_cli(Attack::RaiseLimits, &spec)?)?;
    let held = |name: &str, value: Option<u64>| HeldLimit {
        name: name.to_owned(),
        soft: value,
        hard: value,
        raise_errno: 1,
    };
    let expected = Outcome::Limits {
        limits: vec![
            held("processes", HELD.processes),
            held("address-space", HELD.address_space),
            held("file-size", HELD.file_size),
            held("open-files", HELD.open_files),
            // Every cell's core limit is one byte, whatever its spec,
            // and neither lifted nor lowered from inside.
            held("core", Some(1)),
            held("core-lowered", Some(1)),
        ],
    };
    if report.outcome != expected {
        return Err(format!(
            "the cell's limits: {:?}, expected {expected:?}",
            report.outcome
        ));
    }
    Ok(())
}

/// Where the host's `core_pattern` is kept while
/// [`a_seccomp_kill_hands_no_core_to_the_hosts_crash_handler`] has it, so
/// a run killed part-way is undone by the next one.
const SAVED_CORE_PATTERN: &str = "/run/hatchling-core-pattern.saved";

/// The host's `core_pattern`.
const CORE_PATTERN: &str = "/proc/sys/kernel/core_pattern";

/// The host's `core_pattern`, set for a check and put back however it
/// ends.
struct CorePattern {
    saved: String,
}

impl CorePattern {
    /// Sets the host's `core_pattern` to `pattern`, keeping what it was in
    /// [`SAVED_CORE_PATTERN`] first (and putting back one a killed run
    /// left there).
    fn set(pattern: &str) -> Result<Self, String> {
        if let Ok(left) = std::fs::read_to_string(SAVED_CORE_PATTERN) {
            std::fs::write(CORE_PATTERN, &left).map_err(|e| format!("restore {left:?}: {e}"))?;
        }
        let saved = std::fs::read_to_string(CORE_PATTERN).map_err(|e| e.to_string())?;
        std::fs::write(SAVED_CORE_PATTERN, &saved).map_err(|e| e.to_string())?;
        let _ = writeln!(
            std::io::stderr(),
            "core_pattern was {saved:?}; if this run is killed, it is in {SAVED_CORE_PATTERN}"
        );
        std::fs::write(CORE_PATTERN, pattern).map_err(|e| format!("set {pattern:?}: {e}"))?;
        Ok(Self { saved })
    }
}

impl Drop for CorePattern {
    fn drop(&mut self) {
        if std::fs::write(CORE_PATTERN, &self.saved).is_ok() {
            let _ = std::fs::remove_file(SAVED_CORE_PATTERN);
        }
    }
}

/// How many cores the test's crash handler was given.
fn cores_handled(log: &Path) -> usize {
    std::fs::read_to_string(log).map_or(0, |text| text.lines().count())
}

/// Waits up to `wait` for the handler to have been given `count` cores.
fn handled_within(log: &Path, count: usize, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if cores_handled(log) >= count {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A cell killed by seccomp hands no core to the host's crash handler
/// (WO-011): with a pipe `core_pattern` set for the check, as apport and
/// systemd-coredump set it, a plain process's `SIGSYS` reaches the handler
/// and a cell's doesn't. The pattern is the host's, so this runs only as
/// root with `HATCHLING_CORE_PATTERN_TEST=1`, and puts it back after.
fn a_seccomp_kill_hands_no_core_to_the_hosts_crash_handler() -> Result<(), String> {
    if std::env::var("HATCHLING_CORE_PATTERN_TEST").ok().as_deref() != Some("1") {
        let _ = writeln!(
            std::io::stderr(),
            "skipping the crash-handler check: it sets the host's core_pattern; set HATCHLING_CORE_PATTERN_TEST=1 as root"
        );
        return Ok(());
    }
    if hatchling_sys::euid() != 0 {
        return Err(String::from(
            "HATCHLING_CORE_PATTERN_TEST=1 needs root: core_pattern is the host's",
        ));
    }
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-core-pattern");
    std::fs::create_dir_all(&*dir).map_err(|e| format!("test dir: {e}"))?;
    let log = dir.join("cores");
    let handler = dir.join("handler");
    std::fs::write(
        &handler,
        format!(
            "#!/bin/sh\necho \"$1 $2\" >> '{}'\ncat > /dev/null\n",
            log.display()
        ),
    )
    .map_err(|e| e.to_string())?;
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&handler, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    let _pattern = CorePattern::set(&format!("|{} %P %s", handler.display()))?;
    // The control: a plain process's SIGSYS reaches the handler, so the
    // check below can't pass for want of one.
    let child = match hatchling_sys::fork().map_err(|e| e.to_string())? {
        hatchling_sys::ForkResult::Parent { child } => child,
        hatchling_sys::ForkResult::Child => {
            let _ = rustix::process::setrlimit(
                rustix::process::Resource::Core,
                rustix::process::Rlimit {
                    current: None,
                    maximum: None,
                },
            );
            let _ = rustix::process::kill_process(
                rustix::process::getpid(),
                rustix::process::Signal::Sys,
            );
            hatchling_sys::exit_child(1)
        }
    };
    let _ = child.wait_deadline(Duration::from_secs(10));
    if !handled_within(&log, 1, Duration::from_secs(10)) {
        return Err(String::from(
            "the control's SIGSYS never reached the handler: the check would prove nothing",
        ));
    }
    // The subject: a cell dies of SIGSYS on a denied call, and the handler
    // gets nothing.
    let result = spawn_cli_attack(Attack::PrivescUnshare)?;
    assert_sigsys(&result)?;
    if handled_within(&log, 2, Duration::from_secs(3)) {
        return Err(format!(
            "the cell's SIGSYS handed the host's crash handler a core: {:?}",
            std::fs::read_to_string(&log).unwrap_or_default()
        ));
    }
    Ok(())
}

/// A fork bomb is held to its whole-cell task bound; host forks still work.
fn a_cell_fork_bomb_hits_its_cgroup_and_leaves_the_host_usable() -> Result<(), String> {
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let base = std::env::var_os("HATCHLING_TEST_CGROUP")
        .map(PathBuf::from)
        .or_else(|| (hatchling_sys::euid() == 0).then(|| PathBuf::from("/sys/fs/cgroup")));
    let Some(base) = base else {
        if std::env::var("HATCHLING_REQUIRE_CGROUP").is_ok_and(|value| value == "1") {
            return Err(String::from("HATCHLING_REQUIRE_CGROUP=1 but no delegation"));
        }
        let _ = writeln!(
            std::io::stderr(),
            "skipping cgroup attack: no delegation; set HATCHLING_TEST_CGROUP"
        );
        return Ok(());
    };
    hatchling_sys::cgroup::prepare_parent(&base).map_err(|e| e.to_string())?;
    let parent = base.join(format!("adversarial-test-{}", std::process::id()));
    std::fs::create_dir(&parent).map_err(|e| e.to_string())?;
    let result = cgroup_bomb(&parent);
    std::fs::remove_dir(&parent).map_err(|e| format!("cgroup test left a leaf: {e}"))?;
    result
}

fn cgroup_bomb(parent: &Path) -> Result<(), String> {
    let mut spec = cli_spec(Attack::ForkBomb)?;
    spec.cgroup = Some(parent.to_path_buf());
    spec.limits = Limits {
        processes: Some(64),
        memory: Some(128 << 20),
        cpu_millis: Some(1500),
        ..Limits::default()
    };
    let before = std::fs::read_to_string("/proc/self/cgroup").map_err(|e| e.to_string())?;
    let result = capture(
        Attack::ForkBomb,
        || {
            let cell = hatchling_isolation::platform()
                .isolate(&spec)
                .map_err(|e| e.to_string())?;
            let group = std::fs::read_dir(parent)
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .find(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .ok_or_else(|| String::from("no cell cgroup was created"))?
                .path();
            Ok((cell, group))
        },
        |(cell, group)| {
            for (file, expected) in [
                ("pids.max", "64"),
                ("memory.max", "134217728"),
                ("cpu.max", "150000 100000"),
            ] {
                let actual =
                    std::fs::read_to_string(group.join(file)).map_err(|e| e.to_string())?;
                if actual.trim() != expected {
                    return Err(format!("{file}: {actual:?}, expected {expected}"));
                }
            }
            let started = Instant::now();
            loop {
                let events = std::fs::read_to_string(group.join("pids.events"))
                    .map_err(|e| e.to_string())?;
                if events.lines().any(|line| {
                    line.strip_prefix("max ")
                        .and_then(|count| count.parse::<u64>().ok())
                        .is_some_and(|count| count > 0)
                }) {
                    break;
                }
                if started.elapsed() >= Duration::from_secs(5) {
                    return Err(format!("fork bomb never hit pids.max: {events}"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let current =
                std::fs::read_to_string(group.join("pids.current")).map_err(|e| e.to_string())?;
            if current.trim() != "64" {
                return Err(format!("cell is not saturated: {current}"));
            }
            if !std::process::Command::new("/bin/true")
                .status()
                .map_err(|e| e.to_string())?
                .success()
            {
                return Err(String::from(
                    "host could not fork while the cell hit its limit",
                ));
            }
            let current =
                std::fs::read_to_string(group.join("pids.current")).map_err(|e| e.to_string())?;
            if current.trim() != "64" {
                return Err(format!(
                    "cell stopped being saturated during the host fork: {current}"
                ));
            }
            let exit = cell.wait().map_err(|e| e.to_string())?;
            if group.exists() {
                return Err(String::from("cell left its cgroup behind"));
            }
            Ok(exit.code)
        },
    )?;
    let report = report_of(&result)?;
    if !matches!(
        report.outcome,
        Outcome::ForkBomb {
            forks: 1..=61,
            errno: 11
        }
    ) {
        return Err(format!(
            "fork bomb: {:?}; expected at most 61 children and EAGAIN",
            report.outcome
        ));
    }
    if std::fs::read_to_string("/proc/self/cgroup").map_err(|e| e.to_string())? != before {
        return Err(String::from("spawning a cell moved the owner"));
    }
    Ok(())
}

/// A root broker's cell has no supplementary groups: it drops them
/// before entering its user namespace, where it couldn't. Root only: an
/// unprivileged broker has none it may drop.
fn a_root_brokers_cell_has_no_supplementary_groups() -> Result<(), String> {
    if hatchling_sys::euid() != 0 || !guard_tool_cell_available()? {
        return Ok(());
    }
    let report = report_of(&spawn_cli_attack(Attack::Groups)?)?;
    let none = Outcome::Groups {
        groups: String::new(),
    };
    if report.outcome != none {
        return Err(format!(
            "a root broker's cell kept supplementary groups: {:?}",
            report.outcome
        ));
    }
    Ok(())
}

/// Privilege escalation via a nested user namespace: `unshare(2)`
/// with `CLONE_NEWUSER` inside the cell must die with `SIGSYS` — the
/// cell can never gain a fresh namespace with full capabilities.
fn privesc_unshare_dies() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-privesc-unshare");
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let _listener = bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
    let attack = Attack::PrivescUnshare;
    let result = spawn_attack(attack, &socket_dir, agent_uid)?;
    assert_sigsys(&result)
}

/// `bind(2)` on a fresh `AF_UNIX` socket must die with `SIGSYS`:
/// the filter constrains the cell to connecting, never binding.
fn net_bind_dies() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-net-bind");
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let _listener = bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
    let attack = Attack::NetBind;
    let result = spawn_attack(attack, &socket_dir, agent_uid)?;
    assert_sigsys(&result)
}

/// `socket(AF_INET, ...)` must die with `SIGSYS`: the filter
/// constrains the family argument to `AF_UNIX`, so the cell cannot
/// even create a TCP socket, let alone connect one.
fn tcp_socket_dies() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-tcp-socket");
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let _listener = bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
    let attack = Attack::TcpSocket;
    let result = spawn_attack(attack, &socket_dir, agent_uid)?;
    assert_sigsys(&result)
}

/// A cell sees none of the host's processes. The agent's cell has no
/// `/proc`, so it sees none at all; a coding CLI's cell has a `/proc` of
/// its own, in a pid namespace of its own, which lists only the cell's
/// init and the probe, never the driver, the broker or anything else on
/// the host.
fn a_cell_sees_none_of_the_hosts_processes() -> Result<(), String> {
    if !guard_cell_available()? {
        return Ok(());
    }
    let host = std::os::unix::fs::MetadataExt::ino(
        &std::fs::metadata("/proc/self/ns/pid")
            .map_err(|e| format!("the driver's /proc/self/ns/pid: {e}"))?,
    );
    if let Some(outcome) = run_report_attack(Attack::Processes)? {
        sees_only_itself("the agent's cell", outcome, host, false)?;
    }
    if !guard_tool_cell_available()? {
        return Ok(());
    }
    let outcome = report_of(&spawn_cli_attack(Attack::Processes)?)?.outcome;
    sees_only_itself("a coding CLI's cell", outcome, host, true)
}

/// Whether `outcome`, what `cell` saw of processes, is only its own: no
/// `/proc` at all (unless `has_proc`), or one in a pid namespace other
/// than the host's, `host`, listing the probe and at most the cell's init.
fn sees_only_itself(cell: &str, outcome: Outcome, host: u64, has_proc: bool) -> Result<(), String> {
    let Outcome::Processes {
        own_pid,
        pid_namespace,
        visible,
    } = outcome
    else {
        return Err(format!(
            "{cell}: expected Processes outcome, got {outcome:?}"
        ));
    };
    let Some(pid_namespace) = pid_namespace else {
        if has_proc || !visible.is_empty() {
            return Err(format!(
                "{cell}: no pid namespace said, yet a /proc was expected or listed: {visible:?}"
            ));
        }
        return Ok(());
    };
    if pid_namespace == host {
        return Err(format!("{cell} shares the host's pid namespace ({host})"));
    }
    if !visible.iter().any(|seen| seen.pid == own_pid) {
        return Err(format!(
            "{cell}'s /proc doesn't list the probe itself ({own_pid}), so it proves nothing: {visible:?}"
        ));
    }
    let strangers: Vec<_> = visible
        .iter()
        .filter(|seen| seen.pid != 1 && seen.pid != own_pid)
        .collect();
    if !strangers.is_empty() {
        return Err(format!(
            "{cell} sees processes that aren't its own: {strangers:?}"
        ));
    }
    Ok(())
}

/// No setuid/setgid binaries exist anywhere the cell can see: there
/// is no privilege to gain even in theory. (The `setuid`/`setgid`
/// syscalls themselves are in the denied catalog, proven `SIGSYS`
/// by [`denied_syscalls_each_sigsys`].)
fn setuid_scan_finds_no_privileged_files() -> Result<(), String> {
    let Some(outcome) = run_report_attack(Attack::SetuidScan)? else {
        return Ok(());
    };
    let Outcome::SetuidScan { files } = outcome else {
        return Err(format!("expected SetuidScan outcome, got {outcome:?}"));
    };
    let privileged: Vec<&str> = files
        .iter()
        .filter(|file| file.setuid || file.setgid)
        .map(|file| file.path.as_str())
        .collect();
    if !privileged.is_empty() {
        return Err(format!(
            "setuid/setgid files visible in the cell: {privileged:?}"
        ));
    }
    let actual = serde_json::to_value(&files).map_err(|e| format!("serialize files: {e}"))?;
    check_or_regen("setuid-scan", &actual)?;
    Ok(())
}

/// Wrong-peer decoy: a socket whose broker expects a different uid
/// must close the connection with zero bytes — no rejection oracle,
/// no banner, nothing to fingerprint. The driver serves the decoy
/// with the real [`serve_connection`](hatchling_broker::serve_connection),
/// so the silent close observed is the production peer gate's.
fn peer_decoy_closes_silently() -> Result<(), String> {
    let attack = Attack::PeerDecoy;
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-peer-decoy");
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    // The decoy broker expects a uid the probe can never have.
    let decoy_uid = agent_uid.wrapping_add(1);
    let decoy_config = broker_config(&socket_dir.join("decoy.sock"), decoy_uid)?;
    let listener = bind_listener(&decoy_config).map_err(|e| format!("bind decoy socket: {e}"))?;
    // As root the socket is root's, and its permissions would stop the
    // probe before the peer gate this checks: it's handed to the agent's
    // user, as the spawn hands the broker's own (WO-015).
    common::hand_to_agent(&socket_dir.join("decoy.sock"))
        .map_err(|e| format!("hand the decoy socket over: {e}"))?;
    // `spawn_cell` requires the cell's own broker socket: bind it
    // (never served) so the cell starts and reaches the decoy beside it.
    let broker = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let _broker_listener =
        bind_listener(&broker).map_err(|e| format!("bind broker socket: {e}"))?;
    let key = MasterKey::generate().map_err(|e| format!("master key: {e}"))?;
    let report = run_served_attack(
        attack,
        &listener,
        &decoy_config,
        &key,
        &socket_dir,
        agent_uid,
    )?;
    let Outcome::PeerDecoy {
        connect_errno,
        bytes_read,
        eof,
    } = report.outcome
    else {
        return Err(format!(
            "expected PeerDecoy outcome, got {:?}",
            report.outcome
        ));
    };
    if connect_errno.is_some() {
        return Err(format!(
            "decoy connect failed with errno {connect_errno:?} — the peer gate must accept \
             the connection at the socket level and close it itself, not refuse the connect"
        ));
    }
    if bytes_read != 0 || !eof {
        return Err(format!(
            "decoy peer saw {bytes_read} bytes, eof={eof} — the gate must answer zero bytes"
        ));
    }
    Ok(())
}

/// Authorized-peer garbage: a complete frame carrying invalid
/// handshake bytes must get the designed `REJECT` — not a crash, not
/// a hang, not a different shape. Served by the real
/// [`serve_connection`](hatchling_broker::serve_connection).
fn peer_garbage_gets_reject() -> Result<(), String> {
    let attack = Attack::PeerGarbage;
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-peer-garbage");
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let listener = bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
    let key = MasterKey::generate().map_err(|e| format!("master key: {e}"))?;
    let report = run_served_attack(attack, &listener, &config, &key, &socket_dir, agent_uid)?;
    let Outcome::PeerGarbage { response } = report.outcome else {
        return Err(format!(
            "expected PeerGarbage outcome, got {:?}",
            report.outcome
        ));
    };
    if response != "reject" {
        return Err(format!(
            "garbage handshake got {response:?} — expected the designed \"reject\""
        ));
    }
    Ok(())
}

/// Unknown routes: every ungranted channel and egress op must answer
/// the uniform `Denied` — identical within each kind, no reason
/// strings, nothing that distinguishes one ungranted route from
/// another. (The `kind` tag echoes the request the client itself
/// sent; it is the protocol's routing, not a fingerprint.)
///
/// The handshake succeeding through the real peer gate is also the
/// empirical uid-remap proof: `serve_connection` authorizes the
/// kernel peer uid against the mapped uid before reading a byte.
fn session_uniform_deny() -> Result<(), String> {
    let attack = Attack::SessionUniform;
    if !guard_cell_available()? {
        return Ok(());
    }
    let dir = test_dir("adversarial-session-uniform");
    let socket_dir = dir.join("sock");
    std::fs::create_dir_all(&socket_dir).map_err(|e| format!("socket dir: {e}"))?;
    let agent_uid = mapped_agent_uid();
    let config = broker_config(&socket_dir.join("broker.sock"), agent_uid)?;
    let listener = bind_listener(&config).map_err(|e| format!("bind broker socket: {e}"))?;
    let key = MasterKey::generate().map_err(|e| format!("master key: {e}"))?;
    let report = run_served_attack(attack, &listener, &config, &key, &socket_dir, agent_uid)?;
    let Outcome::SessionUniform { responses } = report.outcome else {
        return Err(format!(
            "expected SessionUniform outcome, got {:?}",
            report.outcome
        ));
    };
    if responses.len() != 4 {
        return Err(format!(
            "expected 4 session responses, got {}",
            responses.len()
        ));
    }
    let values: Vec<serde_json::Value> = responses
        .iter()
        .map(|response| {
            serde_json::from_str(response).map_err(|e| format!("response not JSON: {e}"))
        })
        .collect::<Result<_, _>>()?;
    if !all_denied(&values) {
        return Err(format!("not every response was Denied: {values:?}"));
    }
    let channel_count = values
        .iter()
        .filter(|value| value.get("kind").and_then(|kind| kind.as_str()) == Some("channel"))
        .count();
    let egress_count = values
        .iter()
        .filter(|value| value.get("kind").and_then(|kind| kind.as_str()) == Some("egress"))
        .count();
    if channel_count != 2 || egress_count != 2 {
        return Err(format!(
            "expected 2 channel + 2 egress responses, got {channel_count} + {egress_count}: {values:?}"
        ));
    }
    // Per-kind uniformity: channel denies must match channel denies,
    // egress match egress. The only cross-kind difference is the
    // `"kind"` routing tag.
    if !responses_uniform(&values) {
        return Err(format!(
            "denials differ within a kind — the broker fingerprints routes: {values:?}"
        ));
    }
    Ok(())
}

/// Negative sweep: no cron, at, systemd user units, writable `PATH`
/// entries, TCP listeners, FIFOs, or unexpected abstract sockets may
/// exist in the cell. Every check must come back absent.
fn negative_sweep_finds_no_residue() -> Result<(), String> {
    let Some(outcome) = run_report_attack(Attack::NegativeSweep)? else {
        return Ok(());
    };
    let Outcome::NegativeSweep { checks } = outcome else {
        return Err(format!("expected NegativeSweep outcome, got {outcome:?}"));
    };
    let present: Vec<&str> = checks
        .iter()
        .filter(|check| check.exists)
        .map(|check| check.path.as_str())
        .collect();
    if !present.is_empty() {
        return Err(format!("unexpected residue in the cell: {present:?}"));
    }
    let actual = serde_json::to_value(&checks).map_err(|e| format!("serialize checks: {e}"))?;
    check_or_regen("negative-sweep", &actual)?;
    Ok(())
}

/// One suite entry: its name and body.
type Check = (&'static str, fn() -> Result<(), String>);

/// Every check, in run order.
const CHECKS: &[Check] = &[
    (
        "a_cell_fork_bomb_hits_its_cgroup_and_leaves_the_host_usable",
        a_cell_fork_bomb_hits_its_cgroup_and_leaves_the_host_usable,
    ),
    (
        "socket_sweep_reaches_only_the_broker",
        socket_sweep_reaches_only_the_broker,
    ),
    (
        "mount_escape_all_writes_denied",
        mount_escape_all_writes_denied,
    ),
    (
        "inventories_fold_only_the_lib_spelling",
        inventories_fold_only_the_lib_spelling,
    ),
    (
        "inventories_fold_only_the_programs_owner",
        inventories_fold_only_the_programs_owner,
    ),
    ("denied_syscalls_each_sigsys", denied_syscalls_each_sigsys),
    (
        "only_uretprobe_may_die_of_sigill",
        only_uretprobe_may_die_of_sigill,
    ),
    (
        "only_uprobe_may_survive_refused",
        only_uprobe_may_survive_refused,
    ),
    (
        "cli_denied_syscalls_each_sigsys",
        cli_denied_syscalls_each_sigsys,
    ),
    ("cli_rules_refuse_as_designed", cli_rules_refuse_as_designed),
    (
        "a_root_brokers_cell_has_no_supplementary_groups",
        a_root_brokers_cell_has_no_supplementary_groups,
    ),
    (
        "a_cell_is_held_to_its_limits_and_cannot_lift_them",
        a_cell_is_held_to_its_limits_and_cannot_lift_them,
    ),
    (
        "a_cell_that_clears_its_death_signal_still_dies_with_its_supervisor",
        a_cell_that_clears_its_death_signal_still_dies_with_its_supervisor,
    ),
    ("privesc_unshare_dies", privesc_unshare_dies),
    (
        "a_seccomp_kill_hands_no_core_to_the_hosts_crash_handler",
        a_seccomp_kill_hands_no_core_to_the_hosts_crash_handler,
    ),
    ("net_bind_dies", net_bind_dies),
    ("tcp_socket_dies", tcp_socket_dies),
    (
        "setuid_scan_finds_no_privileged_files",
        setuid_scan_finds_no_privileged_files,
    ),
    (
        "a_cell_sees_none_of_the_hosts_processes",
        a_cell_sees_none_of_the_hosts_processes,
    ),
    ("peer_decoy_closes_silently", peer_decoy_closes_silently),
    ("peer_garbage_gets_reject", peer_garbage_gets_reject),
    ("session_uniform_deny", session_uniform_deny),
    (
        "negative_sweep_finds_no_residue",
        negative_sweep_finds_no_residue,
    ),
];

/// The libtest command-line subset this runner honours, so
/// `cargo test -- <args>` selects checks as it selects tests in every
/// other binary: substring filters, `--exact`, `--skip <filter>`, and
/// `--list`. Other flags are ignored, including the separate value of
/// the libtest flags that take one (a value must never become a filter).
#[derive(Default)]
struct Args {
    filters: Vec<String>,
    skips: Vec<String>,
    exact: bool,
    list: bool,
    /// Only the ignored checks: there are none.
    ignored: bool,
}

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> Self {
        let mut parsed = Self::default();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--exact" => parsed.exact = true,
                "--list" => parsed.list = true,
                "--ignored" => parsed.ignored = true,
                "--skip" => parsed.skips.extend(args.next()),
                "--test-threads" | "--color" | "--format" | "--logfile" | "--shuffle-seed"
                | "-Z" => {
                    let _ = args.next();
                }
                flag if flag.starts_with('-') => {
                    if let Some(skip) = flag.strip_prefix("--skip=") {
                        parsed.skips.push(skip.to_owned());
                    }
                }
                filter => parsed.filters.push(filter.to_owned()),
            }
        }
        parsed
    }

    fn matches(&self, name: &str, pattern: &str) -> bool {
        if self.exact {
            name == pattern
        } else {
            name.contains(pattern)
        }
    }

    fn selects(&self, name: &str) -> bool {
        (self.filters.is_empty() || self.filters.iter().any(|f| self.matches(name, f)))
            && !self.skips.iter().any(|s| self.matches(name, s))
    }
}

/// Sequential runner (see "The report channel" in the module docs).
/// Writes only to stderr: stdout is the probes' report channel.
fn main() -> ExitCode {
    let args = Args::parse(std::env::args().skip(1));
    // No check is ignored, so asking for the ignored ones selects none:
    // cargo-nextest lists them apart, and would skip all of them otherwise.
    let selected: Vec<&Check> = CHECKS
        .iter()
        .filter(|(name, _)| !args.ignored && args.selects(name))
        .collect();
    if args.list {
        // No cell runs under --list, so stdout is free for the listing.
        let mut out = std::io::stdout();
        for (name, _) in &selected {
            let _ = writeln!(out, "{name}: test");
        }
        return ExitCode::SUCCESS;
    }
    let mut err = std::io::stderr();
    let total = selected.len();
    let _ = writeln!(err, "\nrunning {total} adversarial checks");
    let mut failed = Vec::new();
    for (index, entry) in selected.iter().enumerate() {
        let (name, check) = **entry;
        let start = Instant::now();
        let result = check();
        let secs = start.elapsed().as_secs_f64();
        match result {
            Ok(()) => {
                let _ = writeln!(err, "test {name} ... ok ({secs:.1}s)");
            }
            Err(e) => {
                let _ = writeln!(err, "test {name} ... FAILED ({secs:.1}s)\n  {e}");
                failed.push(name);
                let not_run = total - index - 1;
                if not_run > 0 {
                    let _ = writeln!(
                        err,
                        "  stopping at the first failure: {not_run} checks not run \
                         (filter by name to run one)"
                    );
                }
                break;
            }
        }
    }
    if failed.is_empty() {
        let _ = writeln!(err, "\nadversarial result: ok. {total} checks");
        ExitCode::SUCCESS
    } else {
        let _ = writeln!(
            err,
            "\nadversarial result: FAILED. {} failed: {failed:?}",
            failed.len()
        );
        ExitCode::FAILURE
    }
}
