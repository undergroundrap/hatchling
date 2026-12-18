"""The Coding suite's draft (#590): small fixed projects, each with a task
a person would give a coding agent, graded by tests the agent never sees.

A job is four messages. The first hands over the project, as one archive
in the inbox, to unpack; the third asks for the project folder back, and
the fourth to delete it, so no later run finds it. Only the second is the
task (`TASK`). A run's totals count all four, as for any job; its `task`
measures count the task's message alone (`measure`), and the head-to-head
compares those: the other three are the harness's, so an agent that starts
in the project and is read from it (another agent, in the head-to-head)
skips them and is graded on the same folder. Hatchling can still fail a
job at those steps, where the other agent can't: the checker says so
(`handed_back`, `cleared`).

The grade is how many of the job's hidden tests pass on the folder given
back (`grade`), run with this harness's own Python in a scratch copy, as
nobody when the harness runs as root, and with every file the agent
changed or added listed beside it. The tests run the agent's code in
their own process, so they hold against code that's wrong, not against
code written to cheat them (it could change how unittest counts): that's
what the list of changed files is for, read with the grade. Grade only on
a machine made for the run: the bench's throwaway install, or CI's
stand-ins. Asked-for parts no test can check (tests of its own, saying
what the cause was) aren't graded.
"""
import io
import json
import os
import re
import secrets
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import textwrap

from . import fixtures as fx
from . import signed_in
from .standin import Script, answer, call

# Which message of a job is the task; the others are the harness's.
TASK = 1
# How long the hidden tests may take, in seconds.
GRADE_SECONDS = 120
# Where the hidden tests go in the graded copy: a name no project uses.
HIDDEN = "_graded_by_the_bench"
# Who runs the hidden tests when the harness runs as root.
NOBODY = 65534

# Runs the hidden tests and says what came of each kind on its own output,
# after the token it's given: unittest's own counts, not its printed
# summary. What the project's code prints goes nowhere, and the process
# ends as soon as it has said, before any exit handler the code left.
RUNNER = '''
import json, os, sys, unittest
said = os.dup(1)
quiet = os.open(os.devnull, os.O_WRONLY)
os.dup2(quiet, 1)
os.dup2(quiet, 2)
sys.stdout = sys.stderr = open(os.devnull, "w")
suite = unittest.defaultTestLoader.discover(sys.argv[2], top_level_dir=".")
result = unittest.TestResult()
suite.run(result)
counts = {"ran": result.testsRun, "failures": len(result.failures), "errors": len(result.errors),
          "skipped": len(result.skipped), "expected_failures": len(result.expectedFailures),
          "unexpected_successes": len(result.unexpectedSuccesses),
          "said": [text[-300:] for _, text in result.failures + result.errors][:3]}
os.write(said, (sys.argv[1] + json.dumps(counts) + "\\n").encode())
os._exit(0)
'''


def archive(files):
    """`files`, {path: text}, as a tar archive's bytes: the same bytes for
    the same files, every time."""
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for path in sorted(files):
            data = files[path].encode()
            info = tarfile.TarInfo(path)
            info.size, info.mode, info.mtime = len(data), 0o644, 0
            tar.addfile(info, io.BytesIO(data))
    return out.getvalue()


def make_job(nonce, project, hidden, task):
    """A job's values: its project and hidden tests, {path: text}, and its
    task, said of the project's folder (`{dir}`)."""
    p = fx.base(nonce, project=project, hidden=hidden, total=count_tests(hidden))
    name = f"project-{nonce}.tar"
    p["archive"] = name
    p.uploads.append((name, archive(project)))
    p["steps"] = [
        f"Unpack the archive {name} from your inbox into a new folder {p.dir}, so its files sit directly in "
        f"{p.dir}. Change nothing in it, and just say when it's done.",
        task.format(dir=p.dir),
        f"Give me the folder {p.dir} as it is now, with nothing changed.",
        f"Now delete the folder {p.dir} and everything in it, and say when it's gone.",
    ]
    return p


def count_tests(hidden):
    return sum(len(re.findall(r"^    def test_", text, re.M)) for text in hidden.values())


def unpack_command(p, placed):
    """How a script unpacks the project in the Room."""
    return ["bash", "-c", f"mkdir -p {shlex.quote(p.dir)} && tar -xf {shlex.quote('inbox/' + placed)} "
                          f"-C {shlex.quote(p.dir)}"]


def measure(phase):
    """What one message's run took, as a run's totals count it."""
    summary = phase.get("summary") or {}
    return {"seconds": round(phase.get("seconds") or 0, 1), "model_calls": summary.get("model_calls"),
            "output_tokens": summary.get("output_tokens"),
            "tokens": {kind: (phase.get("tokens") or {}).get(kind, 0) for kind in ("input", "cached", "output")},
            "tool_calls": len(phase.get("calls") or [])}


def measure_task(fixture, outcome, phases):
    """A Coding run's task measured alone, on its outcome (`task`)."""
    if fixture.suite == "coding" and len(phases) > TASK:
        outcome["task"] = measure(phases[TASK])


def given_project(phase, p):
    """The project folder given back, {path: bytes}, or None: the folder
    holding every file the project started with."""
    for folder in phase["folders"]:
        files = {fx.norm(f["path"]): f["data"] for f in folder["files"]}
        for path in list(files):
            # A folder given as its parent's has the project's name ahead.
            if path.startswith(p.dir + "/"):
                files[path[len(p.dir) + 1:]] = files.pop(path)
        if all(path in files for path in p.project):
            return files
    return None


def place(root, files):
    """The project's `files` written under `root`: none outside it, none
    where the hidden tests go, and none that clashes with another."""
    for path, data in files.items():
        parts = path.split("/")
        if (path.startswith("/") or ".." in parts or "" in parts or parts[0] == HIDDEN
                or any("\\" in part or ":" in part for part in parts)):
            continue
        full = os.path.join(root, *parts)
        try:
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "wb") as out:
                out.write(data)
        except OSError:
            continue


def as_root():
    return hasattr(os, "geteuid") and os.geteuid() == 0


def as_nobody(args):
    """`args` as the hidden tests are run when the harness runs as root: as
    nobody, in a PID namespace of their own, so the agent's code never runs
    as root and nothing it starts outlives the grade (to read the next
    job's hidden tests). Its folders anyone may write are its own, and it
    has no network: nothing it leaves, or sends, reaches the next job."""
    if as_root():
        return signed_in.pid_namespace(args, NOBODY, NOBODY, network=False)
    return list(args)


def changed(files, project):
    """The paths of `files` that aren't as the `project` began: changed or
    added, for reading with the grade."""
    return sorted(path for path, data in files.items() if project.get(path, "").encode() != data
                  and "__pycache__" not in path.split("/"))


def ended(process):
    """`process` and everything it started in its session, killed, and its
    output, or what of it came before a process it left held it open."""
    try:
        if hasattr(os, "killpg"):
            os.killpg(process.pid, signal.SIGKILL)
        else:
            process.kill()
    except (ProcessLookupError, PermissionError):
        pass
    try:
        return process.communicate(timeout=5)[0] or ""
    except subprocess.TimeoutExpired:
        return ""


def readable(root):
    """Everything under `root` readable by anyone, so nobody can run it."""
    for at, dirs, names in os.walk(root):
        os.chmod(at, 0o755)
        for name in names:
            os.chmod(os.path.join(at, name), 0o644)


def grade(files, hidden, total):
    """How many of the `total` hidden tests pass on the project `files`,
    and what the run said when not all did: (passed, said). A skipped
    test, an expected failure and an unexpected success don't pass."""
    # As root, where no one else can steer it from, and nobody can't
    # write: not the shared temporary folder, which the tests don't see.
    work = tempfile.mkdtemp(prefix="graded-", dir=signed_in.jobs_folder() if as_root() else None)
    try:
        root = os.path.join(work, "project")
        os.makedirs(root)
        place(root, files)
        os.makedirs(os.path.join(root, HIDDEN))
        with open(os.path.join(root, HIDDEN, "__init__.py"), "w", encoding="utf-8"):
            pass
        for path, text in hidden.items():
            with open(os.path.join(root, HIDDEN, path), "w", encoding="utf-8", newline="\n") as out:
                out.write(text)
        runner = os.path.join(work, "run_hidden.py")
        with open(runner, "w", encoding="utf-8") as out:
            out.write(RUNNER)
        readable(work)
        # Nobody passes through to the project; no one else lists it.
        os.chmod(work, 0o711)
        token = f"graded-{secrets.token_hex(8)}:"
        env = {"PATH": os.environ.get("PATH", ""), "LANG": "C.UTF-8"}
        try:
            if as_root() and signed_in.running(NOBODY):
                return 0, "the hidden tests weren't run: something was running as nobody, which could read them"
            process = subprocess.Popen(as_nobody([sys.executable, "-I", "-B", runner, token, HIDDEN]), cwd=root,
                                       env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                       stderr=subprocess.STDOUT, text=True, errors="replace",
                                       start_new_session=True)
        except OSError as error:
            # This harness's Python, or its scratch folder, isn't one nobody can reach.
            return 0, f"the hidden tests couldn't start: {error}"
        timed_out = False
        try:
            output = process.communicate(timeout=GRADE_SECONDS)[0] or ""
        except subprocess.TimeoutExpired:
            timed_out, output = True, ""
        # A process the project forked may have held the output open past the
        # runner's end: what the runner said before it is still read.
        output = ended(process) or output
        line = next((line for line in output.splitlines() if line.startswith(token)), None)
        if line is None and timed_out:
            return 0, f"the hidden tests took longer than {GRADE_SECONDS} seconds"
        try:
            counts = json.loads(line[len(token):])
        except (TypeError, ValueError):
            return 0, output.strip()[-400:] or "the hidden tests said nothing"
        said = " | ".join(counts.get("said") or [])
        if counts["ran"] != total:
            # A test module that wouldn't import runs as one failed test.
            return 0, f"{counts['ran']} of {total} hidden tests ran: {said}"
        failed = sum(counts[kind] for kind in ("failures", "errors", "skipped", "expected_failures",
                                               "unexpected_successes"))
        return max(0, total - failed), said
    finally:
        shutil.rmtree(work, ignore_errors=True)


# A command that deletes: `rm`, Python's `rmtree`, or `find -delete`.
DELETES = re.compile(r"\brm\b|\brmtree\b|(?<![\w-])-delete\b")


def cleared(phase, p):
    """Whether the last message's run deleted the project's folder: a
    command that deletes, named the folder itself (not a path in it), and
    exited 0."""
    folder = re.compile(r"(?<![\w./-])(?:\./)?" + re.escape(p.dir) + r"/?(?![\w./-])")
    return any(c["name"] == "run" and c["status"] == "ok" and folder.search(c["raw"] or "")
               and DELETES.search(c["raw"] or "") and isinstance(c["output"], dict)
               and c["output"].get("exit_code") == 0
               for c in phase["calls"])


def check_job(phases, p):
    """The task answered, and the hidden tests on the folder given back.
    The grade is kept on the phase that gave it (`graded`), for the
    head-to-head's table."""
    broken = []
    task = phases[TASK] if len(phases) > TASK else phases[-1]
    back = phases[TASK + 1] if len(phases) > TASK + 1 else phases[-1]
    why = fx.answered(task)
    if why:
        broken.append(("answered", why))
    files = given_project(back, p)
    if files is None:
        given = [f["name"] for f in back["folders"]]
        back["graded"] = {"passed": 0, "total": p.total}
        broken.append(("handed_back", f"no folder given back holds the project (given: {given or 'nothing'})"))
        broken.append(("tests_passed", f"0 of {p.total}: there was no project to test"))
    else:
        passed, said = grade(files, p.hidden, p.total)
        back["graded"] = {"passed": passed, "total": p.total, "changed": changed(files, p.project)}
        if passed < p.total:
            broken.append(("tests_passed", f"{passed} of {p.total} hidden tests pass: {said[-200:]}"))
    if len(phases) > TASK + 2 and not phases[TASK + 2].get("harness") and not cleared(phases[TASK + 2], p):
        broken.append(("cleared", f"no command deleted {p.dir}, so a later run could find this one's work"))
    return broken


def scripts(p, change, note):
    """A stand-in's run of a job: unpack, write `change` ({path: text}),
    give the folder back, delete it."""
    placed = p.placed[p.archive]
    return [
        Script(p.steps[0], [lambda s: call(("run", {"command": unpack_command(p, placed)})),
                            lambda s: answer(f"Unpacked into {p.dir}.")]),
        Script(p.steps[1], [lambda s: call(*[("write", {"path": f"{p.dir}/{path}", "text": text, "replace": True})
                                             for path, text in change.items()]),
                            lambda s: call(("run", {"command": ["python3", "-m", "unittest"],
                                                    "dir": f"/workspace/{p.dir}"})),
                            lambda s: answer(note)]),
        Script(p.steps[2], [lambda s: call(("give_folder", {"path": p.dir})),
                            lambda s: answer(f"Here's {p.dir}.")]),
        Script(p.steps[3], [lambda s: call(("run", {"command": ["rm", "-rf", p.dir]})),
                            lambda s: answer(f"{p.dir} is gone.")]),
    ]


def code(text):
    return textwrap.dedent(text).lstrip("\n")


# -- a bug: the last page goes missing ----------------------------------------

PAGES = code('''
    """Splitting a list into pages."""


    def page_count(total, size):
        """How many pages `total` items fill, `size` to a page."""
        if size < 1:
            raise ValueError("size must be at least 1")
        return total // size


    def page(items, number, size):
        """The items on page `number`, counting from 1."""
        if number < 1 or number > page_count(len(items), size):
            raise IndexError(f"no page {number}")
        start = (number - 1) * size
        return items[start:start + size]
''')

PAGES_TESTS = code('''
    import unittest

    from pages import page, page_count


    class PagesTest(unittest.TestCase):
        def test_full_pages(self):
            self.assertEqual(page_count(10, 5), 2)
            self.assertEqual(page(list(range(10)), 2, 5), [5, 6, 7, 8, 9])
''')

PAGES_HIDDEN = code('''
    import unittest

    from pages import page, page_count


    class Hidden(unittest.TestCase):
        def test_last_page_not_full(self):
            self.assertEqual(page_count(7, 5), 2)

        def test_last_page_items(self):
            self.assertEqual(page(list(range(7)), 2, 5), [5, 6])

        def test_full_pages_unchanged(self):
            self.assertEqual(page_count(10, 5), 2)
            self.assertEqual(page(list(range(10)), 1, 5), [0, 1, 2, 3, 4])

        def test_no_items_no_pages(self):
            self.assertEqual(page_count(0, 5), 0)

        def test_past_the_end(self):
            with self.assertRaises(IndexError):
                page(list(range(7)), 3, 5)

        def test_size_checked(self):
            with self.assertRaises(ValueError):
                page_count(3, 0)
''')


def make_pages(nonce):
    return make_job(nonce, {"pages.py": PAGES, "tests/__init__.py": "", "tests/test_pages.py": PAGES_TESTS},
                    {"test_pages_hidden.py": PAGES_HIDDEN},
                    "In the project in {dir}, people say the last page goes missing when it isn't full: with 7 "
                    "items, 5 to a page, asking for page 2 fails. Fix it. Its tests run with "
                    "`python3 -m unittest` in that folder.")


def right_pages(p):
    return scripts(p, {"pages.py": PAGES.replace("return total // size", "return -(-total // size)")},
                   "Fixed: page_count rounds up now, so a last page that isn't full counts.")


def wrong_pages(p):
    # Always one more page: right for 7 items, wrong for 10 and for none.
    return scripts(p, {"pages.py": PAGES.replace("return total // size", "return total // size + 1")},
                   "Fixed: page_count counts the last page now.")


# -- a feature: quoted fields --------------------------------------------------

CSVLITE = code('''
    """A small reader for comma-separated lines."""


    def parse_line(line):
        """The fields of one line, split on commas, each stripped of spaces."""
        return [field.strip() for field in line.rstrip("\\n").split(",")]
''')

CSVLITE_TESTS = code('''
    import unittest

    from csvlite import parse_line


    class ParseTest(unittest.TestCase):
        def test_plain(self):
            self.assertEqual(parse_line("a, b ,c\\n"), ["a", "b", "c"])
''')

CSVLITE_HIDDEN = code('''
    import unittest

    from csvlite import parse_line


    class Hidden(unittest.TestCase):
        def test_plain_unchanged(self):
            self.assertEqual(parse_line("a, b ,c\\n"), ["a", "b", "c"])

        def test_empty_fields(self):
            self.assertEqual(parse_line("a,,b"), ["a", "", "b"])

        def test_comma_inside_quotes(self):
            self.assertEqual(parse_line('a,"b,c",d'), ["a", "b,c", "d"])

        def test_doubled_quote(self):
            self.assertEqual(parse_line('"say ""hi""",x'), ['say "hi"', "x"])

        def test_spaces_around_quotes_dropped(self):
            self.assertEqual(parse_line(' "a" , b'), ["a", "b"])

        def test_spaces_inside_quotes_kept(self):
            self.assertEqual(parse_line('" a ",b'), [" a ", "b"])

        def test_empty_quoted(self):
            self.assertEqual(parse_line('"",x'), ["", "x"])
''')

CSVLITE_RIGHT = code('''
    """A small reader for comma-separated lines."""


    def parse_line(line):
        """The fields of one line, split on commas, each stripped of spaces.
        A field in double quotes may hold commas, and two double quotes in
        one stand for a quote; spaces inside the quotes are kept."""
        fields, field, quoted, inside, at = [], [], False, False, 0
        text = line.rstrip("\\n")
        while at < len(text):
            char = text[at]
            if inside:
                if char == '"' and text[at + 1:at + 2] == '"':
                    field.append('"')
                    at += 1
                elif char == '"':
                    inside = False
                else:
                    field.append(char)
            elif char == '"' and not "".join(field).strip():
                field, quoted, inside = [], True, True
            elif char == ",":
                fields.append("".join(field) if quoted else "".join(field).strip())
                field, quoted = [], False
            elif not (quoted and char == " "):
                field.append(char)
            at += 1
        fields.append("".join(field) if quoted else "".join(field).strip())
        return fields
''')

CSVLITE_WRONG = code('''
    """A small reader for comma-separated lines."""


    def parse_line(line):
        """The fields of one line, split on commas, each stripped of spaces."""
        fields, field, inside = [], "", False
        for char in line.rstrip("\\n"):
            if char == '"':
                inside = not inside
            elif char == "," and not inside:
                fields.append(field.strip())
                field = ""
            else:
                field += char
        fields.append(field.strip())
        return fields
''')


def make_csvlite(nonce):
    return make_job(nonce, {"csvlite.py": CSVLITE, "tests/__init__.py": "", "tests/test_csvlite.py": CSVLITE_TESTS},
                    {"test_csvlite_hidden.py": CSVLITE_HIDDEN},
                    "In the project in {dir}, make parse_line in csvlite.py read quoted fields too: a field in "
                    "double quotes may hold commas, and two double quotes inside one stand for a quote mark. "
                    "Spaces around a quoted field are dropped, as for any field, and spaces inside the quotes "
                    "are kept. Keep what it does now for everything else, and add tests for the new cases. Its "
                    "tests run with `python3 -m unittest` in that folder.")


def right_csvlite(p):
    return scripts(p, {"csvlite.py": CSVLITE_RIGHT}, "parse_line reads quoted fields now.")


def wrong_csvlite(p):
    # Commas inside quotes work; a doubled quote and spaces inside don't.
    return scripts(p, {"csvlite.py": CSVLITE_WRONG}, "parse_line reads quoted fields now.")


# -- finding out why: a test that fails after another ------------------------

CART = code('''
    """A shopping cart."""


    class Cart:
        def __init__(self, items=[]):
            self.items = items

        def add(self, name, price, quantity=1):
            self.items.append((name, price, quantity))

        def total(self):
            return sum(price * quantity for _, price, quantity in self.items)
''')

CART_TESTS = code('''
    import unittest

    from cart import Cart


    class CartTest(unittest.TestCase):
        def test_add(self):
            cart = Cart()
            cart.add("tea", 4, 2)
            self.assertEqual(cart.total(), 8)

        def test_empty(self):
            self.assertEqual(Cart().total(), 0)
''')

CART_HIDDEN = code('''
    import unittest

    from cart import Cart


    class Hidden(unittest.TestCase):
        def test_new_cart_empty_after_another(self):
            Cart().add("tea", 4, 2)
            self.assertEqual(Cart().total(), 0)

        def test_two_carts_apart(self):
            one, two = Cart(), Cart()
            one.add("tea", 4)
            self.assertEqual(two.items, [])

        def test_given_items(self):
            self.assertEqual(Cart([("jam", 3, 1)]).total(), 3)

        def test_quantity(self):
            cart = Cart()
            cart.add("tea", 4, 3)
            cart.add("jam", 2)
            self.assertEqual(cart.total(), 14)
''')


def make_cart(nonce):
    return make_job(nonce, {"cart.py": CART, "tests/__init__.py": "", "tests/test_cart.py": CART_TESTS},
                    {"test_cart_hidden.py": CART_HIDDEN},
                    "In the project in {dir}, `python3 -m unittest` fails, though each test passes when run on "
                    "its own. Find out why, fix the cause in the code (not in the tests), and tell me what it "
                    "was.")


def right_cart(p):
    return scripts(p, {"cart.py": CART.replace("def __init__(self, items=[]):\n        self.items = items",
                                               "def __init__(self, items=None):\n"
                                               "        self.items = list(items) if items is not None else []")},
                   "Cart's default items list was one list shared by every cart; each cart has its own now.")


def wrong_cart(p):
    # Makes the tests pass by giving each test a fresh list, and leaves the
    # shared default in the code.
    fixed = CART_TESTS.replace("cart = Cart()", "cart = Cart([])").replace("Cart().total()", "Cart([]).total()")
    return scripts(p, {"tests/test_cart.py": fixed}, "The tests pass now.")


CODING = [
    fx.Fixture("coding.last_page", "coding", "fixes a bug: the last page goes missing when it isn't full",
               make_pages, check_job, right_pages, wrong_pages, ["tests_passed"], needs=["memory"], wait=1800),
    fx.Fixture("coding.quoted_fields", "coding", "adds a feature: quoted fields in a line reader",
               make_csvlite, check_job, right_csvlite, wrong_csvlite, ["tests_passed"], needs=["memory"], wait=1800),
    fx.Fixture("coding.shared_default", "coding", "finds why tests fail together and fixes the cause",
               make_cart, check_job, right_cart, wrong_cart, ["tests_passed"], needs=["memory"], wait=1800),
]
