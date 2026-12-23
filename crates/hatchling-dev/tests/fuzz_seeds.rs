//! What the fuzzer of the session's messages starts from is a message.
//!
//! A seed that no longer parses is passed over without a word: the target
//! still runs, finds nothing, and tries next to nothing. Two of its three
//! seeds were so: one had a name spelled wrong from its first day, and the
//! other lacked a field that was added later.

#![allow(
    clippy::unwrap_used,
    reason = "a seed that can't be read must fail the test loudly"
)]

use std::path::Path;

use hatchling_core::{AgentMessage, SessionRequest, SessionResponse};

/// Whether `seed` is a `T`, and comes back from its own writing.
fn is_one<T: PartialEq>(
    seed: &[u8],
    read: impl Fn(&[u8]) -> serde_json::Result<T>,
    write: impl Fn(&T) -> serde_json::Result<Vec<u8>>,
) -> bool {
    read(seed).is_ok_and(|one| read(&write(&one).unwrap()).is_ok_and(|again| again == one))
}

#[test]
fn every_seed_of_the_sessions_messages_is_one() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/session_messages");
    let (mut asked, mut answered, mut opened) = (0, 0, 0);
    for seed in std::fs::read_dir(seeds).unwrap() {
        let path = seed.unwrap().path();
        let seed = std::fs::read(&path).unwrap();
        let is = [
            is_one::<SessionRequest>(
                &seed,
                |json| serde_json::from_slice(json),
                serde_json::to_vec,
            ),
            is_one::<SessionResponse>(
                &seed,
                |json| serde_json::from_slice(json),
                serde_json::to_vec,
            ),
            is_one::<AgentMessage>(
                &seed,
                |json| serde_json::from_slice(json),
                serde_json::to_vec,
            ),
        ];
        assert_eq!(
            is.iter().filter(|is| **is).count(),
            1,
            "{} is no message, and the fuzzer passes over it",
            path.display()
        );
        let [request, response, hello] = is.map(usize::from);
        asked += request;
        answered += response;
        opened += hello;
    }
    assert!(
        asked >= 7 && answered >= 2 && opened >= 1,
        "each way has its seeds: {asked}, {answered}, {opened}"
    );
}
