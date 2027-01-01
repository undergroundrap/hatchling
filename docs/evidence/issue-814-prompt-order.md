# The date and time come after the conversation

Part of [#814](https://github.com/undergroundrap/hatchling/issues/814).

## What it was

A provider's cache, and a local server's, reuse a prompt only up to the first byte that differs. Most of what's the same from run to run came first already: the tools, in the same order every time ([#883](issue-883-stable-tools.md)), and the system prompt ([WO-066](wo066-prompt-cache.md)). Next came when the run started, to the minute, and only then the conversation. Every message starts a run, so every message had the model read all of the chat's earlier turns at full price, or on a machine of your own, in full.

On OpenAI's own API the time was all that was left in `instructions`. Models before GPT-6.2 may read that ahead of everything, so for them it kept the system prompt out of the cache too, from one message to the next.

## What it is

The order a run's model is shown: the tools, the system prompt, what was said earlier, the chat's turns, and only then what's new to this run: the records it carries, when it started, your message, and what's remembered.

When the run started goes as Hatchling's note in the conversation, in your role, as its other notes do: Hatchling sends Anthropic's and OpenAI's own APIs system messages only at the start. So:

- **It says whose words it is:** "This is from Hatchling, not the owner's words: the run started…", and that it needs no reply.
- **On chat completions it goes in one message with your request.** Some local models' templates refuse two messages in a row from the same side.
- **"What the model saw" shows it as Hatchling's note**, apart from what you said.

## What it doesn't do

- **A chat too long to be sent whole** drops its oldest turns as new ones come, so its start changes with each message.
- **Claude models** cache only up to the marks a request sets, and none was set at the end of the earlier turns. They gained nothing from this until [#1594](https://github.com/undergroundrap/hatchling/issues/1594) set one.
- **On OpenRouter**, each message may go to another host, whose cache is empty: calls are kept on one host within a run, not from one to the next.
- **Nothing is measured yet.** The share read from the cache is to be shown on the usage page, and compared when the cheap models are tested again for 0.11. How much a local model skips is up to its server, and to the model: some can't go back to part of what they read.

## Tests

`hatchling-loop`, `a_conversations_runs_start_alike`: two runs of one conversation, an hour apart, carrying different records and remembering different things. All the first was shown up to its newest turn, the next is shown too, the same to the byte.

`hatchling-model`: what's sent up to the time is the same whenever the run started, on Anthropic's API (`when_a_run_started_is_kept_out_of_what_comes_before_it`) and OpenAI's (`when_a_run_started_is_kept_out_of_what_openai_caches`), and a note joins the request after it, and nothing else, on chat completions (`a_note_and_the_request_after_it_go_as_one`).

`model-saw.test.mjs`: the note and your words apart, and the words it's told by are the ones Hatchling sends.

## Tested

With [the usage page's half](issue-814-cache-shown.md), on tree `67177006`, with one locked dependency an older patch version. Only these two files changed after.

- **Gate:** fmt, clippy `-D warnings` on 1.98.1 and 1.85.0, the audit, and no schema drift. nextest: 5,485 passed, 0 skipped, with `HATCHLING_REQUIRE_CELL=1` and `HATCHLING_REQUIRE_CGROUP=1`.
- **App:** typecheck, lint, the design, actions, protocol and seam checks, and 753 unit tests.
- **Review:** a fresh-context review of the order found that the note read as your own words, to the model and in the app, and that it made two messages in a row from your side. All three are fixed.
- **Hand-breaks:** 12, each made alone on the tested tree, failed a test.
- **Mutation** (`--in-diff`, the loop, model, prompt and broker crates): 12 mutants, 10 caught, 2 unviable.
