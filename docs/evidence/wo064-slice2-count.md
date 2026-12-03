# WO-064 slice 2: the count

[WO-064](../workorders/workorder-064-a-calls-progress-as-it-streams.md), slice 2. While a streamed model reply comes in, the egress proxy counts its events and tells the broker how far it has got; the chat's token count and its minute without a reply follow that count. The cell's view doesn't change.

## The hosted measurement

One hosted model through OpenRouter, from the demo distro, straight to OpenRouter with a test key: slice 1 sends a hosted call whole, so the side install couldn't show a hosted stream. 12 calls, streamed and whole in turn, reasoning on and off, no `max_tokens`, as Hatchling sends a hosted call. Sizes, counts, timings and field names were kept; no reply text. The run cost $0.028, read back from OpenRouter's `GET /api/v1/key`.

| | Streamed | Whole |
| --- | --- | --- |
| Bytes a token | 55 to 101 | 1.8 to 4.2 |
| First byte | 0.5 to 0.9 s | 20 to 378 s |
| Longest gap between events | 1.2 to 2.3 s | |
| Biggest reply | 1.28 MB (17,574 tokens, reasoning on) | 74 KB (23,268 tokens) |

- **An event carries 3 to 11 tokens,** where a local model's carries about one. Counting events stays a fair estimate locally; a hosted count needs usage or a token count of its own.
- **Usage came in the stream every time,** with `include_usage`, on the last event with content.
- **Keep-alive comments** (`:` lines) came 13 to 72 times a stream. The counter leaves them out.
- **One whole reply ran 41,025 tokens over 378 s,** with nothing shown. Streamed, that's about 4 MB, and a model allowed more output could pass the 6.25 MiB bound, which rests on `max_tokens`.

So hosted calls stay unstreamed in this slice. Slice 3 gives a hosted stream a bound of its own (a token count kept as the events come), scrubs a credential split across events, and retries an error event sent mid-stream as a 5xx is. The work order is amended to say so.

## What changed

| Part | Change | Proved by |
| --- | --- | --- |
| `hatchling_egress::events` | Counts the `data:` lines of a stream as its body is read, in pieces of any size: not `data: [DONE]`, not comments or other fields. It keeps 16 bytes of the line it's in and no JSON. It reports at most every 500 ms (`REPORT_EVERY`) and once at the end, and only when the count changed. | `data_lines_are_counted_and_nothing_else`, `only_done_itself_is_left_out`, `a_last_line_without_its_end_is_counted`, `a_flood_is_reported_at_most_twice_a_second`, `a_count_is_reported_again_once_the_wait_has_passed` |
| Egress proxy | Feeds the counter the body of an event stream that answers a `POST`, de-chunked, as it's read, over local HTTP and HTTPS. A `GET`'s stream, a search and a page fetch count nothing. An interrupted read is tried again. | `a_streamed_model_reply_says_how_far_it_has_got`, `an_interrupted_read_is_tried_again`, `an_https_stream_says_how_far_it_has_got`, `a_proxy_says_how_far_an_https_stream_has_got` |
| Authority link | `Reply::Progress { events }`, a number only, sent while a `Forward` waits; each starts the broker's 330 s answer wait again, and the authority's `FORWARD_TIME` bounds the whole. Progress for any other request is out of step. The scrub still runs on the whole body before a byte of it is relayed. | `a_streamed_reply_says_how_far_it_has_got_through_the_authority` (a credential split across two reads, scrubbed; at least 3 reports, rising, at least `REPORT_EVERY` apart, the last 13) |
| In-process path | `EgressPath::forward_watched`, with `forward` as the same with no count. | `a_proxy_says_how_far_a_streamed_reply_has_got` |
| Broker | A chat run's model call tells the app each count as an `agent_step` with `estimated: true` (UI v31): the run's tokens before the call and the call's events. The call's count replaces it; a call that fails or counts nothing takes it back with the run's count as it was. The app's event stream keeps only the latest of estimates told one after another, so a long stream pushes no older event out. | `a_streamed_reply_is_told_as_an_estimate_as_it_comes`, `an_estimate_of_a_call_that_counted_nothing_is_taken_back`, `a_chat_runs_model_call_is_told_to_the_app_as_it_goes`, `an_estimate_takes_the_place_of_the_one_before_it` |
| Wire | `estimated` is left out when false, so a step that is no estimate serializes as before. | the UI event pin test |
| Frontend | An estimate sets the count (never added to) and restarts the wait the minute notice counts from; a count of none shows nothing. Each snapshot rebuilds the composer (`controller.ts` subscribes `frame.soon`), so the notice reads the newest wait. | `live-usage.test.mjs`, `live-adapter.test.mjs` |

The frontend needed no change of behaviour for an estimate: its count was already absolute and every model step already restarted the wait. Its tests pin that for the new step; the one behaviour added is that a count of none shows nothing.

## Review

A fresh-context review of the diff before the gate found no defect in the byte path, and these risks. Each is fixed or left as said:

1. **Fixed: estimates crowded the app's event stream.** The stream keeps 4,096 events and a reload replays them; at two a second, one long call could push the chat's earlier events out. An estimate now takes the place of the one just before it.
2. **Fixed: a call that failed, or counted nothing, left its estimate on show.** It's taken back with the run's count. A second read found the same for a call counted at none after an estimate; that's fixed too, and a count of none shows nothing in the chat.
3. **Left for the side-install check: the count changes twice a second** inside the working line, and each change re-renders the app. Every event already re-renders it, saving and restoring the composer; the rate is new.
4. **Left: the broker doesn't throttle the authority's `Progress` frames.** The authority is the more trusted side, and the stream keeps one estimate whatever comes. Said in the threat model.
5. **Fixed in wording:** the final report can be a third within a second; the criterion says "and one at its end".
6. **Left: rare framings.** A stream whose lines end in a bare CR, or a `data` field without its colon, isn't counted until its end. Ollama and OpenRouter, as measured, end lines with LF.
7. **Fixed in wording:** the docs said the broker made the count; the egress proxy does. The hosted page now says the count is a local call's for now.

## The gate

In the sandbox (WSL2, real cells), on tree `4f50fcb6`. The only change after it is this section.

- **Pre-flight:** fmt; clippy with `-D warnings` on 1.98.1 and the 1.85.0 MSRV, every target; the protocol schema; `hatchling-dev audit`; the egress (159), core (295), broker (2,201 and the 6 egress session tests) and agent model and egress tests (37).
- **Workspace tests:** 5,056 passed, 0 failed. `hatchling-dev audit` passed.
- **Hand-breaks, all 31 caught:**
  - the count: `[DONE]` counted; a long line that starts like `[DONE]` left out; every piece reported; nothing reported after the first; the last count never reported; a last line without its end not counted;
  - the proxy: a `GET`'s stream counted; nothing counted; a measured body, or one read to the close, not fed to the count; an interrupted read failing; the count dropped by an HTTPS forward, by the proxy over HTTPS or local HTTP, or by a local forward;
  - the link: the authority sending no progress; the broker dropping it;
  - the broker: a call that is no model call estimated; a model call not estimated; an estimate of the call alone; a background run estimated; an estimate not flagged; every estimate kept on the bus; an estimate taking any event's place; a failed call, or an answer that counted nothing, keeping its estimate; settling with no estimate telling a step; a counted call taken back again; a count of none leaving the estimate; an estimate told not noted;
  - the wire: a step that is no estimate saying `estimated: false`.
- **The frontend's breaks, by hand, all caught:** an estimate not moving the count, or the wait; an estimate added to the count; a count of none shown as 0.
- **Mutants on the diff:**
  - egress, against its own tests and the agent's: 59 tested, 51 caught, 8 unviable, 0 missed, 0 timeouts;
  - the broker, against its library and its egress session tests: 28 tested, 19 caught, 9 unviable, 0 missed, 0 timeouts.

The gate's earlier rounds found five things, each fixed before this one:
- an unbounded retry of an interrupted read, which mutation timed out on; it now gives up after 16 in a row;
- two code shapes whose mutants behaved the same (`if self.line > 0` before ending a line; `16 * 1024`);
- a 16-byte `[DONE]` line no test held;
- a test that called `settle` itself, hiding the break it was for;
- a test filter that selected no test.

- **Frontend:** `npm run check` passed: 717 unit tests, the live and operator suites.

## Not yet measured

The first criterion on the side install, with gemma4:12b: a long call's count moving while it writes, and the minute notice shown only when events stop. It needs the side install's model running; it comes before the work order's slice 3.
