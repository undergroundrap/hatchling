# WO-075: The agent's name and SOUL

**Status:** QUEUED
**Area:** `crates/hatchling-broker` (what's kept, and what a run is given), `crates/hatchling-core` (the ops), `frontend/` (the Identity tab)
**Issue:** [#1377](https://github.com/undergroundrap/hatchling/issues/1377)
**Trust boundary:** yes <!-- text the owner writes goes into every run, and stays until it's changed -->

## Problem

An owner can't name their agent, or say how it should carry itself. The demo shows both, on the Identity tab. Connected to a real broker there is only MEMORY, because nothing keeps a name or a persona, or gives one to a run.

## Before work starts

**No code before the maintainer approves a threat model here.** Text in every run is what an attacker would most like to write, so the model has to say who can change it, how a change made by someone else is noticed, and what the text can never do. Until then the scope and the criteria below are only what the issue asks for.

## Scope

**In scope:** the name and SOUL, sealed on the broker's side; the owner's edits, which apply at once; both given to each run whose words the owner reads.

**Not in scope:** the other standing files of [#708](https://github.com/undergroundrap/hatchling/issues/708), and changes the agent proposes.

## Acceptance criteria

- [ ] A test reads the request sent to the model and finds the name and SOUL in it, in their envelope.
- [ ] No session op writes either.
- [ ] An edit made on two pages at once loses neither without saying so.
- [ ] A secret from the vault in an edit is refused, and the reason doesn't repeat it.
- [ ] Each guard fails its test when it's removed.
