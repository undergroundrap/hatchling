# WO-064 slice 3: hosted calls stream

[WO-064](../workorders/workorder-064-a-calls-progress-as-it-streams.md), slice 3. A hosted model call now asks for its reply as a stream, as a local one does, so the chat's token count moves while a hosted model writes. The egress proxy holds a hosted stream to a bound of its own. It refuses a reply that echoes the credential in any form the agent would put back together. An error a provider sends mid-stream is tried again as a server's failure is, unless it refuses the request, and keeps its failure class.

## The live check

The first criterion's hosted half, on the side install. The model was `nvidia/nemotron-3.5-super-vl:free` through OpenRouter, the newest Nemotron listed there (released 2026-10-15). The build was the release build of tree `a0de40c0`, with the test key in the side install's own vault. The task was a long essay with no tools, each run in a new conversation. Every `agent_step` the app was told while the model wrote was recorded with its time. No reply text was kept, only its length.

| Run | First count | Updates | Longest gap | Answer | Model calls | Tokens written |
|---|---|---|---|---|---|---|
| 1 | 1.4 s | 79 | 1.4 s | 45.7 s, 11,365 chars | 2 | 4,109 |
| 2 | 1.1 s | 58 | 0.9 s | 33.2 s, 10,065 chars | 1 | 2,745 |

- **The count moves while a hosted model writes.** It updated about twice a second, never went down, and never went quiet for longer than 1.4 s, so the minute notice never had cause to show. That it shows when events stop is held by slice 2's frontend tests.
- **Run 1's first call** asked for a memory recall: a short reply of 60 tokens, counted exactly. Its second call was the answer.
- **The estimate runs low for a hosted model:** 1,518 estimated against 4,049 exact for run 1's answer, 1,049 against 2,745 for run 2. The count then jumps to the exact one when the reply ends. A hosted event carries several tokens where a local one carries about one, as slice 2 measured. Filed as [#961](https://github.com/undergroundrap/hatchling/issues/961).
- **No retries or refusals** in either run; the broker's log shows none.

The local half, on the same build, with the demo's own gemma4:12b through Ollama:

| Run | First count | Updates | Longest gap | Answer | Model calls | Tokens written | Estimate at the end |
|---|---|---|---|---|---|---|---|
| 1, cold | 59.5 s | 83 | 17.7 s | 117.8 s, 9,067 chars | 2 | 3,068 | 2,862 |
| 2, warm | 8.8 s | 87 | 0.5 s | 52.6 s, 8,812 chars | 1 | 2,691 | 2,576 |

- **While gemma writes, the count moves** about twice a second, never down.
- **Run 1 started cold:** the app was told the model was still loading at once, and the first count came when the load ended. Its longest gap, 17.7 s, was the second call reading its prompt of about 11,700 tokens before it wrote: no events come while a model reads. Both are under the minute.
- **A local estimate is close:** within 7% of the exact count by the reply's end, where a hosted one ran 2.6 times low ([#961](https://github.com/undergroundrap/hatchling/issues/961)).
- That the minute notice shows when events stop is held by slice 2's frontend tests. The rest of the work order's first criterion is then met; its second, five runs each way, is still to come.

## What changed

| Where | What | Tests |
|---|---|---|
| Egress | A hosted stream (an event stream answering a `POST` over HTTPS) is held to `MAX_HOSTED_STREAM_RESPONSE_BYTES`, 16 MiB: 131,072 tokens at 128 bytes a token, above the 55 to 101 measured in slice 2. A local stream keeps 6.25 MiB. The broker's link reads an answer up to the hosted bound. | `a_hosted_stream_is_bounded_at_its_own_limit`, `a_forward_reads_a_long_stream_only_for_a_post`, `an_answer_up_to_a_hosted_streams_bound_comes_over_the_link` |
| Core | The chat-completions stream assembler moves from `hatchling-model` to `hatchling_core::chat_stream`, with its own error. The model crate keeps a wrapper that maps its errors to the provider's. | the assembler's tests, moved with it; `a_streams_errors_are_the_providers` |
| Egress | After the scrub, the proxy reads every credentialed answer as the agent reads it. A stream (told by its body, whatever its `Content-Type`) is put back together by the shared assembler; anything else is parsed as JSON. Every string and key is decoded and scanned, and any string that is itself JSON (a tool call's arguments, which the agent parses again) is read again. A stream that fails on an error sent mid-stream is scanned for that error's words, which become the agent's failure reason. A hit refuses the answer: no run of its bytes holds the credential to mask. | `a_credential_the_agent_would_put_back_together_never_reaches_the_cell`, `a_split_echo_from_a_local_server_is_refused`, and the scrub tests below |
| Model | A hosted call asks for a stream with usage; a local call streams only while bounded, as before. An error event sent mid-stream (`FailedMidStream`) is asked again among the same tries as a 5xx, unless its `code` is a 4xx. A 400 or 422 mid-stream is a request refused as written, and a 401 to 403 a key refused, as when the status comes at once. | `a_hosted_call_streams_and_an_unbounded_local_one_is_sent_whole`, `an_error_sent_mid_stream_is_asked_again_unless_it_refused`, `a_refusal_sent_mid_stream_keeps_its_class` |
| Model | A server that refuses a streamed request (400 or 422) is asked again without the stream, once. The stream is turned off for the provider only when that answer comes back; refused again, the refusal was of something else, and the next request still streams. With thinking just turned off, a 400 or 422 mid-stream leaves thinking on, as the same refusal sent at once does; any other mid-stream failure leaves thinking off. | `a_request_refused_with_and_without_a_stream_leaves_the_stream_on`, `a_refusal_mid_stream_of_thinking_off_leaves_thinking_on`, `a_failure_mid_stream_of_thinking_off_leaves_thinking_off` |

The scrub's tests for the reply as the agent reads it: an echo split across events at every point; in JSON escapes; split around thinking and around another tool call; choices taken as the agent takes them (a second index 0 ignored, one without an index taken for index 0); a tool-call part joined to its call by id; a field the agent never reads; a tool call's arguments with the credential escaped once more, as a value and as a key, streamed and whole; an error sent mid-stream, by its message and by the whole error; the credential said twice in one reply; and replies the agent can't read.

## Review

Two fresh-context reviews, each before a gate.

The first found that the egress check kept a second parser of its own, which joined a stream's pieces in ways the agent's assembler doesn't: a second choice at index 0, a choice without an index, a tool-call part without one, and place keys that could collide. It also went by the answer's `Content-Type` where the agent goes by the body. All four let a split echo through. The fix moved the assembler into the core crate so both sides run the same code. The review also found that a hosted 400 turned streaming off for good, which is now conditional on the unstreamed answer.

The second found two more ways the agent could read the credential whole:
- an error sent mid-stream, whose decoded words become the run's failure reason;
- a tool call's arguments, which the agent parses a second time.

Both are fixed and tested. It also found that mid-stream refusals lost their failure class, and that a mid-stream rate limit turned thinking back on. Both are fixed. The docs that had overclaimed now say what the check covers: one reply at a time.

## The gate

In the sandbox (WSL2, real cells), on tree `a0de40c0`, the pull request's code. The only change after it is this file.

- **Pre-flight:** fmt; clippy with `-D warnings` on 1.98.1 and the 1.85.0 MSRV, every target; the protocol schema; `hatchling-dev audit`; the core (304), egress (172), model (74), agent model, local model, egress and loop (37), and broker (2,202 and the 6 egress session tests) tests.
- **Workspace tests:** 5,077 passed, 0 failed.
- **Hand-breaks, all 27 caught:**
  - the reply as the agent reads it: the proxy never checking; no body read as a stream; a whole reply not read; an error sent mid-stream saying nothing; only an array's first string looked at; an object's fields, or its keys, not looked at; JSON inside a string not read again; a string not looked at;
  - the assembler: a status sent as text not read; any code taken as a status; a mid-stream error made a bad response, there or in the provider's mapping;
  - the bounds: a hosted stream given the local bound, a local one the hosted bound, the link holding an answer to the local bound;
  - the provider: a hosted call sent whole; an unbounded local call streamed; a mid-stream error not asked again, a refusal asked again, its tries not counted; a refusal mid-stream with thinking off taken as a failure, a rate limit as a refusal; one refusal turning the stream off for good; an answer sent whole leaving it on; a refusal or a key refused mid-stream said as a model failure.
- **Mutants on the diff, kill floor 1.0:**
  - egress, against its own tests and the agent's: 22 tested, 16 caught, 6 unviable;
  - the model, against its own tests and the agent's: 31 tested, 28 caught, 3 unviable;
  - core, against its own tests, the model's and egress's: 38 tested, 37 caught, 1 unviable;
  - the broker, against its library and its egress session tests: 1 tested, unviable.
  - 0 missed, 0 timeouts.

The gate's first round missed three mutants, each `|` made `^` in the scan: a reply that said the credential twice would have passed. A test now says it twice.

## Left as known

- **Across replies.** An upstream that splits the credential across two replies, each said whole to the agent, is beyond a check of one reply.
- **Inside the cell.** Code in the cell can join the raw reply's pieces some other way; the cell is given the reply.
- **The harness relay** passes a vendor's answer on as it streams, scrubbed for the key's bytes only.
- **Memory.** The check parses up to 16 MiB of a hostile upstream's JSON, which can take a few hundred MiB in the authority while it is read. The upstream is the service the operator gave the credential to.
- **A hosted 400 costs two calls** each time it happens: one streamed, one sent whole.
- **The rest of the work order:** the five-runs-each-way comparison of streamed and unstreamed counts comes before WO-064 closes.
