# #857: the Memory page says when the memory loop asked, and why

Closes [#857](https://github.com/undergroundrap/hatchling/issues/857). Found by WO-058's real-model trial ([wo058-trial.md](wo058-trial.md)).

## What it was

The owner said "Work might relocate me next spring, so I'm honestly not sure how much longer I'll be living in York." The memory loop asked whether "The user lives in York." was still so, as WO-058's Check claim should. The Memory page then said "Is this still so? You asked to be asked by now." The owner hadn't asked to be asked, and the loop's reason was shown nowhere.

`memory_apply::Apply::ask` set the memory's `check_by` to yesterday, the field WO-048's due check uses for a day the owner agreed to. It dropped the claim's `why`, and nothing said the loop had set the day.

After a run that dropped two claims, the page also said "Tidied just now: nothing needed changing." Nothing had changed, but the loop hadn't found that nothing needed to.

## What it is

- **The record keeps the loop's reason** (`KeptRecord::loop_asked`), set with the `check_by` the loop puts to the owner. It's the model's words, held as a reason the agent gives is: each run of spaces and control characters becomes one space, and it's cut to 500 bytes at a character's edge.
- **A run is never given it.** `KeptRecord::shareable`, which every run's recall goes through, leaves it out. It's the owner's to read.
- **Still so answers it.** `confirm` clears the day and the loop's reason together.
- **The owner's list says so.** A kept memory's `loop_asked`, **local API v23**.
- **The page says who asked.** For a day the owner agreed, it says "Is this still so? You asked to be asked by now." as before. When the loop asked, it says "Is this still so? The memory loop asks." and "Its reason: …", with Still so. If no reason could be shown, it shows no reason line.
- **The report says "nothing changed"** after a run that applied nothing, whatever it proposed.

## Tests

- `hatchling-memory`, `record.rs`, `a_run_is_not_given_the_loops_reason_for_asking`: it's kept with the record and round-trips, and `shareable` leaves it out but keeps the day.
- `memory_apply_tests.rs`:
  - the loop's Check: the record's `loop_asked` is its reason, cleaned;
  - `the_loops_reason_is_shown_as_a_reason_is_held`: control characters and runs of space become one space, cut at the bound, and a two-byte character crossing the bound is left out whole.
- `memory_keep.rs`, `the_owner_confirms_a_memory_still_so`: a day the owner agreed lists no `loop_asked`. Once the loop asked, the list says why, and Still so clears it.
- `ui.rs`: `loop_asked` on the wire.
- Frontend:
  - `live-memory.test.mjs`: the detail's `loopAsked`, and "nothing changed";
  - `memory-page.test.mjs`: the owner's wording, the loop's wording with its reason, and no empty reason.

## On a real model

On the side install the trial used (gemma4:12b), with this build. The owner said "I've got a job interview in Manchester next week. If it goes well I'd probably move there, so York might not be home for long." Tidy now ran `asked=1 dropped=1`, and the Memory page said, under "The user lives in York.":

> Is this still so? The memory loop asks.
>
> Its reason: The owner mentioned they might move to Manchester after a job interview next week.
>
> [Still so]

Still so cleared the question, and the memory stayed kept. A question the trial's earlier build had asked, recorded with no reason, still read "You asked to be asked by now": only a build of the memory loop from before this change records one so, and none was released. The loop's last report before that said "Tidied 1 hour ago: nothing changed."

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,888 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks: all 6 caught**, the tests run unbroken first:
  - a run given the loop's reason;
  - the loop's ask keeping no reason;
  - Still so leaving the loop's question;
  - the list not saying the loop asked;
  - the reason not cut;
  - control characters kept.
- **Mutation on the changed lines** (the broker and memory crates): 16 mutants, 10 caught, 6 unviable, none missed.
- **The frontend:** `npm run check` green, and the live and operator coverage gates at 100%. Hand-breaks, all 3 caught: the adapter dropping the loop's reason, the page saying the owner asked, and the report saying "nothing needed changing".
- **The wire types,** regenerated from the schema (`protocol-schema --write`, `npm run protocol:generate`).
