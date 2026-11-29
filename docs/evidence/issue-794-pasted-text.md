# #794: pasted text isn't the owner's own words

Closes [#794](https://github.com/undergroundrap/hatchling/issues/794). Part of WO-058's list before its real-model trial.

## What it was

What the owner sends in chat is origin `Owner`, even text they pasted from elsewhere: a page, an email, a document. Automatic memory (WO-057) and the memory loop (WO-058) keep only what the owner said, and a paste wasn't told apart. So a "remember that ..." inside pasted text could be kept automatically as the owner's own words.

## The maintainer's call

**Recognized, not tainting** (2026-11-28). Owners paste often, prompts and messages included. Tainting the whole conversation would hold every automatic memory in it, the owner's typed words too. So it's per message:

- **A paste is recognized by its shape** (`conversation_taint::pasted`): over 1,500 characters, or 3 or more paragraphs. A message the owner wrote that long only isn't kept from without them, which is the safe side to be wrong on.
- **In the chat:**
  - each run holds the pastes it was given (`given`): its message, its history and what it was told earlier, and further messages handed to it mid-run;
  - a memory the agent asks to keep that a paste's words support (#805's `supports`) isn't clean, so it waits on the owner's Review page (`from_paste`);
  - the conversation isn't tainted, and what the owner typed is kept at once as before.
- **In the memory loop:** a pasted message's record is outside content, so nothing is kept from it alone, and it supports nothing.

**Still to come, with WO-058 slice 3 (UI schema v20):**
- a **Pasted text** chip on a recognized message;
- the composer marking a paste, so it's known rather than guessed by shape;
- the owner's switch "Count what I paste as my own words", off by default, with a plain warning.

## Tests

- **`conversation_taint`:**
  - a message shaped like a paste reads as one, at each bound: exactly 1,500 characters isn't one and 1,501 is; counted in characters, not bytes; 2 paragraphs aren't one and 3 are, CRLF too; blank paragraphs aren't counted;
  - a run holds its pastes, not what the owner typed, knows a memory its pastes support, isn't tainted by them, and holds them within a bound, the oldest let go.
- **`chat_run`:** a pasted message is recognized for its run, and doesn't taint the conversation.
- **`serve`, end to end:**
  - a memory from a paste waits on the Review page, while typed words are kept at once;
  - a pasted further message is held for the run it's handed to.
- **`memory_loop`:** a message shaped like a paste is outside content to the loop, and a typed one stays the owner's.

## Also

The broker's unit tests passed 2,048, and the test harness's generated list of them passed 16 KiB, which clippy 1.85 flags as a large stack array with no span. The broker's tests allow that lint, with the reason.

## The gate

On the sandbox, after a green pre-flight on each tree (fmt, clippy on 1.98.1 and 1.85.0, and the tests of core, memory, the broker, the agent and the run cells):

- The whole workspace's tests: 4828 passed, 0 failed. `hatchling-dev audit`: all checks passed.
- **Hand-breaks**, each caught:
  - a paste counted as the owner's by the loop;
  - length alone not counted as a paste;
  - a run forgetting its pastes;
  - a paste's words kept at once;
  - pastes in further messages not held;
  - a chat run not told its pastes.
- **Mutation** on the broker's changed lines: 30 mutants, 28 caught, 1 unviable, 1 missed. The miss was the pastes' byte bound compared with `>=`: no test held pastes exactly at the bound. One does now, and the mutant applied by hand is caught.
