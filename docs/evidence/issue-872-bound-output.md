# #872, slice 1: each model call's output is bounded

Part of [#872](https://github.com/undergroundrap/hatchling/issues/872). Found in WO-059's and #811's trials on the side install, with `gemma4:12b` on Ollama, 2026-11-30.

## What it was

Twice in one afternoon, a chat answer showed "Thinking" for over four minutes and never answered, until it was stopped by hand. The broker's log showed the model's request accepted and nothing after. Ollama was busy the whole time.

Nothing bounded what one model call wrote. The agent's requests carried no `max_tokens`, so a model thinking in a loop kept going until the run's own deadline, if it had one.

**How much that is.** On the demo, `gemma4:12b` alone on the GPU writes about 90 tokens a second. Two calls with `num_predict` 1,500 took 15.9 s and 16.6 s, with a 65,536-token window loaded. A four-minute call is thousands of tokens. The same calls show an ordinary long answer, thinking included, fits in 1,500.

## What it is

- **Every request carries `max_tokens`.** That includes the capability probe's. It's `answer_tokens(window)`: the room each request already keeps for its answer (`room_kept`, an eighth of the declared window, at least 1,024), at most `MAX_ANSWER_TOKENS` (16,384). Without a declared window, it's `ANSWER_TOKENS` (8,192). The demo declares none, so its calls end within about a minute and a half on that model.
- **A reply cut off while it was still thinking** has `finish_reason` `"length"`, thinking, and no text or tool call. It's now `ThoughtOnly`, not `CutOff`, and is asked again with thinking off, as a reply that is all thinking already was. A reply cut off after it said something is `CutOff`, as before.
- **A server that won't take the field.** If it refuses the capability probe as written (400 or 422), the probe is asked once more without the bound, among its tries and never on the last. If that's taken, no request of that provider's carries the bound. Any other status ends the probe as before. A task's refusal is the failure, as before: the probe is where the bound is tried.

Checked on the demo's Ollama, its OpenAI-style endpoint, `max_tokens` 60:
- **Thinking on:** `finish_reason` `length`, the content empty, 220 characters of thinking in `reasoning`, 60 completion tokens. That's the shape now asked again with thinking off.
- **Thinking off:** `length`, 290 characters of content, no thinking. That's a cut-off, as before.

No wire change to Hatchling's own protocol: the field goes to the model's server, through the same egress.

## Not in this slice

- **Showing thinking as it streams.** The agent's model calls aren't streamed, and the chat's token count adds each call's `completion_tokens` when the call ends. So a long call shows a still count, whatever it's doing.
- **A stall the owner can see.**
- **Measuring runaways again** on the trial's prompts, with the bound.

## Tests

In `crates/hatchling-model/src/provider.rs`:
- `the_answer_bound_is_the_room_kept_up_to_a_ceiling`
- `every_request_carries_the_most_the_model_may_write`: the probe and a task, with no window, 32,768 and 1,000,000.
- `an_endpoint_that_refuses_the_bound_is_asked_without_it`: 400 and 422; refused twice; refused on the last try; a task's refusal.
- `a_reply_cut_off_while_thinking_is_asked_again_with_thinking_off`: end to end through `next_action`, and each cut-off shape.
- `a_servers_failure_at_the_probe_is_asked_again`: now pins that 401, 403, 404 and 429 end the probe at once.
- `the_capability_probe_is_one_required_tool_call`: the probe's exact body, with its bound.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,913 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 12 caught**, the tests run unbroken first:
  - no bound sent;
  - the bound ignoring the window;
  - no ceiling;
  - a refused probe keeping the bound;
  - any refusal dropping it;
  - 422 not dropping it;
  - the last try spent dropping it;
  - a reply cut off while thinking taken as cut off;
  - a tool call, or text, not counted as saying something;
  - the probe unbounded;
  - a task unbounded.
- **Mutation on the changed lines:** 28 mutants, 27 caught, 1 unviable, none missed.
