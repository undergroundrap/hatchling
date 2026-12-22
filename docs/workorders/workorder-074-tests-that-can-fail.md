# WO-074: The agent sees its tests fail before it trusts them

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-agent` (a tool and a reminder)
**Issue:** [#922](https://github.com/undergroundrap/hatchling/issues/922)
**Trust boundary:** no <!-- one ordinary command in the Room, under the grant and the limits commands have -->

## Problem

A test can look right and pass whatever the code does. Its setup never reaches the case, it checks a value past the limit that matters, or another rule hides the one it's for. Nothing tells the agent, so "I added a test" can mean nothing, and the owner can't see the difference.

## Scope

**In scope:**
- **A tool, `try_breaks`.** The agent names the project's folder, the command that runs its tests, and 1 to 10 small breaks of the code: a file, the text to take out, the text to put there. For each it's told whether the tests caught it, and what they said last.
- **Copies only.** A script copies the folder within the Room, to the session's scratch, and breaks the copy. The project is never changed, so a run that's stopped halfway leaves no broken file behind.
- **What proves nothing is told as nothing.** Tests that fail without any break, a break after which the file can't be read, and one there was no time for are never counted as caught.
- **Everything that can't be used is told at once,** before any break is tried.
- **A reminder.** A chat's answer is held once when the run wrote or changed tests and hasn't tried breaks since, in the same note as what it changed and didn't run (#917).

**Not in scope:**
- **Breaks picked by code.** The agent knows what its test is for. Picking them from the diff is WO-067's, whose check runs apart from the agent.
- **A mark the owner can trust.** The script runs in the Room, as the agent's commands do, so its result is the agent's evidence and not the broker's. That's WO-067's too.
- **Projects over 200 MB,** and tests that need files outside the folder by a whole path.

## Acceptance criteria

- [ ] Of a break the tests notice, one they don't, one that can't be read and one that hangs them, each is told as what it is.
- [ ] The project's files are the same after, and no copy is left. What the tests left running is ended before the next break.
- [ ] A path that leads out of the folder, by `..` or by a link, isn't broken.
- [ ] A Python file broken by a text of the same length is seen as changed, though Python kept what it had compiled.
- [ ] The answer of a run that wrote tests and tried none is held once. It isn't after `try_breaks` was started.
- [ ] Measured with a free model, on jobs where the obvious test passes whatever the code does: how often the test it hands over can fail, before and after.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0,** on each changed `.rs` file, and hand-made breaks of the script.

## Evidence

Filled in at close.

## Notes

- **A failure isn't always the right one.** Tests also fail for a missing name or a wrong import. The agent is shown what they said last and told to read it. Code can't tell the two apart in general.
- **Why one command:** the tool asks for nothing new. The broker records it as any command, with the tests' own command in its words, and the Room's limits end it.
