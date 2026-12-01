# WO-062, slice 2: the map on the Memory page

Part of [#891](https://github.com/undergroundrap/hatchling/issues/891), [WO-062](../workorders/workorder-062-memory-map.md). Slice 1: [recall stats and `usage`](wo062-recall-stats.md).

## What it is

- **`LiveMemory.usage()`**: the map as the page shows it. It's read with `manage_memory` `usage` when the Memory page opens, after what's kept, the mode and the loop. It isn't read on connecting, since only that page shows it.
- **Turned into the page's words by `usageOf`:**
  - each source named, and "Other chats" summed across side chats;
  - sizes (`sizeOf`) and ages (`agoOf`);
  - a share in plain words (`shareOf`: "all", "about a third", "about 7 in a hundred");
  - one health sentence (`healthOf`);
  - the MEMORY file against its limits.
- **The view** (`appendMap`, between the memory loop and the review queue):
  - "Your memory, measured";
  - the health sentence;
  - a bar split by source;
  - a legend naming each part in words with its count. The bar is `aria-hidden`, and colour is never the only sign.
  - a table, a row per scope: memories, size, last used, last changed;
  - the MEMORY file line.
  - **States:** nothing until the broker has said; "couldn't measure your memory just now" if it couldn't; nothing on an install without memory.
- **Styles:** scoped rules in `app.css` beside the memory loop's, from the design tokens.
- **Docs:** [Reading your memory map](../memory-map.md), linked from `docs/local-api.md`'s `usage`.

## Seen on the side install

A release build of this branch (slice 1's broker, slice 2's app) ran on the side install (`/var/tmp/hfr`, gemma4:12b). The harness ran three tasks at schema 28:
- remember the owner's sister is Priya: kept;
- remember a dentist appointment: waiting for approval, since that conversation's words didn't say all of it;
- recall the sister's name.

On the Memory page:

- "Your memory, measured: Hatchling can show the agent all of your memory at once."
- "1 memory, 34 bytes, by where they came from:", a full bar, and "Your chat: 1 memory".
- A row: "Yours, 1 memory, 34 bytes, last used today, last changed today". Last used is today because the recall task really gave the memory to a run, as the broker's record shows.
- "Your MEMORY file is 147 bytes of 48 KB, with 1 of 500 memories."
- The dentist appointment waiting for approval below the map, not counted: it isn't kept.
- **At phone width** (375 px), it fits with no horizontal scroll: the table ends at 351 px.

## Tests

- **`live-memory.test.mjs`:**
  - `usage` is read when the page opens, after the loop, and not on connecting; `off` and `failed` are each kept as such.
  - A map with every source, chats summed, three scopes, recall ages, the health sentence and the file line.
  - Every source's name, size, age and share, and each health sentence.
  - The live adapter stays at 100% lines, branches and functions.
- **`memory-page.test.mjs`:**
  - the map's words, legend, scope row, bar widths, and the bar hidden from assistive technology;
  - one memory said in the singular;
  - an empty store;
  - a map that couldn't be read;
  - nothing shown unread or off.

## The gate

- **The frontend:** `npm run check` green: typecheck, lint, the design check, the protocol and seam checks, format, 705 unit tests, 312 live-adapter tests at 100% lines, branches and functions, and 16 operator tests.
- **No Rust change** beyond slice 1, whose gate is in its own record. CI runs the whole gate on this pull request.
