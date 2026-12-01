# WO-061: the capability probe, once a day

Closes [#903](https://github.com/undergroundrap/hatchling/issues/903), [WO-061](../workorders/workorder-061-probe-once.md).

## What it is

- **`probe_memory`** (`crates/hatchling-broker/src/probe_memory.rs`): the broker's memory of models that passed the probe. It's a process-wide map keyed by server (the egress destination), model name and thinking setting, holding when each passed and whether that probe carried `max_tokens`. It keeps at most 32, the oldest dropped first, each for at most a day.
- **Noted in the relay:** `Trail::count` calls `probe_memory::note` for every forwarded call that got an answer. A pass is noted only when all of these hold:
  - the request is the probe exactly: one `user` message with the probe's fixed instruction, and one tool named the probe's;
  - it went to the run's own server and named the run's own model;
  - the reply's status is 200, and it calls the probe tool.
  The session's thinking setting comes from its launch config (`Trail::thinking`).
- **Told at launch:** `scheduled_run` looks up the pass, and `ScheduledRun::env` sets `HATCHLING_MODEL_PROBED` to `bounded` or `unbounded`. A subagent's launch does the same.
- **Skipped in the agent:** `Config::model_probed` is read from that variable, and anything else in it is refused. `provider()` then returns without `verify_capabilities`, setting the model client's bound with `with_bounded` as the passing probe had it.
- **Forgotten:** a run that exits `ModelIncapable`, `ToolsMisused` or `ModelSilent` forgets every pass of its model, whatever its thinking setting (`CellRun::poll`).

## Measured on the side install

A release build of this branch on the side install (`/var/tmp/hfr`, gemma4:12b, Ollama), with WO-060's traces read back for every run. Five rounds each of a one-sentence question and "use your computer to compute 37 * 41":

- **The probe ran once.** Only the first run's trace starts with the probe. The other nine runs' first call is the task.
- **10 of 10 passed.** Every trace's calls equalled its summary's, and the computer itself printed 1517 in each compute run.

| Task | Before (same harness) | After | Median calls |
| --- | --- | --- | --- |
| A one-sentence question | median 5.7 s ([WO-060](wo060-runs-api.md)) | median 3.2 s | 2 → 1 |
| 37 × 41 in the computer | median 6.2 s ([WO-060](wo060-what-the-model-saw.md)) | median 3.0 s | 3.3 → 2.4 |

The first run's 20 s includes loading the model. Its probe alone took 12 s, which the next runs no longer pay.

## Tests

- **`probe_memory_tests.rs`:**
  - `a_probe_its_model_passed_is_noted_with_its_bound`, bounded and unbounded;
  - `nothing_but_the_probe_answered_by_its_tool_is_a_pass`, with eleven ways not to be one:
    - two tools, another tool offered, other words, a system message, more than the probe;
    - another model named, another server;
    - answered in text, another tool called, the server failed;
    - not JSON;
  - `a_reply_that_is_not_json_is_no_pass`;
  - `a_pass_lasts_a_day`, including a clock set back;
  - `past_the_most_passes_the_oldest_is_dropped`;
  - `a_failure_forgets_its_models_passes_and_a_launch_is_told`;
  - `the_relay_notes_a_pass_from_what_it_forwarded`, through `Trail::count` under the run's thinking setting.
- **`run_launcher.rs`:**
  - `a_run_is_told_whether_its_model_passed_the_probe`;
  - `a_run_its_model_failed_forgets_the_models_pass`: the three failures forget; an unavailable model, another failure and success don't.
- **`cell.rs`:** `a_run_is_told_its_model_passed_the_probe` (the environment, and an older spec reading as untold).
- **The agent:**
  - `a_model_the_broker_saw_pass_is_not_probed_again` (config);
  - `a_run_told_its_model_passed_asks_no_probe` (`local_model.rs`, through the real broker's egress): no probe, `max_tokens` as recorded, and a run told nothing still asks.
- **The model client:** `a_run_told_its_model_passed_asks_as_the_probe_did`.

## The gate

On the sandbox (WSL2, `HATCHLING_REQUIRE_CELL=1`), after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,977 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 13 caught**, each an attack or a promise undone:
  - a reply in text is a pass;
  - any words make a probe;
  - any tool makes a probe;
  - a probe with more in it counts;
  - a failed probe is a pass;
  - another server's probe counts;
  - another model's probe counts;
  - a pass lasts forever;
  - passes grow without bound;
  - a failed run forgets nothing;
  - a run is never told;
  - the relay notes nothing;
  - the agent probes anyway (caught by `local_model.rs`, through the real broker).
- **Mutation** (`cargo mutants --in-diff`, the broker, the agent and the model client): 83 mutants, 61 caught, 22 unviable, 0 missed, 0 timeouts. No exclusions.
