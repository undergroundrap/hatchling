"""The compressed soak (WO-072, #1084): a month of an owner's use played in
an hour or two, with what grows measured against the operations done.

Most of what grows over months grows with use: memory per chat, files per
run, rows per memory pass, processes per command. So growth is judged per
operation, not per hour, and a slow machine judges the same as a fast one.

A measure is sampled after each round of operations. The judge splits the
samples into quarters by operation count and takes each quarter's median,
so one noisy sample moves nothing. A measure that grew from the third
quarter to the last by more than its floor, per 1000 operations, kept
growing: it fails, naming itself and how much it grew. One that grew early
and then held (a cache filling, a store made on first use) passes, however
much it grew early, and a run of any length is held to the same floors. A
measure with a `most` fails on any sample over it.

The service is restarted only in the run's first third, so the half that's
judged runs on without one: a restart empties what a service holds (its
memory, processes, threads and open files), and restarts all through the
run would hide what it gathers between them.
"""
import collections
import os
import statistics
import subprocess
import time

from . import promises
from .api import ApiError
from .install import InstallError
from .promises import EVERY_MINUTE, REMEMBER, Broken
from .standin import answer, call


class Rule:
    """How one measure is judged. `floor` is growth per 1000 operations
    too small to count, in the measure's own unit; `most`, if set, is a
    hard limit on any sample. `allowed` is growth per 1000 operations
    that's expected, as the owner's own data and log grow with use: only
    growth beyond it is judged. `known`, if set, is the open issue for
    growth already found: it's reported under that issue and doesn't fail
    the run."""

    def __init__(self, unit, floor, most=None, allowed=0, known=None):
        self.unit = unit
        self.floor = floor
        self.most = most
        self.allowed = allowed
        self.known = known


# What each unit of a measure is called, and how a number of them is said.
UNITS = {
    "bytes": lambda n: f"{n / (1 << 20):.1f} MiB" if abs(n) >= 1 << 20 else f"{n / 1024:.1f} KiB",
    "count": lambda n: f"{n:g}",
    "seconds": lambda n: f"{n:.2f} s",
}


def said(rule, n):
    return UNITS[rule.unit](n)


def quarters(samples, measure):
    """The median of `measure` in each quarter of the run, by operations
    done, and the operations each quarter spans: four (ops, value) pairs,
    or None with too few samples to judge."""
    points = [(ops, values[measure]) for ops, values in samples if measure in values]
    if len(points) < 8:
        return None
    first, last = points[0][0], points[-1][0]
    span = last - first
    if span <= 0:
        return None
    parts = [[], [], [], []]
    for ops, value in points:
        parts[min(3, int(4 * (ops - first) / span))].append((ops, value))
    if any(not part for part in parts):
        return None
    return [(statistics.median(o for o, _ in part), statistics.median(v for _, v in part)) for part in parts]


def judge(samples, rules):
    """What kept growing, or went over its limit: a list of (measure, why),
    empty when every measure held. `samples` is a list of (operations done,
    {measure: value}) in the order taken."""
    broken = []
    for measure, rule in sorted(rules.items()):
        if rule.most is not None:
            over = [(ops, values[measure]) for ops, values in samples
                    if measure in values and values[measure] > rule.most]
            if over:
                ops, value = max(over, key=lambda point: point[1])
                broken.append((measure, f"{said(rule, value)} after {ops} operations, over its limit of "
                                        f"{said(rule, rule.most)}"))
                continue
        q = quarters(samples, measure)
        if q is None:
            broken.append((measure, "too few samples to judge it"))
            continue
        late = q[3][1] - q[2][1]
        per = 1000 * late / (q[3][0] - q[2][0]) - rule.allowed
        if per > rule.floor:
            beyond = f" beyond the {said(rule, rule.allowed)} it may" if rule.allowed else ""
            broken.append((measure, f"kept growing: {said(rule, late)} in the last quarter of the run, "
                                    f"{said(rule, per)} per 1000 operations{beyond}, over its floor of "
                                    f"{said(rule, rule.floor)}"))
    return broken


def rates(samples, measures):
    """`samples` with each of `measures`, a counter that only climbs (CPU
    time, context switches), made what it climbed per 1000 operations in
    that round. A counter that fell was restarted, or lost a thread that
    ended, so what it climbed that round isn't known, and is left out. The
    first sample has no round before it, and is left out."""
    made = []
    for (done, before), (ops, now) in zip(samples, samples[1:]):
        values = dict(now)
        for measure in measures:
            if measure in now and measure in before and ops > done and now[measure] >= before[measure]:
                values[measure] = 1000 * (now[measure] - before[measure]) / (ops - done)
            else:
                values.pop(measure, None)
        made.append((ops, values))
    return made


# -- the sampler ---------------------------------------------------------

PROC = "/proc"
CGROUP = "/sys/fs/cgroup"
# Climbing counters, judged per 1000 operations (see rates).
COUNTERS = ("cpu", "switches")


def cgroup_of(unit):
    """Where systemd keeps `unit`'s processes, under CGROUP: one path for the
    unit's life, a restart included."""
    done = subprocess.run(["systemctl", "show", "--property=ControlGroup", "--value", unit],
                          capture_output=True, text=True, check=False, timeout=30)
    path = done.stdout.strip()
    return path or None


def pids_under(top):
    """Every process in the cgroup at `top` and the groups under it: the
    broker's cells and the Room's are in groups it made under its own."""
    pids = []
    for here, _, _ in os.walk(top):
        try:
            with open(os.path.join(here, "cgroup.procs"), encoding="ascii") as listed:
                pids += [int(line) for line in listed if line.strip()]
        except FileNotFoundError:
            continue  # a group removed since it was listed
    return pids


def status_of(path):
    """The fields of the status file at `path`."""
    with open(path, encoding="utf-8", errors="replace") as status:
        return dict(line.split(":", 1) for line in status if ":" in line)


def of_process(pid, proc=PROC):
    """A process's threads, open files and context switches, or None if
    it's gone. Its own status counts only its first thread's switches, so
    each thread's are added up."""
    base = os.path.join(proc, str(pid))
    try:
        fields = status_of(os.path.join(base, "status"))
        files = len(os.listdir(os.path.join(base, "fd")))
        tasks = os.listdir(os.path.join(base, "task"))
    except (FileNotFoundError, ProcessLookupError):
        return None
    switches = 0
    for task in tasks:
        try:
            each = status_of(os.path.join(base, "task", task, "status"))
        except (FileNotFoundError, ProcessLookupError):
            continue  # a thread that ended meanwhile
        switches += int(each["voluntary_ctxt_switches"]) + int(each["nonvoluntary_ctxt_switches"])
    return {"threads": int(fields["Threads"]), "open files": files, "switches": switches}


def keyed(path):
    """The `name value` lines of the cgroup file at `path`, as numbers."""
    with open(path, encoding="ascii") as listed:
        return {name: int(value) for name, value in (line.split() for line in listed if line.strip())}


def of_unit(name, group, proc=PROC, cgroup=CGROUP):
    """`name`'s measures, from its cgroup `group` (a path under `cgroup`).
    Its memory is what its processes hold themselves, not the kernel's cache
    of the files they wrote, which is let go when memory is wanted. Its CPU
    time is the group's own count, which keeps what processes that have
    ended used (a command's, in its cell). A unit not running has neither."""
    top = os.path.join(cgroup, group.lstrip("/"))
    values = {}
    try:
        values[f"{name} memory"] = keyed(os.path.join(top, "memory.stat"))["anon"]
        values[f"{name} cpu"] = keyed(os.path.join(top, "cpu.stat"))["usage_usec"] / 1e6
    except FileNotFoundError:
        values.pop(f"{name} memory", None)
    processes = [made for made in map(lambda pid: of_process(pid, proc), pids_under(top)) if made]
    values[f"{name} processes"] = len(processes)
    for measure in ("threads", "open files", "switches"):
        values[f"{name} {measure}"] = sum(made[measure] for made in processes)
    return values


def in_use(mount):
    """The bytes in use on the filesystem mounted at `mount`."""
    held = os.statvfs(mount)
    return (held.f_blocks - held.f_bfree) * held.f_frsize


def on_disk(root):
    """The bytes each entry at the top of `root` holds on disk, not
    counting what a link points at. A disk mounted under an entry (the
    agent's own) is counted apart, as what's in use on it: `disk <entry>
    inside`."""
    values = {}
    for entry in sorted(os.listdir(root)):
        top = os.path.join(root, entry)
        try:
            if os.path.ismount(top):
                values[f"disk {entry} inside"] = in_use(top)
                continue
            held = os.lstat(top).st_blocks * 512
        except FileNotFoundError:
            continue  # gone since it was listed
        inside = 0
        if os.path.isdir(top) and not os.path.islink(top):
            for here, dirs, names in os.walk(top):
                mounted = [d for d in dirs if os.path.ismount(os.path.join(here, d))]
                inside += sum(in_use(os.path.join(here, d)) for d in mounted)
                dirs[:] = [d for d in dirs if d not in mounted]
                for name in dirs + names:
                    try:
                        held += os.lstat(os.path.join(here, name)).st_blocks * 512
                    except FileNotFoundError:
                        continue  # gone since it was listed
        values[f"disk {entry}"] = held
        if inside:
            values[f"disk {entry} inside"] = inside
    return values


# -- the owner -------------------------------------------------------------

# How often, in rounds, the owner restarts the service (in the run's first
# third), and forgets what's remembered (as an owner clears out what they no
# longer need).
RESTART_EVERY = 10
FORGET_EVERY = 5
# Slots the commands write into, overwritten in turn: the agent's computer
# holds what an owner's agent keeps, not a new file for every command.
SLOTS = 20
SCHEDULED = "Soak schedule"
FAR_OFF = {"every": "once", "at": "2099-01-01T09:00", "tz": "UTC"}


class Owner:
    """An owner using an install through `trial` (promises.Trial): each
    operation counted by its kind, and how many bytes the model was sent
    when the latest new chat began."""

    def __init__(self, trial):
        self.trial = trial
        self.done = collections.Counter()
        self.made = 0
        self.prompt = None
        self.scheduled = None  # the every-minute schedule's id

    @property
    def operations(self):
        return sum(self.done.values())

    def next(self):
        self.made += 1
        return self.made

    def chat(self):
        """A new conversation, as an owner starts one most days."""
        self.trial.api.new_conversation()
        self.trial.say(f"Soak chat {self.next()}: how is it going?", lambda seen: answer("All well."))
        self.prompt = len(self.trial.told.encode())
        self.done["chat"] += 1

    def go_on(self):
        """A message more in the conversation going on."""
        self.trial.say(f"Soak chat {self.next()}: and then?", lambda seen: answer("Then this."))
        self.done["go on"] += 1

    def command(self):
        """A command on the agent's computer, which writes a file and reads it back."""
        n = self.next()
        word, made = f"soak-{n}", f"/workspace/soak/{n % SLOTS}.txt"
        output = self.trial.used(self.trial.say(
            f"Soak command {n}.",
            lambda seen: call(("run", {"command": ["sh", "-c", f"mkdir -p /workspace/soak && echo {word} > {made} && cat {made}"]})),
            lambda seen: answer("It ran.")), "run")
        if word not in output:
            raise Broken(f"command {n} didn't say what it wrote: {output}")
        self.done["command"] += 1

    def handover(self):
        """A file the agent makes and hands over: kept in the Library."""
        n = self.next()
        path = f"soak/report-{n % SLOTS}.txt"
        self.trial.used(self.trial.say(
            f"Soak report {n}.",
            lambda seen: call(("write", {"path": path, "text": f"report {n}\n"})),
            lambda seen: call(("give_file", {"path": path})),
            lambda seen: answer("Here it is.")), "give_file")
        self.done["handover"] += 1

    def remember(self):
        n = self.next()
        fact = f"Soak fact {n}: the owner's number {n} is theirs."
        self.trial.used(self.trial.say(
            f"{REMEMBER} {fact}",
            lambda seen: call(("memory_propose", {"content": fact, "kind": "owner"})),
            lambda seen: answer("That's done.")), "memory_propose")
        self.done["remember"] += 1

    def forget(self):
        self.trial.api.forget_memories()
        self.done["forget"] += 1

    def tidy(self):
        """The owner clears the files handed over out of the Library, as
        they must before it fills (64 items)."""
        api = self.trial.api
        for item in api.library().get("files", []):
            gone = api.ask({"action": "remove_library_file", "id": item["id"]})
            if gone.get("result") != "library_file_removed":
                raise Broken(f"a Library file wasn't removed: {gone}")
        self.done["tidy"] += 1

    def schedule(self, when=FAR_OFF, cancel=True):
        """A schedule made, and (as most are, in time) cancelled; its id."""
        made = promises.schedule(self.trial.api, when, f"{SCHEDULED} {self.next()}: say done.")
        self.done["schedule"] += 1
        if cancel:
            self.cancel(made)
        return made

    def cancel(self, made):
        promises.cancel(self.trial.api, made)
        self.done["cancel"] += 1

    def restart(self):
        """A restart, and the owner letting the every-minute schedule go on.
        A restart that finds its run still going holds it for them (WO-025):
        left so, the rest of the soak would have no scheduled work. Most
        often the run is over and nothing is held, and this waits in vain."""
        self.trial.restart()
        self.done["restart"] += 1
        if self.scheduled is not None:
            promises.soon(lambda: self.trial.api.ask({"action": "manage_schedule", "op": {
                "op": "resolve", "id": self.scheduled}}).get("outcome", {}).get("result") == "resolved")

    def round(self, number, rounds):
        """One round of `rounds`: most of it chats, as most of an owner's
        use is."""
        for _ in range(3):
            self.chat()
            self.go_on()
        self.command()
        self.command()
        self.handover()
        self.remember()
        self.schedule()
        if number % FORGET_EVERY == 0:
            self.forget()
            self.tidy()
        if number % RESTART_EVERY == 0 and number <= rounds // 3:
            self.restart()


# -- the run ---------------------------------------------------------------


# Entries on disk already found growing, each with its open issue: still
# measured and reported, not failed, until the fix lands and its entry goes.
# The first run found the two audit trails (#1216, #1217), now bounded.
KNOWN = {}

# An audit trail is kept within a bound (#1216, #1217): the log, up to
# 16 MiB, then one older copy of it, `<log>.1`. A log at the top of the
# state folder is measured with its older copy, as one entry.
AUDIT_LOG_BOUND = 16 << 20
AUDIT_LOGS = ("schedules.activity",)


def with_older_copies(values):
    """`values` with each audit log's older copy added into the log's own
    entry: a move from one to the other is no growth."""
    joined = dict(values)
    for log in AUDIT_LOGS:
        older = joined.pop(f"disk {log}.1", None)
        if older is not None:
            joined[f"disk {log}"] = joined.get(f"disk {log}", 0) + older
    return joined


def rule_for(measure):
    """How `measure` is judged, by what it is: each floor per 1000
    operations, set from runs in CI (docs/soak.md) well above what they
    moved by."""
    if measure.endswith(" memory"):
        return Rule("bytes", floor=8 << 20)
    if measure.endswith(" processes"):
        return Rule("count", floor=4, most=64)
    if measure.endswith(" threads"):
        return Rule("count", floor=8)
    if measure.endswith(" open files"):
        return Rule("count", floor=16)
    if measure.endswith(" cpu"):
        return Rule("seconds", floor=4)
    if measure.endswith(" switches"):
        return Rule("count", floor=10000)
    if measure.startswith("disk "):
        # What's on disk is exact, so the floor is small. Four entries
        # hold what a run doesn't fill, each with a cap: they may grow the
        # whole run, within it. The scheduler's store holds the Review
        # queue, up to 256 proposals. The activity log, 2.8 MiB per 1000
        # operations in CI, and the vault's access log, 0.33 MiB with the
        # vault's own few files, are kept within their bound (a log and
        # its older copy). The trace store keeps the last 200 runs, and a
        # chat's only until the next chat: the schedule's 37 runs or so in
        # CI take about 52 KiB each, 1.1 MiB per 1000 operations, 2.5 MiB
        # by the end. Were the chats' runs kept too, it would fill to its
        # 200 in the first rounds and stay there, 10 MiB or more: the
        # limit is what catches that.
        allowed, most = {
            "disk schedules": (1 << 20, None),
            "disk schedules.activity": (4 << 20, 2 * AUDIT_LOG_BOUND),
            "disk schedules.trace": (3 << 20, 8 << 20),
            "disk vault": (512 << 10, 2 * AUDIT_LOG_BOUND + (1 << 20)),
        }.get(measure, (0, None))
        return Rule("bytes", floor=128 << 10, most=most, allowed=allowed, known=KNOWN.get(measure))
    if measure == "prompt bytes":
        return Rule("bytes", floor=8 << 10)
    return Rule("count", floor=0)


class Ended(Exception):
    """The run was told to end before it was done (the time it's allowed
    ran out)."""


def take(units, state_dir, owner):
    values = {}
    for name, group in units.items():
        values.update(of_unit(name, group))
    values.update(with_older_copies(on_disk(state_dir)))
    if owner.prompt is not None:
        values["prompt bytes"] = owner.prompt
    return values


def down(units, values):
    """The units in `units` that weren't running when `values` was taken."""
    return [name for name in units if f"{name} memory" not in values]


def filled(samples):
    """`samples` with each disk entry that wasn't there yet at a sample
    counted as holding nothing then."""
    entries = {measure for _, values in samples for measure in values if measure.startswith("disk ")}
    return [(ops, {**{entry: 0 for entry in entries}, **values}) for ops, values in samples]


def idle(units, minutes, wait=time.sleep):
    """What the install costs left alone: CPU seconds and context switches
    a minute, each unit's, over `minutes` with nothing asked."""
    def counters():
        values = {}
        for name, group in units.items():
            unit = of_unit(name, group)
            values.update({m: unit[m] for m in (f"{name} cpu", f"{name} switches") if m in unit})
        return values
    before = counters()
    wait(60 * minutes)
    after = counters()
    return {measure: max(0, after[measure] - before[measure]) / minutes for measure in before if measure in after}


def too_few(ran, seconds):
    """Why a schedule due every minute for `seconds` didn't run as it
    should, the model asked `ran` times by its runs, or None: at least one
    in every two minutes, as a restart or a slow machine may miss one. A
    soak whose scheduled work only fails measures the failing (its first
    runs' did)."""
    least = int(seconds // 120)
    return None if ran >= least else (
        f"the schedule due every minute asked the model {ran} times in {seconds:.0f}s, fewer than {least}")


def soak(trial, units, rounds, idle_minutes, say, wait=time.sleep):
    """Plays `rounds` rounds of an owner's use, sampling after each, then
    leaves the install idle; the run's record, with what the judge found.
    The schedule that fires every minute beside the owner's use is
    cancelled before the idle stretch, so that measures the install
    alone."""
    owner = Owner(trial)
    stopped = None
    started = time.monotonic()
    restarted = []
    # Every other schedule is far off, so each run of one is this one's.
    trial.standin.watch = SCHEDULED
    try:
        owner.scheduled = owner.schedule(EVERY_MINUTE, cancel=False)
    except (Broken, ApiError, Ended) as why:
        stopped = f"before the first round: {why}"
    samples = [(owner.operations, take(units, trial.control.state_dir, owner))]
    for number in range(1, rounds + 1 if stopped is None else 1):
        restarts = owner.done["restart"]
        try:
            owner.round(number, rounds)
            if owner.done["restart"] > restarts:
                restarted.append(owner.operations)
            samples.append((owner.operations, take(units, trial.control.state_dir, owner)))
        except (Broken, ApiError, InstallError, Ended) as why:
            stopped = f"after {owner.operations} operations, in round {number}: {why}"
            break
        gone = down(units, samples[-1][1])
        if gone:
            stopped = f"after {owner.operations} operations, in round {number}: {', '.join(gone)} wasn't running"
            break
        if number % 10 == 0:
            say(f"round {number} of {rounds}: {owner.operations} operations, {time.monotonic() - started:.0f}s")
    if stopped is None:
        stopped = too_few(trial.standin.watched, time.monotonic() - started)
    samples = filled(samples)
    counted = rates(samples, [m for m in samples[-1][1] if m.rsplit(" ", 1)[-1] in COUNTERS])
    rules = {measure: rule_for(measure) for measure in samples[-1][1]}
    judged = judge(counted, rules) if stopped is None else []
    broken = [(measure, why) for measure, why in judged if rules[measure].known is None]
    grew = {measure: why for measure, why in judged}
    known = [] if stopped is not None else [
        (measure, rule.known, grew.get(measure)) for measure, rule in sorted(rules.items()) if rule.known]
    quiet = {}
    if stopped is None and idle_minutes:
        try:
            owner.cancel(owner.scheduled)
            quiet = idle(units, idle_minutes, wait)
        except (Broken, ApiError, Ended) as why:
            stopped = f"before the idle stretch: {why}"
    return {
        "operations": dict(owner.done), "rounds": rounds, "seconds": round(time.monotonic() - started),
        "scheduled": trial.standin.watched, "samples": samples, "restarted": restarted, "stopped": stopped, "broken": broken, "known": known,
        "idle per minute": quiet, "idle per day": {m: v * 1440 for m, v in quiet.items()},
    }


# -- the report ------------------------------------------------------------


def settled(record, measure):
    """Where `measure` was over the run's last quarter (its median), as a
    later run compares: per 1000 operations for a counter."""
    samples = filled(record["samples"])
    if measure.rsplit(" ", 1)[-1] in COUNTERS:
        samples = rates(samples, [measure])
    q = quarters(samples, measure)
    return None if q is None else q[3][1]


def report(record, before=None):
    """The run as lines to read: what it did, each measure where it settled
    (and the change from `before`, an earlier run's record, where it has
    one), what it costs idle, and what the judge found."""
    lines = [f"{sum(record['operations'].values())} operations in {record['seconds']}s: "
             + ", ".join(f"{n} {kind}" for kind, n in sorted(record["operations"].items()))]
    if record["stopped"]:
        lines.append(f"STOPPED {record['stopped']}")
    if "scheduled" in record:
        lines.append(f"its schedule's runs asked the model {record['scheduled']} times")
    if record.get("restarted"):
        lines.append(f"restarted {len(record['restarted'])} times, the last after {record['restarted'][-1]} "
                     "operations")
    measures = sorted(record["samples"][-1][1]) if record["samples"] else []
    for measure in measures:
        now = settled(record, measure)
        if now is None:
            continue
        rule = rule_for(measure)
        line = f"  {measure}: {said(rule, now)}"
        if measure.rsplit(" ", 1)[-1] in COUNTERS:
            line += " per 1000 operations"
        then = settled(before, measure) if before and before.get("samples") else None
        if then is not None:
            change = f"{100 * (now - then) / then:+.0f}%" if then else "new"
            line += f" ({change} from {said(rule, then)})"
        lines.append(line)
    for measure, per_day in sorted(record["idle per day"].items()):
        lines.append(f"  idle, {measure}: {said(rule_for(measure), per_day)} a day")
    for measure, issue, why in record.get("known", []):
        lines.append(f"KNOWN #{issue} {measure}: {why}" if why else
                     f"HELD #{issue} {measure}: it no longer grows, so its entry in KNOWN can go")
    for measure, why in record["broken"]:
        lines.append(f"GREW {measure}: {why}")
    if not record["stopped"] and not record["broken"]:
        lines.append("nothing else kept growing" if any(why for _, _, why in record.get("known", []))
                     else "nothing kept growing")
    return lines
