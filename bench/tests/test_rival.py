"""The head-to-head adapter, on a stand-in for Claude Code
(`fake_claude.py`): no model, no key.

    python3 -m unittest discover -s bench/tests -v
"""
import json
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import rival  # noqa: E402
from hatchling_bench import suites  # noqa: E402

import fake_claude  # noqa: E402

FAKE = os.path.join(HERE, "fake_claude.py")
EVIDENCE = os.path.join(HERE, "..", "..", "docs", "evidence", "models")


def claude(variant, wait=60, cost=0.0):
    return rival.ClaudeCode([sys.executable, FAKE, "--fake", variant, "--fake-cost", str(cost)], "claude-sonnet-5-5",
                            wait=wait)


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
            import time
            for _ in range(50):
                try:
                    with open(f"/proc/{child}/stat", encoding="utf-8") as stat:
                        if stat.read().split(") ")[1][0] == "Z":
                            break
                except FileNotFoundError:
                    break
                time.sleep(0.1)
            else:
                self.fail("what the run started is still running")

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

    def test_a_cost_not_said_stops_them(self):
        entries, spent, stopped = self.played(None, 1.0)
        self.assertEqual(len(entries[0]["outcomes"]), 1)
        self.assertIn("cost wasn't said", stopped)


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
        self.assertEqual((read["cost_usd"], read["turns"], read["answer"]), (0.25, 9, ""))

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


@unittest.skipUnless(os.name == "posix", "accounts")
class SignedIn(unittest.TestCase):
    """On a subscription (`--as-user`): as the tests' own account, and as
    another with what only root may do stood in for."""

    def setUp(self):
        import pwd
        self.me = pwd.getpwuid(os.geteuid())
        if self.me.pw_uid == 0:
            self.skipTest("Claude Code isn't run as root")
        os.environ[rival.KEY] = "sk-ant-test-not-a-key"
        os.environ[fake_claude.CANARY] = "the owner's"

    def tearDown(self):
        os.environ.pop(rival.KEY, None)
        os.environ.pop(fake_claude.CANARY, None)

    def signed_in(self, variant="right"):
        return rival.ClaudeCode([sys.executable, FAKE, "--fake", variant], "claude-sonnet-5-5",
                                user=rival.account(self.me.pw_name))

    def test_it_runs_in_its_accounts_home_with_no_key_and_the_jobs_settings(self):
        fixture = fx.select(ids=["memory.after_restart"])[0]
        right, phases = rival.run_job(self.signed_in(), fixture, "a1b2c3")
        self.assertEqual(right["broken"], [], phases[-1])
        self.assertIn("firewood", right["kept"]["MEMORY.md"])
        wrong, _ = rival.run_job(self.signed_in("wrong"), fixture, "a1b2c3")
        self.assertFalse(wrong["pass"])
        cc = self.signed_in()
        cc.begin()
        try:
            env, args = cc.environment(), cc.arguments("x")
            self.assertNotIn(rival.KEY, env)
            self.assertNotIn("CLAUDE_CONFIG_DIR", env)
            self.assertNotIn(fake_claude.CANARY, env)
            self.assertEqual(env["HOME"], self.me.pw_dir)
            self.assertEqual(args[args.index("--settings") + 1], os.path.join(cc.root, "config", "settings.json"))
            from unittest import mock
            with mock.patch.object(cc, "handed") as handed, mock.patch.object(cc, "swept") as swept:
                self.assertIsNone(cc.say("Please remember: the spare tent is in the loft.")["failed"])
            handed.assert_called_once()
            swept.assert_called_once()
        finally:
            cc.end()

    def test_it_says_its_version_as_it_runs(self):
        said = ("import os, sys; print(os.environ.get('HOME'), 'ANTHROPIC_API_KEY' in os.environ, "
                "'CLAUDE_CONFIG_DIR' in os.environ, sys.argv[-1])")
        cc = rival.ClaudeCode([sys.executable, "-c", said], "m", user=rival.account(self.me.pw_name))
        self.assertEqual(cc.version(), f"{self.me.pw_dir} False False --version")

    def test_what_it_keeps_is_never_read_through_a_link_nor_from_a_pipe(self):
        import tempfile
        with tempfile.TemporaryDirectory() as scratch:
            secret = os.path.join(scratch, "secret")
            with open(secret, "w", encoding="utf-8") as out:
                out.write("not the job's")
            cc = self.signed_in()
            cc.begin([("pointer", "Warehouse bay 3: red crates.")])
            try:
                os.symlink(secret, os.path.join(cc.root, "memory", "linked.md"))
                os.mkfifo(os.path.join(cc.root, "memory", "pipe.md"))
                kept = cc.kept()
            finally:
                cc.end()
        self.assertEqual(kept, {"MEMORY.md": "- Warehouse bay 3: red crates.\n"})

    def test_its_folders_are_handed_over_never_through_a_link_and_what_it_left_is_stopped(self):
        import pwd
        import tempfile
        from unittest import mock
        other = pwd.struct_passwd(("signed-in", "x", 4242, 4243, "", "/nonexistent", "/bin/sh"))
        cc = rival.ClaudeCode(["claude"], "m", user=other)
        self.assertEqual(cc.as_user(), {"user": 4242, "group": 4243, "extra_groups": []})
        with tempfile.TemporaryDirectory() as scratch:
            outside = os.path.join(scratch, "outside")
            with open(outside, "w", encoding="utf-8") as out:
                out.write("not the job's")
            cc.begin()
            try:
                project = cc.path("project")
                with open(os.path.join(project, "given.txt"), "w", encoding="utf-8") as out:
                    out.write("the job's")
                os.symlink(outside, os.path.join(project, "linked"))
                os.link(outside, os.path.join(project, "hard"))
                with mock.patch("os.chown") as chown:
                    cc.handed()
                calls = chown.call_args_list
                handed = {os.path.relpath(call.args[0], cc.root) for call in calls}
            finally:
                cc.end()
        self.assertEqual(handed, {".", "home", "config", "project", "memory", os.path.join("config", "settings.json"),
                                  os.path.join("project", "given.txt")})
        for call in calls:
            self.assertEqual((call.args[1:], call.kwargs), ((4242, 4243), {"follow_symlinks": False}))
        with mock.patch("os.geteuid", return_value=0), mock.patch("subprocess.run") as run:
            cc.swept()
        self.assertEqual(run.call_args.args[0], ["pkill", "-KILL", "-u", "4242"])

    def test_only_an_account_not_root_that_the_harness_may_run_as(self):
        with self.assertRaisesRegex(ValueError, "isn't run as root"):
            rival.account("root")
        with self.assertRaisesRegex(ValueError, "no account"):
            rival.account("no-such-account-here")
        with self.assertRaisesRegex(ValueError, "only root"):
            rival.account("nobody")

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
