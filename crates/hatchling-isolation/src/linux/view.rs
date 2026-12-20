//! A cell's view on Linux, and the mount plan built from it.
//!
//! The view is resolved in the order the broker's cell has always
//! resolved it: the program, its shared libraries (`ldd`), the endpoint
//! directory, then each granted directory. The mount plan binds it in
//! the view's order, so the cell holds exactly what
//! [`view`] reports: the plan is built from nothing else.

use std::collections::HashSet;
use std::io::Read as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use hatchling_sys::{BindMount, Child, ChildPid, MountPlan};

use crate::{CellSpec, CellView, ENDPOINT_DIR, Error, Origin, PROGRAM, PlatformError, ViewEntry};

/// The devices a CLI cell writes, at their own paths.
pub(super) const DEVICES: [&str; 3] = ["/dev/null", "/dev/zero", "/dev/urandom"];

/// Bound for `ldd` while building the view: it only reads ELF headers,
/// so anything past this is a hang.
const LDD_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything a cell built from `spec` sees: the endpoint directory (if
/// granted), the program, each granted directory or file, then the program's
/// shared libraries. All read-only but the granted writable directories.
///
/// # Errors
///
/// Returns [`Error::Spawn`] if a path does not exist or `ldd` fails.
pub(super) fn view(spec: &CellSpec) -> Result<CellView, Error> {
    // A spec its writer resolved: each path the same now, or refused.
    let checked = |path: &Path, what: &str| {
        let source = canonicalize(path, what)?;
        if spec.resolved && source != path {
            return Err(Error::Spawn {
                reason: format!(
                    "{what} {} isn't the path that was checked: it leads to {} now",
                    path.display(),
                    source.display()
                ),
            });
        }
        Ok(source)
    };
    let program = checked(&spec.program, "agent binary")?;
    let mut libs = shared_libraries(&program)?;
    let mut entries = Vec::new();
    // The broker endpoint's directory: only for a spec that grants one.
    if let Some(endpoint) = &spec.endpoint {
        entries.push(ViewEntry {
            source: checked(&endpoint.dir, "broker socket dir")?,
            name: in_root(ENDPOINT_DIR),
            dir: true,
            writable: false,
            origin: Origin::Endpoint,
        });
    }
    entries.push(ViewEntry {
        source: program,
        name: in_root(PROGRAM),
        dir: false,
        writable: false,
        origin: Origin::Program,
    });
    // The granted directories and files, exactly as the spec grants them: never
    // influenced by anything the cell supplies.
    for exposure in &spec.exposures {
        entries.push(ViewEntry {
            source: checked(&exposure.source, exposure.label)?,
            name: exposure.name.clone(),
            dir: !exposure.file,
            writable: exposure.writable,
            origin: Origin::Granted,
        });
    }
    // The tools, each at its own path, and what they need to start.
    for tool in &spec.tools {
        let source = checked(&tool.source, "tool")?;
        for lib in shared_libraries(&source)? {
            if !libs.iter().any(|known| known.target == lib.target) {
                libs.push(lib);
            }
        }
        entries.push(ViewEntry {
            source,
            name: tool.name.clone(),
            dir: false,
            writable: false,
            origin: Origin::Tool,
        });
    }
    for lib in libs {
        entries.push(ViewEntry {
            source: lib.source,
            name: lib.target,
            dir: false,
            writable: false,
            origin: Origin::Runtime,
        });
    }
    let cli = spec.filter.runs_processes();
    if cli {
        for device in DEVICES {
            entries.push(ViewEntry {
                source: canonicalize(Path::new(device), "device")?,
                name: in_root(device),
                dir: false,
                writable: true,
                origin: Origin::Device,
            });
        }
    }
    Ok(CellView {
        entries,
        relay: spec.relay,
        processes: cli,
        scratch: spec.scratch,
    })
}

/// A cell-layout path as a name relative to the cell's root.
fn in_root(path: &str) -> String {
    path.trim_start_matches('/').to_owned()
}

/// The validated mount plan for `view`, rooted at `new_root`: every
/// entry's source allowlisted explicitly and bound at its name, in the
/// view's order.
///
/// # Errors
///
/// Returns [`Error::View`] if `hatchling-sys` rejects the plan.
pub(super) fn mount_plan(view: CellView, new_root: &Path) -> Result<MountPlan, Error> {
    let allowlist: HashSet<PathBuf> = view
        .entries
        .iter()
        .map(|entry| entry.source.clone())
        .collect();
    let processes = view.processes;
    let scratch = view.scratch;
    let binds = view
        .entries
        .into_iter()
        .map(|entry| BindMount {
            device: entry.origin == Origin::Device,
            source: entry.source,
            target: entry.name,
            is_dir: entry.dir,
            writable: entry.writable,
        })
        .collect();
    MountPlan::new(new_root.to_path_buf(), &allowlist, binds)
        .map(|plan| if processes { plan.with_proc() } else { plan })
        .and_then(|plan| match scratch {
            Some(bytes) => plan.with_scratch(bytes),
            None => Ok(plan),
        })
        .map_err(|source| Error::View(PlatformError::new(source)))
}

/// Canonicalizes a path, failing closed if it does not exist.
fn canonicalize(path: &Path, what: &str) -> Result<PathBuf, Error> {
    std::fs::canonicalize(path).map_err(|source| Error::Spawn {
        reason: format!("cannot canonicalize {what} {}: {source}", path.display()),
    })
}

/// A shared library the agent binary needs: the canonical host
/// source (allowlisted, what gets bind-mounted) and the
/// loader-visible target (the path the ELF loader will request inside
/// the cell, e.g. `/lib64/ld-linux-x86-64.so.2`).
struct SharedLib {
    /// Canonical host path of the library file.
    source: PathBuf,
    /// In-cell path the loader requests, relative to the cell root
    /// (no leading `/`).
    target: String,
}

/// Where `ldd` is: the first of [`LDD`] that is a file. Never found on
/// `PATH`, which is whoever started the cell's maker's to set.
///
/// # Errors
///
/// `NotFound` when none is.
fn ldd() -> std::io::Result<&'static Path> {
    LDD.iter()
        .map(Path::new)
        .find(|path| path.is_file())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no ldd at {}", LDD.join(" or ")),
            )
        })
}

/// Where `ldd` may be, in order.
const LDD: [&str; 2] = ["/usr/bin/ldd", "/bin/ldd"];

/// Who `ldd` runs as on `binary`, when this process (`euid`) is root: whoever
/// could change what that path names ([`changer`], WO-017, #688). The
/// dynamic loader then never parses, as root, an ELF that another user
/// wrote, such as the browser in the broker's snapshot: a loader bug would
/// be root's. None, to run as this process, when it isn't root or root
/// alone could change it; one that can't be looked at is left to `ldd` to
/// fail on.
fn ldd_identity(euid: u32, binary: &Path) -> Option<(u32, u32)> {
    use std::os::unix::fs::MetadataExt as _;
    if euid != 0 {
        return None;
    }
    changer(
        binary
            .ancestors()
            .filter_map(|entry| std::fs::symlink_metadata(entry).ok())
            .map(|meta| Entry {
                uid: meta.uid(),
                gid: meta.gid(),
                mode: meta.mode(),
                dir: meta.is_dir(),
                link: meta.is_symlink(),
            }),
    )
}

/// The user `ldd` runs as when someone it can't name could change the
/// binary: `nobody`.
const NOBODY: (u32, u32) = (65_534, 65_534);

/// One entry on the way to a binary, the binary first: its owner, its
/// mode, and what it is.
#[derive(Debug, Clone, Copy)]
struct Entry {
    uid: u32,
    gid: u32,
    mode: u32,
    dir: bool,
    link: bool,
}

/// Who could change what a path names, from `entries`, the binary and
/// each directory above it: the first owner other than root, or
/// [`NOBODY`] for the first that others may write, a group- or
/// world-writable file, or such a directory without the sticky bit (#688).
/// A link's mode means nothing, so only its owner counts. None when root
/// alone could.
fn changer(entries: impl IntoIterator<Item = Entry>) -> Option<(u32, u32)> {
    entries.into_iter().find_map(|entry| {
        let others_write = entry.mode & 0o022 != 0;
        let sticky = entry.dir && entry.mode & 0o1000 != 0;
        if entry.uid != 0 {
            Some((entry.uid, entry.gid))
        } else if !entry.link && others_write && !sticky {
            Some(NOBODY)
        } else {
            None
        }
    })
}

/// `command`'s environment, cleared to the two `ldd` needs (#688): a fixed
/// `PATH` for the script's own tools, and the C locale, so its messages
/// ("not found" among them) read as they're parsed. Nothing of whoever
/// started the broker reaches it, `LD_LIBRARY_PATH` and `LD_PRELOAD`
/// included, so what it resolves, and every cell holds, is this host's.
fn clean_env(command: &mut Command) -> &mut Command {
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
}

/// Runs `ldd` on the agent binary with a hard timeout: `ldd` only
/// reads ELF headers, so anything past [`LDD_TIMEOUT`] is a hang.
///
/// Stdout/stderr are drained on dedicated threads while the child
/// runs: waiting for exit before reading would wedge `ldd` if it
/// ever filled the pipe buffers (pipe-fill deadlock), and an
/// unbounded `Command::output()` would wedge the broker before the
/// cell even exists. Supervision goes through a pidfd
/// [`Child`]: validated pid, bounded wait, kill-on-drop — no raw-pid
/// signalling, no unbounded wait.
fn ldd_output(agent_bin: &Path) -> Result<std::process::Output, Error> {
    let spawn_err = |source: std::io::Error| Error::Spawn {
        reason: format!("cannot run ldd on {}: {source}", agent_bin.display()),
    };
    let mut command = Command::new(ldd().map_err(spawn_err)?);
    clean_env(&mut command)
        .arg(agent_bin)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some((uid, gid)) = ldd_identity(hatchling_sys::euid(), agent_bin) {
        // Root setting another uid also drops every supplementary group.
        std::os::unix::process::CommandExt::uid(&mut command, uid);
        std::os::unix::process::CommandExt::gid(&mut command, gid);
    }
    let mut std_child = command.spawn().map_err(spawn_err)?;
    // Wrap the validated pid in pidfd supervision before anything
    // else: from here on the child is never unsupervised.
    let pid = i32::try_from(std_child.id()).map_err(|_| Error::Spawn {
        reason: format!("ldd child pid {} does not fit in i32", std_child.id()),
    })?;
    let pid = ChildPid::new(pid).ok_or_else(|| Error::Spawn {
        reason: String::from("ldd child pid failed validation"),
    })?;
    let child = match Child::new(pid) {
        Ok(child) => child,
        Err(source) => {
            // Cannot supervise: fail closed. The child is just-spawned
            // and unreaped, so signalling it by pid has no reuse
            // window — kill and reap it rather than leave it
            // unsupervised.
            let _ = std_child.kill();
            let _ = std_child.wait();
            return Err(Error::Spawn {
                reason: format!("cannot supervise ldd via pidfd: {source}"),
            });
        }
    };
    // The std handle is now redundant: drop it. (`std::process::Child`
    // Drop neither kills nor waits; `child` owns supervision.)
    let stdout_drain = std_child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_drain = std_child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            buf
        })
    });
    drop(std_child);
    // Bounded wait: on timeout the child is already SIGKILLed and
    // reaped — fail closed, never a hung broker.
    let Ok(status) = child.wait_deadline(LDD_TIMEOUT) else {
        // Join the drains so no detached thread outlives the call:
        // their pipes are at EOF after the kill, so joining cannot
        // hang.
        for drain in [stdout_drain, stderr_drain].into_iter().flatten() {
            let _ = drain.join();
        }
        return Err(Error::Spawn {
            reason: format!(
                "ldd on {} timed out after {LDD_TIMEOUT:?}",
                agent_bin.display()
            ),
        });
    };
    // The child exited: the drains' pipes are at EOF, so joining
    // cannot hang.
    let stdout = stdout_drain.map_or_else(Vec::new, |handle| handle.join().unwrap_or_default());
    let stderr = stderr_drain.map_or_else(Vec::new, |handle| handle.join().unwrap_or_default());
    Ok(std::process::Output {
        status: std::process::ExitStatus::from_raw(status),
        stdout,
        stderr,
    })
}

/// Resolves the shared libraries an agent binary needs via `ldd`.
///
/// Each returned [`SharedLib`] carries the canonical host source
/// (allowlisted as a read-only bind source) and separately the
/// loader-visible target path. The two differ when the loader path is
/// a symlink: `ldd` prints `/lib64/ld-linux-x86-64.so.2`, but the
/// canonical source may be `/usr/lib64/ld-linux-x86-64.so.2`. The
/// loader requests the *original* path, so the bind mount must appear
/// at the original target — mounting only the canonical path would
/// leave the loader's request unmapped and `exec` would fail.
///
/// A statically linked binary yields an empty set. `ldd` failing is
/// fail-closed: the cell cannot be built without knowing what the
/// loader will map.
fn shared_libraries(agent_bin: &Path) -> Result<Vec<SharedLib>, Error> {
    let output = ldd_output(agent_bin)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // "not a dynamic executable": statically linked; no libraries
        // to bind-mount.
        if stderr.contains("not a dynamic executable") {
            return Ok(Vec::new());
        }
        return Err(Error::Spawn {
            reason: format!("ldd failed on {}: {stderr}", agent_bin.display()),
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut libs = Vec::new();
    for line in stdout.lines() {
        let path = if let Some((_, rest)) = line.split_once("=>") {
            rest.split_whitespace().next().unwrap_or("")
        } else {
            // The interpreter line: "/lib64/ld-linux-x86-64.so.2 (0x...)".
            line.split_whitespace().next().unwrap_or("")
        };
        // Skip the vdso (not a file), empty entries, and anything not
        // an absolute path. A single `!starts_with('/')` covers all
        // three: neither "" nor "linux-vdso.so.1" starts with '/'.
        // (Written as one clause so there is no redundant `||` for
        // mutants to target.)
        if !path.starts_with('/') {
            continue;
        }
        let source = canonicalize(Path::new(path), "shared library")?;
        let target = match path.strip_prefix('/') {
            Some(relative) => relative.to_owned(),
            None => {
                return Err(Error::Spawn {
                    reason: format!("loader path is not absolute: {path}"),
                });
            }
        };
        if !libs.iter().any(|lib: &SharedLib| lib.source == source) {
            libs.push(SharedLib { source, target });
        }
    }
    Ok(libs)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{Endpoint, Exposure, Filter};

    /// Upper bound for one call that runs on a production deadline
    /// (`LDD_TIMEOUT`). The call returns in milliseconds; a mutant that
    /// makes it hang must fail the test well inside the mutation
    /// runner's per-test timeout.
    const WATCHDOG: Duration = Duration::from_secs(10);

    /// Runs `f` on a helper thread and fails the test if it has not
    /// returned within [`WATCHDOG`]. A hung call is abandoned; its thread
    /// dies with the test process, so the verdict is a fast failure.
    pub(in crate::linux) fn within_watchdog<T: Send + 'static>(
        what: &str,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        let got = rx.recv_timeout(WATCHDOG);
        assert!(
            got.is_ok(),
            "{what} did not return within {WATCHDOG:?}: a bounded wait is hanging"
        );
        got.expect("checked by the assert above")
    }

    /// A scratch directory with `code`, `work`, `scratch` and `sock`
    /// subdirectories, removed when dropped.
    pub(in crate::linux) struct Scratch(pub(in crate::linux) PathBuf);

    impl Scratch {
        pub(in crate::linux) fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "hatchling-isolation-view-{}-{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            for sub in ["code", "work", "scratch", "sock", "root"] {
                std::fs::create_dir_all(dir.join(sub)).unwrap();
            }
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A skill-like spec running `/bin/true` with its code at `skill`,
    /// and its harness twin with a writable work tree and scratch.
    pub(in crate::linux) fn specs(scratch: &Scratch) -> (CellSpec, CellSpec) {
        let skill = CellSpec {
            identity: crate::IsolationBackend::identity(&crate::linux::Linux, None, 1).unwrap(),
            program: PathBuf::from("/bin/true"),
            argv: vec![String::from(PROGRAM)],
            env: Vec::new(),
            workdir: None,
            endpoint: None,
            connection: false,
            vault_channel: false,
            exposures: vec![Exposure {
                source: scratch.0.join("code"),
                name: String::from("skill"),
                writable: false,
                file: false,
                label: "skill code dir",
            }],
            tools: Vec::new(),
            relay: None,
            filter: Filter::Program,
            limits: crate::Limits::default(),
            cgroup: None,
            scratch: None,
            resolved: false,
        };
        let mut harness = skill.clone();
        for name in ["work", "scratch"] {
            harness.exposures.push(Exposure {
                source: scratch.0.join(name),
                name: String::from(name),
                writable: true,
                file: false,
                label: "harness directory",
            });
        }
        harness.filter = Filter::WorkTree;
        (skill, harness)
    }

    #[test]
    fn a_resolved_specs_paths_must_lead_where_they_did() {
        // A link in the way of a resolved spec's path was put there after
        // it was checked: refused. An unresolved spec's is followed.
        let dir = std::env::temp_dir().join(format!("hatchling-view-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("linked")).unwrap();
        let program = canonicalize(Path::new("/bin/true"), "probe").unwrap();
        let spec = |source: PathBuf, resolved: bool| CellSpec {
            identity: crate::CellIdentity::direct(1000, 1),
            program: program.clone(),
            argv: vec![String::from("true")],
            env: Vec::new(),
            workdir: None,
            endpoint: None,
            connection: false,
            vault_channel: false,
            exposures: vec![Exposure {
                source,
                name: String::from("work"),
                writable: true,
                file: false,
                label: "work tree",
            }],
            tools: Vec::new(),
            relay: None,
            filter: Filter::Program,
            limits: crate::Limits::default(),
            cgroup: None,
            scratch: None,
            resolved,
        };
        let real = std::fs::canonicalize(dir.join("real")).unwrap();
        let viewed = |spec: CellSpec| within_watchdog("view", move || view(&spec));
        let resolved = viewed(spec(real.clone(), true)).unwrap();
        assert!(resolved.entries.iter().any(|entry| entry.source == real));
        let refused = viewed(spec(dir.join("linked"), true)).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("isn't the path that was checked"),
            "{refused}"
        );
        let followed = viewed(spec(dir.join("linked"), false)).unwrap();
        assert!(followed.entries.iter().any(|entry| entry.source == real));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn canonicalize_rejects_missing_paths() {
        // Mutant: canonicalize replaced with Ok(Default::default()).
        // A missing path must fail; an existing one must return its
        // canonical form (not empty).
        let err = canonicalize(
            Path::new("/nonexistent/hatchling-canonicalize-probe"),
            "probe",
        )
        .unwrap_err();
        assert!(matches!(err, Error::Spawn { .. }));
        assert!(err.to_string().starts_with("cannot canonicalize probe "));
        let ok = canonicalize(Path::new("/bin/true"), "probe").unwrap();
        assert!(ok.is_absolute());
        assert!(
            ok.as_os_str().len() > 1,
            "canonicalize must not return empty"
        );
    }

    #[test]
    fn shared_libraries_lists_ldd_dependencies() {
        // Mutants: shared_libraries replaced with Ok(vec![]), or the
        // vdso/absolute-path filters inverted. /bin/true is dynamic;
        // its libraries must be reported with absolute canonical
        // sources and relative targets.
        let libs = within_watchdog("shared_libraries", || {
            shared_libraries(Path::new("/bin/true"))
        })
        .unwrap();
        assert!(
            !libs.is_empty(),
            "shared_libraries must not return empty for a dynamic binary"
        );
        // Mutant: dedup `==` changed to `!=` (only push when a
        // *different* source already exists). /bin/true links two
        // distinct libraries; the mutant would return just the first.
        assert_eq!(
            libs.len(),
            2,
            "expected 2 distinct libraries for /bin/true, got {}",
            libs.len()
        );
        for lib in &libs {
            assert!(
                lib.source.is_absolute(),
                "library source must be absolute: {}",
                lib.source.display()
            );
            assert!(
                !lib.target.starts_with('/'),
                "library target must be relative: {}",
                lib.target
            );
            assert!(!lib.target.is_empty(), "library target must not be empty");
        }
        // No duplicates by source.
        let mut seen = HashSet::new();
        for lib in &libs {
            assert!(seen.insert(lib.source.clone()), "duplicate library source");
        }
    }

    #[test]
    fn shared_libraries_empty_for_static_or_missing() {
        // A nonexistent binary makes ldd fail -> fail-closed error
        // (not an empty vec masquerading as success).
        let result = within_watchdog("shared_libraries", || {
            shared_libraries(Path::new("/nonexistent/hatchling-ldd-probe"))
        });
        assert!(
            matches!(result, Err(Error::Spawn { .. })),
            "shared_libraries must fail for a missing binary"
        );
    }

    /// `ldd` is run from a fixed path, never one `PATH` names.
    #[test]
    fn ldd_is_found_at_a_fixed_path() {
        let found = ldd().unwrap();
        assert!(
            LDD.contains(&found.to_str().unwrap()),
            "{}",
            found.display()
        );
    }

    /// `ldd` runs as root only on what root alone could have changed;
    /// on a binary in a directory of another user's, as that user, and
    /// it still reads what it must. Not as root, as this process.
    #[test]
    fn ldd_runs_as_whoever_could_change_the_binary() {
        use std::os::unix::fs::PermissionsExt as _;
        let euid = hatchling_sys::euid();
        assert_eq!(ldd_identity(euid, Path::new("/bin/true")), None);
        let dir = std::env::temp_dir().join(format!("hatchling-ldd-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let binary = dir.join("true");
        std::fs::copy("/bin/true", &binary).unwrap();
        if hatchling_sys::euid() != 0 {
            // Not root: as this process, even on its own file.
            assert_eq!(ldd_identity(euid, &binary), None);
            // As root would see it: this user's own directory is theirs to
            // swap, so root runs ldd as them.
            let meta = std::fs::metadata(&binary).unwrap();
            let own = std::os::unix::fs::MetadataExt::gid(&meta);
            assert_eq!(ldd_identity(0, &binary), Some((euid, own)));
            std::fs::remove_dir_all(&dir).unwrap();
            return;
        }
        // Root's file, in another user's directory: that user's to swap.
        std::os::unix::fs::chown(&dir, Some(4242), Some(4343)).unwrap();
        assert_eq!(ldd_identity(euid, &binary), Some((4242, 4343)));
        // That user's file, in root's directory: that user's to rewrite.
        std::os::unix::fs::chown(&dir, Some(0), Some(0)).unwrap();
        std::os::unix::fs::chown(&binary, Some(4444), Some(4545)).unwrap();
        assert_eq!(ldd_identity(euid, &binary), Some((4444, 4545)));
        // And ldd, run as that user, still reads it and its libraries.
        let owned = binary.clone();
        let output = within_watchdog("ldd_output", move || ldd_output(&owned)).unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("=>"));
        // Root's own binary, 0700, in another user's directory: as that
        // user, ldd can't read it, which shows it isn't run as root.
        std::os::unix::fs::chown(&dir, Some(4242), Some(4343)).unwrap();
        std::os::unix::fs::chown(&binary, Some(0), Some(0)).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let output = within_watchdog("ldd_output", move || ldd_output(&binary)).unwrap();
        assert!(!output.status.success(), "{output:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Who could change a binary is read from each entry on its way, the
    /// binary first: another owner, or anything others may write that
    /// isn't a sticky directory (#688).
    #[test]
    fn who_could_change_a_binary_is_read_from_each_entry() {
        let root = |mode, dir| Entry {
            uid: 0,
            gid: 0,
            mode,
            dir,
            link: false,
        };
        let theirs = |entry: Entry| Entry {
            uid: 4242,
            gid: 4343,
            ..entry
        };
        // Root's alone, nobody else may write: as root.
        assert_eq!(
            changer([root(0o755, false), root(0o755, true), root(0o755, true)]),
            None
        );
        assert_eq!(changer([]), None);
        // The binary writable by its group, or by anyone.
        assert_eq!(changer([root(0o775, false)]), Some(NOBODY));
        assert_eq!(changer([root(0o757, false)]), Some(NOBODY));
        // A directory above it writable by its group (the issue's case), or
        // by anyone, without the sticky bit.
        assert_eq!(
            changer([root(0o755, false), root(0o775, true)]),
            Some(NOBODY)
        );
        assert_eq!(
            changer([root(0o755, false), root(0o777, true)]),
            Some(NOBODY)
        );
        // A sticky directory, as `/tmp`, lets nobody replace root's file.
        assert_eq!(changer([root(0o755, false), root(0o1777, true)]), None);
        // The sticky bit on a file isn't a sticky directory's.
        assert_eq!(changer([root(0o1777, false)]), Some(NOBODY));
        // A link's mode means nothing: only its owner counts.
        let link = Entry {
            link: true,
            ..root(0o777, false)
        };
        assert_eq!(changer([link]), None);
        assert_eq!(changer([theirs(link)]), Some((4242, 4343)));
        // The first entry that could be changed says who.
        assert_eq!(
            changer([theirs(root(0o755, false)), root(0o777, true)]),
            Some((4242, 4343))
        );
        assert_eq!(
            changer([root(0o775, false), theirs(root(0o755, true))]),
            Some(NOBODY)
        );
        assert_eq!(NOBODY, (65_534, 65_534));
    }

    /// `ldd` is given the two settings it needs, and nothing of the
    /// broker's own environment (#688).
    #[test]
    fn ldd_runs_with_a_clean_environment() {
        let mut command = Command::new("/usr/bin/env");
        let output = clean_env(&mut command)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        let mut lines: Vec<&str> = said.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["LC_ALL=C", "PATH=/usr/bin:/bin"]);
    }

    #[test]
    fn ldd_output_reports_the_tools_own_output() {
        let output = within_watchdog("ldd_output", || ldd_output(Path::new("/bin/true"))).unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("=>"));
    }

    #[test]
    fn layout_paths_are_named_from_the_root() {
        assert_eq!(in_root(PROGRAM), "agent");
        assert_eq!(in_root(ENDPOINT_DIR), "sock");
        assert_eq!(in_root("plain"), "plain");
    }

    #[test]
    fn a_tool_brings_every_library_it_needs_once() {
        // bash needs libraries /bin/true does not (libtinfo); each
        // is in the view, under its own target, exactly once.
        let scratch = Scratch::new("tool-libs");
        let (mut skill, _) = specs(&scratch);
        skill.tools = vec![crate::Tool {
            source: PathBuf::from("/bin/bash"),
            name: String::from("bin/bash"),
        }];
        let needs = within_watchdog("ldd bash", || {
            shared_libraries(&canonicalize(Path::new("/bin/bash"), "tool")?)
        })
        .unwrap();
        let view = within_watchdog("view", move || view(&skill)).unwrap();
        let runtime: Vec<&str> = view
            .entries
            .iter()
            .filter(|entry| entry.origin == Origin::Runtime)
            .map(|entry| entry.name.as_str())
            .collect();
        for lib in &needs {
            assert_eq!(
                runtime.iter().filter(|name| **name == lib.target).count(),
                1,
                "{} in {runtime:?}",
                lib.target
            );
        }
    }

    #[test]
    fn a_view_lists_endpoint_program_grants_then_runtime() {
        let scratch = Scratch::new("order");
        let (_, mut harness) = specs(&scratch);
        harness.endpoint = Some(Endpoint {
            socket: scratch.0.join("sock").join("broker.sock"),
            dir: scratch.0.join("sock"),
        });
        let view = within_watchdog("view", move || view(&harness)).unwrap();
        let origins: Vec<Origin> = view.entries.iter().map(|entry| entry.origin).collect();
        let runtime = origins.len() - 5;
        assert_eq!(
            origins.get(..5).unwrap(),
            [
                Origin::Endpoint,
                Origin::Program,
                Origin::Granted,
                Origin::Granted,
                Origin::Granted
            ]
        );
        assert_eq!(runtime, 2, "/bin/true links two libraries");
        let names: Vec<&str> = view
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            names.get(..5).unwrap(),
            ["sock", "agent", "skill", "work", "scratch"]
        );
        let canonical = |name: &str| std::fs::canonicalize(scratch.0.join(name)).unwrap();
        assert_eq!(view.entries.first().unwrap().source, canonical("sock"));
        assert_eq!(
            view.entries.get(1).unwrap().source,
            std::fs::canonicalize("/bin/true").unwrap()
        );
        for entry in &view.entries {
            let granted_writable = matches!(entry.name.as_str(), "work" | "scratch");
            assert_eq!(entry.writable, granted_writable, "{}", entry.name);
            let is_dir = matches!(entry.origin, Origin::Endpoint | Origin::Granted);
            assert_eq!(entry.dir, is_dir, "{}", entry.name);
        }
    }

    #[test]
    fn a_harness_cell_writes_only_its_work_tree_and_scratch() {
        let scratch = Scratch::new("plan");
        let (skill, harness) = specs(&scratch);
        let root = scratch.0.join("root");
        let plan = mount_plan(view(&harness).unwrap(), &root).unwrap();
        let writable: Vec<(&str, &Path)> = plan
            .binds()
            .iter()
            .filter(|bind| bind.writable)
            .map(|bind| (bind.target.as_str(), bind.source.as_path()))
            .collect();
        let work = std::fs::canonicalize(scratch.0.join("work")).unwrap();
        let tmp = std::fs::canonicalize(scratch.0.join("scratch")).unwrap();
        assert_eq!(
            writable,
            [("work", work.as_path()), ("scratch", tmp.as_path())]
        );
        assert!(
            plan.binds()
                .iter()
                .filter(|bind| bind.target == "work" || bind.target == "scratch")
                .all(|bind| bind.is_dir)
        );
        let targets = |plan: &MountPlan| -> Vec<String> {
            plan.binds()
                .iter()
                .map(|bind| bind.target.clone())
                .collect()
        };
        let skill_plan = mount_plan(view(&skill).unwrap(), &root).unwrap();
        assert!(
            skill_plan.binds().iter().all(|bind| !bind.writable),
            "no other cell writes anywhere"
        );
        assert!(
            !targets(&skill_plan).contains(&String::from("sock")),
            "a cell without an endpoint has no socket"
        );
        let mut expected = targets(&skill_plan);
        expected.push(String::from("work"));
        expected.push(String::from("scratch"));
        let mut got = targets(&plan);
        got.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            got, expected,
            "the harness cell adds exactly its two directories"
        );
        let mut missing = harness;
        if let Some(work) = missing.exposures.get_mut(1) {
            work.source = scratch.0.join("gone");
        }
        assert!(
            matches!(view(&missing), Err(Error::Spawn { reason }) if reason.starts_with("cannot canonicalize harness directory ")),
            "a missing work tree fails closed"
        );
    }

    #[test]
    fn a_mount_plan_binds_the_view_in_order_and_refuses_a_bad_one() {
        let scratch = Scratch::new("bind-order");
        let (skill, _) = specs(&scratch);
        let root = scratch.0.join("root");
        let skill_view = view(&skill).unwrap();
        let names: Vec<String> = skill_view
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        let plan = mount_plan(skill_view, &root).unwrap();
        let targets: Vec<String> = plan
            .binds()
            .iter()
            .map(|bind| bind.target.clone())
            .collect();
        assert_eq!(targets, names);
        // A target that climbs out of the root is refused by
        // hatchling-sys, and the refusal is the view's.
        let mut climbing = view(&skill).unwrap();
        if let Some(entry) = climbing.entries.first_mut() {
            entry.name = String::from("../escape");
        }
        assert!(matches!(mount_plan(climbing, &root), Err(Error::View(_))));
    }
}
