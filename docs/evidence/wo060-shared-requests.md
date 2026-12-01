# WO-060, slice 3: repeated parts kept once

Part of [#892](https://github.com/undergroundrap/hatchling/issues/892), [WO-060](../workorders/workorder-060-the-model-trace.md). Earlier slices: [the store](wo060-trace-store.md), [the owner's API](wo060-runs-api.md).

## Why

Slice 2's real traces (gemma4:12b, side install) showed the system prompt and the tool definitions take 94–97% of every trace. A run reached its 8 MiB bound at about 170 calls.

The work order planned to keep those two parts once by digest. The same traces showed consecutive requests share far more than that: the whole conversation so far as well. So each request is now kept as what it doesn't share with the one before.

## What it is

- **`run_trace::shared_with`:** a request's longest common start with the last kept request, then its longest common end in what's left of both, so the two never overlap. A request that shares nothing is kept whole.
- **`Call::shared`** (`base`, `prefix`, `suffix`): what a kept request shares, and with which call. Its stored body is only the bytes between. A trace from before this slice has none, and reads as whole.
- **Every 16th kept request is kept whole** (`WHOLE_EVERY`), so rebuilding any request reads at most 16 stored ones. A call not kept is skipped over: the next one shares with the last kept.
- **Read back byte for byte:** `trace_store::rebuilt_request` walks back to a request kept whole, then forward. Any damage is refused with a message saying which kind, and nothing else is rebuilt into a request:
  - a request naming itself or a later one;
  - sharing past the earlier one's end;
  - rebuilding to a size other than the one forwarded;
  - a walk longer than 16.
- **The bytes kept** (`Call::stored_bytes`) are what the store holds: the reply, and the request less what it shares. The 8 MiB bound counts these.
- **No wire change:** `manage_runs` answers as before, and `call` gives the request as forwarded.

## Measured

Each request in slice 2's 9 real traces, against the one before it, read as a sharing request would be kept:

| Trace | Calls | Bytes forwarded | Kept now | Share |
| --- | --- | --- | --- | --- |
| compute r3 | 11 | 485,944 | 51,386 | 10.6% |
| compute r2 | 7 | 285,637 | 49,186 | 17.2% |
| file r1–r3 | 4 | about 141,000 | about 47,700 | 33.8% |
| plain r1–r3 | 2 | 46,773 | 46,689 | 99.8% |

A two-call run keeps its one full request: the first call is the capability probe, which shares nothing with it. The longer a run, the smaller its share. What it sends grows with the square of its calls, while what's kept grows with their number, plus one whole request every 16.

## Tests

- **`run_trace.rs`:**
  - `a_request_is_rebuilt_from_what_it_shares`: eight pairs, including identical requests, a shorter and a longer one, a shared end only, and empty ones; and damaged values that don't rebuild.
  - `every_sixteenth_kept_request_is_kept_whole`: whole at 0, 16 and 33, with a call not kept skipped over.
  - `a_calls_stored_bytes_are_what_it_keeps`.
  - The earlier tests, updated for requests that share.
- **`trace_store_tests.rs`:**
  - `a_runs_requests_read_back_as_forwarded_from_what_each_adds`: 40 growing requests, each read back byte for byte, kept in under a fifth of the bytes.
  - `a_damaged_request_chain_is_refused`: six kinds of damage, each refused with its own message.
  - `a_run_is_kept_whole_and_read_back` now checks a sharing request is rebuilt.
- **`serve.rs`:** `the_relay_traces_its_model_calls` checks the same request sent twice is kept the second time as nothing, sharing all of the first.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,960 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 8 caught:**
  - what's shared allowed to overlap;
  - no request kept whole again;
  - a misfit rebuilt;
  - a request naming a later one accepted;
  - a walk past 16 rebuilt;
  - a request of another size given;
  - the bytes kept counting what was forwarded;
  - a request stored whole while marked as sharing.
- **Mutation (`cargo mutants --in-diff`, the broker):**
  - **First pass:** 46 mutants, 1 missed: `base < at` as `base <= at`. A request naming itself was still refused, but by the walk's bound, with the same message. The two refusals now have messages of their own, and the test checks each.
  - **Re-run:** 43 mutants, 41 caught, 2 unviable, 0 missed, 0 timeouts.
