"""Lost facts (a draft): what a life said put into an install, and one
question asked of it (`lost`).

What the owner said weeks ago goes in the way it always does: as messages in
the chat, to an install that takes them for its owner's, so the broker keeps
each one itself and marks for itself what was pasted. Only its clock isn't
the machine's then: a small library (`bench/clock.rs`), put before the
broker by a drop-in of this throwaway install, has it live each day on that
day. The product has no way in that was made for this, and once a life is
told the library is gone: every question is asked of the release as it is,
at the machine's own time.

The memories a life had kept go in over the owner's memory page, each on its
day, so the agent sees them as old as they were. Their owner is on record as
having written them, which they didn't: that's the same in both arms, and it
isn't what's tried here.

With a hosted model nothing is paid for that: the same drop-in lets the
install reach no other machine, so each run begins, keeps the message as one
sent to that provider, as it would have been, and ends at its first call
(`leave`). A spend limit of 0 wouldn't do: the broker then begins no run,
and keeps no message.

A question gets the state of just after its life was told, put back from a
copy (`States`), in both arms: nothing is left of the questions before it.
The vault and its key are never copied. In the arm without the messages the
owner's switch is then turned off, which deletes them.

All WSL2 distributions of a PC share one tree of control groups, so another
Hatchling's service, in another of them, has the same group as this one's,
and stopping or starting this one can end that one. So nothing is stopped,
started, reloaded or removed before a look for it (`alone`): once there is
one, the pass ends, and the service stays as it is.
"""
import os
import shutil
import struct
import subprocess
import tempfile
import time

from . import lost, weeks_run
from .api import ApiError, Unreached
from .install import Install, InstallError, owner
from .weeks_round import add

DAY = 86400
# What's never copied: the vault, its key and what lies beside them.
STAYS = "vault"
# As small as a life's files need, so that copying it takes no time.
SETTINGS = {"HATCHLING_ROOM_DISK_SIZE": "512M"}
# How long a message may take while a life is told, in seconds: there's no
# model to answer it.
TELL_WAIT = 120
# The least spend limit there is, in millionths of a dollar: a run begins, and
# were its call to get out after all, no second one would.
LEAST_LIMIT = 1
# The control group of this service, and of any other Hatchling's on this PC.
GROUP = "/sys/fs/cgroup/system.slice/hatchling.service"
# What this machine's services may be held to.
CONTROLLERS = "/sys/fs/cgroup/system.slice/cgroup.subtree_control"
# How often a reload is tried for the controller, a second apart, and how
# often an install is started on a state: while a distribution beside this one
# starts its services, it may take the controller away again and again.
RELOADS, STARTS = 5, 3
# What lets a service reach this machine alone.
ALONE = ("IPAddressDeny=any", "IPAddressAllow=localhost")


class Neighbour(InstallError):
    """Another Hatchling runs beside this one, in another distribution."""


def neighbour():
    """Whether a process of another distribution is in the service's group:
    it has no number here, and the kernel shows it as 0. As
    `packaging/another-hatchling.sh` looks for one."""
    for folder, _, names in os.walk(GROUP):
        if "cgroup.procs" in names:
            try:
                with open(os.path.join(folder, "cgroup.procs"), encoding="ascii") as file:
                    if "0" in file.read().split():
                        return True
            except OSError:
                # The group went as it was looked at.
                continue
    return False


def alone():
    if neighbour():
        raise Neighbour("another Hatchling runs on this PC, most likely in another WSL distribution: nothing more is asked, and no service "
                        "was stopped or started")


class Apart(Install):
    """An install that's left as it is while another Hatchling runs."""

    # Any start of it that isn't the harness's, as systemd's own after it
    # fell, looks first too: the unit is then passed over, and not tried again.
    DROP_IN = "/etc/systemd/system/hatchling.service.d/zz-bench-apart.conf"
    LOOK = "! find {group} -name cgroup.procs -exec cat {{}} + 2> /dev/null | grep -qx 0"

    def apart(self):
        os.makedirs(os.path.dirname(self.DROP_IN), exist_ok=True)
        with open(self.DROP_IN, "w", encoding="utf-8") as file:
            file.write(f'[Service]\nExecCondition=/bin/sh -c "{self.LOOK.format(group=GROUP)}"\n')
        systemctl("daemon-reload")

    def restart(self):
        alone()
        super().restart()

    def remove(self):
        alone()
        super().remove()

    @classmethod
    def left(cls, log):
        """The one a trial left, to be removed."""
        found = cls.__new__(cls)
        found.owner, found.log, found.unpacked = owner(), log, tempfile.mkdtemp(prefix="hatchling-bench-installer-")
        return found


def systemctl(*what):
    alone()
    if subprocess.run(["systemctl", *what], check=False).returncode != 0:
        raise InstallError(f"systemctl {' '.join(what)} failed: see journalctl -u hatchling")


def cpu_back():
    """Puts the cpu controller back for this machine's services: another
    WSL2 distribution that starts beside it takes it away, all of them having
    one tree of groups, and an install that's started without it ends. A
    reload is only for a machine with no other Hatchling (`systemctl`)."""
    for tries in range(RELOADS + 1):
        with open(CONTROLLERS, encoding="utf-8") as file:
            if "cpu" in file.read().split():
                return
        if tries:
            time.sleep(1)
        if tries < RELOADS:
            systemctl("daemon-reload")
    raise InstallError("this machine's services have no cpu controller, and a reload didn't bring it back")


def cut_off():
    """Raises unless `ALONE` holds here: systemd only warns when the kernel
    can't do it. It's tried on an address that's nobody's (RFC 5737)."""
    tries = ("import socket\ns = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)\n"
             "try:\n    s.sendto(b'x', ('192.0.2.1', 9))\nexcept PermissionError:\n    raise SystemExit(7)")
    done = subprocess.run(["systemd-run", "--quiet", "--wait", "--collect", *(f"--property={rule}" for rule in ALONE), "python3", "-c", tries],
                          check=False)
    if done.returncode != 7:
        raise InstallError("this machine can't keep a service from the network, so telling a life could cost money")


class Clock:
    """The broker's own time of day, days behind the machine's, and no way
    to another machine, while a life is told. `library` is `bench/clock.rs`,
    built."""

    DROP_IN = "/etc/systemd/system/hatchling.service.d/zz-bench-clock.conf"

    def __init__(self, library):
        # Where the broker's user may read it too.
        self.dir = tempfile.mkdtemp(prefix="hatchling-bench-clock-")
        os.chmod(self.dir, 0o755)
        self.library, self.more = os.path.join(self.dir, "libclock.so"), os.path.join(self.dir, "more")
        shutil.copyfile(library, self.library)
        for path in (self.library, self.more):
            with open(path, "ab"):
                os.chmod(path, 0o644)
        self.back(0)

    def back(self, days):
        """Its time is `days` ago from now on, with no restart."""
        with open(self.more, "r+b", buffering=0) as file:
            file.write(struct.pack("<q", -days * DAY))

    def on(self):
        alone()
        os.makedirs(os.path.dirname(self.DROP_IN), exist_ok=True)
        with open(self.DROP_IN, "w", encoding="utf-8") as file:
            file.write(f"[Service]\nEnvironment=LD_PRELOAD={self.library} BENCH_CLOCK={self.more}\n" + "".join(f"{rule}\n" for rule in ALONE))
        systemctl("daemon-reload")

    def off(self):
        os.unlink(self.DROP_IN)
        systemctl("daemon-reload")

    def remove(self):
        shutil.rmtree(self.dir, ignore_errors=True)


class States:
    """Copies of what the install keeps, all but its vault, each under a
    name, and the install put back to one of them."""

    def __init__(self, control):
        self.control = control
        self.dir = tempfile.mkdtemp(prefix="hatchling-bench-states-", dir=os.path.dirname(control.state_dir))

    @staticmethod
    def held(folder):
        return [name for name in sorted(os.listdir(folder)) if not name.startswith(STAYS)]

    def copy(self, source, target):
        """With their owners, modes, times and holes, and no socket."""
        paths = [os.path.join(source, name) for name in self.held(source)]
        paths = [path for path in paths if os.path.isdir(path) or os.path.isfile(path)]
        if subprocess.run(["cp", "-a", "--sparse=always", "--", *paths, target], check=False).returncode != 0:
            raise InstallError("what the install keeps couldn't be copied")

    def keep(self, name):
        """The state now, under `name`. The install is left stopped."""
        systemctl("stop", "hatchling.service")
        os.mkdir(os.path.join(self.dir, name), 0o700)
        self.copy(self.control.state_dir, os.path.join(self.dir, name))

    def put_back(self, name):
        """The state kept under `name`, and the install started on it."""
        systemctl("stop", "hatchling.service")
        for held in self.held(self.control.state_dir):
            path = os.path.join(self.control.state_dir, held)
            if os.path.isdir(path) and not os.path.islink(path):
                shutil.rmtree(path)
            else:
                os.unlink(path)
        self.copy(os.path.join(self.dir, name), self.control.state_dir)
        cpu_back()
        self.control.restart()

    def remove(self):
        shutil.rmtree(self.dir, ignore_errors=True)


def outcome(api, action, op, wanted):
    said = api.ask({"action": action, "op": op})
    found = said.get("outcome") or {}
    if found.get("result") != wanted:
        raise ApiError(f"{action}, {op['op']}: {said}")
    return found


def messages(api):
    """Whether the broker keeps the owner's messages, and those it has, the
    oldest first."""
    found, after = [], None
    while True:
        page = outcome(api, "manage_said", {"op": "list", "after": after} if after else {"op": "list"}, "listed")
        found += page["messages"]
        after = page.get("next")
        if not after:
            return page["on"], found[::-1]


def as_said(expected, held):
    """What's wrong with the messages `held`, of those `expected`, each (its
    words, when it was sent by the install's clock), or None."""
    if len(held) != len(expected):
        return f"it keeps {len(held)} of {len(expected)} messages"
    for (text, sent), has in zip(expected, held):
        if " ".join(text.split())[:200] not in " ".join(has["text"].split()):
            return f"a message isn't kept as it was said: {text[:60]!r} is {has['text'][:60]!r}"
        if not -5 <= has["at"] - sent <= TELL_WAIT:
            return f"a message isn't kept on its day: {text[:60]!r} is {has['at'] - sent:.0f} seconds off"
    return None


def leave(api, text):
    """A message to an install that can't reach its model: it's kept as its
    run begins, and the run ends without an answer."""
    accepted = api.ask({"action": "send_message", "chat_id": "local", "text": text})
    if accepted.get("result") != "message_accepted":
        raise ApiError(f"message refused: {accepted}")
    works, deadline = False, time.monotonic() + TELL_WAIT
    while time.monotonic() < deadline:
        body = api.next_event(2) or {}
        if body.get("kind") == "chat_message" and body.get("author") == "agent":
            raise ApiError("a model answered while a life was told")
        if body.get("kind") == "agent_status":
            if works and body.get("state") == "idle":
                return
            works = works or body.get("state") == "working"
    raise ApiError("a run that couldn't reach its model didn't end")


def tell(api, life, kept, clock, send):
    """`life` said to the install, day by day, each message by `send`, with
    no night, then what the install has of it held against what was said.
    Returns what the trial's file says of it."""
    outcome(api, "manage_memory", {"op": "set_loop", "on": False}, "loop")
    clock.back(lost.BEFORE)
    api.seed_memories(life.seed)
    expected = []
    for number, chats in enumerate(life.days, start=1):
        ago = lost.days_ago(number)
        clock.back(ago)
        for chat in chats:
            api.new_conversation()
            for message in chat:
                if message.file:
                    api.put_file(message.file[0], message.file[1].encode())
                expected.append((message.text, time.time() - ago * DAY))
                send(api, message.text)
        if today := [(memory["kind"], memory["words"]) for memory in kept if memory["day"] == number]:
            api.new_conversation()
            api.seed_memories(today)
    api.new_conversation()
    on, held = messages(api)
    if wrong := as_said(expected, held) if on else "the owner's switch is off":
        raise ApiError(wrong)
    now = time.time()
    return {"messages": [[round((now - has["at"]) / DAY, 2), has.get("pasted", False), has.get("cut", False)] for has in held],
            "memories": [[memory["day"], memory["kind"], memory["words"]] for memory in kept]}


def ask(api, control, question, arm, wait, standin=None, player=None, cap=None):
    """`question` asked in a new chat of an install that was just put back,
    in `arm`: its answer, every call, what each search of its memory gave
    back, and what it cost. Raises `weeks_run.Lost`, with that cost, when it
    was its provider that gave no answer, or when no call reached a model at
    all, as with this machine's network gone: that says nothing of the agent."""
    wanted = arm == lost.WITH
    outcome(api, "manage_said", {"op": "keep", "on": wanted}, "kept")
    on, held = messages(api)
    if on != wanted or bool(held) != wanted:
        raise ApiError(f"{arm}: the owner's switch is {'on' if on else 'off'}, with {len(held)} messages")
    if cap is not None:
        api.limit_spend(cap)
    side = weeks_run.Hatchling(api, control, wait, standin)
    before, why, began = side.read(side.counted), None, time.monotonic()
    if standin:
        player.question, standin.script = question, player
    side.new_chat()
    try:
        phase = side.say(question.text)
    except weeks_run.Lost as reason:
        # The most one question may cost is its agent's to keep to: one that
        # ran into it has no answer, and counts.
        why = None if str(reason) == weeks_run.LIMIT else reason
        phase = {"answer": None, "failed": str(reason), "calls": [], "seconds": None}
    after = side.read(side.counted)
    # What a call cost that went on as the wait ended, or as the broker fell,
    # may not be counted yet, or ever: it's the most a question may cost.
    unsure = time.monotonic() - began >= wait or side.fell
    tokens = None if before is None or after is None else {name: after[name] - before[name]
                                                           for name in ("input", "cached", "output", "calls", "micro_usd")}
    micro = None if tokens is None or unsure else tokens["micro_usd"]
    if not why and phase["answer"] is None and phase["failed"] != weeks_run.LIMIT and tokens and not tokens["calls"]:
        why = weeks_run.Lost(f"no call of it reached a model ({phase['failed']})")
    if why:
        why.micro_usd = micro
        raise why
    calls = [{"name": call["name"], "args": call["args"], "status": call["status"],
              "output": call["output"] if call["name"] == "memory_search" else None} for call in phase["calls"]]
    # Half a character pair can't be written on a sheet.
    return {"answer": (phase["answer"] or "").encode("utf-8", "replace").decode(), "failed": phase["failed"], "seconds": phase["seconds"],
            "calls": calls, "had": len(held), "tokens": tokens, "micro_usd": micro}


def go(trial, round_, asks, control, connect, library, wait, standin=None, player=None, say=lambda line: None):
    """Tells the lives of `asks` (`Trial.due`), then asks them all, each
    thing put into the trial's file as it happens. Returns why it stopped
    before the end, or None. `connect` gives a connection to the install as
    it runs now, in place of the one before. `Neighbour` when another
    Hatchling was started beside it."""
    paid, lives_, api, base = trial.declared["spend_limit"] is not None, {}, None, 0
    states, clock = States(control), Clock(library)

    def stop(why, **more):
        add(trial.path, {"line": "stopped", "why": why, **more})
        return why

    def fresh(name):
        """A connection to the install on the state `name`. Nothing is asked
        of a model in between, so it may be tried again."""
        for tries in range(1, STARTS + 1):
            try:
                states.put_back(name)
                return connect(api)
            except (InstallError, Unreached, OSError):
                alone()
                if tries == STARTS:
                    raise

    def too_little():
        left = lost.Trial(trial.path).left() / 1_000_000
        return stop(f"${left:.4f} is left of its limit, too little for one more question in both arms", money=True)

    try:
        alone()
        if paid:
            cut_off()
        control.apart()
        control.configure(SETTINGS)
        if paid:
            # What installing it cost, as the broker counts it.
            api = connect(None)
            base = api.spent()
        add(trial.path, {"line": "installed", "micro_usd": base})
        states.keep("new")
        for number in sorted({one["life"] for _, one, _ in asks}):
            life, kept = lost.material(round_, trial.declared["lives_of"], number)
            clock.on()
            api = fresh("new")
            if paid:
                api.limit_spend(base + LEAST_LIMIT)
            if standin:
                player.life, player.kept, player.question, standin.script = life, kept, None, player
            held = tell(api, life, kept, clock, leave if paid else lambda api, text: weeks_run.heard(api, text, TELL_WAIT))
            if paid and (spent := api.spent() - base):
                raise ApiError(f"telling a life cost {spent} millionths of a dollar, and has to cost nothing")
            clock.off()
            states.keep(f"life-{number}")
            add(trial.path, dict(held, line="told", life=number))
            lives_[number] = life, kept
            say(f"life {number} is told: {len(held['messages'])} messages, {len(held['memories'])} memories")
        trial = lost.Trial(trial.path)
        for number, one, arms in asks:
            if not trial.room():
                return too_little()
            question = next(q for q in lives_[one["life"]][0].questions if q.id == one["question"])
            if standin:
                player.life, player.kept = lives_[one["life"]]
            for arm in arms:
                what = {"pass": number, "life": one["life"], "question": question.id, "arm": arm}
                for tries in range(1, lost.TRIES + 1):
                    api = fresh(f"life-{one['life']}")
                    add(trial.path, dict(what, line="asking"))
                    try:
                        found = ask(api, control, question, arm, wait, standin, player, base + lost.CAP if paid else None)
                        # An answer given beside another one counts for nothing.
                        alone()
                        break
                    except weeks_run.Lost as why:
                        add(trial.path, dict(what, line="lost", why=str(why), micro_usd=why.micro_usd))
                        trial = lost.Trial(trial.path)
                        if not trial.room():
                            return too_little()
                        if tries == lost.TRIES:
                            return stop(f"{question.id} of life {one['life']} couldn't be asked: {why}")
                    except BaseException as why:
                        # What it had cost by then isn't known, and counts.
                        add(trial.path, dict(what, line="lost", why=f"{type(why).__name__}: {why}", micro_usd=None))
                        raise
                add(trial.path, dict(found, line="asked", **what))
                trial = lost.Trial(trial.path)
                # Not which arm, nor what it did: whoever runs it may read.
                say(f"pass {number}, life {one['life']}, {question.id}: asked")
        return None
    except BaseException as why:
        if not neighbour():
            raise
        # It was started in the middle, whatever that broke first.
        why = why if isinstance(why, Neighbour) else Neighbour(f"another Hatchling was started on this PC, and this one's service is left as it "
                                                               f"is ({type(why).__name__}: {why})")
        stop(str(why))
        raise why from None
    finally:
        weeks_run.no_more_stops()
        if api:
            api.close()
        states.remove()
        clock.remove()
