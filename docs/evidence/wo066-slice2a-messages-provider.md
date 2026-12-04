# WO-066 slice 2, first part: the Messages provider

[WO-066](../workorders/workorder-066-openai-and-anthropic-keys.md)'s second slice adds a provider for Anthropic's Messages API. This first part is the provider itself, `MessagesProvider` in `hatchling-model`, tested against canned replies. Nothing uses it yet. The setting that chooses it, and the end-to-end test through the real egress proxy, are the second part.

## What changed

- **`MessagesProvider`** (`crates/hatchling-model/src/messages.rs`) implements the loop's `Model` for the Messages API.
- **The model's own turns go back as they came.** Each reply's content is kept and sent back in place of the loop's record of that turn, only when two things hold:
  - the history before the turn is exactly the one it was answered after;
  - the loop recorded the same text or calls.

  Otherwise the turn goes as the loop recorded it, with ids of the provider's own:
  - a turn this provider didn't answer;
  - a turn it can't match;
  - a turn the session's redaction would change.
- **Tool calls carry the API's ids.** All of a turn's results go first in the next message, by those ids. Each is in the untrusted-data envelope, and a failed one is marked `is_error`.
- **The tools are offered on every call of a run.** The loop's last call offers none, so it sends the run's tools again, unchanged and unforced. A tool call the model makes there anyway, with text beside it, is taken as the text.
- **Thinking is adaptive**, at the operator's effort:
  - `minimal` is sent as `low`;
  - the provider's default is `high`;
  - with thinking off, no effort is sent.
- **No tool call is forced, and there's no prefill.** Nothing API version `2026-10-21` refuses is sent.
- **The cache:** three breakpoints, on the last tool, the system prompt and the conversation.
- **How a reply ends:**
  - `refusal` is `Error::Declined`, said in plain words, and not asked again, at the probe either;
  - `max_tokens` is cut off, or all thinking (asked again) when nothing was said;
  - a full context window is cut off at once;
  - `pause_turn` fails closed.
- **Errors:** a server that failed (5xx, `overloaded`, at once or mid-stream) is asked again, up to three tries. A refused request or key isn't asked again.
- **A reply is checked for what will go back:**
  - a tool id the API wouldn't take back, or two calls with one id, fails as it's read;
  - so does thinking without its `signature`, or redacted thinking without its `data`;
  - an empty text block isn't kept, and neither is a field given as `null`.
- **The run's budget** counts input tokens read uncached, from the cache and into it.
- **Headers:** `content-type` and `anthropic-version` only. There is no `x-api-key`: the key is the egress proxy's to add. The version is one constant, now `hatchling_core::messages_stream::ANTHROPIC_VERSION`, which the proxy re-exports and checks against.
- **Shared and small:**
  - both providers map errors to the loop with one function (`provider::loop_error`);
  - `Endpoint::messages_path`;
  - the agent says `Error::Declined` at the capability probe as the model refusing.

## Found before the gate

A fresh-context review of the first draft found these, each now fixed and tested:

| Found | Fix |
|---|---|
| The loop's last call offers no tools, and the draft dropped them: once a run had used a tool, the API would refuse that request | The run's tools are sent again, unchanged (`the_last_call_offers_the_runs_tools_again`) |
| A full context window was asked again three times | Cut off at once |
| An empty text block in a reply was kept and would be sent back | Dropped |
| A kept turn the redaction would change would make every later request fail | The loop's record is sent instead (`a_kept_turn_with_a_secret_in_it_goes_as_the_loop_recorded_it`) |
| Tool ids weren't checked against the API's pattern or for duplicates, and unsigned thinking was kept | Refused as read (`a_reply_is_checked_for_what_goes_back`) |
| The probe asked a model that declined again | Not asked again |
| Kept turns were matched by place alone, so one history's turn could go back into another | Matched by the whole history before them (`a_kept_turn_goes_back_only_after_its_own_history`) |

## The gate

Tree `a3f0e473`, on WSL2 Ubuntu (`sbx-job --cgroup`, `HATCHLING_REQUIRE_CELL=1`):

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `hatchling-core` lib | 313 passed, 0 failed |
| `hatchling-egress` | 179 passed, 0 failed |
| `hatchling-model` | 99 passed, 0 failed |
| `hatchling-agent` | 314 passed, 0 failed |
| `hatchling-broker` | 2537 passed, 0 failed |

## Mutation

`cargo mutants --in-place --in-diff <the model crate's diff against main> --timeout 120 -- --lib`, on the same tree:

| Mutants | Caught | Missed | Timeouts | Unviable |
|---|---|---|---|---|
| 157 | 123 | 0 | 0 | 34 |

`outcomes.json` SHA-256 `43fa1e1a1120c1ca7f62791e843c4b034439a771553e23f7195ae5937f381871`.

Before this run, two earlier passes found gaps:
- **10 missed and 1 timeout**, all closed by tests:
  - the history and calls a kept turn must match;
  - the measure of a request before and after the server's count;
  - the probe's tries;
  - a second unanswered tool turn's ids;
  - a reply cut off after it began to answer;
  - a budget a request fits within.

  The timeout was a retry loop whose guard, mutated to always true, never ended. The loop is now a bounded `for` over the tries.
- **3 equivalent mutants**, of the last try's guard, which made no difference once the loop was bounded. The guard was removed, not excluded.

## Not settled here

A chat run with carried records but no earlier exchanges starts its conversation with an assistant turn. Whether the API still refuses that is checked on the first real call (slice 6).
