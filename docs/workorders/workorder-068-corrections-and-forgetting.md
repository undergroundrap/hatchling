# WO-068: Corrections and forgetting, at the owner's word

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (memory_keep, memory_ops, review_queue, serve), `crates/hatchling-memory` (recall_index, prompt), `crates/hatchling-agent` (tools), `crates/hatchling-core` (messages), `frontend/` (Memory page)
**Issue:** [#1117](https://github.com/undergroundrap/hatchling/issues/1117) (tracking); [#1109](https://github.com/undergroundrap/hatchling/issues/1109), [#1112](https://github.com/undergroundrap/hatchling/issues/1112)
**Trust boundary:** yes. Recall gains what waits for the owner's approval, and the agent gains a way to take a memory away.

## Problem

Memory is the agent's word on what the owner told it. Two gaps make it say the wrong thing after the owner has spoken:

- **A correction that waits is invisible (#1109).** The owner says "the team meeting moved to Wednesdays at 2:00". The agent proposes the correction with `supersedes`, and it waits for the owner's approval: because the owner's last message doesn't say all its words, or because it replaces a memory about the owner, or how they want the agent to work (`Heard::Replaces`, WO-057). Until they approve, every later run is given the old memory with no sign a correction waits, and answers "Fridays at 10:30" as settled. In the Memory suite's draft runs on 0.11, this happened in 5 of 6 `memory.corrected` runs on two models. #1110 tells the agent which words to leave out, which removes the first cause. The second stays by design: replacing what the owner approved is theirs to confirm.
- **The agent can't forget (#1112).** The owner says "forget my old address". The agent can only say it can't, and point them at the Memory page. Asking twice for one thing is friction, and memory that can't be taken back by asking is memory the owner trusts less.

The threat both answer to is the one WO-057 names: **memory poisoning**. Text the agent read from outside (a page, a paste, an email) must never decide what later runs are told. Recall that shows a waiting correction gives that correction's words to every later run, before the owner approved them. A forget the agent can make on its own lets a page saying "forget the owner's rule about sharing files" take a standing instruction away.

## Scope

**In scope:**

1. **Recall says a correction waits.** A kept memory with a correction waiting on the owner's Review page is recalled with a mark: in its index line and its item header, "a correction waits for the owner's approval". The mark carries the correction's words only when they came from the owner's own conversation: a clean chat, the chat's own run, heard as `Earlier` or `Replaces`. Words from outside, a paste, or a background run are never given to a run before the owner approves them: their correction is marked, without its words. The words are framed as unapproved data inside the recalled block, after its byte-length framing (`render_recalled`), never as part of the memory.
2. **The agent is told what to say.** The memory section of the prompt says once: with a correction waiting, give both, the kept memory and the correction, and say the correction waits for the owner's OK. The `memory_propose` result for a correction that waits says the same for this turn.
3. **The agent forgets at the owner's word.** A `memory_forget` tool takes a recalled memory's id. The broker forgets it at once only when the owner's last message, in a clean chat, from the chat's own run, names it: at least one of its names or numbers, or half its terms (the support check of #805 with its threshold for naming, not stating). Otherwise it waits on the Review page as a forget for the owner to approve, saying which memory and why it waits. A forget never touches a memory the broker can't recall to that run.
4. **A forget the agent made can be undone.** Forgotten at the owner's word, the memory's words are refused for automatic keeping as a forget on the Memory page is (#803). The Memory page lists what the agent forgot in the last 30 days, with Restore, which keeps it again as it was and lifts the refusal. The chat says "Forgot: “…”" as it says "Remembered: …".
5. **The trail and the log** say what was forgotten or marked by id and reason, never the words (#834).
6. **Docs:** `docs/session-protocol.md` (recall, forget), the threat model's memory section, the Memory page's help.

**Not in scope:**

- Counting a superseded memory's words as said for the automatic keep (#1109's first part). #1110 tells the agent to leave out what it replaces. Combining a kept memory's words with the owner's message could make a new claim neither says, and that would replace the old one without approval.
- Forgetting in bulk, or by search rather than id.
- Background or scheduled runs forgetting: their forgets always wait.
- Changing how the owner forgets on the Memory page.

## Acceptance criteria

- [x] With a correction of a kept memory waiting from a clean chat, a later run's recall shows the kept memory, the mark, and the correction's words as unapproved. The bench's `memory.corrected` answers give the new value as waiting, not the old one as settled. *(The recall is proven by tests ([wo068-recall-mark.md](../evidence/wo068-recall-mark.md)). In the Memory suite's rerun every correction was kept at once, so none waited, and no answer gave the old value as settled ([wo068-memory-rerun.md](../evidence/wo068-memory-rerun.md)).)*
- [x] With a correction waiting from a conversation that read from outside, from a paste, or from a background run, recall shows the mark without the correction's words. A test proves no word of it reaches a run.
- [x] Approved or rejected, the mark is gone at the next recall.
- [x] "Forget my parking spot", typed in a clean chat with that memory recalled, forgets it at once. The chat says so, and the Memory page lists it with Restore.
- [x] A forget asked in a conversation that read from outside, from a paste's words, by a background run, or with the owner's message not naming the memory, waits on the Review page and forgets nothing until approved.
- [x] Restore keeps the memory again with its record, and its words may be kept automatically again.
- [x] A forget names only ids the run was given. Any other id is refused with a reason, and nothing is removed.
- [x] Trail and log carry ids and fixed reasons, never memory words.
- [x] Each defence is broken by hand in turn, and a test catches it (listed in the evidence).

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green on the pinned toolchain and the 1.85.0 MSRV.
- [x] Real-cell tests ran (`HATCHLING_REQUIRE_CELL=1`, Linux 5.11+ or WSL2).
- [x] Mutation, kill floor 1.0, on every changed `.rs` file.
- [x] `cd frontend && npm ci && npm run check`.
- [x] If wire types changed: schema and generated TypeScript regenerated and committed. `PROTOCOL-LOCK.json` is unchanged.
- [x] Docs updated in the same change.
- [x] The Memory suite rerun on the release (#590): `memory.corrected` and a new forget job, before and after. *(Memory v1 on 0.11.0 against Memory v2's draft on main `40cbb11b`, same job and checker: [wo068-memory-rerun.md](../evidence/wo068-memory-rerun.md).)*

## Evidence

- Slice 1, a correction that waits is shown as waiting: [wo068-recall-mark.md](../evidence/wo068-recall-mark.md).
- Slice 2, forget and restore, with its follow-ups: [wo068-forget.md](../evidence/wo068-forget.md).
- Owed, found after the slices merged: [#1143](https://github.com/undergroundrap/hatchling/issues/1143) to [#1147](https://github.com/undergroundrap/hatchling/issues/1147), listed in [wo068-forget.md](../evidence/wo068-forget.md#owed).
- Owed items fixed: [#1143](https://github.com/undergroundrap/hatchling/issues/1143) to [#1147](https://github.com/undergroundrap/hatchling/issues/1147) are closed.
- The Memory suite, before and after: [wo068-memory-rerun.md](../evidence/wo068-memory-rerun.md). `memory.corrected` went from 7 of 15 runs to 14 of 15 on the five models run before, and the one miss was [#1166](https://github.com/undergroundrap/hatchling/issues/1166), since fixed.

## Notes

- **Why words only from the owner's own conversation.** A correction from a clean chat is the agent's words about what the owner said this turn: the same source WO-057 already keeps at once. Anything else could be a page's words, and recall is given to every later run. A mark without words still stops the agent stating the old value as settled.
- **Why a forget needs the owner to name the memory.** "Forget that" is easy for an injected instruction to say. Requiring the memory's own names, numbers or terms in the owner's message ties the forget to what they typed, the way #805 ties a keep to it.
- **Order of work:** slice 1 is the recall mark and the prompt (items 1, 2, 5). Slice 2 is forget and restore (3, 4), with the Memory page.
