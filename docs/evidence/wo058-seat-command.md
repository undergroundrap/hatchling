# WO-058 slice 1b-i: the seat's cell

Part of [#782](https://github.com/undergroundrap/hatchling/issues/782), [WO-058](../workorders/workorder-058-memory-loop.md). Builds on slice 1a ([wo058-claims.md](wo058-claims.md)) and WO-054's seat ([wo054-seat-cell.md](wo054-seat-cell.md)).

## What it is

How a seat's step reaches a cell and how the cell says it ended. Slice 1b-ii launches it from the clock. Nothing launches it yet.

- **The packet in the cell config.** `ScheduledRun` gains `seat`, the step's `hatchling_core::seat::Packet`. For a seat, the cell runs `seat <loop>` in place of `run "task"`, and the task names the loop.
- **Three environment strings,** as a run's history already reaches its cell:
  - `HATCHLING_SEAT_PROMPT`;
  - `HATCHLING_SEAT_ASSIGNMENT`;
  - `HATCHLING_SEAT_RECORDS`, the records as JSON.

  `Packet::env` refuses, naming the variable, a string over the 128 KiB Linux allows one (its name, `=`, its value and a NUL), and a NUL in the prompt or the assignment. A record's NUL is escaped by JSON. Slice 1a's snapshot is bounded by its records' encoded size, so the memory loop's packet fits. `ScheduledRun::env` leaves a packet that doesn't fit unset, so the seat fails for want of it rather than the cell failing to start. 1b-ii's launcher checks the packet before it starts anything.
- **The agent's `seat` command.**
  - `seat memory` is the only seat. Any other name is a usage error, refused before anything is read.
  - It reads the packet with `Packet::from_env`. That refuses a missing variable or malformed records, and checks the snapshot as the broker made it: bounds, handles and duplicates.
  - The model is reached as a run's is, through the broker's egress with a minted surrogate, and checked to call tools first. `Cell::run_task` and `Cell::run_seat` share this now (`provider`).
  - The step is `hatchling_agent::seat::run` with the memory loop's check (`hatchling_core::memory_loop::check`): the seat's three tools, and one repair.
- **How it ended,** printed on stdout as `hatchling_core::seat::Ended`, one JSON line in one fixed form:

  ```json
  {"ending": "finished", "output": "...", "repaired": false}
  {"ending": "failed", "reasons": ["..."]}
  {"ending": "unfinished"}
  ```

  An unknown field or ending is refused. The broker checks a finished output again before it judges anything.

No session protocol change: the packet rides in the cell config, as a run's task does.

## Tests

- **`hatchling-core`, `seat_tests.rs`:**
  - the three variables' names;
  - a packet through its environment and back;
  - each variable missing, malformed records, and a handle that isn't one, all refused;
  - each string exactly at its bound and one byte over, the records over theirs, a NUL in the prompt and the assignment refused, and a record's NUL escaped;
  - the ending's fixed form both ways, and three off it refused.
- **`hatchling-agent`:**
  - only `memory` has a seat, its check passing no change and refusing a claim the loop doesn't have;
  - each step's ending printed as the broker reads it;
  - `seat <loop>` takes exactly one argument, and an unknown loop is a usage error.
- **`hatchling-broker`, `cell.rs`:** a seat's argv is `seat memory`, its environment carries exactly the packet's three strings, no other run carries any, and a packet too big carries none.

## The gate

GATE-RESULTS

## Not here

The clock's `memory` loop, activity, the launcher, and the gate's record of a run are slice 1b-ii.
