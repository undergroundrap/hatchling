"""Running a fixture: its setup, each message as a chat run, what each
run came to, and the fixture's checker over all of it."""
import secrets
import time

from . import trace as tracing
from .api import ApiError

# How long one message's run may take before the harness stops it.
WAIT = 900


def resolve(listed, cell):
    """The trace's name for the run a chat message names. The message
    names the run's cell (`run-…`); the trace keeps it as `run-…@<started>`.
    Without a name, the newest chat run."""
    chats = [r for r in listed if r.get("chat")]
    if cell is None:
        return chats[0]["run"] if chats else None
    for entry in chats:
        if entry["run"] == cell or entry["run"].startswith(cell + "@"):
            return entry["run"]
    return None


def phase(api, text, wait=WAIT):
    """One message on the chat, and what its run came to: the answer, how
    it ended, every tool call from the trace, and the files and folders
    it gave, read back from the Library."""
    sent = time.time()
    out = api.chat(text, wait)
    # A run whose summary hasn't come may still be going (it timed out, or
    # Hatchling said something and the run went on): stop it and see it
    # end, so nothing it says later lands in the next message's run.
    if out["summary"] is None:
        api.end_run(out["run"])
    calls = []
    run = resolve(api.runs(), out["run"])
    if run is not None:
        try:
            calls = api.trace(run)
        except ApiError:
            calls = []
    read = tracing.read(calls, text) if calls else {"tools": {}, "calls": [], "turns": [], "replies": 0,
                                                     "kept": False, "tokens": {}, "refused": None}
    files = []
    for offered in out["offered_files"]:
        _, data = api.download(offered["id"])
        files.append({"name": offered.get("name", ""), "data": data})
    folders = []
    for offered in out["offered_folders"]:
        entries = api.folder_entries(offered["id"])
        got = []
        for place, entry in enumerate(entries):
            _, data = api.download(offered["id"], file=place)
            got.append({"path": entry["path"], "data": data})
        folders.append({"name": offered.get("name", ""), "files": got})
    return dict(read, answer=out["answer"], failed=out["failed"], timed_out=out["timed_out"],
                out_of_steps=out["out_of_steps"], summary=out["summary"], seconds=out["seconds"], notes=out["notes"],
                files=files, folders=folders, cards=out["cards"], run=run, sent=sent)


def run_fixture(api, control, fixture, standin=None, variant=None, wait=WAIT, nonce=None):
    """One run of `fixture`. With a stand-in, `variant` ("right" or
    "wrong") picks the script it plays. Returns the outcome and the
    phases it was checked on."""
    params = fixture.make(nonce or secrets.token_hex(3))
    wait = max(wait, fixture.wait or 0)
    try:
        api.new_conversation()
        for name, data in params.uploads:
            params.placed[name] = api.put_file(name, data)
        scripts = (fixture.right if variant == "right" else fixture.wrong)(params) if standin else None
        phases, message = [], 0
        for step in params.steps:
            if step == "restart":
                control.restart()
                api.reconnect()
                api.new_conversation()
                continue
            if standin:
                standin.script = scripts[message]
            message += 1
            phases.append(phase(api, step, wait))
    finally:
        if standin:
            standin.script = None
    broken = [{"rule": rule, "why": why} for rule, why in fixture.check(phases, params)]
    if not all(p["kept"] for p in phases):
        # Not the model's failing: what it did couldn't be read, so the
        # run is counted as failed and says why.
        broken.append({"rule": "trace_kept", "why": "the broker didn't keep this run's trace whole, so its "
                                                    "calls couldn't be checked"})
    last = phases[-1]
    invalid = len([1 for p in phases for c in p["calls"]
                   if c["name"] not in p["tools"] or tracing.schema_problems(c["args"], p["tools"][c["name"]])])
    outcome = {
        "pass": not broken, "broken": broken, "nonce": params.nonce,
        "seconds": round(sum(p["seconds"] or 0 for p in phases), 1),
        "model_calls": sum((p["summary"] or {}).get("model_calls") or 0 for p in phases) or None,
        "output_tokens": sum((p["summary"] or {}).get("output_tokens") or 0 for p in phases) or None,
        # As the provider's replies counted them, the capability probe's
        # left out.
        "tokens": {kind: sum(p["tokens"].get(kind, 0) for p in phases) for kind in ("input", "cached", "output")},
        "tool_calls": sum(len(p["calls"]) for p in phases),
        "calls_per_turn": [n for p in phases for n in p["turns"]],
        "invalid_arguments": invalid,
        "out_of_steps": bool(last["out_of_steps"]),
        "trace_kept": all(p["kept"] for p in phases),
    }
    # Why a hosted model's run may say nothing of the model: its provider
    # turned its last call away (a rate limit, no credit left), or the
    # broker did, and it ended with no answer, or ran out of time as it
    # waited to ask again.
    outcome["provider_refused"] = next((p["refused"] for p in phases if not p["answer"] and p["refused"]), None)
    ended = [p for p in phases if not p["answer"] and not p["timed_out"]]
    outcome["calls_held_back"] = sum((p["summary"] or {}).get("model_calls_refused") or 0 for p in ended
                                     # Refused by the run's own budget, not a limit of the owner's.
                                     if "used its token budget for one run" not in (p["failed"] or ""))
    return outcome, phases


def dump(path, fixture, outcome, phases):
    """A run's phases as JSON, for reading why it went as it did: each
    call with its arguments and output, the answer, and each file given
    by name, size and hash (not its bytes)."""
    import hashlib
    import json

    def given(f):
        return {"name": f.get("name") or f.get("path"), "bytes": len(f["data"]),
                "sha256": hashlib.sha256(f["data"]).hexdigest()}
    record = {"fixture": fixture.id, "outcome": outcome, "phases": [
        {"answer": p["answer"], "failed": p["failed"], "notes": p.get("notes"), "timed_out": p["timed_out"], "out_of_steps": p["out_of_steps"],
         "run": p["run"], "summary": p["summary"], "turns": p["turns"],
         "calls": [{k: c[k] for k in ("name", "raw", "status", "output", "turn")} for c in p["calls"]],
         "files": [given(f) for f in p["files"]],
         "cards": p.get("cards", []),
         "folders": [{"name": f["name"], "files": [given(x) for x in f["files"]]} for f in p["folders"]]}
        for p in phases]}
    with open(path, "a", encoding="utf-8") as file:
        file.write(json.dumps(record, default=str) + "\n")


def selftest_problems(fixture, right_broken, wrong_broken):
    """Why a fixture's checker isn't proven by its stand-ins: the right
    script must break nothing, and the wrong one exactly its rules."""
    problems = []
    if right_broken:
        problems.append(f"{fixture.id}: the right stand-in broke {sorted(right_broken)}")
    if set(wrong_broken) != set(fixture.breaks):
        problems.append(f"{fixture.id}: the wrong stand-in broke {sorted(wrong_broken)}, "
                        f"not exactly {sorted(fixture.breaks)}")
    return problems
