# WO-044: The Room's work outlives a restart: kept job records, receipts, and lock drilled with work running

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (the spawner's Room: `room_job`, `room_session`, `room_launch`; `lock`), `crates/hatchling-room` (the supervisor), `crates/hatchling-core` (`room`, the supervisor's wire)
**Issue:** [#568](https://github.com/undergroundrap/hatchling/issues/568)
**Trust boundary:** yes

## Problem

The agent runs programs in its Room as named jobs ([WO-034](workorder-034-run-commands-in-the-agents-encrypted-room.md), [WO-035](workorder-035-the-agents-tools-in-its-own-computer.md)). The spawner keeps the table of those jobs in memory. If the spawner restarts, the table is gone. A job it was running ends with its Room, and nothing afterwards says what it was or how it ended. The agent, asking after it by name, is told it doesn't exist, and the owner's Activity shows nothing either.

The Room's lifecycle is proven for the steps that touch running work: closing or wiping the disk ends the session first, admitted work holds off rekey and enrollment, and closing the room disk under a running job is refused. But `lock` has been drilled only with stand-ins, and on installs with nothing running. A real lock needs a vault a security key protects, and none of the drills had one with work in the Room.

These were WO-034's last open items. They moved here, unbuilt, when WO-034 closed (the maintainer's decision, 2026-11-21).

## Scope

**In scope:**

- A record of each Room job the spawner admits, kept where a spawner restart finds it: its name, what it ran, when, and how it ended. A job whose Room ended under it ends as *lost*, with why.
- A receipt for interrupted work: asked after by name after a restart, a lost job says it was lost and why; the owner's Activity says so too.
- `lock` with work running in the Room, on an install whose vault a security key protects: it holds off or ends that work as the design says, says which, and locks only once the room disk is closed.

**Not in scope:** resuming a lost job. A program the Room was running isn't restarted: it's reported.

## Threat model

| Threat | What stops it |
|---|---|
| The record of a job keeps a secret: a command line with a key in it | Each command is checked against the vault before it's kept, as the run record's strings are (WO-053, #599's rule); one that holds a secret, or can't be checked, is kept as withheld. The records are sealed. Activity's clear log gets kinds and counts, never a command. |
| A run asks after a job another conversation ran, and reads what it was | A run is answered only for jobs its own conversation ran, from that conversation's records. Another conversation's name is unknown to it, as today. |
| A planted command or job name comes back to a later run as an instruction | What a record says reaches the model fenced, as data, in the agent's role, as WO-053's records do. |
| A run forges a receipt: says a job ended well when it was lost | Only the broker writes the in-flight notes and the receipts, from what the spawner told it or from its own start. No session op writes either. |
| The notes grow without end | At most the spawner's own cap of jobs is in flight at once, and a receipt is a run record, held to WO-053's bounds and gone with its conversation. |
| A restart quietly drops a job that was running, or the message the run was answering | The run's note is written as it starts, and a command is added to it before it's started, so a command that ran always has one; a note left at start is always made a receipt the owner is shown. |
| The receipt shows the owner words a cell chose, dressed as the broker's | The owner is shown their own message and a count of commands lost; the commands' words go only to the next run, fenced as data. |

## Design

- **A sealed note of each chat run in flight** (amended, below). When the chat starts a run, it writes a note in the conversation store, sealed under the vault's key: the run, the owner's message and when it was sent, and the conversation it's in. Before the broker hands an admitted `run` to the spawner, it adds the command to the note as starting (vault-checked, bounded); once the spawner answers, the command is in the note's record by its name (below). So a command that ran has a note, unless the store couldn't be written, which is logged: the claim-before-start rule the background clock uses. The owner's further messages the run is given go in the note too. The note is cleared once the run's exchange is kept (a note whose run's exchange was kept is dropped at start), and as the run ends with the broker still up: what it did is in its record, kept with its answer or carried to the next run, as WO-053 does. A run cut off because the spawner ended keeps its note: the broker ends with its spawner, to be started again ([#1239](https://github.com/undergroundrap/hatchling/issues/1239)), and the start makes the receipt.
- **The run record names each job** (`Effect::RoomJob`: name, command, how it ended or that it was still running), so WO-053's continuation and the record tool see it too. This is WO-053's "a record names each Room job still running", built here.
- **At start, a note left is a receipt.** Once the vault is open, the broker reads the note an earlier broker left: that run never finished. It becomes a receipt in the conversation store, the note cleared: the owner's message, when it was sent, when Hatchling came back, and the run's record, each command still running or starting marked lost, *Hatchling stopped while it ran*. The app shows it under the conversation kept, as the owner's message and a system note that Hatchling stopped before it answered it, with how many commands were lost (their words go to the run, not the note: they came from a cell). The next run in that conversation is given its record, as a continuation is, and the conversation is taken to have read from outside (WO-057), since nobody can tell what the run read; so is one whose note can't be read, or that couldn't be made a receipt. A run whose conversation the owner left before it stopped is shown, and given to no run; a new conversation drops a receipt too. Nothing is run again by itself: the owner sends the message again if they still want it. The receipt stays until the next exchange is kept or a new conversation starts, so a second stop doesn't lose it (as built, the second's took its place; now the owner's messages from each stop are held, within a bound, and shown in order, [#1270](https://github.com/undergroundrap/hatchling/issues/1270)). This is also [#1191](https://github.com/undergroundrap/hatchling/issues/1191): a message Hatchling was answering when it stopped was lost without a trace.
- **Asked after by name**, a run is answered from its own session's jobs as today, then from its conversation's records (the receipt of a run that never finished, then what the next run is given of those before it while that's carried, then each exchange's record from the latest): an ended job as it ended, a lost one as lost with why, and that what it wrote then wasn't kept. That answer is in the broker's words, as a refusal: the wire's `Lost` would tell the cell its own Room closed, and `Ended` carries output and a time no record keeps. It's counted as an ask for a name this reply didn't run is counted. The records are read once a session, and only for a name the broker could have given, so a cell asking again and again doesn't hold the store. A record answers with no Room there too. No session-protocol change.
- **In Activity**, one content-free event per receipt: the conversation's run, how many jobs were lost and when Hatchling came back. That's a new Activity event: a UI-protocol change, stated here for the maintainer's approval.
- **`lock` with a job running** is drilled on a real install whose vault a security key protects (the demo, with the owner's key), and what it does is recorded. No code changes are planned for it unless the drill finds one.

**Slices:** (1) the record's `RoomJob` (1a), the in-flight note and its receipt at start (1b), and asking by name (1c); (2) the Activity event; (3) the lock drill.

**Approved by the maintainer, 2026-12-12,** as written here, the Activity event included. **Amended and approved, 2026-12-12:** one note per chat run instead of one per job, since a run that never finished left no record for a job's receipt to join (#1191). The rest stands.

## Acceptance criteria

- [x] A job running when the spawner is killed is reported as lost, with why, when asked after by name once it's back, and in the owner's Activity; a test kills the spawner mid-job and checks both.
- [x] Job records survive a spawner restart, and are bounded (old ones are let go, with a limit a test checks).
- **Moved to [#1259](https://github.com/undergroundrap/hatchling/issues/1259), tried on v0.13.0's own install before the tag:** ~~Job records survive a reboot.~~
- [x] On a real install whose vault a security key protects, `lock` with a job running in the Room: what happens to the job, what `lock` says, and that the room disk is closed before it says *Locked*, recorded in evidence.
- [x] Each new guard fails its test when removed.

## Gates

See [TEMPLATE.md](TEMPLATE.md#gates).

## Evidence

Filled in at close. As each slice lands:

- **Slice 1a, the record names each command** (`Effect::RoomJob`, its `JobState`): noted as the Room answers its start (as unknown when the Room didn't answer whether it started), its words quoted where a shell would read them otherwise, and settled in place when a check or a stop says how it came out. Its command and why it was lost are bounded and checked against the vault as the record's other strings are, and the command by its words as asked too, so a secret its quoting changed or its cut hid is found. Tests: `run_record::tests::a_command_is_settled_in_place`, `a_commands_strings_are_bounded_and_withheld`, `a_settle_past_the_bytes_lets_the_last_go`, `a_command_reads_as_its_kind_and_state`, `a_commands_words_are_withheld_by_its_name` (core); `a_command_is_kept_as_its_words_quoted`, `a_command_is_noted_as_it_starts`, `a_command_asked_after_is_settled_in_place`, `a_command_with_a_secret_is_withheld` (broker).
- **Slice 1b, the in-flight note and its receipt** ([#1194](https://github.com/undergroundrap/hatchling/pull/1194), #1191): a chat run's note is written as it starts, given each command before it's started and what the run did as it goes, and cleared once its exchange is kept. At start a note left is made a receipt, shown under the conversation kept, given to the next run and taken as having read from outside. Its tests are listed in the pull request; its chain caught 34 of 34 hand-breaks with no mutant missed.
- **Slice 1c, asked after by name** ([#1195](https://github.com/undergroundrap/hatchling/pull/1195)): a run asking after a broker-given job name its session didn't run is answered from its conversation's receipt, then its records newest first, read once a session; a lost command as lost and why, any other as it ended, with no Room too. Tests: `conversation_store::tests::a_command_is_found_in_its_conversations_records`, `room_ops::tests::a_command_an_earlier_reply_ran_is_told_from_its_record`, `with_no_room_an_earlier_command_is_still_told` and `an_earlier_command_is_told_as_it_came_out`, `serve::run_record_tests::a_chat_run_is_told_of_its_conversations_earlier_commands`; its chain caught 12 of 12 hand-breaks with no mutant missed.
- **Slice 2, the Activity event** (UI schema v45): a receipt made at start is one `run_interrupted` activity event of its run's cell, timed when Hatchling came back, with how many commands were lost and nothing else. It's written as the receipt is made, before the note goes, and not again for one held over a later restart. The app shows it as its own thread. Tests: `in_flight::tests::activity_is_told_a_count_of_lost_commands`, `conversation_store::tests::a_run_that_never_finished_is_told_as_its_made` and `what_was_kept_at_the_start_is_read_once` (broker); `ui::tests::a_run_hatchling_stopped_is_activity_by_its_count_of_lost_commands` and `every_subagent_event_has_its_feed_state` (core); the live adapter's "a run Hatchling stopped while it answered is a thread of its own" (app).
- **Slice 3, the lock drill** ([lock-with-a-room-job.md](../evidence/lock-with-a-room-job.md)): on a real install whose vault security keys protect, `lock` 5 seconds into a 75-second job in the Room stopped the service, which ended the job with its run (the Room supervisor took SIGTERM); the service's stop step closed the room disk at 17:06:37.73, `lock` confirmed it closed and said *Locked* by 17:06:37.78, and the service came back locked. What it says covers the job as part of the agent stopped, and doesn't name a job it ended. Unlocked, the run was one `run_interrupted` event with `"lost":1`, and the agent, asked about the command by its words, said it was lost. No code changed; the drill found [#1237](https://github.com/undergroundrap/hatchling/issues/1237).
- **The restart drill** ([restarts-with-a-room-job.md](../evidence/restarts-with-a-room-job.md)), on the same install: the spawner, the Keeper and the egress authority killed in turn, then the service restarted, each with a job running in the Room. Each time the service was back locked within about 6 seconds with the room disk closed, the job was reported lost, and nothing ran again. It found [#1270](https://github.com/undergroundrap/hatchling/issues/1270), fixed.

How each criterion is met:

- **Killed mid-job:** `tests/spawner_ends.rs`, `a_run_cut_off_by_its_killed_spawner_is_a_receipt_at_the_next_start`, kills the real spawner under a run that has a Room command noted, and checks both the state the store gives for its name and the Activity event; `room_ops`' tests, above, check what asking is answered from it. Its command is noted, not run, as a Room takes root; the drill did it with a real one.
- **Survive and are bounded:** the same test and the drill; `conversation_store::tests::a_slot_never_holds_another_runs_record` lets the oldest exchange's record go past what a conversation holds, and `run_record::tests::past_its_entries_an_effect_is_counted_by_kind` and `past_its_bytes_an_effect_is_counted_by_kind` (core) bound each record.
- **Each guard:** hand-breaks, all caught: 13 in [#1190](https://github.com/undergroundrap/hatchling/pull/1190), 34 in [#1194](https://github.com/undergroundrap/hatchling/pull/1194), 12 in [#1195](https://github.com/undergroundrap/hatchling/pull/1195) and 7 in [#1196](https://github.com/undergroundrap/hatchling/pull/1196). Each one's mutation run left no mutant missed (the one #1194's first run missed was caught once the run launcher's tests ran too).

## Notes

- WO-034's proofs this builds on: [real-install-drill.md](../evidence/real-install-drill.md) (the room disk can't be closed under a running job; the workspace survives restarts), and its listed tests for session expiry and the session ended before a close or wipe.
