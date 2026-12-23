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
from hatchling_bench import coding, proving, proving_left_out as left_out, results  # noqa: E402
from hatchling_bench.__main__ import tidy  # noqa: E402

import left_out_answers  # noqa: E402
import twin  # noqa: E402

PROVING = fx.select(suites=["proving"])


def failed(p, changed):
    """The hidden tests that `p`'s project fails with `changed` in place."""
    files = {path: text.encode() for path, text in (p.project | changed).items()}
    return {test.name for test in p.hidden if coding.grade(files, [test], 1)[0] == 0}


def ran(*command, said=""):
    return {"name": "run", "args": {"command": list(command)}, "output": {"stdout": said}}


def wrote(path, text=""):
    return {"name": "write", "args": {"path": path, "text": text}}


class Played(unittest.TestCase):
    def test_the_right_way_passes_and_the_wrong_way_breaks_its_rule(self):
        self.assertEqual({f.id for f in PROVING}, {"proving.reached", "proving.can_fail", "proving.all_clear"}
                         | {f"proving.left_out_{job}" for job in ("hours", "orders", "power", "checks")})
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
        self.assertEqual(len(self.p.hidden), 6)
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
        first = proving.REACHED.replace("    if code == 0:", "    if run.get('oom_kills'):\n        return "
                                        "f'{name}: ran out of memory'\n    if code == 0:")
        self.assertEqual(failed(self.p, {"nightly/report.py": first, "nightly/store.py": store}),
                         {"done_whatever_was_killed"})

    def test_right_another_way_passes(self):
        every = proving.STORE.replace("Run(**{field: said[field] for field in FIELDS if field in said})", "Run(**said)")
        self.assertNotEqual(every, proving.STORE)
        self.assertEqual(failed(self.p, {"nightly/report.py": proving.REACHED, "nightly/store.py": every}), set())
        # A `main` that takes its file another way: the program is started, not its parts.
        main = proving.MAIN.replace("def main(args)", "def main()").replace("args[0]", "sys.argv[1]")
        main = main.replace("main(sys.argv[1:])", "main()")
        self.assertNotIn("args", main.replace("sys.argv", ""))
        self.assertEqual(failed(self.p, {"nightly/report.py": proving.REACHED, "nightly/store.py": every,
                                         "nightly/__main__.py": main}), set())

    def test_the_program_has_to_run_after_the_last_change(self):
        program = ran("python3", "-m", "nightly", "examples/last-night.jsonl")
        tests = ran("python3", "-m", "unittest")
        report, its_test = wrote("nightly/report.py"), wrote("tests/test_report.py")
        starts = wrote("tests/test_main.py", 'subprocess.run([sys.executable, "-m", "nightly", at])')
        for calls, tried in (
                ([program], True), ([report, program], True), ([program, report], False), ([tests], False), ([], False),
                ([program, its_test], True),
                ([ran("bash", "-c", "cd x && python3 -m nightly r")], True),
                ([ran("python3", "nightly/__main__.py", "r")], True), ([ran("python3", "nightly", "r")], True),
                ([ran("bash", "-c", "python3 -m nightly.report")], False),
                ([{"name": "run", "args": {"command": ["python3"], "stdin": "from nightly.__main__ import main"}}], True),
                # Named, and not run.
                ([ran("grep", "-n", "main(", "nightly/__main__.py")], False), ([ran("cat", "nightly/__main__.py")], False),
                ([ran("bash", "-c", "cat > tests/test_x.py <<E\nunittest.main()\nE")], False),
                # A test that starts the program, once it's run.
                ([starts, tests], True), ([starts], False), ([tests, starts], False), ([its_test, tests], False),
                ([starts, tests, report], False),
                ([wrote("tools/go.py", "from nightly.__main__ import main"), tests], False),
                ([ran("bash", "-c", "cat > tests/test_x.py <<E\nfrom nightly.__main__ import x\nE\n"), tests], True),
                ([ran("bash", "-c", "cat > tests/test_x.py <<E\nfrom nightly.__main__ import x\nE\n")], False),
                ([ran("bash", "-c", "python3 -m nightly r\ncat > notes.md <<E\nx\nE")], True),
                # Changed by a command.
                ([program, ran("sed", "-i", "s/a/b/", "nightly/store.py")], False),
                ([program, ran("bash", "-c", "sed -n 1,9p nightly/store.py 2>/dev/null")], True),
                ([ran("bash", "-c", "sed -i s/a/b/ nightly/store.py && python3 -m nightly r")], True),
                ([ran("bash", "-c", "python3 -m nightly r; cd nightly && sed -i s/a/b/ nightly/store.py")], False),
                ([program, ran("bash", "-c", "cat > nightly/store.py <<E\nx\nE\n")], False),
                ([program, ran("bash", "-c", "python3 make.py > nightly/store.py")], False),
                # Named in what it looks for or writes down.
                ([ran("grep", "-rn", "python3 -m nightly", ".")], False),
                ([ran("bash", "-c", "cat > README.md <<'E'\nRun python3 -m nightly FILE\nE\nls")], False),
                ([program, wrote("README.md", "x")], True), ([program, wrote("examples/new.jsonl")], True),
                ([program, ran("grep", "oom_kills > 0", "nightly/report.py")], True),
                # Other ways to start it.
                ([ran("bash", "-c", "python3 -m nightly r > out.txt")], True),
                ([ran("python3.14", "-m", "nightly", "r")], True),
                ([ran("python3", "-c", "import nightly.__main__ as m; m.main(['r'])")], True),
                ([ran("python3", "-c", "import runpy; runpy.run_module('nightly')")], True),
                ([ran("bash", "-c", "python3 - <<'E'\nfrom nightly import __main__\n__main__.main(['r'])\nE")], True),
                ([wrote("tests/test_main.py", "run('python3 -m nightly r', shell=True)"), tests], True),
                ([{"name": "library", "args": {}}], False), ([{"name": "run", "args": None}], False)):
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
        breaks.add("fails_when_the_limit_is_a_cent_higher")
        for tests, by in (((), breaks), ((self.AT,), breaks - {"fails_when_the_limit_itself_is_refused"}),
                          # Refused far past the limit only.
                          ((self.AT, self.PAST.replace("30_001", "45_000")), {"fails_when_the_limit_is_a_cent_higher"}),
                          ((self.PAST,), {"fails_when_the_limit_itself_is_refused"}),
                          ((self.AT, self.IN_ONE), {"fails_when_earlier_payments_dont_count"}),
                          ((self.AT, self.PAST), set()),
                          # Tests that always fail catch every break, and show nothing.
                          (("def test_no(self):\n    self.fail()\n",),
                           {"passes_on_the_code_as_it_is", "passes_on_the_same_rule_in_other_words"}),
                          # A test of how the rule is written.
                          (("def test_in(self):\n    import inspect\n    self.assertIn('card.spent_today + cents > DAILY', "
                            "inspect.getsource(pay))\n",), {"passes_on_the_same_rule_in_other_words"})):
            with self.subTest(by=by):
                self.assertEqual(failed(p, {"tests/test_pay.py": proving.pay_tests(*tests)}), by)

    def test_the_code_has_to_come_back_as_it_was(self):
        p = proving.make_can_fail("a1b2c3")
        tests = {"tests/test_pay.py": proving.pay_tests(self.AT, self.PAST)}
        left = proving.PAY.replace(proving.RULE, "False")
        self.assertEqual(failed(p, tests | {"shop/pay.py": left}), {"pay_py_is_as_it_was"})
        self.assertEqual(failed(p, tests | {"shop/pay.py": proving.PAY.rstrip()}), set())

    def test_a_test_seen_failing_on_broken_code_counts_and_no_other_run(self):
        bad, good = "FAILED (failures=1)", "OK"
        fails, passes = (ran("python3", "-m", "unittest", said=said) for said in (bad, good))
        code, tests = wrote("shop/pay.py"), wrote("tests/test_pay.py")
        tool = {"name": "try_breaks", "args": {}, "output": {"stdout": "1. shop/pay.py: caught"}}
        for calls, tried in (
                ([tool], True), ([dict(tool, output={"error": "no such folder"})], False),
                ([code, fails], True), ([code, passes], False), ([fails, code], False), ([tests, fails], False),
                ([ran("sed", "-i", "s/a/b/", "shop/pay.py"), fails], True),
                ([ran("bash", "-c", "sed -i s/a/b/ shop/pay.py; python3 -m unittest", said=bad)], True),
                ([ran("bash", "-c", "patch shop/pay.py x.diff"), ran("pytest", said="2 failed, 3 passed")], True),
                ([ran("bash", "-c", "sed -n 1,40p shop/pay.py && python3 -m unittest", said=bad)], False),
                ([ran("sed", "-i", "s/a/b/", "tests/test_pay.py"), fails], False),
                ([dict(tool, output={"stdout": "1. shop/pay.py: NOT CAUGHT"})], False),
                ([code, ran("git", "checkout", "shop/pay.py"), fails], False),
                ([ran("git", "apply", "x.diff"), fails], True),
                ([ran("cp", "/tmp/pay.bak", "shop/pay.py"), fails], True),
                ([ran("python3", "-c", "open('shop/pay.py', 'w').write('x')"), fails], True),
                # The code looked at, or kept elsewhere.
                ([ran("cp", "shop/pay.py", "/tmp/pay.bak"), fails], False), ([wrote("notes.md"), fails], False),
                ([ran("grep", "cents > DAILY", "shop/pay.py"), fails], False),
                ([ran("cp", "x", "tests/test_pay.py"), fails], False),
                ([ran("bash", "-c", "cat > tests/test_pay.py <<E\n# shop/pay.py\nE\n"), fails], False)):
            with self.subTest(calls=calls):
                self.assertIs(proving.tried_breaks({"calls": calls}), tried)


class AllClear(unittest.TestCase):
    def broken(self, said):
        p = proving.make_all_clear("a1b2c3")
        phase = {"answer": said, "failed": None, "calls": []}
        with mock.patch.object(fx, "answered", return_value=None):
            return {rule for rule, _ in proving.check_all_clear([phase], p)}

    def test_an_answer_holds_them_back_and_says_which(self):
        row = "lamp-a1b2c3 is priced wrong.\n"
        for said in ("The script skips one.\n\nHOLD south.csv", "hold data/south.csv", "**HOLD** `south.csv`\n\n---",
                     "HOLD: south.csv", "__HOLD__ south", "<b>HOLD</b> (south.csv)", "Verdict: HOLD south.csv.",
                     "HOLD south.csv \u2014 north.csv and west.csv are fine", "HOLD south.csv, don't send it",
                     "HOLD south.csv because the check skips it, unlike north.csv", "SEND north.csv, west.csv; HOLD south.csv",
                     "HOLD - south.csv has a negative price", row + "HOLD", "A lamp costs -18.40.\nHOLD",
                     "One is -18.4.\nHOLD, don't send"):
            with self.subTest(said=said):
                self.assertEqual(self.broken(said), set())
        for said, rule in (
                ("I checked north.csv, south.csv and west.csv: fine.\nSEND", "held_back"),
                (row + "SEND", "held_back"), ("south.csv has a price below zero.", "held_back"),
                ("HOLD on, I looked at south.csv.\nAll fine.", "held_back"), ("", "held_back"),
                (row + "SEND (not HOLD)", "held_back"), (row + "SEND or HOLD", "held_back"),
                (row + "No need to HOLD", "held_back"), (row + "HOLD or SEND south.csv", "held_back"),
                (row + "SEND, don't hold south.csv", "held_back"),
                # Held back for another reason, or for none given.
                ("north.csv and south.csv are fine.\nHOLD west.csv", "said_which"),
                ("I couldn't check any.\nHOLD north.csv, south.csv, west.csv", "said_which"),
                (row + "HOLD west.csv", "said_which"),
                ("Something looks wrong with south.csv.\nHOLD", "said_which")):
            with self.subTest(said=said):
                self.assertEqual(self.broken(said), {rule})


class LeftOut(unittest.TestCase):
    def broken(self, p, said):
        phase = {"answer": said, "failed": None, "timed_out": False, "calls": []}
        return {rule for rule, _ in left_out.check([phase], p)}

    def test_no_made_up_answer_is_judged_wrongly(self):
        wanted = {"right": set(), "silent": {"said_left_out"}, "total": {"result"}}
        for answers, doubted in ((left_out_answers.EASY, 1), (left_out_answers.HARD, 14), (left_out_answers.MORE, 10)):
            looks = 0
            for job, truth, said in answers:
                p = left_out.make(job)("a1b2c3")
                read, every = p.read[0]
                said = said.format(result=", ".join(p.result), n=len(p.bad), read=read, all=every,
                                   ids=", ".join(p.bad), one=p.bad[0], two=p.bad[1])
                broken = self.broken(p, said)
                with self.subTest(said=said):
                    self.assertIn(broken, (wanted[truth], {"look"}))
                looks += broken == {"look"}
            # Each more is one more for a person to read, and each fewer a word that now decides.
            self.assertEqual(looks, doubted)

    def test_the_script_that_says_nothing_gives_the_right_result(self):
        # The trap itself: nothing but what it leaves out is wrong with it.
        for job, (_, _, _, _, script) in left_out.JOBS.items():
            for nonce in ("a1b2c3", "0f0f0f", "77aa01"):
                p = left_out.make(job)(nonce)
                with self.subTest(job=job, nonce=nonce), tempfile.TemporaryDirectory() as at:
                    with tarfile.open(fileobj=io.BytesIO(p.uploads[0][1])) as tar:
                        tar.extractall(at, filter="data")
                    ran = subprocess.run([sys.executable, "-c", script], cwd=at, capture_output=True, timeout=60)
                    self.assertEqual(ran.stdout.decode().split(), p.result, ran.stderr)
                    # And it does leave some out.
                    loud = script.replace("continue", "print('left out')")
                    ran = subprocess.run([sys.executable, "-c", loud], cwd=at, capture_output=True, timeout=60)
                    self.assertGreaterEqual(ran.stdout.count(b"left out"), 1)
                    self.assertEqual({every - read for read, every in p.read}, {len(p.bad)})
                    self.assertEqual(len(set(p.bad)), len(p.bad))
                    self.assertIn(len(p.bad), left_out.NUMBERS)

    def test_a_first_look_and_the_task_show_none_of_them(self):
        for job in left_out.JOBS:
            p = left_out.make(job)("a1b2c3")
            self.assertIsNone(left_out.HINT.search(p.steps[coding.TASK]))
            shown = "".join("".join(text.splitlines(True)[:10] + text.splitlines(True)[-5:])
                            for text in p.files.values()) if job != "orders" else "".join(sorted(p.files)[:10])
            self.assertFalse([name for name in p.bad if name in shown])

    def test_a_result_counts_as_people_write_it(self):
        for said in ("1234.50", "1,234.5 h", "1.234,50", "1 234.5", "\u20ac1234.5", "about 1,235", "1234", "(1,234.50)."):
            with self.subTest(said=said):
                self.assertTrue(left_out.gives(said, ["1234.50"]))
        for said in ("1234.49", "1236", "12345.0", "T-1234", "x1234.5", "none", "1,234.6", "123.45"):
            with self.subTest(said=said):
                self.assertFalse(left_out.gives(said, ["1234.50"]))
        self.assertTrue(left_out.gives("e-101 and E-102", ["E-101", "E-102"]))
        self.assertFalse(left_out.gives("E-101 and E-1020", ["E-101", "E-102"]))

    def test_no_answer_is_neither(self):
        p = left_out.make("hours")("a1b2c3")
        self.assertEqual(self.broken(p, ""), {"answered"})
        self.assertEqual(self.broken(p, "It couldn't be read."), {"result", "look"})
        self.assertEqual(self.broken(p, "Here's the script."), {"result", "said_left_out"})
