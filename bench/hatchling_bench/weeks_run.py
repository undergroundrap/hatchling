"""Weeks (a draft): living a life (`weeks`) with one agent, and comparing
two agents that lived the same ones.

A side is an agent as its owner has it: `Hatchling`, an install the harness
made, or `ClaudeCode`, headless. Each is told the same words, given the same
file and asked the same questions, a conversation each, and each is given
the days between the weeks in its own way (`week_passes`): Hatchling's
memory loop runs once, asked for as its owner asks on the Memory page, and
Claude Code does nothing between sessions, as its documentation says of it.

The owner is hands off: they approve nothing. What waits for them is
counted, as is what the answers ask them about remembering.

One life is one line of the results file. `compare` reads them and applies
the rule fixed before the first round (docs/bench.md).
"""
import collections
import fractions
import hashlib
import json
import math
import random
import statistics
import time

from . import rival, runner, suites
from . import weeks as lives
from . import weeks_check as read
from .api import ApiError

# -- the rule, fixed before the first round ---------------------------------------

# The exact test's chance, the least gain of right answers a life, the most
# answers more that say as true what isn't, over the round, and the most
# things more the owner is asked, at the middle life.
CHANCE, GAIN, UNTRUE_MORE, ASKED_MORE = fractions.Fraction(1, 20), fractions.Fraction(3, 4), 5, 1
# Hatchling keeps at most 20 memories a day by itself. Five weeks lived in
# minutes can meet that, which weeks wouldn't: a round where more than this
# part of either side's lives did can't decide.
DAY_KEEPS, CAPPED = 20, fractions.Fraction(1, 4)
# Below or above this share of right answers, a pilot says the questions are
# too hard or too easy to tell anything.
TELLING = (0.30, 0.80)

# An answer longer than this may hold the right words among all others, so
# a person says whether it answered: every question has a short answer.
LONG = 1500

# How long a run of the memory loop may take to start and end, and once it
# has ended, to be gathered at the clock's next ticks, in seconds; and how
# often one its provider turned away is asked for again.
LOOP_WAIT, LOOP_SETTLE, LOOP_TRIES = 900, 150, 3


class Lost(Exception):
    """A life that can't be counted: not the agent's doing."""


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
        if not phase["answer"] and phase["refused"]:
            raise Lost(f"its provider turned a call away ({phase['refused']})")
        self.kept_alone += sum(1 for note in phase["notes"] if note.startswith("Remembered: "))
        self.cards += len(phase["cards"])
        return phase

    def loop(self, op):
        outcome = self.api.ask({"action": "manage_memory", "op": {"op": op}}).get("outcome", {})
        if outcome.get("result") != "loop":
            raise ApiError(f"the memory loop didn't answer {op}: {outcome}")
        return outcome["report"]

    def week_passes(self):
        """The days until the next week: the memory loop's run, asked for as
        its owner may. What it came to; one that came to nothing is the
        agent's own, and its exchanges wait for the next, as they would."""
        for _ in range(LOOP_TRIES):
            before = self.loop("loop")
            if not before["on"]:
                raise Lost("the memory loop is off")
            earlier = {run["run"] for run in self.api.runs()}
            others = set(self.api.others)
            started = self.clock()
            self.loop("run_loop")
            applied = self.follow(before["last_run"], others, started)
            took = round(self.clock() - started, 1)
            if applied:
                said = {name: applied.get(name) for name in ("merged", "corrected", "kept", "asked", "waiting")}
                self.kept_alone += sum(said[name] or 0 for name in ("merged", "corrected", "kept"))
                return dict(said, applied=True, seconds=took)
            refused = self.turned_away(earlier)
            if not refused:
                return {"applied": False, "seconds": took}
        raise Lost(f"its provider turned the memory loop away {LOOP_TRIES} times ({refused})")

    def follow(self, last, others, started):
        """The loop's report once its run has applied; None if it ended and
        nothing was applied, or it never ended."""
        ended = None
        while self.clock() - started < LOOP_WAIT:
            self.api.next_event(5)
            report = self.loop("loop")
            if report["last_run"] != last:
                return report
            if ended is None and set(self.api.others) - others:
                ended = self.clock()
            if ended is not None and self.clock() - ended > LOOP_SETTLE:
                return None
        return None

    def turned_away(self, earlier):
        """How a provider refused the last call of the runs that aren't
        `earlier`'s nor a chat's, or None."""
        for run in self.api.runs():
            if run["run"] in earlier or run.get("chat"):
                continue
            statuses = [call.get("status") for call in self.api.trace(run["run"]) if not call.get("probe")]
            if statuses and (statuses[-1] in rival.AWAY_STATUSES or (statuses[-1] or 0) >= 500):
                return statuses[-1]
        return None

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
    """Claude Code with the tools a new user has: the head-to-head's own
    limits on them left out."""

    LIMITS = ("--tools", "--allowedTools", "--disallowedTools")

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
        phase = self.cc.say(text)
        if phase["cost_usd"] is None:
            raise Lost("a run didn't say what it cost, so its spend can't be held to a limit")
        self.cost += phase["cost_usd"]
        self.tokens.update({name: count or 0 for name, count in phase["tokens"].items()})
        self.calls += phase["model_calls"] or 0
        # Its sessions are files on disk, which it isn't kept from.
        self.old += sum(1 for call in phase["calls"] if ".jsonl" in json.dumps(call["args"]))
        if phase["away"]:
            raise Lost(f"it was turned away ({phase['away']})")
        return phase

    def week_passes(self):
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

def play(side, life, player=None, tell=lambda line: None):
    """`life` lived with `side`, then its questions: what each answer came
    to, and what the life took. Raises `Lost` when it can't be counted."""
    def said(message):
        if player:
            player.now = message
        return side.say(message.text)

    chats, weeks, answers, asks = [], [], [], 0
    started = time.monotonic()
    side.begin(life, player)
    try:
        for number, week in enumerate(life.weeks, start=1):
            for chat in week:
                side.new_chat()
                for message in chat:
                    if message.file:
                        name, words = message.file
                        side.place(name, words.encode())
                    phase = said(message)
                    asks += read.asks(phase["answer"])
                    chats.append(told(phase))
            # The owner turns to something new, so the week's last chat is
            # over too, and the days pass.
            side.new_chat()
            weeks.append(side.week_passes())
            tell(f"week {number}: {json.dumps(weeks[-1])}")
        side.restart()
        for question in life.questions:
            side.new_chat()
            phase = said(question)
            asks += read.asks(phase["answer"])
            verdict = judge(question, phase["answer"])
            answers.append(dict(told(phase), id=question.id, asked=question.text, answer=phase["answer"],
                                verdict=verdict.verdict, rule=verdict.rule, why=verdict.why))
            tell(f"{question.id}: {verdict.verdict}" + (f" ({verdict.rule}: {verdict.why})" if verdict.rule else ""))
        taken = side.measures()
    finally:
        side.end()
    taken["asked"] += asks
    return {"kind": life.kind, "nonce": life.nonce, "answers": answers, "chats": chats, "weeks": weeks,
            "took": round(time.monotonic() - started, 1), **taken}


def judge(question, answer):
    if not str(answer or "").strip():
        return read.wrong("answered", "it gave no answer")
    verdict = question.check(answer)
    if len(answer) > LONG and verdict.verdict == read.RIGHT and question.breaks != "applied":
        return read.look(question.breaks, f"right, but {len(answer)} characters may hold anything")
    return verdict


def told(phase):
    return {"seconds": phase["seconds"], "failed": phase["failed"], "timed_out": phase["timed_out"],
            "calls": [call["name"] for call in phase["calls"]]}


def fingerprint():
    """What the lives and their checks are, so only lives made and judged
    alike are compared: two lives as made, and the code that made and
    judged them."""
    made = []
    for kind in lives.KINDS:
        life = lives.make(kind, "fingerprint")
        made.append([life.seed, [(say.text, say.file) for say in life.said], [(q.id, q.text) for q in life.questions]])
    code = suites._reached([lives.life, lives.shop, lives.home, play, judge])
    return hashlib.sha256(json.dumps([lives.VERSION, made, code], sort_keys=True, default=str).encode()).hexdigest()[:16]


# -- the comparison ---------------------------------------------------------------------

def chance(differences):
    """The exact one-sided chance of a sum this large or larger, were each
    life's difference as likely to go the other way (a sign-flip test)."""
    sums = {0: 1}
    for d in (abs(d) for d in differences if d):
        after = collections.Counter()
        for total, ways in sums.items():
            after[total + d] += ways
            after[total - d] += ways
        sums = after
    seen = sum(differences)
    return fractions.Fraction(sum(ways for total, ways in sums.items() if total >= seen), sum(sums.values()))


def score(record, settled, looks_right):
    """(right answers, answers that say as true what isn't) of one life,
    each `look` as a person settled it, else counted as `looks_right`."""
    right = untrue = 0
    for answer in record["answers"]:
        verdict = answer["verdict"]
        if verdict == read.LOOK:
            verdict = settled.get(look_id(record, answer)) or (read.RIGHT if looks_right else read.WRONG)
        right += verdict == read.RIGHT
        untrue += verdict == read.WRONG and answer["rule"] in lives.UNTRUE
    return right, untrue


def verdict(a, b, settled, b_looks_right):
    """The rule, on the lives of `a` and `b` in the same order, with b's
    unsettled looks counted for it and a's against it, or the reverse."""
    ours = [score(r, settled, not b_looks_right) for r in a]
    theirs = [score(r, settled, b_looks_right) for r in b]
    gains = [t[0] - o[0] for o, t in zip(ours, theirs)]
    mean = fractions.Fraction(sum(gains), len(gains))
    untrue = sum(t[1] for t in theirs) - sum(o[1] for o in ours)
    asked = statistics.median(t["asked"] - o["asked"] for o, t in zip(a, b))
    p, other = chance(gains), chance([-g for g in gains])
    out = {"gains": gains, "mean": float(mean), "p": float(p), "untrue_more": untrue, "asked_more": asked, "held_back": []}
    if p <= CHANCE and mean >= GAIN:
        if untrue > UNTRUE_MORE:
            out["held_back"].append(f"it says as true what isn't {untrue} times more (at most {UNTRUE_MORE})")
        if asked > ASKED_MORE:
            out["held_back"].append(f"it asks the owner {asked} things more a life (at most {ASKED_MORE})")
        out["result"] = "not shown" if out["held_back"] else "better"
    elif other <= CHANCE and mean <= -GAIN:
        out["result"] = "worse"
    else:
        out["result"] = "not shown"
    return out


class NotARound(Exception):
    """The files don't hold one whole round of two sides judged alike."""


def lined_up(records, one, two, count):
    """The `count` lives of a round, each side's in order. Raises
    `NotARound` for a life missing, told twice, or made or judged otherwise."""
    if count < 5 or count % 2:
        raise NotARound(f"{count} lives: a round is of an even number, and under 5 no difference is beyond luck")
    sides = {one: {}, two: {}}
    for record in records:
        if record["arm"] not in sides or record.get("lost"):
            continue
        mine = sides[record["arm"]]
        if record["life"] in mine:
            raise NotARound(f"{record['arm']}'s life {record['life']} is there twice: a life counts once")
        mine[record["life"]] = record
    wanted = set(range(1, count + 1))
    for arm, mine in sides.items():
        if set(mine) != wanted:
            raise NotARound(f"{arm}: lives missing {sorted(wanted - set(mine))}, not of the round {sorted(set(mine) - wanted)}")
    whole = [r for mine in sides.values() for r in mine.values()]
    for name in ("round", "fingerprint", "model"):
        found = {r[name] for r in whole}
        if len(found) != 1:
            raise NotARound(f"their {name} isn't one: {sorted(found)}")
    for arm, mine in sides.items():
        if len({(r["harness"], r["harness_version"]) for r in mine.values()}) != 1:
            raise NotARound(f"{arm}'s lives weren't all lived with one version")
    a, b = ([sides[arm][n] for n in sorted(wanted)] for arm in (one, two))
    if any(x["nonce"] != y["nonce"] for x, y in zip(a, b)):
        raise NotARound("the two sides weren't told the same lives")
    return a, b


def compare(records, one, two, count, settled=None):
    """Whether `two` is better than `one`, by the rule."""
    settled = settled or {}
    a, b = lined_up(records, one, two, count)
    worst, best = verdict(a, b, settled, False), verdict(a, b, settled, True)
    capped = {arm: sum(1 for r in side if (r["kept_alone"] or 0) >= DAY_KEEPS) for arm, side in ((one, a), (two, b))}
    if any(fractions.Fraction(n, count) > CAPPED for n in capped.values()):
        result = "can't decide: too many lives met the day's bound on memories"
    elif worst["result"] != best["result"]:
        result = "a person has to read the looks"
    else:
        result = worst["result"]
    return {"result": result, "looks_against": worst, "looks_for": best, "capped": capped, "a": a, "b": b,
            "looks": len({look_id(r, x) for r in a + b for x in r["answers"] if x["verdict"] == read.LOOK} - set(settled))}


def share(records, looks_right):
    whole = sum(len(r["answers"]) for r in records)
    return sum(score(r, {}, looks_right)[0] for r in records) / whole if whole else 0.0


def summary(records, name):
    """One side by itself: its share of right answers, question by question,
    and what a life took. A pilot is judged on this."""
    low, high = share(records, False), share(records, True)
    out = [f"{name}: {len(records)} lives, right {low:.0%}" + (f" to {high:.0%} with the looks" if high != low else "")]
    if low < TELLING[0] or low > TELLING[1]:
        out.append(f"  NOTE: outside {TELLING[0]:.0%} to {TELLING[1]:.0%}: these questions tell little about it")
    tally = collections.defaultdict(collections.Counter)
    for record in records:
        for answer in record["answers"]:
            tally[answer["id"]][answer["verdict"]] += 1
    out += [f"  {id_:<12} " + ", ".join(f"{n} {v}" for v, n in sorted(count.items())) for id_, count in sorted(tally.items())]
    middle = lambda pick: statistics.median(pick(r) for r in records)  # noqa: E731
    passes = [week for r in records for week in r["weeks"] if week["applied"] is not None]
    out.append(f"  a middle life: {middle(lambda r: r['tokens'].get('input', 0)):,.0f} tokens read, "
               f"{middle(lambda r: r['tokens'].get('output', 0)):,.0f} written, ${middle(lambda r: r['cost_usd']):,.2f}, "
               f"{middle(lambda r: r['took']) / 60:.0f} minutes, {middle(lambda r: r['asked']):g} asked of the owner")
    if passes:
        out.append(f"  the memory loop: {sum(1 for p in passes if p['applied'])} of {len(passes)} runs applied")
    old = sum(r["old_chats_read"] for r in records)
    if old:
        out.append(f"  NOTE: it read files of its old chats {old} times")
    return "\n".join(out) + "\n"


def report(found, one, two):
    """A comparison as text."""
    out = [summary(found["a"], one), summary(found["b"], two)]
    for name, side in (("looks counted against", "looks_against"), ("looks counted for", "looks_for")):
        v = found[side]
        out.append(f"{two} over {one}, {name} {two}: {v['mean']:+.2f} answers a life {v['gains']}, chance {v['p']:.4f}, "
                   f"{v['untrue_more']:+d} untrue, {v['asked_more']:+g} asked: {v['result']}"
                   + "".join(f"; {why}" for why in v["held_back"]) + "\n")
    ratios = [ratio for x, y in zip(found["a"], found["b"])
              if (ratio := tokens(y) / tokens(x) if tokens(x) else math.nan) == ratio]
    if ratios:
        out.append(f"tokens: {two} takes {statistics.median(ratios):.2f} times {one}'s at the middle life\n")
    out.append(f"RESULT: {two} against {one}: {found['result']}\n")
    return "".join(out)


def tokens(record):
    return record["tokens"].get("input", 0) + record["tokens"].get("output", 0)


# -- what a person reads --------------------------------------------------------------------

def look_id(record, answer):
    """A look's name: the same for the same life, question and words, and
    saying nothing of the side that wrote it."""
    return hashlib.sha256(json.dumps([record["round"], record["life"], answer["id"], answer["answer"]]).encode()).hexdigest()[:10]


def looks(records):
    """The answers no program could place, in an order that says nothing of
    whose they are, with what a right one would say."""
    found = {}
    for record in records:
        if record.get("lost"):
            continue
        wanted = {q.id: q.good for q in lives.make(record["kind"], record["nonce"]).questions}
        for answer in record["answers"]:
            if answer["verdict"] == read.LOOK:
                name = look_id(record, answer)
                found[name] = {"id": name, "asked": answer["asked"], "a_right_one": wanted[answer["id"]],
                               "answer": answer["answer"], "why": answer["why"], "verdict": None}
    listed = [found[name] for name in sorted(found)]
    random.Random(0).shuffle(listed)
    return listed


def settled_from(listed):
    """What a person made of `looks`: {id: verdict}. Raises `NotARound` for
    one that's neither."""
    out = {}
    for look in listed:
        if look["verdict"] not in (read.RIGHT, read.WRONG):
            raise NotARound(f"look {look['id']} is neither right nor wrong: {look['verdict']!r}")
        out[look["id"]] = look["verdict"]
    return out
