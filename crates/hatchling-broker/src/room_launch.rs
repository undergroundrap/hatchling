//! Room admission and launch through the installed spawner. A trusted
//! init mounts the view and reaps the confined supervisor. A launch is
//! either a one-shot check that the installed Room works, or the start of
//! a session that is held until it ends.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Mutex, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use hatchling_core::framing::{read_frame, write_frame};
use hatchling_core::room::{Known, READINESS_BYTES};
use hatchling_sys::cgroup::{CellCgroup, CgroupLimits};
use hatchling_sys::room_image::{
    PendingRoomImageMapper, PinnedRoomImage, RoomImageActivationError, RoomImageMapper,
};
use hatchling_sys::room_mounts::RoomMounts;
use serde::{Deserialize, Serialize};

use crate::room_disk::RoomDisk;
use crate::spawner::ROOM_MOUNT_SUBCOMMAND;

const RECORD: &str = "/etc/hatchling/room-image.admission";
const IMAGE_DIR: &str = "/usr/local/share/hatchling/room";
const UNSHARE: &str = "/usr/bin/unshare";
const SUPERVISOR: &str = "/usr/local/libexec/hatchling-room";
const SUPERVISOR_FD: i32 = 3;
/// The Room's host name, in its own UTS namespace: never the machine's.
pub(crate) const HOST_NAME: &str = "hatchling-room";
const BAD_READY: &str = "the Room supervisor sent invalid readiness";
const UNSUPPORTED_ARCH: &str = "the Room supervisor requires x86_64 Linux";
const DEADLINE: Duration = Duration::from_secs(30);
const SPAWNER_ENDED: &str = "the Room was stopped: its spawner ended";
/// How long the Room's first process may take to stop the supervisor and
/// say why once the spawner is gone.
const OWNERLESS_GRACE: Duration = Duration::from_secs(2);

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
/// Done once, before this spawner's first Room.
static LEFT: Once = Once::new();

enum Pending {
    Activation(PendingRoomImageMapper),
    Mount {
        mapper: RoomImageMapper,
        launcher: Option<OwnedFd>,
        group: CellCgroup,
    },
}

/// What holds a launched Room, from before its launch until it is down.
pub(super) trait Session {
    /// Whether the launch should go ahead at all. `Err` is why not.
    fn begin(&mut self) -> Result<(), String>;
    /// Holds the launched Room until it must end. `supervisor` is the
    /// spawner's end of the confined supervisor's socket, and `launcher`
    /// is readable once the Room's first process has ended.
    fn hold(&mut self, supervisor: &UnixStream, launcher: BorrowedFd<'_>);
    /// Sees the Room taken down. `down` stops its first process, drains
    /// its cgroup and closes its mapping, and says why when it can't;
    /// what is left then stays owned for the next try.
    fn settle(&mut self, down: &mut dyn FnMut() -> Result<(), String>);
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MountSpec {
    volume: PathBuf,
    device: String,
    staging: PathBuf,
    uid: u32,
    gid: u32,
}

/// The installer must publish this record from separately attested
/// release data. The image directory itself has no authority over it.
/// The installed image's admission record at `path`: read, checked to be
/// root's and whole.
fn read_admission(path: &Path) -> Result<(String, String), String> {
    let parent = path.parent().ok_or("no room image admission directory")?;
    hatchling_sys::trusted_dir_chain(parent, &[0]).map_err(|error| error.to_string())?;
    let meta = fs::symlink_metadata(path).map_err(|error| {
        format!("cannot read the installed room image admission record: {error}")
    })?;
    if !meta.is_file()
        || meta.uid() != 0
        || meta.mode() & 0o022 != 0
        || meta.nlink() != 1
        || meta.len() != 130
    {
        return Err(String::from(
            "the installed room image admission record is invalid",
        ));
    }
    let bytes = hatchling_sys::read_file_head(path, 130).map_err(|error| error.to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    let (root, digest) = text
        .strip_suffix('\n')
        .and_then(|lines| lines.split_once('\n'))
        .filter(|(root, digest)| root.len() == 64 && !digest.contains('\n'))
        .ok_or("the installed room image admission record is malformed")?;
    Ok((root.to_owned(), digest.to_owned()))
}

/// What stops the agent's computer, the Room, starting here (WO-037).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoomMissing {
    /// Its supervisor needs `x86_64`.
    Arch,
    /// No image is admitted (`/etc/hatchling/room-image.admission`).
    Admission,
    /// Its image isn't in place.
    Image,
    /// Cells have no cgroup, which it needs.
    Cgroup,
}

impl RoomMissing {
    /// What the owner is told of it.
    pub(crate) const fn said(self) -> &'static str {
        match self {
            Self::Arch => "it needs x86_64 Linux",
            Self::Admission => "no image is installed (/etc/hatchling/room-image.admission)",
            Self::Image => "its image isn't in place (/usr/local/share/hatchling/room)",
            Self::Cgroup => "cells are held by process limits alone, and it needs a cgroup",
        }
    }

    /// What the owner can do about it (#584): the installer adds the image
    /// on Linux as Windows Setup does on Windows, and neither helps a
    /// machine that isn't `x86_64` or has no cgroup for cells.
    pub(crate) const fn fix(self) -> &'static str {
        match self {
            Self::Arch => {
                "run Hatchling on an x86_64 machine; the agent itself works here without it"
            }
            Self::Admission | Self::Image => {
                "install a release that has its image, on x86_64: the installer adds it on Linux (docs/install.md), Windows Setup on Windows (docs/windows.md)"
            }
            Self::Cgroup => "give cells a cgroup, as the cell limits line above says",
        }
    }
}

/// The first of `checks` that fails, in order: what stops the Room.
pub(crate) fn room_missing(checks: [(bool, RoomMissing); 4]) -> Option<RoomMissing> {
    checks
        .into_iter()
        .find(|(passed, _)| !passed)
        .map(|(_, missing)| missing)
}

/// What stops the Room starting on this machine, if anything, with a
/// `cgroup` for cells or none: what [`check_installed`] would refuse a
/// launch for that can be read without one. Root alone may read the
/// admission record: to anyone else none is admitted.
pub(crate) fn missing_here(cgroup: bool) -> Option<RoomMissing> {
    room_missing([
        (cfg!(target_arch = "x86_64"), RoomMissing::Arch),
        (
            read_admission(Path::new(RECORD)).is_ok(),
            RoomMissing::Admission,
        ),
        (Path::new(IMAGE_DIR).is_dir(), RoomMissing::Image),
        (cgroup, RoomMissing::Cgroup),
    ])
}

/// What stopped the Room starting, if anything, as this broker started.
static AT_START: OnceLock<Option<RoomMissing>> = OnceLock::new();

/// Keeps what stops the Room starting, `missing`, for as long as the broker
/// runs: once it's its own user it can't read the admission record again
/// (#549). Once: a later one is ignored. An image installed since waits for
/// a restart, which the installer does.
pub(crate) fn remember_start(missing: Option<RoomMissing>) {
    if let Some(missing) = missing {
        tracing::info!(
            why = missing.said(),
            "the agent isn't offered its computer: it can't start here"
        );
    }
    let _ = AT_START.set(missing);
}

/// Whether the Room could start, as this broker started: no, where that was
/// never looked at.
pub(crate) fn could_start() -> bool {
    matches!(AT_START.get(), Some(None))
}

fn reconcile(pending: &mut Option<Pending>) -> Result<(), String> {
    match pending {
        Some(Pending::Activation(mapper)) => mapper
            .close()
            .map_err(|error| format!("cannot remove room mapper {}: {error}", mapper.name()))?,
        Some(Pending::Mount {
            mapper,
            launcher,
            group,
        }) => {
            after_launcher_exit(
                launcher.as_ref().map(OwnedFd::as_fd),
                || group.finish().map_err(|error| error.to_string()),
                || {
                    mapper.close().map_err(|error| {
                        format!(
                            "cannot remove room mapper {}: {error}",
                            mapper.device().display()
                        )
                    })
                },
            )?;
        }
        None => {}
    }
    *pending = None;
    Ok(())
}

fn after_launcher_exit(
    launcher: Option<BorrowedFd<'_>>,
    drain: impl FnOnce() -> Result<(), String>,
    close: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if let Some(launcher) = launcher {
        hatchling_sys::stop_pidfd_and_confirm_exit(launcher)
            .map_err(|error| format!("cannot confirm room mount helper exit: {error}"))?;
    }
    // An exited launcher is not proof that every descendant has left.
    // Failed drain leaves the mapper owned for a later cleanup attempt.
    drain()?;
    close()
}

pub(crate) fn retry_pending() -> Result<(), String> {
    reconcile(&mut PENDING.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Closes the image mappings left by Rooms that an earlier stop of the
/// service cut off (#1237). One that stays is only logged: it holds
/// nothing of the owner's, and is no reason to refuse a Room.
fn close_left() {
    match hatchling_sys::room_image::close_left_mappers() {
        Ok(left) => {
            for (name, closed) in left {
                match closed {
                    Ok(()) => tracing::info!(name, "closed an image mapping an earlier Room left"),
                    Err(error) => {
                        tracing::warn!(name, %error, "an image mapping an earlier Room left stays");
                    }
                }
            }
        }
        Err(error) => tracing::warn!(%error, "can't look for image mappings earlier Rooms left"),
    }
}

fn remember(error: RoomImageActivationError, pending: &mut Option<Pending>) -> String {
    let reason = error.to_string();
    if let RoomImageActivationError::StartupCleanup {
        mapper,
        cleanup: Some(_),
        ..
    } = error
    {
        *pending = Some(Pending::Activation(mapper));
    }
    reason
}

fn room_limits(half_memory: u64, available_cores: u64) -> CgroupLimits {
    CgroupLimits {
        processes: Some(512),
        memory: Some((half_memory / 2).min(4 << 30)),
        cpu_millis: Some(available_cores.saturating_mul(500)),
    }
}

fn room_group(parent: Option<&Path>) -> Result<CellCgroup, String> {
    let parent = parent.ok_or("room launch requires a delegated cgroup v2 parent")?;
    let memory = hatchling_sys::cgroup::default_memory().map_err(|error| error.to_string())?;
    let cores = std::thread::available_parallelism().map_err(|error| error.to_string())?;
    let cores = u64::try_from(cores.get()).map_err(|error| error.to_string())?;
    let all = crate::cell::cells_group(parent)
        .map_err(|error| format!("cannot create the room cgroup: {error}"))?;
    CellCgroup::create_without_swap(&all, room_limits(memory, cores))
        .map_err(|error| format!("cannot create the room cgroup: {error}"))
}

pub(super) fn check_installed(
    program: &Path,
    disk: &RoomDisk,
    staging: PathBuf,
    cgroup_parent: Option<&Path>,
    identity: impl FnOnce() -> Result<(u32, u32), String>,
    mut session: Option<&mut (dyn Session + '_)>,
) -> Result<(), String> {
    crate::room_disk::with_open_volume(disk, |volume, device| {
        if let Some(session) = session.as_deref_mut() {
            session.begin()?;
        }
        if !cfg!(target_arch = "x86_64") {
            return Err(UNSUPPORTED_ARCH.into());
        }
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        reconcile(&mut pending)?;
        LEFT.call_once(close_left);
        let (root, digest) = read_admission(Path::new(RECORD))?;
        let image_dir = Path::new(IMAGE_DIR);
        hatchling_sys::trusted_dir_chain(image_dir, &[0]).map_err(|error| error.to_string())?;
        let directory = File::open(image_dir).map_err(|error| error.to_string())?;
        let image = PinnedRoomImage::pin(directory.as_fd()).map_err(|error| error.to_string())?;
        let group = room_group(cgroup_parent)?;
        let (uid, gid) = identity()?;
        let mapper = image
            .activate(&root, &digest)
            .map_err(|error| remember(error, &mut pending))?;
        let spec = MountSpec {
            volume: volume.to_owned(),
            device: device.to_owned(),
            staging,
            uid,
            gid,
        };
        let mut launcher = None;
        let result = check_mount(
            program,
            &spec,
            &group,
            &mut launcher,
            session.as_deref_mut(),
            |owner| mapper.send_to_launcher(owner),
        );
        *pending = Some(Pending::Mount {
            mapper,
            launcher,
            group,
        });
        match session {
            // The session stays in charge until the Room is down: it
            // keeps the disk claimed here for as long as that takes.
            Some(session) => session.settle(&mut || reconcile(&mut pending)),
            None => reconcile(&mut pending)?,
        }
        drop(pending);
        result
    })
}

/// Hands the launcher what it needs, once the spawner holds an exit
/// witness for it. The witness is kept in `launcher_pidfd` whatever
/// follows, and lent back when everything was sent.
fn hand_over<'a>(
    owner: &UnixStream,
    endpoint: &UnixStream,
    spec: &[u8],
    launcher_pidfd: &'a mut Option<OwnedFd>,
    handoff: impl FnOnce(&UnixStream) -> Result<(), hatchling_sys::Error>,
) -> Result<BorrowedFd<'a>, String> {
    // No mapper or volume inputs cross until the spawner has an
    // independent exit witness for the actual namespace process.
    let launcher: &'a OwnedFd = launcher_pidfd
        .insert(hatchling_sys::net::recv_fd(owner.as_fd()).map_err(|error| error.to_string())?);
    let spawner = hatchling_sys::self_pidfd().map_err(|error| error.to_string())?;
    hatchling_sys::net::send_fd(owner.as_fd(), spawner.as_fd())
        .map_err(|error| error.to_string())?;
    write_frame(owner, spec).map_err(|error| error.to_string())?;
    hatchling_sys::net::send_fd(owner.as_fd(), endpoint.as_fd())
        .map_err(|error| error.to_string())?;
    handoff(owner).map_err(|error| error.to_string())?;
    Ok(launcher.as_fd())
}

fn check_mount(
    program: &Path,
    spec: &MountSpec,
    group: &CellCgroup,
    launcher_pidfd: &mut Option<OwnedFd>,
    session: Option<&mut (dyn Session + '_)>,
    handoff: impl FnOnce(&UnixStream) -> Result<(), hatchling_sys::Error>,
) -> Result<(), String> {
    let (owner, launcher) = UnixStream::pair().map_err(|error| error.to_string())?;
    let (supervisor, endpoint) = UnixStream::pair().map_err(|error| error.to_string())?;
    owner
        .set_write_timeout(Some(DEADLINE))
        .map_err(|error| error.to_string())?;
    owner
        .set_read_timeout(Some(DEADLINE))
        .map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(spec).map_err(|error| error.to_string())?;
    let mut command = mount_command(program, launcher);
    group
        .join_on_exec(&mut command)
        .map_err(|error| error.to_string())?;
    let mut process = command
        .spawn()
        .map_err(|error| format!("cannot start the room mount helper: {error}"))?;
    // The command holds its own copy of the launch end. Drop it so a
    // helper that exits early delivers EOF instead of a handshake timeout.
    drop(command);
    let child = i32::try_from(process.id())
        .ok()
        .and_then(hatchling_sys::ChildPid::new)
        .ok_or_else(|| String::from("the room mount helper has an invalid PID"))
        .and_then(|pid| hatchling_sys::Child::new(pid).map_err(|error| error.to_string()));
    let child = match child {
        Ok(child) => child,
        Err(reason) => {
            let _ = process.kill();
            let _ = process.wait();
            return Err(reason);
        }
    };
    let sent = hand_over(&owner, &endpoint, &bytes, launcher_pidfd, handoff);
    drop((owner, endpoint));
    let Some(session) = session else {
        return admit(sent.map(|_launcher| ()), supervisor, &child, DEADLINE);
    };
    let held = match sent {
        Ok(launcher) => {
            session.hold(&supervisor, launcher);
            Ok(())
        }
        Err(reason) => Err(reason),
    };
    drop(supervisor);
    // A session always ends the same way, however it went: the wrapper is
    // stopped here, and reconciliation, which owns the namespace pidfd
    // and the cgroup, stops the Room and everything left in it.
    let _ = child.wait_deadline(Duration::ZERO);
    held
}

/// The one-shot check of a launched Room: its supervisor says it is ready
/// and, once its socket is closed, its launcher ends cleanly, all within
/// `limit`. A launcher that fails is what is said, whatever else went
/// wrong; then why the handover failed (`sent`), then the readiness.
fn admit(
    sent: Result<(), String>,
    supervisor: UnixStream,
    launched: &hatchling_sys::Child,
    limit: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + limit;
    let result = sent.and_then(|()| {
        wait_for_ready(deadline, |bytes, remaining| {
            supervisor.set_read_timeout(Some(remaining))?;
            (&supervisor).read(bytes)
        })
    });
    // An admission-only supervisor waits for EOF before it exits.
    drop(supervisor);
    let status = launched
        .wait_deadline(deadline.saturating_duration_since(Instant::now()))
        .map_err(|error| error.to_string())?;
    if status != 0 {
        return Err(format!(
            "the trusted room mount helper failed (status {})",
            hatchling_sys::child_exit_code(status)
        ));
    }
    result
}

/// Waits until the supervisor has said it is ready: one frame of at most
/// [`READINESS_BYTES`], `ready` alone or with the requests it knows
/// (WO-071).
fn wait_for_ready(
    deadline: Instant,
    mut read: impl FnMut(&mut [u8], Duration) -> io::Result<usize>,
) -> Result<(), String> {
    let mut head = [0; 4];
    fill(deadline, &mut read, &mut head)?;
    let size = usize::try_from(u32::from_be_bytes(head)).unwrap_or(usize::MAX);
    if size > READINESS_BYTES {
        return Err(String::from(BAD_READY));
    }
    let mut said = vec![0; size];
    fill(deadline, &mut read, &mut said)?;
    Known::read(&said)
        .map(drop)
        .ok_or_else(|| String::from(BAD_READY))
}

/// Reads `bytes` whole from the supervisor by `deadline`.
fn fill(
    deadline: Instant,
    read: &mut impl FnMut(&mut [u8], Duration) -> io::Result<usize>,
    bytes: &mut [u8],
) -> Result<(), String> {
    let mut unread = bytes;
    while !unread.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(String::from(
                "the Room supervisor did not become ready in time",
            ));
        }
        match read(unread, remaining) {
            Ok(0) => return Err(String::from("the Room supervisor closed before readiness")),
            Ok(count) => {
                unread = unread
                    .get_mut(count..)
                    .ok_or("invalid Room readiness length")?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(format!("cannot read Room supervisor readiness: {error}")),
        }
    }
    Ok(())
}

fn mount_command(program: &Path, launcher: UnixStream) -> Command {
    let mut command = Command::new(UNSHARE);
    // The original socket stays close-on-exec in the spawner. Only this
    // child's stdio setup installs the launch end as descriptor zero.
    command
        // Its own host name and cgroup root too: the machine's name and
        // where the Room sits in the host's cgroups aren't the Room's to
        // read (#572). It joins its cgroup before this runs, so that
        // cgroup is its root.
        .args([
            "--pid",
            "--fork",
            "--kill-child",
            "--net",
            "--ipc",
            "--uts",
            "--cgroup",
        ])
        .arg(program)
        .arg(ROOM_MOUNT_SUBCOMMAND)
        .env_clear()
        .stdin(Stdio::from(OwnedFd::from(launcher)))
        .stdout(Stdio::null());
    command
}

fn enter_from_spawner(channel: UnixStream) -> Result<(), String> {
    channel
        .set_read_timeout(Some(DEADLINE))
        .map_err(|error| error.to_string())?;
    let namespace = RoomMounts::prepare_namespace().map_err(|error| error.to_string())?;
    hatchling_sys::set_host_name(HOST_NAME).map_err(|error| error.to_string())?;
    let pidfd = hatchling_sys::self_pidfd().map_err(|error| error.to_string())?;
    hatchling_sys::net::send_fd(channel.as_fd(), pidfd.as_fd())
        .map_err(|error| error.to_string())?;
    drop(pidfd);
    // The namespace cannot look up its owner outside the PID namespace.
    // Keep the spawner's own trusted pidfd; a worker thread or a socket's
    // EOF does not establish the owning process's lifetime.
    let spawner =
        hatchling_sys::net::recv_fd(channel.as_fd()).map_err(|error| error.to_string())?;
    let bytes = read_frame(&channel).map_err(|error| error.to_string())?;
    let spec: MountSpec = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let endpoint =
        hatchling_sys::net::recv_fd(channel.as_fd()).map_err(|error| error.to_string())?;
    let profile = room_profile()?;
    hatchling_sys::hold_core_dumps_off().map_err(|error| error.to_string())?;
    let staging = File::open(spec.staging).map_err(|error| error.to_string())?;
    RoomMounts::enter_handed_off_volume(
        namespace,
        channel,
        &spec.volume,
        &spec.device,
        staging.into(),
        spec.uid,
        spec.gid,
    )
    .map_err(|error| error.to_string())?;
    // Made before the fork: the child allocates nothing before its exec
    // (#704).
    let supervisor = hatchling_sys::PreparedExec::new(Path::new(SUPERVISOR), &[SUPERVISOR], &[])
        .map_err(|error| error.to_string())?;
    let filter = hatchling_sys::seccomp::prepare(&profile).map_err(|error| error.to_string())?;
    match hatchling_sys::fork().map_err(|error| error.to_string())? {
        hatchling_sys::ForkResult::Parent { child } => {
            drop(endpoint);
            match hatchling_sys::reap_as_init_with_owner(&child, spawner.as_fd()) {
                Some(0) => Ok(()),
                Some(status) => Err(format!("the Room supervisor exited with status {status}")),
                // Returning ends this namespace's init, and the kernel
                // kills whatever the Room still runs. On the way out the
                // supervisor is stopped and the reason is written to a
                // log the dead spawner handed down, which may never take
                // it: neither may hold the Room open past the grace.
                None => {
                    end_within(OWNERLESS_GRACE);
                    Err(String::from(SPAWNER_ENDED))
                }
            }
        }
        hatchling_sys::ForkResult::Child => {
            let result = (|| -> Result<(), hatchling_sys::Error> {
                hatchling_sys::fds::null_stdio()?;
                // No host descriptors cross exec. Only the separate,
                // untrusted supervisor socket is installed on its fixed number.
                hatchling_sys::cloexec_fds_above_stderr()?;
                hatchling_sys::place_across_exec(&[endpoint.as_fd()], SUPERVISOR_FD)?;
                hatchling_sys::drop_to(spec.uid, spec.gid)?;
                Err(supervisor.exec(|| filter.install()))
            })();
            if let Err(error) = result {
                let _ = writeln!(io::stderr().lock(), "hatchling Room supervisor: {error}");
            }
            hatchling_sys::exit_child(1);
        }
    }
}

/// Ends this process with status 1 once `grace` has passed, whatever it
/// is doing by then; at once if the timer can't be started.
fn end_within(grace: Duration) {
    let timer = std::thread::Builder::new().spawn(move || {
        std::thread::sleep(grace);
        hatchling_sys::exit_child(1);
    });
    if timer.is_err() {
        hatchling_sys::exit_child(1);
    }
}

fn room_profile() -> Result<hatchling_sys::SeccompProfile, String> {
    #[cfg(target_arch = "x86_64")]
    {
        hatchling_sys::SeccompProfile::room().map_err(|error| error.to_string())
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        Err(UNSUPPORTED_ARCH.into())
    }
}

pub(crate) fn helper_main(
    take_stdin: impl FnOnce() -> Result<OwnedFd, hatchling_sys::Error>,
) -> ExitCode {
    let result = if hatchling_sys::euid() == 0 {
        take_stdin()
            .map_err(|error| error.to_string())
            .and_then(|fd| enter_from_spawner(UnixStream::from(fd)))
    } else {
        Err(String::from("the room mount helper requires root"))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            let _ = writeln!(io::stderr().lock(), "hatchling room mount helper: {reason}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_disk::{RoomDiskOp, tests::Bench};
    use hatchling_core::room::readiness;
    use std::os::fd::AsRawFd as _;
    use std::os::unix::process::ExitStatusExt as _;

    /// A process told to end within a grace ends with 1 when the grace is
    /// up, though it is busy with something that would take far longer,
    /// and not before.
    #[test]
    fn end_within_ends_a_busy_process_when_the_grace_is_up() {
        let grace = Duration::from_millis(300);
        let started = Instant::now();
        match hatchling_sys::fork().expect("fork") {
            hatchling_sys::ForkResult::Parent { child } => {
                let status = child
                    .wait_deadline(Duration::from_secs(10))
                    .expect("the process outlived its grace");
                assert_eq!(hatchling_sys::child_exit_code(status), 1);
                assert!(started.elapsed() >= grace, "ended before the grace");
            }
            hatchling_sys::ForkResult::Child => {
                end_within(grace);
                std::thread::sleep(Duration::from_secs(30));
                hatchling_sys::exit_child(0);
            }
        }
    }

    /// Where cells have no group of their own something stops the Room,
    /// whatever else this machine has (#549).
    #[test]
    fn without_a_group_for_cells_something_stops_the_room_here() {
        assert!(missing_here(false).is_some());
    }

    #[test]
    fn room_mount_admission_requires_an_open_disk() {
        let bench = Bench::new("admission-needs-open-disk");
        bench.run(RoomDiskOp::Create).unwrap();
        let reason = check_installed(
            Path::new("/bin/false"),
            &bench.disk,
            bench.root.clone(),
            None,
            || unreachable!("a closed disk is refused before identity lookup"),
            None,
        )
        .unwrap_err();
        assert!(reason.contains("isn't mapped"), "{reason}");
    }

    #[test]
    fn room_limits_bound_memory_and_cpu_independently() {
        for (memory, cores, expected_memory, cpu) in
            [(3 << 30, 1, 1536 << 20, 500), (12 << 30, 7, 4 << 30, 3500)]
        {
            let limits = room_limits(memory, cores);
            assert_eq!(limits.memory, Some(expected_memory));
            assert_eq!(limits.processes, Some(512));
            assert_eq!(limits.cpu_millis, Some(cpu));
        }
        assert!(
            room_group(None)
                .unwrap_err()
                .contains("requires a delegated")
        );
        assert!(
            room_group(Some(Path::new("/tmp")))
                .unwrap_err()
                .contains("not cgroup v2")
        );
    }

    #[test]
    fn room_mount_record_refuses_an_untrusted_parent() {
        let reason = read_admission(Path::new("/proc/self/room-image.admission")).unwrap_err();
        assert!(reason.contains("isn't a directory itself"), "{reason}");
    }

    #[test]
    fn room_mount_cleanup_of_an_unactivated_image_is_a_no_op() {
        let mut pending = None;
        let failure = io::Error::other("image verification failed").into();
        assert_eq!(remember(failure, &mut pending), "image verification failed");
        assert!(pending.is_none());
        reconcile(&mut pending).unwrap();
        retry_pending().unwrap();
    }

    #[test]
    fn room_mount_check_refuses_a_helper_that_exits_unsuccessfully() {
        let Some(parent) = std::env::var_os("HATCHLING_TEST_CGROUP") else {
            assert_ne!(
                std::env::var("HATCHLING_REQUIRE_CGROUP").as_deref(),
                Ok("1")
            );
            return;
        };
        let parent = CellCgroup::create(Path::new(&parent), CgroupLimits::default()).unwrap();
        let group = room_group(Some(parent.path())).unwrap();
        let all = hatchling_sys::cgroup::together(parent.path());
        assert_eq!(group.path().parent(), Some(all.as_path()));
        let spec = MountSpec {
            volume: "/missing/volume".into(),
            device: "0:0".into(),
            staging: "/missing/staging".into(),
            uid: 123,
            gid: 123,
        };
        let mut launcher = None;
        let started = Instant::now();
        assert!(
            check_mount(
                Path::new("/bin/false"),
                &spec,
                &group,
                &mut launcher,
                None,
                |_| Ok(())
            )
            .is_err()
        );
        assert!(launcher.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "launcher exit did not deliver EOF promptly"
        );
    }

    /// The one-shot check passes only for a supervisor that said it is
    /// ready and a launcher that then ended cleanly, within the limit. A
    /// launcher that failed is what is said, before a failed handover,
    /// and that before a supervisor that never was ready.
    #[test]
    fn a_room_is_admitted_when_it_is_ready_and_its_launcher_ends_cleanly() {
        let admitted = |status: i32, ready: bool, sent: Result<(), String>| {
            let (supervisor, room) = UnixStream::pair().unwrap();
            if ready {
                write_frame(&room, readiness().as_bytes()).unwrap();
            }
            drop(room);
            // A process to stand for the launcher: it ends with `status`.
            let launched = match hatchling_sys::fork().expect("fork") {
                hatchling_sys::ForkResult::Parent { child } => child,
                hatchling_sys::ForkResult::Child => hatchling_sys::exit_child(status),
            };
            admit(sent, supervisor, &launched, Duration::from_secs(10))
        };
        let failed = || {
            Err(String::from(
                "the trusted room mount helper failed (status 3)",
            ))
        };
        let handover = || Err(String::from("the handover failed"));
        assert_eq!(admitted(0, true, Ok(())), Ok(()));
        assert_eq!(admitted(3, true, Ok(())), failed());
        assert_eq!(
            admitted(0, false, Ok(())),
            Err(String::from("the Room supervisor closed before readiness"))
        );
        assert_eq!(admitted(0, true, handover()), handover());
        assert_eq!(admitted(3, false, handover()), failed());
    }

    #[test]
    fn room_mount_socket_ends_cannot_reach_an_unrelated_exec() {
        let (owner, launcher) = UnixStream::pair().unwrap();
        let socket =
            |end: &UnixStream| fs::read_link(format!("/proc/self/fd/{}", end.as_raw_fd())).unwrap();
        let names = [socket(&owner), socket(&launcher)];
        let command = mount_command(Path::new("/bin/false"), launcher);
        let unrelated = Command::new("/usr/bin/ls")
            .args(["-l", "/proc/self/fd"])
            .output()
            .unwrap();
        assert!(unrelated.status.success());
        let descriptors = String::from_utf8(unrelated.stdout).unwrap();
        for name in &names {
            assert!(
                !descriptors.contains(name.to_str().unwrap()),
                "{descriptors}"
            );
        }
        drop((command, owner));
    }

    #[test]
    fn room_supervisor_requires_the_complete_readiness_frame() {
        let read = |bytes: &[u8]| {
            let (peer, mut endpoint) = UnixStream::pair().unwrap();
            endpoint.write_all(bytes).unwrap();
            drop(endpoint);
            wait_for_ready(
                Instant::now() + Duration::from_secs(2),
                |bytes, remaining| {
                    peer.set_read_timeout(Some(remaining))?;
                    (&peer).read(bytes)
                },
            )
        };
        let framed = |said: &[u8]| {
            let mut bytes = u32::try_from(said.len()).unwrap().to_be_bytes().to_vec();
            bytes.extend_from_slice(said);
            bytes
        };
        // What this build's supervisor says, and what one from before
        // supervisors named what they know said.
        assert_eq!(read(&framed(readiness().as_bytes())), Ok(()));
        assert_eq!(read(&framed(b"ready")), Ok(()));
        let invalid = Err(String::from(BAD_READY));
        assert_eq!(read(&framed(b"other")), invalid);
        assert_eq!(read(&framed(b"ready  take")), invalid);
        let mut longest = b"ready ".to_vec();
        longest.resize(READINESS_BYTES, b'x');
        assert_eq!(read(&framed(&longest)), Ok(()));
        longest.push(b'x');
        assert_eq!(read(&framed(&longest)), invalid);
        let closed = Err(String::from("the Room supervisor closed before readiness"));
        assert_eq!(read(b"\0\0\0\x05read"), closed);
        assert_eq!(read(b"\0\0"), closed);
        assert_eq!(
            wait_for_ready(Instant::now(), |_, _| Err(io::Error::other(
                "expired readiness attempted a read"
            ))),
            Err("the Room supervisor did not become ready in time".into())
        );
    }

    /// The length comes from the Room's side: one past the bound, or none
    /// at all, is refused from the four bytes of its head, and nothing it
    /// names is read.
    #[test]
    fn readiness_past_its_bound_or_empty_is_refused_from_its_head_alone() {
        let past = u32::try_from(READINESS_BYTES + 1).unwrap();
        for size in [u32::MAX, past, 0] {
            let head = size.to_be_bytes();
            let mut served = 0;
            let said = wait_for_ready(Instant::now() + Duration::from_secs(2), |bytes, _| {
                let rest = head.get(served..).unwrap_or_default();
                if rest.is_empty() {
                    return Err(io::Error::other("read past the head"));
                }
                let count = rest.len().min(bytes.len());
                bytes
                    .get_mut(..count)
                    .unwrap()
                    .copy_from_slice(rest.get(..count).unwrap());
                served += count;
                Ok(count)
            });
            assert_eq!(said, Err(String::from(BAD_READY)), "a head saying {size}");
        }
    }

    #[test]
    fn room_profile_is_available_only_on_its_supported_architecture() {
        assert_eq!(room_profile().is_ok(), cfg!(target_arch = "x86_64"));
        #[cfg(target_arch = "x86_64")]
        assert_eq!(
            room_profile().unwrap().allowed_numbers(),
            hatchling_sys::SeccompProfile::room()
                .unwrap()
                .allowed_numbers()
        );
    }

    #[test]
    fn room_readiness_retries_interruptions_and_preserves_other_errors() {
        let mut said = u32::try_from(readiness().len())
            .unwrap()
            .to_be_bytes()
            .to_vec();
        said.extend_from_slice(readiness().as_bytes());
        for kind in [io::ErrorKind::Interrupted, io::ErrorKind::WouldBlock] {
            let mut reads = 0;
            let mut unsaid = said.as_slice();
            let received = wait_for_ready(
                Instant::now() + Duration::from_secs(2),
                |bytes, remaining| {
                    reads += 1;
                    assert!(remaining > Duration::ZERO && remaining <= Duration::from_secs(2));
                    if reads == 1 {
                        return Err(io::Error::from(kind));
                    }
                    let (now, later) = unsaid.split_at(bytes.len().min(unsaid.len()));
                    bytes.get_mut(..now.len()).unwrap().copy_from_slice(now);
                    unsaid = later;
                    Ok(now.len())
                },
            );
            assert_eq!(received.is_ok(), kind == io::ErrorKind::Interrupted);
            assert_eq!(
                reads,
                // Its length, then what it said.
                if kind == io::ErrorKind::Interrupted {
                    3
                } else {
                    1
                }
            );
        }
    }

    #[test]
    fn room_mount_cleanup_waits_for_a_live_launcher_before_closing() {
        let mut launcher = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = rustix::process::Pid::from_raw(i32::try_from(launcher.id()).unwrap()).unwrap();
        let pidfd = rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).unwrap();
        let mut closed = false;
        let cleaned = after_launcher_exit(
            Some(pidfd.as_fd()),
            || Ok(()),
            || {
                closed = true;
                let status = launcher.try_wait().map_err(|error| error.to_string())?;
                if status.and_then(|status| status.signal()) != Some(9) {
                    return Err(String::from("mapper close reached before launcher exit"));
                }
                Ok(())
            },
        );
        if cleaned.is_err() || !closed {
            let _ = launcher.kill();
            let _ = launcher.wait();
        }
        cleaned.unwrap();
        assert!(closed, "cleanup skipped mapper close");
    }

    #[test]
    fn room_mapper_close_requires_a_confirmed_cgroup_drain() {
        let reached = std::cell::Cell::new(false);
        let close = || {
            reached.set(true);
            Ok(())
        };
        let reason =
            after_launcher_exit(None, || Err("room remains populated".into()), close).unwrap_err();
        assert_eq!(reason, "room remains populated");
        assert!(!reached.get(), "mapper close ran before the cgroup drained");
        after_launcher_exit(None, || Ok(()), close).unwrap();
        assert!(reached.get());
    }

    #[test]
    fn room_mount_helper_refuses_a_process_outside_the_launcher_namespace() {
        let (_owner, launcher) = UnixStream::pair().unwrap();
        let reason = enter_from_spawner(launcher).unwrap_err();
        assert!(reason.contains("expected namespace init"), "{reason}");

        let (_owner, launcher) = UnixStream::pair().unwrap();
        assert_eq!(
            helper_main(|| {
                assert_eq!(hatchling_sys::euid(), 0, "helper used stdin without root");
                Ok(launcher.into())
            }),
            ExitCode::FAILURE
        );
    }
}
