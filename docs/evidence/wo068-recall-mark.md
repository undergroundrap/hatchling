# WO-068 slice 1: a correction that waits is shown as waiting

Part of [#1117](https://github.com/undergroundrap/hatchling/issues/1117) and [#1109](https://github.com/undergroundrap/hatchling/issues/1109), [WO-068](../workorders/workorder-068-corrections-and-forgetting.md). Merged in [#1119](https://github.com/undergroundrap/hatchling/pull/1119) as `185dcb65` on 2026-12-10. Slice 2 is [wo068-forget.md](wo068-forget.md).

## What changed

- **Recall marks the memory.** A kept memory with a correction waiting on the owner's Review page gets "A CORRECTION WAITS FOR THE OWNER" in its index line and its item header. `memory_search` and `memory_read` show the same.
- **The correction's words, only when they're the owner's own.** They're given only for a correction asked by a clean chat's own run, as `Replaces` or `Earlier`. After the conversation read from outside, in one given a paste, or by a background run, the run gets the mark without the words. The broker records which, as `owners_words` in the item's sealed detail, when it starts to wait. The words are listed after the items, length-framed, one line each, with the block's markers made inert, as data.
- **The agent is told what to say.** Recall says it once: give both what's kept and the correction, say the correction waits for the owner's OK, and never give what's kept as settled. `memory_propose`'s answer for a correction that waits says the same for that turn.
- **Bounds.** The words given are at most 2,000 bytes, newest first. Corrections of memories the run isn't given take no room, so a pile of corrections from outside can't empty a run's recall. The recall is chosen again with what the corrections add kept out of the index's room.
- **The log** says which memories a recall marked, by id, and how many had words, never the words.
- **Protocol v41:** `MemoryResult::Recalled` gains `waiting_json`. `PROTOCOL-LOCK.json` is unchanged.

A correction already kept now retires what it corrects too ([#802](https://github.com/undergroundrap/hatchling/issues/802), merged in [#1122](https://github.com/undergroundrap/hatchling/pull/1122) as `ac2a6e35`). Before, "lives in Bath" stayed recalled beside "moved to Leeds".

## Not in this slice

- **A correction waiting as a card**, in ask-me mode, isn't marked. The approval ledger lists waiting cards only by task, so recall can't find them. The WO's scope names the Review page, where automatic mode puts a correction that waits.
- **Counting a superseded memory's words as said** for the automatic keep (#1109's first part) is out of scope, as the WO says.

## Tests

| Rule | Test |
| --- | --- |
| The marks, the section after the items, inert markers, and exactly what's added to the room | `hatchling-memory` `prompt::a_correction_that_waits_is_marked_and_listed_after_the_items` |
| Words for `Earlier` and `Replaces` in the chat; for outside, a paste and a background run, the whole reply has no word of it; only corrections of what's given; approved or rejected, it's gone | `hatchling-broker` `memory_keep::review_tests::a_correction_waiting_is_given_with_what_it_replaces_in_the_owners_words_only` |
| The 2 KiB bound, newest first; an index with room only for the marks lists nothing | `memory_keep::review_tests::the_corrections_waiting_are_given_within_their_room` |
| The search block carries the mark and the words; a malformed `waiting_json` is no recall; `memory_propose`'s note for a correction | `hatchling-agent` memory tool tests |
| v41's wire form; a recall without `waiting_json` doesn't parse | `hatchling-core` message tests |
| A correction already kept retires what it corrects, on the agent's path and the loop's | `memory_keep::review_tests::a_correction_already_kept_still_retires_what_it_corrects`, `memory_apply::tests::a_loops_correction_already_kept_still_retires_what_it_corrects` |

## Checks

On #1119's tree `8f9f46d2`:

- **Quick check:** green. That's fmt, schema, clippy on 1.98.1 and 1.85.0, and every crate's tests.
- **Full gate:** clean, with `HATCHLING_REQUIRE_CELL=1`. Clippy on both toolchains, build, nextest and doc, all exit 0.
- **Hand-breaks:** 25 of 25 caught. A first run missed two ("a background run counts as the owner", "the recall is not chosen again"), and two tests now catch them.
- **Mutation:** memory 16 caught; broker 24 caught, 8 unviable; agent 3 caught, 1 unviable; 0 missed, 0 timeouts.
- **Fresh-context review:** seven findings, all fixed before the merge. Among them: room reserved for corrections of memories not given; a reworded paste passing as the owner's words; words faking the block's lines; no log of what was marked.

#1122's checks, on its tree `a57ef535`: the full gate green, hand-breaks 20 of 20, mutation 0 missed.
