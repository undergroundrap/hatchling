# Cheap models' slips in tool calls

[#1073](https://github.com/undergroundrap/hatchling/issues/1073). A model sometimes means the right tool call and writes it slightly wrong. Hatchling refuses the call, with every other call in that turn, and the model spends another turn on it. After two slips, a third ended the run, however far apart they were.

## What the models really got wrong

From the records of the [models' published runs](models/README.md), every turn Hatchling refused because a call didn't fit its tool:

| Model | Turns | Refused | A command as one string | `write` with `edit`'s words | Other |
|---|---|---|---|---|---|
| Qwen4 35B A3B | 270 | 17 | 11 | 6 | 0 |
| Nemotron 3.5 Super VL (free) | 264 | 18 | 18 | 0 | 0 |
| GLM 5.4 | 784 | 1 | 0 | 0 | 1 |
| Every other model | 6,521 | 0 | 0 | 0 | 0 |

- **None ended a run.** (One of MiniMax's did, in a run that isn't counted: [#1062](https://github.com/undergroundrap/hatchling/issues/1062), fixed since.) No run slipped more than twice. A slip cost a turn, which a job of a few steps feels most.
- **It's nearly all two models, and nearly all one mistake:** `"command": "ls -la /workspace"` where the tool takes `["ls", "-la", "/workspace"]`.
- **DeepSeek made none**, so this won't change how it does.

## What changed

- **A command given as one string runs as a line for bash**, or as the list, if the string spells one out. Not one wrapped in quote marks or Markdown's backticks, which bash would read as more than was meant. The agent could run that line already, as `["bash", "-c", "…"]`, in the same Room under the same limits, so this lets it reach nothing more.
- **`write` takes the file's text as `new`**, the name `edit` has for it, for a new file only. With `old` text for it to go in place of, an edit may be what was meant, and with `replace`, a wrong guess would lose a file, so both are still refused. The path is always the model's own.
- **Slips are forgotten after 10 turns in a row without one.** A model that slips three times without 10 good turns between is still stopped.

A call that fits its tool's schema is never touched. What a tool says a model meant is checked against the schema too, and refused if it doesn't fit. Of the 36 refused turns above, 31 would now have run: all 29 commands, and 2 of the 6 writes.

## Left for the retest

Qwen and DeepSeek on the same jobs, before and after, with the rest of 0.11. The harness still counts a call that doesn't fit its schema as invalid, since it measures the model, so what to compare is the turns Hatchling refused.

## Tested

The tree tested is `fe840ec1`, with one locked dependency an older patch version. Only this file changed after.

- **Gate:** fmt, clippy `-D warnings` on 1.98.1 and 1.85.0, the audit, and no schema drift. nextest: 5,486 passed, 0 skipped, with `HATCHLING_REQUIRE_CELL=1` and `HATCHLING_REQUIRE_CGROUP=1`.
- **Review:** a fresh-context review found that a guessed `write` with `replace` could wipe a file, and that a command in Markdown's backticks would run what it printed. Both are refused now, and tested.
- **Hand-breaks:** 15, each made alone on the tested tree, failed a test.
- **Mutation** (`--in-diff`, the loop and agent crates): 32 mutants, 28 caught, 3 unviable, 1 missed. The one missed has a tool that says nothing of what was meant say `null`, which fits no tool's schema, so it's refused all the same.
