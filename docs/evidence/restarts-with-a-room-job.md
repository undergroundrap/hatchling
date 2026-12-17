# Evidence: the spawner, the Keeper and the egress authority killed, and the service restarted, with a job running in the Room (WO-044)

What becomes of work running in the agent's computer when Hatchling
stops without warning, on a real install whose vault opens only with a
security key: the rest of what
[lock-with-a-room-job.md](lock-with-a-room-job.md) began with `lock`.

| | |
|---|---|
| Builds | the release workflow's dry runs: `a343858d` (run 49879548146) for the spawner's kill, and `90bbf474` (run 49933768706, every job green) for the rest. The four programs installed from the second had the SHA-256 its *reproducible builds* job printed |
| Date | 2026-12-16, 22:14 UTC, to 2026-12-17, 00:37 UTC |
| Machine | x86_64, Windows 11 Home, WSL 2, kernel 6.6.87.2, cryptsetup 2.8.4 |
| Install | the maintainer's own, as in [lock-with-a-room-job.md](lock-with-a-room-job.md), updated with `scripts/install.sh --from <dir> --keep-model --unverified`. `doctor` found nothing wrong |
| Vault | opens with two security keys; unlocked with one and its PIN before each try |
| Model | a small local model through Ollama, as the install uses every day |

## The drill

A script run as root had the owner's account ask the agent to run
`sh -c 'echo started; sleep 75; echo finished'` in its computer. Once
`sleep 75` ran, and about five seconds later, it sent SIGKILL to one of
the service's programs. About every 0.3 seconds it noted the service's
state, the room disk's mount, the kernel's own list of mappings, the loop
devices, and whether the job lived. The last try was
`systemctl restart hatchling` instead, after the agent had also written a
file in its workspace.

| What stopped it | The broker said | Service back after | Room disk | Mappings left |
|---|---|---|---|---|
| The spawner, killed | *the spawner ended, so no cell can start: Hatchling is ending, to be started again* | about 5.5 s | closed by the stop step | the Room image's, with its 2 loop devices |
| The Keeper, killed | *the vault keeper ended, so no secret can be read: Hatchling is ending, to be started again* | about 5 s | closed by the stop step | none |
| The egress authority, killed | *the egress authority ended, so nothing can leave through it: Hatchling is ending, to be started again* | about 5 s | closed by the stop step | none |
| `systemctl restart` | stopped by systemd; the Room supervisor took SIGTERM | at once | closed by the stop step | the Room image's, with its 2 loop devices |

Each kill ended the broker with status 70, and systemd started the
service again (`RestartSec=5s`), locked. The job was gone each time. A
mapping left is of the Room's read-only system image, and holds nothing
of the owner's; the first Room used after the next start closed it, both
times ([#1237](https://github.com/undergroundrap/hatchling/issues/1237)).

The kernel's clock was stepped back by a fraction of a second once
during the egress authority's try, as WSL does to follow Windows, so that
try's times are approximate.

## After the unlock

For each of the four, Activity has one `run_interrupted` event with
`"lost":1`, timed when it was unlocked, and nothing ran again.

The chat showed the owner's message again under *Hatchling stopped before
it answered the message below. It wasn't run again: send it again if you
still want it. Its run had a command running in its computer, which
stopped with it.* That was read after the first, second and fourth. The
chat wasn't read between the third and the fourth.

Asked about the command after the first and the second by its words,
*answer from what you were told, without running anything*, the agent said
it was lost, Hatchling having stopped the run. It added that the command
had printed `started`: no receipt holds a command's output, so that part
is the model's guess.

After the fourth, the file the agent had written before the restart held
the same bytes, and the agent read it back with `cat`. The owner's two
schedules were unchanged.

## What it found

- **Stopped twice before an answer, the chat lost the first unanswered
  message.** The fourth try came straight after the third, and the chat
  then showed only the last message.
  [#1270](https://github.com/undergroundrap/hatchling/issues/1270), fixed
  since: each is shown, in order.
- **A pause just after a scheduled run finished dropped its answer**
  ([#1267](https://github.com/undergroundrap/hatchling/issues/1267)), found
  on `a343858d` and fixed in `90bbf474`. Tried again there: the run's
  session closed at 00:05:04.80, the pause came at 00:05:08.97 and stopped
  no run, the answer wasn't shown for the two and a half minutes the pause
  lasted, and it arrived after the resume.
- The model once said what the file held without opening it, and was
  wrong. Nothing in Hatchling marks an answer its run doesn't back yet:
  [#811](https://github.com/undergroundrap/hatchling/issues/811).

## Residual

- Neither a power cut nor a reboot was tried with a job running: a
  program was killed, not the machine. The reboot is on the list for
  v0.13.0's own install
  ([#1259](https://github.com/undergroundrap/hatchling/issues/1259)).
- The scripts and outputs are with the maintainer's notes.
