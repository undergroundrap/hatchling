# WO-066: an OpenRouter call that failed partway counts at what it cost

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)), part of [#1054](https://github.com/undergroundrap/hatchling/issues/1054), after [wo066-cost-asked-later.md](wo066-cost-asked-later.md). When a call's answer broke off, couldn't be read or ran past its bound, the call was counted at the most it might have cost: about $283 and 1,048,576 tokens for an OpenRouter model not on the price list. Now the broker asks OpenRouter what it cost, as it already does for a reply that ended early.

## What changed

- **`hatchling-egress`** reads the call's id from the answer's headers. If a `POST`'s answer fails after they came, the failure is an `Error::Unfinished`, with the id and how it failed. It's shown as the failure alone. The id is held to `gen-` and letters, digits and hyphens.
- **`Refusal`** carries the id to the broker over the authority's link, with the same kind and reason as before. The cell is told nothing more.
- **`usage::count_cut`** asks what the call cost, at OpenRouter alone. It isn't asked when the run ended, or when the model is `:free`. With no id or no answer, the call counts as before.
- **`prices::Told`** is what OpenRouter says: the cost, and the tokens it billed as written (`native_tokens_completion`). Those tokens are counted too, for the token limits and the run's budget, but never fewer than the events that came. When it doesn't say them, the most stays.
- **Docs:** [hosted-models.md](../hosted-models.md#what-calls-cost), [security/README.md](../security/README.md#what-leaves-the-machine) and the release security checklist's item 7. Changelog: `fixed-1054.md`.

## What's left

These are still counted high, or held high, and are the rest of #1054:

- a call the owner stops;
- a call whose answer doesn't begin, or takes too long;
- an answer refused because it echoed the credential;
- a call in flight, which is held against the limits at its estimate.

No host's failure can be caused on purpose, so a failed call's record was never read. Calls that Hatchling's side left were, [on 2026-12-07](wo066-cost-asked-later.md#what-openrouter-says-later): their records went from none to a final cost. A record that said $0 for three asks in a row, before its real cost, would be believed.

## Found before the gate

A fresh-context review read the change before it was compiled. It found no call counted for less than it may cost, and no way for a cell to use the request. It found these, each fixed:

| Finding | Fix |
|---|---|
| No test carried the id over the authority's link: losing it there would have turned the change off unseen. | A test does, through the real link. |
| The docs said a failed call that can't be asked about is priced at the model its reply names. | They say it's counted as a call cut off. |
| The docs and changelog said more failures are asked about than are. | They say which. |
| Three lints in the tests. | Fixed. |

## The gate

The gate ran on commit `ebed5d0e`, tree `ef30c3a9`, with one change made in the sandbox: `Cargo.lock` named serde_json 1.0.151, not 1.0.157, as the sandbox is offline and doesn't have the newer one. CI tests the exact tree. It ran as CI's `scripts/check.sh` does, from a `cargo clean`, under `sbx-job --cgroup`, with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,450 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

Since then, the only changes are this record and its link.

## Breaks

Each of 18 guards was broken alone on the gated tree, and each break was caught by a test: a failed answer that forgets its call, names any id, names a `GET`'s, or finds the header in one case only; a failure shown or kept as another; an id dropped by the refusal or lost on the link; a failed call not asked about; a call asked about after its run ended, at another provider, or of a free model; a cost told but not counted, or still marked unlisted; tokens told but not counted, read from another field, or believed when fewer than came; and $0 believed at once.

## Mutation

`cargo mutants --in-diff` on the gated tree missed none:

| Crate | Mutants | Caught | Unviable |
|---|---|---|---|
| `hatchling-egress` (all its unit tests) | 7 | 6 | 1 |
| `hatchling-broker` (the unit tests of `usage`, `prices`, `serve`, `run_trail` and the egress modules) | 40 | 30 | 10 |
