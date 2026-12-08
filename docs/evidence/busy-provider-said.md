# The chat says when a model's provider is busy

Closes [#656](https://github.com/undergroundrap/hatchling/issues/656), and the rest of [#1066](https://github.com/undergroundrap/hatchling/issues/1066) after [busy-provider-waits.md](busy-provider-waits.md). While Hatchling waited for a provider with too many requests (HTTP 429), the chat only said "Thinking". If the run ended because of it, the owner was told to check that the model was running.

## What changed

- **While it waits,** the status line says "Model busy, waiting". The broker sees the 429 itself, and says it in the app's `agent_step` as `busy` (UI schema 36). The call that asks again, or whatever the run does next, replaces it.
- **If the run ends for it,** the owner is told:

  > The model's server (vendor/model) is turning Hatchling's requests away for now: it has too many, or your account with its provider has reached a limit or run out of credit. Try again in a while, or switch to another model in Settings.

  A `:free` model's says that those take only so many requests. It's a run failure of its own, `ModelBusy` (exit status 86), in a chat or a scheduled run, and whether it comes at the capability probe, mid-run, or as a run's time or steps run out. An answer held back on the run's last step is still given.
- **Docs:** [hosted-models.md](../hosted-models.md), [local-api.md](../local-api.md). Changelog: `fixed-656.md`.

## What's left

- A 429 that comes as an event, after the answer began, isn't shown while it's waited for. It's said if the run ends for it.
- A subagent that ends for it tells the agent that started it only its exit status, as it does for most failures.
- It hasn't been seen with a real provider's 429, which can't be caused on purpose.

## Found before the gate

A fresh-context review read the change before it was compiled. Each of these was fixed:

| Finding | Fix |
|---|---|
| A busy server on a run's last step lost an answer that was being held back. | The answer is given, and tested. |
| A 429 just after thinking was turned off was told as a model that only thinks. | It's told as busy, and tested. |
| A test's comment said it covered the broker's own limits, and it didn't. | One does. |
| Two compile and lint errors, a stale version in the docs, and no breaking-change note. | Fixed. |

## The gate

The gate ran on tree `2aba799f`, with one change made in the sandbox: `Cargo.lock` named serde_json 1.0.151, not 1.0.157, as the sandbox is offline and doesn't have the newer one. CI tests the exact tree. It ran as CI's `scripts/check.sh` does, from a `cargo clean`, under `sbx-job --cgroup`, with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,460 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |
| the frontend's checks and unit tests (on Windows) | 742 passed, 0 failed; the live adapter's coverage 100% |

Since then, one test's assertion was made stricter (below), and this record was added.

## Breaks

Each of 18 guards was broken alone on the gated tree, and 17 were caught by a test: a 429 told as a model that failed, or as thinking refused; the probe, the loop or the run failure naming another; an exit status already taken; a busy server hidden by a run's time or steps, or losing a held answer; another status, request or run said to be busy; a step that stays busy, or isn't said to be; and the owner told of a limit, a model that can't be reached, or a free model, wrongly.

One wasn't: a 429 mid-stream told as a model that failed. A test had asked only that it fail. It now asks that it's told as busy, and the break is caught, on the branch with that change: `hatchling-model`'s 138 unit tests pass without the break, and clippy is clean on both toolchains.

## Mutation

`cargo mutants --in-diff` on the gated tree missed none:

| Crate | Mutants | Caught | Unviable |
|---|---|---|---|
| `hatchling-core` (all its unit tests) | 2 | 2 | 0 |
| `hatchling-loop` (all its unit tests) | 6 | 3 | 3 |
| `hatchling-model` (all its unit tests) | 2 | 0 | 2 |
| `hatchling-agent` (the unit tests of `model` and `error`) | 4 | 1 | 3 |
| `hatchling-broker` (the unit tests of `run_trail`, `chat_run`, `app_stream` and `serve`) | 14 | 13 | 1 |
