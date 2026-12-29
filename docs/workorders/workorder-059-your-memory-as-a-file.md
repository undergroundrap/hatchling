# WO-059: Your memory as a file

**Status:** CLOSED
**Area:** `crates/hatchling-broker` (the document, its parse and its apply), `crates/hatchling-core` (the UI ops), `frontend/` (the identity panel's MEMORY cover, the Markdown editor in the live app)
**Issue:** [#853](https://github.com/undergroundrap/hatchling/issues/853)
**Trust boundary:** yes (the owner's memory written from the app)

## Problem

The demo gives the owner two places for memory:

- **The MEMORY cover in the identity panel,** beside SOUL, which opens the memory as one Markdown document to read and edit, with Edit and Download, like a `MEMORY.md`.
- **The Memory page,** which manages it: what's kept and where it came from, what waits for the owner, whether memory is automatic, and the memory loop.

The live app has only the second half:

- **The covers come from the demo's fixtures,** so connected to Hatchling, the identity panel shows no MEMORY at all.
- **Editing is refused:** `memory.save` answers "Tell the agent in the chat".
- **On the Memory page, the owner can Forget, nothing else.** To change one word of a memory, they have to ask the agent, approve its words, and forget the old one.

An owner can't read everything the agent is given about them as one document, or fix it themselves. That's the plainest form of control over memory, and the demo promises it.

## The design

### What the owner sees

- **The identity panel's MEMORY cover opens the document:** every memory the agent is given (the recall tag, the owner's scope), grouped under the Memory page's kind headings:
  - About you;
  - How you want it to work;
  - About your work;
  - Where something is.

  It shows one bullet per memory, its words as kept, and the date of the newest. Memories with no kind are under "Other".
- **Edit** turns it into a Markdown editor, the demo's (`markdown-editor.ts`).
- **Save** shows what will change before anything does: "Keep 1, change 2, forget 1". Forgetting needs its own confirmation, saying how many and that it can't be undone. Then Hatchling applies it.
- **Download** saves it as `MEMORY.md`.

### What a save does

The broker owns both the document and its reading. The app sends only the edited text and the version it started from.

- **Each bullet carries its memory's id** in a reference the editor keeps but rendering hides. The bullets with no reference are new, and those whose reference is missing were removed.
- **The changes:**
  - **A bullet whose words changed** is a correction. It's kept as the owner's (`kept_by: owner`, `approved`, `from: edit`), and it supersedes the old one, which is retired, never removed (WO-048).
  - **A bullet removed** is forgotten, as Forget does. Its words join the refusals (#803), so the agent doesn't ask for them back.
  - **A new bullet** is kept as the owner's, of the heading it's under.
  - **A bullet moved to another heading** changes its kind.
- **Every word saved passes the proposal check** (`memory_proposal::check`), as the agent's do: not empty, within its bound, and no relative date. It also passes the secret check: words that hold a secret the vault holds are refused, and the save says which bullet. The owner's own words are trusted for what they say, never for what they may hold.
- **It's compare-and-write:** the save names the document's version, a fingerprint of the memories it was made from. If any changed since, because of the memory loop, the agent or another tab, nothing is applied, and the owner is shown the document as it now is, with their edit kept to redo.
- **A refused bullet refuses the whole save,** and says which and why: nothing is applied. When a change can't be written, on a full disk say, those before it stay. The owner is told in the chat, and shown the document as it then is.

### Wire shape (for the maintainer's approval)

Written as v23. #857 took v23 first, so `document` is v24 (slice 1), and `save_document` v25 (slice 2). As built, a save that isn't applied is answered `not_saved`, not `refused`, so it isn't mistaken for the API's own refusal of an action; and it's bounded at 48 KiB of text, inside one frame of the local API (#863).

```text
UI schema v23:
  manage_memory
    + {"op": "document"}
        -> {"result": "document", "text": "<markdown>", "version": "<fingerprint>"}
    + {"op": "save_document", "text": "<markdown>", "version": "<fingerprint>", "confirm": bool}
        -> {"result": "saved", "kept": n, "changed": n, "forgotten": n, "document": ..., "version": ...}
         | {"result": "would_save", "kept": n, "changed": n, "forgotten": n}   (confirm false: what it would do)
         | {"result": "changed_since", "document": ..., "version": ...}
         | {"result": "refused", "bullet": n, "reason": "<the check's reason>"}
  a kept memory's from
    + {"from": "edit"}   the owner wrote it in the document
```

The owner's alone, like `set_mode` and `set_loop`. No session op reaches it.

## Threat model

- **The agent, or anything that drives it** (a page, a paste, a file), never reaches these ops. They're the owner's, on the UI and API sockets, as `forget` is. What the agent can do is unchanged: it proposes, and the owner or the broker's rule decides.
- **What's in the document comes from memory, which may hold text an attacker got kept once.** It's rendered as text and Markdown without HTML, with the app's link rules (`safeLink`), never as markup. The editor shows the source.
- **A secret pasted into the document** is refused by the vault's check before anything is written, and the reason names the bullet, never the secret.
- **An edit that races the memory loop or the agent** can't overwrite what changed: compare-and-write on the version, and the loop's fingerprints already guard its side (WO-058).
- **A mistaken mass deletion** needs the save's own confirmation, which says the count. Each forgotten memory is retired with the run's record, as Forget does.
- **Size:** the document is bounded (the memories the agent is given, at most its recall bound), and a save is bounded in bytes and bullets.

## Scope

**In scope:**
- the broker's document (render, parse, diff, apply, compare-and-write) in a module of its own;
- the UI ops and `KeptFrom::Edit`;
- the live identity panel's MEMORY cover, the editor wired to the ops, the preview of a save and its confirmation, and the changed-since and refused states;
- the docs (`local-api.md`, the Memory page's text).

**Not in scope:**
- **SOUL and IDENTITY** (the agent's persona and character): the 0.13 identity work ([#612](https://github.com/undergroundrap/hatchling/issues/612)).
- **The agent writing the document:** it proposes, as now.
- **Memory outside the owner's scope** (the agent's project notes).
- **Undo** of what the loop changed ([#793](https://github.com/undergroundrap/hatchling/issues/793)), which this makes easier but doesn't do.

## Slices

1. **Read:** `document`, the MEMORY cover and the read view, and Download.
2. **Write:** `save_document` with its preview, confirmation, compare-and-write and checks, and the editor wired to it.
3. **A trial on the side install:** the owner edits, adds, moves and removes memories while the memory loop runs; a pasted secret is refused; a stale save is caught.

## Acceptance criteria

- [x] The live identity panel shows a MEMORY cover that opens every memory the agent is given, as one document grouped by kind.
- [x] An edited bullet is kept as the owner's correction, and the old one retired, not removed.
- [x] A removed bullet is forgotten, its words refused afterwards, and only after a confirmation that says how many.
- [x] A new bullet is kept as the owner's, of its heading's kind.
- [x] A bullet that fails the proposal check or holds a vault secret refuses the whole save, naming the bullet, and nothing is written.
- [x] A save made from a version that changed since applies nothing, and shows the document as it is now.
- [x] No session op, and no grant an agent holds, reaches `document` or `save_document`.
- [x] The document renders no HTML from memory text.
- [x] Each slice has its evidence record, with hand-breaks of each rule above.

## Gates

The usual:
- fmt, clippy on both toolchains, the whole workspace's tests, the audit;
- hand-breaks for each rule above;
- mutation on the changed lines (kill floor 1.0);
- the frontend check, with the live adapters' coverage at 100%;
- the wire types regenerated, and the docs in the same change;
- then the trial.

## Evidence

Each slice commits its evidence under `docs/evidence/`.

- Slice 1, read: [wo059-read.md](../evidence/wo059-read.md).
- Slice 2, write: [wo059-write.md](../evidence/wo059-write.md).
- Slice 3, the trial: [wo059-trial.md](../evidence/wo059-trial.md), and the two faults it found, fixed in #867: [issue-866-curation.md](../evidence/issue-866-curation.md).

## Notes

- **Asked for by the maintainer on 2026-11-29,** from the demo's MEMORY cover. The Memory page stays the place for what waits, the loop and the mode.
- **The maintainer's decisions (2026-11-29): approved as proposed,** with the UI v23 wire shape above:
  1. **A bullet keeps its memory's id in a hidden reference.** The editor keeps it, and rendering hides it.
  2. **`why` and `how_to_apply` stay on the Memory page.** The document holds each memory's words only, so it reads as a file and parses simply. A changed bullet keeps its memory's reasons.
  3. **The owner's edits don't count in the day's 20** (WO-057). The limit is on what's kept without the owner asking.
