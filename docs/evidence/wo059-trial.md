# WO-059: the trial

Part of [#853](https://github.com/undergroundrap/hatchling/issues/853), [WO-059](../workorders/workorder-059-your-memory-as-a-file.md) slice 3. Run on 2026-11-30 with gemma4:12b on Ollama, in a side install on the maintainer's demo machine: its own state, sockets and port, beside the real install and never touching it. Each round started from a fresh side install.

## Round 1: slices 1 and 2 (#862, #864)

| Step | What happened |
| --- | --- |
| "A few things about me, please remember them: I live in York. My cat is called Pepper. I like short answers with no fluff." | Three memories were kept at once. |
| The MEMORY cover, in the identity panel | Shown when connected, dated by the newest memory. It opened the memories grouped as the Memory page groups them, with the references hidden, read-only, with Edit. |
| Edit: York to Leeds, a new "They have a dog called Rook.", "short answers" moved to About you, Pepper removed | Save asked "Save your memory? Keep 1, change 2, forget 1.", then on its own "Forget 1 memory? … This can't be undone." Saved, the file showed Hatchling's document. The Memory page showed "They live in Leeds." with "It replaced 'They live in York.'" and "Written by you in your MEMORY file", Rook from the file, and Pepper gone. |
| A new bullet holding a throwaway secret, put in the side install's vault for the trial | "Not saved. Bullet 1: it holds something Hatchling keeps as a secret…", never naming it. The edit stayed. |
| An edit open while a memory was forgotten on the Memory page, then saved | "Your memory changed since you opened it, so nothing was saved." The file as it now is was shown. Saved again, a bullet naming the forgotten memory was refused ("it names a memory that isn't kept"); without it, "Change 1" was saved. |

**Found and fixed in #864:** the file as it now is opened in the app's one dock, replacing the edit, and the draft, kept under the old version's key, was gone when MEMORY was reopened. Now it's a dialog over the edit, and reopening restores the draft. A memory the owner wrote is dated "Written by you". Checked again on the side install.

**Found, with their own issues:**
- [#865](https://github.com/undergroundrap/hatchling/issues/865): back in the same chat, the owner said only "Also, remember that I work from home on Fridays." The agent kept "They live in York." from the first message, replacing the Leeds edit at once, "contradicting Leeds in memory".
- [#866](https://github.com/undergroundrap/hatchling/issues/866): Tidy now's first run read the conversation from its first message and kept "The owner lives in York, has a cat named Pepper, and prefers short answers with no fluff.", bringing back what the owner had forgotten, in new words.

## Round 2: with #865 and #866's fix (#867)

The build was tree `5fcb259a`, the one gated. The same opening message kept "They live in York." and "Their cat is named Pepper." at once, as this turn's message said both. "Short answers" was refused by the agent's own check, as it gave guidance no reason.

| Step | What happened |
| --- | --- |
| Edit: York to Leeds, Pepper removed | "Change 1, forget 1", saved. The curation was marked at exchange 1. |
| "Also, remember that I work from home on Fridays." | The agent asked to keep Fridays, refused by its check (work with no reason given), and didn't ask for York this time. It thought for four minutes and was stopped. #865's case wasn't reproduced; its end-to-end test covers it. |
| Tidy now | "Tidied just now: 1 waiting for you." The loop proposed "The owner lives in York." from the first message, from before the edit. It **waited** for the owner and wasn't kept. Leeds stands, and Pepper didn't come back. |

**Found:** [#868](https://github.com/undergroundrap/hatchling/issues/868): that waiting card says only "Asked by a scheduled or background run", not that it rests on words from before the owner's edit.

## Not shown here

- **#865 on a real model:** the agent didn't ask for the old fact again in round 2. The chat's rule is shown end to end through a chat run's session in `serve.rs`'s tests.
- **The agent's own habits:** it gave guidance and work no reason, so its keeps were refused, and it said "I've noted it" without keeping it. That's [#811](https://github.com/undergroundrap/hatchling/issues/811), next.
