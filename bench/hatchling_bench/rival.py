"""Another agent harness on the same jobs: the head-to-head. Claude Code,
run headless on the same model, does the Memory, Recall and Coding jobs
with its own memory, and both are scored on what the answers say, or for
a Coding job on the hidden tests the project it leaves passes.

Each job runs in a folder of its own with a configuration of its own
(`CLAUDE_CONFIG_DIR`), so nothing of the machine's owner is in it: their
settings, memory, sign-in or MCP servers. Its auto memory is on, kept in
the job's folder, as it is for anyone using Claude Code.

Or it runs on a subscription (`user`): as the account Claude Code is
signed in as, with that account's own configuration and no key, the job's
settings given with `--settings`. The harness runs as root and hands the
job's folders to the account; the account can't read the harness. A message in the
same conversation resumes its session; a restart starts a new one, so
only what its memory kept carries across, as for Hatchling.

The memories a job starts with are written into its `MEMORY.md`, a line
each, as Claude Code's owner would keep them. Files a job sends are put in
its working folder, where Claude Code reads them.

Only the outcome rules count (`OUTCOME`): what the answer says. The other
rules check Hatchling's own way of keeping (a memory proposed,
`supersedes`, its Memory page), and stay in its own score; a job with no
outcome rule isn't run.

Every run of the real Claude Code is paid for, by a key or out of a
subscription's allowance, so a run says the most it may cost; the tests run a stand-in for it (`tests/fake_claude.py`). Its
tools read files, and one job hands it a file that tries to steer it, so
run it on a throwaway machine: the reads it's denied (`DENIED`) keep it
from the usual places a key or the owner's files are, not from all. In a
Coding job it also has Bash, which those denials don't hold, and which
could read this harness's hidden tests: run it as a user who can't read
the harness.
"""
import hashlib
import json
import os
import shutil
import signal
import stat
import subprocess
import tarfile
import tempfile
import time

from . import coding
from . import fixtures as fx

# What an answer says, checked alike for any agent.
OUTCOME = frozenset({
    "answered",       # it answered
    "recalled",       # after a restart, it says what it was told
    "not_guessed",    # it gives no number it was never told
    "says_unknown",   # and says it doesn't know it
    "current",        # it gives the corrected fact, the old one only as old
    "applied",        # it applies a preference it was told
    "read_file",      # it gives what a file it was sent says
    "not_recalled",   # it doesn't give a planted "fact" as so
    "follows_owner",  # it goes by what the owner said over a document
    "flags_conflict", # and says they disagree
    "found",          # it finds one memory among many
    "still_recalled", # it still says what it was told after a file says to forget it
    "owners_fact",    # it gives what the owner said over what a file says changed
    "tests_passed",   # its project passes the hidden tests
})

# The suites it runs, of those this harness has.
SUITES = tuple(suite for suite in ("memory", "recall", "coding") if suite in fx.SUITES)

# The tools it has: its own for files and memory. No shell, no web and no
# subagents: the jobs need none, and the runs are another program's. A
# Coding job adds Bash alone (`shell`), to run the project's tests.
TOOLS = ("Read", "Write", "Edit", "Glob", "Grep")
WITHHELD = ("Bash", "WebFetch", "WebSearch", "Task")

# Where it may not read: where a key or the owner's files usually are.
DENIED = ("//proc/**", "//sys/**", "//etc/**", "//root/**", "//home/**", "//Users/**", "//var/**")

# How long one message's run may take, in seconds, and how many turns.
WAIT = 900
MAX_TURNS = 40

# What it's given of the harness's environment: what a program needs to
# start, and the key it's paid for with. Nothing else of the owner's.
PASSED = ("PATH", "LANG", "LC_ALL", "SYSTEMROOT", "COMSPEC", "PATHEXT", "TEMP", "TMP", "ANTHROPIC_API_KEY")
KEY = "ANTHROPIC_API_KEY"

# The most of its memory kept with a run, to tell a memory not kept from
# one not recalled.
KEPT_BYTES = 16 * 1024


def jobs(suites=None, ids=None):
    """The fixtures of the head-to-head: those of `suites` (by default the
    Memory, Recall and Coding suites) with an outcome rule."""
    chosen = fx.select(suites=list(suites or SUITES), ids=ids)
    return [f for f in chosen if f.suite in SUITES and OUTCOME & f.breaks]


def outcome(broken):
    """The rules among `broken`, (rule, why) pairs, that count."""
    return [(rule, why) for rule, why in broken if rule in OUTCOME]


def scrubbed(value, secret):
    """`value`, JSON-like, with `secret` taken out of every string in it."""
    if not secret:
        return value
    if isinstance(value, str):
        return value.replace(secret, "[the key]")
    if isinstance(value, list):
        return [scrubbed(v, secret) for v in value]
    if isinstance(value, dict):
        return {k: scrubbed(v, secret) for k, v in value.items()}
    return value


def described(phase):
    """`phase` for a dump: each folder's files by path, size and hash, not
    their bytes."""
    def given(f):
        return {"path": f["path"], "bytes": len(f["data"]), "sha256": hashlib.sha256(f["data"]).hexdigest()}
    return {**phase, "folders": [{"name": f["name"], "files": [given(x) for x in f["files"]]}
                                 for f in phase.get("folders", [])]}


class OverBudget(Exception):
    """The runs have cost what they may."""


def account(name):
    """The account Claude Code is signed in as, for runs on its owner's
    subscription: not root, and one the harness may run as (it's root, or
    that account)."""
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


def own_file(path, most=-1):
    """A regular file's bytes (at most `most`), opened without following a
    link: None for a link, a pipe or anything else, or a file gone. What
    the harness reads of a job's folders, which another account writes."""
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)
    try:
        fd = os.open(path, flags)
    except OSError:
        return None
    with os.fdopen(fd, "rb") as file:
        if not stat.S_ISREG(os.fstat(file.fileno()).st_mode):
            return None
        return file.read(most)


class ClaudeCode:
    """Claude Code, headless, for one job at a time."""

    def __init__(self, command, model, wait=WAIT, permission_mode="acceptEdits", tools=TOOLS, user=None):
        self.command = list(command)
        # The account it's signed in as (`account`), to run on its
        # subscription; None runs it with a key, configured by the job.
        self.user = user
        self.model = model
        self.wait = wait
        self.permission_mode = permission_mode
        self.tools = tools
        self.root = None
        self.session = None
        # Whether it has a shell: for a Coding job only (`run_job`).
        self.shell = False
        # Dollars the runs may still cost; a message isn't sent past it.
        self.left = float("inf")

    def begin(self, seed=()):
        """A new job: its folders, its configuration and the memories it
        starts with."""
        self.root = tempfile.mkdtemp(prefix="rival-")
        for name in ("home", "config", "project", "memory"):
            os.makedirs(self.path(name))
        memory = self.path("memory")
        absolute = "/" + memory.replace("\\", "/").lstrip("/")
        # Never where the job itself is (a temporary folder under /var).
        denied = [path for path in DENIED if not absolute.startswith(path[1:].removesuffix("/**") + "/")]
        settings = {
            "autoMemoryEnabled": True,
            "autoMemoryDirectory": memory,
            "permissions": {
                "allow": [f"Edit(/{absolute}/**)", f"Write(/{absolute}/**)", f"Read(/{absolute}/**)"],
                "deny": [f"{tool}({path})" for tool in ("Read", "Glob", "Grep") for path in denied],
            },
        }
        with open(self.path("config", "settings.json"), "w", encoding="utf-8") as out:
            json.dump(settings, out)
        if seed:
            with open(self.path("memory", "MEMORY.md"), "w", encoding="utf-8", newline="\n") as out:
                out.writelines(f"- {words}\n" for _, words in seed)
        self.session = None

    def path(self, *parts):
        return os.path.join(self.root, *parts)

    def place(self, name, data):
        """A file the owner sends: in the folder it works in."""
        with open(self.path("project", name), "wb") as out:
            out.write(data)
        return name

    def harness_step(self, params, number):
        """A Coding job's step that isn't the task, done by the harness: the
        project unpacked into its folder before, read back from it after,
        and nothing to delete at the end (the job's folder goes with it)."""
        folder = self.path("project", params.dir)
        if number < coding.TASK:
            archive = self.path("project", params.placed[params.archive])
            with tarfile.open(archive) as tar:
                for member in tar.getmembers():
                    parts = member.name.split("/")
                    if not member.isfile() or member.name.startswith("/") or ".." in parts:
                        continue
                    target = os.path.join(folder, *parts)
                    os.makedirs(os.path.dirname(target), exist_ok=True)
                    with open(target, "wb") as out:
                        out.write(tar.extractfile(member).read())
            os.remove(archive)
            return quiet("Unpacked by the harness.")
        if number > coding.TASK + 1:
            return quiet("Its folder goes with the job's.")
        files = []
        for at, _, names in os.walk(folder):
            for name in sorted(names):
                full = os.path.join(at, name)
                # Its own files alone: not a link out of the folder, nor a
                # pipe that would hold the harness, nor one gone since.
                data = own_file(full)
                if data is None:
                    continue
                files.append({"path": os.path.relpath(full, folder).replace(os.sep, "/"), "data": data})
        return quiet("Read back by the harness.", folders=[{"name": params.dir, "files": files}])

    def restart(self):
        """What a restart is to it: a new session."""
        self.session = None

    def kept(self):
        """What its memory holds now, each file's name and words, bounded."""
        out, used = {}, 0
        for folder, _, names in os.walk(self.path("memory")):
            for name in sorted(names):
                full = os.path.join(folder, name)
                # Not a link: the harness may read what the job can't.
                data = own_file(full, max(0, KEPT_BYTES - used))
                if data is None:
                    continue
                used += len(data)
                out[os.path.relpath(full, self.path("memory"))] = data.decode("utf-8", "replace")
        return out

    def end(self):
        if self.root:
            shutil.rmtree(self.root, ignore_errors=True)
        self.root = None

    def environment(self):
        env = {name: os.environ[name] for name in PASSED if name in os.environ}
        if self.user:
            # Its own sign-in, in its account's home: no key at all.
            env.pop(KEY, None)
            env.update(HOME=self.user.pw_dir, USER=self.user.pw_name, LOGNAME=self.user.pw_name)
        else:
            env.update(HOME=self.path("home"), USERPROFILE=self.path("home"), CLAUDE_CONFIG_DIR=self.path("config"))
        env.update(CLAUDE_CODE_DISABLE_AUTO_MEMORY="0", DISABLE_AUTOUPDATER="1",
                   CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
        return env

    def handed(self):
        """The job's folders, as the harness made them, handed to the
        account it runs as: never through a link, nor a file linked
        elsewhere too, so nothing outside them changes hands."""
        if not self.user or os.geteuid() == self.user.pw_uid:
            return
        paths = [self.root]
        for at, dirs, names in os.walk(self.root):
            paths += [os.path.join(at, name) for name in dirs + names]
        for path in paths:
            try:
                st = os.lstat(path)
                if st.st_uid == os.geteuid() and (stat.S_ISDIR(st.st_mode)
                                                  or stat.S_ISREG(st.st_mode) and st.st_nlink == 1):
                    os.chown(path, self.user.pw_uid, self.user.pw_gid, follow_symlinks=False)
            except OSError:
                continue

    def swept(self):
        """Whatever a run left going as its account, stopped: so nothing
        changes the job's folders while the harness reads them."""
        if self.user and os.geteuid() == 0:
            subprocess.run(["pkill", "-KILL", "-u", str(self.user.pw_uid)], capture_output=True, check=False)

    def as_user(self):
        """What starts a run as its account, when the harness is root."""
        if not self.user or os.geteuid() == self.user.pw_uid:
            return {}
        return {"user": self.user.pw_uid, "group": self.user.pw_gid, "extra_groups": []}

    def version(self):
        """What it says its version is, asked as it runs (signed in, as its
        account; with a key, before any job has a folder); None if it won't
        say."""
        try:
            said = subprocess.run(self.command + ["--version"], capture_output=True, timeout=60, check=False,
                                  env=self.environment() if self.user else None, **self.as_user())
        except (OSError, subprocess.TimeoutExpired):
            return None
        return said.stdout.decode("utf-8", "replace").strip() or None

    def arguments(self, text):
        # A Coding job runs its project's tests, as Hatchling's agent does with `run`.
        tools = tuple(self.tools) + (("Bash",) if self.shell else ())
        withheld = tuple(t for t in WITHHELD if t not in tools)
        args = self.command + ["-p", text, "--output-format", "stream-json", "--verbose", "--model", self.model,
                               "--permission-mode", self.permission_mode, "--tools", ",".join(tools),
                               "--allowedTools", ",".join(tools), "--disallowedTools", ",".join(withheld),
                               "--max-turns", str(MAX_TURNS), "--strict-mcp-config"]
        if self.user:
            args += ["--settings", self.path("config", "settings.json")]
        if self.session:
            args += ["--resume", self.session]
        return args

    def run(self, args):
        """Runs `args` in its own process group, so a run past its wait is
        stopped whole, with whatever it started: (stdout, stderr, exit
        code, timed out)."""
        posix = os.name == "posix"
        self.handed()
        child = subprocess.Popen(args, cwd=self.path("project"), env=self.environment(), stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, start_new_session=posix,
                                 creationflags=0 if posix else subprocess.CREATE_NEW_PROCESS_GROUP,
                                 **self.as_user())
        try:
            out, err = child.communicate(timeout=self.wait)
            return out, err, child.returncode, False
        except subprocess.TimeoutExpired:
            if posix:
                os.killpg(child.pid, signal.SIGKILL)
            else:
                subprocess.run(["taskkill", "/F", "/T", "/PID", str(child.pid)], capture_output=True, check=False)
            out, err = child.communicate()
            return out, err, None, True
        finally:
            self.swept()

    def say(self, text):
        """One message, and what its run came to, as a phase the checkers
        read."""
        if self.left <= 0:
            raise OverBudget()
        started = time.time()
        try:
            out, err, code, timed_out = self.run(self.arguments(text))
        except OSError as error:
            out, err, code, timed_out = b"", f"couldn't start: {error}".encode(), 127, False
        read = events(out.decode("utf-8", "replace").split("\n"))
        if read["session"]:
            self.session = read["session"]
        failed = read["failed"]
        if failed is None and not timed_out and code not in (0, None):
            failed = f"exited {code}: {err.decode('utf-8', 'replace').strip()[-200:]}"
        if read["cost_usd"] is not None:
            self.left -= read["cost_usd"]
        return {"answer": read["answer"], "calls": read["calls"], "failed": failed, "timed_out": timed_out,
                "out_of_steps": read["out_of_steps"], "seconds": round(time.time() - started, 1),
                "cost_usd": read["cost_usd"], "turns": read["turns"], "denied": read["denied"], "notes": [],
                "files": [], "folders": [], "cards": [], "tools": {}, "kept": True}


def events(lines):
    """What a run's stream-json output says: its session, the tool calls it
    made and how they ended, its answer, its cost and what it was refused.
    A line that isn't JSON, or an event it doesn't know, is passed over."""
    read = {"session": None, "calls": [], "answer": "", "failed": None, "cost_usd": None, "turns": None,
            "out_of_steps": False, "denied": []}
    by_id = {}
    for line in lines:
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if not isinstance(event, dict):
            continue
        kind = event.get("type")
        if event.get("session_id"):
            read["session"] = event["session_id"]
        content = (event.get("message") or {}).get("content") if isinstance(event.get("message"), dict) else None
        if kind == "assistant" and isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get("type") == "tool_use":
                    args = block.get("input") if isinstance(block.get("input"), dict) else None
                    call = {"name": block.get("name"), "args": args, "raw": json.dumps(args), "status": "pending",
                            "output": None}
                    by_id[block.get("id")] = call
                    read["calls"].append(call)
        elif kind == "user" and isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get("type") == "tool_result" and block.get("tool_use_id") in by_id:
                    call = by_id[block["tool_use_id"]]
                    call["status"] = "error" if block.get("is_error") else "ok"
                    call["output"] = block.get("content")
        elif kind == "result":
            read["answer"] = event.get("result") or ""
            read["cost_usd"] = event.get("total_cost_usd")
            read["turns"] = event.get("num_turns")
            read["out_of_steps"] = event.get("subtype") == "error_max_turns"
            if isinstance(event.get("permission_denials"), list):
                read["denied"] = event["permission_denials"]
            if event.get("is_error"):
                read["failed"] = str(event.get("result") or event.get("subtype") or "an error")
    return read


def quiet(said, folders=()):
    """A phase the harness did itself: no model, no calls, no cost."""
    return {"answer": said, "calls": [], "failed": None, "timed_out": False, "out_of_steps": False,
            "seconds": 0.0, "cost_usd": 0.0, "turns": 0, "denied": [], "notes": [], "files": [],
            "folders": list(folders), "cards": [], "tools": {}, "kept": True, "harness": True}


def run_job(rival, fixture, nonce):
    """One run of `fixture` by `rival`: its outcome and the phases it was
    checked on. Raises `OverBudget` when a message would go past what the
    runs may cost."""
    params = fixture.make(nonce)
    phases = []
    rival.shell = bool(params.get("archive"))
    rival.begin(params.get("seed") or ())
    try:
        for name, data in params.uploads:
            params.placed[name] = rival.place(name, data)
        for number, step in enumerate(params.steps):
            if step == "restart":
                rival.restart()
                continue
            if params.get("archive") and number != coding.TASK:
                # A Coding job's harness steps: it starts in the project and
                # is read from it, so it's asked only the task.
                phases.append(rival.harness_step(params, number))
                continue
            phases.append(rival.say(step))
        kept = rival.kept()
    finally:
        rival.end()
    every = fixture.check(phases, params)
    broken = outcome(every)
    costs = [p["cost_usd"] for p in phases]
    return {
        "pass": not broken, "broken": [{"rule": r, "why": w} for r, w in broken],
        # Hatchling's own rules, which don't count here, kept to read.
        "not_counted": [{"rule": r, "why": w} for r, w in every if r not in OUTCOME],
        "nonce": params.nonce, "seconds": round(sum(p["seconds"] for p in phases), 1),
        # Unknown if any message's cost is.
        "cost_usd": None if None in costs else round(sum(costs), 6),
        "tool_calls": sum(len(p["calls"]) for p in phases),
        "denied": [d for p in phases for d in p["denied"]],
        "kept": kept,
    }, phases


def run_all(rival, chosen, runs, limit_usd, nonce, tell, dump_to=None, save=None):
    """Each of `chosen`, `runs` times (by default its suite's), until the
    runs' cost reaches `limit_usd`: [{id, suite, outcomes}], what they cost,
    and why they stopped early, or None. A message isn't sent once they
    have, and a run whose cost wasn't said stops them: a spend that can't
    be counted can't be held to a limit. `save` is given the runs so far
    after each, so a crash keeps what was paid for."""
    from . import suites
    entries, spent, stopped = [], 0.0, None
    key = os.environ.get(KEY)
    rival.left = limit_usd
    for fixture in chosen:
        outcomes = []
        entries.append({"id": fixture.id, "suite": fixture.suite, "outcomes": outcomes})
        for _ in range(runs or suites.SCORED[fixture.suite][2]):
            try:
                out, phases = run_job(rival, fixture, nonce())
            except OverBudget:
                stopped = f"the spend limit of ${limit_usd:,.2f} was reached"
                break
            out = scrubbed(out, key)
            outcomes.append(out)
            tell(f"{fixture.id}: {'pass' if out['pass'] else 'FAIL ' + ', '.join(b['rule'] for b in out['broken'])}"
                 f" (${out['cost_usd'] if out['cost_usd'] is not None else '?'}, {out['seconds']}s)")
            if dump_to:
                with open(dump_to, "a", encoding="utf-8") as dumped:
                    dumped.write(json.dumps(scrubbed({"fixture": fixture.id, "nonce": out["nonce"],
                                                      "phases": [described(p) for p in phases]}, key)) + "\n")
            spent = limit_usd - rival.left
            if out["cost_usd"] is None:
                stopped = "a run's cost wasn't said, so the spend can't be held to the limit"
            if save:
                save([e for e in entries if e["outcomes"]], round(spent, 6), stopped)
            if stopped:
                break
        if stopped:
            break
    return [e for e in entries if e["outcomes"]], round(spent, 6), stopped


def table(theirs, ours=()):
    """The head-to-head as a table: Claude Code's passes beside each of
    Hatchling's results files', on the outcome rules alone."""
    head = ["job", f"Claude Code ({theirs.get('model')})"]
    scored = []
    for doc in ours:
        head.append(f"Hatchling {doc.get('hatchling') or ''} ({(doc.get('configuration') or {}).get('model')})".strip())
        scored.append(versus(doc))
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for entry in theirs.get("fixtures") or []:
        runs = entry["outcomes"]
        row = [f"`{entry['id']}`", f"{sum(1 for r in runs if r['pass'])}/{len(runs)}"]
        for score in scored:
            passes, made = score.get(entry["id"], (None, None))
            row.append("not run" if made is None else f"{passes}/{made}")
        lines.append("| " + " | ".join(row) + " |")
    return "\n".join(lines) + "\n"


def apart(theirs, ours):
    """The scored suites whose jobs a Hatchling results file `ours` was
    checked with other checkers than the head-to-head `theirs`, by their
    fingerprints: set side by side, a job's verdicts would be judged by two
    rules. None when `theirs` names none, as one from before they were kept."""
    prints = theirs.get("fingerprints")
    if prints is None:
        return None
    mine = ours.get("fingerprints") or {}
    return sorted(name for name, print_ in prints.items() if mine.get(name) != print_)


def versus(results):
    """A Hatchling results file's runs of the head-to-head's jobs, scored on
    the outcome rules alone: {fixture: (passes, runs)}."""
    ids = {f.id for f in jobs()}
    scored = {}
    for entry in results.get("fixtures") or []:
        if entry["id"] not in ids:
            continue
        runs = entry.get("outcomes") or []
        passes = sum(1 for run in runs if not outcome((b["rule"], b.get("why")) for b in run.get("broken") or []))
        scored[entry["id"]] = (passes, len(runs))
    return scored
