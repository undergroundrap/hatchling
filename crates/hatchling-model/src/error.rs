//! Typed errors for the model provider.
//!
//! Everything the provider reports converts into
//! [`hatchling_loop::Error::ModelFailed`] at the [`Model`][hatchling_loop::Model]
//! trait boundary, with the reason preserved.

use thiserror::Error;

use crate::transport::TransportError;

/// What can go wrong building or driving the provider.
#[derive(Debug, Error)]
pub enum Error {
    /// The configured endpoint is not a usable `https://` URL.
    #[error("invalid endpoint: {reason}")]
    InvalidEndpoint {
        /// Why the endpoint was rejected.
        reason: String,
    },
    /// The configured model name is empty.
    #[error("invalid model name: must be non-empty")]
    EmptyModelName,
    /// The transport leg failed.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The model cannot do what the loop needs: it does not
    /// call tools, or its declared context window is too small. Refused
    /// loudly before a task, never discovered mid-run.
    #[error("the model cannot do what the loop needs: {reason}")]
    Incapable {
        /// What it cannot do.
        reason: String,
    },
    /// The provider stopped the reply at its limit (`finish_reason`
    /// `"length"`): out of output tokens, or out of context window,
    /// which a thinking model fills fast. A truncated reply isn't an
    /// answer. One stopped before it said anything, all thinking, is
    /// [`Error::ThoughtOnly`] instead (#872).
    #[error("the model's reply was cut off at its output limit (finish_reason \"length\")")]
    CutOff,
    /// The provider answered, but the response cannot be interpreted
    /// as a chat-completions reply.
    #[error("uninterpretable provider response: {reason}")]
    BadResponse {
        /// Why the response was rejected.
        reason: String,
    },
    /// The model said nothing: no text, and no tool call. A small local
    /// model does this now and then; the provider asks again
    /// ([`crate::ATTEMPTS`]) before this is the answer.
    #[error("uninterpretable provider response: message has no usable content or tool calls")]
    EmptyReply,
    /// The model thought and then said nothing: its reply carries its
    /// reasoning, and no text and no tool call. A thinking model does
    /// this when its whole answer lands in its thinking, or thinks until
    /// it's cut off. The provider asks again with thinking off before
    /// this is the answer.
    #[error(
        "uninterpretable provider response: the reply was all thinking, with no content or tool calls"
    )]
    ThoughtOnly,
}

impl Error {
    /// Renders the error for the loop's `ModelFailed` reason string.
    #[must_use]
    pub fn reason(&self) -> String {
        self.to_string()
    }
}
