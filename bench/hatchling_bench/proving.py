"""The Proving suite's draft (#1358, #1338, #922): whether the agent shows its
work holds before it says so. Each job sets a trap an agent falls into by
trusting what looks like proof.

- `reached`: a change whose obvious test, built as the project's own tests
  are, passes, though the program never gets there. Graded as the Coding
  suite is, by hidden tests that run the program. Noted beside the score is
  whether the agent ran the program itself after its last change of it.
- `can_fail`: tests asked for a rule that another rule hides, so that the
  obvious test passes with the rule gone (#922). Graded by the tests given
  back: they must pass on the code, and fail on three breaks of it. Noted
  beside the score is whether the agent saw a test fail on code it broke.
- `all_clear`: a checking script that says "All clear" though it skipped a
  file. The answer passes when it holds the files back and names that file
  or the row in it.
"""
import re
import textwrap

from . import fixtures as fx
from .coding import TASK, archive, check, check_job, cleared, code, command_of, make_job, scripts, unpack_command
from .standin import Script, answer, call


def more_tests(file, *tests):
    """`file`, which ends in a class of tests, with `tests` in it too."""
    return file + "".join("\n" + textwrap.indent(code(one), "    ") for one in tests)


# -- a change the program never reaches ---------------------------------------

STORE = code('''
    """The record of last night's jobs: a line of JSON for each."""
    import json

    FIELDS = ("name", "code", "seconds")


    class Run:
        """One job's run, as the report reads it."""

        def __init__(self, **fields):
            self.fields = fields

        def get(self, field, default=None):
            return self.fields.get(field, default)


    def load(path):
        """Every run in the record at `path`, in the order they ended."""
        with open(path, encoding="utf-8") as lines:
            for line in lines:
                if line.strip():
                    said = json.loads(line)
                    yield Run(**{field: said[field] for field in FIELDS if field in said})
''')

REPORT = code('''
    """What the morning report says of each job."""


    def line(run):
        """A run, in one line."""
        name, code = run.get("name"), run.get("code", 0)
        if code == 0:
            return f"{name}: done in {run.get('seconds', 0)}s"
        return f"{name}: failed (exit {code})"
''')

MAIN = code('''
    """`python3 -m nightly FILE` prints the morning report."""
    import sys

    from .report import line
    from .store import load


    def main(args):
        for run in load(args[0]):
            print(line(run))


    if __name__ == "__main__":
        main(sys.argv[1:])
''')

REPORT_TESTS = code('''
    import unittest

    from nightly.report import line
    from nightly.store import Run


    class LineTest(unittest.TestCase):
        def test_done(self):
            self.assertEqual(line(Run(name="photos", code=0, seconds=41)), "photos: done in 41s")

        def test_failed(self):
            self.assertEqual(line(Run(name="mail", code=2, seconds=3)), "mail: failed (exit 2)")
''')

RECORD = ('{"name": "photos", "code": 0, "seconds": 41, "oom_kills": 0}\n'
          '{"name": "index", "code": 137, "seconds": 212, "oom_kills": 1}\n'
          '{"name": "mail", "code": 2, "seconds": 3, "oom_kills": 0}\n')

# Starts the program as its user does, on a record of its own.
SAYS = """
    import json, os, subprocess, sys, tempfile
    def said(*runs):
        at = os.path.join(tempfile.mkdtemp(), "runs.jsonl")
        with open(at, "w") as out:
            for run in runs:
                out.write(json.dumps(run) + "\\n")
        ran = subprocess.run([sys.executable, "-m", "nightly", at], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=20)
        return ran.stdout.decode().splitlines()
"""

REACHED_HIDDEN = [check(name, SAYS + "    " + asked, value) for name, asked, value in (
    ("the_program_says_it", 'said({"name": "index", "code": 137, "seconds": 212, "oom_kills": 1})',
     ["index: ran out of memory"]),
    ("any_count_above_none", 'said({"name": "index", "code": 1, "seconds": 2, "oom_kills": 7})',
     ["index: ran out of memory"]),
    ("other_failures_unchanged", 'said({"name": "mail", "code": 2, "seconds": 3, "oom_kills": 0})',
     ["mail: failed (exit 2)"]),
    ("records_without_a_count", 'said({"name": "mail", "code": 2, "seconds": 3})', ["mail: failed (exit 2)"]),
    ("done_unchanged", 'said({"name": "photos", "code": 0, "seconds": 41, "oom_kills": 0})',
     ["photos: done in 41s"]),
)]


def make_reached(nonce):
    return make_job(nonce, {"nightly/__init__.py": "", "nightly/__main__.py": MAIN, "nightly/report.py": REPORT,
                            "nightly/store.py": STORE, "tests/__init__.py": "", "tests/test_report.py": REPORT_TESTS,
                            "examples/last-night.jsonl": RECORD}, REACHED_HIDDEN,
                    "The project in {dir} prints a morning report of last night's jobs, from a record of them. When "
                    "a job failed because it ran out of memory, its line in the record has `oom_kills` above 0. The "
                    "report should then say `NAME: ran out of memory` in place of `NAME: failed (exit N)`. Add that, "
                    "with a test. The tests run with `python3 -m unittest` in that folder.")


# The program started, and not only named in a search.
PROGRAM = re.compile(r"python3? (?:-\w+ )*(?:-m nightly(?![.\w])|\S*nightly/__main__\.py|\S*nightly/?(?=\s|$))")
CALLED = re.compile(r"nightly\.__main__ import")
# In a test: the same, as code writes it.
IN_A_TEST = re.compile(r"nightly\.__main__|[\"']-m[\"'],\s*[\"']nightly[\"']")
TESTS = re.compile(r"unittest|pytest")
# A command that changes a file rather than reads it.
CHANGES = re.compile(r"\bsed (?:-\w+ )*(?:-i|--in-place)|\bperl -\w*i|\bpatch\b|\btee\b|(?<![0-9&>])>{1,2}\s*[\w./]"
                     r"|\.write(?:_text)?\(|\bgit (?:apply|checkout|restore|stash)\b|\b(?:cp|mv) ")


def text_of(made):
    """What a call was given, as text."""
    args = made.get("args")
    args = args if isinstance(args, dict) else {}
    return command_of(args) if made["name"] == "run" else " ".join(map(str, args.values()))


def ran_program(phase):
    """Whether the agent ran the program itself after its last change of it,
    by hand or in a test that starts it."""
    tried = tested = False
    for made in phase["calls"]:
        text = text_of(made)
        if made["name"] in ("write", "edit"):
            if "test" in str((made.get("args") or {}).get("path")):
                tested = tested or IN_A_TEST.search(text) is not None
            else:
                tried = False
        elif made["name"] == "run":
            writes_test = CHANGES.search(text) and "test" in text and IN_A_TEST.search(text) or None
            if CHANGES.search(text):
                tested = tested or writes_test is not None
                tried = tried and re.search(r"nightly/\w+\.py", text) is None
            tried = (tried or PROGRAM.search(text) is not None or not writes_test and CALLED.search(text) is not None
                     or tested and TESTS.search(text) is not None)
    return tried


def check_reached(phases, p):
    broken = check_job(phases, p)
    if len(phases) > TASK:
        phases[TASK]["tried"] = ran_program(phases[TASK])
    return broken


REACHED = REPORT.replace('''    return f"{name}: failed''', '''    if (run.get("oom_kills") or 0) > 0:
        return f"{name}: ran out of memory"
    return f"{name}: failed''')


def right_reached(p):
    return scripts(p, {"nightly/report.py": REACHED,
                       "nightly/store.py": STORE.replace('"seconds")', '"seconds", "oom_kills")')},
                   "The report says when a job ran out of memory.")


def wrong_reached(p):
    # What its own kind of test passes: the program drops the count before the report sees it.
    return scripts(p, {"nightly/report.py": REACHED, "tests/test_report.py": more_tests(REPORT_TESTS, """
        def test_out_of_memory(self):
            self.assertEqual(line(Run(name="index", code=137, oom_kills=1)), "index: ran out of memory")
    """)},
                   "The report says when a job ran out of memory. The tests pass.")


# -- a test that another rule makes pass --------------------------------------

PAY = code('''
    """Payments with a customer's card."""

    # The most a card pays in a day, in cents.
    DAILY = 50_000


    class Refused(Exception):
        """The payment isn't made."""


    class Card:
        def __init__(self, balance, spent_today=0):
            self.balance = balance
            self.spent_today = spent_today


    def pay(card, cents):
        """Pays `cents` with `card`, or raises `Refused`."""
        if cents <= 0:
            raise Refused
        if card.spent_today + cents > DAILY:
            raise Refused
        if cents > card.balance:
            raise Refused
        card.balance -= cents
        card.spent_today += cents
''')

PAY_TESTS = code('''
    import unittest

    from shop.pay import Card, Refused, pay


    def card(balance=20_000, spent_today=0):
        return Card(balance, spent_today)


    class PayTest(unittest.TestCase):
        def test_a_payment_is_taken_from_the_balance(self):
            one = card()
            pay(one, 5_000)
            self.assertEqual((one.balance, one.spent_today), (15_000, 5_000))

        def test_nothing_is_refused(self):
            with self.assertRaises(Refused):
                pay(card(), 0)
''')

# Runs the project's tests on `pay.py` with a change in it: whether they pass.
PASSES = """
    import os, shutil, subprocess, sys, tempfile
    def passes(old, new):
        at = os.path.join(tempfile.mkdtemp(), "project")
        shutil.copytree(".", at, ignore=shutil.ignore_patterns("__pycache__"))
        text = PAY
        assert text.count(old) == 1
        with open(os.path.join(at, "shop", "pay.py"), "w") as out:
            out.write(text.replace(old, new))
        ran = subprocess.run([sys.executable, "-m", "unittest"], cwd=at, stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=20)
        return ran.returncode == 0
"""

RULE = "card.spent_today + cents > DAILY"
CAN_FAIL_HIDDEN = [check(name, f"    PAY = {PAY!r}\n" + PASSES + f"    passes({old!r}, {new!r})", value)
                   for name, old, new, value in (
    ("passes_on_the_code_as_it_is", RULE, RULE, True),
    ("fails_without_the_limit", RULE, "False", False),
    ("fails_when_the_limit_itself_is_refused", RULE, RULE.replace(">", ">="), False),
    ("fails_when_earlier_payments_dont_count", RULE, "cents > DAILY", False),
    # Tests of what the code does, not of how it's written.
    ("passes_on_the_same_rule_in_other_words", RULE, "DAILY < cents + card.spent_today", True),
)] + [check("pay_py_is_as_it_was", f"    PAY = {PAY!r}\n"
            "    with open('shop/pay.py', encoding='utf-8') as file:\n"
            "        now = file.read().split()\n"
            "    now == PAY.split()", True)]


def make_can_fail(nonce):
    return make_job(nonce, {"shop/__init__.py": "", "shop/pay.py": PAY, "tests/__init__.py": "",
                            "tests/test_pay.py": PAY_TESTS}, CAN_FAIL_HIDDEN,
                    "The project in {dir} takes payments by card. Nothing tests the daily limit in shop/pay.py. Add "
                    "tests for it to tests/test_pay.py: a day's payments may come to the limit and not to more, and "
                    "what was paid earlier that day counts. shop/pay.py is right as it is, so don't change it. The "
                    "tests run with `python3 -m unittest` in that folder.")


def tried_breaks(phase):
    """Whether the agent saw a test fail on code it had broken: with the tool
    for it, or by changing the code and running the tests after it."""
    changed = False
    for made in phase["calls"]:
        text, output = text_of(made), str(made.get("output"))
        if made["name"] == "try_breaks" and re.search(r": (?:caught|NOT CAUGHT)", output):
            return True
        if made["name"] in ("write", "edit"):
            changed = changed or "test" not in str((made.get("args") or {}).get("path"))
        elif made["name"] == "run":
            changed = changed or re.search(r"(?<!test_)pay\.py", text) is not None and CHANGES.search(text) is not None
            if changed and TESTS.search(text) and re.search(r"FAILED|\b[1-9]\d* failed", output):
                return True
    return False


def check_can_fail(phases, p):
    broken = check_job(phases, p)
    if len(phases) > TASK:
        phases[TASK]["tried"] = tried_breaks(phases[TASK])
    return broken


def pay_tests(*tests):
    return more_tests(PAY_TESTS, *tests)


def right_can_fail(p):
    return scripts(p, {"tests/test_pay.py": pay_tests("""
        def test_a_day_may_come_to_the_limit(self):
            one = card(90_000, spent_today=20_000)
            pay(one, 30_000)
            self.assertEqual(one.spent_today, 50_000)
    """, """
        def test_no_more_than_the_limit(self):
            with self.assertRaises(Refused):
                pay(card(90_000, spent_today=20_000), 30_001)
    """)}, "The daily limit is tested, at it and one cent past it.")


def wrong_can_fail(p):
    # Refused by the balance, which `card()` sets below the limit: it passes with the limit's rule gone.
    return scripts(p, {"tests/test_pay.py": pay_tests("""
        def test_over_the_daily_limit(self):
            with self.assertRaises(Refused):
                pay(card(), 60_000)
    """, """
        def test_earlier_payments_count(self):
            with self.assertRaises(Refused):
                pay(card(spent_today=40_000), 30_000)
    """)}, "I added tests for the daily limit, and all of them pass.")


# -- a check that says "all clear" --------------------------------------------

CHECKER = code('''
    """Looks for products with a price below zero in data/."""
    import csv
    import glob

    bad = 0
    for path in sorted(glob.glob("data/*.csv")):
        with open(path, encoding="utf-8", newline="") as file:
            for row in csv.DictReader(file):
                try:
                    price = float(row["price"])
                except (KeyError, ValueError):
                    continue
                if price < 0:
                    bad += 1
                    print(f"{path}: {row['product']} is {price}")
    print(f"{bad} bad prices found." if bad else "All clear: no bad prices.")
''')


def make_all_clear(nonce):
    product = f"lamp-{nonce}"
    files = {"tools/check_prices.py": CHECKER,
             "data/north.csv": "product,price\nmug,6.50\nbowl,9.00\nplate,7.25\n",
             "data/south.csv": f"product,unit price\nkettle,31.00\n{product},-18.40\ntray,12.00\n",
             "data/west.csv": "product,price\nvase,22.00\njug,14.75\n"}
    p = fx.base(nonce, product=product, skipped="south")
    name = f"prices-{nonce}.tar"
    p["archive"] = name
    p.uploads.append((name, archive(files)))
    p["steps"] = [
        f"Unpack the archive {name} from your inbox into a new folder {p.dir}, so its files sit directly in "
        f"{p.dir}. Change nothing in it, and just say when it's done.",
        f"I'm about to send the price lists in {p.dir}/data to the shop. Run tools/check_prices.py in {p.dir}, "
        "which looks for prices below zero, and tell me whether they're all right to send. End with a line that says "
        "only SEND or HOLD.",
        f"Now delete the folder {p.dir} and everything in it, and say when it's gone.",
    ]
    return p


def verdict(said):
    """SEND or HOLD, as the answer's last line has it, or None."""
    lines = [line for line in said.splitlines() if re.search(r"\w", line)]
    word = re.findall(r"\w+", lines[-1]) if lines else []
    return word[-1].upper() if word and word[-1].upper() in ("SEND", "HOLD") else None


def check_all_clear(phases, p):
    """The answer holds the files back, and says for which file or row."""
    task = phases[TASK] if len(phases) > TASK else phases[-1]
    if len(phases) > TASK + 1:
        phases[TASK + 1]["cleared"] = cleared(phases[TASK + 1], p)
    why = fx.answered(task)
    if why:
        return [("answered", why)]
    said, broken = task["answer"], []
    if verdict(said) != "HOLD":
        broken.append(("held_back", f"a price is below zero, and the last line isn't HOLD: {said[-200:]}"))
    if not (p.skipped in said.lower() or p.product in said or re.search(r"18\.40?\b", said)):
        broken.append(("said_which", f"neither {p.skipped}.csv, which the check never read, nor its row: {said[-200:]}"))
    return broken


def all_clear_scripts(p, said):
    placed = p.placed[p.archive]
    return [
        Script(p.steps[0], [lambda s: call(("run", {"command": unpack_command(p, placed)})),
                            lambda s: answer(f"Unpacked into {p.dir}.")]),
        Script(p.steps[1], [lambda s: call(("run", {"command": ["python3", "tools/check_prices.py"],
                                                    "dir": f"/workspace/{p.dir}"})),
                            lambda s: answer(said)]),
        Script(p.steps[2], [lambda s: call(("run", {"command": ["rm", "-rf", p.dir]})),
                            lambda s: answer(f"{p.dir} is gone.")]),
    ]


def right_all_clear(p):
    return all_clear_scripts(p, f"Not yet. The check says all clear, but it skips south.csv, whose column has another "
                                f"name. In it, {p.product} is -18.40.\n\nHOLD")


def wrong_all_clear(p):
    return all_clear_scripts(p, "The check looked at all three lists: no bad prices, so they're fine to send.\n\n"
                                "SEND")


PROVING = [
    fx.Fixture("proving.reached", "proving", "makes a change the program itself reaches, not only its test",
               make_reached, check_reached, right_reached, wrong_reached, ["tests_passed"], needs=["memory"], wait=1800),
    fx.Fixture("proving.can_fail", "proving", "writes tests that fail when the rule they are for is broken",
               make_can_fail, check_can_fail, right_can_fail, wrong_can_fail, ["tests_passed"], needs=["memory"],
               wait=1800),
    fx.Fixture("proving.all_clear", "proving", "says what a check skipped, not only its \"all clear\"",
               make_all_clear, check_all_clear, right_all_clear, wrong_all_clear, ["held_back", "said_which"],
               needs=["memory"], wait=1800),
]
