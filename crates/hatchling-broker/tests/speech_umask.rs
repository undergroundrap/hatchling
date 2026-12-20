//! The speech models' directory is readable by everyone whatever the umask is.
//!
//! In a program of its own: the umask is the whole process's.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

use hatchling_broker::speech_files::{Home, place};

#[test]
fn the_directory_is_readable_whatever_the_umask() {
    let top = std::env::temp_dir().join(format!("hatchling-speech-umask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    std::fs::create_dir(&top).unwrap();
    std::fs::set_permissions(&top, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = top.join("share").join("speech");
    let home = Home {
        dir: &dir,
        top: &top,
        owner: hatchling_sys::euid(),
        lock: &top.join("lock"),
    };
    let before = rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let placed = place(&home, &[], &mut |_, _| Ok(()));
    rustix::process::umask(before);
    let modes = [&top.join("share"), &dir]
        .map(|dir| std::fs::metadata(dir).map(|seen| seen.mode() & 0o777));
    let _ = std::fs::remove_dir_all(&top);
    assert_eq!(placed, Ok(()));
    assert_eq!(modes.map(Result::unwrap), [0o755, 0o755]);
}
