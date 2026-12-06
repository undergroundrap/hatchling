# A model on this machine is asked only for answers (WO-066)

Part of [#534](https://github.com/undergroundrap/hatchling/issues/534).

What changed is in [the trust boundary](../arch/trust-boundary.md#the-model-request-policy).

## Tested

The tree tested is `03d2059d`, the change on `main` at `cd468c11`.

- **Gate:** fmt, clippy `-D warnings` on 1.98.1 and 1.85.0, the audit, and no
  schema drift. nextest: 5,417 passed, 0 skipped, with
  `HATCHLING_REQUIRE_CELL=1` and `HATCHLING_REQUIRE_CGROUP=1`.
- **Review:** a fresh-context review, and another of what changed after it.
  What they found is fixed and tested, or is listed below.
- **Hand-breaks:** 34 guards, each broken alone on the tested tree, failed a
  test.
- **Mutation** (`--in-diff`): egress, 54 mutants, 53 caught, 1 unviable.
  Broker, 64 mutants, 54 caught, 9 unviable, 1 timed out: with every model call
  refused, a test's server waits for one that never comes.

## Not tested

- Against a real model server: the tests use stand-ins.

## What it doesn't do

- It knows a cloud model by its name, so one set up under another name isn't
  told apart when it's the run's own.
- An agent started by hand isn't held to one model: the broker knows which
  model only its own runs call.
