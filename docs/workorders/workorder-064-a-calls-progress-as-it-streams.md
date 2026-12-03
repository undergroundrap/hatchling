# WO-064: A model call's progress, shown as it streams

**Status:** DONE. Every acceptance criterion is met (see Evidence).
**Area:** `crates/hatchling-model` (the provider), `crates/hatchling-egress` (the proxy's reply reader), `crates/hatchling-broker` (`egress_authority`, `egress_path`, `serve`, `run_trail`, `usage`), `crates/hatchling-core` (UI event types), `frontend/` (the chat's working line, the trace viewer)
**Issue:** [#872](https://github.com/undergroundrap/hatchling/issues/872), slice 3
**Trust boundary:** yes <!-- the egress authority reads the model server's reply as it arrives and tells the broker how far it has got -->

## Problem

A model call's output can't be seen until the call ends. #872's first two slices bound it (#875: every local call has a `max_tokens`) and say when a call has gone a minute without a reply (#881). But the chat's token count still moves only once per finished call. A call that's thinking hard for three minutes and a call that's stuck look the same: a clock running and a count that doesn't move. The minute notice fires on both.

Today the reply is held whole at four places on the way back: the egress proxy, the authority, the broker and the agent. Each reader of it expects one JSON body:
- the provider's `parse_response`;
- the broker's usage count (`usage::read_reply`);
- the probe memory (`probe_memory`);
- the trace viewer (`runs.ts`, `replyOf`).

Nothing is relayed while the model is still writing.

## The design

**The cell's view doesn't change.** The agent asks for a stream (`"stream": true`, `stream_options.include_usage`). The egress side reads that stream as it arrives, but still collects the whole reply, scrubs it, and hands it to the agent at the end, as today. The agent puts the events back together into one reply, inside its cell.

**What's new is a count, not bytes.** While the proxy reads the stream, it counts the events that carry output (`data:` lines). It sends the broker that count at most twice a second: never the bytes, never the words. The broker adds it to the chat's step as an estimate, which the call's real usage replaces when it ends. The minute notice then counts from the last event, not from the call's start. So "no reply" means no reply, and a long think shows a count that moves.

**Why not stream the words to the cell, or to the owner:**
- the agent's loop has no use for half a reply;
- the credential scrub runs on the whole reply before any byte leaves the authority, and it stays that way;
- every session frame and part stays as it is.

Showing the thinking itself as it's written would be a later work order, if it's wanted. It would need the scrub to run as the bytes pass (`Scrubber` already can).

## Scope

**In scope:**
- **The provider asks for a stream, and puts it back together.**
  - It sends `"stream": true` with `stream_options: {"include_usage": true}` on the agent's calls.
  - It reads the reply as server-sent events into the same reply `parse_response` gives today:
    - content and thinking (`reasoning` or `reasoning_content`);
    - tool calls joined by index, arguments concatenated;
    - the finish reason;
    - usage, from the last event.
  - A reply that isn't a stream (a server that ignores `stream`) is read as JSON, as today.
  - The capability probe stays unstreamed: it's one short call nobody watches, and `probe_memory` reads it as JSON.
- **The usage count reads a stream.** `usage::read_reply` takes the `usage` object from the last `data:` event that has one, by parsing each event's JSON on its own. A stream with no usage counts its output events as its output tokens, so a server that leaves usage out can't step around the owner's limits.
- **The proxy counts as it reads.**
  - While `local::read_response` reads a reply whose `content-type` is `text/event-stream`, it counts lines that begin with `data:`, other than `data: [DONE]`.
  - It reports the count through a callback, at most every 500 ms and once at the end.
  - It doesn't parse any JSON. The 1 MiB cap and the timeouts are unchanged until the measurement below says otherwise.
- **The count reaches the broker.**
  - Over the authority link: a new frame, `Progress { events }`, sent while a `Forward` is waiting. It carries a number only.
  - Through the in-process `Proxy`: the same callback.
  - Each `Progress` frame starts the 330 s answer wait again. The forward's whole time stays bounded by `FORWARD_TIME`.
- **The chat shows it.**
  - The broker turns each count into the run's step, as `tokens` with a new `estimated` flag (UI protocol v31). The frontend counts that step's tokens without adding them twice: the call's real tokens replace the estimate when it ends.
  - `waitingSince` moves to the last step with a new count. So the minute notice says the model has sent nothing for a minute, not that one call is long.
- **The trace keeps the stream put back together.** The broker keeps a streamed reply as the one JSON reply it makes, so the viewer (`replyOf`) reads it as it reads a reply sent whole. A stream that won't go back together is kept as it came. *Amended in slice 1:* the plan was to keep the stream as it came, but the measurement below puts a streamed reply at about 50 times the bytes, so a run's 8 MiB would hold about 11 calls.

**Not in scope:**
- **Words shown as they're written,** to the owner or the cell.
- **Hosted APIs that aren't OpenAI-shaped.** Anthropic's own API, for one, streams different events (#534's provider); it's added there.
- **Changing the bound** (#875) or the minute notice's threshold.

## Measure first

Slice 1 starts by measuring, on the side install, with gemma4:12b on Ollama and one hosted model through OpenRouter:

1. **Bytes per output token, streamed and not.** A streamed reply repeats the envelope in every event, about 100 to 300 bytes. Then 8,192 tokens could be 1 to 2.5 MiB, past the proxy's 1 MiB cap and the trace's 1 MiB per body. From the measurement, the cap on a `text/event-stream` reply is set to the bound's tokens times the measured bytes per token, times 2. It's at most 8 MiB, and that's said in `docs/`. A hosted call has no bound (#875 applies it to local servers only). So its cap is the same number, and a reply past it ends as cut off, as one past 1 MiB does today.
2. **Whether Ollama and OpenRouter send usage in a stream** with `include_usage`. If one doesn't, the event count stands in, as above.
3. **Whether a long unstreamed hosted call outlives the proxy's 30 s read timeout** (`https::IO_TIMEOUT`) when the server sends nothing while it thinks. If it does, streaming also fixes a failure, and the evidence says so.

**Measured in slice 1** on gemma4:12b (Ollama, 4 calls each way): 176 to 199 bytes a token streamed, 2.1 to 3.8 sent whole, and usage sent in the stream's last event. So the cap on a streamed model reply is 16,384 × 200 × 2 bytes, 6.25 MiB (`MAX_STREAM_RESPONSE_BYTES`). It applies to an event stream that answers a `POST`, through the proxy and the authority link; every other answer keeps 1 MiB. The hosted model's measurement needs the demo distro, which is stopped, and comes with slice 2's. The record is [wo064-slice1-stream-read.md](../evidence/wo064-slice1-stream-read.md).

**Measured in slice 2** on one hosted model through OpenRouter (12 calls, streamed and whole in turn, reasoning on and off, no `max_tokens`, as Hatchling sends a hosted call):
- 55 to 101 bytes a token streamed, 1.8 to 4.2 whole: an event carries 3 to 11 tokens.
- First byte in 0.5 to 0.9 s streamed, against 20 to 378 s whole. The longest gap between events was 2.3 s.
- Usage came in the stream every time, on the last event with content. Keep-alive comments (`:` lines) came 13 to 72 times a stream; they aren't events, and aren't counted.
- One whole reply ran 41,025 tokens over 378 s. Streamed, that is about 4 MB, and a model allowed more output could pass the 6.25 MiB bound, which rests on `max_tokens`.

*Amended in slice 2:* so a hosted call stays unstreamed until it has a bound of its own: a count of tokens kept as the events come, cut off at a limit. And a hosted credential can be echoed split across events, past a scrub that matches exact bytes. Both are slice 3's, with the first criterion's hosted half, and so is slice 1's review finding that an error event sent mid-stream fails the call where the same failure sent as a 5xx is tried again: it matters most for a hosted relay.

*Amended in slice 3:* the hosted bound is in bytes, standing for tokens: 131,072 tokens at 128 bytes a token, above the 55 to 101 measured, 16 MiB (`MAX_HOSTED_STREAM_RESPONSE_BYTES`), on an event stream that answers a `POST` over HTTPS. A count of tokens kept as the events come would have the authority read each event for its length; a bound in bytes sets the same ceiling with nothing read for it. A reply past it fails as one past any bound does. The split echo: the authority puts the reply back together with the agent's own assembler, moved to `hatchling_core::chat_stream` for it, so it joins nothing the agent wouldn't, and refuses a reply whose strings, decoded, say the credential, since no run of the body's bytes holds it to mask. It tells a stream by its body, as the agent does, and reads any other reply as JSON, so an echo in JSON escapes is caught too. It reads what the agent decodes a second time, a tool call's arguments, as JSON again, keys included, and a stream that fails on an error sent mid-stream by that error's words, the agent's failure reason. A refusal sent mid-stream keeps its class, as the same status sent at once does. An error sent mid-stream is tried again as a 5xx is, unless its `code` is a 4xx.

## Acceptance criteria

- [x] On the side install, a chat call that thinks for over a minute shows a token count that moves at least every few seconds while the model writes. The minute notice doesn't show while events arrive, and does show when they stop. Measured on gemma4:12b and one hosted model. Measured on gemma4:12b and nvidia/nemotron-3.5-super-vl:free ([slice 3](../evidence/wo064-slice3-hosted.md)); the minute notice when events stop is held by slice 2's frontend tests.
- [x] The run's counted tokens, its usage-limit charge, and the trace's view of each reply match the same task run unstreamed. Five runs each way. Ten runs each way, in both orders: every account agrees ([the accounts](../evidence/wo064-accounts.md)).
- [x] The cell receives the same scrubbed whole body it does today, and nothing before it. A test plants the surrogate credential in a streamed reply split across reads and shows it scrubbed in what the agent gets, and absent from every `Progress` frame. `a_stream_byte_by_byte_comes_out_whole_and_scrubbed` and `a_long_streamed_reply_comes_through_the_authority_scrubbed`; `Progress` carries a count and nothing else (slices 1 and 2).
- [x] A server that ignores `stream`, one that sends no usage, one that sends a malformed event, and one that stops mid-stream are each handled: read as JSON, counted from events, refused as a bad reply, cut off as today, respectively. `a_stream_is_told_from_one_json_reply`, `a_streamed_replys_counts_are_read`, `a_stream_that_isnt_one_is_a_bad_response`, which also holds a stream cut off on its way (slice 1).
- [x] A stream that floods events can't flood the broker or the UI: at most two `Progress` frames a second per call, and one at its end, whatever the server sends. `REPORT_EVERY`, 500 ms, and the app keeping only the latest estimate (slice 2).

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green, on the pinned toolchain and the 1.85.0 MSRV.
- [x] Real-cell tests ran rather than skipped (`HATCHLING_REQUIRE_CELL=1`, WSL2).
- [x] **Mutation, kill floor 1.0** on each changed `.rs` file, the agent's and the broker's integration tests included (#926's lesson: a `--lib` run leaves out the tests that cover the provider's mapping).
- [x] `cd frontend && npm ci && npm run check`.
- [x] Wire types changed: the protocol schema and generated types regenerated and committed (v31).
- [x] **The security fix rules:** each attack below named, each defense hand-broken.
- [x] Docs updated in the same change: `docs/session-protocol.md` (nothing changes for the cell, said), `docs/arch/trust-boundary.md` (the `Progress` frame), `docs/model-trace.md`, `docs/local-api.md` (`estimated`), `docs/hosted-models.md` (the reply cap).
- [x] Before each pull request, a fresh-context review of its diff, and the gated tree equal to the pull request's.

## Threat model

| Attack | Defense |
| --- | --- |
| **The model server, or something on its path, gets unscrubbed bytes past the authority.** | `Progress` carries a number only. The scrub still runs on the whole body before any byte is relayed. A test plants the surrogate across read boundaries. |
| **A server floods events to load the broker or the UI.** | The proxy reports at most every 500 ms, whatever the server sends. The reply's byte cap and `FORWARD_TIME` bound the rest. The app's event stream keeps only the latest of estimates told one after another. The broker doesn't throttle the authority, which is the more trusted side. |
| **A server sends progress forever to hold a call open.** | `FORWARD_TIME` (10 min hosted, 20 local) bounds the forward, as it does today. A `Progress` frame starts only the per-frame wait again, never the whole. |
| **A server leaves usage out of its stream to dodge the owner's limits.** | Output tokens are counted from events when usage is missing. The limit check before each call is unchanged. |
| **A hosted server streams without end, past the byte bound** (slice 3). | A hosted stream is held to 16 MiB, a bound of its own sized for a call with no `max_tokens`, and fails past it as any answer past its bound does. `FORWARD_TIME` bounds its time. |
| **An upstream echoes its credential split across events,** so no event holds its exact bytes (slice 3). | The scrub runs on the whole body's bytes first. Then the authority puts the reply back together with the agent's own assembler, reads its strings decoded (a `\u0073` is an `s`), and refuses the reply if they say the credential. Code in the cell joining the raw reply's pieces some other way, a re-encoded echo, and the harness relay's echoes are the known limits in [trust-boundary.md](../arch/trust-boundary.md). |
| **Trusted code parses hostile bytes.** | For `Progress`, the authority only counts lines with a `data:` prefix: no JSON. For the split echo it runs the agent's assembler, or parses a whole reply as JSON, and any string in it that is JSON again (slice 3): only on a credentialed call, after the whole reply is read within its cap, with `serde_json`'s depth limit. A parsed value takes up to about 20 times its bytes, so a hostile reply at the 16 MiB cap can cost the authority a few hundred MiB while it is read; the upstream is the service the operator gave the credential to. The broker parses each event's JSON on its own, bounded by the reply cap, as it already parses whole replies. Event parsing joins WO-050's fuzz list. |
| **The cell learns something new from streaming.** | It doesn't: its frames, its body and its timing are what they are today. The count goes to the broker and the owner only. |

## Slices

1. **The measurement, then the stream read whole:** the provider asks for and reads a stream; usage and the trace viewer read one; the reply cap set from the measurement. The count isn't shown yet, so this slice is checked by the second criterion alone.
2. **The count:** the proxy's callback, `Progress` over the authority link and through the in-process proxy, the `estimated` step (v31), and the chat's count and minute notice. Then the side-install measurement for the first criterion, on gemma4:12b.
3. **Hosted calls streamed:** a token bound kept as the events come, in place of the byte bound `max_tokens` gives; the scrub over a credential split across events; an error event mid-stream tried again as a 5xx is; then the first criterion on one hosted model.

## Evidence

- [Slice 1: the measurement, and the stream read whole](../evidence/wo064-slice1-stream-read.md)
- [Slice 2: the count](../evidence/wo064-slice2-count.md)
- [Slice 3: hosted calls streamed](../evidence/wo064-slice3-hosted.md)
- [The accounts, streamed and sent whole](../evidence/wo064-accounts.md), with #872's two runaway prompts measured again
