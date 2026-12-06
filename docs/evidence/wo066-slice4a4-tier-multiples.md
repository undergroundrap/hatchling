# WO-066, slice 4, fourth part B: a dearer-tier reply is counted at its tier

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). An account can be set to run its calls at a dearer tier by default. Hatchling refuses a call that asks for one, but a reply that says it ran at one was counted at its provider's dearest listed price, the dearest *standard* price. OpenAI's pricing page, read 2026-12-05, lists Fast (named Priority before) at 2x the standard price, and Ultrafast at 3x through 2027-02-28 and 6x from 2027-03-01. So a Fast call on a pro model, or an Ultrafast call on `gpt-6.2-astra`'s long context from March, cost more than the dearest standard price it was counted at.

## What changed

- **`prices::at_tier`** prices a reply at the tier it says it ran at:
  - OpenAI's `fast` or `priority`: 2x its model's price (`FAST`), long context included.
  - OpenAI's `ultrafast`: 6x (`ULTRAFAST`). That's its price from 2027-03-01; until then it's 3x, so the count is over the bill, never under.
  - A model off the list: its provider's dearest, times the tier's multiple.
  - An OpenAI tier whose price isn't known: its dearest, at 6x, the largest multiple known. Anthropic's tiers and any other provider's: its dearest, as before. Each of these is marked unlisted.
- **`usage::read_reply`** reads the tier (`dearer_tier`, which replaces `standard_tier` with the same reading) and prices by it. The regional 1.1x is applied after, as before.
- **`chat_stream::assemble`** keeps the `service_tier` the last chunk that says one carries. Before, a streamed chat-completions reply was put back together without it, so its tier was never read.
- **Docs:** [hosted-models.md](../hosted-models.md#what-a-paid-call-may-ask-for), the `metered` and `usage` module docs, and a dated note on OpenAI's tiers in the work order. The unreleased changelog entry `changed-534-metered.md` is amended, since this is the same unreleased feature.

## Found before the gate

A fresh-context review read the change before the gate. It found no path the change counts below the bill, and that `dearer_tier` reads a reply as `standard_tier` did. It found:

| Finding | Fix |
|---|---|
| A streamed chat-completions reply lost its `service_tier` when put back together, so a call on an account set to Fast counted at the standard price. Older than the change. | `chat_stream::assemble` keeps it; a core test and a usage test hold it. |
| No test priced the cache's parts at a tier, a regional host at a tier, or a reply that says one tier at its root and another in its usage. | Each has a test. |
| The docs said every call at a dearer tier is counted at it, and "the prices are the standard tier's". | The docs say a reply that says its tier is counted at it. |
| `at_tier`'s last arm matched any provider. | It names Anthropic and OpenRouter, so a new provider has to be priced. |

## The gate

The gate ran on tree `97469618`, commit `c7b5e0dc`: the change merged with main at `7e499c12`, after #1029 landed. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The change on its own (tree `907e3ac8`, commit `f96219d6`, on main at `84040f18`) passed the same gate first, with the broker at 2,644 tests. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 332 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,654 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

## Hand-breaks

Each guard was broken alone on both gated trees, and every break failed a test on each. The tree was then restored. Unbroken, the 70 `usage::` and `prices::` broker library tests and the 8 `chat_stream::` core tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| `FAST` is 2 | 1 | `a_dearer_tier_is_priced_at_its_multiple`, `a_dearer_tier_in_the_reply_is_priced_at_that_tier`, `a_regional_call_is_kept_at_a_tenth_more` |
| `ULTRAFAST` is 6 | 3 | the first two |
| `at_tier` multiplies | doesn't | all three |
| `priority` is read as Fast | only `fast` | the first two |
| Ultrafast is its model's price, times 6 | the dearest, times 6 | the first two |
| An unknown OpenAI tier is the dearest at 6x | at 1x | the first two |
| `read_reply` prices at the tier | at the dearest | `a_dearer_tier_in_the_reply_is_priced_at_that_tier`, `a_regional_call_is_kept_at_a_tenth_more` |
| A tier that isn't a string is dearer | standard | `a_dearer_tier_in_the_reply_is_priced_at_that_tier` |
| Each standard tier is standard | only `default` | the same |
| A stream keeps its tier | drops it | `the_tier_a_stream_ran_at_is_kept`, and `a_dearer_tier_in_the_reply_is_priced_at_that_tier` through the broker |
| A stream keeps the last tier said | the first | `the_tier_a_stream_ran_at_is_kept` |

## Mutation

`cargo mutants --in-diff` ran on the change's own diff from main (tree `907e3ac8`); the merge with main brought in no line of it, in a checkout of its own beside the gate, with `--jobs 2` and `--timeout 300`: on the broker against the `usage::` and `prices::` library tests, and on the core against the `chat_stream::` tests.

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `hatchling-broker` | 10 | 9 | 0 | 0 | 1 |
| `hatchling-core` | 4 | 4 | 0 | 0 | 0 |

- **Unviable:** `at_tier` replaced with `Default::default()`, which `Cost` doesn't have.

`outcomes.json` SHA-256: broker `cd46545de1215820e0ba29aadcdaee89970fae3bf28c0e9f4dcd4b0096cf80ec`, core `bcc1fd66b61548c54053012694a8f5923e40870d1de225450ad412ee1ac01537`. The mutation checkout and its build output were removed after the run.
