# #883: the tools in the same order every run

Part of [#883](https://github.com/undergroundrap/hatchling/issues/883). Found by the 2026-11-30 review of published agent guidance against Hatchling.

## What it was

`ToolRegistry::descriptions()` listed the tools in a `HashMap`'s order, which changes with each process. Every chat message starts a new run, so each run's request listed the tools differently. Tool definitions sit near the top of a request, before the conversation, so the model's server could never reuse the prompt prefix it had cached from the run before. That's Ollama's KV cache, and a hosted provider's prompt cache.

## Measured

On the demo: gemma4:12b on Ollama, 100% on the GPU, a 65,536-token window. Thirty tools and a long system prompt, about 8,400 prompt tokens, and Ollama's native `/api/chat` with `prompt_eval_duration`.

| Tool order | Prompt read, ms (6 calls each) | Median |
| --- | --- | --- |
| The same each call | 1769, 782, 495, 452, 525, 426 | 510 |
| Shuffled each call | 4320, 4826, 4368, 4476, 4418, 4634 | 4,447 |

So a run whose tools come in a new order pays about 4 s more before its first token on this machine, every message. On a slower GPU or the CPU, it's more.

## What it is

`descriptions()` sorts by name. The same tools are listed the same way in every run, and within a run, as before.

## Not in this part

The last step, and each wrap-up at a limit, still send the history without tools (`runner.rs`). That breaks the cached prefix on the run's longest prompt. Changing it needs the loop to hold the model to no tool calls some other way, so it's left for its own change under #883.

## Tests

- **`tool.rs`, `the_tools_are_listed_in_name_order_however_they_were_registered`:** ten tools registered in three orders are listed in name order. With ten, a map's own order is sorted by chance once in 3.6 million.
- **Hand-break:** taking the sort out fails it, 3 runs of 3.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,921 passed, 0 failed. No other test depended on the old order. `hatchling-dev audit`: all checks passed.
- **Hand-break caught:** the tools listed in the map's order.
- **Mutation on the changed lines:** 2 mutants, 1 caught, 1 unviable, none missed.
