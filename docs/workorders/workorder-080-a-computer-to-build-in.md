# WO-080: A computer to build in

**Status:** QUEUED
**Area:** `crates/hatchling-sys` (a syscall profile, a throwaway disk), `crates/hatchling-broker` (the cell, the list of packages, the card), `crates/hatchling-egress` (one narrow fetcher), `crates/hatchling-agent` (one tool), `frontend/` (the card)
**Issue:** [#1452](https://github.com/undergroundrap/hatchling/issues/1452)
**Trust boundary:** yes <!-- packages written by strangers run for the first time, in a cell of their own -->

## Problem

The agent can fix a project and can't test it. Its computer (the Room) refuses to run any program kept in its files, and has no packages. Many test tools bring compiled programs, so even an ordinary npm project can't run its tests there.

The Room should stay as it is: its files last for months, beside every other project. So a project is built and tested in another cell, made for one run and thrown away after it.

## Scope

**In scope:**
- One cell for one run: a copy of one project and one command, with no network, no key and no other project. Nothing of it stays when it ends.
- npm projects with a lock file, first. The owner is asked once for each list of new packages. The broker fetches exactly those and checks each against the lock file.
- Rust after npm, as a pack the owner turns on.

**Not in scope:**
- Any change to what the Room may do.
- Adding or updating a package.
- Install scripts, git packages and other registries.

The design, its threat model and its order of work go here before any code does.

## Done when

- [ ] The agent, on an ordinary install, fixes a bug in a small npm project that has dependencies, runs its tests, and shows a test that fails without the fix.
- [ ] Nothing the project or its packages did in the cell is left when it ends, but the files the agent asked for.
- [ ] What the Room allows is the same as before.
