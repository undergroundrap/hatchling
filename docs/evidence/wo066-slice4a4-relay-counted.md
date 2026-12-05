# WO-066 slice 4, fourth part B: a harness run's calls counted and held to the owner's limits

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s fourth slice adds a spend limit in dollars, and a limit holds only what Hatchling counts. [Part A](wo066-slice4a4-cut-off-calls.md) counted Hatchling's own paid calls that were cut off after they were sent. This part counts a Claude Code or Codex CLI run's calls. They go to their vendor through the harness relay, which counted nothing before: a run was checked against the owner's limits when it started, then ran to its end. The CLI runs in a cell and is treated as able to try anything, so the relay must not take its word for what a call cost.

## What changed

- **Each counted call is held to the owner's limits before it goes** (`harness_relay.rs`, `usage.rs`). A `POST` to a model or embeddings endpoint asks the run's `usage::Meter` first. Past a limit, or when the limits can't be checked, the relay answers the CLI with a 403 in the limit's words and doesn't forward the call. Counting tokens and listing models cost nothing, so they aren't held.
  - In the broker, the meter is the owner's `usage::Ledger`.
  - In the egress authority, the relay asks the broker over its connection (`Reply::Ask`, `Request::Go`), one ask at a time. An answer to an earlier ask is skipped, and none within 10 seconds refuses the call.
- **Each call is counted as its answer ends** (`usage::relayed`, the relay's `Tap`):
  - from its answer, when it was read to its end, even if the CLI had hung up;
  - cut off, or too large to read its usage from, from what it sent and the most it said it may write, or its events when those are more. The CLI decides when its call ends, and the relay can't see what a model thought before it was stopped.
  - An answer that doesn't stream is billed whole however soon the CLI hangs up, so it's always read to its end.
  - In the authority, each call counted is told to the broker (`Reply::Spent`), which keeps it, dated by its own clock.
- **A call the relay couldn't count is refused with a 400** (`usage::Sent::uncountable`):
  - one that asks for its answer later (`background`), which nothing here would read;
  - one whose most it may write isn't a whole number;
  - to a provider that charges, one that says it may write more than 1,048,576 tokens (`usage::MOST_WRITTEN`), or whose answer doesn't stream and doesn't say its most.
  - Claude Code always says `max_tokens`, and Codex streams, so neither is refused.
- **The run's end cuts its calls in flight at both ends**, upstream and client. The relay then waits up to 5 seconds for them to be counted. A relay dropped unfinished ends its run the same way. No call goes once the run has ended.
- **The answers kept to count calls have their own budget**, 64 MiB for a run, apart from its request bodies'. Each answer is kept up to 8 MiB, and a share counts what is actually allocated.
- **Interim (`1xx`) heads** are read past and not passed on. In the authority, a `Start` sent out of turn still has its handoff socket read, so the connection stays in step.
- **Docs:** `docs/hosted-models.md` and `docs/harness-manifests.md` say how a run is held and counted. The changelog entry is `changelog.d/changed-534-relay.md`. It's **breaking for `hatchling-broker`**: `Relay::start` and `PendingRelay::start` take the run's `usage::Meter`. `hatchling-egress` adds `relay::Upstream::socket`.

## Found before the gate

Three fresh-context reviews read the change before the gate. Each was told what the relay must hold, given the diff, and asked how a CLI that tries anything could get a call past the limits or counted low. Every finding that code can fix was fixed and has a test.

| Review | Finding | Fix |
|---|---|---|
| 1 | A CLI that hung up on an answer that doesn't stream stopped the relay reading it, so the call was counted from what had arrived. | An answer that doesn't stream is read to its end whatever the client does (`Sink`); a client gone is only let go from a drained answer. |
| 1 | The relay didn't know whether a call streamed or the most it may write. | `usage::Sent` reads `stream` and every output bound from what was sent. |
| 1 | A paid call with no stated bound, cut off, couldn't be counted from anything. | Refused with a 400 when its answer doesn't stream (`Sent::uncountable`). |
| 1 | The run's end cut the upstream but left the client's socket open. | Both ends are cut (`Context::end`). |
| 1 | A call told to the broker was dated by the relay. | The broker dates each call it keeps by its own clock (`Ledger::keep`). |
| 1 | Kept answers shared the request bodies' budget. | Their own 64 MiB budget for a run, counted by what's allocated. |
| 1 | An interim `1xx` head was taken as the answer's status. | Interim heads are read past, at most 8, and not passed on. |
| 1 | A `Start` sent out of turn left its handoff socket unread, so the connection fell out of step. | `refuse_out_of_turn` reads it, then answers. |
| 2 | A call asking for its answer later (`background`) would be counted from an empty first answer. | Refused with a 400. |
| 2 | A CLI could cut its call while its last bytes were still being written to it. | A call cut off is counted at the most it said it may write, or its events when more. |
| 2 | A stalled answer cut at the run's end was counted from what had arrived. | Same rule: cut is counted at its most. |
| 2 | A stated most had no ceiling. | A paid call may say at most 1,048,576 tokens. |
| 2 | A relay dropped without finishing left its calls running. | `Relay::drop` ends its run as finishing does. |
| 3 | A bound that isn't a whole number was read as no bound. | Refused with a 400. |
| 3 | An answer too large to keep was counted from what was kept. | Counted at its most, or its events when more. |
| 3 | A plain answer longer than its stated length was passed on in full. | Cut at its stated length, and counted at its most. |

What the reviews raised that code can't settle here (estimates of a call's input that refers to earlier ones, and calls running at once) is written down with WO-066's follow-ups. An interrupted call may be counted above what it cost; the limit errs toward the owner.

## The gate

The gate ran on tree `afed4808`, on top of main at `4d63ecfe`, from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record and the work order's link to it. No frontend file changed.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,612 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |

The tests of the relay, the authority and the ledger (`harness_relay::`, `egress_authority::`, `usage::`) passed ten runs in a row on tree `7bf1e197`, after one of them had timed out once under load: it counted writes to a socket the relay had reset, and now waits for the reset itself, within 5 seconds.

Earlier, before the last reviews' fixes, the full gate was green on tree `d4de479d`. Quick checks failed on clippy's length and complexity lints for two tests, each then split, and on a new test that expected a `401` where the relay, which checks the path first, answers `404`.

## Hand-breaks

Each guard was broken alone against tree `7bf1e197`, which differs from the gated tree by one line: a test helper's read now has a time limit. All 24 breaks failed a test, and the tree was then restored. Unbroken, the 182 relay, authority and ledger tests and the egress relay's 3 passed.

| Guard | Broken to | Caught by |
|---|---|---|
| a call that can't be counted is refused (`harness_relay.rs`) | never | `a_paid_call_that_cant_be_counted_if_cut_off_is_refused` |
| a call past the owner's limits is refused | never | the same, `a_counted_call_past_the_owners_limit_is_refused_before_it_goes` and two more |
| an answer that doesn't stream is drained | never | `an_answer_the_cli_hung_up_on_is_counted_whole` |
| no call goes once the run has ended | it goes | `no_call_goes_once_its_run_has_ended` |
| the run's end cuts its calls | it doesn't | `the_runs_end_cuts_a_call_at_both_ends` |
| both ends are cut | the upstream only | the same |
| a drained sink lets a client that's gone go | never | `a_client_that_hangs_up_is_let_go_only_from_a_drained_answer` and two more |
| a plain answer past its length isn't whole | always whole | `a_plain_answer_past_its_bound_is_cut_there` |
| a tap's share grows by what it allocates | by what it reads | `a_taps_share_of_its_runs_budget_is_what_it_takes` |
| interim heads are read past | never | `interim_heads_are_read_past_and_not_passed_on` |
| a cut call is at least its most (`usage.rs`, `cut_call`) | its events | `a_sent_call_says_whether_it_streams_and_the_most_it_may_write` |
| the ledger dates a call itself | the relay's date kept | `a_ledger_holds_a_harness_runs_calls_and_keeps_them` |
| an embedding isn't held to a most | it is | `a_sent_call_says_whether_it_streams_and_the_most_it_may_write` |
| a background call can't be counted | it can | `a_call_that_cant_be_counted_says_why` |
| a bound that isn't whole can't be counted | it can | the same |
| an answer too large to keep is at least its most | its estimate | `a_relayed_call_is_counted_as_its_answer_ended` |
| `background` is anything but `false` | only `true` | `a_call_that_cant_be_counted_says_why` |
| a paid most is at most 1,048,576 | any | the same |
| an unbounded paid call must stream | it may not | the same, and `a_sent_call_says_whether_it_streams_and_the_most_it_may_write` |
| a cut answer is at least its most | its events | `a_relayed_call_is_counted_as_its_answer_ended` |
| the most is the largest bound | the first | `a_sent_call_says_whether_it_streams_and_the_most_it_may_write` |
| a bound that isn't a whole number is marked | never | `a_call_that_cant_be_counted_says_why` |
| an out-of-turn `Start`'s socket is read (`egress_authority.rs`) | not read | `while_a_relay_serves_only_its_answers_and_its_end_are_read` |
| only the answer to its own ask is taken | any answer | `a_relay_asks_the_broker_and_waits_for_its_own_answer` |

## Mutation

`cargo mutants --in-diff` ran on each crate's part of the diff, in place, with `--timeout 300`, against the library tests of the modules the diff touches.

The full run was on tree `d4de479d`:

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `hatchling-egress` | 1 | 0 | 0 | 0 | 1 |
| `hatchling-broker` | 169 | 132 | 10 | 3 | 24 |

Each miss and timeout was looked at:

- **Tests added for 5 misses:** a relay dropped unfinished stopping in the authority (`a_relay_dropped_unfinished_is_stopped_by_the_authority`); finishing waiting for its calls, and no longer than 5 seconds (`finishing_waits_for_its_calls_in_flight_within_its_bound`, 4 mutants of `Relay::finish`); a tap filled to its last byte without growing (`a_taps_share_of_its_runs_budget_is_what_it_takes`).
- **Equivalent, 3:** `Relay::finish`'s `<` to `<=` on its 5-second wait; `serve`'s `<` to `<=` on the run's deadline; `Sink::flush` to `Ok(())`, as a TCP stream's flush does nothing.
- **Already there, 1:** `Harnesses::run`'s relay serving for the run's timeout plus its grace, where `+` to `-` survives. That line was only rewrapped here; the relay's own deadline is tested in `harness_relay`.
- **Timeouts:** each made tests fail, and other tests waited for an answer that never came. Read limits were added to the waits of `while_a_relay_serves_only_its_answers_and_its_end_are_read`, `relay_once` and `ask`.

Those functions' mutants ran again on tree `7bf1e197` (38 mutants: 30 caught, 4 missed, 2 timeouts, 2 unviable). The 4 missed are the 3 equivalents and the one already there.

- `send_locked` to `Ok(())`: the authority never answers. Two tests fail, and the authority's other tests wait on the broker's connection, which has no time limit of its own; this is a timeout, not a miss.
- `InFlight`'s drop to `()`: nine tests failed, and one waited in `ask` without a limit. With `ask`'s limit, it ran again on the gated tree and was caught; so were the six field deletions in `usage.rs` its filter also matched.

The **unviable** mutants replace a result with `Default::default()`, which its type doesn't have, multiply a time by a time, or shift the two budget constants the other way, which a test's arithmetic rejects at compile time.

`outcomes.json` SHA-256s: the full run's egress `f043a3903aa92add77296839d74d47d8b4628eee2782ee6d772a47f01fb755ce`, broker `72f23cf5391c50bc7ce305109a0bbaa49f95de835a7c879ab42669dce28876b4`; the rerun's `14723e845c0ce990a1f7a568baf7f858491c0d37b0a21a4d674dee041d85ca76`; the gated tree's `853943ded7ac28a85f235036202fc47f423a0c1537d22f2ccca37041b5e1a0d6`. After each mutation run, the sandbox's build output was removed with `cargo clean`.
