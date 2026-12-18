"""The head-to-head on a subscription: Claude Code run as the account it's
signed in as, by a harness running as root (`rival --as-user`).

The account runs a model with a shell, so it's untrusted, and root never
touches what the account can write. A job's top folder and its settings
are root's; the account is handed its working and memory folders as they
are made, before anything of its own runs. Everything the harness does
inside them afterwards (a file sent, a project unpacked or read back, its
memory read, the folders emptied) is done by `HELPER`, run as the account,
so the kernel holds it to what the account may do: no link it planted
leads root anywhere.

Each run as the account is the first process of a PID namespace of its
own (`contained`): when it ends, the kernel ends everything it started,
whatever forked or left itself running. Before each message the harness
checks that nothing of the account's is running, and after each that
nothing which steers a later run (`WATCHED`: instructions, settings, hooks,
the program itself) changed in its home: a run that changed one stops the
head-to-head, as the runs after it wouldn't start alike.
"""
import json
import os
import subprocess
import sys

# What in the account's home steers a later run, and is compared after
# every message with what it was when the head-to-head started. Of its
# plugins, those installed (enabled in its settings): Claude Code writes
# its own records beside them on every run.
WATCHED = (".claude/CLAUDE.md", ".claude/settings.json", ".claude/settings.local.json", ".claude/agents",
           ".claude/commands", ".claude/skills", ".claude/hooks", ".claude/output-styles", ".claude/rules",
           ".claude/plugins/installed_plugins.json", ".claude/plugins/cache", "CLAUDE.md", ".local/bin", ".local/share/claude", ".bashrc", ".profile",
           ".bash_profile", ".bash_login", ".config", ".ssh")

# The most of a project read back: a file, and all of them.
READ_FILE = 4 * 1024 * 1024
READ_ALL = 32 * 1024 * 1024

# Run as the account (`helper`): an operation's name as its argument, its
# input as JSON on stdin, its answer as JSON on stdout. Only the standard
# library, and nothing of the harness's: the account can't read the harness.
HELPER = r'''
import base64, hashlib, io, json, os, shutil, stat, sys, tarfile

QUIET = getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)


def regular(path, most):
    """A regular file's first `most` bytes, never through a link nor from a
    pipe; with its size."""
    try:
        if not stat.S_ISREG(os.lstat(path).st_mode):
            return None, 0
        fd = os.open(path, os.O_RDONLY | QUIET)
    except OSError:
        return None, 0
    with os.fdopen(fd, "rb") as file:
        size = os.fstat(file.fileno())
        if not stat.S_ISREG(size.st_mode):
            return None, 0
        return file.read(most), size.st_size


def files(folder):
    """Each file under `folder`, never through a link: none if `folder`
    itself is one."""
    try:
        if not stat.S_ISDIR(os.lstat(folder).st_mode):
            return
    except OSError:
        return
    for at, dirs, names in os.walk(folder):
        dirs.sort()
        for name in sorted(names):
            yield os.path.join(at, name)


def write(path, data, new):
    flags = os.O_WRONLY | os.O_CREAT | (os.O_EXCL if new else os.O_TRUNC) | QUIET
    fd = os.open(path, flags, 0o644)
    with os.fdopen(fd, "wb") as out:
        out.write(data)


def plain(name):
    return name and name not in (".", "..") and not any(c in name for c in "/\\:\0")


def place(ask):
    if not plain(ask["name"]):
        raise ValueError("not a file's name")
    write(os.path.join(ask["folder"], ask["name"]), base64.b64decode(ask["data"]), True)
    return {"name": ask["name"]}


def unpack(ask):
    archive = os.path.join(ask["folder"], ask["archive"])
    data, _ = regular(archive, 64 * 1024 * 1024)
    if data is None:
        raise ValueError("the archive isn't a file")
    into = os.path.join(ask["folder"], ask["dir"])
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        for member in tar.getmembers():
            parts = member.name.split("/")
            if not member.isfile() or member.name.startswith("/") or ".." in parts or not all(map(plain, parts)):
                continue
            target = os.path.join(into, *parts)
            os.makedirs(os.path.dirname(target), exist_ok=True)
            write(target, tar.extractfile(member).read(), False)
    os.remove(archive)
    return {}


def read(ask):
    out, used, cut = [], 0, False
    for full in files(ask["folder"]):
        data, size = regular(full, ask["most_file"] + 1)
        if data is None:
            continue
        if size > ask["most_file"] or used + len(data) > ask["most"]:
            cut = True
            continue
        used += len(data)
        out.append({"path": os.path.relpath(full, ask["folder"]).replace(os.sep, "/"),
                    "data": base64.b64encode(data).decode()})
    return {"files": out, "cut": cut}


def kept(ask):
    out, used = {}, 0
    for full in files(ask["folder"]):
        left = max(0, ask["most"] - used)
        data, _ = regular(full, 4 * left)
        if data is None:
            continue
        words = data.decode("utf-8", "replace")[:left]
        used += len(words)
        out[os.path.relpath(full, ask["folder"])] = words
    return out


def clear(ask):
    left = []
    for folder in ask["folders"]:
        try:
            names = os.listdir(folder)
        except OSError:
            continue
        for name in names:
            path = os.path.join(folder, name)
            try:
                if stat.S_ISDIR(os.lstat(path).st_mode):
                    shutil.rmtree(path)
                else:
                    os.remove(path)
            except OSError:
                left.append(path)
    return {"left": left}


def described(path):
    """What `path` holds, as a hash: each entry's name, kind, and bytes or
    link; "absent" if there's nothing there."""
    if not os.path.lexists(path):
        return "absent"
    digest = hashlib.sha256()
    entries = [path]
    if stat.S_ISDIR(os.lstat(path).st_mode):
        entries = []
        for at, dirs, names in os.walk(path):
            dirs.sort()
            entries += [os.path.join(at, name) for name in sorted(dirs + names)]
    for entry in entries:
        mode = os.lstat(entry).st_mode
        digest.update(os.path.relpath(entry, path).encode("utf-8", "surrogateescape") + b"\0")
        if stat.S_ISLNK(mode):
            digest.update(b"link " + os.readlink(entry).encode("utf-8", "surrogateescape"))
        elif stat.S_ISREG(mode):
            fd = os.open(entry, os.O_RDONLY | QUIET)
            with os.fdopen(fd, "rb") as file:
                for block in iter(lambda: file.read(1 << 20), b""):
                    digest.update(block)
        else:
            digest.update(b"kind " + str(stat.S_IFMT(mode)).encode())
        digest.update(b"\0")
    return digest.hexdigest()


def watch(ask):
    return {rel: described(os.path.join(ask["home"], rel)) for rel in ask["paths"]}


DO = {"place": place, "unpack": unpack, "read": read, "kept": kept, "clear": clear, "watch": watch}
sys.stdout.write(json.dumps(DO[sys.argv[1]](json.loads(sys.stdin.read()))))
'''


class Uncontained(Exception):
    """Something of the account's outlived a run, or a run changed what
    steers the runs after it: the head-to-head stops."""


class HelperFailed(Exception):
    """What the harness did as the account failed."""


def account(name):
    """The account Claude Code is signed in as: not root, and one the
    harness may run as (it's root, or that account)."""
    import pwd
    try:
        user = pwd.getpwnam(name)
    except KeyError:
        raise ValueError(f"there's no account {name}") from None
    if user.pw_uid == 0:
        raise ValueError("Claude Code isn't run as root")
    if os.geteuid() not in (0, user.pw_uid):
        raise ValueError(f"only root, or {name} itself, may run it as {name}")
    return user


def handing(user):
    """Whether the harness runs things as another account than its own."""
    return bool(user) and os.name == "posix" and os.geteuid() != user.pw_uid


def contained(args, user):
    """`args` run as `user`: the first process of a PID namespace of its
    own, so nothing it starts outlives it, with no groups, capabilities or
    way to gain privileges. As they are when the harness is that account."""
    if not handing(user):
        return list(args)
    return ["unshare", "--pid", "--fork", "--kill-child=SIGKILL", "--",
            "setpriv", f"--reuid={user.pw_uid}", f"--regid={user.pw_gid}", "--clear-groups",
            "--inh-caps=-all", "--bounding-set=-all", "--no-new-privs", "--", *args]


def quiet():
    """What a run is started with besides its arguments: no terminal to
    read or type into, and a session of its own."""
    return {"stdin": subprocess.DEVNULL, "start_new_session": os.name == "posix"}


def helper(op, ask, user, wait=300):
    """`op` done by `HELPER` as `user`, with none of the harness's
    environment: its answer."""
    env = {name: os.environ[name] for name in ("PATH", "SYSTEMROOT", "LANG") if name in os.environ}
    args = contained([sys.executable, "-I", "-S", "-c", HELPER, op], user)
    try:
        done = subprocess.run(args, input=json.dumps(ask).encode(), capture_output=True, timeout=wait,
                              check=False, env=env, start_new_session=os.name == "posix")
    except (OSError, subprocess.TimeoutExpired) as error:
        raise HelperFailed(f"the harness's {op} as the account failed: {error}") from None
    if done.returncode != 0:
        said = done.stderr.decode("utf-8", "replace").strip()[-300:]
        raise HelperFailed(f"the harness's {op} as the account failed: {said}")
    return json.loads(done.stdout)


def loose(user):
    """The account's processes running now, which the harness didn't
    start: [pid]."""
    if not handing(user):
        return []
    found = subprocess.run(["pgrep", "-u", str(user.pw_uid)], capture_output=True, check=False)
    return found.stdout.decode().split()
