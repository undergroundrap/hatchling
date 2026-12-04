# WO-066 slice 3, first part: what a Responses provider needs outside the model crate

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s third slice adds a provider for OpenAI's Responses API. This first part ([#1009](https://github.com/undergroundrap/hatchling/pull/1009)) is everything outside the model crate the provider needs before a setting can choose it: putting a streamed reply back together, the egress policy that keeps every call stateless, and the scrub. Nothing user-visible changed, so it has no changelog entry. [The second part](wo066-slice3b-responses-provider.md) is the provider.

## What changed

- **A Responses stream is put back together** (`hatchling-core::responses_stream`):
  - Items come from `response.output_item.done`, in output order.
  - Deltas are joined per part, and the joined text must equal the finished item's, or the stream is refused. So the scrub and the agent read the same words.
  - The terminal event (`response.completed`, `.incomplete` or `.failed`) supplies the rest. An incomplete reply keeps only finished items. A completed reply with an unfinished item is refused.
  - `error` events and failed responses become a mid-stream failure, with a status taken from the error code. That includes an error nested one level down, as a relay may send it.
  - Bounded at 128 items and 64 parts per item.
- **Every shape is tried.** `assemble_either` tries Responses first, then chat completions, then Messages. So usage counting and the run trail read a Responses reply too.
- **The agent's own Responses call keeps nothing on the vendor's side** (egress policy):
  - It must say `store: false`.
  - Its root may name only the 19 keys the provider sends. So `previous_response_id`, `conversation`, `prompt`, `background`, `prompt_cache_options`, `truncation` and any key added later are refused.
  - Each input item must be one the call carries whole: a message with a role, a tool call or its output, or a reasoning item with its `encrypted_content`. A reasoning item given only by id, a reference to a kept item, `role: null` and `compaction_trigger` are refused.
- **A chat-completions call may not ask to be stored.** A `store` other than `false` is refused.
- **The scrub reads a Responses reply** as a client shows it:
  - message text and refusals joined;
  - reasoning summaries and reasoning text joined;
  - each event of the stream read whole, so an echo in a part the assembled reply leaves out is still found, JSON escapes included. Such parts are an item as added, a text's own `.done`, a terminal event's output and a failed response.

## Found before the gate

A fresh-context review of the draft found the following. Each is fixed and tested:

- the policy moved from a deny-list to allowlists for root keys and input items;
- reasoning given only by id, `role: null`, `compaction_trigger` and `prompt_cache_options` are refused;
- chat `store` is refused;
- the scrub reads each event whole and joins refusal and reasoning text;
- the nested error falls back correctly;
- the WO's usage wording is corrected.

Two things it raised stayed open on purpose:
- **OpenRouter's Responses stream** wasn't yet checked against the strict item-id and delta checks. That is the second part's to record.
- **Regional OpenAI hosts** behave as before; noted only.

## The gate

Commit `186696db`, main at `90f969f0` merged in. The sandbox (`sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1`, `REQUIRE_CGROUP=1`) ran it from a `cargo clean`. The gated tree's 1,483 blobs match the commit's exactly.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 327 passed, 0 failed |
| `hatchling-loop` | 72 passed, 0 failed |
| `hatchling-egress` | 183 passed, 0 failed |
| `hatchling-model` | 100 passed, 0 failed |
| `hatchling-agent` | 319 passed, 0 failed |
| `hatchling-broker` | 2547 passed, 0 failed |

## Hand-breaks

Each guard was broken alone, against the committed tree. Every break failed a test, and the tree was then restored. Afterwards, core's `responses_stream` tests (12) and egress (183) all passed.

| Guard | Broken to | Caught |
|---|---|---|
| deltas must equal the finished text (`responses_stream.rs:321`) | `if false` | 1 failed |
| a completed reply can't hold an unfinished item (`:341`) | `if false` | 1 failed |
| status follows the terminal event (`:356`) | always `completed` | 2 failed |
| nested error fallback (`:391`) | `None` | 1 failed |
| a delta's `item_id` must match its item (`:271`) | skipped | 1 failed |
| a finished item's id must match the added one (`:315`) | skipped | 1 failed |
| Responses tried first (`messages_stream.rs:106`) | chat first | 1 failed |
| `store: false` required (`policy.rs:209`) | `if false` | 1 failed |
| root keys allowlisted (`:212`) | any key | 1 failed |
| an item without `type` is a message (`:241`) | a function call | 1 failed |
| a message needs a string role (`:246`) | any message | 1 failed |
| reasoning needs `encrypted_content` (`:251`) | any reasoning | 1 failed |
| chat `store` refused (`:190`) | never | 1 failed |
| the scrub reads each event (`scrub.rs:234`) | `false` | 1 failed |
| refusals joined (`:266`) | `None` | 1 failed |
| reasoning text joined (`:223`) | `false` | 1 failed |

## Mutation

#1009 merged before its mutation run. The run was made afterwards, with slice 3b's, on 2026-12-04. Each crate was run with `cargo mutants --in-place --in-diff <the slice's diff> -p <crate> --timeout 300 -- --lib`, on the candidate tree `fbc5f545`, in the sandbox. The two slices change different files, so each outcome is counted by its file.

| File | Mutants | Caught | Missed | Unviable |
|---|---|---|---|---|
| `hatchling-core/src/responses_stream.rs` | 52 | 46 | 0 | 6 |
| `hatchling-core/src/messages_stream.rs` | 2 | 2 | 0 | 0 |
| `hatchling-egress/src/policy.rs` | 18 | 18 | 0 | 0 |
| `hatchling-egress/src/scrub.rs` | 23 | 17 | 6 | 0 |
| `hatchling-broker/src/run_trail.rs` | 1 | 1 | 0 | 0 |
| `hatchling-broker/src/usage.rs` | 2 | 1 | 0 | 1 |

The `outcomes.json` SHA-256s are:
- core: `85f61d6246adb876b859bb170ced307018e323e300afe27e0712679ecaee50b1`
- egress: `1fa208353c56b94f00bd4248bca437a99cd3ec282a4393c06caba327bc999c24`
- broker: `5da2be602cf780cef042a6ce36c519dbd3120fc83b7101f71c5afd7f7b612c06`

**All six missed were one shape.** Each turned a `|` into `^` in `echoed_in_reply`. That function joins its echo readers with `|`: the chat, Messages and Responses assemblers, the readers of joined text, and the reader of each event whole. They overlap by design, so an echo is usually seen by more than one of them. An xor of two readers is false only when both see the echo and nothing else does, and `events_say` sees almost everything the assembled readers see. Most of these mutants can't be told apart from the code by any input.

So the code now says what it means: the readers are joined with short-circuit `||`. Every reader is a pure read of the reply, so the result is the same. Slice 3b's change carries this. Its mutants are `||` → `&&`, and each is killed by a reply that only one reader sees. [Slice 3b's run](wo066-slice3b-responses-provider.md#mutation) tested every changed line of `scrub.rs`: 10 caught, 0 missed.
