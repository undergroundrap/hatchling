# WO-044: The Room's work outlives a restart: kept job records, receipts, and lock drilled with work running

**Status:** IN-PROGRESS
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
| A restart quietly drops a job that was running | The note is written before the job is started, so a job that ran always has one; a note left at start is always made a receipt. |

## Design

- **A sealed note of each job in flight.** Before the broker hands an admitted `run` to the spawner, it writes a note: the conversation, the run, the job's name, its command (vault-checked, bounded) and when it was asked. It's one sealed entry in the conversation store, under the vault's key, written before the start so a job that ran always has one (the claim-before-start rule the background clock uses). When the spawner says the job ended, or its session ends and its jobs with it, the note is cleared and the job is in the run's record (below).
- **The run record names each job** (`Effect::RoomJob`: name, command, how it ended or that it was still running), so WO-053's continuation and the record tool see it too. This is WO-053's "a record names each Room job still running", built here.
- **At start, a note left is a receipt.** Before it serves, the broker reads the notes an earlier broker left: each job was still running when Hatchling stopped. It's kept as a record of its own in that conversation, the job marked lost, *Hatchling stopped while it ran*, with when it was asked and when Hatchling came back. Then the notes are cleared. This runs once per start, like the clock's interrupted runs.
- **Asked after by name**, a run is answered from its own session's jobs as today, then from its conversation's records: an ended job as it ended, a lost one as `Lost` with why. The wire's `RoomResult::Lost` and `Ended` already say both; no session-protocol change.
- **In Activity**, one content-free event per receipt: the conversation's run, how many jobs were lost and when Hatchling came back. That's a new Activity event: a UI-protocol change, stated here for the maintainer's approval.
- **`lock` with a job running** is drilled on a real install whose vault a security key protects (the demo, with the owner's key), and what it does is recorded. No code changes are planned for it unless the drill finds one.

**Slices:** (1) the in-flight notes, the record's `RoomJob`, receipts at start and asking by name; (2) the Activity event; (3) the lock drill.

**Approved by the maintainer, 2026-12-12,** as written here, the Activity event included.

## Acceptance criteria

- [ ] A job running when the spawner is killed is reported as lost, with why, when asked after by name once it's back, and in the owner's Activity; a test kills the spawner mid-job and checks both.
- [ ] Job records survive a spawner restart and a reboot, and are bounded (old ones are let go, with a limit a test checks).
- [ ] On a real install whose vault a security key protects, `lock` with a job running in the Room: what happens to the job, what `lock` says, and that the room disk is closed before it says *Locked*, recorded in evidence.
- [ ] Each new guard fails its test when removed.

## Gates

See [TEMPLATE.md](TEMPLATE.md#gates).

## Evidence

Filled in at close. As each slice lands:

- **Slice 1a, the record names each command** (`Effect::RoomJob`, its `JobState`): noted as the Room answers its start (as unknown when the Room didn't answer whether it started), its words quoted where a shell would read them otherwise, and settled in place when a check or a stop says how it came out. Its command and why it was lost are bounded and checked against the vault as the record's other strings are, and the command by its words as asked too, so a secret its quoting changed or its cut hid is found. Tests: `run_record::tests::a_command_is_settled_in_place`, `a_commands_strings_are_bounded_and_withheld`, `a_settle_past_the_bytes_lets_the_last_go`, `a_command_reads_as_its_kind_and_state`, `a_commands_words_are_withheld_by_its_name` (core); `a_command_is_kept_as_its_words_quoted`, `a_command_is_noted_as_it_starts`, `a_command_asked_after_is_settled_in_place`, `a_command_with_a_secret_is_withheld` (broker).

## Notes

- WO-034's proofs this builds on: [real-install-drill.md](../evidence/real-install-drill.md) (the room disk can't be closed under a running job; the workspace survives restarts), and its listed tests for session expiry and the session ended before a close or wipe.
