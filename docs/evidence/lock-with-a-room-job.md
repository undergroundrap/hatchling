# Evidence: `lock` with a job running in the Room, on a vault security keys protect (WO-044)

What `lock` does to work running in the agent's computer, on a real
install whose vault opens only with a security key and its PIN: the item
of [WO-044](../workorders/workorder-044-the-rooms-work-outlives-a-restart.md)
that only such an install can prove. [real-install-drill.md](real-install-drill.md)
left it open, since its vault opened with a key file and `lock` refused.

| | |
|---|---|
| Build | the release workflow's dry run for `d7359bfb` (run 49577484522, its second attempt), `main` as it stood. Its *reproducible builds* job failed for aarch64 alone, whose two copies were built on different runner images (#537); the two x86_64 copies were byte-identical |
| Date | 2026-12-15 (UTC) |
| Machine | x86_64, Windows 11 Home, WSL 2, kernel 6.6.87.2, cryptsetup 2.8.4 |
| Install | the maintainer's own, made from a release in a terminal and updated by hand since. This time from that run's artifacts, with `scripts/install.sh --from <dir> --keep-model --unverified`, as [updating.md](../updating.md#from-your-own-build-or-one-from-ci) says. `doctor` found nothing wrong |
| Vault | opens with two security keys; unlocked with one and its PIN before each try |
| Model | a local model through Ollama, as the install uses every day |

This record changes no code.

## The files

The run's `build-x86_64-unknown-linux-gnu-a`, `ui-a` and
`room-image-verified` artifacts. Each of the five programs and the app
had the SHA-256 the run's *reproducible builds* job printed for both its
copies, `build-info` named commit `d7359bfb`, and the copies in the
distro matched a `SHA256SUMS` made of them. The installer was
`git archive d7359bfb`. Its Room image was checked against its root hash
and installed.

## The drill

A script run as root had the owner's account ask the agent, on the local
chat through the API socket, to run
`sh -c 'echo started; sleep 75; echo finished'` in its computer, waiting
up to 150 seconds. Once `sleep 75` ran (a process whose whole command
line is that, so not the agent's own), the script waited five seconds and
ran `hatchling-broker lock`. About every 0.2 seconds it noted the
service's state, the room disk's mount and mapping, and whether the job
lived.

| Time (UTC) | |
|---|---|
| 17:06:18.98 | The message is accepted; the run starts |
| 17:06:31.93 | The run's step is `room` |
| 17:06:32.59 | `sleep 75` runs, as `hatchling-room` |
| 17:06:37.61 | `hatchling-broker lock`, the job 5 seconds in |
| 17:06:37.62 | systemd stops the service: the Room supervisor exits on SIGTERM (status 143), and the chat's stream ends |
| 17:06:37.73 | The service's stop step: `hatchling-broker room-disk close: closed`. Then the service is stopped |
| 17:06:37.78 | The service is started again; `lock` exits 0, having said *Locked* |
| 17:06:37.82 | The first sample after: no mount, no room disk mapping, no job |
| 17:06:37.85 | The broker logs that the vault is locked, waiting for an unlock |

What it says, whole:

```text
(with the service's settings, from /etc/hatchling/hatchling.env)
Locked. The agent and its schedules are stopped, and its room disk closed, until you unlock it: sudo hatchling-broker unlock
```

So `lock` **ends** work running in the Room rather than holding it off:
stopping the service ends the run, and the Room with it. The service's
stop step closed the room disk. `lock`'s own close, which runs after the
service has stopped, found nothing open; it logs nothing, but `lock`
says *Locked* only once it succeeds and the disk is confirmed closed
(`lock_with`), so the disk was closed before *Locked*. What it says
covers the job as part of the agent stopped; it doesn't name a job it
ended.

A first try went the same way. Its job check matched the agent's own
process, whose command line holds the task's words, so `lock` ran 5
seconds into a run still waiting for its model, before any command: the
service stopped, `room-disk close: closed` at 17:05:09.076, and `lock`
exited, having said *Locked*, by 17:05:09.142.

## After the unlock

Unlocked with the key and its PIN, each run the lock cut off was a
receipt, sealed under the vault's key, as slices 1b and 2 made it:

- the owner's Activity has one `run_interrupted` event for each, timed
  when it was unlocked: `"lost":0` for the first try's run, which had
  run nothing, and `"lost":1` for the drill's;
- the broker's log says *a chat run never finished: Hatchling stopped
  while it answered* for each.

Asked on the chat about the command by its words (*answer from what you
were told about it, without running anything*), the agent answered that
it ended **lost**, the broker having stopped the run before it could
print `finished`. It added that it had printed `started`: the receipt
doesn't hold a command's output, so that part is the model's, not
checked.

## Residual

- A Room the service's stop cuts off leaves its image's dm-verity
  mapping and the two loop devices under it, until the kernel restarts:
  the spawner closes them when a Room ends, and one that ends with the
  spawner loses its handle. Four were there after the drill, none in
  use: the drill's own and three from earlier Rooms. They hold nothing
  of the owner's. [#1237](https://github.com/undergroundrap/hatchling/issues/1237).
- A physical machine's reboot with a key-protected vault wasn't done.
  The distro was stopped before the update, for a snapshot, and came
  back locked, as a Windows restart leaves it.
- The scripts and outputs are with the maintainer's notes.
