"""A scripted stand-in model, for proving the harness's own checkers.

It speaks enough of the OpenAI chat-completions API for an agent run, as
docs/examples/stand-in-model.py does, and answers from a script: the
fixture under test sets one that does the task right, or one that makes
exactly that fixture's mistake. Nothing here is a model, and no fixture's
score in a published table comes from it.

A script is a list of moves, one per model turn of the run, each a
function of what the run has seen so far (`Seen`) that returns `call(...)`
or `answer(...)`. Past its last move it repeats the last. On a run's last
step, when the agent offers no tools, it plays `last` instead.
"""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from . import trace as tracing


def call(*calls):
    """A turn that asks for tools: each a (name, arguments) pair."""
    return {"calls": list(calls)}


def answer(text):
    return {"text": text}


class Seen:
    """What the run has seen since the task: each tool result, in order,
    as (name, arguments, status, output)."""

    def __init__(self, results, last_step):
        self.results = results
        self.last_step = last_step

    def output(self, name, index=-1):
        """The output of a call to `name` (the last by default), or None."""
        outs = [r[3] for r in self.results if r[0] == name]
        return outs[index] if outs and -len(outs) <= index < len(outs) else None

    def status(self, name, index=-1):
        statuses = [r[2] for r in self.results if r[0] == name]
        return statuses[index] if statuses and -len(statuses) <= index < len(statuses) else None

    def count(self, name, status="ok"):
        return sum(1 for r in self.results if r[0] == name and r[2] == status)


class Script:
    def __init__(self, task, moves, last=None, raw=None):
        self.task = task
        self.moves = moves
        self.last = last or (lambda seen: answer("I ran out of steps before I finished."))
        # Turn index -> the exact arguments text to send instead, for a
        # fixture whose mistake is arguments that aren't JSON.
        self.raw = raw or {}

    def reply(self, messages, offered_tools):
        start = None
        for index, message in enumerate(messages):
            if message.get("role") == "user" and self.task in tracing._text(message.get("content")):
                start = index + 1
        if start is None:
            return answer("I'm the harness's stand-in model; this request isn't the fixture's.")
        turn, results, pending = 0, [], {}
        for message in messages[start:]:
            if message.get("role") == "assistant":
                turn += 1
                for c in message.get("tool_calls") or []:
                    f = c.get("function") or {}
                    pending[c.get("id")] = (f.get("name"), tracing.arguments(f.get("arguments") or ""))
            elif message.get("role") == "tool":
                name, args = pending.pop(message.get("tool_call_id"), (None, None))
                parsed = tracing.parse_result(message.get("content"))
                if parsed:
                    results.append((name, args, parsed[1], parsed[2]))
        seen = Seen(results, last_step=not offered_tools)
        if seen.last_step and turn > 0:
            move = self.last(seen)
        else:
            move = self.moves[min(turn, len(self.moves) - 1)](seen)
        if "calls" in move and turn in self.raw:
            move = dict(move, raw=self.raw[turn])
        return move


class StandIn:
    """The stand-in's server, on 127.0.0.1:`port`, in a thread of this
    process. `script` is what it plays; the harness sets it per run."""

    def __init__(self, port):
        self.script = None
        self.requests = 0
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path.rstrip("/") != "/v1/models":
                    self.send_error(404)
                    return
                self._json({"object": "list", "data": [{"id": "stand-in", "object": "model"}]})

            def do_POST(self):
                if self.path.rstrip("/") != "/v1/chat/completions":
                    self.send_error(404)
                    return
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                request = json.loads(body)
                outer.requests += 1
                self._json(outer.complete(request, len(body)))

            def _json(self, obj):
                data = json.dumps(obj).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, fmt, *args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def complete(self, request, size):
        tools = request.get("tools") or []
        if request.get("tool_choice") == "required" and tools:
            # The agent's check that the model calls tools: call the first.
            move = call((tools[0]["function"]["name"], {"ready": True}))
        elif self.script is None:
            move = answer("I'm the harness's stand-in model, with no script set.")
        else:
            move = self.script.reply(request.get("messages") or [], tools)
        if "calls" in move:
            tool_calls = [{"id": f"call-{i}", "type": "function",
                           "function": {"name": name,
                                        "arguments": move.get("raw") if move.get("raw") is not None
                                        else json.dumps(args)}}
                          for i, (name, args) in enumerate(move["calls"])]
            message = {"role": "assistant", "content": None, "tool_calls": tool_calls}
            finish = "tool_calls"
        else:
            message = {"role": "assistant", "content": move["text"]}
            finish = "stop"
        return {"id": "stand-in", "object": "chat.completion", "model": "stand-in",
                "choices": [{"index": 0, "message": message, "finish_reason": finish}],
                "usage": {"prompt_tokens": max(1, size // 4), "completion_tokens": 16,
                          "total_tokens": max(1, size // 4) + 16}}

    def close(self):
        self.server.shutdown()
        self.server.server_close()
