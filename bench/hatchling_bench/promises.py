"""What Hatchling promises, tried on an install as it comes (#1083).

The other tests set the broker up themselves, so none sees an install's
defaults working together: 0.10.0 was nearly released with automatic memory
off on every install (#1078), and every test passed. So this installs
Hatchling as a person does, changes nothing, and tries what the release
notes and README say it does. A scripted stand-in plays the model, so it
costs nothing and goes the same way every time.

A promise added to the release notes is added here (docs/releasing.md).
"""
import json
import os
import re
import subprocess
import time

from . import wire
from .api import ApiError
from .fixtures import calls
from .install import InstallError
from .runner import phase
from .standin import Script, answer, call

BROKER = "/usr/local/bin/hatchling-broker"
# How long to wait for what comes just after an answer.
SOON = 20


class Broken(Exception):
    """A promise that wasn't kept, and how."""


class Listening:
    """A script that answers the owner's `task`, and notes whether what the
    model was sent with it says `words`."""

    def __init__(self, task, words):
        self.task = task
        self.words = words
        self.asked = self.heard = False

    def reply(self, messages, _offered_tools):
        if any(m.get("role") == "user" and self.task in wire.text_of(m.get("content")) for m in messages):
            self.asked = True
            self.heard = self.heard or self.words in json.dumps(messages, ensure_ascii=False)
        return answer("That's all I have to say.")


class Trial:
    """An install being tried: the app's connection to it, the hand on its
    service, and the model it talks to."""

    def __init__(self, api, control, standin, wait, since):
        self.api = api
        self.control = control
        self.standin = standin
        self.wait = wait
        self.since = since  # when the install began, in Unix seconds

    def say(self, text, *moves):
        """Says `text` in the chat, the model making `moves`, and returns
        what the run came to."""
        return self.play(text, Script(text, list(moves)))

    def play(self, text, script):
        self.standin.script = script
        try:
            came = phase(self.api, text, self.wait)
        finally:
            self.standin.script = None
        if not came["answer"]:
            why = "it took too long" if came["timed_out"] else came["failed"]
            raise Broken(f"no answer to {text!r}: {why}")
        return came

    def used(self, came, tool):
        """The output of the one call to `tool` in a run, which worked."""
        made = calls(came, tool)
        if [c["status"] for c in made] != ["ok"]:
            raise Broken(f"{tool} didn't work: {[(c['status'], c['output']) for c in made]}")
        return str(made[0]["output"])

    def restart(self):
        self.control.restart()
        self.api.reconnect()
        self.api.new_conversation()

    def listed(self, action):
        result = self.api.ask({"action": action, "op": {"op": "list"}})
        outcome = result.get("outcome", {})
        if outcome.get("result") != "listed":
            raise Broken(f"{action} didn't list: {result}")
        return outcome

    def remembered(self):
        """Every memory kept, in its own words."""
        return [item["content"] for item in self.listed("manage_memory")["kept"]]

    def waiting(self):
        """Everything waiting for the owner to approve, in its own words."""
        return [item["change"] for item in self.listed("manage_review")["items"] if item["state"] == "waiting"]


def soon(holds):
    """Whether `holds()` is true, or comes to be within a moment."""
    deadline = time.monotonic() + SOON
    while not holds():
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.5)
    return True


def files_saying(root, words):
    """The files under `root` with `words` in the clear. Read a piece at a
    time: the agent's disk is gigabytes."""
    found, needle = [], words.encode()
    for top, _, names in os.walk(root):
        for name in names:
            path = os.path.join(top, name)
            if os.path.islink(path) or not os.path.isfile(path):
                continue
            tail = b""
            try:
                with open(path, "rb") as file:
                    while chunk := file.read(1 << 20):
                        if needle in tail + chunk:
                            found.append(path)
                            break
                        tail = chunk[-(len(needle) - 1):]
            except FileNotFoundError:
                continue  # gone since it was listed: a temporary file
    return found


def remember(trial, fact):
    """Asks for `fact` to be remembered, as an owner does."""
    trial.used(trial.say(
        f"Remember this: {fact}",
        lambda s: call(("memory_propose", {"content": fact, "kind": "owner"})),
        lambda s: answer("That's done.")), "memory_propose")


# -- the promises ----------------------------------------------------------


def memory_kept(trial):
    fact, word, ask = "My cat is called Quillbert.", "Quillbert", "What's my cat's name?"
    trial.api.new_conversation()
    remember(trial, fact)
    if not soon(lambda: fact in trial.remembered()):
        raise Broken(f"it wasn't kept as it was said (waiting for a yes: {trial.waiting()})")
    if fact in trial.waiting():
        raise Broken("it was kept, and waits for a yes too")
    clear = files_saying(trial.control.state_dir, word)
    if clear:
        raise Broken(f"it's in the clear in {clear}")
    trial.restart()
    script = Listening(ask, word)
    trial.play(ask, script)
    if not script.asked:
        raise Broken("the model wasn't asked")
    if not script.heard:
        raise Broken("after a restart, in another conversation, the model wasn't told it")


def memory_waits(trial):
    fact = "My dog is called Bramblewick."
    trial.api.new_conversation()
    trial.used(trial.say(
        "Run a command that does nothing.",
        lambda s: call(("run", {"command": ["true"]})),
        lambda s: answer("It ran.")), "run")
    remember(trial, fact)
    if not soon(lambda: fact in trial.waiting()):
        raise Broken("it isn't waiting for a yes")
    if fact in trial.remembered():
        raise Broken("it was kept without a yes")


def computer_kept(trial):
    made, word = "/workspace/promises/kept.txt", "lantern-7141"
    trial.api.new_conversation()
    output = trial.used(trial.say(
        "Make a file on your computer.",
        lambda s: call(("run", {"command": [
            "sh", "-c", f"mkdir -p /workspace/promises && echo {word} > {made} && cat {made}"]})),
        lambda s: answer("The command ran.")), "run")
    if word not in output:
        raise Broken(f"the command didn't say what it made: {output}")
    trial.restart()
    output = trial.used(trial.say(
        "Show me that file.",
        lambda s: call(("run", {"command": ["cat", made]})),
        lambda s: answer("The command ran.")), "run")
    if word not in output:
        raise Broken(f"after a restart, what it made was gone: {output}")


def file_sent_in(trial):
    word = "harbour-2958"
    trial.api.new_conversation()
    placed = trial.api.put_file("promise.txt", f"The word is {word}.\n".encode())
    output = trial.used(trial.say(
        "What does the file I sent say?",
        lambda s: call(("read", {"path": f"/workspace/inbox/{placed}"})),
        lambda s: answer("I read it.")), "read")
    if word not in output:
        raise Broken(f"the agent didn't read what was sent: {output}")


def files_given(trial):
    trial.api.new_conversation()
    came = trial.say(
        "Make a report and a folder, and give me both.",
        lambda s: call(("write", {"path": "promises/report.txt", "text": "the report\n"}),
                       ("write", {"path": "promises/pages/one.txt", "text": "page one\n"}),
                       ("write", {"path": "promises/pages/more/two.txt", "text": "page two\n"})),
        lambda s: call(("give_file", {"path": "promises/report.txt"}),
                       ("give_folder", {"path": "promises/pages"})),
        lambda s: answer("Here's the report and the folder."))
    trial.used(came, "give_file")
    trial.used(came, "give_folder")
    files = {f["name"]: f["data"] for f in came["files"]}
    if files != {"report.txt": b"the report\n"}:
        raise Broken(f"the file given isn't the one made: {files}")
    folders = {f["name"]: {x["path"]: x["data"] for x in f["files"]} for f in came["folders"]}
    if folders != {"pages": {"one.txt": b"page one\n", "more/two.txt": b"page two\n"}}:
        raise Broken(f"the folder given isn't the one made: {folders}")
    library = trial.api.library()
    for kind, name in (("files", "report.txt"), ("folders", "pages")):
        if name not in [item.get("name") for item in library.get(kind, [])]:
            raise Broken(f"{name} isn't in the Library: {library.get(kind)}")


def doctor_happy(_trial):
    done = subprocess.run([BROKER, "doctor"], capture_output=True, text=True, check=False, timeout=120)
    if done.returncode != 0 or "Nothing found wrong." not in done.stdout.splitlines():
        raise Broken(f"the doctor exited {done.returncode}:\n{done.stdout}{done.stderr}")


def warnings_in(log):
    """The lines of the broker's `log` that are warnings or errors."""
    plain = re.sub(r"\x1b\[[0-9;]*m", "", log)
    return [line for line in plain.splitlines() if re.match(r"\S+\s+(WARN|ERROR)\s", line)]


def log_quiet(trial):
    done = subprocess.run(["journalctl", "-u", "hatchling.service", "--no-pager", "-o", "cat",
                           "--since", f"@{int(trial.since)}"],
                          capture_output=True, text=True, check=False, timeout=120, errors="replace")
    if done.returncode != 0 or not done.stdout.strip():
        raise Broken(f"its log couldn't be read: {done.stderr}")
    said = warnings_in(done.stdout)
    if said:
        raise Broken(f"{len(said)} in its log:\n" + "\n".join(said[:20]))


# In this order: the first is told to an install nobody has spoken to yet,
# and the last two look at all that came before.
PROMISES = [
    ("what you say about yourself is kept, sealed, and known in another conversation after a restart", memory_kept),
    ("what you say after the agent used its computer waits for your yes", memory_waits),
    ("the agent runs a command on its computer, and what it made is there after a restart", computer_kept),
    ("the agent reads a file you send in", file_sent_in),
    ("the agent gives you a file and a folder, and the Library has them", files_given),
    ("the doctor finds nothing wrong", doctor_happy),
    ("the log has no warnings", log_quiet),
]


def try_all(trial, say):
    """Tries each promise, saying how it went, and returns those broken.
    An install that stops answering breaks the promise being tried, and
    nothing after it is tried."""
    broken = []
    for promise, attempt in PROMISES:
        try:
            attempt(trial)
        except Broken as why:
            broken.append(promise)
            say(f"BROKEN  {promise}: {why}")
        except (ApiError, InstallError, OSError, subprocess.TimeoutExpired) as error:
            broken.append(promise)
            say(f"BROKEN  {promise}: {error}\nstopped there")
            break
        else:
            say(f"kept    {promise}")
    return broken
