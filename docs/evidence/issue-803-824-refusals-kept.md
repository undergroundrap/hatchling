# #803 and #824: refusals kept past a restart, and forgetting refuses the words

Closes [#803](https://github.com/undergroundrap/hatchling/issues/803) and [#824](https://github.com/undergroundrap/hatchling/issues/824). Part of WO-058's list before its real-model trial.

## What it was

- **#824:** WO-057 promises that words the owner said no to are never kept automatically again. The approvals ledger held those denials in memory only (`approvals::Ledger::denied`). After a broker restart, every one was gone.
- **#803:** forgetting a memory removed it and refused nothing. The agent could ask to keep it again in the same clean conversation. The memory loop, reading the exchange it came from, could keep it again too.

## What it is

A store of the words the owner refused (`hatchling_broker::memory_refused`):

- **Written when the owner says no:**
  - forgetting a memory (`memory_keep::handle_kept_op`);
  - rejecting it on the Review page (`memory_keep::reviewed`);
  - denying a memory card, or skipping an item on one (`approval_board::decide_as_owner`). An item they kept isn't refused.
- **Checked before anything is kept without the owner:** the chat's automatic keep (`memory_keep::propose_in`) and the memory loop's rule (`memory_seat::refused_now`), beside the ledger's own refusals. A card may still ask: the owner can change their mind.
- **The words, not the proposal.** A refusal is SHA-256 of the words, spacing and case aside, so a different kind or reason can't make a refused memory new.
- **A digest, never the words,** in the owner's directory beside their memory mode. No run can reach it.
- **Why not the memory store.** A run granted memory writes could delete marker items there, and one granted recall could probe them.
- **Bounded at 1,024,** the oldest let go. The file is written whole and put in place.
- **Strict when unreadable:** a file that doesn't read refuses every memory, logged, until a refusal is kept, which starts it over.

## Tests

- **`memory_refused_tests.rs`:**
  - words are refused whatever their spacing or case;
  - a refusal is kept across a restart (a fresh read), once, and never as words;
  - refusals are bounded: all kept exactly at the bound, the oldest let go past it;
  - a file that doesn't read, or is over its size, refuses everything until one is kept;
  - with no place to keep them, nothing is refused there.
- **`memory_keep_automatic_tests.rs`:**
  - a forgotten memory's words are never kept again without the owner: asked again in a clean conversation, a card asks;
  - a denied card's words, and a skipped item's, are refused, and a kept item's aren't.
- **`memory_keep_review_tests.rs`:** a rejection on the Review page is kept past this broker's life.
- **`memory_seat_tests.rs`:** the loop refuses what the owner refused before a restart.

## The gate

On the sandbox, after a green pre-flight on each tree (fmt, clippy on 1.98.1 and 1.85.0, and the tests of core, memory, the broker, the agent and the run cells):

- The whole workspace's tests: 4836 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks**, each caught:
  - forgetting refusing nothing;
  - a rejection not kept past a restart;
  - an automatic keep ignoring refusals;
  - a card's no not kept past a restart;
  - a skipped item not refused;
  - an unreadable file refusing nothing;
  - the oldest refusal not let go;
  - the loop ignoring refusals past a restart.
- **Mutation** on the broker's changed lines, its unit tests: 39 mutants, 27 caught, 5 unviable, 7 missed.
  - Five were the refusal file's read: no test had a file that can't be opened for a reason other than its absence, or a valid file at its size bound and one byte past it. Tests do now.
  - Two were the memory loop's judging, which only the run cell tests reach, and this pass ran the unit tests.
  - All seven, applied by hand on the tree with the new tests, are caught: the five by `memory_refused`'s tests, the two by `tests/schedule_run.rs`.
