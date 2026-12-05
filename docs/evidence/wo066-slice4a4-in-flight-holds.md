# WO-066, slice 4, fourth part B: calls in flight are held against the usage limits

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). A model call was checked against what had been counted, and counted only once it ended. So calls made at once were each checked against the same count, and could all go just under a limit and pass it together. A harness relay lets up to 16 calls be in flight, and other chats, scheduled work and runs share the same limits. Sixteen Claude Code subagent calls on `claude-opus-5-5` at 32K `max_tokens` could pass a spend limit by about $10, and Codex calls, which say no most, by about $42.

## What changed

- **`usage::admit`:** checking a counted call against the limits and holding its estimate are one step, under one lock (`IN_FLIGHT`, by usage directory, a ticket per call). A call isn't let go while what's counted and the estimates of the calls in flight reach a limit (`Held::InFlight`, in its own words). A call on its own still goes while what's counted is under the limit, whatever its estimate, so calls at once pass a limit by about one call's estimate, as calls one after another do. Only about: the estimate isn't the bill, since a cache write costs more than its input and some text is more tokens than a third of its bytes.
- **`usage::Admitted`** holds the estimate until it's dropped, or released by its ticket (`release`). **`Sent::estimate`:** what the call sends, at a token for every three bytes, and the most it may be billed for writing (`Sent::billed_most`), or, to a server that doesn't charge, the `max_tokens` it says. Priced when its provider charges.
- **`usage::reached`**, the check before a chat or a harness run starts, is unchanged: only what's counted. Each of the run's calls is held to the calls in flight as it goes, so a run isn't turned away for calls that may end in a moment.
- **The egress:** `run_trail::Trail::admit` replaces `over_limit`. `serve::held_back` gives back the hold, and the egress drops it after the call is counted.
- **The relay:** `usage::Meter::allows` takes the call's estimate and gives a ticket. `Meter::ended(ticket, call)` keeps the call, then lets its estimate go. `harness_relay`'s `Admission` ends its call however `relay_one` returns. A call held back only by calls in flight is answered `429` with `Retry-After: 10`, and one past a limit `403`, as before.
- **The egress authority:** `Ask` carries the estimate, `Spent` its ask's number, and `Go` whether the call waits for calls in flight. The broker's `meter_relay` maps each ask to its ticket. It lets the tickets left when the relay ends go, and holds at most 64 asks not yet spent (`MAX_ASKS`). `BrokerMeter` lets go of an ask the broker didn't answer in time, should the broker let it go late.
- **Docs:** [hosted-models.md](../hosted-models.md#a-spend-limit). The unreleased changelog entries `added-534-spend-limit.md` and `changed-534-metered.md` are amended, since this is the same unreleased feature.

## Found before the gate

A fresh-context review read the change before the gate. It found no leak, double release, bypass or deadlock in the holds. The only lock taken under another is `IN_FLIGHT`, then `TALLIES`. It found these, each fixed or answered:

| Finding | Fix |
|---|---|
| `reached` counted calls in flight, so a chat message or a harness run could be turned away before it started, for a call that would end in a moment. | `reached` is only what's counted. Each call is held to the calls in flight as it goes. |
| The docs said calls at once pass a limit by at most one call. The estimate isn't a strict bound. | The docs and the doc comments say about one call, and why. |
| The docs said the CLI waits and asks again. That's the CLI's own retry setting, and unverified. | The docs say its client may wait it out and ask again. |
| An egress authority that asks and never says spent holds estimates until its relay ends, and its map grows. | At most 64 asks not yet spent are held. |
| No test reached the egress's hold through its forward path. | `serve::tests::a_call_in_flight_through_the_egress_holds_the_next_back`. |

Left as it is: a failed run is explained by what `reached` says when it failed, so a run whose call was held only by calls in flight is told the general failure.

## The gate

The gate ran on tree `361cdf71`, commit `363ac384`, on main at `84040f18`. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 331 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,653 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the 209 `usage::`, `harness_relay::`, `egress_authority::`, `run_trail::` and `serve::` library tests passed. Each filter was checked to select tests.

| Guard | Broken to | Caught by |
|---|---|---|
| `admit_on`: holds the call's estimate | holds nothing | four `usage` tests, `a_trails_call_in_flight_holds_the_next_back_until_it_ends` |
| `held_by`: what's in flight counts | doesn't | the same |
| `Sent::estimate`: a free call's stated most | none | `a_calls_estimate_is_what_it_sends_and_the_most_it_may_write`, two more |
| `release`: lets the estimate go | doesn't | four tests |
| `Admitted`'s drop: releases | doesn't | four tests |
| `Ledger::ended`: releases | doesn't | `a_ledger_holds_a_calls_estimate_until_it_has_ended` |
| the relay: `429` for calls in flight | `403` | `a_counted_call_past_the_owners_limit_is_refused_before_it_goes` |
| the relay: `Admission`'s drop ends its call | doesn't | four relay and authority tests |
| `meter_relay`: a spent call's ticket | 0 | `the_broker_holds_each_call_a_relay_lets_go_until_it_is_spent`, `a_relays_asks_hold_at_most_max_asks_calls` |
| `meter_relay`: tickets left at the end let go | kept | the same |
| `meter_relay`: at most `MAX_ASKS` | no cap | `a_relays_asks_hold_at_most_max_asks_calls` |
| `BrokerMeter`: says the call waits for calls in flight | never | `a_relay_asks_the_broker_and_waits_for_its_own_answer` |
| `BrokerMeter`: lets go of an ask not answered in time | doesn't | the same |
| the egress: keeps the hold until the call is counted | lets it go at once | `a_call_in_flight_through_the_egress_holds_the_next_back` |

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, with `--jobs 2` and `--timeout 300`, in a checkout of its own beside the gate. It ran against the `usage::`, `harness_relay::`, `egress_authority::`, `run_trail::` and `serve::` library tests, on tree `0ac377aa`: the gated tree without the egress test. Only tests changed since, so its mutants are the same, and none caught then can be missed now.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `0ac377aa` | 64 | 54 | 0 | 0 | 10 |

- **Unviable:** each replaces a function's result with `Default::default()`, which `Admission`, `Admitted`, `Held`, `Reached`, `Refused` and `EgressResult` don't have.

`outcomes.json` SHA-256: `4fea394342f5a841902630c23cf92a694eff61217cbd0a0b31f139d8b69a3756`. The mutation checkout and its build output were removed after the run.
