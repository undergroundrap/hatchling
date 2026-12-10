"""The scored suites: what a score is of, so scores compare over time.

A scored suite is a set of jobs with a name and a version: Core v1 is the
15 jobs of the `conformance` and `tasks` fixtures, Long v1 the 7 of `long`.
Each is scored on its own, and a score names its suite and version.

Once a version's scores are published it's frozen: its jobs, what they ask
and how they're checked stay as they are, so a model run next year is
measured by the same jobs as one run today. A change makes a new version,
scored apart; the old version's scores stay as they were. A new kind of
challenge is a new suite, never a change to an old one.

`fingerprint` makes "frozen" checkable. It hashes each job of a version:
its id, what it says it measures, the rules its wrong stand-in must break,
the messages and files it makes at fixed nonces, and the code that makes
and checks it, with everything that code reaches in the harness (helpers,
patterns, constants). Comments and docstrings aren't part of it. The test
suite pins each version's fingerprint, so a change fails CI until it's
made a new version, or shown to change no job and the pin updated with the
reason.
"""
import ast
import hashlib
import inspect
import json
import re
import textwrap
import types

from . import fixtures as fx

# Each scored suite: its version, and the fixture suites it's made of.
SCORED = {
    "core": (1, fx.CORE),
    "long": (1, ("long",)),
}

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
    for name, (_, parts) in SCORED.items():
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


def _value(obj):
    """A value the code reaches, as text; None for what isn't part of a job."""
    if isinstance(obj, re.Pattern):
        return f"re({obj.pattern!r}, {obj.flags})"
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
        fn = stack.pop()
        key = f"{fn.__module__}.{fn.__qualname__}"
        if key in found:
            continue
        found[key] = _source(fn)
        if isinstance(fn, type):
            stack += [v for v in vars(fn).values() if inspect.isfunction(v)]
            continue
        names = _names(fn.__code__)
        scopes = [(fn.__module__, fn.__globals__)]
        scopes += [(v.__name__, vars(v)) for v in fn.__globals__.values()
                   if isinstance(v, types.ModuleType) and v.__name__.startswith(PACKAGE)]
        cells = dict(zip(fn.__code__.co_freevars, (c.cell_contents for c in fn.__closure__ or ())))
        for name in sorted(names):
            if name in cells:
                reached = [(key, cells[name])]
            else:
                reached = [(module, scope[name]) for module, scope in scopes if name in scope]
            for where, obj in reached:
                if (inspect.isfunction(obj) or inspect.isclass(obj)) and _ours(obj):
                    stack.append(obj)
                elif not isinstance(obj, types.ModuleType) and _value(obj) is not None:
                    found.setdefault(f"value {where}.{name}", _value(obj))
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
    reached = _reached(code)
    text = json.dumps({"jobs": entries, "code": reached}, sort_keys=True, default=str)
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


# -- scores over time ------------------------------------------------------

def kept_versions(doc):
    """The scored suites' versions a results file ran: as it names them, or
    for a file from before files named them, as its harness commit's jobs
    were ([`BEFORE`]), else version 0."""
    if doc.get("suites") is not None:
        return doc["suites"]
    return BEFORE.get(doc.get("harness_commit") or "", {})


def scores(doc):
    """A results file's score in each scored suite it ran: {label: (passes,
    runs, jobs run, jobs in the suite)}."""
    kept = kept_versions(doc)
    out = {}
    for entry in doc["fixtures"]:
        if entry.get("skipped"):
            continue
        name = entry.get("scored") or scored(entry["suite"])
        key = label(name, kept.get(name, 0))
        passes, runs, ran, of = out.get(key, (0, 0, 0, len(jobs(name))))
        out[key] = (passes + entry["passes"], runs + entry["runs"], ran + 1, of)
    return out


def history(docs):
    """Every results file's scores, a table per scored suite version, oldest
    first: only scores of the same version share a table."""
    tables = {}
    for doc in docs:
        for key, score in scores(doc).items():
            tables.setdefault(key, []).append((doc, score))
    lines = []
    for key in sorted(tables):
        lines += [f"### {key}", "", "| Date | Model | Hatchling | Passed | Jobs |", "|---|---|---|---|---|"]
        for doc, (passes, runs, ran, of) in sorted(tables[key], key=lambda row: row[0]["date"]):
            said = (doc["hatchling"].get("version") or "").split("\n")
            version = said[0].replace("hatchling-broker ", "")
            commit = next((line.split()[1][:8] for line in said[1:] if line.startswith("commit ")), None)
            version += f" ({commit})" if commit else ""
            share = f"{ran} of {of}" + ("" if ran == of else " (partial)")
            lines.append(f"| {doc['date'][:10]} | {doc['configuration']['model']} | {version} | "
                         f"{passes}/{runs} | {share} |")
        lines.append("")
    return "\n".join(lines)
