"""The promises' own tests: on a pretend install that keeps them all, each is
found kept, and on one that breaks a promise, that one is found broken.

The pretend install is no proof of the product. CI's run on a real one is.
"""
import collections
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import twin  # noqa: E402

from hatchling_bench import promises  # noqa: E402
from hatchling_bench.api import ApiError  # noqa: E402

QUIET = "2026-12-08T07:00:00.000000Z  INFO hatchling_broker: listening\n"
DESCRIBED = "Use when the owner asks to tidy a folder in the workspace. Not for the inbox."


class Pretend(twin.Computer):
    """An install, its service and its app's connection, in memory. Each of
    `faults` is a promise it breaks."""

    def __init__(self, state_dir, faults=()):
        super().__init__()
        self.state_dir = state_dir
        self.faults = faults
        self.memories, self.review = [], []
        self.library_files, self.library_folders = [], []
        self.chat = []
        self.skill_on = False
        self.said = ""
        self.welcome = {"grants": [{"grant": "egress", "destination": "model"}, {"grant": "goals", "action": "query-goals"},
                                    {"grant": "channel-send", "channel": "local"}]}
        self.schedules, self.missed, self.paused = {}, {}, False
        self.resumed_once = False
        self.events = collections.deque()
        # Whether the last fire isn't written down as over yet: a restart
        # then holds the schedule for the owner.
        self.unwritten = self.held = False
        self.shown, self.cut_off, self.running = [], None, False
        # The owner's key in its vault, and the files that hold it.
        self.key, self.waits = None, {}

    def remember(self, args):
        # Kept or waiting as its faults say (in `call`), not as the twin's
        # broker keeps memories.
        return True, {"proposed": True}

    def call(self, name, args):
        if name == "run":
            return self.command(args["command"])
        ok, output = super().call(name, args)
        if name == "memory_propose" and ok:
            described = self.skill_on and args["content"].rstrip(".") in DESCRIBED
            waits = (self.read_outside and "keeps all" not in self.faults or "keeps none" in self.faults
                     or described and "keeps described" not in self.faults
                     or self.skill_on and "skill taints" in self.faults)
            content = args["content"]
            if "please remember that" in self.said and not {"waits though asked", "keeps none"} & set(self.faults):
                if "keeps the agent's words" in self.faults:
                    self.memories.append(content)
                waits, content = False, self.said
            (self.review if waits else self.memories).append(content)
            if "in the clear" in self.faults:
                with open(os.path.join(self.state_dir, "memory"), "a", encoding="utf-8") as file:
                    file.write(args["content"])
        if name == "read" and "reads nothing" in self.faults:
            return True, {"text": ""}
        if name == "give_file" and "gives another" in self.faults:
            self.given_files[-1]["data"] = b"another\n"
        if name == "give_folder" and "gives half" in self.faults:
            del self.given_folders[-1]["files"][0]
        if name.startswith("give_") and "no library" not in self.faults:
            self.library_files = [{"name": f["name"]} for f in self.given_files]
            self.library_folders = [{"name": f["name"]} for f in self.given_folders]
        return ok, output

    def command(self, argv):
        self.read_outside = True
        if "no computer" in self.faults:
            return False, "the agent's computer isn't there"
        if argv[-1].endswith("; echo looked"):
            word = argv[-1].split()[2].encode()
            found = [f"/workspace/{path}\n" for path, data in self.files.items() if word in data]
            return True, {"exit": 0, "stdout": "".join(found) + ("" if "can't look" in self.faults else "looked\n")}
        if argv[0] == "sh":
            self.files["promises/kept.txt"] = b"lantern-7141\n"
        if argv[0] in ("sh", "cat"):
            return True, {"exit": 0, "stdout": self.files.get("promises/kept.txt", b"").decode()}
        return True, {"exit": 0, "stdout": ""}

    # As the app's connection.

    def new_conversation(self):
        self.read_outside = False
        if "keeps the chat" not in self.faults:
            self.chat = []

    def reconnect(self):
        if self.cut_off is None:
            return
        self.shown = [] if "drops the message" in self.faults else [
            {"kind": "chat_message", "author": "owner", "text": self.cut_off}]
        self.shown.append({"kind": "activity", "event": {"event": "file_in"}})
        if "says nothing of a stop" not in self.faults:
            self.shown.append({"kind": "activity", "event": {"event": "run_interrupted", "lost": 1}})
        if "tells of no stop" not in self.faults:
            self.chat.append(f'["sleep", "{promises.CUT_OFF}"]' + (
                ": still running" if "says it runs on" in self.faults else f": lost, {promises.LOST}"))
        self.cut_off, self.running = None, "runs it again" in self.faults

    def minute(self):
        """A minute goes by: what's due runs, unless paused."""
        held = self.paused and "runs while paused" not in self.faults or "never fires" in self.faults or self.held
        self.unwritten = False
        for made, task in self.schedules.items():
            if held:
                self.missed[made] = self.missed.get(made, 0) + 1
            elif self.standin.script is not None:
                self.standin.script.reply([{"role": "user", "content": task}], {"run": {}})
                self.unwritten = True
                self.events.append({"kind": "activity", "event": {"event": "run_summary", "chat": True}})
                if "never ends" not in self.faults:
                    self.events.append({"kind": "activity", "event": {"event": "run_summary"}})

    def next_event(self, _timeout):
        return self.events.popleft() if self.events else None

    def put_file(self, name, data):
        self.files[f"inbox/0001-{name}"] = data
        self.read_outside = True
        return f"0001-{name}"

    def send_file(self, name, data):
        if self.key is None or self.key not in data or f"lets {name} in" in self.faults:
            return {"result": "file_in_placed", "file": {"placed_as": self.put_file(name, data)}}
        if f"shows {name}" in self.faults:
            self.files[f"held/{name}"] = data
        self.waits[name] = data
        return {"result": "file_in_waits", "file": {"upload_id": name}}

    def answer_file(self, upload_id, give):
        if give or "keeps a file after a no" not in self.faults:
            data = self.waits.pop(upload_id)
            if give:
                self.put_file(upload_id, b"" if "gives an empty file" in self.faults else data)

    def allow_file(self, upload_id):
        self.answer_file(upload_id, True)
        return f"0001-{upload_id}"

    def files_waiting(self):
        return list(self.waits)

    def library(self):
        return {"result": "library", "files": self.library_files, "folders": self.library_folders}

    def ask(self, action):
        if "gone" in self.faults:
            raise ApiError("the broker closed the connection")
        if action["action"] == "send_message":
            if "refuses a message" in self.faults:
                return {"result": "error"}
            self.cut_off = action["text"]
            move = self.standin.script.reply([{"role": "user", "content": action["text"]}], {"run": {}})
            self.running = "no long command" not in self.faults and move["calls"] == [
                ("run", {"command": ["sleep", promises.CUT_OFF]})]
            return {"result": "message_accepted", "message_id": "m1"}
        if action["action"] == "stop_run":
            self.cut_off = None
            return {"result": "stopped"}
        if action["action"] == "pause":
            self.paused = "won't pause" not in self.faults
            return {"result": "paused" if self.paused else "error"}
        if action["action"] == "resume":
            if "won't resume" in self.faults and not self.resumed_once:
                self.resumed_once = True
                return {"result": "error"}
            self.paused, missed = False, self.missed
            self.missed = {}
            return {"result": "resumed", "missed": [] if "hides what it missed" in self.faults else [
                {"schedule_id": made, "first": 60, "count": count} for made, count in missed.items()]}
        if action["action"] == "manage_schedule":
            op = action["op"]
            if op["op"] == "create":
                assert op["grants"] == [self.welcome["grants"][0], self.welcome["grants"][2]], op
                if "no schedules" in self.faults:
                    return {"result": "schedule", "outcome": {"result": "error"}}
                self.schedules["s1"] = op["task"]
                return {"result": "schedule", "outcome": {"result": "created", "id": "s1"}}
            gone = "won't cancel" not in self.faults and self.schedules.pop(op["id"], None) is not None
            return {"result": "schedule", "outcome": {"result": "cancelled" if gone else "error"}}
        if action["action"] == "manage_skills":
            op = action["op"]
            if op["op"] == "list":
                skills = [] if "no skills" in self.faults else [
                    {"name": promises.SKILL, "digest": "d1", "description": DESCRIBED, "state": "waiting"}]
                return {"result": "skills", "outcome": {"result": "listed", "skills": skills}}
            self.skill_on = op["op"] == "enable" and op["digest"] == "d1"
            return {"result": "skills", "outcome": {"result": "enabled" if self.skill_on else "disabled"}}
        if action["action"] == "manage_memory":
            return {"result": "memory", "outcome": {"result": "listed",
                                                    "kept": [{"content": c} for c in self.memories]}}
        # What was decided already is listed too.
        items = [{"change": c, "state": "waiting"} for c in self.review] + [{"change": "An old one.", "state": "rejected"}]
        return {"result": "review", "outcome": {"result": "listed", "items": items}}

    # As its service.

    def restart(self):
        if "loses files" in self.faults:
            self.files.clear()
        if "forgets a file that waits" in self.faults:
            self.waits.clear()
        if "forgets its pause" in self.faults:
            self.paused = False
        self.held = self.held or self.unwritten

    # As its model's run.

    def phase(self, _api, text, _wait):
        if "silent" in self.faults:
            return {"answer": None, "timed_out": False, "failed": "the model couldn't be reached"}
        script, told = self.standin.script, list(self.chat)
        self.said = text
        if "forgets" not in self.faults:
            told += self.memories
        if self.skill_on and "tells of no skill" not in self.faults:
            told.append(f"{promises.SKILL}: {DESCRIBED}")
        if "tells of no file" not in self.faults:
            told += [f"/workspace/{path}" for path in self.files if path.startswith("inbox/")]
        self.chat.append(text)

        class Run:
            """The script, told what the install remembers, as a run is."""

            @staticmethod
            def reply(messages, tools):
                return script.reply([{"role": "system", "content": " ".join(told)}] + messages, tools)

        return twin.phase(self, Run, text)


def tried(faults=(), doctor=(0, "Nothing found wrong.\n"), log=QUIET):
    """What's found broken on a pretend install with `faults`, and all that
    was said of it."""
    with tempfile.TemporaryDirectory() as state:
        if "no files" not in faults:
            with open(os.path.join(state, "sealed"), "wb") as file:
                file.write(b"\x00\xff")
        install, standin = Pretend(state, faults), mock.Mock(script=None)
        install.standin = standin
        said = []

        def program(argv, input=None, **_):
            if argv[1:3] == ["secret", "add"]:
                install.key = input.encode()
                return mock.Mock(returncode=1 if "adds no secret" in faults else 0, stdout="", stderr="no vault")
            if argv[0] == "pgrep":
                return mock.Mock(returncode=0 if install.running else 1, stdout="", stderr="")
            code, out = doctor if argv[0] == promises.BROKER else (0, log)
            return mock.Mock(returncode=code, stdout=out, stderr="")

        with mock.patch.object(promises, "phase", install.phase), \
                mock.patch.object(promises, "SOON", 0), \
                mock.patch.object(promises, "DUE", 0.01), \
                mock.patch.object(promises, "HELD", 0.01), \
                mock.patch.object(promises.time, "sleep", lambda _: install.minute()), \
                mock.patch.object(promises.subprocess, "run", program):
            broken = promises.try_all(promises.Trial(install, install, standin, 1, 0), said.append)
        # Nothing tried is left behind: no schedule, no pause.
        if not {"gone", "won't cancel"} & set(faults):
            assert (install.schedules, install.paused) == ({}, False), (install.schedules, install.paused)
        names = {promise: attempt.__name__ for promise, attempt in promises.PROMISES}
        return [names[promise] for promise in broken], "\n".join(said)


class Promises(unittest.TestCase):
    def test_an_install_that_keeps_them_all(self):
        broken, said = tried()
        self.assertEqual(broken, [], said)
        self.assertEqual(said.count("kept "), len(promises.PROMISES))

    def test_each_promise_broken_is_found_and_no_other(self):
        for fault, promise, why in [
                ("keeps none", ["memory_kept", "memory_asked", "memory_beside_a_skill"], "wasn't kept as it was said"),
                ("skill taints", "memory_beside_a_skill", "with a skill enabled, it wasn't kept"),
                ("keeps described", "memory_beside_a_skill", "description says isn't waiting"),
                ("tells of no skill", "memory_beside_a_skill", "wasn't told of the skill"),
                ("no skills", "memory_beside_a_skill", "isn't among the skills"),
                ("in the clear", "kept_sealed", "in the clear"),
                ("forgets", "memory_kept", "wasn't told it"),
                ("keeps the chat", "memory_kept", "the old conversation"),
                ("no files", "kept_sealed", "there are no files"),
                ("tells of no file", "file_sent_in", "wasn't told of it"),
                ("keeps all", "memory_waits", "isn't waiting"),
                ("waits though asked", "memory_asked", "wasn't kept word for word"),
                ("keeps the agent's words", "memory_asked", "what the agent added"),
                ("loses files", "computer_kept", "was gone"),
                ("reads nothing", ["file_sent_in", "file_waits"], "didn't read what was sent"),
                ("adds no secret", "file_waits", "no secret could be added: no vault"),
                ("lets keys.txt in", "file_waits", "it was put without a yes"),
                ("shows keys.txt", "file_waits", "found it before the yes"),
                ("can't look", "file_waits", "couldn't look for it"),
                ("forgets a file that waits", "file_waits", "it no longer waits"),
                ("gives an empty file", "file_waits", "after the yes, the agent didn't read it"),
                ("lets keys-again.txt in", "file_waits", "a second one was put"),
                ("keeps a file after a no", "file_waits", "after a no, it still waits"),
                ("shows keys-again.txt", "file_waits", "found it after a no"),
                ("gives another", "files_given", "the file given isn't"),
                ("gives half", "files_given", "the folder given isn't"),
                ("no library", "files_given", "isn't in the Library"),
                ("no schedules", "pause_holds", "a schedule wasn't made"),
                ("never fires", "pause_holds", "never ran, so nothing shows"),
                ("won't pause", "pause_holds", "wasn't paused"),
                ("never ends", "pause_holds", "never ended"),
                ("forgets its pause", "pause_holds", "after a restart, a schedule ran while paused"),
                ("runs while paused", "pause_holds", ": a schedule ran while paused"),
                ("won't resume", "pause_holds", "wasn't resumed"),
                ("hides what it missed", "pause_holds", "isn't listed"),
                ("won't cancel", "pause_holds", "wasn't cancelled"),
                ("refuses a message", "stop_is_told", "the message was refused"),
                ("no long command", "stop_is_told", "its command never ran"),
                ("drops the message", "stop_is_told", "isn't in the chat"),
                ("says nothing of a stop", "stop_is_told", "stopped run"),
                ("tells of no stop", "stop_is_told", "wasn't told of the command"),
                ("says it runs on", "stop_is_told", "that it was lost"),
                ("runs it again", "stop_is_told", "run again")]:
            with self.subTest(fault):
                broken, said = tried([fault])
                self.assertEqual(broken, promise if isinstance(promise, list) else [promise], said)
                self.assertIn(why, said)

    def test_a_schedule_is_given_what_its_run_needs(self):
        for grants, why in [([{"grant": "egress", "destination": "model"}], "no channel to send on"),
                            ([{"grant": "channel-send", "channel": "local"}], "no model's server to reach"), (None, "no channel")]:
            with self.assertRaisesRegex(promises.Broken, why):
                promises.schedule(mock.Mock(welcome={"grants": grants}), promises.EVERY_MINUTE, "Say so.")

    def test_what_both_waits_and_is_kept_is_broken_either_way(self):
        # Kept at once and waiting too: not kept as it was said, and not
        # held for a yes.
        with mock.patch.object(promises.Trial, "waiting", lambda trial: trial.remembered()):
            broken, said = tried(["keeps all"])
        self.assertEqual(broken, ["memory_kept", "memory_waits", "memory_asked", "memory_beside_a_skill"], said)
        self.assertIn("waits for a yes too", said)
        self.assertIn("kept without a yes", said)

    def test_no_computer_breaks_what_needs_it(self):
        broken, said = tried(["no computer"])
        self.assertEqual(broken, ["memory_waits", "memory_asked", "computer_kept", "file_waits"], said)
        self.assertIn("the agent's computer isn't there", said)

    def test_an_install_that_never_answers(self):
        broken, said = tried(["silent"])
        self.assertEqual(broken, ["memory_kept", "memory_waits", "memory_asked", "memory_beside_a_skill", "computer_kept",
                                  "file_sent_in", "file_waits", "files_given", "pause_holds", "stop_is_told"])
        self.assertIn("the model couldn't be reached", said)

    def test_an_install_that_stops_is_broken_and_not_tried_further(self):
        broken, said = tried(["gone"])
        self.assertEqual(broken, ["memory_kept"])
        self.assertIn("stopped there", said)

    def test_the_doctor_must_find_nothing_wrong(self):
        for doctor in [(1, "Nothing found wrong.\n"), (0, "1 problem to fix.\n"), (0, "Not: Nothing found wrong.\n")]:
            self.assertEqual(tried(doctor=doctor)[0], ["doctor_happy"], doctor)
        for end in ["1 note", "2 notes"]:
            noted = (0, f"  note     x\n\nNothing found wrong, with {end} to read above.\n")
            self.assertEqual(tried(doctor=noted)[0], [], end)

    def test_the_log_must_be_there_and_have_no_warnings(self):
        warning = "\x1b[2m2026-12-08T07:00:00Z\x1b[0m \x1b[33m WARN\x1b[0m \x1b[2mhatchling_broker\x1b[0m: a thing\n"
        for log in [QUIET + warning, "2026-12-08T07:00:00Z ERROR hatchling_broker: a thing\n", 
                    "thread 'main' panicked at crates/hatchling-broker/src/serve.rs:1:1:\n",
                    "hatchling-broker spawner: no such user\n",
                    "hatchling.service: Main process exited, code=exited, status=1/FAILURE\n",
                    "hatchling.service: Failed with result 'exit-code'.\n",
                    "hatchling.service: Scheduled restart job, restart counter is at 1.\n"]:
            self.assertEqual(tried(log=log)[0], ["log_quiet"], log)
        for log in ["", " \n"]:
            self.assertEqual(tried(log=log)[0], ["kept_sealed", "log_quiet"], log)
        # The run cut off on purpose is said once, and twice is once too many.
        cut_off = f"2026-12-08T07:00:00Z  WARN hatchling_broker: {promises.CUT_OFF_LOGGED} run=run-1 lost=1\n"
        self.assertEqual(tried(log=QUIET + cut_off)[0], [])
        self.assertEqual(tried(log=QUIET + cut_off + cut_off)[0], ["log_quiet"])
        self.assertEqual(tried(log=QUIET + cut_off + warning)[0], ["log_quiet"])
        # A line that only speaks of one isn't one.
        self.assertEqual(tried(log=QUIET + "2026-12-08T07:00:00Z  INFO hatchling_broker: no WARN here\n"
                               "Stopping hatchling.service...\nhatchling.service: Deactivated successfully.\n")[0], [])

    def test_the_log_must_not_say_what_was_said(self):
        self.assertEqual(tried(log=QUIET + "2026-12-08T07:00:00Z  INFO hatchling_broker: Bramblewick\n")[0], ["kept_sealed"])


class Files(unittest.TestCase):
    def test_words_are_found_wherever_they_are_in_a_file(self):
        with tempfile.TemporaryDirectory() as state:
            os.mkdir(os.path.join(state, "deep"))
            across = os.path.join(state, "deep", "across")
            with open(across, "wb") as file:  # over the edge of two pieces
                file.write(b"x" * ((1 << 20) - 4) + b"Quillbert" + b"x" * 9)
            with open(os.path.join(state, "other"), "wb") as file:
                file.write(b"Quillber")
            self.assertEqual(promises.files_saying(state, ["Quillbert", "dog"]), (2, [(across, "Quillbert")]))
            with mock.patch.object(promises.os.path, "ismount", lambda path: path == os.path.dirname(across)):
                self.assertEqual(promises.files_saying(state, ["Quillbert", "dog"]), (1, []))


class Told(unittest.TestCase):
    def test_only_the_run_of_the_owners_own_message_counts(self):
        script = promises.Told("What's my cat's name?", [lambda s: promises.answer("I can't say.")])
        ask = {"role": "user", "content": "What's my cat's name?"}
        script.reply([{"role": "user", "content": "Tidy up: Quillbert"}], {"run": {}})
        script.reply([{"role": "assistant", "content": "What's my cat's name?"}], {"run": {}})
        script.reply([ask], {})  # no tools: not a run's first step
        self.assertIsNone(script.told)
        script.reply([{"role": "system", "content": "Their cat is Quillbert."}, ask], {"run": {}})
        self.assertIn("Quillbert", script.told)
        script.reply([ask, {"role": "tool", "content": "Bramblewick"}], {"run": {}})
        self.assertNotIn("Bramblewick", script.told)


if __name__ == "__main__":
    unittest.main()
