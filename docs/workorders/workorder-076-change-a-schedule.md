# WO-076: Change a schedule

**Status:** CLOSED
**Area:** `crates/hatchling-core` (the action and its answer), `crates/hatchling-broker` (the change, who may ask for it, what counts as being here), `frontend/` (the Schedule page's form)
**Issue:** [#1411](https://github.com/undergroundrap/hatchling/issues/1411), part of [#612](https://github.com/undergroundrap/hatchling/issues/612)
**Trust boundary:** yes <!-- a kept record that holds permissions is rewritten from the app, and one permission in it is exchanged -->

## Problem

The owner can make a schedule, pause it and remove it, but not change it. To move a run from 9:00 to 8:00 they remove it and write it again. An app that does that for them has two steps, and a stop between them leaves two schedules, or none.

A schedule is more than its words. It holds the permissions its runs use, a run may be due or going, and an answer may be waiting to be delivered to the place it names. A change has to say what becomes of each.

## Scope

**In scope:**
- **One action, `change_schedule`**, in the app's protocol alone: a schedule's `id`, the plan the app showed (`was`) and the plan the owner wants (`to`). A plan is the time, the words and the place, all three. It isn't a `ScheduleOp`: cells use that type, and every variant in it that only the owner may use is one forgotten `match` arm from being the agent's.
- **One record, rewritten whole, under the lock the clock uses.** The id, the hooks, `keeps_running`, who made it and when stay. Nothing new is stored.
- **A stale edit is refused by what the schedule says,** not by a counter: the stored plan is compared with `was`. The stored revision moves with every run, so comparing it would refuse an edit because a run went by.
- **The same change asked twice** is answered `changed` twice and written once, so an answer lost on the way is safe to ask for again.
- **A run that's due is never lost.** With the time unchanged it happens with the new words. With the time changed it happens now, once, and the new times follow; the answer says so (`owed`). One single time changed for another moves its one run.
- **While Hatchling is paused, a run that's due can't happen now,** and whether it's one that was missed is settled when the owner resumes. So a change of time is then refused with its own word (`due_while_paused`), and the owner resumes first. One single time changed for another is taken all the same: it moves the one run, which starts nothing, and a resume would have ended the schedule. A change of words or place alone is taken: the due run stays due, and is counted on resume as it would have been. With nothing due, a change of time is taken too. A schedule marked to keep running isn't held back by a pause for the owner's being away, so for it that isn't a pause.
- **While a run is going, the change is refused** (`running`). So it is while a finished run's answer isn't delivered yet, with a word of its own (`answer_waits`): an answer finished before a pause waits until the owner resumes, and nothing is running. A finished run's answer is sent to the place the record names now, under the words it has now: a change then would send an old answer somewhere its owner hadn't chosen for it.
- **On hold, or stopped for a secret, it's refused** (`held`): the owner retries it or marks it resolved first. A change is never a way past a stop.
- **Place:** the broker must hold the permission to send to the new place now. When the record has that permission already, its permissions are left exactly as they are: the schedule could send to both places before, and still can. When it hasn't, the one to send to the old place becomes the one to send to the new place, where it stood in the list. Every other permission stays as it is, byte for byte, and nothing is added from what the broker holds today. Either way, changing the place straight back gives the permissions there were.
- **Follow-ups already asked for keep their own place.** A follow-up a run asked for is a schedule of its own, with the place that was the schedule's when it was asked for. A change here doesn't reach it. The form says so beside the place.
- **The app's form** uses it in place of making a new schedule and removing the old one.

**Not in scope:**
- **The agent's own schedules,** follow-ups, and those of the Feed page, the Ideas page or a space. The app isn't told their words, so the owner would be changing what they can't see, and the record would then say that they wrote it. A schedule the agent proposed and the owner approved is the owner's, and can be changed.
- **Giving a schedule more or fewer permissions.** That's a new schedule.
- **Any way for the agent to change one.**

## Acceptance criteria

- [x] A schedule whose time, words or place the owner changes keeps its id, its hooks and its permissions, but for the exchange of the one that names its place. `a_changed_schedule_is_the_same_one` (`hatchling-broker`, `schedule_ops/change/tests.rs`) and `a_change_leaves_everything_else_as_it_was` (`hatchling-scheduler`, `change_tests.rs`).
- [x] A schedule that may already send to the new place has the same permissions after the change, byte for byte; one that may not has the old place's exchanged for it. Changed straight back, each has the permissions it had at first. `a_place_changed_there_and_back_leaves_the_same_permissions_stored` and `a_place_changed_there_and_back_gives_the_permissions_there_were`, in the same two files.
- [x] A follow-up asked for before the place changed still goes to the place it was asked for with, and the form says that it will. `a_follow_up_asked_for_before_keeps_the_place_it_was_asked_with` (`hatchling-broker`, `schedule_ops/change/tests.rs`); the form's sentence, `schedule-edit.test.mjs`.
- [x] Two devices change the same schedule from the same reading: the first stands, and the second is told that it isn't what they saw. `a_change_asked_twice_is_written_once_and_a_second_one_is_stale`, `a_second_edit_from_one_reading_is_stale_and_the_same_one_is_done`; in the app, "one changed elsewhere since says what it says now, and a second save is made from that" (`live-schedule-edit.test.mjs`).
- [x] Hatchling not paused, a run that was due when the time changed happens once, with the new words, and then at the new times. `a_due_run_happens_once_with_the_new_words_then_at_the_new_times`, `a_due_run_survives_a_change`.
- [x] Hatchling paused, a change of time while a run is due is refused as `due_while_paused` and nothing in the record changes, but for one single time changed for another, which moves the one run and is kept by the resume; a change of words or place alone is taken, starts nothing, and leaves that run due. On resume it's counted as missed by the times it was missed at. `paused_with_a_run_due_only_its_time_waits_for_the_resume`, `paused_past_its_one_time_another_is_taken_and_kept_by_the_resume`, `a_pause_refuses_only_a_new_time_while_a_run_is_due`.
- [x] Hatchling paused with nothing due, a change of time is taken and starts nothing. What is missed after it is counted by the new times, and no run is counted by both. `paused_with_none_due_a_new_time_is_counted_from_the_change`.
- [x] While a run is going, while its finished answer waits, and while the schedule is on hold, nothing in the record changes, and the owner is told which of the three it is. An answer that waits is never said to be running. `while_a_run_is_unsettled_nothing_changes_and_it_says_which`, `a_refused_change_writes_nothing`.
- [x] A place the broker doesn't hold a permission to send to is refused with the words a new schedule is refused with. `a_place_not_held_now_is_refused_and_nothing_else_is_asked`, `a_plan_is_refused_as_a_new_schedule_would_be`.
- [x] A stop at any moment leaves the old schedule or the new one, whole: never both, never neither. `a_change_that_fails_leaves_the_old_or_the_new_one_whole`.
- [x] A caller that holds less than the owner is refused, and the session protocol has no such request. `only_the_whole_owner_changes_a_schedule` (`api_ops.rs`), `a_change_of_a_schedule_is_no_session_op` (`hatchling-core`).
- [x] Neither the broker's log nor Activity holds the words, old or new. `the_log_never_holds_the_words`, `a_change_of_a_schedule_is_activity_without_its_words`.

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [x] `cd frontend && npm ci && npm run check`.
- [x] The schema and the app's types generated from it are committed.
- [x] Docs that describe the changed behavior are updated in the same change: the local API's schedules, and `your-security.md` if it says that a schedule can't be changed.

## Threat model

| Attack | What stops it |
|---|---|
| The agent rewrites a trusted schedule's words, to use permissions the owner gave to other words | No session request carries it, and a test pins the session protocol's requests |
| A device paired with less than the owner's permissions does the same | The caller needs every permission the owner holds, as removing a schedule does |
| An old run's answer is sent to a new place | Refused while a run is going or its answer waits |
| A change brings back a permission the owner has since taken from the broker, or adds one | Only the permission that names the place is ever exchanged, one for one, and only for one held now. The rest are left, and each run is still checked against what the broker holds when it starts |
| Changing the place there and back leaves a schedule able to send somewhere it couldn't, or no longer somewhere it could | A place it could already send to exchanges nothing; one it couldn't is exchanged for the old one, and back again. A test does both, there and back |
| A change gets a schedule past its stop after a run touched a secret | Refused while it's on hold |
| The clock starts the old words at the new place | The change moves the revision a claim is checked against, under the same lock |
| The words reach the log | The log has the id and which of the time, words and place changed |

## Evidence

Landed in #1431 (squash c1f3685c), with the long lists (#1410) and what the app asks for by parts (#1436).

- **The full check, on the tree that was merged from** (`1b37a2b9`): 6590 tests on Rust 1.98.1 with `HATCHLING_REQUIRE_CELL=1`, and the lints on 1.98.1 and 1.85.0. The pull request's own checks ran the tests on both.
- **Faults put in by hand:** 117 of 117 caught ([run 51421199405](https://github.com/undergroundrap/hatchling/actions/runs/51421199405)).
- **Faults made by the tool:** 139, none missed; 40 of them didn't compile ([run 51421279813](https://github.com/undergroundrap/hatchling/actions/runs/51421279813)).
- **The app:** `npm run check`, and its browser tests in the pull request's checks.
- **The schema** is at API version 50, with the app's types made from it.
- **The docs:** `docs/local-api.md` tells the change and each refusal. `your-security.md` never said that a schedule can't be changed, so it stays as it is.
- **Found while closing:** a follow-up asked for before a change keeps the place it was asked with, which no test said. `a_follow_up_asked_for_before_keeps_the_place_it_was_asked_with` does, and fails when that place is moved too.

## Notes

- **Why the whole plan and not three optional fields:** the edit is one step, and `was` is needed whole to know what the owner saw.
- **Why not keep the plan on the run,** so a change could be taken while one is going: it's a new stored field and a second way to deliver an answer, for a wait that's usually a minute. A schedule that runs every few minutes will often answer `running`; the form keeps what was typed.
- **Away:** a change counts as the owner being here.
- **Paused:** a change starts nothing. The runs missed are counted on resume from the one that's due, by the times the schedule has then. As a change of time is refused once one is due, but for a schedule's one run given another time, the runs up to a change are always counted by the old times and the ones after it by the new. Refusing is chosen over guessing: running the due one on resume would run what a pause counts as missed, and dropping it would lose a run that the owner is owed a word about.
- **A run the owner asked to retry while paused** is due too, and theirs: a change of time is refused the same way, so it's neither moved nor dropped. One of a single time moves with it: the owner says when.
- **By way of a third place:** A to C to B to A isn't "straight back". Where the schedule could send to A and B at first, it can send to C and A at the end. That's what the three changes said, one exchange each, and never more places than at first. Keeping a list of what there once was would be a new stored field, and a permission the record no longer shows.
- **How it's tested:** the permissions as stored, compared byte for byte, before the change, after it, and after the change back, for a schedule with only its own place and for one with both; each refusal with the record's bytes the same after it; a pause on, with a run due and with none, for a change of time, of words and of place, each followed by a resume and the count it gives.
