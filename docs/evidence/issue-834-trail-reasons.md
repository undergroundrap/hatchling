# #834, slice 2: the evidence view says why a step was refused

Part of [#834](https://github.com/undergroundrap/hatchling/issues/834). Local API v20, approved by the maintainer on 2026-11-29.

## What it was

In WO-058's smoke test, the chat's memory proposal was refused. The answer's trail said "Asked to remember something (1 refused)". The evidence view marked the step failed and gave an agent and a time. Nothing in the app said why. Slice 1 (#837) put the reason in the broker's log; the owner doesn't read that.

## What it is

- **`RunSummary.refusals` (v20):** for uses refused or failed, each `tool` and the broker's `reason`.
  - Each reason once per tool, at most 8 (`MAX_REFUSALS`), each cut to 200 bytes at a character's edge (`MAX_REFUSAL_BYTES`).
  - Left off the wire when empty, so a summary from before v20 reads as none.
- **The trail keeps them as uses are noted** (`Trail::note`, through `run_trail::said_of`). Only a memory use has words so far (`memory_keep::said_of`):
  - not granted: "it isn't granted to this run";
  - failed: "Hatchling couldn't do it: its log says why";
  - refused, with what the agent was told, unless that holds the agent's own words. A relative date's phrase becomes "it names a day relative to today", and an id it named becomes "it corrects no memory the owner approved". These are the log's words for them, from shared constants.
- **The evidence view:** a tool's row says its reasons after its counts ("1 refused: it's already kept: …"), and its report adds "Why, as Hatchling said it: …". Only under its own tool.
- **Docs:** `docs/local-api.md` describes `refusals`, and `docs/arch/protocol.md` says v20.

**What's left of #834:** refusals the agent makes itself (an argument its own validation rejects) never reach the broker. Carrying them is a change to the agent's protocol, for a later slice.

## Tests

- **`subagent.rs`:** the v20 wire form, and a summary from before v20 reading as none.
- **`run_trail.rs`:**
  - `a_trail_says_why_a_use_was_refused_never_its_words`:
    - already kept, said once although refused twice;
    - a relative date and an id the agent named, said without them;
    - not granted, and failed;
    - nothing for a use proposed, or for a refusal the broker has no words for;
    - at most 8;
    - cut at 200 bytes, at a character's edge.
  - The existing tally test now expects the "paused" refusal's reason.
- **`live-adapter.test.mjs`:** the reasons under their tool's row, in its subtitle and report, and none under another tool.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,871 passed, 0 failed. `hatchling-dev audit`: all checks passed. `protocol-schema`: the schema matches the Rust types.
- **The activity log's contract** (`tests/subagents.rs`) now takes `refusals` as an optional field, checked as a non-empty list of a tool and a reason. A subagent's summary carries one: a memory use refused as not granted to the child.
- **Hand-breaks: all 6 caught**, the trail's tests run unbroken first:
  - a relative date's phrase reaching the trail;
  - an id the agent named reaching the trail;
  - the trail keeping no reason;
  - a reason kept twice;
  - no cap on reasons;
  - a reason past its bytes.
- **Mutation on the broker's changed lines:** 23 mutants, 21 caught, 2 unviable, none missed, none timed out.
  - An earlier run missed 2, both in the byte cut's search back (`end -= 1`): the test's cut fell on a character's edge, so the search never ran. The cut is now a bounded scan over the characters, and the test's bound falls inside an "é".
- **The app** (Windows, by hand from Git Bash):
  - `npm run check`: 653 passed;
  - the live adapters' and the operator's coverage: 100% lines, branches and functions, `activity.js` listed;
  - hand-breaks, 2 of 2 caught: reasons under no row, and under every tool's row.
