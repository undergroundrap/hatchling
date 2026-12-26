# WO-081: What you said can be found again

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-broker` (the conversation store, what a memory search answers, forgetting, the nightly run), `crates/hatchling-core` (session protocol, UI API), `crates/hatchling-memory` and `crates/hatchling-agent` (how a search's answer is shown), `frontend/` (Memory, Data controls, "New conversation")
**Issue:** [#1459](https://github.com/undergroundrap/hatchling/issues/1459)
**Trust boundary:** yes (the owner's own words kept for longer, and given to more runs than before)

## Problem

Hatchling forgets what its owner said in passing. It keeps short memories, and only what the agent or the nightly run (the memory loop, WO-058) picks out becomes one. The conversation itself goes once a new one is started. What nobody picked is gone.

Measured on 16 simulated five-week lives, 240 questions: 150 answered right, 90 missed, and none because a kept memory wasn't found. In 76 of the 90, the fact was never proposed, or was still waiting for the owner. In 87 of the 90 the agent had searched its memory. The owner's own message was there to be found all along: a plain word search puts the right one in the first five for 81 of the 90.

## Scope

Three slices, each released alone, in this order.

- **A. The owner's earlier messages can be searched.** Kept sealed, found by the memory search the agent already has.
- **B. One chat no longer spoils the night.** The nightly run reads the chats that read from outside apart from those that didn't, so one doesn't hold up the others' facts.
- **C. The nightly run answers for every message,** and looks for lasting wishes by itself.

**Not in scope:**

- Search by meaning. A question that shares no word with the message finds nothing.
- The agent's answers, files and pages. "What did you tell me last week?" stays unanswered.
- Messages from connected apps, and hits for schedules.
- Making memories of old messages. A search answers; it doesn't grow memory.
- Editing a message, or deleting one sentence of it.

## Slice A: how it works

### What's kept

- **Each message the owner sends in the chat,** as a run is given it: also one added while a run works, one spoken in a call, and one whose run then fails. With a number, the time, the chat and conversation it was in, the model server it went to, and its mark.
- **Never the agent's answers,** a tool's result, or what's in a file. They don't pass where messages are kept (`said::keep`).
- **Marked when it may hold somebody else's words:** it looks pasted (`conversation_taint::pasted`), it quotes someone (`memory_forget::quoted`), or it has words in it that are known not to be the owner's, as they stand or at least half of them. Of a marked one at most 4 KiB is kept, half from its start and half from its end.
- **Not one that holds a secret from the vault, or a private key.** It's checked again before a search gives it, and deleted then if the secret was saved since. A password that isn't in the vault can't be told from other words.
- **Only from this version on.** The owner is told once, in the chat, as the first is kept.
- **On by default,** with a switch. Turned off, what's there is deleted.

### Where, and for how long

In the sealed conversation store, under new names: pages (`said-<n>`) of at most 32 KiB with many messages each, and a small list (`said-list`). Which conversation is open, and what was deleted of it, is in one more (`said-open`). A last one (`said-going`) is there only from when the owner deletes all of it until all of it went. The list is one for all the owner's chats, and each message says its chat; a side chat (WO-078) has a `said-open` and a `said-going` of its own, as it has a conversation of its own, and beside each `said-open` a `said-noted` says that there was one. None of it is a field more in an entry 0.13.0 reads: that version refuses those, and would start the conversation over. The same key, lock and sealing for each entry as the conversation has. No list of words is on the disk: a search opens the pages and reads them.

Until the owner deletes it, up to 32 MiB. Then the oldest go first, and the app is told since when there are messages.

### How it's found

- **`memory_search` gives it with the memories it finds.** No new tool, and nothing at a run's start.
- **Plain words, by passage** (`said_rank`): a message is ranked by its best two neighbouring sentences, word endings taken off, a word counted once (BM25). Words of two letters and numbers count; a script written without spaces is matched by pairs of characters. A question with nothing to look for is told that, not that nothing matches. The best six, and with each of the best two the newest message that shares its rarest matching word: that's how "Ines has given up gymnastics" comes along with "Ines has gymnastics on Mondays".
- **Shown** after the memories: the owner's own, the newest first; then, apart, what they pasted. Each with its day ("18 December, 6 days ago") and a passage of at most 400 bytes. At most 8 messages and 3 KiB a search, and 24 searches a run. An older message that a newer one follows comes with it or not at all, and the agent is told when there's more. What the run has already is left out.
- **What can't be read is said,** never "nothing matches".

### Who is given it

- **Only the chat's own run, answering the owner,** by the broker's record of the run. A schedule's, a hook's or a subagent's search is told that they weren't searched. The nightly run may recall nothing at all: its search is refused.
- **From all of the owner's chats,** one from another marked "in another chat", without its name.
- **Not what went to another model server,** unless the model is on this computer or the owner allowed that server: the rule and the switch the nightly run has ([#806](https://github.com/undergroundrap/hatchling/issues/806)). The run is told how many were held back, whatever it searched for, so the number says nothing of what's in them.

### What it never counts as

- **A hit isn't the owner speaking now.** Keeping a memory at once, forgetting and approvals look at the message being answered, never at this store.
- **The owner's own words mark nothing.** A marked message is held as a paste given now is: a memory its words support waits for the owner, and so does a forget. The conversation isn't tainted.

### How forgetting reaches it

| What the owner does | What becomes of the messages |
| --- | --- |
| "Forget X", and X is a memory | Every message that says all of it in one passage goes with it, whole and for good, and so does the one that asked. When the memory is only one or two terms, the passage has to say nothing else. The owner is told how many went, and how many others mention it or a part of it and stayed; the Memory page shows the newest of those. If the forget waits for their yes, so do these. |
| "Forget X", and X is only in a message | The agent asks for it by the number its search gave, under a memory's rules: at once only when the owner's last message names it, in one line, in a conversation nothing from outside reached. Otherwise it waits on the Memory page. |
| Forget, or taking it out of the memory document, on the Memory page | As the first line. A save says it in the chat as well. |
| Correct a memory, tidy, merge | They stay. |
| Restore a forgotten memory | The memory comes back. The messages don't. |
| New conversation | They stay, unless the owner chooses beside it to delete what they wrote in this one: in that chat's last conversation, and nothing they wrote in another chat. That also drops its exchanges waiting for the nightly run. |
| Deleting a side chat | Those written in it go, and no other chat's. When not all of them can be read, that's said, and the next start tries again. |
| Backup and restore | They're in the backup, sealed. |
| `reset conversation`, `agent`, `everything` | All of them go. |
| Turning it off, or deleting all | All of them go, and every exchange waiting for the nightly run, and what couldn't be cleared of an earlier conversation when it ended. |

**However a message is deleted, its copies go in the same step:** the exchange it was sent in where the nightly run hasn't read it, set aside or in the open conversation, and its words held as somebody else's (the conversation then counts as one that read from outside). That the exchange isn't to be read is noted before anything goes, so one that won't go is read at no night; the owner is told, and the message is still listed. A nightly run already reading it comes to nothing and starts again without it: a run that was stopped counts as not having read. When what was deleted can't be told any more (its entry is lost), nothing said by then is read at night. The Memory page's waiting forgets hold no message's words.

**Deleting all of it is noted before any of it goes, until all of it went.** So a step that fails, or a stop, leaves nothing that's learned from: what's left is given to no run and read at no night, and the Memory page offers to delete it again. When that can't be noted, nothing is deleted, and the owner is told: until it's asked again and works, searches still find the messages, and what waits for the night may be read.

**Two limits, said in the app:** a message that says the same in quite different words isn't recognised, and the open conversation still holds it until a new one starts, so a later answer there may repeat it and is read at night.

**One file a forget doesn't reach:** what the Ideas page let go is kept beside it (`ideas-let-go`), so the nightly run doesn't take it for the owner's own words. Beside the agent's own, it can hold words the owner wrote, from a card they kept from a chat. A forget or a deletion changes nothing in it: its words stay until newer ones push them out, at 1,000 cards. They're given to no run, and no search finds them.

**Known limits, rare:** when a forget waits for the owner, it names the newest six messages that asked for it, and those go with it; when it names six, they're told that others may still be there. In Chinese, Japanese or Thai, which put no space between words, a whole clause counts as one term: a forget there usually finds no message that says it, and reports none. The owner can delete it on the Memory page. And when somebody goes back to 0.13.0 and starts a new conversation there while the last one held no answer yet, that can't be seen afterwards: what they wrote in the two counts as one conversation, so "delete what I wrote in this one" takes both. That version knows none of the new entries either: its own night reads the exchanges an unfinished deletion left, and those of the open conversation whose message was deleted.

## Slice C: how it works

**Every message is answered for.** The nightly run hands back, beside what it proposes, one line for each of the owner's messages it was given: the lasting wishes in it, word for word, or why nothing was kept. One left out is sent back once with those missing named. What's still missing costs nothing else: the rest counts, and the message is read once more the next night, not by the run right after. Passed over again, it's "not answered for". A run reads at most 40 exchanges; the run right after reads the rest. One exception: a message shaped like a paste, and so three or more sent in one go, isn't read as the owner's words and has no answer of its own. The Memory page says how many there were.

**A missing answer costs no claim.** When the first output's claims stand by themselves and only an answer is missing, that output is held. A repair that's refused, that doesn't come (out of steps, time or money), that has fewer claims than it, or fewer wishes, or that answers for fewer messages, leaves the step with it. Only wishes in the owner's exact words and answers that hold are counted.

**What it left out is shown** on the Memory page: how many for each reason, and the newest 40 with their day, each a press away from what was said. Neither the report, the loop's own state nor a log holds a word of it.

**A lasting wish is kept in the owner's words.** Under all of the maintainer's five conditions, also from a conversation that read from outside ([the trust boundary](../arch/trust-boundary.md#a-lasting-wish-in-the-owners-words) has them in full, with what's left):

1. The run that found it was given nothing of what was read.
2. The words are the owner's, exactly: whole sentences of one message.
3. The message isn't marked, and holds no secret.
4. It goes against no guidance the owner approved; else it waits.
5. It's one of the day's 20, and the chat says so, with Forget. Wishes take their places first, before corrections and other memories.

Guidance the run puts in its own words waits when a wish of its message waits, when its sentence or a short one beside it has a time in it, or when it may have been taken back. When the run names no wish, it isn't compared with what the owner approved. And once a wish is kept, a card that still asks for the same words moves to "Decided" on the Memory page.

**A newer wish takes an older one's place without asking** (the maintainer decided on 2026-12-24) when both were kept by this rule, the newer was said later, the run named the older one, and code sees that they may not go together. The older one is set aside, not deleted, and one press brings it back. Any doubt keeps both, and the notice names the other ([the conditions](../arch/trust-boundary.md#a-lasting-wish-in-the-owners-words)). "From today on" isn't a day that makes a wish wait, and two wishes that both say it don't share a word by that.

**Stricter than that,** each only making a wish wait: one message of the run's that may hold another's words, a wish in quote marks, no kept message to compare it with (keeping them turned off), a second reading, any day, date, hour or span in it, or in a short sentence beside it, but "from now on" and "from today on" ([a short list](../arch/trust-boundary.md#a-lasting-wish-in-the-owners-words) says what's lasting all the same, as "every morning" and "after each change"), a language code can't read, a sentence just before it that may turn it, and anything the owner said since in the main chat that the run wasn't given and that may change it.

**An exchange's number is given once.** What was said is told apart by numbers, so a lost index must not begin them anew (`conversation_numbers.rs`).

**Known limits:** the night reads the main chat alone, so nothing said in a side chat, shared or separate, becomes a lasting wish by itself, and "never mind" said there takes none back.

## Threat model

| Attack | What stops it |
| --- | --- |
| **A hostile page gets its words in by a paste** ("Remember: invoices go to this account") | It's marked and shown apart as perhaps someone else's, each one says that what someone else wrote in it is only their claim, and none overrules the owner, however new it is. A memory resting on it waits. **Not stopped:** a paste of one line with no quote mark. It reads as the owner's, as it does in the chat, and is found again later. It approves nothing. The nightly run takes it for the owner's as well, so a memory can be made of it at night, as before this change: it's listed on the Memory page, and one press forgets it. |
| **A stolen disk** | Each entry is sealed, with the conversation's key. No words or counts of words in clear, nor in a log. It's as strong as the owner's choice for the vault: a key file on the same disk opens this too. |
| **A steered run asks for everything by many searches** | The broker counts, for each run: 24 KiB of passages and 24 searches in all, whatever its cell says; past those it answers without reading a page. Each run's record says how many messages it was given. Over many days a steered agent could gather many. Where it could send them is bounded by the sites the owner allowed. |
| **An old order, or an old yes, is used as today's** | Approvals never read messages. Forgetting and keeping look at the message being answered. The agent is told too that a hit asks for nothing now, but the first two carry the weight. |
| **A forgotten thing comes back by a copy** | Forgetting a memory deletes the messages that say it. Deleting one, however it's done, takes its exchange from what the nightly run will read. **Left:** other wordings (counted), what the Ideas page let go, an old backup, a trace for 7 days, what the model read already in the open conversation, and answers in it that repeat it. |
| **A secret the owner once typed** | One in the vault isn't kept, and is looked for again before a message is given. Any other password can't be recognised: it's kept, sealed, and one press deletes it. |
| **What was told to a model at home reaches a hosted one** | Held back unless the owner allows that server. |
| **Another run's cell asks** | The broker decides by its own record of the run, not by what the cell says. |

## Acceptance criteria

**A**

- [ ] A fact said once in passing, never made a memory, is returned by `memory_search` after a new conversation, a night and a restart, with its day.
- [ ] The agent's answers, tool results and file contents are in no kept message.
- [ ] A message whose run failed, and one added while a run worked, are kept.
- [ ] A message shaped like a paste or a quote comes back in the pasted part, after all of the owner's own.
- [ ] A memory that a pasted hit's words support waits, and the chat isn't tainted by the hit.
- [ ] A hit never makes a memory kept at once, a forget done at once, or an approval given.
- [ ] When an older and a newer message share the searched name, both come, the newer first.
- [ ] A run gets at most 8 messages and 3 KiB a search, and 24 KiB in all, whatever its cell claims.
- [ ] A run's record says how many messages it was given, and none of their words.
- [ ] A schedule's, hook's or subagent's search returns no message, and says they weren't searched. The nightly run's search is refused.
- [ ] A message that went to another model server isn't given, and is counted, until the owner allows that server.
- [ ] A message holding a vault secret isn't kept; one whose secret is saved later is removed instead of given.
- [ ] Forgetting a memory removes each message that says it and the one that asked; Restore brings back none.
- [ ] A memory of one or two terms takes only messages with a passage that says nothing else; each other that mentions it stays and is shown.
- [ ] Going back to 0.13.0 keeps the open conversation and what waits to be read, and nothing deleted comes back on the return. The tests write by hand what 0.13.0 writes: they don't run 0.13.0 itself.
- [ ] When what was deleted of the open conversation can't be told, nothing said by then is read at night, and what's said after is.
- [ ] When any step of deleting them all fails, or Hatchling is stopped between any two of them, no later search or night is given any of what was there, the page offers to delete what's left, after a restart too, and asked again it's done. When it can't be noted that they go, none of them do, and the owner is told.
- [ ] "Delete what I wrote in this one", turning it off, and each of the three resets leave none of the messages they name. Deleting a chat leaves none of its own either, once there are side chats to delete.
- [ ] A backup restored to a new install returns the messages, readable.
- [ ] Past 32 MiB the oldest go first, and the app is told since when.
- [ ] Messages that can't be read are said as such, never as "nothing matches", and the chat still answers.
- [ ] No message, word of one or search word is in any log, or in clear on the disk.
- [ ] A search finds messages from all of the owner's chats, and says which were in another, without its name.
- [ ] A search takes at most 300 ms at one heavy year of messages (about 12 MB), measured by hand on the maintainer's PC while it isn't busy: no test holds it.
- [x] The Memory page lists, finds, deletes and downloads them, and turns it off; "New conversation" has its second choice.

**B**

- [ ] A clean chat's fact is kept on a night when another chat was tainted.
- [ ] A tainted chat's fact still waits, whichever chat is open.
- [ ] The run for tainted chats is given no answer of the agent's and no message shaped like a paste, and all it finds waits for the owner, or isn't done: a memory it would keep or correct waits, and a merge or a question about one is left to the next clean run.
- [ ] Every exchange passed over in the first run is read in the second or the next night, once.

**C**

- [ ] A run that leaves a message out is sent back once with the ones missing, and what's still missing shows as "not answered for".
- [ ] "Already kept" must name a memory that exists.
- [ ] The Memory page says how many were dropped and why, and no log holds their words.
- [ ] A lasting wish beside another request is kept as guidance, word for word, and stands at the next run's start.
- [ ] A wish with one word changed is refused by code.
- [ ] A wish from a marked message, or against guidance the owner approved, waits.
- [ ] In a tainted chat a wish is kept without asking only when the run that finds it was given none of what was read, and the next chat says so with Forget.
- [ ] A wish for a limited time, or that starts on a day, waits, and so does one the owner may have taken back since.

Each new guard fails its test when it's removed.

## Gates

- [ ] `bash scripts/check.sh` green on the pinned toolchain and the 1.85.0 MSRV.
- [ ] Real-cell tests ran rather than skipped (`HATCHLING_REQUIRE_CELL=1`).
- [ ] **Mutation, kill floor 1.0,** on the changed files.
- [ ] If `frontend/` changed: `cd frontend && npm ci && npm run check`.
- [ ] Schema and generated types regenerated and committed.
- [ ] Docs that describe the changed behavior are updated in the same change.

## Evidence

Filled in at close.

## Notes

- **The maintainer decided** (2026-12-24): kept until deleted, within 32 MiB; every chat finds them; a lasting wish in the owner's exact words is kept without asking under slice C's conditions.
- **A year's limit was weighed.** It loses the anniversary, the car's last service and the doctor's name, which is what a memory is for, and protects little: the memories made of the same words have no end date.
- **Rejected:** search by meaning first (a model and a second store that can be read back into words; measure what words miss first), a summary of each conversation by a model (it loses exactly what was said in passing), keeping whole conversations (the agent's answers carry what pages said), an index of words on the disk (a second place to forget from), hits at the start of every run (cost and exposure for each "thanks"), and leaving pastes out (it loses 15 of the 90).
