# #797: what the memory loop hasn't read is set aside, not lost

Closes [#797](https://github.com/undergroundrap/hatchling/issues/797). Part of WO-058's list before its real-model trial.

## What it was

The memory loop (WO-058) reads the conversation kept an hour after the owner's last chat, after the last exchange it read. Two things removed exchanges before it got there:

- **A new conversation** removed every slot (`ConversationStore::start_new`). Starting one within the hour lost what was said before, unread.
- **Compaction** keeps only the owner's words of the oldest exchanges once a conversation passes a run's bounds, and those words aren't numbered. A long session without an hour's quiet lost its early exchanges to the loop.

## What it is

Exchanges set aside for the loop, in the conversation's own sealed store (`hatchling_broker::conversation_store`, its `conversation_aside.rs`):

- **Set aside before they go.** `start_new` sets aside the conversation's exchanges, and `keep_if` the ones it compacts away. Each is kept whole, with its number and whether its conversation read from outside (WO-057).
- **Read by the loop alone.** `ConversationStore::for_loop` returns the set-aside exchanges and the kept ones, oldest first, each with its taint. The chat is never given them again, so a new conversation is still new to the agent.
- **Taint travels with them.** A run whose unread exchanges include a tainted one is tainted from its start (`MemoryLauncher::start`): what it keeps waits for the owner, even though the conversation now in use is clean.
- **Let go once read.** After the loop keeps its state, and again at the start of each run, `ConversationStore::release` removes the words up to the last number it read and records that number. Nothing at or below it is set aside again, so a new conversation never keeps what the loop already read.
- **Only while a loop can run.** With scheduling off, nothing is set aside.
- **Bounded by number.** There are 96 aside slots, by number, so an exchange 96 or more numbers older than a new one is dropped when the new one is set aside.
- **Numbers never start again below them.** A store whose index didn't read numbers its next conversation past every exchange set aside or let go.
- **Safe to stop at any step.** Setting aside first drops from the list any exchange whose slot it takes, then writes the words, then names them. Letting go removes the words first, then stops naming them. A list never names words that aren't its own number's.
- **Never in the owner's way.** If setting aside fails, the new conversation still starts and the exchange is still kept. The broker's log says so.
- **A list that doesn't parse starts over,** every aside slot removed. One the store can't read for now is an error, and nothing is removed for it.

A fresh-context review of the first version found four of these gaps:

- exchanges already read were set aside again;
- numbering could start again below the aside;
- a passing read error wiped it;
- the write orders were untested.

Each is fixed and tested.

## Tests

- **`conversation_aside_tests.rs`:**
  - what compaction takes out is still read, numbered, and the chat isn't given it;
  - a new conversation sets aside the one before with its taint, and the new one is clean;
  - what the loop read is let go, its words removed, and the rest kept;
  - what the loop let go is never set aside again, by a new conversation or by compaction;
  - the bound by number;
  - a list that doesn't parse (corrupt, unsorted, two in one slot) is skipped, then starts over with every slot's words removed;
  - one the store can't read for now removes nothing;
  - an exchange whose sides don't read is skipped, set aside or read;
  - a side past the newest exchange is never set aside;
  - one both set aside and still kept is read once, as kept;
  - a stop while setting aside never reads words as another number;
  - letting go removes the words before the list stops naming them, and what it let go to only moves on;
  - numbers go on past what was set aside, with an unreadable index or none;
  - an older store's conversation is set aside from its slots;
  - with scheduling off, nothing is set aside;
  - setting aside never stops a new conversation or a keep.
- **`conversation_store.rs`:** the loop reads each exchange with its number across a new conversation, and reading changes nothing.
- **`memory_seat_tests.rs`:** the loop lets go of what its state says it read, and nothing without one.
- **`tests/schedule_run.rs`, in a real cell:** a conversation that read from outside, started anew before the loop runs, is still read. What's kept from it waits for the owner, and once read it's let go.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,855 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks, all 15 caught.** The two in the seat first ran under a test filter that missed the end-to-end test. They were rerun with the right one and caught.
  - a new conversation, or compaction, setting nothing aside;
  - what's set aside losing its taint;
  - a side past the newest set aside;
  - a slot taken keeping its old exchange named;
  - letting go of everything;
  - a list that doesn't read being used;
  - a list that can't be read for now starting over;
  - what the loop let go set aside again;
  - a slot's occupant staying named while its words are overwritten;
  - numbers starting again below the aside, with an unreadable index or none;
  - exchanges set aside with scheduling off;
  - the loop ignoring the taint of what was set aside;
  - the loop letting nothing go.
- **Mutation on the broker's changed lines.**
  - **The unit tests:** 46 mutants, 34 caught, 8 unviable, 4 missed. All four are in `memory_seat.rs`'s run code, which only the run cell tests reach.
  - **`memory_seat.rs` against `tests/schedule_run.rs`:** 6 mutants, 5 caught, 1 unviable. These cover the four the unit tests missed.
