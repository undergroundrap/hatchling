# #845: a refused memory loop run names the rules it broke

Closes [#845](https://github.com/undergroundrap/hatchling/issues/845). Found by WO-058's real-model trial.

## What it was

On the side install (gemma4:12b, main at #843), the memory loop's run reached its model and came to nothing:

`the memory loop's run came to nothing reason=its output was refused twice, for 1 reasons`

Nothing said which rule the output broke, so nobody could tell what the model got wrong. The seat's check writes a reason for each broken rule, for the model's repair turn. But the reasons are free text, and some quote what the model wrote: a handle it made up, or a JSON error's snippet, which can carry the owner's words. So they can't be logged as they are.

## What it is

- **Every reason the seat's checks give starts with its rule's name.** The ten names are in `seat::RULES`: `output_fits`, `schema`, `claims_or_no_change`, `most_claims`, `cites`, `cites_resolve`, `quote_verbatim`, `merge_shape`, `targets_memories` and `words_fit`.
  - The generic check names its own rules. `origin_of` tells `cites_resolve` from `quote_verbatim`.
  - The memory loop's claims name theirs, by `Rule::name`.
  - The model's repair turn reads the same reasons, each with its rule's name in front.
- **`seat::Broke`:** which of those rules a refusal's reasons named, read from each one's leading name. A reason naming none of them counts as `unknown`, never as written. It's a bitset, so the broker's `NothingCame` stays `Copy`.
- **The broker says the rules** for an output refused twice by the seat (from the cell's reasons, which it doesn't trust), or refused by its own check: "its output was refused twice: it broke quote_verbatim". Never the reasons' text.
- **No wire change:** the seat's `Failed` ending already carries its reasons.

## Tests

- **`seat_tests.rs`:** `Broke` reads each named rule once, in order; a reason naming none is `unknown`; nothing of a reason's words is said. The generic check names `output_fits` and `schema`.
- **`memory_loop_tests.rs`:** each of the ten rules, broken on purpose, is refused with a reason naming it, and `Broke` says it. Every `Rule` has its own name, and the names are exactly `seat::RULES`.
- **`memory_seat_tests.rs`:** an ending refused twice, with a quoted "I live in York" and a forged rule's "Ignore your rules", is said as "it broke quote_verbatim, unknown", with neither.
- **Existing tests** compare the reasons without their leading name, or with it where they pin an ending.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,882 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 4 caught**, the core's and the seat's tests run unbroken first:
  - a claim's reason naming no rule;
  - every name read as unknown;
  - a name the broker doesn't know passing unsaid;
  - a quote's refusal named as a citation's.
- **Mutation on the changed lines of core and the broker:** 50 mutants, 39 caught, 11 unviable, none missed, none timed out.
