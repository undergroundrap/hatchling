"""Shows whether tests notice when the code is broken (#922).

It runs in the agent's computer, on copies: the project itself is never
changed. The tests' command is in its arguments, and the breaks are handed
to `main` by the line the agent's tool adds at the end.
"""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

# The most a project may hold to be copied for each break.
MOST_BYTES = 200 * 1024 * 1024
# How much of what the tests said last is shown.
SAID = 300


def stop(why):
    print(why)
    sys.exit(2)


def too_large(folder):
    total = 0
    for at, _, names in os.walk(folder):
        for name in names:
            total += os.lstat(os.path.join(at, name)).st_size
            if total > MOST_BYTES:
                return True
    return False


def inside(folder, path):
    """The file at `path` in `folder`, or None when it leads out of it."""
    file = os.path.realpath(os.path.join(folder, path))
    root = os.path.realpath(folder)
    return file if file.startswith(root + os.sep) and os.path.isfile(file) else None


def read(file):
    with open(file, encoding="utf-8", newline="") as opened:
        return opened.read()


def parses(file):
    """Whether what's in `file` can be run at all, as far as can be told."""
    if file.endswith(".py"):
        try:
            compile(read(file), file, "exec", dont_inherit=True)
        except (SyntaxError, ValueError):
            return False
        return True
    checks = {
        ".js": ["node", "--check"],
        ".cjs": ["node", "--check"],
        ".mjs": ["node", "--check"],
        ".sh": ["bash", "-n"],
        ".bash": ["bash", "-n"],
    }
    check = checks.get(os.path.splitext(file)[1])
    if check is None:
        return True
    quiet = subprocess.DEVNULL
    return subprocess.run([*check, file], stdin=quiet, stdout=quiet, stderr=quiet).returncode == 0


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


def run(command, folder, seconds):
    """Runs the tests in `folder`: their exit code, or None when they didn't
    end in time, and the end of what they said."""
    with tempfile.TemporaryFile() as said:
        try:
            tests = subprocess.Popen(
                command, cwd=folder, stdin=subprocess.DEVNULL, stdout=said, stderr=subprocess.STDOUT
            )
        except OSError as error:
            stop(f"The tests' command didn't start: {error}.")
        try:
            code = tests.wait(seconds)
        except subprocess.TimeoutExpired:
            code = None
            tests.kill()
            tests.wait()
        end_the_rest()
        said.seek(max(0, said.seek(0, os.SEEK_END) - SAID))
        return code, said.read().decode("utf-8", "replace").strip()


def broken(clean, scratch, number, change):
    """A copy of the project with one break in it, and the file that has it."""
    folder = os.path.join(scratch, f"break-{number}", os.path.basename(clean))
    shutil.copytree(clean, folder, symlinks=True)
    file = inside(folder, change["path"])
    text = read(file).replace(change["old"], change["new"])
    # Python knows what it compiled by a file's time, in seconds, and its size:
    # a break of the same size has to have a time of its own.
    later = max(time.time(), os.stat(file).st_mtime + 2)
    with open(file, "w", encoding="utf-8", newline="") as opened:
        opened.write(text)
    os.utime(file, (later, later))
    return folder, file


def unusable(clean, breaks):
    """Everything that keeps a break from being tried, found before any is."""
    wrong = []
    for number, change in enumerate(breaks, 1):
        file = inside(clean, change["path"])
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
    until = time.monotonic() + seconds
    command = sys.argv[2:]
    folder = os.path.realpath(os.path.join("/workspace", folder))
    if not os.path.isdir(folder) or folder == "/":
        stop("There is no such folder.")
    if too_large(folder):
        stop("The folder is too large to copy: name a smaller one, with only the code and its tests.")
    place = "/session" if os.path.isdir("/session") else None
    scratch = tempfile.mkdtemp(prefix="breaks-", dir=place)
    try:
        clean = os.path.join(scratch, os.path.basename(folder))
        shutil.copytree(folder, clean, symlinks=True)
        wrong = unusable(clean, breaks)
        if wrong:
            stop("Nothing was tried. These can't be used:\n" + "\n".join(wrong))
        try_all(command, clean, scratch, breaks, until)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


def try_all(command, clean, scratch, breaks, until):
    first = os.path.join(scratch, "as-it-is", os.path.basename(clean))
    shutil.copytree(clean, first, symlinks=True)
    began = time.monotonic()
    code, said = run(command, first, until - began)
    took = time.monotonic() - began
    if code != 0:
        how = "didn't end in time" if code is None else f"ended with {code}"
        stop(f"Without any break, on a copy of the folder, the tests don't pass: they {how}. No break was tried.\n{said}")
    print(f"Without a break the tests pass, in {took:.1f} s.")
    caught = missed = unread = untried = 0
    for number, change in enumerate(breaks, 1):
        if time.monotonic() + took + 1 > until:
            untried = len(breaks) - number + 1
            break
        folder, file = broken(clean, scratch, number, change)
        where = f"{number}. {change['path']}"
        if not parses(file):
            unread += 1
            print(f"{where}: SHOWS NOTHING. The file can't be read with it, so any test would fail.")
            continue
        code, said = run(command, folder, min(3 * took + 5, until - time.monotonic()))
        shutil.rmtree(os.path.dirname(folder), ignore_errors=True)
        if code == 0:
            missed += 1
            print(f"{where}: NOT CAUGHT. The tests pass with it.")
        elif code is None:
            caught += 1
            print(f"{where}: caught, as the tests didn't end.")
        else:
            caught += 1
            print(f"{where}: caught. The tests said last:\n{said}")
    print(f"{caught} of {len(breaks)} caught, {missed} not caught, {unread} showing nothing, {untried} not tried for want of time.")
    sys.exit(0 if caught == len(breaks) else 1)
