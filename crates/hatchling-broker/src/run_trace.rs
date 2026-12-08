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
//!
//! A call's request mostly repeats the one before it: the system prompt,
//! the conversation so far, the tool definitions. So a kept request is
//! stored as the bytes it doesn't share with the last kept request's start
//! and end ([`Shared`]), and read back byte for byte. Every
//! [`WHOLE_EVERY`]th is kept whole, so rebuilding one takes at most that
//! many steps. On WO-060's real traces this keeps a run in 11-34% of the
//! bytes it was sent.

use serde::{Deserialize, Serialize};

/// The most a run's trace keeps of its bodies, requests and replies
/// together. A call past it is noted, with its sizes, but its bodies
/// aren't kept.
pub const MAX_RUN_BYTES: usize = 8 << 20;

/// The most one body may be and be kept.
///
/// It's the egress proxy's own bound on a request and a reply
/// ([`hatchling_egress::MAX_REQUEST_BYTES`]), which no forwarded body
/// passes; and well within one sealed value.
///
/// A streamed model reply may pass it as it came, but it's kept put back
/// together, a fiftieth of that (WO-064, the run trail's `traced`); one
/// past it that won't go back together is noted without its bodies.
pub const MAX_BODY_BYTES: usize = 1 << 20;

/// Every how many kept requests one is kept whole: a request is rebuilt
/// from at most this many stored ones.
pub const WHOLE_EVERY: u32 = 16;

/// How a kept request is stored when it shares its start and end with an
/// earlier kept request: only the bytes between them are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    /// The earlier call whose request it shares them with.
    pub base: u32,
    /// How many of its first bytes are that request's first bytes.
    pub prefix: u64,
    /// How many of its last bytes are that request's last bytes.
    pub suffix: u64,
}

/// What `request` shares with `earlier`, the request of the call at
/// `base`: its longest common start, then its longest common end in what's
/// left of both. `None` when it shares nothing.
fn shared_with(base: u32, earlier: &[u8], request: &[u8]) -> Option<Shared> {
    let prefix = earlier
        .iter()
        .zip(request)
        .take_while(|(a, b)| a == b)
        .count();
    let room = earlier.len().min(request.len()).saturating_sub(prefix);
    let suffix = earlier
        .iter()
        .rev()
        .zip(request.iter().rev())
        .take(room)
        .take_while(|(a, b)| a == b)
        .count();
    (prefix > 0 || suffix > 0).then(|| Shared {
        base,
        prefix: u64::try_from(prefix).unwrap_or(u64::MAX),
        suffix: u64::try_from(suffix).unwrap_or(u64::MAX),
    })
}

/// The request rebuilt from `earlier`, what it shared with it, and the
/// `middle` bytes stored: `None` when they don't fit together, as a
/// damaged store's wouldn't.
#[must_use]
pub fn rebuilt(earlier: &[u8], shared: Shared, middle: &[u8]) -> Option<Vec<u8>> {
    let prefix = usize::try_from(shared.prefix).ok()?;
    let suffix = usize::try_from(shared.suffix).ok()?;
    let tail_from = earlier.len().checked_sub(suffix)?;
    if prefix > tail_from {
        return None;
    }
    let mut whole = Vec::with_capacity(prefix + middle.len() + suffix);
    whole.extend_from_slice(earlier.get(..prefix)?);
    whole.extend_from_slice(middle);
    whole.extend_from_slice(earlier.get(tail_from..)?);
    Some(whole)
}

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
    /// When its request is stored as what it shares with an earlier one;
    /// none when it's stored whole, or wasn't kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<Shared>,
}

impl Call {
    /// The bytes its kept bodies take: its reply, and its request less
    /// what it shares with an earlier one. 0 when they weren't kept.
    #[must_use]
    pub fn stored_bytes(&self) -> u64 {
        if !self.kept {
            return 0;
        }
        let shared = self
            .shared
            .map_or(0, |shared| shared.prefix.saturating_add(shared.suffix));
        self.request_bytes
            .saturating_sub(shared)
            .saturating_add(self.reply_bytes)
    }
}

/// A call's bodies, kept: the request, and the reply when one came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bodies {
    /// The call's place in the run.
    pub position: u32,
    /// The request body as stored: whole, or only what it doesn't share
    /// (its call's [`Call::shared`]).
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
    /// The last kept request: its call, its bytes, and how many kept
    /// requests it is from the last one kept whole, itself included.
    last: Option<(u32, Vec<u8>, u32)>,
}

impl Recorder {
    /// Notes a model call: its `request` body, its reply's status and body
    /// when one came, and when it `started` and `ended`. Its bodies are
    /// kept while each is within [`MAX_BODY_BYTES`] and the run's stay
    /// within [`MAX_RUN_BYTES`].
    pub fn call(&mut self, request: &[u8], reply: Option<(u16, &[u8])>, started: i64, ended: i64) {
        let position = u32::try_from(self.calls.len()).unwrap_or(u32::MAX);
        let reply_len = reply.map_or(0, |(_, body)| body.len());
        let shared = self
            .last
            .as_ref()
            .filter(|(_, _, since_whole)| *since_whole < WHOLE_EVERY)
            .and_then(|(base, earlier, _)| shared_with(*base, earlier, request));
        let (prefix, suffix) = shared.map_or((0, 0), |shared| {
            (
                usize::try_from(shared.prefix).unwrap_or(usize::MAX),
                usize::try_from(shared.suffix).unwrap_or(usize::MAX),
            )
        });
        let stored = request
            .get(prefix..request.len().saturating_sub(suffix))
            .unwrap_or_default();
        let size = stored.len().saturating_add(reply_len);
        let kept = request.len() <= MAX_BODY_BYTES
            && reply_len <= MAX_BODY_BYTES
            && self.bytes.saturating_add(size) <= MAX_RUN_BYTES;
        if kept {
            self.bytes = self.bytes.saturating_add(size);
            self.bodies.push(Bodies {
                position,
                request: stored.to_vec(),
                reply: reply.map(|(_, body)| body.to_vec()),
            });
            let since_whole = match (&shared, &self.last) {
                (Some(_), Some((_, _, since))) => since.saturating_add(1),
                _ => 1,
            };
            self.last = Some((position, request.to_vec(), since_whole));
        }
        self.calls.push(Call {
            position,
            started,
            ended,
            status: reply.map(|(status, _)| status),
            request_bytes: u64::try_from(request.len()).unwrap_or(u64::MAX),
            reply_bytes: u64::try_from(reply_len).unwrap_or(u64::MAX),
            kept,
            shared: shared.filter(|_| kept),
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
        assert_eq!(recorder.bytes(), 7 + 6 + 3, "\"ask \" is shared");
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
                    shared: None,
                },
                Call {
                    position: 1,
                    started: 13,
                    ended: 40,
                    status: None,
                    request_bytes: 7,
                    reply_bytes: 0,
                    kept: true,
                    shared: Some(Shared {
                        base: 0,
                        prefix: 4,
                        suffix: 0,
                    }),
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
                    request: b"two".to_vec(),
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
        // Each full and sharing nothing with the one before, so each is
        // kept whole.
        for at in 0..7_u8 {
            recorder.call(&vec![b'a' + at; MAX_BODY_BYTES], None, 0, 0);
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
        assert_eq!(MAX_BODY_BYTES, hatchling_model::MAX_REQUEST_BYTES);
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

    /// A request shares its longest common start with the one before, then
    /// its longest common end in what's left of both, and is rebuilt from
    /// them byte for byte, whatever their lengths.
    #[test]
    fn a_request_is_rebuilt_from_what_it_shares() {
        for (earlier, request, prefix, suffix) in [
            ("sys hi tools", "sys hi there tools", 8, 4),
            ("same", "same", 4, 0),
            ("aaa", "aa", 2, 0),
            ("aa", "aaaa", 2, 0),
            ("abc", "xbc", 0, 2),
            ("abc", "abx", 2, 0),
            ("", "new", 0, 0),
            ("old", "", 0, 0),
        ] {
            let shared = shared_with(3, earlier.as_bytes(), request.as_bytes());
            let expected = (prefix + suffix > 0).then_some(Shared {
                base: 3,
                prefix,
                suffix,
            });
            assert_eq!(shared, expected, "{earlier:?} then {request:?}");
            let shared = shared.unwrap_or(Shared {
                base: 3,
                prefix: 0,
                suffix: 0,
            });
            let (from, to) = (
                usize::try_from(shared.prefix).unwrap(),
                request.len() - usize::try_from(shared.suffix).unwrap(),
            );
            let middle = request.as_bytes().get(from..to).unwrap();
            assert_eq!(
                rebuilt(earlier.as_bytes(), shared, middle).as_deref(),
                Some(request.as_bytes()),
                "{earlier:?} then {request:?}"
            );
        }
        // What a damaged store would hold doesn't rebuild.
        let shared = |prefix, suffix| Shared {
            base: 0,
            prefix,
            suffix,
        };
        assert_eq!(rebuilt(b"abc", shared(2, 2), b""), None, "they overlap");
        assert_eq!(rebuilt(b"abc", shared(0, 4), b""), None, "past its end");
        assert_eq!(rebuilt(b"abc", shared(4, 0), b""), None, "past its end");
        assert_eq!(
            rebuilt(b"abc", shared(2, 1), b"x").as_deref(),
            Some(&b"abxc"[..])
        );
    }

    /// Every [`WHOLE_EVERY`]th kept request is kept whole, the rest as what
    /// they share with the one before; a call not kept is skipped over.
    #[test]
    fn every_sixteenth_kept_request_is_kept_whole() {
        let mut recorder = Recorder::default();
        let mut history = String::from("system;");
        for turn in 0..40 {
            history.push_str("turn ");
            history.push_str(&turn.to_string());
            history.push(';');
            recorder.call(format!("{history}tools").as_bytes(), None, 0, 0);
            if turn == 20 {
                recorder.call(&vec![b'x'; MAX_BODY_BYTES + 1], None, 0, 0);
            }
        }
        let (calls, bodies) = recorder.finish();
        let whole: Vec<u32> = calls
            .iter()
            .filter(|call| call.kept && call.shared.is_none())
            .map(|call| call.position)
            .collect();
        // The 16th kept after one kept whole is whole: the call not kept is
        // skipped over, so the third is at 33.
        assert_eq!(whole, [0, 16, 33]);
        assert_eq!(
            calls.get(21).map(|call| (call.kept, call.shared)),
            Some((false, None))
        );
        assert_eq!(
            calls
                .get(22)
                .and_then(|call| call.shared)
                .map(|shared| shared.base),
            Some(20),
            "the call after one not kept shares with the last kept"
        );
        assert_eq!(
            bodies.get(1).map(|kept| kept.request.len()),
            Some("turn 1;".len()),
            "only what's new is stored"
        );
        assert_eq!(
            calls.iter().map(Call::stored_bytes).sum::<u64>(),
            u64::try_from(bodies.iter().map(|kept| kept.request.len()).sum::<usize>()).unwrap(),
        );
    }

    /// A call's stored bytes: its reply, and its request less what it
    /// shares; none when it wasn't kept.
    #[test]
    fn a_calls_stored_bytes_are_what_it_keeps() {
        let call = Call {
            position: 1,
            started: 0,
            ended: 0,
            status: Some(200),
            request_bytes: 100,
            reply_bytes: 7,
            kept: true,
            shared: Some(Shared {
                base: 0,
                prefix: 60,
                suffix: 30,
            }),
        };
        assert_eq!(call.stored_bytes(), 10 + 7);
        assert_eq!(
            Call {
                shared: None,
                ..call
            }
            .stored_bytes(),
            107
        );
        assert_eq!(
            Call {
                kept: false,
                ..call
            }
            .stored_bytes(),
            0
        );
    }
}
