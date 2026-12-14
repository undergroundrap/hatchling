# The soak

Hatchling is meant to run for months. The soak ([WO-072](workorders/workorder-072-compressed-soak.md), [#1084](https://github.com/undergroundrap/hatchling/issues/1084)) checks that nothing about it grows with use until it falls over: memory, processes, threads, open files, what it keeps on disk, how much it sends the model, and how much work each operation costs.

Running an install for real months isn't practical, and most of what grows does so with use, not with hours. So the soak plays a month of an owner's use in an hour or two, on a throwaway install, with a scripted model that costs nothing. It judges each measure against the number of operations done, so a slow machine judges the same as a fast one.

## What it does

Each round is what an owner does, mostly chats:

- three new conversations, each with a message more;
- two commands on the agent's computer, which write a file and read it back (into twenty slots, overwritten in turn);
- a file the agent makes and hands over, kept in the Library;
- something to remember;
- a schedule made and cancelled.

Every fifth round it forgets all that's remembered and clears the files handed over out of the Library, as an owner must before the Library fills, and every tenth it restarts the service. A schedule that fires every minute runs the whole time, so scheduled work goes on beside the owner's. After the last round, the install is left alone for ten minutes to measure what that costs.

After each round it measures, as root:

| Measure | Where from |
| --- | --- |
| each service's memory | its cgroup's `memory.current`, the groups under it included |
| its processes, threads and open files | every process in its cgroup and the groups under it (the broker's cells and the Room are in groups under the broker's) |
| its CPU time and context switches | the same processes; judged per 1000 operations, so work that slows as data builds up is caught |
| each entry of the state folder on disk | what the entry holds, not counting a disk mounted under it |
| what the model was sent | the bytes of the latest new conversation's first request |

## How it's judged

`bench/hatchling_bench/soak.py` splits the samples into quarters by operations done and takes each quarter's median, so one noisy sample moves nothing. A measure fails, naming itself and by how much it grew, if:

- it grew in the last quarter by more than its floor, and by more than half what it grew in the first quarter: it kept growing; or
- any sample went over its hard limit (the number of processes).

A measure that grew early and then held (a cache filling, a store made on first use) passes. The owner's own data grows with use by design, so each entry on disk may grow by a stated amount per 1000 operations, and only growth beyond that is judged.

The floors and allowances in `rule_for` are set from the first run in CI, each well above what that run moved by: memory 8 MiB, threads 4, open files 8, CPU 3 s and context switches 5000 per 1000 operations, and 64 KiB for each entry on disk, which is measured exactly. The scheduler's store may grow by 1 MiB per 1000 operations, as its Review queue holds up to 256 proposals, more than a run makes. A change that makes one of these wrong says so, with the run that shows it.

Growth already found is listed in `KNOWN` with its open issue: it's still measured and reported (`KNOWN #n`), but doesn't fail the run. When the fix lands the report says `HELD #n`, and the entry goes. The first run found two, both audit trails that nothing cuts back: the activity log ([#1216](https://github.com/undergroundrap/hatchling/issues/1216)) and the vault's access log ([#1217](https://github.com/undergroundrap/hatchling/issues/1217)).

## What it doesn't cover

What the clock drives, not use: idle and time limits, schedules that fire hours apart, retention by age, the memory loop's cadence. Each is listed in WO-072's evidence with how it's covered instead: a setting a test may shorten, or a test of its own. A real long run, of days, is done once before 1.0 to check the compressed one holds.

## Running it

It installs Hatchling, so only on a throwaway machine, as root (it refuses where Hatchling is installed):

```sh
cd bench
sudo python3 -m hatchling_bench soak --release DIR --log install.log --out soak.json --rounds 150
```

`--against` an earlier run's record says each measure's change from it. The `soak` workflow runs it on each release's pull request, on a change to the soak, and on demand, with the last release's record from `docs/evidence/soak/`.
