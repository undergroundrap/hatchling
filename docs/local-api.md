# The local API

How to drive the broker's local API from your own code, without reading the Rust source.

## The contract is the schema

**[`frontend/protocol/schema.json`](../frontend/protocol/schema.json)** is the API's JSON Schema (draft 2020-12): every request, response, action, event and schedule type, with their fields and documentation.

- It's **generated, never hand-edited**: `cargo run -p hatchling-dev -- protocol-schema --write` writes it from the Rust types.
- `hatchling-dev`'s tests fail when the checked-in file differs from what the types generate, so it can't drift.
- The frontend's TypeScript decoders are generated from it in turn: `cd frontend && npm ci && npm run protocol:generate`.

The examples below are checked against the same types by `crates/hatchling-core/tests/local_api_doc.rs`: every row in the two tables must decode to the type it names and re-encode to exactly the JSON shown.

## Turning the API on

The broker serves the API only when `HATCHLING_API_SOCKET` is set. For example:

```bash
export HATCHLING_API_SOCKET=$HOME/.hatchling/api.sock
export HATCHLING_API_GRANTS=channel-send:local
```

- **An absolute path outside the broker socket's directory**, which cells mount. The broker creates the socket mode `0600`.
- **It needs `HATCHLING_SCHEDULER_DIR`:** every API call is recorded in the activity log.
- **Grant only what your client needs.** Each label must be a grant the broker's owner holds, and a schedule can carry only grants its creator holds. Unset means none: the caller can follow the activity and do only what needs no grant.
- **Unix socket only.** A network listener is refused in this build: it has no way yet to identify a network caller.
- **Not with cells that run as you.** The API refuses to start when `HATCHLING_AGENT_UID` is the broker's own uid, since a cell could then drive it. An unprivileged broker gives its cells its own uid unless it has a subordinate range (`HATCHLING_CELL_IDS=subordinate`, the README's [quickstart without root](../README.md#quickstart-without-root)); serving cells *and* the API takes either that or a root broker.
- Restart the broker after changing either variable.

The README's quickstart sets these, along with the broker's own required variables. Two clients in the standard library show the protocol: [`docs/examples/hello.py`](examples/hello.py) (handshake, create, list, cancel) and [`docs/examples/first-run.py`](examples/first-run.py) (send the agent a task on the local chat, receive its answer as a `chat_message` event).

## Connecting

- **The socket** is a Unix socket at `HATCHLING_API_SOCKET`. Only its owner (by kernel peer credentials) is admitted.
- **The caller's grants** are `HATCHLING_API_GRANTS`, as grant labels (below). Each must be one the broker's owner holds; unset means none.
- **Framing:** every frame is a 4-byte big-endian length, then that many bytes of UTF-8 JSON, at most 64 KiB.
- **Handshake:** send `hello` first. The broker answers `welcome` with its versions, or `incompatible` with a sentence saying which side to update.
- **After the handshake:**
  - `subscribe` starts the event stream (once per connection);
  - each `action` is answered by an `action_result` with the same `request_id`.

## The UI socket

`HATCHLING_UI_SOCKET` turns on a second socket beside the API's, for `hatchling-host`, which carries a browser's channel to it. It speaks exactly the same protocol, with one more rule: the `hello` must carry the UI token as its `token`.

- **The token** is minted at each broker start and kept in `<socket>.token` (the socket's path with `.token` added), mode `0600`, readable by the broker's user alone. A new start replaces it.
- **A hello without it, or with another,** is closed without a word, as a non-owner's connection is. The comparison takes the same time however much of a guess was right.
- **Why:** a browser's channel reaches a loopback port, and any web page the person has open can reach one too. A page can't read the token file, so it has no token to send. The host only forwards frames; the broker decides.
- **Rules it shares with the API socket:** an absolute path outside the broker socket's directory, the activity log, and the owner's peer credentials. It needs `HATCHLING_API_SOCKET` set too, and a different path.

## The operator socket

`HATCHLING_OPERATOR_SOCKET` turns on a socket for the people who run the machine, apart from its users ([WO-022](workorders/workorder-022-operator-api.md)). An operator can see the machine's state there, and can't act as its users; a user can't reach it.

- **Its own view.** `hatchling-host`, given `HATCHLING_OPERATOR_SOCKET`, serves the Machine view and carries its channel here: see the README's "Using the app".
- **Its own frames.** It speaks `OperatorRequest` and `OperatorResponse` (in the schema): a `hello`, then `query` frames, each answered by one `answer` with the same `request_id`. The API and UI sockets can't decode a query, and the operator socket can't decode a user's action or `subscribe`: either ends the connection.
- **Its own token,** minted at each start into `<socket>.token`, mode `0600`, as the UI's is. A hello without it, or with another (the UI's included), is closed without a word.
- **Its rules:** an absolute path outside the broker socket's directory, different from the API and UI sockets; the owner's peer credentials; refused when cells run as the broker's own uid. It needs no other socket and no activity log.
- **Metadata only.** `broker` answers with the broker's version, when it started and how long it has run. `cells` lists the cells running, oldest first: each one's id, its kind (`agent`, `run` for a scheduled task's, a hook's or a chat message's, `subagent`, `skill`, `harness` or `browser`), when it started and the limits it's held to; a cell is listed from its start until the broker reaps it. `sessions` lists the API and UI connections open, oldest first: each one's id (the one the activity log records its calls under), its socket (`api` or `ui`) and when it was admitted; a connection is listed from its welcome until it closes, and one refused is never listed. `egress` returns the broker's most recent egress decisions (up to 200), oldest first: when, which cell, the destination it named (cut to 255 characters: the cell chose it) and the verdict, `allowed`, `no_grant`, `not_allowed`, `bad_surrogate`, `policy`, `failed` or `over_limit` (a model call past a usage limit the owner set); never a path, a header, a body or an answer. No answer ever holds what a user said or stored, or what a cell was asked.

```json
{"type": "query", "request_id": "q1", "query": {"query": "broker"}}
{"type": "answer", "request_id": "q1", "answer": {"answer": "broker", "version": "0.4.0", "started_at": "2026-10-16T09:00:00Z", "uptime_secs": 61}}
```

## Chat

`send_message` on the `local` chat queues the text on the broker's local channel, and the API's stream shows it as a `chat_message` from the user. The broker answers it with a **chat run**: the agent, in a fresh cell, given the message as its task, exactly as a scheduled run is given its task. The answer comes back as a `chat_message` from the agent.

- **Its grants are the API caller's** (`HATCHLING_API_GRANTS`): only the owner can queue a message, so a chat run can do what the owner's API client could schedule. Without `channel-send:local` among them there is nowhere to answer, and the broker runs no chat.
- **It needs runs:** the scheduler (`HATCHLING_SCHEDULER_DIR` and its model settings), the agent binary, and the chat ingress (`HATCHLING_CHANNEL_INGRESS`), whose queue the messages wait in. Messages the ingress's own client sends are answered the same way.
- **A message sent while an answer is on its way joins that run** (v24): before each step the agent asks for what you have sent since, in the same conversation, and takes it into the task it is on; its answer is for all of them, and the stream says how many joined with `messages_joined` (`count`). A message that arrives while the answer is being written waits for the next run. Otherwise one run at a time, oldest first.
- **The stream follows it:** an `agent_status` of `working` once a message is queued, with the message's first line as the detail, and `idle` when the answer arrives. While it works, an `agent_step` (v23) says each step as it starts: `tool` names what kind of thing the agent is doing (the same words as a run's trail), and is left out while it waits for its model. From UI v19 (#775) it also carries `tokens`, what the run's model has written so far as its server reported it, told again after each reply; and `loading`, the model's name, while it waits for a model that its server on this machine (Ollama, in plain HTTP) says it hasn't loaded yet. The broker asks that server's `GET /api/ps` as the model call starts, waiting at most a second, and says nothing when it can't tell. It never says what with: no command, path, page or words. Nothing new is kept in the activity log.
- **A run's summary says why a use wasn't served** (v20, #834). A `run_summary` activity event's `refusals` lists, for uses refused or failed, each `tool` and the broker's `reason`: each reason once per tool, at most 8, each at most 200 bytes. A reason is the broker's own words, never what the call carried: where what the agent was told holds its own words, such as a relative date it wrote, the reason says what's wrong without them. Only a memory proposal's are given so far. Left out when there are none.
- **A run that fails** answers with a fixed sentence; why it failed is in the broker's log.
- **A chat run sees the conversation so far** (WO-026): its message, and the last exchanges before it, newest kept, within bounds sized to its model's window: half of what's left once 12,288 tokens are set aside for the agent's prompt and tools, at three bytes a token, as the run is sent them (escaped as JSON). That's 8 exchanges and 24 KiB with no window declared or one of 32,768 tokens or less, 19 and about 58 KiB at 65,536, and at the most 24 exchanges and 72 KiB, from 77,824 tokens up (#595). Past them, an exchange's answer goes, and what you said in it is still given, word for word: 32 of your messages and 8 KiB, up to 96 and 24 KiB. An exchange is kept only when its answer reached you as written: a failed run's sentence, or an answer the output gate blocked or replaced, is never given back. The broker keeps the conversation, and a run can't add to it. Without a conversation store, a broker restart starts a new one.
- **`new_conversation` on the `local` chat starts a new one** (WO-026): the owner's alone. The next run is given nothing said before it, and the stream shows a `chat_message` from `system` where it starts. A message you sent before it isn't part of it, and neither is the answer to a message the agent was working on. With a conversation store (`HATCHLING_CONVERSATION_DIR`), what it kept is removed before the result says `conversation_started`; when it can't be, the result is `refused` with `unavailable`, and the conversation goes on. An optional `idea` names the idea on the owner's Ideas page the conversation is for: when that idea is on the page and started, the broker marks it `answered` once a run answers the owner in this conversation with steps to spare. For any other id the conversation starts all the same.
- **`manage_review` lists or decides what background work waits for the owner** (v13, WO-054): the owner's alone. `{"op": "list"}` is answered `listed` with the items, the newest first: each one a loop proposed and may not apply itself (`replace` or `remove` one of the owner's preferences, boundaries or commitments, an `identity` fact, something `unresolved`, new `guidance`), or a memory to `remember` (v17, WO-057: asked in a conversation that read from outside, or by a background run, so it waits for the owner), with what would change, why, the handles it cites, and where it stands (`waiting`, `approved`, `rejected`, `stale`). `{"op": "decide", "item_id": "…", "approve": true}` approves a waiting item, or rejects it with `false`, answered `decided` with the item as it now stands; one that isn't waiting is `not_waiting`, one that doesn't exist `not_found`. A decision is recorded, not applied here: an approved item is applied by its loop, which rechecks its target first and marks it `stale` when that changed. A `remember` item is the exception: approved, the broker keeps the memory at once, on the owner's word, and says so in the chat; rejected, its words are refused from then on, as a denied card's are. With scheduled work off, it's `off`.
- **`keep_going` on the `local` chat has the next run carry on** (v12, WO-053): the owner's alone. When the conversation's last run stopped before it was done (out of steps, time or tokens, stopped, or failed), it's the owner's message "Keep going.", queued and shown as theirs, answered `message_accepted`. Its run, like any run after one that stopped, is given the broker's record of the runs it continues: what each did outside itself, as the broker saw it, never a run's own account, at most three, within its window. When the last run answered with steps to spare, or none stopped in this conversation, it's `nothing_to_continue` and nothing is sent. Another chat is `bad_request`.
- **`stop_run` on the `local` chat stops its run** (v11, WO-051): the owner's alone. The run in flight, and every cell in its tree, ends at once: nothing it says after is delivered, and the stream shows a `chat_message` from `system` saying "You stopped it." as its end is taken. It's answered `run_stopped`, or `nothing_to_stop` when no run was in flight (it had ended). Another chat is `bad_request`. A run with nobody there (a schedule's, a hook's, a follow-up's) isn't stopped from the chat.
- **An answer whose run ran out of steps says so:** its `chat_message` carries `out_of_steps: true`, by the agent's exit status. What you said in that exchange is then offered to keep, in memory, while the conversation is open: `manage_suggestions` with `{"op": "keep", "run": <the message's run>}` keeps it on your Ideas page as a card in your own words, and a new conversation or a restart withdraws the offer (`not_found`). Nothing is kept unless you ask. The card also holds the run's answer as `run_said` (v31): where the agent said it stopped, its claim, never checked and never given to a run.
- **After a restart, the stream starts with the conversation kept** (WO-026), when the broker has a conversation store: a `chat_message` from `system` saying so, then each exchange as a `user` and an `agent` message. What you said earlier, past the bounds, comes first, under a `system` message of its own, each as a `user` message. That's what the agent is still given. Each replayed `agent` message carries the `run` that answered it (WO-043), as the broker kept it with the exchange, so the app can show under it what that run gave; one kept before runs were has none. When what was kept couldn't be read, the stream starts with a `system` message saying a new conversation started instead.
- **A chat run can propose builds** (WO-032), when the operator names a builder for each kind (`HATCHLING_ARTIFACT_BUILDERS`, as `kind=name@version`, beside `HATCHLING_ARTIFACT_DIR`). It keeps ideas in the broker's build store, and asks you to build one with the builder named for its kind: you decide under [Approvals](#approvals). It can't build, deliver or describe a build itself, or record an idea as yours. A scheduled run has no build store.

## Files for the agent

The owner hands the agent a file by sending it into the inbox of the agent's computer, its Room, where the agent reads it at `/workspace/inbox/<name>` (v5, [WO-041](workorders/workorder-041-files-between-you-and-the-agents-computer.md)). Each of these is the owner's alone: a caller holding less than every grant the owner holds is refused `not_granted`. With no Room disk open, each is answered `file_in_refused` with `no_room`.

- **A file is sent in parts, one file at a time.** `begin_file_in` names the `local` chat, the file's `name` and its size in `bytes`, at most 8 MiB, and is answered `file_in_begun` with an `upload_id` and `part_bytes`, the most a part carries. Then `file_in_part`, in order from `seq` 0, each part's bytes as base64 in `data`, each answered `file_in_part_taken`. Then `end_file_in`, answered `file_in_placed` once the file is in the inbox. A file being sent on another connection is `busy`, until it goes a minute without a part: then the next `begin_file_in` takes its turn, and that file is let go.
- **A part out of step lets the file go:** a part out of order, empty, larger than `part_bytes`, not base64 or past the size first said, or an end before the whole file, is answered `out_of_step`, and the file is sent again from its beginning. So is a part or an end of a file whose turn was taken. A file past 8 MiB is `too_large` before any part. A connection that closes lets its file go.
- **The name is never used on disk.** The broker makes a stem of its last component, in ASCII letters, digits, `.`, `_` and `-`, with no leading dot, at most 64 bytes. The inbox names it `NNNN-<stem>`, by a number it never gives twice. `file_in_placed` and the stream's `file_in` event carry the owner's `name` (untrusted text, cut to 255 bytes, for the app to show as text), the inbox's `placed_as`, its `bytes`, and `holds_secret`.
- **A file holding a secret the broker keeps is put all the same**, and `holds_secret` is true, for the app to warn the owner: it is the owner's file. A file that couldn't be checked is said to hold one too. The keeper checks it as it checks what leaves the machine, and its access log has a `file-in-check` line.
- **The inbox's refusal is in its own words** (`refused`, with `said`): a full inbox (64 files, 256 MiB together) or a full disk. Nothing is ever taken out to make room. Anything else that stopped it, an inbox that couldn't be reached or opened, is said in one sentence of the broker's, and the broker's log has what happened. When the spawner didn't answer once the file was sent, it isn't known whether it was put (`unknown`): `list_inbox` says, and it isn't sent again.
- **The model is told by a line of the broker's** when the next run that answers the owner starts: where the file is, its size, and that its name and what it holds are untrusted data. The inbox's name for it is made of the owner's name in plain ASCII, so its words reach the model, called untrusted; the owner's name itself never does. The line is given in that run's task alone, before the owner's message: it is never kept as the owner's words, so later runs aren't given it again. A run that ends without an answer, as when the model was still loading, gives its lines to the next run (#498); a run that answered with them doesn't. Past 8 files, the run is told how many there are instead. A file removed before then isn't told of. The lines are held in memory: a restart loses them, and the files stay in the inbox to be listed. A message the owner sends while a run is working joins that run, and the lines wait for the next.
- **`list_inbox`** answers `inbox`: each file's `name` and `bytes`, by number. **`remove_inbox_file`** with a `name` takes that file out, answered `inbox_file_removed`; its number isn't given again. A name the inbox doesn't give, or no such file, is `refused`.
- **Activity keeps one `file_in` line a file**, once it ended: the inbox's name for it (none when it wasn't put), its size, and `ended`: `placed`, `refused`, `unknown`, or `abandoned` (let go before it was whole: a part out of step, a short end, its turn taken, or its connection closed). A file refused at its beginning (`busy`, `too_large`, `no_room`) wasn't begun, and has no line. Never what it held or the owner's name for it. A part isn't a line of its own, unless the API refused it before the broker saw it, as for a caller without the owner's grants.

## Files from the agent

The agent gives the owner a file from its computer with `give_file` (v6, [WO-041](workorders/workorder-041-files-between-you-and-the-agents-computer.md)), in a chat, where the operator gave the broker a Library (`HATCHLING_LIBRARY_DIR`). The stream tells the app how it went:

- **`file_offered`**: the file was kept in the Library and is the owner's to download. It carries the `local` chat, a `message_id` of the broker's, and the `file`: its `id`, the broker's `name` for it (plain ASCII: letters, digits, `.`, `_`, `-`, at most 64 bytes, no leading dot), its `bytes`, its `sha256` and when it was kept (`kept_at`, v7). The event lives on the stream in memory; after a restart the Library's list says the same, by each item's `reply`, the `run` of the answer it came with.
- **`folder_offered`** (v8, WO-043): the folder was kept in the Library, said as `file_offered` says a file, with the `folder` as `list_library` lists it.
- **A file Windows acts on when its folder is only shown is never given**: `desktop.ini`, and names ending `.url`, `.website`, `.scf`, `.lnk`, `.pif`, `.library-ms`, `.search-ms`, `.searchconnector-ms`, `.theme`, `.themepack` or `.deskthemepack`, whatever their case. Such a file can name a share on another machine, which Windows connects to, with the owner's sign-in, when the folder it was saved in is opened. The agent is told to put it in an archive and give that.
- **`file_withheld`**: the file, or its name, held a secret the broker keeps, which is never named. Nothing was kept, and giving files is off for the conversation until the owner starts a new one. Its `name` is left out when the name itself held the secret.
- **Activity keeps one `file_out` line a file read out of the agent's computer**, at most 32 a session: the broker's name (none unless it was checked and found clear), its size, and `ended`: `offered`, `withheld`, `unchecked` (it couldn't be checked: nothing kept, nothing turned off) or `refused`. Never what it held, or its path in the agent's computer.

**The Library** (v7), the owner's alone (a caller without the owner's grants is `not_granted`, and nothing of the Library is opened):

- **`list_library`** answers `library`: its `files` and (v8, [WO-043](workorders/workorder-043-folders-and-the-chats-files.md)) its `folders`, each newest first, and its `standing`. Every item says the `conversation` it came from, the Library's number for it, and the `reply`, the chat run's cell id (absent for an item kept before items were grouped): both the broker's, never the agent's. A folder says its `name`, its count of `files`, its `bytes`, the `sha256` of its list as kept (the SHA-256 of the JSON array of its entries, each `{"path", "bytes", "sha256"}`, as the Library wrote it), `kept_at`, and what its walk `left_out` (`links`, `mounts`, `others`). The `standing`: the items it keeps of `file_limit` (64) as `files`, their `bytes` of `byte_limit` (256 MiB), its files in all, each of a folder's counted, as `files_in_all` of `files_in_all_limit` (4096), the hand-overs `given` in the open conversation of `given_limit` (16), what it has `read` out of the agent's computer of `read_limit` (128 MiB), whether giving is `off` for it, and its `conversation`. A `conversation` is never past 2^53 - 1, so a JSON number holds it whole. The list's `removed` (v8) says what the open conversation gave that was removed since, oldest first, at most 16: each its `id`, `name`, whether it was a `folder`, its `files`, `bytes` and `reply`. A new conversation, and a restart that starts one, clears it; an item kept before items had replies is never in it. Where the operator set no Library it is `unavailable`.
- **`list_folder`** (v8) with a folder's `id` and `from`, a place in its list from 0, answers `folder`: its `id`, `from`, its `total` of files, and at most 32 `entries` from there, each its `path`, `bytes` and `sha256`, the list read back whole and to the folder's hash, every path held to the Library's rules. The folder's `sha256` is the SHA-256 of its list as the Library keeps it: the JSON array of its entries, with no spaces, each `{"path":…,"bytes":…,"sha256":…}` in that order. Its paths are printable ASCII without `"` or `\`, so a client can make the same bytes from the pages it read and check the list is the folder's. A file's id is `not_a_folder`, `from` at or past `total` is `out_of_range`, a list that doesn't come to its hash is `damaged`. Each page is a line in the audit trail, as every call is.
- **A file is read out in parts, in order.** `begin_file_out` with the file's `id` is answered `file_out_begun`, with a `download_id`, the `file`, and how many `parts` it is. A file of a folder (v8) is asked with the folder's `id` and its place in the list as `file`, checked against the folder's count before anything is read, and answered `folder_file_out_begun`: the `download_id`, the folder's `id`, the `file`'s place, its `path`, `bytes` and `sha256`, and its `parts`. It is read back to its own hash, only its own bytes, and held under the folder's id. A folder asked without `file` is `a_folder`, a file asked with one `not_a_folder`, and a place past the folder's files `out_of_range`. Parts are asked as a file's are: each 32 KiB but the last, none for a file of no bytes. The broker reads the file back whole and checks it against its hash once, and holds that copy while its parts are asked: `file_out_part` with the `download_id` and `seq` from 0, each answered `file_out_part_read` with the part's bytes as base64 in `data`. After the last part, the copy is let go.
- **A download is held briefly, and few at once.** One a connection: beginning another lets the last go, whatever comes of it, and so does the connection closing. Two at once in all, so at most 16 MiB of files held: a third is `busy`, and nothing of its file is read, until one ends. A copy is let go a minute after its last part was asked, give or take a few seconds, and when its file is removed. So a download a client gives up on part way holds its room for that minute, unless the same connection begins another. A part out of order is `out_of_step`, and the copy is let go; a part of a download let go (after its last part, too), or of another connection's, is `unknown_download`. The held copy is wiped as it goes; a part, once sent, is the app's.
- **A file the Library no longer keeps is `gone`; one whose copy doesn't come to its hash is `damaged`**, and nothing of it is given: removing it is the fix. A Library that can't be read is `unavailable`, for listing, reading out and removing alike, and the broker's log says why.
- **The `sha256` is the Library's**, from the same broker on the same connection: checking the bytes against it catches a download that went wrong, not a broker that lies.
- **`remove_library_file`** with an `id` removes it, a file or a folder with all its files, answered `library_file_removed`; no such item is `gone`. A copy of it being downloaded goes with it, and one the open conversation gave is said in `removed`. Every app is told by a `library_changed` event, to read the list again. The Library keeps a file until it is removed this way or Hatchling is reset.
- **A new conversation** (`new_conversation`) is told to the Library first, in two steps: its next conversation with giving off, then, once the chat has moved on, giving on. One the Library can't be told of is `unavailable`, and the chat stays where it was, so nothing given after is grouped with the last; a step that fails leaves giving off until the next new conversation starts. The app reads the Library again.
- **The audit trail keeps `begin_file_out` and `remove_library_file`**, one line each, as every call: that one was made, by whom, and how the API answered, never which file. A part isn't a line of its own, unless the API refused it before the broker saw it. Neither a download nor a removal is a `file_out` line: those are of files crossing out of the agent's computer.

The packaged install sets `HATCHLING_LIBRARY_DIR` to `/var/lib/hatchling/library`, and the app shows the Library on its Library page, downloads a file and removes one ([WO-041](workorders/workorder-041-files-between-you-and-the-agents-computer.md)). It groups the Library by the conversation and the reply each item came from (WO-043, [#523](https://github.com/undergroundrap/hatchling/issues/523)), each item a card on the Library page; Settings says how full it is and opens it. It downloads a folder, a reply's items, any the owner chooses, or all, as one `.zip` it makes: each folder's list paged and held to the folder (its count, size and hash), every path checked by the app by the Library's rules, and each file read out and checked against its entry before anything is saved. An item whose name, size or counts aren't ones the broker gives is listed by its size alone, to be removed; one whose id isn't one the broker gives is listed, and not offered for removal. A folder the agent gives is said on the stream as `folder_offered`, and its line in Activity (`file_out`) carries its count of `files` (v8).

## Approvals

When the agent proposes an action that needs your yes (building an idea into an artifact, or reading a site it hasn't been allowed), the broker freezes it and asks you on the stream, never in the chat (WO-027, WO-028).

- **The stream's `confirmation`** carries several parts:
  - the request's `confirmation_id` and `revision`;
  - its `digest`: SHA-256 over the action's canonical form, which binds every field of what would run;
  - a `summary` in the broker's words;
  - the action's `fields`, in review order. Each field has a `label`, a `value` (whole, never cut short) and a `source`: `broker` for what the broker resolved, `agent` for the agent's own words;
  - `scopes` (v9, WO-036): what it can be approved for, in this order, and nothing else: `once`, `task` (the rest of the agent's session), `day` (24 hours by the broker's clock) and `always` (until you revoke it). A site offers `once` and `task`, and `day` and `always` where the broker keeps grants (`HATCHLING_WEB_GRANTS_DIR`); browsing signed in to a profile offers `task` alone, as its yes lasts the task; every other request offers `once`;
  - a **warning** (WO-036), as a broker's field labelled `Warning`: a request that carries one asks every time, whatever is granted, and offers `once` alone. The broker's list is fixed in its build: today a site's page whose address is over 1,024 characters, the easiest way to carry out what the agent read. A site held for the task, a standing grant and a browser's visit cover nothing a warning is on;
  - `grant_key` (v9): the grant a standing yes would make, in the broker's words, such as `web.visit:https://a.example`; `null` for a request only ever approved once.
  - `items` (v15, WO-055): what a batch asks for, in order, each with its own `fields` as above. Today that's the memories one agent session asked to keep, gathered on one card, up to five; for anything else it's left out. Each memory asked for while the card waits is a new `revision` of it, shown again, so a decision on the card as it was is rejected. The card keeps its first deadline. Approving it keeps each memory as its own.
- **`decide`** names the `confirmation_id`, the `revision` and the `digest` you were shown, with `approve` (`once`), `approve_session` (`task`), `approve_day` (`day`, v9), `approve_always` (`always`), or `deny`. A decision for a scope the request doesn't offer is rejected as `not_offered`; a denial always is yours. The answer, `decided`, says for a 24-hour or always yes whether its grant was `kept`: one that wasn't covers only the request you were shown, once.
  - Only a caller holding every grant the owner holds can decide; anyone else gets `refused`/`not_granted`.
  - A decision on a request that changed, lapsed, or was already decided is rejected with its reason, and the broker's journal says which.
  - On a batch (a confirmation with `items`), an approval may name the items it keeps (v15, WO-055): `keep`, their places on the revision you were shown, from 0, such as `[0, 2]`. The broker keeps those alone, and each item left out is refused from then on, in its words (a memory in other words is a different memory), as a denial's are, without pausing the session that asked. Without `keep`, an approval keeps them all. A `keep` with a denial, on a request without items, empty, out of range or repeated is rejected as `invalid_keep`, and nothing is decided.
  - A `confirmation_decided` event follows on the stream either way.
- **How long a request waits** depends on whether anything is waiting on your answer. A site or a sign-in, which an agent session is waiting for, lapses after 15 minutes. Something to remember, a schedule or a build, which the broker does itself once you approve, waits 24 hours.
- **A request that stops waiting without your decision** is closed on the stream with `confirmation_closed`: its `confirmation_id`, its `revision`, and a `reason` of `expired` (its time ran out) or `withdrawn` (the session that asked has ended). Nothing can be decided on it afterwards, and a replay of the stream never presents it as waiting again. The broker looks for such requests every second.
- **On approve, the broker runs the action it recorded, once,** on its own worker. A session can't run it, and nothing a session sends afterwards is what runs. The outcome comes back on the local chat, as the broker's.
- **What runs is what you were shown.** A build runs the request whose hash its card showed, or nothing. An act in a signed-in browser (a click, Enter, a choice) is made by the session that asked, on the live page, so just before it the broker looks at the page again: if the page, the element by that number (its role and name) or what was typed on it is not as the card showed it, nothing is done and the agent is told to look again and ask again. The yes it had is spent.
- **A site** (WO-028): what's approved is the site, `https://host[:port]`; the page the agent asked for and its reason are shown as the agent's words. `approve` lets the session read that page once, and the next page on the site asks again; `approve_session` (the app's *Allow for task*) lets it read any page on the site until the agent's session ends, which in a chat is that answer; `approve_day` and `approve_always` (offered when the broker keeps grants, `HATCHLING_WEB_GRANTS_DIR`) keep the site as a grant, sealed, the moment you choose them, and every session reads it without asking for 24 hours or until you revoke it; `deny` refuses the site from then on, for every session, however the agent asks. The session that asked reads the page itself: nothing runs on the worker. When one of the session's searches gave the page, the card says which result it was (`Found by`, the broker's) and shows the search (`The search`, the agent's words).
- **Your standing grants** are yours alone to see and change: `manage_grants` (v9, in place of `manage_sites`) with `list` (each grant's `key`, `kind`, `target`, `scope` of `day` or `always`, `made_at`, `ends_at` for a day, and its `state`: `covering`, or `clock_behind` for a day grant that covers nothing while the broker's clock reads earlier than it has before) or `revoke` with a grant's `key` as listed (any other spelling is `not_found` and revokes nothing; the next page on the site asks again, in every session, running ones included: a site you allowed for a task is let go too, an approval to read it that no session has used is withdrawn, the browser's connections to it are closed at once, and a browser on one of its pages is closed. What a session was reading as you revoked finishes; a signed-in profile's sites are kept with the profile). *Allow for 24 hours* and *Allow always* are kept when you choose them, whatever became of the session that asked. A day grant ends 24 hours after you made it, everywhere a running task holds it, by whichever comes first of the broker's clock and its monotonic one. A caller holding less than every grant you hold is refused (`not_granted`), and no session op reaches them. `off` means the broker keeps no grants. Activity kept before v9 names the request `manage_sites`, and still reads.
- **What your standing grants covered** (v9, WO-036): `list_covered` (yours alone) answers `covered`, the newest first: each request a grant let through without asking you, with the grant's `key` and `scope`, the `url` the agent asked for (its words: what a standing grant lets it send), `via` (`fetch` or `browser`), its `task`, the `count` of the task's requests the grant had covered, and `at`. A task's first 20 requests under a grant are each kept with their address; past those, a record with no `url` counts them as the count reaches a power of two, so a task that loops adds a few records, not one a request. They are kept in a log of their own beside the grants store (the newest 1,000), never the activity log or the decisions log. A request a grant would cover whose record can't be kept isn't covered: you are asked. A browser's later pages pass through its proxy, which sees only their sites, so only the page it opened, and the sites a page of it needed, are recorded.
- **Asking is bounded:**
  - at most 5 requests wait, one per agent session (a batch card is one, and each item added to it counts against the hour);
  - at most 20 are made in an hour;
  - a denied action is never asked again, however the agent words its reasons, and a denied batch refuses each item on it, alone or on another card. A memory's words are the memory, so one in other words is asked;
  - after a denial, new requests wait 10 minutes.

  The agent is told why it couldn't ask (`approval-refused`).
- **Requests live in the broker's memory:** a restart withdraws them, and you're asked again.

## Signed-in sites

The agent's browser can open a site signed in as you, in a browser of that site's own, without ever seeing a password, a cookie or a code ([WO-030](workorders/workorder-030-signed-in-browsing.md)). Each of these is yours alone: a caller holding less than every grant you hold is refused `not_granted`.

- **Keeping a sign-in:** sign in yourself while you drive the agent's browser (`take_control`), then `keep_signed_in` with its `session_id`. The broker keeps the site, the sites the sign-in went through, and the session as cookies, sealed. From then on the agent opens those sites signed in, in a browser that reaches only them. Only where you're there to see it: the agent's own session and a chat run. A scheduled run, a hook's and a subagent browse signed out, whatever grants they hold, and a kept site is put to you as any other page is.
- **Your profiles:** `manage_profiles` with `list` (each profile's `sites`, whether it's `signed_in`, and when it was made and `last_used`), `sign_out` (its kept session is dropped and its sites kept; a browser still running it keeps nothing more) or `delete`. `off` means the broker keeps no profiles (`HATCHLING_BROWSER_PROFILES_DIR` unset).
- **Sign-ins the broker fills:** `manage_sign_ins` with `store` (a profile, one of its sites' exact origins, a label, a username and a password, on the API socket alone: the UI socket refuses it, as the web app takes no sign-in password or key), `list` (each by its label and origin, never its username or password) or `delete`. They go to the vault keeper, not the broker. The agent can only ask for the form on its page to be filled; it's filled on the sign-in's own origin alone.
- **Model usage:** `read_usage` answers `usage`: each of the last seven days on the machine's clock, today first, with its model `calls`, `input_tokens`, `output_tokens` and the calls whose reply reported no usage (`unreported`), and each model's totals over those days. The broker counts it from what the model server reported with each reply, never from what the agent says. `counted` is false with scheduling off. It also carries the owner's `limits` (`daily_tokens` and `monthly_tokens`, each left out when unset) and what's `spent` toward them: `today`, `month`, and `month_of` (`YYYY-MM`).
- **Usage limits:** `set_usage_limits` sets both limits at once, each replacing what was set, and is answered with `usage` as it then stands. A limit is a whole number of tokens from 1 to 10^15; one left out is no limit. The owner's alone. A limit that isn't one is refused as `bad_request`; with scheduling off, or when the broker can't write them, `unavailable`. Past a limit, the broker refuses every model call until the day or the month turns, on the machine's clock.
- **The model:** `read_model` answers `model`: the model's `endpoint`, the model the operator `configured`, the one the owner `chosen` (left out when none), the server's models by id when it lists them (`available`: a local server in plain HTTP does, through the same bounded `GET <endpoint>/models` doctor makes), and the model in use's `window`, `size` and the part of it `on_cpu`, when its server says. The owner's alone.
- **What's set up:** `read_setup` answers `setup`: the `vault`'s `tier`, how many `keys` and backup `codes` open it, whether those codes went unconfirmed (`codes_unconfirmed`), and `last_backup` in Unix seconds, as of the broker's start. Counts and a date, never a key's name or anything that opens the vault. The owner's alone.
- **Choosing the model:** `set_model` with a `name` makes it the model every run calls from the next one on; with no `name`, the operator's again. It's answered with `model` as it then stands. Only the model's name is chosen: the endpoint, and the grant and credential that go with it, stay the operator's. A name is letters, digits and `. _ : / - @ +`, at most 200 long, and, when the server lists its models, one of them (or one with `:latest` added): anything else is refused as `bad_request`. With scheduling off, or when the broker can't write it, `unavailable`. The owner's alone.
- **Your goals:** `manage_goals` with `list` (each goal's `id`, `title`, `detail`, `state` (`open`, `achieved` or `abandoned`), `created_at` and `updated_at`, open first), `create` (a one-line `title` and a `detail`), `update` (an open goal's `title` or `detail`) or `close` (with `achieved`: true when reached, false when set aside). A closed goal is kept, and can't be changed or reopened. They're the goals the agent reads, so the app acts as the agent's principal. `off` means the broker keeps no goals (`HATCHLING_GOALS_DIR` unset).
- **Your memory:** `manage_memory` takes one of seven ops:
  - `list`: everything the agent is given from your memory, the newest first. Each item gives its `id`, `content`, `kept_at` and whether you `approved` it, and from v14 (WO-048) its record:
    - `from`: `chat` with its `chat`, `run` for a scheduled run, `approval`, or `not_recorded` for one kept before records;
    - `kind`, `why` and `how_to_apply`;
    - `absence`;
    - `confirmed_at`;
    - `check_by`, and `due` once that day has passed;
    - `replaces`, the words of the memory it corrected;
    - `kept_by` (v18, WO-057): `owner` for one you approved, `automatic` for one the broker kept at once from what you said, and left out for one kept some other way. One the memory loop kept or changed (WO-058) is `automatic` from a `run`: a chat's is from its `chat`, and no other run keeps one at once;
    - `merged` (v21, WO-058): the words of the duplicates the memory loop merged into it, left out when none. They're retired, so they aren't listed themselves;
  - `forget` (by its `id`): later runs aren't given it;
  - `confirm` (by its `id`, v14): it's still so as of now, and isn't asked about again. It's answered `confirmed`, or `not_found` for one with no record to say it. Nothing is added through the API: the agent asks to keep something (`memory_propose`), you approve its words like any other request, and the broker keeps them. With memory automatic (the default, WO-057), the broker keeps it at once instead, with no request, when the chat's conversation read nothing from outside, and tells you in the chat; its record says `kept_by` automatic. One asked in a conversation that read from outside, or by a background run, waits on `manage_review` as a `remember` item instead of a card. The `chat_message` from `system` that says one was kept automatically names it as `remembered` (v18), by its listed `id`, so the app can offer to forget it there. The first one kept so, until you've chosen, also says memory is automatic now and where to change it; that keeps automatic as your choice;
  - `mode` (v18): answered `mode` with `automatic` or `ask`. Automatic until you choose; one the broker can't read is `ask`, and so is any broker without scheduling, which keeps no choice;
  - `set_mode` with a `mode` (v18): from the next memory asked for, answered `mode` as it now is. With scheduling off it's `off`, since there's nowhere to keep it.
  - `loop` (v21, WO-058): answered `loop` with a `report`: `on`, whether the memory loop runs (your switch); `last_run`, when its last run that applied ended, in Unix seconds, or null before its first; and that run's counts, `merged`, `corrected`, `kept`, `asked` and `waiting`. Never what it read or wrote. With scheduling off, the loop never runs: it's reported off, never run;
  - `set_loop` with `on` (v21): turns the memory loop on or off, answered `loop` as it now is. Only this loop is switched. With scheduling off it's `failed`.

  `off` means the broker keeps no memory (`HATCHLING_MEMORY_DIR` unset). All five are the owner's alone.
- **Your skills** (v10, WO-046): `manage_skills` with `list` answers `listed`: every skill the broker found whose signature verifies, by name, each with its `name`, `version`, `description`, `signer` (the signing key's SHA-256), `digest` (the SHA-256 of its signed manifest, which lists every file's hash), the `capabilities` its program declares, its playbook's file (`instructions`) and its program's (`program`), when it has them, its `files` (each one's `path` and `bytes`), and its `state`: `enabled` (it runs), `waiting` (never enabled) or `changed` (enabled before, and its digest is another now: it runs no more until you enable it again). The skills are read from disk for each `list`, so one added or changed since shows. `enable` with a skill's `name` and the `digest` you were shown makes it run, with the capabilities it declares, and is kept, sealed: `changed` if its digest isn't that one now, and nothing is enabled. `disable` with its `name` stops it at once. `not_found` names no skill found; `off` means the broker has no skills (`HATCHLING_SKILLS_DIR` unset). The owner's alone, and no session op reaches it.
- **One-time codes:** when the page in a signed-in browser asks for one, the stream's `browser_code` event names the `session_id`, the `request_id` and the `origin`. `give_code` with those and the `code` has it typed into that page once, and `decline_code` refuses it. A code isn't kept, and the agent never sees it.

## How enums appear in JSON

Every enum is *internally tagged*: one field names the variant, beside the variant's own fields. It is never a wrapper object such as `{"Cron": {...}}`.

| Rust type | Tag field |
| --- | --- |
| `UiRequest`, `UiResponse` | `type` |
| `UiAction` | `action` |
| `UiActionResult`, `ScheduleResult` | `result` |
| `ScheduleOp` | `op` |
| `ScheduleSpec` | `every` |
| `ScheduleGrant` | `grant` |

Variant names are `snake_case` for the `Ui*` types, and kebab-case for the schedule types (`channel-send`, `create-feed`, `missing-timezone`).

<!-- serde-tags:begin -->
| Rust | JSON |
| --- | --- |
| `UiRequest::Hello` | `{"type":"hello","schema_version":5,"client":"my-script","token":null}` |
| `UiRequest::Subscribe` | `{"type":"subscribe","after_seq":null}` |
| `UiRequest::Action` | `{"type":"action","request_id":"r1","action":{"action":"manage_schedule","op":{"op":"list"}}}` |
| `UiAction::ManageSchedule` | `{"action":"manage_schedule","op":{"op":"cancel","id":"sch-1"}}` |
| `UiAction::ManageGrants` | `{"action":"manage_grants","op":{"op":"revoke","key":"web.visit:https://a.example"}}` |
| `UiAction::ManageProfiles` | `{"action":"manage_profiles","op":{"op":"sign_out","profile_id":"profile-1"}}` |
| `UiAction::ManageSignIns` | `{"action":"manage_sign_ins","op":{"op":"delete","sign_in_id":"sign-in-1"}}` |
| `UiAction::ReadUsage` | `{"action":"read_usage"}` |
| `UiAction::SetUsageLimits` | `{"action":"set_usage_limits","limits":{"daily_tokens":500000}}` |
| `UiAction::ReadModel` | `{"action":"read_model"}` |
| `UiAction::ReadSetup` | `{"action":"read_setup"}` |
| `UiAction::SetModel` | `{"action":"set_model","name":"gemma4:12b"}` |
| `UiAction::ManageGoals` | `{"action":"manage_goals","op":{"op":"close","id":"goal-1","achieved":true}}` |
| `UiAction::ManageMemory` | `{"action":"manage_memory","op":{"op":"forget","id":"user/kept-1"}}` |
| `UiAction::ManageSkills` | `{"action":"manage_skills","op":{"op":"enable","name":"notes","digest":"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}}` |
| `UiAction::GiveCode` | `{"action":"give_code","session_id":"browser-1","request_id":"code-1","code":"481516"}` |
| `ScheduleOp::Create` | `{"op":"create","when":{"every":"cron","expr":"0 9 * * 1-5","tz":"Europe/Berlin"},"task":"Summarize my open goals.","grants":[{"grant":"goals","action":"query-goals"},{"grant":"channel-send","channel":"local"}],"channel":"local"}` |
| `ScheduleOp::List` | `{"op":"list","after":"sch-1"}` |
| `ScheduleOp::Cancel` | `{"op":"cancel","id":"sch-1"}` |
| `ScheduleSpec::Cron` | `{"every":"cron","expr":"0 9 * * 1-5","tz":"Europe/Berlin"}` |
| `ScheduleSpec::Once` | `{"every":"once","at":"2026-12-01T09:00","tz":"America/New_York"}` |
| `ScheduleGrant::ChannelSend` | `{"grant":"channel-send","channel":"local"}` |
| `ScheduleResult::Created` | `{"result":"created","id":"sch-1"}` |
| `ScheduleResult::Listed` | `{"result":"listed","schedules":[{"id":"sch-1","kind":"task","when":{"every":"cron","expr":"0 9 * * 1-5","tz":"Europe/Berlin"},"channel":"local","grants":[{"grant":"channel-send","channel":"local"}],"next_due":1791622800}],"next":"sch-1"}` |
| `ScheduleResult::Refused` | `{"result":"refused","reason":"missing-timezone"}` |
| `UiActionResult::Schedule` | `{"result":"schedule","outcome":{"result":"cancelled"}}` |
| `UiActionResult::Refused` | `{"result":"refused","reason":"not_granted"}` |
<!-- serde-tags:end -->

## Grant labels and JSON grants

The API's caller grants (`HATCHLING_API_GRANTS`) are written as labels: `kind:field` or `kind:field:field`, comma-separated. A schedule's `grants` are the same grants as JSON objects. Each label maps to exactly one grant:

<!-- grant-labels:begin -->
| Label | JSON grant |
| --- | --- |
| `vault:store:app-token` | `{"grant":"vault","action":"store","name":"app-token"}` |
| `egress:api.example.com:443` | `{"grant":"egress","destination":"api.example.com:443"}` |
| `memory:user:recall` | `{"grant":"memory","scope":"user","action":"recall"}` |
| `goals:query-goals` | `{"grant":"goals","action":"query-goals"}` |
| `channel-send:local` | `{"grant":"channel-send","channel":"local"}` |
<!-- grant-labels:end -->

## Schedules

- **Creating one:**
  - **Grants:** the caller must hold every grant the schedule names (a feed's are derived from its spec). The `welcome` names the grants the connection holds (`grants`, left out when there are none), so a client can give a schedule exactly those.
  - **Delivery:** the delivery channel must be among them, as `channel-send`.
  - **`tz` is required:** an IANA name such as `Europe/Berlin`. There is no server-local default. A create without one, or with `null` or a blank name, is answered `{"result":"refused","reason":"missing-timezone"}`.
- **Listing:** `{"op":"list"}` returns the schedules the caller holds *every* grant of, a page at a time, in id order.
  - Each shows its `id`, `kind` (`task` or `feed`), `when`, `channel`, `grants` and `next_due` (Unix seconds).
  - Its `task` text only when the owner wrote it: created through this API (the app and the CLI included). An agent's schedule's text is untrusted run input, and shown beside yours it would read as yours, so it is never shown. Nor is the text of one stored before 0.7.0, which may be an agent's.
  - A page that isn't the last carries `next`. Send it back as `after` for the next page.
  - Nothing says how many other schedules exist.
  - A caller with no grants at all is refused `not_granted`. With the scheduler off, the answer is `denied`.
- **Cancelling** needs the owner's whole grant set, since a cancel can undo any schedule.
- **A fire of unknown outcome** (WO-025): a run a broker had claimed or started when it stopped is never run again on its own. The next broker holds it, and `list` shows it on its schedule as `held` (`{"due":…,"started":true}`); the schedule's later fires are held until the owner acts. `{"op":"resolve","id":"sch-1"}` marks it resolved, after looking at what it did, and the schedule resumes; `{"op":"retry","id":"sch-1"}` runs it again now, as a new attempt under the grants the creator holds then.
- **Parked results:** a result that couldn't be delivered is kept for the owner. `{"op":"list-parked"}` lists them, a page at a time, oldest first, each with its `id`; `{"op":"dismiss","id":"parked-0"}` removes one. At 64 kept, a result isn't parked: it stays with its schedule, whose next fire is refused until it is delivered, or a dismissal makes room to park it.
- `resolve`, `retry`, `list-parked` and `dismiss` are the owner's alone: they need the owner's whole grant set here, and a cell's session is refused them (`denied`).

Every refusal is typed: the reason names what was wrong with the request, and never anything the caller couldn't already see.
