# GPT-6.2 and Claude models read the system prompt from the cache (WO-066)

Part of [#534](https://github.com/undergroundrap/hatchling/issues/534).

## What was found

The evaluation harness ran two paid models on their makers' own APIs on
2026-12-06, on `main` at `cd468c11`. Hatchling's own counts, at list prices:

| | `claude-opus-5-5` | `gpt-6.2-astra` |
|---|---|---|
| Runs counted | 75 | 72, then its $30 spend limit |
| Read from the provider's cache | 97% | 54% |
| Cost | $5.12 | $30.05 |

Two things kept the system prompt out of the cache:

- **On OpenAI's API, where it was sent.** It went in `instructions`. [OpenAI's
  guide](https://developers.openai.com/api/docs/guides/prompt-caching) says
  models from GPT-6.2 on put those after the conversation and charge them at
  the full input price on every call. A one-call run read 9,934 tokens, 4,050
  of them from the cache. The other 5,884 on each of the run's calls come to
  3.41 million tokens, and 3.43 million were read at the full price in all.
- **On Anthropic's, the time.** The prompt held when the run started, to the minute,
  ahead of some of its other parts. So a run started in another minute couldn't
  read the last one's prompt from the cache. Moving the prompt alone would have
  brought this to OpenAI's too.

## What changed

- **When a run started** is told after the whole system prompt, not in it.
- **OpenAI's own API** is sent the prompt as the conversation's first message,
  the developer's. `instructions` holds only when the run started. Any other
  Responses server is sent all of it as `instructions`, as before.
- **Anthropic's API:** the prompt's cache mark is at the prompt's end, ahead of
  when the run started.
- **Chat completions** still gets one system message.

## Tested

The tree tested is `0c213f5f`, the change on `main` at `0284487c`. Only
Markdown changed after.

- **Gate:** fmt, clippy `-D warnings` on 1.98.1 and 1.85.0, the audit, and no
  schema drift. nextest: 5,421 passed, 0 skipped, with
  `HATCHLING_REQUIRE_CELL=1` and `HATCHLING_REQUIRE_CGROUP=1`.
- **Review:** a fresh-context review of the first version, which only moved the
  prompt. It found that the time would then spoil the cache between messages. A
  second, of this version, found claims too broad for older models, now narrowed.
- **Hand-breaks:** 12, each made alone on the tested tree, failed a test.
- **Mutation** (`--in-diff`, the model and loop crates): 41 mutants, 39 caught,
  2 unviable.

## What it doesn't do

- **OpenAI's models before GPT-6.2** may read `instructions` first, and so the
  time ahead of the prompt. They cache the prompt within a run, but not from one
  run to the next.

## On the real API

Measured after this merged, in the [model tests](models/README.md): one simple
job on `gpt-6.2-sol` read about 30,000 tokens a run, 98.6% of them from the
cache once its first run had filled it. The same job on `gpt-6.2-astra` before
this read 40% from it. They're different models, so only the share that was
cached can be compared.
