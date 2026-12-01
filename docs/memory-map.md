# Reading your memory map

Your Memory page opens with a map of your memory ([WO-062](workorders/workorder-062-memory-map.md)): how much is kept, where it came from, and how much of it the agent can be shown at once.

## What it shows

- **One sentence on its health.** How much of your memory the agent can be shown at once, as a share ("about a third"), and how many memories have never been used or not in 90 days.
- **A bar by where memories came from:** your chat, other chats, scheduled runs, the memory loop, ones you approved, ones you wrote in your MEMORY file. Each part is named beside the bar, with its count.
- **A row per place memory is kept:** yours, and the agent's own notes about work on this machine. Each row has its count, its size, when one was last used, and when one last changed.
- **Your MEMORY file against its limits:** its size of 48 KB, and its memories of 500.

## What "used" means

A memory is used when Hatchling gives it to a run: in the short index every run gets, whole, or because the agent searched for it or read it.

Hatchling itself records each time. It's kept sealed beside your memory, and the agent is never shown it. The count only grows when Hatchling actually gave the memory to a run, never because the agent said it used it.

## What to do with it

The agent is given a bounded amount of memory each run: an index of about 6 KB and up to 12 KB of memories whole, chosen by what the run is about. The agent can search for the rest.

So a large memory doesn't fill the agent's context, but it can crowd a relevant memory out of what a run is shown. When the map says the agent can see only a small share, or many memories go unused, it's worth tidying:

- Forget what's no longer true from the list below the map.
- Turn on **Tidy memory in the background**, so the memory loop merges duplicates and asks about what may be out of date.
- Keep long lists and documents as notes in the Library, not as memories.

Hatchling never forgets a memory on its own: forgetting is always your click.
