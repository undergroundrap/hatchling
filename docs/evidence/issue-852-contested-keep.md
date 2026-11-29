# #852: a keep beside a dropped correction waits for the owner

Closes [#852](https://github.com/undergroundrap/hatchling/issues/852). Found by WO-058's real-model trial.

## What it was

On the side install (gemma4:12b), the owner said "the half marathon is definitely off this year, my knee needs months to heal". In two runs, the memory loop proposed correcting "The user is training for the Leeds Half Marathon on 2027-03-14", and the support check (#805) dropped the correction as `Unsupported`. In the same run, it kept "The user's half marathon is cancelled for the year…" as a new memory, from the same words of the owner. Both were then given to the agent, contradicting each other.

Each claim was judged alone. A dropped correction left its memory as it was, and nothing tied the keep to it.

## What it is

- **`memory_loop::judge`** remembers the owner's messages cited by each correction it drops. Corrections are judged before keeps, so it knows them by the time it reaches the keeps.
- **A keep that would apply, citing one of those messages,** waits for the owner instead (`Waits::Contested`). It's put on their Memory page beside what it would contradict, as any waiting keep is, and only their approval keeps it.
- **A keep that waits gives its place in the day's automatic keeps back,** since it isn't kept today.
- **A keep alone, or beside a correction that applies, is kept as before.**

## Tests

`memory_loop_tests.rs`, `a_keep_beside_a_dropped_correction_waits`:
- a dropped correction then a keep of the same owner's words: dropped, waits;
- the keep alone: kept;
- beside a correction that applies: both apply;
- with one keep left today: the contested keep waits and gives it back, and a keep citing another message takes it.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,884 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 3 caught**, the memory loop's tests run unbroken first:
  - a dropped correction contesting nothing;
  - a contested keep kept anyway;
  - a contested keep keeping its place in the day's keeps.
- **Mutation on the changed lines:** 8 mutants, 7 caught, 1 unviable, none missed.
