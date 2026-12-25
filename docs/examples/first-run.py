"""Gives an agent its first task, and prints its answer.

Usage: python3 docs/examples/first-run.py "$HATCHLING_API_SOCKET"

It sends the task on the local chat. The broker answers each message there
with an agent run: the agent, in a fresh cell, given the message as its task,
holding the API's grants (HATCHLING_API_GRANTS), which must include reaching
the model (egress to it) and replying on the local channel. Its answer comes
back here as a chat message, usually within seconds. Hatchling's own messages
are printed as they come: one may only tell the owner something, so it doesn't
end the wait. When the run fails, one says why, and the agent is idle again
with no answer given: then this stops.
Only what comes after its own message is about its task.
See docs/local-api.md.
"""
import json
import socket
import sys
import time

from hello import handshake, receive, send

TASK = "Introduce yourself in one sentence."

# How long to wait for a broker that was just started to make its socket.
START_WAIT_SECS = 30


def connect(path, wait=START_WAIT_SECS):
    """A connection to the API socket at `path`, once there is one: the
    broker started a moment ago (`hatchling-broker &`) makes it as it starts."""
    deadline = time.monotonic() + wait
    while True:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            sock.connect(path)
            return sock
        except (FileNotFoundError, ConnectionRefusedError):
            sock.close()
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.2)


def main(path):
    sock, welcome = handshake(lambda: connect(path), "first-run.py")
    if sock is None:
        print("handshake failed:", welcome)
        return 1

    # Saying something on the local chat also makes this connection the
    # place the agent's replies are delivered.
    send(sock, {"type": "subscribe", "after_seq": None})
    send(sock, {"type": "action", "request_id": "task",
                "action": {"action": "send_message", "chat_id": "local", "text": TASK}})
    print("sent:", TASK)

    sock.settimeout(300)
    deadline = time.monotonic() + 300
    print("waiting for the agent...")
    # The task's own message, as the stream shows it, is where this task's
    # part of the chat starts. What comes before it is earlier, the
    # conversation a restarted broker kept and replays among it, and that
    # can reach us after the task was accepted.
    task = None
    seen = set()
    started = False
    told = False
    while time.monotonic() < deadline:
        frame = receive(sock)
        if frame.get("type") == "action_result" and frame.get("request_id") == "task":
            if frame["result"].get("result") != "message_accepted":
                print("message refused:", json.dumps(frame["result"]))
                return 1
            task = frame["result"].get("message_id")
            started = task in seen
            continue
        body = frame.get("body", {}) if frame.get("type") == "event" else {}
        if body.get("kind") == "agent_status":
            # The run is over, and an answer comes before this does. Idle with
            # nothing said yet isn't taken for the end of this task's run.
            if started and told and body.get("state") == "idle":
                return 1
            continue
        if body.get("kind") != "chat_message":
            continue
        if not started:
            seen.add(body.get("message_id"))
            started = task is not None and body.get("message_id") == task
            continue
        if body.get("author") == "agent":
            print("agent:", body["text"])
            return 0
        if body.get("author") == "system":
            # Hatchling's own word: why the run failed, or a notice.
            print("hatchling:", body["text"])
            told = True
    print("no answer within five minutes; check the broker's log")
    return 1


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__.strip().splitlines()[2], file=sys.stderr)
        sys.exit(64)
    sys.exit(main(sys.argv[1]))
