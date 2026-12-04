# WO-066 slice 4, first part: what each model call costs

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s fourth slice adds a spend limit in dollars. A limit needs a count to hold it to, and the usage ledger counted only tokens, with cached tokens folded into input. This first part makes the ledger count what each call cost. The limit, its enforcement and what the owner is told when it's reached are the second part.

## What changed

- **A dated price table** (`crates/hatchling-broker/src/prices.rs`). Prices were read on 2026-12-04, standard tier, from `developers.openai.com/api/docs/pricing` and `platform.claude.com/docs/en/about-claude/pricing`.
  - **OpenAI:** 15 models, with their long-context prices above 272K input tokens.
  - **Anthropic:** Fable 5.2, Opus 5.5, Sonnet 5.5, and Haiku 5.5 with its price above 100K.
  - **Each price** is a whole number of millionths of a dollar a million tokens, so no float rounds it.
  - **A model's dated snapshot** (`-YYYY-MM-DD` or `-YYYYMMDD`) is priced as the model.
- **The provider is known by the request's destination host:** `api.openai.com`, `api.anthropic.com` and `openrouter.ai`, case-insensitively, with or without a trailing dot. Any other host is priced at nothing.
- **Each call's line in the ledger** keeps the cache apart and records the cost. The cache fields are `cache_read`, `cache_write` and `cache_write_long` (Anthropic's hour). The cost is `cost`, in millionths of a dollar, rounded up, and `unlisted` marks a call priced at the dearest.
  - `"in"` is unchanged: all input, the cached included. So the token limits and run budgets count exactly as before.
  - A cost is worked out once, when the call is counted, and never again.
- **The cache, in each provider's words:**

  | Provider | Read | Written |
  |---|---|---|
  | Anthropic, counted apart from `input_tokens` | `cache_read_input_tokens` | `cache_creation_input_tokens`; `cache_creation` splits it into `ephemeral_5m_input_tokens` and `ephemeral_1h_input_tokens` |
  | Responses API, inside `input_tokens` | `input_tokens_details.cached_tokens` | `input_tokens_details.cache_write_tokens` |
  | Chat completions, inside `prompt_tokens` | `prompt_tokens_details.cached_tokens` | `prompt_tokens_details.cache_write_tokens` |

  The Responses names are from OpenAI's prompt-caching guide (`developers.openai.com/api/docs/guides/prompt-caching`), read on 2026-12-04. The chat-completions names are OpenRouter's, as recorded in [openrouter-claude-cache.md](openrouter-claude-cache.md).
- **What it costs:**
  - **A call whose usage doesn't say how much was cached** is priced at the full input price.
  - **Anthropic writes whose breakdown is missing or null** are priced as the hour's, the dearer.
  - **A paid call whose reply reports no usage** is priced from what was sent and what came back, at a token for every three bytes.
  - **A model the table doesn't list** is priced at its provider's dearest listed price, part by part:
    - OpenAI: $60 in and $270 out, a pro model's long-context price.
    - Anthropic: $10 in and $50 out, Fable 5's and 5.1's, which are on its page without their ids.
  - **OpenRouter's stated `usage.cost`** is counted as it is, read from its decimal digits. With BYOK, `cost_details.upstream_inference_cost` is added. A reply that doesn't state its cost is priced at the dearest of both providers.
- **The report:** each day's and each model's `cost_micro_usd`, a model's `unlisted`, and the report's `prices_of`. The UI schema is version 32. A report or ledger line from before reads as costing nothing.
- **Settings, under Usage,** shows each cost:
  - beside today's and the week's tokens, on each day's bar, and on each model's line;
  - which models were priced at the dearest, and why;
  - the date of the price list.
- **Docs:**
  - `docs/hosted-models.md` has a section on what calls cost;
  - `docs/local-api.md` and `docs/storage.md` describe the new fields;
  - `docs/arch/distribution.md` now states the UI schema and session protocol versions the code has: it said 16 and 39;
  - the changelog entry is `changelog.d/added-534-costs.md`.

## Found before the gate

A fresh-context review read the change before the gate. It checked the Anthropic prices against Anthropic's own list and found them right. It found no arithmetic, matching or compatibility bug. It found these gaps, now fixed and tested:

| Found | Fix |
|---|---|
| An Anthropic reply whose `cache_creation` is null, or says only the 5 minutes', was priced at 5 minutes' rate for all its writes | The hour's writes are those said, or all but the 5 minutes' said, or all (`an_anthropic_breakdown_says_which_writes_are_the_hours`) |
| The note on an unlisted model gave the wrong reason when OpenRouter hadn't stated a cost | It names both reasons |
| The docs said Settings shows cost by day, but the day bars didn't | Each bar's label carries its cost |
| A model with listed and unlisted calls, a stated cost outside OpenRouter, and a streamed Messages reply with a breakdown were untested | Each is tested |
| The module doc, the local API's wording and the cost note's date were stale or unclear | Corrected |

It also found ways a paid call could still count for less than it cost: a request asking for a pricier tier, a paid stream without usage, embeddings, and a call that fails mid-answer. Today those matter only to accuracy. They matter to a spend limit, so the second part closes them before the limit is enforced.

## The gate

The gate ran on commit `fe094ffc`, tree `ff118e52`, which has main at `b24967e3` in it. The sandbox ran it from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record's results.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 327 passed, 0 failed |
| `hatchling-broker` | 2,562 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| frontend, on Windows | typecheck, lint, design, actions, protocol, seam and format checks ok; 718 unit tests passed; the live adapters at 100% lines, branches and functions (318 tests); operator 16 passed |

The first gate run failed the audit: `docs/arch/protocol.md` and a test in `hatchling-core` still said UI schema 31. Both now say 32. A second, on `869ac72d`, was green; mutation then found the one change below, and this gate ran after it. The frontend was not changed by it.

## Hand-breaks

Each guard was broken alone against the gated tree. Every break failed a test, and the tree was then restored.

| Guard | Broken to | Caught by |
|---|---|---|
| a host's trailing dot is read past (`prices.rs:43`) | kept | `a_provider_is_known_by_its_host_alone`, `costs_are_kept_and_reported_by_day_and_model` |
| the host is the provider's own (`:50`) | any host ending in it | the same two |
| a model is listed under its own provider only (`:428`) | under any | `a_model_is_listed_by_its_id_or_its_snapshots`, and the OpenRouter case |
| an unlisted call is marked (`:405`) | unmarked | 4 tests |
| long-context prices past the bound (`:409`) | at it | `a_long_prompt_is_priced_long_past_its_bound` |
| cache reads aren't priced as input too (`:454`) | priced twice | 4 tests |
| a cost rounds up (`:468`) | down | 2 tests |
| BYOK adds the provider's bill (`:481`) | OpenRouter's fee alone | `a_stated_cost_is_read_exactly`, `an_openrouter_call_counts_at_its_stated_cost` |
| a stated cost's fraction rounds up (`:536`) | down | the same two |
| a cost OpenRouter doesn't state is priced at the dearest of both (`:387`) | Anthropic's | `the_unlisted_price_is_the_dearest_of_each_part`, and 2 more |
| the provider is read from the destination (`usage.rs:142`) | none | `costs_are_kept_and_reported_by_day_and_model` |
| a paid call that reports nothing is priced from its bytes (`:238`) | at nothing read | `a_paid_call_that_reports_nothing_is_priced_from_its_bytes` |
| a stated cost is OpenRouter's alone (`:242`) | anyone's | `each_providers_cache_is_read_apart_and_priced` |
| the Responses API's cached tokens are read (`:284`) | not | the same |
| unsaid writes are the hour's (`:301`) | none | the same |
| a day's cost adds up (`:441`) | the last call's | `costs_are_kept_and_reported_by_day_and_model` |
| a model is unlisted if any call was (`:459`) | if the last was | the same |

**The first run had one break that no test caught:** OpenRouter's calls skipping the table in `priced`. That check was dead code, because `listed` matches only the call's own provider, and the table test fails if a row is OpenRouter's. The check is gone, and the guard is now `listed`'s provider match (`:428`).

The frontend, on Windows: the view's and the adapter's tests ran green unbroken, then each break alone failed one.

| Guard | Broken to |
|---|---|
| a cost rounds up to the cent | rounded |
| under a cent says so | `$0.00` |
| a span says its cost | said nothing |
| unlisted models are told | none told |
| the cost note only when something was paid | always |
| a day's cost read from the report | 0 |
| a model's `unlisted` read from the report | false |

## Mutation

`cargo mutants --in-diff` ran on each crate's part of the diff, against the hand-breaks' tree, with `--timeout 300`. The broker's run takes its library's `prices::` and `usage::` tests.

| Crate | Mutants | Caught | Missed | Unviable |
|---|---|---|---|---|
| `hatchling-broker`, final tree | 71 | 64 | 0 | 7 |
| `hatchling-broker`, first run | 76 | 68 | 1 | 7 |
| `hatchling-core` | none: its part adds fields and raises a constant | | | |

- **The unviable mutants** replace a result with `Default::default()`, which its type doesn't have, or turn `usd`'s `+` into a `-`, which overflows in a constant.
- **The first run's miss** was `>` → `>=` in the `max` that made the price of a cost OpenRouter doesn't state. The two give the same answer, so no test could tell them apart. That price is now `OpenAI`'s unlisted price, the dearer in every part. The table test already checks it part by part against both providers' prices, and the hand-break at `:387` shows the check catches a change.
- The final run's `outcomes.json` has SHA-256 `b94d790b6b398fafec8db3064290609937b05d215a074b76af8c179cb3c837c3`.
- After mutation, the sandbox's build output was removed with `cargo clean`.
