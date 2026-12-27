# WO-082: A chat kept separate

**Status:** CLOSED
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
- **What it asks to have done later,** by a schedule or a follow-up, runs with neither memory and with no goals. The answer comes in the main chat, as every schedule's does, and the card says so. (Since [#1494](https://github.com/undergroundrap/hatchling/issues/1494) it comes in this chat, as every schedule's comes where it was asked for.)
- **A change stops the run going in that chat** and holds from the next message.
- **What was written and kept while a chat was separate stays with it,** also once it's shared. One press never hands over what the owner had set apart. So the agent starts afresh in a chat that shares again: it's given nothing that was said there before, and the owner still has it to read.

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

One moment is left: a run that read the old setting before the write, and that its chat knew only after the stop, was stopped by nobody. So a run looks at the setting again once its chat knows it, and stops itself if it isn't what it was started with. From then on a change finds it. Until it has looked, nothing it asks is answered: its cell runs by then, and its session waits. If that takes more than half a minute, or the run is over first, a side chat's run isn't answered at all. The main chat's is, as nothing there can be set.

### When it shares again

A run of a chat that shares can write to the shared memory, to the Ideas page and to a schedule's task. One that was also given what was said while the chat was separate could carry it there. So it isn't.

- **From where on its runs are given what was said** is an entry of its own in the chat's store. The version before never looks at it, and opens all the rest.
- **It's written before the list says that the chat shares.** If it can't be, the chat stays separate and its run goes on. If the list can't be written then, the broker's notes and what could be gone on with are put back.
- **It holds for everything a run is given of its chat:** the last exchanges, what the owner said earlier, the record of what the runs before it did, the broker's notes, and that some code wasn't tried. There's nothing to keep going from either.
- **A message that waited** was sent to a separate chat. It's answered as one: by a run with that chat's reach, whose answer the next run isn't given. Such a run takes no more messages while it works: what's sent since waits for the next one.
- **A message that waited in the app,** as it was offline or a model was being changed, never came to the broker. The app says what the chat was shown to share as the owner sent it. If that's separate and the chat shares by now, the broker refuses it and keeps nothing, and its words are back in the message box, with why. It's the owner who sends them again.
- **A command that was starting as Hatchling stopped** is told to a later run only if that one is kept apart too, when the run it was of was.
- **With no such entry, or one that can't be read,** nothing older is given. A chat that always shared has it from its first exchange on.
- **The owner is told in the chat,** in one line where the agent starts: "The agent starts afresh here. What's above stays in this chat for you to read, and the agent isn't given it any more." With nothing said there, there's no line. After a restart the line is still in its place.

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
| What was said in it, once it shares again | Given to none of its runs. Its messages from then are found by none either |
| Goals and tracking | Not given |
| The Ideas page | Nothing is put there, not by a schedule asked for in it either. An answer that ran out of steps isn't offered to be kept for later, only to be gone on with |
| Schedules and follow-ups | Neither memory, no goals |
| Subagents | What their parent has |
| The night, the memory document, the map, tidying | They read the shared memory and the main chat, and open no chat's own |
| Decisions | The card's words, until the chat is deleted: then only that it was asked in a separate chat that's gone |
| Skills, models, limits, allowed sites | The same for all chats: they're the owner's settings, not what was said |
| Its files in `/workspace`, the signed-in browser | **The same for all chats.** Said where the setting is |

### Cards, notices and what's decided

- **A card is of one place.** It holds the one its chat had as it asked, and what's approved is kept there, whatever the chat shares by then. The same words asked for elsewhere are another request, so a no in one chat is none in another. That's so for something to remember, a schedule and a script. The chats that share go by one no.
- **What came of a card** is told in the chat it was asked in. When that chat is gone, the main one says it, but never of a separate chat.
- **A card says why it waits,** in the broker's words, in every chat: that the conversation read from outside, that the owner has Hatchling ask first, that they said no to these words before, or that as many as may be were kept that day.
- **What isn't kept at once is a card in the chat.** From a chat that shares it waits on the Memory page, which shows what's kept for all chats. So everything on that page is of the shared memory.
- **A forget that isn't plainly the owner's word** waits nowhere either. The agent is told to ask them for it in one line, or that only they can, in the chat's menu.
- **A notice names what was kept by its chat,** and the owner forgets it from there. The night learns nothing from that, as it would of the shared memory.
- **Decisions** each say whether the chat was separate as it asked. Those words go with the chat, also when it shares by the time it's deleted. When it's separate then, the words of every decision in it go.

### The owner's messages

All chats' are one list ([WO-081](workorder-081-what-you-said.md)), each with its chat. Each now also says whether that chat was separate as it was kept.

- **A run finds its own chat's.** Once that chat shares, those from while it was separate are found by no run. Made separate again, it finds them again.
- **Of another chat it finds one only** when that chat shares now, and shared as the message was kept.
- **What isn't found is left out first,** before anything is looked for in it, ranked or counted, and once more after the ranking, as the owner may have changed a chat meanwhile.
- **A forget goes by the same rule.** The agent is told nothing of the rest. The owner is told, in the chat, that messages in chats kept apart weren't looked at, and that their Memory page has them all.
- **The owner's own pages** list, search and delete every message, whatever its chat shares.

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
| F | What the agent is given once a chat shares again, what each card says, and the other docs |

None is released without the others: the app would promise what isn't so.

## Acceptance criteria

Rust tests are in `crates/hatchling-broker/src`, the app's in `frontend/tests`.

**The setting**
- [x] No word, another word, a number and `null` each read as separate, the list still reads, and it says the same once it's written again: `a_chat_whose_line_doesnt_plainly_share_is_separate` (`side_chats_tests.rs`). `a_chat_whose_line_doesnt_plainly_share_is_separate` (`side_chats_tests.rs`).
- [x] What's set is in the list before the run is stopped, and with a list that can't be written nothing changes and no run is stopped: `what_a_chat_shares_is_kept_before_its_run_is_stopped` (`side_chats_tests.rs`). `what_a_chat_shares_is_kept_before_its_run_is_stopped` (`side_chats_tests.rs`).
- [x] A change stops that chat's run and no other's, what waits there still waits, and one that changes nothing stops nothing: `what_a_side_chat_shares_is_set_and_stops_its_run_alone` (`chat_ops_tests.rs`). `what_a_side_chat_shares_is_set_and_stops_its_run_alone` (`chat_ops_tests.rs`).
- [x] A change as a run starts stops it, though the stop didn't find it, and before anything it asks is answered: `a_change_as_a_run_starts_stops_it_at_the_second_look` (`chat_reach_tests.rs`), `a_chat_run_looks_again_once_its_chat_knows_it` (`run_launcher.rs`), `a_run_looks_again_only_once_a_stop_finds_it` (`chat_run_sides_tests.rs`), `a_chats_run_waits_for_its_notes_from_before_its_cell_starts` (`run_launcher.rs`). A side chat's run that didn't come to look in time, or was over first, isn't answered: `a_side_chats_run_nobody_noted_isnt_served` (`run_launcher.rs`). `a_change_as_a_run_starts_stops_it_at_the_second_look` (`chat_reach_tests.rs`); `a_chat_run_looks_again_once_its_chat_knows_it`, `a_chats_run_waits_for_its_notes_from_before_its_cell_starts`, `a_cells_run_goes_on_once_its_told_that_its_noted`, `a_side_chats_run_nobody_noted_isnt_served` (`run_launcher.rs`); `a_run_looks_again_only_once_a_stop_finds_it` (`chat_run_sides_tests.rs`).
- [x] A chat that was to share and whose list can't be written then stays separate and has the notes, the messages and what could be gone on with that it had: `a_chat_that_cant_be_set_loses_nothing` (`side_chats_tests.rs`), `a_chat_that_stays_separate_loses_nothing` (`hub.rs`). `a_chat_that_cant_be_set_loses_nothing` (`side_chats_tests.rs`); `a_chat_that_stays_separate_loses_nothing` (`hub.rs`).
- [x] The run at work in it goes on taking what the owner sends, and words written while it was separate are refused only when the list says that the chat shares: `a_chat_that_stays_separate_goes_on_as_before` (`hub.rs`), `what_is_written_as_a_chat_stays_separate_is_queued` (`api_ops.rs`). `a_chat_that_stays_separate_goes_on_as_before` (`hub.rs`); `what_is_written_as_a_chat_stays_separate_is_queued` (`api_ops.rs`).
- [x] The main chat can't be set, and a caller with less than the owner's grants sets nothing: `what_cant_be_done_is_said_in_plain_words`, `a_caller_with_less_than_the_owners_grants_does_nothing_with_chats` (`chat_ops_tests.rs`). `what_cant_be_done_is_said_in_plain_words`, `a_caller_with_less_than_the_owners_grants_does_nothing_with_chats` (`chat_ops_tests.rs`).

- [x] A chat that was separate shares only once it's kept from where on its runs are given what's said there. The owner is told so in it when something was said, and at no other change: `a_chat_shares_again_only_once_its_kept_where_the_agent_starts`, `a_chat_stays_separate_when_where_it_starts_cant_be_kept` (`side_chats_tests.rs`). `a_chat_stays_separate_when_where_it_starts_cant_be_kept`, `a_chat_shares_again_only_once_its_kept_where_the_agent_starts` (`side_chats_tests.rs`).
- [x] What the second look stops has its follow-ups held for the owner, as a change that finds the run does: `what_the_second_look_stops_has_its_follow_ups_held` (`chat_reach_tests.rs`). `what_the_second_look_stops_has_its_follow_ups_held` (`chat_reach_tests.rs`).

**What a run is given**
- [x] What each kind of run reaches, by its chat's line, a chat that's gone, and a list that can't be read: `a_run_reaches_what_its_chat_shares` (`chat_reach_tests.rs`). `a_run_reaches_what_its_chat_shares` (`chat_reach_tests.rs`).
- [x] A separate chat's run has its own memory and no goals, what it asked to have done later has neither, nor has what such a run asks for in turn. The agent is told of no more than its session gives. A subagent has its parent's place: `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`). `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`).
- [x] Every memory request, and the query beside them, answer from the chat's own place, and say nothing of what's elsewhere: `a_separate_chats_requests_reach_its_own_memory_alone` (`memory_ops.rs`), `a_memory_query_needs_the_memory_recall_grant` (`goals_ops.rs`). `a_separate_chats_requests_reach_its_own_memory_alone` (`memory_ops.rs`); `a_memory_query_needs_the_memory_recall_grant` (`goals_ops.rs`).
- [x] With a marker in the shared memory, in the main chat, in another side chat, in the separate one and in its own memory: no run of the separate chat, its subagents and what it asked to have done later among them, is given one from outside, and none of any other chat is given one of its: `no_run_is_given_what_another_chat_keeps_apart` (`serve.rs`). Neither is the night: `a_night_reads_nothing_of_a_separate_chat` (`memory_night_tests.rs`). `no_run_is_given_what_another_chat_keeps_apart` (`serve.rs`); `a_night_reads_nothing_of_a_separate_chat` (`memory_night_tests.rs`).
- [x] What's kept at once, and what's kept from a card, is in the chat's own place, whatever the chat shares by then. After the chat is deleted nothing is: `a_card_keeps_where_its_chat_asked` (`memory_forget_tests.rs`). A card is of one place: `one_card_is_of_one_memory` (`memory_forget_tests.rs`). `a_card_keeps_where_its_chat_asked`, `a_separate_chat_keeps_and_forgets_its_own`, `one_card_is_of_one_memory` (`memory_forget_tests.rs`).
- [x] A run's start goes by what its chat shares: the settings its session has, and the second look: `a_launch_goes_by_what_its_chat_shares` (`run_launcher.rs`). `a_launch_goes_by_what_its_chat_shares` (`run_launcher.rs`).
- [x] One word, written, answered, remembered and asked for on a schedule in a separate chat, is in nothing that another chat's run, a schedule's, the Feed's, the Ideas page's or the night is given, and in nothing the other chats show but that schedule's answer to the owner. The same the other way round: `a_word_of_a_separate_chat_is_given_to_nothing_outside_it` (`chat_run_sides_tests.rs`). `a_word_of_a_separate_chat_is_given_to_nothing_outside_it` (`chat_run_sides_tests.rs`).
- [x] Once a separate chat shares again, no run of its is given what was said there before, a note, or what its runs did or left untold, nor may one be kept going. What waited is answered apart. After a restart it's the same, and the owner has it all to read, with the line where the agent starts: `a_chat_that_shares_again_starts_afresh` (`chat_run_sides_tests.rs`), `what_a_run_kept_apart_left_goes_to_none_that_shares` (`chat_run.rs`), `what_would_be_continued_is_said_to_be_apart` (`conversation_given_tests.rs`), `what_was_sent_before_the_chat_starts_afresh_is_said_to_be` (`hub.rs`). `a_chat_that_shares_again_starts_afresh` (`chat_run_sides_tests.rs`); `what_was_sent_before_the_chat_starts_afresh_is_said_to_be` (`hub.rs`); `what_a_run_kept_apart_left_goes_to_none_that_shares` (`chat_run.rs`); `what_would_be_continued_is_said_to_be_apart` (`conversation_given_tests.rs`).
- [x] What the owner sent while the chat was shown as separate is refused once it shares, and nothing of it is kept. Said to be sent while it shared, to a chat that's separate, or without a word of it, it's taken: `what_was_written_apart_is_refused_once_the_chat_shares` (`chat_ops_tests.rs`), `what_was_written_apart_goes_only_until_the_chat_starts_afresh` (`hub.rs`). `what_was_written_apart_is_refused_once_the_chat_shares` (`chat_ops_tests.rs`); `what_was_written_apart_goes_only_until_the_chat_starts_afresh` (`hub.rs`).
- [x] The app sends the setting it showed as Send was pressed, also after a reload and as a message that failed is tried again, and what's refused is back in the message box, with what waits behind it and was written then too, and with why: `words written while a chat was separate are back in its box once it shares, with what waits behind them (WO-082)`, `what a chat shared as its words were sent is kept over a reload, and sent with them, tried again too (WO-082)` (`unit/delivery.test.mjs`), `test_words_written_while_it_was_separate_are_the_owners_again_once_it_shares` (`e2e/test_side_chats.py`). `test_words_written_while_it_was_separate_are_the_owners_again_once_it_shares` (`test_side_chats.py`).
- [x] A run kept apart in a chat that shares by now is given none of the messages sent since, which wait for the next run: `a_run_kept_apart_in_a_chat_that_shares_takes_no_more` (`follow_ups.rs`). `a_run_kept_apart_in_a_chat_that_shares_takes_no_more` (`follow_ups.rs`).
- [x] What a run kept apart was doing as Hatchling stopped, a command that was starting among it, is told to no run that shares, whether the chat has changed since or the run was started apart in a chat that shares: `the_note_of_a_run_at_work_is_said_to_be_apart` (`conversation_given_tests.rs`), `a_command_is_noted_before_it_starts` (`in_flight.rs`), `a_command_of_a_run_kept_apart_is_told_to_no_other` (`conversation_store.rs`). `the_note_of_a_run_at_work_is_said_to_be_apart` (`conversation_given_tests.rs`); `the_note_of_a_run_kept_apart_says_so_from_its_start`, `a_command_of_a_run_kept_apart_is_told_to_no_other` (`conversation_store.rs`); `what_waited_leaves_nothing_to_a_run_that_shares` (`chat_run.rs`); `a_command_is_noted_before_it_starts` (`in_flight.rs`); `a_chat_run_is_told_of_its_conversations_earlier_commands` (`serve.rs`).
- [x] What's given then is what was said since, whether it's kept whole, by the owner's words alone or not at all, and nothing when the entry isn't there or can't be read. The index is as the version before wrote it: `what_is_given_is_what_was_said_since`, `a_run_that_shares_is_given_what_was_said_since_it_does`, `with_nothing_to_say_it_none_of_whats_there_is_given` (`conversation_given_tests.rs`). `what_is_given_is_what_was_said_since`, `a_run_that_shares_is_given_what_was_said_since_it_does`, `with_nothing_to_say_it_none_of_whats_there_is_given` (`conversation_given_tests.rs`).
- [x] Nothing asked in a separate chat is offered to be kept for later, nor kept when it's pressed all the same: `a_separate_chat_offers_nothing_to_keep_for_later` (`chat_run.rs`), `what_was_asked_in_a_side_chat_is_kept_for_later` (`chat_ops_tests.rs`), `a separate chat’s answer may be carried on from but not kept for later, and neither once the chat shares again (WO-082)` (`unit/live-side-chats.test.mjs`). `a_separate_chat_offers_nothing_to_keep_for_later` (`chat_run.rs`); `what_was_asked_in_a_side_chat_is_kept_for_later` (`chat_ops_tests.rs`).
- [x] A card to remember something says why it waits, each thing on it its own: `a_card_says_why_its_memory_waits` (`memory_keep_automatic_tests.rs`), `each_memory_on_a_card_says_why_it_waits` (`approval_board_batch_tests.rs`). `a_card_says_why_its_memory_waits` (`memory_keep_automatic_tests.rs`); `each_memory_on_a_card_says_why_it_waits` (`approval_board_batch_tests.rs`).
- [x] What came of a card is told in its own chat, and of a separate chat that's gone nowhere: `what_came_of_it_is_told_where_it_was_asked` (`approval_board_batch_tests.rs`). `what_came_of_it_is_told_where_it_was_asked` (`approval_board_batch_tests.rs`).
- [x] A schedule refused in a separate chat is refused in that one alone, and one refused elsewhere isn't refused there: `a_no_in_a_separate_chat_is_said_there_alone` (`schedule_proposals.rs`). `a_no_in_a_separate_chat_is_said_there_alone` (`schedule_proposals.rs`).
- [x] What the owner said no to in one chat isn't refused in another, and none of it can be read on the disk: `what_a_separate_chat_is_refused_is_its_own` (`memory_refused_tests.rs`). `what_a_separate_chat_is_refused_is_its_own` (`memory_refused_tests.rs`); `a_card_keeps_where_its_chat_asked` (`memory_forget_tests.rs`).
- [x] What a separate chat asks to have done later is on its card, approved and stored with neither memory nor goals, and the card says what it's given: `from_a_separate_chat_it_is_asked_for_without_its_memory` (`schedule_proposals.rs`). `from_a_separate_chat_it_is_asked_for_without_its_memory` (`schedule_proposals.rs`); `a_card_is_the_chats_whose_run_asked` (`chat_ops_tests.rs`); `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`).
- [x] Nothing of a separate chat waits on the Memory page, not something to remember nor something to forget, and no correction that waits there is given to it: `a_forget_in_a_separate_chat_never_waits_on_the_memory_page` (`memory_forget_tests.rs`), `a_correction_waiting_is_given_with_what_it_replaces_in_the_owners_words_only` (`memory_keep_review_tests.rs`). `a_card_keeps_where_its_chat_asked`, `a_forget_in_a_separate_chat_never_waits_on_the_memory_page` (`memory_forget_tests.rs`); `a_correction_waiting_is_given_with_what_it_replaces_in_the_owners_words_only` (`memory_keep_review_tests.rs`).
- [x] Neither a side chat's run nor what it asked to have done later puts anything on the Ideas page, and the chat's run isn't offered it: `only_a_run_that_speaks_to_the_owner_may_suggest` (`suggestions.rs`), `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`). `only_a_run_that_speaks_to_the_owner_may_suggest` (`suggestions.rs`); `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`).
- [x] The agent is told that its chat is separate, in that chat's own runs and no others: `only_a_separate_chats_run_is_told_it_is_one` (`cell.rs`), `a_chat_turns_loop_gives_the_model_its_conversation` (the agent's `cell.rs`). `only_a_separate_chats_run_is_told_it_is_one`, `a_chat_turns_loop_gives_the_model_its_conversation` (`cell.rs`); `a_separate_chats_runs_are_given_nothing_from_outside_it` (`run_launcher.rs`); `a_separate_chat_is_read_strictly` (`config.rs`).
- [x] A new kind of session request doesn't compile until somebody has said what it means for a separate chat, and each kind is answered as they said: `a_separate_chat_is_answered_as_its_kind_of_request_says` (`serve.rs`). `a_separate_chat_is_answered_as_its_kind_of_request_says` (`serve.rs`).

**Its own memory**
- [x] The same id in the shared memory and in two chats is three memories, with what was forgotten and when each was given apart too, no word of it readable on the disk: `each_place_keeps_its_own_and_none_reads_anothers` (`memory_sealed/tests.rs`). `each_place_keeps_its_own_and_none_reads_anothers` (`memory_sealed/tests.rs`).
- [x] The longest name an entry can have is one the vault takes, and only a side chat has a place of its own: `a_chats_own_names_fit_and_only_a_side_chat_has_any` (`memory_sealed/tests.rs`). `a_chats_own_names_fit_and_only_a_side_chat_has_any` (`memory_sealed/tests.rs`).
- [x] Kept, forgotten and restored in one place, nothing changes in the other, the same words among them: `a_separate_chat_keeps_and_forgets_its_own` (`memory_forget_tests.rs`). The notice that says it was kept leads to it: `what_a_separate_chats_notice_names_is_forgotten_in_it` (`memory_forget_tests.rs`). `a_separate_chat_keeps_and_forgets_its_own`, `what_a_separate_chats_notice_names_is_forgotten_in_it` (`memory_forget_tests.rs`).
- [x] Forgotten from the chat's own page, a memory takes the owner's messages that say it with it, in every chat. When its words can't be read it's forgotten all the same, and the owner is told that messages may be left: `a_separate_chats_forget_reaches_them` (`memory_forget_said_tests.rs`). `a_separate_chats_forget_reaches_them` (`memory_forget_said_tests.rs`).
- [x] When it can't be read which chats keep something, each of them is said to, as it may: `a_chat_whose_own_cant_be_read_is_said_to_keep_some` (`memory_forget_tests.rs`). `a_chat_whose_own_cant_be_read_is_said_to_keep_some` (`memory_forget_tests.rs`).
- [x] Deleting the chat leaves none of it, a write cut short and what came in the last moment among them, and takes nothing of another chat's. With a list that can't be read, nothing goes: `what_a_chat_kept_for_itself_goes_with_it` (`side_chats_tests.rs`). `what_a_chat_kept_for_itself_goes_with_it` (`side_chats_tests.rs`).
- [x] What the owner forgets of it isn't marked as a change to the shared memory, and that it has something already is said as of that chat: `what_is_forgotten_of_a_separate_chat_marks_nothing_for_the_night` (`memory_forget_tests.rs`). `what_is_forgotten_of_a_separate_chat_marks_nothing_for_the_night` (`memory_forget_tests.rs`).
- [x] What the owner forgets in a side chat that shares is marked by the main chat's own count, as the night reads that chat alone and each chat numbers its own: nothing said there before brings it back, and what's said there since doesn't wait: `a_forget_in_a_side_chat_is_marked_as_the_main_chat_counts` (`said_sides_tests.rs`). `a_forget_in_a_side_chat_is_marked_as_the_main_chat_counts` (`said_sides_tests.rs`).
- [x] What's past its time goes from each chat's too, also when the shared memory can't be opened: `a_separate_chats_go_past_their_time_too` (`memory_expiry.rs`). `a_separate_chats_go_past_their_time_too` (`memory_expiry.rs`).
- [x] What the owner decided in it, while it was separate, loses its words with the chat, and what they decided in any other keeps them: `what_was_asked_in_a_separate_chat_goes_with_it` (`chat_ops_tests.rs`), `the_words_asked_in_a_separate_chat_go_with_it` (`decisions.rs`). When they can't go, the owner is told, and the next start tries again: `what_stayed_of_a_deleted_chat_is_said_and_only_that`, `decisions_that_couldnt_go_do_at_the_next_start` (`chat_ops_tests.rs`). `what_was_asked_in_a_separate_chat_goes_with_it`, `what_stayed_of_a_deleted_chat_is_said_and_only_that`, `decisions_that_couldnt_go_do_at_the_next_start` (`chat_ops_tests.rs`); `the_words_asked_in_a_separate_chat_go_with_it` (`decisions.rs`); `a_separate_chat_is_answered_as_its_kind_of_request_says` (`serve.rs`).
- [x] `reset` clears it, and a backup brings it back with its chat: `a_reset_clears_every_side_chat_and_a_backup_brings_them_back` (`backup.rs`). From where on the chat's runs are given it, and which of its runs were kept apart, come back too: `a_backup_brings_back_from_where_on_a_chat_is_given` (`backup.rs`). `a_reset_clears_every_side_chat_and_a_backup_brings_them_back`, `a_backup_brings_back_from_where_on_a_chat_is_given` (`backup.rs`).

**The owner's messages**
- [x] A search from a separate chat finds that chat's alone, and one from anywhere else finds none of its. What was written while it was separate is found by no run once it's shared, and by its own when it's separate again. What was written while it was shared is found again. With a list that can't be read, no side chat's is found from another: `what_is_written_in_a_separate_chat_is_found_there_alone` (`said_sides_tests.rs`). `what_is_written_in_a_separate_chat_is_found_there_alone` (`said_sides_tests.rs`).
- [x] A search says nothing of what was left out, not of one that went to another model server nor of one past what fits: `a_search_doesnt_say_that_a_separate_chat_has_any` (`said_sides_tests.rs`). `a_search_doesnt_say_that_a_separate_chat_has_any` (`said_sides_tests.rs`).
- [x] A forget in a chat takes the messages a run there could find, and what the owner is told counts those alone and says that there are others it didn't look at. From the owner's own pages it takes every chat's: `a_forget_reaches_the_messages_found_from_its_chat` (`said_sides_tests.rs`). `a_forget_reaches_the_messages_found_from_its_chat` (`said_sides_tests.rs`).

**The app**
- [x] The choice as a chat is opened, in the words under [Words](#words), by the keyboard alone, and that the chat is separate said in it, in the list and beside its name: `test_one_is_opened_separate_and_says_so_everywhere` (`e2e/test_side_chats.py`). `test_one_is_opened_separate_and_says_so_everywhere` (`test_side_chats.py`).
- [x] The choice later, with what the change does and, when a run is going, that it stops it, said before it's made, also at 320 px: `test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there` (`e2e/test_side_chats.py`). `test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there` (`test_side_chats.py`).
- [x] A word the app doesn't know is shown as separate, and what's said after a change is what Hatchling says it is now: `what a chat shares is set as it’s opened and later, and a word the app doesn’t know is separate (WO-082)` (`unit/live-side-chats.test.mjs`).
- [x] What came of a change, a Forget or a Restore is said in the dialog, and the choice is what holds after a refusal. The keyboard stays in what was changed: `test_what_cant_be_changed_there_is_said_there_and_the_choice_is_what_holds`, `test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there` (`e2e/test_side_chats.py`). `test_what_cant_be_changed_there_is_said_there_and_the_choice_is_what_holds`, `test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there` (`test_side_chats.py`).
- [x] The dialog follows what happens while it's open, a change from another window and a run that starts among it: `test_the_memory_dialog_follows_what_happens_while_it_is_open` (`e2e/test_side_chats.py`). `test_the_memory_dialog_follows_what_happens_while_it_is_open` (`test_side_chats.py`).
- [x] Before a delete, what goes and what stays is said so that it's true whatever the chat shared, and when: `what a delete takes names what wasn’t sent, and what stays` (`unit/side-chats.test.mjs`).
- [x] What the chat keeps is listed there, and each can be forgotten: `test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there` (`e2e/test_side_chats.py`), `what_a_separate_chats_notice_names_is_forgotten_in_it` (`memory_forget_tests.rs`). The Memory page says which chats keep something, and none of the words: `test_the_memory_page_says_which_chats_keep_something_and_not_what` (`e2e/test_side_chats.py`). `test_what_it_shares_is_changed_later_and_what_it_keeps_is_forgotten_there`, `test_the_memory_page_says_which_chats_keep_something_and_not_what` (`test_side_chats.py`); `what_a_separate_chats_notice_names_is_forgotten_in_it` (`memory_forget_tests.rs`).

## Words

As a chat is opened:

> **Memory**
>
> **Shared.** Uses what Hatchling remembers. What you write here can be found from your other shared chats.
>
> **Separate.** Knows nothing from outside this chat. What you write and what it remembers stay here. Schedules and follow-ups you ask for here answer in the main chat.
>
> This keeps memory apart, not files or the sites you're signed in to. All chats use the same computer and browser, so a file made in one can be opened in another.

Later, when the choice changes:

- to separate: "From your next message, this chat is given nothing from outside it. What other chats have already read here can't be taken back. What this chat was already given stays in its conversation: start a new conversation to clear that."
- to shared: "From now on, this chat uses what Hatchling remembers, and what you write here can be found from your other shared chats. The agent starts afresh here: what was said above stays for you to read, and isn't given to it any more. What was kept here while the chat was separate stays in it."
- when it's working: "Hatchling is working in this chat. Changing this stops it."

As one is deleted:

> **What goes:** everything said in it, on all your devices. If Hatchling is working in it, that stops, and what it asked you there is withdrawn. It can't look up what you wrote there any more. If it was ever separate, what was kept for this chat alone goes too.
>
> **What stays:** what Hatchling remembers for all your chats, also what it learned here while this chat shared, the schedules you asked for, and files Hatchling made. What you decided in it stays too, without its words if it was separate then or is now. What scheduled work or a follow-up from here was sent and answered stays for up to 7 days. A backup made before still has the chat.

Over a message that's back in its box: "Your message is back here, unsent: you wrote it while this chat was separate, and this chat shares its memory now. Send it again if you want it here."

## Gates

- [x] `bash scripts/check.sh` green on the pinned toolchain and the 1.85.0 MSRV.
- [x] Real-cell tests ran rather than skipped (`HATCHLING_REQUIRE_CELL=1`).
- [x] **Mutation, kill floor 1.0,** on the changed files.
- [x] `cd frontend && npm ci && npm run check`.
- [x] Schema and generated types regenerated and committed.
- [x] Docs that describe the changed behavior are updated in the same change.

## Threat model

| Attack | What stops it |
|---|---|
| A page tells the agent in a separate chat to look up the owner's address from memory | Every memory request of that session is answered from the chat's own place |
| It asks by an id it has seen elsewhere, or by a query instead of a memory request | The id isn't in that place, and the query is given the same one |
| The agent, or a page, asks for the setting to be changed | The session has no such request. `manage_chats` needs the owner's grants, and a run holds none of them |
| A page in a shared chat has the agent search for what's in a separate one | The search leaves those messages out before it ranks, and says neither that there are any nor how many |
| It probes: "remember X", to learn from "already remembered" or "the owner said no" whether X is known | Both look in the chat's own place alone |
| The owner sets a separate chat to shared, and its next run writes what was said there to the shared memory | It's given none of it: from where on it's given anything is kept before the list says that the chat shares |
| A run that was still answering as the setting changed ends after it, and its exchange counts as said since | The place is moved past an exchange before that is kept, when its run was kept apart |
| A message that waited in a separate chat is answered with the shared memory | It's known to have been sent before, and its run has the reach of a separate chat |
| Words written offline for a separate chat go out once another window has set it to share | They carry the setting they were written under, and the broker refuses them. An app that doesn't say it is taken at its word |
| "Keep for later" puts what was asked in a separate chat on the Ideas page | It isn't offered there, and a press from before is refused |
| It asks for a schedule, to learn whether the owner refused that one elsewhere | A no in a separate chat is held with that chat, and one from elsewhere isn't said there |
| It forgets, to learn from the count how many messages say so elsewhere | A run is told only of messages it could find itself |
| A subagent asks for what its parent can't | It has its parent's settings, narrowed. The place is never worked out again for it |
| A schedule or a follow-up carries the way out, as it runs with no chat | Its memory and goals are cut as it's asked for, so what the owner approves has neither, and again as it starts |
| A schedule's answer brings a separate chat's words to another run | It's shown to the owner in the main chat and is in no run's history. A follow-up has no card, and its answer shows there too |
| A run starts in the moment the setting changes | It looks again once its chat knows it, and stops if it isn't what it was started with. Nothing it asks is answered before |
| A secret said in a separate chat is written to `/workspace` and read by another chat's run | **Not stopped.** Said where the setting is. Another chat keeps nothing from there without the owner, as a conversation that used the computer has read from outside |
| The same through a signed-in site, a draft in a web mail say | **Not stopped.** Said in the same line |
| A card asked for in a separate chat is approved after a change, and lands in the shared memory | The card holds its place from when it was asked, and says it |
| The list is damaged so that a separate chat reads as shared | Only the word `shared` shares. Somebody with the disk can't write it: the entry is sealed and bound to its name |
| Two chats' memories are swapped on the disk | Each entry is bound to its name, which holds the chat's id |
| A deleted chat's memories come back | They go before its line does. A backup from before brings back both, and the delete says so |

## Known limits

- **It keeps memory apart, not files.** See [Not in scope](#scope).
- **What other chats read before a change can't be taken back.** Neither can what a chat was given before it was made separate: a new conversation clears that.
- **A chat that shares again starts afresh even if nothing was said while it was separate.** The broker doesn't work out which of it was.
- **What a schedule or a follow-up was sent and answered goes by its age,** 7 days or 200 runs, and not with the chat that asked for it: it's kept as the background work it is, sealed, and only the owner can read it. A chat's own runs' go with the chat.
- **Two changes to Shared at once that both fail lose the notes** kept for the chat's next run, about work that ended.
- **A run begun in the very instant of a failed change to Shared may take no more messages.** What's sent to it then waits for the next run.
- **On a disk so slow that a side chat takes more than half a minute to note its run, that run isn't answered.** The chat says that the agent couldn't answer, and the owner can send it again.
- **An attachment doesn't carry the setting it was sent under.** Files attached while the chat was separate and sent once it shares go into it as shared, as do those of a message whose words come back.
- **The version before doesn't know the setting.** Going back to it hides side chats and leaves their own memories where they are. They're there again with this one.

## Evidence

It landed in [#1461](https://github.com/undergroundrap/hatchling/pull/1461), `764c3485e` on main, together with WO-078.

- **The full check, on the tree that was merged** (`78326ede`)**:** 7656 tests on Rust 1.98.1, and the lints on 1.98.1 and 1.85.0.
- **Faults put in by hand:** 953, all caught (on GitHub's machines: [the whole list](https://github.com/undergroundrap/hatchling/actions/runs/51867484756), and what later tests changed [again](https://github.com/undergroundrap/hatchling/actions/runs/51876427308) and [again](https://github.com/undergroundrap/hatchling/actions/runs/51904356302)), and 99 in the app, all caught.
- **Faults made by the tool:** 1346, of which 255 did not compile ([on GitHub's machines](https://github.com/undergroundrap/hatchling/actions/runs/51867512604)). 16 got past every test. 15 of them have a test now that fails with the fault put in, and one changes nothing, with the reason in `.cargo/mutants.toml`.
- **The tests that need root** ran in the pull request's checks ("cells as root").
- **The app:** `npm run check` passed on that tree, and its browser tests in the pull request's checks.
- **The schema** is at API version 50 and session protocol 47, with the app's types made from it.
- **The docs:** `docs/arch/trust-boundary.md`, `docs/arch/protocol.md`, `docs/local-api.md`, `docs/session-protocol.md`, `docs/storage.md`, `docs/backup-and-reset.md`, `docs/model-trace.md` and `docs/your-security.md` tell what a chat keeps to itself and what it doesn't.

## Notes

- **Why not a folder per chat:** the broker is handed each store's key bound to its path, and a new vault key goes through the stores it knows. WO-078 found the same.
- **Why not another scope in the shared store:** the code that keeps, corrects, counts and forgets names the owner's scope itself, so it would need the same filter everywhere.
- **Why the conversation's key is published beside memory's:** what a separate chat remembers is read where memory is, by every session. The key is one the broker holds already. It isn't named a second time to what gives the stores a new key, as the conversation is there already.
- **Names:** `<chat id>-m` and 32 hex digits. With the longest number of a piece after it that's 122 of the 128 bytes a name may have. The full 40 digits don't fit.
- **Why a second look and not a lock:** the setting is read before the run's cell is made, and a cell takes a while to start. A lock over that would hold up the owner's app each time a chat starts working.
