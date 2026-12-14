# WO-072: A compressed soak: a month of use in an hour, watching what grows

**Status:** IN-PROGRESS
**Area:** `bench/` (a soak driver and judge), `.github/workflows/` (a soak job), and whichever crates hold the timers listed below
**Issue:** [#1084](https://github.com/undergroundrap/hatchling/issues/1084)
**Trust boundary:** no <!-- a timer a soak may shorten can only be shortened, never lengthened or turned off -->

## Problem

Hatchling is meant to run for months, and no test runs it for longer than minutes. What grows slowly isn't seen: memory, open files, threads, processes left behind, logs and stores on disk, and the tokens each run costs.

Running an install for real days is slow, and on this machine it can't run beside the always-on demo. But most of what grows over months grows with use, not with hours: memory per chat, files per run, rows per memory pass, processes per Room command. So the soak plays a month of an owner's use in an hour or two and measures growth against the number of operations done.

What compressing use can't reach is what the clock drives: idle and time limits, schedules, retention by age, the memory loop's cadence. Hatchling has no clock a test can speed up, and about 45 long durations live in its non-test code. Each needs its own answer.

## Scope

**In scope:**

- **A soak driver** (`bench/`). Against an install with a scripted model that costs nothing, it does what an owner would, at speed: chats (new and continued), scheduled work, memory-loop passes, the agent's computer (commands, file reads, handovers), background runs, a pause and resume, and restarts of the service. It counts each kind of operation.
- **A sampler.** At fixed steps of operations, it takes the broker's, the agent's and the host's memory, open files and threads; the processes and cgroups left behind; the bytes each store and log holds on disk; and the tokens each run sent to the model.
- **A judge.** Each measure has a stated limit, or must level off: its growth per operation over the second half must be within a stated share of the first half's. One that keeps growing fails, naming what grew and by how much.
- **An idle stretch.** Minutes with nothing asked, measuring CPU time and wakeups per minute, so the cost of leaving it on can be stated per day.
- **A CI job** that runs the compressed soak on every release candidate and on demand, keeps its results as an artifact, and compares them with the last release's.
- **The timer inventory.** Every long duration in non-test code is listed in this work order's evidence with its treatment: a setting the soak may shorten (never lengthen), or a test of its own that it fires and that what it leaves behind is cleaned up.

**Not in scope:**

- **A real multi-day run.** It's done once before 1.0, to check that the compressed results hold, and recorded then. It isn't routine.
- **Putting failures into the run.** That's #1082.
- **Fixing what the soak finds.** Each finding gets an issue of its own.

## Acceptance criteria

- [ ] One command runs the compressed soak on a CI runner in under two hours, with no paid model and no network beyond the runner.
- [ ] Every measure listed above is sampled. A measure seeded to grow (a test that leaks a file per chat) fails the judge, naming the measure. A clean run passes.
- [ ] The idle stretch reports CPU time and wakeups per minute, and the run states them per day.
- [ ] The CI job runs on release candidates and on demand, keeps its results, and prints the change from the last release's for each measure.
- [ ] Every long timer in non-test code is listed with its treatment, and each treatment exists: a setting the soak shortens, or a passing test.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0** on each changed `.rs` file, if any: `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [ ] The driver's and judge's Python tests pass (`python3 -m unittest discover -s bench/tests`).
- [ ] Docs that describe the changed behavior are updated in the same change.

## Evidence

Filled in at close.

## Notes

- Two slices. The first is the soak: the driver, sampler and judge (`bench/hatchling_bench/soak.py`), the idle stretch, the `soak` workflow, and [docs/soak.md](../soak.md). Its first runs set the floors and allowances, which start as guesses. The second is the timer inventory, each timer with its treatment.
- The owner chose this design on 2026-12-14: a compressed soak routinely in CI, the clock-driven parts covered timer by timer, and one real long run before 1.0.
- Growth is judged per operation, not per hour, so a slow runner and a fast one judge the same.
- The driver reuses what CI's "install as a service" job already does, a release installed on a runner with a stand-in model, and the bench harness's way of driving the agent.
