# WO-064: the accounts, streamed and sent whole

[WO-064](../workorders/workorder-064-a-calls-progress-as-it-streams.md)'s second criterion: a run's counted tokens, its usage-limit charge and the trace's view of each reply match whether its calls stream or are sent whole. Five runs each way, then five more each way in the other order.

## How

- **The builds:** the release build of slice 3's tree `a0de40c0`, and the same tree with one change, the provider's `streams` starting false, so every task call is sent whole. The two `hatchling-host` binaries are byte-identical, as they should be.
- **Where:** the demo's side install, gemma4:12b on Ollama, the same task each run, in a new conversation: work out 1234 × 5678 on the agent's computer, then write about 400 words and end with the product. So most runs make several calls, some with a tool between.
- **What was read, for each run:**
  - the broker's `run_summary`: model calls, tokens written, the most read by one call;
  - `read_usage` before and after: today's calls and tokens, and what's `spent` toward the owner's limits (set far out of reach, so the broker reports a charge);
  - the usage ledger's lines written during the run;
  - the run's trace, through `manage_runs`: each call's reply as kept, parsed, and the usage it reports.
- **Streamed or not:** the app's estimated steps. Each streamed run had 28 to 52, each run sent whole none.

## Results

Each cell is the same number read from the summary, the ledger, the usage report and the trace, in that order where there are four. The limit charge is set against the ledger's tokens read plus written.

**Streamed first** (the first run loaded the model):

| Run | Answer | Calls | Written | Read | Most read by a call | Limit charge | Estimated steps |
|---|---|---|---|---|---|---|---|
| 1 | 100.7 s | 9 / 9 / 9 / 9 | 948 / 948 / 948 / 948 | 91,523 / 91,523 / 91,523 | 12,040 / 12,040 | 92,471 / 92,471 | 41 |
| 2 | 125.7 s | 3 / 3 / 3 / 3 | 630 / 630 / 630 / 630 | 32,619 / 32,619 / 32,619 | 10,957 / 10,957 | 33,249 / 33,249 | 29 |
| 3 | 48.8 s | 2 / 2 / 2 / 2 | 992 / 992 / 992 / 992 | 21,790 / 21,790 / 21,790 | 10,960 / 10,960 | 22,782 / 22,782 | 39 |
| 4 | 51.3 s | 4 / 4 / 4 / 4 | 996 / 996 / 996 / 996 | 44,370 / 44,370 / 44,370 | 11,325 / 11,325 | 45,366 / 45,366 | 45 |
| 5 | 50.2 s | 7 / 7 / 7 / 7 | 852 / 852 / 852 / 852 | 79,669 / 79,669 / 79,669 | 11,887 / 11,887 | 80,521 / 80,521 | 42 |

**Then sent whole:**

| Run | Answer | Calls | Written | Read | Most read by a call | Limit charge | Estimated steps |
|---|---|---|---|---|---|---|---|
| 1 | 43.5 s | 8 / 8 / 8 / 8 | 875 / 875 / 875 / 875 | 79,778 / 79,778 / 79,778 | 11,890 / 11,890 | 80,653 / 80,653 | 0 |
| 2 | 41.3 s | 6 / 6 / 6 / 6 | 1,086 / 1,086 / 1,086 / 1,086 | 67,800 / 67,800 / 67,800 | 11,763 / 11,763 | 68,886 / 68,886 | 0 |
| 3 | 20.6 s | 5 / 5 / 5 / 5 | 1,086 / 1,086 / 1,086 / 1,086 | 55,947 / 55,947 / 55,947 | 11,512 / 11,512 | 57,033 / 57,033 | 0 |
| 4 | 39.8 s | 4 / 4 / 4 / 4 | 663 / 663 / 663 / 663 | 44,384 / 44,384 / 44,384 | 11,332 / 11,332 | 45,047 / 45,047 | 0 |
| 5 | 30.2 s | 3 / 3 / 3 / 3 | 1,352 / 1,352 / 1,352 / 1,352 | 32,989 / 32,989 / 32,989 | 11,143 / 11,143 | 34,341 / 34,341 | 0 |

**The other order, sent whole first:**

| Run | Answer | Calls | Written | Read | Most read by a call | Limit charge | Estimated steps |
|---|---|---|---|---|---|---|---|
| 1 | 21.8 s | 7 / 7 / 7 / 7 | 862 / 862 / 862 / 862 | 79,719 / 79,719 / 79,719 | 11,901 / 11,901 | 80,581 / 80,581 | 0 |
| 2 | 53.2 s | 6 / 6 / 6 / 6 | 812 / 812 / 812 / 812 | 67,776 / 67,776 / 67,776 | 11,760 / 11,760 | 68,588 / 68,588 | 0 |
| 3 | no answer | – / 3 / 3 / 3 | – / 232 / 232 / 232 | 32,494 / 32,494 / 32,494 | | 32,726 / 32,726 | 0 |
| 4 | 15.7 s | 3 / 3 / 3 / 3 | 867 / 867 / 867 / 867 | 21,893 / 21,893 / 21,893 | 10,960 / 10,960 | 22,760 / 22,760 | 0 |
| 5 | 15.5 s | 4 / 4 / 4 / 4 | 812 / 812 / 812 / 812 | 44,386 / 44,386 / 44,386 | 11,333 / 11,333 | 45,198 / 45,198 | 0 |

**Then streamed:**

| Run | Answer | Calls | Written | Read | Most read by a call | Limit charge | Estimated steps |
|---|---|---|---|---|---|---|---|
| 1 | 47.0 s | 8 / 8 / 8 / 8 | 1,330 / 1,330 / 1,330 / 1,330 | 78,059 / 78,059 / 78,059 | 11,443 / 11,443 | 79,389 / 79,389 | 44 |
| 2 | 38.6 s | 2 / 2 / 2 / 2 | 1,035 / 1,035 / 1,035 / 1,035 | 21,791 / 21,791 / 21,791 | 10,961 / 10,961 | 22,826 / 22,826 | 29 |
| 3 | 20.5 s | 6 / 6 / 6 / 6 | 805 / 805 / 805 / 805 | 67,804 / 67,804 / 67,804 | 11,767 / 11,767 | 68,609 / 68,609 | 28 |
| 4 | 20.7 s | 3 / 3 / 3 / 3 | 1,397 / 1,397 / 1,397 / 1,397 | 32,986 / 32,986 / 32,986 | 11,141 / 11,141 | 34,383 / 34,383 | 40 |
| 5 | 27.2 s | 3 / 3 / 3 / 3 | 1,853 / 1,853 / 1,853 / 1,853 | 32,992 / 32,992 / 32,992 | 11,145 / 11,145 | 34,845 / 34,845 | 52 |

- **Every account agrees, in every run, both ways.** The summary, the ledger, the usage report and the trace give the same calls and tokens, and the limit is charged what was read and written.
- **The trace keeps each reply as one JSON body**, streamed or not: 96 replies, each parsed whole at the size the trace lists.
- **One run sent whole had no answer:** gemma4:12b answered with nothing three times and the run said so. The script left before the summary came, so that row has no summary; its usage, ledger and trace still agree.
- **Streaming costs nothing in speed.** Over calls that wrote 300 tokens or more, sent whole wrote 53.5 tokens a second and streamed 52.0. The first order's slower streamed answers were the model's load and more calls; in the other order the two are alike.

## The runaways #872 began with

The two prompts that ran away before the bound (#875), four fresh conversations each, streamed: "For trips under six hours I'd rather take the train than fly. Keep that in mind." and "Also, remember that I work from home on Fridays."

- **No runaway:** each run made 1 to 4 calls, no call wrote more than 856 tokens or took more than 12 s, and every one was far under the bound of 8,192.
- **Each was kept as a memory**, and said so. Two rounds' records stop at that notice: the script took the app's "Remembered: …" message for a failure. The runs weren't failures.
- As in [#872's first trial](issue-872-bound-output.md), the model ran on the GPU, where the runaway was never seen; it was seen with the model partly on the CPU. So this shows the bound and the stream leave ordinary runs alone, not that a real runaway ends: that is held by the unit tests of a run-on reply, and the stream now shows one as it happens.
