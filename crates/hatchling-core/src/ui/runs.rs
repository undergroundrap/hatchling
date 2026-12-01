//! The owner's runs (WO-060): what each run's model was sent and answered,
//! as the broker forwarded it, read back from its sealed trace store.
//!
//! A trace holds everything the owner said to the agent and every tool
//! result, so only the owner reads it, through `manage_runs`; no cell can.
//! A call's bodies are read in parts, base64, so any of them fits a frame.

use serde::{Deserialize, Serialize};

/// The most bytes one part of a call's body carries, before base64: a
/// part, as JSON, fits one 64 KiB frame with room to spare.
pub const TRACE_PART_BYTES: u32 = 32 * 1024;

/// The most calls one page of a run's trace lists: as JSON, well within
/// a frame.
pub const TRACE_CALLS_PAGE: u32 = 100;

/// An operation on the owner's runs (WO-060, v27).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum RunsOp {
    /// List the runs whose traces are kept, the newest first.
    List,
    /// One run's calls, in order: a page of at most [`TRACE_CALLS_PAGE`]
    /// from the call at `from`.
    Trace {
        /// The run, as listed.
        run: String,
        /// The first call's position on the page; the first page is 0.
        #[serde(default)]
        from: u32,
    },
    /// One part of one call's request or reply, each part
    /// [`TRACE_PART_BYTES`] but the last.
    Call {
        /// The run, as listed.
        run: String,
        /// The call's position in it.
        position: u32,
        /// Its request, or its reply.
        side: CallSide,
        /// Which part, from 0.
        #[serde(default)]
        part: u32,
    },
}

/// A call's request, or its reply.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CallSide {
    /// What the broker forwarded to the model's server.
    Request,
    /// What the model's server answered.
    Reply,
}

/// A run whose trace is kept.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TracedRun {
    /// Its name in the store: its cell and when it started.
    pub run: String,
    /// The chat it answered in; none for background work.
    pub chat: Option<String>,
    /// When it started, in Unix seconds.
    pub started: i64,
    /// How many model calls it made.
    pub calls: u32,
    /// The bytes of the bodies kept.
    pub bytes: u64,
}

/// One model call of a run, as the broker forwarded it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TracedCall {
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
    /// Whether its bodies were kept: a call past the run's bound, or with
    /// a body past a body's, is noted without them.
    pub kept: bool,
}

/// The result of a [`RunsOp`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum RunsResult {
    /// The runs whose traces are kept, the newest first.
    Listed {
        /// They.
        runs: Vec<TracedRun>,
    },
    /// A page of one run's calls.
    Trace {
        /// The run.
        run: TracedRun,
        /// Its calls on this page, in order.
        calls: Vec<TracedCall>,
        /// The next page's `from`; none on the last page.
        next: Option<u32>,
    },
    /// One part of a call's body.
    Part {
        /// Which part, from 0.
        part: u32,
        /// How many parts the body is; 0 for an empty body.
        parts: u32,
        /// The body's size, in bytes.
        bytes: u64,
        /// The part's bytes, base64.
        data: String,
    },
    /// No run of that name is kept, or it has no such call or part.
    NotFound,
    /// The call is noted, but that body wasn't kept: it was past a bound,
    /// or no reply came.
    NotKept,
    /// No trace is kept: tracing or scheduled work is off.
    Off,
    /// The broker couldn't read the store; its log says why.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The bounds, as `docs/local-api.md` states them.
    #[test]
    fn its_bounds_are_32_kib_parts_and_100_calls_a_page() {
        assert_eq!(TRACE_PART_BYTES, 32_768);
        assert_eq!(TRACE_CALLS_PAGE, 100);
    }

    #[test]
    fn a_part_fits_a_frame() {
        let part = usize::try_from(TRACE_PART_BYTES).unwrap();
        assert!(part.div_ceil(3) * 4 + 1024 < crate::framing::MAX_FRAME_BYTES);
    }

    #[test]
    fn a_page_of_calls_fits_a_frame() {
        let call = TracedCall {
            position: u32::MAX,
            started: i64::MIN,
            ended: i64::MIN,
            status: Some(u16::MAX),
            request_bytes: u64::MAX,
            reply_bytes: u64::MAX,
            kept: false,
        };
        let page = RunsResult::Trace {
            run: TracedRun {
                run: "r".repeat(128),
                chat: Some("c".repeat(128)),
                started: i64::MIN,
                calls: u32::MAX,
                bytes: u64::MAX,
            },
            calls: vec![call; usize::try_from(TRACE_CALLS_PAGE).unwrap()],
            next: Some(u32::MAX),
        };
        let bytes = serde_json::to_vec(&page).unwrap().len();
        assert!(bytes + 1024 < crate::framing::MAX_FRAME_BYTES, "{bytes}");
    }

    #[test]
    fn its_ops_and_results_read_as_the_docs_say() {
        let op: RunsOp = serde_json::from_value(json!({"op": "trace", "run": "r"})).unwrap();
        assert_eq!(
            op,
            RunsOp::Trace {
                run: "r".into(),
                from: 0
            }
        );
        let op: RunsOp = serde_json::from_value(
            json!({"op": "call", "run": "r", "position": 2, "side": "reply"}),
        )
        .unwrap();
        assert_eq!(
            op,
            RunsOp::Call {
                run: "r".into(),
                position: 2,
                side: CallSide::Reply,
                part: 0
            }
        );
        assert!(
            serde_json::from_value::<RunsOp>(json!({"op": "trace", "run": "r", "path": "/tmp"}))
                .is_err(),
            "no op names a path to write to"
        );
        assert_eq!(
            serde_json::to_value(RunsResult::NotKept).unwrap(),
            json!({"result": "not_kept"})
        );
        assert_eq!(
            serde_json::to_value(RunsResult::Part {
                part: 0,
                parts: 1,
                bytes: 2,
                data: "aGk=".into()
            })
            .unwrap(),
            json!({"result": "part", "part": 0, "parts": 1, "bytes": 2, "data": "aGk="})
        );
    }
}
