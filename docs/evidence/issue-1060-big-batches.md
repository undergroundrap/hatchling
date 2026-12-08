# Many big results in one turn

[#1060](https://github.com/undergroundrap/hatchling/issues/1060). Found by reading the code; not seen in a run.

## What it was

A model can make many calls in one turn. Each result was cut to a quarter of the model's window, when that's declared, but not all of them together, and what's left of the window is checked only before the next turn. By then the results were in the history whole:

- **With a declared window**, the run had no room even to say where it got to, and ended with no answer.
- **With none, or a large one**, the request passed 1 MiB, the most the broker forwards, and the call failed.

## What it is

- **A turn's results are cut together.** When the run couldn't even answer with them, the longest are cut to half as much, and half again, until it can go on with its tools. Short ones stay whole. The model reads where each was cut, from how much, and that it was too much with the rest of the turn's.
- **Never below 1,024 bytes each to go on.** With less of each there's no room left to work in, so the run answers with what it has, cut as far as that takes.
- **A request the broker wouldn't forward counts as one with no room**, on all three kinds of model API, whether the window is declared or not. So a long run that reaches 1 MiB wraps up with an answer, where its call used to fail. The bound is 4 KiB short of it, for what's added as a request is sent.

A turn whose results leave room to answer is as it was: nothing is cut that wasn't before.

## Tests

- `hatchling-loop`: `a_batch_too_big_for_the_context_is_cut_and_the_run_goes_on`, `a_batch_the_run_cant_go_on_from_still_ends_with_an_answer`, `a_run_with_no_room_to_keep_to_is_not_cut`.
- `hatchling-model`: `a_request_the_broker_wouldnt_forward_never_fits`, and the same on Anthropic's and OpenAI's APIs.
- `hatchling-broker`: `a_bodys_bound_is_the_proxys` holds the model's bound to the broker's.
