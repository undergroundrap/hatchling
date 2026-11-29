# #804: a seat's answer fits a run's output bound

Closes [#804](https://github.com/undergroundrap/hatchling/issues/804). Part of WO-058's list before its real-model trial.

## What it was

A run's output is bounded at 16 KiB (`run_launcher::MAX_RUN_OUTPUT_BYTES`), and a run that prints more fails. A seat prints how its step ended as one JSON line, its output escaped inside. The memory loop allowed 64 claims of up to 2 KiB of words and eight 1 KiB citations each. So an honest run with a dozen long claims passed the seat's own checks, was refused at the broker as too long, and applied nothing.

A step refused twice had the same problem with its reasons: up to 16 of them, which may quote what the step was given. A control character there prints in six bytes. Past the bound, the broker saw a failed cell rather than a refusal, which #799 rightly never counts, so that window was retried forever.

## What it is

- **A budget the output is held to** (`seat::MAX_OUTPUT_BYTES`, 8,128 bytes).
  - **The check:** `seat::check`, which every seat's check runs, refuses an output past it. It says the size and the budget with the step's other reasons, so the one repair fixes them all.
  - **Why it fits:** an output that passes is a JSON text. Printed inside its ending, it at most doubles, since only `"`, `\` and the whitespace between tokens are escaped there, in two bytes each. So any output within the budget prints within `seat::MAX_ENDED_BYTES` (16 KiB).
  - **The broker's side:** the broker holds a run's output bound to at least that, as a const assertion in `run_launcher`.
- **The model is told it, as it's checked.** The memory loop's rules gain `Rule::OutputFits`, said in the step's assignment. `finish`'s schema says the budget too.
- **A refused step's reasons fit, measured** (`Ended::failed`): each is cut to 512 bytes at a character, and the last are let go until the printed line fits. The agent's cell prints its refusal through it.
- **Why the budget is enough.** The broker applies at most four merges and three checks a run, and a day's automatic keeps are bounded. So an output past about fifteen claims was mostly dropped anyway.

## Tests

- **`seat_tests.rs` (core):**
  - an output exactly at the budget is checked as any other, and one byte past it is refused, saying the budget, with the step's other reasons;
  - outputs at the budget made of what escapes most (whitespace, quotes and backslashes, four-byte characters) print within the bound, and the wrapping is within its allowance;
  - a refused step's reasons fit the bound: each is cut at a character, never inside one; the last are let go until the line fits; reasons printed at exactly the bound are kept whole; short ones stay as they are;
  - each claim and citation bound still holds at its most, and all at once is refused for the budget alone.
- **`memory_loop_tests.rs`:** the new rule is said in the assignment, its breaking output is refused with its words, it says its own limit, and `finish`'s schema says the budget.
- **`seat_tests.rs` (agent):** an output past the budget is refused in the cell with the reason, and its repair finishes. A refusal's reasons are fitted as its cell prints them.
- **`tests/schedule_run.rs`, in a real cell:** a seat's output at exactly its budget, of claims full of quotes padded with whitespace, is printed and read whole by the broker, and every claim is judged.
- **The run fixture** gained a `long` seat step for it.

## The gate

On the sandbox, after a green pre-flight on each tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,864 passed, 0 failed. `hatchling-dev audit`: all checks passed.
  - This ran on the tree before the last core change: the cut to a character made a bounded search, and a test of reasons at exactly the bound.
  - That change touches only core, whose tests the final tree's pre-flight ran green.
- **Hand-breaks: all 7 caught**, each test filter run unbroken first:
  - an output past its budget passing;
  - the budget the whole bound;
  - a reason never cut;
  - reasons never let go;
  - the agent printing reasons unfitted;
  - the cell checking no budget;
  - the schema never saying the budget.
  The five in core were caught again on the final tree.
- **Mutation on the changed lines:**
  - **The agent:** clean.
  - **Core, first:** one missed and one timeout, both in fitting a refusal's reasons.
    - The miss was `>` for `>=` in the fit loop: no test had reasons that print at exactly the bound. One does now.
    - The timeout was a step back to a character turned into an endless loop. The step is now a bounded search, which gives that mutant nothing to change.
  - **Core, on the final tree:** 24 mutants, 17 caught, 7 unviable, 0 missed, 0 timeouts.
- **The pre-flight gained a check.** A fixture that didn't compile left the old binary for the run cell tests, which then failed as if the code were wrong. The pre-flight now fails when the workspace build does, and the gate stops on it.
