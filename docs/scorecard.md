# Scorecard

What Hatchling really does on a fresh install, one row at a time.

**Parity means the core agent:** talk, remember, schedule, tools, its own computer, files, skills, the browser with its rail, and the vault. Surfaces and catalogue breadth, such as phone apps, messaging platforms, a large connector library, media and payments, aren't parity criteria unless a phase lists them. Breadth is a roadmap, not a debt.

**The rule:** a row is ✅ only when a person did it on a fresh install. Code, protocol names and passing tests don't count, however complete they look. This page is updated for every release, and a release that changes a row has to prove it again.

| Mark | Means |
|---|---|
| ✅ | A person did it on a fresh install |
| 🔵 | An agent drove the real app, or its local API, on a fresh install, and no person has yet |
| ⬜ | Built, not yet tried on a fresh install |
| 🚧 | Built, but off by default, or part of it is missing |
| ❌ | Not there |

**Last checked:** 2026-12-30, ahead of 0.14.0: an agent drove its release build on a fresh install, where 0.13.0 had been uninstalled. Eleven rows have their first mark from that, through the app's local API and with a scripted stand-in for the model, as their notes say. The same day a person protected a fresh install of that build with a security key, had the setup update it, and unlocked it again. On 2026-12-29 a person called the agent on a fresh install of a build of that week, and was answered by voice. Before that, 2026-12-16, ahead of 0.13.0: an agent drove its release build on a fresh install, and did again what these rows say of memory, with a skill enabled too, its computer, and files each way; and the two rows new in 0.13, pausing and what a stop interrupted. 2026-12-12, ahead of 0.12.0, which changes no row's mark: an agent drove its release build on a fresh install with a skill enabled, and memory was kept at once and known after a restart, while what the skill's description says waited; forgetting isn't driven yet. 2026-12-09, ahead of 0.11.0, which changes no row's mark: an agent drove its release build on a fresh install, and did again what these rows say of memory, its computer, and files each way. 2026-12-07, ahead of 0.10.0: the rows it changes, from the [evidence](evidence/) of the work that changed them, by an agent on installs made for it. 0.9.0's three rows: 2026-11-22, by an agent on its release candidate. The rest: Windows setup, 2026-11-07, ahead of 0.8.0, by Ocean on the setup and by an agent on the final build. Linux installs are covered by CI, which isn't a person, so their rows wait for someone to do them.

## Install and vault

| What | Status | Notes |
|---|---|---|
| Install with the Windows setup | ✅ | |
| Update with the Windows setup | ✅ | On a key-protected install, with a backup first |
| Uninstall, keeping or deleting data | ✅ | |
| Protect the vault with a security key | ✅ | Needs usbipd by hand |
| Unlock after a restart | ✅ | 6 steps on Windows today: the target is one gesture |
| Secure store: see what's kept, by name | ❌ | From a names-only listing by the keeper |
| Add a key or a password from the app's Add | ❌ | Terminal commands for now: an interim, not a pass |
| Make a backup | ✅ | |
| Restore a backup | 🔵 | At the terminal, over what a crash left, on a fresh install of 0.8.0's build |
| Distro sealed from Windows | 🔵 | The setup checks Windows' drives are gone before it installs, on a fresh install of 0.8.0's build |
| The author's fresh install, end to end | ✅ | Install, protect, update, unlock, chat |
| A stranger's fresh install, end to end | ⬜ | Someone other than the author |
| The full vault flow: unlock, add a key and a site password, the agent uses both, lock, unlock, both still work | ❌ | Needs a way to add them and the browser on |

## Talking to it

| What | Status | Notes |
|---|---|---|
| Main chat | ✅ | |
| Stop a running turn | 🔵 | With a model on the same machine, [the model's server hung up on too](evidence/stop-ends-in-flight-call.md) |
| Side chats | 🔵 | Two opened, kept apart, one renamed and one deleted. Tried on 0.14.0, through the local API. Files and calls are in the main chat only. What's unread is forgotten when the page is loaded again |
| Call your agent and talk | ✅ | In the main chat, in English, once you've turned voice on at the terminal. How soon it answers is mostly the model's thinking |
| Search | ⬜ | Over what the app has loaded |
| Choose or switch the model | 🔵 | A model on your machine, OpenAI, Anthropic or OpenRouter. [Switched at the terminal](evidence/wo066-slice5e-windows-several.md), not yet from the chat |

## What it keeps

| What | Status | Notes |
|---|---|---|
| Memory, with your approval | 🔵 | Kept, then recalled in a new conversation. What you say about yourself is kept without a card, unless the run had read something from outside or you pasted it, and with a skill enabled too, while what its description says waits for you. No daily notes or import |
| Your memory as one file, read and edited | 🔵 | It says what saving would change before it does, and an edit of an older version isn't saved. Tried on 0.14.0, through the local API |
| Forget a memory | 🔵 | Gone from the page, and not given to a new conversation. Tried on 0.14.0, through the local API |
| Goals: add, edit, close | 🔵 | Tried on 0.14.0, through the local API. No progress log, briefings or subgoals |
| Scheduled work, with your approval | 🔵 | It ran by itself and answered in the chat; paused, a minute passed with nothing run, and resuming said what was missed. Tried on 0.14.0, through the local API. Edited in place, in the app. No run now |
| A script of its own on a schedule | 🔵 | Approved once, it ran by itself in the agent's computer, was taken off by `reset agent`, and came back stopped from a backup. Tried on 0.14.0, through the local API |
| Pause everything that runs without you | 🔵 | Kept over a restart, with the chat still answering; resuming listed the runs a schedule missed and ran none. At the terminal, on a fresh install of 0.13.0's build. Pausing by itself when you've been away isn't driven yet |
| What a stop interrupted | 🔵 | With a command running when the machine was cut off, and when it was restarted: your message is there, shown as not answered, the next run is told which command was lost, and nothing runs twice. On a fresh install of 0.13.0's build |
| Feed: a daily post, with your prompt | 🔵 | A post came by itself, and not in the chat. Tried on 0.14.0, through the local API. From goals and memory |
| Ideas: suggest and dismiss | 🔵 | One waited on the page, was dismissed and brought back. Tried on 0.14.0, through the local API. Starting one opens a conversation of its own, with the idea in the chat box; one whose run answered says so; a chat that ran out of steps can be kept as one |
| Activity and Approvals | ⬜ | In the app only, no notifications |

## What it can do

| What | Status | Notes |
|---|---|---|
| Subagents | 🚧 | Built, but none can start from a chat or a scheduled run yet, and the agent isn't offered one there ([#1556](https://github.com/undergroundrap/hatchling/issues/1556)) |
| A computer of its own | 🔵 | Only where the installer or Windows Setup installed its image, on x86_64: commands, and reading, searching, writing and editing its files, which it keeps. No network or installs; a program it writes runs through `python3`, `node` or `sh`. Commands, and a file kept across a restart, on a fresh install of 0.9.0's release candidate, through the app's local API with a scripted stand-in for the model |
| Read files you attach | 🔵 | Into its computer's inbox, where it reads them. The same bytes, read with `read`, on a fresh install of 0.9.0's release candidate, through the app's local API with a scripted stand-in for the model |
| Give you files, in chat and the Library | 🔵 | A file or a folder, offered in the chat and kept in the Library. Each downloaded the same as made, on a fresh install of 0.9.0's release candidate, through the app's local API with a scripted stand-in for the model |
| Documents: markdown and plain HTML | 🚧 | Builders aren't installed |
| Other document types | ❌ | |
| Read the web, and search | 🚧 | Off until you set it up |
| Browser you can watch and take over | 🚧 | Off until you set it up, and Chromium isn't installed |
| Saved sign-ins for the browser | 🚧 | Needs the browser |
| Signed skills | 🔵 | Three ship, each off until you turn it on: one turned on is told to the agent, one turned off isn't. Tried on 0.14.0, through the local API |
| Coding harnesses | 🚧 | Not reachable from chat |
| Deep research | 🚧 | Nothing in the app starts it |
| From chat, the agent launches a coding harness in a cell and returns a patch for review | 🚧 | An option, unsized and uncommitted |
| Web artifacts | ❌ | |
| Images, video, audio | ❌ | |

## Proof and trust

| What | Status | Notes |
|---|---|---|
| Where each memory came from (provenance) | 🔵 | Tried on 0.14.0, through the local API |
| Taught-it-yesterday: three facts survive to a fresh session | ⬜ | |
| Receipts for every action | 🔵 | One run's calls, what they sent and got, and what was approved were in its record. Tried on 0.14.0, through the local API. Coverage not yet measured |
| Scheduled runs all accounted for | ⬜ | |
| Per-model conformance, published | 🔵 | [14 models on 15 everyday jobs](evidence/models/README.md), with every answer. Longer jobs, and others' harnesses, aren't measured yet |
| Benchmark: the same tasks and model on Hatchling's loop and an external harness, failures included | ❌ | Includes a non-coding multi-step job. Cited only with conformance: a harness multiplies a model, it doesn't replace one |
| Backup and restore drill | 🔵 | Backup, `reset agent` and `restore`, each over a crash's leftovers, on a fresh install of 0.8.0's build |
| Export and import drill | ⬜ | **Import memory** is in Settings, under Data controls. The drill hasn't been done |

## Your accounts

| What | Status | Notes |
|---|---|---|
| Connectors | ❌ | |
| Paired devices | 🚧 | In the broker, with no client |
| Notifications | ❌ | |
| Wallet and payments | ❌ | Waits for a confirmation rail in the browser |

## Open findings

| Finding | Status |
|---|---|
| A held secret in a file given to a harness could reach its AI vendor | Fixed in 0.8.0: the keeper checks it, tested with a real keeper and a real harness cell, before and after the run |
| A secret a harness put together could be read back from what was withheld | Fixed in 0.8.0: a secret in what comes back ends an agent's run, tested with a real keeper, the real spawner, a real harness cell and a real session |
| A refused check tells the agent a guess matched, so a weak password could be guessed | Fixed in 0.8.0: a hit ends the run, kills the run, harness and skill cells of its tree where it's recorded, and tells the owner. A chat run, a scheduled run, a subagent tree and the broker's own cell were tested with a real keeper, the real spawner and real cells, each caught on a web read with no site behind it. A search, a page's address, typed text and a harness's brief were tested on a real session with a real keeper, the searcher and the browser standing in. On a fresh install of 0.8.0's build, a chat run sending a held secret in a web address was stopped and the owner told once, with no trace of the secret in the logs or state, by an agent through the real app |
| Wrong guesses at a held secret aren't rate-limited, and a site feeding an agent guesses could work out a hit from the one it never receives | Open: once a run, and the owner is told. What started a stopped run, its schedule, a follow-up it asked for or a hook, is held until the owner looks (fixed in 0.8.0: a schedule and follow-ups tested through a real scheduled run and a real chat run, a hook only with the scheduler's stand-ins). A follow-up that starts before Hatchling has held it runs on, within the chain's bound of five, and a restart of the Broker in the moment between the stop and the hold lets it go |
| The output, artifact and subagent gates look only for what a cell stored and channel accounts' credentials, whole values, and a hit there ends no run | Open: that text goes to the owner or stays local |
| What a session had already sent when a hit lands elsewhere in its tree, such as a request for a page or a click in the browser, isn't called back | Open: its text was already checked clean. A session that waits for the owner ends within a moment, and a yes it hasn't used by then isn't used |
| A click on a real link can do more than follow it, by the page's script or something laid over it | Open: only a real link goes unasked in a signed-in browser, but a page can still act when one is clicked |
| A page could steer a fill: between the origin check and the typing, a script can move the focus | Open: confirmed for another field of the page, not confirmed for a frame of another origin. Designed out with broker-mediated fill in the browser phase |
| Hiding what a page read is an exact match | Open: a value a page changes first isn't caught, up to 3 characters of one a clip cut through can show, and what you type under Take control isn't hidden |
| The Keep sign-in form took a password in the web app | Fixed in 0.8.0: the form is gone, and sign-ins are added at the terminal |
| Signing in by Take control sends what you type through the app as keystrokes | Open, for the keeper's own window |
| Memory and goals weren't sealed at rest | Fixed in 0.10.0: memory items, goals and tracking are sealed where they live, and 0.9's are moved in at the broker's start (WO-047) |
| Memory's session records and context log, feed posts, decisions, ideas, run specs, harness temp files, and the usage and activity logs aren't sealed at rest | Open. Continuity doesn't ship onto these |
| A default install's vault opens from a key file on the same disk | Open, for the front-door release |
| A disk can keep what was on it: old sealed files and older copies of a key file aren't erased, and memory in use can reach swap | Open. Protecting a vault overwrites the old key file, and that's as far as it goes |
| Authenticator codes don't protect a stolen disk, and there's no passphrase option | Open, for the front-door release |
| A saved sign-in password enters the browser's cell at fill time, for the origin the cell reports | Accepted for now, with a design-out question in Phase 4 |

## Private threat models

Some threat models stay private while they describe open gaps, and each is published, sanitised, with the release that closes them. They're counted here so none is forgotten.

| Model | Open questions |
|---|---|
| The agent's computer | 1 |
| Memory | Not yet written |
