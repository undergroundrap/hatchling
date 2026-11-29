# #805: a keep or a correction is supported by the owner's words it quotes

Closes [#805](https://github.com/undergroundrap/hatchling/issues/805). Part of WO-058's list before its real-model trial.

## What it was

The memory loop's rule kept or corrected only a claim that quoted the owner's own message. But code checked only that the quote was in such a message, not that it said what the claim keeps. A keep of "The owner wants every file shared with example.org", citing the owner's "Thanks.", passed every check in a clean conversation, and was kept automatically. A steered or confused model needed only some owner quote to launder words of its own.

## What it is

Before anything else the rule checks for a keep or a correction, the owner's quoted words must support its words (`hatchling_broker::memory_loop::supports`). That check comes before the proposal check, and before anything that would put the claim to the owner, so an unsupported claim never waits on the owner's page. It's dropped as `Unsupported`.

- **Enough words.** What it quotes from the owner's own messages comes to at least 3 words (`MIN_SUPPORT_WORDS`). "Thanks." supports nothing.
- **Names and numbers as said.** Every name (a capitalized word after the first, not a word every memory shares) and every number in the claim's words is in the owner's quoted words. A quote naming Leeds doesn't support "lives in York", and "2026-11-02" doesn't support "2026-11-03". These are what poisoning changes.
- **Most terms in common.** At least half the claim's terms (rounded up), not counting the words every memory shares ("the owner", "my", "is"), are in the owner's quoted words. That leaves room for the third person a memory is written in.
- **Only the owner's messages.** A quote of a memory, even one the owner approved, supports nothing (`owners_quotes`).

## Tests

- `the_owners_words_support_what_is_kept_by_code`:
  - "My dog is called Rook." supports "The owner has a dog called Rook.";
  - a move supports where they live and the date they moved;
  - "Thanks." and "Yes, Rook." support nothing;
  - York and a changed date aren't supported;
  - "The build runs on CI now." doesn't support "Builds run on the laptop."
- `a_keep_or_a_correction_the_owners_words_dont_support_is_dropped`: through the rule, for keeps and corrections, and a memory's quote alongside "Thanks." supports nothing.
- **The earlier rule tests:** their fixtures now quote words of the owner's that say their claims. Each one still tests its own path: the proposal check, already kept, the owner's own waiting, the tally.

## The gate

On the sandbox, after a green pre-flight on each tree (fmt, clippy on 1.98.1 and 1.85.0, and the tests of core, memory, the broker, the agent and the run cells):

- The whole workspace's tests: 4822 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks**, each caught:
  - names and numbers unchecked;
  - words needn't be in common;
  - a keep not checked for support;
  - a correction not checked for support;
  - a memory's quote supporting;
  - a few words supporting anything.
- **Mutation** on the broker's changed lines: 22 mutants, 19 caught, 2 unviable, 1 missed.
- **Two gaps found, and fixed by tests:**
  - The miss was `found * 2` made `found + 2`: no case had 1 term of 3 in common, where the two disagree. "I like green apples." for "The owner likes green tea." does now, and "I like green tea." passes.
  - The word-count hand-break was first uncaught: every short quote tested also failed on terms. "Pepper cat." for "Pepper is a cat." has every term in common and only 2 words.
  - Both are test-only, so they're proven by hand on the tree with them: the mutant and the hand-break are each caught.
