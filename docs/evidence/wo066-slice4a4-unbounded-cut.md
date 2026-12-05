# WO-066, slice 4, fourth part B: a paid cut call that says no most is counted at its model's most

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). When a paid model call is cut short after it was sent whole, its usage can't be read, so it's counted from what it sent and how far its stream got ([wo066-slice4a4-cut-off-calls.md](wo066-slice4a4-cut-off-calls.md), [wo066-slice4a4-local-cut.md](wo066-slice4a4-local-cut.md)). A call that said the most it may write (`max_tokens`) was counted at that most. One that said none was counted at its stream's events alone. Codex CLI sends no `max_output_tokens`, and a model's thinking isn't streamed. So a call cut short mid-thought, through a harness's relay, was counted at a few tokens however much was billed.

## What the providers say

- **The most a model writes.** Every model the price table lists that writes says 128K most output on its provider's model page, as of the table's date (2026-12-04): OpenAI's GPT-5.4 to GPT-6.2 rows, `gpt-5.5-pro` included at 128,000, and Anthropic's Fable 5.2, Opus 5.5, Sonnet 5.5 and Haiku 5.5. Anthropic's larger most is for its batches, which Hatchling doesn't send.
- **Billing after a disconnect.** Neither OpenAI nor Anthropic documents what a stream its client left is billed. Third-party reports disagree: some say generation stops within a few tokens, and others say the whole answer is generated and billed. So no estimate here may assume a provider stops.
- **Codex's model.** Codex's recommended model changes over time. Its likely current default, `gpt-6.1-sol`, is on the list.

## What changed

- **`prices::LISTED_MOST`** (131,072, the larger reading of 128K) and **`prices::most_written`**: the most a listed model writes. OpenRouter's `openai/` and `anthropic/` ids are read as `prices::routed` reads them. Any other model has no known most. **`prices::is_free`**: only OpenRouter's `:free` costs nothing.
- **`Sent::billed_most`:** a paid call that says no most is counted at its model's most, or at `MOST_WRITTEN` (1,048,576) for a model off the list or none named. A `:free` model bills nothing, so it's counted at its events, as a server that doesn't charge is.
- **`usage::cut_call`** takes whether the call was dropped because its run ended. Only that case counts a streamed paid call at its events: the owner's Stop, a limit, or the run's clock, which neither the agent nor its request chooses. A call that got no answer in time, broke off, or ran past its bound may have been cut by what it asked for, such as a model left to think unseen past the broker's wait, so it's counted at the most. A harness's relay always counts a cut call at the most, since its CLI decides when to hang up. `usage::count_cut` and `run_trail::Trail::cut_off` carry the flag. The egress passes it as `RefusalKind::Ended`.
- **`Sent::of`:** a model name that reading it would change (control characters, trimmed space, past 100 characters) is read as none. It's priced at the dearest and counted at `MOST_WRITTEN`, never taken for free or for another listed model.
- **`metered::check`** refuses two more things on a paid call. The first is another model answering it: OpenRouter's fallback models (`models`, `fallbacks`, `route`) or a preset (`preset`, or a `model` beginning `@`), since a cut call is priced at the model it named. The second is more than one answer (`n` other than 1), since each answer is billed and a cut call is counted as one. Hatchling's own providers send none of these.
- **Docs:** [hosted-models.md](../hosted-models.md#what-calls-cost) says how a cut call is counted now, what the relay counts it at, and what a cut call to a model off the list can cost. Its [list of refusals](../hosted-models.md#what-a-paid-call-may-ask-for) has the two new ones. The unreleased changelog entries `changed-534-cutoffs.md`, `changed-534-relay.md` and `changed-534-metered.md` say so too.

## Found before the gate

A fresh-context review read the change before the gate. It found no bug in the change as written: every misread name falls the conservative way, and `most_written` agrees with `routed`. It did find four things next to it:

| Finding | Fix |
|---|---|
| A `:free` model named with OpenRouter fallback models could be answered by a paid model while a cut call counted nothing. Fallbacks and presets could make any cut call be priced at a model other than the one that answered. | Refused on paid calls (`ROUTED`). |
| Chat completions' `n` is billed once per answer, but a cut call was counted as one. | `n` other than 1 refused on paid calls (`CHOICES`). |
| A streamed egress call could be cut by the broker's wait while its model thought without streaming, and be counted at its events. | Only a run's end counts a streamed egress call at its events. |
| `named()` cleans a model's name before it's priced, so a name with a control character before `:free` was read as free. | A name its reading would change is read as none. |

The review also suggested two things, both left as they are:
- It flagged `gpt-5.5-pro` as writing 272K from memory. OpenAI's page says 128,000. Even so, a test now pins the list of rows checked, so a row added later fails until its most is checked.
- A cut call to a model off the list that says no most counts up to about $283 on OpenAI or OpenRouter ($52 on Anthropic), at the dearest price. The docs say so and point to `max_tokens` or a listed model.

A stale reason in `uncountable`'s comment and a changelog entry that described a release nobody had seen were corrected.

## The gate

The gate ran on tree `cd6409c0`, commit `ece7f65d`, on top of [#1027](https://github.com/undergroundrap/hatchling/pull/1027)'s head `8b2933e3`, whose tree is main's at `b50ffb46`. The commit was then moved onto main with the same tree. The gate started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 331 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,643 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the 74 `usage::`, `prices::` and `metered::` tests passed, with `serve::gate_scope_tests::a_paid_call_cut_off_after_it_was_sent_is_counted` and `a_run_whose_paid_calls_break_off_is_held_to_its_budget`. Each filter was checked to select tests.

| Guard | Broken to | Caught by |
|---|---|---|
| `billed_most`: a free model at its events | never free | `a_cut_call_billed_whole_is_counted_at_its_most_and_a_free_one_at_its_events` |
| `billed_most`: its model's most when it says none | `MOST_WRITTEN` | the same, `a_paid_call_that_says_no_most_is_counted_at_its_models_most_when_cut`, `a_paid_call_cut_off_after_it_was_sent_is_counted` |
| `cut_call`: events only when streamed and its run ended | when streamed | four `usage` tests |
| the egress: `run_ended` from `RefusalKind::Ended` | always true | `a_paid_call_cut_off_after_it_was_sent_is_counted` |
| the same | always false | the same |
| `relayed`, cut: never as a run's end | as a run's end | four `usage` tests |
| `Sent::of`: a name its reading would change is none | taken cleaned | `a_cut_call_billed_whole_…` |
| `metered`: fallback and preset keys | never | `a_call_another_model_may_answer_or_with_several_answers_is_refused` |
| `metered`: a model beginning `@` | never | the same |
| `metered`: `n` other than 1 | never | the same |
| `most_written`: `anthropic/` ids' dots read as hyphens | as given | `a_listed_model_writes_at_most_its_listed_most`, `a_paid_call_that_says_no_most_…` |
| `most_written`: a listed model's most | 1 | four tests |
| `is_free`: OpenRouter's only | any provider | `a_listed_model_writes_at_most_its_listed_most` |

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, with `--jobs 2` and `--timeout 300`, in a checkout of its own beside the gate. It ran against the `usage::`, `prices::` and `metered::` library tests and the two serve tests above.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `cd6409c0` (gated) | 37 | 33 | 1 | 0 | 3 |

- **Missed, equivalent:** deleting `most_written`'s `(Provider::OpenRouter, _) => None` arm. Without it, such a model falls to `listed(Provider::OpenRouter, model)`, which finds no row, since the table has none that is OpenRouter's (`priced` says the same). So it returns `None` either way. The arm says that intent outright.
- **Unviable:** `routed`, `handle_egress_op` and `Sent::of` replaced with `Default::default()`, which `Cost`, `EgressResult` and `Sent` don't have.

`outcomes.json` SHA-256: `75f0b107f2cfd200645f2a3743895a1e6ea236e3703bd91456b3dd854c48c08e`. The mutation checkout and its build output were removed after the run.
