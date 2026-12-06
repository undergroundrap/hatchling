# WO-066, slice 6, first part: the harness reads each API, and caps a paid run

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). Slice 6 runs the [evaluation harness](../bench.md) on OpenAI's and Anthropic's own APIs. The harness couldn't have read those runs: it knew only chat completions, and Hatchling speaks Responses to OpenAI and Messages to Anthropic. Every call would have been missed, and each run scored as the model's failure, at the maintainer's cost. So this part, which costs nothing, comes first.

## What changed

- **A run is read the same whichever API it spoke.** `bench/hatchling_bench/wire.py` turns a Messages or Responses request and reply, whole or streamed, into what the checkers read already.
- **The stand-in model speaks all three**, streaming a turn's thinking first on the two new ones, as their models do.
- **A paid run needs `--spend-limit`.** The harness sets it as the install's monthly spend limit before the first call, so the broker refuses a paid call past it, and stops when it's reached. The run that reached it isn't counted.
- **A run the provider ended isn't the model's failing.** One whose last call a hosted provider refused (a rate limit, no credit left) isn't counted: it's run again after a minute, and three in a row stop the harness.
- **The dearest fixture runs last**, so a limit reached in it costs no other.
- **Results say what a paid run cost**, as Hatchling counts it, and how much of what was read came from the provider's cache. One acceptance criterion asks for that on the real API.
- **The self-test job covers the two new APIs** on a real install: the conformance fixtures, the run that stops at its last step, and one that changes the install's settings.

No Rust changed.

## Found before the push

A fresh-context review read the change against the providers' code. It found the request and reply readers, the stand-in's streams and the limit right, and:

| Finding | Fix |
|---|---|
| A long run is out of tokens before it's out of steps, and the agent's note then is another one. On the two new APIs, which are still offered tools, the stand-in wouldn't have known its last step, and the self-test would have failed. | It knows all four of the agent's notes, which a test reads from the agent's source. |
| A provider's refusal was scored as the model's failure: with an account's credit gone, every run left would score 0. | Not counted, run again, and stopped after three in a row. Tested. |
| With two calls under way, the broker can refuse one just under the limit, and that run was scored. | It stops the harness within $5 of the limit. Tested. |
| A paid OpenRouter model needed no limit. | It does; one that's `:free` doesn't. Tested. |
| A run over midnight on the 1st starts the limit again. | It stops the harness. Tested. |
| The self-test job's time limit was less than its steps' together. | Raised. |
| The docs left out that a run stops at 2,000,000 tokens. | Said. |

## Tests

| What | Where | Result |
|---|---|---|
| Every fixture's right and wrong script over each API; a run read the same over all three; the agent's four notes | `bench/tests`, on the offline twin | 126 passed, on Linux, these and the rest |
| Two Responses replies OpenRouter really sent | the same, from `crates/hatchling-model/src/fixtures` | in those |
| The limit: needed, set, read back, reached; a provider that refuses | the same | in those |
| The stand-ins on a real install, over each API | the release workflow's *evaluation harness self-test* | in this PR's checks |

## Hand-breaks

Each guard was broken alone in a copy of the harness, and its tests run: **74 of 74 caught**, unbroken green. A first run, of 57, caught 53. The four missed had tests too weak to tell, and were tightened: thinking read as the answer (two), a last step with no tools offered, and a run's tokens summed.

| Where | Broken |
|---|---|
| A request | either API not recognised; results, notes or schemas lost; turns split or joined; a path escaped; the probe missed, or any lone tool taken for it |
| A reply | a stream cut off read as whole; thinking read as the answer; an item taken before it's finished; an error read as a reply; cached tokens miscounted |
| The stand-in | its last step missed, with tools or without; the API it was asked in not noted |
| The limit | not needed, not set, not read back, the owner's others dropped, not stopped at, passed by one, the run counted; the month turning; calls held back near it, and not far from it; the cost |
| A provider that refuses | counted, not waited for, not stopped after three, or taken so on a local server |
| The self-test | the API not set, not kept through a fixture's settings, or not checked |
