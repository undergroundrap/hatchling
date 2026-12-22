# Testing patterns

Tests must distinguish the working defense from a broken one. Use these
patterns with [CONTRIBUTING.md](../CONTRIBUTING.md#security-fixes); they
supplement its mutation floor and gates.

## Mutation traps

- **Code that deletes or signals.** A mutant of it can do the damage the
  code prevents, to anything the test process can reach. Give each escape
  two independent guards, and run its tests and mutants in a sandbox:
  see [Testing code that deletes](testing-destructive-code.md).
- **Timer boundaries.** `Duration::ZERO` alone cannot distinguish every
  mutation of a comparison such as `<`, `<=` or `==`. Exercise equality
  and nonzero values on both sides, and prove that a wait actually waits.
  Account for kernel timer granularity when testing socket timeouts:
  [#53](https://github.com/undergroundrap/hatchling/pull/53) diagnosed an
  early timeout by one tick instead of repeatedly rerunning the test.
- **Forked assertions.** A child that unwinds into libtest may leave a
  successful child exit despite a failed assertion. Catch the panic in
  the child, map it to an explicit nonzero exit, and have the parent
  assert the exit status within a deadline. The `in_child` helper in
  [spawn.rs](../crates/hatchling-isolation/src/linux/spawn.rs) does this.
- **An accidental exec.** A mutant can turn an error path into a successful
  `exec`, replacing the test process and reporting success without its
  assertions. Run anything that could exec in a forked child. Check the
  child's result and that the expected program or failure path ran.
- **Default-valued fixtures.** A mutant returning `Default::default()`
  survives if the fixture already produces the default. Use explicit
  nondefault settings and test missing, valid and invalid cases. Exercise
  environment constructors in fresh subprocesses with a controlled
  environment; do not change shared process environment during parallel tests.
- **Disjoint flags.** `A | B` and `A ^ B` are equivalent when no bits overlap.
  Use a named combined mask when appropriate. If an equivalent mutant
  remains, prove that equivalence in `.cargo/mutants.toml`; do not exclude
  it merely because it survived.
- **Scripted peers.** A broken send, connect or destructor can leave a
  peer waiting forever and hang its join. Bound waits, close the test's
  socket before joining, and make failure cleanup release the peer. Keep
  the normal attack unchanged: a rescue connection must not replace the
  cancellation-before-connect case it protects. [#54](https://github.com/undergroundrap/hatchling/pull/54)
  exercises this with a deleted `CellRun::drop`.

## Cell evidence and hand mutants

Set `HATCHLING_REQUIRE_CELL=1` for gates, adversarial tests and mutation.
Otherwise a mutant that breaks the environment probe can make the tests
skip. For cgroup defenses, also set `HATCHLING_REQUIRE_CGROUP=1` and give
the tests a usable `HATCHLING_TEST_CGROUP` delegation. Check the adversarial
summary: that binary uses its own runner, not libtest's `test result:` line.

For a hand mutant, copy only source and tests into disposable scratch
space on a disk filesystem (see [WSL2 testing](testing-on-wsl2.md#7-full-mutation-run)).
Stage new files first so `git ls-files` includes them; this copies
the working files, including unstaged edits to tracked files. For example,
hand-break #52's init protection and run its supervisor-death check:

```bash
M=$(mktemp -d "$HOME/hatchling-hand-XXXXXX")
git ls-files -z | xargs -0 cp --parents -t "$M"
(
  cd "$M"
  # Edit this copy to bypass the init protection.
  export CARGO_TARGET_DIR="$M/target" HATCHLING_REQUIRE_CELL=1
  cargo build --workspace --locked
  cargo test -p hatchling-broker --locked --test adversarial \
    a_cell_that_clears_its_death_signal_still_dies_with_its_supervisor -- --exact
)
```

Carry over required test configuration, including the cgroup variables
where applicable. Give each copy its own Cargo target; never copy a
workspace's build output or share targets across scratch paths. Preserve
the failing assertion and patch, then remove only that scratch copy.
The test must pass on the fixed source and fail by assertion on the broken
source, not be killed by a runner timeout. A bounded deadline assertion
for unexpected survival is valid. Keep attacks bounded and reap their children.

## Edge review for what runs without the owner

A background loop, a scheduled run, or anything else that reads the owner's data or writes it while they're away gets this review before its real-model trial. Reading the code seam by seam finds edges one at a time and never says when it's done. Go through every row, for every path that reads or writes, and file or fix each finding. Then have a reviewer with fresh context (not the author) go through it again.

| Ask | For example |
| --- | --- |
| **What the owner can do meanwhile.** Forget, edit, confirm, change a mode or a choice, turn it off, start a new conversation, switch the model. | A forgotten memory kept again from the message it came from ([#803](https://github.com/undergroundrap/hatchling/issues/803)). A write that ignores the owner's Ask me (found in WO-058 slice 2 before it merged). |
| **Who else writes the same thing at the same time.** A chat run, another loop, the app. | A check, then a write, in two calls ([#795](https://github.com/undergroundrap/hatchling/issues/795)). |
| **Every bound, against every other bound it meets:** the model's window, a run's output, an environment string, a day's count. | A snapshot of fixed size on an 8K model ([#807](https://github.com/undergroundrap/hatchling/issues/807)). An honest answer over a run's output bound ([#804](https://github.com/undergroundrap/hatchling/issues/804)). A count spent for one kind of write and not another. |
| **A crash between any two writes.** What's left, and what the next run makes of it. | A merge's record written before its duplicates are retired. |
| **Where each piece of data goes.** Which server, which cell, which log, and whether it went there before. | A conversation from a local model sent to a hosted one ([#806](https://github.com/undergroundrap/hatchling/issues/806)). |
| **Where each input came from, by code, not by the model's word:** the owner's words, a paste, the agent's words, outside content. And whether the evidence a claim cites says what the claim says. | A paste counted as the owner's ([#794](https://github.com/undergroundrap/hatchling/issues/794)). A quote that doesn't support what's kept ([#805](https://github.com/undergroundrap/hatchling/issues/805)). |
| **What failure does:** a run that fails, is stopped or is refused. What's kept, what's read again, and whether the same input fails forever. | A window retried every quiet hour ([#799](https://github.com/undergroundrap/hatchling/issues/799)). A skipped claim whose evidence was marked read. |
| **What's lost before it's read.** Compaction, a new conversation, a bound that drops the oldest. | Exchanges cleared by a new conversation before the loop read them ([#797](https://github.com/undergroundrap/hatchling/issues/797)). |
| **How much it can do to the owner at once.** Questions asked, items queued, tokens spent. | No cap on what one run asks the owner to confirm ([#800](https://github.com/undergroundrap/hatchling/issues/800)). Its cost unseen ([#796](https://github.com/undergroundrap/hatchling/issues/796)). |
| **Whether the owner can undo it.** Everything it changes, in one press, and not done again. | [#793](https://github.com/undergroundrap/hatchling/issues/793). |

A finding is a test first: the edge as an input, failing, then the fix.

## Lints and failures

Run plain clippy first on both toolchains so warnings in dependent crates
remain visible:

```bash
for tc in 1.98.1 1.85.0; do
  RUSTUP_TOOLCHAIN=$tc cargo clippy --workspace --all-targets --all-features --locked
done
```

This diagnostic pass does not replace `scripts/check.sh`, which uses
`-D warnings`. Stop and fix warning/error sites before the full gate.
For a failure or flake, retain the first failure and diagnose it; test the
repair and report both the failure and the successful proof. A false
failure can make a mutant look caught, so classify outcomes before claiming
the kill floor. Report missed, timed out and unviable counts separately.

## Fuzzing

Every parser of what comes from outside has a fuzz target in `fuzz/`
(WO-050): the egress request policy, the strict JSON every frame from a
cell passes, the session's messages and frames, a model's reply on the
chat-completions, Messages and Responses APIs, a skill's manifest, the
trust-roots file, a web page read as text, and the output gate's
held-secret matcher. Each target checks properties, not only that nothing panics: a round trip, two
readings agreeing, a bound held. Its doc comment says which.

The targets build with `cargo fuzz` on the fuzz workspace's own pinned
nightly (`fuzz/rust-toolchain.toml`). `fuzz/` is its own Cargo workspace,
outside the gate. A private parser is reached through a `fuzz_*` function
behind its crate's `fuzzing` feature, which no build of Hatchling turns on.

Run one, from `fuzz/`:

```bash
cargo install cargo-fuzz --version 0.13.2 --locked
python3 lock.py
cargo fuzz run --fuzz-dir . egress_policy corpus/egress_policy seeds/egress_policy -- \
  -max_total_time=3600 -timeout=10 -rss_limit_mb=2048
```

`seeds/` holds each target's starting inputs, taken from the crates' own
tests, and is kept in the repo. `corpus/` is what a run found reaching new
code: kept between CI runs on main, never committed. Now and then, shrink
it to what still adds coverage (`cargo fuzz cmin`), since a run's 60
seconds include reading it.

`lock.py` writes `fuzz/Cargo.lock` from the workspace's `Cargo.lock`, so the
targets fuzz the versions Hatchling ships, and from `fuzz/added.lock`, which
pins what only fuzzing needs. It stops if Cargo would take anything neither
one names, and prints the entry to review and add, or if `added.lock` names
what it no longer should. Run it again when the workspace's lockfile changes. The helpers the targets share
(`fuzz/src/lib.rs`) have unit tests: `cargo test --lib` in `fuzz/`.

To add a target: write `fuzz/fuzz_targets/<name>.rs`, add its `[[bin]]` to
`fuzz/Cargo.toml`, put a few inputs in `seeds/<name>/`, and add it to the
matrix in `.github/workflows/fuzz.yml`. CI runs each target for 60 seconds
on every pull request that changes a crate it reads, and attaches what a
failing one found.

A finding is fixed in the parser, and its input becomes a regression test
in that crate's own tests, so `cargo test` keeps it without the fuzzer:
`cargo fuzz fmt <target> <artifact>` prints the input to copy into it. A
finding that's a security bug is fixed under the security policy, with no
public word of it until the fix ships.
