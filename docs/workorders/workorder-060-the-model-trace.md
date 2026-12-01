# WO-060: The model trace: what each run's model saw and said, sealed and the owner's

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (the egress relay, a trace store), `crates/hatchling-core` (local API types), `frontend/` (a run's evidence view)
**Issue:** [#892](https://github.com/undergroundrap/hatchling/issues/892)
**Trust boundary:** yes <!-- a new store of everything a run's model saw, and a local API op that reads it -->

## Problem

When a run goes wrong, nothing shows what its model saw and said, turn by turn. Activity keeps counts (the run summary). The run record (WO-053) keeps what the run did outside itself, and its last result up to 4 KiB. Neither keeps the requests the broker forwarded to the model or the replies it got back.

On 2026-11-30 the measurement harness asked gemma4:12b to compute 37 × 41 in its computer. Once in three, it ran the same `python3` command 12 times over 18 model calls before answering, against 2 or 3 runs otherwise. Why can't be told: the turns are gone.

This has three costs:

- **Diagnosis.** A loop, a wrong tool argument, or a misread result can only be guessed at.
- **Improvement.** Tuning a tool's description (#885), sending reasoning back (#886), or a prompt change (#884) can be measured by the harness, but not explained.
- **Trust.** The owner can't check what their agent was actually told.

Published agent guidance puts reading transcripts first. Anthropic's write-up on agent evals found grading bugs only by reading them, and a score went from 42% to 95% once they were fixed.

The broker already relays every model request and reply (it measures their parts for WO-056, `prompt_parts.rs`), so it can keep them. A cell never could, and never should.

## Scope

**In scope:**

- **A trace store in the broker,** sealed with the vault's key, as the conversation store is (WO-026). For each model call of a run, in order, it keeps:
  - the request body the broker forwarded;
  - the reply body it got back;
  - the HTTP status, and when the call started and ended;
  - the run's cell id, its chat, and the call's position.
- **Kept as forwarded:** the bodies are what already left the cell, after the agent's redaction. The trace never holds more than the model's server was sent.
- **Repeated parts kept once:** what a request repeats of the one before it (the system prompt, the conversation so far, the tool definitions) is stored once, and each call refers to the earlier request it shares it with.
- **Bounded:**
  - a run's trace is at most 8 MiB, and a call past that is noted, not kept;
  - the store keeps the last 7 days or 200 runs, whichever is less, and drops the oldest first;
  - the operator may set both lower, or turn the trace off (`HATCHLING_TRACE`).
  - deleting a conversation deletes its runs' traces.
- **Read by the owner alone,** through a local API op on `manage_runs` (or a new action), behind the owner's grant:
  - `trace` lists a run's calls;
  - `call` gives one call's request and reply, paged within the 64 KiB frame;
  - `list` answers the recent runs. A client that wants a run's whole trace, such as the harness or #813's replays, reads it with `trace` and `call` and writes its own file: the broker never writes to a path a caller names.
- **Never read by a cell.** No session op reads the trace, and the store's directory is the broker's alone, like the vault's.
- **The app:** a run's evidence view gains "What the model saw". Each turn shows what was sent new since the last turn, the reply (thinking shown apart from the answer), and the tool calls with their results.
- **Docs:** `docs/local-api.md`, `docs/session-protocol.md` if a type changes, the trust-boundary doc's list of what the broker stores, and a short page on reading a trace.

**Not in scope:**

- Replaying a run (#813): this keeps what a replay needs.
- Judging a trace with a model: a trace is for the owner, the harness and code checks.
- Streaming (#872's slice 3): a streamed call is kept whole once it ends.
- Traces of the browser or the Room's own processes: only model calls.
- Sending a trace anywhere: the broker only answers the owner's own client.

## Acceptance criteria

- [x] A chat run's trace lists every model call it made, in order. Each has its request and reply as forwarded, its status, its times and its position. The calls match the run summary's `model_calls` and `thinking_off`. *`the_relay_traces_its_model_calls`, `a_runs_trace_matches_its_summarys_calls_and_thinking_off`; 24 real runs on the side install, each trace's calls equal to its summary's ([slice 2](../evidence/wo060-runs-api.md), [slice 4](../evidence/wo060-what-the-model-saw.md)).*
- [x] The trace is sealed at rest: its files can't be read without the vault's key. A test shows a known phrase from a request is absent from the raw files. *`a_trace_is_sealed_at_rest` ([slice 1](../evidence/wo060-trace-store.md)).*
- [x] No cell can read a trace: no session op returns one, and a cell's request for one is refused. The store's directory is the broker's alone, mode 0700. *No session op names the store, so a cell has none to ask with: `only_the_sessions_end_and_the_owners_api_reach_the_store`, hand-broken in slices 1 and 2. `the_stores_directory_is_the_brokers_alone` ([slice 4](../evidence/wo060-what-the-model-saw.md)).*
- [x] The local API's `list`, `trace` and `call` work for the owner, page a call within the 64 KiB frame, and are refused without the owner's grant. *`the_runs_traces_are_the_owners_alone`, `a_part_fits_a_frame`, `a_page_of_calls_fits_a_frame` ([slice 2](../evidence/wo060-runs-api.md)).*
- [x] Bounds hold: a run past 8 MiB keeps what fits and notes what was dropped, the store drops the oldest runs past its limits, and `HATCHLING_TRACE=off` keeps nothing. *Slice 1's bound, pruning and off tests, each hand-broken ([slice 1](../evidence/wo060-trace-store.md)).*
- [x] Deleting a conversation deletes its runs' traces. *`a_new_conversation_forgets_its_chats_earlier_runs`; every reset clears them, `a_backup_leaves_out_the_traces_that_every_reset_clears` ([slice 1](../evidence/wo060-trace-store.md)).*
- [x] What a request repeats of the one before it (the system prompt, the conversation so far, the tool definitions) is kept once, each call refers to the earlier request it shares it with, and every request reads back byte for byte. *`a_runs_requests_read_back_as_forwarded_from_what_each_adds`, `a_damaged_request_chain_is_refused`; 11–34% of the bytes on real traces ([slice 3](../evidence/wo060-shared-requests.md)).*
- [x] The app's "What the model saw" shows a run's turns from a real trace on the side install. *A 37 × 41 run's four calls, read in the app ([slice 4](../evidence/wo060-what-the-model-saw.md)).*
- [x] Reproducing the 37 × 41 loop with the harness and reading its trace says why the model ran the command again, recorded in the evidence. *It quoted its code, so Python printed nothing ([slice 2](../evidence/wo060-runs-api.md)); fixed by #901, measured over 10 runs ([slice 4](../evidence/wo060-what-the-model-saw.md)).*

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`). *CI's `gate (1.98.1)` and `gate (1.85.0)` on each slice's pull request (#900, #904, #907 and this one), and the sandbox pre-flight on both toolchains before each.*
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2). *Each slice's sandbox gate (WSL2), recorded in its evidence.*
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`. *`cargo mutants --in-diff` on each slice's diff: 0 missed after each slice's fixes, none excluded (slices 1–3). Slice 4 changes no shipped Rust.*
- [x] `cd frontend && npm ci && npm run check`. *Green in slices 2 and 4, and in CI.*
- [x] Wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed. *Slice 2 (UI v27).*
- [x] **The security fix rules** (CONTRIBUTING.md#security-fixes): the attack named (a cell reading another run's trace, or a stranger reading the store's files), each defense hand-broken, and its boundary proven. *The threat model above; 13, 10 and 8 hand-breaks caught in slices 1–3.*
- [x] Docs that describe the changed behavior are updated in the same change. *`docs/local-api.md`, `docs/storage.md`, `docs/arch/trust-boundary.md`, and `docs/model-trace.md` (reading a trace).*

## Evidence

- Slice 1, the store and the recorder: [wo060-trace-store.md](../evidence/wo060-trace-store.md).
- Slice 2, the owner's API, and the first real traces (the 37 × 41 loop's cause, and why slice 3 is worth doing): [wo060-runs-api.md](../evidence/wo060-runs-api.md).
- Slice 3, each request kept as what it doesn't share with the one before: [wo060-shared-requests.md](../evidence/wo060-shared-requests.md).
- Slice 4, the app's "What the model saw", seen on a real trace, and the 37 × 41 loop fixed and measured: [wo060-what-the-model-saw.md](../evidence/wo060-what-the-model-saw.md).


## Notes

- **Why the broker, not the agent:** the agent runs in an untrusted cell, and what it says it sent is its own word. The broker forwarded the bytes, so its record is what the model actually saw, which is the point of a trace.
- **Why sealed:** a trace holds everything the owner said to the agent and every tool result. That's the same as the conversation store and the model's server already hold, but more of it, so it's kept the same way.
- **Order:** the store and the API first (the harness can read a trace before the app shows one), then the app's view.
- **Why sharing, not digests (slice 3):** the work order first said the system prompt and the tool definitions, kept by digest. Slice 2's real traces showed consecutive requests share far more: the whole conversation so far as well. Keeping what each request doesn't share with the one before keeps all of it once, needs no reading of the request's JSON, and gives back the exact bytes forwarded, where a digest of re-serialized JSON wouldn't.
- **What it unlocks:** #885 and #886 tuned from what the model actually did, #813's replays, and WO-045's harness checks on whole transcripts.

## Threat model

Each defense names the attack it stops.

| Attack | Defense |
| --- | --- |
| **A cell reads a trace:** its own, another run's, or the owner's whole history, to learn what it shouldn't, or to exfiltrate it through a tool. | No `SessionRequest` reaches the store: it is read only from `api_ops`, on the API and UI sockets, which are the owner's alone by peer credentials and outside the cells' socket directory. A test asserts no session op names it. The store's directory is the broker's alone, `0700`, inside the broker's Landlock rules and outside every cell's. |
| **Someone with the disk reads the owner's conversations from the trace,** while Hatchling is off, from a backup, or from a stolen drive. | Sealed like the conversation store: `Store::TRACE` with its own key, wrapped under the vault's master key, XChaCha20 envelopes bound to store and entry name. Without the vault's key the files are noise. A test shows a known phrase from a request isn't in the raw files. |
| **A secret ends up in the trace.** | It holds only what already left the cell for the model's server: request bodies after the agent's redaction, and replies after the egress proxy's scrub of echoed credentials. No headers are kept, so the credential the proxy swaps in at the boundary is never in it. Bodies are as the broker forwarded them, capped at 1 MiB each way by the proxy. |
| **A run fills the disk through its trace** (a looping or injected agent making huge calls). | 8 MiB per run: a call past it is noted with its size, not kept. The store keeps the last 7 days or 200 runs, whichever is less, pruning the oldest first at each write. `HATCHLING_TRACE=off` keeps nothing. |
| **The owner deletes a conversation, and the agent's view of it lives on in traces.** | A new conversation forgets every trace of its chat's runs from before it, failed runs' included, since a trace names its chat and when it started. A reset at any level clears every trace, as it clears the conversation. A restore clears them and puts none back. |
| **The local API is used to read traces by a caller that isn't the owner.** | Owner-only: `Owned::Runs`, refused `not_granted` without the owner's grants, like `manage_memory`. Every call is audited without its contents. |
| **Export writes a trace somewhere it shouldn't.** | Export answers with the trace's bytes in pages to the owner's API client, which writes the file. The broker never writes to a path a caller names. |

## Design

- **Hook:** one place, `handle_egress_op` in `serve.rs`, at the match on what the proxy forwarded. It has the reassembled request body, the reply or the refusal, the status, and the time the call started (`now`) and ended. Only model calls are kept (`usage::is_model_call`: `POST` to `/chat/completions`, `/responses` or `/messages`). A call the broker refused before forwarding (a usage limit) never reached the model, so it isn't a trace entry, but it's noted as refused.
- **Recorder:** `run_trace::Recorder`, one per session beside its `Trail`, keyed by the session's cell id (`run-<hex>`). Subagents have sessions of their own and traces of their own, linked to their parent's run by the run record.
- **Store:** `trace_store.rs`, over `sealed_blobs` in `Store::TRACE`.
  - A run head: cell id, chat and conversation number, start time, byte total, calls dropped for size.
  - The list of calls: position, status, start and end, and the keys of its request and reply blobs.
  - (Slice 3) each kept request as the bytes it doesn't share with the last kept request's start and end, with a reference to that request (`run_trace::Shared`), and every 16th kept whole, so rebuilding any request reads at most 16. A request read back is rebuilt byte for byte, and one that doesn't rebuild to its forwarded size is refused. Slices 1 and 2 keep each request whole.
  - An index of runs (cell, conversation, start) for pruning and listing.
- **Configuration:** `HATCHLING_TRACE` (`on` by default, or `off`), declared like `HATCHLING_OUTPUT_GATE`. The store's directory sits beside the conversation store's, made `0700`. Since `scoped_config` gives runs a disabled scheduler config, the trace's directory is carried into run sessions as `usage` is, or runs wouldn't trace.
- **API:** `manage_runs`, owner-only, UI schema v27:
  - `list` answers the recent runs, the newest first: name (cell and start), chat, start, calls, bytes kept.
  - `trace` answers a page of one run's calls (`from`, at most 100): position, status, times, sizes, kept.
  - `call` answers one part of a call's request or reply (`side`, `part`), 32 KiB before base64, within the 64 KiB frame.
- **The app** (slice 4): a run's evidence view, "What the model saw".

## Slices

1. **The store and the recorder.** `Store::TRACE`, `trace_store`, `run_trace`, the hook, the setting, bounds, pruning, forgetting with a new conversation, clearing with every reset, out of backups. No API yet: tests read the store directly.
2. **The owner's API.** `manage_runs` (`list`; `trace`, a page of at most 100 calls; `call`, a body in 32 KiB parts, base64), UI v27, and the harness reading a trace from the side install.
3. **Repeated parts kept once.** Measured in slice 2: the system prompt and the tool definitions are 94–97% of a real trace (about 46.8 KB of each 48 KB call), so a run reaches the 8 MiB bound at about 170 calls. Each request is now kept as what it doesn't share with the one before, which also keeps the repeated conversation once, byte for byte: on the same traces, 11–34% of the bytes forwarded, falling as a run grows.
4. **The app's view**, and the 37 × 41 loop explained from a real trace.
