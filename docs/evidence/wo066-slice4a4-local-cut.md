# WO-066, slice 4, fourth part B: a call cut short on a server that doesn't charge is counted

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). A model call cut off after it was sent whole was counted only when its provider charges ([wo066-slice4a4-cut-off-calls.md](wo066-slice4a4-cut-off-calls.md), [wo066-slice4a4-relay-counted.md](wo066-slice4a4-relay-counted.md)). This covers Stop pressed, no answer in time, a stream that broke off, or a Claude Code or Codex CLI hanging up through its relay. A call to a model on this machine, or any other server that doesn't charge, counted nothing. So cutting every call short got past the token limits and a run's token budget.

## What changed

- **`usage::cut_call`** counts a cut call to any server. It counts what the call sent, at a token for every three bytes, and what its stream got to, about a token each. The call is priced only when its provider charges. `count_cut` (the egress, the agent's calls) and `relayed` (a harness's) both take it.
- **`Sent::billed_most`:** when a call's usage can't be read, the most it said it may write (`max_tokens`) is counted only for a provider that charges, and at most `MOST_WRITTEN` (1,048,576). This covers three cases: a paid answer that doesn't stream, cut short; a relayed call cut short; and an answer too large to read. A server that doesn't charge bills nothing, stops when its client goes, and streams what its model thinks, so it's counted at what its stream got to.
- Before this change, a paid call through the egress that didn't stream and said a huge `max_tokens` could have been counted at that number if it was cut before its answer came. The relay already refused such a paid call.
- **Docs:** [hosted-models.md](../hosted-models.md#what-calls-cost) says a call to any other server cut off is counted in tokens alone. It also says the relay's `max_tokens` rule applies to a paid provider only. The changelog entry `changelog.d/changed-534-cutoffs.md`, for the same unreleased feature, says so too.

## Found before the gate

A fresh-context review read the first version before the gate. It found no call counted twice. An answer with an error status is still counted nothing, and a cut call with no cost adds nothing to the spend tallies. Its findings:

| Finding | Fix |
|---|---|
| A test still expected two lines in the day's file; the local call now adds a third. | Three, and the local line asserted. |
| A cut call to a local server counted `max(events, max_tokens)`. A call saying `max_tokens` 9×10¹⁸ (a prompt-injected command can send one through the relay) would fill every token limit for the month. | A server that doesn't charge is counted at its events. A paid call's most is capped at `MOST_WRITTEN`. Both are tested with 9×10¹⁸. |
| Every interrupt of a local model through the relay counted its `max_tokens` (32,000 for Claude Code) as written, though nothing was generated. | The same fix: a local server is counted at what it streamed. |
| No test showed a local cut call held to a run's token budget. | `a_run_whose_paid_calls_break_off_is_held_to_its_budget` has a local case. |
| Stale words: a test message, the egress comment, the `relayed` doc, the docs' bullet on cut calls and on the relay's `max_tokens`, and a separate changelog entry for the same unreleased feature. | Corrected; the changelog says it in the existing entry. |

Not changed: a local call cut by a failure after it was sent whole, such as a reset or a 300-second timeout, is counted at what it sent. That is real work for the server, and it counts toward a run's token budget.

## The gate

The gate ran on tree `b161ca04`, commit `c6fb17b0`, on top of main at `e031e90e` ([#1025](https://github.com/undergroundrap/hatchling/pull/1025)). It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 331 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,636 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the 128 `harness_relay::`, `usage::` and `run_trail::` tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| `billed_most`: only a provider that charges | any server | `a_call_whose_usage_cant_be_read_is_counted_at_no_more_than_it_was_billed` |
| `billed_most`: at most `MOST_WRITTEN` | uncapped | the same |
| `cut_call`: a paid answer that doesn't stream, at its most | its events | the same |
| `relayed`, cut: at its most when paid | its events | the same, and `a_relayed_call_is_counted_as_its_answer_ended` |
| `relayed`, too large to read: at its most when paid | its output | the same |
| `count_cut`: a call to a server that doesn't charge is kept | not kept | `a_paid_call_cut_off_is_counted_from_what_it_sent`, `a_paid_call_cut_off_after_it_was_sent_is_counted`, `a_run_whose_paid_calls_break_off_is_held_to_its_budget` |

The script named the two serve tests under a module they aren't in (`serve::tests`, where they're in `serve::gate_scope_tests`). So the last break was run again against them by their real path, on the same tree: both failed.

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, with `--jobs 2` and `--timeout 300`, in a checkout of its own beside the gate. It ran against the `harness_relay::`, `usage::` and `run_trail::` library tests. The two serve tests weren't in that set, under the same wrong path, but no mutant needed them.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `b161ca04` (gated) | 12 | 11 | 0 | 0 | 1 |

- **Unviable:** `handle_egress_op` replaced with `Ok(Default::default())`, which `EgressResult` doesn't have. Only a comment in it changed.

`outcomes.json` SHA-256: `95540be0cb0c93628a30c4262876b10641603527c52c16a3a1d490f7e75b1f54`. The mutation checkout and its build output were removed after the run.
