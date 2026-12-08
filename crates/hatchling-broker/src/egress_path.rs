//! The path a session's egress takes (WO-017, step 2): [`EgressPath`]
//! mints the cell's surrogates and forwards its requests with the
//! destination's credential put in.
//!
//! A broker serving with an egress authority gives every session its link
//! to the authority ([`crate::egress_authority::EgressLink`]): the
//! authority holds the session's surrogate key and reads each credential
//! from the vault keeper, and the broker holds neither. In-process, with
//! no authority running (as with no keeper), a session's path is a proxy
//! of the broker's own ([`hatchling_egress::Proxy`]).

use hatchling_egress::{EgressRequest, EgressResponse, Proxy};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::prices::{Offered, Told};

/// What kind of refusal a request met: what the operator is shown, and
/// whether the agent is told it was denied or that it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RefusalKind {
    /// The destination isn't on the allowlist.
    NotAllowed,
    /// The model request policy refused the request.
    Policy,
    /// The surrogate isn't valid, has expired, or isn't the peer's or the
    /// destination's.
    BadSurrogate,
    /// Anything else: the request was allowed, and failed.
    Failed,
    /// The request was allowed and sent, and no answer came in the time
    /// the broker waits for one: what was asked was still answering.
    NoAnswer,
    /// The request was in flight when its run ended (its owner's Stop, a
    /// hit, its clock), and was dropped: nobody will read its answer
    /// (#657).
    Ended,
}

/// A refused or failed egress request, and why, for the broker's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// What kind.
    pub kind: RefusalKind,
    /// Why, in words for the operator's log, never the agent's.
    pub reason: String,
    /// `OpenRouter`'s id of the call, when it named it before its answer
    /// failed: what it cost can be asked (#1054).
    #[serde(default)]
    pub call: Option<String>,
}

impl Refusal {
    /// The refusal a proxy's `error` is.
    #[must_use]
    pub fn of(error: &hatchling_egress::Error) -> Self {
        use hatchling_egress::Error as Egress;
        let kind = match error {
            Egress::DestinationDenied => RefusalKind::NotAllowed,
            Egress::PolicyRefused { .. } => RefusalKind::Policy,
            Egress::InvalidSurrogate
            | Egress::ExpiredSurrogate
            | Egress::PeerMismatch
            | Egress::DestinationMismatch => RefusalKind::BadSurrogate,
            Egress::Unfinished { id, source } => {
                return Self {
                    call: Some(id.clone()),
                    ..Self::of(source)
                };
            }
            Egress::UpstreamFailed
            | Egress::ResponseTooLarge
            | Egress::Io { .. }
            | Egress::InvalidAllowlist { .. }
            | Egress::InvalidTrustBundle { .. }
            | Egress::Random { .. } => RefusalKind::Failed,
        };
        Self {
            kind,
            reason: error.to_string(),
            call: None,
        }
    }

    /// A request that failed for `reason`.
    #[must_use]
    pub fn failed(reason: impl Into<String>) -> Self {
        Self {
            kind: RefusalKind::Failed,
            reason: reason.into(),
            call: None,
        }
    }

    /// A request dropped in flight, its run having ended.
    #[must_use]
    pub fn ended() -> Self {
        Self {
            kind: RefusalKind::Ended,
            reason: String::from("the run has ended"),
            call: None,
        }
    }

    /// A request no answer came for in the time the broker waits.
    #[must_use]
    pub fn no_answer() -> Self {
        Self {
            kind: RefusalKind::NoAnswer,
            reason: String::from(NO_ANSWER),
            call: None,
        }
    }
}

/// What the broker's log says of a request no answer came for in time.
pub const NO_ANSWER: &str = "no answer came in the time the broker waits for one";

/// Where a session's egress goes: the authority, or a proxy of the
/// broker's own.
pub trait EgressPath {
    /// Mints a surrogate for `peer_uid` to reach `destination`, living
    /// `ttl_secs`.
    ///
    /// # Errors
    ///
    /// Why it wasn't minted.
    fn mint(&self, peer_uid: u32, destination: &str, ttl_secs: u64) -> Result<String, Refusal>;

    /// Forwards `request`, presented by `peer_uid`, with its credential
    /// put in, and returns the bounded answer.
    ///
    /// # Errors
    ///
    /// Why it was refused, or failed.
    fn forward(&self, peer_uid: u32, request: &EgressRequest) -> Result<EgressResponse, Refusal> {
        self.forward_watched(peer_uid, request, &|_| {})
    }

    /// As [`Self::forward`], with a streamed model reply's count of events
    /// said to `progress` while it comes: a number, at most twice a second
    /// and once at the end, never a byte of the reply (WO-064).
    ///
    /// A `POST` sent whole is said as 0 first, before a byte of its answer
    /// is read: the broker counts a paid call that fails after it, as it's
    /// billed (WO-066). A path that never says it leaves such a call
    /// uncounted.
    ///
    /// # Errors
    ///
    /// As [`Self::forward`].
    fn forward_watched(
        &self,
        peer_uid: u32,
        request: &EgressRequest,
        progress: &dyn Fn(u64),
    ) -> Result<EgressResponse, Refusal>;

    /// What `OpenRouter` says the call it made as `id` cost: `None` when it
    /// doesn't say yet (#1054). For the broker's count alone: no cell asks
    /// it.
    ///
    /// # Errors
    ///
    /// Why it can't be asked, now or again. A path that never can be says
    /// so.
    fn cost_of(&self, id: &str) -> Result<Option<Told>, Refusal> {
        let _ = id;
        Err(Refusal::failed("this path can't ask what a call cost"))
    }

    /// The most `OpenRouter` says `model` costs, whoever it sends a call on
    /// to: `None` when it doesn't say (#1054). For the broker's count alone:
    /// no cell asks it.
    ///
    /// # Errors
    ///
    /// Why it can't be asked.
    fn price_of(&self, model: &str) -> Result<Option<Offered>, Refusal> {
        let _ = model;
        Err(Refusal::failed("this path can't ask what a model costs"))
    }
}

/// What `OpenRouter`'s `answer` about who offers `model` says it costs.
fn price_in(
    answer: hatchling_egress::Result<EgressResponse>,
    model: &str,
) -> Result<Option<Offered>, Refusal> {
    match answer {
        Ok(answer) if answer.status == 200 => Ok(crate::prices::offered(&answer.body, model)),
        Ok(_) => Ok(None),
        Err(error) => Err(Refusal::of(&error)),
    }
}

/// What `OpenRouter`'s `answer` about the call `id` says it cost, `None`
/// when it doesn't say yet: a record it hasn't made, or is too busy to
/// give, or an answer that didn't come.
fn cost_in(
    answer: hatchling_egress::Result<EgressResponse>,
    id: &str,
) -> Result<Option<Told>, Refusal> {
    match answer {
        Ok(answer) => match answer.status {
            200 => Ok(crate::prices::stated_later(&answer.body, id)),
            404 | 408 | 429 | 500..=599 => Ok(None),
            status => Err(Refusal::failed(format!(
                "OpenRouter wouldn't say what a call cost (HTTP {status})"
            ))),
        },
        Err(hatchling_egress::Error::UpstreamFailed) => Ok(None),
        Err(error) => Err(Refusal::of(&error)),
    }
}

impl<F> EgressPath for Proxy<F>
where
    F: Fn(&str) -> Option<Zeroizing<Vec<u8>>>,
{
    fn mint(&self, peer_uid: u32, destination: &str, ttl_secs: u64) -> Result<String, Refusal> {
        self.mint_surrogate(peer_uid, destination, ttl_secs)
            .map_err(|error| Refusal::of(&error))
    }

    fn forward_watched(
        &self,
        peer_uid: u32,
        request: &EgressRequest,
        progress: &dyn Fn(u64),
    ) -> Result<EgressResponse, Refusal> {
        self.forward_watched(
            peer_uid,
            request,
            &hatchling_egress::Cut::default(),
            progress,
        )
        .map_err(|error| Refusal::of(&error))
    }

    fn cost_of(&self, id: &str) -> Result<Option<Told>, Refusal> {
        cost_in(self.generation(id), id)
    }

    fn price_of(&self, model: &str) -> Result<Option<Offered>, Refusal> {
        price_in(self.offers(model), model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `OpenRouter` answers about a call is its cost, not yet known,
    /// or no use asking again (#1054).
    #[test]
    fn each_answer_about_a_calls_cost_is_read() {
        use hatchling_egress::Error as Egress;
        let answer = |status: u16, body: &str| {
            Ok(EgressResponse {
                status,
                headers: Vec::new(),
                body: body.as_bytes().to_vec(),
            })
        };
        let said = r#"{"data":{"id":"gen-1","total_cost":0.0009022}}"#;
        let told = Told {
            micro_usd: 903,
            wrote: None,
        };
        assert_eq!(cost_in(answer(200, said), "gen-1"), Ok(Some(told)));
        for (status, body) in [
            (200, "{}"),
            (200, "<html>"),
            (404, said),
            (408, ""),
            (429, ""),
            (500, ""),
            (599, ""),
        ] {
            assert_eq!(
                cost_in(answer(status, body), "gen-1"),
                Ok(None),
                "{status} {body}"
            );
        }
        assert_eq!(cost_in(Err(Egress::UpstreamFailed), "gen-1"), Ok(None));
        for status in [201, 302, 400, 401, 403, 600] {
            assert!(cost_in(answer(status, said), "gen-1").is_err(), "{status}");
        }
        assert_eq!(
            cost_in(Err(Egress::DestinationDenied), "gen-1")
                .unwrap_err()
                .kind,
            RefusalKind::NotAllowed
        );
    }

    /// What `OpenRouter` answers about a model is its price, or isn't one
    /// (#1054).
    #[test]
    fn each_answer_about_a_models_price_is_read() {
        let said = r#"{"data":{"id":"qwen/a","endpoints":[{"pricing":{"prompt":"0.000001","completion":"0.000002"},"max_completion_tokens":9}]}}"#;
        let answer = |status: u16| {
            Ok(EgressResponse {
                status,
                headers: Vec::new(),
                body: said.as_bytes().to_vec(),
            })
        };
        let price = price_in(answer(200), "qwen/a").unwrap().unwrap();
        assert_eq!((price.most, price.written), (9, 2_000_000));
        assert_eq!(price_in(answer(200), "qwen/b"), Ok(None));
        for status in [201, 302, 404, 429, 500] {
            assert_eq!(price_in(answer(status), "qwen/a"), Ok(None), "{status}");
        }
        for (error, kind) in [
            (
                hatchling_egress::Error::DestinationDenied,
                RefusalKind::NotAllowed,
            ),
            (hatchling_egress::Error::UpstreamFailed, RefusalKind::Failed),
        ] {
            assert_eq!(price_in(Err(error), "qwen/a").unwrap_err().kind, kind);
        }
    }

    #[test]
    fn each_proxy_error_is_its_refusal() {
        use hatchling_egress::Error as Egress;
        for (error, kind) in [
            (Egress::DestinationDenied, RefusalKind::NotAllowed),
            (
                Egress::PolicyRefused {
                    reason: "a model request may not use a tool the vendor runs",
                },
                RefusalKind::Policy,
            ),
            (Egress::InvalidSurrogate, RefusalKind::BadSurrogate),
            (Egress::ExpiredSurrogate, RefusalKind::BadSurrogate),
            (Egress::PeerMismatch, RefusalKind::BadSurrogate),
            (Egress::DestinationMismatch, RefusalKind::BadSurrogate),
            (Egress::UpstreamFailed, RefusalKind::Failed),
            (Egress::ResponseTooLarge, RefusalKind::Failed),
            (
                Egress::Io {
                    source: std::io::Error::other("down"),
                },
                RefusalKind::Failed,
            ),
            (
                Egress::InvalidAllowlist {
                    reason: String::new(),
                },
                RefusalKind::Failed,
            ),
        ] {
            let refusal = Refusal::of(&error);
            assert_eq!(refusal.kind, kind);
            assert_eq!(refusal.reason, error.to_string());
        }
        assert_eq!(
            Refusal::failed("gone"),
            Refusal {
                kind: RefusalKind::Failed,
                reason: String::from("gone"),
                call: None,
            }
        );
        // One that named its call first is as it would have been, with the
        // call's id.
        let named = Refusal::of(&Egress::Unfinished {
            id: String::from("gen-1"),
            source: Box::new(Egress::ResponseTooLarge),
        });
        let unnamed = Refusal::of(&Egress::ResponseTooLarge);
        assert_eq!(unnamed.call, None);
        assert_eq!(
            named,
            Refusal {
                call: Some(String::from("gen-1")),
                ..unnamed
            }
        );
    }

    /// A proxy is a path: its mint and forward, refused as their errors
    /// are.
    #[test]
    fn a_proxy_is_a_path() {
        let proxy = Proxy::new("internal:localhost:443", |_: &str| None).unwrap();
        let path: &dyn EgressPath = &proxy;
        assert_eq!(
            path.mint(1000, "elsewhere.example:443", 60),
            Err(Refusal::of(&hatchling_egress::Error::DestinationDenied))
        );
        let surrogate = path.mint(1000, "localhost:443", 60).unwrap();
        let request = EgressRequest {
            method: String::from("GET"),
            destination: String::from("localhost:443"),
            path: String::from("/"),
            headers: Vec::new(),
            body: Vec::new(),
            surrogate_b64: surrogate,
        };
        assert_eq!(
            path.forward(1001, &request).map(|answer| answer.status),
            Err(Refusal::of(&hatchling_egress::Error::PeerMismatch))
        );
    }

    /// A proxy, as a path, says how far a streamed model reply has got
    /// as it comes, then hands it back whole (WO-064).
    #[test]
    fn a_proxy_says_how_far_a_streamed_reply_has_got() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let events = b"data: {\"n\":1}\n\ndata: {\"n\":2}\n\ndata: {\"n\":3}\n\ndata: [DONE]\n\n";
        let upstream = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut byte = [0_u8; 1];
            while !seen.ends_with(b"{}") {
                stream.read_exact(&mut byte).unwrap();
                seen.push(byte[0]);
            }
            let mut reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
                events.len()
            )
            .into_bytes();
            reply.extend_from_slice(events);
            stream.write_all(&reply).unwrap();
        });
        let destination = format!("localhost:{port}");
        let proxy = Proxy::new(&format!("local-keyless:{destination}"), |_: &str| None).unwrap();
        let path: &dyn EgressPath = &proxy;
        let request = EgressRequest {
            method: String::from("POST"),
            destination: destination.clone(),
            path: String::from("/v1/chat/completions"),
            headers: Vec::new(),
            body: b"{}".to_vec(),
            surrogate_b64: path.mint(1000, &destination, 60).unwrap(),
        };
        let heard = std::cell::Cell::new(0);
        let answer = path
            .forward_watched(1000, &request, &|events| heard.set(events))
            .unwrap();
        upstream.join().unwrap();
        assert_eq!(answer.body, events);
        assert_eq!(heard.get(), 3);
    }
}
