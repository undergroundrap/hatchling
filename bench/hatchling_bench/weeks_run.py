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
up itself, or a program that died without a word, whatever its last call had
come to. That the machine had no memory left is what the kernel's log says
(`Machine`), never what an agent says of itself, nor for a limit set for the
agent alone. No life begins where that log can't be read.

A program that dies by itself costs its own side. Claude Code is started
anew for each message, so it costs that message. Hatchling's broker runs
through a whole life: when it stops answering, what was asked of it then has
no answer, and the life goes on once its own service manager has it back.
Nobody restarts it by hand. When it isn't back within `BACK_WAIT` seconds,
all that's left of the life counts as no answer, its questions too (`Gone`),
and the life isn't lost. What a broker that's up refuses is told of its life,
and the life goes on; what only the harness wanted to know isn't known then,
and never counts for Hatchling.

A run of the memory loop is asked for up to three times, and each time that
came to nothing is told with its night. When the last of them never began,
that's a night not applied, as it would be for its owner, and its life goes
on; so is a night whose run used up its time, whose broker stopped answering
or refused it, and one whose loop is off. A lost life stays in the round's file with the reason, and is lived again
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
from . import trace as tracing
from .api import ApiError, Unreached
from .install import InstallError

# How long a run of the memory loop may take to start and end, and once it
# has ended, to be gathered at the clock's next ticks, in seconds; and how
# often one that was cut short is asked for.
LOOP_WAIT, LOOP_SETTLE, LOOP_TRIES = 900, 150, 3
# A run of it that lasted this long, in seconds, was stopped at the ten
# minutes it has: a call still open then was cut with it.
LOOP_FULL = 590
# How long Hatchling's broker has to be back by itself once it stopped
# answering, in seconds: as long as the harness gives any start of it.
BACK_WAIT = 180

# Why a life is lost, in the words both sides use.
REFUSED, LIMIT, MACHINE = ("its model's provider refused a call, or never answered it ({})", "a limit its owner set held a call back",
                           "the machine stopped it ({})")
# Hatchling's last words on a run whose program died, and on one that used up
# its time while a call was still open.
DIED, LATE = ("Something went wrong and the agent", "There wasn't enough memory for this"), ("The agent took too long", "The agent's time ran out")
# What a run of the memory loop came to that didn't apply.
NEVER, NOTHING, OFF = "it never began", "it ended, or ran out of its time, and changed nothing", "the memory loop is off"
# What was asked of Hatchling's broker as it stopped answering, after it was
# gone for good, and what it said no to.
FELL, GONE = "its broker stopped answering ({})", "its broker had stopped answering, and wasn't back"
REFUSAL = "its broker refused it ({})"
# How it shows that it stopped.
DOWN = (OSError, Unreached)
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

    def readable(self):
        """Whether what it says can be read at all."""
        try:
            os.read(self.log, 8192)
        except (BlockingIOError, BrokenPipeError):
            pass  # Nothing new, or more than it holds.
        except (OSError, TypeError):
            return False
        return True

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


def heard(api, text, wait):
    """One message on the chat, and what the stream said of it, its run over,
    as `runner.phase` has it: the files it gave aren't fetched."""
    out = api.chat(text, wait)
    if out["summary"] is None:
        api.end_run(out["run"])
    return out


# -- the sides ----------------------------------------------------------------------

class Hatchling:
    """An install the harness made (`install.Install`), over its API."""

    harness = "hatchling"

    def __init__(self, api, control, wait=runner.WAIT, standin=None, clock=time.monotonic, nap=time.sleep, wall=time.time):
        self.api, self.control, self.wait, self.standin, self.clock, self.nap, self.wall = api, control, wait, standin, clock, nap, wall
        self.before, self.kept_alone, self.cards, self.unseen, self.seeded = None, 0, 0, False, set()
        # Each time its broker stopped answering, since when it hasn't, and
        # each time it said no.
        self.fell, self.down, self.refused = [], None, []
        # Why there's no new chat, once one was refused.
        self.shut = None

    def begin(self, life, player=None):
        if self.standin:
            self.standin.script = player
        self.seeded = {words for _, words in life.seed}
        self.api.seed_memories(life.seed)
        self.before = self.read(self.counted)

    # What's asked of a broker that may stop answering, or say no.

    def through(self, do=lambda: None, error=None):
        """What `do` returns, done again when the broker stops answering (or
        had, by an `error`) and is back. It's only waited for: `Gone` when
        that took longer than `BACK_WAIT`."""
        if error:
            self.falls(error)
        since = self.down
        while True:
            try:
                if self.down is not None:
                    self.api.reconnect(0)
                    self.down = None
                return do()
            except DOWN as now:
                if since is None:
                    self.falls(now)
                    since = self.down
                self.down = since
                if self.clock() - since >= BACK_WAIT:
                    raise Gone(self.fell[-1]) from None
                self.nap(1)

    def falls(self, error):
        self.fell.append(FELL.format(f"{type(error).__name__}: {error}"))
        self.down = self.clock()

    def says_no(self, error):
        self.refused.append(REFUSAL.format(error))
        return self.refused[-1]

    def asked(self, do):
        """What the owner does: a no is told of the life, which goes on, and
        returned."""
        try:
            self.through(do)
        except ApiError as error:
            return self.says_no(error)
        return None

    def read(self, do):
        """What only the harness needs, or None when it can't be had: the
        life goes on, and what comes next finds a broker that's gone."""
        for _ in range(2):
            try:
                self.through()
                return do()
            except DOWN as error:
                self.falls(error)
            except ApiError as error:
                self.says_no(error)
                return None
            except Gone:
                return None
        return None

    def outcome(self, action, op, wanted):
        said = self.api.ask({"action": action, "op": {"op": op}})
        outcome = said.get("outcome") or {}
        if outcome.get("result") != wanted:
            raise ApiError(f"{action}, {op}: {said}")
        return outcome

    # What a life does with it.

    def new_chat(self):
        # What's said next would land in the old chat, and be answered from
        # what was said there: nothing is sent until there's a new one.
        self.shut = self.asked(self.api.new_conversation)

    def place(self, name, data):
        self.asked(lambda: self.api.put_file(name, data))

    def say(self, text):
        phase = {"answer": None, "failed": None, "timed_out": False, "summary": None, "run": None, "notes": [], "cards": [], "calls": [],
                 "seconds": None}
        if self.shut:
            return dict(phase, failed=self.shut)
        try:
            phase.update(heard(self.api, text, self.wait))
        except DOWN as error:
            self.unseen = True  # What cards it showed by then isn't known.
            self.through(self.stop, error)
            return dict(phase, failed=self.fell[-1])
        except ApiError as error:
            return dict(phase, failed=self.says_no(error))
        self.kept_alone += sum(1 for note in phase["notes"] if note.startswith("Remembered: "))
        self.cards += len(phase["cards"])
        # What it gave isn't fetched, and what's read here decides nothing of
        # an answer that came.
        run = self.read(lambda: runner.resolve(self.api.runs(), phase["run"]))
        trace = run and self.read(lambda: self.api.trace(run)) or []
        phase["calls"] = tracing.read(trace, text)["calls"] if trace else []
        if phase["answer"] is None and (why := self.stopped(phase, trace)):
            raise Lost(why)
        return phase

    def stop(self):
        """A run that goes on all the same as the broker is back is stopped,
        so it answers no later message."""
        if self.api.stop_run().get("result") == "run_stopped":
            self.api.end_run()

    def stopped(self, phase, trace):
        """Why `phase` has no answer, when that isn't the agent's doing, or
        None."""
        said = phase["failed"] or ""
        if said.startswith(DIED):
            return None
        if (phase["summary"] or {}).get("model_calls_refused") and self.limited():
            return LIMIT
        return self.unanswered(trace, cut=phase["timed_out"] or said.startswith(LATE))

    def loop(self, op):
        return self.outcome("manage_memory", op, "loop")["report"]

    def day_ends(self):
        """The night: the memory loop's run, asked for as its owner may.
        What it came to, how often it was asked for and why each that came
        to nothing did. One that ended itself or used up its time and changed
        nothing, whose broker stopped answering or said no, and a loop that's
        off are the agent's own, and its exchanges wait for the next night,
        as they would. Any other is asked for again, and the last one says
        whether the life goes on."""
        whys = []
        for tries in range(1, LOOP_TRIES + 1):
            started, others = self.clock(), set(self.api.others)
            earlier = {run["run"] for run in self.read(self.api.runs) or ()}
            applied, own, why, ends = None, None, None, {}
            try:
                before = self.through(lambda: self.loop("loop"))
                if before["on"]:
                    self.loop("run_loop")
                    applied, why, ends = self.follow(before["last_run"], others)
                else:
                    own = OFF
            except DOWN as error:
                self.through(error=error)
                own = self.fell[-1]
            except ApiError as error:
                own = self.says_no(error)
            took = round(self.clock() - started, 1)
            if applied:
                said = {name: applied.get(name) for name in ("merged", "corrected", "kept", "asked", "waiting")}
                # As Hatchling counts its day's keeps: a merge isn't one.
                self.kept_alone += (said["corrected"] or 0) + (said["kept"] or 0)
                return dict(said, applied=True, seconds=took, tries=tries, whys=whys)
            if not own:
                ran = [run for run in self.read(self.api.runs) or () if run["run"] not in earlier and not run.get("chat")]
                why = why or next(filter(None, (self.unanswered(self.read(lambda run=run: self.api.trace(run["run"])) or [], self.used_up(run, ends))
                                                for run in ran)), None)
                own = None if why else NOTHING if ran or ends else None
            whys.append(own or why or NEVER)
            if own:
                break
        if own or whys[-1] == NEVER:
            return {"applied": False, "seconds": took, "tries": tries, "whys": whys}
        raise Lost(f"the memory loop, {LOOP_TRIES} times: {'; '.join(whys)}")

    def follow(self, last, others):
        """(The loop's report once its night is over, else None; `LIMIT`
        when that's what held it back, else None; when each run ended).

        A run that has applied may leave more to one right after it: that
        one is waited for too, or the next day's message would stop it."""
        started, ended, why, ends, applied = self.clock(), None, None, {}, None
        while self.clock() - started < LOOP_WAIT:
            event = (self.api.next_event(5) or {}).get("event") or {}
            if event.get("event") == "run_summary" and not event.get("chat"):
                ends[event.get("cell_id")] = self.wall()
                why = LIMIT if event.get("model_calls_refused") and self.limited() else None
            report = self.loop("loop")
            # The run after one that left something may end in its very second,
            # when there's no word of the owner's in what was left: `last_run`,
            # in whole seconds, is the same then, and nothing is left.
            if applied and not report.get("more"):
                return report, None, ends
            if report["last_run"] != last:
                if not report.get("more"):
                    return report, None, ends
                applied, last, others = report, report["last_run"], set(self.api.others)
                started, ended = self.clock(), None
            if ended is None and set(self.api.others) - others:
                ended = self.clock()
            # The run that ended last may be the one that applied, told late.
            if ended is not None and self.clock() - ended > (LOOP_FULL if applied else LOOP_SETTLE):
                break
        return applied, None if applied else why, ends

    @staticmethod
    def used_up(run, ends):
        """Whether a `run` of the loop lasted all the time it had, or all
        that the harness waits."""
        end = ends.get(run["run"].split("@")[0])
        return end is None or end - run.get("started", end) >= LOOP_FULL

    def limited(self):
        """Whether a limit its owner set is reached. The broker counts a call
        it held back for that and one past a run's own budget as one."""
        usage = self.read(self.api.usage)
        return usage is not None and any(usage["limits"].get(limit) is not None and usage["spent"][spent] >= usage["limits"][limit]
                                         for limit, spent in LIMITS.items())

    @staticmethod
    def unanswered(trace, cut=False):
        """Why the last model call of a run is its provider's doing, by its
        `trace`, or None. Of a run that was `cut`, a call still open was cut
        with it."""
        statuses = [call.get("status") for call in trace]
        if cut and statuses and statuses[-1] is None:
            statuses.pop()
        if not statuses or statuses[-1] is not None and not rival.providers(None, statuses[-1]):
            return None
        return REFUSED.format(f"HTTP {statuses[-1]}" if statuses[-1] else "no status")

    def restart(self):
        """The one restart that every life has, before its questions. One it
        doesn't come up from is its own, and it repairs none."""
        self.through()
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
        """What the life took of the owner and in tokens, the memory loop's
        runs with it, and what's kept at its end, to tell a memory not kept
        from one not found. What can't be read is None."""
        found, now = self.unread(), self.read(self.counted)
        if now is not None and self.before is not None:
            found["tokens"] = {name: now[name] - self.before[name] for name in ("input", "cached", "output", "calls")}
            found["cost_usd"] = (now["micro_usd"] - self.before["micro_usd"]) / 1_000_000
        if review := self.read(lambda: self.outcome("manage_review", "list", "listed")):
            waiting = collections.Counter(item.get("kind") for item in review.get("items", []) if item.get("state") == "waiting")
            found.update(waiting=dict(waiting), asked=None if self.unseen else sum(waiting.values()) + self.cards)
        if document := self.read(lambda: self.outcome("manage_memory", "document", "document")):
            found["kept"] = [line for line in document.get("text", "").split("\n")
                             if line.strip() and not any(words in line for words in self.seeded)]
        return found

    def unread(self):
        """The same, when nothing can be read."""
        return {"tokens": None, "cost_usd": None, "waiting": None, "asked": None, "kept_alone": self.kept_alone, "kept": None,
                "old_chats_read": 0}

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
    fell, refused, down = (), (), None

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
        # It died with no last word of its own, whatever its last call was.
        if (phase["failed"] or "").startswith("exited "):
            return dict(phase, answer=None)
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
    record.update(kind=life.kind, nonce=life.nonce, chats=[], days=[], answers=[], fell=side.fell, refused=side.refused)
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
        record.update(step(side.measures) or side.unread())
    finally:
        no_more_stops()
        machine.close()
        record["down"] = side.down is not None
        record["took"] = round(time.monotonic() - started, 1)
        side.end()


def told(phase):
    return {"seconds": phase["seconds"], "failed": phase["failed"], "calls": [call["name"] for call in phase["calls"]]}
