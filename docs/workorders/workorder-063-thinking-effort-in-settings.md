# WO-063: Thinking effort, chosen in Settings

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (`model_choice`, the run launch, `api_ops`), `crates/hatchling-core` (local API types), `frontend/` (Settings, the model picker)
**Issue:** [#877](https://github.com/undergroundrap/hatchling/issues/877)
**Trust boundary:** yes <!-- a local API action that changes what every run sends to the model's server -->

## Problem

How hard a model thinks changes what an answer costs, how long it takes, and how good it is. Models differ, and Hatchling shouldn't assume.

Slice 1 of #877 (#890) lets the operator set an effort level, in the root-owned settings (`HATCHLING_SCHEDULER_MODEL_REASONING`):
- the provider's default;
- off;
- or a level: `minimal`, `low`, `medium`, `high`, `xhigh`, `max`.

Every request then carries it as `reasoning.effort`. But only the operator can set it, by editing a file and restarting. The owner can already choose the model in the app (`SetModel`), with no file to edit and no restart. They can't choose how hard it thinks.

## Scope

**In scope:**
- **A local API action, `set_model_reasoning`,** the owner's alone. It chooses the effort for the model in use, or none to go back to the operator's.
  - It's kept in the broker-owned owner directory beside the model's choice (`model_choice`), by server and model: a choice made for one model isn't sent to another.
  - It's checked as one of `ModelReasoning`'s values when kept and when read, and the file is bounded.
- **`ModelState`** says the effort in use, the operator's, and the owner's choice when there is one (UI protocol v30).
- **Every run from the next on** sends the owner's choice for its model, in place of the operator's: chat runs, scheduled runs and the memory loop's seat, the capability probe included. WO-061's probe memory is keyed by thinking setting, so a change probes again.
- **A refusal is said plainly.** When the model's server refuses the effort chosen (Claude refuses off, for one), the run ends saying so. It names the setting to change, in the chat and in the run's record. It's never quietly sent without it.
- **The Settings page:** a control under the model picker with the default, off, and the six levels.
  - It says levels are a share of the answer's output limit on hosted models, so higher costs more, and that local models may heed only off (measured on gemma4:12b in #890).
  - It shows which one the operator set.

**Not in scope:**
- **Which levels each model supports.** OpenRouter's model list (`supported_efforts`) is hosted, and the broker reads model lists only from servers on this machine (`model_choice::available`). Reading a hosted list is a change to egress: a later WO.
- **An owner-set output limit (`max_tokens`) per model:** the rest of #877, its own WO if it's wanted.
- **An agent's own thinking setting** (`HATCHLING_AGENT_*`): the operator's.

## Acceptance criteria

- [x] The owner chooses an effort for the model in use in Settings. The next run's requests carry it as `reasoning.effort` (or off), as its trace shows (WO-060). Choosing none goes back to the operator's. *Every measured run's trace carried the effort chosen ([evidence](../evidence/wo063-thinking-effort.md)); `a_run_thinks_as_the_owner_chose`; the Settings control's tests.*
- [x] A choice is kept for its server and model. Switching model or server uses that one's own choice, or the operator's. Each change takes effect from the next run, with no restart. *`the_owner_chooses_how_hard_each_model_thinks`, `a_subagent_calls_the_model_in_use_as_the_owner_chose`; on the side install each choice took effect at the next run.*
- [x] Only the owner can choose: `set_model_reasoning` from anything else is refused `not_granted`, and nothing a cell sends can change it. A kept file that isn't a valid choice is ignored, said in the broker's log, and the operator's setting is used. *`only_the_owner_chooses_how_hard_the_model_thinks`; the corrupt-file case in `the_owner_chooses_how_hard_each_model_thinks`; hand-break "anyone may choose".*
- [x] A model that refuses the chosen effort ends the run saying which setting to change; the chat says so in plain words. *Live: GLM 5.4 refused off, and the chat said which setting to change ([evidence](../evidence/wo063-thinking-effort.md)); `a_server_that_refuses_the_request_is_said_as_refusing_it`, `a_task_request_refused_mid_run_is_said_as_refused`.*
- [x] Measured on the side install with a hosted model through OpenRouter (*DeepSeek V4.1 Flash, low and high, five runs each, in both orders: median thinking tokens 70 and 96; GLM 5.4 off, refused with the message ([evidence](../evidence/wo063-thinking-effort.md))*):
  - two levels, one task, five runs each;
  - the trace's thinking tokens and the time, for each;
  - and off on a model that refuses it, showing the message.

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`). *The sandbox pre-flight on both toolchains, and CI's `gate (1.98.1)` and `gate (1.85.0)` on each pull request.*
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2). *The sandbox gates, WSL2.*
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`. *`cargo mutants --in-diff` on #924 and #925, none surviving; the agent's run with its integration tests. Slice 2 changed no Rust.*
- [x] `cd frontend && npm ci && npm run check`. *716 unit tests, 316 live-adapter tests at 100%.*
- [x] Wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed. *v30, in #924.*
- [x] **The security fix rules** (CONTRIBUTING.md#security-fixes): the attacks below named, each defense hand-broken, and its boundary proven. *The threat model below; 9 hand-breaks in #924 and 7 in #925, each caught.*
- [x] Docs that describe the changed behavior are updated in the same change. *`docs/local-api.md`, `docs/model-thinking.md`, `docs/arch/protocol.md`.*
- [x] Before each pull request, a fresh-context review of its diff for edge cases, and the gated tree equal to the pull request's (#917's lesson). *Each review's findings, and each pull request's gated tree, in the evidence.*

## Evidence

[wo063-thinking-effort.md](../evidence/wo063-thinking-effort.md).

## Notes

- **Why per model:** levels mean different things to different models, and some refuse off. A choice made for a hosted model shouldn't reach a local one that would ignore it, or one that would refuse it.
- **Why the operator's stays:** the operator sets the server and its grants. The owner chooses within them, as they do for the model. Effort changes cost, not where the owner's words go, so there's no egress change.
- **Every place a run reaches the model** reads the setting through one function. #894 showed what a second path that's missed does. The tests cover each of chat runs, scheduled runs and the memory loop's seat through the production launch, not only a double.

## Threat model

| Attack | Defense |
| --- | --- |
| **A cell, or a page that isn't the owner's, raises the effort to run up the owner's bill.** | `set_model_reasoning` is the owner's alone, checked as `SetModel` is. Cells have no way to reach it. The usage limits (`SetUsageLimits`) still bound every call. |
| **A tampered or corrupt choice file sends something unexpected to the model's server.** | The file is in the broker-owned owner directory, bounded, and read as one of `ModelReasoning`'s values or ignored. What's sent is built from that enum, never from the file's text. |
| **A choice made for one model is sent to another that refuses it, or reads it differently.** | A choice is keyed by server and model, and a switch uses that one's own. |
| **A refused effort is quietly dropped, so the owner pays for, or waits on, something they didn't choose.** | A refusal ends the run and says which setting to change; nothing is resent without the choice. |

## Slices

1. **The broker and the wire,** in two pull requests: the choice and every run sending it, then the refusal said plainly. In order: `set_model_reasoning`, the kept choice, `ModelState`'s fields (v30), every run sending it, the refusal said. Tested through the production launch for each kind of run.
2. **The Settings control:** the picker, its words, and the side-install measurement.
