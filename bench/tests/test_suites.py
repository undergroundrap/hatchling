"""The scored suites: each published version stays as it was scored, every
job is in one, and results name the versions they ran so scores compare
only within one.

    python3 -m unittest discover -s bench/tests -v
"""
import ast
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import longjobs as lj  # noqa: E402
from hatchling_bench import results, suites  # noqa: E402

# Each published version's fingerprint, as its scores were made. A change
# that fails here is a change to what a published suite asks or how it
# checks: make it a new version (bump it in `suites.SCORED`, pin the new
# fingerprint beside the old one's scores), never an edit of this one. A
# change shown to alter no job (a refactor: the same messages, the same
# verdict on every answer) may update the pin, saying so in its pull
# request.
PINNED = {
    ("core", 1): "f9bd9d9ff1eb0da7cdc43445d76e1d1210390b79407aaefc8870e7821e6ca773",
    ("long", 1): "08c5926b3eba0d5e6af2dea90999c4f12c5ed393cb21bb696da5dac9483a1046",
}

FROZEN = ("{label} changed: its jobs or how they're checked aren't as its published scores were made. "
          "A published suite is frozen: make this {next}, scored apart, or, if it changes no job, update the "
          "pin in test_suites.py and say why in the pull request.")


class Frozen(unittest.TestCase):
    def test_each_published_version_is_as_it_was_scored(self):
        for name, (version, _) in suites.SCORED.items():
            with self.subTest(suite=name):
                pinned = PINNED.get((name, version))
                self.assertIsNotNone(pinned, f"{suites.label(name)} has no pinned fingerprint")
                self.assertEqual(suites.fingerprint(name), pinned,
                                 FROZEN.format(label=suites.label(name), next=suites.label(name, version + 1)))

    def test_every_job_is_in_one_scored_suite(self):
        for f in fx.FIXTURES:
            held = [name for name, (_, parts) in suites.SCORED.items() if f.suite in parts]
            self.assertEqual(len(held), 1, f.id)
        self.assertEqual(suites.SCORED["core"][1], fx.CORE, "Core is what a plain run takes")
        self.assertEqual(len(suites.jobs("core")), 15)
        self.assertEqual(len(suites.jobs("long")), 7)
        self.assertEqual(suites.versions(fx.select()), {"core": 1})
        self.assertEqual(suites.versions(fx.select(every=True)), {"core": 1, "long": 1})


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

    def test_comments_and_docstrings_are_not_a_change(self):
        plain = "def f(x):\n    return x + 1\n"
        said = 'def f(x):\n    """Adds one."""\n    # one more\n    return x + 1  # so\n'
        self.assertEqual(suites._shape(ast.parse(plain)), suites._shape(ast.parse(said)))
        self.assertNotEqual(suites._shape(ast.parse(plain)), suites._shape(ast.parse(plain.replace("1", "2"))))


def doc(entries, versions=None, model="m", date="2026-12-09T00:00:00Z"):
    d = results.new({"model": model, "provider_model_id": model, "server": "s", "endpoint": "", "context_window": None,
                     "thinking": "default", "fits_machine": None}, {"version": "hatchling-broker 0.11.0\ncommit x"},
                    None, 1, "models", "nobody")
    d["date"] = date
    if versions is not None:
        d["suites"] = versions
    d["fixtures"] = entries
    return d


def entry(fixture_id, passes, runs=1):
    f = next(f for f in fx.FIXTURES if f.id == fixture_id)
    outcomes = [{"pass": n < passes, "broken": [] if n < passes else [{"rule": "x", "why": "y"}], "seconds": 1,
                 "model_calls": 1, "tool_calls": 0, "calls_per_turn": [], "invalid_arguments": 0,
                 "out_of_steps": False} for n in range(runs)]
    return results.fixture_entry(f, outcomes)


class Scores(unittest.TestCase):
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

    def test_a_file_from_before_versions_is_v0_unless_its_harness_ran_a_pinned_one(self):
        old = doc([entry("conformance.run", 1), entry("long.early_detail", 1)])
        for e in old["fixtures"]:
            del e["scored"]
        results.check(old)
        self.assertEqual(suites.scores(old), {"Core v0": (1, 1, 1, 15), "Long v0": (1, 1, 1, 7)})
        old["harness_commit"] = "cfd8dd9ed988d5dcfb06ffa9bf32f53dc0192378"
        self.assertEqual(suites.scores(old), {"Core v1": (1, 1, 1, 15), "Long v0": (1, 1, 1, 7)})
        old["harness_commit"] = "c2c1a69cbce903e9954d007704f808195915efa7"
        self.assertEqual(suites.scores(old), {"Core v1": (1, 1, 1, 15), "Long v1": (1, 1, 1, 7)})

    def test_the_harness_commits_named_as_pinned_ran_the_pinned_jobs(self):
        # Checked when BEFORE was written: each commit's own harness gave
        # the pinned fingerprints. Here, that each names a pinned version.
        for commit, versions in suites.BEFORE.items():
            for name, version in versions.items():
                self.assertIn((name, version), PINNED, commit)

    def test_scores_over_time_share_a_table_only_within_a_version(self):
        first = doc([entry("conformance.run", 1)], {"core": 1}, model="a", date="2026-12-01T00:00:00Z")
        later = doc([entry("conformance.run", 0)], {"core": 2}, model="b", date="2026-12-05T00:00:00Z")
        long = doc([entry("long.early_detail", 3, 3)], {"long": 1}, model="c", date="2026-12-03T00:00:00Z")
        text = suites.history([later, long, first])
        self.assertEqual([line for line in text.splitlines() if line.startswith("###")],
                         ["### Core v1", "### Core v2", "### Long v1"])
        core_v1 = text.split("### Core v2")[0]
        self.assertIn("| 2026-12-01 | a | 0.11.0 (x) | 1/1 | 1 of 15 (partial) |", core_v1)
        self.assertNotIn("| b |", core_v1)
        self.assertIn("| 2026-12-03 | c | 0.11.0 (x) | 3/3 | 1 of 7 (partial) |", text)


if __name__ == "__main__":
    unittest.main()
