# WO-058 slice 1b-ii: the clock launches the memory loop

Part of [#782](https://github.com/undergroundrap/hatchling/issues/782), [WO-058](../workorders/workorder-058-memory-loop.md). Builds on slice 1a ([wo058-claims.md](wo058-claims.md)) and slice 1b-i ([wo058-seat-command.md](wo058-seat-command.md)).

## What it is

The background clock runs its first loop. Each run's claims are judged and counted, and nothing is applied: that's slice 2.

- **The loop** (`hatchling_broker::memory_seat::memory_loop`): `memory`, an hour after the owner's last chat, and only when there's been one since it last started. It's the clock's one loop (`background_ops::loops`), in place of none.
- **Activity.** Each chat run that ends, answered or undelivered, tells the clock (`background_ops::activity`): the loop is due an hour later, and each later chat pushes it back. With no schedule store, there's no clock to tell. While a chat run is in flight, the clock's gate holds the loop, and stops one already running.
- **What it reads.**
  - Every memory the agent recalls (`memory_keep::recalled`), none when memory has no store.
  - The conversation kept, each exchange with its number (`ConversationStore::numbered`), oldest first. Reading changes nothing in the store. Its messages' handles are `message:chat/<number>-owner` and `-agent`: the owner has one chat, and its exchanges are numbered across new conversations.
  - Each run reads the whole conversation kept. The mark of what it last read moves only when slice 2 applies what it read, so nothing is skipped before then.
  - With nothing to read, no cell starts, and the clock records nothing new.
- **Its cell** (`CellLauncher::launch_seat`). The run's cell, as every run's is, as `seat memory`:
  - its session is a scheduled run's, with no grants (no vault, memory, goals, egress beyond its model, or channel), and no follow-up;
  - at most 24 model turns, with the run's own deadline and token budget;
  - its packet is the memory kind's prompt (`PromptKind::Memory`), the loop's assignment (`hatchling_core::memory_loop::ASSIGNMENT`), and its records. A packet that wouldn't fit its environment strings isn't launched.
- **What it said** (`memory_seat::judged`). Its cell's line is read as how its step ended. A finished output is checked again here (`hatchling_core::memory_loop::check`), then judged by the loop's rule with what the broker knows as it ends:
  - whether the conversation read from outside;
  - the day's automatic keeps left;
  - the vault's secrets;
  - the words the owner refused.

  Where a store can't be read, the rule takes the strictest answer: tainted, no keeps left, every keep's words holding a secret.
- **The gate's record.** The broker's log says each run's would apply, would wait and dropped, and whether it took its repair: counts, never text. A run that came to nothing says why without its words: its cell didn't say how its step ended, its output was refused here (with how many reasons), refused twice there, or never came.

## Tests

- **`hatchling-core`:** the assignment gives each claim's shape, each kind and no change, names the seat's tools, says nothing of a removal, and fits a brief.
- **`hatchling-broker`, `memory_seat_tests.rs`:**
  - the loop waits for an hour of quiet after a chat;
  - a seat's packet is the memory kind's prompt, the assignment and its records, read back by the cell as given, within its strings;
  - a finished step's claims are checked again and judged: a keep quoting the owner applies, waits when the conversation read from outside, and no change counts nothing;
  - a step that came to nothing says why without its text: an invented handle, refused twice, unfinished, off the form, not an ending at all;
  - a seat runs as a scheduled run with no grants and no follow-up, where a scheduled run's may ask for one.
- **`background_ops`:** a chat makes the memory loop due an hour later, and the clock starts it then, not a second before; with no store, a chat tells no clock.
- **`conversation_store`:** the loop reads each exchange with its number, oldest first, the numbers going on across a new conversation, and reading changes nothing.
- **End to end, in a real cell** (`tests/schedule_run.rs`). The run fixture stands in for the agent's seat: it reads its packet from its environment and keeps what the owner said, quoting it.
  - The launcher starts it as `seat memory` with the conversation kept.
  - What it says is checked again and judged: the run is done, and its one keep would wait, since memory has no store and so no keeps are left.
  - A loop with no seat doesn't start, and the run's directory is gone after.

## The gate

GATE-RESULTS

## Not here

Applying (slice 2), with the mark of what the loop last read; the owner's report, labels and switch (slice 3); a real model (slice 4).
