# WO-066, slice 4, fourth part B: a paid call carries its whole input

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md) ([#534](https://github.com/undergroundrap/hatchling/issues/534)). A paid call read to its end is counted from its reply's usage. A call cut short, or too large to read its usage from, is counted from what it sent: its input estimated from the request's size, plus the most it said it may write ([wo066-slice4a4-relay-counted.md](wo066-slice4a4-relay-counted.md)). Some requests have the provider read in input the request doesn't carry:
- a stored response or conversation (`previous_response_id`, `conversation`);
- an input item given by reference;
- a file the provider keeps, by its `file_id`.

Their size says nothing of that input. The agent's own calls were already refused them by the model request policy. A Claude Code or Codex CLI run's calls weren't, since a harness isn't held to that part of the policy. So such a call cut short through the relay was counted at only what it sent.

This builds on [wo066-slice4a4-relay-tier.md](wo066-slice4a4-relay-tier.md), which has the relay apply [`metered::check`](../../crates/hatchling-broker/src/metered.rs).

## What changed

`metered::check` refuses a paid counted call that doesn't carry its whole input. It is applied by the egress to the agent's calls and by the relay to a harness's.

- **A stored response or conversation:** a `previous_response_id` or `conversation` that isn't `null`.
- **A Responses `input` item it doesn't carry whole**, checked against an allowlist, as the policy checks the agent's. These are carried:
  - a message with a string `role`;
  - a function, custom tool or local shell call, or a call's output;
  - a reasoning or compaction item with its sealed `encrypted_content`.

  Any other item is refused: an `item_reference`, an item read as a reference by its `id`, an output item given back by its `id` alone, and any type added later.
- **Content the provider keeps, by its id:** a `file_id` that's a string, anywhere but the root's `tools` and an Anthropic `tool_use` block's object `input`. Also a chat reply's `audio` given back by its `id`.

The relay answers such a call with a 400 saying why, before the owner's meter is asked.

Codex over HTTP sends its whole conversation each turn with `store: false`. Third-party reports say it uses `previous_response_id` only over its WebSocket transport, and the relay carries no WebSocket. Claude Code's Messages calls carry their whole input.

The relay's test is renamed `a_paid_call_asking_for_more_than_its_count_sees_is_refused_before_it_goes`, with three new cases.

**Docs:** [hosted-models.md](../hosted-models.md#what-a-paid-call-may-ask-for). The changelog entry is `changelog.d/fixed-534-relay-stored.md`.

## Found before the gate

A fresh-context review read the first version before the gate. It found no false refusal of current Claude Code or Codex traffic. The relay refuses a WebSocket upgrade: a `GET` to `/v1/responses` gets a 404, and the `upgrade` header is dropped. It raised these:

| Finding | Fix |
|---|---|
| Input items were checked against a denylist, so an output item given back by its `id` alone (an image generation's, say) went through, its stored content unseen. | An allowlist of what a call carries whole, like the policy's. |
| An item with a `null` role, or typed `message` with no role, passed as a message. | A message needs a string `role`. |
| A chat reply's `audio` given back by its `id` reads stored audio in. | Refused. |
| A `file_id` at the root itself wasn't read. | Read. |
| The `tool_use` skip passed over any `input`; the policy passes over only an object. | Matched, and tested with an `input` that isn't an object. |
| No test pinned a `file_id` in a tool's result, a chat file, a container upload, audio, or an item outside the allowlist. | Each is a case. |
| The docs listed only some of what's refused, and said nothing of a `file_id` in a tool's definition. The changelog said as fact that neither CLI sends these. | Corrected; the changelog says what's known, and that an older Codex CLI continuing by `previous_response_id` is now refused. |

Not changed: a string `file_id` in a JSON schema outside the root's `tools` (a Responses `text.format.schema`, say) is refused. The risk is low, and a refusal says why.

## The gate

The gate ran on tree `32ae6443`, commit `7ffeda3b`, on top of `fad88013` (the relay tier change, [#1025](https://github.com/undergroundrap/hatchling/pull/1025)). It started from a `cargo clean`, ran under `sbx-job --cgroup` with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`, and was staged with `git archive`. The sandbox's tree id is the commit's. The only changes after the gate are this record and its link from the work order.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` (all features) | 331 passed, 0 failed |
| `hatchling-egress` | 184 passed, 0 failed |
| `hatchling-broker` | 2,637 passed, 0 failed |
| `hatchling-dev` | 236 passed, 0 failed |
| `hatchling-dev protocol-schema` (drift) | ok |

No frontend file changed.

## Hand-breaks

Each guard was broken alone on the gated tree, and every break failed a test. The tree was then restored. Unbroken, the 113 `harness_relay::`, `usage::` and `metered::` tests passed.

| Guard | Broken to | Caught by |
|---|---|---|
| a stored response or conversation | let through | `input_the_provider_keeps_is_refused` |
| an input item not carried | let through | the same |
| a root `file_id` | let through | the same |
| the root's `tools` passed over | read | `input_carried_whole_goes` |
| content kept by id | let through | `input_the_provider_keeps_is_refused` |
| an item with no `type` is a message | a reference | `input_carried_whole_goes` |
| a `type` that isn't a name | a message | `input_the_provider_keeps_is_refused` |
| a message needs a string `role` | any message | the same |
| reasoning or compaction needs `encrypted_content` | any | the same |
| any other item type | carried | the same |
| a `file_id` | not read | the same |
| a chat reply's `audio` by `id` | not read | the same |
| a tool call's `input` passed over | read | `input_carried_whole_goes` |
| only an object `input` passed over | any | `input_the_provider_keeps_is_refused` |

## Mutation

`cargo mutants --in-diff` ran on the broker's part of the diff (this commit alone), with `--jobs 2` and `--timeout 300`, in a checkout of its own beside the gate. It ran against the `harness_relay::`, `usage::` and `metered::` library tests.

| Tree | Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|---|
| `32ae6443` (gated) | 21 | 21 | 0 | 0 | 0 |

`outcomes.json` SHA-256: `6fcfa0e0ac3aa3652521152b26fe4290c9743ee102860961feb7570ebce0fdd7`. The mutation checkout and its build output were removed after the run.
