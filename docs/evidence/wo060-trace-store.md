# WO-060, slice 1: the trace store and the recorder

Part of [#892](https://github.com/undergroundrap/hatchling/issues/892), [WO-060](../workorders/workorder-060-the-model-trace.md).

## What it is

- **`run_trace::Recorder`:** each model call a session's egress relay forwards, in order. That's the request body as it left the cell, the reply body as it came back, the status (none when no reply came) and the times.
  - Bodies are kept while each is within 1 MiB, the egress proxy's own bound both ways, and the run's within 8 MiB.
  - A call past either is noted with its sizes, without its bodies.
- **The hook:** `handle_egress_op`, right after `proxy.forward`, on model calls only (`usage::is_model_call`), answered or not. The relay's signature is unchanged: the recorder rides on the session's `Trail`.
- **`trace_store::TraceStore`:** `Store::TRACE`, sealed under the vault's key through `sealed_blobs`, at `<scheduler dir>.trace`.
  - **Contents:** a run's head (cell, chat, start, calls), its bodies, and an index of runs.
  - **Bounds:** the last 7 days or 200 runs, the oldest pruned first, each time a run is kept.
  - **Forgetting:** `forget_chat_before` forgets a chat's earlier runs.
- **Kept at the session's end** (`serve::keep_trace`), like the run record. A store that fails is logged, and the run's answer stands.
- **A new conversation** forgets the traces of the main chat's runs from before it.
- **Every reset level** clears traces, as it clears the conversation (`backup::part_of`).
- **Backups** leave them out (`backup::backed_up`), and a restore clears them.
- **`HATCHLING_TRACE`:** `on` by default, or `off`. Run sessions carry the trace path, as they carry `usage`.

## The threat model, and what holds each defense

| Attack | Held by |
| --- | --- |
| A cell reads a trace | `only_the_sessions_end_and_the_owners_api_reach_the_store`: only the session's end (which only keeps) and the owner's API name the store. Hand-break: another module naming it fails the test. |
| Disk access reads conversations from traces | `a_trace_is_sealed_at_rest`: a phrase from a request and reply is in no file under the store's root. |
| A secret ends up in a trace | By construction: only bodies the broker forwarded, after the agent's redaction and the proxy's scrub, and no headers, so the swapped-in credential is never there. |
| A run fills the disk | `past_the_bound_a_call_is_noted_but_its_bodies_are_not_kept`, `a_body_over_its_bound_is_noted_but_not_kept`, `runs_older_than_seven_days_are_pruned`, `past_the_most_runs_the_oldest_are_pruned`, `a_call_past_the_bound_has_no_bodies` |
| A deleted conversation lives on in traces | `a_new_conversation_forgets_its_chats_earlier_runs` (other chats and background runs stay), `a_backup_leaves_out_the_traces_that_every_reset_clears` |

## Tests

- **`run_trace.rs`:**
  - each call is noted in order, with what came back;
  - past the run's bound, and over a body's bound, a call is noted but its bodies aren't kept;
  - a body's bound is the proxy's.
- **`trace_store_tests.rs`:**
  - a run is kept whole and read back;
  - it's sealed at rest;
  - age and count pruning;
  - a new conversation forgets its chat's earlier runs;
  - a call past the bound has no bodies;
  - tracing off means no store;
  - the store is reached only from the session's end and the owner's API.
- **`serve.rs`:**
  - **`the_relay_traces_its_model_calls`**, through the real relay with a model server and a dead port: the answered call is traced with its bodies, the unanswered one without a reply, other egress isn't traced, and an untraced session keeps nothing.
  - **`a_sessions_trace_is_kept_as_it_ends`:** kept with its chat; nothing kept with tracing off, no store, or no model call; taken once.
- **`config.rs`:** the store sits beside the scheduler's, is off with `off`, refuses other values, and doesn't exist with scheduling off.
- **`run_launcher.rs`:** a run session carries the trace path.
- **`backup.rs`:** backups leave traces out, and every reset clears them.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,941 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 13 caught**, each an attack or a promise undone:
  - the run's bound;
  - a body's bound;
  - age pruning;
  - count pruning;
  - forgetting other chats and background runs;
  - traces in backups;
  - a reset leaving traces;
  - an untraced session tracing;
  - other egress traced;
  - `HATCHLING_TRACE=off` still tracing;
  - runs not traced;
  - the session's end keeping nothing;
  - another module reaching the store.
- **Mutation on the changed lines:** 117 mutants: 87 caught, 21 unviable, **9 missed**, each a real gap, now closed:
  - the 7-day bound's arithmetic (3): `the_stores_bounds_are_seven_days_and_200_runs`;
  - `TraceStore`'s debug print: `the_store_shows_its_root_and_never_its_keys`;
  - the index's name and a failure's words (4): `its_names_are_hashes_and_its_failures_say_what_failed`;
  - `make_backup` doing nothing, a gap older than this change, with nothing making a whole backup: `a_backup_made_holds_the_conversation_and_not_the_traces` makes one from a configured broker and reads it back. The conversation is in it, the traces aren't.
- **Re-run on `trace_store.rs` and `backup.rs`:** 58 mutants, 50 caught, 8 unviable, none missed.
