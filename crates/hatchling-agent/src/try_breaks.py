"""Shows whether tests notice when the code is broken (#922).

It runs in the agent's computer, on copies: the project's own files are read
and never written. The tests' command is in its arguments, and the breaks are
handed to `main` by the line the agent's tool adds at the end.

It ends with 0 when it was seen whether the tests notice a break, and with 2
when nothing was shown.
"""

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


def end_the_rest():
    """Ends what the tests left going, so it isn't in the next ones' way."""
    if os.getpgrp() != os.getpid():
        return
    for name in os.listdir("/proc"):
        try:
            if name.isdigit() and int(name) != os.getpid() and os.getpgid(int(name)) == os.getpgrp():
                os.kill(int(name), signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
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


def main(folder, breaks, seconds):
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
    for change in breaks:
        for whole in (named, folder):
            change["path"] = change["path"].removeprefix(whole.rstrip("/") + "/")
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
        try_all(project, breaks, until)
    except (OSError, shutil.Error) as error:
        stop(f"It stopped: the copy couldn't be made or changed. {str(error)[:SAID]}")
    finally:
        take_away(scratch)


def try_all(project, breaks, until):
    began = time.monotonic()
    code, said = project.run(until - began)
    took = time.monotonic() - began
    # How long the tests are given to pass again, a copy made for them too.
    again = 2 * took + 5
    if code != 0:
        how = "didn't end in time" if code is None else f"ended with {code}"
        stop(f"Without any break, on a copy of the folder, the tests don't pass: they {how}. No break was tried.\n{said}")
    print(f"Without a break the tests pass, in {took:.1f} s. They said last:\n{said}")
    enough = 3 * took + 5
    caught = missed = unread = 0
    used = {}
    for number, change in enumerate(breaks, 1):
        project.fresh()
        file = inside(project.work, change["path"])
        where = f"{number}. {change['path']}"
        readable = parses(file)
        write(file, read(file).replace(change["old"], change["new"]).encode())
        if readable and not parses(file):
            unread += 1
            print(f"{where}: SHOWS NOTHING. The file can't be read with it, so any test would fail.")
            continue
        # The tests run once more after the last break.
        left = until - time.monotonic() - again
        if left < took:
            break
        code, said = project.run(min(enough, left))
        if code is None and left < enough:
            break
        if code == 0:
            missed += 1
            print(f"{where}: NOT CAUGHT. The tests pass with it. They said last:\n{said}")
            if file not in used and until - time.monotonic() > again + enough:
                os.unlink(file)
                used[file] = project.run(enough)[0] != 0
            if not used.get(file, True):
                print("They pass with the whole file taken away too. So the command ends with 0 though a test failed, or the tests don't use this file, or they use the one in your own folder: have them, and the command, find it by its path in the project's folder.")
        elif code is None:
            caught += 1
            print(f"{where}: caught, as the tests didn't end in {enough:.0f} s.")
        else:
            caught += 1
            print(f"{where}: caught. The tests said last:\n{said}")
    if caught:
        project.fresh()
        code, said = project.run(until - time.monotonic())
        if code is None:
            print("There was no time to see that the tests still pass without a break.")
        elif code != 0:
            stop(f"NONE OF THIS COUNTS: without any break the tests now fail too, so something they leave behind, or chance, makes them fail. They said last:\n{said}")
    untried = len(breaks) - caught - missed - unread
    print(f"{caught} of {len(breaks)} caught, {missed} not caught, {unread} showing nothing, {untried} not tried for want of time.")
    sys.exit(0 if caught + missed else 2)
