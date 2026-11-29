# #851: a keep a memory already says in other words is already kept

Closes [#851](https://github.com/undergroundrap/hatchling/issues/851). Found by WO-058's real-model trial.

## What it was

On the side install (gemma4:12b), the chat kept "The user's cat is named Pepper." The owner later said "Remember this: Pepper is my cat." The chat agent saw it was kept, but the memory loop kept "Pepper is the owner's cat." as well. Its already-kept check compared words exactly.

The next run proposed merging the two, and the merge was dropped as `LosesWords`, rightly: a merge may only retire a memory whose words the kept one says, and "named" isn't in "Pepper is the owner's cat". So the duplicate stayed for good, unless the owner forgot one.

## What it is

- **`memory_loop::says_already(kept, words)`:** every term of `words` is one of `kept`'s terms. Names and numbers are compared by value ("five" is "5"), the same terms and comparison as #805's support check, and words with no terms are never said.
- **A keep is dropped as `AlreadyKept`** when a memory it's given says it word for word, as before, or in other words.
  - "Pepper is the owner's cat." is said by "The user's cat is named Pepper."
  - "likes green apples" isn't said by "likes green tea".
  - "lives in York" isn't said by "lives in Leeds".
  - "runs six km" isn't said by "runs 5 km".
- **The merge rule isn't loosened.** Stopping the duplicate at the keep retires nothing, so no fact can be lost to it.

## Tests

`memory_loop_tests.rs`, `a_keep_a_memory_says_in_other_words_is_already_kept`:
- nine pairs: a paraphrase, a more specific keep (kept), a different object, the same words, a number in words, a different number, a different name, a less specific keep (said), and words with no terms;
- in a run: the owner's "Pepper is a cat." kept again in other words is dropped, and a new fact is kept.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,884 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 4 caught**, the memory loop's tests run unbroken first:
  - a paraphrase kept again;
  - any shared term counting as said;
  - words with no terms counting as said;
  - numbers compared as written.
- **Mutation on the changed lines:** 7 mutants, 6 caught, 1 unviable, none missed.
