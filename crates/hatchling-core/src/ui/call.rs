//! A call with the agent (#610): the owner talks, and hears the answers in
//! their chat read out.
//!
//! A call belongs to the connection that started it, and ends with it. What
//! the page is told of it goes to that connection only: none of it is an
//! event, none is numbered, and none is kept.

use serde::{Deserialize, Serialize};

/// The most bytes of sound one piece carries, before base64, either way.
pub const CALL_SOUND_BYTES: u32 = 32_768;

/// What a call is doing.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CallState {
    /// The voice is being made ready: what's said meanwhile is heard once it is.
    GettingReady,
    /// The owner may talk.
    Listening,
    /// What they said was sent, and the agent is at work on it. They may go
    /// on talking.
    Working,
    /// An answer is being read out. What the microphone hears isn't used.
    Speaking,
    /// The call is over, and why.
    Over {
        /// Why.
        why: CallOver,
    },
}

/// Why a call is over.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CallOver {
    /// The owner ended it.
    Ended,
    /// What turns speech into words stopped, or couldn't be started.
    ListenerStopped,
    /// What reads answers out stopped, or couldn't be started.
    SpeakerStopped,
    /// More was said than could be turned into words in time.
    TooFarBehind,
    /// The owner paused Hatchling, or it paused itself.
    Paused,
    /// Nobody said anything for ten minutes.
    LongSilence,
    /// It was as long as a call can be, just under an hour.
    TooLong,
}

/// Why an action on a call wasn't done.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CallRefusal {
    /// The voice's files aren't all here: `hatchling-broker voice on` fetches
    /// them.
    NoVoice,
    /// No voice of that name is here.
    UnknownVoice,
    /// There isn't the memory for it now.
    NoRoom,
    /// A call is on already: one at a time.
    Busy,
    /// It couldn't be started: the broker's log says why.
    Failed,
    /// Hatchling is paused.
    Paused,
    /// No call of that id is on, on this connection.
    UnknownCall,
    /// A piece of sound out of order, larger than a piece, or not base64.
    /// Those after it are taken in their own order.
    OutOfStep,
}

/// What became of what the owner said.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HeardWords {
    /// Sent in the chat, as a message of theirs.
    Sent,
    /// Not sent: an answer was read out over it, so the rest wasn't heard.
    SpokenOver,
    /// Not sent: the chat didn't take it.
    NotTaken,
}

/// What the page is told of its call.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "told", rename_all = "snake_case")]
pub enum CallUpdate {
    /// What it's doing now.
    State {
        /// The state.
        now: CallState,
    },
    /// What the owner was heard to say. Plain text, shown as text.
    Heard {
        /// The words.
        words: String,
        /// What became of them.
        became: HeardWords,
    },
    /// Sound to play.
    Speech {
        /// Its place in the call: one past the last one's, from 0.
        seq: u32,
        /// Its samples, 16-bit and little-endian, 24,000 a second, one
        /// channel, base64: at most [`CALL_SOUND_BYTES`] of them.
        data: String,
    },
    /// Nothing sent before this is played any more.
    Hush,
}
