# A badly written tool call, and a memory check that showed

Two bugs that [testing open models](models/README.md) found: [#1062](https://github.com/undergroundrap/hatchling/issues/1062), which this closes, and [#1063](https://github.com/undergroundrap/hatchling/issues/1063), which it's part of.

## A badly written tool call

When a model wrote a tool call whose arguments weren't valid JSON, the run ended, and the owner was told to check that the model was running. Now none of the calls in that turn run, and the model is told so and goes on. One that does it three times in a run is stopped, as for any call that doesn't fit its tool.

- The call's arguments reach the loop as text, which no tool takes. They go back to the model's server as `{}`, as some refuse a conversation holding anything but an object.
- A capability probe answered so isn't passed.
- It's for the Chat Completions API. The Messages and Responses APIs are as they were.

## The memory check

Hatchling holds back an answer that claims to have remembered something when nothing was kept ([#811](https://github.com/undergroundrap/hatchling/issues/811)), and tells the model. Some models then answered that message: "No memory was written", to an owner who'd asked to read a page.

The issue asked whether the check was right to hold those answers. It mostly wasn't: it took "I wrote it to note.txt" and "I'll read the note" for memory. So:

- A file's name is read as a file, and saving isn't a claim in a sentence that names one. "Noted" and "remember" still are.
- "The note", "that note" and "this note" aren't making one, and "I haven't saved anything" isn't a claim.
- The message says that it's Hatchling's, that the owner can't see it, and to give only the answer.

A Python copy of the old and new checks, run on every [published answer](models/answers/) of every model, found:

| Answers | Held before | Held now |
|---|---|---|
| 1,048 in jobs that aren't about memory | 40 | 2 |
| 70 in the job that is | 61 | 61 |

These are the answers as the owner got them. The first answers, when one was held, weren't kept, so it's a measure of the check and not a count of what it did.

**What's left of #1063:** measuring the new message on a model that answered the old one. A file named with another ending, or only as "the file", can still be taken for memory. That costs a model call.

## Found before the gate

A fresh-context review read the change before it was compiled. Each of these was fixed:

| Finding | Fix |
|---|---|
| Any file's name hid every claim in its sentence, and "Node.js" or a page's address was taken for a file. | Only saving is hidden, and those aren't files. |
| "I've taken note of your allergy" and others were no longer caught. | Only a note that's there already is let by. |
| The new message told a model to hide that a memory the owner asked for wasn't kept. | It says to say so. |
| A badly written probe was told as a call to another tool. | It's told as what it is. |

## The gate

The gate ran on commit `8ff385eb`, tree `d125cae3`, with one change made in the sandbox: `Cargo.lock` named serde_json 1.0.151, not 1.0.157, as the sandbox is offline and doesn't have the newer one. CI tests the exact tree. It ran as CI's `scripts/check.sh` does, from a `cargo clean`, under `sbx-job --cgroup`, with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,460 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |

Since then, two cases were added to a test (below), and this record.

## Breaks and mutation

Each of 16 guards was broken alone on the gated tree, and 15 were caught by a test. `cargo mutants --in-diff` missed one:

| Crate | Mutants | Caught | Unviable | Missed |
|---|---|---|---|---|
| `hatchling-loop` (all its unit tests) | 1 | 1 | 0 | 0 |
| `hatchling-model` (all its unit tests) | 15 | 14 | 1 | 0 |
| `hatchling-agent` (the unit tests of `memory_claims`) | 29 | 28 | 0 | 1 |

Both were the same gap: nothing tested the listed phrases ("I've saved", "I've noted") alone, with and without a file. Two cases now do, and both breaks are caught. With those cases, `hatchling-agent`'s 230 unit tests pass, and clippy is clean on both toolchains.
