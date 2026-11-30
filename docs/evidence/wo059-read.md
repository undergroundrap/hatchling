# WO-059 slice 1: your memory as a file, read

Part of [#853](https://github.com/undergroundrap/hatchling/issues/853), [WO-059](../workorders/workorder-059-your-memory-as-a-file.md).

## What it is

- **The broker makes the document** (`memory_document`):
  - a `# Memory` title, then a `## ` heading for each kind kept, in the Memory page's order and words (About you, How you want it to work, About your work, Where something is), and Other for a memory with no kind;
  - under each heading, the oldest first, then by id, a bullet with the memory's words as kept, later lines indented to stay in it;
  - each bullet ends with its memory's reference, `<!-- m:user/<id> -->`, so the save (slice 2) can say which memory each bullet is;
  - only the owner's scope: the agent's project notes aren't theirs to read as a file.
- **Its version** is SHA-256 over each memory's id and its WO-058 fingerprint (words, tags and record), in id order. Any change to a memory, one more or one fewer, changes it, and their order doesn't. Slice 2 compares a save against it.
- **`manage_memory`'s `document`, local API v24**, answered `document` with `text` and `version`. It's one of the owner's kept ops, on their UI and API sockets. `KeptOp` is a UI type, and no session op reaches it.
- **The app:**
  - Connected, the identity panel's MEMORY cover is the owner's memory, dated by the newest memory kept. SOUL isn't shown when connected: it's the 0.13 identity work (#612).
  - Opening it reads the document from Hatchling each time, and shows it in the demo's Markdown editor, read-only (no Edit, no formatting: a format would start an edit), with the references hidden.
  - **Download Markdown** saves `MEMORY.md` without the references.
  - Couldn't read, memory off, or not read yet, it says which and opens nothing.
  - With nothing kept, it says "Nothing kept yet."
  - The demo keeps its own sample covers.
- **Downloads work connected** (`support.download` in the live adapter): made on this device, nothing sent. The Support page's setup and issue notes were refused when connected before this.

## Threat model, as built

- **The agent can't reach it:** `document` is a `KeptOp`, which only the owner's UI action `manage_memory` carries.
- **No HTML from memory text:** the frontend builds every element itself, and nothing in it parses HTML (no `innerHTML`, `insertAdjacentHTML` or `DOMParser`). A test opens a document whose memories hold `<img onerror>`, `<script>` and a `javascript:` link: no such element is made, no link goes to `javascript:`, and the words show as text.
- **The references** are hidden only in their exact shape at a line's end (`<!-- m:<scope>/<1–128 of [A-Za-z0-9_-]> -->`). Anything else in a memory's words, a comment included, shows as written.

## Tests

- **`memory_document_tests.rs`:**
  - the headings in order, oldest first, ties by id, no empty heading, later lines kept in the bullet, the title alone when nothing's kept;
  - the version moves with words, kind, record, ids, one more or fewer, and not with order.
- **`memory_keep.rs`, `the_owner_reads_their_memory_as_one_document`:** end to end through the owner's op. Each bullet's reference is the id the list gives; read again unchanged, it's the same; forgotten, a memory leaves it and the version moves.
- **`ui.rs`:** `document` and its answer on the wire.
- **Frontend:**
  - `memory-file.test.mjs`: the cover, the read view without references, read-only, Download without references, each reason it can't open, nothing kept, the demo's covers, and no HTML from memory text;
  - `live-memory.test.mjs`: reading the document and each answer, the newest day, a change answered with a document, and `readable`;
  - `live-adapter.test.mjs`: a download made locally with nothing sent, and its file name and bounds.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,891 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks in the broker: all 9 caught**, the tests run unbroken first: not oldest first; ties not by id; the version ignoring ids; the version following order; an empty heading written; later lines leaving the bullet; no reference; the document answered with the list; kinds mixed.
- **Mutation on the changed lines:** 16 mutants, 12 caught, 4 unviable, none missed.
- **The frontend:** `npm run check` green, and the live and operator coverage gates at 100%, run by hand. Hand-breaks, all 7 caught: the references shown; Edit offered; formatting offered; Download saving the references; no MEMORY cover when connected; the file read from the list; a download not saying nothing was sent.
- **The wire types,** regenerated from the schema (`protocol-schema --write`, `npm run protocol:generate`).
