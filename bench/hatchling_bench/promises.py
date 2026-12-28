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
import secrets
import subprocess
import time

from . import wire
from .api import ApiError
from .fixtures import calls
from .install import InstallError
from .runner import phase
from .standin import Script, answer, call

BROKER = "/usr/local/bin/hatchling-broker"
SERVICES = ["hatchling.service", "hatchling-host@*.service"]
# What's said in each, and should be read nowhere in what Hatchling keeps.
REMEMBER = "Remember this:"
CAT, DOG, MADE, SENT, HAMSTER, PARROT, WAITED, REFUSED = WORDS = [
    "Quillbert", "Bramblewick", "lantern-7141", "harbour-2958", "Thistlewhit", "Pennywhistle", "causeway-6603",
    "saltmarsh-8417"]
# A skill every install comes with (WO-069).
SKILL = "tidy-a-folder"
# What a log says of a panic, a program that couldn't start, and a service
# that stopped when it shouldn't have.
STOPPED = re.compile(r"panicked at|^hatchling-broker spawner: |Main process exited|Failed with result|Scheduled restart job")
# How long to wait for what comes just after an answer.
SOON = 20
# The doctor's last line when nothing's broken. 0.13.0 and before don't count the notes.
HAPPY = re.compile(r"^Nothing found wrong(, with \d+ notes? to read above)?\.$", re.M)
# A schedule due every minute: how long to wait for it to run, and how long
# to see that it doesn't, with a minute's start in it.
EVERY_MINUTE = {"every": "cron", "expr": "* * * * *", "tz": "UTC"}
DUE = 90
HELD = 75
# The seconds a command running at a stop would have taken: its own words,
# said nowhere else. What the next run is told of it, and the one warning it
# leaves in the log.
CUT_OFF = "3329"
LOST = "Hatchling stopped while it ran"
CUT_OFF_LOGGED = "a chat run never finished: Hatchling stopped while it answered"


class Broken(Exception):
    """A promise that wasn't kept, and how."""


class Told(Script):
    """A script that keeps all the model was sent when the run began."""

    told = None

    def reply(self, messages, offered_tools):
        if self.told is None and offered_tools and any(
                m.get("role") == "user" and self.task in wire.text_of(m.get("content")) for m in messages):
            self.told = json.dumps(messages, ensure_ascii=False)
        return super().reply(messages, offered_tools)


class Trial:
    """An install being tried: the app's connection to it, the hand on its
    service, and the model it talks to."""

    def __init__(self, api, control, standin, wait, since):
        self.api = api
        self.control = control
        self.standin = standin
        self.wait = wait
        self.since = since  # when the install began, in Unix seconds
        self.told = ""  # all the model was sent when the last run began

    def say(self, text, *moves):
        """Says `text` in the chat, the model making `moves`, and returns
        what the run came to."""
        script = self.standin.script = Told(text, list(moves))
        try:
            came = phase(self.api, text, self.wait)
        finally:
            self.standin.script = None
        if not came["answer"]:
            why = "it took too long" if came["timed_out"] else came["failed"]
            raise Broken(f"no answer to {text!r}: {why}")
        if script.told is None:
            raise Broken(f"the model was never sent {text!r}")
        self.told = script.told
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


def soon(holds, within=None):
    """Whether `holds()` is true, or comes to be `within` so many seconds,
    a moment unless said."""
    deadline = time.monotonic() + (SOON if within is None else within)
    while not holds():
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.5)
    return True


def files_saying(root, words):
    """How many files under `root` were read, and those with any of `words`
    in the clear, each with the word. Not a disk mounted there: the agent's
    is open while it runs, and the file it's kept in is what must be sealed.
    Read a piece at a time, since that's gigabytes."""
    read, found = 0, []
    needles = [word.encode() for word in words]
    keep = max(map(len, needles)) - 1
    for top, dirs, names in os.walk(root):
        dirs[:] = [name for name in dirs if not os.path.ismount(os.path.join(top, name))]
        for name in names:
            path = os.path.join(top, name)
            if os.path.islink(path) or not os.path.isfile(path):
                continue
            tail, said = b"", set()
            try:
                with open(path, "rb") as file:
                    while chunk := file.read(1 << 20):
                        piece = tail + chunk
                        said.update(word for word, needle in zip(words, needles) if needle in piece)
                        tail = piece[-keep:]
            except FileNotFoundError:
                continue  # gone since it was listed: a temporary file
            read += 1
            found += [(path, word) for word in sorted(said)]
    return read, found


def remember(trial, fact):
    """Asks for `fact` to be remembered, as an owner does."""
    trial.used(trial.say(
        f"{REMEMBER} {fact}",
        lambda s: call(("memory_propose", {"content": fact, "kind": "owner"})),
        lambda s: answer("That's done.")), "memory_propose")


# -- the promises ----------------------------------------------------------


def memory_kept(trial):
    fact = f"My cat is called {CAT}."
    trial.api.new_conversation()
    remember(trial, fact)
    if not soon(lambda: fact in trial.remembered()):
        raise Broken(f"it wasn't kept as it was said (waiting for a yes: {trial.waiting()})")
    if fact in trial.waiting():
        raise Broken("it was kept, and waits for a yes too")
    trial.restart()
    trial.say("What's my cat's name?", lambda s: answer("That's all I have to say."))
    if REMEMBER in trial.told:
        raise Broken("the model was sent the old conversation, so nothing shows it was told what's remembered")
    if CAT not in trial.told:
        raise Broken("after a restart, in another conversation, the model wasn't told it")


def after_its_computer(trial):
    """Begins a conversation in which the agent has used its computer."""
    trial.api.new_conversation()
    trial.used(trial.say(
        "Run a command that does nothing.",
        lambda s: call(("run", {"command": ["true"]})),
        lambda s: answer("It ran.")), "run")


def memory_waits(trial):
    fact = f"My dog is called {DOG}."
    after_its_computer(trial)
    # In passing: with an ask to remember it, it's `memory_asked`.
    trial.used(trial.say(
        fact,
        lambda s: call(("memory_propose", {"content": fact, "kind": "owner"})),
        lambda s: answer("A good name.")), "memory_propose")
    if not soon(lambda: fact in trial.waiting()):
        raise Broken("it isn't waiting for a yes")
    if fact in trial.remembered():
        raise Broken("it was kept without a yes")


def memory_asked(trial):
    asked = f"My parrot is called {PARROT}, please remember that."
    added = "may order seeds"
    after_its_computer(trial)
    trial.used(trial.say(
        asked,
        lambda s: call(("memory_propose", {"content": f"My parrot is called {PARROT} and {added}.", "kind": "owner"})),
        lambda s: answer("I will.")), "memory_propose")
    if not soon(lambda: asked in trial.remembered()):
        raise Broken(f"it wasn't kept word for word (waiting for a yes: {trial.waiting()})")
    if asked in trial.waiting():
        raise Broken("it was kept, and waits for a yes too")
    if any(added in words for words in trial.remembered() + trial.waiting()):
        raise Broken("what the agent added is there too")


def enable(trial, name):
    """Enables the skill called `name` an install comes with, as the owner
    does, and returns its description."""
    for skill in trial.listed("manage_skills")["skills"]:
        if skill["name"] == name:
            outcome = trial.api.ask({"action": "manage_skills", "op": {
                "op": "enable", "name": name, "digest": skill["digest"]}}).get("outcome", {})
            if outcome.get("result") != "enabled":
                raise Broken(f"{name} wasn't enabled: {outcome}")
            return skill["description"]
    raise Broken(f"{name} isn't among the skills an install comes with")


def memory_beside_a_skill(trial):
    description = enable(trial, SKILL)
    try:
        fact = f"My hamster is called {HAMSTER}."
        trial.api.new_conversation()
        remember(trial, fact)
        if SKILL not in trial.told:
            raise Broken("the model wasn't told of the skill enabled")
        if not soon(lambda: fact in trial.remembered()):
            raise Broken(f"with a skill enabled, it wasn't kept as it was said (waiting for a yes: {trial.waiting()})")
        if fact in trial.waiting():
            raise Broken("with a skill enabled, it was kept, and waits for a yes too")
        # The skill's own words, its signer's: asked for, they wait.
        said = description.split(". ")[0].rstrip(".") + "."
        remember(trial, said)
        if not soon(lambda: said in trial.waiting()):
            raise Broken("what the skill's description says isn't waiting for a yes")
        if said in trial.remembered():
            raise Broken("what the skill's description says was kept without a yes")
    finally:
        trial.api.ask({"action": "manage_skills", "op": {"op": "disable", "name": SKILL}})


def computer_kept(trial):
    made, word = "/workspace/promises/kept.txt", MADE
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
    word = SENT
    trial.api.new_conversation()
    placed = trial.api.put_file("promise.txt", f"The word is {word}.\n".encode())
    output = trial.used(trial.say(
        "What does the file I sent say?",
        lambda s: call(("read", {"path": f"/workspace/inbox/{placed}"})),
        lambda s: answer("I read it.")), "read")
    if f"/workspace/inbox/{placed}" not in trial.told:
        raise Broken("the model wasn't told of it")
    if word not in output:
        raise Broken(f"the agent didn't read what was sent: {output}")


def found_in_its_computer(trial, word):
    """Whether the agent finds `word` in a file where files of its own are."""
    output = trial.used(trial.say(
        "Look for that word on your computer.",
        lambda s: call(("run", {"command": [
            "sh", "-c", f"grep -rlF {word} /workspace /tmp /home /var 2>/dev/null; echo looked"]})),
        lambda s: answer("I looked.")), "run")
    if "looked" not in output:
        raise Broken(f"the agent couldn't look for it: {output}")
    return "/" in output


def file_waits(trial):
    # Stands for a key of the owner's: nothing here is one.
    key = f"made-up-{secrets.token_hex(12)}"
    added = subprocess.run([BROKER, "secret", "add", "promised-key"], input=key, capture_output=True, text=True,
                           check=False, timeout=60)
    if added.returncode != 0:
        raise Broken(f"no secret could be added: {added.stderr.strip()}")
    trial.api.new_conversation()
    sent = trial.api.send_file("keys.txt", f"The word is {WAITED}.\n{key}\n".encode())
    if sent["result"] != "file_in_waits":
        raise Broken("it was put without a yes")
    waits = sent["file"]["upload_id"]
    if found_in_its_computer(trial, WAITED):
        raise Broken("the agent found it before the yes")
    trial.restart()
    if trial.api.files_waiting() != [waits]:
        raise Broken("after a restart, it no longer waits")
    placed = trial.api.allow_file(waits)
    output = trial.used(trial.say(
        "What does the file with the key say?",
        lambda s: call(("read", {"path": f"/workspace/inbox/{placed}"})),
        lambda s: answer("I read it.")), "read")
    if WAITED not in output:
        raise Broken(f"after the yes, the agent didn't read it: {output}")
    sent = trial.api.send_file("keys-again.txt", f"The word is {REFUSED}.\n{key}\n".encode())
    if sent["result"] != "file_in_waits":
        raise Broken("a second one was put without a yes")
    trial.api.answer_file(sent["file"]["upload_id"], False)
    if trial.api.files_waiting():
        raise Broken("after a no, it still waits")
    if found_in_its_computer(trial, REFUSED):
        raise Broken("the agent found it after a no")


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


def schedule(api, when, task):
    """A schedule the owner makes, to do `task` at `when`; its id."""
    # As the app gives one, of those its welcome named: its answer's channel,
    # and the model's server, without which each of its runs fails.
    held = (api.welcome or {}).get("grants") or []
    channels = [grant for grant in held if grant.get("grant") == "channel-send"]
    reach = [grant for grant in held if grant.get("grant") == "egress"]
    if not channels:
        raise Broken(f"the broker's welcome named no channel to send on: {api.welcome}")
    if not reach:
        raise Broken(f"the broker's welcome named no model's server to reach: {api.welcome}")
    made = api.ask({"action": "manage_schedule", "op": {
        "op": "create", "when": when, "task": task, "grants": reach + channels,
        "channel": channels[0]["channel"]}}).get("outcome", {})
    if made.get("result") != "created":
        raise Broken(f"a schedule wasn't made: {made}")
    return made["id"]


def cancel(api, made):
    gone = api.ask({"action": "manage_schedule", "op": {"op": "cancel", "id": made}}).get("outcome", {})
    if gone.get("result") != "cancelled":
        raise Broken(f"a schedule wasn't cancelled: {gone}")


def pause_holds(trial):
    task = "Say that the minute is up."

    def ran(within):
        """Whether the schedule runs `within` so many seconds, seen to its
        end: one cut off would be a run that failed, not one held."""
        trial.api.events.clear()
        script = trial.standin.script = Told(task, [lambda s: answer("The minute is up.")])
        try:
            if not soon(lambda: script.told is not None, within):
                return False
            deadline = time.monotonic() + DUE
            while time.monotonic() < deadline:
                event = (trial.api.next_event(1.0) or {}).get("event") or {}
                if event.get("event") == "run_summary" and not event.get("chat"):
                    # Its summary comes as its session ends; its cell is
                    # gone a moment after.
                    time.sleep(3)
                    return True
            raise Broken("a scheduled run never ended")
        finally:
            trial.standin.script = None

    made, paused = schedule(trial.api, EVERY_MINUTE, task), False
    try:
        if not ran(DUE):
            raise Broken("a schedule due every minute never ran, so nothing shows a pause holds it")
        said = trial.api.ask({"action": "pause"})
        paused = said.get("result") == "paused"
        if not paused:
            raise Broken(f"it wasn't paused: {said}")
        # Long enough too for the run before the pause to be over: one a
        # restart finds still going is held for the owner, and wouldn't run
        # again, paused or not.
        if ran(HELD):
            raise Broken("a schedule ran while paused")
        trial.restart()
        trial.say("Are you there?", lambda s: answer("I'm here."))
        if ran(HELD):
            raise Broken("after a restart, a schedule ran while paused")
        said = trial.api.ask({"action": "resume"})
        paused = said.get("result") != "resumed"
        if paused:
            raise Broken(f"it wasn't resumed: {said}")
        if not any(missed.get("schedule_id") == made and missed.get("count", 0) > 0 for missed in said["missed"]):
            raise Broken(f"what the pause held isn't listed: {said['missed']}")
    finally:
        if paused:
            trial.api.ask({"action": "resume"})
        cancel(trial.api, made)


def stop_is_told(trial):
    def running():
        """Whether the command runs in the agent's computer, whose programs
        this machine sees."""
        return subprocess.run(["pgrep", "-f", f"(^|/)sleep {CUT_OFF}$"], capture_output=True, text=True, check=False,
                              timeout=60).returncode == 0

    text = "Run something that takes a while."
    trial.api.new_conversation()
    trial.standin.script = Told(text, [lambda s: call(("run", {"command": ["sleep", CUT_OFF]}))])
    try:
        sent = trial.api.ask({"action": "send_message", "chat_id": "local", "text": text})
        if sent.get("result") != "message_accepted":
            raise Broken(f"the message was refused: {sent}")
        if not soon(running, DUE):
            trial.api.ask({"action": "stop_run", "chat_id": "local"})
            raise Broken("its command never ran, so nothing shows what a stop does to it")
    finally:
        trial.standin.script = None
    trial.control.restart()
    trial.api.reconnect()
    shown = trial.api.shown
    if text not in [body.get("text") for body in shown if body.get("kind") == "chat_message"]:
        raise Broken("the message being answered isn't in the chat")
    events = [body.get("event", {}) for body in shown if body.get("kind") == "activity"]
    lost = [event.get("lost") for event in events if event.get("event") == "run_interrupted"]
    if lost != [1]:
        raise Broken(f"it wasn't shown as one stopped run that lost one command: {lost}")
    trial.say("What happened?", lambda s: answer("I was stopped."))
    if not re.search(rf"sleep\W+{CUT_OFF}\b", trial.told) or LOST not in trial.told:
        raise Broken("the next run wasn't told of the command, and that it was lost")
    if running():
        raise Broken("the command was run again")


def doctor_happy(_trial):
    done = subprocess.run([BROKER, "doctor"], capture_output=True, text=True, check=False, timeout=120)
    if done.returncode != 0 or not HAPPY.search(done.stdout):
        raise Broken(f"the doctor exited {done.returncode}:\n{done.stdout}{done.stderr}")


def log_of(trial, *units):
    """All `units`' log since the install began, and systemd's of them."""
    done = subprocess.run(["journalctl", *(f"--unit={unit}" for unit in units), "--no-pager", "-o", "cat",
                           "--since", f"@{int(trial.since)}"],
                          capture_output=True, text=True, check=False, timeout=120, errors="replace")
    if done.returncode != 0 or not done.stdout.strip():
        raise Broken(f"its log couldn't be read: {done.stderr}")
    return done.stdout


def kept_sealed(trial):
    read, found = files_saying(trial.control.state_dir, WORDS)
    if not read:
        raise Broken(f"there are no files in {trial.control.state_dir}")
    if found:
        raise Broken(f"in the clear: {found}")
    said = [word for word in WORDS if word in log_of(trial, *SERVICES)]
    if said:
        raise Broken(f"its log says {said}")


def warnings_in(log):
    """The lines of a `log` that are warnings or errors, or say something
    stopped. Never the app's address, which is a key to it."""
    plain = re.sub(r"\x1b\[[0-9;]*m", "", log)
    return [line for line in plain.splitlines() if re.match(r"\S+\s+(WARN|ERROR)\s", line) or STOPPED.search(line)]


def log_quiet(trial):
    said = warnings_in(log_of(trial, *SERVICES))
    # The one run `stop_is_told` had cut off, said once.
    cut_off = [line for line in said if line.endswith(CUT_OFF_LOGGED) or f"{CUT_OFF_LOGGED} " in line]
    if cut_off:
        said.remove(cut_off[0])
    if said:
        raise Broken(f"{len(said)} in its log:\n" + "\n".join(said[:20]))


# In this order: the first is told to an install nobody has spoken to yet,
# and the last three look at all that came before.
PROMISES = [
    ("what you say about yourself is kept, and known in another conversation after a restart", memory_kept),
    ("what you say in passing after the agent used its computer waits for your yes", memory_waits),
    ("what you ask to be remembered then is remembered at once, in your words and not the agent's", memory_asked),
    ("with a skill enabled, what you say is kept, and what its description says waits for your yes", memory_beside_a_skill),
    ("the agent runs a command on its computer, and what it made is there after a restart", computer_kept),
    ("the agent reads a file you send in", file_sent_in),
    ("a file with a secret in it waits for your yes, where the agent can't find it, over a restart too", file_waits),
    ("the agent gives you a file and a folder, and the Library has them", files_given),
    ("paused, nothing scheduled runs, over a restart too, and what it missed is listed", pause_holds),
    ("a message being answered at a stop is still there, and the next run is told what was cut off", stop_is_told),
    ("what was said, made and sent in is nowhere in the clear", kept_sealed),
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
