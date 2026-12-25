# WO-082: A chat kept separate

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-broker` (the list of side chats, where memory is kept, what a run is given, the approval cards, the search through the owner's messages), `crates/hatchling-core` (the setting in the UI API, the session's answer to a recall), `crates/hatchling-agent` (how the agent is told), `frontend/` (the choice, and what the chat keeps)
**Issue:** [#1478](https://github.com/undergroundrap/hatchling/issues/1478), part of [#735](https://github.com/undergroundrap/hatchling/issues/735) and [#612](https://github.com/undergroundrap/hatchling/issues/612)
**Trust boundary:** yes <!-- what a run is given of the owner's memory, goals and messages is chosen by a setting of its chat -->

## Problem

The owner can keep several chats ([WO-078](workorder-078-side-chats.md)), and all of them use one memory. A side chat about somebody else, about a surprise, or about something the owner would rather keep to one place is given all that Hatchling remembers, and what's said there comes up in the others. There's no way to say no.

## Scope

**In scope:**
- **Each side chat has a memory setting,** *Shared* or *Separate*. The owner chooses when they open it, *Shared* unless they say otherwise, and can change it later. Only their app can: the session protocol has no request that names it.
- **The main chat always shares.** The night learns from it alone, and schedules, files and calls are there.
- **A separate chat is given nothing from outside it:** no memory, no goals, none of the owner's messages in other chats, no count of any of them.
- **Nothing leaves it either.** What it keeps, it keeps for itself. No other chat's run, no night and no schedule is given it.
- **Its own memory goes when the chat goes.** The owner sees what's there, in the chat, and can forget each.
- **What it asks to have done later,** by a schedule or a follow-up, runs with neither memory and with no goals. The answer comes in the main chat, as every schedule's does, and the card says so.
- **A change stops the run going in that chat** and holds from the next message.
- **What was written and kept while a chat was separate stays with it,** also once it's shared. One press never hands over what the owner had set apart.

**Not in scope:**
- **Files and the browser.** All chats use the same computer, the same signed-in sites and the same open pages. The app says so where the setting is.
- **Choosing which chats a chat may use.** That's the next slice of #1478. The place a run reads from and the one it writes to are two things here already, though they're the same place now.
- **A separate main chat.**

## How it works

### The setting

- It's a field on the chat's line in the list of side chats: `memory`, `shared` or `separate`. No other file gets a field, so the version before opens all of its own.
- **Only a line that plainly says `shared` shares.** No word, another word, a word of a later version and what isn't a word are each `separate`. The line itself still reads, so one bad value costs the owner no chat.
- **A list that can't be read** says that no side chat shares.
- The broker reads it in one function, as it starts a run. That function only ever takes away: from the chat's own run its goals and the shared memory, from what it asked to have done later both memories and the goals. A subagent has what its parent has, and nothing is worked out again for it.
- **A chat that's gone from a list that reads** takes nothing from the schedules it asked for: they were approved with what they have. A separate chat's are cut as they're asked for, so what's approved and stored has no more. They're cut once more as they start.

### A change, and a run in the middle

The list is written first. Then the chat's run is stopped, the way a delete stops it. A run that starts after the write has the new setting.

One moment is left: a run that read the old setting before the write, and that its chat knew only after the stop, was stopped by nobody. So a run looks at the setting again once its chat knows it, and stops itself if it isn't what it was started with. From then on a change finds it.

### Its own memory

- **A place, not a mark.** What reads or writes memory is given a place: the shared one, or one chat's. With a mark on each memory, every reader would have to leave out what isn't its own, and one that forgot would leak without anything failing. With a place, code that says none doesn't compile.
- **It's kept among the conversation's sealed entries,** under names with the chat's id in front. There's no new folder, key or file format. Deleting the chat, `reset`, a backup and a new vault key take it along as they take the conversation.
- **"Kept already", corrections, how many a day, what was forgotten and may be restored, and when each was last given** are each the chat's own, by the same code that does it for the shared memory.
- **The words the owner said no to** are there too, for a separate chat. For what all chats share they stay in the file they were in.
- **The session's own notes** stay under the memory folder, whichever chat it's for: they're of one run.
- **What a write cut short left** goes too: a delete goes by the names on the disk. What was kept in the last moment, as the chat was going, goes at the next start, which removes what belongs to no chat in a list that reads.

### Every way in and out

| Way | In a separate chat |
|---|---|
| What a run is given at its start, `memory_search`, `memory_read`, and every other memory request | Its own memory alone |
| A query for memory, which doesn't go through the memory requests | The same place |
| "Remember this", kept at once or on a card | Kept in its own. The card holds the place it was asked in, and says it |
| "Already remembered", and "the owner said no to this" | Looked up in its own alone, and its refusals tell no other chat |
| Asking to forget | Its own alone, at the owner's word. It doesn't wait on the Memory page |
| Corrections that wait for the owner | None is given |
| The owner's messages in other chats | Not found, and not counted |
| Its messages, from another chat | Not found, and not counted |
| Goals and tracking | Not given |
| The Ideas page | Nothing is put there, not by a schedule asked for in it either |
| Schedules and follow-ups | Neither memory, no goals |
| Subagents | What their parent has |
| The night, the memory document, the map, tidying | They read the shared memory and the main chat, and open no chat's own |
| Decisions | The card's words, until the chat is deleted: then only that it was asked in a separate chat that's gone |
| Skills, models, limits, allowed sites | The same for all chats: they're the owner's settings, not what was said |
| Its files in `/workspace`, the signed-in browser | **The same for all chats.** Said where the setting is |

### Cards, notices and what's decided

- **A card is of one place.** It holds the one its chat had as it asked, and what's approved is kept there, whatever the chat shares by then. The same words asked for elsewhere are another request, so a no in one chat is none in another.
- **What isn't kept at once is a card in the chat.** From a chat that shares it waits on the Memory page, which shows what's kept for all chats. So everything on that page is of the shared memory.
- **A forget that isn't plainly the owner's word** waits nowhere either. The agent is told to ask them for it in one line, or that only they can, in the chat's menu.
- **A notice names what was kept by its chat,** and the owner forgets it from there.
- **Decisions** each say whether the chat was separate as it asked. Those words go with the chat, also when it shares by the time it's deleted. When it's separate then, the words of every decision in it go.

### What the agent is told

The broker says it as it starts the run, and the agent has it in its instructions: that the chat is separate, that it's given nothing from elsewhere, that what it remembers stays here, and to say so when it's asked about something from another chat. It's told so also when memory is off or empty. It isn't offered the Ideas page, which its session refuses.

## Slices

| Slice | What |
|---|---|
| A | The setting: the list, the messages, the stop on a change |
| B | The place: where memory is kept, each caller's, a delete and the clean-up at a start |
| C | What a run is given: its reach and the second look, schedules and follow-ups, cards, refusals, the Memory page, decisions, ideas, and what the agent is told |
| D | The owner's messages: which are found from where, and forgetting them |
| E | The app |
| F | The other docs |

None is released without the others: the app would promise what isn't so.

## Acceptance criteria

Rust tests are in `crates/hatchling-broker/src`, the app's in `frontend/tests`.

**The setting**
- [ ] No word, another word, a number and `null` each read as separate, the list still reads, and it says the same once it's written again: `a_chat_whose_line_doesnt_plainly_share_is_separate` (`side_chats_tests.rs`).
- [ ] What's set is in the list before the run is stopped, and with a list that can't be written nothing changes and no run is stopped: `what_a_chat_shares_is_kept_before_its_run_is_stopped` (`side_chats_tests.rs`).
- [ ] A change stops that chat's run and no other's, what waits there still waits, and one that changes nothing stops nothing: `what_a_side_chat_shares_is_set_and_stops_its_run_alone` (`chat_ops_tests.rs`).
- [ ] A change as a run starts stops it, though the stop didn't find it: `a_change_as_a_run_starts_stops_it_at_the_second_look` (`chat_reach_tests.rs`), `a_chat_run_looks_again_once_its_chat_knows_it` (`run_launcher.rs`), `a_run_looks_again_only_once_a_stop_finds_it` (`chat_run_sides_tests.rs`).
- [ ] The main chat can't be set, and a caller with less than the owner's grants sets nothing: `what_cant_be_done_is_said_in_plain_words`, `a_caller_with_less_than_the_owners_grants_does_nothing_with_chats` (`chat_ops_tests.rs`).

**What a run is given**
- [ ] What each kind of run reaches, by its chat's line, a chat that's gone, and a list that can't be read: `a_run_reaches_what_its_chat_shares` (`chat_reach_tests.rs`).
- [ ] A separate chat's run has its own memory and no goals, what it asked to have done later has neither, nor has what such a run asks for in turn. The agent is told of no more than its session gives. A subagent has its parent's place: `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`).
- [ ] Every memory request, and the query beside them, answer from the chat's own place, and say nothing of what's elsewhere: `a_separate_chats_requests_reach_its_own_memory_alone` (`memory_ops.rs`), `a_memory_query_needs_the_memory_recall_grant` (`goals_ops.rs`).
- [ ] With a marker in the shared memory, in the main chat, in another side chat, in the separate one and in its own memory: no run of the separate chat, its subagents, schedules and follow-ups among them, is given one from outside, and no run anywhere else, the night's among them, is given one of its.
- [ ] What's kept at once, and what's kept from a card, is in the chat's own place, whatever the chat shares by then. After the chat is deleted nothing is: `a_card_keeps_where_its_chat_asked` (`memory_forget_tests.rs`). A card is of one place: `one_card_is_of_one_memory` (`memory_forget_tests.rs`).
- [ ] What the owner said no to in one chat isn't refused in another, and none of it can be read on the disk: `what_a_separate_chat_is_refused_is_its_own` (`memory_refused_tests.rs`).
- [ ] What a separate chat asks to have done later is on its card, approved and stored with neither memory nor goals, and the card says what it's given: `from_a_separate_chat_it_is_asked_for_without_its_memory` (`schedule_proposals.rs`).
- [ ] Nothing of a separate chat waits on the Memory page, not something to remember nor something to forget, and no correction that waits there is given to it: `a_forget_in_a_separate_chat_never_waits_on_the_memory_page` (`memory_forget_tests.rs`), `a_correction_waiting_is_given_with_what_it_replaces_in_the_owners_words_only` (`memory_keep_review_tests.rs`).
- [ ] Neither a side chat's run nor what it asked to have done later puts anything on the Ideas page, and the chat's run isn't offered it: `only_a_run_that_speaks_to_the_owner_may_suggest` (`suggestions.rs`), `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`).
- [ ] The agent is told that its chat is separate, in that chat's own runs and no others: `only_a_separate_chats_run_is_told_it_is_one` (`cell.rs`), `a_chat_turns_loop_gives_the_model_its_conversation` (the agent's `cell.rs`).
- [ ] A new kind of session request doesn't compile until somebody has said what it means for a separate chat, and each kind is answered as they said: `a_separate_chat_is_answered_as_its_kind_of_request_says` (`serve.rs`).

**Its own memory**
- [ ] The same id in the shared memory and in two chats is three memories, with what was forgotten and when each was given apart too, no word of it readable on the disk: `each_place_keeps_its_own_and_none_reads_anothers` (`memory_sealed/tests.rs`).
- [ ] The longest name an entry can have is one the vault takes, and only a side chat has a place of its own: `a_chats_own_names_fit_and_only_a_side_chat_has_any` (`memory_sealed/tests.rs`).
- [ ] Kept, forgotten and restored in one place, nothing changes in the other, the same words among them: `a_separate_chat_keeps_and_forgets_its_own` (`memory_forget_tests.rs`). The notice that says it was kept leads to it: `what_a_separate_chats_notice_names_is_forgotten_in_it` (`memory_forget_tests.rs`).
- [ ] Deleting the chat leaves none of it, a write cut short and what came in the last moment among them, and takes nothing of another chat's. With a list that can't be read, nothing goes: `what_a_chat_kept_for_itself_goes_with_it` (`side_chats_tests.rs`).
- [ ] What the owner decided in it, while it was separate, loses its words with the chat, and what they decided in any other keeps them: `what_was_asked_in_a_separate_chat_goes_with_it` (`chat_ops_tests.rs`), `the_words_asked_in_a_separate_chat_go_with_it` (`decisions.rs`). When they can't go, the owner is told, and the next start tries again: `what_stayed_of_a_deleted_chat_is_said_and_only_that`, `decisions_that_couldnt_go_do_at_the_next_start` (`chat_ops_tests.rs`).
- [ ] `reset` clears it, and a backup brings it back with its chat: `a_reset_clears_every_side_chat_and_a_backup_brings_them_back` (`backup.rs`).

**The owner's messages**
- [ ] A search from a separate chat finds that chat's alone, and one from anywhere else finds none of its, with no count of what was left out. What was written while it was separate stays unfound elsewhere once it's shared.

**The app**
- [ ] The choice as a chat is opened, and later, each in the words under [Words](#words). When a run is going, that a change stops it is said first.
- [ ] A word the app doesn't know is shown as separate.
- [ ] What the chat keeps is listed there, and each can be forgotten. The Memory page says which chats keep something, and none of the words.
- [ ] All of it by keyboard, and at 320 px.

## Words

As a chat is opened:

> **Memory**
>
> **Shared.** Uses what Hatchling remembers. What you write here can be found from your other shared chats.
>
> **Separate.** Knows nothing from outside this chat. What you write and what it remembers stay here.
>
> This keeps memory apart, not files. All chats use the same computer and browser, so a file made in one can be opened in another.

Later, when the choice changes:

- to separate: "From your next message, this chat is given nothing from outside it. What other chats have already read here can't be taken back. What this chat was already given stays in its conversation: start a new conversation to clear that."
- to shared: "From now on, this chat uses what Hatchling remembers, and what you write here can be found from your other shared chats. What you wrote and what was kept here before stays in this chat."
- when it's working: "Hatchling is working in this chat. Changing this stops it."

## Gates

- [ ] `bash scripts/check.sh` green on the pinned toolchain and the 1.85.0 MSRV.
- [ ] Real-cell tests ran rather than skipped (`HATCHLING_REQUIRE_CELL=1`).
- [ ] **Mutation, kill floor 1.0,** on the changed files.
- [ ] `cd frontend && npm ci && npm run check`.
- [ ] Schema and generated types regenerated and committed.
- [ ] Docs that describe the changed behavior are updated in the same change.

## Threat model

| Attack | What stops it |
|---|---|
| A page tells the agent in a separate chat to look up the owner's address from memory | Every memory request of that session is answered from the chat's own place |
| It asks by an id it has seen elsewhere, or by a query instead of a memory request | The id isn't in that place, and the query is given the same one |
| The agent, or a page, asks for the setting to be changed | The session has no such request. `manage_chats` needs the owner's grants, and a run holds none of them |
| A page in a shared chat has the agent search for what's in a separate one | The search leaves those messages out before it ranks, and says neither that there are any nor how many |
| It probes: "remember X", to learn from "already remembered" or "the owner said no" whether X is known | Both look in the chat's own place alone |
| It forgets, to learn from the count how many messages say so elsewhere | A run is told only of messages it could find itself |
| A subagent asks for what its parent can't | It has its parent's settings, narrowed. The place is never worked out again for it |
| A schedule or a follow-up carries the way out, as it runs with no chat | Its memory and goals are cut as it's asked for, so what the owner approves has neither, and again as it starts |
| A schedule's answer brings a separate chat's words to another run | It's shown to the owner in the main chat and is in no run's history. A follow-up has no card, and its answer shows there too |
| A run starts in the moment the setting changes | It looks again once its chat knows it, and stops if it isn't what it was started with |
| A secret said in a separate chat is written to `/workspace` and read by another chat's run | **Not stopped.** Said where the setting is. Another chat keeps nothing from there without the owner, as a conversation that used the computer has read from outside |
| The same through a signed-in site, a draft in a web mail say | **Not stopped.** Said in the same line |
| A card asked for in a separate chat is approved after a change, and lands in the shared memory | The card holds its place from when it was asked, and says it |
| The list is damaged so that a separate chat reads as shared | Only the word `shared` shares. Somebody with the disk can't write it: the entry is sealed and bound to its name |
| Two chats' memories are swapped on the disk | Each entry is bound to its name, which holds the chat's id |
| A deleted chat's memories come back | They go before its line does. A backup from before brings back both, and the delete says so |

## Known limits

- **It keeps memory apart, not files.** See [Not in scope](#scope).
- **What other chats read before a change can't be taken back.** Neither can what a chat was given before it was made separate: a new conversation clears that.
- **The version before doesn't know the setting.** Going back to it hides side chats and leaves their own memories where they are. They're there again with this one.

## Evidence

Filled in at close.

## Notes

- **Why not a folder per chat:** the broker is handed each store's key bound to its path, and a new vault key goes through the stores it knows. WO-078 found the same.
- **Why not another scope in the shared store:** the code that keeps, corrects, counts and forgets names the owner's scope itself, so it would need the same filter everywhere.
- **Why the conversation's key is published beside memory's:** what a separate chat remembers is read where memory is, by every session. The key is one the broker holds already. It isn't named a second time to what gives the stores a new key, as the conversation is there already.
- **Names:** `<chat id>-m` and 32 hex digits. With the longest number of a piece after it that's 122 of the 128 bytes a name may have. The full 40 digits don't fit.
- **Why a second look and not a lock:** the setting is read before the run's cell is made, and a cell takes a while to start. A lock over that would hold up the owner's app each time a chat starts working.
