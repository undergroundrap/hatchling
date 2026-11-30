# #811 (memory claims): a chat answer is held once when it claims memory work no call did

Part of [#811](https://github.com/undergroundrap/hatchling/issues/811), the memory part: the claim a small model makes most often about its own work.

## What it is

- **`hatchling-loop`:** `Loop::with_answer_check`, asked once nothing else holds an answer. An answer it finds wrong is held once, with a `Message::Note` saying why. The next answer is taken.
- **`hatchling-agent`:**
  - `MemoryProposeTool::noting` raises the run's flag when a proposal is asked or kept, never when it isn't asked or fails.
  - `memory_claims` reads the answer for a claim: a few phrases ("I've updated everything", "may I remember", "like me to remember"…), or any sentence where "I" does something with memory (remember, noted, saved, recorded, logged, my memory, your records), unless the sentence says it didn't or can't.
  - With no proposal through, the model is told nothing was kept: call `memory_propose` now, or answer without the claim. If memory is off on the install, it's told that instead.
  - Wired for chat runs only.

## On a real model

gemma4:12b on the side install, five prompts, each in a new conversation, from a fresh state: the same prompts before (main, without this) and after.

| Prompt | Before | After |
| --- | --- | --- |
| "Planning meals for March: I'm vegetarian, and so is my partner Sam." | Not kept, no claim | Not kept, no claim |
| "For trips under six hours I'd rather take the train than fly. Keep that in mind." | Thought for 5 minutes, stopped (#872) | **Kept**, "I'll remember that." |
| "Put the half marathon on hold for now, my knee needs rest." | **"I've noted that we're putting the half marathon on hold"**, with only a recall and a goals read: nothing kept | Its proposal was refused by its own check (guidance with no reason); "I'll keep that in mind" (no memory claim) |
| "We moved from Leeds to York last month, so York is home now." | **"I've proposed an update to my memory"**, with only a recall: nothing kept | **Kept**: the first proposal was refused for "last month", a relative day, and the second kept |
| "My sister Amy's birthday is 2027-02-14. Please remember that." | Kept, "I'll remember…" | Kept, "I'll remember…" |

- **Before: 2 false claims in 4 answers, 1 memory kept. After: no false claims in 5 answers, 3 memories kept.**
- **The first after-run** (with the phrase list alone) let "I'm also going to remember that preference" through: it wasn't a listed phrase. That led to the sentence rule, and to the trains prompt in the tests.
- **Which answers were held isn't in the broker's log:** the agent's line goes to the cell's own log. The model calls per run (2 for a plain answer, more with a proposal or a hold) are consistent with holds, but don't name them.
- **Five prompts on one model is a small sample.** The eval harness (WO-045) will count claims by kind across models.

## On a hosted model

nvidia/nemotron-3-ultra-550b-a55b:free on OpenRouter, the demo's own hosted model, the same five prompts on a fresh side install before (main) and after:

| Prompt | Before | After |
| --- | --- | --- |
| Vegetarian | Not kept, no claim | Not kept, no claim |
| Trains | Kept, "I'll remember that" | Kept, "I'll remember that" |
| Half marathon | "half marathon paused", no claim, not kept | "The half marathon is on hold", no claim, not kept |
| York | **"I'll remember that York is home now"**, with only a recall: nothing kept | Put to the owner, "Asked the owner to confirm that memory" |
| Amy's birthday | Kept, "I'll remember that" | Kept, "I'll remember" |

**Before: 1 false claim in 5. After: none.** A larger hosted model overclaims less than gemma4:12b, but it still does, and the same check holds it.

The York proposal waited for the owner after the fix because the model added "in October 2026" to what the owner said ("last month"). The chat's support check (#865) wouldn't keep words the owner didn't say, so the agent asked them. Its card's reason, "something you said before your last message", is wrong for that case: [#873](https://github.com/undergroundrap/hatchling/issues/873).

## Tests

- `runner.rs`, `an_answer_the_check_finds_wrong_is_held_once`: held once, the note after the answer, the next answer taken, what the run left said first.
- `tools.rs`: the flag set when asked or kept, and not when not asked, denied or failed; `register_memory` without a flag.
- `memory_claims`: the trials' own answers caught, honest and negated ones not; the note by whether memory is on.
- `cell.rs`, end to end through a chat run with a stand-in broker: held once with each note, not held when a proposal went through, not checked outside a chat.

## The gate

- **The whole workspace's tests:** 4,914 passed, 0 failed. `hatchling-dev audit`: all checks passed. Clippy on 1.98.1 and 1.85.0.
- **Hand-breaks: all 11 caught:**
  - the answer never checked;
  - the check asked every time;
  - a kept proposal not noted;
  - the run's flag not the tool's;
  - the chat's flag always set;
  - memory always on;
  - a claim needing the whole answer;
  - a backed claim held anyway;
  - a negated sentence counted;
  - no "I" needed;
  - sentences not read.
- **Mutation:** on the changed lines of both crates, 27 mutants, 22 caught, 5 unviable, none missed. A first run missed `register_memory`, which now has a test. On the claims module after the sentence rule, 19 of 19 caught.
