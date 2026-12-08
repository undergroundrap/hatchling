# The date and time come after the conversation

Part of [#814](https://github.com/undergroundrap/hatchling/issues/814).

## What it was

A provider's cache, and a local server's, reuse a prompt only up to the first byte that differs. Most of what's the same from run to run came first already: the tools, in the same order every time ([#883](issue-883-stable-tools.md)), and the system prompt ([WO-066](wo066-prompt-cache.md)). Next came when the run started, to the minute, and only then the conversation. Every message starts a run, so every message had the model read all of the chat's earlier turns at full price, or on a machine of your own, in full.

On OpenAI's own API the time was all that was left in `instructions`. Models before GPT-6.2 may read that ahead of everything, so for them it kept the system prompt out of the cache too, from one message to the next.

## What it is

The order a run's model is shown: the tools, the system prompt, what was said earlier, the chat's turns, and only then what's new to this run: the records it carries, when it started, your message, and what's remembered.

When the run started goes as Hatchling's note in the conversation, as its other notes do, because no provider takes a system message there.

## What it doesn't do

- **A chat too long to be sent whole** drops its oldest turns as new ones come, so its start changes with each message.
- **Claude models** cache only up to the marks a request sets, and none is set at the end of the earlier turns. They gain nothing from this yet.

## Tests

`hatchling-loop`, `a_conversations_runs_start_alike`: two runs of one conversation, an hour apart, carrying different records and remembering different things. All the first was shown up to its newest turn, the next is shown too, the same to the byte.
