# #1022, part 2: limits that can't be read are said, and never sent back

[#1022](https://github.com/undergroundrap/hatchling/issues/1022): part 1 ([#1023](https://github.com/undergroundrap/hatchling/pull/1023), `fix-1022-limits-unread.md`) made enforcement fail closed. The usage report still showed limits that couldn't be read as none. The app and `hatchling-broker limits` set all four limits at once from what they read, so changing one afterwards wrote the others back as none, lifting the hold for good.

## What changed

- **The usage report** (UI schema v34) says `limits_unread` when the limits are there and couldn't be read, and `spent_unread` when this month's count couldn't all be read, or the clock is out of range, which enforcement holds calls back for too. Each is left out when false.
- **`hatchling-broker limits`** shows each limit, or each amount used, that couldn't be read as "couldn't be read", never as no limit or nothing spent, with a line on what Hatchling holds back. While the limits can't be read, a change is refused unless it's `set … --afresh`, which sends that one limit and no other, never the ones the report showed. `clear` never takes `--afresh`, since clearing limits that couldn't be read would lift every hold.
- **Settings › Usage** says so first. The limits form and the meters use no limits when they couldn't be read, whatever the broker sent, and the form says saving sets all four as written. A count that couldn't be read is said in each meter, with no meter bar that would read as nothing spent.
- **Held-back calls:** a run's model calls held back are said as held back by a limit or the run's token budget, naming every cause (a limit reached, the limits or their count unreadable, the run's budget spent), where they read as "refused at your usage limit".
- **Docs:** `docs/local-api.md`, `docs/hosted-models.md`, `docs/arch/protocol.md` and `docs/arch/distribution.md` (v34). The changelog entry is `changelog.d/fixed-1022.md`.

## Found before the gate

A fresh-context review read the change before the gate. It found no client path that still writes back limits it was told couldn't be read, and raised these:

| Finding | Fix |
|---|---|
| A clock out of range read as nothing spent in the report, while enforcement held every governed call. | Reported as `spent_unread`. |
| `clear … --afresh` with limits that couldn't be read would write no limits at all, lifting every hold. | `clear` doesn't take `--afresh`; setting one does. |
| The app's form was empty only because the broker sent no limits; nothing in the app made it so. | The form and meters use no limits when `limitsUnread`, tested with a report that carries some. |
| The new held-back wording left out the run's token budget, which the same count includes. | Every cause is named. |
| A count that couldn't be read drew meters at 0 of the limit. | Each meter says it couldn't be read, and draws no bar. |
| The docs said Settings marks each limit unread; only the CLI does. | Corrected. |

Not changed: a month's count that can't be read also shows today's amounts as unread in the CLI and the app, though a day's limit needs only today's and yesterday's files. The report counts the month whole; the line says what's held back.

## The gate

The gate ran on tree `30610f73`, commit `01efe646`, on top of main at `3567fb4c` (#1023), from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 331 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,634 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |
| frontend `npm run check` (Windows, node 22.17.0) | 724 unit tests passed; live adapter 321 and operator 16 at 100% lines, branches and functions; typecheck, lint, design, actions, protocol, seam and format checks ok |

## Hand-breaks

Each guard was broken alone against the gated tree, and every break failed a test. The tree was then restored. Unbroken, the 69 `usage::` and `limits_cli::` tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| `report`: limits that can't be read are said | not said | `limits_that_dont_read_hold_every_call_back` |
| `report`: a count that can't be read is said | not said | `a_count_that_cant_be_read_holds_back_what_it_counts_toward` |
| `report`: a clock out of range is said | not said | `a_clock_out_of_range_holds_back_and_reads_as_unread` |
| `parse`: `clear` refuses `--afresh` | takes it | `afresh_is_read_after_a_change_and_nowhere_else` |
| `parse`: a trailing `--afresh` is read | ignored | the same |
| `parse`: `limits --afresh` alone isn't a command | shows | the same |
| `run`: no change while unread without `--afresh` | changes | `limits_that_couldnt_be_read_are_never_sent_back` |
| `run`: never sends the limits the report showed when unread | sends them | the same |
| `run`: says the limits were set afresh | silent | the same |
| `describe`: each limit unread | shown as set | `what_couldnt_be_read_is_said_never_as_none_or_nothing` |
| `describe`: each amount unread | shown as read | the same |
| `describe`: the limits line | missing | the same |
| `describe`: the count line | missing | the same |

The frontend's 11 guards were broken the same way, one at a time, each built with `npm run build` and run against `live-usage` and `settings-usage`: the adapter's two flags, `unreadNote`'s two notes, the section's note, the form's note, the form's flag, the form's and the meters' no-limits, and the two meters' unread forms. All 11 failed a test.

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, with `--jobs 2` and `--timeout 300`, in a checkout of its own beside the gate, against the `usage::` and `limits_cli::` library tests.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `30610f73` (gated) | 18 | 16 | 0 | 0 | 2 |

- **Unviable:** each replaces a result with `Default::default()`, which its type (`Command`, `UsageReport`) doesn't have.
- `if` conditions aren't mutated by cargo-mutants; the hand-breaks above break each one.

`outcomes.json` SHA-256: `ef887b10e56fdacf886ab6ee5d9ecc391079d04dcaa7fb7374b19112a3eb49d5`. The mutation checkout and its build output were removed after the run.
