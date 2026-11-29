# #834, slice 1: the broker's log says why a memory wasn't kept

Part of [#834](https://github.com/undergroundrap/hatchling/issues/834). Found by WO-058's smoke test, before its real-model trial.

## What it was

On the side install (gemma4:12b, main with #831):

- **The chat's memory proposal was refused.** The run's trail counted "1 refused". The broker told the agent why (`MemoryResult::Unasked { reason }`), but logged nothing. The agent told the owner "I've noted…" anyway (#811).
- **The memory loop dropped a claim:** the owner's preference for trains on trips under six hours. Its log line had counts (`dropped=1`) and nothing else. Each drop has a reason in code (`memory_loop::Dropped`), and none was logged. The seat's output isn't kept either, so the reason can't be found afterwards.

So neither the owner nor the operator could find out why either one wasn't kept.

## What it is

- **Every memory proposal the broker refuses is logged at INFO with its reason**, never the proposal's words:
  - not granted to the session;
  - refused by the proposal check;
  - already kept;
  - correcting no memory the owner approved;
  - a card that's full, or one already correcting it;
  - the owner said no, or their requests are paused or full;
  - the Memory page's queue is full.
- **A relative date has a variant of its own** (`Unfit::Dated`). The agent is still told the phrase ("“next thursday” means a different day next week…"). The log says only "it names a day relative to today", since the phrase is the proposal's own words. Every other reason the check gives is fixed text.
- **Each claim the memory loop drops is logged at INFO** with what it was (merge, correct, check, or keep with its kind) and why (`Dropped`), never its words.

What's left of #834: the reason in the run's trail and the evidence view. That changes the wire protocol, so it waits for the maintainer.

## Tests

Over the broker's log capture (`test_log::captured`):

- **A relative date:** the log says it was refused by its check and names a relative day, and holds neither "thursday" nor the proposal's other words. The agent is still told the phrase.
- **Already kept:** the log says so, without the words.
- **A loop claim citing only the agent's words:** the log says `claim="keep (Owner)"` and `reason=NotTheOwners`, without its words or its quote.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,869 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 4 caught**, the memory tests run unbroken first:
  - the log quoting a relative date's phrase;
  - a refusal by the proposal check not logged;
  - an unasked proposal not logged;
  - a loop drop not logged.
- **Mutation on the broker's changed lines:** 14 mutants, 8 caught, 6 unviable, none missed, none timed out.
