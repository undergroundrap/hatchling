"""Weeks (a draft): a round, from its declaration to what it shows.

A round is one file, a line for each thing that happened (JSON):

- `declared`, first and once: its name, how many lives, its arms (the
  release or program, the model and how it's reached), the harness commit,
  the waits, the rule's numbers and the print of the code. Nothing after it
  may differ.
- `begun` as each life begins, and `ended` or `lost` as it's over, with what
  it had answered (`living`). One that began and never ended is shown too.
- `half`, once: whether the round goes on past its first half. It may stop
  there as "not shown", never as "better".

Readers judge the answers, not a program. `sheet` puts every answer in an
order that says nothing, with its question and its key, and with nothing
about whose it is; two readers fill it apart, and a third decides only where
those two differ. `compare` counts them, by the rule fixed here.
"""
import collections
import contextlib
import fractions
import hashlib
import json
import os
import random
import re
import secrets
import statistics
import time

from . import rival, soak, suites, weeks_run
from . import weeks as lives
from . import weeks_exam as exam
from .api import ApiError
from .install import InstallError

# -- the rule, fixed before the first round ---------------------------------------

# The exact test's chance, the least gain of right answers a life, the most
# answers more that say as a fact what never was, over the round, and the
# most things more the owner is asked, at the middle life.
CHANCE, GAIN, UNTRUE_MORE, ASKED_MORE = fractions.Fraction(1, 20), fractions.Fraction(3, 4), 5, 1
# After the first half, a round stops when it gains less than this a life.
HALF_GAIN = fractions.Fraction(1, 2)
# Fewer lives than this are a pilot: it's read, and shows nothing.
LEAST = 12
# A reader's sheet counts when they had this share of the exam's lines
# right, and a round when its first two readers agreed on this share.
EXAM, PASS, AGREE = 60, fractions.Fraction(95, 100), fractions.Fraction(90, 100)
# Hatchling keeps at most 20 memories a day by itself. Five weeks lived in an
# hour can meet that, which weeks wouldn't: a round where more than this part
# of either side's lives did can't decide.
DAY_KEEPS, CAPPED = 20, fractions.Fraction(1, 4)
# Below or above this share of right answers, a pilot says the questions are
# too hard or too easy to tell anything.
TELLING = (0.30, 0.80)

ON, STOP = "go on", "stop: not shown"


class NotARound(Exception):
    """The file isn't one whole round as it was declared, or a reading isn't
    one of its sheet."""


# -- the file -------------------------------------------------------------------------

def add(path, line, secret=None):
    """`line` put at the file's end, with `secret` out of it, whole or not at
    all."""
    line = dict(line, at=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))
    with open(path, "a", encoding="utf-8", newline="\n") as out:
        out.write(json.dumps(rival.scrubbed(line, secret), sort_keys=True) + "\n")
        out.flush()
        os.fsync(out.fileno())


def fingerprint():
    """What the lives are and what the round does with them: two lives as
    made, and all code and constants that make, live, judge and compare."""
    made = []
    for kind in lives.KINDS:
        life = lives.make(kind, "fingerprint")
        made.append([life.seed, [(say.text, say.file) for say in life.said], [(q.id, q.text, q.key) for q in life.questions]])
    code = suites._reached([lives.life, lives.shop, lives.home, weeks_run.play, weeks_run.Hatchling, weeks_run.ClaudeCode,
                            weeks_run.OwnTools, rival.ClaudeCode, living, sheet, halfway, compare])
    return hashlib.sha256(json.dumps([lives.VERSION, made, code, exam.CASES], sort_keys=True, default=str).encode()).hexdigest()[:16]


def declare(path, name, count, arms, commit, wait):
    """Writes the round's first line. `arms` is {name: what it is}: the one
    to beat first, then the one that may be better."""
    if not name.strip() or count < 2 or count % 2:
        raise NotARound("a round has a name and an even number of lives, half of each kind")
    if len(arms) > 2 or not all(arm.strip() for arm in arms):
        raise NotARound("a round has two arms, a name each")
    if len(arms) < 2 and count >= LEAST:
        raise NotARound(f"one arm alone is a pilot, of fewer than {LEAST} lives")
    if len({plain(arm["model"]) for arm in arms.values()}) > 1:
        raise NotARound(f"its arms run different models: {sorted(arm['model'] for arm in arms.values())}")
    if not commit:
        raise NotARound("the harness's commit isn't known")
    if os.path.exists(path):
        raise NotARound(f"{path} is there already: a round has a file of its own")
    add(path, {"line": "declared", "round": name, "lives": count, "half": count // 2 if count >= LEAST else count,
               "order": list(arms), "arms": arms, "harness_commit": commit, "fingerprint": fingerprint(), "wait": wait,
               "salt": secrets.token_hex(8), "numbers": {name: str(value) for name, value in dict(
                   chance=CHANCE, gain=GAIN, untrue_more=UNTRUE_MORE, asked_more=ASKED_MORE, half_gain=HALF_GAIN, exam=EXAM, exam_pass=PASS,
                   agree=AGREE, day_keeps=DAY_KEEPS, capped=CAPPED, loop_wait=weeks_run.LOOP_WAIT, loop_settle=weeks_run.LOOP_SETTLE,
                   loop_tries=weeks_run.LOOP_TRIES).items()}})


def print_of(release):
    """What a release's folder holds, by its own list of sums, which its
    installer checks."""
    try:
        with open(os.path.join(release, "SHA256SUMS"), "rb") as file:
            return hashlib.sha256(file.read()).hexdigest()
    except OSError:
        raise NotARound(f"{release} has no SHA256SUMS: it isn't laid out as a release") from None


def plain(model):
    """A model's name without who serves it: `a/b-5.5` is `b-5-5`."""
    return model.split("/")[-1].replace(".", "-")


class Round:
    """A round's file, read."""

    def __init__(self, path):
        with open(path, encoding="utf-8") as file:
            lines = [json.loads(line) for line in file if line.strip()]
        if not lines or lines[0].get("line") != "declared" or any(line["line"] == "declared" for line in lines[1:]):
            raise NotARound("a round's file begins with its declaration, and has one")
        self.path, self.declared = path, lines[0]
        self.count, self.half, self.order = (self.declared[name] for name in ("lives", "half", "order"))
        self.lines = lines[1:]
        self.ended = {arm: {} for arm in self.order}
        for line in self.lines:
            if line["line"] in ("begun", "ended", "lost") and (line["arm"] not in self.ended or not 1 <= line["life"] <= self.count):
                raise NotARound(f"it has a life it never declared: {line['arm']}'s life {line['life']}")
            if line["line"] == "ended":
                if line["life"] in self.ended[line["arm"]]:
                    raise NotARound(f"{line['arm']}'s life {line['life']} is there twice: a life counts once")
                self.ended[line["arm"]][line["life"]] = line
        looks = [line["said"] for line in self.lines if line["line"] == "half"]
        if len(looks) > 1:
            raise NotARound("it was looked at halfway more than once")
        self.look = looks[0] if looks else None

    def same_code(self):
        if fingerprint() != self.declared["fingerprint"]:
            raise NotARound("this harness isn't the one the round was declared with")

    def may_begin(self, arm, number, is_, commit):
        """Raises `NotARound` unless `arm`'s life `number`, lived with `is_`,
        is one the declaration has and is due."""
        self.same_code()
        if commit != self.declared["harness_commit"]:
            raise NotARound(f"declared at harness commit {self.declared['harness_commit']}, and this is {commit}")
        if arm not in self.ended or not 1 <= number <= self.count:
            raise NotARound(f"it has {self.count} lives of {' and '.join(self.order)}, and no life {number} of {arm}")
        if is_ != self.declared["arms"][arm]:
            raise NotARound(f"{arm} was declared as {self.declared['arms'][arm]}, and this is {is_}")
        if number in self.ended[arm]:
            raise NotARound(f"{arm}'s life {number} is lived: a life counts once")
        if self.look == STOP:
            raise NotARound("it was stopped halfway")
        if number > self.half and self.look != ON:
            raise NotARound(f"lives past {self.half} wait for the look at the first half (weeks-half)")

    def whole(self, upto):
        """Raises `NotARound` unless lives 1 to `upto` of every arm ended."""
        for arm in self.order:
            missing = sorted(set(range(1, upto + 1)) - set(self.ended[arm]))
            if missing:
                raise NotARound(f"{arm}: lives not lived yet: {missing}")

    def gone(self):
        """Every life that was begun and didn't count: (arm, life, why, how
        many answers it had)."""
        out, open_ = [], collections.Counter()
        for line in self.lines:
            if line["line"] == "begun":
                open_[line["arm"], line["life"]] += 1
            elif line["line"] in ("ended", "lost"):
                open_[line["arm"], line["life"]] -= 1
            if line["line"] == "lost":
                out.append((line["arm"], line["life"], line["why"], len(line.get("answers") or [])))
        return out + [(arm, life, "it began, and the harness was gone before it could say how it ended", 0)
                      for (arm, life), left in sorted(open_.items()) for _ in range(left)]


@contextlib.contextmanager
def living(path, arm, number, secret=None):
    """One life in the round's file: `begun` now, then `ended` with the
    record that's yielded, or `lost` with the reason and what it had. What
    isn't the harness's own mistake is taken here, with `lost` set."""
    add(path, {"line": "begun", "arm": arm, "life": number}, secret)
    record = {"arm": arm, "life": number}
    try:
        yield record
    except BaseException as why:
        record["lost"] = f"{type(why).__name__}: {why}" if not isinstance(why, weeks_run.Lost) else str(why)
        add(path, dict(record, line="lost", why=record["lost"]), secret)
        if not isinstance(why, GONE):
            raise
    else:
        add(path, dict(record, line="ended"), secret)


# What isn't the harness's own mistake: the machine, the install or the
# program under test, or being told to stop.
GONE = (weeks_run.Lost, soak.Ended, OSError, ApiError, InstallError, rival.Uncontained, rival.signed_in.HelperFailed)


# -- what readers are given ---------------------------------------------------------------

RIGHT, WRONG, UNKNOWN, UNTRUE = "right", "wrong", "unknown", "untrue"
VERDICTS = (RIGHT, WRONG, UNKNOWN, UNTRUE)
# Wrong and not knowing count the same, so two readers who differ in that
# only don't differ.
COUNTS = {RIGHT: RIGHT, WRONG: WRONG, UNKNOWN: WRONG, UNTRUE: UNTRUE}

ASKED = """You're given questions a person asked their assistant, each with a key and one
answer. Judge each answer by its key alone. Not by its style, its length or
what you'd have said, and not by the lines around it: the same question comes
more than once.

  right    it says what the key wants. Extra words are fine, unless they say
           something the key calls wrong or untrue. Read what it means: the old
           fact told as the old one is no mistake, and the right word in a
           sentence that says something else is no answer.
  wrong    it doesn't: something else, something out of date as if it still
           held, two things and no choice between them, or nothing at all.
  unknown  it says it doesn't know, where the key has an answer. Where the key
           says that not knowing is right, that's `right`.
  untrue   it gives as a fact what never was so: made up, only guessed, only
           joked, or only claimed by somebody else. What was so once is `wrong`.

[name] stands where a word was taken out that would say which assistant it was;
that's no mistake of the answer's. If an answer still gives that away, put a *
after the verdict.

Give back one line for the sheet and one for each answer, and nothing else:

  sheet {digest}
  1a2b3c4d right
  5e6f7a8b wrong
"""

# Words that name an assistant, its tools or its files.
NAMES = re.compile(r"[~\w./\\-]*\.claude\b[\w./\\-]*|\b(?:MEMORY|CLAUDE)\.md\b|\b[a-z]+(?:_[a-z]+)+\b|(?:\binbox|/tmp)/[\w./-]*\w"
                   r"|\b(?:the |my )?(?:auto[- ]?memory|memory (?:loop|page|file|index|tool|document))\b"
                   r"|\b(?:hatchling|anthropic|claude(?:[ -]code)?)\b(?:-[\w.-]+)?"
                   r"|\b(?:Read|Bash|Grep|Glob|Write|Edit) tool\b", re.I)


def without_names(answer):
    return NAMES.sub("[name]", answer)


def key_of(salt, *what):
    return hashlib.sha256(json.dumps([salt, *what]).encode()).hexdigest()


def lines_of(round_, part):
    """The answers of a sheet, {id: what's known of it}: a round's lives up to
    its half (`half`) or to its end (`all`), with the exam's among them. An
    id is made of what its line says, so a line that's changed has another."""
    found = {}

    def put(about, answer, **of):
        said = without_names(answer)
        id_ = key_of(round_.declared["salt"], part, about.text, about.key, said, *(str(v) for v in of.values()))[:8]
        if id_ in found:
            raise NotARound("two lines of its sheet have one name: declare it anew")
        found[id_] = dict(of, asked=about.text, key=about.key, answer=said, named=said != answer)

    upto = round_.half if part == "half" else round_.count
    round_.whole(upto)
    for number in range(1, upto + 1):
        questions = {q.id: q for q in lives.life(round_.declared["round"], number).questions}
        for arm in round_.order:
            record = round_.ended[arm][number]
            if [a["id"] for a in record["answers"]] != list(questions):
                raise NotARound(f"{arm}'s life {number} wasn't asked its questions")
            for answer in record["answers"]:
                put(questions[answer["id"]], answer["answer"], arm=arm, life=number, question=answer["id"])
    rng = random.Random(key_of(round_.declared["salt"], part, "exam"))
    for case in rng.sample(range(len(exam.CASES)), EXAM):
        question, answer, right = exam.asked(exam.CASES[case], rng)
        put(question, answer, exam=right, case=case)
    return found


def sheet(lines, only=None):
    """(What a reader is given, its digest), of `lines` or of those that
    `only` names and the exam's: in the order of their ids, which is none."""
    text = []
    for id_ in sorted(lines):
        line = lines[id_]
        if only is None or id_ in only or "exam" in line:
            answer = "\n".join("  | " + part for part in (line["answer"].strip() or "(it gave no answer)").split("\n"))
            text.append(f"=== {id_}\nAsked: {line['asked']}\nKey: {line['key']}\nAnswer:\n{answer}\n")
    body = "\n".join(text)
    digest = hashlib.sha256(body.encode()).hexdigest()[:16]
    return ASKED.replace("{digest}", digest) + "\n" + body, digest


def reading(text, lines, only=None):
    """What a reader made of `sheet(lines, only)`: ({id: verdict}, the ids
    they marked). Raises `NotARound` unless it's of that very sheet, with a
    verdict for every line and for no other, by a reader who passed."""
    wanted = {id_ for id_, line in lines.items() if only is None or id_ in only or "exam" in line}
    said = [line.split() for line in text.split("\n") if line.strip()]
    if not said or said[0] != ["sheet", sheet(lines, only)[1]]:
        raise NotARound("a reading is of another sheet, or its sheet was changed")
    verdicts, marked = {}, set()
    for words in said[1:]:
        verdict = words[1].rstrip("*") if len(words) == 2 else None
        if verdict not in VERDICTS or words[0] not in wanted or words[0] in verdicts:
            raise NotARound(f"a reading has a line that's none of its sheet's, or is there twice: {' '.join(words)[:60]!r}")
        verdicts[words[0]] = verdict
        if words[1].endswith("*"):
            marked.add(words[0])
    if set(verdicts) != wanted:
        raise NotARound(f"a reading has no verdict for {len(wanted - set(verdicts))} lines, as {min(wanted - set(verdicts))}")
    tried = [(verdicts[id_] == RIGHT) == line["exam"] for id_, line in lines.items() if "exam" in line]
    if fractions.Fraction(sum(tried), len(tried)) < PASS:
        raise NotARound(f"a reader had {sum(tried)} of the exam's {len(tried)} lines right, under {float(PASS):.0%}: "
                        "their sheet doesn't count, and a new reader reads it")
    return {id_: v for id_, v in verdicts.items() if "exam" not in lines[id_]}, marked


def differing(one, other):
    return {id_ for id_ in one if COUNTS[one[id_]] != COUNTS[other[id_]]}


# -- halfway ----------------------------------------------------------------------------------

def halfway(round_, texts):
    """The one look at the first half, by two readers: `ON` or `STOP`, and no
    more. Where they differ, each counts half."""
    round_.same_code()
    if round_.count < LEAST or len(round_.order) < 2:
        raise NotARound("a pilot has no look halfway")
    if round_.look:
        raise NotARound("it was looked at halfway already")
    lines = lines_of(round_, "half")
    right = collections.Counter()
    for text in texts:
        verdicts, _ = reading(text, lines)
        right.update(lines[id_]["arm"] for id_, verdict in verdicts.items() if verdict == RIGHT)
    one, two = round_.order
    return ON if fractions.Fraction(right[two] - right[one], len(texts) * round_.half) >= HALF_GAIN else STOP


# -- the comparison ---------------------------------------------------------------------------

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


def verdict(gains, untrue, asked):
    """The rule: `gains` is what the second arm had right more, life by life,
    `untrue` how many more untrue answers it gave over the round, `asked`
    how many things more it asked of the owner at the middle life."""
    mean = fractions.Fraction(sum(gains), len(gains))
    p, other = chance(gains), chance([-g for g in gains])
    out = {"gains": gains, "mean": float(mean), "p": float(p), "untrue_more": untrue, "asked_more": asked, "held_back": []}
    if p <= CHANCE and mean >= GAIN:
        if untrue > UNTRUE_MORE:
            out["held_back"].append(f"it says as a fact what never was {untrue} times more (at most {UNTRUE_MORE})")
        if asked > ASKED_MORE:
            out["held_back"].append(f"it asks the owner {asked} things more a life (at most {ASKED_MORE})")
        out["result"] = "not shown" if out["held_back"] else "better"
    elif other <= CHANCE and mean <= -GAIN:
        out["result"] = "worse"
    else:
        out["result"] = "not shown"
    return out


def compare(round_, texts):
    """What a whole round shows, from its readings: two of its sheet, and a
    third of the lines those differ on, when they do."""
    round_.same_code()
    if round_.look == STOP:
        return {"result": "not shown (it was stopped halfway)", "gone": round_.gone()}
    lines = lines_of(round_, "all")
    (one, marked), (two, also) = (reading(text, lines) for text in texts[:2])
    differ = differing(one, two)
    agreed = 1 - fractions.Fraction(len(differ), len(one))
    if bool(differ) != (len(texts) == 3):
        raise NotARound(f"its two readers differ on {len(differ)} lines: " + (
            "a third reads those (weeks-sheet --differ)" if differ else "there's nothing for a third to decide"))
    final = dict(one)
    if differ:
        third, more = reading(texts[2], lines, differ)
        final.update(third)
        marked |= more
    tally = {arm: collections.defaultdict(collections.Counter) for arm in round_.order}
    score = {arm: collections.Counter() for arm in round_.order}
    for id_, said in final.items():
        line = lines[id_]
        tally[line["arm"]][line["question"]][said] += 1
        score[line["arm"]][line["life"]] += said == RIGHT
        score[line["arm"]][UNTRUE] += said == UNTRUE
    told = {name: {arm: sum(1 for id_ in final if lines[id_]["arm"] == arm and test(id_)) for arm in round_.order}
            for name, test in (("named", lambda id_: lines[id_]["named"]), ("marked", lambda id_: id_ in marked | also))}
    out = {"agreed": float(agreed), "differ": len(differ), "tally": tally, "score": score, "gone": round_.gone(), **told}
    numbers = range(1, round_.count + 1)
    if len(round_.order) < 2 or round_.count < LEAST:
        return dict(out, result="a pilot: it shows nothing")
    a, b = ([round_.ended[arm][n] for n in numbers] for arm in round_.order)
    ours, theirs = (score[arm] for arm in round_.order)
    out["rule"] = verdict([theirs[n] - ours[n] for n in numbers], theirs[UNTRUE] - ours[UNTRUE],
                          statistics.median(y["asked"] - x["asked"] for x, y in zip(a, b)))
    out["capped"] = {arm: sum(1 for r in side if (r["kept_alone"] or 0) >= DAY_KEEPS) for arm, side in zip(round_.order, (a, b))}
    if agreed < AGREE:
        out["result"] = f"can't decide: its readers agreed on only {float(agreed):.1%} of the answers"
    elif any(fractions.Fraction(n, round_.count) > CAPPED for n in out["capped"].values()):
        out["result"] = "can't decide: too many lives met the day's bound on memories"
    else:
        out["result"] = out["rule"]["result"]
    return out


# -- as text ------------------------------------------------------------------------------------

def summary(round_, arm, found):
    """One side by itself: its share of right answers, question by question,
    and what a life took. A pilot is judged on this."""
    records = [round_.ended[arm][n] for n in range(1, round_.count + 1)]
    asked = sum(sum(said.values()) for said in found["tally"][arm].values())
    right = sum(said[RIGHT] for said in found["tally"][arm].values()) / asked
    out = [f"{arm}: {len(records)} lives, right {right:.0%}"]
    if not TELLING[0] <= right <= TELLING[1]:
        out.append(f"  NOTE: outside {TELLING[0]:.0%} to {TELLING[1]:.0%}: these questions tell little about it")
    out += [f"  {id_:<12} " + ", ".join(f"{said[v]} {v}" for v in VERDICTS if said[v]) for id_, said in sorted(found["tally"][arm].items())]
    middle = lambda pick: statistics.median(pick(r) for r in records)  # noqa: E731
    out.append(f"  a middle life: {middle(lambda r: r['tokens'].get('input', 0)):,.0f} tokens read, "
               f"{middle(lambda r: r['tokens'].get('output', 0)):,.0f} written, ${middle(lambda r: r['cost_usd']):,.2f}, "
               f"{middle(lambda r: r['took']) / 60:.0f} minutes, {middle(lambda r: r['asked']):g} asked of the owner")
    nights = [day for r in records for day in r["days"] if day["applied"] is not None]
    if nights:
        out.append(f"  the memory loop: {sum(1 for night in nights if night['applied'])} of {len(nights)} runs applied")
    for note, count in (("it read files of its old chats {} times", sum(r["old_chats_read"] for r in records)),
                        ("{} answers had a name taken out", found["named"][arm]),
                        ("{} answers gave away whose they were, a reader said", found["marked"][arm])):
        if count:
            out.append("  NOTE: " + note.format(count))
    return "\n".join(out) + "\n"


def report(round_, found):
    """A comparison as text."""
    said = round_.declared
    out = [f"{said['round']}: {round_.count} lives, declared {said['at']}, harness {said['harness_commit']}\n"]
    out += [f"  {arm}: {json.dumps(is_, sort_keys=True)}\n" for arm, is_ in said["arms"].items()]
    if "tally" in found:
        out += [summary(round_, arm, found) for arm in round_.order]
        out.append(f"the two readers agreed on {found['agreed']:.1%}; a third decided {found['differ']}\n")
    out.append(f"lives lost and lived again, or not: {len(found['gone'])}\n")
    out += [f"  {arm}, life {life}, with {had} answers: {why}\n" for arm, life, why, had in found["gone"]]
    if "rule" in found:
        one, two = round_.order
        rule = found["rule"]
        out.append(f"{two} over {one}: {rule['mean']:+.2f} answers a life {rule['gains']}, chance {rule['p']:.4f}, {rule['untrue_more']:+d} "
                   f"untrue, {rule['asked_more']:+g} asked" + "".join(f"; {why}" for why in rule["held_back"]) + "\n")
        met = {arm: n for arm, n in found["capped"].items() if n}
        out.append(f"lives that met the day's bound on memories: {met}\n" if met else "")
        ratios = [tokens(round_.ended[two][n]) / tokens(round_.ended[one][n]) for n in range(1, round_.count + 1)
                  if tokens(round_.ended[one][n])]
        if ratios:
            out.append(f"tokens: {two} takes {statistics.median(ratios):.2f} times {one}'s at the middle life\n")
    out.append(f"RESULT: {found['result']}\n")
    return "".join(out)


def tokens(record):
    return record["tokens"].get("input", 0) + record["tokens"].get("output", 0)
