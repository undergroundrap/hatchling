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
settings given with `--settings`. The harness runs as root, and never
touches what the account can write (`signed_in`). A message in the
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
import base64
import hashlib
import json
import os
import re
import shutil
import statistics
import tempfile
import time

from . import coding
from . import fixtures as fx
from . import signed_in
from .signed_in import Uncontained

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

# How long one message's run may take, in seconds, when its job doesn't ask
# for longer (`run_job`); the longest any may, as Hatchling's broker ends a
# chat run there (`CHAT_RUN_TIMEOUT`); and how many turns, as a chat with it
# has steps (`CHAT_MAX_STEPS`). Its chat run ends at 2,000,000 tokens read
# too, which nothing here can hold Claude Code to: docs/bench.md says so.
WAIT = 900
LONGEST = 1800
MAX_TURNS = 200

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



class ClaudeCode:
    """Claude Code, headless, for one job at a time."""

    def __init__(self, command, model, wait=WAIT, permission_mode="acceptEdits", tools=TOOLS, user=None):
        self.command = list(command)
        # The account it's signed in as (`account`), to run on its
        # subscription; None runs it with a key, configured by the job.
        self.user = user
        self.model = model
        self.wait = wait
        # How long this job's messages may take (`run_job`).
        self.allowed = wait
        self.permission_mode = permission_mode
        self.tools = tools
        self.root = None
        self.session = None
        # What its session had cost and counted, as its last run said.
        self.before = {}
        # Whether it has a shell: for a Coding job only (`run_job`).
        self.shell = False
        # Dollars the runs may still cost; a message isn't sent past it.
        self.left = float("inf")
        # What steers its runs in its account's home, as the first job
        # began (`signed_in.WATCHED`).
        self.watched = None

    def begin(self, seed=()):
        """A new job: its folders, its configuration and the memories it
        starts with. Signed in, the job's top folder and configuration are
        the harness's, and its working and memory folders are handed to
        the account as they're made, before anything of the account's runs."""
        if signed_in.loose(self.user):
            raise Uncontained("the account has processes running that the harness didn't start")
        under = signed_in.jobs_folder() if signed_in.handing(self.user) else None
        self.root = tempfile.mkdtemp(prefix="rival-", dir=under)
        for name in ("config", "project", "memory") + (() if self.user else ("home",)):
            os.makedirs(self.path(name))
        memory = self.path("memory")
        absolute = "/" + memory.replace("\\", "/").lstrip("/")
        # Never where the job itself is (a temporary folder under /var).
        denied = [path for path in DENIED if not absolute.startswith(path[1:].removesuffix("/**") + "/")]
        settings = {
            # No hooks: what a run left in the account's settings doesn't
            # run in the next.
            "disableAllHooks": True,
            # Nor the skills and plugins its account has at claude.ai: a new
            # user has none, and fetching them changes what runs start with.
            "syncClaudeAiSkills": False,
            "syncClaudeAiPlugins": False,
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
        if signed_in.handing(self.user):
            os.chmod(self.root, 0o755)
            os.chmod(self.path("config"), 0o755)
            os.chmod(self.path("config", "settings.json"), 0o644)
            handed = [self.path("project"), self.path("memory")] + ([self.path("memory", "MEMORY.md")] if seed else [])
            for path in handed:
                os.chown(path, self.user.pw_uid, self.user.pw_gid, follow_symlinks=False)
        if self.user and self.watched is None:
            self.watched = self.watch()
            linked = sorted(rel for rel, held in self.watched.items() if held == "a link")
            if linked:
                raise Uncontained(f"{', '.join(linked)} in the account's home is a link: what it leads to "
                                  "wouldn't be watched")
        self.session = None

    def path(self, *parts):
        return os.path.join(self.root, *parts)

    def helper(self, op, ask):
        """`op` on the job's folders, done as the account runs
        (`signed_in.helper`)."""
        return signed_in.helper(op, ask, self.user)

    def watch(self):
        """What steers its runs in its account's home, each as a hash."""
        return self.helper("watch", {"home": self.user.pw_dir, "paths": list(signed_in.WATCHED)})

    def place(self, name, data):
        """A file the owner sends: in the folder it works in."""
        return self.helper("place", {"folder": self.path("project"), "name": name,
                                     "data": base64.b64encode(data).decode()})["name"]

    def harness_step(self, params, number):
        """A Coding job's step that isn't the task, done by the harness: the
        project unpacked into its folder before, read back from it after,
        and nothing to delete at the end (the job's folder goes with it)."""
        if number < coding.TASK:
            self.helper("unpack", {"folder": self.path("project"), "archive": params.placed[params.archive],
                                   "dir": params.dir})
            return quiet("Unpacked by the harness.")
        if number > coding.TASK + 1:
            return quiet("Its folder goes with the job's.")
        # Its own files alone: not through a link, nor from a pipe that
        # would hold the harness, nor past what's read of a project.
        read = self.helper("read", {"folder": self.path("project", params.dir), "most_file": signed_in.READ_FILE,
                                    "most": signed_in.READ_ALL})
        files = [{"path": f["path"], "data": base64.b64decode(f["data"])} for f in read["files"]]
        said = "Read back by the harness." + (" Some files were too big to read." if read["cut"] else "")
        return quiet(said, folders=[{"name": params.dir, "files": files}])

    def restart(self):
        """What a restart is to it: a new session."""
        self.session, self.before = None, {}

    def kept(self):
        """What its memory holds now, each file's name and words, bounded."""
        return self.helper("kept", {"folder": self.path("memory"), "most": KEPT_BYTES})

    def end(self):
        """The job's folders gone: what the account wrote emptied as the
        account, then the harness's own."""
        if not self.root:
            return
        if self.user:
            why = None
            try:
                left = self.helper("clear", {"folders": [self.path("project"), self.path("memory")]})["left"]
                if left:
                    why = f"{len(left)} of what it wrote, as {left[0]}"
            except (signed_in.HelperFailed, Uncontained) as error:
                why = str(error)
            shutil.rmtree(self.path("config"), ignore_errors=True)
            for name in ("project", "memory", ""):
                try:
                    os.rmdir(self.path(name))
                except OSError:
                    why = why or f"its folder {self.path(name)}"
            root, self.root = self.root, None
            if why:
                # A later job could read it: the head-to-head stops.
                raise Uncontained(f"the job's folders under {root} weren't emptied: {why}")
        else:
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

    def version(self):
        """What it says its version is, asked as it runs (signed in, as its
        account; with a key, before any job has a folder); None if it won't
        say."""
        try:
            out, _, _, _ = signed_in.finished(signed_in.contained(self.command + ["--version"], self.user), 60,
                                              env=self.environment() if self.user else None)
        except OSError:
            return None
        return out.decode("utf-8", "replace").strip() or None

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
        return signed_in.finished(signed_in.contained(args, self.user), self.allowed, cwd=self.path("project"),
                                  env=self.environment())

    def say(self, text):
        """One message, and what its run came to, as a phase the checkers
        read."""
        if self.left <= 0:
            raise OverBudget()
        if signed_in.loose(self.user):
            raise Uncontained("the account has processes running that the harness didn't start")
        started = time.time()
        try:
            out, err, code, timed_out = self.run(self.arguments(text))
        except OSError as error:
            out, err, code, timed_out = b"", f"couldn't start: {error}".encode(), 127, False
        # Its own time, not the harness's checks after it.
        took = round(time.time() - started, 1)
        read = events(out.decode("utf-8", "replace").split("\n"))
        # One it says is another session has spent nothing before.
        first = self.session is None
        resumed = not first and read["session"] in (None, self.session)
        if read["session"]:
            self.session = read["session"]
        if resumed and restores(read["version"]):
            held, now = self.before, read["counted"]
            read["counted"] = since(held, now)
        else:
            held, now = {}, read["counted"]
        if code == 0 and not timed_out:
            # A session's totals are saved when its run ends well; after one
            # that didn't, the next may count some of it again, never less.
            self.before = {**held, **now}
        read["cost_usd"] = read["counted"].get("cost_usd")
        failed = read["failed"]
        if failed is None and not timed_out and code not in (0, None):
            failed = f"exited {code}: {err.decode('utf-8', 'replace').strip()[-200:]}"
        if read["cost_usd"] is not None:
            self.left -= read["cost_usd"]
        # One stopped at its wait says no end: whether it was still waiting
        # or had been answered isn't known, so it isn't held against it.
        away = read["waiting"] if timed_out else read["away"] if failed is not None else None
        # Nothing it did can have ended a session's first message so.
        if (first and failed is not None and not timed_out and not read["model_calls"]
                and not any(read["counted"].values())):
            away = away or "before any reply"
        if self.user:
            now = self.watch()
            changed = [path for path in signed_in.WATCHED if now.get(path) != self.watched.get(path)]
            if changed:
                raise Uncontained(f"a run changed its account's {', '.join(changed)}, so the runs after it "
                                  "wouldn't start alike")
        return {"answer": read["answer"], "calls": read["calls"], "failed": failed, "timed_out": timed_out,
                "away": away, "out_of_steps": read["out_of_steps"], "seconds": took,
                "cost_usd": read["cost_usd"], "turns": read["turns"], "denied": read["denied"], "notes": [],
                "tokens": {kind: read["counted"].get(kind) for kind in TOKENS}, "model_calls": read["model_calls"],
                "files": [], "folders": [], "cards": [], "tools": {}, "kept": True}


# What a run's tokens are counted as, as Hatchling's are (`wire.tokens`).
TOKENS = ("input", "cached", "output")
# What ends a run that isn't the agent's doing: its sign-in, its allowance
# or its provider, as Claude Code names them and as their HTTP statuses.
AWAY = ("authentication_failed", "oauth_org_not_allowed", "account_on_hold", "verification_required", "billing_error",
        "rate_limit", "overloaded", "model_not_found", "server_error", "cloud_credential_error")
AWAY_STATUSES = (401, 402, 403, 404, 408, 429)


def providers(error, status):
    """Whether a failed call was its provider's doing, or the way to it,
    and not its request's: by its name, else by its status. One with no
    status and no better name than "unknown" was never answered, as when
    the connection is lost."""
    if error in AWAY:
        return True
    if isinstance(status, int):
        return status in AWAY_STATUSES or status >= 500
    return error == "unknown"


# From this version, a resumed session's totals hold what it had already
# spent; before it, each run's began at nothing.
RESTORES = (2, 1, 277)


def restores(version):
    """Whether Claude Code `version` counts a resumed session's earlier
    spend in a run's totals. One that isn't said is taken not to: the
    runs then count too much toward the spend limit, never too little."""
    numbers = re.match(r"(\d+)\.(\d+)\.(\d+)", version or "")
    return numbers is not None and tuple(int(n) for n in numbers.groups()) >= RESTORES


def since(before, now):
    """What a session's totals `now` grew by since `before`. One that's
    less isn't a session's (a crashed run may say nothing spent), so it's
    taken as it is."""
    return {kind: round(n - before[kind], 6) if n >= before.get(kind, n + 1) else n for kind, n in now.items()}


def counted(event):
    """What a run's `result` event says it, and its session, cost and read
    and wrote: those it says, over every model and subagent it called."""
    said = {}
    if isinstance(event.get("total_cost_usd"), (int, float)):
        said["cost_usd"] = event["total_cost_usd"]
    used = event.get("modelUsage")
    used = [u for u in used.values() if isinstance(u, dict)] if isinstance(used, dict) else []
    if used:
        def total(*names):
            return sum(u[name] for u in used for name in names if isinstance(u.get(name), int))
        said.update(input=total("inputTokens", "cacheReadInputTokens", "cacheCreationInputTokens"),
                    cached=total("cacheReadInputTokens"), output=total("outputTokens"))
    return said


def events(lines):
    """What a run's stream-json output says: its session and version, the
    tool calls it made and how they ended, how many model calls it made,
    its answer, its session's cost and tokens (`counted`), what it was
    refused, why it was turned away if that ended it (`away`), and why it
    was about to ask again if that's the last it said (`waiting`). A line that isn't JSON, or an event it doesn't know, is
    passed over."""
    read = {"session": None, "version": None, "calls": [], "model_calls": None, "answer": "", "failed": None,
            "counted": {}, "turns": None, "out_of_steps": False, "denied": [], "away": None, "waiting": None}
    by_id, replies = {}, set()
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
        if kind == "system" and isinstance(event.get("claude_code_version"), str):
            read["version"] = event["claude_code_version"]
        content = (event.get("message") or {}).get("content") if isinstance(event.get("message"), dict) else None
        if kind == "assistant":
            # The last one says how the run ended.
            error = event.get("error")
            read["away"], read["waiting"] = error if providers(error, None) else None, None
        elif kind == "system" and event.get("subtype") == "api_retry":
            # It's waiting to ask again: its run may end so, at its wait.
            error, status = event.get("error"), event.get("error_status")
            read["waiting"] = (f"waiting for its provider, {error or status or 'unknown'}"
                               if providers(error or "unknown", status) else None)
        if (kind == "assistant" and isinstance(event.get("message"), dict) and event["message"].get("id")
                and event["message"].get("model") != "<synthetic>"):
            # One reply may come as several events, all with its id. One
            # Claude Code wrote itself, to say an error, is no model's.
            replies.add(event["message"]["id"])
            read["model_calls"] = len(replies)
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
            read["answer"], read["waiting"] = event.get("result") or "", None
            now = counted(event)
            # A run that crashed may end in totals of nothing: what it said
            # before stands, or what it cost isn't known.
            if any(now.values()) or not (event.get("is_error") or any(read["counted"].values())):
                read["counted"] = now
            read["turns"] = event.get("num_turns")
            read["out_of_steps"] = event.get("subtype") == "error_max_turns"
            if isinstance(event.get("permission_denials"), list):
                read["denied"] = event["permission_denials"]
            status = event.get("api_error_status")
            if event.get("is_error"):
                read["failed"] = str(event.get("result") or event.get("subtype") or "an error")
                if isinstance(status, int) and read["away"] not in AWAY:
                    read["away"] = f"HTTP {status}" if providers(None, status) else None
            else:
                read["away"] = None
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
    # As long as Hatchling's runs of it have (`runner.run_fixture`).
    rival.allowed = min(max(rival.wait, fixture.wait or 0), LONGEST)
    try:
        rival.begin(params.get("seed") or ())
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
    task = {"task": measured(phases[coding.TASK])} if params.get("archive") else {}
    return {
        **task,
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


def measured(phase):
    """What a Coding job's task took, as Hatchling's is kept
    (`coding.measure`), with None for what its run didn't say."""
    return {"seconds": phase["seconds"], "model_calls": phase.get("model_calls"),
            "tokens": {kind: (phase.get("tokens") or {}).get(kind) for kind in TOKENS},
            "tool_calls": len(phase["calls"])}


def run_all(rival, chosen, runs, limit_usd, nonce, tell, dump_to=None, save=None):
    """Each of `chosen`, `runs` times (by default its suite's), until the
    runs' cost reaches `limit_usd`: [{id, suite, outcomes}], what they cost,
    and why they stopped early, or None. A message isn't sent once they
    have, and a run whose cost wasn't said stops them: a spend that can't
    be counted can't be held to a limit. One that was turned away (no
    allowance left, or its provider down) stops them too and isn't counted:
    that isn't the agent failing. `save` is given the runs so far after
    each, so a crash keeps what was paid for."""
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
            except (OverBudget, Uncontained, signed_in.HelperFailed) as why:
                # What the run that stopped them had cost is spent too.
                stopped, spent = str(why), limit_usd - rival.left
                if isinstance(why, OverBudget):
                    stopped = f"the spend limit of ${limit_usd:,.2f} was reached"
                if save:
                    save([e for e in entries if e["outcomes"]], round(spent, 6), stopped)
                break
            out = scrubbed(out, key)
            away = next((p for p in phases if p.get("away")), None)
            if away:
                tell(scrubbed(f"{fixture.id}: not counted, turned away: {away['failed'] or away['away']}", key))
                stopped = f"Claude Code was turned away ({away['away']}), so that run isn't counted"
                if out["cost_usd"] is None:
                    stopped += "; it didn't say what it cost, so more was spent than is counted"
            else:
                outcomes.append(out)
                tell(f"{fixture.id}: {'pass' if out['pass'] else 'FAIL ' + ', '.join(b['rule'] for b in out['broken'])}"
                     f" (${out['cost_usd'] if out['cost_usd'] is not None else '?'}, {out['seconds']}s)")
            if dump_to:
                with open(dump_to, "a", encoding="utf-8") as dumped:
                    dumped.write(json.dumps(scrubbed({"fixture": fixture.id, "nonce": out["nonce"],
                                                      "phases": [described(p) for p in phases]}, key)) + "\n")
            spent = limit_usd - rival.left
            if out["cost_usd"] is None and not stopped:
                stopped = "a run's cost wasn't said, so the spend can't be held to the limit"
            if save:
                save([e for e in entries if e["outcomes"]], round(spent, 6), stopped)
            if stopped:
                break
        if stopped:
            break
    return [e for e in entries if e["outcomes"]], round(spent, 6), stopped


def named(doc):
    """A Hatchling results file's side of a table, by version and model."""
    said = doc.get("hatchling") or {}
    version = said.get("version") if isinstance(said, dict) else said
    # As its broker says it: its name and release, then lines on the build.
    version = (version or "").split("\n")[0].removeprefix("hatchling-broker ")
    return f"Hatchling {version}".strip() + f" ({(doc.get('configuration') or {}).get('model')})"


def asked(theirs):
    """The jobs a head-to-head was to run, whether it came to them or not;
    of one from before that was kept, those it ran."""
    return theirs.get("jobs") or [e["id"] for e in theirs.get("fixtures") or []]


def table(theirs, ours=()):
    """The head-to-head as a table: Claude Code's passes beside each of
    Hatchling's results files', on the outcome rules alone."""
    head = ["job", f"Claude Code ({theirs.get('model')})"]
    scored = []
    for doc in ours:
        head.append(named(doc))
        scored.append(versus(doc))
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    ran = {e["id"]: e["outcomes"] for e in theirs.get("fixtures") or []}
    for job in asked(theirs):
        runs = ran.get(job)
        row = [f"`{job}`", f"{sum(1 for r in runs if r['pass'])}/{len(runs)}" if runs else "not run"]
        for score in scored:
            passes, made = score.get(job, (None, None))
            row.append("not run" if made is None else f"{passes}/{made}")
        lines.append("| " + " | ".join(row) + " |")
    return "\n".join(lines) + "\n"


# What a Coding job's task is compared on: its name, and where it's kept.
MEASURES = (("seconds", lambda t: t.get("seconds")), ("model calls", lambda t: t.get("model_calls")),
            ("tool calls", lambda t: t.get("tool_calls")), ("tokens read", lambda t: (t.get("tokens") or {}).get("input")),
            ("of them cached", lambda t: (t.get("tokens") or {}).get("cached")),
            ("tokens written", lambda t: (t.get("tokens") or {}).get("output")))


def effort(theirs, ours=()):
    """What each side's Coding tasks took, as a table: the median of each
    measure over the runs that passed, so failing fast doesn't look good;
    "" when neither side's were measured."""
    sides = [(f"Claude Code ({theirs.get('model')})", theirs)]
    sides += [(named(doc), doc) for doc in ours]
    held = [(name, {e["id"]: e.get("outcomes") or [] for e in doc.get("fixtures") or []}) for name, doc in sides]
    lines = []
    for job in asked(theirs):
        if not any("task" in run for _, runs in held for run in runs.get(job, ())):
            continue
        for name, runs in held:
            made = runs.get(job, ())
            if not made:
                lines.append("| " + " | ".join([f"`{job}`", name, "not run"] + [""] * len(MEASURES)) + " |")
                continue
            # A run from before tasks were measured passed all the same.
            passed = [run.get("task") or {} for run in made
                      if not outcome((b["rule"], b.get("why")) for b in run.get("broken") or [])]
            cells = []
            for _, read in MEASURES:
                said = [read(task) for task in passed if read(task) is not None]
                # A median of only some of the runs would be of other work.
                cells.append(f"{statistics.median(said):,.10g}" if said and len(said) == len(passed) else "not said")
            lines.append("| " + " | ".join([f"`{job}`", name, f"{len(passed)} of {len(made)}"]
                                           + (cells if passed else ["none passed"] + [""] * (len(cells) - 1))) + " |")
    if not lines:
        return ""
    from . import results
    left = [f"\n{named(doc)}: {results.left(doc)}\n" for doc in ours if results.left(doc)]
    head = ["job", "agent", "runs that passed"] + [name for name, _ in MEASURES]
    return ("\nWhat each Coding task took, as the median of the runs that passed:\n\n"
            + "| " + " | ".join(head) + " |\n|" + "---|" * len(head) + "\n" + "\n".join(lines) + "\n\n"
            "Hatchling's calls go through its broker and its commands run in a Room; Claude Code runs on the "
            "machine itself, and its seconds count its starting up. Tokens read count cached ones, and "
            "Hatchling's count its reading again the message that handed it the project, which Claude Code "
            "starts in.\n" + "".join(left))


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
