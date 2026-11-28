# #792 parts 1 and 2: the seat's schema, and its rules from one source

Part of [#792](https://github.com/undergroundrap/hatchling/issues/792). Parts 3 (refusals counted by rule) and 4 (a shape mistake drops one claim) come later, with the tool-use work.

Hatchling's checks take policy out of the model's prompt. That only pays while the model can see the rules it's held to. Before this, a memory seat's `finish` tool said only `{"type": "object"}`, and the rules lived in the check's code and, loosely, in prose.

## What it is

- **The schema from the claims** (`hatchling_core::memory_loop::finish_schema`). `finish` tells the model the claims' exact shapes:
  - each claim's fields, which are required, and no others (`additionalProperties: false`);
  - its bounds: at most 64 claims, 2 to 8 memories a merge, words up to 2 KiB, 1 to 8 citations, quotes up to 1 KiB;
  - the kinds a keep may be.

  Providers with strict tool schemas shape the output before any check runs. The agent's seat hands it to `finish` (`hatchling_agent::seat::schema_for`, `run`'s `(check, schema)`).
- **Every rule, said once, from one place** (`memory_loop::Rule`). Nine rules cover every way a memory seat's output is refused:
  - the shape;
  - claims or no change;
  - at most 64 claims;
  - 1 to 8 citations;
  - each citation a given record;
  - quotes verbatim and bounded;
  - a merge's memories;
  - targets that are given memories;
  - words that fit.

  The seat's assignment (`memory_loop::assignment`) is its task and the claims' shapes, then each rule, built from the same constants the checks use. A claim's own shape check returns its rule by type, so it can't refuse something without one.

## Tests

- **`hatchling-core`:**
  - **Every rule a check holds is one the assignment says.** For each rule, an output that breaks it alone is refused with that rule's reason, and the assignment says the rule. A claim's shape refusals carry their rule, and the assignment lists each rule once.
  - **The schema is the claims' shapes.** For each claim:
    - an instance with every field the schema gives is one the claim reads;
    - its required fields are all it needs;
    - each required one is needed;
    - a field the schema doesn't give is refused;
    - the schema is strict, with bounds pinned to the checks' constants.
  - The assignment's earlier checks hold: each claim's shape, each kind, no removal, within a brief.
- **`hatchling-agent`:** the memory seat's `finish` says this schema, and a loop with no seat has none.
- **`hatchling-broker`:** a seat's packet carries the generated assignment.

## The gate

GATE-RESULTS
