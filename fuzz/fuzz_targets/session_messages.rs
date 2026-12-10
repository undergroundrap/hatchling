//! The session's messages (`hatchling-core/src/messages.rs`), as JSON from
//! the agent's side of the socket, or the broker's.
//!
//! Checked: no panic; a message that parses serializes, and parses back to
//! the same value.
#![no_main]

use hatchling_core::{AgentMessage, SessionRequest, SessionResponse};
use libfuzzer_sys::fuzz_target;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(data: &[u8]) {
    let Ok(read) = serde_json::from_slice::<T>(data) else {
        return;
    };
    let written = serde_json::to_vec(&read).expect("a message that parses serializes");
    let again: T = serde_json::from_slice(&written).expect("a message written parses");
    assert_eq!(read, again);
}

fuzz_target!(|data: &[u8]| {
    round_trip::<AgentMessage>(data);
    round_trip::<SessionRequest>(data);
    round_trip::<SessionResponse>(data);
});
