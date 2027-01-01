# Activity-monitor event contract

**Status:** v0.1 — subagent lifecycle events only.
Other event families (tool calls, memory, browser, rail decisions)
will extend this contract; they are out of scope for v0.1.

**Authority:** this doc is the pinned interface between backend
emitters and the activity feed. The frontend's
`frontend/src/protocol/models.ts` (`ActivityLane`, `ActivityRow`)
is the consumer. Backend events defined here must carry enough
information for the frontend to derive rows and lanes without
inventing semantics.

## Conventions

- Every event carries `event_id` (unique), `ts` (RFC 3339), and
  `run_id` (the parent run owning the activity thread).
- `work_id` identifies the unit of work a row represents. A
  subagent's whole execution is one `work_id`; its lane is the
  subagent's lane.
- Times are strings; durations are derived, not emitted.

## Subagent lifecycle events 

### `subagent_spawned`

Emitted when the broker admits a child.

| Field | Type | Notes |
|---|---|---|
| `child_id` | string | The subagent's run/cell id. Becomes the lane id. |
| `parent_run_id` | string | |
| `task_brief_hash` | string (hex, SHA-256) | Hash of the exact brief bytes. The broker logs this alongside the result ( redaction-bypass trap): a parent smuggling data through the brief leaves an auditable trail. |
| `budget_steps` | u64 | Steps allocated. Allocation is spend: unspent budget is NOT refunded ( budget-laundering trap). |
| `capabilities` | string[] | The narrowed grant list actually given. |
| `depth` | u8 | Nesting depth of the child (v0.1: always 1). |

Frontend mapping: new `ActivityLane` (`id` = `child_id`,
`parentId` = parent run id), first `ActivityRow` with
`phase: 'dispatch'`, `status` pending.

### `subagent_progress`

Emitted for observable child milestones (tool batches, phase
changes). Best-effort; a child may emit zero progress events.

| Field | Type | Notes |
|---|---|---|
| `child_id` | string | |
| `note` | string | Human-readable milestone. Already redacted per the parent's policy — never raw tool output. |
| `steps_spent` | u64 | Cumulative. |

Frontend mapping: updates the lane's pending step
(`RunningActivityStep.report`).

### `subagent_finished`

Emitted when the child returns normally.

| Field | Type | Notes |
|---|---|---|
| `child_id` | string | |
| `result_hash` | string (hex, SHA-256) | Hash of the result envelope bytes, logged next to `task_brief_hash` from `subagent_spawned`. |
| `steps_spent` | u64 | Final. `<= budget_steps`. |
| `verdict` | 'ok' \| 'partial' | Whether the child completed its brief. |

Frontend mapping: `ActivityRow` with `phase: 'finish'`,
`status` = verdict mapped to `Verdict`.

### `subagent_killed`

Emitted when the parent kills a child.

| Field | Type | Notes |
|---|---|---|
| `child_id` | string | |
| `reason` | string | Parent-supplied reason. |
| `partial_result_hash` | string \| null | Hash of the child's partial result **when one exists**. A kill is observable and a killed child's last words survive it ( kill-as-weapon trap). Null only if the child produced nothing. |
| `steps_spent` | u64 | |

Frontend mapping: `ActivityRow` with `phase: 'finish'`,
`status: 'interrupted'`, report notes the kill and whether a
partial result survived.

### `subagent_failed`

Emitted when a child dies or times out on its own.

| Field | Type | Notes |
|---|---|---|
| `child_id` | string | |
| `failure` | 'timeout' \| 'cell_failed' \| 'budget_exhausted' | Typed. Never a bare string. |
| `detail` | string | Redacted detail. |
| `steps_spent` | u64 | |

The parent continues; the failure becomes the child's typed
result. Frontend mapping: `ActivityRow` with `phase: 'finish'`,
`status: 'failed'`.

## Non-goals for v0.1

- Child-to-child communication events (no such channel exists).
- Cross-run subagent identity (a child lives for one parent run).
- Depth > 1 events (the depth-1 bound is structural; the
 "raising the depth" threat note lives in ).

## Local API events 

### `api_call`

Emitted for every call the local API serves or refuses, on the
broker's activity bus. The API audit record and this event are
the same data; the event is what the stream and the activity
feed consume.

| Field | Type | Notes |
|---|---|---|
| `caller` | string | How the caller was identified (peer uid, or token subject). |
| `capabilities` | string[] | The grant labels the caller holds for this call. |
| `request` | string | The request's kind (e.g. `schedule_create`, `message`). Never the request's content. |
| `outcome` | 'served' \| 'refused' | Whether the API served the call or refused it. |

Frontend mapping: `ActivityRow` with `phase: 'api_call'`,
`status` = `served` mapped to `Verdict.ok`, `refused` mapped
to `Verdict.failed`. API calls render as their own thread in
the activity feed.

## Harness events 

### `harness_run`

Emitted for every harness run the broker starts, on the
broker's activity bus. The run id is the harness name.

| Field | Type | Notes |
|---|---|---|
| `harness` | string | `claude-code` or `codex-cli`. Becomes the lane id. |
| `binary_sha256` | string (hex, SHA-256) | Hash of the harness binary that ran. |
| `brief_sha256` | string (hex, SHA-256) | Hash of the brief bytes. |
| `outcome` | 'done' \| 'needs_clarification' \| 'failed' \| 'timed_out' \| 'refused' | How the run ended. |
| `files_changed` | u32 | Number of files in the patch. |

Frontend mapping: `ActivityRow` with `phase: 'harness_run'`,
`status` = `done` mapped to `Verdict.ok`,
`needs_clarification` mapped to `Verdict.partial`, the other
three mapped to `Verdict.failed`. Harness runs render as their
own thread in the activity feed, one lane per harness, one row
per run.

## Run events

### `run_summary`

Emitted once per agent session, when it ends however it ends, by the
broker that served it. The run id is the session's, the one its
subagent events carry. It records what the broker answered, never what
the agent says it did, and never what a request carried.

| Field | Type | Notes |
|---|---|---|
| `cell_id` | string | The session's cell. |
| `chat` | bool | Whether it was a chat run, answering the owner; otherwise background work. |
| `tools` | array | Each tool used, in the order first used: `tool` (below), and `done`, `asked`, `refused`, `failed`, the uses that ended each way. |
| `model_calls` | u32 | Model calls answered. |
| `model_calls_refused` | u32 | Model calls the broker refused past a usage limit the owner set. |
| `peak_input_tokens` | u64 | Tokens the largest model call read, as its server reported: how full the model's context got. |
| `output_tokens` | u64 | Tokens the model wrote over the session. |
| `context_window` | u32 \| null | The model's context window in tokens: the one the model's server says it gives the model when the session ends (Ollama's `GET /api/ps`), else the one the operator declared (`HATCHLING_SCHEDULER_MODEL_CONTEXT_WINDOW`); `null` when neither is known. |
| `model_on_cpu` | u64, optional | Bytes of the model that ran from the computer's own memory, on its CPU, when the session ended, as the model's server says (Ollama's `GET /api/ps`: `size` less `size_vram`). Answers are slower for it. Absent when the server doesn't say. |
| `memory_low` | bool, optional | Whether the computer was low on memory when the session ended: less than a tenth of `/proc/meminfo`'s `MemTotal` available. Absent when false. |
| `model` | string, optional | The model, as the broker's settings name it (`HATCHLING_SCHEDULER_MODEL_NAME`), v16. Absent when they don't. |
| `chat_id` | string, optional | The chat a chat run answered, v16: the composer's meter shows only the chat in view. Absent for background work. |
| `context_parts` | object, optional | What filled the largest call's prompt, v16 (WO-056): `system`, `tools`, `memory` and `conversation`, in tokens. The broker measures each part's bytes in the request it forwarded, in the shape of the API it speaks: chat completions, Messages or Responses (the system prompt, wherever that API puts it; the `tools` definitions; the recalled memory block, known by its label, `[RECALLED-MEMORY` and a space; and everything else). It splits the server's count in proportion, by largest remainder, so each is about right and they sum to `peak_input_tokens` exactly. Never what the agent says. Absent when the broker couldn't read the largest call. |
| `looked_in` | array, optional | The other chats a separate chat's run was given something from (#1494): each by its id, `local` for the main one, and `shared` for what the shared chats remember with what the owner wrote in them. Never a name. Absent when there's none. |
| `answers` | integer, optional | How many pieces of its own answers in other chats the run's memory searches gave it (#1494), from the broker's record. Absent when 0. |
| `answered_in` | array, optional | The chats those were given in (#1494), each once: by its id, `local` for the main one. Never a name. Absent when there's none. |

`tool` is one of `goals_read`, `goals_write`, `memory_recall`,
`memory_propose`, `memory_write`, `schedule_read`, `schedule_write`,
`schedule_propose`, `hook`, `idea_suggest`, `web_search`, `web_page`,
`browser`, `message_read`, `message_send`, `subagent`, `skill`,
`vault`, `artifact`, `space`, `network` (an egress request that
isn't a model call) or `room` (a command in the agent's own computer,
asked after or stopped, or its files read, searched, written or
edited). A use is `asked` when it was put to the owner
to approve or answer, `refused` for no grant, a limit or the owner's
no, and `failed` when it failed. A session that used no tool and made
no model call writes nothing.

Frontend mapping: its own thread, "What the chat run did" or "What
background work did", with a row per tool (`success` when every use
was answered, `failed` when none was, `partial` otherwise) and a row
for the model's calls. The record is `success`: a session that ended.

### `run_interrupted`

Emitted once, as Hatchling comes back, for a chat run it stopped while
the run answered the owner (v45, [WO-044](workorders/workorder-044-the-rooms-work-outlives-a-restart.md)).
Its `run_id` is the run's cell, as a `run_summary`'s `cell_id` names it:
the run's session never ended, so no event carries its session's id.
`ts` is when Hatchling came back. It says how many of the run's
commands in the agent's computer were lost, never what they were, nor
the owner's words: those are in the conversation, sealed. It's written
as the receipt is made, before the note it came from is removed, so a
stop between the two writes it again with the same `event_id`; a
receipt held over a later restart isn't written again. A note that
can't be read names no run, and writes nothing here: the broker's log
says so, and the conversation is taken to have read from outside.

| Field | Type | Notes |
|---|---|---|
| `lost` | u32 | The run's commands still running, or being started, when Hatchling stopped. |

Frontend mapping: its own thread, "An answer Hatchling stopped",
`interrupted`, with one row saying how many commands it lost and that
nothing was run again.

### `run_stopped`

Emitted once as the owner stops one run of a schedule from the app, or as a
run ends because its schedule was removed (v52,
[#1584](https://github.com/undergroundrap/hatchling/issues/1584)): `removed`
is true then, and left out otherwise. Its `run_id` is the run's own. What the
run did until then is in its `run_summary`, when an agent did it. A run that
ended because Hatchling was paused emits none, nor does a script's whose
schedule was replaced by another for the same file.

| Field | Type | Notes |
|---|---|---|
| `schedule_id` | string | The schedule it ran for, or what started it on an event. |

Frontend mapping: its own thread, "You stopped “…”" with the schedule's name
when the app has it listed, else "A schedule's run you stopped", and "A run of
a schedule that was removed" with `removed`,
`interrupted`, with one row.

### `script_ran`

Emitted once for each run of a script its owner approved for a schedule,
as the run was over (v50, [WO-079](workorders/workorder-079-scripts-on-a-schedule.md)).
The broker ran it, with no agent and no model. It never carries the
script's text or what it printed: that is in the owner's chat alone.

| Field | Type | Notes |
|---|---|---|
| `schedule_id` | string | The schedule it ran for. |
| `sha256` | string | The SHA-256 of the approved copy that ran, in lowercase hex. |
| `ran` | object | `at`, when it was over, in Unix seconds; `end`, how it ended; `ran_ms`; and `printed`, how many bytes it printed. |

`end` is an object by its `how`: `done`, `exited` with a `code`,
`signaled` with a `signal`, `out-of-time`, `lost` (the computer stopped
under it), `not-started`, or `busy` (something else had the computer for
an hour, which is no failure).

Frontend mapping: its own thread, "A script on a schedule", with one row.
The record is `success` for `done`, `interrupted` for `busy`, which is
neither, and `failed` for the rest. `lost` is among those: the broker counts
it as one of the three failures in a row that stop a schedule. `busy` and
`not-started` are told as a script that didn't run. A run that was ended as
the owner paused, stopped it, or removed its schedule, emits none.
