# #799: a memory loop window that keeps failing is skipped

Closes [#799](https://github.com/undergroundrap/hatchling/issues/799). Part of WO-058's list before its real-model trial.

## What it was

A memory loop run (WO-058) that failed kept nothing, so its exchanges were read again by the next one. That's right once. But if the same exchanges made every run fail, the loop retried after every quiet hour, forever, spending a run's tokens each time.

## What it is

- **Counted.** The loop's state (`memory_apply::LoopState`) counts runs in a row whose output was refused for the window read from the same place (`failing`).
- **Skipped on the third** (`MAX_FAILED_RUNS`). The window is marked read, and what was set aside of it (#797) is let go.
  - **For the owner's report:** the state keeps when it was skipped and which exchanges, never what they said (`skipped`, the newest 16). The Memory page shows it in WO-058 slice 3.
  - **For the operator:** the broker's log says each count, with numbers only.
- **Only a refusal counts** (`memory_seat::NothingCame::the_windows`): the broker refusing the output, or the seat's own check refusing it twice. Those are evidence the window is the cause.
- **Some failures never count:**
  - a run that handed nothing back;
  - a cell that failed;
  - a cell that said nothing the broker reads.
  The seat can't tell a model that's down from a window it can't handle, so these never skip what the owner said.
- **The count resets.** A window read from somewhere else starts it again, and a run that applies clears it. One with no exchange is only counted: there's nothing to skip.

## Tests

- **`memory_apply_tests.rs`:**
  - a window refused too often is skipped on the third run, with when and which exchanges kept;
  - the count starts again for a window read from elsewhere;
  - a run with no exchange is only counted;
  - the windows skipped are bounded, the newest kept;
  - the loop's state, with both, is kept sealed.
- **`memory_seat_tests.rs`:** only a refusal is the window's doing, and the reasons never carry the run's text.
- **`tests/schedule_run.rs`, in a real cell, both ways:**
  - **The seat refuses every time:**
    - runs one to three fail, the window is skipped, and run four finds nothing new;
    - what was set aside of the window is let go;
    - the next thing the owner says is read and kept, and the skip stays in the report.
  - **The seat hands nothing back:** four runs fail, and nothing is skipped or let go.
- **The run fixture** (`hatchling-adversarial`'s `run_fixture`) gained `refuse` and `unfinished` seat steps for these tests.

## The gate

On the sandbox, after a green pre-flight on each tree (fmt, clippy on 1.98.1 and 1.85.0, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,858 passed, 0 failed. `hatchling-dev audit`: all checks passed.
  - This ran on the tree before the last two changes: the seat's skip branch removed, and the cell test checking what's set aside after each run.
  - Both touch only the broker and its tests, which the final tree's pre-flight ran green.
- **Hand-breaks: all 7 caught on the final tree**, each test filter run unbroken first:
  - a count from another window going on;
  - a window never skipped;
  - the windows skipped unbounded;
  - a model that's down counting;
  - a refused run never counted;
  - a run forgetting the windows skipped;
  - a skip letting nothing go.
- **Two found gaps, both fixed:**
  - "A skip lets nothing go" was first not caught. The next run's start also lets go, so the test now checks what's set aside as each run ends.
  - Three mutants sat in a branch that only chose whether to log a skip and let go. The branch is gone: the loop now always lets go once the state is kept, which is harmless when nothing was skipped.
- **Mutation on the broker's changed lines,** on the final tree:
  - **The unit tests:** 16 mutants, 10 caught, 3 unviable, 3 missed. The three are the seat run's own functions, which only the run cell tests reach.
  - **`memory_seat.rs` against `tests/schedule_run.rs`:** 11 mutants, 7 caught, 3 unviable, 1 missed. It catches the three above, and its one miss (the reason's wording) the unit tests catch.
