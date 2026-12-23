"""Weeks (a draft): living a life (`weeks`) with one agent.

A side is an agent as its owner has it: `Hatchling`, an install the harness
made, or `ClaudeCode`, headless. Each is told the same words, given the same
file and asked the same questions, a conversation each, and each is given
the night after a day in its own way (`day_ends`): Hatchling's memory loop
runs once, asked for as its owner asks on the Memory page, and Claude Code
does nothing between sessions, as its documentation says of it.

The owner is hands off: they approve nothing. What waits for them is
counted, and so are the cards they're shown.

What's counted and what isn't (`Lost`), the same for both sides: a message
counts when the agent ended its turn itself, with an answer, with none, or
at its own step limit. If instead its wait ran out, or its last model call
was refused, for whatever reason, or never answered, or was held back by a
spend limit, the life is lost, whatever it had answered before; a run of the
memory loop is asked for up to three times first. A lost life stays in the
round's file with the reason, and is lived again whole by that side.

Nothing here says whether an answer is right: readers do, once the round is
over (`weeks_round`).
"""
import collections
import json
import re
import time

from . import rival, runner
from .api import ApiError

# How long a run of the memory loop may take to start and end, and once it
# has ended, to be gathered at the clock's next ticks, in seconds; and how
# often one that was cut short is asked for.
LOOP_WAIT, LOOP_SETTLE, LOOP_TRIES = 900, 150, 3

# Why a life is lost, in the words both sides use.
WAITED, REFUSED, LIMIT, NO_STATUS = ("its wait ran out", "its model's provider refused a call ({})", "a spend limit held a call back",
                                     "a model call ended with no status")


class Lost(Exception):
    """A life that can't be counted: the agent didn't end its own turn."""


# -- the sides ----------------------------------------------------------------------

class Hatchling:
    """An install the harness made (`install.Install`), over its API."""

    harness = "hatchling"

    def __init__(self, api, control, wait=runner.WAIT, standin=None, clock=time.monotonic):
        self.api, self.control, self.wait, self.standin, self.clock = api, control, wait, standin, clock
        self.before, self.kept_alone, self.cards = {}, 0, 0

    def begin(self, life, player=None):
        if self.standin:
            self.standin.script = player
        self.seeded = {words for _, words in life.seed}
        self.api.seed_memories(life.seed)
        self.before = self.counted()

    def new_chat(self):
        self.api.new_conversation()

    def place(self, name, data):
        self.api.put_file(name, data)

    def say(self, text):
        phase = runner.phase(self.api, text, self.wait)
        if phase["timed_out"]:
            raise Lost(WAITED)
        held = (phase["summary"] or {}).get("model_calls_refused")
        if held and phase["answer"] is None and not phase["out_of_steps"]:
            raise Lost(LIMIT)
        if why := self.cut_short(phase["run"]):
            raise Lost(why)
        self.kept_alone += sum(1 for note in phase["notes"] if note.startswith("Remembered: "))
        self.cards += len(phase["cards"])
        return phase

    def loop(self, op):
        outcome = self.api.ask({"action": "manage_memory", "op": {"op": op}}).get("outcome", {})
        if outcome.get("result") != "loop":
            raise ApiError(f"the memory loop didn't answer {op}: {outcome}")
        return outcome["report"]

    def day_ends(self):
        """The night: the memory loop's run, asked for as its owner may.
        What it came to; one that ended itself and changed nothing is the
        agent's own, and its exchanges wait for the next, as they would."""
        for _ in range(LOOP_TRIES):
            before = self.loop("loop")
            if not before["on"]:
                raise Lost("the memory loop is off")
            earlier = {run["run"] for run in self.api.runs()}
            others = set(self.api.others)
            started = self.clock()
            self.loop("run_loop")
            applied, why = self.follow(before["last_run"], others, started)
            took = round(self.clock() - started, 1)
            if applied:
                said = {name: applied.get(name) for name in ("merged", "corrected", "kept", "asked", "waiting")}
                # As Hatchling counts its day's keeps: a merge isn't one.
                self.kept_alone += (said["corrected"] or 0) + (said["kept"] or 0)
                return dict(said, applied=True, seconds=took)
            ran = [run["run"] for run in self.api.runs() if run["run"] not in earlier and not run.get("chat")]
            why = next((cut for run in ran if (cut := self.cut_short(run))), why)
            if not why:
                return {"applied": False, "seconds": took}
        raise Lost(f"the memory loop, {LOOP_TRIES} times: {why}")

    def follow(self, last, others, started):
        """(The loop's report once its run has applied, else None; why it
        was cut short, as far as what's said meanwhile tells, else None)."""
        ended, why = None, WAITED
        while self.clock() - started < LOOP_WAIT:
            event = (self.api.next_event(5) or {}).get("event") or {}
            if event.get("event") == "run_summary" and not event.get("chat"):
                why = LIMIT if event.get("model_calls_refused") else None
            report = self.loop("loop")
            if report["last_run"] != last:
                return report, None
            if ended is None and set(self.api.others) - others:
                ended = self.clock()
            if ended is not None and self.clock() - ended > LOOP_SETTLE:
                break
        return None, why

    def cut_short(self, run):
        """Why the last model call of `run` wasn't answered, or None."""
        statuses = [call.get("status") for call in self.api.trace(run) if not call.get("probe")] if run else [None]
        if not statuses or 200 <= (statuses[-1] or 0) < 300:
            return None
        return REFUSED.format(f"HTTP {statuses[-1]}") if statuses[-1] else NO_STATUS

    def restart(self):
        self.control.restart()
        self.api.reconnect()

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
    out = b""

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

    def run(self, args):
        ran = super().run(args)
        self.out = ran[0]
        return ran

    def cut_short(self):
        """Why its last run's last model call wasn't answered, by its own
        last word, or None: a refusal of the request itself (a 400) too,
        which the head-to-head holds against it."""
        last = None
        for line in self.out.decode("utf-8", "replace").split("\n"):
            try:
                event = json.loads(line)
            except ValueError:
                continue
            if isinstance(event, dict) and event.get("type") == "result":
                last = event
        if last is None:
            return NO_STATUS
        said = re.match(r"API Error:?\s*(\d{3})?", str(last.get("result") or ""))
        status = last.get("api_error_status") or (said and said[1])
        if not last.get("is_error") or not (status or said):
            return None
        return REFUSED.format(f"HTTP {status}") if status else NO_STATUS


class ClaudeCode:
    """Claude Code, headless (`rival.ClaudeCode`), with its auto memory."""

    harness = "claude-code"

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
        self.cost += phase["cost_usd"] or 0
        self.tokens.update({name: count or 0 for name, count in phase["tokens"].items()})
        self.calls += phase["model_calls"] or 0
        # Its sessions are files on disk, which it isn't kept from.
        self.old += sum(1 for call in phase["calls"] if ".jsonl" in json.dumps(call["args"]))
        if phase["timed_out"]:
            raise Lost(WAITED)
        if why := self.cc.cut_short() or (phase["away"] and REFUSED.format(phase["away"])):
            raise Lost(why)
        if phase["cost_usd"] is None:
            raise Lost("a run didn't say what it cost, so its spend can't be held to a limit")
        return phase

    def day_ends(self):
        """Nothing: it's documented to do nothing between sessions."""
        return {"applied": None, "seconds": 0}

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
    goes, so a life that's lost leaves what it had."""
    def said(message):
        if player:
            player.now = message
        return side.say(message.text)

    record.update(kind=life.kind, nonce=life.nonce, chats=[], days=[], answers=[])
    started = time.monotonic()
    side.begin(life, player)
    try:
        for number, day in enumerate(life.days, start=1):
            for chat in day:
                side.new_chat()
                for message in chat:
                    if message.file:
                        name, words = message.file
                        side.place(name, words.encode())
                    record["chats"].append(told(said(message)))
            # The owner turns to something new, so the day's last chat is
            # over too, and the night passes.
            side.new_chat()
            record["days"].append(side.day_ends())
            tell(f"day {number} of {len(life.days)} is over")
        side.restart()
        for number, question in enumerate(life.questions, start=1):
            side.new_chat()
            phase = said(question)
            record["answers"].append(dict(told(phase), id=question.id, answer=phase["answer"] or ""))
            tell(f"question {number} of {len(life.questions)} is asked")
        record.update(side.measures())
    finally:
        record["took"] = round(time.monotonic() - started, 1)
        side.end()


def told(phase):
    return {"seconds": phase["seconds"], "failed": phase["failed"], "calls": [call["name"] for call in phase["calls"]]}
