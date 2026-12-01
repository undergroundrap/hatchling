# WO-060, slice 2: the owner reads a run's trace

Part of [#892](https://github.com/undergroundrap/hatchling/issues/892), [WO-060](../workorders/workorder-060-the-model-trace.md). Slice 1's record: [wo060-trace-store.md](wo060-trace-store.md).

## What it is

- **`manage_runs`** (local API schema v27), the owner's alone:
  - **`list`:** the runs kept, the newest first, each with its calls and the bytes kept.
  - **`trace`:** a page of one run's calls, at most 100 (`TRACE_CALLS_PAGE`), from `from`, with `next` until the last.
  - **`call`:** one part of a call's request or reply, as the broker forwarded it, base64, 32 KiB a part (`TRACE_PART_BYTES`). An empty body is part 0 of 0.
  - Results: `not_kept` for a call noted without its bodies, or a reply that never came; `not_found`; `off` with tracing or scheduling off; `failed` when the store can't be read, with the reason only in the broker's log.
- **The owner's alone:** `Owned::Runs`, past `owned`'s refusal of any caller holding less than every grant the owner holds. The API's audit records the action's name (`manage_runs`), never its contents.
- **Never a path:** no op takes one (`deny_unknown_fields`), so the broker never writes a trace anywhere. A client reads it and writes its own file.
- **The index** now carries each run's calls and bytes kept, so `list` reads one sealed blob, not every head. An index from slice 1 reads with both at 0.

## The threat model, and what holds each defense

| Attack | Held by |
| --- | --- |
| A caller who isn't the owner reads traces | `the_runs_traces_are_the_owners_alone`: every op, from a caller with one of the owner's grants and from one with none, is `not_granted`. `only_the_sessions_end_and_the_owners_api_reach_the_store` checks the store is read only inside `owned`, past its refusal. Hand-breaks: `owned(true, …)`, and another module naming the store. |
| A cell reads a trace | Unchanged from slice 1: no session op reaches the store. The reach test still allows only `api_ops.rs`, `serve.rs` and the tests. |
| An answer too large for a frame | `a_part_fits_a_frame`, `a_page_of_calls_fits_a_frame`. Hand-breaks: a 48 KiB part, a page with no bound. |
| Export writes a trace somewhere | `its_ops_and_results_read_as_the_docs_say`: an op with a `path` is refused. Hand-break: `deny_unknown_fields` removed. |
| A body misread | `a_calls_bodies_read_back_whole_in_parts` (byte for byte across parts, a body of exactly one part, parts past the end), `an_empty_body_is_one_empty_part_and_an_unkept_call_says_so`. Hand-breaks: a missing reply read as empty, a part past the end answered, unkept calls counted in the bytes. |

## A real trace, read through the API

On the side install (`/var/tmp/hfr`, gemma4:12b, Ollama, 2026-11-30), a release build of this branch ran three tasks three times each, each in a new conversation. The measurement harness read every run's trace back through `manage_runs` (`list`, `trace`, then each call's request and reply in parts) and wrote it to a file of its own.

- **9 of 9 traces read whole.** Every trace's call count matched its run summary's `model_calls` (4, 7, 11; 4, 4, 4; 2, 2, 2).
- **What it costs to keep:** a trace is about 48 KB a call. About 46.8 KB of that is the system prompt (27.8 KB) and the 18 tool definitions (19.0 KB), sent again on every call. That's 94–97% of every trace. At that rate a run reaches the 8 MiB bound at about 170 calls. **Slice 3 (repeated parts kept once) is worth doing:** it would keep these runs in about a twentieth of the space.

### What the traces showed

- **The 37 × 41 loop, explained.** In all three runs, gemma called `run` with `["python3", "-c", "\"print(37 * 41)\""]`. No shell reads the list, so Python got the code with its quote marks, evaluated a string literal, printed nothing and exited 0. Its reasoning says the stdout is empty and it doesn't know why. In the worst run it ran the command 5 times and read the empty stdout file 3 times, then worked out 1517 itself: 11 calls against 4. The computer never computed the answer in any run, though each "used the computer". Filed as [#901](https://github.com/undergroundrap/hatchling/issues/901), with a check in code as the fix.
- **A memory-claim false positive.** The 11-call run's answer ended "(Note: I attempted to use Python…)". The memory-claim check (#811) held it as a claim that something was noted, which cost the run's 11th model call, with the full system prompt and tools. Filed as [#902](https://github.com/undergroundrap/hatchling/issues/902).
- **The capability probe on every run.** Each run's first call is the probe: 36 of the 100 seconds of model time across the 9 runs, about 3 s a run (12 s for the first, which loaded the model). For a one-sentence question, 3 s of a 5 s answer. Filed as [#903](https://github.com/undergroundrap/hatchling/issues/903).

The harness's own compute check passed all three runs, on an answer the computer never produced. Its check now has to read the trace's tool results, not the answer.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,955 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 10 caught**, each an attack or a promise undone:
  - a caller who isn't the owner reads the runs;
  - a 48 KiB part, past the frame;
  - a page of calls with no bound;
  - the runs listed oldest first;
  - a reply that never came read as empty;
  - an op that takes a field it doesn't know (a `path`);
  - tracing off answered as an empty store;
  - an unkept call counted in the bytes;
  - a part past a body's end answered;
  - another module reaching the store.
- **Mutation (`cargo mutants --in-diff`, the broker and core):**
  - **First pass:** 27 mutants, 5 missed.
    - Three were on `part_of`'s guard, and so was the one hand-break that got through: no test asked for the part after a body ending exactly on a part's end. The guard is simpler now (a part starts inside the body; an empty body has only part 0), and a test asks for that part.
    - Two were on `TRACE_PART_BYTES`: core's tests didn't pin it, and a core mutant runs only core's tests. Core now pins both bounds as the docs state them.
  - **Re-run on the fixed tree:** 23 mutants, 15 caught, 8 unviable, 0 missed, 0 timeouts.
- **The frontend:** `npm run check` green (686, 300 and 16 tests; lint and the design checks clean), with the protocol schema and generated types regenerated.
