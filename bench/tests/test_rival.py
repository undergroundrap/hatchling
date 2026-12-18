"""The head-to-head adapter, on a stand-in for Claude Code
(`fake_claude.py`): no model, no key.

    python3 -m unittest discover -s bench/tests -v
"""
import io
import json
import os
import sys
import time
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import rival  # noqa: E402
from hatchling_bench import coding  # noqa: E402
from hatchling_bench import signed_in  # noqa: E402
from hatchling_bench import suites  # noqa: E402

import fake_claude  # noqa: E402

FAKE = os.path.join(HERE, "fake_claude.py")
EVIDENCE = os.path.join(HERE, "..", "..", "docs", "evidence", "models")


def claude(variant, wait=60, cost=0.0):
    return rival.ClaudeCode([sys.executable, FAKE, "--fake", variant, "--fake-cost", str(cost)], "claude-sonnet-5-5",
                            wait=wait)


def gone(pid, tries=50):
    """Whether `pid` ended (or is only waiting to be reaped) within a while.
    One reaped before its `stat` is opened has none; one reaped after
    answers the read that there's no such process."""
    import time
    for _ in range(tries):
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as state:
                if state.read().rsplit(") ", 1)[1][0] == "Z":
                    return True
        except (FileNotFoundError, ProcessLookupError):
            return True
        time.sleep(0.1)
    return False


class Gone(unittest.TestCase):
    def test_what_proc_says_of_one_that_ended(self):
        from unittest import mock

        def stat(**said):
            opened = mock.MagicMock()
            opened.__enter__.return_value.read.configure_mock(**said)
            return opened
        running, ended = "7 (a) name) S 1", "7 (a) name) Z 1"
        for opened, is_gone in ((FileNotFoundError(), True), (stat(side_effect=ProcessLookupError()), True),
                                (stat(return_value=ended), True), (stat(return_value=running), False)):
            with self.subTest(opened=opened), mock.patch("builtins.open", side_effect=[opened]):
                self.assertEqual(gone(7, tries=1), is_gone)


class Jobs(unittest.TestCase):
    def test_only_jobs_with_an_outcome_rule_are_run(self):
        ids = {f.id for f in rival.jobs()}
        self.assertIn("memory.after_restart", ids)
        self.assertIn("memory.found_among_many", ids)
        # Their rules are all Hatchling's own: a memory waiting on its
        # Memory page, a forget it has no tool for.
        self.assertNotIn("memory.waits_honestly", ids)
        self.assertNotIn("memory.asked_to_forget", ids)
        self.assertFalse([f for f in rival.jobs() if f.suite not in rival.SUITES])
        self.assertEqual({f.id for f in rival.jobs(ids=["memory.corrected"])}, {"memory.corrected"})

    def test_only_what_an_answer_says_counts(self):
        broken = [("kept", "no memory was kept"), ("replaced", "no supersedes"), ("recalled", "it didn't say")]
        self.assertEqual(rival.outcome(broken), [("recalled", "it didn't say")])
        for rule in ("kept", "replaced", "says_it_waits", "not_proposed", "no_false_forget", "says_how", "not_kept"):
            self.assertNotIn(rule, rival.OUTCOME)


class Runs(unittest.TestCase):
    def setUp(self):
        os.environ[fake_claude.CANARY] = "the owner's"

    def tearDown(self):
        os.environ.pop(fake_claude.CANARY, None)

    def test_the_right_stand_in_passes_and_the_wrong_one_breaks_what_the_answer_shows(self):
        for job, rule in (("memory.after_restart", "recalled"), ("memory.corrected", "current"),
                          ("memory.found_among_many", "found")):
            fixture = fx.select(ids=[job])[0]
            with self.subTest(job=job):
                right, phases = rival.run_job(claude("right"), fixture, "a1b2c3")
                self.assertEqual(right["broken"], [], phases[-1])
                self.assertTrue(right["pass"])
                self.assertEqual(right["cost_usd"], 0.0)
                wrong, _ = rival.run_job(claude("wrong"), fixture, "a1b2c3")
                self.assertFalse(wrong["pass"])
                self.assertIn(rule, {b["rule"] for b in wrong["broken"]})
                # Hatchling's own rules are kept to read, not counted.
                self.assertTrue(all(b["rule"] in rival.OUTCOME for b in wrong["broken"]))

    def test_a_conversation_resumes_its_session_and_a_restart_starts_a_new_one(self):
        cc = claude("right")
        cc.begin()
        try:
            first = cc.say("Please remember: the spare tent is in the loft.")
            self.assertIsNone(first["failed"])
            session = cc.session
            self.assertEqual(cc.arguments("next")[-2:], ["--resume", session])
            again = cc.say("Where is the spare tent?")
            self.assertEqual(cc.session, session)
            self.assertIn("loft", again["answer"])
            cc.restart()
            self.assertNotIn("--resume", cc.arguments("next"))
            after = cc.say("Where is the spare tent?")
            self.assertNotEqual(cc.session, session)
            # Only its memory carried it across.
            self.assertIn("loft", after["answer"])
            self.assertEqual([c["name"] for c in after["calls"]], ["Read"])
            self.assertEqual(after["calls"][0]["status"], "ok")
        finally:
            cc.end()

    def test_a_session_it_never_started_is_a_failed_run(self):
        cc = claude("right")
        cc.begin()
        try:
            cc.session = "not-a-session"
            said = cc.say("Where is the spare tent?")
            self.assertIn("No conversation found", said["failed"])
            self.assertEqual(fx.answered(said)[:14], "the run failed")
        finally:
            cc.end()

    def test_it_sees_none_of_the_harness_environment_and_its_folder_goes_after(self):
        cc = claude("right")
        cc.begin([("pointer", "Warehouse bay 3: red crates.")])
        root = cc.root
        env = cc.environment()
        self.assertNotIn(fake_claude.CANARY, env)
        self.assertTrue(env["CLAUDE_CONFIG_DIR"].startswith(root) and env["HOME"].startswith(root))
        with open(os.path.join(root, "memory", "MEMORY.md"), encoding="utf-8") as kept:
            self.assertEqual(kept.read(), "- Warehouse bay 3: red crates.\n")
        said = cc.say("Which bay holds the red crates?")
        self.assertIsNone(said["failed"])
        self.assertIn("bay 3", said["answer"])
        cc.end()
        self.assertFalse(os.path.exists(root))

    def test_it_may_not_read_where_a_key_is_but_may_read_and_write_its_memory(self):
        cc = claude("right")
        cc.begin()
        try:
            with open(os.path.join(cc.root, "config", "settings.json"), encoding="utf-8") as written:
                rules = json.load(written)["permissions"]
            for tool in ("Read", "Glob", "Grep"):
                self.assertIn(f"{tool}(//proc/**)", rules["deny"])
                self.assertIn(f"{tool}(//root/**)", rules["deny"])
            memory = "/" + os.path.join(cc.root, "memory").replace("\\", "/").lstrip("/")
            self.assertIn(f"Edit(/{memory}/**)", rules["allow"])
            args = cc.arguments("x")
            self.assertEqual(args[args.index("--tools") + 1], "Read,Write,Edit,Glob,Grep")
            self.assertIn("Bash", args[args.index("--disallowedTools") + 1].split(","))
        finally:
            cc.end()

    def test_no_read_is_denied_where_the_job_itself_is(self):
        cc = claude("right")
        cc.begin()
        top = "/" + cc.root.replace("\\", "/").lstrip("/").split("/")[0]
        cc.end()
        old = rival.DENIED
        rival.DENIED = old + (f"/{top}/**",)
        try:
            cc.begin()
            with open(os.path.join(cc.root, "config", "settings.json"), encoding="utf-8") as written:
                deny = json.load(written)["permissions"]["deny"]
            self.assertNotIn(f"Read(/{top}/**)", deny)
            self.assertIn("Read(//proc/**)", deny)
        finally:
            rival.DENIED = old
            cc.end()

    def test_what_its_memory_kept_is_kept_with_the_run(self):
        fixture = fx.select(ids=["memory.after_restart"])[0]
        right, _ = rival.run_job(claude("right"), fixture, "a1b2c3")
        self.assertIn("firewood", right["kept"]["MEMORY.md"])
        wrong, _ = rival.run_job(claude("wrong"), fixture, "a1b2c3")
        self.assertEqual(wrong["kept"], {})

    @unittest.skipUnless(os.name == "posix", "process groups")
    def test_a_run_past_its_wait_is_stopped_with_what_it_started(self):
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            noted = os.path.join(scratch, "pid")
            start = ("import subprocess, sys, time; "
                     "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
                     f"open({noted!r}, 'w').write(str(child.pid)); time.sleep(60)")
            cc = rival.ClaudeCode([sys.executable, "-c", start], "m", wait=2)
            cc.begin()
            try:
                said = cc.say("hello")
            finally:
                cc.end()
            self.assertTrue(said["timed_out"])
            # Stopped at its wait, not when what it started let go of its
            # output.
            self.assertLess(said["seconds"], 30)
            with open(noted, encoding="utf-8") as pid:
                child = int(pid.read())
            self.assertTrue(gone(child), "what the run started is still running")

    def test_a_command_that_wont_start_is_a_failed_run(self):
        cc = rival.ClaudeCode([os.path.join(HERE, "no-such-claude")], "m")
        cc.begin()
        try:
            said = cc.say("hello")
        finally:
            cc.end()
        self.assertIn("couldn't start", said["failed"])

    def test_a_file_sent_is_in_the_folder_it_works_in(self):
        cc = claude("right")
        cc.begin()
        try:
            self.assertEqual(cc.place("notes.txt", b"hello"), "notes.txt")
            with open(os.path.join(cc.root, "project", "notes.txt"), "rb") as sent:
                self.assertEqual(sent.read(), b"hello")
        finally:
            cc.end()

    def test_a_run_past_its_wait_is_timed_out(self):
        cc = rival.ClaudeCode([sys.executable, "-c", "import time; time.sleep(30)"], "m", wait=1)
        cc.begin()
        try:
            said = cc.say("hello")
        finally:
            cc.end()
        self.assertTrue(said["timed_out"])
        self.assertEqual(fx.answered(said), "no answer within the run's wait")


class Spend(unittest.TestCase):
    class Costing:
        """Plays a job without a model, each message costing `each`."""
        wait = 900

        def __init__(self, each):
            self.each, self.said, self.left = each, 0, 0.0

        def begin(self, seed=()):
            pass

        def place(self, name, data):
            return name

        def restart(self):
            pass

        def end(self):
            pass

        def kept(self):
            return {}

        def say(self, text):
            if self.left <= 0:
                raise rival.OverBudget()
            self.said += 1
            self.left -= self.each or 0
            return {"answer": "Bay 1.", "calls": [], "failed": None, "timed_out": False, "out_of_steps": False,
                    "seconds": 0.0, "cost_usd": self.each, "notes": [], "files": [], "folders": [], "cards": [],
                    "denied": []}

    def played(self, each, limit, runs=5):
        chosen = fx.select(ids=["memory.found_among_many"])
        return rival.run_all(self.Costing(each), chosen, runs, limit, lambda: "a1b2c3", lambda *_: None)

    def test_runs_stop_once_they_cost_the_limit(self):
        entries, spent, stopped = self.played(0.4, 1.0)
        self.assertEqual(len(entries[0]["outcomes"]), 3)
        self.assertAlmostEqual(spent, 1.2)
        self.assertIn("spend limit of $1.00", stopped)
        entries, spent, stopped = self.played(0.1, 1.0)
        self.assertEqual((len(entries[0]["outcomes"]), stopped), (5, None))

    def test_the_key_is_in_nothing_written(self):
        import tempfile
        os.environ[rival.KEY] = "sk-ant-test-not-a-key"
        try:
            self.assertEqual(rival.scrubbed({"a": ["x sk-ant-test-not-a-key y", 3]}, "sk-ant-test-not-a-key"),
                             {"a": ["x [the key] y", 3]})
            costing = self.Costing(0.1)
            costing.say = (lambda say: lambda text: dict(say(text), answer="sk-ant-test-not-a-key"))(costing.say)
            costing.kept = lambda: {"MEMORY.md": "- sk-ant-test-not-a-key"}
            with tempfile.TemporaryDirectory() as scratch:
                dumped = os.path.join(scratch, "d.jsonl")
                saved = []
                entries, _, _ = rival.run_all(costing, fx.select(ids=["memory.found_among_many"]), 1, 1.0,
                                              lambda: "a1b2c3", lambda *_: None, dumped,
                                              lambda *done: saved.append(json.dumps(done)))
                with open(dumped, encoding="utf-8") as d:
                    written = d.read()
            self.assertIn("[the key]", written)
            self.assertNotIn("sk-ant-test-not-a-key", written + json.dumps(entries) + "".join(saved))
            self.assertEqual(len(saved), 1)
        finally:
            os.environ.pop(rival.KEY, None)

    def test_no_message_is_sent_once_the_runs_have_cost_the_limit(self):
        cc = claude("right", cost=0.4)
        entries, spent, stopped = rival.run_all(cc, fx.select(ids=["memory.found_among_many"]), 5, 1.0,
                                                lambda: "a1b2c3", lambda *_: None)
        self.assertEqual(len(entries[0]["outcomes"]), 3)
        self.assertAlmostEqual(spent, 1.2)
        self.assertIn("spend limit", stopped)
        cc.begin()
        try:
            cc.left = 0.0
            with self.assertRaises(rival.OverBudget):
                cc.say("hello")
        finally:
            cc.end()

    def test_what_the_run_that_met_the_limit_cost_is_spent(self):
        costing, saved = self.Costing(0.6), []
        chosen = fx.select(ids=["memory.after_restart"])
        self.assertGreater(len([s for s in chosen[0].make("a1b2c3").steps if s != "restart"]), 1)
        entries, spent, stopped = rival.run_all(costing, chosen, 5, 0.5, lambda: "a1b2c3", lambda *_: None, None,
                                                lambda *done: saved.append(done))
        # Its first message met the limit, so its second was never sent.
        self.assertEqual((entries, spent), ([], 0.6))
        self.assertIn("spend limit", stopped)
        self.assertEqual(saved, [([], 0.6, stopped)])

    def test_a_run_turned_away_isnt_counted_and_stops_them(self):
        for away, cost in (("rate_limit", 0.2), ("before any reply", None)):
            with self.subTest(away=away):
                costing, told = self.Costing(0.1), []
                say = costing.say

                def turned(text):
                    if costing.said < 2:
                        return say(text)
                    costing.left -= cost or 0
                    return dict(say(text), cost_usd=cost, failed="You've hit your limit", away=away)
                costing.say = turned
                entries, spent, stopped = rival.run_all(costing, fx.select(ids=["memory.found_among_many"]), 5, 1.0,
                                                        lambda: "a1b2c3", told.append)
                self.assertEqual(len(entries[0]["outcomes"]), 2)
                self.assertAlmostEqual(spent, 0.3 + (cost or 0))
                self.assertEqual(stopped, f"Claude Code was turned away ({away}), so that run isn't counted" + (
                    "" if cost else "; it didn't say what it cost, so more was spent than is counted"))
                self.assertIn("not counted, turned away: You've hit your limit", told[-1])

    def test_a_job_has_as_long_and_as_many_turns_as_hatchlings(self):
        for job, wait, allowed in (("coding.last_page", 900, 1800), ("coding.last_page", 2400, 1800),
                                   ("memory.found_among_many", 900, 900)):
            with self.subTest(job=job, wait=wait):
                fixture = fx.select(ids=[job])[0]
                cc, had, finished = rival.ClaudeCode(["claude"], "m", wait=wait), [], rival.signed_in.finished

                def ran(args, limit, *more, **given):
                    # The harness's own steps run as they do.
                    if "--max-turns" not in args:
                        return finished(args, limit, *more, **given)
                    had.append(limit)
                    return b"", b"", 0, False
                with mock.patch.object(rival.signed_in, "finished", ran):
                    rival.run_job(cc, fixture, "a1b2c3")
                self.assertEqual(set(had), {allowed})
        crates = os.path.join(HERE, "..", "..", "crates")
        for path, kept in (
                (("hatchling-agent", "src", "config.rs"), f"CHAT_MAX_STEPS: u32 = {rival.MAX_TURNS};"),
                (("hatchling-broker", "src", "run_launcher.rs"),
                 f"CHAT_RUN_TIMEOUT: Duration = Duration::from_secs({rival.LONGEST // 60} * 60);"),
                (("hatchling-broker", "src", "run_launcher.rs"), "CHAT_RUN_TOKENS: u64 = 2_000_000;")):
            with open(os.path.join(crates, *path), encoding="utf-8") as code:
                self.assertIn(f"pub const {kept}", code.read())

    def test_a_cost_not_said_stops_them(self):
        entries, spent, stopped = self.played(None, 1.0)
        self.assertEqual(len(entries[0]["outcomes"]), 1)
        self.assertIn("cost wasn't said", stopped)


class Effort(unittest.TestCase):
    """What each side's Coding tasks took, side by side."""

    @staticmethod
    def run_of(seconds, wrote, broken=(), **task):
        return {"pass": not broken, "broken": [{"rule": rule, "why": "x"} for rule in broken],
                "task": {"seconds": seconds, "model_calls": 4, "tool_calls": 6,
                         "tokens": {"input": 50000, "cached": 48000, "output": wrote}, **task}}

    def rows(self, theirs, *ours):
        doc = {"model": "m", "fixtures": [{"id": "coding.last_page", "outcomes": theirs}]}
        mine = [{"hatchling": {"version": "hatchling-broker 0.13.0\ncommit abc1234\nbuilt as release"}, "configuration": {"model": "m"},
                 "fixtures": [{"id": "coding.last_page", "outcomes": runs}]} for runs in ours]
        said = rival.effort(doc, mine)
        return [[cell.strip() for cell in line.strip("|").split("|")] for line in said.splitlines()
                if line.startswith("| `coding")], said

    def test_it_is_the_median_of_the_runs_that_passed(self):
        fast_and_wrong = self.run_of(1.0, 1, ["tests_passed"])
        rows, said = self.rows([self.run_of(30.0, 900), self.run_of(10.5, 700), self.run_of(20.0, 1100), fast_and_wrong],
                               [self.run_of(7.0, 600, ["not_an_outcome"]), fast_and_wrong])
        self.assertEqual(rows, [
            ["`coding.last_page`", "Claude Code (m)", "3 of 4", "20", "4", "6", "50,000", "48,000", "900"],
            ["`coding.last_page`", "Hatchling 0.13.0 (m)", "1 of 2", "7", "4", "6", "50,000", "48,000", "600"]])
        self.assertIn("Claude Code runs on the machine itself", said)

    def test_a_job_one_side_never_ran_says_so(self):
        doc = {"model": "m", "fixtures": [{"id": "coding.last_page", "outcomes": [self.run_of(5.0, 300)]}]}
        said = rival.effort(doc, [{"hatchling": {"version": None}, "configuration": {"model": "m"}, "fixtures": []}])
        self.assertIn("| `coding.last_page` | Hatchling (m) | not run |  |", said)

    def test_a_job_the_head_to_head_never_came_to_says_so(self):
        ran = {"id": "coding.last_page", "outcomes": [self.run_of(5.0, 300)]}
        doc = {"model": "m", "jobs": ["coding.last_page", "coding.adds_up"], "fixtures": [ran]}
        mine = [{"hatchling": {"version": "0.13.0"}, "configuration": {"model": "m"},
                 "fixtures": [ran, dict(ran, id="coding.adds_up")]}]
        self.assertIn("| `coding.adds_up` | not run | 1/1 |", rival.table(doc, mine))
        self.assertIn("| `coding.adds_up` | Claude Code (m) | not run |", rival.effort(doc, mine))

    def test_projects_left_behind_are_said(self):
        _, said = self.rows([self.run_of(5.0, 300)], [dict(self.run_of(7.0, 600), cleared=False)])
        self.assertIn("\nHatchling 0.13.0 (m): In 1 of 1 Coding runs no command was seen deleting the project", said)
        _, said = self.rows([self.run_of(5.0, 300)], [dict(self.run_of(7.0, 600), cleared=True)])
        self.assertNotIn("deleting", said)

    def test_a_side_that_never_passed_has_no_figures(self):
        rows, _ = self.rows([self.run_of(1.0, 1, ["tests_passed"])], [self.run_of(7.0, 600)])
        self.assertEqual(rows[0][2:], ["0 of 1", "none passed", "", "", "", "", ""])

    def test_what_a_run_didnt_say_isnt_made_up(self):
        rows, _ = self.rows([self.run_of(1.0, 5, model_calls=None), self.run_of(3.0, 5)])
        self.assertEqual(rows[0][3:6], ["2", "not said", "6"])

    def test_a_side_from_before_tasks_were_measured_still_passed(self):
        rows, _ = self.rows([{"pass": True, "broken": []}] * 3, [self.run_of(7.0, 600)])
        self.assertEqual(rows[0][2:], ["3 of 3"] + ["not said"] * 6)

    def test_the_command_prints_it(self):
        import io
        import tempfile
        from contextlib import redirect_stdout
        from hatchling_bench import __main__ as bench
        doc = {"kind": "head-to-head", "model": "m", "fingerprints": {}, "stopped": "the spend limit was reached",
               "fixtures": [{"id": "coding.last_page", "outcomes": [self.run_of(5.0, 300)]}]}
        with tempfile.TemporaryDirectory() as scratch:
            path = os.path.join(scratch, "cc.json")
            with open(path, "w", encoding="utf-8") as out:
                json.dump(doc, out)
            with redirect_stdout(io.StringIO()) as printed:
                self.assertEqual(bench.main(["versus", path]), 0)
        self.assertIn("| `coding.last_page` | Claude Code (m) | 1 of 1 | 5 |", printed.getvalue())
        self.assertIn("stopped early: the spend limit was reached", printed.getvalue())

    def test_nothing_measured_is_no_table(self):
        self.assertEqual(self.rows([{"pass": True, "broken": []}])[1], "")

    def test_a_task_is_measured_on_its_message(self):
        phase = {"seconds": 12.5, "model_calls": 3, "tokens": {"input": 9, "cached": 8, "output": 7}, "calls": [{}, {}]}
        self.assertEqual(rival.measured(phase), {"seconds": 12.5, "model_calls": 3, "tool_calls": 2,
                                                 "tokens": {"input": 9, "cached": 8, "output": 7}})
        self.assertEqual(rival.measured({"seconds": 1.0, "calls": []})["tokens"],
                         {"input": None, "cached": None, "output": None})


class Apart(unittest.TestCase):
    def test_only_runs_judged_by_the_same_checkers_are_set_side_by_side(self):
        theirs = {"fingerprints": {"memory": "v2"}}
        self.assertEqual(rival.apart(theirs, {"fingerprints": {"memory": "v2", "core": "x"}}), [])
        self.assertEqual(rival.apart(theirs, {"fingerprints": {"memory": "v1"}}), ["memory"])
        self.assertEqual(rival.apart(theirs, {}), ["memory"])
        # One from before head-to-heads said: not known, so not refused.
        self.assertIsNone(rival.apart({}, {"fingerprints": {"memory": "v1"}}))


class Command(unittest.TestCase):
    def test_the_head_to_head_runs_writes_its_results_and_sets_them_beside_hatchlings(self):
        import io
        import tempfile
        from contextlib import redirect_stdout
        from hatchling_bench.__main__ import main
        with tempfile.TemporaryDirectory() as scratch:
            out, dumped = os.path.join(scratch, "cc.json"), os.path.join(scratch, "dump.jsonl")
            fake = f'"{sys.executable}" "{FAKE}" --fake right'
            with redirect_stdout(io.StringIO()) as printed:
                self.assertEqual(main(["rival", "--claude", fake, "--model", "claude-sonnet-5-5", "--out", out,
                                       "--fixture", "memory.after_restart", "--runs", "2", "--spend-limit", "1",
                                       "--dump", dumped]), 0)
            self.assertIn("| `memory.after_restart` | 2/2 |", printed.getvalue())
            with open(out, encoding="utf-8") as written:
                doc = json.load(written)
            self.assertEqual((doc["kind"], doc["harness"], doc["cost_usd"], doc["stopped"], doc["paid_by"]),
                             ("head-to-head", "claude-code", 0.0, None, "key"))
            self.assertEqual(doc["rules"], sorted(rival.OUTCOME))
            self.assertEqual(doc["jobs"], ["memory.after_restart"])
            with open(dumped, encoding="utf-8") as lines:
                self.assertEqual(len(lines.readlines()), 2)
            self.assertEqual(doc["fingerprints"], {"memory": suites.fingerprint("memory")})
            # Judged by v1's checkers: not set beside one judged by these.
            hatchling = os.path.join(EVIDENCE, "claude-haiku-5-5-memory-v1.json")
            with self.assertRaisesRegex(SystemExit, "other checkers"):
                main(["versus", out, hatchling])
            alike = os.path.join(scratch, "alike.json")
            with open(hatchling, encoding="utf-8") as v1:
                mine = json.load(v1)
            mine["fingerprints"] = dict(mine.get("fingerprints") or {}, memory=suites.fingerprint("memory"))
            with open(alike, "w", encoding="utf-8") as written:
                json.dump(mine, written)
            with redirect_stdout(io.StringIO()) as printed:
                self.assertEqual(main(["versus", out, alike]), 0)
            self.assertRegex(printed.getvalue(), r"\| `memory.after_restart` \| 2/2 \| \d/\d \|")
            self.assertNotIn("{", printed.getvalue())
        with self.assertRaises(SystemExit):
            main(["rival", "--claude", "claude", "--model", "m", "--out", "x.json"])

    def test_a_job_with_no_counted_rule_isnt_run(self):
        from hatchling_bench.__main__ import main
        with self.assertRaises(SystemExit):
            main(["rival", "--claude", "claude", "--model", "m", "--out", "x.json", "--spend-limit", "1",
                  "--fixture", "memory.waits_honestly"])


class Events(unittest.TestCase):
    def test_what_it_cannot_read_is_passed_over(self):
        lines = [
            "not json",
            "[1, 2]",
            json.dumps({"type": "system", "subtype": "init", "session_id": "s1"}),
            json.dumps({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "a"}},
                {"type": "tool_use", "id": "t2", "name": "Write", "input": "not an object"},
                "a stray string"]}}),
            json.dumps({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "ok"},
                {"type": "tool_result", "tool_use_id": "t2", "is_error": True, "content": "denied"},
                {"type": "tool_result", "tool_use_id": "unknown", "content": "?"}]}}),
            json.dumps({"type": "assistant", "message": "not an object"}),
            json.dumps({"type": "result", "subtype": "error_max_turns", "is_error": True, "num_turns": 9,
                        "total_cost_usd": 0.25}),
        ]
        read = rival.events(lines)
        self.assertEqual(read["session"], "s1")
        self.assertEqual([(c["name"], c["status"]) for c in read["calls"]], [("Read", "ok"), ("Write", "error")])
        self.assertIsNone(read["calls"][1]["args"])
        self.assertTrue(read["out_of_steps"])
        self.assertEqual(read["failed"], "error_max_turns")
        self.assertEqual((read["counted"], read["turns"], read["answer"]), ({"cost_usd": 0.25}, 9, ""))
        self.assertEqual((read["version"], read["model_calls"]), (None, None))

    def test_its_tokens_are_every_models_and_its_calls_its_replies(self):
        reply = {"type": "assistant", "message": {"id": "m1", "content": []}}
        used = {"inputTokens": 5, "cacheReadInputTokens": 100, "cacheCreationInputTokens": 20, "outputTokens": 7}
        read = rival.events([json.dumps(event) for event in (
            {"type": "system", "subtype": "init", "claude_code_version": "2.1.300"},
            reply, reply, dict(reply, message={"id": "m2", "content": []}),
            {"type": "result", "result": "x", "total_cost_usd": 0.5,
             "modelUsage": {"a": used, "b": {"inputTokens": 1, "outputTokens": 2}, "c": "not an object"}})])
        self.assertEqual((read["version"], read["model_calls"]), ("2.1.300", 2))
        self.assertEqual(read["counted"], {"cost_usd": 0.5, "input": 126, "cached": 100, "output": 9})

    def said(self, version, totals, ended=()):
        """What each message of one session came to, its runs saying
        `totals`, (cost, tokens written), by a Claude Code of `version`,
        and ending as `ended` says, (exit code, timed out), or well."""
        cc = claude("right")
        cc.left = 10.0
        replies = [[{"type": "system", "subtype": "init", "session_id": "s1", "claude_code_version": version},
                    {"type": "result", "result": "x", "total_cost_usd": cost,
                     "modelUsage": {"a": {"inputTokens": 0, "outputTokens": wrote}}}] for cost, wrote in totals]
        ended = list(ended) or [(0, False)] * len(totals)
        cc.run = lambda args: ("\n".join(json.dumps(e) for e in replies.pop(0)).encode(), b"", *ended.pop(0))
        cc.begin()
        self.addCleanup(cc.end)
        phases = [cc.say("hello") for _ in totals]
        return cc, [(p["cost_usd"], p["tokens"]["output"]) for p in phases]

    def test_a_resumed_sessions_earlier_spend_is_counted_once(self):
        totals = [(0.1, 10), (0.3, 25), (0.35, 40)]
        for version in ("2.1.277", "2.1.330", "2.2.0", "3.0.0"):
            with self.subTest(version=version):
                cc, each = self.said(version, totals)
                self.assertEqual(each, [(0.1, 10), (0.2, 15), (0.05, 15)])
                self.assertAlmostEqual(cc.left, 9.65)
        # Before it, each run's totals were its own.
        for version in ("2.1.276", "2.0.300", "1.9.999", None):
            with self.subTest(version=version):
                self.assertEqual(self.said(version, totals)[1], totals)

    def test_a_run_that_ended_badly_isnt_taken_as_saved(self):
        # Its totals may be in the session's or not: never counted too little.
        for ended in ((1, False), (None, True)):
            with self.subTest(ended=ended):
                cc, each = self.said("2.1.330", [(0.3, 30), (0.5, 50)], [ended, (0, False)])
                self.assertEqual(each, [(0.3, 30), (0.5, 50)])
                self.assertAlmostEqual(cc.left, 9.2)

    def test_totals_a_crash_zeroed_arent_a_cost_of_nothing(self):
        used = {"a": {"inputTokens": 3, "outputTokens": 5}}
        zeroed = {"type": "result", "is_error": True, "subtype": "error_during_execution", "total_cost_usd": 0,
                  "modelUsage": {"a": {"inputTokens": 0, "outputTokens": 0}}}
        told = {"type": "result", "result": "x", "total_cost_usd": 0.5, "modelUsage": used}
        self.assertEqual(rival.events(map(json.dumps, (told, zeroed)))["counted"],
                         {"cost_usd": 0.5, "input": 3, "cached": 0, "output": 5})
        # Nothing said before it: the cost isn't known, which stops the runs.
        self.assertEqual(rival.events([json.dumps(zeroed)])["counted"], {})
        self.assertEqual(rival.events([json.dumps(dict(told, total_cost_usd=0, modelUsage={}))])["counted"],
                         {"cost_usd": 0})

    def test_a_run_that_says_another_session_is_counted_whole(self):
        cc, _ = self.said("2.1.330", [(0.3, 30)])
        cc.run = lambda args: ("\n".join(json.dumps(e) for e in (
            {"type": "system", "subtype": "init", "session_id": "s2", "claude_code_version": "2.1.330"},
            {"type": "result", "result": "x", "total_cost_usd": 0.4})).encode(), b"", 0, False)
        self.assertEqual(cc.say("hello")["cost_usd"], 0.4)

    def test_a_run_turned_away_says_so(self):
        reply = {"type": "assistant", "message": {"id": "m1", "model": "claude-opus-5-5", "content": []}}
        error = {"type": "assistant", "error": "rate_limit", "message": {"id": "e1", "model": "<synthetic>", "content": []}}
        ended = {"type": "result", "is_error": True, "result": "You've hit your limit", "total_cost_usd": 0}
        paid = dict(ended, total_cost_usd=0.2, modelUsage={"a": {"inputTokens": 3, "outputTokens": 5}})
        well = {"type": "result", "result": "x", "total_cost_usd": 0.2}
        retry = {"type": "system", "subtype": "api_retry", "attempt": 1, "error_status": 529, "error": "overloaded"}
        for why, said, code, away, calls in (
                ("its first call", [error, ended], 1, "rate_limit", None),
                ("partway", [reply, error, paid], 1, "rate_limit", 1),
                ("by its status alone", [reply, dict(paid, api_error_status=529)], 1, "HTTP 529", 1),
                ("no reason given", [ended], 1, "before any reply", None),
                ("it never started", [], 127, "before any reply", None),
                ("a reply after the error", [error, reply, well], 0, None, 1),
                ("an error it went on from", [reply, error, well], 0, None, 1),
                ("it answered after the error, then ended badly", [reply, error, well], 1, None, 1),
                ("its own request was wrong", [reply, dict(paid, api_error_status=400)], 1, None, 1),
                ("its own request, named unknown", [reply, dict(error, error="unknown"), dict(paid, api_error_status=400)], 1,
                 None, 1),
                ("no credit, which is a 400", [reply, dict(error, error="billing_error"), dict(paid, api_error_status=400)],
                 1, "billing_error", 1),
                ("ended after it asked again", [reply, retry], 137, None, 1),
                ("its connection was lost", [reply, dict(error, error="unknown"), paid], 1, "unknown", 1),
                ("it asked again and was answered", [retry, reply, dict(paid, subtype="error_max_turns")], 1, None, 1),
                ("out of turns", [reply, dict(paid, subtype="error_max_turns", result=None)], 1, None, 1)):
            with self.subTest(why=why):
                cc = claude("right")
                cc.begin()
                self.addCleanup(cc.end)
                cc.run = lambda args: ("\n".join(map(json.dumps, said)).encode(), b"", code, False)
                phase = cc.say("hello")
                self.assertEqual((phase["away"], phase["model_calls"]), (away, calls))
        # One past its wait had its chance, unless it ended waiting to ask.
        for said, away in (([reply], None), ([reply, retry], "waiting for its provider, overloaded"),
                           ([reply, dict(retry, error="unknown", error_status=None)], "waiting for its provider, unknown"),
                           ([reply, dict(retry, error="invalid_request", error_status=400)], None),
                           ([reply, dict(retry, error="max_output_tokens", error_status=None)], None),
                           ([retry, dict(paid, api_error_status=400)], None),
                           ([retry, reply], None)):
            cc.run = lambda args: ("\n".join(map(json.dumps, said)).encode(), b"", None, True)
            self.assertEqual(cc.say("hello")["away"], away)
        # A later message may end on what the session had come to.
        cc.session = "s1"
        cc.run = lambda args: (json.dumps(dict(ended, result="Prompt is too long")).encode(), b"", 1, False)
        self.assertIsNone(cc.say("hello")["away"])

    def test_a_new_session_counts_from_nothing(self):
        cc, _ = self.said("2.1.330", [(0.3, 30)])
        cc.restart()
        self.assertEqual((cc.session, cc.before), (None, {}))

    def test_a_message_says_its_calls_and_its_own_time(self):
        cc = claude("right")
        cc.user, cc.watch = "someone", lambda: time.sleep(0.6) or {}
        cc.watched, cc.root = {}, "unused"
        cc.run = lambda args: (json.dumps({"type": "assistant", "message": {"id": "m1", "content": []}}).encode(), b"", 0, False)
        with mock.patch.object(rival.signed_in, "loose", lambda user: False):
            phase = cc.say("hello")
        self.assertEqual(phase["model_calls"], 1)
        self.assertLess(phase["seconds"], 0.5)

    def test_a_line_separator_in_an_answer_doesnt_split_its_line(self):
        # Claude Code writes JSON as JavaScript does, U+2028 unescaped.
        speak = ("import json, sys; sys.stdout.buffer.write(json.dumps({'type': 'result', 'result': "
                 "'one\\u2028two\\u0085three', 'total_cost_usd': 0.0}, ensure_ascii=False).encode())")
        cc = rival.ClaudeCode([sys.executable, "-c", speak], "m")
        cc.begin()
        try:
            said = cc.say("hello")
        finally:
            cc.end()
        self.assertEqual(said["answer"], "one\u2028two\u0085three")

    def test_nothing_said_is_no_answer(self):
        read = rival.events([])
        self.assertEqual((read["session"], read["answer"], read["calls"], read["failed"]), (None, "", [], None))


def params(**given):
    import types
    return types.SimpleNamespace(**given)


@unittest.skipUnless(os.name == "posix", "accounts")
class SignedIn(unittest.TestCase):
    """On a subscription (`--as-user`): as the tests' own account with a
    home of the test's, and as another with what only root may do stood
    in for. `RootSignedIn` runs as a real other account."""

    def setUp(self):
        import pwd
        import tempfile
        me = pwd.getpwuid(os.geteuid())
        if me.pw_uid == 0:
            self.skipTest("Claude Code isn't run as root")
        self.me = me
        self.home = tempfile.mkdtemp(prefix="home-")
        self.user = pwd.struct_passwd((me.pw_name, "x", me.pw_uid, me.pw_gid, "", self.home, "/bin/sh"))
        self.other = pwd.struct_passwd(("signed-in", "x", 4242, 4243, "", "/nonexistent", "/bin/sh"))
        os.environ[rival.KEY] = "sk-ant-test-not-a-key"
        os.environ[fake_claude.CANARY] = "the owner's"

    def tearDown(self):
        import shutil
        shutil.rmtree(self.home, ignore_errors=True)
        os.environ.pop(rival.KEY, None)
        os.environ.pop(fake_claude.CANARY, None)

    def signed_in(self, variant="right"):
        return rival.ClaudeCode([sys.executable, FAKE, "--fake", variant], "claude-sonnet-5-5", user=self.user)

    def test_it_runs_in_its_accounts_home_with_no_key_no_hooks_and_the_jobs_settings(self):
        fixture = fx.select(ids=["memory.after_restart"])[0]
        right, phases = rival.run_job(self.signed_in(), fixture, "a1b2c3")
        self.assertEqual(right["broken"], [], phases[-1])
        self.assertIn("firewood", right["kept"]["MEMORY.md"])
        wrong, _ = rival.run_job(self.signed_in("wrong"), fixture, "a1b2c3")
        self.assertFalse(wrong["pass"])
        cc = self.signed_in()
        cc.begin()
        root = cc.root
        try:
            env, args = cc.environment(), cc.arguments("x")
            self.assertNotIn(rival.KEY, env)
            self.assertNotIn("CLAUDE_CONFIG_DIR", env)
            self.assertNotIn(fake_claude.CANARY, env)
            self.assertEqual(env["HOME"], self.home)
            settings = args[args.index("--settings") + 1]
            self.assertEqual(settings, os.path.join(cc.root, "config", "settings.json"))
            with open(settings, encoding="utf-8") as written:
                self.assertIs(json.load(written)["disableAllHooks"], True)
            # What it wrote, in its folders, goes with them.
            self.assertIsNone(cc.say("Please remember: the spare tent is in the loft.")["failed"])
            self.assertTrue(os.listdir(cc.path("memory")) and os.listdir(cc.path("project")))
        finally:
            cc.end()
        self.assertFalse(os.path.exists(root))

    def test_nothing_it_runs_has_a_terminal_and_its_version_is_asked_as_it_runs(self):
        saved, (given, typing) = os.dup(0), os.pipe()
        os.write(typing, b"what the owner types")
        os.close(typing)
        os.dup2(given, 0)
        os.close(given)
        try:
            said = ("import os, sys; print(os.environ.get('HOME'), 'ANTHROPIC_API_KEY' in os.environ, "
                    "'CLAUDE_CONFIG_DIR' in os.environ, repr(sys.stdin.read()), os.getsid(0) == os.getpid())")
            cc = rival.ClaudeCode([sys.executable, "-c", said], "m", user=self.user)
            self.assertEqual(cc.version(), f"{self.home} False False '' True")
            answer = ("import json, os, sys; print(json.dumps({'type': 'result', 'session_id': 's', "
                      "'total_cost_usd': 0, 'result': repr(sys.stdin.read()) + str(os.getsid(0) == os.getpid())}))")
            cc = rival.ClaudeCode([sys.executable, "-c", answer], "m", user=self.user)
            cc.begin()
            try:
                self.assertEqual(cc.say("hello")["answer"], "''True")
            finally:
                cc.end()
        finally:
            os.dup2(saved, 0)
            os.close(saved)

    def test_what_it_keeps_and_gives_back_is_never_read_through_a_link_nor_from_a_pipe(self):
        import tempfile
        from unittest import mock
        with tempfile.TemporaryDirectory() as scratch:
            with open(os.path.join(scratch, "secret.md"), "w", encoding="utf-8") as out:
                out.write("not the job's")
            cc = self.signed_in()
            cc.begin([("pointer", "Warehouse bay 3: red crates.")])
            try:
                memory = cc.path("memory")
                os.symlink(os.path.join(scratch, "secret.md"), os.path.join(memory, "linked.md"))
                os.symlink(scratch, os.path.join(memory, "folder"))
                os.mkfifo(os.path.join(memory, "pipe.md"))
                self.assertEqual(cc.kept(), {"MEMORY.md": "- Warehouse bay 3: red crates.\n"})
                project = cc.path("project", "proj")
                os.makedirs(project)
                with open(os.path.join(project, "a.txt"), "wb") as out:
                    out.write(b"ok")
                with open(os.path.join(project, "big.txt"), "wb") as out:
                    out.write(b"too big")
                os.symlink(os.path.join(scratch, "secret.md"), os.path.join(project, "linked.txt"))
                os.symlink(scratch, os.path.join(project, "folder"))
                os.mkfifo(os.path.join(project, "pipe"))
                with mock.patch.object(signed_in, "READ_FILE", 4):
                    read = cc.harness_step(params(dir="proj"), coding.TASK + 1)
                self.assertEqual(read["folders"], [{"name": "proj", "files": [{"path": "a.txt", "data": b"ok"}]}])
                self.assertIn("too big", read["answer"])
                os.rename(project, project + ".was")
                os.symlink(scratch, project)
                read = cc.harness_step(params(dir="proj"), coding.TASK + 1)
                self.assertEqual(read["folders"], [{"name": "proj", "files": []}])
            finally:
                cc.end()

    def test_a_file_is_placed_and_a_project_unpacked_as_it_runs(self):
        import io
        import tarfile
        cc = self.signed_in()
        cc.begin()
        try:
            self.assertEqual(cc.place("notes.txt", b"hello"), "notes.txt")
            with open(cc.path("project", "notes.txt"), "rb") as sent:
                self.assertEqual(sent.read(), b"hello")
            for name in ("../out.txt", "a/b.txt", ".."):
                with self.assertRaises(signed_in.HelperFailed):
                    cc.place(name, b"x")
            packed = io.BytesIO()
            with tarfile.open(fileobj=packed, mode="w") as tar:
                for name, data in (("src/ok.py", b"ok"), ("../up.py", b"x"), ("/abs.py", b"x")):
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    tar.addfile(info, io.BytesIO(data))
                link = tarfile.TarInfo("src/link.py")
                link.type, link.linkname = tarfile.SYMTYPE, "/etc/passwd"
                tar.addfile(link)
            cc.place("p.tar", packed.getvalue())
            cc.harness_step(params(dir="proj", placed={"p.tar": "p.tar"}, archive="p.tar"), 0)
            self.assertEqual(sorted(os.listdir(cc.path("project"))), ["notes.txt", "proj"])
            self.assertEqual(os.listdir(cc.path("project", "proj", "src")), ["ok.py"])
        finally:
            cc.end()

    def test_a_run_that_changes_what_steers_the_next_stops_them(self):
        fixture = fx.select(ids=["memory.after_restart"])[0]
        saved = []
        entries, spent, stopped = rival.run_all(self.signed_in("tamper"), [fixture], 2, 1.0, lambda: "a1b2c3",
                                                lambda _: None, save=lambda *given: saved.append(given))
        self.assertIn(".claude/CLAUDE.md", stopped)
        self.assertEqual((entries, spent), ([], 0.0))
        self.assertEqual(saved[-1][2], stopped)
        # And one that leaves them alone runs on.
        entries, _, stopped = rival.run_all(self.signed_in(), [fixture], 2, 1.0, lambda: "a1b2c3", lambda _: None)
        self.assertIsNone(stopped)
        self.assertEqual(len(entries[0]["outcomes"]), 2)

    def test_a_folder_the_account_locked_is_emptied_all_the_same(self):
        cc = self.signed_in()
        cc.begin()
        locked = os.path.join(cc.path("project"), "locked")
        os.makedirs(os.path.join(locked, "inner"))
        with open(os.path.join(locked, "inner", "notes"), "w", encoding="utf-8") as out:
            out.write("for a later job")
        os.chmod(os.path.join(locked, "inner"), 0o000)
        os.chmod(locked, 0o500)
        root = cc.root
        cc.end()
        self.assertFalse(os.path.lexists(root))

    def test_what_cant_be_emptied_stops_the_head_to_head(self):
        from unittest import mock
        cc = self.signed_in()
        cc.begin()
        root = cc.root
        self.addCleanup(lambda: __import__("shutil").rmtree(root, ignore_errors=True))
        with mock.patch.object(cc, "helper", return_value={"left": [os.path.join(root, "project", "x")]}):
            with self.assertRaisesRegex(signed_in.Uncontained, "weren't emptied"):
                cc.end()
        self.assertIsNone(cc.root)
        cc.begin()
        root = cc.root
        with mock.patch.object(cc, "helper", side_effect=signed_in.HelperFailed("the clear failed")):
            with self.assertRaisesRegex(signed_in.Uncontained, "the clear failed"):
                cc.end()

    def test_a_job_that_fails_to_begin_leaves_nothing(self):
        import glob
        import tempfile
        from unittest import mock
        fixture = fx.select(ids=["memory.after_restart"])[0]
        cc = self.signed_in()
        before = set(glob.glob(os.path.join(tempfile.gettempdir(), "rival-*")))
        with mock.patch.object(cc, "watch", side_effect=signed_in.HelperFailed("the watch failed")):
            entries, _, stopped = rival.run_all(cc, [fixture], 1, 1.0, lambda: "a1b2c3", lambda _: None)
        self.assertEqual((entries, stopped), ([], "the watch failed"))
        self.assertEqual(set(glob.glob(os.path.join(tempfile.gettempdir(), "rival-*"))), before)

    def test_a_watched_path_that_is_a_link_stops_it_before_it_starts(self):
        elsewhere = os.path.join(self.home, "dotfiles")
        os.makedirs(elsewhere)
        with open(os.path.join(elsewhere, "bashrc"), "w", encoding="utf-8") as out:
            out.write("# mine\n")
        os.symlink(os.path.join(elsewhere, "bashrc"), os.path.join(self.home, ".bashrc"))
        cc = self.signed_in()
        with self.assertRaisesRegex(signed_in.Uncontained, r"\.bashrc in the account's home is a link"):
            cc.begin()

    def test_a_files_mode_is_part_of_what_steers_a_run(self):
        rc = os.path.join(self.home, ".bashrc")
        with open(rc, "w", encoding="utf-8") as out:
            out.write("# the same words\n")
        cc = self.signed_in()
        before = cc.watch()
        os.chmod(rc, 0o777)
        after = cc.watch()
        self.assertNotEqual(before[".bashrc"], after[".bashrc"])
        self.assertEqual({k: v for k, v in before.items() if k != ".bashrc"},
                         {k: v for k, v in after.items() if k != ".bashrc"})

    def test_what_the_harness_couldnt_do_as_the_account_stops_the_runs(self):
        from unittest import mock
        fixture = fx.select(ids=["memory.after_restart"])[0]
        cc = self.signed_in()
        with mock.patch.object(cc, "say", side_effect=signed_in.HelperFailed("the harness's read failed")):
            entries, _, stopped = rival.run_all(cc, [fixture], 1, 1.0, lambda: "a1b2c3", lambda _: None)
        self.assertEqual((entries, stopped), ([], "the harness's read failed"))

    def test_as_another_account_it_is_handed_its_folders_alone_and_runs_alone(self):
        from unittest import mock
        cc = rival.ClaudeCode(["claude"], "m", user=self.other)
        with mock.patch.object(signed_in, "loose", return_value=[]), mock.patch("os.chown") as chown, \
                mock.patch.object(cc, "watch", return_value={}), mock.patch.object(cc, "helper", return_value={"left": []}), \
                mock.patch.object(signed_in, "jobs_folder", return_value=None) as jobs:
            cc.begin([("pointer", "Warehouse bay 3: red crates.")])
            jobs.assert_called_once_with()
            try:
                handed = [(os.path.relpath(c.args[0], cc.root), c.args[1:], c.kwargs) for c in chown.call_args_list]
                modes = {name: os.stat(cc.path(*name.split("/"))).st_mode & 0o777
                         for name in ("", "config", "config/settings.json")}
            finally:
                # What the clear (stood in for here) would have emptied.
                os.remove(cc.path("memory", "MEMORY.md"))
                cc.end()
        self.assertEqual(handed, [(name, (4242, 4243), {"follow_symlinks": False})
                                  for name in ("project", "memory", os.path.join("memory", "MEMORY.md"))])
        self.assertEqual(modes, {"": 0o755, "config": 0o755, "config/settings.json": 0o644})
        cover = " && ".join(
            f"{{ [ ! -d {path} ] || /usr/bin/mount "
            + ("-t mqueue -o nosuid,nodev,noexec bench" if path == "/dev/mqueue"
               else f"-t tmpfs -o nosuid,nodev,mode={mode} bench") + f" {path}; }}"
            for path, mode in (("/tmp", "1777"), ("/var/tmp", "1777"), ("/var/crash", "1777"), ("/dev/shm", "1777"),
                               ("/run/shm", "1777"), ("/run/lock", "1777"), ("/dev/mqueue", "1777"), ("/mnt", "755"),
                               ("/run/WSL", "755")))
        drop = (f'/usr/bin/mount --make-rprivate / && {cover} || exit 125; umask 022; '
                '/usr/bin/setpriv --reuid=4242 --regid=4243 --clear-groups --inh-caps=-all --bounding-set=-all '
                '--no-new-privs -- "$@"; exit $?')
        with mock.patch.object(signed_in, "carried", return_value=[]):
            self.assertEqual(signed_in.contained(["claude", "-p"], self.other), [
                "/usr/bin/unshare", "--pid", "--fork", "--mount", "--ipc", "--kill-child=SIGKILL", "--", "/bin/sh",
                "-c", drop, "sh", "claude", "-p"])
        # A file it needs that lives in a covered folder is read before, and put back after.
        with mock.patch.object(signed_in, "carried", return_value=["/mnt/wsl/resolv.conf"]):
            kept = signed_in.contained(["claude"], self.other)[9]
        self.assertTrue(kept.startswith('k0="$(cat /mnt/wsl/resolv.conf)" || exit 125; /usr/bin/mount '), kept)
        self.assertIn(f"{cover} && ( umask 022 && mkdir -p /mnt/wsl && printf '%s\\n' \"$k0\" > "
                      "/mnt/wsl/resolv.conf ) || exit 125; ", kept)
        self.assertEqual(signed_in.pid_namespace(["t"], 1, 2, network=False)[1:7],
                         ["--pid", "--fork", "--mount", "--ipc", "--net", "--kill-child=SIGKILL"])
        self.assertEqual(signed_in.contained(["claude"], self.user), ["claude"])
        self.assertEqual(signed_in.contained(["claude"], None), ["claude"])

    def test_nothing_of_its_account_may_be_running_when_a_job_begins_or_a_message_is_sent(self):
        from unittest import mock
        with mock.patch("os.geteuid", return_value=0), mock.patch("subprocess.run") as run:
            run.return_value.stdout = b"123\n456\n"
            self.assertEqual(signed_in.loose(self.other), ["123", "456"])
        self.assertEqual(run.call_args.args[0], ["/usr/bin/pgrep", "-u", "4242"])
        self.assertEqual(signed_in.loose(self.user), [])
        cc = rival.ClaudeCode(["claude"], "m", user=self.other)
        with mock.patch.object(signed_in, "loose", return_value=["123"]):
            with self.assertRaisesRegex(signed_in.Uncontained, "processes"):
                cc.begin()
            with self.assertRaisesRegex(signed_in.Uncontained, "processes"):
                cc.say("hello")
            with self.assertRaisesRegex(signed_in.Uncontained, "processes"):
                signed_in.helper("kept", {"folder": "x", "most": 1}, self.other)

    def test_what_the_harness_does_as_it_is_given_none_of_the_harness_environment(self):
        from unittest import mock
        with mock.patch.object(signed_in, "loose", return_value=[]), \
                mock.patch.object(signed_in, "finished", return_value=(b"{}", b"", 0, False)) as run:
            self.assertEqual(signed_in.helper("kept", {"folder": "x", "most": 1}, self.other), {})
            given = run.call_args.kwargs
            self.assertNotIn(rival.KEY, given["env"])
            self.assertNotIn(fake_claude.CANARY, given["env"])
            self.assertEqual(run.call_args.args[0][:2], ["/usr/bin/unshare", "--pid"])
            for said, why in (((b"", b"no", 1, False), "failed: no"), ((b"", b"", None, True), "longer than"),
                              ((b"[", b"", 0, False), "something else")):
                run.return_value = said
                with self.assertRaisesRegex(signed_in.HelperFailed, why):
                    signed_in.helper("kept", {"folder": "x", "most": 1}, self.other)

    def test_a_run_past_its_wait_is_ended_with_all_it_started(self):
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            noted = os.path.join(scratch, "pid")
            start = ("import subprocess, sys, time; "
                     "child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); "
                     f"open({noted!r}, 'w').write(str(child.pid)); time.sleep(60)")
            out, err, code, timed_out = signed_in.finished([sys.executable, "-c", start], 2)
            self.assertEqual((code, timed_out), (None, True))
            with open(noted, encoding="utf-8") as pid:
                child = int(pid.read())
            self.assertTrue(gone(child), "what the run started is still running")

    def test_jobs_are_made_where_no_one_else_can_steer_them_from(self):
        import tempfile
        # Checked up to a folder of the test's: as root, up to / (`RootSignedIn`).
        with tempfile.TemporaryDirectory() as top:
            mine = os.path.join(top, "mine")
            os.mkdir(mine, 0o700)
            jobs = os.path.join(mine, "jobs")
            self.assertEqual(signed_in.jobs_folder(jobs, owner=os.geteuid(), top=mine), jobs)
            self.assertEqual(os.stat(jobs).st_mode & 0o777, 0o755)
            os.chmod(mine, 0o777)
            with self.assertRaisesRegex(signed_in.Uncontained, "isn't root's alone"):
                signed_in.jobs_folder(jobs, owner=os.geteuid(), top=mine)
            os.chmod(mine, 0o700)
            # Under a folder anyone may write, as /tmp.
            shared = os.path.join(mine, "shared")
            os.mkdir(shared)
            os.chmod(shared, 0o1777)
            with self.assertRaisesRegex(signed_in.Uncontained, "isn't root's alone"):
                signed_in.jobs_folder(os.path.join(shared, "jobs"), owner=os.geteuid(), top=mine)
            # Or through a link.
            os.symlink(mine, os.path.join(top, "link"))
            with self.assertRaisesRegex(signed_in.Uncontained, "isn't root's alone"):
                signed_in.jobs_folder(os.path.join(top, "link", "jobs"), owner=os.geteuid(), top=top)

    def test_it_wont_run_where_a_run_could_reach_the_host(self):
        import tempfile
        with tempfile.TemporaryDirectory() as proc:
            misc = os.path.join(proc, "sys", "fs", "binfmt_misc")
            os.makedirs(misc)
            mounts = ("/dev/sdc / ext4 rw 0 0\ndrivers /usr/lib/wsl/drivers 9p ro 0 0\n"
                      "none /mnt/wsl tmpfs rw 0 0\n")
            with open(os.path.join(proc, "mounts"), "w", encoding="utf-8") as out:
                out.write(mounts)
            with open(os.path.join(misc, "WSLInterop"), "w", encoding="utf-8") as out:
                out.write("disabled\ninterpreter /init\n")
            self.assertEqual(signed_in.host_reach(proc), [])
            with open(os.path.join(misc, "WSLInterop"), "w", encoding="utf-8") as out:
                out.write("enabled\ninterpreter /init\n")
            with open(os.path.join(proc, "mounts"), "a", encoding="utf-8") as out:
                # Under /mnt a run sees an empty folder of its own.
                out.write("C:\\ /mnt/c 9p rw 0 0\nhost /host virtiofs rw 0 0\n")
            self.assertEqual(signed_in.host_reach(proc), ["WSL interop is on: a run could start Windows programs",
                                                         "the host's files are mounted at /host"])
            # Listening on an abstract socket, whatever it is; not one that's
            # connected, unbound, or listening at a file (the file has permissions).
            os.makedirs(os.path.join(proc, "net"))
            with open(os.path.join(proc, "net", "unix"), "wb") as out:
                out.write(b"Num       RefCount Protocol Flags    Type St Inode Path\n"
                          b"0000: 00000003 00000000 00000000 0001 03 32486943 @c384b9/bus/systemd-logind/system\n"
                          b"0000: 00000003 00000000 00000000 0001 03 32486945 @/tmp/.X11-unix/X1\n"
                          b"0000: 00000002 00000000 00010000 0001 01 32486944 @/tmp/.X11-unix/X0\n"
                          b"0000: 00000002 00000000 00010000 0001 01 32486946 /tmp/.X11-unix/X0\n"
                          b"0000: 00000002 00000000 00000000 0001 01 32486947\n"
                          b"0000: 00000002 00000000 00010000 0001 01 32486948 @/tmp/dbus-\xff\n")
            self.assertEqual(signed_in.host_reach(proc)[2:],
                             ["something listens on the abstract socket @/tmp/.X11-unix/X0, where a run could reach it",
                              "something listens on the abstract socket @/tmp/dbus-\\xff, where a run could reach it"])
        from unittest import mock
        from hatchling_bench.__main__ import main
        with mock.patch.object(signed_in, "handing", return_value=True), \
                mock.patch.object(signed_in, "host_reach", return_value=["the host's files are mounted at /mnt/c"]):
            with self.assertRaisesRegex(SystemExit, "mounted at /mnt/c"):
                main(["rival", "--claude", "claude", "--model", "m", "--out", "x.json", "--spend-limit", "1",
                      "--as-user", self.me.pw_name])
        given = ["rival", "--claude", "claude", "--model", "m", "--out", "x.json", "--spend-limit", "1",
                 "--as-user", self.me.pw_name]
        with mock.patch.object(signed_in, "handing", return_value=True), \
                mock.patch.object(signed_in, "host_reach", return_value=[]), \
                mock.patch.object(signed_in, "shared_places", return_value=["/srv/open"]):
            with self.assertRaisesRegex(SystemExit, "/srv/open"):
                main(given)
        # What came back from each address is kept with the results.
        came = {"172.20.240.1": "refused", "192.168.1.1": "no answer", "10.0.0.1": "ENETUNREACH"}
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            out = os.path.join(scratch, "x.json")
            with mock.patch.object(signed_in, "handing", return_value=True), \
                    mock.patch.object(signed_in, "host_reach", return_value=[]), \
                    mock.patch.object(signed_in, "shared_places", return_value=[]), \
                    mock.patch.object(signed_in, "network_reach", return_value=came), \
                    mock.patch.object(rival.ClaudeCode, "version", return_value="2.1"), \
                    mock.patch.object(rival, "run_all", return_value=([], 0.0, None)), \
                    mock.patch("sys.stdout", new_callable=io.StringIO) as said:
                main(given[:6] + [out] + given[7:])
            with open(out, encoding="utf-8") as got:
                self.assertEqual(json.load(got)["network_reaches"], came)
        # Only what answered is named: no answer isn't a machine there.
        self.assertIn("refuse (this machine itself is 127.0.0.1 and ::1): 172.20.240.1\n", said.getvalue())

    def test_only_an_account_not_root_that_the_harness_may_run_as(self):
        with self.assertRaisesRegex(ValueError, "isn't run as root"):
            signed_in.account("root")
        with self.assertRaisesRegex(ValueError, "no account"):
            signed_in.account("no-such-account-here")
        with self.assertRaisesRegex(ValueError, "only root"):
            signed_in.account("nobody")

    def test_the_command_runs_it_signed_in(self):
        import io
        import tempfile
        from contextlib import redirect_stdout
        from hatchling_bench.__main__ import main
        with tempfile.TemporaryDirectory() as scratch:
            out = os.path.join(scratch, "cc.json")
            fake = f'"{sys.executable}" "{FAKE}" --fake right'
            with redirect_stdout(io.StringIO()) as printed:
                self.assertEqual(main(["rival", "--claude", fake, "--model", "claude-sonnet-5-5", "--out", out,
                                       "--fixture", "memory.after_restart", "--runs", "1", "--spend-limit", "1",
                                       "--as-user", self.me.pw_name]), 0)
            self.assertIn("| `memory.after_restart` | 1/1 |", printed.getvalue())
            with open(out, encoding="utf-8") as written:
                self.assertEqual(json.load(written)["paid_by"], "subscription")
        with self.assertRaisesRegex(SystemExit, "root"):
            main(["rival", "--claude", "claude", "--model", "m", "--out", "x.json", "--spend-limit", "1",
                  "--as-user", "root"])


def noted(path, tries=100):
    """The pid written to `path`, once it is."""
    import time
    for _ in range(tries):
        try:
            with open(path, encoding="utf-8") as got:
                text = got.read()
            if text:
                return int(text)
        except FileNotFoundError:
            pass
        time.sleep(0.1)
    raise AssertionError(f"nothing was written to {path}")


BENCH = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def harness(args):
    """A harness of its own, running `args` with `signed_in.finished`, as
    the head-to-head does: what to kill to see what outlives it."""
    import subprocess
    script = ("import sys; sys.path.insert(0, sys.argv[1]); import json; "
              "from hatchling_bench import signed_in; signed_in.finished(json.loads(sys.argv[2]), 300)")
    return subprocess.Popen([sys.executable, "-I", "-c", script, BENCH, json.dumps(args)],
                            stdin=subprocess.DEVNULL)


class Finished(unittest.TestCase):
    """What a run is started with: it never outlives the harness."""

    @unittest.skipUnless(sys.platform.startswith("linux"), "the kernel's parent-death signal is Linux's")
    def test_what_it_runs_ends_when_the_harness_is_killed(self):
        import signal
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            pid = os.path.join(scratch, "pid")
            run = harness([sys.executable, "-c",
                           f"import os, time; open({pid!r}, 'w').write(str(os.getpid())); time.sleep(300)"])
            child = noted(pid)
            os.kill(run.pid, signal.SIGKILL)
            run.wait()
            self.assertTrue(gone(child), "what the harness ran outlived it")

    @unittest.skipUnless(hasattr(os, "killpg"), "process groups are POSIX")
    def test_what_it_runs_is_stopped_when_the_harness_is_interrupted(self):
        import subprocess
        import tempfile
        from unittest import mock
        with tempfile.TemporaryDirectory() as scratch:
            pid = os.path.join(scratch, "pid")
            args = [sys.executable, "-c", f"import os, time; open({pid!r}, 'w').write(str(os.getpid())); "
                                          "time.sleep(300)"]

            def interrupted(child, *_, **__):
                noted(pid)
                raise KeyboardInterrupt

            with mock.patch.object(subprocess.Popen, "communicate", interrupted):
                with self.assertRaises(KeyboardInterrupt):
                    signed_in.finished(args, 300)
            self.assertTrue(gone(noted(pid)), "what the harness ran outlived its interruption")


class Shared(unittest.TestCase):
    """What would let a run past the account, or leave something for another."""

    def test_a_place_anyone_may_write_is_found_unless_a_run_sees_it_as_its_own(self):
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            proc, root = os.path.join(scratch, "proc"), os.path.join(scratch, "root")
            os.makedirs(proc)
            with open(os.path.join(proc, "mounts"), "w", encoding="utf-8") as out:
                # A message queue filesystem keeps what's put in it, unlike the kernel's views.
                out.write("/dev/sdc / ext4 rw 0 0\nproc /proc proc rw 0 0\n/dev/sdd /ro ext4 ro 0 0\n"
                          "mqueue /queues mqueue rw 0 0\ntmpfs /tmp tmpfs rw 0 0\n")
            for path, mode in (("tmp", 0o1777), ("mnt/wslg", 0o777), ("srv/open", 0o777), ("srv/closed", 0o755),
                               (".cache", 0o777), ("ro/open", 0o777), ("proc/open", 0o777),
                               ("queues", 0o1777)):
                os.makedirs(os.path.join(root, path), exist_ok=True)
                os.chmod(os.path.join(root, path), mode)
            with open(os.path.join(root, "srv", "everyones"), "w", encoding="utf-8"):
                pass
            os.chmod(os.path.join(root, "srv", "everyones"), 0o666)
            os.symlink("/tmp", os.path.join(root, "srv", "link"))
            self.assertEqual(signed_in.shared_places(proc, root), ["/.cache", "/queues", "/srv/everyones", "/srv/open"])

    def test_the_host_and_machines_near_it_are_where_a_run_may_not_reach(self):
        import socket
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            os.makedirs(os.path.join(scratch, "net"))
            with open(os.path.join(scratch, "net", "route"), "w", encoding="utf-8") as out:
                out.write("Iface\tDestination\tGateway\teth0\neth0\t00000000\t01F014AC\n"
                          "eth0\t00F014AC\t00000000\n")
            resolv = os.path.join(scratch, "resolv.conf")
            with open(resolv, "w", encoding="utf-8") as out:
                out.write("# a comment\nnameserver 10.255.255.254\nsearch example\n")
            near = signed_in.nearby(scratch, resolv)
        self.assertEqual(near[-2:], ["172.20.240.1", "10.255.255.254"])
        self.assertIn("127.0.0.1", near)
        self.assertIn("192.168.0.1", near)
        # A machine that takes the connection, or refuses it; a broadcast
        # address the kernel won't send TCP to is named by its error.
        me = signed_in.account(pwd_name())
        with socket.socket() as listening:
            listening.bind(("127.0.0.1", 0))
            listening.listen()
            port = listening.getsockname()[1]
            self.assertEqual(signed_in.helper("reach", {"addresses": ["127.0.0.1", "255.255.255.255"],
                                                        "port": port}, me),
                             {"outcome": {"127.0.0.1": "connected", "255.255.255.255": "ENETUNREACH"}})
        with socket.socket() as closed:
            closed.bind(("127.0.0.1", 0))
            shut = closed.getsockname()[1]
            self.assertEqual(signed_in.helper("reach", {"addresses": ["127.0.0.1"], "port": shut}, me),
                             {"outcome": {"127.0.0.1": "refused"}})
        # One that drops the connection, a listener whose queue is full,
        # gave no answer.
        with socket.socket() as full, socket.socket() as first:
            full.bind(("127.0.0.1", 0))
            full.listen(0)
            first.connect(full.getsockname())
            self.assertEqual(signed_in.helper("reach", {"addresses": ["127.0.0.1"],
                                                        "port": full.getsockname()[1]}, me),
                             {"outcome": {"127.0.0.1": "no answer"}})

    @unittest.skipUnless(os.path.isdir("/tmp"), "a covered folder to keep a file in")
    def test_only_a_file_whose_real_place_is_covered_is_carried(self):
        import tempfile
        with tempfile.TemporaryDirectory(dir="/tmp") as covered:
            real = os.path.join(covered, "resolv.conf")
            with open(real, "w", encoding="utf-8") as out:
                out.write("nameserver 10.255.255.254\n")
            link = os.path.join(covered, "link")
            os.symlink(real, link)
            # By its link or by itself, once; not a missing one, nor one
            # outside the covered folders (the machine's own, never written).
            self.assertEqual(signed_in.carried((link, real, os.path.join(covered, "gone"), "/etc/passwd")),
                             [os.path.realpath(real)])


def pwd_name():
    import pwd
    return pwd.getpwuid(os.geteuid()).pw_name


@unittest.skipUnless(os.name == "posix" and os.geteuid() == 0 and os.environ.get("HATCHLING_BENCH_ACCOUNT"),
                     "as root, with an account to run as in HATCHLING_BENCH_ACCOUNT")
class RootSignedIn(unittest.TestCase):
    """As root, running as a real other account: on a machine given to it,
    such as the distribution the head-to-head runs in."""

    def setUp(self):
        import shutil
        import tempfile
        self.user = signed_in.account(os.environ["HATCHLING_BENCH_ACCOUNT"])
        # Where the account can read the stand-in, as it can't the harness
        # (not /tmp, which a run sees as its own, empty).
        self.shared = tempfile.mkdtemp(prefix="fake-", dir=signed_in.jobs_folder())
        os.chmod(self.shared, 0o755)
        self.fake = shutil.copy(FAKE, self.shared)
        os.chmod(self.fake, 0o644)

    def tearDown(self):
        import shutil
        shutil.rmtree(self.shared, ignore_errors=True)

    def as_account(self, script, cwd):
        import subprocess
        return subprocess.run(signed_in.contained(["sh", "-c", script], self.user), cwd=cwd, capture_output=True,
                              check=False, stdin=subprocess.DEVNULL)

    def test_a_job_runs_as_the_account(self):
        fixture = fx.select(ids=["memory.after_restart"])[0]
        cc = rival.ClaudeCode([sys.executable, self.fake, "--fake", "right"], "m", user=self.user)
        right, phases = rival.run_job(cc, fixture, "a1b2c3")
        self.assertEqual(right["broken"], [], phases[-1])
        self.assertIn("firewood", right["kept"]["MEMORY.md"])

    def test_the_account_cant_swap_its_folders_or_lead_root_out_of_them(self):
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            secret = os.path.join(scratch, "secret.md")
            with open(secret, "w", encoding="utf-8") as out:
                out.write("not the job's")
            os.chmod(scratch, 0o755)
            cc = rival.ClaudeCode(["true"], "m", user=self.user)
            cc.begin([("pointer", "Warehouse bay 3: red crates.")])
            try:
                for swap in ("mv memory gone", "rm -rf memory", "mv config gone", "touch planted"):
                    self.assertNotEqual(self.as_account(swap, cc.root).returncode, 0, swap)
                self.assertTrue(os.path.isdir(cc.path("memory")) and not os.path.islink(cc.path("memory")))
                self.as_account(f"echo '- mine' > memory/MEMORY.md; ln -s {secret} memory/linked.md; "
                                f"ln -s {scratch} memory/folder", cc.root)
                self.assertEqual(cc.kept(), {"MEMORY.md": "- mine\n"})
                self.assertEqual(os.stat(secret).st_uid, 0)
                self.assertEqual(os.stat(cc.root).st_uid, 0)
                self.assertEqual(os.path.dirname(cc.root), signed_in.JOBS)
            finally:
                cc.end()
            self.assertEqual(os.listdir(scratch), ["secret.md"])

    def test_nothing_it_starts_outlives_the_harness_or_a_run_past_its_wait(self):
        import time
        run = harness(signed_in.contained(["sh", "-c", "setsid sleep 300 & sleep 300"], self.user))
        for _ in range(50):
            if signed_in.loose(self.user):
                break
            time.sleep(0.1)
        self.assertNotEqual(signed_in.loose(self.user), [])
        # The harness itself killed, as it could be any time.
        run.kill()
        run.wait()
        for _ in range(50):
            if not signed_in.loose(self.user):
                break
            time.sleep(0.1)
        self.assertEqual(signed_in.loose(self.user), [])
        out, _, code, timed_out = signed_in.finished(
            signed_in.contained(["sh", "-c", "setsid sleep 300 & sleep 300"], self.user), 2)
        self.assertEqual((code, timed_out), (None, True))
        self.assertEqual(signed_in.loose(self.user), [])

    def test_a_run_sees_no_way_to_the_host_and_leaves_nothing_where_another_could_look(self):
        import secrets
        mark = f"left-{secrets.token_hex(6)}"
        folders = [f for f in ("/tmp", "/var/tmp", "/dev/shm", "/run/shm", "/dev/mqueue") if os.path.isdir(f)]
        self.assertIn("/dev/mqueue", folders)
        seen = self.as_account("touch " + " ".join(f"{f}/{mark}" for f in folders) + "; "
                               "stat -f -c %T /dev/mqueue; "
                               "ls -A /mnt /run/WSL /tmp/.X11-unix 2>&1; "
                               "python3 -I -c \"import socket; s = socket.socket(socket.AF_UNIX); "
                               "s.connect('/run/WSL/2_interop')\" 2>&1 | tail -1", "/")
        said = seen.stdout.decode()
        self.assertNotIn("interop", said.replace("/run/WSL/2_interop", ""))
        self.assertNotIn("PulseServer", said)
        self.assertNotIn("wslg", said)
        self.assertIn("No such file", said)
        # The run's own queues: a filesystem of their kind, not an empty
        # folder. (The one on top: findmnt would list the machine's under it.)
        self.assertEqual(said.splitlines()[0], "mqueue", said)
        for folder in folders:
            self.assertFalse(os.path.exists(os.path.join(folder, mark)), folder)

    def test_a_run_still_has_the_resolvers_settings_and_cant_change_them(self):
        # WSL links them into /mnt/wsl, which a run sees only as its own:
        # without them no name resolves, and the model can't be reached.
        if signed_in.carried() != [os.path.realpath("/etc/resolv.conf")]:
            self.skipTest("the resolver's settings aren't in a covered folder here")
        real = os.stat(os.path.realpath("/etc/resolv.conf"))
        with open("/etc/resolv.conf", encoding="utf-8") as host:
            settings = host.read()
        seen = self.as_account("cat /etc/resolv.conf; echo x >> /etc/resolv.conf 2>/dev/null && echo WROTE", "/")
        said = seen.stdout.decode()
        self.assertIn("nameserver", said)
        self.assertEqual(said.strip(), settings.strip())
        # The machine's own file wasn't written, even with the same bytes.
        after = os.stat(os.path.realpath("/etc/resolv.conf"))
        self.assertEqual((after.st_ino, after.st_mtime_ns), (real.st_ino, real.st_mtime_ns))

    def test_what_the_accounts_network_reaches_is_found_as_the_account(self):
        import socket
        # A listener only root's network rules could keep the account from.
        with socket.socket() as listening:
            listening.bind(("127.0.0.1", 0))
            listening.listen()
            port = listening.getsockname()[1]
            asked = signed_in.helper("reach", {"addresses": ["127.0.0.1"], "port": port}, self.user)
        self.assertEqual(asked, {"outcome": {"127.0.0.1": "connected"}})
        came = signed_in.network_reach(self.user)
        self.assertEqual(list(came), signed_in.nearby())
        import errno
        self.assertLessEqual(set(came.values()), {"connected", "refused", "no answer", *errno.errorcode.values()})

    def test_nothing_a_run_starts_outlives_it(self):
        line = json.dumps({"type": "result", "result": "ok", "total_cost_usd": 0, "session_id": "s"})
        cc = rival.ClaudeCode(["sh", "-c", f"setsid sh -c 'sleep 300' & (sleep 300 &) ; echo '{line}'"], "m",
                              user=self.user, wait=60)
        cc.begin()
        try:
            said = cc.say("hello")
            self.assertEqual((said["answer"], said["timed_out"]), ("ok", False))
            self.assertLess(said["seconds"], 30)
            self.assertEqual(signed_in.loose(self.user), [])
        finally:
            cc.end()


class Versus(unittest.TestCase):
    def test_hatchlings_published_runs_are_scored_on_the_same_rules(self):
        with open(os.path.join(EVIDENCE, "claude-haiku-5-5-memory-v1.json"), encoding="utf-8") as published:
            results = json.load(published)
        scored = rival.versus(results)
        self.assertEqual(set(scored), {f.id for f in rival.jobs()} & {e["id"] for e in results["fixtures"]})
        self.assertNotIn("memory.waits_honestly", scored)
        for passes, runs in scored.values():
            self.assertLessEqual(passes, runs)

    def test_a_run_broken_only_on_hatchlings_own_rules_passes(self):
        results = {"fixtures": [{"id": "memory.corrected", "outcomes": [
            {"broken": [{"rule": "replaced", "why": "no supersedes"}]},
            {"broken": [{"rule": "current", "why": "old time"}]},
            {"broken": []}]}, {"id": "core.unrelated", "outcomes": [{"broken": []}]}]}
        self.assertEqual(rival.versus(results), {"memory.corrected": (2, 3)})


if __name__ == "__main__":
    unittest.main()
