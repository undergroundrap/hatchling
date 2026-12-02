# WO-062: The memory map: what's kept, where it came from, and what a run can see

**Status:** CLOSED
**Area:** `crates/hatchling-memory` (recall stats), `crates/hatchling-broker` (`memory_ops`, `memory_keep`, `memory_sealed`, the memory loop), `crates/hatchling-core` (local API types), `frontend/` (the Memory page)
**Issue:** [#891](https://github.com/undergroundrap/hatchling/issues/891)
**Trust boundary:** yes <!-- a new sealed record of when each memory was given to a run, and a local API op that reads it -->

## Problem

The owner can't see how big their memory is, where it came from, or how much of it the agent can actually use.

A run's recall is bounded whatever the store holds. The index holds at most 6 KiB (`MAX_INDEX_BYTES`) and whole items at most 12 KiB (`MAX_FULL_BYTES`), ranked by what the run is for, with `memory_search` and `memory_read` for the rest (`memory_ops.rs`). So memory never takes over the context. The failure is quality, and nothing shows it:

- **Crowded out.** With a large store the index shows only the top-ranked items, so a relevant memory can be ranked out silently.
- **Stale and contradictory facts** accumulate.
- **Untidied.** The memory loop merges at most 4 and checks at most 3 a run (`memory_loop.rs`), against up to 20 memories kept automatically a day.
- **Too big for the MEMORY file,** past its editor's limits (48 KiB, 500 items; `memory_document.rs`).

Nothing records when a memory was last given to a run, so there's no telling what's used from what's dead weight. The owner asked for a view like a full-drive map (WizTree, Task Manager): how much there is, what it came from, what's used. They also asked that the agent's suggestions come from the same data, not a guess.

## Scope

**In scope:**

- **Recall stats, kept by the broker.** For each memory item, when it was last given to a run and how many times. It counts in the index, whole, or found by `memory_search` / `memory_read`. It's written by the broker in `recall_budgeted`, where every recall path passes. It's kept sealed beside the memory store in one record by item (item ids are unique across scopes), under the vault's key, and never given to a run (`shareable()` stays as it is).
- **The loop as a source.** A memory the memory loop keeps, or that the owner approves from its card, says so from now on: its record's run is marked `loop:` (`memory_keep::LOOP_RUN`), shown as `from` `loop`. Today the loop's keeps can't be told from a scheduled run's (both `run`, no `chat`). Earlier ones stay as they were.
- **`manage_memory`'s `usage` op** (UI schema v28), the owner's alone like the rest of `manage_memory`. It answers with:
  - **By source** (each chat, scheduled runs, the memory loop, the owner's own edits, approvals, not recorded): count and bytes.
  - **By scope** (the owner's `user` memory, the `project` namespace): count, bytes, last recalled, last changed.
  - **What a run can see:** how many of the items fit the recall index's budget as entries, and how many whole. A plain share follows from it ("about a third").
  - **Recall:** how many items were never given to a run, or not in the last 90 days.
  - **Against the MEMORY file's limits:** its size and item count.
- **The memory map on the Memory page**, between the loop report and the list:
  - **A usage bar** split by source, each part labeled in words and numbers, never by colour alone.
  - **A row per scope:** count, size, last recalled, last changed, and how much of it a run can see.
  - **One plain sentence on health,** from the same numbers: "Hatchling can show the agent about a third of your memory at once. 40 memories haven't been used since August."
- **A tidy, proposed and never done alone.** Past a threshold (the store over three times what recall can show), the memory loop proposes one card listing candidates, each with **Keep** or **Forget**:
  - memories not given to a run in 90 days;
  - memories past their check date;
  - duplicates past the loop's per-run merge cap.
  Forgetting stays the owner's alone: the loop never removes a memory, and a card's Forget is the owner's click.
- **Docs:** `docs/local-api.md`, `docs/storage.md` (the recall stats), the trust-boundary doc's list of what the broker stores, and a short section on reading the map.

**Not in scope:**

- **Scoped memory** for chats, spaces, projects or connector chats ([#735](https://github.com/undergroundrap/hatchling/issues/735)'s design). The map shows the scopes the store has today, and is built to take more.
- **Steering bulk material to the Library** instead of memory: an agent-prompt change, its own issue.
- **Changing what a run is given.** The recall budgets stay as they are.

## Acceptance criteria

- [x] Each time a run is given a memory, in the index, whole, or by search or read, the broker records when, and how often, sealed. A run is never given these stats. *`memory_ops::recall_budgeted` notes what it gave, sealed in `Store::MEMORY`; `only_the_owners_map_reads_the_record` ([evidence](../evidence/wo062-recall-stats.md)).*
- [x] A memory the loop keeps or merges says so, and the map counts it as the loop's. *The `loop:` run marker, read back as from `loop`; `the_map_counts_whats_kept_by_where_it_came_from`.*
- [x] `manage_memory` `usage` answers the owner with counts and bytes by source and by scope, how much a run can see, recall ages, and the MEMORY file's size against its limits. It's refused without the owner's grant. *UI v28 ([evidence](../evidence/wo062-recall-stats.md)); how much a run can see counts each memory it's given once, whole or in its index (#914).*
- [x] The Memory page shows the map: the bar by source, labeled in words; a row per scope; and the health sentence, matching `usage` on the side install. *Seen on the side install and at 375 px ([evidence](../evidence/wo062-memory-map-page.md)).*
- [x] Past the threshold, the loop proposes one tidy card from the recall stats. Nothing is forgotten without the owner's Forget, and a Keep keeps it off the next card. *`memory_tidy`, `manage_review` `tidy` (v29); in a real cell, a loop run over 400 memories puts one card of 20 on the owner's review; 26 hand-breaks ([evidence](../evidence/wo062-tidy.md)).*
- [x] Measured on the side install with a store of a few hundred memories: what `usage` reports matches what the store holds, and a run's recall time with recall stats being written is within 10% of without. *Measured in the sandbox instead, timing the recall code on the real sealed store: 300 memories, `usage` matched, and recall was 1.4% (index) and 2.4% (query) slower with the record, both orders ([evidence](../evidence/wo062-tidy.md#recall-with-the-record-measured)).*

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`). *The sandbox pre-flight on both toolchains, and CI's `gate (1.98.1)` and `gate (1.85.0)` on each pull request.*
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2). *The sandbox gate, WSL2.*
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`. *`cargo mutants --in-diff` on each slice, none missed; the seat's with its real-cell tests. Slice 3: 86 mutants, 69 caught, 15 unviable, 1 timeout (an endless loop), the seat's one caught by its cell tests ([evidence](../evidence/wo062-tidy.md#the-gate)).*
- [x] `cd frontend && npm ci && npm run check`. *710 unit tests, 314 live-adapter tests at 100% lines, branches and functions, 16 operator tests.*
- [x] Wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed. *v28 (slice 1), v29 (slice 3).*
- [x] **The security fix rules** (CONTRIBUTING.md#security-fixes): the attacks below named, each defense hand-broken, and its boundary proven. *The threat model below; 9 breaks in slice 1, 26 in slice 3, each caught.*
- [x] Docs that describe the changed behavior are updated in the same change. *`docs/memory-map.md`, `docs/local-api.md`, `docs/arch/trust-boundary.md`, `docs/arch/protocol.md`.*

## Evidence

- Slice 1, recall stats and `usage`: [wo062-recall-stats.md](../evidence/wo062-recall-stats.md).
- Slice 2, the map on the Memory page, seen on the side install: [wo062-memory-map-page.md](../evidence/wo062-memory-map-page.md).
- Slice 3, the tidy card, #914, and recall measured with the record: [wo062-tidy.md](../evidence/wo062-tidy.md).

## Notes

- **Why stats in the broker:** a run is a fresh cell, and what it says it read is its own word. The broker gives the items, so its count is what was actually given.
- **Why a separate sealed record:** writing the memory item itself on every recall would rewrite sealed items constantly, and race the loop's own writes. One small record keeps recall cheap and the items untouched.
- **What it unlocks:** the tidy proposal, scoped memory measured before and after (#735), and WO-045's harness checks on recall quality.

## Threat model

| Attack | Defense |
| --- | --- |
| **A cell learns what else is in memory, or how the owner uses it,** from the stats. | The stats are never in a `MemoryOp` reply: `shareable()` and the recall reply are unchanged, and a test checks no session op returns them. They're read only through `manage_memory`, which is the owner's alone. |
| **Someone with the disk reads usage patterns.** | Sealed like the memory store, under the vault's key, bound to their store and name. |
| **A cell keeps a memory off the tidy card** by searching for it over and over. | It can only keep things. A tidy never forgets without the owner, and a run's looks are bounded (`MEMORY_LOOKS`). A memory kept alive this way is still on the map, with its source. |
| **The loop, or an injected run, forgets the owner's memories** through a tidy. | The loop only proposes. Forget is the owner's click on the card, applied by the broker for that one item, as Forget on the Memory page is today. |
| **Recall stats grow without bound.** | One entry per item that exists. An item that's forgotten is removed from them. |

## Slices

1. **Recall stats and `usage`.** The sealed record written in `recall_budgeted`, the loop marked as a source, the `usage` op at UI v28, tests reading it back.
2. **The map.** The Memory page's bar, scope rows and health sentence, from `usage`.
3. **The tidy.** The threshold, the card from the recall stats, and Keep or Forget on each.
