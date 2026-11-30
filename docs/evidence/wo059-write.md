# WO-059 slice 2: your memory as a file, written

Part of [#853](https://github.com/undergroundrap/hatchling/issues/853), [WO-059](../workorders/workorder-059-your-memory-as-a-file.md).

## What it is

- **The broker reads the edited document back** (`memory_document::parse`):
  - a `# ` line is the title, a `## ` line one of the document's headings, `- ` or `* ` starts a bullet, a line indented two spaces continues it, a blank line ends it;
  - each bullet's reference is the last thing in it. A comment there that starts `m:` must be a reference exactly, or the save is refused; any other comment is the owner's words;
  - a heading it doesn't have, or a line that's none of these, refuses the save: no line of the owner's is dropped unsaid;
  - at most 500 bullets, and 48 KiB of text, inside one frame of the local API (#863).
- **It works out what the save changes** (`plan`):
  - a bullet in its memory's words, under its kind's heading: nothing;
  - its words changed: the owner's correction, kept as their own words (`Words::Owner`, shown as from `edit`), keeping the memory's reasons, and the old memory retired (`superseded`), never removed;
  - only its heading changed: its kind;
  - no reference: a new memory of its heading's kind;
  - a memory no bullet names: forgotten, as Forget does, its words refused from then on (#803);
  - forgetting comes first, so words a forgotten memory held can be kept in another bullet.
- **It refuses, naming the bullet**, anything it can't keep as written:
  - a new, changed or moved memory under Other or no heading;
  - two bullets naming one memory, or saying the same words;
  - a reference to a memory that isn't kept;
  - words that fail the agent's own check, as the owner's (`check_owners`): empty, over the bound, or a day relative to today. Unlike the agent's, they needn't say why or how it applies (decision 2);
  - words that hold a secret the vault holds (`held_check`, for `MemoryEdit`). Not known is yes. The reason never names the secret.
- **It's compare-and-write:** the save names the version it was made from, and nothing is applied unless the memories are still that version. It's checked again just before writing. Otherwise the answer is the document as it now is.
- **Unconfirmed, it says what it would do** (`would_save`) and changes nothing. Confirmed, it applies, and answers with the document as it now is (`saved`). None of it counts in the day's automatic keeps (decision 3).
- **Local API v25:** `manage_memory`'s `save_document`, answered `would_save`, `saved`, `changed_since` or `not_saved`; a memory's `from` may be `edit`. The owner's alone, routed with the vault's key. `KeptOp` is a UI type, and no session op reaches it.
- **The app:**
  - The MEMORY file opens to read, with Edit (in the toolbar and the menu), and the editor keeps the references in the source.
  - Save asks for the preview first, then "Save your memory?" with what it will keep, change and forget. When it forgets, it asks again on its own: "Forget 1 memory?", that it can't be undone. Cancel or Escape at either keeps the edit.
  - Saved, the file shows Hatchling's document as it now is, the new memories' references included.
  - Changed since: nothing saved, and the file as it now is is shown in a dialog over the edit, read-only. The edit stays open, and the next save is made from the file as it now is. An unsaved edit is there again when MEMORY is reopened.
  - Not saved: "Not saved. Bullet 2: it says the same as bullet 1."
  - The confirm dialog says when it's closed without its action (`cancelled`).

## Threat model, as built

- **The agent can't reach it:** `save_document` is a `KeptOp`, carried only by the owner's `manage_memory`, and routed where the vault's key is.
- **A secret pasted in** is refused before anything is written, naming the bullet, never the secret.
- **A race with the memory loop or the agent** applies nothing: the version is compared before the plan, and again just before the writes.
- **A mistaken mass deletion** needs its own confirmation, saying how many and that it can't be undone. Each forgotten memory's words are refused afterwards, so the agent doesn't ask for them back.
- **A broken reference** refuses the save, so a memory isn't silently forgotten and kept again as a copy.
- **No HTML from memory text,** as slice 1: the read view and the file as it now is are the app's own Markdown, and nothing in the frontend parses HTML.

## Tests

- **`memory_document_tests.rs`:**
  - the rendered document reads back as its memories, CRLF, `* `, empty bullets and other comments included;
  - what the document never holds is refused by line or bullet, every broken shape of reference, and the 500-bullet bound and one under it;
  - each edit is the change it looks like (correction with reasons, move, new of its heading's kind, forget first, everything removed);
  - each bullet that can't be kept refuses the save, naming it;
  - end to end on a real store: the preview changes nothing; confirmed, the correction is the owner's and the old memory retired, the new one from `edit`, the forgotten one refused, the moved one rekinded, and the day's keeps untouched;
  - a stale version, a secret, a save over the bound, a stray line, and memory off: nothing applied;
  - the real save asks the vault.
- **`ui.rs`:** `save_document`, each answer and `edit` on the wire.
- **Frontend:**
  - `memory-file.test.mjs`: the whole save in the app, both confirmations, declined at either, forgetting one or many, nothing to change, each refusal and failure, changed since with the file beside the edit, and the dialog's `cancelled`;
  - `live-memory.test.mjs`: each save answer, the list read again once saved, and a memory from `edit`.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,900 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks in the broker: all 15 caught**, the tests run unbroken first: a stale version saved; a preview applying; a secret saved; a removal not forgotten; a correction not retired; a new bullet not of its heading's kind; Other taking new memories; a memory named twice; the same words twice; an edit kept as the agent's; forgetting last; a broken reference read as words; a save past its bound; a relative day kept; an unknown heading read.
- **Mutation on the changed lines** (the broker and memory crates): 87 mutants, 69 caught, 18 unviable, none missed.
  - **The first run missed 6, and one hand-break wasn't caught.** The save checks the version twice, so breaking the first check was hidden by the second. Neither check was tested alone, nor were a correction keeping `absence`, the bound at exactly 48 KiB, the save's clock, or `owner_words` in its own crate.
  - **Tests added:** a stale preview is told so; the vault's check, which runs between the two, changes the memory, and nothing is applied; a correction of an absence keeps it; a text at the bound is read, not refused for its size; what's kept is kept now; and the record of the owner's own words.
- **The frontend:** `npm run check` green, and the live and operator coverage gates at 100%, run by hand. Hand-breaks, all 7 caught: forgetting with no confirmation of its own; a save with no preview; a changed file's version not taken; the file not read again once saved; a cancel not said; a save not reading the list again; the editor showing the draft once saved. The first run missed two, as the saved draft and Hatchling's document said the same; the test's saved document now differs from the draft.
- **The wire types,** regenerated from the schema (`protocol-schema --write`, `npm run protocol:generate`).
- **Main merged in:** the tree after the merge is the one gated, byte for byte.

## Found by the trial, fixed here

On the side install, the "as it is now" view opened in the app's one dock, so it replaced the edit, and the draft, kept under the old version's key, was gone when MEMORY was reopened. Now it's a dialog over the edit, and the draft has one key, so reopening restores it. A memory the owner wrote is dated "Written by you", not "Approved by you". Frontend only: `npm run check` green, coverage at 100%, and 3 more hand-breaks caught (the draft keyed by version, the view replacing the edit, a written memory dated as approved).

The same trial found [#865](https://github.com/undergroundrap/hatchling/issues/865): in the same conversation, the agent replaced the owner's edit with an older fact from its context. It's the broker's rule for chat corrections, not this slice's, and has its own issue.
