# #835: the Memory page says only what it read

Closes [#835](https://github.com/undergroundrap/hatchling/issues/835). Found by WO-058's smoke test, before its real-model trial.

## What it was

The live Memory page had no state for a list it hadn't read. On the side install (gemma4:12b, main at #833), the memory loop had just kept two memories, and the page showed none, twice:

- **On a page whose connection had dropped,** it said "Nothing kept yet." The Library, in that same session, said it couldn't read.
- **On a page loaded without its session,** it said "Nothing kept yet." and described the asking mode. The install keeps automatically.

Two causes:

- **`LiveMemory` never recorded whether its list was read.** A failed read left the list empty, and the page rendered an empty list as "Nothing kept yet.". An unread mode fell through to the asking mode's words.
- **It read the list only on connecting and after an approval or Hatchling's notice.** The memory loop keeps memories with neither, so a page open since before a run never listed them.

## What it is

- **`MemoryListView`** (`session/memory.ts`): `unread`, `read`, `failed` or `off`, kept by `LiveMemory.refresh`.
  - A read that fails keeps what was last read, now said as such, and draws the page again once.
  - Memory off on the install lists nothing.
- **Opening the Memory page or Settings reads what's kept, then the mode,** when connected. `retry()` does both at once, for Try again.
- **The Memory page:**
  - says "Hatchling couldn't read your memory." with Try again, never "Nothing kept yet.";
  - with something read before, lists it under "This is what it last read.";
  - not read yet, says so;
  - with no memory on the install, says so;
  - gives a mode's intro and how-it's-kept words only once the broker has said the mode.

## Tests

- **`tests/unit/memory-page.test.mjs` (new):** read and empty in each mode; a mode not yet said described as neither; a failed list, in every mode, never "Nothing kept yet." and Try again reading again; not read yet; a failed re-read showing what was last read; memory off.
- **`tests/unit/live-memory.test.mjs`:**
  - unread, read, failed (unsent and refused, drawn once), then off;
  - Try again reads the list, then the mode;
  - opening reads the list and the mode, and lists what was kept since.

## The gate

- **`npm run check`:** 653 tests passed, 0 failed, with typecheck, lint, design, actions, protocol, seam and format checks.
- **Coverage, each run by hand from Git Bash** (the npm scripts' globs match nothing under cmd):
  - the live adapters: 100% lines, branches and functions, `memory.js` listed;
  - the operator: 100%;
  - the whole app: 88.63% lines, 95.23% branches, 87.20% functions, over its floors.
- **Hand-breaks: all 3 caught**, the tests run unbroken first:
  - the page treating every list as read: 4 page tests fail;
  - opening reading only the mode: 2 adapter tests fail;
  - a failed read not recorded: 2 adapter tests fail.
