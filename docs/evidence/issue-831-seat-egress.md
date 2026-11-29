# #831: a memory seat's run reaches its model

Closes [#831](https://github.com/undergroundrap/hatchling/issues/831). Found by WO-058's smoke test, before its real-model trial.

## What it was

On a real install, the memory loop (WO-058) never ran. Its seat ran as a scheduled run with no grants at all (`run_launcher::seat_request`), so its cell couldn't reach even the model's server.

A smoke test on a side install found it. That install ran main at the #804 merge, with gemma4:12b on Ollama. An hour after a short chat, the loop started its seat. The broker refused the cell's first call to the model (`denied egress op: no grant … destination="localhost:11434"`), and the cell exited 1.

Every test had passed, because the run fixture standing in for the agent's seat never called a model. And a cell that fails doesn't count toward skipping a window (#799), rightly. So the loop would have failed every quiet hour, forever, without the owner being told.

## What it is

- **A seat's run holds exactly one grant** (`run_launcher::seat_grants`): egress to the server its model is on (`model_choice::server`), and only when the operator's egress already grants that server. No vault, memory, goals or channel.
- **With no model server, or none the operator grants,** a seat holds nothing, as before.
- **The run fixture's seat calls through the broker.** Its `reach` step mints a surrogate for its model's destination, and asks for one somewhere it wasn't granted. So a real-cell test now proves the grant, not just the code that writes it.

## Tests

- **`memory_seat_tests.rs`:**
  - a seat's run reaches its model's server, and nothing else, when the operator's egress grants it;
  - with no grant for the server, nothing;
  - with no model server, nothing;
  - its session's configuration holds that one egress grant and no vault, memory, goals or channel.
- **`tests/schedule_run.rs`, in a real cell:**
  - **With the operator's grant,** the seat mints a surrogate for its model's server and is refused one for another destination, and the run ends done.
  - **Without the grant,** it reaches nothing, and the run fails.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,869 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 3 caught**, each test filter run unbroken first:
  - a seat holding no grant, caught by the unit tests and again by the run cell test;
  - a seat reaching its model without the operator's grant.
- **Mutation on the broker's changed lines:**
  - **The unit tests:** 4 mutants, 1 caught, 3 unviable.
  - **`run_launcher.rs` against `tests/schedule_run.rs`:** 4 mutants, 1 caught, 3 unviable.
  - None missed, and none timed out.
