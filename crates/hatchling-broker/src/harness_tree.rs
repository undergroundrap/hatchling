//! A harness's work tree on the owner's subordinate ids (WO-014, part 2b).
//!
//! A harness cell writes in its work tree and scratch directory, so they
//! must be its own: a root broker `chown`s them to the cell's uid
//! ([`crate::harness`]). An unprivileged broker can't give a file away, and
//! after the run it couldn't read, nor remove, what the cell left under its
//! subordinate ids. Rootless containers solve this with a helper in a user
//! namespace that maps both: the owner as its 0 and the cell as its 1. This
//! is that helper.
//!
//! The broker starts itself again as `harness-tree give <base> <tree>...`
//! (before the run) or `harness-tree reclaim <base> <tree>...` (after it,
//! once the cell is gone), a fresh single-threaded process: ordinary
//! Rust after a fork of the multi-threaded broker wouldn't be sound. The
//! helper enters a user namespace of its own and says so; the broker writes
//! its two-identity maps through `newuidmap` and `newgidmap`; the helper
//! becomes its namespace's root and gives each tree to its 1 (`give`) or
//! its 0 (`reclaim`), through [`hatchling_sys::chown_tree_beneath`]. A tree
//! that can't be taken back is emptied instead (`empty`), through
//! [`hatchling_sys::empty_tree_beneath`]. Each tree is named from `<base>`
//! and opened beneath it, through no link on the way. The cell never runs
//! in the helper's namespace.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use hatchling_isolation::{CellIdentity, IsolationBackend as _, Supervised};
use hatchling_sys::Removed;

/// The broker's argv\[1\] for the helper.
pub const HARNESS_TREE_SUBCOMMAND: &str = "harness-tree";

/// How long the helper has, from its start, to change its trees.
pub(crate) const HELPER_TIMEOUT: Duration = Duration::from_secs(120);

/// What the helper does with its trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TreeOp {
    /// Gives them to the cell: its namespace's 1.
    Give,
    /// Takes them back for the broker: its namespace's 0.
    Reclaim,
    /// Removes everything in them, both users', for trees that couldn't be
    /// taken back.
    Empty,
}

impl TreeOp {
    /// Its name on the helper's command line.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Give => "give",
            Self::Reclaim => "reclaim",
            Self::Empty => "empty",
        }
    }

    /// The operation named `name`, if any.
    fn parse(name: &str) -> Option<Self> {
        match name {
            "give" => Some(Self::Give),
            "reclaim" => Some(Self::Reclaim),
            "empty" => Some(Self::Empty),
            _ => None,
        }
    }

    /// Does it to the tree `tree` beneath `base`, opened through no link,
    /// between the broker and the cell, each a uid and gid.
    ///
    /// # Errors
    ///
    /// Why it isn't all done.
    pub(crate) fn apply(
        self,
        base: &Path,
        tree: &Path,
        broker: (u32, u32),
        cell: (u32, u32),
    ) -> Result<(), String> {
        let (uid, gid) = match self {
            Self::Give => cell,
            Self::Reclaim => broker,
            Self::Empty => {
                let owners = [broker.0, cell.0];
                let limit = hatchling_sys::EMPTY_LIMIT;
                return emptied(hatchling_sys::empty_tree_beneath(
                    base, tree, &owners, limit,
                ));
            }
        };
        hatchling_sys::chown_tree_beneath(base, tree, uid, gid)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Whether a tree was emptied whole.
///
/// # Errors
///
/// Why it wasn't.
pub(crate) fn emptied(done: Result<Removed, hatchling_sys::Error>) -> Result<(), String> {
    match done {
        Ok(Removed::Whole) => Ok(()),
        Ok(Removed::Partly) => Err(String::from(
            "some of it is left: it couldn't be removed, or not in the time it gets",
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// The helper's command line after its subcommand: an operation, an
/// absolute directory, and at least one tree named from it.
///
/// # Errors
///
/// Why it isn't one.
fn parse_args(args: &[String]) -> Result<(TreeOp, PathBuf, Vec<PathBuf>), String> {
    let [op, base, trees @ ..] = args else {
        return Err(String::from(
            "harness-tree takes give, reclaim or empty, a directory, then trees in it",
        ));
    };
    let op = TreeOp::parse(op).ok_or_else(|| format!("harness-tree can't {op:?}"))?;
    if trees.is_empty() {
        return Err(String::from("harness-tree takes at least one tree"));
    }
    let base = PathBuf::from(base);
    if !base.is_absolute() {
        return Err(format!("{} isn't absolute", base.display()));
    }
    let trees: Vec<PathBuf> = trees.iter().map(PathBuf::from).collect();
    if let Some(outside) = trees.iter().find(|tree| !is_plain(tree)) {
        return Err(format!("{} isn't a tree in it", outside.display()));
    }
    Ok((op, base, trees))
}

/// Whether `path` is names alone: not absolute, no `..`, not empty.
fn is_plain(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// The helper: `hatchling-broker harness-tree give|reclaim|empty <base> <tree>...`.
#[must_use]
pub fn harness_tree_main(args: &[String]) -> ExitCode {
    match helper(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            let _ = writeln!(std::io::stderr(), "hatchling-broker harness-tree: {reason}");
            ExitCode::FAILURE
        }
    }
}

/// The helper's work, as the module docs describe.
fn helper(args: &[String]) -> Result<(), String> {
    let (op, base, trees) = parse_args(args)?;
    hatchling_sys::unshare_user().map_err(|e| format!("unshare(user): {e}"))?;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(b"u")
        .and_then(|()| stdout.flush())
        .map_err(|e| format!("say the namespace is made: {e}"))?;
    let mut go = [0_u8; 1];
    std::io::stdin()
        .read_exact(&mut go)
        .map_err(|e| format!("wait for the maps: {e}"))?;
    if go != *b"g" {
        return Err(String::from("the broker didn't write the maps"));
    }
    hatchling_sys::become_cell_user().map_err(|e| format!("become the namespace's root: {e}"))?;
    for tree in &trees {
        // In this namespace the broker is 0 and the cell 1.
        op.apply(&base, tree, (0, 0), (1, 1))
            .map_err(|e| format!("{} {}: {e}", op.name(), tree.display()))?;
    }
    Ok(())
}

/// Runs the helper at `spawner` (the broker's own binary) to `op` the trees
/// `trees`, named from `base`, between the broker and the cell `cell`, a
/// cell on the owner's subordinate ids.
///
/// # Errors
///
/// Why the trees weren't changed, all of them: the helpers missing, the
/// helper refused a map, or its walk failed (a tree may then be partly
/// changed, and must not be used).
pub(crate) fn change_trees(
    spawner: &Path,
    op: TreeOp,
    base: &Path,
    trees: &[&Path],
    cell: CellIdentity,
) -> Result<(), String> {
    let helpers = hatchling_sys::subid::Helpers::standard().map_err(|e| e.to_string())?;
    let mut std_child = Command::new(spawner)
        .arg(HARNESS_TREE_SUBCOMMAND)
        .arg(op.name())
        .arg(base)
        .args(trees)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", spawner.display()))?;
    let (Some(mut stdin), Some(mut stdout), Some(stderr)) = (
        std_child.stdin.take(),
        std_child.stdout.take(),
        std_child.stderr.take(),
    ) else {
        return Err(String::from("the tree helper's pipes weren't made"));
    };
    // Its pid names it to the map helpers; it is this process's own
    // unreaped child, so the pid can't name another.
    let pid = i32::try_from(std_child.id()).map_err(|_| String::from("the tree helper's pid"))?;
    let child = hatchling_isolation::platform()
        .supervise(std_child)
        .map_err(|e| format!("cannot supervise the tree helper: {e}"))?;
    let mut made = [0_u8; 1];
    let ready = stdout.read_exact(&mut made).is_ok() && made == *b"u";
    let mapped = ready
        && helpers
            .write_helper_maps(
                pid,
                (hatchling_sys::euid(), hatchling_sys::egid()),
                (cell.principal, cell.group),
            )
            .is_ok();
    let _ = stdin.write_all(if mapped { b"g" } else { b"n" });
    drop(stdin);
    helper_ended(&child, stderr, mapped, HELPER_TIMEOUT)
}

/// How the tree helper `child` ended, waited for at most `wait`: its maps
/// written or not (`mapped`), and what it said on `stderr`. One still
/// running at `wait` is killed, and didn't finish.
fn helper_ended(
    child: &impl Supervised,
    stderr: impl std::io::Read,
    mapped: bool,
    wait: Duration,
) -> Result<(), String> {
    let exit = child.wait_deadline(wait);
    let mut said = String::new();
    let _ = stderr.take(4096).read_to_string(&mut said);
    match exit {
        Ok(exit) if exit.code == 0 && mapped => Ok(()),
        Ok(_) if !mapped => Err(String::from(
            "the tree helper's maps couldn't be written: is the owner's range in /etc/subuid and /etc/subgid?",
        )),
        Ok(exit) => Err(format!(
            "the tree helper exited with status {}: {}",
            exit.code,
            said.trim()
        )),
        Err(e) => Err(format!("the tree helper didn't finish: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|&value| value.to_owned()).collect()
    }

    /// What can't be done to a tree is said, whichever it is.
    #[test]
    fn an_operation_that_cant_be_done_is_an_error() {
        let dir = crate::api_auth::tests::scratch("tree-op-missing");
        let me = (hatchling_sys::euid(), hatchling_sys::egid());
        for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
            let missing = op.apply(&dir.0, Path::new("missing"), me, me);
            assert!(missing.is_err(), "{op:?}");
        }
    }

    /// Whatever is done to a tree is done beneath the base: never through a
    /// link on the way, wherever it leads.
    #[test]
    fn no_operation_goes_through_a_link_on_the_way() {
        let dir = crate::api_auth::tests::scratch("tree-op-link");
        let (base, tree) = (dir.0.join("base"), dir.0.join("outside/tree"));
        for made in [&base.join("work/sub"), &tree] {
            std::fs::create_dir_all(made).unwrap();
            std::fs::write(made.join("kept"), b"kept").unwrap();
        }
        std::os::unix::fs::symlink(dir.0.join("outside"), base.join("out")).unwrap();
        std::os::unix::fs::symlink("work", base.join("in")).unwrap();
        let me = (hatchling_sys::euid(), hatchling_sys::egid());
        for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
            for linked in ["out/tree", "in/sub", "in"] {
                let refused = op.apply(&base, Path::new(linked), me, me);
                assert!(refused.is_err(), "{op:?} {linked}");
            }
        }
        assert!(tree.join("kept").exists() && base.join("work/sub/kept").exists());
        let emptied = TreeOp::Empty.apply(&base, Path::new("work/sub"), me, me);
        assert_eq!(emptied, Ok(()));
        assert!(base.join("work/sub").exists() && !base.join("work/sub/kept").exists());
    }

    #[test]
    fn the_helper_takes_an_operation_a_base_and_trees_in_it() {
        assert_eq!(
            parse_args(&args(&["give", "/a", "b", "c/d"])).unwrap(),
            (
                TreeOp::Give,
                PathBuf::from("/a"),
                vec![PathBuf::from("b"), PathBuf::from("c/d")]
            )
        );
        assert_eq!(
            parse_args(&args(&["reclaim", "/a", "b"])).unwrap().0,
            TreeOp::Reclaim
        );
        for refused in [
            args(&[]),
            args(&["give"]),
            args(&["give", "/a"]),
            args(&["take", "/a", "b"]),
            args(&["give", "relative", "b"]),
            args(&["reclaim", "/a", "b", "/c"]),
            args(&["empty", "/a", "../b"]),
            args(&["empty", "/a", ""]),
        ] {
            assert!(parse_args(&refused).is_err(), "{refused:?}");
        }
    }

    /// A tree helper still running at its wait is killed and didn't
    /// finish; one that ends says how (#1226). Milliseconds stand for its
    /// 2 minutes.
    #[test]
    fn a_helper_still_running_at_its_wait_didnt_finish() {
        assert_eq!(HELPER_TIMEOUT, Duration::from_secs(120));
        let helper = |script: &str| {
            let mut child = Command::new("/bin/sh")
                .args(["-c", script])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let stderr = child.stderr.take().unwrap();
            let child = hatchling_isolation::platform().supervise(child).unwrap();
            (child, stderr)
        };
        let (child, stderr) = helper("exec sleep 15");
        let started = std::time::Instant::now();
        let ended = helper_ended(&child, stderr, true, Duration::from_millis(300)).unwrap_err();
        assert!(
            ended.starts_with("the tree helper didn't finish"),
            "{ended}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "killed at its wait"
        );
        let (child, stderr) = helper("echo walked badly >&2; exit 3");
        assert_eq!(
            helper_ended(&child, stderr, true, Duration::from_secs(10)),
            Err(String::from(
                "the tree helper exited with status 3: walked badly"
            ))
        );
        let (child, stderr) = helper("exit 0");
        assert!(
            helper_ended(&child, stderr, false, Duration::from_secs(10))
                .is_err_and(|why| why.starts_with("the tree helper's maps couldn't be written"))
        );
        let (child, stderr) = helper("exit 0");
        assert_eq!(
            helper_ended(&child, stderr, true, Duration::from_secs(10)),
            Ok(())
        );
    }

    #[test]
    fn a_helper_with_bad_arguments_or_no_binary_changes_nothing() {
        assert!(helper(&args(&["take", "/a", "b"])).is_err());
        assert_eq!(
            format!("{:?}", harness_tree_main(&args(&[]))),
            format!("{:?}", ExitCode::FAILURE)
        );
        let identity = CellIdentity::direct(hatchling_sys::euid(), 1);
        let missing = change_trees(
            Path::new("/nonexistent/hatchling-broker"),
            TreeOp::Give,
            Path::new("/tmp"),
            &[Path::new("tree")],
            identity,
        )
        .unwrap_err();
        assert!(
            missing.contains("cannot start") || missing.contains("newuidmap"),
            "{missing}"
        );
    }

    /// Only a tree with nothing left in it was emptied: the broker says so
    /// and the spawner answers so.
    #[test]
    fn a_tree_left_in_part_was_not_emptied() {
        assert_eq!(emptied(Ok(Removed::Whole)), Ok(()));
        assert!(emptied(Ok(Removed::Partly)).is_err());
        let missing = hatchling_sys::empty_tree(
            Path::new("/nonexistent/tree"),
            &[0],
            hatchling_sys::EMPTY_LIMIT,
        );
        assert!(emptied(missing).is_err());
    }

    #[test]
    fn give_is_the_cells_and_reclaim_the_brokers() {
        for op in [TreeOp::Give, TreeOp::Reclaim, TreeOp::Empty] {
            assert_eq!(TreeOp::parse(op.name()), Some(op));
            // The broker starts itself with it, so its own command line
            // must take it.
            let given = args(&[HARNESS_TREE_SUBCOMMAND, op.name(), "/tmp", "tree"]);
            assert!(crate::cli::valid_args(&given), "{op:?}");
            let treeless = args(&[HARNESS_TREE_SUBCOMMAND, op.name(), "/tmp"]);
            assert!(!crate::cli::valid_args(&treeless), "{op:?}");
        }
        assert_eq!(TreeOp::parse("chown"), None);
    }
}
