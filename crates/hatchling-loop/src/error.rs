//! Typed errors for the agent loop.
//!
//! Two failure classes are distinguished by design: tool failures are
//! information the model can act on (they feed back as
//! `ToolResult::Err`), while loop-control failures (unknown tool,
//! invalid arguments, budget exhausted) stop the loop fail-closed.

use thiserror::Error;

/// Errors from the tool-calling loop.
#[derive(Debug, Error)]
pub enum Error {
    /// The model named a tool that is not in the registry. Nothing
    /// was executed.
    #[error("unknown tool: {0}")]
    UnknownTool(String),

    /// The model's arguments failed validation against the tool's
    /// JSON Schema. Nothing was executed.
    #[error("invalid arguments for tool {tool}: {reason}")]
    InvalidArguments {
        /// The tool that was named.
        tool: String,
        /// Why validation failed.
        reason: String,
    },

    /// The loop exceeded its step budget. Fail closed.
    #[error("loop budget exhausted after {steps} steps")]
    BudgetExhausted {
        /// How many steps ran before the bound fired.
        steps: u32,
    },

    /// The model itself failed (transport, provider error, malformed
    /// response). The loop cannot continue without a next action.
    #[error("model failed: {0}")]
    ModelFailed(String),

    /// The model's server refused the request as it was written (HTTP 400
    /// or 422): it doesn't take something it was sent, such as how hard
    /// the model was asked to think (WO-063). It isn't sent again without
    /// it: the person decides.
    #[error("model refused the request: {0}")]
    RequestRefused(String),

    /// The model's server didn't take the key it was sent (HTTP 401, 402 or
    /// 403): wrong, out of credit, or over a spending limit (#926). It
    /// isn't sent again: the person decides.
    #[error("model refused the key: {0}")]
    KeyRefused(String),

    /// The model declined to answer the request (WO-066: a Messages
    /// reply's `refusal`). It isn't asked again: rephrasing the request,
    /// or another model, may get an answer.
    #[error("model declined: {0}")]
    ModelDeclined(String),

    /// The model's server has too many requests (HTTP 429), however long it
    /// was waited for (#656). It is there: later, it may answer.
    #[error("model busy: {0}")]
    ModelBusy(String),

    /// The model's reply was cut off at its limit: out of output tokens
    /// or context window. The loop cannot continue without a whole
    /// next action.
    #[error("model failed: {0}")]
    ModelCutOff(String),

    /// The run's context is full: not even its last request, with no
    /// tools, fits the model's window with room for an answer, so
    /// nothing was sent (WO-051).
    #[error("the run's context is full: no request fits the model's window")]
    OutOfRoom,

    /// The run's time is up, and its last turn, with no tools, wasn't an
    /// answer (WO-051).
    #[error("the run's time is up, and its last turn wasn't an answer")]
    OutOfTime,

    /// The run's token budget is nearly spent, and its last turn, with no
    /// tools, wasn't an answer (WO-051).
    #[error("the run's token budget is spent, and its last turn wasn't an answer")]
    OutOfTokens,

    /// The model kept making calls that failed the same way, and its last
    /// turn, with no tools, wasn't an answer (#1051).
    #[error("the model kept repeating calls that fail, and its last turn wasn't an answer")]
    Repeating,

    /// The model answered, but with nothing: no text and no tool call,
    /// every time it was asked. The server is there; the model's reply
    /// isn't an answer.
    #[error("model failed: {0}")]
    ModelSilent(String),

    /// The model thought and then said nothing, every time it was asked,
    /// with its thinking turned off too where that could be asked for.
    #[error("model failed: {0}")]
    ModelThoughtOnly(String),

    /// A tool's execution failed. This normally feeds back to the
    /// model as `ToolResult::Err`; it surfaces as `Error` only when
    /// the failure happens outside the feedback path.
    #[error("tool {tool} failed: {reason}")]
    ToolFailed {
        /// The tool that failed.
        tool: String,
        /// Why it failed.
        reason: String,
    },

    /// Underlying I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
