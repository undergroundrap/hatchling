# WO-066: an OpenRouter reply that ended early counts at what it cost

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)), part of [#1054](https://github.com/undergroundrap/hatchling/issues/1054). OpenRouter states a call's cost at the end of its reply. One that ended before that was counted from its bytes at the dearest price on the list. On 2026-12-07, one such reply in a run of MiniMax M3.1 Flash counted as about $1.60, in a run that had cost about 13 cents by our estimate, and reached the $1 limit.

## What OpenRouter says later

Checked on 2026-12-07 with an ordinary key, `GET /api/v1/generation?id=` with the id from the reply's `X-Generation-Id` header:

| Call | At first | Then |
|---|---|---|
| Qwen4 35B A3B, read to its end | 404 at 0.2 s | 200 at 6.9 s: $0.00054246, the cost its reply stated |
| Qwen4 35B A3B, left after 60 events | 404 at 0.3 s | 200 at 16.4 s: $0.00036738, for 1,018 tokens written |
| MiniMax M3.1 Flash, left after 60 events | 404 at 0.3 s | 200 at 6.9 s: $0.00090225, for all 1,500 tokens it was let write |

So a reply that's left is still billed, sometimes whole, and OpenRouter's record says for how much.

## What changed

- **`usage::count_asking`** asks what a call cost when OpenRouter's answer is a success and doesn't say, by the id in that answer's own headers. What it's told is counted; with no answer, the call is counted as before. A `:free` model's call is never asked about, and one whose reply can't be read now counts nothing, where it counted at the dearest.
- **`serve::cost_later`** asks every 2 seconds, at most 15 times and for about 45 seconds. A cost of $0 may be one not worked out yet, so it's believed only once it's said three times in a row. The call's estimate stays held against the limits meanwhile, and its reply waits. The owner's Stop ends the asking.
- **`Proxy::generation`** makes the request. All of it but the id is fixed, and the id is held to `gen-` and letters, digits and hyphens. It goes only to `openrouter.ai:443`, as the operator allows it, at the addresses pinned for it, and is let go after 10 seconds.
- **The egress authority** makes it for the broker (`Request::Cost`), only where the operator grants OpenRouter to agents, and answers with the cost alone (`Reply::Cost`). No cell can ask.
- **`prices::stated_later`** reads the cost, with the provider's charge for a call on the owner's own key, and only of the call asked about.
- **Docs:** [hosted-models.md](../hosted-models.md#what-calls-cost), [security/README.md](../security/README.md#what-leaves-the-machine) and the release security checklist's item 7. Changelog: `fixed-1054.md`.

## What's left

- A call that fails partway, or that the owner stops, is still counted high: up to about $283 for a failed one to a model not on the list. Its id isn't known to the broker. Nor has a call in flight a closer estimate. Both are the rest of #1054.
- A broker that stops while it asks loses that call's count, as one that stops during a call does.
- The asking takes from the run's time.

## Found before the gate

A fresh-context review read the change before the gate. It found no deadlock and no way for a cell to use the request. It found these, each fixed:

| Finding | Fix |
|---|---|
| A `:free` model's reply that ended early was asked about, with a wait of 30 seconds, as its model isn't read from such a reply. | The model asked for is taken when it's `:free`. |
| A cost of $0 waited out every ask, and one first said at the last ask was believed. | Believed once it's said three times in a row. |
| The docs said a reply that "broke off" is asked about, which is also what they call one that failed. | They say one its provider ended early. |
| The list of what leaves the machine didn't have this request. | It does. |
| Lints; a warning logged when a run was stopped; a test of the time limit that an instant failure would pass. | Fixed. |

It also found that a whole answer that doesn't state its cost, held near the end of a run's time, could be lost. That's left: none has been seen, and an answer that ended early is tried again.

## The gate

The gate ran on commit `0f5c2db3`, tree `efbfbbc9`, with one change made in the sandbox: `Cargo.lock` named serde_json 1.0.151, not 1.0.157, as the sandbox is offline and doesn't have the newer one. CI tests the exact tree. It ran as CI's `scripts/check.sh` does, from a `cargo clean`, under `sbx-job --cgroup`, with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,447 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

CI passed all 26 checks on `0f5c2db3`. Since then, the only changes are a test's new assertions, for what mutation found below, and this record and its link.

## Breaks

Each of 19 guards was broken alone on the gated tree, and each break was caught by a test: an id of any letters or length; a local server asked with the key; an ask with no end; an ask where no grant gives OpenRouter; another call's cost taken; the charge on the owner's own key left out; a refusal asked again, or a record not made yet not asked again; $0 believed at once, or said apart; a cost asked once, past its time, or never; a free model asked about, or its unread reply priced; a stated cost asked about; and the id's header matched in one case only.

## Mutation

`cargo mutants --in-diff` on the gated tree:

| Crate | Mutants | Caught | Unviable | Missed |
|---|---|---|---|---|
| `hatchling-egress` (all its unit tests) | 12 | 10 | 2 | 0 |
| `hatchling-broker` (the unit tests of `usage`, `prices`, `serve`, `run_trail` and the egress modules) | 77 | 66 | 7 | 4 |

Three of the four are the answer of a path that can't ask (`EgressPath::cost_of`'s default). A test now asserts it's a failure. The fourth only changes whether a line is logged.
