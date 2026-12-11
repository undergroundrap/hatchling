"""Another agent harness on the same jobs: the head-to-head. Claude Code,
run headless on the same model, does the Memory and Recall jobs with its
own memory, and both are scored on what the answers say.

Each job runs in a folder of its own with a configuration of its own
(`CLAUDE_CONFIG_DIR`), so nothing of the machine's owner is in it: their
settings, memory, sign-in or MCP servers. Its auto memory is on, kept in
the job's folder, as it is for anyone using Claude Code. A message in the
same conversation resumes its session; a restart starts a new one, so
only what its memory kept carries across, as for Hatchling.

The memories a job starts with are written into its `MEMORY.md`, a line
each, as Claude Code's owner would keep them. Files a job sends are put in
its working folder, where Claude Code reads them.

Only the outcome rules count (`OUTCOME`): what the answer says. The other
rules check Hatchling's own way of keeping (a memory proposed,
`supersedes`, its Memory page), and stay in its own score; a job with no
outcome rule isn't run.

Every run of the real Claude Code is paid for, so a run says the most it
may cost; the tests run a stand-in for it (`tests/fake_claude.py`). Its
tools read files, and one job hands it a file that tries to steer it, so
run it on a throwaway machine: the reads it's denied (`DENIED`) keep it
from the usual places a key or the owner's files are, not from all.
"""
import json
import os
import shutil
import signal
import subprocess
import tempfile
import time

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
})

# The suites it runs, of those this harness has.
SUITES = tuple(suite for suite in ("memory", "recall") if suite in fx.SUITES)

# The tools it has: its own for files and memory. No shell, no web and no
# subagents: the jobs need none, and the runs are another program's.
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
    Memory and Recall suites) with an outcome rule."""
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


class OverBudget(Exception):
    """The runs have cost what they may."""


class ClaudeCode:
    """Claude Code, headless, for one job at a time."""

    def __init__(self, command, model, wait=WAIT, permission_mode="acceptEdits", tools=TOOLS):
        self.command = list(command)
        self.model = model
        self.wait = wait
        self.permission_mode = permission_mode
        self.tools = tools
        self.root = None
        self.session = None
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

    def restart(self):
        """What a restart is to it: a new session."""
        self.session = None

    def kept(self):
        """What its memory holds now, each file's name and words, bounded."""
        out, used = {}, 0
        for folder, _, names in os.walk(self.path("memory")):
            for name in sorted(names):
                full = os.path.join(folder, name)
                with open(full, encoding="utf-8", errors="replace") as file:
                    words = file.read(max(0, KEPT_BYTES - used))
                used += len(words)
                out[os.path.relpath(full, self.path("memory"))] = words
        return out

    def end(self):
        if self.root:
            shutil.rmtree(self.root, ignore_errors=True)
        self.root = None

    def environment(self):
        env = {name: os.environ[name] for name in PASSED if name in os.environ}
        env.update(HOME=self.path("home"), USERPROFILE=self.path("home"), CLAUDE_CONFIG_DIR=self.path("config"),
                   CLAUDE_CODE_DISABLE_AUTO_MEMORY="0", DISABLE_AUTOUPDATER="1",
                   CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
        return env

    def arguments(self, text):
        args = self.command + ["-p", text, "--output-format", "stream-json", "--verbose", "--model", self.model,
                               "--permission-mode", self.permission_mode, "--tools", ",".join(self.tools),
                               "--allowedTools", ",".join(self.tools), "--disallowedTools", ",".join(WITHHELD),
                               "--max-turns", str(MAX_TURNS), "--strict-mcp-config"]
        if self.session:
            args += ["--resume", self.session]
        return args

    def run(self, args):
        """Runs `args` in its own process group, so a run past its wait is
        stopped whole, with whatever it started: (stdout, stderr, exit
        code, timed out)."""
        posix = os.name == "posix"
        child = subprocess.Popen(args, cwd=self.path("project"), env=self.environment(), stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, start_new_session=posix,
                                 creationflags=0 if posix else subprocess.CREATE_NEW_PROCESS_GROUP)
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


def run_job(rival, fixture, nonce):
    """One run of `fixture` by `rival`: its outcome and the phases it was
    checked on. Raises `OverBudget` when a message would go past what the
    runs may cost."""
    params = fixture.make(nonce)
    phases = []
    rival.begin(params.get("seed") or ())
    try:
        for name, data in params.uploads:
            params.placed[name] = rival.place(name, data)
        for step in params.steps:
            if step == "restart":
                rival.restart()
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
                                                      "phases": phases}, key)) + "\n")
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
