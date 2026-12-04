# WO-067: Code to a standard by default

**Status:** QUEUED
**Area:** `scripts/room-image.sh` and its locks (the Room's tools), `packaging/skills/` (a playbook skill), `crates/hatchling-broker` (the check after a run, and the mark on the answer), `crates/hatchling-core` (the mark's fields), `frontend/` (the mark on the answer, the setting), `bench/` (tasks)
**Issue:** [#998](https://github.com/undergroundrap/hatchling/issues/998)
**Trust boundary:** yes <!-- the Room image's supply chain grows, and the broker's mark on an answer must be one the cell can't forge -->

## Problem

An owner asks the agent to build something, and it writes code in the Room. Whether that code is formatted, linted, typed, tested and committed with messages a reader can follow depends today on two things:
- **The model.** It's held to nothing.
- **The project.** A coding agent is held to a repository's own hooks, linter configuration and gate where they exist, and most owners' projects carry none.

An owner who can't judge code can't tell when quality slipped. An experienced owner gets it only by setting up that environment by hand.

The Room has git, Python 3.13, Node 24 and gcc, but no formatter, linter or type checker. Nothing says what "done" means for code, and an answer that says the work is done is taken at its word.

Instructions in a prompt don't close this. They're followed most of the time, and less often on the small local models Hatchling is meant to run well on. A check that refuses, run by something other than the model, holds every time. This work order gives every agent the environment that a careful engineer's machine has: the tools, a strict setup for a new project, a commit-message check, and a check the broker runs before the answer is believed.

## Scope

**In scope:**
- **The Room's tools, pinned:**
  - for Python, ruff (format and lint) and a strict type checker;
  - for TypeScript and JavaScript, the TypeScript compiler, ESLint and a formatter.

  Each tool is pinned by hash in the image's locks, listed in its SBOM, and read by the release checklist's advisory scan. None reaches the network from the Room. The image's size before and after is recorded, and which type checker for Python is decided on that measure.
- **A signed playbook skill, "write code"** (WO-046's manifest v2), shipped with the others in `packaging/skills/`. For a project with nothing set up, it sets up:
  - the formatter;
  - a linter with limits on a function's length and complexity and on a file's length;
  - strict type checking (`strict` in `tsconfig.json`; the type checker's strict mode for Python);
  - a test runner, with tests beside new code;
  - one `check` command that runs them all.

  The skill's text tells the agent what the project's check is and that done means it passed. It's the only prompt text this work order adds.
- **An existing project's conventions win.** A project with its own linter or type checker configuration, commit convention, test runner or hooks is used as it is. The skill adds nothing to it and replaces nothing.
- **Commits:** in a project the skill set up, a commit whose message isn't `type(scope): summary`, with a type from the Conventional Commits list, is refused, and the agent is told the form. The hook is installed from a read-only path in the image, not written into the project's `.git`.
- **The check after a run.** When a run changed files in a project the skill set up, the broker runs the project's checks in the Room once the run ends, as a Room job of its own. It uses the skill's fixed commands, never the project's own scripts, and records the result with the run.
  - **The mark on the answer.** An answer is marked when:
    - its check failed;
    - a change came after the last check;
    - the run changed the project's check configuration: a rule turned off, strictness lowered, a limit raised, the hook removed.

    The failing output is a click away. The mark is the broker's: the cell can neither write nor clear it.
  - **In a project with its own conventions**, the broker runs that project's check command if it names one, and the mark says the check is the project's own.
- **A setting:**
  - on by default for new projects;
  - off for one project, or in Settings for all;
  - turned off, nothing is added, no check runs and no mark is shown.
- **The bench measures it.** WO-045's task suite gets these tasks, each run on at least one local and one hosted model:
  - a small Python app built in an empty folder;
  - a small TypeScript app built in an empty folder;
  - a change to an existing project with its own conventions.

**Not in scope:**
- **Rust and other languages.** The Room has no Rust toolchain, and adding one is a size decision of its own (a candidate).
- **Making a failed check block the answer.** The mark informs the owner; the owner decides.
- **Changing an existing project's setup**, even to the kit's standard, unless the owner asks.
- **Pushing commits anywhere.**

## Acceptance criteria

- [ ] A fresh Room has each tool at its pinned version, by a real-cell test. Each is in the image's SBOM, and the release scan reads it. The image's growth is recorded.
- [ ] Asked to build a small Python app, and a small TypeScript app, in an empty folder, the agent's result:
  - passes the formatter, the linter with its size and complexity limits, strict type checking and its tests, as the broker's check after the run reads them;
  - has every commit message in the scoped form.

  Measured by the bench on a local and a hosted model, with the counts recorded.
- [ ] In a project with its own linter configuration, commit convention and test runner, the skill adds and changes none of their files, and the broker's check is the project's own and is marked so.
- [ ] An answer that says the work is done is marked when the broker's check failed, or a change came after it. A real-cell test shows the cell can't set or clear the mark, through any tool or file.
- [ ] A run that turns off a lint rule, lowers type strictness, raises a limit or removes the hook shows that on its answer. Each is tested.
- [ ] A commit with an unscoped message is refused in a project the skill set up, and the agent's next try in the scoped form succeeds.
- [ ] Turned off in Settings or for one project: nothing is added, no check runs, no mark is shown.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Its pre-flight refuses the run if any changed non-test function isn't called by name from a test (the delegation check). Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`.
- [ ] If `frontend/` changed: `cd frontend && npm ci && npm run check`.
- [ ] If wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed. (The `ProtocolAdapter` contract in `frontend/docs/PROTOCOL-LOCK.json` is frozen: changing it is a decision this WO must state and a maintainer must approve, never a regeneration to make a check pass.)
- [ ] Docs that describe the changed behavior are updated in the same change: the Room's tools, the skill, the mark and the setting.

## Threat model

| Attack | What stops it |
|---|---|
| A new tool, or one of its dependencies, is malicious or becomes so | Each is pinned by hash and built into the image offline. Each is listed in the SBOM and scanned for advisories at every release. The Room gives it no network. |
| The agent fakes a passing check, by editing the project's check script to succeed or writing a result file | The broker runs the skill's fixed commands, not the project's scripts, as its own Room job after the run, and reads their exit status itself. Nothing the cell writes is read as a result. |
| The agent weakens the checks instead of meeting them: a rule turned off, strictness lowered, a limit raised, the hook removed | The broker compares the project's check configuration before and after the run, and the answer says what was loosened. |
| A crafted file in the project crashes or hangs a tool in the broker's check | The check runs in the Room under the Room's limits and a timeout. A check that can't finish is marked as not run, never as passed. |
| The mark is used to carry text into the owner's view | The mark is built by the broker from fixed fields. Tool output is shown as untrusted text, in the place the Room's output already is. |

## Evidence

Filled in at close.

## Notes

- **Why checks rather than instructions:** Hatchling holds a model to rules by code where it can, so the model's attention goes to the task. The same applies here: a check holds on every model, and a prompt line doesn't.
- **Why an existing project's conventions win:** the kit is for owners who have none. An experienced owner's project already says how it wants to be worked on, and the agent should follow it, not convert it.
- **What it depends on:**
  - the Room's job records (WO-044), and Activity's record of each Room command ([#599](https://github.com/undergroundrap/hatchling/issues/599)), for the check after a run;
  - WO-046's signed skills, for the playbook;
  - WO-045's task suite, to measure it.
