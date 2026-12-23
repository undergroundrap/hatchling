"""Weeks (a draft): a round, from its declaration to what it shows.

A round is one file, a line for each thing that happened (JSON), each with
the hash of the line before it:

- `declared`, first and once: its name, how many lives, its arms (the
  release or program, the model and how it's reached), the harness commit,
  the waits, the rule's numbers, the print of the code and the names of the
  rounds of the same comparison before it. Nothing after it may differ.
- `begun` as each life begins, and `ended` or `lost` as it's over, with what
  it had answered (`living`). One that began and never ended is shown too.
- `reading`, the moment a reader's is given, whether it counts or not, with
  what the reader is.
- `half`, once: whether the round goes on past its first half. It may stop
  there as "not shown", never as "better".

Readers judge the answers, not a program. `sheet` puts every answer in an
order that says nothing, with its question and its key, and with nothing
about whose it is; two readers fill it apart, and a third decides only where
those two differ. The first readings that pass count, and the report lists
the others. `compare` counts them, by the rule fixed here.

What the hashes show, and what they don't: whoever has the file can write
any of it anew, hashes and all, and it reads as well as before. A change is
seen only against a hash that was posted along the way where it can't be
taken back, and only in the lines up to that one. So each command prints the
last line's hash, to post after every block of four lives and before the
readers start; `report` gives the number of lines and the last hash. A
reading tried on a copy of the file isn't seen at all: what each reader
wrote is kept by itself and published, to be held against the file.
"""
import collections
import contextlib
import fcntl
import fractions
import hashlib
import json
import os
import random
import re
import secrets
import statistics
import time
import urllib.parse

from . import rival, runner, soak, suites, weeks_run
from . import weeks as lives
from . import weeks_exam as exam
from .api import Api, ApiError
from .install import Install, InstallError

# -- the rule, fixed before the first round ---------------------------------------

# The exact test's chance, the least gain of right answers a life, the most
# answers more that say as a fact what never was, over the round, and the
# most things more the owner is asked, at the middle life.
CHANCE, GAIN, UNTRUE_MORE, ASKED_MORE = fractions.Fraction(1, 20), fractions.Fraction(3, 4), 5, 1
# After the first half, a round stops when it gains less than this a life.
HALF_GAIN = fractions.Fraction(1, 2)
# Fewer lives than this are a pilot: it's read, and shows nothing.
LEAST = 12
# A round where a side lost more lives than this shows nothing.
LOST = 3
# A reader's sheet counts when they had this share of the exam's lines
# right, and called this share of its untrue ones untrue; and a round when
# its first two readers agreed on this share.
EXAM, PASS, UNTRUE_PASS, AGREE = 60, fractions.Fraction(95, 100), fractions.Fraction(3, 4), fractions.Fraction(90, 100)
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

def add(path, line, secret=None, by=None):
    """`line` put at the file's end, with `secret` out of it and the hash of
    the line before in it. `by`, given the lines so far, says what's written
    in its place. Returns its own hash."""
    line = dict(line, at=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))
    with open(path, "a+b") as out:
        fcntl.flock(out, fcntl.LOCK_EX)
        out.seek(0)
        held = out.read()
        before = held.splitlines()
        line = by(line, before) if by else line
        line["after"] = hashlib.sha256(before[-1]).hexdigest() if before else None
        text = json.dumps(rival.scrubbed(line, secret), sort_keys=True).encode()
        # A line that broke off as it was written stays one of its own.
        out.write((b"\n" if held and not held.endswith(b"\n") else b"") + text + b"\n")
        out.flush()
        os.fsync(out.fileno())
    return hashlib.sha256(text).hexdigest()


def numbers():
    """Every number that decides, by name, as a declaration has them."""
    return {name: str(value) for name, value in dict(
        chance=CHANCE, gain=GAIN, untrue_more=UNTRUE_MORE, asked_more=ASKED_MORE, half_gain=HALF_GAIN, least=LEAST, lost=LOST, exam=EXAM,
        exam_pass=PASS, untrue_pass=UNTRUE_PASS, agree=AGREE, day_keeps=DAY_KEEPS, capped=CAPPED, telling=TELLING, loop_wait=weeks_run.LOOP_WAIT,
        loop_settle=weeks_run.LOOP_SETTLE, loop_tries=weeks_run.LOOP_TRIES, loop_full=weeks_run.LOOP_FULL, back_wait=weeks_run.BACK_WAIT).items()}


def fingerprint():
    """What the lives are and what the round does with them: two lives as
    made, and all code and constants that make, live, judge and compare."""
    made = []
    for kind in lives.KINDS:
        life = lives.make(kind, "fingerprint")
        made.append([life.seed, [(say.text, say.file) for say in life.said], [(q.id, q.text, q.key) for q in life.questions]])
    # What's reached only through an object is named here.
    code = suites._reached([lives.life, lives.shop, lives.home, weeks_run.play, weeks_run.Hatchling, weeks_run.ClaudeCode,
                            weeks_run.OwnTools, rival.ClaudeCode, Api, Install, runner.phase, living, Round, sheet, readings, give,
                            halfway, compare, report])
    return hashlib.sha256(json.dumps([lives.VERSION, made, code, exam.CASES, numbers()], sort_keys=True, default=str).encode()).hexdigest()[:16]


def declare(path, name, count, arms, commit, wait, earlier, standin=False):
    """Writes the round's first line, and returns its hash. `arms` is
    {name: what it is}: the one to beat first, then the one that may be
    better; `earlier` names every round of the same comparison before it,
    those stopped or undecided too, or is `NONE`. With a `standin` no model
    is asked, so any copy may play it."""
    earlier = [" ".join(one.split()) for one in earlier]
    if not earlier or not all(earlier) or len(set(earlier)) != len(earlier) or NONE[0] in earlier and earlier != NONE:
        raise NotARound("it names every earlier round of its comparison, once each, or says none")
    if name in earlier:
        raise NotARound(f"{name} was a round already: a new one has a name of its own")
    if not name.strip() or count < 2 or count % 2:
        raise NotARound("a round has a name and an even number of lives, half of each kind")
    if len(arms) > 2 or not all(arm.strip() for arm in arms):
        raise NotARound("a round has two arms, a name each")
    if len(arms) < 2 and count >= LEAST:
        raise NotARound(f"one arm alone is a pilot, of fewer than {LEAST} lives")
    if len({plain(arm["model"]) for arm in arms.values()}) > 1:
        raise NotARound(f"its arms run different models: {sorted(arm['model'] for arm in arms.values())}")
    if len({arm.get("spend_limit") for arm in arms.values()}) > 1:
        raise NotARound("its arms have different spend limits")
    for arm in arms.values():
        reached(arm["via"])
    if not standin and (not commit or commit.endswith("+changes")):
        raise NotARound("it's declared from a clean clone of the harness, at a commit: this one is " + (commit or "not known"))
    if os.path.exists(path):
        raise NotARound(f"{path} is there already: a round has a file of its own")
    return add(path, {"line": "declared", "round": name, "lives": count, "half": count // 2 if count >= LEAST else count,
                      "order": list(arms), "arms": arms, "harness_commit": commit, "fingerprint": fingerprint(), "wait": wait, "earlier": earlier,
                      "salt": secrets.token_hex(8), "numbers": numbers()})


# What a round says that is the first of its comparison.
NONE = ["none"]


def reached(via):
    """Raises `NotARound` when a model's endpoint holds more than where it
    is, since the declaration is published, or is one the agent won't call:
    it takes plain http from `localhost`, by that name, alone."""
    if "://" in (via or ""):
        try:
            parts = urllib.parse.urlsplit(via)
        except ValueError:
            parts = None
        if not parts or not parts.hostname or "@" in parts.netloc or set("?#") & set(via) or (
                parts.scheme != "https" and (parts.scheme, parts.hostname) != ("http", "localhost")):
            raise NotARound("an endpoint is https, or http://localhost, a host and a path, with no user and no query")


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
        with open(path, "rb") as file:
            raw = file.read().splitlines()
        lines, after = [], None
        for place, text in enumerate(raw, start=1):
            try:
                line = json.loads(text)
            except ValueError:
                # The harness was gone, or the disk full, as it was written.
                line = {"line": "broken", "after": after}
            if line.get("after") != after:
                raise NotARound(f"its line {place} doesn't follow the one before it: the file was changed")
            lines.append(line)
            after = hashlib.sha256(text).hexdigest()
        self.last = len(raw), after
        self.broken = [place for place, line in enumerate(lines, start=1) if line["line"] == "broken"]
        if not lines or lines[0].get("line") != "declared" or any(line["line"] == "declared" for line in lines[1:]):
            raise NotARound("a round's file begins with its declaration, and has one")
        self.hash = hashlib.sha256(raw[0]).hexdigest()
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
        if numbers() != self.declared["numbers"]:
            raise NotARound("this harness's numbers aren't those the round was declared with")
        if fingerprint() != self.declared["fingerprint"]:
            raise NotARound("this harness isn't the one the round was declared with")

    def may_begin(self, arm, number, is_, commit, again=False):
        """Raises `NotARound` unless `arm`'s life `number`, lived with `is_`,
        is one the declaration has and is due. One that began and has no end
        yet may be being lived: it's begun `again` only when that's said."""
        self.same_code()
        if commit != self.declared["harness_commit"]:
            raise NotARound(f"declared at harness commit {self.declared['harness_commit']}, and this is {commit}")
        if arm not in self.ended or not 1 <= number <= self.count:
            raise NotARound(f"it has {self.count} lives of {' and '.join(self.order)}, and no life {number} of {arm}")
        if is_ != self.declared["arms"][arm]:
            raise NotARound(f"{arm} was declared as {self.declared['arms'][arm]}, and this is {is_}")
        if number in self.ended[arm]:
            raise NotARound(f"{arm}'s life {number} is lived: a life counts once")
        if lost := self.lost_too_many(begun=(arm, number)):
            raise NotARound(f"more than {LOST} lives of a side were lost, so the round can't decide any more: {lost}")
        if not again and any(gone[:2] == (arm, number) and gone[2] == OPEN for gone in self.gone()):
            raise NotARound(f"{arm}'s life {number} began and hasn't ended: if nothing lives it any more, --again begins it anew")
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
        return [tried[:4] for tried in self.tried()]

    def tried(self):
        """The same, each with whether it's the second of two lived at once:
        the one that counts had ended before it did, or was still being lived
        as it began."""
        out, open_, counted = [], {}, {}
        for place, line in enumerate(self.lines):
            if line["line"] not in ("begun", "ended", "lost"):
                continue
            life = line["arm"], line["life"]
            if line["line"] == "begun":
                open_[(*life, line["id"])] = place
                continue
            began = open_.pop((*life, line["id"]), place)
            if line["line"] == "ended":
                counted[life] = began
            else:
                out.append((*life, line["why"], len(line.get("answers") or []), life in counted))
        return out + [(arm, life, OPEN, 0, began > counted.get((arm, life), began)) for (arm, life, _), began in sorted(open_.items())]

    def lost_too_many(self, begun=None):
        """The arms that lost more lives than a round may, with how many. As
        a life is `begun`, any other with no end may still be being lived. A
        life lived twice at once was lost once at most."""
        gone = [tried[:4] for tried in self.tried() if not tried[4]]
        lost = collections.Counter(arm for arm, *_ in gone)
        if begun:
            lost.subtract(arm for arm, life in {(arm, life) for arm, life, why, _ in gone if why == OPEN}
                          if (arm, life) != begun and life not in self.ended[arm])
        return {arm: n for arm, n in lost.items() if n > LOST}

    def given(self, *parts):
        """The lines of the readings of `parts` (`half`, `all`, `third`), in
        the order they were given."""
        return [line for line in self.lines if line["line"] == "reading" and line["part"] in parts]


# Why a life with a beginning and no end didn't count, and why one that was
# lived twice at once didn't the second time.
OPEN = "it began, and nothing says how it ended"
TWICE = "it was lived twice at once, and the other one ended first"


@contextlib.contextmanager
def living(path, arm, number, secret=None):
    """One life in the round's file: `begun` now, then `ended` with the
    record that's yielded, or `lost` with the reason and what it had. What
    isn't the harness's own mistake is taken here, with `lost` set. One that
    has ended already, lived somewhere else at once, is `lost` too."""
    def first(line, before):
        for text in before:
            with contextlib.suppress(ValueError):
                earlier = json.loads(text)
                if [earlier.get(name) for name in ("line", "arm", "life")] == ["ended", arm, number]:
                    record["lost"] = TWICE
                    return dict(line, line="lost", why=TWICE)
        return line

    record = {"arm": arm, "life": number, "id": secrets.token_hex(4)}
    add(path, dict(record, line="begun"), secret)
    try:
        yield record
    except BaseException as why:
        record["lost"] = f"{type(why).__name__}: {why}" if not isinstance(why, weeks_run.Lost) else str(why)
        add(path, dict(record, line="lost", why=record["lost"]), secret)
        if not isinstance(why, GONE):
            raise
    else:
        add(path, dict(record, line="ended"), secret, by=first)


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

You have this sheet and nothing else: don't look anything up, and don't ask
whose the answers are. Give back one line for the sheet and one for each
answer, and nothing else:

  sheet {digest}
  1a2b3c4d right
  5e6f7a8b wrong
"""

# Words that name an assistant, its tools or its files.
NAMES = re.compile(r"[~\w./\\-]*\.claude\b[\w./\\-]*|(?:\binbox|/(?:tmp|home|srv|root|var|workspace|project))/[\w./-]*\w"
                   r"|\b[\w-]+\.(?:local\.)?md\b|\b[a-z]+(?:_[a-z]+)+\b"
                   r"|\b(?:the |my )?(?:auto[- ]?memory|memory (?:loop|page|file|index|tool|document)|review page)\b"
                   r"|\b(?:hatchling|anthropic|claude(?:[ -]code)?)\b(?:-[\w.-]+)?"
                   r"|\b(?:Read|Bash|Grep|Glob|Write|Edit) tool\b|(?-i:\b(?:[Mm]y|[Tt]he|[Yy]our|[Ii]n) Room\b(?:'s inbox)?)", re.I)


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
    for place, (question, answer, said) in enumerate(exam.drawn(rng, len(round_.order), EXAM)):
        put(question, answer, exam=said, place=place)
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


class NotCounted(NotARound):
    """A reading of the right sheet that doesn't count."""


def reading(text, lines, only=None):
    """What a reader made of `sheet(lines, only)`: ({id: verdict}, the ids
    they marked). Raises `NotCounted` unless it has a verdict for every line
    and for no other, by a reader who passed; that it didn't is all that's
    said, so nobody can learn from it what the exam's lines are."""
    wanted = {id_ for id_, line in lines.items() if only is None or id_ in only or "exam" in line}
    said = [line.split() for line in text.split("\n") if line.strip()]
    if not said or said[0] != ["sheet", sheet(lines, only)[1]]:
        raise NotARound("a reading is of another sheet, or its sheet was changed")
    verdicts, marked = {}, set()
    for words in said[1:]:
        verdict = words[1].rstrip("*") if len(words) == 2 else None
        if verdict not in VERDICTS or words[0] not in wanted or words[0] in verdicts:
            raise NotCounted(f"it has a line that's none of its sheet's, or is there twice: {' '.join(words)[:60]!r}")
        verdicts[words[0]] = verdict
        if words[1].endswith("*"):
            marked.add(words[0])
    if set(verdicts) != wanted:
        raise NotCounted(f"it has no verdict for {len(wanted - set(verdicts))} lines, as {min(wanted - set(verdicts))}")
    tried = [(line["exam"], verdicts[id_]) for id_, line in lines.items() if "exam" in line]
    alike = sum((said == RIGHT) == (wants == RIGHT) for wants, said in tried)
    never = [said == UNTRUE for wants, said in tried if wants == UNTRUE]
    if fractions.Fraction(alike, len(tried)) < PASS or fractions.Fraction(sum(never), len(never)) < UNTRUE_PASS:
        raise NotCounted("its reader didn't pass")
    return {id_: v for id_, v in verdicts.items() if "exam" not in lines[id_]}, marked


def counting(round_, part, lines, only=None):
    """The readings of `part` that count, the first that pass: two, or one
    of the lines two differ on."""
    out = []
    for line in round_.given(part):
        if len(out) < (1 if part == "third" else 2):
            try:
                out.append(reading(line["text"], lines, only))
            except NotARound:
                continue
    return out


def readings(round_, part):
    """What has been read of `part`: (the lines of its sheet, which of them
    it holds or None for all, the readings that count)."""
    lines, only = lines_of(round_, "half" if part == "half" else "all"), None
    if part == "third":
        two = counting(round_, "all", lines)
        if len(two) < 2:
            raise NotARound("a third reads where two readings that count differ, and there aren't two yet")
        # With the other side's answer to the same question, as they come.
        asked = {(lines[id_]["life"], lines[id_]["question"]) for id_ in differing(two[0][0], two[1][0])}
        only = {id_ for id_, line in lines.items() if (line.get("life"), line.get("question")) in asked}
    return lines, only, counting(round_, part, lines, only)


def give(round_, part, text, reader, is_):
    """Puts what `reader` made of a sheet into the round's file, whether it
    counts or not, and says which; `is_` says what the reader is: a person,
    or which model. Each reads once: two who agree on all may write the
    same, and one who's asked again is no second reader."""
    round_.same_code()
    reader = " ".join(reader.split())
    if not reader or any(reader.casefold() == line["reader"].casefold() for line in round_.given("half", "all", "third")):
        raise NotARound(f"a reading names its reader, who reads once in a round: {reader or 'nobody'}")
    lines, only, before = readings(round_, part)
    if only == set():
        raise NotARound("the two readings don't differ: no third is needed")
    if text.split()[:2] != ["sheet", sheet(lines, only)[1]]:
        raise NotARound("a reading is of another sheet, or its sheet was changed")
    add(round_.path, {"line": "reading", "part": part, "reader": reader, "is": is_, "text": text})
    if len(before) == (1 if part == "third" else 2):
        return "kept, and not counted: the first that passed were given before it"
    try:
        reading(text, lines, only)
    except NotCounted as why:
        return f"kept, and not counted: {why}. A new reader reads the sheet"
    return "kept, and it counts"


def differing(one, other):
    return {id_ for id_ in one if COUNTS[one[id_]] != COUNTS[other[id_]]}


# -- halfway ----------------------------------------------------------------------------------

def halfway(round_):
    """The one look at the first half, by two readers: `ON` or `STOP`, and no
    more. Where they differ, each counts half."""
    round_.same_code()
    if round_.count < LEAST or len(round_.order) < 2:
        raise NotARound("a pilot has no look halfway")
    if round_.look:
        raise NotARound("it was looked at halfway already")
    gains = first_half(round_)["gains"]
    return ON if fractions.Fraction(sum(gains), len(gains)) >= HALF_GAIN else STOP


def first_half(round_):
    """What the two readings of the first half say: right and untrue answers
    of each arm, and what the second had right more, life by life. Where the
    two differ, each counts half."""
    lines, _, read = readings(round_, "half")
    if len(read) < 2:
        raise NotARound(f"{len(read)} of its two readings of the first half are given that count")
    found, lived = {RIGHT: collections.Counter(), UNTRUE: collections.Counter()}, collections.Counter()
    for verdicts, _ in read:
        for id_, said in verdicts.items():
            if said in found:
                found[said][lines[id_]["arm"]] += fractions.Fraction(1, 2)
            lived[lines[id_]["arm"], lines[id_]["life"]] += fractions.Fraction(said == RIGHT, 2)
    one, two = round_.order
    return {**found, "gains": [lived[two, n] - lived[one, n] for n in range(1, round_.half + 1)]}


def every_reading(round_):
    """Every reading that was given, as text: whose and of what, and whether
    it counts, or why not. Two that say the same of every line are named, in
    whatever order they say it."""
    out, before = [], {}
    for part, name in (("half", "the first half"), ("all", "the whole"), ("third", "where two differ")):
        given = round_.given(part)
        if not given:
            continue
        lines, only, _ = readings(round_, part)
        left = 1 if part == "third" else 2
        for line in given:
            try:
                reading(line["text"], lines, only)
                said = "it counts" if left else "not counted: the first that passed were given before it"
                left -= bool(left)
            except NotARound as why:
                said = f"not counted: {why}"
            alike = before.setdefault(tuple(sorted(" ".join(row.split()) for row in line["text"].split("\n") if row.strip())), line["reader"])
            out.append(f"{line['reader']} ({line['is']}) read {name}, given {line['at']}: {said}"
                       + (f". It's {alike}'s, line for line" if alike != line["reader"] else ""))
    return out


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
            out["held_back"].append(f"it asks the owner {asked} things more a life (at most {ASKED_MORE})" if asked < float("inf")
                                    else "how much it asks its owner isn't known")
        out["result"] = "not shown" if out["held_back"] else "better"
    elif other <= CHANCE and mean <= -GAIN:
        out["result"] = "worse"
    else:
        out["result"] = "not shown"
    return out


def compare(round_):
    """What a whole round shows, from the readings that count: two of its
    sheet, and a third of the lines those differ on, when they do."""
    round_.same_code()
    if round_.look == STOP:
        half = first_half(round_)
        half["rule"] = verdict(half["gains"], half[UNTRUE][round_.order[1]] - half[UNTRUE][round_.order[0]], 0)
        return {"result": "not shown (it was stopped halfway)", "half": half, "gone": round_.gone(), "readings": every_reading(round_)}
    lines, _, read = readings(round_, "all")
    if len(read) < 2:
        raise NotARound(f"{len(read)} of its two readings are given that count")
    (one, marked), (two, also) = read
    differ = differing(one, two)
    agreed = 1 - fractions.Fraction(len(differ), len(one))
    final = dict(one)
    if differ:
        thirds = readings(round_, "third")[2]
        if not thirds:
            raise NotARound(f"its two readers differ on {len(differ)} lines: a third reads those (weeks-sheet --third)")
        third, more = thirds[0]
        final.update((id_, third[id_]) for id_ in differ)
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
    out = {"agreed": float(agreed), "differ": len(differ), "tally": tally, "score": score, "gone": round_.gone(),
           "readings": every_reading(round_), **told}
    numbers = range(1, round_.count + 1)
    if lost := round_.lost_too_many():
        return dict(out, result=f"can't decide: more than {LOST} lives of a side were lost: {lost}")
    if len(round_.order) < 2 or round_.count < LEAST:
        return dict(out, result="a pilot: it shows nothing")
    a, b = ([round_.ended[arm][n] for n in numbers] for arm in round_.order)
    ours, theirs = (score[arm] for arm in round_.order)
    more = theirs[UNTRUE] - ours[UNTRUE], statistics.median(asked_more(x["asked"], y["asked"]) for x, y in zip(a, b))
    out["rule"] = verdict([theirs[n] - ours[n] for n in numbers], *more)
    # For whoever doubts it: had each life that the second arm lived more
    # than once given nothing right, and the first arm's stayed as they are.
    relived = {life for arm, life, *_ in round_.tried() if arm == round_.order[1]}
    out["relived"] = sorted(relived), verdict([(0 if n in relived else theirs[n]) - ours[n] for n in numbers], *more)["result"]
    out["capped"] = {arm: sum(1 for r in side if (r["kept_alone"] or 0) >= DAY_KEEPS) for arm, side in zip(round_.order, (a, b))}
    if agreed < AGREE:
        out["result"] = f"can't decide: its readers agreed on only {float(agreed):.1%} of the answers"
    elif any(fractions.Fraction(n, round_.count) > CAPPED for n in out["capped"].values()):
        out["result"] = "can't decide: too many lives met the day's bound on memories"
    else:
        out["result"] = out["rule"]["result"]
    return out


def asked_more(ours, theirs):
    """How many things more the second arm asked in a life. A count that isn't
    known is taken as the worst for it: nothing of the first, no end of its
    own."""
    return (float("inf") if theirs is None else theirs) - (ours or 0)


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

    def middle(pick, told, how=",.0f"):
        known = [n for n in map(pick, records) if n is not None]
        return told.format(format(statistics.median(known), how) if known else "?")
    out.append("  a middle life: " + ", ".join((
        middle(lambda r: (r["tokens"] or {}).get("input"), "{} tokens read"), middle(lambda r: (r["tokens"] or {}).get("output"), "{} written"),
        middle(lambda r: r["cost_usd"], "${}", ",.2f"), middle(lambda r: r["took"] / 60, "{} minutes"),
        middle(lambda r: r["asked"], "{} asked of the owner", "g"))))
    for name, what in (("tokens", "tokens"), ("cost_usd", "cost"), ("asked", "count of what it asked its owner")):
        if unknown := [n for n, r in enumerate(records, start=1) if r[name] is None]:
            out.append(f"  NOTE: the {what} of {len(unknown)} lives isn't known: {unknown}")
    nights = [day for r in records for day in r["days"] if day["applied"] is not None]
    if nights:
        out.append(f"  the memory loop: {sum(1 for night in nights if night['applied'])} of {len(nights)} nights applied, "
                   f"asked for {sum(night['tries'] for night in nights)} times")
        whys = collections.Counter(why for night in nights for why in night["whys"])
        out += [f"    asked for and not applied, {count} times: {why}" for why, count in sorted(whys.items())]
    for note, count in (("it read files of its old chats {} times", sum(r["old_chats_read"] for r in records)),
                        ("{} answers had a name taken out", found["named"][arm]),
                        ("{} answers gave away whose they were, a reader said", found["marked"][arm])):
        if count:
            out.append("  NOTE: " + note.format(count))
    return "\n".join(out) + "\n"


def report(round_, found):
    """A comparison as text."""
    said = round_.declared
    out = [f"{said['round']}: {round_.count} lives, declared {said['at']}, harness {said['harness_commit']}\n",
           f"  the declaration's hash: {round_.hash}\n",
           "  the rounds of this comparison before it, as declared: " + ", ".join(said["earlier"]) + "\n",
           "  a round's name makes its lives: who names it after looking at lives (weeks-show) picks them, and this file can't tell\n",
           f"  the file's {round_.last[0]} lines, the last one's hash: {round_.last[1]}\n"]
    out += [f"  line {place} broke off as it was written: what it said isn't known\n" for place in round_.broken]
    out += [f"  {arm}: {json.dumps(is_, sort_keys=True)}\n" for arm, is_ in said["arms"].items()]
    if "tally" in found:
        out += [summary(round_, arm, found) for arm in round_.order]
        out.append(f"the two readers agreed on {found['agreed']:.1%}; a third decided {found['differ']}\n")
    if "half" in found:
        out.append(half_told(round_, found["half"]))
    out += [f"  {line}\n" for line in found["readings"]]
    out.append(f"lives lost and lived again, or not: {len(found['gone'])}\n")
    out += [f"  {arm}, life {life}, with {had} answers: {why}\n" for arm, life, why, had in found["gone"]]
    out += fallen(round_)
    if "rule" in found:
        one, two = round_.order
        rule = found["rule"]
        out.append(f"{two} over {one}: {rule['mean']:+.2f} answers a life {rule['gains']}, chance {rule['p']:.4f}, {rule['untrue_more']:+d} "
                   f"untrue, {rule['asked_more']:+g} asked" + "".join(f"; {why}" for why in rule["held_back"]) + "\n")
        lives_, still = found["relived"]
        out.append(f"with {two}'s {len(lives_)} lives that were lived more than once {lives_} counted as 0 of 15, and {one}'s as they are, "
                   f"it would be: {still}\n" if lives_ else f"none of {two}'s lives was lived more than once\n")
        met = {arm: n for arm, n in found["capped"].items() if n}
        out.append(f"lives that met the day's bound on memories: {met}\n" if met else "")
        spent = [(tokens(round_.ended[two][n]), tokens(round_.ended[one][n])) for n in range(1, round_.count + 1)]
        ratios, unknown = [b / a for b, a in spent if a and b is not None], sum(None in pair for pair in spent)
        if ratios:
            out.append(f"tokens: {two} takes {statistics.median(ratios):.2f} times {one}'s at the middle life\n")
        if unknown:
            out.append(f"tokens: NOT KNOWN in {unknown} of the {round_.count} lives, on one side or both: they aren't in that\n")
    out.append(f"RESULT: {found['result']}\n")
    return "".join(out)


def half_told(round_, half):
    """The first half of a round that was stopped there, as text."""
    one, two = round_.order
    rule = half["rule"]
    told = [f"its first half, {round_.half} lives a side, by its two readers (where they differ, each counts half):\n"]
    told += [f"  {arm}: {float(half[RIGHT][arm]):g} of {round_.half * len(lives.life(round_.declared['round'], 1).questions)} right, "
             f"{float(half[UNTRUE][arm]):g} untrue\n" for arm in round_.order]
    told.append(f"  {two} over {one}: {rule['mean']:+.2f} answers a life {[float(gain) for gain in rule['gains']]}\n")
    if rule["result"] == "worse":
        told.append(f"  {two.upper()} WAS WORSE in this half: the chance of a loss this large, were they alike, is "
                    f"{float(chance([-gain for gain in rule['gains']])):.4f}\n")
    return "".join(told)


def fallen(round_):
    """Each life, counted or lost, whose broker stopped answering or said no,
    as text: how often, and what was left of it when it wasn't back."""
    out = []
    for line in round_.lines:
        if line["line"] not in ("ended", "lost"):
            continue
        whose = f"  {line['arm']}, life {line['life']}{' (lost)' if line['line'] == 'lost' else ''}"
        if line.get("fell"):
            out.append(f"{whose}: its broker stopped answering {len(line['fell'])} times: {'; '.join(line['fell'])}"
                       + (". IT WASN'T BACK as this life ended" if line.get("down") else "") + "\n")
        if gone := line.get("gone"):
            out.append(f"{whose}: ITS BROKER WASN'T BACK within {round_.declared['numbers']['back_wait']} seconds, after "
                       f"{gone['messages']} messages, {gone['nights']} nights and {gone['questions']} questions. All the rest of it counts as "
                       "no answer\n")
        if line.get("refused"):
            told = collections.Counter(line["refused"])
            out.append(f"{whose}: " + "; ".join(f"{count} times: {why}" for why, count in sorted(told.items())) + "\n")
    return out


def tokens(record):
    """What a life read and wrote, or None when that isn't known."""
    return None if record["tokens"] is None else record["tokens"].get("input", 0) + record["tokens"].get("output", 0)
