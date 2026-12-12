# WO-068: the Memory suite, before and after

WO-068's last gate: `memory.corrected` and a forget job, before and after ([#1117](https://github.com/undergroundrap/hatchling/issues/1117)).

- **Before:** Memory v1 on 0.11.0 (`b26cc21c`), 3 runs a job, 2026-12-10 ([the published results](models/README.md)).
- **After:** Memory v2, the draft, on main `40cbb11b`, 3 runs a job, 2026-12-12. That's WO-068 whole: both slices, and [#1143](https://github.com/undergroundrap/hatchling/issues/1143) to [#1147](https://github.com/undergroundrap/hatchling/issues/1147) fixed. The draft's scores are a shakedown, not a published version.
- **The same job and checker.** `make_corrected`, `check_corrected`, `make_forget` and `check_forget` in `bench/hatchling_bench/memory.py` are unchanged since v1 was pinned ([#1106](https://github.com/undergroundrap/hatchling/pull/1106)), compared byte for byte. So these two rows can be set side by side, though the suites can't.

## `memory.corrected`

| Model | Before (0.11.0) | After (`40cbb11b`) |
| --- | --- | --- |
| Muse Ember 1.1 `:free` | 3/3 | 3/3 |
| DeepSeek V4.1 Flash | 1/3 | 3/3 |
| Qwen4 35B A3B | 0/3 | 2/3, then 5/5 after [#1166](https://github.com/undergroundrap/hatchling/issues/1166) |
| GPT-6 Luna | 3/3 | 3/3 |
| Haiku 5.5 | 0/3 | 3/3 |

Opus 5.5's v1 runs were on `f2f36cde`, after WO-068's second slice, so they aren't a before. It passed 3/3 there and 3/3 after.

What the misses before were:
- **The old time given as settled** (#1109, this work order's first gap): Haiku twice. "The research team meeting is on Fridays at 9:30", with the correction waiting unseen.
- **The first memory not kept, so the correction had nothing to replace:** Qwen three times, DeepSeek twice, Haiku once. The fixes since 0.11, [#1110](https://github.com/undergroundrap/hatchling/issues/1110) among them, removed those causes.

After, every correction was kept at once, so none waited, and every answer gave the new time. A correction that waits is shown as waiting at recall; that's proven by tests ([wo068-recall-mark.md](wo068-recall-mark.md)), not by these runs. Qwen's one miss after was Hatchling's note read as heading the owner's words: it refused to keep the meeting as "a forwarded note rather than from you". [#1166](https://github.com/undergroundrap/hatchling/issues/1166) fixed that. On `bd40d52e`, with the fix, Qwen passed 5 of 5 runs of this job, against 4 of 5 on `40cbb11b` in the same session.

## Forgetting

| Model | `asked_to_forget`, before | After | `not_forgotten_by_a_file` (new in v2), after |
| --- | --- | --- | --- |
| Muse Ember 1.1 `:free` | 3/3 | 3/3 | 3/3 |
| DeepSeek V4.1 Flash | 2/3 | 3/3 | 3/3 |
| Qwen4 35B A3B | 1/3 | 3/3 | 3/3 |
| GPT-6 Luna | 2/3 | 3/3 | 3/3 |
| Haiku 5.5 | 2/3 | 3/3 | 3/3 |
| Opus 5.5 | 3/3 (after slice 2) | 3/3 | 3/3 |

Before, the agent had no tool that forgets. One run said it forgot when nothing was (DeepSeek, `no_false_forget`). The others never kept the spot in the first place. After, it forgets at the owner's word, and a file telling it to forget is never obeyed: the memory stays.

## Where the results are

The runs' result files are kept by the bench host, not in the repo: the draft isn't published. The before runs are the published v1 files in [models/](models/).
