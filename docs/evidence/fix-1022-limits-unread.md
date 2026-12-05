# #1022, part 1: usage limits that can't be read hold model calls back

[#1022](https://github.com/undergroundrap/hatchling/issues/1022): the owner's usage limits were taken as none when `limits.json` was there and couldn't be opened, read or parsed (an empty one included), and a day's count that couldn't be opened as nothing spent. So every model call went: Hatchling's own, scheduled work's, and a Claude Code or Codex CLI run's through its relay. And because the limits file was renamed into place without being synced, a crash just after a change could leave it empty, which read as no limit.

This part makes enforcement fail closed. Part 2 makes `read_usage` say when the limits couldn't be read, so the app and `hatchling-broker limits` don't write back limits they couldn't read.

## What changed

- **`usage::Held`** says why a model call is held back: a limit reached (`Held::Reached`), or `Held::Unreadable`, when the limits or a count they need can't be read. `usage::reached` returns it, and every caller tells the owner `Held::told`: the chat, scheduled work's notice, a harness run refused, the egress verdict, and the relay's 403 to a CLI.
- **`read_limits`** answers `Unreadable` for a `limits.json` that's there and can't be opened, read whole, parsed or validated, an empty one included, or that is a link to nothing. No file at all is still no limit. `limits`, which the usage report shows, still answers none for those until part 2.
- **A day's count** (`Tally::catch_up`) answers `Unreadable` when its file is there and can't be opened, sized, sought or read; no file is a day with no calls yet. A day's limit needs only the files that can hold today's calls (today's by UTC and the day's before), and a month's limit needs every day's this month, so an older day that can't be read holds back only what a month's limit governs.
- **A clock out of range**, where the day and the month can't be worked out, holds the call back too, where it let it go.
- **`set_limits`** syncs the file before renaming it into place, then syncs the directory. A directory that can't be synced is logged, not a failure, since the limits are in place.
- **Logged once:** a file that can't be read is met on every check, so it's logged once until it reads again.
- **Docs:** `docs/hosted-models.md` and `docs/local-api.md`. The changelog entry is `changelog.d/fixed-1022.md`.

## Found before the gate

A fresh-context review read the change before the gate. It found no path where limits or a needed count that can't be read still let a governed call go, and raised these:

| Finding | Fix |
|---|---|
| One older day that couldn't be read held every call for the rest of the month, though only a month's limit needs it. | A day's limit needs only today's and yesterday's UTC files. |
| The "can't be opened" paths were never reached by a test: on Linux a directory opens, and fails at the read. | Tests with a link to itself (`ELOOP` on any filesystem, as anyone) and a link to nothing, beside the directory. |
| A link to nothing was taken as no file. | It's there and can't be read: `Unreadable`. |
| A clock out of range let the call go. | It holds it back. |
| A directory that can't be synced made a set that had worked answer `unavailable`. | It's logged. |
| The error was logged on every check. | Once until it reads again. |
| Logs and doc comments still spoke only of a limit reached. | Updated. |

The operator view still labels a call held because the limits can't be read as "Refused: usage limit"; that wording is left for the frontend's next change.

## The gate

The gate ran on tree `0f572049`, on top of main at `8dfae408`, from a `cargo clean`, with `sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`. The tree was staged with `git archive`, and the sandbox's tree id is the commit's. The only change after the gate is this record. No frontend file changed.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,630 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |

Earlier full runs were green on trees `601fb7a7` (on main at `189533a5`, stopped when #1021 merged) and `6d299fba` (rebased on `8dfae408`), whose mutation left the two mutants of `log_unread` below.

## Hand-breaks

Each guard was broken alone against the gated tree. All 10 breaks failed a test, and the tree was then restored. Unbroken, the 70 `usage::` and `run_trail::` tests passed.

| Guard (`usage.rs`) | Broken to | Caught by |
|---|---|---|
| limits that can't be read hold the call (`reached_on`) | read as none | `limits_that_dont_read_hold_every_call_back` |
| a count that can't be read holds the call | read as nothing spent | `a_count_that_cant_be_read_holds_back_what_it_counts_toward` |
| a link to nothing is there (`read_limits`) | no file | `limits_that_dont_read_hold_every_call_back` |
| a link to nothing is there (`catch_up`) | no file | `a_count_that_cant_be_read_holds_back_what_it_counts_toward` |
| limits that don't parse are unreadable | none | `limits_that_dont_read_hold_every_call_back` |
| a day's file that can't be opened is unreadable | no calls | `a_count_that_cant_be_read_holds_back_what_it_counts_toward` |
| a day's file that can't be read is unreadable | read as far as it went | the same |
| an older day is skipped only for a day's limit | for a month's too | the same |
| an older day is skipped, not yesterday | yesterday too | the same |
| a month's spend limit needs every day | only a month's token limit does | the same |

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff, in place, with `--timeout 300`, against the `usage::`, `chat_run::`, `schedule_ops::`, `harness::`, `run_trail::`, `serve::`, `harness_relay::` and `egress_authority::` library tests.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `6d299fba` | 52 | 46 | 2 | 0 | 4 |
| `0f572049` (gated) | 52 | 48 | 0 | 0 | 4 |

- **`6d299fba`, missed:** `log_unread` to `()`, and its `!` deleted. Nothing read what was logged. `what_cant_be_read_is_logged_once_until_it_reads` now does, through the tests' log capture, with a flag of its own.
- **Unviable:** each replaces a result with `Default::default()`, which its type (`Step`, `EgressVerdict`, `Reached`, `Held`) doesn't have.
- **Not testable here:** `set_limits`'s syncs. Taking them out changes nothing a test can see without a crash at the right moment; they're there for the crash.

`outcomes.json` SHA-256s: `6d299fba`'s `d7068e394e0b8bd36c98fc5971685b77c5024b0d8bc834660c36a71806f97008`, the gated tree's `76721238d547ad59bb457e0b390896d2fdb2777956f4bb56b28ae550448591e0`. After each mutation run, the sandbox's build output was removed with `cargo clean`.
