//! The broker's own file access, confined (WO-017, slice 4).
//!
//! Once its start is done, the broker holds itself, with Landlock, to
//! what it keeps and what it reads: its stores and state, its run
//! directories and socket directory to read and write; the system's
//! paths, its skills, its trust roots and the browser bundle to read;
//! nothing to run, since every program a cell needs is started by the
//! spawner. Without root the broker runs as its owner: a compromised
//! broker would otherwise read the whole of the owner's home. Root's
//! broker, run as `hatchling-broker`, is held the same way.
//!
//! A kernel without Landlock (before 5.13, or with it off) leaves the
//! broker unconfined, and the broker says so.

use std::path::{Path, PathBuf};

use hatchling_sys::landlock::{Access, Confinement};

use crate::browser_session::BrowserSettings;
use crate::harness::Harnesses;
use crate::{Config, Error, RedactionConfig};

/// The system's paths a broker reads: its configuration, libraries,
/// zone data, name service and resolver files, and its own process's.
const SYSTEM_READ: [&str; 8] = [
    "/etc",
    "/usr",
    "/lib",
    "/lib64",
    "/proc",
    "/sys",
    "/run",
    "/dev/urandom",
];

/// The paths the broker reads and writes: its stores and state (each
/// made first, if absent: a rule needs a path), its run directories'
/// temp directory, its socket directory, and `/dev/null`; and what tracing
/// left, once it's off, while it's still there to be removed.
fn writable(config: &Config, redaction: Option<&RedactionConfig>) -> Vec<PathBuf> {
    let mut paths = crate::broker_user::broker_dirs(config, redaction);
    paths.extend(crate::broker_user::state_dirs(config));
    paths.extend(crate::broker_user::state_files(config));
    paths.push(std::env::temp_dir());
    // With tracing off it's no store, so it's in none of those.
    paths.extend(crate::trace_store::still_left(config));
    paths.extend(config.socket.as_path().parent().map(Path::to_path_buf));
    paths.push(PathBuf::from("/dev/null"));
    paths
}

/// The paths the broker only reads, besides the system's: its skills,
/// their trust roots, the harnesses' project roots it copies a task's
/// files from, and the browser bundle it snapshots, its fonts and its
/// controller.
///
/// # Errors
///
/// As [`Harnesses::parse`] and [`BrowserSettings::parse`].
fn readable(config: &Config, get: impl Fn(&str) -> Option<String>) -> Result<Vec<PathBuf>, Error> {
    let mut paths: Vec<PathBuf> = SYSTEM_READ.iter().map(PathBuf::from).collect();
    paths.extend(
        [&config.skills.skills_dir, &config.skills.trust_roots_file]
            .into_iter()
            .filter(|path| !path.as_os_str().is_empty())
            .cloned(),
    );
    // A log an older broker left that couldn't be moved is still listed.
    paths.extend(crate::covered::left_beside(config));
    let harnesses = Harnesses::parse(config, &get)?;
    paths.extend(harnesses.roots().map(Path::to_path_buf));
    // What a harness run reads again before it starts (WO-019).
    paths.extend(harnesses.pinned_paths().map(Path::to_path_buf));
    if let Some(browser) = BrowserSettings::parse(&get)? {
        paths.push(browser.bundle().to_path_buf());
        paths.push(browser.controller().to_path_buf());
        paths.extend(browser.fonts().map(Path::to_path_buf));
    }
    Ok(paths)
}

/// How many threads this process has, as the kernel says.
fn threads() -> Option<usize> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("Threads:"))?
        .trim()
        .parse()
        .ok()
}

/// Holds this process, for good, to the broker's paths.
///
/// They are [`writable`] and [`readable`], the state among them made
/// first if absent. Call it once its start is done, while it has one
/// thread. A kernel without Landlock leaves it as it was, said in the
/// log. Whether it was held.
///
/// # Errors
///
/// [`Error::BrokerUser`] when a path can't be made or given, or the
/// kernel refuses the confinement it has, or the process has more than
/// one thread.
pub fn confine_broker(config: &Config, redaction: Option<&RedactionConfig>) -> Result<bool, Error> {
    let failed = |reason: String| Error::BrokerUser { reason };
    let writable = writable(config, redaction);
    let readable = readable(config, |key| crate::cell::env_value(std::env::var(key)))?;
    let Some(mut rules) = Confinement::new().map_err(|e| failed(e.to_string()))? else {
        tracing::warn!(
            "this kernel has no Landlock: the broker's file access is not confined, \
             and a compromised broker reaches every file its user can"
        );
        return Ok(false);
    };
    for dir in crate::broker_user::broker_dirs(config, redaction)
        .into_iter()
        .chain(crate::broker_user::state_dirs(config))
    {
        if std::fs::symlink_metadata(&dir).is_err() {
            hatchling_sys::create_private_dir(&dir)
                .map_err(|e| failed(format!("cannot make {}: {e}", dir.display())))?;
        }
    }
    for file in crate::broker_user::state_files(config) {
        hatchling_sys::hand_file_to(&file, hatchling_sys::euid())
            .map_err(|e| failed(format!("cannot make {}: {e}", file.display())))?;
    }
    for (paths, access) in [(&writable, Access::ReadWrite), (&readable, Access::Read)] {
        for path in paths {
            if out_of_reach(path) {
                tracing::warn!(
                    path = %path.display(),
                    "the broker's user can't reach this path: what needs it will fail"
                );
                continue;
            }
            rules
                .allow(path, access)
                .map_err(|e| failed(format!("cannot confine to {}: {e}", path.display())))?;
        }
    }
    // Landlock and no-new-privileges hold the thread that asks, and those
    // it starts after: one started before would go on unconfined.
    if threads() != Some(1) {
        return Err(failed(String::from(
            "it has more than one thread, and the others would go on unconfined",
        )));
    }
    rules
        .restrict_self()
        .map_err(|e| failed(format!("cannot confine itself: {e}")))?;
    tracing::info!("the broker's file access is confined to what it keeps and reads");
    Ok(true)
}

/// Whether this process may not even look at `path`, a directory above
/// it closed to its user: a root broker that has dropped to its own user
/// can't read a browser bundle in a home, for one.
fn out_of_reach(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatchling_sys::{ForkResult, child_exit_code, exit_child, fork};

    /// The broker writes its stores, its state, its temp and socket
    /// directories and `/dev/null`; it reads the system's paths, its
    /// skills, their trust roots and its browser bundle, and nothing else.
    #[test]
    fn the_broker_keeps_and_reads_its_own_paths_alone() {
        let mut config = crate::api_auth::tests::owner_config(None);
        config.artifacts.root = PathBuf::from("/srv/h/artifacts");
        config.memory.root = PathBuf::from("/srv/h/memory");
        config.scheduler.root = PathBuf::from("/srv/h/schedules");
        let written = writable(&config, None);
        for path in [
            "/srv/h/artifacts",
            "/srv/h/memory",
            "/srv/h/schedules",
            "/srv/h/schedules.runs",
            "/srv/h/schedules.owner",
            "/srv/h/schedules.activity",
            "/srv/h/schedules.activity.1",
            "/dev/null",
        ] {
            assert!(written.contains(&PathBuf::from(path)), "{path}");
        }
        assert!(written.contains(&std::env::temp_dir()));
        assert!(written.contains(&config.socket.as_path().parent().unwrap().to_path_buf()));
        assert!(
            !written.contains(&config.vault.root),
            "the vault is the keeper's"
        );
        config.skills.skills_dir = PathBuf::from("/srv/h/skills");
        config.skills.trust_roots_file = PathBuf::from("/etc/hatchling/roots");
        let read = readable(&config, |_| None).unwrap();
        for path in SYSTEM_READ
            .iter()
            .copied()
            .chain(["/srv/h/skills", "/etc/hatchling/roots"])
        {
            assert!(read.contains(&PathBuf::from(path)), "{path}");
        }
        assert!(!read.contains(&config.vault.root));
        config.skills.skills_dir = PathBuf::new();
        assert!(
            !readable(&config, |_| None)
                .unwrap()
                .contains(&PathBuf::new())
        );
        // A harness's project roots, which its tasks' files are copied from.
        let dir = crate::api_auth::tests::scratch("confine-roots");
        let (project, pinned) = (dir.0.join("project"), dir.0.join("harness"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(&pinned, b"stub harness").unwrap();
        let sha256 = hatchling_skill::CodeHash::of(b"stub harness").to_string();
        let mut config = crate::api_auth::tests::owner_config(None);
        // A log that couldn't be moved from beside the grants.
        config.web.grants = dir.0.join("sites");
        config.web.records = dir.0.join("schedules.owner");
        let left = dir.0.join("sites.covered");
        assert!(!readable(&config, |_| None).unwrap().contains(&left));
        std::fs::write(&left, b"").unwrap();
        assert!(readable(&config, |_| None).unwrap().contains(&left));
        std::fs::create_dir_all(dir.0.join("workspace")).unwrap();
        config.artifacts.workspace = Some(dir.0.join("workspace"));
        let vars = std::collections::HashMap::from([
            (
                "HATCHLING_HARNESS_CLAUDE_CODE",
                pinned.display().to_string(),
            ),
            ("HATCHLING_HARNESS_CLAUDE_CODE_SHA256", sha256),
            (
                "HATCHLING_HARNESS_ROOTS",
                format!("project={}", project.display()),
            ),
        ]);
        let read = readable(&config, |key| vars.get(key).cloned()).unwrap();
        assert!(read.contains(&project), "the project root");
        // And what a run reads again: the harness's binary, its tools.
        let tool = dir.0.join("tool");
        std::fs::write(&tool, b"a tool").unwrap();
        let mut vars = vars;
        vars.insert(
            "HATCHLING_HARNESS_CLAUDE_CODE_API",
            String::from("local:localhost:8443"),
        );
        vars.insert("HATCHLING_HARNESS_TOOLS", tool.display().to_string());
        let read = readable(&config, |key| vars.get(key).cloned()).unwrap();
        assert!(read.contains(&pinned), "the harness binary");
        assert!(read.contains(&tool), "its tool");
    }

    /// A path below a directory closed to this user is out of its reach;
    /// one it may look at, or that doesn't exist, isn't. (Root reaches
    /// every path.)
    #[test]
    fn a_path_below_a_closed_directory_is_out_of_reach() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::api_auth::tests::scratch("confine-reach");
        let closed = dir.0.join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("bundle"), b"b").unwrap();
        assert!(!out_of_reach(&closed.join("bundle")));
        assert!(!out_of_reach(&dir.0.join("absent")));
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let reached = !out_of_reach(&closed.join("bundle"));
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(reached, hatchling_sys::euid() == 0);
    }

    /// A broker with a second thread isn't confined, and says why: the
    /// other thread would go on unconfined. (In a child of one thread,
    /// which starts the second.)
    #[test]
    fn a_broker_with_another_thread_is_not_confined() {
        use std::time::Duration;
        assert!(threads().is_some_and(|threads| threads >= 1));
        if hatchling_sys::landlock::landlock_abi().is_none() {
            return;
        }
        let dir = crate::api_auth::tests::scratch("confine-threads");
        let mut config = crate::api_auth::tests::owner_config(None);
        let home = dir.0.join("home");
        config.artifacts.root = home.join("state").join("artifacts");
        config.scheduler.root = home.join("state").join("schedules");
        std::fs::create_dir_all(home.join("state")).unwrap();
        match fork().unwrap() {
            ForkResult::Parent { child } => {
                let status = child.wait_deadline(Duration::from_secs(10)).unwrap();
                assert_eq!(
                    child_exit_code(status),
                    0,
                    "1: confined anyway; 2: refused for another reason"
                );
            }
            ForkResult::Child => {
                let (_hold, held) = std::sync::mpsc::channel::<()>();
                let _other = std::thread::spawn(move || held.recv());
                match confine_broker(&config, None) {
                    Ok(_) => exit_child(1),
                    Err(error) if error.to_string().contains("more than one thread") => {
                        exit_child(0)
                    }
                    Err(_) => exit_child(2),
                }
            }
        }
    }

    /// What tracing left, once it's off, is in the broker's reach only while
    /// it's still there after its start: then it can be removed while it
    /// serves. (In a child, and outside the temp directory, which is always in
    /// reach.)
    #[test]
    fn what_tracing_left_can_still_be_removed_once_confined() {
        use std::time::Duration;
        let outside = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| !home.starts_with(std::env::temp_dir()) && home.is_dir());
        let Some(outside) = outside else {
            return;
        };
        let home = outside.join(format!(".hatchling-confine-left-{}", std::process::id()));
        let mut config = crate::api_auth::tests::owner_config(None);
        config.vault.root = home.join("vault");
        config.scheduler.root = home.join("schedules");
        let left = home.join("schedules.trace");
        let lists = |config: &Config| writable(config, None).contains(&left);
        assert!(!lists(&config), "nothing is there");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("body"), b"b").unwrap();
        config.scheduler.trace.clone_from(&left);
        let traced = writable(&config, None)
            .iter()
            .filter(|it| **it == left)
            .count();
        assert_eq!(traced, 1, "a store, listed once");
        config.scheduler.trace = PathBuf::new();
        assert!(lists(&config));
        let code = if hatchling_sys::landlock::landlock_abi().is_none() {
            0
        } else {
            let alone = crate::trace_store::alone();
            match fork().unwrap() {
                ForkResult::Parent { child } => {
                    drop(alone);
                    child_exit_code(child.wait_deadline(Duration::from_secs(10)).unwrap())
                }
                ForkResult::Child => {
                    drop(alone);
                    if !matches!(confine_broker(&config, None), Ok(true)) {
                        exit_child(1);
                    }
                    if crate::trace_store::remove_left(&config).is_err() {
                        exit_child(2);
                    }
                    if left.join("body").exists() {
                        exit_child(3);
                    }
                    exit_child(0);
                }
            }
        };
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(code, 0, "1: not confined; 2: refused; 3: still there");
    }

    /// Confined, the broker writes its stores, makes its state, and can't
    /// read a file of its user's beside them, nor run a program. (In a
    /// child: a confinement is for good.) Without Landlock it says so,
    /// and is left as it was.
    #[test]
    fn a_confined_broker_reaches_its_own_paths_and_nothing_of_its_users() {
        use std::time::Duration;
        let dir = crate::api_auth::tests::scratch("confine");
        let mut config = crate::api_auth::tests::owner_config(None);
        let home = dir.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("secret"), b"s").unwrap();
        config.artifacts.root = home.join("state").join("artifacts");
        config.scheduler.root = home.join("state").join("schedules");
        std::fs::create_dir_all(home.join("state")).unwrap();
        // The temp directory is the broker's: the user's file lives apart
        // from it, as a home does.
        let outside = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| !home.starts_with(std::env::temp_dir()) && home.is_dir());
        let probe = outside.map(|home| {
            let probe = home.join(format!(".hatchling-confine-probe-{}", std::process::id()));
            std::fs::write(&probe, b"p").unwrap();
            probe
        });
        if hatchling_sys::landlock::landlock_abi().is_none() {
            assert!(!confine_broker(&config, None).unwrap());
            if let Some(probe) = &probe {
                std::fs::remove_file(probe).unwrap();
            }
            return;
        }
        let in_temp =
            std::env::temp_dir().join(format!("hatchling-confine-temp-{}", std::process::id()));
        match fork().unwrap() {
            ForkResult::Parent { child } => {
                let status = child.wait_deadline(Duration::from_secs(10)).unwrap();
                let code = child_exit_code(status);
                if let Some(probe) = &probe {
                    std::fs::remove_file(probe).unwrap();
                }
                let _ = std::fs::remove_file(&in_temp);
                assert_eq!(
                    code, 0,
                    "1: not confined; 2: its state wasn't made; 3: can't write its store; \
                     4: read its user's file; 5: ran a program; 6: read beside its state;                      7: can't write its temp directory"
                );
            }
            ForkResult::Child => {
                if !matches!(confine_broker(&config, None), Ok(true)) {
                    exit_child(1);
                }
                let state = home.join("state");
                if !state.join("schedules.runs").is_dir()
                    || !state.join("schedules.activity").is_file()
                {
                    exit_child(2);
                }
                if std::fs::write(config.artifacts.root.join("build"), b"b").is_err() {
                    exit_child(3);
                }
                if probe
                    .as_ref()
                    .is_some_and(|probe| std::fs::read(probe).is_ok())
                {
                    exit_child(4);
                }
                if std::process::Command::new("/bin/true").status().is_ok() {
                    exit_child(5);
                }
                if std::fs::read(home.join("secret")).is_ok()
                    && !home.starts_with(std::env::temp_dir())
                {
                    exit_child(6);
                }
                if std::fs::write(&in_temp, b"t").is_err() {
                    exit_child(7);
                }
                exit_child(0);
            }
        }
    }
}
