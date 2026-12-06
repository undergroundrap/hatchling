# WO-066, slice 5, first part: each run reaches its own model's server alone

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Slice 5 lets the owner set up any number of model providers and switch between them freely. Before more than two can be set up, each run has to be held to the one it calls. This part does that for the two an install has today: the first server (`HATCHLING_SCHEDULER_MODEL_*`) and the other (`HATCHLING_SCHEDULER_MODEL_OTHER_*`).

## What changed

- **A run reaches its own model's server, and not the other's.** A run's egress grants come from its request: a chat run's from the app's API grants, a scheduled run's from its schedule. Both could hold the host of each model server the operator set up. Now, as a run's session is scoped (`run_launcher::scoped_config_with`, through the new `run_egress`), the host of every model server the operator set up (`model_choice::destinations`) is taken out of its egress grants, except the one its own model is on. Any other host it was granted stays. Nothing in the protocol or the settings changed.
- **A run reads its model once.** A launch read which model a run calls once for its cell (`scheduled_run`) and again for its session (`scoped_config`); a background loop's step read it three times, a subagent four or five. An owner switching in between could leave a run's cell told one server and its session holding the other's host. Now:
  - `CellLauncher::launch` resolves the model once, in `launch_parts`, and builds the cell and the session's configuration from it.
  - `launch_seat` takes the model the memory loop resolved, which also sized its packet for that model's window.
  - A subagent's spawn resolves it once for its cell (`child_run_with`), its session (`child_config_with`), and the scope its answer is withheld by.
  - A chat still reads the model separately to size its history (which the run then fits again), to say whether it's paid, and to name the model in a failure message. None of these change what the run reaches.
- **Docs:** [hosted-models.md](../hosted-models.md) says a switch is the next run's, and each run reaches only its own model's server. The changelog entry is `changelog.d/changed-534-run-model-host.md`, and says `seat_request`, `seat_grants` and `seat_config` now take the run's `model_choice::Server`, a breaking change for `hatchling-broker`'s callers.

The list of any number of providers is the next part (5b).

## Found before the gate

A fresh-context review read the change before the gate. It found no path by which a run reaches the other server's host. It found:

| Finding | Fix |
|---|---|
| A subagent's spawn still read the model four or five times. A switch mid-spawn could tell its cell one server while its session held only the other's host, so its calls would fail. | One reading per spawn, for its cell, its session and its withholding scope. |
| Nothing tested that a launch reads its model once: reverting `launch` would pass. | `a_switch_mid_launch_is_the_next_runs` switches the owner's server between the cell and the session being made. |
| The memory loop sized its packet from its own reading, then launched on another. | It reads once, and hands that to `launch_seat`. |
| `run_egress` was inserted between `run_artifacts` and its doc comment. | Moved back. |
| The changelog said a run reads its model "once", but a chat reads it again for its history, its cost and a failure message. | It says the cell and the session. |

Not changed: hosts are compared as written. A grant `api.openai.com:443` beside an other server at `https://API.openai.com/v1` isn't taken out; the key is sealed under the endpoint's own spelling, so it isn't swapped in there either. Only a hand-edited configuration can do that.

One more break wasn't caught when the hand-breaks were written: a subagent's session reading its model again. `a_subagent_calls_the_model_in_use_as_the_owner_chose` now makes a child from the first server after the owner switched to the other, and checks its session holds the first's host alone.

## The gate

The gate ran on the final tree, `231f1fde1f85e3a716b661495a84b98e40318609`: the change on main at `db3115be`. It ran as CI's `scripts/check.sh` does, with nextest over the workspace, then the doc tests. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. Only this record and the work order's link to it changed after the gate.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,361 passed, 0 failed, 0 skipped |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend or protocol file changed.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the broker's 2,352 library tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| A run loses the other model server's host | keeps every host it was granted | `a_run_reaches_its_own_models_server_and_not_the_others`, `a_switch_mid_launch_is_the_next_runs`, `a_subagent_calls_the_model_in_use_as_the_owner_chose` |
| A run keeps its own model's host | loses it too | the first, `a_seat_reaches_the_server_it_was_resolved_on`, `a_seat_runs_as_a_scheduled_run_reaching_only_its_model` |
| The operator's model servers are known | none is | the same three as the first |
| The other server is one of them | only the first is | the same three |
| A run is narrowed by the model it calls | by the first server, whatever it calls | `a_run_reaches_its_own_models_server_and_not_the_others`, `a_seat_reaches_the_server_it_was_resolved_on` |
| A launch's session uses the model its cell was given | reads it again | `a_switch_mid_launch_is_the_next_runs` |
| A seat is granted the server it read | the server in use | `a_seat_reaches_the_server_it_was_resolved_on` |
| A subagent's session uses the model its spawn read | reads it again | `a_subagent_calls_the_model_in_use_as_the_owner_chose` |
| A subagent thinks as the model its spawn read | as the server in use | the same |

## Mutation

`cargo mutants --in-diff` ran on the change's diff from main, on the gated tree, in a checkout of its own beside the gate, with `--jobs 2` and `--timeout 300`, against the broker's `run_launcher::`, `subagent_ops::`, `memory_seat` and `model_choice::` library tests.

| Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|
| 27 | 11 | 2 | 0 | 14 |

- **Missed by the library tests, caught by the real-cell ones:** the memory loop's `snapshot` replaced whole, answering nothing either way. Only its signature changed here; only `tests/schedule_run.rs`'s memory loop tests run it, in a real cell. Run against those, with the run fixture built (`HATCHLING_RUN_FIXTURE_BIN`), both were caught.
- **Unviable:** eleven replace a function with `Default::default()` of a type that has none (`Config`, `RunRequest`, `CellRun`, `SubagentResult`, the memory loop's run, a `ScheduleGrant`). Three replace `model_choice::destinations` with an empty set, `{""}` and `{"xyzzy"}`, written as a bare `BTreeSet` the file doesn't import, so they didn't build. Each was written by hand with the type's full path and run as a hand-break on the gated tree: each was caught by `a_run_reaches_its_own_models_server_and_not_the_others`, `a_switch_mid_launch_is_the_next_runs` and `a_subagent_calls_the_model_in_use_as_the_owner_chose`.

`outcomes.json` SHA-256: library run `1d3061713d73ec12a8129f67bb3794593d56bd4b5bc0a276576360f4e34e8025`, real-cell run `94b20f919bda2057921cabb59b64fc5c583d6245f58fccfc5c6cda5b3e7ef44b`. The mutation checkout and its build output were removed after each run.
