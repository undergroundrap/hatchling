# WO-050: fuzzing what comes from outside

Measured on 2026-12-22, on GitHub's 4-core machines, with the pinned nightly and `cargo-fuzz` 0.13.2. Each run started from the seeds in the repository and the inputs that CI had kept from main. The runs: [the hours](https://github.com/undergroundrap/hatchling/actions/runs/51162660623), [`chat_stream` again](https://github.com/undergroundrap/hatchling/actions/runs/51168110146), [`session_messages` again](https://github.com/undergroundrap/hatchling/actions/runs/51170432403), and [the planted faults](https://github.com/undergroundrap/hatchling/actions/runs/51163269413).

## An hour for each target

Four processes for 3,600 seconds each, so four hours of processor time for each target. Coverage is libFuzzer's count of edges reached.

| Target | Inputs tried | Coverage at the start | At the end | Found |
| --- | --- | --- | --- | --- |
| `egress_policy` | 90 million | 2,143 | 2,165 | nothing |
| `strict_json` | 248 million | 11,132 | 11,840 | nothing |
| `session_messages` | 108 million | 11,145 | 15,434 | nothing |
| `session_frames` | 1,053 million | 68 | 68 | nothing |
| `model_reply` | 96 million | 2,390 | 2,416 | nothing |
| `chat_stream` | 44 million | 1,042 | 2,303 | nothing, on the second try |
| `messages_reply` | 85 million | 1,192 | 3,214 | nothing |
| `responses_reply` | 76 million | 1,309 | 3,660 | nothing |
| `skill_manifest` | 258 million | 2,584 | 2,617 | nothing |
| `trust_roots` | 1,072 million | 549 | 549 | nothing |
| `web_text` | 124 million | 564 | 564 | nothing |
| `held_secret` | 173 million | 802 | 802 | nothing |

`session_messages` was run for a second hour from repaired seeds: 100 million inputs, 14,893 at the end, nothing found.

**The one failure was the target's, not the parser's.** `chat_stream` stopped after some minutes: it asked that a decimal number written out and read again is the same number, and `serde_json` as Hatchling builds it may read the neighbouring one. Nothing in Hatchling depends on the last bit of a decimal. The check now allows one bit, with a test of its own.

**Two seeds were no messages.** `session_messages` had three starting inputs, and two of them weren't accepted: one had a misspelled name from its first day, the other lacked a field added since. Both are repaired and seven are added. A test in `hatchling-core` reads each as exactly one message, so the next changed field fails there.

## A fault put into each parser

One fault for each, run as CI runs it, for 60 seconds.

- **Eleven of twelve were found, each within 2 seconds.** Most fail on a shape: an empty text where one is expected, a line that begins with `id:`, a frame of a given length.
- **`session_messages` missed its fault within the minute.** Three were tried, and the last changed one number of one field when it was 100 or more. From the kept inputs it wasn't found in 60 seconds nor in 600. From the seeds alone it was found once after 60 seconds and once after 212.

So a minute finds a parser that fails on a shape. It isn't enough for a fault that needs one value in one field out of hundreds: that's what the unit tests and mutation testing are for.

Two ways to get more out of the minute were measured, three times each, on `session_messages`. A dictionary of the protocol's 1,050 names made no difference to the coverage reached. Four processes in place of one kept 1.8 times as many new inputs, and both together reached 0.4 percent more. Neither found that fault, so neither was added.
