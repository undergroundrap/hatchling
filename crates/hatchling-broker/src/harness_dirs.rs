//! A harness run's private directories, between the broker and its cell,
//! and their removal.
//!
//! A run's directory is `$TMPDIR/hatchling-harness-<random>/`, the
//! broker's, with the trees its cell writes in it. The cell chooses how
//! deep those go and, until they're taken back, owns what's in them, so
//! removal relies on neither: what the broker can't remove itself, the
//! one that can act as the cell's user does ([`TreeOp::Empty`]).
//!
//! A live run holds its directory ([`hatchling_sys::hold_dir`]), so the
//! sweep ([`crate::sweep`]) tells one left behind from one in use.

use std::cell::LazyCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hatchling_isolation::{CellIdentity, Mapping};

use crate::harness_tree::{TreeOp, change_trees, emptied};

/// What a run directory's name starts with.
pub(crate) const PREFIX: &str = "hatchling-harness-";

/// How long the removal of a run's directory may go on starting on its
/// trees: what's left then is the next sweep's.
const REMOVE_LIMIT: Duration = Duration::from_secs(60);

/// The user a run's cell writes as, and the broker's binary, whose tree
/// helper can act as it where no spawner runs.
#[derive(Debug, Clone)]
pub(crate) struct CellUser {
    pub(crate) identity: CellIdentity,
    pub(crate) program: PathBuf,
}

/// Does `op` to the trees `dirs` in `base`, the directory of a run whose
/// cell writes as `user`.
///
/// Through the spawner when one runs (WO-017), held to its policy, so a
/// broker that isn't root can read, and remove, what the cell left.
/// Without one, the broker does the same itself on the cell's own ids, as
/// root if it is: it could read them anyway, but what it removes after the
/// run must be its own. A root broker's cell runs as an unprivileged uid,
/// which must own a tree to write in it; an unprivileged broker's runs as
/// the broker's own, so handing it over changes nothing. The group stays
/// the broker's: the owner bits are the only ones set. On the owner's
/// subordinate ids it goes through the tree helper ([`change_trees`]): the
/// broker can neither give a file away nor touch what the cell left.
///
/// Each tree is opened beneath `base`, through no link ([`TreeOp::apply`]).
///
/// # Errors
///
/// Why they weren't all changed.
pub(crate) fn change(
    user: &CellUser,
    base: &Path,
    dirs: &[&Path],
    op: TreeOp,
) -> Result<(), String> {
    if let Some(spawner) = crate::spawner::spawner() {
        return spawner.trees(op, dirs, user.identity);
    }
    let trees = dirs
        .iter()
        .map(|dir| {
            dir.strip_prefix(base)
                .map_err(|_| format!("{} isn't in {}", dir.display(), base.display()))
        })
        .collect::<Result<Vec<&Path>, String>>()?;
    if user.identity.mapping == Mapping::Subordinate {
        return change_trees(&user.program, op, base, &trees, user.identity);
    }
    let group = hatchling_sys::egid();
    let own = (hatchling_sys::euid(), group);
    let cell = (user.identity.principal, group);
    for tree in trees {
        op.apply(base, tree, own, cell)
            .map_err(|why| format!("cannot {} {}: {why}", op.name(), tree.display()))?;
    }
    Ok(())
}

/// Removes the run directory at `base`, the broker's, with everything in
/// it. The run's cell must be gone.
///
/// What's the broker's goes first; `user` is asked for only if that leaves
/// something, as it does when the trees weren't taken back.
///
/// # Errors
///
/// Why some of it stays.
pub(crate) fn remove(base: &Path, user: impl FnOnce() -> Option<CellUser>) -> Result<(), String> {
    remove_within(base, user, REMOVE_LIMIT)
}

/// [`remove`], starting on no tree after `limit`.
///
/// Each of the run's trees is walked on its own, its nesting lifted to its
/// own top, so there are as many as the broker made, whatever a cell did.
fn remove_within(
    base: &Path,
    user: impl FnOnce() -> Option<CellUser>,
    limit: Duration,
) -> Result<(), String> {
    let started = Instant::now();
    let own = [hatchling_sys::euid()];
    let itself = std::fs::symlink_metadata(base).map_err(|error| error.to_string())?;
    if !itself.is_dir() {
        return Err(String::from("it isn't a directory itself"));
    }
    let cells = LazyCell::new(user);
    // Each tree is tried, whatever became of the one before.
    let mut stuck: Option<String> = None;
    for tree in directories_in(base)? {
        let left = limit.saturating_sub(started.elapsed());
        let gone = if left.is_zero() {
            Err(String::from("out of time: the next sweep goes on with it"))
        } else {
            emptied(hatchling_sys::empty_tree(&tree, &own, left))
                .or_else(|why| {
                    let cell = cells.as_ref().ok_or(why)?;
                    change(cell, base, &[&tree], TreeOp::Empty)
                })
                // Empty now, and perhaps still the cell's. It is in the
                // broker's own, so the broker can remove it.
                .and_then(|()| {
                    std::fs::remove_dir(&tree).map_err(|error| format!("cannot remove it: {error}"))
                })
        };
        stuck = stuck.or_else(|| gone.err().map(|why| format!("{}: {why}", tree.display())));
    }
    if let Some(why) = stuck {
        return Err(why);
    }
    // What the broker put beside them.
    emptied(hatchling_sys::empty_tree(base, &own, limit))?;
    std::fs::remove_dir(base).map_err(|error| error.to_string())
}

/// The directories directly in `base`, links not followed.
fn directories_in(base: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(base).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt as _;

    use super::*;
    use crate::api_auth::tests::scratch;

    fn owner(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().uid()
    }

    /// A cell on its own ids, as `principal`, with no tree helper to run.
    fn direct(principal: u32) -> CellUser {
        CellUser {
            identity: CellIdentity {
                principal,
                group: hatchling_sys::egid(),
                count: 1,
                mapping: Mapping::Direct,
            },
            program: PathBuf::from("/nonexistent/hatchling-broker"),
        }
    }

    #[test]
    fn trees_move_by_chown_or_through_the_helper() {
        let dir = scratch("harness-trees");
        let tree = dir.0.join("work");
        std::fs::create_dir_all(tree.join("src")).unwrap();
        std::fs::write(tree.join("src/a"), b"a").unwrap();
        let everything = [tree.clone(), tree.join("src"), tree.join("src/a")];
        let me = hatchling_sys::euid();
        change(&direct(me), &dir.0, &[&tree], TreeOp::Give).unwrap();
        if me == 0 {
            change(&direct(65534), &dir.0, &[&tree], TreeOp::Give).unwrap();
            assert!(
                everything.iter().all(|path| owner(path) == 65534),
                "every path, nested ones too"
            );
        } else {
            let refused = change(&direct(0), &dir.0, &[&tree], TreeOp::Give).unwrap_err();
            assert!(refused.starts_with("cannot give "), "{refused}");
        }
        change(&direct(65534), &dir.0, &[&tree], TreeOp::Reclaim).unwrap();
        assert!(everything.iter().all(|path| owner(path) == me));
        // On subordinate ids, everything goes through the helper: with no
        // helper binary, nothing moves and nothing goes.
        let mut subordinate = direct(me);
        subordinate.identity.mapping = Mapping::Subordinate;
        for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
            assert!(
                change(&subordinate, &dir.0, &[&tree], op).is_err(),
                "{op:?}"
            );
        }
        assert!(tree.join("src/a").exists());
        change(&direct(me), &dir.0, &[&tree], TreeOp::Empty).unwrap();
        assert!(tree.exists() && !tree.join("src").exists());
        let outside = change(&direct(me), &tree, &[&dir.0], TreeOp::Empty);
        assert!(outside.unwrap_err().contains("isn't in"), "not the run's");
    }

    /// A run's directory goes however deep its cell nested, and a link out
    /// of it goes without being followed. The cell's user is asked for only
    /// when the broker can't do it alone.
    #[test]
    fn a_run_directory_goes_whole_and_takes_nothing_else() {
        let dir = scratch("harness-remove");
        let (base, outside) = (dir.0.join("run"), dir.0.join("outside"));
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("kept"), b"kept").unwrap();
        let deep = (0..hatchling_sys::MAX_DEPTH + 6).fold(base.join("work"), |at, _| at.join("d"));
        std::fs::create_dir_all(&deep).unwrap();
        std::os::unix::fs::symlink(&outside, base.join("work/link")).unwrap();
        std::fs::write(base.join("relay"), b"").unwrap();
        let mut asked = false;
        let removed = remove(&base, || {
            asked = true;
            None
        });
        assert_eq!((removed, asked), (Ok(()), false), "the broker's own");
        assert!(!base.exists());
        assert_eq!(std::fs::read(outside.join("kept")).unwrap(), b"kept");
        assert!(remove(&base, || None).is_err(), "there's none to remove");
        // Out of time, no tree is started on: it's left for the next sweep.
        std::fs::create_dir_all(base.join("work")).unwrap();
        std::fs::write(base.join("work/a"), b"a").unwrap();
        let late = remove_within(&base, || None, Duration::ZERO).unwrap_err();
        assert!(late.contains("out of time"), "{late}");
        assert!(late.contains("run/work"), "which one: {late}");
        assert!(base.join("work/a").exists());
        assert_eq!(REMOVE_LIMIT, Duration::from_secs(60));
        assert_eq!(remove(&base, || None), Ok(()));
        // Through a link, nothing goes.
        std::fs::create_dir(outside.join("empty")).unwrap();
        std::os::unix::fs::symlink(&outside, &base).unwrap();
        assert!(remove(&base, || Some(direct(hatchling_sys::euid()))).is_err());
        assert!(outside.join("kept").exists() && outside.join("empty").exists());
    }

    /// What its cell still owns goes as the cell's user; with none to act
    /// as, it stays, and that's said. Only root can make such a tree here.
    #[test]
    fn what_the_cell_still_owns_goes_as_the_cells_user() {
        let dir = scratch("harness-cells");
        let base = dir.0.join("run");
        std::fs::create_dir_all(base.join("work/src")).unwrap();
        std::fs::create_dir_all(base.join("scratch")).unwrap();
        std::fs::write(base.join("work/src/a"), b"a").unwrap();
        let mut listed = directories_in(&base).unwrap();
        listed.sort();
        assert_eq!(listed, [base.join("scratch"), base.join("work")]);
        if hatchling_sys::euid() != 0 {
            return;
        }
        let given = |uid: u32, tree: &str| {
            change(&direct(uid), &base, &[&base.join(tree)], TreeOp::Give).unwrap();
        };
        given(65534, "work");
        assert!(remove(&base, || None).is_err());
        assert!(base.join("work/src/a").exists());
        assert!(remove(&base, || Some(direct(65533))).is_err(), "not theirs");
        // One that can't be emptied doesn't keep the others, and it's the
        // one said.
        std::fs::create_dir(base.join("another")).unwrap();
        std::fs::write(base.join("another/b"), b"b").unwrap();
        given(65533, "another");
        let why = remove(&base, || Some(direct(65534))).unwrap_err();
        assert!(why.contains("another"), "{why}");
        assert!(!base.join("work").exists() && base.join("another/b").exists());
        remove(&base, || Some(direct(65533))).unwrap();
        assert!(!base.exists());
    }
}
