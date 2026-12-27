//! An exclusive lock a process holds for its life (WO-012).
//!
//! A serving broker holds one beside its socket, so a second broker, or
//! `hatchling-broker clean`, can tell that one is serving: the kernel
//! lets the lock go when the process ends, however it ends, so a broker
//! killed with `SIGKILL` leaves none behind.

use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use rustix::fs::{FlockOperation, Mode, OFlags};

use crate::Error;

/// A lock held until dropped, or until the process ends.
#[derive(Debug)]
pub struct HeldLock(std::fs::File);

impl HeldLock {
    /// Holds `file` with other readers, as [`flock_shared`] does. Dropped,
    /// it's let go at once, also while a child just forked still has a copy
    /// of the file open.
    ///
    /// # Errors
    ///
    /// The error `flock` gives.
    pub fn shared(file: std::fs::File) -> io::Result<Self> {
        flock_shared(&file)?;
        Ok(Self(file))
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        // Closing the file lets the lock go too, but only once a child
        // that was forked meanwhile has closed its copy.
        let _ = rustix::fs::flock(&self.0, FlockOperation::Unlock);
    }
}

/// Holds `file`'s `flock` alone, waiting while another holds it: let go
/// when the file is closed.
///
/// # Errors
///
/// The error `flock` gives.
pub fn flock_exclusive(file: &std::fs::File) -> io::Result<()> {
    rustix::fs::flock(file, FlockOperation::LockExclusive)
        .map_err(|source| io::Error::from_raw_os_error(source.raw_os_error()))
}

/// Holds `file`'s `flock` with other readers, waiting while one holds it
/// alone ([`flock_exclusive`]): let go when the file is closed.
///
/// # Errors
///
/// The error `flock` gives.
pub fn flock_shared(file: &std::fs::File) -> io::Result<()> {
    rustix::fs::flock(file, FlockOperation::LockShared)
        .map_err(|source| io::Error::from_raw_os_error(source.raw_os_error()))
}

/// Takes the lock at `path` without waiting: `None` while another holds
/// it.
///
/// A new lock file is made `0600`; one already there must be a regular
/// file of this process's effective user, and is opened without following
/// a symlink.
///
/// # Errors
///
/// Returns [`Error::Lock`] if the file can't be opened or made, if it
/// isn't a regular file of this user, or if locking fails otherwise.
pub fn try_lock(path: &Path) -> Result<Option<HeldLock>, Error> {
    let failed = |operation: &'static str| {
        move |source: rustix::io::Errno| Error::Lock {
            operation,
            source: io::Error::from_raw_os_error(source.raw_os_error()),
        }
    };
    let fd = rustix::fs::open(
        path,
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )
    .map_err(failed("open the lock"))?;
    let file = std::fs::File::from(fd);
    let metadata = file.metadata().map_err(|source| Error::Lock {
        operation: "stat the lock",
        source,
    })?;
    if !metadata.file_type().is_file() || metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Lock {
            operation: "check the lock",
            source: io::Error::new(
                io::ErrorKind::PermissionDenied,
                "it isn't a file of this user",
            ),
        });
    }
    match rustix::fs::flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(HeldLock(file))),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(source) => Err(failed("take the lock")(source)),
    }
}

/// Holds a shared lock on the directory at `path`, opened without
/// following a symlink, until dropped: a mark that the directory is in
/// use, which [`in_use`] sees from another process.
///
/// # Errors
///
/// Returns [`Error::Lock`] if `path` isn't a directory itself, or if the
/// lock can't be taken.
pub fn hold_dir(path: &Path) -> Result<HeldLock, Error> {
    let failed = |operation: &'static str| {
        move |source: rustix::io::Errno| Error::Lock {
            operation,
            source: io::Error::from_raw_os_error(source.raw_os_error()),
        }
    };
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(failed("open the directory"))?;
    let file = std::fs::File::from(fd);
    rustix::fs::flock(&file, FlockOperation::NonBlockingLockShared)
        .map_err(failed("hold the directory"))?;
    Ok(HeldLock(file))
}

/// Claims the directory at `path` for this process alone, until dropped.
///
/// `None` if a process holds it ([`hold_dir`]), or it can't be opened as
/// a directory itself (a symlink isn't followed), or locked. Held while
/// it is removed, no one can take it meanwhile.
#[must_use]
pub fn claim_dir(path: &Path) -> Option<HeldLock> {
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let file = std::fs::File::from(fd);
    rustix::fs::flock(&file, FlockOperation::NonBlockingLockExclusive)
        .ok()
        .map(|()| HeldLock(file))
}

/// Whether a process holds the directory at `path` ([`hold_dir`]), or it
/// can't be told: one that can't be opened as a directory itself, or
/// locked, counts as in use.
#[must_use]
pub fn in_use(path: &Path) -> bool {
    claim_dir(path).is_none()
}

/// The processes that hold a `flock` on the file or directory at `path`,
/// a symlink not followed: none when no one does, or it can't be told.
///
/// Each is a process with the lock on a file it has open, as the kernel
/// says in `/proc/<pid>/fdinfo`. That's every holder, a child that kept
/// the file across a `fork` too, where the kernel's table of locks names
/// only the process that took it, which may have ended. For saying who is
/// in the way, never for deciding: a holder can let go, or a new one take
/// it, the moment after it's read.
#[must_use]
pub fn flock_holders(path: &Path) -> Vec<u32> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Vec::new();
    };
    let file = lock_file_key(meta.dev(), meta.ino());
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut holders: Vec<u32> = processes
        .filter_map(Result::ok)
        .filter_map(|process| {
            let pid: u32 = process.file_name().to_str()?.parse().ok()?;
            let open = std::fs::read_dir(process.path().join("fdinfo")).ok()?;
            open.filter_map(Result::ok)
                .any(|fd| {
                    std::fs::read_to_string(fd.path()).is_ok_and(|info| {
                        info.lines()
                            .filter_map(|line| line.strip_prefix("lock:"))
                            .any(|lock| is_flock_on(lock, &file))
                    })
                })
                .then_some(pid)
        })
        .collect();
    holders.sort_unstable();
    holders
}

/// How the kernel writes the file `dev`, `ino` in a lock's line: the
/// device's major and minor in hex, then the inode.
fn lock_file_key(dev: u64, ino: u64) -> String {
    format!(
        "{:02x}:{:02x}:{ino}",
        rustix::fs::major(dev),
        rustix::fs::minor(dev)
    )
}

/// Whether `lock`, a line as the kernel writes one (`1: FLOCK  ADVISORY
/// WRITE 7192 08:01:1234 0 EOF`), is a `flock` held on `file`. One
/// waiting for it (`1: -> FLOCK ...`) isn't, nor is a lock of another
/// kind.
fn is_flock_on(lock: &str, file: &str) -> bool {
    let fields: Vec<&str> = lock.split_whitespace().collect();
    matches!(fields.as_slice(), [_, "FLOCK", _, _, _, at, ..] if *at == file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `free` comes true within two seconds. A test that spawns a
    /// process, beside this one, forks a child holding a copy of every file
    /// this one has open until it runs its program, and a lock is let go
    /// only when the last copy closes.
    fn soon(free: impl Fn() -> bool) -> bool {
        (0..200).any(|_| {
            free() || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        })
    }

    /// A file held alone keeps out every other holder; held shared, only
    /// one that would hold it alone.
    #[test]
    fn a_file_is_held_alone_or_shared() {
        let dir = std::env::temp_dir().join(format!("hatchling-flock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("log");
        std::fs::write(&path, b"").unwrap();
        let open = || std::fs::File::open(&path).unwrap();
        let free = |operation| rustix::fs::flock(open(), operation).is_ok();
        let alone = open();
        flock_exclusive(&alone).unwrap();
        assert!(!free(FlockOperation::NonBlockingLockShared), "held alone");
        drop(alone);
        let shared = open();
        flock_shared(&shared).unwrap();
        assert!(
            soon(|| free(FlockOperation::NonBlockingLockShared)),
            "shared with readers"
        );
        assert!(!free(FlockOperation::NonBlockingLockExclusive), "not alone");
        drop(shared);
        assert!(
            soon(|| free(FlockOperation::NonBlockingLockExclusive)),
            "let go"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A child holds a copy of every file its parent has open until it runs
    /// its program: a lock that's dropped is let go all the same.
    #[test]
    fn a_dropped_lock_is_let_go_while_a_copy_is_open() {
        let dir = std::env::temp_dir().join(format!("hatchling-copied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for plain in [true, false] {
            let held = if plain {
                HeldLock::shared(std::fs::File::open(&dir).unwrap()).unwrap()
            } else {
                hold_dir(&dir).unwrap()
            };
            let copy = held.0.try_clone().unwrap();
            assert!(in_use(&dir), "held");
            drop(held);
            assert!(!in_use(&dir), "let go");
            drop(copy);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_held_directory_is_in_use_until_let_go() {
        let dir = std::env::temp_dir().join(format!("hatchling-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        let root = dir.join("root");
        assert!(!in_use(&root), "no one holds it");
        let held = hold_dir(&root).unwrap();
        let another = hold_dir(&root).unwrap();
        assert!(in_use(&root), "held");
        drop(held);
        assert!(in_use(&root), "still held by another");
        drop(another);
        assert!(!in_use(&root), "let go");
        // A claim keeps everyone else out until it is dropped.
        let claimed = claim_dir(&root).unwrap();
        assert!(claim_dir(&root).is_none() && in_use(&root));
        assert!(hold_dir(&root).is_err(), "no one holds it meanwhile");
        drop(claimed);
        assert!(claim_dir(&root).is_some());
        assert!(claim_dir(&dir.join("missing")).is_none());
        // What can't be told counts as in use; a symlink is never followed.
        std::os::unix::fs::symlink(&root, dir.join("link")).unwrap();
        assert!(in_use(&dir.join("link")) && in_use(&dir.join("missing")));
        assert!(matches!(
            hold_dir(&dir.join("link")),
            Err(Error::Lock {
                operation: "open the directory",
                ..
            })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The kernel's table names who holds a directory's claim, and no one
    /// once it's let go (#930).
    #[test]
    fn the_holder_of_a_claim_is_named_until_it_lets_go() {
        let dir = std::env::temp_dir().join(format!("hatchling-holders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        let root = dir.join("root");
        assert!(flock_holders(&root).is_empty(), "no one holds it");
        let claimed = claim_dir(&root).unwrap();
        assert_eq!(flock_holders(&root), vec![std::process::id()]);
        assert!(flock_holders(&dir).is_empty(), "only the directory held");
        drop(claimed);
        assert!(flock_holders(&root).is_empty(), "let go");
        assert!(flock_holders(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only a `flock` on that file is held: not one waiting for it, a
    /// lock of another kind, or the same inode on another device.
    #[test]
    fn only_a_flock_on_that_file_is_held() {
        let file = lock_file_key(rustix::fs::makedev(8, 1), 1234);
        assert_eq!(file, "08:01:1234");
        assert_eq!(
            lock_file_key(rustix::fs::makedev(0xfd, 0x1a), 1234),
            "fd:1a:1234",
            "the device in hex"
        );
        for held in [
            "1: FLOCK  ADVISORY  WRITE 7192 08:01:1234 0 EOF",
            "\t5: FLOCK  ADVISORY  READ 7192 08:01:1234 0 EOF",
        ] {
            assert!(is_flock_on(held, &file), "{held}");
        }
        for not in [
            "1: -> FLOCK  ADVISORY  WRITE 7300 08:01:1234 0 EOF",
            "2: POSIX  ADVISORY  WRITE 7400 08:01:1234 0 EOF",
            "2: OFDLCK  ADVISORY  WRITE -1 08:01:1234 0 EOF",
            "3: FLOCK  ADVISORY  READ 7500 08:02:1234 0 EOF",
            "4: FLOCK  ADVISORY  WRITE 7600 08:01:12345 0 EOF",
            "",
        ] {
            assert!(!is_flock_on(not, &file), "{not}");
        }
    }

    /// A lock another process holds is named by that process, and by a
    /// child that kept it across a fork, not only by the one that took
    /// it: `flock(1)` takes it and runs `sleep` holding it.
    #[test]
    fn every_process_holding_a_lock_is_named() {
        use std::os::unix::process::CommandExt as _;
        let dir = std::env::temp_dir().join(format!("hatchling-held-by-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // In a process group of its own: only that group is ever killed,
        // never a pid `flock_holders` named. Broken, it could name any
        // process holding a lock, the test runner among them.
        let mut taker = std::process::Command::new("flock")
            .arg("-x")
            .arg(&dir)
            .args(["sleep", "30"])
            .process_group(0)
            .spawn()
            .expect("flock(1), from util-linux");
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let holders = loop {
            let holders = flock_holders(&dir);
            if holders.len() >= 2 || std::time::Instant::now() > until {
                break holders;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        // flock and its sleep, and nothing else.
        let group = rustix::process::Pid::from_raw(i32::try_from(taker.id()).unwrap()).unwrap();
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Kill);
        let _ = taker.wait();
        assert!(holders.contains(&taker.id()), "{holders:?}");
        assert_eq!(holders.len(), 2, "flock and its sleep: {holders:?}");
        assert!(!holders.contains(&std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_holder_at_a_time_and_none_after_it_lets_go() {
        let dir = std::env::temp_dir().join(format!("hatchling-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("broker.sock.lock");
        let held = try_lock(&path).unwrap().unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().mode() & 0o777,
            0o600,
            "made owner-only"
        );
        assert!(try_lock(&path).unwrap().is_none(), "held: none for another");
        drop(held);
        assert!(try_lock(&path).unwrap().is_some(), "let go: free again");
        // A symlink is never followed, and a directory is no lock.
        let elsewhere = dir.join("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, dir.join("link.lock")).unwrap();
        assert!(matches!(
            try_lock(&dir.join("link.lock")),
            Err(Error::Lock {
                operation: "open the lock",
                ..
            })
        ));
        assert!(!elsewhere.exists(), "never followed");
        std::fs::create_dir(dir.join("dir.lock")).unwrap();
        assert!(try_lock(&dir.join("dir.lock")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
