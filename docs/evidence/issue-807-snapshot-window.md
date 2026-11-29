# #807: the memory loop's snapshot is sized to the model's window

Closes [#807](https://github.com/undergroundrap/hatchling/issues/807). Part of WO-058's list before its real-model trial.

## What it was

The memory loop's snapshot (WO-058) was bounded at a fixed 96 KiB, about 32,000 tokens at three bytes a token, before the seat's prompt and turns. A chat run's history is sized to the model's declared window (#595), but the snapshot wasn't. On a small local model, every run overflowed the window and failed. Its step handed nothing back, which #799 rightly never counts, so it was retried after every quiet hour, forever.

## What it is

- **Sized to the model's declared window** (`memory_loop::snapshot_bytes`). The seat runs on the scheduler's model (`model_choice::server`), as a scheduled run does, and its declared window sizes the snapshot.
  - **What's set aside first:** the seat's brief, which is the memory prompt, the assignment and `finish`'s schema, measured from the real ones (`memory_seat::brief_bytes`). Then room for its tools' definitions, one output at its budget (#804), and its turns.
  - **The records' share:** half of what's left, as the chat's history takes half, within the 96 KiB the cell's environment allows.
- **No window declared:** the chat's own default, its history and earlier bytes with no window known (32 KiB).
- **A window too small to leave 4 KiB for the records:** the loop doesn't run on that model. The broker's log says why, and what's unread stays unread for a model that can, rather than failing every hour.
- **A small budget still reads a few exchanges at a time** (`memory_loop::snapshot_within`). Memories take at most half of it, and each record's text at most a quarter. What doesn't fit is left for the next run.

With the seat's real brief, a 32K window runs the loop and an 8K one doesn't.

## Tests

- **`memory_loop_tests.rs`:**
  - the snapshot is sized to the model's window: none at 8K, half of what's left past the reserve at 32K, the most at 128K, and the chat's default with no window;
  - the least exactly: a window that leaves it runs, and one two tokens smaller doesn't;
  - a bigger brief leaves less;
  - a small budget reads a few exchanges at a time: memories within half, each text within a quarter, the rest left, and a budget past the most held to it.
- **`memory_seat_tests.rs`:** with the seat's real brief, a 32K window runs the loop and an 8K one doesn't.
- **`tests/schedule_run.rs`, in a real cell:** on a model declaring an 8K window, the loop runs nothing and its state reads nothing. On one declaring 32K, it reads and keeps.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,868 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 8 caught**, each test filter run unbroken first:
  - no window taking the most, not the chat's default;
  - the output not reserved;
  - the records taking all that's left;
  - a window too small still running;
  - a budget past the most used;
  - a record's text not cut to the budget;
  - memories taking the whole budget;
  - the seat ignoring the model's window.
- **Mutation on the broker's changed lines:** together the two passes leave no surviving mutant.
  - **The unit tests:** 27 mutants, 25 caught, 2 missed. The two are the seat's snapshot function, which only the run cell tests reach.
  - **`memory_seat.rs` against `tests/schedule_run.rs`:** 4 mutants, 2 caught (those two), 2 missed. Those two are `brief_bytes` replaced with 0 and with 1, which the unit tests catch through the real-brief test.
