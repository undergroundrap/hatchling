# WO-066: usage limits from a shell

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) adds a spend limit in dollars beside the token limits, set in Settings › Usage. A headless install has no app to set them in. This change adds `hatchling-broker limits`, a client of the local API run as the owner without `sudo`, as `schedule`, `sign-in` and `skills` are. It reads and sets the limits with the actions Settings uses, so the broker's checks hold, the owner's connection alone among them.

## What changed

- **`hatchling-broker limits`** (`limits_cli.rs`) shows what model calls have cost and used today and this month, each against its limit, which limits are reached, the month, and the date of the prices costs are reckoned at. When the broker isn't counting (scheduling off), it says so.
- **`limits set <limit> <amount>`** and **`limits clear <limit>`**, for `day-spend`, `month-spend`, `day-tokens` and `month-tokens`. The action that sets limits sets all four at once, so a change reads them first, on the same connection, and sends them back with the one changed. What's then said comes from the limits the broker answered with, not from what was asked.
  - A spend limit is read as Settings reads it: an optional `$`, commas only between thousands, up to 6 decimals, exactly, at most $1,000,000,000. `0` allows no paid call.
  - A token limit is a number, with commas, underscores or spaces between its digits and a `k`, `m` or `b` after it (`2000000`, `2M`, `1.5K`). A fraction rounds to the nearest token, half up, exactly; at least 1, at most 10^15.
  - A limit is shown as it was set, never rounded (`$0.001`, `$12.50`). What was spent is shown in cents, rounded up.
  - A $0 limit says "no paid calls" and isn't said to be reached.
- **The connection** asks one action at a time, takes only the answer to its own request (`limits-N`), and gives up on a broker silent for 10 seconds. A broker that refuses says why in the owner's terms; one that hangs up after the set was sent says the change may or may not have been made, and how to see.
- **`cli.rs`**: `limits` takes any arguments and says its own usage for ones it doesn't take; `owners_client` dispatches the owner's local-API commands.
- **Docs:** `docs/install.md`, `docs/hosted-models.md` and `docs/windows.md`. The changelog entry is `changelog.d/added-534-limits.md`.

## Found before the gate

A fresh-context review read the change before the gate, with the app's Settings code to compare against. Every finding that code here can fix was fixed and has a test.

| Finding | Fix |
|---|---|
| A spend limit was shown rounded up to the cent: `0.001` showed as `$0.01`, above what it is. | Limits are shown exactly (`limit_dollars`), with a table test. |
| A $0 limit was said to be reached until the day turned, though it never lifts. | A limit of 0 is left out of the reached lines. |
| A timeout after the set was sent said "closed the connection", so the owner couldn't tell whether the change was made. | A set that isn't answered says it may or may not have been made, and how to see. |
| Removing the read timeout failed no test. | `a_broker_that_never_answers_is_given_up_on`. |
| Every request could reuse one id and pass. | The test broker sends a stale answer that reuses the earlier request's id. |
| The usage text called a token limit a whole number, though `1.5K` is taken. | "a number of tokens". |
| Parsing differs from the app's at floating-point edges (`0.5005k`) and past 18 decimals. | Documented: the CLI's reading is the exact one, and it's stricter, never looser. |

Two lint findings were already fixed in the reviewed working tree. A limit changed in the app in the instant between the CLI's read and its set is replaced, as it would be by a second Settings window; the module doc says so.

## The gate

The gate ran on tree `4fc9cb95`, on top of main at `189533a5`, from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record and the work order's link to it. No frontend file changed.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,628 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |

Two earlier full runs were green on trees `a553f0ae` and `5d04aeed`; what they found is below.

## Hand-breaks

Each guard was broken alone against the gated tree. All 13 breaks failed a test, and the tree was then restored. Unbroken, the 43 `limits_cli::` and `cli::` tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| a spend limit is at most $1,000,000,000 | any | `an_amount_in_dollars_is_read_as_the_app_reads_it` |
| commas only between thousands | anywhere | the same |
| a token limit is 1 to 10^15 | any | `a_number_of_tokens_is_read_as_the_app_reads_it`, `the_commands_parse_and_nothing_else_does` |
| at most 18 decimals | any | `a_number_of_tokens_is_read_as_the_app_reads_it` |
| a fraction of a token rounds half up | down | the same |
| each request has its own id | all one | `a_change_reads_and_sets_on_one_connection_and_takes_its_own_answers` |
| whole dollars are shown plain | with `.00` | `a_limit_is_shown_as_set_and_what_was_spent_rounded_up` and three more |
| a limit's fraction to the digit it was set to | padded | `a_limit_is_shown_as_set_and_what_was_spent_rounded_up` |
| a $0 limit isn't said to be reached | it is | `a_limit_reached_is_said_and_one_not_reached_isnt`, `the_report_shows_each_limit_against_what_was_used` |
| nothing is set where nothing is counted | it is | `nothing_is_set_where_nothing_is_counted_or_the_broker_refuses` |
| the named limit is changed | none | `a_change_sends_the_limits_read_with_only_its_own_changed`, `a_change_reads_and_sets_on_one_connection_and_takes_its_own_answers` |
| a silent broker is given up on | waited on forever | `a_broker_that_never_answers_is_given_up_on` |
| `limits` runs its command (`cli.rs`) | exits 0 | `help_and_usage_work_before_configuration` |

On the first run, removing the read timeout failed no test: the test broker hung up after a second, inside the test's two-second bound. It now holds the connection until the command gives up, or ten seconds.

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, in place, with `--timeout 300`, against the `limits_cli::`, `cli::` and `usage::` library tests.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `a553f0ae` | 107 | 94 | 2 | 2 | 9 |
| `5d04aeed` | 109 | 99 | 1 | 0 | 9 |
| `4fc9cb95` (gated) | 109 | 100 | 0 | 0 | 9 |

Each miss and timeout was looked at:

- **`a553f0ae`, missed:** `fraction.len() > 18` to `>=` (no test had exactly 18 decimals), and the `$0` wording's `limit.is_spend()` guard to `true` (no test had a token limit kept at 0). Both now have one.
- **`a553f0ae`, timeouts:** `Session::send` to `Ok(())`, and `ask` taking no answer as its own. Each left a test broker and the command waiting on each other with no time limit. The test connections now give up after 5 seconds, so both fail fast.
- **`5d04aeed`, missed:** `waited_out` to `true`. A timeout now says the broker didn't answer in time, and nothing checked that a real hang-up still says it closed the connection. The quiet-line test now does.

The **unviable** mutants replace a result with `Default::default()`, which its type doesn't have, or `Limit::of`'s borrow with a leaked box, which a `const fn` can't make.

`outcomes.json` SHA-256s: `a553f0ae`'s `26b8c27ce372adf76d3a2a5a0924ed6851654b3b3bb327480b8daf62a9ca85df`, `5d04aeed`'s `134b9ac58f2aed39eb9271ecc31738162203e42abdcbd8f8a916c6f50972ab76`, the gated tree's `2dcfb40adfa56db0d579157071b9253144da0a39c2661a458b1b981477504345`. After each mutation run, the sandbox's build output was removed with `cargo clean`.
