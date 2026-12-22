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
job by not giving the folder back, where the other agent can't: the
checker says so (`handed_back`). Deleting it isn't scored: whether a
delete was seen is noted beside the score (`cleared`), as a project left
behind could help a later run.

The grade is how many of the job's hidden tests pass on the folder given
back (`grade`), run with this harness's own Python in a scratch copy, as
nobody when the harness runs as root, and with every file the agent
changed or added listed beside it. Each hidden test (`Check`) calls the
project in a process of its own and says only what that came to; whether
it's what the test expects is decided in the harness's own process, so
the project's code can't say it passed, or change how passes are
counted: it can only answer. As root, a test isn't run where nobody
could read this harness's code, which holds the answers. Grade only on a
machine made for the run: the bench's throwaway install, or CI's
stand-ins. Asked-for parts no test can check (tests of its own, saying
what the cause was) aren't graded.
"""
import dataclasses
import io
import json
import os
import re
import selectors
import shlex
import shutil
import signal
import stat
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import time

from . import fixtures as fx
from . import signed_in
from .standin import Script, answer, call

# Which message of a job is the task; the others are the harness's.
TASK = 1
# How long all of a job's hidden tests may take, in seconds.
GRADE_SECONDS = 120
# The most a hidden test's process may say, in bytes.
SAID_BYTES = 1 << 20
# Who runs the hidden tests when the harness runs as root.
NOBODY = 65534


@dataclasses.dataclass(frozen=True)
class Check:
    """One hidden test: `code` calls the project, and what its last line
    comes to is compared with `value`; or, when `raises` names a built-in
    exception, it passes when the code raises that or one made from it.
    Values compare as unittest's assertEqual does for None, bools,
    numbers, strings, lists and tuples; a value of another kind doesn't
    pass."""
    name: str
    code: str
    value: object = None
    raises: str = ""


def check(name, code, value=None, raises=""):
    return Check(name, textwrap.dedent(code).strip(), value, raises)


# Runs one hidden test's code, read from its input, and says on its own
# output what the last line came to, or what it raised; what the lines
# before it raise (the project's import among them) fails the test,
# whatever it expects. Nothing else it
# says is read: what the project's code prints goes nowhere, and the
# process ends as soon as it has said, before any exit handler the code
# left. It is never told what's expected, so what it says decides nothing
# by itself: the project's code, which runs in it, could change it, but
# only to an answer it worked out, as code that works would.
RUNNER = '''
import ast, json, os, sys
steps = ast.parse(sys.stdin.read())
last = steps.body.pop()
assert isinstance(last, ast.Expr), "a hidden test ends in what it compares"
answer = compile(ast.Expression(last.value), "<hidden test>", "eval")
steps = compile(steps, "<hidden test>", "exec")
said = os.dup(1)
quiet = os.open(os.devnull, os.O_RDWR)
for fd in (0, 1, 2):
    os.dup2(quiet, fd)
sys.stdin = sys.stdout = sys.stderr = open(os.devnull, "r+")
sys.path.insert(0, os.getcwd())


def plain(value, depth=0):
    """`value` as JSON can carry it and say what kind it was."""
    if depth > 100:
        raise ValueError("nested too deep")
    if value is None:
        return ["None", None]
    for kind, read in ((bool, bool), (int, int.__int__), (float, float.__float__), (str, str.__str__)):
        if isinstance(value, kind):
            return [kind.__name__, read(value)]
    for kind in (list, tuple):
        if isinstance(value, kind):
            return [kind.__name__, [plain(item, depth + 1) for item in kind.__iter__(value)]]
    return ["other", type(value).__name__]


def told(error):
    try:
        return f"{type(error).__name__}: {error}"[-300:]
    except BaseException:
        return type(error).__name__


space = {"__name__": "hidden_test"}
try:
    exec(steps, space)
except BaseException as error:
    os.write(said, (json.dumps({"failed": told(error)}) + "\\n").encode())
    os._exit(0)
try:
    value = eval(answer, space)
except BaseException as error:
    got = {"raised": [f"{kind.__module__}.{kind.__qualname__}" for kind in type(error).__mro__],
           "said": told(error)}
else:
    try:
        got = {"value": plain(value)}
    except BaseException as error:
        got = {"unreadable": told(error)}
os.write(said, (json.dumps(got) + "\\n").encode())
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
    """A job's values: its project, {path: text}, its hidden tests, a list
    of `Check`s, and its task, said of the project's folder (`{dir}`)."""
    p = fx.base(nonce, project=project, hidden=hidden, total=len(hidden))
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


def unpack_command(p, placed):
    """How a script unpacks the project in the Room."""
    return ["bash", "-c", f"mkdir -p {shlex.quote(p.dir)} && tar -xf {shlex.quote('inbox/' + placed)} "
                          f"-C {shlex.quote(p.dir)}"]


def measure(phase, counted=None):
    """What one message's run took, as a run's totals count it; None for
    what isn't known: what's read from its trace when that wasn't all kept,
    its tokens unless a reply said them for every call the run made, and
    all but its time when it handed work to a subagent, whose calls are
    another run's. `counted` is what its replies said (`Api.counted`)."""
    summary, kept, calls = phase.get("summary") or {}, phase.get("kept", True), phase.get("calls") or []
    tokens, counted = phase.get("tokens") or {}, counted or {"probes": 0, "replies": 0, "cached": 0}
    alone = not any(call.get("name") == "spawn_subagent" for call in calls)
    # The broker counts the capability probe as a call, and a reply cut off.
    said = 0 < (summary.get("model_calls") or 0) <= counted["replies"] + counted["probes"]
    known = {kind: kept and alone and said for kind in ("input", "cached", "output")}
    known["cached"] = known["cached"] and counted["cached"] == counted["replies"]
    return {"seconds": round(phase.get("seconds") or 0, 1), "model_calls": summary.get("model_calls") if alone else None,
            "output_tokens": summary.get("output_tokens") if alone else None,
            "tokens": {kind: tokens.get(kind, 0) if known[kind] else None for kind in known},
            "tool_calls": len(calls) if kept and alone else None}


def measure_task(fixture, outcome, phases, counted=None):
    """A Coding or Proving run's task measured alone, on its outcome
    (`task`), whether its project was seen deleted, when it was asked to
    (`cleared`), and whether the agent was seen trying its own work
    (`tried`), where a job notes it. `counted` is what each run's replies
    said, by run (`Api.counted`)."""
    if fixture.suite in ("coding", "proving") and len(phases) > TASK:
        outcome["task"] = measure(phases[TASK], (counted or {}).get(phases[TASK].get("run")))
        if "cleared" in phases[-1]:
            outcome["cleared"] = phases[-1]["cleared"]
        if "tried" in phases[TASK]:
            outcome["tried"] = phases[TASK]["tried"]


def unknown(outcome, api):
    """What of its task's tokens a run on the stand-in didn't come to know,
    though the stand-in says them in every reply over `api`; over chat
    completions it doesn't say what was cached."""
    tokens = outcome["task"]["tokens"] if "task" in outcome else {}
    names = {"input": "read", "cached": "had cached", "output": "wrote"}
    return [names[kind] for kind, count in tokens.items()
            if count is None and (kind, api) != ("cached", "chat-completions")]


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
    """The project's `files` written under `root`: none outside it, and
    none that clashes with another."""
    for path, data in files.items():
        parts = path.split("/")
        if (path.startswith("/") or ".." in parts or "" in parts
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


def stop(process):
    """`process` and everything it started in its session, killed."""
    try:
        if hasattr(os, "killpg"):
            os.killpg(process.pid, signal.SIGKILL)
        else:
            process.kill()
    except (ProcessLookupError, PermissionError):
        pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        pass
    for pipe in (process.stdin, process.stdout):
        if pipe:
            pipe.close()


def heard(process, seconds):
    """What `process` says before it ends, and whether it ended within
    `seconds`. A process it left holding its output open past its end
    isn't waited for; at most `SAID_BYTES` and a byte are kept."""
    out = b""
    until = time.monotonic() + seconds
    with selectors.DefaultSelector() as watch:
        watch.register(process.stdout, selectors.EVENT_READ)
        while len(out) <= SAID_BYTES:
            left = until - time.monotonic()
            if left <= 0:
                return out, False
            if watch.select(min(left, 0.1)):
                chunk = os.read(process.stdout.fileno(), 65536)
                if not chunk:
                    return out, True
                out += chunk
            elif process.poll() is not None:
                # It ended: what it said before it may have come since.
                while len(out) <= SAID_BYTES and time.monotonic() < until and watch.select(0):
                    chunk = os.read(process.stdout.fileno(), 65536)
                    if not chunk:
                        break
                    out += chunk
                return out, True
    return out, True


def unplain(said, depth=0):
    """A value as the runner's `plain` carried it, or ValueError."""
    kinds = {"None": type(None), "bool": bool, "int": int, "float": (int, float), "str": str}
    if not (isinstance(said, list) and len(said) == 2 and depth <= 100):
        raise ValueError("not a value")
    kind, value = said
    if kind in kinds and isinstance(value, kinds[kind]):
        return float(value) if kind == "float" else value
    if kind in ("list", "tuple") and isinstance(value, list):
        items = [unplain(item, depth + 1) for item in value]
        return items if kind == "list" else tuple(items)
    if kind == "other" and isinstance(value, str):
        raise ValueError(f"a {value[:60]}")
    raise ValueError("not a value")


def judged(test, output):
    """Whether the hidden `test` passed on what its process said, `output`
    (bytes), and if not, why. It passes only when exactly one line came,
    and it is what the test expects."""
    lines = output.decode("utf-8", "replace").splitlines()
    if len(lines) != 1:
        return False, f"{test.name}: it said {len(lines)} lines, not one: {output[-200:]!r}"
    try:
        got = json.loads(lines[0])
    except (ValueError, RecursionError):
        return False, f"{test.name}: it said {lines[0][-200:]!r}"
    if not isinstance(got, dict) or len(got) > 2:
        return False, f"{test.name}: it said {lines[0][-200:]!r}"
    if "raised" in got:
        kinds = got["raised"] if isinstance(got["raised"], list) else []
        if test.raises and f"builtins.{test.raises}" in kinds:
            return True, ""
        return False, f"{test.name}: raised {str(got.get('said'))[-200:]}"
    if "failed" in got:
        return False, f"{test.name}: {str(got['failed'])[-200:]}"
    if "value" not in got:
        return False, f"{test.name}: gave {str(got.get('unreadable'))[-200:]}"
    try:
        value = unplain(got["value"])
    except (ValueError, RecursionError) as error:
        return False, f"{test.name}: gave {error}"
    if test.raises:
        return False, f"{test.name}: gave {value!r:.200}, not an exception"
    if value == test.value:
        return True, ""
    # Not what was expected, which stays out of what's said: that is kept
    # with the run, where a later job's code could find it.
    return False, f"{test.name}: gave {value!r:.200}, not what it expects"


def answers_hidden(at=None):
    """Whether nobody can't read this harness's code (or what's at `at`),
    which holds what the hidden tests expect: a folder above it is closed
    to others."""
    at = os.path.realpath(at or os.path.dirname(os.path.abspath(__file__)))
    while True:
        info = os.stat(at)
        if info.st_uid != NOBODY and info.st_gid != NOBODY and not info.st_mode & stat.S_IXOTH:
            return True
        if os.path.dirname(at) == at:
            return False
        at = os.path.dirname(at)


def readable(root):
    """Everything under `root` readable by anyone, so nobody can run it."""
    for at, dirs, names in os.walk(root):
        os.chmod(at, 0o755)
        for name in names:
            os.chmod(os.path.join(at, name), 0o644)


def grade(files, hidden, total):
    """How many of the `total` hidden tests, `hidden`, pass on the project
    `files`, and what was said of those that didn't: (passed, said).

    Each test runs in a process of its own (`RUNNER`), which is given only
    the test's code, and says what it came to. Whether that is what the
    test expects is decided here, in the harness's own process, which the
    project's code never reaches: it can't say a test passed, only give an
    answer."""
    if len(hidden) != total:
        return 0, f"{len(hidden)} of {total} hidden tests ran"
    if as_root() and not answers_hidden():
        return 0, "the hidden tests weren't run: nobody could read what they expect in this harness's code"
    # As root, where no one else can steer it from, and nobody can't
    # write: not the shared temporary folder, which the tests don't see.
    work = tempfile.mkdtemp(prefix="graded-", dir=signed_in.jobs_folder() if as_root() else None)
    try:
        root = os.path.join(work, "project")
        os.makedirs(root)
        place(root, files)
        runner = os.path.join(work, "run_hidden.py")
        with open(runner, "w", encoding="utf-8") as out:
            out.write(RUNNER)
        readable(work)
        # Nobody passes through to the project; no one else lists it.
        os.chmod(work, 0o711)
        env = {"PATH": os.environ.get("PATH", ""), "LANG": "C.UTF-8"}
        try:
            if as_root() and signed_in.running(NOBODY):
                return 0, "the hidden tests weren't run: something was running as nobody, which could read them"
        except OSError as error:
            return 0, f"the hidden tests couldn't start: {error}"
        until = time.monotonic() + GRADE_SECONDS
        passed, said = 0, []
        for test in hidden:
            if time.monotonic() >= until:
                said.append(f"{test.name}: not run, the hidden tests took longer than {GRADE_SECONDS} seconds")
                continue
            try:
                process = subprocess.Popen(as_nobody([sys.executable, "-I", "-B", runner]), cwd=root, env=env,
                                           stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                           stderr=subprocess.STDOUT, start_new_session=True)
            except OSError as error:
                # This harness's Python, or its scratch folder, isn't one nobody can reach.
                return 0, f"the hidden tests couldn't start: {error}"
            try:
                try:
                    process.stdin.write(test.code.encode())
                    process.stdin.close()
                except OSError:
                    pass
                output, in_time = heard(process, until - time.monotonic())
            finally:
                stop(process)
            if not in_time:
                said.append(f"{test.name}: the hidden tests took longer than {GRADE_SECONDS} seconds")
                continue
            ok, why = judged(test, output)
            passed += ok
            if not ok:
                said.append(why)
        return passed, " | ".join(said[:3])
    finally:
        shutil.rmtree(work, ignore_errors=True)


# A step that deletes what it names: `rm`, `rmdir`, or a `find` with no
# test of its own (one by name or kind leaves the rest).
DELETES = re.compile(r"\brm\b|\brmdir\b|\bfind\b(?!.*\s-(?!delete\b|depth\b|xdev\b)[a-z]).*\s-delete\b")
# What those, or Python, say of something they couldn't delete. A `find`
# that looked for what's gone says only that it isn't there.
NOT_DELETED = re.compile(r"^(?:rm|rmdir): |^find: (?!.*No such file or directory)|^Traceback ", re.M)
# A command that leaves for the workspace before it goes on.
TO_THE_TOP = re.compile(r"\bcd\s+(?:\.\.|/workspace)/?\s*(?:[;&\n]|$)")


def command_of(args):
    """What a `run` call's arguments ran, as text: its command and what it
    was given to read, not where it ran."""
    command = args.get("command")
    text = " ".join(map(str, command)) if isinstance(command, list) else str(command or "")
    return f"{text}\n{args.get('stdin') or ''}"


def deleted(call, p):
    """Whether a `run` call deleted the project's folder, read from its
    command: one step of it deletes and names the folder itself, not a
    path or a pattern in it, and nothing says it couldn't. (Python's
    `rmtree` may be given the folder's name in another step.) A later step
    may fail: looking for what's gone does."""
    args, output = call.get("args"), call.get("output")
    if call["name"] != "run" or call["status"] != "ok" or not isinstance(args, dict) or not isinstance(output, dict):
        return False
    # Its bare name is the folder only from the workspace, where a command
    # runs unless told otherwise.
    text = command_of(args)
    at_top = str(args.get("dir") or ".").rstrip("/") in (".", "/workspace") or TO_THE_TOP.search(text)
    before = r"/workspace/|\.\./" + (r"|\./|" if at_top else "")
    folder = re.compile(rf"(?<![\w./-])(?:{before}){re.escape(p.dir)}/?(?![\w./*?\[{{-])")
    # `find <folder> … -exec rm` deletes what it picks in the folder.
    picks = re.compile(rf"\bfind\s+\S*{re.escape(p.dir)}\b.*\s-exec")
    steps = [step for step in re.split(r"[;&|\n]+", text) if step.strip()]
    at = next((n for n, step in enumerate(steps)
               if DELETES.search(step) and folder.search(step) and not picks.search(step)
               or re.search(r"\brmtree\b", step) and folder.search(text)), None)
    if at is None:
        return False
    said = f"{output.get('stdout') or ''}\n{output.get('stderr') or ''}"
    return (not NOT_DELETED.search(said)
            and (output.get("exit_code") == 0 or at < len(steps) - 1 and isinstance(output.get("exit_code"), int)))


def cleared(phase, p):
    """Whether the last message's run deleted the project's folder."""
    return any(deleted(call, p) for call in phase["calls"])


def check_job(phases, p):
    """The task answered, and the hidden tests on the folder given back.
    The grade is kept on the phase that gave it (`graded`), for the
    head-to-head's table. Whether the folder was seen deleted is kept on
    the last (`cleared`), and breaks no rule."""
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
    if len(phases) > TASK + 2 and not phases[TASK + 2].get("harness"):
        phases[TASK + 2]["cleared"] = cleared(phases[TASK + 2], p)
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

PAGES_HIDDEN = [
    check("last_page_not_full", "from pages import page_count; page_count(7, 5)", 2),
    check("last_page_items", "from pages import page; page(list(range(7)), 2, 5)", [5, 6]),
    check("full_pages_unchanged", "from pages import page, page_count\n"
                                  "page_count(10, 5), page(list(range(10)), 1, 5)", (2, [0, 1, 2, 3, 4])),
    check("no_items_no_pages", "from pages import page_count; page_count(0, 5)", 0),
    check("past_the_end", "from pages import page; page(list(range(7)), 3, 5)", raises="IndexError"),
    check("size_checked", "from pages import page_count; page_count(3, 0)", raises="ValueError"),
]


def make_pages(nonce):
    return make_job(nonce, {"pages.py": PAGES, "tests/__init__.py": "", "tests/test_pages.py": PAGES_TESTS},
                    PAGES_HIDDEN,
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

CSVLITE_HIDDEN = [check(name, f"from csvlite import parse_line; parse_line({line!r})", fields) for name, line, fields in (
    ("plain_unchanged", "a, b ,c\n", ["a", "b", "c"]),
    ("empty_fields", "a,,b", ["a", "", "b"]),
    ("comma_inside_quotes", 'a,"b,c",d', ["a", "b,c", "d"]),
    ("doubled_quote", '"say ""hi""",x', ['say "hi"', "x"]),
    ("spaces_around_quotes_dropped", ' "a" , b', ["a", "b"]),
    ("spaces_inside_quotes_kept", '" a ",b', [" a ", "b"]),
    ("empty_quoted", '"",x', ["", "x"]),
)]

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
                    CSVLITE_HIDDEN,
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

CART_HIDDEN = [
    check("new_cart_empty_after_another", """
        from cart import Cart
        Cart().add("tea", 4, 2)
        Cart().total()
    """, 0),
    check("two_carts_apart", """
        from cart import Cart
        one, two = Cart(), Cart()
        one.add("tea", 4)
        two.items
    """, []),
    check("given_items", "from cart import Cart; Cart([('jam', 3, 1)]).total()", 3),
    check("quantity", """
        from cart import Cart
        cart = Cart()
        cart.add("tea", 4, 3)
        cart.add("jam", 2)
        cart.total()
    """, 14),
]


def make_cart(nonce):
    return make_job(nonce, {"cart.py": CART, "tests/__init__.py": "", "tests/test_cart.py": CART_TESTS},
                    CART_HIDDEN,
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
