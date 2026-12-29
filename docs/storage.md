# What Hatchling keeps on disk

Hatchling writes two kinds of files: **your data**, which you back up and never delete by hand, and **disposable** files, which the broker makes and removes itself. If you're freeing space, delete only what this page marks disposable, or run `hatchling-broker clean`.

Every path below comes from a setting in the broker's environment (see `hatchling-broker --help`). Settings you haven't set write nothing.

## Your data

Deleting any of these loses credentials or history. Each lives where its setting points, readable by one user alone. The vault, its master key and its keyring are the vault keeper's: `hatchling-keeper` when the broker runs as root, which hands them to that user at its start. The approved-tools list is the user's the broker starts as. Every other store is the broker's user's.

| Setting | What is there |
| --- | --- |
| `HATCHLING_VAULT_DIR` | The vault: every secret, sealed under the store's own key. Also `.access.log`, the record of each read, and of the secrets added or replaced with `hatchling-broker secret add`, and `.access.log.1`, the older part of it. |
| `HATCHLING_VAULT_KEY_FILE` | The master key (default `<vault dir>.key/key`). It wraps each sealed store's own key, so without it, or the keyring below, nothing in any store can be read. Beside it, `keyring-in-use` records that the key lives in the keyring. |
| `HATCHLING_VAULT_KEYRING` | The keyring, when the master key is wrapped by a passphrase file, TOTP or security keys. `<keyring>.lock` beside it is the edit lock, made again when needed. |
| `HATCHLING_VAULT_KEK_FILE` | The key that opens the keyring at its file tier. |
| `<vault dir>.tools/` | The approved-tools list, `approved.json`: each program a coding CLI's cell may run, its SHA-256 and when it was approved (WO-019). Made at the first start with a harness's API set. It's the user's the broker starts as (root, for a root broker), and writable by no one else, or the broker won't start. Change it with `hatchling-broker tools`: see [Approved tools](approved-tools.md). |
| `HATCHLING_SKILLS_DIR` | The signed skills the broker loads. |
| `HATCHLING_SKILL_TRUST_ROOTS` | The skill-signing keys the broker trusts. |
| `HATCHLING_SKILL_ENABLEMENTS_DIR` | The skills you enabled, sealed (WO-046): each one's name, the digest you enabled, and its version, signer and capabilities then, at most 64. Required with skills; it can't be inside the skills dir or hold it. Lost, every skill waits for you again. |
| `HATCHLING_MEMORY_DIR` | Memory, for every chat that shares it: the items the agent was approved to remember, sealed in `sealed/` (WO-047), with the broker's record of when each was last given to a run and how often (WO-062), and for a lasting wish when you said it, whether you've been told it was kept, and which memory is the agent's own words for it (WO-081, #1511), and the agent's session records and context log, which aren't. Items kept by 0.9 and before are moved into `sealed/` at the broker's start. |
| `HATCHLING_GOALS_DIR` | Goals and their tracking log, sealed in `sealed/` (WO-047). Those kept by 0.9 and before are moved in at the broker's start. |
| `HATCHLING_SCHEDULER_DIR` | Schedules, sealed. Beside it, `<scheduler dir>.trace/` keeps what each run's model was sent and answered, sealed (WO-060): every model call's request and reply as the broker forwarded them, with its status and times, at most 8 MiB a run (each request kept as what it doesn't share with the one before, so a run's trace is mostly what was new), for the last 7 days or 200 runs. A new conversation forgets its chat's earlier runs' traces, a deleted side chat's go with it, backups leave them out, and `HATCHLING_TRACE=off` keeps none and removes what was kept as the broker starts. Only you read them, in a run's evidence or through the local API's `manage_runs` ([reading a trace](model-trace.md)). Also beside it, `<scheduler dir>.activity` is the subagent activity log, with its older part in `<scheduler dir>.activity.1`, `<scheduler dir>.owner/` the broker's records of yours: `decisions`, the decisions you made on what the agent asked, each with the card as you were shown it, but for the words of a memory you've forgotten since (the newest 200); `feed`, your Feed page's posts (the newest 200); `ideas`, your Ideas page (the newest 100); `ideas-let-go`, the titles and summaries of the agent's ideas the page let go, and your own words from a card you kept from a chat, where they were cut short or quote someone, so that what those say isn't remembered as yours without asking you (the newest 1,000; forgetting a memory, or deleting a message, doesn't take its words from this file: they stay until newer ones push them out); `ideas-let-go.damaged`, the last such file that couldn't be read, set aside until the memory loop has read what was said before, and removed then; and `idea-signals`, what became of each idea: a line per event (put on the page, kept, started, set aside, brought back, stale, its goal gone, answered) with when, the idea's id, the kind of source and its area, never its words (the newest 10,000); and `<scheduler dir>.usage/` the model usage the broker counted: a file a day (`YYYY-MM-DD.jsonl`, UTC), a line per model call with when, the model, the tokens read and written, how many of those read came from or went to the model's cache, and, for a call to OpenAI's, Anthropic's or OpenRouter's API, what it cost (WO-066), never what was said. Beside the days, `limits.json` holds the usage limits you set: tokens, and what paid calls may cost. Not sealed; days past 40 are removed. (`<scheduler dir>.runs` is disposable; see below.) |
| `HATCHLING_ARTIFACT_DIR` | Built artifacts and their build records, sealed. |
| `HATCHLING_ARTIFACT_WORKSPACE` | What the agent delivered to your workspace. |
| `HATCHLING_SPACE_DIR` | Spaces, sealed. |
| `HATCHLING_WEB_GRANTS_DIR` | The sites you allow the agent to read for a day or always (WO-028, WO-036), and those you blocked for good (WO-077), sealed. |
| `HATCHLING_CONVERSATION_DIR` | Your conversation with the agent, as a chat run is given it: up to 24 exchanges by its model's window, each side in entries of its own, and what you said before them, sealed (WO-026, #595). Exchanges are numbered, and one entry (`numbers`) holds a number all of them are below, so the count goes on from there when the conversation's index is lost, or was begun again lower: then the exchanges in the conversation, 24 at the most, aren't read for your memory. With it, what the last runs did when they stopped before they were done, for the next run (WO-053), a note of the run answering now, the messages a stop left unanswered or waiting (WO-044), and up to 32 things a schedule said in the chat that no app was sent yet (#1354), with the newest 8 answers an app was sent, which a restart shows again for a week (#1505), and beside those, taking none of their places, the newest 8 notes of what became of a schedule that was asked for in the chat, the newest no always one of them, for its next runs alone and for a week too (#1494). Each is kept with what the schedule was asked, whether its run, or the one that asked for it, may have read from outside and whether it's only shown there or given to that chat's runs too (#1506). A side chat (WO-078) keeps the same, with the words of the schedules asked for in it (#1494), in entries of its own, and `chats` lists them, each with whether it shares what's remembered; deleting it removes them. One kept separate also has here what it remembers for itself (WO-082), its record of when each was given and what it forgot, all sealed, and that goes with the chat too. From where on a side chat's runs are given what was said in it is a number in an entry of its own (`given-from`): it moves on when a separate chat shares again, and with the numbers when those go on from further. New conversation removes it all, but for how far the numbers got, the note of a run still answering, which is marked as the old conversation's and given to no run, and messages still waiting their turn. Beside it, **your own messages, kept past their conversation** (WO-081) for the agent's memory searches: pages of up to 32 KiB with many messages each (`said-<n>`), and a small list (`said-list`), sealed the same way, with no list of words. It's one list for all your chats, and each message says which it was sent in, and whether that chat was kept separate then (WO-082): one that was is found from no other chat, and by no run once the chat shares; deleting a side chat deletes those you wrote in it. Up to 32 MiB of them, then the oldest go. For each chat, one more (`said-open`) says which conversation is open there and the numbers of its exchanges a deleted message was in, or that say a memory you forgot, never what they say, and another (`said-noted`) only that it was written. If the first is lost, what you said in that chat until then isn't read for your memory, in that conversation or in earlier ones that still waited to be read; what you say after is. Your messages stay when a new conversation starts, unless you choose to delete what you wrote in that chat's last one. Deleting one also removes the exchange it was sent in that waits here to be read for your memory (`aside`, and in `aside-runs` which run answered each, by its id). Deleting them all takes with it any words of an earlier conversation, or of an exchange that waited, that a stop part way or a failed write left here; that all of it is to go is noted first, in each chat (`said-going`), and those notes go last. When something can't be removed, you're told that it isn't done, and the rest goes all the same; as long as one is there, your Memory page says that some may be left and offers to delete it again, and what's left is read for no memory and found by no search. When a note itself can't be written, on a full disk say, nothing is deleted, and you're told that. If the small list is lost or can't be opened, it's started again and you're told: no message depends on it. Never the agent's answers or what's in a file: what a search gives of an answer in another chat is read from the conversation that's open there (#1494). The piece it gave, 800 bytes at the most, stands among the words the chat that asked holds as somebody else's (`held-words`). It goes when either conversation ends, or when the answer leaves its own for want of room. When the answer, or the chat that holds the piece, can't be read or written just then, the piece stays until that chat's conversation ends or a deletion takes it. |
| `HATCHLING_LIBRARY_DIR` | The Library: what the agent hands you, sealed (WO-041, WO-043). Each item, a file or a folder of files, is kept as chunks of 32 KiB, its files back to back, with an index that holds its name, its length, its count of files, its SHA-256 (a folder's: its list's, which holds each file's path, length and SHA-256), when it was kept, and the conversation and reply it came from; a file is read back only whole, and only if it comes to its hash. At most 64 items, 256 MiB and 4096 files in all; a file at most 8 MiB, a folder at most 32 MiB and 512 files; nothing is evicted. A file of yours that holds a secret, or couldn't be checked for one, is kept here too until you say whether the agent gets it (#1525): at most 20 files and 64 MiB, each for at least seven days. It also keeps the open conversation's count of hand-overs (16 at most), what it has read out of the agent's computer (128 MiB at most) and whether handing over is off for it; a restart keeps all three. The packaged install sets it to `/var/lib/hatchling/library`, and an upgrade adds it once, as for the conversation: set empty, it stays off. The broker's log has one line for each item kept or removed, by its id, kind, files and bytes, never its name; its chunks are written without a line each. Keeping 32 MiB took about 8.5 s on ext4, the Library's other operations waiting meanwhile. An older broker reads an index with items as damaged. It's in every backup, so a full Library adds up to 256 MiB to each, and the files that wait for you up to 64 MiB; `reset agent` and `reset everything` remove it, and `reset conversation` keeps it. |
| `HATCHLING_BROWSER_PROFILES_DIR` | The browser's signed-in profiles: each one's sites, and its session as cookies, sealed (WO-030). |
| `HATCHLING_BROWSER_CREDENTIALS_DIR` | The sign-ins filled for signed-in profiles: each one's profile, exact origin and label, and its username and password, sealed (WO-030). The vault keeper holds its key, not the broker (WO-031); run as root, it's `hatchling-keeper`'s. |
| `HATCHLING_HARNESS_ROOTS` | Your projects, where a coding harness may read the files a task names. Hatchling doesn't own them and never writes there: a run works on a copy, and its changes come back as a patch in the workspace. A root can't overlap the workspace, a store or Hatchling's own state, or hold the temporary directory: the broker won't start, and says which. |
| `HATCHLING_REDACTION_DIR` | The output gate's audit log (`audit.log`), your overrides (`overrides`), your categories (`categories`), and `raw/`: kept redacted messages and the audit log's tag key, sealed. |
| `HATCHLING_ROOM_DISK_DIR` | The agent's room disk (0.9), made at a root broker's first start: `disk.img`, an encrypted disk image of a fixed size (`HATCHLING_ROOM_DISK_SIZE`, 10 GiB by default), its space reserved on the disk below when it's made, so nothing else can fill that space under it, and which never shrinks when files inside it are deleted; `disk.json`, its record; and `mnt/`, where it's mounted while it's open. Root's alone, and only a broker run as root makes it. Its key isn't kept anywhere: the vault keeper derives it from the master key, so without that the image is ciphertext. The directory can't overlap a store, the vault or the broker's own state: the broker won't start, and says which. |

Every sealed store (the vault, schedules, artifacts, spaces, the conversation, the runs' traces, the Library, the skills' enablements, memory's and goals' `sealed/` and `raw/`) holds `.store-key`: the store's own key, wrapped under the master key. The store's files are sealed under it, so a store without its `.store-key` can't be read, even with the master key. During a `rekey-vault`, `.store-key.next` holds the new one; a rerun finishes the change. `rekey-vault`, `migrate-vault` and the `vault-keyring` enrollments that re-seal the stores (`enroll-totp`, `enroll-keys`) refuse while a broker serves, before anything is read or written: stop Hatchling first (#1157). They refuse too while `secret add` is adding a secret, which holds the vault from before it reads the key until the secret is sealed, and so do `restore` and `reset everything`; `secret add` refuses while any of them runs, so no secret is sealed under a key being replaced. A vault not made yet is made by whichever comes first, so both lock the same directory. On a service install, the guided setup and `enroll-totp` stop the service themselves, and refuse a broker still serving that was started by hand. The broker never loads the master key. When it starts, it starts the vault keeper (`hatchling-broker vault-keeper`, a process of its own), which loads the master key, unwraps each store's key, and hands the broker the keys of its stores other than the secrets and the sign-ins. While the broker serves, it holds only those; the secrets store's key and the sign-ins' stay with the keeper, which reads the vault for the broker and records each read in `.access.log`. The vault also holds `keeper-released`, sealed like any secret: the names of the secrets cells have been given or have stored, which the output and artifact gates scan for. No grant may name it.

## Disposable

The broker makes these as it runs and removes each when its cell or run ends. A broker killed mid-run (`kill -9`, a crash, a power cut) leaves them behind. Its next start removes them, and so does a sweep every hour while it runs, logging each path. `hatchling-broker clean` does the same on demand while the broker is stopped, and `clean --dry-run` lists them without removing anything. `clean` may have to leave what only a cell's user can remove, and says so; the running broker's sweep takes that. None of these touches your data: no symlink is followed, no mount is entered, and every directory set above is kept whole, even one set inside a disposable directory.

| Where | What is there |
| --- | --- |
| `$TMPDIR/hatchling-staging-<pid>-<random>/` | A cell's staging: its root filesystem while it runs. `<pid>` is the broker's; one whose broker is still running is never swept. |
| `<scheduler dir>.runs/run-<token>/` | A scheduled run's directory, with its cell's staging inside. |
| `$TMPDIR/hatchling-harness-<random>/` | A coding harness's run directory. Removed when the run ends. One whose run is still going is never swept. |
| `$TMPDIR/hatchling-skill-run-*`, `$TMPDIR/hatchling-skill-code-*` | A skill's run directory. Removed when the run ends; not swept yet. |
| `HATCHLING_BROKER_SOCKET`, `HATCHLING_API_SOCKET`, `HATCHLING_UI_SOCKET`, `HATCHLING_OPERATOR_SOCKET`, `HATCHLING_CHANNEL_INGRESS`, `HATCHLING_DEVICE_SOCKET` | The broker's sockets, made at each start. A stale one is replaced. |
| `<socket>.token` | The UI or operator socket's token, minted at each start. |
| `<broker socket>.lock` | The serving lock: a broker holds it for its life, so a second broker or `clean` refuses while it serves. |

## Give the agent's room disk more room

The room disk is the size it was made at (`HATCHLING_ROOM_DISK_SIZE`, 10 GiB by default), all of it reserved on the disk below. To give the agent more, grow it, with Hatchling stopped:

```bash
sudo systemctl stop hatchling
```

```bash
sudo hatchling-broker room-disk grow 20G
```

```bash
sudo systemctl start hatchling
```

`room-disk grow` takes a size as `HATCHLING_ROOM_DISK_SIZE` does (bytes, or a whole number with `M` or `G`), up to 1024G. It grows the image to that size, reserving the new space on the disk below, and keeps everything already on it. The file system inside grows to the new size when Hatchling starts and opens the disk. A room disk made before 0.9.0's reserving has all its space reserved when it's grown.

It refuses, before anything changes: while the room disk is open (stop Hatchling first), a size no larger than the disk is now (a room disk only grows), and a size the disk below hasn't room for, saying what's free and what it needs (the new space and 1 GiB to spare). A grow cut short, by a crash or a power cut, is finished when Hatchling next starts; if the disk below has no room for it by then, it's undone, and the room disk opens at the size it was. `HATCHLING_ROOM_DISK_SIZE` is only the size a new room disk is made at: changing it doesn't grow one that's there.

`sudo hatchling-broker doctor` says the room disk's size, what it holds and what's free in it while it's open, what it takes of the disk below and what's free there, and a grow under way. With less than a tenth of the disk free, it says how to grow it.

## Back up and restore

Rekey and tier enrollment require the room disk to be closed. If Room work
is active, maintenance refuses before changing keys, the keyring or sealed
stores. Stop Hatchling (`sudo systemctl stop hatchling` on a service
install), then retry the command. It confirms the decrypted mapping has
gone before starting the change and excludes new Room admission until it
finishes. This refusal does not cancel the running job or erase its files.

**Use `sudo hatchling-broker backup` and `sudo hatchling-broker restore` where you can** ([Back up, restore, and start over](backup-and-reset.md)). What follows is the way by hand, and it does less.

To back up, copy every path under **Your data** while the broker is stopped, so no store is part-written. Back up each store whole, `.store-key` included. Keep the master key, or the keyring with what opens it, apart from the stores: the stores alone are ciphertext, and the key alone opens nothing that isn't there.

To restore, put each path back where its setting points, mode `0700` for directories and `0600` for files, and start the broker. Run as root, the broker gives the vault, its key and its keyring back to `hatchling-keeper` itself, and everything else it keeps back to `hatchling-broker`. A store from before a `rekey-vault` needs the key from before it.

**By hand, everything comes back as the copy has it.** `hatchling-broker restore` stops every script on your schedule, and keeps today's usage limits, blocked sites and pause; putting the files back does neither. So a script you've removed since runs again when it's due, a site you no longer allow is allowed, one you've blocked since isn't, and your limits and what's been counted toward them are the copy's. To keep today's limits and counts, leave `<scheduler dir>.usage/` as it is today and don't put the copy's in its place. Once the broker runs, look through Schedules, your sites and your limits in the app.

## Uninstall

Stop the broker, run `hatchling-broker clean`, then delete every path set under **Your data** that Hatchling owns (not your projects under `HATCHLING_HARNESS_ROOTS`), and the binaries. If you fetched the speech models, `sudo hatchling-broker voice off` takes them away first, and leaves `/usr/local/share/hatchling` empty if nothing else is in it. An empty lock, `/run/hatchling-voice.lock`, stays until the machine restarts. Those apart, the broker writes no files outside the paths you configure and `$TMPDIR`. (A delegated cgroup, `HATCHLING_CELL_CGROUP`, is kernel state, not files on disk; the broker removes each cell's.)

What the installer and a command of yours put elsewhere stays until you remove it:

- **`/etc/wsl.conf`**, if you ran `windows-seal on` in a WSL distro of your own. Run `sudo hatchling-broker windows-seal off` first, before you remove the binaries: it opens the distro to Windows again, from its next start, and leaves the rest of the file.
- **The settings,** `/etc/hatchling`: `hatchling.env`, and the copies an update kept beside it (`hatchling.env.before-<date>`).
- **Backups** you made with `hatchling-broker backup`: in `/var/lib/hatchling-backups`, unless you named another place.
- **Ollama's window,** `/etc/systemd/system/ollama.service.d/zz-hatchling-context.conf`, if the installer gave your Ollama a larger one. Without it, Ollama goes back to its own once it's restarted.
- **The users,** and what makes them and the data folder: `/etc/sysusers.d/hatchling.conf` and `/etc/tmpfiles.d/hatchling.conf`. The users are `hatchling-broker`, `hatchling-keeper`, `hatchling-egress`, `hatchling-fetch`, `hatchling-cell` and `hatchling-room`. Remove the two files first, or the next boot can make them again.
- **`cryptsetup-bin`,** a package the installer adds for the agent's computer where it isn't there yet. Other software may use it too.

On an install from `scripts/install.sh`, once the services and the binaries are gone ([Uninstall](install.md#uninstall)), this removes what's left. **It deletes your data for good**, your vault, conversations and memory among it, so back up first what you want to keep:

```bash
sudo rm -rf /var/lib/hatchling /etc/hatchling
```

```bash
sudo rm -f /etc/sysusers.d/hatchling.conf /etc/tmpfiles.d/hatchling.conf /etc/systemd/system/ollama.service.d/zz-hatchling-context.conf
```

```bash
for user in broker keeper egress fetch cell room; do sudo userdel "hatchling-$user"; done
```

```bash
sudo systemctl daemon-reload
```

## On WSL2

Deleting files inside Linux doesn't shrink WSL2's virtual disk on Windows: it only grows. **Hatchling Tools → Free up disk space** compacts it: [Freeing disk space](windows.md#freeing-disk-space). To do it by hand, see [Disk usage](testing-on-wsl2.md#disk-usage).
