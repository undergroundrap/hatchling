# WO-073: An answer's line says what changed after the last command

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-core` (what counts as changed and not run since, the count on the wire), `crates/hatchling-broker` (the run's journal), `crates/hatchling-agent` (its own check, on the same rules), `frontend/` (the line under an answer)
**Issue:** [#917](https://github.com/undergroundrap/hatchling/issues/917)
**Trust boundary:** yes <!-- the broker says something new under an answer, which the cell must not be able to set or clear by its word -->

## Problem

An agent runs its tests, changes the code once more, and says that the tests pass. They did, on files that aren't there any more. The agent is told so before its answer is taken, but it can still say the wrong thing, and the owner has only its word.

#917 asked for a receipt: the broker records what ran, with a fingerprint of the files it ran on. What the broker can truly vouch for is narrower:

| Fact | Whose word |
|---|---|
| The order: which writes, edits and commands went through, one after another | The broker's own: each one passes through it |
| How a command ended | The Room's supervisor |
| What is in the files | The Room's supervisor |

The supervisor runs inside the Room, as the same user as the commands the agent starts. A command can change files while they're read. So a fingerprint of the files would be a claim made inside the Room, and shown as the broker's it would promise more than it can keep. The order needs no trust in the Room, and it catches the mistake that happens.

## Scope

**In scope:**
- **The count.** A run's `did` (WO-053) gains `unrun`: how many scripts the run wrote or edited since it last started a command, as counted below. A count, never which. Left out when it's 0.
- **What counts.** A script is a file with an ending the Room can run. Git, simple commands that look at files or move them (`cat`, `mv`), and a shell line of nothing else leave the count, unless their words name another program to run (`find -exec`, `git rebase -x`). Any other command may have used what was changed before it, so it clears the count. A script the run takes away or puts back, by name, isn't counted.
- **One set of rules.** The agent's own check and the broker's count use the same code, in `hatchling-core`.
- **The app's line** says it: "Did: wrote 3 files and ran 2 commands in its computer · changed 1 script, and after that ran no command there but git and simple ones like cat". It says what the broker saw, not what that means: it stays true when a git hook ran the script, when a command that was already running picked it up, and when a later run tests it.
- **Code the Room can't run** ([#1452](https://github.com/undergroundrap/hatchling/issues/1452)). It isn't a script, so it isn't in the count, and no command clears it, not even one that deletes the file: a command's words don't say what became of it, so the line says only that such code was changed, and never how many files, since a command may have changed more. The broker keeps it by the same record and tells the owner after the answer, as a notice of Hatchling's own: "While working on this, the agent changed Rust code. Its computer can't build, run or test Rust, so try that code yourself before you rely on it." That needs nothing new on the wire. What no answer told of, since its run failed, was cut off, or had its answer replaced, is told after the next one in the conversation. The next run is told of that before the owner's message, which holds nothing up. The agent is told of its own before its answer is taken, once for such code and once for JSX and TSX, by holds of their own: a chat's answer can be held seven times at most, where it was five. An answer held for this alone isn't lost when the model's server then fails.

**Not in scope:**
- **A fingerprint of the files,** for the reason above.
- **Scripts changed by a command,** such as `sed -i` or `git pull`. The broker doesn't see them. The Room could report them, worded as its report (a candidate, once this is measured).
- **Changes made by another run** in the same Room. Each answer's line is about its own run.
- **Marking the claim itself.** An answer that cites its run is [#811](https://github.com/undergroundrap/hatchling/issues/811)'s.
- **Saying that something was tested.** No line says so, and its absence says nothing.

## Acceptance criteria

- [ ] A run that writes a script, runs it, and edits it again has `unrun` 1 in its summary, whatever its answer says. The app's line says so.
- [ ] One that runs a command after its last change has none, and the line says nothing of it.
- [ ] `cat a.py` and `git diff 2>&1 | head` leave the count. `python3 a.py`, `./test` and `echo "$(python3 a.py)"` clear it.
- [ ] A command the Room didn't answer for, which may have started, clears it.
- [ ] The count holds past the record's bounds. Past 256 scripts it says there are at least that many.
- [ ] Measured with a free model on jobs made to tempt it: how often an answer claims what wasn't run, and how often the line says so.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0,** on each changed `.rs` file.
- [ ] `cd frontend && npm ci && npm run check`.
- [ ] The schema and the app's types generated from it are committed.
- [ ] Docs that describe the changed behavior are updated in the same change: the local API's `run_summary`.

## Threat model

| Attack | What stops it |
|---|---|
| The agent says that its tests pass, after a later change | The broker counts the change and the commands itself, and says so under the answer |
| The agent sets or clears the count by its word | No request carries it. It comes from the writes, edits and commands the broker served. |
| The agent clears it with a command that does nothing, such as `python3 -c pass` | Not stopped. The count can be missing when it should be there. |
| A git hook, a pager or a filter runs the script, and the line says otherwise | The line says that git and simple commands were left out, and the docs say why |
| A script's name says something to the owner | The line has a count and no names |
| A run makes thousands of changes, or a line with thousands of words, to tie up the broker | At most 256 scripts are told apart, and a request's size is bounded |
| The owner reads the line's absence as "tested" | Nothing in the app or its docs says so, and the docs say what it leaves out |

## Evidence

Filled in at close.

## Notes

- **Why git leaves the count:** an agent that edits, commits and says that its tests pass is the mistake this is for. Most commits run no hook, and the broker can't tell which do.
- **Why the app doesn't say "not tested":** the broker knows that a command was started, not what it checked.
