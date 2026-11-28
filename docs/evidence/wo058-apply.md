# WO-058 slice 2: apply

Part of [#782](https://github.com/undergroundrap/hatchling/issues/782), [WO-058](../workorders/workorder-058-memory-loop.md). Builds on slices 1a, 1b-i and 1b-ii ([wo058-claims.md](wo058-claims.md), [wo058-seat-command.md](wo058-seat-command.md), [wo058-seat-launch.md](wo058-seat-launch.md)).

## What it is

The memory loop's judged claims change the owner's memory (`hatchling_broker::memory_apply::apply`). It's one serial pass in the broker, in the order the rule judged them: merges, corrections, keeps, checks.

- **Each target is rechecked first.** A memory a claim changes must still have the snapshot's fingerprint: its words, tags and record. One that changed since, or was retired, is skipped and counted `stale`: nothing is written for that claim.
- **A merge** keeps one duplicate's own words. Each other duplicate is retired, tagged `superseded` in place of the recall tag and never removed, keeping the tag that says the owner approved it from before records. The kept one's record names them (`KeptRecord::merged`), so the owner can see what it replaced. A memory from before records can't be the one kept: nothing would say what it replaced.
- **A correction** is kept automatically, its record naming the loop's run and no chat, and the memory it corrects is retired, as WO-057's corrections are (`memory_keep::keep_as`). It names the memory it corrects by the store's own id. Slice 1a's rule named it by its listed id (`user/<id>`), which the store can't read: fixed here, before anything applied it.
- **A keep** is kept automatically, its record naming the loop's run. Words already kept keep nothing.
- **What waits** goes to the owner's Memory page, asked by the loop's run, as a run's own proposal that read from outside does (`memory_keep::wait_for_review`). The same words waiting already are asked once.
- **A check** sets the memory's day to check it to yesterday, so it's due now: the owner is asked "Is this still so?" (WO-048). Nothing else changes.
- **With Ask me** (WO-057), the loop changes nothing on its own. Each correction and keep waits on the owner's Memory page, and a merge is held, counted (`held`), since there's no card for a merge yet. A check still applies: it only asks. Found reviewing this slice for gaps, before it reached main: the rule took no account of the owner's choice.
- **Only the owner's own memory.** A claim on a memory in a project's scope fails: the loop writes only to the owner's user scope.
- **What can't be written fails, counted:** no store, a full queue, a target with no record, or another scope.

### The loop's state

One entry in the schedule store, sealed under its key (`memory_apply::LoopState`), never text:

- **The last exchange the loop read.** The next run reads only what came after (`memory_apply::unread`). If the conversation's numbers start again below it, as a cleared store's do, everything is read.
- **When its last run ended, and what it did:** merged, corrected, kept, asked, waiting, held, dropped, stale and failed. Slice 3's report on the Memory page reads these.

A run that fails or is stopped keeps nothing, so its exchanges are read again next time, as is a run that wrote nothing because its writes failed. A run that wrote anything isn't read again, so nothing is written twice. The broker's log says each run's counts.

### The record

`KeptRecord` gains `merged`: the memories merged into it, left out when there are none. Older records read as merging nothing. **Breaking for `hatchling-memory`**, as the changelog says.

## The independent review

Before this slice's pull request, a reviewer with fresh context, who hadn't written it, went through it against the edge review in `docs/testing-patterns.md` (#808). It found six problems and two smaller ones, all fixed here:

- **A merge could retire memories that weren't duplicates.**
  - Nothing compared their words, and a merge needs no quote of the owner.
  - A merge now retires only a memory whose words the kept one already says: the content terms of each are a subset of the kept one's, ignoring the words every memory shares (`terms`).
  - The owner's words are kept when any duplicate is theirs.
  - At most 4 merges a run.
- **A correction from a conversation that read from outside was kept automatically.** It waits for the owner now, as a keep does.
- **A memory the owner approved could stand in for their message.** A keep or a correction must quote a message (`message:` handle) whose origin is the owner's. A memory isn't something they said since.
- **Taint was read when the run ended.** A new conversation started while the seat read a tainted one made its keeps look clean. It's read at the start and at the end now, and either taints.
- **A run whose every write failed marked its window read.** The window is read again now when the run wrote nothing and a write failed. A run that wrote anything isn't read again, so nothing is written twice.
- **A stale claim held the window, and the run often made the claim stale itself.** For example, a merge and then a check of the same memory. Reread, the window's other claims would be written twice. A stale claim no longer holds the window: what changed its target meanwhile was the owner's or a chat's, and it wins.
- **Smaller:**
  - a run stopped after its cell answered still applied: it applies nothing now;
  - a corrupt loop state stopped the loop for good: it starts over now, and the state is written whole at the run's end.
- **Checks:** at most 3 a run (part of #800).

## Tests

- **`hatchling-memory`:** a full record, `merged` included, reads back as written.
- **`hatchling-broker`, `memory_apply_tests.rs`,** on a real store:
  - a merge keeps one duplicate's words, retires the other (still held, tagged `superseded`, not recalled), and the kept one names it;
  - a target that changed after the snapshot is skipped as stale, for a merge and a check alike, and nothing changes;
  - a correction, a keep and a check together:
    - the correction and the keep are kept automatically by the loop's run, with no chat;
    - the corrected memory is retired, and its replacement names it;
    - the check is due today;
  - what waits goes to the owner's page, and a keep citing only the agent's words is dropped and writes nothing;
  - with no store, every write fails and drops stay drops;
  - the loop reads only what's new, all of it when the numbers start again, and nothing when nothing is new;
  - the loop's state is kept sealed under its key, and there's none without a schedule store;
  - with Ask me, a keep and a correction wait, a merge is held, a check asks, and nothing is kept, corrected or merged;
  - with no schedule store, a keep fails, counted, and nothing is kept;
  - a run is read again only when it wrote nothing and a write failed: never after a stale claim, or after a run that wrote.
- **`memory_loop_tests.rs`:**
  - a merge retires only what the kept memory still says, never the owner's words for the agent's;
  - a correction from a tainted conversation waits, and a kept one spends one of the day's keeps;
  - a keep quoting a memory the owner approved isn't their message;
  - one run merges at most 4 and asks at most 3.
- **`memory_loop_tests.rs`,** besides the above: a correction names its target by the store's own id.
- **End to end, in a real cell** (`tests/schedule_run.rs`), with a memory store. The fixture stands in for the agent's seat.
  - The first run keeps what the owner said: one kept.
  - The second run reads nothing new, so the fixture finds nothing the owner said, and nothing changes.
  - A stopped seat and a failing one do nothing.
  - A seat stopped after its cell answered, before the broker read it, applies nothing.
  - A new conversation started while the seat reads a tainted one leaves its keep waiting for the owner.

## The gate

On the sandbox, at the tree under test, after a pre-flight on the same tree (fmt, clippy on both toolchains, the changed crates' tests and the run cell tests):

- `cargo build --workspace`, `cargo fmt --check`, and clippy with `-D warnings` on 1.98.1 and 1.85.0: clean.
- The whole workspace's tests: 4816 passed, 0 failed, with `HATCHLING_REQUIRE_CELL=1`. `hatchling-dev audit`: all checks passed.
- **Hand-breaks**, each caught by these tests:
  - a target that changed written;
  - a merge retiring nothing;
  - a check not due;
  - the loop rereading what it read;
  - a failed run never read again;
  - with Ask me, a keep kept;
  - a merge retiring words the kept one doesn't say;
  - a merge retiring the owner's words;
  - a tainted correction applied;
  - a correction spending none of the day's;
  - a run capping nothing;
  - a memory standing in for the owner's message;
  - a stopped run applying;
  - taint read only at the end;
  - the loop forgetting what it read.

  A break that didn't compile would have been reported as such, never as caught.
- **Mutation** on the slice's changed lines, the broker's with its run cell tests (`--lib --test schedule_run`):
  - `hatchling-core`: 2 mutants, 2 caught;
  - `hatchling-memory`: 1, none missed;
  - `hatchling-broker`: 123 mutants, 100 caught, 23 unviable, none missed or timed out.
- **Found on the way, each fixed before this record:**
  - An earlier gate missed 2 mutants: nothing failed a write partway through apply. The test with no schedule store does now.
  - The six problems and two smaller ones the independent review found.
  - A run cell fixture that slept: the cell's filter has no `nanosleep`, so it spins on the clock.

## Not here

The owner's report, each changed memory's label, a waiting item's `stale` and the loop's switch are slice 3 (UI schema v20). The tokens each run spent join its gate record with the report. The real-model trial on the demo is slice 4.
