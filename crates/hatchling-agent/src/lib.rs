//! `hatchling-agent`: the binary that runs inside a cell.
//!
//! Part of [Hatchling](https://github.com/undergroundrap/hatchling), published so
//! [`hatchling-runtime`](https://crates.io/crates/hatchling-runtime) can be
//! installed. It carries no stability promise on its own.
//!
//! Licensed AGPL-3.0-or-later, with the additional terms in
//! [NOTICE.md](https://github.com/undergroundrap/hatchling/blob/main/NOTICE.md).
//!
//! Every piece of agent logic lives in this library so it can be tested
//! without spawning the binary. `main.rs` is a thin edge: parse config,
//! install logging, run the cell lifecycle, and translate the outcome to a
//! process exit code.
//!
//! The shared contract (identity types, framing, messages, kernel peer
//! credentials) lives in [`hatchling_core`]; the names are re-exported
//! here so the agent's public API is unchanged by the extraction.

pub mod browser;
pub mod capabilities;
pub mod cell;
pub mod channel;
pub mod chat;
pub mod cli;
pub mod conditions;
pub mod config;
pub mod early;
pub mod egress;
pub mod environment;
pub mod error;
pub mod flaky;
pub mod goals;
pub mod handshake;
pub mod hidden;
pub mod ideas;
pub mod last_words;
pub mod memory;
pub mod memory_claims;
pub mod memory_provider;
pub mod model;
pub mod no_tests;
pub mod quick;
pub mod research;
pub mod room;
pub mod seat;
pub mod skill;
pub mod subagent;
#[cfg(test)]
mod test_socket;
pub mod tools;
pub mod try_breaks;
pub mod unrun;
pub mod unsearched;
pub mod weaker_tests;
pub mod web;

pub use cell::{BrokerConnected, Cell, Configured, PeerAuthorized, PreconditionsChecked, Ready};
pub use channel::ChannelClient;
pub use config::{Apart, BrokerAddress, Config};
pub use error::Error;
pub use hatchling_core::{
    AgentMessage, BrokerMessage, CapabilityName, CellId, LogLevel, MAX_FRAME_BYTES,
    MAX_SECRET_BYTES, PROTOCOL_VERSION, PeerCredentials, PeerPid, PeerUid, SecretName, SocketPath,
    peer_credentials,
};
pub use hatchling_loop::PromptKind;
pub use model::{EgressTransport, MODEL_SURROGATE_TTL_SECS, RunAnswer, run_command};
