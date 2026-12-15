# Evidence: `lock` with a job running in the Room, on a vault security keys protect (WO-044)

What `lock` does to work running in the agent's computer, on a real
install whose vault opens only with a security key and its PIN: the item
of [WO-044](../workorders/workorder-044-the-rooms-work-outlives-a-restart.md)
that only such an install can prove. [real-install-drill.md](real-install-drill.md)
left it open, since its vault opened with a key file and `lock` refused.

| | |
|---|---|
| Build | the release workflow's dry run for `d7359bfb` (run 49577484522, its second attempt, whose two x86_64 builds were byte-identical), `main` as it stood |
| Date | 2026-12-15 (UTC) |
| Machine | x86_64, Windows 11 Home, WSL 2, kernel 6.6.87.2, cryptsetup 2.8.4 |
| Install | the maintainer's own, made from a release in a terminal and updated by hand from that run's artifacts with `scripts/install.sh --from <dir> --keep-model --unverified`, as [updating.md](../updating.md#from-your-own-build-or-one-from-ci) says. `doctor` found nothing wrong |
| Vault | opens with two security keys; unlocked with one and its PIN before each try |
| Model | a local model through Ollama, as the install uses every day |

This record changes no code.

## The files

The run's `build-x86_64-unknown-linux-gnu-a`, `ui-a` and
`room-image-verified` artifacts. Each program's and the app's SHA-256
was the one the run's *reproducible builds* job printed for both its
copies, and `build-info` named commit `d7359bfb`. The installer came
from `git archive d7359bfb`. Its Room image was checked against its root
hash and installed.

## The drill

A script, as root, asked the agent on the local chat through the API
socket to run `sh -c 'echo started; sleep 75; echo finished'` in its
computer, waiting up to 150 seconds. Once `sleep 75` ran (a process whose
whole command line is that, so not the agent's own), it waited five
seconds and ran `hatchling-broker lock`. Five times a second it noted the
service's state, the room disk's mount and mapping, and whether the job
lived.

| Time (UTC) | |
|---|---|
| 17:06:18.98 | The message is accepted; the run starts |
| 17:06:31.93 | The run's step is `room` |
| 17:06:32.59 | `sleep 75` runs, as `hatchling-room` |
| 17:06:37.61 | `hatchling-broker lock`, the job 5 seconds in |
| 17:06:37.62 | The service stops; the Room supervisor exits on SIGTERM (status 143); the chat's stream ends |
| 17:06:37.73 | `hatchling-broker room-disk close: closed`, then the service stopped |
| 17:06:37.78 | The service started again, locked; `lock` exits 0 |
| 17:06:37.82 | The first sample after: no mount, no room disk mapping, no job |

What it says, whole:

```text
(with the service's settings, from /etc/hatchling/hatchling.env)
Locked. The agent and its schedules are stopped, and its room disk closed, until you unlock it: sudo hatchling-broker unlock
```

So `lock` **ends** work running in the Room rather than holding it off:
stopping the service ends the run, and the Room with it. The room disk
is closed and confirmed closed before `lock` says *Locked*. What it says
covers the job as part of the agent stopped; it doesn't name a job it
ended.

A first try, made by mistake 5 seconds into a run that was still waiting
for its model, before any command, went the same way: the service
stopped, `room-disk close: closed` at 17:05:09.076, *Locked* by 17:05:09.142.

## After the unlock

Unlocked with the key and its PIN, each run the lock cut off was a
receipt, sealed under the vault's key, as slices 1b and 2 made it:

- the owner's Activity has one `run_interrupted` event for each, timed
  when Hatchling came back: `"lost":0` for the first try's run, which
  had run nothing, and `"lost":1` for the drill's;
- the broker's log says *a chat run never finished: Hatchling stopped
  while it answered* for each.

Asked on the chat what happened to the command (*answer from what you
were told about it, without running anything*), the agent answered that
it ended **lost**, the broker having stopped the run before it could
print `finished`. It added that it had printed `started`: the receipt
doesn't hold a command's output, so that part is the model's, not
checked.

## Residual

- The Room image's dm-verity mapping stays after the Room ends, and after
  `lock`: four were there after the drill, none in use, the one made for
  this image as the drill's Room started and three from images earlier
  updates replaced. None is the room disk, and the image holds nothing of
  the owner's, but one is left behind for each image an install has had.
- A physical machine's reboot with a key-protected vault wasn't done;
  stopping the distro, as a Windows restart does, was, by the update
  itself.
- The scripts and outputs are with the maintainer's notes.
