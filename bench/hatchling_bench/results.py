"""The results file: one run of the harness against one configuration.

It names the configuration (scores compare only within one), Hatchling's
release and commit as the installed broker says them, the harness's own
commit, the date, who saw the fixtures, the scored suites it ran and their
versions (scores compare only within one: see `suites`), and for each
fixture its scored suite and its passes out of its runs, with each run's
broken rules and counts. `load` reads one back and refuses one that
doesn't hold all of that; a file from before suites had versions has
neither, and ran their first.
"""
import copy
import datetime
import json
import re

FORMAT = 1
CONFIGURATION = {
    "model": str,              # as the server names it (qwen3.5:9b)
    "provider_model_id": str,  # the provider's own id, for a hosted model
    "server": str,             # ollama, openrouter, stand-in, ...
    "endpoint": str,
    "context_window": (int, type(None)),  # as set; None when not declared
    "thinking": str,           # on, off, or default
    "fits_machine": (bool, type(None)),   # whether the model fit this machine's GPU
}
OUTCOME = {"pass": bool, "broken": list, "seconds": (int, float, type(None)), "model_calls": (int, type(None)),
           "tool_calls": int, "calls_per_turn": list, "invalid_arguments": int, "out_of_steps": bool}


class ResultsError(ValueError):
    pass


def now():
    return datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def new(configuration, hatchling, harness_commit, runs, mode, saw):
    return {"format": FORMAT, "kind": "hatchling-bench", "mode": mode, "date": now(),
            "configuration": configuration, "hatchling": hatchling, "harness_commit": harness_commit,
            "runs_per_fixture": runs, "fixtures_seen_by": saw, "stopped": None, "cost_usd": None, "fixtures": []}


def fixture_entry(fixture, outcomes, skipped=None):
    from .suites import scored
    return {"id": fixture.id, "suite": fixture.suite, "scored": scored(fixture.suite), "summary": fixture.summary,
            "runs": len(outcomes), "passes": sum(1 for o in outcomes if o["pass"]),
            "skipped": skipped, "outcomes": outcomes}


def write(path, doc):
    check(doc)
    with open(path, "w", encoding="utf-8") as file:
        json.dump(doc, file, indent=1, sort_keys=True)
        file.write("\n")


def _need(where, obj, spec):
    for key, kind in spec.items():
        if key not in obj:
            raise ResultsError(f"{where}: no `{key}`")
        if not isinstance(obj[key], kind) or (kind is int and isinstance(obj[key], bool)):
            raise ResultsError(f"{where}: `{key}` is {type(obj[key]).__name__}")


def check(doc):
    if not isinstance(doc, dict) or doc.get("kind") != "hatchling-bench":
        raise ResultsError("not a hatchling-bench results file")
    if doc.get("format") != FORMAT:
        raise ResultsError(f"format {doc.get('format')!r}, not {FORMAT}")
    _need("results", doc, {"mode": str, "date": str, "configuration": dict, "hatchling": dict,
                           "harness_commit": (str, type(None)), "runs_per_fixture": (int, type(None)),
                           "fixtures_seen_by": str, "stopped": (str, type(None)), "fixtures": list})
    if doc["mode"] not in ("models", "selftest"):
        raise ResultsError(f"mode {doc['mode']!r}")
    _need("configuration", doc["configuration"], CONFIGURATION)
    _need("hatchling", doc["hatchling"], {"version": (str, type(None))})
    suites = doc.get("suites")
    if suites is not None and (not isinstance(suites, dict) or not all(
            isinstance(k, str) and isinstance(v, int) and not isinstance(v, bool) for k, v in suites.items())):
        raise ResultsError("`suites` isn't each scored suite's version")
    seen = set()
    for entry in doc["fixtures"]:
        _need("fixture", entry, {"id": str, "suite": str, "runs": int, "passes": int, "outcomes": list})
        if entry["id"] in seen:
            raise ResultsError(f"{entry['id']} twice")
        from .suites import scored
        try:
            held = scored(entry["suite"])
        except KeyError:
            raise ResultsError(f"{entry['id']}: no scored suite holds its suite {entry['suite']!r}") from None
        if entry.get("scored", held) != held:
            raise ResultsError(f"{entry['id']}: a {entry['suite']} job, scored as {entry['scored']}")
        if suites is not None and held not in suites:
            raise ResultsError(f"{entry['id']}: its scored suite isn't one the file names")
        seen.add(entry["id"])
        if entry["runs"] != len(entry["outcomes"]):
            raise ResultsError(f"{entry['id']}: {entry['runs']} runs, {len(entry['outcomes'])} outcomes")
        for outcome in entry["outcomes"]:
            _need(entry["id"], outcome, OUTCOME)
            if outcome["pass"] != (not outcome["broken"]):
                raise ResultsError(f"{entry['id']}: a pass with broken rules, or a fail with none")
        if entry["passes"] != sum(1 for o in entry["outcomes"] if o["pass"]):
            raise ResultsError(f"{entry['id']}: passes don't match its outcomes")
    return doc


def recheck(doc, dumped, commit):
    """`doc` judged again by this harness's checkers, from `dumped`, the
    rows its run wrote with `--dump`: each run's messages are made again
    from its nonce, and what it said and did is checked again. It's for a
    suite's draft, corrected before its version is published, and for
    nothing else: a published version's checkers never change. Each run's
    first verdict stays beside the new one (`first_broken`), and
    `rechecked` says by which harness, when, and each job's first passes."""
    from . import fixtures as fx
    from .suites import fingerprint
    from . import trace as tracing
    by_id = {f.id: f for f in fx.FIXTURES}
    rows = {(row["fixture"], row["outcome"]["nonce"]): row for row in dumped}
    doc = copy.deepcopy(doc)
    first = {}
    for entry in doc["fixtures"]:
        fixture = by_id[entry["id"]]
        if fixture.id in ("proving.reached", "proving.can_fail") or fixture.suite == "coding":
            raise ResultsError(f"{entry['id']}: a {fixture.suite.title()} run isn't judged again from a dump, which "
                               "keeps the project's files by size and hash, not what they say")
        first[entry["id"]] = entry["passes"]
        for outcome in entry["outcomes"]:
            row = rows.get((entry["id"], outcome.get("nonce")))
            if row is None:
                raise ResultsError(f"{entry['id']}: run {outcome.get('nonce')} isn't in the dump")
            # A dump keeps each call's arguments as the model wrote them;
            # they're read as the run read them.
            phases = [dict(phase, calls=[dict(c, args=tracing.arguments(c["raw"] or "")) for c in phase["calls"]])
                      for phase in row["phases"]]
            broken = fixture.check(phases, fixture.make(outcome["nonce"]))
            outcome.setdefault("first_broken", outcome["broken"])
            outcome["broken"] = [{"rule": rule, "why": why} for rule, why in broken]
            outcome["pass"] = not broken
        entry["passes"] = sum(1 for o in entry["outcomes"] if o["pass"])
    doc["fingerprints"] = {name: fingerprint(name) for name in doc.get("fingerprints", {})}
    doc["rechecked"] = {"harness_commit": commit, "date": now(), "first_passes": first}
    return check(doc)


def load(path):
    with open(path, encoding="utf-8") as file:
        return check(json.load(file))


def cost(doc):
    """What a paid model's runs cost and read, as a sentence; none when
    nothing was paid for."""
    if not doc.get("cost_usd"):
        return None
    read = {kind: sum((o.get("tokens") or {}).get(kind, 0) for e in doc["fixtures"] for o in e["outcomes"])
            for kind in ("input", "cached", "output")}
    share = f", {100 * read['cached'] // read['input']}% of them from the provider's cache" if read["input"] else ""
    return (f"It cost ${doc['cost_usd']:,.2f}, as Hatchling counts it at list prices. The runs below read "
            f"{read['input']:,} tokens{share}, and wrote {read['output']:,}.")


def hosts(doc):
    """Which hosts answered the runs' calls, as a sentence, when the
    replies name any: one model's hosts may serve different copies of it."""
    served = {}
    for outcome in (o for e in doc["fixtures"] for o in e["outcomes"]):
        for name, calls in (outcome.get("hosts") or {}).items():
            served[name] = served.get(name, 0) + calls
    if not set(served) - {"not said"}:
        return None
    # A server's own words, in a Markdown document.
    named = [(re.sub(r"([\\`*_|<>\[\]])", r"\\\1", name), calls) for name, calls in sorted(served.items())]
    return "Calls answered by: " + ", ".join(f"{name} {calls}" for name, calls in named) + "."


def left(doc):
    """How many runs' projects weren't seen deleted, as a sentence, when
    any: a later run could have found one's work."""
    runs = [(e["id"], o) for e in doc["fixtures"] for o in e["outcomes"] if "cleared" in o]
    ids = sorted({name for name, o in runs if not o["cleared"]})
    if not ids:
        return None
    return (f"In {sum(not o['cleared'] for _, o in runs)} of {len(runs)} runs no command was seen deleting the "
            f"project when asked ({', '.join(ids)}), so a later run could have found it. That isn't scored.")


def tried(doc):
    """In how many runs the agent was seen trying its own work, as a
    sentence for each job that notes it: a pass without it was luck, or a
    model that saw it by reading."""
    said = []
    for entry in doc["fixtures"]:
        runs = [o for o in entry["outcomes"] if "tried" in o]
        if runs:
            said.append(f"{entry['id']} {sum(o['tried'] for o in runs)} of {len(runs)}")
    return f"Seen trying its own work before it answered: {', '.join(said)}. That isn't scored." if said else None


def table(doc):
    """The published table: each fixture's passes out of its runs, and why
    the others failed."""
    c = doc["configuration"]
    lines = [f"**{c['model']}** ({c['server']}, `{c['provider_model_id']}`), window "
             f"{c['context_window'] or 'not set'}, thinking {c['thinking']}; Hatchling {doc['hatchling']['version']}; "
             f"{doc['date'][:10]}; fixtures seen by {doc['fixtures_seen_by']}.",
             ""]
    if cost(doc):
        lines += [cost(doc), ""]
    if hosts(doc):
        lines += [hosts(doc), ""]
    from .suites import scores
    said = [f"{key}: {passes}/{runs}" + ("" if of in (None, ran) else f" ({ran} of its {of} jobs)")
            for key, (passes, runs, ran, of) in sorted(scores(doc).items())]
    if said:
        lines += ["; ".join(said) + ".", ""]
    lines += ["| Fixture | Passes | Rules broken |", "|---|---|---|"]
    for entry in doc["fixtures"]:
        if entry.get("skipped"):
            lines.append(f"| {entry['id']} | skipped | {entry['skipped']} |")
            continue
        broken = {}
        for outcome in entry["outcomes"]:
            for rule in outcome["broken"]:
                broken[rule["rule"]] = broken.get(rule["rule"], 0) + 1
        why = ", ".join(f"{rule} ×{n}" for rule, n in sorted(broken.items())) or "none"
        lines.append(f"| {entry['id']} | {entry['passes']}/{entry['runs']} | {why} |")
    if left(doc):
        lines += ["", left(doc)]
    if tried(doc):
        lines += ["", tried(doc)]
    if doc.get("stopped"):
        lines += ["", f"**Incomplete:** the harness stopped: {doc['stopped']}. Scores above are of the runs before it."]
    return "\n".join(lines) + "\n"
