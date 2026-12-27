# WO-078: Side chats

**Status:** CLOSED
**Area:** `crates/hatchling-core` (the owner's four actions on chats, and the chat named on events, cards and decisions), `crates/hatchling-channel` (what the chats' queues share), `crates/hatchling-broker` (the list of chats, a conversation for each, one loop for all of them), `frontend/` (the side chat list, and what each chat shows of itself)
**Issue:** [#735](https://github.com/undergroundrap/hatchling/issues/735), part of [#612](https://github.com/undergroundrap/hatchling/issues/612)
**Trust boundary:** yes <!-- what a run is given of the owner's words is chosen by which chat it answers, and approval cards name one -->

## Problem

The owner has one chat. To ask about something else they mix it into the same conversation, or start a new one and lose what the agent was given of the first. The app's design has side chats: open one, name it, switch, delete it. The broker keeps one conversation, so connected to it the app has the main chat alone.

This is the first slice. It lets the owner open a second chat, talk in it, switch, restart and find both, and delete one. Schedules that answer there, files, calls and reading another chat come after.

## Scope

**In scope:**
- **One action, `manage_chats`, the owner's alone, in the app's protocol:** open a side chat with a title, rename it, delete it, list them. The session protocol doesn't change: nothing a cell can send opens, names, lists, reads or deletes a chat.
- **The main chat stays what it is.** Its id on the wire, its kept records and their names on disk don't change, and it can't be renamed or deleted.
- **Each side chat has its own conversation,** kept by the code that keeps the main chat's: its exchanges, what the owner said earlier, a run cut short, messages that waited, whether it read from outside, and what *Keep going* carries. The broker picks the id at random.
- **The same sealed store, under names of their own.** A side chat's entries carry its id in front of the names used today. A sealed entry is bound to its name, so one moved to another chat's name doesn't open.
- **One chat run at a time, over all chats.** A message in a second chat waits until the run in the first ends, and the oldest message goes first, whichever chat it's in. The app says which chat it waits for, and the owner can go there and stop that run. Scheduled runs go on beside a chat's run as they do today.
- **What the owner sends while a run works joins it only when it's sent in that run's chat.**
- **Stop, *Keep going* and *New conversation*** act on the chat they name.
- **The events say which chat:** what the agent is doing, its step, messages that joined, a browser, and a run's line in Activity, by the chat's id. The broker says a chat is working when its message is taken, whom it waits for, and idle when its run ends, not when any reply is shown.
- **An app says in its `hello` that it knows side chats** (`side_chats`), for as long as it's connected. One that doesn't is sent the main chat alone, as before there were others, and `list_decisions` tells it of the main chat's alone too. What a side chat's run asks isn't shown there, and if nobody answers it in an app that does know, it lapses, which is a no. Saying so gives no permission: it only says what the app can show.
- **An approval card names the chat whose run asked,** by the broker, from the run. The app says in the open chat that another one waits for an answer, with the way there. What a yes binds to doesn't change: the request, its revision and its digest.
- **At most 32 side chats.** The next is refused, and none is dropped to make room. One still being removed doesn't count, up to 64 in all. A title is 1 to 60 characters on one line. All chats together share the bound there is on messages that wait (64).
- **Deleting** stops the chat's run, withdraws its cards and what it asked to remember, and removes its messages that wait, its conversation, its runs' traces and what the app's stream still holds of it. The list marks it first, and the mark goes last. A stop at any point is finished at the next start. What can't be removed is said in the main chat and tried again at each start. A damaged file of something else never keeps a deleted chat in the list.
- **What stays of a deleted chat:** the decisions the owner made there, what Hatchling remembered, schedules asked for in it, files the agent made, and a line for each run in the activity log, with the chat's id. Its name stays, sealed, with those schedules alone, to be said above their answers. Since [#1494](https://github.com/undergroundrap/hatchling/issues/1494), the delete names those schedules and cancels them too unless the owner says otherwise. For one that's kept, the chat comes back at its next answer: empty, under its name, with what it shared, and under a new id. The delete's own words and the local API's document say so.
- **What the owner had left in it is theirs.** Deleted on another device, the app gives them what they hadn't sent, and apart from that what may have arrived, to copy or discard.
- **The stream keeps each chat's newest 64 messages** when it makes room, so a busy chat doesn't push a quiet one out of the app.
- **Opening, renaming and deleting count as the owner being here.** Listing does not.
- **What the main chat keeps:** files and calls are there alone, and a side chat says so. A schedule asked for in a side chat answers in the main chat, and its card says so (since [#1494](https://github.com/undergroundrap/hatchling/issues/1494): in the chat it was asked for in). Hatchling looks back over the main chat only to learn. "Remember this" works in every chat, and what the owner says about themselves may be remembered at once.
- **A file that may hold a secret holds back every chat.** Runs of all chats use the same computer, so while such a file waits for the owner's word, a message in a side chat waits too. The question is asked in the main chat.
- **A choice of a model holds back every chat.** What's sent while a choice is on its way waits for it. When the choice isn't taken, each message is back in the box of the chat it was written in.
- **The app's search looks through the messages of every chat it holds,** and leads to the one found.

**Not in scope** (later slices, in this order, each its own work order or part):
- **Schedules that answer in the chat they were asked in,** with their cards and notices.
- **Files in and out, calls, ideas and the memory loop** in side chats.
- **The agent reading another chat,** as labelled data.
- **Two chat runs at the same time.**
- **Archiving and pinning a chat, chats for connectors, projects, and memory of a project's own.**

## Acceptance criteria

Rust tests are in `crates/hatchling-broker/src`, the app's in `frontend/tests`.

- [x] The owner opens a side chat, talks in it, goes back to the main chat, restarts Hatchling, and finds both, each with its own messages and its own answers to "what did I just ask". Asked just that in each of three chats after a restart, with a stand-in model that repeats what it was given: `a_run_is_given_only_its_own_chats_words` (`chat_run_sides_tests.rs`). The chats and their messages are there at the next start: `side_chats_are_opened_named_and_found_again`, `what_was_kept_of_a_chat_is_shown_there` (`side_chats_tests.rs`). In the app: `test_each_is_a_conversation_of_its_own_and_a_message_says_what_it_waits_for` (`e2e/test_side_chats.py`).
- [x] A run is given nothing said in another chat: not in its history, what was said earlier, the records it continues, its notes or its joined messages. A marker in each of three chats, over a restart: `a_run_is_given_only_its_own_chats_words`. The records: `a_run_cut_short_is_its_own_chats`. The notes: `a_file_is_told_of_in_the_main_chat_alone`. What joins: `a_run_is_joined_only_from_its_own_chat` (`chat_run_sides_tests.rs`). On disk: `a_side_chats_entries_are_its_own` (`side_chats_tests.rs`).
- [x] A side chat that read from outside is tainted and the main chat isn't, before and after a restart. A chat whose mark can't be read is tainted. `a_chats_taint_is_its_own` (`chat_run_sides_tests.rs`), with a run whose reading nobody can tell, which is taken to have read. The mark that can't be read: `the_chat_marks_its_conversation_and_resumes_as_it_was` (`conversation_store.rs`).
- [x] With a run going in one chat, a message in another waits, says for which, and starts when that run ends. Two chats' messages start in the order they were sent. `one_run_at_a_time_in_the_order_they_were_sent` (`chat_run_sides_tests.rs`), `a_message_says_whose_run_it_waits_for` (`chat_status.rs`), and in the app `test_each_is_a_conversation_of_its_own_and_a_message_says_what_it_waits_for`.
- [x] A message sent while a run works in another chat never reaches that run. `a_run_is_joined_only_from_its_own_chat`.
- [x] Stop, *Keep going* and *New conversation* in one chat leave every other chat's run, conversation, waiting messages and traces as they were. *New conversation*: `a_new_conversation_is_one_chats` (`chat_run_sides_tests.rs`), `a_new_conversation_starts_in_the_chat_it_names` and `a_new_conversation_forgets_the_traces_of_its_own_chat` (`chat_ops_tests.rs`). All three in a side chat, with a run in each of three chats and a message waiting in the others: `stopping_and_going_on_in_a_side_chat_leave_the_others_be` (`chat_ops_tests.rs`). The app names the right chat in all three: "stopping, going on and a new conversation are for the chat they were pressed in" (`unit/live-side-chats.test.mjs`).
- [x] A scheduled answer that arrives while a chat's run works leaves that chat shown as working, with Stop there. Such an answer comes in the main chat, so that's the chat it could be taken for: `a_reply_that_isnt_the_runs_leaves_the_agent_working` (`chat_run.rs`). A side chat's standing is its own: "what the agent does is each chat’s own, with the chat a message waits for" (`unit/live-side-chats.test.mjs`).
- [x] A card asked for in a side chat names it, is said in the main chat, and a decision on it decides that request alone. One with no chat to name says the main chat. `a_card_is_the_chats_whose_run_asked`, `a_decision_says_which_chat_it_was_asked_in` (`chat_ops_tests.rs`), and in the app `test_what_the_agent_asks_is_answered_in_its_chat_and_said_in_the_others`.
- [x] A deleted chat is in no list, no search and no replay on any device, and none of its entries or traces is left on disk. The same after a stop that left any number of its entries, and with a run going as it's deleted: what that run says last is shown nowhere. The list and the disk: `a_removed_side_chat_leaves_nothing`; a stop: `a_removal_cut_short_is_finished_at_the_next_start`, `a_removal_that_fails_is_tried_at_the_next_start` (`side_chats_tests.rs`). The replay: `a_deleted_chats_events_go_and_no_more_come` (`api_stream.rs`). The traces: `a_deleted_chats_traces_go_and_no_others`, `a_chat_whose_traces_stay_is_finished_at_a_later_start`; its cards and its queue: `a_deleted_chat_leaves_nothing_to_happen_later` (`chat_ops_tests.rs`). With a run going: `a_chat_removed_as_its_run_works_is_gone_with_it` (`chat_run_sides_tests.rs`). The app searches the messages it holds, and a deleted chat's go: "a chat deleted on another device goes with all that was said in it, and is told once", "what was said in a chat deleted here is let go of then, not only out of sight" (`unit/live-side-chats.test.mjs`).
- [x] An app that was closed while the chat was deleted can't send in it, and says that it's gone. `a_deleted_chat_takes_nothing_more` (`chat_ops_tests.rs`). In the app: "a chat deleted on another device goes with all that was said in it, and is told once", and its old address leads to the main chat and says why, `test_one_deleted_on_another_device_gives_back_what_was_not_sent`.
- [x] The main chat can't be deleted or renamed. The 33rd side chat is refused and the 32 stand. `the_main_chat_cant_be_named_or_removed`, `titles_and_the_number_of_side_chats_are_bounded` (`side_chats_tests.rs`), and in the app `test_as_many_as_there_can_be_is_said_and_the_name_is_kept`.
- [x] A list that can't be read: the main chat works, nothing is removed, opening one is refused, and the log, the app and `hatchling-broker doctor` say so. `a_list_that_cant_be_read_removes_nothing` (`side_chats_tests.rs`), `without_a_list_to_read_the_main_chat_still_works` (`chat_ops_tests.rs`). The log, with no title and no chat's id in what it says: `a_list_that_cant_be_read_is_logged_without_whats_in_it` (`side_chats_tests.rs`). Doctor: `a_list_of_side_chats_that_cant_be_read_is_said` (`doctor.rs`). The app: `test_a_list_that_cannot_be_read_gives_up_no_chat`.
- [x] A caller that holds less than the owner can do none of the four, and is sent no title, no message and no event but the activity it's sent today. `a_caller_with_less_than_the_owners_grants_does_nothing_with_chats` (`chat_ops_tests.rs`), `an_app_that_doesnt_know_side_chats_is_sent_the_main_chat_alone` (`api.rs`).
- [x] No title is in the broker's log, in Activity, or in what any run is given. The log and Activity: `a_side_chats_title_is_in_no_activity_and_no_log` (`serve.rs`). A run, in a side chat, in the main one and of a schedule, also once a deleted chat's name was said above that schedule's answer, and after a restart: `a_side_chats_title_is_given_to_no_run` (`chat_run_sides_tests.rs`), which looks through all that a run is asked for with and set up from.
- [x] An install from before this one starts with its conversation unchanged, and its entries are the same byte for byte until the next message. `a_start_on_an_older_versions_entries_finds_the_main_chat_whole` (`chat_run_sides_tests.rs`) starts the chats' loop on entries in the form the version before wrote, and has the next run given them. It isn't the whole broker: it opens the side chats and the main chat's store with the functions a start does (`SideChats::at_start`, `AtStart::read`). What each start writes itself, as the version before did too, isn't the same: its notes of what waits, and once a stop cut a run short, what the next run goes on from. Nothing done with side chats changes a byte: `the_main_chats_entries_never_change_for_a_side_chat` (`side_chats_tests.rs`).
- [x] A backup holds every chat and a restore brings them back. `reset conversation` clears them all. `a_reset_clears_every_side_chat_and_a_backup_brings_them_back` (`backup.rs`).

## Gates

All must pass before the WO closes:

- [x] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [x] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [x] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [x] `cd frontend && npm ci && npm run check`.
- [x] The schema and the app's types generated from it are committed.
- [x] Docs that describe the changed behavior are updated in the same change: `docs/arch/trust-boundary.md` (the conversation), `docs/local-api.md`, `docs/backup-and-reset.md`, `docs/storage.md`, `docs/model-trace.md` and `docs/your-security.md`.

## Threat model

| Attack | What stops it |
|---|---|
| Text one chat read reaches another as the owner's words | A run is given one chat's records, picked by the broker from the hub its message came from. No request names another chat, and no title is given to a run |
| A page makes the agent open, rename or delete a chat | The session protocol has no such request |
| A chat's taint is washed off by going on in a new chat | Nothing is carried over. What the agent left in its computer's `/workspace` taints the run that uses that computer, as today. Memory keeps its own rules, by the asking chat's taint |
| A file with a secret, held in the main chat, is read by a side chat's run | The app holds back the messages of every chat until the owner has said, as the computer is one for all |
| A deleted chat comes back at a restart, from a run's last note, or from another device's replay | Marked before anything goes, removed once its run has ended, finished at the next start, and taken off the stream. A send to an id not in the list is refused, never a new chat. The one that comes back for a schedule the owner kept (#1494) has a new id, and nothing of what was deleted |
| A backup from before brings it back | It does, as it brings back everything, and the docs and the delete's own words say so |
| A card shown in one chat is pressed for another | The broker names the chat, the card shows it, and the yes binds to the request, its revision and its digest, never to the chat |
| Someone with the disk swaps two chats' entries | Each sealed entry is bound to its name, which holds the chat's id. It doesn't open |
| A flood of chats or messages fills the disk or the stream | Only the owner opens one, 32 at most, one bound on waiting messages for all, and the stream's bound stays |
| Many chats spend at once | One chat run at a time, under the limits there are |
| A paired device that holds less than the owner reads titles or opens chats | The four are the owner's alone, and such a caller is sent the activity alone, which has a chat's id and never its name |

## Known limits

- **A message that waits for another chat's run is answered by the model in use when its turn comes,** not the one in use when it was sent. If the owner changes the model meanwhile, to a hosted one too, that one is given the message and what was said in that chat, and what it costs is paid. Settings says so while such a message waits: "What you sent in “Taxes” waits its turn. The model in use then answers it." The chat itself doesn't.
- **What you wrote in one chat can be found from another.** Your own messages are kept in one list ([WO-081](workorder-081-what-you-said.md)), and a run in any chat is given those its memory search finds, never an answer of the agent's. It's told which were in another chat, not which chat. Deleting a chat deletes those you wrote in it.
- **A long run in one chat holds up all the others,** for 30 minutes at the most, or until the owner stops it.
- **What's unread, and what's written and not sent, is kept by the open page alone.** When it's loaded again, the app no longer knows which side chats had something new, and drafts and messages not sent yet are gone. It asks before it's closed with any of the latter.
- **An app that doesn't know side chats** shows a message in the main chat as working while it waits for another chat's run, and not why. What a side chat's run asks for isn't shown there.
- **Holding messages back for a file with a secret is the app's own doing.** Another program that uses the local API can still send one in a side chat meanwhile, whose run may read the file.
- **Hatchling doesn't look back over a side chat to learn from it.** What matters has to be asked for: "Remember this".
- **After a list that couldn't be read,** side chats are served again only from the next start, even if the list is mended before.
- **Going back to an older version hides side chats.** They're there again with this one.
- **What was sent as the chat was deleted elsewhere may have arrived or not,** and the app can't find out once the chat is gone. It gives the words back and says so.

## Evidence

It landed in [#1461](https://github.com/undergroundrap/hatchling/pull/1461), `764c3485e` on main, together with WO-082.

- **The full check, on the tree that was merged** (`78326ede`)**:** 7656 tests on Rust 1.98.1, and the lints on 1.98.1 and 1.85.0.
- **Faults put in by hand:** 953, all caught (on GitHub's machines: [the whole list](https://github.com/undergroundrap/hatchling/actions/runs/51867484756), and what later tests changed [again](https://github.com/undergroundrap/hatchling/actions/runs/51876427308) and [again](https://github.com/undergroundrap/hatchling/actions/runs/51904356302)), and 99 in the app, all caught.
- **Faults made by the tool:** 1346, of which 255 did not compile ([on GitHub's machines](https://github.com/undergroundrap/hatchling/actions/runs/51867512604)). 16 got past every test. 15 of them have a test now that fails with the fault put in, and one changes nothing, with the reason in `.cargo/mutants.toml`.
- **The tests that need root** ran in the pull request's checks ("cells as root").
- **The app:** `npm run check` passed on that tree, and its browser tests in the pull request's checks.
- **The schema** is at API version 50 and session protocol 47, with the app's types made from it.
- **The docs:** `docs/arch/trust-boundary.md`, `docs/arch/protocol.md`, `docs/local-api.md`, `docs/session-protocol.md`, `docs/storage.md`, `docs/backup-and-reset.md`, `docs/model-trace.md` and `docs/your-security.md` tell what a chat keeps to itself and what it doesn't.

## Notes

- **Why not a folder per chat:** the broker is handed each store's key bound to the store and its path, and refuses any other (`hatchling-vault/src/seal.rs`). A key for each new chat would have to come from the keeper while Hatchling runs. Names in the one store need no new key, and backup, reset and key rotation already cover them.
- **Why one run at a time:** two would be the first two runs with the owner there to share the agent's computer, its files, its places and the signed-in browser, none of which keeps two runs from writing over each other. Two at once is worth its own measurements.
- **Why the list isn't in the conversation's index:** that record refuses fields it doesn't know, and a broker that can't read it starts a new conversation. An older broker would clear the main chat. It leaves entries it doesn't know alone.
- **The store can't list its entries,** on purpose. A delete goes through every name a chat can have, and a chat is found only through the list. So the list is written before a chat's first entry.
- **The run's channel stays `local`.** The run's settings use that word for its permission to answer and for where a follow-up's answer goes, so the chat has a field of its own beside it.
- **One id for the main chat:** its cards say `local`, as its messages do. Before API version 50 they said `main`. The app reads both.
- **A title is on the stream in one place:** "Asked in a chat you deleted, “Taxes”.", above the answer of a schedule asked for there, in the main chat, when that chat can't come back ([#1494](https://github.com/undergroundrap/hatchling/issues/1494)). Else nobody could tell what the answer is about.
- **Tracing turned off** (`HATCHLING_TRACE=off`) also removes what was kept before, as Hatchling next starts. What couldn't be removed then, of chats deleted since, goes once tracing is on again. No other setting may name a place in the trace folder.
- **Where the owner's words are let go of:** the app keeps what's written in a chat until one step takes the chat off the page and gives the words to the owner, whatever was pressed since the chat was deleted. "a draft in a chat deleted elsewhere is given back, whatever was pressed before the page was drawn" (`unit/gone-chat.test.mjs`).
- **How it's tested:** a stand-in model that repeats what it was given, three chats with a marker each, a delete cut short with any number of the entries gone, and the app over a stand-in broker in a real browser.
- **What's next:** schedules by chat, then files and calls, then reading another chat, then two runs at once.
