"""Lost facts, a chosen list: what a list has to be, what's asked for it,
what it may cost, and its rule. What it shares with a trial that picks its
own questions is tried in `test_lost`, whose round and install these take.

    python3 -m unittest discover -s bench/tests -p test_lost_list.py
"""
import contextlib
import copy
import io
import json
import math
import os
import random
import sys
from unittest import mock
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import test_lost as base  # noqa: E402
from hatchling_bench import __main__ as cli  # noqa: E402
from hatchling_bench import lost, lost_list, weeks_round  # noqa: E402
from hatchling_bench.lost import WITH, WITHOUT  # noqa: E402
from hatchling_bench.lost_list import Listed  # noqa: E402
from hatchling_bench.weeks_round import NotARound  # noqa: E402

LIST = {"note": "Only whether one fault is gone.", "arms": [WITH], "groups": [
    {"name": "agreed", "passes": 5, "asks": [[1, "agreed"], [2, "agreed"], [5, "agreed"], [8, "agreed"]], "right": 18, "untrue": 2},
    {"name": "guards", "passes": 3, "asks": [[5, "ended"], [6, "counted"], [3, "beside"]], "each": 2}]}
EVERY = range(1, 6)

setUpModule, tearDownModule = base.setUpModule, base.tearDownModule


def but(**more):
    return copy.deepcopy(LIST) | more


def group(place, **more):
    said = copy.deepcopy(LIST)
    said["groups"][place] = {name: value for name, value in (said["groups"][place] | more).items() if value is not None}
    return said


class OnFile(base.OnFile):
    def setUp(self):
        super().setUp()
        if not self.own_print:
            patch = mock.patch.object(lost_list, "fingerprint", lambda: "print")
            patch.start()
            self.addCleanup(patch.stop)

    def declare(self, said=LIST, limit=139_000, **more):
        given = dict(name="again", round_=self.round, arm="main", said=said, release=base.HOLDS["release"], model="a/b", hosted="openrouter",
                     limit=limit, commit="c1", wait=60, earlier=["none"]) | more
        lost_list.declare(self.path, **given)
        return Listed(self.path)

    def asked(self, says=lambda *_: True, passes=EVERY, micro=1000):
        with mock.patch.object(base, "Trial", Listed):
            super().asked(says, passes, micro)

    def give(self, third=False, but=(), reader="one"):
        with mock.patch.object(base, "Trial", lost_list.Readable):
            return super().give(third, but, reader)

    def compared(self, says=lambda *_: True):
        self.asked(says)
        self.give(reader="one"), self.give(reader="two")
        return lost_list.compare(Listed(self.path))


class Chosen(OnFile):
    def test_what_goes_into_the_declaration(self):
        said = self.declare().declared
        self.assertEqual(said["list"], LIST)
        self.assertEqual([(one["life"], one["question"], one["passes"], one["group"]) for one in said["asks"]],
                         [(n, "agreed", 5, "agreed") for n in (1, 2, 5, 8)] + [(5, "ended", 3, "guards"), (6, "counted", 3, "guards"),
                                                                              (3, "beside", 3, "guards")])
        self.assertEqual((said["spend_limit"], said["numbers"]["cap"], said["numbers"]["room"]), (139_000, "12000", "17000"))

    def test_a_list_with_a_slip_is_refused(self):
        for said, why in (
                (but(more=1), "nothing else"), (but(note=" "), "note"), (but(note=None), "note"), ([], "nothing else"),
                (but(arms=[]), "arms"), (but(arms=[WITHOUT]), "arms"), (but(arms=[WITH, WITHOUT]), "arms"), (but(groups=[]), "has groups"),
                (but(groups=["x"]), "a group has"), (group(0, rigth=3), "a group has"), (group(0, passes=None), "a group has"),
                (group(0, passes=0), "1 to 9"), (group(0, passes=10), "1 to 9"), (group(0, passes=True), "1 to 9"), (group(0, asks=[]), "1 to 9"),
                (group(0, asks=[[9, "agreed"]]), "no life"), (group(0, asks=[[1, "times"]]), "no life"), (group(0, asks=[[1]]), "no life"),
                (group(0, asks=["ab"]), "no life"), (group(1, asks=[[1, "agreed"]]), "there twice"), (group(1, name="agreed"), "name of its own"),
                (group(1, name=" "), "name of its own"), (group(1, each=None), "no rule"), (group(0, right=None), "no rule"),
                (group(0, right=21), "right can't be 21"), (group(0, right=0), "can't be 0"), (group(0, right="18"), "can't be '18'"),
                (group(1, each=4), "each can't be 4"), (group(0, untrue=6), "untrue can't be 6")):
            with self.subTest(why=why, said=said), self.assertRaisesRegex(NotARound, why):
                self.declare(said)
            self.assertFalse(os.path.exists(self.path))
        self.assertEqual(self.declare(group(0, right=20, untrue=5)).passes, 5)

    def test_it_names_every_trial_before_it_with_its_hash(self):
        first = os.path.join(self.folder, "first.jsonl")
        lost.declare(first, "first", self.round, "main", base.HOLDS["release"], "a/b", "openrouter", 1000, "c1", 60, ["none"])
        then = lost.Trial(first).hash
        weeks_round.add(first, {"line": "stopped", "why": "x"})
        last = lost.Trial(first).last[1]
        for earlier in (["none"], ["first"], ["first=" + "0" * 64], [f"other={last}"], [f"first={last}", f"other={last}"],
                        [f"first={last}", f"first={last}"], ["none", f"first={last}"]):
            with self.subTest(earlier=earlier), self.assertRaises(NotARound):
                self.declare(earlier=earlier)
        with self.assertRaisesRegex(NotARound, "name of its own"):
            self.declare(name="first", earlier=[f"first={last}"])
        self.assertEqual(self.declare(earlier=[f"first={last}"]).declared["earlier"], [{"trial": "first", "hash": last, "line": 2, "of": 2}])
        self.assertIn(f"first (line 2 of 2, {last})", lost_list.report(Listed(self.path)))
        # What was added to it since doesn't make its hash another's.
        self.path += "2"
        again = Listed(self.path[:-1])
        said = self.declare(name="third", earlier=[f"first={then}", f"again={again.hash}"]).declared["earlier"]
        self.assertEqual([(one["trial"], one["line"], one["of"]) for one in said], [("first", 1, 2), ("again", 1, 1)])
        # And a trial that picks its own questions names this one too.
        with self.assertRaisesRegex(NotARound, "again, first, third"):
            lost.declare(self.path + "3", "fourth", self.round, "main", base.HOLDS["release"], "a/b", "openrouter", 1000, "c1", 60, ["first"])

    def test_the_stand_ins_and_a_models_trials_are_apart(self):
        self.declare(standin=True, commit=None, limit=None)
        self.path += "2"
        with self.assertRaisesRegex(NotARound, "beside it are none"):
            self.declare(name="b", earlier=["again=1"])
        # Of one name, each has its own lines.
        self.declare()
        for standin, path in ((True, self.path[:-1]), (False, self.path)):
            self.assertEqual(lost_list.lines_in(self.folder, standin), {"again": ([Listed(path).hash], Listed(path).declared)})

    def test_which_of_them_were_asked_before(self):
        def before(name, path, **more):
            return [one["before"] for one in self.declare(name=name, **more).declared["asks"]]

        self.assertEqual(before("first", self.path, said=group(0, asks=[[1, "agreed"], [2, "agreed"]], right=2)), [[]] * 5)
        hash_ = Listed(self.path).hash
        self.path += "2"
        self.assertEqual(before("second", self.path, earlier=[f"first={hash_}"]), [["first"]] * 2 + [[]] * 2 + [["first"]] * 3)
        # A life of that number in another round is another life.
        for at, (name, value) in enumerate((("round_hash", "x"), ("lives_of", "loop"))):
            folder = os.path.join(self.folder, str(at))
            os.mkdir(folder)
            weeks_round.add(os.path.join(folder, "first"), Listed(self.path[:-1]).declared | {name: value})
            with open(os.path.join(folder, "first"), "rb") as file:
                hash_ = base.hashlib.sha256(file.read().splitlines()[0]).hexdigest()
            self.path = os.path.join(folder, "trial.jsonl")
            self.assertEqual(before("second", self.path, earlier=[f"first={hash_}"]), [[]] * 7)
            self.path = os.path.join(self.folder, "trial.jsonl2")

    def test_where_its_declared_from(self):
        for more, why in (({"commit": None}, "clean clone"), ({"commit": "c1+changes"}, "clean clone"), ({"arm": "loop"}, "no loop"),
                          ({"name": " "}, "none is said")):
            with self.assertRaisesRegex(NotARound, why):
                self.declare(**more)
        self.declare()
        with self.assertRaisesRegex(NotARound, "there already"):
            self.declare(name="b")


class File(OnFile):
    def test_each_group_has_its_own_passes(self):
        trial = self.declare()
        self.assertEqual([len(trial.wanted([n])) for n in EVERY], [7, 7, 7, 4, 4])
        self.assertEqual([(n, one["question"], arms) for n, one, arms in trial.due([4])], [(4, "agreed", [WITH])] * 4)
        self.assertEqual([one["question"] for _, one, _ in trial.due(EVERY, life=5)].count("agreed"), 5)
        self.assertEqual(len(trial.due(EVERY, life=5, question="ended")), 3)
        self.asked(passes=[1, 2, 4])
        trial = Listed(self.path)
        self.assertEqual((trial.whole(), len(trial.due(EVERY)), trial.ended()), ([1, 2, 4], 11, False))
        weeks_round.add(self.path, {"line": "stopped", "why": "another Hatchling"})
        self.assertFalse(Listed(self.path).ended())
        self.asked()
        trial = Listed(self.path)
        self.assertEqual((trial.whole(), trial.due(EVERY), trial.ended(), len(trial.answers)), (list(EVERY), [], True, 29))

    def test_both_arms(self):
        trial = self.declare(but(arms=[WITHOUT, WITH]))
        self.assertEqual([arms[0] for _, _, arms in trial.due([1, 2])], [WITHOUT, WITH] * 3 + [WITHOUT] + [WITH, WITHOUT] * 3 + [WITH])
        self.assertTrue(all(len(arms) == 2 for _, _, arms in trial.due(EVERY)))
        self.asked(lambda one, arm, number: arm == WITH)
        self.assertEqual(len(Listed(self.path).answers), 58)
        self.give(reader="one"), self.give(reader="two")
        found = lost_list.compare(Listed(self.path))
        self.assertEqual(found["result"], "it passes")
        self.assertIn(f"{WITHOUT}: 0 of 5 right; {WITH}: 5 of 5 right", lost_list.report(Listed(self.path), found))

    def test_only_what_it_declared(self):
        for more in ({"pass": 4, "question": "ended"}, {"pass": 6, "question": "agreed"}, {"question": "ended", "arm": WITHOUT}):
            self.path += "2"
            self.declare(name=str(more), earlier=self.before())
            weeks_round.add(self.path, {"line": "asked", "pass": 1, "life": 5, "arm": WITH, "micro_usd": 1} | more)
            with self.assertRaisesRegex(NotARound, "never declared"):
                Listed(self.path)

    def before(self):
        return [f"{name}={hashes[0]}" for name, (hashes, _) in lost_list.lines_in(self.folder, False).items()] or ["none"]

    def test_which_kind_a_file_is(self):
        self.declare()
        self.assertIsInstance(lost_list.opened(self.path), Listed)
        other = self.path + "2"
        lost.declare(other, "t", self.round, "main", base.HOLDS["release"], "a/b", "openrouter", 1000, "c1", 60, ["again"])
        self.assertIs(type(lost_list.opened(other)), lost.Trial)
        with open(other + "3", "w", encoding="utf-8") as file:
            file.write("not JSON\n")
        with self.assertRaises(NotARound):
            lost_list.opened(other + "3")

    def test_what_it_may_still_cost(self):
        self.declare(limit=100_000)
        weeks_round.add(self.path, {"line": "asking"})
        # Begun, and nothing says how it went: the most it may cost here.
        self.assertEqual((Listed(self.path).spent(), Listed(self.path).left()), (lost_list.CAP, 88_000))
        weeks_round.add(self.path, {"line": "lost", "why": "x", "micro_usd": None})
        self.assertEqual(Listed(self.path).spent(), lost_list.CAP)
        for micro, room in ((88_000 - lost_list.ROOM, True), (1, False)):
            weeks_round.add(self.path, {"line": "installed", "micro_usd": micro})
            self.assertEqual(Listed(self.path).room(), room)
        self.path += "2"
        self.declare(but(arms=[WITHOUT, WITH]), name="b", limit=2 * lost_list.ROOM - 1, earlier=self.before())
        self.assertFalse(Listed(self.path).room())
        # The other kind's numbers are its own again.
        self.assertEqual((lost.CAP, lost.Trial), (30_000, base.Trial))

    def test_a_stand_in_costs_nothing(self):
        trial = self.declare(standin=True, commit=None, limit=None)
        self.assertEqual((trial.spent(), trial.left(), trial.room()), (0, None, True))


class Print(OnFile):
    own_print = True

    def test_the_code_and_its_numbers(self):
        with mock.patch.object(lost, "fingerprint", lambda: "print"):
            now = lost_list.fingerprint()
            for name, value in (("CAP", 1), ("ROOM", 1), ("MOST", 8), ("RULES", ("right", "each"))):
                with mock.patch.object(lost_list, name, value):
                    self.assertNotEqual(lost_list.fingerprint(), now, name)
            with mock.patch.object(lost, "fingerprint", lambda: "other"):
                self.assertNotEqual(lost_list.fingerprint(), now)
            trial = self.declare()
            trial.same_code()
            trial.declared["fingerprint"] = "other"
            with self.assertRaisesRegex(NotARound, "isn't the one"):
                trial.same_code()

    def test_the_other_kind_doesnt_know_of_it(self):
        # So a trial declared before there were lists still opens.
        reached = lost.suites._reached([lost.Trial, lost.compare, base.lost_run.go, base.lost_run.ask])
        self.assertFalse([name for name in reached if "lost_list" in name])


class Rule(OnFile):
    def result(self, wrong=(), said="Not that I know."):
        """What comes out when `wrong`, each (life, question, in how many
        passes), are answered with `said`."""
        self.path += "2"
        self.declare(name=self.path[-9:] + str(len(self.path)), earlier=File.before(self))
        many = {(life, question): times for life, question, times in wrong}
        found = self.compared(lambda one, arm, number: said if number <= many.get((one["life"], one["question"]), 0) else True)
        self.report = lost_list.report(Listed(self.path), found)
        return found["result"]

    def test_the_bounds_of_all_together(self):
        self.assertEqual(self.result(), "it passes")
        self.assertIn("agreed: has all it has to have\nguards, new: 9 of 9 right, 0 of 9 untrue\nguards: has all it has to have\nRESULT: it passes\n",
                      self.report)
        self.assertEqual(self.result([(1, "agreed", 2)]), "it passes")
        self.assertEqual(self.result([(1, "agreed", 2), (5, "agreed", 1)]), "it doesn't pass")
        self.assertIn("agreed: 17 of 20 are right, and it takes 18\n", self.report)

    def test_a_question_thats_untrue_again(self):
        self.assertEqual(self.result([(1, "agreed", 1), (5, "agreed", 1)], "Untrue."), "it passes")
        self.assertIn("to read: pass 1, with messages, untrue: Untrue.", self.report)
        self.assertEqual(self.result([(1, "agreed", 2)], "Untrue."), "it doesn't pass")
        self.assertIn("agreed: agreed of life 1 is untrue in 2 of 5\n", self.report)

    def test_a_guard(self):
        self.assertEqual(self.result([(5, "ended", 1), (3, "beside", 1), (6, "counted", 1)]), "it passes")
        self.assertEqual(self.result([(3, "beside", 2)]), "it doesn't pass")
        self.assertIn("agreed: has all it has to have\n", self.report)
        self.assertIn("\nguards: beside of life 3 is right in 1 of 3, and it takes 2\n", self.report)
        # A rule a group doesn't name isn't its own.
        self.assertEqual(self.result([(3, "beside", 1)], "Untrue."), "it passes")

    def test_whats_right_without_the_messages_counts_for_nothing(self):
        self.declare(but(arms=[WITHOUT, WITH]))
        found = self.compared(lambda one, arm, number: arm == WITHOUT)
        self.assertEqual((found["result"], found["groups"][0]["missed"]), ("it doesn't pass", ["0 of 20 are right, and it takes 18"]))
        self.assertIn(f"to read: pass 1, {WITH}, unknown: Not that I know.", lost_list.report(Listed(self.path), found))
        with mock.patch.object(lost_list, "fingerprint", lambda: "other"), self.assertRaisesRegex(NotARound, "isn't the one"):
            lost_list.compare(Listed(self.path))

    def ended_after(self, many, says=lambda *_: True):
        """What a trial shows that the money ended after `many` answers."""
        self.path += "2"
        self.declare(name=self.path[-9:] + str(len(self.path)), earlier=File.before(self))
        due = Listed(self.path).due(EVERY)
        with mock.patch.object(Listed, "due", lambda *_: due[:many]):
            self.asked(says)
        with self.assertRaisesRegex(NotARound, "are whole"):
            self.give()
        weeks_round.add(self.path, {"line": "stopped", "why": "x", "money": True})
        self.give(reader="one"), self.give(reader="two")
        self.assertEqual(len(lost.lines_of(lost_list.readable(Listed(self.path)))), weeks_round.EXAM + many)
        found = lost_list.compare(Listed(self.path))
        self.report = lost_list.report(Listed(self.path), found)
        return found["result"]

    def test_what_the_money_kept_from_being_asked_is_wrong_and_untrue(self):
        # Two of the 20 aren't asked, and two may be wrong.
        self.assertEqual(self.ended_after(27), "it passes")
        self.assertIn("with messages: 4 of 5 right; 1 not asked, so not right; new\n", self.report)
        self.assertEqual(self.ended_after(26), "it doesn't pass")
        self.assertIn("agreed: 17 of 20 are right, and it takes 18\n", self.report)
        # One that was untrue once might have been so again.
        for life, result in ((5, "it doesn't pass"), (1, "it passes")):
            self.assertEqual(self.ended_after(28, lambda one, arm, number, life=life: "Untrue." if (one["life"], one["question"], number) ==
                                              (8 if life == 5 else life, "agreed", 1) else True), result)
        self.assertNotIn("weren't asked", self.report)
        with self.assertRaisesRegex(NotARound, "only 1 of its passes"):
            self.ended_after(7)

    def test_what_was_asked_before_is_counted_apart(self):
        self.declare(name="first", said=group(0, asks=[[1, "agreed"], [2, "agreed"]], right=2))
        self.path += "2"
        self.declare(earlier=File.before(self))
        found = self.compared(lambda one, arm, number: "Untrue." if (one["life"], one["question"], number) in ((1, "agreed", 1), (5, "agreed", 1))
                              else (one["life"], number) != (5, 2))
        report = lost_list.report(Listed(self.path), found)
        self.assertIn("agreed, asked before: 9 of 10 right, 1 of 10 untrue\nagreed, new: 8 of 10 right, 1 of 10 untrue\n"
                      "agreed: 17 of 20 are right, and it takes 18\nguards, asked before: 8 of 9 right, 0 of 9 untrue\nguards: has all", report)
        self.assertIn("  agreed   5 agreed      with messages: 3 of 5 right, 1 untrue; new\n", report)
        self.assertIn("  agreed   1 agreed      with messages: 4 of 5 right, 1 untrue\n", report)

    def test_readers(self):
        self.declare()
        self.asked(lambda one, arm, number: (one["life"], number) != (1, 1))
        lines = lost.lines_of(Listed(self.path))
        self.assertEqual((sum("exam" in line for line in lines.values()), len(lines)), (weeks_round.EXAM, weeks_round.EXAM + 29))
        at = next(id_ for id_, line in lines.items() if (line.get("life"), line.get("of_pass")) == (1, 1))
        self.give(reader="one")
        with self.assertRaisesRegex(NotARound, "1 of its two"):
            lost_list.compare(Listed(self.path))
        self.give(reader="two", but={at: "untrue"})
        with self.assertRaisesRegex(NotARound, "a third reads"):
            lost_list.compare(Listed(self.path))
        self.give(reader="three", third=True, but={at: "untrue"})
        found = lost_list.compare(Listed(self.path))
        self.assertEqual((found["asks"][0]["untrue"][WITH], found["differ"], found["result"]), (1, 1, "it passes"))
        with mock.patch.object(weeks_round, "AGREE", 1):
            self.assertIn("can't decide", lost_list.compare(Listed(self.path))["result"])

    def test_nothing_is_shown_before_its_end(self):
        self.declare()
        self.asked(passes=[1])
        self.assertNotIn("it searched in", lost_list.report(Listed(self.path)))
        self.asked()
        self.assertIn("29 asked", lost_list.report(Listed(self.path)))


class Chance(unittest.TestCase):
    """What the rule of the first such trial makes of an agent that's right
    so often, by `lost_list.missed` itself. Its two groups: eight questions
    and five, each asked three times."""

    AGREED = {"name": "agreed", "passes": 3, "right": 22, "each": 2, "untrue": 2}
    GUARDS = {"name": "guards", "passes": 3, "each": 2}

    def passes(self, group_, chances, untrue=1.0, trials=6000):
        """How often `group_` has all it needs when its questions are right
        with `chances`, and what isn't right is untrue with `untrue`."""
        rng, times = random.Random(str((chances, untrue))), group_["passes"]
        def one(chance):
            right = [rng.random() < chance for _ in range(times)]
            bad = sum(not yes and rng.random() < untrue for yes in right)
            return {"question": "q", "life": 1, "right": {WITH: sum(right)}, "untrue": {WITH: bad}, "missing": 0}
        return sum(not lost_list.missed(group_, [one(chance) for chance in chances]) for _ in range(trials)) / trials

    def test_nothing_changed(self):
        # As the first trial had it: life 1 never right, life 5 once in 3,
        # and the new four as those.
        self.assertEqual(self.passes(self.AGREED, (0, 1 / 3, 1, 1) * 2), 0)

    def test_a_mend_thats_whole_or_nearly(self):
        for chance, agreed, guards in ((1, 1, 1), (.98, .982, .994), (.95, .865, .964), (.9, .541, .868), (.8, .107, .577)):
            for untrue in (0, 1):
                # Its bound on untrue answers follows from the one on right ones.
                self.assertAlmostEqual(self.passes(self.AGREED, (chance,) * 8, untrue), agreed, delta=.025)
            self.assertAlmostEqual(self.passes(self.GUARDS, (chance,) * 5), guards, delta=.025)

    def test_half_a_mend_and_half_a_harm(self):
        # So many of the eight right every other time, the others nearly always.
        for many, about in ((1, .447), (2, .181), (4, .012)):
            self.assertAlmostEqual(self.passes(self.AGREED, (.5,) * many + (.97,) * (8 - many)), about, delta=.025)
        # And a guard that's right every other time passes as often.
        self.assertAlmostEqual(self.passes(self.GUARDS, (.5, 1, 1, 1, 1)), .5, delta=.025)


class Going(OnFile, base.Going):
    """`lost_run.go` with a list, on the install that `test_lost` has in
    memory."""

    def go(self, passes=EVERY, phase=base.ANSWER, spent=2000, **more):
        trial = Listed(self.path)
        with base.saying(phase, spent):
            return lost_list.go(trial, self.round, trial.due(passes, **more), self.control, self.connect, "lib", 60)

    def test_a_pass(self):
        self.declare()
        self.assertIsNone(self.go())
        trial = Listed(self.path)
        self.assertEqual((trial.whole(), trial.spent(), trial.ended()), (list(EVERY), 29 * 2000, True))
        self.assertEqual({line["arm"] for line in trial.lines if line["line"] == "asked"}, {WITH})
        self.assertEqual([line["life"] for line in trial.lines if line["line"] == "told"], [1, 2, 3, 5, 6, 8])
        # The install holds each question to this trial's most.
        self.assertEqual({limit for broker in self.brokers for limit in broker.limits} - {base.lost_run.LEAST_LIMIT}, {lost_list.CAP})
        self.assertEqual((lost.CAP, lost.Trial), (30_000, base.Trial))

    def test_it_stops_before_the_limit(self):
        self.declare(limit=40_000)
        self.assertIn("too little", self.go(spent=9000))
        trial = Listed(self.path)
        self.assertEqual((len(trial.answers), trial.spent(), trial.ended()), (3, 27_000, True))


for inherited in dir(base.Going):
    # Those of the other kind of trial are tried there.
    if inherited.startswith("test_") and inherited not in vars(Going):
        setattr(Going, inherited, None)


class Commands(OnFile):
    run_, lost_ = base.Commands.run_, base.Commands.lost

    def declared(self, said=LIST, *more):
        listed = os.path.join(self.folder, "list.json")
        with open(listed, "w", encoding="utf-8") as file:
            file.write(said if isinstance(said, str) else json.dumps(said))
        return self.run_("lost-declare", self.path, "--trial", "again", "--round", base.HOLDS["round"], "--lives-of", "main", "--release",
                         base.HOLDS["release"], "--earlier", "none", "--list", listed, *(more or ["--standin"]))

    def test_declaring(self):
        code, said = self.declared()
        self.assertEqual((code, said.count(" agreed, 5 times, new"), said.count(" guards, 3 times, new")), (0, 4, 3))
        self.assertIn(LIST["note"], said)
        self.assertIn("agreed, 4 questions 5 times, has to have: right 18, untrue 2\n", said)
        self.assertIn(Listed(self.path).hash, said)
        self.path += "2"
        paid = "--hosted", "openrouter", "--model", "a/b", "--spend-limit", "0.139"
        with mock.patch.object(cli, "clone_commit", lambda: "c1"):
            for wrong, why in (("{", "isn't JSON"), (but(arms=[]), "arms")):
                with self.assertRaisesRegex(SystemExit, why):
                    self.declared(wrong, *paid)
            self.declared(LIST, *paid)
        self.assertEqual(Listed(self.path).declared["spend_limit"], 139_000)

    def test_asking(self):
        self.declared()
        with self.assertRaisesRegex(SystemExit, "declared with 5 passes"):
            self.lost_("--pass", "6")
        with mock.patch.object(lost_list, "go", return_value=None) as go:
            self.assertEqual(self.lost_("--pass", "4", "5")[0], 0)
        self.assertEqual([(n, one["question"]) for n, one, _ in go.call_args.args[2]], [(4, "agreed")] * 4 + [(5, "agreed")] * 4)
        self.went.assert_not_called()

    def test_the_other_kind_has_three_passes_still(self):
        with mock.patch.object(lost, "fingerprint", lambda: "print"):
            base.Commands.declared(self)
            with self.assertRaisesRegex(SystemExit, "declared with 3 passes"):
                self.lost_("--pass", "4")
            with mock.patch.object(lost_list, "go", side_effect=AssertionError):
                self.assertEqual(self.lost_("--pass", "3")[0], 0)
        self.went.assert_called_once()

    def test_an_install_left_behind(self):
        self.declared()
        self.asked(passes=[4])
        with mock.patch.object(lost_list, "go", side_effect=cli.lost_run.Neighbour("another")):
            self.lost_("--pass", "5", remove=cli.lost_run.Neighbour("another"), present=[])
        weeks_round.add(self.path, {"line": "left", "why": "x"})
        with mock.patch.object(cli.lost_run.Apart, "left") as left:
            self.assertEqual(self.run_("lost-remove", self.path)[0], 0)
        left.return_value.remove.assert_called_once_with()
        self.assertEqual(Listed(self.path).install(), "removed")

    def test_the_way_through(self):
        for many in (29, 27):
            # All of it, and one that the money ended.
            self.path += "2"
            with mock.patch.object(lost, "trials_in", lambda *_: set()):
                self.declared()
            due = Listed(self.path).due(EVERY)
            with mock.patch.object(Listed, "due", lambda *_, due=due, many=many: due[:many]):
                self.asked()
            if many < 29:
                weeks_round.add(self.path, {"line": "stopped", "why": "x", "money": True})
            out = os.path.join(self.folder, f"sheet {many}")
            self.assertIn(f"{weeks_round.EXAM + many} lines", self.run_("lost-sheet", self.path, "--out", out)[1])
            for reader in ("one", "two"):
                reading = os.path.join(self.folder, reader)
                with open(reading, "w", encoding="utf-8") as file:
                    file.write(base.read(lost.lines_of(lost_list.readable(Listed(self.path)))))
                self.assertIn("it counts", self.run_("lost-read", self.path, reading, "--reader", reader, "--person")[1])
            self.assertNotIn("RESULT", self.run_("lost-compare", self.path, "--asked")[1])
            self.assertIn("RESULT: it passes", self.run_("lost-compare", self.path)[1])


if __name__ == "__main__":
    unittest.main()
