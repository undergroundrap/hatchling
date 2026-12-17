# The soak

Hatchling is meant to run for months. The soak ([WO-072](workorders/workorder-072-compressed-soak.md), [#1084](https://github.com/undergroundrap/hatchling/issues/1084)) checks that nothing about it grows with use until it falls over: memory, processes, threads, open files, what it keeps on disk, how much it sends the model, and how much work each operation costs.

Running an install for real months isn't practical, and most of what grows does so with use, not with hours. So the soak plays a month of an owner's use in an hour or two, on a throwaway install, with a scripted model that costs nothing. It judges each measure against the number of operations done, so a slow machine judges the same as a fast one.

## What it does

Each round is what an owner does, mostly chats:

- three new conversations, each with a message more;
- two commands on the agent's computer, which write a file and read it back (into twenty slots, overwritten in turn);
- a file the agent makes and hands over, kept in the Library (written into the same twenty slots);
- something to remember;
- a schedule made and cancelled.

Every fifth round it forgets all that's remembered and clears the files handed over out of the Library, as an owner must before the Library fills. Every tenth round of the run's first third it restarts the service; after that it runs on without one, so the half that's judged sees what a service gathers, which a restart would empty. A schedule that fires every minute runs beside the owner's use. After the last round it's cancelled, and the install is left alone for ten minutes to measure what it costs by itself.

The schedule's runs reach the model as the owner's do, and a soak in which fewer than one every two minutes did fails: scheduled work that only fails isn't what an owner has. A restart that finds a run still going holds its schedule, as it can't say how the run ended, so the soak lets it go on, as an owner would.

The run stops, saying where, if an answer doesn't come, a service stops running, or it's told to stop (the workflow's time limit): the record so far is still written, marked as stopped.

After each round it measures, as root:

| Measure | Where from |
| --- | --- |
| each service's memory | its cgroup's `anon` in `memory.stat`, the groups under it included: what its processes hold, not the kernel's cache of files they wrote, which is let go when memory is wanted |
| its processes, threads and open files | every process in its cgroup and the groups under it (the broker's cells and the Room are in groups under the broker's) |
| its CPU time | its cgroup's `usage_usec` in `cpu.stat`, which keeps what processes that ended used (each command's cell); judged per 1000 operations, so work that slows as data builds up is caught |
| its context switches | every thread of the processes running at the sample; judged per 1000 operations |
| each entry of the state folder on disk | what the entry holds; a disk mounted under it (the agent's) is measured apart as what's in use on it, `disk <entry> inside` |
| what the model was sent | the bytes of the latest new conversation's first request |

## How it's judged

`bench/hatchling_bench/soak.py` splits the samples into quarters by operations done and takes each quarter's median, so one noisy sample moves nothing. A measure fails, naming itself and by how much it grew, if:

- from the third quarter to the last it grew by more than its floor per 1000 operations: it kept growing; or
- any sample went over its hard limit (the number of processes).

A measure that grew early and then held (a cache filling, a store made on first use) passes, however much it grew early: only the end of the run is judged, so early growth can't excuse growth late. The floors are per 1000 operations, so a short run is held to the same as a long one. The owner's own data grows with use by design, so each entry on disk may grow by a stated amount per 1000 operations, and only growth beyond that is judged. An entry made during the run counts as holding nothing before it was.

The floors and allowances in `rule_for`, each per 1000 operations, are set from the runs in CI, each well above what they moved by: memory 8 MiB, processes 4, threads 8, open files 16, CPU time 4 s, context switches 10000, what the model is sent 8 KiB, and 128 KiB for each entry on disk, which is measured exactly. For CPU time and context switches, already counted per 1000 operations, the floor is how much that count may rise. The scheduler's store may grow by 1 MiB per 1000 operations, as its Review queue holds up to 256 proposals, more than a run makes. The trace store may grow by 3 MiB, up to 8 MiB: it keeps the last 200 runs, more than the schedule's fire in a soak, and a chat's only until the next chat. A change that makes one of these wrong says so, with the run that shows it.

Growth already found is listed in `KNOWN` with its open issue: it's still measured and reported (`KNOWN #n`), but doesn't fail the run. When the fix lands the report says `HELD #n`, and the entry goes. The first run found two, both audit trails that nothing cut back: the activity log ([#1216](https://github.com/undergroundrap/hatchling/issues/1216)) and the vault's access log ([#1217](https://github.com/undergroundrap/hatchling/issues/1217)). Each is now kept within a bound, 16 MiB and one older copy, which a run doesn't reach: the activity log, measured with its older copy, may grow by 4 MiB and the vault by 512 KiB per 1000 operations (2.8 MiB and 0.33 MiB in CI), and each fails past its bound. That the bound holds is shown by the broker's own tests.

## What it doesn't cover

What the clock drives, not use: idle and time limits, schedules that fire hours apart, retention by age, the memory loop's cadence. Each is listed in WO-072's evidence with how it's covered instead: a setting a test may shorten, or a test of its own. A real long run, of days, is done once before 1.0 to check the compressed one holds.

## Running it

It installs Hatchling, so only on a throwaway machine, as root (it refuses where Hatchling is installed):

```sh
cd bench
sudo python3 -m hatchling_bench soak --release DIR --log install.log --out soak.json
```

It plays 150 rounds unless `--rounds` says otherwise. `--against` an earlier run's record says each measure's change from it. The `soak` workflow runs it on each release's pull request, on a change to the soak or what it drives the install with, and on demand, against the last release's record from `docs/evidence/soak/` (not the release's own, nor a pre-release's).
