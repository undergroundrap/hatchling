# WO-066 slice 4, second part: a spend limit in dollars

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s fourth slice adds a spend limit in dollars. [The first part](wo066-slice4a-cost-ledger.md) made the usage ledger count what each call costs. This part lets the owner set a limit on that cost, a day's and a month's, and holds every paid call to it. It's off until the owner sets one. The $100-a-month default comes with the paid presets in a later part of this slice.

## What changed

- **The limits** (`hatchling-core`, UI schema 33). `UsageLimits` gains `daily_spend_micro_usd` and `monthly_spend_micro_usd`, in millionths of a dollar, from 0 to 10^15 (a billion dollars). 0 is a limit, and it allows no paid call. `UsageSpent` gains `cost_today_micro_usd` and `cost_month_micro_usd`. A report or limits file from before reads as no spend limit and nothing spent.
- **Which calls a spend limit holds:** a call to a provider that charges, known as the ledger knows it, by its host (`api.openai.com`, `api.anthropic.com`, `openrouter.ai`). A token limit still holds every model call. A model on this machine, or any other server, is never held by a spend limit.
- **Where it's checked:**
  - **The egress,** before each model call goes (`serve.rs`). A call past a limit is refused there and counted as refused, as a call past a token limit is.
  - **A chat,** before its run starts (`chat_run.rs`): on a server that charges, the owner is told the limit's words instead of a run.
  - **A scheduled run** that failed is told as the spend limit when the server in use charges and a spend limit is reached (`schedule_ops.rs`). The tick now finds the server in use once, and `HubDelivery::on_server` takes its model and whether it charges together.
  - **A Claude Code or Codex CLI run,** before it starts (`harness.rs`). Its relay calls its vendor for the whole run and doesn't go through the egress, so a run with a vendor is checked against the owner's limits when it starts, a spend limit only when its vendor charges. It then runs to its end.
- **The order:** the month's limits before the day's, since raising the day's wouldn't help, and tokens before cost.
- **What the owner is told,** in the chat and on a scheduled run that failed:
  - at $0: "You've set a monthly spend limit of $0, so Hatchling makes no paid model calls. To allow them, raise the limit in Settings, under Usage."
  - past a limit: what's been spent of it, in whole cents rounded up, and when it turns.
- **Settings, under Usage:** two fields beside the token limits, in dollars. They take `100`, `12.50`, `$1,000` or `0.000001`. A comma is read only between thousands, so `12,50` is refused rather than read as $1,250. When a limit is set, a meter shows what's been spent against it; a reached limit, $0 included, reads full.
- **Docs:**
  - `docs/hosted-models.md` has a section on the spend limit, saying what it holds, that calls under way when it's crossed finish, that a harness run is checked when it starts, and that it holds Hatchling's count, not the bill;
  - `docs/local-api.md` and `docs/storage.md` describe the new fields;
  - `docs/arch/protocol.md` and `docs/arch/distribution.md` say UI schema 33;
  - the changelog entry is `changelog.d/added-534-spend-limit.md`. It warns that an earlier Hatchling can't read a limits file with a spend limit in it, so going back turns every usage limit off.

## Found before the gate

A fresh-context review read the change before the gate. It found the broker's arithmetic, the order, the turnover, the tally's cache, the old-file defaults, the paid detection and the told wording right. It found these, now fixed and tested:

| Found | Fix |
|---|---|
| A Claude Code or Codex CLI run reaches its vendor through the relay, which no limit checked, though the docs said every paid call is held | A run with a vendor is checked when it starts (`a_vendor_run_is_held_to_the_owners_limits`), and the docs say so |
| The generated protocol files carried an older doc comment than `ui.rs` | Regenerated |
| `12,50` was read as $1,250 | A comma is read only between thousands; `12,50`, `1,00` and the like are refused |
| The egress's paid check, and `model_choice`'s `paid`, `endpoint` and the switch to a paid server, had no test | `a_spend_limit_holds_a_call_to_a_provider_that_charges`, `what_charges_follows_the_server_in_use` |
| An earlier Hatchling can't read the new limits file, and then holds no limit | The changelog says so |
| The first month after updating counts nothing for calls made before costs were counted | `docs/hosted-models.md` says so |
| A limit was shown ungrouped beside a grouped spend; a $0 meter read empty; the tick read the owner's server twice | Grouped; full when reached; read once |

Two it raised stay as they are:

- **A client that sends only the token limits clears the spend limits.** Every limit is set at once, each left out is none, as the token limits already were. The local API's docs say so.
- **A call refused or cut off after it was sent isn't counted,** and calls in parallel can each pass the check before any is counted. Both predate this part; the docs now say a limit can be passed by the calls under way when it's crossed.

## Still open, before a limit is on by default

[The first part's record](wo066-slice4a-cost-ledger.md#found-before-the-gate) lists ways a paid call can count for less than it cost, and said the second part would close them before the limit is enforced. This part enforces a limit the owner sets, and doesn't close them yet: they're the next part's, before the paid presets turn a $100 limit on by default. Until then, `docs/hosted-models.md` says the limit holds Hatchling's count, and to set one on the provider's account too. A harness run's relay counting its calls is the same next part's.

## The gate

The gate ran on commit `9cc5d0d9`, tree `da645ddf`, on top of main at `4e231646`. The sandbox ran it from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record and the work order's link to it.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 328 passed, 0 failed |
| `hatchling-broker` | 2,570 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| frontend, on Windows | typecheck, lint, design, actions, protocol, seam and format checks ok; 720 unit tests passed; the live adapters at 100% lines, branches and functions (320 tests); operator 16 passed |

Earlier runs on the way failed on formatting only; their tests passed. Each fix was followed by the whole gate again, on the tree it made.

## Hand-breaks

Each guard was broken alone against the gated tree. Every break failed a test, and the tree was then restored.

| Guard | Broken to | Caught by |
|---|---|---|
| a spend limit holds a paid call only (`usage.rs:798`) | every call | `a_spend_limit_holds_paid_calls_only_and_nothing_allows_none` |
| $0 is told as no paid calls (`:772`) | as a limit reached | the same |
| a limit may be the most there is (`:564`) | less than it | `a_spend_limit_may_be_nothing_up_to_its_most` |
| a quarter hour's cost adds up (`:675`) | the last call's | `a_spend_limit_holds_paid_calls_only_and_nothing_allows_none` |
| dollars round up to the cent (`:851`) | down | `dollars_are_whole_cents_rounded_up`, and the one above |
| the month's spend is the month's (`:833`) | today's | `a_spend_limit_holds_paid_calls_only_and_nothing_allows_none` |
| the day's spend is the day's (`:842`) | the month's | the same |
| the egress knows a paid destination (`serve.rs:1720`) | never paid | `a_spend_limit_holds_a_call_to_a_provider_that_charges` |
| a harness's vendor is known to charge (`harness.rs:1584`) | never | `a_vendor_run_is_held_to_the_owners_limits` |
| a harness run is checked before it starts (`harness.rs:1394`) | not checked | the same |
| a chat on a paid server is held (`chat_run.rs:562`) | never paid | `a_spend_limit_holds_a_chat_only_on_a_server_that_charges` |
| a scheduled run's server is known to charge (`schedule_ops.rs:1304`) | never | `a_spend_limit_is_told_only_for_a_model_that_charges` |
| the server switched to is the one in use (`model_choice.rs:291`) | the operator's | `what_charges_follows_the_server_in_use` |

**The first run had one break no test caught:** the scheduler tick's paid flag. The test built a `HubDelivery` with the flag given, so the tick's own reading was never tested. `HubDelivery::on_server` now reads the model and the flag from the server in use together, and the test goes through it.

The frontend, on Windows: the view's and the adapter's tests ran green unbroken, then each break alone failed one.

| Guard | Broken to |
|---|---|
| a comma only between thousands | any comma |
| a limit shown grouped | ungrouped |
| $0 told as no paid calls | as a limit reached |
| reached at the limit | only past it |
| a limit may be the most there is | less than it |
| a day's spend limit read from the report | none |
| the month's spend read from the report | 0 |
| a day's spend limit sent | left out |

## Mutation

`cargo mutants --in-diff` ran on each crate's part of the diff, in place on the hand-breaks' tree, with `--timeout 300`. The broker's run takes its library's tests of the modules the diff touches.

| Crate | Mutants | Caught | Missed | Unviable |
|---|---|---|---|---|
| `hatchling-broker` | 45 | 34 | 1 | 10 |
| `hatchling-core` | none: its part adds fields and a version | | | |

- **The one missed, `dispatch_once` replaced with `Ok(Default::default())`,** is the scheduler's tick. Its tests are the integration tests that call it, outside the library's. Run against `tests/hooks.rs` and `tests/feed.rs`, it's caught. That run also took `on_server`'s two field deletions, which those tests don't read; the library run catches both.
- **The unviable mutants** each replace a result with `Default::default()`, which its type doesn't have.
- **An earlier run** on the tree before `on_server` missed the deletion of its `model`. The test now names the model it expects, and `HubDelivery::with_model`, which nothing but a test called, is gone.
- `outcomes.json`: the library run's SHA-256 is `0e2f9d09fdbdf9a1c6b79ef8e0be777410136a8b5505e7d22d9f9ceab4eefee9`, the integration run's `c1f6f944c4b4fa1052386e2e5857a5440b46d7692dc7598d9f24fb83e22dcc3d`.
- After mutation, the sandbox's build output was removed with `cargo clean`.
