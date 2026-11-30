# #877, slice 1: choosing how hard the model thinks

Part of [#877](https://github.com/undergroundrap/hatchling/issues/877). Ocean, 2026-11-30: models differ in how they think, and an owner should be able to pick the effort they'd pick elsewhere, not just the model's default or off.

## What it is

- **`ModelReasoning`** takes `minimal`, `low`, `medium`, `high`, `xhigh` and `max`, beside `provider-default` and `disabled`. The spellings are OpenRouter's documented levels. `ModelReasoning::EXPECTED` is the one list every setting's error gives, and `effort()` is the level a request asks for.
- **Every request** carries `"reasoning":{"effort":"<level>"}` for a chosen level, the capability probe's too. The provider's default still sends nothing, and `disabled` sends thinking off, as before.
- **A chosen effort is never turned off.** The all-thinking fallback stays limited to `provider-default`. With a level set, a reply that is all thinking is asked again as set, then reported.
- **The settings** take the levels everywhere the thinking mode is read: `HATCHLING_SCHEDULER_MODEL_REASONING`, the second model's `…_OTHER_REASONING`, and an agent's `HATCHLING_MODEL_REASONING`. Their help says so.

## Measured first

The same arithmetic question went to `gemma4:12b` on the demo's Ollama 0.40.13 at each setting, twice. Each cell is completion tokens and characters of thinking:

| Setting | Run 1 | Run 2 |
| --- | --- | --- |
| default | 642, 930 | 622, 963 |
| low | 635, 1,251 | 768, 1,442 |
| medium | 614, 958 | 609, 968 |
| high | 727, 1,357 | 660, 1,339 |
| none (off) | 302, 0 | 270, 0 |

That local model doesn't heed the levels, only off. `docs/model-thinking.md` says so, and that the levels are for hosted models, where OpenRouter makes the thinking budget a share of the output limit.

## Not in this slice

Choosing the level in the app's Settings, beside the model. That needs the setting on the local API (a wire change) and a control, so it's slice 2.

## Tests

- **`model_reasoning.rs`:** each spelling parses, serializes and round-trips and is in `EXPECTED`. Only a chosen level is an effort. Near misses (`none`, `High`, `x-high`, a trailing space) are refused.
- **`provider.rs`, `a_chosen_effort_goes_on_every_request_and_is_never_turned_off`:** for each level, the probe and every request carry it, and a reply that is all thinking is asked again with the effort, never turned off. The default still sends nothing.
- **The broker's and the agent's config tests:** `high` and `xhigh` are read, and a bad value is refused with `EXPECTED`.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,922 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 4 caught:**
  - the effort not sent;
  - a chosen effort turned off like the default;
  - a level not counted as an effort;
  - the levels not read from the setting.
- **Mutation on the changed lines:** 11 mutants, 11 caught.
