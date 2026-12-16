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

use std::path::{Path, PathBuf};

use hatchling_isolation::{CellIdentity, Mapping};

use crate::harness_tree::{TreeOp, change_trees, emptied};

/// What a run directory's name starts with.
pub(crate) const PREFIX: &str = "hatchling-harness-";

/// The user a run's cell writes as, and the broker's binary, whose tree
/// helper can act as it where no spawner runs.
#[derive(Debug, Clone)]
pub(crate) struct CellUser {
    pub(crate) identity: CellIdentity,
    pub(crate) program: PathBuf,
}

/// Does `op` to the trees `dirs` of a run whose cell writes as `user`.
///
/// Through the spawner when one runs (WO-017), held to its policy, so a
/// broker that isn't root can read, and remove, what the cell left.
/// Without one, the broker does the same itself on the cell's own ids, as
/// root if it is: it could read them anyway, but what it removes after the
/// run must be its own. On the owner's subordinate ids it goes through the
/// tree helper ([`change_trees`]): the broker can neither give a file away
/// nor touch what the cell left.
///
/// # Errors
///
/// Why they weren't all changed.
pub(crate) fn change(user: &CellUser, dirs: &[&Path], op: TreeOp) -> Result<(), String> {
    if let Some(spawner) = crate::spawner::spawner() {
        return spawner.trees(op, dirs, user.identity);
    }
    if user.identity.mapping == Mapping::Subordinate {
        return change_trees(&user.program, op, dirs, user.identity);
    }
    let own = hatchling_sys::euid();
    for dir in dirs {
        match op {
            TreeOp::Give => hand_over(dir, user.identity.principal)?,
            TreeOp::Reclaim => hand_over(dir, own)?,
            TreeOp::Empty => {
                let owners = [own, user.identity.principal];
                emptied(hatchling_sys::empty_tree(dir, &owners))
                    .map_err(|why| format!("cannot empty {}: {why}", dir.display()))?;
            }
        }
    }
    Ok(())
}

/// Gives the tree at `top` to `uid`: the cell's map base before a run, the
/// broker's own after it. A root broker's cell runs as an unprivileged
/// uid, which must own it to write; an unprivileged broker's cell runs as
/// the broker's own uid, so handing it over changes nothing. The group
/// stays the broker's: the owner bits are the only ones set.
///
/// Through [`hatchling_sys::chown_tree`]: a cell has written here, so each
/// directory is changed through a handle, and nothing is followed.
fn hand_over(top: &Path, uid: u32) -> Result<(), String> {
    hatchling_sys::chown_tree(top, uid, hatchling_sys::egid())
        .map(|_| ())
        .map_err(|err| format!("cannot hand {} over: {err}", top.display()))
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
    let own = [hatchling_sys::euid()];
    if let Err(why) = emptied(hatchling_sys::empty_tree(base, &own)) {
        let cells = user().ok_or(why)?;
        let trees = directories_in(base)?;
        let trees: Vec<&Path> = trees.iter().map(PathBuf::as_path).collect();
        change(&cells, &trees, TreeOp::Empty)?;
        // Empty now, and perhaps still the cell's, whose directories the
        // walk below leaves. They are in the broker's own, so it can remove
        // them whoever's they are; one that isn't empty stays, and is said.
        for tree in &trees {
            std::fs::remove_dir(tree)
                .map_err(|error| format!("cannot remove {}: {error}", tree.display()))?;
        }
        emptied(hatchling_sys::empty_tree(base, &own))?;
    }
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
        change(&direct(me), &[&tree], TreeOp::Give).unwrap();
        if me == 0 {
            change(&direct(65534), &[&tree], TreeOp::Give).unwrap();
            assert!(
                everything.iter().all(|path| owner(path) == 65534),
                "every path, nested ones too"
            );
        } else {
            let refused = change(&direct(0), &[&tree], TreeOp::Give).unwrap_err();
            assert!(refused.starts_with("cannot hand "), "{refused}");
        }
        change(&direct(65534), &[&tree], TreeOp::Reclaim).unwrap();
        assert!(everything.iter().all(|path| owner(path) == me));
        // On subordinate ids, everything goes through the helper: with no
        // helper binary, nothing moves and nothing goes.
        let mut subordinate = direct(me);
        subordinate.identity.mapping = Mapping::Subordinate;
        for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
            assert!(change(&subordinate, &[&tree], op).is_err(), "{op:?}");
        }
        assert!(tree.join("src/a").exists());
        change(&direct(me), &[&tree], TreeOp::Empty).unwrap();
        assert!(tree.exists() && !tree.join("src").exists());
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
        // Through a link, nothing goes.
        std::os::unix::fs::symlink(&outside, &base).unwrap();
        assert!(remove(&base, || Some(direct(hatchling_sys::euid()))).is_err());
        assert!(outside.join("kept").exists());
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
        change(&direct(65534), &[&base.join("work")], TreeOp::Give).unwrap();
        assert!(remove(&base, || None).is_err());
        assert!(base.join("work/src/a").exists());
        assert!(remove(&base, || Some(direct(65533))).is_err(), "not theirs");
        remove(&base, || Some(direct(65534))).unwrap();
        assert!(!base.exists());
    }
}
