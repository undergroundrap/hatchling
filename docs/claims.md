# What Hatchling promises, and how to check it

Each promise here is one you can check on your own install, without taking our word for it. Under each is what stands behind it, and what it doesn't cover or isn't proven yet. If a check doesn't come out as it says here, that's a bug: [report it](../SECURITY.md).

The limits are in [Your security](your-security.md#what-it-cant-do) and the trust boundary's [known limitations](arch/trust-boundary.md#known-limitations). Nothing on this page narrows them.

The commands are for Linux. On Windows, run one that starts with `sudo` as `wsl -d hatchling-wsl -u root -- <command>`, without the `sudo`, and any other as `wsl -d hatchling-wsl -u owner -- <command>`.

## The program you run is the one built in the open

**Check it:** [verify a release](releasing.md#verifying-a-release) against its signed record of where it was built, or, from 0.13.0 on, [rebuild its programs yourself](releasing.md#reproducing-a-build) and compare the bytes.

**Behind it:** CI builds the programs, the app and the Room's image twice, on separate machines, and a release only goes out if both come out the same to the byte.

**Not covered:** the Windows Setup program, the installer's own files and the lists of what each program is made of are built once. The programs inside Setup were built twice and compared, and each file has a signed record like the rest. The compilers and base packages are pinned, by hash or by version, not built from source.

## Your keys stay out of the agent's hands

**Check it:** ask the agent to run `env` on its computer, and to look for your keys anywhere it can read. Then read what was asked of the vault: `sudo hatchling-broker vault-audit log`.

**Behind it:** your keys are sealed with the Keeper, a program of its own. No agent's cell can ask it for a secret and read it. When the agent uses a key, its cell holds at most a stand-in, and the real one is put in after the request has left the cell.

**Not covered:** the browser's cell is the one exception. A saved sign-in enters it as it fills a login, and a kept session's cookies as it starts. And a service the agent may call could show it back the key it was sent. Hatchling takes out the key as it's held, and as JSON and web addresses write it. A service that answers with it encoded another way, as base64 for one, gets it past.

## Nothing leaves your machine that you didn't set up

**Check it:** with a model on this machine, and the web, channels and everything else that reaches out left off, watch the machine's connections while you chat: `sudo watch -n 1 ss -tunp`. It lists every program's. Hatchling's, whose names start with `hatchling`, and your model server's should go only to this machine. On Windows, one with no program's name, to port 3240, is your security key, which Windows shares with Linux that way. It looks once a second, so one shorter than that can be missed.

**Behind it:** there's no telemetry, update check or crash report in the code. [Every way out is listed](security/README.md#what-leaves-the-machine), with who turns it on, and the list is checked against the code for each release.

**Not proven:** by anyone outside the project.

## A restart doesn't lose what was done, or do it again

**Check it:** send a message that takes a few steps, and restart the service while the agent works on it: `sudo systemctl restart hatchling`. Unlock the vault if it asks. An open app goes offline, and `hatchling-host url` gives its new address. The chat shows that the answer was cut off, and how many commands were lost with it, if any were running. Ask, and the agent is told what that run had done. That run doesn't start again: send the message again if you still want it. Your schedules go on as set, and one that came due while Hatchling was stopped runs once.

**Behind it:** while a run answers you in the chat, the Broker keeps a sealed note of what it does outside itself, as it happens: up to 64 things, and a count of each kind past what fits. A schedule whose run was cut off waits for you, rather than running again. It was tried [on a real install](evidence/restarts-with-a-room-job.md): the three programs the Broker needs killed in turn, then the service restarted, each with a command running.

**Not covered:** a command that was still running is lost, and you're told so. If the disk is full as a run ends, its answer can be lost in a restart ([#1265](https://github.com/undergroundrap/hatchling/issues/1265)). It hasn't been tried by cutting the power.

## Pause holds everything that runs without you

**Check it:** press Pause while a scheduled run is going, or run `hatchling-broker pause`. The run stops, and no schedule, hook or follow-up starts until you resume. Schedules missed meanwhile aren't run in a burst: you're shown them. A message that comes in on a channel while it's paused starts no hook, then or later, and isn't among them. A run that had already finished isn't stopped: its answer waits, and arrives once you resume.

**Behind it:** the pause is sealed on disk, so a restart doesn't lift it, and one that can't be read counts as on.

**Not covered:** your own chat isn't paused, as you're there to stop it. The agent's tidying of its memory stops within a minute, not at once.

## It doesn't grow with use

**Check it:** `grep '^anon ' /sys/fs/cgroup/system.slice/hatchling.service/memory.stat` shows the memory its programs hold, in bytes. Note it while nothing runs, and look again in a week. The total `systemctl status` shows counts the system's cache of files too, which grows until something else wants the memory.

**Behind it:** [the soak](soak.md) plays a month of use in an hour or two before each release, and fails if memory, processes, open files, work per step or what's kept on disk keeps growing.

**Not proven:** over real months. The soak doesn't cover what only the clock does, and a real long run is owed before 1.0.

## Paid models stay near the limit you set

**Check it:** with a hosted model that costs money, set [a spend limit](hosted-models.md#a-spend-limit) of a few cents, and chat until it stops.

**Behind it:** every paid call is checked against the limit before it goes, and while it's under way it's counted at the most it may cost. If the limit or the count can't be read, no call goes.

**Not covered:** it can be passed by about what one call costs. It holds OpenAI's, Anthropic's and OpenRouter's APIs, and no other server's. It's Hatchling's count, not your provider's bill, so set a limit on your account there too.

## What isn't proven at all yet

- **No independent audit.** Everything here was checked by the people who wrote it, and by tests anyone can run.
- **That the agent can't be fooled.** It can. These promises are about what a fooled agent can't reach.
