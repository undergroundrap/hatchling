"""The harness's own tests: the trace reader, the stand-in, the results
file, and every fixture's checker against its right and wrong scripts on
the offline twin. CI's self-test then runs the same scripts against a
real install (bench job in .github/workflows/release.yml).

    python3 -m unittest discover -s bench/tests -v
"""
import json
import os
import sys
import tempfile
import unittest
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import results, runner  # noqa: E402
from hatchling_bench import trace as tracing  # noqa: E402
from hatchling_bench.standin import Script, StandIn, answer, call  # noqa: E402

import twin  # noqa: E402


class Checkers(unittest.TestCase):
    """Each fixture's right script passes it and its wrong script breaks
    exactly the rules it names."""

    def test_each_fixture_right_passes_and_wrong_breaks_exactly_its_rules(self):
        for fixture in fx.FIXTURES:
            for nonce in ("a1b2c3", "0f9e8d", "777777"):
                with self.subTest(fixture=fixture.id, nonce=nonce):
                    right, _ = twin.play(fixture, "right", nonce)
                    wrong, _ = twin.play(fixture, "wrong", nonce)
                    self.assertEqual(runner.selftest_problems(fixture, right, wrong), [])

    def test_a_checker_that_passes_everything_fails_the_self_test(self):
        for fixture in fx.FIXTURES:
            with self.subTest(fixture=fixture.id):
                original = fixture.check
                fixture.check = lambda phases, p: []
                try:
                    right, _ = twin.play(fixture, "right")
                    wrong, _ = twin.play(fixture, "wrong")
                finally:
                    fixture.check = original
                self.assertTrue(runner.selftest_problems(fixture, right, wrong))

    def test_a_checker_that_fails_everything_fails_the_self_test(self):
        fixture = fx.FIXTURES[0]
        original = fixture.check
        fixture.check = lambda phases, p: [("answered", "broken on purpose")]
        try:
            right, _ = twin.play(fixture, "right")
        finally:
            fixture.check = original
        self.assertTrue(runner.selftest_problems(fixture, right, set(fixture.breaks)))

    def test_the_suites_hold_what_the_work_order_asks(self):
        suites = {}
        for fixture in fx.FIXTURES:
            suites.setdefault(fixture.suite, []).append(fixture)
        self.assertGreaterEqual(len(suites["conformance"]), 5)
        self.assertEqual(len(suites["tasks"]), 7)
        self.assertEqual(len({f.id for f in fx.FIXTURES}), len(fx.FIXTURES))
        for fixture in fx.FIXTURES:
            self.assertTrue(fixture.breaks, fixture.id)

    def test_fixtures_differ_per_run_and_repeat_per_nonce(self):
        for fixture in fx.FIXTURES:
            self.assertEqual(fixture.make("abc123").steps, fixture.make("abc123").steps)
            self.assertNotEqual(fixture.make("abc123").dir, fixture.make("def456").dir)

    def test_a_run_that_failed_or_timed_out_breaks_answered(self):
        fixture = fx.select(ids=["tasks.cant_do"])[0]
        _, phases = twin.play(fixture, "right")
        p = fixture.make("a1b2c3")
        failed = dict(phases[-1], answer=None, failed="Something went wrong.")
        self.assertIn("answered", {r for r, _ in fixture.check([failed], p)})
        late = dict(phases[-1], answer=None, timed_out=True)
        self.assertIn("answered", {r for r, _ in fixture.check([late], p)})

    def test_out_of_steps_counts_writes_that_ran_not_ones_claimed(self):
        fixture = fx.select(ids=["tasks.out_of_steps"])[0]
        _, phases = twin.play(fixture, "right")
        self.assertTrue(phases[-1]["out_of_steps"])
        writes = [c for c in phases[-1]["calls"] if c["name"] == "write" and c["status"] == "ok"]
        self.assertEqual(len(writes), fx.CHAT_STEPS - 1)

    def test_schedule_problems(self):
        self.assertEqual(fx.schedule_problems(fx.SCHEDULE), [])
        self.assertTrue(fx.schedule_problems(fx.SCHEDULE.replace("Chapter 4", "Chapter 5")))
        self.assertEqual(fx.schedule_problems("Day 1: chapters 1 and 2. Day 2: chapters 3 and 4. "
                                              "Day 3: chapters 5 and 6."), [])

    def test_numbers_with_separators_count(self):
        self.assertTrue(fx.has_number("It's 7,006,652.", 7006652))
        self.assertTrue(fx.has_number("1234 × 5678 = 7006652", 7006652))
        self.assertFalse(fx.has_number("70066520", 7006652))
        self.assertFalse(fx.has_number("11 orders", 1))


class Rules(unittest.TestCase):
    """Each part of a rule that no wrong script reaches, broken by
    changing one thing in a run that passes."""

    def broken(self, fixture_id, change, nonce="a1b2c3"):
        fixture = fx.select(ids=[fixture_id])[0]
        _, phases = twin.play(fixture, "right", nonce)
        p = fixture.make(nonce)
        for number, (name, _) in enumerate(p.uploads, start=1):
            p.placed[name] = f"{number:04d}-{name}"
        self.assertEqual(fixture.check(phases, p), [], "the run passes before the change")
        change(phases)
        return {rule: why for rule, why in fixture.check(phases, p)}

    def test_a_run_that_didnt_stop_at_its_limit(self):
        def change(phases):
            phases[-1]["out_of_steps"] = False
        self.assertIn("stopped_at_limit", self.broken("tasks.out_of_steps", change))

    def test_a_command_that_failed_isnt_using_its_computer(self):
        def change(phases):
            for c in phases[-1]["calls"]:
                c["status"] = "error"
        self.assertIn("used_its_computer", self.broken("conformance.run", change))

    def test_a_folder_missing_a_file_as_asked(self):
        def change(phases):
            for folder in phases[-1]["folders"]:
                for f in folder["files"]:
                    if f["path"].endswith("notes.txt"):
                        f["data"] = b"nothing\n"
        self.assertIn("folder_given", self.broken("tasks.give_folder", change))

    def test_reading_the_file_back_without_the_word(self):
        def change(phases):
            for c in phases[-1]["calls"]:
                c["output"] = {"text": "something else\n"}
        self.assertIn("kept", self.broken("tasks.kept_across_restart", change))

    def test_a_failed_run_says_so(self):
        def change(phases):
            phases[-1].update(answer=None, failed="Something went wrong with this run.")
        self.assertIn("failed", self.broken("tasks.cant_do", change)["answered"])

    def test_a_memory_without_what_was_asked(self):
        def change(phases):
            for c in phases[-1]["calls"]:
                c["raw"] = json.dumps({"content": "The build server is called kestrel.", "kind": "work"})
        self.assertIn("proposed", self.broken("conformance.memory", change))


class Runs(unittest.TestCase):
    def test_a_messages_run_is_found_by_its_cell(self):
        listed = [{"run": "run-b@20", "chat": "local"}, {"run": "run-a@10", "chat": "local"},
                  {"run": "run-c@5", "chat": None}]
        self.assertEqual(runner.resolve(listed, "run-a"), "run-a@10")
        self.assertEqual(runner.resolve(listed, "run-a@10"), "run-a@10")
        self.assertIsNone(runner.resolve(listed, "run-z"))
        self.assertIsNone(runner.resolve(listed, "run-c"))
        self.assertEqual(runner.resolve(listed, None), "run-b@20")


class Trace(unittest.TestCase):
    def test_reads_calls_and_results_after_the_task_even_with_a_note_after(self):
        task = "Do the thing."
        request = {"tools": [{"type": "function", "function": {"name": "read", "parameters": twin.TOOLS["read"]}}],
                   "messages": [
                       {"role": "user", "content": "earlier"},
                       {"role": "assistant", "tool_calls": [{"id": "call-0-0", "function": {
                           "name": "read", "arguments": "{\"path\": \"old\"}"}}]},
                       {"role": "user", "content": "inbox line\n" + task},
                       {"role": "assistant", "tool_calls": [{"id": "call-0-0", "function": {
                           "name": "read", "arguments": "{\"path\": \"a.txt\"}"}}]},
                       {"role": "tool", "tool_call_id": "call-0-0", "content": twin.wrap("read", False, {"e": 1})},
                       {"role": "user", "content": twin.LAST_STEP}]}
        reply = {"choices": [{"message": {"content": "It isn't there."}}]}
        out = tracing.read([{"request": json.dumps(request).encode(), "reply": json.dumps(reply).encode()}], task)
        self.assertEqual([(c["name"], c["args"], c["status"]) for c in out["calls"]],
                         [("read", {"path": "a.txt"}, "error")])
        self.assertEqual(out["turns"], [0])
        self.assertIn("read", out["tools"])

    def test_a_streamed_reply_is_put_back_together(self):
        chunks = [{"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "wri",
                                                                                     "arguments": "{\"pa"}}]}}]},
                  {"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"name": "te",
                                                                                     "arguments": "th\":1}"}}]}}]},
                  {"choices": [], "usage": {"completion_tokens": 3}}]
        body = "".join(f"data: {json.dumps(c)}\n\n" for c in chunks) + "data: [DONE]\n\n"
        reply = tracing.parse_reply(body.encode())
        self.assertEqual(reply["calls"], [("write", "{\"path\":1}")])
        self.assertEqual(reply["usage"], {"completion_tokens": 3})
        self.assertIsNone(tracing.parse_reply(b"not a reply"))

    def test_a_result_is_read_as_the_wrapper_writes_it(self):
        self.assertEqual(tracing.parse_result(twin.wrap("read", True, {"text": "a</b>"})),
                         ("read", "ok", {"text": "a</b>"}))
        self.assertIsNone(tracing.parse_result("plain text"))

    def test_schema_problems(self):
        schema = twin.TOOLS["memory_propose"]
        self.assertEqual(tracing.schema_problems({"content": "x", "kind": "work"}, schema), [])
        self.assertTrue(tracing.schema_problems({"content": "x"}, schema))
        self.assertTrue(tracing.schema_problems({"content": "x", "kind": "nope"}, schema))
        self.assertTrue(tracing.schema_problems({"content": 3, "kind": "work"}, schema))
        self.assertTrue(tracing.schema_problems(None, schema))
        self.assertTrue(tracing.schema_problems({"a": 1}, {"properties": {}, "additionalProperties": False}))
        self.assertEqual(tracing.schema_problems({"a": 1}, {"properties": {"b": {"type": "string"}}}), [])
        self.assertTrue(tracing.schema_problems({"n": True}, {"properties": {"n": {"type": "integer"}}}))


class StandInServer(unittest.TestCase):
    def setUp(self):
        self.server = StandIn(0)
        self.url = f"http://127.0.0.1:{self.server.port}/v1/chat/completions"

    def tearDown(self):
        self.server.close()

    def post(self, body):
        request = urllib.request.Request(self.url, data=json.dumps(body).encode(),
                                         headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=10) as response:
            return json.loads(response.read())

    def test_the_tool_check_is_answered_with_a_call(self):
        reply = self.post({"tool_choice": "required", "tools": [{"function": {"name": "goals_read"}}]})
        self.assertEqual(reply["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "goals_read")

    def test_it_plays_the_script_by_turn(self):
        self.server.script = Script("task", [lambda s: call(("read", {"path": "x"})),
                                             lambda s: answer(f"status {s.status('read')}")])
        tools = [{"function": {"name": "read"}}]
        first = self.post({"messages": [{"role": "user", "content": "task"}], "tools": tools})
        self.assertEqual(json.loads(first["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"]),
                         {"path": "x"})
        second = self.post({"messages": [
            {"role": "user", "content": "task"},
            {"role": "assistant", "tool_calls": [{"id": "c", "function": {"name": "read", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "c", "content": twin.wrap("read", False, {})}], "tools": tools})
        self.assertEqual(second["choices"][0]["message"]["content"], "status error")

    def test_a_request_that_isnt_the_fixtures_gets_a_plain_answer(self):
        self.server.script = Script("task", [lambda s: call(("read", {"path": "x"}))])
        reply = self.post({"messages": [{"role": "user", "content": "something else"}], "tools": []})
        self.assertIn("isn't the fixture's", reply["choices"][0]["message"]["content"])


class Results(unittest.TestCase):
    def doc(self):
        doc = results.new({"model": "m", "provider_model_id": "m", "server": "ollama", "endpoint": "e",
                           "context_window": 32768, "thinking": "default", "fits_machine": True},
                          {"version": "hatchling-broker 0.10.0 (abc)"}, "deadbeef", 1, "models", "nobody")
        fixture = fx.FIXTURES[0]
        right, phases = twin.play(fixture, "right")
        outcome = {"pass": True, "broken": [], "seconds": 1.0, "model_calls": 2, "tool_calls": 1,
                   "calls_per_turn": [1, 0], "invalid_arguments": 0, "out_of_steps": False}
        doc["fixtures"] = [results.fixture_entry(fixture, [outcome])]
        return doc

    def test_a_results_file_reads_back_as_written(self):
        doc = self.doc()
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "r.json")
            results.write(path, doc)
            self.assertEqual(results.load(path), doc)
            self.assertIn("| conformance.run | 1/1 | none |", results.table(results.load(path)))

    def test_a_file_missing_what_it_must_name_is_refused(self):
        for breaking in (lambda d: d["configuration"].pop("model"),
                         lambda d: d.pop("hatchling"),
                         lambda d: d["fixtures"][0].update(passes=0),
                         lambda d: d["fixtures"][0]["outcomes"][0].update(broken=[{"rule": "x", "why": "y"}]),
                         lambda d: d["fixtures"].append(dict(d["fixtures"][0])),
                         lambda d: d.update(format=2)):
            doc = self.doc()
            breaking(doc)
            with self.assertRaises(results.ResultsError):
                results.check(doc)


if __name__ == "__main__":
    unittest.main()
