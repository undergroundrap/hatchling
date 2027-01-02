# Back up, restore, and start over

Hatchling is yours to copy, bring back, and wipe. All of this runs on the machine, as root: no agent can reach it.

## Two separate things

Hatchling keeps two kinds of thing apart, and changing one doesn't touch the other:

- **What the agent has:** its conversations (the main chat and every side chat), memory, goals, schedules and what it made. `reset` clears this.
- **Who can open the vault:** your security keys, backup codes and PIN. `vault-keyring` changes this: see [security keys](security-keys.md).

Your usage limits, and what's been counted toward them, are yours and not the agent's: only `reset everything` clears them.

So you can wipe the agent and keep using the same security key, or change your keys and lose nothing the agent knows. Only `reset everything` crosses the two.

## Back up

```bash
sudo hatchling-broker backup
```

One sealed file lands in `/var/lib/hatchling-backups`, and the newest five are kept. Name a file to put it elsewhere, such as a USB drive:

```bash
sudo hatchling-broker backup /media/usb/hatchling.backup
```

**The file opens with what opens your vault today:** a security key and its PIN, a code from your [authenticator app](authenticator.md), or a backup code. At the key file tier, it opens on this machine, as the key file isn't in it. To move to another machine, protect the vault with a security key or make backup codes first: `sudo hatchling-broker vault-keyring backup-codes`.

Nothing inside can be read or changed without that, so a copy on a USB drive is safe to keep.

The service stops while it's copied, and starts again after. With a security key, that means unlocking it again.

No broker may run beside a backup, a restore or a reset: each would copy, clear or replace stores the broker is still writing. So once the service is stopped, each checks that no broker still serves, such as one you started by hand with `sudo hatchling-broker`, and refuses if one does, changing nothing: stop it, then run the command again. None can start while one runs. `lock` refuses the same way, since a broker still running holds the vault's key.

## Restore

```bash
sudo hatchling-broker restore /media/usb/hatchling.backup
```

It opens the whole backup and checks it before it touches anything. **It replaces what's there now,** but for your usage limits, the sites you've blocked or no longer allow, and a pause that's on ([below](#what-stays-as-it-is-today)). A backup keeps the keys of its day: if you've changed keys since, use one of those, or a backup code from then.

The list of addresses the agent opened on sites you allowed for a day or always is in a backup too, and comes back as the backup has it. A backup from before 0.14 has none, so the list starts empty.

Your messages that the agent can search are in a backup, sealed like the rest. So an older backup also brings back the ones you've deleted since, as it does memories. The same goes for what a separate side chat remembered for itself: it goes with the chat, and a backup from before brings back both.

The agent's room disk, its encrypted workspace, isn't in a backup. A restore tests the restored vault's key against the room disk that's there: if it opens it, the room disk stays, and it's today's, not the backup's; if it doesn't (the vault's key changed since that backup), the room disk is wiped, and restore says so.

**Schedules and hooks come back as the backup has them, ones you've removed since included,** and restore says so. A hook is what starts on an event. Look through Schedules in the app after a restore, and remove what you no longer want. It shows a hook only while it's on hold. Every script on your schedule comes back stopped, until you start it again. The notes of where your schedules' runs got to aren't in a backup, and a restore clears those that are there.

### What stays as it is today

Where today's stores are there, restore keeps these, and says what it kept:

- **Your usage limits and what's been counted toward them** stay today's. A day that only the backup has a count of comes back with it.
- **A limit on spending** is added when today's limits set none, as the backup's choice of model comes back too, and may be one you pay for. It's the backup's. If that has none either, and its model is paid for and today's isn't, it's $100 a month, as when you switch to such a model yourself.
- **A site you've blocked** stays blocked, beside the ones the backup blocks. The list holds 100: when it's full, today's stay, and restore says how many of the backup's didn't fit. One you've unblocked since is blocked again, if the backup blocks it: unblock it in Permissions, under Websites.
- **A site you allowed for a day or always** is allowed again only if you still allow it today, and the way you do today: for a day or always. One you've allowed since the backup isn't allowed any more: the agent asks you first.
- **A pause that's on** stays on. When the backup was made during a pause and you've resumed since, Hatchling comes back paused, and restore says so: resume it again.

With nothing of today's there, as on a new machine or after `reset everything`, all of these come back as the backup has them, with the $100 a month added if its model is paid for, no limit on spending is set and this machine's own model isn't paid for.

Stores that can't be read don't stop a restore, and it says what it did instead:

- **Your limits can't be read:** the backup's hold. If it has none to use, today's file stays as it is, and Hatchling calls no model until you set your limits again. The same goes when today has no limits and the backup's can't be read.
- **Your blocked sites can't be read:** the backup's blocks hold, so block again what you've blocked since. A backup from 0.13.0 or before has none, so then no site is blocked until you block it again. If the backup's can't be read either, the agent can't open any site, and `sudo hatchling-broker doctor` says how to mend that.
- **Your blocked or allowed sites can't be read:** no site is allowed any more, and the agent asks you for each.
- **The pause can't be read:** Hatchling is paused until you resume it.

Today's lists of sites and today's pause are sealed under today's vault key. If that key has changed since the backup, they can't be read with the backup's.

## Start over

```bash
sudo hatchling-broker reset conversation
```

Each level asks you to confirm, and takes a backup first:

| Command | Clears | Keeps |
| --- | --- | --- |
| `reset conversation` | The main chat and every side chat, their names too, what a separate chat remembers for itself, everything you wrote in earlier conversations that the agent could still search, and the notes that go by the main chat's exchanges: when you last cleaned up your memory, and how far the nightly run read, with its last report; the notes of where your schedules' runs got to; the agent's computer's room disk is closed, and keeps its files | Everything else, a file that waits for your yes included |
| `reset agent` | The main chat and every side chat, what you wrote in earlier conversations, memory, goals, schedules and what it made, its room disk, the files it handed you (the Library), any file of yours that waits for your yes, and the list of addresses it opened on sites you allowed for a day or always included; every skill is off until you turn it on again | Your API keys, sign-ins, security keys and backup codes, the sites you allowed or blocked, and your usage limits with what's been counted toward them |
| `reset everything` | All of that, your API keys and sign-ins, the sites you allowed and those you blocked for good, your usage limits with what's been counted toward them, the output gate's log and your overrides of it, and the keyring | Your settings, the programs you approved for coding tools, the skills you added and your trust in their makers (you turn each skill on again), what the agent delivered to your workspace, and your backups. Security keys aren't changed |

Use `--yes` to skip the question in a script. Use `--no-backup` if you can't open the vault to back it up, which is what to do when your keys and codes are all gone.

A store is Hatchling's own directory. Run as root, as they are on an install, `reset` and `restore` first hand what's in a store to Hatchling's service user, so they clear it of everything in it, whoever made it, along with what a crash left behind. **Don't keep files you want inside a store.** A link where a store should be stops them, and they name it: look at it, and remove it yourself if it's yours to lose. A link inside a store is removed, and what it points at is left alone.

After `reset everything`, set your keys up again as on a new install. **Never reset a security key to start fresh:** it isn't needed, and it wipes the key's passkeys for everything else.

## Throwaway use

To use Hatchling like a VM you can always throw away, keep a clean backup and restore it, or reset:

```bash
sudo hatchling-broker reset agent --yes
```

On WSL, the real nuke is the distro itself, which takes everything in it:

```powershell
wsl --unregister <your distro>
```
