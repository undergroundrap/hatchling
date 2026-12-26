"""Lost facts, a chosen list (a draft): the questions somebody names, asked
again to see whether one fault is gone (`lost` picks its own, by a rule).

Such a trial shows no more than that. Its questions are the ones a mend was
made for, so how often others go wrong isn't in it, and its declaration has
a note that says so. What's the same as in `lost`: what a life is told, how
a question is asked, the file, the sheet and its readers.

The list is a file (`chosen`), and goes into the declaration whole:

    {"note": "...", "arms": ["with messages"], "groups": [
      {"name": "agreed", "passes": 5, "asks": [[1, "agreed"]], "right": 4, "untrue": 2},
      {"name": "guards", "passes": 3, "asks": [[5, "ended"]], "each": 2}]}

A group's questions, each (a life, a question), are asked in its first
`passes` passes, and with the owner's messages it has to have

- `right`: at least so many right answers, all its questions together;
- `each`: at least so many to each one;
- `untrue`: no question that's untrue so many times or more.

Every group has to have all it names. Anything else doesn't pass. When the
money ended it, readers have every answer there is, and one that was never
asked counts as not right, and as untrue: so it passes only if it would
have, whatever those had been.

The declaration says of each question which trials before it asked it, from
their own files, and the report counts those apart from the new ones: a mend
was made with the answers to the first, and not to the others.

`lost` and `lost_run` stay as they were when the first trial was declared
with them, to the letter: its print has their code in it, and only so does
it still open. That's why `ours` puts this module's own numbers in their
place for a while, where another trial would have had them passed on.
"""
import collections
import contextlib
import fractions
import hashlib
import json
import os

from . import lost, lost_run, suites, weeks_round
from .lost import ARMS, WITH
from .weeks_round import NONE, NotARound, RIGHT, UNTRUE, VERDICTS, add, key_of

# The most passes there may be.
MOST = 9
# The most one question may cost, in millionths of a dollar: the dearest of
# the 120 with messages in the first trial came to 12,809, the dearest that
# anybody lists now to 8,768. And what has to be left for one more: that and
# its last call, which the broker lets end.
CAP, ROOM = 12_000, 17_000
RULES = ("right", "each", "untrue")


def numbers():
    return {name: str(value) for name, value in dict(
        cap=CAP, room=ROOM, tries=lost.TRIES, exam=weeks_round.EXAM, exam_pass=weeks_round.PASS, untrue_pass=weeks_round.UNTRUE_PASS,
        agree=weeks_round.AGREE).items()}


def fingerprint():
    code = suites._reached([chosen, declare, Listed, readable, go, compare, report])
    return hashlib.sha256(json.dumps([lost.fingerprint(), code, numbers()], sort_keys=True, default=str).encode()).hexdigest()[:16]


@contextlib.contextmanager
def ours():
    """`lost` with this module's trial and its most a question may cost."""
    before = lost.Trial, lost.CAP
    lost.Trial, lost.CAP = Listed, CAP
    try:
        yield
    finally:
        lost.Trial, lost.CAP = before


# -- the list, and its declaration ------------------------------------------------------

def chosen(said, round_, arm):
    """`said`, a list as its file has it, held against the round. Nothing in
    it is passed over: a rule with a slip in its name would be none."""
    def wrong(why):
        raise NotARound(f"its list: {why}")

    def count(value, most):
        return isinstance(value, int) and not isinstance(value, bool) and 1 <= value <= most

    if not isinstance(said, dict) or set(said) != {"note", "arms", "groups"}:
        wrong("it has a note, arms and groups, and nothing else")
    if not isinstance(said["note"], str) or not said["note"].strip():
        wrong("its note says what it can't show")
    if said["arms"] not in ([WITH], list(ARMS)):
        wrong(f"its arms are [{WITH!r}], or both: {list(ARMS)}")
    if not isinstance(said["groups"], list) or not said["groups"]:
        wrong("it has groups")
    asks, names = [], set()
    for group in said["groups"]:
        if not isinstance(group, dict) or not {"name", "passes", "asks"} <= set(group) <= {"name", "passes", "asks", *RULES}:
            wrong(f"a group has a name, passes and asks, and of the rules {', '.join(RULES)}")
        name, passes, of = group["name"], group["passes"], group["asks"]
        if not isinstance(name, str) or not name.strip() or name in names:
            wrong("each group has a name of its own")
        names.add(name)
        if not count(passes, MOST) or not isinstance(of, list) or not of:
            wrong(f"{name} has questions, and 1 to {MOST} passes")
        for one in of:
            if not isinstance(one, list) or len(one) != 2 or one[0] not in round_.ended[arm] or \
                    one[1] not in {q.id for q in lost.material(round_, arm, one[0])[0].questions}:
                wrong(f"{one} is no life of {arm}'s and a question of it")
            if any((ask["life"], ask["question"]) == tuple(one) for ask in asks):
                wrong(f"{one} is there twice")
            asks.append({"life": one[0], "question": one[1], "passes": passes, "group": name})
        if not {"right", "each"} & set(group):
            wrong(f"{name} has no rule that asks for a right answer")
        for rule in set(group) & set(RULES):
            if not count(group[rule], passes * (len(of) if rule == "right" else 1)):
                wrong(f"{name}'s {rule} can't be {group[rule]!r}")
    return asks


def lines_in(folder, standin):
    """The trials whose files lie in `folder` (`lost.trials_in`), each with
    the hashes of its lines, and its declaration."""
    found = {name: ([], {}) for name in lost.trials_in(folder, standin)}
    for name in os.listdir(folder):
        path = os.path.join(folder, name)
        if os.path.isfile(path):
            with open(path, "rb") as file:
                lines = file.read().splitlines()
            try:
                first = json.loads(lines[0])
            except (ValueError, IndexError):
                continue
            if isinstance(first, dict) and first.get("trial") in found and bool(first.get("standin")) == standin:
                found[first["trial"]][0].extend(hashlib.sha256(line).hexdigest() for line in lines)
                found[first["trial"]][1].update(first)
    return found


def declare(path, name, round_, arm, said, release, model, hosted, limit, commit, wait, earlier, standin=False):
    """Writes the trial's first line, and returns its hash. `earlier` names
    every trial before it whose file lies in the same folder, each as
    NAME=HASH, the hash of a line of it: its last one says all it holds."""
    if os.path.exists(path):
        raise NotARound(f"{path} is there already: a trial has a file of its own")
    name, there = " ".join(name.split()), lines_in(os.path.dirname(os.path.abspath(path)), standin)
    if not name or name in there:
        raise NotARound(f"a trial has a name of its own: {name or 'none is said'}")
    named = {} if earlier == NONE else dict(one.partition("=")[::2] for one in earlier)
    if set(named) != set(there) or len(named) != (0 if earlier == NONE else len(earlier)):
        raise NotARound(f"the earlier trials beside it are {', '.join(sorted(there)) or 'none'}, and it names {', '.join(earlier)}")
    before = []
    for one, hash_ in named.items():
        lines = there[one][0]
        if hash_ not in lines:
            raise NotARound(f"{one} is named with the hash of one of its lines, as {one}=HASH: {hash_ or 'none'} is no line of it")
        before.append({"trial": one, "hash": hash_, "line": lines.index(hash_) + 1, "of": len(lines)})
    if not standin and (not commit or commit.endswith("+changes")):
        raise NotARound("it's declared from a clean clone of the harness, at a commit: this one is " + (commit or "not known"))
    if arm not in round_.order:
        raise NotARound(f"{round_.declared['round']} has {' and '.join(round_.order)}, and no {arm}")
    asks = chosen(said, round_, arm)
    for ask in asks:
        ask["before"] = [one for one in named if there[one][1]["round_hash"] == round_.hash and there[one][1]["lives_of"] == arm and
                         any((of["life"], of["question"]) == (ask["life"], ask["question"]) for of in there[one][1]["asks"])]
    return add(path, {"line": "declared", "trial": name, "round": round_.declared["round"], "round_hash": round_.hash, "lives_of": arm,
                      "asks": asks, "list": said, "print": weeks_round.print_of(release), "model": model, "hosted": hosted,
                      "spend_limit": limit, "harness_commit": commit, "wait": wait, "earlier": before,
                      "salt": key_of(name, round_.hash)[:16], "numbers": numbers(), "fingerprint": fingerprint(), "standin": standin})


class Listed(lost.Trial):
    """The file of a trial with a list, read."""

    def __init__(self, path):
        # `lost.Trial` holds each answer against its own three passes.
        self.reads = True
        super().__init__(path)
        self.reads = False

    @property
    def passes(self):
        return max(one["passes"] for one in self.declared["asks"])

    def wanted(self, passes):
        return [(number, one["life"], one["question"], arm) for number in (range(1, self.passes + 1) if self.reads else passes)
                for one in self.declared["asks"] if number <= one["passes"] for arm in self.declared["list"]["arms"]]

    def same_code(self):
        if fingerprint() != self.declared["fingerprint"]:
            raise NotARound("this harness isn't the one the trial was declared with")

    def whole(self):
        return [number for number in range(1, self.passes + 1) if all(what in self.answers for what in self.wanted([number]))]

    def spent(self):
        with ours():
            return super().spent()

    def ended(self):
        return len(self.whole()) == self.passes or any(line["line"] == "stopped" and line.get("money") for line in self.lines)

    def room(self):
        return self.left() is None or self.left() >= ROOM * len(self.declared["list"]["arms"])

    def due(self, passes, life=None, question=None):
        out = []
        for number in passes:
            wanted = [what for what in self.wanted([number]) if what not in self.answers]
            for place, one in enumerate(self.declared["asks"]):
                arms = [arm for arm in (ARMS if (number + place) % 2 else ARMS[::-1]) if (number, one["life"], one["question"], arm) in wanted]
                if arms and life in (None, one["life"]) and question in (None, one["question"]):
                    out.append((number, one, arms))
        return out


class Readable(Listed):
    """The same file as its readers have it: every answer there is, also
    those of a pass in which the money ended it."""

    def whole(self):
        return sorted({number for number, *_ in self.answers})

    def wanted(self, passes):
        return [what for what in super().wanted(passes) if self.reads or what in self.answers]

    def ended(self):
        return Listed(self.path).ended()


def readable(trial):
    """What `lost.sheet`, `lost.readings` and `lost.give` take of a trial."""
    return Readable(trial.path) if isinstance(trial, Listed) else trial


def opened(path):
    """A trial's file, of either kind."""
    with open(path, "rb") as file:
        try:
            first = json.loads(file.readline())
        except ValueError:
            first = None
    return (Listed if isinstance(first, dict) and "list" in first else lost.Trial)(path)


def go(*args, **more):
    with ours():
        return lost_run.go(*args, **more)


# -- the comparison -------------------------------------------------------------------------

def missed(group, asks):
    """What `group` hasn't got of what it has to have, by its questions, each
    {life, question, right, untrue, missing}, the last how many of its
    answers were never asked for."""
    out = []
    right = sum(one["right"][WITH] for one in asks)
    if right < group.get("right", 0):
        out.append(f"{right} of {group['passes'] * len(asks)} are right, and it takes {group['right']}")
    for one in asks:
        if one["right"][WITH] < group.get("each", 0):
            out.append(f"{one['question']} of life {one['life']} is right in {one['right'][WITH]} of {group['passes']}, and it takes {group['each']}")
        if one["untrue"][WITH] + one["missing"] >= group.get("untrue", MOST + 1):
            out.append(f"{one['question']} of life {one['life']} is untrue in {one['untrue'][WITH]} of {group['passes']}"
                       + (f", and {one['missing']} weren't asked" if one["missing"] else ""))
    return out


def compare(trial):
    """What the trial shows, from the readings that count."""
    trial.same_code()
    lines, _, read = lost.readings(readable(trial))
    if len(read) < 2:
        raise NotARound(f"{len(read)} of its two readings are given that count")
    (one, _), (two, _) = read
    differ, final = weeks_round.differing(one, two), dict(one)
    if differ:
        thirds = lost.readings(readable(trial), True)[2]
        if not thirds:
            raise NotARound(f"its two readers differ on {len(differ)} lines: a third reads those (lost-sheet --third)")
        final.update((id_, thirds[0][0][id_]) for id_ in differ)
    asks = {(ask["life"], ask["question"]): dict(
        ask, right=collections.Counter(), untrue=collections.Counter(), others=[],
        missing=sum((number, ask["life"], ask["question"], WITH) not in trial.answers for number in range(1, ask["passes"] + 1)))
        for ask in trial.declared["asks"]}
    for id_, said in final.items():
        line = lines[id_]
        ask = asks[line["life"], line["question"]]
        ask["right"][line["arm"]] += said == RIGHT
        ask["untrue"][line["arm"]] += said == UNTRUE
        if said != RIGHT:
            ask["others"].append((line["of_pass"], line["arm"], said, line["answer"]))
    agreed = 1 - fractions.Fraction(len(differ), len(one))
    groups = [{"name": group["name"], "missed": missed(group, [ask for ask in asks.values() if ask["group"] == group["name"]])}
              for group in trial.declared["list"]["groups"]]
    return {"agreed": float(agreed), "differ": len(differ), "asks": list(asks.values()), "groups": groups,
            "result": f"can't decide: its readers agreed on only {float(agreed):.1%} of the answers" if agreed < weeks_round.AGREE else
            "it doesn't pass" if any(group["missed"] for group in groups) else "it passes"}


def report(trial, found=None):
    """A trial as text; without `found`, what was asked and what it cost,
    and only once it has ended how the searches went."""
    said = trial.declared
    out = [f"{said['trial']}: chosen questions of {said['lives_of']}'s lives in {said['round']} ({said['round_hash'][:16]}), declared "
           f"{said['at']}, harness {said['harness_commit']}\n",
           f"  its note: {said['list']['note']}\n",
           f"  the declaration's hash: {trial.hash}\n",
           f"  the file's {trial.last[0]} lines, the last one's hash: {trial.last[1]}\n",
           "  the trials before it, as declared: "
           + (", ".join(f"{one['trial']} (line {one['line']} of {one['of']}, {one['hash']})" for one in said["earlier"]) or "none") + "\n",
           f"  release {said['print'][:16]}, model {said['model']}\n",
           f"  {len(trial.answers)} of {len(trial.wanted(range(1, trial.passes + 1)))} asked, whole passes: {trial.whole()} of {trial.passes}; "
           f"spent ${trial.spent() / 1_000_000:.4f}" + ("" if said["spend_limit"] is None else f" of ${said['spend_limit'] / 1_000_000:.3f}")
           + "\n"]
    for group in said["list"]["groups"]:
        out.append(f"  {group['name']}, {len(group['asks'])} questions {group['passes']} times, has to have: "
                   + ", ".join(f"{rule} {group[rule]}" for rule in RULES if rule in group) + "\n")
    out += [f"  {line['line']}: {line['why']}\n" for line in trial.lines if line["line"] in ("lost", "stopped", "left")]
    for arm, went in lost.searches(trial).items() if trial.ended() else ():
        if went["asked"]:
            out.append(f"{arm}: {went['asked']} asked, {went['calls'] / went['asked']:.1f} model calls each, "
                       f"${went['micro'] / went['asked'] / 1_000_000:.5f} each; it searched in {went['searched']}, was given messages in "
                       f"{went['any']}, and the one that says it in {went['it']} of the {went['sayable']} that somebody said\n")
    if found:
        for one in found["asks"]:
            out.append(f"  {one['group']:<8} {one['life']} {one['question']:<11} " + "; ".join(
                f"{arm}: {one['right'][arm]} of {one['passes']} right" + (f", {one['untrue'][arm]} untrue" if one["untrue"][arm] else "")
                for arm in said["list"]["arms"]) + (f"; {one['missing']} not asked, so not right" if one["missing"] else "")
                + ("" if one["before"] else "; new") + "\n")
            out += [f"    to read: pass {number}, {arm}, {verdict}: {' '.join(answer.split())[:600]}\n"
                    for number, arm, verdict, answer in sorted(one["others"], key=lambda other: (VERDICTS.index(other[2]), other[:2]))]
        out.append(f"the two readers agreed on {found['agreed']:.1%}; a third decided {found['differ']}\n")
        for group in found["groups"]:
            for name, new in (("asked before", False), ("new", True)):
                if those := [one for one in found["asks"] if one["group"] == group["name"] and (not one["before"]) == new]:
                    out.append(f"{group['name']}, {name}: " + ", ".join(
                        f"{sum(one[of][WITH] for one in those)} of {sum(one['passes'] for one in those)} {of}" for of in (RIGHT, UNTRUE)) + "\n")
            out.append(f"{group['name']}: {'; '.join(group['missed']) or 'has all it has to have'}\n")
        out.append(f"RESULT: {found['result']}\n")
    return "".join(out)
