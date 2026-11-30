# WO-060: The model trace: what each run's model saw and said, sealed and the owner's

**Status:** QUEUED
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
- **Repeated parts kept once:** the system prompt and the tool definitions are stored once per run, by digest, and each call refers to them.
- **Bounded:**
  - a run's trace is at most 8 MiB, and a call past that is noted, not kept;
  - the store keeps the last 7 days or 200 runs, whichever is less, and drops the oldest first;
  - the operator may set both lower, or turn the trace off (`HATCHLING_TRACE`).
  - deleting a conversation deletes its runs' traces.
- **Read by the owner alone,** through a local API op on `manage_runs` (or a new action), behind the owner's grant:
  - `trace` lists a run's calls;
  - `call` gives one call's request and reply, paged within the 64 KiB frame;
  - `export` writes a run's trace to a file the owner chooses, for the harness and for #813's replays.
- **Never read by a cell.** No session op reads the trace, and the store's directory is the broker's alone, like the vault's.
- **The app:** a run's evidence view gains "What the model saw". Each turn shows what was sent new since the last turn, the reply (thinking shown apart from the answer), and the tool calls with their results.
- **Docs:** `docs/local-api.md`, `docs/session-protocol.md` if a type changes, the trust-boundary doc's list of what the broker stores, and a short page on reading a trace.

**Not in scope:**

- Replaying a run (#813): this keeps what a replay needs.
- Judging a trace with a model: a trace is for the owner, the harness and code checks.
- Streaming (#872's slice 3): a streamed call is kept whole once it ends.
- Traces of the browser or the Room's own processes: only model calls.
- Sending a trace anywhere: export writes a local file the owner chooses.

## Acceptance criteria

- [ ] A chat run's trace lists every model call it made, in order. Each has its request and reply as forwarded, its status, its times and its position. The calls match the run summary's `model_calls` and `thinking_off`.
- [ ] The trace is sealed at rest: its files can't be read without the vault's key. A test shows a known phrase from a request is absent from the raw files.
- [ ] No cell can read a trace: no session op returns one, and a cell's request for one is refused. The store's directory is the broker's alone, mode 0700.
- [ ] The local API's `trace`, `call` and `export` work for the owner, and are refused without the owner's grant.
- [ ] Bounds hold: a run past 8 MiB keeps what fits and notes what was dropped, the store drops the oldest runs past its limits, and `HATCHLING_TRACE=off` keeps nothing.
- [ ] Deleting a conversation deletes its runs' traces.
- [ ] The system prompt and tool definitions are kept once per run, and each call that used them refers to them.
- [ ] The app's "What the model saw" shows a run's turns from a real trace on the side install.
- [ ] Reproducing the 37 × 41 loop with the harness and reading its trace says why the model ran the command again, recorded in the evidence.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`.
- [ ] `cd frontend && npm ci && npm run check`.
- [ ] Wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed.
- [ ] **The security fix rules** (CONTRIBUTING.md#security-fixes): the attack named (a cell reading another run's trace, or a stranger reading the store's files), each defense hand-broken, and its boundary proven.
- [ ] Docs that describe the changed behavior are updated in the same change.

## Evidence

Filled in at close.

## Notes

- **Why the broker, not the agent:** the agent runs in an untrusted cell, and what it says it sent is its own word. The broker forwarded the bytes, so its record is what the model actually saw, which is the point of a trace.
- **Why sealed:** a trace holds everything the owner said to the agent and every tool result. That's the same as the conversation store and the model's server already hold, but more of it, so it's kept the same way.
- **Order:** the store and the API first (the harness can read a trace before the app shows one), then the app's view.
- **What it unlocks:** #885 and #886 tuned from what the model actually did, #813's replays, and WO-045's harness checks on whole transcripts.
