# WO-066, slice 4, fourth part B: a call whose count can't be written holds the limits

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Each model call is counted as a line added to its day's file in the usage directory, and the limits are checked against those files. A line that couldn't be added was logged and dropped. On a full disk or a filesystem gone read-only, that meant every later call went uncounted too, and no limit tripped. A write that failed partway left a torn line, and the next call's line was joined to it, so it didn't read and was lost as well.

## What changed

- **`usage::append`** makes the call's line first (`Line::of`). A call answered at a time out of range, which can never be written, is refused there and doesn't wait. The line then joins the calls waiting in that directory (`UNWRITTEN`), and they're written oldest first until one can't be. One that can't be written waits in memory. At most 1,024 wait in one directory (`MAX_UNWRITTEN`); past that the oldest is let go.
- **`held_by`:** while a call waits and any limit is set, every model call is held back (`Held::Unwritten`), one no limit governs too, so only calls already in flight join the wait. Each check tries the writes again, so calls go again once the disk has room. The relay answers `403`, as it does for limits that can't be read.
- **`write_line`:** the days past keeping are removed when a day's file is first written, and also while it's still empty, as a full disk may have let it be made but not written. That may make room.
- **`left_to_write`:** a last line a failed write left torn is finished when it's the start of this call's line, so the same call written again is counted once. Otherwise this call's line goes on a line of its own, so it's read whole.
- **`log_unwritten`** logs, once until a count writes again, that one can't be written, and why.
- **Docs:** [hosted-models.md](../hosted-models.md#a-spend-limit) and the `usage` module docs. Changelog: `fixed-534-unwritten.md`. **Breaking for `hatchling-broker`:** `usage::Held` gains `Unwritten`.

A broker that stops while calls wait loses them. Settings › Usage shows only what's written.

## Found before the gate

A fresh-context review read the change before the gate. It found no deadlock: the locks are always taken `IN_FLIGHT`, then `WRITES`, then `UNWRITTEN`, and `TALLIES` after. It found these, each fixed:

| Finding | Fix |
|---|---|
| With only spend limits set, free calls weren't held back. They'd fill the wait, and its cap could let a paid call go uncounted. | While a call waits and any limit is set, every model call is held back. |
| A call that could never be written (a time out of range) would wait for good, and hold every limited call back. | Its line is made before it waits; one that can't be made is refused, and doesn't wait. |
| On a full disk the day's file was made but not written, so the days past keeping were never removed, which could have made room. | They're removed while the day's file is still empty, before the write. |
| A write that got the whole line but its end, written again after a line's end, counted the call twice. | A torn last line that's the start of this call's line is finished. |
| A test's name said a count that can't be written leaves nothing; another didn't show which call the cap lets go. | Renamed, and both assert what waits and what's let go. |
| The changelog didn't say a broker that stops loses what waits. | It does. |

Mutation then found two more, both fixed: the torn-line check had a guard that changed nothing, now removed, and the log-once had no test that could see it, now `log_unwritten`, tested with a flag of its own.

## Found by CI

CI's gate failed `a_call_written_again_after_a_torn_line_is_counted_once` on both toolchains: a call counted 20 tokens where it was 10. The test ran its cases one after another in the same directory, removed and made again. The day's count is read through a cache that knows a file by its path and inode. CI runs each test in a process of its own (nextest), on a runner whose `/tmp` is ext4, and ext4 hands a freed inode straight back. So a case's new file could be read as the last case's, from where that one was read up to. The sandbox's `/tmp` is tmpfs, which never reuses an inode, and the first gate below ran `cargo test`, many tests to a process, so it passed there.

The fix gives each case a directory of its own (commit `eb0758f2`); only the test changed. Run under nextest with its temporary directory on ext4, three times on the tree CI failed and five on the fix:

| Tree | Runs | Failed |
|---|---|---|
| `109d73fd` (CI's, before the fix) | 3 | 2 |
| `207dc6ae` (the fix) | 5 | 0 |

The cache itself is unchanged. A day's file is made again at the same path only when someone removes it by hand, and anyone who can do that can take its counts away directly.

## The gate

The gate ran on tree `207dc6ae`, commit `eb0758f2`: the change, commit `4efd39fe`, merged with main at `70fffd47` (merge commit `0e19d245`), and the test's fix. It ran as CI's `scripts/check.sh` does, with nextest over the workspace, then the doc tests. It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,341 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

Before the fix, the gate ran with `cargo test` on tree `2ca3ce43`, merge commit `0e19d245`: core 332, egress 184, broker 2,661 and dev 236 passed. Its first run, beside the mutation run, failed one test this change doesn't touch: `room_disk::tests::the_stop_steps_close_waits_for_a_mapping_in_use_and_no_more`, whose failing close took 6.0 seconds against its bound of 5. The run alone passed it.

## Hand-breaks

Each guard was broken alone on tree `2ca3ce43`, before the test's fix, and every break failed a test. The tree was then restored. Unbroken, the 143 `usage::`, `run_trail::` and `harness_relay::` library tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| `held_by`: a call waiting holds the limits | doesn't | `a_count_that_cant_be_written_holds_the_limits_until_it_is` |
| any limit holds every call, one it doesn't govern too | only all four set | the same |
| `append`: calls wait, oldest written first | the newest written alone | four tests |
| `write_waiting`: a call that can't be written waits | is dropped | four tests |
| `Line::of`: a call out of range doesn't wait | waits | `a_count_that_cant_be_written_waits_unless_it_never_can_be` |
| at most `MAX_UNWRITTEN` wait | no cap | `at_most_max_unwritten_calls_wait` |
| `append`: a place with none waiting is let go | kept | `a_count_that_cant_be_written_is_written_before_the_next` |
| `all_written`: a place written is let go | kept | `a_count_that_cant_be_written_holds_the_limits_until_it_is` |
| `write_line`: an empty day's file prunes | only a new one | `an_empty_days_file_still_removes_the_days_past_keeping` |
| `left_to_write`: a torn start of this line is finished | written whole again | `a_call_written_again_after_a_torn_line_is_counted_once` |
| `left_to_write`: a file with no line's end is one torn line | read as none | that and one more |
| `left_to_write`: another call's torn line is ended | not | `a_call_after_a_torn_line_is_counted`, one more |
| `log_unwritten`: logged once until a count writes | every time | `what_cant_be_written_is_logged_once_until_it_writes` |

## Mutation

`cargo mutants --in-diff` ran on the change's diff from main, on tree `2ca3ce43`, before the test's fix, in a checkout of its own, with `--jobs 2` and `--timeout 300`, against the `usage::`, `run_trail::` and `harness_relay::` library tests.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `2ca3ce43` | 41 | 38 | 0 | 0 | 3 |

- **Unviable:** each replaces a function's result with `Default::default()`, which `Line`, `Reached` and `Held` don't have.
- Earlier runs, before the merge, found the two fixed above: a guard in `left_to_write` that changed nothing, and the log-once.

`outcomes.json` SHA-256: `6c1d95495c1ac8b58774ce3798a49ba5c9b06bbcaf81461b4edc7153b9a66282`. The mutation checkout and its build output were removed after the run.
