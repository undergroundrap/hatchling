//! [`hatchling_sys::as_user`]: what root does in a directory another user
//! owns, done as that user.
//!
//! The threat is a link that user planted where root then writes: written
//! through as root, it reaches any file on the machine. Done as the user,
//! it reaches only what the user may. Run as root, by the root pass, this
//! plants one; run as anyone else, it shows nothing can be done as another
//! user.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::time::Duration;

/// A user and group no account has, as the other root tests use.
const OTHER: u32 = 4343;

/// Long enough for a child that only touches a file.
const DEADLINE: Duration = Duration::from_secs(30);

/// Whether `work`'s file operation succeeded, as the child's answer.
fn answer(done: &std::io::Result<impl Sized>) -> u8 {
    u8::from(done.is_err())
}

#[test]
fn work_done_as_a_user_reaches_only_what_that_user_may() {
    if hatchling_sys::euid() != 0 {
        let error = hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || 0).unwrap_err();
        assert!(
            error.to_string().contains("couldn't become the user"),
            "one who isn't root is told why not"
        );
        return;
    }
    for (which, uid, gid) in [("root's uid", 0, OTHER), ("root's gid", OTHER, 0)] {
        let error = hatchling_sys::as_user(uid, gid, DEADLINE, || 0).unwrap_err();
        assert!(
            error.to_string().contains("couldn't become the user"),
            "{which} is told why not"
        );
    }

    let base = std::env::temp_dir().join(format!("hatchling-as-user-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o711)).unwrap();
    let theirs = base.join("theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::chown(&theirs, Some(OTHER), Some(OTHER)).unwrap();
    let roots = base.join("roots");
    std::fs::write(&roots, b"kept").unwrap();
    std::fs::set_permissions(&roots, std::fs::Permissions::from_mode(0o600)).unwrap();
    let planted = theirs.join("limits.json.next");
    std::os::unix::fs::symlink(&roots, &planted).unwrap();

    // Through the planted link, the user can't reach root's file.
    let through = hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || {
        answer(
            &std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&planted),
        )
    })
    .unwrap();
    assert_eq!(through, 1, "the link reached root's file");
    assert_eq!(std::fs::read(&roots).unwrap(), b"kept");

    // In its own directory, what it makes is its own.
    let made = theirs.join("made");
    let wrote = hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || {
        answer(&std::fs::write(&made, b"x"))
    })
    .unwrap();
    assert_eq!(wrote, 0);
    let owner = |path: &Path| std::fs::symlink_metadata(path).unwrap().uid();
    assert_eq!(owner(&made), OTHER);

    // Its memory, a copy of root's, isn't the user's to read.
    let closed = hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || {
        u8::from(!matches!(
            rustix::process::dumpable_behavior(),
            Ok(rustix::process::DumpableBehavior::NotDumpable)
        ))
    })
    .unwrap();
    assert_eq!(closed, 0, "the child is dumpable");

    // Its answer is the work's, up to the most it may be. Past that, a
    // panic, or an end by a signal, isn't one, and each is told apart.
    assert_eq!(
        hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || hatchling_sys::AS_USER_MOST).unwrap(),
        hatchling_sys::AS_USER_MOST
    );
    for past in [hatchling_sys::AS_USER_MOST + 1, 254, u8::MAX] {
        let error = hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || past).unwrap_err();
        assert!(
            error.to_string().contains("answered more than it may"),
            "{past} is told as past the most"
        );
    }
    let panicked = hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || {
        let none: [u8; 0] = [];
        none.get(1).copied().expect("past the end")
    })
    .unwrap_err();
    assert!(panicked.to_string().contains("panicked"), "{panicked}");
    let signalled =
        hatchling_sys::as_user(OTHER, OTHER, DEADLINE, || std::process::abort()).unwrap_err();
    assert!(
        signalled.to_string().contains("without an answer"),
        "{signalled}"
    );

    std::fs::remove_dir_all(&base).unwrap();
}
