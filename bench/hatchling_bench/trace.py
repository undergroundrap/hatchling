"""What a run did, read from its model trace.

The broker keeps each model call as it forwarded it (docs/model-trace.md).
The last request holds the run's whole exchange with its model: each
tool call the model made, with its arguments as the model wrote them, and
each result the agent gave back, wrapped as

    <tool_result tool="NAME" status="ok|error">
    {JSON}
    </tool_result>

Each reply says what the model asked for at that turn, the last one its
answer. A reply streamed in (server-sent events) is put back together.
Nothing here trusts the agent's own account: these are the calls as the
broker saw them go by.
"""
import json
import re

RESULT = re.compile(r'\A<tool_result tool="([^"]*)" status="(ok|error)">\n(.*)\n</tool_result>\n', re.S)


def parse_json(body):
    try:
        return json.loads(body)
    except (TypeError, ValueError):
        return None


def is_probe(body):
    """Whether a request is the agent's capability probe: the one request
    that requires a tool call (hatchling-model's `probe_body`)."""
    request = parse_json(body) if body is not None else None
    return isinstance(request, dict) and request.get("tool_choice") == "required"


def parse_reply(body):
    """A reply's text, its tool calls as (name, arguments as written), and
    its usage; from one JSON body or a stream of chunks. None when the
    body is neither."""
    if body is None:
        return None
    whole = parse_json(body)
    if isinstance(whole, dict) and whole.get("choices") is not None:
        message = (whole["choices"] or [{}])[0].get("message") or {}
        calls = [((c.get("function") or {}).get("name"), (c.get("function") or {}).get("arguments") or "")
                 for c in message.get("tool_calls") or []]
        return {"text": message.get("content"), "calls": calls, "usage": whole.get("usage")}
    text, calls, usage, any_chunk = [], {}, None, False
    for line in body.decode("utf-8", "replace").splitlines():
        if not line.startswith("data:"):
            continue
        data = line[5:].strip()
        if data == "[DONE]":
            continue
        chunk = parse_json(data)
        if not isinstance(chunk, dict):
            continue
        any_chunk = True
        usage = chunk.get("usage") or usage
        for choice in chunk.get("choices") or []:
            delta = choice.get("delta") or {}
            if delta.get("content"):
                text.append(delta["content"])
            for call in delta.get("tool_calls") or []:
                # A server that leaves out `index` starts each call with
                # its id, and continues it without one.
                index = call.get("index")
                if index is None:
                    index = len(calls) if call.get("id") or not calls else max(calls)
                slot = calls.setdefault(index, {"name": "", "arguments": ""})
                function = call.get("function") or {}
                slot["name"] += function.get("name") or ""
                slot["arguments"] += function.get("arguments") or ""
    if not any_chunk:
        return None
    return {"text": "".join(text) or None,
            "calls": [(calls[i]["name"], calls[i]["arguments"]) for i in sorted(calls)], "usage": usage}


def parse_result(content):
    """A tool result's tool, status and output (its JSON, or its text when
    it isn't JSON); None for content that isn't a wrapped result."""
    if not isinstance(content, str):
        return None
    match = RESULT.match(content)
    if not match:
        return None
    output = parse_json(match.group(3))
    return match.group(1), match.group(2), output if output is not None else match.group(3)


def arguments(raw):
    """The arguments the model wrote, as an object, or None when they
    aren't a JSON object."""
    value = parse_json(raw) if isinstance(raw, str) else raw
    return value if isinstance(value, dict) else None


def read(calls, task):
    """A run's exchange from its trace: `calls` as `Api.trace` returns them,
    for the message `task` the run answered.

    Returns:
      tools: the tools offered at the first call, by name, with schemas;
      calls: each tool call, in order: `name`, `raw` arguments, `args`
             (an object, or None), `status` ("ok", "error", or None when
             nothing ran it), `output`, and the `turn` it was asked in;
      turns: how many tool calls each model reply asked for;
      replies: the model calls with a reply read;
      kept: whether every call's bodies were kept.
    """
    out = {"tools": {}, "calls": [], "turns": [], "replies": 0, "kept": True}
    requests = []
    for call in calls:
        # The capability probe the agent sends before a task (when the
        # broker hasn't seen the model pass it lately) isn't the task.
        if call.get("probe"):
            continue
        request = parse_json(call.get("request")) if call.get("request") is not None else None
        if request is None and call.get("request_read", True) and call.get("kept", True):
            out["kept"] = False
        requests.append(request)
        # A refusal or a server error (a 429 the agent waited out, say),
        # or no reply at all: nothing the model said.
        status = call.get("status", 200)
        if status is None or not 200 <= status < 300:
            continue
        reply = parse_reply(call.get("reply"))
        if reply is None:
            out["kept"] = False
            continue
        out["replies"] += 1
        out["turns"].append(len(reply["calls"]))
    first = next((r for r in requests if isinstance(r, dict)), None)
    if first:
        for tool in first.get("tools") or []:
            function = tool.get("function") or {}
            if function.get("name"):
                out["tools"][function["name"]] = function.get("parameters") or {}
    last = next((r for r in reversed(requests) if isinstance(r, dict)), None)
    if last is None:
        return out
    messages = last.get("messages") or []
    # This run's part: after the person's message it answers. (A note
    # the agent is given partway, as on its last step, is a user message
    # too, so it isn't simply the last one.)
    start = max((i for i, m in enumerate(messages)
                 if m.get("role") == "user" and task in _text(m.get("content"))), default=-1) + 1
    turn = 0
    pending = {}
    for message in messages[start:]:
        if message.get("role") == "assistant" and message.get("tool_calls"):
            for call in message["tool_calls"]:
                function = call.get("function") or {}
                entry = {"name": function.get("name"), "raw": function.get("arguments") or "",
                         "args": arguments(function.get("arguments") or ""), "status": None,
                         "output": None, "turn": turn}
                out["calls"].append(entry)
                pending[call.get("id")] = entry
            turn += 1
        elif message.get("role") == "tool":
            entry = pending.pop(message.get("tool_call_id"), None)
            result = parse_result(message.get("content"))
            if entry is not None and result is not None:
                entry["status"], entry["output"] = result[1], result[2]
    # The last reply's calls, if it asked for any, were never run.
    final = parse_reply(calls[-1].get("reply")) if calls else None
    if final and final["calls"]:
        for name, raw in final["calls"]:
            out["calls"].append({"name": name, "raw": raw, "args": arguments(raw), "status": None,
                                 "output": None, "turn": turn})
    return out


def _text(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(part.get("text", "") for part in content if isinstance(part, dict))
    return ""


def schema_problems(args, schema):
    """Why `args` don't meet a tool's parameter schema (the subset the
    agent's tools use: an object's required and known properties, types,
    enums), as sentences; none when they do."""
    if args is None:
        return ["the arguments aren't a JSON object"]
    problems = []
    props = schema.get("properties") or {}
    for name in schema.get("required") or []:
        if name not in args:
            problems.append(f"missing required `{name}`")
    for name, value in args.items():
        spec = props.get(name)
        if spec is None:
            if schema.get("additionalProperties") is False:
                problems.append(f"unknown argument `{name}`")
            continue
        problems += [f"`{name}`: {p}" for p in _value_problems(value, spec)]
    return problems


TYPES = {"string": str, "boolean": bool, "object": dict, "array": list}


def _value_problems(value, spec):
    kinds = spec.get("type")
    kinds = kinds if isinstance(kinds, list) else [kinds] if kinds else []
    if kinds:
        def fits(kind):
            if kind == "integer":
                return isinstance(value, int) and not isinstance(value, bool)
            if kind == "number":
                return isinstance(value, (int, float)) and not isinstance(value, bool)
            if kind == "null":
                return value is None
            return isinstance(value, TYPES.get(kind, object))
        if not any(fits(kind) for kind in kinds):
            return [f"is {type(value).__name__}, not {'/'.join(kinds)}"]
    if "enum" in spec and value not in spec["enum"]:
        return [f"{value!r} isn't one of {spec['enum']}"]
    return []
