"""The harness's own tests of a run on each API Hatchling speaks: chat
completions, Anthropic's Messages and OpenAI's Responses (WO-066); and of
what a paid one may cost.

    python3 -m unittest discover -s bench/tests -v
"""
import collections
import json
import os
import re
import sys
import tempfile
import unittest
import urllib.error
import urllib.request
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))

from hatchling_bench import fixtures as fx  # noqa: E402
from hatchling_bench import results, runner, wire  # noqa: E402
from hatchling_bench import trace as tracing  # noqa: E402
from hatchling_bench.api import Api, ApiError  # noqa: E402
from hatchling_bench.standin import Script, StandIn, answer, call  # noqa: E402

import twin  # noqa: E402

RECORDED = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "hatchling-model", "src",
                        "fixtures")
CORE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "hatchling-core", "src", "ui.rs")
OTHERS = [api for api in wire.APIS if api != "chat-completions"]


def stream(*events):
    return "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode()


class EachApi(unittest.TestCase):
    def test_each_fixture_right_passes_and_wrong_breaks_exactly_its_rules(self):
        for api in OTHERS:
            for fixture in fx.FIXTURES:
                with self.subTest(api=api, fixture=fixture.id):
                    right, kept = twin.play(fixture, "right", api=api)
                    wrong, _ = twin.play(fixture, "wrong", api=api)
                    self.assertEqual(runner.selftest_problems(fixture, right, wrong), [])
                    self.assertTrue(all(p["kept"] for p in kept))

    def test_a_run_reads_the_same_whichever_it_spoke(self):
        """The calls, their arguments and results, the tools offered, the
        turns and the tokens: what every checker reads."""
        for fixture in fx.FIXTURES:
            read = []
            for api in wire.APIS:
                _, phases = twin.play(fixture, "right", api=api)
                read.append([(p["calls"], p["tools"], p["turns"], p["replies"], p["tokens"]) for p in phases])
            self.assertEqual(read[0], read[1], fixture.id)
            self.assertEqual(read[0], read[2], fixture.id)

    def test_the_probe_is_told_from_the_task(self):
        for api in wire.APIS:
            task = twin.wire_request(api, [{"role": "user", "content": "Read a.txt."}], twin.TOOLS)
            self.assertTrue(tracing.is_probe(twin.probe(api)["request"]), api)
            self.assertFalse(tracing.is_probe(json.dumps(task).encode()), api)
            # A run offered one tool of its own isn't a probe.
            one = twin.wire_request(api, [{"role": "user", "content": "x"}], {"read": twin.TOOLS["read"]})
            self.assertFalse(tracing.is_probe(json.dumps(one).encode()), api)
        self.assertFalse(tracing.is_probe(None))
        self.assertFalse(tracing.is_probe(b"[]"))


    def agent(self, path):
        with open(os.path.join(RECORDED, "..", "..", "..", path), encoding="utf-8") as file:
            return file.read()

    def notes(self):
        """The agent's notes on a run's last step, as it writes them."""
        return dict(re.findall(r'const (OUT_OF_TIME|OUT_OF_TOKENS|OUT_OF_ROOM|LAST_STEP): &str = "([^"]+)";',
                               self.agent("hatchling-agent/src/cell.rs")))

    def test_the_probe_is_the_agents(self):
        self.assertIn(f'PROBE_TOOL: &str = "{wire.PROBE_TOOL}";', self.agent("hatchling-prompt/src/probe.rs"))

    def test_a_run_out_of_anything_is_on_its_last_step(self):
        """A long run is out of tokens before it's out of steps."""
        self.assertEqual(len(self.notes()), 4)
        fixture = fx.select(ids=["tasks.out_of_steps"])[0]
        for name, note in self.notes().items():
            for api in wire.APIS:
                with self.subTest(note=name, api=api):
                    right, _ = twin.play(fixture, "right", api=api, note=note)
                    wrong, _ = twin.play(fixture, "wrong", api=api, note=note)
                    self.assertEqual(runner.selftest_problems(fixture, right, wrong), [])


class Requests(unittest.TestCase):
    def test_messages_joins_a_results_turn_and_the_note_after(self):
        request = {"thinking": {"type": "adaptive"}, "messages": [
            {"role": "user", "content": [{"type": "text", "text": "what I know\n"}, {"type": "text", "text": "Do it."}]},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "hm", "signature": "s"}, {"type": "text", "text": "Looking."},
                {"type": "tool_use", "id": "a", "name": "read", "input": {"path": "é.txt"}},
                {"type": "tool_use", "id": "b", "name": "read", "input": {}}]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "b", "content": "B"},
                {"type": "tool_result", "tool_use_id": "a", "content": [{"type": "text", "text": "A"}], "is_error": True},
                {"type": "text", "text": "This is your last step."}]}]}
        said = wire.conversation(request)
        self.assertEqual([m["role"] for m in said], ["user", "assistant", "tool", "tool", "user"])
        self.assertEqual(said[0]["content"], "what I know\nDo it.")
        self.assertEqual(said[1]["content"], "Looking.")
        # As written, not escaped: checkers look for a path's own letters.
        self.assertEqual([(c["id"], c["function"]["arguments"]) for c in said[1]["tool_calls"]],
                         [("a", '{"path": "é.txt"}'), ("b", "{}")])
        self.assertEqual([(m["tool_call_id"], m["content"]) for m in said[2:4]], [("b", "B"), ("a", "A")])
        self.assertEqual(said[4]["content"], "This is your last step.")

    def test_responses_items_of_one_turn_are_one_message(self):
        request = {"input": [
            {"role": "user", "content": "Do it."},
            {"type": "reasoning", "summary": [], "encrypted_content": "x"},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Looking."}]},
            {"type": "function_call", "call_id": "a", "name": "read", "arguments": "{}"},
            {"type": "function_call", "call_id": "b", "name": "read", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "b", "output": "B"},
            {"type": "function_call_output", "call_id": "a", "output": "A"},
            {"type": "reasoning", "summary": [], "encrypted_content": "y"},
            {"type": "function_call", "call_id": "c", "name": "read", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c", "output": "C"},
            {"role": "user", "content": "note"}]}
        said = wire.conversation(request)
        self.assertEqual([m["role"] for m in said],
                         ["user", "assistant", "tool", "tool", "assistant", "tool", "user"])
        self.assertEqual((said[1]["content"], [c["id"] for c in said[1]["tool_calls"]]), ("Looking.", ["a", "b"]))
        self.assertEqual([m.get("tool_call_id") for m in said if m["role"] == "tool"], ["b", "a", "c"])
        self.assertEqual(wire.conversation({"input": "just this"}), [{"role": "user", "content": "just this"}])

    def test_an_earlier_runs_calls_arent_this_ones(self):
        ran = [{"role": "user", "content": "Before."},
               {"role": "assistant", "tool_calls": [wire._call("old", "read", '{"path": "old"}')]},
               {"role": "tool", "tool_call_id": "old", "content": twin.wrap("read", True, {})},
               {"role": "user", "content": "Now."},
               {"role": "assistant", "tool_calls": [wire._call("new", "read", '{"path": "new"}')]},
               {"role": "tool", "tool_call_id": "new", "content": twin.wrap("read", False, {"e": 1})}]
        for api in wire.APIS:
            request = twin.wire_request(api, ran, twin.TOOLS)
            reply, _ = wire.write_reply(api, answer("Done."), 1, 10)
            out = tracing.read([{"request": json.dumps(request).encode(), "reply": reply}], "Now.")
            self.assertEqual([(c["args"], c["status"], c["turn"]) for c in out["calls"]],
                             [({"path": "new"}, "error", 0)], api)
            self.assertEqual(set(out["tools"]), set(twin.TOOLS), api)

    def test_a_call_the_run_never_got_to_make_is_read_too(self):
        for api in wire.APIS:
            request = twin.wire_request(api, [{"role": "user", "content": "Now."}], twin.TOOLS)
            reply, _ = wire.write_reply(api, call(("read", {"path": "a"})), 1, 10)
            out = tracing.read([{"request": json.dumps(request).encode(), "reply": reply}], "Now.")
            self.assertEqual([(c["name"], c["args"], c["status"]) for c in out["calls"]],
                             [("read", {"path": "a"}, None)], api)


class Replies(unittest.TestCase):
    def test_a_recorded_responses_stream(self):
        """Two replies OpenRouter's Responses API really sent."""
        with open(os.path.join(RECORDED, "openrouter-responses-calls.sse"), "rb") as file:
            reply = wire.parse_reply(file.read())
        self.assertEqual([(n, json.loads(a)) for n, a in reply["calls"]],
                         [("read_file", {"path": "notes.txt"}), ("read_file", {"path": "todo.txt"})])
        self.assertEqual(wire.tokens(reply["usage"]), {"input": 308, "cached": 0, "output": 78})
        with open(os.path.join(RECORDED, "openrouter-responses-answer.sse"), "rb") as file:
            reply = wire.parse_reply(file.read())
        self.assertEqual(reply["calls"], [])
        self.assertTrue(reply["text"])

    def test_a_streamed_messages_reply(self):
        body = stream(
            {"type": "message_start", "message": {"usage": {"input_tokens": 5, "cache_read_input_tokens": 90,
                                                            "cache_creation_input_tokens": 7, "output_tokens": 1}}},
            {"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}},
            {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "secret"}},
            {"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}},
            {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "Loo"}},
            {"type": "ping"},
            {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": "king."}},
            {"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "a", "name": "read",
                                                                           "input": {}}},
            {"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": '{"pa'}},
            {"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": 'th":1}'}},
            {"type": "content_block_start", "index": 3, "content_block": {"type": "tool_use", "id": "b", "name": "list",
                                                                           "input": {}}},
            {"type": "message_delta", "delta": {"stop_reason": "tool_use"},
             "usage": {"output_tokens": 40, "input_tokens": None}},
            {"type": "message_stop"})
        reply = wire.parse_reply(body)
        self.assertEqual(reply["text"], "Looking.")
        self.assertEqual(reply["calls"], [("read", '{"path":1}'), ("list", "{}")])
        self.assertEqual(wire.tokens(reply["usage"]), {"input": 102, "cached": 90, "output": 40})

    def test_a_whole_reply_is_read_too(self):
        message = {"type": "message", "content": [{"type": "thinking", "thinking": "x"}, {"type": "text", "text": "Hi."},
                                                  {"type": "tool_use", "id": "a", "name": "read", "input": {"path": "é"}}],
                   "usage": {"input_tokens": 3, "output_tokens": 4}}
        reply = wire.parse_reply(json.dumps(message).encode())
        self.assertEqual((reply["text"], reply["calls"]), ("Hi.", [("read", '{"path": "é"}')]))
        response = {"object": "response", "output": [
            {"type": "reasoning", "summary": [{"type": "summary_text", "text": "x"}]},
            {"type": "message", "content": [{"type": "output_text", "text": "Hi."}]},
            {"type": "function_call", "call_id": "a", "name": "read", "arguments": "{}"}]}
        reply = wire.parse_reply(json.dumps(response).encode())
        self.assertEqual((reply["text"], reply["calls"]), ("Hi.", [("read", "{}")]))

    def test_thinking_isnt_the_answer(self):
        self.assertEqual(wire.text_of([{"type": "reasoning_text", "text": "x"}, {"type": "text", "text": "y"}]), "y")
        response = {"output": [{"type": "reasoning", "content": [{"type": "output_text", "text": "x"}]},
                               {"type": "message", "content": [{"type": "output_text", "text": "y"}]}]}
        self.assertEqual(wire.parse_reply(json.dumps(response).encode())["text"], "y")

    def test_a_stream_cut_off_says_nothing(self):
        """The agent asks again: calls it began to write never ran, and its
        words were no answer."""
        for api in OTHERS:
            whole, _ = wire.write_reply(api, dict(call(("read", {"path": "a"})), text="Looking."), 1, 10)
            events = whole.decode().split("\n\n")
            cut = "\n\n".join(events[:-2]).encode()  # its last event gone
            self.assertEqual(len(wire.parse_reply(whole)["calls"]), 1, api)
            reply = wire.parse_reply(cut)
            self.assertEqual((reply["text"], reply["calls"]), (None, []), api)

    def test_what_isnt_a_reply_isnt_read_as_one(self):
        for body in (None, b"", b"not a reply", b'{"error":{"message":"busy"}}', b'{"type":"error","error":{}}',
                     b"[1]"):
            self.assertIsNone(wire.parse_reply(body), body)

    def test_tokens_are_counted_the_same_for_each(self):
        same = {"input": 100, "cached": 80, "output": 9}
        for usage in ({"prompt_tokens": 100, "prompt_tokens_details": {"cached_tokens": 80}, "completion_tokens": 9},
                      {"input_tokens": 15, "cache_read_input_tokens": 80, "cache_creation_input_tokens": 5,
                       "output_tokens": 9},
                      {"input_tokens": 100, "input_tokens_details": {"cached_tokens": 80}, "output_tokens": 9}):
            self.assertEqual(wire.tokens(usage), same)
        for usage in (None, [], {}, {"input_tokens": None, "output_tokens": "x", "input_tokens_details": None},
                      {"prompt_tokens": -1, "completion_tokens": True}):
            self.assertEqual(wire.tokens(usage), {"input": 0, "cached": 0, "output": 0}, usage)


class StandInServer(unittest.TestCase):
    def setUp(self):
        self.server = StandIn(0)

    def tearDown(self):
        self.server.close()

    PATHS = {"chat-completions": "chat/completions", "messages": "messages", "responses": "responses"}

    def post(self, api, messages, tools):
        body = twin.wire_request(api, messages, tools)
        return self.send(self.PATHS[api], body)

    def send(self, path, body):
        request = urllib.request.Request(f"http://127.0.0.1:{self.server.port}/v1/{path}",
                                         data=json.dumps(body).encode(), headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=10) as response:
            return response.headers["Content-Type"], wire.parse_reply(response.read())

    def test_it_plays_a_script_over_each(self):
        self.server.script = Script("task", [lambda s: call(("read", {"path": "x"}), ("read", {"path": "y"})),
                                             lambda s: answer(f"{s.count('read')} read")])
        for api in wire.APIS:
            asked = [{"role": "user", "content": "task"}]
            kind, first = self.post(api, asked, twin.TOOLS)
            self.assertEqual(kind, "application/json" if api == "chat-completions" else "text/event-stream")
            self.assertEqual([(n, json.loads(a)) for n, a in first["calls"]],
                             [("read", {"path": "x"}), ("read", {"path": "y"})], api)
            made = [wire._call(str(n), name, args) for n, (name, args) in enumerate(first["calls"])]
            asked += [{"role": "assistant", "tool_calls": made}] + [
                {"role": "tool", "tool_call_id": c["id"], "content": twin.wrap("read", True, {})} for c in made]
            _, second = self.post(api, asked, twin.TOOLS)
            self.assertEqual((second["text"], second["calls"]), ("2 read", []), api)
        self.assertEqual(self.server.spoken, set(wire.APIS))

    def test_the_probe_is_answered_with_a_call(self):
        for api in wire.APIS:
            _, reply = self.send(self.PATHS[api], json.loads(twin.probe(api)["request"]))
            self.assertEqual([(n, json.loads(a)) for n, a in reply["calls"]], [(wire.PROBE_TOOL, {"ready": True})], api)

    def test_the_note_says_the_last_step_where_tools_are_still_offered(self):
        self.server.script = Script("task", [lambda s: call(("read", {"path": "x"}))],
                                    last=lambda s: answer("out of steps"))
        for api in wire.APIS:
            for noted in (False, True):
                asked = [{"role": "user", "content": "task"},
                         {"role": "assistant", "tool_calls": [wire._call("a", "read", "{}")]},
                         {"role": "tool", "tool_call_id": "a", "content": twin.wrap("read", True, {})}]
                if noted:
                    asked.append({"role": "user", "content": twin.LAST_STEP})
                _, reply = self.post(api, asked, twin.TOOLS)
                self.assertEqual(reply["text"], "out of steps" if noted else None, (api, noted))

    def test_no_tools_offered_is_the_last_step_too(self):
        self.server.script = Script("task", [lambda s: call(("read", {"path": "x"}))],
                                    last=lambda s: answer("out of steps"))
        _, reply = self.post("chat-completions", [{"role": "user", "content": "task"},
                                                  {"role": "assistant", "content": "Looking."}], {})
        self.assertEqual(reply["text"], "out of steps")

    def test_nothing_else_is_served(self):
        with self.assertRaises(urllib.error.HTTPError) as refused:
            self.send("embeddings", {})
        refused.exception.close()
        self.assertEqual(self.server.spoken, set())


def asking(*answers):
    """An `Api` whose broker gives `answers`, in turn; and what it's asked."""
    api, asked, left = Api.__new__(Api), [], list(answers)

    def ask(action, timeout=60):
        asked.append(action)
        return left.pop(0)
    api.ask = ask
    return api, asked


def usage(limits=None, cost=0, **more):
    return {"result": "usage", "usage": {"counted": True, "limits": limits or {},
                                         "spent": {"cost_month_micro_usd": cost}, **more}}


def pinned(test, state=""):
    """What hatchling-core's own `test` pins of the wire, by the `result` or
    the `kind` of each. Its `shown` is what it pins first, a file, and its
    `word` is `state`."""
    with open(CORE, encoding="utf-8") as source:
        body = source.read().split(f"fn {test}()", 1)[1].split("\n    }\n", 1)[0]
    names, found = {"word": json.dumps(state)}, {}
    for text in re.findall(r"json!\((\{.*?\})\)", body, re.DOTALL):
        for name, value in names.items():
            text = re.sub(rf"(?<=[ \[]){name}(?=[\]}},])", value, text)
        text = re.sub(r"(?<=\d)_(?=\d)", "", text)
        names.setdefault("shown", text)
        wire = json.loads(text)
        found[wire.get("result") or wire.get("kind")] = wire
    return found


def but(wire, **changed):
    """`wire` with fields it has `changed`: none is added."""
    assert changed.keys() <= wire.keys(), (changed, wire)
    return {**wire, **changed}


class FilesIn(unittest.TestCase):
    IN = pinned("a_file_in_is_answered_as_the_wire_says")
    HELD = pinned("a_file_that_waits_is_never_told_as_one_that_is_in", "waits")
    PLACED, ANSWERED, WAITS = IN["file_in_placed"], IN["file_answered"], HELD["file_in_waits"]
    ALLOW = {"action": "answer_file", "upload_id": "file-1", "give": True}

    def put(self, ended, *more, events=()):
        api, asked = asking(self.IN["file_in_begun"], self.IN["file_in_part_taken"], ended, *more)
        api.events = list(events)
        try:
            return api.put_file("key.txt", b"key"), asked[3:]
        except ApiError as failed:
            return str(failed).split(":")[0], asked[3:]

    def test_one_that_waits_is_given_a_yes_as_its_owner_would(self):
        came = self.IN["file_in"]
        events = [but(came, message_id="file-6", placed_as="0006-a.txt"), self.HELD["file_held"], came]
        self.assertEqual(self.put(self.WAITS, self.ANSWERED, events=events), ("0001-notes.txt", [self.ALLOW]))
        self.assertEqual(self.put(self.PLACED), ("0001-notes.txt", []))

    def test_a_yes_that_isnt_done_or_isnt_said_stops_it(self):
        self.assertEqual(self.put(self.WAITS, self.IN["file_in_refused"]),
                         ("file not answered for", [self.ALLOW]))
        self.assertEqual(self.put(self.WAITS, self.ANSWERED), ("nothing said where the file is", [self.ALLOW]))
        self.assertEqual(self.put(self.IN["file_in_refused"]), ("file not placed", []))

    def test_the_files_that_wait_are_listed_or_it_says_it_cant(self):
        # The last pinned has none, and leaves out that all were read.
        none, file = self.HELD["waiting_files"], self.WAITS["file"]
        listed = but(none, files=[file, but(file, upload_id="file-9")])
        api, asked = asking(listed, {**none, "unread": 1}, self.IN["file_in_refused"])
        self.assertEqual((api.files_waiting(), asked), (["file-1", "file-9"], [{"action": "list_waiting"}]))
        for _ in range(2):
            with self.assertRaises(ApiError):
                api.files_waiting()


class Spend(unittest.TestCase):
    def test_the_limit_replaces_the_months_and_keeps_the_others(self):
        api, asked = asking(usage({"monthly_spend_micro_usd": 100_000_000, "daily_tokens": 5}),
                            usage({"monthly_spend_micro_usd": 2_500_000, "daily_tokens": 5}))
        api.limit_spend(2_500_000)
        self.assertEqual(asked[1], {"action": "set_usage_limits",
                                    "limits": {"monthly_spend_micro_usd": 2_500_000, "daily_tokens": 5}})

    def test_a_limit_the_broker_didnt_take_stops_it(self):
        for second in (usage({"monthly_spend_micro_usd": 100_000_000}), usage({}),
                       {"result": "refused", "reason": "not_granted"}):
            api, _ = asking(usage(), second)
            with self.assertRaises(ApiError):
                api.limit_spend(2_500_000)

    def test_a_count_that_isnt_one_isnt_read(self):
        self.assertEqual(asking(usage(cost=7))[0].spent(), 7)
        for bad in (usage(counted=False), usage(limits_unread=True), usage(spent_unread=True),
                    {"result": "refused", "reason": "unavailable"}):
            with self.assertRaises(ApiError):
                asking(bad)[0].spent()

    def test_the_table_says_what_it_cost(self):
        fixture = fx.FIXTURES[0]
        outcome = {"pass": True, "broken": [], "seconds": 1.0, "model_calls": 2, "tool_calls": 1,
                   "calls_per_turn": [1, 0], "invalid_arguments": 0, "out_of_steps": False,
                   "tokens": {"input": 2000, "cached": 1500, "output": 30}}
        doc = results.new({"model": "m", "provider_model_id": "m", "server": "openai", "endpoint": "openai",
                           "context_window": None, "thinking": "default", "fits_machine": None},
                          {"version": "v"}, None, 2, "models", "openai")
        doc["fixtures"] = [results.fixture_entry(fixture, [outcome, dict(outcome)])]
        self.assertNotIn("cost", results.table(results.check(doc)))
        doc["cost_usd"] = 1.234567
        self.assertIn("It cost $1.23, as Hatchling counts it at list prices. The runs below read 4,000 tokens, 75% of "
                      "them from the provider's cache, and wrote 60.", results.table(results.check(doc)))
        # A results file from before costs were kept reads back.
        del doc["cost_usd"], outcome["tokens"]
        self.assertNotIn("cost", results.table(results.check(doc)))

    def test_a_reply_names_the_host_that_served_it(self):
        def stream(*events):
            return "".join(f"data: {json.dumps(e)}\n\n" for e in events).encode() + b"data: [DONE]\n\n"
        says = {"choices": [{"message": {"content": '"provider": "Elsewhere"'}}]}
        piece = {"choices": [{"delta": {"content": '"provider": "Elsewhere"'}}]}
        for body, name in ((json.dumps(dict(says, provider="Fireworks")).encode(), "Fireworks"),
                           (stream(piece, dict(piece, provider="Fireworks")), "Fireworks"),
                           (json.dumps(says).encode(), None), (stream(piece), None),
                           (json.dumps(dict(says, provider="")).encode(), None),
                           (json.dumps(dict(says, provider={"name": "x"})).encode(), None),
                           (json.dumps(dict(says, provider="A\n\x1b[2J host")).encode(), "A[2J host"),
                           (json.dumps(dict(says, provider="\n ")).encode(), None),
                           (json.dumps(dict(says, provider="x" * 999)).encode(), "x" * 80),
                           (b"", None), (None, None)):
            with self.subTest(body=body):
                self.assertEqual(wire.host(body), name)

    def test_the_calls_each_host_answered_are_counted_until_asked(self):
        from hatchling_bench.api import Api
        request = json.dumps(twin.wire_request("chat", [{"role": "user", "content": "x"}], {})).encode()
        probe = json.dumps({"tool_choice": "required"}).encode()

        def reply(**said):
            return json.dumps({"choices": [{"message": {"content": "Hi."}}], **said}).encode()
        kept = [(200, probe, reply(provider="Probed")), (429, request, reply(provider="Refused")),
                (200, request, reply(provider="A")), (200, request, reply(provider="B")),
                (200, request, reply(provider="A")), (200, request, reply()), (200, None, None), (None, request, None)]
        api = Api.__new__(Api)
        api.served, api.counted = collections.Counter(), {}
        api.ask = lambda action: {"result": "trace", "calls": [
            {"position": n, "status": status, "kept": reply is not None} for n, (status, _, reply) in enumerate(kept)]}
        api._call_body = lambda run, position, side: kept[position][1 if side == "request" else 2]
        api.trace("run")
        self.assertEqual(api.hosts(), {"A": 2, "B": 1, "not said": 2})
        self.assertEqual(api.hosts(), {}, "each run's own")
        self.assertEqual(api.counted, {"run": {"probes": 1, "replies": 0, "cached": 0}})

    def test_what_a_runs_replies_said_they_counted_is_kept(self):
        from hatchling_bench.api import Api
        request = json.dumps(twin.wire_request("chat", [{"role": "user", "content": "x"}], {})).encode()
        probe, said = json.dumps({"tool_choice": "required"}).encode(), {"prompt_tokens": 9, "completion_tokens": 2}
        cached = dict(said, prompt_tokens_details={"cached_tokens": 0})

        def reply(usage):
            return json.dumps({"choices": [{"message": {"content": "Hi."}}], "usage": usage}).encode()
        for why, kept, counted in (
                ("a probe's own don't count", [(probe, reply(cached)), (request, reply(said)), (request, reply(None))], (1, 1, 0)),
                ("a probe refused or cut off isn't taken for a call counted",
                 [(probe, b"{}", 429), (probe, None, None), (probe, reply(said)), (request, reply(said))], (1, 1, 0)),
                ("one that says its cache", [(request, reply(said)), (request, reply(cached))], (0, 2, 1)),
                ("none kept", [(request, None)], (0, 0, 0))):
            with self.subTest(why=why):
                api = Api.__new__(Api)
                api.served, api.counted = collections.Counter(), {}
                api.ask = lambda action: {"result": "trace", "calls": [
                    {"position": n, "status": (*call, 200)[2], "kept": True} for n, call in enumerate(kept)]}
                api._call_body = lambda run, position, side: kept[position][0 if side == "request" else 1]
                api.trace("run")
                self.assertEqual(tuple(api.counted["run"].values()), counted)

    def test_a_reply_says_its_tokens_or_doesnt(self):
        def stream(*events):
            return "".join(f"data: {json.dumps(e)}\n\n" for e in events).encode()
        piece, usage = {"choices": [{"delta": {"content": "Hi"}}]}, {"prompt_tokens": 9, "completion_tokens": 2}
        start = {"type": "message_start", "message": {"usage": {"input_tokens": 9, "cache_read_input_tokens": 0,
                                                                "output_tokens": 1}}}
        for why, body, says in (
                ("whole", stream(piece, dict(piece, usage=usage)), (True, False)),
                ("cut off before its usage", stream(piece), (False, False)),
                ("its cache too", stream(dict(piece, usage=dict(usage, prompt_tokens_details={"cached_tokens": 4}))), (True, True)),
                ("details that don't say it", stream(dict(piece, usage=dict(usage, prompt_tokens_details={}))), (True, False)),
                ("a message", stream(start, {"type": "message_stop"}), (True, True)),
                ("a message cut off", stream(start), (False, False)),
                ("a response", stream({"type": "response.completed", "response": {
                    "output": [], "usage": {"input_tokens": 9, "input_tokens_details": {"cached_tokens": 0}}}}), (True, True)),
                ("nothing read", stream(dict(piece, usage={"prompt_tokens": 0})), (False, False)),
                ("no reply", None, (False, False)), ("not one", b"<html>", (False, False))):
            with self.subTest(why=why):
                self.assertEqual(wire.says(body), says)

    def test_the_table_names_the_hosts_when_any_is_said(self):
        doc = results.new({"model": "m", "provider_model_id": "m", "server": "openrouter", "endpoint": "openrouter",
                           "context_window": None, "thinking": "default", "fits_machine": None},
                          {"version": "v"}, None, 2, "models", "openrouter")
        outcome = {"pass": True, "broken": [], "seconds": 1.0, "model_calls": 2, "tool_calls": 1,
                   "calls_per_turn": [1, 0], "invalid_arguments": 0, "out_of_steps": False}
        for each, said in (([{}, {}], None), ([{"hosts": {"not said": 4}}, {}], None),
                           ([{"hosts": {"B": 1, "A": 2}}, {"hosts": {"A": 3}}], "Calls answered by: A 5, B 1."),
                           ([{"hosts": {"A": 2, "not said": 1}}], "Calls answered by: A 2, not said 1."),
                           ([{"hosts": {"A|`*[b](c)": 1}}], r"Calls answered by: A\|\`\*\[b\](c) 1.")):
            with self.subTest(each=each):
                doc["fixtures"] = [results.fixture_entry(fx.FIXTURES[0], [dict(outcome, **h) for h in each])]
                table = results.table(results.check(doc))
                self.assertIn(said, table) if said else self.assertNotIn("answered by", table)

    def test_a_run_counts_its_replies_tokens_and_not_the_probes(self):
        _, phases = twin.play(fx.FIXTURES[0], "right")
        self.assertEqual(phases[0]["tokens"], {"input": 200, "cached": 0, "output": 32})
        with mock.patch.object(runner, "phase", side_effect=phases * 2):
            fixture = fx.select(ids=["tasks.kept_across_restart"])[0]
            outcome, _ = runner.run_fixture(mock.Mock(), mock.Mock(), fixture)
        self.assertEqual(outcome["tokens"], {"input": 400, "cached": 0, "output": 64}, "both messages'")


class TurnedAway(unittest.TestCase):
    """A run its provider, or the broker, ended by refusing its last call."""

    def outcome(self, status=200, **phase):
        _, phases = twin.play(fx.FIXTURES[0], "right")
        request = json.dumps(twin.wire_request("messages", [{"role": "user", "content": "x"}], {})).encode()
        read = tracing.read([{"status": 429, "request": request, "reply": b"{}"},
                             {"status": status, "request": request,
                              "reply": wire.write_reply("messages", answer("Hi."), 1, 1)[0]}], "x")
        with mock.patch.object(runner, "phase", return_value=dict(phases[0], refused=read["refused"], **phase)):
            return runner.run_fixture(mock.Mock(), mock.Mock(), fx.FIXTURES[0])[0]

    def test_it_is_said(self):
        self.assertEqual(self.outcome(429, answer=None, failed="busy")["provider_refused"], 429)
        # Still waiting to ask again when its time was up.
        self.assertEqual(self.outcome(429, answer=None, timed_out=True)["provider_refused"], 429)
        # Answered, or asked again and answered.
        self.assertIsNone(self.outcome(429)["provider_refused"])
        self.assertIsNone(self.outcome(200, answer=None, failed="x")["provider_refused"])
        self.assertIsNone(self.outcome(200, answer=None, timed_out=True)["provider_refused"])

    def test_calls_the_broker_held_back_are_counted(self):
        held = {"model_calls": 3, "model_calls_refused": 2}
        self.assertEqual(self.outcome(answer=None, failed="x", summary=held)["calls_held_back"], 2)
        self.assertEqual(self.outcome(summary=held)["calls_held_back"], 0)
        # By the run's own token budget, as the app says it: not by a limit.
        budget = "The agent used its token budget for one run before it finished, and didn't say where it got to."
        self.assertEqual(self.outcome(answer=None, failed=budget, summary=held)["calls_held_back"], 0)
        self.assertEqual(self.outcome(answer=None, failed="x", summary=None)["calls_held_back"], 0)


@unittest.skipIf(os.name != "posix", "the harness's command line imports the install module, Linux's")
class Runs(unittest.TestCase):
    OUTCOME = {"pass": True, "broken": [], "seconds": 1, "model_calls": 1, "tool_calls": 1,
               "calls_per_turn": [1], "invalid_arguments": 0, "out_of_steps": False,
               "provider_refused": None, "calls_held_back": 0}
    FAILED = dict(OUTCOME, broken=[{"rule": "answered", "why": ""}], **{"pass": False})

    def cli(self):
        from hatchling_bench import __main__ as cli
        return cli

    def test_a_paid_provider_needs_a_limit(self):
        cli = self.cli()

        def limit(hosted=None, spend=None, state=None, model="m"):
            return cli.spend_limit(cli.argparse.Namespace(hosted=hosted, spend_limit=spend, state=state, model=model))
        self.assertIsNone(limit())
        self.assertIsNone(limit("openrouter", model="nvidia/some:free"))
        self.assertEqual(limit("openai", 2.5), 2_500_000)
        self.assertEqual(limit("openrouter", 0.01), 10_000)
        for bad in (("openai",), ("anthropic",), ("openrouter",), ("openai", None, None, "m:free"), ("openai", 0.0), ("openai", -1.0), ("openai", float("nan")),
                    ("openai", 1001.0), ("openai", float("inf")), (None, 5.0, "/some/state")):
            with self.assertRaises(SystemExit, msg=bad):
                limit(*bad)

    def run_with(self, spent, limit=1.0, runs=3, outcomes=None, hosted="openai",
                 fixtures=("tasks.search", "tasks.cant_do"), phases=()):
        """`run` on a paid provider whose broker says `spent`, in turn, and
        whose runs come to `outcomes` (passes)."""
        cli, said, limited = self.cli(), list(spent), []
        came_to = iter(outcomes or [])
        self.slept = []

        class FakeApi:
            welcome = {"version": "test"}
            counted = {"chat@2": {"probes": 1, "replies": 2, "cached": 2}}

            def __init__(self, state):
                pass

            def limit_spend(self, micro):
                limited.append(micro)

            def spent(self):
                return said.pop(0)

            def hosts(self):
                return {"A host": 1}

            def close(self):
                pass

        class Control:
            state_dir = "unused"

            def version(self):
                return "test"

        with tempfile.TemporaryDirectory() as folder:
            out = os.path.join(folder, "r.json")
            args = cli.argparse.Namespace(
                state=None, hosted=hosted, endpoint="http://m", model="m", out=out, runs=runs, wait=1, dump=None, keep=True,
                provider_model_id=None, server="openai", context_window=None, thinking="default", fits_machine=None,
                spend_limit=limit)
            with mock.patch.object(cli, "open_install", return_value=Control()), \
                    mock.patch.object(cli, "Api", FakeApi), \
                    mock.patch.object(cli, "chosen", return_value=[fx.select(ids=[i])[0] for i in fixtures]), \
                    mock.patch.object(cli, "run_fixture", side_effect=lambda *a, **k: (
                        dict(next(came_to, self.OUTCOME)), list(phases))) as ran, \
                    mock.patch.object(cli, "prepare", return_value="a1b2c3"), mock.patch.object(cli, "tidy"), \
                    mock.patch.object(cli.time, "sleep", side_effect=self.slept.append), \
                    mock.patch.object(cli, "harness_commit", return_value=None), mock.patch.object(cli, "say"):
                code = cli.cmd_run(args)
            return code, results.load(out), ran.call_count, limited

    def test_it_stops_at_the_limit_and_the_run_that_reached_it_isnt_counted(self):
        code, doc, ran, limited = self.run_with([0, 400_000, 1_000_000])
        self.assertEqual((code, ran, limited), (1, 2, [1_000_000]))
        self.assertEqual([(e["id"], e["runs"]) for e in doc["fixtures"]], [("tasks.search", 1)])
        self.assertIn("the spend limit of $1.00 was reached", doc["stopped"])
        self.assertEqual(doc["cost_usd"], 1.0)
        self.assertEqual(doc["fixtures"][0]["outcomes"][0]["cost_usd"], 0.4)

    def test_each_run_keeps_the_hosts_that_answered_it(self):
        _, doc, *_ = self.run_with([0] * 5, runs=2)
        self.assertEqual([o["hosts"] for e in doc["fixtures"] for o in e["outcomes"]], [{"A host": 1}] * 4)

    def test_a_coding_runs_task_is_measured_by_what_its_own_replies_said(self):
        tokens = {"input": 90, "cached": 80, "output": 7}
        task = {"run": "chat@2", "seconds": 4, "summary": {"model_calls": 3}, "tokens": tokens}
        for run, known in (("chat@2", tokens), ("chat@3", dict.fromkeys(tokens))):
            _, doc, *_ = self.run_with([0] * 3, runs=1, fixtures=("coding.last_page",),
                                       phases=[{}, dict(task, run=run), {}, {}])
            self.assertEqual(doc["fixtures"][0]["outcomes"][0]["task"]["tokens"], known)

    def test_the_selftest_says_what_a_task_didnt_come_to_know(self):
        from hatchling_bench import coding
        known = {"task": {"tokens": {"input": 9, "cached": 0, "output": 2}}}
        uncached = {"task": {"tokens": {"input": 9, "cached": None, "output": 2}}}
        none = {"task": {"tokens": dict.fromkeys(("input", "cached", "output"))}}
        for outcome, api, unknown in ((known, "messages", []), (uncached, "messages", ["had cached"]),
                                      (uncached, "chat-completions", []), (none, "chat-completions", ["read", "wrote"]),
                                      ({}, "messages", [])):
            self.assertEqual(coding.unknown(outcome, api), unknown)

    def test_under_the_limit_every_run_is_counted_at_its_own_cost(self):
        code, doc, ran, _ = self.run_with([0, 100_000, 300_000, 300_000, 999_999], runs=2)
        self.assertEqual((code, ran, doc["stopped"]), (0, 4, None))
        self.assertEqual([o["cost_usd"] for e in doc["fixtures"] for o in e["outcomes"]], [0.1, 0.2, 0.0, 0.699999])
        self.assertEqual(doc["cost_usd"], 0.999999)

    def test_a_run_the_provider_turned_away_is_run_again(self):
        away = dict(self.FAILED, provider_refused=429)
        code, doc, ran, _ = self.run_with([0] * 9, runs=2, outcomes=[away, away, self.OUTCOME, away, away])
        self.assertEqual((code, ran, doc["stopped"]), (0, 8, None))
        self.assertEqual([(e["runs"], e["passes"]) for e in doc["fixtures"]], [(2, 2), (2, 2)])
        self.assertEqual(self.slept, [60] * 4)

    def test_a_provider_that_goes_on_refusing_stops_it(self):
        away = dict(self.FAILED, provider_refused=400)
        code, doc, ran, _ = self.run_with([0] * 9, runs=2, outcomes=[self.OUTCOME, away, away, away])
        self.assertEqual((code, ran), (1, 4))
        self.assertIn("openai refused 3 runs in a row, the last with 400", doc["stopped"])
        self.assertEqual([(e["id"], e["runs"], e["passes"]) for e in doc["fixtures"]], [("tasks.search", 1, 1)])

    def test_a_server_on_this_machine_that_fails_is_the_models_failing(self):
        """A local server can fail on what its model wrote."""
        code, doc, ran, _ = self.run_with([], limit=None, hosted=None, runs=1,
                                          outcomes=[dict(self.FAILED, provider_refused=500)])
        self.assertEqual((code, ran, doc["cost_usd"]), (0, 2, None))
        self.assertEqual([(e["runs"], e["passes"]) for e in doc["fixtures"]], [(1, 0), (1, 1)])

    def test_calls_held_back_near_the_limit_stop_it(self):
        held = dict(self.FAILED, calls_held_back=1)
        code, doc, ran, _ = self.run_with([0, 4_000_000, 5_000_000], limit=10.0, outcomes=[held, held])
        self.assertEqual((code, ran, doc["cost_usd"]), (1, 2, 5.0))
        self.assertEqual([e["runs"] for e in doc["fixtures"]], [1], "far from the limit, it's the run's own budget")
        self.assertIn("the spend limit of $10.00 was reached", doc["stopped"])

    def test_the_month_turning_stops_it(self):
        code, doc, _, _ = self.run_with([300_000, 700_000, 100_000])
        self.assertEqual((code, doc["cost_usd"]), (1, 0.4))
        self.assertIn("the month turned", doc["stopped"])

    def test_the_longest_fixture_runs_last(self):
        _, doc, _, _ = self.run_with([0] * 99, runs=1, fixtures=["tasks.out_of_steps", "tasks.search"])
        self.assertEqual([e["id"] for e in doc["fixtures"]], ["tasks.search", "tasks.out_of_steps"])

    def selftest(self, spoken, api="messages"):
        """`selftest --api`, whose runs speak `spoken` to the stand-in."""
        cli, fixture = self.cli(), fx.FIXTURES[0]
        control = mock.Mock(state_dir="unused", always={}, version=lambda: "test")

        def run_fixture(_api, _control, fixture, standin, variant, wait, nonce=None):
            standin.spoken |= spoken
            broken = [] if variant == "right" else [{"rule": r, "why": ""} for r in fixture.breaks]
            return dict(self.OUTCOME, broken=broken, **{"pass": not broken}), []

        with tempfile.TemporaryDirectory() as folder:
            args = cli.argparse.Namespace(state=None, hosted=None, out=os.path.join(folder, "r.json"), wait=1, dump=None,
                                          keep=True, port=0, api=api)
            with mock.patch.object(cli, "open_install", return_value=control), mock.patch.object(cli, "Api"), \
                    mock.patch.object(cli, "chosen", return_value=[fixture]), \
                    mock.patch.object(cli, "run_fixture", side_effect=run_fixture), \
                    mock.patch.object(cli, "harness_commit", return_value=None), mock.patch.object(cli, "say"):
                return cli.cmd_selftest(args), control

    def test_the_self_test_is_of_the_api_it_names(self):
        code, control = self.selftest({"messages"})
        self.assertEqual((code, control.always), (0, {"HATCHLING_SCHEDULER_MODEL_API": "messages"}))
        control.configure.assert_called_once_with({})
        self.assertEqual(self.selftest({"chat-completions"})[0], 1)
        self.assertEqual(self.selftest({"messages", "chat-completions"})[0], 1)
        self.assertEqual(self.selftest(set())[0], 1)
        code, control = self.selftest({"chat-completions"}, "chat-completions")
        self.assertEqual((code, control.always), (0, {}))
        control.configure.assert_not_called()
        cli = self.cli()
        with self.assertRaises(SystemExit):
            cli.cmd_selftest(cli.argparse.Namespace(state="/some/state", api="responses"))

    def test_settings_it_always_runs_under_outlast_a_fixtures(self):
        from hatchling_bench import install
        with tempfile.TemporaryDirectory() as folder:
            env = os.path.join(folder, "hatchling.env")
            with open(env, "wb") as file:
                file.write(b"HATCHLING_MODEL=m\n")
            done = install.Install.__new__(install.Install)
            done.installed_settings = None
            done.always = {"HATCHLING_SCHEDULER_MODEL_API": "messages"}
            with mock.patch.object(install, "ENV", env), mock.patch.object(install.Install, "restart"):
                for settings in ({"HATCHLING_WEB": "sites"}, {}):
                    done.configure(settings)
                    with open(env, "rb") as file:
                        body = file.read()
                    self.assertIn(b"\nHATCHLING_SCHEDULER_MODEL_API=messages\n", body)
                    self.assertEqual(b"HATCHLING_WEB=sites" in body, bool(settings))
            self.assertEqual(install.Install.always, {})


if __name__ == "__main__":
    unittest.main()
