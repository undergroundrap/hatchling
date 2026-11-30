# #876: an answer written with thinking off says so

Closes [#876](https://github.com/undergroundrap/hatchling/issues/876). From #872's review: people may not want an answer the model didn't think about, and the chat looked the same either way.

## What it was

When a model put its whole answer in its thinking, Hatchling asked again with thinking off and kept it off for the rest of the run ([model-thinking.md](../model-thinking.md)). That fallback stays: without it, a model like `qwen3.5:9b` answers nothing after a tool. But the answer that follows may be weaker, and nothing said so.

## What it is

- **The broker counts it, not the agent.** The run trail (`run_trail::count`) reads each model request it forwards. A request whose `reasoning` says `enabled: false` or `effort: "none"`, after an earlier call in the session went with thinking on, counts as thinking turned off.
- **The owner's own setting is never counted.** It turns thinking off from the first call, so there's no earlier call that thought.
- **`run_summary.thinking_off` (UI v26):** the count, written only when there is one.
- **The app** adds "Written with thinking off" to the line under the answer (`trailLine`): after the tools it used, or after "Used no tools: this answer came from the model alone."
- **Docs:** `model-thinking.md`, `local-api.md`, `docs/arch/protocol.md` (v26).

## Tests

- **`run_trail.rs`, `thinking_turned_off_after_a_call_that_thought_is_counted`:**
  - Thinking turned off after a call that thought counts. Off from the first call doesn't.
  - Either name of off counts. Thinking on, other efforts, a `reasoning` that isn't an object, the field outside `reasoning`, and a body that isn't JSON don't.
  - A call its server failed on isn't counted.
- **`subagent.rs`, `a_run_summarys_thinking_off_is_sent_only_when_there_is_some`:** the wire form, and a summary without the field reads as none.
- **`live-adapter.test.mjs`:** a run summary with `thinking_off` adds the words to its answer's line, with tools and without, and with none says nothing more.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,922 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 7 caught**, the tests run unbroken first:
  - counted from the first call, and never counted;
  - a call that thought not noted;
  - `enabled: false`, or `effort: "none"`, not read as off;
  - the summary dropping the count;
  - the field sent when it's zero.
- **Mutation on the changed lines:** 11 mutants, 10 caught, 1 unviable, none missed.
- **Frontend:** `npm run check` green; the adapter tests pass (67).
