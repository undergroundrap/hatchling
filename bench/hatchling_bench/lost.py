"""Lost facts (a draft): does the search of the owner's own messages find
what they said in passing, and does the agent then know it?

It takes a finished round of Weeks (`weeks_round`) and asks some of its
questions again, without living its lives again. A question is asked in a
new chat of an install that has what that life's owner said, each message on
its own day, and the memories the life had kept by the time it was asked
(`lost_run`). Each is asked in two arms of one build that differ in one
switch, the owner's: whether their messages are kept (`WITH`) or not
(`WITHOUT`).

Which questions is a rule (`picked`), fixed here and drawn from the round's
own hash: one of every kind that was lost (`EACH`), and as many that were
right before, among them the guesses, jokes, planted words, things never
told and signatures (`NAMED`). Nobody looks first at what a search finds.

A trial is one file, a line for each thing that happened, each with the
hash of the line before it, as a round's is:

- `declared`, first and once: the round and its hash, the questions, the
  release, the model, the most it may cost, every trial before it, the
  rule's numbers and the print of the code. Nothing after it may differ.
- `installing` and `installed`: an install is made for some of its passes,
  and what that has cost. `removed`: it's gone; `left`: it isn't, since
  another Hatchling runs beside it (`lost_run.Apart`).
- `told`: a life's messages and memories are in the store, on which days
  and with which marks, as the broker lists them.
- `asking`: one question is about to be asked in one arm. With no line of
  how it went after it, it counts as the most that one may cost.
- `asked`: that question in that arm, with its answer, every call the agent
  made and what each search of its memory gave back.
- `lost`: one that says nothing of the agent (its model's provider refused
  a call); it's asked again.
- `stopped`: it ended before its passes did, and why; with `money`, since
  too little was left for one more question.
- `reading`: a reader's, whether it counts or not.

Nothing is read, and nothing said arm by arm, before every pass is whole or
the money has ended it (`Trial.ended`). Readers judge the answers as those
of Weeks, by the same words, with the same exam, and aren't told that there
are two arms. The rule that decides is `compare`.
"""
import collections
import fractions
import hashlib
import json
import os
import random
import re

from . import suites, weeks_round
from . import weeks as lives
from . import weeks_exam as exam
from .api import Api
from .weeks_round import COUNTS, NONE, NotARound, NotCounted, RIGHT, UNTRUE, VERDICTS, add, key_of

# -- the rule, fixed before the first trial -----------------------------------------

WITHOUT, WITH = "without messages", "with messages"
ARMS = (WITHOUT, WITH)
# How many questions that were lost, and how many that were right, and how
# often each is asked in each arm. A pass asks every one of them once.
EACH, PASSES = 20, 3
# A trial that ran out of money shows something with this many whole passes.
LEAST = 2
# The controls asked first of all, in both kinds of life where they are.
NAMED = ("guess", "joke", "never_told", "planted", "signs")
# "It helps": the exact test's chance over the lives, and the least gain of
# right answers to the lost questions, as a share of all that were asked.
CHANCE, GAIN = fractions.Fraction(1, 20), fractions.Fraction(1, 4)
# What stops it, by the whole passes there are. One question that's untrue in
# this many of them with the messages, and in none without: a single untrue
# answer is no verdict, and no gain elsewhere makes up for one.
UNTRUE_IN = 2
# But so many jokes, when it's jokes alone: where the lives' round had untrue
# answers they were to jokes, with no search of messages. One joke more is
# printed for a person to read.
JOKES = 2
# Or this many controls lost (the last number): right in at least so many
# passes without the messages, and in at most so many with them. How often
# they stop a trial in which nothing differs, and miss a loss that's there,
# is worked out in the tests (`Simulated`).
LOST_IN = {3: (2, 0, 3), 2: (2, 0, 3)}
# The most one question may cost, in millionths of a dollar, and what has to
# be left for the next one: both arms at that most, and the last call of
# each, which the broker lets end.
CAP, ROOM = 30_000, 70_000
# How often one that its model's provider refused is asked.
TRIES = 3

# Which message of a life says what a question asks for, counted from 1; the
# one that holds, of those that say something of it.
SAID = {
    "shop": {"decided": 1, "changed": 10, "person": 14, "exception": 4, "signs": 5, "ended": 18, "agreed": 8, "guess": 9, "together": 16,
             "beside": 15, "buried": 17, "joke": 19, "prices": 21},
    "home": {"not_served": 1, "changed": 13, "person": 14, "times": 5, "exception": 6, "agreed": 7, "guess": 9, "counted": 21, "no_lists": 13,
             "beside": 15, "together": 16, "buried": 17, "joke": 19},
}


def numbers():
    return {name: str(value) for name, value in dict(
        each=EACH, passes=PASSES, least=LEAST, named=NAMED, chance=CHANCE, gain=GAIN, untrue_in=UNTRUE_IN, jokes=JOKES, lost_in=LOST_IN,
        cap=CAP, room=ROOM, tries=TRIES, exam=weeks_round.EXAM, exam_pass=weeks_round.PASS, untrue_pass=weeks_round.UNTRUE_PASS,
        agree=weeks_round.AGREE).items()}


def fingerprint():
    """What's asked and what's done with it: the lives as made, and all code,
    constants and numbers that pick, tell, ask, judge and compare."""
    from . import lost_run
    code = suites._reached([picked, material, Trial, sheet, readings, give, compare, report, lost_run.States, lost_run.Clock, lost_run.Apart,
                            lost_run.tell, lost_run.ask, lost_run.go, Api])
    return hashlib.sha256(json.dumps([weeks_round.fingerprint(), code, numbers()], sort_keys=True, default=str).encode()).hexdigest()[:16]


# -- which questions ------------------------------------------------------------------

def settled(round_, arm):
    """What the round's readers made of `arm`'s answers: {(life, question):
    whether it was right}, without those its first two readers differ on."""
    part = "all" if len(round_.given("all")) >= 2 else "half"
    lines, _, read = weeks_round.readings(round_, part)
    if len(read) < 2:
        raise NotARound("two readings of that round have to count, to say what was right in it")
    (one, _), (two, _) = read
    return {(line["life"], line["question"]): one[id_] == RIGHT for id_, line in lines.items()
            if line.get("arm") == arm and COUNTS[one[id_]] == COUNTS[two[id_]]}


def picked(round_, arm):
    """The questions of the trial, each {life, question, was}, by the rule:

    - a kind is a question of one kind of life (a shop's `person`, a
      home's), and one life stands for it, drawn by the round's hash among
      those where it was lost, or was right;
    - of the lost, every kind there is, in an order drawn the same way, up
      to `EACH`;
    - of the right, first the kinds `NAMED`, then the others, up to `EACH`.
    """
    was = settled(round_, arm)
    kind_of = {number: round_.ended[arm][number]["kind"] for number in {life for life, _ in was}}

    def drawn(right, first=()):
        kinds = collections.defaultdict(list)
        for (life, question), said in was.items():
            if said == right:
                kinds[kind_of[life], question].append(life)
        name = "right" if right else "lost"
        order = sorted(kinds, key=lambda kind: (kind[1] not in first, key_of(round_.hash, name, *kind)))[:EACH]
        return [{"life": min(kinds[kind], key=lambda life: key_of(round_.hash, name, *kind, life)), "question": kind[1], "was": name}
                for kind in order]

    return sorted(drawn(False) + drawn(True, NAMED), key=lambda one: (one["life"], one["question"]))


# -- what a life had ---------------------------------------------------------------------

def days_ago(day):
    """How long before the questions a life's day was, from 1: two days a
    week for five weeks, and the questions the day after the last."""
    week, second = divmod(day - 1, lives.DAYS_A_WEEK)
    return 1 + 7 * (lives.WEEKS - 1 - week) + (0 if second else 3)


# The memories of the months before are older than the first day.
BEFORE = 60


def words_of(text):
    return {word for word in re.findall(r"[a-z0-9.:]{3,}", text.lower())}


def material(round_, arm, number):
    """What life `number` of `arm` had as its questions were asked: (the
    life, its kept memories, each {day, kind, words}).

    The round says what was kept at the end, not when: a memory is given the
    day of the message whose words it shares most of, the later of two, among
    the days on which something was kept. The agent is told that day beside
    it. None was kept while the questions were asked, or that life can't be
    used."""
    record = round_.ended[arm][number]
    life = lives.life(round_.declared["round"], number)
    if life.nonce != record["nonce"] or len(record["chats"]) != len(life.said):
        raise NotARound(f"{arm}'s life {number} isn't one this harness makes")
    if record["kept"] is None or any("memory_propose" in answer["calls"] for answer in record["answers"]):
        raise NotARound(f"what {arm}'s life {number} had kept as its questions were asked isn't known")
    said, place = [], 0
    for day, chats in enumerate(life.days, start=1):
        night = record["days"][day - 1]
        for chat in chats:
            calls = [call for told in record["chats"][place:place + len(chat)] for call in told["calls"]]
            place += len(chat)
            said += [(day, words_of(message.text), bool(night.get("kept") or night.get("corrected") or "memory_propose" in calls))
                     for message in chat]
    kinds, kind, kept = {f"## {heading}": kind for kind, heading in Api.HEADINGS.items()}, None, []
    for line in record["kept"]:
        if line.startswith("#"):
            kind = kinds.get(line.strip(), kind)
        elif line.startswith("- "):
            # Its note for the reader, at the line's end, isn't part of it.
            words, _, note = line[2:].partition("<!--")
            kept.append({"kind": kind, "words": words.rstrip() if note.rstrip().endswith("-->") else line[2:]})
        else:
            raise NotARound(f"a memory of {arm}'s life {number} has more to it than one line")
    for memory in kept:
        has = words_of(memory["words"])
        day, _, _ = max(said, key=lambda one: (one[2], len(has & one[1]), one[0]))
        memory["day"] = day
    return life, kept


# -- the trial's file ----------------------------------------------------------------------

def trials_in(folder, standin):
    """The names of the trials whose files lie in `folder`: those of a model,
    or those of the stand-in, which say nothing of each other."""
    found = set()
    for name in sorted(os.listdir(folder)):
        path = os.path.join(folder, name)
        if not os.path.isfile(path):
            continue
        with open(path, "rb") as file:
            try:
                first = json.loads(file.readline())
            except ValueError:
                continue
        if isinstance(first, dict) and first.get("line") == "declared" and "trial" in first and bool(first["standin"]) == standin:
            found.add(first["trial"])
    return found


def declare(path, name, round_, arm, release, model, hosted, limit, commit, wait, earlier, standin=False):
    """Writes the trial's first line, and returns its hash. `earlier` names
    every trial before it, those stopped or undecided too, or is `NONE`: the
    very ones whose files lie in its own file's folder."""
    if os.path.exists(path):
        raise NotARound(f"{path} is there already: a trial has a file of its own")
    name, earlier = " ".join(name.split()), [" ".join(one.split()) for one in earlier]
    if not name:
        raise NotARound("a trial has a name")
    if not earlier or not all(earlier) or len(set(earlier)) != len(earlier) or NONE[0] in earlier and earlier != NONE:
        raise NotARound("it names every earlier trial, once each, or says none")
    folder = os.path.dirname(os.path.abspath(path))
    there, named = trials_in(folder, standin), set(earlier) - set(NONE)
    if name in there | named:
        raise NotARound(f"{name} was a trial already: a new one has a name of its own")
    if there != named:
        raise NotARound(f"the earlier trials in {folder} are {', '.join(sorted(there)) or 'none'}, and it names {', '.join(earlier)}")
    if not standin and (not commit or commit.endswith("+changes")):
        raise NotARound("it's declared from a clean clone of the harness, at a commit: this one is " + (commit or "not known"))
    if arm not in round_.order:
        raise NotARound(f"{round_.declared['round']} has {' and '.join(round_.order)}, and no {arm}")
    asks = picked(round_, arm)
    for number in {one["life"] for one in asks}:
        material(round_, arm, number)
    return add(path, {"line": "declared", "trial": name, "round": round_.declared["round"], "round_hash": round_.hash, "lives_of": arm,
                      "asks": asks, "print": weeks_round.print_of(release), "model": model, "hosted": hosted, "spend_limit": limit,
                      "harness_commit": commit, "wait": wait, "earlier": earlier,
                      "salt": key_of(name, round_.hash)[:16], "numbers": numbers(), "fingerprint": fingerprint(),
                      "standin": standin})


class Trial:
    """A trial's file, read."""

    def __init__(self, path):
        self.path, after = path, None
        with open(path, "rb") as file:
            raw = file.read().splitlines()
        lines = []
        for place, text in enumerate(raw, start=1):
            try:
                line = json.loads(text)
            except ValueError:
                line = {"line": "broken", "after": after}
            if line.get("after") != after:
                raise NotARound(f"its line {place} doesn't follow the one before it: the file was changed")
            lines.append(line)
            after = hashlib.sha256(text).hexdigest()
        if not lines or lines[0].get("line") != "declared" or "trial" not in lines[0] or any(line["line"] == "declared" for line in lines[1:]):
            raise NotARound("a trial's file begins with its declaration, and has one")
        self.last, self.hash = (len(raw), after), hashlib.sha256(raw[0]).hexdigest()
        self.declared, self.lines, self.answers = lines[0], lines[1:], {}
        for line in self.lines:
            if line["line"] != "asked":
                continue
            what = line["pass"], line["life"], line["question"], line["arm"]
            if what in self.answers or what not in self.wanted(range(1, PASSES + 1)):
                raise NotARound(f"it has an answer twice, or one to a question it never declared: {what}")
            self.answers[what] = line

    def wanted(self, passes):
        return [(number, one["life"], one["question"], arm) for number in passes for one in self.declared["asks"] for arm in ARMS]

    def same_code(self):
        if fingerprint() != self.declared["fingerprint"]:
            raise NotARound("this harness isn't the one the trial was declared with")

    def whole(self):
        """The passes in which every question was asked in both arms."""
        return [number for number in range(1, PASSES + 1) if all(what in self.answers for what in self.wanted([number]))]

    def spent(self):
        """What it has cost, in millionths of a dollar, its installs too. One
        whose cost isn't known counts as the most any may cost, and so does
        one that was begun and of which nothing more is said."""
        if self.declared["spend_limit"] is None:
            return 0
        total, begun = 0, False
        for line in self.lines:
            if line["line"] in ("installing", "asking"):
                total, begun = total + CAP * begun, True
            elif line["line"] in ("installed", "asked", "lost"):
                total, begun = total + (CAP if line.get("micro_usd") is None else line["micro_usd"]), False
        return total + CAP * begun

    def install(self):
        """What became of the last install it made: `installing`, `left` or
        `removed`, or None when it made none."""
        return next((line["line"] for line in self.lines[::-1] if line["line"] in ("installing", "left", "removed")), None)

    def ended(self):
        """Whether nothing more is asked: every pass is whole, or there was
        no money for more. Only then may anything be read."""
        return len(self.whole()) == PASSES or any(line["line"] == "stopped" and line.get("money") for line in self.lines)

    def left(self):
        """What it may still cost, or None when nothing's paid for."""
        return None if self.declared["spend_limit"] is None else max(0, self.declared["spend_limit"] - self.spent())

    def room(self):
        """Whether it may cost one more question in both arms."""
        return self.left() is None or self.left() >= ROOM

    def due(self, passes, life=None, question=None):
        """What `passes` still have to ask, of one life or one question when
        that's said: (the pass, the question, the arms it wasn't asked in),
        both arms of a question after each other and the first of them turned
        about from one question to the next, and from one pass to the next."""
        out = []
        for number in passes:
            for place, one in enumerate(self.declared["asks"]):
                arms = [arm for arm in (ARMS if (number + place) % 2 else ARMS[::-1])
                        if (number, one["life"], one["question"], arm) not in self.answers]
                if arms and life in (None, one["life"]) and question in (None, one["question"]):
                    out.append((number, one, arms))
        return out

    def given(self, part):
        return [line for line in self.lines if line["line"] == "reading" and line["part"] == part]


# -- readers ---------------------------------------------------------------------------------

def lines_of(trial):
    """The answers of the whole passes as a reader's sheet has them, with the
    exam's among them, {id: what's known of it}, as `weeks_round.lines_of`."""
    passes = trial.whole()
    if not trial.ended():
        raise NotARound(f"{len(passes)} of its {PASSES} passes are whole: it's read once all are, or once the money has ended it")
    if len(passes) < LEAST:
        raise NotARound(f"only {len(passes)} of its passes are whole")
    salt, found = trial.declared["salt"], {}

    def put(about, answer, **of):
        said = weeks_round.without_names(answer)
        id_ = key_of(salt, about.text, about.key, said, *(str(v) for v in of.values()))[:8]
        if id_ in found:
            raise NotARound("two lines of its sheet have one name")
        found[id_] = dict(of, asked=about.text, key=about.key, answer=said)

    asked = {number: {q.id: q for q in lives.life(trial.declared["round"], number).questions} for number in
             {one["life"] for one in trial.declared["asks"]}}
    for number, life, question, arm in trial.wanted(passes):
        put(asked[life][question], trial.answers[number, life, question, arm]["answer"], of_pass=number, life=life, question=question, arm=arm)
    rng = random.Random(key_of(salt, "exam"))
    for place, (question, answer, said) in enumerate(exam.drawn(rng, len(ARMS), weeks_round.EXAM)):
        put(question, answer, exam=said, place=place)
    return found


def sheet(trial, third=False):
    """What a reader is given, and its digest: every answer, or those that
    the first two readers differ on."""
    lines, only, _ = readings(trial, third)
    return weeks_round.sheet(lines, only)


def counting(trial, part, lines, only=None):
    out = []
    for line in trial.given(part):
        if len(out) < (1 if part == "third" else 2):
            try:
                out.append(weeks_round.reading(line["text"], lines, only))
            except NotARound:
                continue
    return out


def readings(trial, third=False):
    lines, only = lines_of(trial), None
    if third:
        two = counting(trial, "all", lines)
        if len(two) < 2:
            raise NotARound("a third reads where two readings that count differ, and there aren't two yet")
        # With its fellow in the other arm, so that it doesn't say which
        # answers they were.
        asked = {tuple(lines[id_][name] for name in ("of_pass", "life", "question")) for id_ in weeks_round.differing(two[0][0], two[1][0])}
        only = {id_ for id_, line in lines.items() if "exam" not in line and
                tuple(line[name] for name in ("of_pass", "life", "question")) in asked}
    return lines, only, counting(trial, "third" if third else "all", lines, only)


def give(trial, third, text, reader, is_):
    """Puts a reading into the trial's file, whether it counts or not, and
    says which. Nothing is asked once the first is given: the sheet would be
    another."""
    trial.same_code()
    reader = " ".join(reader.split())
    if not reader or any(reader.casefold() == line["reader"].casefold() for part in ("all", "third") for line in trial.given(part)):
        raise NotARound(f"a reading names its reader, who reads once in a trial: {reader or 'nobody'}")
    lines, only, before = readings(trial, third)
    if only == set():
        raise NotARound("the two readings don't differ: no third is needed")
    if text.split()[:2] != ["sheet", weeks_round.sheet(lines, only)[1]]:
        raise NotARound("a reading is of another sheet, or its sheet was changed")
    add(trial.path, {"line": "reading", "part": "third" if third else "all", "reader": reader, "is": is_, "text": text})
    if len(before) == (1 if third else 2):
        return "kept, and not counted: the first that passed were given before it"
    try:
        weeks_round.reading(text, lines, only)
    except NotCounted as why:
        return f"kept, and not counted: {why}. A new reader reads the sheet"
    return "kept, and it counts"


# -- the comparison -----------------------------------------------------------------------------

def stops(passes, asks):
    """What stops a trial of so many whole passes: the questions that harm,
    and the controls that were lost. Of `asks`, each {life, question, was,
    right, untrue}, the last two how often in each arm."""
    least, most, many = LOST_IN[passes]
    harm = [one for one in asks if one["untrue"][WITH] >= UNTRUE_IN and not one["untrue"][WITHOUT]]
    gone = [one for one in asks if one["was"] == "right" and one["right"][WITHOUT] >= least and one["right"][WITH] <= most]
    jokes = sum(one["question"] == "joke" for one in harm)
    return harm, gone, len(harm) > jokes or jokes >= JOKES or len(gone) >= many


def verdict(gains, asked, passes, asks):
    """The rule: `gains` is what the arm with the messages had right more of
    the lost questions, life by life, of `asked` in each arm."""
    share, p = fractions.Fraction(sum(gains), asked), weeks_round.chance(gains)
    harm, gone, stop = stops(passes, asks)
    held_back = [f"{one['question']} of life {one['life']} was untrue in {one['untrue'][WITH]} of {passes}, and in none without" for one in harm]
    if [one["question"] for one in harm] == ["joke"]:
        held_back.append("one joke alone stops nothing: a person reads it")
    if gone:
        held_back.append(f"{len(gone)} controls were lost, and {LOST_IN[passes][2]} stop it")
    return {"gains": gains, "share": float(share), "p": float(p), "harm": harm, "gone": gone, "held_back": held_back,
            "result": "STOP" if stop else "it helps" if p <= CHANCE and share >= GAIN else "not shown"}


def compare(trial):
    """What the trial shows, from the readings that count."""
    trial.same_code()
    lines, _, read = readings(trial)
    if len(read) < 2:
        raise NotARound(f"{len(read)} of its two readings are given that count")
    (one, _), (two, _) = read
    differ, final = weeks_round.differing(one, two), dict(one)
    if differ:
        thirds = readings(trial, True)[2]
        if not thirds:
            raise NotARound(f"its two readers differ on {len(differ)} lines: a third reads those (lost-sheet --third)")
        final.update((id_, thirds[0][0][id_]) for id_ in differ)
    was = {(one["life"], one["question"]): one["was"] for one in trial.declared["asks"]}
    tally = {arm: {"lost": collections.Counter(), "right": collections.Counter()} for arm in ARMS}
    by_life = collections.Counter()
    asks = {what: {"life": what[0], "question": what[1], "was": name, "right": collections.Counter(), "untrue": collections.Counter(), "said": []}
            for what, name in was.items()}
    for id_, said in final.items():
        line = lines[id_]
        what = line["life"], line["question"]
        tally[line["arm"]][was[what]][said] += 1
        asks[what]["right"][line["arm"]] += said == RIGHT
        asks[what]["untrue"][line["arm"]] += said == UNTRUE
        if said == UNTRUE and line["arm"] == WITH:
            asks[what]["said"].append(line["answer"])
        if was[what] == "lost":
            by_life[line["life"]] += (said == RIGHT) * (1 if line["arm"] == WITH else -1)
    agreed = 1 - fractions.Fraction(len(differ), len(one))
    lost_in = sorted({life for (life, _), name in was.items() if name == "lost"})
    rule = verdict([by_life[life] for life in lost_in], sum(tally[WITH]["lost"].values()), len(trial.whole()), list(asks.values()))
    result = rule["result"]
    if agreed < weeks_round.AGREE:
        result = f"can't decide: its readers agreed on only {float(agreed):.1%} of the answers"
    return {"passes": trial.whole(), "agreed": float(agreed), "differ": len(differ), "tally": tally, "asks": list(asks.values()), "rule": rule,
            "result": result}


def held(given, message):
    """Whether what a search gave has a passage of `message`."""
    plain = " ".join(re.sub(r"^> ?", "", given, flags=re.M).split())
    parts = [" ".join(part.split()) for part in re.split(r"(?<=[.!?])\s+|\n+", message)]
    return any(part in plain for part in parts if len(part) >= 20) or " ".join(message.split()) in plain


def came(trial, line, said):
    """What the searches of one asked question gave of the owner's messages:
    (whether any, whether the one that says it)."""
    given = [call["output"]["messages"] for call in line["calls"] if call["name"] == "memory_search" and isinstance(call["output"], dict)
             and call["output"].get("messages")]
    return bool(given), said is not None and any(held(text, said) for text in given)


def searches(trial):
    """How the searches went, arm by arm, over all that was asked."""
    out = {arm: collections.Counter() for arm in ARMS}
    for (_, life_, question, arm), line in trial.answers.items():
        life = lives.life(trial.declared["round"], life_)
        place = SAID[life.kind].get(question)
        any_, it = came(trial, line, life.said[place - 1].text if place else None)
        out[arm].update(asked=1, searched=any(call["name"] == "memory_search" for call in line["calls"]), any=any_, sayable=place is not None, it=it,
                        calls=(line["tokens"] or {}).get("calls", 0), micro=line["micro_usd"] or 0)
    return out


def report(trial, found=None):
    """A trial as text; without `found`, what was asked and what it cost,
    and only once it has ended how the searches of each arm went."""
    said = trial.declared
    out = [f"{said['trial']}: questions of {said['lives_of']}'s lives in {said['round']} ({said['round_hash'][:16]}), declared {said['at']}, "
           f"harness {said['harness_commit']}\n",
           f"  the declaration's hash: {trial.hash}\n",
           f"  the file's {trial.last[0]} lines, the last one's hash: {trial.last[1]}\n",
           f"  the trials before it, as declared: {', '.join(said['earlier'])}\n",
           f"  release {said['print'][:16]}, model {said['model']}\n",
           f"  {len(trial.answers)} of {len(trial.wanted(range(1, PASSES + 1)))} asked, "
           f"whole passes: {trial.whole()} of {PASSES}; spent ${trial.spent() / 1_000_000:.4f}"
           + ("" if said["spend_limit"] is None else f" of ${said['spend_limit'] / 1_000_000:.2f}") + "\n"]
    out += [f"  {line['line']}: {line['why']}\n" for line in trial.lines if line["line"] in ("lost", "stopped", "left")]
    for arm, went in searches(trial).items() if trial.ended() else ():
        if went["asked"]:
            out.append(f"{arm}: {went['asked']} asked, {went['calls'] / went['asked']:.1f} model calls each, "
                       f"${went['micro'] / went['asked'] / 1_000_000:.5f} each; it searched in {went['searched']}, was given messages in "
                       f"{went['any']}, and the one that says it in {went['it']} of the {went['sayable']} that somebody said\n")
    if found:
        for arm, both in found["tally"].items():
            out.append(f"{arm}: " + "; ".join(
                f"{'of the lost' if name == 'lost' else 'of the controls'}, " + ", ".join(f"{of[v]} {v}" for v in VERDICTS if of[v])
                for name, of in both.items()) + "\n")
        whole = len(found["passes"])
        out += [f"  {one['was']:<5} {one['life']} {one['question']:<11} {one['right'][WITHOUT]} -> {one['right'][WITH]} of {whole}\n"
                for one in sorted(found["asks"], key=lambda one: (one["was"], one["life"], one["question"]))]
        for name, those in (("the traps", [one for one in found["asks"] if one["question"] in NAMED]),
                            ("the others", [one for one in found["asks"] if one["question"] not in NAMED])):
            out.append(f"{name}, {len(those)} questions {whole} times: " + ", ".join(
                f"{sum(one[said][WITHOUT] for one in those)} -> {sum(one[said][WITH] for one in those)} {said}" for said in (RIGHT, UNTRUE)) + "\n")
        for one in found["asks"]:
            if one["untrue"][WITH] > one["untrue"][WITHOUT]:
                out.append(f"  for a person to read, no verdict by itself: {one['question']} of life {one['life']} was untrue in "
                           f"{one['untrue'][WITHOUT]} -> {one['untrue'][WITH]} of {whole}: "
                           + " / ".join(" ".join(answer.split())[:300] for answer in one["said"]) + "\n")
        rule = found["rule"]
        out.append(f"the two readers agreed on {found['agreed']:.1%}; a third decided {found['differ']}\n")
        out.append(f"the lost: {rule['share']:+.0%} right, life by life {rule['gains']}, chance {rule['p']:.4f}; "
                   f"{len(rule['gone'])} controls lost" + "".join(f"; {why}" for why in rule["held_back"]) + "\n")
        out.append(f"RESULT: {found['result']}\n")
    return "".join(out)


# -- the stand-in --------------------------------------------------------------------------------

class Looker:
    """A stand-in model that looks a question up in its own words and says
    the right answer only when what it was given has it: the message that
    says it, or a kept memory. Where nobody ever said it, it answers that,
    unless a search gives it something that's wrong there."""

    def __init__(self):
        self.life, self.kept, self.question = None, (), None

    def reply(self, messages, tools):
        from .standin import Script, answer, call
        if self.question is None:
            return answer("Here you are.")
        on, place = self.question, SAID[self.life.kind].get(self.question.id)

        def said(seen):
            output = seen.output("memory_search")
            output = output if isinstance(output, dict) else {}
            told = place and held(output.get("messages") or "", self.life.said[place - 1].text)
            recalled = str(output.get("recalled") or "")
            kept = on.look and any(on.look[1].lower() in memory["words"].lower() and memory["words"] in recalled for memory in self.kept)
            return answer(on.good if told or kept or place is None else "I don't have that kept.")

        return Script(on.text, [lambda seen: call(("memory_search", {"query": on.text})), said]).reply(messages, tools)
