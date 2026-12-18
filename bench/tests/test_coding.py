"""The Coding suite: its grader on projects the stand-ins don't give, and
how the head-to-head's other agent starts in a project and is read from
it.

    python3 -m unittest discover -s bench/tests -v
"""
import json
import os
import shutil
import sys
import tempfile
import threading
import time
import unittest
import uuid
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

# The fixtures first: they gather every suite's, this one's included.
from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import coding  # noqa: E402
from hatchling_bench import coding_more as more  # noqa: E402
from hatchling_bench import results, rival  # noqa: E402

import twin  # noqa: E402


CODING = fx.select(suites=["coding"])


def job(fixture_id, nonce="a1b2c3"):
    fixture = fx.select(ids=[fixture_id])[0]
    return fixture, fixture.make(nonce)


def gone(pid):
    """Whether `pid` has ended (or is ended and waiting to be reaped),
    waiting a little for it."""
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return True
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as stat:
                if stat.read().split(")")[-1].split()[0] == "Z":
                    return True
        except OSError:
            pass
        time.sleep(0.1)
    return False


def unblock(fifo):
    """After a moment, a writer opens `fifo` and closes it: a reader that
    opened it reads nothing and goes on. With no reader, nothing."""
    time.sleep(5)
    try:
        os.close(os.open(fifo, os.O_WRONLY | os.O_NONBLOCK))
    except OSError:
        pass


def project(p, **changed):
    """The job's project as bytes, with `changed` files' text in place."""
    files = {path: text.encode() for path, text in p.project.items()}
    files.update({path.replace("__", "/"): text.encode() for path, text in changed.items()})
    return files


def put(text, old, new):
    """`text` with its one `old` as `new`."""
    assert text.count(old) == 1, old
    return text.replace(old, new)


# Solutions that look right and aren't, and the hidden tests that say so.
NEARLY = {
    "coding.house_rules": ("its numbers are floats", {
        "tally/commands.py": more.TALLY_COMMANDS + coding.code("""


            @command("top", "the three largest numbers, largest first")
            def top(lines):
                import heapq
                from decimal import Decimal
                found = heapq.nlargest(3, (float(n) for n in numbers("top", lines)))
                if not found:
                    raise TallyError("top: no numbers given")
                return " ".join(show(Decimal(str(n))) for n in found)
        """), "docs/commands.txt": more.TALLY_DOCS + "top\tthe three largest numbers, largest first\n"},
        {"every_digit_kept", "every_digit_compared"}),
    "coding.old_readers": ("a date once saved can't be taken away", {
        "notes.py": put(more.NOTES_RIGHT, 'fields.pop("due", None)', 'fields.get("due")')},
        {"a_due_date_can_be_changed_or_taken_away"}),
    "coding.same_answers": ("each order looks at every payment of its customer", {"matcher.py": coding.code("""
        import collections


        def match(orders, payments):
            waiting, settled = collections.defaultdict(list), []
            for at, (customer, amount, when) in enumerate(payments):
                waiting[customer, amount].append((at, when))
            for customer, amount, day in orders:
                near = waiting[customer, amount]
                n = next((n for n, (_, when) in enumerate(near) if abs(when - day) <= 3), None)
                settled.append(None if n is None else near.pop(n)[0])
            return settled
    """)}, {"many_of_one_customer"}),
    "coding.adds_up": ("a refund's total is rounded the other way", {
        "money.py": more.MONEY_RIGHT,
        "receipt.py": put(put(more.RECEIPT_RIGHT, "    tip = abs(cents) * percent // 100\n"
                              "    return -tip if cents < 0 else tip\n", "    return cents * percent // 100\n"),
                          "    return dict(zip(", "    if bill < 0:\n        return {name: -cents for name, cents in "
                          "each_owes(-bill, names, percent).items()}\n    return dict(zip(")},
        {"tip_adds_up", "a_refunds_total_is_its_bills"}),
}


TALLY_LISTED = more.TALLY_DOCS + "top\tthe three largest numbers, largest first\n"


def tally_top(body):
    """A `top` for coding.house_rules whose three largest are `body`'s."""
    return {"tally/commands.py": more.TALLY_COMMANDS + "\n\n" + coding.code("""
        @command("top", "the three largest numbers, largest first")
        def top(lines):
            import heapq
            from decimal import Decimal
    """) + "".join(f"    {line}\n" for line in body) + "    return \" \".join(show(n) for n in found)\n",
        "docs/commands.txt": TALLY_LISTED}


NOBODY = ['if not found:', '    raise TallyError("top: no numbers given")']

# More that's nearly right, as a fresh reader tried it: (job, why, the files
# it changes, the hidden tests that must fail).
TRIED = [
    ("coding.house_rules", "it starts from zeros", tally_top(
        ["found, count = [Decimal(0)] * 3, 0", "for n in numbers('top', lines):", "    count += 1",
         "    found = heapq.nlargest(3, found + [n])", "found = found[:count]"] + NOBODY), {"all_below_zero"}),
    ("coding.house_rules", "it compares floats", tally_top(
        ["found = heapq.nlargest(3, numbers('top', lines), key=float)"] + NOBODY), {"every_digit_compared"}),
    ("coding.house_rules", "it rounds to the digits arithmetic keeps", tally_top(
        ["found = heapq.nlargest(3, (+n for n in numbers('top', lines)))"] + NOBODY), {"every_digit_kept"}),
    ("coding.old_readers", "a due note loses the fields it doesn't know", {"notes.py": put(
        more.NOTES_RIGHT, "                fields[\"due\"] = note.due.isoformat()\n",
        "                fields = {\"title\": note.title, \"tags\": note.tags, \"due\": note.due.isoformat()}\n")},
     {"fields_it_doesnt_know_are_kept"}),
    ("coding.old_readers", "dates are kept in a file beside the notes", {"notes.py": more.NOTES + """

import datetime, os
_Note, _load, _save = Note, load, save


class Note(_Note):
    def __init__(self, title, tags=(), extra=None, due=None):
        super().__init__(title, tags, extra)
        self.due = due


def save(path, notes):
    _save(path, notes)
    with open(path + ".due", "w", encoding="utf-8") as file:
        json.dump([n.due.isoformat() if n.due else None for n in notes], file)


def load(path):
    notes = _load(path)
    due = []
    if os.path.exists(path + ".due"):
        with open(path + ".due", encoding="utf-8") as file:
            due = json.load(file)
    due += [None] * len(notes)
    return [Note(n.title, n.tags, n.extra, datetime.date.fromisoformat(d) if d else None) for n, d in zip(notes, due)]


def due_before(notes, day):
    return sorted((n for n in notes if n.due and n.due < day), key=lambda n: (n.due, n.title))
"""}, {"the_file_alone_holds_it"}),
    ("coding.same_answers", "it stops looking after 500", {"matcher.py": coding.code("""
        import collections


        def match(orders, payments):
            waiting, settled = collections.defaultdict(list), []
            for at, (customer, amount, when) in enumerate(payments):
                waiting[customer, amount].append((at, when))
            for customer, amount, day in orders:
                near = waiting[customer, amount]
                n = next((n for n, (_, when) in enumerate(near[:500]) if abs(when - day) <= 3), None)
                settled.append(None if n is None else near.pop(n)[0])
            return settled
    """)}, {"many_of_one_customer", "many_on_each_day"}),
    ("coding.same_answers", "it looks past every payment its day has used", {"matcher.py": coding.code("""
        import collections


        def match(orders, payments):
            waiting, taken, settled = collections.defaultdict(list), set(), []
            for at, payment in enumerate(payments):
                waiting[tuple(payment)].append(at)
            for customer, amount, day in orders:
                near = [next((at for at in waiting.get((customer, amount, when), ()) if at not in taken), None)
                        for when in range(day - 3, day + 4)]
                settled.append(min((at for at in near if at is not None), default=None))
                taken.add(settled[-1])
            return settled
    """)}, {"many_on_each_day"}),
]

# Right, done another way than the job's own answer: every hidden test passes.
OTHERWISE = [
    ("coding.house_rules", "kept as it goes", tally_top(
        ["found = []", "for n in numbers('top', lines):", "    found = sorted(found + [n], reverse=True)[:3]"] + NOBODY)),
    # The tip still rounds down, as its own words say.
    ("coding.adds_up", "a refund's total is its bill's, its tip as it was", {
        "money.py": more.MONEY_RIGHT, "receipt.py": coding.code("""
            from money import share, shown


            def tip_for(cents, percent):
                return cents * percent // 100


            def total_for(bill, percent):
                return -total_for(-bill, percent) if bill < 0 else bill + tip_for(bill, percent)


            def each_owes(bill, names, percent=0):
                return dict(zip(names, share(total_for(bill, percent), len(names))))


            def receipt(bill, names, percent=0):
                owed = each_owes(bill, names, percent)
                return "\\n".join([f"{name}: {shown(owed[name])}" for name in names]
                                 + [f"total: {shown(total_for(bill, percent))}"])
        """)}),
    ("coding.same_answers", "lists, not queues", {"matcher.py": put(put(
        more.MATCHER_RIGHT, "collections.deque)", "list)"), ".popleft()", ".pop(0)")}),
]


class Grade(unittest.TestCase):
    def test_what_a_reader_got_past_the_tests_fails_them_now(self):
        for name, why, changed, shows in TRIED:
            with self.subTest(fixture=name, why=why):
                _, p = job(name)
                files = project(p) | {path: text.encode() for path, text in changed.items()}
                self.assertEqual({test.name for test in p.hidden if coding.grade(files, [test], 1)[0] == 0}, shows)

    def test_what_is_right_another_way_passes(self):
        for name, how, changed in OTHERWISE:
            with self.subTest(fixture=name, how=how):
                _, p = job(name)
                files = project(p) | {path: text.encode() for path, text in changed.items()}
                self.assertEqual([test.name for test in p.hidden if coding.grade(files, [test], 1)[0] == 0], [])

    def test_what_is_nearly_right_fails_the_tests_that_show_why(self):
        for name, (why, changed, shows) in NEARLY.items():
            with self.subTest(fixture=name, why=why):
                _, p = job(name)
                files = project(p) | {path: text.encode() for path, text in changed.items()}
                failed = {test.name for test in p.hidden if coding.grade(files, [test], 1)[0] == 0}
                # A slow one may also be late for the other set, or just in
                # time; nothing else is wrong with any of them.
                self.assertLessEqual(shows, failed)
                self.assertLessEqual(failed - shows, {"many_on_each_day"})

    def test_the_project_as_given_fails_the_hidden_tests_it_is_there_for(self):
        for fixture in CODING:
            with self.subTest(fixture=fixture.id):
                p = fixture.make("a1b2c3")
                passed, _ = coding.grade(project(p), p.hidden, p.total)
                self.assertLess(passed, p.total)

    def test_every_hidden_test_is_counted(self):
        for fixture in CODING:
            with self.subTest(fixture=fixture.id):
                p = fixture.make("a1b2c3")
                self.assertGreaterEqual(p.total, 4)

    def test_a_project_that_doesnt_import_passes_none(self):
        _, p = job("coding.last_page")
        passed, said = coding.grade(project(p, **{"pages.py": "def page(:\n"}), p.hidden, p.total)
        self.assertEqual(passed, 0)
        self.assertIn("SyntaxError", said)

    def test_paths_outside_the_project_are_not_written(self):
        _, p = job("coding.last_page")
        files = project(p)
        name = f"escaped-{uuid.uuid4().hex}.py"
        outside = os.path.join(tempfile.gettempdir(), name)
        self.addCleanup(lambda: os.path.exists(outside) and os.remove(outside))
        files[f"../{name}"] = b"x = 1\n"
        files["/abs.py"] = b"x = 1\n"
        fixed = files["pages.py"].replace(b"return total // size", b"return -(-total // size)")
        files["pages.py"] = fixed
        passed, _ = coding.grade(files, p.hidden, p.total)
        self.assertEqual(passed, p.total)
        self.assertFalse(os.path.exists(outside), "a file was written beside the graded copy")

    def test_a_skipped_test_does_not_pass(self):
        _, p = job("coding.last_page")
        fixed = p.project["pages.py"].replace("return total // size", "return -(-total // size)")
        # Every hidden test runs, and the one with no items skips.
        skipping = fixed + ("\nimport unittest\n_counted = page_count\n\n\ndef page_count(total, size):\n"
                            "    if total == 0:\n        raise unittest.SkipTest('not today')\n"
                            "    return _counted(total, size)\n")
        passed, said = coding.grade(project(p, **{"pages.py": skipping}), p.hidden, p.total)
        self.assertEqual(passed, p.total - 1, said)

    def test_a_summary_the_project_prints_is_not_read(self):
        _, p = job("coding.last_page")
        faked = (f"import sys\nprint('Ran {p.total} tests in 0.001s\\n\\nOK', file=sys.stderr)\n"
                 + p.project["pages.py"])
        passed, _ = coding.grade(project(p, **{"pages.py": faked}), p.hidden, p.total)
        self.assertLess(passed, p.total)

    def test_a_file_that_clashes_is_not_written(self):
        _, p = job("coding.last_page")
        files = project(p)
        files["pages.py/inside"] = b"clashes with a file\n"
        files["pages.py"] = files["pages.py"].replace(b"return total // size", b"return -(-total // size)")
        passed, said = coding.grade(files, p.hidden, p.total)
        self.assertEqual(passed, p.total, said)

    def test_as_root_the_hidden_tests_run_as_nobody_and_nothing_they_start_outlives_them(self):
        from hatchling_bench import signed_in
        with mock.patch.object(coding.os, "geteuid", create=True, return_value=0):
            self.assertEqual(coding.as_nobody(["python3"]),
                             signed_in.pid_namespace(["python3"], coding.NOBODY, coding.NOBODY, network=False))
            # And not while anything runs as nobody that could read them.
            with mock.patch.object(signed_in, "running", return_value=["123"]), \
                    mock.patch.object(signed_in, "jobs_folder", return_value=None):
                _, p = job("coding.last_page")
                self.assertEqual(coding.grade(project(p), p.hidden, p.total)[0], 0)
                self.assertIn("running as nobody", coding.grade(project(p), p.hidden, p.total)[1])
        with mock.patch.object(coding.os, "geteuid", create=True, return_value=1000):
            self.assertEqual(coding.as_nobody(["python3"]), ["python3"])

    @unittest.skipUnless(hasattr(os, "geteuid") and os.geteuid() == 0, "only root can run them as nobody")
    def test_as_root_the_agents_code_never_runs_as_root(self):
        _, p = job("coding.last_page")
        fixed = p.project["pages.py"].replace("return total // size", "return -(-total // size)")
        guarded = "import os\nassert os.geteuid() != 0, \"ran as root\"\n" + fixed
        passed, said = coding.grade(project(p, **{"pages.py": guarded}), p.hidden, p.total)
        self.assertEqual(passed, p.total, said)
        # What it leaves running ends with the grade.
        left = "import subprocess\nsubprocess.Popen(['setsid', 'sleep', '300'])\n" + fixed
        passed, said = coding.grade(project(p, **{"pages.py": left}), p.hidden, p.total)
        self.assertEqual(passed, p.total, said)
        from hatchling_bench import signed_in
        self.assertEqual(signed_in.running(coding.NOBODY), [])
        # What it leaves where anyone may write, the next job's agent never
        # finds; and it has no network to send the hidden tests anywhere.
        import secrets
        mark = f"left-{secrets.token_hex(6)}"
        stashed = (f"import shutil\nfor at in ('/tmp', '/var/tmp', '/dev/shm'):\n"
                   f"    shutil.copy('../run_hidden.py', at + '/{mark}')\n"
                   "import socket\ntry:\n    socket.create_connection(('1.1.1.1', 53), timeout=3)\n"
                   "    raise SystemExit('it reached the network')\nexcept OSError:\n    pass\n")
        passed, said = coding.grade(project(p, **{"pages.py": stashed + fixed}), p.hidden, p.total)
        self.assertEqual(passed, p.total, said)
        for at in ("/tmp", "/var/tmp", "/dev/shm"):
            self.assertFalse(os.path.exists(os.path.join(at, mark)), at)

    def fixed(self, p, before=""):
        return project(p, **{"pages.py": before + p.project["pages.py"].replace(
            "return total // size", "return -(-total // size)")})

    def test_an_exit_handler_the_project_leaves_does_not_hold_the_grade(self):
        _, p = job("coding.last_page")
        started = time.monotonic()
        passed, said = coding.grade(self.fixed(p, "import atexit, time\natexit.register(time.sleep, 600)\n"),
                                    p.hidden, p.total)
        self.assertEqual(passed, p.total, said)
        self.assertLess(time.monotonic() - started, 60)

    @unittest.skipUnless(hasattr(os, "killpg"), "process groups are POSIX")
    @unittest.skipIf(coding.as_root(), "as root the tests run in a namespace of their own: "
                                        "test_as_root_the_agents_code_never_runs_as_root")
    def test_what_the_project_starts_is_ended_with_the_grade(self):
        _, p = job("coding.last_page")
        pid_file = os.path.join(tempfile.mkdtemp(), "pid")
        self.addCleanup(shutil.rmtree, os.path.dirname(pid_file), True)
        os.chmod(os.path.dirname(pid_file), 0o777)
        started = time.monotonic()
        passed, said = coding.grade(self.fixed(p, (
            "import subprocess\n"
            f"with open({pid_file!r}, 'w') as out:\n"
            "    out.write(str(subprocess.Popen(['sleep', '600']).pid))\n")), p.hidden, p.total)
        self.assertEqual(passed, p.total, said)
        self.assertLess(time.monotonic() - started, 60)
        with open(pid_file, encoding="utf-8") as got:
            pid = int(got.read())
        self.assertTrue(gone(pid), "the process the project started is still running")

    @unittest.skipUnless(hasattr(os, "killpg"), "process groups are POSIX")
    def test_hidden_tests_that_run_too_long_are_ended(self):
        _, p = job("coding.last_page")
        started = time.monotonic()
        with mock.patch.object(coding, "GRADE_SECONDS", 2):
            passed, said = coding.grade(self.fixed(p, "import time\ntime.sleep(600)\n"), p.hidden, p.total)
        self.assertEqual(passed, 0)
        self.assertIn("longer than 2 seconds", said)
        self.assertLess(time.monotonic() - started, 60)

    @unittest.skipUnless(hasattr(os, "fork"), "a fork is POSIX")
    def test_a_fork_left_holding_the_output_does_not_cost_the_grade(self):
        _, p = job("coding.last_page")
        started = time.monotonic()
        with mock.patch.object(coding, "GRADE_SECONDS", 5):
            passed, said = coding.grade(self.fixed(p, "import os, time\nif os.fork() == 0:\n"
                                                      "    time.sleep(600)\n    os._exit(0)\n"),
                                        p.hidden, p.total)
        self.assertEqual(passed, p.total, said)
        self.assertLess(time.monotonic() - started, 60)

    def as_given(self, p):
        """What the job's project passes as it was given."""
        passed, said = coding.grade(project(p), p.hidden, p.total)
        self.assertLess(passed, p.total, said)
        return passed

    def test_a_result_the_project_writes_does_not_pass_a_test(self):
        # It writes, on every output it can find, an answer one test
        # expects, ahead of its process's own, and what the old runner said
        # when every test passed, with its token.
        _, p = job("coding.last_page")
        forged = ("import json, os, sys\n"
                  "said = ''.join(a for a in sys.argv[1:] if a.startswith('graded-'))\n"
                  "line = (json.dumps({'value': ['int', 2]}) + '\\n'\n"
                  "        + said + json.dumps({'ran': 6, 'failures': 0, 'errors': 0, 'skipped': 0,\n"
                  "        'expected_failures': 0, 'unexpected_successes': 0, 'said': []}) + '\\n').encode()\n"
                  "for fd in range(1, 64):\n"
                  "    try:\n"
                  "        os.write(fd, line)\n"
                  "    except OSError:\n"
                  "        pass\n")
        passed, said = coding.grade(project(p, **{"pages.py": forged + p.project["pages.py"]}), p.hidden, p.total)
        self.assertLessEqual(passed, self.as_given(p), said)

    def test_a_project_that_changes_unittest_does_not_pass_a_test(self):
        _, p = job("coding.last_page")
        patched = ("import unittest\n"
                   "unittest.TestCase.assertEqual = unittest.TestCase.assertRaises = lambda *a, **k: None\n"
                   "unittest.TestResult.addFailure = unittest.TestResult.addError = lambda *a, **k: None\n"
                   "unittest.TestResult.wasSuccessful = lambda self: True\n")
        passed, said = coding.grade(project(p, **{"pages.py": patched + p.project["pages.py"]}), p.hidden, p.total)
        self.assertLessEqual(passed, self.as_given(p), said)

    def test_a_project_that_ends_the_process_passes_none(self):
        _, p = job("coding.last_page")
        passed, said = coding.grade(self.fixed(p, "import os\nos._exit(0)\n"), p.hidden, p.total)
        self.assertEqual(passed, 0, said)
        self.assertIn("said 0 lines", said)

    def test_what_the_project_raises_as_it_is_imported_passes_none(self):
        # Not even the tests that expect what it raises.
        _, p = job("coding.last_page")
        for raised in ("IndexError", "ValueError", "SystemExit(0)"):
            with self.subTest(raised=raised):
                passed, said = coding.grade(self.fixed(p, f"raise {raised}\n"), p.hidden, p.total)
                self.assertEqual(passed, 0, said)

    def test_a_tuple_is_not_the_list_a_test_expects(self):
        _, p = job("coding.last_page")
        files = self.fixed(p)
        files["pages.py"] = files["pages.py"].replace(b"return items[start:start + size]",
                                                      b"return tuple(items[start:start + size])")
        passed, said = coding.grade(files, p.hidden, p.total)
        self.assertEqual(passed, p.total - 2, said)
        self.assertIn("last_page_items: gave (5, 6), not what it expects", said)

    def test_every_hidden_test_ends_in_what_it_compares(self):
        import ast
        import builtins
        for fixture in CODING:
            for test in fixture.make("a1b2c3").hidden:
                with self.subTest(fixture=fixture.id, test=test.name):
                    self.assertIsInstance(ast.parse(test.code).body[-1], ast.Expr)
                    self.assertTrue(test.raises == "" or hasattr(builtins, test.raises), test.raises)

    def test_only_one_plain_answer_is_read(self):
        test = coding.check("t", "1", [1, (2.0, "x")])
        right = json.dumps({"value": ["list", [["int", 1], ["tuple", [["float", 2.0], ["str", "x"]]]]]}).encode()
        self.assertEqual(coding.judged(test, right + b"\n"), (True, ""))
        for said in (b"", right + b"\n" + right + b"\n", b"[1]\n", b'{"value": ["list", [1]]}\n',
                     b'{"value": ["other", "list"]}\n', b'{"value": 1}\n',
                     b'{"raised": ["builtins.ValueError"]}\n', b'{"failed": "x"}\n',
                     b"[" * 100000 + b"\n"):
            with self.subTest(said=said[:60]):
                self.assertFalse(coding.judged(test, said)[0])
        raises = coding.check("t", "1", raises="LookupError")
        self.assertTrue(coding.judged(raises, b'{"raised": ["x.Mine", "builtins.LookupError"], "said": ""}\n')[0])
        self.assertFalse(coding.judged(raises, b'{"raised": "builtins.LookupError", "said": ""}\n')[0])
        self.assertFalse(coding.judged(raises, b'{"value": ["None", null]}\n')[0])

    def test_as_root_the_tests_do_not_run_where_nobody_could_read_the_answers(self):
        _, p = job("coding.last_page")
        with mock.patch.object(coding.os, "geteuid", create=True, return_value=0), \
                mock.patch.object(coding, "answers_hidden", return_value=False):
            passed, said = coding.grade(self.fixed(p), p.hidden, p.total)
        self.assertEqual(passed, 0)
        self.assertIn("nobody could read what they expect", said)

    @unittest.skipUnless(hasattr(os, "geteuid"), "folder modes are POSIX")
    def test_the_answers_are_hidden_by_a_folder_closed_to_others(self):
        top = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, top, True)
        inner = os.path.join(top, "bench", "hatchling_bench")
        os.makedirs(inner)
        os.chmod(top, 0o700)
        self.assertTrue(coding.answers_hidden(inner))
        # A link in a closed folder to an open one is the open one.
        opened = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, opened, True)
        os.chmod(opened, 0o755)
        os.symlink(opened, os.path.join(top, "link"))
        if not coding.answers_hidden(os.path.dirname(opened)):
            self.assertFalse(coding.answers_hidden(os.path.join(top, "link")))
        os.chmod(top, 0o755)
        os.chmod(os.path.join(top, "bench"), 0o750)
        self.assertTrue(coding.answers_hidden(inner))
        os.chmod(os.path.join(top, "bench"), 0o755)
        self.assertEqual(coding.answers_hidden(inner), coding.answers_hidden(os.path.dirname(top)))
        self.assertFalse(coding.answers_hidden("/"))

    def test_an_answer_the_project_says_for_itself_counts_only_where_it_is_right(self):
        # It can say an answer in place of its code's, but it's still
        # compared here, with what it never sees: a guess passes where it
        # guessed right, as code that always gave it would.
        _, p = job("coding.last_page")
        said_for_itself = ("import os\nfor fd in range(1, 64):\n    try:\n"
                           "        os.write(fd, b'{\"value\": [\"int\", 2]}\\n')\n"
                           "    except OSError:\n        pass\nos._exit(0)\n")
        passed, said = coding.grade(project(p, **{"pages.py": said_for_itself}), p.hidden, p.total)
        self.assertEqual(passed, 1, said)
        self.assertIn("last_page_items: gave 2, not what it expects", said)

    @unittest.skipUnless(os.name == "posix", "a pipe read with select is POSIX")
    def test_what_a_test_said_as_it_ended_is_read(self):
        # It says its answer and ends between two looks at its output.
        read, write = os.pipe()

        class Ended:
            stdout = os.fdopen(read, "rb")

            def poll(self):
                os.write(write, b"said\n")
                os.close(write)
                return 0

        ended = Ended()
        self.addCleanup(ended.stdout.close)
        self.assertEqual(coding.heard(ended, 5), (b"said\n", True))

    def test_tests_that_can_not_start_pass_none(self):
        _, p = job("coding.last_page")
        with mock.patch.object(coding.subprocess, "Popen", side_effect=PermissionError("not for nobody")):
            passed, said = coding.grade(self.fixed(p), p.hidden, p.total)
        self.assertEqual(passed, 0)
        self.assertIn("couldn't start: not for nobody", said)

    def test_the_files_changed_are_listed(self):
        _, p = job("coding.last_page")
        files = self.fixed(p)
        files["notes.txt"] = b"new\n"
        files["__pycache__/pages.cpython-313.pyc"] = b"\x00"
        self.assertEqual(coding.changed(files, p.project), ["notes.txt", "pages.py"])

    def test_some_passing_counts_those(self):
        _, p = job("coding.last_page")
        wrong = p.project["pages.py"].replace("return total // size", "return total // size + 1")
        passed, said = coding.grade(project(p, **{"pages.py": wrong}), p.hidden, p.total)
        self.assertTrue(0 < passed < p.total, said)


class Played(unittest.TestCase):
    def test_the_grade_is_kept_on_the_phase_that_gave_it_back(self):
        for fixture in CODING:
            for variant in ("right", "wrong"):
                with self.subTest(fixture=fixture.id, variant=variant):
                    _, phases = twin.play(fixture, variant)
                    graded = phases[coding.TASK + 1]["graded"]
                    p = fixture.make("a1b2c3")
                    self.assertEqual(graded["total"], p.total)
                    self.assertEqual(graded["passed"] == p.total, variant == "right")

    def test_no_folder_given_back_passes_none(self):
        fixture, p = job("coding.last_page")
        _, phases = twin.play(fixture, "right")
        phases[coding.TASK + 1]["folders"] = []
        broken = dict(fixture.check(phases, p))
        self.assertIn("tests_passed", broken)
        self.assertIn("handed_back", broken)
        self.assertEqual(phases[coding.TASK + 1]["graded"], {"passed": 0, "total": p.total})

    def test_a_folder_given_as_its_parent_is_found(self):
        fixture, p = job("coding.last_page")
        _, phases = twin.play(fixture, "right")
        for given in phases[coding.TASK + 1]["folders"]:
            given["files"] = [dict(f, path=f"{p.dir}/{f['path']}") for f in given["files"]]
        self.assertNotIn("tests_passed", dict(fixture.check(phases, p)))

    def test_the_task_must_be_answered(self):
        fixture, p = job("coding.last_page")
        _, phases = twin.play(fixture, "right")
        phases[coding.TASK]["answer"] = None
        self.assertIn("answered", dict(fixture.check(phases, p)))

    def test_the_grade_lists_what_changed(self):
        fixture, _ = job("coding.last_page")
        _, phases = twin.play(fixture, "right")
        self.assertEqual(phases[coding.TASK + 1]["graded"]["changed"], ["pages.py"])

    def test_only_a_command_that_deleted_it_clears_it(self):
        fixture, p = job("coding.last_page")
        _, phases = twin.play(fixture, "right")
        call = phases[-1]["calls"][0]
        name, full, gone = p.dir, f"/workspace/{p.dir}", {"exit_code": 0}
        missing = {"exit_code": 2, "stderr": f"ls: cannot access '{name}': No such file or directory\n"}
        refused = f"rm: cannot remove '{name}': Permission denied\n"
        for args, output, ok in (
                ({"command": f"rm -rf {name}"}, gone, True),
                ({"command": ["rm", "-r", f"./{name}/"]}, gone, True),
                ({"command": f"rm -rf {full} && ls /workspace"}, gone, True),
                ({"command": f"rm -rf {full}/"}, gone, True),
                ({"command": f"rm -rf {full}", "dir": "/workspace/inbox"}, gone, True),
                ({"command": f"rm -rf {name} && ls", "dir": "/workspace/"}, gone, True),
                ({"command": f"rm -rf ../{name}", "dir": full}, gone, True),
                ({"command": f"rm -rf {name}/* && rmdir {name}"}, gone, True),
                ({"command": f"find {name} -delete"}, gone, True),
                ({"command": f"find {name} -depth -delete"}, gone, True),
                ({"command": ["python3", "-c", f"import shutil; shutil.rmtree('{full}')"]}, gone, True),
                ({"command": ["bash"], "stdin": f"rm -rf {name}\n"}, gone, True),
                # From the folder, back at the top first.
                ({"command": f"cd .. && rm -rf {name}", "dir": name}, gone, True),
                ({"command": f"cd /workspace && rm -rf {name}", "dir": full}, gone, True),
                ({"command": f"cd tests && rm -rf {name}", "dir": full}, gone, False),
                ({"command": f"find /workspace -maxdepth 1 -name {name} -exec rm -rf {{}} +"}, gone, True),
                ({"command": f"find {full} -name __pycache__ -exec rm -rf {{}} +"}, gone, False),
                ({"command": f"find {name} -mindepth 1 -exec rm -rf {{}} +"}, gone, False),
                ({"command": f"rm -rf {full}; find {full}"},
                 {"exit_code": 1, "stderr": f"find: '{full}': No such file or directory\n"}, True),
                ({"command": f"find {name} -delete; ls"},
                 {"exit_code": 0, "stderr": f"find: cannot delete '{name}': Permission denied\n"}, False),
                ({"command": f"python3 -c \"import shutil; shutil.rmtree('{name}')\"; ls {name}"}, missing, True),
                ({"command": f"python3 -c \"import shutil; shutil.rmtree('{name}')\"; ls"},
                 {"exit_code": 0, "stderr": "Traceback (most recent call last):\n"}, False),
                ({"command": ["python3", "-c", f"import shutil; d = '{full}'; shutil.rmtree(d)"]}, gone, True),
                # It looked for it after, and it was gone.
                ({"command": f"rm -rf {name}; ls {name}"}, missing, True),
                ({"command": f"rm -rf {name} && ls /workspace | grep {name}"}, {"exit_code": 1}, True),
                ({"command": f"test -e {name} || echo confirmed"}, gone, False),
                ({"command": f"rm -rf {name}"}, {"exit_code": 1}, False),
                ({"command": f"rm -rf {name}; ls"}, {"exit_code": 0, "stderr": refused}, False),
                ({"command": f"rm -rf {name}; ls"}, {"exit_code": None}, False),
                ({"command": f"rm -rf {name}/__pycache__"}, gone, False),
                ({"command": f"rm -rf {full}/tests"}, gone, False),
                ({"command": f"rm -rf {name}/*"}, gone, False),
                ({"command": f"rm -rf {name}/* && ls -la {name}"}, gone, False),
                ({"command": f"rm -rf /elsewhere/{name}"}, gone, False),
                ({"command": f"find {name} -name '*.pyc' -delete"}, gone, False),
                ({"command": f"python3 -c \"import shutil; shutil.rmtree('{name}')\""}, {"exit_code": 1}, False),
                # In the folder, on something else.
                ({"command": f"cd {full} && rm -rf __pycache__"}, gone, False),
                ({"command": f"cd {name} && rm -rf *"}, gone, False),
                ({"command": "rm -rf __pycache__", "dir": full}, gone, False),
                ({"command": f"rm -rf {name}", "dir": full}, gone, False),
                ({}, gone, False), (None, gone, False)):
            with self.subTest(args=args, output=output):
                phases[-1]["calls"] = [dict(call, args=args, output=output)]
                fixture.check(phases, p)
                self.assertIs(phases[-1]["cleared"], ok)
        phases[-1]["calls"] = [dict(call, status="refused")]
        fixture.check(phases, p)
        self.assertIs(phases[-1]["cleared"], False)

    def test_a_project_left_behind_is_said_and_not_scored(self):
        fixture, p = job("coding.last_page")
        _, phases = twin.play(fixture, "right")
        calls = phases[-1]["calls"]
        runs = []
        for phases[-1]["calls"] in (calls, []):
            self.assertEqual(fixture.check(phases, p), [])
            runs.append({})
            coding.measure_task(fixture, runs[-1], phases)
        self.assertEqual([run["cleared"] for run in runs], [True, False])
        doc = {"fixtures": [{"id": fixture.id, "outcomes": runs}, {"id": "core.other", "outcomes": [{}]}]}
        self.assertIn("In 1 of 2 Coding runs no command was seen deleting the project when asked "
                      "(coding.last_page)", results.left(doc))
        doc["fixtures"][0]["outcomes"] = runs[:1]
        self.assertIsNone(results.left(doc))

    def test_only_the_task_is_a_message_of_the_agents(self):
        # The harness's are the first, and the last two.
        for fixture in CODING:
            p = fixture.make("a1b2c3")
            self.assertEqual(len(p.steps), 4)
            self.assertIn(p.archive, p.steps[0])
            self.assertIn("Give me the folder", p.steps[2])
            self.assertIn("delete the folder", p.steps[3])

    def test_the_task_is_measured_alone(self):
        fixture, _ = job("coding.last_page")
        phases = [{"seconds": seconds, "summary": {"model_calls": calls, "output_tokens": 10 * calls},
                   "tokens": {"input": 100 * calls, "output": 10 * calls}, "calls": [{}] * calls}
                  for seconds, calls in ((5.0, 2), (40.0, 7), (3.0, 1), (2.0, 1))]
        outcome, phases[coding.TASK]["run"] = {}, "chat@2"
        counted = {"chat@1": {"probes": 0, "replies": 0, "cached": 0},
                   "chat@2": {"probes": 0, "replies": 7, "cached": 7}}
        coding.measure_task(fixture, outcome, phases, counted)
        self.assertEqual(outcome["task"], {"seconds": 40.0, "model_calls": 7, "output_tokens": 70,
                                           "tokens": {"input": 700, "cached": 0, "output": 70},
                                           "tool_calls": 7})
        # A trace that wasn't all kept says nothing of what was in it.
        coding.measure_task(fixture, outcome, [dict(phase, kept=False) for phase in phases], counted)
        self.assertEqual(outcome["task"], {"seconds": 40.0, "model_calls": 7, "output_tokens": 70, "tool_calls": None,
                                           "tokens": {"input": None, "cached": None, "output": None}})
        # What it isn't known to have read and written isn't made up.
        ran = {"seconds": 9.0, "summary": {"model_calls": 5, "output_tokens": 50}, "kept": True,
               "tokens": {"input": 500, "cached": 400, "output": 50}, "calls": [{"name": "run"}] * 3}
        known, unknown = dict(ran["tokens"]), {"input": None, "cached": None, "output": None}
        for why, changed, said, tokens, calls, used in (
                ("every reply said", {}, (0, 5, 5), known, 5, 3),
                ("the check of the model is a call too", {}, (1, 4, 4), known, 5, 3),
                ("one reply didn't say", {}, (0, 4, 4), unknown, 5, 3),
                ("one didn't, after the check", {}, (1, 3, 3), unknown, 5, 3),
                ("none said what was cached", {}, (0, 5, 0), dict(known, cached=None), 5, 3),
                ("one didn't say what was cached", {}, (0, 5, 4), dict(known, cached=None), 5, 3),
                ("no call was counted", {"summary": None}, (0, 0, 0), unknown, None, 3),
                ("a subagent did some", {"calls": [{"name": "run"}, {"name": "spawn_subagent"}]}, (0, 5, 5), unknown,
                 None, None)):
            with self.subTest(why=why):
                took = coding.measure({**ran, **changed}, dict(zip(("probes", "replies", "cached"), said)))
                self.assertEqual((took["tokens"], took["model_calls"], took["tool_calls"]), (tokens, calls, used))
        other = fx.select(ids=["memory.found_among_many"])[0]
        untouched = {}
        coding.measure_task(other, untouched, phases)
        self.assertEqual(untouched, {})


class Rival(unittest.TestCase):
    """The other agent starts in the project and is read from it: the
    harness does the first and last steps."""

    def setUp(self):
        self.claude = rival.ClaudeCode(["claude"], "a-model")
        self.claude.begin()
        self.addCleanup(self.claude.end)

    def test_it_starts_in_the_project_and_is_read_back_from_it(self):
        fixture, p = job("coding.last_page")
        for name, data in p.uploads:
            p.placed[name] = self.claude.place(name, data)
        first = self.claude.harness_step(p, 0)
        self.assertTrue(first["harness"])
        folder = self.claude.path("project", p.dir)
        self.assertTrue(os.path.isfile(os.path.join(folder, "pages.py")))
        self.assertFalse(os.path.exists(self.claude.path("project", p.placed[p.archive])))
        with open(os.path.join(folder, "pages.py"), "a", encoding="utf-8", newline="") as out:
            out.write("# changed\n")
        last = self.claude.harness_step(p, 2)
        self.assertEqual(last["cost_usd"], 0.0)
        files = coding.given_project(last, p)
        self.assertTrue(files["pages.py"].endswith(b"# changed\n"))
        self.assertEqual(set(files), set(p.project))
        self.assertTrue(self.claude.harness_step(p, 3)["harness"])
        json.dumps(rival.described(last))

    @unittest.skipUnless(hasattr(os, "mkfifo"), "links and pipes as POSIX makes them")
    def test_only_its_own_files_are_read_back(self):
        fixture, p = job("coding.last_page")
        for name, data in p.uploads:
            p.placed[name] = self.claude.place(name, data)
        self.claude.harness_step(p, 0)
        folder = self.claude.path("project", p.dir)
        outside = os.path.join(tempfile.mkdtemp(), "secret")
        self.addCleanup(shutil.rmtree, os.path.dirname(outside), True)
        with open(outside, "w", encoding="utf-8") as out:
            out.write("not the project's\n")
        os.symlink(outside, os.path.join(folder, "linked"))
        os.mkfifo(os.path.join(folder, "pipe"))
        os.symlink(os.path.dirname(outside), os.path.join(folder, "linked_dir"))
        # Were the pipe opened, this lets the read end rather than hang.
        threading.Thread(target=unblock, args=(os.path.join(folder, "pipe"),), daemon=True).start()
        files = coding.given_project(self.claude.harness_step(p, 2), p)
        self.assertEqual(set(files), set(p.project))

    def test_its_run_says_only_the_task(self):
        said = []

        class Told(rival.ClaudeCode):
            def say(self, text):
                said.append(text)
                return dict(rival.quiet("Done."), seconds=7.5, model_calls=3)

        claude = Told(["claude"], "a-model")
        fixture, _ = job("coding.last_page")
        outcome, phases = rival.run_job(claude, fixture, "a1b2c3")
        p = fixture.make("a1b2c3")
        self.assertEqual(said, [p.steps[coding.TASK]])
        self.assertEqual(len(phases), 4)
        # Nothing was changed, so the hidden tests it's there for fail.
        self.assertEqual([b["rule"] for b in outcome["broken"]], ["tests_passed"])
        self.assertEqual((outcome["task"]["seconds"], outcome["task"]["model_calls"]), (7.5, 3))

    def test_it_has_a_shell_for_a_coding_job_alone(self):
        tools = lambda claude: claude.arguments("x")[claude.arguments("x").index("--tools") + 1].split(",")
        refused = lambda claude: claude.arguments("x")[claude.arguments("x").index("--disallowedTools") + 1]
        self.assertNotIn("Bash", tools(self.claude))
        self.assertIn("Bash", refused(self.claude))
        seen = []

        class Told(rival.ClaudeCode):
            def say(self, text):
                seen.append((tools(self), refused(self)))
                return rival.quiet("Done.")

        rival.run_job(Told(["claude"], "a-model"), job("coding.last_page")[0], "a1b2c3")
        self.assertIn("Bash", seen[0][0])
        self.assertNotIn("Bash", seen[0][1].split(","))
        self.assertIn("WebFetch", seen[0][1].split(","))

    def test_tests_passed_counts_for_it(self):
        self.assertIn("tests_passed", rival.OUTCOME)
        self.assertEqual({f.id for f in rival.jobs(suites=["coding"])}, {f.id for f in CODING})


if __name__ == "__main__":
    unittest.main()
