# WO-062, slice 1: recall stats and `usage`

Part of [#891](https://github.com/undergroundrap/hatchling/issues/891), [WO-062](../workorders/workorder-062-memory-map.md).

## What it is

- **The recall record** (`memory_sealed::Recalls`): for each memory item, when it was last given to a run and how many times.
  - **Where it's written:** in `memory_ops::recall_budgeted`, where every recall passes (the index, items given whole, a search, a read), from what the broker gave.
  - **Where it's kept:** sealed in `Store::MEMORY` beside the items, under the same lock as the store's own writes. The value's name is a hash of `recalls`.
  - **Pruned when read** (`recalls_of`), so items no longer kept drop out of what's stored.
- **The loop as a source:** a memory the memory loop keeps, or proposes and the owner approves, records its run marked `loop:` (`memory_keep::LOOP_RUN`), listed with `from` `loop`. Earlier ones stay as they were.
- **`manage_memory` `usage`** (UI schema v28, `memory_usage.rs`):
  - what a run can recall, by source and by scope;
  - how many a run is shown at once, asked for nothing in particular (read from the store directly, so it isn't counted as a recall);
  - how many were never given to a run, and how many not in 90 days;
  - the MEMORY file against its 48 KiB and 500-item limits.

## The threat model, and what holds each defense

| Attack | Held by |
| --- | --- |
| A cell reads the record | `only_the_owners_map_reads_the_record`: only `memory_usage.rs` reads it in shipped code, `memory_ops.rs` only writes it, and the memory replies carry no recall times. Hand-break: another module reading it. |
| The disk reads usage patterns | Sealed in `Store::MEMORY`; `the_recall_record_has_a_name_of_its_own`. |
| The record grows without bound | `recalls_of` keeps only items that exist, and writes that back (`what_a_run_is_given_is_noted_and_ages`). Hand-break: a forgotten memory stays. |
| The loop's keeps pass as a scheduled run's | `the_map_counts_whats_kept_by_where_it_came_from`, `a_correction_or_a_keep_is_kept_by_the_loops_run_and_a_check_is_due_now`. Hand-breaks: the loop isn't a source; its keeps aren't marked. |

## Tests

- **`memory_usage_tests.rs`:**
  - `the_map_counts_whats_kept_by_where_it_came_from`: four memories from a chat, a scheduled run and the loop; by source, the most first; scopes; what's shown; the MEMORY file; an empty store.
  - `what_a_run_is_given_is_noted_and_ages`:
    - never recalled until a run's recall, through `recall_budgeted`;
    - idle past 90 days to the second, not at it;
    - pruned from the record.
  - `the_record_counts_each_time_and_keeps_the_latest`.
  - `only_the_owners_map_reads_the_record`.
  - `with_no_memory_the_map_is_off`.
- **`memory_sealed/tests.rs`:** `the_recall_record_has_a_name_of_its_own`.
- **The app** (`live-memory.test.mjs`): a memory from the loop says "Kept by the memory loop", whether kept automatically or approved. The live adapter stays at 100% coverage.

## The gate

On the sandbox (WSL2, `HATCHLING_REQUIRE_CELL=1`), after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,983 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 9 caught:**
  - a run's recall notes nothing;
  - the latest time isn't kept;
  - how often isn't counted;
  - a forgotten memory stays in the record;
  - the loop isn't a source;
  - the loop's keeps aren't marked;
  - a never-given memory isn't counted;
  - nothing is ever idle;
  - another module reads the record.
- **Mutation** (`cargo mutants --in-diff`, the broker and core):
  - **First pass:** 50 mutants, 4 missed:
    - the record's name (2), now pinned;
    - the prune's write-back, now read back;
    - the 90-day boundary, now tested to the second.
  - **Re-run:** 50 mutants, 37 caught, 13 unviable, 0 missed.
- **The frontend:** `npm run check` green: 702 unit tests, and 310 live-adapter tests at 100% lines, branches and functions. The schema and generated types were regenerated for v28.
