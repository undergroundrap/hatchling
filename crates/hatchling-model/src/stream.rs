//! A chat-completions reply sent as server-sent events (WO-064), put back
//! together: [`hatchling_core::chat_stream`], which the egress authority
//! uses too, with its errors as the provider's.

use serde_json::Value;

pub use hatchling_core::chat_stream::{MAX_STREAMED_TOOL_CALLS, is_stream};

use crate::Error;

/// The JSON reply the stream `body` makes, put back together
/// ([`hatchling_core::chat_stream::assemble`]).
///
/// # Errors
///
/// [`Error::BadResponse`] when the stream isn't one;
/// [`Error::FailedMidStream`] for an error the provider sent mid-stream.
pub fn assemble(body: &[u8]) -> Result<Value, Error> {
    hatchling_core::chat_stream::assemble(body).map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream that isn't one is a bad response, and an error sent
    /// mid-stream is that, with the status it stands for.
    #[test]
    fn a_streams_errors_are_the_providers() {
        assert!(matches!(
            assemble(b"data: {not json\n\n"),
            Err(Error::BadResponse { .. })
        ));
        assert!(matches!(
            assemble(b"data: {\"error\":{\"code\":502,\"message\":\"gone\"}}\n\n"),
            Err(Error::FailedMidStream {
                status: Some(502),
                ..
            })
        ));
        let reply = assemble(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        );
        assert_eq!(
            reply
                .ok()
                .and_then(|reply| reply.pointer("/choices/0/message/content").cloned()),
            Some(Value::from("hi"))
        );
    }
}
