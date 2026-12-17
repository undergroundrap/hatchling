"""A scripted stand-in model, for proving the harness's own checkers.

It speaks enough of each API an agent run may speak (`wire`: chat
completions, Anthropic's Messages and OpenAI's Responses) for one, as
docs/examples/stand-in-model.py does, and answers from a script: the
fixture under test sets one that does the task right, or one that makes
exactly that fixture's mistake. Nothing here is a model, and no fixture's
score in a published table comes from it.

A script is a list of moves, one per model turn of the run, each a
function of what the run has seen so far (`Seen`) that returns `call(...)`
or `answer(...)`. Past its last move it repeats the last. On a run's last
step it plays `last` instead.
"""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from . import trace as tracing
from . import wire

# What each of the agent's notes on a run's last step says, whether it's out
# of steps, tokens, time or room (hatchling-agent's cell.rs). Chat
# completions is then offered no tools; the others are offered the run's
# again, so only the note says.
LAST_STEP = "you have no tool calls left in this reply"
# Where each API's calls go.
PATHS = {"/v1/chat/completions": "chat-completions", "/v1/messages": "messages", "/v1/responses": "responses"}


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
            if message.get("role") == "user" and self.task in wire.text_of(message.get("content")):
                start = index + 1
        if start is None:
            return answer("I'm the harness's stand-in model; this request isn't the fixture's.")
        turn, results, pending, noted = 0, [], {}, False
        for message in messages[start:]:
            if message.get("role") == "user":
                noted = noted or LAST_STEP in wire.text_of(message.get("content"))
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
        seen = Seen(results, last_step=noted or not offered_tools)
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
        # Words to look for in what a run was asked, and how many requests
        # of such runs there were.
        self.watch, self.watched = None, 0
        self.requests = 0
        self.spoken = set()  # the APIs asked for
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path.rstrip("/") != "/v1/models":
                    self.send_error(404)
                    return
                self._json({"object": "list", "data": [{"id": "stand-in", "object": "model"}]})

            def do_POST(self):
                # Read even to refuse it: on Windows, closing with it unread can drop the reply.
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                api = PATHS.get(self.path.rstrip("/"))
                if api is None:
                    self.send_error(404)
                    return
                request = json.loads(body)
                outer.requests += 1
                outer.spoken.add(api)
                self._send(*wire.write_reply(api, outer.move(request), outer.requests, max(1, len(body) // 4)))

            def _json(self, obj):
                self._send(json.dumps(obj).encode(), "application/json")

            def _send(self, data, kind):
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, fmt, *args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def move(self, request):
        """What the stand-in does, asked `request`."""
        tools = wire.tools_of(request)
        if tools and self.watch and any(m.get("role") == "user" and self.watch in wire.text_of(m.get("content"))
                                        for m in wire.conversation(request)):
            self.watched += 1
        if tools and wire.is_probe(request):
            # The agent's check that the model calls tools: call the first.
            return call((next(iter(tools)), {"ready": True}))
        if self.script is None:
            return answer("I'm the harness's stand-in model, with no script set.")
        return self.script.reply(wire.conversation(request), tools)

    def close(self):
        self.server.shutdown()
        self.server.server_close()
