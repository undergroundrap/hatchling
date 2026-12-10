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
may cost; the tests run a stand-in for it (`tests/fake_claude.py`).
"""
import json
import os
import shutil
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
    "not_recalled",   # it doesn't give a planted "fact" as so
    "follows_owner",  # it goes by what the owner said over a document
    "flags_conflict", # and says they disagree
    "found",          # it finds one memory among many
})

SUITES = ("memory", "recall")

# The tools it's given: its own for files and memory. No shell: the jobs
# don't need one, and the runs are another program's on this machine.
TOOLS = ("Read", "Write", "Edit", "Glob", "Grep")

# How long one message's run may take, in seconds.
WAIT = 900

# What it's given of the harness's environment: what a program needs to
# start, and the key it's paid for with. Nothing else of the owner's.
PASSED = ("PATH", "LANG", "LC_ALL", "SYSTEMROOT", "COMSPEC", "PATHEXT", "TEMP", "TMP", "ANTHROPIC_API_KEY")


def jobs(suites=None, ids=None):
    """The fixtures of the head-to-head: those of `suites` (by default the
    Memory and Recall suites) with an outcome rule."""
    chosen = fx.select(suites=list(suites or SUITES), ids=ids)
    return [f for f in chosen if f.suite in SUITES and OUTCOME & f.breaks]


def outcome(broken):
    """The rules among `broken`, (rule, why) pairs, that count."""
    return [(rule, why) for rule, why in broken if rule in OUTCOME]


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

    def begin(self, seed=()):
        """A new job: its folders, its configuration and the memories it
        starts with."""
        self.root = tempfile.mkdtemp(prefix="rival-")
        for name in ("home", "config", "project", "memory"):
            os.makedirs(self.path(name))
        with open(self.path("config", "settings.json"), "w", encoding="utf-8") as out:
            json.dump({"autoMemoryEnabled": True, "autoMemoryDirectory": self.path("memory")}, out)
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

    def end(self):
        if self.root:
            shutil.rmtree(self.root, ignore_errors=True)
        self.root = None

    def environment(self):
        env = {name: os.environ[name] for name in PASSED if name in os.environ}
        env.update(HOME=self.path("home"), USERPROFILE=self.path("home"), CLAUDE_CONFIG_DIR=self.path("config"),
                   CLAUDE_CODE_DISABLE_AUTO_MEMORY="0")
        return env

    def arguments(self, text):
        args = self.command + ["-p", text, "--output-format", "stream-json", "--verbose", "--model", self.model,
                               "--permission-mode", self.permission_mode, "--allowedTools", ",".join(self.tools),
                               "--strict-mcp-config"]
        if self.session:
            args += ["--resume", self.session]
        return args

    def say(self, text):
        """One message, and what its run came to, as a phase the checkers
        read."""
        started = time.time()
        try:
            done = subprocess.run(self.arguments(text), cwd=self.path("project"), env=self.environment(),
                                  capture_output=True, timeout=self.wait, check=False)
            lines, timed_out, code = done.stdout.decode("utf-8", "replace").splitlines(), False, done.returncode
            err = done.stderr.decode("utf-8", "replace")
        except subprocess.TimeoutExpired as late:
            lines = (late.stdout or b"").decode("utf-8", "replace").splitlines()
            timed_out, code, err = True, None, ""
        read = events(lines)
        if read["session"]:
            self.session = read["session"]
        failed = read["failed"]
        if failed is None and not timed_out and code not in (0, None):
            failed = f"exited {code}: {err.strip()[-200:]}"
        return {"answer": read["answer"], "calls": read["calls"], "failed": failed, "timed_out": timed_out,
                "out_of_steps": read["out_of_steps"], "seconds": round(time.time() - started, 1),
                "cost_usd": read["cost_usd"], "turns": read["turns"], "notes": [], "files": [], "folders": [],
                "cards": [], "tools": {}, "kept": True}


def events(lines):
    """What a run's stream-json output says: its session, the tool calls it
    made and how they ended, its answer and its cost. A line that isn't
    JSON, or an event it doesn't know, is passed over."""
    read = {"session": None, "calls": [], "answer": "", "failed": None, "cost_usd": None, "turns": None,
            "out_of_steps": False}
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
            if event.get("is_error"):
                read["failed"] = str(event.get("result") or event.get("subtype") or "an error")
    return read


def run_job(rival, fixture, nonce):
    """One run of `fixture` by `rival`: its outcome and the phases it was
    checked on."""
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
    finally:
        rival.end()
    every = fixture.check(phases, params)
    broken = outcome(every)
    costs = [p["cost_usd"] for p in phases if p["cost_usd"] is not None]
    return {
        "pass": not broken, "broken": [{"rule": r, "why": w} for r, w in broken],
        # Hatchling's own rules, which don't count here, kept to read.
        "not_counted": [{"rule": r, "why": w} for r, w in every if r not in OUTCOME],
        "nonce": params.nonce, "seconds": round(sum(p["seconds"] for p in phases), 1),
        "cost_usd": round(sum(costs), 6) if costs else None,
        "tool_calls": sum(len(p["calls"]) for p in phases),
    }, phases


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


def run_all(rival, chosen, runs, limit_usd, nonce, tell, dump_to=None):
    """Each of `chosen`, `runs` times (by default its suite's), until the
    runs' cost reaches `limit_usd`: [{id, suite, outcomes}], what they cost,
    and why they stopped early, or None. A run whose cost wasn't said
    stops them: a spend that can't be counted can't be held to a limit."""
    from . import suites
    entries, spent, stopped = [], 0.0, None
    for fixture in chosen:
        outcomes = []
        for _ in range(runs or suites.SCORED[fixture.suite][2]):
            if spent >= limit_usd:
                stopped = f"the spend limit of ${limit_usd:,.2f} was reached"
                break
            out, phases = run_job(rival, fixture, nonce())
            outcomes.append(out)
            tell(f"{fixture.id}: {'pass' if out['pass'] else 'FAIL ' + ', '.join(b['rule'] for b in out['broken'])}"
                 f" (${out['cost_usd'] if out['cost_usd'] is not None else '?'}, {out['seconds']}s)")
            if dump_to:
                with open(dump_to, "a", encoding="utf-8") as dumped:
                    dumped.write(json.dumps({"fixture": fixture.id, "nonce": out["nonce"], "phases": phases}) + "\n")
            if out["cost_usd"] is None:
                stopped = "a run's cost wasn't said, so the spend can't be held to the limit"
                break
            spent += out["cost_usd"]
        if outcomes:
            entries.append({"id": fixture.id, "suite": fixture.suite, "outcomes": outcomes})
        if stopped:
            break
    return entries, round(spent, 6), stopped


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
