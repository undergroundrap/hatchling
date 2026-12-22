# WO-066: OpenAI and Anthropic keys, as easily as OpenRouter

**Status:** CLOSED
**Area:** `crates/hatchling-egress` (the request check, the policy, the reply scrub), `crates/hatchling-core` (Messages and Responses stream assemblers), `crates/hatchling-model` (a Messages provider, a Responses provider for OpenAI), `crates/hatchling-agent` (choosing the provider), `crates/hatchling-broker` (settings, presets, usage, the trace's readers), `scripts/install.sh`, `scripts/get.sh`, `installer/windows/`, `frontend/` (Settings), `docs/`
**Issue:** [#534](https://github.com/undergroundrap/hatchling/issues/534)
**Trust boundary:** yes <!-- a new credential header, a new reply shape the scrub must read, and paid keys an injected run could spend -->

## Problem

Hatchling speaks one hosted API shape: OpenAI-compatible chat completions. Its only preset is OpenRouter (`use-hosted openrouter`). Many people hold credits with OpenAI or Anthropic directly, and want to use their own key without a middleman. The evaluation harness (WO-045) needs those models too, so it can measure them.

Some of the pieces are already in place:
- **The key never reaches the agent.** It's sealed in the vault under its destination (`secret add --for host:443`), and the egress proxy adds it to each request on its way out.
- **The model request policy already names both vendors.** Both are in `MODEL_VENDORS`, and the Messages endpoints are in `MODEL_ENDPOINTS`.
- **Usage counts already read both vendors' token fields.** That includes Anthropic's cache fields.

The key's header isn't one of them. The proxy writes it as `Authorization: Bearer`, and Anthropic's API takes a key in that header as well as in `x-api-key` (its migration guide to API version `2026-10-21`).

Three things stop it working, and one of them is a security gap:

1. **The request check knows one credential header.** It refuses an `authorization` header the agent sets, but not an `x-api-key`, and nothing holds the headers that pick Anthropic's API version or turn on its beta features.
2. **Only OpenAI-shaped streams are read.** Three readers rebuild a streamed reply, and all three use the OpenAI chunk assembler (`chat_stream::assemble`): the scrub's echo check (`scrub::echoed_in_reply`), the usage count (`usage::read_reply`) and the model trace. An Anthropic stream is a different event format (`content_block_delta`, no `[DONE]`), so none of them can rebuild it.
   - **The scrub:** it would check only the error text. A key the provider echoed, split across two events, would reach the agent whole. That's the security gap, and it must be closed before any native Anthropic call is made.
   - **The usage count:** it would fall back to an estimate.
3. **Only one provider exists.** The agent has one provider, `ChatCompletionsProvider`. It assumes the OpenAI shape throughout:
   - the path, the request body and the tool calls;
   - OpenRouter's `reasoning` field;
   - the reply's `choices`.

   Nothing in the settings says which API an endpoint speaks.

## Threat model

| Attack | What stops it |
|---|---|
| A paid key reaches a host other than its own | The key is bound to its destination by name, as now. A preset grants egress to that host alone, and the allowlist names only configured hosts |
| The agent sets a header of its own: a key it came by some other way, a cookie, or one that picks the account's project (and so whose spend limit applies) | The request check lets through only the headers the agent's provider sends, and refuses every other. The proxy writes the key from the vault, as now |
| The agent picks an API version or a beta feature the policy hasn't read | `anthropic-beta` isn't on the list. An `anthropic-version` must be the one the policy was read against, and a call to a Messages endpoint must name it, so none takes the API's default |
| A request uses state the vendor keeps: a stored response, a conversation, a stored prompt, or a request kept for later | Messages calls keep none, and a chat-completions call that asks to be stored is refused. A Responses call is refused unless it says `store: false` and names only the keys its provider sends, and each item of its input must be one it carries whole, so each call carries the whole conversation itself (slice 3) |
| A request makes the provider act outside Hatchling's egress: web search, web fetch, code execution, an MCP server or a container | The policy refuses any server tool type (it does for the OpenAI shape today), and a body with `mcp_servers`, `container` or `context_management` |
| A request reads files in the owner's provider account by id, which the run never had | The policy refuses content given by a file id, as it refuses content by URL. The files endpoint isn't a model endpoint |
| The provider rewrites the conversation where nobody sees it (server-side compaction or context editing) | Refused, as `context_management`. Hatchling's context guard (WO-051) and WO-052's visible notes do that work |
| The provider echoes the key, split across a stream's events | The scrub rebuilds a Messages stream the way the agent will, and checks the whole. This is built first, before any Messages call |
| A run spends a paid key without bound | Each run's token budget, as now. A paid preset sets a spend limit of $100 a month when none is set, and the owner is told what one run could cost before it can. Cache reads count as billed (#661). Usage reads a Messages stream rather than estimating |
| A run switches itself to another provider, or adds one | Setting up, removing and switching providers are the owner's, through the broker API: no agent tool does any of them. A run is granted its own provider's host alone |
| A prompt-injected run spends the budget on purpose | It's bounded as above. The model trace (WO-060) shows what each call sent |
| Thinking or reasoning from another run is replayed into this one | Thinking blocks are passed back unchanged within a run, and never kept past it |
| The provider keeps what it was sent | Told plainly in the preset and the docs, as for OpenRouter. No stored prompts, batches or threads are used |

## Scope

**In scope, in slices:**

1. **The wire, safe first.** Nothing calls Anthropic until this is in.
   - **The request check** lets through only the headers the agent's provider sends: `content-type`, `accept`, `anthropic-version` and OpenRouter's two. An `anthropic-version` must be the reviewed one (`2026-10-21`), and a Messages call must name it.
   - **The policy** refuses, on the agent's own model calls, `container`, `context_management`, content by file id (a tool's definition may name one), and the Responses API, beside what it refuses now. A coding harness relayed in the owner's account (`check_body`) is unchanged.
   - **A Messages stream assembler in `hatchling-core`.** The scrub, usage and the trace each use it to read the reply, whichever shape it's in. Every check the OpenAI stream has gets a Messages twin, including the split echo, and the scrub reads a reply's text blocks joined too, as a client shows them.
     - A stream that goes on after `message_stop` is refused rather than read only up to there.
     - A usage count is the most any event gave, so a later event can't lower it.
2. **The Messages provider** (`hatchling-model`), behind the loop's `Model`:
   - the system prompt at the top level, tools with `input_schema`, and `tool_use` / `tool_result` blocks with ids;
   - parallel tool calls answered in one message;
   - **thinking:** adaptive thinking and an explicit effort (WO-063's setting). Each response's content is appended exactly as it came. This changes the loop's message type to carry a response's raw blocks, the change #886 needs too;
   - **stop reasons:** `refusal` told to the owner in plain words, and `max_tokens` handled as `length` is now;
   - no forced tool choice and no prefill. The tool check (WO-061) is redone for this shape;
   - prompt caching on the byte-stable prefix (tools, system prompt), with anything per run after it. Checked by `cache_read_input_tokens`;
   - streaming, read by the assembler from slice 1.

   **The agent chooses the provider by a new setting**, `HATCHLING_SCHEDULER_MODEL_API` (`chat-completions` or `messages`), and its `OTHER` twin. Unset means `chat-completions`, as now.
3. **OpenAI's own endpoint, over the Responses API, kept stateless** (see Notes, 2026-12-04). OpenAI's current models think while they call tools only through the Responses API, and the agent calls tools on every turn.
   - **A Responses provider** (`hatchling-model`), chosen as the Messages one is: `HATCHLING_SCHEDULER_MODEL_API=responses`.
     - The system prompt as `instructions` (on OpenAI's own API, the input's first message since 2026-12-06, so GPT-6.2 caches it), and tools as `function` tools.
     - `function_call` / `function_call_output` items with their call ids, and parallel calls answered together.
     - **Reasoning:** the effort in `reasoning`, as WO-063's setting chose it. Each response's output items, its reasoning items with their `encrypted_content` among them, are sent back exactly as they came, as the Messages provider does with thinking blocks. A turn with reasoning that isn't sealed goes back as the loop recorded it, without its reasoning: OpenRouter's Responses API sends reasoning as text, unsealed (recorded 2026-12-04).
     - **Stop reasons:** a refusal told to the owner in plain words, and an incomplete response cut off by its output bound handled as `length` is now.
     - Streaming, read by a Responses stream assembler.
   - **Every call keeps no state on OpenAI's side.** It says `store: false` and carries the whole conversation itself. Nothing names an earlier response, a conversation, a stored prompt or a background job.
   - **The policy lets the Responses API through on the agent's own call, and only so.** Slice 1 refused it outright, because its state lives on the vendor's side. Now a Responses call is refused unless it keeps nothing there. That's beside what every model call is refused now: server tools, MCP servers, containers, content by file id or URL, and context management.
     - It must say `store: false`.
     - Its root may name only the keys its provider sends; any other is refused. So `previous_response_id`, `conversation`, `prompt`, `background`, `prompt_cache_options` (which can name a stored response) and `truncation` are refused, and so is any key the API adds later.
     - Each item of its input must be one it carries whole: a message with a role, a tool's call or output, or a reasoning item with its `encrypted_content`. A reference to a kept item is refused, and so is a reasoning item given only by its id, which the API would look up, and a `compaction_trigger`.
     - A chat-completions call that asks to be stored (`store` other than `false`) is refused too.
   - **The scrub, usage and the trace read a Responses stream**, as slice 1 made them read a Messages one, with the same cases: whole, split across two events, in reasoning summary text, in a call's arguments, and JSON-escaped. The scrub also reads each event of a stream whole, so an echo in a part the assembled reply leaves out is found. Usage counts `input_tokens`, which counts the cached ones in, as chat completions' `prompt_tokens` does.
   - **Field and event names are checked against OpenAI's API reference when it's built**, as Messages' were against Anthropic's.
   - **Chat completions to OpenAI aren't changed.** A custom endpoint there still works as it does now. Its `reasoning_effort` would say `none` whenever tools are sent, so it isn't mapped.
4. **The presets and the installer.**
   - **`use-hosted openai` and `use-hosted anthropic`:** each has a hidden key prompt, the egress grant for that host alone, the API kind, a default model and its window.
   - **A spend limit of $100 a month by default** (the maintainer, 2026-12-03). Today's limits count tokens only, so this adds a limit in dollars beside them.
     - Each call's cost is worked out from its own usage (input, output, cache reads and cache writes) at the model's list price, from a dated table the presets ship with.
     - **The usage ledger keeps cached tokens apart.** It adds them into input now, but each is priced differently. Each provider reports them:
       - Anthropic: `cache_read_input_tokens`, and `cache_creation_input_tokens`, whose five-minute and one-hour writes are priced apart;
       - OpenAI: `prompt_tokens_details.cached_tokens`, counted inside `prompt_tokens`;
       - OpenRouter: the same, and the reply states its own cost, so an OpenRouter call can count toward the spend limit at what it was charged.

       The field names are checked against each provider's documentation when it's built. A call whose usage doesn't say how much was cached is counted at the full input price.
     - A preset sets it when no spend limit is set. The owner can set any amount from $0 up, in Settings or the CLI, where $0 means no paid calls. A day limit stays the owner's choice.
     - A model the table has no price for is counted at the dearest price the table lists for that provider, and the owner is told so. A spend limit never lapses because a price is missing.
     - The owner is told what one chat run could cost at the preset model's price, with the price's date.
   - **The docs where the owner chooses** (the install guide and Settings' model docs) say what each choice means: who sees the prompts and holds the key, what it costs, and that OpenRouter's own BYOK is a choice too (see Notes).
   - **The installer:** `install.sh`, `get.sh` and Windows Setup offer all four as one plain choice: a local model, OpenRouter, OpenAI and Anthropic. Each asks only what it needs: a hosted one its key, hidden. More than one can be set up at install, each key sealed for its own host, and the installer says that any of them can be switched to later.
   - **The broker's readers that assume the OpenAI body learn the Messages body too:** the probe memory (`probe_memory::is_probe`), `prompt_parts::measure`, and the trace's thinking-off reader.
5. **Switching freely** (the maintainer, 2026-12-04). The broker keeps every provider the owner set up, not one model and one other, and the owner switches between them in one step, in Settings or the CLI.
   - **What a configured provider is:** its preset or a custom endpoint, the API it speaks, its model, its window and its thinking setting. Its key stays in the vault, sealed for its own host.
   - **A switch takes effect at the next run.** A run keeps the provider it started on: thinking blocks and the cache don't cross providers.
   - **Each run is granted egress to its own provider's host alone**, not to every host configured.
   - Today's `HATCHLING_SCHEDULER_MODEL_*` and its `OTHER` twin are read as the first two entries, so an install upgrades without a change.
   - **Adding or removing one** is the owner's, through the broker API, never an agent's tool. Removing one leaves its key in the vault until the owner removes it, as now.
6. **Measured on arrival.** The evaluation harness (WO-045) runs each provider's configuration (conformance, the behaviour battery, the task suite) and records the result per configuration. This needs paid calls, so it's run within the owner's budget for tests, and only with their yes.

**Not in scope:**
- **The Responses API's stored state:** stored responses, conversations, stored prompts and background jobs. Each call keeps none (slice 3).
- **Anthropic's task budgets** (beta). A candidate of its own.
- **A "recommended models" page.** It's built on step 6's records later.
- **Managed Agents and message threads.** Hatchling is the harness, and threads aren't zero-data-retention eligible.

## Acceptance criteria

- [x] A key goes out as `Authorization: Bearer` to its own destination and no other, for Anthropic's API as for OpenAI's and OpenRouter's. This is tested end to end against a stand-in Messages server (slice 2). *`a_messages_runs_key_goes_to_its_own_server_and_no_other` (`hatchling-agent`, a run end to end) and `a_messages_calls_key_goes_to_its_own_destination_and_no_other` (`hatchling-broker`, through the egress authority): two servers the run may reach, and only its own gets the key. `a_request_goes_through_the_authority_with_its_credential_put_in` for the OpenAI shape ([evidence](../evidence/wo066-close.md)).*
- [x] A header the agent's provider doesn't send, an `anthropic-version` other than the reviewed one, or a Messages call naming none is refused before anything is sent. *`a_credential_or_a_feature_header_the_agent_sets_is_refused` and `a_messages_call_must_name_the_reviewed_version`; the check runs before the policy, the key's swap and the send ([evidence](../evidence/wo066-slice1-wire.md)).*
- [x] A Messages request with a server tool, `mcp_servers`, `container`, `context_management` or content by file id is refused. So is an agent call to the Responses API that keeps state on OpenAI's side: one without `store: false`, or one naming `previous_response_id`, `conversation`, `prompt` or `background`. Each has a test, beside the existing OpenAI-shape refusals. *`the_agents_own_call_may_not_use_the_vendors_container_edits_or_files`, `a_tool_the_vendor_runs_is_refused`, `remote_tool_servers_and_the_vendors_own_search_are_refused`, and `the_agents_own_responses_call_keeps_nothing_on_the_vendors_side` (evidence for [Messages](../evidence/wo066-slice1-wire.md) and [Responses](../evidence/wo066-slice3a-responses-egress.md)).*
- [x] A key echoed in a Messages stream is caught: whole, split across two events, in a thinking block, in a tool call's input, and JSON-escaped. These are the same cases as the OpenAI stream's. A Responses stream's are caught the same way. *`an_echo_in_a_messages_stream_is_found_however_its_split`, `a_messages_replys_blocks_are_read_joined_as_a_client_shows_them`, `an_echo_in_a_responses_stream_is_found_however_its_split`, and `an_echo_in_any_event_of_a_stream_is_found` (evidence for [Messages](../evidence/wo066-slice1-wire.md) and [Responses](../evidence/wo066-slice3a-responses-egress.md)).*
- [x] Usage counts a Messages stream's tokens from its own `usage`, cache reads included, not an estimate. *`a_streamed_messages_replys_counts_are_read` and `a_streamed_messages_reply_is_priced_from_its_whole_usage` (evidence for [the counts](../evidence/wo066-slice1-wire.md) and [the cost](../evidence/wo066-slice4a-cost-ledger.md)).*
- [x] A chat run on the Messages provider calls tools in parallel, passes thinking back unchanged, and answers. This is tested end to end against a stand-in Messages server, through the real egress proxy. *`a_chat_runs_end_to_end_over_the_messages_api`, and the same of a worker's run, `a_task_runs_end_to_end_over_the_messages_api` ([evidence](../evidence/wo066-close.md)).*
- [x] A chat run on the Responses provider calls tools in parallel with reasoning on, sends each reasoning item back unchanged, and answers. This is tested end to end against a stand-in Responses server, through the real egress proxy. *`a_chat_runs_end_to_end_over_the_responses_api`, and the same of a worker's run, `a_task_runs_end_to_end_over_the_responses_api` ([evidence](../evidence/wo066-close.md)).*
- [x] A `refusal` stop reason reaches the owner as a plain sentence. A run at `max_tokens` is handled as one cut off by length is now. *`a_refusal_is_said_as_one`, `a_model_that_declines_over_messages_is_said_as_declining` and `a_model_that_declined_is_told_as_that`; `a_reply_at_its_bound_or_paused_isnt_an_answer` (evidence for [the provider](../evidence/wo066-slice2a-messages-provider.md) and [end to end](../evidence/wo066-slice2b-model-api.md)).*
- [x] Cached tokens show on a second call in the same run, by `cache_read_input_tokens`: on the stand-in, and once on the real API (step 6). *On the stand-in: `a_runs_second_messages_call_shows_what_it_read_from_the_cache`. On Anthropic's API: a run of `claude-opus-5-5` that made two calls read 31,188 of its 31,464 tokens from the cache, twice what one call reads ([the numbers](../evidence/wo066-close.md#on-the-real-api)).*
- [x] `use-hosted openai` and `use-hosted anthropic` set the endpoint, the API kind, the model, the window and the one host's grant, and ask for the key hidden. With no spend limit set, both set one of $100 a month, and say what one run could cost. *`openai_and_anthropic_are_their_own_apis_and_starting_models`, `a_presets_api_is_the_one_written`, `a_paid_switch_sets_the_spend_limit_and_says_what_a_run_could_cost`, `the_default_spend_limit_is_set_only_where_none_is` and `what_one_run_could_cost_is_said_at_the_models_price`; for the hidden prompt, `keys_are_read_one_at_a_time_while_held_and_as_it_was_after` and `each_key_typed_shows_a_mark_and_enter_ends_it`. CI's install job checks both presets' settings, host and limit on a real install (evidence for [the presets](../evidence/wo066-slice4b-presets.md) and [the install drill](../evidence/wo066-slice4c-installer.md)).*
- [x] A spend limit can be set to any amount from $0 up. Once a month's spend reaches it, every paid call is refused until the month turns, as a token limit is now. A model with no listed price is counted at its provider's dearest listed one. *`an_amount_in_dollars_is_read_as_the_app_reads_it`; `a_spend_limit_holds_a_call_to_a_provider_that_charges` and `a_spend_limit_holds_paid_calls_only_and_nothing_allows_none`; `a_months_spend_limit_holds_until_the_1st`; `an_unlisted_model_costs_its_providers_dearest` (evidence for [the limit](../evidence/wo066-slice4a2-spend-limit.md), [the price](../evidence/wo066-slice4a-cost-ledger.md) and [the month's turn](../evidence/wo066-close.md)).*
- [x] `install.sh`, `get.sh` and Windows Setup offer a local model, OpenRouter, OpenAI and Anthropic as one choice, each hosted one with its hidden key prompt, and more than one can be set up at install. The installer's tests and the drill cover each. *`scripts/test_get.py`, `installer/windows/tests/`, and CI's install job, which installs each of the four, and two more beside the first. Drills through Windows Setup's script: [a local model](../evidence/real-install-drill.md), [OpenAI](../evidence/wo066-slice4c-installer.md), and [OpenAI with Anthropic, then OpenRouter, beside it](../evidence/wo066-slice5e-windows-several.md), each key typed at its prompt and shown as stars.*
- [x] The owner can set up any number of providers and switch between them in one step, in Settings and the CLI. A switch takes effect at the next run, each run is granted only its own provider's host, and an install's two current model settings upgrade unchanged. *Set up from a command or at install: `a_provider_is_set_up_beside_the_one_in_use` ([evidence](../evidence/wo066-slice5d-several-at-install.md)). Switched in Settings and the CLI: `the_owner_switches_to_any_server_the_operator_set_up`, `use_switches_by_name_on_the_owners_yes`, and the frontend's `settings-thinking.test.mjs` ([evidence](../evidence/wo066-slice5c-switch-by-name.md)). `a_switch_mid_launch_is_the_next_runs` and `a_run_reaches_its_own_models_server_and_not_the_others` ([evidence](../evidence/wo066-slice5a-run-model-host.md)). The two current settings: `the_other_model_is_its_server_and_name_or_none`, `the_owner_switches_between_the_operators_two_servers` and `a_switch_kept_by_endpoint_alone_still_holds` ([evidence](../evidence/wo066-slice5b-model-servers.md)).*
- [x] Each provider's configuration has a recorded harness result (step 6). *[The results](../evidence/models/README.md), with each run's file beside them: Anthropic's Opus, Sonnet and Haiku, OpenAI's Sol, Terra and Luna, and models through OpenRouter. This asks for a recorded result, not a whole run. OpenAI's Sol ran the 15 jobs five times each, as Anthropic's three and Luna did. The preset's own model, `gpt-6.2-astra`, is recorded as incomplete: all 15 jobs, 72 of 72 runs right, then its $30 spend limit, three runs short.*

## Gates

See [TEMPLATE.md](TEMPLATE.md#gates). It changes the egress request check, the credential's header and the reply scrub, so each slice's hand-breaks include each new refusal and each of the scrub's stream cases. The installer slice runs the install drill in a throwaway distro.

## Evidence

Each slice's record, as it lands. The acceptance criteria are ticked against them at close.

- Slice 1, the wire: [wo066-slice1-wire.md](../evidence/wo066-slice1-wire.md).
- Slice 2, first part, the Messages provider: [wo066-slice2a-messages-provider.md](../evidence/wo066-slice2a-messages-provider.md).
- Slice 2, second part, the setting that chooses it, end to end: [wo066-slice2b-model-api.md](../evidence/wo066-slice2b-model-api.md).
- Slice 3, first part, a Responses stream and the egress policy that keeps every call stateless: [wo066-slice3a-responses-egress.md](../evidence/wo066-slice3a-responses-egress.md).
- Slice 3, second part, the Responses provider and the setting that chooses it, end to end: [wo066-slice3b-responses-provider.md](../evidence/wo066-slice3b-responses-provider.md).
- Slice 4, first part, what each call costs, kept in the usage ledger and shown in Settings: [wo066-slice4a-cost-ledger.md](../evidence/wo066-slice4a-cost-ledger.md).
- Slice 4, second part, a spend limit in dollars, a day's and a month's, set in Settings and checked before each paid call and each harness run: [wo066-slice4a2-spend-limit.md](../evidence/wo066-slice4a2-spend-limit.md).
- Slice 4, third part, paid calls counted closer to the bill: embeddings counted, OpenAI's regional hosts priced and held to the model endpoints, a dearer tier refused or priced at the dearest: [wo066-slice4a3-metered-requests.md](../evidence/wo066-slice4a3-metered-requests.md).
- Slice 4, fourth part, paid calls cut off after they were sent counted from what was sent and what came, OpenRouter's at their model, and held to the run's budget: [wo066-slice4a4-cut-off-calls.md](../evidence/wo066-slice4a4-cut-off-calls.md).
- Slice 4, fourth part B, a Claude Code or Codex CLI run's calls counted as each ends and held to the owner's limits before each goes: [wo066-slice4a4-relay-counted.md](../evidence/wo066-slice4a4-relay-counted.md).
- Slice 4, fourth part B, a Claude Code or Codex CLI run's paid calls held to the standard tier, as the agent's are: [wo066-slice4a4-relay-tier.md](../evidence/wo066-slice4a4-relay-tier.md).
- Slice 4, fourth part B, a paid call refused unless it carries its whole input, so a call cut short is counted at what it sent: [wo066-slice4a4-relay-stored.md](../evidence/wo066-slice4a4-relay-stored.md).
- Slice 4, fourth part B, a call cut short on a server that doesn't charge counted in tokens, and a paid one's most capped: [wo066-slice4a4-local-cut.md](../evidence/wo066-slice4a4-local-cut.md).
- Slice 4, fourth part B, a paid call cut short that says no most counted at its model's most, and fallback models, presets and several answers refused: [wo066-slice4a4-unbounded-cut.md](../evidence/wo066-slice4a4-unbounded-cut.md).
- Slice 4, fourth part B, calls in flight held against the usage limits: [wo066-slice4a4-in-flight-holds.md](../evidence/wo066-slice4a4-in-flight-holds.md).
- Slice 4, fourth part B, a dearer-tier reply counted at its tier: [wo066-slice4a4-tier-multiples.md](../evidence/wo066-slice4a4-tier-multiples.md).
- Slice 4, fourth part B, a call whose count can't be written holds the limits: [wo066-slice4a4-unwritten-counts.md](../evidence/wo066-slice4a4-unwritten-counts.md).
- Slice 4, fourth part B, Hatchling's calls to OpenAI and Anthropic name the standard tier: [wo066-slice4a4-standard-tier.md](../evidence/wo066-slice4a4-standard-tier.md).
- Slice 4, second part, `use-hosted openai` and `use-hosted anthropic`, the spend limit a switch to a paid model sets, and what one run could cost: [wo066-slice4b-presets.md](../evidence/wo066-slice4b-presets.md).
- Slice 4, third part, OpenAI's and Anthropic's own APIs offered at install, by `install.sh`, `get-hatchling.sh` and Windows Setup: [wo066-slice4c-installer.md](../evidence/wo066-slice4c-installer.md).
- Slice 5, first part, each run reaches only its own model's server, and reads its model once: [wo066-slice5a-run-model-host.md](../evidence/wo066-slice5a-run-model-host.md).
- Slice 5, second part, any number of model servers, set up as files: [wo066-slice5b-model-servers.md](../evidence/wo066-slice5b-model-servers.md).
- Slice 5, third part, switching to any server by its name, in Settings and from a terminal: [wo066-slice5c-switch-by-name.md](../evidence/wo066-slice5c-switch-by-name.md).
- Slice 5, fourth part, more providers set up beside the model in use, from a command and at install: [wo066-slice5d-several-at-install.md](../evidence/wo066-slice5d-several-at-install.md).
- Slice 5, fifth part, more providers set up in Windows Setup, and the app's commands for it: [wo066-slice5e-windows-several.md](../evidence/wo066-slice5e-windows-several.md).
- Slice 6, first part, the evaluation harness reads a run on each API, and caps what a paid one costs: [wo066-slice6a-bench-apis.md](../evidence/wo066-slice6a-bench-apis.md).
- Slice 6, second part, OpenAI's and Anthropic's models run in the harness: [the results](../evidence/models/README.md).
- A model on this machine asked only for answers: [wo066-local-model-calls.md](../evidence/wo066-local-model-calls.md).
- The system prompt read from the cache on OpenAI's and Anthropic's own APIs: [wo066-prompt-cache.md](../evidence/wo066-prompt-cache.md).
- The usage limits from a shell, `hatchling-broker limits`, for a headless install: [wo066-limits-cli.md](../evidence/wo066-limits-cli.md).
- An OpenRouter reply that ended early counted at what OpenRouter says it cost: [wo066-cost-asked-later.md](../evidence/wo066-cost-asked-later.md).
- An OpenRouter call that failed partway counted at what OpenRouter says it cost: [wo066-failed-calls-cost.md](../evidence/wo066-failed-calls-cost.md).
- The close: the tests that were missing, and a Messages conversation that opens with the agent's turn: [wo066-close.md](../evidence/wo066-close.md).

## Notes

- **Built at the close:** the last of slice 4's readers, `prompt_parts::measure`, learned the Messages body, and the Responses body with it, so the context panel's split is right on both vendors' own APIs ([evidence](../evidence/wo066-close.md#what-fills-a-prompt-on-the-vendors-own-apis)).
- **The maintainer's direction:** 2026-11-19 (presets, a native Anthropic adapter, spend limits, measured on arrival, the installer). What the native provider needs is recorded on #534 (2026-11-25), checked against Anthropic's documentation then.
- **The key's header (2026-12-03):** Anthropic's migration guide to API version `2026-10-21` says the API takes a key in `Authorization: Bearer` or `x-api-key`, and its SDKs now send Bearer. So the proxy's swap is unchanged, and no per-destination header setting is needed. The same version refuses `temperature`, `top_p` and `top_k` (slice 2 sends none).
- **The default spend limit (2026-12-03):** the maintainer set it at $100 a month for both paid presets, with the owner free to set it anywhere from $0 up. Limits counted only tokens until now, and a token can't stand for dollars when input, output and cache reads are priced apart. So slice 4 adds a limit in dollars.
- **Switching freely (2026-12-04):** the maintainer asked that the installer make it plain any of the four can be chosen, and that the owner can switch freely between them. So the list of configured providers (#534's second comment), left for a work order of its own until then, is slice 5 here.
- **Why native keys, when OpenRouter takes your own (2026-12-04):** OpenRouter's BYOK uses an owner's Anthropic or OpenAI key for its requests to that vendor. Its docs (read 2026-12-04) say the requests still go through OpenRouter, which holds the key encrypted. The rest of what its docs say:
  - It charges 5% of what the call would cost on OpenRouter, from its own credits, past a monthly allowance ($25,000 of list-price inference on pay-as-you-go).
  - By default, when every key the owner gave it is rate-limited or fails, it falls back to its shared endpoints.
  - It keeps reasoning signatures unchanged and takes Anthropic's cache marks. So the case for native isn't features: it's one party fewer that sees every prompt and holds the key, the vendor's own data terms, no fallback the owner didn't choose, no fee, and no outage but the vendor's. A native preset grants a run egress to the vendor's host alone. Slice 4's docs say this plainly where the owner chooses, so BYOK through OpenRouter stays a fair choice for someone who wants one key for many vendors.
- **OpenAI thinks with tools only through the Responses API (2026-12-04).** This was found while building slice 3, which planned OpenAI's own endpoint over chat completions. OpenAI's API guides, read 2026-12-04, say:
  - The guide to migrating to Responses: "Starting with GPT-5.4, Chat Completions does not support tool calling with `reasoning_effort` values other than `none`."
  - The deployment checklist: GPT-6.2 Astra, GPT-6.2 Sol and GPT-6.1 Terra need Responses for tool calling, and GPT-6 Luna takes function calling in chat completions only at `none`. Those four take the efforts `low` to `max`. GPT-6.1 Terra and GPT-6 Luna take `none` too; GPT-6.2 Astra and GPT-6.2 Sol don't.

  So over chat completions, OpenAI's current models would run the agent with no thinking or not at all. That's no fair test of them, and no fair use of the owner's key. Slice 3 moves to the Responses API.
  - The plan had kept the agent off Responses for its server-side state, and that reason still holds. A stateless call answers it: `store: false`, the whole conversation in every call, and reasoning passed back sealed by OpenAI in `encrypted_content`, which Hatchling stores nowhere past the run.
  - The policy refuses every field that names stored state, by allowing only the fields the provider sends.
- **Why a native adapter, not a compatibility layer:** the maintainer chose it (#534). A layer that translates to the OpenAI shape would likely lose what the 2026-11-25 comment needs: thinking blocks passed back unchanged, prompt caching control, and the `refusal` stop reason. What the layer keeps isn't measured here.
- **Why the scrub comes first:** today an Anthropic stream can't be produced, because nothing sends a Messages request with the key. Once one can, the scrub's echo check must read it, or a split echo reaches the agent.
- **Found while designing it (2026-12-03):** the scrub, usage and the trace each rebuild a stream with the OpenAI assembler, and the request check doesn't refuse an agent-set `x-api-key`. Both are harmless today, and both are closed by slice 1. The scrub reads every stream both ways, since which shape the agent reads is its provider's setting, not the reply's say.
- **OpenAI's tiers (2026-12-05):** OpenAI's pricing page, read that day, lists Fast (named Priority before) at 2x the standard price, and Ultrafast at 3x through 2027-02-28 and 6x from 2027-03-01. Flex is cheaper. Background calls can take a `completion_window` of 2 or 8 hours, 30% or 40% cheaper; they need `background: true`, which the policy refuses. Anthropic's Priority Tier is billed against a commitment bought ahead and lists no price per token. Hatchling refuses a call that asks for a dearer tier, and counts a reply that says it ran at one at that tier's multiple, or at the dearest where its price isn't known. Ultrafast is counted at 6x from now, so a count kept before March isn't below the bill once the price rises.
