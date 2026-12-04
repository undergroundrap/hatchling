# WO-066 slice 2, second part: the setting that chooses the Messages provider

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s second slice adds a provider for Anthropic's Messages API. [The first part](wo066-slice2a-messages-provider.md) was the provider itself, used by nothing. This second part lets a setting choose it, carries that choice to every run, and proves a run end to end through the real broker and egress proxy. It also says a model that declines as that.

## What changed

- **`hatchling_core::ModelApi`** names the API a model's server speaks: `chat-completions`, the default and what every install spoke before, or `messages`. It's read exactly, as `ModelReasoning` is. An unknown, empty or differently spelt value fails closed.
- **The broker's settings:**
  - `HATCHLING_SCHEDULER_MODEL_API` is the first server's. An unknown, empty or non-UTF-8 value stops the broker.
  - `HATCHLING_SCHEDULER_MODEL_OTHER_API` is the second server's. An empty value is unset, as the second server's other settings are.
- **The choice goes where the thinking setting goes:**
  - the server runs use, after the owner's switch (`model_choice::Server.api`);
  - each run, kept with it (`ScheduledRun.model_api`). A run kept from before reads as chat completions;
  - the run's cell, as `HATCHLING_MODEL_API`, set only for `messages`.
- **The agent builds the provider it names** (`Cell::provider`). Both are checked by the capability probe, and a run told its model passed asks none, on either API.
- **Switching** (`model_switch`):
  - `use-hosted` and `use-local` switch to servers that speak chat completions, so they clear the setting;
  - a switch to a server already set up, as the current one or the other, keeps the API that server speaks;
  - the server switched from keeps its API as the other's.
- **Probe memory** ([WO-061](../workorders/workorder-061-probe-once.md)) learns Messages. A pass is read in the API's own shape, the probe's tool call or its streamed reply, and keyed by the API too, so one API's pass is never the other's.
- **A model that declines** (`stop_reason: "refusal"`) is a failure of its own:
  - `hatchling_loop::Error::ModelDeclined`, `hatchling_agent::Error::ModelDeclined`, and `RunFailure::ModelDeclined`, exit status 84;
  - it holds on a run's last step, and on its last turn at a time or step limit;
  - the chat says the model declined, that its provider says so when a request goes against its rules or looks as if it might, and that asking another way or another model may help. Before this, it was said as a model Hatchling couldn't reach, with a pointer to `doctor`.
- **Docs:** `docs/hosted-models.md` has a section on setting up Anthropic's API by hand. Presets, the installer's choice and a spend limit are later slices.

## End to end

`crates/hatchling-agent/tests/local_model.rs` runs the real agent in a real cell through the real broker and its egress proxy, against a stand-in Messages server on loopback that streams server-sent events, as the chat-completions tests' server does:

| Test | Proves |
|---|---|
| `a_task_runs_end_to_end_over_the_messages_api` | Every request is `POST /v1/messages`, with the reviewed `anthropic-version`, no credential header, `stream`, `max_tokens` and no `tool_choice`. The model calls two tools at once; its turn goes back with its signed thinking unchanged and its calls by their own ids; both results come first in the next message, by those ids, a failed one marked `is_error` |
| `a_model_that_declines_over_messages_is_said_as_declining` | A decline mid-run ends the run as declined, and the model isn't asked again |
| `a_messages_run_told_its_model_passed_asks_no_probe` | No probe is sent |

## Found before the gate

A fresh-context review of the draft found these, each now fixed and tested:

| Found | Fix |
|---|---|
| The broker never noted a Messages model's pass of the probe, so every Messages run would have paid for one | Probe memory reads both shapes and keys by API (`a_messages_probe_is_read_in_its_own_shape_and_kept_apart`) |
| `use-hosted --endpoint` to a server already set up for Messages dropped its API | A switch to the current or the other server keeps its API (`a_messages_servers_api_goes_with_it`) |
| A decline on a run's last step, or its last turn at a limit, was said as the limit | Said as a decline (tests in `runner.rs`) |
| The second server's API read a non-UTF-8 value as unset while the code claimed to refuse it | The claim is gone; the first server's API refuses one, as its thinking does (`each_servers_api_is_read_exactly`) |

## The gate

Tree `27347dc5`, commit `a99a1a3b`, on WSL2 Ubuntu (`sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`), from a clean build. The sandbox's own tree id is `a8cee9eb`: every blob is the same, and 17 files differ only in the executable bit the Windows tar gave them.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 315 passed, 0 failed |
| `hatchling-loop` | 72 passed, 0 failed |
| `hatchling-egress` | 179 passed, 0 failed |
| `hatchling-model` | 99 passed, 0 failed |
| `hatchling-agent`, its end-to-end tests included | 319 passed, 0 failed |
| `hatchling-broker` | 2544 passed, 0 failed |

## Mutation

`cargo mutants --in-place --in-diff <each crate's diff against wo066-messages>`, crate by crate, on the tree before the last test (`d3d5a8f6`). The agent's mutants ran with `-- --lib --test local_model`, so the Messages end-to-end tests faced them; the others ran with `-- --lib`.

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `hatchling-core` | 7 | 7 | 0 | 0 | 0 |
| `hatchling-loop` | 3 | 1 | 0 | 0 | 2 |
| `hatchling-model` | 1 | 0 | 0 | 0 | 1 |
| `hatchling-agent` | 21 | 11 | 0 | 0 | 10 |
| `hatchling-broker` | 73 | 56 | 2 | 0 | 15 |

The broker's run took 59 minutes. Its `outcomes.json` SHA-256 is `7f3ccaad4b28499bed32370cc529f74ceb39faf4b70e5e992a7f2060b4728e4a`.

**The two missed were one gap.** Each deleted the API from a session's config:
- the run's own session, in `scoped_config`;
- a subagent's, in `child_config`.

With either deleted, a subagent of a Messages run would have called its model over chat completions. `a_messages_runs_subagents_speak_messages` now follows the API from a run's session to its subagent, and to that subagent's child.

**Proof the test closes it, on the gated tree:**
- With each line deleted by hand, the test fails (`left: ChatCompletions, right: Messages`). Restored, it passes.
- Both mutants, run again with cargo-mutants, are caught. That run's `outcomes.json` SHA-256 is `db64bfe0b1c3a1dd97d057f53529ce6e21b513a084eac36f06b6a0fe3a5c76a7`.

That rerun covered every field deletion in the two files, so it also reached lines this change doesn't touch. It found three mutants there, which are on main as they stand: two `model_context_window` deletions (one equivalent) and `vault_grants` in `launch_cell`. They're [#1000](https://github.com/undergroundrap/hatchling/issues/1000).
