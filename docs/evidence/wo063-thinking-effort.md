# WO-063: thinking effort, chosen in Settings

Closes [#877](https://github.com/undergroundrap/hatchling/issues/877), [WO-063](../workorders/workorder-063-thinking-effort-in-settings.md). Slice 1 shipped in #924 (with #921) and #925; slice 2 in the pull request that closes this.

## What it is

- **The broker** (#924):
  - `set_model_reasoning`, the owner's alone, in UI v30. The choice is kept per server and model in the owner directory (`reasoning.json`): at most 16, the earliest dropped first, and the file never grows past what's read back. A file that doesn't read means the operator's setting is used, and the broker logs it.
  - `model_choice::server` applies the choice. `run_launcher::run_model` is the one source of every run's model, subagents included.
- **A refusal said plainly** (#925): a request the model's server refuses as written (400 or 422) ends the run as `RequestRefused` (exit status 67). The chat says the server refused it, most often for the thinking setting. It names the settings to change, and where the server's reply is.
- **The Settings control** (this pull request): **How hard it thinks**, under Model. It offers:
  - the default, off, and each level;
  - whose setting is in use, and a way back to Hatchling's;
  - what a level costs through OpenRouter.

  It's hidden when no model is set.

## Measured on the side install

A release build of this branch ran on the side install (`/var/tmp/hfr`), hosted through OpenRouter, with the side install's own settings file and test key. The harness chose each effort the way the owner does (`set_model_reasoning`), then ran a task in a new conversation and read each run's trace back (`manage_runs`).

**The task:** "A bat and a ball cost $1.10 in total. The bat costs $1.00 more than the ball. How much does the ball cost? Then: how many prime numbers are there between 100 and 150? Answer both briefly." It needs no tools, and it's passed only when both answers are right (5 cents; 10).

**DeepSeek V4.1 Flash (1017)**, the most-used tool-calling model on OpenRouter that week. Low and high ran 3 and 3, then 2 and 2, in both orders:

| Effort | Thinking tokens, per run (from the trace) | Median time | Passed |
| --- | --- | --- | --- |
| low | 48, 50, 70, 76, 241 (median 70) | 2.5 s, 3.0 s | 5/5 |
| high | 72, 91, 96, 150, 309 (median 96) | 3.0 s, 4.7 s | 5/5 |
| off | 0 | 1.7 s | 1/1 |

High thought about 40% more than low at the median, and off thought nothing. Every request carried the effort chosen (`reasoning.effort`), as each trace shows.

**GLM 5.4**, with thinking off: refused, as its model entry says (reasoning mandatory, no `none`). The server answered `400 Reasoning is mandatory for this endpoint and cannot be disabled.` The chat said:

> The model's server (z-ai/glm-5.4) refused Hatchling's request as it was sent: it doesn't take something in it. Most often that's how hard the model was asked to think: choose Default for it in Settings, beside the model, or change HATCHLING_SCHEDULER_MODEL_REASONING (HATCHLING_SCHEDULER_MODEL_OTHER_REASONING for the second server). Otherwise its server's reply is in this run's activity, under What the model saw, while traces are kept, and `sudo hatchling-broker doctor` checks the setup.

The next run, at low, passed (335 thinking tokens).

**Also seen:**
- **Nemotron 3 Ultra (free)** honoured off, with 0 thinking tokens. Low and high thought the same: medians 196 and 204 on the task. Its model entry lists only high, medium and none, so a level it doesn't take is mapped to one it does. Hatchling sent the effort chosen. Showing which levels a hosted model takes is a later WO.
- **A model that's gone** (`openai/gpt-oss-20b:free`, 404) and **a key over its spending limit** (403) were both said as a model that can't be reached, as they should be for this WO, which is about a refused request. The 403's words could be better, so it's filed as #926.
- **One server failure** (502) was asked again and answered.

The paid runs cost a few cents, under a $2 limit on the test key.

## Seen in the app

On the side install, Settings, under Model:
- "You chose low for this model; Hatchling is set up with the model's default."
- The select on Low, **Think this way**, the note, and **Back to Hatchling's setting**.
- At 375 px nothing overflows. That check found the note squeezed beside the link; now it keeps its width, and the link goes under it.

## Reviews and gates

Each pull request had a fresh-context review before its gate, and its gate ran on the tree it merged:
- **#924:**
  - **Review:** subagents skipped the choice (#921), the file's cap was checked only on read, and a choice could race a model switch.
  - **Gate:** 5,008 workspace tests; 9 hand-breaks caught; mutation with none surviving.
- **#925:**
  - **Review:** the message's claims weren't true (the broker's log, one server's setting, every 400 treated as a setting).
  - **Gate:** 5,011 workspace tests; 7 hand-breaks caught, after a mid-run refusal test was added; mutation with none surviving, the agent's run with its integration tests.
- **This pull request:**
  - **Review:** the note's cost claim, the layout, and tests that couldn't fail on the field name or the redraw.
  - **Gate:** `npm run check` green: 716 unit tests, and 316 live-adapter tests at 100% lines, branches and functions. No Rust changed.
