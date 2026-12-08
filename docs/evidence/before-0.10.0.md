# Fixes before 0.10.0

Closes [#863](https://github.com/undergroundrap/hatchling/issues/863) and [#1074](https://github.com/undergroundrap/hatchling/issues/1074). Part of [#806](https://github.com/undergroundrap/hatchling/issues/806), [#718](https://github.com/undergroundrap/hatchling/issues/718) and [#534](https://github.com/undergroundrap/hatchling/issues/534). Two bugs in memory, and what a security sweep of everything since 0.9.0 found worth fixing first.

## What changed

- **A long list of memories no longer stops the app from connecting** (#863). It's read a page at a time, of 48 KB. An answer too long to send no longer ends the connection, whatever was asked for: the app is told (`too_big`), and says so. The list of what waits for the owner holds what fits, the longest waiting first.
- **A memory of several paragraphs no longer stops the memory file from being saved** (#1074).
- **What waits for the owner shows all of itself** (#718): what approving it would keep or replace, beside its words.
- **A memory is kept without asking only when its reasons hold to what its words do:** they aren't from a paste, and hold no secret. One that would replace what the owner approved about them, or how they want Hatchling to work, waits for them.
- **A run asks a hosted model's server only for its own model** (#534), as it did a local one's. Model calls and their replies are read more strictly.
- **A secret is read only from a file of its own,** never through a link.
- **A run's record goes to the next run only while nothing in it was withheld.**
- **A skill's name, version and files' paths hold no control characters.**
- **Switching to a hosted model says your earlier messages go too** (#806).
- **The docs say what's so:** [Your security](../your-security.md), the [trust boundary](../arch/trust-boundary.md), and the [release security checklist](../release-security-checklist.md).

## What's left

- The memory loop sends conversations to whichever model is in use. The app and [hosted-models.md](../hosted-models.md) now say so. The rest of #806 is open.
- A memory recorded as not so always waits. When nothing was pasted or read, it's told as if the owner's last message didn't say all of it.

## Found before the gate

Two fresh-context reviews read the first part. What they found that mattered was fixed: advice in the docs that wasn't true; a memory's reasons dropped where it should wait; a waiting memory that couldn't be read looked whole; and text past a bound wasn't wiped. Two more read everything else the release changed, and found #1074 and the last two changes to runs' records and skills.

## The gate

The gate ran on tree `22729fc2`, with one change made in the sandbox: `Cargo.lock` named serde_json 1.0.151, not 1.0.157, as the sandbox is offline and doesn't have the newer one. CI tests the exact tree. It ran as CI's `scripts/check.sh` does, from a `cargo clean`, under `sbx-job --cgroup`, with `HATCHLING_REQUIRE_CELL=1`, `REQUIRE_BROWSER=1` and `REQUIRE_CGROUP=1`.

| Check | Result |
|---|---|
| `cargo fmt --check` | ok |
| clippy, `-D warnings`, 1.98.1 and 1.85.0 | 0 and 0 |
| `hatchling-dev audit` | ok |
| workspace build | ok |
| `cargo nextest run --workspace` | 5,478 passed, 0 failed |
| `cargo test --workspace --doc` | none to run |
| `hatchling-dev protocol-schema` (drift) | ok |
| the frontend's checks and unit tests (on Windows) | 751 passed, 0 failed; the live adapter's coverage 100% |

Since then, only this record was added.

## Breaks

Each guard was broken alone, 24 of them on the tree before the last commit (`3e35180e`), and 10 of the last commit's on the gated tree. Tests caught 32 of the 34.

The other two were among the first 24. In each, another check refuses the same thing: JSON inside strings, read past the bound, is refused at the bound; and what isn't a file can't be read as a secret.

## Mutation

`cargo mutants --in-diff`, of the first commits on `3e35180e` and of the last on the gated tree:

| Crate | Mutants | Caught | Unviable | Timed out | Missed |
|---|---|---|---|---|---|
| `hatchling-egress` (all its unit tests) | 20 | 19 | 0 | 0 | 1 |
| `hatchling-vault` (all its unit tests) | 6 | 4 | 2 | 0 | 0 |
| `hatchling-broker` (the unit tests of what changed) | 106 | 75 | 23 | 3 | 5 |
| `hatchling-core`, last commit (the unit tests of `run_record`) | 3 | 3 | 0 | 0 | 0 |
| `hatchling-skill`, last commit (all its unit tests) | 6 | 6 | 0 | 0 | 0 |
| `hatchling-broker`, last commit (the unit tests of `chat_run`, `memory_document` and `run_record`) | 13 | 8 | 4 | 0 | 1 |

The last commit's one is in a function where only a log line changed, whose own tests (`skills`) weren't in the run. The other six change nothing that can be seen. Three are a page or a memory of exactly the bound, put on one side of it or the other. One cuts a memory too long for a page at the next whole character, not the last. One reads strings that can't be JSON as if they might be. And one lets a run the chat didn't start be asked whether its conversation is clean, which only the chat's own runs can be. The three that timed out hang a test: two never finish cutting a long memory, and one refuses every model call.
