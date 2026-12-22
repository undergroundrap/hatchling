# WO-067: Code to a standard by default

**Status:** QUEUED
**Area:** `scripts/room-image.sh` and its locks (the Room's tools), `packaging/skills/` (a playbook skill), `crates/hatchling-broker` (the review and the check after a run, and the mark on the answer), `crates/hatchling-core` (the mark's fields), `frontend/` (the mark on the answer, the setting), `bench/` (tasks)
**Issue:** [#998](https://github.com/undergroundrap/hatchling/issues/998)
**Trust boundary:** yes <!-- the Room image's supply chain grows, and the broker's mark on an answer must be one the cell can't forge -->

## Problem

An owner asks the agent to build something, and it writes code in the Room. Today, whether that code is formatted, linted, typed and tested, and committed with messages a reader can follow, depends on two things:
- **The model**, which is held to nothing.
- **The project.** A coding agent is held to a repository's own hooks, linter configuration and gate where they exist. Most owners' projects carry none.

Tests are the sharpest case. A test can run every line and check nothing, and an owner who can't read it would never know. An owner who can't judge code can't tell when quality slipped. An experienced owner gets it only by setting up that environment by hand.

The Room has git, Python 3.13 and Node 24. It has no compiler and no npm, and no formatter, linter, type checker, coverage tool or mutation tester. Nothing says what "done" means for code, and an answer that says the work is done is taken at its word.

Instructions in a prompt don't close this. They're followed most of the time, and less often on the small local models Hatchling is meant to run well on. A check that refuses, run by something other than the model, holds every time.

So this work order gives every agent the environment a careful engineer's machine has:
- the tools;
- a strict setup for a new project;
- tests whose worth is measured;
- a commit-message check;
- a review by a second agent that didn't write the code;
- a check the broker runs before the answer is believed.

## Scope

**In scope:**
- **The Room's tools,** pinned:

  | | Python | TypeScript and JavaScript |
  |---|---|---|
  | Format and lint | ruff | ESLint and a formatter |
  | Types | a strict type checker | the TypeScript compiler |
  | Coverage | coverage.py | c8 |
  | Mutation | mutmut | StrykerJS |

  Each is pinned by hash in the image's locks, listed in its SBOM, and read by the release checklist's advisory scan. None reaches the network from the Room. The image's size before and after is recorded, and which type checker for Python is decided on that measure.
- **A signed playbook skill, "write code"** (WO-046's manifest v2), shipped with the others in `packaging/skills/`. For a project with nothing set up, it sets up:
  - the formatter;
  - a linter with limits on a function's length and complexity and on a file's length;
  - strict type checking: `strict` in `tsconfig.json`, and the type checker's strict mode for Python;
  - a test runner, with unit tests beside new code;
  - an end-to-end test for each way in: a command-line program is run with real arguments, a server is called over loopback;
  - one `check` command that runs them all.

  The skill's text tells the agent what the project's check is, that done means it passed, and how a careful senior engineer works: the problem understood before the code, edge cases and failures handled, small modules, names that say what they hold. It's the only prompt text this work order adds.
- **Tests that prove something.** The check measures them, not only runs them:
  - **Coverage of the changed lines:** every line the run added or changed is run by a test, or the check fails and names the lines.
  - **Mutation on the changed lines:** each line the run changed is mutated, and a mutant no test catches is listed. The agent kills it with a test, or says why it can't be caught. The run is bounded by time. One that runs out is marked unfinished, never passed.
  - **An end-to-end test for each way in:** the check finds one that runs the program's real entry point, and it passes.
- **A review by a second agent.** Before the check, a subagent that sees only the task and the change reviews it, without the writing agent's reasoning. It looks for bugs, missed edge cases, weak tests and design. The writing agent fixes what it found or answers it, and the findings and their answers are kept with the run. The review informs; the check decides.
- **An existing project's conventions win.** A project may have its own linter or type checker configuration, commit convention, test runner or hooks. It's used as it is: the skill adds nothing to it and replaces nothing. Coverage and mutation of the changed lines still run where the project's language has the tools.
- **Commits:** in a project the skill set up, a commit whose message isn't `type(scope): summary` is refused, with a type from the Conventional Commits list, and the agent is told the form. The hook is installed from a read-only path in the image, not written into the project's `.git`.
- **The check after a run.** When a run changed files in a project the skill set up, the broker runs the project's checks in the Room once the run ends, as a Room job of its own. It uses the skill's fixed commands, never the project's own scripts, and records the result with the run.
  - **The answer is marked** when:
    - the check failed;
    - a change came after the last check;
    - mutation didn't finish;
    - the run changed the project's checks: a rule turned off, strictness lowered, a limit raised, the hook removed, a test deleted or skipped.

    The failing output is a click away. The mark is the broker's: the cell can neither write nor clear it.
  - **In a project with its own conventions,** the broker runs that project's check command if it names one, and the mark says the check is the project's own.
- **A setting:**
  - on by default for new projects;
  - off for one project, or in Settings for all;
  - a quick mode that skips mutation and the review, said as such on every answer it marks.

  Turned off, nothing is added, no check runs and no mark is shown.
- **The bench measures it.** WO-045's task suite gets three tasks, each run on at least one local and one hosted model:
  - a small Python app built in an empty folder;
  - a small TypeScript app built in an empty folder;
  - a change to an existing project with its own conventions.

**Not in scope:**
- **Rust and other languages.** The Room has no Rust toolchain, and adding one is a size decision of its own (a candidate).
- **End-to-end tests in a browser.** The Room has no browser of its own; a candidate.
- **Making a failed check block the answer.** The mark informs the owner; the owner decides.
- **Changing an existing project's setup,** even to the kit's standard, unless the owner asks.
- **Pushing commits anywhere.**

## Acceptance criteria

- [ ] A real-cell test shows each tool at its pinned version in a fresh Room. Each is in the image's SBOM, and the release scan reads it. The image's growth is recorded.
- [ ] The agent is asked to build a small Python app, and a small TypeScript app, in an empty folder. Each result:
  - passes the formatter, the linter with its limits, strict type checking, and its unit and end-to-end tests;
  - has every changed line covered and every mutant of them caught or explained, as the broker's check after the run reads them;
  - has every commit message in the scoped form.

  The bench measures this on a local and a hosted model, and records the counts.
- [ ] A test that runs code but asserts nothing leaves its mutants uncaught, and the answer is marked. The bench has a fixture for it.
- [ ] A change with an uncovered line is marked, naming the line. So is an entry point with no end-to-end test.
- [ ] The second agent's review sees the task and the change only, by a test. Its findings and the writing agent's answers are kept with the run and shown on the answer.
- [ ] In a project with its own linter configuration, commit convention and test runner, the skill adds and changes none of their files. The broker's check is the project's own, and is marked so.
- [ ] An answer that says the work is done is marked when the broker's check failed, or a change came after it. A real-cell test shows the cell can't set or clear the mark, through any tool or file.
- [ ] A run that turns off a lint rule, lowers type strictness, raises a limit, removes the hook, or deletes or skips a test shows that on its answer, each by a test.
- [ ] A commit with an unscoped message is refused in a project the skill set up, and the agent's next try in the scoped form succeeds.
- [ ] Mutation that runs out of time is marked unfinished, by a test.
- [ ] With the kit turned off in Settings or for one project, nothing is added, no check runs and no mark is shown. Quick mode is said on every answer it marks.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Its pre-flight refuses the run if any changed non-test function isn't called by name from a test (the delegation check). Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`.
- [ ] If `frontend/` changed: `cd frontend && npm ci && npm run check`.
- [ ] If wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed. (The `ProtocolAdapter` contract in `frontend/docs/PROTOCOL-LOCK.json` is frozen: changing it is a decision this WO must state and a maintainer must approve, never a regeneration to make a check pass.)
- [ ] Docs that describe the changed behavior are updated in the same change: the Room's tools, the skill, the review, the mark and the setting.

## Threat model

| Attack | What stops it |
|---|---|
| A new tool, or one of its dependencies, is malicious or becomes so | Each is pinned by hash and built into the image offline, listed in the SBOM, and scanned for advisories at every release. The Room gives it no network. |
| The agent fakes a passing check, by editing the project's check script to succeed or writing a result file | The broker runs the skill's fixed commands, not the project's scripts, as its own Room job after the run. Their exit status and output still come from the Room, where a program the agent left running has the same user as the tools, so this needs more before the mark can be trusted: see "Found before building". |
| The agent weakens the checks instead of meeting them: a rule turned off, strictness lowered, a limit raised, the hook removed, a test deleted or skipped | The broker compares the project's check configuration and its tests before and after the run, and the answer says what was loosened. |
| The agent writes tests that pass without testing anything | Mutation of the changed lines: a test that asserts nothing catches no mutant, and the answer is marked. |
| The project's own files steer the reviewing agent, for example a comment that tells it to approve | The review's findings inform and never pass a check, and the broker's check runs either way. The reviewer reads the project as untrusted data, as every run does. |
| A crafted file in the project crashes or hangs a tool in the broker's check | The check runs in the Room under the Room's limits and a timeout. A check that can't finish is marked as not run, never as passed. |
| The mark is used to carry text into the owner's view | The broker builds the mark from fixed fields. Tool output and the review are shown as untrusted text, in the place the Room's output already is. |

## Evidence

Filled in at close.

## Found before building

The Room and the tools were looked at on 2026-12-22, against this text. What has to change before it's built:

- **What a check in the Room can show.** The broker's own word is which command it asked for, that it came after the run's last operation, how long it ran and whether it was stopped. The exit status and the output are the Room's word. Until the check has a fresh Room, a read-only copy and a user of its own for the tools, the mark says "Hatchling ran its check; its computer reported ...", and never "verified".
- **Mutation:** mutmut starts process pools, which don't work in the Room. StrykerJS is too large for what it gives.
- **A server over loopback** can't be started in the Room: it refuses `bind` and `listen`.
- **A project's own git hooks** don't run in the Room, whose workspace is `noexec`. Only a hook on the image's own path does.
- **A limit on a file's length** isn't a rule ruff has.
- **On by default:** the checks can be. The skill can't, as a skill is off until the owner turns it on.
- **The SBOM and npm:** npm packages are listed in it as `generic`, and the release scan passes over those without a word. That has to be fixed before the first npm tool.

## Notes

- **Why checks rather than instructions:** Hatchling holds a model to rules by code where it can, so the model's attention goes to the task. A check holds on every model; a prompt line doesn't.
- **Why mutation as well as coverage:** coverage says a line ran; mutation says a test would notice if it were wrong. Hatchling's own gate holds itself to the same pair, on the changed lines, at a kill floor of 1.0.
- **Why a second agent:** judgment (design, edge cases, whether the right problem was solved) can't be a linter rule. A reviewer that didn't write the code, and can't see the reasoning that led to it, catches what the writer talked itself past. Hatchling's own changes are reviewed this way before their gate.
- **Why an existing project's conventions win:** the kit is for owners who have none. An experienced owner's project already says how it wants to be worked on, and the agent should follow it, not convert it.
- **What it depends on:**
  - the Room's job records (WO-044), and Activity's record of each Room command ([#599](https://github.com/undergroundrap/hatchling/issues/599)), for the check after a run;
  - WO-046's signed skills, for the playbook;
  - subagents, for the review;
  - WO-045's task suite, to measure it.
