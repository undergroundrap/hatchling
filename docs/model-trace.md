# Reading what the model saw

When a run goes wrong, the answer alone rarely says why. Hatchling keeps every model call a run made, exactly as it was sent and answered ([WO-060](workorders/workorder-060-the-model-trace.md)). You can read a run back turn by turn, and see what its model was told, what it thought, and what it did.

## In the app

Under an answer, **View evidence** opens the run's record. Its summary ends with **What the model saw**. **Show what the model saw** reads the run's trace, and lists its calls to the model, each closed until you open it:

- **Sent:** what this call sent that the one before didn't. That's your message, Hatchling's own notes to the model (when the run started, say), the agent's instructions (closed: they're long, and the same every run), and each tool's result. The model's own earlier replies are left out, because they're the calls before it.
- **It was offered N tools.**
- **What it thought:** the model's thinking, kept apart from its answer and closed.
- **It answered**, and **It asked to run**: the tool calls it made, with their arguments as written.

Everything there is the model's or its tools' words, shown as plain text. Nothing in it is a link or a button, and hidden characters (a direction override, a zero-width space) are shown as their code points.

### An example

Asked to "use your computer to compute 37 * 41", gemma4:12b once took 11 calls. Its trace showed why:

- It ran `["python3", "-c", "\"print(37 * 41)\""]`. The quote marks reached Python, which printed nothing.
- It ran the command again and again, then worked the answer out itself.

The `run` tool now points this out ([#901](https://github.com/undergroundrap/hatchling/issues/901)). A trace after the fix shows the note arriving in the tool's result, and the model fixing its command on the next call.

## From a script

The local API's `manage_runs` ([local API](local-api.md)) has three ops:

- **`list`:** the runs kept.
- **`trace`:** a run's calls, 100 a page.
- **`call`:** one call's request or reply, in 32 KiB parts, base64.

Read a trace with `trace` and `call`, and write it wherever you like. The broker never writes a trace to a path you name.

## What's kept, and for how long

- **What left, as it left:** each request the broker forwarded to the model's server, and each reply as it came back, after the egress proxy's scrub. No headers, so no credential.
- **A streamed reply, put back together:** a task call to a hosted model, or to a server on this machine while it carries `max_tokens`, asks for its reply as a stream (WO-064), which takes 20 to 50 times the bytes of the same reply sent whole. The trace keeps it as the one reply it makes, and its size is that reply's. A stream that won't go back together is kept as it came. The count of its events the chat shows while it comes (UI v31) is told and not kept: the trace's tokens are the call's own.
- **Sealed** under your vault's key, at `<scheduler dir>.trace/` ([storage](storage.md)).
- **Bounded:**
  - at most 8 MiB a run. Each request is kept as what it doesn't share with the one before, so a long run keeps mostly what was new. A call past the bound is listed without its bodies.
  - the last 7 days or 200 runs, whichever is less.
- **Forgotten:**
  - a new conversation forgets the traces of that chat's earlier runs. What couldn't be removed is said in the chat, stays listed, and is tried again at the next one. A deleted side chat's traces go with it; what couldn't is said in the main chat, and tried again when Hatchling next starts;
  - every reset clears them, a backup leaves them out, and a restore clears them.
- **Yours alone:** no agent can read a trace, and only a client holding every grant you hold can.
- **Off:** `HATCHLING_TRACE=off` keeps none. The app then says there's no trace. **Turning it off removes what was kept,** all of it, as Hatchling starts: one start with it off is enough, and what's removed doesn't come back when you turn it on again. No key is needed for that, so an old or damaged `<scheduler dir>.trace/` never stops a start or a change of the vault's key. What couldn't be removed is in the log, and is tried again with each new conversation, each deleted chat and each start. The main chat says so after each of the first two. It keeps no deleted chat from going. Should you turn tracing on again before it's gone, what's left is kept as any trace is, less that of side chats deleted since, which goes as Hatchling starts. A link in that folder's place, or a folder that isn't Hatchling's own, is left as it is, and the log says so. So is one that another Hatchling traces in, for as long as that one runs. No other setting may name a path in that folder: Hatchling doesn't start, and says which one does.
