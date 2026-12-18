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

Each run as the account is in a PID namespace of its own, under a root
shell that is the namespace's first process (`pid_namespace`): when it
ends, the kernel ends everything in the namespace, whatever forked or left
itself running, and it ends with the harness. A job's folders are made
under a folder only root can write (`JOBS`), as Claude Code reads a
CLAUDE.md in any folder above where it works. `host_reach` says what would
let a run past the account to the machine's host. Before each message the harness
checks that nothing of the account's is running, and after each that
nothing which steers a later run (`WATCHED`: instructions, settings, hooks,
the program itself) changed in its home: a run that changed one stops the
head-to-head, as the runs after it wouldn't start alike.
"""
import json
import os
import signal
import stat
import subprocess
import sys

# The programs the harness starts as root, by their paths: not found
# through a PATH while it works in the account's folder.
UNSHARE, SETPRIV, PGREP, SH = "/usr/bin/unshare", "/usr/bin/setpriv", "/usr/bin/pgrep", "/bin/sh"

# Where a job's folders are made when it runs as another account.
JOBS = "/srv/hatchling-bench"

# What in the account's home steers a later run, and is compared after
# every message with what it was when the head-to-head started. Of its
# plugins, those installed (enabled in its settings): Claude Code writes
# its own records beside them on every run. Not `.claude.json`, which it
# rewrites on every run: its MCP servers aren't used (`--strict-mcp-config`)
# and what it allows is kept by folder, and each job's folder is new.
WATCHED = (".claude/CLAUDE.md", ".claude/settings.json", ".claude/settings.local.json", ".claude/agents",
           ".claude/commands", ".claude/skills", ".claude/hooks", ".claude/output-styles", ".claude/rules",
           ".claude/plugins/installed_plugins.json", ".claude/plugins/cache", ".claude/local", "CLAUDE.md",
           ".local/bin", ".local/share/claude", ".local/lib", ".bashrc", ".bash_aliases", ".profile",
           ".bash_profile", ".bash_login", ".gitconfig", ".config", ".ssh")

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
        digest.update(b"mode " + oct(stat.S_IMODE(mode)).encode() + b"\0")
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


def pid_namespace(args, uid, gid):
    """`args` run as `uid`:`gid`, under a root shell that is the first
    process of a PID namespace of their own: when the shell ends, so does
    everything in the namespace, and the shell ends with the harness. (A
    process keeps the signal its parent's death sends only while its user
    doesn't change: so it's the shell's, which stays root and runs them,
    not theirs; and the `exit` after them keeps a shell that would run its
    last command in its own place from becoming theirs.) No groups,
    capabilities or way to gain privileges."""
    drop = (f'{SETPRIV} --reuid={uid} --regid={gid} --clear-groups --inh-caps=-all --bounding-set=-all '
            '--no-new-privs -- "$@"; exit $?')
    return [UNSHARE, "--pid", "--fork", "--kill-child=SIGKILL", "--", SH, "-c", drop, "sh", *args]


def contained(args, user):
    """`args` run as `user` (`pid_namespace`); as they are when the harness
    is that account."""
    if not handing(user):
        return list(args)
    return pid_namespace(args, user.pw_uid, user.pw_gid)


def finished(args, wait, given=None, **how):
    """`args` run to their end, or for `wait` seconds and then killed with
    everything in their session: with no terminal to read or type into
    (stdin is `given`, or nothing). (stdout, stderr, exit code, timed out)."""
    posix = os.name == "posix"
    child = subprocess.Popen(args, stdin=subprocess.DEVNULL if given is None else subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=posix,
                             creationflags=0 if posix else subprocess.CREATE_NEW_PROCESS_GROUP, **how)
    try:
        out, err = child.communicate(given, timeout=wait)
        return out, err, child.returncode, False
    except subprocess.TimeoutExpired:
        if posix:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        else:
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(child.pid)], capture_output=True, check=False)
        out, err = child.communicate()
        return out, err, None, True


def helper(op, ask, user, wait=300):
    """`op` done by `HELPER` as `user`, with none of the harness's
    environment: its answer."""
    if loose(user):
        raise Uncontained("the account has processes running that the harness didn't start")
    env = {name: os.environ[name] for name in ("PATH", "SYSTEMROOT", "LANG") if name in os.environ}
    args = contained([sys.executable, "-I", "-S", "-c", HELPER, op], user)
    try:
        out, err, code, timed_out = finished(args, wait, json.dumps(ask).encode(), env=env)
    except OSError as error:
        raise HelperFailed(f"the harness's {op} as the account couldn't start: {error}") from None
    if timed_out:
        raise HelperFailed(f"the harness's {op} as the account took longer than {wait} seconds")
    if code != 0:
        raise HelperFailed(f"the harness's {op} as the account failed: {err.decode('utf-8', 'replace').strip()[-300:]}")
    try:
        return json.loads(out)
    except ValueError:
        raise HelperFailed(f"the harness's {op} as the account said something else") from None


def running(uid):
    """The processes running as `uid`: [pid]."""
    found = subprocess.run([PGREP, "-u", str(uid)], capture_output=True, check=False)
    return found.stdout.decode().split()


def loose(user):
    """The account's processes running now, which the harness didn't
    start: [pid]."""
    return running(user.pw_uid) if handing(user) else []


def jobs_folder(path=None, owner=0, top="/"):
    """`path` (`JOBS`), made if it isn't: where a job's folders are made.
    It and every folder above it (to `top`) must be root's (or `owner`'s)
    and written by no one else, as Claude Code reads a CLAUDE.md in any of
    them, and git looks for a repository there."""
    path = os.path.abspath(path or JOBS)
    os.makedirs(path, mode=0o755, exist_ok=True)
    at = path
    while True:
        st = os.lstat(at)
        if stat.S_ISLNK(st.st_mode) or st.st_uid not in (0, owner) or st.st_mode & 0o022:
            raise Uncontained(f"{at} isn't root's alone, so a job under it could be steered from it")
        if at == os.path.abspath(top) or os.path.dirname(at) == at:
            return path
        at = os.path.dirname(at)


def host_reach(proc="/proc"):
    """What would let a run past its account to the machine's host: WSL's
    way to start Windows programs, or the host's files mounted. [what]"""
    found = []
    misc = os.path.join(proc, "sys", "fs", "binfmt_misc")
    for name in sorted(os.listdir(misc)) if os.path.isdir(misc) else []:
        if name.startswith("WSLInterop"):
            with open(os.path.join(misc, name), encoding="utf-8") as entry:
                if entry.readline().strip() == "enabled":
                    found.append("WSL interop is on: a run could start Windows programs")
    with open(os.path.join(proc, "mounts"), encoding="utf-8") as mounts:
        for line in mounts:
            parts = line.split()
            # WSL's own drivers are mounted read-only from the host: not its files.
            if len(parts) > 2 and parts[2] in ("9p", "drvfs", "virtiofs") and parts[1] != "/usr/lib/wsl/drivers":
                found.append(f"the host's files are mounted at {parts[1]}")
    return found
