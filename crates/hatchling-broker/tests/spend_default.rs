//! The default spend limit `use-hosted` sets for a paid model, set from
//! root as the user whose usage directory it is
//! ([`hatchling_broker::model_switch::default_spend_limit_as`]).
//!
//! The threat is a link the broker's user planted in its own usage
//! directory, where root then writes: followed as root, it reaches any
//! file on the machine. Run as root, by the root pass, this plants one and
//! runs the real step; run as anyone else, it shows the step can't be
//! done as another user.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;

use hatchling_broker::model_switch::{DEFAULT_SPEND_MICRO_USD, Defaulted, default_spend_limit_as};
use hatchling_broker::usage::{LIMITS_FILE, read_limits};

/// A user and group no account has, as the other root tests use.
const OTHER: u32 = 4343;

#[test]
fn the_default_spend_limit_is_set_as_the_directorys_user() {
    let base = std::env::temp_dir().join(format!("hatchling-spend-default-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o711)).unwrap();
    if hatchling_sys::euid() != 0 {
        assert!(default_spend_limit_as(&base.join("s.usage"), OTHER, OTHER).is_err());
        std::fs::remove_dir_all(&base).unwrap();
        return;
    }
    let owner = |path: &Path| std::fs::symlink_metadata(path).unwrap().uid();

    // Root's own file, and a link to it the other user planted in its
    // usage directory, where the limits are read.
    let roots = base.join("roots");
    std::fs::write(&roots, b"kept").unwrap();
    std::fs::set_permissions(&roots, std::fs::Permissions::from_mode(0o600)).unwrap();
    let usage = base.join("s.usage");
    std::fs::create_dir(&usage).unwrap();
    std::fs::set_permissions(&usage, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::chown(&usage, Some(OTHER), Some(OTHER)).unwrap();
    let planted = usage.join(LIMITS_FILE);
    std::os::unix::fs::symlink(&roots, &planted).unwrap();
    std::os::unix::fs::lchown(&planted, Some(OTHER), Some(OTHER)).unwrap();
    // And a hard link to it: nothing root does there gives the user
    // root's file.
    std::fs::hard_link(&roots, usage.join("hard")).unwrap();

    // Read as the user, root's file can't be: the limits are unreadable,
    // and root's file is as it was.
    assert_eq!(
        default_spend_limit_as(&usage, OTHER, OTHER).unwrap(),
        Defaulted::Unreadable
    );
    assert_eq!(std::fs::read(&roots).unwrap(), b"kept");
    assert_eq!(owner(&roots), 0);

    // Without the link, the limit is set, and is the user's.
    std::fs::remove_file(&planted).unwrap();
    assert_eq!(
        default_spend_limit_as(&usage, OTHER, OTHER).unwrap(),
        Defaulted::Set
    );
    assert_eq!(
        read_limits(&usage).unwrap().monthly_spend_micro_usd,
        Some(DEFAULT_SPEND_MICRO_USD)
    );
    assert_eq!(owner(&usage.join(LIMITS_FILE)), OTHER);
    assert_eq!(
        default_spend_limit_as(&usage, OTHER, OTHER).unwrap(),
        Defaulted::Kept
    );

    // A directory not there yet is made, and is the user's.
    let fresh = base.join("fresh.usage");
    assert_eq!(
        default_spend_limit_as(&fresh, OTHER, OTHER).unwrap(),
        Defaulted::Set
    );
    assert_eq!(
        (owner(&fresh), owner(&fresh.join(LIMITS_FILE))),
        (OTHER, OTHER)
    );

    // One there but not the user's, by its owner or its group alone, is
    // handed to the user first.
    let group = |path: &Path| std::fs::symlink_metadata(path).unwrap().gid();
    for (name, uid, gid) in [
        ("root.usage", 0, 0),
        ("owner.usage", 0, OTHER),
        ("group.usage", OTHER, 0),
    ] {
        let dir = base.join(name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::chown(&dir, Some(uid), Some(gid)).unwrap();
        assert_eq!(
            default_spend_limit_as(&dir, OTHER, OTHER).unwrap(),
            Defaulted::Set,
            "{name}"
        );
        assert_eq!((owner(&dir), group(&dir)), (OTHER, OTHER), "{name}");
    }
    assert_eq!(owner(&roots), 0);

    std::fs::remove_dir_all(&base).unwrap();
}
