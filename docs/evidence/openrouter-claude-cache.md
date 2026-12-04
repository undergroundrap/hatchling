# #996, part 1: a Claude model through OpenRouter reads its run's earlier calls from the cache

Part of [#996](https://github.com/undergroundrap/hatchling/issues/996).

## What it was

Every call of a run sends the whole conversation so far. Through OpenRouter, a Claude model only caches a prompt when the request asks for it, and Hatchling's requests never asked. So each step of a run paid full input price for the whole conversation again.

## What it is

- `ChatCompletionsProvider::marks_cache` is true only when the endpoint is OpenRouter's and the model is an `anthropic/` one. A leading `~`, which picks a model's newest version, is ignored.
- On such a request, `request_body` adds OpenRouter's top-level `"cache_control": {"type": "ephemeral"}`. OpenRouter then caches the conversation through its last part, so the next call of the run reads it from the cache.
- The capability probe, asked once, isn't marked. No other endpoint or model gets the field.
- The egress policy already let a top-level `cache_control` through, so it isn't changed.

## Tests

`provider::tests::only_an_anthropic_model_through_openrouter_is_asked_to_cache` checks both the task's request and the probe:

- **Marked (task only, never the probe):** an `anthropic/` model on OpenRouter, the host and vendor in other cases, and a `~anthropic/` model.
- **Unmarked:** `openai/…`, a `:free` model, `anthropic` and `~anthropic` with no slash, `x-anthropic/…`, a lookalike host (`openrouter.ai.example.com`), OpenRouter on another port, another hosted endpoint, and a local one.

Hand-breaks, each failing the test:

- the `~` strip removed;
- the destination check replaced by `true`;
- the vendor check weakened to "any model name";
- the field never inserted.

## The gate

On tree `ccdaaa75`, which has the same blobs as commit `688b7fcf`:

- fmt;
- clippy on 1.98.1 and on 1.85.0;
- audit;
- build;
- tests: core 313, loop 72, egress 179, model 100, agent 314, broker 2537.

## Against OpenRouter (2026-12-04)

This check was run with the maintainer's yes. It cost $0.00079 in all.

**The two calls:**

- **Model:** `anthropic/claude-haiku-5.5`. OpenRouter routed both calls to the same provider.
- **The request:** shaped as Hatchling's. It had a system prompt of about 5.7k tokens, one function tool, `max_tokens` 20, and the top-level `cache_control`.
- **The second call:** the first conversation, plus the model's reply and one more question. That's the shape of a run's next step.

| Call | Prompt tokens | Read from cache | Written to cache | Cost (USD) |
|---|---|---|---|---|
| 1 | 5,684 | 0 | 5,680 | 0.0007204 |
| 2 | 5,702 | 5,680 | 18 | 0.0000695 |

At this model's list price, the second call would have cost about $0.00058 without the cache. With it, the call cost 88% less. The first call pays the cache-write premium once, and every later step of the run reads at a tenth of the input price.

The usage fields are OpenRouter's `prompt_tokens_details.cached_tokens` and `cache_write_tokens`, and its `cost`. Hatchling's usage meter counts tokens, not price. It reads `prompt_tokens`, which includes the cached ones, so the owner's limits and a run's budget count them as before.

Part 2 of #996, sending reasoning back across tool calls, is still to come.
