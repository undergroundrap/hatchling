# A chat with a local model stays local in the background

[#806](https://github.com/undergroundrap/hatchling/issues/806).

## What it was

The memory loop reads the conversation an hour after the owner's last chat, on whichever model server is chosen by then. An owner who chatted with a model on their own machine, and switched to a hosted one within the hour, had that conversation sent to the hosted provider. They never sent it there. The same went for what was left of earlier conversations. `docs/hosted-models.md` said so, and how to stop it: turn the loop off.

## What it is

- **Each exchange keeps the server it went to**: the `host:port` its run called, resolved once as the run started. It's sealed with the conversation, and kept when an exchange is set aside.
- **A background run is given what its own server was sent** (`background_reads::Reader`):
  - on a hosted server, only exchanges that went to that server;
  - on this machine, any: they don't leave it;
  - any, where the owner said so for that server.
- **The rest wait.** The loop's state lists those it passed over. They're not let go when it reads past them, and they're set aside when the conversation lets them go. Up to 96 exchanges are: past that, the oldest goes, and the broker's log says so. A run that may read them does. What it would keep or correct from one waits on the owner's Memory page: they may have changed it since.
- **Never silent.** The Memory page says how many messages wait and why, counted when it's asked.
- **The owner's choice.** There, they can let the server in use be given all of them, and take it back. It's kept for that one server, in the broker's own directory, and goes for the loop's next run: one that's started has what it was given. A file that doesn't read allows nothing.

The owner's own chat is as it was: switching it gives the new model the conversation, which is their act, and the app asks first.

## What to know

- **An exchange from before this is not known to have gone anywhere,** so a hosted server isn't given it. After an upgrade, what the loop hadn't read waits.
- **It's by server, not by model**: two models on one provider share what that provider was sent.
- **A conversation the owner switched midway** went to both servers; each exchange counts for the one that answered it. That holds back more than it must, never less.
- **The memory loop is the only background run given the conversation.** A scheduled run and a subagent are given their task, and no exchange.
- **What Hatchling remembers** goes to whichever model runs, as it did: the loop's memories aren't held back.

## Tests

- `background_reads`: `a_background_run_is_given_what_went_to_its_own_server`, `the_owner_allows_a_server_any_message`, `what_cant_be_read_allows_nothing`.
- `memory_seat`: `the_loop_sends_a_hosted_model_no_message_kept_local`, the issue's own test, `what_a_run_passed_over_waits_once_it_ends`, `what_the_loop_reads_late_waits_for_the_owner`.
- `memory_apply`: `what_the_loop_may_not_read_waits`.
- `conversation_aside`: `each_exchange_keeps_the_server_it_went_to`, `what_the_loop_passed_over_is_kept_for_it`, `one_that_waits_keeps_its_slot_while_another_is_free`.
- `memory_loop_report`: `the_report_says_what_waits_for_another_server`.
- The app: what's said, the switch, and that neither shows when nothing waits.
