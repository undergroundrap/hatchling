# #865, #866: what's kept without the owner rests on what they said since

Closes [#865](https://github.com/undergroundrap/hatchling/issues/865) and [#866](https://github.com/undergroundrap/hatchling/issues/866). Both were found by WO-059's trial on the side install (gemma4:12b).

## What it was

- **#865:** the owner changed "They live in York." to Leeds in their MEMORY file. Then, in the same chat, they said only "Also, remember that I work from home on Fridays." The agent asked to keep "They live in York." from an earlier message, and it was kept at once, replacing their edit. Its stated reason was "User stated they live in York, contradicting Leeds in memory."
- **#866:** the owner removed Pepper in their file and forgot "They prefer short answers with no fluff." on the Memory page. The memory loop's first run read the conversation from its first message, and kept "The owner lives in York, has a cat named Pepper, and prefers short answers with no fluff." Exact-word refusals don't catch words recombined like this.

Both are one fault: something is kept at once from what the owner said *before* they last curated their memory.

## What it is

The maintainer's decision (2026-11-30): **kept at once only from words the owner said after their last curation.**

- **A curation** (`memory_curated`) is a forget, or a saved MEMORY file. Either marks the number the conversation's next exchange will have (`ConversationStore::next_number`), which counts every exchange across new conversations. The mark never moves back, and one that can't be read counts every exchange as before it, the strictest reading.
- **The memory loop:** a keep or correction whose every citation of the owner is to a message before the mark waits on the Memory page (`Waits::BeforeCuration`), and gives its place in the day's keeps back. One citing a message said since is kept as before.
  - **Since 0.12:** one that cites any of the owner's messages from before the mark waits too, even beside one said since, so what they forgot can't come back with something new. The loop's own read mark (#806) is a separate mark and keeps the rule above.
- **A chat:** a memory is kept at once only when the owner's message for this turn supports it, read as the loop's support check reads support (#805). Otherwise it waits on the Review page, saying "Asked from something you said before your last message…" (`Heard::Earlier`).

Unchanged: exact-word refusals, the paste and outside-reading rules, and everything outside automatic memory.

## Tests

- `memory_curated`: the mark kept and never moved back; an unreadable mark, or one that can't be read at all, counts as every exchange; with scheduling off, nothing is kept.
- `conversation_aside_tests`: the next number counts across new conversations and past compaction.
- `memory_loop_tests`: never curated, or curated at the message, kept; curated after it, the correction waits and gives its place back to a keep said since. Also which cites rest before a mark: all of the owner's messages, at least one, and an unreadable number taken as before.
- `memory_loop_report_tests`: end to end, a forget of nothing marks nothing, a forget marks the conversation so far, and a save marks it again once the conversation has gone on.
- `memory_seat_tests`: the seat judges with the mark read from the owner's directory: kept, then waiting once curated.
- `serve.rs`, `a_memory_the_owner_didnt_say_this_turn_waits`: end to end through a chat run's session. "York", not said this turn, waits with its reason, and "Fridays", said this turn, is kept.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,908 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 11 caught:**
  - a forget, or a save, not marking a curation;
  - the loop ignoring it;
  - one old message among new ones being enough;
  - a claim citing no message resting before;
  - a waiting claim keeping its place;
  - the chat keeping what wasn't said this turn;
  - the mark moving back;
  - an unreadable mark read as none;
  - the next number read as the count kept;
  - an earlier memory said to be from outside.

  The next-number break first passed: the gate's test filter didn't match the module the test is in (`conversation_store::aside`). Run again with the right filter, it was caught.
- **Mutation on the changed lines:** 32 mutants, 27 caught, 5 unviable, none missed. A first run missed 3: a read error other than a missing file, and the seat's judging untested at the lib level. Tests were added for both.
