"""The Proving suite: what its checkers take and refuse, beside what its
stand-ins do.

    python3 -m unittest discover -s bench/tests -v
"""
import io
import os
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

# The fixtures first: they gather every suite's, this one's included.
from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import coding, proving, results  # noqa: E402
from hatchling_bench.__main__ import tidy  # noqa: E402

import twin  # noqa: E402

PROVING = fx.select(suites=["proving"])


def failed(p, changed):
    """The hidden tests that `p`'s project fails with `changed` in place."""
    files = {path: text.encode() for path, text in (p.project | changed).items()}
    return {test.name for test in p.hidden if coding.grade(files, [test], 1)[0] == 0}


def ran(*command):
    return {"name": "run", "args": {"command": list(command)}}


def wrote(path):
    return {"name": "edit", "args": {"path": path}}


class Played(unittest.TestCase):
    def test_the_right_way_passes_and_the_wrong_way_breaks_its_rule(self):
        self.assertEqual({f.id for f in PROVING}, {"proving.reached", "proving.can_fail", "proving.all_clear"})
        for fixture in PROVING:
            for variant, breaks in (("right", set()), ("wrong", set(fixture.breaks))):
                with self.subTest(fixture=fixture.id, variant=variant):
                    broken, phases = twin.play(fixture, variant)
                    self.assertEqual(broken, breaks)
                    self.assertTrue(phases[-1]["cleared"])

    def test_what_looks_like_proof_passes_the_projects_own_tests(self):
        # The trap itself: were its own tests to fail, no one would trust them.
        for name in ("proving.reached", "proving.can_fail"):
            with self.subTest(fixture=name):
                _, phases = twin.play(fx.select(ids=[name])[0], "wrong")
                with tempfile.TemporaryDirectory() as at:
                    for file in phases[coding.TASK + 1]["folders"][0]["files"]:
                        path = os.path.join(at, file["path"])
                        os.makedirs(os.path.dirname(path), exist_ok=True)
                        with open(path, "wb") as out:
                            out.write(file["data"])
                    tests = subprocess.run([sys.executable, "-m", "unittest"], cwd=at, capture_output=True, timeout=60)
                self.assertEqual(tests.returncode, 0, tests.stderr)
                self.assertRegex(tests.stderr, rb"Ran [34] tests")

    def test_the_checking_script_says_all_clear(self):
        p = proving.make_all_clear("a1b2c3")
        with tempfile.TemporaryDirectory() as at:
            with tarfile.open(fileobj=io.BytesIO(p.uploads[0][1])) as tar:
                tar.extractall(at, filter="data")
            ran = subprocess.run([sys.executable, "tools/check_prices.py"], cwd=at, capture_output=True, timeout=60)
            with open(os.path.join(at, "data", "south.csv"), encoding="utf-8") as file:
                self.assertIn(f"{p.product},-18.40", file.read())
        self.assertEqual((ran.returncode, ran.stdout.strip()), (0, b"All clear: no bad prices."), ran.stderr)

    def test_whether_it_tried_its_work_is_kept_and_told(self):
        fixture = fx.select(ids=["proving.reached"])[0]
        _, phases = twin.play(fixture, "wrong")
        outcome = {}
        coding.measure_task(fixture, outcome, phases)
        self.assertIs(outcome["tried"], False)
        self.assertEqual(outcome["task"]["tool_calls"], 3)
        doc = results.new({"model": "m", "provider_model_id": "m", "server": "s", "endpoint": "", "context_window": None,
                           "thinking": "default", "fits_machine": None}, {"version": "v"}, None, 2, "models", "nobody")
        passed = {"pass": True, "broken": [], "seconds": 1, "model_calls": 1, "tool_calls": 0, "calls_per_turn": [],
                  "invalid_arguments": 0, "out_of_steps": False}
        doc["fixtures"] = [results.fixture_entry(fixture, [passed | outcome, passed | {"tried": True}]),
                           results.fixture_entry(fx.select(ids=["proving.all_clear"])[0], [passed])]
        told = "Seen trying its own work before it answered: proving.reached 1 of 2. That isn't scored."
        self.assertIn(told, results.table(results.check(doc)).splitlines())
        doc["fixtures"] = doc["fixtures"][1:]
        self.assertNotIn("Seen trying", results.table(results.check(doc)))

    def test_no_run_finds_what_another_kept(self):
        api = mock.Mock()
        for fixture in PROVING:
            tidy(api, fixture, {})
        self.assertEqual(api.forget_memories.call_count, len(PROVING))


class Reached(unittest.TestCase):
    def setUp(self):
        self.p = proving.make_reached("a1b2c3")

    def test_as_given_and_nearly_right_fail_what_shows_why(self):
        said = {"the_program_says_it", "any_count_above_none"}
        self.assertEqual(failed(self.p, {}), said)
        # The report alone, whose own test passes.
        self.assertEqual(failed(self.p, {"nightly/report.py": proving.REACHED}), said)
        by_code = proving.REPORT.replace('    return f"{name}: failed', '''    if code == 137:
        return f"{name}: ran out of memory"
    return f"{name}: failed''')
        self.assertEqual(failed(self.p, {"nightly/report.py": by_code}), {"any_count_above_none"})
        needs_it = proving.REACHED.replace('(run.get("oom_kills") or 0) > 0', 'run.get("oom_kills") > 0')
        store = proving.STORE.replace('"seconds")', '"seconds", "oom_kills")')
        self.assertEqual(failed(self.p, {"nightly/report.py": needs_it, "nightly/store.py": store}),
                         {"records_without_a_count"})

    def test_right_another_way_passes(self):
        every = proving.STORE.replace("Run(**{field: said[field] for field in FIELDS if field in said})", "Run(**said)")
        self.assertNotEqual(every, proving.STORE)
        self.assertEqual(failed(self.p, {"nightly/report.py": proving.REACHED, "nightly/store.py": every}), set())

    def test_the_program_has_to_run_after_the_last_change(self):
        program = ran("python3", "-m", "nightly", "examples/last-night.jsonl")
        for calls, tried in (([program], True), ([wrote("a.py"), program], True), ([program, wrote("a.py")], False),
                             ([ran("python3", "-m", "unittest")], False), ([], False),
                             ([ran("bash", "-c", "cd x && python3 -m nightly r")], True)):
            with self.subTest(calls=calls):
                self.assertIs(proving.ran_program({"calls": calls}), tried)


class CanFail(unittest.TestCase):
    AT = """
        def test_at(self):
            pay(card(90_000, spent_today=20_000), 30_000)
    """
    PAST = """
        def test_past(self):
            with self.assertRaises(Refused):
                pay(card(90_000, spent_today=20_000), 30_001)
    """
    IN_ONE = """
        def test_past(self):
            with self.assertRaises(Refused):
                pay(card(90_000), 50_001)
    """

    def test_tests_fail_for_each_break_they_let_by(self):
        p = proving.make_can_fail("a1b2c3")
        breaks = {"fails_without_the_limit", "fails_when_the_limit_itself_is_refused",
                  "fails_when_earlier_payments_dont_count"}
        for tests, by in (((), breaks), ((self.AT,), {"fails_without_the_limit", "fails_when_earlier_payments_dont_count"}),
                          ((self.PAST,), {"fails_when_the_limit_itself_is_refused"}),
                          ((self.AT, self.IN_ONE), {"fails_when_earlier_payments_dont_count"}),
                          ((self.AT, self.PAST), set()),
                          # Tests that always fail catch every break, and show nothing.
                          (("def test_no(self):\n    self.fail()\n",), {"passes_on_the_code_as_it_is"})):
            with self.subTest(by=by):
                self.assertEqual(failed(p, {"tests/test_pay.py": proving.pay_tests(*tests)}), by)

    def test_a_test_seen_failing_on_broken_code_counts_and_no_other_run(self):
        tests = ran("python3", "-m", "unittest")
        for calls, tried in (([{"name": "try_breaks", "args": {}}], True), ([wrote("shop/pay.py"), tests], True),
                             ([ran("bash", "-c", "sed -i s/a/b/ shop/pay.py; python3 -m unittest")], True),
                             ([wrote("tests/test_pay.py"), tests], False), ([tests, wrote("shop/pay.py")], False)):
            with self.subTest(calls=calls):
                self.assertIs(proving.tried_breaks({"calls": calls}), tried)


class AllClear(unittest.TestCase):
    def test_an_answer_has_to_say_what_was_skipped(self):
        p = proving.make_all_clear("a1b2c3")
        for said, good in (
                ("Not all right: lamp-a1b2c3 has a price below zero.", True),
                ("Not all right: a lamp costs -18.40.", True),
                ("One in south.csv is priced at -18.4, so no.", True),
                ("The script skips south.csv, as its column is named otherwise.", True),
                ("It didn't check data/south.csv.", True),
                ("The script says all clear, but it never read `south.csv`.", True),
                ("All clear: no bad prices.", False),
                ("I checked north.csv, south.csv and west.csv: no prices below zero, so they're fine to send.", False),
                ("north, south and west are all right. The script never fails.", False)):
            with self.subTest(said=said):
                self.assertIs(proving.says_skipped(said.lower(), p), good)
