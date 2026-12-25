"""Gives an installed Hatchling state to keep across an upgrade, then checks it
kept it. CI's upgrade job installs the last release, seeds it, upgrades to the
commit under test, and verifies.

Usage:
  python3 scripts/upgrade_state.py seed <api socket> <record file>
  python3 scripts/upgrade_state.py verify <api socket> <record file>
  python3 scripts/upgrade_state.py seed-due <api socket> <record file>
  python3 scripts/upgrade_state.py verify-due <api socket> <record file>

`seed` schedules work through the local API, as the app does, with the
connection's own grants, and writes what it made to <record file>. `verify`
lists the schedules after the upgrade and fails unless each one seeded is
there with the same timing and grants, still due.

`seed-due` schedules one run for a few minutes from now, and `verify-due`,
after the upgrade, waits for its answer: a run that has lost its model's
server says so in the chat instead, and fails this.

A grant for this machine as 127.0.0.1 is the one for localhost after the
upgrade (#1422): the same server, by the name every run uses.
"""
import calendar
import json
import os
import socket
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "docs", "examples"))
from hello import handshake, receive, send  # noqa: E402

# How long to wait for a broker that was just started to make its socket.
START_WAIT_SECS = 60

# Far enough ahead that no seeded schedule fires during the upgrade.
SEEDED = [
    {"when": {"every": "cron", "expr": "0 8 * * 1-5", "tz": "America/New_York"},
     "task": "Upgrade check: say the word kept."},
    {"when": {"every": "cron", "expr": "30 6 1 1 *", "tz": "Europe/Berlin"},
     "task": "Upgrade check: a yearly reminder."},
]

# How far ahead `seed-due` sets its run: past the upgrade that follows it. One
# that takes longer still gets its run, late, as the new broker starts: the old
# one has to be stopped until then.
DUE_IN_SECS = 180

# How long after that its answer may take.
ANSWER_WAIT_SECS = 180


def connect(path, wait=START_WAIT_SECS):
    """A connection to the API socket at `path`, once there is one."""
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


def session(path):
    """A welcomed API connection, and the grants the welcome named (none
    from a broker too old to say). The release this upgrades from may speak
    an older version of the API, which the handshake asks again in."""
    sock, welcome = handshake(lambda: connect(path), "upgrade_state.py")
    if sock is None:
        raise SystemExit(f"handshake failed: {welcome}")
    return sock, welcome.get("grants")


def ask(sock, request_id, op):
    """The broker's answer to a schedule `op`."""
    send(sock, {"type": "action", "request_id": request_id,
                "action": {"action": "manage_schedule", "op": op}})
    sock.settimeout(30)
    while True:
        frame = receive(sock)
        if frame.get("type") == "action_result" and frame.get("request_id") == request_id:
            result = frame["result"]
            if result.get("result") != "schedule":
                raise SystemExit(f"{op['op']} wasn't answered as a schedule op: {result}")
            return result["outcome"]


def listed(sock):
    """Every schedule the broker lists, every page."""
    schedules, after, page = [], None, 0
    while True:
        page += 1
        op = {"op": "list"} if after is None else {"op": "list", "after": after}
        outcome = ask(sock, f"list-{page}", op)
        if outcome.get("result") != "listed":
            raise SystemExit(f"list failed: {outcome}")
        schedules += outcome["schedules"]
        after = outcome.get("next")
        if not after:
            return schedules


def grant_from_label(label):
    """A grant label from HATCHLING_API_GRANTS, as the API's JSON grant."""
    kind, _, rest = label.partition(":")
    if kind == "egress":
        return {"grant": "egress", "destination": rest}
    if kind == "channel-send":
        return {"grant": "channel-send", "channel": rest}
    raise SystemExit(f"no seed grant for {label}")


def by_name(grants):
    """`grants` as they're listed after the upgrade."""
    return [dict(grant, destination=grant["destination"].replace("127.0.0.1:", "localhost:", 1))
            if grant.get("destination", "").startswith("127.0.0.1:") else grant for grant in grants]


def seed(path, record):
    sock, grants = session(path)
    if not grants:
        # A broker from before the welcome named them: the installer's.
        grants = [grant_from_label(label) for label in os.environ["SEED_GRANTS"].split(",")]
    made = []
    for index, wanted in enumerate(SEEDED):
        outcome = ask(sock, f"create-{index}", {"op": "create", "when": wanted["when"], "task": wanted["task"],
                                                "grants": grants, "channel": "local"})
        if outcome.get("result") != "created":
            raise SystemExit(f"create failed: {outcome}")
        made.append({"id": outcome["id"], "when": wanted["when"], "grants": grants})
    before = {s["id"]: s for s in listed(sock)}
    for schedule in made:
        schedule["next_due"] = before[schedule["id"]]["next_due"]
    with open(record, "w", encoding="utf-8") as out:
        json.dump(made, out, indent=2)
    print(f"seeded {len(made)} schedules: {', '.join(s['id'] for s in made)}")
    return 0


def verify(path, record):
    with open(record, encoding="utf-8") as recorded:
        made = json.load(recorded)
    sock, _ = session(path)
    after = {s["id"]: s for s in listed(sock)}
    problems = []
    for schedule in made:
        kept = after.get(schedule["id"])
        if kept is None:
            problems.append(f"{schedule['id']} is gone")
            continue
        for field, expected in (("when", schedule["when"]), ("grants", by_name(schedule["grants"]))):
            if kept[field] != expected:
                problems.append(f"{schedule['id']}: {field} was {schedule[field]}, is {kept[field]}")
        if kept.get("held"):
            problems.append(f"{schedule['id']} is held: {kept['held']}")
        if kept["next_due"] < time.time():
            problems.append(f"{schedule['id']} is no longer due: next_due {kept['next_due']}")
    if problems:
        print("the upgrade lost state:\n  " + "\n  ".join(problems))
        return 1
    print(f"kept all {len(made)} schedules across the upgrade")
    return 0


def seed_due(path, record):
    sock, grants = session(path)
    due = int(time.time()) + DUE_IN_SECS
    when = {"every": "once", "at": time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(due)), "tz": "UTC"}
    outcome = ask(sock, "create-due", {"op": "create", "when": when, "task": "Upgrade check: a run after it.",
                                       "grants": grants, "channel": "local"})
    if outcome.get("result") != "created":
        raise SystemExit(f"create failed: {outcome}")
    with open(record, "w", encoding="utf-8") as out:
        json.dump({"id": outcome["id"], "due": due, "grants": grants}, out, indent=2)
    print(f"seeded {outcome['id']}, due in {DUE_IN_SECS} seconds")
    return 0


def verify_due(path, record):
    with open(record, encoding="utf-8") as recorded:
        made = json.load(recorded)
    sock, _ = session(path)
    # Listed until its run, which an upgrade that took long may be past.
    if time.time() < made["due"] and made["id"] not in {s["id"] for s in listed(sock)}:
        print(f"{made['id']} isn't listed, and wasn't due yet")
        return 1
    send(sock, {"type": "subscribe", "after_seq": None})
    deadline = made["due"] + ANSWER_WAIT_SECS
    told = []
    try:
        while time.time() < deadline:
            sock.settimeout(max(1, deadline - time.time()))
            frame = receive(sock)
            body = frame.get("body", {}) if frame.get("type") == "event" else {}
            # What was said before it was due is another run's.
            if body.get("kind") != "chat_message" or seconds(frame["ts"]) < made["due"]:
                continue
            if body.get("author") == "agent":
                print(f"{made['id']} was answered: {body['text']}")
                return 0
            if body.get("author") == "system":
                # Why the run failed, or a notice with the answer still to come.
                told.append(body["text"])
    except TimeoutError:
        pass
    print(f"no answer to {made['id']} within {ANSWER_WAIT_SECS} seconds of its time", *told, sep="; ")
    return 1


def seconds(ts):
    """An event's RFC 3339 time, UTC, in whole Unix seconds."""
    return calendar.timegm(time.strptime(ts[:19], "%Y-%m-%dT%H:%M:%S"))


COMMANDS = {"seed": seed, "verify": verify, "seed-due": seed_due, "verify-due": verify_due}

if __name__ == "__main__":
    if len(sys.argv) != 4 or sys.argv[1] not in COMMANDS:
        raise SystemExit(__doc__)
    sys.exit(COMMANDS[sys.argv[1]](sys.argv[2], sys.argv[3]))
