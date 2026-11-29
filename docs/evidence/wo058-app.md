# WO-058 slice 3: the memory loop on the Memory page

Part of [#782](https://github.com/undergroundrap/hatchling/issues/782) ([WO-058](../workorders/workorder-058-memory-loop.md)). Local API v21, with the wire shape the maintainer approved on 2026-11-27, and their yes to build it on 2026-11-29.

## What it is

- **The report.** The Memory page says what the loop's last run that applied did:
  - "Tidied 2 hours ago: merged 2, corrected 1, kept 3, asked you about 1, 1 waiting for you." Only the counts that aren't zero.
  - "nothing needed changing" when it changed nothing.
  - "The memory loop hasn't run yet: it tidies your memory an hour after you last chat."
  - Off, the sentence starts "The memory loop is off."
  - It's read from the loop's own state (`last_run`, `applied`), which slice 2 already kept: counts, never what it read or wrote.
- **The switch.** "Tidy memory in the background", beside the report. It turns off only this loop (`background_ops::set_loop_on`, from WO-054), and is answered with the report as it now is.
- **The labels.** A memory the loop kept or changed carries "Tidied by the memory loop". It's one kept automatically by a background run, never a chat's, so a chat's automatic keep isn't labelled. One it merged duplicates into lists their words: "It merged these, as saying the same: …".
- **When it isn't read.** Nothing is shown until the broker has said, and nothing with no memory on the install. One it couldn't read says "Hatchling couldn't say what the memory loop last did."
- **It's read as the app connects, as the Memory page or Settings opens, and on Try again,** since the loop runs without the app being told.
- **Found on the real build, before merging:** a page reached by its address (a link, back or forward, a reload) never ran the page-open reads. Only the app's own navigation did. So the report was missing there, and the Ideas page and the Review list had the same gap, from before this slice. The controller now runs one `readOnOpen` from both paths, and connecting reads the loop too. Verified on the trial's side install: opened by its address, the Memory page says "The memory loop hasn't run yet: …" with the switch. The controller has no unit harness; the adapter's tests cover reading on connect (a hand-break that skips it fails 4).

## The wire (v21)

- **A kept memory:** `merged`, the duplicates' words, left out when none. Whether the loop kept it isn't a field: it's `kept_by` automatic from a `run`, since a chat's is from its `chat` and no other run keeps one at once. The app reads that.
- **`manage_memory`:** `loop`, and `set_loop` with `on`, both answered `loop` with a `report`: `on`, `last_run` (Unix seconds or null), and `merged`, `corrected`, `kept`, `asked` and `waiting`.
- **As built, three changes to the approved shape** (recorded in the work order):
  - No `by_loop`: it would say again what `kept_by` and `from` already say, and a fourth flag on a kept memory is one more to keep in step.
  - `merged` holds words, not ids: the duplicates are retired, so no listed id names them. `replaces` already does the same.
  - The answer carries `on`, for the switch.
- **v20 went to #834,** so this is v21.
- **Two things that answer `failed`:** `set_loop` with scheduling off, and either op asked of `memory_keep::handle_kept_op`, which has no key to the schedule store. The API asks `memory_loop_report::handle`, which has it.

## Tests

**Rust:**
- **`memory_loop_report_tests.rs`:**
  - the report before the first run, then after one, with every count;
  - the switch off and on, turning off only the memory loop;
  - no memory (`off`), and no schedule store (never run, can't be switched);
  - asked without the key, `failed`; a state that can't be read, `failed`;
  - the labels: a merge by a background run listed automatic, from a run, with the duplicates' words; a chat's automatic keep listed from its chat, and an approved one as the owner's, each with none merged.
- **`ui.rs`:** the v21 wire form of every new op, answer and field, and a listing from before v21 reading as none.

**The app:**
- **`live-memory.test.mjs`:**
  - "N minutes ago", "N hours ago", "N days ago", and a clock behind the broker's;
  - each form of the report;
  - the switch, and every answer it can get;
  - a loop not read, and memory off;
  - Try again and opening the page each read the loop;
  - a memory's `byLoop`, true only for one kept automatically from a run, and `merged`;
  - the default clock.
- **`memory-page.test.mjs`:** the report and the switch, which asks the broker and says its answer; nothing shown unread or off; the failed notice; the label and the merged words.

## The gate

On the sandbox, after a green pre-flight on the tree (fmt, clippy on 1.98.1 and 1.85.0, the workspace build, and the tests of core, memory, the broker, the agent and the run cells):

- **The whole workspace's tests:** 4,879 passed, 0 failed. `hatchling-dev audit`: all checks passed. `protocol-schema`: the schema matches the Rust types.
- **Hand-breaks in the broker: all 4 caught**, the report's tests run unbroken first:
  - what it merged never said;
  - the switch ignoring the owner;
  - the report saying on whatever the switch;
  - the report dropping a count.
- **Mutation on the broker's changed lines:** 5 mutants, 1 caught (`delete !` on the schedule store's check), 4 unviable (each replaces a whole function with a `Default` its type doesn't have), none missed.
  - The rest of the new code has no operator for cargo-mutants to change: its matches name every variant, and its closures aren't mutated. The hand-breaks above, and the tests' every branch, are what hold it.
- **The app** (Windows, by hand from Git Bash):
  - `npm run check`: 660 passed;
  - the live adapters' and the operator's coverage: 100% lines, branches and functions, `memory.js` listed;
  - **hand-breaks: all 8 caught**:
    - the switch never asking the broker;
    - no label for the loop's memories;
    - what it merged not shown;
    - the loop never read;
    - the report showing counts of zero;
    - the switch's answer not kept;
    - a chat's automatic keep labelled the loop's;
    - an approved memory from a run labelled the loop's.
