# Hatchling session protocol

**Status:** v47 (current). This doc is the human-readable reference
for the broker session wire protocol. The Rust types live in
`crates/hatchling-core/src/messages.rs` (op families). The
authoritative version history is the doc comment on
`PROTOCOL_VERSION` in `crates/hatchling-core/src/framing.rs` —
if this doc and that comment disagree, the comment wins.

**Versioning:** the protocol is versioned by op-family additions.
Versions must match exactly: a peer speaking any other version is
a protocol violation, not a negotiation. Note: v12 made
`ScheduleSpec`'s `tz` required, so a bump can tighten a
previously-loose field. Peers reject unknown variants loudly —
no silent misinterpretation.

## Transport

Sessions run over the broker's framed transport (`MAX_FRAME_BYTES`
= 64 KiB per frame, length-prefixed). Every request is a
`SessionRequest`, every response a `SessionResponse`. All types are
serde-serializable; the wire format is JSON.

Every message fits one frame. An egress body that wouldn't (a long
model conversation, or a long answer) moves in parts instead: see
v13.

A request is read strictly (WO-027). A frame that could be read two ways
ends the session unanswered, as any malformed request does:
- a key given twice in one object, compared once unescaped, so a key
  spelled with a JSON escape is the same key spelled plainly;
- a number that isn't an integer within ±(2^53 - 1);
- a lone surrogate.

A request that names a field its op doesn't have ends the session the same
way, at any depth: an op, a build input, a schedule's time or a grant. The
vault keeper reads what the spawner names a browser cell's channel with the
same way.

**A held secret ends the session.** When the agent's own text is found to
hold a secret the broker keeps (a page's address, a search, text typed into
a page, a harness's brief), or a harness it started hands one back (in its
patch, its message, its question or a file's name), the broker kills the
run's cells, its session's and its children's, with any harness or skill cell
they started. A browser cell
ends with its session, and a builder skill's cell ends with its op, to its
own time bound. That op is answered with its usual refusal, if
its cell is still there to read it, and the broker closes the connection: no
client has to obey anything, and no new op or result is involved. The next op
finds the session gone. The owner is told by the broker, once. A check that
can't be answered is refused and ends nothing, and so does a project's file
holding a secret. An owner invoking a harness themselves is only refused.

## Op families

| Family | Request | Response | Since |
|---|---|---|---|
| Vault | none | none | v2 to v45; gone in v46: a `vault` frame is a kind no session reads, and ends the session |
| Egress | `EgressOp` | `EgressResult` | v3 |
| Channel | `ChannelOp` | `ChannelResult` | v4 |
| Memory | `MemoryOp` | `MemoryResult` | v1; `Propose` v18, its kind, reasons and day v35, `absence` v36, `supersedes` v37, `RecallBudgeted` v38, its `query` and `id` v39, `Kept` v40, `Recalled`'s `waiting_json` v41, `Kept`'s `words` v47, `Forget` and `Forgotten` v42, `Propose`'s `description` v43, `Recalled`'s `subjects_json` v44, its `said` and `from` v47, `ForgottenHere` v47; an item's `record` (WO-048), its `kept_by` (WO-057) |
| Skill | `SkillOp` | `SkillResult` | v5 |
| Goals | `GoalsOp` | `GoalsResult` | v6 |
| Query | `QueryOp` | `QueryResult` | v6 |
| Schedule | `ScheduleOp` | `ScheduleResult` | v7; `Propose` v19, `KeepRunning` v45, `ListHeldHooks` v46, `Propose`'s `script` v47 |
| Hook | `HookOp` | `HookResult` | v8 |
| Artifact | `ArtifactOp` | `ArtifactResult` | v9 |
| Space | `SpaceOp` | `SpaceResult` | v10 |
| Subagent | `SubagentOp` | `SubagentResult` | v10 |
| Web | `WebOp` | `WebResult` | v14 |
| Browser | `BrowserOp` | `BrowserResult` | v15; `SignIn` v16; `Code` v17; the failure `OutOfMemory` v46 |
| Suggest | `SuggestOp` | `SuggestResult` | v20; `needs`, `from` v27 |
| Room | `RoomOp` | `RoomResult` | v21; `Read` v22; `Search` v25; `Write`, `Edit` v26 |
| Chat | `ChatOp` | `ChatResult` | v24 |

## v9 — Artifact ops

The artifact family covers builds, delivery, and the idea lifecycle.

**`ArtifactOp` variants:** `Build`, `Deliver`, `Describe`,
`CaptureIdea`, `ListIdeas`, `NoteIdea`, `ProposeActivation`,
`Activate`, `RefineIdea`, `BuildIdea`.

- `build_kind: String` — names the builder kind (e.g.
  `"document"`, `"page"`). Carried on `Build`, `BuildIdea`, and
  `ProposeActivation`.

**`ArtifactResult` variants:** `Built`, `BuildFailed`,
`Delivered`, `Refused`, `Described`, `UnknownBuild`,
`IdeaSaved`, `Ideas`, `ActivationProposed`, `IdeaRefused`,
`Denied`, `ArtifactError`.

**Typed failures** (not strings):

- **`BuildFailure`** (7): `BadRequest`, `UnknownBuilder`,
  `CapabilityDenied`, `BuilderFailed`, `BadOutput`, `Full`,
  `UnknownKind`.
- **`DeliveryRefusal`** (7): `UnknownBuild`, `Incomplete`,
  `HashMismatch`, `Blocked`, `GateError`, `BadTarget`,
  `DeliveryFailed`.

Every failure is typed so callers can match on it. A build that
fails for a reason not in `BuildFailure` is a protocol gap, not a
string to parse.

## v10 — Space and subagent ops

**Space** covers the shared-state primitive: key-value
(`Put`/`Get`/`Remove`), task lists (`AddTask`/`RunTask`), sync
(`SyncPull`/`SyncPush`/`Conflicts`), media (`PutMedia`/
`GetMedia`), and pairing (`Pair`, `Create`, `Join`).

**Subagent** covers bounded child-agent delegation:

**`SubagentOp`:** `Spawn { task, budget, capabilities }`,
`Wait { child }`, `Kill { child, reason }`.

**`SubagentResult`:** `Spawned { child, ... }`,
`Report { ... }` (the typed result envelope),
`Refused` (typed refusal — e.g. capability widening, depth bound),
`SubagentError`.

Rules enforced at the protocol layer:

- Capabilities are a subset of the parent's grants; widening is
  refused before a cell exists.
- Budget is allocated as spend (no refunds); the broker keeps a
  monotonic ledger (max 64 steps/session, 8 children, 32
  steps/child).
- Depth is structural (max 1 — a child cannot spawn).
- A child's death/timeout surfaces as a typed result, never kills
  the parent.

Full subagent lifecycle semantics are in
`docs/activity-monitor-event-contract.md`.

## v11 — Redaction results

`ChannelResult::Redacted`: the output gate's verdict surfaced as
a typed result. When the gate redacts a channel message, the
result carries the verdict instead of the content.

## v12 — Schedule list

`ScheduleOp::List { after }` / `ScheduleResult::Listed`: the
read-only schedule listing. `ScheduleSpec.tz` is required in
the type — a schedule without a timezone is refused, not
defaulted.

## v13 — Egress bodies in parts

A message must fit one frame, so an egress body larger than about
48 KiB (once base64-encoded) moved neither way. v13 carries it in parts
of `EGRESS_PART_BYTES` (32 KiB), within the egress proxy's bounds
(1 MiB each way; for a streamed model reply, an event stream answering a
`POST`, 6.25 MiB from a local server and 16 MiB over HTTPS). Streaming changes nothing here (WO-064): the reply
the cell gets is the whole scrubbed body, in these frames, after the call
ends, and the count of its events the broker hears on the way goes to
the owner's app alone:

- **A request:** `EgressOp::Stage { part_b64 }` adds a part to the
  session's stage; the broker answers `EgressResult::Staged { held }`.
  Then `EgressOp::Egress` names how many bytes the body begins with in
  `staged`, and carries the rest, if any, in `body_b64`. The broker
  refuses the request (`EgressError`) if its stage holds a different
  count, and empties the stage either way.
- **An answer:** when the whole `EgressResult::Ok` wouldn't fit a
  frame, the broker holds the body and answers with the status, the
  headers, an empty `body_b64` and `more`, the bytes it holds.
  `EgressOp::Read` returns `EgressResult::Part { body_b64, more }`, the
  next part and what's left after it, until `more` is 0. A new request
  lets a held answer go.

A body that fits goes whole, as before, with `staged` and `more` at 0.
A session holds one staged request and one answer at most.

## v14 — Web

A page read through the broker, from a site the owner allows (WO-028).

- **`WebOp::Fetch { url, reason }`:** the page's absolute `https` URL, and
  why the agent wants it (at most 500 characters), shown to the owner as
  the agent's words.
- **`WebOp::Search { query }`:** a web search through the provider the
  operator chose (at most 400 characters); the broker holds the key.
- **`WebResult`:**
  - `Page { url, status, text, truncated }`: the page as text, the site's
    words, cut to what one frame has room for as it's sent, and
    `truncated` when any of it was cut;
  - `Results { results }`: a search's results, at most 10, each a
    `WebHit { title, url, snippet }`, the provider's words;
  - `Redirect { to }`: a redirect to another site, not followed;
  - `Waiting { site, request }`: the owner has been asked and hasn't
    decided yet, and the agent is told to carry on without it;
  - `Denied { site }`, `Expired { site }`: the owner said no, or didn't
    decide in time;
  - `Unasked { reason }`: the site couldn't be put to the owner
    (`ApprovalRefusal`);
  - `Refused { reason }`: the URL, the operator's refusal of the site,
    the read itself, or an answer too large for one frame;
  - `Off`: the operator hasn't turned this on (pages, or search).

## v15 — Browser

A real browser the agent drives, in a cell of its own, through the broker
(WO-029). Every session is strict: the browser reaches only the sites the
session holds.

- **`BrowserOp::Open { url, reason }`:** open the page, starting the
  session's browser if there is none. Its site is allowed as a
  `WebOp::Fetch`'s is, and a site allowed for one is allowed for the
  other. A site allowed once is held for that visit: when the browser opens
  another site, it's revoked, and its connections closed.
- **`BrowserOp::Read`:** the page as it is now.
- **`BrowserOp::Act { element, action }`:** act on an element of the last
  snapshot (`PageAction`: click, type, a key, a choice). Text to type that
  holds a secret the broker keeps is refused, and never reaches the page.
- **`BrowserOp::Allow { site, reason }`:** ask the owner to allow a site the
  browser was refused, one of the last page's `refused`, which the page
  needs. It's put to the owner as a page's site is, and a site allowed once
  is held for the visit.
- **`BrowserOp::Scroll { down }`**, **`BrowserOp::Close`**: scroll, or close
  the browser and end its cell.
- **`BrowserResult`:**
  - `Page { snapshot, refused }`: the page's text and the elements it can
    be acted on through (`PageSnapshot`), the page's words; and the sites
    the session doesn't hold that the browser was refused;
  - `Waiting`, `Denied`, `Expired`, `Unasked`: as for `WebResult`;
  - `Failed { failure }`: the browser couldn't do it (`BrowserFailure`),
    `OutOfMemory` when the kernel stopped something in its cell for want of
    memory;
  - `Refused { reason }`: refused before the browser: the URL, the
    operator's refusal of the site, typed text holding a secret, or a
    browser that couldn't start;
  - `Allowed { site }`: the site is allowed; open the page again to load
    what it needed;
  - `Closed`: the browser is closed;
  - `Stopped`: the owner stopped the browser, from the app; it stays
    stopped for the session;
  - `OwnerDriving`: the owner is driving the browser, or taking it, from
    the app; nothing was done;
  - `HandedBack { snapshot, refused }`: the owner drove the browser and
    handed it back; what was asked wasn't done, and this is the page now;
  - `Off`: the operator hasn't set up a browser.

## v16 — The browser's sign-in

- **`BrowserOp::SignIn { username, password, label }`** (WO-030): sign in on
  the page with a sign-in the owner keeps for its site, naming the fields
  by their ids from the last snapshot. Only in a browser running a
  signed-in profile, and only on the exact origin the sign-in was kept for.
  The vault keeper sends it to the browser's controller, which types it,
  and the broker never holds it; the agent learns only the page after, which shows
  none of it, or why it wasn't done: no sign-in for this site, which one
  (by `label`) when there are several, or `Failed { failure: OtherOrigin }`
  when the page isn't on the sign-in's origin. A username goes only into a
  text or email field, a password only into a password field.

## v17 — The browser's one-time code

- **`BrowserOp::Code { element }`** (WO-030): the page asks for a one-time
  code. In a browser running a signed-in profile, the owner is asked in the
  app, on the page's origin; once they give it, the broker types it into
  the field named, through the same exact-origin fill as a sign-in, and
  forgets it. The agent never sees it. Asked again while the owner hasn't
  answered, the op waits for them a while.
- **`BrowserResult`** gains `CodeWaiting { origin }` (asked, not answered
  yet: ask again shortly), `CodeDeclined` and `CodeExpired`. Filled, the
  reply is the page after, the code hidden.

## v18 — The agent's memory proposal

- **`MemoryOp::Propose { content }`**: the agent asks the owner to keep
  something about them in their memory. It's put to them in the app, the
  content shown as the agent's words; nothing is written unless they
  approve. Then the broker keeps it in the user scope, tagged `recall`, so
  later runs are given it. The agent never writes there itself: proposing
  needs the grant `user:propose`, which isn't `user:write`.
- **A kept item's `record`** (WO-048) is added to the item in `item_json`, with no version change. It's optional, so a reader that doesn't know it ignores it.
  - The broker writes it when the owner approves keeping the item, and nothing else does.
  - It says whose words they are (`words`), when the item was kept (`kept_at_secs`) and last confirmed (`confirmed_at_secs`).
  - It has room for what the work order's later steps fill: `kind`, `why`, `how_to_apply`, `check_by`, `absence` and `supersedes`.
  - A run is given it without the ids of the approval, run and chat it came from, which only the owner's list has.
  - An item a run wrote, or one kept before records (0.10), has none.
- **A `Write` tagged `approved` is `Denied`**, whatever the grants (#736). That tag said the owner approved an item before records did, and saying so is the broker's.
- **`MemoryResult`** gains `Proposed` (asked) and `Unasked { reason }`
  (not asked: the owner said no to the same proposal, or their requests
  are paused or full).

## v19 — The agent's schedule proposal

- **`ScheduleOp::Propose { timing, value, task }`**: the agent asks the
  owner to schedule work, in the vocabulary of `hatchling-broker schedule
  add` (`at`, `every`, `daily`, `weekdays`, `cron`), on the owner's clock.
  It's put to them in the app: when it runs and what it may do in the
  broker's words, the task as the agent's. Nothing is scheduled unless they
  approve. Then the broker creates it as theirs, with the asking session's
  grants, delivering to the chat. Proposing needs `channel-send:local`.
- **`ScheduleResult`** gains `Proposed { when }` (asked, the timing in
  words) and `Unasked { reason }` (not asked: the timing doesn't read, the
  owner said no to the same proposal, or their requests are paused or
  full).

## v20 — The agent's suggestions

- **`SessionRequest::Suggest(SuggestOp::Suggest { title, summary, why, area })`**:
  the agent suggests something Hatchling could do for the owner, for their
  Ideas page. `area` is one of `career`, `devices`, `creation`, `family`,
  `finance`, `health`, `learning`, `productivity`, `relationships`,
  `shopping`. Nothing runs from a suggestion: it waits on the page, shown as
  the agent's words, until the owner starts it (the app fills their chat box
  with it, for them to read and send) or sets it aside. Only a run that
  speaks to the owner may suggest: a chat turn, or a run for the Ideas page,
  which only the owner can schedule.
- **`SuggestResult`** is `Suggested`, or `Unasked { reason }`: this run
  doesn't speak to the owner, a field is empty or too long (a title of 80
  characters, 400 bytes each for what and why), it's already waiting, or 20
  are waiting already.

## v21 — The agent's computer

- **`SessionRequest::Room(RoomOp)`**: a command in the Room, the agent's
  own computer. The agent's cell runs nothing: the broker has the spawner
  start the command in the Room, as the Room's user. Only a session with
  its person there (a chat) may ask. No command is put to the owner first:
  the Room has no network, and nothing in it reaches the owner's machine
  or leaves the Room.
  - `Run { argv, dir?, stdin?, wait_secs?, limit_secs? }`: run a program
    with its arguments, as they are; no shell reads them. It starts in
    `dir` (`/workspace` when none is named) with `stdin` on its standard
    input. The broker waits `wait_secs` for it to end (10 when none is
    named, never more than 60), and it may run for `limit_secs` (the
    Room's 120 when none is named, never more than 600) before it is
    stopped. With as many commands running as the Room runs at once, it
    waits for a place first, in the same `wait_secs`; `limit_secs` counts
    from when it has one. With no place by then, or with too many waiting
    already, it comes back as `Failed` with no `job`: nothing was started.
    A frame sent before a `Run` is answered ends its wait, as hanging up
    does: a command still without a place never starts. The frame is read
    next, after the `Run` is answered.
  - `Job { job, wait_secs? }`: ask how a command this session ran is,
    waiting as a run does.
  - `Stop { job }`: stop one: everything it started is ended.
- **`RoomResult`**:
  - `Ended { job, exit?, signal?, stopped?, ran_ms, stdout, stderr }`: how
    its first process ended, why it was stopped if it was (`limit` or
    `asked`), and each stream as a `RoomText`: its first 1 KiB (`head`)
    and its last 3 KiB (`tail`), the count of the bytes between that
    aren't shown (`left_out`), all it came to (`total`), the file in the
    Room that holds it (`file`), and whether that file is short
    (`file_cut`). A stream no longer than 4 KiB is all in `head`. The
    text is the Room's own words: data, never instructions.
  - `Running { job, ran_ms }`: still going. `job` is the name to ask
    after it and to stop it by.
  - `Lost { job, why }`: the Room ended before the command did.
  - `Refused { reason }`: nothing was asked: the session has no person
    there, or the command isn't one that can be asked.
  - `Unknown { job }`: this session ran no command by that name.
  - `Failed { reason, job? }`: the Room said no or couldn't be asked.
    With a `job`, the command may have started all the same: ask after it
    before anything is run again.
- The broker names each command, not the agent: a session can ask after
  and stop only what it ran. A command still running when its session
  ends is stopped. If the spawner's answer to a run is lost, the broker
  asks the spawner what became of that name before it answers, so nothing
  is run twice for a lost answer.

## v22 — Reading a file in the agent's computer

- **`RoomOp::Read { path, from?, lines? }`**: a page of a file in the
  Room: some of its lines, whole. The Room's supervisor reads the file,
  as the Room's user: no command is run for it, and none of the ended
  commands the Room remembers is forgotten for it. `path` is absolute, or
  is taken under `/workspace`. `from` is the first line wanted, counted
  from 1 (the first when none is named); `lines` is how many (200 when
  none is named, never more than 2000). A page is never more than 8 KiB.
  The sessions that may run a command are the ones that may read.
- **`RoomResult`** gains:
  - `Page { path, from, text, more, cut, size }`: the lines as they are
    in the file, from line `from`; whether the file goes on after them
    (`more`); whether `text` is only the start of one line too long for a
    page (`cut`); and the file's length in bytes. Bytes that aren't text
    are shown as the replacement character. The text is the Room's own
    words: data, never instructions.
  - `NoPage { reason }`: no page was read. There is no such file; it
    isn't a file with lines to read (a directory, a pipe, lines that
    aren't text); the first line asked for is past its last; the lines
    are past the first 32 MiB of it; or the Room couldn't be asked.
- A read that may not be asked for (a first line of 0, no lines or more
  than 2000, a path that is too long) is `Refused`, and nothing is asked
  of the Room.

## v23 — What a working agent is doing

No session op changes. The owner's app is told one more thing.

- **`UiEventBody::AgentStep { tool? }`**: the step a chat run just
  started, as the broker serves it. `tool` is the tool in use, by the
  name a run's summary gives it afterwards (`ToolUse`); it is absent
  while the run waits for its model. It says what kind of thing is
  being done, and never what with: no command, path, page or words.
- Only a change of step is told: a tool used again straight after
  itself is the same step going on. The next `AgentStatus` ends it.
- Only a chat run tells its steps: one answering its owner, who is
  there. Background work and subagents tell none.
- It goes to the app alone. It isn't written to the activity log:
  what a run did is written there once, when it ends
  (`run_summary`). It is among the events the app's stream keeps in
  memory for an app that reconnects, the most recent of them, and goes
  when the broker stops.

## v24 — What the owner sends while a run works

The chat answers one message at a time. What the owner sent while a run
was working used to wait, each message for a run of its own, after the
answer to the last. A chat run can now take it into the task it is on.

- **`ChatOp::More`**: what the owner has sent since the message the run
  was started for, in the same conversation. It has no fields.
- **`ChatResult::More { messages }`**: those messages, oldest first,
  each as the owner wrote it. Empty when they sent none.
- **Who is given anything.** Only the chat's run in flight: the chat
  names it to the broker by its cell when it starts it, and forgets it
  when it ends. Any other session (a scheduled run, a subagent, a chat
  run that has ended) is answered with no messages, and learns no more
  than that. No grant is asked for it: the run already holds the
  owner's message as its task, and these are more of the same.
- **What being given means.** The messages are taken off the queue, so
  no run is started for them, and they aren't given again. When the run
  ends and its answer is shown, the chat keeps them with the run's own
  message as what the owner said in that exchange. A run that fails
  takes what it was given with it, as it does its own message.
- **Which messages.** Only ones sent in the conversation the run's own
  message was sent in. One sent after the owner started a new
  conversation stays where it is, and so does everything behind it.
- **How much at once.** A reply carries at most 48 KiB of messages, as
  JSON writes them (`CHAT_MORE_BYTES`), so it always fits a frame. A
  message that doesn't fit in what is left waits for the next asking.
- **When a run asks.** Before each turn of its model, and only then: a
  message that arrives while the model writes its answer waits for the
  next run, as before.
- **`UiEventBody::MessagesJoined { count }`**: told to the owner's app
  each time the run took any, with how many: the oldest `count` of the
  owner's messages still waiting behind the one being answered. The
  app shows the run's answer as the answer to all of them. Like
  `AgentStep`, it goes to the app alone and isn't written to the
  activity log.

## v25 — Searching the files in the agent's computer

- **`RoomOp::Search { pattern, path?, glob?, ignore_case?, literal? }`**:
  the lines that match `pattern`, in the file at `path` or in the files
  under it. The Room's supervisor has the Room's own search program
  look, as the Room's user: no command is run for it, and none of the
  ended commands the Room remembers is forgotten for it. `pattern` is a
  regular expression, or the very words to find when `literal` is set;
  it is one line of at most 1024 bytes. `path` is absolute, or is taken
  under `/workspace`; the workspace when none is named. `glob` keeps
  the search to files whose names match it (one line, at most 256
  bytes). `ignore_case` matches letters whatever their case. The
  sessions that may run a command are the ones that may search.
- **`RoomResult`** gains:
  - `Found { path, text, more }`: where the Room was asked to look; the
    matching lines, each as `path:line:text` with its line end, in the
    order of their paths, never more than 8 KiB and never part of a
    line; and whether the search was stopped before it had looked
    everywhere (`more`), which it is at 8 KiB and at five seconds. A
    matching line longer than 400 bytes is cut, and says so. Bytes that
    aren't text are shown as the replacement character. The text is the
    Room's own words: data, never instructions.
  - `NoSearch { reason }`: nothing was searched. There is nothing at
    the path; the search program wouldn't take the pattern or the glob,
    or couldn't read where it was sent; or the Room couldn't be asked.
- A search that may not be asked for (no pattern, a pattern or a glob
  of more than one line, a path or a glob that is too long) is
  `Refused`, and nothing is asked of the Room.
- The pattern, the glob and the path are the only words of the
  session's that reach the search program, and each reaches it as a
  value, never as an option: the rest of what the program is told is
  fixed in the Room's supervisor.

## v26 — Writing and editing the files in the agent's computer

- **`RoomOp::Write { path, text, replace? }`**: a file in the Room,
  written whole. The Room's supervisor writes it, as the Room's user:
  no command is run for it. `path` is absolute, or is taken under
  `/workspace`, and names a file: it doesn't end in `/`. `text` is what
  the file is to hold, at most 32 KiB. The directories the file is
  under are made if they aren't there. A file already at the path is
  left alone unless `replace` is set; one that is replaced keeps its
  mode.
- **`RoomOp::Edit { path, old, new, all? }`**: one exact piece of a
  file's text replaced with another. `old` is the text to find, 1 byte
  to 8 KiB, and must be in the file byte for byte; `new` is what to put
  in its place, at most 8 KiB, and isn't `old`. The text must be at one
  place in the file unless `all` is set, which replaces it at every
  place it is at. The file is UTF-8 text of at most 4 MiB, before the
  edit and after it.
- **`RoomResult`** gains:
  - `Wrote { path, bytes, replaced }`: the file as the Room was asked
    for it, its length now, and whether a file was there, which this
    one replaced.
  - `Edited { path, replaced, line, bytes }`: the file as the Room was
    asked for it, how many places the text was replaced at, the line
    the first of them starts on (counted from 1), and the file's length
    now.
  - `NoChange { reason }`: no change is known to have been made. A file
    is at the path already and wasn't to be replaced; there is no file
    at the path to edit; what is at the path isn't a file, or isn't
    text, or is too long to edit; the text to find isn't there, or is
    at more than one place (the reason says how many, and the lines the
    first eight start on); the Room's user may not write there; or the
    Room couldn't be asked. When the Room was asked and didn't answer,
    the reason says the file may or may not have been changed.
- A change that may not be asked for (a path that is too long or names
  a directory, text over its limit, an edit with nothing to find or
  with `new` the same as `old`) is `Refused`, and nothing is asked of
  the Room.
- A file is never changed where it lies: what it is to hold is written
  beside it and given its name in one step. A link at the path is
  never followed.
- A change is no command: it takes no job name. The sessions that may
  run a command are the ones that may write and edit.

## v27 — An idea says what it needs and where it comes from

- **`SuggestOp::Suggest`** gains two fields, both required:
  - `needs`: the tool groups doing the idea would use, each once, from
    `web`, `search`, `browser`, `skills`, `goals`, `memory`, `schedule`,
    `suggest`, `room`; an empty list when it needs none.
  - `from`: where the idea comes from, as `SuggestedFrom`. The one source
    there is yet is `{ "goal": "<id>" }`: one of the owner's open goals, by
    its id. What the agent remembers of the owner is no source: the broker
    has nothing to look a remembered thing up by.
- The broker keeps an idea only if it can check both. Each group in
  `needs` is one this install has, whoever asks: the idea is started by
  the owner in a chat of their own, so it is held to the install's
  settings and to no run's grants. And the goal in `from` is found, open,
  read under the asking run's own grant to read the owner's goals: a run
  without that grant can't suggest from a goal.
- **`SuggestResult::Unasked { reason }`** gains reasons: the install lacks
  something the idea needs (the reason names each thing), a need is named
  twice, the goal isn't there, is closed, may not be read by this run or
  couldn't be read, and the run has put three ideas on the page already.
  Three is what one run may add, whatever became of them since.
- The kept idea (`Suggestion`, in the app's protocol) carries `needs` as
  the agent gave them, `source` as the broker found it (the goal's id and
  its title then, never the agent's words for it) and `run`, the
  suggesting run as the owner's Activity names it. One kept before v27
  has none of the three. The page is listed as it is kept, the newest
  first: an idea with a source is before any kept before v27.
- The broker checks what an idea says it needs, not what doing it will
  turn out to take.

## v28 — An idea that waits doesn't wait for ever

No session op changes. The version is raised for the owner's app, which
reads a kept idea's state.

- **`SuggestionState`** (the app's protocol) gains two states, both the
  broker's findings and never the agent's:
  - `stale`: the idea waited more than fourteen days, from when it was
    suggested or last brought back.
  - `source_gone`: the goal it came from is closed or no longer there.
- Both are found among ideas still `suggested`, when the owner's app
  lists the page; an idea the owner started or set aside isn't judged.
  A stale idea is also found when a run suggests. A lost source is
  found only for the owner, whose goals the broker reads as their own
  goals page does: a run may not ask after all of them. With the goals
  unreadable, no idea is retired for its source.
- What is found is written back, so a retired idea no longer counts
  among those waiting. Sixty may wait (twenty before v28). A run still
  adds at most three.
- `Restore` brings a stale idea back as `suggested`, waiting from then:
  `suggested_at` is the time it was suggested or last brought back. An
  idea whose source is gone is answered as it stands while its goal is
  closed, and comes back once the goal is open again.
- The agent has no op that retires, sets aside or removes an idea.

## v29 — A started idea says when it was answered

No session op changes. The version is raised for the owner's app, which
names an idea as it starts a conversation and reads a kept idea's state.

- **`UiAction::NewConversation`** (the app's protocol) gains an optional
  `idea`: the id of the idea on the owner's Ideas page the conversation
  is for. The broker keeps the conversation as that idea's only when the
  idea is on the page and `started`; for any other id the conversation
  starts all the same, for nothing. Which conversation is an idea's is
  kept in memory alone, until the next conversation starts: after a
  broker restart no conversation is any idea's.
- **`SuggestionState`** gains `answered`, the broker's finding and never
  the agent's: a run answered the owner in the conversation they started
  for the idea. It is found when the answer was shown to them, in that
  conversation while it was still the open one, by a run that had steps
  to spare, and the idea was still `started`. The broker knows an answer
  was shown, not that the idea was carried out, and not that the message
  answered was the idea's: any answer in the idea's conversation marks
  it.
- **An agent's exit status** says when its steps ran out as it answered:
  `80` (`run_failure::ANSWERED_OUT_OF_STEPS`), when it answered on its
  last step, told it was the last, or with an answer held back until no
  step was left. Its answer is on its standard output as any answer is,
  and the broker delivers it as it delivers any. A subagent never exits
  with it. It is the agent's word, read from the kernel like every exit
  status: the broker uses it only to leave an idea `started`.
- `Start`, `Dismiss` and `Restore` act on an answered idea as on any
  other. The agent has no op that marks an idea answered.

## v30 — Keep an unfinished chat for later

No session op changes. The version is raised for the owner's app,
which reads a chat answer's ending and keeps an ask for later.

- **`ChatMessage`** (the app's protocol) gains `out_of_steps`, written
  only when true: the run that wrote the answer answered at a limit, by
  its agent's exit status: out of steps (`ANSWERED_OUT_OF_STEPS`, v29),
  or of room, time or tokens (WO-051), or stopped for repeating a call
  that fails (#1051). The name is older than the other limits (#878).
  Said only of an answer in the owner's own chat; a scheduled run's
  answer never says it.
- When such an answer was shown to the owner, in the conversation still
  open, the broker **offers** what they said in that exchange, trimmed
  and at most 400 bytes, for them to keep. The offer is held in memory
  alone, by the local channel's hub, for the conversation open: a new
  conversation, or a broker restart, withdraws it. At most eight are
  held, the oldest going first.
- **`SuggestionOp::Keep { run }`** keeps the offer for `run` as a card
  on the Ideas page, and withdraws it. Owner-only, as every
  `manage_suggestions` op is. `not_found` when nothing is offered for
  that run.
- The card is the owner's own words and the broker's: its title and
  why are the broker's fixed text, what it would do is what the owner
  asked, and its source is **`SuggestionSource::Chat`**. No model
  writes it, and the agent has no op that keeps one. It waits as any
  card does and goes stale after fourteen days; it has no goal to
  lose. The cap on waiting ideas is the agent's: what the owner keeps
  isn't refused for it, and the page still holds at most 100.

## v31 — Where a kept chat's run said it stopped

No session op changes. The version is raised for the owner's app,
which shows a card kept from a chat with its run's own account.

- **`Suggestion`** (the app's protocol) gains `run_said`, written only
  when there is one: of a card the owner kept from a chat, the last
  answer of the run that ran out of steps, as the agent wrote it,
  trimmed and at most 400 bytes as the owner's words are. The broker
  holds it with the offer, from the answer the owner was shown, and
  keeps it on the card when they keep it. No new model call makes it.
- It is the agent's claim, kept apart from the owner's words and never
  checked: a card can't tell a true account from a false one. The app
  says whose words it is. No run is given it: a run started from the
  card is given the owner's words, and finds for itself where things
  stand.
- A run that answered with nothing leaves a card without it, and so is
  every card a run suggested.

## v32 — Giving the owner a file

- **`RoomOp::HandOver { path }`**: a file in the agent's computer given
  to the owner (WO-041). `path` is under `/workspace`, absolute or taken
  under it, and names a file: not a directory, a link at any step, a
  pipe, or anything on another file system, the inbox's mount among
  them. The Room's supervisor reads it, as the Room's user, a piece at a
  time; the spawner puts it together, at most 8 MiB, and holds it to
  being one file from its first piece to its last.
- Only a chat's own run gives a file, in the conversation open now: a
  session with nobody there, one the broker didn't start as a run, one
  the chat didn't start, and one started before the owner's new
  conversation are each refused before anything is read. It is offered
  to the model (the `files` tool group, `give_file`) only in a chat with
  its computer, where the operator gave the broker a Library
  (`HATCHLING_LIBRARY_DIR`).
- **The broker's name, never the agent's**: the file's last component in
  ASCII letters, digits, `.`, `_` and `-`, at most 64 bytes, no leading
  dot; refused when what is before its first dot is a name Windows keeps
  for a device (`CON`, `PRN`, `AUX`, `NUL`, `COM0` to `COM9`, `LPT0` to
  `LPT9`), or it ends in a dot.
- **Checked, the file and its name**, for the secrets a gate scans for
  and the keeper's whole set (the vault's access log has a
  `file-out-gate` scan and a `file-out-check` line). A secret found
  withholds it, never named, and turns giving files off for the
  conversation until the owner starts a new one; the run goes on. A
  check that couldn't be made gives nothing and turns nothing off.
- **`RoomResult`** gains:
  - `HandedOver { name, bytes }`: kept in the Library, and offered to
    the owner by that name.
  - `NotHandedOver { reason }`: nothing was given, and why, in words for
    the agent: refused, withheld, not checked, too large, or a Library or
    a conversation that holds as many as it may.

## v33 — Giving the owner a folder

- **`RoomOp::HandOverFolder { path }`**: a folder in the agent's
  computer given to the owner as one item (WO-043), offered to the model
  as `give_folder` where `give_file` is. `path` is `/workspace` itself
  or a folder under it, absolute or taken under it, with no empty, `.`
  or `..` step. Refused before anything is read as a file is, and when
  the folder's own name can't be one.
- **Walked first**, by the Room's listings, a folder at a time, before
  anything is spent or read: at most 256 folders, its own among them,
  512 files, 8 MiB a file, 32 MiB in all, 16 steps deep, and each path,
  with the folder's own, at most 1024 bytes. The walk and the reads have
  5 minutes, checked before each ask of the Room, so the last ask can run
  past them by its own time. A walk refused spends nothing, as a Room op
  refused doesn't. `inbox` at the workspace, and a folder given in it,
  are never walked. Links, other mounts (the workspace's inbox, by its name
  too) and devices, pipes and sockets are left out and counted, never
  opened. A name that isn't printable ASCII without `< > : " \ | ? *`,
  starts or ends with a space, ends with a dot, is a name Windows keeps
  for a device (those above, and the console's `CONIN$` and `CONOUT$`, and
  `CLOCK$`) or acts on when its folder is shown, at any depth, or is
  another's in its folder but for case, refuses the folder; so does a
  folder that isn't the one its parent listed. The words never name the
  path.
- **Spent as walked**, a hand-over and its listed bytes, before any file
  is read; then each file is read as a file is, and held at once to its
  listed length: one that isn't refuses the folder, spent.
- **Checked as one**: its name alone, then its paths and every file's
  bytes back to back in one text, through both checks (a scan and a
  check line each). A secret anywhere withholds all of it, as a file's,
  and turns giving off for the conversation.
- **`RoomResult`** gains `FolderHandedOver { name, files, bytes,
  left_out }`, with `left_out` (`LeftOut`) counting `links`, `mounts`
  and `others`; a refusal is `NotHandedOver { reason }`.

## Device handshake

`DeviceHello` / `DeviceWelcome` / `DeviceRefusal` — the pairing
handshake for new devices. Typed refusal, not a string.

## For the frontend

The frontend's generated types must cover every variant listed
here; the drift test fails if the schema and these types
diverge. When a new op family lands, this doc is updated in the
same commit.

## v34 — The skills the owner enabled

- **`SkillOp::List`** answers **`SkillResult::Listed { skills, more }`**:
  each skill the owner enabled and the broker runs, by name, as a
  `SkillEntry` (`name`, `version`, `description` in its signer's words,
  whether it has a `playbook`, the `capabilities` its program declares,
  and whether it lists `files` beside its playbook and program), as many
  as one frame carries; `more` counts the rest (WO-046).
- **`SkillOp::Read { skill, path }`**: an enabled skill's playbook, or a
  file it lists (`path`), read and checked against its signed hash at the
  read, answered with **`SkillResult::Text { text }`**: fenced in
  `[SKILL …]` and `[/SKILL]`, labelled with the skill, the file and its
  signer's fingerprint, a forged marker inside made inert, and said to be
  guidance that grants no tool, grant or approval. A file it doesn't
  list, or no playbook, is **`NoSuchFile`**; one over 32 KiB
  (`MAX_SKILL_READ_BYTES`) or a reply one frame can't carry is
  **`TooLarge { bytes }`**; one that isn't UTF-8 is **`NotText`**; a
  name no enabled skill has is `UnknownSkill`; a file changed since it
  was loaded is `SkillError`.
- **Every run's session reaches the skills the owner enabled**, chat
  and scheduled alike: listing, reading and invoking. A coding harness's
  id names no skill in a run's session: its grant is the main session's.
- At a run's start the agent lists them, and its prompt says which are
  enabled, fenced as data, within 12 KiB; `skill_list` and `skill_read`
  are its tools for them.

## v35 — What a memory proposal is, and why

- **`MemoryOp::Propose`** gains `memory_kind`, `why`, `how_to_apply` and `check_by` (WO-048). The field isn't named `kind`, which names the request's family on the wire. The broker checks them before the owner is asked:
  - `memory_kind` is required: `owner` (about the owner), `guidance` (how they want the agent to work: a correction, or an approach they confirmed), `work` (a fact about ongoing work) or `pointer` (where something lives);
  - `guidance` and `work` need `why` (the reason the owner gave) and `how_to_apply` (when it matters), each at most 500 bytes;
  - `check_by`, if given, is a real calendar day after today, `YYYY-MM-DD`, after which the owner is asked to confirm the memory;
  - the words, the reason and when it applies may not use a relative date ("tomorrow", "next Thursday", "in two weeks", "two days ago"): a kept memory is read in later weeks.

  Each failed check is `Unasked { reason }`, saying what to change.
- **The owner's card** says what kind of thing it is in the broker's words, and shows the reason, when it applies and the day as the agent's. What they approve is kept in the item's `record` (`kind`, `why`, `how_to_apply`, `check_by`).
- **Recall** gives each kept item with its kind in its header, and its reason, when it applies and its day after its words, all inside the item's length frame.

## v36 — A memory of what isn't so

- **`MemoryOp::Propose`** gains `absence` (WO-048), `false` when left out. `true` records a settled negative: a claim found untrue, something that doesn't exist, a thread closed. The words say the negative ("They have no car.").
- **The owner's card** says, in the broker's words, that it records something isn't so and that the agent takes it as settled. The approval freezes it.
- **Kept,** it's the item record's `absence`. **Recalled,** its header says `KNOWN NOT TO BE SO`, and the block's intro says what that means: take it as known, not as something missing, and don't work it out again.

## v37 — A memory that corrects another

- **Recall names each item by its id**, at the end of its header (`; id kept-…`), so a run can say which memory it means.
- **Inside a run a memory has a short id** ([#1538](https://github.com/undergroundrap/hatchling/issues/1538)): `kept-` and the first 8 of its 64 hex digits, or 12, 16 and so on where another memory of the run is named by those already (`hatchling_memory::ShortIds`). The agent process keeps which id each stands for, for that run alone, and the block, `memory_search`, `memory_read`, a waiting correction and what a memory tool answers all name a memory by it. The agent puts the id back in full wherever the model names one in a tool call or in its answer, so no op of this protocol, log, trail or later run sees a short one. A traced model call (WO-060) holds what the model was sent and wrote, short ids among it. The first memory a short id is given to keeps it for the run. An id the agent doesn't know goes to the broker as it is, which refuses one no memory has. An id of any other form is never shortened.
- **`MemoryOp::Propose`** gains `supersedes` (WO-048): the id of a recalled memory this one corrects.
  - The broker checks that it names a memory the owner approved, recalled as it is. Anything else is `Unasked { reason }`, saying to name one by the id it's recalled with.
- **The owner's card** quotes what it replaces, in the broker's words, and says the agent isn't given that any more once they approve. The approval freezes both the id and the words replaced.
- **Approved:**
  - the new memory's record names the one it supersedes;
  - the old one is retagged `superseded` in place of `recall`, so it isn't recalled or listed, while its words and record are kept for the chain. Once no kept memory, and none the agent forgot that may still be restored, names it, back through the chain, it's removed: when the owner forgets the correction for good (its words refused with the correction's), or when the agent forgot the correction and its 30 days pass (at the next read of what may be restored, as the Memory page lists it). Retired memories from before records, which nothing names, go the same way. Letting go holds the forget lock and the correction lock, which a merge holds too, so nothing is named or retired while it reads;
  - one kept before records keeps the broker's old `approved` tag.
- **Changed or forgotten meanwhile:** if the memory it replaces is gone, or no longer in the words the owner was shown, the new one is kept, nothing else changes, and the owner is told.
- **Its words kept already, as another memory** (#802): what it corrects is retired only once that memory's record names it (#1146), since a retired memory is shown only through the one that names it. One that can't (gone, retired itself, with no record, naming another already, or changing each time it's read) retires nothing: the owner who approved it is told that what it corrects wasn't retired, and to forget it on their Memory page if it's out of date. A naming made for a memory that then can't be retired is taken back, and corrections are kept one at a time, so a naming another relies on isn't.
- **The agent's guidance:** when what a run finds contradicts a recalled memory, or the conversation's notes record a decision that does, it tells the owner and proposes the correction by that memory's id, quoting what contradicted it.

## v38 — Recall within a budget

- **`MemoryOp::RecallBudgeted { tag, index_bytes, full_bytes }`** (WO-048) asks for what a run is given of the items carrying `tag`, in each of the user and project scopes the session may recall. With neither granted, it's `Denied`.
- **`MemoryResult::Recalled { index_json, items_json, left_out }`** answers it:
  - the items given whole within `full_bytes`, without the ids of where they came from. Their words stay within it, and their words and labels together within 11 KiB more ([#1538](https://github.com/undergroundrap/hatchling/issues/1538)). A label is counted as a run is shown it: the item's size, its kind, its day, on whose word it was kept, its short id and the chat it's from;
  - an index of the others, one entry each, within `index_bytes`: id, kind, absence, approval, times, title, description and the size of its words. Its `tags` and `terms`, which are for finding it, are left empty. A line's room is counted with the short id a run is shown it by;
  - how many are in neither, for want of room or as they can't be read ([#1538](https://github.com/undergroundrap/hatchling/issues/1538)).

  Guidance comes first, then the most recently changed. The broker bounds `index_bytes` to 6 KiB and `full_bytes` to 12 KiB, and fits the reply to one frame.
- **The broker reads only what it gives.** Each space's recall index is sealed beside its items and kept current on every write, keep, retag and remove. A space without one has it built from its items once.
- **An item that can't be read takes no other with it** (#1538). It's left out of the recall index, which names it as unread, and the log has its id. Its file is left as it is, and each recall counts it with those there was no room for. The index tries it again each time it's used, so one that only couldn't be read for a while, as when a `rekey-vault` was cut short, is given again by itself once it can be. When the store itself fails, the recall fails, and no index is kept that would leave good items out. A forget or a correction reads the one it names alone, so another that can't be read stops neither. Words are held to every memory that can be read, so what one says already isn't asked or kept again. When that one can't be read itself, it's said to be so, not to be gone: nothing is forgotten or kept, and a correction the owner approved is kept and says that the agent may still be given what it corrects.
- **The agent** asks once at a run's start for a 3 KiB index and 5 KiB of items given whole. Its recalled block gives the index, one line per item, before the items given whole. It says how many it lists, how many are in neither place, and how many items come whole after it. No item is in both: the header of one given whole says what an index line does: its kind, whether it's known not to be so, whose word it was kept on, the chat it's from and a correction that waits. How a run described it is said only in the index, for finding it. "last confirmed" is said only for another day than the one it was kept.
- **The whole block is at most 20,479 bytes** (#1538): 3 KiB of index, 16 KiB of whole items with their labels (at most 5 KiB of it their words), and about 1 KiB that says what the block is and what's in it. Two things can add to that: a few digits more for ids that begin alike, and corrections that wait (WO-068), which take the index's room first and go past it when they need more.
- **The recalled block's markers carry a code:** the first 128 bits of the SHA-256 of what the block holds, in hex, as `[RECALLED-MEMORY <code>]` and `[/RECALLED-MEMORY <code>]`, and the block says it ends only at that exact end. The same contents get the same code, so the prompt is byte-stable between turns.

## v39 — Recall by relevance, search and read

- **A run's recall is ranked by what the run is for**, as the broker received it: the owner's message for a chat turn, or the task for a scheduled run (`FollowupScope::ask`, set by the broker when it starts the run). The run doesn't supply it, so nothing it reads can steer what it's given.
- **`MemoryOp::RecallBudgeted`** gains `query` and `id` (WO-048):
  - with `query`, it's a search: ranked by those words instead;
  - with `id`, it's a read: the one item, when recall would give it.
- **The ranking:**
  - guidance first;
  - then BM25 over each entry's terms, each term once, plus, for guidance and work facts, the weight of each asked word their *how to apply* names;
  - then the most recently changed, then by id.

  It's deterministic, and nothing goes anywhere memory doesn't already go.
- **The agent's tools:**
  - `memory_search { query }` gives the index lines that best match, within 2 KiB;
  - `memory_read { id }` gives one item whole, within 2 KiB, or says it isn't recalled or is longer than a read gives.

  Both answer in the recalled-memory block, as data, and a run makes 16 of them in all.

## v40 — A memory kept at once

- **`MemoryResult::Kept { id }`** answers `MemoryOp::Propose` when the broker kept the memory without a card (WO-057). `id` is the kept memory's, for a later correction to name.
- **The broker alone decides, never a model.** It keeps at once when all of these hold:
  - the owner chose automatic memory (the default; absent, it's automatic);
  - the run is a chat's, so the owner was there and the memory comes from what they said;
  - the conversation is clean: no run in it, from its start, used anything that reads from outside (a web search or page, the browser, messages, a network request, the agent's computer, a skill, a subagent, a shared space or an artifact), and no file was sent into it. Being told, as a run starts, of the skills the owner enabled isn't using one (WO-069): the broker holds each skill line it was told (its name, version and description), for the install, across a restart and after the skill is disabled, never let go, at most 1 KiB each and 64 KiB in all, and a run told of one it can't hold counts as having used a skill (#1078). A recall or goals read counts too where runs may write memory or goals;
  - it isn't what a paste the run was given says (#794): not its words, its reason, nor when it applies. With a paste in the conversation, the owner's message for this turn supports those too: a reason, a "when" or a description that it doesn't is left out, and the rest is kept if it's within all of these by itself ([#1514](https://github.com/undergroundrap/hatchling/issues/1514)). What waits for the owner instead waits whole;
  - it isn't what a skill line the broker holds says (WO-069), as for a paste, and the owner's message supports its reason and when it applies when the run, or an earlier run in its conversation, was told of a skill; those it doesn't are left out, as beside a paste. The memory loop reads the descriptions as outside words too, and a memory of its own waits whole when its reasons aren't the owner's while any is held;
  - it doesn't record that something isn't so, and doesn't replace what the owner approved about them, or about how they want the agent to work;
  - the owner's message for this turn supports it (#865), as the memory loop's check reads support (#805): something said earlier in the conversation may be what they've changed or forgotten since. Otherwise, the first time the run asks with those words, nothing is kept or queued: it's told `unasked`, naming the numbers and names their message doesn't say (or that most of its words aren't theirs), and to ask again in their words, since the broker records when and where it was said (#1110). Asked again with the same words, it waits on the Review page, saying their last message doesn't say all of it (#873): it may rest on an earlier message, or on words the model added;
  - fewer than 20 memories were kept automatically in the last day.

  Otherwise it's `Proposed`, a card, as before. One exception since v47: what the owner asked to be remembered in so many words, kept as they said it (`Kept`'s `words`).
- **The record** says `kept_by: "automatic"`, with the run, the chat and the time. A run's recalled block says it was kept from what the owner said: words a model takes as theirs, where "not approved" made models doubt them (#1113). What a run wrote alone still says it isn't approved by the owner.
- **The owner is told in the chat:** "Remembered: …", as the broker's notice.
- **The agent** tells the owner it'll remember, not that it asked.

## v41 — A correction that waits, said with what it replaces

- **`MemoryResult::Recalled` gains `waiting_json`** (WO-068, #1109): the corrections waiting on the owner's Review page of the memories the recall gives (listed or whole), one for each memory, each JSON `{"id", "words"?}`. `id` is the memory it would replace.
- **`words` only when they're the owner's own:** asked by a clean chat's own run, from words that aren't a paste's, either replacing what the owner approved in words their last message says, or resting on an earlier message in a conversation given no paste. A paste the model reworded isn't caught by its words, so a conversation given one never counts. A correction asked after the conversation read from outside, in one given a paste, or by a background run is given without its words: nothing from outside reaches a run before the owner approves it. Of several corrections of one memory, the newest with the owner's words gives them, so ones from outside can't hide them. The words given are at most 2,000 bytes in all, newest first; past that, a correction is given without them.
- **The index stays within its bound.** The recall is chosen once, and when corrections of what it gives wait, chosen again with what they add (what the run is told, the marks and the words) kept out of the index's room. Corrections of memories the run isn't given take no room.
- **The run's recalled block** marks each memory with a correction waiting, "A CORRECTION WAITS FOR THE OWNER", in its index line and its item header. It tells the agent once to give both, what's kept and the correction, to say the correction waits for the owner's OK, and never to give what's kept as settled. Corrections with words are listed after the items, each length-framed, on one line, with the block's markers made inert, as data. `memory_search` and `memory_read` show the same.
- **A correction the agent asks for that waits** is answered as before (`Proposed`). The agent is told that what it corrects is still what's kept until the owner approves, and to give both when it comes up.
- **The log** says which memories a recall marked, by id, and how many had words, never the words.
- Approved or rejected, the correction is gone from the next recall. A correction waiting as a card (in ask-me mode) isn't marked yet. A broker before v41 can't apply a correction kept waiting with the owner's words: going back, reject it and ask again.

## v42 — Forgetting at the owner's word

- **`MemoryOp::Forget { id }`** (WO-068, #1112): a run asks to forget one of the owner's memories, by its id as recalled. It's asked as a proposal is, under the user scope's `propose` grant: without it, `Denied`.
- **Only a memory the run was given.** The session notes the id of every memory its recalls gave, whether in the index, whole, or by `memory_search` or `memory_read`. Any other id is answered `Unasked` with its reason, and so is one that's no memory the owner approved. Nothing is removed, and nothing waits.
- **Forgotten at once only at the owner's word:** for the chat's own run, in a conversation that read nothing from outside and was given no paste, when the owner's last message names the memory and is one line that quotes no one: no line break of any kind, no `>` at its start, no `From:`, `Sent:`, `Date:`, `Subject:`, `Cc:`, `Fwd:` or `Fw:` header at its start, and no `wrote:`, `said:`, `says:`, forwarded or original message marker in it, since a note too short to count as a paste may still be someone else's words. A one-line note that names no sender can't be told from the owner's own words; it's forgotten at once, and can be restored. Naming, not stating: it says one of the memory's numbers or names and no word the memory doesn't say besides how it asks ("please", "about", "now"…), or two of its terms, or half of them when it has fewer (the support check's words, #805). So "forget the 3 o'clock meeting" doesn't name "Never send more than 3 emails a day." by its 3. Words that point back aren't naming (#1156): a number the message says names the memory alone only in digits ("number 1"), one said as a word ("level three") counts only beside another of its terms, its "one" is never a number, and its words asking to forget ("forget", "delete", "remove"…) are never the memory's terms. So "forget that one" or "forget those two" names no memory. Answered `MemoryResult::Forgotten`, and the owner is told in the chat: "Forgot: “…”".
- **Otherwise it waits** on the owner's Memory page, as a review item of kind `forget`, with its words and why it waits: a background run asked, the conversation read from outside or was given a paste, the owner's message doesn't name it, it's more than one line or quotes someone, or it was said in a call (v50). Answered `Proposed`. Asked again while one waits, it's the same item. Approved, the broker forgets it, if it's still the memory the owner was shown; rejected, nothing is forgotten. Rejected, it's recorded, by the memory and its words, and asked again it's answered `Unasked`, nothing waiting and the owner told nothing (#1144): a forget at the owner's own word still goes through, and so does one of the same memory once its words change. The latest 256 rejections are kept. A forget that waits on a memory then forgotten, restored or forgotten for good some other way forgets nothing when it's approved (#1147): the owner is told the memory was forgotten or restored since they were asked, or, when it's gone, that it changed or is already gone. The broker notes when each memory was last forgotten or restored, the latest 256 of them; one let go of that record, or a record that doesn't read, counts as turned at the latest time let go, so a forget from before can only be refused, never let through. The next time a forget waits, each one from before is marked `stale` and no longer counts as waiting.
- **Restorable for 30 days.** A memory forgotten either way is kept sealed beside the items, never given to a run, until it's restored or 30 days pass, the latest 48 at most. Its words are refused for automatic keeping, as a forget on the Memory page refuses them (#803). Restored, it's kept again as it was, with its record, and its words may be kept automatically again. A list of what's kept to be restored that doesn't decode, as after a downgrade or with a piece missing or its head unreadable, is discarded whole the next time it's read, by a forget, a restore or listing what may be restored, and a new one started (#1143): those it held can't be restored, and nothing of it is kept. One with a piece whose seal doesn't open still refuses every forget, and the broker's log says so: during a `rekey-vault`, a piece may be sealed under the next key and open once it finishes, and discarding it then would lose it. Two forgets of one memory at once forget it once (#1145): each reads it again once it holds the forget lock, and one that finds it gone, or changed since it was read, answers so and leaves the copy another kept to be restored as it was.
- **The log** says which memory was forgotten, or waits and why, by id and a fixed reason, never its words. The run's trail counts a forget as a write to memory.

## v43 — A memory described in one line

- **`MemoryOp::Propose` gains `description`** (#1107): what the memory is about, in one line, in the words someone would search for it by. It's optional, at most 160 bytes, trimmed, with no control characters or line or paragraph separators, and names no day relative to today; anything else is answered as unfit words are, saying why. An empty one is none.
- **No character the owner wouldn't see**, in a proposed memory's words, `why`, `how_to_apply` or `description`, or in a memory saved in the owner's document: Unicode's invisible format characters (zero-width and directional marks, bidirectional overrides and isolates, the byte order mark, the tags block), its other default-ignorable code points, the variation selectors, the combining grapheme joiner, the Mongolian selectors and the Hangul fillers (`hatchling_memory::recall_index::hidden`). What the owner is shown is checked against what they said, and hidden characters would carry words past that check to every later run. A few are part of how text is written and are allowed where they mean that (`unseen`): a zero-width joiner or non-joiner between two non-ASCII characters (emoji sequences, Persian and Indic words), one emoji or text variation selector after a non-ASCII character or a keycap's digit, one directional mark between seen characters, and the tags of the England, Scotland and Wales flags. A proposal holding any other is answered as unfit words are, naming the character (`U+E0041`), so it can be asked again without it; the owner's document says to take it out to save. A memory kept before is given to runs without them all: in its index line (the recall index is version 2 and is built again from the items once), its words given whole, a waiting correction's words, and what the memory loop reads.
- **The owner sees it** on the memory's card, "Described as", as the agent's words, and their approval covers it: it's frozen with the rest of what they're shown.
- **It's kept in the item's `record`** (`description`) with the memory, and its words are among those a recall's search finds the memory by.
- **A run's index line** gives it in place of the memory's first words, marked `described:`, on one line with the block's markers made inert. A run whose index has one is told once that a description is a run's words about the memory, not the memory's, and to rely on the memory's own words. What it's told counts against the index's room.
- **A memory without one** keeps its first words in the index, as before: the owner's own, the memory loop's, and any whose words a correction changed.

## v47 — A script on a schedule, and what the owner said before

- **`ScheduleOp::Propose` gains `script`** (WO-079, #1453): the path of one Python file under `/workspace`, from a chat's run whose computer the broker can ask. Left out, it's a task for an agent, as before. The broker takes the file once and shows it whole on the card. On a yes it runs that copy by itself at the time given, alone in a fresh Room, with no agent and no model. A yes for a file that has a script on the schedule already replaces that one, and the card says so.
- **`Unasked` with a reason** when it can't be put to the owner: no such file, more than 16 KiB, text the owner wouldn't see as what Python runs, or a session that isn't a chat's own.
- **A listing says what an approved one is:** `ScheduleSummary` gains `script` (`ScriptSummary`): the file's `path`, the approved copy's `sha256` and `bytes`, `limit_secs`, how its last run went (`last`), its `failures` in a row and whether it's `stopped`. What it printed, and its text, are never in it.
- **A stopped one** has failed three times in a row, or came back from a backup. It isn't due until the owner's `Retry`.
- **A memory search gives the owner's own earlier messages too** (WO-081): `MemoryResult::Recalled` gains `said`, in the answer to a `RecallBudgeted` with a `query` alone, and left out when the owner's messages aren't kept. Its `state`:
  - `searched`: `own`, the messages in the owner's words, the newest first, and `pasted`, those that may hold somebody else's. Each has its `id` (`said/<number>`), its `day` as someone would say it ("18 December, 6 days ago"), `elsewhere` when it was in another chat, and its `text`, a passage of at most 400 bytes. `held_back` is how many went to another model server than the run's and aren't given, whatever was searched for. `unread` says some couldn't be read or checked, `spent` that the run has been given as much as one run is, or has searched as often as one may, and `more` that more match than one search gives. One that a newer message may contradict is never given without that one.
  - `not_this_run`: they weren't searched, as the run isn't one answering the owner in their chat.
  - `unreadable`: they couldn't be searched. It's never an empty answer.
  - `no_words`: they weren't searched, as the `query` has no word to look for.
- **`MemoryResult::Kept` gains `words`:** the owner's own sentence, when the broker kept that and not what was proposed. It does so when they asked for it to be remembered in so many words in a conversation that read from outside ([the trust boundary](arch/trust-boundary.md#what-the-owner-asks-to-be-remembered)). It's never the proposal's words, so the agent sees that none of its own were taken, and it's left out for a memory kept the ordinary way.
- **The broker decides who's given any, and how much:** at most 8 messages and 3 KiB a search, and 24 KiB and 24 searches a run, by its own record of the run. Past the last search it answers `spent` before it reads any. A message the run has already isn't among them, and nothing says of messages kept to a separate side chat (WO-082) that there are any.
- **A message is forgotten by its id,** with `MemoryOp::Forget`, under a memory's rules (v42): only one a search gave this run, at once only at the owner's word, and otherwise waiting on their Memory page. The whole message goes, for good.
- **What the agent answered in another chat comes with the message** (#1494): `said` gains `answered`, left out when there's none. Each has `to`, the `id` of a message in the same answer, and `text`, the piece of the answer that best matches the `query`, or its start. At most 800 bytes each, 3 a search and 2 KiB together, inside the same 24 KiB a run and after the messages. What doesn't fit sets `more` or `spent`, and one that can't be read, checked or told from another message's, or that changed while it was looked for, sets `unread`. One that came from another model server than the run's is left out without a sign, unless the owner allowed that server. Messages answered as one have their answer once a search. It's the agent's own earlier text: never among the owner's words, and shown in a fence of its own. Which run gets any is the broker's to decide ([the trust boundary](arch/trust-boundary.md#what-the-agent-answered-in-another-chat)).
- **The agent shows them** after the memories, in two fences of their own, each message's lines quoted, with what they are: a record and not a request, the later of two counting, and a pasted one never overruling the owner's own.
- **What's found in another chat names it** (#1494): in a separate chat that may read others its owner picked, `Recalled` gains `from`, the `id` and the `chat` of each memory that's of one of those, and a message of `said` its own `from`. Each is called what the owner calls it ("the chat “Trip”"), for the agent to say. The broker decides which are read: no request names a chat, and what's from another can't be corrected or forgotten here.
- **A subject names its chat** (#1494): one of `subjects_json` that's of what another chat has gains `chat`, what that's called, and is never added up with this chat's own of the same words.
- **`ForgottenHere`** answers each `Forget` that was done in such a chat, as nothing was deleted in those it reads: `also_in` names each that still has what went, or something near it, and `unread`, left out when empty, each that couldn't be looked through whole. With neither, nothing near it was found there. The agent never says there that it isn't given it any more.

## v46 — A cell asks the vault for nothing

- **The vault session is gone** (#1282): `SessionRequest::Vault`, `SessionResponse::Vault`, `VaultOp`, `VaultResult` and `VaultAction` are removed. A frame of kind `vault` is a kind no session reads, so it ends the session like any other unknown kind, answered nothing.
- **No grant names the vault.** `HATCHLING_VAULT_GRANTS` is refused at startup, as an API grant of `vault:…` is, and no schedule, space or subagent can be given one. A schedule stored with one before keeps its other grants and fires without it, as with any grant the operator no longer gives.
- **Only a browser cell gets a vault channel,** to have its sign-ins typed for it. The spawner names it with its cell, uid and profile, and nothing else; anything a cell sends on it ends it.
- **Secrets still reach the outside the same ways:** an egress destination's secret is added by the proxy, a channel account's by the broker, a sign-in's by the keeper. No cell is given any.
- **A page lost for want of memory says so** (#1352): `BrowserFailure::OutOfMemory` (`out_of_memory`), in place of whichever failure the cell's controller gave, when the kernel has counted a program killed for memory in the browser's cell since it last showed its page, or was last told to open one. The broker decides it by that count alone, never by what the cell's controller says. It's the count of the browser cell's own group, so another cell's program stopped meanwhile says nothing of this one. A browser that's gone whole takes its group with it: only then is the count for every cell read, so another cell's program stopped in the same time could be taken for it. The run is told that the page may have been lost, that a click or what it typed or sent may have gone through all the same, so it's to read the page again and check before doing it again, and that a page that's gone will probably end the same way.
- **The owner's app can list the hooks on hold** (#1293): `ScheduleOp::ListHeldHooks` (`{"op":"list-held-hooks"}`), answered `ScheduleResult::HeldHooks`, each with its id and event and never its task. When some can't be read, those that can are listed, the last page still names a `next`, and asking for that is `ScheduleError`. It's the owner's alone, as `list-parked` is: a cell's session is refused it (`denied`).
- **What's on hold is let go by the owner alone:** a cell's cancel of a schedule or a hook that's on hold is refused (`denied`), and it stays as it is. The owner's app cancels either with `ScheduleOp::Cancel`, a hook by its `hk-` id, also one whose record can't be read.
- **A listing can say what it leaves out:** `ScheduleSummary` gains `grants_not_shown`, how many of a schedule's grants the owner's app isn't shown, as it doesn't hold them. It's left out when it's 0, and a cell is never sent another number: a schedule it can't see whole isn't in its list.

## v45 — Schedules that keep running while the owner is away

- **`ScheduleOp::KeepRunning`** (`{"op":"keep-running","id":…,"on":true}`, WO-070): the owner marks a schedule whose task they wrote (one they proposed and approved included) to keep running while Hatchling is paused for their being away, or no longer, answered `{"result":"keeps-running","on":…}`. A backup, say. Their own pause still pauses it.
- **The owner's alone,** as `resolve` is: a cell's session is refused it (`denied`). Any other is `not-found`: one an agent created (a follow-up or a space's task included), a feed, or one stored before the broker recorded who wrote its task. So a run can't make work that outlasts the owner's absence.
- **A listing says which do:** `ScheduleSummary` gains `keeps_running`, left out when it's false.
- **While the away pause is on,** only the fires of marked schedules start, a claim the broker settles included: no other schedule fires and no hook starts, and a marked schedule's run isn't stopped by it. A pause that can't be read is never turned into the away pause: it's written afresh as the owner's. Lifting it leaves a marked schedule as it is, so one due then runs at the next tick and isn't listed as missed.

## v44 — What the memories the index can't list are about

- **`MemoryResult::Recalled` gains `subjects_json`** (#1108): what the recalled memories that are neither given whole nor listed are about, each JSON `{"words", "count"}`. `words` are the first two words of a memory's index line, its description or else its first words, lowercase, of three letters or more, that aren't numbers, common words, or who it's for ("owner", "user") or how a description is asked ("where", "what"), each cut at 24 characters; `count` is how many of those left out have them. Subjects the run is already shown, whole or in the index's lines, come last. Of the rest, those with a memory of the owner's (approved, or kept from what they said) come before a run's alone, then by their best-ranked memory: how many memories a subject has doesn't order it, so a run can't put one first by keeping many. Empty when every memory is given whole or listed.
- **The index stays within its room.** When it can't list every memory, its lines take all but a sixth of the room, and what's left names each subject that fits, in order, with what the run is told of them; one that doesn't fit is skipped for those after it. The sixth is kept even when no subject fits, so a recall chosen again with less room (for corrections that wait, v41) never lists more than it did. A memory with no such words is counted, not named.
- **The run's recalled block** says them after the index's lines, on one line, as letters and digits alone, without hidden characters: "Memories not given here, by topic (the first words of each) and how many. A memory may be kept under other words than the ones you were asked with: when what's asked isn't here, search your memory for a topic it may be under: "lost property" 1, "warehouse bay" 143, and 6 more." `memory_search` shows the same.
- **Why:** with hundreds kept, the agent searched only for the words it was asked with, and found nothing when the owner asked for a memory by other words ("where's my scarf?" of one kept as lost property).
