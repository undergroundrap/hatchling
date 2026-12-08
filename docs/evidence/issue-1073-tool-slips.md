# Cheap models' slips in tool calls

[#1073](https://github.com/undergroundrap/hatchling/issues/1073). A model sometimes means the right tool call and writes it slightly wrong. Hatchling refuses the call, with every other call in that turn, and the model spends another turn on it. After two slips, a third ended the run, however far apart they were.

## What the models really got wrong

From the records of the [models' published runs](models/README.md), every turn Hatchling refused because a call didn't fit its tool:

| Model | Turns | Refused | A command as one string | `write` with `edit`'s words | Other |
|---|---|---|---|---|---|
| Qwen4 35B A3B | 270 | 17 | 11 | 6 | 0 |
| Nemotron 3.5 Super VL (free) | 264 | 18 | 18 | 0 | 0 |
| GLM 5.4 | 784 | 1 | 0 | 0 | 1 |
| Every other model | 6,518 | 0 | 0 | 0 | 0 |

- **None ended a run.** No run slipped more than twice. A slip cost a turn, which a job of a few steps feels most.
- **It's nearly all two models, and nearly all one mistake:** `"command": "ls -la /workspace"` where the tool takes `["ls", "-la", "/workspace"]`.
- **DeepSeek made none**, so this won't change how it does.

## What changed

- **A command given as one string runs as a line for bash**, or as the list, if the string spells one out. The agent could run that line already, as `["bash", "-c", "…"]`, in the same Room under the same limits, so this lets it reach nothing more.
- **`write` takes the file's text as `new`**, the name `edit` has for it, when there's no `old` text for it to go in place of. With some, an edit may be what was meant, so it's still refused. The path is always the model's own.
- **Slips are forgotten after 10 turns in a row without one.** A model that slips three times without 10 good turns between is still stopped.

A call that fits its tool's schema is never touched. What a tool says a model meant is checked against the schema too, and refused if it doesn't fit. Of the 36 refused turns above, 31 would now have run: all 29 commands, and 2 of the 6 writes.

## Left for the retest

Qwen and DeepSeek on the same jobs, before and after, with the rest of 0.11.
