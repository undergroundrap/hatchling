# WO-079: A schedule runs a script its owner approved

**Status:** IN-PROGRESS
**Area:** `crates/hatchling-core` (the proposal's file, what a schedule's summary says of its script, one read action), `crates/hatchling-scheduler` (a schedule that is a script's), `crates/hatchling-broker` (the card, the sealed copy, the run by itself in a fresh Room, what's posted), `crates/hatchling-sys` (the copy's place in the Room), `crates/hatchling-agent` (the proposal tool), `frontend/` (the card, and Schedules)
**Issue:** [#1453](https://github.com/undergroundrap/hatchling/issues/1453)
**Trust boundary:** yes <!-- a program runs in the Room with nobody there, on a yes given earlier -->

## Threat model

| Attack | What stops it | What stays open |
|---|---|---|
| The agent changes the script after the yes | The approved bytes are a sealed copy, hashed before every run, and run from a folder the Room can only read | Nothing known |
| A page steers the agent into proposing a bad script | The owner's yes, the whole text on the card, and what the chat had read from outside | An owner who can't read Python goes by the agent's description |
| The script shown isn't the one that runs | One copy is checked, shown, hashed, kept and run. Refused: control characters, invisible ones, those that turn the reading direction, every line end but a line feed, a byte order mark, a first or second line that names an encoding other than `utf-8`, other forms of plain letters that Python takes for those, and a word that has both plain letters and one that may be taken for a plain letter, but for plain letters with an accent anyone sees (ơ, ư, ș, ț and Vietnamese's). The lines are laid out strictly left to right, so letters of a right-to-left alphabet can't change places on the screen, and each letter that may be taken for a plain one is boxed where it stands, in words for a screen reader too. So is a Chinese, Japanese or Korean one in a word with plain letters or digits, where a `ー` or a `ニ` passes for a sign | A whole word in letters that look like plain ones: the owner has to see the box |
| Its file's path poses as Hatchling's words on the card or in the chat | The path is held to the same rule as the script's name: one line, nothing hidden | Nothing known |
| Its file's path looks like another file's, one on the schedule already | A path with a word of plain letters and one that may be taken for a plain letter is refused, as in the script. The card says when a path has other letters | A path all in letters that look like plain ones: the owner has to read that line |
| The same file under another path (`./rain.py`) goes on the schedule beside the first | A path with a `.`, `..` or empty step in it is refused | Nothing known |
| It runs after the owner removed it, or replaced it | The schedule's record is read again right before each try. A removal, a new approval of the same file, a reset and a restore all end one that's running | Nothing known |
| A second approval of the same file leaves the first one running too | The new one takes its place in the same write, and the card says so before the yes | The same script under another file name |
| A restored backup brings back a script the owner had removed, and runs it late | Every script comes back stopped, before the restored store is in place. The restore says how many, and **Needs you** has each | Nothing known |
| Another command, folder or limit is slipped in | There are no arguments. The spawner makes the command itself, from a copy it wrote | Nothing known |
| A module planted in the workspace is imported | Python's isolated mode: the script's folder and the workspace aren't searched | A script that adds the folder to its own path, or runs what it finds there |
| A file it reads changes what it does | No network, no keys, and its output reaches the owner alone | **Open:** the agent can change the files, and the script can spoil them. The card says so each time |
| A process left by a chat meddles with the script, or one of the script's with a chat | A fresh Room before, with no other job in it, and its end as soon as the script ends, whatever files are being read | Files left in the workspace |
| A spawner that's killed leaves the copy where a chat finds it | It's taken out before the next Room starts, with whatever a write that was cut off left of one | Nothing known |
| Its output steers a run, or poses as Hatchling | No model gets it. It's posted under a line of the broker's, as plain text | The owner may believe what it says |
| Its output holds a secret Hatchling keeps | The output gate, as for every scheduled answer | Only what that gate looks for |
| It fails for ever, and what's kept of that blocks other schedules | Three failures in a row stop it | Nothing known |
| It holds up the owner's chat | At most two minutes, and the chat's agent is told why it waits | A wait of up to two minutes |
| A scheduled run, a hook's or a subagent gets a computer by this door | They're refused every Room request as before, and can't propose a script | Nothing known |

## Problem

The agent can write a script with its owner in a chat, and can't run it on Monday. A run with nobody there has no computer. That stays right for commands the agent thinks up: nobody is there to see them. It's too much for a script the owner has read whole and wants run every week, the same each time.

## Scope

**In scope:**
- **One approved Python file, run by the broker itself.** No model takes part, before or after. In a chat, `schedule_propose` may name one file under `/workspace`: UTF-8, at most 16 KiB, with no arguments.
- **One copy.** The broker takes the file once. That copy is checked, shown on the card, hashed, sealed with the schedule on a yes, and run. A file changed in the workspace since changes nothing: the approved copy runs, and the owner is told that the file is different now, once for each change.
- **One script of a file.** A yes for a file that has a script on the schedule already replaces that one, and the card says when it was approved and when it runs.
- **What the yes binds:** the script's bytes by hash and length, the command, the folder, the limit of two minutes, the time, and the one permission: to post in the owner's chat.
- **Alone in a fresh Room.** The Room's session is ended first, the script runs as its only job, and the session is ended after. It waits while a chat's run or a command is going. A command a chat asks for meanwhile waits in line.
- **What it printed goes to the owner's chat,** at most 8 KiB, under a line of the broker's. Nothing printed and ended well posts nothing.
- **Three failures in a row stop it** until the owner runs it again. Pause stops it while it runs. One that had ended by itself when the pause came, by a signal of its own too, is told as it ended with what it printed, and one that only waited is told as not started. A stop half way holds it, as any schedule's run of unknown outcome. A time missed while Hatchling was off runs once, late. One that was to run once and failed, or was paused, isn't kept: the owner is told that it won't run again, and how to have it run.
- **In the app:** the card with the whole script; in Schedules, which are scripts, the last result, the script to read, **Run again** when it has stopped, and **Remove**.

**Not in scope:** arguments, several files, other languages, a model that reads the output, hooks and subagents, a command that wasn't approved, which files a run changed, and a new version of a script on the same schedule. The way to change a script is to propose it again.

## Acceptance criteria

- [ ] An approved script runs at its time with no app open, and what it printed is in the owner's chat. No model is called and no agent cell is started.
- [ ] The bytes on the card, in the store and in the Room are the same.
- [ ] A script with a control character, an invisible one, one that turns the reading direction, bytes that aren't UTF-8, or 16,385 bytes makes no card. Nor does one that Python would read by another encoding, or one with letters dressed as others, in it or in its path.
- [ ] The card and **Show script** lay every line out left to right, whatever its letters, and box each letter that may be taken for a plain one, an East Asian one beside plain letters or digits too.
- [ ] A card for a file that has a script on the schedule says so, and the yes leaves one of them.
- [ ] A script removed, replaced or reset while it waits never runs, and one that's running ends.
- [ ] After a restore every script is stopped until the owner starts it.
- [ ] The card holds the whole script with line numbers, when it runs, what it may do at most, and what it can't promise. When the chat had read from outside, it says so.
- [ ] A yes for one script never schedules another: a decision on a card whose script isn't the one waiting is refused.
- [ ] A stored script with a byte changed, a missing one, and one that doesn't match its schedule start nothing, and the owner is told.
- [ ] After the workspace's file is edited or deleted, or made a link, the approved bytes run, and the result says the file is different or gone.
- [ ] `import helper`, with `helper.py` beside the original and in the working folder, fails and runs nothing of it.
- [ ] No other job is in the Room while the script runs. A process left by a chat's command isn't there when it starts, and one the script leaves isn't there for the next chat.
- [ ] No job in the Room can write, rename or remove the approved copy, and a chat that starts meanwhile doesn't take it away.
- [ ] While a chat's run is going, a due script waits, unclaimed, and then runs once. Something else in the Room holds it up for an hour at most: then it isn't run that time, which is no failure. While a script runs, a chat's command waits, is told why, and runs after it.
- [ ] A pause ends a script that's running. What one printed that had ended by then isn't lost, and one that hadn't started is told as that. A broker stopped half way holds the schedule and doesn't run it again by itself.
- [ ] With the Room's disk full, nothing starts and the owner is told.
- [ ] The third failure in a row stops the schedule. The owner's **Run again** starts it.
- [ ] Nothing a script printed is in a later run's input.
- [ ] A scheduled run, a hook's and a subagent are still refused every Room request, and can't propose a script.
- [ ] A schedule stored before this loads as it did, without a script.
- [ ] A schedule that is a script's keeps its place: a change of place is refused. Its only permission is to post to the owner's chat.
- [ ] Neither the log nor Activity holds the script's text or what it printed.
- [ ] Removing the schedule removes the sealed copy, and nothing runs after.
- [ ] Only the owner can read a schedule's script back.

## Gates

All must pass before the WO closes:

- [ ] `bash scripts/check.sh` green (fmt, clippy with `-D warnings`, build, tests, seed check, `cargo deny`), on the pinned toolchain (`rust-toolchain.toml`) **and** the 1.85.0 MSRV (`RUSTUP_TOOLCHAIN=1.85.0 bash scripts/check.sh`).
- [ ] Real-cell tests ran rather than skipped: the gate run with `HATCHLING_REQUIRE_CELL=1`, on a Linux 5.11+ kernel with unprivileged user namespaces (or WSL2).
- [ ] **Mutation, kill floor 1.0:** `scripts/mutant-run.sh --base <base commit> -- <each changed .rs file>`.
- [ ] `cd frontend && npm ci && npm run check`.
- [ ] The schema and the app's types generated from it are committed.
- [ ] Docs that describe the changed behavior are updated in the same change: `docs/arch/trust-boundary.md`, `docs/arch/protocol.md`, `docs/local-api.md`, `docs/skills.md` and `your-security.md`.

## Evidence

Filled in at close.

## Notes

- **Why the workspace's copy isn't refused when it's different:** then any later edit, or a page that talks the agent into one, costs the owner their Monday. The yes was for the bytes, and those run.
- **Where the copy runs from:** the Room's skills folder, which root writes and the Room mounts read-only. It has one place, `.approved`, a name no skill can have, so the skills' own clean-up never touches it. The spawner writes it once the Room is up and takes it out when the Room is down.
- **Why the card doesn't scan the script for calls that run other code:** a scan would miss some and make the rest look safe. The card has one fixed line instead.
- **An older broker** that reads a script's schedule drops the field it doesn't know. It would give a model what the record has for a task, with permission to post to the chat and nothing more. That's one fixed sentence of the broker's, which asks for nothing but to tell the owner that this version can't run the script. The name, which the agent chose, is kept with the script, so it's dropped too, and the permissions stay that small. It doesn't know that a script was stopped either: one that failed three times, or came back from a backup, is due there at once, as such a task. (0.13.0's source was read for this: the store opens, the sealed script stays in it unread, and Activity skips the lines of scripts' runs.) The newer broker, back again, finds a sealed script whose schedule names none: it runs nothing, tells the owner once, without a name as that was lost too, and takes the schedule off.
- **What Python reads differently** was tried with Python 3.13, file by file: a coding line it honours (`utf-7`, `unicode_escape` and `raw_unicode_escape` make code of a comment), a carriage return as a line end, a byte order mark, names it compares in another form (NFKC), and a zip archive behind the text. Each that made the file run as something other than what's shown is refused.
- **`-u`:** Python holds back what it prints to a pipe, and a script stopped at its limit would lose it.
- **The spawner looks at the script too,** by the same rule as the card, as the last before it's in a Room.
- **No new state and no new kind of permission** is in the stored record: a record that can't be read stops every schedule.
- **Later:** which files changed; a new version shown as what changed; data files bound to their hash; other languages; a model that reads the output with no permission but to answer.
