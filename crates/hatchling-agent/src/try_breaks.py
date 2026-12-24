"""Shows whether tests notice when the code is broken (#922).

It runs in the agent's computer, on copies: the project's own files are read
and never written. The tests' command is in its arguments, and the breaks are
handed to `main` by the line the agent's tool adds at the end.

It ends with 0 when it was seen whether the tests notice a break, and with 2
when nothing was shown.
"""

import ast
import json
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time

# The most a project may hold, in bytes on the disk. Two copies are kept at a
# time.
MOST_BYTES = 150 * 1024 * 1024
# The most breaks picked here.
MOST = 10
# The most breaks kept that got past tests, how many of them are tried again
# at a time, and how often one may get past them before it's taken as a break
# nobody can notice.
KEPT, AGAIN, PAST = 40, 5, 3
# How much of what the tests said last is shown.
SAID = 600
NAME = "breaks-"


def stop(why):
    print(why)
    sys.exit(2)


def size(folder):
    """What the files in `folder` take, or None when it's too much."""
    total = 0
    for at, _, names in os.walk(folder):
        for name in names:
            total += (os.lstat(os.path.join(at, name)).st_size // 4096 + 1) * 4096
            if total > MOST_BYTES:
                return None
    return total


def take_away(folder):
    """Takes `folder` away, with what the tests made unwritable in it."""
    shutil.rmtree(folder, ignore_errors=True)
    if os.path.isdir(folder):
        for at, folders, _ in os.walk(folder):
            for name in folders:
                if not os.path.islink(os.path.join(at, name)):
                    os.chmod(os.path.join(at, name), 0o700)
        shutil.rmtree(folder, ignore_errors=True)


def clear_old(place):
    """Takes away what a script that was stopped midway left there."""
    for name in os.listdir(place):
        owner = re.match(NAME + r"(\d+)-", name)
        if owner is None:
            continue
        try:
            with open(f"/proc/{owner[1]}/cmdline", "rb") as opened:
                going = b"try-breaks" in opened.read()
        except OSError:
            going = False
        if not going:
            take_away(os.path.join(place, name))


def inside(folder, path):
    """The file at `path` in `folder`, or None when it leads out of it."""
    file = os.path.realpath(os.path.join(folder, path))
    root = os.path.realpath(folder)
    return file if file.startswith(root + os.sep) and os.path.isfile(file) else None


def read(file):
    with open(file, encoding="utf-8", newline="") as opened:
        return opened.read()


def write(file, data):
    """Writes `data` with a time of its own. Python knows what it compiled by a
    file's time, in seconds, and its size: a change that keeps both isn't seen."""
    was = os.stat(file)
    later = max(time.time(), was.st_mtime + 2)
    os.chmod(file, was.st_mode | stat.S_IWUSR)
    with open(file, "wb") as opened:
        opened.write(data)
    os.utime(file, (later, later))


def lead_here(clean, folder, work):
    """Has what names the project by its whole path name the copy the tests run
    in instead, or they would test the code that isn't broken."""
    whole = re.compile(re.escape(os.fsencode(folder)) + rb"(?![\w.-])")
    there = os.fsencode(work).replace(b"\\", rb"\\")
    for at, folders, names in os.walk(clean):
        for name in folders + names:
            file = os.path.join(at, name)
            if os.path.islink(file):
                target = os.fsencode(os.readlink(file))
                if whole.match(target):
                    os.unlink(file)
                    os.symlink(whole.sub(there, target), file)
            elif os.path.isfile(file):
                with open(file, "rb") as opened:
                    data = opened.read()
                if whole.search(data) and b"\0" not in data:
                    write(file, whole.sub(there, data))


def parses(file):
    """Whether what's in `file` can be read as what it is, as far as can be
    told here."""
    ending = os.path.splitext(file)[1]
    try:
        with open(file, "rb") as opened:
            data = opened.read()
        if ending == ".py":
            compile(data, file, "exec", dont_inherit=True)
        elif ending == ".json":
            json.loads(data)
    except (SyntaxError, ValueError):
        return False
    checks = {".sh": ["bash", "-n"], ".bash": ["bash", "-n"]}
    checks.update(dict.fromkeys([".js", ".cjs", ".mjs"], ["node", "--check"]))
    if ending not in checks:
        return True
    quiet = subprocess.DEVNULL
    return subprocess.run([*checks[ending], file], stdin=quiet, stdout=quiet, stderr=quiet).returncode == 0


def group_of(process):
    """The group `process` is in. The agent's computer ends a program that asks
    the kernel (`os.getpgid`), so it's read in `/proc` (#1468)."""
    with open(f"/proc/{process}/stat", "rb") as about:
        # After the program's name, which may hold anything: its state, what
        # started it, and its group.
        return int(about.read().rpartition(b")")[2].split()[2])


def end_the_rest():
    """Ends what the tests left going, so it isn't in the next ones' way."""
    if os.getpgrp() != os.getpid():
        return
    for name in os.listdir("/proc"):
        try:
            if name.isdigit() and int(name) != os.getpid() and group_of(name) == os.getpgrp():
                os.kill(int(name), signal.SIGKILL)
        except (ProcessLookupError, FileNotFoundError, PermissionError):
            pass


class Project:
    """The project's copy, and the one place its tests run in."""

    def __init__(self, folder, scratch, command):
        name = os.path.basename(folder)
        self.clean = os.path.join(scratch, "clean", name)
        self.work = os.path.join(scratch, "work", name)
        self.own = os.path.join(scratch, "tmp")
        shutil.copytree(folder, self.clean, symlinks=True)
        lead_here(self.clean, folder, self.work)
        whole = re.compile(re.escape(folder) + r"(?![\w.-])")
        self.here = lambda text: whole.sub(lambda _: self.work, text)
        self.command = [self.here(word) for word in command]
        # A line whose last program is `tail` ends well whatever the tests do.
        if self.command[0] in ("sh", "bash") and re.fullmatch("-[a-z]*c", "".join(self.command[1:2])):
            self.command[:1] = ["bash", "-o", "pipefail"]

    def fresh(self):
        """Puts the project as it is where the tests run."""
        for folder in (self.work, self.own):
            take_away(folder)
        shutil.copytree(self.clean, self.work, symlinks=True)
        os.mkdir(self.own)

    def run(self, seconds):
        """Runs the tests: their exit code, or None when they didn't end in
        time, and the end of what they said."""
        try:
            tests = subprocess.Popen(
                self.command,
                cwd=self.work,
                env={**os.environ, "TMPDIR": self.own},
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
            )
        except OSError as error:
            stop(f"The tests' command didn't start: {error}.")
        said = bytearray()

        def listen():
            while part := tests.stdout.read1(65536):
                said.extend(part)
                del said[:-SAID]

        listener = threading.Thread(target=listen, daemon=True)
        listener.start()
        try:
            code = tests.wait(max(0.0, seconds))
        except subprocess.TimeoutExpired:
            code = None
            tests.kill()
            tests.wait()
        end_the_rest()
        listener.join(1)
        return code, bytes(said).decode("utf-8", "replace").strip()


def unusable(project, breaks):
    """Everything that keeps a break from being tried, found before any is."""
    wrong = []
    for number, change in enumerate(breaks, 1):
        file = inside(project.work, change["path"])
        times = 0
        try:
            if file and change["old"]:
                times = read(file).count(change["old"])
        except ValueError:
            file = None
        if file is None:
            wrong.append(f"{number}. {change['path']}: no such text file in the folder.")
        elif times != 1:
            wrong.append(f"{number}. {change['path']}: 'old' is in it {times} times, not once.")
        elif change["old"] == change["new"]:
            wrong.append(f"{number}. {change['path']}: 'new' is the same as 'old'.")
    return wrong


# What a comparison is made: a limit is moved by one, the others are turned.
TURNED = {
    ast.Lt: (r"<", "<="), ast.LtE: (r"<=", "<"), ast.Gt: (r">", ">="), ast.GtE: (r">=", ">"),
    ast.Eq: (r"==", "!="), ast.NotEq: (r"!=", "=="), ast.In: (r"in", "not in"), ast.NotIn: (r"not\s+in", "in"),
    ast.Is: (r"is", "is not"), ast.IsNot: (r"is\s+not", "is"), ast.And: (r"and", "or"), ast.Or: (r"or", "and"),
    ast.Add: (r"\+", "-"), ast.Sub: (r"-", "+"),
}


# What only asks where the code runs: no test sees both sides of it.
WHERE = {"__name__", "TYPE_CHECKING", "typing.TYPE_CHECKING", "sys.platform", "sys.version_info"}


def where(test):
    return any(isinstance(one, ast.expr) and ast.unparse(one) in WHERE for one in ast.walk(test))


def names(node):
    return {one.id for one in ast.walk(node) if isinstance(one, ast.Name)}


def clamps(node):
    """Whether `node` only picks one of the two its limit is between: when
    they're the same, both ways give the same."""
    if not isinstance(node, (ast.If, ast.IfExp)) or not isinstance(node.test, ast.Compare):
        return False
    if not isinstance(node.test.ops[0], (ast.Lt, ast.LtE, ast.Gt, ast.GtE)):
        return False
    if isinstance(node, ast.IfExp):
        picks = [node.body, node.orelse]
    elif len(node.body) == 1 and isinstance(node.body[0], ast.Assign) and all(map(clamps, node.orelse)):
        picks = [node.body[0].targets[0], node.body[0].value]
    else:
        return False
    sides = [node.test.left, node.test.comparators[0]]
    return sorted(map(ast.unparse, picks)) == sorted(map(ast.unparse, sides))


def joins(node):
    """Whether `node` is a text or a list, which nothing is taken from."""
    if isinstance(node, ast.BinOp):
        return joins(node.left) or joins(node.right)
    texts = isinstance(node, ast.Constant) and isinstance(node.value, (str, bytes))
    return texts or isinstance(node, (ast.JoinedStr, ast.List, ast.ListComp, ast.Tuple))


def turned(node):
    """How `node` can be broken: how telling that is, the least first, where,
    what's there, and what to put there. None when it can't be."""
    if not isinstance(node, (ast.stmt, ast.expr)):
        return None
    begin, end = (node.lineno, node.col_offset), (node.end_lineno, node.end_col_offset)
    between = None
    if isinstance(node, ast.Compare):
        limit = isinstance(node.ops[0], (ast.Lt, ast.LtE, ast.Gt, ast.GtE))
        between = 0 if limit else 3, node.left, node.ops[0], node.comparators[0]
    elif isinstance(node, ast.BoolOp):
        between = 2, node.values[0], node.op, node.values[1]
    elif isinstance(node, ast.BinOp) and type(node.op) in TURNED and not joins(node):
        between = 4, node.left, node.op, node.right
    elif isinstance(node, ast.Raise) and "NotImplementedError" not in names(node):
        return 1, begin, end, r"(?s).+", "pass"
    elif isinstance(node, ast.Return) and node.value and not isinstance(node.value, ast.Constant):
        return 5, begin, end, r"(?s).+", "return None"
    elif isinstance(node, (ast.If, ast.IfExp)) and (
            clamps(node) or not isinstance(node.test, (ast.Compare, ast.BoolOp))):
        test = node.test
        begin, end = (test.lineno, test.col_offset), (test.end_lineno, test.end_col_offset)
        return 6, begin, end, r"(?s)(.+)", r"not (\1)"
    if between is None:
        return None
    telling, left, op, right = between
    begin, end = (left.end_lineno, left.end_col_offset), (right.lineno, right.col_offset)
    return telling, begin, end, *TURNED[type(op)]


def parts(tree):
    """The functions in `tree`, each with what's in it and in no function of
    its own, and then what's in none."""
    found, loose = {}, []
    waiting = [(child, None) for child in ast.iter_child_nodes(tree)]
    while waiting:
        node, part = waiting.pop(0)
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            part = node
        # Python before 3.12 has another place for what's in an f-string.
        if isinstance(node, (ast.JoinedStr, ast.Assert)):
            continue
        if isinstance(node, (ast.If, ast.IfExp)) and where(node.test):
            waiting += [(child, part) for child in ast.walk(ast.Module(node.orelse, [])) if child in node.orelse]
            continue
        (loose if part is None else found.setdefault(part, [])).append(node)
        skipped = node.test if clamps(node) else None
        waiting += [(child, part) for child in ast.iter_child_nodes(node) if child is not skipped]
    return [*found.values(), loose]


def picked(path, text, name):
    """The breaks for a file of Python, or for the function or class `name`
    in it, a list for each of its functions, the most telling first."""
    tree = ast.parse(text.removeprefix("\ufeff"))
    kinds = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)
    # A method is named as `A.b` or `A::b`.
    for one in name.replace("::", ".").split(".") if name else []:
        inner = [node for node in ast.walk(tree) if node is not tree and isinstance(node, kinds) and node.name == one]
        if not inner:
            raise LookupError(name)
        tree = ast.Module(inner, [])
    data = text.encode()
    lines = [0]
    for line in data.splitlines(keepends=True):
        lines.append(lines[-1] + len(line))
    # What Python counts from, where a file begins with a mark.
    lines[0] = len(data) - len(data.removeprefix("\ufeff".encode()))
    every = []
    for nodes in parts(tree):
        some = []
        for telling, begin, end, old, new in filter(None, map(turned, nodes)):
            at, to = (lines[line - 1] + column for line, column in (begin, end))
            was = data[at:to].decode()
            # A word in a comment isn't the one meant.
            if "#" in was and new in {to for _, to in TURNED.values()}:
                continue
            made = re.sub(old, new, was, count=1)
            if made != was:
                some.append((telling, at, {
                    "path": path, "at": (len(data[:at].decode()), len(data[:to].decode())), "new": made,
                    "says": f", line {begin[0]}: `{shown(data, at, to, was)}` made `{shown(data, at, to, made)}`",
                }))
        some.sort(key=lambda one: one[:2])
        every.append([change for _, _, change in some])
    return every


def shown(data, at, to, text):
    """`text`, put where `at` to `to` is, with the rest of its line."""
    start = data.rfind(b"\n", 0, at) + 1
    end = data.find(b"\n", to)
    before = data[start:at].decode()
    if len(before) > 60:
        before = "... " + before[-50:]
    line = before + text + data[to:end if end >= 0 else None].decode()
    return " ".join(line.split())[:120]


# What a program asks the machine, its settings or the clock for.
ASKED = {
    "os.cpu_count", "os.environ", "os.getenv", "os.name", "os.uname", "sys.byteorder", "sys.maxsize", "sys.platform",
    "sys.version_info", "time.time", "time.localtime", "datetime.now", "datetime.datetime.now", "date.today",
    "datetime.date.today",
}


def asks(text, line):
    """What the function around `line` asks the machine for: a test on this
    one may see only one of its ways."""
    try:
        around = [node for node in ast.walk(ast.parse(text.removeprefix("\ufeff")))
                  if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.lineno <= line <= node.end_lineno]
    except (SyntaxError, ValueError, RecursionError):
        return []
    if not around:
        return []
    told = {ast.unparse(node) for node in ast.walk(max(around, key=lambda node: node.lineno)) if isinstance(node, ast.Attribute)}
    return sorted(name for name in told if name in ASKED or name.startswith("platform."))


def whole(text, change):
    """`change` in whole lines, as many as make it one place in `text`: how it
    can be found again."""
    start, end = place_of(text, change)
    first, last = text.rfind("\n", 0, start) + 1, text.find("\n", end)
    last = len(text) if last < 0 else last
    while first and text.count(text[first:last]) > 1:
        first = text.rfind("\n", 0, first - 1) + 1
    return text[first:last], text[first:start] + change["new"] + text[end:last]


class Kept:
    """The breaks that got past a project's tests. They're kept by its folder,
    not in it, and tried again whenever their file is broken."""

    def __init__(self, project, folder, place):
        self.project, self.folder = project, folder
        self.file = os.path.join(place, ".hatchling", "breaks-that-got-past.json")
        try:
            every = json.loads(read(self.file))
        except (OSError, ValueError):
            every = []
        texts = "folder", "path", "old", "new"
        self.every = [
            one for one in (every if isinstance(every, list) else [])
            if isinstance(one, dict) and all(isinstance(one.get(key), str) for key in texts) and isinstance(one.get("past"), int)
        ]

    def key(self, change):
        """How `change` is kept, naming the project and not its copy. Asked
        before any file is broken."""
        found = whole(read(inside(self.project.work, change["path"])), change)
        return self.folder, change["path"], *(text.replace(self.project.work, self.folder) for text in found)

    @staticmethod
    def key_of(one):
        return one["folder"], one["path"], one["old"], one["new"]

    def due(self, breaks):
        """What's tried again beside `breaks`: before them what got past the
        tests last time, and after them what was caught since."""
        paths = {change["path"] for change in breaks}
        for change in breaks:
            change["kept"] = self.key(change)
        asked = {change["kept"] for change in breaks}
        before, after = [], []
        for one in list(self.every):
            if one["folder"] != self.folder or one["path"] not in paths or self.key_of(one) in asked:
                continue
            old, new = self.project.here(one["old"]), self.project.here(one["new"])
            if read(inside(self.project.work, one["path"])).count(old) != 1:
                # The code it was for is gone.
                self.every.remove(one)
                continue
            line = " ".join(new.split())[:120] or "nothing"
            says = f", which got past the tests before: `{line}`"
            again = {"path": one["path"], "old": old, "new": new, "says": says, "kept": self.key_of(one)}
            (before if one["past"] else after).append(again)
        before = before[:AGAIN]
        return before, after[:AGAIN - len(before)]

    def saw(self, change, past):
        """Notes what the tests did with `change`, the last seen at the end.
        Whether it's one that's given up."""
        key = change["kept"]
        was = next((one for one in self.every if self.key_of(one) == key), None)
        if was is None and not past:
            return False
        if was:
            self.every.remove(was)
        times = was["past"] + 1 if was and past else int(past)
        if times < PAST:
            self.every.append({**dict(zip(("folder", "path", "old", "new"), key)), "past": times})
        return times >= PAST

    def keep(self):
        if not self.every and not os.path.exists(self.file):
            return
        try:
            os.makedirs(os.path.dirname(self.file), exist_ok=True)
            made = f"{self.file}.{os.getpid()}"
            with open(made, "w", encoding="utf-8") as opened:
                json.dump(self.every[-KEPT:], opened)
            os.replace(made, self.file)
        except OSError as error:
            print(f"The breaks that got past couldn't be kept for next time: {error}.")


def pick(project, files):
    """Breaks for `files`, of one function after the other, so each has some
    before any has many."""
    every, wrong = [], []
    for named in files:
        path, _, name = named.partition("::")
        file = inside(project.work, path)
        if file is None or not path.endswith(".py"):
            wrong.append(f"{path}: no such file of Python in the folder. For another language, name the breaks yourself.")
            continue
        try:
            every += picked(path, read(file), name)
        except (SyntaxError, ValueError, RecursionError):
            wrong.append(f"{path}: Python can't read it.")
        except LookupError:
            wrong.append(f"{path}: there's no function or class {name} in it.")
    if wrong:
        stop("Nothing was tried. These can't be used:\n" + "\n".join(wrong))
    turns, seen = [], set()
    for turn in range(max(map(len, every), default=0)):
        for change in [some[turn] for some in every if turn < len(some)]:
            key = change["path"], change["at"], change["new"]
            if key not in seen:
                seen.add(key)
                turns.append(change)
    if not turns:
        stop("Nothing was tried: no comparison, limit, error or result to break was found. Name the breaks yourself.")
    if len(turns) > MOST:
        others = "name the breaks yourself" if all("::" in file for file in files) else "name one function: path::name"
        print(f"{MOST} of the {len(turns)} breaks found are tried. For others, {others}.")
    return turns[:MOST]


def place_of(text, change):
    """Where in `text` what `change` takes out begins and ends."""
    if "at" in change:
        return change["at"]
    at = text.find(change["old"])
    return at, at + len(change["old"])


def broken(text, change):
    start, end = place_of(text, change)
    return text[:start] + change["new"] + text[end:]


def main(folder, breaks, seconds, files):
    sys.stdout.reconfigure(line_buffering=True)
    until = time.monotonic() + seconds
    named = os.path.join("/workspace", folder)
    folder = os.path.realpath(named)
    if not os.path.isdir(folder):
        stop("There is no such folder.")
    place = "/session" if os.path.isdir("/session") else tempfile.gettempdir()
    if os.path.commonpath([folder, os.path.realpath(place)]) == folder:
        stop("Name the project's own folder, not one that holds everything.")
    clear_old(place)
    takes = size(folder)
    if takes is None or takes * 3 > shutil.disk_usage(place).free:
        stop("The folder is too large to copy: name a smaller one, with only the code and its tests.")
    for whole in (named.rstrip("/") + "/", folder + "/"):
        files = [file.removeprefix(whole) for file in files]
        for change in breaks:
            change["path"] = change["path"].removeprefix(whole)
    scratch = tempfile.mkdtemp(prefix=f"{NAME}{os.getpid()}-", dir=place)
    try:
        project = Project(folder, scratch, sys.argv[2:])
        project.fresh()
        # The copy's files name the copy already, so the breaks do too.
        for change in breaks:
            change.update(old=project.here(change["old"]), new=project.here(change["new"]))
        wrong = unusable(project, breaks)
        if wrong:
            stop("Nothing was tried. These can't be used:\n" + "\n".join(wrong))
        kept = Kept(project, folder, "/workspace" if os.path.isdir("/workspace") else place)
        try_all(project, breaks or pick(project, files), kept, until)
    except (OSError, shutil.Error) as error:
        stop(f"It stopped: the copy couldn't be made or changed. {str(error)[:SAID]}")
    finally:
        take_away(scratch)


def try_all(project, breaks, kept, until):
    before, after = kept.due(breaks)
    breaks = [*before, *breaks, *after]
    began = time.monotonic()
    code, said = project.run(until - began)
    took = time.monotonic() - began
    # How long the tests are given to pass again, a copy made for them too.
    again = 2 * took + 5
    if code != 0:
        how = "didn't end in time" if code is None else f"ended with {code}"
        if code in (-31, 159):
            how += ", most likely for asking the system for something this computer doesn't allow, so again they'd end the same way"
        stop(f"Without any break, on a copy of the folder, the tests don't pass: they {how}. No break was tried.\n{said}")
    print(f"Without a break the tests pass, in {took:.1f} s. They said last:\n{said}")
    enough = 3 * took + 5
    caught = missed = unread = 0
    used, seen = {}, []
    for number, change in enumerate(breaks, 1):
        project.fresh()
        file = inside(project.work, change["path"])
        where = f"{number}. {change['path']}{change.get('says', '')}"
        readable = parses(file)
        text = read(file)
        write(file, broken(text, change).encode())
        if readable and not parses(file):
            unread += 1
            print(f"{where}: SHOWS NOTHING. The file can't be read with it, so any test would fail.")
            continue
        # The tests run once more after the last break. With no time left,
        # this run is over at once, and doesn't count.
        left = until - time.monotonic() - again
        code, said = project.run(min(enough, left))
        if code is None and left < enough:
            break
        if code == 0:
            missed += 1
            print(f"{where}: NOT CAUGHT. The tests pass with it. They said last:\n{said}")
            seen.append((change, True))
            asked = asks(text, text.count("\n", 0, place_of(text, change)[0]) + 1) if file.endswith(".py") else []
            if asked:
                print(f"That code asks for {', '.join(asked)}, so a test here may see only one of its ways. Have it take that as an argument, so a test can choose. If it can't, say in your answer that this wasn't tried here.")
            if file not in used and until - time.monotonic() > again + enough:
                os.unlink(file)
                used[file] = project.run(enough)[0] != 0
            if not used.get(file, True):
                print("They pass with the whole file taken away too. So the command ends with 0 though a test failed, or the tests don't use this file, or they use the one in your own folder: have them, and the command, find it by its path in the project's folder.")
        elif code is None:
            caught += 1
            seen.append((change, False))
            print(f"{where}: caught, as the tests didn't end in {enough:.0f} s.")
        else:
            caught += 1
            seen.append((change, False))
            print(f"{where}: caught. The tests said last:\n{said}")
    if caught:
        project.fresh()
        code, said = project.run(until - time.monotonic())
        if code is None:
            print("There was no time to see that the tests still pass without a break.")
        elif code != 0:
            stop(f"NONE OF THIS COUNTS: without any break the tests now fail too, so something they leave behind, or chance, makes them fail. They said last:\n{said}")
    given_up = sum([kept.saw(change, past) for change, past in seen])
    kept.keep()
    if given_up:
        print(f"{given_up} got past the tests {PAST} times now, and won't be tried again unless you name it.")
    untried = len(breaks) - caught - missed - unread
    print(f"{caught} of {len(breaks)} caught, {missed} not caught, {unread} showing nothing, {untried} not tried for want of time.")
    sys.exit(0 if caught + missed else 2)
