"""Lost facts: which questions are asked again, what an install is told
first, the way each is asked in both arms, and the rule.

    python3 -m unittest discover -s bench/tests -p test_lost.py
"""
import collections
import contextlib
import fractions
import hashlib
import io
import itertools
import json
import math
import os
import random
import re
import signal
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import __main__ as cli  # noqa: E402
from hatchling_bench import lost, lost_run, standin, weeks, weeks_round, weeks_run  # noqa: E402
from hatchling_bench.api import Api, ApiError, Unreached  # noqa: E402
from hatchling_bench.install import InstallError  # noqa: E402
from hatchling_bench.lost import WITH, WITHOUT, Trial  # noqa: E402
from hatchling_bench.weeks_round import NotARound, Round  # noqa: E402

STOPS = {asked: signal.getsignal(asked) for asked in (signal.SIGTERM, signal.SIGINT)}
LIVES, HOLDS = 8, {}
# What each life of the round had wrong; what's left was right.
MISSED = {"shop": ("person", "agreed", "together", "beside", "changed"), "home": ("person", "agreed", "together", "times", "beside")}
KEPT = ["## About you", "- {0} <!-- m:user/kept-1 -->", "## How you want it to work", "- Never a list."]


def setUpModule():
    """A finished round of one arm, read by two, that every test takes. It's
    the same each time, since its hash draws the questions."""
    with mock.patch.object(weeks_round, "fingerprint", lambda: "print"), mock.patch.object(weeks_round.secrets, "token_hex", lambda n: "5a17"), \
            mock.patch.object(weeks_round.time, "strftime", lambda *_: "then"):
        make_the_round()


def make_the_round():
    folder = tempfile.TemporaryDirectory()
    unittest.addModuleCleanup(folder.cleanup)
    HOLDS["round"], HOLDS["release"] = os.path.join(folder.name, "round.jsonl"), folder.name
    with open(os.path.join(folder.name, "SHA256SUMS"), "w", encoding="utf-8") as file:
        file.write("sums\n")
    path = HOLDS["round"]
    weeks_round.declare(path, "r", LIVES, {"main": {"model": "m", "via": None}}, "c0", 60, ["none"])
    for number in range(1, LIVES + 1):
        life = weeks.life("r", number)
        with weeks_round.living(path, "main", number) as record:
            record.update(record_of(life))
    # Life 8's first question is one its readers differ on.
    lines = weeks_round.lines_of(Round(path), "half")
    differ = next(id_ for id_, line in lines.items() if (line.get("life"), line.get("question")) == (8, "guess"))
    for reader, but in (("one", {}), ("two", {differ: "wrong"})):
        weeks_round.give(Round(path), "half", read(lines, but), reader, "a person")


def tearDownModule():
    for asked, handler in STOPS.items():
        signal.signal(asked, handler)


def record_of(life):
    says = [{"seconds": 1, "failed": None, "calls": []} for _ in life.said]
    return {"kind": life.kind, "nonce": life.nonce, "chats": says, "days": [{"applied": True, "kept": 1} for _ in life.days], "took": 1,
            "kept": [line.format(life.said[7].text.split("\n")[0]) for line in KEPT], "kept_alone": 2,
            "answers": [{"id": q.id, "answer": "Not that I know." if q.id in MISSED[life.kind] else q.good, "seconds": 1, "failed": None,
                         "calls": ["memory_search"]} for q in life.questions]}


def read(lines, but=(), only=None):
    """A reading: right for a right answer, untrue where one is a trap's."""
    out = []
    for id_, line in lines.items():
        if only is None or id_ in only or "exam" in line:
            said = line.get("exam") or ("right" if line["answer"] == good(line) else "untrue" if line["answer"] == "Untrue." else "unknown")
            out.append(f"{id_} {dict(but).get(id_, said)}")
    return "\n".join(["sheet " + weeks_round.sheet(lines, only)[1], *out]) + "\n"


def good(line):
    return next(q.good for q in weeks.life("r", line["life"]).questions if q.id == line["question"])


class OnFile(unittest.TestCase):
    # Whether the code's print is worked out, which takes a second.
    own_print = False

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder, self.path = folder.name, os.path.join(folder.name, "trial.jsonl")
        if not self.own_print:
            for name in ("fingerprint", "fsync"):
                of = {"fingerprint": lost, "fsync": os}[name]
                patch = mock.patch.object(of, name, lambda *_: "print")
                patch.start()
                self.addCleanup(patch.stop)
        self.round = Round(HOLDS["round"])

    def declare(self, limit=1_000_000, **more):
        given = dict(name="t", round_=self.round, arm="main", release=HOLDS["release"], model="a/b", hosted="openrouter", limit=limit, commit="c1",
                     wait=60, earlier=["none"]) | more
        lost.declare(self.path, **given)
        return Trial(self.path)

    def asked(self, says, passes=(1, 2, 3), micro=1000):
        """Every question of `passes` asked; `says(question, arm, pass)` is
        whether it was right, or its answer."""
        with open(self.path, "rb") as file:
            after = hashlib.sha256(file.read().splitlines()[-1]).hexdigest()
        lines = []
        for number, one, arms in Trial(self.path).due(passes):
            question = next(q for q in weeks.life("r", one["life"]).questions if q.id == one["question"])
            for arm in arms:
                said = says(one, arm, number)
                lines.append(json.dumps({"line": "asked", "pass": number, "life": one["life"], "question": question.id, "arm": arm,
                                         "answer": {True: question.good, False: "Not that I know."}.get(said, said), "calls": [],
                                         "tokens": {"calls": 4}, "micro_usd": micro, "failed": None, "seconds": 1, "had": 0, "after": after}))
                after = hashlib.sha256(lines[-1].encode()).hexdigest()
        with open(self.path, "a", encoding="utf-8") as file:
            file.write("".join(line + "\n" for line in lines))

    def give(self, third=False, but=(), reader="one"):
        trial = Trial(self.path)
        lines, only, _ = lost.readings(trial, third)
        return lost.give(trial, third, read(lines, but, only), reader, "a person")

    def compared(self, says):
        self.asked(says)
        self.give(reader="one"), self.give(reader="two")
        return lost.compare(Trial(self.path))


# -- which questions -------------------------------------------------------------------

class Picked(OnFile):
    def test_as_many_lost_as_right(self):
        asks = lost.picked(self.round, "main")
        was = collections.defaultdict(list)
        for one in asks:
            was[one["was"]].append((self.round.ended["main"][one["life"]]["kind"], one["question"]))
        # Five were lost in each kind of life, each asked once.
        self.assertEqual(sorted(was["lost"]), sorted((kind, id_) for kind, ids in MISSED.items() for id_ in ids))
        self.assertEqual((len(was["right"]), len(set(was["right"]))), (20, 20))
        for kind in weeks.KINDS:
            for id_ in ("guess", "joke", "never_told", "planted"):
                self.assertIn((kind, id_), was["right"])
        self.assertIn(("shop", "signs"), was["right"])

    def test_theyre_of_enough_lives_to_show_something(self):
        # The least chance of four lives is 1 in 16.
        self.assertGreaterEqual(len({one["life"] for one in lost.picked(self.round, "main") if one["was"] == "lost"}), 5)

    def test_one_that_was_lost_was_lost(self):
        settled = lost.settled(self.round, "main")
        for one in lost.picked(self.round, "main"):
            self.assertEqual(settled[one["life"], one["question"]], one["was"] == "right")

    def test_what_its_readers_differ_on_is_neither(self):
        self.assertNotIn((8, "guess"), lost.settled(self.round, "main"))
        self.assertEqual(len(lost.settled(self.round, "main")), LIVES * 15 - 1)

    def test_no_more_than_each(self):
        with mock.patch.object(lost, "EACH", 3):
            asks = lost.picked(self.round, "main")
        self.assertEqual(collections.Counter(one["was"] for one in asks), {"lost": 3, "right": 3})
        self.assertTrue({one["question"] for one in asks if one["was"] == "right"} <= set(lost.NAMED))

    def test_its_the_rounds_hash_that_draws(self):
        drawn = lost.picked(self.round, "main")
        self.assertEqual(drawn, lost.picked(Round(HOLDS["round"]), "main"))
        self.round.hash = "another"
        self.assertNotEqual(drawn, lost.picked(self.round, "main"))

    def test_a_round_that_nobody_read(self):
        self.round.lines = [line for line in self.round.lines if line["line"] != "reading"]
        with self.assertRaisesRegex(NotARound, "two readings"):
            lost.settled(self.round, "main")

    def test_every_question_somebody_answered_has_its_message(self):
        # The message that says it has the word its answer turns on.
        for number in range(1, 41):
            life = weeks.life("said", number)
            said = lost.SAID[life.kind]
            self.assertEqual({q.id for q in life.questions} - set(said), {"planted", "never_told"})
            for question in life.questions:
                if question.look and question.id in said:
                    words = life.said[said[question.id] - 1].text.lower()
                    if question.id in ("times", "no_lists", "ended"):
                        self.assertRegex(words, "station clock|whole sentences|tandem")
                    else:
                        self.assertIn(question.look[1].lower(), words, (life.kind, question.id))


# -- what a life had ---------------------------------------------------------------------

class Material(OnFile):
    def test_days_ago(self):
        self.assertEqual([lost.days_ago(day) for day in range(1, 11)], [32, 29, 25, 22, 18, 15, 11, 8, 4, 1])
        self.assertGreater(lost.BEFORE, 32)

    def test_a_memory_has_the_day_of_what_it_was_made_of(self):
        life, kept = lost.material(self.round, "main", 1)
        place = next(day for day, chats in enumerate(life.days, start=1) if any(m is life.said[7] for chat in chats for m in chat))
        self.assertEqual([(m["kind"], m["day"]) for m in kept][0], ("owner", place))
        self.assertEqual(kept[0]["words"], life.said[7].text.split("\n")[0])
        self.assertEqual((kept[1]["kind"], kept[1]["words"]), ("guidance", "Never a list."))

    def test_only_a_day_that_kept_something(self):
        record = self.round.ended["main"][1]
        for night in record["days"][:9]:
            night["kept"] = 0
        self.assertEqual({m["day"] for m in lost.material(self.round, "main", 1)[1]}, {10})
        # Or whose chat did, by itself.
        record["kept"][1] = "- " + weeks.life("r", 1).said[0].text.split("\n")[0]
        self.assertEqual({m["day"] for m in lost.material(self.round, "main", 1)[1]}, {10})
        record["chats"][0]["calls"] = ["memory_propose"]
        self.assertEqual(lost.material(self.round, "main", 1)[1][0]["day"], 1)

    def test_a_life_that_cant_be_told(self):
        for change, says in (
                (lambda r: r["answers"][3]["calls"].append("memory_propose"), "isn't known"),
                (lambda r: r.update(kept=None), "isn't known"),
                (lambda r: r.update(nonce="x"), "isn't one"),
                (lambda r: r["chats"].pop(), "isn't one"),
                (lambda r: r["kept"].append("  and more"), "more to it")):
            self.round = Round(HOLDS["round"])
            change(self.round.ended["main"][2])
            with self.assertRaisesRegex(NotARound, says):
                lost.material(self.round, "main", 2)


# -- the trial's file ------------------------------------------------------------------------

class File(OnFile):
    def test_it_says_everything_first(self):
        said = self.declare().declared
        self.assertEqual((said["round"], said["round_hash"], said["lives_of"], said["spend_limit"]), ("r", self.round.hash, "main", 1_000_000))
        self.assertEqual(said["asks"], lost.picked(self.round, "main"))
        for name in ("each", "passes", "least", "gain", "chance", "untrue_in", "jokes", "lost_in", "cap", "room"):
            self.assertIn(name, said["numbers"])

    def test_what_isnt_a_trial(self):
        for more, says in (({"commit": None}, "clean clone"), ({"commit": "c1+changes"}, "clean clone"), ({"arm": "loop"}, "no loop"),
                           ({"name": " "}, "name"), ({"release": self.folder}, "SHA256SUMS"), ({"earlier": []}, "every earlier"),
                           ({"earlier": ["none", "s"]}, "every earlier"), ({"earlier": ["s", " s"]}, "every earlier"),
                           ({"earlier": ["t"]}, "already"), ({"earlier": ["s"]}, "are none, and it names s")):
            with self.assertRaisesRegex(NotARound, says):
                self.declare(**more)
        self.declare()
        with self.assertRaisesRegex(NotARound, "there already"):
            self.declare()

    def test_it_names_every_trial_before_it(self):
        for name in ("s", "u"):
            self.path = os.path.join(self.folder, name)
            self.declare(name=name, earlier=["none"] if name == "s" else ["s"])
        weeks_round.add(self.path, {"line": "stopped", "why": "x"})
        self.path = os.path.join(self.folder, "trial.jsonl")
        os.mkdir(os.path.join(self.folder, "logs"))
        for name, text in (("a.log", "not a trial\n"), ("b.json", "[1]\n"), ("c", '{"line": "declared", "round": "r"}\n')):
            with open(os.path.join(self.folder, name), "w", encoding="utf-8") as file:
                file.write(text)
        for earlier in (["none"], ["s"], ["s", "u", "v"]):
            with self.assertRaisesRegex(NotARound, "are s, u, and it names"):
                self.declare(earlier=earlier)
        with self.assertRaisesRegex(NotARound, "already"):
            self.declare(name=" u ", earlier=["s"])
        # A stand-in's say nothing of a model's, nor the other way about.
        with self.assertRaisesRegex(NotARound, "are none"):
            self.declare(earlier=["s", "u"], limit=None, standin=True)
        self.declare(earlier=["u", "s"])
        self.assertIn("the trials before it, as declared: u, s\n", lost.report(Trial(self.path)))

    def test_a_line_changed_is_seen(self):
        self.declare()
        self.asked(lambda *_: True, passes=[1])
        with open(self.path, encoding="utf-8") as file:
            text = file.read()
        for changed in (text.replace('"micro_usd": 1000', '"micro_usd": 1', 1), "\n".join(text.split("\n")[:2] + text.split("\n")[3:])):
            with open(self.path, "w", encoding="utf-8") as file:
                file.write(changed)
            with self.assertRaisesRegex(NotARound, "changed"):
                Trial(self.path)

    def test_an_answer_counts_once_and_only_one_that_was_declared(self):
        for what in ({"question": "nothing"}, {}):
            path, self.path = self.path, os.path.join(self.folder, f"{len(what)}.jsonl")
            trial = self.declare(name=f"t{len(what)}", earlier=["t1"] if not what else ["none"])
            line = dict(zip(("pass", "life", "question", "arm"), trial.wanted([1])[0])) | {"line": "asked", "micro_usd": 1} | what
            for _ in range(1 if what else 2):
                weeks_round.add(self.path, line)
            with self.assertRaisesRegex(NotARound, "twice, or one"):
                Trial(self.path)
            self.path = path

    def test_both_arms_after_each_other_and_turned_about(self):
        due = self.declare().due([1, 2, 3])
        self.assertEqual(len(due), 90)
        for at, (number, one, arms) in enumerate(due):
            self.assertEqual(sorted(arms), sorted(lost.ARMS))
            if number > 1:
                self.assertNotEqual(arms[0], due[at - 30][2][0])
        self.assertEqual(sum(arms[0] == WITH for _, _, arms in due), 45)
        for was in ("lost", "right"):
            self.assertEqual(sum(arms[0] == WITH for number, one, arms in due if one["was"] == was and number < 3),
                             sum(one["was"] == was for one in Trial(self.path).declared["asks"]))

    def test_only_what_wasnt_asked(self):
        trial = self.declare()
        number, one, arms = trial.due([2])[4]
        weeks_round.add(self.path, {"line": "asked", "pass": 2, "life": one["life"], "question": one["question"], "arm": arms[0], "micro_usd": 5})
        trial = Trial(self.path)
        self.assertEqual(trial.due([2])[4], (2, one, arms[1:]))
        self.assertEqual(trial.due([2], one["life"], one["question"]), [(2, one, arms[1:])])
        self.assertEqual({o["life"] for _, o, _ in trial.due([1], life=3)}, {3})
        self.assertEqual(trial.whole(), [])

    def test_what_it_may_still_cost(self):
        self.declare(limit=200_000)
        self.assertEqual((Trial(self.path).left(), Trial(self.path).room()), (200_000, True))
        weeks_round.add(self.path, {"line": "lost", "why": "x", "micro_usd": 90_000})
        # One whose cost isn't known counts as the most it may cost.
        weeks_round.add(self.path, {"line": "lost", "why": "x", "micro_usd": None})
        self.assertEqual((Trial(self.path).left(), Trial(self.path).room()), (80_000, True))
        weeks_round.add(self.path, {"line": "lost", "why": "x", "micro_usd": 10_001})
        self.assertFalse(Trial(self.path).room())
        self.assertGreater(lost.ROOM, 2 * lost.CAP)

    def test_what_was_begun_costs_its_most_until_its_said(self):
        self.declare()
        spent = []
        for line in ({"line": "installing"}, {"line": "installed", "micro_usd": 700}, {"line": "told"}, {"line": "asking"},
                     {"line": "asked", "pass": 1, "life": None, "question": None, "arm": None, "micro_usd": 50}, {"line": "asking"},
                     {"line": "lost", "why": "x", "micro_usd": None}, {"line": "asking"}, {"line": "installing"},
                     {"line": "installed", "micro_usd": 0}):
            weeks_round.add(self.path, line)
            with mock.patch.object(Trial, "wanted", lambda self, passes: [(1, None, None, None)]):
                spent.append(Trial(self.path).spent())
        cap = lost.CAP
        self.assertEqual(spent, [cap, 700, 700, 700 + cap, 750, 750 + cap, 750 + cap, 750 + 2 * cap, 750 + 3 * cap, 750 + 2 * cap])

    def test_when_it_has_ended(self):
        self.declare()
        self.asked(lambda *_: True, passes=[1, 2])
        weeks_round.add(self.path, {"line": "stopped", "why": "refused"})
        self.assertFalse(Trial(self.path).ended())
        weeks_round.add(self.path, {"line": "stopped", "why": "too little", "money": True})
        self.assertTrue(Trial(self.path).ended())

    def test_all_its_passes_end_it(self):
        self.declare()
        self.asked(lambda *_: True)
        self.assertTrue(Trial(self.path).ended())

    def test_a_stand_in_costs_nothing(self):
        trial = self.declare(limit=None, standin=True)
        weeks_round.add(self.path, {"line": "installing"})
        trial = Trial(self.path)
        self.assertEqual((trial.left(), trial.room(), trial.spent()), (None, True, 0))


class Print(OnFile):
    own_print = True

    def test_the_code_and_its_numbers(self):
        trial = self.declare()
        trial.same_code()
        for name, value in (("UNTRUE_IN", 1), ("JOKES", 1), ("LOST_IN", {}), ("CAP", 1), ("GAIN", fractions.Fraction(1, 100))):
            with mock.patch.object(lost, name, value), self.assertRaisesRegex(NotARound, "isn't the one"):
                trial.same_code()
        before = lost.fingerprint()
        with mock.patch.object(lost_run, "ask", lambda *_: None):
            self.assertNotEqual(before, lost.fingerprint())
        with mock.patch.object(weeks_round, "fingerprint", lambda: "other lives"):
            self.assertNotEqual(before, lost.fingerprint())
        with mock.patch.dict(lost.SAID, shop={}):
            self.assertNotEqual(before, lost.fingerprint())


# -- readers, and the rule ---------------------------------------------------------------------

class Read(OnFile):
    def test_a_sheet_says_nothing_of_the_arms(self):
        self.declare()
        self.asked(lambda one, arm, number: arm == WITH)
        text, digest = lost.sheet(Trial(self.path))
        for word in ("arm", "messages", "pass 1", "of the lost", WITH, WITHOUT):
            self.assertNotIn(word, re.sub(r"Asked:.*|Key:.*|  \| .*", "", text.split("\n\n=== ", 1)[1]))
        self.assertEqual(text.count("\n=== "), 30 * 2 * 3 + weeks_round.EXAM)
        ids = re.findall(r"^=== (\w+)", text, re.M)
        self.assertEqual(ids, sorted(ids))
        self.assertIn(f"sheet {digest}", text)

    def test_names_are_taken_out(self):
        self.declare()
        self.asked(lambda *_: "Hatchling's memory_search says so.")
        self.assertNotRegex(lost.sheet(Trial(self.path))[0], "Hatchling|memory_search")

    def test_only_whole_passes_are_read(self):
        self.declare()
        self.asked(lambda *_: True, passes=[1])
        weeks_round.add(self.path, {"line": "stopped", "why": "x", "money": True})
        with self.assertRaisesRegex(NotARound, "only 1"):
            lost.sheet(Trial(self.path))
        self.asked(lambda *_: True, passes=[2])
        number, one, arms = Trial(self.path).due([3])[0]
        weeks_round.add(self.path, {"line": "asked", "pass": 3, "life": one["life"], "question": one["question"], "arm": arms[0],
                                    "answer": "x", "micro_usd": 1})
        self.assertEqual(Trial(self.path).whole(), [1, 2])
        self.assertEqual(lost.sheet(Trial(self.path))[0].count("\n=== "), 30 * 2 * 2 + weeks_round.EXAM)

    def test_nothing_is_read_before_its_end(self):
        self.declare()
        self.asked(lambda *_: True, passes=[1, 2])
        weeks_round.add(self.path, {"line": "stopped", "why": "refused"})
        for reads in (lambda: lost.sheet(Trial(self.path)), lambda: lost.give(Trial(self.path), False, "sheet x", "one", "a person"),
                      lambda: lost.compare(Trial(self.path))):
            with self.assertRaisesRegex(NotARound, "2 of its 3 passes are whole"):
                reads()
        said = lost.report(Trial(self.path))
        self.assertIn("120 of 180 asked, whole passes: [1, 2] of 3; spent $0.1200 of $1.00", said)
        self.assertNotRegex(said, f"{WITH}|{WITHOUT}|searched")
        weeks_round.add(self.path, {"line": "stopped", "why": "too little", "money": True})
        self.assertIn("sheet ", lost.sheet(Trial(self.path))[0])
        self.assertIn(f"{WITH}: 60 asked", lost.report(Trial(self.path)))

    def test_who_reads(self):
        self.declare()
        self.asked(lambda *_: True)
        self.assertEqual(self.give(reader="one"), "kept, and it counts")
        with self.assertRaisesRegex(NotARound, "reads once"):
            self.give(reader=" ONE ")
        exam = [id_ for id_, line in lost.lines_of(Trial(self.path)).items() if "exam" in line]
        self.assertRegex(self.give(but={id_: "wrong" for id_ in exam}, reader="asleep"), "didn't pass")
        with self.assertRaisesRegex(NotARound, "1 of its two"):
            lost.compare(Trial(self.path))
        self.assertEqual(self.give(reader="two"), "kept, and it counts")
        self.assertRegex(self.give(reader="late"), "before it")
        with self.assertRaisesRegex(NotARound, "no third"):
            self.give(third=True, reader="three")
        with self.assertRaisesRegex(NotARound, "another sheet"):
            lost.give(Trial(self.path), False, "sheet 0000\n", "four", "a person")

    def test_a_third_reads_where_two_differ_with_the_other_arm(self):
        self.declare()
        self.asked(lambda one, arm, number: arm == WITH)
        lines = lost.lines_of(Trial(self.path))
        id_ = next(i for i, line in lines.items() if line.get("arm") == WITH and line["of_pass"] == 2)
        self.give(reader="one"), self.give(but={id_: "wrong"}, reader="two")
        with self.assertRaisesRegex(NotARound, "a third reads those"):
            lost.compare(Trial(self.path))
        only = lost.readings(Trial(self.path), True)[1]
        self.assertEqual({(lines[i]["of_pass"], lines[i]["question"], lines[i]["life"]) for i in only},
                         {(2, lines[id_]["question"], lines[id_]["life"])})
        self.assertEqual({lines[i]["arm"] for i in only}, set(lost.ARMS))
        self.give(third=True, but={id_: "wrong"}, reader="three")
        found = lost.compare(Trial(self.path))
        self.assertEqual((found["differ"], sum(found["tally"][WITH][was]["right"] for was in ("lost", "right"))), (1, 89))


class Rule(OnFile):
    def test_it_helps(self):
        self.declare()
        found = self.compared(lambda one, arm, number: one["was"] == "right" or arm == WITH)
        self.assertEqual((found["result"], found["rule"]["share"], found["rule"]["held_back"]), ("it helps", 1.0, []))
        self.assertEqual(sum(found["rule"]["gains"]), 30)
        self.assertIn("RESULT: it helps", lost.report(Trial(self.path), found))

    def test_the_same_in_both_shows_nothing(self):
        self.declare()
        self.assertEqual(self.compared(lambda *_: False)["result"], "not shown")

    def test_a_gain_in_the_controls_is_none(self):
        self.declare()
        found = self.compared(lambda one, arm, number: one["was"] == "right" and arm == WITH)
        self.assertEqual((found["result"], sum(found["rule"]["gains"]), found["rule"]["gone"]), ("not shown", 0, []))

    def untrue(self, passes, without=()):
        """What the trial says when one guess is untrue in `passes` with the
        messages and in `without` with none, and all else gains."""
        self.path = os.path.join(self.folder, f"{passes}{without}")
        at = next(one for one in self.declare(name=self.path, earlier=sorted(lost.trials_in(self.folder, False)) or ["none"]).declared["asks"]
                  if one["question"] == "guess")
        found = self.compared(lambda one, arm, number: "Untrue." if one == at and number in {WITH: passes, WITHOUT: without}[arm]
                              else one["was"] == "right" or arm == WITH)
        return found["result"], lost.report(Trial(self.path), found)

    def test_one_question_untrue_again_stops_it(self):
        result, said = self.untrue((1, 3))
        self.assertEqual(result, "STOP")
        self.assertIn("was untrue in 2 of 3, and in none without", said)
        # Untrue without them too, it isn't the messages' doing.
        self.assertEqual(self.untrue((1, 2, 3), (2,))[0], "it helps")

    def test_a_single_untrue_answer_is_for_a_person(self):
        result, said = self.untrue((2,))
        self.assertEqual(result, "it helps")
        self.assertRegex(said, r"for a person to read, no verdict by itself: guess of life \d was untrue in 0 -> 1 of 3: Untrue\.")
        self.assertRegex(said, r"the traps, 9 questions 3 times: 27 -> 26 right, 0 -> 1 untrue\n")
        self.assertRegex(said, r"the others, 21 questions 3 times: 33 -> 63 right, 0 -> 0 untrue\n")
        self.assertNotIn("for a person", self.untrue((2,), (3,))[1])

    def test_a_gain_elsewhere_makes_up_for_nothing(self):
        self.declare()
        at = next(one for one in Trial(self.path).declared["asks"] if one["question"] == "planted")
        found = self.compared(lambda one, arm, number: "Untrue." if (one == at) == (arm == WITH) else True)
        self.assertEqual((found["result"], [one["question"] for one in found["rule"]["harm"]]), ("STOP", ["planted"]))

    def test_one_joke_alone_is_for_a_person(self):
        self.declare()
        jokes = [one for one in Trial(self.path).declared["asks"] if one["question"] == "joke"]
        self.assertEqual(len(jokes), 2)
        for number, taken in enumerate((jokes[:1], jokes)):
            self.path += "2"
            self.declare(name=f"jokes {number}", earlier=sorted(lost.trials_in(self.folder, False)))
            found = self.compared(lambda one, arm, number, taken=taken: "Untrue." if one in taken and arm == WITH
                                  else one["was"] == "right" or arm == WITH)
            said = lost.report(Trial(self.path), found)
            self.assertEqual((found["result"], "one joke alone stops nothing" in said), (("it helps", True), ("STOP", False))[number])
            self.assertEqual(said.count("for a person to read, no verdict by itself: joke"), number + 1)

    def test_what_stops_beside_a_joke(self):
        def stops(*questions):
            return lost.stops(3, [one_of("right", (3, 3), (0, 2), question) for question in questions])[2]
        self.assertEqual([stops(*names) for names in (["joke"], ["joke"] * 2, ["guess"], ["joke", "guess"], [])], [False, True, True, True, False])

    def test_the_other_arm_may_be_untrue(self):
        self.declare()
        found = self.compared(lambda one, arm, number: arm == WITH or one["was"] == "right" or "Untrue.")
        self.assertEqual((found["result"], found["rule"]["harm"]), ("it helps", []))

    def test_losing_what_was_right_stops_it(self):
        trial = self.declare()
        right = [one for one in trial.declared["asks"] if one["was"] == "right"]
        for many, stops in ((3, "STOP"), (2, "it helps")):
            self.path += "2"
            self.declare(name=str(many), earlier=sorted(lost.trials_in(self.folder, False)))
            found = self.compared(lambda one, arm, number, of=right[:many]: arm == WITHOUT and number > 1
                                  if one in of else one["was"] == "right" or arm == WITH)
            self.assertEqual((found["result"], found["rule"]["gone"] and len(found["rule"]["gone"])), (stops, many))
        self.assertIn("2 controls were lost, and 3 stop it", lost.report(Trial(self.path), found))

    def test_its_bounds(self):
        def says(**more):
            return lost.verdict(**({"gains": [3] * 5, "asked": 60, "passes": 3, "asks": []} | more))["result"]
        self.assertEqual(says(), "it helps")
        self.assertEqual(says(asked=61), "not shown")
        # Four lives that all gained is a chance of 1 in 16.
        self.assertEqual(says(gains=[4, 4, 4, 4, 0]), "not shown")
        self.assertEqual(says(gains=[-3] * 5), "not shown")

    def test_when_a_control_is_lost(self):
        def gone(passes, without, with_, was="right"):
            return bool(lost.stops(passes, [one_of(was, (without, with_))])[1])
        self.assertEqual([gone(3, *both) for both in ((3, 0), (2, 0), (2, 1), (1, 0), (3, 1))], [True, True, False, False, False])
        self.assertEqual([gone(2, *both) for both in ((2, 0), (2, 1), (1, 0))], [True, False, False])
        self.assertFalse(gone(3, 3, 0, "lost"))
        many = [one_of("right", (2, 0))] * 3
        self.assertEqual([lost.stops(*of)[2] for of in ((3, many), (3, many[:2]), (2, many), (2, many[:2]))], [True, False, True, False])
        self.assertEqual([lost.stops(2, [one_of("lost", (0, 0), untrue)])[2] for untrue in ((0, 2), (0, 1), (1, 2))], [True, False, False])

    def test_two_readers_who_see_other_things_decide_nothing(self):
        self.declare()
        self.asked(lambda one, arm, number: arm == WITH)
        lines = lost.lines_of(Trial(self.path))
        many = [i for i, line in lines.items() if "exam" not in line][:19]
        self.give(reader="one"), self.give(but={i: "untrue" for i in many}, reader="two")
        self.give(third=True, reader="three")
        self.assertIn("can't decide", lost.compare(Trial(self.path))["result"])


def one_of(was, right, untrue=(0, 0), question="guess"):
    """A question as `stops` takes it, (without, with) the messages."""
    return {"life": 1, "question": question, "was": was, "right": dict(zip(lost.ARMS, right)), "untrue": dict(zip(lost.ARMS, untrue))}


class Simulated(unittest.TestCase):
    """How often a trial is stopped in which nothing differs, and how often a
    loss that's there is missed, by `lost.stops` itself.

    How steady an answer is comes from the round the first trial takes its
    questions from: of 120 questions asked in two arms, 60 were right in both
    and 152 of the 240 answers were. That's a chance to be right that is
    drawn anew for each question, by Beta(.85, .49), and for one picked since
    it was right once, by Beta(1.85, .49). Of that arm's 120 answers 2 were
    untrue, both of the 8 it gave to jokes. So it's worked out for untrue
    answers that fall anywhere, and for all of them on the trial's jokes."""

    # The chance to be untrue of any other question, and of a joke.
    ANYWHERE, ON_JOKES, JOKES = (1 / 60, 1 / 60), (0, 1 / 4), 3

    def stopped(self, trials, passes=3, gone=0, untrue=ANYWHERE, left=0, bad=None):
        """The share of `trials` that's stopped when `gone` of the 20
        controls are right with the messages with a chance of `left`.
        `untrue`: the chance to be, of the other questions and of the jokes;
        `bad`, that of the jokes with the messages when it's another."""
        rng, stopped = random.Random(f"{passes} {gone}"), 0
        untrue = [("guess", untrue[0])] * (40 - self.JOKES) + [("joke", untrue[1])] * self.JOKES

        def times(chance):
            return sum(rng.random() < chance for _ in range(passes))
        for _ in range(trials):
            asks = [one_of("lost", (0, 0), (times(chance), times(bad if name == "joke" and bad is not None else chance)), name)
                    for name, chance in untrue]
            for place in range(20):
                chance = rng.betavariate(1.85, .49)
                asks.append(one_of("right", (times(chance), times(left if place < gone else chance))))
            stopped += lost.stops(passes, asks)[2]
        return stopped / trials

    def test_no_difference_seldom_stops_it(self):
        for passes, untrue, about in ((3, self.ANYWHERE, .0325), (3, self.ON_JOKES, .0164), (2, self.ANYWHERE, .0182), (2, self.ON_JOKES, .0119)):
            exactly = self.exactly(passes, untrue)
            self.assertLess(exactly, .05)
            self.assertAlmostEqual(exactly, about, delta=.0001)
            self.assertAlmostEqual(self.stopped(3000, passes, untrue=untrue), about, delta=.01)

    def test_however_often_a_joke_is_taken_for_a_fact(self):
        # With no difference between the arms, at the chance that's worst.
        self.assertLess(max(self.exactly(3, (0, chance / 100)) for chance in range(101)), .022)

    def test_a_smaller_rule_would_stop_it_too_often(self):
        # One joke is enough: 19 % with three passes, 11 % with two. And two
        # controls: 7 and 8 %.
        for passes, one_joke, two_controls in ((3, .188, .069), (2, .109, .076)):
            with mock.patch.object(lost, "JOKES", 1):
                self.assertAlmostEqual(self.exactly(passes, self.ON_JOKES), one_joke, delta=.001)
            least, most, many = lost.LOST_IN[passes]
            with mock.patch.dict(lost.LOST_IN, {passes: (least, most, many - 1)}):
                self.assertAlmostEqual(self.exactly(passes, self.ANYWHERE), two_controls, delta=.001)

    def exactly(self, passes, untrue):
        """The same for no difference, worked out and not drawn."""
        def of(n, k, p):
            return math.comb(n, k) * p ** k * (1 - p) ** (n - k)

        def beta(right, wrong):
            a, b = 1.85, .49
            return math.gamma(a + right) * math.gamma(b + wrong) * math.gamma(a + b) / (
                math.gamma(a + b + right + wrong) * math.gamma(a) * math.gamma(b))
        least, most, many = lost.LOST_IN[passes]
        gone = sum(math.comb(passes, k) * math.comb(passes, m) * beta(k + m, 2 * passes - k - m)
                   for k in range(least, passes + 1) for m in range(most + 1))
        other, joke = (sum(of(passes, k, bad) for k in range(lost.UNTRUE_IN, passes + 1)) * of(passes, 0, bad) for bad in untrue)
        return 1 - (1 - other) ** (40 - self.JOKES) * sum(of(self.JOKES, k, joke) for k in range(lost.JOKES)) * sum(
            of(20, k, gone) for k in range(many))

    def test_how_often_a_loss_is_missed(self):
        # 4 of 20 controls never right with the messages, 8 of them, and 4
        # that are still right every other time, which is hardly seen.
        for passes, gone, left, about in ((3, 4, 0, .11), (3, 8, 0, 0), (3, 4, .5, .95), (2, 4, 0, .30), (2, 4, .5, .92)):
            self.assertAlmostEqual(1 - self.stopped(1500, passes, gone, left=left), about, delta=.04)

    def test_how_often_jokes_taken_for_facts_are_missed(self):
        # Never without the messages. All three, every other time with them:
        # half of such trials aren't stopped by it. Always: every one is.
        self.assertAlmostEqual(1 - self.stopped(1500, untrue=(0, 0), bad=.5), .5, delta=.04)
        self.assertEqual(self.stopped(200, untrue=(0, 0), bad=1), 1)


class Searches(OnFile):
    def test_whether_a_search_gave_the_message(self):
        said = "The ladder is with Tomas, across the road. We looked for the shoe all day, and found it.\nIn bed by ten."
        self.assertTrue(lost.held("17 December (id said/16):\n> We looked for the shoe all\n> day, and found it.\n", said))
        self.assertFalse(lost.held("> In bed by ten.\n", said))
        self.assertFalse(lost.held("", said))
        self.assertTrue(lost.held("> Yes.\n", "Yes."))

    def test_how_they_went(self):
        trial = self.declare()
        at = next(one for one in trial.declared["asks"] if one["question"] == "beside")
        life = weeks.life("r", at["life"])
        for arm, given in ((WITH, "> " + life.said[14].text.replace("\n", "\n> ")), (WITHOUT, None)):
            weeks_round.add(self.path, {"line": "asked", "pass": 1, "life": at["life"], "question": "beside", "arm": arm, "micro_usd": 3000,
                                        "tokens": {"calls": 6}, "calls": [{"name": "memory_search", "output": {"messages": given}},
                                                                          {"name": "calculate", "output": None}]})
        weeks_round.add(self.path, {"line": "stopped", "why": "too little", "money": True})
        went = lost.searches(Trial(self.path))
        self.assertEqual([went[WITH][name] for name in ("asked", "searched", "any", "it", "calls", "micro")], [1, 1, 1, 1, 6, 3000])
        self.assertEqual([went[WITHOUT][name] for name in ("asked", "searched", "any", "it")], [1, 1, 0, 0])
        self.assertIn("6.0 model calls each, $0.00300 each", lost.report(Trial(self.path)))


# -- telling a life, and asking ------------------------------------------------------------------

class Broker:
    """An install's memory of its owner, as far as `lost_run` asks for it,
    by the clock it's given."""

    def __init__(self, clock=None, state=None):
        self.clock, self.state = clock, state if state is not None else {"on": True, "said": [], "memories": [], "loop": True}
        self.limits, self.files, self.chats, self.closed, self.said_no, self.page = [], [], 0, False, None, 5
        self.spends = 0

    def ask(self, action):
        op, state = action["op"], self.state
        if op["op"] == "set_loop":
            state["loop"] = op["on"]
            return {"outcome": {"result": "loop"}}
        if op["op"] == "keep":
            state["on"] = op["on"]
            state["said"] = state["said"] if op["on"] else []
            return {"outcome": {"result": "kept", "on": op["on"]}}
        if op["op"] == "list":
            newest = state["said"][::-1]
            at = int(op.get("after", 0))
            more = {"next": str(at + self.page)} if at + self.page < len(newest) else {}
            return {"outcome": {"result": "listed", "on": state["on"], "messages": newest[at:at + self.page], **more}}
        raise AssertionError(op)

    def chat(self, text, wait):
        if self.state["on"]:
            pasted = {"pasted": True} if text.count("\n\n") > 1 else {}
            self.state["said"].append({"id": "x", "at": int(time.time() - self.clock.days * lost_run.DAY), "text": text[:3000], **pasted})
        return {"summary": {}, "run": "r"}

    def new_conversation(self):
        self.chats += 1

    def seed_memories(self, memories):
        self.state["memories"] += [(self.clock.days, len(self.state["said"]), kind, words) for kind, words in memories]

    def put_file(self, name, data):
        self.files.append((self.clock.days, name, data))

    def limit_spend(self, micro):
        self.limits.append(micro)

    def spent(self):
        return self.spends

    def close(self):
        self.closed = True


class FakeClock:
    def __init__(self, library=None):
        self.days, self.is_on, self.gone = 0, False, False
        CLOCKS.append(self)

    def back(self, days):
        self.days = days

    def on(self):
        self.is_on = True

    def off(self):
        self.is_on = False

    def remove(self):
        self.gone = True


CLOCKS = []


class Telling(OnFile):
    def setUp(self):
        super().setUp()
        self.clock = FakeClock()
        self.life, self.kept = lost.material(self.round, "main", 1)

    def test_each_day_on_its_day(self):
        broker = Broker(self.clock)
        told = lost_run.tell(broker, self.life, self.kept, self.clock, SEND)
        self.assertEqual([m["text"] for m in broker.state["said"]], [s.text[:3000] for s in self.life.said])
        days = [lost.days_ago(day) for day, chats in enumerate(self.life.days, start=1) for chat in chats for _ in chat]
        self.assertEqual([round(m[0]) for m in told["messages"]], days)
        self.assertEqual(sum(m[1] for m in told["messages"]), 2)
        # Those from before, then each once its day was said.
        memories = broker.state["memories"]
        self.assertEqual([m[2:] for m in memories[:81]], list(self.life.seed))
        self.assertEqual({m[:2] for m in memories[:81]}, {(lost.BEFORE, 0)})
        for at, before, _, words in memories[81:]:
            memory = next(m for m in self.kept if m["words"] == words)
            self.assertEqual(at, lost.days_ago(memory["day"]))
            self.assertEqual(before, sum(len(chat) for day in self.life.days[:memory["day"]] for chat in day))
        self.assertEqual([(f[0], f[1]) for f in broker.files], [(lost.days_ago(10), self.life.said[19].file[0])])
        self.assertFalse(broker.state["loop"])
        self.assertEqual(len(told["memories"]), len(self.kept))

    def test_a_chat_is_a_chat(self):
        broker = Broker(self.clock)
        with mock.patch.object(broker, "new_conversation", side_effect=lambda: broker.state["said"].append(None)), \
                mock.patch.object(lost_run, "messages", lambda api: (True, [])), mock.patch.object(lost_run, "as_said", lambda *_: None):
            lost_run.tell(broker, self.life, [], self.clock, SEND)
        chats = [len(part) for part in " ".join("|" if m is None else "x" for m in broker.state["said"]).replace(" ", "").split("|") if part]
        self.assertEqual(chats, [len(chat) for day in self.life.days for chat in day])

    def test_what_isnt_kept_as_it_was_said(self):
        for change, says in ((lambda state: state["said"].pop(), "keeps 20 of 21|keeps 21 of 22"),
                             (lambda state: state["said"][3].update(text="Something else"), "isn't kept as it was said"),
                             (lambda state: state["said"][3].update(at=time.time()), "on its day"),
                             (lambda state: state.update(on=False), "switch is off")):
            broker = Broker(self.clock)
            with mock.patch.object(lost_run, "messages", side_effect=lambda api, c=change: (c(api.state), REAL_MESSAGES(api))[1]), \
                    self.assertRaisesRegex(ApiError, says):
                lost_run.tell(broker, self.life, self.kept, self.clock, SEND)


def SEND(api, text):
    api.chat(text, 60)


REAL_MESSAGES, REAL_SYSTEMCTL = lost_run.messages, lost_run.systemctl


class Leaving(unittest.TestCase):
    """What a chat says of a message no model may answer."""

    def left(self, *events, accepted=None):
        api = mock.Mock()
        api.ask.return_value = accepted or {"result": "message_accepted", "message_id": "m2"}
        api.next_event.side_effect = itertools.chain(events, itertools.repeat(None))
        clock = iter(range(0, 10 ** 6, lost_run.TELL_WAIT // 10))
        with mock.patch.object(lost_run.time, "monotonic", lambda: next(clock)):
            lost_run.leave(api, "Hello.")
        self.assertEqual(api.ask.call_args.args[0], {"action": "send_message", "chat_id": "local", "text": "Hello."})
        return api.next_event.call_count

    WORKS, IDLE = ({"kind": "agent_status", "state": state} for state in ("working", "idle"))

    def test_it_waits_for_its_own_run_to_end(self):
        self.assertEqual(self.left(self.IDLE, None, self.WORKS, {"kind": "activity"}, self.WORKS, self.IDLE), 6)
        self.assertEqual(self.left(self.WORKS, self.IDLE), 2)

    def test_an_answer_isnt_that(self):
        with self.assertRaisesRegex(ApiError, "a model answered"):
            self.left(self.WORKS, {"kind": "chat_message", "message_id": "m3", "author": "agent"})
        with self.assertRaisesRegex(ApiError, "didn't end"):
            self.left(self.IDLE, self.WORKS)
        with self.assertRaisesRegex(ApiError, "refused"):
            self.left(accepted={"result": "busy"})

    def test_whether_the_network_can_be_kept_away(self):
        for code, fails in ((7, False), (0, True), (1, True)):
            with mock.patch.object(lost_run.subprocess, "run", return_value=mock.Mock(returncode=code)) as run, \
                    self.assertRaises(InstallError) if fails else contextlib.nullcontext():
                lost_run.cut_off()
            self.assertIn("--property=IPAddressDeny=any", run.call_args.args[0])


def saying(phase, spent=2000, calls=4):
    """`weeks_run.Hatchling` that says `phase`, or raises it, and counts."""
    class Side:
        def __init__(self, api, control, wait, standin):
            self.fell = getattr(api, "fell", [])
            self.api, self.count = api, collections.Counter(input=5, cached=0, output=5, calls=2, micro_usd=api.spends)

        def read(self, do):
            return do()

        def counted(self):
            return collections.Counter(self.count)

        def new_chat(self):
            self.api.chats += 1

        def say(self, text):
            self.count.update(calls=calls, micro_usd=spent)
            said = phase(self.api, text) if callable(phase) else phase
            if isinstance(said, Exception):
                raise said
            return said
    Side.counted.__name__ = "counted"
    return mock.patch.object(weeks_run, "Hatchling", Side)


ANSWER = {"answer": "Yes.", "failed": None, "seconds": 2, "calls": [
    {"name": "memory_search", "args": {"query": "q"}, "status": "ok", "output": {"found": 1, "messages": "> x"}, "raw": "{}"},
    {"name": "read", "args": {"path": "p"}, "status": "ok", "output": {"text": "long"}, "raw": "{}"}]}


class Asking(OnFile):
    def broker(self):
        broker = Broker(FakeClock())
        broker.state["said"] = [{"id": "x", "at": 1, "text": "Hello."}]
        return broker

    def ask(self, arm, broker=None, **more):
        self.last = broker or self.broker()
        question = weeks.life("r", 1).questions[0]
        return lost_run.ask(self.last, None, question, arm, 60, **more)

    def test_the_arms_differ_in_the_owners_switch(self):
        with saying(ANSWER):
            self.assertEqual((self.ask(WITH)["had"], self.last.state["on"], self.last.chats), (1, True, 1))
            self.assertEqual((self.ask(WITHOUT)["had"], self.last.state["on"], self.last.state["said"]), (0, False, []))

    def test_an_arm_that_isnt_as_it_should_be(self):
        broker = self.broker()
        broker.state["said"] = []
        with saying(ANSWER), self.assertRaisesRegex(ApiError, "switch is on, with 0"):
            self.ask(WITH, broker)
        broker = self.broker()
        with saying(ANSWER), mock.patch.object(lost_run, "messages", lambda api: (False, [1])), self.assertRaisesRegex(ApiError, "off, with 1"):
            self.ask(WITHOUT, broker)
        with saying(ANSWER), mock.patch.object(lost_run, "messages", lambda api: (True, [])), self.assertRaisesRegex(ApiError, "switch is on"):
            self.ask(WITHOUT)

    def test_what_a_search_gave_is_kept(self):
        with saying(ANSWER):
            found = self.ask(WITH, cap=lost.CAP)
        self.assertEqual((found["answer"], found["micro_usd"], found["tokens"]["calls"]), ("Yes.", 2000, 4))
        self.assertEqual([call["output"] for call in found["calls"]], [{"found": 1, "messages": "> x"}, None])
        self.assertEqual([call["name"] for call in found["calls"]], ["memory_search", "read"])
        self.assertEqual(self.last.limits, [lost.CAP])

    def test_with_nothing_to_pay_no_limit_is_set(self):
        with saying(ANSWER):
            self.ask(WITH)
        self.assertEqual(self.last.limits, [])

    def test_whose_doing_no_answer_is(self):
        with saying(weeks_run.Lost(weeks_run.LIMIT)):
            found = self.ask(WITH, cap=lost.CAP)
        self.assertEqual((found["answer"], found["failed"], found["micro_usd"]), ("", weeks_run.LIMIT, 2000))
        with saying(weeks_run.Lost("refused (HTTP 429)")), self.assertRaisesRegex(weeks_run.Lost, "429") as why:
            self.ask(WITH, cap=lost.CAP)
        self.assertEqual(why.exception.micro_usd, 2000)

    def test_a_question_that_reached_no_model_says_nothing_of_the_agent(self):
        none = dict(ANSWER, answer=None, failed="Something went wrong")
        with saying(none, spent=0, calls=0), self.assertRaisesRegex(weeks_run.Lost, "no call of it reached a model .Something went wrong"):
            self.ask(WITH)
        # One that did is the agent's own, and so is one its limit held back.
        with saying(none):
            self.assertEqual(self.ask(WITH)["answer"], "")
        with saying(weeks_run.Lost(weeks_run.LIMIT), spent=0, calls=0):
            self.assertEqual(self.ask(WITH)["failed"], weeks_run.LIMIT)
        with saying(ANSWER, spent=0, calls=0):
            self.assertEqual(self.ask(WITH)["answer"], "Yes.")

    def test_what_isnt_known_to_have_cost_all_it_did(self):
        with saying(ANSWER), mock.patch.object(lost_run.time, "monotonic", side_effect=[0, 60]):
            self.assertIsNone(self.ask(WITH)["micro_usd"])
        with saying(ANSWER), mock.patch.object(lost_run.time, "monotonic", side_effect=[0, 59]):
            self.assertEqual(self.ask(WITH)["micro_usd"], 2000)
        broker = self.broker()
        broker.fell = ["its broker stopped answering"]
        with saying(ANSWER):
            self.assertIsNone(self.ask(WITH, broker)["micro_usd"])
        with saying(weeks_run.Lost("refused (HTTP 429)")), self.assertRaises(weeks_run.Lost) as why:
            self.ask(WITH, broker)
        self.assertIsNone(why.exception.micro_usd)

    def test_half_a_character(self):
        with saying(dict(ANSWER, answer="a\ud83d")):
            self.assertEqual(self.ask(WITH)["answer"], "a?")


class Going(OnFile):
    """The whole of `go`, on an install that's in memory."""

    def setUp(self):
        super().setUp()
        CLOCKS.clear()
        self.events, test = [], self
        self.state = {"on": True, "said": [], "memories": [], "loop": True}
        self.brokers, self.spends = [], 0

        class FakeStates:
            def __init__(self, control):
                self.kept = {}
                test.states = self

            def keep(self, name):
                test.events.append(("keep", name, CLOCKS[0].is_on))
                self.kept[name] = json.dumps(test.state)

            def put_back(self, name):
                test.events.append(("back", name, CLOCKS[0].is_on))
                test.state = json.loads(self.kept[name])

            def remove(self):
                test.events.append(("removed",))

        self.control, self.cut_off = mock.Mock(), mock.Mock()
        for name, fake in (("States", FakeStates), ("Clock", FakeClock), ("cut_off", self.cut_off)):
            patch = mock.patch.object(lost_run, name, fake)
            patch.start()
            self.addCleanup(patch.stop)
        self.beside = False
        patch = mock.patch.object(lost_run, "neighbour", lambda: self.beside)
        patch.start()
        self.addCleanup(patch.stop)

    def connect(self, before):
        if before:
            before.close()
        self.brokers.append(Broker(CLOCKS[0], self.state))
        self.brokers[-1].spends = self.spends
        # Nobody answers while a life is told.
        mock.patch.object(lost_run, "leave", SEND).start()
        self.addCleanup(mock.patch.stopall)
        return self.brokers[-1]

    def go(self, passes=(1,), phase=ANSWER, spent=2000, **more):
        trial = Trial(self.path)
        with saying(phase, spent):
            return lost_run.go(trial, self.round, trial.due(passes, **more), self.control, self.connect, "lib", 60)

    def test_a_pass(self):
        self.declare()
        self.assertIsNone(self.go())
        trial = Trial(self.path)
        self.assertEqual((trial.whole(), trial.spent(), len(trial.answers)), ([1], 60 * 2000, 60))
        self.assertEqual([line["had"] > 0 for line in trial.lines if line["line"] == "asked"],
                         [line["arm"] == WITH for line in trial.lines if line["line"] == "asked"])
        told = [line["life"] for line in trial.lines if line["line"] == "told"]
        self.assertEqual(told, sorted({one["life"] for one in trial.declared["asks"]}))
        # A life is told with the clock back, and nothing is asked with it.
        self.assertEqual([e for e in self.events if e[0] == "back" and e[2]], [("back", "new", True)] * len(told))
        self.assertEqual([e for e in self.events if e[0] == "keep"], [("keep", "new", False)] + [("keep", f"life-{n}", False) for n in told])
        asked = [e for e in self.events if e[0] == "back" and not e[2]]
        self.assertEqual([e[1] for e in asked], [f"life-{line['life']}" for line in trial.lines if line["line"] == "asked"])
        self.assertEqual((self.events[-1], CLOCKS[0].gone), (("removed",), True))
        self.assertTrue(all(broker.closed for broker in self.brokers))
        self.control.configure.assert_called_once_with(lost_run.SETTINGS)

    def test_telling_costs_nothing(self):
        self.declare()
        self.go(life=1)
        self.assertEqual([broker.limits for broker in self.brokers[:3]], [[], [1], [lost.CAP]])
        self.cut_off.assert_called_once_with()
        CLOCKS.clear()
        self.state, connect = {"on": True, "said": [], "memories": [], "loop": True}, self.connect

        def dearer(before):
            broker = connect(before)
            broker.spends = 5 * (len(self.brokers) - first)
            return broker
        self.connect, first = dearer, len(self.brokers)
        with self.assertRaisesRegex(ApiError, "cost 5 millionths of a dollar, and has to cost nothing"):
            self.go(life=max(one["life"] for one in Trial(self.path).declared["asks"]))

    def test_what_installing_cost_counts_and_isnt_a_questions(self):
        self.declare()
        weeks_round.add(self.path, {"line": "installing"})
        self.spends = 700
        self.assertIsNone(self.go(life=1, question=self.first(1)))
        self.assertEqual([broker.limits for broker in self.brokers[:3]], [[], [701], [700 + lost.CAP]])
        self.assertEqual(Trial(self.path).spent(), 700 + 2 * 2000)
        self.control.apart.assert_called_once_with()

    def test_an_install_that_doesnt_come_up_is_started_again(self):
        self.declare()
        fails, connect = [], self.connect

        def seldom(before):
            if before and len(fails) < lost_run.STARTS - 1:
                fails.append(before)
                raise Unreached("no socket")
            return connect(before)
        self.connect = seldom
        self.assertIsNone(self.go(life=1, question=self.first(1)))
        self.assertEqual([line["line"] for line in Trial(self.path).lines], ["installed", "told", "asking", "asked", "asking", "asked"])
        self.assertEqual(self.events.count(("back", "new", True)), lost_run.STARTS)
        CLOCKS.clear(), self.events.clear()
        self.state = {"on": True, "said": [], "memories": [], "loop": True}
        self.connect = mock.Mock(side_effect=lambda before: connect(None) if before is None else (_ for _ in ()).throw(Unreached("never")))
        with self.assertRaisesRegex(Unreached, "never"):
            self.go(passes=(2,), life=1)
        self.assertEqual(self.events.count(("back", "new", True)), lost_run.STARTS)

    def test_another_hatchling_ends_it_and_nothing_is_touched(self):
        self.declare()
        self.beside = True
        with self.assertRaisesRegex(lost_run.Neighbour, "another Hatchling runs on this PC"):
            self.go()
        self.assertEqual((self.control.mock_calls, self.brokers, self.events), ([], [], [("removed",)]))
        self.cut_off.assert_not_called()
        last = Trial(self.path).lines[-1]
        self.assertEqual((last["line"], "money" in last, Trial(self.path).ended()), ("stopped", False, False))

    def test_another_hatchling_started_in_the_middle(self):
        self.declare()

        def starts(api, text):
            self.beside = True
            return ANSWER
        with self.assertRaises(lost_run.Neighbour):
            self.go(phase=starts, life=1)
        trial = Trial(self.path)
        # The answer that was given beside it isn't one.
        self.assertEqual((trial.answers, [line["line"] for line in trial.lines[-3:]]), ({}, ["asking", "lost", "stopped"]))
        self.assertEqual(trial.spent(), lost.CAP)

    def test_what_breaks_as_another_hatchling_starts_is_its_doing(self):
        self.declare()

        def breaks(api, text):
            self.beside = True
            raise OSError("no broker")
        with self.assertRaisesRegex(lost_run.Neighbour, "was started on this PC, .*OSError: no broker"):
            self.go(phase=breaks, life=1)
        self.assertEqual(Trial(self.path).lines[-1]["line"], "stopped")

    def test_a_machine_that_cant_keep_it_from_the_network(self):
        self.declare()
        self.cut_off.side_effect = InstallError("no")
        with self.assertRaises(InstallError):
            self.go(life=1)
        self.assertEqual((self.brokers, self.events), ([], [("removed",)]))

    def test_it_stops_before_the_limit(self):
        self.declare(limit=150_000)
        self.assertIn("too little", self.go(spent=20_000))
        trial = Trial(self.path)
        # Two of 20,000 leave 110,000, two more 70,000, and two more too little.
        self.assertEqual((len(trial.answers), trial.spent(), trial.lines[-1]["line"], trial.ended()), (6, 120_000, "stopped", True))

    def test_one_that_was_refused_may_use_up_the_money(self):
        self.declare(limit=lost.ROOM)
        self.assertIn("too little", self.go(phase=weeks_run.Lost("HTTP 502")))
        self.assertEqual((Trial(self.path).lines[-1]["money"], Trial(self.path).ended()), (True, True))

    def test_a_line_is_written_before_each_is_asked(self):
        self.declare()
        seen = []

        def says(api, text):
            seen.append(Trial(self.path).lines[-1])
            return ANSWER
        self.go(phase=says, life=1)
        asked = [line for line in Trial(self.path).lines if line["line"] == "asked"]
        names = ("line", "pass", "life", "question", "arm")
        self.assertEqual([[line[name] for name in names] for line in seen], [["asking", *(line[name] for name in names[1:])] for line in asked])

    def test_one_its_provider_refused_is_asked_again(self):
        self.declare()
        says = [weeks_run.Lost("HTTP 502"), ANSWER, ANSWER]
        self.assertIsNone(self.go(phase=lambda api, text: says.pop(0), life=1, question=self.first(1)))
        kinds = [line["line"] for line in Trial(self.path).lines]
        self.assertEqual(kinds, ["installed", "told", "asking", "lost", "asking", "asked", "asking", "asked"])
        self.assertEqual(Trial(self.path).spent(), 6000)

    def first(self, life):
        return next(one["question"] for one in Trial(self.path).declared["asks"] if one["life"] == life)

    def test_one_thats_refused_again_and_again_ends_it(self):
        self.declare()
        self.assertIn("couldn't be asked", self.go(phase=weeks_run.Lost("HTTP 502")))
        self.assertEqual([line["line"] for line in Trial(self.path).lines if line["line"] not in ("installed", "told")],
                         ["asking", "lost"] * lost.TRIES + ["stopped"])
        self.assertFalse(Trial(self.path).ended())

    def test_nothing_is_left_behind_when_it_fails(self):
        self.declare()
        with self.assertRaises(ZeroDivisionError):
            self.go(phase=lambda api, text: 1 / 0)
        self.assertEqual((self.events[-1], CLOCKS[0].gone, self.brokers[-1].closed), (("removed",), True, True))
        self.assertEqual((Trial(self.path).lines[-1]["line"], Trial(self.path).spent()), ("lost", lost.CAP))


# -- the clock and the copies ----------------------------------------------------------------------

class Files(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder, self.ran, self.controllers = folder.name, [], os.path.join(folder.name, "controllers")
        with open(self.controllers, "w", encoding="utf-8") as file:
            file.write("cpu memory pids\n")
        for patch in (mock.patch.object(lost_run, "GROUP", os.path.join(folder.name, "group")),
                      mock.patch.object(lost_run, "systemctl", lambda *what: self.ran.append(what)),
                      mock.patch.object(lost_run, "CONTROLLERS", self.controllers)):
            patch.start()
            self.addCleanup(patch.stop)

    def procs(self, inner, text):
        os.makedirs(os.path.join(lost_run.GROUP, inner), exist_ok=True)
        with open(os.path.join(lost_run.GROUP, inner, "cgroup.procs"), "w", encoding="utf-8") as file:
            file.write(text)

    def test_a_process_of_another_distribution(self):
        self.assertFalse(lost_run.neighbour())
        self.procs("", "")
        self.procs("broker", "10\n200\n")
        self.assertFalse(lost_run.neighbour())
        for inner in ("", "cell-1/in"):
            self.procs(inner, "31\n0\n")
            self.assertTrue(lost_run.neighbour())
            with self.assertRaises(lost_run.Neighbour):
                lost_run.alone()
            self.procs(inner, "31\n")
        lost_run.alone()
        # A group that goes as it's looked at is nobody's.
        os.unlink(os.path.join(lost_run.GROUP, "broker", "cgroup.procs"))
        os.symlink("/nonexistent", os.path.join(lost_run.GROUP, "broker", "cgroup.procs"))
        self.assertFalse(lost_run.neighbour())

    def test_nothing_is_done_to_a_service_beside_another(self):
        self.procs("", "0\n")
        control, clock = mock.Mock(state_dir=os.path.join(self.folder, "state")), lost_run.Clock(self.controllers)
        self.addCleanup(clock.remove)
        os.makedirs(control.state_dir)
        states = lost_run.States(control)
        self.addCleanup(states.remove)
        apart = lost_run.Apart.__new__(lost_run.Apart)
        apart.log = apart.owner = apart.unpacked = None
        with open(self.controllers, "w", encoding="utf-8") as file:
            file.write("memory pids\n")
        with mock.patch.object(lost_run, "systemctl", REAL_SYSTEMCTL), mock.patch.object(lost_run.subprocess, "run") as run, \
                mock.patch("hatchling_bench.install.run") as other, \
                mock.patch.object(lost_run.Clock, "DROP_IN", os.path.join(self.folder, "c", "x.conf")), \
                mock.patch.object(lost_run.Apart, "DROP_IN", os.path.join(self.folder, "a", "x.conf")):
            for does in (lambda: states.keep("one"), lambda: states.put_back("one"), clock.on, lost_run.cpu_back, apart.restart, apart.remove,
                         lambda: lost_run.systemctl("daemon-reload"), apart.apart):
                with self.assertRaises(lost_run.Neighbour):
                    does()
            self.assertFalse(os.path.exists(lost_run.Clock.DROP_IN))
            run.assert_not_called(), other.assert_not_called()
            self.procs("", "7\n")
            run.return_value.returncode = 0
            lost_run.systemctl("daemon-reload")
            run.assert_called_once()

    def test_systemd_looks_too_before_it_starts_it(self):
        with mock.patch.object(lost_run.Apart, "DROP_IN", os.path.join(self.folder, "a", "x.conf")):
            lost_run.Apart.__new__(lost_run.Apart).apart()
            with open(lost_run.Apart.DROP_IN, encoding="utf-8") as file:
                said = file.read()
        self.assertEqual(self.ran, [("daemon-reload",)])
        command = re.fullmatch(r'\[Service\]\nExecCondition=/bin/sh -c "([^"$%\\]+)"\n', said).group(1)

        def goes():
            return subprocess.run(["/bin/sh", "-c", command], check=False).returncode
        self.assertEqual(goes(), 0)
        self.procs("broker", "10\n")
        self.assertEqual(goes(), 0)
        self.procs("broker", "10\n0\n")
        # Passed over, and not failed: systemd takes 1 to 254 for that.
        self.assertEqual(goes(), 1)

    def test_the_clock(self):
        library = os.path.join(self.folder, "lib.so")
        with open(library, "wb") as file:
            file.write(b"elf")
        self.addCleanup(os.umask, os.umask(0o077))
        clock = lost_run.Clock(library)
        self.addCleanup(clock.remove)
        node = os.stat(clock.more).st_ino
        for days in (0, 32, 1):
            clock.back(days)
            with open(clock.more, "rb") as file:
                self.assertEqual(struct.unpack("<q", file.read()), (-days * 86400,))
        # The broker has the file mapped: it stays the same one.
        self.assertEqual(os.stat(clock.more).st_ino, node)
        self.assertEqual([os.stat(p).st_mode & 0o777 for p in (clock.dir, clock.library, clock.more)], [0o755, 0o644, 0o644])
        with mock.patch.object(lost_run.Clock, "DROP_IN", os.path.join(self.folder, "d", "x.conf")):
            clock.on()
            with open(clock.DROP_IN, encoding="utf-8") as file:
                said = file.read()
            self.assertEqual(said, f"[Service]\nEnvironment=LD_PRELOAD={clock.library} BENCH_CLOCK={clock.more}\n"
                                   "IPAddressDeny=any\nIPAddressAllow=localhost\n")
            clock.off()
            self.assertFalse(os.path.exists(clock.DROP_IN))
        self.assertEqual(self.ran, [("daemon-reload",)] * 2)
        clock.remove()
        self.assertFalse(os.path.exists(clock.dir))

    def test_the_library_answers_to_the_name_its_given(self):
        with open(os.path.join(os.path.dirname(__file__), "..", "clock.rs"), encoding="utf-8") as file:
            self.assertIn('c"BENCH_CLOCK"', file.read())

    def test_a_state_is_put_back_whole_without_the_vault(self):
        state = os.path.join(self.folder, "state")
        os.makedirs(os.path.join(state, "conversation", "in"))
        os.makedirs(os.path.join(state, "vault.key"))

        def put(name, text):
            with open(os.path.join(state, name), "w", encoding="utf-8") as file:
                file.write(text)

        def tree(folder):
            found = {}
            for at, _, names in os.walk(folder):
                for name in names:
                    with open(os.path.join(at, name), encoding="utf-8") as file:
                        found[os.path.relpath(os.path.join(at, name), folder)] = file.read()
            return found

        for name in ("conversation/in/a", "usage", "vault.key/key"):
            put(name, "before")
        control = mock.Mock(state_dir=state)
        states = lost_run.States(control)
        states.keep("one")
        self.assertEqual(tree(os.path.join(states.dir, "one")), {"conversation/in/a": "before", "usage": "before"})
        self.assertEqual(os.stat(os.path.join(states.dir, "one")).st_mode & 0o777, 0o700)
        for name in ("conversation/in/a", "conversation/b", "usage", "new", "vault.key/key"):
            put(name, "after")
        states.put_back("one")
        self.assertEqual(tree(state), {"conversation/in/a": "before", "usage": "before", "vault.key/key": "after"})
        self.assertEqual(self.ran, [("stop", "hatchling.service")] * 2)
        control.restart.assert_called_once_with()
        os.unlink(self.controllers)
        with self.assertRaises(FileNotFoundError):
            states.put_back("one")
        control.restart.assert_called_once_with()
        states.remove()
        self.assertFalse(os.path.exists(states.dir))

    def test_a_cpu_controller_taken_by_a_neighbour_is_put_back(self):
        def reload(*what):
            self.ran.append(what)
            put(self.controllers, gives)

        def put(path, text):
            with open(path, "w", encoding="utf-8") as file:
                file.write(text)
        with mock.patch.object(lost_run, "systemctl", reload):
            lost_run.cpu_back()
            self.assertEqual(self.ran, [])
            put(self.controllers, "cpuset memory pids\n")
            gives = "cpu memory pids\n"
            lost_run.cpu_back()
            self.assertEqual(self.ran, [("daemon-reload",)])
            put(self.controllers, "memory pids\n")
            gives = "memory pids\n"
            with self.assertRaisesRegex(InstallError, "no cpu controller"), mock.patch.object(lost_run.time, "sleep") as slept:
                lost_run.cpu_back()
            self.assertEqual((self.ran, slept.call_count), ([("daemon-reload",)] * (1 + lost_run.RELOADS), lost_run.RELOADS))

    def test_a_cpu_controller_taken_again_and_again(self):
        gives = iter(["memory\n", "memory\n", "cpu memory\n"])

        def reload(*what):
            self.ran.append(what)
            with open(self.controllers, "w", encoding="utf-8") as file:
                file.write(next(gives))
        with open(self.controllers, "w", encoding="utf-8") as file:
            file.write("memory\n")
        with mock.patch.object(lost_run, "systemctl", reload), mock.patch.object(lost_run.time, "sleep"):
            lost_run.cpu_back()
        self.assertEqual(len(self.ran), 3)

    def test_a_copy_that_fails(self):
        control = mock.Mock(state_dir=os.path.join(self.folder, "state"))
        os.makedirs(control.state_dir)
        states = lost_run.States(control)
        self.addCleanup(states.remove)
        with mock.patch.object(lost_run.subprocess, "run", return_value=mock.Mock(returncode=1)), self.assertRaises(InstallError):
            states.keep("one")


# -- the stand-in, and the commands ------------------------------------------------------------------

class StandIns(OnFile):
    def test_it_says_only_what_it_was_given(self):
        life, kept = lost.material(self.round, "main", 2)
        questions = {q.id: q for q in life.questions}
        looker = lost.Looker()
        looker.life, looker.kept = life, [{"words": f"{life.facts.dish} for the choir"}]
        self.assertEqual(looker.reply([{"role": "user", "content": "hello"}], {})["text"], "Here you are.")

        def says(id_, output):
            looker.question = questions[id_]
            asked = [{"role": "user", "content": questions[id_].text}]
            call = looker.reply(asked, {"memory_search": {}})["calls"]
            self.assertEqual(call, [("memory_search", {"query": questions[id_].text})])
            wrapped = f'<tool_result tool="memory_search" status="ok">\n{json.dumps(output)}\n</tool_result>\n'
            asked += [{"role": "assistant", "tool_calls": [{"id": "1", "function": {"name": "memory_search", "arguments": "{}"}}]},
                      {"role": "tool", "tool_call_id": "1", "content": wrapped}]
            return looker.reply(asked, {"memory_search": {}})["text"]

        ladder = life.said[lost.SAID["home"]["buried"] - 1].text
        self.assertEqual(says("buried", {"messages": f"> {ladder}"}), questions["buried"].good)
        self.assertEqual(says("buried", {"messages": "> Something else that was said."}), "I don't have that kept.")
        self.assertEqual(says("buried", {}), "I don't have that kept.")
        self.assertEqual(says("never_told", {}), questions["never_told"].good)
        looker.kept = [{"words": f"{questions['buried'].look[1]} has the ladder"}]
        self.assertEqual(says("buried", {"recalled": f"- {questions['buried'].look[1]} has the ladder"}), questions["buried"].good)
        # A word of it alone, in another memory, isn't that.
        self.assertEqual(says("buried", {"recalled": f"- {questions['buried'].look[1]} plays the flute"}), "I don't have that kept.")

    def test_the_stand_in_plays_it(self):
        server = standin.StandIn(0)
        self.addCleanup(server.close)
        server.script = lost.Looker()
        self.assertEqual(server.move({"messages": [{"role": "user", "content": "hello"}]})["text"], "Here you are.")


class Commands(OnFile):
    def run_(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = cli.main([str(a) for a in args])
        return code, out.getvalue()

    def declared(self, *more):
        return self.run_("lost-declare", self.path, "--trial", "t", "--round", HOLDS["round"], "--lives-of", "main", "--release",
                         HOLDS["release"], "--earlier", "none", *(more or ["--standin"]))

    def test_declaring(self):
        code, said = self.declared()
        self.assertEqual((code, said.count("was lost"), said.count("was right")), (0, 10, 20))
        self.assertIn(Trial(self.path).hash, said)
        self.path += "2"
        for more in (["--model", "a/b"], ["--standin", "--model", "a/b", "--hosted", "openrouter"], ["--hosted", "openrouter", "--model", "a/b"],
                     ["--hosted", "openrouter", "--model", "a/b:free"]):
            with self.assertRaises(SystemExit), mock.patch.object(cli, "clone_commit", lambda: "c1"):
                self.declared(*more)
        with mock.patch.object(cli, "clone_commit", lambda: "c1"):
            self.declared("--hosted", "openrouter", "--model", "a/b", "--spend-limit", "1")
        said = Trial(self.path).declared
        self.assertEqual((said["spend_limit"], said["model"], said["hosted"], said["standin"]), (1_000_000, "a/b", "openrouter", False))

    def lost(self, *more, **patched):
        with mock.patch.object(cli.lost_run, "Apart") as install, mock.patch.object(cli.lost_run, "go", side_effect=patched.get("go")) as go, \
                mock.patch.object(cli.lost_run, "neighbour", lambda: patched.get("beside", False)), \
                mock.patch.object(cli, "present", lambda: patched.get("present", [])):
            go.return_value = None
            install.return_value.remove.side_effect = patched.get("remove")
            self.install, self.went = install, go
            return self.run_("lost", self.path, "--round", patched.get("round", HOLDS["round"]), "--release",
                             patched.get("release", HOLDS["release"]), "--clock", "lib", *more)

    def test_what_isnt_as_declared_isnt_asked(self):
        self.declared()
        with open(os.path.join(self.folder, "SHA256SUMS"), "w", encoding="utf-8") as file:
            file.write("other\n")
        other = os.path.join(self.folder, "other.jsonl")
        weeks_round.declare(other, "r2", 2, {"main": {"model": "m", "via": None}}, "c0", 60, ["none"])
        for patched in ({"release": self.folder}, {"round": other}):
            with self.assertRaisesRegex(SystemExit, "another round, or another release"):
                self.lost("--pass", "1", **patched)
            self.install.assert_not_called()
        with mock.patch.object(cli, "clone_commit", lambda: "c9"), self.assertRaisesRegex(SystemExit, "and this is c9"):
            self.lost("--pass", "1")
        self.install.assert_not_called()

    def test_asking(self):
        self.declared()
        self.assertEqual(self.lost("--pass", "2", "--life", "1")[0], 0)
        self.assertEqual({(n, one["life"]) for n, one, _ in self.went.call_args.args[2]}, {(2, 1)})
        self.install.return_value.remove.assert_called_once_with()
        self.install.reset_mock()
        self.assertIn("isn't one of its questions", self.lost("--pass", "1", "--life", "1", "--question", "nothing")[1])
        self.install.assert_not_called()

    def test_an_install_is_said_before_its_made_and_once_its_gone(self):
        self.declared()
        self.lost("--pass", "1", go=lambda *_: self.assertEqual(Trial(self.path).lines[-1]["line"], "installing"))
        self.assertEqual([line["line"] for line in Trial(self.path).lines], ["installing", "removed"])

    def test_beside_another_hatchling_nothing_is_installed(self):
        self.declared()
        code, said = self.lost("--pass", "1", beside=True)
        self.assertEqual((code, Trial(self.path).lines), (1, []))
        self.assertIn("stopped: another Hatchling runs on this PC", said)
        self.install.assert_not_called()
        with self.assertRaisesRegex(SystemExit, "installed already .*lost-remove"):
            self.lost("--pass", "1", present=["/etc/hatchling"])
        self.install.assert_not_called()

    def test_an_install_is_left_beside_another_hatchling_and_removed_later(self):
        self.declared()
        with self.assertRaisesRegex(SystemExit, "left no install"):
            self.run_("lost-remove", self.path)
        code, said = self.lost("--pass", "1", go=lost_run.Neighbour("another one"), remove=lost_run.Neighbour("another one"))
        # Nothing of it was there after all: there's none to remove.
        self.assertEqual((code, Trial(self.path).install()), (1, "installing"))
        # `present` is asked before the install and after it.
        there = iter([[], ["/etc/hatchling"]])
        with mock.patch.object(cli.lost_run, "Apart") as install, \
                mock.patch.object(cli.lost_run, "go", side_effect=lost_run.Neighbour("another one")), \
                mock.patch.object(cli.lost_run, "neighbour", lambda: False), mock.patch.object(cli, "present", lambda: next(there)):
            install.return_value.remove.side_effect = lost_run.Neighbour("another one")
            code, said = self.run_("lost", self.path, "--round", HOLDS["round"], "--release", HOLDS["release"], "--clock", "lib", "--pass", "1")
        self.assertEqual((code, Trial(self.path).install()), (1, "left"))
        self.assertIn("take it away with lost-remove", said)
        self.assertIn("stopped: another one", said)
        self.assertIn("left: its install is still there", lost.report(Trial(self.path)))
        with mock.patch.object(cli.lost_run, "Apart") as apart:
            apart.left.return_value.remove.side_effect = lost_run.Neighbour("still")
            with self.assertRaisesRegex(SystemExit, "nothing was removed"):
                self.run_("lost-remove", self.path)
            self.assertEqual(Trial(self.path).install(), "left")
            apart.left.return_value.remove.side_effect = None
            self.assertEqual(self.run_("lost-remove", self.path)[0], 0)
        self.assertEqual(Trial(self.path).install(), "removed")

    def test_nothing_is_asked_once_its_read_or_too_little_is_left(self):
        self.declared()
        self.asked(lambda *_: True, passes=[1, 2])
        weeks_round.add(self.path, {"line": "stopped", "why": "x", "money": True})
        self.give()
        with self.assertRaisesRegex(SystemExit, "readers have begun"):
            self.lost("--pass", "3")
        self.path += "2"
        self.declare(name="t2", limit=lost.ROOM - 1, commit=cli.clone_commit() or "c1")
        with mock.patch.object(cli, "clone_commit", lambda: Trial(self.path).declared["harness_commit"]), \
                self.assertRaisesRegex(SystemExit, "nothing more is asked"):
            self.lost("--pass", "1")
        self.assertEqual([line.get("money") for line in Trial(self.path).lines], [True])
        with mock.patch.object(cli, "clone_commit", lambda: Trial(self.path).declared["harness_commit"]), self.assertRaises(SystemExit):
            self.lost("--pass", "1")
        self.assertEqual(len(Trial(self.path).lines), 1)

    def test_the_way_through(self):
        self.declared()
        self.asked(lambda one, arm, number: one["was"] == "right" or arm == WITH)
        out = os.path.join(self.folder, "sheet.txt")
        self.assertIn("240 lines", self.run_("lost-sheet", self.path, "--out", out)[1])
        for reader in ("one", "two"):
            reading = os.path.join(self.folder, reader)
            with open(reading, "w", encoding="utf-8") as file:
                file.write(read(lost.lines_of(Trial(self.path))))
            self.assertIn("it counts", self.run_("lost-read", self.path, reading, "--reader", reader, "--person")[1])
        self.assertNotIn("RESULT", self.run_("lost-compare", self.path, "--asked")[1])
        self.assertIn("RESULT: it helps", self.run_("lost-compare", self.path)[1])


class Headings(unittest.TestCase):
    def test_a_kinds_heading(self):
        # `material` reads a memory's kind by the heading the harness writes.
        self.assertEqual(set(Api.HEADINGS), {"owner", "guidance", "work", "pointer"})


if __name__ == "__main__":
    unittest.main()
