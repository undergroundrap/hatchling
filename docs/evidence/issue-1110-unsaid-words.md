# #1110: a memory's unsaid words are named before it waits

Closes [#1110](https://github.com/undergroundrap/hatchling/issues/1110). Found by the Memory suite's "before" runs on 0.11 (#590).

## What it was

In automatic memory, a clean chat's memory is kept at once only when the owner's last message supports it (WO-057, #865, #873, #805). Models added words the owner didn't say:

- when and where it was said ("They told me this in chat on 2026-12-10", "Source: the owner said …");
- for a correction, the old answer ("It moved from Tuesdays at 8:45").

Each such memory waited on the Review page for an approval the owner didn't need to give, and the agent then answered from what it had before. The agent was told only `asked`, never which words made it wait. In Memory v1 on 0.11 (`docs/evidence/models/*-memory-v1.json`), 17 of the 21 misses across five models were memories like this.

## What it is

- **`memory_loop::unsaid`** gives `supports`' reasons: the numbers and names missing, as the memory writes them, each once and in order. It returns `MostTerms` for fewer than half the terms, and `TooFew` for a message too short. `supports` is `unsaid(..).is_none()`, so the rule is the same function.
- **`memory_keep::told_unsaid_in`** answers `unasked` the first time a run asks with such words. The answer names them, says Hatchling records when and where and that `supersedes` says what a correction replaces, and asks the run to ask again in the owner's words. Asked again with the same words (spacing and case aside), the memory waits as before, since the owner may have said the rest earlier. Its record is bounded at 256 run-and-words pairs, oldest let go.
- **Where it applies:** only inside `propose_heard`, where the memory would otherwise wait in automatic memory: after the grant, the proposal's own check, words already kept, the correction's id, and words the owner refused. Only when it was heard as `Earlier`. Not for an absence, unsaid reasons beside a paste, or a message too short, since changing the words wouldn't keep those.
- **The run's trail** says "the owner's last message doesn't say all of it: the agent was told which words to leave out", never the words (#834). The log line is fixed text.
- **The `memory_propose` description** asks for the owner's words, without when, where or who said it. Every "Not asked" now tells the agent to ask again when it can do what it says.

Nothing is kept that the rule wouldn't keep. A conversation that read from outside, a paste's words, and a background run never reach the naming.

## Tests

- `memory_loop`: dates, a source, a correction's old value, most terms, too few words, supported. Each agrees with `supports`.
- `memory_keep` (automatic): named once, then waiting; the same words spaced or cased otherwise; another run; each `Heard`; no or a short ask; absence and paste reasons not named; the bound holding 256 and letting the oldest go; the trail's wording without the words.
- `memory_keep` (review), through `propose_asked`:
  - first ask: nothing kept, nothing waiting, nothing said in the chat;
  - second ask: it waits;
  - the owner's words: kept.
  - It is a card when the owner approves every memory, and a refusal by its check or grant comes first.
- `serve`, end to end:
  - the #865 test now asks twice;
  - only the chat's own run keeps at once: an unattended run or an unknown cell waits.

  Mutation testing found that the second of these had no test.

## The gate

On tree `915103ac` (the sandbox's view of `4497b301`):

- **Quick check:** fmt, schema, clippy on 1.98.1 and 1.85.0, and every crate's tests.
- **Full gate:** `cargo nextest run --workspace`, then doc tests. Green.
- **Hand-breaks: 17 of 17 caught.** Each check was broken on its own and a test caught it:
  - the `Earlier` and absence checks, the paste reason, the once-only record, its bound;
  - the mode and order, the session's wiring, the trail's wording, the key's normalization and run;
  - a missing number, a missing name, each named once, the half-terms boundary;
  - `chat_run && run_cell`.
- **Mutation testing** (`--in-diff`, broker, filters `memory_loop:: memory_keep:: serve::recall_ask_tests`): 37 mutants, 31 caught, 6 unviable, **0 missed**.
  - An earlier round on the first commit missed two. The told record's `>=` became `<`, and `chat_run && run_cell.is_some()` became `||`. Both are pinned now.
- **Fresh-context review** found three things, all fixed in the second commit:
  - the trail labelled the reason a relative date;
  - the naming ran before the refusal checks;
  - it named words for memories that would wait anyway.

## Measured after

The Memory v1 rerun on 0.12 is the before and after (#590). It runs once 0.12's memory fixes are in.
