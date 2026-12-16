//! Removing a disposable directory tree, and nothing outside it (WO-012).
//!
//! The broker removes its own leftovers, a dead cell's staging directory
//! or a killed run's directory, as its own user: root, for a root broker,
//! in directories others may write to. So nothing here resolves a path
//! twice. Each directory is opened from its parent's handle without
//! following a symlink, and each entry is unlinked through the handle it
//! was read from:
//!
//! - a symlink is removed, never followed;
//! - a directory on another mount (a bind mount included, by its mount
//!   id) is never entered, and stays with everything above it;
//! - a directory the caller keeps, by its device and inode (a state
//!   directory), is left whole, with everything above it;
//! - a directory swapped for another between being looked at and opened
//!   is left alone;
//! - no directory is entered that the walk is already in, or above: by
//!   its identity, apart from the `.` and `..` names skipped, so the walk
//!   can't climb out of the tree even if one of the two checks fails;
//! - the tree must be this process's user's (or, in [`remove_dir_tree_of`],
//!   the one user named), and only that user's directories are entered:
//!   one another user owns, renamed into the tree, is left whole, so a
//!   root broker can't be steered into deleting what that user couldn't.

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsFd, AsRawFd as _, OwnedFd};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, ResolveFlags, StatxFlags};

use crate::Error;

/// How deep [`remove_tree`] goes; anything below is kept.
pub const MAX_DEPTH: usize = 64;

/// How long to let [`empty_tree`] work on a tree a cell wrote. It chose how
/// much is in it, so a walk ends whatever it left; the next goes on from
/// there.
pub const EMPTY_LIMIT: Duration = Duration::from_secs(40);

/// How many entries [`chown_tree`] changes before it gives up: a tree a
/// cell grew can't hold the walk for ever.
pub const MAX_CHOWN_ENTRIES: u64 = 1 << 20;

/// How a directory is opened: itself, never a symlink to one.
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// How an entry is opened to be changed: itself (never a symlink's
/// target), with no permission needed on it.
const PATH_FLAGS: OFlags = OFlags::PATH.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// [`PATH_FLAGS`], for what must be a directory.
const PATH_DIR_FLAGS: OFlags = PATH_FLAGS.union(OFlags::DIRECTORY);

/// How a path beneath a base is resolved: never out of it, nor through a
/// link.
const BENEATH: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_MAGICLINKS);

/// A directory's identity: its device and inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirId {
    /// The device, as `stat` gives it.
    pub dev: u64,
    /// The inode.
    pub ino: u64,
}

impl DirId {
    /// The directory at `path`, reached as a configured state directory
    /// is, symlinks followed; `None` if no directory is there.
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        rustix::fs::stat(path)
            .ok()
            .filter(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::Directory)
            .map(|stat| Self {
                dev: stat.st_dev,
                ino: stat.st_ino,
            })
    }
}

/// What [`remove_tree`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    /// The whole tree is gone.
    Whole,
    /// Some of it is kept: a directory kept by the caller, a mount, a
    /// tree too deep, or an entry that couldn't be removed; and every
    /// directory above it. The rest is gone.
    Partly,
}

/// An [`Error::Removal`] for `operation`, from a rustix error.
fn failed(operation: &'static str) -> impl Fn(rustix::io::Errno) -> Error {
    move |source| Error::Removal {
        operation,
        source: io::Error::from_raw_os_error(source.raw_os_error()),
    }
}

/// What one look at an entry finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    /// A directory itself (not a symlink to one).
    directory: bool,
    /// A regular file itself.
    regular: bool,
    /// Its permission bits, set-id bits included.
    mode: u32,
    /// Its identity.
    id: DirId,
    /// Its mount's id, when the kernel gives one; else its device.
    mount: u64,
    /// Its owner.
    uid: u32,
    /// How many names it has.
    links: u32,
}

/// What a walk keeps to: its mount, the directories it leaves whole, and
/// the one user whose directories it enters.
#[derive(Debug, Clone, Copy)]
struct Walk<'a> {
    mount: u64,
    keep: &'a [DirId],
    owner: u32,
}

/// What [`look`] asks of an entry. Joined by `union`: `|` on these
/// disjoint bits would leave `^` an equivalent mutant.
const LOOKED_AT: StatxFlags = StatxFlags::TYPE
    .union(StatxFlags::MODE)
    .union(StatxFlags::INO)
    .union(StatxFlags::MNT_ID)
    .union(StatxFlags::UID)
    .union(StatxFlags::NLINK);

/// Looks at `name` in `dir` (or at `dir` itself, for an empty name),
/// following no symlink.
fn look(dir: impl AsFd, name: &CStr) -> Result<Look, rustix::io::Errno> {
    let flags = if name.is_empty() {
        AtFlags::EMPTY_PATH | AtFlags::SYMLINK_NOFOLLOW
    } else {
        AtFlags::SYMLINK_NOFOLLOW
    };
    let stat = rustix::fs::statx(dir, name, flags, LOOKED_AT)?;
    let dev = rustix::fs::makedev(stat.stx_dev_major, stat.stx_dev_minor);
    let mount = if StatxFlags::from_bits_retain(stat.stx_mask).contains(StatxFlags::MNT_ID) {
        stat.stx_mnt_id
    } else {
        dev
    };
    let kind = FileType::from_raw_mode(u32::from(stat.stx_mode));
    Ok(Look {
        directory: kind == FileType::Directory,
        regular: kind == FileType::RegularFile,
        mode: u32::from(stat.stx_mode) & 0o7777,
        id: DirId {
            dev,
            ino: stat.stx_ino,
        },
        mount,
        uid: stat.stx_uid,
        links: stat.stx_nlink,
    })
}

/// Removes the directory `name` in `root`, and everything in it but what
/// it keeps (see the module docs). `keep` names the directories to leave
/// whole.
///
/// # Errors
///
/// Returns [`Error::Removal`] if `name` isn't one plain name (`.`, `..`
/// and a path are refused), if `root` can't be opened as a directory, if
/// `name` isn't a directory itself (a symlink to one included), if it is
/// on another mount than `root`, or if it isn't this process's user's;
/// nothing is removed then.
pub fn remove_tree(root: &Path, name: &OsStr, keep: &[DirId]) -> Result<Removed, Error> {
    remove_tree_of(root, name, keep, rustix::process::geteuid().as_raw())
}

/// [`remove_tree`], for a tree of `owner`'s: the one user whose directories
/// are entered.
fn remove_tree_of(root: &Path, name: &OsStr, keep: &[DirId], owner: u32) -> Result<Removed, Error> {
    let bytes = name.as_encoded_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(Error::Removal {
            operation: "name the tree",
            source: io::Error::new(io::ErrorKind::InvalidInput, "not one plain name"),
        });
    }
    let parent =
        rustix::fs::open(root, DIR_FLAGS, Mode::empty()).map_err(failed("open the root"))?;
    let base = look(&parent, c"").map_err(failed("look at the root"))?;
    let name = CString::new(name.as_encoded_bytes()).map_err(|_| Error::Removal {
        operation: "name the tree",
        source: io::Error::new(io::ErrorKind::InvalidInput, "a NUL in its name"),
    })?;
    let top = rustix::fs::openat(&parent, &name, DIR_FLAGS, Mode::empty())
        .map_err(failed("open the tree"))?;
    let found = look(&top, c"").map_err(failed("look at the tree"))?;
    if found.mount != base.mount {
        return Err(Error::Removal {
            operation: "enter the tree",
            source: io::Error::new(io::ErrorKind::PermissionDenied, "it is another mount"),
        });
    }
    if found.uid != owner {
        return Err(Error::Removal {
            operation: "enter the tree",
            source: io::Error::new(io::ErrorKind::PermissionDenied, "it isn't that user's"),
        });
    }
    if keep.contains(&found.id) {
        return Ok(Removed::Partly);
    }
    let walk = Walk {
        mount: base.mount,
        keep,
        owner,
    };
    let whole = empty(&top, walk, &[base.id, found.id]);
    drop(top);
    if whole && rustix::fs::unlinkat(&parent, &name, AtFlags::REMOVEDIR).is_ok() {
        Ok(Removed::Whole)
    } else {
        Ok(Removed::Partly)
    }
}

/// Removes the directory at `path` through [`remove_tree`], keeping
/// nothing.
///
/// For a disposable directory its caller made, such as a cell's staging
/// or a run's directory. Its parent is the root, so a mount in it (should
/// one ever show through) is never entered, and nothing outside it goes
/// (WO-024).
///
/// # Errors
///
/// As [`remove_tree`]; and [`Error::Removal`] if `path` has no parent and
/// final name.
pub fn remove_dir_tree(path: &Path) -> Result<Removed, Error> {
    remove_dir_tree_of(path, rustix::process::geteuid().as_raw())
}

/// [`remove_dir_tree`], for a tree `owner` owns.
///
/// For root clearing a store a service user owns: there every directory is
/// that user's, and the walk keeps to all that [`remove_tree`] does, with
/// `owner` as the one user. The caller says why `owner` is one whose trees
/// go. The tree's owner is checked here, on what was opened, whatever the
/// caller saw when it looked.
///
/// # Errors
///
/// As [`remove_dir_tree`], with `owner` for this process's user.
pub fn remove_dir_tree_of(path: &Path, owner: u32) -> Result<Removed, Error> {
    let (Some(root), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::Removal {
            operation: "name the tree",
            source: io::Error::new(io::ErrorKind::InvalidInput, "no parent and name"),
        });
    };
    remove_tree_of(root, name, &[], owner)
}

/// Empties the directory at `path` of everything a cell left in it, however
/// deep; whether it is empty after. The directory itself stays.
///
/// For a tree whose walks a cell's nesting or ownership stopped
/// ([`chown_tree`], [`remove_tree`]): the directories of any of `owners`
/// are entered, made passable first. One deeper than [`MAX_DEPTH`] is
/// moved to the top and removed from there, so no handle or stack grows
/// with the nesting. It follows no link, leaves mounts and other users'
/// directories whole, and only names go: a file's other names stay. After
/// `limit` it stops, what's left staying for another walk, but never before
/// it has dealt with something. The cell must be gone.
///
/// # Errors
///
/// [`Error::Removal`] if `path` isn't a directory itself, is a mount of its
/// own, or isn't one of `owners`'.
pub fn empty_tree(path: &Path, owners: &[u32], limit: Duration) -> Result<Removed, Error> {
    let top =
        rustix::fs::open(path, PATH_DIR_FLAGS, Mode::empty()).map_err(failed("open the tree"))?;
    empty_open_tree(&top, owners, limit)
}

/// [`empty_tree`] for the directory `rel`, a relative path beneath `base`,
/// opened as [`chown_tree_beneath`] opens it.
///
/// # Errors
///
/// As [`empty_tree`], and [`Error::Removal`] if `base` can't be opened, or
/// `rel` isn't a directory beneath it reached without a link.
pub fn empty_tree_beneath(
    base: &Path,
    rel: &Path,
    owners: &[u32],
    limit: Duration,
) -> Result<Removed, Error> {
    let base =
        rustix::fs::open(base, PATH_DIR_FLAGS, Mode::empty()).map_err(failed("open the base"))?;
    let top = rustix::fs::openat2(&base, rel, PATH_DIR_FLAGS, Mode::empty(), BENEATH)
        .map_err(failed("open the tree beneath its base"))?;
    empty_open_tree(&top, owners, limit)
}

/// [`empty_tree`] for the tree whose top `root` is open, for at most
/// `limit`.
fn empty_open_tree(root: &OwnedFd, owners: &[u32], limit: Duration) -> Result<Removed, Error> {
    let found = look(root, c"").map_err(failed("look at the tree"))?;
    if !owners.contains(&found.uid) {
        return Err(Error::Removal {
            operation: "enter the tree",
            source: io::Error::new(io::ErrorKind::PermissionDenied, "it isn't those users'"),
        });
    }
    let parent = rustix::fs::openat(root, c"..", PATH_DIR_FLAGS, Mode::empty())
        .map_err(failed("open the tree's parent"))?;
    let base = look(&parent, c"").map_err(failed("look at the tree's parent"))?;
    if found.mount != base.mount {
        return Err(Error::Removal {
            operation: "enter the tree",
            source: io::Error::new(io::ErrorKind::CrossesDevices, "it is a mount of its own"),
        });
    }
    let top = passable(root, found).map_err(failed("open the tree"))?;
    let mut lift = Lift {
        top: &top,
        owners,
        mount: found.mount,
        moved: 0,
        started: Instant::now(),
        limit,
    };
    // A pass moves up what it couldn't reach, for the next to remove. One
    // that moves nothing has done all that can be, and one out of time
    // leaves the rest, what it moved at least.
    loop {
        let before = lift.moved;
        let whole = lift.empty(&top, &[base.id, found.id]);
        if lift.moved == before {
            return Ok(if whole {
                Removed::Whole
            } else {
                Removed::Partly
            });
        }
        if lift.late() {
            return Ok(Removed::Partly);
        }
    }
}

/// The directory open at `dir`, which was `seen`, open to be read, its
/// owner's read, write and search bits set first: a cell may have left it
/// without them.
fn passable(dir: &OwnedFd, seen: Look) -> Result<OwnedFd, rustix::io::Errno> {
    chmod_handle(dir, seen.mode | 0o700)?;
    rustix::fs::openat(dir, c".", DIR_FLAGS, Mode::empty())
}

/// An [`empty_tree`] walk: the tree's top, whose directories it enters, its
/// mount, how many directories it has moved to the top, and how long it has.
struct Lift<'a> {
    top: &'a OwnedFd,
    owners: &'a [u32],
    mount: u64,
    moved: u64,
    started: Instant,
    limit: Duration,
}

impl Lift<'_> {
    /// Whether its time is up.
    fn late(&self) -> bool {
        self.started.elapsed() >= self.limit
    }

    /// Removes everything in `dir` that it may; whether all of it is gone,
    /// from here or moved to the top. `above` is as for [`empty`].
    ///
    /// The directory is read once, from its start to its end, as each name
    /// is dealt with: no list grows with how many a cell made, and what
    /// can't go is looked at once, not again for each batch that can.
    fn empty(&mut self, dir: &OwnedFd, above: &[DirId]) -> bool {
        let Ok(entries) = rustix::fs::Dir::read_from(dir) else {
            return false;
        };
        let mut whole = true;
        for found in entries {
            let Ok(entry) = found else {
                return false;
            };
            let name = entry.file_name();
            if name != c"." && name != c".." {
                // Every entry is tried, whatever came before it, and one
                // before the time is looked at: each walk gets on.
                whole &= self.remove(dir, name, above);
                if self.late() {
                    return false;
                }
            }
        }
        whole
    }

    /// Removes `name` in `dir`, as [`Self::empty`] does its contents.
    fn remove(&mut self, dir: &OwnedFd, name: &CStr, above: &[DirId]) -> bool {
        let Ok(seen) = look(dir, name) else {
            return false;
        };
        if !seen.directory {
            return rustix::fs::unlinkat(dir, name, AtFlags::empty()).is_ok();
        }
        if above.contains(&seen.id) || seen.mount != self.mount || !self.owners.contains(&seen.uid)
        {
            return false;
        }
        let Ok(found) = rustix::fs::openat(dir, name, PATH_DIR_FLAGS, Mode::empty()) else {
            return false;
        };
        if look(&found, c"").map(|opened| opened.id) != Ok(seen.id) {
            return false;
        }
        let Ok(sub) = passable(&found, seen) else {
            return false;
        };
        drop(found);
        if above.len() >= MAX_DEPTH {
            return self.raise(dir, name);
        }
        let deeper: Vec<DirId> = above.iter().copied().chain([seen.id]).collect();
        let whole = self.empty(&sub, &deeper);
        whole && rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR).is_ok()
    }

    /// Moves the directory `name` in `dir` to the tree's top, by a name
    /// nothing there has; whether it did.
    fn raise(&mut self, dir: &OwnedFd, name: &CStr) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let Ok(lifted) = CString::new(format!(".lifted-{now}-{}", self.moved)) else {
            return false;
        };
        let moved = rustix::fs::renameat_with(
            dir,
            name,
            self.top,
            lifted.as_c_str(),
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .is_ok();
        self.moved += u64::from(moved);
        moved
    }
}

/// The names in the directory open at `dir`, but itself and its parent.
fn names_in(dir: &OwnedFd) -> Result<Vec<CString>, rustix::io::Errno> {
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != c"." && name != c".." {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// An [`Error::Ownership`] for `operation`, from a rustix error.
fn changing(operation: &'static str) -> impl Fn(rustix::io::Errno) -> Error {
    move |source| Error::Ownership {
        operation,
        source: io::Error::from_raw_os_error(source.raw_os_error()),
    }
}

/// An [`Error::Ownership`] for `operation` that no system call reported.
fn refused(operation: &'static str, why: &str) -> Error {
    Error::Ownership {
        operation,
        source: io::Error::new(io::ErrorKind::PermissionDenied, why.to_owned()),
    }
}

/// Gives the directory `path`, and everything in it, to `uid` and `gid`.
///
/// Returns how many entries it changed. WO-014 uses it for a harness
/// cell's work tree, handed to the cell's ids, and taken back after its
/// cell is gone. Nothing is followed. A symlink is changed itself. Each directory is
/// opened without following a symlink, checked to be the one looked at,
/// and changed through that handle, then walked; it also gets its owner's
/// read, write and search bits, so its new owner can always go through
/// it, whatever its last owner left. A regular file loses its set-user-ID
/// and set-group-ID bits (the kernel clears them on a change of owner;
/// this checks). A file with more than one name (a hard link) is left as
/// it is: another of its names may be outside the tree, and where a user
/// may link to others' files (`fs.protected_hardlinks=0`), a cell's link
/// would have the change made to a host file.
///
/// # Errors
///
/// [`Error::Ownership`] if `path` isn't a directory itself, or any entry
/// can't be changed, is on another mount (by its mount id), is a
/// directory the walk is already in, or lies deeper than [`MAX_DEPTH`],
/// or the tree holds more than [`MAX_CHOWN_ENTRIES`] entries. The tree
/// may then be partly changed: the caller treats it as unusable.
pub fn chown_tree(path: &Path, uid: u32, gid: u32) -> Result<u64, Error> {
    chown_tree_within(path, uid, gid, Budget::of(MAX_CHOWN_ENTRIES))
}

/// [`chown_tree`] for the directory `rel`, a relative path beneath
/// `base`.
///
/// It is opened without leaving `base` or following a link on the way
/// (`openat2`, `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`). A process that
/// may rename what is below `base` can't point the change anywhere else
/// (WO-017: the spawner changing a harness's trees in the broker's run
/// directories).
///
/// # Errors
///
/// As [`chown_tree`], and [`Error::Ownership`] if `base` can't be opened,
/// or `rel` isn't a directory beneath it reached without a link.
pub fn chown_tree_beneath(base: &Path, rel: &Path, uid: u32, gid: u32) -> Result<u64, Error> {
    let base =
        rustix::fs::open(base, PATH_DIR_FLAGS, Mode::empty()).map_err(changing("open the base"))?;
    let root = rustix::fs::openat2(&base, rel, PATH_DIR_FLAGS, Mode::empty(), BENEATH)
        .map_err(changing("open the tree beneath its base"))?;
    chown_open_tree(&root, uid, gid, Budget::of(MAX_CHOWN_ENTRIES))
}

/// [`chown_tree`], changing at most `budget`'s entries.
fn chown_tree_within(path: &Path, uid: u32, gid: u32, budget: Budget) -> Result<u64, Error> {
    let root =
        rustix::fs::open(path, PATH_DIR_FLAGS, Mode::empty()).map_err(changing("open the tree"))?;
    chown_open_tree(&root, uid, gid, budget)
}

/// [`chown_tree`] for the tree whose top `root` is open.
fn chown_open_tree(root: &OwnedFd, uid: u32, gid: u32, mut budget: Budget) -> Result<u64, Error> {
    let top = look(root, c"").map_err(changing("look at the tree"))?;
    let above = start_above(root, top)?;
    change_dir(root, top, uid, gid, &mut budget)?;
    let readable = rustix::fs::openat(root, c".", DIR_FLAGS, Mode::empty())
        .map_err(changing("open the tree"))?;
    chown_entries(&readable, top.mount, uid, gid, &above, &mut budget)?;
    Ok(budget.used)
}

/// What a walk from `root` (which was `top`) starts "above": the root's
/// parent and the root, as for `remove_tree`. A `..` the name check let
/// through is then refused by its identity too, so the walk can't climb
/// out of the tree even if one check fails.
///
/// # Errors
///
/// [`Error::Ownership`] if the parent can't be looked at.
fn start_above(root: &OwnedFd, top: Look) -> Result<Vec<DirId>, Error> {
    let parent = rustix::fs::openat(root, c"..", PATH_DIR_FLAGS, Mode::empty())
        .map_err(changing("open the tree's parent"))?;
    let base = look(&parent, c"").map_err(changing("look at the tree's parent"))?;
    Ok(vec![base.id, top.id])
}

/// Sets the mode of the file open at `handle`, an `O_PATH` handle
/// included, through `/proc/self/fd`: that names exactly the open file,
/// so no path is resolved again (`fchmod` refuses an `O_PATH` handle, and
/// `fchmodat2`'s empty path is newer than the oldest kernel supported).
fn chmod_handle(handle: &OwnedFd, mode: u32) -> rustix::io::Result<()> {
    rustix::fs::chmod(
        format!("/proc/self/fd/{}", handle.as_raw_fd()),
        Mode::from_raw_mode(mode),
    )
}

/// How many entries a walk has changed, and may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Budget {
    used: u64,
    max: u64,
}

impl Budget {
    /// None used, at most `max`.
    const fn of(max: u64) -> Self {
        Self { used: 0, max }
    }

    /// Counts one more entry.
    ///
    /// # Errors
    ///
    /// [`Error::Ownership`] once that is more than its `max`.
    fn take(&mut self) -> Result<(), Error> {
        self.used += 1;
        if self.used > self.max {
            return Err(refused("change the tree", "it holds too many entries"));
        }
        Ok(())
    }
}

/// Gives the directory open at `dir`, which was `seen`, to `uid` and
/// `gid`, with its owner's read, write and search bits; counts it.
fn change_dir(
    dir: &OwnedFd,
    seen: Look,
    uid: u32,
    gid: u32,
    budget: &mut Budget,
) -> Result<(), Error> {
    budget.take()?;
    let (owner, group) = crate::ownership::ids(uid, gid);
    rustix::fs::chownat(dir, c"", Some(owner), Some(group), AtFlags::EMPTY_PATH)
        .map_err(changing("chown a directory"))?;
    chmod_handle(dir, seen.mode | 0o700).map_err(changing("chmod a directory"))
}

/// Gives everything in `dir` to `uid` and `gid`, as [`chown_tree`] does.
/// `above` is every directory the walk is in, from the root down to `dir`.
fn chown_entries(
    dir: &OwnedFd,
    mount: u64,
    uid: u32,
    gid: u32,
    above: &[DirId],
    budget: &mut Budget,
) -> Result<(), Error> {
    let entries = rustix::fs::Dir::read_from(dir).map_err(changing("read a directory"))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(changing("read a directory"))?;
        let name = entry.file_name();
        if name != c"." && name != c".." {
            names.push(name.to_owned());
        }
    }
    for name in &names {
        let seen = look(dir, name).map_err(changing("look at an entry"))?;
        if !seen.directory && seen.links > 1 {
            continue;
        }
        if !seen.directory {
            budget.take()?;
            let (owner, group) = crate::ownership::ids(uid, gid);
            rustix::fs::chownat(
                dir,
                name.as_c_str(),
                Some(owner),
                Some(group),
                AtFlags::SYMLINK_NOFOLLOW,
            )
            .map_err(changing("chown an entry"))?;
            if seen.regular {
                strip_set_ids(dir, name, seen)?;
            }
            continue;
        }
        if above.contains(&seen.id) {
            return Err(refused("change the tree", "a directory is inside itself"));
        }
        if seen.mount != mount {
            return Err(refused(
                "change the tree",
                "a directory is on another mount",
            ));
        }
        if above.len() > MAX_DEPTH {
            return Err(refused("change the tree", "it is too deep"));
        }
        let sub = rustix::fs::openat(dir, name.as_c_str(), PATH_DIR_FLAGS, Mode::empty())
            .map_err(changing("open a directory"))?;
        if look(&sub, c"").map(|opened| opened.id) != Ok(seen.id) {
            return Err(refused(
                "change the tree",
                "a directory changed under the walk",
            ));
        }
        change_dir(&sub, seen, uid, gid, budget)?;
        // Searchable by its new owner now, whatever its last left.
        let readable = rustix::fs::openat(&sub, c".", DIR_FLAGS, Mode::empty())
            .map_err(changing("open a directory"))?;
        let deeper: Vec<DirId> = above.iter().copied().chain([seen.id]).collect();
        chown_entries(&readable, mount, uid, gid, &deeper, budget)?;
    }
    Ok(())
}

/// Clears the set-user-ID and set-group-ID bits of the regular file
/// `name` in `dir` if its change of owner left any, through a handle
/// opened without following a symlink and checked to be that file.
fn strip_set_ids(dir: &OwnedFd, name: &CStr, seen: Look) -> Result<(), Error> {
    let now = look(dir, name).map_err(changing("look at an entry"))?;
    if now.mode & 0o6000 == 0 {
        return Ok(());
    }
    let file = rustix::fs::openat(dir, name, PATH_FLAGS, Mode::empty())
        .map_err(changing("open a file"))?;
    if look(&file, c"").map(|opened| opened.id) != Ok(seen.id) {
        return Err(refused("change the tree", "a file changed under the walk"));
    }
    chmod_handle(&file, now.mode & !0o6000).map_err(changing("chmod a file"))
}

/// Removes what it may of everything in `dir`, as `walk` keeps to;
/// whether all of it is gone. `above` is every directory the walk is in,
/// from the root down to `dir`.
fn empty(dir: &OwnedFd, walk: Walk<'_>, above: &[DirId]) -> bool {
    let Ok(names) = names_in(dir) else {
        return false;
    };
    // Every entry is tried, whatever came before it.
    let mut whole = true;
    for name in &names {
        whole &= remove_entry(dir, name, walk, above);
    }
    whole
}

/// Removes `name` in `dir`, a directory with what it may of its
/// contents; whether it is gone. `above` is as for [`empty`]: a directory
/// in it (`.`, `..`, or any path back up) is never entered.
fn remove_entry(dir: &OwnedFd, name: &CStr, walk: Walk<'_>, above: &[DirId]) -> bool {
    let Ok(seen) = look(dir, name) else {
        return false;
    };
    if !seen.directory {
        return rustix::fs::unlinkat(dir, name, AtFlags::empty()).is_ok();
    }
    if above.contains(&seen.id) {
        return false;
    }
    if seen.mount != walk.mount || walk.keep.contains(&seen.id) || above.len() > MAX_DEPTH {
        return false;
    }
    if seen.uid != walk.owner {
        return false;
    }
    let Ok(sub) = rustix::fs::openat(dir, name, DIR_FLAGS, Mode::empty()) else {
        return false;
    };
    if look(&sub, c"").map(|opened| opened.id) != Ok(seen.id) {
        return false;
    }
    let deeper: Vec<DirId> = above.iter().copied().chain([seen.id]).collect();
    let whole = empty(&sub, walk, &deeper);
    drop(sub);
    whole && rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR).is_ok()
}

#[cfg(test)]
mod tests {
    /// A tree beneath its base is changed through what was opened there;
    /// one reached through a link, or out of the base, or named
    /// absolutely, is refused before anything changes.
    #[test]
    fn a_tree_beneath_its_base_is_changed_and_nothing_reached_otherwise() {
        let base = std::env::temp_dir().join(format!("hatchling-beneath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("run/work/sub")).unwrap();
        std::fs::write(base.join("run/work/sub/file"), b"f").unwrap();
        // A relative link, which stays beneath the base: only refusing every
        // link refuses it.
        symlink("run", base.join("link")).unwrap();
        let (uid, gid) = (crate::euid(), crate::egid());
        let changed = chown_tree_beneath(&base, Path::new("run/work"), uid, gid).unwrap();
        assert_eq!(changed, 3, "work, sub and file");
        for refused in ["link/work", "run/../../etc", "/etc", "run/work/sub/file"] {
            assert!(
                chown_tree_beneath(&base, Path::new(refused), uid, gid).is_err(),
                "{refused}"
            );
        }
        assert!(chown_tree_beneath(&base.join("absent"), Path::new("run"), uid, gid).is_err());
        // What was opened is what is changed, wherever its path now leads.
        let opened = rustix::fs::open(base.join("run"), PATH_DIR_FLAGS, Mode::empty()).unwrap();
        std::fs::rename(base.join("run"), base.join("moved")).unwrap();
        assert_eq!(
            chown_open_tree(&opened, uid, gid, Budget::of(MAX_CHOWN_ENTRIES)).unwrap(),
            4,
            "run, work, sub and file"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::*;

    /// A scratch directory, gone when dropped.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("hatchling-tree-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        std::fs::create_dir_all(dir.join("outside").join("dir")).unwrap();
        std::fs::write(dir.join("outside").join("file"), b"keep me").unwrap();
        std::fs::write(dir.join("outside").join("dir").join("inner"), b"me too").unwrap();
        Scratch(dir)
    }

    /// A tree with files, nested directories, and symlinks out of it.
    fn plant(tree: &Path, outside: &Path) {
        std::fs::create_dir_all(tree.join("a").join("b")).unwrap();
        std::fs::write(tree.join("file"), b"x").unwrap();
        std::fs::write(tree.join("a").join("b").join("deep"), b"y").unwrap();
        symlink(outside.join("file"), tree.join("to-file")).unwrap();
        symlink(outside.join("dir"), tree.join("a").join("to-dir")).unwrap();
        symlink("/nonexistent", tree.join("dangling")).unwrap();
    }

    #[test]
    fn a_directory_goes_by_its_path_and_nothing_outside_it() {
        let dir = scratch("by-path");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        let tree = root.join("tree");
        plant(&tree, &outside);
        assert!(matches!(remove_dir_tree(&tree), Ok(Removed::Whole)));
        assert!(!tree.exists() && root.exists() && intact(&outside));
        assert!(remove_dir_tree(Path::new("/")).is_err(), "no parent");
        assert!(remove_dir_tree(&root.join("missing")).is_err());
        // A tree another user owns is refused before anything in it goes;
        // named as its owner's, it goes.
        let me = rustix::process::geteuid().as_raw();
        let theirs = root.join("theirs");
        plant(&theirs, &outside);
        assert!(remove_dir_tree_of(&theirs, me.wrapping_add(1)).is_err());
        assert!(theirs.join("a").join("b").join("deep").exists());
        assert!(matches!(
            remove_dir_tree_of(&theirs, me),
            Ok(Removed::Whole)
        ));
        assert!(!theirs.exists() && intact(&outside));
        // Bounded like the walk it goes through: a tree deeper than
        // MAX_DEPTH is removed only partly.
        let deep = root.join("deep");
        std::fs::create_dir_all(deeper_than_the_walk(&deep)).unwrap();
        assert!(matches!(remove_dir_tree(&deep), Ok(Removed::Partly)));
        assert!(deep.exists());
    }

    /// A path `MAX_DEPTH + 2` directories below `top`.
    fn deeper_than_the_walk(top: &Path) -> PathBuf {
        (0..MAX_DEPTH + 2).fold(top.to_path_buf(), |path, _| path.join("d"))
    }

    fn intact(outside: &Path) -> bool {
        std::fs::read(outside.join("file")).is_ok_and(|bytes| bytes == b"keep me")
            && std::fs::read(outside.join("dir").join("inner"))
                .is_ok_and(|bytes| bytes == b"me too")
    }

    #[test]
    fn a_look_sees_what_is_there_and_an_entry_goes_unless_kept() {
        let dir = scratch("look");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("file"), b"f").unwrap();
        symlink(outside.join("dir"), root.join("link")).unwrap();
        let handle = rustix::fs::open(&root, DIR_FLAGS, Mode::empty()).unwrap();
        let this = look(&handle, c"").unwrap();
        let sub = look(&handle, c"sub").unwrap();
        assert!(this.directory && sub.directory);
        assert_eq!(sub.id, DirId::of(&root.join("sub")).unwrap());
        assert_eq!(sub.mount, this.mount, "one mount");
        assert!(!look(&handle, c"file").unwrap().directory);
        assert!(
            !look(&handle, c"link").unwrap().directory,
            "a symlink, not its target"
        );
        assert!(look(&handle, c"missing").is_err());
        // A kept directory stays; a file or a symlink goes, its target kept.
        let here = [this.id];
        let owner = rustix::process::geteuid().as_raw();
        assert_eq!(this.uid, owner);
        let walk = |keep: &'static [DirId]| Walk {
            mount: this.mount,
            keep,
            owner,
        };
        let kept = Walk {
            keep: &[sub.id][..],
            ..walk(&[])
        };
        assert!(!remove_entry(&handle, c"sub", kept, &here));
        assert!(root.join("sub").exists());
        // `.` and `..` are never entered, even asked for by name: by their
        // identity, the walk is in them.
        let parent = DirId::of(&dir.0).unwrap();
        assert!(!remove_entry(&handle, c".", walk(&[]), &[parent, this.id]));
        assert!(!remove_entry(&handle, c"..", walk(&[]), &[parent, this.id]));
        assert!(root.join("file").exists() && root.join("sub").exists());
        assert!(intact(&outside), "nothing above the tree goes");
        assert!(remove_entry(&handle, c"file", walk(&[]), &here));
        assert!(remove_entry(&handle, c"link", walk(&[]), &here));
        assert!(!root.join("file").exists() && intact(&outside));
        let deep = vec![parent; MAX_DEPTH + 1];
        assert!(!remove_entry(&handle, c"sub", walk(&[]), &deep), "too deep");
        assert!(
            !remove_entry(
                &handle,
                c"sub",
                Walk {
                    mount: this.mount + 1,
                    ..walk(&[])
                },
                &here
            ),
            "another mount"
        );
        let stranger = Walk {
            owner: owner.wrapping_add(1),
            ..walk(&[])
        };
        assert!(
            !remove_entry(&handle, c"sub", stranger, &here),
            "another user's"
        );
        assert!(root.join("sub").exists());
        assert!(remove_entry(&handle, c"sub", walk(&[]), &here));
        assert!(!root.join("sub").exists());
        assert!(!remove_entry(&handle, c"missing", walk(&[]), &here));
    }

    #[test]
    fn a_tree_goes_whole_and_its_symlinks_take_nothing_with_them() {
        let dir = scratch("whole");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        plant(&root.join("tree"), &outside);
        assert_eq!(
            remove_tree(&root, OsStr::new("tree"), &[]).unwrap(),
            Removed::Whole
        );
        assert!(!root.join("tree").exists());
        assert!(intact(&outside));
        assert_eq!(MAX_DEPTH, 64);
    }

    #[test]
    fn a_kept_directory_stays_whole_with_everything_above_it() {
        let dir = scratch("keep");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        let tree = root.join("tree");
        plant(&tree, &outside);
        let state = tree.join("a").join("vault");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("secret"), b"s").unwrap();
        let keep = [DirId::of(&state).unwrap()];
        assert_eq!(
            remove_tree(&root, OsStr::new("tree"), &keep).unwrap(),
            Removed::Partly
        );
        assert_eq!(std::fs::read(state.join("secret")).unwrap(), b"s");
        assert!(!tree.join("file").exists() && !tree.join("a").join("b").exists());
        assert!(intact(&outside));
        // Kept at the top: nothing is touched.
        let other = root.join("other");
        plant(&other, &outside);
        let kept = [DirId::of(&other).unwrap()];
        assert_eq!(
            remove_tree(&root, OsStr::new("other"), &kept).unwrap(),
            Removed::Partly
        );
        assert!(other.join("file").exists());
    }

    #[test]
    fn a_symlinked_tree_or_root_is_refused_and_nothing_goes() {
        let dir = scratch("link");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        symlink(&outside, root.join("tree")).unwrap();
        assert!(matches!(
            remove_tree(&root, OsStr::new("tree"), &[]),
            Err(Error::Removal {
                operation: "open the tree",
                ..
            })
        ));
        symlink(&root, dir.0.join("root-link")).unwrap();
        plant(&root.join("real"), &outside);
        assert!(matches!(
            remove_tree(&dir.0.join("root-link"), OsStr::new("real"), &[]),
            Err(Error::Removal {
                operation: "open the root",
                ..
            })
        ));
        assert!(root.join("real").join("file").exists());
        assert!(matches!(
            remove_tree(&root, OsStr::new("missing"), &[]),
            Err(Error::Removal { .. })
        ));
        assert!(matches!(
            remove_tree(&root, OsStr::new("a\0b"), &[]),
            Err(Error::Removal {
                operation: "name the tree",
                ..
            })
        ));
        for name in ["", ".", "..", "a/b", "../outside"] {
            assert!(
                matches!(
                    remove_tree(&root, OsStr::new(name), &[]),
                    Err(Error::Removal {
                        operation: "name the tree",
                        ..
                    })
                ),
                "{name:?}"
            );
        }
        assert!(intact(&outside));
    }

    #[test]
    fn a_tree_too_deep_keeps_what_lies_below_its_bound() {
        let dir = scratch("deep");
        let root = dir.0.join("root");
        let mut deepest = root.join("tree");
        for _ in 0..=MAX_DEPTH {
            deepest.push("d");
        }
        std::fs::create_dir_all(&deepest).unwrap();
        std::fs::write(deepest.join("bottom"), b"z").unwrap();
        assert_eq!(
            remove_tree(&root, OsStr::new("tree"), &[]).unwrap(),
            Removed::Partly
        );
        assert!(deepest.join("bottom").exists());
        // One level less goes whole.
        let shallow_dir = scratch("shallow");
        let shallow = shallow_dir.0.join("root");
        let mut last = shallow.join("tree");
        for _ in 1..MAX_DEPTH {
            last.push("d");
        }
        std::fs::create_dir_all(&last).unwrap();
        std::fs::write(last.join("bottom"), b"z").unwrap();
        assert_eq!(
            remove_tree(&shallow, OsStr::new("tree"), &[]).unwrap(),
            Removed::Whole
        );
    }

    /// Everything a cell left goes, however deep, whatever it did to its
    /// directories' permissions; a link's target and the top itself stay.
    #[test]
    fn a_tree_is_emptied_however_deep_it_goes() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("emptied");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        // Three passes' worth, made as a cell makes it: from inside, so no
        // path is too long.
        let tree = root.join("tree");
        std::fs::create_dir(&tree).unwrap();
        let mut at = rustix::fs::open(&tree, DIR_FLAGS, Mode::empty()).unwrap();
        for level in 0..MAX_DEPTH * 2 + 9 {
            for name in [c"d", c"beside"] {
                rustix::fs::mkdirat(&at, name, Mode::from_raw_mode(0o700)).unwrap();
            }
            rustix::fs::symlinkat(&outside, &at, c"link").unwrap();
            if level == 3 {
                let shut = Mode::from_raw_mode(0);
                rustix::fs::chmodat(&at, c"beside", shut, AtFlags::empty()).unwrap();
            }
            at = rustix::fs::openat(&at, c"d", DIR_FLAGS, Mode::empty()).unwrap();
        }
        drop(at);
        std::fs::write(tree.join("file"), b"").unwrap();
        std::fs::set_permissions(&tree, std::fs::Permissions::from_mode(0o500)).unwrap();
        let me = crate::euid();
        symlink(&tree, root.join("to-tree")).unwrap();
        for refused in ["../root/tree", "../outside", "to-tree", "missing"] {
            let beneath = empty_tree_beneath(&root, Path::new(refused), &[me], EMPTY_LIMIT);
            assert!(beneath.is_err(), "{refused}");
        }
        assert!(tree.join("file").exists());
        let emptied = empty_tree_beneath(&root, Path::new("tree"), &[me], EMPTY_LIMIT).unwrap();
        assert_eq!(emptied, Removed::Whole);
        assert_eq!(std::fs::read_dir(&tree).unwrap().count(), 0);
        assert!(intact(&outside));
    }

    /// However many names a directory has, they all go, in the one pass a
    /// tree that isn't deep gets.
    #[test]
    fn a_tree_of_many_names_is_emptied_whole() {
        let dir = scratch("emptied-wide");
        let root = dir.0.join("root");
        for file in 0..3000 {
            std::fs::write(root.join(format!("f{file}")), b"").unwrap();
        }
        assert_eq!(
            empty_tree(&root, &[crate::euid()], EMPTY_LIMIT).unwrap(),
            Removed::Whole
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    /// A walk out of time stops, having dealt with something, and says the
    /// tree isn't empty, what it moved to the top included; another goes on
    /// from there.
    #[test]
    fn a_walk_out_of_time_stops_and_another_goes_on() {
        assert_eq!(EMPTY_LIMIT, Duration::from_secs(40));
        let dir = scratch("emptied-late");
        let root = dir.0.join("root");
        let me = [crate::euid()];
        let left = || std::fs::read_dir(&root).unwrap().count();
        for file in ["a", "b", "c"] {
            std::fs::write(root.join(file), b"").unwrap();
        }
        let stopped = empty_tree(&root, &me, Duration::ZERO).unwrap();
        assert_eq!((stopped, left()), (Removed::Partly, 2));
        let done = empty_tree(&root, &me, EMPTY_LIMIT).unwrap();
        assert_eq!((done, left()), (Removed::Whole, 0));
        // One pass of a chain too deep for it, and no more.
        std::fs::create_dir_all(deeper_than_the_walk(&deeper_than_the_walk(&root))).unwrap();
        let stopped = empty_tree(&root, &me, Duration::ZERO).unwrap();
        assert_eq!((stopped, left()), (Removed::Partly, 2));
        let done = empty_tree(&root, &me, EMPTY_LIMIT).unwrap();
        assert_eq!((done, left()), (Removed::Whole, 0));
    }

    /// A tree of no named owner's is refused whole, and a link to one is
    /// never emptied through.
    #[test]
    fn only_a_named_owners_tree_is_emptied() {
        let dir = scratch("not-theirs");
        let root = dir.0.join("root");
        std::fs::write(root.join("file"), b"f").unwrap();
        let me = crate::euid();
        assert!(empty_tree(&root, &[me.wrapping_add(1)], EMPTY_LIMIT).is_err());
        assert!(empty_tree(&root, &[], EMPTY_LIMIT).is_err());
        symlink(&root, dir.0.join("link")).unwrap();
        assert!(empty_tree(&dir.0.join("link"), &[me], EMPTY_LIMIT).is_err());
        assert!(root.join("file").exists());
        assert_eq!(
            empty_tree(&root, &[7, me], EMPTY_LIMIT).unwrap(),
            Removed::Whole
        );
        assert!(root.exists() && !root.join("file").exists());
    }

    #[test]
    fn a_mount_in_the_tree_is_never_entered() {
        // In a child with its own user and mount namespaces: a directory
        // from outside the tree, bind-mounted into it (the same device,
        // another mount), and the tree bind-mounted at its own root (a
        // mount at the top).
        use crate::process::{ForkResult, child_exit_code, exit_child, fork};
        use std::time::Duration;

        let dir = scratch("mount");
        let (root, outside) = (dir.0.join("root"), dir.0.join("outside"));
        let child = match fork().unwrap() {
            ForkResult::Parent { child } => child,
            ForkResult::Child => {
                crate::mounts::tests::enter_private_mount_namespace();
                let tree = root.join("tree");
                plant(&tree, &outside);
                let bound = tree.join("a").join("bound");
                if std::fs::create_dir(&bound).is_err() {
                    exit_child(99);
                }
                let bind = |source: &Path, target: &Path| {
                    let (Ok(source), Ok(target)) = (
                        CString::new(source.as_os_str().as_encoded_bytes()),
                        CString::new(target.as_os_str().as_encoded_bytes()),
                    ) else {
                        exit_child(99)
                    };
                    // SAFETY: a bind mount in this child's own mount
                    // namespace, from two valid C strings.
                    unsafe {
                        libc::mount(
                            source.as_ptr(),
                            target.as_ptr(),
                            std::ptr::null(),
                            libc::MS_BIND,
                            std::ptr::null(),
                        )
                    }
                };
                if bind(&outside.join("dir"), &bound) != 0 {
                    exit_child(99);
                }
                if !matches!(
                    remove_tree(&root, OsStr::new("tree"), &[]),
                    Ok(Removed::Partly)
                ) {
                    exit_child(2);
                }
                if !intact(&outside) || tree.join("file").exists() {
                    exit_child(3);
                }
                // Emptied, all but the mounts goes, however many names, and
                // whichever is read first: one was made before the files,
                // and one after.
                for file in 0..3000 {
                    if std::fs::write(tree.join(format!("f{file}")), b"").is_err() {
                        exit_child(99);
                    }
                }
                let after = tree.join("after");
                if std::fs::create_dir(&after).is_err() || bind(&outside.join("dir"), &after) != 0 {
                    exit_child(99);
                }
                if !matches!(
                    empty_tree(&tree, &[crate::euid()], EMPTY_LIMIT),
                    Ok(Removed::Partly)
                ) {
                    exit_child(5);
                }
                if !intact(&outside)
                    || !bound.join("inner").exists()
                    || !after.join("inner").exists()
                    || !std::fs::read_dir(&tree).is_ok_and(|left| left.count() == 2)
                {
                    exit_child(6);
                }
                let top = root.join("mounted");
                if std::fs::create_dir(&top).is_err() || bind(&outside, &top) != 0 {
                    exit_child(99);
                }
                if !matches!(
                    remove_tree(&root, OsStr::new("mounted"), &[]),
                    Err(Error::Removal {
                        operation: "enter the tree",
                        ..
                    })
                ) || !intact(&outside)
                {
                    exit_child(4);
                }
                // Nor is a mount emptied when it's the tree itself.
                let me = [crate::euid()];
                if empty_tree(&top, &me, EMPTY_LIMIT).is_ok()
                    || empty_tree_beneath(&root, Path::new("mounted"), &me, EMPTY_LIMIT).is_ok()
                    || !intact(&outside)
                {
                    exit_child(7);
                }
                exit_child(0);
            }
        };
        let status = child.wait_deadline(Duration::from_secs(30)).unwrap();
        let code = child_exit_code(status);
        if code == 99 {
            let required = std::env::var("HATCHLING_REQUIRE_CELL").is_ok_and(|v| v == "1");
            assert!(
                !required,
                "HATCHLING_REQUIRE_CELL=1 but namespaces are unavailable: refusing to skip"
            );
            return;
        }
        assert_eq!(code, 0, "the mounts must be left, and the rest removed");
        assert!(intact(&outside));
    }

    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// The whole tree changes, through no symlink, and its directories
    /// end up searchable by their new owner: here this process's own
    /// ids, so only the modes show it (the helper's ids, in its own
    /// namespace, are tested in `subid`).
    #[test]
    fn a_tree_changes_owner_whole_and_follows_nothing() {
        let scratch = scratch("chown");
        let root = scratch.0.join("root");
        let outside = scratch.0.join("outside");
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        std::fs::write(root.join("a").join("b").join("file"), b"x").unwrap();
        // Set-group-ID without group execute: a change of owner leaves it
        // (the kernel clears it only with group execute), the walk doesn't.
        std::fs::write(root.join("setgid"), b"x").unwrap();
        set_mode(&root.join("setgid"), 0o2644);
        symlink(&outside, root.join("out")).unwrap();
        set_mode(&outside, 0o500);
        set_mode(&root.join("a").join("b"), 0o000);
        set_mode(&root.join("a"), 0o500);
        // The root's parent: a walk that climbed out would make it its
        // owner's to search and write.
        set_mode(&scratch.0, 0o555);
        let (uid, gid) = (crate::process::euid(), crate::process::egid());
        let changed = chown_tree(&root, uid, gid);
        let parent_mode = mode(&scratch.0);
        set_mode(&scratch.0, 0o755);
        set_mode(&outside, 0o700);
        assert_eq!(parent_mode, 0o555, "nothing above the root is changed");
        assert_eq!(changed.unwrap(), 6, "root, a, a/b, a/b/file, setgid, out");
        assert_eq!(mode(&root.join("a")), 0o700);
        assert_eq!(mode(&root.join("a").join("b")), 0o700);
        assert_eq!(mode(&root.join("setgid")) & 0o6000, 0, "set-id bits go");
        assert!(std::fs::read(root.join("a").join("b").join("file")).is_ok());
        // The symlink's target is outside: never followed.
        set_mode(&outside, 0o500);
        assert!(chown_tree(&root, uid, gid).is_ok());
        assert_eq!(mode(&outside), 0o500, "the symlink's target is left alone");
        set_mode(&outside, 0o700);
    }

    /// A file with another name is left as it is: the other may be
    /// outside the tree. Here it is, set-group-ID, and keeps the bit the
    /// walk takes from a file of the tree's own.
    #[test]
    fn a_file_with_another_name_is_left_as_it_is() {
        let scratch = scratch("chown-linked");
        let root = scratch.0.join("root");
        let outside = scratch.0.join("outside-file");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&outside, b"the host's").unwrap();
        set_mode(&outside, 0o2644);
        std::fs::hard_link(&outside, root.join("linked")).unwrap();
        std::fs::write(root.join("own"), b"x").unwrap();
        set_mode(&root.join("own"), 0o2644);
        let (uid, gid) = (crate::process::euid(), crate::process::egid());
        assert_eq!(chown_tree(&root, uid, gid).unwrap(), 2, "root and own");
        assert_eq!(mode(&outside), 0o2644, "the linked file is left as it is");
        assert_eq!(
            mode(&root.join("own")) & 0o6000,
            0,
            "the tree's own loses it"
        );
    }

    /// The walk's own steps, one by one, on this process's own ids.
    #[test]
    fn each_step_of_the_walk_changes_what_it_names() {
        let refusal = changing("chown an entry")(rustix::io::Errno::ACCESS);
        assert!(
            matches!(&refusal, Error::Ownership { operation: "chown an entry", source }
                if source.raw_os_error() == Some(libc::EACCES)),
            "{refusal:?}"
        );
        let scratch = scratch("steps");
        let root = scratch.0.join("root");
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join("dir").join("file"), b"x").unwrap();
        std::fs::write(root.join("setgid"), b"x").unwrap();
        set_mode(&root.join("setgid"), 0o2644);
        set_mode(&root, 0o500);
        let (uid, gid) = (crate::process::euid(), crate::process::egid());
        let handle = rustix::fs::open(&root, DIR_FLAGS, Mode::empty()).unwrap();
        let seen = look(&handle, c"").unwrap();
        let mut budget = Budget::of(10);
        change_dir(&handle, seen, uid, gid, &mut budget).unwrap();
        assert_eq!(mode(&root), 0o700, "searchable by its owner");
        assert_eq!(budget.used, 1);
        chmod_handle(&handle, 0o750).unwrap();
        assert_eq!(mode(&root), 0o750, "through the handle");
        chmod_handle(&handle, 0o700).unwrap();
        let setgid = look(&handle, c"setgid").unwrap();
        strip_set_ids(&handle, c"setgid", setgid).unwrap();
        assert_eq!(mode(&root.join("setgid")), 0o644, "set-id bits gone");
        chown_entries(&handle, seen.mount, uid, gid, &[seen.id], &mut budget).unwrap();
        assert_eq!(budget.used, 4, "the root, then dir, its file and setgid");
    }

    #[test]
    fn a_walk_starts_above_its_root_and_the_roots_parent() {
        let scratch = scratch("chown-start");
        let root = scratch.0.join("root");
        let handle = rustix::fs::open(&root, DIR_FLAGS, Mode::empty()).unwrap();
        let top = look(&handle, c"").unwrap();
        assert_eq!(
            start_above(&handle, top).unwrap(),
            [DirId::of(&scratch.0).unwrap(), DirId::of(&root).unwrap()]
        );
    }

    /// The identity guard on its own, whatever the name check does: a
    /// directory the walk is already in (or above) is never entered again.
    #[test]
    fn a_directory_above_the_walk_is_never_entered_again() {
        let scratch = scratch("chown-above");
        let root = scratch.0.join("root");
        std::fs::create_dir(root.join("a")).unwrap();
        let handle = rustix::fs::open(&root, DIR_FLAGS, Mode::empty()).unwrap();
        let here = look(&handle, c"").unwrap();
        let below = look(&handle, c"a").unwrap();
        let (uid, gid) = (crate::process::euid(), crate::process::egid());
        let refused = chown_entries(
            &handle,
            here.mount,
            uid,
            gid,
            &[here.id, below.id],
            &mut Budget::of(10),
        )
        .unwrap_err();
        assert!(refused.to_string().contains("inside itself"), "{refused}");
    }

    #[test]
    fn a_tree_past_its_budget_is_refused() {
        let mut budget = Budget::of(2);
        assert!(budget.take().is_ok() && budget.take().is_ok());
        assert!(budget.take().is_err(), "a third is one too many");
        let scratch = scratch("chown-budget");
        let root = scratch.0.join("root");
        for name in ["a", "b", "c"] {
            std::fs::write(root.join(name), b"x").unwrap();
        }
        let (uid, gid) = (crate::process::euid(), crate::process::egid());
        // The root and its three files: four entries.
        assert_eq!(
            chown_tree_within(&root, uid, gid, Budget::of(4)).unwrap(),
            4
        );
        let refused = chown_tree_within(&root, uid, gid, Budget::of(3)).unwrap_err();
        assert!(
            refused.to_string().contains("too many entries"),
            "{refused}"
        );
    }

    #[test]
    fn a_tree_too_deep_or_not_a_directory_is_refused() {
        let scratch = scratch("chown-refused");
        let (uid, gid) = (crate::process::euid(), crate::process::egid());
        let file = scratch.0.join("outside").join("file");
        assert!(chown_tree(&file, uid, gid).is_err(), "a file");
        let link = scratch.0.join("link");
        symlink(scratch.0.join("root"), &link).unwrap();
        assert!(
            chown_tree(&link, uid, gid).is_err(),
            "a symlink to a directory"
        );
        let mut deep = scratch.0.join("root");
        for _ in 0..=MAX_DEPTH + 1 {
            deep.push("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let refused = chown_tree(&scratch.0.join("root"), uid, gid).unwrap_err();
        assert!(refused.to_string().contains("too deep"), "{refused}");
    }
}
