# #846: Tidy now, the owner runs the memory loop at once

Closes [#846](https://github.com/undergroundrap/hatchling/issues/846). Asked for during WO-058's real-model trial, where each run took an hour of quiet to come, and a refused one took another chat and another hour to try again.

## What it is

- **`manage_memory`'s `run_loop` (local API v22):** makes the memory loop due now in the background clock's state, and counts the owner's asking as the activity it runs on (`background_ops::run_now`).
  - The clock starts it at its next tick, within a minute, under all its usual rules: never while a chat run is going, and counted like any run toward skipping a window refused too often (#799).
  - It runs even right after a run. Without the activity, the clock would record it as having nothing new. It rereads what it hasn't applied, so it's also how a refused run is tried again.
  - Off, nothing is made due, and the answer's `on` says so. With no schedule store it's `failed`, and asked without the store's key, `failed`.
  - It's answered `loop`, with the report as it now is. It's the owner's alone, like `set_loop`.
- **The Memory page:** a "Tidy now" button beside the loop's report and switch, shown only while the loop is on. It says "The memory loop runs within a minute, once no chat is answering. Its report here says what it did.", or, off, "turn it on to tidy now".

**Threat model:** it spends the owner's model tokens sooner, never more often than they press. It changes nothing about what the loop may apply: every claim goes through the same checks and rules.

## Tests

- **`memory_loop_report_tests.rs`:** run now makes the loop due now with the asking as its activity. Off, nothing is made due and the report says it's off. With no schedule store, or no key, `failed`.
- **`ui.rs`:** `run_loop`'s wire form.
- **`live-memory.test.mjs`:** `runLoop` and every answer it can get: on, off, failed, something else, refused.
- **`memory-page.test.mjs`:** "Tidy now" asks the broker and says its answer, and isn't offered while the loop is off.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,880 passed, 0 failed. `hatchling-dev audit`: all checks passed. `protocol-schema`: the schema matches the Rust types.
- **Hand-breaks in the broker: all 4 caught**, the report's tests run unbroken first:
  - the asking not counted as activity;
  - the loop not made due;
  - made due while off;
  - `run_loop` answered as a report.
- **Mutation on the broker's changed lines:** 5 mutants, 3 caught, 2 unviable, none missed.
- **The app** (Windows, by hand from Git Bash):
  - `npm run check`: 662 passed;
  - the live adapters' and the operator's coverage: 100% lines, branches and functions, `memory.js` listed;
  - **hand-breaks: all 4 caught**:
    - Tidy now not asking the broker;
    - offered while the loop is off;
    - its answer not kept;
    - said to run while off.
