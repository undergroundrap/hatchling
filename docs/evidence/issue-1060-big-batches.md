# Many big results in one turn

[#1060](https://github.com/undergroundrap/hatchling/issues/1060). Found by reading the code; not seen in a run.

## What it was

A model can make many calls in one turn. Each result was cut to a quarter of the model's window, when that's declared, but not all of them together, and what's left of the window is checked only before the next turn. By then the results were in the history whole:

- **With a declared window**, the run had no room even to say where it got to, and ended with no answer.
- **With none, or a large one**, the request passed 1 MiB, the most the broker forwards, and the call failed.
- **On Anthropic's and OpenAI's own APIs**, a run at the end of its window never got its last answer: that call sends the run's tools again, as the API asks, so it was always larger than the one that didn't fit.

## What it is

- **A turn's results are cut together.** When the run couldn't even answer with them, the longest are cut to half as much, and half again, until it can go on with its tools, with 1 KiB of each at the least. Short ones stay whole. The model reads where each was cut, from how much, and that it was too much with the rest of the turn's.
- **When there's no room to go on with that,** the run answers with as much of them as fits.
- **A request the broker wouldn't forward counts as one with no room**, on all three kinds of model API, whether the window is declared or not. So a long run that reaches 1 MiB wraps up with an answer, where its call used to fail. The bound is 4 KiB short of it, for what's added as a request is sent.
- **On Anthropic's and OpenAI's own APIs, a run that goes on leaves room for its last call**: 64 KiB, and a sixteenth of the window when it's declared.
- **A chat that still runs out of room says to ask for less at once**, and then that the window may be too small. It only said the second.

The cutting is for runs that keep to their room: chats, and what's scheduled. The background loops and research don't, and are as they were.

A turn whose results leave room to answer is as it was: nothing is cut that wasn't before.

## Tests

- `hatchling-loop`: `a_batch_too_big_for_the_context_is_cut_and_the_run_goes_on`, `a_batch_the_run_cant_go_on_from_still_ends_with_an_answer`, `a_second_batch_is_cut_to_the_room_the_first_left`, `a_run_with_no_room_to_keep_to_is_not_cut`.
- `hatchling-model`: `a_request_the_broker_wouldnt_forward_never_fits`, and the same on Anthropic's and OpenAI's APIs, with `a_run_with_no_room_to_go_on_has_room_to_answer` on each.
- `hatchling-broker`: `a_bodys_bound_is_the_proxys` holds the model's bound to the broker's.

## Tested

On tree `acd5a28f`, with one locked dependency an older patch version. Only this file changed after.

- **Gate:** fmt, clippy `-D warnings` on 1.98.1 and 1.85.0, the audit, and no schema drift. nextest: 5,493 passed, 0 skipped, with `HATCHLING_REQUIRE_CELL=1` and `HATCHLING_REQUIRE_CGROUP=1`.
- **Review:** a fresh-context review found that a run on Anthropic's or OpenAI's own API could never answer once it was out of room, that a cut could make a short result longer, that results could be cut to almost nothing for the run to go on, and that the chat blamed the window alone. All are fixed.
- **Hand-breaks:** 16, each made alone on the tested tree: 15 failed a test, and one didn't compile.
- **Mutation** (`--in-diff`): the model crate's 17 were all caught. Of the loop crate's 22, 16 were caught, 3 unviable and 1 timed out (it never stops cutting). The 2 missed change nothing: cutting first to twice the longest result, which cuts nothing, and swapping one result for a cut of the same length.
