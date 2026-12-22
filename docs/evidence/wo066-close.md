# The last tests, a conversation the agent's turn opens, and what fills a prompt (WO-066)

Closes [#534](https://github.com/undergroundrap/hatchling/issues/534).

Each acceptance criterion was read against the code and its tests. Five had the behavior and no test of all they ask. This adds those tests, one change to what's sent, and the last of slice 4's readers.

## What changed

**On Anthropic's API, a conversation opens with the person's side.** A chat that carries on a run that stopped, with nothing answered before it, opens with the broker's record of that run, in the agent's role. Anthropic's docs don't say whether a conversation may start there. Now one line goes before it: `[Earlier in this conversation]`.

- It's Hatchling's own line, the same each time. It says nothing the person didn't.
- It's sent only on the Messages API, and only when the first turn is the agent's.
- The cache marks are where they were: the tools, the system prompt and the conversation. The line is there on every call of the run, so what follows it can still be read from the cache.

## What fills a prompt on the vendors' own APIs

The context panel says what filled the model's window: the system prompt, the tools, the memory and the conversation. The broker works it out from the size of each part of the request it forwarded (`prompt_parts::measure`). It read only a chat-completions request. On Anthropic's API it left out the system prompt and counted the memory as conversation. On OpenAI's it gave no split.

Now it reads each API's request in that API's own shape, told by the request's path:

| Part | Messages | Responses |
|---|---|---|
| System | `system`, and the line above | the developer's message, and `instructions` |
| Tools | `tools` | `tools` |
| Memory | the recalled block, though it shares a turn with the owner's words | the message that holds the block |
| Conversation | the rest of the turns: words, thinking, tool calls and their results | the rest of the input: words, reasoning, tool calls and their results |

- **The parts still sum to the server's count.**
- **A request it doesn't know gets no split:** a role, a block or an item it has no part for, or another API's body. When that call is the run's largest, the panel says what filled it isn't known. Before, it kept the split of a smaller call.
- **No protocol field changed.**

The tests measure the bodies `MessagesProvider` and `ResponsesProvider` build, over a run of two calls with thinking, a tool call and a result that copies the memory's label. Each part has a test on each API (`prompt_parts::tests`), and `the_largest_prompt_is_split_from_the_request_forwarded` holds it in a run.

The owner's own first message can't be told from the opening line when it's those exact words and the agent answered it. Those few tokens then count as Hatchling's.

## The criteria that had no whole test

| Criterion | What was missing | Its test |
|---|---|---|
| The key goes to its own server and no other | a Messages call, and a second server the run may reach | `a_messages_runs_key_goes_to_its_own_server_and_no_other` (`hatchling-agent`), `a_messages_calls_key_goes_to_its_own_destination_and_no_other` (`hatchling-broker`) |
| A chat run on the Messages API | the end-to-end test ran a worker, not a chat | `a_chat_runs_end_to_end_over_the_messages_api` |
| A chat run on the Responses API | the same | `a_chat_runs_end_to_end_over_the_responses_api` |
| Cached tokens on a run's second call | a run of two calls on the stand-in | `a_runs_second_messages_call_shows_what_it_read_from_the_cache` |
| Paid calls refused until the month turns | the turn itself: on the 1st they go again | `a_months_spend_limit_holds_until_the_1st` |

`remote_tool_servers_and_the_vendors_own_search_are_refused` now tries each refusal on a Messages body as well as on a chat-completions one.

The new line has its own: `a_conversation_that_opens_with_the_agents_turn_is_opened_by_a_line` holds the whole request, and `the_opening_line_stays_through_a_run_and_only_where_its_needed` a run of two calls (`hatchling-model`). `a_chat_after_a_stopped_run_opens_with_the_persons_turn_over_the_messages_api` sends one end to end.

## On the real API

One criterion asks for cached tokens on a run's second call on the real API. No new call was made. The numbers are in the [recorded run](models/claude-opus-5-5.json) of `claude-opus-5-5`, on Anthropic's API on 2026-12-06. Each run's tokens are kept, not each call's.

In four of its five `conformance.run` runs, the run made two calls. They read about 31,464 tokens together, about 15,700 each, and 31,188 of them came from the cache. That's more than either call read, so the second read from the cache too.

## What isn't shown

- **Whether Anthropic's API takes a conversation the agent opens.** Its docs don't say, and it wasn't asked. With the line, none is sent.
- **The harness on OpenAI's preset model to the end.** Its criterion asks for a recorded result, and `gpt-6.2-astra`'s is recorded as incomplete: 72 of 72, then its $30 spend limit, three runs short.
