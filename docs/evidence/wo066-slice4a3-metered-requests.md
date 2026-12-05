# WO-066 slice 4, third part: paid calls counted closer to the bill

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s fourth slice adds a spend limit in dollars. [The first part](wo066-slice4a-cost-ledger.md) counted what each call costs; [the second](wo066-slice4a2-spend-limit.md) let the owner set a limit on it. A limit holds Hatchling's count, so this part brings the count closer to what the provider bills, before the paid presets turn a $100-a-month limit on by default. What's left for that, paid calls cut off after they were sent and a harness run's relay, is the next part's.

## What changed

- **What a paid call may ask for** (`metered.rs`, new). A counted call to OpenAI, Anthropic or OpenRouter is refused before it goes when its body asks for something its count wouldn't see:
  - a dearer tier: a `service_tier` other than `auto`, `default`, `standard_only` or `flex`; a `speed` other than `standard`; an `inference_geo` other than `global`;
  - `prompt_cache_options`, which sets a cache's lifetime at a higher price;
  - a chat-completions stream without `stream_options.include_usage: true`, whose reply would say nothing of the tokens its model thought with;
  - a body that isn't a JSON object.

  Hatchling's own providers ask for none of these. The broker checks it in `held_back` (`serve.rs`), after the owner's limits and the run's budget, and the egress's request policy still reads every model request after it. A refusal is logged and kept as a `Policy` verdict.
- **Embeddings are counted** (`usage.rs`). `/embeddings` joins the counted endpoints: it's kept in the ledger and held to the owner's limits, at what it read, writing nothing however long its vectors. OpenAI's are priced at the model's input price (three rows added to the price list: `text-embedding-3-small`, `-3-large`, `ada-002`), OpenRouter's at the cost it states. An embedding isn't a model call: it isn't traced, told as the model's step, held to the run's token budget, or added to the session's counts, and one refused at a limit isn't counted as a model call refused. `usage::is_counted` is new beside `usage::is_model_call`.
- **OpenAI's regional hosts** (`prices.rs`, `policy.rs`). Any name before `api.openai.com` (`us.api.openai.com`, `eu.api.openai.com`) is OpenAI: priced at 1.1 times its list price, as OpenAI charges for data residency, and held by the egress to the model endpoints, as `api.openai.com` is. The egress also matches a vendor's host in any letter case and with trailing dots. `policy::regional_openai` is shared by both.
- **A dearer tier said in the reply** (`usage.rs`). An account set to run at a priority tier by default says so in each reply (OpenAI's `service_tier`, Anthropic's `usage.service_tier`). A call whose reply names a tier other than `default`, `flex` or `standard` is priced at the provider's dearest listed price and marked unlisted, so Settings says its price wasn't on the list. OpenRouter states its own cost.
- **Docs:** `docs/hosted-models.md` says embeddings and regional hosts are counted, what a paid call may ask for, and how a dearer tier in the reply is priced; the changelog entry is `changelog.d/changed-534-metered.md`, with the breaking changes to `hatchling-broker` (`COUNTED_ENDPOINTS` is `[&str; 4]`, `Trail::over_limit` takes whether the call is a model call).

## Found before the gate

A fresh-context review read the change before the gate. It found the check order, the strict body parse after the new check, the host and path matching, the header allowlist and the rounding right. It found these, now fixed and tested:

| Found | Fix |
|---|---|
| Leaving out `service_tier` means `auto`, which an account can set to a dearer tier; refusing `auto` by name did nothing | The reply's own tier is read: a dearer one is priced at the dearest and marked (`a_dearer_tier_in_the_reply_is_priced_at_the_dearest`); `auto` by name is allowed, as leaving it out is |
| An embedding refused at a limit was counted as a model call refused | `Trail::over_limit` notes a model call only (`a_trail_counts_model_calls_and_refuses_past_a_limit`, `a_paid_call_asks_for_nothing_its_count_wont_see`) |
| A local embedding model's tokens count toward a token limit, which the changelog didn't say | The changelog and docs say so |
| Only one alphanumeric label before `api.openai.com` was a regional host | Any name of letters, digits, hyphens and dots is, and trailing dots are read past |
| The new check passed a body it couldn't parse, leaning on the policy after it | It refuses one (`a_body_that_isnt_an_object_is_refused`) |
| A comment said OpenAI cache writes are never kept past 30 minutes | Corrected: OpenAI prices a cache write the same however long it's kept |

Two it raised stay as they are:

- **A refusal from the new check doesn't tell the agent why,** as a limit's refusal doesn't. Hatchling's own requests never trip it.
- **A paid call that's cut off or stops getting an answer after it was sent isn't counted.** That predates this part and is the next part's.

`prompt_cache_retention: "24h"` isn't refused: OpenAI states no extra charge for it.

## The gate

The gate ran on tree `bc5e86bd`, on top of main at `8152a74b`, from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record and the work order's link to it. No frontend file changed.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,583 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |

Earlier quick checks failed on clippy (indexing in tests, a long function, two doc paragraphs) and two tests' own mistakes; each was fixed and checked again before the gate.

## Hand-breaks

Each guard was broken alone against the gated tree. All 19 breaks failed a test, and the tree was then restored.

| Guard | Broken to | Caught by |
|---|---|---|
| a body that isn't an object is refused (`metered.rs:62`) | passed | `a_body_that_isnt_an_object_is_refused` |
| a cache lifetime is refused (`:73`) | allowed | `a_cache_lifetime_is_refused` |
| a chat stream must ask for its usage (`:84`) | needn't | `a_chat_stream_must_ask_for_its_usage` |
| the standard tiers (`:48`) | priority among them | `a_dearer_tier_is_refused` |
| the egress checks a paid call (`serve.rs:1635`) | never | `a_paid_call_asks_for_nothing_its_count_wont_see` |
| an embedding refused isn't a model call refused (`serve.rs:1614`) | always one | the same |
| the trail notes a model call refused only (`run_trail.rs:423`) | any | `a_trail_counts_model_calls_and_refuses_past_a_limit` |
| a regional call costs 1.1x (`usage.rs:169`) | its list price | `a_regional_call_is_kept_at_a_tenth_more` |
| only a model call's tokens go to the session (`:175`) | an embedding's too | `an_embedding_is_kept_but_isnt_the_sessions` |
| embeddings are counted (`:194`) | not | `a_model_call_is_known_however_its_path_ends` and two more |
| a standard tier is named (`:218`) | any tier is | `a_dearer_tier_in_the_reply_is_priced_at_the_dearest` |
| an embedding writes nothing (`:275`) | its reply's size | `an_embedding_counts_what_it_read_and_writes_nothing` |
| a dearer tier in the reply is priced at the dearest (`:305`) | at its own | `a_dearer_tier_in_the_reply_is_priced_at_the_dearest` |
| a regional host is OpenAI (`prices.rs:49`) | none | `a_provider_is_known_by_its_host_alone` |
| 1.1x rounds up (`:84`) | down | `a_regional_host_costs_a_tenth_more` |
| `text-embedding-3-small`'s price (`:197`) | a tenth of it | `an_embedding_is_priced_at_its_input` |
| a regional host is a vendor (`policy.rs:106`) | not | `a_model_vendor_is_open_to_its_model_endpoints_only` |
| a vendor's host in any case (`:109`) | exact case only | the same |
| a regional name may hold hyphens and dots (`:131`) | letters and digits only | the same |

## Mutation

`cargo mutants --in-diff` ran on each crate's part of the diff, in place on the hand-breaks' tree, with `--timeout 300`, against the library tests of the modules the diff touches.

| Crate | Mutants | Caught | Missed | Unviable |
|---|---|---|---|---|
| `hatchling-egress` | 21 | 21 | 0 | 0 |
| `hatchling-broker` | 50 | 43 | 0 | 7 |

- **The unviable mutants** each replace a result with `Default::default()`, which its type doesn't have: `provider_of`, `embedding`, `priced`, `dearest`, `Trail::over_limit`, `held_back` and `handle_egress_op`.
- `outcomes.json`: the egress run's SHA-256 is `b54c1b4e60667bdc672c90e5963966b77e33f452b765b7eb3f96c5c22443fae2`, the broker's `ada1acc7469d49c3b254a154210de369c8e5ce2c33d7cca91c3f9ed506f610a3`.
- After mutation, the sandbox's build output was removed with `cargo clean`.
