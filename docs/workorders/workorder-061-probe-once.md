# WO-061: Check that a model calls tools once, not before every run

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (the egress relay, run launch), `crates/hatchling-agent` and `crates/hatchling-model` (the capability probe)
**Issue:** [#903](https://github.com/undergroundrap/hatchling/issues/903)
**Trust boundary:** yes <!-- the broker tells a cell something at launch, from what it forwarded -->

## Problem

Before every run, the agent asks its model a capability probe (`hatchling-prompt/src/probe.rs`): one short request offering a single tool, with a call required. A model that answers in text or calls something else can't drive the loop, so it's refused before a task starts. The check is right. Doing it before every run, for the same model on the same server, is not.

WO-060's traces put a number on it ([evidence](../evidence/wo060-runs-api.md)). Over 9 runs on the side install (gemma4:12b), the probe took 36 of the 100 seconds of model time: about 3 s a run once the model was loaded, and 12 s for the first. For a one-sentence question it was 3 s of a 5 s answer. Every chat answer and every scheduled run pays it.

## Scope

**In scope:**

- **The broker notes a pass.** It forwards the probe, so it sees the request and the model's reply. When the reply has status 200 and a tool call to the probe tool, it notes a pass for:
  - the request's destination (the model's server);
  - the model named;
  - whether thinking was asked off;
  - whether the request carried `max_tokens`. The probe learns a server that refuses the field, and a run told to skip the probe must still know that.
  Nothing the cell says is taken as a pass: only the bytes the broker forwarded and got back.
- **Kept in the broker's memory**, not on disk, for at most 24 hours. A broker restart probes again.
- **A run told the pass at launch.** When a pass holds for the run's model, server and thinking setting, the run's environment says so. The agent then skips the probe and keeps the `max_tokens` choice the pass recorded. With none, it probes as today.
- **Forgotten when the model fails.** A run that ends because the model doesn't call tools, misuses them, or answered with nothing (`ModelIncapable`, `ToolsMisused`, `ModelSilent`) forgets the pass for its model, so the next run probes again. So does switching the model or its server, since the key changes.
- **Measured:** the same harness tasks on the side install, with traces, before and after. The probe call is gone from every run after the first, and the time saved is recorded.
- **Docs:** `docs/model-thinking.md` and `docs/install.md` where they describe the probe, and the trust-boundary doc's line on what the broker tells a cell.

**Not in scope:**

- Changing the probe itself, or what counts as a pass.
- Keeping a pass across broker restarts.
- Skipping the probe for a model the broker never saw pass.

## Acceptance criteria

- [x] The first run of a model on a server probes it; the next runs of the same model, server and thinking setting don't, as their traces show. *On the side install, only the first of 10 traced runs began with the probe ([evidence](../evidence/wo061-probe-once.md)); `a_run_told_its_model_passed_asks_no_probe`.*
- [x] A pass is noted only from a probe the broker forwarded and the model's own reply calling the probe tool: a cell can't make a pass by what it sends, by a reply it fakes, or by a probe that a model answered in text. *`nothing_but_the_probe_answered_by_its_tool_is_a_pass` and its 11 cases; 7 hand-breaks.*
- [x] Switching the model or its server probes again, and so does a run after one that failed because the model doesn't call tools, misused them, or said nothing. *Keyed by server, model and thinking setting (`a_probe_its_model_passed_is_noted_with_its_bound`); `a_run_its_model_failed_forgets_the_models_pass`, `a_failure_forgets_its_models_passes_and_a_launch_is_told`.*
- [x] A pass lasts at most 24 hours, and none outlives the broker. *`a_pass_lasts_a_day`; kept in a process-wide map, never on disk.*
- [x] A server that refused `max_tokens` on the probe is still asked without it by a run that skipped the probe. *`a_run_told_its_model_passed_asks_as_the_probe_did`, `a_run_told_its_model_passed_asks_no_probe` (unbounded).*
- [x] Measured on the side install with traces: the probe's time saved per run, recorded in the evidence. *Median 5.7 s to 3.2 s for a one-sentence question, 6.2 s to 3.0 s for 37 × 41 ([evidence](../evidence/wo061-probe-once.md)).*

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`). *The sandbox pre-flight on both toolchains, and CI's `gate (1.98.1)` and `gate (1.85.0)` on this pull request.*
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2). *The sandbox gate, WSL2.*
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`. *`cargo mutants --in-diff`: 83 mutants, 0 missed, none excluded.*
- [x] **The security fix rules** (CONTRIBUTING.md#security-fixes): the attack named (a cell skipping the probe for a model that can't call tools), each defense hand-broken, and its boundary proven. *The threat model above; 13 hand-breaks caught.*
- [x] Docs that describe the changed behavior are updated in the same change. *`docs/model-thinking.md` (the capability probe, once a day), `docs/arch/trust-boundary.md`.*

## Evidence

[wo061-probe-once.md](../evidence/wo061-probe-once.md).

## Notes

- **Why the broker, not the agent:** a run is a fresh cell, so the agent can't remember a pass. And what the agent says it learned is its own word. The broker forwarded the bytes, so its record of a pass is what the model actually did.
- **Why skipping is safe:** the probe is a capability check, not a security control. Every tool call is still checked by the broker as before. A model that stops calling tools after a pass fails its run in a way the owner is told, and that run forgets the pass.

## Threat model

| Attack | Defense |
| --- | --- |
| **A cell makes the broker note a pass** for a model that can't call tools, so later runs skip the probe. | A pass is noted from the probe request the broker forwarded and the reply the model's server sent back, never from anything the cell says about it. The probe's tool and instruction are fixed text the broker checks. A reply answering in text, calling another tool, or with a status other than 200 is no pass. |
| **A cell skips the probe on its own.** | Nothing changes: a cell can already send any request it likes through its egress grant. Skipping the probe only spares its own run a check; the broker's checks on every tool call are unchanged. |
| **A model swapped behind the same name** after a pass. | At most 24 hours. Then a run whose model doesn't call tools, misuses them, or says nothing forgets the pass, and the next run probes again. |
