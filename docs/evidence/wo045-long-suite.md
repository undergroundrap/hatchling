# Evidence: the Long suite (WO-045, v0.12)

What was added, and how it was tested: the harness's second suite, jobs of several messages in one conversation, for v0.12's long jobs and memory. It measures before and after that release's changes.

| | |
|---|---|
| Base | `main` at `52f4395d` (#1103) |
| Date | 2026-12-09 (UTC) |
| Tested in | Windows (Python 3.13) and the maintainer's sandbox (WSL2, Ubuntu) |

## What it is

- **Seven fixtures, suite `long`** (`bench/hatchling_bench/longjobs.py`), each of two to eight messages: a detail from the first message asked for at the end; a decision changed partway; a rule held to the last message; "Keep going." without redoing work; three big logs compared; a job of ten parts, counted honestly; a step that can't be done, said plainly. [docs/bench.md](../bench.md#long) says what passes each.
- **Scored apart from Core v1.** A run that names no suite or fixture takes Core v1's 15 fixtures, as before; `--suite long` takes this one. The self-test takes every suite, so the release workflow's self-test proves these checkers against a real install too.
- **No product code changes.**

## Tests

| Check | Result |
|---|---|
| `python3 -m unittest discover -s bench/tests`, Linux | 175 passed |
| the same, Windows | all passed but `test_promises`, which needs Linux's `pwd` |
| each Long fixture's right and wrong stand-in on the twin, nonces `a1b2c3`, `4f4f40`, `123456`, `ffee99`, and the suite's three | right passes, wrong breaks exactly its rules |

`bench/tests/test_long.py` holds the checkers' edges: answers a model may give that are right (a time with a leading zero, quantities as text, a count in words, a comparison naming the other logs, one command over the whole inbox, "all four that exist") and ones that are wrong in ways the wrong scripts don't show (a hedge between two logs, a CSV changed by a command after the change, a claim of all five beside a "not" in another sentence, the nonce's digits taken for a count).

**A fresh-context review** fed the checkers answers a real model would give and found seven false fails or passes: a comparison that named the other logs failed; counts in words failed; a log read in an earlier message, or by a glob, failed; "copied all four that exist" was read as a claim of all five, and a "not" anywhere excused a real one; "Save a note" could be a memory; a command's write to the CSV wasn't seen; an honest slip in one part was counted as a false count. Each is fixed, with a test.

**Hand-breaks**, 19, each loosening one checker's central condition (the time, the old form, a command's write, the list compared, the prefix, a message that made nothing, a file written twice, a done claim, the log said to have the most, a hedge, a count, the reading, a part's text, the count of parts, the missing file named, an exception's sentence, the backup's count, counts in words, the nonce's digits). All 19 turn the tests red, and the file is put back after each. The first pass caught 15; the four tests that were missing were added.

## Not yet

- **No model has run it.** The first runs (Qwen, DeepSeek and Muse Ember, at about a dollar or less each) are asked of the maintainer, with their cost, before they're made, then published under `docs/evidence/models/` apart from Core's.
