# WO-064 slice 1: the stream read whole

[WO-064](../workorders/workorder-064-a-calls-progress-as-it-streams.md), slice 1. A call that carries `max_tokens` asks for its reply as a stream, and the agent puts it back together; the usage count, the trace and the egress proxy's bound read one.

## The measurement

gemma4:12b on Ollama, on this machine's GPU, through its OpenAI-compatible endpoint. Two prompts that make it think, each asked twice, streamed (`"stream": true`, `stream_options: {"include_usage": true}`) and sent whole, with `max_tokens: 4096`. A short script read each reply and counted its bytes, its `data:` events, and the gaps between them.

| Prompt | Round | Streamed | Bytes | Output tokens | Bytes a token | Usage in the stream |
| --- | --- | --- | ---: | ---: | ---: | --- |
| route | 0 | yes | 382,938 | 1,921 | 199.3 | yes |
| route | 0 | no | 7,014 | 1,858 | 3.8 | |
| route | 1 | yes | 386,865 | 1,949 | 198.5 | yes |
| route | 1 | no | 7,328 | 1,952 | 3.8 | |
| prime | 0 | yes | 731,754 | 4,058 | 180.3 | yes |
| prime | 0 | no | 8,639 | 4,057 | 2.1 | |
| prime | 1 | yes | 712,815 | 4,058 | 175.7 | yes |
| prime | 1 | no | 8,388 | 4,055 | 2.1 | |

- **Bytes a token:** 176 to 199 streamed, 2.1 to 3.8 sent whole: a stream repeats its envelope in every event.
- **Usage:** Ollama sends it in the stream's last event when `include_usage` is asked for.
- **Events against tokens:** 1,788 to 1,798 events for about 1,950 tokens, 3,201 to 3,286 for 4,058: an event carries a token or a little more, so counting events when a stream leaves usage out undercounts by about a fifth at most.
- **Gaps:** the longest between two events was 60 ms, once the model began.

**The bound it sets.** The most a call bounded by `max_tokens` may write is 16,384 tokens (`MAX_ANSWER_TOKENS`). At 200 bytes a token, twice over, a streamed model reply may be 6,553,600 bytes, 6.25 MiB (`MAX_STREAM_RESPONSE_BYTES`). The work order's ceiling is 8 MiB. It applies only to an event stream that answers a `POST`; every other answer keeps 1 MiB.

**So only a bounded call streams.** A hosted call carries no `max_tokens` (#875 bounds local calls only), and a hosted thinking model can write 30,000 tokens or more: about 6 MiB streamed, past the bound, where the same reply sent whole is 100 to 200 KB. A local server that refused the bound at the probe is unbounded too. Each of those is sent whole, as before. How a hosted call streams (a bound for it, or a bound on its stream sized from OpenRouter's own bytes a token) is decided in slice 2, with the hosted measurement.

**Not measured yet:** a hosted model through OpenRouter, and whether a long unstreamed hosted call outlives the proxy's 30 s read timeout. Both need the demo distro, which is stopped; they come with slice 2's side-install measurement.

## What changed

| Part | Change | Proved by |
| --- | --- | --- |
| Provider | Asks for a stream on a task's bounded calls, never on the capability probe or an unbounded call; reads a stream back as the reply it makes; a server that refuses a request asking for one (400, 422) is asked again without, not asked again, and that retry is none of the call's tries; a refusal of the request that turned thinking off is that request's, and leaves the stream on. | `a_task_request_asks_for_a_stream_and_the_probe_does_not`, `an_unbounded_call_is_sent_whole`, `a_streamed_reply_reads_as_the_reply_it_makes`, `a_server_that_refuses_a_stream_is_asked_without_one`, `a_refused_stream_uses_up_no_try`, `a_refusal_of_thinking_off_leaves_the_stream_on` |
| `hatchling_model::stream` | Puts a stream back together: content, thinking under its field, the last finish reason and usage; stops at `[DONE]`. Tool calls are told apart by their index, whatever number a server starts from, or by a new id when there's none, at most 64. A stream that ends with neither `[DONE]` nor a finish reason, an error event or a non-JSON event is a bad reply. | its unit tests, `tool_calls_are_told_apart_however_a_server_numbers_them` among them |
| Usage count | Reads a stream's usage from the reply it makes. A stream that leaves a count out, or won't go back together, is counted from what was sent: its input from its request's bytes, a token for every three; its output from its `data:` lines. | `a_streamed_replys_counts_are_read` |
| Trace | Keeps a streamed reply put back together; one that won't go back together, as it came. | `a_streamed_reply_is_traced_put_back_together` |
| Egress proxy | An event stream answering a `POST` is bounded at 6.25 MiB, however it's framed; anything else at 1 MiB, an event stream to a `GET` or a search included. | `a_streamed_model_reply_is_bounded_at_its_own_limit`, `a_forward_reads_a_long_stream_only_for_a_post`, `a_long_stream_is_read_only_for_a_post` |
| Authority link | Carries a streamed reply past 1 MiB whole, scrubbed. | `a_long_streamed_reply_comes_through_the_authority_scrubbed` |

## Review

A fresh-context review of the diff before the gate found these. Each is fixed, or said here as left for slice 2:

1. **Fixed: the broker wouldn't have built.** It used the model crate's `stream` module while depending on it for tests alone. `hatchling-model` is now a broker dependency, in `docs/dependency-review.md`.
2. **Fixed: the 6.25 MiB bound didn't hold for a hosted call**, which has no `max_tokens`. Only a bounded call streams now (above).
3. **Fixed: a stream without usage left its input uncounted.** A cell can ask for `"stream": true` without `include_usage`, and a server can ignore it: the run's input budget (WO-051) and the owner's limits would then count nothing read. Its input is now counted from its request's bytes.
4. **Fixed: a stream cut off between events was taken as a finished answer.** One with neither `[DONE]` nor a finish reason is now a bad reply.
5. **Fixed: tool calls numbered from 1, with gaps, or without an index** were joined wrong, or not at all.
6. **Left for slice 2: an error a server sends mid-stream isn't retried**, where the same failure sent as an HTTP 5xx is, up to three tries. A stream's error event is a bad reply. It matters most for a hosted relay that answers 200 before its upstream does, and no hosted call streams yet.
7. **Left: a stream sent without `text/event-stream`** is held to 1 MiB, about 5,000 tokens streamed. Ollama, llama.cpp and vLLM send the type.
8. **Left: a server that answers 5xx to a request asking for a stream** is asked again with the stream, then fails; it isn't asked without one. No server known to do this.
9. **Left, as the scrub already leaves it: a credential echoed across several stream events** passes the scrub, which runs on the bytes as they came, and is joined again when the stream is put back together. An echo is a server's error body, sent whole; a split one is new with streaming, and slice 2's scrub as the bytes pass is where it can be closed.

A second read of the fixes confirmed them, and found six existing tests that expected one request where a bounded call now makes two: a 400 or 422 to a request asking for a stream is asked again without it. Each still pins a refusal said as a refusal; each now has its server refuse twice, and says the first request asked for the stream and the second didn't. It also found a tool call whose later part drops its index but keeps its id; that part now joins the call it began.

## The gate

In the sandbox (WSL2, real cells), on tree `21f82693`. The only change after it is this section.

- **Pre-flight:** fmt; clippy with `-D warnings` on 1.98.1 and the 1.85.0 MSRV, every target; and the model, egress, broker and agent model tests.
  - It took four rounds to go green, all on lints the workspace denies; no test failed in any of them.
  - The code changes they made: `is_stream` trims with `trim_ascii_start`, and a tool call is found with `get_mut`.
  - The rest are in tests: replies are read by JSON pointer, not by index, and there's no `panic!`.
- **Workspace tests:** 5,036 passed, 0 failed. `hatchling-dev audit` passed.
- **Hand-breaks, all 13 caught:**
  - an event stream answering a `GET` gets the stream bound;
  - any answer to a `POST` gets it;
  - a forward never counts as posted, plain or https;
  - a search gets the stream bound;
  - the authority link holds a stream to 1 MiB;
  - a stream without usage counts no output, or no input;
  - an unbounded call asks for a stream;
  - a stream cut off on its way is a finished answer;
  - the trace keeps a stream as it came;
  - a refused stream is asked again with the stream;
  - the probe asks for a stream.
- **Mutants on the diff:**
  - model and egress: 82 tested, 73 caught, 9 unviable, 0 missed, 0 timeouts;
  - the broker's library: 20 tested, 18 caught, 2 unviable, 0 missed, 0 timeouts.

## Known side effect

A server that answers 400 or 422 for another reason first gets the request again without `stream`, and the agent stops asking that server for a stream for the rest of its run. A refusal for the other reason then still comes, as before. The run is unchanged but for the stream it no longer gets. A refusal of the request that turned thinking off is the exception: it's taken as thinking-off's, as before, and the stream stays on.
