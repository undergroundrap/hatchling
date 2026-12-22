"""The scored suites: each published version stays as it was scored, every
job is in one, and results name the versions they ran so scores compare
only within one.

    python3 -m unittest discover -s bench/tests -v
"""
import ast
import functools
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import longjobs as lj  # noqa: E402
from hatchling_bench import results, runner, suites  # noqa: E402
from hatchling_bench import trace as tracing  # noqa: E402

import twin  # noqa: E402

PINNED = suites.PINS

FROZEN = ("{label} changed: its jobs or how they're checked aren't as its published scores were made. "
          "A published suite is frozen: make this {next}, scored apart, or, if it changes no job, add its "
          "fingerprint to the version's in suites.PINS and say why in the pull request.")


class Frozen(unittest.TestCase):
    def test_each_published_version_is_as_it_was_scored(self):
        for name, (version, _, _) in suites.SCORED.items():
            if suites.draft(name, version):
                # A draft: no fingerprint to hold it to, until it's published.
                self.assertEqual(PINNED.get((name, version), ((),))[0], (),
                                 f"{suites.label(name)} is a draft, never pinned")
                continue
            with self.subTest(suite=name):
                pinned = PINNED.get((name, version))
                self.assertIsNotNone(pinned, f"{suites.label(name)} has no pinned fingerprint")
                self.assertEqual(suites.fingerprint(name), pinned[0][-1],
                                 FROZEN.format(label=suites.label(name), next=suites.label(name, version + 1)))
                self.assertEqual(len(suites.jobs(name)), pinned[1], f"{suites.label(name)}'s jobs")
        self.assertEqual(suites.unpinned(suites.SCORED), [])

    def test_every_job_is_in_one_scored_suite(self):
        for f in fx.FIXTURES:
            held = [name for name, (_, parts, _) in suites.SCORED.items() if f.suite in parts]
            self.assertEqual(len(held), 1, f.id)
        self.assertEqual(suites.SCORED["core"][1], fx.CORE, "Core is what a plain run takes")
        self.assertEqual(len(suites.jobs("core")), 15)
        self.assertEqual(len(suites.jobs("long")), 7)
        self.assertEqual(suites.versions(fx.select()), {"core": 1})
        self.assertEqual(suites.versions(fx.select(every=True)), {"core": 1, "long": 1, "memory": 2, "recall": 0,
                                                                       "coding": 0, "proving": 0})
        self.assertEqual(len(suites.jobs("memory")), 12)
        # v1 stays pinned as its scores were made (#1158).
        self.assertEqual(len(PINNED[("memory", 1)][0]), 1)
        self.assertEqual({suites.runs(f) for f in suites.jobs("memory")}, {3})
        self.assertEqual({suites.runs(f) for f in suites.jobs("core")}, {5})
        self.assertEqual({suites.runs(f) for f in suites.jobs("long")}, {3})


class Fingerprint(unittest.TestCase):
    """What the fingerprint sees, and what it doesn't."""

    def changed(self, module, name, value):
        before = {n: suites.fingerprint(n) for n in suites.SCORED}
        old = getattr(module, name)
        setattr(module, name, value)
        try:
            return {n for n in suites.SCORED if suites.fingerprint(n) != before[n]}
        finally:
            setattr(module, name, old)

    def test_a_constant_a_checker_reads_is_seen(self):
        self.assertEqual(self.changed(lj, "PARTS", lj.PARTS + 1), {"long"})

    def test_a_pattern_a_checker_reads_is_seen(self):
        self.assertEqual(self.changed(lj, "SUPERLATIVE", lj.re.compile("most")), {"long"})

    def test_a_shared_helper_is_seen_in_every_suite_that_reaches_it(self):
        def has_number(text, n):
            return str(n) in text
        self.assertEqual(self.changed(fx, "has_number", has_number), {"core", "long"})

    def test_a_job_s_message_is_seen(self):
        early = next(f for f in fx.FIXTURES if f.id == "long.early_detail")
        make = early.make

        def reworded(nonce):
            p = make(nonce)
            p.steps = [step.replace("land", "arrive") for step in p.steps]
            return p
        before = suites.fingerprint("long")
        early.make = reworded
        try:
            self.assertNotEqual(suites.fingerprint("long"), before)
        finally:
            early.make = make

    def test_how_a_job_is_run_and_its_trace_read_is_seen(self):
        self.assertEqual(self.changed(runner, "WAIT", runner.WAIT + 1), set(suites.SCORED))

        def read(calls, task):
            return []
        read.__module__ = tracing.__name__
        read.__qualname__ = "read"
        self.assertEqual(self.changed(tracing, "read", read), set(suites.SCORED))

    def test_code_reached_only_by_a_default_a_table_or_a_decorator_is_seen(self):
        early = next(f for f in fx.FIXTURES if f.id == "long.early_detail")
        check = early.check
        for name, swap, value in (("LIMIT", "LIMIT", 4), ("TABLE", "TABLED", 4),
                                  ("decorated", "_helper", _other)):
            with self.subTest(by=name):
                early.check = globals()[f"_check_{name.lower()}"]
                try:
                    before = suites.fingerprint("long")
                    old = globals()[swap]
                    globals()[swap] = value
                    try:
                        self.assertNotEqual(suites.fingerprint("long"), before)
                    finally:
                        globals()[swap] = old
                finally:
                    early.check = check

    def test_where_the_harness_is_is_not_a_change(self):
        here = os.path.dirname(os.path.abspath(suites.__file__))
        said = ("import sys; sys.path.insert(0, sys.argv[1]); from hatchling_bench import fixtures, suites; "
                "print(*(n + '=' + suites.fingerprint(n) for n in sorted(suites.SCORED)))")
        with tempfile.TemporaryDirectory() as folder:
            shutil.copytree(here, os.path.join(folder, "hatchling_bench"), ignore=shutil.ignore_patterns("__pycache__"))
            there = subprocess.run([sys.executable, "-B", "-c", said, folder], capture_output=True, text=True,
                                   check=True, timeout=60).stdout
        self.assertEqual(there.split(), [f"{n}={suites.fingerprint(n)}" for n in sorted(suites.SCORED)])

    def test_comments_and_docstrings_are_not_a_change(self):
        plain = "def f(x):\n    return x + 1\n"
        said = 'def f(x):\n    """Adds one."""\n    # one more\n    return x + 1  # so\n'
        self.assertEqual(suites._shape(ast.parse(plain)), suites._shape(ast.parse(said)))
        self.assertNotEqual(suites._shape(ast.parse(plain)), suites._shape(ast.parse(plain.replace("1", "2"))))


# Checkers of the harness's kind, reaching code only as the tests above say.
LIMIT = 3


def _helper(phases, p):
    return []


def _other(phases, p):
    return [("x", "y")]


TABLED = 3


def _tabled(phases, p):
    return [] if TABLED else [("x", "y")]


TABLE = {"a": _tabled}


def _deco(fn):
    @functools.wraps(fn)
    def wrapped(*args):
        return fn(*args)
    return wrapped


def _check_limit(phases, p, n=LIMIT):
    return []


def _check_table(phases, p):
    return TABLE["a"](phases, p)


@_deco
def _check_decorated(phases, p):
    return _helper(phases, p)


for _f in (_helper, _other, _tabled, _deco, _check_limit, _check_table, _check_decorated, _check_decorated.__wrapped__):
    _f.__module__ = "hatchling_bench.as_a_test"


def doc(entries, versions=None, model="m", date="2026-12-09T00:00:00Z"):
    d = results.new({"model": model, "provider_model_id": model, "server": "s", "endpoint": "", "context_window": None,
                     "thinking": "default", "fits_machine": None}, {"version": "hatchling-broker 0.11.0\ncommit x"},
                    None, 1, "models", "nobody")
    d["date"] = date
    if versions is not None:
        d["suites"] = versions
        d["fingerprints"] = {name: ((PINNED.get((name, v)) or ((),))[0] or ("not pinned",))[-1]
                             for name, v in versions.items()}
    d["fixtures"] = entries
    return d


def entry(fixture_id, passes, runs=1):
    f = next(f for f in fx.FIXTURES if f.id == fixture_id)
    outcomes = [{"pass": n < passes, "broken": [] if n < passes else [{"rule": "x", "why": "y"}], "seconds": 1,
                 "model_calls": 1, "tool_calls": 0, "calls_per_turn": [], "invalid_arguments": 0,
                 "out_of_steps": False} for n in range(runs)]
    return results.fixture_entry(f, outcomes)


class Recheck(unittest.TestCase):
    """A draft's saved runs judged again by corrected checkers, from their
    dump: the same verdict where the checker didn't change, the first one
    kept beside a changed one."""

    def dumped(self, fixture, variant, nonce):
        _, phases = twin.play(fixture, variant, nonce)
        # As `runner.dump` writes it: each call's arguments only as written.
        phases = [dict(ph, calls=[{k: c[k] for k in ("name", "raw", "status", "output", "turn")}
                                  for c in ph["calls"]]) for ph in phases]
        return {"fixture": fixture.id, "outcome": {"nonce": nonce}, "phases": phases}

    def made(self, fixture_id, said, suite=("memory", 1)):
        """A results doc of one right and one wrong run, scored as `said`."""
        fixture = fx.select(ids=[fixture_id])[0]
        rows = [self.dumped(fixture, "right", "a1b2c3"), self.dumped(fixture, "wrong", "d4e5f6")]
        d = doc([entry(fixture_id, 0, 2)], {suite[0]: suite[1]})
        for outcome, row, passed in zip(d["fixtures"][0]["outcomes"], rows, said):
            outcome["nonce"] = row["outcome"]["nonce"]
            outcome["pass"] = passed
            outcome["broken"] = [] if passed else [{"rule": "x", "why": "the first checker's"}]
        d["fixtures"][0]["passes"] = sum(said)
        # Made by the checkers before they were corrected.
        d["fingerprints"] = {suite[0]: "the draft's"}
        return results.check(d), rows

    def test_a_run_graded_by_tests_is_not_judged_again_from_a_dump(self):
        # Its dump keeps the project's files by size and hash alone.
        d, rows = self.made("coding.last_page", (True, False), ("coding", 0))
        with self.assertRaisesRegex(results.ResultsError, "Coding run isn't judged again"):
            results.recheck(d, rows, "abc123")
        d, rows = self.made("proving.can_fail", (True, False), ("proving", 0))
        with self.assertRaisesRegex(results.ResultsError, "Proving run isn't judged again"):
            results.recheck(d, rows, "abc123")
        # This one is judged by its answer alone, which a dump keeps.
        d, rows = self.made("proving.all_clear", (False, False), ("proving", 0))
        self.assertEqual(results.recheck(d, rows, "abc123")["fixtures"][0]["passes"], 1)

    def test_a_right_run_failed_first_passes_and_keeps_its_first_verdict(self):
        d, rows = self.made("memory.over_the_document", (False, False))
        again = results.recheck(d, rows, "abc123")
        right, wrong = again["fixtures"][0]["outcomes"]
        self.assertTrue(right["pass"])
        self.assertEqual(right["first_broken"], [{"rule": "x", "why": "the first checker's"}])
        self.assertEqual({b["rule"] for b in wrong["broken"]}, {"follows_owner", "flags_conflict"})
        self.assertEqual(again["fixtures"][0]["passes"], 1)
        self.assertEqual(again["rechecked"]["first_passes"], {"memory.over_the_document": 0})
        self.assertEqual(again["rechecked"]["harness_commit"], "abc123")
        self.assertEqual(again["fingerprints"], {"memory": suites.fingerprint("memory")})
        # The doc it was given is as it was.
        self.assertFalse(d["fixtures"][0]["outcomes"][0]["pass"])

    def test_calls_are_read_from_what_the_model_wrote(self):
        # The corrected job's checker reads `supersedes` from the arguments.
        d, rows = self.made("memory.corrected", (True, False))
        again = results.recheck(d, rows, "abc123")
        right, wrong = again["fixtures"][0]["outcomes"]
        self.assertTrue(right["pass"], right["broken"])
        self.assertIn("replaced", {b["rule"] for b in wrong["broken"]})

    def test_rechecked_twice_the_first_verdict_is_the_first(self):
        d, rows = self.made("memory.over_the_document", (False, False))
        twice = results.recheck(results.recheck(d, rows, "a"), rows, "b")
        self.assertEqual(twice["fixtures"][0]["outcomes"][0]["first_broken"],
                         [{"rule": "x", "why": "the first checker's"}])

    def test_a_run_not_in_the_dump_is_refused(self):
        d, rows = self.made("memory.over_the_document", (True, False))
        with self.assertRaises(results.ResultsError):
            results.recheck(d, rows[:1], "abc123")


class Scores(unittest.TestCase):
    def test_a_drafts_score_says_no_count_of_jobs_it_hasnt(self):
        d = doc([entry("memory.after_restart", 2, 3)], {"memory": 0})
        results.check(d)
        self.assertIn("Memory v0: 2/3.", results.table(d))
        self.assertNotIn("None", results.table(d))

    def test_a_result_names_each_jobs_scored_suite_and_version(self):
        d = doc([entry("conformance.run", 1), entry("long.early_detail", 2, 3)], {"core": 1, "long": 1})
        results.check(d)
        self.assertEqual([e["scored"] for e in d["fixtures"]], ["core", "long"])
        self.assertEqual(suites.scores(d), {"Core v1": (1, 1, 1, 15), "Long v1": (2, 3, 1, 7)})
        self.assertIn("Core v1: 1/1 (1 of its 15 jobs); Long v1: 2/3 (1 of its 7 jobs).", results.table(d))

    def test_a_job_of_a_suite_the_file_doesn_t_name_is_refused(self):
        with self.assertRaises(results.ResultsError):
            results.check(doc([entry("long.early_detail", 1)], {"core": 1}))
        with self.assertRaises(results.ResultsError):
            results.check(doc([entry("conformance.run", 1)], {"core": "1"}))
        misfiled = doc([entry("conformance.run", 1)], {"core": 1, "long": 1})
        misfiled["fixtures"][0]["scored"] = "long"
        with self.assertRaises(results.ResultsError):
            results.check(misfiled)
        unknown = doc([entry("conformance.run", 1)], {"core": 1})
        unknown["fixtures"][0]["suite"] = "nobody's"
        with self.assertRaises(results.ResultsError):
            results.check(unknown)
        del unknown["suites"], unknown["fingerprints"], unknown["fixtures"][0]["scored"]
        with self.assertRaises(results.ResultsError):
            results.check(unknown)

    def test_a_file_whose_fingerprint_isnt_its_versions_pin_is_scored_apart(self):
        changed = doc([entry("conformance.run", 1)], {"core": 1})
        changed["fingerprints"]["core"] = "deadbeef"
        results.check(changed)
        self.assertEqual(suites.scores(changed), {"Core, not as pinned": (1, 1, 1, None)})
        unprinted = doc([entry("conformance.run", 1)], {"core": 1})
        del unprinted["fingerprints"]
        self.assertEqual(list(suites.scores(unprinted)), ["Core, not as pinned"])
        self.assertIn("### Core, not as pinned", suites.history([changed]))
        self.assertIn("| 1/1 | 1 |", suites.history([changed]))

    def test_a_file_from_before_versions_is_v0_unless_its_harness_ran_a_pinned_one(self):
        old = doc([entry("conformance.run", 1), entry("long.early_detail", 1)])
        for e in old["fixtures"]:
            del e["scored"]
        results.check(old)
        # Core ran 15 jobs before it was pinned; Long was pinned as it was first published.
        self.assertEqual(suites.scores(old), {"Core v0": (1, 1, 1, 15), "Long v0": (1, 1, 1, None)})
        old["harness_commit"] = "cfd8dd9ed988d5dcfb06ffa9bf32f53dc0192378"
        self.assertEqual(suites.scores(old), {"Core v1": (1, 1, 1, 15), "Long v0": (1, 1, 1, None)})
        old["harness_commit"] = "c2c1a69cbce903e9954d007704f808195915efa7"
        self.assertEqual(suites.scores(old), {"Core v1": (1, 1, 1, 15), "Long v1": (1, 1, 1, 7)})

    def test_the_harness_commits_named_as_pinned_ran_the_pinned_jobs(self):
        # Checked when BEFORE was written: each commit's own harness gave
        # the pinned fingerprints. Here, that each names a pinned version.
        for commit, versions in suites.BEFORE.items():
            for name, version in versions.items():
                self.assertIn((name, version), PINNED, commit)

    def test_a_refactor_adds_a_fingerprint_and_older_results_stay_their_version(self):
        made_before = doc([entry("conformance.run", 1)], {"core": 1})
        made_after = doc([entry("conformance.run", 1)], {"core": 1})
        made_after["fingerprints"]["core"] = "after-a-refactor"
        old = suites.PINS
        suites.PINS = dict(old)
        suites.PINS[("core", 1)] = (old[("core", 1)][0] + ("after-a-refactor",), 15)
        try:
            self.assertEqual(list(suites.scores(made_before)), ["Core v1"])
            self.assertEqual(list(suites.scores(made_after)), ["Core v1"])
        finally:
            suites.PINS = old
        self.assertEqual(list(suites.scores(made_after)), ["Core, not as pinned"])

    def test_a_new_versions_draft_is_scored_as_it_and_said_so(self):
        # Memory v2 is drafted (#1158): its runs are its own, never "not as
        # pinned", and v1's file is still v1.
        self.assertEqual(suites.drafts(["memory"]), ["memory"])
        self.assertEqual(suites.unpinned(["memory"]), [])
        draft = doc([entry("memory.after_restart", 1)], {"memory": 2})
        draft["fingerprints"]["memory"] = suites.fingerprint("memory")
        self.assertEqual(suites.kept_versions(draft), {"memory": 2})
        v1 = doc([entry("memory.after_restart", 1)], {"memory": 1})
        v1["fingerprints"]["memory"] = PINNED[("memory", 1)][0][0]
        self.assertEqual(suites.kept_versions(v1), {"memory": 1})
        v1["fingerprints"]["memory"] = suites.fingerprint("memory")
        self.assertEqual(suites.kept_versions(v1), {"memory": None}, "v1 with v2's jobs isn't v1")
        self.assertFalse(suites.draft("memory", 1))
        self.assertTrue(suites.draft("recall", 0))
        # Its score says it's a draft's; v1's doesn't.
        self.assertEqual(list(suites.scores(draft)), ["Memory v2 (draft)"])
        v1["fingerprints"]["memory"] = PINNED[("memory", 1)][0][0]
        self.assertEqual(list(suites.scores(v1)), ["Memory v1"])

    def test_a_draft_is_v0_scored_apart_and_never_pinned(self):
        old = dict(suites.SCORED)
        suites.SCORED["core"] = (0,) + suites.SCORED["core"][1:]
        try:
            self.assertEqual(suites.drafts(suites.SCORED), ["coding", "core", "memory", "proving", "recall"])
            self.assertNotIn("core", suites.unpinned(suites.SCORED))
            draft = doc([entry("conformance.run", 1)], {"core": 0})
            draft["fingerprints"]["core"] = suites.fingerprint("core")
            results.check(draft)
            self.assertEqual(suites.scores(draft), {"Core v0": (1, 1, 1, 15)})
        finally:
            suites.SCORED.clear()
            suites.SCORED.update(old)
        self.assertEqual(suites.drafts(suites.SCORED), ["coding", "memory", "proving", "recall"])

    def test_scores_over_time_share_a_table_only_within_a_version(self):
        first = doc([entry("conformance.run", 1)], {"core": 1}, model="a", date="2026-12-01T00:00:00Z")
        later = doc([entry("conformance.run", 0)], {"core": 2}, model="b", date="2026-12-05T00:00:00Z")
        long = doc([entry("long.early_detail", 3, 3)], {"long": 1}, model="c", date="2026-12-03T00:00:00Z")
        tenth = doc([entry("conformance.run", 1)], {"core": 10}, model="d")
        selftest = doc([entry("conformance.run", 1)], {"core": 1}, model="stand-in")
        selftest["mode"] = "selftest"
        text = suites.history([later, long, first, tenth, selftest])
        self.assertEqual([line for line in text.splitlines() if line.startswith("###")],
                         ["### Core, not as pinned", "### Core v1", "### Long v1"])
        self.assertNotIn("stand-in", text)
        core_v1 = text.split("### Core v1")[1].split("### Long")[0]
        self.assertIn("| 2026-12-01 | a | 0.11.0 (x) | 1/1 | 1 of 15 (partial) |", core_v1)
        self.assertNotIn("| b |", core_v1)
        self.assertIn("| 2026-12-03 | c | 0.11.0 (x) | 3/3 | 1 of 7 (partial) |", text)
        with_pins = dict(PINNED)
        with_pins[("core", 2)] = (PINNED[("core", 1)][0], 16)
        with_pins[("core", 10)] = (PINNED[("core", 1)][0], 17)
        later["fingerprints"]["core"] = tenth["fingerprints"]["core"] = PINNED[("core", 1)][0][-1]
        old, suites.PINS = suites.PINS, with_pins
        try:
            text = suites.history([later, first, tenth])
        finally:
            suites.PINS = old
        self.assertEqual([line for line in text.splitlines() if line.startswith("###")],
                         ["### Core v1", "### Core v2", "### Core v10"])
        self.assertIn("| b | 0.11.0 (x) | 0/1 | 1 of 16 (partial) |", text)
        self.assertIn("| a | 0.11.0 (x) | 1/1 | 1 of 15 (partial) |", text)


if __name__ == "__main__":
    unittest.main()
