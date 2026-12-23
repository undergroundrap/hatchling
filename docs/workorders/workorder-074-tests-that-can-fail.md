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
- **Breaks picked by the script, for Python.** The agent can name files, or one function, instead of writing breaks out. Up to 10 are picked from the code's own syntax tree: limits moved by one, errors no longer raised, `and` and `or` swapped, comparisons and sums turned, results left out, conditions turned. Each function gets some before any has many, the most telling first. What no test could notice is left out: a limit where the code only picks the larger of two, what asks where the code runs, code that says it isn't written yet. A small model names a file more reliably than it copies a text exactly.
- **Copies only.** A script copies the folder within the Room, to the session's scratch, and breaks the copy. The project is never changed, so a run that's stopped halfway leaves no broken file behind.
- **What proves nothing is told as nothing.** Not counted as caught: any break when the tests fail without one, before or after; a break after which a file of Python, JavaScript, JSON or shell can't be read; and one there was no time for.
- **The copy stands in for the project.** Where its files, its links or the command name the project's folder by its whole path, the copy's is put there, or the tests would try the code that isn't broken.
- **A failure that's hidden is looked for.** A `bash` line with a pipe fails when any part does. What the tests said is shown for a break they missed too, and they are run once with the whole file gone: if they still pass, the command hides failures, or the tests don't use the copy's file, and the agent is told so.
- **Everything that can't be used is told at once,** before any break is tried.
- **What got past is kept, by the script and not by the agent's memory.** A break the tests missed is written down, with the lines round it, in `/workspace/.hatchling/`, and not in the project. When that file is broken again, in the same chat or months later, it's tried again: before the others while it still gets past, after them once it was caught. At most 5 at a time, and 40 kept. One whose code is gone is dropped, and so is one that got past three times: nobody may be able to notice it.
- **Code that asks which machine it's on.** Where a break was missed in a function of Python that asks for the platform, a setting or the clock, the agent is told what it asks for, and to make that an argument a test can choose, or to say that it wasn't tried here.
- **A reminder.** A chat's answer is held once when the run wrote or changed a file of tests, by its name, and hasn't tried breaks since, in the same note as what it changed and didn't run (#917).

**Not in scope:**
- **Breaks picked for other languages.** The Room has a reader for Python's syntax and none for the others. The agent writes those breaks out.
- **Breaks picked from what a run changed.** That's WO-067's, whose check runs apart from the agent.
- **A mark the owner can trust.** The script runs in the Room, as the agent's commands do, so its result is the agent's evidence and not the broker's. That's WO-067's too.
- **Projects over 150 MB.** The Room's scratch holds 512 MB, and two copies are kept at a time.
- **Tests that write outside the project.** They do so as they would when run by hand. Each run gets a folder of its own for passing files.

## Acceptance criteria

- [ ] Of a break the tests notice, one they don't, one that can't be read and one that hangs them, each is told as what it is.
- [ ] Tests that fail only because of what an earlier run left behind catch nothing.
- [ ] The project's files are the same after, and no copy is left. What a script that was stopped midway left is taken away by the next one. What the tests left running in their own group is ended before the next break.
- [ ] Tests that name the project by its whole path try the copy. Of those that get to the project's own files another way, the agent is told that they pass without the file.
- [ ] A path that leads out of the folder, by `..` or by a link, isn't broken.
- [ ] A Python file broken by a text of the same length is seen as changed, though Python kept what it had compiled.
- [ ] For a file of Python named without breaks, limits, errors, comparisons and results are broken where they are, in every function before many in one. What isn't Python, or has nothing to break, is told.
- [ ] A break that got past is tried again when its file is broken next, also after its place in the file moved. It's kept once caught, and dropped when its code is gone or it got past three times.
- [ ] Of a break missed in code that asks for the machine, the agent is told what it asks for.
- [ ] The answer of a run that wrote tests and tried none is held once. It isn't after `try_breaks` tried some.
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
