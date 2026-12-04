# WO-066 slice 1: the wire, safe first

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s first slice makes the egress proxy, the scrub, usage and the trace ready for a Messages reply before anything calls Anthropic. Nothing in this slice sends a Messages request: the agent's provider is still chat completions.

## What changed

- **The request check** (`hatchling-egress`, `proxy::validate_request`) lets through only the headers the agent's provider sends:
  - the allowed ones are `content-type`, `accept`, `accept-encoding`, `te`, `anthropic-version`, `http-referer` and `x-openrouter-title`;
  - any other is refused before anything is sent: a credential (`x-api-key`, `api-key`, `x-goog-api-key`, a cookie), a feature switch (`anthropic-beta`, `openai-beta`), or an account (`openai-project`, `openai-organization`, `x-goog-user-project`);
  - an `anthropic-version` other than the reviewed `2026-10-21` is refused, and so is a call to `/messages` or `/messages/count_tokens` that names no version.
- **The policy** refuses, on the agent's own model calls only, a root `container` or `context_management`, content by file id, and any call to the Responses API.
  - A tool's definition may still name a file id, and so may a tool call's input.
  - The same field names deeper in a request pass.
  - A coding harness relayed in the owner's account (`check_body`) is unchanged.
- **A Messages stream assembler** (`hatchling-core`, `messages_stream::assemble`) puts a streamed reply back together.
  - Blocks are kept by index. Text, thinking, signatures and citations are joined, and a tool call's input is parsed from its joined JSON.
  - A stream that ends neither with `message_stop` nor with a stop reason was cut off, and is refused.
  - So is anything sent after `message_stop`, a block started twice, and more than 128 blocks.
  - A usage count is the most any event gave, so a later event can't lower it.
  - An `error` event is a failure mid-stream, with the status its type stands for.
  - Only the end events say how the reply stopped (found by mutation, below).
- **The scrub, usage and the trace** read a stream both ways, as chat completions and as Messages.
  - The scrub also reads a Messages reply's text blocks joined, and its thinking blocks joined, as a client shows them. So a key split across two text blocks is caught.
  - Usage counts a Messages stream's tokens from its own `usage`, cache reads included.

## A gap this closes

Before this slice the scrub rebuilt every stream as chat completions. A key the provider echoed in a Messages stream, split across two `text_delta` events, would have passed: no one event held it whole, and the chat-completions reading found no reply. No Messages provider existed yet, so nothing could reach it, but slice 2 would have. The scrub now reads both shapes, and the tests split the key at every point in text, thinking, a signature and a tool call's input.

## The gate

Tree `5459ae71`, on WSL2 Ubuntu (`sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`):

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 313 passed, 0 failed |
| `hatchling-egress` | 179 passed, 0 failed |
| `hatchling-model` | 75 passed, 0 failed |
| `hatchling-agent` | 314 passed, 0 failed |
| `hatchling-broker` | 2537 passed, 0 failed |
| hand-breaks | 33 of 33 red, tree restored |

**The hand-breaks.** Each undoes one part of the slice; the named test must go red, then the file is restored. Among them:

- each new header refusal and the version check;
- each policy refusal, and the harness path not held to them;
- the scrub reading only one shape, and the joined readings removed or xor'd;
- each assembler rule: joining, the end, the bound, carriage returns, a count lowered;
- usage and the trace reading chat completions only.

## Mutation

`cargo mutants --in-diff` over the slice's own lines against `5a97bb24`, each crate's library tests, run in place after an unmutated baseline:

| Crate | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| hatchling-core | 55 | 53 | 0 | 0 | 2 |
| hatchling-egress | 32 | 32 | 0 | 0 | 0 |
| hatchling-broker | 3 | 2 | 0 | 0 | 1 |

Core and egress ran on the gated tree. Broker ran on the tree before the fixes below, which changed none of its lines. The outcomes' SHA-256: core `b8ff8e2f…150a`, egress `72319d5c…d98`, broker `3b63e49a…99f1`.

The first run missed four. Each was fixed:

- **A `message_start` that claimed an end was believed.** The assembler kept the start's `stop_reason`. A stream cut off after a start that said `end_turn` was then taken for a whole reply: half an answer passed as the answer. The real API sends null there, but the check shouldn't rest on it. Now only the end events say how the reply stopped, and a test cuts such a stream off. (Two mutants: the start's `stop_reason` and `stop_sequence` arms.)
- **The start's `content` arm did nothing.** The finished reply's content always replaces it, so the arm went.
- **The scrub's two joined readings were never both true in a test.** A test now splits the key across two text blocks and across two thinking blocks at once.

The first and the third each have a hand-break among the 33. The second removed code that did nothing, so there is nothing to break.

The unviable mutants replace an error or a `read_reply` result with a default the type has none of.
