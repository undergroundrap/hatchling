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

A run that fails or is stopped keeps nothing, so its exchanges are read again next time. The broker's log says each run's counts.

### The record

`KeptRecord` gains `merged`: the memories merged into it, left out when there are none. Older records read as merging nothing. **Breaking for `hatchling-memory`**, as the changelog says.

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
  - with Ask me, a keep and a correction wait, a merge is held, a check asks, and nothing is kept, corrected or merged.
- **`memory_loop_tests.rs`:** a correction names its target by the store's own id.
- **End to end, in a real cell** (`tests/schedule_run.rs`), with a memory store. The fixture stands in for the agent's seat.
  - The first run keeps what the owner said: one kept.
  - The second run reads nothing new, so the fixture finds nothing the owner said, and nothing changes.
  - A stopped seat and a failing one do nothing.

## The gate

GATE-RESULTS

## Not here

The owner's report, each changed memory's label, a waiting item's `stale` and the loop's switch are slice 3 (UI schema v20). The tokens each run spent join its gate record with the report. The real-model trial on the demo is slice 4.
