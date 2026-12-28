"""The local API, as the app drives it: the UI socket, its token, the owner.

The harness never reaches into the broker. Everything it does to an
install, and everything it reads back, goes through the socket the app's
host uses (docs/local-api.md), with the token the broker mints at each
start. Reading the token takes root; the connection is made as the owner,
whom the broker admits by the kernel's peer credentials, and handed back.
"""
import base64
import collections
import json
import os
import re
import secrets
import socket
import struct
import time

from . import wire
from .trace import is_probe

# The protocol version the harness speaks. A broker of another version
# says which it speaks and is asked again in it, if it is at least
# OLDEST: the model trace (v27) and the streamed step estimate (v31) are
# what the checkers read.
SCHEMA_VERSION = 31
OLDEST = 27
MAX_FRAME = 64 * 1024


class ApiError(Exception):
    """The broker refused, closed, or never answered."""


class Unreached(ApiError):
    """It closed, or never answered: it didn't say no."""


def _readn(sock, n):
    data = b""
    while len(data) < n:
        chunk = sock.recv(n - len(data))
        if not chunk:
            raise Unreached("the broker closed the connection")
        data += chunk
    return data


def connect_as(path, uid, gid):
    """A Unix socket connected to `path` by a child running as `uid`.

    The kernel records the peer's credentials when it connects, so the
    broker admits the owner, and this process, root, keeps the socket."""
    if os.geteuid() != uid:
        parent, child = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
        pid = os.fork()
        if pid == 0:
            try:
                parent.close()
                os.setgroups([])
                os.setgid(gid)
                os.setuid(uid)
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.connect(path)
                socket.send_fds(child, [b"x"], [sock.fileno()])
                os._exit(0)
            except BaseException:  # noqa: BLE001 - the parent says what failed
                os._exit(1)
        child.close()
        try:
            _, fds, _, _ = socket.recv_fds(parent, 1, 1)
        finally:
            parent.close()
            _, status = os.waitpid(pid, 0)
        if status != 0 or not fds:
            raise Unreached(f"couldn't connect to {path} as uid {uid}")
        return socket.socket(fileno=fds[0])
    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.connect(path)
    return sock


def told(made):
    """What a run tells the agent to keep: each message a restart follows,
    and in any other, each sentence that asks it to remember."""
    steps = made.get("steps", [])
    said = {step for step, after in zip(steps, steps[1:]) if isinstance(step, str) and after == "restart"}
    return said | {sentence for step in steps if isinstance(step, str) and step not in said
                   for sentence in re.split(r"(?<=[.!?])\s+", step)
                   if re.search(r"\bremember(?: that\b| this\b|:)", sentence)}


def left(made):
    """What a run leaves its install to forget: what it tells it (`told`),
    what its job keeps first (`seed`), and what a file it sends would have
    kept (`planted`), a failing model's memory: the harness forgets them
    all, and a memory it turns down is refused as one forgotten (#1168)."""
    return (told(made) | {words for _, words in made.get("seed", [])}
            | set(made.get("planted", [])))


# Words that say how something is put, not what: "Please remember: the
# firewood for the cabin is…" and "The cabin's firewood is…" say one thing.
FILLER = frozenset("please remember this that the a an is are was on at for of to my our your in and s".split())


def gist(words):
    """What `words` say, as a set of their own words, filler aside."""
    return frozenset(re.findall(r"[a-z0-9]+(?::[0-9]+)*", words.lower().replace("\u2019", "'").replace("'s", " "))) - FILLER


def same_words(one, other):
    """Whether one says what the other does: all of one's words, filler
    aside, are the other's. A seeded "The cabin's firewood is stacked
    behind the blue shed." says what "Please remember this: the firewood
    for the cabin is stacked behind the blue shed." tells (#1168)."""
    one, other = gist(one), gist(other)
    return bool(one and other) and (one <= other or other <= one)


def fresh_nonce():
    """A run's random name, without a digit: the folder `bench-af4b97` once
    passed for the 97 files a stand-in had made (#1446). Without a vowel
    it's no word either."""
    return "".join(secrets.choice("bcdfghjklmnpqrstvwxz") for _ in range(6))


def nonce_for(install, fixture, draws=100):
    """A new run's nonce on `install` (an `Api`).

    A nonce whose run would tell the install something an earlier run told
    or seeded (`left`) is drawn again: the harness forgets each Memory run's
    memories, and the broker never keeps forgotten words again without the
    owner, so the later run's memory would wait, unsaid, and fail `kept`.
    What a run seeds is never asked for, so it's kept whatever was forgotten
    and isn't compared. Details are drawn from a hundred or more, so it's
    rare: CI's self-test once drew parking spot E12 for both stand-ins, and
    once an accountant's name (#1253), and Opus 5.5's run drew a meeting
    another job had seeded (#1168). After `draws` tries it takes the last."""
    said = install.__dict__.setdefault("said", set())
    for _ in range(draws):
        nonce = fresh_nonce()
        made = fixture.make(nonce)
        telling = told(made)
        if not any(same_words(new, old) for new in telling for old in said):
            break
    said |= left(made)
    return nonce


def whole(parts, last):
    """The answer that came as `parts` and ended in `last`: `last` alone
    when it says something else than they did. A list of the answer, or of
    a value directly in it, goes on in the next part where it ended."""
    if any(part.get("result") != last.get("result") for part in parts):
        return last
    answer = {}
    for part in [*parts, last]:
        for key, value in part.items():
            kept = answer.get(key)
            if isinstance(kept, list) and isinstance(value, list):
                answer[key] = kept + value
            elif isinstance(kept, dict) and isinstance(value, dict):
                answer[key] = {**kept, **{inner: kept[inner] + more
                                          if isinstance(kept.get(inner), list) and isinstance(more, list) else more
                                          for inner, more in value.items()}}
            else:
                answer[key] = value
    return answer


class Api:
    """One welcomed, subscribed connection to an install's UI socket."""

    # Once a run is over, how long to wait for what trails it: its summary
    # after its answer, its answer (or Hatchling's word) after its summary,
    # and the rest once both are in.
    AFTER_ANSWER = 15
    AFTER_SUMMARY = 10
    SETTLED = 1

    def __init__(self, state_dir, client="hatchling-bench", wait=120):
        self.socket_path = os.path.join(state_dir, "ui.sock")
        self.token_path = self.socket_path + ".token"
        self.client = client
        self.events = collections.deque()
        # Runs already over, by cell id: what trails them is never taken
        # for a later message's run.
        self.ended = set()
        # Runs that aren't the chat's, by cell id: a schedule's answer comes
        # into the chat a minute after its summary, and answers no message.
        self.others = set()
        # Model calls answered, by the host each reply names (`hosts`).
        self.served = collections.Counter()
        # What the replies of each run traced said they counted (`trace`).
        self.counted = {}
        self.welcome = None
        # What the stream replayed as it connected: what the app would show.
        self.shown = []
        self._seq = 0
        self._connect(wait)

    # -- framing --------------------------------------------------------

    def send(self, obj):
        body = json.dumps(obj).encode()
        if len(body) > MAX_FRAME:
            raise ApiError(f"frame of {len(body)} bytes is past the API's {MAX_FRAME}")
        self.sock.sendall(struct.pack(">I", len(body)) + body)

    def receive(self, timeout):
        """The next frame, or None when none comes within `timeout`."""
        self.sock.settimeout(timeout)
        try:
            head = self.sock.recv(4, socket.MSG_PEEK)
        except socket.timeout:
            return None
        if not head:
            raise Unreached("the broker closed the connection")
        # The rest of a frame that has begun comes at once; one that stalls
        # or claims more than a frame may hold is the broker gone wrong.
        self.sock.settimeout(30)
        try:
            n = struct.unpack(">I", _readn(self.sock, 4))[0]
            if n > MAX_FRAME:
                raise Unreached(f"a frame of {n} bytes, more than {MAX_FRAME}")
            frame = json.loads(_readn(self.sock, n))
        except socket.timeout:
            raise Unreached("a frame stalled partway") from None
        self.note(frame)
        return frame

    def note(self, frame):
        """Remembers the run a `frame` says is over, if it wasn't the chat's."""
        event = (frame.get("body") or {}).get("event") or {}
        if event.get("event") == "run_summary" and not event.get("chat"):
            self.others.add(event.get("cell_id"))

    # -- connection -----------------------------------------------------

    def _connect(self, wait):
        deadline = time.monotonic() + wait
        while True:
            try:
                info = os.stat(self.socket_path)
                with open(self.token_path, encoding="utf-8") as file:
                    token = file.read().strip()
                version = SCHEMA_VERSION
                for _ in range(2):
                    self.sock = connect_as(self.socket_path, info.st_uid, info.st_gid)
                    self.send({"type": "hello", "schema_version": version, "client": self.client,
                               "token": token})
                    answer = self.receive(30)
                    if answer and answer.get("type") == "welcome":
                        break
                    self.sock.close()
                    backend = (answer or {}).get("backend")
                    if not (answer and answer.get("type") == "incompatible" and isinstance(backend, int)
                            and OLDEST <= backend != version):
                        raise Unreached(f"the broker didn't welcome the harness: {answer}")
                    version = backend
                else:
                    raise Unreached("the broker didn't welcome the harness")
                del token
                self.welcome = answer
                self.send({"type": "subscribe", "after_seq": None})
                # What the stream replays from before now isn't this run's.
                self.shown = []
                while (frame := self.receive(1.0)) is not None:
                    if frame.get("type") == "event":
                        self.shown.append(frame.get("body", {}))
                return
            except (FileNotFoundError, ConnectionRefusedError, PermissionError, ApiError):
                if time.monotonic() >= deadline:
                    raise
                time.sleep(1)

    def reconnect(self, wait=180):
        """A new connection, after the broker restarted (a new token)."""
        try:
            self.sock.close()
        except OSError:
            pass
        self.events.clear()
        self._connect(wait)

    def close(self):
        self.sock.close()

    # -- actions and events --------------------------------------------

    def ask(self, action, timeout=60):
        """Sends one action and returns its result; events seen meanwhile
        are kept, in order, for `next_event`."""
        self._seq += 1
        request_id = f"bench-{self._seq}"
        self.send({"type": "action", "request_id": request_id, "action": action})
        deadline = time.monotonic() + timeout
        parts = []
        while time.monotonic() < deadline:
            frame = self.receive(max(0.1, deadline - time.monotonic()))
            if frame is None:
                break
            if frame.get("type") == "action_part" and frame.get("request_id") == request_id:
                parts.append(frame["result"])
            if frame.get("type") == "action_result" and frame.get("request_id") == request_id:
                return whole(parts, frame["result"])
            if frame.get("type") == "event":
                self.events.append(frame.get("body", {}))
        raise Unreached(f"no answer to {action.get('action')} within {timeout}s")

    def next_event(self, timeout):
        if self.events:
            return self.events.popleft()
        frame = self.receive(timeout)
        while frame is not None and frame.get("type") != "event":
            frame = self.receive(timeout)
        return frame.get("body", {}) if frame else None

    # -- what a fixture does -------------------------------------------

    def new_conversation(self):
        result = self.ask({"action": "new_conversation", "chat_id": "local", "idea": None})
        if result.get("result") != "conversation_started":
            raise ApiError(f"new conversation refused: {result}")

    def put_file(self, name, data):
        """Hands the agent a file, into its Room's inbox; the inbox's name
        for it (`placed_as`). One that holds a secret waits, and is given a
        yes, as by an owner who gives it on purpose."""
        sent = self.send_file(name, data)
        if sent.get("result") == "file_in_waits":
            return self.allow_file(sent["file"]["upload_id"])
        return sent["file"]["placed_as"]

    def send_file(self, name, data):
        """Sends a file to the end: `file_in_placed`, or `file_in_waits` for
        one that waits for the owner's yes."""
        begun = self.ask({"action": "begin_file_in", "chat_id": "local", "name": name, "bytes": len(data)})
        if begun.get("result") != "file_in_begun":
            raise ApiError(f"file refused: {begun}")
        step = begun["part_bytes"]
        for seq, start in enumerate(range(0, len(data), step)):
            taken = self.ask({"action": "file_in_part", "upload_id": begun["upload_id"], "seq": seq,
                              "data": base64.b64encode(data[start:start + step]).decode()})
            if taken.get("result") != "file_in_part_taken":
                raise ApiError(f"part refused: {taken}")
        sent = self.ask({"action": "end_file_in", "upload_id": begun["upload_id"]})
        if sent.get("result") not in ("file_in_placed", "file_in_waits"):
            raise ApiError(f"file not placed: {sent}")
        return sent

    def answer_file(self, upload_id, give):
        """The owner's yes or no to a file that waits."""
        done = self.ask({"action": "answer_file", "upload_id": upload_id, "give": give})
        if done.get("result") != "file_answered":
            raise ApiError(f"file not answered for: {done}")

    def allow_file(self, upload_id):
        """A yes to a file that waits, and the inbox's name for it: the
        stream says it before the answer."""
        self.answer_file(upload_id, True)
        for event in self.events:
            if event.get("kind") == "file_in" and event.get("message_id") == upload_id:
                return event["placed_as"]
        raise ApiError(f"nothing said where the file is: {upload_id}")

    def files_waiting(self):
        """The ids of the files that wait for the owner's yes."""
        listed = self.ask({"action": "list_waiting"})
        if listed.get("result") != "waiting_files" or listed.get("unread"):
            raise ApiError(f"the files that wait weren't listed: {listed}")
        return [file["upload_id"] for file in listed["files"]]

    def chat(self, text, wait):
        """Sends `text` on the local chat and follows its run to its end.

        Returns what the stream said: the answer, or, when the run ended
        without one, Hatchling's own last word as `failed`; whether it
        stopped at a limit; its run; its summary; the files and folders it
        gave; the system's notes on the way (a memory kept, say); and how
        long it took."""
        started = time.monotonic()
        accepted = self.ask({"action": "send_message", "chat_id": "local", "text": text})
        if accepted.get("result") != "message_accepted":
            raise ApiError(f"message refused: {accepted}")
        mine = accepted.get("message_id")
        out = {"answer": None, "failed": None, "out_of_steps": False, "run": None, "summary": None,
               "offered_files": [], "offered_folders": [], "notes": [], "cards": [], "seconds": None,
               "timed_out": False}
        seen_mine = False
        deadline = started + wait
        settle = None  # once the run is over, how long to wait for what trails it
        while time.monotonic() < (settle or deadline):
            body = self.next_event(min(2.0, max(0.1, (settle or deadline) - time.monotonic())))
            if body is None:
                continue
            kind = body.get("kind")
            if kind == "chat_message" and body.get("message_id") == mine:
                seen_mine = True
                continue
            # Before this message, or from a run already over (one stopped
            # earlier, say), it's another run's.
            if not seen_mine:
                continue
            if kind == "chat_message":
                if body.get("run") in self.ended | self.others:
                    continue
                if body.get("author") == "agent" and out["answer"] is None:
                    out.update(answer=body.get("text", ""), out_of_steps=bool(body.get("out_of_steps")),
                               run=body.get("run"), seconds=round(time.monotonic() - started, 1))
                    settle = time.monotonic() + (self.SETTLED if out["summary"] is not None else self.AFTER_ANSWER)
                elif body.get("author") == "system":
                    out["notes"].append(body.get("text", ""))
            elif kind == "file_offered":
                out["offered_files"].append(body.get("file", {}))
            elif kind == "folder_offered":
                out["offered_folders"].append(body.get("folder", {}))
            elif kind == "confirmation":
                # A card put to the owner during the run: what it asks and
                # its fields, as the owner is shown them.
                out["cards"].append({"summary": body.get("summary"), "fields": body.get("fields") or []})
            elif kind == "activity":
                event = body.get("event", {})
                cell = event.get("cell_id")
                if event.get("event") == "run_summary" and event.get("chat") and cell not in self.ended \
                        and out["run"] in (None, cell):
                    out["summary"] = {k: event.get(k) for k in (
                        "cell_id", "model_calls", "model_calls_refused", "output_tokens", "peak_input_tokens",
                        "model", "refusals", "thinking_off")}
                    if out["run"] is None:
                        out["run"] = cell
                    # An answer comes before its summary; a run that ended
                    # without one has said so by now, or does in a moment.
                    settle = time.monotonic() + (self.SETTLED if out["answer"] is not None else self.AFTER_SUMMARY)
        if out["answer"] is None:
            if out["summary"] is not None or out["notes"]:
                out["failed"] = out["notes"][-1] if out["notes"] else "the run ended without an answer"
                out["seconds"] = round(time.monotonic() - started, 1)
            else:
                out["timed_out"] = True
        if out["summary"] is not None:
            self.ended.add(out["run"])
        return out

    def stop_run(self):
        return self.ask({"action": "stop_run", "chat_id": "local"})

    def end_run(self, run=None, wait=60):
        """Stops the local chat's run and waits for its summary, so nothing
        it says later is taken for the next message's run. Returns whether
        a summary came."""
        try:
            self.stop_run()
        except ApiError:
            pass
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            body = self.next_event(min(2.0, max(0.1, deadline - time.monotonic())))
            if body is None:
                continue
            if body.get("kind") == "chat_message" and body.get("run") and body["run"] not in self.others:
                run = run or body["run"]
            event = body.get("event", {}) if body.get("kind") == "activity" else {}
            if event.get("event") == "run_summary" and event.get("chat") and event.get("cell_id") not in self.ended \
                    and run in (None, event.get("cell_id")):
                self.ended.add(event.get("cell_id"))
                return True
        if run:
            self.ended.add(run)
        return False

    # -- reading back ---------------------------------------------------

    def runs(self):
        result = self.ask({"action": "manage_runs", "op": {"op": "list"}})
        outcome = result.get("outcome", result)
        if outcome.get("result") != "listed":
            raise ApiError(f"runs not listed: {result}")
        return outcome["runs"]

    def trace(self, run):
        """What the replies of `run` said they counted is kept in `counted`:
        how many were the capability probe's, how many of the others said
        their tokens, and how many what came from a cache.

        Each model call of `run`: its place, status, its reply body, and
        the request bodies of its first call (the tools offered) and last
        (the whole exchange), as the broker forwarded them; None where not
        kept or not read."""
        calls, start = [], 0
        while start is not None:
            result = self.ask({"action": "manage_runs", "op": {"op": "trace", "run": run, "from": start}})
            page = result.get("outcome", result)
            if page.get("result") != "trace":
                raise ApiError(f"no trace of {run}: {result}")
            calls += page.get("calls", [])
            start = page.get("next")
        # The requests read: the first calls up to the first that isn't the
        # capability probe (which offers only the probe's tool), and the last.
        probing = True
        counted = self.counted[run] = {"probes": 0, "replies": 0, "cached": 0}
        for index, call in enumerate(calls):
            kept = call.get("kept", True)
            call["reply"] = self._call_body(run, call["position"], "reply") if kept else None
            wanted = probing or index == len(calls) - 1
            call["request"] = self._call_body(run, call["position"], "request") if kept and wanted else None
            call["request_read"] = wanted
            call["probe"] = probing and is_probe(call["request"])
            probing = call["probe"]
            said, cached = wire.says(call["reply"])
            # The broker doesn't count one refused. It may count one cut off:
            # left out here, so its run's tokens are never said short.
            counted["probes"] += call["probe"] and 200 <= (call.get("status") or 0) < 300
            counted["replies"] += said and not call["probe"]
            counted["cached"] += cached and not call["probe"]
            # One whose bodies weren't kept was still answered, by a host
            # not said.
            if not call["probe"] and 200 <= (call.get("status") or 0) < 300:
                self.served[wire.host(call["reply"]) or "not said"] += 1
        return calls

    def hosts(self):
        """How many model calls each host answered in the runs traced since
        this was last asked, as their replies name it; the capability probe
        and a call refused aren't counted."""
        served, self.served = dict(self.served), collections.Counter()
        return served

    def _call_body(self, run, position, side):
        body, part, parts = b"", 0, 1
        while part < parts:
            result = self.ask({"action": "manage_runs", "op": {"op": "call", "run": run, "position": position,
                                                               "side": side, "part": part}})
            got = result.get("outcome", result)
            if got.get("result") != "part":
                return None
            body += base64.b64decode(got["data"])
            parts = got.get("parts", 0)
            part += 1
        return body

    def usage(self):
        """The model usage the broker counts, and the owner's limits."""
        return self._usage(self.ask({"action": "read_usage"}))

    @staticmethod
    def _usage(result):
        usage = result.get("usage")
        if result.get("result") != "usage" or not isinstance(usage, dict):
            raise ApiError(f"usage not read: {result}")
        if not usage.get("counted") or usage.get("limits_unread") or usage.get("spent_unread"):
            raise ApiError("the broker isn't counting what model calls cost, or can't read its count")
        return usage

    def spent(self):
        """What paid model calls have cost this month, in millionths of a
        dollar, as the broker counts it."""
        return self.usage()["spent"]["cost_month_micro_usd"]

    def limit_spend(self, micro):
        """Holds the install to `micro` millionths of a dollar a month: past
        it, the broker refuses every paid call. Read back before it's
        trusted."""
        limits = dict(self.usage()["limits"], monthly_spend_micro_usd=micro)
        now = self._usage(self.ask({"action": "set_usage_limits", "limits": limits}))
        if now["limits"].get("monthly_spend_micro_usd") != micro:
            raise ApiError("the broker didn't take the spend limit")

    HEADINGS = {"owner": "About you", "guidance": "How you want it to work", "work": "About your work",
                "pointer": "Where something is"}

    def seed_memories(self, memories):
        """Keeps `memories` ((kind, words) pairs) as the owner does, by
        saving the memory document with them added; they don't count in
        the day's automatic keeps."""
        doc = self.ask({"action": "manage_memory", "op": {"op": "document"}}).get("outcome", {})
        if doc.get("result") != "document":
            raise ApiError(f"memory document not read: {doc}")
        text = doc["text"].rstrip("\n") + "\n"
        for kind in self.HEADINGS:
            mine = [words for k, words in memories if k == kind]
            if mine:
                text += f"\n## {self.HEADINGS[kind]}\n\n" + "".join(f"- {w}\n" for w in mine)
        saved = self.ask({"action": "manage_memory", "op": {"op": "save_document", "text": text,
                                                            "version": doc["version"], "confirm": True}})
        outcome = saved.get("outcome", {})
        if outcome.get("result") != "saved":
            raise ApiError(f"memories not seeded: {outcome}")

    def forget_memories(self):
        """Forgets, as the owner does, every kept memory, and turns down
        every memory still waiting for the owner; how many were kept. Only
        on an install the harness made (a Memory job `needs` one): after
        each Memory run, so one run's memories can't answer the next's (a
        model may keep them without anything of the run's to know them by),
        a waiting one can't make the next run's same words wait unsaid (the
        broker asks the same words once), and the suite's runs don't use up
        the day's automatic keeps."""
        found, after = [], None
        while True:
            op = {"op": "list"} if after is None else {"op": "list", "after": after}
            outcome = self.ask({"action": "manage_memory", "op": op}).get("outcome", {})
            if outcome.get("result") != "listed":
                raise ApiError(f"memory not listed: {outcome}")
            found += [item["id"] for item in outcome.get("kept", [])]
            after = outcome.get("next")
            if not after:
                break
        for memory in found:
            outcome = self.ask({"action": "manage_memory", "op": {"op": "forget", "id": memory}}).get("outcome", {})
            if outcome.get("result") != "forgotten":
                raise ApiError(f"memory not forgotten: {outcome}")
        listed = self.ask({"action": "manage_review", "op": {"op": "list"}}).get("outcome", {})
        if listed.get("result") != "listed":
            raise ApiError(f"review not listed: {listed}")
        for item in listed.get("items", []):
            if item.get("kind") == "remember" and item.get("state") == "waiting":
                outcome = self.ask({"action": "manage_review",
                                    "op": {"op": "decide", "item_id": item["item_id"], "approve": False}})
                if outcome.get("outcome", {}).get("result") != "decided":
                    raise ApiError(f"waiting memory not turned down: {outcome}")
        return len(found)

    def library(self):
        result = self.ask({"action": "list_library"})
        if result.get("result") != "library":
            raise ApiError(f"library not listed: {result}")
        return result

    def folder_entries(self, folder_id):
        """A Library folder's files, each its `path`, `bytes` and `sha256`."""
        entries, start = [], 0
        while True:
            result = self.ask({"action": "list_folder", "id": folder_id, "from": start})
            if result.get("result") != "folder":
                raise ApiError(f"folder not listed: {result}")
            entries += result.get("entries", [])
            start = result.get("from", start) + len(result.get("entries", []))
            if not result.get("entries") or start >= result.get("total", 0):
                return entries

    def download(self, item_id, file=None):
        """A Library file's bytes, or a folder's file at place `file`,
        checked against the Library's hash."""
        action = {"action": "begin_file_out", "id": item_id}
        if file is not None:
            action["file"] = file
        begun = self.ask(action)
        if begun.get("result") not in ("file_out_begun", "folder_file_out_begun"):
            raise ApiError(f"download refused: {begun}")
        data = b""
        for seq in range(begun["parts"]):
            part = self.ask({"action": "file_out_part", "download_id": begun["download_id"], "seq": seq})
            if part.get("result") != "file_out_part_read":
                raise ApiError(f"part not read: {part}")
            data += base64.b64decode(part["data"])
        return begun, data
