# #1078: a run that lists no skills hasn't read from outside

Closes [#1078](https://github.com/undergroundrap/hatchling/issues/1078).

## How it was found

The 0.10.0 release build was installed in a new distro, as the owner would with Windows Setup, with a scripted stand-in for the model. In a new conversation, with memory Automatic, "My cat is called Pepper." waited on the Memory page: "Asked in a conversation that read from outside". The run's summary said why: `skill` used once, before any model call.

Every run asks which skills the owner enabled as it starts. The broker took any skill request as a skill used, which taints the conversation (WO-057). An install has skills on and none enabled, so the answer was an empty list, and it counted. The tests and WO-057's real-model trial had skills off.

## What changed

- **`run_trail::tool_of`:** listing the skills is no tool's use. Reading or running one is, as before.
- **`conversation_taint::listed`:** an answer that names a skill taints the run and marks its site cards, as before. One that names none doesn't.

## What it doesn't change

With any skill enabled, every conversation is still tainted, so memories wait for the owner. A first version kept them at once then, holding only a memory's reasons to the owner's own words. A fresh review found a way past it: the memory loop doesn't know a skill was listed, so a hostile description echoed in an answer could become a kept memory's reason. Doing it safely is [#1079](https://github.com/undergroundrap/hatchling/issues/1079).

