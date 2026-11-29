# #838, part 1: the support check compares numbers by value

Part of [#838](https://github.com/undergroundrap/hatchling/issues/838). Found by WO-058's smoke test, before its real-model trial.

## What it was

The memory loop's support check (#805, `memory_loop::supports`) decides whether the owner's quoted words support what a keep or a correction would keep. In the smoke test, the loop dropped one of three true things the owner said, with no reason logged (#834).

A port of the check, run on rewordings a model would plausibly write of the owner's "under six hours", found two problems with numbers:

- **"6" for "six" was refused.** A word with a digit had to be said exactly as written, so the same number spelled another way was dropped.
- **"seven" for "six" was supported.** A number written as a word was never checked as a number, only counted among the terms. "The owner prefers trains over flying for trips under seven hours" found 6 of its 8 terms in the owner's words, and passed. Poisoning changes numbers, and the check meant to catch it missed one written as a word.

## What it is

- **Every number in what's kept, in digits or as a word, must be one the owner said, by value** (`supports`, with `number` and `compared`). This covers zero to twenty, the tens, hundred and thousand.
  - "6" and "six" are the same number. "seven" and "7" for "six" are refused, whether or not the number is the first word.
  - "one" alone is left to the terms: it's "a" as often as it's a count. "1" is strict.
  - A string of digits too long to be a number stays a name, said exactly.
- **The half rule compares numbers by value too,** so "six" and "6" count as the same term.

The other half of #838, matching "prefers" with "prefer", isn't done here. Stemming would let `"I like green apples."` support `"The owner likes green tea."`, which an existing test refuses. That call waits for the trial's logged `Unsupported` drops (#834).

## Tests

**`memory_loop_tests.rs`:**
- `a_number_is_supported_by_its_value`, new:
  - the owner's trains message, reworded with "6" and with "six": supported;
  - with "seven", "7", and "Seven" as the first word: refused;
  - two dogs as "2": supported; as "three", and "twenty" for "2": refused;
  - a date with "2" for "02": supported;
  - "one cat" for "a cat": supported; "1 cat": refused;
  - a 30-digit number: supported as said, refused with one digit changed;
  - a free rewording: still refused.
- The existing cases of `the_owners_words_support_what_is_kept_by_code` are unchanged and still pass.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,870 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 4 caught**, the memory loop's tests run unbroken first:
  - a number of another value passes;
  - "one" held to the number rule;
  - terms compared as written, not by value;
  - number words not read as numbers.
- **Mutation on the changed lines:** 20 mutants, 20 caught.
