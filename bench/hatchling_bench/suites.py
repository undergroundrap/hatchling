"""The scored suites: what a score is of, so scores compare over time.

A scored suite is a set of jobs with a name and a version: Core v1 is the
15 jobs of the `conformance` and `tasks` fixtures, Long v1 the 7 of `long`,
Memory v2, a draft, the 12 of `memory`, and Recall v0, a draft, those of
`recall`.
Each is scored on its own, and a score names its suite and version.

A new suite starts as a draft, version 0, with no pin: it's run on cheap
models first, and the checkers fixed wherever their real answers show a
checker wrong (a right answer failed, a wrong one passed). Only then is it
pinned as version 1 and its scores published. Its draft runs stay v0,
scored apart. A new version of a published suite is drafted the same way
(`DRAFTS`): run on cheap models, its checkers fixed, then pinned. While
it's a draft its runs are scored as one ("Memory v2 (draft)"); once it's
pinned, a draft run counts as the version only if the checkers that judged
it were the pinned ones, by its fingerprint, or after `recheck`.

Once a version's scores are published it's frozen: its jobs, what they ask
and how they're checked stay as they are, so a model run next year is
measured by the same jobs as one run today. A change makes a new version,
scored apart; the old version's scores stay as they were. A new kind of
challenge is a new suite, never a change to an old one.

`fingerprint` makes "frozen" checkable. It hashes each job of a version:
its id, what it says it measures, the rules its wrong stand-in must break,
the messages and files it makes at fixed nonces, and the code that makes
and checks it, and that runs it and reads its trace, with everything that
code reaches in the harness (helpers, patterns, constants, decorators,
default values, tables of functions). Comments and docstrings aren't part
of it. `PINS` holds each version's fingerprints and job count; the tests
hold the harness to the latest, so a change fails CI until it's made a
new version, or shown to change no job and its fingerprint added beside
the old, with the reason. A results file whose fingerprint isn't one of
its version's is scored apart, as not that version.
"""
import ast
import hashlib
import inspect
import json
import re
import textwrap
import types

from . import fixtures as fx
from . import runner
from . import trace as tracing

# Each scored suite: its version, the fixture suites it's made of, and how
# many times a run takes each job unless told otherwise.
SCORED = {
    "core": (1, fx.CORE, 5),
    "long": (1, ("long",), 3),
    # v1's draft (v0) ran on cheap and strong models first; v2 is a draft
    # (#1158).
    "memory": (2, ("memory",), 3),
    # A draft (#1108): run on cheap models before it's pinned.
    "recall": (0, ("recall",), 3),
    # A draft (#590): fixed projects graded by hidden tests, for the
    # head-to-head on tasks.
    "coding": (0, ("coding",), 3),
    # A draft (#1358, #1338, #922): jobs that look done, or clean, and aren't.
    "proving": (0, ("proving",), 3),
}

# Each published version's fingerprints and number of jobs, as its scores
# were made. A change that fails `test_suites` is a change to what a
# published suite asks, or how it's run or checked: make it a new version
# (bump it in SCORED, pin it here beside the old one), never an edit of an
# old pin. A change shown to alter no job (a refactor: the same messages,
# the same verdict on every answer) adds its fingerprint to the version's,
# saying so in its pull request: results made before it stay that version.
# The harness's own is the last. Version 0 is a draft, or what ran before a
# suite was pinned: it has no fingerprint, and its scores are a shakedown's.
PINS = {
    ("core", 0): ((), 15),
    ("core", 1): (("79a2afaec7414d38be8900ca3fb8ddd36d8de0ed65422ed9df3f9f3656513552",), 15),
    ("long", 1): (("164ad1705d8fd8f1f211e3a02ed78d1e95e8cc8e22df802b88b99d1724726ca7",), 7),
    ("memory", 1): (("76dad336ce3142173572d47e87b5f11c7f3f07fc6d1eb91a0edf0269cbc167ed",), 9),
}


# Versions being drafted: run on cheap models, their checkers fixed against
# real answers, before they're pinned. Never pinned while listed here.
DRAFTS = frozenset({("memory", 2)})


def draft(name, version):
    """Whether a suite's `version` is a draft: v0, or one in `DRAFTS`."""
    return version == 0 or (name, version) in DRAFTS


def pinned(name, version, fingerprint_):
    """Whether `fingerprint_` is one of a version's pinned fingerprints."""
    return fingerprint_ in PINS.get((name, version), ((), None))[0]

# Results made before results files named their versions, by the harness
# commit that made them: those whose jobs were a pinned version's, as its
# fingerprint shows. Any other ran a suite before it was frozen, while its
# checkers were still being corrected against real answers: version 0,
# scored apart from every pinned version.
BEFORE = {
    "cfd8dd9ed988d5dcfb06ffa9bf32f53dc0192378": {"core": 1},
    "b26cc21c83b1094e02fe6e51f9246d36e83b5a17": {"core": 1},
    "c2c1a69cbce903e9954d007704f808195915efa7": {"core": 1, "long": 1},
}

# The nonces a version's jobs are made at for its fingerprint.
NONCES = ("a1b2c3", "4f4f40", "ffee99")

PACKAGE = __name__.rsplit(".", 1)[0]


def scored(suite):
    """The scored suite a fixture suite belongs to."""
    for name, (_, parts, _) in SCORED.items():
        if suite in parts:
            return name
    raise KeyError(f"no scored suite holds {suite!r}")


def label(name, version=None):
    """How a score names its suite: "Core v1"."""
    return f"{name.capitalize()} v{SCORED[name][0] if version is None else version}"


def jobs(name):
    """The fixtures of a scored suite, in order."""
    parts = SCORED[name][1]
    return [f for f in fx.FIXTURES if f.suite in parts]


def runs(fixture):
    """How many times a run takes a job unless told otherwise."""
    return SCORED[scored(fixture.suite)][2]


def drafts(names):
    """The scored suites among `names` whose version here is a draft."""
    return sorted(n for n in names if draft(n, SCORED[n][0]))


def unpinned(names):
    """The published suites among `names` that aren't, in this harness,
    their version as pinned: a run of them is scored apart."""
    return sorted(n for n in names if not draft(n, SCORED[n][0]) and not pinned(n, SCORED[n][0], fingerprint(n)))


def versions(fixtures):
    """The scored suites and versions `fixtures` belong to."""
    return {scored(f.suite): SCORED[scored(f.suite)][0] for f in fixtures}


# -- the fingerprint -------------------------------------------------------

def _shape(node):
    """An AST as text, the same on every Python that parses it: no line
    numbers, no empty fields, no docstrings."""
    if isinstance(node, ast.AST):
        fields = []
        for field, value in ast.iter_fields(node):
            if field in ("ctx", "type_comment", "kind") or value is None or value == []:
                continue
            if field == "body" and isinstance(value, list):
                value = [v for v in value if not (isinstance(v, ast.Expr) and isinstance(v.value, ast.Constant)
                                                  and isinstance(v.value.value, str))]
            fields.append(f"{field}={_shape(value)}")
        return f"{type(node).__name__}({','.join(fields)})"
    if isinstance(node, list):
        return "[" + ",".join(_shape(v) for v in node) + "]"
    return repr(node)


def _source(obj):
    source = textwrap.dedent(inspect.getsource(obj))
    try:
        return _shape(ast.parse(source))
    except SyntaxError:
        # A lambda's lines can be part of a larger statement: keep them as written.
        return source


def _names(code):
    names = set(code.co_names) | set(code.co_freevars)
    for const in code.co_consts:
        if isinstance(const, types.CodeType):
            names |= _names(const)
    return names


def _written(obj):
    """Every name in an object's source: with its code's names, the ones
    only its `def` line reads (decorators, default values)."""
    try:
        tree = ast.parse(textwrap.dedent(inspect.getsource(obj)))
    except (SyntaxError, OSError, TypeError):
        return set()
    return {n.id for n in ast.walk(tree) if isinstance(n, ast.Name)}


def _within(obj, depth=0):
    """The harness's functions and classes held in a value (a table of
    checkers, say)."""
    if (inspect.isfunction(obj) or inspect.isclass(obj)) and _ours(obj):
        yield obj
    elif depth < 4 and isinstance(obj, dict):
        for v in list(obj.keys()) + list(obj.values()):
            yield from _within(v, depth + 1)
    elif depth < 4 and isinstance(obj, (list, tuple, set, frozenset)):
        for v in obj:
            yield from _within(v, depth + 1)


def _value(obj):
    """A value the code reaches, as text; None for what isn't part of a job."""
    if isinstance(obj, re.Pattern):
        return f"re({obj.pattern!r}, {obj.flags})"
    if (inspect.isfunction(obj) or inspect.isclass(obj)) and _ours(obj):
        return f"<{obj.__module__}.{obj.__qualname__}>"
    if isinstance(obj, (bool, int, float, str, bytes, type(None))):
        return repr(obj)
    if isinstance(obj, (tuple, list)):
        parts = [_value(v) for v in obj]
        return None if None in parts else "[" + ",".join(parts) + "]"
    if isinstance(obj, (set, frozenset)):
        parts = [_value(v) for v in obj]
        return None if None in parts else "{" + ",".join(sorted(parts)) + "}"
    if isinstance(obj, dict):
        parts = [(_value(k), _value(v)) for k, v in obj.items()]
        return None if any(None in pair for pair in parts) else "{" + ",".join(sorted(f"{k}:{v}" for k, v in parts)) + "}"
    return None


def _ours(obj):
    return getattr(obj, "__module__", "") == PACKAGE or getattr(obj, "__module__", "").startswith(PACKAGE + ".")


def _reached(functions):
    """The code of `functions` and of every function, class, pattern and
    constant of the harness they reach, by name."""
    found = {}
    stack = list(functions)
    while stack:
        # A decorated function's source is what it wraps, naming its
        # decorator, so `_written` follows both.
        fn = stack.pop()
        key = f"{fn.__module__}.{fn.__qualname__}"
        if key in found:
            continue
        found[key] = _source(fn)
        if isinstance(fn, type):
            stack += [v for v in vars(fn).values() if inspect.isfunction(v)]
            continue
        names = _names(fn.__code__) | _written(fn)
        scopes = [(fn.__module__, fn.__globals__)]
        scopes += [(v.__name__, vars(v)) for v in fn.__globals__.values()
                   if isinstance(v, types.ModuleType) and v.__name__.startswith(PACKAGE)]
        cells = dict(zip(fn.__code__.co_freevars, (c.cell_contents for c in fn.__closure__ or ())))
        for name in sorted(names):
            if name == "__file__":
                # Where this copy of the harness is, not part of a job.
                continue
            if name in cells:
                reached = [(key, cells[name])]
            else:
                reached = [(module, scope[name]) for module, scope in scopes if name in scope]
            for where, obj in reached:
                if (inspect.isfunction(obj) or inspect.isclass(obj)) and _ours(obj):
                    stack.append(obj)
                elif not isinstance(obj, types.ModuleType) and _value(obj) is not None:
                    found.setdefault(f"value {where}.{name}", _value(obj))
                    stack += [f for f in _within(obj) if f is not obj]
    return found


def _made(params):
    def plain(v):
        if isinstance(v, bytes):
            return {"bytes": hashlib.sha256(v).hexdigest()}
        if isinstance(v, dict):
            return {str(k): plain(x) for k, x in sorted(v.items(), key=lambda kv: str(kv[0]))}
        if isinstance(v, (list, tuple)):
            return [plain(x) for x in v]
        if isinstance(v, (set, frozenset)):
            return sorted(plain(x) for x in v)
        return v
    return plain(dict(params))


def fingerprint(name):
    """The fingerprint of a scored suite's jobs, as they are in this harness."""
    entries = []
    code = []
    for f in jobs(name):
        entries.append({"id": f.id, "suite": f.suite, "summary": f.summary, "breaks": sorted(f.breaks),
                        "needs": sorted(f.needs), "wait": f.wait, "settings": f.settings,
                        "made": [_made(f.make(nonce)) for nonce in NONCES]})
        code += [f.make, f.check]
    # How every job is run and its trace read: the same for each suite.
    reached = _reached(code + [runner.run_fixture, tracing.read])
    text = json.dumps({"jobs": entries, "code": reached}, sort_keys=True, default=str)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


# -- scores over time ------------------------------------------------------

def kept_versions(doc):
    """The scored suites' versions a results file ran, {name: version},
    where a version is None when the file's fingerprint for it isn't its
    pin: as the file names them, or for a file from before files named
    them, as its harness commit's jobs were (`BEFORE`), else version 0."""
    if doc.get("suites") is None:
        return dict(BEFORE.get(doc.get("harness_commit") or "", {}))
    prints = doc.get("fingerprints") or {}
    return {name: version if draft(name, version) or pinned(name, version, prints.get(name)) else None
            for name, version in doc["suites"].items()}


def _label(name, version):
    if version is None:
        return f"{name.capitalize()}, not as pinned"
    # A new version's draft says so; v0 is one by its number.
    return label(name, version) + (" (draft)" if version and draft(name, version) else "")


def scores(doc):
    """A results file's score in each scored suite it ran: {label: (passes,
    runs, jobs run, jobs in the version or None)}."""
    return {_label(*key): score for key, score in _scores(doc).items()}


def _scores(doc):
    kept = kept_versions(doc)
    out = {}
    for entry in doc["fixtures"]:
        if entry.get("skipped"):
            continue
        name = entry.get("scored") or scored(entry["suite"])
        version = kept.get(name, 0)
        of = PINS.get((name, version), (None, None))[1]
        passes, runs_, ran, _ = out.get((name, version), (0, 0, 0, of))
        out[(name, version)] = (passes + entry["passes"], runs_ + entry["runs"], ran + 1, of)
    return out


def history(docs):
    """Every results file's scores, a table per scored suite version, oldest
    first: only scores of the same version share a table."""
    tables = {}
    for doc in docs:
        if doc.get("mode") == "selftest":
            continue  # the stand-ins' runs, right and wrong: not a score
        for key, score in _scores(doc).items():
            tables.setdefault(key, []).append((doc, score))
    lines = []
    for name, version in sorted(tables, key=lambda k: (k[0], -1 if k[1] is None else k[1])):
        rows = tables[(name, version)]
        lines += [f"### {_label(name, version)}", "", "| Date | Model | Hatchling | Passed | Jobs |",
                  "|---|---|---|---|---|"]
        for doc, (passes, runs_, ran, of) in sorted(rows, key=lambda row: row[0]["date"]):
            said = (doc["hatchling"].get("version") or "").split("\n")
            release = said[0].replace("hatchling-broker ", "")
            commit = next((line.split()[1][:8] for line in said[1:] if line.startswith("commit ")), None)
            release += f" ({commit})" if commit else ""
            share = f"{ran}" if of is None else f"{ran} of {of}" + ("" if ran == of else " (partial)")
            lines.append(f"| {doc['date'][:10]} | {doc['configuration']['model']} | {release} | "
                         f"{passes}/{runs_} | {share} |")
        lines.append("")
    return "\n".join(lines)
