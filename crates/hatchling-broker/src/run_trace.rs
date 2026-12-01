//! A session's model trace, as the broker forwards its calls (WO-060).
//!
//! Each model call the broker forwards for a session is noted here, in
//! order: the request body as it left the cell (after the agent's
//! redaction), the reply body as it came back (after the egress proxy's
//! scrub), its status and its times. No headers: the credential the proxy
//! swaps in at the boundary is never seen here.
//!
//! It's held in the broker's memory while the session runs, bounded at
//! [`MAX_RUN_BYTES`], and kept sealed in the trace store when the session
//! ends ([`crate::trace_store`]). Nothing a cell asks for reads it.

use serde::{Deserialize, Serialize};

/// The most a run's trace keeps of its bodies, requests and replies
/// together. A call past it is noted, with its sizes, but its bodies
/// aren't kept.
pub const MAX_RUN_BYTES: usize = 8 << 20;

/// The most one body may be and be kept: the egress proxy's own bound on a
/// request and a reply ([`hatchling_egress::MAX_REQUEST_BYTES`]),
/// which no forwarded body passes; and well within one sealed value.
pub const MAX_BODY_BYTES: usize = 1 << 20;

/// One model call, as the broker forwarded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    /// Its place in the run, from 0.
    pub position: u32,
    /// When the broker forwarded it, in Unix seconds.
    pub started: i64,
    /// When its reply came, or the broker gave up on one.
    pub ended: i64,
    /// The reply's HTTP status; none when no reply came.
    pub status: Option<u16>,
    /// The request body's size, in bytes.
    pub request_bytes: u64,
    /// The reply body's size, in bytes: 0 when none came.
    pub reply_bytes: u64,
    /// Whether its bodies were kept: not past [`MAX_RUN_BYTES`].
    pub kept: bool,
}

/// A call's bodies, kept: the request, and the reply when one came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bodies {
    /// The call's place in the run.
    pub position: u32,
    /// The request body.
    pub request: Vec<u8>,
    /// The reply body, when one came.
    pub reply: Option<Vec<u8>>,
}

/// A session's model calls, as they're forwarded.
#[derive(Debug, Default)]
pub struct Recorder {
    calls: Vec<Call>,
    bodies: Vec<Bodies>,
    bytes: usize,
}

impl Recorder {
    /// Notes a model call: its `request` body, its reply's status and body
    /// when one came, and when it `started` and `ended`. Its bodies are
    /// kept while each is within [`MAX_BODY_BYTES`] and the run's stay
    /// within [`MAX_RUN_BYTES`].
    pub fn call(&mut self, request: &[u8], reply: Option<(u16, &[u8])>, started: i64, ended: i64) {
        let position = u32::try_from(self.calls.len()).unwrap_or(u32::MAX);
        let reply_len = reply.map_or(0, |(_, body)| body.len());
        let size = request.len().saturating_add(reply_len);
        let kept = request.len() <= MAX_BODY_BYTES
            && reply_len <= MAX_BODY_BYTES
            && self.bytes.saturating_add(size) <= MAX_RUN_BYTES;
        if kept {
            self.bytes = self.bytes.saturating_add(size);
            self.bodies.push(Bodies {
                position,
                request: request.to_vec(),
                reply: reply.map(|(_, body)| body.to_vec()),
            });
        }
        self.calls.push(Call {
            position,
            started,
            ended,
            status: reply.map(|(status, _)| status),
            request_bytes: u64::try_from(request.len()).unwrap_or(u64::MAX),
            reply_bytes: u64::try_from(reply_len).unwrap_or(u64::MAX),
            kept,
        });
    }

    /// Whether no model call was noted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    /// The bytes of bodies kept.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// The calls, and the bodies kept, in order.
    #[must_use]
    pub fn finish(self) -> (Vec<Call>, Vec<Bodies>) {
        (self.calls, self.bodies)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each call is noted in order, with its status, times and sizes; one
    /// with no reply has no status and no reply body.
    #[test]
    fn each_call_is_noted_in_order_with_what_came_back() {
        let mut recorder = Recorder::default();
        assert!(recorder.is_empty());
        recorder.call(b"ask one", Some((200, b"answer")), 10, 12);
        recorder.call(b"ask two", None, 13, 40);
        assert!(!recorder.is_empty());
        assert_eq!(recorder.bytes(), 7 + 6 + 7);
        let (calls, bodies) = recorder.finish();
        assert_eq!(
            calls,
            [
                Call {
                    position: 0,
                    started: 10,
                    ended: 12,
                    status: Some(200),
                    request_bytes: 7,
                    reply_bytes: 6,
                    kept: true,
                },
                Call {
                    position: 1,
                    started: 13,
                    ended: 40,
                    status: None,
                    request_bytes: 7,
                    reply_bytes: 0,
                    kept: true,
                },
            ]
        );
        assert_eq!(
            bodies,
            [
                Bodies {
                    position: 0,
                    request: b"ask one".to_vec(),
                    reply: Some(b"answer".to_vec()),
                },
                Bodies {
                    position: 1,
                    request: b"ask two".to_vec(),
                    reply: None,
                },
            ]
        );
    }

    /// Past the run's bound, a call is still noted, with its sizes, but its
    /// bodies aren't kept; one that fits after it still is. Exactly the
    /// bound fits.
    #[test]
    fn past_the_bound_a_call_is_noted_but_its_bodies_are_not_kept() {
        let mut recorder = Recorder::default();
        let full = vec![b'x'; MAX_BODY_BYTES];
        for at in 0..7 {
            recorder.call(&full, None, at, at);
        }
        recorder.call(
            &vec![b'x'; MAX_BODY_BYTES - 10],
            Some((200, b"0123456789")),
            1,
            2,
        );
        assert_eq!(recorder.bytes(), MAX_RUN_BYTES, "exactly the bound fits");
        recorder.call(b"one more", Some((200, b"no")), 3, 4);
        assert_eq!(recorder.bytes(), MAX_RUN_BYTES);
        let (mut calls, mut bodies) = recorder.finish();
        let (calls, bodies) = (calls.split_off(7), bodies.split_off(7));
        assert_eq!(
            calls.iter().map(|call| call.kept).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(
            calls
                .last()
                .map(|call| (call.request_bytes, call.reply_bytes)),
            Some((8, 2))
        );
        assert_eq!(
            bodies.iter().map(|kept| kept.position).collect::<Vec<_>>(),
            [7]
        );
    }

    /// The bound on a body is the egress proxy's own, both ways.
    #[test]
    fn a_bodys_bound_is_the_proxys() {
        assert_eq!(MAX_BODY_BYTES, hatchling_egress::MAX_REQUEST_BYTES);
        assert_eq!(MAX_BODY_BYTES, hatchling_egress::MAX_RESPONSE_BYTES);
    }

    /// A body over [`MAX_BODY_BYTES`], request or reply, isn't kept, and
    /// doesn't count against the run's bound; one exactly at it is.
    #[test]
    fn a_body_over_its_bound_is_noted_but_not_kept() {
        let mut recorder = Recorder::default();
        let over = vec![b'x'; MAX_BODY_BYTES + 1];
        let exact = vec![b'x'; MAX_BODY_BYTES];
        recorder.call(&over, None, 1, 2);
        recorder.call(b"ask", Some((200, &over)), 3, 4);
        recorder.call(&exact, Some((200, &exact)), 5, 6);
        assert_eq!(recorder.bytes(), 2 * MAX_BODY_BYTES);
        let (calls, bodies) = recorder.finish();
        assert_eq!(
            calls.iter().map(|call| call.kept).collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(
            calls.first().map(|call| call.request_bytes),
            Some(u64::try_from(MAX_BODY_BYTES + 1).unwrap())
        );
        assert_eq!(
            bodies.iter().map(|kept| kept.position).collect::<Vec<_>>(),
            [2]
        );
    }
}
