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

## The instructions, from one message to the next (2026-12-27)

The mark at the conversation's end helps within one run. The next message is another run with another conversation, so nothing it sent was found in the cache: the instructions and the tools were paid for in full again. On Anthropic's own API they've had a mark of their own since WO-066.

Now they have one through OpenRouter too. `mark_prompt` sends the system prompt as a text part with its own `cache_control`. An Anthropic model reads the tools before it, so that mark covers both. Every other model is sent what it was before.

Four calls to `anthropic/claude-haiku-5.5` through OpenRouter, with the maintainer's yes, $0.0035 in all. Each pair is two conversations with the same instructions and 12 tools, and another question:

| Marked | Conversation | Prompt tokens | Read from cache | Written to cache | Cost (USD) |
|---|---|---|---|---|---|
| The end only | 1 | 8,953 | 0 | 8,949 | 0.001121 |
| The end only | 2 | 8,960 | 0 | 8,956 | 0.001130 |
| The instructions too | 1 | 8,953 | 0 | 8,949 | 0.001121 |
| The instructions too | 2 | 8,960 | 8,871 | 85 | 0.000110 |

The requests were written by a script in the shape of Hatchling's, not sent by Hatchling. Each call had a session id of its own, as each of Hatchling's runs has, and the same host answered all four. OpenRouter may send another run to another host, which hasn't seen the prompt. The provider keeps a cached prompt for five minutes after its last use, so a message sent later than that pays for the instructions again.

## A chat's earlier exchanges (2027-01-01)

Part of [#1594](https://github.com/undergroundrap/hatchling/issues/1594). The mark at the conversation's end stands somewhere else with each message, so a chat's earlier exchanges were written to the cache again each time. A third mark now stands on the last whole exchange before the new message.

Four calls to `anthropic/claude-haiku-5.5` through OpenRouter, with the maintainer's yes, $0.0054 in all. Each pair is a chat's second message, with one long exchange before it, and its third, with one more:

| Marked | Message | Prompt tokens | Read from cache | Written to cache | Cost (USD) |
|---|---|---|---|---|---|
| The instructions and the end | 2 | 15,729 | 0 | 15,725 | 0.001976 |
| The instructions and the end | 3 | 16,087 | 7,190 | 8,893 | 0.001194 |
| The last exchange too | 2 | 15,731 | 0 | 15,727 | 0.001976 |
| The last exchange too | 3 | 16,089 | 15,679 | 406 | 0.000218 |

As before, a script wrote the requests in the shape of Hatchling's, each call had a session id of its own, and the same host answered all four. Each shape was tried once. Anthropic's own API wasn't tried.

Part 2 of #996, sending reasoning back across tool calls, came with [#1587](https://github.com/undergroundrap/hatchling/pull/1587).
