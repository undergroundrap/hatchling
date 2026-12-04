# WO-066 slice 3, second part: the Responses provider, and the setting that chooses it

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s third slice adds a provider for OpenAI's Responses API. [The first part](wo066-slice3a-responses-egress.md) was everything outside the model crate: the stream assembler, the egress policy that keeps each call stateless, and the scrub. This second part is the provider, the setting that chooses it, and a run end to end through the real broker and egress proxy.

## What changed

- **`hatchling_core::ModelApi::Responses`**, set as `responses`. As before, the value is read exactly, and an unknown one fails closed. **Breaking for `hatchling-core`:** callers matching on `ModelApi` gain an arm.
- **`hatchling_model::ResponsesProvider`** has the same builder and checks as the Messages provider: the session's redaction applied to every request, the capability probe, the budget and the window. What differs:
  - **The request:**
    - the leading system messages become `instructions`;
    - tools are flat `function` tools;
    - `reasoning.effort` follows the thinking setting (Default asks for `high`);
    - `include: ["reasoning.encrypted_content"]`, `max_output_tokens: 64000`, `store: false`, `stream: true`;
    - no `tool_choice`.
  - **Each turn goes back as it came** when every reasoning item in it is sealed, by the same rule as Messages' thinking. That means only after the same history, only for the calls or text the loop recorded, and only when the session's redaction leaves it unchanged. Otherwise the turn goes as the loop recorded it, with the calls under call ids of this provider's own, each call's output right after them.
  - **Reading a reply:**
    - a reply that doesn't say it finished (`completed` or `incomplete`) fails closed;
    - a refusal anywhere, or an incomplete reply its content filter stopped, is a decline;
    - another incomplete reply is cut off, or reasoning only;
    - these are all decided before the items are read, so a call cut mid-arguments is cut off, not unreadable;
    - an item Hatchling never asks for fails closed.
- **The agent builds it** when the run's API is `responses`, and skips the probe when told the model passed.
- **Probe memory** ([WO-061](../workorders/workorder-061-probe-once.md)) reads a Responses probe in its own shape. A pass is a finished reply that calls the probe tool and refuses nothing.
- **Docs:** `docs/hosted-models.md` has a section on setting up OpenAI's API by hand. Presets, the installer's choice and a spend limit are later slices.

## OpenRouter's stream, recorded

Slice 3a's review left one question open: does OpenRouter's Responses stream pass the assembler's strict item-id and delta checks? To answer it, two calls were made to `https://openrouter.ai/api/v1/responses` with the maintainer's agreement, on the free model `nvidia/nemotron-3.5-super-vl:free`, on 2026-12-04. Both reported a cost of 0. Neither stream carries anything that names the account: `metadata` is empty, and `safety_identifier` and `prompt_cache_key` are null.

1. **A task that needs two files, asked as the provider asks** (`store: false`, `include`, effort `high`). It returned HTTP 200: a reasoning item and two parallel `function_call` items, then `response.completed`.
   - Its stream has no `event:` lines, and ends with `data: [DONE]`. The assembler takes both.
   - **Its reasoning isn't sealed.** It has no `encrypted_content`, and comes as `reasoning_text` content instead. The provider's first draft refused such a reply, so every reasoning run through OpenRouter would have failed. Now the reply is read, and the turn goes as the loop recorded it.
2. **The follow-up, exactly as the provider now sends it:** the two calls by this provider's call ids (`call_0_0`, `call_0_1`), each output right after them, and no reasoning item. It returned HTTP 200, `completed`, with an answer from both outputs.

Both streams are kept as fixtures (`crates/hatchling-model/src/fixtures/`). `openrouters_stream_is_read_and_its_unsealed_turn_goes_as_recorded` plays them through the provider and checks the second request byte for byte against what OpenRouter took.

## End to end

`crates/hatchling-agent/tests/local_model.rs` runs the real agent in a real cell, through the real broker and its egress proxy, so every request also passes slice 3a's policy. The stand-in Responses server on loopback streams server-sent events.

| Test | Proves |
|---|---|
| `a_task_runs_end_to_end_over_the_responses_api` | Every request is `POST /v1/responses` with no credential header, `store: false`, `stream`, `include`, `max_output_tokens` and effort `high`, and names no kept state. The model calls two tools at once. Its sealed reasoning goes back unchanged, its calls by their own call ids, and both outputs right after |
| `a_model_that_declines_over_responses_is_said_as_declining` | A refusal mid-run ends the run as declined, and the model isn't asked again |
| `a_responses_run_told_its_model_passed_asks_no_probe` | No probe is sent, and thinking off is sent as effort `none` |

## Found before the gate

A fresh-context review of the draft found no bugs. It found these gaps, and each is now fixed and tested:

| Found | Fix |
|---|---|
| A whole reply with no status, or `in_progress`, was read as finished | Only `completed` and `incomplete` are read (`a_reply_is_checked_for_what_goes_back`) |
| A whole incomplete reply with a call cut mid-arguments, or a refusal beside an item Hatchling never asks for, failed as unreadable, not as cut off or declined | How a reply ended is read before its items (`a_whole_reply_is_read_for_how_it_ended_first`) |
| Nothing tested skipping the probe on a Responses run | `a_responses_run_told_its_model_passed_asks_no_probe` |
| Probe memory's test wrote the probe by hand, so a change to the provider's probe would go unnoticed | The test captures the probe the provider sends |
| A probe reply refusing beside the probe's call was noted as a pass | A pass must finish and refuse nothing |
| `without_nulls` was tested at the top level only, and the instructions' joining not at all | `a_whole_reply_is_read_too` nests a null; `the_leading_system_messages_are_the_instructions` |
| The docs said nothing is kept on OpenAI's side, but OpenAI keeps what it's sent | The docs and changelog say no conversation state is kept, and that OpenAI keeps what each call sends under its own policy; they also say the model must reason |

Two it raised stay as they are:
- **A whole reply that says `failed` isn't asked again**, where a streamed `server_error` is. Every request asks for a stream, so a whole reply comes only from a server that ignored that.
- **Text from two message items is joined with no separator.** Messages does the same.

## The gate

The gate ran on commit `d5afd9e0`, slice 3b with main at `5a92bfc8` merged in, tree `b5724c7e`. The sandbox ran it from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The sandbox's tree id is `47bed240`, because the Windows tar drops the executable bit, but its 1,491 blobs match the commit's exactly. The only change after the gate is this record.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 327 passed, 0 failed |
| `hatchling-loop` | 72 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-model` | 125 passed, 0 failed |
| `hatchling-agent`, its end-to-end tests included | 322 passed, 0 failed |
| `hatchling-broker` | 2549 passed, 0 failed |

## Hand-breaks

Each guard was broken alone against the gated tree. Every break failed a test, and the tree was then restored.

| Guard | Broken to | Caught by |
|---|---|---|
| thinking off is `none` (`responses.rs:81`) | `low` | `the_effort_is_the_operators` |
| `store: false` (`:309`) | `true` | the request's shape, the probe |
| a kept turn goes back only unchanged by redaction (`:341`) | any kept turn | `a_kept_turn_with_a_secret_in_it_goes_as_the_loop_recorded_it` |
| a turn is kept only when its reasoning is sealed (`:410`) | always kept | `a_turn_with_any_unsealed_reasoning_isnt_kept`, the OpenRouter replay |
| a kept turn names as many calls (`:503`) | any count | `a_kept_turn_goes_back_only_for_as_many_calls`, added for this break, which first went uncaught: `:341` already holds it on every path through `next_action` |
| nulls left out at every depth (`:547`) | top level only | `a_whole_reply_is_read_too` |
| a seal must be non-empty (`:567`) | any seal | `a_turn_with_any_unsealed_reasoning_isnt_kept` |
| only the item kinds asked for (`:578`) | any kind | `a_reply_is_checked_for_what_goes_back` |
| only a finished reply is read (`:665`) | any status | 2 tests |
| a refusal is a decline (`:673`) | never | 3 tests |
| a content-filter stop is a decline (`:685`) | cut off | 2 tests |
| reasoning only, at the bound (`:686`) | never | 2 tests |
| probe memory reads `input` and `max_output_tokens` (`probe_memory.rs:97`) | chat's keys | `a_responses_probe_is_read_in_its_own_shape_and_kept_apart` |
| a pass must finish (`:178`) | any status | the same |
| a pass refuses nothing (`:186`) | refusal ignored | the same |
| the probe is skipped only when told (`model.rs:253`) | always probed | `a_responses_run_told_its_model_passed_asks_no_probe` |

## Mutation

Each crate was run with `cargo mutants --in-place --in-diff <the slice's diff against 9e54c86a> -p <crate> --timeout 300`, in the sandbox. The agent's run added `--test local_model`, so the end-to-end tests faced its mutants; the others ran with `-- --lib`.

**The first run** (tree `fbc5f545`, before the review's fixes) missed one mutant. It changed `attempt < ATTEMPTS` to `<=` in `verify_capabilities`. With it, a server busy on every try was said as a model that doesn't call tools. `the_probe_passes_only_a_model_that_calls_its_tool` now covers a server busy on every try. The same run found slice 3a's six `echoed_in_reply` mutants ([its record](wo066-slice3a-responses-egress.md#mutation)).

**The final run**, on tree `cd29fb16`, the reviewed tree with the fixes above:

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `hatchling-core` (`model_api.rs`) | 2 | 2 | 0 | 0 | 0 |
| `hatchling-egress` (`scrub.rs`) | 10 | 10 | 0 | 0 | 0 |
| `hatchling-model` | 136 | 103 | 0 | 0 | 33 |
| `hatchling-agent` | 2 | 0 | 0 | 0 | 2 |
| `hatchling-broker` (`probe_memory.rs`) | 15 | 15 | 0 | 0 | 0 |

- **Model:** 33 unviable. These replace a function's result with a value its type can't take. The other 103 were caught, 101 of them in `responses.rs`.
- **Agent:** both mutants replace all of `Cell::provider` with a default `Box<dyn Model>`, which doesn't exist, so neither compiles. A hand-break covers the Responses arm.

The `outcomes.json` SHA-256s are:
- core: `c1fdc5959611ce391524f73e526a4da46f0da8069029ed23a1176f37aa3d91e2`
- egress: `fa133a198245ea187b892023c4318c35b7ad566578732560265d772a15ebaf5c`
- model: `d1bac0c2a7aa48d7fe381d44a0158da57f54164468da98b18379c609c48f836d`
- agent: `e0748ac7dd4be5db841391d8799598866a3bdd0b10a79c434b5e5f65f9dd757e`
- broker: `560511870263de8873063d4036d1a7edc3b30637a4db2065286fdef4e94455d6`
