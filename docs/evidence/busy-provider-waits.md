# A busy model provider is waited for

Part of [#1066](https://github.com/undergroundrap/hatchling/issues/1066). When a model's provider answered HTTP 429 (too many requests), the run ended there, however far it had got. It ended four long jobs of Kimi K3.1 Pro's on 2026-12-07, and then the rest of its tests. Now the agent waits and asks again.

## What changed

- **`hatchling-model`:** an answer of 429 is asked again for as long as the `Transport` says to wait (`Transport::wait`, which says no unless a transport says otherwise). It's the same for the three APIs. One that comes as an event, after the answer began, is waited for twice at most, as the broker may count each such call as billed.
- **`hatchling-agent`:** its transport waits up to seven times: 2, 5, 10, 20, 40, 60 and 60 seconds. It waits for the provider's `Retry-After` instead if that's longer, up to two minutes. It doesn't wait for a longer one, for OpenAI's `insufficient_quota`, or in the last 30 seconds of the run's time.
- **The harness:** a run that times out while its provider is refusing calls counts as the provider's failure, not the model's.
- **Docs:** [hosted-models.md](../hosted-models.md). Changelog: `fixed-1066.md`.

Stopping a run still ends it at once, as Stop ends the cell it runs in. The broker's own limits never answer 429 to the agent, so they aren't waited for.

## What's left

- **The chat doesn't say it's waiting**, and a run that ends because of a 429 still says to check that the model is running ([#656](https://github.com/undergroundrap/hatchling/issues/656)). Both come next.
- OpenAI's `insufficient_quota`, when it comes as an event on the Responses API, and a Chat Completions stream's errors that name their code in words, aren't read as what they are. Neither was before.

It hasn't been seen with a real provider's 429, which can't be caused on purpose. The tests use a server of their own, through the real agent binary. **They ran it without the filter its cell puts on it, which refused the call it waited with: until [#1365](https://github.com/undergroundrap/hatchling/issues/1365) a real run ended at its first wait.**

## Found before the gate

A fresh-context review read the change. Each of these was fixed:

| Finding | Fix |
|---|---|
| A 429 mid-stream could be asked again seven times, and each could be counted as 64,000 tokens written. | It's waited for twice at most. |
| Waiting stopped 90 seconds before a run's end, when there was still time for an answer. | It stops 30 seconds before. |
| The harness could score a run that timed out while waiting as the model's failure. | It's the provider's. |
| Nothing tested that a run's time bounds the waits. | A test does, through the agent binary. |
| The docs said things that weren't proved. | They were taken out. |

## The gate

The gate ran on commit `7e15c25c`, tree `465f02f9`, with one change made in the sandbox: `Cargo.lock` named serde_json 1.0.151, not 1.0.157, as the sandbox is offline and doesn't have the newer one. CI tests the exact tree. It ran as CI's `scripts/check.sh` does, from a `cargo clean`, under `sbx-job --cgroup`, with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,457 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |
| the harness's own tests (on Windows, where 14 of 140 are skipped) | ok |

Since then, `main` was merged in, which changed only the harness and its results, and this record was added.

## Breaks

Each of 19 guards was broken alone on the gated tree, and each break was caught by a test: a 429 not waited for, at once or mid-stream; one mid-stream waited for without end, or only once; the transport not asked, or each wait the first; Messages or Responses not waiting; a transport that waits unless it says; the shorter wait taken, any wait waited, or the longest refused; the header read in one case only; an account out of credit waited for; what the answer said not kept; a wait too late, a run not told its end, or a wait into its last 30 seconds; and no sleep.

## Mutation

`cargo mutants --in-diff` on the gated tree:

| Crate | Mutants | Caught | Unviable | Missed | Timed out |
|---|---|---|---|---|---|
| `hatchling-model` (all its unit tests) | 21 | 19 | 1 | 1 | 0 |
| `hatchling-agent` (the unit tests of `model` and `cell`) | 22 | 13 | 8 | 0 | 1 |

The one missed changes nothing: it replaces the default `Transport::wait`, which says `false`, with `false`. The one timed out waits only for a `Retry-After` past two minutes, so its tests ran past the two minutes they're given.
