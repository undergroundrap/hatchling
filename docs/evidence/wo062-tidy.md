# WO-062, slice 3: the tidy card

Closes [#891](https://github.com/undergroundrap/hatchling/issues/891), [WO-062](../workorders/workorder-062-memory-map.md). Slice 1: [recall stats and `usage`](wo062-recall-stats.md). Slice 2: [the map on the Memory page](wo062-memory-map-page.md). Also fixes [#914](https://github.com/undergroundrap/hatchling/issues/914), found while measuring this slice.

## What it is

- **Proposed by the loop** (`memory_tidy::propose`, from `memory_seat`'s `done`): after each memory loop run, a card of memories the owner might forget is put on their review. That happens only when all three hold:
  - the memory holds more than three times what a run is shown (`OUTGROWN`);
  - no tidy is already waiting;
  - there's something to propose.
- **What's on it** (`candidates`): at most 20 memories, each with why. Each is cut to 280 bytes, between characters.
  - First, duplicates: merges the loop's run had no room to apply (`Dropped::TooMany`), all but the memory it would keep.
  - Then memories past their check day.
  - Then memories not given to a run in 90 days, the longest unused first, by the broker's own recall record, or by when they were kept if never given.
  - What the owner kept from an earlier tidy is never on it.
- **Kept beside it**, sealed: each memory's fingerprint as the card showed it.
- **Decided only by the owner** (`manage_review` `tidy`, UI v29):
  - `forget` names places on the card. Each named memory is forgotten through the same path as Forget on the Memory page, and only if it's still as the card showed it. Otherwise its choice is `changed`.
  - Every memory not named is kept, and recorded in `review-tidy-kept`, so it isn't proposed again.
  - A place given twice, or past the list, is `bad_choice`, and nothing is decided. `decide` doesn't decide a tidy either: it's `bad_choice` too.
- **On the Memory page**, in the review list: "Memories you might not need".
  - Each memory has its words, why, and a box labelled Forget.
  - "Forget the ticked ones" asks once more, as a danger. With nothing ticked, it says to tick first.
  - "Keep them all" keeps every one.
  - A decided card says what became of each memory.

## #914: what a run is shown

The recall bench below showed that `usage.shown` counted only the lines of a run's memory index. `recall_index::choose` also gives memories whole, picked from the whole ordered list, not only from the index's lines. With 300 short memories, `shown` was 33 and `shown_whole` 209.

`shown` now counts each memory a run is given, as an index line, whole, or both, once. That fixes the map's health sentence (slice 1). It also fixes when a tidy is proposed: read from the old count, a card would have come at about 100 memories, not when the memory really outgrows what a run sees.

- `what_a_run_is_shown_counts_the_memories_given_whole`: 120 short memories, more than the index has room for, are all given whole, and the map says 120.
- The tidy tests' memories are long enough that few fit whole, so the memory outgrows what a run is given.

## The threat model, each defense hand-broken

| Attack | Defense | Test, and the break it catches |
| --- | --- | --- |
| The loop, or an injected run, forgets the owner's memories through a tidy | The loop only proposes. Only `manage_review` `tidy`, the owner's alone, forgets, and only what they named | `only_what_the_owner_chose_is_forgotten`. Breaks: what wasn't ticked is forgotten; a tidy approved whole by `decide` |
| A memory changed after the card was made is forgotten as it now is | Each is rechecked against the fingerprint the card was made with | `a_memory_changed_since_the_card_is_not_forgotten`. Break: a changed memory is forgotten |
| A malformed choice forgets the wrong memory | Places must each be on the card, once, or nothing is decided; the queue records only one choice per memory | `only_what_the_owner_chose_is_forgotten`, `the_queue_keeps_and_records_a_tidy_only_whole`. Breaks: a place given twice; a place past the list |
| The owner is asked again and again about what they kept | What they kept is recorded and left off every later card; one card waits at a time | `the_loops_card_waits_alone_and_only_for_itself`. Breaks: what the owner kept is proposed again; what's kept isn't recorded; two cards wait at once |
| Two decisions on one card at once (a double click, two tabs) forget a memory the card then says was kept | One decision at a time, across the waiting check, the forgets and the record; the page holds the card while a decision is on its way | `two_decisions_at_once_decide_once` (two racers, five rounds); the page's `while a tidy decision is on its way`. Break: two decisions at once aren't one at a time |
| Forgetting every memory on a card loses a fact the loop found duplicated | The memory a merge would keep is never on the card, nor a copy if another merge keeps it | `the_duplicates_are_the_merges_past_the_runs_cap`. Breaks: the memory a merge keeps is on the card; a memory one merge keeps is another's copy |
| A memory used every day is called unused after an update, since the record is new | Unused counts from the later of when it was kept and when the broker began its record; with no record, nothing is unused | `unused_is_past_ninety_days`. Breaks: an old memory is unused before the record began; the record never begins |
| The record of what the owner kept outgrows its entry, so deciding fails after the forgets | It keeps only memories that still exist, the latest 256, and is written before the card is decided | `what_the_owner_kept_is_pruned_and_bounded`. Breaks: what's gone stays in the kept list; the kept list is unbounded |
| One memory whose words escape past an entry's size stops every tidy | The card is made with one memory fewer until it fits | `a_card_too_large_to_keep_is_made_smaller`. Break: a card too large is never made |
| A cell keeps a memory off the card by recalling it | A cell can only keep a memory alive this way, never forget one; it stays on the map with its source | Slice 1's record: only the broker writes it, from what it gave |

Other breaks, each caught:
- a card before the memory outgrows a run;
- duplicates not first;
- what's due not before what's unused;
- the newest unused first;
- what was used lately proposed;
- a check day ignored;
- long words not cut;
- any dropped merge called a duplicate;
- only index lines counted as shown (#914);
- the loop's run proposing nothing. That one is caught in a real cell (`the_memory_loops_run_proposes_a_tidy_once_the_memory_outgrows_a_run`).

## The edge review

Before the pull request, a reviewer with fresh context read the change for edge cases. It found five, each fixed here, with its test and break in the table above:

- Memories called unused for 90 days after an update, since the recall record is new in this release.
- The record of what the owner kept never pruned, so it would outgrow its sealed entry after about 21 cards kept whole. Deciding would then fail after the memories were forgotten.
- Two decisions at once both passing the waiting check, so a memory could be forgotten while the card said it was kept; the page didn't hold the card while one was on its way.
- Both a duplicate and the memory it would merge into on one card.
- One memory's escaped words making every card too large to keep, so no tidy was ever proposed.

It found nothing that forgets a memory the owner left unticked.

## Recall with the record, measured

WO-062's last criterion: with a store of a few hundred memories, what `usage` reports matches the store, and a run's recall with the record being written is within 10% of without it.

- **Setup:** a bench in the sandbox (WSL2, release build, not committed).
  - It keeps 300 memories, then times `recall_budgeted` at a run's real budgets, 200 times after 20 to warm up. One run asks for nothing in particular, the other with a query.
  - Two binaries were built from this branch: as it is, and with the record's write cut out.
  - They ran alternately, with, without, without, with, with, without, without, with, so neither arm was always second.

| Median of 200 recalls, per run (µs) | With the record | Without | Difference |
| --- | --- | --- | --- |
| The index (no query) | 7399, 7443, 7404, 7560: mean 7452 | 7294, 7416, 7353, 7332: mean 7349 | +1.4% |
| A query | 7490, 7464, 7382, 7558: mean 7474 | 7279, 7315, 7302, 7299: mean 7299 | +2.4% |

**Within 10%: about 1 to 2.5% at the median.** Every run's `usage` matched the store: 300 memories, 17,590 bytes, 300 listed, all in the owner's scope. With the record cut out, `never_recalled` stayed at 300; with it, between 38 and 71 were never given across the 220 recalls.

This was measured in the sandbox, not on the side install as the criterion says. It times the code a run's recall goes through, on the real sealed store, without a model's seconds around it, which would hide a difference this size.

## The gate

In the sandbox (WSL2, `HATCHLING_REQUIRE_CELL=1`), on this branch's tree after the edge review's fixes:

- **Pre-flight**, on 1.98.1 and the 1.85.0 MSRV: fmt, clippy with `-D warnings`, and the core, memory, broker and agent tests, with the run cell tests.
- **The whole workspace's tests:** 4,999 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 26 caught**, 25 in the broker's tests and the seat's in a real cell.
  - **The lock across a decision** is caught by a race, so it was measured apart. As first written, the race test ran out of cards after a round or two and caught the break in one of two gate runs.
  - Now it keeps new memories each round, for 20 rounds of four decisions. Without the lock, it failed 5 runs in 5, each with a card saying "kept" for a memory that had been forgotten. With the lock, it passed 3 in 3.
- **Mutation** on the changed lines (`cargo mutants --in-diff`, `hatchling-broker` and `hatchling-core`, lib tests): 86 mutants, 69 caught, 15 unviable, 1 timeout, 1 missed.
  - **The timeout:** `-=` to `/=` in `shown_words` divides by one, so the loop never ends. The test hangs rather than passing.
  - **The missed one,** `MemoryRun::done` with `()`, runs only in a real cell. Rerun with the broker's run cell tests (`--lib --test schedule_run`, as WO-058's were), it's caught. Applied by hand, it fails 4 of them.
- **Earlier passes found gaps,** each closed before the last:
  - **The first:** 4 breaks and 11 mutants nothing caught.
    - One card at a time, and the order: `the_loops_card_waits_alone_and_only_for_itself`, `the_card_is_in_order`.
    - Words cut mid-character: `words_are_cut_between_characters`.
    - The 90-day edge: `unused_is_past_ninety_days`.
    - Other dropped merges: in `the_duplicates_are_the_merges_past_the_runs_cap`.
    - The queue's guards: `the_queue_keeps_and_records_a_tidy_only_whole`.
  - **After the review's fixes:** 2 breaks and 5 mutants.
    - When the record began, and its key: in `the_record_counts_each_time_and_keeps_the_latest`, `the_recall_record_has_a_name_of_its_own`.
    - Pruning a recent memory, and a memory kept again or forgotten: in `what_the_owner_kept_is_pruned_and_bounded`.
    - A filter that keeping the merge's memory apart had made redundant: removed.
- **The frontend:** `npm run check` green: typecheck, lint, the design check, the protocol and seam checks, format, 710 unit tests, 314 live-adapter tests at 100% lines, branches and functions, and 16 operator tests.
  - `live-review.test.mjs` covers the tidy's wire.
  - `memory-page.test.mjs` covers ticking, the confirm, Keep them all, a decided card, and a card held while its decision is on its way.
