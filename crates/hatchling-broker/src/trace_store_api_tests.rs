//! The owner's `manage_runs` (WO-060 slice 2), answered from the store.

use hatchling_vault::MasterKey;

use super::*;
use crate::Config;

fn store(name: &str) -> (Config, crate::api_auth::tests::Scratch, MasterKey) {
    let scratch = crate::api_auth::tests::scratch(&format!("trace-api-{name}"));
    let mut config = crate::api_auth::tests::owner_config(None);
    config.scheduler.trace = scratch.0.join("schedules.trace");
    (config, scratch, MasterKey::generate().unwrap())
}

/// A run of `calls` model calls, each asking `ask` and, but the last,
/// answered `reply`, kept as `cell`'s from `at`.
fn kept(traces: &TraceStore<'_>, cell: &str, at: i64, calls: usize, ask: &str, reply: &str) {
    let mut recorder = Recorder::default();
    for offset in 0..calls {
        let answered = (offset + 1 < calls).then_some((200, reply.as_bytes()));
        recorder.call(ask.as_bytes(), answered, at, at + 1);
    }
    traces.keep(cell, Some("local"), at, recorder, at).unwrap();
}

fn call(run: &str, position: u32, side: CallSide, part: u32) -> RunsOp {
    RunsOp::Call {
        run: run.to_owned(),
        position,
        side,
        part,
    }
}

/// The body of `run`'s call at `position`, its `side`, read from its parts
/// in order: each at most [`TRACE_PART_BYTES`], numbered as asked, and
/// summing to the size each says.
fn read_whole(
    config: &Config,
    key: &MasterKey,
    run: &str,
    position: u32,
    side: CallSide,
) -> Vec<u8> {
    let mut whole = Vec::new();
    let mut part = 0;
    loop {
        let RunsResult::Part {
            part: answered,
            parts,
            bytes,
            data,
        } = handle(config, key, &call(run, position, side, part))
        else {
            unreachable!("part {part} not read");
        };
        assert_eq!(answered, part);
        let data = base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap();
        assert!(data.len() <= usize::try_from(TRACE_PART_BYTES).unwrap());
        whole.extend(data);
        part += 1;
        if part >= parts {
            assert_eq!(u64::try_from(whole.len()).unwrap(), bytes);
            return whole;
        }
    }
}

/// The owner's `list` answers the runs kept, the newest first, each with
/// its calls and the bytes kept of it.
#[test]
fn the_owner_lists_the_runs_newest_first() {
    let (config, _scratch, key) = store("list");
    let traces = TraceStore::of(&config, &key).unwrap();
    kept(&traces, "run-a", 1000, 2, "ask", "answer");
    kept(&traces, "run-b", 1010, 1, "hello", "");
    assert_eq!(
        handle(&config, &key, &RunsOp::List),
        RunsResult::Listed {
            runs: vec![
                TracedRun {
                    run: run_name("run-b", 1010),
                    chat: Some(String::from("local")),
                    started: 1010,
                    calls: 1,
                    bytes: 5,
                },
                TracedRun {
                    run: run_name("run-a", 1000),
                    chat: Some(String::from("local")),
                    started: 1000,
                    calls: 2,
                    // The second "ask" shares all of the first.
                    bytes: 3 + 6,
                },
            ]
        }
    );
}

/// A run's trace is its calls, in order, a page at a time: each page at
/// most [`TRACE_CALLS_PAGE`], the next page's `from` given until the last.
#[test]
fn a_runs_trace_is_its_calls_a_page_at_a_time() {
    let (config, _scratch, key) = store("trace");
    let traces = TraceStore::of(&config, &key).unwrap();
    let page = usize::try_from(TRACE_CALLS_PAGE).unwrap();
    kept(&traces, "run-a", 1000, page + 3, "ask", "answer");
    let run = run_name("run-a", 1000);
    let trace = |from| {
        handle(
            &config,
            &key,
            &RunsOp::Trace {
                run: run.clone(),
                from,
            },
        )
    };
    let RunsResult::Trace {
        run: listed,
        calls,
        next,
    } = trace(0)
    else {
        unreachable!("no trace");
    };
    assert_eq!(
        listed,
        TracedRun {
            run: run.clone(),
            chat: Some(String::from("local")),
            started: 1000,
            calls: TRACE_CALLS_PAGE + 3,
            // Every reply, and "ask" whole every 16th of 103 calls: the
            // rest share all of the one before.
            bytes: u64::from(TRACE_CALLS_PAGE + 2) * 6 + 7 * 3,
        }
    );
    assert_eq!(calls.len(), page);
    assert_eq!(next, Some(TRACE_CALLS_PAGE));
    assert_eq!(
        calls.first(),
        Some(&TracedCall {
            position: 0,
            started: 1000,
            ended: 1001,
            status: Some(200),
            request_bytes: 3,
            reply_bytes: 6,
            kept: true,
        })
    );
    let RunsResult::Trace { calls, next, .. } = trace(TRACE_CALLS_PAGE) else {
        unreachable!("no second page");
    };
    assert_eq!(next, None);
    assert_eq!(
        calls.iter().map(|call| call.position).collect::<Vec<_>>(),
        [TRACE_CALLS_PAGE, TRACE_CALLS_PAGE + 1, TRACE_CALLS_PAGE + 2]
    );
    assert_eq!(
        calls.last().map(|call| call.status),
        Some(None),
        "the last had no reply"
    );
    for (from, expected) in [
        (TRACE_CALLS_PAGE + 2, 1),
        (TRACE_CALLS_PAGE + 3, 0),
        (u32::MAX, 0),
    ] {
        let RunsResult::Trace { calls, next, .. } = trace(from) else {
            unreachable!("no page from {from}");
        };
        assert_eq!((calls.len(), next), (expected, None), "from {from}");
    }
    assert_eq!(
        handle(
            &config,
            &key,
            &RunsOp::Trace {
                run: run_name("run-a", 999),
                from: 0
            }
        ),
        RunsResult::NotFound
    );
}

/// A call's request and reply read back whole, in parts of at most
/// [`TRACE_PART_BYTES`], exactly as forwarded.
#[test]
fn a_calls_bodies_read_back_whole_in_parts() {
    let (config, _scratch, key) = store("call");
    let traces = TraceStore::of(&config, &key).unwrap();
    let part = usize::try_from(TRACE_PART_BYTES).unwrap();
    let request: String = (0..part * 2 + 17)
        .map(|at| char::from(b'a' + u8::try_from(at % 26).unwrap()))
        .collect();
    let reply = "x".repeat(part);
    kept(&traces, "run-a", 1000, 2, &request, &reply);
    let run = run_name("run-a", 1000);
    assert_eq!(
        read_whole(&config, &key, &run, 0, CallSide::Request),
        request.as_bytes()
    );
    assert_eq!(
        read_whole(&config, &key, &run, 0, CallSide::Reply),
        reply.as_bytes(),
        "a body of exactly one part is one part"
    );
    let RunsResult::Part { parts, .. } =
        handle(&config, &key, &call(&run, 0, CallSide::Request, 2))
    else {
        unreachable!("no last part");
    };
    assert_eq!(parts, 3);
    assert_eq!(
        handle(&config, &key, &call(&run, 0, CallSide::Reply, 1)),
        RunsResult::NotFound,
        "a body ending on a part's end has no part after it"
    );
    for past in [3, u32::MAX] {
        assert_eq!(
            handle(&config, &key, &call(&run, 0, CallSide::Request, past)),
            RunsResult::NotFound,
            "part {past}"
        );
    }
    assert_eq!(
        handle(&config, &key, &call(&run, 1, CallSide::Reply, 0)),
        RunsResult::NotKept,
        "no reply came"
    );
    assert_eq!(
        handle(&config, &key, &call(&run, 2, CallSide::Request, 0)),
        RunsResult::NotFound,
        "no such call"
    );
    assert_eq!(
        handle(&config, &key, &call("run-z@1", 0, CallSide::Request, 0)),
        RunsResult::NotFound,
        "no such run"
    );
}

/// An empty body is one empty part; a call noted past a bound has no
/// bodies to read.
#[test]
fn an_empty_body_is_one_empty_part_and_an_unkept_call_says_so() {
    let (config, _scratch, key) = store("empty");
    let traces = TraceStore::of(&config, &key).unwrap();
    let mut recorder = Recorder::default();
    recorder.call(b"ask", Some((200, b"")), 1000, 1001);
    let big = vec![b'a'; crate::run_trace::MAX_BODY_BYTES + 1];
    recorder.call(&big, Some((200, b"ok")), 1001, 1002);
    traces.keep("run-a", None, 1000, recorder, 1000).unwrap();
    let run = run_name("run-a", 1000);
    assert_eq!(
        handle(&config, &key, &call(&run, 0, CallSide::Reply, 0)),
        RunsResult::Part {
            part: 0,
            parts: 0,
            bytes: 0,
            data: String::new()
        }
    );
    assert_eq!(
        handle(&config, &key, &call(&run, 0, CallSide::Reply, 1)),
        RunsResult::NotFound
    );
    for side in [CallSide::Request, CallSide::Reply] {
        assert_eq!(
            handle(&config, &key, &call(&run, 1, side, 0)),
            RunsResult::NotKept
        );
    }
    // A call noted without its bodies adds nothing to the bytes kept.
    let RunsResult::Listed { runs } = handle(&config, &key, &RunsOp::List) else {
        unreachable!("not listed");
    };
    assert_eq!(
        runs.iter()
            .map(|run| (run.calls, run.bytes))
            .collect::<Vec<_>>(),
        [(2, 3)]
    );
    let RunsResult::Trace { run: whole, .. } =
        handle(&config, &key, &RunsOp::Trace { run, from: 0 })
    else {
        unreachable!("no trace");
    };
    assert_eq!((whole.calls, whole.bytes), (2, 3));
}

/// With tracing off there is nothing to read; a store its key doesn't
/// open fails, and the caller is told only that.
#[test]
fn off_is_off_and_an_unreadable_store_fails() {
    let (mut config, _scratch, key) = store("off");
    let traces = TraceStore::of(&config, &key).unwrap();
    kept(&traces, "run-a", 1000, 1, "ask", "");
    let other = MasterKey::generate().unwrap();
    assert_eq!(handle(&config, &other, &RunsOp::List), RunsResult::Failed);
    config.scheduler.trace = std::path::PathBuf::new();
    assert_eq!(handle(&config, &key, &RunsOp::List), RunsResult::Off);
}
