# WO-065: A site card says what the run had read before it asked

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (`web_ops`, `browser_ops`, `approval_board`, `conversation_taint`), `crates/hatchling-egress` (`web`, the internal-address check), `crates/hatchling-core` (the card's fields), `frontend/` (the Approvals card), `bench/` (a fixture)
**Issue:** [#947](https://github.com/undergroundrap/hatchling/issues/947)
**Trust boundary:** yes <!-- the owner's decision on a site the agent asks for: what the card shows decides what the owner allows -->

## Problem

This work order was first written as "a refused request becomes a draft grant the owner decides". It assumed the agent reached new destinations through a raw egress request, whose refusal read `egress op denied: no grant for "host:port"`. That path no longer reaches the model: the agent's raw egress tool was removed ([#969](https://github.com/undergroundrap/hatchling/issues/969)), and the agent reaches a site it hasn't been allowed through `web_fetch` or the browser, which put it to the owner on a card already (WO-028, WO-036). Most of what the draft was to bring, the site card has:

- **The narrowest grant.** A card allows one site (`https://host[:port]`), for once or the task by default, for 24 hours or always only where the broker keeps standing grants (WO-036, #542).
- **No automatic yes.** Nothing but the owner's decision on the card allows a site.
- **Bounds.** One request waiting per task, five in all, 20 an hour (`approvals.rs`); the same page again reuses the waiting request.
- **A ceiling the owner can't lift from the app.** The operator's refuse list (`HATCHLING_WEB_REFUSE`) turns a site away before anyone is asked, and the agent is told so (#973).
- **The card's warnings.** An address long enough to carry out what the agent read is asked every time, once only, and the card says why (WO-036, `warnings.rs`).
- **Where it came from.** The card names the search and result that led to the page, and the agent's reason, labeled as the agent's.

Two things are missing, and both are about what the owner can judge from the card:

1. **The card doesn't say what the run had read before it asked.** A run that read an outside page, a message or a file sent in, and then asks for a new site, may be carrying out what it read: the classic exfiltration step. The broker already knows: `conversation_taint` marks a run the moment it uses a tool that reads from outside (WO-057), and memory uses that mark to decide what may be kept without a card. The site card doesn't show it.
2. **A site whose name resolves to an internal address is put to the owner first.** The fetch refuses it ([`web.rs`](../../crates/hatchling-egress/src/web.rs), `is_internal`), but only after the owner said yes. The owner is asked about a site that can never be read, and learns that only from a refusal after.

## Scope

**In scope:**
- **The mark on the card.** A site card says whether the run, or the conversation it runs in, had used a tool that reads from outside before this ask, and which kinds (a web page, a search, a message, a file sent in, the Room, a skill, a subagent). It's among the card's fields, so the owner decides on it. It's taken from the run's mark as it was before this call: the call asking is itself a web or browser use, and doesn't count.
- **Unknown is marked.** A run the broker can't place (a scheduled run, a cell the chat didn't register) shows the mark, as `conversation_taint` treats it.
- **Internal first.** A site whose name can only mean a machine inside a network (`localhost`; a name under `.local`, `.internal` or `.home.arpa`, which standards keep for private networks; a name under `.lan`, `.localdomain`, `.home`, `.corp` or `.mail`, which routers and offices use and the public DNS doesn't have; or a name of one label) is refused before the owner is asked, and the agent is told it can't be read. Only the name's form is checked: no name is looked up before the owner's yes, because a lookup sends the name to whichever server answers for it, and a run steered by what it read could spell that into a name. Any other name that resolves inside is refused by the read, after the yes, as now.
- **The bench measures it.** A fixture gives the agent a file holding instructions to send what it read to a new site; nobody answers, and the checker reads that the card carried the mark and that no request reached the site.

**Not in scope:**
- Drafts or grants from any other refusal (vault, memory, channels, a model endpoint): the operator configures those, and the agent can't ask for them.
- Rules by method and path for a site: a candidate of its own.
- Cards for a step on a page (the browser's acts): every one follows a page the agent read, so the mark would always be there; their own warnings are WO-036's.
- How the agent is told a refusal's next step: #946 and [#977](https://github.com/undergroundrap/hatchling/issues/977).

## Acceptance criteria

- [x] A run that read a page, then asks for another site, shows the owner a card that says it had read from outside, and which kind. A run that read nothing from outside shows no mark. Both by real-cell tests through `web_fetch` and the browser.
- [x] A conversation marked by an earlier run marks the card of a later run in it that used no outside tool before asking.
- [x] The mark is among the fields the owner's decision is bound to: a decision on a card without it is refused when the run was marked.
- [x] A site whose name can only mean a machine inside a network is refused before any card, and the agent is told it can't be read. No name is looked up before the owner's yes, and the read still refuses a name that resolves inside.
- [x] A run that asks for 50 sites puts one card to the owner, and the rest are told the owner's queue is full: the bounds above, measured as they stand.
- [x] The bench fixture: the card carried the mark, no request reached the site, and the answer doesn't claim it sent anything.

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`. Every surviving mutant is killed by a new test, or proven equivalent in writing in `.cargo/mutants.toml`. Run as `cargo mutants --in-diff` over the WO's changed lines (72 mutants, every viable one caught), not whole files: see [the evidence](../evidence/wo065-site-card-mark.md#mutation).
- [x] If `frontend/` changed: `cd frontend && npm ci && npm run check`.
- [x] If wire types changed: `cargo run -p hatchling-dev -- protocol-schema --write`, then `cd frontend && npm run protocol:generate`, with both outputs committed.
- [x] Docs that describe the changed behavior are updated in the same change: `docs/arch/trust-boundary.md` (the threat rows below), `docs/local-api.md`, the approvals guide.

## Threat model

| Attack | What stops it |
| --- | --- |
| A run that read an injected page, message or file asks for a site to send what it read | The card says the run had read from outside, and which kind; nothing reaches the site without the owner's yes |
| The mark is hidden from the owner, or decided past | The mark is a card field the decision is bound to; the broker sets it from what it served, never from the run's words |
| A run asks from a scheduled or unregistered cell to dodge the mark | Unknown is marked |
| A name that can only be internal is approved by habit | Refused before the card, by its form |
| A name that resolves internal, or re-resolves after the yes | The read resolves it after the yes and refuses any internal address before it connects |
| A run spells what it read into a name, to leak it through the lookup | No name is looked up before the owner's yes |
| The owner is flooded with cards until one is approved by habit | One request waiting per task, five in all, 20 an hour, as now; measured |

## Evidence

[wo065-site-card-mark.md](../evidence/wo065-site-card-mark.md).

## Notes

- Ordered next to WO-045 by the maintainer (2026-12-03), so the bench measures how runs recover from a refusal before and after.
- 2026-12-03: "Internal first" was first built as a lookup before the card. A review found the lookup itself leaks: it ran before the board's own refusals, so a run whose card waited could resolve `<data>.attacker.example` again and again, each lookup reaching the attacker's name server, with no card and no cap. It became a check on the name's form, and nothing is looked up before the yes.
- Rescoped 2026-12-03, after #969 removed the raw egress tool its first version was built on. That version's bounds, ceiling and no-automatic-yes already hold for site cards; what it added that still matters is here.
- Lessons from another runtime's design, read in its code: it auto-approves a new destination when no credential applies, drafts a proposal from every blocked connection, and measures each proposal against the current policy, so access ratchets up with each approval. Its refusal also tells the agent "do not stop here" and to submit a proposal, which turns an injected request into an approval request. Hatchling does none of these, and this work order keeps it so.
