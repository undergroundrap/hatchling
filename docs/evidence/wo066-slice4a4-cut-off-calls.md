# WO-066 slice 4, fourth part: paid calls cut off after they were sent

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s fourth slice adds a spend limit in dollars. A limit holds Hatchling's count, so [the third part](wo066-slice4a3-metered-requests.md) brought the count closer to what the provider bills. This part counts what was still left out: a paid call that was sent whole and then cut off. The provider bills such a call, but before this part it counted nothing, so a run whose calls kept breaking off could spend past a limit. A harness run's relay is the next part's.

## What changed

- **The egress says when a request has gone** (`hatchling-egress`, `local.rs` and `https.rs`). Once a `POST` has been written whole, before a byte of its answer is read, the forward says 0 to its `progress`; a stream's count of events follows as before. A call cut before then (connecting, the TLS handshake, a cut before it connected) never says it. A `GET` says nothing. The authority carries it to the broker as the `Progress` frame it already sends, so the link needs no new frame.
- **The broker counts a call sent and then cut off** (`serve.rs`, `run_trail.rs`, `usage.rs`). `forward_told` notes whether the call said it was sent, and the events its stream last got to. When such a call fails (its run ended, no answer came in time, its answer broke off or ran past its bound), `Trail::cut_off` writes it to the owner's ledger through `usage::count_cut`:
  - only a counted call to a provider that charges: a call to a model on this machine costs nothing, and isn't counted;
  - its input is what it sent, at a token for every three bytes; its output is the events its stream got to, about a token each (an embedding writes nothing);
  - it's priced at the model its request named, at 1.1x on OpenAI's regional hosts, and marked `cut` in the ledger;
  - a model call's tokens are the run's too: held to its token budget, and in its totals.
- **OpenRouter's price for a call whose cost wasn't stated** (`prices::routed`, new): a call cut off, or a reply that leaves its cost out. A `:free` model costs nothing; an `openai/` or `anthropic/` model is priced at that provider's own list price (an Anthropic id's dots read as its hyphens); any other at the dearest, marked unlisted. A reply that states its cost, as OpenRouter's do, a free model's `0` included, is counted at it as before.
- **Only a stream's events are an estimate on show.** The 0 that says a call was sent isn't told to the chat as what its model wrote.
- **Docs:** `docs/hosted-models.md` says how a cut call is counted, OpenRouter's case, and that it's an estimate, above or below the bill. The changelog entry is `changelog.d/changed-534-cutoffs.md`. It's **breaking for `hatchling-egress`**: `Proxy::forward_watched` says 0 to its `progress` before any of a `POST`'s answer. `hatchling-broker`'s `EgressPath::forward_watched` and the authority's `Progress` frame document the same promise.

## Found before the gate

A fresh-context review read the change before the gate. It found that the never-sent paths say nothing, that the answered and cut branches can't both count one call, that a 0 changed nothing for the other progress readers, and that the model name read from the request is bounded as a reply's is. It found these, now fixed and tested:

| Found | Fix |
|---|---|
| An OpenRouter call cut off was always priced at the dearest, a free model's included: a few Stops on a free model could reach a spend limit | `prices::routed` prices it at the model it asked for (`an_openrouter_call_unstated_is_priced_at_its_model`, `a_paid_call_cut_off_is_counted_from_what_it_sent`) |
| A cut call never reached the run's token budget, so a run whose calls kept breaking off was held only by the owner's limits | Its tokens are the run's (`a_run_whose_paid_calls_break_off_is_held_to_its_budget`) |
| The `EgressPath` and `Progress` docs didn't say a sent call says 0 first, which the count now leans on | Both say it; the changelog marks it breaking for `hatchling-egress` |
| The docs said the bill may be a little more; the estimate can be above it too, as its input is priced as though none came from the cache | The docs and the module say it's an estimate, above the bill or below |
| The authority's progress test held every report to the half-second spacing | It expects the sent report first, and holds the events after it to the spacing |

These stay as they are, and are said here:

- **What isn't seen:** what a model thought without writing, what it wrote after the last count (counts come at most twice a second), and the output of a non-streamed answer that ran past its bound.
- **A Stop in the milliseconds** between the request's last byte and the broker reading the sent report leaves that call uncounted.
- **An error answer whose body broke off** is counted as cut, though an error isn't billed. It's rare, and counting it errs toward the limit.

## The gate

The gate ran on tree `ae88735f`, on top of main at `9a244717`, from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record and the work order's link to it. No frontend file changed.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,588 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |

Earlier quick checks failed on a test's type inference, two lints (a long first doc paragraph, a test over 100 lines) and the authority's progress test; each was fixed and checked again. An earlier full gate on tree `144cefb8` was green; its mutation run found the guard that keeps the sent report from being told as an estimate untested, and `a_call_said_sent_is_no_estimate_of_what_was_written` was added. A gate on tree `b3694868` was green too. Pricing an OpenRouter reply that leaves its cost out at its model came after it; its gate on tree `89d9e2b7` failed only `cargo fmt --check`, on one test's line, which was wrapped for this gate.

## Hand-breaks

Each guard was broken alone against tree `89d9e2b7`, which differs from the gated tree by that one wrapped line. All 14 breaks failed a test, and the tree was then restored.

| Guard | Broken to | Caught by |
|---|---|---|
| a local `POST` says it was sent (`local.rs`) | never | `a_forward_cut_in_flight_ends_at_once_and_hangs_up_on_the_upstream` |
| an HTTPS `POST` says it was sent (`https.rs`) | never | `an_https_stream_says_how_far_it_has_got` |
| only a `POST` says it (`https.rs`) | a `GET` too | the same |
| a call said sent is counted when it fails (`serve.rs`) | never | `a_paid_call_cut_off_after_it_was_sent_is_counted`, `a_run_whose_paid_calls_break_off_is_held_to_its_budget` |
| only a stream's events are an estimate on show (`serve.rs`) | the sent report too | `a_call_said_sent_is_no_estimate_of_what_was_written` |
| its input is the run's (`run_trail.rs`) | not | `a_run_whose_paid_calls_break_off_is_held_to_its_budget` |
| a cut embedding writes nothing (`usage.rs`) | its events | `a_paid_call_cut_off_is_counted_from_what_it_sent` |
| a cut call is marked (`usage.rs`) | not | the same |
| a regional host's 1.1x (`usage.rs`) | its list price | the same |
| OpenRouter's unstated cost at its model, cut or answered (`usage.rs`) | as any provider's | the same, and `an_openrouter_call_counts_at_its_stated_cost` |
| only a model call's tokens are the run's (`usage.rs`) | an embedding's too | the same |
| a `:free` model costs nothing (`prices.rs`) | the dearest | `an_openrouter_call_unstated_is_priced_at_its_model` |
| an Anthropic id's dots are its hyphens (`prices.rs`) | not | the same |
| an `openai/` model at OpenAI's list (`prices.rs`) | the dearest | the same |

## Mutation

`cargo mutants --in-diff` ran on each crate's part of the diff, in place on the hand-breaks' tree (`89d9e2b7`), with `--timeout 300`, against the library tests of the modules the diff touches.

| Crate | Mutants | Caught | Missed | Unviable |
|---|---|---|---|---|
| `hatchling-egress` | 3 | 1 | 0 | 2 |
| `hatchling-broker` | 35 | 29 | 0 | 6 |

- **The unviable mutants** each replace a result with `Default::default()`, which its type doesn't have: `local::forward`, `https::send_or_cut`, `prices::routed`, `usage::price`, `handle_egress_op`, and three of `forward_told`'s.
- A caught mutant that deletes `count_cut`'s check for an empty usage directory wrote a ledger line beside the crate, in the sandbox's copy; it was removed. The unmutated tests leave the tree clean.
- `outcomes.json`: the egress run's SHA-256 is `613be12b394ca23531e4293619f86cc61d60d99e6ae07364ae3e6a2fa9194109`, the broker's `ff7fc9e172d972962b33ab31d7d1e896b65479499991a9704d636c7d50948dbb`.
- After mutation, the sandbox's build output was removed with `cargo clean`.
