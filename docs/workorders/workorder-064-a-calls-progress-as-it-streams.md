# WO-064: A model call's progress, shown as it streams

**Status:** IN-PROGRESS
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

## Acceptance criteria

- [ ] On the side install, a chat call that thinks for over a minute shows a token count that moves at least every few seconds while the model writes. The minute notice doesn't show while events arrive, and does show when they stop. Measured on gemma4:12b and one hosted model.
- [ ] The run's counted tokens, its usage-limit charge, and the trace's view of each reply match the same task run unstreamed. Five runs each way.
- [ ] The cell receives the same scrubbed whole body it does today, and nothing before it. A test plants the surrogate credential in a streamed reply split across reads and shows it scrubbed in what the agent gets, and absent from every `Progress` frame.
- [ ] A server that ignores `stream`, one that sends no usage, one that sends a malformed event, and one that stops mid-stream are each handled: read as JSON, counted from events, refused as a bad reply, cut off as today, respectively.
- [ ] A stream that floods events can't flood the broker or the UI: at most two `Progress` frames a second per call, whatever the server sends.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green, on the pinned toolchain and the 1.85.0 MSRV.
- [ ] Real-cell tests ran rather than skipped (`HATCHLING_REQUIRE_CELL=1`, WSL2).
- [ ] **Mutation, kill floor 1.0** on each changed `.rs` file, the agent's and the broker's integration tests included (#926's lesson: a `--lib` run leaves out the tests that cover the provider's mapping).
- [ ] `cd frontend && npm ci && npm run check`.
- [ ] Wire types changed: the protocol schema and generated types regenerated and committed (v31).
- [ ] **The security fix rules:** each attack below named, each defense hand-broken.
- [ ] Docs updated in the same change: `docs/session-protocol.md` (nothing changes for the cell, said), `docs/arch/trust-boundary.md` (the `Progress` frame), `docs/model-trace.md`, `docs/local-api.md` (`estimated`), `docs/hosted-models.md` (the reply cap).
- [ ] Before each pull request, a fresh-context review of its diff, and the gated tree equal to the pull request's.

## Threat model

| Attack | Defense |
| --- | --- |
| **The model server, or something on its path, gets unscrubbed bytes past the authority.** | `Progress` carries a number only. The scrub still runs on the whole body before any byte is relayed. A test plants the surrogate across read boundaries. |
| **A server floods events to load the broker or the UI.** | The proxy reports at most every 500 ms, whatever the server sends. The reply's byte cap and `FORWARD_TIME` bound the rest. |
| **A server sends progress forever to hold a call open.** | `FORWARD_TIME` (10 min hosted, 20 local) bounds the forward, as it does today. A `Progress` frame starts only the per-frame wait again, never the whole. |
| **A server leaves usage out of its stream to dodge the owner's limits.** | Output tokens are counted from events when usage is missing. The limit check before each call is unchanged. |
| **Trusted code parses hostile bytes.** | The authority only counts lines with a `data:` prefix: no JSON. The broker parses each event's JSON on its own, bounded by the reply cap, as it already parses whole replies. Event parsing joins WO-050's fuzz list. |
| **The cell learns something new from streaming.** | It doesn't: its frames, its body and its timing are what they are today. The count goes to the broker and the owner only. |

## Slices

1. **The measurement, then the stream read whole:** the provider asks for and reads a stream; usage and the trace viewer read one; the reply cap set from the measurement. The count isn't shown yet, so this slice is checked by the second criterion alone.
2. **The count:** the proxy's callback, `Progress` over the authority link and through the in-process proxy, the `estimated` step (v31), and the chat's count and minute notice. Then the side-install measurement for the first criterion.
