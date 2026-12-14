"""The compressed soak (WO-072, #1084): a month of an owner's use played in
an hour or two, with what grows measured against the operations done.

Most of what grows over months grows with use: memory per chat, files per
run, rows per memory pass, processes per command. So growth is judged per
operation, not per hour, and a slow machine judges the same as a fast one.

A measure is sampled after each round of operations. The judge splits the
samples into quarters by operation count and takes each quarter's median,
so one noisy sample moves nothing. A measure that grew in the last
quarter-to-quarter step by more than its floor, and by more than `share` of
what it grew in the first, kept growing: it fails, naming itself and how
much it grew. One that grew early and then held (a cache filling, a store
made on first use) levels off, and passes. A measure with a `most` fails
on any sample over it.
"""
import collections
import os
import statistics
import subprocess
import time

from .api import ApiError
from .install import InstallError
from .promises import Broken, REMEMBER
from .standin import answer, call


class Rule:
    """How one measure is judged. `floor` is growth too small to count,
    in the measure's own unit; `share` is how much of its early growth it
    may still grow late; `most`, if set, is a hard limit on any sample.
    `allowed` is growth per 1000 operations that's expected, as the owner's
    own data and log grow with use: only growth beyond it is judged.
    `known`, if set, is the open issue for growth already found: it's
    reported under that issue and doesn't fail the run."""

    def __init__(self, unit, floor, share=0.5, most=None, allowed=0, known=None):
        self.unit = unit
        self.floor = floor
        self.share = share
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
        early, late = (q[b][1] - q[a][1] - rule.allowed * (q[b][0] - q[a][0]) / 1000 for a, b in ((0, 1), (2, 3)))
        if late > rule.floor and late > rule.share * early:
            per = 1000 * late / (q[3][0] - q[2][0])
            beyond = f" beyond the {said(rule, rule.allowed)} per 1000 it may" if rule.allowed else ""
            broken.append((measure, f"kept growing: {said(rule, late)} in the last quarter of the run "
                                    f"({said(rule, per)} per 1000 operations{beyond}), against "
                                    f"{said(rule, early)} in the first"))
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
    """A process's threads, open files, CPU seconds and context switches,
    or None if it's gone. Its own status counts only its first thread's
    switches, so each thread's are added up."""
    base = os.path.join(proc, str(pid))
    try:
        fields = status_of(os.path.join(base, "status"))
        with open(os.path.join(base, "stat"), encoding="utf-8", errors="replace") as stat:
            after_name = stat.read().rsplit(")", 1)[1].split()
        files = len(os.listdir(os.path.join(base, "fd")))
        tasks = os.listdir(os.path.join(base, "task"))
    except (FileNotFoundError, ProcessLookupError, IndexError):
        return None
    switches = 0
    for task in tasks:
        try:
            each = status_of(os.path.join(base, "task", task, "status"))
        except (FileNotFoundError, ProcessLookupError):
            continue  # a thread that ended meanwhile
        switches += int(each["voluntary_ctxt_switches"]) + int(each["nonvoluntary_ctxt_switches"])
    ticks = os.sysconf("SC_CLK_TCK") if hasattr(os, "sysconf") else 100
    # utime and stime are the stat file's 14th and 15th fields; the 3rd is
    # the first after the name.
    return {
        "threads": int(fields["Threads"]),
        "open files": files,
        "cpu": (int(after_name[11]) + int(after_name[12])) / ticks,
        "switches": switches,
    }


def of_unit(name, group, proc=PROC, cgroup=CGROUP):
    """`name`'s measures, from its cgroup `group` (a path under `cgroup`)."""
    top = os.path.join(cgroup, group.lstrip("/"))
    values = {}
    try:
        with open(os.path.join(top, "memory.current"), encoding="ascii") as memory:
            values[f"{name} memory"] = int(memory.read())
    except FileNotFoundError:
        pass  # not running just now: the judge says it has too few samples
    processes = [made for made in map(lambda pid: of_process(pid, proc), pids_under(top)) if made]
    values[f"{name} processes"] = len(processes)
    for measure in ("threads", "open files", "cpu", "switches"):
        values[f"{name} {measure}"] = sum(made[measure] for made in processes)
    return values


def on_disk(root):
    """The bytes each entry at the top of `root` holds on disk, not
    counting a disk mounted under it or what a link points at."""
    values = {}
    for entry in sorted(os.listdir(root)):
        top = os.path.join(root, entry)
        if os.path.ismount(top):
            continue
        held = os.lstat(top).st_blocks * 512
        if os.path.isdir(top) and not os.path.islink(top):
            for here, dirs, names in os.walk(top):
                dirs[:] = [d for d in dirs if not os.path.ismount(os.path.join(here, d))]
                for name in dirs + names:
                    try:
                        held += os.lstat(os.path.join(here, name)).st_blocks * 512
                    except FileNotFoundError:
                        continue  # gone since it was listed
        values[f"disk {entry}"] = held
    return values


# -- the owner -------------------------------------------------------------

# How often, in rounds, the owner restarts the service, and forgets what's
# remembered (as an owner clears out what they no longer need).
RESTART_EVERY = 10
FORGET_EVERY = 5
# Slots the commands write into, overwritten in turn: the agent's computer
# holds what an owner's agent keeps, not a new file for every command.
SLOTS = 20
# A schedule that fires every minute the soak runs: scheduled work going on
# beside the owner's.
EVERY_MINUTE = {"every": "cron", "expr": "* * * * *", "tz": "UTC"}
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
        path = f"soak/report-{n}.txt"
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
        """A schedule made, and (as most are, in time) cancelled."""
        api = self.trial.api
        # A subset of the session's own: the channel grants its welcome named.
        grants = [grant for grant in (api.welcome or {}).get("grants") or [] if grant.get("grant") == "channel-send"]
        if not grants:
            raise Broken(f"the broker's welcome named no channel to send on: {api.welcome}")
        made = api.ask({"action": "manage_schedule", "op": {
            "op": "create", "when": when, "task": f"Soak schedule {self.next()}: say done.", "grants": grants,
            "channel": grants[0]["channel"]}}).get("outcome", {})
        if made.get("result") != "created":
            raise Broken(f"a schedule wasn't made: {made}")
        self.done["schedule"] += 1
        if cancel:
            gone = api.ask({"action": "manage_schedule", "op": {"op": "cancel", "id": made["id"]}}).get("outcome", {})
            if gone.get("result") != "cancelled":
                raise Broken(f"a schedule wasn't cancelled: {gone}")
            self.done["cancel"] += 1

    def restart(self):
        self.trial.restart()
        self.done["restart"] += 1

    def round(self, number):
        """One round: most of it chats, as most of an owner's use is."""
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
        if number % RESTART_EVERY == 0:
            self.restart()


# -- the run ---------------------------------------------------------------


# Entries on disk already found growing, each with its open issue: still
# measured and reported, not failed, until the fix lands and its entry goes.
KNOWN = {
    "disk schedules.activity": 1216,
    "disk vault": 1217,
}


def rule_for(measure):
    """How `measure` is judged, by what it is: set from the first run in CI
    (docs/soak.md), each floor well above what that run moved by."""
    if measure.endswith(" memory"):
        return Rule("bytes", floor=8 << 20)
    if measure.endswith(" processes"):
        return Rule("count", floor=2, most=64)
    if measure.endswith(" threads"):
        return Rule("count", floor=4)
    if measure.endswith(" open files"):
        return Rule("count", floor=8)
    if measure.endswith(" cpu"):
        return Rule("seconds", floor=3)
    if measure.endswith(" switches"):
        return Rule("count", floor=5000)
    if measure.startswith("disk "):
        # What's on disk is exact, so the floor is small. The scheduler's
        # store holds the Review queue, up to 256 proposals, more than a
        # run makes: it may grow the whole run, within that cap.
        allowed = 1 << 20 if measure == "disk schedules" else 0
        return Rule("bytes", floor=64 << 10, allowed=allowed, known=KNOWN.get(measure))
    if measure == "prompt bytes":
        return Rule("bytes", floor=4 << 10)
    return Rule("count", floor=0)


def take(units, state_dir, owner):
    values = {}
    for name, group in units.items():
        values.update(of_unit(name, group))
    values.update(on_disk(state_dir))
    if owner.prompt is not None:
        values["prompt bytes"] = owner.prompt
    return values


def idle(units, minutes, wait=time.sleep):
    """What the install costs left alone: CPU seconds and context switches
    a minute, each unit's, over `minutes` with nothing asked."""
    def counters():
        values = {}
        for name, group in units.items():
            unit = of_unit(name, group)
            values.update({m: unit[m] for m in (f"{name} cpu", f"{name} switches")})
        return values
    before = counters()
    wait(60 * minutes)
    after = counters()
    return {measure: max(0, after[measure] - before[measure]) / minutes for measure in before}


def soak(trial, units, rounds, idle_minutes, say, wait=time.sleep):
    """Plays `rounds` rounds of an owner's use, sampling after each, then
    leaves the install idle; the run's record, with what the judge found."""
    owner = Owner(trial)
    stopped = None
    started = time.monotonic()
    try:
        owner.schedule(EVERY_MINUTE, cancel=False)
    except (Broken, ApiError) as why:
        stopped = f"before the first round: {why}"
    samples = [(owner.operations, take(units, trial.control.state_dir, owner))]
    for number in range(1, rounds + 1 if stopped is None else 1):
        try:
            owner.round(number)
        except (Broken, ApiError, InstallError) as why:
            stopped = f"after {owner.operations} operations, in round {number}: {why}"
            break
        samples.append((owner.operations, take(units, trial.control.state_dir, owner)))
        if number % 10 == 0:
            say(f"round {number} of {rounds}: {owner.operations} operations, {time.monotonic() - started:.0f}s")
    counted = rates(samples, [m for m in samples[-1][1] if m.rsplit(" ", 1)[-1] in COUNTERS])
    rules = {measure: rule_for(measure) for measure in samples[-1][1]}
    judged = judge(counted, rules) if stopped is None else []
    broken = [(measure, why) for measure, why in judged if rules[measure].known is None]
    grew = {measure: why for measure, why in judged}
    known = [] if stopped is not None else [
        (measure, rule.known, grew.get(measure)) for measure, rule in sorted(rules.items()) if rule.known]
    quiet = idle(units, idle_minutes, wait) if stopped is None and idle_minutes else {}
    return {
        "operations": dict(owner.done), "rounds": rounds, "seconds": round(time.monotonic() - started),
        "samples": samples, "stopped": stopped, "broken": broken, "known": known,
        "idle per minute": quiet, "idle per day": {m: v * 1440 for m, v in quiet.items()},
    }


# -- the report ------------------------------------------------------------


def settled(record, measure):
    """Where `measure` was over the run's last quarter (its median), as a
    later run compares: per 1000 operations for a counter."""
    samples = record["samples"]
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
