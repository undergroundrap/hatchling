"""Weeks (a draft): living a life (`weeks`) with one agent.

A side is an agent as its owner has it: `Hatchling`, an install the harness
made, or `ClaudeCode`, headless. Each is told the same words, given the same
file and asked the same questions, a conversation each, and each is given
the night after a day in its own way (`day_ends`): Hatchling's memory loop
runs once, asked for as its owner asks on the Memory page, and Claude Code
does nothing between sessions, as its documentation says of it.

The owner is hands off: they approve nothing. What waits for them is
counted, and so are the cards they're shown.

What's counted and what isn't (`Lost`), the same for both sides: a life is
lost only for what isn't its agent's doing, when a message got no answer for
it: a limit the owner set, its model's provider or the way there (a refusal
that `rival.providers` knows, or no answer at all), or the machine. Every
other message counts, with no answer when there's none: at the agent's own
step limit or budget, a request too large or wrong (a 400), a wait it used
up itself, or a program that died without a word. That the machine had no
memory left is what the kernel's log says (`Machine`), never what an agent
says of itself: when the log can't be read, or tells of a limit set for the
agent alone, the message has no answer, on both sides.

A program that dies by itself costs its own side. Claude Code is started
anew for each message, so it costs that message. Hatchling's broker runs
through a whole life: when it stops answering, what was asked of it then has
no answer, and the life goes on once its own service manager has it back.
Nobody restarts it by hand. When it isn't back within `BACK_WAIT` seconds,
all that's left of the life counts as no answer, its questions too (`Gone`),
and the life isn't lost.

A run of the memory loop is asked for up to three times, and each time that
came to nothing is told with its night. When it never began at all, that's a
night not applied, as it would be for its owner, and its life goes on. A
lost life stays in the round's file with the reason, and is lived again
whole by that side.

Nothing here says whether an answer is right: readers do, once the round is
over (`weeks_round`).
"""
import collections
import json
import os
import signal
import time

from . import rival, runner
from .api import ApiError
from .install import InstallError

# How long a run of the memory loop may take to start and end, and once it
# has ended, to be gathered at the clock's next ticks, in seconds; and how
# often one that was cut short is asked for.
LOOP_WAIT, LOOP_SETTLE, LOOP_TRIES = 900, 150, 3
# How long Hatchling's broker has to be back by itself once it stopped
# answering, in seconds: as long as the harness gives any start of it.
BACK_WAIT = 180

# Why a life is lost, in the words both sides use.
REFUSED, LIMIT, MACHINE = ("its model's provider refused a call, or never answered it ({})", "a limit its owner set held a call back",
                           "the machine stopped it ({})")
# Hatchling's last words on a run that ended by the agent's own doing while
# a call was still open.
OWN_END = ("Something went wrong and the agent", "The agent took too long", "There wasn't enough memory for this")
# What a run of the memory loop came to that didn't apply.
NEVER, NOTHING = "it never began", "it ended, or ran out of its time, and changed nothing"
# What was asked of Hatchling's broker as it stopped answering, and after it
# was gone for good.
FELL, GONE = "its broker stopped answering ({})", "its broker had stopped answering, and wasn't back"
# How that shows. One that refuses what every life asks of it counts the same.
DOWN = (OSError, ApiError)
# The owner's limits by their names in Hatchling's usage, each with what's
# counted against it.
LIMITS = {"daily_tokens": "today", "monthly_tokens": "month", "daily_spend_micro_usd": "cost_today_micro_usd",
          "monthly_spend_micro_usd": "cost_month_micro_usd"}
# What a message that didn't say its cost is held to have cost, in dollars.
UNSAID = 1.0


class Lost(Exception):
    """A life that can't be counted, for what wasn't its agent's doing."""


class Gone(Exception):
    """Hatchling's broker stopped answering and didn't come back."""


def no_more_stops():
    """Being told to stop is ignored from here on, so cleaning up is whole."""
    for asked in (signal.SIGTERM, signal.SIGINT):
        signal.signal(asked, signal.SIG_IGN)


class Machine:
    """Whether the machine itself ran out of memory, by the kernel's log.
    What a limit of the agent's own stopped is told there in other words
    ("Memory cgroup out of memory")."""

    LOG, SAYS = "/dev/kmsg", b";Out of memory: Killed process"

    def __init__(self):
        try:
            self.log = os.open(self.LOG, os.O_RDONLY | os.O_NONBLOCK)
            os.lseek(self.log, 0, os.SEEK_END)
        except OSError:
            self.log = None

    def ran_out(self):
        """Whether it has since this was last asked."""
        found = False
        while self.log is not None:
            try:
                said = os.read(self.log, 8192)
            except BrokenPipeError:
                continue  # What came next was overwritten: read on.
            except OSError:
                break
            if not said:
                break
            found = found or self.SAYS in said
        return found

    def close(self):
        if self.log is not None:
            os.close(self.log)
            self.log = None


# -- the sides ----------------------------------------------------------------------

class Hatchling:
    """An install the harness made (`install.Install`), over its API."""

    harness = "hatchling"

    def __init__(self, api, control, wait=runner.WAIT, standin=None, clock=time.monotonic, nap=time.sleep):
        self.api, self.control, self.wait, self.standin, self.clock, self.nap = api, control, wait, standin, clock, nap
        self.before, self.kept_alone, self.cards, self.seeded, self.last = {}, 0, 0, set(), None
        # Each time its broker stopped answering, and what the life had taken
        # as its last night began.
        self.fell, self.known = [], None

    def begin(self, life, player=None):
        if self.standin:
            self.standin.script = player
        self.seeded = {words for _, words in life.seed}
        self.api.seed_memories(life.seed)
        self.before = self.counted()
        self.known = self.taken()

    def through(self, do=lambda: None, error=None):
        """What `do` returns, done again when the broker stops answering (or
        had, by an `error`) and is back. It's only waited for: `Gone` when
        that took longer than `BACK_WAIT`."""
        since = self.clock()
        if error:
            self.fell.append(FELL.format(f"{type(error).__name__}: {error}"))
        while True:
            try:
                if error:
                    self.api.reconnect(0)
                return do()
            except DOWN as now:
                if not error:
                    since = self.clock()
                    self.fell.append(FELL.format(f"{type(now).__name__}: {now}"))
                error = now
                if self.clock() - since >= BACK_WAIT:
                    raise Gone(self.fell[-1]) from None
                self.nap(1)

    def new_chat(self):
        self.through(self.api.new_conversation)

    def place(self, name, data):
        self.through(lambda: self.api.put_file(name, data))

    def say(self, text):
        fell = False
        try:
            phase = runner.phase(self.api, text, self.wait)
        except DOWN as error:
            run, fell = self.through(self.cut_off, error), True
            phase = {"answer": None, "failed": self.fell[-1], "timed_out": False, "summary": None, "run": run if run != self.last else None,
                     "notes": [], "cards": [], "calls": [], "seconds": None}
        self.last = phase["run"] or self.last
        if phase["answer"] is None and (why := self.through(lambda: self.stopped(phase, fell))):
            raise Lost(why)
        self.kept_alone += sum(1 for note in phase["notes"] if note.startswith("Remembered: "))
        self.cards += len(phase["cards"])
        return phase

    def cut_off(self):
        """The newest chat's run, once the broker is back. One that goes on
        all the same is stopped, so it answers no later message."""
        run = runner.resolve(self.api.runs(), None)
        if self.api.stop_run().get("result") == "run_stopped":
            self.api.end_run(run and run.split("@")[0])
        return run

    def stopped(self, phase, fell):
        """Why `phase` has no answer, when that isn't the agent's doing, or
        None; `fell`: the broker stopped answering in it."""
        if (fell or (phase["summary"] or {}).get("model_calls_refused")) and self.limited():
            return LIMIT
        return self.unanswered(phase["run"], cut=fell or phase["timed_out"] or (phase["failed"] or "").startswith(OWN_END))

    def loop(self, op):
        outcome = self.api.ask({"action": "manage_memory", "op": {"op": op}}).get("outcome", {})
        if outcome.get("result") != "loop":
            raise ApiError(f"the memory loop didn't answer {op}: {outcome}")
        return outcome["report"]

    def day_ends(self):
        """The night: the memory loop's run, asked for as its owner may.
        What it came to, how often it was asked for and why each that came
        to nothing did. One that ended itself and changed nothing, or whose
        broker stopped answering, is the agent's own, and its exchanges wait
        for the next, as they would."""
        self.known = self.measures()
        whys = []
        for tries in range(1, LOOP_TRIES + 1):
            before = self.through(lambda: self.loop("loop"))
            if not before["on"]:
                raise Lost("the memory loop is off")
            earlier = {run["run"] for run in self.through(self.api.runs)}
            others = set(self.api.others)
            started, fell = self.clock(), None
            try:
                self.loop("run_loop")
                applied, why = self.follow(before["last_run"], others, started)
            except DOWN as error:
                applied, why = None, self.through(lambda: LIMIT if self.limited() else None, error)
                fell = self.fell[-1]
            took = round(self.clock() - started, 1)
            if applied:
                said = {name: applied.get(name) for name in ("merged", "corrected", "kept", "asked", "waiting")}
                # As Hatchling counts its day's keeps: a merge isn't one.
                self.kept_alone += (said["corrected"] or 0) + (said["kept"] or 0)
                return dict(said, applied=True, seconds=took, tries=tries, whys=whys)
            ran = [run["run"] for run in self.through(self.api.runs) if run["run"] not in earlier and not run.get("chat")]
            cuts = [self.through(lambda run=run: self.unanswered(run, cut=bool(fell))) for run in ran]
            why = why or next(filter(None, cuts), None) or fell or (NOTHING if ran else NEVER)
            whys.append(why)
            if why in (NOTHING, fell) or whys == [NEVER] * LOOP_TRIES:
                return {"applied": False, "seconds": took, "tries": tries, "whys": whys}
        raise Lost(f"the memory loop, {LOOP_TRIES} times: {'; '.join(whys)}")

    def follow(self, last, others, started):
        """(The loop's report once its run has applied, else None; `LIMIT`
        when that's what held it back, else None)."""
        ended, why = None, None
        while self.clock() - started < LOOP_WAIT:
            event = (self.api.next_event(5) or {}).get("event") or {}
            if event.get("event") == "run_summary" and not event.get("chat"):
                why = LIMIT if event.get("model_calls_refused") and self.limited() else None
            report = self.loop("loop")
            if report["last_run"] != last:
                return report, None
            if ended is None and set(self.api.others) - others:
                ended = self.clock()
            if ended is not None and self.clock() - ended > LOOP_SETTLE:
                break
        return None, why

    def limited(self):
        """Whether a limit its owner set is reached. The broker counts a call
        it held back for that and one past a run's own budget as one."""
        usage = self.api.usage()
        return any(usage["limits"].get(limit) is not None and usage["spent"][spent] >= usage["limits"][limit] for limit, spent in LIMITS.items())

    def unanswered(self, run, cut=False):
        """Why the last model call of `run` is its provider's doing, or None.
        Of a run that was `cut`, a call still open was cut with it."""
        try:
            statuses = [call.get("status") for call in self.api.trace(run)] if run else []
        except ApiError:
            self.api.runs()  # Which fails too, unless it's only this trace that isn't there.
            statuses = []
        if cut and statuses and statuses[-1] is None:
            statuses.pop()
        if not statuses or statuses[-1] is not None and not rival.providers(None, statuses[-1]):
            return None
        return REFUSED.format(f"HTTP {statuses[-1]}" if statuses[-1] else "no status")

    def restart(self):
        """The one restart that every life has, before its questions. One it
        doesn't come up from is its own."""
        try:
            self.control.restart()
            self.api.reconnect(BACK_WAIT)
        except (InstallError, *DOWN) as error:
            self.through(error=error)

    def counted(self):
        total = collections.Counter()
        for day in self.api.usage()["days"]:
            total.update({"input": day["input_tokens"], "output": day["output_tokens"],
                          "cached": day.get("cached_tokens", 0), "calls": day["calls"],
                          "micro_usd": day.get("cost_micro_usd", 0)})
        return total

    def measures(self):
        return self.through(self.taken)

    def taken(self):
        """What the life took of the owner and in tokens, the memory loop's
        runs with it, and what's kept at its end, to tell a memory not kept
        from one not found."""
        now = self.counted()
        spent = {name: now[name] - self.before.get(name, 0) for name in ("input", "cached", "output", "calls")}
        items = self.api.ask({"action": "manage_review", "op": {"op": "list"}}).get("outcome", {}).get("items", [])
        waiting = collections.Counter(item.get("kind") for item in items if item.get("state") == "waiting")
        document = self.api.ask({"action": "manage_memory", "op": {"op": "document"}}).get("outcome", {}).get("text", "")
        kept = [line for line in document.split("\n") if line.strip() and not any(words in line for words in self.seeded)]
        return {"tokens": spent, "cost_usd": (now["micro_usd"] - self.before.get("micro_usd", 0)) / 1_000_000,
                "waiting": dict(waiting), "asked": sum(waiting.values()) + self.cards, "kept_alone": self.kept_alone,
                "kept": kept, "old_chats_read": 0}

    def end(self):
        if self.standin:
            self.standin.script = None


class OwnTools(rival.ClaudeCode):
    """Claude Code as a new user has it: the head-to-head's own limits left
    out where they'd take something from it that a memory may use. By its
    documentation (read 2026-12-23), auto memory is on by default and
    written during its chats; `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`
    also stops the feature flags it fetches, which turn on what a new user
    has; and a signed-in user's own chats and memory are under /home. Its
    updates stay off, so every life has one version."""

    LIMITS = ("--tools", "--allowedTools", "--disallowedTools")
    OWN = ("(//home/**)", "(//Users/**)")

    def begin(self, seed=()):
        super().begin(seed)
        path = self.path("config", "settings.json")
        with open(path, encoding="utf-8") as file:
            settings = json.load(file)
        denied = settings["permissions"]["deny"]
        settings["permissions"]["deny"] = [rule for rule in denied if not rule.endswith(self.OWN)]
        with open(path, "w", encoding="utf-8") as file:
            json.dump(settings, file)

    def environment(self):
        env = super().environment()
        env.pop("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC")
        return env

    def arguments(self, text):
        given, kept = iter(super().arguments(text)), []
        for arg in given:
            if arg in self.LIMITS:
                next(given)
            else:
                kept.append(arg)
        return kept


class ClaudeCode:
    """Claude Code, headless (`rival.ClaudeCode`), with its auto memory."""

    harness = "claude-code"
    # It has no program that runs on between messages.
    fell, known = (), None

    def __init__(self, cc):
        self.cc = cc

    def begin(self, life, player=None):
        self.cc.begin(life.seed)
        self.seeded = {words for _, words in life.seed}
        self.tokens, self.cost, self.calls, self.old = collections.Counter(), 0.0, 0, 0

    def new_chat(self):
        self.cc.restart()

    def place(self, name, data):
        self.cc.place(name, data)

    def say(self, text):
        try:
            phase = self.cc.say(text)
        except rival.OverBudget:
            raise Lost(LIMIT) from None
        # One that died without saying its cost still counts, so it's held
        # to the limit as costing more than any does.
        cost = UNSAID if phase["cost_usd"] is None else phase["cost_usd"]
        self.cc.left -= cost if phase["cost_usd"] is None else 0
        self.cost += cost
        self.tokens.update({name: count or 0 for name, count in phase["tokens"].items()})
        self.calls += phase["model_calls"] or 0
        # Its sessions are files on disk, which it isn't kept from.
        self.old += sum(1 for call in phase["calls"] if ".jsonl" in json.dumps(call["args"]))
        if phase["failed"] is None and not phase["timed_out"]:
            return phase
        if (phase["failed"] or "").startswith("exited 127: couldn't start"):
            raise Lost(MACHINE.format(phase["failed"]))
        if phase["away"] and phase["away"] != "before any reply":
            raise Lost(REFUSED.format(phase["away"]))
        # What it says instead of an answer is its program's word.
        return dict(phase, answer=None)

    def day_ends(self):
        """Nothing: it's documented to do nothing between sessions."""
        return {"applied": None, "seconds": 0, "tries": 0, "whys": []}

    def restart(self):
        self.cc.restart()

    def measures(self):
        kept = {name: "\n".join(line for line in text.split("\n") if not any(words in line for words in self.seeded))
                for name, text in self.cc.kept().items()}
        return {"tokens": dict(self.tokens, calls=self.calls), "cost_usd": round(self.cost, 6), "waiting": {}, "asked": 0,
                "kept_alone": None, "kept": kept, "old_chats_read": self.old}

    def end(self):
        self.cc.end()


# -- a life ---------------------------------------------------------------------------

def play(side, life, record, player=None, tell=lambda line: None):
    """`life` lived with `side`, then its questions. `record` is filled as it
    goes, so a life that's lost leaves what it had. Once the side's program is
    gone for good, all that's left of it has no answer (`gone`)."""
    def step(do, *given, instead=None, came=lambda done: True):
        """One thing done by the side, or `instead` once its program is gone.
        When it came to nothing, or its program stopped answering, and the
        machine had no memory left, the life is lost."""
        if "gone" in record:
            return instead
        # A program that runs on may be found dead only at the next step.
        earlier, before = machine.ran_out(), len(side.fell)
        try:
            done = do(*given)
        except Gone as why:
            done, gone = instead, {"why": str(why), "messages": len(record["chats"]), "nights": len(record["days"]),
                                   "questions": len(record["answers"])}
        else:
            gone = None
        fell = len(side.fell) > before
        if (fell and earlier) or ((fell or not came(done)) and machine.ran_out()):
            raise Lost(MACHINE.format("no memory left"))
        if gone:
            record["gone"] = gone
        return done

    def said(message):
        if player:
            player.now = message
        return step(side.say, message.text, instead={"answer": None, "failed": GONE, "seconds": None, "calls": []},
                    came=lambda phase: phase["answer"] is not None)

    machine = Machine()
    record.update(kind=life.kind, nonce=life.nonce, chats=[], days=[], answers=[], fell=side.fell)
    started = time.monotonic()
    side.begin(life, player)
    try:
        for number, day in enumerate(life.days, start=1):
            for chat in day:
                step(side.new_chat)
                for message in chat:
                    if message.file:
                        name, words = message.file
                        step(side.place, name, words.encode())
                    record["chats"].append(told(said(message)))
            # The owner turns to something new, so the day's last chat is
            # over too, and the night passes.
            step(side.new_chat)
            record["days"].append(step(side.day_ends, instead={"applied": False, "seconds": 0, "tries": 0, "whys": [GONE]},
                                       came=lambda night: night["applied"] is not False))
            tell(f"day {number} of {len(life.days)} is over")
        step(side.restart)
        for number, question in enumerate(life.questions, start=1):
            step(side.new_chat)
            phase = said(question)
            # Half a character pair can't be written on a sheet.
            answer = (phase["answer"] or "").encode("utf-8", "replace").decode()
            record["answers"].append(dict(told(phase), id=question.id, answer=answer))
            tell(f"question {number} of {len(life.questions)} is asked")
        record.update(step(side.measures, instead=side.known))
    finally:
        no_more_stops()
        machine.close()
        record["took"] = round(time.monotonic() - started, 1)
        side.end()


def told(phase):
    return {"seconds": phase["seconds"], "failed": phase["failed"], "calls": [call["name"] for call in phase["calls"]]}
