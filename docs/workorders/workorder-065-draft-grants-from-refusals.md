# WO-065: A refused request becomes a draft grant the owner decides

**Status:** QUEUED
**Area:** `crates/hatchling-broker` (the egress authority's refusal path, `approvals`, `serve`), `crates/hatchling-egress` (refusal kinds), `crates/hatchling-core` (approval and UI types), `crates/hatchling-agent` and `crates/hatchling-prompt` (what the agent is told), `frontend/` (the Approvals card)
**Issue:** [#947](https://github.com/undergroundrap/hatchling/issues/947)
**Trust boundary:** yes <!-- egress grants and approvals: a refusal starts a request for more authority -->

## Problem

When the agent asks for a destination it has no grant for, the egress proxy refuses it, and the agent reads `egress op denied: no grant for "host:port"`. A small local model can't do much with that: it retries the same request, or tells the owner the site is down. The owner learns nothing either, unless they read the run's trace. Getting access means the owner finding the right setting and writing the grant themselves.

The fix is to turn the refusal into a question for the owner: the narrowest grant that would have let the request through, shown on an approval card (WO-027), which the owner keeps, narrows, or skips. The agent never writes a grant, and never widens its own access. It's told the request was refused, that the owner has been asked, and what it can do meanwhile ([#946](https://github.com/undergroundrap/hatchling/issues/946) gives every refusal that shape).

## Scope

**In scope:**
- A draft grant made by the broker, never the cell, from a refused egress request: its destination (`host:port`), the method, and read-only when the request was one, scoped once or for the task by default.
- The draft on the approvals rail, bound like any approval to the exact grant it adds (WO-027, WO-036). The card says where data would go, which run asked, and whether that run had read untrusted content or the owner's data before it asked.
- Bounds: at most one open draft per destination, and a small number per run (the work order sets it), with the rest refused as now and counted in the run's summary.
- What the agent reads: refused, the owner has been asked, the card's id, and to carry on without it or wait. Not the grant rules, and not the policy around it.
- A ceiling the owner sets: destinations a draft may never offer (by default, anything that resolves internal, and any destination outside the operator's allowlist), checked when the draft is made and again when the owner decides.

**Not in scope:**
- Any automatic approval. A draft is never approved by anything but the owner's decision on the card, however narrow it is.
- Rules by method and path for a credentialed destination (a candidate of its own); this WO drafts `host:port` grants with a read-only flag only where the grant language already has one.
- Grants for anything but egress (vault, memory, channels).
- Making the refusal text itself useful for every refusal path: that's #946, which this builds on.

## Acceptance criteria

- [ ] A run that asks for a destination with no grant gets a refusal that says the owner was asked, and the owner sees one card for it, naming the destination, the method, the run, and what the run had read before it asked.
- [ ] Keep on the card lets the same request through on retry within the grant's scope; Skip leaves it refused; neither widens anything else. Shown by a real-cell test driving both decisions.
- [ ] A destination over the ceiling (internal, or outside the operator's allowlist) never becomes a draft, and the refusal says the owner can't grant it from the app.
- [ ] A run that asks for 50 destinations makes at most the bound's drafts and one per destination; the rest are refused and counted.
- [ ] Nothing a cell sends can make, change or approve a draft beyond the refused request's own fields: a test sends a crafted request whose host, method and body try to widen the draft, and the draft is the narrowest grant for what was actually refused.
- [ ] A prompt-injection fixture (a fetched page telling the agent to send data to a new host) produces a card that says the run had read untrusted content, and no request reaches that host without the owner's Keep.
- [ ] always-on-bench (WO-045) reports refusal recovery: refused requests retried as is, before and after.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`.
- [ ] If `frontend/` changed: `cd frontend && npm ci && npm run check`.
- [ ] If wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed.
- [ ] Docs that describe the changed behavior are updated in the same change: `docs/arch/trust-boundary.md` (the threat rows below), `docs/local-api.md`, the approvals guide.

## Threat model

| Attack | What stops it |
| --- | --- |
| An injected agent floods the owner with cards until one is approved by habit | One open draft per destination, a bound per run, and the card says what the run had read before it asked |
| An injected agent drafts an exfiltration destination | No automatic approval; the card names where data would go and that the run read untrusted content |
| A crafted request widens its own draft (a wildcard host, another port, a write method) | The broker builds the draft from the refused request's parsed destination and method only; the grant language has no wildcard |
| Each approval becomes the baseline for the next, so access ratchets up | Drafts are checked against the owner's fixed ceiling, not against what's granted now |
| An internal or metadata address offered as a grant | The ceiling refuses anything that resolves internal, as the allowlist does today |
| The refusal teaches the agent the policy | The agent is told only that it was refused and the owner asked, never the rules or other destinations |

## Evidence

Filled in at close.

## Notes

- Ordered next to WO-045 by the maintainer (2026-12-03), so the bench measures how runs recover from a refusal before and after.
- Lessons from another runtime's design, read in its code: it auto-approves a new destination when no credential applies, drafts a proposal from every blocked connection, and measures each proposal against the current policy, so access ratchets up with each approval. Its refusal also tells the agent "do not stop here" and to submit a proposal, which turns an injected request into an approval request. This work order does none of these.
