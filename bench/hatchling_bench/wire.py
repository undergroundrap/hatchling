"""The three model APIs an agent run may speak, read as one.

Hatchling speaks chat completions to OpenRouter and to a model on the
machine, Anthropic's Messages API, and OpenAI's Responses API (WO-066).
The trace keeps each call as it went, so a run on one of them reads
nothing like a run on another. Here a request becomes its tools and its
conversation in chat completions' shape, whichever API it was for, and a
reply becomes its text, its calls and its usage. The checkers and the
stand-in's scripts read only that.

It also writes the stand-in's replies in each API's form, streamed as the
agent asks for them.
"""
import json

APIS = ("chat-completions", "messages", "responses")

# The capability probe's one tool (hatchling-prompt's `PROBE_TOOL`).
PROBE_TOOL = "hatchling_capability_probe"


def parse_json(body):
    try:
        return json.loads(body)
    except (TypeError, ValueError):
        return None


def text_of(content):
    """The text a message's content says: a string, or its text parts."""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(part.get("text") or "" for part in content if isinstance(part, dict)
                       and part.get("type") in (None, "text", "input_text", "output_text"))
    return ""


# -- a request -------------------------------------------------------------


def api_of(request):
    """Which API `request` (a parsed body) is for, by what only it has."""
    if "input" in request:
        return "responses"
    if "system" in request or "thinking" in request or any(
            isinstance(tool, dict) and "input_schema" in tool for tool in request.get("tools") or []):
        return "messages"
    return "chat-completions"


def tools_of(request):
    """The tools `request` offers, by name, each its parameters' schema."""
    tools = {}
    for tool in request.get("tools") or []:
        if not isinstance(tool, dict):
            continue
        described = tool.get("function") if isinstance(tool.get("function"), dict) else tool
        if described.get("name"):
            tools[described["name"]] = described.get("parameters") or described.get("input_schema") or {}
    return tools


def conversation(request):
    """`request`'s conversation as chat completions' messages: each turn of
    tool calls one assistant message, each call's result a tool message."""
    api = api_of(request)
    if api == "responses":
        return _from_responses(request.get("input"))
    messages = [m for m in request.get("messages") or [] if isinstance(m, dict)]
    return _from_messages(messages) if api == "messages" else messages


def _call(call_id, name, arguments):
    return {"id": call_id, "type": "function", "function": {"name": name, "arguments": arguments}}


def _from_messages(messages):
    out = []
    for message in messages:
        content = message.get("content")
        blocks = [b for b in content if isinstance(b, dict)] if isinstance(content, list) else []
        said = text_of(content)
        if message.get("role") == "assistant":
            calls = [_call(b.get("id"), b.get("name"), json.dumps(b.get("input"), ensure_ascii=False))
                     for b in blocks if b.get("type") == "tool_use"]
            out.append({"role": "assistant", "content": said or None, **({"tool_calls": calls} if calls else {})})
            continue
        # The API joins a turn's results and what's said after them.
        out += [{"role": "tool", "tool_call_id": b.get("tool_use_id"), "content": text_of(b.get("content"))}
                for b in blocks if b.get("type") == "tool_result"]
        if said:
            out.append({"role": message.get("role"), "content": said})
    return out


def _from_responses(items):
    if isinstance(items, str):
        return [{"role": "user", "content": items}]
    out, turn = [], None  # the assistant turn its items are still joining
    for item in items or []:
        if not isinstance(item, dict):
            continue
        kind = item.get("type") or "message"
        if kind == "function_call_output":
            turn = None
            out.append({"role": "tool", "tool_call_id": item.get("call_id"), "content": text_of(item.get("output"))})
            continue
        if kind == "message" and item.get("role") != "assistant":
            turn = None
            out.append({"role": item.get("role"), "content": text_of(item.get("content"))})
            continue
        if kind not in ("message", "function_call", "reasoning"):
            continue
        if turn is None:
            turn = {"role": "assistant", "content": None}
            out.append(turn)
        if kind == "function_call":
            turn.setdefault("tool_calls", []).append(
                _call(item.get("call_id"), item.get("name"), item.get("arguments") or ""))
        elif kind == "message":
            turn["content"] = (turn["content"] or "") + text_of(item.get("content"))
    return out


def is_probe(request):
    """Whether `request` is the agent's capability probe: the one that
    offers only the probe's tool. Chat completions' also requires a call,
    which no other request does."""
    return isinstance(request, dict) and (request.get("tool_choice") == "required"
                                          or list(tools_of(request)) == [PROBE_TOOL])


# -- a reply ---------------------------------------------------------------


def parse_reply(body):
    """A reply's `text`, its tool `calls` as (name, arguments as written),
    and its `usage` as sent; from one JSON body or a stream, of any of the
    APIs. None when the body is none of them."""
    if body is None:
        return None
    whole = parse_json(body)
    if isinstance(whole, dict):
        if whole.get("choices") is not None:
            return _whole_chat(whole)
        if whole.get("type") == "message" and isinstance(whole.get("content"), list):
            return _whole_message(whole)
        if isinstance(whole.get("output"), list):
            return _whole_response(whole)
        return None
    events = _events(body)
    kinds = {e.get("type") for e in events}
    if "message_start" in kinds:
        return _streamed_message(events)
    if any(isinstance(kind, str) and kind.startswith("response.") for kind in kinds):
        return _streamed_response(events)
    return _streamed_chat(events)


# How much of a host's name is kept.
HOST_SAID = 80


def host(body):
    """Who served a reply, as a service that passes calls on to others
    names them in it (OpenRouter's `provider`): what of it prints, in
    part. None when it doesn't say."""
    if body is None:
        return None
    whole = parse_json(body)
    for said in [whole] if isinstance(whole, dict) else _events(body):
        name = said.get("provider")
        name = "".join(c for c in name if c.isprintable()).strip()[:HOST_SAID] if isinstance(name, str) else ""
        if name:
            return name
    return None


def _events(body):
    """Each event's `data` in a stream, those that are JSON objects."""
    out = []
    for line in body.decode("utf-8", "replace").splitlines():
        if line.startswith("data:"):
            event = parse_json(line[5:].strip())
            if isinstance(event, dict):
                out.append(event)
    return out


def _whole_chat(whole):
    message = (whole["choices"] or [{}])[0].get("message") or {}
    calls = [((c.get("function") or {}).get("name"), (c.get("function") or {}).get("arguments") or "")
             for c in message.get("tool_calls") or []]
    return {"text": message.get("content"), "calls": calls, "usage": whole.get("usage")}


def _whole_message(whole):
    blocks = [b for b in whole["content"] if isinstance(b, dict)]
    return {"text": text_of(blocks) or None, "usage": whole.get("usage"),
            "calls": [(b.get("name"), json.dumps(b.get("input"), ensure_ascii=False))
                      for b in blocks if b.get("type") == "tool_use"]}


def _whole_response(whole):
    items = [i for i in whole["output"] if isinstance(i, dict)]
    text = "".join(text_of(i.get("content")) for i in items if i.get("type") == "message")
    return {"text": text or None, "usage": whole.get("usage"),
            "calls": [(i.get("name"), i.get("arguments") or "") for i in items if i.get("type") == "function_call"]}


# A stream that stopped short says nothing the agent acted on: no calls, no
# answer. What it counted still counts.
def _unfinished(usage):
    return {"text": None, "calls": [], "usage": usage}


def _streamed_chat(events):
    text, calls, usage = [], {}, None
    for chunk in events:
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
    if not events:
        return None
    return {"text": "".join(text) or None,
            "calls": [(calls[i]["name"], calls[i]["arguments"]) for i in sorted(calls)], "usage": usage}


def _streamed_message(events):
    blocks, usage, ended = {}, {}, False
    for event in events:
        kind = event.get("type")
        if kind == "message_start":
            usage.update((event.get("message") or {}).get("usage") or {})
        elif kind == "content_block_start":
            blocks[event.get("index")] = dict(event.get("content_block") or {}, written="")
        elif kind == "content_block_delta" and event.get("index") in blocks:
            block, delta = blocks[event["index"]], event.get("delta") or {}
            if delta.get("type") == "text_delta":
                block["text"] = (block.get("text") or "") + (delta.get("text") or "")
            elif delta.get("type") == "input_json_delta":
                block["written"] += delta.get("partial_json") or ""
        elif kind == "message_delta":
            # Counts here are the totals so far.
            usage.update({k: v for k, v in (event.get("usage") or {}).items() if v is not None})
        elif kind == "message_stop":
            ended = True
    if not ended:
        return _unfinished(usage)
    ordered = [blocks[i] for i in sorted(blocks)]
    return {"text": text_of(ordered) or None, "usage": usage,
            # A call with no arguments streams none: its input is as it started.
            "calls": [(b.get("name"), b["written"] or json.dumps(b.get("input") or {}))
                      for b in ordered if b.get("type") == "tool_use"]}


def _streamed_response(events):
    items, end = {}, None
    for event in events:
        kind = event.get("type")
        if kind == "response.output_item.done":
            items[event.get("output_index")] = event.get("item") or {}
        elif kind in ("response.completed", "response.incomplete"):
            end = event.get("response") or {}
    if end is None:
        return _unfinished(None)
    # An item's own end says it whole; the stream's end may leave it out.
    return _whole_response({"output": [items[i] for i in sorted(items)], "usage": end.get("usage")})


def tokens(usage):
    """What a reply's `usage` counted: the tokens it read (`input`, cached
    ones counted in), how many of those came from the provider's cache
    (`cached`), and those it wrote (`output`)."""
    usage = usage if isinstance(usage, dict) else {}

    def count(value):
        return value if isinstance(value, int) and not isinstance(value, bool) and value > 0 else 0

    def detail(name):
        details = usage.get(name)
        return count(details.get("cached_tokens")) if isinstance(details, dict) else 0

    if "prompt_tokens" in usage or "completion_tokens" in usage:
        return {"input": count(usage.get("prompt_tokens")), "cached": detail("prompt_tokens_details"),
                "output": count(usage.get("completion_tokens"))}
    read = count(usage.get("cache_read_input_tokens"))
    # Messages counts what it read from its cache, or wrote to it, apart.
    return {"input": count(usage.get("input_tokens")) + read + count(usage.get("cache_creation_input_tokens")),
            "cached": read + detail("input_tokens_details"), "output": count(usage.get("output_tokens"))}


def says(body):
    """Whether a reply's body says what it read and wrote, and whether it
    says how much of that came from the provider's cache: a stream cut off
    before its end says the first of neither."""
    usage = (parse_reply(body) or {}).get("usage")
    if not isinstance(usage, dict) or not tokens(usage)["input"]:
        return False, False
    kinds = {event.get("type") for event in _events(body)}
    if "message_start" in kinds and "message_stop" not in kinds:
        return False, False
    details = [usage.get(name) for name in ("prompt_tokens_details", "input_tokens_details")]
    return True, "cache_read_input_tokens" in usage or any(isinstance(d, dict) and "cached_tokens" in d for d in details)


# -- the stand-in's replies ------------------------------------------------


def write_reply(api, move, request_id, size):
    """A stand-in's `move` (its `calls` or its `text`) as `api` replies: the
    body, and its content type. Chat completions replies whole; the others
    stream, with a turn's thinking first, as their models do. `request_id`
    makes the reply's ids its own, and `size` is what usage says it read."""
    calls = [(f"call_{request_id}_{n}", name,
              move["raw"] if move.get("raw") is not None else json.dumps(args))
             for n, (name, args) in enumerate(move.get("calls") or [])]
    if api == "messages":
        return _sse(_message_events(calls, move.get("text"), request_id, size)), "text/event-stream"
    if api == "responses":
        return _sse(_response_events(calls, move.get("text"), request_id, size)), "text/event-stream"
    message = {"role": "assistant", "content": move.get("text")}
    if calls:
        message["tool_calls"] = [_call(*c) for c in calls]
    whole = {"id": "stand-in", "object": "chat.completion", "model": "stand-in",
             "choices": [{"index": 0, "message": message, "finish_reason": "tool_calls" if calls else "stop"}],
             "usage": {"prompt_tokens": size, "completion_tokens": 16, "total_tokens": size + 16}}
    return json.dumps(whole).encode(), "application/json"


def _sse(events):
    return "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode()


def _halves(text):
    middle = len(text) // 2
    return [half for half in (text[:middle], text[middle:]) if half]


def _message_events(calls, text, request_id, size):
    yield {"type": "message_start", "message": {
        "id": f"msg_{request_id}", "type": "message", "role": "assistant", "model": "stand-in", "content": [],
        "stop_reason": None, "stop_sequence": None,
        "usage": {"input_tokens": size, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
                  "output_tokens": 1}}}
    blocks = [({"type": "thinking", "thinking": "", "signature": ""},
               [{"type": "thinking_delta", "thinking": "The script says."},
                {"type": "signature_delta", "signature": f"signed-{request_id}"}])]
    if text is not None:
        blocks.append(({"type": "text", "text": ""}, [{"type": "text_delta", "text": h} for h in _halves(text)]))
    for call_id, name, arguments in calls:
        blocks.append(({"type": "tool_use", "id": call_id, "name": name, "input": {}},
                       [{"type": "input_json_delta", "partial_json": h} for h in _halves(arguments)]))
    for index, (block, deltas) in enumerate(blocks):
        yield {"type": "content_block_start", "index": index, "content_block": block}
        for delta in deltas:
            yield {"type": "content_block_delta", "index": index, "delta": delta}
        yield {"type": "content_block_stop", "index": index}
    yield {"type": "message_delta", "delta": {"stop_reason": "tool_use" if calls else "end_turn",
                                              "stop_sequence": None}, "usage": {"output_tokens": 16}}
    yield {"type": "message_stop"}


def _response_events(calls, text, request_id, size):
    response = {"id": f"resp_{request_id}", "object": "response", "model": "stand-in", "status": "in_progress",
                "output": []}
    yield {"type": "response.created", "response": response}
    items = [({"id": f"rs_{request_id}", "type": "reasoning", "summary": [],
               "encrypted_content": f"sealed-{request_id}"}, [])]
    if text is not None:
        part = {"type": "output_text", "text": text, "annotations": []}
        items.append(({"id": f"msg_{request_id}", "type": "message", "role": "assistant", "status": "completed",
                       "content": [part]},
                      [{"type": "response.output_text.delta", "content_index": 0, "delta": h}
                       for h in _halves(text)]))
    for n, (call_id, name, arguments) in enumerate(calls):
        items.append(({"id": f"fc_{request_id}_{n}", "type": "function_call", "status": "completed",
                       "call_id": call_id, "name": name, "arguments": arguments},
                      [{"type": "response.function_call_arguments.delta", "delta": h} for h in _halves(arguments)]))
    for index, (item, deltas) in enumerate(items):
        yield {"type": "response.output_item.added", "output_index": index, "item": item}
        for delta in deltas:
            yield dict(delta, output_index=index, item_id=item["id"])
        yield {"type": "response.output_item.done", "output_index": index, "item": item}
    yield {"type": "response.completed", "response": dict(
        response, status="completed", output=[item for item, _ in items],
        usage={"input_tokens": size, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 16,
               "output_tokens_details": {"reasoning_tokens": 4}, "total_tokens": size + 16})}
