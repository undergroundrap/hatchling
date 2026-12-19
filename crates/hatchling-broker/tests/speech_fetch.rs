//! The speech models' fetcher, as a process: it fetches only files it knows.

use std::process::{Command, Stdio};

/// It takes a name and nothing else, and knows only the files pinned in the
/// program: no address can be given to it.
#[test]
fn the_fetcher_knows_only_its_own_files() {
    for name in [
        "https://files.example/x",
        "../listener-words.txt",
        "listener",
    ] {
        let ended = Command::new(env!("CARGO_BIN_EXE_hatchling-broker"))
            .args(["speech-fetch", name])
            .env_clear()
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8(ended.stdout).unwrap();
        assert!(!ended.status.success(), "{name}: {said}");
        assert_eq!(
            said, "failed: it names no file of a speech model\n",
            "{name}"
        );
    }
}
