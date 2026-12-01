# WO-060, slice 4: what the model saw, in the app

Closes [#892](https://github.com/undergroundrap/hatchling/issues/892), [WO-060](../workorders/workorder-060-the-model-trace.md). Earlier slices:
- [the store](wo060-trace-store.md);
- [the owner's API, and the first real traces](wo060-runs-api.md);
- [repeated parts kept once](wo060-shared-requests.md).

## What it is

- **`LiveRuns`** (`frontend/src/adapters/live/runs.ts`) reads a run's trace through `manage_runs`. It finds the run by the cell of the record's `run_summary`, reads its calls a page at a time, and reads each body in parts.
- **Each turn** is turned into what it sent that was new, what the model thought, its answer, and the tools it asked to run. What a call "sent new" is its request's messages past what it shares from the start with the call before. The model's own earlier replies are left out, since they are the turns before it.
- **Every broker answer is said as a sentence:** off, gone, failed, refused, or something else.
- **`RunsPort`** (`frontend/src/session/runs.ts`) reaches the app as `ctx.runs`, in the live app only. The activity book now knows each run record's cell (`ActivityBook.cellOf`). The frozen protocol files are unchanged.
- **The view** (`frontend/src/features/activity/model-saw.ts`) is a "What the model saw" section at the end of a run record's summary.
  - It's read only when asked, since a trace can be long.
  - Each call is a native `details`, closed. The agent's instructions and the model's thinking are closed inside it.
  - All of it is inert text in its own direction, with hidden characters shown as code points (STYLE_GUIDE §7).
  - While reading, it shows a named progress status outside a busy skeleton region (§6). A failure says why and offers **Try again**.
  - Its styles are scoped rules in `details.css`, built from the design tokens.

## Seen on the side install

A release build of `main` (with #905, #906 and #907) ran on the side install (`/var/tmp/hfr`, gemma4:12b), with this branch's app. The harness asked "Use your computer to compute 37 * 41 and tell me the result." In the app, under the answer, **View evidence** opened the run's record, and **Show what the model saw** read its trace:

- **"What the model saw":** Call 1 (7 seconds), Call 2 (7 seconds), Call 3 (2 seconds), Call 4 (1 second), all Answered. That's four calls, as the run's summary counted.
- **Call 2:**
  - Sent "The agent's instructions (27,460 characters)", closed, and "You: Use your computer to compute 37 * 41 and tell me the result."
  - It was offered 18 tools.
  - What it thought: "I should use the `run` tool to execute a simple calculation…".
  - It asked to run `run` with `{"command":["python3","-c","\"print(37 * 41)\""]}`.
- **Call 3:**
  - Sent a tool's result: exit code 0, nothing printed, and the note #901 added: "It printed nothing. command[2] is wrapped in quote marks, and no shell reads the list to take them off…".
  - It asked to run `{"command":["python3","-c","print(37 * 41)"]}`.
- **Call 4:** the answer, "37 * 41 is 1517."

## The 37 × 41 loop, explained and fixed

Slice 2's traces ([wo060-runs-api.md](wo060-runs-api.md)) showed why gemma ran the command again: it wrapped the code in quote marks, so Python printed nothing, and it couldn't tell why. #901's fix tells it which argument is quoted. Measured with traces on the side install (gemma4:12b, the compute task):

| | Before #901 | After (10 rounds) |
| --- | --- | --- |
| Passed | 3 of 3 by the harness's old check | 10 of 10 |
| The computer itself printed 1517 | 0 of 3 | 10 of 10 |
| Model calls a run | 4, 7, 11 | 3.3 on average |
| Median time | 21 s | 6.2 s |
| Trace matched the run summary | 3 of 3 | 10 of 10 |

- **Before:** the computer never computed the answer, though every run "used the computer". The harness now reads the trace's tool results to check that.
- **One earlier 5-round run** after the fix had 4 answered, all computed by the tool. The fifth failed with three empty replies from the model on its task call (`ModelSilent`, said plainly in the chat). No trace was read, since the harness then waited only for an answer. The harness now records a failed run and reads its trace.

## Tests

- **`tests/unit/live-runs.test.mjs`** covers:
  - bytes, JSON and every message shape;
  - what each call sent new, with the model's replies left out;
  - each reply shape: thinking in `reasoning` or `reasoning_content`, tool calls with string or object arguments, and malformed;
  - each outcome;
  - a trace read across two pages, with a body in two parts, a call not kept and a reply that never came;
  - an unreadable body said on its turn while the rest reads;
  - every broker answer as a sentence;
  - an empty trace, and no second read while one is running;
  - `ActivityBook.cellOf`.
- **`tests/unit/model-saw.test.mjs`** covers:
  - no section outside the live app or for another record;
  - reading only when asked, with a retry scoped to the run;
  - progress outside the busy region;
  - each turn's parts, with the instructions and thinking closed;
  - inert text in its own direction, with a direction override shown as `⟨U+202E⟩`;
  - an empty trace.
- **`live-adapter.test.mjs`:** a run record's trace found by its cell over the fake transport.
- **`trace_store_tests.rs`:**
  - `a_runs_trace_matches_its_summarys_calls_and_thinking_off`: a call traced for every model call the summary counts, and a traced request asking for thinking off for each call it counts so;
  - `the_stores_directory_is_the_brokers_alone`: made `0700`, and a store others could read is refused.

## The gate

- **The frontend:** `npm run check` green: typecheck, lint, the design check, the protocol and seam checks, format, 702 unit tests, 310 live-adapter tests at 100% lines, branches and functions, and 16 operator tests.
- **The broker:** the pre-flight and the workspace's tests, in the PR's evidence below.
